// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: [`ImagePlacementMode::FixedOrigin`] anchors an image at
//! screen row 0, column 0, clips it to the visible screen, and neither scrolls
//! the buffer nor moves the cursor (sixel with scrolling off, DECSDM `?80 h`).

use std::sync::Arc;

use freminal_common::buffer_states::tchar::TChar;

use crate::buffer::images::native_size;
use crate::{
    buffer::{Buffer, ImagePlacementMode, PlaceImageRequest},
    image_store::{
        AnimationControl, ImageProtocol, InlineImage, next_image_id, next_placement_instance_id,
    },
    placement_store::{Placement, PlacementAnchor},
};
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

fn image(cols: usize, rows: usize) -> InlineImage {
    InlineImage {
        id: next_image_id(),
        pixels: Arc::new(vec![0u8; cols * rows * 4]),
        pixel_format: crate::image_store::ImagePixelFormat::Rgba8,
        width_px: u32::try_from(cols * 8).unwrap(),
        height_px: u32::try_from(rows * 16).unwrap(),
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

fn place_fixed(
    buf: &mut Buffer,
    cols: usize,
    rows: usize,
) -> (u64, crate::buffer::PlaceImageResult) {
    let img = image(cols, rows);
    let id = img.id;
    let result = buf.place_image(
        img,
        0,
        PlaceImageRequest {
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: next_placement_instance_id(),
            subcell_offset: None,
            mode: ImagePlacementMode::FixedOrigin,
            size: native_size(cols, rows),
        },
    );
    (id, result)
}

/// Fill `buf` with enough lines that the screen is full and scrollback exists.
fn fill_with_scrollback(buf: &mut Buffer, lines: usize) {
    for _ in 0..lines {
        buf.insert_text(&[TChar::Ascii(b'x')]);
        buf.handle_lf();
        buf.handle_cr();
    }
}

fn first_visible_row(buf: &Buffer) -> usize {
    buf.rows().len() - buf.height
}

/// The placement of image `id`.
fn placement_of(buf: &Buffer, id: u64) -> Placement {
    *buf.placements()
        .iter()
        .find(|p| p.key.image_id == id)
        .expect("the image has a placement")
}

#[test]
fn fixed_origin_anchors_at_screen_top_left_and_leaves_cursor_alone() {
    let mut buf = Buffer::new(20, 6);
    fill_with_scrollback(&mut buf, 15);
    buf.set_cursor_pos(Some(7), Some(3));
    let cursor_before = buf.cursor().pos;
    let rows_before = buf.rows().len();
    let base_before = buf.row_base();
    let top = first_visible_row(&buf);

    let (id, result) = place_fixed(&mut buf, 4, 2);

    assert_eq!(buf.cursor().pos, cursor_before, "cursor must not move");
    assert_eq!(buf.rows().len(), rows_before, "no row may be pushed");
    assert_eq!(buf.row_base(), base_before, "nothing may be evicted");
    assert_eq!(result.scroll_offset, 0);
    assert_eq!(result.origin_col, 0);
    assert_eq!(buf.row_index_of(result.origin_row), Some(top));

    let placement = placement_of(&buf, id);
    assert_eq!(
        placement.anchor,
        PlacementAnchor::Absolute {
            origin_row: result.origin_row,
            origin_col: 0,
        }
    );
    assert_eq!((placement.size.cols, placement.size.rows), (4, 2));
    assert_eq!(buf.image_cell_count, 0, "no cell carries an image");
    buf.debug_assert_invariants();
}

#[test]
fn fixed_origin_image_taller_than_screen_is_clipped_without_scrollback_growth() {
    let mut buf = Buffer::new(20, 4);
    fill_with_scrollback(&mut buf, 12);
    let rows_before = buf.rows().len();
    let base_before = buf.row_base();
    let top = first_visible_row(&buf);

    let (id, result) = place_fixed(&mut buf, 3, 10);

    assert_eq!(buf.rows().len(), rows_before, "scrollback must not grow");
    assert_eq!(buf.row_base(), base_before);
    let placement = placement_of(&buf, id);
    assert_eq!(
        placement.size.rows, 10,
        "the requested size is recorded; only the visible rows are drawn"
    );
    assert_eq!(buf.row_index_of(result.origin_row), Some(top));
    buf.debug_assert_invariants();
}

#[test]
fn fixed_origin_image_wider_than_screen_is_clipped_to_the_width() {
    let mut buf = Buffer::new(5, 4);
    fill_with_scrollback(&mut buf, 6);

    let (id, _) = place_fixed(&mut buf, 9, 1);

    assert_eq!(
        placement_of(&buf, id).size.cols,
        9,
        "the requested width is recorded; the screen clips it when drawn"
    );
    buf.debug_assert_invariants();
}

#[test]
fn fixed_origin_on_a_young_buffer_materialises_only_the_screen_rows_it_needs() {
    let mut buf = Buffer::new(10, 6);
    assert_eq!(buf.rows().len(), 1, "setup: a fresh buffer holds one row");

    let (id, _) = place_fixed(&mut buf, 2, 3);

    assert_eq!(buf.rows().len(), 3, "grown to the image height, no more");
    assert_eq!(placement_of(&buf, id).size.rows, 3);
    assert_eq!(buf.cursor().pos.y, 0);
    buf.debug_assert_invariants();
}

#[test]
fn fixed_origin_on_the_alternate_screen_stays_height_rows() {
    let mut buf = Buffer::new(10, 4);
    buf.enter_fresh_alternate();
    buf.set_cursor_pos(Some(5), Some(2));
    let cursor_before = buf.cursor().pos;

    let (id, _) = place_fixed(&mut buf, 3, 9);

    assert_eq!(buf.rows().len(), 4);
    assert_eq!(buf.cursor().pos, cursor_before);
    assert_eq!(placement_of(&buf, id).size.rows, 9);
    buf.debug_assert_invariants();
}

#[test]
fn fixed_origin_replacing_an_image_of_the_same_size_releases_the_old_one() {
    let mut buf = Buffer::new(10, 6);
    fill_with_scrollback(&mut buf, 10);

    let (first, _) = place_fixed(&mut buf, 5, 4);
    let (second, _) = place_fixed(&mut buf, 5, 4);

    assert_eq!(buf.placements().len(), 1, "only the new image remains");
    assert!(
        !buf.image_store().contains(first),
        "the replaced image is released"
    );
    assert!(buf.image_store().contains(second));
    buf.debug_assert_invariants();
}

#[test]
fn fixed_origin_deletes_a_sixel_it_overlaps_whole() {
    let mut buf = Buffer::new(10, 6);
    fill_with_scrollback(&mut buf, 10);

    let (first, _) = place_fixed(&mut buf, 5, 4);
    let (second, _) = place_fixed(&mut buf, 5, 1);

    // The new image overlaps row 0 of the old one: a placement cannot be
    // torn, so the old one goes whole, rows 1..4 included.
    assert_eq!(buf.placements().len(), 1);
    assert!(!buf.image_store().contains(first));
    assert!(buf.image_store().contains(second));
    buf.debug_assert_invariants();
}

#[test]
fn fixed_origin_leaves_an_inline_image_lower_on_the_screen_alone() {
    let mut buf = Buffer::new(20, 8);
    fill_with_scrollback(&mut buf, 20);
    buf.set_cursor_pos(Some(0), Some(5));
    let lower = image(3, 2);
    let lower_id = lower.id;
    let _ = buf.place_image(
        lower,
        0,
        PlaceImageRequest {
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: next_placement_instance_id(),
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: native_size(3, 2),
        },
    );
    assert_eq!(buf.placements().len(), 1, "setup: the inline image");
    let top = first_visible_row(&buf);
    for row in &mut buf.rows {
        row.dirty = false;
    }

    let (fixed_id, _) = place_fixed(&mut buf, 3, 2);

    assert_eq!(buf.placements().len(), 2, "both images are placed");
    assert!(
        buf.image_store().contains(lower_id),
        "the lower image is not under the fixed-origin one and must survive"
    );
    assert!(buf.image_store().contains(fixed_id));
    for (idx, row) in buf.rows().iter().enumerate() {
        let in_image = (top..top + 2).contains(&idx);
        assert_eq!(row.dirty, in_image, "row {idx} dirty flag");
    }
    buf.debug_assert_invariants();
}

/// Only the rows the image covers are dirtied (their cells are blanked with
/// the current format), and the placement store's generation moves.
#[test]
fn fixed_origin_damage_is_bounded_to_the_images_rows() {
    let mut buf = Buffer::new(10, 8);
    fill_with_scrollback(&mut buf, 20);
    let top = first_visible_row(&buf);
    for row in &mut buf.rows {
        row.dirty = false;
    }
    let before = buf.placements().generation();

    let (_, _) = place_fixed(&mut buf, 3, 2);

    for (idx, row) in buf.rows().iter().enumerate() {
        let in_image = (top..top + 2).contains(&idx);
        assert_eq!(row.dirty, in_image, "row {idx} dirty flag");
    }
    assert_ne!(buf.placements().generation(), before);
}

#[test]
fn inline_mode_still_scrolls_and_moves_the_cursor() {
    let mut buf = Buffer::new(10, 4);
    fill_with_scrollback(&mut buf, 6);
    buf.set_cursor_pos(Some(2), Some(3));
    let rows_before = buf.rows().len();

    let img = image(3, 3);
    let _ = buf.place_image(
        img,
        0,
        PlaceImageRequest {
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: native_size(3, 3),
        },
    );

    assert!(
        buf.rows().len() > rows_before,
        "inline placement grows rows"
    );
    assert_eq!(buf.cursor().pos.x, 0, "inline placement resets the column");
}

#[test]
fn fixed_origin_records_the_requested_size() {
    use crate::image_store::ImageSizeMode;
    use crate::placement_store::PlacementSize;

    let mut buf = Buffer::new(10, 4);
    let img = image(2, 2);
    let _ = buf.place_image(
        img,
        0,
        PlaceImageRequest {
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
            mode: ImagePlacementMode::FixedOrigin,
            size: PlacementSize {
                cols: 30,
                rows: 2,
                mode: ImageSizeMode::ExplicitRows,
            },
        },
    );

    // No cell is stamped; the placement keeps the size that was asked for
    // (clipped only when drawn), and its mode.
    assert_eq!(buf.image_cell_count, 0);
    let recorded = buf.placements().iter().next().unwrap().size;
    assert_eq!(
        recorded,
        PlacementSize {
            cols: 30,
            rows: 2,
            mode: ImageSizeMode::ExplicitRows,
        }
    );
}
