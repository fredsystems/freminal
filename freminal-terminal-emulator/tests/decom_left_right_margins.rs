// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Origin mode (DECOM) is relative to the left/right margins as well as the
//! top/bottom ones, driven end to end through the escape-sequence parser.
//!
//! xterm's `CursorSet` (`cursor.c`) adds the left margin to the column and
//! clamps it to the right margin when origin mode is on, and the cursor
//! position report subtracts the left margin again (`charproc.c`, the `6`
//! case of the DSR handling). DEC STD 070 defines origin mode against both
//! margins. With left/right margin mode (`?69`) off the margins are the full
//! width, so the column is absolute.

use crossbeam_channel::Receiver;
use freminal_buffer::buffer::WrapState;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 6;

/// Enable DECLRMM (`?69`), set DECSLRM columns 3..=6 (zero-based 2..=5),
/// then enable DECOM (`?6`).
const MARGINS_THEN_ORIGIN: &[u8] = b"\x1b[?69h\x1b[3;6s\x1b[?6h";

fn make_state() -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    (state, rx)
}

/// The cursor as `(screen column, screen row)`, both zero-based.
fn cursor(state: &TerminalState) -> (usize, usize) {
    let pos = state.handler.buffer().cursor_screen_pos();
    (pos.x, pos.y)
}

/// Send `CSI 6 n` or `CSI ? 6 n` and return the `(row, column)` of the reply.
///
/// The private form is answered as DECXCPR, `CSI ? row ; col ; 1 R`, so the
/// introducer and page are checked and stripped before the position is read.
// Test helper; not a #[test] fn, so clippy.toml's allow-*-in-tests does not cover it.
#[allow(clippy::expect_used)]
fn report(state: &mut TerminalState, rx: &Receiver<PtyWrite>, request: &[u8]) -> (usize, usize) {
    while rx.try_recv().is_ok() {}
    state.handle_incoming_data(request);
    let mut reply = Vec::new();
    while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
        reply.extend_from_slice(&bytes);
    }
    let reply = String::from_utf8(reply).expect("cursor position replies are ASCII");
    let private = request.contains(&b'?');
    let body = reply
        .strip_prefix("\x1b[")
        .and_then(|rest| rest.strip_suffix('R'))
        .unwrap_or_else(|| panic!("unexpected reply {reply:?}"));
    let body = if private {
        body.strip_prefix('?')
            .and_then(|rest| rest.strip_suffix(";1"))
            .unwrap_or_else(|| panic!("unexpected DECXCPR reply {reply:?}"))
    } else {
        body
    };
    let (row, col) = body
        .split_once(';')
        .unwrap_or_else(|| panic!("unexpected reply {reply:?}"));
    (
        row.parse().expect("row is a number"),
        col.parse().expect("column is a number"),
    )
}

#[test]
fn decom_home_lands_on_the_left_margin() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[5;5H");
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn cup_home_under_decom_lands_on_the_left_margin() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[3;5H");
    state.handle_incoming_data(b"\x1b[1;1H");
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn cup_column_past_the_right_margin_clamps_to_it() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[1;9H");
    assert_eq!(cursor(&state), (5, 0));
}

#[test]
fn cup_column_inside_the_margins_is_margin_relative() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[2;3H");
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn hvp_under_decom_is_margin_relative() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[2;2f");
    assert_eq!(cursor(&state), (3, 1));
}

#[test]
fn cha_under_decom_is_margin_relative_and_keeps_the_row() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[3;1H");
    state.handle_incoming_data(b"\x1b[2G");
    assert_eq!(cursor(&state), (3, 2));
}

#[test]
fn hpa_under_decom_is_margin_relative_and_keeps_the_row() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[3;1H");
    state.handle_incoming_data(b"\x1b[2`");
    assert_eq!(cursor(&state), (3, 2));
}

#[test]
fn vpa_under_decom_keeps_the_column() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[1;3H");
    state.handle_incoming_data(b"\x1b[3d");
    assert_eq!(cursor(&state), (4, 2));
}

#[test]
fn cha_past_the_right_margin_clamps_to_it() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[9G");
    assert_eq!(cursor(&state).0, 5);
}

#[test]
fn decslrm_under_decom_homes_to_the_new_left_margin() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[?6h");
    state.handle_incoming_data(b"\x1b[2;2H");
    state.handle_incoming_data(b"\x1b[4;8s");
    assert_eq!(cursor(&state), (3, 0));
}

#[test]
fn cursor_report_at_the_left_margin_is_column_one() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[1;1H");
    assert_eq!(report(&mut state, &rx, b"\x1b[6n"), (1, 1));
}

#[test]
fn cursor_report_is_margin_relative_in_both_axes() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;6s\x1b[2;5r\x1b[?6h");
    state.handle_incoming_data(b"\x1b[2;3H");
    assert_eq!(cursor(&state), (4, 2));
    assert_eq!(report(&mut state, &rx, b"\x1b[6n"), (2, 3));
    assert_eq!(report(&mut state, &rx, b"\x1b[?6n"), (2, 3));
}

#[test]
fn decom_off_addresses_absolute_columns_again() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(MARGINS_THEN_ORIGIN);
    state.handle_incoming_data(b"\x1b[?6l");
    assert_eq!(
        cursor(&state),
        (0, 0),
        "DECOM off homes to the screen origin"
    );
    state.handle_incoming_data(b"\x1b[1;1H");
    assert_eq!(cursor(&state), (0, 0));
    state.handle_incoming_data(b"\x1b[1;9H");
    assert_eq!(cursor(&state), (8, 0));
    state.handle_incoming_data(b"\x1b[2G");
    assert_eq!(cursor(&state), (1, 0));
    assert_eq!(report(&mut state, &rx, b"\x1b[6n"), (1, 2));
}

#[test]
fn declrmm_off_with_decom_on_addresses_absolute_columns() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;6s\x1b[?69l\x1b[?6h");
    assert_eq!(cursor(&state), (0, 0));
    state.handle_incoming_data(b"\x1b[1;9H");
    assert_eq!(cursor(&state), (8, 0));
    state.handle_incoming_data(b"\x1b[2G");
    assert_eq!(cursor(&state), (1, 0));
    assert_eq!(report(&mut state, &rx, b"\x1b[6n"), (1, 2));
}

// ── DECRC under origin mode ──────────────────────────────────────────────
//
// DECSC saves the origin-mode flag with the position, and DECRC restores both
// through `CursorSet` (`CursorRestoreFlags` in xterm's `cursor.c`): with origin
// mode restored, the row is clamped to the bottom margin and, with DECLRMM
// on, the column to the right margin. Neither is raised to the top or left
// margin, because xterm adds the margin back before it floors at zero.

const DECSC: &[u8] = b"\x1b7";
const DECRC: &[u8] = b"\x1b8";

#[test]
fn decrc_under_decom_clamps_a_row_below_the_shrunken_region() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[2;5r\x1b[?6h\x1b[4;1H");
    assert_eq!(cursor(&state), (0, 4));
    state.handle_incoming_data(DECSC);

    state.handle_incoming_data(b"\x1b[2;3r");
    state.handle_incoming_data(DECRC);

    assert_eq!(cursor(&state), (0, 2));
}

#[test]
fn decrc_without_decom_keeps_a_row_below_the_region() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[5;1H");
    state.handle_incoming_data(DECSC);

    state.handle_incoming_data(b"\x1b[2;3r");
    state.handle_incoming_data(DECRC);

    assert_eq!(cursor(&state), (0, 4));
}

#[test]
fn decrc_under_decom_clamps_a_column_right_of_the_shrunken_margin() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;8s\x1b[?6h\x1b[1;6H");
    assert_eq!(cursor(&state), (7, 0));
    state.handle_incoming_data(DECSC);

    state.handle_incoming_data(b"\x1b[3;6s");
    state.handle_incoming_data(DECRC);

    assert_eq!(cursor(&state), (5, 0));
}

#[test]
fn decrc_under_decom_keeps_a_column_left_of_the_margin() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;8s\x1b[?6h\x1b[1;1H");
    assert_eq!(cursor(&state), (2, 0));
    state.handle_incoming_data(DECSC);

    state.handle_incoming_data(b"\x1b[5;8s");
    state.handle_incoming_data(DECRC);

    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn decrc_under_decom_inside_the_margins_restores_exactly() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[2;5r\x1b[?69h\x1b[3;8s\x1b[?6h\x1b[2;3H");
    assert_eq!(cursor(&state), (4, 2));
    state.handle_incoming_data(DECSC);

    state.handle_incoming_data(b"\x1b[1;1H");
    state.handle_incoming_data(DECRC);

    assert_eq!(cursor(&state), (4, 2));
}

#[test]
fn decrc_restores_a_pending_wrap_saved_right_of_the_margins_after_a_vt52_round_trip() {
    let (mut state, _rx) = make_state();
    // Margins on columns 3..6, then VT52 mode, which has no margins: write to
    // the last column, and come back with the margins restored.
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;6s");
    state.handle_incoming_data(b"\x1b[?2l\x1bHabcdefghij\x1b<");
    assert_eq!(state.handler.buffer().left_right_margins(), (2, 5));
    state.handle_incoming_data(DECSC);

    state.handle_incoming_data(b"\x1b[1;1H");
    state.handle_incoming_data(DECRC);
    assert_eq!(
        (
            state.handler.buffer().cursor().pos.x,
            state.handler.buffer().wrap_state()
        ),
        (COLS - 1, WrapState::Pending),
        "the wrap is still pending"
    );

    // With a reverse-wrap mode a backspace from a pending wrap only clears it;
    // from a settled last column it would move to column 8.
    state.handle_incoming_data(b"\x1b[?45h\x08");
    assert_eq!(cursor(&state), (9, 0));
}
