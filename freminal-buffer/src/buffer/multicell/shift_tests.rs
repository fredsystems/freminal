// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What ICH, DCH and insert mode do to a block on the row they shift.
//!
//! An insertion cuts the row once, before the cursor column, and moves
//! everything after the cut together; a deletion cuts before the first deleted
//! cell and after the last. A block is torn only by a cut that falls inside it,
//! or by being pushed partly past the right edge or margin.

use freminal_common::buffer_states::{modes::declrmm::Declrmm, modes::irm::Irm};

use super::{
    super::Buffer,
    tests::{block, sizing},
};

/// A 20 column buffer with a block `columns` wide at `col` of row 0, and the
/// cursor at `cursor_col`.
fn buffer_with_block(col: usize, columns: u8, cursor_col: usize) -> Buffer {
    let mut buf = Buffer::new(20, 3);
    buf.set_cursor_pos(Some(col), Some(0));
    buf.insert_multicells(sizing(), &[block(b'a', columns)], Irm::Replace);
    buf.set_cursor_pos(Some(cursor_col), Some(0));
    buf
}

/// The columns of row 0 that hold a block cell.
fn block_columns(buf: &Buffer) -> Vec<usize> {
    buf.rows[0]
        .cells()
        .iter()
        .enumerate()
        .filter(|(_, cell)| cell.multicell().is_some())
        .map(|(col, _)| col)
        .collect()
}

#[test]
fn inserting_at_the_left_edge_of_a_block_moves_it_intact() {
    let mut buf = buffer_with_block(1, 3, 1);
    buf.insert_spaces(1);
    assert_eq!(block_columns(&buf), vec![2, 3, 4]);
    let geometry = buf.rows[0].char_at(2).unwrap().multicell().unwrap();
    assert_eq!(geometry.dx(), 0, "the block's left edge moved with it");
}

#[test]
fn inserting_inside_a_block_erases_it() {
    let mut buf = buffer_with_block(1, 3, 2);
    buf.insert_spaces(1);
    assert_eq!(block_columns(&buf), Vec::<usize>::new());
}

#[test]
fn inserting_pushes_a_block_that_would_end_partly_past_the_right_margin_out_as_blanks() {
    let mut buf = buffer_with_block(7, 3, 0);
    buf.declrmm_enabled = Declrmm::Enabled;
    buf.scroll_region_left = 0;
    buf.scroll_region_right = 9;
    buf.insert_spaces(2);
    assert_eq!(block_columns(&buf), Vec::<usize>::new());
}

#[test]
fn inserting_pushes_a_block_that_would_end_partly_past_the_edge_out_as_blanks() {
    let mut buf = buffer_with_block(17, 3, 0);
    buf.insert_spaces(2);
    assert_eq!(block_columns(&buf), Vec::<usize>::new());
}

#[test]
fn insert_mode_moves_an_existing_block_it_is_inserted_before_intact() {
    let mut buf = buffer_with_block(5, 3, 5);
    buf.insert_multicells(sizing(), &[block(b'b', 2)], Irm::Insert);
    assert_eq!(block_columns(&buf), vec![5, 6, 7, 8, 9]);
    let moved = buf.rows[0].char_at(7).unwrap();
    assert_eq!(moved.multicell().unwrap().dx(), 0);
    assert_eq!(moved.multicell().unwrap().columns(), 3);
    assert_eq!(buf.cursor.pos.x, 7);
}

#[test]
fn deleting_the_first_cell_of_a_block_erases_it_and_deleting_before_it_moves_it_intact() {
    let mut buf = buffer_with_block(1, 3, 1);
    buf.delete_chars(1);
    assert_eq!(block_columns(&buf), Vec::<usize>::new());

    let mut buf = buffer_with_block(1, 3, 0);
    buf.delete_chars(1);
    assert_eq!(block_columns(&buf), vec![0, 1, 2]);
}

#[test]
fn deleting_up_to_the_middle_of_a_block_erases_it() {
    let mut buf = buffer_with_block(2, 3, 0);
    buf.delete_chars(3);
    assert_eq!(block_columns(&buf), Vec::<usize>::new());
}
