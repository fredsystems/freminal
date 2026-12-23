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
    row::{LineWidth, Row},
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
    buf.debug_assert_invariants();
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
        case("HT", Buffer::advance_to_next_tab_stop, P),
        case("CHT", |b| b.tab_forward(2), P),
        case("CBT", |b| b.tab_backward(1), P),
        case("ICH", |b| b.insert_spaces(2), S),
        case("DCH", |b| b.delete_chars(2), S),
        case("ECH", |b| b.erase_chars(2), S),
        case("EL 0", Buffer::erase_line_to_end, S),
        case("EL 1", Buffer::erase_line_to_beginning, P),
        case("EL 2", Buffer::erase_line, P),
        case("ED 0", Buffer::erase_to_end_of_display, S),
        case("ED 1", Buffer::erase_to_beginning_of_display, P),
        case("ED 2", Buffer::erase_display, S),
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
        print_follows_the_state(&mut buf, case.after, case.name);
    }
}

/// A print after an operation does what the state it left says: with a
/// pending wrap it wraps first (or, with DECAWM off, overwrites the last
/// column); settled, it writes at the cursor.
fn print_follows_the_state(buf: &mut Buffer, after: WrapState, name: &str) {
    let (x, y) = (buf.cursor().pos.x, buf.cursor().pos.y);
    let (_, left) = buf.base_wrap_bounds();
    buf.insert_text(&letters("Z"));
    let written_at = |buf: &Buffer, row: usize, col: usize| {
        buf.rows()
            .get(row)
            .map(|row| *row.resolve_cell(col).tchar())
    };
    let z = Some(TChar::Ascii(b'Z'));
    let in_place = after == WrapState::Settled || buf.wrap_enabled == Decawm::NoAutoWrap;
    if in_place {
        assert_eq!(
            written_at(buf, y, x),
            z,
            "{name}: Z is written at the cursor"
        );
    } else {
        assert_eq!(buf.cursor().pos.y, y + 1, "{name}: the print wrapped");
        assert_eq!(
            written_at(buf, y + 1, left),
            z,
            "{name}: Z starts the next line"
        );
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
        // SU on the primary screen saves the top line, so the window slides
        // over the rows and the buffer index of the cursor moves with it; the
        // cursor keeps its screen row.
        let pos = buf.cursor_screen_pos();
        assert_eq!(
            (pos.x, pos.y, buf.wrap_state()),
            (WIDTH - 1, ROW, WrapState::Pending)
        );
        assert_consistent(&buf);
    }
}

// ── tabs ─────────────────────────────────────────────────────────────────

/// A 20-column buffer with DECLRMM margins on columns 5 to 14, and the cursor
/// on column `x` of row 0.
fn margined_for_tabs(x: usize) -> Buffer {
    let mut buf = Buffer::new(20, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(6, 15);
    buf.set_cursor_pos(Some(x), Some(0));
    buf
}

#[test]
fn ht_under_declrmm_stops_at_the_right_margin_from_left_of_inside_and_right_of_it() {
    // Default stops are at 8 and 16; the right margin is column 14.
    for (from, to) in [(2, 8), (9, 14), (14, 14), (17, 14), (19, 14)] {
        let mut buf = margined_for_tabs(from);
        buf.advance_to_next_tab_stop();
        assert_settled_at(&buf, to, 0);
    }
}

#[test]
fn ht_under_declrmm_goes_to_the_right_margin_whatever_the_stops() {
    let mut buf = margined_for_tabs(2);
    buf.clear_all_tab_stops();
    buf.advance_to_next_tab_stop();
    assert_settled_at(&buf, 14, 0);
}

#[test]
fn ht_from_a_pending_wrap_searches_from_the_cursor_column_and_keeps_the_wrap() {
    // The cursor is on column 9 of 10; there is no stop after it but the last
    // column, which it is already on.
    let mut buf = pending_buffer(Screen::Primary, Start::ScreenEdge);
    buf.advance_to_next_tab_stop();
    assert_pending_at(&buf, WIDTH - 1, ROW);
    // A pending wrap held on column 16 of 20, which is itself a stop: the
    // search starts after the cursor's own column, so the stop on it is
    // ignored and the next stop is the last column.
    let mut buf = Buffer::new(20, HEIGHT);
    buf.set_cursor_pos(Some(0), Some(ROW));
    buf.insert_text(&text(20));
    buf.cursor.pos.x = 16;
    buf.advance_to_next_tab_stop();
    assert_pending_at(&buf, 19, ROW);
}

#[test]
fn ht_on_a_double_width_row_stops_at_its_last_column() {
    let mut buf = Buffer::new(20, HEIGHT);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.advance_to_next_tab_stop();
    assert_settled_at(&buf, 8, 0);
    buf.advance_to_next_tab_stop();
    // The row holds columns 0 to 9 (`LineMaxCol`).
    assert_settled_at(&buf, 9, 0);
}

#[test]
fn cht_repeats_while_the_cursor_moves_and_stops_at_the_margin() {
    let mut buf = margined_for_tabs(0);
    buf.tab_forward(1);
    assert_settled_at(&buf, 8, 0);
    buf.tab_forward(5);
    assert_settled_at(&buf, 14, 0);

    // From right of the margin the first tab moves back to it, which is not a
    // move to the right, so the count ends there.
    let mut buf = margined_for_tabs(17);
    buf.tab_forward(5);
    assert_settled_at(&buf, 14, 0);
}

#[test]
fn cht_counts_stops_and_keeps_a_pending_wrap() {
    let mut buf = Buffer::new(40, HEIGHT);
    buf.tab_forward(2);
    assert_settled_at(&buf, 16, 0);
    buf.tab_forward(0);
    assert_settled_at(&buf, 16, 0);

    let mut buf = pending_buffer(Screen::Primary, Start::RightMargin);
    buf.tab_forward(3);
    assert_pending_at(&buf, RIGHT_MARGIN, ROW);
}

#[test]
fn cbt_from_a_pending_wrap_moves_left_and_the_wrap_stays_pending() {
    let mut buf = Buffer::new(20, HEIGHT);
    buf.set_cursor_pos(Some(0), Some(ROW));
    buf.insert_text(&text(20));
    buf.tab_backward(1);
    assert_pending_at(&buf, 16, ROW);
    buf.insert_text(&letters("Z"));
    assert_eq!(buf.cursor().pos.y, ROW + 1, "the next print wraps");
}

#[test]
fn cbt_under_decom_stops_at_the_left_margin() {
    let mut buf = margined_for_tabs(7);
    buf.set_decom(Decom::OriginMode);
    buf.cursor.pos.x = 7;
    buf.tab_backward(1);
    assert_eq!(buf.cursor().pos.x, 5, "no stop left of 7 but the margin");

    let mut buf = margined_for_tabs(7);
    buf.cursor.pos.x = 7;
    buf.tab_backward(1);
    assert_eq!(buf.cursor().pos.x, 0, "without DECOM it goes to column 0");
}

// ── erases ───────────────────────────────────────────────────────────────

#[test]
fn ed_1_keeps_a_pending_wrap_except_at_the_last_column_of_the_last_row() {
    let mut buf = pending_buffer(Screen::Primary, Start::ScreenEdge);
    buf.erase_to_beginning_of_display();
    assert_pending_at(&buf, WIDTH - 1, ROW);

    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.insert_text(&text(WIDTH));
    assert_pending_at(&buf, WIDTH - 1, HEIGHT - 1);
    buf.erase_to_beginning_of_display();
    assert_settled_at(&buf, WIDTH - 1, HEIGHT - 1);
}

#[test]
fn ed_3_keeps_a_pending_wrap() {
    let mut buf = pending_buffer(Screen::Primary, Start::ScreenEdge);
    buf.erase_scrollback();
    assert_eq!(buf.wrap_state(), WrapState::Pending);
}

// ── the wrap column on a double-width row ────────────────────────────────

/// A 4-row alternate screen, 20 columns, DECLRMM margins on `margins`
/// (1-based), each row holding a marker letter at column 5, the bottom row
/// DECDWL with the cursor on its column `x`.
fn double_width_bottom_row(margins: (usize, usize), x: usize) -> Buffer {
    let mut buf = Buffer::new(20, 4);
    buf.switch_to_alternate();
    for (row, marker) in (0..4).zip("abcd".bytes()) {
        buf.set_cursor_pos(Some(5), Some(row));
        buf.insert_text(&[TChar::Ascii(marker)]);
    }
    buf.set_cursor_pos(Some(0), Some(3));
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(margins.0, margins.1);
    buf.set_cursor_pos(Some(x), Some(3));
    buf
}

fn marker(buf: &Buffer, row: usize) -> TChar {
    *buf.rows()[row].resolve_cell(5).tchar()
}

fn bottom_row_at(buf: &Buffer, col: usize) -> TChar {
    *buf.rows()[3].resolve_cell(col).tchar()
}

#[test]
fn a_double_width_row_wrapping_outside_the_margins_does_not_scroll() {
    // Margins on columns 6 to 9: the halved right margin is column 4. A cursor
    // on column 2 is left of it, so the line ends there; the column the text
    // stops on is left of the left margin, so the wrap is a plain cursor down,
    // which does not scroll. The text carries on at the left margin, which is
    // right of the halved margin, so that line runs to the halved screen edge.
    let mut buf = double_width_bottom_row((7, 10), 2);
    buf.insert_text(&letters("ABCxyz"));
    for (row, expected) in (0..3).zip("abc".bytes()) {
        assert_eq!(
            marker(&buf, row),
            TChar::Ascii(expected),
            "row {row} did not move"
        );
    }
    assert_eq!(buf.cursor().pos.y, 3, "the cursor stays on the bottom row");
    assert_eq!(bottom_row_at(&buf, 4), TChar::Ascii(b'C'));
    assert_eq!(
        bottom_row_at(&buf, 5),
        TChar::Ascii(b'd'),
        "column 5 is not written"
    );
    assert_eq!(bottom_row_at(&buf, 6), TChar::Ascii(b'x'));
    assert_eq!(bottom_row_at(&buf, 8), TChar::Ascii(b'z'));
    assert_settled_at(&buf, 9, 3);
}

#[test]
fn a_double_width_row_wrapping_inside_the_margins_scrolls() {
    // Margins on columns 2 to 9: the halved right margin is column 4, and the
    // text stops on it, which is inside the margins, so the wrap scrolls the
    // margin columns.
    let mut buf = double_width_bottom_row((3, 10), 3);
    buf.insert_text(&letters("ABxyz"));
    assert_eq!(
        marker(&buf, 0),
        TChar::Ascii(b'b'),
        "the margin columns scrolled"
    );
    assert_eq!(marker(&buf, 2), TChar::Ascii(b'd'));
    assert_eq!(buf.rows()[2].resolve_cell(4).tchar(), &TChar::Ascii(b'B'));
    assert_eq!(bottom_row_at(&buf, 2), TChar::Ascii(b'x'));
    assert_eq!(bottom_row_at(&buf, 4), TChar::Ascii(b'z'));
}

#[test]
fn a_double_width_row_cursor_right_of_the_halved_margin_runs_to_the_halved_screen_edge() {
    // Margins on columns 2 to 9, halved right margin 4: a cursor on column 5 is
    // right of it, so the line runs to column 9, the halved screen edge.
    let mut buf = double_width_bottom_row((3, 10), 5);
    buf.insert_text(&letters("ABCDE"));
    assert_eq!(bottom_row_at(&buf, 9), TChar::Ascii(b'E'));
    assert_pending_at(&buf, 9, 3);
}

// ── a wrap onto a line with no room ──────────────────────────────────────

/// A 20-column alternate screen with DECLRMM margins on columns 10 to 17. A
/// DECDWL row's line, started at column 10 or right of the halved right
/// margin (8), ends at column 9, so a wrap that lands on the left margin of
/// such a row has no room.
fn no_room_screen() -> Buffer {
    let mut buf = Buffer::new(20, 4);
    buf.switch_to_alternate();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(11, 18);
    buf
}

fn block_of(text: u8) -> crate::buffer::MulticellBlock {
    crate::buffer::MulticellBlock {
        text: TChar::Ascii(text),
        width: 1,
        source: freminal_common::buffer_states::cell_width::WidthSource::Explicit,
    }
}

fn print_block(buf: &mut Buffer, text: u8) {
    use freminal_common::buffer_states::{modes::irm::Irm, text_sizing::TextSizing};
    buf.insert_multicells(TextSizing::default(), &[block_of(text)], Irm::Replace);
}

/// The cursor is on the bottom row's left margin with nothing pending, and the
/// row below the text holds only what was there.
fn assert_wrapped_with_the_text_dropped(buf: &Buffer, row: usize) {
    assert_settled_at(buf, 10, row);
    for col in 10..20 {
        assert_eq!(
            buf.rows()[row].resolve_cell(col).tchar(),
            &TChar::Space,
            "column {col} holds nothing"
        );
    }
}

#[test]
fn text_wrapping_onto_a_double_width_row_with_no_room_drops_it_and_settles_at_the_margin() {
    // The cursor row is DECDWL too, and the text stops on column 9, left of
    // the left margin, so the wrap is a plain cursor down on the bottom row.
    let mut buf = no_room_screen();
    buf.set_cursor_pos(Some(0), Some(3));
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.set_cursor_pos(Some(9), Some(3));
    buf.insert_text(&letters("a"));
    assert_pending_at(&buf, 9, 3);

    buf.insert_text(&letters("bc"));

    assert_wrapped_with_the_text_dropped(&buf, 3);
    assert_eq!(buf.rows()[3].resolve_cell(9).tchar(), &TChar::Ascii(b'a'));
}

#[test]
fn text_from_a_pending_wrap_onto_the_next_double_width_row_drops_it_and_settles() {
    // A single-width row filled to the right margin, and the row below it
    // DECDWL: the wrap moves down to that row's left margin, where its line
    // has no room.
    let mut buf = no_room_screen();
    buf.set_cursor_pos(Some(0), Some(2));
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.set_cursor_pos(Some(10), Some(1));
    buf.insert_text(&text(8));
    assert_pending_at(&buf, 17, 1);

    buf.insert_text(&letters("x"));

    assert_wrapped_with_the_text_dropped(&buf, 2);
    assert_eq!(buf.rows().len(), 4, "nothing scrolled or was added");
}

#[test]
fn a_block_wrapping_onto_a_line_with_no_room_is_dropped_and_the_cursor_settles() {
    let mut buf = no_room_screen();
    buf.set_cursor_pos(Some(0), Some(2));
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.set_cursor_pos(Some(10), Some(1));
    buf.insert_text(&text(8));
    assert_pending_at(&buf, 17, 1);

    print_block(&mut buf, b'x');

    assert_wrapped_with_the_text_dropped(&buf, 2);
}

#[test]
fn a_line_with_room_too_narrow_for_the_block_leaves_the_cursor_alone() {
    // Margins on columns 2 and 3, and a block three columns wide: it can be
    // placed on no line, so nothing is wrapped and the cursor stays.
    let mut buf = Buffer::new(10, 4);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 4);
    buf.set_cursor_pos(Some(2), Some(0));
    buf.insert_text(&text(2));
    assert_pending_at(&buf, 3, 0);
    let wide = crate::buffer::MulticellBlock {
        text: TChar::Ascii(b'w'),
        width: 3,
        source: freminal_common::buffer_states::cell_width::WidthSource::Explicit,
    };
    buf.insert_multicells(
        freminal_common::buffer_states::text_sizing::TextSizing::default(),
        &[wide],
        freminal_common::buffer_states::modes::irm::Irm::Replace,
    );
    assert_pending_at(&buf, 3, 0);
}

// ── where a row wrapped ──────────────────────────────────────────────────

/// A 12-column alternate screen with DECLRMM margins on columns 3 to 8 and the
/// cursor on column `x` of row 0.
fn margined_for_wrap_record(x: usize) -> Buffer {
    let mut buf = Buffer::new(12, 4);
    buf.switch_to_alternate();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8);
    buf.set_cursor_pos(Some(x), Some(0));
    buf
}

#[test]
fn a_line_that_started_right_of_the_margin_records_the_screen_edge_as_where_it_wrapped() {
    let mut buf = margined_for_wrap_record(9);
    buf.insert_text(&letters("abcd"));
    assert_eq!(buf.rows()[0].wrap_column(), Some(11));
    assert_eq!(buf.rows()[1].wrap_column(), None, "row 1 has not wrapped");
}

#[test]
fn a_line_that_wrapped_at_the_right_margin_records_the_margin() {
    let mut buf = margined_for_wrap_record(2);
    buf.insert_text(&letters("abcdefg"));
    assert_eq!(buf.rows()[0].wrap_column(), Some(7));
}

#[test]
fn the_record_outlives_a_change_of_the_margins() {
    let mut buf = margined_for_wrap_record(9);
    buf.insert_text(&letters("abcd"));
    buf.set_left_right_margins(1, 4);
    buf.set_cursor_pos(Some(0), Some(1));
    assert_eq!(buf.previous_cell_for_attach().map(|p| p.col), Some(11));
}

#[test]
fn erasing_the_display_clears_the_record() {
    let mut buf = margined_for_wrap_record(9);
    buf.insert_text(&letters("abcd"));
    buf.erase_display();
    assert!(buf.rows().iter().all(|row| row.wrap_column().is_none()));
}

#[test]
fn deleting_the_row_that_wrapped_takes_its_record_with_it() {
    let mut buf = margined_for_wrap_record(9);
    buf.insert_text(&letters("abcd"));
    buf.set_left_right_margins(1, 12);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.delete_lines(1);
    assert!(buf.rows().iter().all(|row| row.wrap_column().is_none()));
}

#[test]
fn inserting_a_line_above_the_row_that_wrapped_leaves_the_blank_without_one() {
    let mut buf = margined_for_wrap_record(9);
    buf.insert_text(&letters("abcd"));
    buf.set_left_right_margins(1, 12);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_lines(1);
    assert_eq!(buf.rows()[0].wrap_column(), None, "the blank row");
    assert_eq!(buf.rows()[1].wrap_column(), Some(11), "the row moved down");
}

#[test]
fn a_reflow_records_the_new_width_on_the_rows_it_wraps() {
    let mut buf = Buffer::new(12, 4);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&letters("abcdefghijkl"));
    buf.set_size(5, 4, 0);
    let wrapped: Vec<_> = buf.rows().iter().map(Row::wrap_column).collect();
    assert_eq!(&wrapped[..2], &[Some(4), Some(4)]);
    assert_eq!(wrapped[2], None, "the last piece did not wrap");
}
