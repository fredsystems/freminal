// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a resize does to text sizing blocks.
//!
//! A block is kept only whole and where it was: after a reflow every cell of it
//! is in the column it had, its rows are consecutive and in order, and it fits
//! the screen. Any other block is blanked on every row it covers, scrollback
//! included, because a resize rewrites history anyway. On the alternate screen,
//! which never reflows, a block the new right edge would cut, or the rows
//! dropped by a height shrink would split, goes the same way. A block larger
//! than the screen in either dimension goes whatever the resize.

use std::collections::HashMap;
use std::ops::Range;

use freminal_common::buffer_states::{format_tag::FormatTag, text_sizing::MulticellGeometry};

use crate::row::{Row, RowBlocks};

use super::super::Buffer;

/// The rows of the tallest block there is: the largest scale.
const MAX_BLOCK_ROWS: usize = 7;

/// What a resize may keep of a block: the size of the screen it must fit.
#[derive(Clone, Copy, Debug)]
pub(in crate::buffer) struct ScreenLimit {
    pub width: usize,
    pub height: usize,
}

impl ScreenLimit {
    pub(in crate::buffer) const fn new(width: usize, height: usize) -> Self {
        Self { width, height }
    }
}

/// A stretch of one row's cells that are one row of one block: consecutive
/// cells whose offsets inside the block count up by one.
#[derive(Clone, Copy, Debug)]
struct BlockRun {
    row: usize,
    start: usize,
    len: usize,
    /// The geometry of the first cell of the stretch.
    first: MulticellGeometry,
}

/// Append the stretches of block cells on `row`, which is row number
/// `row_idx`, to `runs`.
fn block_runs(row_idx: usize, row: &Row, runs: &mut Vec<BlockRun>) {
    let mut open: Option<(BlockRun, MulticellGeometry)> = None;
    for (col, cell) in row.cells().iter().enumerate() {
        let Some(geometry) = cell.multicell() else {
            runs.extend(open.take().map(|(run, _)| run));
            continue;
        };
        let continues = open.as_ref().is_some_and(|(_, last)| {
            last.with_offset(last.dx().saturating_add(1), last.dy()) == Some(geometry)
        });
        if let (true, Some((run, last))) = (continues, open.as_mut()) {
            run.len += 1;
            *last = geometry;
        } else {
            runs.extend(open.take().map(|(run, _)| run));
            open = Some((
                BlockRun {
                    row: row_idx,
                    start: col,
                    len: 1,
                    first: geometry,
                },
                geometry,
            ));
        }
    }
    runs.extend(open.map(|(run, _)| run));
}

/// Blank `run` and, when it starts at its block's left edge, the block's
/// other rows that still hold it, including when its top rows were evicted.
/// Rows are the whole of the grid, scrollback
/// included: a resize leaves no torn block anywhere.
///
/// A row of the block's span with no block mark holds no block cell, so there
/// is nothing on it to blank and it is not touched. That matters in
/// scrollback: a block whose top row scrolled off the screen can have lost its
/// lower rows to a scroll, and a row that took their place may be compressed.
/// Every marked row the caller passes must already be decompressed.
fn blank_run_and_block(rows: &mut [Row], run: BlockRun, tag: &FormatTag) {
    rows[run.row].blank_cells(run.start..run.start + run.len, tag);
    if run.first.dx() != 0 {
        return;
    }
    let dy = usize::from(run.first.dy());
    for offset in 0..run.first.rows() {
        // A row above the first one held was evicted.
        let Some(row_idx) = (run.row + offset).checked_sub(dy) else {
            continue;
        };
        if row_idx == run.row {
            continue;
        }
        if row_idx >= rows.len() {
            break;
        }
        if rows[row_idx].blocks() == RowBlocks::Absent {
            continue;
        }
        let Some(row_geometry) = u8::try_from(offset)
            .ok()
            .and_then(|dy| run.first.with_offset(0, dy))
        else {
            continue;
        };
        rows[row_idx].blank_block_row(run.start, row_geometry, Some(tag));
    }
}

/// A cell of a block as a reflow placed it, and where it was before.
#[derive(Clone, Copy, Debug)]
pub(in crate::buffer) struct PlacedBlockCell {
    new_row: usize,
    new_col: usize,
    old_row: usize,
    old_col: usize,
    geometry: MulticellGeometry,
}

/// Append to `placed` every block cell of a line that was re-wrapped into
/// `new_rows` (row number `first_row` on), with the place it held before.
///
/// `old_first_row` is the row number the line's first old row had, and
/// `old_row_starts` holds where each old row of the line after the first
/// began in the line's cells, in order.
pub(in crate::buffer) fn placed_block_cells(
    new_rows: &[Row],
    first_row: usize,
    old_first_row: usize,
    old_row_starts: &[usize],
    placed: &mut Vec<PlacedBlockCell>,
) {
    let mut flat = 0_usize;
    for (offset, row) in new_rows.iter().enumerate() {
        for (col, cell) in row.cells().iter().enumerate() {
            if let Some(geometry) = cell.multicell() {
                let old_row = old_row_starts.partition_point(|&start| start <= flat);
                let old_start = old_row
                    .checked_sub(1)
                    .and_then(|index| old_row_starts.get(index))
                    .copied()
                    .unwrap_or(0);
                placed.push(PlacedBlockCell {
                    new_row: first_row + offset,
                    new_col: col,
                    old_row: old_first_row + old_row,
                    old_col: flat - old_start,
                    geometry,
                });
            }
            flat += 1;
        }
    }
}

/// Whether a block, given every cell of it that the reflow placed, came out
/// whole: every cell is there, each is in the column it had, its rows are
/// consecutive and in order, and it fits a screen of `limit`.
fn block_survived(cells: &[PlacedBlockCell], limit: ScreenLimit) -> bool {
    let Some(anchor) = cells
        .iter()
        .find(|cell| cell.geometry.dx() == 0 && cell.geometry.dy() == 0)
    else {
        return false;
    };
    let geometry = anchor.geometry;
    cells.len() == geometry.columns() * geometry.rows()
        && geometry.columns() <= limit.width
        && geometry.rows() <= limit.height
        && anchor.new_col + geometry.columns() <= limit.width
        && cells.iter().all(|cell| {
            cell.geometry.with_offset(0, 0) == Some(geometry)
                && cell.new_col == cell.old_col
                && cell.new_row == anchor.new_row + usize::from(cell.geometry.dy())
        })
}

/// Blank, in rows just re-wrapped for `limit`, every block that did not come
/// out whole and in the place it was. Blanks are default cells.
///
/// A block is judged over all of its cells, found by where they were before
/// the reflow (a block is the cells that shared one top left corner), and is
/// kept or erased on every row together. The rows it landed on are no guide:
/// a reflow can join a block's rows with those of its neighbours, and a
/// cell's new neighbours may belong to another block.
pub(in crate::buffer) fn erase_unsound_blocks(
    rows: &mut [Row],
    placed: &[PlacedBlockCell],
    limit: ScreenLimit,
) {
    let tag = FormatTag::default();
    let mut blocks: HashMap<(usize, usize), Vec<PlacedBlockCell>> = HashMap::new();
    for cell in placed {
        let corner = cell
            .old_row
            .checked_sub(usize::from(cell.geometry.dy()))
            .zip(cell.old_col.checked_sub(usize::from(cell.geometry.dx())));
        match corner {
            Some(corner) => blocks.entry(corner).or_default().push(*cell),
            // The block's corner lies before the first row or column: it is
            // not whole.
            None => rows[cell.new_row].blank_cells(cell.new_col..cell.new_col + 1, &tag),
        }
    }
    for cells in blocks.values() {
        if !block_survived(cells, limit) {
            for cell in cells {
                rows[cell.new_row].blank_cells(cell.new_col..cell.new_col + 1, &tag);
            }
        }
    }
}

impl Buffer {
    /// Erase, wherever it is, scrollback included, every block that is larger
    /// than a screen of `limit` or reaches past its right edge. History is
    /// rewritten by a resize, so this is the one erasure that edits it. On the
    /// alternate screen, which never reflows, this is also what removes a
    /// block the new right edge would cut.
    ///
    /// A buffer that never held a block costs one pass over the row marks.
    pub(in crate::buffer) fn erase_blocks_that_do_not_fit(&mut self, limit: ScreenLimit) {
        if self
            .rows
            .iter()
            .all(|row| row.blocks() == RowBlocks::Absent)
        {
            return;
        }
        self.erase_blocks_that_do_not_fit_found(limit);
    }

    #[cold]
    #[inline(never)]
    fn erase_blocks_that_do_not_fit_found(&mut self, limit: ScreenLimit) {
        let marked: Vec<usize> = self
            .rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.blocks() != RowBlocks::Absent)
            .map(|(index, _)| index)
            .collect();
        // Restore each stretch of marked rows once, not each row on its own.
        let mut stretch_start = 0;
        while stretch_start < marked.len() {
            let mut stretch_end = stretch_start;
            while stretch_end + 1 < marked.len()
                && marked[stretch_end + 1] == marked[stretch_end] + 1
            {
                stretch_end += 1;
            }
            self.ensure_decompressed(marked[stretch_start]..marked[stretch_end] + 1);
            stretch_start = stretch_end + 1;
        }
        let (rows, cache, _) = self.rows.split_mut();
        let mut runs = Vec::new();
        for &row_idx in &marked {
            block_runs(row_idx, &rows[row_idx], &mut runs);
        }
        let tag = FormatTag::default();
        for run in runs {
            let too_big = run.first.columns() > limit.width
                || run.first.rows() > limit.height
                || run.start + run.len > limit.width;
            if too_big {
                blank_run_and_block(rows, run, &tag);
            }
        }
        for &row_idx in &marked {
            cache[row_idx] = None;
        }
    }

    /// Erase, whole, every block of the rows at `range` that reaches past
    /// column `width`, before those rows are cut there.
    ///
    /// The rows of `range` must not be compressed.
    pub(in crate::buffer) fn erase_blocks_cut_at(&mut self, range: Range<usize>, width: usize) {
        if self.rows[range.clone()]
            .iter()
            .all(|row| row.blocks() == RowBlocks::Absent)
        {
            return;
        }
        // Erasing a block writes the rows it covers around the range too.
        let reach = range.start.saturating_sub(MAX_BLOCK_ROWS)
            ..range
                .end
                .saturating_add(MAX_BLOCK_ROWS)
                .min(self.rows.len());
        self.ensure_decompressed(reach.clone());
        let (rows, cache, _) = self.rows.split_mut();
        let mut runs = Vec::new();
        for row_idx in range {
            block_runs(row_idx, &rows[row_idx], &mut runs);
        }
        let tag = FormatTag::default();
        for run in runs {
            if run.start + run.len > width {
                blank_run_and_block(rows, run, &tag);
            }
        }
        for entry in &mut cache[reach] {
            *entry = None;
        }
    }

    /// Erase every block that continues into row `row_idx` from the row above:
    /// the blocks a cut just above that row would tear. The block goes on every
    /// row it covers, and those rows are restored first, compressed or not.
    pub(in crate::buffer) fn erase_blocks_continuing_into_row(&mut self, row_idx: usize) {
        if self
            .rows
            .get(row_idx)
            .is_none_or(|row| row.blocks() == RowBlocks::Absent)
        {
            return;
        }
        self.ensure_decompressed(row_idx..row_idx + 1);
        let mut runs = Vec::new();
        block_runs(row_idx, &self.rows[row_idx], &mut runs);
        runs.retain(|run| run.first.dy() > 0);
        if runs.is_empty() {
            return;
        }
        let reach = row_idx.saturating_sub(MAX_BLOCK_ROWS)
            ..row_idx.saturating_add(MAX_BLOCK_ROWS).min(self.rows.len());
        self.ensure_decompressed(reach.clone());
        let (rows, cache, _) = self.rows.split_mut();
        let tag = FormatTag::default();
        for run in runs {
            blank_run_and_block(rows, run, &tag);
        }
        for entry in &mut cache[reach] {
            *entry = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::{cell_width::WidthSource, modes::irm::Irm, tchar::TChar};

    use super::super::MulticellBlock;
    use super::super::tests::{assert_marks_cover_cells, block, geometries, scaled, sizing};
    use super::*;

    // --- Resizing ---------------------------------------------------------

    /// How many cells of blocks the grid holds, scrollback included.
    fn block_cells_held(buf: &Buffer) -> usize {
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

    /// A buffer `width` columns by 6 rows with a block 2 scaled cells (2 columns,
    /// 2 rows) at the top left cell (`col`, `row`).
    fn buffer_with_tall_block(width: usize, col: usize, row: usize) -> Buffer {
        let mut buf = Buffer::new(width, 6);
        buf.set_cursor_pos(Some(col), Some(row));
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        buf
    }

    /// A 2-column buffer with two tall blocks side by side in the wrapped
    /// text, so each block's lower row is joined to the rows around it: the
    /// first at rows 1 and 2, the second at rows 3 and 4.
    fn two_blocks_whose_rows_are_joined() -> Buffer {
        let mut buf = Buffer::new(2, 24);
        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_multicells(scaled(2), &[block(b'a', 1), block(b'Z', 1)], Irm::Replace);
        assert_eq!(block_cells_held(&buf), 8);
        buf
    }

    /// A 20-column, 4-row buffer whose first row holds the top of a block 3
    /// rows tall while its two lower rows are blank, as a scroll leaves a
    /// block that straddled the top of the screen; the rows are then pushed
    /// into scrollback and the two lower rows compressed.
    fn compressed_scrollback_with_a_block_missing_its_lower_rows() -> Buffer {
        let mut buf = Buffer::new(20, 4).with_scrollback_limit(1000);
        buf.insert_multicells(scaled(3), &[block(b'a', 1)], Irm::Replace);
        assert_eq!(buf.rows[2].blocks(), RowBlocks::Tall);
        for lower in [1, 2] {
            let mut row = Row::new(20);
            row.blank_cells(0..20, &FormatTag::default());
            buf.rows[lower] = row;
            buf.rows.cache_mut()[lower] = None;
        }
        buf.set_cursor_pos(Some(0), Some(3));
        for _ in 0..600 {
            buf.handle_lf();
            buf.handle_cr();
            buf.insert_text(&[TChar::Ascii(b'x'); 10]);
        }
        let _ = buf.compact_idle_scrollback(usize::MAX);
        // The block's top row stays out of the compressed run, so restoring it
        // does not restore the rows below it.
        buf.rows[0].ensure_live();
        let _ = buf.compress_idle_scrollback(usize::MAX);
        assert!(!buf.rows[0].is_evicted());
        assert!(
            buf.rows[2].is_evicted(),
            "the replaced lower rows are compressed"
        );
        buf
    }

    #[test]
    fn a_resize_erases_a_scrolled_off_block_whose_lower_rows_are_compressed() {
        let mut buf = compressed_scrollback_with_a_block_missing_its_lower_rows();
        // Too short for the block: it is erased, and the rows that no longer
        // hold it are left as they are.
        let _ = buf.set_size(20, 2, 0);
        let len = buf.rows.len();
        buf.ensure_decompressed(0..len);
        assert_eq!(block_cells_held(&buf), 0);
        assert_marks_cover_cells(&buf);
    }

    #[test]
    fn a_reflow_that_joins_the_rows_of_two_blocks_keeps_neither_half() {
        let mut buf = two_blocks_whose_rows_are_joined();
        let _ = buf.set_size(132, 24, 0);
        // Each block's lower row moved to another column, so neither block
        // is whole. The upper row of one must not stay beside the lower row
        // of the other, which has the same size.
        assert_eq!(block_cells_held(&buf), 0);
        assert_marks_cover_cells(&buf);
    }

    #[test]
    fn a_reflow_of_the_parked_primary_keeps_no_half_block() {
        let mut buf = two_blocks_whose_rows_are_joined();
        buf.switch_to_alternate();
        let _ = buf.set_size(132, 24, 0);
        buf.switch_to_primary();
        assert_eq!(block_cells_held(&buf), 0);
        assert_marks_cover_cells(&buf);
    }

    #[test]
    fn a_block_whose_rows_keep_their_columns_survives_a_width_change() {
        let mut buf = buffer_with_tall_block(20, 12, 2);
        let before = geometries(&buf);
        assert_eq!(before.len(), 4);
        for width in [30, 14, 25, 20] {
            let _ = buf.set_size(width, 6, 0);
            assert_eq!(geometries(&buf), before, "width {width}");
            assert_marks_cover_cells(&buf);
        }
    }

    #[test]
    fn a_block_with_text_before_it_survives_when_the_text_does_not_move_it() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_text(&[TChar::Ascii(b'x'); 4]);
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        let before = geometries(&buf);
        let _ = buf.set_size(40, 6, 0);
        assert_eq!(geometries(&buf), before);
    }

    #[test]
    fn a_block_that_the_new_width_cuts_in_two_is_erased() {
        let mut buf = buffer_with_tall_block(20, 12, 2);
        let _ = buf.set_size(13, 6, 0);
        assert_eq!(block_cells_held(&buf), 0);
    }

    #[test]
    fn a_block_wider_than_the_new_width_is_erased() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);
        assert_eq!(block_cells_held(&buf), 9);
        let _ = buf.set_size(2, 6, 0);
        assert_eq!(block_cells_held(&buf), 0);
    }

    #[test]
    fn a_block_taller_than_the_new_height_is_erased_by_a_height_change_alone() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);
        let _ = buf.set_size(20, 2, 0);
        assert_eq!(block_cells_held(&buf), 0);
    }

    #[test]
    fn a_block_that_fits_the_smaller_screen_is_kept() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);
        let before = geometries(&buf);
        let _ = buf.set_size(9, 3, 0);
        assert_eq!(geometries(&buf), before);
    }

    #[test]
    fn a_block_whose_rows_are_pushed_apart_by_a_rewrap_is_erased() {
        let mut buf = Buffer::new(20, 6);
        buf.set_cursor_pos(Some(2), Some(2));
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        // Text after the block makes the block's top row long enough to wrap
        // when narrowed; its lower row stays short.
        buf.insert_text(&[TChar::Ascii(b'x'); 11]);
        assert_eq!(block_cells_held(&buf), 4);
        let _ = buf.set_size(10, 6, 0);
        assert_eq!(
            block_cells_held(&buf),
            0,
            "neither row of the block is left"
        );
    }

    #[test]
    fn a_block_one_row_tall_that_a_rewrap_moves_to_other_columns_is_erased() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_text(&[TChar::Ascii(b'x'); 10]);
        buf.insert_multicells(sizing(), &[block(b'a', 2)], Irm::Replace);
        assert_eq!(block_cells_held(&buf), 2);
        // The block now starts in column 4 of the second row, whole and in
        // reach, but not where it was.
        let _ = buf.set_size(6, 6, 0);
        assert_eq!(block_cells_held(&buf), 0);
    }

    #[test]
    fn a_block_one_row_tall_that_a_rewrap_leaves_in_its_columns_survives() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_text(&[TChar::Ascii(b'x'); 2]);
        buf.insert_multicells(sizing(), &[block(b'a', 2)], Irm::Replace);
        buf.insert_text(&[TChar::Ascii(b'y'); 12]);
        let before = geometries(&buf);
        let _ = buf.set_size(6, 6, 0);
        assert_eq!(geometries(&buf), before);
    }

    #[test]
    fn erasing_a_block_by_reflow_leaves_default_blanks_and_the_other_text() {
        let mut buf = buffer_with_tall_block(20, 12, 2);
        buf.set_cursor_pos(Some(0), Some(2));
        buf.insert_text(&[TChar::Ascii(b'k'); 3]);
        let _ = buf.set_size(13, 6, 0);
        let row = buf
            .rows
            .iter()
            .find(|row| {
                row.cells()
                    .first()
                    .is_some_and(|cell| *cell.tchar() == b'k')
            })
            .unwrap();
        assert_eq!(*row.cells()[2].tchar(), b'k');
        assert!(
            row.cells()[12..]
                .iter()
                .all(|cell| { *cell.tchar() == b' ' && *cell.tag() == FormatTag::default() })
        );
    }

    #[test]
    fn a_block_in_the_scrollback_survives_a_width_change_and_goes_when_too_big() {
        let mut buf = buffer_with_tall_block(20, 12, 0);
        for _ in 0..10 {
            buf.handle_lf();
        }
        assert!(buf.rows.len() > buf.height);
        let before = geometries(&buf);
        assert_eq!(before.len(), 4);
        let _ = buf.set_size(30, 6, 0);
        assert_eq!(geometries(&buf), before, "kept by a reflow");
        let _ = buf.set_size(30, 1, 0);
        assert_eq!(block_cells_held(&buf), 0, "gone from the scrollback");
    }

    #[test]
    fn a_block_whose_top_row_was_evicted_is_blanked_by_a_width_change() {
        use freminal_common::buffer_states::{cursor::StateColors, format_tag::FormatTag};
        use freminal_common::colors::TerminalColor;

        let mut buf = Buffer::new(20, 4).with_scrollback_limit(1);
        buf.current_tag = FormatTag {
            colors: StateColors::default().with_background_color(TerminalColor::Blue),
            ..FormatTag::default()
        };
        buf.set_cursor_pos(Some(12), Some(0));
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        buf.current_tag = FormatTag::default();
        // Two lines scroll off the top; with one line of history kept, the
        // block's top row is evicted and its lower row is the oldest line.
        buf.set_cursor_pos(Some(0), Some(3));
        buf.handle_lf();
        buf.handle_lf();
        assert_eq!(
            block_cells_held(&buf),
            2,
            "only the lower row of the block is left"
        );
        assert!(
            buf.rows.iter().all(|row| row.blocks() != RowBlocks::Tall
                || row
                    .cells()
                    .iter()
                    .all(|cell| cell.multicell().is_none_or(|geometry| geometry.dy() > 0))),
            "no top row remains"
        );

        let _ = buf.set_size(30, 4, 0);

        assert_eq!(block_cells_held(&buf), 0, "the remainder is erased");
        assert!(
            buf.rows.iter().all(|row| row
                .cells()
                .iter()
                .all(|cell| *cell.tchar() == b' ' && *cell.tag() == FormatTag::default())),
            "every cell the block held is a default blank"
        );
    }

    #[test]
    fn a_compressed_block_row_is_erased_when_the_block_is_too_big() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(scaled(3), &[block(b'b', 1)], Irm::Replace);
        for _ in 0..40 {
            buf.handle_lf();
        }
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let visible_start = buf.visible_window_start(0);
        assert!(buf.compress_scrollback_block(0, visible_start.min(256)));
        let _ = buf.set_size(20, 2, 0);
        assert_eq!(block_cells_held(&buf), 0);
    }

    #[test]
    fn rows_without_blocks_are_not_touched_by_the_block_checks() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_text(&[TChar::Ascii(b'x'); 30]);
        let _ = buf.set_size(7, 3, 0);
        assert!(buf.rows.iter().all(|row| row.blocks() == RowBlocks::Absent));
    }

    fn alternate_with_tall_block(col: usize, row: usize) -> Buffer {
        let mut buf = Buffer::new(20, 6);
        buf.switch_to_alternate();
        buf.set_cursor_pos(Some(col), Some(row));
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        buf
    }

    #[test]
    fn on_the_alternate_screen_a_block_across_the_new_right_edge_is_erased() {
        let mut buf = alternate_with_tall_block(12, 2);
        let _ = buf.set_size(13, 6, 0);
        assert_eq!(block_cells_held(&buf), 0);
    }

    #[test]
    fn on_the_alternate_screen_a_block_beyond_the_new_right_edge_is_erased() {
        let mut buf = alternate_with_tall_block(12, 2);
        let _ = buf.set_size(8, 6, 0);
        assert_eq!(block_cells_held(&buf), 0);
    }

    #[test]
    fn on_the_alternate_screen_a_block_survives_a_wider_screen_and_a_clear_edge() {
        let mut buf = alternate_with_tall_block(12, 2);
        let before = geometries(&buf);
        let _ = buf.set_size(30, 6, 0);
        assert_eq!(geometries(&buf), before);
        let _ = buf.set_size(14, 6, 0);
        assert_eq!(geometries(&buf), before);
    }

    #[test]
    fn on_the_alternate_screen_a_block_split_by_dropped_rows_is_erased() {
        // Shrinking to 3 rows drops the top 3: the block on rows 2 and 3 loses
        // its top.
        let mut buf = alternate_with_tall_block(12, 2);
        let _ = buf.set_size(20, 3, 0);
        assert_eq!(block_cells_held(&buf), 0);
    }

    #[test]
    fn on_the_alternate_screen_a_block_whose_rows_are_all_kept_survives_a_height_change() {
        let mut buf = alternate_with_tall_block(12, 2);
        let before = geometries(&buf);
        let _ = buf.set_size(20, 4, 0);
        assert_eq!(geometries(&buf), before);
        let _ = buf.set_size(20, 9, 0);
        assert_eq!(geometries(&buf), before);
    }

    #[test]
    fn a_block_on_the_screen_parked_behind_the_alternate_is_checked_too() {
        let mut buf = buffer_with_tall_block(20, 12, 2);
        buf.switch_to_alternate();
        let _ = buf.set_size(13, 6, 0);
        buf.switch_to_primary();
        assert_eq!(block_cells_held(&buf), 0);
    }
    #[test]
    fn a_block_of_spaces_below_the_cursor_is_not_dropped_as_blank_padding() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_text(&[TChar::Ascii(b'p'); 3]);
        buf.set_cursor_pos(Some(5), Some(3));
        let space = MulticellBlock {
            text: TChar::Space,
            width: 1,
            source: WidthSource::Explicit,
        };
        buf.insert_multicells(scaled(2), &[space], Irm::Replace);
        assert_eq!(block_cells_held(&buf), 4);
        buf.set_cursor_pos(Some(0), Some(0));
        let _ = buf.set_size(20, 2, 0);
        assert_eq!(block_cells_held(&buf), 4, "the rows holding the block stay");
        let _ = buf.set_size(30, 2, 0);
        assert_eq!(block_cells_held(&buf), 4);
    }
}
