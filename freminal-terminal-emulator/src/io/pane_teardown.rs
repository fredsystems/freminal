// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Ending a pane's child process when the pane closes.
//!
//! A pane closes when every sender of its write channel is gone, and the PTY
//! writer thread then drops the writer and the master. That alone does not
//! hang the terminal up: the reader thread holds its own clone of the master
//! descriptor and stays parked in `read()` until the child writes something
//! or every slave descriptor closes. The writer thread therefore does what the
//! kernel does when a terminal hangs up (POSIX, "General Terminal Interface",
//! modem disconnect): it sends `SIGHUP` to the child, the session leader, and
//! to the terminal's foreground process group. A child that ignores `SIGHUP`
//! is killed after [`HANGUP_GRACE`]. Nothing is ever written into the
//! terminal: a newline written on close completes the line the user was still
//! typing, and the shell would run it.
//!
//! [`ChildTeardown`] is the state the reader, writer and child-watcher threads
//! share so a child that already ended is never signalled, and so the watcher
//! can tell an exit freminal caused from one it did not.

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
#[cfg(unix)]
use std::time::Duration;

/// How long a child freminal hung up gets to exit before it is killed.
///
/// Long enough for a shell to save its history and for a foreground program
/// to clean up after `SIGHUP`; the wait runs on the pane's PTY writer thread,
/// never on the GUI thread.
#[cfg(unix)]
pub const HANGUP_GRACE: Duration = Duration::from_secs(5);

/// Whether freminal hung a pane's child up because the pane closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hangup {
    /// Freminal did not hang the child up: it ended on its own, or something
    /// else ended it.
    NotSent,
    /// Freminal hung the child up because its pane, tab or window closed.
    SentOnClose,
}

impl Hangup {
    /// The level a child's exit is logged at: an exit freminal caused by
    /// closing the pane is routine, any other exit is worth seeing.
    #[must_use]
    pub const fn exit_log_level(self) -> tracing::Level {
        match self {
            Self::NotSent => tracing::Level::INFO,
            Self::SentOnClose => tracing::Level::DEBUG,
        }
    }
}

/// Log how a pane's child ended, using freminal's own reading of the status
/// (`portable-pty` reports a signal death with a made-up exit code of 1).
pub fn log_child_exit(status: super::ChildExitStatus, hangup: Hangup) {
    let line = status.status_line();
    if hangup.exit_log_level() == tracing::Level::DEBUG {
        debug!("Child process ended after its pane closed: {line}");
    } else {
        info!("Child process ended: {line}");
    }
}

/// Where a pane's child is in its life, as far as the teardown is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChildStage {
    /// Running, and its terminal output has not ended.
    Running,
    /// The reader saw end of file: every slave descriptor is closed and the
    /// reader thread has let go of its master clone, so dropping the master is
    /// a real hangup and freminal sends nothing.
    OutputEnded,
    /// Freminal hung the child up because its pane closed.
    HungUp,
    /// The child-watcher thread has reaped the child.
    Reaped,
}

/// How [`ChildTeardown::hang_up`] ended.
#[cfg(unix)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HangupOutcome {
    /// The child had already been reaped or its output had ended; nothing was
    /// sent.
    NotNeeded,
    /// The child was hung up and reaped within the grace period.
    Exited,
    /// The child was still running after the grace period and was sent
    /// `SIGKILL`.
    Killed,
}

/// The teardown state one pane's reader, writer and child-watcher threads
/// share.
#[derive(Debug)]
pub struct ChildTeardown {
    stage: Mutex<ChildStage>,
    reaped: Condvar,
}

impl Default for ChildTeardown {
    fn default() -> Self {
        Self {
            stage: Mutex::new(ChildStage::Running),
            reaped: Condvar::new(),
        }
    }
}

impl ChildTeardown {
    /// The stage, even if a thread panicked while holding the lock: the stage
    /// is a plain value and is never left half-written.
    fn lock(&self) -> MutexGuard<'_, ChildStage> {
        self.stage.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The reader thread saw end of file on the terminal.
    pub fn output_ended(&self) {
        let mut stage = self.lock();
        if *stage == ChildStage::Running {
            *stage = ChildStage::OutputEnded;
        }
    }

    /// The child-watcher thread has reaped the child; returns whether freminal
    /// had hung it up.
    pub fn mark_reaped(&self) -> Hangup {
        let hangup = {
            let mut stage = self.lock();
            let hangup = if *stage == ChildStage::HungUp {
                Hangup::SentOnClose
            } else {
                Hangup::NotSent
            };
            *stage = ChildStage::Reaped;
            hangup
        };
        self.reaped.notify_all();
        hangup
    }

    /// Record that the pane closed while the child was still running and its
    /// output had not ended. Returns `true` when the caller must hang the
    /// child up.
    ///
    /// On Windows this is all the writer thread does: dropping the master
    /// closes the pseudoconsole, which ends the processes attached to it.
    #[cfg(not(unix))]
    pub fn pane_closed(&self) -> bool {
        Self::close(&mut self.lock())
    }

    /// Move a running child to [`ChildStage::HungUp`]; `true` when it was
    /// running.
    fn close(stage: &mut ChildStage) -> bool {
        if *stage == ChildStage::Running {
            *stage = ChildStage::HungUp;
            true
        } else {
            false
        }
    }

    /// Wait, releasing the lock, until the child is reaped or `grace` passes.
    #[cfg(unix)]
    fn wait_for_reap<'a>(
        &self,
        stage: MutexGuard<'a, ChildStage>,
        grace: Duration,
    ) -> MutexGuard<'a, ChildStage> {
        self.reaped
            .wait_timeout_while(stage, grace, |stage| *stage != ChildStage::Reaped)
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Hang the child up because its pane closed, then wait up to `grace` for
    /// the child-watcher thread to reap it, and kill it if it is still
    /// running.
    ///
    /// `child` is the pid of the process the pane spawned, the session leader
    /// of its terminal. `foreground` is the terminal's foreground process
    /// group, read from the master before it is dropped. It gets `SIGHUP` as
    /// well when it is not the child's own group: a program such as `su` that
    /// blocks `SIGHUP` would otherwise leave the shell it started running.
    /// The child also gets `SIGCONT`, as the kernel sends the session leader
    /// on a hangup, so a stopped child can act on the `SIGHUP`.
    ///
    /// Signals go out under the lock the child-watcher thread takes to record
    /// the reap, so a child recorded as reaped is never signalled. The watcher
    /// reaps before it takes that lock, which leaves a window of a few
    /// instructions in which the pid is free but not yet recorded as such. On
    /// Linux and macOS a freed pid is not handed out again that fast: pids are
    /// allocated in sequence up to the system maximum before any is reused.
    #[cfg(unix)]
    pub fn hang_up(
        &self,
        child: Option<nix::unistd::Pid>,
        foreground: Option<nix::unistd::Pid>,
        grace: Duration,
    ) -> HangupOutcome {
        self.hang_up_locked(self.lock(), child, foreground, grace)
    }

    /// [`Self::hang_up`] with the lock already taken; the guard is held while
    /// the signals go out and released only while waiting.
    #[cfg(unix)]
    fn hang_up_locked(
        &self,
        mut stage: MutexGuard<'_, ChildStage>,
        child: Option<nix::unistd::Pid>,
        foreground: Option<nix::unistd::Pid>,
        grace: Duration,
    ) -> HangupOutcome {
        if !Self::close(&mut stage) {
            return HangupOutcome::NotNeeded;
        }
        send_hangup(child, foreground);
        kill_unless_reaped(self.wait_for_reap(stage, grace), child, grace)
    }
}

/// Send what the kernel sends on a hangup: `SIGHUP` to the foreground process
/// group when it is not the child's own, then `SIGHUP` and `SIGCONT` to the
/// child. The caller holds the teardown lock.
#[cfg(unix)]
fn send_hangup(child: Option<nix::unistd::Pid>, foreground: Option<nix::unistd::Pid>) {
    use nix::sys::signal::{Signal, kill, killpg};

    if let Some(group) = foreground
        && group.as_raw() > 1
        && Some(group) != child
        && let Err(e) = killpg(group, Signal::SIGHUP)
    {
        debug!("SIGHUP to the foreground process group failed: {e}");
    }
    if let Some(pid) = child {
        if let Err(e) = kill(pid, Signal::SIGHUP) {
            debug!("SIGHUP to the child failed: {e}");
        }
        let _ = kill(pid, Signal::SIGCONT);
    }
}

/// After the grace period: report the reap, or send `SIGKILL` to a child that
/// is still running. Takes the guard so the kill goes out before the
/// child-watcher thread can record a reap.
#[cfg(unix)]
fn kill_unless_reaped(
    stage: MutexGuard<'_, ChildStage>,
    child: Option<nix::unistd::Pid>,
    grace: Duration,
) -> HangupOutcome {
    use nix::sys::signal::{Signal, kill};

    if *stage == ChildStage::Reaped {
        return HangupOutcome::Exited;
    }
    if let Some(pid) = child {
        debug!("Child still running {grace:?} after its pane closed; killing it");
        if let Err(e) = kill(pid, Signal::SIGKILL) {
            debug!("SIGKILL to the child failed: {e}");
        }
    }
    drop(stage);
    HangupOutcome::Killed
}

/// Real-PTY tests of closing a pane while its shell is still running.
///
/// They spawn a shell through [`run_terminal`] and tear the pane
/// down the way the PTY consumer thread does when the GUI drops the pane: set
/// the reader shutdown flag, drop the output receiver, drop every write
/// sender. Every child starts in `/` (see the echo-off tests in `pty.rs`).
#[cfg(all(test, unix))]
mod pane_close_tests {
    use crate::io::pty::{PtySpawnConfig, ReplyQueue, RunTerminalResult, run_terminal};
    use crate::io::{ChildExitStatus, PtyRead, PtyWrite, SudoTerminfo, TermProgramEnv};
    use crossbeam_channel::{Receiver, Sender};
    use freminal_common::{pty_write::FreminalTerminalSize, term_name::TermName};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    /// Upper bound on every wait in these tests; never a pause.
    const DEADLINE: Duration = Duration::from_secs(10);

    struct Pane {
        result: RunTerminalResult,
        write_tx: Sender<PtyWrite>,
        reply_tx: Sender<PtyWrite>,
        read_rx: Receiver<PtyRead>,
        output: Vec<u8>,
    }

    impl Pane {
        fn spawn(program: &str, args: &[&str]) -> Self {
            let (write_tx, write_rx) = crossbeam_channel::unbounded::<PtyWrite>();
            let (reply_tx, reply_rx) = crossbeam_channel::bounded::<PtyWrite>(1);
            let (send_tx, read_rx) = crossbeam_channel::unbounded::<PtyRead>();
            let spawn_cfg = PtySpawnConfig {
                command: Some((
                    String::from(program),
                    args.iter().map(|a| String::from(*a)).collect(),
                )),
                shell: None,
                cwd: Some(std::path::Path::new("/")),
                extra_env: None,
                term: &TermName::default(),
                term_program: TermProgramEnv::Omit,
                sudo_terminfo: SudoTerminfo::Unchanged,
            };
            let Ok(result) = run_terminal(
                write_rx,
                ReplyQueue {
                    rx: reply_rx,
                    queued_bytes: Arc::new(AtomicUsize::new(0)),
                    pending_resize: Arc::new(arc_swap::ArcSwapOption::const_empty()),
                },
                send_tx,
                spawn_cfg,
                None,
                &FreminalTerminalSize {
                    width: 80,
                    height: 24,
                    pixel_width: 0,
                    pixel_height: 0,
                },
                0,
            ) else {
                panic!("run_terminal failed to spawn {program}");
            };
            Self {
                result,
                write_tx,
                reply_tx,
                read_rx,
                output: Vec::new(),
            }
        }

        fn type_text(&self, text: &str) {
            if self
                .write_tx
                .send(PtyWrite::Write(text.as_bytes().to_vec()))
                .is_err()
            {
                panic!("the pane's writer thread is gone");
            }
        }

        /// Read output until it contains `needle` after everything already
        /// matched, or panic at the deadline.
        fn wait_for_output(&mut self, needle: &str) {
            let start = self.output.len();
            let deadline = Instant::now() + DEADLINE;
            loop {
                if self.output[start..]
                    .windows(needle.len())
                    .any(|w| w == needle.as_bytes())
                {
                    return;
                }
                let left = deadline.saturating_duration_since(Instant::now());
                match self.read_rx.recv_timeout(left) {
                    Ok(read) => self.output.extend_from_slice(&read.buf[..read.read_amount]),
                    Err(e) => panic!(
                        "waiting for {needle:?}: {e}; output so far {:?}",
                        String::from_utf8_lossy(&self.output)
                    ),
                }
            }
        }

        /// Close the pane the way the PTY consumer thread does when the GUI
        /// drops it, and return how the child ended, or `None` if it was still
        /// running at the deadline.
        fn close(self) -> Option<ChildExitStatus> {
            let Self {
                result,
                write_tx,
                reply_tx,
                read_rx,
                ..
            } = self;
            result.reader_shutdown.store(true, Ordering::Release);
            drop(read_rx);
            drop(write_tx);
            drop(reply_tx);
            let status = result.child_exit_rx.recv_timeout(DEADLINE).ok();
            if status.is_none()
                && let Some(pid) = result.child_pid.and_then(|p| i32::try_from(p).ok())
            {
                // Do not leave the shell behind when the assertion fails.
                let _ = nix::sys::signal::kill(
                    nix::unistd::Pid::from_raw(pid),
                    nix::sys::signal::Signal::SIGKILL,
                );
            }
            status
        }
    }

    // A line typed but not entered must not reach the program as a line when
    // the pane closes. The child reads with echo off, the way `ssh` or `tmux`
    // pass keystrokes on: it writes nothing back, so the pane's reader stays
    // blocked and nothing but freminal's own teardown can end the child.
    // Writing a newline and the end-of-file character into the terminal on
    // close used to hand the program the whole line, and it ran it.
    #[test]
    fn closing_a_pane_does_not_send_the_line_being_typed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ran");

        let mut pane = Pane::spawn(
            "/bin/sh",
            &[
                "-c",
                "stty -echo; printf 'rea''dy\\n'; IFS= read -r line; eval \"$line\"",
            ],
        );
        pane.wait_for_output("ready");
        pane.type_text(&format!("touch {}", marker.display()));

        let status = pane.close();

        assert!(status.is_some(), "the child must end when its pane closes");
        assert!(
            !marker.exists(),
            "closing the pane sent the unfinished line to the program"
        );
    }

    // A line typed at the prompt but not entered must not run when the pane
    // closes. Writing a newline and the end-of-file character into the
    // terminal on close used to submit it, so the shell ran the command and
    // only then exited.
    #[test]
    fn closing_a_pane_does_not_run_the_line_being_typed() {
        let dir = tempfile::tempdir().expect("tempdir");
        let marker = dir.path().join("ran");

        let mut pane = Pane::spawn("bash", &["--norc", "--noprofile", "-i"]);
        pane.type_text("PS1='rea''dy> '\n");
        pane.wait_for_output("ready> ");
        let typed = format!("touch {}", marker.display());
        pane.type_text(&typed);
        // Readline echoes the line once it has read it, so the shell holds
        // the whole partial line when the pane closes.
        pane.wait_for_output(&typed);

        let status = pane.close();

        assert!(status.is_some(), "the shell must end when its pane closes");
        assert!(
            !marker.exists(),
            "closing the pane ran the unfinished command line"
        );
    }
}

#[cfg(test)]
mod teardown_state_tests {
    use super::{ChildTeardown, Hangup, log_child_exit};
    use crate::io::ChildExitStatus;
    use tracing::Level;

    #[test]
    fn an_exit_freminal_caused_logs_at_debug_and_any_other_at_info() {
        assert_eq!(Hangup::SentOnClose.exit_log_level(), Level::DEBUG);
        assert_eq!(Hangup::NotSent.exit_log_level(), Level::INFO);
    }

    #[test]
    fn the_exit_log_uses_freminals_reading_of_the_status_at_the_chosen_level() {
        let events = crate::log_capture::capture(|| {
            log_child_exit(ChildExitStatus::Signalled(1), Hangup::SentOnClose);
            log_child_exit(ChildExitStatus::Exited(0), Hangup::NotSent);
        });
        let levels: Vec<Level> = events.iter().map(|(level, _)| *level).collect();
        assert_eq!(levels, vec![Level::DEBUG, Level::INFO]);
        assert!(
            events[0].1.contains("[process exited with signal SIGHUP]")
                || events[0].1.contains("[process exited with signal 1]"),
            "{events:?}"
        );
        assert!(
            events[1].1.contains("[process exited with status 0]"),
            "{events:?}"
        );
    }

    #[test]
    fn a_child_reaped_without_a_close_was_not_hung_up() {
        let teardown = ChildTeardown::default();
        assert_eq!(teardown.mark_reaped(), Hangup::NotSent);
    }

    #[test]
    fn a_child_whose_output_ended_is_not_hung_up_on_close() {
        let teardown = ChildTeardown::default();
        teardown.output_ended();
        assert!(!ChildTeardown::close(&mut teardown.lock()));
        assert_eq!(teardown.mark_reaped(), Hangup::NotSent);
    }

    #[test]
    fn a_child_reaped_before_the_close_is_not_hung_up() {
        let teardown = ChildTeardown::default();
        let _ = teardown.mark_reaped();
        assert!(!ChildTeardown::close(&mut teardown.lock()));
    }

    #[test]
    fn a_running_child_is_hung_up_on_close_and_its_exit_is_marked() {
        let teardown = ChildTeardown::default();
        assert!(ChildTeardown::close(&mut teardown.lock()));
        // A second close finds nothing left to do.
        assert!(!ChildTeardown::close(&mut teardown.lock()));
        assert_eq!(teardown.mark_reaped(), Hangup::SentOnClose);
    }

    #[test]
    fn output_ending_after_the_close_keeps_the_hangup_mark() {
        let teardown = ChildTeardown::default();
        assert!(ChildTeardown::close(&mut teardown.lock()));
        teardown.output_ended();
        assert_eq!(teardown.mark_reaped(), Hangup::SentOnClose);
    }
}

/// [`ChildTeardown::hang_up`] against real processes. A thread stands in for
/// the child-watcher: it reaps the child and records the reap.
#[cfg(all(test, unix))]
mod hang_up_tests {
    use super::{ChildTeardown, Hangup, HangupOutcome};
    use nix::unistd::Pid;
    use std::io::{BufRead, BufReader};
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, ExitStatus, Stdio};
    use std::sync::Arc;
    use std::time::Duration;

    /// Upper bound on every wait in these tests; never a pause.
    const DEADLINE: Duration = Duration::from_secs(10);

    /// Spawn `sh -c script`, wait for the script to print a line (its sign
    /// that it is ready), and start a watcher thread that reaps it.
    fn spawn_ready(
        script: &str,
        teardown: &Arc<ChildTeardown>,
    ) -> (Pid, crossbeam_channel::Receiver<(ExitStatus, Hangup)>) {
        let Ok(mut child) = Command::new("/bin/sh")
            .args(["-c", script])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
        else {
            panic!("failed to spawn /bin/sh");
        };
        let Some(stdout) = child.stdout.take() else {
            panic!("the child's stdout must be piped");
        };
        let mut line = String::new();
        assert!(
            BufReader::new(stdout).read_line(&mut line).is_ok(),
            "failed to read the ready line"
        );
        assert_eq!(line.trim(), "ready");
        let Ok(raw) = i32::try_from(child.id()) else {
            panic!("pid {} does not fit an i32", child.id());
        };
        let pid = Pid::from_raw(raw);
        let (tx, rx) = crossbeam_channel::bounded(1);
        let watcher = Arc::clone(teardown);
        std::thread::spawn(move || {
            let Ok(status) = child.wait() else {
                panic!("failed to wait on the child");
            };
            let hangup = watcher.mark_reaped();
            let _ = tx.send((status, hangup));
        });
        (pid, rx)
    }

    #[test]
    fn a_child_that_exits_on_sighup_is_reaped_within_the_grace_period() {
        let teardown = Arc::new(ChildTeardown::default());
        let (pid, reaped) = spawn_ready("echo ready; exec sleep 600", &teardown);

        let outcome = teardown.hang_up(Some(pid), None, DEADLINE);

        assert_eq!(outcome, HangupOutcome::Exited);
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        assert_eq!(status.signal(), Some(nix::libc::SIGHUP));
        assert_eq!(hangup, Hangup::SentOnClose);
    }

    #[test]
    fn a_child_that_ignores_sighup_is_killed_after_the_grace_period() {
        let teardown = Arc::new(ChildTeardown::default());
        // An ignored signal stays ignored across `exec`.
        let (pid, reaped) = spawn_ready("trap '' HUP; echo ready; exec sleep 600", &teardown);

        let outcome = teardown.hang_up(Some(pid), None, Duration::from_millis(100));

        assert_eq!(outcome, HangupOutcome::Killed);
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        assert_eq!(status.signal(), Some(nix::libc::SIGKILL));
        assert_eq!(hangup, Hangup::SentOnClose);
    }

    #[test]
    fn a_child_that_was_already_reaped_is_not_signalled() {
        let teardown = Arc::new(ChildTeardown::default());
        let (pid, reaped) = spawn_ready("echo ready", &teardown);
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        assert!(status.success());
        assert_eq!(hangup, Hangup::NotSent);

        assert_eq!(
            teardown.hang_up(Some(pid), None, DEADLINE),
            HangupOutcome::NotNeeded
        );
    }

    // A child that defers `SIGHUP` while it waits for a foreground job in its
    // own process group, as `su` does with the shell it started, only ends
    // once that job does. The job is reached only through the terminal's
    // foreground process group; without that signal the child would outlive
    // the whole grace period and be killed.
    #[test]
    fn the_terminals_foreground_group_is_hung_up_too() {
        use portable_pty::{CommandBuilder, PtySize, native_pty_system};

        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty");
        // `set -m` gives the foreground job its own process group and makes
        // it the terminal's foreground group. A trap with a handler, unlike
        // an ignored signal, is not inherited by `sleep`.
        let mut cmd = CommandBuilder::new("/bin/sh");
        cmd.args(["-c", "trap 'exit 0' HUP; set -m; sleep 600; exit 0"])
            .expect("args");
        cmd.cwd("/");
        let mut child = pair.slave.spawn_command(cmd).expect("spawn");
        drop(pair.slave);
        let child_pid =
            Pid::from_raw(i32::try_from(child.process_id().expect("pid")).expect("pid fits i32"));

        // Wait until `sleep` holds the foreground, bounded by the deadline.
        let deadline = std::time::Instant::now() + DEADLINE;
        let foreground = loop {
            match pair.master.process_group_leader() {
                Some(group) if group != child_pid.as_raw() => break Pid::from_raw(group),
                _ => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "the foreground job never took the terminal"
                    );
                    std::thread::yield_now();
                }
            }
        };

        let teardown = Arc::new(ChildTeardown::default());
        let (tx, reaped) = crossbeam_channel::bounded(1);
        let watcher = Arc::clone(&teardown);
        std::thread::spawn(move || {
            let status = child.wait().expect("wait");
            let _ = tx.send((status, watcher.mark_reaped()));
        });

        let outcome = teardown.hang_up(Some(child_pid), Some(foreground), DEADLINE);

        assert_eq!(outcome, HangupOutcome::Exited);
        let (status, hangup) = reaped.recv_timeout(DEADLINE).expect("reaped");
        assert_eq!(status.exit_code(), 0, "{status:?}");
        assert_eq!(hangup, Hangup::SentOnClose);
    }
}
