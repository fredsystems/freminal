// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: where the cursor goes after an inline placement, the room made for
//! the image, and what a placement clears.
//!
//! [`PlacementCursor::AfterRectangle`] (the kitty rule) moves the cursor right
//! by the image's columns and down by its rows, wrapping to column 0 past the
//! last column. When that row is past the bottom of the scroll region the
//! region scrolls up first and the cursor ends on the bottom margin; outside a
//! narrowed region the screen scrolls as line feeds do and the cursor ends on
//! the last row. Nothing outside the image's own rectangle is ever cleared.

use std::sync::Arc;

use freminal_common::buffer_states::{
    kitty_graphics::ImageUsageHint, row_number::RowNumber, tchar::TChar,
};

use crate::buffer::images::native_size;
use crate::{
    buffer::{Buffer, CursorPos, ImagePlacementMode, PlaceImageRequest, PlacementCursor},
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id},
    placement_store::{PlacementAnchor, PlacementInstance, RowClip},
};

fn image(cols: usize, rows: usize) -> InlineImage {
    InlineImage {
        id: next_image_id(),
        pixels: Arc::from(vec![0u8; cols * rows * 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: u32::try_from(cols * 8).unwrap(),
        height_px: u32::try_from(rows * 16).unwrap(),
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

/// A primary screen whose `height` rows all exist, one letter (`A`...) at the
/// start of each, with the cursor at the top left.
fn screen(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    letters(&mut buf, height);
    buf
}

/// A fresh alternate screen with a letter at the start of every row.
fn alt_screen(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.enter_fresh_alternate();
    letters(&mut buf, height);
    buf
}

fn letters(buf: &mut Buffer, height: usize) {
    for row in (0..height).rev() {
        buf.set_cursor_pos(Some(0), Some(row));
        buf.insert_text(&[TChar::Ascii(b'A' + u8::try_from(row).unwrap())]);
    }
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows.len(), height, "every screen row exists");
}

/// Place a `cols` x `rows` image of `protocol` at the cursor under the raw
/// placement instance `instance`, with the cursor rule `cursor`.
fn place(
    buf: &mut Buffer,
    protocol: ImageProtocol,
    instance: u64,
    (cols, rows): (usize, usize),
    cursor: PlacementCursor,
) {
    let _ = buf.place_image_with_cursor(
        image(cols, rows),
        0,
        PlaceImageRequest {
            protocol,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: instance,
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: native_size(cols, rows),
        },
        cursor,
    );
}

/// A kitty placement under the kitty cursor rule.
fn place_kitty(buf: &mut Buffer, instance: u64, cols: usize, rows: usize) {
    place(
        buf,
        ImageProtocol::Kitty,
        instance,
        (cols, rows),
        PlacementCursor::AfterRectangle,
    );
}

/// Record a placement of `cols` x `rows` cells with its top-left at row index
/// `row`, column `col`, without touching the cursor.
fn put_at(
    buf: &mut Buffer,
    instance: u64,
    (row, col): (usize, usize),
    (cols, rows): (usize, usize),
) {
    let image = image(cols, rows);
    let id = image.id;
    buf.insert_image(image);
    buf.place_image_at(
        id,
        row,
        col,
        native_size(cols, rows),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        instance,
        None,
    );
}

/// Where the placement `instance` is anchored: its origin row's retained
/// index and its origin column.
#[track_caller]
fn origin_of(buf: &Buffer, instance: u64) -> (usize, u32) {
    let placement = buf
        .placements()
        .get(PlacementInstance::from_raw(instance))
        .expect("the placement is stored");
    let PlacementAnchor::Absolute {
        origin_row,
        origin_col,
    } = placement.anchor
    else {
        panic!("expected an absolute anchor");
    };
    let index = origin_row
        .rows_after(buf.row_base())
        .expect("the origin row is not evicted");
    (index, origin_col)
}

#[track_caller]
fn rows_of(buf: &Buffer, instance: u64) -> u32 {
    buf.placements()
        .get(PlacementInstance::from_raw(instance))
        .expect("the placement is stored")
        .size
        .rows
}

fn cursor(buf: &Buffer) -> (usize, usize) {
    let pos = buf.cursor().pos;
    (pos.x, pos.y)
}

fn letter(buf: &Buffer, row: usize) -> Option<TChar> {
    buf.rows[row].cells().first().map(|cell| *cell.tchar())
}

/// The retained rows some placement still covers. A kitty placement stamps no
/// cell, so the rows come from the placements themselves.
fn image_rows(buf: &Buffer) -> Vec<usize> {
    let mut rows: Vec<usize> = Vec::new();
    for placement in buf.resolved_placements().iter() {
        let first = usize::try_from(placement.clip.top).unwrap();
        let end =
            usize::try_from(placement.size.rows.saturating_sub(placement.clip.bottom)).unwrap();
        for offset in first..end {
            if let Some(index) = buf
                .rows
                .index_of(placement.origin_row.saturating_add(offset))
            {
                rows.push(index);
            }
        }
    }
    rows.sort_unstable();
    rows.dedup();
    rows
}

fn assert_consistent(buf: &Buffer) {
    buf.debug_assert_invariants();
}

// ── the rule itself ─────────────────────────────────────────────────────────

#[test]
fn the_cursor_moves_right_by_the_columns_and_down_by_the_rows() {
    let mut buf = screen(20, 10);
    buf.set_cursor_pos(Some(3), Some(2));

    place_kitty(&mut buf, 1, 2, 3);

    assert_eq!(cursor(&buf), (5, 5));
    assert_eq!(origin_of(&buf, 1), (2, 3));
    assert_eq!(buf.rows.len(), 10, "room below: nothing scrolled");
    assert_consistent(&buf);
}

#[test]
fn a_rectangle_that_reaches_past_the_last_column_wraps_to_column_zero() {
    let mut buf = screen(10, 10);
    buf.set_cursor_pos(Some(8), Some(2));

    place_kitty(&mut buf, 1, 2, 2);

    assert_eq!(
        cursor(&buf),
        (0, 4),
        "column 10 is no column: wrap, same row"
    );
}

#[test]
fn a_rectangle_ending_on_the_last_column_leaves_the_cursor_on_it() {
    let mut buf = screen(10, 10);
    buf.set_cursor_pos(Some(7), Some(2));

    place_kitty(&mut buf, 1, 2, 2);

    assert_eq!(cursor(&buf), (9, 4));
}

#[test]
fn a_placement_taller_than_the_room_scrolls_the_primary_screen_by_the_overshoot() {
    let mut buf = screen(10, 5);
    buf.set_cursor_pos(Some(0), Some(3));
    let origin_number = buf.cursor_row_number();

    // Rows 3..=6: the cursor row below them is 7, three rows past the bottom.
    place_kitty(&mut buf, 1, 1, 4);

    assert_eq!(buf.rows.len() - 5, 3, "scrollback grew by the overshoot");
    assert_eq!(cursor(&buf), (1, buf.rows.len() - 1));
    assert_eq!(buf.cursor_screen_y(), 4, "the last screen row");
    assert_eq!(
        origin_number,
        RowNumber::new(3),
        "setup: the origin is the cursor's row"
    );
    assert_eq!(origin_of(&buf, 1), (3, 0), "recorded at its final row");
    assert_eq!(image_rows(&buf), vec![3, 4, 5, 6]);
    assert_consistent(&buf);
}

#[test]
fn a_placement_taller_than_the_room_scrolls_the_alternate_screen_by_the_overshoot() {
    let mut buf = alt_screen(10, 5);
    buf.set_cursor_pos(Some(0), Some(3));

    place_kitty(&mut buf, 1, 1, 4);

    assert_eq!(buf.rows.len(), 5, "no scrollback on the alternate screen");
    assert_eq!(cursor(&buf), (1, 4));
    assert_eq!(origin_of(&buf, 1), (0, 0), "its rows moved up three");
    assert_eq!(image_rows(&buf), vec![0, 1, 2, 3]);
    assert_consistent(&buf);
}

#[test]
fn a_placement_taller_than_the_whole_screen_ends_on_the_last_row() {
    let mut buf = screen(10, 5);
    buf.set_cursor_pos(Some(0), Some(2));

    place_kitty(&mut buf, 1, 1, 9);

    assert_eq!(cursor(&buf), (1, buf.rows.len() - 1));
    assert_eq!(buf.cursor_screen_y(), 4);
    assert_eq!(origin_of(&buf, 1), (2, 0), "its top rows are in scrollback");
    assert_eq!(image_rows(&buf).len(), 9);
    assert_consistent(&buf);
}

#[test]
fn a_placement_taller_than_the_alternate_screen_keeps_the_screen_exactly_tall() {
    let mut buf = alt_screen(10, 5);
    buf.set_cursor_pos(Some(0), Some(2));

    place_kitty(&mut buf, 1, 1, 9);

    assert_eq!(buf.rows.len(), 5);
    assert_eq!(cursor(&buf), (1, 4));
    assert_consistent(&buf);
}

// ── margins ─────────────────────────────────────────────────────────────────

/// A primary screen of 8 rows with the scroll region on rows 3 to 6 (1-based),
/// i.e. screen rows 2 to 5.
fn screen_with_region() -> Buffer {
    let mut buf = screen(10, 8);
    buf.set_scroll_region(3, 6);
    buf
}

#[test]
fn inside_a_scroll_region_the_region_scrolls_and_the_cursor_ends_on_the_bottom_margin() {
    let mut buf = screen_with_region();
    // A placement wholly inside the region moves with the scroll.
    put_at(&mut buf, 1, (5, 5), (1, 1));
    buf.set_cursor_pos(Some(0), Some(4));

    // Rows 4..=6 would end on row 7, two past the bottom margin (row 5).
    place_kitty(&mut buf, 2, 1, 3);

    assert_eq!(buf.rows.len(), 8, "the region scrolled in place");
    assert_eq!(cursor(&buf), (1, 5), "on the bottom margin");
    assert_eq!(
        origin_of(&buf, 2),
        (2, 0),
        "the image ends above the cursor"
    );
    assert_eq!(image_rows(&buf), vec![2, 3, 4]);
    assert_eq!(
        origin_of(&buf, 1),
        (3, 5),
        "the other placement moved up by the overshoot"
    );
    for (row, expected) in [(0, b'A'), (1, b'B'), (6, b'G'), (7, b'H')] {
        assert_eq!(
            letter(&buf, row),
            Some(TChar::Ascii(expected)),
            "row {row} is outside the region"
        );
    }
    assert_ne!(letter(&buf, 5), Some(TChar::Ascii(b'F')), "scrolled out");
    assert_consistent(&buf);
}

#[test]
fn inside_a_scroll_region_with_room_nothing_scrolls() {
    let mut buf = screen_with_region();
    buf.set_cursor_pos(Some(0), Some(2));

    place_kitty(&mut buf, 1, 1, 2);

    assert_eq!(cursor(&buf), (1, 4));
    assert_eq!(origin_of(&buf, 1), (2, 0));
    assert_eq!(
        letter(&buf, 5),
        Some(TChar::Ascii(b'F')),
        "region untouched"
    );
    assert_eq!(buf.rows.len(), 8);
}

#[test]
fn a_cursor_below_the_scroll_region_scrolls_the_screen_instead() {
    let mut buf = screen_with_region();
    buf.set_cursor_pos(Some(0), Some(6));

    // Rows 6..=8 and the cursor row 9: two rows past the last screen row.
    place_kitty(&mut buf, 1, 1, 3);

    assert_eq!(buf.rows.len(), 10, "the screen scrolled into scrollback");
    assert_eq!(cursor(&buf), (1, 9));
    assert_eq!(origin_of(&buf, 1), (6, 0));
    assert_eq!(
        letter(&buf, 2),
        Some(TChar::Ascii(b'C')),
        "the region did not scroll in place"
    );
    assert_eq!(letter(&buf, 5), Some(TChar::Ascii(b'F')));
}

#[test]
fn a_cursor_above_the_scroll_region_with_room_does_not_scroll() {
    let mut buf = screen_with_region();
    buf.set_cursor_pos(Some(0), Some(0));

    place_kitty(&mut buf, 1, 2, 2);

    assert_eq!(buf.rows.len(), 8);
    assert_eq!(cursor(&buf), (2, 2));
    assert_eq!(origin_of(&buf, 1), (0, 0));
}

/// The region is rows 2 to 5 (0-based) of a screen with no rows above it, so a
/// 9-row image's top row would be row -4: it cannot be numbered. The image is
/// placed at the region's top row with the rows below the bottom margin cut.
#[test]
fn a_placement_taller_than_the_scroll_region_falls_back_to_cutting_its_bottom() {
    let mut buf = screen_with_region();
    buf.set_cursor_pos(Some(0), Some(3));

    place_kitty(&mut buf, 1, 1, 9);

    assert_eq!(buf.rows.len(), 8, "no row was appended");
    assert_eq!(cursor(&buf), (1, 5), "on the bottom margin");
    assert_eq!(origin_of(&buf, 1), (2, 0), "at the region's top row");
    assert_eq!(rows_of(&buf, 1), 9, "the placement keeps its full size");
    let placed = buf
        .placements()
        .get(PlacementInstance::from_raw(1))
        .expect("stored");
    assert_eq!(placed.clip, RowClip { top: 0, bottom: 6 });
    assert_eq!(
        image_rows(&buf),
        vec![2, 3, 4],
        "the rows between the margins above the cursor's"
    );
    for (row, expected) in [(0, b'A'), (1, b'B')] {
        assert_eq!(letter(&buf, row), Some(TChar::Ascii(expected)));
    }
    assert_consistent(&buf);
}

// ── C=1 and the other rules ─────────────────────────────────────────────────

#[test]
fn unmoved_leaves_the_cursor_where_it_was_mid_screen() {
    let mut buf = screen(20, 10);
    buf.set_cursor_pos(Some(3), Some(2));

    place_unmoved(&mut buf, 1, 2, 3);

    assert_eq!(cursor(&buf), (3, 2));
    assert_eq!(origin_of(&buf, 1), (2, 3));
}

fn place_unmoved(buf: &mut Buffer, instance: u64, cols: usize, rows: usize) {
    place(
        buf,
        ImageProtocol::Kitty,
        instance,
        (cols, rows),
        PlacementCursor::Unmoved,
    );
}

#[test]
fn unmoved_makes_no_room_on_the_primary_screen() {
    let mut buf = screen(10, 5);
    buf.set_cursor_pos(Some(2), Some(3));

    // Rows 3..=8 on a screen that ends at row 4.
    place_unmoved(&mut buf, 1, 1, 6);

    assert_eq!(buf.rows.len(), 5, "no row appended, no scrollback");
    assert_eq!(cursor(&buf), (2, 3), "the cursor did not move");
    assert_eq!(origin_of(&buf, 1), (3, 2), "recorded at the cursor's row");
    assert_eq!(rows_of(&buf, 1), 6, "with its full size");
    assert_eq!(image_rows(&buf), vec![3, 4], "shown down to the last row");
    assert_eq!(
        letter(&buf, 0),
        Some(TChar::Ascii(b'A')),
        "nothing scrolled"
    );
    assert_consistent(&buf);
}

#[test]
fn unmoved_makes_no_room_on_the_alternate_screen() {
    let mut buf = alt_screen(10, 5);
    buf.set_cursor_pos(Some(2), Some(3));

    place_unmoved(&mut buf, 1, 1, 6);

    assert_eq!(buf.rows.len(), 5);
    assert_eq!(cursor(&buf), (2, 3));
    assert_eq!(origin_of(&buf, 1), (3, 2));
    assert_eq!(rows_of(&buf, 1), 6);
    assert_eq!(
        letter(&buf, 0),
        Some(TChar::Ascii(b'A')),
        "nothing scrolled"
    );
    assert_consistent(&buf);
}

#[test]
fn unmoved_inside_a_scroll_region_does_not_scroll_it() {
    let mut buf = screen_with_region();
    buf.set_cursor_pos(Some(0), Some(4));

    place_unmoved(&mut buf, 1, 1, 3);

    assert_eq!(cursor(&buf), (0, 4));
    assert_eq!(origin_of(&buf, 1), (4, 0));
    assert_eq!(
        letter(&buf, 3),
        Some(TChar::Ascii(b'D')),
        "region untouched"
    );
    assert_eq!(buf.rows.len(), 8);
}

#[test]
fn restore_after_placing_still_makes_room_and_returns_the_cursor() {
    let mut buf = screen(10, 5);
    buf.set_cursor_pos(Some(2), Some(3));
    let row = buf.cursor_row_number();

    place(
        &mut buf,
        ImageProtocol::ITerm2,
        1,
        (1, 3),
        PlacementCursor::RestoreAfterPlacing,
    );

    assert!(buf.rows.len() > 5, "the screen scrolled into scrollback");
    assert_eq!(buf.cursor_row_number(), row, "on the same text row");
    assert_eq!(buf.cursor().pos.x, 2);
}

// ── a restored cursor is never left in scrollback ───────────────────────────

/// A 20x4 primary screen with the given scrollback limit that has `lines`
/// numbered lines written, every scrollback row compacted and compressed into
/// one block (what the idle tick leaves behind), and the cursor on the blank
/// row below the last line.
fn screen_over_compressed_scrollback(limit: usize, lines: usize) -> Buffer {
    let mut buf = Buffer::new(20, 4).with_scrollback_limit(limit);
    for i in 0..lines {
        let text: Vec<TChar> = format!("line{i:04}").bytes().map(TChar::Ascii).collect();
        buf.insert_text(&text);
        buf.handle_lf();
        buf.handle_cr();
    }
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let scrollback = buf.visible_window_start(0);
    assert!(buf.compress_scrollback_block(0, scrollback), "setup");
    assert!(
        buf.rows[0].is_evicted(),
        "setup: the oldest row is compressed"
    );
    buf
}

/// The cursor is on a row of the live window, that row can be written, and a
/// write there lands on it.
#[track_caller]
fn assert_cursor_on_screen_and_writable(buf: &mut Buffer) {
    let window_start = buf.visible_window_start(0);
    let CursorPos { x, y } = buf.cursor().pos;
    assert!(y >= window_start, "cursor row {y} is in scrollback");
    assert!(y < buf.rows.len(), "cursor row {y} is past the buffer");
    assert!(!buf.rows[y].is_evicted(), "cursor row {y} is compressed");
    buf.insert_text(&[TChar::Ascii(b'Z')]);
    assert_eq!(
        buf.rows[y].cells().get(x).map(|cell| *cell.tchar()),
        Some(TChar::Ascii(b'Z')),
        "the write landed on the cursor's row"
    );
}

#[test]
fn restore_after_placing_a_tall_image_keeps_the_cursor_on_screen_over_compressed_scrollback() {
    let mut buf = screen_over_compressed_scrollback(500, 60);

    // The cursor is on the bottom row, so ten image rows scroll the screen and
    // push the origin row above the live window.
    place(
        &mut buf,
        ImageProtocol::ITerm2,
        1,
        (2, 10),
        PlacementCursor::RestoreAfterPlacing,
    );

    assert_eq!(
        buf.cursor().pos.y,
        buf.visible_window_start(0),
        "the origin scrolled off the top, so the cursor stays on the top screen row"
    );
    assert_cursor_on_screen_and_writable(&mut buf);
    assert_consistent(&buf);
}

#[test]
fn restore_after_placing_at_full_scrollback_keeps_the_cursor_on_screen_over_compressed_scrollback()
{
    // 4 visible + 8 scrollback rows: the placement evicts the origin row
    // itself, so a restore by an index read before the placement (or one that
    // fell back to index 0) would name a compressed row.
    let mut buf = screen_over_compressed_scrollback(8, 60);
    let base_before = buf.row_base();

    place(
        &mut buf,
        ImageProtocol::ITerm2,
        1,
        (2, 10),
        PlacementCursor::RestoreAfterPlacing,
    );

    assert!(buf.row_base() > base_before, "setup: the placement evicts");
    assert_eq!(buf.cursor().pos.y, buf.visible_window_start(0));
    assert_cursor_on_screen_and_writable(&mut buf);
    assert_consistent(&buf);
}

#[test]
fn restore_after_placing_that_scrolls_by_less_than_the_screen_follows_the_text_row() {
    let mut buf = screen_over_compressed_scrollback(500, 60);
    buf.set_cursor_pos(Some(3), Some(2));
    let row = buf.cursor_row_number();

    // Screen rows 2..=4 plus the row below the image need two more rows than
    // the screen has, so it scrolls by two and the origin ends on screen row 0.
    place(
        &mut buf,
        ImageProtocol::ITerm2,
        1,
        (2, 3),
        PlacementCursor::RestoreAfterPlacing,
    );

    assert!(
        buf.visible_window_start(0) > 0,
        "setup: scrollback is above"
    );
    assert_eq!(buf.cursor_row_number(), row, "the cursor kept its text row");
    assert_eq!(buf.cursor().pos.x, 3);
    assert_cursor_on_screen_and_writable(&mut buf);
}

#[test]
fn unmoved_a_tall_image_at_the_bottom_neither_scrolls_nor_moves_the_cursor() {
    // `C=1`: the kitty rule never scrolls, so there is no position to restore.
    let mut buf = screen_over_compressed_scrollback(500, 60);
    let len_before = buf.rows.len();
    let base_before = buf.row_base();
    let cursor_before = buf.cursor().pos;
    let row_before = buf.cursor_row_number();

    place_unmoved(&mut buf, 1, 2, 10);

    assert_eq!(buf.rows.len(), len_before, "no row was appended");
    assert_eq!(buf.row_base(), base_before, "nothing was evicted");
    assert_eq!(buf.cursor().pos, cursor_before);
    assert_eq!(buf.cursor_row_number(), row_before);
    assert_cursor_on_screen_and_writable(&mut buf);
    assert_consistent(&buf);
}

#[test]
fn unmoved_a_tall_image_at_full_scrollback_neither_scrolls_nor_evicts() {
    let mut buf = screen_over_compressed_scrollback(8, 60);
    let len_before = buf.rows.len();
    let base_before = buf.row_base();
    let cursor_before = buf.cursor().pos;

    place_unmoved(&mut buf, 1, 2, 10);

    assert_eq!(buf.rows.len(), len_before);
    assert_eq!(buf.row_base(), base_before, "nothing was evicted");
    assert_eq!(buf.cursor().pos, cursor_before);
    assert_cursor_on_screen_and_writable(&mut buf);
    assert_consistent(&buf);
}

#[test]
fn below_image_still_parks_the_cursor_at_column_zero_of_the_row_below() {
    let mut buf = screen(20, 10);
    buf.set_cursor_pos(Some(3), Some(2));

    place(
        &mut buf,
        ImageProtocol::Sixel,
        1,
        (2, 3),
        PlacementCursor::BelowImage,
    );

    assert_eq!(cursor(&buf), (0, 5));
}

// ── nothing is cleared outside the image's rectangle ────────────────────────

#[test]
fn a_kitty_image_above_another_leaves_its_lower_rows_alone() {
    let mut buf = screen(10, 10);
    put_at(&mut buf, 1, (4, 0), (1, 4));
    assert_eq!(image_rows(&buf), vec![4, 5, 6, 7]);

    buf.set_cursor_pos(Some(0), Some(0));
    place_kitty(&mut buf, 2, 1, 2);

    assert_eq!(image_rows(&buf), vec![0, 1, 4, 5, 6, 7], "rows 4..=7 stay");
    assert!(
        buf.placements()
            .get(PlacementInstance::from_raw(1))
            .is_some(),
        "its placement stays in the store"
    );
    assert_consistent(&buf);
}

#[test]
fn a_sixel_image_above_a_kitty_image_leaves_its_lower_rows_alone() {
    let mut buf = screen(10, 10);
    put_at(&mut buf, 1, (4, 0), (1, 4));

    buf.set_cursor_pos(Some(0), Some(0));
    place(
        &mut buf,
        ImageProtocol::Sixel,
        2,
        (1, 2),
        PlacementCursor::BelowImage,
    );

    assert_eq!(image_rows(&buf), vec![0, 1, 4, 5, 6, 7]);
    assert!(
        buf.placements()
            .get(PlacementInstance::from_raw(1))
            .is_some()
    );
    assert_consistent(&buf);
}

#[test]
fn a_sixel_image_over_part_of_another_sixel_deletes_it_whole() {
    let mut buf = screen(10, 10);
    buf.set_cursor_pos(Some(0), Some(1));
    place(
        &mut buf,
        ImageProtocol::Sixel,
        1,
        (3, 3),
        PlacementCursor::BelowImage,
    );
    assert_eq!(buf.placements().len(), 1);

    // One cell of the old image is under the new one's rectangle.
    buf.set_cursor_pos(Some(2), Some(0));
    place(
        &mut buf,
        ImageProtocol::Sixel,
        2,
        (1, 2),
        PlacementCursor::BelowImage,
    );

    assert_eq!(buf.placements().len(), 1, "only the new placement is left");
    assert!(
        buf.placements()
            .get(PlacementInstance::from_raw(2))
            .is_some()
    );
    assert!(
        buf.placements()
            .get(PlacementInstance::from_raw(1))
            .is_none(),
        "the old placement is gone"
    );
    assert_eq!(buf.image_store().len(), 1, "and so is its image");
    assert_consistent(&buf);
}

#[test]
fn an_iterm2_image_over_part_of_a_sixel_deletes_it_whole() {
    let mut buf = screen(10, 10);
    buf.set_cursor_pos(Some(0), Some(1));
    place(
        &mut buf,
        ImageProtocol::Sixel,
        1,
        (3, 3),
        PlacementCursor::BelowImage,
    );

    buf.set_cursor_pos(Some(1), Some(2));
    place(
        &mut buf,
        ImageProtocol::ITerm2,
        2,
        (1, 1),
        PlacementCursor::BelowImage,
    );

    assert_eq!(buf.placements().len(), 1);
    assert!(
        buf.placements()
            .get(PlacementInstance::from_raw(2))
            .is_some(),
        "the iTerm2 placement is the one left"
    );
    assert_eq!(buf.image_store().len(), 1);
    assert_consistent(&buf);
}

// -- Placing an image the store already holds -------------------------------

fn request_for(instance: u64, (cols, rows): (usize, usize)) -> PlaceImageRequest {
    PlaceImageRequest {
        protocol: ImageProtocol::Kitty,
        image_number: None,
        placement_id: None,
        z_index: 0,
        source_crop: None,
        placement_instance: instance,
        subcell_offset: None,
        mode: ImagePlacementMode::Inline,
        size: native_size(cols, rows),
    }
}

#[test]
fn placing_a_stored_image_keeps_the_stored_arc_and_totals() {
    let mut buf = screen(10, 6);
    let stored = image(2, 2);
    let id = stored.id;
    buf.insert_image(stored);
    let before = Arc::clone(buf.image_store().get_shared(id).unwrap());
    let len_before = buf.image_store().len();
    let animation_before = buf.image_store().animation_bytes();

    let result = buf
        .place_stored_image_with_cursor(
            id,
            0,
            request_for(7_000_001, (2, 2)),
            PlacementCursor::AfterRectangle,
        )
        .expect("the image is stored");

    assert_eq!(result.placement_instance, 7_000_001);
    assert_eq!(buf.placements().len(), 1, "the placement is recorded");
    assert!(
        Arc::ptr_eq(&before, buf.image_store().get_shared(id).unwrap()),
        "the stored image is not replaced by a placement"
    );
    assert_eq!(buf.image_store().len(), len_before);
    assert_eq!(buf.image_store().animation_bytes(), animation_before);
}

#[test]
fn placing_a_stored_image_lands_where_placing_a_new_one_does() {
    let mut stored = screen(10, 6);
    let mut fresh = screen(10, 6);
    let img = image(3, 2);
    let id = img.id;
    stored.insert_image(img.clone());

    let from_store = stored
        .place_stored_image_with_cursor(
            id,
            0,
            request_for(7_000_002, (3, 2)),
            PlacementCursor::AfterRectangle,
        )
        .unwrap();
    let from_new = fresh.place_image_with_cursor(
        img,
        0,
        request_for(7_000_002, (3, 2)),
        PlacementCursor::AfterRectangle,
    );

    assert_eq!(from_store.origin_row, from_new.origin_row);
    assert_eq!(from_store.origin_col, from_new.origin_col);
    assert_eq!(stored.cursor.pos, fresh.cursor.pos);
}

#[test]
fn placing_an_unknown_image_id_changes_nothing() {
    let mut buf = screen(10, 6);
    let cursor = buf.cursor.pos;

    let result = buf.place_stored_image_with_cursor(
        u64::MAX - 3,
        0,
        request_for(7_000_003, (2, 2)),
        PlacementCursor::AfterRectangle,
    );

    assert!(result.is_none());
    assert!(buf.placements().is_empty());
    assert_eq!(buf.cursor.pos, cursor);
}
