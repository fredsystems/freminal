// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The line-size controls (`ESC # 3`, `4`, `5`, `6`) and left/right margin mode
//! (DECLRMM, `?69`), end to end through the parser.
//!
//! The VT510 DECLRMM page: setting the mode makes every line attribute in page
//! memory single width, single height, and the terminal then ignores the
//! controls that change a line to double width or double height. xterm's
//! `repaint_line` (`doublechr.c`) ignores all four controls under the mode, and
//! `xterm_ResetDouble` walks the current screen only. A double line is still
//! reachable under the mode through the parked screen (`?47`), which the reset
//! does not touch.

use freminal_buffer::buffer::WrapState;
use freminal_buffer::row::LineWidth;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 4;

fn run(stream: &[u8]) -> TerminalState {
    // The receiver is dropped: nothing in these streams needs a reply.
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    state.handle_incoming_data(stream);
    state
}

/// The line size of screen row `row`.
fn size(state: &TerminalState, row: usize) -> LineWidth {
    let buffer = state.handler.buffer();
    let start = buffer.rows().len().saturating_sub(buffer.terminal_height());
    buffer
        .rows()
        .get(start + row)
        .map_or(LineWidth::Normal, |r| r.line_width)
}

/// The text of screen row `row`.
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

/// A stream that leaves screen row 0 of the alternate screen double width and
/// DECLRMM set, with the alternate screen current: the only way to a double
/// line under the mode.
const DOUBLE_ROW_PARKED_UNDER_DECLRMM: &[u8] = b"\x1b[?47h\x1b#6\x1b[?47l\x1b[?69h\x1b[?47h";

// ── the controls under DECLRMM ───────────────────────────────────────────

#[test]
fn double_width_under_declrmm_leaves_a_single_line_single() {
    let state = run(b"\x1b[?69h\x1b#6");
    assert_eq!(size(&state, 0), LineWidth::Normal);
}

#[test]
fn double_height_top_under_declrmm_leaves_a_single_line_single() {
    let state = run(b"\x1b[?69h\x1b#3");
    assert_eq!(size(&state, 0), LineWidth::Normal);
}

#[test]
fn double_height_bottom_under_declrmm_leaves_a_single_line_single() {
    let state = run(b"\x1b[?69h\x1b#4");
    assert_eq!(size(&state, 0), LineWidth::Normal);
}

#[test]
fn single_width_under_declrmm_leaves_a_double_line_double() {
    // The line is double on the alternate screen, which the mode's reset does
    // not reach; first check it really is double there.
    let mut state = run(DOUBLE_ROW_PARKED_UNDER_DECLRMM);
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
    state.handle_incoming_data(b"\x1b#5");
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
}

#[test]
fn the_controls_under_declrmm_do_not_move_the_cursor() {
    for escape in [&b"\x1b#3"[..], b"\x1b#4", b"\x1b#6"] {
        let mut stream = b"\x1b[?69h\x1b[1;9H".to_vec();
        stream.extend_from_slice(escape);
        let state = run(&stream);
        assert_eq!(cursor(&state), (8, 0, WrapState::Settled), "{escape:?}");
    }
}

#[test]
fn the_controls_work_again_once_declrmm_is_reset() {
    let state = run(b"\x1b[?69h\x1b[?69l\x1b#6");
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
}

#[test]
fn without_declrmm_the_controls_behave_as_before() {
    let state = run(b"\x1b#6\r\n\x1b#3\r\n\x1b#4\r\n\x1b#6\x1b#5");
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
    assert_eq!(size(&state, 1), LineWidth::DoubleHeightTop);
    assert_eq!(size(&state, 2), LineWidth::DoubleHeightBottom);
    assert_eq!(size(&state, 3), LineWidth::Normal);
}

// ── setting DECLRMM ──────────────────────────────────────────────────────

#[test]
fn setting_declrmm_makes_every_screen_row_single_including_the_bottom() {
    let state = run(b"\x1b#6\r\n\x1b#3\r\n\x1b#4\r\n\x1b#6\x1b[?69h");
    for row in 0..ROWS {
        assert_eq!(size(&state, row), LineWidth::Normal, "row {row}");
    }
}

#[test]
fn setting_declrmm_leaves_the_cursor_and_a_pending_wrap_alone() {
    let mut state = run(b"\x1b#6\r\n\x1b#3\r\n\x1b#4\r\n\x1b#6abcde");
    assert_eq!(cursor(&state), (4, 3, WrapState::Pending));
    state.handle_incoming_data(b"\x1b[?69h");
    assert_eq!(size(&state, 3), LineWidth::Normal);
    assert_eq!(cursor(&state), (4, 3, WrapState::Pending));
}

#[test]
fn setting_declrmm_leaves_a_scrollback_row_double() {
    let state = run(b"\x1b#6\r\n\r\n\r\n\r\n\r\n\r\n\x1b[?69h");
    let buffer = state.handler.buffer();
    assert!(buffer.rows().len() > ROWS, "the first row is in scrollback");
    assert_eq!(buffer.rows()[0].line_width, LineWidth::DoubleWidth);
}

#[test]
fn setting_declrmm_leaves_a_parked_screen_row_double() {
    let state = run(DOUBLE_ROW_PARKED_UNDER_DECLRMM);
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
}

#[test]
fn setting_declrmm_again_resets_again() {
    let mut state = run(DOUBLE_ROW_PARKED_UNDER_DECLRMM);
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
    state.handle_incoming_data(b"\x1b[?69h");
    assert_eq!(size(&state, 0), LineWidth::Normal);
}

#[test]
fn restoring_declrmm_set_resets() {
    let mut state = run(b"\x1b[?69h\x1b[?69s\x1b[?69l\x1b#6");
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
    state.handle_incoming_data(b"\x1b[?69r");
    assert_eq!(size(&state, 0), LineWidth::Normal);
}

#[test]
fn resetting_declrmm_changes_no_row() {
    let mut state = run(DOUBLE_ROW_PARKED_UNDER_DECLRMM);
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
    state.handle_incoming_data(b"\x1b[?69l");
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
}

#[test]
fn setting_declrmm_on_the_alternate_screen_leaves_the_primary_row_double() {
    // Double on the primary screen, then DECLRMM set while the alternate screen
    // is current: the primary row is the parked one and stays double.
    let state = run(b"\x1b#6\x1b[?47h\x1b[?69h\x1b[?47l");
    assert_eq!(size(&state, 0), LineWidth::DoubleWidth);
}

#[test]
fn a_pending_wrap_on_a_double_row_survives_setting_declrmm_and_wraps_to_the_next_row() {
    let state = run(b"\x1b#6abcde\x1b[?69hZ");
    assert_eq!(row_text(&state, 0).trim_end(), "abcde");
    assert_eq!(row_text(&state, 1).trim_end(), "Z");
    let pos = state.handler.buffer().cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (1, 1));
}
