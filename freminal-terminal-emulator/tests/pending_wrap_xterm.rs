// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A pending wrap against xterm's behaviour, end to end through the parser:
//! which operations clear it, and where text lands when a cursor holds one.
//!
//! xterm's `dotext` (`charproc.c`) writes at the cursor's column unless the
//! wrap flag is set and autowrap is on, drops text when the line has no room
//! left of the cursor, and clears the flag in `ClearScreen`. `CursorForward`
//! and `CarriageReturn` (`cursor.c`) follow the margins.

use freminal_buffer::buffer::WrapState;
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

/// The text of screen row `row`, one character per column, blank where empty.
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

/// The cursor as `(column, row, wrap state)` on the screen.
fn cursor(state: &TerminalState) -> (usize, usize, WrapState) {
    let pos = state.handler.buffer().cursor_screen_pos();
    (pos.x, pos.y, state.handler.buffer().wrap_state())
}

fn run(stream: &[u8]) -> TerminalState {
    let mut state = make_state();
    state.handle_incoming_data(stream);
    state
}

// ── alternate-screen switches ────────────────────────────────────────────

#[test]
fn entering_the_alternate_screen_with_1049_clears_a_pending_wrap() {
    let state = run(b"abcdefghij\x1b[?1049hX");
    assert_eq!(row_text(&state, 0), "         X");
    assert_eq!(row_text(&state, 1), "          ");
    assert_eq!(cursor(&state), (9, 0, WrapState::Pending));
}

#[test]
fn leaving_the_alternate_screen_with_1047_clears_a_pending_wrap() {
    let state = run(b"\x1b[?1047habcdefghij\x1b[?1047lX");
    assert_eq!(row_text(&state, 0), "         X");
    assert_eq!(row_text(&state, 1), "          ");
}

#[test]
fn the_switches_that_do_not_clear_the_screen_keep_a_pending_wrap() {
    // `?47` and `?1047` on entry change screens without `ClearScreen`.
    let enter_47 = run(b"abcdefghij\x1b[?47hX");
    assert_eq!(row_text(&enter_47, 1), "X         ");
    let enter_1047 = run(b"abcdefghij\x1b[?1047hX");
    assert_eq!(row_text(&enter_1047, 1), "X         ");
    // `?47l` on exit does not clear either.
    let leave_47 = run(b"\x1b[?47habcdefghij\x1b[?47lX");
    assert_eq!(row_text(&leave_47, 1), "X         ");
}

#[test]
fn the_save_of_1049_keeps_the_pending_wrap_for_the_restore() {
    // `?1049h` saves before it clears, so `?1049l` brings the wrap back.
    let state = run(b"abcdefghij\x1b[?1049h\x1b[?1049lX");
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(row_text(&state, 1), "X         ");
}

// ── DECAWM off ───────────────────────────────────────────────────────────

#[test]
fn with_autowrap_off_a_pending_wrap_on_an_inner_column_writes_at_the_cursor() {
    // The fill leaves the cursor pending on column 9; a back tab moves it to
    // the stop at column 8 and keeps the wrap.
    let mut state = run(b"\x1b[?7labcdefghij\x1b[Z");
    assert_eq!(cursor(&state), (8, 0, WrapState::Pending));
    state.handle_incoming_data(b"Z");
    assert_eq!(row_text(&state, 0), "abcdefghZj");
    assert_eq!(cursor(&state), (9, 0, WrapState::Settled));
}

#[test]
fn with_autowrap_off_a_restored_inner_pending_wrap_writes_at_the_cursor() {
    // The margins are gone by the time the save is restored, so the wrap sits
    // on column 5, an inner column.
    let state = run(b"\x1b[?69h\x1b[3;6s\x1b[1;3Habcd\x1b7\x1b[?69l\x1b[?7l\x1b8Z");
    assert_eq!(row_text(&state, 0), "  abcZ    ");
    assert_eq!(cursor(&state), (6, 0, WrapState::Settled));
}

#[test]
fn with_autowrap_off_an_inner_pending_wrap_places_a_block_at_the_cursor() {
    let state = run(b"\x1b[?7labcdefghij\x1b[Z\x1b]66;w=1;Z\x07");
    assert_eq!(row_text(&state, 0), "abcdefghZj");
    assert_eq!(cursor(&state), (9, 0, WrapState::Settled));
}

// ── a settled cursor past the end of a halved line ───────────────────────

#[test]
fn a_settled_cursor_past_the_end_of_a_double_width_line_drops_the_text() {
    // CUP does not halve the column, so the cursor is on column 7 of a line
    // that ends at column 4: no room, and a settled cursor does not wrap.
    let state = run(b"\x1b#6\x1b[1;8Hxy");
    assert_eq!(row_text(&state, 0).trim(), "");
    assert_eq!(row_text(&state, 1).trim(), "");
    assert_eq!(cursor(&state), (7, 0, WrapState::Settled));
}

#[test]
fn a_settled_cursor_past_the_end_of_a_double_width_line_drops_a_block() {
    let state = run(b"\x1b#6\x1b[1;8H\x1b]66;w=1;x\x07");
    assert_eq!(row_text(&state, 0).trim(), "");
    assert_eq!(row_text(&state, 1).trim(), "");
    assert_eq!(cursor(&state), (7, 0, WrapState::Settled));
}

#[test]
fn text_right_of_the_margins_on_a_double_width_line_keeps_running_to_the_edge() {
    // The line was already right of the (halved) right margin: the case the
    // drop above must not change.
    // Under the margin mode `ESC # 6` is ignored, so the line is made double
    // on the alternate screen first and reached through `?47` once the mode is
    // set.
    let state = run(b"\x1b[?47h\x1b#6\x1b[?47l\x1b[?69h\x1b[6;8s\x1b[?47h\x1b[1;10Hab");
    assert_eq!(row_text(&state, 0).trim(), "");
    assert_eq!(row_text(&state, 1).trim(), "");
    assert_eq!(cursor(&state), (9, 0, WrapState::Settled));
}

/// A pending wrap on column 9, saved, then the row made double width, then
/// restored: the cursor is on column 9 of a line that now ends at column 4.
/// Restoring is how the cursor gets there without `DECDWL` moving it.
fn pending_wrap_past_a_halved_line_end(autowrap: &str) -> Vec<u8> {
    format!("\x1b[?{autowrap}abcdefghij\x1b7\x1b#6\x1b8").into_bytes()
}

#[test]
fn a_pending_wrap_with_autowrap_off_on_a_double_width_line_drops_the_text() {
    // Nothing wraps with autowrap off and there is no room: the write is
    // dropped and the flag is cleared (xterm `dotext`: `width_available < 0`).
    let mut stream = pending_wrap_past_a_halved_line_end("7l");
    stream.push(b'Z');
    let state = run(&stream);
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(cursor(&state), (9, 0, WrapState::Settled));
}

#[test]
fn a_pending_wrap_with_autowrap_off_on_a_double_width_line_drops_a_block() {
    let mut stream = pending_wrap_past_a_halved_line_end("7l");
    stream.extend_from_slice(b"\x1b]66;w=1;Z\x07");
    let state = run(&stream);
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(cursor(&state), (9, 0, WrapState::Settled));
}

#[test]
fn a_pending_wrap_with_autowrap_on_on_a_double_width_line_still_wraps() {
    // xterm `WrapLine`: the pending wrap is taken first and `Z` lands at the
    // start of the next row.
    let mut stream = pending_wrap_past_a_halved_line_end("7h");
    stream.push(b'Z');
    let state = run(&stream);
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(row_text(&state, 1).trim(), "Z");
    assert_eq!(cursor(&state), (1, 1, WrapState::Settled));
}

#[test]
fn a_pending_wrap_with_autowrap_off_on_the_last_normal_column_overwrites_it() {
    let state = run(b"\x1b[?7labcdefghijZ");
    assert_eq!(row_text(&state, 0), "abcdefghiZ");
    assert_eq!(cursor(&state), (9, 0, WrapState::Pending));
}

// ── making a line double width or double height ──────────────────────────

#[test]
fn a_double_width_line_moves_a_settled_cursor_past_the_half_back_onto_it() {
    let state = run(b"\x1b[1;9H\x1b#6Z");
    // Column 5 is half the width: one past the halved last column, where
    // a settled write has no room.
    assert_eq!(row_text(&state, 0).trim(), "");
    assert_eq!(cursor(&state), (5, 0, WrapState::Settled));
}

#[test]
fn a_double_width_line_keeps_a_pending_wrap_at_the_moved_column() {
    let mut state = run(b"abcdefghij\x1b#6");
    assert_eq!(cursor(&state), (5, 0, WrapState::Pending));
    state.handle_incoming_data(b"Z");
    assert_eq!(row_text(&state, 1).trim(), "Z");
    assert_eq!(cursor(&state), (1, 1, WrapState::Settled));
}

#[test]
fn both_double_height_halves_move_the_cursor_too() {
    for escape in [&b"\x1b#3"[..], b"\x1b#4"] {
        let mut stream = b"\x1b[1;9H".to_vec();
        stream.extend_from_slice(escape);
        let state = run(&stream);
        assert_eq!(cursor(&state), (5, 0, WrapState::Settled), "{escape:?}");
    }
}

#[test]
fn a_cursor_at_or_left_of_the_half_does_not_move() {
    let state = run(b"\x1b[1;5H\x1b#6");
    assert_eq!(cursor(&state), (4, 0, WrapState::Settled));
    let state = run(b"\x1b[1;6H\x1b#6");
    assert_eq!(cursor(&state), (5, 0, WrapState::Settled));
}

#[test]
fn repeating_the_size_does_not_move_the_cursor_again() {
    let state = run(b"\x1b#6\x1b[1;9H\x1b#6");
    assert_eq!(cursor(&state), (8, 0, WrapState::Settled));
}

#[test]
fn a_single_width_line_does_not_move_the_cursor() {
    let state = run(b"\x1b#6\x1b[1;9H\x1b#5");
    assert_eq!(cursor(&state), (8, 0, WrapState::Settled));
}

#[test]
fn with_margins_a_double_width_line_does_not_move_the_cursor() {
    // xterm ignores the control altogether with left and right margins set,
    // as freminal does: the line stays single width and the cursor stays.
    let state = run(b"\x1b[?69h\x1b[1;9H\x1b#6");
    assert_eq!(cursor(&state), (8, 0, WrapState::Settled));
    assert_eq!(
        state.handler.buffer().rows()[0].line_width,
        freminal_buffer::row::LineWidth::Normal
    );
}

#[test]
fn on_an_odd_width_the_cursor_lands_on_the_halved_last_column() {
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(11, ROWS, 8, 16);
    state.handle_incoming_data(b"\x1b[1;10H\x1b#6");
    assert_eq!(cursor(&state), (5, 0, WrapState::Settled));
}

// ── CUF ──────────────────────────────────────────────────────────────────

#[test]
fn cursor_forward_stops_at_the_halved_end_of_a_double_width_line() {
    let state = run(b"\x1b#6\x1b[20CX");
    assert_eq!(row_text(&state, 0), "    X     ");
    assert_eq!(cursor(&state), (4, 0, WrapState::Pending));
}

#[test]
fn cursor_forward_within_the_halved_end_of_a_double_width_line_is_not_clamped() {
    let state = run(b"\x1b#6\x1b[3CX");
    assert_eq!(row_text(&state, 0), "   X      ");
    assert_eq!(cursor(&state), (4, 0, WrapState::Settled));

    let state = run(b"\x1b#6\x1b[4CX");
    assert_eq!(row_text(&state, 0), "    X     ");
    assert_eq!(cursor(&state), (4, 0, WrapState::Pending));
}

#[test]
fn cursor_forward_from_past_the_halved_end_of_a_double_width_line_moves_back_to_it() {
    // CUP does not halve, so the cursor can sit past the halved line end;
    // xterm's `CursorForward` clamps the target to `LineMaxCol`, which is
    // left of it.
    let state = run(b"\x1b#6\x1b[1;8H\x1b[CX");
    assert_eq!(row_text(&state, 0), "    X     ");
    assert_eq!(cursor(&state), (4, 0, WrapState::Pending));
}

#[test]
fn cursor_forward_on_a_single_width_line_runs_to_the_last_column() {
    let state = run(b"\x1b[1;8H\x1b[20CX");
    assert_eq!(row_text(&state, 0), "         X");
    assert_eq!(cursor(&state), (9, 0, WrapState::Pending));
}

#[test]
fn cursor_forward_from_left_of_the_margins_stops_at_the_right_margin() {
    let state = run(b"\x1b[?69h\x1b[3;6s\x1b[1;1H\x1b[20CX");
    assert_eq!(row_text(&state, 0), "     X    ");
    assert_eq!(cursor(&state), (5, 0, WrapState::Pending));
}

#[test]
fn cursor_forward_from_right_of_the_margins_runs_to_the_screen_edge() {
    let state = run(b"\x1b[?69h\x1b[3;6s\x1b[1;8H\x1b[20CX");
    assert_eq!(row_text(&state, 0), "         X");
    assert_eq!(cursor(&state), (9, 0, WrapState::Pending));
}

// ── CR ───────────────────────────────────────────────────────────────────

#[test]
fn carriage_return_in_origin_mode_goes_to_the_left_margin() {
    let state = run(b"\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[1;1Habcd\rX");
    assert_eq!(row_text(&state, 0), "  Xbcd    ");
    assert_eq!(cursor(&state), (3, 0, WrapState::Settled));
}

#[test]
fn carriage_return_without_origin_mode_goes_to_column_zero() {
    let state = run(b"\x1b[?69h\x1b[3;6s\x1b[1;3Habcd\rX");
    assert_eq!(row_text(&state, 0), "X abcd    ");
}

#[test]
fn next_line_in_origin_mode_goes_to_the_left_margin() {
    let state = run(b"\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[1;1Hab\x1bEX");
    assert_eq!(row_text(&state, 1), "  X       ");
}

#[test]
fn a_line_feed_in_new_line_mode_goes_to_the_left_margin_in_origin_mode() {
    let state = run(b"\x1b[20h\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[1;1Hab\nX");
    assert_eq!(row_text(&state, 1), "  X       ");
}

// ── a resize on the alternate screen ─────────────────────────────────────

#[test]
fn a_resize_settles_a_pending_wrap_on_the_alternate_screen_after_the_last_cell() {
    let mut state = run(b"\x1b[?1049habcdefghij");
    assert_eq!(cursor(&state), (9, 0, WrapState::Pending));
    state.set_win_size(15, ROWS, 8, 16);
    state.handle_incoming_data(b"Z");
    assert_eq!(row_text(&state, 0), "abcdefghijZ    ");
    assert_eq!(cursor(&state), (11, 0, WrapState::Settled));
}
