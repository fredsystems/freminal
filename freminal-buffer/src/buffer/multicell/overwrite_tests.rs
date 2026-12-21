// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which rule applies when a write lands on a block more than one row tall.
//!
//! In decreasing precedence: overwriting the top-left cell erases the block;
//! overwriting any other cell of its top row replaces the block with spaces;
//! only a write that reaches the block below its top row, and not its top row,
//! moves past it.

use freminal_common::buffer_states::{modes::irm::Irm, tchar::TChar};

use super::{
    super::Buffer,
    tests::{block, geometries, scaled},
};

/// A 20 by 6 buffer with a block `scale` cells square at (`col`, `row`).
fn buffer_with_block(scale: u8, col: usize, row: usize) -> Buffer {
    let mut buf = Buffer::new(20, 6);
    buf.set_cursor_pos(Some(col), Some(row));
    buf.insert_multicells(scaled(scale), &[block(b'a', 1)], Irm::Replace);
    buf
}

/// Whether the cell at (`col`, `row`) belongs to a block.
fn is_block_cell(buf: &Buffer, col: usize, row: usize) -> bool {
    buf.rows[row]
        .char_at(col)
        .is_some_and(|cell| cell.multicell().is_some())
}

#[test]
fn a_block_written_at_the_origin_of_a_block_replaces_it() {
    let mut buf = buffer_with_block(2, 0, 0);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(buf.cursor.pos.x, 2, "the cursor is past the new block only");
    assert_eq!(geometries(&buf).len(), 4, "the old block is gone");
    assert_eq!(buf.rows[0].char_at(0).unwrap().tchar(), &TChar::Ascii(b'b'));
    for col in 2..4 {
        assert!(!is_block_cell(&buf, col, 0));
        assert!(!is_block_cell(&buf, col, 1));
    }
}

#[test]
fn a_block_written_over_the_top_row_of_a_block_but_not_its_origin_replaces_it_with_spaces() {
    let mut buf = buffer_with_block(2, 0, 0);
    buf.set_cursor_pos(Some(1), Some(0));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(buf.cursor.pos.x, 3);
    assert_eq!(geometries(&buf).len(), 4, "the old block is gone");
    for row in 0..2 {
        let cell = buf.rows[row].char_at(0).unwrap();
        assert!(cell.multicell().is_none(), "row {row} of the old block");
        assert_eq!(cell.tchar(), &TChar::Space);
    }
    assert_eq!(buf.rows[0].char_at(1).unwrap().tchar(), &TChar::Ascii(b'b'));
}

#[test]
fn a_block_whose_lower_rows_reach_the_top_row_of_a_block_replaces_it() {
    // The old block is on rows 1 and 2. The new one is three rows tall from
    // row 0, so it covers the old block's top row and its lower row.
    let mut buf = buffer_with_block(2, 4, 1);
    buf.set_cursor_pos(Some(4), Some(0));
    buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(buf.cursor.pos.x, 7, "the cursor is past the new block only");
    assert_eq!(geometries(&buf).len(), 9, "only the new block is left");
    assert_eq!(buf.rows[0].char_at(4).unwrap().tchar(), &TChar::Ascii(b'b'));
}

#[test]
fn a_block_that_covers_only_a_lower_row_of_a_block_moves_past_it() {
    let mut buf = buffer_with_block(2, 0, 0);
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);

    assert_eq!(geometries(&buf).len(), 8, "both blocks remain");
    assert_eq!(buf.rows[0].char_at(0).unwrap().tchar(), &TChar::Ascii(b'a'));
    assert_eq!(buf.rows[1].char_at(2).unwrap().tchar(), &TChar::Ascii(b'b'));
    assert_eq!(buf.cursor.pos.x, 4);
}

#[test]
fn text_over_the_top_row_of_a_block_takes_it_apart_and_text_over_a_lower_row_moves_past_it() {
    let mut buf = buffer_with_block(2, 0, 0);
    buf.set_cursor_pos(Some(1), Some(0));
    buf.insert_text(&[TChar::Ascii(b'z')]);
    assert_eq!(geometries(&buf).len(), 0, "the top row replaced the block");

    let mut buf = buffer_with_block(2, 0, 0);
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_text(&[TChar::Ascii(b'z')]);
    assert_eq!(geometries(&buf).len(), 4, "the block is kept");
    assert_eq!(buf.rows[1].char_at(2).unwrap().tchar(), &TChar::Ascii(b'z'));
}
