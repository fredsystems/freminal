// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! DECRSPS (`DCS Ps $ t D...D ST`) end to end: restoring a cursor information
//! report (`Ps` 1) and a tab stop report (`Ps` 2), the inverse of the reports
//! DECRQPSR asks for.
//!
//! The field readers and the stop-at-the-first-invalid-field rule follow
//! xterm's `restore_DECCIR` and `restore_DECTABSR` (DEC STD 070 §5.13.2). A
//! restore is never answered, so every test also checks that nothing was
//! written back.

use crossbeam_channel::{Receiver, unbounded};
use freminal_common::{
    buffer_states::fonts::{BlinkState, Concealment, FontDecorations, UnderlineStyle},
    pty_write::PtyWrite,
};
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 8;
const DEFAULT_FIELDS: &str = "1;1;1;@;@;@;0;2;@;BBBB";

fn make_state(cols: usize) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(cols, ROWS, 8, 16);
    (state, rx)
}

fn drain(rx: &Receiver<PtyWrite>) -> Vec<u8> {
    let mut reply = Vec::new();
    while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
        reply.extend_from_slice(&bytes);
    }
    reply
}

/// Feed `input` and return what was written back.
fn reply_to(state: &mut TerminalState, rx: &Receiver<PtyWrite>, input: &[u8]) -> Vec<u8> {
    drain(rx);
    state.handle_incoming_data(input);
    drain(rx)
}

/// The DECCIR fields (after `1$u`) the terminal reports now.
fn cir(state: &mut TerminalState, rx: &Receiver<PtyWrite>) -> String {
    report_body(&reply_to(state, rx, b"\x1b[1$w"), "\x1bP1$u")
}

/// The text of a 7-bit DCS report between `prefix` and `ESC \`.
fn report_body(reply: &[u8], prefix: &str) -> String {
    let Ok(text) = std::str::from_utf8(reply) else {
        panic!("report is not ASCII: {reply:?}");
    };
    let Some(body) = text
        .strip_prefix(prefix)
        .and_then(|t| t.strip_suffix("\x1b\\"))
    else {
        panic!("not a {prefix:?} report: {text:?}");
    };
    body.to_string()
}

/// The DECTABSR body (after `2$u`) the terminal reports now.
fn tabs(state: &mut TerminalState, rx: &Receiver<PtyWrite>) -> String {
    report_body(&reply_to(state, rx, b"\x1b[2$w"), "\x1bP2$u")
}

/// Send `DCS 1 $ t fields ST` and check it is not answered.
fn restore_cir(state: &mut TerminalState, rx: &Receiver<PtyWrite>, fields: &str) {
    let input = format!("\x1bP1$t{fields}\x1b\\");
    assert_eq!(reply_to(state, rx, input.as_bytes()), b"", "{fields:?}");
}

/// Send `DCS 2 $ t body ST` and check it is not answered.
fn restore_tabs(state: &mut TerminalState, rx: &Receiver<PtyWrite>, body: &str) {
    let input = format!("\x1bP2$t{body}\x1b\\");
    assert_eq!(reply_to(state, rx, input.as_bytes()), b"", "{body:?}");
}

/// A default 10x8 state with `fields` restored, and the report it gives next.
fn restored(fields: &str) -> String {
    let (mut state, rx) = make_state(COLS);
    restore_cir(&mut state, &rx, fields);
    cir(&mut state, &rx)
}

/// Wrap `inner` exactly as tmux does: `ESC P tmux; <ESC-doubled inner> ESC \`.
fn tmux_wrap(inner: &[u8]) -> Vec<u8> {
    let mut out = b"\x1bPtmux;".to_vec();
    for &b in inner {
        if b == 0x1b {
            out.push(0x1b);
        }
        out.push(b);
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

// ─── Round trips ────────────────────────────────────────────────────────────

#[test]
fn a_cursor_information_report_restores_to_itself() {
    let (mut state, rx) = make_state(COLS);
    state
        .handle_incoming_data(b"\x1b[3;6r\x1b[?6h\x1b[2;3H\x1b[1;4;5;7m\x1bN\x0e\x1b~\x1b)0\x1b*A");
    let saved = cir(&mut state, &rx);
    assert_eq!(saved, "4;3;1;O;@;C;1;1;@;B0AB");

    // Change everything the report covers.
    state.handle_incoming_data(b"\x1b[?6l\x1b[8;9H\x1b[0m\x0f\x1b}\x1b)B\x1b*B\x1bO");
    assert_ne!(cir(&mut state, &rx), saved);

    restore_cir(&mut state, &rx, &saved);
    assert_eq!(cir(&mut state, &rx), saved);
}

#[test]
fn a_pending_wrap_report_restores_to_itself() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"abcdefghij\x1bO");
    let saved = cir(&mut state, &rx);
    assert_eq!(saved, "1;10;1;@;@;L;0;2;@;BBBB");
    state.handle_incoming_data(b"\x1b[5;5H\x1b[?6h");
    restore_cir(&mut state, &rx, &saved);
    assert_eq!(cir(&mut state, &rx), saved);
}

#[test]
fn a_tab_stop_report_restores_to_itself() {
    let (mut state, rx) = make_state(20);
    state.handle_incoming_data(b"\x1b[3g\x1b[1G\x1bH\x1b[7G\x1bH\x1b[20G\x1bH");
    let saved = tabs(&mut state, &rx);
    assert_eq!(saved, "1/7/20");
    state.handle_incoming_data(b"\x1b[3g\x1b[4G\x1bH");
    assert_eq!(tabs(&mut state, &rx), "4");
    restore_tabs(&mut state, &rx, &saved);
    assert_eq!(tabs(&mut state, &rx), saved);
}

// ─── Rendition ──────────────────────────────────────────────────────────────

#[test]
fn a_restored_underline_bit_is_a_single_underline_whatever_the_pen_had() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b[4:3m");
    assert_eq!(
        state
            .handler
            .current_format()
            .attributes
            .decorations()
            .underline_style(),
        UnderlineStyle::Curly
    );
    restore_cir(&mut state, &rx, "1;1;1;B;@;@;0;2;@;BBBB");
    assert_eq!(
        state
            .handler
            .current_format()
            .attributes
            .decorations()
            .underline_style(),
        UnderlineStyle::Single
    );
    restore_cir(&mut state, &rx, "1;1;1;@;@;@;0;2;@;BBBB");
    assert_eq!(
        state
            .handler
            .current_format()
            .attributes
            .decorations()
            .underline_style(),
        UnderlineStyle::None
    );
}

#[test]
fn a_restore_sets_and_clears_reverse_blink_and_bold() {
    let (mut state, rx) = make_state(COLS);
    restore_cir(&mut state, &rx, "1;1;1;O;@;@;0;2;@;BBBB");
    assert_eq!(cir(&mut state, &rx), "1;1;1;O;@;@;0;2;@;BBBB");
    state.handle_incoming_data(b"\x1b[6m");
    restore_cir(&mut state, &rx, "1;1;1;@;@;@;0;2;@;BBBB");
    assert_eq!(cir(&mut state, &rx), "1;1;1;@;@;@;0;2;@;BBBB");
}

#[test]
fn a_set_blink_bit_keeps_the_blink_rate_the_pen_has() {
    let (mut state, rx) = make_state(COLS);
    for (sgr, rate) in [
        (&b"\x1b[6m"[..], BlinkState::Fast),
        (b"\x1b[5m", BlinkState::Slow),
    ] {
        state.handle_incoming_data(sgr);
        restore_cir(&mut state, &rx, "1;1;1;D;@;@;0;2;@;BBBB");
        assert_eq!(
            state.handler.current_format().attributes.blink(),
            rate,
            "{sgr:?}"
        );
    }
    state.handle_incoming_data(b"\x1b[25m");
    restore_cir(&mut state, &rx, "1;1;1;D;@;@;0;2;@;BBBB");
    assert_eq!(
        state.handler.current_format().attributes.blink(),
        BlinkState::Slow,
        "a pen that was not blinking blinks slowly"
    );
    state.handle_incoming_data(b"\x1b[6m");
    restore_cir(&mut state, &rx, "1;1;1;@;@;@;0;2;@;BBBB");
    assert_eq!(
        state.handler.current_format().attributes.blink(),
        BlinkState::None
    );
}

#[test]
fn the_invisible_bit_conceals_and_is_never_cleared_by_a_restore() {
    let (mut state, rx) = make_state(COLS);
    restore_cir(&mut state, &rx, "1;1;1;P;@;@;0;2;@;BBBB");
    assert_eq!(
        state.handler.current_format().attributes.concealment(),
        Concealment::Concealed
    );
    restore_cir(&mut state, &rx, "1;1;1;A;@;@;0;2;@;BBBB");
    assert_eq!(
        state.handler.current_format().attributes.concealment(),
        Concealment::Concealed
    );
}

#[test]
fn a_restore_leaves_faint_italic_and_colours_alone() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b[2;3;31;44m");
    let before = state.handler.current_format().clone();
    restore_cir(&mut state, &rx, "1;1;1;A;@;@;0;2;@;BBBB");
    let after = state.handler.current_format();
    let decorations = after.attributes.decorations();
    assert!(decorations.contains(FontDecorations::Faint));
    assert!(decorations.contains(FontDecorations::Italic));
    assert_eq!(after.colors.color, before.colors.color);
    assert_eq!(
        after.colors.background_color,
        before.colors.background_color
    );
}

// ─── Position, origin mode, pending wrap ────────────────────────────────────

#[test]
fn the_position_is_absolute_under_origin_mode_and_a_scroll_region() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b[3;6r\x1b[?6h");
    restore_cir(&mut state, &rx, "2;3;1;@;@;A;0;2;@;BBBB");
    assert_eq!(cir(&mut state, &rx), "2;3;1;@;@;A;0;2;@;BBBB");
}

#[test]
fn the_position_is_absolute_under_origin_mode_and_margins() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b[3;6r\x1b[?69h\x1b[3;6s\x1b[?6h");
    restore_cir(&mut state, &rx, "2;9;1;@;@;A;0;2;@;BBBB");
    assert_eq!(cir(&mut state, &rx), "2;9;1;@;@;A;0;2;@;BBBB");
}

#[test]
fn restoring_origin_mode_does_not_move_the_cursor() {
    assert_eq!(restored("5;5;1;@;@;A;0;2;@;BBBB"), "5;5;1;@;@;A;0;2;@;BBBB");
}

#[test]
fn clearing_origin_mode_and_a_single_shift_through_a_restore() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b[?6h\x1bO");
    restore_cir(&mut state, &rx, DEFAULT_FIELDS);
    assert_eq!(cir(&mut state, &rx), DEFAULT_FIELDS);
}

#[test]
fn a_pending_wrap_is_restored_on_any_column() {
    assert_eq!(
        restored("1;10;1;@;@;H;0;2;@;BBBB"),
        "1;10;1;@;@;H;0;2;@;BBBB"
    );
    assert_eq!(restored("1;5;1;@;@;H;0;2;@;BBBB"), "1;5;1;@;@;H;0;2;@;BBBB");
}

/// The next character after a mid-row pending wrap wraps first, and lands
/// where the same state reached by a print to a margin and DECLRMM turned off
/// puts it.
#[test]
fn a_mid_row_pending_wrap_wraps_the_next_character_like_the_natural_state() {
    let (mut natural, rx) = make_state(COLS);
    natural.handle_incoming_data(b"\x1b[?69h\x1b[3;8s\x1b[1;3Habcdef\x1b[?69l");
    let saved = cir(&mut natural, &rx);
    assert_eq!(saved, "1;8;1;@;@;H;0;2;@;BBBB");
    natural.handle_incoming_data(b"Z");

    let (mut restored, rx2) = make_state(COLS);
    restore_cir(&mut restored, &rx2, &saved);
    assert_eq!(cir(&mut restored, &rx2), saved);
    restored.handle_incoming_data(b"Z");

    let after = cir(&mut natural, &rx);
    assert_eq!(after, "2;2;1;@;@;@;0;2;@;BBBB", "wrapped, then Z");
    assert_eq!(cir(&mut restored, &rx2), after);
}

#[test]
fn a_pending_wrap_follows_the_right_margin() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;6s");
    restore_cir(&mut state, &rx, "1;6;1;@;@;H;0;2;@;BBBB");
    assert_eq!(cir(&mut state, &rx), "1;6;1;@;@;H;0;2;@;BBBB");
}

#[test]
fn a_print_right_of_the_right_margin_wraps_at_the_screen_edge_and_restores() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;6s\x1b[1;8Habc");
    let saved = cir(&mut state, &rx);
    assert_eq!(saved, "1;10;1;@;@;H;0;2;@;BBBB");
    state.handle_incoming_data(b"\x1b[5;5H");
    restore_cir(&mut state, &rx, &saved);
    assert_eq!(cir(&mut state, &rx), saved);
}

#[test]
fn a_pending_wrap_on_a_double_width_row_restores() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b#6abcde");
    let saved = cir(&mut state, &rx);
    assert_eq!(saved, "1;5;1;@;@;H;0;2;@;BBBB");
    state.handle_incoming_data(b"\x1b[3;1H");
    state.handle_incoming_data(b"\x1b[1;1H");
    restore_cir(&mut state, &rx, &saved);
    assert_eq!(cir(&mut state, &rx), saved);
}

// ─── Stop points ────────────────────────────────────────────────────────────

#[test]
fn an_invalid_row_changes_nothing() {
    for fields in [
        "0;5;1;A;@;A;0;2;@;BBBB",
        "9;5;1;A;@;A;0;2;@;BBBB",
        ";5;1;A;@;A;0;2;@;BBBB",
        "x;5;1;A;@;A;0;2;@;BBBB",
        "",
    ] {
        assert_eq!(restored(fields), DEFAULT_FIELDS, "{fields:?}");
    }
}

#[test]
fn an_invalid_column_keeps_the_row() {
    for fields in ["3;0;1;A", "3;11;1;A", "3;;1;A", "3;x;1;A", "3"] {
        assert_eq!(restored(fields), "3;1;1;@;@;@;0;2;@;BBBB", "{fields:?}");
    }
}

#[test]
fn a_page_other_than_one_keeps_the_position_and_leaves_the_pen() {
    for fields in ["3;4;2;A;@;A", "3;4;0;A;@;A", "3;4;;A;@;A", "3;4"] {
        assert_eq!(restored(fields), "3;4;1;@;@;@;0;2;@;BBBB", "{fields:?}");
    }
}

#[test]
fn a_bad_rendition_stops_before_the_flags() {
    // `!` has neither bit 0x40 nor bit 0x10; `AB` is two bytes.
    for fields in ["3;4;1;!;@;A;1", "3;4;1;AB;@;A;1", "3;4;1;;@;A;1"] {
        assert_eq!(restored(fields), "3;4;1;@;@;@;0;2;@;BBBB", "{fields:?}");
    }
}

#[test]
fn a_bad_selective_erase_attribute_stops_after_the_rendition() {
    for fields in ["3;4;1;A;B;A;1", "3;4;1;A;;A;1", "3;4;1;A;@@;A;1", "3;4;1;A"] {
        assert_eq!(restored(fields), "3;4;1;A;@;@;0;2;@;BBBB", "{fields:?}");
    }
    // Bit 1 of `Satt` is a valid value that is read and ignored.
    assert_eq!(
        restored("3;4;1;A;A;A;1"),
        "3;4;1;A;@;A;1;2;@;BBBB",
        "a protected-erase attribute is accepted and not kept"
    );
}

#[test]
fn bad_flags_stop_before_the_invoked_sets() {
    for fields in ["3;4;1;A;@;P;1;1", "3;4;1;A;@;;1;1", "3;4;1;A;@;AB;1;1"] {
        assert_eq!(restored(fields), "3;4;1;A;@;@;0;2;@;BBBB", "{fields:?}");
    }
}

#[test]
fn a_bad_gl_stops_before_gr() {
    for fields in ["3;4;1;A;@;@;4;1", "3;4;1;A;@;@;;1", "3;4;1;A;@;@;11;1"] {
        assert_eq!(restored(fields), "3;4;1;A;@;@;0;2;@;BBBB", "{fields:?}");
    }
}

#[test]
fn a_bad_gr_stops_before_the_designators() {
    for fields in ["3;4;1;A;@;@;1;9;@;0000", "3;4;1;A;@;@;1;;@;0000"] {
        assert_eq!(restored(fields), "3;4;1;A;@;@;1;2;@;BBBB", "{fields:?}");
    }
}

#[test]
fn the_character_set_size_field_is_never_rejected() {
    assert_eq!(restored("3;4;1;A;@;@;1;3;Z;0000"), "3;4;1;A;@;@;1;3;@;0000");
    // A second byte that is not `;` ends the field after one byte, so the rest
    // is read as designators.
    assert_eq!(
        restored("3;4;1;A;@;@;1;3;ZZ;0000"),
        "3;4;1;A;@;@;1;3;@;BB00"
    );
}

#[test]
fn an_unknown_designator_becomes_ascii() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b(A\x1b)0\x1b*0\x1b+A");
    restore_cir(&mut state, &rx, "1;1;1;@;@;@;0;2;@;Z5BB");
    assert_eq!(cir(&mut state, &rx), "1;1;1;@;@;@;0;2;@;BBBB");
}

#[test]
fn a_designator_with_an_intermediate_becomes_ascii() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b(A");
    restore_cir(&mut state, &rx, "1;1;1;@;@;@;0;2;@;%5000");
    assert_eq!(cir(&mut state, &rx), "1;1;1;@;@;@;0;2;@;B000");
}

#[test]
fn designators_apply_up_to_where_the_data_ends() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b*0\x1b+0");
    restore_cir(&mut state, &rx, "1;1;1;@;@;@;0;2;@;AA");
    assert_eq!(cir(&mut state, &rx), "1;1;1;@;@;@;0;2;@;AA00");

    // An intermediate with no final after it stops there.
    restore_cir(&mut state, &rx, "1;1;1;@;@;@;0;2;@;B%");
    assert_eq!(cir(&mut state, &rx), "1;1;1;@;@;@;0;2;@;BA00");
}

#[test]
fn extra_bytes_after_the_last_designator_are_ignored() {
    assert_eq!(
        restored("1;1;1;@;@;@;0;2;@;0A0AEXTRA"),
        "1;1;1;@;@;@;0;2;@;0A0A"
    );
}

#[test]
fn a_foreign_byte_in_a_number_discards_the_rest_of_the_data() {
    // The row is 3, then `x` ends it and drops everything after.
    assert_eq!(
        restored("3x;4;1;A;@;A;1;1;@;0000"),
        "3;1;1;@;@;@;0;2;@;BBBB"
    );
}

// ─── Tab stops ──────────────────────────────────────────────────────────────

#[test]
fn an_empty_tab_restore_clears_every_stop() {
    let (mut state, rx) = make_state(80);
    restore_tabs(&mut state, &rx, "");
    assert_eq!(tabs(&mut state, &rx), "");
}

#[test]
fn a_garbage_tab_restore_clears_every_stop_first() {
    let (mut state, rx) = make_state(80);
    restore_tabs(&mut state, &rx, "x9");
    assert_eq!(tabs(&mut state, &rx), "");
}

#[test]
fn a_tab_restore_applies_the_number_at_an_invalid_byte_and_stops() {
    let (mut state, rx) = make_state(40);
    restore_tabs(&mut state, &rx, "9/17x25");
    assert_eq!(tabs(&mut state, &rx), "9/17");
}

#[test]
fn zero_and_out_of_range_columns_are_ignored() {
    let (mut state, rx) = make_state(40);
    restore_tabs(&mut state, &rx, "0/41/5/400/40");
    assert_eq!(tabs(&mut state, &rx), "5/40");
}

#[test]
fn empty_tab_numbers_set_nothing() {
    let (mut state, rx) = make_state(40);
    restore_tabs(&mut state, &rx, "/9//17/");
    assert_eq!(tabs(&mut state, &rx), "9/17");
}

#[test]
fn a_huge_digit_run_saturates_and_is_ignored() {
    let (mut state, rx) = make_state(40);
    restore_tabs(&mut state, &rx, "99999999999999999999999999999999/3");
    assert_eq!(tabs(&mut state, &rx), "3");
}

#[test]
fn a_tab_list_longer_than_the_width_keeps_only_the_columns_inside_it() {
    let (mut state, rx) = make_state(20);
    let list: Vec<String> = (1..=60).map(|c| c.to_string()).collect();
    restore_tabs(&mut state, &rx, &list.join("/"));
    let expected: Vec<String> = (1..=20).map(|c| c.to_string()).collect();
    assert_eq!(tabs(&mut state, &rx), expected.join("/"));
}

// ─── Not DECRSPS ────────────────────────────────────────────────────────────

#[test]
fn other_parameters_are_not_a_restore() {
    for sequence in [
        &b"\x1bP3$t3;4;1;A;@;A;1;1;@;0000\x1b\\"[..],
        b"\x1bP0$t3;4;1;A;@;A;1;1;@;0000\x1b\\",
        b"\x1bP01$t3;4;1;A;@;A;1;1;@;0000\x1b\\",
        b"\x1bP$t3;4;1;A;@;A;1;1;@;0000\x1b\\",
    ] {
        let (mut state, rx) = make_state(COLS);
        assert_eq!(reply_to(&mut state, &rx, sequence), b"");
        assert_eq!(cir(&mut state, &rx), DEFAULT_FIELDS);
        assert_eq!(tabs(&mut state, &rx), "9");
    }
}

#[test]
fn a_cursor_restore_never_touches_the_tab_stops() {
    let (mut state, rx) = make_state(20);
    restore_cir(&mut state, &rx, "3;4;1;A;@;A;1;1;@;0000");
    assert_eq!(tabs(&mut state, &rx), "9/17");
}

// ─── Framing and routing ────────────────────────────────────────────────────

#[test]
fn the_8bit_introducer_form_is_accepted() {
    // The parser reads raw C1 bytes only while S8C1T is on; without it they
    // are not a DCS, so the restore needs the mode.
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b G");
    assert_eq!(reply_to(&mut state, &rx, b"\x901$t3;4\x9c"), b"");
    // The report itself is 8-bit framed under S8C1T.
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[1$w"),
        b"\x901$u3;4;1;@;@;@;0;2;@;BBBB\x9c"
    );
}

#[test]
fn a_restore_through_tmux_passthrough_is_applied() {
    let (mut state, rx) = make_state(COLS);
    let wrapped = tmux_wrap(b"\x1bP1$t3;4\x1b\\");
    assert_eq!(reply_to(&mut state, &rx, &wrapped), b"");
    assert_eq!(cir(&mut state, &rx), "3;4;1;@;@;@;0;2;@;BBBB");
}

#[test]
fn a_restore_on_the_alternate_screen_applies_there() {
    let (mut state, rx) = make_state(COLS);
    state.handle_incoming_data(b"\x1b[?1049h");
    restore_cir(&mut state, &rx, "6;7;1;A;@;@;0;2;@;BBBB");
    assert_eq!(cir(&mut state, &rx), "6;7;1;A;@;@;0;2;@;BBBB");
}

/// A restore body of 100,000 entries naming the same two columns is applied
/// entry by entry: the stops are the two columns, whatever the length.
#[test]
fn a_long_repeated_tab_list_sets_the_right_stops() {
    let (mut state, rx) = make_state(20);
    let mut body = String::new();
    for _ in 0..100_000 {
        body.push_str("1/");
    }
    body.push_str("20");
    restore_tabs(&mut state, &rx, &body);
    assert_eq!(tabs(&mut state, &rx), "1/20");
}
