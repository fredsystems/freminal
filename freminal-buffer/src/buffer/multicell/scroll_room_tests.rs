// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Making room for a block that reaches below the bottom of its scroll region
//! when the region is confined to left and right margins.
//!
//! Such a scroll moves cells only, so each row keeps its own width: a block
//! must not land on a DECDWL or DECDHL row because the cells scrolled onto it.

use freminal_common::buffer_states::{modes::declrmm::Declrmm, modes::irm::Irm, tchar::TChar};

use super::{
    super::Buffer,
    tests::{block, scaled},
};
use crate::{
    buffer::WrapState,
    cell::Cell,
    row::{LineWidth, RowJoin, RowOrigin},
};

/// A 20 by 6 primary screen: top and bottom margins on rows 1 to 4, left and
/// right margins on columns 2 to 15 (DECLRMM on), a marker character on rows 3
/// and 4, and row 3 `third_row` wide. The cursor is at column 2 of row 4.
fn confined_region(third_row: LineWidth) -> Buffer {
    let mut buf = Buffer::new(20, 6);
    for row in 3..5 {
        buf.set_cursor_pos(Some(8), Some(row));
        buf.insert_text(&[TChar::Ascii(b'm')]);
    }
    buf.set_scroll_region(2, 5);
    buf.declrmm_enabled = Declrmm::Enabled;
    buf.scroll_region_left = 2;
    buf.scroll_region_right = 15;
    buf.set_cursor_pos(Some(0), Some(3));
    buf.set_cursor_line_width(third_row);
    buf.set_cursor_pos(Some(2), Some(4));
    buf
}

fn block_cell_rows(buf: &Buffer) -> Vec<usize> {
    buf.rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.cells().iter().any(|cell| cell.multicell().is_some()))
        .map(|(index, _)| index)
        .collect()
}

#[test]
fn a_block_that_a_margin_confined_scroll_would_land_on_a_double_width_row_is_refused_untouched() {
    let mut buf = confined_region(LineWidth::DoubleWidth);
    let before: Vec<Vec<Cell>> = buf.rows.iter().map(|row| row.cells().to_vec()).collect();
    let cursor = buf.cursor.pos;

    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(block_cell_rows(&buf), Vec::<usize>::new());
    let after: Vec<Vec<Cell>> = buf.rows.iter().map(|row| row.cells().to_vec()).collect();
    assert_eq!(after, before, "nothing was scrolled");
    assert_eq!(buf.cursor.pos, cursor);
    assert_eq!(buf.rows[3].line_width, LineWidth::DoubleWidth);
}

#[test]
fn the_same_block_is_placed_on_the_rows_the_scroll_brings_it_to_when_they_are_normal() {
    let mut buf = confined_region(LineWidth::Normal);
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    assert_eq!(block_cell_rows(&buf), vec![3, 4]);
}

/// A 20 by 6 primary screen whose scroll region is the whole screen, with the
/// left and right margins on columns 3 to 16 and row 5 (index 4) `above_bottom`
/// wide. The cursor is at column 3 of the bottom row.
fn full_screen_region_with_margins(above_bottom: LineWidth) -> Buffer {
    let mut buf = Buffer::new(20, 6);
    for row in 0..6 {
        buf.set_cursor_pos(Some(8), Some(row));
        buf.insert_text(&[TChar::Ascii(b'm')]);
    }
    buf.declrmm_enabled = Declrmm::Enabled;
    buf.scroll_region_left = 2;
    buf.scroll_region_right = 15;
    buf.set_cursor_pos(Some(0), Some(4));
    buf.set_cursor_line_width(above_bottom);
    buf.set_cursor_pos(Some(2), Some(5));
    buf
}

#[test]
fn a_full_screen_region_confined_to_margins_refuses_a_block_that_would_land_on_a_double_width_row()
{
    let mut buf = full_screen_region_with_margins(LineWidth::DoubleWidth);
    let before: Vec<Vec<Cell>> = buf.rows.iter().map(|row| row.cells().to_vec()).collect();

    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(block_cell_rows(&buf), Vec::<usize>::new());
    let after: Vec<Vec<Cell>> = buf.rows.iter().map(|row| row.cells().to_vec()).collect();
    assert_eq!(after, before, "nothing was scrolled");
}

/// Everything a refused block must leave alone: every row's cells, width and
/// line metadata, the cursor and whether it holds a pending wrap.
#[derive(PartialEq)]
struct Snapshot {
    rows: Vec<(Vec<Cell>, LineWidth, RowOrigin, RowJoin)>,
    cursor: (usize, usize),
    wrap: WrapState,
}

fn snapshot(buf: &Buffer) -> Snapshot {
    Snapshot {
        rows: buf
            .rows
            .iter()
            .map(|row| (row.cells().to_vec(), row.line_width, row.origin, row.join))
            .collect(),
        cursor: (buf.cursor.pos.x, buf.cursor.pos.y),
        wrap: buf.wrap_state(),
    }
}

/// A 20 by 6 primary screen of marker characters whose left and right margins
/// are on columns 3 to 16 (DECLRMM on), with `region` as its top and bottom
/// margins when given, and row `double_row` `double_row_width` wide. The cursor
/// has just written the last column inside the right margin of `cursor_row`,
/// so it holds a pending wrap there.
fn pending_wrap_at_right_margin(
    region: Option<(usize, usize)>,
    double_row: usize,
    double_row_width: LineWidth,
    cursor_row: usize,
) -> Buffer {
    let mut buf = Buffer::new(20, 6);
    for row in 0..6 {
        buf.set_cursor_pos(Some(8), Some(row));
        buf.insert_text(&[TChar::Ascii(b'm')]);
    }
    if let Some((top, bottom)) = region {
        buf.set_scroll_region(top, bottom);
    }
    buf.declrmm_enabled = Declrmm::Enabled;
    buf.scroll_region_left = 2;
    buf.scroll_region_right = 15;
    buf.set_cursor_pos(Some(0), Some(double_row));
    buf.set_cursor_line_width(double_row_width);
    buf.set_cursor_pos(Some(15), Some(cursor_row));
    buf.insert_text(&[TChar::Ascii(b'x')]);
    buf
}

#[test]
fn a_block_refused_after_a_margin_confined_wrap_leaves_the_screen_as_it_was() {
    let mut buf = pending_wrap_at_right_margin(None, 4, LineWidth::DoubleWidth, 5);
    let before = snapshot(&buf);
    assert_eq!(
        (before.cursor.0, before.wrap),
        (15, WrapState::Pending),
        "a pending wrap"
    );

    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(block_cell_rows(&buf), Vec::<usize>::new());
    assert!(
        snapshot(&buf) == before,
        "the refused block changed the rows, the cursor or the pending wrap"
    );
}

#[test]
fn the_same_wrapping_block_is_placed_when_the_row_above_is_normal() {
    let mut buf = pending_wrap_at_right_margin(None, 4, LineWidth::Normal, 5);
    let before = snapshot(&buf);

    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(block_cell_rows(&buf), vec![4, 5]);
    assert!(snapshot(&buf) != before, "the wrap moved the cursor");
}

#[test]
fn a_block_refused_after_a_margin_confined_wrap_in_a_partial_region_leaves_the_screen_as_it_was() {
    let mut buf = pending_wrap_at_right_margin(Some((2, 5)), 3, LineWidth::DoubleWidth, 4);
    let before = snapshot(&buf);
    assert_eq!(
        (before.cursor.0, before.wrap),
        (15, WrapState::Pending),
        "a pending wrap"
    );

    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(block_cell_rows(&buf), Vec::<usize>::new());
    assert!(
        snapshot(&buf) == before,
        "the refused block changed the rows, the cursor or the pending wrap"
    );
}

#[test]
fn a_block_whose_wrap_lands_one_row_above_a_double_width_row_is_refused_untouched() {
    let mut buf = Buffer::new(20, 6);
    for row in 0..6 {
        buf.set_cursor_pos(Some(8), Some(row));
        buf.insert_text(&[TChar::Ascii(b'm')]);
    }
    buf.set_cursor_pos(Some(0), Some(4));
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.set_cursor_pos(Some(19), Some(2));
    buf.insert_text(&[TChar::Ascii(b'x')]);
    let before = snapshot(&buf);
    assert_eq!(
        (before.cursor.0, before.wrap),
        (19, WrapState::Pending),
        "a pending wrap"
    );

    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(block_cell_rows(&buf), Vec::<usize>::new());
    assert!(
        snapshot(&buf) == before,
        "the refused block changed the rows, the cursor or the pending wrap"
    );
}

#[test]
fn a_block_whose_wrap_lands_one_row_above_a_normal_row_is_placed_on_the_next_two_rows() {
    let mut buf = Buffer::new(20, 6);
    for row in 0..6 {
        buf.set_cursor_pos(Some(8), Some(row));
        buf.insert_text(&[TChar::Ascii(b'm')]);
    }
    buf.set_cursor_pos(Some(19), Some(2));
    buf.insert_text(&[TChar::Ascii(b'x')]);

    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(block_cell_rows(&buf), vec![3, 4]);
}

#[test]
fn a_full_screen_region_confined_to_margins_places_the_block_without_pushing_a_row() {
    let mut buf = full_screen_region_with_margins(LineWidth::Normal);
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    assert_eq!(block_cell_rows(&buf), vec![4, 5]);
    assert_eq!(buf.rows.len(), 6, "the scroll did not push a row");
    assert_eq!(buf.max_scroll_offset(), 0);
}
