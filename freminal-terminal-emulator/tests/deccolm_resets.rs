// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a column mode switch (`?3h` / `?3l`) resets, end to end through the
//! parser. xterm's `set_column_mode` (`charproc.c`) calls `xterm_ResetDouble`,
//! `resetMargins` (top/bottom and left/right) and `CursorSet(0, 0)`; left and
//! right margin mode itself is not changed.

use freminal_buffer::row::LineWidth;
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
fn switching_columns_keeps_left_and_right_margin_mode_set() {
    let state = run(b"\x1b[?40h\x1b[?69h\x1b[3;6s\x1b[?3h");
    assert_eq!(
        state.handler.buffer().is_declrmm_enabled(),
        freminal_common::buffer_states::modes::declrmm::Declrmm::Enabled
    );
}
