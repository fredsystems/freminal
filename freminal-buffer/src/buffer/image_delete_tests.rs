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
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage},
    placement_store::{
        Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementSelector,
        PlacementSize, PlacementsGeneration, RemovalCause, RemovedPlacement, RemovedPlacements,
        RowClip, VirtualPolicy,
    },
    row::Row,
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
        pixels: Arc::new(vec![0u8; cols * rows * 4]),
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

fn actual_image_cells(buf: &Buffer) -> usize {
    buf.rows.iter().map(Row::count_image_cells).sum()
}

fn assert_counted(buf: &Buffer, expected: usize) {
    assert_eq!(actual_image_cells(buf), expected, "real image cell count");
    assert_eq!(buf.image_cell_count, expected, "image_cell_count counter");
    buf.debug_assert_invariants();
}

fn has_image(buf: &Buffer, row: usize, col: usize) -> bool {
    buf.rows[row]
        .cells_for_image_scan()
        .get(col)
        .is_some_and(crate::cell::Cell::has_image)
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
    assert_counted(&buf, 6);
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
    assert_counted(&buf, 2);
    assert!(
        !has_image(&buf, 0, 0) && !has_image(&buf, 1, 1),
        "the cells of the whole placement are cleared"
    );
    assert!(
        has_image(&buf, 4, 6) && has_image(&buf, 4, 7),
        "placement 2 kept"
    );
    assert_eq!(instances(&buf), vec![2]);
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

    assert_counted(&buf, 6);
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
    assert_counted(&buf, 9);

    let removed = remove(&mut buf, PlacementSelector::InColumn(1));

    assert_eq!(removed.real.len(), 2);
    assert_counted(&buf, 2);
    assert!(
        has_image(&buf, 2, 6) && has_image(&buf, 2, 7),
        "col 6-7 kept"
    );
}

#[test]
fn in_column_spares_another_placement_of_the_same_image() {
    let mut buf = two_placements_of_one_image();

    let _ = remove(&mut buf, PlacementSelector::InColumn(0));

    assert_counted(&buf, 2);
    assert!(has_image(&buf, 4, 6), "placement 2 does not touch column 0");
}

#[test]
fn in_row_removes_every_placement_that_shows_the_row() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (2, 2)); // rows 0-1
    place(&mut buf, ImageProtocol::Kitty, 8, 2, (5, 1), (2, 2)); // rows 1-2
    place(&mut buf, ImageProtocol::Kitty, 9, 3, (0, 4), (2, 1)); // row 4
    assert_counted(&buf, 10);

    // Row 1 holds cells of both of the first two placements; each goes whole,
    // including its cells on rows 0 and 2.
    let removed = remove(&mut buf, PlacementSelector::InRow(1));

    assert_eq!(removed.real.len(), 2);
    assert_counted(&buf, 2);
    assert!(has_image(&buf, 4, 0) && has_image(&buf, 4, 1));
}

#[test]
fn in_row_spares_another_placement_of_the_same_image() {
    let mut buf = two_placements_of_one_image();

    let _ = remove(&mut buf, PlacementSelector::InRow(0));

    assert_counted(&buf, 2);
    assert!(has_image(&buf, 4, 6) && has_image(&buf, 4, 7));
}

#[test]
fn in_row_out_of_range_removes_nothing() {
    let mut buf = two_placements_of_one_image();
    assert!(remove(&mut buf, PlacementSelector::InRow(99)).is_empty());
    assert_counted(&buf, 6);
}

#[test]
fn a_cell_owned_images_placement_is_removed_like_any_other_and_its_data_is_left() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Sixel, 21, 1, (0, 0), (2, 1));
    place(&mut buf, ImageProtocol::Sixel, 22, 2, (5, 2), (2, 1));
    assert_counted(&buf, 4);

    let removed = remove(&mut buf, PlacementSelector::AtCell { col: 0, row: 0 });

    assert_eq!(removed.image_ids(), vec![21]);
    assert_counted(&buf, 2);
    assert!(
        buf.image_store().contains(21),
        "freeing image data is the caller's decision"
    );
    assert_eq!(buf.images_without_placements(&[21, 22]), vec![21]);
}

#[test]
fn a_placement_whose_cells_text_overwrote_is_still_found_by_a_covered_cell() {
    let mut buf = alt_buf(10, 6);
    place(&mut buf, ImageProtocol::Kitty, 7, 1, (0, 0), (3, 2));
    // Text over a covered cell replaces that cell; the placement stays.
    buf.set_cursor_pos(Some(1), Some(0));
    buf.insert_text(&[TChar::Ascii(b'x')]);
    assert_eq!(
        instances(&buf),
        vec![1],
        "text does not delete the placement"
    );
    assert!(!has_image(&buf, 0, 1), "the cell itself was overwritten");

    let removed = remove(&mut buf, PlacementSelector::AtCell { col: 1, row: 0 });

    assert_eq!(
        removed.real.len(),
        1,
        "found through the store, not the cell"
    );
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
fn removing_a_parent_reports_its_children_as_cascaded_and_clears_their_cells() {
    let mut buf = alt_buf(10, 6);
    // An instance the mint cannot hand out to the child.
    place(&mut buf, ImageProtocol::Kitty, 7, 1_000_000, (0, 0), (2, 2));
    let parent = PlacementInstance::from_raw(1_000_000);
    buf.image_store_mut().insert_protocol_retained(InlineImage {
        id: 8,
        pixels: Arc::new(vec![0u8; 4]),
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
        .unwrap();
    assert_counted(&buf, 5);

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
    assert_counted(&buf, 0);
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
