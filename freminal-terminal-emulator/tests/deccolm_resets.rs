// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a column mode switch (`?3h` / `?3l`) resets, end to end through the
//! parser. xterm's `set_column_mode` (`charproc.c`) calls `xterm_ResetDouble`,
//! `resetMargins` (top/bottom and left/right) and `CursorSet(0, 0)`. The VT510
//! DECCOLM page also turns left and right margin mode off, which xterm's code
//! does not, and origin mode is cleared only when the width changes. An
//! XTRESTORE of `?3` is xterm's `restoremodes`, not a DECCOLM: it clears the
//! screen, homes the cursor and resizes only when the width differs.

use crossbeam_channel::Receiver;
use freminal_buffer::buffer::WrapState;
use freminal_buffer::row::LineWidth;
use freminal_common::buffer_states::modes::declrmm::Declrmm;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 4;

fn run_at(cols: usize, stream: &[u8]) -> TerminalState {
    // The receiver is dropped: nothing in these streams needs a reply.
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(cols, ROWS, 8, 16);
    state.handle_incoming_data(stream);
    state
}

fn run(stream: &[u8]) -> TerminalState {
    run_at(COLS, stream)
}

fn run_with_replies(cols: usize, stream: &[u8]) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(cols, ROWS, 8, 16);
    state.handle_incoming_data(stream);
    (state, rx)
}

/// Every byte the terminal has written back so far.
fn replies(rx: &Receiver<PtyWrite>) -> Vec<u8> {
    rx.try_iter()
        .filter_map(|w| match w {
            PtyWrite::Write(bytes) => Some(bytes),
            _ => None,
        })
        .flatten()
        .collect()
}

fn row_text(state: &TerminalState, row: usize) -> String {
    let buffer = state.handler.buffer();
    let start = buffer.rows().len().saturating_sub(buffer.terminal_height());
    (0..buffer.terminal_width())
        .map(|col| {
            buffer
                .rows()
                .get(start + row)
                .and_then(|r| r.cells().get(col))
                .map_or_else(|| " ".to_string(), |cell| cell.into_utf8(buffer.clusters()))
        })
        .collect()
}

/// A double line on the alternate screen with DECLRMM, margins 3..6 and origin
/// mode set, the alternate screen current: the only way to a double line and
/// margins together.
const DOUBLE_LINE_WITH_MARGINS: &[u8] =
    b"\x1b[?40h\x1b[?47h\x1b#6\x1b[?47l\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[?47h";

fn assert_every_row_single(state: &TerminalState) {
    let buffer = state.handler.buffer();
    let start = buffer.rows().len().saturating_sub(buffer.terminal_height());
    for row in 0..buffer.terminal_height() {
        assert_eq!(
            buffer.rows()[start + row].line_width,
            LineWidth::Normal,
            "row {row}"
        );
    }
}

const DOUBLE_ROWS: &[u8] = b"\x1b[?40h\x1b#6a\r\n\x1b#3b\r\n\x1b#4c\r\n\x1b#6d";

#[test]
fn switching_to_132_columns_makes_every_row_single_width() {
    let mut stream = DOUBLE_ROWS.to_vec();
    stream.extend_from_slice(b"\x1b[?3h");
    let state = run(&stream);
    assert_eq!(state.handler.buffer().terminal_width(), 132);
    assert_every_row_single(&state);
}

#[test]
fn switching_back_to_80_columns_makes_every_row_single_width() {
    let mut stream = b"\x1b[?40h\x1b[?3h".to_vec();
    stream.extend_from_slice(b"\x1b#6a\r\n\x1b#3b\r\n\x1b#4c\r\n\x1b#6d\x1b[?3l");
    let state = run(&stream);
    assert_eq!(state.handler.buffer().terminal_width(), COLS);
    assert_every_row_single(&state);
}

#[test]
fn a_switch_that_keeps_the_width_still_makes_every_row_single_width() {
    // Resizing rebuilds the rows when the width changes; with the width kept
    // nothing but the reset itself clears the line sizes.
    let mut stream = DOUBLE_ROWS.to_vec();
    stream.extend_from_slice(b"\x1b[?3h");
    let state = run_at(132, &stream);
    assert_eq!(state.handler.buffer().terminal_width(), 132);
    assert_every_row_single(&state);
}

#[test]
fn a_switch_that_keeps_the_width_resets_the_margins() {
    let state = run_at(132, b"\x1b[?40h\x1b[?69h\x1b[3;6s\x1b[?3h");
    assert_eq!(state.handler.buffer().left_right_margins(), (0, 131));
}

#[test]
fn without_allowing_the_switch_nothing_is_reset() {
    let state = run(b"\x1b[?40l\x1b#6\x1b[?3h");
    assert_eq!(state.handler.buffer().terminal_width(), COLS);
    let buffer = state.handler.buffer();
    let start = buffer.rows().len().saturating_sub(buffer.terminal_height());
    assert_eq!(buffer.rows()[start].line_width, LineWidth::DoubleWidth);
}

#[test]
fn switching_columns_resets_the_margins_to_the_new_edges() {
    let state = run(b"\x1b[?40h\x1b[?69h\x1b[3;6s\x1b[?3h");
    assert_eq!(state.handler.buffer().left_right_margins(), (0, 131));

    let state = run(b"\x1b[?40h\x1b[?3h\x1b[?69h\x1b[3;6s\x1b[?3l");
    assert_eq!(state.handler.buffer().left_right_margins(), (0, COLS - 1));
}

#[test]
fn switching_columns_turns_left_and_right_margin_mode_off() {
    let (state, rx) = run_with_replies(COLS, b"\x1b[?40h\x1b[?69h\x1b[3;6s\x1b[?3h\x1b[?69$p");
    assert_eq!(
        state.handler.buffer().is_declrmm_enabled(),
        Declrmm::Disabled
    );
    assert_eq!(replies(&rx), b"\x1b[?69;2$y");
}

#[test]
fn after_a_switch_decslrm_no_longer_sets_margins() {
    let state = run_at(132, b"\x1b[?40h\x1b[?69h\x1b[?3h\x1b[3;6s");
    assert_eq!(state.handler.buffer().left_right_margins(), (0, 131));
}

#[test]
fn a_switch_that_keeps_the_width_keeps_origin_mode() {
    let (_state, rx) = run_with_replies(132, b"\x1b[?40h\x1b[?6h\x1b[?3h\x1b[?6$p");
    assert_eq!(replies(&rx), b"\x1b[?6;1$y");
}

#[test]
fn a_switch_that_changes_the_width_clears_origin_mode() {
    let (_state, rx) = run_with_replies(COLS, b"\x1b[?40h\x1b[?6h\x1b[?3h\x1b[?6$p");
    assert_eq!(replies(&rx), b"\x1b[?6;2$y");
}

// ── XTRESTORE of ?3 ──────────────────────────────────────────────────────

#[test]
fn restoring_the_same_width_keeps_the_line_size_margins_and_modes_and_clears_and_homes() {
    let mut stream = DOUBLE_LINE_WITH_MARGINS.to_vec();
    stream.extend_from_slice(b"\x1b[?3sxyz\x1b[?3r\x1b[?6$p\x1b[?69$p");
    let (state, rx) = run_with_replies(132, &stream);
    let buffer = state.handler.buffer();
    assert_eq!(buffer.terminal_width(), 132);
    let start = buffer.rows().len().saturating_sub(buffer.terminal_height());
    assert_eq!(buffer.rows()[start].line_width, LineWidth::DoubleWidth);
    assert_eq!(buffer.left_right_margins(), (2, 5));
    assert_eq!(buffer.is_declrmm_enabled(), Declrmm::Enabled);
    assert_eq!(row_text(&state, 0).trim(), "");
    let pos = buffer.cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (2, 0));
    assert_eq!(buffer.wrap_state(), WrapState::Settled);
    assert_eq!(replies(&rx), b"\x1b[?6;1$y\x1b[?69;1$y");
}

#[test]
fn restoring_another_width_resizes_and_resets_the_margins_and_origin_mode() {
    let (state, rx) = run_with_replies(
        COLS,
        b"\x1b[?40h\x1b[?3s\x1b[?3h\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[3;4H\x1b[?3r\x1b[?6$p\x1b[?69$p",
    );
    let buffer = state.handler.buffer();
    assert_eq!(buffer.terminal_width(), COLS);
    let pos = buffer.cursor_screen_pos();
    // Homed before the resize with origin mode and the 3;6 margins still set,
    // so at the left margin; the resize does not move the cursor.
    assert_eq!((pos.x, pos.y), (2, 0));
    assert_eq!(buffer.left_right_margins(), (0, COLS - 1));
    assert_eq!(buffer.is_declrmm_enabled(), Declrmm::Enabled);
    assert_eq!(replies(&rx), b"\x1b[?6;2$y\x1b[?69;1$y");
}

#[test]
fn a_restored_132_records_the_width_so_a_later_switch_back_returns_to_it() {
    // `?3s` saves 132, `?3l` returns to 10, `?3r` restores 132, and `?3l` must
    // go back to 10 as after a typed `?3h`.
    let state = run(b"\x1b[?40h\x1b[?3h\x1b[?3s\x1b[?3l\x1b[?3r");
    assert_eq!(state.handler.buffer().terminal_width(), 132);
    let state = run(b"\x1b[?40h\x1b[?3h\x1b[?3s\x1b[?3l\x1b[?3r\x1b[?3l");
    assert_eq!(state.handler.buffer().terminal_width(), COLS);
}

/// A line of `len` letters that wraps past the top of a screen of `ROWS` rows,
/// so the top visible row continues a row in the scrollback.
fn straddling_line(len: usize) -> Vec<u8> {
    (0..len)
        .map(|i| b'a' + u8::try_from(i % 26).unwrap_or(0))
        .collect()
}

fn assert_blank_and_homed(state: &TerminalState) {
    for row in 0..ROWS {
        assert_eq!(row_text(state, row).trim(), "", "row {row}");
    }
    let pos = state.handler.buffer().cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (0, 0));
}

#[test]
fn restoring_a_wider_width_leaves_no_tail_of_a_line_that_straddled_the_scrollback() {
    let mut stream = b"\x1b[?40h\x1b[?3s".to_vec();
    stream.extend(straddling_line(60));
    stream.extend_from_slice(b"\x1b[?3r");
    assert_blank_and_homed(&run(&stream));
}

#[test]
fn restoring_a_narrower_width_leaves_no_tail_of_a_line_that_straddled_the_scrollback() {
    let mut stream = b"\x1b[?40h\x1b[?3s".to_vec();
    stream.extend(straddling_line(500));
    stream.extend_from_slice(b"\x1b[?3r");
    assert_blank_and_homed(&run_at(100, &stream));
}

#[test]
fn a_width_changing_switch_leaves_no_tail_of_a_line_that_straddled_the_scrollback() {
    let mut stream = b"\x1b[?40h".to_vec();
    stream.extend(straddling_line(60));
    stream.extend_from_slice(b"\x1b[?3h");
    assert_blank_and_homed(&run(&stream));
}

#[test]
fn restoring_does_nothing_while_column_switching_is_not_allowed() {
    let stream = b"\x1b[?3s\x1b[?40l\x1b#6a\x1b[?3r".to_vec();
    let state = run_at(132, &stream);
    assert_eq!(row_text(&state, 0).trim(), "a");
}
