// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A whole-row scroll of a region leaves the region's outer edges alone.
//!
//! xterm stores the "this line wrapped" flag on the line that wraps, so a
//! scroll of a region moves the flag with the rows it moves and leaves the
//! line above the region untouched. freminal stores the wrap on the
//! continuation row (`RowJoin::ContinueLogicalLine` on row `r` means row
//! `r - 1` is flagged), so the row landing in the region's top slot must keep
//! the join the slot had before the scroll: its predecessor, the row above the
//! region, did not change. Otherwise a row whose predecessor was discarded
//! claims to continue a row outside the region, and reflow, `?45` and URL
//! grouping all follow that claim out of the region.
//!
//! A scroll down is the mirror: the blank row inserted in the top slot keeps
//! the slot's join, and the row pushed down follows a blank row, so it starts a
//! new logical line.

use freminal_common::buffer_states::{
    modes::{reverse_wrap_around::ReverseWrapAround, xt_rev_wrap2::XtRevWrap2},
    tchar::TChar,
};

use crate::{
    buffer::Buffer,
    row::{RowJoin, RowOrigin},
};

const WIDTH: usize = 5;
const HEIGHT: usize = 5;

fn text(s: &str) -> Vec<TChar> {
    s.bytes().map(TChar::Ascii).collect()
}

fn row_text(buf: &Buffer, index: usize) -> String {
    buf.rows()[index]
        .cells()
        .iter()
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect::<String>()
        .trim_end()
        .to_owned()
}

fn all_rows(buf: &Buffer) -> Vec<String> {
    (0..buf.rows().len()).map(|i| row_text(buf, i)).collect()
}

#[track_caller]
fn assert_new_logical_line(buf: &Buffer, row: usize) {
    assert_eq!(
        buf.rows()[row].join,
        RowJoin::NewLogicalLine,
        "row {row} ({:?}) should start a logical line",
        row_text(buf, row)
    );
}

#[track_caller]
fn assert_continuation(buf: &Buffer, row: usize) {
    assert_eq!(
        buf.rows()[row].join,
        RowJoin::ContinueLogicalLine,
        "row {row} ({:?}) should continue the line above",
        row_text(buf, row)
    );
    assert_eq!(buf.rows()[row].origin, RowOrigin::SoftWrap);
}

fn back_45(buf: &mut Buffer) {
    buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
}

/// A reflow must not join `header` with the row it was never wrapped onto.
#[track_caller]
fn assert_not_joined_with(buf: &Buffer, header: &str, body: &str) {
    let rows = all_rows(buf);
    assert!(
        !rows.iter().any(|r| r.contains(header) && r.contains(body)),
        "{header:?} was joined with {body:?}: {rows:?}"
    );
    assert!(
        rows.iter().any(|r| r.contains(body)),
        "{body:?} is missing: {rows:?}"
    );
}

/// Three screen rows 1..=3 as the region, a header on row 0, and the cursor
/// on the region's bottom row. Thirteen cells wrapped there leave
/// `abcde` / `fghij` (continuation) / `klm` (continuation) in the region.
fn wrapped_region(buf: &mut Buffer) {
    buf.insert_text(&text("hdr"));
    buf.set_scroll_region(2, 4);
    assert_eq!(buf.scroll_region(), (1, 3), "setup");
    buf.set_cursor_pos(Some(0), Some(3));
    buf.insert_text(&text("abcdefghijklm"));
    assert_eq!(row_text(buf, 1), "abcde", "setup");
    assert_continuation(buf, 2);
    assert_continuation(buf, 3);
}

// ── primary screen, top margin above row 0 ───────────────────────────────────

#[test]
fn primary_line_feed_makes_the_row_in_the_top_slot_a_new_logical_line() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    wrapped_region(&mut buf);

    buf.handle_lf();

    assert_eq!(row_text(&buf, 1), "fghij", "the region scrolled");
    assert_new_logical_line(&buf, 1);
    assert_continuation(&buf, 2);
    assert_new_logical_line(&buf, 3);
    assert_new_logical_line(&buf, 0);
    buf.debug_assert_invariants();
}

#[test]
fn primary_mode_45_backspace_from_the_region_top_stays_in_the_region() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    wrapped_region(&mut buf);
    buf.handle_lf();
    buf.set_cursor_pos(Some(0), Some(1));

    back_45(&mut buf);

    let pos = buf.cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (0, 1), "the cursor left the region");
}

#[test]
fn primary_widening_does_not_join_the_region_top_with_the_row_above() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    wrapped_region(&mut buf);
    buf.handle_lf();

    buf.set_size(2 * WIDTH, HEIGHT, 0);

    assert_not_joined_with(&buf, "hdr", "fghij");
    buf.debug_assert_invariants();
}

// ── primary screen, top margin 0 ─────────────────────────────────────────────

/// A primary screen with scrollback and a region on screen rows 0..=2 (the
/// bottom margin leaves two rows below it), the cursor on the region's bottom
/// row, thirteen cells wrapped there. Returns the buffer-row index of the
/// region's top slot.
fn scrolled_primary_with_top_margin_zero() -> (Buffer, usize) {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    for _ in 0..8 {
        buf.insert_text(&text("ln"));
        buf.handle_cr();
        buf.handle_lf();
    }
    assert!(buf.rows().len() > HEIGHT, "setup: there is scrollback");
    buf.set_scroll_region(1, 3);
    assert_eq!(buf.scroll_region(), (0, 2), "setup");
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text("abcdefghijklm"));
    let top = buf.rows().len() - HEIGHT;
    assert_eq!(row_text(&buf, top), "abcde", "setup");
    assert_continuation(&buf, top + 1);
    assert_continuation(&buf, top + 2);
    (buf, top)
}

#[test]
fn primary_top_margin_zero_saves_the_top_row_and_keeps_the_wrapped_line_joined() {
    let (mut buf, top) = scrolled_primary_with_top_margin_zero();
    let rows_before = buf.rows().len();
    assert_eq!(row_text(&buf, top - 1), "ln", "setup");

    buf.handle_lf();

    assert_eq!(
        buf.rows().len(),
        rows_before + 1,
        "the top row goes into the scrollback"
    );
    assert_eq!(
        row_text(&buf, top - 1),
        "ln",
        "older scrollback is untouched"
    );
    assert_eq!(
        row_text(&buf, top),
        "abcde",
        "the top row is the newest scrollback line"
    );
    assert_new_logical_line(&buf, top);
    assert_eq!(row_text(&buf, top + 1), "fghij", "the region scrolled");
    assert_continuation(&buf, top + 1);
    buf.debug_assert_invariants();
}

#[test]
fn primary_top_margin_zero_widening_does_not_join_with_the_last_scrollback_row() {
    let (mut buf, _) = scrolled_primary_with_top_margin_zero();
    buf.handle_lf();

    buf.set_size(2 * WIDTH, HEIGHT, 0);

    assert_not_joined_with(&buf, "ln", "fghij");
    buf.debug_assert_invariants();
}

// ── alternate screen ─────────────────────────────────────────────────────────

fn alternate_wrapped_region() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.switch_to_alternate();
    wrapped_region(&mut buf);
    buf
}

#[test]
fn alternate_line_feed_makes_the_row_in_the_top_slot_a_new_logical_line() {
    let mut buf = alternate_wrapped_region();

    buf.handle_lf();

    assert_eq!(row_text(&buf, 1), "fghij", "the region scrolled");
    assert_new_logical_line(&buf, 1);
    assert_continuation(&buf, 2);
    assert_new_logical_line(&buf, 3);
    buf.debug_assert_invariants();
}

#[test]
fn alternate_mode_45_backspace_from_the_region_top_stays_in_the_region() {
    let mut buf = alternate_wrapped_region();
    buf.handle_lf();
    buf.set_cursor_pos(Some(0), Some(1));

    back_45(&mut buf);

    let pos = buf.cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (0, 1), "the cursor left the region");
}

// ── SU ───────────────────────────────────────────────────────────────────────

#[test]
fn scroll_up_makes_the_row_in_the_top_slot_a_new_logical_line() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    wrapped_region(&mut buf);

    buf.scroll_region_up_n(1);

    assert_eq!(row_text(&buf, 1), "fghij");
    assert_new_logical_line(&buf, 1);
    assert_continuation(&buf, 2);
    assert_new_logical_line(&buf, 3);
    buf.debug_assert_invariants();
}

#[test]
fn scroll_up_by_two_makes_the_row_in_the_top_slot_a_new_logical_line() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    wrapped_region(&mut buf);

    buf.scroll_region_up_n(2);

    assert_eq!(row_text(&buf, 1), "klm");
    assert_new_logical_line(&buf, 1);
    assert_new_logical_line(&buf, 2);
    assert_new_logical_line(&buf, 3);
    buf.debug_assert_invariants();
}

// ── a line that straddles the region top ─────────────────────────────────────

/// Six rows, the region on screen rows 1..=4. Row 0 (outside) wraps onto row 1
/// (the region's top slot), and a second wrapped pair sits on rows 2 and 3.
///
/// ```text
/// 0  abcde   new line       (outside the region)
/// 1  fghi    continuation   (top slot: continues row 0)
/// 2  wxyz1   new line
/// 3  234     continuation
/// 4          new line
/// 5          new line       (outside the region)
/// ```
fn straddling_region() -> Buffer {
    let mut buf = Buffer::new(WIDTH, 6);
    buf.set_scroll_region(2, 5);
    assert_eq!(buf.scroll_region(), (1, 4), "setup");
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&text("abcdefghi"));
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text("wxyz1234"));
    assert_eq!(row_text(&buf, 0), "abcde", "setup");
    assert_eq!(row_text(&buf, 1), "fghi", "setup");
    assert_eq!(row_text(&buf, 2), "wxyz1", "setup");
    assert_eq!(row_text(&buf, 3), "234", "setup");
    assert_new_logical_line(&buf, 0);
    assert_continuation(&buf, 1);
    assert_new_logical_line(&buf, 2);
    assert_continuation(&buf, 3);
    buf
}

#[test]
fn scroll_up_keeps_the_top_slot_continuation_of_the_row_above_the_region() {
    let mut buf = straddling_region();

    buf.scroll_region_up_n(1);

    assert_eq!(row_text(&buf, 0), "abcde", "the row above is untouched");
    assert_eq!(row_text(&buf, 1), "wxyz1", "the region scrolled");
    assert_continuation(&buf, 1);
    assert_eq!(row_text(&buf, 2), "234");
    assert_continuation(&buf, 2);
    assert_new_logical_line(&buf, 4);
    buf.debug_assert_invariants();
}

#[test]
fn scroll_down_keeps_the_top_slot_continuation_and_starts_a_line_below_it() {
    let mut buf = straddling_region();

    buf.scroll_region_down_n(1);

    assert_eq!(row_text(&buf, 0), "abcde", "the row above is untouched");
    assert_eq!(row_text(&buf, 1), "", "a blank row was inserted");
    assert_continuation(&buf, 1);
    assert_eq!(row_text(&buf, 2), "fghi", "the old top row moved down");
    assert_new_logical_line(&buf, 2);
    assert_eq!(row_text(&buf, 3), "wxyz1");
    assert_new_logical_line(&buf, 3);
    assert_eq!(row_text(&buf, 4), "234");
    assert_continuation(&buf, 4);
    buf.debug_assert_invariants();
}

#[test]
fn scroll_down_by_two_starts_a_new_line_for_the_first_moved_row() {
    let mut buf = straddling_region();

    buf.scroll_region_down_n(2);

    assert_continuation(&buf, 1);
    assert_eq!(row_text(&buf, 3), "fghi");
    assert_new_logical_line(&buf, 3);
    assert_eq!(row_text(&buf, 4), "wxyz1");
    assert_new_logical_line(&buf, 4);
    buf.debug_assert_invariants();
}

#[test]
fn reverse_index_at_the_region_top_keeps_the_top_slot_and_starts_a_line_below_it() {
    let mut buf = straddling_region();
    buf.set_cursor_pos(Some(0), Some(1));

    buf.handle_ri();

    assert_continuation(&buf, 1);
    assert_eq!(row_text(&buf, 2), "fghi");
    assert_new_logical_line(&buf, 2);
    assert_eq!(row_text(&buf, 4), "234");
    assert_continuation(&buf, 4);
    buf.debug_assert_invariants();
}

#[test]
fn alternate_scroll_down_keeps_the_top_slot_and_starts_a_line_below_it() {
    let mut buf = Buffer::new(WIDTH, 6);
    buf.switch_to_alternate();
    buf.set_scroll_region(2, 5);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&text("abcdefghi"));
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text("wxyz1234"));
    assert_continuation(&buf, 1);

    buf.scroll_region_down_n(1);

    assert_continuation(&buf, 1);
    assert_eq!(row_text(&buf, 2), "fghi");
    assert_new_logical_line(&buf, 2);
    assert_continuation(&buf, 4);
    buf.debug_assert_invariants();
}

// ── an index at the bottom margin is not a wrap ──────────────────────────────

#[test]
fn index_at_the_region_bottom_exposes_a_new_logical_line() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    wrapped_region(&mut buf);
    assert_continuation(&buf, 3);

    buf.handle_ind();

    assert_new_logical_line(&buf, 3);
    assert_eq!(buf.rows()[3].origin, RowOrigin::ScrollFill);
    assert_eq!(row_text(&buf, 3), "");
    buf.debug_assert_invariants();
}

// ── IL and DL go through the same whole-row primitives ───────────────────────
//
// xterm's `InsertLine` and `DeleteLine` move whole line records (flags
// included) with `ScrnInsertLine` / `ScrnDeleteLine`, leaving the lines above
// the cursor row alone, so the row above the first moved row keeps its flag
// exactly as it does for a scroll of a region starting at the cursor row.
// Rows 0 and 5 of `straddling_region` are outside the region.

fn alternate_straddling_region() -> Buffer {
    let mut buf = Buffer::new(WIDTH, 6);
    buf.switch_to_alternate();
    buf.set_scroll_region(2, 5);
    assert_eq!(buf.scroll_region(), (1, 4), "setup");
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&text("abcdefghi"));
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text("wxyz1234"));
    assert_continuation(&buf, 1);
    assert_continuation(&buf, 3);
    buf
}

#[track_caller]
fn assert_il_at_a_straddling_row(buf: &mut Buffer) {
    buf.set_cursor_pos(Some(0), Some(1));

    buf.insert_lines(1);

    assert_eq!(row_text(buf, 0), "abcde", "the row above is untouched");
    assert_eq!(row_text(buf, 1), "", "a blank row was inserted");
    assert_continuation(buf, 1);
    assert_eq!(row_text(buf, 2), "fghi", "the old cursor row moved down");
    assert_new_logical_line(buf, 2);
    assert_eq!(row_text(buf, 3), "wxyz1");
    assert_new_logical_line(buf, 3);
    assert_eq!(row_text(buf, 4), "234", "the wrapped pair keeps its join");
    assert_continuation(buf, 4);
    buf.debug_assert_invariants();
}

#[track_caller]
fn assert_dl_at_a_straddling_row(buf: &mut Buffer) {
    buf.set_cursor_pos(Some(0), Some(1));

    buf.delete_lines(1);

    assert_eq!(row_text(buf, 0), "abcde", "the row above is untouched");
    assert_eq!(row_text(buf, 1), "wxyz1", "the rows moved up");
    assert_continuation(buf, 1);
    assert_eq!(row_text(buf, 2), "234", "the wrapped pair keeps its join");
    assert_continuation(buf, 2);
    assert_new_logical_line(buf, 3);
    assert_new_logical_line(buf, 4);
    buf.debug_assert_invariants();
}

#[test]
fn insert_line_keeps_the_cursor_slot_join_and_starts_a_line_below_it() {
    assert_il_at_a_straddling_row(&mut straddling_region());
}

#[test]
fn alternate_insert_line_keeps_the_cursor_slot_join_and_starts_a_line_below_it() {
    assert_il_at_a_straddling_row(&mut alternate_straddling_region());
}

#[test]
fn delete_line_keeps_the_cursor_slot_join_for_the_row_that_lands_there() {
    assert_dl_at_a_straddling_row(&mut straddling_region());
}

#[test]
fn alternate_delete_line_keeps_the_cursor_slot_join_for_the_row_that_lands_there() {
    assert_dl_at_a_straddling_row(&mut alternate_straddling_region());
}

#[test]
fn insert_line_inside_a_wrapped_pair_splits_it_at_the_cursor_row() {
    // Cursor on the pair's continuation row: the blank keeps the
    // continuation, and the row pushed below it starts a line of its own.
    let mut buf = straddling_region();
    buf.set_cursor_pos(Some(0), Some(3));

    buf.insert_lines(1);

    assert_eq!(row_text(&buf, 2), "wxyz1");
    assert_new_logical_line(&buf, 2);
    assert_eq!(row_text(&buf, 3), "");
    assert_continuation(&buf, 3);
    assert_eq!(row_text(&buf, 4), "234");
    assert_new_logical_line(&buf, 4);
    buf.debug_assert_invariants();
}

#[test]
fn delete_line_on_a_new_line_row_pulls_a_continuation_up_as_a_new_line() {
    // The cursor row starts a line, so the row that lands there must too: the
    // wrapped pair's continuation moves up into a slot whose predecessor
    // (row 1) did not change.
    let mut buf = straddling_region();
    buf.set_cursor_pos(Some(0), Some(2));

    buf.delete_lines(1);

    assert_eq!(row_text(&buf, 1), "fghi");
    assert_continuation(&buf, 1);
    assert_eq!(row_text(&buf, 2), "234");
    assert_new_logical_line(&buf, 2);
    buf.debug_assert_invariants();
}
