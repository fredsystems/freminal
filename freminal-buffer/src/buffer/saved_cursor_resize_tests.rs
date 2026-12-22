// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The saved cursor (DECSC) follows its text through a resize.
//!
//! The slot is kept in screen coordinates, which a reflow, a height change or
//! eviction invalidates. `set_size` pins the saved cell to its row number and
//! column, carries it through the same remap the live cursor uses, and reads
//! it back as screen coordinates (Ghostty `Screen.resize` `saved_cursor_pin`;
//! xterm `AdjustSavedCursor` for the alternate-screen case).

use freminal_common::buffer_states::{modes::declrmm::Declrmm, tchar::TChar};

use crate::{
    buffer::{Buffer, WrapState},
    row::LineWidth,
};

/// The cursor holds a pending wrap on column `column`.
fn assert_pending_at(buf: &Buffer, column: usize, message: &str) {
    assert_eq!(
        (buf.cursor().pos.x, buf.wrap_state()),
        (column, WrapState::Pending),
        "{message}"
    );
}

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(|c| TChar::Ascii(c as u8)).collect()
}

/// Write `s` on the cursor row and move to the start of the next row.
fn line(buf: &mut Buffer, s: &str) {
    buf.insert_text(&text(s));
    buf.handle_lf();
    buf.handle_cr();
}

fn row_text(buf: &Buffer, index: usize) -> String {
    let text: String = buf.rows()[index]
        .cells()
        .iter()
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect();
    text.trim_end().to_owned()
}

/// The character in the cell under the cursor.
fn char_under_cursor(buf: &Buffer) -> String {
    let cursor = buf.cursor();
    buf.rows()[cursor.pos.y].cells()[cursor.pos.x].into_utf8(buf.clusters())
}

/// 30 characters, so a 20-column screen soft-wraps them over two rows.
const WRAPPED: &str = "0123456789ABCDEFGHIJ0123456789";

#[test]
fn primary_save_then_narrowing_reflow_restores_onto_the_same_character() {
    let mut buf = Buffer::new(20, 6).with_scrollback_limit(50);
    buf.insert_text(&text(WRAPPED));
    // 'F' sits at column 15 of the first row.
    buf.set_cursor_pos(Some(15), Some(0));
    assert_eq!(char_under_cursor(&buf), "F");
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(5));

    let _ = buf.set_size(10, 6, 0);
    buf.restore_cursor();

    assert_eq!(char_under_cursor(&buf), "F");
    assert_eq!(buf.cursor().pos.x, 5, "column 5 of the 'ABCDEFGHIJ' row");
}

#[test]
fn primary_save_then_widening_reflow_restores_onto_the_same_character() {
    let mut buf = Buffer::new(20, 6).with_scrollback_limit(50);
    buf.insert_text(&text(WRAPPED));
    // '5' on the second (continuation) row.
    buf.set_cursor_pos(Some(5), Some(1));
    assert_eq!(char_under_cursor(&buf), "5");
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(5));

    let _ = buf.set_size(40, 6, 0);
    buf.restore_cursor();

    assert_eq!(char_under_cursor(&buf), "5");
    assert_eq!(buf.cursor().pos.x, 25, "now column 25 of the joined row");
}

#[test]
fn parked_primary_save_follows_a_reflow_done_while_the_alternate_screen_is_up() {
    let mut buf = Buffer::new(20, 6).with_scrollback_limit(50);
    buf.insert_text(&text(WRAPPED));
    buf.set_cursor_pos(Some(15), Some(0));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(5));

    buf.switch_to_alternate_cleared();
    let _ = buf.set_size(10, 6, 0);
    buf.switch_to_primary();
    buf.restore_cursor();

    assert_eq!(char_under_cursor(&buf), "F");
}

#[test]
fn saved_cursor_follows_its_text_when_alt_screen_resize_pulls_rows_from_scrollback() {
    // `?1049h`, a resize that grows the height and pulls rows back from
    // scrollback, `?1049l` (the xterm `AdjustSavedCursor` case).
    let mut buf = Buffer::new(20, 4).with_scrollback_limit(50);
    for i in 0..10 {
        line(&mut buf, &format!("row {i}"));
    }
    // The window shows rows 7..=9 and the blank row below them; screen row 1
    // is "row 8".
    buf.set_cursor_pos(Some(2), Some(1));
    assert_eq!(row_text(&buf, buf.cursor().pos.y), "row 8");
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(0));

    buf.switch_to_alternate_cleared();
    let _ = buf.set_size(20, 8, 0);
    buf.switch_to_primary();
    buf.restore_cursor();

    assert_eq!(row_text(&buf, buf.cursor().pos.y), "row 8");
    assert_eq!(buf.cursor().pos.x, 2);
    assert!(
        buf.cursor_screen_pos().y > 1,
        "the row moved down the screen as scrollback was pulled back above it"
    );
}

#[test]
fn live_save_follows_its_text_when_a_height_grow_pulls_rows_from_scrollback() {
    let mut buf = Buffer::new(20, 4).with_scrollback_limit(50);
    for i in 0..10 {
        line(&mut buf, &format!("row {i}"));
    }
    buf.set_cursor_pos(Some(2), Some(1));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(0));

    let _ = buf.set_size(20, 8, 0);
    buf.restore_cursor();

    assert_eq!(row_text(&buf, buf.cursor().pos.y), "row 8");
}

#[test]
fn saved_cell_pushed_into_scrollback_by_a_height_shrink_goes_to_the_top_left() {
    let mut buf = Buffer::new(20, 6).with_scrollback_limit(50);
    for i in 0..10 {
        line(&mut buf, &format!("row {i}"));
    }
    // Screen row 0, column 7: the first row to scroll off when the window
    // shrinks from the top.
    buf.set_cursor_pos(Some(7), Some(0));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(5));

    let _ = buf.set_size(20, 3, 0);
    buf.restore_cursor();

    let restored = buf.cursor_screen_pos();
    assert_eq!((restored.x, restored.y), (0, 0));
}

#[test]
fn saved_cell_evicted_from_the_alternate_screen_by_a_height_shrink_goes_to_the_top_left() {
    let mut buf = Buffer::new(20, 6);
    buf.enter_fresh_alternate();
    buf.set_cursor_pos(Some(4), Some(0));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(5));

    // The alternate screen keeps the bottom rows; screen row 0 is dropped.
    let _ = buf.set_size(20, 3, 0);
    buf.restore_cursor();

    let restored = buf.cursor_screen_pos();
    assert_eq!((restored.x, restored.y), (0, 0));
}

#[test]
fn saved_cell_on_the_alternate_screen_tracks_the_rows_a_shrink_keeps() {
    let mut buf = Buffer::new(20, 6);
    buf.enter_fresh_alternate();
    buf.set_cursor_pos(Some(4), Some(5));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(0));

    let _ = buf.set_size(20, 3, 0);
    buf.restore_cursor();

    let restored = buf.cursor_screen_pos();
    assert_eq!(
        (restored.x, restored.y),
        (4, 2),
        "the bottom row stays last"
    );
}

#[test]
fn pending_wrap_across_a_widening_resize_becomes_the_next_column() {
    let mut buf = Buffer::new(10, 4);
    buf.insert_text(&text("0123456789"));
    assert_pending_at(&buf, 9, "setup: pending wrap");
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));

    let _ = buf.set_size(20, 4, 0);
    buf.restore_cursor();

    assert_eq!(buf.cursor().pos.x, 10, "the column after the last written");
    buf.insert_text(&text("A"));
    assert_eq!(
        row_text(&buf, 0),
        "0123456789A",
        "the next character continues the row instead of wrapping"
    );
}

#[test]
fn pending_wrap_across_a_narrowing_resize_survives_when_still_in_the_last_column() {
    let mut buf = Buffer::new(10, 4);
    buf.insert_text(&text("0123456789"));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));

    // '9' reflows to the last column of the second row.
    let _ = buf.set_size(5, 4, 0);
    buf.restore_cursor();

    assert_pending_at(&buf, 4, "still pending wrap");
    buf.insert_text(&text("A"));
    let y = buf.cursor().pos.y;
    assert_eq!(row_text(&buf, y), "A", "the next character wraps");
}

#[test]
fn pending_wrap_on_the_alternate_screen_becomes_the_next_column_when_widened() {
    let mut buf = Buffer::new(10, 4);
    buf.enter_fresh_alternate();
    buf.insert_text(&text("0123456789"));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));

    let _ = buf.set_size(20, 4, 0);
    buf.restore_cursor();

    assert_eq!(buf.cursor().pos.x, 10);
}

#[test]
fn a_cell_on_a_row_the_shrink_dropped_keeps_a_slot_inside_the_new_height_through_a_reflow() {
    let mut buf = Buffer::new(20, 6);
    buf.set_cursor_pos(Some(0), Some(5));
    buf.save_cursor();
    // The shrink needs a row gone and drops the last blank one, the saved
    // cell's. The slot would be row 5 of a five-row screen: it is clamped to
    // the last row instead.
    buf.set_cursor_pos(Some(0), Some(0));
    let _ = buf.set_size(20, 5, 0);
    assert_eq!(buf.rows().len(), 5, "setup: the last row was dropped");
    let slot = buf
        .saved_cursor
        .as_ref()
        .expect("a saved cursor")
        .cursor
        .pos;
    assert_eq!(slot.y, 4, "inside the five-row screen");

    let _ = buf.set_size(10, 8, 0);
    buf.restore_cursor();

    assert_eq!(buf.cursor_screen_pos().y, 4);
}

#[test]
fn pending_wrap_on_a_dropped_row_across_a_widening_resize_becomes_the_next_column() {
    let mut buf = Buffer::new(10, 6);
    // Ten default spaces leave the row blank by content, so a shrink can drop
    // it, and leave the cursor in pending wrap at the last column.
    buf.set_cursor_pos(Some(0), Some(5));
    buf.insert_text(&text("          "));
    assert_pending_at(&buf, 9, "setup: pending wrap");
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(0));

    // The height shrink drops the saved cell's blank row while the width grows.
    let _ = buf.set_size(20, 5, 0);
    assert_eq!(
        buf.rows().len(),
        5,
        "setup: the saved cell's row was dropped"
    );

    let slot = buf.saved_cursor.as_ref().expect("a saved cursor");
    assert_eq!(slot.cursor.pos.y, 4, "clamped into the new height");
    assert_eq!(
        (slot.cursor.pos.x, slot.wrap),
        (10, WrapState::Settled),
        "no longer at the edge, so it is the next column rather than a wrap"
    );
    buf.restore_cursor();
    assert_eq!(buf.cursor().pos.x, 10);
}

#[test]
fn pending_wrap_on_a_dropped_row_survives_when_the_width_is_unchanged() {
    let mut buf = Buffer::new(10, 6);
    buf.set_cursor_pos(Some(0), Some(5));
    buf.insert_text(&text("          "));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(0));

    let _ = buf.set_size(10, 5, 0);
    assert_eq!(
        buf.rows().len(),
        5,
        "setup: the saved cell's row was dropped"
    );

    let slot = buf.saved_cursor.as_ref().expect("a saved cursor");
    assert_eq!(slot.wrap, WrapState::Pending, "still at the edge");
    buf.restore_cursor();
    assert_pending_at(&buf, 9, "still pending wrap");
}

#[test]
fn height_only_resize_without_scrollback_keeps_the_screen_position() {
    let mut buf = Buffer::new(20, 5);
    buf.set_cursor_pos(Some(6), Some(3));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(0));

    let _ = buf.set_size(20, 9, 0);
    buf.restore_cursor();

    let restored = buf.cursor_screen_pos();
    assert_eq!((restored.x, restored.y), (6, 3));
}

// ── Pending wrap at the DECLRMM right margin ──────────

/// A 20-column screen with DECLRMM margins 1-10 and `abcdefghij` printed, so
/// the cursor is in pending wrap at the margin (column 10).
fn pending_wrap_at_the_right_margin() -> Buffer {
    let mut buf = Buffer::new(20, 5);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 10);
    buf.insert_text(&text("abcdefghij"));
    assert_pending_at(&buf, 9, "setup: pending wrap at the margin");
    buf
}

#[test]
fn declrmm_pending_wrap_survives_save_and_restore() {
    let mut buf = pending_wrap_at_the_right_margin();
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));

    buf.restore_cursor();

    assert_pending_at(&buf, 9, "pending wrap restored at the margin");
    buf.insert_text(&text("K"));
    assert_eq!(
        row_text(&buf, 0),
        "abcdefghij",
        "the margin column is intact"
    );
    assert_eq!(row_text(&buf, 1), "K", "the next character wraps");
}

#[test]
fn declrmm_pending_wrap_across_a_resize_that_resets_the_margins_still_wraps() {
    let mut buf = pending_wrap_at_the_right_margin();
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));

    // The margins no longer fit, so they reset to the full 5 columns; 'j'
    // reflows to the last column.
    let _ = buf.set_size(5, 5, 0);
    buf.restore_cursor();
    buf.insert_text(&text("K"));

    let y = buf.cursor().pos.y;
    assert_eq!(row_text(&buf, y), "K", "the character wraps");
    assert_eq!(row_text(&buf, y - 1), "fghij", "'j' is not overwritten");
}

#[test]
fn declrmm_pending_wrap_across_a_widening_resize_keeps_the_margin_edge() {
    let mut buf = pending_wrap_at_the_right_margin();
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));

    let _ = buf.set_size(30, 5, 0);
    buf.restore_cursor();

    assert_eq!(buf.left_right_margins(), (0, 9), "setup: margins kept");
    assert_pending_at(&buf, 9, "still pending at the margin");
    buf.insert_text(&text("K"));
    assert_eq!(row_text(&buf, 0), "abcdefghij");
    assert_eq!(row_text(&buf, 1), "K");
}

#[test]
fn declrmm_cursor_right_of_the_margin_is_not_saved_as_pending_wrap() {
    let mut buf = Buffer::new(20, 5);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 10);
    buf.set_cursor_pos(Some(15), Some(0));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(2));

    buf.restore_cursor();

    assert_eq!(buf.cursor().pos.x, 15, "an ordinary column, restored as is");
}

#[test]
fn pending_wrap_on_a_double_width_row_survives_a_narrowing_resize() {
    // A double-width row wraps at half its span: 10 of 20 columns. The save
    // must see that edge.
    let mut buf = Buffer::new(20, 5);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.insert_text(&text("abcdefghij"));
    assert_pending_at(&buf, 9, "setup: pending wrap at half width");
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));

    let _ = buf.set_size(5, 5, 0);
    buf.restore_cursor();
    buf.insert_text(&text("K"));

    let y = buf.cursor().pos.y;
    assert_eq!(row_text(&buf, y), "K", "the character wraps");
    assert!(
        row_text(&buf, y - 1).ends_with('j'),
        "'j' is not overwritten"
    );
}

#[test]
fn a_pending_cell_that_reflows_right_of_the_margin_becomes_the_next_column() {
    // Row 1 continues row 0; the save is pending at the 1-10 margin on 'j'.
    // Widening joins the rows, so 'j' lands at column 29, right of the
    // margin edge: the slot becomes column 30, not a pending wrap that a later
    // DECRC would put back on 'j'.
    let mut buf = Buffer::new(20, 5);
    buf.insert_text(&text("ABCDEFGHIJKLMNOPQRSTabcdefghij"));
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 10);
    buf.set_cursor_pos(Some(10), Some(1));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));

    let _ = buf.set_size(40, 5, 0);
    buf.set_declrmm(Declrmm::Disabled);
    buf.restore_cursor();
    buf.insert_text(&text("K"));

    assert_eq!(row_text(&buf, 0), "ABCDEFGHIJKLMNOPQRSTabcdefghijK");
}

#[test]
fn a_parked_save_settles_against_the_shared_margins() {
    // The primary screen is parked while the alternate screen is resized; its
    // saved cursor must settle against the shared 1-10 margins, as the live
    // screen's does.
    let mut buf = pending_wrap_at_the_right_margin();
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(3));
    buf.switch_to_alternate();
    let _ = buf.set_size(30, 5, 0);
    buf.switch_to_primary();
    let _ = buf.set_size(5, 5, 0);
    buf.restore_cursor();
    buf.insert_text(&text("K"));

    let y = buf.cursor().pos.y;
    assert_eq!(row_text(&buf, y), "K", "the character wraps");
    assert_eq!(row_text(&buf, y - 1), "fghij", "'j' is not overwritten");
}
