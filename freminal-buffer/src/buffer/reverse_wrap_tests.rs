// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: cursor-backward movement under reverse-wraparound (`?45`) and
//! extended reverse-wraparound (`?1045`, XTREVWRAP2), for a backspace and for
//! any count.
//!
//! With `?1045` a backspace at the left margin goes to the right margin of the
//! row above, and from the top margin row to the bottom margin row of the
//! scroll region. The cursor never enters scrollback. The mode works without
//! `?45` and needs DECAWM, as xterm's `CursorBack` has it.
//!
//! `?45` alone wraps only into a row that autowrap continued from the row
//! above (a soft-wrapped row), never from the top of the screen or the
//! region, and stops at the left margin otherwise. It needs DECAWM too.
//!
//! A pending wrap consumes one move when either mode is set. A count walks
//! rows in closed form, so a huge count costs the same as a small one.

use freminal_common::buffer_states::{
    modes::{
        decawm::Decawm, declrmm::Declrmm, reverse_wrap_around::ReverseWrapAround,
        xt_rev_wrap2::XtRevWrap2,
    },
    tchar::TChar,
};

use crate::{
    buffer::Buffer,
    row::{LineWidth, RowJoin},
};

const WIDTH: usize = 10;
const HEIGHT: usize = 5;

fn text(s: &str) -> Vec<TChar> {
    s.bytes().map(TChar::Ascii).collect()
}

/// A `WIDTH` x `HEIGHT` primary screen with `lines` numbered lines written, so
/// that scrollback exists above the window, and the cursor on the last row.
fn buffer_with_scrollback(lines: usize) -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(500);
    for i in 0..lines {
        buf.insert_text(&text(&format!("line{i:04}")));
        buf.handle_lf();
        buf.handle_cr();
    }
    assert!(buf.visible_window_start(0) > 0, "setup: scrollback exists");
    buf
}

/// The cursor's screen position `(x, y)`.
fn screen_pos(buf: &Buffer) -> (usize, usize) {
    let pos = buf.cursor_screen_pos();
    (pos.x, pos.y)
}

/// Backspace with `?1045` only (no `?45`).
fn back_ext(buf: &mut Buffer) {
    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Enabled);
}

/// Backspace with `?45` and `?1045` both set.
fn back_both(buf: &mut Buffer) {
    buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Enabled);
}

/// Backspace with `?45` only.
fn back_45(buf: &mut Buffer) {
    buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
}

fn go_to(buf: &mut Buffer, x: usize, screen_y: usize) {
    buf.set_cursor_pos(Some(x), Some(screen_y));
}

/// Move the cursor back by `n` with the given modes.
fn back_n(buf: &mut Buffer, n: usize, reverse_wrap: ReverseWrapAround, xt_rev_wrap2: XtRevWrap2) {
    buf.cursor_back(n, reverse_wrap, xt_rev_wrap2);
}

/// A young screen holding one logical line of 35 cells written by autowrap:
/// screen row 0 starts the line, rows 1 to 3 continue it, and row 3 holds the
/// last 5 cells. The cursor is at (5, 3).
fn soft_wrapped_screen() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(&"x".repeat(35)));
    assert_eq!(buf.rows[0].join, RowJoin::NewLogicalLine, "setup");
    for row in 1..=3 {
        assert_eq!(buf.rows[row].join, RowJoin::ContinueLogicalLine, "setup");
    }
    assert_eq!(screen_pos(&buf), (5, 3), "setup");
    buf
}

/// A young screen with a hard break inside the walk: row 0 is a line of 15
/// cells (rows 0 and 1), then a line of 25 cells starts on row 2 (rows 2 to 4).
/// The cursor is at (5, 4).
fn two_lines_screen() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(&"a".repeat(15)));
    buf.handle_cr();
    buf.handle_lf();
    buf.insert_text(&text(&"b".repeat(25)));
    assert_eq!(buf.rows[2].join, RowJoin::NewLogicalLine, "setup");
    assert_eq!(buf.rows[3].join, RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(buf.rows[4].join, RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(screen_pos(&buf), (5, 4), "setup");
    buf
}

/// The cursor is on a retained row of the live window and a write lands there.
#[track_caller]
fn assert_write_lands_on_screen(buf: &mut Buffer) {
    let start = buf.visible_window_start(0);
    let pos = buf.cursor().pos;
    let (x, y) = (pos.x, pos.y);
    assert!(y >= start, "cursor row {y} is in scrollback");
    assert!(!buf.rows[y].is_evicted(), "cursor row {y} is compressed");
    buf.insert_text(&[TChar::Ascii(b'Z')]);
    assert_eq!(
        buf.rows[y].cells().get(x).map(|cell| *cell.tchar()),
        Some(TChar::Ascii(b'Z')),
        "the write landed on the cursor's cell"
    );
}

// ── the top-left of the screen ───────────────────────────────────────────────

#[test]
fn at_the_top_left_of_the_screen_it_wraps_to_the_bottom_right_not_into_scrollback() {
    let mut buf = buffer_with_scrollback(30);
    let len = buf.rows.len();
    let start = buf.visible_window_start(0);
    go_to(&mut buf, 0, 0);

    back_both(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
    assert_eq!(buf.visible_window_start(0), start, "nothing scrolled");
    assert_eq!(buf.rows.len(), len, "no row was added");
    assert_write_lands_on_screen(&mut buf);
}

#[test]
fn extended_reverse_wrap_does_not_need_mode_45() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 0);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
}

#[test]
fn at_the_top_left_over_compressed_scrollback_a_write_lands_on_screen() {
    let mut buf = buffer_with_scrollback(60);
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let scrollback = buf.visible_window_start(0);
    assert!(buf.compress_scrollback_block(0, scrollback), "setup");
    assert!(buf.rows[scrollback - 1].is_evicted(), "setup: compressed");
    go_to(&mut buf, 0, 0);

    back_both(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
    assert_write_lands_on_screen(&mut buf);
}

#[test]
fn repeated_backspaces_walk_up_and_around_the_screen() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 1, 0);

    back_both(&mut buf);
    assert_eq!(screen_pos(&buf), (0, 0));
    back_both(&mut buf);
    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1), "around the top");
    back_both(&mut buf);
    assert_eq!(screen_pos(&buf), (WIDTH - 2, HEIGHT - 1));
}

#[test]
fn mid_screen_it_wraps_to_the_right_margin_of_the_row_above() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 3);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2));
}

#[test]
fn a_young_primary_screen_gets_the_rows_it_wraps_to() {
    // No row below the first exists yet.
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    assert!(buf.rows.len() < HEIGHT, "setup: a young buffer");

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
    assert!(buf.cursor().pos.y < buf.rows.len(), "the row exists");
    assert_write_lands_on_screen(&mut buf);
}

#[test]
fn on_the_alternate_screen_it_wraps_to_the_bottom_right() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.enter_fresh_alternate();
    go_to(&mut buf, 0, 0);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
    assert_eq!(buf.rows.len(), HEIGHT);
}

// ── scroll region (DECSTBM) ──────────────────────────────────────────────────

#[test]
fn on_the_region_top_it_wraps_to_the_region_bottom_right() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(2, 4); // screen rows 1..=3
    go_to(&mut buf, 0, 1);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 3));
    assert_write_lands_on_screen(&mut buf);
}

#[test]
fn inside_the_region_it_wraps_to_the_row_above() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(2, 4);
    go_to(&mut buf, 0, 2);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 1));
}

#[test]
fn below_the_region_it_wraps_to_the_row_above_even_inside_the_region() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(2, 3); // screen rows 1..=2
    go_to(&mut buf, 0, 4);

    back_ext(&mut buf);

    assert_eq!(
        screen_pos(&buf),
        (WIDTH - 1, 3),
        "one row up, not the region"
    );
}

#[test]
fn above_the_region_on_the_top_screen_row_it_stays_put() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(3, 5); // screen rows 2..=4
    go_to(&mut buf, 0, 0);
    let before = buf.cursor().pos;

    back_ext(&mut buf);

    assert_eq!(
        buf.cursor().pos,
        before,
        "nowhere to wrap to, never scrollback"
    );
}

#[test]
fn above_the_region_below_the_top_screen_row_it_wraps_one_row_up() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(4, 5); // screen rows 3..=4
    go_to(&mut buf, 0, 2);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 1));
}

// ── left and right margins (DECLRMM) ─────────────────────────────────────────

/// DECLRMM on with margins at columns 2..=7 (0-based).
fn with_margins(buf: &mut Buffer) {
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8);
}

#[test]
fn at_the_left_margin_it_wraps_to_the_right_margin_of_the_row_above() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 2, 3);

    back_ext(&mut buf);

    assert_eq!(
        screen_pos(&buf),
        (7, 2),
        "the right margin, not the last column"
    );
}

#[test]
fn at_the_left_margin_of_the_top_row_it_wraps_to_the_bottom_right_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 2, 0);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (7, HEIGHT - 1));
}

#[test]
fn right_of_the_left_margin_it_moves_one_column_left() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 3, 0);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (2, 0));
}

#[test]
fn left_of_the_left_margin_it_walks_to_column_zero_then_wraps_to_the_right_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 1, 2);

    back_ext(&mut buf);
    assert_eq!(screen_pos(&buf), (0, 2), "the margin does not hold it back");
    back_ext(&mut buf);
    assert_eq!(
        screen_pos(&buf),
        (7, 1),
        "then the right margin of the row above"
    );
}

// ── pending wrap ─────────────────────────────────────────────────────────────

#[test]
fn from_pending_wrap_it_only_clears_the_pending_wrap() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 2);
    buf.insert_text(&text("abcdefghij"));
    assert_eq!(buf.cursor().pos.x, WIDTH, "setup: pending wrap");

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2), "stays on the last column");
}

#[test]
fn from_pending_wrap_at_the_right_margin_it_stays_on_the_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 2, 2);
    buf.insert_text(&text("abcdef"));
    assert_eq!(buf.cursor().pos.x, 8, "setup: pending wrap past the margin");

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (7, 2));
}

#[test]
fn from_pending_wrap_the_next_backspace_moves_left() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 2);
    buf.insert_text(&text("abcdefghij"));

    back_ext(&mut buf);
    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 2, 2));
}

// ── the modes it depends on, and the ones it leaves alone ────────────────────

#[test]
fn without_autowrap_extended_reverse_wrap_does_nothing() {
    let mut buf = buffer_with_scrollback(30);
    buf.wrap_enabled = Decawm::NoAutoWrap;
    go_to(&mut buf, 0, 0);
    let before = buf.cursor().pos;

    back_ext(&mut buf);

    assert_eq!(buf.cursor().pos, before);
}

#[test]
fn without_autowrap_extended_reverse_wrap_does_not_wrap_mid_screen() {
    let mut buf = buffer_with_scrollback(30);
    buf.wrap_enabled = Decawm::NoAutoWrap;
    go_to(&mut buf, 0, 3);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (0, 3));
}

#[test]
fn mode_45_alone_stays_put_at_the_top_left_of_the_screen() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 0);
    let before = buf.cursor().pos;

    back_45(&mut buf);

    assert_eq!(buf.cursor().pos, before, "mode 45 never enters scrollback");
}

#[test]
fn mode_45_alone_wraps_to_the_row_above_mid_screen_when_it_is_soft_wrapped() {
    // xterm's `CursorBack` lets mode 45 wrap only onto a row that autowrap
    // continued from the row above; the rows of `buffer_with_scrollback` are
    // hard-broken, so the wrapped row is written by autowrap here.
    let mut buf = soft_wrapped_screen();
    go_to(&mut buf, 0, 2);

    back_45(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 1));
}

#[test]
fn mode_45_alone_does_not_wrap_into_a_hard_broken_row() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 3);

    back_45(&mut buf);

    assert_eq!(screen_pos(&buf), (0, 3), "the row above is a separate line");
}

#[test]
fn with_both_modes_off_nothing_wraps() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 3);

    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);

    assert_eq!(screen_pos(&buf), (0, 3));
}

// ── DECAWM gates both modes ──────────────────────────────────────────────────

#[test]
fn without_autowrap_mode_45_does_nothing_at_the_left_edge() {
    let mut buf = soft_wrapped_screen();
    buf.wrap_enabled = Decawm::NoAutoWrap;
    go_to(&mut buf, 0, 2);

    back_n(
        &mut buf,
        1,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (0, 2));

    back_n(
        &mut buf,
        25,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (0, 2));
}

#[test]
fn without_autowrap_both_modes_together_do_nothing_at_the_left_edge() {
    let mut buf = soft_wrapped_screen();
    buf.wrap_enabled = Decawm::NoAutoWrap;
    go_to(&mut buf, 0, 2);

    back_n(
        &mut buf,
        25,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Enabled,
    );

    assert_eq!(screen_pos(&buf), (0, 2));
}

#[test]
fn without_autowrap_a_count_still_moves_left_within_the_row() {
    let mut buf = soft_wrapped_screen();
    buf.wrap_enabled = Decawm::NoAutoWrap;
    go_to(&mut buf, 6, 2);

    back_n(
        &mut buf,
        100,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Enabled,
    );

    assert_eq!(screen_pos(&buf), (0, 2));
}

// ── mode 45 alone ────────────────────────────────────────────────────────────

#[test]
fn mode_45_stops_at_the_left_margin_of_a_hard_broken_row_for_any_count() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 2, 3);

    back_n(
        &mut buf,
        5,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );

    assert_eq!(
        screen_pos(&buf),
        (0, 3),
        "two moves reach column 0, then stop"
    );
}

#[test]
fn mode_45_wraps_into_a_soft_wrapped_row_and_lands_on_the_last_column() {
    let mut buf = soft_wrapped_screen();
    go_to(&mut buf, 1, 2);

    back_n(
        &mut buf,
        2,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 1));
}

#[test]
fn mode_45_count_walks_several_soft_wrapped_rows() {
    // From (5, 3): 5 moves reach column 0, then each wrap costs 1 move and
    // each further row 9 more. 26 moves = 5 + 3 * 10 - 9: column 9 of row 0.
    let mut buf = soft_wrapped_screen();
    back_n(
        &mut buf,
        26,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (WIDTH - 1, 0));

    // 35 moves reach column 0 of row 0, the start of the logical line.
    let mut buf = soft_wrapped_screen();
    back_n(
        &mut buf,
        35,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (0, 0));

    // One more would leave the line (and the screen): it stays.
    let mut buf = soft_wrapped_screen();
    back_n(
        &mut buf,
        36,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (0, 0));
}

#[test]
fn mode_45_count_stops_at_the_hard_break_that_starts_the_logical_line() {
    // Rows 3 and 4 continue the line that starts on row 2; row 1 belongs to
    // the line above, so the walk ends at column 0 of row 2.
    let mut buf = two_lines_screen();

    back_n(
        &mut buf,
        1000,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (0, 2));
}

#[test]
fn mode_45_never_enters_scrollback_even_when_the_row_above_is_soft_wrapped() {
    // 80 cells written by autowrap fill 8 rows: the top 3 are scrollback and
    // the first screen row continues the line from the last scrollback row.
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(500);
    buf.insert_text(&text(&"x".repeat(80)));
    let start = buf.visible_window_start(0);
    assert_eq!(start, 3, "setup: scrollback exists");
    assert_eq!(buf.rows[start].join, RowJoin::ContinueLogicalLine, "setup");
    go_to(&mut buf, 0, 0);
    let before = buf.cursor().pos;

    back_n(
        &mut buf,
        1,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(buf.cursor().pos, before);

    back_n(
        &mut buf,
        100,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(buf.cursor().pos, before);
}

#[test]
fn mode_45_does_not_cycle_from_the_top_of_the_scroll_region() {
    // Only mode 1045 jumps from the region's top row to its bottom row.
    let mut buf = soft_wrapped_screen();
    buf.set_scroll_region(2, 4); // screen rows 1..=3
    go_to(&mut buf, 0, 1);

    back_n(
        &mut buf,
        1,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 0), "one row up, as usual");
}

#[test]
fn mode_45_with_left_and_right_margins_wraps_to_the_right_margin() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    with_margins(&mut buf); // columns 2..=7
    go_to(&mut buf, 2, 0);
    buf.insert_text(&text(&"x".repeat(14))); // 6 + 6 + 2 cells
    assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(buf.rows[2].join, RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(screen_pos(&buf), (4, 2), "setup");

    // 2 moves reach the margin, the third wraps onto its right margin.
    back_n(
        &mut buf,
        3,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (7, 1));
}

#[test]
fn mode_45_with_left_and_right_margins_stops_at_the_left_margin_of_the_first_row() {
    let build = || {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        with_margins(&mut buf);
        go_to(&mut buf, 2, 0);
        buf.insert_text(&text(&"x".repeat(14)));
        buf
    };

    // From (4, 2): 2 + 1 + 5 moves reach the margin of row 1.
    let mut buf = build();
    back_n(
        &mut buf,
        8,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (2, 1));

    // 14 moves reach the margin of row 0, the start of the line.
    let mut buf = build();
    back_n(
        &mut buf,
        14,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (2, 0));

    // More stay there: the margin, not column 0.
    let mut buf = build();
    back_n(
        &mut buf,
        100,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (2, 0));
}

// ── a double-width target row ────────────────────────────────────────────────

#[test]
fn mode_45_onto_a_double_width_row_lands_on_the_full_right_margin() {
    let mut buf = soft_wrapped_screen();
    buf.rows[1].line_width = LineWidth::DoubleWidth;
    go_to(&mut buf, 0, 2);

    back_n(
        &mut buf,
        1,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 1), "not the halved width");
}

#[test]
fn extended_reverse_wrap_onto_a_double_width_row_lands_on_the_full_right_margin() {
    let mut buf = buffer_with_scrollback(30);
    let target = buf.visible_window_start(0) + 2;
    buf.rows[target].line_width = LineWidth::DoubleHeightTop;
    go_to(&mut buf, 0, 3);

    back_n(
        &mut buf,
        1,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Enabled,
    );

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2), "not the halved width");
}

#[test]
fn extended_reverse_wrap_onto_a_double_width_row_keeps_counting_from_the_full_margin() {
    let mut buf = buffer_with_scrollback(30);
    let target = buf.visible_window_start(0) + 2;
    buf.rows[target].line_width = LineWidth::DoubleWidth;
    go_to(&mut buf, 0, 3);

    // The wrap costs 1 move and lands on column 9; 3 more reach column 6.
    back_n(
        &mut buf,
        4,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Enabled,
    );

    assert_eq!(screen_pos(&buf), (6, 2));
}

// ── a cursor past the edge of a double-width row ─────────────────────────────

/// A screen whose screen row 2 is double-width, with the cursor at the left
/// margin of screen row 3 so that a backward wrap lands on the double-width
/// row's full right margin (`WIDTH - 1`, past its halved wrap column).
fn double_width_row_above() -> Buffer {
    let mut buf = buffer_with_scrollback(30);
    let target = buf.visible_window_start(0) + 2;
    buf.rows[target].line_width = LineWidth::DoubleWidth;
    go_to(&mut buf, 0, 3);
    buf
}

#[test]
fn extended_reverse_wrap_onto_a_double_width_row_then_back_again_moves_one_column() {
    let mut buf = double_width_row_above();

    back_ext(&mut buf);
    assert_eq!(
        screen_pos(&buf),
        (WIDTH - 1, 2),
        "setup: landed on the margin"
    );
    back_ext(&mut buf);

    assert_eq!(
        screen_pos(&buf),
        (WIDTH - 2, 2),
        "not the middle of the row"
    );
}

#[test]
fn mode_45_onto_a_double_width_row_then_back_again_moves_one_column() {
    let mut buf = soft_wrapped_screen();
    buf.rows[1].line_width = LineWidth::DoubleWidth;
    go_to(&mut buf, 0, 2);

    back_45(&mut buf);
    assert_eq!(
        screen_pos(&buf),
        (WIDTH - 1, 1),
        "setup: landed on the margin"
    );
    back_45(&mut buf);

    assert_eq!(
        screen_pos(&buf),
        (WIDTH - 2, 1),
        "not the middle of the row"
    );
}

#[test]
fn both_modes_onto_a_double_width_row_then_back_again_moves_one_column() {
    let mut buf = double_width_row_above();

    back_both(&mut buf);
    back_both(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 2, 2));
}

#[test]
fn without_modes_a_cursor_past_a_double_width_rows_edge_moves_one_column() {
    let mut buf = double_width_row_above();
    go_to(&mut buf, WIDTH - 1, 2);
    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2), "setup");

    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);

    assert_eq!(screen_pos(&buf), (WIDTH - 2, 2), "not edge - 2");
}

#[test]
fn a_pending_wrap_on_a_double_width_row_is_still_a_pending_wrap() {
    let mut buf = double_width_row_above();
    go_to(&mut buf, 0, 2);
    buf.insert_text(&text("abcde"));
    assert_eq!(
        screen_pos(&buf),
        (WIDTH / 2, 2),
        "setup: pending at the halved edge"
    );

    back_ext(&mut buf);

    assert_eq!(
        screen_pos(&buf),
        (WIDTH / 2 - 1, 2),
        "only the wrap is cleared"
    );
}

#[test]
fn a_saved_cursor_past_a_double_width_rows_edge_is_restored_unchanged() {
    let mut buf = double_width_row_above();
    go_to(&mut buf, WIDTH - 1, 2);

    buf.save_cursor();
    go_to(&mut buf, 0, 0);
    buf.restore_cursor();

    assert_eq!(
        screen_pos(&buf),
        (WIDTH - 1, 2),
        "not turned into a pending wrap"
    );
}

// ── pending wrap ─────────────────────────────────────────────────────────────

/// A screen whose row 2 is filled to the last column, leaving the cursor in
/// the pending-wrap state.
fn pending_wrap_screen() -> Buffer {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 2);
    buf.insert_text(&text("abcdefghij"));
    assert_eq!(buf.cursor().pos.x, WIDTH, "setup: pending wrap");
    buf
}

#[test]
fn mode_45_from_pending_wrap_only_clears_the_pending_wrap() {
    let mut buf = pending_wrap_screen();

    buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2));
}

#[test]
fn extended_mode_from_pending_wrap_only_clears_the_pending_wrap() {
    let mut buf = pending_wrap_screen();

    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Enabled);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2));
}

#[test]
fn without_either_mode_pending_wrap_moves_left_from_the_last_column() {
    let mut buf = pending_wrap_screen();

    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);

    assert_eq!(screen_pos(&buf), (WIDTH - 2, 2));
}

#[test]
fn without_either_mode_a_count_from_pending_wrap_counts_from_the_last_column() {
    let mut buf = pending_wrap_screen();

    back_n(
        &mut buf,
        3,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (WIDTH - 1 - 3, 2));
}

#[test]
fn with_a_mode_set_a_count_from_pending_wrap_spends_one_move_on_the_wrap() {
    let mut buf = pending_wrap_screen();
    back_n(
        &mut buf,
        3,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );
    assert_eq!(screen_pos(&buf), (WIDTH - 3, 2), "1 clears, 2 move");

    let mut buf = pending_wrap_screen();
    back_n(
        &mut buf,
        3,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Enabled,
    );
    assert_eq!(screen_pos(&buf), (WIDTH - 3, 2), "1 clears, 2 move");
}

#[test]
fn extended_mode_count_from_pending_wrap_continues_onto_the_row_above() {
    let mut buf = pending_wrap_screen();

    // 1 clears the pending wrap, 9 reach column 0, 1 wraps onto column 9 of
    // row 1 and 1 more reaches column 8.
    back_n(
        &mut buf,
        12,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Enabled,
    );

    assert_eq!(screen_pos(&buf), (WIDTH - 2, 1));
}

#[test]
fn mode_45_count_from_pending_wrap_stops_at_a_hard_broken_row() {
    let mut buf = pending_wrap_screen();

    back_n(
        &mut buf,
        12,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (0, 2));
}

#[test]
fn a_zero_count_only_clears_a_pending_wrap() {
    let mut buf = pending_wrap_screen();
    back_n(
        &mut buf,
        0,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Enabled,
    );
    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2));

    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 4, 2);
    back_n(
        &mut buf,
        0,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Enabled,
    );
    assert_eq!(screen_pos(&buf), (4, 2), "nothing to clear");
}

// ── left and right margins, no modes ─────────────────────────────────────────

#[test]
fn backspace_at_the_left_margin_stops_at_the_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 2, 3);

    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);

    assert_eq!(screen_pos(&buf), (2, 3));
}

#[test]
fn a_count_without_modes_stops_at_the_left_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 5, 3);

    back_n(
        &mut buf,
        10,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (2, 3));
}

#[test]
fn a_cursor_left_of_the_margin_goes_back_to_column_zero_not_past_it() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 1, 3);

    back_n(
        &mut buf,
        10,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (0, 3));
}

#[test]
fn extended_mode_count_from_left_of_the_margin_wraps_to_the_right_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 1, 3);

    // 1 move reaches column 0 (the margin does not hold it back), the second
    // wraps onto the right margin (column 7) and 1 more reaches column 6.
    back_n(
        &mut buf,
        3,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Enabled,
    );

    assert_eq!(screen_pos(&buf), (6, 2));
}

// ── extended mode with a count ───────────────────────────────────────────────

#[test]
fn extended_mode_count_cycles_through_the_scroll_region() {
    // Region rows 1..=3. Starting at (0, 2), the n-th move wraps for n = 1,
    // 11, 21, ...: rows 1 (top), 3 (bottom), 2, 1, ... each landing on column 9.
    let region = |n: usize| {
        let mut buf = buffer_with_scrollback(30);
        buf.set_scroll_region(2, 4);
        go_to(&mut buf, 0, 2);
        back_n(
            &mut buf,
            n,
            ReverseWrapAround::DontWrap,
            XtRevWrap2::Enabled,
        );
        screen_pos(&buf)
    };

    assert_eq!(region(1), (9, 1));
    assert_eq!(region(10), (0, 1));
    assert_eq!(region(11), (9, 3), "top to bottom");
    assert_eq!(region(21), (9, 2));
    assert_eq!(region(31), (9, 1), "a full cycle");
    assert_eq!(region(35), (5, 1));
}

#[test]
fn extended_mode_count_from_below_the_region_walks_up_into_it_then_cycles() {
    // Region rows 1..=3, cursor on row 4 below it.
    let below = |n: usize| {
        let mut buf = buffer_with_scrollback(30);
        buf.set_scroll_region(2, 4);
        go_to(&mut buf, 0, 4);
        back_n(
            &mut buf,
            n,
            ReverseWrapAround::DontWrap,
            XtRevWrap2::Enabled,
        );
        screen_pos(&buf)
    };

    assert_eq!(below(1), (9, 3));
    assert_eq!(below(11), (9, 2));
    assert_eq!(below(21), (9, 1));
    assert_eq!(below(31), (9, 3), "from the region top to its bottom");
}

#[test]
fn extended_mode_count_from_above_the_region_stops_at_the_top_screen_row() {
    // Region rows 2..=4, cursor on row 1 above it: row 0 is the last row to
    // go to, and above the region there is no row past it.
    let above = |n: usize| {
        let mut buf = buffer_with_scrollback(30);
        buf.set_scroll_region(3, 5);
        go_to(&mut buf, 0, 1);
        back_n(
            &mut buf,
            n,
            ReverseWrapAround::DontWrap,
            XtRevWrap2::Enabled,
        );
        screen_pos(&buf)
    };

    assert_eq!(above(1), (9, 0));
    assert_eq!(above(5), (5, 0));
    assert_eq!(above(10), (0, 0));
    assert_eq!(above(11), (0, 0), "no row above, so the left margin");
    assert_eq!(above(100), (0, 0));
}

#[test]
fn a_huge_count_with_extended_mode_in_a_region_is_instant_and_periodic() {
    // The result repeats every 30 moves here (10 columns x 3 region rows), so
    // two counts 30 apart must agree, and the cursor stays inside the region.
    let huge = |n: usize| {
        let mut buf = buffer_with_scrollback(30);
        buf.set_scroll_region(2, 4); // rows 1..=3
        go_to(&mut buf, 3, 2);
        back_n(
            &mut buf,
            n,
            ReverseWrapAround::DontWrap,
            XtRevWrap2::Enabled,
        );
        screen_pos(&buf)
    };

    let max = huge(usize::MAX);
    assert_eq!(max, huge(usize::MAX - 30));
    assert!((1..=3).contains(&max.1), "inside the region: {max:?}");
    assert!(max.0 < WIDTH);

    // n = 4 + 30 q: 3 moves reach column 0, the 4th wraps (r = 1 + 30 q), so
    // the wrap count is 3 q + 1 and the column is 9. The first wrap leaves
    // row 2 for row 1, the region top; 3 q further wraps cycle back to it.
    let n = 4 + 30 * ((usize::MAX - 4) / 30);
    assert_eq!(huge(n), (9, 1));
}

#[test]
fn a_huge_count_with_mode_45_stops_at_the_start_of_the_logical_line() {
    let mut buf = soft_wrapped_screen();

    back_n(
        &mut buf,
        usize::MAX,
        ReverseWrapAround::WrapAround,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (0, 0));
}

#[test]
fn a_huge_count_without_modes_stops_at_the_left_edge() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 7, 2);

    back_n(
        &mut buf,
        usize::MAX,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (0, 2));
}

// ── a cursor right of the right margin ───────────────────────────────────────

#[test]
fn right_of_the_right_margin_without_modes_a_small_count_moves_by_the_count() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf); // columns 2..=7
    go_to(&mut buf, 9, 3);
    assert_ne!(buf.cursor().pos.x, WIDTH, "setup: not a pending wrap");

    back_n(
        &mut buf,
        2,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (7, 3));
}

#[test]
fn right_of_the_right_margin_without_modes_a_large_count_stops_at_the_left_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 9, 3);

    back_n(
        &mut buf,
        100,
        ReverseWrapAround::DontWrap,
        XtRevWrap2::Disabled,
    );

    assert_eq!(screen_pos(&buf), (2, 3), "the margin, not column 0");
}

/// DECLRMM on with margins at columns 2..=7 and a pending wrap at the screen
/// edge, which only the margins coming back after a write made without them
/// (VT52 mode turns DECLRMM off and its exit restores it) produces here. With
/// the margins in force, a write that starts right of them reaches the screen
/// edge as well, as xterm's does.
fn pending_wrap_right_of_the_margins() -> Buffer {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    buf.set_declrmm(Declrmm::Disabled);
    go_to(&mut buf, WIDTH - 2, 3);
    buf.insert_text(&text("ab"));
    assert_eq!(
        buf.cursor().pos.x,
        WIDTH,
        "setup: pending wrap at the screen edge"
    );
    buf.set_declrmm(Declrmm::Enabled);
    buf.restore_left_right_margins(2, 7);
    assert_eq!(buf.left_right_margins(), (2, 7), "setup");
    buf
}

/// A cursor right of the right margin has no right margin until the text wraps
/// (xterm `dotext`), so a write reaches the screen edge; the next character
/// wraps to the left margin (xterm `WrapLine`).
#[test]
fn writing_right_of_the_right_margin_runs_to_the_screen_edge_then_wraps_to_the_left_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf); // columns 2..=7
    go_to(&mut buf, WIDTH - 1, 3);

    buf.insert_text(&text("a"));
    assert_eq!(
        buf.cursor().pos.x,
        WIDTH,
        "the write reached the screen edge"
    );

    buf.insert_text(&text("b"));
    assert_eq!(
        screen_pos(&buf),
        (3, 4),
        "after the left margin, one row down"
    );
    let row = &buf.visible_rows(0)[4];
    assert_eq!(row.cells()[2].tchar(), &TChar::Ascii(b'b'));
}

#[test]
fn right_of_the_margins_a_pending_wrap_at_the_screen_edge_moves_left_from_the_last_column() {
    let mut buf = pending_wrap_right_of_the_margins();

    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);

    assert_eq!(screen_pos(&buf), (WIDTH - 2, 3));
}

#[test]
fn right_of_the_margins_a_pending_wrap_at_the_screen_edge_is_only_cleared_by_a_mode() {
    let mut buf = pending_wrap_right_of_the_margins();

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 3));
}
