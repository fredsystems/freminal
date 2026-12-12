// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! After a resize of the primary screen the cursor is inside the visible
//! window, so the next write lands on the screen and never in scrollback.
//!
//! `Buffer::set_size` first drops the never-written blank rows below the
//! cursor, as kitty, `WezTerm` and Ghostty do. If the cursor's row still ends
//! up above the window, the cursor goes to the window's top row and keeps its
//! column (kitty and `WezTerm`); the rows below it are kept. The alternate
//! screen is unchanged: it never has scrollback and its resize keeps the
//! bottom rows.

use std::sync::Arc;

use freminal_common::buffer_states::{
    kitty_graphics::ImageUsageHint, row_number::RowNumber, tchar::TChar,
};

use crate::{
    buffer::{Buffer, images::native_size},
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id},
    placement_store::PlacementInstance,
};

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

/// The text of every stored row, top to bottom.
fn all_row_text(buf: &Buffer) -> Vec<String> {
    (0..buf.rows().len()).map(|i| row_text(buf, i)).collect()
}

/// The cursor's `(x, y)`, with `y` an index into the stored rows.
fn cursor_xy(buf: &Buffer) -> (usize, usize) {
    let pos = buf.cursor().pos;
    (pos.x, pos.y)
}

/// Assert the cursor is on a row of the visible window.
fn assert_cursor_in_window(buf: &Buffer) {
    let start = buf.visible_window_start(0);
    let y = buf.cursor().pos.y;
    assert!(
        y >= start && y < buf.rows().len(),
        "cursor row {y} is outside the visible window starting at {start} \
         ({} rows)",
        buf.rows().len()
    );
}

/// A 10x6 primary screen whose six rows read `L0`..`L5`, cursor on the last.
fn six_numbered_lines() -> Buffer {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    for i in 0..5 {
        line(&mut buf, &format!("L{i}"));
    }
    buf.insert_text(&text("L5"));
    assert_eq!(buf.rows().len(), 6, "setup: every screen row exists");
    buf
}

// ── content below the cursor ─────────────────────────────────────────────

#[test]
fn height_shrink_with_content_below_puts_the_cursor_on_the_top_screen_row() {
    let mut buf = six_numbered_lines();
    buf.set_cursor_pos(Some(2), Some(0));

    let _ = buf.set_size(10, 3, 0);

    let start = buf.visible_window_start(0);
    assert_eq!(start, 3, "the window shows the bottom three rows");
    assert_cursor_in_window(&buf);
    assert_eq!(cursor_xy(&buf), (2, start), "top screen row, column kept");
    assert_eq!(
        all_row_text(&buf),
        ["L0", "L1", "L2", "L3", "L4", "L5"],
        "no content is lost"
    );
}

#[test]
fn height_shrink_then_a_write_lands_on_the_visible_window() {
    let mut buf = six_numbered_lines();
    buf.set_cursor_pos(Some(2), Some(0));
    let _ = buf.set_size(10, 3, 0);
    let start = buf.visible_window_start(0);

    buf.insert_text(&text("ZZ"));

    assert_eq!(
        row_text(&buf, start),
        "L3ZZ",
        "written on the top screen row"
    );
    for (index, expected) in ["L0", "L1", "L2"].into_iter().enumerate() {
        assert_eq!(row_text(&buf, index), expected, "scrollback row {index}");
    }
    assert_eq!(row_text(&buf, start + 1), "L4");
    assert_eq!(row_text(&buf, start + 2), "L5");
}

/// A 8x6 primary screen: `top`, then four full 8-column lines, cursor on the
/// last (sixth) row.
fn long_lines_below_the_top() -> Buffer {
    let mut buf = Buffer::new(8, 6).with_scrollback_limit(50);
    line(&mut buf, "top");
    for c in ['B', 'C', 'D', 'E'] {
        line(&mut buf, &c.to_string().repeat(8));
    }
    assert_eq!(buf.rows().len(), 6, "setup: every screen row exists");
    buf
}

#[test]
fn narrowing_with_long_lines_below_puts_the_cursor_on_the_top_screen_row() {
    let mut buf = long_lines_below_the_top();
    buf.set_cursor_pos(Some(1), Some(0));

    let _ = buf.set_size(4, 6, 0);

    let start = buf.visible_window_start(0);
    assert!(start > 0, "the wrapped lines push the top row out of view");
    assert_cursor_in_window(&buf);
    assert_eq!(cursor_xy(&buf), (1, start), "top screen row, column kept");
    assert_eq!(
        all_row_text(&buf),
        [
            "top", "BBBB", "BBBB", "CCCC", "CCCC", "DDDD", "DDDD", "EEEE", "EEEE", ""
        ],
        "no content is lost (the last row is the one the final line feed made)"
    );
}

#[test]
fn narrowing_then_a_write_lands_on_the_visible_window() {
    let mut buf = long_lines_below_the_top();
    buf.set_cursor_pos(Some(1), Some(0));
    let _ = buf.set_size(4, 6, 0);
    let start = buf.visible_window_start(0);
    let before = all_row_text(&buf);

    buf.insert_text(&text("Z"));

    let after = all_row_text(&buf);
    assert_eq!(after[start], "CZCC", "written on the top screen row");
    for (index, (was, now)) in before.iter().zip(&after).enumerate() {
        if index != start {
            assert_eq!(was, now, "row {index} must be untouched");
        }
    }
}

#[test]
fn narrowing_a_decaln_screen_keeps_the_cursor_on_the_screen() {
    let mut buf = Buffer::new(10, 5).with_scrollback_limit(50);
    buf.screen_alignment_test();
    assert_eq!(cursor_xy(&buf), (0, 0));

    let _ = buf.set_size(4, 5, 0);

    let start = buf.visible_window_start(0);
    assert!(
        start > 0,
        "each filled row wraps, pushing the top out of view"
    );
    assert_cursor_in_window(&buf);
    assert_eq!(cursor_xy(&buf), (0, start));

    buf.insert_text(&text("Z"));
    assert_eq!(row_text(&buf, start), "ZEEE", "the write is on the screen");
}

// ── blank space below the cursor ─────────────────────────────────────────

/// A 10x6 primary screen with `A` and `B` on its first two rows, the cursor
/// after the `B`, and four never-written rows below.
fn two_lines_and_blank_padding() -> Buffer {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    line(&mut buf, "A");
    buf.insert_text(&text("B"));
    // Create the screen's remaining rows, then come back up.
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(1), Some(1));
    assert_eq!(buf.rows().len(), 6, "setup: every screen row exists");
    buf
}

#[test]
fn height_shrink_with_only_blank_space_below_drops_it_and_keeps_the_top_on_screen() {
    let mut buf = two_lines_and_blank_padding();
    let base = buf.row_base();

    let _ = buf.set_size(10, 3, 0);

    assert_eq!(buf.rows().len(), 2, "the blank padding rows are dropped");
    assert_eq!(buf.visible_window_start(0), 0, "no top line was pushed up");
    assert_eq!(all_row_text(&buf), ["A", "B"]);
    assert_eq!(cursor_xy(&buf), (1, 1), "the cursor keeps its line");
    assert_eq!(buf.row_base(), base, "nothing was evicted");
    assert_eq!(
        buf.scrollback_extent()
            .map(|(oldest, first)| first == oldest),
        Some(true),
        "scrollback is still empty"
    );
}

#[test]
fn narrowing_with_only_blank_space_below_drops_it() {
    let mut buf = two_lines_and_blank_padding();

    let _ = buf.set_size(4, 6, 0);

    assert_eq!(buf.rows().len(), 2, "the blank padding rows are dropped");
    assert_eq!(buf.visible_window_start(0), 0);
    assert_eq!(all_row_text(&buf), ["A", "B"]);
    assert_eq!(cursor_xy(&buf), (1, 1));
}

#[test]
fn blank_rows_the_cursor_sits_on_are_kept() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    line(&mut buf, "A");
    // The cursor row is itself a never-written row, with rows below it.
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(3), Some(3));

    let _ = buf.set_size(10, 4, 0);

    assert_eq!(
        buf.rows().len(),
        4,
        "rows 0..=3 stay, the cursor's is row 3"
    );
    assert_eq!(cursor_xy(&buf), (3, 3));
    assert_cursor_in_window(&buf);
}

// ── the screen that is not primary, and the height-grow path ─────────────

/// A 10x6 alternate screen whose row `i` reads `A{i}`, cursor at row 0.
fn alternate_screen_with_six_rows() -> Buffer {
    let mut buf = Buffer::new(10, 6);
    buf.enter_fresh_alternate();
    for i in 0..6 {
        buf.set_cursor_pos(Some(0), Some(i));
        buf.insert_text(&text(&format!("A{i}")));
    }
    buf.set_cursor_pos(Some(2), Some(0));
    assert_eq!(buf.rows().len(), 6);
    buf
}

#[test]
fn alternate_screen_height_shrink_keeps_the_bottom_rows_and_is_unchanged() {
    let mut buf = alternate_screen_with_six_rows();

    let _ = buf.set_size(10, 3, 0);

    assert_eq!(
        all_row_text(&buf),
        ["A3", "A4", "A5"],
        "the bottom rows stay"
    );
    assert_eq!(
        cursor_xy(&buf),
        (2, 0),
        "the cursor's row left the screen, so it saturates at the top row"
    );
}

#[test]
fn alternate_screen_blank_rows_below_the_cursor_are_not_reclaimed() {
    let mut buf = Buffer::new(10, 6);
    buf.enter_fresh_alternate();
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(4), Some(0));

    let _ = buf.set_size(10, 4, 0);

    assert_eq!(
        buf.rows().len(),
        4,
        "an alternate screen always has height rows"
    );
    assert_eq!(cursor_xy(&buf), (4, 0));
}

#[test]
fn alternate_screen_width_change_clips_without_moving_the_cursor() {
    let mut buf = alternate_screen_with_six_rows();
    buf.set_cursor_pos(Some(8), Some(1));

    let _ = buf.set_size(5, 6, 0);

    assert_eq!(buf.rows().len(), 6, "no reflow, so no extra rows");
    assert_eq!(
        all_row_text(&buf),
        ["A0", "A1", "A2", "A3", "A4", "A5"],
        "rows are clipped, never wrapped"
    );
    assert_eq!(cursor_xy(&buf), (4, 1), "column clamped, row unchanged");
}

#[test]
fn height_grow_still_reveals_scrollback_with_the_cursor_on_the_bottom_row() {
    let mut buf = six_numbered_lines();
    let _ = buf.set_size(10, 3, 0);
    // Shrunk with the cursor on the last row: it is already on screen.
    assert_eq!(cursor_xy(&buf), (2, 5));

    let _ = buf.set_size(10, 5, 0);

    assert_eq!(buf.visible_window_start(0), 1);
    assert_eq!(cursor_xy(&buf), (2, 5), "the cursor keeps its line");
    assert_eq!(all_row_text(&buf), ["L0", "L1", "L2", "L3", "L4", "L5"]);
}

// ── row numbers popped with the padding are not aliased ──────────────────

#[test]
fn a_prompt_mark_on_a_dropped_row_is_forgotten_not_reissued_after_a_narrowing() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    line(&mut buf, "A");
    buf.set_cursor_pos(Some(0), Some(5));
    // A mark on a never-written row below the cursor, which the resize drops.
    buf.set_cursor_pos(Some(0), Some(3));
    buf.mark_prompt_row();
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.prompt_rows().len(), 1, "setup: the mark exists");

    let _ = buf.set_size(4, 6, 0);
    assert!(buf.prompt_rows().is_empty(), "the mark's row is gone");

    // Output that re-creates rows must not bring the mark back to life.
    buf.set_cursor_pos(Some(0), Some(5));
    assert_eq!(buf.rows().len(), 6);
    assert_eq!(buf.prompt_rows(), []);
}

#[test]
fn a_remap_sends_a_dropped_row_past_the_end_not_onto_a_new_row() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    line(&mut buf, "A");
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(0));
    let kept = buf.row_base();
    let dropped = RowNumber::new(kept.get() + 4);

    let _ = buf.set_size(4, 6, 0);
    let remap = buf.take_reflow_remap().expect("the width changed");

    assert_eq!(buf.rows().len(), 2, "A and the row its line feed made stay");
    assert!(remap.map_start(kept).is_some(), "a kept row is translated");
    assert_eq!(remap.map_start(dropped), None, "a dropped row has no home");
    let next = buf.next_row_number();
    let mapped = remap.follow_cell(dropped, 0);
    let crate::buffer::reflow_remap::MappedCell::At(row, _) = mapped else {
        panic!("a row past the end is followed, not lost: {mapped:?}");
    };
    assert!(
        row >= next,
        "{row:?} must lie past the last row ({next:?}), not name an existing row"
    );
}

/// Store an image `rows` cells tall and place it at buffer row `row`, column 0,
/// as kitty placement `instance`. Returns the image's id.
fn place(buf: &mut Buffer, instance: u64, row: usize, rows: usize) -> u64 {
    let id = next_image_id();
    buf.insert_image(InlineImage {
        id,
        pixels: Arc::from(vec![0u8; 8 * 16 * rows * 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 8,
        height_px: u32::try_from(16 * rows).unwrap(),
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    });
    buf.place_image_at(
        id,
        row,
        0,
        native_size(1, rows),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        instance,
        None,
    );
    id
}

fn has_placement(buf: &Buffer, instance: u64) -> bool {
    buf.placements()
        .get(PlacementInstance::from_raw(instance))
        .is_some()
}

/// A 10x6 primary screen with `A` on row 0, the cursor back on row 0 and the
/// rows below it never written.
fn one_line_over_blank_padding() -> Buffer {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    buf.insert_text(&text("A"));
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows().len(), 6, "setup: every screen row exists");
    buf
}

#[test]
fn a_placement_on_a_dropped_row_is_removed_by_a_narrowing_not_left_to_be_reissued() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);
    assert_eq!(buf.placements().len(), 1, "setup: the placement exists");

    let _ = buf.set_size(4, 6, 0);
    assert_eq!(buf.placements().len(), 0, "its origin row is gone");
    assert!(!buf.image_store.contains(id), "its image is freed");

    // Output that re-creates rows does not bring it back on another row.
    buf.set_cursor_pos(Some(0), Some(5));
    assert!(buf.resolved_placements().is_empty());
}

#[test]
fn height_shrink_removes_a_placement_on_a_dropped_row_and_frees_its_image() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);

    let _ = buf.set_size(10, 3, 0);

    assert_eq!(buf.rows().len(), 1, "the blank padding is dropped");
    assert!(!has_placement(&buf, 1), "its origin row is gone");
    assert!(!buf.image_store.contains(id), "its image is freed");

    // The next rows pushed under the old numbers carry no placement.
    buf.set_cursor_pos(Some(0), Some(2));
    buf.handle_lf();
    assert!(
        buf.rows().len() > 3,
        "the number the origin had is re-issued"
    );
    assert_eq!(buf.placements().len(), 0);
    assert!(buf.resolved_placements().is_empty());
}

#[test]
fn height_grow_removes_a_placement_on_a_dropped_row_and_frees_its_image() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);

    // The grow branch of the height change reclaims the padding itself.
    let _ = buf.resize_height(8, 0);

    assert_eq!(buf.rows().len(), 1, "the blank padding is dropped");
    assert!(!has_placement(&buf, 1), "its origin row is gone");
    assert!(!buf.image_store.contains(id), "its image is freed");

    buf.set_cursor_pos(Some(0), Some(2));
    assert!(buf.resolved_placements().is_empty());
}

#[test]
fn height_grow_through_set_size_removes_a_placement_on_a_dropped_row() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);

    let _ = buf.set_size(10, 8, 0);

    assert!(!has_placement(&buf, 1));
    assert!(!buf.image_store.contains(id));
}

#[test]
fn placements_on_or_above_the_cursor_row_survive_the_reclaim() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    line(&mut buf, "A");
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(1));
    let above = place(&mut buf, 1, 0, 1);
    // Starts on the cursor's row and reaches over the rows that are dropped.
    let tall = place(&mut buf, 2, 1, 4);
    let dropped = place(&mut buf, 3, 4, 1);

    let _ = buf.set_size(10, 3, 0);

    assert_eq!(buf.rows().len(), 2, "only the blank padding is dropped");
    assert!(has_placement(&buf, 1), "above the cursor");
    assert!(has_placement(&buf, 2), "starts on the cursor's row");
    assert!(!has_placement(&buf, 3), "starts on a dropped row");
    assert!(buf.image_store.contains(above));
    assert!(buf.image_store.contains(tall));
    assert!(!buf.image_store.contains(dropped));
}
