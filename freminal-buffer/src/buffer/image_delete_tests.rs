// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: removing placements by selector acts on the placement store, by
//! geometry or by identity, and never through the cells.
//!
//! A placement is one display of an image (`image_id` + `placement_instance`).
//! The kitty delete targets `d=a`, `d=p`, `d=c`, `d=x`, `d=y` and `d=z` delete
//! "all placements that intersect" a cell, column or row, so a second
//! placement of the same image elsewhere must survive. A geometric selector
//! judges a placement at its resolved position, after its row clip, whether or
//! not any cell still carries it.

use std::sync::Arc;

use crate::buffer::images::native_size;
use crate::{
    buffer::{Buffer, ImagePlacementMode, PlaceImageRequest},
    image_store::{
        AnimationControl, FIRST_AUTO_IMAGE_ID, ImagePixelFormat, ImageProtocol, ImageSizeMode,
        InlineImage,
    },
    placement_store::{
        MAX_PLACEMENTS_PER_SCREEN, MAX_VIRTUAL_PLACEMENTS_PER_SCREEN, Placement, PlacementAnchor,
        PlacementEvictions, PlacementInstance, PlacementKey, PlacementSelector, PlacementSize,
        PlacementsGeneration, RemovalCause, RemovedPlacement, RemovedPlacements, RowClip,
        VirtualPolicy,
    },
};
use freminal_common::buffer_states::{
    kitty_graphics::ImageUsageHint, row_number::RowNumber, tchar::TChar,
};

fn alt_buf(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.enter_fresh_alternate();
    buf
}

/// Place a `cols` x `rows` display of image `id` as placement `instance` with
/// its top-left at `(col, row)`.
fn place(
    buf: &mut Buffer,
    protocol: ImageProtocol,
    id: u64,
    instance: u64,
    (col, row): (usize, usize),
    (cols, rows): (usize, usize),
) {
    let image = InlineImage {
        id,
        pixels: Arc::from(vec![0u8; cols * rows * 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: u32::try_from(cols * 8).unwrap(),
        height_px: u32::try_from(rows * 16).unwrap(),
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    };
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
            placement_instance: instance,
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: native_size(cols, rows),
        },
    );
}

fn assert_consistent(buf: &Buffer) {
    buf.debug_assert_invariants();
}

/// Remove by `selector`, leaving virtual placements alone.
fn remove(buf: &mut Buffer, selector: PlacementSelector) -> RemovedPlacements {
    buf.remove_placements_matching(selector, VirtualPolicy::Keep)
}

fn instances(buf: &Buffer) -> Vec<u64> {
    buf.placements().iter().map(|p| p.instance.get()).collect()
}

/// Image 7 displayed twice: placement 1 (2x2 at the top-left) and placement 2
/// (2x1 at columns 6-7 of row 4).
fn two_placements_of_one_image() -> Buffer {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (2, 2));
    place(&mut buf, ImageProtocol::Kitty, 7, 2, (6, 4), (2, 1));
    assert_eq!(instances(&buf), vec![1, 2]);
    buf
}

// ----- by cell, column, row -------------------------------------------------

#[test]
fn at_cell_removes_only_the_placement_under_the_cell() {
    let mut buf = two_placements_of_one_image();

    // A cell that is not the placement's origin.
    let removed = remove(&mut buf, PlacementSelector::AtCell { col: 1, row: 1 });

    assert_eq!(removed.real.len(), 1);
    assert_eq!(removed.real[0].placement.instance.get(), 1);
    assert_eq!(removed.real[0].cause, RemovalCause::Selected);
    assert_eq!(instances(&buf), vec![2], "placement 2 kept");
    assert!(
        buf.image_store().is_empty() || buf.image_store().contains(7),
        "the buffer never touches image data"
    );
}

#[test]
fn at_cell_on_an_empty_or_out_of_range_cell_removes_nothing() {
    let mut buf = two_placements_of_one_image();

    for (col, row) in [(3, 3), (9, 0), (0, 99), (usize::MAX, usize::MAX)] {
        let removed = remove(&mut buf, PlacementSelector::AtCell { col, row });
        assert!(removed.is_empty(), "cell ({col},{row})");
    }

    assert_eq!(instances(&buf), vec![1, 2]);
}

#[test]
fn at_cell_with_z_requires_the_z_to_match() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (2, 2));

    let wrong = remove(
        &mut buf,
        PlacementSelector::AtCellWithZ {
            col: 1,
            row: 1,
            z: 3,
        },
    );
    assert!(wrong.is_empty());
    assert_eq!(instances(&buf), vec![1]);

    let right = remove(
        &mut buf,
        PlacementSelector::AtCellWithZ {
            col: 1,
            row: 1,
            z: 0,
        },
    );
    assert_eq!(right.real.len(), 1);
    assert!(buf.placements().is_empty());
}

#[test]
fn in_column_removes_every_placement_whose_footprint_includes_the_column() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (2, 2)); // cols 0-1
    place(&mut buf, ImageProtocol::Kitty, 8, 2, (1, 4), (3, 1)); // cols 1-3
    place(&mut buf, ImageProtocol::Kitty, 9, 3, (6, 2), (2, 1)); // cols 6-7
    assert_eq!(instances(&buf), vec![1, 2, 3]);

    let removed = remove(&mut buf, PlacementSelector::InColumn(1));

    assert_eq!(removed.real.len(), 2);
    assert_eq!(instances(&buf), vec![3], "col 6-7 kept");
}

#[test]
fn in_column_spares_another_placement_of_the_same_image() {
    let mut buf = two_placements_of_one_image();

    let _ = remove(&mut buf, PlacementSelector::InColumn(0));

    assert_eq!(
        instances(&buf),
        vec![2],
        "placement 2 does not touch column 0"
    );
}

#[test]
fn in_row_removes_every_placement_that_shows_the_row() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (2, 2)); // rows 0-1
    place(&mut buf, ImageProtocol::Kitty, 8, 2, (5, 1), (2, 2)); // rows 1-2
    place(&mut buf, ImageProtocol::Kitty, 9, 3, (0, 4), (2, 1)); // row 4
    assert_eq!(instances(&buf), vec![1, 2, 3]);

    // Row 1 is shown by both of the first two placements; each goes whole.
    let removed = remove(&mut buf, PlacementSelector::InRow(1));

    assert_eq!(removed.real.len(), 2);
    assert_eq!(instances(&buf), vec![3]);
}

#[test]
fn in_row_spares_another_placement_of_the_same_image() {
    let mut buf = two_placements_of_one_image();

    let _ = remove(&mut buf, PlacementSelector::InRow(0));

    assert_eq!(instances(&buf), vec![2]);
}

#[test]
fn in_row_out_of_range_removes_nothing() {
    let mut buf = two_placements_of_one_image();
    assert!(remove(&mut buf, PlacementSelector::InRow(99)).is_empty());
    assert_eq!(instances(&buf), vec![1, 2]);
}

#[test]
fn a_sixel_placement_is_removed_like_any_other_and_its_data_is_left() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Sixel, 21, 1, (0, 0), (2, 1));
    place(&mut buf, ImageProtocol::Sixel, 22, 2, (5, 2), (2, 1));
    assert_eq!(instances(&buf), vec![1, 2]);

    let removed = remove(&mut buf, PlacementSelector::AtCell { col: 0, row: 0 });

    assert_eq!(removed.image_ids(), vec![21]);
    assert_eq!(instances(&buf), vec![2]);
    assert_consistent(&buf);
    assert!(
        buf.image_store().contains(21),
        "freeing image data is the caller's decision"
    );
    assert_eq!(buf.images_without_placements(&[21, 22]), vec![21]);
}

#[test]
fn a_placement_with_text_written_over_it_is_still_found_by_a_covered_cell() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (3, 2));
    // Text over a covered cell is written to that cell; the placement stays.
    buf.set_cursor_pos(Some(1), Some(0));
    buf.insert_text(&[TChar::Ascii(b'x')]);
    assert_eq!(
        instances(&buf),
        vec![1],
        "text does not delete the placement"
    );

    let removed = remove(&mut buf, PlacementSelector::AtCell { col: 1, row: 0 });

    assert_eq!(removed.real.len(), 1, "found through the store");
    assert!(buf.placements().is_empty());
    buf.debug_assert_invariants();
}

// ----- by z ------------------------------------------------------------------

#[test]
fn with_z_removes_every_placement_with_that_z_anywhere() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (1, 1));
    place(&mut buf, ImageProtocol::Kitty, 8, 2, (3, 3), (1, 1));
    let second = PlacementInstance::from_raw(2);
    let _ = buf.placements.update(second, |p| p.z_index = 5);

    let removed = remove(&mut buf, PlacementSelector::WithZ(5));

    assert_eq!(removed.image_ids(), vec![8]);
    assert_eq!(instances(&buf), vec![1]);
}

// ----- by window position ----------------------------------------------------

/// A 10 x 4 primary screen scrolled until `visible_window_start` is positive,
/// and the row number of the window's first row.
fn scrolled_buffer() -> (Buffer, RowNumber) {
    let mut buf = Buffer::new(10, 4);
    for n in 0..12 {
        buf.insert_text(&[TChar::Ascii(b'a' + (n % 26))]);
        buf.handle_lf();
        buf.handle_cr();
    }
    let first = buf.rows.number_of(buf.visible_window_start(0));
    assert!(first > RowNumber::new(4), "setup: scrollback exists");
    (buf, first)
}

/// Record an absolutely anchored kitty placement of `image_id` with its
/// top-left on row `row` and column `col`, `cols` x `rows` cells large.
fn put_at(
    buf: &mut Buffer,
    image_id: u64,
    row: RowNumber,
    col: u32,
    (cols, rows): (u32, u32),
) -> PlacementInstance {
    let placement = Placement {
        key: PlacementKey {
            image_id,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::Absolute {
            origin_row: row,
            origin_col: col,
        },
        size: PlacementSize {
            cols,
            rows,
            mode: ImageSizeMode::ExplicitCells,
        },
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    };
    buf.placements.insert(placement).unwrap().instance
}

#[test]
fn visible_or_below_takes_a_placement_straddling_the_top_and_one_below_the_screen() {
    let (mut buf, first) = scrolled_buffer();
    // Rows `first - 1` and `first` of a three-row placement: straddles the top.
    let straddling = put_at(&mut buf, 1, first.checked_offset(-1).unwrap(), 0, (2, 3));
    // Wholly below the screen (the window is four rows tall).
    let below = put_at(&mut buf, 2, first.saturating_add(6), 0, (2, 1));
    // Wholly in the scrollback: its last row is the one above the window.
    let scrolled_off = put_at(&mut buf, 3, first.checked_offset(-3).unwrap(), 0, (2, 3));

    let removed = remove(&mut buf, PlacementSelector::VisibleOrBelow);

    let gone: Vec<PlacementInstance> = removed.real.iter().map(|r| r.placement.instance).collect();
    assert!(gone.contains(&straddling), "touches the screen's top row");
    assert!(gone.contains(&below), "below the screen counts");
    assert!(
        !gone.contains(&scrolled_off) && buf.placements().get(scrolled_off).is_some(),
        "wholly in the scrollback stays"
    );
}

#[test]
fn visible_or_below_honours_a_scroll_clip() {
    let (mut buf, first) = scrolled_buffer();
    // Three rows starting two rows above the window, the top two clipped away:
    // only its last row, on the first window row, is still shown.
    let shown = put_at(&mut buf, 1, first.checked_offset(-2).unwrap(), 0, (1, 3));
    let _ = buf.placements.update(shown, |p| {
        p.clip = RowClip { top: 2, bottom: 0 };
    });
    // The same rectangle with its bottom two clipped: shows only scrollback.
    let hidden = put_at(&mut buf, 2, first.checked_offset(-2).unwrap(), 0, (1, 3));
    let _ = buf.placements.update(hidden, |p| {
        p.clip = RowClip { top: 0, bottom: 2 };
    });

    let _ = remove(&mut buf, PlacementSelector::VisibleOrBelow);

    assert!(buf.placements().get(shown).is_none());
    assert!(buf.placements().get(hidden).is_some());
}

#[test]
fn screen_coordinates_are_those_of_the_unscrolled_window() {
    let (mut buf, first) = scrolled_buffer();
    let top = put_at(&mut buf, 1, first, 4, (2, 1));
    let second_row = put_at(&mut buf, 2, first.saturating_add(1), 4, (2, 1));

    // Screen row 1 is the window's second row, whatever the scrollback depth.
    let removed = remove(&mut buf, PlacementSelector::AtCell { col: 5, row: 1 });

    assert_eq!(removed.real.len(), 1);
    assert_eq!(removed.real[0].placement.instance, second_row);
    assert!(buf.placements().get(top).is_some());
}

#[test]
fn a_relative_child_is_judged_at_its_resolved_position_not_its_parents() {
    let (mut buf, first) = scrolled_buffer();
    // The parent is in the scrollback; the child sits four rows below it,
    // which is the window's second row.
    let parent = put_at(&mut buf, 1, first.checked_offset(-3).unwrap(), 0, (1, 1));
    let child = buf
        .placements
        .insert(Placement {
            key: PlacementKey {
                image_id: 2,
                placement_id: 0,
            },
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor: PlacementAnchor::RelativeToPlacement { parent, h: 2, v: 4 },
            size: PlacementSize {
                cols: 1,
                rows: 1,
                mode: ImageSizeMode::ExplicitCells,
            },
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        })
        .unwrap()
        .instance;

    // Its own cell: column 2, window row 1.
    let removed = remove(&mut buf, PlacementSelector::AtCell { col: 2, row: 1 });

    assert_eq!(removed.real.len(), 1);
    assert_eq!(removed.real[0].placement.instance, child);
    assert_eq!(removed.real[0].cause, RemovalCause::Selected);
    assert!(
        buf.placements().get(parent).is_some(),
        "the parent is in the scrollback and stays"
    );

    // And `VisibleOrBelow` takes a child on screen while its parent stays.
    let (mut buf, first) = scrolled_buffer();
    let parent = put_at(&mut buf, 1, first.checked_offset(-3).unwrap(), 0, (1, 1));
    let _ = buf.placements.insert(Placement {
        key: PlacementKey {
            image_id: 2,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::RelativeToPlacement { parent, h: 0, v: 4 },
        size: PlacementSize {
            cols: 1,
            rows: 1,
            mode: ImageSizeMode::ExplicitCells,
        },
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    });
    let removed = remove(&mut buf, PlacementSelector::VisibleOrBelow);
    assert_eq!(removed.image_ids(), vec![2]);
    assert!(buf.placements().get(parent).is_some());
}

// ----- cascades --------------------------------------------------------------

#[test]
fn removing_a_parent_reports_its_children_as_cascaded() {
    let mut buf = alt_buf(10, 6);
    // An instance the mint cannot hand out to the child.
    place(&mut buf, ImageProtocol::Kitty, 7, 1_000_000, (0, 0), (2, 2));
    let parent = PlacementInstance::from_raw(1_000_000);
    buf.insert_image(InlineImage {
        id: 8,
        pixels: Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 1,
        height_px: 1,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    });
    let child = buf
        .place_relative_image(Placement {
            key: PlacementKey {
                image_id: 8,
                placement_id: 0,
            },
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor: PlacementAnchor::RelativeToPlacement { parent, h: 4, v: 3 },
            size: PlacementSize {
                cols: 1,
                rows: 1,
                mode: ImageSizeMode::ExplicitCells,
            },
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        })
        .unwrap()
        .instance;
    assert_eq!(buf.placements().len(), 2, "the parent and its child");

    let removed = remove(&mut buf, PlacementSelector::Image(7));

    let causes: Vec<(u64, RemovalCause)> = removed
        .real
        .iter()
        .map(|r| (r.placement.key.image_id, r.cause))
        .collect();
    assert_eq!(
        causes,
        vec![(7, RemovalCause::Selected), (8, RemovalCause::Cascaded)]
    );
    assert!(removed.cascaded_image_ids().contains(&8));
    assert!(!removed.cascaded_image_ids().contains(&7));
    assert!(buf.placements().get(child).is_none());
    assert_consistent(&buf);
}

// ----- identity --------------------------------------------------------------

/// Two named virtual placements of image 7 (ids 1 and 2) and one of image 8.
fn buffer_with_virtuals() -> Buffer {
    let mut buf = alt_buf(10, 6);
    let size = PlacementSize {
        cols: 2,
        rows: 2,
        mode: ImageSizeMode::ExplicitCells,
    };
    for (image_id, placement_id) in [(7, 1), (7, 2), (8, 1)] {
        let _ = buf.register_virtual_placement(
            PlacementKey {
                image_id,
                placement_id,
            },
            size,
            0,
        );
    }
    buf
}

#[test]
fn identity_selectors_remove_virtual_placements_only_when_asked() {
    let mut buf = buffer_with_virtuals();
    let by_image = PlacementSelector::Image(7);

    let kept = buf.remove_placements_matching(by_image, VirtualPolicy::Keep);
    assert!(kept.is_empty());
    assert_eq!(buf.placements().virtual_len(), 3);

    let removed = buf.remove_placements_matching(by_image, VirtualPolicy::AlsoRemove);
    assert_eq!(removed.real, Vec::<RemovedPlacement>::new());
    assert_eq!(removed.virtuals.len(), 2);
    assert_eq!(removed.image_ids(), vec![7]);
    assert_eq!(buf.placements().virtual_len(), 1);
}

#[test]
fn a_key_selector_removes_only_that_virtual_placement_and_an_unnamed_key_none() {
    let mut buf = buffer_with_virtuals();
    let key = |image_id, placement_id| PlacementKey {
        image_id,
        placement_id,
    };

    let unnamed = buf
        .remove_placements_matching(PlacementSelector::Key(key(7, 0)), VirtualPolicy::AlsoRemove);
    assert!(unnamed.is_empty(), "an unnamed key names nothing");

    let removed = buf
        .remove_placements_matching(PlacementSelector::Key(key(7, 2)), VirtualPolicy::AlsoRemove);
    assert_eq!(removed.virtuals.len(), 1);
    assert_eq!(removed.virtuals[0].key, key(7, 2));
    assert!(buf.virtual_placement_for(7, 1).is_some());
    assert!(buf.virtual_placement_for(8, 1).is_some());
}

#[test]
fn geometric_selectors_never_remove_virtual_placements() {
    let mut buf = buffer_with_virtuals();
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (2, 2));

    for selector in [
        PlacementSelector::VisibleOrBelow,
        PlacementSelector::AtCell { col: 0, row: 0 },
        PlacementSelector::InColumn(0),
        PlacementSelector::InRow(0),
        PlacementSelector::WithZ(0),
    ] {
        let removed = buf.remove_placements_matching(selector, VirtualPolicy::AlsoRemove);
        assert!(removed.virtuals.is_empty(), "{selector:?}");
    }

    assert_eq!(buf.placements().virtual_len(), 3);
}

#[test]
fn an_image_range_selects_every_placement_of_the_images_in_it_virtual_ones_included() {
    let mut buf = buffer_with_virtuals();
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (1, 1));
    place(&mut buf, ImageProtocol::Kitty, 8, 2, (3, 3), (1, 1));
    place(&mut buf, ImageProtocol::Kitty, 9, 3, (5, 4), (1, 1));

    let removed = buf.remove_placements_matching(
        PlacementSelector::ImagesInRange { first: 7, last: 8 },
        VirtualPolicy::AlsoRemove,
    );

    assert_eq!(removed.real.len(), 2);
    assert_eq!(removed.virtuals.len(), 3);
    assert_eq!(instances(&buf), vec![3]);
}

#[test]
fn an_empty_or_inverted_image_range_selects_nothing() {
    let mut buf = buffer_with_virtuals();
    let removed = buf.remove_placements_matching(
        PlacementSelector::ImagesInRange { first: 9, last: 3 },
        VirtualPolicy::AlsoRemove,
    );
    assert!(removed.is_empty());
}

#[test]
fn images_without_placements_counts_real_virtual_and_scrollback_placements() {
    let (mut buf, first) = scrolled_buffer();
    // Image 1: a placement wholly in the scrollback. Image 2: only a virtual
    // placement. Image 3: none.
    let _ = put_at(&mut buf, 1, first.checked_offset(-3).unwrap(), 0, (1, 1));
    let _ = buf.register_virtual_placement(
        PlacementKey {
            image_id: 2,
            placement_id: 1,
        },
        PlacementSize {
            cols: 1,
            rows: 1,
            mode: ImageSizeMode::ExplicitCells,
        },
        0,
    );

    assert_eq!(buf.images_without_placements(&[3, 1, 2]), vec![3]);
}

// ----- children of virtual placements ----------------------------------------

/// Store a one-cell placement of image `image_id` relative to the virtual
/// placement `parent`.
fn put_child_of_virtual(
    buf: &mut Buffer,
    image_id: u64,
    parent: PlacementInstance,
) -> PlacementInstance {
    buf.place_relative_image(Placement {
        key: PlacementKey {
            image_id,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::RelativeToVirtual { parent, h: 0, v: 1 },
        size: PlacementSize {
            cols: 1,
            rows: 1,
            mode: ImageSizeMode::ExplicitCells,
        },
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    })
    .unwrap()
    .instance
}

/// What an identity selector with `AlsoRemove` takes out of a buffer holding
/// the virtual placement `(7, 1)` with a child of image 20 (and that child's
/// own child of image 21), `(7, 2)` with a child of image 22, and a bystander
/// real placement of image 30.
fn removing_virtuals_with_children(selector: PlacementSelector) -> (Buffer, RemovedPlacements) {
    let mut buf = buffer_with_virtuals();
    let first = buf.virtual_placement_for(7, 1).unwrap().instance;
    let second = buf.virtual_placement_for(7, 2).unwrap().instance;
    let child = put_child_of_virtual(&mut buf, 20, first);
    let _ = buf
        .place_relative_image(Placement {
            key: PlacementKey {
                image_id: 21,
                placement_id: 0,
            },
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor: PlacementAnchor::RelativeToPlacement {
                parent: child,
                h: 1,
                v: 0,
            },
            size: PlacementSize {
                cols: 1,
                rows: 1,
                mode: ImageSizeMode::ExplicitCells,
            },
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        })
        .unwrap();
    let _ = put_child_of_virtual(&mut buf, 22, second);
    place(&mut buf, ImageProtocol::Kitty, 30, 900_000, (5, 5), (1, 1));
    let removed = buf.remove_placements_matching(selector, VirtualPolicy::AlsoRemove);
    buf.placements().debug_assert_invariants();
    (buf, removed)
}

/// The image ids of the real placements still stored, sorted.
fn remaining_images(buf: &Buffer) -> Vec<u64> {
    let mut ids: Vec<u64> = buf.placements().iter().map(|p| p.key.image_id).collect();
    ids.sort_unstable();
    ids
}

#[test]
fn removing_a_virtual_placement_by_key_takes_its_children_and_reports_them_as_cascaded() {
    let (buf, removed) = removing_virtuals_with_children(PlacementSelector::Key(PlacementKey {
        image_id: 7,
        placement_id: 1,
    }));

    assert_eq!(removed.virtuals.len(), 1);
    let mut cascaded: Vec<(u64, RemovalCause)> = removed
        .real
        .iter()
        .map(|r| (r.placement.key.image_id, r.cause))
        .collect();
    cascaded.sort_by_key(|(image, _)| *image);
    assert_eq!(
        cascaded,
        vec![(20, RemovalCause::Cascaded), (21, RemovalCause::Cascaded)],
        "the child and the child's own child, neither of them selected"
    );
    assert_eq!(
        removed.cascaded_image_ids(),
        [20, 21].into_iter().collect(),
        "so their images are settled as images that lost a placement to a cascade"
    );
    assert_eq!(
        remaining_images(&buf),
        vec![22, 30],
        "the child of the other virtual placement and the bystander stay"
    );
    assert_consistent(&buf);
}

#[test]
fn removing_the_virtual_placements_of_an_image_takes_the_children_of_each() {
    let (buf, removed) = removing_virtuals_with_children(PlacementSelector::Image(7));

    assert_eq!(removed.virtuals.len(), 2);
    assert_eq!(removed.real.len(), 3);
    assert!(
        removed
            .real
            .iter()
            .all(|r| r.cause == RemovalCause::Cascaded)
    );
    assert_eq!(remaining_images(&buf), vec![30]);
}

#[test]
fn removing_an_image_range_takes_the_children_of_its_virtual_placements() {
    let (buf, removed) =
        removing_virtuals_with_children(PlacementSelector::ImagesInRange { first: 7, last: 8 });

    assert_eq!(removed.virtuals.len(), 3);
    assert_eq!(removed.real.len(), 3);
    assert_eq!(remaining_images(&buf), vec![30]);
}

#[test]
fn leaving_virtual_placements_in_place_leaves_their_children() {
    let mut buf = buffer_with_virtuals();
    let parent = buf.virtual_placement_for(7, 1).unwrap().instance;
    let child = put_child_of_virtual(&mut buf, 20, parent);

    let removed = buf.remove_placements_matching(PlacementSelector::Image(7), VirtualPolicy::Keep);

    assert!(removed.is_empty());
    assert!(buf.placements().get(child).is_some());
    buf.placements().debug_assert_invariants();
}

#[test]
fn a_child_the_selector_names_is_selected_not_cascaded() {
    // `Image(20)` selects the child itself; only the virtual placements of
    // image 20 would go with `AlsoRemove`, and there are none.
    let (buf, removed) = removing_virtuals_with_children(PlacementSelector::Image(20));

    assert_eq!(removed.virtuals.len(), 0);
    let causes: Vec<(u64, RemovalCause)> = removed
        .real
        .iter()
        .map(|r| (r.placement.key.image_id, r.cause))
        .collect();
    assert_eq!(
        causes,
        vec![(20, RemovalCause::Selected), (21, RemovalCause::Cascaded)],
        "the child is selected; its own child goes with it"
    );
    assert_eq!(remaining_images(&buf), vec![22, 30]);
    assert_eq!(buf.placements().virtual_len(), 3, "its parent stays");
}

#[test]
fn a_virtual_placement_registered_again_under_the_removed_key_does_not_take_back_a_child() {
    let mut buf = buffer_with_virtuals();
    let parent = buf.virtual_placement_for(7, 1).unwrap().instance;
    let child = put_child_of_virtual(&mut buf, 20, parent);
    let _ = buf.remove_placements_matching(
        PlacementSelector::Key(PlacementKey {
            image_id: 7,
            placement_id: 1,
        }),
        VirtualPolicy::AlsoRemove,
    );
    assert!(buf.placements().get(child).is_none(), "setup: it went");

    let again = buf.register_virtual_placement(
        PlacementKey {
            image_id: 7,
            placement_id: 1,
        },
        PlacementSize {
            cols: 2,
            rows: 2,
            mode: ImageSizeMode::ExplicitCells,
        },
        0,
    );

    assert_ne!(
        again.instance, parent,
        "a new virtual placement is a new instance"
    );
    assert!(buf.placements().is_empty());
    assert!(buf.resolved_placements().is_empty());
}

#[test]
fn registering_past_the_virtual_cap_removes_the_children_of_the_evicted_placement() {
    let mut buf = alt_buf(10, 6);
    let size = PlacementSize {
        cols: 1,
        rows: 1,
        mode: ImageSizeMode::ExplicitCells,
    };
    let key = |image_id| PlacementKey {
        image_id,
        placement_id: 0,
    };
    let oldest = buf.register_virtual_placement(key(7), size, 0).instance;
    let doomed = put_child_of_virtual(&mut buf, 20, oldest);
    for _ in 1..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
        let _ = buf.register_virtual_placement(key(8), size, 0);
    }
    let kept_parent = buf.virtual_placement_for(8, 0).unwrap().instance;
    let kept = put_child_of_virtual(&mut buf, 21, kept_parent);
    assert!(buf.placements().get(doomed).is_some(), "setup: at the cap");

    let _ = buf.register_virtual_placement(key(8), size, 0);

    assert!(buf.virtual_placement_for(7, 0).is_none(), "setup: evicted");
    assert!(
        buf.placements().get(doomed).is_none(),
        "the evicted placement's child went with it"
    );
    assert!(buf.placements().get(kept).is_some());
    buf.placements().debug_assert_invariants();
}

// ----- images left without a placement by cap eviction -----------------------

/// An image of a single pixel, held by the image store under `id`.
fn store_tiny_image(buf: &mut Buffer, id: u64) {
    buf.image_store_mut().insert(InlineImage {
        id,
        pixels: Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 1,
        height_px: 1,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    });
}

/// Store image `id` (when it is not stored yet) and put one unnamed kitty
/// placement of it at the top-left cell. Nothing scrolls and no cell is
/// stamped, so any number of these can be put.
fn put_unnamed_placement(buf: &mut Buffer, id: u64) {
    if !buf.image_store().contains(id) {
        store_tiny_image(buf, id);
    }
    buf.place_image_at(
        id,
        0,
        0,
        PlacementSize {
            cols: 1,
            rows: 1,
            mode: ImageSizeMode::ExplicitCells,
        },
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        PlacementInstance::new().get(),
        None,
    );
}

/// [`put_unnamed_placement`], returning what the put evicted.
fn put_unnamed_placement_reporting(buf: &mut Buffer, id: u64) -> PlacementEvictions {
    if !buf.image_store().contains(id) {
        store_tiny_image(buf, id);
    }
    buf.place_image_at(
        id,
        0,
        0,
        tiny_virtual_size(),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        PlacementInstance::new().get(),
        None,
    )
}

/// Put one unnamed placement of image `filler` until the store holds
/// `count` placements in all.
fn fill_placements_to(buf: &mut Buffer, count: usize, filler: u64) {
    while buf.placements().len() < count {
        put_unnamed_placement(buf, filler);
    }
}

fn tiny_virtual_size() -> PlacementSize {
    PlacementSize {
        cols: 1,
        rows: 1,
        mode: ImageSizeMode::ExplicitCells,
    }
}

fn unnamed_key(image_id: u64) -> PlacementKey {
    PlacementKey {
        image_id,
        placement_id: 0,
    }
}

#[test]
fn an_unnameable_image_is_freed_when_cap_eviction_takes_its_last_placement() {
    let mut buf = alt_buf(10, 6);
    let unnameable = FIRST_AUTO_IMAGE_ID;
    put_unnamed_placement(&mut buf, unnameable);
    fill_placements_to(&mut buf, MAX_PLACEMENTS_PER_SCREEN, FIRST_AUTO_IMAGE_ID + 1);
    assert!(buf.image_store().contains(unnameable), "setup: at the cap");

    put_unnamed_placement(&mut buf, FIRST_AUTO_IMAGE_ID + 1);

    assert_eq!(buf.placements().len(), MAX_PLACEMENTS_PER_SCREEN);
    assert!(
        !buf.image_store().contains(unnameable),
        "nothing can place it again, so it goes with its last placement"
    );
    assert!(buf.image_store().contains(FIRST_AUTO_IMAGE_ID + 1));
}

#[test]
fn a_client_named_image_stays_when_cap_eviction_takes_its_last_placement() {
    let mut buf = alt_buf(10, 6);
    put_unnamed_placement(&mut buf, 7);
    fill_placements_to(&mut buf, MAX_PLACEMENTS_PER_SCREEN, 8);

    put_unnamed_placement(&mut buf, 8);

    assert!(
        buf.placements().iter().all(|p| p.key.image_id != 7),
        "setup: its only placement was evicted"
    );
    assert!(
        buf.image_store().contains(7),
        "the client can still place it, as after a delete without the free-data form"
    );
}

#[test]
fn an_image_that_keeps_another_placement_survives_cap_eviction() {
    let mut buf = alt_buf(10, 6);
    let shared = FIRST_AUTO_IMAGE_ID;
    put_unnamed_placement(&mut buf, shared);
    fill_placements_to(
        &mut buf,
        MAX_PLACEMENTS_PER_SCREEN - 1,
        FIRST_AUTO_IMAGE_ID + 1,
    );
    put_unnamed_placement(&mut buf, shared);

    put_unnamed_placement(&mut buf, FIRST_AUTO_IMAGE_ID + 1);

    assert_eq!(
        buf.placements()
            .iter()
            .filter(|p| p.key.image_id == shared)
            .count(),
        1,
        "setup: the oldest placement of the image was evicted, the newer one stays"
    );
    assert!(buf.image_store().contains(shared));
}

#[test]
fn the_image_of_a_child_cascaded_by_real_cap_eviction_is_freed_even_when_named() {
    let mut buf = alt_buf(10, 6);
    put_unnamed_placement(&mut buf, 7);
    let parent = buf.placements().iter().next().unwrap().instance;
    store_tiny_image(&mut buf, 20);
    let _ = buf
        .place_relative_image(Placement {
            key: unnamed_key(20),
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor: PlacementAnchor::RelativeToPlacement { parent, h: 1, v: 0 },
            size: tiny_virtual_size(),
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        })
        .unwrap();
    fill_placements_to(&mut buf, MAX_PLACEMENTS_PER_SCREEN, 8);

    put_unnamed_placement(&mut buf, 8);

    assert!(
        buf.placements().get(parent).is_none(),
        "setup: parent evicted"
    );
    assert!(
        buf.placements().iter().all(|p| p.key.image_id != 20),
        "setup: the child went with it"
    );
    assert!(
        !buf.image_store().contains(20),
        "an image that lost a placement as a cascaded child is freed"
    );
    assert!(
        buf.image_store().contains(7),
        "the evicted parent's named image follows the lowercase-delete rule and stays"
    );
}

#[test]
fn the_image_of_a_child_cascaded_by_a_relative_insert_that_evicts_is_freed() {
    let mut buf = alt_buf(10, 6);
    put_unnamed_placement(&mut buf, 7);
    let parent = buf.placements().iter().next().unwrap().instance;
    store_tiny_image(&mut buf, 20);
    let child = |buf: &mut Buffer, image_id, parent| {
        buf.place_relative_image(Placement {
            key: unnamed_key(image_id),
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor: PlacementAnchor::RelativeToPlacement { parent, h: 1, v: 0 },
            size: tiny_virtual_size(),
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        })
        .unwrap()
    };
    let _ = child(&mut buf, 20, parent);
    fill_placements_to(&mut buf, MAX_PLACEMENTS_PER_SCREEN, 8);
    let newest = buf.placements().iter().last().unwrap().instance;
    store_tiny_image(&mut buf, 21);

    // The insert is itself a relative one: it evicts the parent, whose child
    // goes with it, and its own parent is protected.
    let _ = child(&mut buf, 21, newest);

    assert!(
        buf.placements().get(parent).is_none(),
        "setup: parent evicted"
    );
    assert!(!buf.image_store().contains(20));
    assert!(buf.image_store().contains(21), "the new child is placed");
}

#[test]
fn an_insert_below_the_cap_frees_no_image() {
    let mut buf = alt_buf(10, 6);
    put_unnamed_placement(&mut buf, FIRST_AUTO_IMAGE_ID);
    put_unnamed_placement(&mut buf, FIRST_AUTO_IMAGE_ID + 1);

    assert!(buf.image_store().contains(FIRST_AUTO_IMAGE_ID));
    assert!(buf.image_store().contains(FIRST_AUTO_IMAGE_ID + 1));
}

#[test]
fn an_unnameable_image_is_freed_when_the_virtual_cap_evicts_its_last_placement() {
    let mut buf = alt_buf(10, 6);
    let unnameable = FIRST_AUTO_IMAGE_ID;
    store_tiny_image(&mut buf, unnameable);
    let _ = buf.register_virtual_placement(unnamed_key(unnameable), tiny_virtual_size(), 0);
    for _ in 1..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
        let _ = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);
    }
    assert!(buf.image_store().contains(unnameable), "setup: at the cap");

    let _ = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);

    assert!(buf.virtual_placement_for(unnameable, 0).is_none(), "setup");
    assert!(!buf.image_store().contains(unnameable));
}

#[test]
fn an_image_with_another_virtual_placement_survives_the_virtual_cap() {
    let mut buf = alt_buf(10, 6);
    let shared = FIRST_AUTO_IMAGE_ID;
    store_tiny_image(&mut buf, shared);
    let _ = buf.register_virtual_placement(unnamed_key(shared), tiny_virtual_size(), 0);
    for _ in 2..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
        let _ = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);
    }
    let _ = buf.register_virtual_placement(unnamed_key(shared), tiny_virtual_size(), 0);

    let _ = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);

    assert_eq!(
        buf.placements().virtual_len(),
        MAX_VIRTUAL_PLACEMENTS_PER_SCREEN
    );
    assert!(buf.image_store().contains(shared));
}

#[test]
fn the_image_of_a_child_cascaded_by_the_virtual_cap_is_freed_even_when_named() {
    let mut buf = alt_buf(10, 6);
    let oldest = buf
        .register_virtual_placement(unnamed_key(7), tiny_virtual_size(), 0)
        .instance;
    store_tiny_image(&mut buf, 7);
    store_tiny_image(&mut buf, 20);
    let _ = put_child_of_virtual(&mut buf, 20, oldest);
    for _ in 1..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
        let _ = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);
    }
    assert!(buf.image_store().contains(20), "setup: at the cap");

    let _ = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);

    assert!(buf.virtual_placement_for(7, 0).is_none(), "setup: evicted");
    assert!(
        buf.placements().iter().all(|p| p.key.image_id != 20),
        "setup: the child went with it"
    );
    assert!(
        !buf.image_store().contains(20),
        "the cascaded child's image has no placement left and is freed"
    );
    assert!(
        buf.image_store().contains(7),
        "the evicted virtual placement's named image stays, as after a lowercase delete"
    );
}

// ----- the eviction summary the placement entry points return ----------------

/// A placement of image `image_id`, relative to the placement `parent`.
fn relative_to_placement(image_id: u64, parent: PlacementInstance) -> Placement {
    Placement {
        key: unnamed_key(image_id),
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::RelativeToPlacement { parent, h: 1, v: 0 },
        size: tiny_virtual_size(),
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    }
}

#[test]
fn placing_at_the_cap_reports_the_evicted_placement_and_below_it_reports_none() {
    let mut buf = alt_buf(10, 6);
    for _ in 0..MAX_PLACEMENTS_PER_SCREEN {
        assert_eq!(
            put_unnamed_placement_reporting(&mut buf, 8),
            PlacementEvictions::default()
        );
    }

    assert_eq!(
        put_unnamed_placement_reporting(&mut buf, 8),
        PlacementEvictions {
            evicted: 1,
            evicted_virtual: 0,
            cascaded: 0,
        }
    );
}

#[test]
fn place_image_reports_what_recording_its_placement_evicted() {
    let mut buf = alt_buf(10, 6);
    fill_placements_to(&mut buf, MAX_PLACEMENTS_PER_SCREEN, 8);

    let request = |instance| PlaceImageRequest {
        protocol: ImageProtocol::Kitty,
        image_number: None,
        placement_id: None,
        z_index: 0,
        source_crop: None,
        placement_instance: instance,
        subcell_offset: None,
        mode: ImagePlacementMode::Inline,
        size: native_size(1, 1),
    };
    let image = |id| InlineImage {
        id,
        pixels: Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 1,
        height_px: 1,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    };
    buf.set_cursor_pos(Some(0), Some(0));
    let fixed = buf.place_image(image(9), 0, request(PlacementInstance::new().get()));

    assert_eq!(fixed.evictions.evicted, 1);
    assert_eq!(fixed.evictions.cascaded, 0);
    assert_eq!(buf.placements().len(), MAX_PLACEMENTS_PER_SCREEN);
}

#[test]
fn a_relative_placement_reports_the_parent_it_evicted_and_that_parents_child() {
    let mut buf = alt_buf(10, 6);
    put_unnamed_placement(&mut buf, 7);
    let parent = buf.placements().iter().next().unwrap().instance;
    store_tiny_image(&mut buf, 20);
    let _ = buf
        .place_relative_image(relative_to_placement(20, parent))
        .unwrap();
    fill_placements_to(&mut buf, MAX_PLACEMENTS_PER_SCREEN, 8);
    let newest = buf.placements().iter().last().unwrap().instance;
    store_tiny_image(&mut buf, 21);

    let stored = buf
        .place_relative_image(relative_to_placement(21, newest))
        .unwrap();

    assert_eq!(
        stored.evictions,
        PlacementEvictions {
            evicted: 1,
            evicted_virtual: 0,
            cascaded: 1,
        },
        "the oldest placement in its own right, its child as a cascade"
    );
    assert!(buf.placements().get(stored.instance).is_some());
}

#[test]
fn registering_a_virtual_placement_reports_what_the_cap_evicted() {
    let mut buf = alt_buf(10, 6);
    for _ in 0..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
        let stored = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);
        assert_eq!(stored.evictions, PlacementEvictions::default());
    }

    let stored = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);

    assert_eq!(
        stored.evictions,
        PlacementEvictions {
            evicted: 0,
            evicted_virtual: 1,
            cascaded: 0,
        }
    );
}

#[test]
fn a_virtual_registration_reports_the_children_of_the_placement_it_evicted() {
    let mut buf = alt_buf(10, 6);
    let oldest = buf
        .register_virtual_placement(unnamed_key(7), tiny_virtual_size(), 0)
        .instance;
    let _ = put_child_of_virtual(&mut buf, 20, oldest);
    for _ in 1..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
        let _ = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);
    }

    let stored = buf.register_virtual_placement(unnamed_key(8), tiny_virtual_size(), 0);

    assert_eq!(
        stored.evictions,
        PlacementEvictions {
            evicted: 0,
            evicted_virtual: 1,
            cascaded: 1,
        }
    );
}

#[test]
fn a_child_older_than_its_parent_is_evicted_in_its_own_right_so_its_named_image_stays() {
    let mut buf = alt_buf(10, 6);
    // Image 20 is placed first, then re-anchored on the younger placement of
    // image 7: the child is the oldest placement, and the cap takes it as
    // such, not as a cascade from its parent.
    put_unnamed_placement(&mut buf, 20);
    let child = buf.placements().iter().next().unwrap().instance;
    put_unnamed_placement(&mut buf, 7);
    let parent = buf.placements().iter().last().unwrap().instance;
    assert!(
        buf.placements
            .update(child, |p| {
                p.anchor = PlacementAnchor::RelativeToPlacement { parent, h: 1, v: 0 };
            })
            .is_some()
    );
    fill_placements_to(&mut buf, MAX_PLACEMENTS_PER_SCREEN, 8);

    let evictions = put_unnamed_placement_reporting(&mut buf, 8);

    assert_eq!(
        evictions,
        PlacementEvictions {
            evicted: 1,
            evicted_virtual: 0,
            cascaded: 0,
        }
    );
    assert!(
        buf.placements().get(child).is_none(),
        "setup: child evicted"
    );
    assert!(buf.placements().get(parent).is_some(), "setup: parent kept");
    assert!(
        buf.image_store().contains(20),
        "evicted in its own right, a client-named image stays, as after a lowercase delete"
    );
}
