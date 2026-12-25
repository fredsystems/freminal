// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! CUB (`CSI Ps D`) follows the reverse-wrap rules of backspace, driven end to
//! end through the escape-sequence parser.
//!
//! xterm runs CUB through the same `CursorBack` routine as BS (`cursor.c`), so
//! `?45` and `?1045` make it wrap to the row above, and a cursor in the
//! pending-wrap state is on the last column rather than past it. See
//! `freminal-buffer/src/buffer/reverse_wrap_tests.rs` for the buffer-level
//! cases.

use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 4;

fn make_state() -> TerminalState {
    // The receiver is dropped: nothing in these streams needs a reply.
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    state
}

/// The cursor as `(screen column, screen row)`, both zero-based.
fn cursor(state: &TerminalState) -> (usize, usize) {
    let pos = state.handler.buffer().cursor_screen_pos();
    (pos.x, pos.y)
}

/// Fifteen letters: the first ten fill row 0 and autowrap continues the line
/// onto row 1, so row 1 is a soft-wrapped continuation of row 0.
const SOFT_WRAPPED: &[u8] = b"abcdefghijklmno";

#[test]
fn cub_wraps_onto_a_soft_wrapped_row_with_reverse_wrap() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?45h");
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;1H");
    assert_eq!(cursor(&state), (0, 1));

    state.handle_incoming_data(b"\x1b[D");

    assert_eq!(cursor(&state), (9, 0), "one column left of column 0 wraps");
}

#[test]
fn cub_wraps_onto_a_soft_wrapped_row_with_extended_reverse_wrap() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?1045h");
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;1H");

    state.handle_incoming_data(b"\x1b[3D");

    assert_eq!(cursor(&state), (7, 0), "one move to wrap, two more to 7");
}

#[test]
fn cub_with_reverse_wrap_does_not_wrap_onto_a_hard_break_row() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?45h");
    state.handle_incoming_data(b"first\r\nsecond");
    state.handle_incoming_data(b"\x1b[2;1H");

    state.handle_incoming_data(b"\x1b[D");

    assert_eq!(cursor(&state), (0, 1), "?45 only wraps a continued line");
}

#[test]
fn cub_with_extended_reverse_wrap_wraps_onto_a_hard_break_row() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?1045h");
    state.handle_incoming_data(b"first\r\nsecond");
    state.handle_incoming_data(b"\x1b[2;1H");

    state.handle_incoming_data(b"\x1b[D");

    assert_eq!(cursor(&state), (9, 0));
}

#[test]
fn cub_with_extended_reverse_wrap_cycles_from_the_region_top_to_its_bottom() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?1045h");
    // Scroll region rows 2..3 (one-based); the cursor sits on its top row.
    state.handle_incoming_data(b"\x1b[2;3r\x1b[2;1H");
    assert_eq!(cursor(&state), (0, 1));

    state.handle_incoming_data(b"\x1b[D");

    assert_eq!(
        cursor(&state),
        (9, 2),
        "the top of the region wraps to its bottom"
    );
}

#[test]
fn cub_without_reverse_wrap_stops_at_column_zero() {
    let mut state = make_state();
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;3H");

    state.handle_incoming_data(b"\x1b[9D");

    assert_eq!(cursor(&state), (0, 1));
}

#[test]
fn cub_moves_from_the_last_column_when_a_wrap_is_pending() {
    let mut state = make_state();
    // Ten letters fill the row and leave the wrap pending.
    state.handle_incoming_data(b"abcdefghij");

    state.handle_incoming_data(b"\x1b[3D");

    assert_eq!(cursor(&state), (COLS - 1 - 3, 0));
}

#[test]
fn cub_from_a_pending_wrap_counts_it_as_a_move_with_reverse_wrap() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?45h");
    state.handle_incoming_data(b"abcdefghij");

    state.handle_incoming_data(b"\x1b[D");
    assert_eq!(
        cursor(&state),
        (COLS - 1, 0),
        "the one move only clears the pending wrap"
    );

    state.handle_incoming_data(b"\x1b[D");
    assert_eq!(cursor(&state), (COLS - 2, 0));
}

#[test]
fn cub_right_of_the_right_margin_stops_at_the_left_margin() {
    let mut state = make_state();
    // DECLRMM on with margins at columns 3..6 (one-based); the cursor is placed
    // to the right of the right margin.
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;6s\x1b[1;9H");
    assert_eq!(cursor(&state), (8, 0));

    state.handle_incoming_data(b"\x1b[50D");

    assert_eq!(
        cursor(&state),
        (2, 0),
        "clamps to the left margin, not column 0"
    );
}

#[test]
fn cub_right_of_the_right_margin_moves_by_n_when_it_does_not_reach_the_margin() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;6s\x1b[1;9H");
    assert_eq!(cursor(&state), (8, 0));

    state.handle_incoming_data(b"\x1b[2D");

    assert_eq!(cursor(&state), (6, 0));
}

#[test]
fn cub_with_autowrap_off_does_not_wrap_under_either_mode() {
    for mode in ["\x1b[?45h", "\x1b[?1045h", "\x1b[?45h\x1b[?1045h"] {
        let mut state = make_state();
        state.handle_incoming_data(b"\x1b[?7l");
        state.handle_incoming_data(mode.as_bytes());
        state.handle_incoming_data(b"abc\r\ndef\x1b[2;2H");
        assert_eq!(cursor(&state), (1, 1));

        state.handle_incoming_data(b"\x1b[5D");

        assert_eq!(cursor(&state), (0, 1), "mode {mode:?} needs DECAWM");
    }
}

#[test]
fn cub_with_a_huge_count_completes_and_lands_where_the_ring_says() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?1045h");
    // Row 1, column 3: with every row reachable the whole screen is a ring of
    // `COLS * ROWS` cells, one cell per move.
    state.handle_incoming_data(b"\x1b[2;4H");
    assert_eq!(cursor(&state), (3, 1));

    state.handle_incoming_data(b"\x1b[2147483647D");

    let ring = COLS * ROWS;
    let start = COLS + 3;
    // The count is capped at 65535, as xterm caps a parameter.
    let n = 65_535_usize % ring;
    let landed = (start + ring - n) % ring;
    assert_eq!(cursor(&state), (landed % COLS, landed / COLS));
}

// VT52 `ESC D` is cursor left. xterm maps it to the same `CursorBack(1)` as
// CUB and BS, so it follows the same rules.

/// Leave ANSI mode for VT52 (`CSI ? 2 l`).
const ENTER_VT52: &[u8] = b"\x1b[?2l";

#[test]
fn vt52_cursor_left_moves_one_column() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[1;5H");
    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(cursor(&state), (4, 0));

    state.handle_incoming_data(b"\x1bD");

    assert_eq!(cursor(&state), (3, 0));
}

#[test]
fn vt52_cursor_left_stays_at_column_zero_by_default() {
    let mut state = make_state();
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;1H");
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(b"\x1bD");

    assert_eq!(cursor(&state), (0, 1));
}

#[test]
fn vt52_cursor_left_from_a_pending_wrap_moves_from_the_last_column() {
    let mut state = make_state();
    state.handle_incoming_data(b"abcdefghij");
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(b"\x1bD");

    assert_eq!(cursor(&state), (COLS - 2, 0));
}

/// `?45` set before VT52 entry does not apply inside VT52: xterm saves and
/// clears its mode flags (reverse wrap among them) when DECANM is reset, so
/// `ESC D` stops at column 0. Leaving VT52 brings the mode back.
#[test]
fn vt52_cursor_left_ignores_a_reverse_wrap_mode_set_before_entry() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?45h");
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;1H");
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(b"\x1bD");
    assert_eq!(cursor(&state), (0, 1));

    state.handle_incoming_data(b"\x1b<\x1b[D");
    assert_eq!(cursor(&state), (9, 0), "?45 applies again after ESC <");
}
