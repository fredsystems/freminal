// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: the cursor's [`WrapState`] after every writer and mover.
//!
//! A print that fills a line leaves the cursor on the line's last column with
//! a pending wrap; the column never passes it. The tables below start each
//! operation from a pending wrap at the screen edge and from one at a DECLRMM
//! right margin, on both screens, and name the state the operation leaves.

use freminal_common::buffer_states::{
    buffer_type::BufferType,
    modes::{
        decawm::Decawm, declrmm::Declrmm, decom::Decom, reverse_wrap_around::ReverseWrapAround,
        xt_rev_wrap2::XtRevWrap2,
    },
    tchar::TChar,
};

use crate::{
    buffer::{Buffer, WrapState},
    row::LineWidth,
};

const WIDTH: usize = 10;
const HEIGHT: usize = 4;

/// The row the pending cursor starts on: not at a scroll region edge, so a
/// line feed and a reverse index both move it.
const ROW: usize = 1;

/// Left and right margins, 1-based inclusive, as DECSLRM takes them: columns
/// 2 to 5 (0-based). A pending wrap at the right margin sits on column 5.
const MARGINS: (usize, usize) = (3, 6);
const RIGHT_MARGIN: usize = 5;
const RIGHT_PLUS_ONE: usize = 6;

fn text(count: usize) -> Vec<TChar> {
    vec![TChar::Ascii(b'a'); count]
}

#[derive(Clone, Copy, Debug)]
enum Screen {
    Primary,
    Alternate,
}

#[derive(Clone, Copy, Debug)]
enum Start {
    /// A write filled the last screen column.
    ScreenEdge,
    /// A write filled the last column before a DECLRMM right margin.
    RightMargin,
}

/// The cursor sits where the state says it does: the checks the buffer runs
/// after each of its own operations.
fn assert_consistent(buf: &Buffer) {
    #[cfg(debug_assertions)]
    buf.debug_assert_wrap_state();
    let _ = buf;
}

/// The cursor holds a pending wrap on column `x` of row `y`.
fn assert_pending_at(buf: &Buffer, x: usize, y: usize) {
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (x, y, WrapState::Pending),
    );
    assert_consistent(buf);
}

/// The cursor holds no pending wrap and is on column `x` of row `y`.
fn assert_settled_at(buf: &Buffer, x: usize, y: usize) {
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (x, y, WrapState::Settled),
    );
    assert_consistent(buf);
}

/// What row `row` holds, up to its last stored cell, as text.
fn row_text(buf: &Buffer, row: usize) -> String {
    buf.rows()[row]
        .cells()
        .iter()
        .map(|cell| match cell.tchar() {
            TChar::Ascii(byte) => char::from(*byte),
            _ => ' ',
        })
        .collect()
}

fn letters(s: &str) -> Vec<TChar> {
    s.bytes().map(TChar::Ascii).collect()
}

/// A buffer holding a pending wrap of the kind `start` names, on `screen`.
fn pending_buffer(screen: Screen, start: Start) -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    if matches!(screen, Screen::Alternate) {
        buf.switch_to_alternate();
    }
    match start {
        Start::ScreenEdge => {
            buf.set_cursor_pos(Some(0), Some(ROW));
            buf.insert_text(&text(WIDTH));
            assert_pending_at(&buf, WIDTH - 1, ROW);
        }
        Start::RightMargin => {
            buf.set_declrmm(Declrmm::Enabled);
            buf.set_left_right_margins(MARGINS.0, MARGINS.1);
            buf.set_cursor_pos(Some(MARGINS.0 - 1), Some(ROW));
            buf.insert_text(&text(MARGINS.1 - MARGINS.0 + 1));
            assert_pending_at(&buf, RIGHT_MARGIN, ROW);
        }
    }
    buf
}

/// A named operation on the buffer.
type Operation = (&'static str, fn(&mut Buffer));

/// One operation and the state it leaves from a pending wrap.
struct Case {
    name: &'static str,
    apply: fn(&mut Buffer),
    after: WrapState,
}

fn case(name: &'static str, apply: fn(&mut Buffer), after: WrapState) -> Case {
    Case { name, apply, after }
}

fn operations() -> Vec<Case> {
    use WrapState::{Pending as P, Settled as S};
    vec![
        case("CUP", |b| b.set_cursor_pos(Some(4), Some(2)), S),
        case("CHA and HPA", |b| b.set_cursor_pos(Some(3), None), S),
        case("VPA", |b| b.set_cursor_pos(None, Some(2)), S),
        case("CUU", |b| b.move_cursor_relative(0, -1), S),
        case("CUD", |b| b.move_cursor_relative(0, 1), S),
        case("CUF", |b| b.move_cursor_relative(1, 0), S),
        case(
            "CUB",
            |b| b.cursor_back(1, ReverseWrapAround::DontWrap, XtRevWrap2::Disabled),
            S,
        ),
        case(
            "CUB with a count of zero",
            |b| b.cursor_back(0, ReverseWrapAround::WrapAround, XtRevWrap2::Enabled),
            S,
        ),
        case(
            "BS",
            |b| b.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled),
            S,
        ),
        case("CR", Buffer::handle_cr, S),
        case("LF", Buffer::handle_lf, S),
        case("IND", Buffer::handle_ind, S),
        case("NEL", Buffer::handle_nel, S),
        case("RI", Buffer::handle_ri, S),
        case("HT", Buffer::advance_to_next_tab_stop, S),
        case("CHT", |b| b.tab_forward(2), S),
        case("CBT", |b| b.tab_backward(1), S),
        case("ICH", |b| b.insert_spaces(2), S),
        case("DCH", |b| b.delete_chars(2), S),
        case("ECH", |b| b.erase_chars(2), S),
        case("EL 0", Buffer::erase_line_to_end, P),
        case("EL 1", Buffer::erase_line_to_beginning, P),
        case("EL 2", Buffer::erase_line, P),
        case("ED 0", Buffer::erase_to_end_of_display, P),
        case("ED 1", Buffer::erase_to_beginning_of_display, P),
        case("ED 2", Buffer::erase_display, P),
        case("IL", |b| b.insert_lines(1), S),
        case("DL", |b| b.delete_lines(1), S),
        case("SU", |b| b.scroll_region_up_n(1), P),
        case("SD", |b| b.scroll_region_down_n(1), P),
        case(
            "DECSC, move, DECRC",
            |b| {
                b.save_cursor();
                b.set_cursor_pos(Some(0), Some(0));
                b.restore_cursor();
            },
            P,
        ),
        case("DECRC with nothing saved", Buffer::restore_cursor, S),
        case("DECALN", Buffer::screen_alignment_test, S),
        case("DECSTBM", |b| b.set_scroll_region(1, 3), S),
        case("DECSLRM", |b| b.set_left_right_margins(2, 8), S),
        case("DECOM on", |b| b.set_decom(Decom::OriginMode), S),
        case("DECAWM off", |b| b.set_wrap(Decawm::NoAutoWrap), P),
        case(
            "DECAWM off and on",
            |b| {
                b.set_wrap(Decawm::NoAutoWrap);
                b.set_wrap(Decawm::AutoWrap);
            },
            P,
        ),
        case("DECLRMM off", |b| b.set_declrmm(Declrmm::Disabled), P),
        case("resize taller", |b| _ = b.set_size(WIDTH, HEIGHT + 2, 0), S),
        case(
            "resize shorter",
            |b| _ = b.set_size(WIDTH, HEIGHT - 1, 0),
            S,
        ),
        case("resize wider", |b| _ = b.set_size(WIDTH + 4, HEIGHT, 0), S),
        case(
            "resize narrower",
            |b| _ = b.set_size(WIDTH - 3, HEIGHT, 0),
            S,
        ),
        case(
            "alternate screen switch",
            |b| match b.kind {
                BufferType::Primary => b.switch_to_alternate(),
                BufferType::Alternate => b.switch_to_primary(),
            },
            P,
        ),
        case("full reset", Buffer::full_reset, S),
    ]
}

fn check_every_operation(screen: Screen, start: Start) {
    for case in operations() {
        let mut buf = pending_buffer(screen, start);
        (case.apply)(&mut buf);
        assert_eq!(
            buf.wrap_state(),
            case.after,
            "{} from {start:?} on the {screen:?} screen",
            case.name
        );
        assert_consistent(&buf);
    }
}

#[test]
fn every_operation_from_a_pending_wrap_at_the_screen_edge_on_the_primary_screen() {
    check_every_operation(Screen::Primary, Start::ScreenEdge);
}

#[test]
fn every_operation_from_a_pending_wrap_at_the_screen_edge_on_the_alternate_screen() {
    check_every_operation(Screen::Alternate, Start::ScreenEdge);
}

#[test]
fn every_operation_from_a_pending_wrap_at_a_right_margin_on_the_primary_screen() {
    check_every_operation(Screen::Primary, Start::RightMargin);
}

#[test]
fn every_operation_from_a_pending_wrap_at_a_right_margin_on_the_alternate_screen() {
    check_every_operation(Screen::Alternate, Start::RightMargin);
}

#[test]
fn a_new_buffer_holds_no_pending_wrap() {
    let buf = Buffer::new(WIDTH, HEIGHT);
    assert_eq!(buf.wrap_state(), WrapState::Settled);
}

// ── prints ───────────────────────────────────────────────────────────────

#[test]
fn a_print_that_stops_short_of_the_last_column_holds_no_pending_wrap() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(WIDTH - 1));
    assert_settled_at(&buf, WIDTH - 1, 0);
}

#[test]
fn a_print_that_fills_the_line_leaves_the_cursor_on_the_last_column_pending() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(WIDTH));
    assert_pending_at(&buf, WIDTH - 1, 0);
}

#[test]
fn a_print_that_fills_the_line_between_margins_leaves_the_cursor_on_the_margin_pending() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(MARGINS.0 - 1), Some(0));
    buf.insert_text(&text(MARGINS.1 - MARGINS.0));
    assert_settled_at(&buf, RIGHT_MARGIN, 0);
    buf.insert_text(&text(1));
    assert_pending_at(&buf, RIGHT_MARGIN, 0);
}

#[test]
fn a_print_that_fills_a_double_width_row_leaves_the_cursor_on_its_last_column_pending() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.insert_text(&text(WIDTH / 2 - 1));
    assert_settled_at(&buf, WIDTH / 2 - 1, 0);
    buf.insert_text(&text(1));
    assert_pending_at(&buf, WIDTH / 2 - 1, 0);
}

#[test]
fn a_print_with_autowrap_off_holds_a_pending_wrap_on_the_last_column() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_wrap(Decawm::NoAutoWrap);
    buf.insert_text(&text(WIDTH + 4));
    assert_pending_at(&buf, WIDTH - 1, 0);
}

#[test]
fn a_print_that_wraps_leaves_the_next_line_settled() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(WIDTH + 1));
    assert_settled_at(&buf, 1, 1);
}

#[test]
fn a_print_after_a_pending_wrap_wraps_before_it_writes() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&letters("abcdefghij"));
    buf.insert_text(&letters("K"));
    assert_eq!(row_text(&buf, 0), "abcdefghij");
    assert_eq!(row_text(&buf, 1), "K");
    assert_settled_at(&buf, 1, 1);
}

#[test]
fn a_print_after_a_pending_wrap_at_the_right_margin_wraps_to_the_left_margin() {
    let mut buf = pending_buffer(Screen::Primary, Start::RightMargin);
    buf.insert_text(&letters("K"));
    assert_settled_at(&buf, MARGINS.0, ROW + 1);
    assert_eq!(
        buf.rows()[ROW + 1].cells()[MARGINS.0 - 1].tchar(),
        &TChar::Ascii(b'K')
    );
}

#[test]
fn a_print_after_a_pending_wrap_with_autowrap_off_overwrites_the_last_column() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&letters("abcdefghij"));
    buf.set_wrap(Decawm::NoAutoWrap);
    buf.insert_text(&letters("X"));
    assert_eq!(row_text(&buf, 0), "abcdefghiX");
    assert_pending_at(&buf, WIDTH - 1, 0);
    assert_eq!(buf.rows().len(), 1, "nothing wrapped");
}

#[test]
fn turning_autowrap_back_on_after_an_overflow_makes_the_next_print_wrap() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_wrap(Decawm::NoAutoWrap);
    buf.insert_text(&letters("abcdefghijkl"));
    assert_eq!(row_text(&buf, 0), "abcdefghil");
    buf.set_wrap(Decawm::AutoWrap);
    buf.insert_text(&letters("X"));
    assert_eq!(row_text(&buf, 0), "abcdefghil");
    assert_eq!(row_text(&buf, 1), "X");
}

// ── a cursor addressed past the right margin ─────────────────────────────

#[test]
fn a_cursor_addressed_after_the_right_margin_is_settled_on_that_column() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(RIGHT_PLUS_ONE), Some(ROW));
    assert_settled_at(&buf, RIGHT_PLUS_ONE, ROW);
}

#[test]
fn a_settled_cursor_after_the_right_margin_stays_settled_through_a_vertical_move() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(RIGHT_PLUS_ONE), Some(ROW));
    buf.handle_lf();
    assert_settled_at(&buf, RIGHT_PLUS_ONE, ROW + 1);
}

#[test]
fn text_written_after_the_right_margin_runs_to_the_screen_edge() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(RIGHT_PLUS_ONE), Some(0));
    buf.insert_text(&letters("abcd"));
    assert_eq!(row_text(&buf, 0), "      abcd");
    assert_pending_at(&buf, WIDTH - 1, 0);
}

#[test]
fn cub_from_a_cursor_addressed_after_the_right_margin_lands_on_the_margin() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(RIGHT_PLUS_ONE), Some(ROW));
    buf.cursor_back(1, ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);
    assert_settled_at(&buf, RIGHT_MARGIN, ROW);
}

#[test]
fn decsc_from_a_cursor_addressed_after_the_right_margin_restores_it_settled() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(RIGHT_PLUS_ONE), Some(0));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(2));
    buf.restore_cursor();
    assert_settled_at(&buf, RIGHT_PLUS_ONE, 0);
    buf.insert_text(&letters("K"));
    assert_eq!(buf.cursor().pos.y, 0, "the print did not wrap");
    assert_eq!(
        buf.rows()[0].cells()[RIGHT_PLUS_ONE].tchar(),
        &TChar::Ascii(b'K')
    );
}

#[test]
fn cuf_from_a_pending_wrap_at_the_right_margin_stays_on_the_margin() {
    let mut buf = pending_buffer(Screen::Primary, Start::RightMargin);
    buf.move_cursor_relative(3, 0);
    assert_settled_at(&buf, RIGHT_MARGIN, ROW);
}

// ── a vertical move from a pending wrap, then a print ────────────────────

#[test]
fn a_vertical_move_from_a_pending_wrap_then_a_print_overwrites_the_last_column() {
    let moves: [Operation; 3] = [
        ("CUU", |b| b.move_cursor_relative(0, -1)),
        ("CUD", |b| b.move_cursor_relative(0, 1)),
        ("VPA", |b| b.set_cursor_pos(None, Some(3))),
    ];
    for (name, apply) in moves {
        let mut buf = pending_buffer(Screen::Primary, Start::ScreenEdge);
        apply(&mut buf);
        let row = buf.cursor().pos.y;
        assert_settled_at(&buf, WIDTH - 1, row);
        buf.insert_text(&letters("Z"));
        assert_eq!(buf.cursor().pos.y, row, "{name}: the print did not wrap");
        assert_eq!(
            buf.rows()[row].cells()[WIDTH - 1].tchar(),
            &TChar::Ascii(b'Z'),
            "{name}"
        );
        assert_pending_at(&buf, WIDTH - 1, row);
    }
}

// ── ICH, DCH and ECH act on the last column ──────────────────────────────

#[test]
fn ich_dch_and_ech_from_a_pending_wrap_act_on_the_last_column_and_clear_it() {
    let edits: [Operation; 3] = [
        ("ICH", |b| b.insert_spaces(1)),
        ("DCH", |b| b.delete_chars(1)),
        ("ECH", |b| b.erase_chars(1)),
    ];
    for start in [Start::ScreenEdge, Start::RightMargin] {
        for (name, apply) in edits {
            let mut buf = pending_buffer(Screen::Primary, start);
            let column = buf.cursor().pos.x;
            apply(&mut buf);
            assert_eq!(
                buf.rows()[ROW].resolve_cell(column).tchar(),
                &TChar::Space,
                "{name} from {start:?} blanks the last column"
            );
            assert_settled_at(&buf, column, ROW);
        }
    }
}

// ── resize ───────────────────────────────────────────────────────────────

/// A pending wrap after `abcdefghij` on a ten-column screen, resized, then one
/// more character printed.
fn print_z_after_resizing(width: usize) -> Buffer {
    let mut buf = Buffer::new(WIDTH, 5);
    buf.insert_text(&letters("abcdefghij"));
    assert_pending_at(&buf, WIDTH - 1, 0);
    _ = buf.set_size(width, 5, 0);
    assert_eq!(buf.wrap_state(), WrapState::Settled);
    buf.insert_text(&letters("Z"));
    buf
}

#[test]
fn widening_a_line_with_a_pending_wrap_continues_it() {
    let buf = print_z_after_resizing(15);
    assert_eq!(row_text(&buf, 0), "abcdefghijZ");
}

#[test]
fn narrowing_a_line_with_a_pending_wrap_continues_it_on_the_wrapped_row() {
    let buf = print_z_after_resizing(6);
    assert_eq!(row_text(&buf, 0), "abcdef");
    assert_eq!(row_text(&buf, 1), "ghijZ");
}

#[test]
fn widening_a_wrapped_line_to_exactly_its_length_overwrites_its_last_character() {
    let mut buf = Buffer::new(WIDTH, 5);
    buf.insert_text(&letters("abcdefghijKLMNOPQRST"));
    assert_pending_at(&buf, WIDTH - 1, 1);
    _ = buf.set_size(20, 5, 0);
    buf.insert_text(&letters("Z"));
    assert_eq!(row_text(&buf, 0), "abcdefghijKLMNOPQRSZ");
}

#[test]
fn narrowing_a_wrapped_line_overwrites_the_last_character_of_the_last_row() {
    let mut buf = Buffer::new(WIDTH, 5);
    buf.insert_text(&letters("abcdefghijKLMNOPQRST"));
    _ = buf.set_size(5, 5, 0);
    buf.insert_text(&letters("Z"));
    let rows: Vec<String> = (0..4).map(|row| row_text(&buf, row)).collect();
    assert_eq!(rows, ["abcde", "fghij", "KLMNO", "PQRSZ"]);
}

// ── rows of another width ────────────────────────────────────────────────

#[test]
fn a_line_feed_settles_a_pending_wrap_on_a_double_width_row() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.insert_text(&text(WIDTH / 2));
    assert_pending_at(&buf, WIDTH / 2 - 1, 0);
    buf.handle_lf();
    assert_settled_at(&buf, WIDTH / 2 - 1, 1);
}

#[test]
fn changing_the_width_of_a_pending_row_keeps_the_wrap_pending() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.insert_text(&text(WIDTH / 2));
    assert_pending_at(&buf, WIDTH / 2 - 1, 0);
    buf.set_cursor_line_width(LineWidth::Normal);
    assert_pending_at(&buf, WIDTH / 2 - 1, 0);
}

#[test]
fn scrolling_under_a_pending_wrap_keeps_it() {
    for scroll in [Buffer::scroll_region_up_n, Buffer::scroll_region_down_n] {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        buf.set_cursor_pos(Some(0), Some(ROW));
        buf.insert_text(&text(WIDTH));
        scroll(&mut buf, 1);
        assert_pending_at(&buf, WIDTH - 1, ROW);
    }
}
