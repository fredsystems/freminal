// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What dropping the never-written rows below the cursor does to everything
//! else a primary-screen resize carries: compressed scrollback the visible
//! window moves up onto, the DECSC slot, the primary marks held while the
//! alternate screen is up, and the scroll offset the view keeps.

use freminal_common::buffer_states::{row_number::RowNumber, tchar::TChar};

use crate::buffer::{Buffer, MappedCell};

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

// ── the window moves up onto compressed scrollback ───────────────────────

/// A 10x6 buffer holding `lines` numbered lines, every scrollback row compacted
/// and compressed into one block (what the idle tick leaves behind).
fn buffer_with_compressed_scrollback(lines: usize) -> Buffer {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(500);
    for i in 0..lines {
        line(&mut buf, &format!("line{i:04}"));
    }
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let scrollback = buf.visible_window_start(0);
    assert!(buf.compress_scrollback_block(0, scrollback));
    assert!(buf.rows[scrollback - 1].is_evicted(), "setup: compressed");
    buf
}

/// No row of the visible window is a compressed placeholder.
fn assert_window_is_writable(buf: &Buffer) {
    for i in buf.visible_window_start(0)..buf.rows().len() {
        assert!(!buf.rows[i].is_evicted(), "window row {i} is compressed");
    }
}

#[test]
fn height_shrink_that_drops_blank_rows_restores_the_scrollback_the_window_moves_onto() {
    let mut buf = buffer_with_compressed_scrollback(300);
    // Deleting lines leaves never-written rows at the bottom of the region.
    buf.set_cursor_pos(Some(0), Some(0));
    buf.delete_lines(3);

    let _ = buf.set_size(10, 4, 0);

    assert_window_is_writable(&buf);
    buf.insert_text(&text("X"));
    let y = buf.cursor().pos.y;
    assert!(row_text(&buf, y).starts_with('X'), "the write landed");
}

#[test]
fn narrowing_that_drops_blank_rows_leaves_the_window_writable() {
    // A width change reflows, which restores every compressed row first.
    let mut buf = buffer_with_compressed_scrollback(300);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.delete_lines(3);

    let _ = buf.set_size(6, 4, 0);

    assert_window_is_writable(&buf);
    buf.insert_text(&text("X"));
    let y = buf.cursor().pos.y;
    assert!(row_text(&buf, y).starts_with('X'), "the write landed");
}

// ── the DECSC slot is pinned before the rows are dropped ─────────────────

#[test]
fn saved_cursor_keeps_its_line_when_blank_rows_below_are_dropped() {
    let mut buf = Buffer::new(10, 5).with_scrollback_limit(50);
    for i in 0..7 {
        line(&mut buf, &format!("L{i}"));
    }
    buf.insert_text(&text("L7"));
    assert_eq!(buf.rows().len(), 8);
    // Screen rows now show L3..L7. Save on L4, then delete L5 so a never-
    // written row appears at the bottom of the screen.
    buf.set_cursor_pos(Some(0), Some(1));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(2));
    buf.delete_lines(1);

    let _ = buf.set_size(10, 4, 0);
    buf.restore_cursor();
    buf.insert_text(&text("Z"));

    let y = buf.cursor().pos.y;
    assert_eq!(row_text(&buf, y), "Z4", "the save was on L4");
}

#[test]
fn saved_cursor_on_a_dropped_row_keeps_its_screen_position() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    line(&mut buf, "A");
    buf.set_cursor_pos(Some(0), Some(5));
    // Saved on a never-written row, which the resize drops.
    buf.set_cursor_pos(Some(3), Some(4));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(0));

    let _ = buf.set_size(10, 6, 0);
    let _ = buf.set_size(10, 5, 0);
    buf.restore_cursor();

    let screen = buf.cursor_screen_pos();
    assert_eq!((screen.x, screen.y), (3, 4), "screen coordinates are kept");
}

// ── marks held for the parked primary screen ─────────────────────────────

#[test]
fn a_height_only_resize_forgets_primary_marks_on_rows_the_parked_screen_drops() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    line(&mut buf, "A");
    buf.set_cursor_pos(Some(0), Some(5));
    buf.mark_prompt_row();
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.prompt_rows(), [RowNumber::new(5)], "setup: the mark");

    // The parked screen needs two rows gone: rows 4 and 5.
    buf.switch_to_alternate();
    let _ = buf.set_size(10, 4, 0);
    buf.switch_to_primary();
    assert_eq!(buf.rows().len(), 4, "setup: two rows dropped");
    // Re-create the rows under the numbers the dropped ones had.
    buf.set_cursor_pos(Some(0), Some(3));
    buf.handle_lf();
    buf.handle_lf();
    assert_eq!(buf.rows().len(), 6);

    assert_eq!(buf.prompt_rows(), [], "the mark must not name the new row");
}

// ── the scroll offset follows the content ────────────────────────────────

/// A 10x4 buffer with 20 lines of history that keeps its scroll anchor, the
/// cursor on the window's top row and `blank + 1` blank rows below the text
/// (`blank` from the line deletion, one from the final line feed). A shrink by
/// one row needs one of them gone.
fn scrolled_buffer_with_blank_rows(blank: usize) -> Buffer {
    let mut buf = Buffer::new(10, 4).with_scrollback_limit(100);
    buf.preserve_scrollback_anchor = true;
    for i in 0..20 {
        line(&mut buf, &format!("line{i:02}"));
    }
    buf.set_cursor_pos(Some(0), Some(0));
    buf.delete_lines(blank);
    buf
}

#[test]
fn scroll_offset_drops_by_the_number_of_rows_the_resize_dropped() {
    let mut buf = scrolled_buffer_with_blank_rows(2);

    let offset = buf.set_size(10, 3, 5);

    assert_eq!(offset, 4, "one row fewer under the same content");
}

#[test]
fn scroll_offset_saturates_at_the_live_bottom() {
    let mut buf = scrolled_buffer_with_blank_rows(3);

    let offset = buf.set_size(10, 3, 1);

    assert_eq!(offset, 0);
}

#[test]
fn scroll_offset_is_unchanged_when_no_row_is_dropped() {
    let mut buf = Buffer::new(10, 4).with_scrollback_limit(100);
    buf.preserve_scrollback_anchor = true;
    for i in 0..20 {
        line(&mut buf, &format!("line{i:02}"));
    }

    let offset = buf.set_size(10, 3, 5);

    assert_eq!(offset, 5);
}

// ── what the row translation says about the dropped rows ─────────────────

/// A 10x6 screen with `A` on row 0, the cursor back on it, and five
/// never-written rows below. Row numbers equal row indices (a fresh buffer).
fn one_line_over_blank_rows() -> Buffer {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    buf.insert_text(&text("A"));
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows().len(), 6);
    buf
}

#[test]
fn a_height_only_resize_that_drops_rows_records_a_truncation() {
    let mut buf = one_line_over_blank_rows();

    // One row high needs all five rows below the cursor gone.
    let _ = buf.set_size(10, 1, 0);
    assert_eq!(buf.rows().len(), 1, "setup: five rows dropped");
    let remap = buf.take_reflow_remap().expect("rows were dropped");

    assert_eq!(remap.map_start(RowNumber::new(0)), Some(RowNumber::new(0)));
    assert_eq!(remap.map_start(RowNumber::new(3)), None, "a dropped row");
    assert_eq!(
        remap.follow_cell(RowNumber::new(0), 2),
        MappedCell::At(RowNumber::new(0), 2),
        "a kept row stays"
    );
    assert_eq!(
        remap.follow_cell(RowNumber::new(3), 2),
        MappedCell::Gone,
        "a dropped row's text is gone"
    );
    // The old end was row 6. Row 8 lay two rows past it, so it lies two rows
    // past the new end (row 1).
    assert_eq!(
        remap.follow_cell(RowNumber::new(8), 2),
        MappedCell::At(RowNumber::new(3), 2)
    );
}

#[test]
fn a_height_only_resize_that_drops_nothing_records_nothing() {
    let mut buf = six_lines_filling_the_screen();

    let _ = buf.set_size(10, 4, 0);

    assert!(buf.take_reflow_remap().is_none());
}

fn six_lines_filling_the_screen() -> Buffer {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    for i in 0..5 {
        line(&mut buf, &format!("L{i}"));
    }
    buf.insert_text(&text("L5"));
    buf
}

#[test]
fn the_grow_branch_drops_nothing_and_records_nothing() {
    let mut buf = one_line_over_blank_rows();

    let _ = buf.resize_height(8, 0);

    assert_eq!(buf.rows().len(), 6, "a grow needs no room");
    assert!(buf.take_reflow_remap().is_none());
}

#[test]
fn a_truncation_chains_after_a_narrowing_in_one_resize() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    buf.insert_text(&text("AAAAAAAA"));
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_text(&text("BBBBBBBB"));
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(8), Some(1));
    assert_eq!(buf.rows().len(), 6);

    // Each 8-column line wraps into two rows, so eight rows and a window of
    // three: the first row of the cursor's line (`BBBBBBBB`) is three rows above
    // it, and three blank rows go.
    let _ = buf.set_size(4, 3, 0);
    assert_eq!(buf.rows().len(), 5);
    let remap = buf.take_reflow_remap().expect("a resize");

    // Old row 1 (`BBBBBBBB`) is now rows 2 and 3.
    let moved = remap.map_start(RowNumber::new(1)).expect("a kept row");
    assert_eq!(buf.row_index_of(moved), Some(2));
    // Old rows 3 to 5, the last three blank ones, were dropped; row 2 stays.
    for gone in [3, 4, 5] {
        let row = RowNumber::new(gone);
        assert_eq!(remap.map_start(row), None, "old row {gone}");
        assert_eq!(remap.follow_cell(row, 0), MappedCell::Gone);
    }
    let kept = remap.map_start(RowNumber::new(2)).expect("a kept row");
    assert_eq!(buf.row_index_of(kept), Some(4));
    // A row one past the old end stays one past the new end.
    let past = remap.follow_cell(RowNumber::new(7), 1);
    assert_eq!(
        past,
        MappedCell::At(buf.next_row_number().saturating_add(1), 1)
    );
}

#[test]
fn rows_dropped_from_the_parked_primary_screen_are_recorded_too() {
    let mut buf = one_line_over_blank_rows();
    buf.switch_to_alternate();

    let _ = buf.set_size(10, 1, 0);
    let remap = buf
        .take_reflow_remap()
        .expect("the parked screen dropped rows");

    assert_eq!(remap.follow_cell(RowNumber::new(3), 0), MappedCell::Gone);
    assert_eq!(
        remap.follow_cell(RowNumber::new(0), 0),
        MappedCell::At(RowNumber::new(0), 0)
    );
    // The alternate screen's own numbers pass through unchanged.
    let alternate = RowNumber::ALTERNATE_BASE.saturating_add(2);
    assert_eq!(
        remap.follow_cell(alternate, 4),
        MappedCell::At(alternate, 4)
    );
}
