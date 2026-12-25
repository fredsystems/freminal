// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Checks that the integration scripts do not move a prompt.
//!
//! The scripts emit OSC 133 markers only: they never ask the terminal for a fresh
//! line (`OSC 133 ; L`), and `A` and `N` move no cursor, so each shell's prompt
//! lands where the shell drew it.  Each test starts a real bash, zsh (with
//! `PROMPT_SP`, its default) or fish in a pty with the real script sourced, runs
//! `printf foo` (no newline) and then `printf 'bar\n'`, and feeds everything the
//! shell wrote to freminal's emulator twice: as written, and with every OSC 133
//! sequence removed.  The two screens and cursors must be identical, so the
//! markers moved nothing.  The layout of the full run is then checked too: bash
//! draws its prompt right after `foo`, zsh and fish put their omitted-newline mark
//! after `foo` and the prompt on the next row, and after a command ending in a
//! newline all three prompt on the row below its output.
//!
//! A shell that is not installed (for bash, one without working readline) is
//! skipped with a visible `SKIP:` line.

use std::ffi::OsStr;

use freminal_terminal_emulator::state::internal::TerminalState;

use super::test_shells::{
    BASH_STATE_RESET, PtyShell, Session, TestShell, find_from, quote, readline_bash, shell_on_path,
};

/// The size of the pty and of the emulator the output is replayed into.
const COLUMNS: usize = 100;
const ROWS: usize = 24;

/// What a shell draws between `foo` (printed without a newline) and its next
/// prompt.
#[derive(Clone, Copy)]
enum OmittedNewline {
    /// Nothing: the prompt follows `foo` on the same row.
    NoMark,
    /// A mark of its own after `foo`, and the prompt on the next row.
    Marked,
}

/// `output` without any OSC 133 sequence (terminated by BEL or `ESC \`).
fn without_osc_133(output: &[u8]) -> Vec<u8> {
    const INTRODUCER: &[u8] = b"\x1b]133;";
    let mut kept = Vec::with_capacity(output.len());
    let mut index = 0;
    while let Some(&byte) = output.get(index) {
        if output
            .get(index..)
            .is_some_and(|tail| tail.starts_with(INTRODUCER))
        {
            index += INTRODUCER.len();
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
        } else {
            kept.push(byte);
            index += 1;
        }
    }
    kept
}

/// What freminal's emulator shows after being fed `bytes`: the text of every
/// screen row (without trailing blanks) and the cursor as `(column, row)`.
fn replay(bytes: &[u8]) -> (Vec<String>, (usize, usize)) {
    // The emulator answers the shell's queries on this channel; nothing reads it.
    let (tx, _rx) = crossbeam_channel::unbounded();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLUMNS, ROWS, 0, 0);
    state.handle_incoming_data(bytes);
    let buffer = state.handler.buffer();
    let rows = (0..ROWS)
        .map(|screen_row| {
            let Some(index) = buffer.screen_row_index(screen_row) else {
                return String::new();
            };
            let text: String = buffer.rows()[index]
                .cells()
                .iter()
                .filter(|cell| !cell.is_continuation())
                .map(|cell| cell.into_utf8(buffer.clusters()))
                .collect();
            text.trim_end().to_string()
        })
        .collect();
    let pos = state.handler.cursor_pos();
    (rows, (pos.x, pos.y))
}

/// Runs `printf foo` and then `printf 'bar\n'` in `shell`, each to the next
/// prompt, and returns everything the shell wrote.
fn run_commands(mut shell: PtyShell) -> Vec<u8> {
    shell.wait_for_first_prompt();
    shell.run_line(&[b"printf foo"]);
    let start = shell.output.len();
    shell.run_line(&[b"printf 'bar\\n'"]);
    // fish emits its `B` marker before it draws the prompt text, so the run is
    // over only once that text has been written after the command's `D` marker.
    shell.wait_until("the last prompt text", |out| {
        find_from(out, b"\x1b]133;D;", start)
            .and_then(|d| find_from(out, b"P> ", d))
            .is_some()
    });
    shell.output.clone()
}

/// Checks the markers moved nothing and the prompts sit where `omitted` says.
fn check(output: &[u8], omitted: OmittedNewline) {
    let shown = String::from_utf8_lossy(output);
    assert!(
        shown.contains("\x1b]133;A"),
        "no OSC 133 A marker, so the comparison would prove nothing: {shown:?}"
    );
    assert!(
        !shown.contains("\x1b]133;L"),
        "the script asked for a fresh line (OSC 133 L): {shown:?}"
    );

    let (rows, cursor) = replay(output);
    let (plain_rows, plain_cursor) = replay(&without_osc_133(output));
    assert_eq!(rows, plain_rows, "the markers changed the screen");
    assert_eq!(cursor, plain_cursor, "the markers moved the cursor");

    let screen = format!("{rows:#?}");
    // The typed command lines start with the prompt; the output rows do not.
    let foo = rows
        .iter()
        .position(|row| row.starts_with("foo"))
        .unwrap_or_else(|| panic!("no row of `foo`; screen: {screen}"));
    let after_foo = rows[foo].strip_prefix("foo").unwrap_or_default();
    match omitted {
        OmittedNewline::NoMark => assert!(
            after_foo.starts_with("P>"),
            "the prompt is not right after `foo`; screen: {screen}"
        ),
        OmittedNewline::Marked => {
            assert!(
                !after_foo.trim().is_empty() && !after_foo.contains("P>"),
                "no omitted-newline mark after `foo`; screen: {screen}"
            );
            assert!(
                rows.get(foo + 1).is_some_and(|row| row.starts_with("P>")),
                "the prompt is not on the row after the mark; screen: {screen}"
            );
        }
    }
    let bar = rows
        .iter()
        .position(|row| row == "bar")
        .unwrap_or_else(|| panic!("no row of `bar`; screen: {screen}"));
    assert!(
        rows.get(bar + 1).is_some_and(|row| row.starts_with("P>")),
        "the prompt is not on the row after `bar`; screen: {screen}"
    );
}

#[test]
fn bash_prompt_is_where_bash_drew_it() {
    let Some(bash) = readline_bash() else {
        eprintln!("SKIP: bash with working readline is not installed");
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
            "{BASH_STATE_RESET}PS1='P> '\n. {}\n",
            quote(&script.display().to_string())
        ),
    )
    .expect("write rcfile");
    let mut command = session.command(&bash);
    command.env("INPUTRC", &inputrc);
    command.env("HISTFILE", session.tmp.path().join("history"));
    command
        .args([OsStr::new("--rcfile"), rcfile.as_os_str(), OsStr::new("-i")])
        .expect("bash arguments");
    check(
        &run_commands(PtyShell::spawn(command)),
        OmittedNewline::NoMark,
    );
}

#[test]
fn zsh_prompt_is_where_zsh_drew_it() {
    let Some(zsh) = shell_on_path(TestShell::Zsh) else {
        eprintln!("SKIP: zsh is not installed");
        return;
    };
    let session = Session::new();
    let user_dir = session.tmp.path().join("zdotdir");
    std::fs::create_dir_all(&user_dir).expect("mkdir zdotdir");
    // Keep the host's global rc files out; PROMPT_SP stays at its default (on).
    // zsh always reads the global zshenv first and no option skips it;
    // `no_global_rcs` only keeps the later global files out.  A host global
    // zshenv that exports ZDOTDIR would therefore defeat this test, a known
    // limitation of running against the host's own /etc.
    std::fs::write(user_dir.join(".zshenv"), "setopt no_global_rcs\n").expect("write .zshenv");
    std::fs::write(
        user_dir.join(".zshrc"),
        "PROMPT='P> '\nHISTFILE=\"$HOME/.zsh_history\"\nunsetopt BEEP\n",
    )
    .expect("write .zshrc");
    let mut command = session.command(&zsh);
    command.env("ZDOTDIR", session.resources().join("zsh"));
    command.env("__FREMINAL_ZSH_ZDOTDIR", &user_dir);
    command.arg("-i").expect("zsh arguments");
    check(
        &run_commands(PtyShell::spawn(command)),
        OmittedNewline::Marked,
    );
}

#[test]
fn fish_prompt_is_where_fish_drew_it() {
    let Some(fish) = shell_on_path(TestShell::Fish) else {
        eprintln!("SKIP: fish is not installed");
        return;
    };
    let session = Session::new();
    let config_home = session.home().join(".config");
    let data_home = session.home().join(".local/share");
    std::fs::create_dir_all(&config_home).expect("mkdir fish config home");
    std::fs::create_dir_all(&data_home).expect("mkdir fish data home");
    let mut command = session.command(&fish);
    command.env("XDG_CONFIG_HOME", &config_home);
    command.env("XDG_DATA_HOME", &data_home);
    // `--no-config` keeps the host's system configuration out; the script and the
    // prompt are set up by init commands instead.
    command
        .args([
            OsStr::new("--no-config"),
            OsStr::new("-C"),
            session
                .fish_init("function fish_prompt; echo -n 'P> '; end")
                .as_os_str(),
            OsStr::new("-i"),
        ])
        .expect("fish arguments");
    check(
        &run_commands(PtyShell::spawn(command)),
        OmittedNewline::Marked,
    );
}

#[test]
fn without_osc_133_removes_both_terminators_and_nothing_else() {
    let raw = b"a\x1b]133;A;aid=x\x07b\x1b]133;D;0\x1b\\c\x1b]7;file://h/p\x07d\x1b[1me";
    assert_eq!(
        without_osc_133(raw),
        b"abc\x1b]7;file://h/p\x07d\x1b[1me".to_vec()
    );
}
