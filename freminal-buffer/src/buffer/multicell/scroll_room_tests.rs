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
use crate::{cell::Cell, row::LineWidth};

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

#[test]
fn a_full_screen_region_confined_to_margins_places_the_block_without_pushing_a_row() {
    let mut buf = full_screen_region_with_margins(LineWidth::Normal);
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
    assert_eq!(block_cell_rows(&buf), vec![4, 5]);
    assert_eq!(buf.rows.len(), 6, "the scroll did not push a row");
    assert_eq!(buf.max_scroll_offset(), 0);
}
