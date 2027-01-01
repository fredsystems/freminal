// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The boundary tests between rows when the neighbouring row is a scrollback
//! row in a compressed block: it is restored once for all the blocks met, and
//! the outcome is that over a row that was never packed.

use freminal_common::buffer_states::{
    modes::irm::Irm,
    tchar::TChar,
    text_sizing::{TextScale, TextSizing},
};

use super::tests::block;
use super::{Buffer, IndexDirection, LinesLeave};
use crate::row::RowBlocks;

/// How the neighbouring row is held when the seam is tested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Live,
    Compacted,
    Packed,
}

const HOLDINGS: [Held; 3] = [Held::Live, Held::Compacted, Held::Packed];

/// Whether the neighbouring row still holds the blocks' cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Neighbour {
    Theirs,
    Overwritten,
}

/// Two blocks two rows tall side by side on rows 1 and 2, both then in the
/// scrollback. Row `neighbour_row` is overwritten if asked, then held as
/// `held`.
fn two_blocks_in_scrollback(held: Held, neighbour_row: usize, neighbour: Neighbour) -> Buffer {
    let mut buf = Buffer::new(8, 3).with_scrollback_limit(100);
    let sizing = TextSizing {
        scale: TextScale::new(2).unwrap(),
        ..TextSizing::default()
    };
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_multicells(sizing, &[block(b'a', 1), block(b'b', 1)], Irm::Replace);
    buf.set_cursor_pos(Some(0), Some(2));
    for _ in 0..5 {
        buf.handle_lf();
    }
    assert!(buf.visible_window_start(0) >= 4, "setup");
    if neighbour == Neighbour::Overwritten {
        let tag = buf.erase_tag();
        for start_col in [0, 2] {
            let geometry = buf.rows[neighbour_row].cells()[start_col]
                .multicell()
                .unwrap();
            buf.rows[neighbour_row].blank_block_row(start_col, geometry, Some(&tag));
        }
    }
    assert_eq!(buf.rows[neighbour_row].blocks(), RowBlocks::Tall, "setup");
    if held != Held::Live {
        let _ = buf.compact_idle_scrollback(usize::MAX);
    }
    if held == Held::Packed {
        assert!(buf.compress_scrollback_block(neighbour_row, 1), "setup");
    }
    buf
}

fn texts(buf: &mut Buffer) -> Vec<Vec<Option<TChar>>> {
    buf.ensure_decompressed(0..4);
    buf.rows
        .iter()
        .skip(1)
        .take(2)
        .map(|row| {
            row.cells()
                .iter()
                .map(|cell| cell.multicell().map(|_| *cell.tchar()))
                .collect()
        })
        .collect()
}

/// Run `seam_test` over each holding of `neighbour_row` and require one
/// outcome, with the block table empty afterwards.
fn same_however_held(
    neighbour_row: usize,
    neighbour: Neighbour,
    seam_test: impl Fn(&mut Buffer),
) -> Vec<Vec<Option<TChar>>> {
    let outcomes: Vec<_> = HOLDINGS
        .iter()
        .map(|&held| {
            let mut buf = two_blocks_in_scrollback(held, neighbour_row, neighbour);
            seam_test(&mut buf);
            assert!(buf.blocks.is_empty(), "{held:?}: the row is still packed");
            texts(&mut buf)
        })
        .collect();
    assert_eq!(outcomes[0], outcomes[1], "compacted against live");
    assert_eq!(outcomes[0], outcomes[2], "packed against live");
    outcomes[0].clone()
}

fn block_cells(outcome: &[Vec<Option<TChar>>], row: usize) -> usize {
    // `outcome` starts at the blocks' top row.
    outcome[row - 1].iter().flatten().count()
}

/// The cells the blocks still hold on their top and bottom rows.
fn kept(outcome: &[Vec<Option<TChar>>]) -> (usize, usize) {
    (block_cells(outcome, 1), block_cells(outcome, 2))
}

/// Rows put in at row 2: the row above, row 1, is the neighbour.
fn at_the_seam(buf: &mut Buffer) {
    buf.erase_blocks_crossing_seam(2);
}

/// Rows 2 and 3 move down: row 2 is the region's edge and row 1, above it, the
/// neighbour.
fn moved_down(buf: &mut Buffer) {
    buf.erase_blocks_met_by_lines(2, 3, IndexDirection::Down, 1, LinesLeave::Discarded);
}

/// Rows 0 and 1 move up: row 1 is the region's edge and row 2, below it, the
/// neighbour.
fn moved_up(buf: &mut Buffer) {
    buf.erase_blocks_met_by_lines(0, 1, IndexDirection::Up, 1, LinesLeave::Discarded);
}

#[test]
fn a_seam_below_a_packed_row_erases_the_blocks_that_cross_it() {
    let outcome = same_however_held(1, Neighbour::Theirs, at_the_seam);
    assert_eq!(kept(&outcome), (0, 0));
}

#[test]
fn a_seam_below_a_packed_row_that_is_not_theirs_keeps_the_blocks() {
    let outcome = same_however_held(1, Neighbour::Overwritten, at_the_seam);
    assert_eq!(kept(&outcome), (0, 4));
}

#[test]
fn a_move_down_under_a_packed_row_erases_the_blocks_that_cross_the_edge() {
    let outcome = same_however_held(1, Neighbour::Theirs, moved_down);
    assert_eq!(kept(&outcome), (0, 0));
}

#[test]
fn a_move_down_under_a_packed_row_that_is_not_theirs_keeps_the_blocks() {
    let outcome = same_however_held(1, Neighbour::Overwritten, moved_down);
    assert_eq!(kept(&outcome), (0, 4));
}

#[test]
fn a_move_up_over_a_packed_row_erases_the_blocks_that_cross_the_edge() {
    let outcome = same_however_held(2, Neighbour::Theirs, moved_up);
    assert_eq!(kept(&outcome), (0, 0));
}

#[test]
fn a_move_up_over_a_packed_row_that_is_not_theirs_keeps_the_blocks() {
    let outcome = same_however_held(2, Neighbour::Overwritten, moved_up);
    assert_eq!(kept(&outcome), (4, 0));
}
