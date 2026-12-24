// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: a scroll at the bottom of a region that adjoins the scrollback saves
//! the line that scrolls off.
//!
//! On the primary screen, with the top margin on the first row and no partial
//! left/right margins, SU, LF, IND, NEL and the autowrap scroll put the lines
//! that leave the top of the region into the scrollback, whatever the bottom
//! margin is (xterm `xtermScroll`, `scroll_all_lines`). The rows below the
//! region keep their text and screen row. Every other case keeps the old
//! rotation that discards the top line.

use std::sync::Arc;

use conv2::ValueFrom;

use freminal_common::buffer_states::{
    cell_width::WidthSource,
    ftcs::MarkerKey,
    kitty_graphics::ImageUsageHint,
    modes::{declrmm::Declrmm, irm::Irm, lnm::Lnm},
    row_number::RowNumber,
    tchar::TChar,
    text_sizing::{TextScale, TextSizing},
};

use crate::{
    buffer::{
        Buffer, WrapState, images::native_size, multicell::MulticellBlock, reflow_remap::MappedCell,
    },
    image_store::{AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id},
    placement_store::{PlacementAnchor, PlacementInstance},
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

fn row_text(buf: &Buffer, index: usize) -> String {
    let text: String = buf.rows()[index]
        .cells()
        .iter()
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect();
    text.trim_end().to_owned()
}

fn all_text(buf: &Buffer) -> Vec<String> {
    (0..buf.rows().len()).map(|i| row_text(buf, i)).collect()
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

/// The text of the visible window, top to bottom.
fn window(buf: &Buffer) -> Vec<String> {
    let start = buf.rows().len() - HEIGHT;
    (start..buf.rows().len())
        .map(|i| row_text(buf, i))
        .collect()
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

/// Twelve lines written (rows 0 to 11), `STATUS` on the last screen row (row
/// 12), DECSTBM on the rows above it. The window is rows 8 to 12, the region
/// rows 8 to 11, and the cursor is at home.
fn with_status_line() -> Buffer {
    let mut buf = written(12);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.insert_text(&text("STATUS"));
    buf.set_scroll_region(1, HEIGHT - 1);
    buf
}

/// The cursor on the bottom row of the region, column 0, nothing pending.
fn at_region_bottom(buf: &mut Buffer) {
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 2));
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

fn put(buf: &mut Buffer, instance: u64, row: usize) {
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
}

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

/// Everything a restore must give back.
fn state(buf: &Buffer) -> (Vec<String>, Vec<RowJoin>, (usize, usize), String) {
    let start = buf.rows().len() - HEIGHT;
    (
        window(buf),
        buf.rows().iter().skip(start).map(|row| row.join).collect(),
        (buf.cursor.pos.x, buf.cursor_screen_y()),
        format!("{:?}", buf.wrap_state),
    )
}

// ----- the splice primitive ------------------------------------------------------

#[test]
fn inserting_below_a_region_that_reaches_the_last_row_is_a_pure_append() {
    let mut buf = written(12);
    let _ = buf.take_reflow_remap();
    let end = buf.rows.next_number();
    let len = buf.rows().len();

    buf.splice_below_region(0, Some((2, RowJoin::NewLogicalLine)));

    assert_eq!(buf.rows().len(), len + 2);
    assert_eq!(
        buf.rows.next_number(),
        end.offset(2),
        "the rows took the next numbers"
    );
    assert!(
        buf.take_reflow_remap().is_none(),
        "an append renumbers nothing, so there is nothing to remap"
    );
}

#[test]
fn inserting_above_a_row_below_the_region_records_a_remap() {
    let mut buf = with_status_line();
    let _ = buf.take_reflow_remap();
    let status = number(&buf, 12);

    buf.splice_below_region(0, Some((2, RowJoin::NewLogicalLine)));

    let remap = buf.take_reflow_remap().expect("the status row moved");
    assert_eq!(
        remap.follow_cell(status, 1),
        MappedCell::At(status.offset(2), 1)
    );
}

// ----- line feed, IND, NEL -------------------------------------------------------------

#[test]
fn line_feeds_at_the_region_bottom_put_the_top_lines_in_the_scrollback() {
    let mut buf = with_status_line();
    let _ = buf.take_reflow_remap();
    let status = number(&buf, 12);
    let scrollback = buf.rows().len() - HEIGHT;
    at_region_bottom(&mut buf);

    for i in 0..3 {
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&text(&format!("new {i}")));
    }

    assert_eq!(
        all_text(&buf),
        strings(&[
            "line 00", "line 01", "line 02", "line 03", "line 04", "line 05", "line 06", "line 07",
            "line 08", "line 09", "line 10", "line 11", "new 0", "new 1", "new 2", "STATUS",
        ]),
        "the lines that left the top of the region are in the scrollback in order"
    );
    assert_eq!(buf.rows().len() - HEIGHT, scrollback + 3);
    assert_eq!(
        window(&buf),
        strings(&["line 11", "new 0", "new 1", "new 2", "STATUS"]),
        "the status line keeps its content and its screen row"
    );
    assert_eq!(
        number(&buf, buf.rows().len() - 1),
        status.offset(3),
        "its row number grew by the rows that went to the scrollback"
    );
    assert_eq!(buf.cursor_screen_y(), HEIGHT - 2);
    let remap = buf.take_reflow_remap().expect("the status row moved");
    assert_eq!(
        remap.follow_cell(status, 4),
        MappedCell::At(status.offset(3), 4)
    );
}

#[test]
fn ind_and_nel_at_the_region_bottom_save_the_top_line_too() {
    // IND is a line feed that keeps the column; NEL is a carriage return and
    // a line feed. Both reach the buffer as `handle_lf`.
    for nel in [false, true] {
        let mut buf = with_status_line();
        at_region_bottom(&mut buf);
        buf.set_cursor_pos(Some(4), Some(HEIGHT - 2));

        if nel {
            buf.handle_cr();
        }
        buf.handle_lf();

        assert_eq!(
            window(&buf),
            strings(&["line 09", "line 10", "line 11", "", "STATUS"]),
            "line 08 went to the scrollback (nel: {nel})"
        );
        assert_eq!(row_text(&buf, 8), "line 08");
        assert_eq!(buf.cursor.pos.x, if nel { 0 } else { 4 });
        assert_eq!(buf.cursor_screen_y(), HEIGHT - 2);
    }
}

#[test]
fn a_line_feed_at_the_region_bottom_keeps_lnm_semantics() {
    let mut buf = with_status_line();
    buf.lnm_enabled = Lnm::NewLine;
    buf.set_cursor_pos(Some(4), Some(HEIGHT - 2));

    buf.handle_lf();

    assert_eq!(buf.cursor.pos.x, 0, "LNM adds the carriage return");
    assert_eq!(
        window(&buf),
        strings(&["line 09", "line 10", "line 11", "", "STATUS"])
    );
}

#[test]
fn a_line_feed_with_full_width_declrmm_margins_still_saves_the_line() {
    let mut buf = with_status_line();
    buf.declrmm_enabled = Declrmm::Enabled;
    buf.scroll_region_left = 0;
    buf.scroll_region_right = WIDTH - 1;
    at_region_bottom(&mut buf);

    buf.handle_lf();

    assert_eq!(
        window(&buf),
        strings(&["line 09", "line 10", "line 11", "", "STATUS"])
    );
    assert_eq!(row_text(&buf, 8), "line 08");
}

#[test]
fn a_line_feed_outside_the_margins_does_not_scroll() {
    let mut buf = with_status_line();
    buf.declrmm_enabled = Declrmm::Enabled;
    buf.scroll_region_left = 2;
    buf.scroll_region_right = 6;
    at_region_bottom(&mut buf);
    buf.cursor.pos.x = 0;
    let before = all_text(&buf);

    buf.handle_lf();

    assert_eq!(all_text(&buf), before, "nothing scrolled and nothing saved");
    assert_eq!(buf.cursor_screen_y(), HEIGHT - 2);
}

// ----- autowrap ------------------------------------------------------------------------

#[test]
fn an_autowrap_at_the_region_bottom_saves_the_top_line_and_joins_the_halves() {
    let mut buf = with_status_line();
    let _ = buf.take_reflow_remap();
    let status = number(&buf, 12);
    at_region_bottom(&mut buf);

    buf.insert_text(&text("abcdefghijKLM"));

    assert_eq!(
        window(&buf),
        strings(&["line 09", "line 10", "abcdefghij", "KLM", "STATUS"]),
        "line 08 went to the scrollback and the status line stayed"
    );
    assert_eq!(buf.rows()[12].join, RowJoin::ContinueLogicalLine);
    assert_eq!(buf.rows()[13].join, RowJoin::NewLogicalLine);
    assert_eq!(number(&buf, 13), status.offset(1));
    assert_eq!((buf.cursor.pos.x, buf.cursor_screen_y()), (3, HEIGHT - 2));
}

#[test]
fn a_wrapped_line_split_by_the_region_scroll_keeps_both_halves_joined() {
    let mut buf = with_status_line();
    at_region_bottom(&mut buf);

    buf.insert_text(&text("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNO"));

    assert_eq!(
        window(&buf),
        strings(&["klmnopqrst", "uvwxyzABCD", "EFGHIJKLMN", "O", "STATUS"])
    );
    let start = buf.rows().len() - HEIGHT;
    assert_eq!(
        row_text(&buf, start - 1),
        "abcdefghij",
        "the first half is the newest scrollback line"
    );
    for index in start..start + 4 {
        assert_eq!(
            buf.rows()[index].join,
            RowJoin::ContinueLogicalLine,
            "row {index} continues the line above it"
        );
    }
    assert_eq!(buf.rows()[start + 4].join, RowJoin::NewLogicalLine);
}

// ----- SU ------------------------------------------------------------------------------

#[test]
fn su_on_a_full_screen_region_saves_the_top_lines() {
    let mut buf = written(12);
    buf.set_cursor_pos(Some(WIDTH - 1), Some(2));
    buf.wrap_state = WrapState::Pending;
    let _ = buf.take_reflow_remap();
    let scrollback = buf.rows().len() - HEIGHT;

    buf.scroll_region_up_n(2);

    assert_eq!(
        window(&buf),
        strings(&["line 10", "line 11", "", "", ""]),
        "the screen scrolled by two"
    );
    assert_eq!(row_text(&buf, 8), "line 08");
    assert_eq!(row_text(&buf, 9), "line 09");
    assert_eq!(
        buf.rows().len() - HEIGHT,
        scrollback + 2,
        "the two top lines are scrollback now"
    );
    assert_eq!((buf.cursor.pos.x, buf.cursor_screen_y()), (WIDTH - 1, 2));
    assert_eq!(buf.wrap_state, WrapState::Pending);
    assert!(buf.take_reflow_remap().is_none(), "a pure append");
}

#[test]
fn su_in_a_region_above_a_status_line_saves_the_region_top_lines() {
    let mut buf = with_status_line();
    let _ = buf.take_reflow_remap();
    let status = number(&buf, 12);
    buf.set_cursor_pos(Some(3), Some(1));

    buf.scroll_region_up_n(2);

    assert_eq!(
        window(&buf),
        strings(&["line 10", "line 11", "", "", "STATUS"])
    );
    assert_eq!(row_text(&buf, 8), "line 08");
    assert_eq!(row_text(&buf, 9), "line 09");
    assert_eq!(number(&buf, buf.rows().len() - 1), status.offset(2));
    assert_eq!(buf.cursor_screen_y(), 1);
    let remap = buf.take_reflow_remap().expect("the status row moved");
    assert_eq!(
        remap.follow_cell(status, 0),
        MappedCell::At(status.offset(2), 0)
    );
}

#[test]
fn su_then_unscroll_restores_the_screen() {
    for with_status in [false, true] {
        let mut buf = if with_status {
            with_status_line()
        } else {
            written(12)
        };
        buf.set_cursor_pos(Some(WIDTH - 1), Some(1));
        buf.wrap_state = WrapState::Pending;
        let before = state(&buf);
        let len = buf.rows().len();

        buf.scroll_region_up_n(3);
        assert_ne!(state(&buf).0, before.0);
        buf.unscroll_n(3);

        assert_eq!(state(&buf), before, "status line: {with_status}");
        assert_eq!(buf.rows().len(), len);
    }
}

#[test]
fn the_scrollback_limit_holds_under_su_and_line_feeds() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(6);
    for i in 0..10 {
        line(&mut buf, &format!("line {i:02}"));
    }
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.insert_text(&text("STATUS"));
    buf.set_scroll_region(1, HEIGHT - 1);
    let base = buf.row_base();

    for _ in 0..4 {
        buf.scroll_region_up_n(2);
        at_region_bottom(&mut buf);
        buf.handle_lf();
    }

    assert!(
        buf.rows().len() <= HEIGHT + 6,
        "the scrollback never grows past its limit"
    );
    assert_eq!(buf.rows().len(), HEIGHT + 6);
    assert!(buf.row_base() > base, "the oldest rows were evicted");
    assert_eq!(row_text(&buf, buf.rows().len() - 1), "STATUS");
    assert_eq!(buf.cursor_screen_y(), HEIGHT - 2);
}

#[test]
fn the_scrollback_limit_holds_under_autowrap_scrolls() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(6);
    for i in 0..10 {
        line(&mut buf, &format!("line {i:02}"));
    }
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.insert_text(&text("STATUS"));
    buf.set_scroll_region(1, HEIGHT - 1);
    at_region_bottom(&mut buf);
    let base = buf.row_base();

    // Eight rows of text written on the region's bottom row: every row after
    // the first wraps, and every wrap scrolls the region and saves its top.
    buf.insert_text(&text(&"x".repeat(WIDTH * 8)));

    assert_eq!(
        buf.rows().len(),
        HEIGHT + 6,
        "the scrollback never grows past its limit"
    );
    assert!(buf.row_base() > base, "the oldest rows were evicted");
    assert_eq!(row_text(&buf, buf.rows().len() - 1), "STATUS");
    assert_eq!(buf.cursor_screen_y(), HEIGHT - 2);
}

#[test]
fn ri_sd_il_and_dl_at_the_top_of_a_scrollback_region_save_nothing() {
    for name in ["RI", "SD", "IL", "DL"] {
        let mut buf = with_status_line();
        buf.set_cursor_pos(Some(0), Some(0));
        let window = buf.rows().len() - HEIGHT;
        let scrollback_before = all_text(&buf)[..window].to_vec();
        let len = buf.rows().len();

        match name {
            "RI" => buf.handle_ri(),
            "SD" => buf.scroll_region_down_n(1),
            "IL" => buf.insert_lines(1),
            _ => buf.delete_lines(1),
        }

        assert_eq!(buf.rows().len(), len, "{name} adds no row");
        assert_eq!(
            all_text(&buf)[..window],
            scrollback_before,
            "{name} leaves the scrollback exactly as it was"
        );
        assert_eq!(
            row_text(&buf, buf.rows().len() - 1),
            "STATUS",
            "{name} leaves the row below the region"
        );
    }
}

#[test]
fn a_full_screen_su_keeps_the_rows_cached_merge_and_epochs() {
    // Every row says the same thing, so a scroll leaves the content at most
    // window positions as it was, and the epochs must say so.
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    for _ in 0..12 {
        line(&mut buf, "same row");
    }
    let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
    let before = buf.visible_row_epochs(0, 0);
    assert!(buf.merge_cache.is_some(), "setup: a merge is cached");

    buf.scroll_region_up_n(1);
    assert!(
        buf.merge_cache.is_some(),
        "a scroll that only appends rows keeps the cached merge"
    );
    let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
    let after = buf.visible_row_epochs(0, 0);

    // Positions 0 to 2 hold "same row" before and after; position 3 held it
    // and now holds the blank cursor row; position 4 is blank in both.
    assert_eq!(after[..3], before[..3], "unchanged rows keep their epochs");
    assert_ne!(
        after[3], before[3],
        "the row whose text changed is restamped"
    );
    assert_eq!(
        after[4], before[4],
        "a blank row that stayed blank keeps it"
    );
}

#[test]
fn a_region_scroll_that_moves_rows_under_their_numbers_drops_the_cached_merge() {
    let mut buf = with_status_line();
    let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
    assert!(buf.merge_cache.is_some(), "setup: a merge is cached");

    at_region_bottom(&mut buf);
    buf.handle_lf();

    assert!(
        buf.merge_cache.is_none(),
        "the status row moved under its number"
    );
}

// ----- a fresh buffer holds fewer rows than the screen is tall ------------------------

/// A buffer that has only the rows it was written on, a region above the last
/// row, and `first` on the region's top line.
fn fresh_with_region() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    buf.insert_text(&text("first"));
    buf.set_scroll_region(1, HEIGHT - 1);
    assert!(buf.rows().len() < HEIGHT, "setup: the screen is not full");
    at_region_bottom(&mut buf);
    buf
}

#[test]
fn a_line_feed_in_a_fresh_buffer_saves_the_region_top_line() {
    let mut buf = fresh_with_region();

    buf.handle_lf();

    assert_eq!(row_text(&buf, 0), "first");
    assert_eq!(buf.rows().len(), HEIGHT + 1);
    assert_eq!(window(&buf), strings(&["", "", "", "", ""]));
    assert_eq!(buf.cursor_screen_y(), HEIGHT - 2);
}

#[test]
fn su_in_a_fresh_buffer_saves_the_region_top_line() {
    let mut buf = fresh_with_region();

    buf.scroll_region_up_n(1);

    assert_eq!(row_text(&buf, 0), "first");
    assert_eq!(buf.rows().len(), HEIGHT + 1);
    assert_eq!(window(&buf), strings(&["", "", "", "", ""]));
    assert_eq!(buf.cursor_screen_y(), HEIGHT - 2);
}

#[test]
fn an_autowrap_in_a_fresh_buffer_lands_on_the_region_bottom_row() {
    let mut buf = fresh_with_region();

    buf.insert_text(&text("abcdefghijKLM"));

    assert_eq!(row_text(&buf, 0), "first", "the top line was saved");
    assert_eq!(
        window(&buf),
        strings(&["", "", "abcdefghij", "KLM", ""]),
        "the wrap landed on the region's bottom row, not below the region"
    );
    assert_eq!(buf.cursor_screen_y(), HEIGHT - 2);
}

// ----- the cases that keep the old rotation ------------------------------------------------

/// Write the region's bottom row, scroll, and report the window and the row
/// count: the rotation discards the top line, so nothing is pushed.
fn rotated(mut buf: Buffer, scroll: impl Fn(&mut Buffer)) -> (Vec<String>, usize) {
    let len = buf.rows().len();
    scroll(&mut buf);
    assert_eq!(buf.rows().len(), len, "no row was added");
    (window(&buf), len)
}

#[test]
fn a_region_below_the_first_row_still_discards_the_top_line() {
    let prepare = || {
        let mut buf = written(12);
        buf.set_scroll_region(2, HEIGHT - 1);
        buf.set_cursor_pos(Some(0), Some(HEIGHT - 2));
        buf
    };

    let (lf, _) = rotated(prepare(), Buffer::handle_lf);
    assert_eq!(lf, strings(&["line 08", "line 10", "line 11", "", ""]));

    let (su, _) = rotated(prepare(), |buf| buf.scroll_region_up_n(1));
    assert_eq!(su, strings(&["line 08", "line 10", "line 11", "", ""]));

    let (wrap, _) = rotated(prepare(), |buf| buf.insert_text(&text("abcdefghijK")));
    assert_eq!(
        wrap,
        strings(&["line 08", "line 10", "abcdefghij", "K", ""])
    );
}

#[test]
fn partial_left_right_margins_still_discard_the_top_line() {
    let prepare = || {
        let mut buf = written(12);
        buf.declrmm_enabled = Declrmm::Enabled;
        buf.scroll_region_left = 2;
        buf.scroll_region_right = 6;
        buf.set_cursor_pos(Some(3), Some(HEIGHT - 1));
        buf
    };

    let len = prepare().rows().len();
    let mut su = prepare();
    su.scroll_region_up_n(2);
    assert_eq!(su.rows().len(), len, "the scroll moved no row into history");

    let mut lf = prepare();
    lf.handle_lf();
    assert_eq!(lf.rows().len(), len);
}

#[test]
fn the_alternate_screen_keeps_no_scrollback() {
    let mut buf = written(12);
    buf.enter_fresh_alternate();
    for i in 0..HEIGHT {
        buf.set_cursor_pos(Some(0), Some(i));
        buf.insert_text(&text(&format!("alt {i}")));
    }
    buf.set_scroll_region(1, HEIGHT - 1);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 2));
    buf.handle_lf();
    buf.scroll_region_up_n(1);

    let rows: Vec<String> = (0..buf.rows().len()).map(|i| row_text(&buf, i)).collect();
    assert_eq!(rows.len(), HEIGHT, "the alternate screen is a fixed grid");
    assert_eq!(
        rows[0], "alt 2",
        "two lines scrolled off the top and were dropped"
    );
    assert_eq!(rows[HEIGHT - 1], "alt 4", "the row below the region stayed");
}

// ----- row numbers -----------------------------------------------------------------------

#[test]
fn marks_blocks_and_placements_stay_on_their_text() {
    let mut buf = with_status_line();
    let (top, mid, status) = (number(&buf, 8), number(&buf, 10), number(&buf, 12));
    for at in [top, mid, status] {
        buf.prompt_rows.push(at);
    }
    let key = MarkerKey::freminal("block");
    buf.set_cursor_pos(Some(0), Some(0));
    let _ = buf.start_command_block(None, key);
    let _ = buf.command_blocks.update(0, |block| {
        block.prompt_start_row = top;
        block.end_row = Some(status);
    });
    put(&mut buf, 1, 8);
    put(&mut buf, 2, 12);
    at_region_bottom(&mut buf);

    buf.handle_lf();
    buf.handle_lf();

    assert_eq!(
        buf.prompt_rows(),
        [top, mid, status.offset(2)],
        "marks stay on their text: the top line is scrollback now, the status line moved"
    );
    let block = buf.command_blocks().front().expect("the block is kept");
    assert_eq!(block.prompt_start_row, top);
    assert_eq!(block.end_row, Some(status.offset(2)));
    assert_eq!(
        placement_row(&buf, 1),
        None,
        "the placement on the top line left through the region top and is deleted"
    );
    assert_eq!(placement_row(&buf, 2), Some(14));
}

#[test]
fn a_tall_block_crossing_the_region_bottom_edge_is_erased() {
    // The block is drawn before the region is set, so it lies across the
    // region's bottom edge, on the last region row and the status row.
    let mut buf = written(12);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 2));
    put_tall_block(&mut buf);
    assert_eq!(tall_block_cells(&buf), 4);
    buf.set_scroll_region(1, HEIGHT - 1);
    at_region_bottom(&mut buf);

    buf.handle_lf();

    assert_eq!(
        tall_block_cells(&buf),
        0,
        "the status line must not keep half a block"
    );
}

#[test]
fn a_tall_block_in_the_top_lines_goes_to_the_scrollback_whole() {
    let mut buf = with_status_line();
    buf.set_cursor_pos(Some(0), Some(0));
    put_tall_block(&mut buf);
    assert_eq!(tall_block_cells(&buf), 4);
    at_region_bottom(&mut buf);

    buf.scroll_region_up_n(2);

    assert_eq!(
        tall_block_cells(&buf),
        4,
        "both rows of the block are in the scrollback"
    );
}

// ----- placements follow the screen --------------------------------------------------------

/// Record a kitty placement `rows` cells tall with its origin on row index `row`.
fn put_tall(buf: &mut Buffer, instance: u64, row: usize, rows: usize) {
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
}

/// The first and last screen rows a placement still shows (negative when they
/// are in the scrollback), and the rows cut from its top and bottom.
fn shown_screen_rows(buf: &Buffer, instance: u64) -> ((i64, i64), (u32, u32)) {
    let placement = buf
        .placements()
        .get(PlacementInstance::from_raw(instance))
        .expect("the placement is there");
    let PlacementAnchor::Absolute { origin_row, .. } = placement.anchor else {
        panic!("expected an absolute anchor");
    };
    let window = buf.rows.number_of(buf.rows().len() - HEIGHT);
    let origin = i64::value_from(origin_row.get()).expect("a small row number")
        - i64::value_from(window.get()).expect("a small row number");
    let first = origin + i64::from(placement.clip.top);
    let last = origin + i64::from(placement.size.rows) - 1 - i64::from(placement.clip.bottom);
    ((first, last), (placement.clip.top, placement.clip.bottom))
}

#[test]
fn a_placement_across_the_region_bottom_keeps_its_screen_rows_through_a_save() {
    // The image's first row is the region's last row and its second is the
    // status row.
    let mut lf = with_status_line();
    put_tall(&mut lf, 1, 11, 2);
    assert_eq!(shown_screen_rows(&lf, 1), ((3, 4), (0, 0)));
    at_region_bottom(&mut lf);
    lf.handle_lf();
    assert_eq!(shown_screen_rows(&lf, 1), ((3, 4), (0, 0)), "line feed");

    let mut su = with_status_line();
    put_tall(&mut su, 1, 11, 2);
    su.scroll_region_up_n(2);
    assert_eq!(shown_screen_rows(&su, 1), ((3, 4), (0, 0)), "SU 2");
}

#[test]
fn a_placement_across_the_windows_top_keeps_its_screen_rows_through_a_save() {
    let mut buf = with_status_line();
    put_tall(&mut buf, 1, 7, 2);
    assert_eq!(shown_screen_rows(&buf, 1), ((-1, 0), (0, 0)));

    at_region_bottom(&mut buf);
    buf.handle_lf();

    assert_eq!(shown_screen_rows(&buf, 1), ((-1, 0), (0, 0)));
}

#[test]
fn a_placement_inside_the_region_is_clipped_as_its_rows_leave_through_the_top() {
    let mut buf = with_status_line();
    put_tall(&mut buf, 1, 8, 2);
    assert_eq!(shown_screen_rows(&buf, 1), ((0, 1), (0, 0)));

    at_region_bottom(&mut buf);
    buf.handle_lf();

    assert_eq!(
        placement_row(&buf, 1),
        Some(8),
        "its rows keep their numbers"
    );
    assert_eq!(
        shown_screen_rows(&buf, 1),
        ((0, 0), (1, 0)),
        "the row that left is cut and the other moved up with its text"
    );
    assert_eq!(
        row_text(&buf, 8),
        "line 08",
        "the cut row's text is scrollback"
    );
}

#[test]
fn a_placement_inside_the_region_is_deleted_once_all_its_rows_left() {
    let mut buf = with_status_line();
    let id = next_image_id();
    buf.insert_image(image(id));
    buf.place_image_at(
        id,
        8,
        0,
        native_size(1, 2),
        ImageProtocol::Kitty,
        None,
        None,
        0,
        None,
        1,
        None,
    );

    at_region_bottom(&mut buf);
    buf.handle_lf();
    assert!(buf.image_store.get(id).is_some(), "a row is left");
    buf.handle_lf();

    assert_eq!(placement_row(&buf, 1), None);
    assert!(buf.image_store.get(id).is_none(), "no placement is left");
    assert_eq!(row_text(&buf, 8), "line 08");
    assert_eq!(
        row_text(&buf, 9),
        "line 09",
        "the text is in the scrollback"
    );
}

#[test]
fn su_clips_and_deletes_a_placement_inside_the_region_the_same_way() {
    let mut one = with_status_line();
    put_tall(&mut one, 1, 8, 2);
    one.scroll_region_up_n(1);
    assert_eq!(shown_screen_rows(&one, 1), ((0, 0), (1, 0)));

    let mut two = with_status_line();
    put_tall(&mut two, 1, 8, 2);
    two.scroll_region_up_n(2);
    assert_eq!(placement_row(&two, 1), None);
    assert_eq!(row_text(&two, 8), "line 08");
    assert_eq!(row_text(&two, 9), "line 09");
}

#[test]
fn a_full_screen_save_leaves_a_placement_whole_on_its_text() {
    // No margins: the region is the whole screen, so this is a pure append and
    // every placement follows its text into the scrollback.
    let mut buf = written(12);
    put_tall(&mut buf, 1, 8, 2);
    assert_eq!(shown_screen_rows(&buf, 1), ((0, 1), (0, 0)));

    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.handle_lf();

    assert_eq!(shown_screen_rows(&buf, 1), ((-1, 0), (0, 0)));
}

#[test]
fn a_placement_below_the_region_keeps_its_screen_rows_through_a_save() {
    let mut buf = with_status_line();
    put_tall(&mut buf, 1, 12, 1);

    at_region_bottom(&mut buf);
    buf.handle_lf();
    buf.handle_lf();

    assert_eq!(shown_screen_rows(&buf, 1), ((4, 4), (0, 0)));
}
