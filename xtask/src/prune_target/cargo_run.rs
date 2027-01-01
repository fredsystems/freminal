// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Running one cargo command, and stopping it with everything it started.

use std::io::{self, BufRead, BufReader, Read, Write as _};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use color_eyre::{
    eyre::{bail, ensure, eyre, Context},
    Result,
};
use serde_json::Value;

use crate::wayland_test::{kill_process_tree, own_process_group};

/// What to do when cargo has to compile something to report the live units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ColdTree {
    Build,
    Decline,
}

/// What one cargo command did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum CargoRun {
    /// It finished and printed this JSON.
    Finished(String),
    /// It was stopped when it started to build this crate; see
    /// [`ColdTree::Decline`].
    Stopped { building: String },
}

/// How often a wait looks at the interrupt flag.
const POLL: Duration = Duration::from_millis(50);

/// A command in its own process group, all of which is killed when this is
/// dropped before the command has been waited for.
///
/// The group is what has to go, not the command: `cargo clippy` runs a second
/// cargo, and a command can end before something it started. An unwaited
/// process keeps its id even after it has ended, so until the wait the id
/// cannot have passed to an unrelated group.
struct Running {
    child: Child,
    waited_for: bool,
}

impl Running {
    fn spawn(command: &mut Command) -> Result<Self> {
        own_process_group(command);
        let child = command
            .spawn()
            .wrap_err_with(|| format!("failed to start {}", command.get_program().display()))?;
        Ok(Self {
            child,
            waited_for: false,
        })
    }

    /// Wait for the command to end, and fail if it was not successful.
    fn finish(mut self, interrupted: &AtomicBool) -> Result<()> {
        loop {
            if let Some(status) = self.child.try_wait()? {
                self.waited_for = true;
                ensure!(status.success(), "it ended with {status}");
                return Ok(());
            }
            ensure_not_interrupted(interrupted)?;
            thread::sleep(POLL);
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if !self.waited_for {
            kill_process_tree(&mut self.child);
        }
    }
}

/// Fail when the user has asked this process to stop.
pub(super) fn ensure_not_interrupted(interrupted: &AtomicBool) -> Result<()> {
    if interrupted.load(Ordering::Relaxed) {
        bail!("interrupted");
    }
    Ok(())
}

/// One thing read from the command.
enum Event {
    /// A line of stdout.
    Output(io::Result<String>),
    /// Cargo said on stderr that it is starting to build this crate.
    Building(String),
}

/// Run `command`, which prints cargo's JSON, and collect what it prints.
///
/// Its stderr is shown. However this ends other than by the command finishing,
/// nothing the command started is left running.
pub(super) fn run(
    command: &mut Command,
    cold_tree: ColdTree,
    interrupted: &AtomicBool,
) -> Result<CargoRun> {
    command.stdout(Stdio::piped());
    if cold_tree == ColdTree::Decline {
        // The status lines are read, so they have to be there and be plain. A
        // progress bar would share a line with them.
        command
            .stderr(Stdio::piped())
            .env("CARGO_TERM_QUIET", "false")
            .env("CARGO_TERM_COLOR", "never")
            .env("CARGO_TERM_PROGRESS_WHEN", "never");
    }
    let mut running = Running::spawn(command)?;
    let (sender, events) = mpsc::channel();
    let stdout = running
        .child
        .stdout
        .take()
        .ok_or_else(|| eyre!("the command has no stdout"))?;
    if let Some(stderr) = running.child.stderr.take() {
        let sender = sender.clone();
        thread::spawn(move || forward_stderr(stderr, &sender));
    }
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if sender.send(Event::Output(line)).is_err() {
                break;
            }
        }
    });

    let mut json = String::new();
    // Ends when both readers have reached the end, so no status line is missed.
    loop {
        ensure_not_interrupted(interrupted)?;
        let building = match events.recv_timeout(POLL) {
            Ok(Event::Building(name)) => Some(name),
            Ok(Event::Output(line)) => {
                let line = line.wrap_err("failed to read cargo's output")?;
                let built = built_crate(&line)?;
                json.push_str(&line);
                json.push('\n');
                built
            }
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => break,
        };
        if let (ColdTree::Decline, Some(building)) = (cold_tree, building) {
            return Ok(CargoRun::Stopped { building });
        }
    }
    running.finish(interrupted)?;
    Ok(CargoRun::Finished(json))
}

/// Copy the command's stderr to ours, reporting the crates it starts to build.
fn forward_stderr(stderr: impl Read, events: &Sender<Event>) {
    let mut stderr = BufReader::new(stderr);
    let mut line = Vec::new();
    while matches!(stderr.read_until(b'\n', &mut line), Ok(length) if length > 0) {
        // Nowhere to report a closed stderr to; cargo must still be read.
        let _ = io::stderr().write_all(&line);
        if let Some(name) = crate_being_built(&String::from_utf8_lossy(&line)) {
            let _ = events.send(Event::Building(name));
        }
        line.clear();
    }
}

/// The crate named by a cargo status line that announces work, if `line` is one.
///
/// Cargo prints it when it starts on a crate that is not up to date, and prints
/// nothing for one that is. The JSON only says so once the crate is done, which
/// for the application is most of a minute later. The word is right-aligned to
/// twelve columns, which tells it from text in a compiler message.
fn crate_being_built(line: &str) -> Option<String> {
    let (status, rest) = line.split_at_checked(12)?;
    let name = rest.strip_prefix(' ')?.split_whitespace().next()?;
    ["Compiling", "Checking", "Documenting", "Scraping"]
        .iter()
        .any(|word| status == format!("{word:>12}"))
        .then(|| name.to_owned())
}

/// The crate in a JSON message about an artefact that had to be built, in case
/// its status line was not recognised.
fn built_crate(line: &str) -> Result<Option<String>> {
    if !line.starts_with('{') {
        return Ok(None);
    }
    let message: Value =
        serde_json::from_str(line).wrap_err("cargo printed a malformed JSON message")?;
    Ok((message["fresh"].as_bool() == Some(false)).then(|| {
        message["target"]["name"]
            .as_str()
            .unwrap_or("a crate")
            .to_owned()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_lines_that_announce_a_build_are_recognised() {
        for (line, name) in [
            (
                "   Compiling freminal v0.14.0 (/src/freminal)\n",
                "freminal",
            ),
            ("    Checking serde v1.0.0\n", "serde"),
            (" Documenting xtask v0.0.0\n", "xtask"),
        ] {
            assert_eq!(crate_being_built(line).as_deref(), Some(name), "{line}");
        }
        for line in [
            "",
            "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.06s",
            "       Fresh serde v1.0.0",
            "    Blocking waiting for file lock on build directory",
            "  Executable unittests src/lib.rs (target/debug/build/x)",
            "Compiling something",
            "12 |     // Compiling is slow",
            "warning: Compiling é",
        ] {
            assert_eq!(crate_being_built(line), None, "{line}");
        }
    }

    #[test]
    fn an_artefact_that_was_built_is_recognised() {
        let message = |fresh| format!(r#"{{"target":{{"name":"x"}},"fresh":{fresh}}}"#);
        assert_eq!(built_crate(&message(false)).unwrap().as_deref(), Some("x"));
        assert_eq!(built_crate(&message(true)).unwrap(), None);
        assert_eq!(built_crate("not JSON").unwrap(), None);
        assert!(built_crate("{broken").is_err());
    }

    /// These run real processes through `sh`.
    #[cfg(unix)]
    mod processes {
        use super::*;
        use std::time::Instant;

        /// A script, with `$1` as `argument`, whose background processes hold
        /// the write end of a pipe as descriptor 3. Reading that pipe to its end
        /// waits for all of them, without needing their ids.
        struct Script {
            command: Command,
            held: io::PipeReader,
            started: Instant,
        }

        impl Script {
            fn new(script: &str, argument: &str) -> Self {
                let (held, writer) = io::pipe().unwrap();
                let mut command = Command::new("sh");
                command
                    .args(["-c", &format!("exec 3<&0; {script}"), "sh", argument])
                    .stdin(writer);
                Self {
                    command,
                    held,
                    started: Instant::now(),
                }
            }

            fn run(&mut self, cold_tree: ColdTree) -> Result<CargoRun> {
                run(&mut self.command, cold_tree, &AtomicBool::new(false))
            }

            /// Runs the script and interrupts it once it has written a byte to
            /// descriptor 3.
            fn run_interrupted(&mut self, cold_tree: ColdTree) -> Result<CargoRun> {
                let interrupted = AtomicBool::new(false);
                let mut held = self.held.try_clone().unwrap();
                thread::scope(|scope| {
                    scope.spawn(|| {
                        held.read_exact(&mut [0]).unwrap();
                        interrupted.store(true, Ordering::Relaxed);
                    });
                    run(&mut self.command, cold_tree, &interrupted)
                })
            }

            /// Fails unless everything ended well before the script's sleeps do.
            fn assert_nothing_is_left(self) {
                let Self {
                    command,
                    mut held,
                    started,
                } = self;
                // It holds the write end as well.
                drop(command);
                held.read_to_end(&mut Vec::new()).unwrap();
                assert!(started.elapsed() < Duration::from_secs(50));
            }
        }

        #[test]
        fn a_finished_command_returns_its_output() {
            let mut script = Script::new("printf '%s\\n' \"$1\"", "{\"fresh\":true}");
            assert_eq!(
                script.run(ColdTree::Decline).unwrap(),
                CargoRun::Finished("{\"fresh\":true}\n".to_owned())
            );
        }

        #[test]
        fn nothing_in_the_users_configuration_can_hide_the_status_lines() {
            let mut script = Script::new(
                "echo $CARGO_TERM_QUIET $CARGO_TERM_COLOR $CARGO_TERM_PROGRESS_WHEN",
                "",
            );
            assert_eq!(
                script.run(ColdTree::Decline).unwrap(),
                CargoRun::Finished("false never never\n".to_owned())
            );
        }

        #[test]
        fn a_build_is_stopped_when_it_starts_not_when_it_ends() {
            // The artefact would only be reported after the sleep.
            let mut script = Script::new(
                "echo '   Compiling freminal v1' >&2; sleep 60; echo \"$1\"",
                "{\"fresh\":false}",
            );
            assert_eq!(
                script.run(ColdTree::Decline).unwrap(),
                CargoRun::Stopped {
                    building: "freminal".to_owned()
                }
            );
            script.assert_nothing_is_left();
        }

        #[test]
        fn a_build_is_left_to_finish_when_that_is_wanted() {
            let mut script = Script::new("echo \"$1\"", "{\"fresh\":false}");
            assert!(matches!(
                script.run(ColdTree::Build).unwrap(),
                CargoRun::Finished(_)
            ));
        }

        #[test]
        fn a_child_is_stopped_even_when_the_command_has_already_exited() {
            // One child keeps the command's output open, the other does not.
            for output in ["", ">/dev/null 2>&1"] {
                let mut script = Script::new(
                    &format!("sleep 60 {output} & echo \"$1\"; exit 0"),
                    "{\"fresh\":false}",
                );
                assert!(matches!(
                    script.run(ColdTree::Decline).unwrap(),
                    CargoRun::Stopped { .. }
                ));
                script.assert_nothing_is_left();
            }
        }

        #[test]
        fn dropping_an_exited_command_stops_its_children() {
            let mut script = Script::new("sleep 60 >/dev/null 2>&1 & exit 0", "");
            script.command.stdout(Stdio::piped());
            let mut running = Running::spawn(&mut script.command).unwrap();
            // The end of its output, then a moment for the exit that causes it.
            let mut stdout = running.child.stdout.take().unwrap();
            stdout.read_to_end(&mut Vec::new()).unwrap();
            thread::sleep(POLL);
            drop(running);
            script.assert_nothing_is_left();
        }

        #[test]
        fn an_interrupt_stops_the_build_in_either_mode() {
            for cold_tree in [ColdTree::Build, ColdTree::Decline] {
                let mut script = Script::new("sleep 60 & printf x >&3; wait", "");
                let error = script.run_interrupted(cold_tree).unwrap_err().to_string();
                assert!(error.contains("interrupted"), "{error}");
                script.assert_nothing_is_left();
            }
        }

        #[test]
        fn output_that_is_not_understood_stops_the_build() {
            let mut script = Script::new("sleep 60 & echo \"$1\"; wait", "{broken");
            assert!(script.run(ColdTree::Build).is_err());
            script.assert_nothing_is_left();
        }

        #[test]
        fn a_command_that_fails_is_an_error() {
            let mut script = Script::new("exit 3", "");
            let error = script.run(ColdTree::Decline).unwrap_err();
            assert!(error.to_string().contains('3'), "{error}");
        }
    }
}
