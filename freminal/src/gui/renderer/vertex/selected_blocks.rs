// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The text sizing blocks a selection covers, whole.
//!
//! A selection, linear or rectangular, that covers any cell of a text sizing
//! block selects the whole block: every column of every row it spans, not just
//! the cells the selection's own geometry reaches. The selection is a plain
//! region of cells; this module turns it, together with a snapshot's block
//! slices, into the extra cells to paint as selected. A frame that shows no
//! block, or has no selection, builds nothing.

use std::collections::HashSet;

use conv2::ValueFrom;
use freminal_common::buffer_states::multicell_span::MulticellSpan;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_terminal_emulator::io::SelectionShape;

use super::selected_columns;

/// One row's slice of a block the selection covers, in screen rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectedBlockRow {
    /// The screen row of this slice.
    pub row: usize,
    /// The slice's first column.
    pub col_begin: usize,
    /// The slice's last column (inclusive).
    pub col_end: usize,
}

impl SelectedBlockRow {
    /// Whether the cell at (`row`, `col`) is on this slice.
    #[inline]
    #[must_use]
    pub const fn covers(&self, row: usize, col: usize) -> bool {
        self.row == row && col >= self.col_begin && col <= self.col_end
    }
}

/// Whether the cell at (`row`, `col`) is on one of `blocks`, in logarithmic time.
///
/// `blocks` must be ascending by `(row, col_begin)` and its slices on a row
/// must not overlap, as [`selected_block_rows`] builds them: the only slice that
/// can hold the cell is the last one that starts at or before it.
#[inline]
#[must_use]
pub fn blocks_cover(blocks: &[SelectedBlockRow], row: usize, col: usize) -> bool {
    let at_or_before = blocks.partition_point(|slice| (slice.row, slice.col_begin) <= (row, col));
    at_or_before
        .checked_sub(1)
        .and_then(|index| blocks.get(index))
        .is_some_and(|slice| slice.covers(row, col))
}

/// The slices of every block that `selection` covers any cell of. A selection
/// of a single cell covers none: it is a press that has not moved.
///
/// The slices come out ascending by `(row, col_begin)` and never overlap, which
/// `blocks_cover` relies on: `spans` is ascending by row, then column, and
/// `to_screen` keeps rows in order.
///
/// `spans` is a snapshot's block slices (ascending by row, then column, one per
/// row a block covers), `first_row` the logical row shown on snapshot row 0,
/// `selection` the normalised selection in snapshot rows, and `to_screen`
/// the translation of a snapshot row to the screen row it is drawn on, `None`
/// for a row that is not drawn (folded away or scrolled off). A block's slice
/// on such a row is left out.
#[must_use]
pub fn selected_block_rows(
    spans: &[MulticellSpan],
    first_row: RowNumber,
    selection: Option<(usize, usize, usize, usize)>,
    shape: SelectionShape,
    to_screen: impl Fn(usize) -> Option<usize>,
) -> Vec<SelectedBlockRow> {
    // A selection of one cell is a press that has not crossed a cell boundary:
    // release collapses it, as for ordinary text, so it paints as the one cell
    // and does not claim a block.
    let one_cell = selection.is_some_and(|(c0, r0, c1, r1)| (c0, r0) == (c1, r1));
    if spans.is_empty() || selection.is_none() || one_cell {
        return Vec::new();
    }
    // The snapshot row a slice is on and its block's top row, which may be
    // above the window (hence signed): together with the column, the block's
    // identity.
    let place = |span: &MulticellSpan| {
        let row = span.row.rows_after(first_row)?;
        let top = isize::value_from(row)
            .ok()?
            .checked_sub(isize::from(span.dy))?;
        Some((row, (top, span.col)))
    };
    let mut covered: HashSet<(isize, usize)> = HashSet::new();
    for span in spans {
        let Some((row, key)) = place(span) else {
            continue;
        };
        let Some(selected) = selected_columns(row, selection, shape) else {
            continue;
        };
        let last = span
            .col
            .saturating_add(usize::from(span.columns).saturating_sub(1));
        if *selected.start() <= last && *selected.end() >= span.col {
            covered.insert(key);
        }
    }
    if covered.is_empty() {
        return Vec::new();
    }
    let slices: Vec<SelectedBlockRow> = spans
        .iter()
        .filter_map(|span| {
            let (row, key) = place(span)?;
            covered.contains(&key).then_some(())?;
            Some(SelectedBlockRow {
                row: to_screen(row)?,
                col_begin: span.col,
                col_end: span
                    .col
                    .saturating_add(usize::from(span.columns).saturating_sub(1)),
            })
        })
        .collect();
    debug_assert!(
        slices
            .windows(2)
            .all(|pair| (pair[0].row, pair[0].col_begin) < (pair[1].row, pair[1].col_begin)),
        "selected block slices must be strictly ascending by (row, column)"
    );
    slices
}

/// The screen rows `(first, last)` a selection's repaint must cover.
///
/// The selection's own rows `rows`, widened to take in every row of the blocks
/// it covers, which may lie above or below them. Used for the frame's damage,
/// and kept as the previous frame's rows, so a block row that stops being
/// selected is repainted as well.
#[must_use]
pub fn rows_with_blocks(rows: (usize, usize), blocks: &[SelectedBlockRow]) -> (usize, usize) {
    blocks.iter().fold(rows, |(first, last), slice| {
        (first.min(slice.row), last.max(slice.row))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

    /// The slice of a two-row block of `columns` columns at `col`, on logical
    /// row `row`, which is row `dy` of the block.
    fn span(row: u64, col: usize, dy: u8, columns: u8) -> MulticellSpan {
        MulticellSpan {
            row: RowNumber::new(row),
            col,
            columns,
            dy,
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: TChar::Ascii(b'x'),
        }
    }

    /// A block at columns 4 to 9 of the logical rows 10 and 11.
    fn block() -> Vec<MulticellSpan> {
        vec![span(10, 4, 0, 6), span(11, 4, 1, 6)]
    }

    /// No slice at all.
    const NONE: [(usize, usize, usize); 0] = [];

    fn rows(
        spans: &[MulticellSpan],
        selection: Option<(usize, usize, usize, usize)>,
        shape: SelectionShape,
    ) -> Vec<(usize, usize, usize)> {
        selected_block_rows(spans, RowNumber::new(10), selection, shape, Some)
            .iter()
            .map(|r| (r.row, r.col_begin, r.col_end))
            .collect()
    }

    #[test]
    fn a_linear_selection_on_the_lower_row_covers_the_whole_block() {
        // Snapshot row 1 only, from column 6 to 20.
        let got = rows(&block(), Some((6, 1, 20, 1)), SelectionShape::Linear);
        assert_eq!(got, vec![(0, 4, 9), (1, 4, 9)]);
    }

    #[test]
    fn a_linear_selection_on_the_top_row_covers_the_whole_block() {
        let got = rows(&block(), Some((9, 0, 10, 0)), SelectionShape::Linear);
        assert_eq!(got, vec![(0, 4, 9), (1, 4, 9)]);
    }

    #[test]
    fn a_rectangular_selection_on_the_lower_row_covers_the_whole_block() {
        let got = rows(&block(), Some((8, 1, 12, 1)), SelectionShape::Block);
        assert_eq!(got, vec![(0, 4, 9), (1, 4, 9)]);
    }

    #[test]
    fn a_selection_clear_of_the_block_covers_nothing() {
        // Left of the block on its lower row, and right of it on its top row.
        assert_eq!(
            rows(&block(), Some((0, 1, 3, 1)), SelectionShape::Linear),
            NONE
        );
        assert_eq!(
            rows(&block(), Some((10, 0, 12, 0)), SelectionShape::Linear),
            NONE
        );
        // Rows above and below the block.
        assert_eq!(
            rows(&block(), Some((0, 3, 30, 4)), SelectionShape::Linear),
            NONE
        );
        // A rectangle beside the block.
        assert_eq!(
            rows(&block(), Some((10, 0, 12, 5)), SelectionShape::Block),
            NONE
        );
    }

    #[test]
    fn only_the_block_the_selection_touches_is_covered() {
        let mut spans = block();
        spans.push(span(10, 15, 0, 4));
        spans.push(span(11, 15, 1, 4));
        let got = rows(&spans, Some((16, 1, 17, 1)), SelectionShape::Linear);
        assert_eq!(got, vec![(0, 15, 18), (1, 15, 18)]);
    }

    #[test]
    fn a_frame_without_blocks_or_without_a_selection_builds_nothing() {
        assert_eq!(rows(&[], Some((0, 0, 9, 9)), SelectionShape::Linear), NONE);
        assert_eq!(rows(&block(), None, SelectionShape::Linear), NONE);
    }

    #[test]
    fn damage_rows_reach_the_block_rows_above_and_below_the_selection() {
        let slice = |row| SelectedBlockRow {
            row,
            col_begin: 0,
            col_end: 1,
        };
        assert_eq!(rows_with_blocks((5, 6), &[]), (5, 6));
        // A block whose top row is above the selection's first row.
        assert_eq!(rows_with_blocks((5, 6), &[slice(4), slice(5)]), (4, 6));
        // A block that continues below the selection's last row.
        assert_eq!(rows_with_blocks((5, 6), &[slice(6), slice(7)]), (5, 7));
        // The damage of a selection over only the lower row of the block
        // in the tests below includes the block's top row.
        let spans = block();
        let blocks = selected_block_rows(
            &spans,
            RowNumber::new(10),
            Some((6, 1, 20, 1)),
            SelectionShape::Linear,
            Some,
        );
        assert_eq!(rows_with_blocks((1, 1), &blocks), (0, 1));
    }

    /// A screen full of single-cell, one-row blocks, every second column on
    /// every other row, so cells between them are on no block.
    fn full_screen_of_single_cells(width: usize, height: usize) -> Vec<MulticellSpan> {
        (0..height)
            .flat_map(|row| {
                (0..width).map(move |col| MulticellSpan {
                    row: RowNumber::new(10 + u64::try_from(row).unwrap()),
                    col,
                    columns: 1,
                    dy: 0,
                    sizing: TextSizing::default(),
                    text: TChar::Ascii(b'x'),
                })
            })
            .collect()
    }

    #[test]
    fn a_screen_of_single_cell_blocks_all_selected_is_covered_cell_for_cell() {
        let (width, height) = (200, 60);
        let spans = full_screen_of_single_cells(width, height);
        for (selection, shape) in [
            (Some((0, 0, width - 1, height - 1)), SelectionShape::Linear),
            (Some((0, 0, width - 1, height - 1)), SelectionShape::Block),
            // Three cells of one row: only their three blocks are covered.
            (Some((5, 3, 7, 3)), SelectionShape::Linear),
        ] {
            let slices = selected_block_rows(&spans, RowNumber::new(10), selection, shape, Some);
            let full = selection == Some((0, 0, width - 1, height - 1));
            if full {
                assert_eq!(slices.len(), width * height);
            } else {
                assert_eq!(slices.len(), 3);
            }
            for row in 0..height {
                for col in 0..width {
                    let expected = full || (row == 3 && (5..=7).contains(&col));
                    assert_eq!(blocks_cover(&slices, row, col), expected, "({row}, {col})");
                }
            }
            assert!(!blocks_cover(&slices, 0, width));
            assert!(!blocks_cover(&slices, height, 0));
        }
    }

    #[test]
    fn blocks_cover_finds_the_cell_between_gaps_and_nothing_else() {
        let slice = |row, col_begin, col_end| SelectedBlockRow {
            row,
            col_begin,
            col_end,
        };
        let slices = [slice(0, 2, 4), slice(0, 8, 9), slice(2, 0, 0)];
        let covered: Vec<(usize, usize)> = (0..4)
            .flat_map(|row| (0..12).map(move |col| (row, col)))
            .filter(|&(row, col)| blocks_cover(&slices, row, col))
            .collect();
        assert_eq!(
            covered,
            vec![(0, 2), (0, 3), (0, 4), (0, 8), (0, 9), (2, 0)]
        );
        assert!(!blocks_cover(&[], 0, 0));
    }

    #[test]
    fn a_row_that_is_not_drawn_is_left_out() {
        let got = selected_block_rows(
            &block(),
            RowNumber::new(10),
            Some((6, 1, 20, 1)),
            SelectionShape::Linear,
            |row| (row != 0).then_some(row + 3),
        );
        assert_eq!(
            got,
            vec![SelectedBlockRow {
                row: 4,
                col_begin: 4,
                col_end: 9
            }]
        );
    }

    #[test]
    fn a_block_whose_top_row_is_above_the_window_is_still_one_block() {
        // The window starts at logical row 11: only the lower row is shown.
        let spans = vec![span(11, 4, 1, 6)];
        let got = selected_block_rows(
            &spans,
            RowNumber::new(11),
            Some((5, 0, 6, 0)),
            SelectionShape::Linear,
            Some,
        );
        assert_eq!(got.len(), 1);
        assert!(got[0].covers(0, 4) && got[0].covers(0, 9) && !got[0].covers(0, 10));
    }

    #[test]
    fn a_press_that_has_not_left_its_cell_claims_no_block() {
        // One cell on the block's top row, on its lower row, and as a
        // rectangle: all a press, which release collapses.
        for (selection, shape) in [
            ((5, 0, 5, 0), SelectionShape::Linear),
            ((5, 1, 5, 1), SelectionShape::Linear),
            ((5, 1, 5, 1), SelectionShape::Block),
        ] {
            assert_eq!(rows(&block(), Some(selection), shape), NONE);
        }
    }

    #[test]
    fn crossing_one_cell_boundary_inside_the_block_claims_all_of_it() {
        // Along a row, and down to the cell below.
        let whole = vec![(0, 4, 9), (1, 4, 9)];
        assert_eq!(
            rows(&block(), Some((5, 0, 6, 0)), SelectionShape::Linear),
            whole
        );
        assert_eq!(
            rows(&block(), Some((5, 0, 5, 1)), SelectionShape::Block),
            whole
        );
    }
}
