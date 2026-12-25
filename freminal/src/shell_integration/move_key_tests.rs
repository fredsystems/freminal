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

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::test_shells::{
    BASH_STATE_RESET, LOCALE_CANDIDATES, PtyShell, Session, TestShell, find_from, quote,
    readline_bash, shell_on_path, strip_terminal_sequences, utf8_locale,
};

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

/// Whether the combining-mark steps can run: the shells need a UTF-8 locale.
fn combining() -> Combining {
    if utf8_locale().is_some() {
        Combining::Check
    } else {
        Combining::NoLocale
    }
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
            "NOTE: the combining-mark steps (R6, R7) run in the zsh COMBINING_CHARS variant, not here: zsh without that option moves by code point and draws combining marks as markup"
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
            "{BASH_STATE_RESET}PS1='P> '\n. {}\nbind '\"\\e[C\": \"Q\"'\n",
            quote(&script.display().to_string())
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
            combining: combining(),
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
    // zsh always reads the global zshenv first and no option skips it;
    // `no_global_rcs` only keeps the later global files out.  A host global
    // zshenv that exports ZDOTDIR would therefore defeat this test, a known
    // limitation of running against the host's own /etc.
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
    drive_zsh("setopt COMBINING_CHARS", combining());
}

/// fish with the real script loaded the way freminal loads it (`vendor_conf.d`
/// under `XDG_DATA_DIRS`), the user's `config.fish` binding plain Right to an
/// insertion and installing `variant`'s private-key bindings on the fish under
/// test, whatever its own version would pick.
fn drive_fish_variant(fish: &Path, variant: &str) {
    let session = Session::new();
    let config_home = session.home().join(".config");
    std::fs::create_dir_all(&config_home).expect("mkdir fish config home");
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
    // `--no-config` keeps the host's system configuration out; the script, the
    // prompt and the bindings are set up by the init command instead.  It also
    // leaves `fish_history` empty (no history), so the init names the session
    // whose file holds the entry written above.
    let init = session.fish_init(&format!(
        "set -g fish_history fish; function fish_prompt; echo -n 'P> '; end; bind \\e\\[C 'commandline -i Q'; __freminal_bind_move_keys {variant}"
    ));
    command
        .args([
            std::ffi::OsStr::new("--no-config"),
            std::ffi::OsStr::new("-C"),
            init.as_os_str(),
            std::ffi::OsStr::new("-i"),
        ])
        .expect("fish arguments");
    let mut shell = PtyShell::spawn(command);
    drive_move_keys(
        &mut shell,
        Steps {
            suggestion: Suggestion::Shown(b"SUGGESTED"),
            combining: combining(),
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
