// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! An autowrap at the bottom of a partial scroll region records the wrap.
//!
//! xterm's `WrapLine` (charproc.c) flags the line it leaves as wrapped and then
//! calls `xtermIndex`. When that index scrolls whole lines (`xtermScroll` with
//! full-width margins), the flag moves up with the line, so the row above the
//! new bottom row is a wrapped line and reverse-wraparound (`?45`) can walk
//! back into it. freminal records the wrap on the continuation row instead, so
//! the freshly exposed bottom row must be a soft-wrap continuation.
//!
//! Two cases cannot say that and stay a new logical line: a scroll confined to
//! DECSLRM columns (xterm moves cells and keeps the flag on the bottom row
//! itself, which marks a row outside the region here), and a one-row region
//! (the line wraps onto itself). A plain LF, IND or SU at the bottom margin is
//! not a wrap and always exposes a new logical line.

use freminal_common::buffer_states::{
    modes::{declrmm::Declrmm, reverse_wrap_around::ReverseWrapAround, xt_rev_wrap2::XtRevWrap2},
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

/// A primary screen with the region on screen rows 1..=3 (0-based) and the
/// cursor at the left margin of the region's bottom row.
fn primary_with_region() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_scroll_region(2, 4);
    assert_eq!(buf.scroll_region(), (1, 3), "setup");
    buf.set_cursor_pos(Some(0), Some(3));
    buf
}

/// The same region on the alternate screen.
fn alternate_with_region() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.switch_to_alternate();
    buf.set_scroll_region(2, 4);
    assert_eq!(buf.scroll_region(), (1, 3), "setup");
    buf.set_cursor_pos(Some(0), Some(3));
    buf
}

/// Write seven cells at the region's bottom row: five fill it, the sixth
/// autowraps and scrolls the region, and the seventh follows on the new bottom
/// row.
fn wrap_at_region_bottom(buf: &mut Buffer) {
    buf.insert_text(&text("abcdefg"));
}

#[track_caller]
fn assert_continuation(buf: &Buffer, row: usize) {
    assert_eq!(buf.rows()[row].join, RowJoin::ContinueLogicalLine);
    assert_eq!(buf.rows()[row].origin, RowOrigin::SoftWrap);
}

#[track_caller]
fn assert_new_logical_line(buf: &Buffer, row: usize) {
    assert_eq!(buf.rows()[row].join, RowJoin::NewLogicalLine);
}

fn back_45(buf: &mut Buffer) {
    buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
}

// ── whole-row scrolls mark the continuation ──────────────────────────────────

#[test]
fn primary_region_bottom_wrap_exposes_a_soft_wrap_continuation() {
    let mut buf = primary_with_region();

    wrap_at_region_bottom(&mut buf);

    assert_eq!(row_text(&buf, 2), "abcde", "the wrapped row moved up");
    assert_eq!(
        row_text(&buf, 3),
        "fg",
        "the text continued on the bottom row"
    );
    assert_new_logical_line(&buf, 2);
    assert_continuation(&buf, 3);
    buf.debug_assert_invariants();
}

#[test]
fn alternate_region_bottom_wrap_exposes_a_soft_wrap_continuation() {
    let mut buf = alternate_with_region();

    wrap_at_region_bottom(&mut buf);

    assert_eq!(row_text(&buf, 2), "abcde");
    assert_eq!(row_text(&buf, 3), "fg");
    assert_new_logical_line(&buf, 2);
    assert_continuation(&buf, 3);
    buf.debug_assert_invariants();
}

#[test]
fn alternate_full_screen_bottom_wrap_exposes_a_soft_wrap_continuation() {
    // The alternate screen rotates whole rows even with no partial region.
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));

    wrap_at_region_bottom(&mut buf);

    assert_eq!(row_text(&buf, HEIGHT - 2), "abcde");
    assert_eq!(row_text(&buf, HEIGHT - 1), "fg");
    assert_continuation(&buf, HEIGHT - 1);
    buf.debug_assert_invariants();
}

#[test]
fn a_second_wrap_chains_the_continuation() {
    let mut buf = primary_with_region();

    buf.insert_text(&text("abcdefghijklm"));

    assert_eq!(row_text(&buf, 1), "abcde");
    assert_eq!(row_text(&buf, 2), "fghij");
    assert_eq!(row_text(&buf, 3), "klm");
    assert_continuation(&buf, 2);
    assert_continuation(&buf, 3);
    buf.debug_assert_invariants();
}

// ── reverse wrap into the continued line ─────────────────────────────────────

#[test]
fn primary_mode_45_backspace_wraps_into_the_row_above_the_region_bottom() {
    let mut buf = primary_with_region();
    wrap_at_region_bottom(&mut buf);
    buf.set_cursor_pos(Some(0), Some(3));

    back_45(&mut buf);

    let pos = buf.cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (WIDTH - 1, 2));
}

#[test]
fn alternate_mode_45_backspace_wraps_into_the_row_above_the_region_bottom() {
    let mut buf = alternate_with_region();
    wrap_at_region_bottom(&mut buf);
    buf.set_cursor_pos(Some(0), Some(3));

    back_45(&mut buf);

    let pos = buf.cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (WIDTH - 1, 2));
}

// ── the cases that stay a new logical line ───────────────────────────────────

#[test]
fn primary_wrap_confined_to_decslrm_columns_keeps_a_new_logical_line() {
    let mut buf = primary_with_region();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(2, 4);
    buf.set_cursor_pos(Some(1), Some(3));

    buf.insert_text(&text("abcde"));

    assert_new_logical_line(&buf, 3);
    assert_new_logical_line(&buf, 2);
    buf.debug_assert_invariants();
}

#[test]
fn alternate_wrap_confined_to_decslrm_columns_keeps_a_new_logical_line() {
    let mut buf = alternate_with_region();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(2, 4);
    buf.set_cursor_pos(Some(1), Some(3));

    buf.insert_text(&text("abcde"));

    assert_new_logical_line(&buf, 3);
    assert_new_logical_line(&buf, 2);
    buf.debug_assert_invariants();
}

#[test]
fn a_one_row_region_wrap_keeps_a_new_logical_line() {
    // DECSTBM rejects a one-row region, so the only one is a one-row screen:
    // the line wraps onto itself and nothing scrolls.
    let mut buf = Buffer::new(WIDTH, 1);
    buf.switch_to_alternate();
    assert_eq!(buf.scroll_region(), (0, 0), "setup");

    wrap_at_region_bottom(&mut buf);

    assert_new_logical_line(&buf, 0);
    assert_eq!(buf.rows().len(), 1);
    buf.debug_assert_invariants();
}

// ── a scroll that is not a wrap does not mark ────────────────────────────────

#[test]
fn a_line_feed_at_the_region_bottom_exposes_a_new_logical_line() {
    let mut buf = primary_with_region();
    buf.insert_text(&text("abc"));

    buf.handle_lf();

    assert_new_logical_line(&buf, 3);
    assert_eq!(row_text(&buf, 2), "abc", "the region scrolled");
    buf.debug_assert_invariants();
}

#[test]
fn an_alternate_line_feed_at_the_region_bottom_exposes_a_new_logical_line() {
    let mut buf = alternate_with_region();
    buf.insert_text(&text("abc"));

    buf.handle_lf();

    assert_new_logical_line(&buf, 3);
    assert_eq!(row_text(&buf, 2), "abc", "the region scrolled");
    buf.debug_assert_invariants();
}

#[test]
fn scroll_up_of_the_region_exposes_a_new_logical_line() {
    let mut buf = primary_with_region();
    buf.insert_text(&text("abc"));

    buf.scroll_region_up_n(1);

    assert_new_logical_line(&buf, 3);
    buf.debug_assert_invariants();
}

#[test]
fn a_wrap_below_the_region_bottom_does_not_mark_a_row_inside_the_region() {
    // The cursor is on the last screen row, below the region: no scroll, no
    // new row, and the region's own rows keep their joins.
    let mut buf = primary_with_region();
    buf.set_cursor_pos(Some(0), Some(4));

    buf.insert_text(&text("abcdefg"));

    for row in 1..=3 {
        assert_new_logical_line(&buf, row);
    }
    buf.debug_assert_invariants();
}

// ── reflow ───────────────────────────────────────────────────────────────────

#[test]
fn reflow_joins_a_region_bottom_wrap_into_one_logical_line() {
    let mut buf = primary_with_region();
    wrap_at_region_bottom(&mut buf);

    buf.set_size(2 * WIDTH, HEIGHT, 0);

    let joined = (0..buf.rows().len()).any(|row| row_text(&buf, row) == "abcdefg");
    assert!(joined, "the wrapped line reflowed into one row");
    buf.debug_assert_invariants();
}

#[test]
fn reflow_splits_a_joined_region_bottom_line_again_when_narrowed() {
    let mut buf = primary_with_region();
    wrap_at_region_bottom(&mut buf);
    buf.set_size(2 * WIDTH, HEIGHT, 0);

    buf.set_size(WIDTH, HEIGHT, 0);

    let rows: Vec<String> = (0..buf.rows().len())
        .map(|row| row_text(&buf, row))
        .collect();
    let first = rows.iter().position(|t| t == "abcde");
    let second = rows.iter().position(|t| t == "fg");
    assert!(
        matches!((first, second), (Some(a), Some(b)) if b == a + 1),
        "rows: {rows:?}"
    );
    buf.debug_assert_invariants();
}
