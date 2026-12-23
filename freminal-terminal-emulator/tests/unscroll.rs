// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Kitty unscroll (`CSI Ps + T`) end to end through the emulator: lines come
//! back from the scrollback onto the top of the screen, the alternate screen
//! behaves as SD, and the renumbering reaches the reflow log.

use freminal_terminal_emulator::interface::TerminalEmulator;

const COLS: usize = 20;
const ROWS: usize = 6;

/// An emulator showing `ROWS` rows, after `lines` numbered lines (`l00`, ...)
/// each ended with CR LF, so the newest lines are on screen and the oldest in
/// scrollback.
fn emulator_with_lines(lines: usize) -> TerminalEmulator {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    emu.handle_resize_event(COLS, ROWS, 8, 16);
    for n in 0..lines {
        emu.handle_incoming_data(format!("l{n:02}\r\n").as_bytes());
    }
    emu
}

/// The text of every stored row, trailing blanks trimmed.
fn rows_text(emu: &TerminalEmulator) -> Vec<String> {
    let buffer = emu.internal.handler.buffer();
    buffer
        .rows()
        .iter()
        .map(|row| {
            let text: String = row
                .cells()
                .iter()
                .map(|cell| cell.into_utf8(buffer.clusters()))
                .collect();
            text.trim_end().to_owned()
        })
        .collect()
}

/// The text of the rows the screen shows.
fn screen_text(emu: &TerminalEmulator) -> Vec<String> {
    let all = rows_text(emu);
    all[all.len() - ROWS..].to_vec()
}

fn strings(lines: &[&str]) -> Vec<String> {
    lines.iter().map(|&line| line.to_owned()).collect()
}

#[test]
fn unscroll_restores_the_newest_scrollback_lines_above_the_screen() {
    let mut emu = emulator_with_lines(20);
    assert_eq!(
        screen_text(&emu),
        strings(&["l15", "l16", "l17", "l18", "l19", ""]),
        "fixture"
    );

    emu.handle_incoming_data(b"\x1b[2+T");

    assert_eq!(
        screen_text(&emu),
        strings(&["l13", "l14", "l15", "l16", "l17", "l18"]),
        "the two newest scrollback lines are back; two fell off the bottom"
    );
}

#[test]
fn unscroll_with_no_parameter_restores_one_line() {
    let mut emu = emulator_with_lines(20);

    emu.handle_incoming_data(b"\x1b[+T");

    assert_eq!(
        screen_text(&emu),
        strings(&["l14", "l15", "l16", "l17", "l18", "l19"])
    );
}

#[test]
fn unscroll_fills_with_blank_lines_when_the_scrollback_runs_out() {
    let mut emu = emulator_with_lines(7);
    // Two lines are in scrollback; ask for more than there are.
    emu.handle_incoming_data(b"\x1b[4+T");

    let screen = screen_text(&emu);
    assert_eq!(screen.len(), ROWS);
    assert_eq!(&screen[..2], &strings(&["", ""])[..], "blank lines above");
    assert_eq!(&screen[2..4], &strings(&["l00", "l01"])[..]);
}

#[test]
fn unscroll_on_the_alternate_screen_is_scroll_down() {
    let mut with_unscroll = emulator_with_lines(10);
    let mut with_sd = emulator_with_lines(10);
    for emu in [&mut with_unscroll, &mut with_sd] {
        emu.handle_incoming_data(b"\x1b[?1049h\x1b[Halt one\r\nalt two\r\nalt three");
    }

    with_unscroll.handle_incoming_data(b"\x1b[2+T");
    with_sd.handle_incoming_data(b"\x1b[2T");

    assert_eq!(rows_text(&with_unscroll), rows_text(&with_sd));
    assert_eq!(screen_text(&with_unscroll)[0], "");
    assert_eq!(screen_text(&with_unscroll)[2], "alt one");
}

#[test]
fn unscroll_that_moves_rows_is_one_reflow_log_entry() {
    let mut emu = emulator_with_lines(20);
    let before = emu.build_snapshot().reflow_latest;

    emu.handle_incoming_data(b"\x1b[2+T");
    let snapshot = emu.build_snapshot();

    assert_eq!(snapshot.reflow_latest, before.next());
}
