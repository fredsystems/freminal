// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: where a pending wrap is taken from, and what is recorded about it.
//!
//! A cursor holding a pending wrap is not always on the line's last column: a
//! backspace, a tab or a `DECRC` can leave it on an inner one. xterm indexes
//! and flags the line from the cursor's own column (`WrapLine`,
//! `xtermIndex`), and the buffer's record of where a row wrapped has to agree
//! with the row it wrapped off and with the width the screen has now.

use std::sync::Arc;

use freminal_common::buffer_states::{
    cell_width::WidthSource,
    kitty_graphics::ImageUsageHint,
    modes::{declrmm::Declrmm, irm::Irm},
    tchar::TChar,
    text_sizing::{TextScale, TextSizing},
};

use crate::{
    buffer::{
        Buffer, ImagePlacementMode, MulticellBlock, PlaceImageRequest, PlacementCursor, WrapState,
        images::native_size,
    },
    image_store::{AnimationControl, ImageProtocol, InlineImage, next_image_id},
    row::LineWidth,
};

fn letters(s: &str) -> Vec<TChar> {
    s.bytes().map(TChar::Ascii).collect()
}

/// The text of retained row `index`, trailing blanks trimmed.
fn row_text(buf: &Buffer, index: usize) -> String {
    let text: String = buf.rows()[index]
        .cells()
        .iter()
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect();
    text.trim_end().to_owned()
}

// ── the wrap's source column ─────────────────────────────────────────────

/// A 10 by 4 alternate screen with `Q` at the top left and the last row
/// filled, the cursor holding a pending wrap on its column 0 (a back tab took
/// it from the last column), and then left/right margins on columns 4 to 8
/// (1-based) and the region reaching the bottom row.
fn pending_left_of_the_left_margin() -> Buffer {
    let mut buf = Buffer::new(10, 4);
    buf.switch_to_alternate();
    buf.insert_text(&letters("Q"));
    buf.set_cursor_pos(Some(0), Some(3));
    buf.insert_text(&letters("abcdefghij"));
    buf.tab_backward(2);
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (0, 3, WrapState::Pending),
        "setup: a back tab keeps the wrap"
    );
    // Setting the margins homes the cursor; a restore brings the wrap back.
    buf.save_cursor();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(4, 8);
    buf.restore_cursor();
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (0, 3, WrapState::Pending),
        "setup: a restore keeps the wrap"
    );
    buf
}

#[test]
fn a_wrap_from_left_of_the_left_margin_moves_down_without_scrolling() {
    let mut buf = pending_left_of_the_left_margin();
    buf.insert_text(&letters("Z"));
    // The cursor was outside the margins, so the index is a plain cursor down,
    // which stops at the bottom row: no scroll, and the text lands from the
    // left margin on that row.
    assert_eq!(row_text(&buf, 0), "Q", "nothing scrolled");
    assert_eq!(row_text(&buf, 3), "abcZefghij");
    assert_eq!(buf.cursor().pos.y, 3);
    assert_eq!(buf.rows()[2].wrap_column(), None);
}

#[test]
fn a_wrap_taken_from_an_inner_column_records_that_column() {
    let mut buf = Buffer::new(10, 4);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&letters("abcdefghij"));
    buf.tab_backward(1);
    assert_eq!(buf.cursor().pos.x, 8, "setup");
    buf.insert_text(&letters("Z"));
    assert_eq!(buf.rows()[0].wrap_column(), Some(8));
    assert_eq!(row_text(&buf, 1), "Z");
}

// ── which row a wrap is recorded on ──────────────────────────────────────

#[test]
fn a_wrap_that_leaves_the_cursor_on_its_row_records_nothing_on_the_row_above() {
    // 12 columns, 5 rows. A 14-character line wraps row 3 onto row 4 and
    // records column 11 on row 3.
    let mut buf = Buffer::new(12, 5);
    buf.set_cursor_pos(Some(0), Some(3));
    buf.insert_text(&letters("abcdefghijklmn"));
    assert_eq!(buf.rows()[3].wrap_column(), Some(11), "setup");

    // Text on the last row, below a region that ends above it and inside
    // margins, wraps at the right margin without leaving the row.
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(4, 9);
    buf.set_scroll_region(1, 2);
    buf.set_cursor_pos(Some(3), Some(4));
    buf.insert_text(&letters("ABCDEFG"));
    assert_eq!(buf.cursor().pos.y, 4, "the cursor stayed on the last row");
    assert_eq!(
        buf.rows()[3].wrap_column(),
        Some(11),
        "row 3 did not wrap again"
    );
}

#[test]
fn a_wrap_outside_the_margins_at_the_region_bottom_records_nothing_on_the_row_above() {
    // Row 3 wrapped onto row 4 at column 7, inside margins on columns 1 to 8.
    let mut buf = Buffer::new(12, 5);
    buf.switch_to_alternate();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 8);
    buf.set_cursor_pos(Some(0), Some(3));
    buf.insert_text(&letters("abcdefghi"));
    assert_eq!(buf.rows()[3].wrap_column(), Some(7), "setup");

    // Text from column 9, right of the new margins, runs to the screen edge
    // (columns 9 to 11) and then wraps with the cursor on the last row, where
    // it cannot move down: no line wrapped off row 3, whose record must stay.
    buf.set_left_right_margins(4, 6);
    buf.set_cursor_pos(Some(9), Some(4));
    buf.insert_text(&letters("ABCD"));
    assert_eq!(buf.cursor().pos.y, 4, "the cursor stayed on the last row");
    assert_eq!(
        buf.rows()[3].wrap_column(),
        Some(7),
        "row 3 did not wrap again"
    );
}

// ── a record past the width ──────────────────────────────────────────────

#[test]
fn a_record_past_the_width_after_a_resize_without_reflow_is_not_used() {
    let mut buf = Buffer::new(10, 4);
    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&letters("abcdefghijkl"));
    assert_eq!(buf.rows()[0].wrap_column(), Some(9), "setup");
    buf.set_size(5, 4, 0);
    assert_eq!(
        buf.rows()[0].wrap_column(),
        None,
        "the alternate screen does not reflow, so a record at column 9 is stale"
    );
    buf.set_cursor_pos(Some(0), Some(1));
    assert!(
        buf.previous_cell_for_attach().is_some(),
        "the previous cell comes from the row's margins, not a column the screen lost"
    );
}

// ── a placement that does not move the cursor ────────────────────────────

fn image(cols: usize, rows: usize) -> InlineImage {
    InlineImage {
        id: next_image_id(),
        pixels: Arc::from(vec![0u8; cols * rows * 4]),
        pixel_format: crate::image_store::ImagePixelFormat::Rgba8,
        width_px: u32::try_from(cols * 8).unwrap(),
        height_px: u32::try_from(rows * 16).unwrap(),
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

fn place_without_moving(buf: &mut Buffer) {
    buf.place_image_with_cursor(
        image(2, 1),
        0,
        PlaceImageRequest {
            protocol: ImageProtocol::ITerm2,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: native_size(2, 1),
        },
        PlacementCursor::RestoreAfterPlacing,
    );
}

#[test]
fn a_placement_that_does_not_move_the_cursor_leaves_a_pending_wrap_alone() {
    let mut buf = Buffer::new(10, 4);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&letters("abcdefghij"));
    assert_eq!(
        (buf.cursor().pos.x, buf.wrap_state()),
        (9, WrapState::Pending)
    );
    place_without_moving(&mut buf);
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (9, 0, WrapState::Pending)
    );
}

#[test]
fn a_placement_that_does_not_move_the_cursor_leaves_an_inner_pending_column_alone() {
    let mut buf = Buffer::new(10, 4);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&letters("abcdefghij"));
    buf.tab_backward(1);
    assert_eq!(
        (buf.cursor().pos.x, buf.wrap_state()),
        (8, WrapState::Pending)
    );
    place_without_moving(&mut buf);
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (8, 0, WrapState::Pending)
    );
}

#[test]
fn a_placement_that_does_not_move_the_cursor_leaves_a_settled_cursor_alone() {
    let mut buf = Buffer::new(10, 4);
    buf.set_cursor_pos(Some(3), Some(1));
    place_without_moving(&mut buf);
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (3, 1, WrapState::Settled)
    );
}

// ── a zero-width buffer ──────────────────────────────────────────────────

#[test]
fn a_zero_width_buffer_keeps_its_invariants_with_a_screen_parked() {
    let mut buf = Buffer::new(0, 4);
    buf.switch_to_alternate();
    buf.debug_assert_invariants();
    buf.switch_to_primary();
    buf.debug_assert_invariants();
}

// ── the record above a scrolled region ───────────────────────────────────

/// A 20 by 5 buffer whose row 0 wrapped at column 9 onto row 1 (through
/// margins that are gone again), with a line on row 2, and the scroll region
/// on rows 2 to 3 (1-based).
fn wrapped_row_above_a_region() -> Buffer {
    let mut buf = Buffer::new(20, 5);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 10);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&letters("abcdefghijk"));
    assert_eq!(buf.rows()[0].wrap_column(), Some(9), "setup");
    buf.set_declrmm(Declrmm::Disabled);
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&letters("line"));
    buf.set_scroll_region(2, 3);
    buf
}

#[test]
fn scrolling_up_a_region_leaves_the_record_of_the_row_above_it() {
    let mut buf = wrapped_row_above_a_region();
    buf.scroll_region_up_n(1);
    assert_eq!(buf.rows()[0].wrap_column(), Some(9));
}

#[test]
fn scrolling_down_a_region_leaves_the_record_of_the_row_above_it() {
    let mut buf = wrapped_row_above_a_region();
    buf.scroll_region_down_n(1);
    assert_eq!(buf.rows()[0].wrap_column(), Some(9));
}

#[test]
fn a_record_inside_a_scrolled_region_moves_with_its_row() {
    let mut buf = Buffer::new(20, 5);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 10);
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&letters("abcdefghijk"));
    buf.set_declrmm(Declrmm::Disabled);
    assert_eq!(buf.rows()[2].wrap_column(), Some(9), "setup");
    buf.set_scroll_region(2, 4);
    buf.scroll_region_up_n(1);
    assert_eq!(buf.rows()[1].wrap_column(), Some(9));
    assert_eq!(buf.rows()[2].wrap_column(), None);
    buf.scroll_region_down_n(1);
    assert_eq!(buf.rows()[2].wrap_column(), Some(9));
    assert_eq!(buf.rows()[1].wrap_column(), None);
}

// ── a block that is refused on the row a wrap lands on ───────────────────

/// A 20 by 4 buffer with margins on columns 10 to 17 (0-based), row 1 filled
/// to the right margin so the cursor holds a pending wrap there, and row 2
/// double width, so a wrap lands on a line with no room.
fn pending_wrap_above_a_double_width_row() -> Buffer {
    let mut buf = Buffer::new(20, 4);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(11, 18);
    buf.set_cursor_pos(Some(10), Some(1));
    buf.insert_text(&letters("abcdefgh"));
    buf.save_cursor();
    buf.set_cursor_pos(Some(0), Some(2));
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.restore_cursor();
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (17, 1, WrapState::Pending),
        "setup"
    );
    buf
}

fn block_of(scale: u8) -> (TextSizing, MulticellBlock) {
    (
        TextSizing {
            scale: TextScale::new(scale).expect("a valid scale"),
            ..TextSizing::default()
        },
        MulticellBlock {
            text: TChar::Ascii(b'm'),
            width: 1,
            source: WidthSource::Natural,
        },
    )
}

/// The role of every cell of `row`, as text.
fn roles(row: &crate::row::Row) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    for cell in row.cells() {
        write!(out, "{:?}", cell.role()).expect("writing to a string");
    }
    out
}

/// Everything a refused block must leave alone.
fn snapshot(buf: &Buffer) -> String {
    let rows: Vec<String> = buf
        .rows()
        .iter()
        .map(|row| {
            format!(
                "{:?}|{:?}|{:?}|{:?}|{}",
                row.join,
                row.origin,
                row.line_width,
                row.wrap_column(),
                roles(row)
            )
        })
        .collect();
    format!(
        "{rows:?} {:?} {:?}",
        (buf.cursor().pos.x, buf.cursor().pos.y),
        buf.wrap_state()
    )
}

#[test]
fn a_tall_block_the_landing_row_refuses_changes_nothing() {
    let mut buf = pending_wrap_above_a_double_width_row();
    let before = snapshot(&buf);
    let (sizing, block) = block_of(2);
    buf.insert_multicells(sizing, &[block], Irm::Replace);
    assert_eq!(snapshot(&buf), before);
}

#[test]
fn a_single_row_block_on_a_line_with_no_room_still_takes_the_wrap() {
    let mut buf = pending_wrap_above_a_double_width_row();
    let (sizing, block) = block_of(1);
    buf.insert_multicells(sizing, &[block], Irm::Replace);
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (10, 2, WrapState::Settled),
        "the wrap is taken and the block dropped"
    );
}
