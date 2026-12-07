// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: the placement list for the snapshot window, and the placements'
//! share of the per-row render basis.
//!
//! The list holds the active screen's placements that still show a row of the
//! flatten window. The row basis carries, for every window row, the placements
//! covering it (plus the row below a placement shifted down by a sub-cell
//! offset), so a change made only to the placement store -- no cell touched --
//! still moves the content epoch of exactly the rows it affects.

use std::sync::Arc;

use freminal_common::buffer_states::{row_number::RowNumber, tchar::TChar};

use crate::{
    buffer::Buffer,
    image_store::{ImageProtocol, ImageSizeMode, SubCellOffset},
    placement_store::{
        Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementSize,
        PlacementsGeneration, ResolvedPlacement, RowClip,
    },
};

/// A primary screen whose `height` rows all exist.
fn screen(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.set_cursor_pos(Some(0), Some(height - 1));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows.len(), height, "every screen row exists");
    buf
}

/// A screen with `scrollback` rows above its `height` live rows.
fn screen_with_scrollback(width: usize, height: usize, scrollback: usize) -> Buffer {
    let mut buf = screen(width, height);
    for _ in 0..scrollback {
        buf.set_cursor_pos(Some(0), Some(height - 1));
        buf.handle_lf();
    }
    assert_eq!(buf.rows.len(), height + scrollback);
    buf
}

/// A kitty placement of image `image_id`, `rows` rows tall, whose top-left
/// cell is on the row numbered `origin_row`.
fn placement(image_id: u64, origin_row: RowNumber, rows: u32) -> Placement {
    Placement {
        key: PlacementKey {
            image_id,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::Absolute {
            origin_row,
            origin_col: 0,
        },
        size: PlacementSize {
            cols: 2,
            rows,
            mode: ImageSizeMode::ExplicitCells,
        },
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    }
}

/// Store `placement` without touching any cell; returns its instance.
fn store(buf: &mut Buffer, placement: Placement) -> PlacementInstance {
    buf.placements
        .insert(placement)
        .expect("the placement is absolute, so the store accepts it")
        .instance
}

/// The image ids of a list, in order.
fn image_ids(list: &[ResolvedPlacement]) -> Vec<u64> {
    list.iter().map(|p| p.image_id).collect()
}

/// Merge the window and read its row epochs, as a snapshot does.
fn epochs(buf: &mut Buffer, extra_rows: usize) -> Arc<[u64]> {
    let _ = buf.visible_as_tchars_and_tags_extended_arc(0, extra_rows);
    buf.visible_row_epochs(0, extra_rows)
}

/// The rows whose epoch differs between two reads of the same window.
fn bumped(before: &[u64], after: &[u64]) -> Vec<usize> {
    assert_eq!(before.len(), after.len());
    (0..before.len())
        .filter(|&row| before[row] != after[row])
        .collect()
}

// ----- the window list -----------------------------------------------------------

#[test]
fn list_holds_only_placements_that_intersect_the_window() {
    // 3 live rows over 10 rows of scrollback: the window is rows 10..=12.
    let mut buf = screen_with_scrollback(10, 3, 10);
    store(&mut buf, placement(1, RowNumber::new(1), 2)); // rows 1-2: scrollback
    store(&mut buf, placement(2, RowNumber::new(9), 2)); // rows 9-10: reaches in
    store(&mut buf, placement(3, RowNumber::new(11), 1)); // row 11: inside
    store(&mut buf, placement(4, RowNumber::new(13), 1)); // below the window

    let list = buf.placements_in_window(0, 0);
    assert_eq!(image_ids(&list), vec![2, 3], "creation order, window only");
    assert_eq!(list[0].origin_row, RowNumber::new(9));
}

#[test]
fn list_follows_the_scroll_offset() {
    let mut buf = screen_with_scrollback(10, 3, 10);
    store(&mut buf, placement(1, RowNumber::new(4), 1));
    store(&mut buf, placement(2, RowNumber::new(11), 1));

    assert_eq!(image_ids(&buf.placements_in_window(0, 0)), vec![2]);
    // Scrolled back 7 rows, the window is rows 3..=5.
    assert_eq!(image_ids(&buf.placements_in_window(7, 0)), vec![1]);
}

#[test]
fn extra_rows_bring_in_placements_above_the_window() {
    let mut buf = screen_with_scrollback(10, 3, 10);
    store(&mut buf, placement(1, RowNumber::new(8), 1));
    store(&mut buf, placement(2, RowNumber::new(11), 1));

    assert_eq!(image_ids(&buf.placements_in_window(0, 0)), vec![2]);
    assert_eq!(image_ids(&buf.placements_in_window(0, 1)), vec![2]);
    assert_eq!(
        image_ids(&buf.placements_in_window(0, 2)),
        vec![1, 2],
        "row 8 is in the window extended by 2"
    );
}

#[test]
fn a_clipped_placement_counts_by_the_rows_it_still_shows() {
    let mut buf = screen_with_scrollback(10, 3, 10);
    // Rows 8-10 would reach the window; its top two rows are clipped away, so
    // only row 10 is shown.
    let mut clipped = placement(1, RowNumber::new(8), 3);
    clipped.clip = RowClip { top: 2, bottom: 0 };
    store(&mut buf, clipped);
    // Rows 9-10, the bottom row clipped: only row 9, out of the window.
    let mut clipped_below = placement(2, RowNumber::new(9), 2);
    clipped_below.clip = RowClip { top: 0, bottom: 1 };
    store(&mut buf, clipped_below);

    assert_eq!(image_ids(&buf.placements_in_window(0, 0)), vec![1]);
}

#[test]
fn a_y_offset_lists_a_placement_whose_spill_row_is_the_window_top() {
    // Window rows 10..=12. A placement covering rows 8-9 ends just above the
    // window; shifted down by part of a cell, its last row spills into row 10.
    let mut buf = screen_with_scrollback(10, 3, 10);
    let mut shifted = placement(1, RowNumber::new(8), 2);
    shifted.subcell_offset = Some(SubCellOffset { x: 0, y: 3 });
    store(&mut buf, shifted);
    let unshifted = placement(2, RowNumber::new(8), 2);
    store(&mut buf, unshifted);
    let mut x_only = placement(3, RowNumber::new(8), 2);
    x_only.subcell_offset = Some(SubCellOffset { x: 3, y: 0 });
    store(&mut buf, x_only);

    assert_eq!(
        image_ids(&buf.placements_in_window(0, 0)),
        vec![1],
        "only the placement with a Y offset reaches the window"
    );

    // The damage marks agree: the window's first row is marked for exactly the
    // placement the list holds, so the list and the marks cannot drift.
    let before = epochs(&mut buf, 0);
    let _ = buf.placements.remove_where(|p| p.key.image_id != 1);
    let after_removal = epochs(&mut buf, 0);
    assert_eq!(
        bumped(&before, &after_removal),
        Vec::<usize>::new(),
        "removing the placements that touch no window row changes nothing"
    );
    let instance = buf
        .placements
        .iter()
        .next()
        .map(|p| p.instance)
        .expect("the shifted placement is still stored");
    let _ = buf.placements.remove(instance);
    let after = epochs(&mut buf, 0);
    assert_eq!(
        bumped(&after_removal, &after),
        vec![0],
        "the spill row is the window's first row"
    );
}

#[test]
fn each_screen_lists_its_own_placements() {
    let mut buf = screen(10, 3);
    store(&mut buf, placement(1, RowNumber::new(0), 1));
    assert_eq!(image_ids(&buf.placements_in_window(0, 0)), vec![1]);

    buf.enter_fresh_alternate();
    buf.set_cursor_pos(Some(0), Some(2));
    buf.set_cursor_pos(Some(0), Some(0));
    assert!(
        buf.placements_in_window(0, 0).is_empty(),
        "the primary screen's placement is not on the alternate screen"
    );
    let alt_row = buf.placement_window(0, 0).0;
    assert!(alt_row.is_alternate());
    store(&mut buf, placement(2, alt_row, 1));
    let list = buf.placements_in_window(0, 0);
    assert_eq!(image_ids(&list), vec![2]);
    assert!(list[0].origin_row.is_alternate());

    buf.switch_to_primary();
    assert_eq!(
        image_ids(&buf.placements_in_window(0, 0)),
        vec![1],
        "back on the primary screen, only its own placement is listed"
    );
}

#[test]
fn resolved_placements_lists_everything_in_creation_order() {
    let mut buf = screen_with_scrollback(10, 3, 10);
    store(&mut buf, placement(1, RowNumber::new(1), 1));
    store(&mut buf, placement(2, RowNumber::new(12), 1));
    assert_eq!(image_ids(&buf.resolved_placements()), vec![1, 2]);
}

// ----- dirtiness -----------------------------------------------------------------

#[test]
fn a_placement_change_makes_the_window_dirty_until_it_is_merged() {
    let mut buf = screen(10, 6);
    let _ = epochs(&mut buf, 0);
    assert!(
        !buf.any_visible_dirty_extended(0, 0),
        "nothing changed since the merge"
    );

    let instance = store(&mut buf, placement(1, RowNumber::new(1), 2));
    assert!(
        buf.any_visible_dirty_extended(0, 0),
        "a store-only insert dirties no cell yet must re-run the merge"
    );
    let _ = epochs(&mut buf, 0);
    assert!(!buf.any_visible_dirty_extended(0, 0));

    let _ = buf.placements.remove(instance);
    assert!(
        buf.any_visible_dirty_extended(0, 0),
        "so does a store-only delete"
    );
}

#[test]
fn an_unchanged_store_keeps_every_epoch() {
    let mut buf = screen(10, 6);
    store(&mut buf, placement(1, RowNumber::new(1), 2));
    let first = epochs(&mut buf, 0);
    let second = epochs(&mut buf, 0);
    assert_eq!(first, second);
    assert!(!buf.any_visible_dirty_extended(0, 0));
}

// ----- per-row epochs ------------------------------------------------------------

#[test]
fn a_store_only_insert_bumps_exactly_the_covered_rows() {
    let mut buf = screen(10, 6);
    let before = epochs(&mut buf, 0);
    store(&mut buf, placement(1, RowNumber::new(1), 2));
    let after = epochs(&mut buf, 0);
    assert_eq!(bumped(&before, &after), vec![1, 2]);
}

#[test]
fn a_store_only_delete_bumps_the_rows_it_covered() {
    let mut buf = screen(10, 6);
    let instance = store(&mut buf, placement(1, RowNumber::new(2), 2));
    let before = epochs(&mut buf, 0);
    let _ = buf.placements.remove(instance);
    let after = epochs(&mut buf, 0);
    assert_eq!(bumped(&before, &after), vec![2, 3]);
}

#[test]
fn a_move_bumps_the_old_and_the_new_rows() {
    let mut buf = screen(10, 8);
    let instance = store(&mut buf, placement(1, RowNumber::new(1), 2));
    let before = epochs(&mut buf, 0);
    let _ = buf.placements.update(instance, |p| {
        p.anchor = PlacementAnchor::Absolute {
            origin_row: RowNumber::new(5),
            origin_col: 0,
        };
    });
    let after = epochs(&mut buf, 0);
    assert_eq!(
        bumped(&before, &after),
        vec![1, 2, 5, 6],
        "rows 1-2 lost it, rows 5-6 gained it, rows 0, 3, 4, 7 are untouched"
    );
}

#[test]
fn a_move_that_overlaps_its_old_rows_bumps_the_union() {
    let mut buf = screen(10, 8);
    let instance = store(&mut buf, placement(1, RowNumber::new(1), 3));
    let before = epochs(&mut buf, 0);
    let _ = buf.placements.update(instance, |p| {
        p.anchor = PlacementAnchor::Absolute {
            origin_row: RowNumber::new(2),
            origin_col: 0,
        };
    });
    let after = epochs(&mut buf, 0);
    // Rows 2-3 are covered before and after, by a placement that moved: the
    // mark's origin differs, so they bump too.
    assert_eq!(bumped(&before, &after), vec![1, 2, 3, 4]);
}

#[test]
fn a_z_change_bumps_only_the_covered_rows() {
    let mut buf = screen(10, 6);
    let instance = store(&mut buf, placement(1, RowNumber::new(2), 2));
    let before = epochs(&mut buf, 0);
    let _ = buf.placements.update(instance, |p| p.z_index = -5);
    let after = epochs(&mut buf, 0);
    assert_eq!(bumped(&before, &after), vec![2, 3]);
}

#[test]
fn a_crop_change_bumps_only_the_covered_rows() {
    use crate::image_store::SourceCrop;
    let mut buf = screen(10, 6);
    let instance = store(&mut buf, placement(1, RowNumber::new(2), 2));
    let before = epochs(&mut buf, 0);
    let _ = buf.placements.update(instance, |p| {
        p.source_crop = Some(SourceCrop {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        });
    });
    let after = epochs(&mut buf, 0);
    assert_eq!(bumped(&before, &after), vec![2, 3]);
}

#[test]
fn a_clip_change_bumps_the_rows_it_covered_and_the_ones_it_still_covers() {
    let mut buf = screen(10, 6);
    let instance = store(&mut buf, placement(1, RowNumber::new(1), 3));
    let before = epochs(&mut buf, 0);
    let _ = buf
        .placements
        .update(instance, |p| p.clip = RowClip { top: 1, bottom: 0 });
    let after = epochs(&mut buf, 0);
    assert_eq!(
        bumped(&before, &after),
        vec![1, 2, 3],
        "row 1 is cut; rows 2-3 keep the placement but with another clip"
    );
}

#[test]
fn a_y_offset_marks_the_row_below_the_placement() {
    let mut buf = screen(10, 6);
    let mut shifted = placement(1, RowNumber::new(1), 2);
    shifted.subcell_offset = Some(SubCellOffset { x: 0, y: 3 });
    let before = epochs(&mut buf, 0);
    store(&mut buf, shifted);
    let after = epochs(&mut buf, 0);
    assert_eq!(
        bumped(&before, &after),
        vec![1, 2, 3],
        "rows 1-2 are covered; the shifted last row spills into row 3"
    );
}

#[test]
fn an_x_only_offset_does_not_spill() {
    let mut buf = screen(10, 6);
    let mut shifted = placement(1, RowNumber::new(1), 2);
    shifted.subcell_offset = Some(SubCellOffset { x: 3, y: 0 });
    let before = epochs(&mut buf, 0);
    store(&mut buf, shifted);
    let after = epochs(&mut buf, 0);
    assert_eq!(bumped(&before, &after), vec![1, 2]);
}

#[test]
fn a_placement_above_the_window_bumps_only_the_rows_it_reaches() {
    // Window rows 10..=12 of 13; a placement covering rows 9-10 touches window
    // row 0 only.
    let mut buf = screen_with_scrollback(10, 3, 10);
    let before = epochs(&mut buf, 0);
    store(&mut buf, placement(1, RowNumber::new(9), 2));
    let after = epochs(&mut buf, 0);
    assert_eq!(bumped(&before, &after), vec![0]);
}

#[test]
fn a_placement_outside_the_window_bumps_nothing() {
    let mut buf = screen_with_scrollback(10, 3, 10);
    let before = epochs(&mut buf, 0);
    store(&mut buf, placement(1, RowNumber::new(2), 2));
    let after = epochs(&mut buf, 0);
    assert_eq!(bumped(&before, &after), Vec::<usize>::new());
}

#[test]
fn a_placement_change_is_seen_through_the_reused_prefix() {
    // A dirty cell on the last row makes the merge incremental: rows above it
    // are reused from the previous merge. A placement change on rows inside
    // that prefix must still bump them.
    let mut buf = screen(10, 6);
    let before = epochs(&mut buf, 0);
    store(&mut buf, placement(1, RowNumber::new(1), 2));
    buf.set_cursor_pos(Some(0), Some(5));
    buf.insert_text(&[TChar::Ascii(b'x')]);
    let after = epochs(&mut buf, 0);
    assert_eq!(
        bumped(&before, &after),
        vec![1, 2, 5],
        "the covered rows bump, the written row bumps, the rest carry"
    );
}

#[test]
fn a_cell_change_alone_keeps_the_placement_rows_stable() {
    let mut buf = screen(10, 6);
    store(&mut buf, placement(1, RowNumber::new(1), 2));
    let before = epochs(&mut buf, 0);
    buf.set_cursor_pos(Some(0), Some(5));
    buf.insert_text(&[TChar::Ascii(b'x')]);
    let after = epochs(&mut buf, 0);
    assert_eq!(bumped(&before, &after), vec![5]);
}

// ----- placements relative to a virtual placement --------------------------------

/// Write a `rows x cols` block of Unicode placeholder text naming
/// `(image_id, placement_id)`, its top-left cell at screen `(row, col)`: the
/// image id in the foreground colour, the placement id in the underline
/// colour, and each cell's row and column marks explicit.
fn write_placeholders(
    buf: &mut Buffer,
    (image_id, placement_id): (u8, u8),
    (row, col): (usize, usize),
    (rows, cols): (usize, usize),
) {
    use freminal_common::buffer_states::{
        cell_width::CellWidth, format_tag::FormatTag, unicode_cells::Cluster,
    };
    use freminal_common::colors::TerminalColor;

    /// The marks for table indices 0, 1 and 2.
    const MARKS: [char; 3] = ['\u{0305}', '\u{030D}', '\u{030E}'];

    let mut tag = FormatTag::default();
    tag.colors.color = TerminalColor::PaletteIndex(image_id);
    tag.colors.underline_color = TerminalColor::PaletteIndex(placement_id);
    buf.set_format(tag);
    for (row_in_image, row_mark) in MARKS.iter().enumerate().take(rows) {
        for (col_in_image, col_mark) in MARKS.iter().enumerate().take(cols) {
            buf.set_cursor_pos(Some(col + col_in_image), Some(row + row_in_image));
            let text = format!("\u{10EEEE}{row_mark}{col_mark}");
            let text = TChar::from_cluster(&text, buf.clusters_mut());
            buf.insert_clusters(&[Cluster {
                text,
                width: CellWidth::Single,
            }]);
        }
    }
    buf.set_format(FormatTag::default());
}

/// The parent key and size of the one-column, `rows`-row placements the
/// virtual-parent tests use.
fn virtual_parent(image_id: u64, placement_id: u32, rows: u32) -> (PlacementKey, PlacementSize) {
    (
        PlacementKey {
            image_id,
            placement_id,
        },
        PlacementSize {
            cols: 1,
            rows,
            mode: ImageSizeMode::ExplicitCells,
        },
    )
}

/// Store a 1x`rows` placement of image `child` `(h, v)` from the placeholder
/// cells of the virtual placement `parent` names, registering nothing.
fn store_child_of(
    buf: &mut Buffer,
    child: u64,
    (parent, size): (PlacementKey, PlacementSize),
    (h, v): (i32, i32),
) -> PlacementInstance {
    buf.place_relative_image(Placement {
        anchor: PlacementAnchor::RelativeToVirtual { parent, h, v },
        size,
        ..placement(child, RowNumber::ZERO, size.rows)
    })
    .expect("a relative-to-virtual anchor is always accepted")
}

/// Register the virtual placement `(image_id, placement_id)` and store a
/// 1x`rows` placement of image `child` `(h, v)` from its placeholder cells.
fn store_child_of_virtual(
    buf: &mut Buffer,
    child: u64,
    (image_id, placement_id): (u64, u32),
    (h, v): (i32, i32),
    rows: u32,
) -> PlacementInstance {
    let (parent, size) = virtual_parent(image_id, placement_id, rows);
    let _ = buf.register_virtual_placement(parent, size, 0);
    store_child_of(buf, child, (parent, size), (h, v))
}

#[test]
fn a_child_of_a_virtual_placement_is_listed_from_the_minimum_placeholder_cell() {
    let mut buf = screen(10, 8);
    write_placeholders(&mut buf, (50, 2), (2, 4), (2, 3));
    let child = store_child_of_virtual(&mut buf, 9, (50, 2), (1, 3), 1);

    let list = buf.placements_in_window(0, 0);

    let listed = list
        .iter()
        .find(|p| p.instance == child)
        .expect("the child is listed");
    assert_eq!(
        (listed.origin_row, listed.origin_col),
        (RowNumber::new(5), 5),
        "minimum row 2 + V=3, minimum column 4 + H=1"
    );
    assert_eq!(
        buf.resolved_placements()
            .iter()
            .find(|p| p.instance == child)
            .map(|p| (p.origin_row, p.origin_col)),
        Some((RowNumber::new(5), 5)),
        "the whole-buffer list agrees"
    );
}

#[test]
fn a_parent_with_placement_id_zero_follows_the_newest_virtual_placement_of_its_image() {
    let mut buf = screen(10, 8);
    // Only `(50, 5)` is registered. Placeholders naming placement 7 name a
    // virtual placement that does not exist, so they position nothing.
    write_placeholders(&mut buf, (50, 7), (1, 0), (1, 1));
    write_placeholders(&mut buf, (50, 5), (3, 1), (1, 1));
    let (registered, size) = virtual_parent(50, 5, 1);
    let _ = buf.register_virtual_placement(registered, size, 0);
    // The parent key `(50, 0)` names the image's newest virtual placement,
    // which is `(50, 5)`; nothing named `(50, 0)` is registered.
    let (unnamed, _) = virtual_parent(50, 0, 1);
    let child = store_child_of(&mut buf, 9, (unnamed, size), (0, 0));

    let listed = buf
        .placements_in_window(0, 0)
        .iter()
        .find(|p| p.instance == child)
        .map(|p| (p.origin_row, p.origin_col));

    assert_eq!(
        listed,
        Some((RowNumber::new(3), 1)),
        "positioned from the placement-5 placeholders only, not the unregistered 7"
    );
}

#[test]
fn a_child_of_a_virtual_placement_marks_its_rows_in_the_row_basis() {
    let mut buf = screen(10, 8);
    write_placeholders(&mut buf, (50, 2), (1, 0), (1, 1));
    // Registered up front, so that only the child's arrival moves an epoch.
    let (parent, size) = virtual_parent(50, 2, 2);
    let _ = buf.register_virtual_placement(parent, size, 0);
    let before = epochs(&mut buf, 0);

    // Origin row 1 + V=3 = row 4; a two-row placement covers rows 4 and 5.
    store_child_of_virtual(&mut buf, 9, (50, 2), (0, 3), 2);
    let after = epochs(&mut buf, 0);

    assert_eq!(
        bumped(&before, &after),
        vec![4, 5],
        "the row basis resolves the child from the same placeholder cells as the list"
    );
}

#[test]
fn a_child_of_a_virtual_placement_with_no_placeholder_in_the_window_is_not_listed() {
    // The placeholders sit in scrollback, above the 3-row window: written on
    // the screen, then scrolled up ten rows.
    let mut buf = screen(10, 3);
    write_placeholders(&mut buf, (50, 2), (1, 0), (1, 1));
    for _ in 0..10 {
        buf.set_cursor_pos(Some(0), Some(2));
        buf.handle_lf();
    }
    assert_eq!(buf.rows.len(), 13);
    let child = store_child_of_virtual(&mut buf, 9, (50, 2), (0, 0), 1);

    assert!(
        buf.placements_in_window(0, 0)
            .iter()
            .all(|p| p.instance != child),
        "window-only: the placeholders are not in the window"
    );
    assert!(
        buf.placements_in_window(0, 12)
            .iter()
            .any(|p| p.instance == child),
        "a window extended up to them positions it"
    );
}
