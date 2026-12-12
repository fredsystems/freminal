// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which rows a primary-screen resize treats as blank and drops from the
//! bottom of the screen.
//!
//! A row is blank by its content: every cell is a default blank, however the
//! row got that way (never written, erased by ED or EL, or written with default
//! spaces). A row with a coloured background, a hyperlink or any other
//! attribute is not blank, and neither is a row an image placement covers.
//! The cursor's row is never dropped. A resize drops only as many of these rows
//! as it needs, so the tests shrink the screen far enough to need all of them.

use std::sync::Arc;

use freminal_common::{
    buffer_states::{
        cursor::StateColors, format_tag::FormatTag, kitty_graphics::ImageUsageHint,
        row_number::RowNumber, tchar::TChar, url::Url,
    },
    colors::TerminalColor,
};

use crate::{
    buffer::{Buffer, images::native_size},
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id},
    placement_store::{PlacementAnchor, PlacementInstance},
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

/// A 10x6 screen filled with output (no scrollback), then `clear`ed: ED 2 and
/// the cursor homed. The rows under row 0 are empty, but they are rows a line
/// feed made and ED blanked, not never-written ones.
fn cleared_screen() -> Buffer {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    for i in 0..5 {
        line(&mut buf, &format!("out{i}"));
    }
    buf.insert_text(&text("out5"));
    assert_eq!(buf.rows().len(), 6, "setup: a full screen, no scrollback");
    buf.erase_display();
    buf.set_cursor_pos(Some(0), Some(0));
    buf
}

// ── rows blanked by ED, EL or default spaces ─────────────────────────────

#[test]
fn clear_then_a_height_shrink_keeps_the_prompt_on_the_top_screen_row() {
    let mut buf = cleared_screen();
    buf.insert_text(&text("prompt"));

    let _ = buf.set_size(10, 4, 0);

    assert_eq!(
        buf.rows().len(),
        4,
        "two cleared rows go, as the shrink needs"
    );
    assert_eq!(
        buf.visible_window_start(0),
        0,
        "the prompt is on screen row 0"
    );
    assert_eq!(row_text(&buf, 0), "prompt");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (6, 0));
    assert_eq!(
        buf.scrollback_extent()
            .map(|(oldest, first)| first == oldest),
        Some(true),
        "nothing went to scrollback"
    );
}

#[test]
fn clear_then_a_narrowing_keeps_the_prompt_and_the_cursor_on_the_screen() {
    let mut buf = cleared_screen();
    buf.insert_text(&text("prompt"));

    let _ = buf.set_size(4, 6, 0);

    // The prompt's own line wraps. The rows are counted from its first row, so
    // one blank row below goes and the prompt stays on screen row 0.
    assert_eq!(buf.rows().len(), 6, "the prompt wraps onto two rows");
    assert_eq!(buf.visible_window_start(0), 0);
    assert_eq!(row_text(&buf, 0), "prom");
    assert_eq!(row_text(&buf, 1), "pt");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, 1));
}

#[test]
fn rows_erased_by_el_or_holding_default_spaces_are_dropped() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    buf.insert_text(&text("top"));
    // Row 1: text erased by EL 2. Row 2: written with default spaces.
    // Row 3: text erased by EL 0 from column 0.
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_text(&text("xxxx"));
    buf.erase_line();
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text("      "));
    buf.set_cursor_pos(Some(0), Some(3));
    buf.insert_text(&text("yyyy"));
    buf.set_cursor_pos(Some(0), Some(3));
    buf.erase_line_to_end();
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows().len(), 6);

    // One row high needs all five rows below the cursor gone.
    let _ = buf.set_size(10, 1, 0);

    assert_eq!(buf.rows().len(), 1, "only the cursor's row is left");
    assert_eq!(row_text(&buf, 0), "top");
}

#[test]
fn a_coloured_blank_row_is_kept_and_stops_the_reclaim() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    buf.insert_text(&text("top"));
    buf.set_cursor_pos(Some(0), Some(5));
    // Row 3 is erased with a red background (BCE).
    buf.set_format(FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Red),
        ..FormatTag::default()
    });
    buf.set_cursor_pos(Some(0), Some(3));
    buf.erase_line();
    buf.set_format(FormatTag::default());
    buf.set_cursor_pos(Some(0), Some(0));

    // Two rows high needs four rows gone; only rows 4 and 5 can go.
    let _ = buf.set_size(10, 2, 0);

    assert_eq!(
        buf.rows().len(),
        4,
        "rows 4 and 5 go; the coloured row 3 and the blank rows above it stay"
    );
}

#[test]
fn a_hyperlinked_blank_row_is_kept() {
    let mut buf = Buffer::new(10, 4).with_scrollback_limit(50);
    buf.insert_text(&text("top"));
    buf.set_cursor_pos(Some(0), Some(3));
    let url = Arc::new(Url {
        id: None,
        url: "https://example.com".to_owned(),
    });
    buf.set_format(FormatTag {
        url: Some(url),
        ..FormatTag::default()
    });
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text(" "));
    buf.set_format(FormatTag::default());
    buf.set_cursor_pos(Some(0), Some(0));

    let _ = buf.set_size(10, 3, 0);

    assert_eq!(buf.rows().len(), 3, "the hyperlinked space on row 2 stays");
}

#[test]
fn the_cursors_own_row_is_never_dropped_even_when_blank() {
    let mut buf = cleared_screen();
    buf.set_cursor_pos(Some(4), Some(2));

    // One row high needs every row below the cursor gone.
    let _ = buf.set_size(10, 1, 0);

    assert_eq!(buf.rows().len(), 3, "rows 0..=2; the cursor is on row 2");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (4, 2));
}

#[test]
fn a_blank_soft_wrap_continuation_below_the_cursor_is_dropped_cleanly() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    // A line that fills row 0 and wraps onto row 1, whose text is then erased.
    buf.insert_text(&text("0123456789AB"));
    buf.set_cursor_pos(Some(0), Some(1));
    buf.erase_line();
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(2), Some(0));

    let _ = buf.set_size(10, 1, 0);
    assert_eq!(buf.rows().len(), 1);

    // The row above is now a whole logical line: widening leaves it as it was.
    let _ = buf.set_size(12, 1, 0);
    assert_eq!(buf.rows().len(), 1);
    assert_eq!(row_text(&buf, 0), "0123456789");
}

// ── rows under an image placement ────────────────────────────────────────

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

/// The origin row number of placement `instance`.
fn origin_row_of(buf: &Buffer, instance: u64) -> RowNumber {
    let placement = buf
        .placements()
        .get(PlacementInstance::from_raw(instance))
        .expect("the placement exists");
    match placement.anchor {
        PlacementAnchor::Absolute { origin_row, .. } => origin_row,
        other => panic!("expected an absolute anchor, got {other:?}"),
    }
}

#[test]
fn a_placement_row_stays_on_its_own_row_through_a_height_shrink() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);
    let origin = origin_row_of(&buf, 1);

    let _ = buf.set_size(10, 3, 0);

    assert_eq!(buf.rows().len(), 4, "the rows down to the placement stay");
    assert!(has_placement(&buf, 1));
    assert!(buf.image_store.contains(id));
    assert_eq!(origin_row_of(&buf, 1), origin);
    assert_eq!(buf.row_index_of(origin), Some(3), "still on its own row");

    // Rows pushed later get new numbers; none re-attaches the placement.
    buf.set_cursor_pos(Some(0), Some(2));
    buf.handle_lf();
    buf.handle_lf();
    assert_eq!(buf.placements().len(), 1);
    assert_eq!(buf.row_index_of(origin), Some(3));
}

#[test]
fn a_placement_row_stays_through_a_height_grow() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);

    // A grow needs no room, so it drops no row at all.
    let _ = buf.resize_height(8, 0);

    assert_eq!(buf.rows().len(), 6, "no row is dropped");
    assert!(has_placement(&buf, 1));
    assert!(buf.image_store.contains(id));
}

#[test]
fn a_placement_row_stays_through_a_height_grow_by_set_size() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);

    let _ = buf.set_size(10, 8, 0);

    assert_eq!(buf.rows().len(), 6);
    assert!(has_placement(&buf, 1));
    assert!(buf.image_store.contains(id));
}

#[test]
fn rows_below_the_last_placement_are_dropped_and_every_placement_survives() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    line(&mut buf, "A");
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(1));
    let above = place(&mut buf, 1, 0, 1);
    // Starts on the cursor's row and reaches over rows 2 to 4.
    let tall = place(&mut buf, 2, 1, 4);
    let low = place(&mut buf, 3, 4, 1);

    let _ = buf.set_size(10, 3, 0);

    assert_eq!(
        buf.rows().len(),
        5,
        "only row 5, below every placement, goes"
    );
    for instance in [1, 2, 3] {
        assert!(has_placement(&buf, instance), "placement {instance}");
    }
    for id in [above, tall, low] {
        assert!(buf.image_store.contains(id));
    }
}

#[test]
fn a_row_that_is_a_placement_origin_below_the_cursor_is_kept() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);

    // One row high needs every row below the cursor gone.
    let _ = buf.set_size(10, 1, 0);

    assert_eq!(buf.rows().len(), 4, "rows 4 and 5 go, the origin row stays");
    assert!(has_placement(&buf, 1));
    assert!(buf.image_store.contains(id));
}

#[test]
fn a_row_only_covered_by_a_placements_extent_is_kept() {
    let mut buf = one_line_over_blank_padding();
    // Origin on row 1, three rows tall: row 3 is covered but is not the origin.
    let _ = place(&mut buf, 1, 1, 3);

    let _ = buf.set_size(10, 1, 0);

    assert_eq!(buf.rows().len(), 4, "the extent reaches row 3");
    assert!(has_placement(&buf, 1));
}

#[test]
fn a_placement_row_below_the_cursor_survives_a_narrowing() {
    let mut buf = one_line_over_blank_padding();
    let id = place(&mut buf, 1, 3, 1);

    let _ = buf.set_size(4, 1, 0);

    assert_eq!(buf.rows().len(), 4);
    assert!(has_placement(&buf, 1), "the remap carries it with its row");
    assert!(buf.image_store.contains(id));
}
