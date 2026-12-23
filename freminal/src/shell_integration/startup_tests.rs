// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Runs the bundled bash integration for real, started the way freminal starts
//! it, and checks which startup files it reads and in which order.
//!
//! A login bash is `bash --posix --login -i` with `ENV` naming the script: the
//! script is then the only thing bash reads, so it must read the system profile
//! and the first personal login file itself.  The system profile is the one
//! file name in the script that a test cannot fake from outside, so the login
//! tests run a copy of the script in which that single reference names a fake
//! file.  A non-login bash is `bash --rcfile <script> -i`: bash has already read
//! its own system bashrc, which the tests model by a line in a generated rcfile
//! that runs a fake one, and the script reads `~/.bashrc`.
//!
//! Every fixture startup file appends its own name to a log, so order and
//! counts are asserted exactly.  Nothing here reads the host's `/etc` files as
//! input: the real system bashrc that a non-login bash on the build host reads
//! first is neutralised by the rcfile's resets.
//!
//! A bash that is not installed is skipped with a visible message.

use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::sync_to_disk;
use super::test_shells::{BASH_STATE_RESET, HostStartup, TestShell, isolate_shell_env, quote};

/// Temporary directory holding a fake home, the synced scripts, the fake system
/// files and the log the fixture startup files append to.
struct Fixture {
    tmp: freminal_common::test_temp::TempDir,
    home: PathBuf,
    log: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        assert!(!sync_to_disk(&tmp.path().join("resources")).has_errors());
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).expect("mkdir home");
        let log = tmp.path().join("startup.log");
        Self { tmp, home, log }
    }

    fn script(&self) -> PathBuf {
        self.tmp
            .path()
            .join("resources")
            .join(TestShell::Bash.script())
    }

    /// The shell line that records `name` in the log.
    fn log_line(&self, name: &str) -> String {
        format!(
            "printf '%s\\n' {} >> {}\n",
            quote(name),
            quote(&self.log.display().to_string())
        )
    }

    /// A startup file in the fake home that logs its own name, then runs `body`.
    fn home_file(&self, name: &str, body: &str) -> PathBuf {
        let path = self.home.join(name);
        std::fs::write(&path, format!("{}{body}\n", self.log_line(name))).expect("write home file");
        path
    }

    /// The fake system profile: logs `profile` and reports the shell's pid.
    fn system_profile(&self) -> PathBuf {
        let path = self.tmp.path().join("host-etc").join("profile");
        std::fs::create_dir_all(path.parent().expect("host-etc dir")).expect("mkdir host-etc");
        std::fs::write(
            &path,
            format!("{}printf '\\nPID:%s\\n' \"$$\"\n", self.log_line("profile")),
        )
        .expect("write system profile");
        path
    }

    /// The script with its one reference to the system profile naming `profile`.
    fn login_script(&self, profile: &Path) -> PathBuf {
        let original = std::fs::read_to_string(self.script()).expect("read script");
        assert_eq!(
            original.matches("/etc/profile").count(),
            1,
            "the script must name the system profile exactly once"
        );
        let copy = self.tmp.path().join("login-init.bash");
        std::fs::write(
            &copy,
            original.replace("/etc/profile", &quote(&profile.display().to_string())),
        )
        .expect("write script copy");
        copy
    }

    fn logged(&self) -> Vec<String> {
        std::fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// The user's own `ENV` as freminal passes it: `None` leaves the sentinel
    /// unset.
    fn login_command(&self, saved_env: Option<&str>) -> Command {
        let script = self.login_script(&self.system_profile());
        let mut command = Command::new(TestShell::Bash.program());
        // The shared isolation removes `ENV`, so it comes first.
        self.common_env(&mut command);
        command
            .args(["--posix", "--login", "-i"])
            .env("ENV", script)
            .env("__FREMINAL_BASH_RESTORE_ENV", "1");
        match saved_env {
            Some(value) => command.env("__FREMINAL_BASH_ENV", value),
            None => command.env_remove("__FREMINAL_BASH_ENV"),
        };
        command
    }

    /// `bash --rcfile` with an rcfile that, like an interactive non-login bash,
    /// first runs the fake system bashrc `system_bashrc` (when given), then
    /// resets what the host's real one may have left, then sources the script.
    fn non_login_command(&self, system_bashrc: Option<&str>) -> Command {
        let system_line = system_bashrc.map_or_else(String::new, |snippet| {
            HostStartup::File(snippet).install(TestShell::Bash, self.tmp.path())
        });
        let rcfile = self.tmp.path().join("rcfile");
        std::fs::write(
            &rcfile,
            format!(
                "{system_line}\n{BASH_STATE_RESET}. {}\nprintf '\\nPID:%s\\n' \"$$\"\n",
                quote(&self.script().display().to_string())
            ),
        )
        .expect("write rcfile");
        let mut command = Command::new(TestShell::Bash.program());
        command
            .arg("--rcfile")
            .arg(&rcfile)
            .arg("-i")
            .env_remove("__FREMINAL_BASH_ENV")
            .env_remove("__FREMINAL_BASH_RESTORE_ENV");
        self.common_env(&mut command);
        command
    }

    fn common_env(&self, command: &mut Command) {
        command
            .env("HOME", &self.home)
            .env("LC_ALL", "C")
            .env("TERM_PROGRAM", "freminal")
            .env_remove("PROMPT_COMMAND")
            .env_remove("TERMINFO")
            .env_remove("FREMINAL_SHELL_FEATURES");
        isolate_shell_env(command);
    }

    /// The fake system bashrc: logs `sysbashrc`.
    fn system_bashrc_snippet(&self) -> String {
        self.log_line("sysbashrc")
    }

    fn fake_system_bashrc_path(&self) -> PathBuf {
        HostStartup::path(TestShell::Bash, self.tmp.path())
    }
}

/// Runs `command` with `input` on stdin and returns stdout and stderr merged in
/// the order the shell wrote them, so a prompt (stderr) and the markers around
/// it keep their place.
fn run(mut command: Command, input: &str) -> String {
    let (mut reader, writer) = std::io::pipe().expect("pipe");
    command
        .stdin(Stdio::piped())
        .stdout(writer.try_clone().expect("clone pipe"))
        .stderr(writer);
    let mut child = command.spawn().expect("spawn bash");
    // The command owns the write ends; the reader sees end of file only once
    // they are closed.
    drop(command);
    let mut stdin = child.stdin.take().expect("stdin");
    // A shell that exits early closes the pipe; the output says why.
    let _ = stdin.write_all(input.as_bytes());
    drop(stdin);
    let mut bytes = Vec::new();
    reader.read_to_end(&mut bytes).expect("read output");
    child.wait().expect("wait for bash");
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The payload of every OSC 133 sequence in `output`, in order
/// (`A;aid=...`, `D;1;aid=...`).
fn osc133_payloads(output: &str) -> Vec<String> {
    output
        .split("\x1b]133;")
        .skip(1)
        .filter_map(|chunk| chunk.split('\x07').next().map(str::to_owned))
        .collect()
}

/// Drops a repeated `A`, `B` pair.  Bash 3.2 redraws the prompt once when it
/// reads typed lines, repeating the pair; a repeated `A` is the redraw freminal
/// already treats as a no-op.
fn collapse_redraws(payloads: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for payload in payloads {
        out.push(payload);
        if let [.., a1, b1, a2, b2] = out.as_slice()
            && a1.starts_with("A;")
            && b1.starts_with("B;")
            && a1 == a2
            && b1 == b2
        {
            out.truncate(out.len() - 2);
        }
    }
    out
}

/// The pid the shell reported with `PID:<n>`.
fn reported_pid(output: &str) -> String {
    output
        .lines()
        .find_map(|l| l.strip_prefix("PID:"))
        .unwrap_or_else(|| panic!("no PID line in {output:?}"))
        .trim()
        .to_owned()
}

/// The text after `tag` up to the end of its line.
fn tagged<'a>(output: &'a str, tag: &str) -> &'a str {
    let rest = output
        .split_once(tag)
        .unwrap_or_else(|| panic!("no {tag} in {output:?}"))
        .1;
    rest.lines().next().unwrap_or_default()
}

/// One typed `false` gives the normal marker sequence with one aid, the shell's.
fn assert_markers_for_false(output: &str, context: &str) {
    let aid = format!("aid=freminal-{}", reported_pid(output));
    assert_eq!(
        collapse_redraws(osc133_payloads(output)),
        vec![
            format!("A;{aid}"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;1;{aid}"),
            format!("A;{aid}"),
            format!("B;{aid}"),
        ],
        "{context}: unexpected markers in {output:?}"
    );
}

fn bash_available() -> bool {
    if TestShell::Bash.is_installed() {
        true
    } else {
        eprintln!("SKIP: bash is not installed");
        false
    }
}

fn logged_names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// A login shell reads the system profile, then only the first personal login
/// file that exists, and never `~/.bashrc` unless that file sources it.
#[test]
fn login_reads_the_system_profile_then_the_first_personal_login_file() {
    if !bash_available() {
        return;
    }
    // (personal files present, what is read)
    let cases: [(&[&str], &[&str]); 5] = [
        (&[".bash_profile"], &["profile", ".bash_profile"]),
        (&[".bash_login"], &["profile", ".bash_login"]),
        (&[".profile"], &["profile", ".profile"]),
        (
            &[".bash_profile", ".bash_login", ".profile"],
            &["profile", ".bash_profile"],
        ),
        (&[], &["profile"]),
    ];
    for (present, expected) in cases {
        let fixture = Fixture::new();
        for name in present {
            fixture.home_file(name, "");
        }
        // Present but never read: a login bash does not read it by itself.
        fixture.home_file(".bashrc", "");
        let output = run(fixture.login_command(None), "false\n");
        assert_eq!(
            fixture.logged(),
            logged_names(expected),
            "personal files {present:?}: {output:?}"
        );
    }
}

/// The login file the script picks may source `~/.bashrc` itself, as most
/// skeletons do; then it runs once, after the file that named it.
#[test]
fn login_file_that_sources_bashrc_runs_it_once() {
    if !bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", ". \"$HOME/.bashrc\"");
    fixture.home_file(".bashrc", "");
    let output = run(fixture.login_command(None), "false\n");
    assert_eq!(
        fixture.logged(),
        logged_names(&["profile", ".bash_profile", ".bashrc"]),
        "{output:?}"
    );
}

/// An existing `~/.bash_profile` that bash cannot open still ends the search
/// (bash's rule is "the open did not fail with no such file"), and bash's own
/// error for it shows.
#[test]
fn login_unreadable_bash_profile_stops_the_search_and_its_error_shows() {
    if !bash_available() {
        return;
    }
    let fixture = Fixture::new();
    let unreadable = fixture.home_file(".bash_profile", "");
    fixture.home_file(".bash_login", "");
    std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o000)).expect("chmod");
    if std::fs::File::open(&unreadable).is_ok() {
        eprintln!("SKIP: a mode 000 file is still readable (running as root)");
        return;
    }
    // Nothing was logged by the unreadable file, so the log shows only what ran.
    let output = run(fixture.login_command(None), "false\n");
    assert_eq!(
        fixture.logged(),
        logged_names(&["profile"]),
        ".bash_login must not be read: {output:?}"
    );
    assert!(
        output.contains(&unreadable.display().to_string()),
        "bash's error for the unreadable file is missing from {output:?}"
    );
}

/// A dangling `~/.bash_profile` is "no such file" to bash, so the search goes
/// on to `~/.bash_login`.
#[test]
fn login_dangling_bash_profile_does_not_stop_the_search() {
    if !bash_available() {
        return;
    }
    let fixture = Fixture::new();
    std::os::unix::fs::symlink(
        fixture.home.join("missing-target"),
        fixture.home.join(".bash_profile"),
    )
    .expect("symlink");
    fixture.home_file(".bash_login", "");
    let output = run(fixture.login_command(None), "false\n");
    assert_eq!(
        fixture.logged(),
        logged_names(&["profile", ".bash_login"]),
        "{output:?}"
    );
}

/// A login shell started the product way emits the normal markers, one aid.
#[test]
fn login_markers_are_the_normal_sequence_with_one_aid() {
    if !bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "");
    let output = run(fixture.login_command(None), "false\n");
    assert_markers_for_false(&output, "login");
}

/// How a non-login bash comes to run the system bashrc.
enum Setup {
    /// Compiled in (Debian, Arch, NixOS): bash reads it before the rcfile.
    BuiltIn,
    /// Not compiled in (Fedora): the skeleton `~/.bashrc` sources it.
    SourcedByBashrc,
    /// Compiled in, and the user has no `~/.bashrc`.
    NoBashrc,
}

/// Without a system bashrc of its own, a non-login shell reads `~/.bashrc`; with
/// one (Debian, Arch, NixOS build it into bash) it reads that first.  A skeleton
/// `~/.bashrc` that sources the system file (Fedora) runs it once.  The markers
/// are the same in every case.
#[test]
fn non_login_reads_the_system_bashrc_then_bashrc_and_runs_neither_twice() {
    if !bash_available() {
        return;
    }
    let cases = [
        (Setup::BuiltIn, vec!["sysbashrc", ".bashrc"]),
        (
            Setup::SourcedByBashrc,
            vec![".bashrc", "sysbashrc", "bashrc-rest"],
        ),
        (Setup::NoBashrc, vec!["sysbashrc"]),
    ];
    for (setup, expected) in cases {
        let fixture = Fixture::new();
        let snippet = fixture.system_bashrc_snippet();
        let (system, bashrc) = match setup {
            Setup::BuiltIn => (Some(snippet.as_str()), Some(String::new())),
            Setup::SourcedByBashrc => {
                // The Fedora skeleton sources the system file first and then
                // goes on with its own lines.  The fake file is written by
                // the install call below, which this case does not make.
                let path = fixture.fake_system_bashrc_path();
                std::fs::create_dir_all(path.parent().expect("host-etc dir")).expect("mkdir");
                std::fs::write(&path, &snippet).expect("write system bashrc");
                (
                    None,
                    Some(format!(
                        ". {}\n{}",
                        quote(&path.display().to_string()),
                        fixture.log_line("bashrc-rest")
                    )),
                )
            }
            Setup::NoBashrc => (Some(snippet.as_str()), None),
        };
        if let Some(body) = bashrc {
            fixture.home_file(".bashrc", &body);
        }
        let output = run(fixture.non_login_command(system), "false\n");
        assert_eq!(fixture.logged(), logged_names(&expected), "{output:?}");
        assert_markers_for_false(&output, "non-login");
    }
}

/// An error in the login file is shown, not silenced, and the integration still
/// installs.
#[test]
fn login_startup_file_errors_are_visible_and_the_integration_still_installs() {
    if !bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "no_such_command_in_bash_profile");
    let output = run(fixture.login_command(None), "false\n");
    assert!(
        output.contains("no_such_command_in_bash_profile"),
        "login: the error is missing from {output:?}"
    );
    assert_markers_for_false(&output, "login with a failing .bash_profile");
}

/// An error in `~/.bashrc` is shown, not silenced, and the integration still
/// installs.
#[test]
fn non_login_startup_file_errors_are_visible_and_the_integration_still_installs() {
    if !bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bashrc", "no_such_command_in_bashrc");
    let output = run(fixture.non_login_command(None), "false\n");
    assert!(
        output.contains("no_such_command_in_bashrc"),
        "non-login: the error is missing from {output:?}"
    );
    assert_markers_for_false(&output, "non-login with a failing .bashrc");
}

/// A pane whose environment replaces `TERM_PROGRAM` still gets the injected
/// launch.  The shell must read its startup files all the same, and the
/// integration must install nothing and emit no markers.
#[test]
fn startup_files_are_read_when_term_program_is_not_freminal() {
    if !bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "");
    let mut command = fixture.login_command(None);
    command.env("TERM_PROGRAM", "other");
    let output = run(command, "false\n");
    assert_eq!(
        fixture.logged(),
        logged_names(&["profile", ".bash_profile"]),
        "login: {output:?}"
    );
    assert!(
        osc133_payloads(&output).is_empty(),
        "login: markers emitted under another terminal: {output:?}"
    );

    let fixture = Fixture::new();
    fixture.home_file(".bashrc", "");
    let mut command = fixture.non_login_command(Some(&fixture.system_bashrc_snippet()));
    command.env("TERM_PROGRAM", "other");
    let output = run(command, "false\n");
    assert_eq!(
        fixture.logged(),
        logged_names(&["sysbashrc", ".bashrc"]),
        "non-login: {output:?}"
    );
    assert!(
        osc133_payloads(&output).is_empty(),
        "non-login: markers emitted under another terminal: {output:?}"
    );
}

/// The session gets the user's `ENV` back (or none), exported, and neither
/// sentinel survives.
#[test]
fn login_restores_or_unsets_env_and_drops_both_sentinels() {
    if !bash_available() {
        return;
    }
    // (the user's ENV as freminal saved it, what the session sees)
    let cases: [(Option<&str>, &str); 3] = [
        (Some("/some/file"), "set:/some/file"),
        (None, ""),
        (Some(""), "set:"),
    ];
    let input = "printf 'T1:%s\\n' \"${ENV+set:}${ENV}\"\n\
                 bash -c 'printf \"T2:%s\\n\" \"${ENV+set:}${ENV}\"'\n\
                 printf 'T3:%s\\n' \"${__FREMINAL_BASH_ENV+set}${__FREMINAL_BASH_RESTORE_ENV+set}\"\n\
                 bash -c 'printf \"T4:%s\\n\" \"${__FREMINAL_BASH_ENV+set}${__FREMINAL_BASH_RESTORE_ENV+set}\"'\n";
    for (saved, seen) in cases {
        let fixture = Fixture::new();
        let output = run(fixture.login_command(saved), input);
        assert_eq!(tagged(&output, "T1:"), seen, "saved {saved:?}: {output:?}");
        assert_eq!(
            tagged(&output, "T2:"),
            seen,
            "saved {saved:?}: ENV must be exported: {output:?}"
        );
        assert_eq!(
            tagged(&output, "T3:"),
            "",
            "saved {saved:?}: sentinels left in the session: {output:?}"
        );
        assert_eq!(
            tagged(&output, "T4:"),
            "",
            "saved {saved:?}: sentinels exported to children: {output:?}"
        );
    }
}

/// An interactive `sh` or `bash --posix` started inside the session must not
/// run the integration again: every marker carries the session shell's aid.
#[test]
fn nested_posix_shells_do_not_run_the_integration_again() {
    if !bash_available() {
        return;
    }
    let has_sh = std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join("sh").is_file()));
    if !has_sh {
        eprintln!("SKIP: no `sh` on PATH");
        return;
    }
    let fixture = Fixture::new();
    let output = run(
        fixture.login_command(None),
        "printf 'echo NESTED_SH\\n' | sh -i\n\
         printf 'echo NESTED_BASH\\n' | bash --posix -i\n",
    );
    for nested in ["NESTED_SH", "NESTED_BASH"] {
        assert!(
            output.contains(nested),
            "the nested shell did not run: {output:?}"
        );
    }
    let payloads = osc133_payloads(&output);
    // The session shell draws the first prompt, so its aid is the first one.
    let first = payloads.first().expect("no markers in the output");
    let (_, outer) = first
        .split_once(";aid=")
        .expect("the first marker carries an aid");
    let outer = format!("aid={outer}");
    for payload in &payloads {
        assert!(
            payload.ends_with(&format!(";{outer}")),
            "marker {payload:?} does not carry the session aid {outer}: {output:?}"
        );
    }
}
