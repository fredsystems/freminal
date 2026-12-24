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
//! back. Of the flags, freminal saves and clears autowrap, reverse wrap
//! (`?45`), extended reverse wrap (`?1045`), left/right margin mode (`?69`),
//! origin mode (`?6`), insert mode (IRM), line feed mode (LNM) and the
//! current SGR rendition. Reverse video (DECSCNM) is left as it is: xterm
//! clears its bit on entry but does not redraw, so the screen stays
//! reversed. Neither the clear nor the
//! restore moves the cursor, and the stored left/right margin values survive
//! the round trip.

use crossbeam_channel::Receiver;
use freminal_common::buffer_states::{fonts::FontWeight, modes::decscnm::ScreenInversion};
use freminal_common::colors::TerminalColor;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 4;
/// A width wider than `COLS`, for resizes made while in VT52 mode.
const WIDER_COLS: usize = 12;
/// A width narrower than the margins used by the resize tests.
const NARROWER_COLS: usize = 6;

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

/// Send the DECRQM `request` and return the `Ps` of the reply, which starts
/// with `prefix`: 1 set, 2 reset.
// Test helper; not a #[test] fn, so clippy.toml's allow-*-in-tests does not cover it.
#[allow(clippy::expect_used)]
fn query_status(
    state: &mut TerminalState,
    rx: &Receiver<PtyWrite>,
    request: &str,
    prefix: &str,
) -> u8 {
    while rx.try_recv().is_ok() {}
    state.handle_incoming_data(request.as_bytes());
    let mut reply = Vec::new();
    while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
        reply.extend_from_slice(&bytes);
    }
    let reply = String::from_utf8(reply).expect("DECRPM replies are ASCII");
    let rest = reply
        .strip_prefix(prefix)
        .unwrap_or_else(|| panic!("unexpected reply {reply:?} to {request:?}"));
    rest.strip_suffix("$y")
        .and_then(|ps| ps.parse().ok())
        .unwrap_or_else(|| panic!("unexpected reply {reply:?} to {request:?}"))
}

/// Ask DECRQM about private mode `mode`.
fn mode_status(state: &mut TerminalState, rx: &Receiver<PtyWrite>, mode: u16) -> u8 {
    query_status(
        state,
        rx,
        &format!("\x1b[?{mode}$p"),
        &format!("\x1b[?{mode};"),
    )
}

/// Ask DECRQM about ANSI mode `mode`.
fn ansi_mode_status(state: &mut TerminalState, rx: &Receiver<PtyWrite>, mode: u16) -> u8 {
    query_status(
        state,
        rx,
        &format!("\x1b[{mode}$p"),
        &format!("\x1b[{mode};"),
    )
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

/// Enter VT52 mode, widen the terminal to `WIDER_COLS` while in it, and leave.
fn round_trip_through_vt52_with_a_resize(state: &mut TerminalState) {
    state.handle_incoming_data(ENTER_VT52);
    state.set_win_size(WIDER_COLS, ROWS, 8, 16);
    state.handle_incoming_data(LEAVE_VT52);
}

#[test]
fn full_width_margins_follow_a_resize_made_while_in_vt52() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h");
    assert_eq!(state.handler.buffer().left_right_margins(), (0, COLS - 1));

    round_trip_through_vt52_with_a_resize(&mut state);

    assert_eq!(mode_status(&mut state, &rx, 69), SET, "left/right margins");
    assert_eq!(
        state.handler.buffer().left_right_margins(),
        (0, WIDER_COLS - 1),
        "margins that spanned the screen at entry span the wider screen"
    );
}

#[test]
fn partial_margins_that_still_fit_survive_a_resize_made_while_in_vt52() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;7s");
    assert_eq!(state.handler.buffer().left_right_margins(), (2, 6));

    round_trip_through_vt52_with_a_resize(&mut state);

    assert_eq!(state.handler.buffer().left_right_margins(), (2, 6));
}

#[test]
fn margins_that_no_longer_fit_after_a_vt52_resize_fall_back_to_full_width() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;9s");
    assert_eq!(state.handler.buffer().left_right_margins(), (2, 8));
    state.handle_incoming_data(ENTER_VT52);
    state.set_win_size(NARROWER_COLS, ROWS, 8, 16);

    state.handle_incoming_data(LEAVE_VT52);

    assert_eq!(
        state.handler.buffer().left_right_margins(),
        (0, NARROWER_COLS - 1)
    );
}

#[test]
fn full_width_margins_after_a_vt52_resize_let_origin_mode_reach_the_new_columns() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[?69h\x1b[?6h");

    round_trip_through_vt52_with_a_resize(&mut state);

    state.handle_incoming_data(b"\x1b[1;12H");
    assert_eq!(cursor(&state), (WIDER_COLS - 1, 0));
}

#[test]
fn margin_mode_off_at_entry_stays_full_width_across_a_vt52_resize() {
    let (mut state, rx) = make_state();

    round_trip_through_vt52_with_a_resize(&mut state);

    assert_eq!(
        mode_status(&mut state, &rx, 69),
        RESET,
        "left/right margins"
    );
    assert_eq!(
        state.handler.buffer().left_right_margins(),
        (0, WIDER_COLS - 1)
    );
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

// ── Insert mode, line feed mode, reverse video, SGR rendition ────────────

/// ANSI mode 4: insert/replace mode (IRM).
const IRM: u16 = 4;
/// ANSI mode 20: line feed/new line mode (LNM).
const LNM: u16 = 20;
/// DEC private mode 5: reverse video (DECSCNM).
const DECSCNM: u16 = 5;

/// The format of the cell at screen column `col` of row 0.
// Test helper; not a #[test] fn, so clippy.toml's allow-*-in-tests does not cover it.
#[allow(clippy::expect_used)]
fn tag_at(
    state: &TerminalState,
    col: usize,
) -> freminal_common::buffer_states::format_tag::FormatTag {
    state
        .handler
        .buffer()
        .rows()
        .first()
        .and_then(|row| row.cells().get(col))
        .expect("the cell exists")
        .tag()
        .clone()
}

#[test]
fn text_in_vt52_overwrites_with_insert_mode_set_before_entry() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"abcdef\x1b[4h\x1b[1;3H");
    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(cursor(&state), (2, 0), "entering VT52 does not move");

    state.handle_incoming_data(b"XY");

    assert_eq!(row_text(&state, 0), "abXYef    ");
}

#[test]
fn insert_mode_is_back_after_leaving_vt52() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"abcdef\x1b[4h\x1b[1;3H");
    state.handle_incoming_data(ENTER_VT52);
    state.handle_incoming_data(LEAVE_VT52);
    assert_eq!(cursor(&state), (2, 0), "leaving VT52 does not move");
    assert_eq!(ansi_mode_status(&mut state, &rx, IRM), SET);

    state.handle_incoming_data(b"XY");

    assert_eq!(row_text(&state, 0), "abXYcdef  ");
}

#[test]
fn replace_mode_stays_replace_after_a_vt52_round_trip() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(ENTER_VT52);
    state.handle_incoming_data(LEAVE_VT52);

    assert_eq!(ansi_mode_status(&mut state, &rx, IRM), RESET);
    assert_eq!(ansi_mode_status(&mut state, &rx, LNM), RESET);
    assert_eq!(mode_status(&mut state, &rx, DECSCNM), RESET);
}

#[test]
fn line_feed_in_vt52_keeps_the_column_with_line_feed_mode_set_before_entry() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[20hab");
    assert_eq!(cursor(&state), (2, 0));
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(b"\n");

    assert_eq!(cursor(&state), (2, 1), "LF does not return to column 0");
}

#[test]
fn line_feed_mode_is_back_after_leaving_vt52() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[20hab");
    state.handle_incoming_data(ENTER_VT52);
    state.handle_incoming_data(LEAVE_VT52);
    assert_eq!(cursor(&state), (2, 0), "leaving VT52 does not move");
    assert_eq!(ansi_mode_status(&mut state, &rx, LNM), SET);

    state.handle_incoming_data(b"\n");

    assert_eq!(cursor(&state), (0, 1), "LF returns to column 0 again");
}

#[test]
fn input_encoding_sees_no_line_feed_mode_in_vt52_and_gets_it_back() {
    use freminal_common::buffer_states::modes::lnm::Lnm;
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[20h");
    assert_eq!(state.modes.line_feed_mode, Lnm::NewLine);

    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(state.modes.line_feed_mode, Lnm::LineFeed);

    state.handle_incoming_data(LEAVE_VT52);
    assert_eq!(state.modes.line_feed_mode, Lnm::NewLine);
}

#[test]
fn reverse_video_stays_on_in_vt52_and_after_leaving() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?5h");
    assert_eq!(
        state.modes.invert_screen.screen_inversion(),
        ScreenInversion::Reversed
    );

    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(
        state.modes.invert_screen.screen_inversion(),
        ScreenInversion::Reversed,
        "entering VT52 leaves reverse video as it is"
    );

    state.handle_incoming_data(LEAVE_VT52);
    assert_eq!(
        state.modes.invert_screen.screen_inversion(),
        ScreenInversion::Reversed,
        "leaving VT52 leaves reverse video as it is"
    );
    assert_eq!(mode_status(&mut state, &rx, DECSCNM), SET);
}

#[test]
fn normal_video_stays_normal_across_a_vt52_round_trip() {
    let (mut state, rx) = make_state();

    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(
        state.modes.invert_screen.screen_inversion(),
        ScreenInversion::Normal
    );
    state.handle_incoming_data(LEAVE_VT52);

    assert_eq!(mode_status(&mut state, &rx, DECSCNM), RESET);
}

#[test]
fn text_in_vt52_has_the_default_rendition_and_the_saved_one_returns_after() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[1;31m");
    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(cursor(&state), (0, 0), "entering VT52 does not move");

    state.handle_incoming_data(b"a");
    state.handle_incoming_data(LEAVE_VT52);
    assert_eq!(cursor(&state), (1, 0), "leaving VT52 does not move");
    state.handle_incoming_data(b"b");

    let in_vt52 = tag_at(&state, 0);
    assert_eq!(in_vt52.attributes.font_weight(), FontWeight::Normal);
    assert_eq!(in_vt52.colors.color, TerminalColor::Default);
    let after = tag_at(&state, 1);
    assert_eq!(after.attributes.font_weight(), FontWeight::Bold);
    assert_eq!(after.colors.color, TerminalColor::Red);
}

#[test]
fn the_rendition_saved_on_entering_vt52_comes_back_on_leaving_it() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[1;31m");
    state.handle_incoming_data(ENTER_VT52);

    state.handle_incoming_data(LEAVE_VT52);
    state.handle_incoming_data(b"a");

    let tag = tag_at(&state, 0);
    assert_eq!(
        tag.attributes.font_weight(),
        FontWeight::Bold,
        "the saved rendition"
    );
    assert_eq!(tag.colors.color, TerminalColor::Red);
}

#[test]
fn entering_and_leaving_vt52_with_every_extra_mode_set_does_not_move_the_cursor() {
    let (mut state, _rx) = make_state();
    state.handle_incoming_data(b"\x1b[4h\x1b[20h\x1b[?5h\x1b[1;32m\x1b[3;5H");
    assert_eq!(cursor(&state), (4, 2));

    state.handle_incoming_data(ENTER_VT52);
    assert_eq!(cursor(&state), (4, 2));

    state.handle_incoming_data(LEAVE_VT52);
    assert_eq!(cursor(&state), (4, 2));
}
