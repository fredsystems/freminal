// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: an image taller than the screen, or than the scroll region it is
//! placed in.
//!
//! The placement keeps its whole height, bounded only by
//! [`MAX_PLACEMENT_EXTENT`]. Without margins the screen scrolls by the full
//! height and the cursor ends on the row below the image (the kitty rule,
//! with the spec's row below the image rather than its last row); the text
//! above goes to the scrollback in order. In a narrowed scroll region the image
//! is aligned to the bottom margin and the rows above the region are cut, or,
//! when the rectangle's top row cannot be numbered, placed at the region's top
//! with its lower rows cut.

use std::sync::Arc;

use freminal_common::buffer_states::{
    cursor::CursorPos, kitty_graphics::ImageUsageHint, row_number::RowNumber, tchar::TChar,
};

use crate::{
    buffer::{
        Buffer, ImagePlacementMode, PlaceImageRequest, PlacementCursor, ReflowRemap,
        reflow_remap::OldRowMeta,
    },
    image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage,
        next_image_id,
    },
    placement_store::{
        MAX_PLACEMENT_EXTENT, PlacementAnchor, PlacementInstance, PlacementSize, RowClip,
    },
};

fn image(cols: u32, rows: u32) -> InlineImage {
    InlineImage {
        id: next_image_id(),
        pixels: Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: cols * 8,
        height_px: rows.saturating_mul(16),
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

/// A primary screen whose `height` rows all exist, one letter (`A`...) at the
/// start of each, cursor at the top left.
fn screen(width: usize, height: usize) -> Buffer {
    let mut buf = Buffer::new(width, height);
    for row in (0..height).rev() {
        buf.set_cursor_pos(Some(0), Some(row));
        buf.insert_text(&[TChar::Ascii(b'A' + u8::try_from(row).unwrap())]);
    }
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows.len(), height, "every screen row exists");
    buf
}

/// Put `history` rows into the scrollback of `buf` by line feeds at its bottom.
fn with_history(buf: &mut Buffer, history: usize) {
    let height = buf.height;
    for _ in 0..history {
        buf.set_cursor_pos(Some(0), Some(height - 1));
        buf.handle_lf();
    }
}

/// Place a one-column image `rows` rows tall of the native kind at the cursor
/// with the kitty cursor rule, under raw instance `instance`.
fn place_tall(buf: &mut Buffer, instance: u64, rows: u32) {
    let _ = buf.place_image_with_cursor(
        image(1, rows),
        0,
        PlaceImageRequest {
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: instance,
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: PlacementSize {
                cols: 1,
                rows,
                mode: ImageSizeMode::NativePixels,
            },
        },
        PlacementCursor::AfterRectangle,
    );
}

fn cursor(buf: &Buffer) -> (usize, usize) {
    let pos = buf.cursor().pos;
    (pos.x, pos.y)
}

fn stored(buf: &Buffer, instance: u64) -> crate::placement_store::Placement {
    *buf.placements()
        .get(PlacementInstance::from_raw(instance))
        .expect("the placement is stored")
}

fn origin_number(buf: &Buffer, instance: u64) -> RowNumber {
    match stored(buf, instance).anchor {
        PlacementAnchor::Absolute { origin_row, .. } => origin_row,
        other => panic!("expected an absolute anchor, got {other:?}"),
    }
}

/// The retained row indices some placement still shows.
fn shown_rows(buf: &Buffer) -> Vec<usize> {
    let mut rows = Vec::new();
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

fn letter(buf: &Buffer, row: usize) -> Option<TChar> {
    buf.rows[row].cells().first().map(|cell| *cell.tchar())
}

// ── no margins ──────────────────────────────────────────────────────────────

/// kitty's case: an image four screens tall. The screen scrolls by the whole
/// excess, the text above is in the scrollback in order, and the cursor ends
/// on the last row. kitty ends the image on the cursor's row (it scrolls one
/// row less); the spec, and freminal, put the cursor on the row below the
/// image.
#[test]
fn an_image_four_screens_tall_scrolls_by_its_full_height() {
    let mut buf = screen(10, 5);
    buf.set_cursor_pos(Some(0), Some(1));

    place_tall(&mut buf, 1, 20);

    // Rows 1..=20 are the image and row 21 is the cursor's: 17 rows appended.
    assert_eq!(buf.rows.len(), 22);
    assert_eq!(cursor(&buf), (1, 21), "on the last row");
    assert_eq!(buf.cursor_screen_y(), 4);
    assert_eq!(stored(&buf, 1).size.rows, 20, "the whole height is stored");
    assert_eq!(origin_number(&buf, 1), RowNumber::new(1));
    assert_eq!(
        shown_rows(&buf),
        (1..=20).collect::<Vec<_>>(),
        "the image ends on the row above the cursor"
    );
    // The text above is in the scrollback, in order, with the image's blank
    // rows between it and the screen.
    assert_eq!(letter(&buf, 0), Some(TChar::Ascii(b'A')));
    assert_eq!(letter(&buf, 1), Some(TChar::Ascii(b'B')));
    buf.debug_assert_invariants();
}

#[test]
fn an_image_taller_than_the_alternate_screen_keeps_its_height_and_the_screen_its_rows() {
    let mut buf = Buffer::new(10, 5);
    buf.enter_fresh_alternate();
    buf.set_cursor_pos(Some(0), Some(1));
    let base_before = buf.rows.base();

    place_tall(&mut buf, 1, 20);

    assert_eq!(buf.rows.len(), 5, "the alternate screen is exactly tall");
    assert_eq!(cursor(&buf), (1, 4));
    assert_eq!(stored(&buf, 1).size.rows, 20);
    assert!(
        origin_number(&buf, 1) < buf.rows.base(),
        "the top of the image scrolled off"
    );
    assert!(buf.rows.base() > base_before);
    assert_eq!(shown_rows(&buf), vec![0, 1, 2, 3], "its last four rows");
    buf.debug_assert_invariants();
}

/// The boundary of the cap, one past it and values far past it: the stored
/// height is cut to the cap, the put completes, and the buffer never holds more
/// rows than the scrollback allows.
#[test]
fn a_height_is_cut_to_the_cap_and_the_put_stays_bounded() {
    for asked in [
        MAX_PLACEMENT_EXTENT - 1,
        MAX_PLACEMENT_EXTENT,
        MAX_PLACEMENT_EXTENT + 1,
        1 << 31,
        u32::MAX,
    ] {
        let mut buf = screen(10, 5);

        place_tall(&mut buf, 1, asked);

        assert_eq!(
            stored(&buf, 1).size.rows,
            asked.min(MAX_PLACEMENT_EXTENT),
            "asked for {asked} rows"
        );
        assert!(
            buf.rows.len() <= buf.height + buf.scrollback_limit + 1,
            "asked for {asked} rows: {} rows held",
            buf.rows.len()
        );
        assert_eq!(cursor(&buf).1, buf.rows.len() - 1, "{asked} rows");
        buf.debug_assert_invariants();
    }
}

/// With a scrollback smaller than the image the top of the image is evicted;
/// the placement stays for the rows that remain.
#[test]
fn a_tall_images_evicted_origin_leaves_the_placement_for_its_remaining_rows() {
    let mut buf = screen(10, 5);
    buf.scrollback_limit = 10;

    place_tall(&mut buf, 1, 40);

    assert_eq!(buf.rows.len(), 5 + 10, "held to the scrollback limit");
    assert!(
        origin_number(&buf, 1) < buf.rows.base(),
        "the origin row was evicted"
    );
    assert_eq!(buf.placements().len(), 1, "the placement survives");
    // The image's last row is the row above the cursor's.
    assert_eq!(cursor(&buf), (1, buf.rows.len() - 1));
    assert_eq!(
        shown_rows(&buf),
        (0..buf.rows.len() - 1).collect::<Vec<_>>()
    );
    buf.debug_assert_invariants();
}

// ── margins ─────────────────────────────────────────────────────────────────

/// A 10 x 8 screen with 10 rows of scrollback above it and the region on rows
/// 3 to 6 (1-based): screen rows 2 to 5, so three rows are between the margins
/// above the bottom margin row.
fn region_with_history() -> Buffer {
    let mut buf = screen(10, 8);
    with_history(&mut buf, 10);
    buf.set_scroll_region(3, 6);
    buf.set_cursor_pos(Some(0), Some(3));
    buf
}

#[test]
fn a_tall_image_in_a_region_is_aligned_to_the_bottom_and_cut_above_the_region() {
    let mut buf = region_with_history();
    let window_start = buf.visible_window_start(0);
    assert_eq!(window_start, 10, "setup: ten rows of scrollback");

    place_tall(&mut buf, 1, 7);

    // The rectangle ends on the row above the bottom margin (screen row 4);
    // its top row would be four rows above the region's top row (index 12).
    let placed = stored(&buf, 1);
    assert_eq!(placed.size.rows, 7, "the whole height is stored");
    assert_eq!(placed.clip, RowClip { top: 4, bottom: 0 });
    assert_eq!(origin_number(&buf, 1), RowNumber::new(8));
    assert_eq!(
        shown_rows(&buf),
        vec![12, 13, 14],
        "the bottom part of the image shows, between the margins"
    );
    assert_eq!(
        cursor(&buf),
        (1, window_start + 5),
        "the cursor is on the bottom margin"
    );
    assert_eq!(buf.rows.len(), 18, "no row was appended");
    buf.debug_assert_invariants();
}

#[test]
fn a_later_margin_scroll_moves_and_clips_the_aligned_image() {
    let mut buf = region_with_history();
    place_tall(&mut buf, 1, 7);
    assert_eq!(shown_rows(&buf), vec![12, 13, 14]);

    buf.scroll_region_up_n(1);

    let placed = stored(&buf, 1);
    assert_eq!(
        placed.clip,
        RowClip { top: 5, bottom: 0 },
        "the row that left through the top margin is cut for good"
    );
    assert_eq!(origin_number(&buf, 1), RowNumber::new(7));
    assert_eq!(shown_rows(&buf), vec![12, 13]);

    // Scrolling the region down brings no cut row back: the cut is permanent.
    buf.scroll_region_down_n(1);
    assert_eq!(stored(&buf, 1).clip.top, 5);
}

#[test]
fn an_aligned_image_stays_inside_the_page_area_until_it_scrolls_away() {
    let mut buf = region_with_history();
    place_tall(&mut buf, 1, 7);

    // Three more scrolls take the three shown rows out through the top margin.
    for scrolled in 1..=3 {
        buf.scroll_region_up_n(1);
        assert_eq!(
            shown_rows(&buf).len(),
            3 - scrolled,
            "after {scrolled} scrolls"
        );
    }
    assert_eq!(buf.placements().len(), 0, "nothing of it is left");
}

/// With no row above the region to number the image's top by, the image is
/// placed at the region's top and the rows below the bottom margin are cut: the
/// top part of the image shows.
#[test]
fn an_image_whose_top_row_cannot_be_numbered_is_cut_at_the_bottom_instead() {
    let mut buf = screen(10, 8);
    buf.set_scroll_region(3, 6);
    buf.set_cursor_pos(Some(0), Some(3));

    place_tall(&mut buf, 1, 7);

    let placed = stored(&buf, 1);
    assert_eq!(placed.size.rows, 7);
    assert_eq!(placed.clip, RowClip { top: 0, bottom: 4 });
    assert_eq!(origin_number(&buf, 1), RowNumber::new(2));
    assert_eq!(shown_rows(&buf), vec![2, 3, 4]);
    assert_eq!(cursor(&buf), (1, 5));

    // Still contained in the page area, so a margin scroll moves and clips it.
    buf.scroll_region_up_n(1);
    assert_eq!(shown_rows(&buf), vec![2, 3]);
}

/// The alternate screen numbers its rows from its own base, which a fresh
/// screen sits eight rows above: an image whose top row would be further above
/// the region than that falls back; one within it is aligned to the bottom.
#[test]
fn on_the_alternate_screen_the_top_row_is_numbered_from_the_alternate_base() {
    let alt = |rows: u32| {
        let mut buf = Buffer::new(10, 8);
        buf.enter_fresh_alternate();
        buf.set_scroll_region(3, 6);
        buf.set_cursor_pos(Some(0), Some(3));
        place_tall(&mut buf, 1, rows);
        assert_eq!(buf.rows.len(), 8, "no row was appended");
        stored(&buf, 1).clip
    };
    // The region's top row is 10 rows past the base of the alternate numbers
    // (a fresh screen's rows are numbered from 8, and the region starts two rows
    // down); 3 rows fit between the margins.
    assert_eq!(
        alt(13),
        RowClip { top: 10, bottom: 0 },
        "the last that fits"
    );
    assert_eq!(alt(14), RowClip { top: 0, bottom: 11 }, "one past it: M2");
}

// ── reflow ──────────────────────────────────────────────────────────────────

/// Write `text` at the start of the retained row `index`.
fn write_at(buf: &mut Buffer, index: usize, text: &[u8]) {
    buf.set_cursor_pos_raw(CursorPos { x: 0, y: index });
    let chars: Vec<TChar> = text.iter().map(|&b| TChar::Ascii(b)).collect();
    buf.insert_text(&chars);
}

/// The number of the first row `instance` still shows that is retained.
fn first_retained_shown_row(buf: &Buffer, instance: u64) -> RowNumber {
    let placed = stored(buf, instance);
    let first =
        origin_number(buf, instance).saturating_add(usize::try_from(placed.clip.top).unwrap());
    first.max(buf.rows.base())
}

/// An image taller than the screen and its scrollback outlives its evicted
/// origin, and a width change follows it through the first row it still shows.
#[test]
fn a_tall_image_with_an_evicted_origin_survives_a_reflow_on_its_first_shown_row() {
    let mut buf = screen(10, 5);
    buf.scrollback_limit = 10;
    place_tall(&mut buf, 1, 40);
    assert!(
        origin_number(&buf, 1) < buf.rows.base(),
        "setup: origin evicted"
    );
    buf.scrollback_limit = 100;
    // A marker on the first retained row, and a ten-character line below it
    // that wraps in five columns.
    write_at(&mut buf, 0, b"Z");
    write_at(&mut buf, 5, b"AAAAAAAAAA");

    let _ = buf.set_size(5, 5, 0);

    assert_eq!(
        buf.placements().len(),
        1,
        "the placement survives the reflow"
    );
    let first = first_retained_shown_row(&buf, 1);
    let index = buf
        .row_index_of(first)
        .expect("the first shown row is retained");
    assert_eq!(
        letter(&buf, index),
        Some(TChar::Ascii(b'Z')),
        "it still starts on its first shown row's text"
    );
    assert_eq!(stored(&buf, 1).size.rows, 40, "the size is unchanged");
    buf.debug_assert_invariants();
}

/// A margin-aligned image's origin names a row above the region that the image
/// does not occupy: a reflow follows the first row it shows, the region's top
/// row, and keeps the cut.
#[test]
fn a_margin_aligned_image_follows_the_text_of_its_first_shown_row_through_a_reflow() {
    let mut buf = region_with_history();
    place_tall(&mut buf, 1, 7);
    assert_eq!(stored(&buf, 1).clip, RowClip { top: 4, bottom: 0 });
    assert_eq!(shown_rows(&buf), vec![12, 13, 14]);
    // A marker on the region's top row, and a ten-character line between the
    // origin (row 8) and that row, which wraps in five columns.
    write_at(&mut buf, 12, b"M");
    write_at(&mut buf, 11, b"xxxxxxxxxx");

    let _ = buf.set_size(5, 8, 0);

    let placed = stored(&buf, 1);
    assert_eq!(
        placed.clip,
        RowClip { top: 4, bottom: 0 },
        "the cut is kept"
    );
    assert_eq!(placed.size.rows, 7);
    let first_shown = origin_number(&buf, 1).saturating_add(4);
    let index = buf.row_index_of(first_shown).expect("retained");
    assert_eq!(
        letter(&buf, index),
        Some(TChar::Ascii(b'M')),
        "the first shown row is still the one with its text"
    );
    buf.debug_assert_invariants();
}

/// An old row that now maps before row 0 once the cut is taken back cannot
/// hold the origin: the placement is removed rather than shown misaligned.
#[test]
fn a_placement_whose_origin_cannot_be_numbered_after_a_reflow_is_removed() {
    let mut buf = screen(10, 8);
    // Origin row 2, eight rows, the top four cut: the first shown row is 6.
    let id = {
        let image = image(1, 8);
        let id = image.id;
        buf.insert_image(image);
        let _ = buf.place_image_at(
            id,
            2,
            0,
            PlacementSize {
                cols: 1,
                rows: 8,
                mode: ImageSizeMode::NativePixels,
            },
            ImageProtocol::Kitty,
            None,
            None,
            0,
            None,
            1,
            None,
        );
        id
    };
    let _ = buf.placements.update(PlacementInstance::from_raw(1), |p| {
        p.clip = RowClip { top: 4, bottom: 0 };
    });
    // Rows 0..=5 join into one logical line that re-wraps into one row; row 6
    // is its own line: it now sits on new row 1, one above where the cut
    // would put the origin.
    let metas: Vec<OldRowMeta> = (0..6)
        .map(|flat_start| OldRowMeta {
            line: 0,
            flat_start,
            cells: 1,
        })
        .chain([
            OldRowMeta {
                line: 1,
                flat_start: 0,
                cells: 1,
            },
            OldRowMeta {
                line: 2,
                flat_start: 0,
                cells: 1,
            },
        ])
        .collect();
    let remap = ReflowRemap::single(
        RowNumber::new(0),
        RowNumber::new(0),
        metas,
        vec![0, 1, 2],
        vec![6, 1, 1],
    );

    buf.remap_placements(&remap);

    assert!(
        buf.placements()
            .get(PlacementInstance::from_raw(1))
            .is_none()
    );
    assert!(
        buf.image_store().get(id).is_none(),
        "the unnameable image is freed with its last placement"
    );
}

/// A placement none of whose shown rows is retained is removed, and an image
/// the client cannot name is freed with it.
#[test]
fn a_placement_whose_shown_rows_are_all_gone_is_removed_and_its_image_freed() {
    let mut buf = screen(10, 8);
    let image = image(1, 2);
    let id = image.id;
    buf.insert_image(image);
    let _ = buf.place_image_at(
        id,
        1,
        0,
        PlacementSize {
            cols: 1,
            rows: 2,
            mode: ImageSizeMode::NativePixels,
        },
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        1,
        None,
    );
    // A reflow whose rows begin at row 50: rows 1 and 2 are before them.
    let remap = ReflowRemap::single(
        RowNumber::new(50),
        RowNumber::new(50),
        vec![OldRowMeta {
            line: 0,
            flat_start: 0,
            cells: 0,
        }],
        vec![0],
        vec![0],
    );

    buf.remap_placements(&remap);

    assert!(
        buf.placements()
            .get(PlacementInstance::from_raw(1))
            .is_none()
    );
    assert!(buf.image_store().get(id).is_none(), "freed");
}
