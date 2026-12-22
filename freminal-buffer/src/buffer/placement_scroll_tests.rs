// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: kitty placements follow reflow and the index commands.
//!
//! Reflow moves a placement's origin to the new position of its origin cell.
//! LF/IND at the bottom margin, RI at the top margin, SU and SD move the
//! placements with the text: with margins only placements entirely inside the
//! page area (the DECSTBM rows, and the DECLRMM columns when set) move, and
//! one leaving through a margin is clipped for good or removed; without
//! margins every placement touching the screen moves. IL and DL never move a
//! placement, though they move the cells.

use std::sync::Arc;

use freminal_common::buffer_states::{
    kitty_graphics::ImageUsageHint, modes::declrmm::Declrmm, row_number::RowNumber, tchar::TChar,
};

use crate::buffer::images::native_size;
use crate::{
    buffer::Buffer,
    image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage,
        next_image_id,
    },
    placement_store::{
        Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementSize,
        PlacementsGeneration, RowClip,
    },
};

fn image(id: u64, cols: usize, rows: usize) -> InlineImage {
    InlineImage {
        id,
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

/// A primary screen whose `height` rows all exist.
fn screen(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.set_cursor_pos(Some(0), Some(height - 1));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows.len(), height, "every screen row exists");
    buf
}

/// A fresh alternate screen whose `height` rows all exist.
fn alt_screen(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    buf.enter_fresh_alternate();
    buf.set_cursor_pos(Some(0), Some(height - 1));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows.len(), height, "every screen row exists");
    buf
}

/// Record a kitty placement of `cols` x `rows` cells with its top-left at row
/// index `row`, column `col`, under raw instance `instance`.
fn put(buf: &mut Buffer, instance: u64, (row, col): (usize, usize), cols: usize, rows: usize) {
    put_image(buf, next_image_id(), instance, (row, col), (cols, rows));
}

/// [`put`] of the image `id`, which is stored first if it is not already.
fn put_image(
    buf: &mut Buffer,
    id: u64,
    instance: u64,
    (row, col): (usize, usize),
    (cols, rows): (usize, usize),
) {
    buf.insert_image(image(id, cols, rows));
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

/// Where a placement now is: its origin's row index above the first retained
/// row (the row index even when the row is past the end), its origin column
/// and its clip. `None` when the placement is gone.
fn has(buf: &Buffer, instance: u64) -> bool {
    buf.placements()
        .get(PlacementInstance::from_raw(instance))
        .is_some()
}

fn rect(buf: &Buffer, instance: u64) -> Option<(usize, u32, RowClip)> {
    let placement = buf
        .placements()
        .get(PlacementInstance::from_raw(instance))?;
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
    Some((index, origin_col, placement.clip))
}

const NO_CLIP: RowClip = RowClip { top: 0, bottom: 0 };

/// Put the cursor on screen row `y` and give it a line feed (or an RI).
fn lf_at(buf: &mut Buffer, y: usize) {
    buf.set_cursor_pos(Some(0), Some(y));
    buf.handle_lf();
}

fn ri_at(buf: &mut Buffer, y: usize) {
    buf.set_cursor_pos(Some(0), Some(y));
    buf.handle_ri();
}

// ----- reflow --------------------------------------------------------------------

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(|c| TChar::Ascii(c as u8)).collect()
}

#[test]
fn reflow_moves_the_origin_to_where_its_origin_cell_went() {
    let mut buf = Buffer::new(20, 6);
    buf.insert_text(&text("AAAAAAAAAAAAAAAA"));
    buf.handle_lf();
    buf.handle_cr();
    put(&mut buf, 1, (1, 3), 2, 1);
    let (old_row, old_col, _) = rect(&buf, 1).unwrap();
    let old_number = buf.rows.number_of(old_row);

    // Narrowing: the text row wraps into four rows and the image line, which is
    // carried over whole, moves below them.
    let _ = buf.set_size(5, 6, 0);
    let remap = buf.take_reflow_remap().expect("the width changed");
    let (new_row, new_col, _) = rect(&buf, 1).unwrap();
    let expected = remap
        .map_cell(old_number, usize::try_from(old_col).unwrap())
        .unwrap();
    assert_eq!(
        (
            buf.rows.number_of(new_row),
            usize::try_from(new_col).unwrap()
        ),
        expected
    );
    assert_eq!(new_row, 4, "after the wrapped text");

    // Widening: the text joins up again and the image line rises with it.
    let narrow_number = buf.rows.number_of(new_row);
    let _ = buf.set_size(20, 6, 0);
    let remap = buf.take_reflow_remap().expect("the width changed");
    let (wide_row, wide_col, _) = rect(&buf, 1).unwrap();
    let expected = remap
        .map_cell(narrow_number, usize::try_from(new_col).unwrap())
        .unwrap();
    assert_eq!(
        (
            buf.rows.number_of(wide_row),
            usize::try_from(wide_col).unwrap()
        ),
        expected
    );
    assert_eq!((wide_row, wide_col), (1, 3));
}

#[test]
fn reflow_moves_the_origin_column_when_its_row_rewraps() {
    let mut buf = screen(20, 6);
    put(&mut buf, 1, (1, 10), 2, 1);
    // Text overwrites the image's cells; the placement stays, anchored on the
    // text cell 'K' at column 10.
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_text(&text("ABCDEFGHIJKLMNOPQRST"));
    let (old_row, old_col, _) = rect(&buf, 1).unwrap();
    assert_eq!((old_row, old_col), (1, 10));

    // Narrowing to 5 columns: 'K' is the first cell of the line's third piece.
    let _ = buf.set_size(5, 6, 0);
    let remap = buf.take_reflow_remap().expect("the width changed");
    let (row, col, clip) = rect(&buf, 1).unwrap();
    assert_eq!(
        remap.map_cell(RowNumber::new(1), 10),
        Some((buf.rows.number_of(row), usize::try_from(col).unwrap()))
    );
    assert_eq!((row, col), (3, 0), "row 1 plus two wrapped pieces");
    assert_eq!(clip, NO_CLIP);
    assert_eq!(
        buf.rows[row].cells()[usize::try_from(col).unwrap()].tchar(),
        &TChar::Ascii(b'K'),
        "the origin names the same text cell"
    );

    // Widening restores both coordinates.
    let _ = buf.set_size(20, 6, 0);
    let _ = buf.take_reflow_remap();
    let (row, col, _) = rect(&buf, 1).unwrap();
    assert_eq!((row, col), (1, 10));
    assert_eq!(
        buf.rows[row].cells()[usize::try_from(col).unwrap()].tchar(),
        &TChar::Ascii(b'K')
    );
}

// ----- eviction ---------------------------------------------------------------------

#[test]
fn eviction_drops_a_placement_only_when_its_unclipped_rows_are_gone() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(2);
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(0));
    // Instance 2 is the control: rows 3..=5, never clipped.
    put(&mut buf, 1, (1, 0), 2, 3);
    put(&mut buf, 2, (3, 4), 2, 3);

    // SD 2 inside rows 0..=3 pushes instance 1 (rows 1..=3) to rows 3..=5 and
    // clips its two lowest rows: only row 3 is still covered.
    buf.set_scroll_region(1, 4);
    buf.scroll_region_down_n(2);
    assert_eq!(rect(&buf, 1), Some((3, 0, RowClip { top: 0, bottom: 2 })));
    assert_eq!(
        rect(&buf, 2),
        Some((3, 4, NO_CLIP)),
        "outside the page area"
    );

    // Line feeds at the bottom of the full screen push rows until the first
    // ones are evicted (two scrollback rows are kept).
    buf.reset_scroll_region_to_full();
    for _ in 0..5 {
        lf_at(&mut buf, 5);
    }
    assert_eq!(buf.row_base(), RowNumber::new(3));
    assert!(has(&buf, 1), "row 3 is still retained");
    assert!(has(&buf, 2));

    lf_at(&mut buf, 5);
    assert_eq!(buf.row_base(), RowNumber::new(4));
    assert!(
        !has(&buf, 1),
        "its one covered row is gone though rows 4 and 5 remain"
    );
    assert!(has(&buf, 2), "the unclipped control keeps rows 4 and 5");
}

// ----- margins: up -------------------------------------------------------------------

/// A 10x8 primary screen with the region on rows 2..=5 (0-based).
fn region_screen() -> Buffer {
    let mut buf = screen(10, 8);
    buf.set_scroll_region(3, 6);
    buf
}

#[test]
fn su_moves_a_placement_inside_the_region_and_leaves_the_others() {
    let mut buf = region_screen();
    put(&mut buf, 1, (3, 0), 2, 2); // rows 3..=4, inside
    put(&mut buf, 2, (1, 4), 2, 2); // rows 1..=2, straddles the top margin
    put(&mut buf, 3, (6, 4), 2, 1); // row 6, below the region

    buf.scroll_region_up_n(1);

    assert_eq!(rect(&buf, 1), Some((2, 0, NO_CLIP)));
    assert_eq!(rect(&buf, 2), Some((1, 4, NO_CLIP)));
    assert_eq!(rect(&buf, 3), Some((6, 4, NO_CLIP)));
}

#[test]
fn lf_at_the_bottom_margin_moves_an_inside_placement_up() {
    let mut buf = region_screen();
    put(&mut buf, 1, (3, 0), 2, 2);
    put(&mut buf, 2, (1, 4), 2, 2);

    lf_at(&mut buf, 5);

    assert_eq!(rect(&buf, 1), Some((2, 0, NO_CLIP)));
    assert_eq!(
        rect(&buf, 2),
        Some((1, 4, NO_CLIP)),
        "straddling: untouched"
    );
}

#[test]
fn ind_at_the_bottom_margin_moves_an_inside_placement_up() {
    let mut buf = region_screen();
    put(&mut buf, 1, (4, 0), 2, 1);

    buf.set_cursor_pos(Some(0), Some(5));
    buf.handle_ind();

    assert_eq!(rect(&buf, 1), Some((3, 0, NO_CLIP)));
}

#[test]
fn a_line_feed_above_the_bottom_margin_moves_no_placement() {
    let mut buf = region_screen();
    put(&mut buf, 1, (3, 0), 2, 2);

    lf_at(&mut buf, 3);

    assert_eq!(rect(&buf, 1), Some((3, 0, NO_CLIP)));
}

#[test]
fn a_wrap_at_the_bottom_margin_moves_an_inside_placement_up() {
    let mut buf = region_screen();
    put(&mut buf, 1, (3, 0), 2, 2);

    // Filling the last column of the bottom margin row and writing one more
    // character wraps, which scrolls the region.
    buf.set_cursor_pos(Some(0), Some(5));
    buf.insert_text(&text("0123456789X"));

    assert_eq!(rect(&buf, 1), Some((2, 0, NO_CLIP)));
}

#[test]
fn su_past_the_top_margin_clips_the_placement_for_good() {
    let mut buf = region_screen();
    put(&mut buf, 1, (2, 0), 2, 3); // rows 2..=4

    buf.scroll_region_up_n(1);
    // Origin 1, row 1 is above the margin: one row cut from the top.
    assert_eq!(rect(&buf, 1), Some((1, 0, RowClip { top: 1, bottom: 0 })));

    buf.scroll_region_up_n(1);
    // Still inside (its covered rows are 2..=3 of the page), it clips further.
    assert_eq!(rect(&buf, 1), Some((0, 0, RowClip { top: 2, bottom: 0 })));

    buf.scroll_region_up_n(1);
    assert!(rect(&buf, 1).is_none(), "nothing left inside the region");
}

#[test]
fn a_move_wholly_out_of_the_region_removes_the_placement() {
    let mut buf = region_screen();
    put(&mut buf, 1, (2, 0), 2, 1);
    put(&mut buf, 2, (3, 4), 2, 2);

    buf.scroll_region_up_n(1);

    assert!(rect(&buf, 1).is_none());
    assert_eq!(rect(&buf, 2), Some((2, 4, NO_CLIP)), "the other one stays");
}

#[test]
fn a_clip_that_reaches_the_height_removes_the_placement() {
    let mut buf = region_screen();
    put(&mut buf, 1, (2, 0), 2, 2);

    // Two rows leave through the top at once: top clip 2 of 2 rows.
    buf.scroll_region_up_n(2);

    assert!(rect(&buf, 1).is_none());
}

#[test]
fn a_fully_clipped_placement_is_never_stored() {
    let mut buf = screen(10, 4);
    let id = next_image_id();
    buf.insert_image(image(id, 2, 2));

    buf.record_placement(Placement {
        key: PlacementKey {
            image_id: id,
            placement_id: 0,
        },
        instance: PlacementInstance::from_raw(9),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor: PlacementAnchor::Absolute {
            origin_row: RowNumber::new(0),
            origin_col: 0,
        },
        size: PlacementSize {
            cols: 2,
            rows: 2,
            mode: ImageSizeMode::ExplicitCells,
        },
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip { top: 1, bottom: 1 },
        revision: PlacementsGeneration::default(),
    });

    assert!(buf.placements().is_empty());
}

// ----- margins: down -----------------------------------------------------------------

#[test]
fn sd_and_ri_at_the_top_margin_move_an_inside_placement_down() {
    let mut buf = region_screen();
    put(&mut buf, 1, (3, 0), 2, 1);
    put(&mut buf, 2, (5, 4), 2, 2); // rows 5..=6 straddles the bottom margin
    put(&mut buf, 3, (0, 4), 2, 1); // above the region

    buf.scroll_region_down_n(1);
    assert_eq!(rect(&buf, 1), Some((4, 0, NO_CLIP)));
    assert_eq!(rect(&buf, 2), Some((5, 4, NO_CLIP)));
    assert_eq!(rect(&buf, 3), Some((0, 4, NO_CLIP)));

    ri_at(&mut buf, 2);
    assert_eq!(rect(&buf, 1), Some((5, 0, NO_CLIP)));
}

#[test]
fn ri_not_at_the_top_margin_moves_no_placement() {
    let mut buf = region_screen();
    put(&mut buf, 1, (3, 0), 2, 1);

    ri_at(&mut buf, 4);

    assert_eq!(rect(&buf, 1), Some((3, 0, NO_CLIP)));
}

#[test]
fn sd_past_the_bottom_margin_clips_then_removes() {
    let mut buf = region_screen();
    put(&mut buf, 1, (3, 0), 2, 3); // rows 3..=5

    buf.scroll_region_down_n(1);
    // Origin 4, row 6 is below the margin: one row cut from the bottom.
    assert_eq!(rect(&buf, 1), Some((4, 0, RowClip { top: 0, bottom: 1 })));

    buf.scroll_region_down_n(1);
    assert_eq!(rect(&buf, 1), Some((5, 0, RowClip { top: 0, bottom: 2 })));

    ri_at(&mut buf, 2);
    assert!(rect(&buf, 1).is_none(), "nothing left inside the region");
}

// ----- margins: DECLRMM ----------------------------------------------------------------

#[test]
fn declrmm_columns_are_part_of_the_page_area() {
    let mut buf = region_screen();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8); // columns 2..=7
    put(&mut buf, 1, (3, 2), 2, 1); // columns 2..=3, inside both
    put(&mut buf, 2, (3, 1), 2, 1); // columns 1..=2, crosses the left margin
    put(&mut buf, 3, (3, 6), 3, 1); // columns 6..=8, crosses the right margin

    buf.scroll_region_up_n(1);

    assert_eq!(rect(&buf, 1), Some((2, 2, NO_CLIP)));
    assert_eq!(rect(&buf, 2), Some((3, 1, NO_CLIP)));
    assert_eq!(rect(&buf, 3), Some((3, 6, NO_CLIP)));
}

#[test]
fn declrmm_confines_a_full_height_region_to_the_margin_columns() {
    let mut buf = screen(10, 8);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8);
    put(&mut buf, 1, (3, 2), 2, 1);
    put(&mut buf, 2, (3, 0), 2, 1);

    buf.scroll_region_down_n(1);

    assert_eq!(rect(&buf, 1), Some((4, 2, NO_CLIP)));
    assert_eq!(rect(&buf, 2), Some((3, 0, NO_CLIP)));
}

// ----- image data freed by a margin scroll -------------------------------------------

/// The image the placement `instance` shows.
fn image_of(buf: &Buffer, instance: u64) -> u64 {
    buf.placements()
        .get(PlacementInstance::from_raw(instance))
        .expect("the placement is stored")
        .key
        .image_id
}

#[test]
fn a_margin_scroll_removing_the_only_placement_of_an_unnameable_image_frees_it() {
    let mut buf = region_screen();
    put(&mut buf, 1, (2, 0), 2, 1);
    let id = image_of(&buf, 1);

    buf.scroll_region_up_n(1);

    assert!(!has(&buf, 1));
    assert!(
        !buf.image_store().contains(id),
        "no client name and no placement: nothing could show it again"
    );
}

#[test]
fn a_margin_scroll_removing_a_placement_keeps_an_image_with_a_client_id() {
    let mut buf = region_screen();
    put_image(&mut buf, 12, 1, (2, 0), (2, 1));

    buf.scroll_region_up_n(1);

    assert!(!has(&buf, 1));
    assert!(
        buf.image_store().contains(12),
        "the client can still place it by id"
    );
}

#[test]
fn a_margin_scroll_removing_one_placement_keeps_an_image_another_placement_shows() {
    let mut buf = region_screen();
    put(&mut buf, 1, (2, 0), 2, 1);
    let id = image_of(&buf, 1);
    // A second placement of the same image, outside the region.
    buf.place_image_at(
        id,
        6,
        4,
        native_size(2, 1),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        2,
        None,
    );

    buf.scroll_region_up_n(1);

    assert!(!has(&buf, 1));
    assert!(has(&buf, 2));
    assert!(buf.image_store().contains(id));
}

// ----- IL and DL -----------------------------------------------------------------------

#[test]
fn il_and_dl_move_the_cells_but_not_the_placements() {
    let mut buf = region_screen();
    put(&mut buf, 1, (3, 0), 2, 2);
    buf.set_cursor_pos(Some(9), Some(3));
    buf.insert_text(&text("X"));

    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_lines(1);
    assert_eq!(
        buf.rows[4].cells()[9].tchar(),
        &TChar::Ascii(b'X'),
        "cells moved"
    );
    assert_eq!(rect(&buf, 1), Some((3, 0, NO_CLIP)));

    buf.set_cursor_pos(Some(0), Some(2));
    buf.delete_lines(2);
    assert_eq!(rect(&buf, 1), Some((3, 0, NO_CLIP)));
}

// ----- no margins ------------------------------------------------------------------------

#[test]
fn su_on_a_full_screen_keeps_a_touching_placement_on_its_text() {
    let mut buf = screen(10, 8);
    put(&mut buf, 1, (3, 0), 2, 2);

    buf.scroll_region_up_n(2);

    // The row numbers did not move; the window did.
    assert_eq!(rect(&buf, 1), Some((3, 0, NO_CLIP)));
    assert_eq!(buf.visible_window_start(0), 2);
}

#[test]
fn a_primary_line_feed_at_the_bottom_leaves_the_store_alone() {
    let mut buf = screen(10, 4);
    put(&mut buf, 1, (2, 0), 2, 2);
    let generation = buf.placements().generation();

    lf_at(&mut buf, 3);

    assert_eq!(
        buf.placements().generation(),
        generation,
        "no store mutation"
    );
    // The row numbers did not move; the window did.
    assert_eq!(rect(&buf, 1), Some((2, 0, NO_CLIP)));
    assert_eq!(buf.visible_window_start(0), 1);
}

#[test]
fn an_alternate_line_feed_at_the_bottom_moves_placements_up() {
    let mut buf = alt_screen(10, 4);
    put(&mut buf, 1, (2, 0), 2, 2);
    put(&mut buf, 2, (0, 4), 2, 1); // the row the scroll discards

    lf_at(&mut buf, 3);

    assert_eq!(rect(&buf, 1), Some((1, 0, NO_CLIP)));
    assert!(
        rect(&buf, 2).is_none(),
        "scrolled off the top of the alternate"
    );
}

#[test]
fn sd_on_a_full_screen_moves_a_touching_placement_down() {
    let mut buf = screen(10, 8);
    put(&mut buf, 1, (3, 0), 2, 2);

    buf.scroll_region_down_n(2);

    assert_eq!(rect(&buf, 1), Some((5, 0, NO_CLIP)));
}

#[test]
fn ri_on_a_full_screen_moves_a_touching_placement_down() {
    let mut buf = screen(10, 8);
    put(&mut buf, 1, (3, 0), 2, 2);

    ri_at(&mut buf, 0);

    assert_eq!(rect(&buf, 1), Some((4, 0, NO_CLIP)));
}

#[test]
fn a_placement_pushed_below_the_screen_is_kept_and_comes_back() {
    let mut buf = screen(10, 8);
    put(&mut buf, 1, (6, 0), 2, 2); // rows 6..=7

    buf.scroll_region_down_n(3);
    // Rows 9..=10, wholly below the screen's rows: kept.
    assert_eq!(rect(&buf, 1), Some((9, 0, NO_CLIP)));
    assert_eq!(buf.placements().len(), 1);

    // Three line feeds at the bottom push three rows; the window now starts at
    // row 3 and shows rows 3..=10, so row 9 is on screen row 6.
    for _ in 0..3 {
        lf_at(&mut buf, 7);
    }
    let (row, col, clip) = rect(&buf, 1).unwrap();
    let start = buf.visible_window_start(0);
    assert_eq!((row, col, clip), (9, 0, NO_CLIP));
    assert_eq!(start, 3);
    assert_eq!(row - start, 6, "back in the visible window");
}

// ----- scrollback ----------------------------------------------------------------------------

/// A 10x4 primary screen with 8 rows of scrollback above it.
fn scrolled_screen() -> Buffer {
    let mut buf = screen(10, 4);
    for _ in 0..8 {
        lf_at(&mut buf, 3);
    }
    assert_eq!(buf.visible_window_start(0), 8);
    buf
}

#[test]
fn a_placement_in_the_scrollback_is_untouched_by_sd() {
    let mut buf = scrolled_screen();
    put(&mut buf, 1, (2, 0), 2, 2); // rows 2..=3, far above the window

    buf.scroll_region_down_n(2);

    assert_eq!(rect(&buf, 1), Some((2, 0, NO_CLIP)));
}

#[test]
fn a_placement_in_the_scrollback_is_untouched_by_a_margin_scroll() {
    let mut buf = scrolled_screen();
    put(&mut buf, 1, (2, 0), 2, 2);
    put(&mut buf, 2, (9, 0), 2, 2); // screen rows 1..=2, inside the region
    buf.set_scroll_region(2, 3); // screen rows 1..=2

    buf.scroll_region_up_n(1);

    assert_eq!(rect(&buf, 1), Some((2, 0, NO_CLIP)));
    assert_eq!(
        rect(&buf, 2),
        Some((8, 0, RowClip { top: 1, bottom: 0 })),
        "the placement in the window clips at the top margin"
    );
}

/// Whether every placement's covered rows (after its clip) lie in the visible
/// window or below it, none in the scrollback.
fn none_covers_scrollback(buf: &Buffer) -> bool {
    let start = buf.visible_window_start(0);
    buf.placements().iter().all(|p| {
        let PlacementAnchor::Absolute { origin_row, .. } = p.anchor else {
            return true;
        };
        let origin = origin_row.rows_after(buf.row_base()).unwrap();
        origin + usize::try_from(p.clip.top).unwrap() >= start
    })
}

#[test]
fn full_screen_su_with_scrollback_keeps_a_one_row_placement_on_the_top_line() {
    let mut buf = scrolled_screen();
    put(&mut buf, 1, (8, 0), 2, 1); // the top visible row
    put(&mut buf, 2, (10, 4), 2, 1); // a lower row

    buf.scroll_region_up_n(1);

    assert_eq!(
        rect(&buf, 1),
        Some((8, 0, NO_CLIP)),
        "the line it was on is scrollback now and the placement stays on it"
    );
    assert_eq!(rect(&buf, 2), Some((10, 4, NO_CLIP)));
    assert_eq!(buf.visible_window_start(0), 9);
}

#[test]
fn full_screen_su_with_scrollback_keeps_a_two_row_placement_on_the_top_line() {
    let mut buf = scrolled_screen();
    put(&mut buf, 1, (8, 0), 2, 2); // rows 8..=9

    buf.scroll_region_up_n(1);

    assert_eq!(
        rect(&buf, 1),
        Some((8, 0, NO_CLIP)),
        "the first row is scrollback, the other is still on screen, neither is cut"
    );

    // A further scroll takes the rest into the scrollback.
    buf.scroll_region_up_n(1);
    assert_eq!(rect(&buf, 1), Some((8, 0, NO_CLIP)));
    assert!(!none_covers_scrollback(&buf));
}

#[test]
fn full_screen_su_leaves_a_placement_wholly_in_the_scrollback_alone() {
    let mut buf = scrolled_screen();
    put(&mut buf, 1, (2, 0), 2, 2);

    buf.scroll_region_up_n(1);

    assert_eq!(rect(&buf, 1), Some((2, 0, NO_CLIP)));
}

#[test]
fn a_primary_push_line_feed_with_scrollback_leaves_the_store_alone() {
    let mut buf = scrolled_screen();
    put(&mut buf, 1, (8, 0), 2, 2);
    let generation = buf.placements().generation();

    lf_at(&mut buf, 3);

    assert_eq!(buf.placements().generation(), generation);
    assert_eq!(rect(&buf, 1), Some((8, 0, NO_CLIP)));
}
