// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Drives the real bash, zsh and fish integrations through a pseudo-terminal and
//! checks the private cursor-move keys.
//!
//! The prompt-start marker's `freminal_move_keys=1` option makes freminal send
//! `CSI 64976 u` (left) and `CSI 64977 u` (right) instead of the arrow keys on a
//! click.  The scripts bind those two sequences to the shell's own move-only
//! actions, so a click never runs what the user bound to Right.  Each test below
//! starts a shell in a pty, sources the real script, then binds plain Right
//! (`CSI C`) to something that inserts text.  The private right must move the
//! cursor without inserting, the private left must move it back, and plain Right
//! must insert (the control that shows the user's binding is live).  The result
//! is read from what the typed command prints.
//!
//! The shell is synchronised on the script's own OSC 133 `D` and `B` markers, and
//! the terminal queries it sends (DA1, CPR, and the kitty keyboard flags query,
//! which freminal answers with no flags set) are answered; nothing waits a fixed
//! time.  A wait that does not finish within [`STEP_TIMEOUT`] fails with the
//! screen so far rather than hanging.
//!
//! Each key moves the cursor by one glyph (a grapheme cluster), which is what
//! freminal counts when it works out how many keys a click needs. The steps
//! that type a combining mark need a UTF-8 locale, found by probing a list with
//! bash; without one they print a `SKIP:` line and the rest still run.
//!
//! A shell that is not on `PATH` (and, for bash, one whose readline does not
//! work) is skipped with a visible `SKIP:` message, as is a fish too old for
//! the variant under test.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::sync_to_disk;
use super::test_shells::{BASH_STATE_RESET, TestShell, isolate_shell_env};

/// The private left key: `CSI 64976 u`.
const PRIVATE_LEFT: &[u8] = b"\x1b[64976u";
/// The private right key: `CSI 64977 u`.
const PRIVATE_RIGHT: &[u8] = b"\x1b[64977u";
/// Plain Left, as a terminal sends it in normal cursor-key mode.
const PLAIN_LEFT: &[u8] = b"\x1b[D";
/// Plain Right, the key the tests bind to an insertion.
const PLAIN_RIGHT: &[u8] = b"\x1b[C";
/// Ctrl-A: move to the start of the line in all three shells.
const LINE_START: &[u8] = b"\x01";

/// The longest any one wait for the shell may take.
const STEP_TIMEOUT: Duration = Duration::from_secs(60);

/// The first `name` on `PATH` for which `usable` holds, as a full path.
fn first_on_path(name: &str, usable: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file() && usable(candidate))
}

/// A bash whose readline works: the dev shell's own bash is built without it,
/// and a bash without readline cannot bind keys.
fn readline_bash() -> Option<PathBuf> {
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
const LOCALE_CANDIDATES: [&str; 3] = ["C.UTF-8", "en_US.UTF-8", "UTF-8"];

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
fn utf8_locale() -> Option<&'static str> {
    static LOCALE: OnceLock<Option<&'static str>> = OnceLock::new();
    *LOCALE.get_or_init(|| {
        let bash = readline_bash().or_else(|| first_on_path("bash", |_| true))?;
        LOCALE_CANDIDATES
            .into_iter()
            .find(|locale| counts_one_character(&bash, locale))
    })
}

/// `(major, minor)` of the version `fish --version` printed (`fish, version
/// 4.0.8`, or `fish, version 4.1.0-123-gabcdef`), or `None` when `text` names
/// none.
fn parse_fish_version(text: &str) -> Option<(u32, u32)> {
    let (_, rest) = text.split_once("version ")?;
    let mut numbers = rest.split(|c: char| !c.is_ascii_digit() && c != '.');
    let mut parts = numbers.next()?.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// The version of the fish at `fish`.
fn fish_version(fish: &Path) -> Option<(u32, u32)> {
    let output = Command::new(fish)
        .arg("--version")
        .env_clear()
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    parse_fish_version(&String::from_utf8_lossy(&output.stdout))
}

/// The first zsh or fish on `PATH`.
fn shell_on_path(shell: TestShell) -> Option<PathBuf> {
    first_on_path(shell.program(), |_| true)
}

/// `output` without terminal control sequences: CSI, OSC (up to BEL or ST) and
/// `ESC` followed by an optional intermediate byte and a final byte.  Carriage
/// returns are dropped, so a redrawn line is one logical line.
fn strip_terminal_sequences(output: &[u8]) -> String {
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
fn find_from(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let tail = haystack.get(from..)?;
    tail.windows(needle.len())
        .position(|window| window == needle)
        .map(|offset| from + offset)
}

/// How many times `needle` occurs in `haystack`.
fn count_of(haystack: &[u8], needle: &[u8]) -> usize {
    haystack
        .windows(needle.len())
        .filter(|window| *window == needle)
        .count()
}

/// A shell running in a pty.
struct PtyShell {
    child: Box<dyn Child + Send + Sync>,
    writer: Box<dyn Write + Send>,
    // Kept alive so the pty stays open.
    _master: Box<dyn MasterPty + Send>,
    chunks: Receiver<Vec<u8>>,
    /// Everything the shell has written so far.
    output: Vec<u8>,
    /// Device-attributes, cursor-position and keyboard-flag queries already
    /// answered.
    answered_da1: usize,
    answered_cpr: usize,
    answered_keyboard: usize,
}

impl PtyShell {
    fn spawn(command: CommandBuilder) -> Self {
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

    fn send(&mut self, bytes: &[u8]) {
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
    fn wait_until(&mut self, what: &str, done: impl Fn(&[u8]) -> bool) {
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
    fn wait_for_first_prompt(&mut self) {
        self.wait_until("the first prompt", |out| {
            find_from(out, b"\x1b]133;B;", 0).is_some()
        });
    }

    /// Types `parts` in order, presses Enter, and waits until the command has
    /// finished and the next prompt is drawn: a `D` marker, then a `B` marker
    /// after it.
    fn run_line(&mut self, parts: &[&[u8]]) {
        let start = self.output.len();
        self.type_parts(parts);
        self.submit(start);
    }

    /// Types `parts` in order without pressing Enter.
    fn type_parts(&mut self, parts: &[&[u8]]) {
        for part in parts {
            self.send(part);
        }
    }

    /// Presses Enter and waits for the command to finish and the next prompt to
    /// be drawn; `start` is where the output of the line began.
    fn submit(&mut self, start: usize) {
        self.send(b"\r");
        self.wait_until("the command to finish", |out| {
            find_from(out, b"\x1b]133;D;", start)
                .and_then(|d| find_from(out, b"\x1b]133;B;", d))
                .is_some()
        });
    }

    /// What the terminal shows, without control sequences.
    fn screen(&self) -> String {
        strip_terminal_sequences(&self.output)
    }
}

impl Drop for PtyShell {
    fn drop(&mut self) {
        // The shell may already be gone; a failed kill changes nothing here.
        let _ = self.child.kill();
    }
}

/// The lines of `screen` that are command output of the form `R<digit>:...`.
/// A line holding a quote is a line of the command being edited (the second
/// line of a multi-line command starts the same way), not its output.
fn result_lines(screen: &str) -> Vec<&str> {
    screen
        .lines()
        .filter(|line| {
            let mut chars = line.chars();
            chars.next() == Some('R')
                && chars.next().is_some_and(|c| c.is_ascii_digit())
                && !line.contains('\'')
        })
        .collect()
}

/// What the shell is expected to show after the text of the "right at the end of
/// the line" step: nothing, or a history suggestion that plain `forward-char`
/// would accept.
#[derive(Clone, Copy)]
enum Suggestion<'a> {
    /// No suggestion is expected.
    Absent,
    /// This text is expected to be drawn as a suggestion before the keys are
    /// sent.
    Shown(&'a [u8]),
}

/// Whether the steps that type a combining mark run.
#[derive(Clone, Copy)]
enum Combining {
    /// They run: the locale reads UTF-8.
    Check,
    /// They do not: no UTF-8 locale was found.
    NoLocale,
    /// They do not: zsh with its default options moves by code point and draws
    /// a combining mark as `<0301>` markup, so one glyph is not one key there.
    /// The `COMBINING_CHARS` variant runs them.
    ZshDefaultOptions,
}

/// Whether the steps that only fish's `commandline` functions need run: a
/// command line of several lines (they measure the whole buffer) and a ZWJ
/// sequence (they step by cluster). bash and zsh move with their editors, which
/// have their own limits, so those steps are not part of their tests.
#[derive(Clone, Copy)]
enum FishSteps {
    /// They are not part of this shell's test.
    Absent,
    /// They run after the shared steps.
    Check,
}

/// What the steps of one run cover.
#[derive(Clone, Copy)]
struct Steps<'a> {
    suggestion: Suggestion<'a>,
    combining: Combining,
    fish: FishSteps,
}

/// Types the command lines that exercise the move keys, in a shell where plain
/// Right inserts `Q`, and checks what they printed.  With a
/// [`Suggestion::Shown`] the fourth line has a suggestion on screen when the
/// private right is pressed at its end; the key must not accept it.
fn drive_move_keys(shell: &mut PtyShell, steps: Steps<'_>) {
    let Steps {
        suggestion,
        combining,
        fish,
    } = steps;
    shell.wait_for_first_prompt();
    // The shell has now read a full line, so the typed lines below are not lost
    // to start-up.
    shell.run_line(&[b"true"]);
    // The control: plain Right runs the user's binding and inserts `Q`.
    shell.run_line(&[b"echo R1:ab", PLAIN_LEFT, PLAIN_LEFT, PLAIN_RIGHT, b"Z"]);
    // Private right moves past `a` and inserts nothing.
    shell.run_line(&[b"echo R2:ab", PLAIN_LEFT, PLAIN_LEFT, PRIVATE_RIGHT, b"Z"]);
    // Private left moves back from the end past `b`.
    shell.run_line(&[b"echo R3:ab", PRIVATE_LEFT, b"Z"]);
    // Private right at the end of the line moves nothing and inserts nothing,
    // and does not accept a suggestion drawn after the cursor.
    let start = shell.output.len();
    shell.type_parts(&[b"echo R4:ab"]);
    if let Suggestion::Shown(text) = suggestion {
        shell.wait_until("the autosuggestion", |out| {
            find_from(out, text, start).is_some()
        });
    }
    shell.type_parts(&[PRIVATE_RIGHT, PRIVATE_RIGHT, b"Z"]);
    shell.submit(start);
    // Private left at the start of the line moves nothing.
    shell.run_line(&[b"echo R5:ab", LINE_START, PRIVATE_LEFT, b"true; "]);
    let mut expected = vec!["R1:QZab", "R2:aZb", "R3:aZb", "R4:abZ", "R5:ab"];
    match combining {
        Combining::Check => {
            // `e` and a combining accent are one glyph, one key: the two lefts
            // from the end cross `x` and then `e` with its accent.
            shell.run_line(&[
                "echo R6:e\u{301}x".as_bytes(),
                PRIVATE_LEFT,
                PRIVATE_LEFT,
                b"Z",
            ]);
            // From the start, nine rights pass the eight characters of
            // `echo R7:` and then `e` with its accent, ending before `x`.
            let mut seven: Vec<&[u8]> = vec!["echo R7:e\u{301}x".as_bytes(), LINE_START];
            seven.extend(std::iter::repeat_n(PRIVATE_RIGHT, 9));
            seven.push(b"Z");
            shell.run_line(&seven);
            expected.push("R6:Ze\u{301}x");
            expected.push("R7:e\u{301}Zx");
        }
        Combining::ZshDefaultOptions => eprintln!(
            "SKIP: zsh without COMBINING_CHARS moves by code point and draws combining marks as markup: the combining-mark steps (R6, R7) run in the COMBINING_CHARS variant"
        ),
        Combining::NoLocale => eprintln!(
            "SKIP: no UTF-8 locale among {LOCALE_CANDIDATES:?}: the combining-mark steps (R6, R7) did not run"
        ),
    }
    match fish {
        FishSteps::Absent => {}
        FishSteps::Check => {
            // An open quote makes Enter insert a newline instead of running the
            // line. The cursor goes three left of the end (before `b`) on the
            // second line, then one right over `b`: a move measured against only
            // one line of the buffer would not reach it.
            let start = shell.output.len();
            shell.type_parts(&[
                b"echo 'R8:a",
                b"\r",
                b"R9:bc'",
                PLAIN_LEFT,
                PLAIN_LEFT,
                PLAIN_LEFT,
                PRIVATE_RIGHT,
                b"Z",
            ]);
            shell.submit(start);
            expected.push("R8:a");
            expected.push("R9:bZc");
            if matches!(combining, Combining::Check) {
                // A man, a zero width joiner and a woman are one glyph, one key:
                // the two lefts from the end cross `b` and then the whole
                // sequence.
                shell.run_line(&[
                    "echo R10:a\u{1f468}\u{200d}\u{1f469}b".as_bytes(),
                    PRIVATE_LEFT,
                    PRIVATE_LEFT,
                    b"Z",
                ]);
                expected.push("R10:aZ\u{1f468}\u{200d}\u{1f469}b");
            }
        }
    }

    let screen = shell.screen();
    assert_eq!(result_lines(&screen), expected, "screen: {screen:?}");
}

/// The synced scripts, the fake home and the other files a session needs.
struct Session {
    tmp: freminal_common::test_temp::TempDir,
}

impl Session {
    fn new() -> Self {
        let tmp = freminal_common::test_temp::tempdir().expect("tempdir");
        assert!(!sync_to_disk(&tmp.path().join("resources")).has_errors());
        std::fs::create_dir_all(tmp.path().join("home")).expect("mkdir home");
        Self { tmp }
    }

    /// Whether the combining-mark steps can run: the shells need a UTF-8 locale.
    fn combining() -> Combining {
        if utf8_locale().is_some() {
            Combining::Check
        } else {
            Combining::NoLocale
        }
    }

    fn resources(&self) -> PathBuf {
        self.tmp.path().join("resources")
    }

    fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }

    /// A command that starts `program` with a clean environment: only what an
    /// integrated freminal shell needs, and the tests' own `PATH`.
    fn command(&self, program: &Path) -> CommandBuilder {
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

/// bash with plain Right bound to insert `Q`, real script sourced from a
/// generated rcfile (as the other bash tests do, so the host's system bashrc
/// cannot leave state behind).
#[test]
fn bash_private_move_keys_move_without_running_the_users_right_binding() {
    let Some(bash) = readline_bash() else {
        eprintln!("SKIP: no bash with working readline on PATH");
        return;
    };
    let session = Session::new();
    let script = session.resources().join(TestShell::Bash.script());
    let inputrc = session.tmp.path().join("inputrc");
    std::fs::write(&inputrc, "").expect("write inputrc");
    let rcfile = session.tmp.path().join("rcfile");
    std::fs::write(
        &rcfile,
        format!(
            "{BASH_STATE_RESET}PS1='P> '\n. '{}'\nbind '\"\\e[C\": \"Q\"'\n",
            script.display()
        ),
    )
    .expect("write rcfile");

    let mut command = session.command(&bash);
    command.env("INPUTRC", &inputrc);
    command.env("HISTFILE", session.tmp.path().join("history"));
    command
        .args([
            std::ffi::OsStr::new("--rcfile"),
            rcfile.as_os_str(),
            std::ffi::OsStr::new("-i"),
        ])
        .expect("bash arguments");
    drive_move_keys(
        &mut PtyShell::spawn(command),
        Steps {
            suggestion: Suggestion::Absent,
            combining: Session::combining(),
            fish: FishSteps::Absent,
        },
    );
}

/// zsh started the way freminal starts it (`ZDOTDIR` holding the real
/// `.zshenv`), with the user's own `.zshrc` binding plain Right to a widget that
/// inserts `Q`, followed by `extra_rc`.
fn drive_zsh(extra_rc: &str, combining: Combining) {
    let Some(zsh) = shell_on_path(TestShell::Zsh) else {
        eprintln!("SKIP: zsh is not on PATH");
        return;
    };
    let session = Session::new();
    let user_dir = session.tmp.path().join("zdotdir");
    std::fs::create_dir_all(&user_dir).expect("mkdir zdotdir");
    // The user's first startup file: keep the host's global rc files out.
    std::fs::write(user_dir.join(".zshenv"), "setopt no_global_rcs\n").expect("write .zshenv");
    std::fs::write(
        user_dir.join(".zshrc"),
        format!(
            "\
PROMPT='P> '
HISTFILE=\"$HOME/.zsh_history\"
unsetopt BEEP
bindkey -e
ins-q() {{ LBUFFER+=Q }}
zle -N ins-q
for map in emacs viins; do bindkey -M $map '\\e[C' ins-q; done
# What an autosuggestion plugin does: the widgets a click must not run are
# replaced by one that inserts text.
zle -N forward-char ins-q
zle -N backward-char ins-q
# The test's own plain Left still moves: it is bound to the builtin.
for map in emacs viins; do bindkey -M $map '\\e[D' .backward-char; done
{extra_rc}
"
        ),
    )
    .expect("write .zshrc");

    let mut command = session.command(&zsh);
    command.env("ZDOTDIR", session.resources().join("zsh"));
    command.env("__FREMINAL_ZSH_ZDOTDIR", &user_dir);
    command.arg("-i").expect("zsh arguments");
    drive_move_keys(
        &mut PtyShell::spawn(command),
        Steps {
            suggestion: Suggestion::Absent,
            combining,
            fish: FishSteps::Absent,
        },
    );
}

/// zsh with its default options.
#[test]
fn zsh_private_move_keys_move_without_running_the_users_right_binding() {
    drive_zsh("", Combining::ZshDefaultOptions);
}

/// zsh with `COMBINING_CHARS`, under which its own `forward-char` moves by whole
/// cluster, as the private keys must.
#[test]
fn zsh_private_move_keys_move_by_cluster_with_combining_chars() {
    drive_zsh("setopt COMBINING_CHARS", Session::combining());
}

/// fish with the real script loaded the way freminal loads it (`vendor_conf.d`
/// under `XDG_DATA_DIRS`), the user's `config.fish` binding plain Right to an
/// insertion and installing `variant`'s private-key bindings on the fish under
/// test, whatever its own version would pick.
fn drive_fish_variant(fish: &Path, variant: &str) {
    let session = Session::new();
    let config_home = session.home().join(".config");
    std::fs::create_dir_all(config_home.join("fish")).expect("mkdir fish config");
    std::fs::write(
        config_home.join("fish").join("config.fish"),
        format!(
            "\
function fish_prompt; echo -n 'P> '; end
function fish_greeting; end
bind \\e\\[C 'commandline -i Q'
__freminal_bind_move_keys {variant}
"
        ),
    )
    .expect("write config.fish");
    // A history entry that continues the fourth test line, so fish shows an
    // autosuggestion there; `forward-char` would accept it.
    let data_home = session.home().join(".local/share");
    std::fs::create_dir_all(data_home.join("fish")).expect("mkdir fish data");
    std::fs::write(
        data_home.join("fish").join("fish_history"),
        "- cmd: echo R4:abSUGGESTED\n  when: 1700000000\n",
    )
    .expect("write fish history");

    let mut command = session.command(fish);
    command.env("XDG_CONFIG_HOME", &config_home);
    command.env("XDG_DATA_HOME", &data_home);
    command.env("XDG_DATA_DIRS", session.resources());
    command.arg("-i").expect("fish arguments");
    let mut shell = PtyShell::spawn(command);
    drive_move_keys(
        &mut shell,
        Steps {
            suggestion: Suggestion::Shown(b"SUGGESTED"),
            combining: Session::combining(),
            fish: FishSteps::Check,
        },
    );
    let screen = shell.screen();
    assert!(
        !screen.contains("commandline:") && !screen.to_lowercase().contains("error"),
        "{variant}: a key binding reported an error: {screen:?}"
    );
}

/// The first fish on `PATH` if its version is at least `minimum`; otherwise
/// prints a `SKIP:` line naming `missing` and returns `None`.
fn fish_with(minimum: (u32, u32), missing: &str) -> Option<PathBuf> {
    let Some(fish) = shell_on_path(TestShell::Fish) else {
        eprintln!("SKIP: fish is not on PATH");
        return None;
    };
    match fish_version(&fish) {
        Some(version) if version >= minimum => Some(fish),
        Some((major, minor)) => {
            eprintln!("SKIP: fish {major}.{minor} has no {missing}");
            None
        }
        None => {
            eprintln!("SKIP: the version of fish could not be read, so {missing} is unknown");
            None
        }
    }
}

/// fish 3.1 to 4.0.x: the script's cluster-aware functions that set
/// `commandline -C`, clamped at both ends of the buffer. They need
/// `commandline -C`, from fish 3.1.
#[test]
fn fish_commandline_private_move_keys_move_without_running_the_users_right_binding() {
    let Some(fish) = fish_with((3, 1), "`commandline -C`") else {
        return;
    };
    drive_fish_variant(&fish, "commandline");
}

#[test]
fn parse_fish_version_reads_the_major_and_minor_of_each_form() {
    assert_eq!(parse_fish_version("fish, version 3.1.2\n"), Some((3, 1)));
    assert_eq!(parse_fish_version("fish, version 4.0.8"), Some((4, 0)));
    assert_eq!(
        parse_fish_version("fish, version 4.1.0-123-gabcdef\n"),
        Some((4, 1))
    );
    assert_eq!(parse_fish_version("fish, version 10.12"), Some((10, 12)));
}

#[test]
fn parse_fish_version_rejects_text_without_a_version() {
    assert_eq!(parse_fish_version(""), None);
    assert_eq!(parse_fish_version("fish, version\n"), None);
    assert_eq!(parse_fish_version("fish, version 4\n"), None);
    assert_eq!(parse_fish_version("fish, version x.y\n"), None);
    assert_eq!(parse_fish_version("zsh 5.9"), None);
}

#[test]
fn strip_terminal_sequences_removes_csi_osc_and_escape_pairs() {
    let raw = b"a\x1b[1;31mb\x1b]133;A;aid=x\x07c\x1b]7;file://h/p\x1b\\d\x1b(Be\x1b=f\r\ng";
    assert_eq!(strip_terminal_sequences(raw), "abcdef\ng");
}
