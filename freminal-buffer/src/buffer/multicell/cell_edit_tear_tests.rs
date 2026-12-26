// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! An edit of cells that meets a block reaching into the scrollback erases it
//! whole.
//!
//! A text sizing block more than one row tall can straddle the top of the
//! window, its top rows in the scrollback and its lower rows on the screen.
//! Erasing, inserting, deleting or overwriting the cells of its screen row, or
//! making that row double size, must not leave the scrollback rows behind as a
//! stub of the block: the block goes on every row it covers, compressed rows
//! included. A block wholly on the screen is erased as it always was.

use freminal_common::buffer_states::{
    cell_width::CellWidth,
    modes::irm::Irm,
    tchar::TChar,
    unicode_cells::{Attach, Cluster},
};

use super::{
    super::Buffer,
    scrollback_tear_tests::{
        HEIGHT, WIDTH, block_rows, prefixed_buffer, straddle, straddling, straddling_pair,
    },
    tests::{block, scaled},
};
use crate::row::LineWidth;

/// A straddling pair with the cursor on its lower row, which is the first
/// screen row, at `col`.
fn pair_with_cursor_at(col: usize) -> (Buffer, usize) {
    let (mut buf, top) = straddling_pair();
    buf.set_cursor_pos(Some(col), Some(0));
    (buf, top)
}

/// The text of every cell of buffer row `row`.
fn row_text(buf: &Buffer, row: usize) -> Vec<String> {
    buf.rows[row]
        .cells()
        .iter()
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect()
}

/// Assert that the block is gone from every row, the scrollback row `top`
/// included, and that its two columns read as blanks on both rows.
fn assert_erased_on_every_row(buf: &Buffer, top: usize, what: &str) {
    assert_eq!(
        block_rows(buf),
        Vec::<usize>::new(),
        "{what}: no row holds a cell of the block"
    );
    for row in [top, top + 1] {
        let text = row_text(buf, row);
        assert!(
            text.iter().take(2).all(|cell| cell == " "),
            "{what}: row {row} reads as blanks where the block was: {text:?}"
        );
    }
}

fn compress_scrollback(buf: &mut Buffer) {
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
}

#[test]
fn ich_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(0);

    buf.insert_spaces(1);

    assert_erased_on_every_row(&buf, top, "ICH");
}

#[test]
fn dch_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(0);

    buf.delete_chars(1);

    assert_erased_on_every_row(&buf, top, "DCH");
}

#[test]
fn ech_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(0);

    buf.erase_chars(1);

    assert_erased_on_every_row(&buf, top, "ECH");
}

#[test]
fn el_0_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(0);

    buf.erase_line_to_end();

    assert_erased_on_every_row(&buf, top, "EL 0");
}

#[test]
fn el_1_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(1);

    buf.erase_line_to_beginning();

    assert_erased_on_every_row(&buf, top, "EL 1");
}

#[test]
fn el_2_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(10);

    buf.erase_line();

    assert_erased_on_every_row(&buf, top, "EL 2");
}

#[test]
fn ed_0_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(0);

    buf.erase_to_end_of_display();

    assert_erased_on_every_row(&buf, top, "ED 0");
}

#[test]
fn ed_1_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(1);

    buf.erase_to_beginning_of_display();

    assert_erased_on_every_row(&buf, top, "ED 1");
}

#[test]
fn ed_2_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(10);

    buf.erase_display();

    assert_erased_on_every_row(&buf, top, "ED 2");
}

#[test]
fn text_in_insert_mode_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(0);

    // Insert mode writes blanks as wide as the text first, then the text.
    buf.insert_spaces(1);
    buf.insert_text(&[TChar::Ascii(b'x')]);

    assert_eq!(
        block_rows(&buf),
        Vec::<usize>::new(),
        "no row holds a cell of the block"
    );
    let history = row_text(&buf, top);
    assert!(
        history.iter().take(2).all(|cell| cell == " "),
        "the scrollback row reads as blanks: {history:?}"
    );
    assert_eq!(row_text(&buf, top + 1)[0], "x", "the text is written");
}

#[test]
fn a_block_drawn_in_insert_mode_erases_a_block_it_pushes_along_on_every_row() {
    // The straddling block is at columns 2 and 3. A one-cell block drawn in
    // insert mode at column 0 of its lower row opens a column there, which
    // shifts the straddler.
    let mut buf = prefixed_buffer();
    buf.set_cursor_pos(Some(2), None);
    let top = straddle(&mut buf, scaled(2), &block(b'b', 1), 1);
    buf.set_cursor_pos(Some(0), Some(0));

    buf.insert_multicells(scaled(1), &[block(b'z', 1)], Irm::Insert);

    assert_eq!(
        block_rows(&buf),
        vec![top + 1],
        "only the new one-row block is left, on the screen row"
    );
    let history = row_text(&buf, top);
    assert!(
        history.iter().take(4).all(|cell| cell == " "),
        "the scrollback row reads as blanks: {history:?}"
    );
}

#[test]
fn restoring_rows_over_a_block_straddling_the_window_top_erases_it_on_every_row() {
    let (mut buf, top) = straddling_pair();
    let captured = buf
        .capture_visible_rows(1, 1)
        .expect("setup: screen row 1 is capturable");

    let _ = buf.restore_rows_at_top(&captured);

    assert_erased_on_every_row(&buf, top, "restore_rows_at_top");
}

#[test]
fn double_width_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(0);

    buf.set_cursor_line_width(LineWidth::DoubleWidth);

    assert_erased_on_every_row(&buf, top, "DECDWL");
}

#[test]
fn double_height_erases_a_block_straddling_the_window_top_on_every_row() {
    let (mut buf, top) = pair_with_cursor_at(0);

    buf.set_cursor_line_width(LineWidth::DoubleHeightTop);

    assert_erased_on_every_row(&buf, top, "DECDHL");
}

#[test]
fn an_erase_reaches_the_compressed_scrollback_rows_of_a_block() {
    let (mut buf, top) = pair_with_cursor_at(0);
    compress_scrollback(&mut buf);
    assert!(
        buf.rows[top].is_evicted(),
        "setup: the block's scrollback row is compressed"
    );

    buf.erase_chars(1);

    assert!(
        !buf.rows[top].is_evicted(),
        "the row was decompressed to be erased"
    );
    assert_erased_on_every_row(&buf, top, "ECH over compressed history");
}

#[test]
fn an_erase_reaches_every_compressed_row_of_a_block_with_two_rows_in_the_scrollback() {
    let (mut buf, top) = straddling(scaled(4), &block(b'b', 1), 2);
    buf.set_cursor_pos(Some(0), Some(0));
    compress_scrollback(&mut buf);
    assert!(
        buf.rows[top].is_evicted() && buf.rows[top + 1].is_evicted(),
        "setup: both scrollback rows of the block are compressed"
    );

    buf.erase_line();

    assert!(
        !buf.rows[top].is_evicted() && !buf.rows[top + 1].is_evicted(),
        "the packed rows were decompressed to be erased"
    );
    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    for row in [top, top + 1] {
        let text = row_text(&buf, row);
        assert!(
            text.iter().take(2).all(|cell| cell == " "),
            "row {row} reads as blanks where the block was: {text:?}"
        );
    }
}

#[test]
fn an_erase_removes_what_is_left_of_a_block_whose_top_row_was_evicted() {
    // Three rows with room for one row of scrollback: the top row is evicted,
    // one row is left in the scrollback and one is on the screen.
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1);
    for _ in 0..12 {
        buf.insert_text(&[TChar::Ascii(b'p')]);
        buf.handle_lf();
        buf.handle_cr();
    }
    buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);
    for _ in 0..HEIGHT * 4 {
        if block_rows(&buf).len() == 2 {
            break;
        }
        buf.handle_lf();
        buf.handle_cr();
    }
    assert_eq!(buf.visible_window_start(0), 1, "setup: one row of history");
    assert_eq!(
        block_rows(&buf),
        vec![0, 1],
        "setup: the block's top row is gone"
    );
    buf.set_cursor_pos(Some(0), Some(0));

    buf.erase_line_to_end();

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    assert!(
        row_text(&buf, 0).iter().take(2).all(|cell| cell == " "),
        "the history row reads as blanks"
    );
}

/// A two row block at columns 1 and 2 with one row in the scrollback.
fn straddling_pair_at_column_one() -> (Buffer, usize) {
    let mut buf = prefixed_buffer();
    buf.set_cursor_pos(Some(1), None);
    let top = straddle(&mut buf, scaled(2), &block(b'b', 1), 1);
    (buf, top)
}

/// Draw a narrow heart in column 0 of the first screen row and widen it with a
/// variation selector, so the pair covers columns 0 and 1.
fn widen_heart_in_column_zero(buf: &mut Buffer) {
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_clusters(&[Cluster {
        text: TChar::from('\u{2764}'),
        width: CellWidth::Single,
    }]);
    let prev = buf
        .previous_cell_for_attach()
        .expect("setup: the heart is the previous cell");
    let attach = Attach {
        text: TChar::from_cluster("\u{2764}\u{FE0F}", buf.clusters_mut()),
        width: CellWidth::Double,
    };
    let _ = buf.apply_attach(prev, attach);
}

#[test]
fn a_widened_pair_next_to_a_straddling_block_takes_it_apart_on_every_row() {
    // The block is at columns 1 and 2. A narrow heart in column 0 of the first
    // screen row, the block's lower row, is widened by a variation selector,
    // so the pair covers columns 0 and 1 and meets the block's lower row.
    let (mut buf, top) = straddling_pair_at_column_one();

    widen_heart_in_column_zero(&mut buf);

    assert_eq!(
        block_rows(&buf),
        Vec::<usize>::new(),
        "the block is gone on every row, the scrollback row included"
    );
    assert_eq!(
        row_text(&buf, top)[1],
        " ",
        "the scrollback row reads as a blank where the block's first column was"
    );
    for row in [top, top + 1] {
        let text = row_text(&buf, row);
        assert_eq!(
            text.get(2).map(String::as_str),
            Some(" "),
            "row {row}: the block's second column reads as a blank: {text:?}"
        );
    }
    assert_eq!(
        row_text(&buf, top + 1)[0],
        "\u{2764}\u{FE0F}",
        "the widened pair is drawn on the screen row"
    );
}

/// Mark every row clean, as after a frame, so a later change shows.
fn mark_clean(buf: &mut Buffer) {
    for row in &mut buf.rows {
        row.dirty = false;
    }
    buf.merge_cache = None;
}

#[test]
fn a_view_scrolled_back_over_the_scrollback_rows_reports_dirty_after_a_cell_edit() {
    let (mut buf, _) = pair_with_cursor_at(0);
    mark_clean(&mut buf);
    // A view scrolled back by the screen height shows only scrollback rows.
    assert!(!buf.any_visible_dirty(HEIGHT), "setup: the view is clean");

    buf.erase_chars(1);

    assert!(buf.any_visible_dirty(HEIGHT));
}

#[test]
fn a_view_scrolled_back_over_the_scrollback_rows_reports_dirty_after_a_widened_pair() {
    let (mut buf, _) = straddling_pair_at_column_one();
    mark_clean(&mut buf);
    assert!(!buf.any_visible_dirty(HEIGHT), "setup: the view is clean");

    widen_heart_in_column_zero(&mut buf);

    assert!(buf.any_visible_dirty(HEIGHT));
}

/// Three rows with room for one row of scrollback: the block's top row is
/// evicted, one row is left in the scrollback and one is on the screen. The
/// block starts at column `col`.
fn block_with_evicted_top_row(col: usize) -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1);
    for _ in 0..12 {
        buf.insert_text(&[TChar::Ascii(b'p')]);
        buf.handle_lf();
        buf.handle_cr();
    }
    buf.set_cursor_pos(Some(col), None);
    buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);
    for _ in 0..HEIGHT * 4 {
        if block_rows(&buf).len() == 2 {
            break;
        }
        buf.handle_lf();
        buf.handle_cr();
    }
    assert_eq!(buf.visible_window_start(0), 1, "setup: one row of history");
    assert_eq!(
        block_rows(&buf),
        vec![0, 1],
        "setup: the block's top row is gone"
    );
    buf
}

#[test]
fn double_width_removes_what_is_left_of_a_block_whose_top_row_was_evicted() {
    let mut buf = block_with_evicted_top_row(0);
    buf.set_cursor_pos(Some(0), Some(0));

    buf.set_cursor_line_width(LineWidth::DoubleWidth);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    assert!(
        row_text(&buf, 0).iter().take(2).all(|cell| cell == " "),
        "the history row reads as blanks"
    );
}

#[test]
fn a_widened_pair_removes_what_is_left_of_a_block_whose_top_row_was_evicted() {
    let mut buf = block_with_evicted_top_row(1);

    widen_heart_in_column_zero(&mut buf);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    assert_eq!(
        row_text(&buf, 0)[1],
        " ",
        "the history row reads as a blank"
    );
}

/// A two row block at columns 1 and 2 on the bottom rows of the alternate
/// screen, which has no scrollback.
fn alternate_screen_block() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.switch_to_alternate_cleared();
    buf.set_cursor_pos(Some(1), Some(HEIGHT - 2));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    assert_eq!(
        block_rows(&buf),
        vec![HEIGHT - 2, HEIGHT - 1],
        "setup: the block is on the bottom rows"
    );
    buf
}

#[test]
fn el_erases_a_block_on_the_alternate_screen_on_its_own_rows() {
    let mut buf = alternate_screen_block();
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));

    buf.erase_line();

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    assert_eq!(buf.rows.len(), HEIGHT, "no row was added to the screen");
}

#[test]
fn a_widened_pair_takes_a_block_apart_on_the_alternate_screen_on_its_own_rows() {
    let mut buf = alternate_screen_block();
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.insert_clusters(&[Cluster {
        text: TChar::from('\u{2764}'),
        width: CellWidth::Single,
    }]);
    let prev = buf
        .previous_cell_for_attach()
        .expect("setup: the heart is the previous cell");
    let attach = Attach {
        text: TChar::from_cluster("\u{2764}\u{FE0F}", buf.clusters_mut()),
        width: CellWidth::Double,
    };

    let _ = buf.apply_attach(prev, attach);

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    assert_eq!(row_text(&buf, HEIGHT - 2)[2], " ");
    assert_eq!(row_text(&buf, HEIGHT - 1)[2], " ");
    assert_eq!(buf.rows.len(), HEIGHT, "no row was added to the screen");
}

#[test]
fn text_over_a_straddling_blocks_screen_row_still_moves_past_it() {
    let (mut buf, top) = pair_with_cursor_at(0);

    buf.insert_text(&[TChar::Ascii(b'x')]);

    assert_eq!(
        block_rows(&buf),
        vec![top, top + 1],
        "the block is kept whole"
    );
    assert_eq!(row_text(&buf, top + 1)[2], "x", "the text moved past it");
}

#[test]
fn a_block_wholly_on_the_screen_is_erased_as_before_and_history_is_untouched() {
    let mut buf = prefixed_buffer();
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    let window = buf.visible_window_start(0);
    assert_eq!(
        block_rows(&buf),
        vec![window + 1, window + 2],
        "setup: the block is on the screen"
    );
    let history: Vec<Vec<String>> = (0..window).map(|row| row_text(&buf, row)).collect();
    buf.set_cursor_pos(Some(0), Some(1));

    buf.erase_line();

    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    let after: Vec<Vec<String>> = (0..window).map(|row| row_text(&buf, row)).collect();
    assert_eq!(after, history, "the scrollback rows are unchanged");
}

#[test]
fn tearing_a_block_wholly_on_the_screen_blanks_it_and_touches_no_scrollback_row() {
    let mut buf = prefixed_buffer();
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    let window = buf.visible_window_start(0);
    let history: Vec<Vec<String>> = (0..window).map(|row| row_text(&buf, row)).collect();

    // Text on the block's top row, over a cell that is not its top-left one,
    // turns the whole block into spaces.
    buf.tear_tall_blocks(window + 1, 1..2);
    assert_eq!(block_rows(&buf), Vec::<usize>::new());
    for row in [window + 1, window + 2] {
        assert!(
            row_text(&buf, row).iter().take(2).all(|cell| cell == " "),
            "row {row} reads as spaces"
        );
    }

    // Over its top-left cell the block is erased.
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    assert_eq!(block_rows(&buf), vec![window + 1, window + 2]);
    buf.tear_tall_blocks(window + 1, 0..1);
    assert_eq!(block_rows(&buf), Vec::<usize>::new());

    let after: Vec<Vec<String>> = (0..window).map(|row| row_text(&buf, row)).collect();
    assert_eq!(after, history, "the scrollback rows are unchanged");
}
