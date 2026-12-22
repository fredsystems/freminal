// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: pushing the visible screen into the scrollback (`CSI 22 J`).
//!
//! The screen's text, image placements and command blocks end up in the
//! scrollback with their row numbers, the screen is left blank as ED 2 leaves
//! it, and the cursor keeps its screen position.

use std::sync::Arc;

use freminal_common::buffer_states::{
    cursor::StateColors, format_tag::FormatTag, ftcs::MarkerKey, modes::declrmm::Declrmm,
    tchar::TChar,
};
use freminal_common::{buffer_states::kitty_graphics::ImageUsageHint, colors::TerminalColor};

use crate::{
    buffer::{Buffer, ImagePlacementMode, PlaceImageRequest, images::native_size},
    image_store::{AnimationControl, ImageProtocol, InlineImage, next_image_id},
    placement_store::PlacementAnchor,
};

const WIDTH: usize = 10;
const HEIGHT: usize = 4;

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(|c| TChar::Ascii(c as u8)).collect()
}

/// Write `s` on the cursor row and move to the start of the next row.
fn line(buf: &mut Buffer, s: &str) {
    buf.insert_text(&text(s));
    buf.handle_lf();
    buf.handle_cr();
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

/// The text of every retained row, in order.
fn all_text(buf: &Buffer) -> Vec<String> {
    (0..buf.rows().len()).map(|i| row_text(buf, i)).collect()
}

/// A buffer with `scrollback` rows of scrollback room whose screen has been
/// scrolled by writing `lines` numbered lines.
fn written(scrollback: usize, lines: usize) -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(scrollback);
    for i in 0..lines {
        line(&mut buf, &format!("line {i}"));
    }
    buf
}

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

/// Place a sixel image of `cols` x `rows` cells at the cursor and return its id.
fn place(buf: &mut Buffer, cols: usize, rows: usize) -> u64 {
    let image = image(cols, rows);
    let id = image.id;
    let _ = buf.place_image(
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
    id
}

/// Every row of the screen is blank.
#[track_caller]
fn assert_screen_blank(buf: &Buffer) {
    let rows = buf.visible_rows(0);
    assert_eq!(rows.len(), HEIGHT, "the screen is {HEIGHT} rows tall");
    let start = buf.rows().len() - HEIGHT;
    for i in start..buf.rows().len() {
        assert_eq!(row_text(buf, i), "", "screen row {i} must be blank");
    }
}

#[test]
fn old_screen_text_moves_into_the_scrollback_in_order() {
    let mut buf = written(50, 7);
    let before = all_text(&buf);
    let old_len = buf.rows().len();

    buf.erase_display_to_scrollback();

    let after = all_text(&buf);
    assert_eq!(buf.rows().len(), old_len + HEIGHT);
    assert_eq!(
        &after[..old_len],
        &before[..],
        "every old row, scrollback and screen, is kept in order"
    );
    assert!(
        after[..old_len].iter().any(|t| t == "line 6"),
        "the last line of the old screen is in the scrollback"
    );
    assert_screen_blank(&buf);
}

#[test]
fn screen_is_blank_with_the_erase_background() {
    let mut buf = written(50, 6);
    let blue = TerminalColor::Blue;
    buf.set_format(FormatTag {
        colors: StateColors::default().with_background_color(blue),
        ..FormatTag::default()
    });

    buf.erase_display_to_scrollback();

    let expected = FormatTag {
        colors: StateColors::default().with_background_color(blue),
        ..FormatTag::default()
    };
    let start = buf.rows().len() - HEIGHT;
    for row in start..buf.rows().len() {
        for col in 0..WIDTH {
            let cell = buf.rows()[row].resolve_cell(col);
            assert_eq!(cell.tchar(), &TChar::Space, "row {row} col {col} is blank");
            assert_eq!(cell.tag(), &expected, "row {row} col {col} carries the BCE");
        }
    }
    assert_screen_blank(&buf);
}

#[test]
fn scroll_region_and_margins_do_not_confine_the_move() {
    let mut buf = written(50, 6);
    buf.set_scroll_region(2, 3);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 6);
    let before = all_text(&buf);
    let old_len = buf.rows().len();

    buf.erase_display_to_scrollback();

    assert_eq!(buf.scroll_region(), (1, 2), "the region is kept");
    assert_eq!(buf.left_right_margins(), (2, 5), "the margins are kept");
    let after = all_text(&buf);
    assert_eq!(
        &after[..old_len],
        &before[..],
        "rows outside the region and margins moved too"
    );
    assert_screen_blank(&buf);
}

#[test]
fn oldest_rows_evict_at_the_scrollback_cap() {
    let mut buf = written(4, 12);
    assert_eq!(buf.rows().len(), HEIGHT + 4, "the store is at its cap");
    let before = all_text(&buf);
    let base = buf.row_base();

    buf.erase_display_to_scrollback();

    assert_eq!(buf.rows().len(), HEIGHT + 4, "still at the cap");
    assert_eq!(
        buf.row_base().offset(0),
        base.offset(i64::try_from(HEIGHT).unwrap()),
        "one screen's worth of the oldest rows was evicted"
    );
    let after = all_text(&buf);
    assert_eq!(
        &after[..4],
        &before[HEIGHT..],
        "the kept scrollback is the old screen and the row above it"
    );
    assert_screen_blank(&buf);
}

#[test]
fn cursor_keeps_its_screen_position() {
    for (scrollback, lines) in [(50, 6), (4, 12), (50, 1)] {
        let mut buf = written(scrollback, lines);
        buf.set_cursor_pos(Some(5), Some(2));
        let before = (buf.cursor.pos.x, buf.cursor_screen_y());

        buf.erase_display_to_scrollback();

        assert_eq!(
            (buf.cursor.pos.x, buf.cursor_screen_y()),
            before,
            "scrollback {scrollback}, {lines} lines"
        );
        assert!(buf.cursor.pos.y < buf.rows().len(), "the cursor row exists");
    }
}

#[test]
fn a_store_shorter_than_the_screen_still_ends_with_a_blank_screen() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(50);
    buf.insert_text(&text("only"));
    let before = (buf.cursor.pos.x, buf.cursor_screen_y());

    buf.erase_display_to_scrollback();

    assert!(buf.rows().len() >= HEIGHT);
    assert!(all_text(&buf).iter().any(|t| t == "only"));
    assert_screen_blank(&buf);
    assert_eq!((buf.cursor.pos.x, buf.cursor_screen_y()), before);
}

#[test]
fn placement_moves_into_the_scrollback_and_keeps_its_image() {
    let mut buf = written(50, 2);
    let id = place(&mut buf, 2, 2);
    assert_eq!(buf.placements().iter().count(), 1);

    buf.erase_display_to_scrollback();

    let placement = buf.placements().iter().next().expect("placement kept");
    let PlacementAnchor::Absolute { origin_row, .. } = placement.anchor else {
        panic!("expected an absolute anchor");
    };
    let index = buf.row_index_of(origin_row).expect("origin row retained");
    assert!(
        index < buf.rows().len() - HEIGHT,
        "the placement's origin is in the scrollback now"
    );
    assert!(buf.image_store().contains(id), "its image is kept");
    assert_screen_blank(&buf);
}

#[test]
fn ed2_still_drops_the_same_placement() {
    let mut buf = written(50, 2);
    let id = place(&mut buf, 2, 2);

    buf.erase_display();

    assert_eq!(buf.placements().iter().count(), 0);
    assert!(!buf.image_store().contains(id));
}

#[test]
fn placement_that_scrolled_off_before_is_kept_too() {
    let mut buf = written(50, 1);
    let id = place(&mut buf, 2, 1);
    for i in 0..10 {
        line(&mut buf, &format!("after {i}"));
    }
    let count = buf.placements().iter().count();

    buf.erase_display_to_scrollback();

    assert_eq!(buf.placements().iter().count(), count);
    assert!(buf.image_store().contains(id));
}

#[test]
fn command_blocks_on_the_old_screen_are_kept() {
    let mut buf = Buffer::new(30, HEIGHT).with_scrollback_limit(50);
    buf.mark_prompt_row();
    let _ = buf.start_command_block(None, MarkerKey::freminal("keep"));
    line(&mut buf, "keep$ cmd");
    buf.mark_command_start_row(&MarkerKey::freminal("keep"));
    buf.mark_output_start_row(&MarkerKey::freminal("keep"));
    line(&mut buf, "keep out");
    let _ = buf.finish_command_block(Some(0), &MarkerKey::freminal("keep"));
    let prompt = buf.command_blocks()[0].prompt_start_row;

    buf.erase_display_to_scrollback();

    assert_eq!(buf.command_blocks().len(), 1, "the block survives");
    assert_eq!(buf.prompt_rows().len(), 1, "its prompt mark survives");
    let index = buf.row_index_of(prompt).expect("prompt row retained");
    assert_eq!(row_text(&buf, index), "keep$ cmd");
    assert!(index < buf.rows().len() - HEIGHT, "it is scrollback now");
}

#[test]
fn alternate_screen_is_plain_ed2() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(50);
    line(&mut buf, "primary");
    buf.enter_fresh_alternate();
    line(&mut buf, "alt one");
    line(&mut buf, "alt two");
    let len = buf.rows().len();

    buf.erase_display_to_scrollback();

    assert_eq!(buf.rows().len(), len, "no rows are pushed");
    assert_screen_blank(&buf);
}

#[test]
fn a_zero_scrollback_limit_evicts_every_old_row_and_frees_their_images() {
    let mut buf = written(0, 2);
    let id = place(&mut buf, 2, 2);
    assert_eq!(buf.placements().iter().count(), 1);
    assert!(buf.image_store().contains(id));

    buf.erase_display_to_scrollback();

    assert_eq!(buf.rows().len(), HEIGHT, "only the new screen is retained");
    assert_screen_blank(&buf);
    assert!(
        all_text(&buf).iter().all(String::is_empty),
        "no old text is left anywhere"
    );
    assert_eq!(buf.placements().iter().count(), 0, "the placement is gone");
    assert!(
        !buf.image_store().contains(id),
        "its image is freed, not leaked"
    );
}

#[test]
fn decsc_then_scroll_to_scrollback_then_decrc_restores_the_screen_position() {
    for (scrollback, lines) in [(50, 6), (4, 12), (0, 6), (50, 1)] {
        let mut buf = written(scrollback, lines);
        buf.set_cursor_pos(Some(5), Some(2));
        let saved = (buf.cursor.pos.x, buf.cursor_screen_y());
        buf.save_cursor();

        buf.erase_display_to_scrollback();
        buf.set_cursor_pos(Some(0), Some(0));
        buf.restore_cursor();

        assert_eq!(
            (buf.cursor.pos.x, buf.cursor_screen_y()),
            saved,
            "scrollback {scrollback}, {lines} lines"
        );
        assert!(buf.cursor.pos.y < buf.rows().len(), "the cursor row exists");
    }
}
