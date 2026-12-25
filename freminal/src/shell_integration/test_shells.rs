// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Helpers shared by the tests that start a real bash, zsh or fish: which
//! shell, how to quote for it, how to set its `PATH`, and a stand-in for the
//! system startup file the shell reads before anything a test hands it.  It also
//! holds the pseudo-terminal harness the interactive tests share: a shell
//! running in a pty, synchronised on the scripts' own OSC 133 markers.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::sync_to_disk;

#[derive(Clone, Copy, Debug)]
pub(super) enum TestShell {
    Bash,
    Zsh,
    Fish,
}

impl TestShell {
    pub(super) const ALL: [Self; 3] = [Self::Bash, Self::Zsh, Self::Fish];

    pub(super) const fn program(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
        }
    }

    pub(super) const fn script(self) -> &'static str {
        match self {
            Self::Bash => "bash/freminal-init.bash",
            Self::Zsh => "zsh/freminal-integration",
            Self::Fish => "fish/vendor_conf.d/freminal.fish",
        }
    }

    pub(super) fn is_installed(self) -> bool {
        Command::new(self.program())
            .arg("--version")
            .output()
            .is_ok_and(|o| o.status.success())
    }
}

/// The bash option that turns line editing off for the tests' interactive
/// shells.  The tests feed a shell its input through a pipe and none checks
/// readline; where bash is built with readline (most distributions), readline
/// echoes each piped line after the prompt and redraws it, so the typed text
/// would land in the merged output next to the real output.  The integration's
/// markers come from PS0, `PROMPT_COMMAND` and the DEBUG trap, which bash runs
/// with or without line editing.
pub(super) const BASH_NO_LINE_EDITING: &str = "--noediting";

pub(super) fn quote(arg: &str) -> String {
    format!("'{}'", arg.replace('\'', "'\\''"))
}

/// Removes what would change how a test shell starts or behaves: `bash -c`
/// reads `$BASH_ENV` even with `--norc` (bash manual, "INVOCATION"), bash in
/// POSIX mode (`POSIXLY_CORRECT`, `SHELLOPTS=posix`) reads `$ENV` and ignores
/// `--rcfile`, and every bash imports exported functions (`BASH_FUNC_*`
/// variables), including the bash that runs a fixture's `#!sh` on systems where
/// `sh` is bash.
pub(super) fn isolate_shell_env(cmd: &mut Command) -> &mut Command {
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("BASH_FUNC_") {
            cmd.env_remove(name);
        }
    }
    cmd.env_remove("BASH_ENV")
        .env_remove("ENV")
        .env_remove("POSIXLY_CORRECT")
        .env_remove("SHELLOPTS")
}

/// `text` as one single-quoted word for `shell`.  bash and zsh take everything
/// between single quotes literally, so a `'` closes, is escaped and reopens
/// ([`quote`]); fish's single quotes also give `\\` and `\'` their escaped
/// meaning, so both are escaped instead.  Either form concatenates with
/// adjacent text (`'dir'/empty-bin`) into one word.
pub(super) fn quote_for(shell: TestShell, text: &str) -> String {
    match shell {
        TestShell::Bash | TestShell::Zsh => quote(text),
        TestShell::Fish => format!("'{}'", text.replace('\\', "\\\\").replace('\'', "\\'")),
    }
}

/// The `shell` command that sets and exports `PATH` to `path`.
pub(super) fn export_path(shell: TestShell, path: &str) -> String {
    match shell {
        TestShell::Bash | TestShell::Zsh => format!("export PATH={}", quote(path)),
        // fish's `PATH` is a list.  An empty component stays an empty quoted
        // item; fish 4 stores it as `.` and bash reads it as `.` too: the current
        // directory, in both.
        TestShell::Fish => {
            let items: Vec<String> = path.split(':').map(|dir| quote_for(shell, dir)).collect();
            format!("set -gx PATH {}", items.join(" "))
        }
    }
}

/// Stands in for the build host's system startup file, which a shell may read
/// before anything the test hands it:
///
/// - bash: the compile-time `SYS_BASHRC` file (nixpkgs: `/etc/bashrc`; Debian:
///   `/etc/bash.bashrc`), read by an interactive non-login bash before the
///   `--rcfile` unless `--norc` is given (or bash is in POSIX mode or invoked as
///   `sh`).  It is not in the upstream manual.
/// - zsh: the global zshenv (`/etc/zshenv`, or the build's own etc directory),
///   read before a `-c` command even under `-f` (zsh manual, "STARTUP/SHUTDOWN
///   FILES": "Commands are first read from /etc/zshenv; this cannot be
///   overridden").
/// - fish: hypothetical.  Under `--no-config` fish reads no configuration file
///   (`fish --help`: "Do not read configuration files"), so this variant only
///   exercises the helper's own `PATH` setup.  When fish does read
///   configuration, `conf.d` and `vendor_conf.d` snippets (freminal's
///   integration is one) run before the system `config.fish`.
#[derive(Clone, Copy, Debug)]
pub(super) enum HostStartup<'a> {
    /// The shell reads no host file.
    Absent,
    /// Shell code the shell runs first, as if from the host file.  The text
    /// `@HOST_ETC@` stands for the directory holding the fake host files, as
    /// one quoted word for the shell, so `@HOST_ETC@/empty-bin` stays one word
    /// whatever the temporary directory's path holds.
    File(&'a str),
}

impl HostStartup<'_> {
    /// The fake system file for `shell` under `tmp`.
    pub(super) fn path(shell: TestShell, tmp: &Path) -> PathBuf {
        let name = match shell {
            TestShell::Bash => "bashrc",
            TestShell::Zsh => "zshenv",
            TestShell::Fish => "config.fish",
        };
        tmp.join("host-etc").join(name)
    }

    /// Writes the fake file and returns the line that runs it, or an empty
    /// string for [`HostStartup::Absent`].
    pub(super) fn install(self, shell: TestShell, tmp: &Path) -> String {
        let Self::File(snippet) = self else {
            return String::new();
        };
        let path = Self::path(shell, tmp);
        let dir = path.parent().expect("host-etc dir");
        std::fs::create_dir_all(dir.join("empty-bin")).expect("mkdir host-etc");
        std::fs::write(
            &path,
            snippet.replace("@HOST_ETC@", &quote_for(shell, &dir.display().to_string())),
        )
        .expect("write host startup file");
        let path = quote_for(shell, &path.display().to_string());
        match shell {
            TestShell::Bash | TestShell::Zsh => format!(". {path}"),
            TestShell::Fish => format!("source {path}"),
        }
    }
}

/// Bash code that undoes what a host's system bashrc may leave behind in an
/// interactive non-login bash (prompt hooks, `PS0`, DEBUG, ERR and RETURN traps,
/// shell options, aliases), for an rcfile to run before the integration is
/// sourced.  `shopt -u extdebug` also turns `functrace` off; a readonly variable
/// cannot be reset, and a failing reset shows in the shell's merged stderr.
pub(super) const BASH_STATE_RESET: &str = "\
unset PROMPT_COMMAND PS0
trap - DEBUG ERR RETURN
set +o nounset +o errexit +o functrace +o errtrace +o posix
shopt -u extdebug
unalias -a
";

/// The payload of every OSC 133 sequence in `output`, in order
/// (`A;aid=...`, `D;3;aid=...`).
pub(super) fn osc133_payloads(output: &str) -> Vec<String> {
    output
        .split("\x1b]133;")
        .skip(1)
        .filter_map(|chunk| chunk.split('\x07').next().map(str::to_owned))
        .collect()
}

/// Drops a repeated `A`, `B` pair.  Bash 3.2 redraws the prompt once when it
/// reads typed lines, repeating the pair; a repeated `A` is the redraw freminal
/// already treats as a no-op.
pub(super) fn collapse_redraws(payloads: Vec<String>) -> Vec<String> {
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
pub(super) fn reported_pid(output: &str) -> String {
    output
        .lines()
        .find_map(|l| l.strip_prefix("PID:"))
        .unwrap_or_else(|| panic!("no PID line in {output:?}"))
        .trim()
        .to_owned()
}

/// What a nix-darwin `/etc/bashrc` (through `set-environment`) does to a
/// shell: replaces `PATH` with one that holds none of the test's fixtures.
pub(super) const fn path_reset_snippet(shell: TestShell) -> &'static str {
    match shell {
        TestShell::Bash | TestShell::Zsh => "PATH=@HOST_ETC@/empty-bin\nexport PATH\n",
        TestShell::Fish => "set -gx PATH @HOST_ETC@/empty-bin\n",
    }
}

/// The longest any one wait for the shell may take.
pub(super) const STEP_TIMEOUT: Duration = Duration::from_secs(60);

/// The first `name` on `PATH` for which `usable` holds, as a full path.
pub(super) fn first_on_path(name: &str, usable: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file() && usable(candidate))
}

/// A bash whose readline works: the dev shell's own bash is built without it,
/// and a bash without readline cannot bind keys.
pub(super) fn readline_bash() -> Option<PathBuf> {
    first_on_path("bash", |candidate| {
        let mut command = Command::new(candidate);
        isolate_shell_env(&mut command);
        command
            .args(["-c", "bind -V"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// The locales tried, in order, for one that makes a shell read UTF-8.
pub(super) const LOCALE_CANDIDATES: [&str; 3] = ["C.UTF-8", "en_US.UTF-8", "UTF-8"];

/// Whether `bash` run with `locale` counts `\u{e9}` as one character.
fn counts_one_character(bash: &Path, locale: &str) -> bool {
    let mut command = Command::new(bash);
    command.env_clear();
    if let Some(path) = std::env::var_os("PATH") {
        command.env("PATH", path);
    }
    if let Some(archive) = std::env::var_os("LOCALE_ARCHIVE") {
        command.env("LOCALE_ARCHIVE", archive);
    }
    command
        .env("LANG", locale)
        .args(["-c", "x=\u{e9}; echo ${#x}"])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .is_ok_and(|output| output.status.success() && output.stdout == b"1\n")
}

/// The first of [`LOCALE_CANDIDATES`] a bash on `PATH` reads as UTF-8, found
/// once. `None` when there is no bash or no candidate works.
pub(super) fn utf8_locale() -> Option<&'static str> {
    static LOCALE: OnceLock<Option<&'static str>> = OnceLock::new();
    *LOCALE.get_or_init(|| {
        let bash = readline_bash().or_else(|| first_on_path("bash", |_| true))?;
        LOCALE_CANDIDATES
            .into_iter()
            .find(|locale| counts_one_character(&bash, locale))
    })
}

/// The first zsh or fish on `PATH`.
pub(super) fn shell_on_path(shell: TestShell) -> Option<PathBuf> {
    first_on_path(shell.program(), |_| true)
}

/// `output` without terminal control sequences: CSI, OSC (up to BEL or ST) and
/// `ESC` followed by an optional intermediate byte and a final byte.  Carriage
/// returns are dropped, so a redrawn line is one logical line.
pub(super) fn strip_terminal_sequences(output: &[u8]) -> String {
    let mut text = Vec::with_capacity(output.len());
    let mut index = 0;
    while let Some(&byte) = output.get(index) {
        index += 1;
        match byte {
            0x1b => match output.get(index) {
                Some(b'[') => {
                    index += 1;
                    while let Some(&next) = output.get(index) {
                        index += 1;
                        if (0x40..=0x7e).contains(&next) {
                            break;
                        }
                    }
                }
                Some(b']') => {
                    index += 1;
                    while let Some(&next) = output.get(index) {
                        index += 1;
                        if next == 0x07 {
                            break;
                        }
                        if next == 0x1b && output.get(index) == Some(&b'\\') {
                            index += 1;
                            break;
                        }
                    }
                }
                Some(b'(' | b')' | b'#' | b'%') => index += 2,
                Some(_) => index += 1,
                None => {}
            },
            b'\r' => {}
            other => text.push(other),
        }
    }
    String::from_utf8_lossy(&text).into_owned()
}

/// The offset of the first occurrence of `needle` in `haystack` at or after
/// `from`.
pub(super) fn find_from(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let tail = haystack.get(from..)?;
    tail.windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| from + offset)
}

/// How many times `needle` occurs in `haystack`.
pub(super) fn count_of(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

/// A shell running in a pty.
pub(super) struct PtyShell {
    child: Box<dyn Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    // Kept alive so the pty stays open.
    _master: Box<dyn MasterPty + Send>,
    chunks: Receiver<Vec<u8>>,
    /// Everything the shell has written so far.
    pub(super) output: Vec<u8>,
    /// Device-attributes, cursor-position and keyboard-flag queries already
    /// answered.
    answered_da1: usize,
    answered_cpr: usize,
    answered_keyboard: usize,
}

impl PtyShell {
    pub(super) fn spawn(command: CommandBuilder) -> Self {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows: 24,
                cols: 100,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("open a pty");
        let child = pair.slave.spawn_command(command).expect("spawn the shell");
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().expect("pty reader");
        let writer = pair.master.take_writer().expect("pty writer");
        let (sender, chunks) = channel();
        std::thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            while let Ok(read) = reader.read(&mut buffer) {
                let Some(chunk) = buffer.get(..read).filter(|chunk| !chunk.is_empty()) else {
                    break;
                };
                if sender.send(chunk.to_vec()).is_err() {
                    break;
                }
            }
        });
        Self {
            child,
            writer,
            _master: pair.master,
            chunks,
            output: Vec::new(),
            answered_da1: 0,
            answered_cpr: 0,
            answered_keyboard: 0,
        }
    }

    pub(super) fn send(&mut self, bytes: &[u8]) {
        self.writer.write_all(bytes).expect("write to the pty");
        self.writer.flush().expect("flush the pty");
    }

    /// Answers the terminal queries seen so far that have not been answered:
    /// primary device attributes (`CSI c`), cursor position (`CSI 6 n`) and the
    /// kitty keyboard flags (`CSI ? u`, answered `CSI ? 0 u` as freminal does,
    /// so fish then pushes its keyboard flags as it would under freminal).
    fn answer_queries(&mut self) {
        let da1 = count_of(&self.output, b"\x1b[c") + count_of(&self.output, b"\x1b[0c");
        while self.answered_da1 < da1 {
            self.answered_da1 += 1;
            self.send(b"\x1b[?62;22c");
        }
        let cpr = count_of(&self.output, b"\x1b[6n");
        while self.answered_cpr < cpr {
            self.answered_cpr += 1;
            self.send(b"\x1b[1;1R");
        }
        let keyboard = count_of(&self.output, b"\x1b[?u");
        while self.answered_keyboard < keyboard {
            self.answered_keyboard += 1;
            self.send(b"\x1b[?0u");
        }
    }

    /// Reads until `done` holds for everything written so far; panics with the
    /// screen when the shell exits or [`STEP_TIMEOUT`] passes first.
    pub(super) fn wait_until(&mut self, what: &str, done: impl Fn(&[u8]) -> bool) {
        let deadline = Instant::now() + STEP_TIMEOUT;
        loop {
            if done(&self.output) {
                return;
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for {what}; screen: {:?}",
                strip_terminal_sequences(&self.output)
            );
            match self.chunks.recv_timeout(remaining) {
                Ok(chunk) => {
                    self.output.extend_from_slice(&chunk);
                    self.answer_queries();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    assert!(
                        done(&self.output),
                        "the shell exited while waiting for {what}; screen: {:?}",
                        strip_terminal_sequences(&self.output)
                    );
                    return;
                }
            }
        }
    }

    /// Waits for the first prompt: the script's `B` marker.
    pub(super) fn wait_for_first_prompt(&mut self) {
        self.wait_until("the first prompt", |out| {
            find_from(out, b"\x1b]133;B;", 0).is_some()
        });
    }

    /// Types `parts` in order, presses Enter, and waits until the command has
    /// finished and the next prompt is drawn: a `D` marker, then a `B` marker
    /// after it.
    pub(super) fn run_line(&mut self, parts: &[&[u8]]) {
        let start = self.output.len();
        self.type_parts(parts);
        self.submit(start);
    }

    /// Types `parts` in order without pressing Enter.
    pub(super) fn type_parts(&mut self, parts: &[&[u8]]) {
        for part in parts {
            self.send(part);
        }
    }

    /// Presses Enter and waits for the command to finish and the next prompt to
    /// be drawn; `start` is where the output of the line began.
    pub(super) fn submit(&mut self, start: usize) {
        self.send(b"\r");
        self.wait_until("the command to finish", |out| {
            find_from(out, b"\x1b]133;D;", start)
                .and_then(|d| find_from(out, b"\x1b]133;B;", d))
                .is_some()
        });
    }

    /// What the terminal shows, without control sequences.
    pub(super) fn screen(&self) -> String {
        strip_terminal_sequences(&self.output)
    }
}

impl Drop for PtyShell {
    fn drop(&mut self) {
        // The shell may already be gone; a failed kill changes nothing here.
        let _ = self.child.kill();
    }
}

/// The synced scripts, the fake home and the other files a session needs.
pub(super) struct Session {
    pub(super) tmp: freminal_common::test_temp::TempDir,
}

impl Session {
    pub(super) fn new() -> Self {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        assert!(!sync_to_disk(&tmp.path().join("resources")).has_errors());
        std::fs::create_dir_all(tmp.path().join("home")).expect("mkdir home");
        Self { tmp }
    }

    /// The `--init-command` text for a fish started with `--no-config` (which
    /// reads no configuration file, so not the host's system one either): it
    /// sources the synced freminal script, silences the greeting, then runs
    /// `extra`.
    pub(super) fn fish_init(&self, extra: &str) -> std::ffi::OsString {
        let script = self.resources().join(TestShell::Fish.script());
        let script = quote_for(TestShell::Fish, &script.display().to_string());
        format!("source {script}; function fish_greeting; end; {extra}").into()
    }

    pub(super) fn resources(&self) -> PathBuf {
        self.tmp.path().join("resources")
    }

    pub(super) fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }

    /// A command that starts `program` with a clean environment: only what an
    /// integrated freminal shell needs, and the tests' own `PATH`.
    pub(super) fn command(&self, program: &Path) -> CommandBuilder {
        let mut command = CommandBuilder::new(program);
        command.env_clear();
        if let Some(path) = std::env::var_os("PATH") {
            command.env("PATH", path);
        }
        command.env("HOME", self.home());
        command.env("TERM", "xterm-256color");
        command.env("LANG", utf8_locale().unwrap_or("C"));
        if let Some(archive) = std::env::var_os("LOCALE_ARCHIVE") {
            command.env("LOCALE_ARCHIVE", archive);
        }
        command.env("TERM_PROGRAM", "freminal");
        command.cwd(self.home());
        command
    }
}

/// The fake host file still replaces `PATH` when the temporary directory's
/// path holds a space, a single quote and two backslashes: the substituted
/// directory must stay one word, and fish's single quotes treat `\\` and `\'`
/// differently from bash's and zsh's.
#[test]
fn host_file_resets_path_when_the_directory_needs_quoting() {
    let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
    let awkward = tmp.path().join("a b'c\\\\d");
    std::fs::create_dir_all(&awkward).expect("mkdir awkward dir");
    let expected = awkward.join("host-etc").join("empty-bin");
    let mut ran = 0;
    for shell in TestShell::ALL {
        if !shell.is_installed() {
            eprintln!("SKIP: {} is not installed", shell.program());
            continue;
        }
        ran += 1;
        let line = HostStartup::File(path_reset_snippet(shell)).install(shell, &awkward);
        let mut cmd = Command::new(shell.program());
        let print = match shell {
            TestShell::Bash | TestShell::Zsh => "printf 'PATH:%s\\n' \"$PATH\"",
            TestShell::Fish => "printf 'PATH:%s\\n' $PATH",
        };
        let command = format!("{line}\n{print}\n");
        match shell {
            TestShell::Bash => cmd.args(["--norc", "--noprofile", "-c", &command]),
            TestShell::Zsh => cmd.args(["-f", "-c", &command]),
            TestShell::Fish => cmd.args(["--no-config", "-c", &command]),
        };
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).expect("mkdir home");
        cmd.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"));
        isolate_shell_env(&mut cmd);
        let out = cmd.output().expect("run shell");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let paths: Vec<&str> = stdout
            .lines()
            .filter_map(|l| l.strip_prefix("PATH:"))
            .collect();
        assert_eq!(
            paths,
            vec![expected.display().to_string()],
            "{shell:?}: stdout {stdout:?} stderr {:?}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    if ran == 0 {
        eprintln!("SKIP: none of bash, zsh or fish is installed");
    }
}
