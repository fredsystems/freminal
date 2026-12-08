// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Regression tests: narrowing the alternate screen deletes the sixel and
//! iTerm2 placements it clips away entirely.
//!
//! A placement that starts at or past the new width has nothing left to show,
//! so it is deleted with its image; one that only reaches past the new width
//! stays and is clipped when drawn. A kitty placement is never removed by a
//! resize.

use std::sync::Arc;

use crate::buffer::images::native_size;
use crate::{
    buffer::{Buffer, ImagePlacementMode, PlaceImageRequest},
    image_store::{
        AnimationControl, ImageProtocol, InlineImage, next_image_id, next_placement_instance_id,
    },
};
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

fn alt_buf(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.enter_fresh_alternate();
    buf
}

/// Place a `cols` x `rows` image with its top-left at screen `(col, row)`.
fn place_at(
    buf: &mut Buffer,
    protocol: ImageProtocol,
    col: usize,
    row: usize,
    cols: usize,
    rows: usize,
) -> u64 {
    let image = InlineImage {
        id: next_image_id(),
        pixels: Arc::from(vec![0u8; cols * rows * 4]),
        pixel_format: crate::image_store::ImagePixelFormat::Rgba8,
        width_px: u32::try_from(cols * 8).unwrap(),
        height_px: u32::try_from(rows * 16).unwrap(),
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    };
    let id = image.id;
    buf.set_cursor_pos(Some(col), Some(row));
    let _ = buf.place_image(
        image,
        0,
        PlaceImageRequest {
            protocol,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: next_placement_instance_id(),
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: native_size(cols, rows),
        },
    );
    id
}

#[test]
fn width_shrink_keeps_a_partly_clipped_placement() {
    let mut buf = alt_buf(10, 5);
    let id = place_at(&mut buf, ImageProtocol::Sixel, 0, 0, 6, 2);
    assert_eq!(buf.placements().len(), 1);

    // Columns 4 and 5 of both image rows are clipped; the rest still shows.
    let _ = buf.set_size(4, 5, 0);

    assert_eq!(buf.placements().len(), 1);
    assert!(
        buf.image_store().contains(id),
        "an image that still shows is kept"
    );
    buf.debug_assert_invariants();
}

#[test]
fn width_shrink_deletes_a_sixel_clipped_away_entirely() {
    let mut buf = alt_buf(10, 5);
    let id = place_at(&mut buf, ImageProtocol::Sixel, 6, 0, 3, 2);
    assert!(buf.image_store().contains(id));

    let _ = buf.set_size(5, 5, 0);

    assert!(buf.placements().is_empty());
    assert!(
        !buf.image_store().contains(id),
        "a Sixel image with nothing left to show must be freed"
    );
    buf.debug_assert_invariants();
}

#[test]
fn width_shrink_deletes_only_the_images_that_were_clipped_away() {
    let mut buf = alt_buf(10, 5);
    let gone = place_at(&mut buf, ImageProtocol::ITerm2, 7, 0, 2, 1);
    let kept = place_at(&mut buf, ImageProtocol::ITerm2, 0, 2, 2, 1);
    assert_eq!(buf.placements().len(), 2);

    let _ = buf.set_size(6, 5, 0);

    assert_eq!(buf.placements().len(), 1);
    assert!(!buf.image_store().contains(gone));
    assert!(buf.image_store().contains(kept));
}

#[test]
fn width_shrink_keeps_a_kitty_placement_and_its_data() {
    let mut buf = alt_buf(10, 5);
    let id = place_at(&mut buf, ImageProtocol::Kitty, 6, 0, 3, 1);
    assert_eq!(buf.placements().len(), 1);

    let _ = buf.set_size(5, 5, 0);

    assert_eq!(
        buf.placements().len(),
        1,
        "a kitty placement is not removed by a resize"
    );
    assert!(buf.image_store().contains(id), "and its data stays");
}

#[test]
fn width_grow_and_unchanged_width_leave_placements_alone() {
    let mut buf = alt_buf(10, 5);
    let id = place_at(&mut buf, ImageProtocol::Sixel, 7, 0, 3, 1);
    assert_eq!(buf.placements().len(), 1);

    let _ = buf.set_size(20, 5, 0);
    assert_eq!(buf.placements().len(), 1);

    let _ = buf.set_size(20, 8, 0);
    assert_eq!(buf.placements().len(), 1);
    assert!(buf.image_store().contains(id));
}

#[test]
fn width_shrink_with_no_images_is_unaffected() {
    let mut buf = alt_buf(10, 5);
    let _ = buf.set_size(4, 5, 0);
    assert!(buf.placements().is_empty());
    buf.debug_assert_invariants();
}
