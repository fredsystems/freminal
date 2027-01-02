// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A line move that tears a block reaching into the scrollback erases it
//! whole.
//!
//! A text sizing block more than one row tall can straddle the top of the
//! window, its top rows in the scrollback and its lower rows on the screen. A
//! scroll, a reverse index, an insert or delete of lines, or an unscroll that
//! cuts such a block in two must not leave the scrollback rows behind as a
//! stub of it: the block goes on every row it covers, compressed rows
//! included, and a block the move does not reach is left alone. ED 3 parts the
//! scrollback from the screen in the same place, so it is held to the same rule.

use freminal_common::{
    buffer_states::{
        cell_width::WidthSource,
        cursor::StateColors,
        format_tag::FormatTag,
        modes::{declrmm::Declrmm, irm::Irm},
        tchar::TChar,
        text_sizing::TextSizing,
    },
    colors::TerminalColor,
};

use super::{
    super::Buffer,
    MulticellBlock,
    tests::{block, scaled},
};

pub(super) const WIDTH: usize = 20;
pub(super) const HEIGHT: usize = 4;
/// Plain lines written before the block, so the scrollback is deep enough for
/// the idle compression to take rows out of it.
pub(super) const PREFIX_LINES: usize = 12;

pub(super) fn line_feed(buf: &mut Buffer) {
    buf.handle_lf();
    buf.handle_cr();
}

/// The buffer rows that hold a cell of a block.
pub(super) fn block_rows(buf: &Buffer) -> Vec<usize> {
    buf.rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.cells().iter().any(|cell| cell.multicell().is_some()))
        .map(|(index, _)| index)
        .collect()
}

/// A primary screen with a deep scrollback of plain lines.
pub(super) fn prefixed_buffer() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    for _ in 0..PREFIX_LINES {
        buf.insert_text(&[TChar::Ascii(b'p')]);
        line_feed(&mut buf);
    }
    buf
}

/// Write `block_text` at the bottom row of `buf` and scroll it by line feeds
/// until exactly `in_scrollback` of the block's rows are in the scrollback.
/// Returns the buffer row of the block's top.
pub(super) fn straddle(
    buf: &mut Buffer,
    sizing: TextSizing,
    block_text: &MulticellBlock,
    in_scrollback: usize,
) -> usize {
    buf.insert_multicells(sizing, std::slice::from_ref(block_text), Irm::Replace);
    let rows = block_rows(buf);
    let top = rows[0];
    for _ in 0..HEIGHT * 4 {
        if buf.visible_window_start(0) >= top + in_scrollback {
            break;
        }
        line_feed(buf);
    }
    assert_eq!(
        buf.visible_window_start(0),
        top + in_scrollback,
        "setup: the block straddles the top of the window"
    );
    assert_eq!(block_rows(buf), rows, "setup: the block is whole");
    top
}

pub(super) fn straddling(
    sizing: TextSizing,
    block_text: &MulticellBlock,
    in_scrollback: usize,
) -> (Buffer, usize) {
    let mut buf = prefixed_buffer();
    let top = straddle(&mut buf, sizing, block_text, in_scrollback);
    (buf, top)
}

/// A two row block with `in_scrollback` rows above the window.
pub(super) fn straddling_pair() -> (Buffer, usize) {
    straddling(scaled(2), &block(b'b', 1), 1)
}

#[test]
fn sd_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, _) = straddling_pair();

    buf.scroll_region_down_n(1);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn ri_at_the_top_margin_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, _) = straddling_pair();
    buf.set_cursor_pos(Some(0), Some(0));

    buf.handle_ri();

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn il_at_the_top_row_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, _) = straddling_pair();
    buf.set_cursor_pos(Some(0), Some(0));

    buf.insert_lines(1);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn dl_at_the_top_row_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, _) = straddling_pair();
    buf.set_cursor_pos(Some(0), Some(0));

    buf.delete_lines(1);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn unscroll_under_partial_margins_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, _) = straddling_pair();
    buf.set_declrmm(Declrmm::Enabled);
    // The left margin falls inside the block's two columns.
    buf.set_left_right_margins(2, 11);

    buf.unscroll_n(1);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn su_in_a_region_below_the_first_row_erases_a_block_reaching_from_the_scrollback() {
    // Three rows: one in the scrollback, the first screen row above the
    // region, and the region's top row.
    let (mut buf, _) = straddling(scaled(3), &block(b'b', 1), 1);
    buf.set_scroll_region(2, 4);

    buf.scroll_region_up_n(1);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn saving_a_line_above_a_block_erases_it_whole_when_the_rows_put_in_would_cut_it() {
    // One row in the scrollback and the first three screen rows. A region of
    // the first two screen rows saves its top line into the scrollback by
    // putting a row in below it, where the block continues.
    let (mut buf, _) = straddling(scaled(4), &block(b'b', 1), 1);
    buf.set_scroll_region(1, 2);
    buf.set_cursor_pos(Some(0), Some(1));

    buf.handle_lf();

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn a_tear_erases_the_scrollback_rows_of_a_block_even_when_they_are_compressed() {
    let (mut buf, top) = straddling_pair();
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
    assert!(
        buf.rows[top].is_evicted(),
        "setup: the block's scrollback row is compressed"
    );

    buf.scroll_region_down_n(1);

    assert!(
        !buf.rows[top].is_evicted(),
        "the row was decompressed to be erased"
    );
    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn a_tear_erases_what_is_left_of_a_block_whose_top_row_was_evicted() {
    // Three rows with room for one row of scrollback: the top row is evicted,
    // one row is left in the scrollback and one is on the screen.
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1);
    for _ in 0..PREFIX_LINES {
        buf.insert_text(&[TChar::Ascii(b'p')]);
        line_feed(&mut buf);
    }
    buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);
    for _ in 0..HEIGHT * 4 {
        if block_rows(&buf).len() == 2 {
            break;
        }
        line_feed(&mut buf);
    }
    assert_eq!(buf.visible_window_start(0), 1, "setup: one row of history");
    assert_eq!(
        block_rows(&buf),
        vec![0, 1],
        "setup: the block's top row is gone"
    );

    buf.scroll_region_down_n(1);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn a_torn_block_no_longer_holds_its_cluster() {
    let text = "block\u{0301}\u{0302}\u{0303}\u{0304}\u{0305}\u{0306}\u{0307}\u{0308}";
    let mut buf = prefixed_buffer();
    let value = TChar::from_multicell_text(text, buf.clusters_mut())
        .expect("setup: the block text fits the table");
    assert!(matches!(value, TChar::Cluster(_)), "setup: a cluster");
    let cluster_block = MulticellBlock {
        text: value,
        width: 2,
        source: WidthSource::Explicit,
    };
    straddle(&mut buf, scaled(2), &cluster_block, 1);
    assert_eq!(
        buf.reclaim_clusters(&[]).freed,
        0,
        "setup: the block holds it"
    );

    buf.scroll_region_down_n(1);
    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    assert_eq!(outcome.freed, 1, "nothing holds the cluster any more");
}

#[test]
fn a_block_the_move_does_not_reach_keeps_its_scrollback_rows() {
    let (mut buf, top) = straddling_pair();
    buf.set_declrmm(Declrmm::Enabled);
    // The margins are columns 6 to 12, clear of the block's columns 0 and 1,
    // so the scroll moves cells that are not the block's.
    buf.set_left_right_margins(7, 13);

    buf.scroll_region_down_n(1);

    assert_eq!(block_rows(&buf), vec![top, top + 1]);
}

#[test]
fn a_tear_is_unchanged_on_the_alternate_screen() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.switch_to_alternate_cleared();
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    assert_eq!(block_rows(&buf), vec![2, 3], "setup: on the bottom rows");

    // The bottom row leaves, so the block is torn.
    buf.scroll_region_down_n(1);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn a_view_scrolled_back_over_the_erased_scrollback_rows_reports_dirty() {
    let (mut buf, _) = straddling_pair();
    for row in &mut buf.rows {
        row.dirty = false;
    }
    buf.merge_cache = None;
    // A view scrolled back by the screen height shows only scrollback rows,
    // among them the block's top row.
    assert!(!buf.any_visible_dirty(HEIGHT), "setup: the view is clean");

    buf.scroll_region_down_n(1);

    assert!(buf.any_visible_dirty(HEIGHT));
}

#[test]
fn a_tear_erases_every_compressed_row_of_a_block_with_two_rows_in_the_scrollback() {
    // Four rows: two in the scrollback and two on the screen.
    let (mut buf, top) = straddling(scaled(4), &block(b'b', 1), 2);
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
    assert!(
        buf.rows[top].is_evicted() && buf.rows[top + 1].is_evicted(),
        "setup: both scrollback rows of the block are compressed"
    );

    buf.scroll_region_down_n(1);

    assert!(
        !buf.rows[top].is_evicted() && !buf.rows[top + 1].is_evicted(),
        "the packed rows were decompressed to be erased"
    );
    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn lf_at_the_bottom_of_a_region_below_the_first_row_erases_a_block_reaching_from_the_scrollback() {
    // Three rows: one in the scrollback, the first screen row above the
    // region, and the region's top row.
    let (mut buf, _) = straddling(scaled(3), &block(b'b', 1), 1);
    buf.set_scroll_region(2, 4);
    buf.set_cursor_pos(Some(0), Some(3));

    buf.handle_lf();

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn an_autowrap_scroll_at_a_region_bottom_erases_a_block_reaching_from_the_scrollback() {
    let (mut buf, _) = straddling(scaled(3), &block(b'b', 1), 1);
    buf.set_scroll_region(2, 4);
    // The first character fills the last column of the region's bottom row
    // and the second wraps, which scrolls the region.
    buf.set_cursor_pos(Some(WIDTH - 1), Some(3));

    buf.insert_text(&[TChar::Ascii(b'x'), TChar::Ascii(b'y')]);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn sd_in_a_region_ending_above_the_last_row_erases_a_block_straddling_the_window_top() {
    let (mut buf, _) = straddling_pair();
    buf.set_scroll_region(1, 3);

    buf.scroll_region_down_n(1);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

/// The block cells on screen, as `(screen row, column, row within the block)`.
fn screen_block_cells(buf: &Buffer) -> Vec<(usize, usize, u8)> {
    let mut found = Vec::new();
    for screen_row in 0..buf.height {
        let Some(index) = buf.screen_row_index(screen_row) else {
            continue;
        };
        for (col, cell) in buf.rows[index].cells().iter().enumerate() {
            if let Some(geometry) = cell.multicell() {
                found.push((screen_row, col, geometry.dy()));
            }
        }
    }
    found
}

#[test]
fn su_moves_the_top_row_left_of_a_block_whose_lower_row_decaln_overwrote() {
    let mut buf = Buffer::new(10, 5).with_scrollback_limit(10);
    buf.set_cursor_pos(Some(0), Some(3));
    buf.insert_multicells(scaled(2), &[block(b'x', 1)], Irm::Replace);
    buf.set_cursor_pos(Some(0), Some(4));
    for _ in 0..4 {
        buf.handle_lf();
    }
    buf.screen_alignment_test();
    buf.unscroll_n(1);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_lines(2);
    buf.set_scroll_region(2, 3);
    assert_eq!(
        screen_block_cells(&buf),
        [(2, 0, 0), (2, 1, 0)],
        "setup: only the top row of the block, on the region's bottom row"
    );

    buf.scroll_region_up_n(1);

    assert_eq!(screen_block_cells(&buf), [(1, 0, 0), (1, 1, 0)]);
}

#[test]
fn su_erases_a_whole_block_crossing_the_bottom_edge_of_the_region() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    buf.set_scroll_region(2, 3);
    assert_eq!(
        screen_block_cells(&buf),
        [(2, 0, 0), (2, 1, 0), (3, 0, 1), (3, 1, 1)],
        "setup: the block reaches one row below the region"
    );

    buf.scroll_region_up_n(1);

    assert_eq!(screen_block_cells(&buf), []);
}

/// Assert that ED 3 left a screen with no scrollback and no cell of a block.
fn assert_ed_3_left_no_block(buf: &Buffer) {
    assert_eq!(buf.visible_window_start(0), 0, "no scrollback is left");
    assert_eq!(buf.rows.len(), HEIGHT, "the screen rows are kept");
    assert_eq!(block_rows(buf), Vec::<usize>::new());
}

#[test]
fn ed_3_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, _) = straddling_pair();

    buf.erase_scrollback();

    assert_ed_3_left_no_block(&buf);
}

#[test]
fn ed_3_erases_a_block_with_two_rows_in_the_scrollback() {
    let (mut buf, _) = straddling(scaled(4), &block(b'b', 1), 2);

    buf.erase_scrollback();

    assert_ed_3_left_no_block(&buf);
}

#[test]
fn ed_3_erases_a_block_with_one_row_in_the_scrollback_and_several_on_screen() {
    let (mut buf, _) = straddling(scaled(4), &block(b'b', 1), 1);

    buf.erase_scrollback();

    assert_ed_3_left_no_block(&buf);
}

#[test]
fn ed_3_erases_a_block_whose_scrollback_rows_are_compressed() {
    let (mut buf, top) = straddling(scaled(4), &block(b'b', 1), 2);
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
    assert!(
        buf.rows[top].is_evicted() && buf.rows[top + 1].is_evicted(),
        "setup: both scrollback rows of the block are compressed"
    );

    buf.erase_scrollback();

    assert_ed_3_left_no_block(&buf);
    assert!(buf.blocks.is_empty(), "no compressed history is left");
}

#[test]
fn ed_3_erases_two_side_by_side_blocks_over_compressed_history() {
    let mut buf = prefixed_buffer();
    buf.insert_multicells(scaled(2), &[block(b'a', 1), block(b'b', 1)], Irm::Replace);
    let top = block_rows(&buf)[0];
    for _ in 0..HEIGHT * 4 {
        if buf.visible_window_start(0) > top {
            break;
        }
        line_feed(&mut buf);
    }
    assert_eq!(
        buf.visible_window_start(0),
        top + 1,
        "setup: both blocks straddle the top of the window"
    );
    assert_eq!(
        screen_block_cells(&buf),
        [(0, 0, 1), (0, 1, 1), (0, 2, 1), (0, 3, 1)],
        "setup: two blocks side by side"
    );
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
    assert!(
        buf.rows[top].is_evicted(),
        "setup: the blocks' scrollback row is compressed"
    );

    buf.erase_scrollback();

    assert_ed_3_left_no_block(&buf);
}

/// A compressed row can be left inside the window, as defence in depth, so
/// the window is widened over one here, as no resize does.
#[test]
fn ed_3_erases_a_block_whose_first_screen_row_is_compressed() {
    let (mut buf, top) = straddling_pair();
    // Both rows of the block leave the screen and are compressed, then the
    // window reaches back over the lower one.
    line_feed(&mut buf);
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
    buf.height += 1;
    let seam = buf.visible_window_start(0);
    assert_eq!(seam, top + 1, "setup: the block straddles the window top");
    assert!(
        buf.rows[top].is_evicted() && buf.rows[seam].is_evicted(),
        "setup: both rows of the block are compressed"
    );

    buf.erase_scrollback();

    buf.ensure_decompressed(0..buf.rows.len());
    assert_eq!(buf.visible_window_start(0), 0, "no scrollback is left");
    assert_eq!(block_rows(&buf), Vec::<usize>::new());
}

#[test]
fn ed_3_erases_what_is_left_of_a_straddling_block_whose_top_row_was_evicted() {
    // Three rows with room for one row of scrollback: the top row is evicted,
    // one row is left in the scrollback and one is on the screen.
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1);
    for _ in 0..PREFIX_LINES {
        buf.insert_text(&[TChar::Ascii(b'p')]);
        line_feed(&mut buf);
    }
    buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);
    for _ in 0..HEIGHT * 4 {
        if block_rows(&buf).len() == 2 {
            break;
        }
        line_feed(&mut buf);
    }
    assert_eq!(buf.visible_window_start(0), 1, "setup: one row of history");
    assert_eq!(
        block_rows(&buf),
        vec![0, 1],
        "setup: the block's top row is gone"
    );

    buf.erase_scrollback();

    assert_ed_3_left_no_block(&buf);
}

#[test]
fn ed_3_leaves_a_block_whose_top_row_is_the_first_screen_row() {
    let mut buf = prefixed_buffer();
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    assert!(buf.visible_window_start(0) > 0, "setup: there is history");
    let before = screen_block_cells(&buf);
    assert_eq!(before.len(), 4, "setup: the block is whole");

    buf.erase_scrollback();

    assert_eq!(screen_block_cells(&buf), before);
}

#[test]
fn ed_3_erases_only_the_straddling_block_and_keeps_the_text_beside_it() {
    let (mut buf, _) = straddling_pair();
    // Text beside the straddler on its screen row, and a block wholly on the
    // screen below it.
    buf.set_cursor_pos(Some(5), Some(0));
    buf.insert_text(&[TChar::Ascii(b'k')]);
    buf.set_cursor_pos(Some(8), Some(1));
    buf.insert_multicells(scaled(2), &[block(b'w', 1)], Irm::Replace);

    buf.erase_scrollback();

    assert_eq!(
        screen_block_cells(&buf),
        [(1, 8, 0), (1, 9, 0), (2, 8, 1), (2, 9, 1)]
    );
    assert_eq!(*buf.rows[0].cells()[5].tchar(), TChar::Ascii(b'k'));
}

/// The upper rows of a block can be gone from above its lower rows without
/// the block reaching across the top of the window. They are blanked by hand
/// here.
#[test]
fn ed_3_leaves_a_lower_remnant_that_does_not_reach_into_the_scrollback() {
    let (mut buf, top) = straddling(scaled(3), &block(b'b', 1), 1);
    let geometry = buf.rows[top].cells()[0]
        .multicell()
        .expect("setup: the block's top row");
    let tag = buf.erase_tag();
    buf.rows[top].blank_block_row(0, geometry, Some(&tag));
    let before = screen_block_cells(&buf);
    assert_eq!(before.len(), 6, "setup: two lower rows of three columns");

    buf.erase_scrollback();

    assert_eq!(screen_block_cells(&buf), before);
}

#[test]
fn ed_3_blanks_a_straddling_block_with_the_current_background() {
    let (mut buf, _) = straddling_pair();
    let colors = StateColors::default().with_background_color(TerminalColor::Red);
    buf.set_format(FormatTag {
        colors,
        ..FormatTag::default()
    });

    buf.erase_scrollback();

    for col in 0..2 {
        assert_eq!(
            buf.rows[0].cells()[col].tag().colors.background_color,
            TerminalColor::Red,
            "column {col}"
        );
    }
}

#[test]
fn ed_3_leaves_the_blocks_of_the_alternate_screen() {
    let mut buf = prefixed_buffer();
    buf.switch_to_alternate_cleared();
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    let before = screen_block_cells(&buf);
    assert_eq!(before.len(), 4, "setup");

    buf.erase_scrollback();

    assert_eq!(screen_block_cells(&buf), before);
}

#[test]
fn ed_3_gives_the_blanked_screen_row_a_new_epoch() {
    let (mut buf, _) = straddling_pair();
    let _ = buf.visible_as_tchars_and_tags(0);
    let before = buf.visible_row_epochs(0, 0);
    for row in &mut buf.rows {
        row.dirty = false;
    }

    buf.erase_scrollback();

    assert!(buf.any_visible_dirty(0), "the blanked row is dirty");
    let _ = buf.visible_as_tchars_and_tags(0);
    let after = buf.visible_row_epochs(0, 0);
    assert_ne!(before[0], after[0], "the blanked row has changed");
    assert_eq!(before[1..], after[1..], "no other screen row has");
}
