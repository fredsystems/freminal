// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: the buffer's per-screen placement store.
//!
//! A kitty placement lives only in the store: no cell is stamped for it, text
//! writes and the erase commands leave it alone, and the removal selectors,
//! ED 2, ED 3, eviction, RIS and the `?1049` clear remove it. Sixel and iTerm2
//! placements are recorded in the store too, exactly when at least one cell
//! was stamped, under the instance stamped on the cells.

use std::sync::Arc;

use freminal_common::buffer_states::{
    buffer_type::BufferType, kitty_graphics::ImageUsageHint, modes::declrmm::Declrmm,
    row_number::RowNumber, tchar::TChar,
};

use crate::{
    buffer::{Buffer, ImagePlacementMode, PlaceImageRequest},
    image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage,
        next_image_id,
    },
    placement_store::{
        MAX_VIRTUAL_PLACEMENTS_PER_SCREEN, Placement, PlacementAnchor, PlacementInstance,
        PlacementKey, PlacementSelector, PlacementSize, VirtualPolicy,
    },
};

/// The size of a placement `cols` x `rows` cells large that stretches its image
/// over them.
fn explicit_size(cols: usize, rows: usize) -> PlacementSize {
    PlacementSize {
        cols: u32::try_from(cols).unwrap(),
        rows: u32::try_from(rows).unwrap(),
        mode: ImageSizeMode::ExplicitCells,
    }
}

fn image(id: u64, cols: usize, rows: usize) -> InlineImage {
    InlineImage {
        id,
        pixels: Arc::new(vec![0u8; cols * rows * 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: u32::try_from(cols * 8).unwrap(),
        height_px: u32::try_from(rows * 16).unwrap(),
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

/// One put of an image: everything a test varies.
struct Put {
    protocol: ImageProtocol,
    id: u64,
    instance: u64,
    placement_id: Option<u32>,
    image_number: Option<u32>,
    z_index: i32,
    cols: usize,
    rows: usize,
}

impl Put {
    fn kitty(id: u64, instance: u64, cols: usize, rows: usize) -> Self {
        Self {
            protocol: ImageProtocol::Kitty,
            id,
            instance,
            placement_id: None,
            image_number: None,
            z_index: 0,
            cols,
            rows,
        }
    }

    fn sixel(id: u64, instance: u64, cols: usize, rows: usize) -> Self {
        Self {
            protocol: ImageProtocol::Sixel,
            ..Self::kitty(id, instance, cols, rows)
        }
    }

    fn request(&self, mode: ImagePlacementMode) -> PlaceImageRequest {
        PlaceImageRequest {
            protocol: self.protocol,
            image_number: self.image_number,
            placement_id: self.placement_id,
            z_index: self.z_index,
            source_crop: None,
            placement_instance: self.instance,
            subcell_offset: None,
            mode,
            size: explicit_size(self.cols, self.rows),
        }
    }
}

fn alt_buf(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.enter_fresh_alternate();
    buf
}

/// Place `put` inline with its top-left at screen `(col, row)`.
fn place(buf: &mut Buffer, put: &Put, (col, row): (usize, usize)) {
    buf.set_cursor_pos(Some(col), Some(row));
    let _ = buf.place_image(
        image(put.id, put.cols, put.rows),
        0,
        put.request(ImagePlacementMode::Inline),
    );
}

/// Put image `id` in the image store, as a placement made elsewhere would
/// have, so `place_image_at` can record against it.
fn store_image(buf: &mut Buffer, id: u64, cols: usize, rows: usize) {
    buf.image_store_mut()
        .insert_protocol_retained(image(id, cols, rows));
}

/// The stored placement instances, oldest first.
fn instances(buf: &Buffer) -> Vec<u64> {
    buf.placements()
        .iter()
        .map(|p| p.instance.get())
        .collect::<Vec<_>>()
}

fn only_placement(buf: &Buffer) -> &Placement {
    assert_eq!(buf.placements().len(), 1, "exactly one placement");
    buf.placements().iter().next().unwrap()
}

fn origin_of(placement: &Placement) -> (RowNumber, u32) {
    match placement.anchor {
        PlacementAnchor::Absolute {
            origin_row,
            origin_col,
        } => (origin_row, origin_col),
        other => panic!("expected an absolute anchor, got {other:?}"),
    }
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

// ----- recording -------------------------------------------------------

#[test]
fn a_kitty_put_records_a_placement_anchored_at_the_origin() {
    let mut buf = alt_buf(20, 10);
    let mut put = Put::kitty(next_image_id(), 41, 3, 2);
    put.placement_id = Some(7);
    put.image_number = Some(9);
    put.z_index = -4;

    place(&mut buf, &put, (5, 3));

    let stored = only_placement(&buf);
    assert_eq!(
        stored.key,
        PlacementKey {
            image_id: put.id,
            placement_id: 7
        }
    );
    assert_eq!(stored.instance, PlacementInstance::from_raw(41));
    assert_eq!(stored.protocol, ImageProtocol::Kitty);
    assert_eq!(stored.image_number, Some(9));
    assert_eq!(stored.z_index, -4);
    assert_eq!(
        stored.anchor,
        PlacementAnchor::Absolute {
            origin_row: buf.rows.number_of(3),
            origin_col: 5
        }
    );
    assert_eq!(
        (stored.size.cols, stored.size.rows, stored.size.mode),
        (3, 2, ImageSizeMode::ExplicitCells)
    );
}

#[test]
fn two_placements_of_one_image_record_their_own_sizes() {
    let mut buf = alt_buf(20, 10);
    let id = next_image_id();
    let sized = |cols: u32, rows: u32, mode: ImageSizeMode, instance: u64| PlaceImageRequest {
        size: PlacementSize { cols, rows, mode },
        ..Put::kitty(id, instance, 0, 0).request(ImagePlacementMode::Inline)
    };

    buf.set_cursor_pos(Some(0), Some(0));
    let _ = buf.place_image(
        image(id, 2, 2),
        0,
        sized(4, 2, ImageSizeMode::ExplicitRows, 1),
    );
    buf.set_cursor_pos(Some(10), Some(5));
    let _ = buf.place_image(
        image(id, 2, 2),
        0,
        sized(3, 1, ImageSizeMode::ExplicitCells, 2),
    );

    let recorded: Vec<(u64, PlacementSize)> = buf
        .placements()
        .iter()
        .map(|p| (p.instance.get(), p.size))
        .collect();
    assert_eq!(
        recorded,
        [
            (
                1,
                PlacementSize {
                    cols: 4,
                    rows: 2,
                    mode: ImageSizeMode::ExplicitRows
                }
            ),
            (
                2,
                PlacementSize {
                    cols: 3,
                    rows: 1,
                    mode: ImageSizeMode::ExplicitCells
                }
            ),
        ]
    );
    // A kitty placement stamps no cell: the store is the only record.
    assert_eq!(buf.image_cell_count, 0);
    // The stored image has no size of its own to disagree with either.
    let stored = buf.image_store().get(id).unwrap();
    assert_eq!((stored.width_px, stored.height_px), (16, 32));
}

#[test]
fn two_unnamed_puts_of_one_image_are_two_placements() {
    let mut buf = alt_buf(20, 10);
    let id = next_image_id();
    place(&mut buf, &Put::kitty(id, 1, 2, 2), (0, 0));
    place(&mut buf, &Put::kitty(id, 2, 2, 2), (0, 5));

    assert_eq!(instances(&buf), vec![1, 2]);
    assert!(buf.placements().iter().all(|p| !p.key.is_named()));
}

#[test]
fn a_named_re_put_keeps_one_placement_and_its_instance_at_the_new_origin() {
    let mut buf = alt_buf(20, 10);
    let id = next_image_id();
    let mut first = Put::kitty(id, 10, 2, 2);
    first.placement_id = Some(5);
    place(&mut buf, &first, (0, 0));
    let mut second = Put::kitty(id, 11, 2, 2);
    second.placement_id = Some(5);

    place(&mut buf, &second, (4, 6));

    let stored = only_placement(&buf);
    assert_eq!(
        stored.instance,
        PlacementInstance::from_raw(10),
        "the placement keeps its identity, so placements relative to it follow it"
    );
    assert_eq!(
        origin_of(stored),
        (buf.rows.number_of(6), 4),
        "the new put's origin"
    );
    let key = PlacementKey {
        image_id: id,
        placement_id: 5,
    };
    assert_eq!(
        buf.placements().instance_for_key(key),
        Some(PlacementInstance::from_raw(10))
    );
}

#[test]
fn a_non_kitty_put_that_stamps_nothing_records_nothing() {
    let mut buf = alt_buf(20, 10);
    let put = Put::sixel(next_image_id(), 3, 0, 2);

    place(&mut buf, &put, (0, 0));

    assert!(buf.placements().is_empty());
    assert!(!buf.image_store().contains(put.id), "the image is dropped");
}

#[test]
fn a_fixed_origin_put_records_at_the_screen_origin_with_the_images_size() {
    let mut buf = Buffer::new(20, 5);
    let put = Put::sixel(next_image_id(), 8, 25, 7);

    let _ = buf.place_image(
        image(put.id, put.cols, put.rows),
        0,
        put.request(ImagePlacementMode::FixedOrigin),
    );

    let stored = only_placement(&buf);
    assert_eq!(stored.instance, PlacementInstance::from_raw(8));
    assert_eq!(
        origin_of(stored),
        (buf.rows.number_of(buf.visible_window_start(0)), 0)
    );
    assert_eq!(
        (stored.size.cols, stored.size.rows),
        (25, 7),
        "the image's own size, not the clipped rectangle that was stamped"
    );
    assert_eq!(
        buf.image_cell_count,
        20 * 5,
        "cells are clipped to the screen"
    );
}

#[test]
fn place_image_at_records_when_a_cell_is_stamped() {
    let mut buf = alt_buf(20, 10);
    let id = next_image_id();
    store_image(&mut buf, id, 2, 3);

    buf.place_image_at(
        id,
        2,
        3,
        explicit_size(2, 3),
        ImageProtocol::Kitty,
        Some(4),
        Some(6),
        -2,
        None,
        77,
        None,
    );

    let stored = only_placement(&buf);
    assert_eq!(
        stored.key,
        PlacementKey {
            image_id: id,
            placement_id: 6
        }
    );
    assert_eq!(stored.instance, PlacementInstance::from_raw(77));
    assert_eq!(stored.image_number, Some(4));
    assert_eq!(stored.z_index, -2);
    assert_eq!(origin_of(stored), (buf.rows.number_of(2), 3));
    assert_eq!((stored.size.cols, stored.size.rows), (2, 3));
}

#[test]
fn place_image_at_past_the_buffer_end_records_nothing() {
    let mut buf = alt_buf(20, 10);
    let id = next_image_id();
    store_image(&mut buf, id, 2, 2);

    buf.place_image_at(
        id,
        10,
        0,
        explicit_size(2, 2),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        5,
        None,
    );

    assert!(buf.placements().is_empty());
    assert_eq!(buf.image_cell_count, 0);
}

// ----- the removal selectors -------------------------------------------

/// Three placements on an alternate screen:
/// image `a` at (0,0) 2x2 instance 1 (named 1, number 3, z 0),
/// image `a` at (6,4) 2x1 instance 2 (named 2, number 3, z 5),
/// image `b` at (10,8) 2x1 instance 3 (unnamed, z 0).
fn three_placements() -> (Buffer, u64, u64) {
    let mut buf = alt_buf(20, 10);
    let a = next_image_id();
    let b = next_image_id();
    let mut first = Put::kitty(a, 1, 2, 2);
    first.placement_id = Some(1);
    first.image_number = Some(3);
    let mut second = Put::kitty(a, 2, 2, 1);
    second.placement_id = Some(2);
    second.image_number = Some(3);
    second.z_index = 5;
    place(&mut buf, &first, (0, 0));
    place(&mut buf, &second, (6, 4));
    place(&mut buf, &Put::kitty(b, 3, 2, 1), (10, 8));
    assert_eq!(instances(&buf), vec![1, 2, 3]);
    (buf, a, b)
}

fn remove(buf: &mut Buffer, selector: PlacementSelector) {
    let _ = buf.remove_placements_matching(selector, VirtualPolicy::Keep);
}

#[test]
fn clear_all_removes_every_placement() {
    let (mut buf, _, _) = three_placements();
    buf.clear_all_image_placements();
    assert!(buf.placements().is_empty());
}

#[test]
fn clear_by_id_removes_every_placement_of_the_image() {
    let (mut buf, a, _) = three_placements();
    buf.clear_image_placements_by_id(a);
    assert_eq!(instances(&buf), vec![3]);
}

#[test]
fn selecting_an_image_removes_every_placement_of_the_image() {
    let (mut buf, a, _) = three_placements();
    remove(&mut buf, PlacementSelector::Image(a));
    assert_eq!(instances(&buf), vec![3]);
}

#[test]
fn selecting_a_key_removes_only_the_named_placement() {
    let (mut buf, a, _) = three_placements();
    let key = |placement_id| PlacementKey {
        image_id: a,
        placement_id,
    };
    remove(&mut buf, PlacementSelector::Key(key(2)));
    assert_eq!(instances(&buf), vec![1, 3]);

    // An unnamed key names no placement.
    remove(&mut buf, PlacementSelector::Key(key(0)));
    assert_eq!(instances(&buf), vec![1, 3]);
}

#[test]
fn selecting_a_z_removes_the_placements_with_that_z() {
    let (mut buf, _, _) = three_placements();
    remove(&mut buf, PlacementSelector::WithZ(5));
    assert_eq!(instances(&buf), vec![1, 3]);
}

#[test]
fn selecting_a_cell_removes_only_the_placement_under_the_cell() {
    let (mut buf, _, _) = three_placements();
    remove(&mut buf, PlacementSelector::AtCell { col: 1, row: 1 });
    assert_eq!(instances(&buf), vec![2, 3]);

    remove(&mut buf, PlacementSelector::AtCell { col: 7, row: 7 });
    assert_eq!(instances(&buf), vec![2, 3], "an empty cell removes nothing");
}

#[test]
fn selecting_a_cell_with_z_requires_the_z_to_match() {
    let (mut buf, _, _) = three_placements();
    remove(
        &mut buf,
        PlacementSelector::AtCellWithZ {
            col: 6,
            row: 4,
            z: 1,
        },
    );
    assert_eq!(instances(&buf), vec![1, 2, 3]);

    remove(
        &mut buf,
        PlacementSelector::AtCellWithZ {
            col: 6,
            row: 4,
            z: 5,
        },
    );
    assert_eq!(instances(&buf), vec![1, 3]);
}

#[test]
fn selecting_a_column_removes_the_placements_that_span_it() {
    let (mut buf, _, _) = three_placements();
    remove(&mut buf, PlacementSelector::InColumn(7));
    assert_eq!(instances(&buf), vec![1, 3]);
}

#[test]
fn selecting_a_row_removes_the_placements_that_show_it() {
    let (mut buf, _, _) = three_placements();
    remove(&mut buf, PlacementSelector::InRow(1));
    assert_eq!(instances(&buf), vec![2, 3]);
}

#[test]
fn selecting_visible_or_below_leaves_a_placement_wholly_in_the_scrollback() {
    let mut buf = Buffer::new(20, 4);
    let id = next_image_id();
    for n in 0..6 {
        line(&mut buf, &format!("line{n}"));
    }
    store_image(&mut buf, id, 2, 1);
    let start = buf.visible_window_start(0);
    // One wholly in the scrollback, one in the visible window.
    for (instance, row) in [(1, start - 2), (2, start + 1)] {
        buf.place_image_at(
            id,
            row,
            0,
            explicit_size(2, 1),
            ImageProtocol::Kitty,
            None,
            None,
            0,
            None,
            instance,
            None,
        );
    }
    assert_eq!(instances(&buf), vec![1, 2]);

    remove(&mut buf, PlacementSelector::VisibleOrBelow);

    assert_eq!(instances(&buf), vec![1], "scrollback is untouched");
}

#[test]
fn a_sixel_overwritten_by_text_loses_its_placements_but_a_kitty_image_keeps_them() {
    let mut buf = alt_buf(20, 10);
    let sixel = next_image_id();
    let kitty = next_image_id();
    place(&mut buf, &Put::sixel(sixel, 1, 2, 2), (0, 0));
    place(&mut buf, &Put::kitty(kitty, 2, 2, 2), (0, 5));
    assert_eq!(instances(&buf), vec![1, 2]);

    buf.set_cursor_pos(Some(1), Some(0));
    buf.insert_text(&text("x"));
    assert_eq!(instances(&buf), vec![2], "the whole sixel image is gone");
    assert!(!buf.image_store().contains(sixel));

    buf.set_cursor_pos(Some(0), Some(5));
    buf.insert_text(&text("y"));
    assert_eq!(
        instances(&buf),
        vec![2],
        "text does not delete kitty images"
    );
    buf.debug_assert_invariants();
}

#[test]
fn a_sixel_replaced_by_a_sixel_loses_its_placement() {
    let mut buf = alt_buf(20, 10);
    let old = next_image_id();
    let new = next_image_id();
    place(&mut buf, &Put::sixel(old, 1, 2, 2), (0, 0));

    place(&mut buf, &Put::sixel(new, 2, 2, 2), (0, 0));

    assert!(!buf.image_store().contains(old));
    assert_eq!(instances(&buf), vec![2]);
}

// ----- text and erase leave the store alone ------------------------------

/// A 4x2 kitty placement at the top-left of an alternate screen.
fn one_kitty_placement() -> Buffer {
    let mut buf = alt_buf(20, 10);
    place(&mut buf, &Put::kitty(next_image_id(), 9, 4, 2), (0, 0));
    assert_eq!(instances(&buf), vec![9]);
    buf
}

/// Every stored placement, in full.
fn stored(buf: &Buffer) -> Vec<Placement> {
    buf.placements().iter().copied().collect()
}

/// Assert that `operate` leaves the placements, the image data and the cells
/// exactly as they were: a kitty placement stamps no cell and survives text and
/// every erase.
#[track_caller]
fn assert_placement_survives(operate: impl FnOnce(&mut Buffer)) {
    let mut buf = one_kitty_placement();
    let before = stored(&buf);
    let id = before[0].key.image_id;

    operate(&mut buf);

    assert_eq!(stored(&buf), before, "the placement is untouched");
    assert!(buf.image_store().contains(id), "so is the image");
    assert_eq!(buf.image_cell_count, 0, "no cell was ever stamped");
    buf.debug_assert_invariants();
}

#[test]
fn text_over_a_kitty_image_leaves_the_placement() {
    assert_placement_survives(|buf| {
        buf.set_cursor_pos(Some(1), Some(0));
        buf.insert_text(&text("hello"));
        assert_eq!(
            buf.rows[0].cells()[1].tchar(),
            &TChar::Ascii(b'h'),
            "the text is written over the placement"
        );
    });
}

#[test]
fn text_over_a_kitty_image_leaves_the_snapshot_list_entry_unchanged() {
    let mut buf = one_kitty_placement();
    let before = buf.resolved_placements();

    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&text("overwritten"));

    assert_eq!(buf.resolved_placements(), before);
}

#[test]
fn ed0_leaves_a_kitty_placement() {
    assert_placement_survives(|buf| {
        buf.set_cursor_pos(Some(0), Some(0));
        buf.erase_to_end_of_display();
    });
}

#[test]
fn ed1_leaves_a_kitty_placement() {
    assert_placement_survives(|buf| {
        buf.set_cursor_pos(Some(3), Some(1));
        buf.erase_to_beginning_of_display();
    });
}

#[test]
fn el_leaves_a_kitty_placement() {
    for erase in [
        Buffer::erase_line_to_end,
        Buffer::erase_line_to_beginning,
        Buffer::erase_line,
    ] {
        assert_placement_survives(|buf| {
            buf.set_cursor_pos(Some(1), Some(0));
            erase(buf);
        });
    }
}

#[test]
fn ech_leaves_a_kitty_placement() {
    assert_placement_survives(|buf| {
        buf.set_cursor_pos(Some(0), Some(0));
        buf.erase_chars(2);
    });
}

#[test]
fn ich_and_dch_leave_a_kitty_placement() {
    assert_placement_survives(|buf| {
        buf.set_cursor_pos(Some(1), Some(0));
        buf.insert_spaces(3);
        buf.delete_chars(2);
    });
}

#[test]
fn il_and_dl_leave_a_kitty_placement() {
    assert_placement_survives(|buf| {
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_lines(2);
        buf.delete_lines(1);
    });
}

#[test]
fn declrmm_confined_il_and_dl_leave_a_kitty_placement() {
    assert_placement_survives(|buf| {
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 8);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_lines(2);
        buf.delete_lines(1);
    });
}

#[test]
fn decaln_leaves_a_kitty_placement() {
    assert_placement_survives(Buffer::screen_alignment_test);
}

// ----- ED 2 and ED 3 ----------------------------------------------------------

/// Record a kitty placement of `rows` x 1 cells of `id` (stored first when it is
/// not) with its first row at retained index `row`, as raw instance `instance`.
fn put_at(buf: &mut Buffer, id: u64, instance: u64, row: usize, rows: usize) {
    if !buf.image_store().contains(id) {
        store_image(buf, id, 2, rows);
    }
    buf.place_image_at(
        id,
        row,
        0,
        explicit_size(2, rows),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        instance,
        None,
    );
}

#[test]
fn ed2_removes_visible_and_below_placements_and_keeps_scrollback_ones() {
    let mut buf = Buffer::new(20, 4);
    let (kept, freed) = (next_image_id(), next_image_id());
    for n in 0..10 {
        line(&mut buf, &format!("line{n}"));
    }
    let start = buf.visible_window_start(0);
    assert!(start >= 3);
    // (image, instance, first row, rows): wholly scrolled back; straddling the
    // top of the window; wholly visible.
    put_at(&mut buf, kept, 1, start - 3, 2);
    put_at(&mut buf, freed, 2, start - 1, 2);
    put_at(&mut buf, freed, 3, start + 1, 2);
    assert_eq!(instances(&buf), vec![1, 2, 3]);

    buf.erase_display();

    assert_eq!(instances(&buf), vec![1]);
    assert!(
        buf.image_store().contains(kept),
        "its placement is wholly in the scrollback"
    );
    assert!(
        !buf.image_store().contains(freed),
        "no placement left, and the client cannot name it"
    );
}

#[test]
fn ed2_frees_a_client_id_image_left_without_a_placement() {
    let mut buf = alt_buf(20, 10);
    place(&mut buf, &Put::kitty(5, 1, 2, 2), (0, 0));
    assert!(buf.image_store().contains(5));

    buf.erase_display();

    assert!(buf.placements().is_empty());
    assert!(
        !buf.image_store().contains(5),
        "ED 2 clears the images the client named too"
    );
}

#[test]
fn ed2_frees_an_image_that_was_transmitted_but_never_placed() {
    let mut buf = alt_buf(20, 10);
    store_image(&mut buf, 6, 2, 2);
    store_image(&mut buf, next_image_id(), 2, 2);
    assert_eq!(buf.image_store().len(), 2);

    buf.erase_display();

    assert!(buf.image_store().is_empty());
}

#[test]
fn ed2_keeps_an_image_that_a_virtual_placement_refers_to() {
    let mut buf = alt_buf(20, 10);
    place(&mut buf, &Put::kitty(5, 1, 2, 2), (0, 0));
    let _ = buf.register_virtual_placement(key(5, 0), virtual_size(), 0);
    store_image(&mut buf, 6, 2, 2);

    buf.erase_display();

    assert!(buf.placements().is_empty(), "the real placement went");
    assert!(buf.virtual_placement_for(5, 0).is_some());
    assert!(
        buf.image_store().contains(5),
        "the virtual placement keeps it"
    );
    assert!(!buf.image_store().contains(6));
}

#[test]
fn ed3_removes_every_kitty_placement_and_frees_their_images() {
    let mut buf = Buffer::new(20, 4);
    let (named, unnamed) = (7, next_image_id());
    for n in 0..10 {
        line(&mut buf, &format!("line{n}"));
    }
    let start = buf.visible_window_start(0);
    // One wholly in the scrollback and one visible, of two images.
    put_at(&mut buf, named, 1, start - 3, 1);
    put_at(&mut buf, unnamed, 2, start + 1, 1);
    store_image(&mut buf, 8, 1, 1); // never placed
    let _ = buf.register_virtual_placement(key(9, 0), virtual_size(), 0);
    store_image(&mut buf, 9, 1, 1);

    buf.erase_scrollback();

    assert!(buf.placements().is_empty(), "scrollback included");
    for id in [named, unnamed, 8] {
        assert!(!buf.image_store().contains(id), "image {id} is freed");
    }
    assert!(
        buf.image_store().contains(9),
        "a virtual placement keeps it"
    );
    assert!(buf.virtual_placement_for(9, 0).is_some());
    buf.debug_assert_invariants();
}

#[test]
fn ed3_on_the_alternate_screen_clears_its_placements_and_images() {
    let mut buf = alt_buf(20, 10);
    place(&mut buf, &Put::kitty(5, 1, 2, 2), (0, 0));
    store_image(&mut buf, 6, 1, 1);

    buf.erase_scrollback();

    assert!(buf.placements().is_empty());
    assert!(buf.image_store().is_empty());
}

#[test]
fn ed3_keeps_a_visible_sixel_image_and_its_placement() {
    let mut buf = Buffer::new(20, 4);
    for n in 0..10 {
        line(&mut buf, &format!("line{n}"));
    }
    let sixel = next_image_id();
    let start = buf.visible_window_start(0);
    buf.set_cursor_pos(Some(0), Some(start));
    place(&mut buf, &Put::sixel(sixel, 1, 2, 1), (0, 0));
    let before = stored(&buf);

    buf.erase_scrollback();

    assert!(buf.image_store().contains(sixel));
    assert_eq!(buf.placements().len(), before.len());
    assert_eq!(buf.image_cell_count, 2);
    buf.debug_assert_invariants();
}

// ----- eviction --------------------------------------------------------------

#[test]
fn eviction_drops_a_placement_whose_last_row_is_below_the_base_and_keeps_a_straddler() {
    let mut buf = Buffer::new(10, 3).with_scrollback_limit(50);
    let id = next_image_id();
    for _ in 0..8 {
        buf.handle_lf();
    }
    store_image(&mut buf, id, 2, 3);
    // Rows 0..=2 (last row 2) and rows 2..=4 (last row 4).
    for (instance, row) in [(1, 0), (2, 2)] {
        buf.place_image_at(
            id,
            row,
            0,
            explicit_size(2, 3),
            ImageProtocol::Kitty,
            None,
            None,
            0,
            None,
            instance,
            None,
        );
    }
    assert_eq!(instances(&buf), vec![1, 2]);

    // The base moves to row 3: the first is entirely gone, the second keeps
    // rows 3 and 4.
    assert_eq!(buf.evict_front_rows(3), 3);

    assert_eq!(instances(&buf), vec![2]);
    assert_eq!(buf.row_base(), RowNumber::new(3));
}

#[test]
fn a_placement_leaves_the_store_when_the_scrollback_limit_evicts_it() {
    let mut buf = Buffer::new(10, 3).with_scrollback_limit(20);
    let id = 11;
    store_image(&mut buf, id, 2, 1);
    buf.place_image_at(
        id,
        0,
        0,
        explicit_size(2, 1),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        1,
        None,
    );
    assert_eq!(instances(&buf), vec![1]);

    for n in 0..60 {
        line(&mut buf, &format!("line{n}"));
    }

    assert!(
        buf.placements().is_empty(),
        "scrolled out of the scrollback"
    );
    assert!(
        buf.image_store().contains(id),
        "the client can still place it by id"
    );
}

#[test]
fn eviction_frees_an_image_the_client_cannot_name_with_its_last_placement() {
    let mut buf = Buffer::new(10, 3).with_scrollback_limit(20);
    let id = next_image_id();
    put_at(&mut buf, id, 1, 0, 1);

    for n in 0..60 {
        line(&mut buf, &format!("line{n}"));
    }

    assert!(buf.placements().is_empty());
    assert!(!buf.image_store().contains(id));
}

#[test]
fn eviction_keeps_an_unnameable_image_a_virtual_placement_refers_to() {
    let mut buf = Buffer::new(10, 3).with_scrollback_limit(20);
    let id = next_image_id();
    put_at(&mut buf, id, 1, 0, 1);
    let _ = buf.register_virtual_placement(key(id, 0), virtual_size(), 0);

    for n in 0..60 {
        line(&mut buf, &format!("line{n}"));
    }

    assert!(buf.placements().is_empty());
    assert!(buf.image_store().contains(id));
}

// ----- RIS, parking, ?1049 ---------------------------------------------------

#[test]
fn ris_empties_the_active_and_the_parked_store() {
    // On the alternate screen: the primary store is parked.
    let mut buf = Buffer::new(20, 5);
    place(&mut buf, &Put::kitty(next_image_id(), 1, 2, 2), (0, 0));
    buf.switch_to_alternate();
    place(&mut buf, &Put::kitty(next_image_id(), 2, 2, 2), (0, 0));
    assert_eq!(instances(&buf), vec![2]);

    buf.full_reset();

    assert!(buf.placements().is_empty());
    buf.switch_to_alternate();
    assert!(buf.placements().is_empty(), "the alternate is blank");
    buf.switch_to_primary();
    assert!(buf.placements().is_empty());

    // On the primary screen: the alternate store is parked.
    let mut buf = Buffer::new(20, 5);
    buf.switch_to_alternate();
    place(&mut buf, &Put::kitty(next_image_id(), 3, 2, 2), (0, 0));
    buf.switch_to_primary();
    place(&mut buf, &Put::kitty(next_image_id(), 4, 2, 2), (0, 0));

    buf.full_reset();

    assert!(buf.placements().is_empty());
    buf.switch_to_alternate();
    assert!(buf.placements().is_empty(), "the parked alternate is gone");
}

#[test]
fn parking_moves_each_screens_store_with_the_screen() {
    let mut buf = Buffer::new(20, 5);
    place(&mut buf, &Put::kitty(next_image_id(), 1, 2, 2), (0, 0));

    buf.switch_to_alternate();
    assert!(buf.placements().is_empty(), "a fresh alternate screen");
    place(&mut buf, &Put::kitty(next_image_id(), 2, 2, 2), (3, 1));
    assert_eq!(instances(&buf), vec![2]);

    buf.switch_to_primary();
    assert_eq!(instances(&buf), vec![1], "the primary store came back");

    buf.switch_to_alternate();
    assert_eq!(instances(&buf), vec![2], "the alternate store persisted");
}

#[test]
fn the_alternate_clear_empties_the_alternate_store() {
    let mut buf = Buffer::new(20, 5);
    place(&mut buf, &Put::kitty(next_image_id(), 1, 2, 2), (0, 0));
    buf.switch_to_alternate();
    place(&mut buf, &Put::kitty(next_image_id(), 2, 2, 2), (0, 0));

    // Active alternate screen cleared in place.
    buf.clear_alternate_screen();
    assert!(buf.placements().is_empty());

    // Parked alternate screen cleared on entry.
    place(&mut buf, &Put::kitty(next_image_id(), 3, 2, 2), (0, 0));
    buf.switch_to_primary();
    assert_eq!(instances(&buf), vec![1], "the primary is untouched");
    buf.switch_to_alternate_cleared();
    assert!(buf.placements().is_empty());
    buf.switch_to_primary();
    assert_eq!(instances(&buf), vec![1]);
}

// ----- reflow ------------------------------------------------------------------

/// A primary screen with one 16-column text row, then a kitty placement on the
/// next row.
fn text_then_placement() -> (Buffer, RowNumber) {
    let mut buf = Buffer::new(20, 6);
    line(&mut buf, "AAAAAAAAAAAAAAAA");
    place(&mut buf, &Put::kitty(next_image_id(), 6, 2, 1), (0, 1));
    let origin = origin_of(only_placement(&buf)).0;
    (buf, origin)
}

#[test]
fn a_narrowing_and_a_widening_reflow_keep_the_origin_on_its_text_row() {
    let (mut buf, old_origin) = text_then_placement();

    // Narrowing: the 16-column text row wraps into 4 rows, pushing the image
    // line down.
    let _ = buf.set_size(5, 6, 0);
    let remap = buf.take_reflow_remap().expect("the width changed");
    let narrowed = origin_of(only_placement(&buf)).0;
    assert_eq!(Some(narrowed), remap.map_start(old_origin));
    assert_ne!(narrowed, old_origin);
    assert_eq!(
        buf.row_index_of(narrowed),
        Some(4),
        "after the wrapped text"
    );

    // Widening: the text joins back up and the image line rises with it.
    let _ = buf.set_size(20, 6, 0);
    let remap = buf.take_reflow_remap().expect("the width changed");
    let widened = origin_of(only_placement(&buf)).0;
    assert_eq!(Some(widened), remap.map_start(narrowed));
    assert_eq!(buf.row_index_of(widened), Some(1));
}

#[test]
fn a_reflow_while_the_alternate_screen_is_up_remaps_the_parked_primary_store() {
    let (mut buf, _) = text_then_placement();
    buf.switch_to_alternate();
    place(&mut buf, &Put::kitty(next_image_id(), 7, 2, 1), (0, 0));
    let alternate_origin = origin_of(only_placement(&buf));

    let _ = buf.set_size(5, 6, 0);

    // The alternate store never reflows: its origin row is unchanged.
    assert_eq!(origin_of(only_placement(&buf)), alternate_origin);

    buf.switch_to_primary();
    assert_eq!(instances(&buf), vec![6]);
    assert_eq!(buf.row_index_of(origin_of(only_placement(&buf)).0), Some(4));
}

// ----- virtual placements --------------------------------------------------------

fn virtual_size() -> PlacementSize {
    PlacementSize {
        cols: 4,
        rows: 3,
        mode: ImageSizeMode::ExplicitCells,
    }
}

fn key(image_id: u64, placement_id: u32) -> PlacementKey {
    PlacementKey {
        image_id,
        placement_id,
    }
}

#[test]
fn registering_a_virtual_placement_stores_it_and_returns_its_instance() {
    let mut buf = Buffer::new(20, 5);
    assert!(!buf.has_virtual_placements());

    let instance = buf.register_virtual_placement(key(9, 2), virtual_size(), -5);

    assert!(buf.has_virtual_placements());
    let stored = buf.virtual_placement_for(9, 2).expect("registered");
    assert_eq!(stored.instance, instance);
    assert_eq!(stored.key, key(9, 2));
    assert_eq!(stored.size, virtual_size());
    assert_eq!(stored.z_index, -5);
    assert!(
        buf.placements().is_empty(),
        "a virtual placement is not a placement"
    );
}

#[test]
fn a_named_virtual_re_registration_replaces_in_place_and_keeps_the_instance() {
    let mut buf = Buffer::new(20, 5);
    let first = buf.register_virtual_placement(key(9, 2), virtual_size(), 0);
    let bigger = PlacementSize {
        cols: 8,
        ..virtual_size()
    };

    let second = buf.register_virtual_placement(key(9, 2), bigger, 3);

    assert_eq!(second, first, "the instance survives a replace");
    assert_eq!(buf.placements().virtual_len(), 1);
    let stored = buf.virtual_placement_for(9, 2).unwrap();
    assert_eq!(stored.size, bigger);
    assert_eq!(stored.z_index, 3);
}

#[test]
fn unnamed_virtual_registrations_coexist_and_id_zero_finds_the_newest() {
    let mut buf = Buffer::new(20, 5);
    let older = buf.register_virtual_placement(key(9, 0), virtual_size(), 0);
    let newer = buf.register_virtual_placement(key(9, 0), virtual_size(), 0);
    let named = buf.register_virtual_placement(key(9, 4), virtual_size(), 0);

    assert_ne!(older, newer);
    assert_eq!(buf.placements().virtual_len(), 3);
    assert_eq!(
        buf.virtual_placement_for(9, 0).unwrap().instance,
        named,
        "id 0 takes the image's most recently created, named or not"
    );
    assert_eq!(buf.virtual_placement_for(9, 4).unwrap().instance, named);
    assert!(
        buf.virtual_placement_for(9, 5).is_none(),
        "a non-zero id matches exactly: no fallback to the unnamed ones"
    );
    assert!(buf.virtual_placement_for(8, 0).is_none(), "other image");
}

#[test]
fn registering_past_the_virtual_cap_evicts_the_oldest() {
    let mut buf = Buffer::new(20, 5);
    for n in 0..=MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
        let _ = buf.register_virtual_placement(
            key(u64::try_from(n).unwrap() + 1, 0),
            virtual_size(),
            0,
        );
    }

    assert_eq!(
        buf.placements().virtual_len(),
        MAX_VIRTUAL_PLACEMENTS_PER_SCREEN
    );
    assert!(buf.virtual_placement_for(1, 0).is_none(), "oldest evicted");
    assert!(
        buf.virtual_placement_for(
            u64::try_from(MAX_VIRTUAL_PLACEMENTS_PER_SCREEN).unwrap() + 1,
            0
        )
        .is_some(),
        "the newest stays"
    );
}

#[test]
fn removing_the_virtual_placements_of_an_image_counts_and_spares_others() {
    let mut buf = Buffer::new(20, 5);
    let _ = buf.register_virtual_placement(key(9, 0), virtual_size(), 0);
    let _ = buf.register_virtual_placement(key(9, 3), virtual_size(), 0);
    let _ = buf.register_virtual_placement(key(10, 0), virtual_size(), 0);

    assert_eq!(buf.remove_virtual_placements_of_image(9), 2);

    assert!(buf.virtual_placement_for(9, 0).is_none());
    assert!(buf.virtual_placement_for(9, 3).is_none());
    assert!(buf.virtual_placement_for(10, 0).is_some());
    assert_eq!(buf.remove_virtual_placements_of_image(9), 0);
}

#[test]
fn removing_all_virtual_placements_empties_only_the_active_screen() {
    let mut buf = Buffer::new(20, 5);
    let _ = buf.register_virtual_placement(key(1, 0), virtual_size(), 0);
    buf.switch_to_alternate();
    let _ = buf.register_virtual_placement(key(2, 0), virtual_size(), 0);
    let _ = buf.register_virtual_placement(key(3, 0), virtual_size(), 0);

    assert_eq!(buf.remove_all_virtual_placements(), 2);

    assert!(!buf.has_virtual_placements());
    buf.switch_to_primary();
    assert!(
        buf.virtual_placement_for(1, 0).is_some(),
        "primary untouched"
    );
}

#[test]
fn virtual_placements_are_per_screen_and_visible_on_a_parked_screen() {
    let mut buf = Buffer::new(20, 5);
    let _ = buf.register_virtual_placement(key(1, 0), virtual_size(), 0);

    buf.switch_to_alternate();
    assert!(!buf.has_virtual_placements(), "a fresh alternate screen");
    assert!(buf.virtual_placement_for(1, 0).is_none());
    assert!(
        buf.virtual_placement_on_screen(BufferType::Primary, 1, 0)
            .is_some(),
        "the parked primary answers from its own store"
    );
    assert!(
        buf.virtual_placement_on_screen(BufferType::Alternate, 1, 0)
            .is_none()
    );

    buf.switch_to_primary();
    assert!(buf.virtual_placement_for(1, 0).is_some());
}

#[test]
fn a_screen_that_was_never_entered_has_no_virtual_placements() {
    let buf = Buffer::new(20, 5);
    assert!(
        buf.virtual_placement_on_screen(BufferType::Alternate, 1, 0)
            .is_none()
    );
}

#[test]
fn the_alternate_clears_and_ris_empty_the_virtual_placements() {
    let mut buf = Buffer::new(20, 5);
    let _ = buf.register_virtual_placement(key(1, 0), virtual_size(), 0);
    buf.switch_to_alternate();
    let _ = buf.register_virtual_placement(key(2, 0), virtual_size(), 0);

    // Active alternate screen cleared in place.
    buf.clear_alternate_screen();
    assert!(!buf.has_virtual_placements());

    // Parked alternate screen cleared on entry.
    let _ = buf.register_virtual_placement(key(3, 0), virtual_size(), 0);
    buf.switch_to_primary();
    buf.switch_to_alternate_cleared();
    assert!(!buf.has_virtual_placements());
    buf.switch_to_primary();
    assert!(
        buf.virtual_placement_for(1, 0).is_some(),
        "the primary survives an alternate clear"
    );

    // RIS drops both screens'.
    let _ = buf.register_virtual_placement(key(4, 0), virtual_size(), 0);
    buf.full_reset();
    assert!(!buf.has_virtual_placements());
    buf.switch_to_alternate();
    assert!(!buf.has_virtual_placements());
}

// ----- relative placements ----------------------------------------------

use crate::placement_store::PlacementError;

/// A relative placement of `image_id` (a one-cell tile), `placement_id`
/// naming it (0 leaves it unnamed), `(h, v)` from `parent`.
fn relative(
    image_id: u64,
    placement_id: u32,
    parent: PlacementInstance,
    (h, v): (i32, i32),
) -> Placement {
    Placement {
        key: PlacementKey {
            image_id,
            placement_id,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::RelativeToPlacement { parent, h, v },
        size: PlacementSize {
            cols: 1,
            rows: 1,
            mode: ImageSizeMode::ExplicitCells,
        },
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: crate::placement_store::RowClip::default(),
        revision: crate::placement_store::PlacementsGeneration::default(),
    }
}

/// How many cells of the buffer show image `image_id`.
fn cells_of(buf: &Buffer, image_id: u64) -> usize {
    buf.rows
        .iter()
        .flat_map(|row| row.cells_for_image_scan().iter())
        .filter(|cell| {
            cell.image_placement()
                .is_some_and(|p| p.image_id == image_id)
        })
        .count()
}

/// A screen holding a parent placement of image `parent_image` at
/// `(col, row)` and a child of image `child_image` `(h, v)` from it.
fn parent_and_child(
    buf: &mut Buffer,
    (parent_image, child_image): (u64, u64),
    parent_put: &Put,
    at: (usize, usize),
    offset: (i32, i32),
) -> (PlacementInstance, PlacementInstance) {
    place(buf, parent_put, at);
    let parent = buf
        .placements()
        .iter()
        .find(|p| p.key.image_id == parent_image)
        .expect("the parent was recorded")
        .instance;
    store_image(buf, child_image, 1, 1);
    let child = buf
        .place_relative_image(relative(child_image, 0, parent, offset))
        .expect("the parent is stored");
    (parent, child)
}

#[test]
fn a_relative_placement_is_stored_with_its_anchor_and_resolves_from_its_parent() {
    let mut buf = alt_buf(20, 10);
    let (parent_id, child_id) = (next_image_id(), next_image_id());
    let (parent, child) = parent_and_child(
        &mut buf,
        (parent_id, child_id),
        &Put::kitty(parent_id, 30, 2, 2),
        (3, 2),
        (4, 3),
    );

    let stored = buf.placements().get(child).expect("the child is stored");
    assert_eq!(
        stored.anchor,
        PlacementAnchor::RelativeToPlacement { parent, h: 4, v: 3 }
    );
    let resolved = buf
        .resolved_placements()
        .iter()
        .find(|p| p.instance == child)
        .copied()
        .expect("the child resolves");
    assert_eq!(
        (resolved.origin_row, resolved.origin_col),
        (buf.rows.number_of(5), 7),
        "the parent's origin (row 2, column 3) plus (4, 3)"
    );
    assert_eq!(cells_of(&buf, child_id), 0, "kitty stamps no cell");
}

#[test]
fn a_relative_re_put_replaces_in_place_and_resolves_at_the_new_offset() {
    let mut buf = alt_buf(20, 10);
    let (parent_id, child_id) = (next_image_id(), next_image_id());
    let (parent, first) = parent_and_child(
        &mut buf,
        (parent_id, child_id),
        &Put::kitty(parent_id, 30, 2, 2),
        (3, 2),
        (1, 1),
    );
    // A named child, so a second put names the same placement.
    let named = buf
        .place_relative_image(relative(child_id, 6, parent, (1, 1)))
        .expect("stored");
    assert_ne!(named, first, "an unnamed child is a placement of its own");

    let again = buf
        .place_relative_image(relative(child_id, 6, parent, (5, 4)))
        .expect("stored");

    assert_eq!(again, named, "a named re-put keeps its instance");
    assert_eq!(
        buf.placements()
            .iter()
            .filter(|p| p.key.image_id == child_id && p.key.placement_id == 6)
            .count(),
        1
    );
    let resolved = buf
        .resolved_placements()
        .iter()
        .find(|p| p.instance == named)
        .copied()
        .expect("the child still resolves");
    assert_eq!(
        (resolved.origin_row, resolved.origin_col),
        (buf.rows.number_of(6), 8),
        "the parent's origin (row 2, column 3) plus the new offset (5, 4)"
    );
}

#[test]
fn a_relative_placement_with_a_missing_parent_or_a_cycle_is_refused_and_changes_nothing() {
    let mut buf = alt_buf(20, 10);
    let id = next_image_id();
    store_image(&mut buf, id, 1, 1);
    let generation = buf.placements().generation();

    assert_eq!(
        buf.place_relative_image(relative(id, 0, PlacementInstance::new(), (0, 0))),
        Err(PlacementError::MissingParent)
    );
    assert_eq!(buf.placements().generation(), generation);
    assert_eq!(cells_of(&buf, id), 0);

    // A cycle: re-put a parent under its own child.
    let mut put = Put::kitty(id, 50, 1, 1);
    put.placement_id = Some(1);
    place(&mut buf, &put, (0, 0));
    let root = buf.placements().iter().next().unwrap().instance;
    let child = buf
        .place_relative_image(relative(id + 1, 2, root, (1, 1)))
        .expect("stored");
    let generation = buf.placements().generation();
    assert_eq!(
        buf.place_relative_image(relative(id, 1, child, (0, 0))),
        Err(PlacementError::WouldCycle)
    );
    assert_eq!(buf.placements().generation(), generation, "nothing changed");
}

/// Every way the buffer removes a parent's placement takes its relative
/// children's placements with it.
#[test]
fn removing_a_parent_removes_its_relative_children() {
    type Remove = fn(&mut Buffer, u64);
    let removals: [(&str, Remove); 5] = [
        ("by image id", |buf, id| {
            buf.clear_image_placements_by_id(id);
        }),
        ("by key", |buf, id| {
            remove(
                buf,
                PlacementSelector::Key(PlacementKey {
                    image_id: id,
                    placement_id: 5,
                }),
            );
        }),
        ("by z-index", |buf, _| {
            remove(buf, PlacementSelector::WithZ(-3));
        }),
        ("of the image", |buf, id| buf.remove_placements_of_image(id)),
        ("erase display", |buf, _| buf.erase_display()),
    ];
    for (name, remove) in removals {
        let mut buf = alt_buf(20, 10);
        let (parent_id, child_id) = (next_image_id(), next_image_id());
        let mut put = Put::kitty(parent_id, 30, 2, 2);
        put.placement_id = Some(5);
        put.z_index = -3;
        let (_, child) = parent_and_child(&mut buf, (parent_id, child_id), &put, (3, 2), (1, 1));
        assert!(buf.placements().get(child).is_some(), "{name}: setup");

        remove(&mut buf, parent_id);

        assert!(
            buf.placements().get(child).is_none(),
            "{name}: the child left the store"
        );
        assert_eq!(buf.image_cell_count, 0, "{name}: no kitty cell was stamped");
    }
}

/// Every image cell the buffer holds, for the cell-count invariant.
fn cells_of_all(buf: &Buffer) -> usize {
    buf.rows
        .iter()
        .flat_map(|row| row.cells_for_image_scan().iter())
        .filter(|cell| cell.has_image())
        .count()
}

#[test]
fn evicting_a_parents_rows_clears_its_relative_children() {
    let mut buf = Buffer::new(20, 4);
    // Every screen row exists, so the child's row can be stamped.
    buf.set_cursor_pos(Some(0), Some(3));
    buf.set_cursor_pos(Some(0), Some(0));
    let (parent_id, child_id) = (next_image_id(), next_image_id());
    // The parent on the first row, its child below it.
    let (_, child) = parent_and_child(
        &mut buf,
        (parent_id, child_id),
        &Put::kitty(parent_id, 30, 1, 1),
        (0, 0),
        (0, 2),
    );
    assert!(buf.placements().get(child).is_some(), "setup");

    // Scroll until the parent's row is evicted from the scrollback.
    for _ in 0..20_000 {
        buf.handle_lf();
        if buf.placements().get(child).is_none() {
            break;
        }
    }

    assert!(
        buf.placements().iter().all(|p| p.key.image_id != parent_id),
        "setup: the parent was evicted"
    );
    assert!(
        buf.placements().get(child).is_none(),
        "the child went with its parent"
    );
    assert_eq!(buf.image_cell_count, cells_of_all(&buf));
}

#[test]
fn a_parent_re_put_elsewhere_keeps_its_children_following() {
    let mut buf = alt_buf(20, 10);
    let (parent_id, child_id) = (next_image_id(), next_image_id());
    let mut put = Put::kitty(parent_id, 30, 2, 2);
    put.placement_id = Some(5);
    let (parent, child) = parent_and_child(&mut buf, (parent_id, child_id), &put, (3, 2), (1, 1));

    // The same named placement again, elsewhere, with a newly minted instance.
    let mut again = Put::kitty(parent_id, 31, 2, 2);
    again.placement_id = Some(5);
    place(&mut buf, &again, (8, 6));

    assert_eq!(
        buf.placements().instance_for_key(PlacementKey {
            image_id: parent_id,
            placement_id: 5
        }),
        Some(parent),
        "the parent kept its identity"
    );
    let resolved = buf
        .resolved_placements()
        .iter()
        .find(|p| p.instance == child)
        .copied()
        .expect("the child still resolves");
    assert_eq!(
        (resolved.origin_row, resolved.origin_col),
        (buf.rows.number_of(7), 9),
        "the child follows: the parent's new origin (row 6, column 8) plus (1, 1)"
    );
}
