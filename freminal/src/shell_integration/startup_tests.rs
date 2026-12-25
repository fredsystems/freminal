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
//! The non-login tests source the script from a generated rcfile instead of
//! passing it as `--rcfile` themselves, because the host's real system bashrc
//! runs before the rcfile and leaves prompt hooks, traps and options behind: the
//! generated rcfile resets that state, and runs the fake system bashrc in its
//! place, before it sources the script.
//!
//! Every fixture startup file appends its own name to a log, so order and
//! counts are asserted exactly.  Nothing here reads the host's `/etc` files as
//! input: the real system bashrc that a non-login bash on the build host reads
//! first is neutralised by the rcfile's resets.
//!
//! The module covers the shells' startup files, so it also holds the zsh test
//! that an error in the user's `~/.zshenv` (the startup file the zsh integration
//! sources) is shown rather than hidden.
//!
//! A bash that is not installed is skipped with a visible message.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::sync_to_disk;
use super::test_shells::{
    BASH_NO_LINE_EDITING, BASH_STATE_RESET, HostStartup, TestShell, collapse_redraws,
    isolate_shell_env, osc133_payloads, quote, quote_for, reported_pid, utf8_locale,
};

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
            .args(["--posix", "--login", BASH_NO_LINE_EDITING, "-i"])
            .env("ENV", script)
            .env("__FREMINAL_BASH_RESTORE_ENV", "1");
        match saved_env {
            Some(value) => command.env("__FREMINAL_BASH_ENV", value),
            None => command.env_remove("__FREMINAL_BASH_ENV"),
        };
        command
    }

    /// A login launch whose environment exports `BASHOPTS`, as freminal passes
    /// it: the value itself, and a copy in the sentinel the script reads.
    fn login_command_with_bashopts(&self, bashopts: &str) -> Command {
        let mut command = self.login_command(None);
        command
            .env("BASHOPTS", bashopts)
            .env("__FREMINAL_BASH_OPTS", bashopts);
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
            .arg(BASH_NO_LINE_EDITING)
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
            .env_remove("BASHOPTS")
            .env_remove("__FREMINAL_BASH_OPTS")
            .env_remove("HISTFILE")
            .env_remove("MAILCHECK")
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

/// The text after the last `tag` up to the end of its line.
///
/// A tag must reach the output only as the shell prints it: the commands the
/// tests type are built so that their own text never contains the tag (see
/// [`print_tagged`]), because a shell that echoes its input would otherwise
/// satisfy the check without running the command.
fn tagged<'a>(output: &'a str, tag: &str) -> &'a str {
    let rest = output
        .rsplit_once(tag)
        .unwrap_or_else(|| panic!("no {tag} in {output:?}"))
        .1;
    rest.lines().next().unwrap_or_default()
}

/// A typed command line that prints `<name>:<value>`, where `value` is a
/// shell word.  The name's first character is passed as a separate `printf`
/// argument, so `<name>:` exists only in the output, never in the typed text.
fn print_tagged(name: &str, value: &str) -> String {
    let (head, tail) = name.split_at(1);
    format!("printf '{head}%s{tail}:%s\\n' '' {value}\n")
}

/// A typed command line that prints `<name>:on` or `<name>:off` for the
/// `shopt` option `option`, built like [`print_tagged`].
fn print_option_state(name: &str, option: &str) -> String {
    format!(
        "if shopt -q {option}; then __state=on; else __state=off; fi\n{}",
        print_tagged(name, "\"$__state\"")
    )
}

/// One typed `false` gives the normal marker sequence with one aid, the shell's.
fn assert_markers_for_false(output: &str, context: &str) {
    let aid = format!("aid=freminal-{}", reported_pid(output));
    assert_eq!(
        collapse_redraws(osc133_payloads(output)),
        vec![
            format!("A;{aid};cl=line;freminal_move_keys=1"),
            format!("B;{aid}"),
            format!("C;{aid}"),
            format!("D;1;{aid}"),
            format!("A;{aid};cl=line;freminal_move_keys=1"),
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

/// Whether this bash reads `$ENV` when started as an interactive `bash --posix`,
/// which the login launch relies on.  Apple's built-in bash does not, so the
/// login tests skip there.  The fixture builds its marker at run time, so a
/// shell that merely echoed the file's text could not satisfy the check.
fn bash_reads_env_in_posix_mode() -> bool {
    use std::sync::OnceLock;
    static READS_ENV: OnceLock<bool> = OnceLock::new();
    *READS_ENV.get_or_init(|| {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        let env_file = tmp.path().join("probe-env");
        std::fs::write(&env_file, "printf 'ENV%sREAD\\n' _\n").expect("write probe");
        let mut command = Command::new(TestShell::Bash.program());
        command
            .args(["--posix", BASH_NO_LINE_EDITING, "-i"])
            .env("HOME", tmp.path())
            .env("LC_ALL", "C");
        isolate_shell_env(&mut command);
        command.env("ENV", &env_file);
        run(command, "exit\n").contains("ENV_READ")
    })
}

/// [`bash_available`], and the bash reads `$ENV` in POSIX mode: what the tests
/// of the login launch need.
fn login_bash_available() -> bool {
    if !bash_available() {
        return false;
    }
    if bash_reads_env_in_posix_mode() {
        true
    } else {
        // Only Apple's bash is known to ignore `ENV` here; anywhere else a failed
        // probe is a broken harness or bash, not a reason to skip every login test.
        if cfg!(target_os = "macos") {
            eprintln!("SKIP: this bash ignores ENV in POSIX mode (macOS's built-in bash)");
            false
        } else {
            panic!(
                "bash did not read ENV in POSIX mode, which only macOS's built-in bash is known \
                 to do"
            );
        }
    }
}

fn logged_names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

/// A login shell reads the system profile, then only the first personal login
/// file that exists, and never `~/.bashrc` unless that file sources it.
#[test]
fn login_reads_the_system_profile_then_the_first_personal_login_file() {
    if !login_bash_available() {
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
    if !login_bash_available() {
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
    if !login_bash_available() {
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
    if !login_bash_available() {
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
    if !login_bash_available() {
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
    if !login_bash_available() {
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
    if login_bash_available() {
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
    }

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
    if !login_bash_available() {
        return;
    }
    // (the user's ENV as freminal saved it, what the session sees)
    let cases: [(Option<&str>, &str); 3] = [
        (Some("/some/file"), "set:/some/file"),
        (None, ""),
        (Some(""), "set:"),
    ];
    let input = format!(
        "{}bash -c 'printf \"T%s2:%s\\n\" \"\" \"${{ENV+set:}}${{ENV}}\"'\n{}\
         bash -c 'printf \"T%s4:%s\\n\" \"\" \"${{__FREMINAL_BASH_ENV+set}}${{__FREMINAL_BASH_RESTORE_ENV+set}}\"'\n",
        print_tagged("T1", "\"${ENV+set:}${ENV}\""),
        print_tagged(
            "T3",
            "\"${__FREMINAL_BASH_ENV+set}${__FREMINAL_BASH_RESTORE_ENV+set}\""
        ),
    );
    for (saved, seen) in cases {
        let fixture = Fixture::new();
        let output = run(fixture.login_command(saved), &input);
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
    if !login_bash_available() {
        return;
    }
    let has_sh = std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join("sh").is_file()));
    if !has_sh {
        eprintln!("SKIP: no `sh` on PATH");
        return;
    }
    // Where `sh` is dash, the `sh` leg only shows that dash does not run the
    // script; the `bash --posix` leg is the one that catches a leak of `ENV`.
    // Where `sh` is bash (Fedora, macOS, NixOS) both legs do.
    let fixture = Fixture::new();
    let output = run(
        fixture.login_command(None),
        // The nested shell computes the sentinel (`$((1+1))` is 2), so
        // `NESTED_2SH` is in the output only if that shell ran its line.
        "printf 'echo NESTED_$((1+1))SH\\n' | sh -i\n\
         printf 'echo NESTED_$((1+1))BASH\\n' | bash --posix --noediting -i\n",
    );
    for nested in ["NESTED_2SH", "NESTED_2BASH"] {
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
    // The prompt-start marker has the click option after its aid.
    let outer = outer
        .strip_suffix(";cl=line;freminal_move_keys=1")
        .unwrap_or(outer);
    let outer = format!("aid={outer}");
    for payload in &payloads {
        assert!(
            payload.ends_with(&format!(";{outer}"))
                || payload.ends_with(&format!(";{outer};cl=line;freminal_move_keys=1")),
            "marker {payload:?} does not carry the session aid {outer}: {output:?}"
        );
    }
}

/// The major and minor version of the bash under test, from its own
/// `BASH_VERSINFO` ((0, 0) when it cannot be read).
fn bash_version() -> (u32, u32) {
    let mut probe = Command::new(TestShell::Bash.program());
    probe.args([
        "-c",
        r#"printf '%s %s' "${BASH_VERSINFO[0]}" "${BASH_VERSINFO[1]}""#,
    ]);
    isolate_shell_env(&mut probe);
    let output = probe.output().ok();
    let text = output
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    let mut parts = text.split_whitespace().map(str::parse::<u32>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => (major, minor),
        _ => (0, 0),
    }
}

/// The major version of the bash under test (0 when it cannot be read).
fn bash_major_version() -> u32 {
    bash_version().0
}

/// Whether the bash under test has the `inherit_errexit` option (bash 4.4 and
/// later); when it does not, prints a skip message and returns `false`.
fn bash_has_inherit_errexit() -> bool {
    if bash_version() >= (4, 4) {
        true
    } else {
        eprintln!("SKIP: bash older than 4.4 has no inherit_errexit");
        false
    }
}

/// The shell prints `HISTFILE` and `MAILCHECK` after startup.
fn print_history_and_mail() -> String {
    format!(
        "{}{}",
        print_tagged("HF", "\"$HISTFILE\""),
        print_tagged("MC", "\"$MAILCHECK\"")
    )
}

/// Starting in POSIX mode makes bash pick `~/.sh_history` and a mail check of
/// 600 seconds, and leaving POSIX mode does not undo either.  The login shell
/// must have what a login bash without freminal has: `~/.bash_history` and 60.
#[test]
fn login_has_the_normal_history_file_and_mail_check() {
    if !login_bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "");
    let output = run(fixture.login_command(None), &print_history_and_mail());
    assert_eq!(
        tagged(&output, "HF:"),
        fixture.home.join(".bash_history").display().to_string(),
        "{output:?}"
    );
    assert_eq!(tagged(&output, "MC:"), "60", "{output:?}");
}

/// POSIX-mode startup also turns `inherit_errexit` on and `set +o posix` does
/// not undo it; with no `BASHOPTS` in the environment the login shell has it
/// off, as a login bash without freminal does.  `shift_verbose` (off in a
/// normal shell) is off too.
#[test]
fn login_without_bashopts_has_inherit_errexit_and_shift_verbose_off() {
    if !login_bash_available() || !bash_has_inherit_errexit() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "");
    let input = format!(
        "{}{}",
        print_option_state("IE", "inherit_errexit"),
        print_option_state("SV", "shift_verbose")
    );
    let output = run(fixture.login_command(None), &input);
    assert_eq!(
        tagged(&output, "IE:"),
        "off",
        "POSIX-mode startup left inherit_errexit on: {output:?}"
    );
    assert_eq!(tagged(&output, "SV:"), "off", "{output:?}");
}

/// A name in an exported `BASHOPTS` that looks like a `shopt` flag (`-p`) is an
/// unknown name, skipped silently as bash itself skips it: the real options are
/// still applied and no option list is printed at startup.
#[test]
fn login_skips_a_flag_like_name_in_exported_bashopts() {
    if !login_bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "");
    let output = run(
        fixture.login_command_with_bashopts("-p:shift_verbose"),
        &print_option_state("SV", "shift_verbose"),
    );
    assert_eq!(tagged(&output, "SV:"), "on", "{output:?}");
    // `cmdhist` is on by default, so `shopt -s -p` would list it; the typed
    // input never names it.
    assert!(
        !output.contains("cmdhist"),
        "an option list was printed at startup: {output:?}"
    );
}

/// An exported `BASHOPTS` is the user's: its options are on in the login shell
/// before the startup files run, as in a bash started without freminal (which
/// reads `BASHOPTS` at startup).  Names this bash does not know are ignored.
#[test]
fn login_applies_exported_bashopts_before_the_startup_files() {
    if !login_bash_available() {
        return;
    }
    // The `inherit_errexit` part needs bash 4.4 or later (querying the option
    // on an older bash prints "invalid shell option name"); the rest runs on
    // every bash.
    let has_inherit_errexit = bash_has_inherit_errexit();
    let fixture = Fixture::new();
    fixture.home_file(
        ".bash_profile",
        &print_option_state("SVIN", "shift_verbose"),
    );
    let bashopts = if has_inherit_errexit {
        "inherit_errexit:no_such_option:shift_verbose"
    } else {
        "no_such_option:shift_verbose"
    };
    let input = format!(
        "{}{}{}",
        print_option_state("SV", "shift_verbose"),
        if has_inherit_errexit {
            print_option_state("IE", "inherit_errexit")
        } else {
            String::new()
        },
        // The sentinel is gone from the session and from its children.
        print_tagged(
            "SENT",
            "\"${__FREMINAL_BASH_OPTS+set}$(env | grep -c __FREMINAL_BASH_OPTS)\""
        ),
    );
    let output = run(fixture.login_command_with_bashopts(bashopts), &input);
    assert_eq!(
        tagged(&output, "SVIN:"),
        "on",
        "a startup file runs before the options are applied: {output:?}"
    );
    assert_eq!(tagged(&output, "SV:"), "on", "{output:?}");
    if has_inherit_errexit {
        assert_eq!(
            tagged(&output, "IE:"),
            "on",
            "exported inherit_errexit was overridden: {output:?}"
        );
    }
    assert_eq!(
        tagged(&output, "SENT:"),
        "0",
        "the BASHOPTS sentinel is left in the session or exported: {output:?}"
    );
    assert!(
        !output.contains("invalid shell option"),
        "an unknown option name was not skipped silently: {output:?}"
    );
}

/// The non-login launch is not started in POSIX mode: `inherit_errexit` is left
/// as it finds it: one the system bashrc turned on stays on.
#[test]
fn non_login_leaves_inherit_errexit_as_bash_sets_it() {
    if !bash_available() || !bash_has_inherit_errexit() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bashrc", "");
    let output = run(
        fixture.non_login_command(Some("shopt -s inherit_errexit\n")),
        &print_option_state("IE", "inherit_errexit"),
    );
    assert_eq!(tagged(&output, "IE:"), "on", "{output:?}");
}

/// A value the user's environment exported is theirs, not a POSIX-mode default,
/// and is kept; so is one a startup file sets (the reset runs first).
#[test]
fn login_keeps_exported_and_startup_file_history_and_mail_values() {
    if !login_bash_available() {
        return;
    }
    let sh_history = |fixture: &Fixture| fixture.home.join(".sh_history").display().to_string();

    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "");
    let mut command = fixture.login_command(None);
    command
        .env("HISTFILE", sh_history(&fixture))
        .env("MAILCHECK", "600");
    let output = run(command, &print_history_and_mail());
    assert_eq!(
        tagged(&output, "HF:"),
        sh_history(&fixture),
        "exported HISTFILE: {output:?}"
    );
    assert_eq!(
        tagged(&output, "MC:"),
        "600",
        "exported MAILCHECK: {output:?}"
    );

    let fixture = Fixture::new();
    fixture.home_file(
        ".bash_profile",
        "HISTFILE=\"$HOME/.sh_history\"\nMAILCHECK=600",
    );
    let output = run(fixture.login_command(None), &print_history_and_mail());
    assert_eq!(
        tagged(&output, "HF:"),
        sh_history(&fixture),
        "HISTFILE set by ~/.bash_profile: {output:?}"
    );
    assert_eq!(
        tagged(&output, "MC:"),
        "600",
        "MAILCHECK set by ~/.bash_profile: {output:?}"
    );
}

/// A non-login shell is not started in POSIX mode and has no defaults to undo:
/// a value already in place when the script starts (here from the system
/// bashrc) stays, even one that looks like a POSIX default.
#[test]
fn non_login_history_and_mail_values_are_left_alone() {
    if !bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bashrc", "");
    let output = run(
        fixture.non_login_command(Some("HISTFILE=\"$HOME/.sh_history\"\nMAILCHECK=600\n")),
        &print_history_and_mail(),
    );
    assert_eq!(
        tagged(&output, "HF:"),
        fixture.home.join(".sh_history").display().to_string(),
        "{output:?}"
    );
    assert_eq!(tagged(&output, "MC:"), "600", "{output:?}");
}

/// Bash reads the history file after the startup files have run, so the file the
/// script resets `HISTFILE` to is the one loaded at startup: a line saved in
/// `~/.bash_history` is in the login session's history.
#[test]
fn login_session_starts_with_the_bash_history_file_loaded() {
    if !login_bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "");
    std::fs::write(
        fixture.home.join(".bash_history"),
        "fixture history entry\n",
    )
    .expect("write history");
    std::fs::write(fixture.home.join(".sh_history"), "posix history entry\n")
        .expect("write history");
    let output = run(fixture.login_command(None), "history\n");
    assert!(
        output.contains("fixture history entry"),
        "the ~/.bash_history entry is missing from the history in {output:?}"
    );
    assert!(
        !output.contains("posix history entry"),
        "~/.sh_history was loaded in {output:?}"
    );
}

/// The login shell's `$0` is `-bash`, as for a login bash started without
/// freminal.  `BASH_ARGV0` assigns `$0` from bash 5.0 on; older bash cannot.
#[test]
fn login_shell_zero_is_dash_bash() {
    if !login_bash_available() {
        return;
    }
    if bash_major_version() < 5 {
        eprintln!("SKIP: bash older than 5.0 has no BASH_ARGV0");
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(".bash_profile", "printf 'ARG0:%s\\n' \"$0\"");
    let output = run(fixture.login_command(None), "false\n");
    let arg0 = tagged(&output, "ARG0:");
    assert!(
        arg0.starts_with('-') && arg0.ends_with("bash"),
        "$0 in the login startup file is {arg0:?}, want -bash: {output:?}"
    );
}

/// A top-level `break`, `continue` or `return` in the login file acts as it does
/// when bash sources the file itself: the rest of the file runs (`return` ends
/// only that file), the search does not go on to `~/.bash_login`, and the
/// integration still installs.  A loop around the `.` would let `break` and
/// `continue` end it and, for `continue`, move on to the next login file.
#[test]
fn login_file_with_top_level_break_continue_or_return_behaves_as_in_bash() {
    if !login_bash_available() {
        return;
    }
    for (keyword, rest_runs) in [("break", true), ("continue", true), ("return 0", false)] {
        let fixture = Fixture::new();
        let tail = fixture.log_line("after");
        fixture.home_file(".bash_profile", &format!("{keyword}\n{tail}"));
        fixture.home_file(".bash_login", "");
        let output = run(fixture.login_command(None), "false\n");
        let expected: &[&str] = if rest_runs {
            &["profile", ".bash_profile", "after"]
        } else {
            &["profile", ".bash_profile"]
        };
        assert_eq!(
            fixture.logged(),
            logged_names(expected),
            "top-level `{keyword}`: {output:?}"
        );
        assert_markers_for_false(&output, keyword);
    }
}

/// The same for the non-login `~/.bashrc`.
#[test]
fn bashrc_with_top_level_break_or_continue_runs_to_the_end() {
    if !bash_available() {
        return;
    }
    for keyword in ["break", "continue"] {
        let fixture = Fixture::new();
        let tail = fixture.log_line("after");
        fixture.home_file(".bashrc", &format!("{keyword}\n{tail}"));
        let output = run(fixture.non_login_command(None), "false\n");
        assert_eq!(
            fixture.logged(),
            logged_names(&[".bashrc", "after"]),
            "top-level `{keyword}`: {output:?}"
        );
    }
}

/// A startup file that sources the integration script (a hand-loaded copy in
/// `~/.bashrc` or `~/.bash_profile`) must not make the script read the startup
/// files again, over and over: each file is read once, the shell starts, and the
/// markers are the normal ones.  Under another `TERM_PROGRAM` the shell starts
/// too and emits none.
#[test]
fn a_startup_file_that_sources_the_script_does_not_recurse() {
    if !bash_available() {
        return;
    }
    for term_program in ["freminal", "other"] {
        if login_bash_available() {
            // Login: `~/.bash_profile` sources the same copy bash was started with
            // (its one system profile reference names the fake file).
            let fixture = Fixture::new();
            let copy = fixture.tmp.path().join("login-init.bash");
            fixture.home_file(
                ".bash_profile",
                &format!(". {}", quote(&copy.display().to_string())),
            );
            let mut command = fixture.login_command(None);
            command.env("TERM_PROGRAM", term_program);
            let output = run(command, "false\n");
            assert_eq!(
                fixture.logged(),
                logged_names(&["profile", ".bash_profile"]),
                "login, TERM_PROGRAM={term_program}: {output:?}"
            );
            if term_program == "freminal" {
                assert_markers_for_false(&output, "login that sources the script");
            } else {
                assert!(
                    osc133_payloads(&output).is_empty(),
                    "login: markers under another terminal: {output:?}"
                );
            }
        }

        // Non-login: `~/.bashrc` sources the script itself.
        let fixture = Fixture::new();
        fixture.home_file(
            ".bashrc",
            &format!(". {}", quote(&fixture.script().display().to_string())),
        );
        let mut command = fixture.non_login_command(None);
        command.env("TERM_PROGRAM", term_program);
        let output = run(command, "false\n");
        assert_eq!(
            fixture.logged(),
            logged_names(&[".bashrc"]),
            "non-login, TERM_PROGRAM={term_program}: {output:?}"
        );
        if term_program == "freminal" {
            assert_markers_for_false(&output, "non-login that sources the script");
        } else {
            assert!(
                osc133_payloads(&output).is_empty(),
                "non-login: markers under another terminal: {output:?}"
            );
        }
    }
}

/// The recursion flag exists while the startup files are read, is not exported
/// (a child shell started by a startup file does not see it), and is gone after.
#[test]
fn the_recursion_flag_is_unexported_and_gone_after_startup() {
    if !login_bash_available() {
        return;
    }
    let fixture = Fixture::new();
    fixture.home_file(
        ".bash_profile",
        "printf 'IN:%s\\n' \"${__freminal_reading_startup+set}\"\n\
         bash -c 'printf \"CHILD:%s\\n\" \"${__freminal_reading_startup+set}\"'",
    );
    let output = run(
        fixture.login_command(None),
        &print_tagged("AFTER", "\"${__freminal_reading_startup+set}\""),
    );
    assert_eq!(tagged(&output, "IN:"), "set", "{output:?}");
    assert_eq!(tagged(&output, "CHILD:"), "", "{output:?}");
    assert_eq!(tagged(&output, "AFTER:"), "", "{output:?}");
}

/// The user's `~/.zshenv` runs under the injected `ZDOTDIR`, and an error in it
/// is shown, not sent to `/dev/null`.  Zsh always reads the global zshenv first
/// and a test cannot skip it (`-f` also skips the one under test), so this only
/// looks for the user file's own error text and runs no external command.
#[test]
fn zsh_errors_from_the_users_zshenv_are_visible() {
    if !TestShell::Zsh.is_installed() {
        eprintln!("SKIP: zsh is not installed");
        return;
    }
    let fixture = Fixture::new();
    std::fs::write(fixture.home.join(".zshenv"), "no_such_command_in_zshenv\n")
        .expect("write .zshenv");
    let mut command = Command::new(TestShell::Zsh.program());
    command
        .args(["-c", ":"])
        .env("HOME", &fixture.home)
        .env("ZDOTDIR", fixture.tmp.path().join("resources").join("zsh"))
        .env("TERM_PROGRAM", "other")
        .env_remove("__FREMINAL_ZSH_ZDOTDIR")
        .env_remove("FREMINAL_SHELL_FEATURES")
        .stdin(Stdio::null());
    isolate_shell_env(&mut command);
    let output = command.output().expect("run zsh");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("no_such_command_in_zshenv"),
        "the error from ~/.zshenv is missing from stderr {stderr:?}"
    );
}

/// What a fish that sourced the script reports about `XDG_DATA_DIRS` and the
/// two sentinels.
struct FishXdgReport {
    /// `None` when the variable is not set, else its raw bytes joined with `:`.
    xdg_data_dirs: Option<Vec<u8>>,
    data_dir_sentinel_set: bool,
    xdg_sentinel_set: bool,
    /// Whether the integration itself loaded (its prompt function exists).
    integration_loaded: bool,
}

/// Starts `fish --no-config` with the environment freminal builds for it
/// (`FishInjection`): the resources directory in `__FREMINAL_FISH_DATA_DIR`, the
/// user's `XDG_DATA_DIRS` in `__FREMINAL_FISH_XDG_DATA_DIRS` when there is one,
/// and `XDG_DATA_DIRS` led by the resources directory.  `early` is fish code run
/// before the script is sourced, standing in for a conf.d snippet that ran
/// first.
fn fish_xdg_report(original: Option<&str>, early: &str, term_program: &str) -> FishXdgReport {
    fish_xdg_report_with(original, early, term_program, FishExtraEnv::None)
}

/// An extra environment variable, and optionally a locale, for the fish a
/// report starts.  The value is raw bytes so it can hold what is not UTF-8.
enum FishExtraEnv {
    None,
    Bytes {
        name: &'static str,
        value: Vec<u8>,
        locale: Option<&'static str>,
    },
}

/// [`fish_xdg_report`] with an [`FishExtraEnv`] passed to fish.
fn fish_xdg_report_with(
    original: Option<&str>,
    early: &str,
    term_program: &str,
    extra: FishExtraEnv,
) -> FishXdgReport {
    let fixture = Fixture::new();
    let resources = fixture.tmp.path().join("resources");
    let script = resources.join(TestShell::Fish.script());
    let entry = resources.display().to_string();
    let rest = match original {
        Some(value) if !value.is_empty() => value,
        _ => "/usr/local/share:/usr/share",
    };
    // What a child program receives, written by a child so no fish command
    // substitution (which splits on newlines) touches the value.
    let xdg_file = fixture.tmp.path().join("xdg-report");
    let command = format!(
        "{early}\nsource {}\n\
         command sh -c 'if [ \"${{XDG_DATA_DIRS+x}}\" = x ]; then printf \"set:%s\" \"$XDG_DATA_DIRS\"; else printf unset; fi' > {}\n\
         set -q __FREMINAL_FISH_DATA_DIR; and echo DATA_SENTINEL:set\n\
         set -q __FREMINAL_FISH_XDG_DATA_DIRS; and echo XDG_SENTINEL:set\n\
         functions -q __freminal_mark_prompt_start; and echo LOADED:yes\n",
        quote_for(TestShell::Fish, &script.display().to_string()),
        quote_for(TestShell::Fish, &xdg_file.display().to_string())
    );
    let mut cmd = Command::new(TestShell::Fish.program());
    cmd.args(["--no-config", "-c", &command])
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", fixture.home.join(".config"))
        .env("XDG_DATA_HOME", fixture.home.join(".local/share"))
        .env("TERM_PROGRAM", term_program)
        .env("__FREMINAL_FISH_DATA_DIR", &entry)
        .env("XDG_DATA_DIRS", format!("{entry}:{rest}"))
        .stdin(Stdio::null());
    match original {
        Some(value) => cmd.env("__FREMINAL_FISH_XDG_DATA_DIRS", value),
        None => cmd.env_remove("__FREMINAL_FISH_XDG_DATA_DIRS"),
    };
    isolate_shell_env(&mut cmd);
    if let FishExtraEnv::Bytes {
        name,
        value,
        locale,
    } = extra
    {
        cmd.env(name, OsString::from_vec(value));
        if let Some(locale) = locale {
            cmd.env("LANG", locale).env("LC_ALL", locale);
            if let Some(archive) = std::env::var_os("LOCALE_ARCHIVE") {
                cmd.env("LOCALE_ARCHIVE", archive);
            }
        }
    }
    let output = cmd.output().expect("run fish");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let reported = std::fs::read(&xdg_file).unwrap_or_else(|e| {
        panic!(
            "no XDG report ({e}): stdout {stdout:?} stderr {:?}",
            String::from_utf8_lossy(&output.stderr)
        )
    });
    let xdg_data_dirs = if reported == b"unset" {
        None
    } else {
        reported.strip_prefix(b"set:").map(<[u8]>::to_vec)
    };
    FishXdgReport {
        xdg_data_dirs,
        data_dir_sentinel_set: stdout.contains("DATA_SENTINEL:set"),
        xdg_sentinel_set: stdout.contains("XDG_SENTINEL:set"),
        integration_loaded: stdout.contains("LOADED:yes"),
    }
}

fn fish_installed() -> bool {
    if TestShell::Fish.is_installed() {
        true
    } else {
        eprintln!("SKIP: fish is not installed");
        false
    }
}

fn assert_sentinels_gone(report: &FishXdgReport) {
    assert!(
        !report.data_dir_sentinel_set,
        "__FREMINAL_FISH_DATA_DIR stayed set"
    );
    assert!(
        !report.xdg_sentinel_set,
        "__FREMINAL_FISH_XDG_DATA_DIRS stayed set"
    );
}

/// An `XDG_DATA_DIRS` the user never had is unset again.
#[test]
fn fish_unset_xdg_data_dirs_is_erased() {
    if !fish_installed() {
        return;
    }
    let report = fish_xdg_report(None, "", "freminal");
    assert_eq!(report.xdg_data_dirs, None);
    assert_sentinels_gone(&report);
}

/// The user's own value comes back exactly.
#[test]
fn fish_set_xdg_data_dirs_is_restored() {
    if !fish_installed() {
        return;
    }
    let report = fish_xdg_report(Some("/a:/b"), "", "freminal");
    assert_eq!(report.xdg_data_dirs.as_deref(), Some(b"/a:/b".as_slice()));
    assert_sentinels_gone(&report);
}

/// An `XDG_DATA_DIRS` the user had set to the empty string is set and empty.
#[test]
fn fish_empty_xdg_data_dirs_is_restored_as_empty() {
    if !fish_installed() {
        return;
    }
    let report = fish_xdg_report(Some(""), "", "freminal");
    assert_eq!(report.xdg_data_dirs.as_deref(), Some(b"".as_slice()));
    assert_sentinels_gone(&report);
}

/// Fish 4.10 imports every `*_DIRS` variable as a path variable; this
/// reproduces that on older fish, ahead of the snippet under test.
fn with_fish_path_typing(early: &str) -> String {
    format!(
        "set -gx --path XDG_DATA_DIRS $XDG_DATA_DIRS; \
         set -q __FREMINAL_FISH_XDG_DATA_DIRS; \
         and set -gx --path __FREMINAL_FISH_XDG_DATA_DIRS $__FREMINAL_FISH_XDG_DATA_DIRS\n{early}"
    )
}

/// A change made before the script runs is kept; only freminal's entry goes.
#[test]
fn fish_change_before_the_script_keeps_the_change_minus_freminals_entry() {
    if !fish_installed() {
        return;
    }
    let plain = "set -gx XDG_DATA_DIRS \"/early:$XDG_DATA_DIRS\"";
    let typed = with_fish_path_typing(plain);
    for early in [plain, typed.as_str()] {
        let report = fish_xdg_report(Some("/a:/b"), early, "freminal");
        assert_eq!(
            report.xdg_data_dirs.as_deref(),
            Some(b"/early:/a:/b".as_slice()),
            "{early}"
        );
        assert_sentinels_gone(&report);
        let report = fish_xdg_report(None, early, "freminal");
        assert_eq!(
            report.xdg_data_dirs.as_deref(),
            Some(b"/early:/usr/local/share:/usr/share".as_slice()),
            "{early}"
        );
        assert_sentinels_gone(&report);
    }
}

/// A directory containing a newline is restored byte for byte.
#[test]
fn fish_xdg_data_dirs_with_a_newline_is_restored_exactly() {
    if !fish_installed() {
        return;
    }
    let report = fish_xdg_report(Some("/a\nb:/c"), "", "freminal");
    assert_eq!(
        report.xdg_data_dirs.as_deref(),
        Some(b"/a\nb:/c".as_slice())
    );
    assert_sentinels_gone(&report);
}

/// A change made before the script runs keeps a directory containing a newline.
#[test]
fn fish_change_before_the_script_keeps_a_directory_with_a_newline() {
    if !fish_installed() {
        return;
    }
    let plain = "set -gx XDG_DATA_DIRS \"/early:$XDG_DATA_DIRS\"";
    let typed = with_fish_path_typing(plain);
    for early in [plain, typed.as_str()] {
        let report = fish_xdg_report(Some("/a\nb:/c"), early, "freminal");
        assert_eq!(
            report.xdg_data_dirs.as_deref(),
            Some(b"/early:/a\nb:/c".as_slice()),
            "{early}"
        );
        assert_sentinels_gone(&report);
    }
}

/// A directory that is not valid UTF-8 survives byte for byte, in the default
/// locale and in a UTF-8 one (an older fish's `read` drops such bytes there).
#[test]
fn fish_change_before_the_script_keeps_a_directory_that_is_not_utf8() {
    if !fish_installed() {
        return;
    }
    let plain = "set -gx XDG_DATA_DIRS \"$FREMINAL_TEST_EARLY_DIR:$XDG_DATA_DIRS\"";
    let typed = with_fish_path_typing(plain);
    let early_dir = b"/early/\xff/share".to_vec();
    let expected = b"/early/\xff/share:/a:/b".as_slice();
    let mut locales = vec![None];
    locales.extend(utf8_locale().map(Some));
    for early in [plain, typed.as_str()] {
        for &locale in &locales {
            let report = fish_xdg_report_with(
                Some("/a:/b"),
                early,
                "freminal",
                FishExtraEnv::Bytes {
                    name: "FREMINAL_TEST_EARLY_DIR",
                    value: early_dir.clone(),
                    locale,
                },
            );
            assert_eq!(
                report.xdg_data_dirs.as_deref(),
                Some(expected),
                "locale {locale:?}, snippet {early}"
            );
            assert_sentinels_gone(&report);
        }
    }
}

/// An earlier snippet that set the variable to the empty string leaves it set
/// and empty; one that erased it leaves it unset.
#[test]
fn fish_change_before_the_script_to_empty_or_unset_is_kept() {
    if !fish_installed() {
        return;
    }
    let report = fish_xdg_report(Some("/a:/b"), "set -gx XDG_DATA_DIRS ''", "freminal");
    assert_eq!(report.xdg_data_dirs.as_deref(), Some(b"".as_slice()));
    assert_sentinels_gone(&report);
    let report = fish_xdg_report(Some("/a:/b"), "set -e XDG_DATA_DIRS", "freminal");
    assert_eq!(report.xdg_data_dirs, None);
    assert_sentinels_gone(&report);
}

/// The restore does not depend on `TERM_PROGRAM`; the integration itself loads
/// only under freminal.
#[test]
fn fish_restore_runs_whatever_term_program_says() {
    if !fish_installed() {
        return;
    }
    let other = fish_xdg_report(Some("/a:/b"), "", "other");
    assert_eq!(other.xdg_data_dirs.as_deref(), Some(b"/a:/b".as_slice()));
    assert_sentinels_gone(&other);
    assert!(
        !other.integration_loaded,
        "the integration loaded under another terminal"
    );
    let ours = fish_xdg_report(Some("/a:/b"), "", "freminal");
    assert_eq!(ours.xdg_data_dirs.as_deref(), Some(b"/a:/b".as_slice()));
    assert_sentinels_gone(&ours);
    assert!(
        ours.integration_loaded,
        "the integration did not load under freminal"
    );
}
