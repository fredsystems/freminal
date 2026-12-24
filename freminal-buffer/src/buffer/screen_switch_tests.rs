// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: parked screens and the screen-switch primitives
//! (`switch_to_alternate`, `switch_to_primary`, `clear_alternate_screen`).
//!
//! Both screens are real stores that are moved in and out of the `Buffer`.
//! A switch keeps the cursor's screen position and its attributes, leaves the
//! (shared) margins alone, gives each screen its own DECSC slot, and keeps the
//! alternate screen's contents for the next visit; only
//! `clear_alternate_screen` blanks it, and it does so with fresh row numbers.

use std::sync::Arc;

use freminal_common::{
    buffer_states::{
        buffer_type::BufferType,
        cursor::StateColors,
        fonts::FontWeight,
        format_tag::FormatTag,
        ftcs::MarkerKey,
        modes::{declrmm::Declrmm, decom::Decom},
        row_number::RowNumber,
        tchar::TChar,
        text_attributes::TextAttributes,
        url::Url,
    },
    colors::TerminalColor,
};

use crate::buffer::images::native_size;
use crate::{
    buffer::{Buffer, ImagePlacementMode, PlaceImageRequest, PlaceImageResult, WrapState},
    image_store::{AnimationControl, ImageProtocol, InlineImage, next_image_id},
    row::Row,
};
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

/// The cursor holds a pending wrap on column `column`.
fn assert_pending_at(buf: &Buffer, column: usize, message: &str) {
    assert_eq!(
        (buf.cursor.pos.x, buf.wrap_state()),
        (column, WrapState::Pending),
        "{message}"
    );
}

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(|c| TChar::Ascii(c as u8)).collect()
}

fn row_text(buf: &Buffer, index: usize) -> String {
    let text: String = buf.rows()[index]
        .cells()
        .iter()
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect();
    text.trim_end().to_owned()
}

/// The text of 0-based live-window screen row `screen_row`.
fn screen_text(buf: &Buffer, screen_row: usize) -> String {
    let index = buf.screen_row_index(screen_row).expect("screen row exists");
    row_text(buf, index)
}

/// Write `s` on the cursor row and move to the start of the next row.
fn line(buf: &mut Buffer, s: &str) {
    buf.insert_text(&text(s));
    buf.handle_lf();
    buf.handle_cr();
}

/// Place a `cols` x `rows` Sixel image with its top-left at screen
/// `(col, row)` of the active screen; returns its id.
fn place_image_at(buf: &mut Buffer, col: usize, row: usize, cols: usize, rows: usize) -> u64 {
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
    let result = buf.place_image(
        image,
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
            size: native_size(cols, rows),
        },
    );
    assert!(matches!(result, PlaceImageResult { .. }));
    id
}

/// `Buffer::new(20, 4)` with a visit to the alternate screen that left `ALT`
/// on its first row and a 3x1 image at screen (5, 2); back on the primary,
/// which holds `P0`..`P5` (so it has scrollback).
fn buffer_with_parked_alternate() -> (Buffer, u64) {
    let mut buf = Buffer::new(20, 4).with_scrollback_limit(50);
    for i in 0..6 {
        line(&mut buf, &format!("P{i}"));
    }
    buf.switch_to_alternate();
    buf.clear_alternate_screen();
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&text("ALT"));
    let id = place_image_at(&mut buf, 5, 2, 3, 1);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.switch_to_primary();
    (buf, id)
}

// ── Persistence ──────────────────────────────────────────────────────────

#[test]
fn alternate_rows_and_images_persist_across_switches() {
    let (mut buf, id) = buffer_with_parked_alternate();
    assert_eq!(buf.kind(), BufferType::Primary);
    assert!(buf.placements().is_empty(), "the primary has no placements");
    assert!(
        !buf.image_store().contains(id),
        "image is on the alt screen"
    );

    buf.switch_to_alternate();

    assert_eq!(screen_text(&buf, 0), "ALT");
    assert_eq!(buf.placements().len(), 1);
    assert!(buf.image_store().contains(id));
    buf.debug_assert_invariants();

    // And once more: contents survive every visit, not only the first.
    buf.switch_to_primary();
    buf.switch_to_alternate();
    assert_eq!(screen_text(&buf, 0), "ALT");
    assert_eq!(buf.placements().len(), 1);
}

#[test]
fn primary_rows_and_images_persist_across_an_alternate_visit() {
    let mut buf = Buffer::new(20, 4).with_scrollback_limit(50);
    for i in 0..6 {
        line(&mut buf, &format!("P{i}"));
    }
    let id = place_image_at(&mut buf, 0, 0, 2, 1);
    let rows_before = buf.rows().len();
    let first_visible = buf.screen_row_index(0).unwrap();
    let first_visible_text = row_text(&buf, first_visible);

    buf.switch_to_alternate();
    assert!(
        buf.placements().is_empty(),
        "alt screen starts without images"
    );
    assert!(!buf.image_store().contains(id));
    buf.switch_to_primary();

    assert_eq!(buf.rows().len(), rows_before);
    assert_eq!(row_text(&buf, first_visible), first_visible_text);
    assert_eq!(buf.placements().len(), 1);
    assert!(buf.image_store().contains(id));
    buf.debug_assert_invariants();
}

#[test]
fn a_first_ever_alternate_screen_is_blank_height_rows_in_the_alt_namespace() {
    let mut buf = Buffer::new(20, 4);
    buf.switch_to_alternate();

    assert_eq!(buf.rows().len(), 4);
    assert_eq!(buf.row_base(), RowNumber::ALTERNATE_BASE);
    for i in 0..4 {
        assert_eq!(row_text(&buf, i), "");
    }
}

// ── clear_alternate_screen ───────────────────────────────────────────────

#[test]
fn clear_alternate_screen_gives_blank_rows_with_fresh_higher_numbers() {
    let (mut buf, id) = buffer_with_parked_alternate();
    buf.switch_to_alternate();
    let old_base = buf.row_base();
    let old_next = buf.next_row_number();

    buf.clear_alternate_screen();

    assert_eq!(buf.rows().len(), 4);
    for i in 0..4 {
        assert_eq!(row_text(&buf, i), "", "row {i} is blank");
    }
    assert!(
        buf.row_base() >= old_next,
        "blank rows must be numbered past every earlier alt row ({} < {old_next})",
        buf.row_base()
    );
    assert_eq!(
        buf.row_index_of(old_base),
        None,
        "old numbers don't resolve"
    );
    let numbers: Vec<RowNumber> = (0..4).map(|i| buf.row_number_at(i)).collect();
    assert!(
        numbers.windows(2).all(|pair| pair[0] < pair[1]),
        "row numbers are unique and ascending: {numbers:?}"
    );
    assert!(!buf.image_store().contains(id), "alt image store emptied");
    buf.debug_assert_invariants();
}

#[test]
fn a_first_alternate_entry_builds_one_store() {
    let mut buf = Buffer::new(20, 4);

    buf.switch_to_alternate_cleared();

    assert_eq!(buf.kind(), BufferType::Alternate);
    assert_eq!(buf.rows().len(), 4);
    assert_eq!(buf.row_base(), RowNumber::ALTERNATE_BASE);
    assert_eq!(
        buf.next_row_number(),
        RowNumber::ALTERNATE_BASE.saturating_add(4),
        "one store was numbered, so no block of row numbers was skipped"
    );
    for i in 0..4 {
        assert_eq!(row_text(&buf, i), "");
    }
    buf.debug_assert_invariants();
}

#[test]
fn a_cleared_re_entry_renumbers_past_the_parked_store() {
    let (mut buf, id) = buffer_with_parked_alternate();
    let parked_next = buf
        .parked_alternate
        .as_ref()
        .expect("the alternate screen is parked")
        .rows
        .next_number();

    buf.switch_to_alternate_cleared();

    assert_eq!(buf.kind(), BufferType::Alternate);
    assert_eq!(buf.rows().len(), 4);
    assert!(
        buf.row_base() >= parked_next,
        "blank rows are numbered past the parked store ({} < {parked_next})",
        buf.row_base()
    );
    for i in 0..4 {
        assert_eq!(row_text(&buf, i), "", "row {i} is blank");
    }
    assert!(!buf.image_store().contains(id), "alt image store emptied");
    buf.debug_assert_invariants();
}

#[test]
fn a_cleared_entry_is_the_pair_of_a_switch_and_a_clear() {
    let (mut cleared, _) = buffer_with_parked_alternate();
    let (mut pair, _) = buffer_with_parked_alternate();
    cleared.set_format(loud_tag());
    pair.set_format(loud_tag());

    cleared.switch_to_alternate_cleared();
    pair.switch_to_alternate();
    pair.clear_alternate_screen();

    assert_eq!(cleared.row_base(), pair.row_base());
    assert_eq!(cleared.next_row_number(), pair.next_row_number());
    assert_eq!(cleared.cursor_screen_pos(), pair.cursor_screen_pos());
    for i in 0..4 {
        assert_eq!(cleared.rows()[i].cells(), pair.rows()[i].cells());
    }

    // Already on the alternate screen it only clears, as the pair does.
    cleared.insert_text(&text("x"));
    pair.insert_text(&text("x"));
    cleared.switch_to_alternate_cleared();
    pair.switch_to_alternate();
    pair.clear_alternate_screen();
    assert_eq!(cleared.row_base(), pair.row_base());
    assert_eq!(row_text(&cleared, 0), "");
}

#[test]
fn a_cleared_first_entry_applies_the_current_background() {
    let mut buf = Buffer::new(6, 3);
    buf.set_format(loud_tag());

    buf.switch_to_alternate_cleared();

    assert_eq!(buf.rows().len(), 3);
    for (index, row) in buf.rows().iter().enumerate() {
        assert_eq!(row.cells().len(), 6, "row {index} has explicit blank cells");
        for cell in row.cells() {
            let tag = cell.tag();
            assert_eq!(tag.colors.background_color, TerminalColor::Blue);
            assert_eq!(tag.colors.color, TerminalColor::Default, "no foreground");
            assert_eq!(
                tag.attributes.font_weight(),
                FontWeight::Normal,
                "no weight"
            );
            assert!(tag.url.is_none(), "no hyperlink");
        }
    }
    buf.debug_assert_invariants();
}

#[test]
fn repeated_clears_never_reissue_a_row_number() {
    let mut buf = Buffer::new(20, 3);
    buf.switch_to_alternate();
    let mut previous_next = buf.next_row_number();
    for _ in 0..4 {
        buf.clear_alternate_screen();
        assert!(buf.row_base() >= previous_next);
        previous_next = buf.next_row_number();
    }
}

#[test]
fn clear_alternate_screen_does_not_move_the_cursor() {
    let mut buf = Buffer::new(20, 4);
    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(7), Some(2));
    buf.cursor.font_weight = FontWeight::Bold;

    buf.clear_alternate_screen();

    let pos = buf.cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (7, 2));
    assert_eq!(buf.cursor().font_weight, FontWeight::Bold);
}

#[test]
fn clear_alternate_screen_drops_alternate_marks_but_not_primary_ones() {
    let mut buf = Buffer::new(20, 4);
    buf.mark_prompt_row();
    buf.switch_to_alternate();
    buf.mark_prompt_row();
    assert_eq!(buf.prompt_rows().len(), 2);

    buf.clear_alternate_screen();

    assert_eq!(buf.prompt_rows().len(), 1);
    assert!(!buf.prompt_rows()[0].is_alternate());
}

/// A blue-background, red-foreground, bold format that also carries a
/// hyperlink: everything BCE must *not* copy except the background.
fn loud_tag() -> FormatTag {
    let mut attributes = TextAttributes::default();
    attributes.set_font_weight(FontWeight::Bold);
    FormatTag {
        colors: StateColors::default()
            .with_color(TerminalColor::Red)
            .with_background_color(TerminalColor::Blue),
        attributes,
        url: Some(Arc::new(Url {
            id: None,
            url: "https://example.com".to_owned(),
        })),
        ..FormatTag::default()
    }
}

#[test]
fn clear_alternate_screen_applies_the_current_background_and_nothing_else() {
    let mut buf = Buffer::new(6, 3);
    buf.switch_to_alternate();
    buf.set_format(loud_tag());

    buf.clear_alternate_screen();

    assert_eq!(buf.rows().len(), 3);
    for (index, row) in buf.rows().iter().enumerate() {
        assert_eq!(row.cells().len(), 6, "row {index} has explicit blank cells");
        for cell in row.cells() {
            let tag = cell.tag();
            assert_eq!(tag.colors.background_color, TerminalColor::Blue);
            assert_eq!(tag.colors.color, TerminalColor::Default, "no foreground");
            assert_eq!(
                tag.attributes.font_weight(),
                FontWeight::Normal,
                "no weight"
            );
            assert!(tag.url.is_none(), "no hyperlink");
            assert_eq!(cell.into_utf8(buf.clusters()), " ");
        }
    }
    assert_eq!(
        buf.format(),
        &loud_tag(),
        "the clear does not touch the current format"
    );
    buf.debug_assert_invariants();
}

#[test]
fn clear_alternate_screen_with_the_default_format_leaves_sparse_default_rows() {
    let mut buf = Buffer::new(6, 3);
    buf.switch_to_alternate();
    buf.insert_text(&text("junk"));

    buf.clear_alternate_screen();

    for row in buf.rows() {
        assert!(row.cells().is_empty(), "implicit blanks, as before BCE");
    }
}

#[test]
fn clear_alternate_screen_ignores_a_foreground_only_format() {
    let mut buf = Buffer::new(6, 2);
    buf.switch_to_alternate();
    buf.set_format(FormatTag {
        colors: StateColors::default().with_color(TerminalColor::Red),
        ..FormatTag::default()
    });

    buf.clear_alternate_screen();

    for row in buf.rows() {
        assert!(row.cells().is_empty(), "no background, so nothing to erase");
    }
}

#[test]
fn clear_alternate_screen_on_the_primary_screen_is_a_no_op() {
    let mut buf = Buffer::new(20, 4);
    line(&mut buf, "keep me");
    let rows_before = buf.rows().len();

    buf.clear_alternate_screen();

    assert_eq!(buf.kind(), BufferType::Primary);
    assert_eq!(buf.rows().len(), rows_before);
    assert_eq!(row_text(&buf, 0), "keep me");
}

// ── The cursor across a switch ───────────────────────────────────────────

#[test]
fn cursor_screen_position_is_kept_in_both_directions_with_scrollback() {
    let mut buf = Buffer::new(20, 4).with_scrollback_limit(50);
    for i in 0..10 {
        line(&mut buf, &format!("P{i}"));
    }
    assert!(buf.screen_row_index(0).unwrap() > 0, "setup: scrollback");
    buf.set_cursor_pos(Some(7), Some(2));

    buf.switch_to_alternate();
    let on_alt = buf.cursor_screen_pos();
    assert_eq!((on_alt.x, on_alt.y), (7, 2));
    assert_eq!(buf.cursor().pos.y, 2, "alt has no scrollback: index == row");

    buf.set_cursor_pos(Some(3), Some(1));
    buf.switch_to_primary();
    let on_primary = buf.cursor_screen_pos();
    assert_eq!((on_primary.x, on_primary.y), (3, 1));
    assert_eq!(buf.cursor().pos.y, buf.screen_row_index(1).unwrap());
}

#[test]
fn cursor_screen_position_is_kept_with_a_one_row_primary() {
    let mut buf = Buffer::new(20, 5);
    assert_eq!(buf.rows().len(), 1, "setup: a fresh primary has one row");

    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(4), Some(3));
    buf.switch_to_primary();

    let pos = buf.cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (4, 3));
    assert!(buf.rows().len() > 3, "the primary grew to hold the cursor");
    buf.debug_assert_invariants();
}

#[test]
fn cursor_attributes_are_kept_across_a_switch() {
    let mut buf = Buffer::new(20, 4);
    buf.cursor.font_weight = FontWeight::Bold;

    buf.switch_to_alternate();
    assert_eq!(buf.cursor().font_weight, FontWeight::Bold);
    buf.cursor.font_weight = FontWeight::Normal;
    buf.switch_to_primary();
    assert_eq!(buf.cursor().font_weight, FontWeight::Normal);
}

// ── Margins ──────────────────────────────────────────────────────────────

#[test]
fn margins_are_untouched_by_a_switch_in_either_direction() {
    let mut buf = Buffer::new(20, 8);
    buf.set_scroll_region(3, 6);
    assert_eq!(buf.scroll_region(), (2, 5));

    buf.switch_to_alternate();
    assert_eq!(buf.scroll_region(), (2, 5), "primary region survives entry");

    buf.set_scroll_region(2, 4);
    buf.switch_to_primary();
    assert_eq!(buf.scroll_region(), (1, 3), "margins are one shared pair");
}

// ── DECSC per screen ─────────────────────────────────────────────────────

#[test]
fn the_decsc_slot_is_per_screen() {
    let mut buf = Buffer::new(20, 8);
    buf.set_cursor_pos(Some(2), Some(3));
    buf.save_cursor();

    buf.switch_to_alternate();
    assert!(buf.saved_cursor.is_none(), "alt does not inherit the slot");
    buf.set_cursor_pos(Some(5), Some(6));
    buf.save_cursor();

    buf.switch_to_primary();
    buf.restore_cursor();
    let on_primary = buf.cursor_screen_pos();
    assert_eq!((on_primary.x, on_primary.y), (2, 3));

    buf.switch_to_alternate();
    buf.restore_cursor();
    let on_alt = buf.cursor_screen_pos();
    assert_eq!((on_alt.x, on_alt.y), (5, 6));
}

#[test]
fn decrc_with_nothing_saved_on_the_other_screen_homes_the_cursor() {
    let mut buf = Buffer::new(20, 8);
    buf.set_cursor_pos(Some(2), Some(3));
    buf.save_cursor();

    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(9), Some(1));
    buf.restore_cursor();

    let pos = buf.cursor_screen_pos();
    assert_eq!(
        (pos.x, pos.y),
        (0, 0),
        "the alt slot is empty, so DECRC homes the cursor"
    );
}

#[test]
fn decrc_with_nothing_saved_turns_decom_off_without_a_save() {
    let mut buf = Buffer::new(20, 8);
    buf.set_scroll_region(3, 6);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_pos(Some(4), Some(1));

    buf.restore_cursor();

    assert_eq!(buf.is_decom_enabled(), Decom::NormalCursor);
    let pos = buf.cursor_screen_pos();
    assert_eq!(
        (pos.x, pos.y),
        (0, 0),
        "home is screen home, not the margin"
    );
}

#[test]
fn decrc_restores_the_saved_decom_state_without_homing() {
    let mut buf = Buffer::new(20, 8);
    buf.set_scroll_region(3, 6);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_pos(Some(4), Some(1));
    buf.save_cursor();
    let saved = buf.cursor_screen_pos();

    buf.set_decom(Decom::NormalCursor);
    buf.set_cursor_pos(Some(0), Some(7));
    buf.restore_cursor();

    assert_eq!(buf.is_decom_enabled(), Decom::OriginMode);
    assert_eq!(buf.cursor_screen_pos(), saved, "DECRC did not home");
}

// ── DECRC under origin mode clamps into the margins ──────────────────────

#[test]
fn decrc_under_decom_clamps_a_row_below_the_shrunken_region_to_its_bottom() {
    let mut buf = Buffer::new(10, 6);
    buf.set_scroll_region(1, 5);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_pos(Some(0), Some(4));
    assert_eq!(buf.cursor_screen_pos().y, 4, "precondition");
    buf.save_cursor();

    buf.set_scroll_region(1, 3);
    buf.restore_cursor();

    assert_eq!(buf.is_decom_enabled(), Decom::OriginMode);
    assert_eq!(buf.cursor_screen_pos().y, 2, "the new bottom margin row");
}

#[test]
fn decrc_without_decom_does_not_clamp_the_row_to_the_region() {
    let mut buf = Buffer::new(10, 6);
    buf.set_cursor_pos(Some(0), Some(5));
    buf.save_cursor();

    buf.set_scroll_region(1, 3);
    buf.restore_cursor();

    assert_eq!(buf.is_decom_enabled(), Decom::NormalCursor);
    assert_eq!(buf.cursor_screen_pos().y, 5);
}

#[test]
fn decrc_under_decom_leaves_a_row_above_the_region_where_it_was() {
    // xterm clamps a restored row only to the bottom margin: it subtracts the
    // top margin and `CursorSet` adds it back before the floor at row 0.
    let mut buf = Buffer::new(10, 6);
    buf.set_scroll_region(2, 5);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.cursor_screen_pos().y, 1, "precondition");
    buf.save_cursor();

    buf.set_scroll_region(4, 6);
    buf.restore_cursor();

    assert_eq!(buf.cursor_screen_pos().y, 1);
}

#[test]
fn decrc_under_decom_clamps_a_column_right_of_the_shrunken_margin() {
    let mut buf = Buffer::new(10, 6);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_pos(Some(5), Some(0));
    assert_eq!(buf.cursor_screen_pos().x, 7, "precondition");
    buf.save_cursor();

    buf.set_left_right_margins(3, 6);
    buf.restore_cursor();

    assert_eq!(buf.is_decom_enabled(), Decom::OriginMode);
    assert_eq!(buf.cursor_screen_pos().x, 5, "the new right margin column");
}

#[test]
fn decrc_under_decom_leaves_a_column_left_of_the_margin_where_it_was() {
    // The column is clamped only to the right margin, as the row is only to
    // the bottom one.
    let mut buf = Buffer::new(10, 6);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.cursor_screen_pos().x, 2, "precondition");
    buf.save_cursor();

    buf.set_left_right_margins(5, 8);
    buf.restore_cursor();

    assert_eq!(buf.cursor_screen_pos().x, 2);
}

#[test]
fn decrc_under_decom_without_declrmm_does_not_clamp_the_column() {
    let mut buf = Buffer::new(10, 6);
    buf.set_scroll_region(2, 5);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_pos(Some(9), Some(0));
    buf.save_cursor();

    buf.set_cursor_pos(Some(0), Some(0));
    buf.restore_cursor();

    assert_eq!(buf.cursor_screen_pos().x, 9);
}

#[test]
fn decrc_under_decom_inside_the_margins_restores_exactly() {
    let mut buf = Buffer::new(10, 6);
    buf.set_scroll_region(2, 5);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_pos(Some(2), Some(1));
    let saved = buf.cursor_screen_pos();
    assert_eq!((saved.x, saved.y), (4, 2), "precondition");
    buf.save_cursor();

    buf.set_cursor_pos(Some(0), Some(0));
    buf.restore_cursor();

    assert_eq!(buf.cursor_screen_pos(), saved);
}

/// A pending wrap at the screen edge, right of the left/right margins: the
/// margins are off while the last column is written (VT52 mode drops them),
/// then back on, as after a VT52 round trip. `origin` sets DECOM before the
/// write so the save carries it.
fn pending_wrap_at_the_screen_edge_right_of_the_margins(origin: Decom) -> Buffer {
    let mut buf = Buffer::new(10, 6);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 6);
    buf.set_declrmm(Declrmm::Disabled);
    buf.set_decom(origin);
    buf.insert_text(&text("abcdefghij"));
    assert_pending_at(&buf, 9, "precondition: pending wrap");
    buf.set_declrmm(Declrmm::Enabled);
    buf.restore_left_right_margins(2, 5);
    buf
}

#[test]
fn decrc_restores_a_pending_wrap_saved_at_the_screen_edge_right_of_the_margins() {
    let mut buf = pending_wrap_at_the_screen_edge_right_of_the_margins(Decom::NormalCursor);
    buf.save_cursor();

    buf.set_cursor_pos(Some(0), Some(3));
    buf.restore_cursor();

    assert_pending_at(&buf, 9, "still a pending wrap");
}

#[test]
fn decrc_clamping_a_pending_wrap_to_the_right_margin_keeps_it_pending() {
    // xterm sets the wrap flag after `CursorSet`, so it survives the clamp.
    let mut buf = pending_wrap_at_the_screen_edge_right_of_the_margins(Decom::OriginMode);
    buf.save_cursor();

    buf.set_cursor_pos(Some(0), Some(3));
    buf.restore_cursor();

    assert_eq!(buf.is_decom_enabled(), Decom::OriginMode);
    assert_pending_at(
        &buf,
        5,
        "pending on the right margin, the column clamped to",
    );
}

// ── Idempotence ──────────────────────────────────────────────────────────

#[test]
fn double_switch_to_alternate_is_a_no_op() {
    let mut buf = Buffer::new(20, 4);
    buf.switch_to_alternate();
    buf.insert_text(&text("x"));
    let rows = buf.rows().len();
    let base = buf.row_base();
    let cursor = buf.cursor().clone();

    buf.switch_to_alternate();

    assert_eq!(buf.kind(), BufferType::Alternate);
    assert_eq!(buf.rows().len(), rows);
    assert_eq!(buf.row_base(), base);
    assert_eq!(buf.cursor().pos, cursor.pos);
    assert_eq!(row_text(&buf, 0), "x");
    assert!(buf.parked_primary.is_some(), "primary is still parked");
    buf.debug_assert_invariants();
}

#[test]
fn double_switch_to_primary_is_a_no_op() {
    let (mut buf, _) = buffer_with_parked_alternate();
    let rows = buf.rows().len();
    let cursor = buf.cursor().clone();

    buf.switch_to_primary();

    assert_eq!(buf.kind(), BufferType::Primary);
    assert_eq!(buf.rows().len(), rows);
    assert_eq!(buf.cursor().pos, cursor.pos);
    assert!(buf.parked_alternate.is_some(), "alt is still parked");
    assert!(buf.parked_primary.is_none());
    buf.debug_assert_invariants();
}

#[test]
fn switch_to_primary_without_ever_entering_the_alternate_is_a_no_op() {
    let mut buf = Buffer::new(20, 4);
    line(&mut buf, "p");
    buf.switch_to_primary();
    assert_eq!(buf.kind(), BufferType::Primary);
    assert!(buf.parked_alternate.is_none());
    assert_eq!(row_text(&buf, 0), "p");
}

// ── Marks ────────────────────────────────────────────────────────────────

#[test]
fn alternate_marks_are_dropped_on_leave_even_though_the_rows_persist() {
    let mut buf = Buffer::new(30, 4);
    buf.mark_prompt_row();
    buf.switch_to_alternate();
    buf.mark_prompt_row();
    buf.insert_text(&text("kept"));

    buf.switch_to_primary();

    assert_eq!(buf.prompt_rows().len(), 1, "alt mark dropped on leave");
    buf.switch_to_alternate();
    assert_eq!(screen_text(&buf, 0), "kept", "the rows persisted");
    assert_eq!(buf.prompt_rows().len(), 1, "stale mark not resurrected");
}

/// Open a block on the current screen: prompt mark plus a running block.
fn open_block(buf: &mut Buffer, fid: &str) {
    buf.mark_prompt_row();
    let _ = buf.start_command_block(None, MarkerKey::freminal(fid));
}

#[test]
fn leaving_the_alternate_screen_clears_alternate_fields_of_an_older_block() {
    // "old" opens on the primary and is still running when a newer, finished
    // block follows it; the command start of "old" then fires on the
    // alternate screen. The alternate mark sits on a block that is not the
    // last, so a check of the newest block alone would miss it.
    let mut buf = Buffer::new(30, 4);
    open_block(&mut buf, "old");
    open_block(&mut buf, "new");
    let _ = buf.finish_command_block(Some(0), &MarkerKey::freminal("new"));
    buf.switch_to_alternate();
    buf.mark_command_start_row(&MarkerKey::freminal("old"));
    assert!(
        buf.command_blocks()[0]
            .command_start_row
            .is_some_and(RowNumber::is_alternate),
        "setup: the older block holds an alternate row"
    );

    buf.switch_to_primary();

    assert_eq!(buf.command_blocks().len(), 2, "both blocks survive");
    assert_eq!(buf.command_blocks()[0].command_start_row, None);
    assert!(!buf.command_blocks()[0].prompt_start_row.is_alternate());
    buf.debug_assert_invariants();
}

#[test]
fn marks_of_both_namespaces_are_handled_on_a_clear_and_on_leaving() {
    let mut buf = Buffer::new(30, 4);
    open_block(&mut buf, "p");
    buf.switch_to_alternate();
    open_block(&mut buf, "a1");
    buf.clear_alternate_screen();
    assert_eq!(buf.command_blocks().len(), 1, "clear dropped the alt block");
    assert_eq!(buf.prompt_rows().len(), 1, "clear dropped the alt prompt");
    open_block(&mut buf, "a2");
    assert_eq!(buf.command_blocks().len(), 2);

    buf.switch_to_primary();

    assert_eq!(buf.command_blocks().len(), 1);
    assert_eq!(buf.command_blocks()[0].key, MarkerKey::freminal("p"));
    assert_eq!(buf.prompt_rows().len(), 1);
    assert!(!buf.prompt_rows()[0].is_alternate());
}

#[test]
fn a_visit_that_records_no_marks_does_not_touch_the_command_block_log() {
    // `retain_mut` advances the log's generation, which discards the
    // snapshot's cached copy of every block, so a switch or clear with
    // nothing to drop must not call it.
    let mut buf = Buffer::new(30, 4);
    open_block(&mut buf, "p");
    let before = buf.command_blocks_generation();

    buf.switch_to_alternate();
    buf.clear_alternate_screen();
    buf.switch_to_primary();

    assert_eq!(buf.command_blocks_generation(), before);
    assert_eq!(buf.command_blocks().len(), 1);
}

#[test]
fn dropping_alternate_prompt_marks_keeps_the_primary_ones_in_order() {
    // Both namespaces' marks can sit in `prompt_rows` at once (primary ones
    // first); dropping the alternate ones leaves the primary ones in order.
    let mut buf = Buffer::new(30, 4);
    buf.mark_prompt_row();
    line(&mut buf, "x");
    buf.mark_prompt_row();
    let primary = buf.prompt_rows().to_vec();
    buf.switch_to_alternate();
    buf.mark_prompt_row();
    buf.mark_prompt_row();
    assert_eq!(buf.prompt_rows().len(), 4);

    buf.switch_to_primary();

    assert_eq!(buf.prompt_rows(), primary.as_slice());
}

// ── Parked-screen invariants (debug builds) ─────────────────────────────

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "width != buffer width")]
fn a_parked_row_of_the_wrong_width_trips_the_invariant_check() {
    let (mut buf, _) = buffer_with_parked_alternate();
    let parked = buf.parked_alternate.as_mut().unwrap();
    parked.rows[0].set_max_width(99);

    buf.debug_assert_invariants();
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "wrong namespace")]
fn a_parked_row_in_the_wrong_namespace_trips_the_invariant_check() {
    let (mut buf, _) = buffer_with_parked_alternate();
    let parked = buf.parked_alternate.as_mut().unwrap();
    parked.rows =
        crate::buffer::RowStore::from_rows_at(RowNumber::ZERO, (0..4).map(|_| Row::new(20)));

    buf.debug_assert_invariants();
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "reflow_anchor.y")]
fn a_parked_anchor_below_the_rows_trips_the_invariant_check() {
    let (mut buf, _) = buffer_with_parked_alternate();
    let parked = buf.parked_alternate.as_mut().unwrap();
    parked.reflow_anchor.pos.y = 99;

    buf.debug_assert_invariants();
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "reflow_anchor.x")]
fn a_parked_anchor_right_of_the_width_trips_the_invariant_check() {
    let (mut buf, _) = buffer_with_parked_alternate();
    let parked = buf.parked_alternate.as_mut().unwrap();
    parked.reflow_anchor.pos.x = 99;

    buf.debug_assert_invariants();
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "alternate-namespace mark survives")]
fn an_alternate_mark_surviving_on_the_primary_screen_trips_the_invariant_check() {
    let mut buf = Buffer::new(20, 4);
    buf.prompt_rows.push(RowNumber::ALTERNATE_BASE);

    buf.debug_assert_invariants();
}

// ── Resizing a parked screen ─────────────────────────────────────────────

/// A 10x4 buffer whose parked alternate screen holds a full first row and a
/// 3x1 image at screen (7, 1), with the alternate cursor left on row 0.
fn buffer_with_wide_parked_alternate() -> Buffer {
    let mut buf = Buffer::new(10, 4);
    buf.switch_to_alternate();
    buf.clear_alternate_screen();
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&text("ABCDEFGHIJ"));
    let _ = place_image_at(&mut buf, 7, 1, 3, 1);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.switch_to_primary();
    buf
}

#[test]
fn resizing_the_primary_clips_the_parked_alternate_width() {
    let mut buf = buffer_with_wide_parked_alternate();

    let _ = buf.set_size(6, 4, 0);

    let parked = buf.parked_alternate.as_ref().unwrap();
    assert_eq!(parked.rows.len(), 4);
    assert!(parked.rows.iter().all(|row| row.max_width() == 6));
    buf.debug_assert_invariants();

    buf.switch_to_alternate();
    assert_eq!(screen_text(&buf, 0), "ABCDEF");
    assert_eq!(buf.rows().len(), buf.terminal_height());
}

#[test]
fn resizing_the_primary_shrinks_the_parked_alternate_height() {
    let mut buf = buffer_with_wide_parked_alternate();
    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(0), Some(3));
    buf.insert_text(&text("TAIL"));
    buf.switch_to_primary();

    let _ = buf.set_size(10, 2, 0);

    let parked = buf.parked_alternate.as_ref().unwrap();
    assert_eq!(parked.rows.len(), 2);
    buf.debug_assert_invariants();

    // An alternate screen keeps its bottom rows on a shrink.
    buf.switch_to_alternate();
    assert_eq!(buf.rows().len(), 2);
    assert_eq!(screen_text(&buf, 1), "TAIL");
}

#[test]
fn resizing_the_primary_grows_the_parked_alternate() {
    let mut buf = buffer_with_wide_parked_alternate();

    let _ = buf.set_size(14, 7, 0);

    let parked = buf.parked_alternate.as_ref().unwrap();
    assert_eq!(parked.rows.len(), 7);
    assert!(parked.rows.iter().all(|row| row.max_width() == 14));
    buf.debug_assert_invariants();

    buf.switch_to_alternate();
    assert_eq!(buf.rows().len(), 7);
    assert_eq!(screen_text(&buf, 0), "ABCDEFGHIJ");
    assert_eq!(screen_text(&buf, 6), "");
    assert_eq!(buf.placements().len(), 1, "the image survived a grow");
    buf.debug_assert_invariants();
}

#[test]
fn resizing_the_alternate_resizes_the_parked_primary_and_alt_stays_consistent() {
    let (mut buf, _) = buffer_with_parked_alternate();
    buf.switch_to_alternate();

    let _ = buf.set_size(30, 6, 0);
    buf.switch_to_primary();
    buf.switch_to_alternate();

    assert_eq!(buf.rows().len(), 6);
    assert_eq!(screen_text(&buf, 0), "ALT");
    buf.switch_to_primary();
    assert_eq!(buf.terminal_width(), 30);
    assert!(buf.rows().iter().all(|row| row.max_width() == 30));
}

#[test]
fn a_parked_alternate_is_resized_even_when_only_the_height_changes() {
    let mut buf = buffer_with_wide_parked_alternate();

    let _ = buf.set_size(10, 5, 0);

    assert_eq!(buf.parked_alternate.as_ref().unwrap().rows.len(), 5);
    buf.debug_assert_invariants();
}

// ── RIS ──────────────────────────────────────────────────────────────────

#[test]
fn full_reset_from_the_primary_drops_the_parked_alternate_and_keeps_numbering() {
    let (mut buf, _) = buffer_with_parked_alternate();
    buf.set_cursor_pos(Some(1), Some(1));
    buf.save_cursor();
    let primary_next = buf.next_row_number();
    let parked_alt_next = buf.parked_alternate.as_ref().unwrap().rows.next_number();

    buf.full_reset();

    assert!(buf.parked_alternate.is_none());
    assert!(buf.parked_primary.is_none());
    assert!(buf.saved_cursor.is_none());
    assert!(
        buf.row_base() >= primary_next,
        "primary numbering continues"
    );
    buf.switch_to_alternate();
    assert!(
        buf.row_base() >= parked_alt_next,
        "alternate numbering continues past the discarded parked screen"
    );
    assert_eq!(screen_text(&buf, 0), "", "the old alt contents are gone");
    assert!(buf.saved_cursor.is_none(), "the alt DECSC slot is reset");
}

#[test]
fn full_reset_from_the_alternate_keeps_both_namespaces_monotonic() {
    let (mut buf, _) = buffer_with_parked_alternate();
    let primary_next = buf.next_row_number();
    buf.switch_to_alternate();
    let alt_next = buf.next_row_number();

    buf.full_reset();

    assert_eq!(buf.kind(), BufferType::Primary);
    assert!(buf.parked_primary.is_none());
    assert!(buf.parked_alternate.is_none());
    assert!(buf.row_base() >= primary_next);
    buf.switch_to_alternate();
    assert!(buf.row_base() >= alt_next);
    buf.debug_assert_invariants();
}

// ── Parking is a move, not a copy ────────────────────────────────────────

#[test]
fn parking_the_primary_moves_its_image_store() {
    let mut buf = Buffer::new(20, 4);
    let id = place_image_at(&mut buf, 0, 0, 2, 1);

    buf.switch_to_alternate();

    let parked = buf.parked_primary.as_ref().unwrap();
    assert!(parked.image_store.contains(id));
    assert_eq!(parked.placements.len(), 1);
    assert!(
        !buf.image_store().contains(id),
        "the active store is the alternate's, not a clone of the primary's"
    );
    let blank = Row::new(20);
    assert_eq!(buf.rows()[0].characters(), blank.characters());
}

// ── DECSC saves the pending-wrap flag ───────────────────────

#[test]
fn decrc_restores_pending_wrap_so_the_next_print_wraps() {
    let mut buf = Buffer::new(10, 5);
    buf.insert_text(&text("abcdefghij"));
    assert_pending_at(&buf, 9, "precondition: pending wrap");
    buf.save_cursor();

    buf.set_cursor_pos(Some(0), Some(3));
    buf.restore_cursor();
    assert_pending_at(&buf, 9, "pending wrap is restored, not clamped");
    assert_eq!(buf.cursor_screen_pos().y, 0);

    buf.insert_text(&text("K"));
    assert_eq!(buf.cursor_screen_pos().y, 1, "K wrapped to the next row");
    assert_eq!(row_text(&buf, 1), "K");
    assert_eq!(row_text(&buf, 0), "abcdefghij");
}

#[test]
fn decrc_without_pending_wrap_restores_the_column_as_before() {
    let mut buf = Buffer::new(10, 5);
    buf.insert_text(&text("abcdefghi"));
    assert_eq!(buf.cursor.pos.x, 9, "precondition: last column, no pending");
    buf.save_cursor();

    buf.set_cursor_pos(Some(0), Some(3));
    buf.restore_cursor();
    assert_eq!(buf.cursor.pos.x, 9);

    buf.insert_text(&text("K"));
    assert_eq!(buf.cursor_screen_pos().y, 0, "K stayed on the row");
    assert_pending_at(&buf, 9, "and it entered pending wrap itself");
}

#[test]
fn decrc_after_a_narrowing_resize_keeps_pending_wrap_on_the_reflowed_cell() {
    // The saved 'j' reflows to the last column of the second
    // piece, so the cursor is still just past it and the next print wraps.
    let mut buf = Buffer::new(10, 5);
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text("abcdefghij"));
    assert_pending_at(&buf, 9, "precondition: pending wrap");
    buf.save_cursor();

    buf.set_size(5, 5, 0);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.restore_cursor();
    assert_pending_at(&buf, 4, "pending wrap at the new right edge");

    let row = buf.cursor_screen_pos().y;
    buf.insert_text(&text("K"));
    assert_eq!(
        buf.cursor_screen_pos().y,
        row + 1,
        "the print after the restore wraps"
    );
    assert_eq!(buf.cursor.pos.x, 1);
}

#[test]
fn decrc_after_a_widening_resize_moves_to_the_column_after_the_saved_cell() {
    let mut buf = Buffer::new(10, 5);
    buf.insert_text(&text("abcdefghij"));
    buf.save_cursor();

    buf.set_size(20, 5, 0);
    buf.restore_cursor();
    assert_eq!(buf.cursor.pos.x, 10, "pending wrap became the next column");
    assert_eq!(buf.cursor_screen_pos().y, 0);
}

#[test]
fn decrc_pending_wrap_survives_an_alternate_screen_round_trip() {
    let mut buf = Buffer::new(10, 5);
    buf.insert_text(&text("abcdefghij"));
    buf.save_cursor();

    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(0), Some(0));
    buf.switch_to_primary();
    buf.restore_cursor();

    assert_pending_at(&buf, 9, "pending wrap still restored");
    buf.insert_text(&text("K"));
    assert_eq!(buf.cursor_screen_pos().y, 1);
}
