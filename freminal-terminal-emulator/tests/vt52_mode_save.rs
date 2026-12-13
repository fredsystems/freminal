// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Entering VT52 mode (`CSI ? 2 l`) saves and clears the modes VT52 has no
//! notion of, and leaving it (`ESC <`) restores them, driven end to end
//! through the escape-sequence parser.
//!
//! xterm does this in `srm_DECANM` (`charproc.c`): resetting DECANM from ANSI
//! mode copies `xw->flags` aside and clears it, and `CASE_VT52_FINISH` puts it
//! back. Of the flags, freminal models autowrap, reverse wrap (`?45`),
//! extended reverse wrap (`?1045`), left/right margin mode (`?69`) and origin
//! mode (`?6`). Neither the clear nor the restore moves the cursor, and the
//! stored left/right margin values survive the round trip.

use crossbeam_channel::Receiver;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 4;

/// Leave ANSI mode for VT52 (`CSI ? 2 l`).
const ENTER_VT52: &[u8] = b"\x1b[?2l";
/// Leave VT52 mode for ANSI (`ESC <`).
const LEAVE_VT52: &[u8] = b"\x1b<";
/// Fifteen letters: the first ten fill row 0 and autowrap continues the line
/// onto row 1, so row 1 is a soft-wrapped continuation of row 0.
const SOFT_WRAPPED: &[u8] = b"abcdefghijklmno";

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

fn row_text(state: &TerminalState, row: usize) -> String {
    let buffer = state.handler.buffer();
    // A row the buffer has not grown yet is blank.
    (0..COLS)
        .map(|col| {
            buffer
                .rows()
                .get(row)
                .and_then(|r| r.cells().get(col))
                .map_or_else(|| " ".to_string(), |cell| cell.into_utf8(buffer.clusters()))
        })
        .collect()
}

/// Ask DECRQM about private mode `mode` and return the `Ps` of the reply:
/// 1 set, 2 reset.
// Test helper; not a #[test] fn, so clippy.toml's allow-*-in-tests does not cover it.
#[allow(clippy::expect_used)]
fn mode_status(state: &mut TerminalState, rx: &Receiver<PtyWrite>, mode: u16) -> u8 {
    while rx.try_recv().is_ok() {}
    state.handle_incoming_data(format!("\x1b[?{mode}$p").as_bytes());
    let mut reply = Vec::new();
    while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
        reply.extend_from_slice(&bytes);
    }
    let reply = String::from_utf8(reply).expect("DECRPM replies are ASCII");
    let prefix = format!("\x1b[?{mode};");
    let rest = reply
        .strip_prefix(&prefix)
        .unwrap_or_else(|| panic!("unexpected reply {reply:?} for mode {mode}"));
    rest.strip_suffix("$y")
        .and_then(|ps| ps.parse().ok())
        .unwrap_or_else(|| panic!("unexpected reply {reply:?} for mode {mode}"))
}

const SET: u8 = 1;
const RESET: u8 = 2;

// ── Reverse wrap ─────────────────────────────────────────────────────────

#[test]
fn backspace_in_vt52_does_not_reverse_wrap_under_mode_45_set_before_entry() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?45h");
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;1H");
    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(cursor(&state), (0, 1), "entering VT52 does not move");

    state.handle_incoming_data(b"\x08");

    assert_eq!(cursor(&state), (0, 1));
}

#[test]
fn cursor_left_in_vt52_does_not_reverse_wrap_under_mode_45_set_before_entry() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?45h");
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;1H");
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(b"\x1bD");

    assert_eq!(cursor(&state), (0, 1));
}

#[test]
fn backspace_in_vt52_does_not_reverse_wrap_under_mode_1045_set_before_entry() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?1045h");
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;1H");
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(b"\x08");

    assert_eq!(cursor(&state), (0, 1));
}

#[test]
fn cursor_left_in_vt52_does_not_reverse_wrap_under_mode_1045_set_before_entry() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?1045h");
    state.handle_incoming_data(SOFT_WRAPPED);
    state.handle_incoming_data(b"\x1b[2;1H");
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(b"\x1bD");

    assert_eq!(cursor(&state), (0, 1));
}

// ── Autowrap ─────────────────────────────────────────────────────────────

#[test]
fn text_in_vt52_does_not_autowrap_with_autowrap_set_before_entry() {
    let (mut state, rx) = make_state();
    assert_eq!(mode_status(&mut state, &rx, 7), SET, "autowrap is on");
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(b"abcdefghijkl");

    assert_eq!(row_text(&state, 0), "abcdefghil", "last column overwritten");
    assert_eq!(row_text(&state, 1), "          ");
    assert_eq!(cursor(&state).1, 0);
}

// ── Left/right margins ───────────────────────────────────────────────────

/// DECLRMM on with margins at columns 3..6 (one-based), cursor on column 4.
const WITH_MARGINS: &[u8] = b"\x1b[?69h\x1b[3;6s\x1b[1;4H";

#[test]
fn vt52_cursor_motion_ignores_the_left_margin() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(WITH_MARGINS);
    assert_eq!(cursor(&state), (3, 0));
    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(cursor(&state), (3, 0), "entering VT52 does not move");

    state.handle_incoming_data(b"\x08\x08\x08\x08\x08");
    assert_eq!(cursor(&state), (0, 0), "BS passes the left margin");

    state.handle_incoming_data(b"\x1b[1;4H");
    state.handle_incoming_data(b"\x1bD\x1bD\x1bD\x1bD\x1bD");
    assert_eq!(cursor(&state), (0, 0), "ESC D passes the left margin");
}

#[test]
fn text_in_vt52_is_not_confined_to_the_margins() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(WITH_MARGINS);
    state.handle_incoming_data(ENTER_VT52);
    state.handle_incoming_data(b"\x1bH");

    state.handle_incoming_data(b"abcdefgh");

    assert_eq!(row_text(&state, 0), "abcdefgh  ");
}

#[test]
fn vt52_has_no_margins_of_its_own() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(WITH_MARGINS);
    state.handle_incoming_data(ENTER_VT52);

    assert_eq!(state.handler.buffer().left_right_margins(), (0, COLS - 1));
}

// ── Origin mode ──────────────────────────────────────────────────────────

#[test]
fn vt52_direct_cursor_address_ignores_origin_mode() {
    let (mut state, _rx) = make_state();
    // Region rows 2..3; DECOM homes the cursor to the region's top row.
    state.handle_incoming_data(b"\x1b[2;3r\x1b[?6h");
    assert_eq!(cursor(&state), (0, 1));
    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(cursor(&state), (0, 1), "entering VT52 does not home");

    // ESC Y row column, both biased by 0x20: the first and last rows.
    state.handle_incoming_data(b"\x1bY  ");
    assert_eq!(cursor(&state), (0, 0), "row 0 is outside the region");
    state.handle_incoming_data(b"\x1bY# ");
    assert_eq!(cursor(&state), (0, 3), "row 3 is outside the region");
}

// ── Leaving VT52 ─────────────────────────────────────────────────────────

/// Every saved mode set, the cursor somewhere that is not home.
fn state_with_every_mode_set() -> (TerminalState, Receiver<PtyWrite>) {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?45h\x1b[?1045h");
    state.handle_incoming_data(b"\x1b[2;3r\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[2;2H");
    (state, rx)
}

#[test]
fn leaving_vt52_restores_every_saved_mode() {
    let (mut state, rx) = state_with_every_mode_set();
    let before = cursor(&state);
    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(cursor(&state), before, "entering VT52 does not move");

    state.handle_incoming_data(LEAVE_VT52);

    assert_eq!(cursor(&state), before, "leaving VT52 does not move");
    assert_eq!(mode_status(&mut state, &rx, 7), SET, "autowrap");
    assert_eq!(mode_status(&mut state, &rx, 45), SET, "reverse wrap");
    assert_eq!(mode_status(&mut state, &rx, 1045), SET, "extended reverse");
    assert_eq!(mode_status(&mut state, &rx, 69), SET, "left/right margins");
    assert_eq!(mode_status(&mut state, &rx, 6), SET, "origin mode");
    assert_eq!(cursor(&state), before, "the queries do not move it either");
}

#[test]
fn leaving_vt52_restores_the_margin_values() {
    let (mut state, _rx) = state_with_every_mode_set();
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(LEAVE_VT52);

    assert_eq!(state.handler.buffer().left_right_margins(), (2, 5));
    assert_eq!(state.handler.buffer().scroll_region(), (1, 2));
}

#[test]
fn restored_margins_and_origin_mode_apply_again() {
    let (mut state, _rx) = state_with_every_mode_set();
    state.handle_incoming_data(ENTER_VT52);
    state.handle_incoming_data(LEAVE_VT52);

    // Origin mode: row 2 is relative to the region's top row (screen row 3)
    // and column 1 to the left margin (screen column 2).
    state.handle_incoming_data(b"\x1b[2;1H");
    assert_eq!(cursor(&state), (2, 2));

    // Margins: text starts at the left margin and wraps at the right margin
    // onto the left margin.
    state.handle_incoming_data(b"\x1b[1;1Habcdefgh");
    assert_eq!(row_text(&state, 1), "  abcd    ");
    assert_eq!(row_text(&state, 2), "  efgh    ");
}

#[test]
fn modes_set_off_before_entry_stay_off_after_leaving() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?7l");
    state.handle_incoming_data(ENTER_VT52);
    state.handle_incoming_data(LEAVE_VT52);

    assert_eq!(mode_status(&mut state, &rx, 7), RESET, "autowrap");
    assert_eq!(mode_status(&mut state, &rx, 45), RESET, "reverse wrap");
    assert_eq!(
        mode_status(&mut state, &rx, 1045),
        RESET,
        "extended reverse"
    );
    assert_eq!(
        mode_status(&mut state, &rx, 69),
        RESET,
        "left/right margins"
    );
    assert_eq!(mode_status(&mut state, &rx, 6), RESET, "origin mode");
}
