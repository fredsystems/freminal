// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: unscroll (`CSI Ps + T`) pulls lines back out of the scrollback.
//!
//! SD whose new top lines come from the scrollback, on the primary screen when
//! the top margin is the first row. Everything else is plain SD. The rows the
//! unscroll takes off the bottom of the region leave the store, so the row
//! numbers below them change and every holder of a row number follows.

use std::sync::Arc;

use conv2::ValueFrom;

use freminal_common::buffer_states::{
    cell_width::WidthSource,
    ftcs::MarkerKey,
    kitty_graphics::ImageUsageHint,
    modes::{declrmm::Declrmm, decom::Decom, irm::Irm},
    row_number::RowNumber,
    tchar::TChar,
    text_sizing::{TextScale, TextSizing},
};

use crate::{
    buffer::{
        Buffer, WrapState, images::native_size, multicell::MulticellBlock, reflow_remap::MappedCell,
    },
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id},
    placement_store::{
        Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementsGeneration, RowClip,
    },
    row::RowJoin,
};

const WIDTH: usize = 10;
const HEIGHT: usize = 5;

use super::test_support::ascii_text as text;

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

/// A primary screen after `lines` numbered lines were written: row `i` holds
/// `line NN` and the cursor is on the blank row after the last line.
fn written(lines: usize) -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    for i in 0..lines {
        line(&mut buf, &format!("line {i:02}"));
    }
    buf
}

fn number(buf: &Buffer, index: usize) -> RowNumber {
    buf.rows.number_of(index)
}

/// Everything an unscroll that is plain SD must leave the same as SD.
fn state(buf: &Buffer) -> (Vec<String>, Vec<RowJoin>, (usize, usize), String) {
    (
        all_text(buf),
        buf.rows.iter().map(|row| row.join).collect(),
        (buf.cursor.pos.x, buf.cursor.pos.y),
        format!("{:?}", buf.wrap_state),
    )
}

/// Run `prepare` on two identical buffers, unscroll one and SD the other, and
/// check that they end up the same.
#[track_caller]
fn assert_unscroll_is_sd(prepare: impl Fn() -> Buffer, n: usize) {
    let mut unscrolled = prepare();
    let mut scrolled = prepare();
    unscrolled.unscroll_n(n);
    scrolled.scroll_region_down_n(n);
    assert_eq!(state(&unscrolled), state(&scrolled));
}

fn image(id: u64) -> InlineImage {
    InlineImage {
        id,
        pixels: Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 8,
        height_px: 16,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

/// Record a one-cell kitty placement with its origin on row index `row`.
fn put(buf: &mut Buffer, instance: u64, row: usize) -> u64 {
    let id = next_image_id();
    buf.insert_image(image(id));
    buf.place_image_at(
        id,
        row,
        0,
        native_size(1, 1),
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

/// The row index a placement's origin is on, `None` when it is gone.
fn placement_row(buf: &Buffer, instance: u64) -> Option<usize> {
    let placement = buf
        .placements()
        .get(PlacementInstance::from_raw(instance))?;
    let PlacementAnchor::Absolute { origin_row, .. } = placement.anchor else {
        panic!("expected an absolute anchor");
    };
    origin_row.rows_after(buf.row_base())
}

fn tall_block_cells(buf: &Buffer) -> usize {
    buf.rows
        .iter()
        .map(|row| {
            row.cells()
                .iter()
                .filter(|cell| cell.multicell().is_some())
                .count()
        })
        .sum()
}

/// A block two cells wide and two rows tall at the cursor.
fn put_tall_block(buf: &mut Buffer) {
    let sizing = TextSizing {
        scale: TextScale::new(2).expect("a valid scale"),
        ..TextSizing::default()
    };
    let block = MulticellBlock {
        text: TChar::Ascii(b'b'),
        width: 1,
        source: WidthSource::Explicit,
    };
    buf.insert_multicells(sizing, &[block], Irm::Replace);
}

// ----- the plain restore ----------------------------------------------------

#[test]
fn unscroll_restores_the_newest_scrollback_lines_on_top() {
    let mut buf = written(12);
    let before = all_text(&buf);
    let scrollback = buf.rows().len() - HEIGHT;
    let cursor_row = buf.cursor_screen_y();

    buf.unscroll_n(2);

    let after = all_text(&buf);
    assert_eq!(
        after[after.len() - HEIGHT..],
        ["line 06", "line 07", "line 08", "line 09", "line 10"].map(str::to_owned),
        "the two newest scrollback lines are on top, the rest shifted down, \
         and the bottom two rows (line 11 and the cursor row) are gone"
    );
    assert_eq!(
        after,
        before[..before.len() - 2],
        "the two bottom rows left, everything above them stayed"
    );
    assert_eq!(buf.rows().len() - HEIGHT, scrollback - 2);
    assert_eq!(
        buf.cursor_screen_y(),
        cursor_row,
        "the cursor stays on its row"
    );
}

#[test]
fn unscroll_dirties_the_window_and_drops_the_merge_cache() {
    let mut buf = written(12);
    for row in &mut buf.rows {
        row.dirty = false;
    }

    buf.unscroll_n(1);

    let start = buf.rows().len() - HEIGHT;
    assert!(buf.rows()[start..].iter().all(|row| row.dirty));
    assert!(buf.merge_cache.is_none());
}

#[test]
fn unscroll_with_short_scrollback_puts_blank_lines_above_the_restored_ones() {
    let mut buf = written(6);
    assert_eq!(buf.rows().len(), HEIGHT + 2, "two lines of scrollback");

    buf.unscroll_n(4);

    assert_eq!(
        all_text(&buf),
        ["", "", "line 00", "line 01", "line 02"].map(str::to_owned),
        "two restored lines, two blank lines above them, none left in the scrollback"
    );
    assert_eq!(buf.rows().len(), HEIGHT);
}

#[test]
fn unscroll_short_scrollback_tail_is_sd_for_marks_and_blocks() {
    // Scrollback is `line 00`, `line 01`; the screen holds `line 02`..`line 05`
    // and the cursor row. One mark on a scrollback row, one on a screen row
    // that survives the restore, and a block spanning two screen rows.
    let build = || {
        let mut buf = written(6);
        let (n1, n3, n4) = (number(&buf, 1), number(&buf, 3), number(&buf, 4));
        buf.prompt_rows.push(n1);
        buf.prompt_rows.push(n3);
        let _ = buf.start_command_block(None, MarkerKey::freminal("tail"));
        let _ = buf.command_blocks.update(0, |block| {
            block.prompt_start_row = n3;
            block.end_row = Some(n4);
        });
        (buf, n1, n3, n4)
    };
    let (mut buf, n1, n3, n4) = build();

    // The tail is exactly what SD does after the restore alone.
    let (mut expected, ..) = build();
    expected.unscroll_n(2);
    expected.scroll_region_down_n(2);

    buf.unscroll_n(4);

    assert_eq!(
        all_text(&buf),
        ["", "", "line 00", "line 01", "line 02"].map(str::to_owned),
    );
    assert_eq!(
        buf.prompt_rows(),
        [n1, n3],
        "the restore leaves the numbers of the kept rows alone and the SD tail rotates rows in place, so marks keep their row numbers"
    );
    assert_eq!(
        buf.row_index_of(n1),
        Some(1),
        "the mark that sat on `line 01` is now on a blank row: the tail moved the text, not the mark"
    );
    assert_eq!(buf.row_index_of(n3), Some(3));
    let block = buf.command_blocks().front().expect("the block is kept");
    assert_eq!(
        (block.prompt_start_row, block.end_row),
        (n3, Some(n4)),
        "a block stays on its row numbers through the SD tail"
    );
    assert_eq!(buf.prompt_rows(), expected.prompt_rows());
    let expected_block = expected.command_blocks().front().expect("kept");
    assert_eq!(
        (block.prompt_start_row, block.end_row),
        (expected_block.prompt_start_row, expected_block.end_row)
    );
}

#[test]
fn unscroll_count_is_capped_at_the_region_height() {
    let mut buf = written(12);
    let before = all_text(&buf);

    buf.unscroll_n(usize::MAX);

    assert_eq!(
        all_text(&buf),
        before[..before.len() - HEIGHT],
        "exactly a screenful came back and the rest of the scrollback is untouched"
    );
}

#[test]
fn unscroll_zero_does_nothing() {
    let mut buf = written(12);
    let before = all_text(&buf);
    buf.unscroll_n(0);
    assert_eq!(all_text(&buf), before);
}

#[test]
fn unscroll_keeps_the_pending_wrap() {
    let mut buf = written(12);
    buf.set_cursor_pos(Some(WIDTH - 1), Some(1));
    buf.wrap_state = WrapState::Pending;

    buf.unscroll_n(1);

    assert_eq!(buf.wrap_state, WrapState::Pending);
    assert_eq!((buf.cursor.pos.x, buf.cursor_screen_y()), (WIDTH - 1, 1));

    buf.insert_text(&text("X"));
    assert_eq!(
        (buf.cursor.pos.x, buf.cursor_screen_y()),
        (1, 2),
        "the next character wraps to the row below"
    );
    let start = buf.rows().len() - HEIGHT;
    assert_eq!(row_text(&buf, start + 2), "Xine 09");
}

// ----- the cases that are plain SD -------------------------------------------

#[test]
fn unscroll_without_scrollback_is_sd() {
    assert_unscroll_is_sd(|| written(2), 3);
}

#[test]
fn unscroll_on_the_alternate_screen_is_sd() {
    let prepare = || {
        let mut buf = written(12);
        buf.enter_fresh_alternate();
        buf.insert_text(&text("alt"));
        buf
    };
    assert_unscroll_is_sd(prepare, 2);
}

#[test]
fn unscroll_with_a_top_margin_below_the_first_row_is_sd() {
    let prepare = || {
        let mut buf = written(12);
        buf.set_scroll_region(2, 5);
        buf
    };
    assert_unscroll_is_sd(prepare, 2);
}

#[test]
fn unscroll_with_partial_left_right_margins_is_sd() {
    let prepare = || {
        let mut buf = written(12);
        buf.declrmm_enabled = Declrmm::Enabled;
        buf.scroll_region_left = 2;
        buf.scroll_region_right = 6;
        buf
    };
    assert_unscroll_is_sd(prepare, 2);
}

#[test]
fn unscroll_with_origin_mode_set_behaves_as_with_it_reset() {
    // DECOM only changes how the cursor is addressed, not which rows the
    // region scrolls, so the restore is the same either way.
    let run = |decom: Decom, region: bool| {
        let mut buf = written(12);
        if region {
            buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
            buf.insert_text(&text("STATUS"));
            buf.set_scroll_region(1, HEIGHT - 1);
        }
        buf.set_decom(decom);
        buf.set_cursor_pos(Some(3), Some(2));
        buf.unscroll_n(2);
        (state(&buf), buf.take_reflow_remap().is_some())
    };
    for region in [false, true] {
        let normal = run(Decom::NormalCursor, region);
        assert!(normal.1, "setup: the unscroll restored rows");
        assert_eq!(
            run(Decom::OriginMode, region),
            normal,
            "region set: {region}"
        );
    }
}

// ----- a region with a row below it ---------------------------------------------

/// Twelve lines written, `STATUS` on the last screen row, and DECSTBM on the
/// rows above it. Row `i` holds `line NN` for `i` below 12 and the status row
/// is row 12. The window is rows 8 to 12 and the region rows 8 to 11.
fn with_status_line() -> Buffer {
    let mut buf = written(12);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.insert_text(&text("STATUS"));
    buf.set_scroll_region(1, HEIGHT - 1);
    buf
}

#[test]
fn unscroll_in_a_top_anchored_region_leaves_the_status_line_where_it_is() {
    let mut buf = with_status_line();
    let status_before = number(&buf, 12);

    buf.unscroll_n(2);

    let start = buf.rows().len() - HEIGHT;
    let window: Vec<String> = (start..buf.rows().len())
        .map(|i| row_text(&buf, i))
        .collect();
    assert_eq!(
        window,
        ["line 06", "line 07", "line 08", "line 09", "STATUS"].map(str::to_owned),
        "restored lines on top, the region's bottom two lines gone, the status line in place"
    );
    assert_eq!(buf.rows.next_number(), number(&buf, 11));
    assert_eq!(
        number(&buf, buf.rows().len() - 1),
        status_before.offset(-2),
        "the status line's row number moved up by the rows taken out"
    );
}

#[test]
fn the_row_below_the_removed_band_takes_the_join_of_the_first_removed_row() {
    for (removed_join, below_join) in [
        (RowJoin::NewLogicalLine, RowJoin::ContinueLogicalLine),
        (RowJoin::ContinueLogicalLine, RowJoin::NewLogicalLine),
    ] {
        let mut buf = with_status_line();
        // The region's last two rows are removed; the first of them is row 10.
        buf.rows[10].join = removed_join;
        buf.rows[12].join = below_join;

        buf.unscroll_n(2);

        let status = buf.rows().len() - 1;
        assert_eq!(
            buf.rows()[status].join,
            removed_join,
            "the line now above the status row is the one that was above the removed band"
        );
    }
}

#[test]
fn a_wrapped_line_split_across_the_scrollback_edge_keeps_its_join() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    buf.insert_text(&text(&"a".repeat(2 * WIDTH + 5)));
    buf.handle_lf();
    buf.handle_cr();
    line(&mut buf, "x");
    assert_eq!(
        buf.rows().len(),
        5,
        "three wrapped rows, `x`, the cursor row"
    );
    // Window starts at row 0; scroll one more so the first piece is history.
    buf.handle_lf();
    assert_eq!(buf.rows().len() - HEIGHT, 1);
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);

    buf.unscroll_n(1);

    assert_eq!(buf.rows()[0].join, RowJoin::NewLogicalLine);
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);
    assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);
}

// ----- row numbers -----------------------------------------------------------------

#[test]
fn marks_and_blocks_follow_the_removed_band() {
    let mut buf = with_status_line();
    // Prompt marks: above the pulled rows, on a pulled row, in the kept part of
    // the region, on the removed band, and on the status row.
    for row in [3, 7, 9, 10, 12] {
        let at = number(&buf, row);
        buf.prompt_rows.push(at);
    }
    // A block that spans pulled rows and the band.
    let key = MarkerKey::freminal("straddle");
    buf.set_cursor_pos(Some(0), Some(0));
    let _ = buf.start_command_block(None, key);
    let (row7, row9, row11) = (number(&buf, 7), number(&buf, 9), number(&buf, 11));
    let _ = buf.command_blocks.update(0, |block| {
        block.prompt_start_row = row7;
        block.command_start_row = Some(row9);
        block.output_start_row = Some(row11);
        block.end_row = Some(row11);
    });
    // A block that starts on the band is dropped; one that ends on the status
    // row follows it.
    let dropped = MarkerKey::freminal("dropped");
    let _ = buf.start_command_block(None, dropped);
    let followed = MarkerKey::freminal("followed");
    let _ = buf.start_command_block(None, followed);
    let (row10, row12) = (number(&buf, 10), number(&buf, 12));
    let _ = buf
        .command_blocks
        .update(1, |block| block.prompt_start_row = row10);
    let _ = buf.command_blocks.update(2, |block| {
        block.prompt_start_row = row9;
        block.end_row = Some(row12);
    });

    buf.unscroll_n(2);

    assert_eq!(
        buf.prompt_rows(),
        [
            number(&buf, 3),
            number(&buf, 7),
            number(&buf, 9),
            number(&buf, 10)
        ],
        "the mark on the removed band is gone, the one on the status row moved up two"
    );
    let blocks: Vec<_> = buf.command_blocks().iter().collect();
    assert_eq!(
        blocks.len(),
        2,
        "the block that started on the band is gone"
    );
    assert_eq!(
        blocks[0].prompt_start_row, row7,
        "a pulled row is not moved"
    );
    assert_eq!(blocks[0].command_start_row, Some(row9));
    assert_eq!(
        blocks[0].output_start_row,
        Some(row9),
        "a boundary on the band moves to the last row that is left above it"
    );
    assert_eq!(blocks[0].end_row, Some(row9));
    assert_eq!(blocks[1].prompt_start_row, row9);
    assert_eq!(
        blocks[1].end_row,
        Some(row10),
        "a row below the band moved up"
    );
}

#[test]
fn placements_follow_the_removed_band() {
    let mut buf = with_status_line();
    let _above = put(&mut buf, 4, 3);
    let _pulled = put(&mut buf, 1, 7);
    let on_band = put(&mut buf, 2, 11);
    let _below = put(&mut buf, 3, 12);

    buf.unscroll_n(2);

    assert_eq!(placement_row(&buf, 4), Some(3));
    assert_eq!(placement_row(&buf, 1), Some(7), "a pulled row is not moved");
    assert_eq!(
        placement_row(&buf, 2),
        None,
        "one on the removed band is gone"
    );
    assert!(
        buf.image_store.get(on_band).is_none(),
        "an image no placement is left for is freed"
    );
    assert_eq!(
        placement_row(&buf, 3),
        Some(10),
        "one below the band moved up"
    );
}

#[test]
fn the_remap_tells_the_gui_which_rows_are_gone_and_which_moved() {
    let mut buf = with_status_line();
    let _ = buf.take_reflow_remap();
    let removed = [number(&buf, 10), number(&buf, 11)];
    let (pulled, status) = (number(&buf, 7), number(&buf, 12));

    buf.unscroll_n(2);

    let remap = buf.take_reflow_remap().expect("rows were removed");
    for gone in removed {
        assert_eq!(remap.follow_cell(gone, 3), MappedCell::Gone);
    }
    assert_eq!(remap.follow_cell(pulled, 3), MappedCell::At(pulled, 3));
    assert_eq!(
        remap.follow_cell(status, 3),
        MappedCell::At(status.offset(-2), 3)
    );
    assert!(remap.is_splice_only());
}

#[test]
fn a_removed_row_number_issued_again_is_named_by_nothing() {
    let mut buf = with_status_line();
    for row in [9, 10, 11, 12] {
        let at = number(&buf, row);
        buf.prompt_rows.push(at);
    }
    let _ = put(&mut buf, 1, 11);
    let _ = put(&mut buf, 2, 12);
    let reissued = number(&buf, 11);

    buf.unscroll_n(2);
    buf.reset_scroll_region_to_full();
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.handle_lf();

    assert!(
        buf.rows.number_of(buf.rows().len() - 1) >= reissued,
        "the next row written took a removed number"
    );
    assert!(buf.prompt_rows().iter().all(|&row| row < reissued));
    for instance in [1, 2] {
        assert!(
            placement_row(&buf, instance).is_none_or(|row| number(&buf, row) < reissued),
            "no placement names the row that took the number"
        );
    }
}

#[test]
fn unscroll_numbers_rows_correctly_after_scrollback_eviction() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(6);
    for i in 0..20 {
        line(&mut buf, &format!("line {i:02}"));
    }
    assert!(buf.row_base() > RowNumber::ZERO, "rows were evicted");
    let before = all_text(&buf);
    let base = buf.row_base();
    let end = buf.rows.next_number();
    let pulled = number(&buf, buf.rows().len() - HEIGHT - 1);
    buf.prompt_rows.push(pulled);

    buf.unscroll_n(2);

    assert_eq!(buf.row_base(), base);
    assert_eq!(buf.rows.next_number(), end.offset(-2));
    assert_eq!(all_text(&buf), before[..before.len() - 2]);
    assert_eq!(buf.prompt_rows(), [pulled]);
    assert_eq!(
        buf.row_index_of(pulled),
        Some(buf.rows().len() - HEIGHT + 1),
        "the mark is on the second restored row"
    );
}

// ----- compressed scrollback, tall blocks ----------------------------------------------

#[test]
fn unscroll_restores_compressed_scrollback_rows() {
    fn build(compress: bool) -> Buffer {
        let mut buf = written(14);
        if compress {
            let scrollback = buf.rows().len() - HEIGHT;
            let _ = buf.compact_idle_scrollback(usize::MAX);
            assert!(buf.compress_scrollback_block(0, scrollback));
            assert!(!buf.blocks.is_empty());
        }
        buf
    }
    let mut compressed = build(true);
    let mut plain = build(false);

    compressed.unscroll_n(3);
    plain.unscroll_n(3);

    let start = compressed.rows().len() - HEIGHT;
    compressed.ensure_decompressed(0..compressed.rows().len());
    assert_eq!(all_text(&compressed), all_text(&plain));
    assert_eq!(
        row_text(&compressed, start),
        "line 07",
        "the first restored row reads back correctly"
    );
}

#[test]
fn a_tall_block_on_the_removed_rows_is_erased_whole() {
    let mut buf = written(12);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 2));
    put_tall_block(&mut buf);
    assert_eq!(tall_block_cells(&buf), 4);

    buf.unscroll_n(1);

    assert_eq!(
        tall_block_cells(&buf),
        0,
        "the block's lower row left, so the upper one went with it"
    );
}

#[test]
fn a_tall_block_entirely_in_the_restored_rows_is_kept() {
    let mut buf = written(12);
    buf.set_cursor_pos(Some(0), Some(0));
    put_tall_block(&mut buf);
    assert_eq!(tall_block_cells(&buf), 4);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    for _ in 0..3 {
        buf.handle_lf();
    }
    assert_eq!(
        tall_block_cells(&buf),
        4,
        "the block is in the scrollback whole"
    );

    buf.unscroll_n(3);

    assert_eq!(tall_block_cells(&buf), 4);
}

/// A four-row block whose top three rows are already in the scrollback and
/// whose last row is the first row of a two-row top-anchored region.
fn block_across_the_scrollback_edge(compress: bool) -> Buffer {
    let mut buf = written(12);
    buf.set_cursor_pos(Some(0), Some(0));
    let sizing = TextSizing {
        scale: TextScale::new(4).expect("a valid scale"),
        ..TextSizing::default()
    };
    let block = MulticellBlock {
        text: TChar::Ascii(b'b'),
        width: 1,
        source: WidthSource::Explicit,
    };
    buf.insert_multicells(sizing, &[block], Irm::Replace);
    assert_eq!(tall_block_cells(&buf), 16);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    for _ in 0..3 {
        buf.handle_lf();
    }
    if compress {
        let scrollback = buf.rows().len() - HEIGHT;
        let _ = buf.compact_idle_scrollback(usize::MAX);
        assert!(buf.compress_scrollback_block(0, scrollback));
    }
    buf.set_scroll_region(1, 2);
    buf
}

#[test]
fn a_tall_block_reaching_above_the_restored_rows_is_erased_on_every_row() {
    for compress in [false, true] {
        let mut buf = block_across_the_scrollback_edge(compress);
        assert_eq!(
            buf.blocks.is_empty(),
            !compress,
            "the scrollback is compressed only when asked"
        );

        buf.unscroll_n(2);

        buf.ensure_decompressed(0..buf.rows().len());
        assert_eq!(
            tall_block_cells(&buf),
            0,
            "no stub of the block is left in the scrollback (compress: {compress})"
        );
    }
}

// ----- placements follow the screen -----------------------------------------------------

/// Record a kitty placement `rows` cells tall with its origin on row index `row`.
fn put_tall(buf: &mut Buffer, instance: u64, row: usize, rows: usize) -> u64 {
    let id = next_image_id();
    buf.insert_image(image(id));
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

/// The first and last screen rows a placement still shows (negative or past
/// the last row when they are off the screen), or `None` when it is gone.
fn shown_screen_rows(buf: &Buffer, instance: u64) -> Option<(i64, i64)> {
    let placement = buf
        .placements()
        .get(PlacementInstance::from_raw(instance))?;
    let PlacementAnchor::Absolute { origin_row, .. } = placement.anchor else {
        panic!("expected an absolute anchor");
    };
    let window = buf.rows.number_of(buf.rows().len() - HEIGHT);
    let origin = i64::value_from(origin_row.get()).expect("a small row number")
        - i64::value_from(window.get()).expect("a small row number");
    let first = origin + i64::from(placement.clip.top);
    let last = origin + i64::from(placement.size.rows) - 1 - i64::from(placement.clip.bottom);
    Some((first, last))
}

/// The rows cut from the top and bottom of a placement.
fn clip_of(buf: &Buffer, instance: u64) -> (u32, u32) {
    let placement = buf
        .placements()
        .get(PlacementInstance::from_raw(instance))
        .expect("the placement is there");
    (placement.clip.top, placement.clip.bottom)
}

#[test]
fn a_placement_straddling_the_regions_bottom_edge_keeps_its_screen_rows() {
    // The region is screen rows 0 to 3 and `STATUS` is row 4: the image has
    // its first row on the region's last row and its second on the status row.
    let mut buf = with_status_line();
    let id = put_tall(&mut buf, 1, 11, 2);
    assert_eq!(shown_screen_rows(&buf, 1), Some((3, 4)));

    buf.unscroll_n(2);

    assert_eq!(
        shown_screen_rows(&buf, 1),
        Some((3, 4)),
        "it stays where it is on the screen, like the status line"
    );
    assert_eq!(clip_of(&buf, 1), (0, 0), "it is not clipped");
    assert!(buf.image_store.get(id).is_some(), "and not freed");
}

#[test]
fn a_placement_straddling_the_windows_top_stays_on_the_screen() {
    let mut buf = with_status_line();
    let _ = put_tall(&mut buf, 1, 7, 2);
    assert_eq!(shown_screen_rows(&buf, 1), Some((-1, 0)));

    buf.unscroll_n(2);

    assert_eq!(shown_screen_rows(&buf, 1), Some((-1, 0)));
    assert_eq!(clip_of(&buf, 1), (0, 0));
}

#[test]
fn a_placement_straddling_the_top_edge_of_a_lower_region_does_not_move() {
    // A region that starts below the first row is plain SD, which moves only
    // the placements wholly inside it: this one is half above the region.
    let mut buf = written(12);
    buf.set_scroll_region(2, HEIGHT);
    let _ = put_tall(&mut buf, 1, 8, 2);
    assert_eq!(shown_screen_rows(&buf, 1), Some((0, 1)));

    buf.unscroll_n(1);

    assert_eq!(shown_screen_rows(&buf, 1), Some((0, 1)));
    assert_eq!(clip_of(&buf, 1), (0, 0));
}

/// Five lines written on a screen five rows tall: rows 0 to 4 hold them, the
/// cursor row is row 5 and the window starts at row 1, so row 0 is the only
/// row in the scrollback. The region leaves the last row out.
fn first_screenful_with_status_row() -> Buffer {
    let mut buf = written(5);
    buf.set_scroll_region(1, HEIGHT - 1);
    buf
}

#[test]
fn a_straddler_whose_screen_rows_would_start_before_row_zero_is_removed_and_its_image_freed() {
    let mut buf = first_screenful_with_status_row();
    let id = put_tall(&mut buf, 1, 0, 2);
    assert_eq!(shown_screen_rows(&buf, 1), Some((-1, 0)));

    buf.unscroll_n(1);

    assert_eq!(
        shown_screen_rows(&buf, 1),
        None,
        "keeping its screen rows would put its origin before the first numbered row"
    );
    assert!(buf.image_store.get(id).is_none(), "no placement is left");
}

#[test]
fn a_straddler_whose_shifted_origin_is_row_zero_keeps_its_screen_rows() {
    let mut buf = written(6);
    buf.set_scroll_region(1, HEIGHT - 1);
    let id = put_tall(&mut buf, 1, 1, 2);
    assert_eq!(shown_screen_rows(&buf, 1), Some((-1, 0)));

    buf.unscroll_n(1);

    assert_eq!(
        shown_screen_rows(&buf, 1),
        Some((-1, 0)),
        "the origin moves to row 0, which can be numbered"
    );
    assert_eq!(clip_of(&buf, 1), (0, 0));
    assert!(buf.image_store.get(id).is_some(), "and the image is kept");
}

#[test]
fn a_clipped_placement_below_the_region_whose_origin_would_be_before_row_zero_is_removed() {
    // Two rows of scrollback (the window starts at row 2). A four-row image
    // in the lower region is cut by three rows at the top, which leaves its
    // origin on row 0, and moves down a row with its text. The origin is then
    // above the one row it still shows, which lies below the region the
    // unscroll works in.
    let mut buf = written(6);
    buf.set_scroll_region(2, HEIGHT);
    let id = put_tall(&mut buf, 1, 3, 4);
    buf.scroll_region_up_n(3);
    buf.scroll_region_down_n(1);
    assert_eq!(clip_of(&buf, 1), (3, 0));
    assert_eq!(shown_screen_rows(&buf, 1), Some((2, 2)));
    assert_eq!(placement_row(&buf, 1), Some(1));

    buf.set_scroll_region(1, 2);
    buf.unscroll_n(2);

    assert_eq!(
        shown_screen_rows(&buf, 1),
        None,
        "keeping its screen rows would put its origin before the first numbered row"
    );
    assert!(buf.image_store.get(id).is_none(), "no placement is left");
}

/// Store a one-cell image and put a placement of it relative to the placement
/// `parent`. Returns the child's image id and instance.
fn put_child(buf: &mut Buffer, parent: PlacementInstance) -> (u64, PlacementInstance) {
    let id = next_image_id();
    buf.insert_image(image(id));
    let child = buf
        .place_relative_image(Placement {
            key: PlacementKey {
                image_id: id,
                placement_id: 0,
            },
            // Distinct from the raw instances the tests give `put_tall`.
            instance: PlacementInstance::from_raw(1000),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor: PlacementAnchor::RelativeToPlacement { parent, h: 1, v: 0 },
            size: native_size(1, 1),
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        })
        .expect("the parent is stored");
    (id, child.instance)
}

#[test]
fn a_removed_straddlers_relative_placement_goes_with_it_and_its_image_is_freed() {
    let mut buf = first_screenful_with_status_row();
    let parent_image = put_tall(&mut buf, 1, 0, 2);
    let parent = buf
        .placements()
        .iter()
        .find(|p| p.key.image_id == parent_image)
        .expect("the parent placement is recorded")
        .instance;
    let (child_image, child) = put_child(&mut buf, parent);

    buf.unscroll_n(1);

    assert_eq!(shown_screen_rows(&buf, 1), None, "the parent is removed");
    assert!(buf.placements().get(child).is_none(), "and so is the child");
    assert!(buf.image_store.get(parent_image).is_none());
    assert!(buf.image_store.get(child_image).is_none());
}

#[test]
fn a_placement_inside_the_region_is_clipped_where_it_leaves_through_the_bottom() {
    let mut buf = with_status_line();
    let _ = put_tall(&mut buf, 1, 8, 3);
    assert_eq!(shown_screen_rows(&buf, 1), Some((0, 2)));

    buf.unscroll_n(2);

    assert_eq!(
        clip_of(&buf, 1),
        (0, 1),
        "the row on the removed band is cut"
    );
    assert_eq!(
        shown_screen_rows(&buf, 1),
        Some((2, 3)),
        "the rest moved down two rows with its text"
    );
}

#[test]
fn a_placement_pushed_wholly_out_of_the_region_is_removed_and_its_image_freed() {
    let mut buf = with_status_line();
    let id = put_tall(&mut buf, 1, 10, 2);
    let kept = put_tall(&mut buf, 2, 8, 1);

    buf.unscroll_n(2);

    assert_eq!(shown_screen_rows(&buf, 1), None);
    assert!(buf.image_store.get(id).is_none(), "no placement is left");
    assert_eq!(shown_screen_rows(&buf, 2), Some((2, 2)));
    assert!(buf.image_store.get(kept).is_some());
}

#[test]
fn with_no_margins_a_placement_moves_with_the_text_and_is_never_clipped() {
    let mut buf = written(12);
    let _ = put_tall(&mut buf, 1, 9, 1);
    let _ = put_tall(&mut buf, 2, 11, 2);
    assert_eq!(shown_screen_rows(&buf, 1), Some((1, 1)));
    assert_eq!(shown_screen_rows(&buf, 2), Some((3, 4)));

    buf.unscroll_n(2);

    assert_eq!(
        shown_screen_rows(&buf, 1),
        Some((3, 3)),
        "down with its text"
    );
    assert_eq!(clip_of(&buf, 1), (0, 0));
    assert_eq!(
        shown_screen_rows(&buf, 2),
        Some((5, 6)),
        "pushed past the bottom, kept and not clipped"
    );
    assert_eq!(clip_of(&buf, 2), (0, 0));

    // Output that numbers those rows again shows the placement over them.
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.handle_lf();
    assert_eq!(
        shown_screen_rows(&buf, 2),
        Some((4, 5)),
        "its first row is back on the last screen row"
    );
}

#[test]
fn a_placement_below_the_region_keeps_its_screen_rows() {
    let mut buf = with_status_line();
    let _ = put_tall(&mut buf, 1, 12, 1);
    assert_eq!(shown_screen_rows(&buf, 1), Some((4, 4)));

    buf.unscroll_n(2);

    assert_eq!(shown_screen_rows(&buf, 1), Some((4, 4)));
    assert_eq!(clip_of(&buf, 1), (0, 0));
}

#[test]
fn a_placement_in_the_restored_rows_follows_its_text_onto_the_screen() {
    let mut buf = with_status_line();
    let _ = put_tall(&mut buf, 1, 6, 2);
    assert_eq!(shown_screen_rows(&buf, 1), Some((-2, -1)));

    buf.unscroll_n(2);

    assert_eq!(
        shown_screen_rows(&buf, 1),
        Some((0, 1)),
        "its rows come back onto the first two screen rows with their text"
    );
    assert_eq!(clip_of(&buf, 1), (0, 0));
}
