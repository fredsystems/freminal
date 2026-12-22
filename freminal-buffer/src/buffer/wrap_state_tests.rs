// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: the cursor's [`WrapState`] after every writer and mover.
//!
//! The cursor still records a pending wrap in its column (`x` at the line's
//! wrap column), and the state mirrors what that column says, with one
//! difference: a cursor *placed* on the column after a DECLRMM right margin
//! reads as a pending wrap by its column but is `Settled`.
//!
//! The tables below start each operation from a pending wrap at the screen
//! edge and from one at a DECLRMM right margin, on both screens, and name the
//! state the operation leaves.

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
/// 2 to 5 (0-based). A pending wrap at the right margin sits on column 6.
const MARGINS: (usize, usize) = (3, 6);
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

/// Check what the unit tests of this crate cannot rely on the buffer's own
/// invariant check for (it does not run the wrap check here, because other
/// tests place the cursor by writing its fields).
fn assert_consistent(buf: &Buffer) {
    #[cfg(debug_assertions)]
    buf.debug_assert_wrap_state();
    let _ = buf;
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
            assert_eq!(buf.cursor().pos.x, WIDTH, "setup: at the screen edge");
        }
        Start::RightMargin => {
            buf.set_declrmm(Declrmm::Enabled);
            buf.set_left_right_margins(MARGINS.0, MARGINS.1);
            buf.set_cursor_pos(Some(MARGINS.0 - 1), Some(ROW));
            buf.insert_text(&text(MARGINS.1 - MARGINS.0 + 1));
            assert_eq!(buf.cursor().pos.x, RIGHT_PLUS_ONE, "setup: at the margin");
        }
    }
    assert_eq!(buf.wrap_state(), WrapState::Pending, "setup: {screen:?}");
    assert_consistent(&buf);
    buf
}

/// One operation and the state it leaves from each kind of pending wrap.
struct Case {
    name: &'static str,
    apply: fn(&mut Buffer),
    from_edge: WrapState,
    from_margin: WrapState,
}

fn case(
    name: &'static str,
    apply: fn(&mut Buffer),
    from_edge: WrapState,
    from_margin: WrapState,
) -> Case {
    Case {
        name,
        apply,
        from_edge,
        from_margin,
    }
}

fn operations() -> Vec<Case> {
    use WrapState::{Pending as P, Settled as S};
    vec![
        case("CUP", |b| b.set_cursor_pos(Some(4), Some(2)), S, S),
        case("CHA and HPA", |b| b.set_cursor_pos(Some(3), None), S, S),
        case("VPA", |b| b.set_cursor_pos(None, Some(2)), P, P),
        case("CUU", |b| b.move_cursor_relative(0, -1), S, P),
        case("CUD", |b| b.move_cursor_relative(0, 1), S, P),
        case("CUF", |b| b.move_cursor_relative(1, 0), S, S),
        case(
            "CUB",
            |b| b.cursor_back(1, ReverseWrapAround::DontWrap, XtRevWrap2::Disabled),
            S,
            S,
        ),
        case(
            "BS",
            |b| b.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled),
            S,
            S,
        ),
        case("CR", Buffer::handle_cr, S, S),
        case("LF", Buffer::handle_lf, S, P),
        case("IND", Buffer::handle_ind, S, P),
        case("NEL", Buffer::handle_nel, S, S),
        case("RI", Buffer::handle_ri, S, P),
        case("HT", Buffer::advance_to_next_tab_stop, S, S),
        case("CHT", |b| b.tab_forward(2), S, S),
        case("CBT", |b| b.tab_backward(1), S, S),
        case("ICH", |b| b.insert_spaces(2), P, P),
        case("DCH", |b| b.delete_chars(2), P, P),
        case("ECH", |b| b.erase_chars(2), P, P),
        case("EL 0", Buffer::erase_line_to_end, P, P),
        case("EL 1", Buffer::erase_line_to_beginning, P, P),
        case("EL 2", Buffer::erase_line, P, P),
        case("ED 0", Buffer::erase_to_end_of_display, P, P),
        case("ED 1", Buffer::erase_to_beginning_of_display, P, P),
        case("ED 2", Buffer::erase_display, P, P),
        case("IL", |b| b.insert_lines(1), S, S),
        case("DL", |b| b.delete_lines(1), S, S),
        case("SU", |b| b.scroll_region_up_n(1), P, P),
        case("SD", |b| b.scroll_region_down_n(1), P, P),
        case(
            "DECSC, move, DECRC",
            |b| {
                b.save_cursor();
                b.set_cursor_pos(Some(0), Some(0));
                b.restore_cursor();
            },
            P,
            P,
        ),
        case("DECRC with nothing saved", Buffer::restore_cursor, S, S),
        case("DECALN", Buffer::screen_alignment_test, S, S),
        case("DECSTBM", |b| b.set_scroll_region(1, 3), S, S),
        case("DECSLRM", |b| b.set_left_right_margins(2, 8), S, S),
        case("DECOM on", |b| b.set_decom(Decom::OriginMode), S, S),
        case("DECAWM off", |b| b.set_wrap(Decawm::NoAutoWrap), P, P),
        case("DECLRMM off", |b| b.set_declrmm(Declrmm::Disabled), P, S),
        case(
            "resize taller",
            |b| _ = b.set_size(WIDTH, HEIGHT + 2, 0),
            S,
            P,
        ),
        case(
            "resize shorter",
            |b| _ = b.set_size(WIDTH, HEIGHT - 1, 0),
            S,
            P,
        ),
        case(
            "alternate screen switch",
            |b| match b.kind {
                BufferType::Primary => b.switch_to_alternate(),
                BufferType::Alternate => b.switch_to_primary(),
            },
            P,
            P,
        ),
        case("full reset", Buffer::full_reset, S, S),
    ]
}

fn check_every_operation(screen: Screen, start: Start) {
    for case in operations() {
        let mut buf = pending_buffer(screen, start);
        (case.apply)(&mut buf);
        let expected = match start {
            Start::ScreenEdge => case.from_edge,
            Start::RightMargin => case.from_margin,
        };
        assert_eq!(
            buf.wrap_state(),
            expected,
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

#[test]
fn a_width_change_leaves_a_pending_wrap_at_the_screen_edge_settled() {
    for screen in [Screen::Primary, Screen::Alternate] {
        for width in [WIDTH - 3, WIDTH + 4] {
            let mut buf = pending_buffer(screen, Start::ScreenEdge);
            _ = buf.set_size(width, HEIGHT, 0);
            assert_eq!(
                buf.wrap_state(),
                WrapState::Settled,
                "{screen:?} to {width}"
            );
            assert_consistent(&buf);
        }
    }
}

#[test]
fn a_print_that_stops_short_of_the_last_column_holds_no_pending_wrap() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(WIDTH - 1));
    assert_eq!(buf.wrap_state(), WrapState::Settled);
}

#[test]
fn a_print_that_fills_the_line_holds_a_pending_wrap() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(WIDTH));
    assert_eq!(buf.wrap_state(), WrapState::Pending);
    assert_consistent(&buf);
}

#[test]
fn a_print_that_fills_the_line_between_margins_holds_a_pending_wrap() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(MARGINS.0 - 1), Some(0));
    buf.insert_text(&text(MARGINS.1 - MARGINS.0));
    assert_eq!(buf.wrap_state(), WrapState::Settled, "one column short");
    buf.insert_text(&text(1));
    assert_eq!(buf.wrap_state(), WrapState::Pending);
    assert_consistent(&buf);
}

#[test]
fn a_print_that_fills_a_double_width_row_holds_a_pending_wrap() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.insert_text(&text(WIDTH / 2 - 1));
    assert_eq!(buf.wrap_state(), WrapState::Settled, "one column short");
    buf.insert_text(&text(1));
    assert_eq!(buf.wrap_state(), WrapState::Pending);
    assert_consistent(&buf);
}

#[test]
fn a_print_with_autowrap_off_holds_a_pending_wrap_on_the_last_column() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_wrap(Decawm::NoAutoWrap);
    buf.insert_text(&text(WIDTH + 4));
    assert_eq!(buf.cursor().pos.x, WIDTH);
    assert_eq!(buf.wrap_state(), WrapState::Pending);
    assert_consistent(&buf);
}

#[test]
fn a_print_that_wraps_leaves_the_next_line_settled() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(WIDTH + 1));
    assert_eq!(buf.cursor().pos.x, 1);
    assert_eq!(buf.wrap_state(), WrapState::Settled);
    assert_consistent(&buf);
}

#[test]
fn a_cursor_placed_after_the_right_margin_reads_as_pending_but_is_settled() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(RIGHT_PLUS_ONE), Some(ROW));
    assert_eq!(buf.cursor().pos.x, RIGHT_PLUS_ONE);
    assert!(
        buf.pending_wrap_column(buf.cursor().pos.y, RIGHT_PLUS_ONE)
            .is_some(),
        "the column alone reads as a pending wrap"
    );
    assert_eq!(buf.wrap_state(), WrapState::Settled);
    assert_consistent(&buf);
}

#[test]
fn a_settled_cursor_after_the_right_margin_stays_settled_through_a_vertical_move() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(MARGINS.0, MARGINS.1);
    buf.set_cursor_pos(Some(RIGHT_PLUS_ONE), Some(ROW));
    buf.handle_lf();
    assert_eq!(buf.cursor().pos.x, RIGHT_PLUS_ONE);
    assert_eq!(buf.wrap_state(), WrapState::Settled);
    assert_consistent(&buf);
}

#[test]
fn a_pending_wrap_on_a_double_width_row_is_dropped_on_the_normal_row_below() {
    // The wrap column of a double-width row is half the width, so the column
    // that is its wrap column is an ordinary one on the row below.
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.insert_text(&text(WIDTH / 2));
    assert_eq!(buf.wrap_state(), WrapState::Pending);
    buf.handle_lf();
    assert_eq!(buf.cursor().pos.x, WIDTH / 2);
    assert_eq!(buf.wrap_state(), WrapState::Settled);
    assert_consistent(&buf);
}

#[test]
fn changing_the_width_of_a_pending_row_drops_a_wrap_its_column_no_longer_reads_as() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.insert_text(&text(WIDTH / 2));
    assert_eq!(buf.wrap_state(), WrapState::Pending);
    buf.set_cursor_line_width(LineWidth::Normal);
    assert_eq!(buf.wrap_state(), WrapState::Settled);
    assert_consistent(&buf);
}

#[test]
fn scrolling_a_normal_row_under_a_pending_wrap_on_a_double_width_row_drops_the_wrap() {
    // The cursor stays where it is while the rows move, so the row under it
    // changes; its column is no longer the wrap column of a double-width row.
    for scroll in [Buffer::scroll_region_up_n, Buffer::scroll_region_down_n] {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        buf.set_cursor_pos(Some(0), Some(ROW));
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        buf.insert_text(&text(WIDTH / 2));
        assert_eq!(buf.wrap_state(), WrapState::Pending);
        scroll(&mut buf, 1);
        assert_eq!(buf.cursor().pos.x, WIDTH / 2);
        assert_eq!(buf.wrap_state(), WrapState::Settled);
        assert_consistent(&buf);
    }
}
