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

use std::collections::{HashMap, HashSet};

use freminal_common::buffer_states::{format_tag::FormatTag, text_sizing::MulticellGeometry};

use crate::row::{Row, RowBlocks};

use super::super::Buffer;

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

impl BlockRun {
    /// Whether the stretch is the whole of its block's row: it starts at the
    /// block's left edge and reaches its right edge.
    fn is_whole(self) -> bool {
        self.first.dx() == 0 && self.len == self.first.columns()
    }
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
/// other rows that still hold it. Rows are the whole of the grid, scrollback
/// included: a resize leaves no torn block anywhere.
fn blank_run_and_block(rows: &mut [Row], run: BlockRun, tag: &FormatTag) {
    rows[run.row].blank_cells(run.start..run.start + run.len, tag);
    if run.first.dx() != 0 {
        return;
    }
    let Some(top) = run.row.checked_sub(usize::from(run.first.dy())) else {
        return;
    };
    for offset in 0..run.first.rows() {
        let row_idx = top + offset;
        if row_idx == run.row {
            continue;
        }
        if row_idx >= rows.len() {
            break;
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

/// The cells of a line, after it was re-wrapped into `new_rows` (row number
/// `first_row` on), that no longer sit in the column they had: as
/// `(row, column)` pairs. `old_row_starts` holds where each old row of the line
/// began in the line's cells, in order.
pub(in crate::buffer) fn moved_block_cells(
    new_rows: &[Row],
    first_row: usize,
    old_row_starts: &[usize],
    moved: &mut Vec<(usize, usize)>,
) {
    let mut flat = 0_usize;
    for (offset, row) in new_rows.iter().enumerate() {
        for (col, cell) in row.cells().iter().enumerate() {
            if cell.multicell().is_some() {
                let old_row = old_row_starts.partition_point(|&start| start <= flat);
                let old_start = old_row
                    .checked_sub(1)
                    .and_then(|index| old_row_starts.get(index))
                    .copied()
                    .unwrap_or(0);
                if flat - old_start != col {
                    moved.push((first_row + offset, col));
                }
            }
            flat += 1;
        }
    }
}

/// Blank, in rows just re-wrapped for `limit`, every block that is not whole
/// and in the place it was: the blocks of `moved` cells, those whose rows are
/// no longer consecutive and in order, and those that do not fit `limit`.
/// Blanks are default cells.
pub(in crate::buffer) fn erase_unsound_blocks(
    rows: &mut [Row],
    moved: &[(usize, usize)],
    limit: ScreenLimit,
) {
    let tag = FormatTag::default();
    let mut scratch = Vec::new();
    for &(row_idx, col) in moved {
        scratch.clear();
        block_runs(row_idx, &rows[row_idx], &mut scratch);
        if let Some(run) = scratch
            .iter()
            .copied()
            .find(|run| (run.start..run.start + run.len).contains(&col))
        {
            blank_run_and_block(rows, run, &tag);
        }
    }

    let mut runs = Vec::new();
    for (row_idx, row) in rows.iter().enumerate() {
        if row.blocks() != RowBlocks::Absent {
            block_runs(row_idx, row, &mut runs);
        }
    }
    let whole_by_place: HashMap<(usize, usize), BlockRun> = runs
        .iter()
        .filter(|run| run.is_whole())
        .map(|run| ((run.row, run.start), *run))
        .collect();
    let mut sound: HashSet<(usize, usize)> = HashSet::new();
    for run in runs
        .iter()
        .filter(|run| run.is_whole() && run.first.dy() == 0)
    {
        let fits = run.first.columns() <= limit.width
            && run.first.rows() <= limit.height
            && run.start + run.len <= limit.width;
        let stacked = fits
            && (1..run.first.rows()).all(|offset| {
                let expected = u8::try_from(offset)
                    .ok()
                    .and_then(|dy| run.first.with_offset(0, dy));
                whole_by_place
                    .get(&(run.row + offset, run.start))
                    .is_some_and(|below| Some(below.first) == expected)
            });
        if stacked {
            sound.extend((0..run.first.rows()).map(|offset| (run.row + offset, run.start)));
        }
    }
    for run in runs {
        if !sound.contains(&(run.row, run.start)) {
            blank_run_and_block(rows, run, &tag);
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

    /// Erase every block that continues into row `row_idx` from the row above:
    /// the blocks a cut just above that row would tear.
    pub(in crate::buffer) fn erase_blocks_continuing_into_row(&mut self, row_idx: usize) {
        if self
            .rows
            .get(row_idx)
            .is_none_or(|row| row.blocks() == RowBlocks::Absent)
        {
            return;
        }
        self.ensure_decompressed(row_idx..row_idx + 1);
        let (rows, cache, _) = self.rows.split_mut();
        let mut runs = Vec::new();
        block_runs(row_idx, &rows[row_idx], &mut runs);
        let tag = FormatTag::default();
        for run in runs.into_iter().filter(|run| run.first.dy() > 0) {
            blank_run_and_block(rows, run, &tag);
        }
        cache[row_idx] = None;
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
