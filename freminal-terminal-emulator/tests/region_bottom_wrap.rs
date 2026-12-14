// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Reverse-wraparound (`?45`) walks back into a line that autowrap continued
//! at the bottom of a scroll region, driven end to end through the parser.
//!
//! xterm's `WrapLine` flags the line it leaves as wrapped before the index
//! scrolls the region, and a whole-line scroll moves the flag with the line.
//! A scroll confined to DECSLRM columns moves cells instead, so freminal
//! leaves that case a new logical line. See
//! `freminal-buffer/src/buffer/region_wrap_join_tests.rs` for the buffer-level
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

/// Region rows 2..4 (one-based) with `?45` set, and fifteen letters written
/// from the left margin of the region's bottom row: ten fill it, the
/// eleventh autowraps and scrolls the region, and five continue on the new
/// bottom row.
fn wrapped_at_region_bottom() -> TerminalState {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?45h\x1b[2;4r\x1b[4;1H");
    state.handle_incoming_data(b"abcdefghijklmno");
    state
}

#[test]
fn backspace_reverse_wraps_into_the_row_a_region_bottom_wrap_continued() {
    let mut state = wrapped_at_region_bottom();
    state.handle_incoming_data(b"\x1b[4;1H");
    assert_eq!(cursor(&state), (0, 3));

    state.handle_incoming_data(b"\x08");

    assert_eq!(cursor(&state), (9, 2));
}

#[test]
fn backspace_reverse_wraps_into_the_continued_row_on_the_alternate_screen() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?1049h\x1b[?45h\x1b[2;4r\x1b[4;1H");
    state.handle_incoming_data(b"abcdefghijklmno");
    state.handle_incoming_data(b"\x1b[4;1H");

    state.handle_incoming_data(b"\x08");

    assert_eq!(cursor(&state), (9, 2));
}

#[test]
fn backspace_does_not_reverse_wrap_after_a_line_feed_at_the_region_bottom() {
    let mut state = make_state();
    state.handle_incoming_data(b"\x1b[?45h\x1b[2;4r\x1b[4;1H");
    state.handle_incoming_data(b"abcdefghij\r\nk");
    state.handle_incoming_data(b"\x1b[4;1H");

    state.handle_incoming_data(b"\x08");

    assert_eq!(cursor(&state), (0, 3), "a line feed is a new logical line");
}

#[test]
fn backspace_does_not_reverse_wrap_after_a_decslrm_confined_region_wrap() {
    let mut state = make_state();
    // DECLRMM with columns 3..8, then the region; each homes the cursor.
    state.handle_incoming_data(b"\x1b[?45h\x1b[?69h\x1b[3;8s\x1b[2;4r\x1b[4;3H");
    state.handle_incoming_data(b"abcdefghijkl");
    state.handle_incoming_data(b"\x1b[4;3H");
    assert_eq!(cursor(&state), (2, 3));

    state.handle_incoming_data(b"\x08");

    assert_eq!(
        cursor(&state),
        (2, 3),
        "a column-confined scroll leaves the row a new logical line"
    );
}
