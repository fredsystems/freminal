// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! [`ReflowRemap`] — how a resize moved every row.
//!
//! Reflow re-wraps logical lines, so the row count and the row boundaries
//! change. Every stored [`RowNumber`] that referred to a pre-reflow row (prompt
//! marks, command-block boundaries, kitty placements)
//! has to be translated to the row that now holds the same content. Reflow
//! installs its rows at fresh numbers (`base = old.next_number()`), so a number
//! that is *not* translated falls below the new base and is detectably invalid
//! instead of silently aliasing some other row.
//!
//! A resize that only drops blank rows from the bottom of the primary screen
//! renumbers nothing, but it does re-issue the dropped rows' numbers to the
//! next rows written. It is recorded as a *cut* stage: rows kept map to
//! themselves, dropped rows are gone (an anchor on one is dropped, except a
//! later boundary of a surviving region, which is clamped to the last kept
//! row), and a row past the old end keeps its distance from the new end. A cut is a single record,
//! however many rows are kept.
//!
//! The reflow stage is built from the bookkeeping reflow already does (which
//! logical line each old row belonged to, its flat cell offset within that
//! line, and where each logical line's new rows begin); it adds no pass over
//! the rows.
//!
//! Two anchors are provided, because the two kinds of stored row reference
//! anchor to different ends of an old row that re-wraps into several rows:
//!
//! - [`ReflowRemap::map_start`]: anchors to the row's *first* cell. Used for
//!   "start" fields (prompt start, placement origin). Strict: a row a cut
//!   dropped has no translation.
//! - [`ReflowRemap::map_start_clamped`]: as `map_start`, except that a cut
//!   clamps a dropped row to the last kept row. Used for the command and output
//!   start of a block that survived.
//! - [`ReflowRemap::map_end`]: anchors to the row's *last* cell. Used for the
//!   inclusive end of a region (`end_row`), so a row that re-wraps into several
//!   narrower rows does not shrink the region to its first piece. A cut clamps
//!   a dropped row to the last kept row.

use conv2::ValueFrom;
use freminal_common::buffer_states::row_number::RowNumber;

/// Where one pre-reflow row sat within its logical line.
#[derive(Debug, Clone, Copy)]
pub(in crate::buffer) struct OldRowMeta {
    /// Index of the logical line the old row belonged to.
    pub line: usize,
    /// Flat cell offset of the old row's first cell within that line.
    pub flat_start: usize,
    /// Number of cells the old row stored.
    pub cells: usize,
}

/// One reflow's row translation. See the module docs.
#[derive(Debug, Clone)]
struct ReflowStage {
    /// Number of the first pre-reflow row.
    old_base: RowNumber,
    /// Number of the first post-reflow row.
    new_base: RowNumber,
    /// Per pre-reflow row, in order.
    old_rows: Vec<OldRowMeta>,
    /// Per logical line: index of the first post-reflow row it produced.
    line_new_starts: Vec<usize>,
    /// Per post-reflow row: the number of cells it stores.
    new_row_cells: Vec<usize>,
}

impl ReflowStage {
    /// Index of the pre-reflow row numbered `row`, if this stage covers it.
    ///
    /// `None` for a row in another namespace, already evicted before the
    /// reflow, or past the end of the pre-reflow rows.
    fn old_index(&self, row: RowNumber) -> Option<usize> {
        // `rows_after` is `None` across namespaces.
        row.rows_after(self.old_base)
            .filter(|&index| index < self.old_rows.len())
    }

    /// Translate a flat offset within logical line `line` to the post-reflow
    /// row index whose cell span contains it.
    fn offset_to_new_row(&self, line: usize, flat_offset: usize) -> Option<usize> {
        self.offset_to_new_cell(line, flat_offset)
            .map(|(new_idx, _)| new_idx)
    }

    /// Translate a flat offset within logical line `line` to the post-reflow
    /// `(row index, column)` of the cell at that offset.
    ///
    /// An offset past the end of the line's content (a position in the blank
    /// space after the text) lands on the line's last new row with the column
    /// extended past that row's cells, as the live cursor's reflow does; the
    /// caller clamps it to the new width.
    fn offset_to_new_cell(&self, line: usize, flat_offset: usize) -> Option<(usize, usize)> {
        let line_start = *self.line_new_starts.get(line)?;
        // The line's new rows span [line_start, line_end).
        let line_end = self
            .line_new_starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.new_row_cells.len());

        let mut acc = 0usize;
        for new_idx in line_start..line_end {
            let cells = self.new_row_cells.get(new_idx).copied().unwrap_or(0);
            // A zero-width row (empty logical line) still anchors offset 0.
            if flat_offset < acc + cells.max(1) {
                return Some((new_idx, flat_offset - acc));
            }
            acc += cells;
        }
        // Offset past the end of the line's content: clamp to the line's last
        // new row (the cursor remap uses the same fallback).
        let last = line_end.saturating_sub(1).max(line_start);
        let last_cells = self.new_row_cells.get(last).copied().unwrap_or(0);
        Some((last, flat_offset.saturating_sub(acc) + last_cells))
    }

    /// The post-reflow `(row, column)` of the cell at column `x` of the old
    /// row numbered `row`.
    fn map_cell(&self, row: RowNumber, x: usize) -> Option<(RowNumber, usize)> {
        let meta = self.old_rows.get(self.old_index(row)?)?;
        let (new_idx, new_x) = self.offset_to_new_cell(meta.line, meta.flat_start + x)?;
        Some((self.new_base.saturating_add(new_idx), new_x))
    }

    /// Like [`Self::map_cell`], but a row past the end of the pre-reflow rows
    /// keeps its distance from the end instead of being unmappable.
    ///
    /// `row` must be in the namespace this stage renumbers.
    fn follow_cell(&self, row: RowNumber, x: usize) -> MappedCell {
        // `None` here means the row was evicted before the reflow.
        let Some(index) = row.rows_after(self.old_base) else {
            return MappedCell::Gone;
        };
        let Some(meta) = self.old_rows.get(index) else {
            // Past the end: same distance from the new end, same column.
            let past_end = index.saturating_sub(self.old_rows.len());
            let new_index = self.new_row_cells.len().saturating_add(past_end);
            return MappedCell::At(self.new_base.saturating_add(new_index), x);
        };
        self.offset_to_new_cell(meta.line, meta.flat_start + x)
            .map_or(MappedCell::Gone, |(new_idx, new_x)| {
                MappedCell::At(self.new_base.saturating_add(new_idx), new_x)
            })
    }

    fn map_start(&self, row: RowNumber) -> Option<RowNumber> {
        let meta = self.old_rows.get(self.old_index(row)?)?;
        let new_idx = self.offset_to_new_row(meta.line, meta.flat_start)?;
        Some(self.new_base.saturating_add(new_idx))
    }

    fn map_end(&self, row: RowNumber) -> Option<RowNumber> {
        let meta = self.old_rows.get(self.old_index(row)?)?;
        let last_cell = meta.flat_start + meta.cells.saturating_sub(1);
        let new_idx = self.offset_to_new_row(meta.line, last_cell)?;
        Some(self.new_base.saturating_add(new_idx))
    }
}

/// Blank rows dropped from the bottom of a store: nothing was renumbered.
#[derive(Debug, Clone, Copy)]
struct CutStage {
    /// Number of the first row of the store.
    base: RowNumber,
    /// Rows the store kept.
    kept: usize,
    /// Rows dropped from the bottom, whose numbers the next rows written take.
    dropped: usize,
}

impl CutStage {
    /// Index of the row numbered `row`, which may be past the kept rows.
    fn old_index(&self, row: RowNumber) -> Option<usize> {
        row.rows_after(self.base)
    }

    /// `row` if it is one of the kept rows.
    fn map_row(&self, row: RowNumber) -> Option<RowNumber> {
        self.old_index(row)
            .filter(|&index| index < self.kept)
            .map(|_| row)
    }

    /// Where a boundary of a region that sat on `row` is now: a kept row
    /// stays, and a dropped one moves to the last kept row, the last row of the
    /// region that still exists. `None` when nothing was kept, and for a row
    /// that is not one of the stage's.
    fn map_clamped(&self, row: RowNumber) -> Option<RowNumber> {
        let index = self.old_index(row)?;
        if index < self.kept {
            Some(row)
        } else if index < self.kept.saturating_add(self.dropped) {
            self.base.saturating_add(self.kept.checked_sub(1)?).into()
        } else {
            None
        }
    }

    /// Kept rows map to themselves; dropped rows are gone; a row past the old
    /// end keeps its distance from the end, which moved up by `dropped`.
    fn follow_cell(&self, row: RowNumber, x: usize) -> MappedCell {
        let Some(index) = self.old_index(row) else {
            return MappedCell::Gone;
        };
        if index < self.kept {
            return MappedCell::At(row, x);
        }
        if index < self.kept.saturating_add(self.dropped) {
            return MappedCell::Gone;
        }
        i64::value_from(self.dropped)
            .ok()
            .and_then(|dropped| row.checked_offset(-dropped))
            .map_or(MappedCell::Gone, |moved| MappedCell::At(moved, x))
    }
}

/// One step of a [`ReflowRemap`].
#[derive(Debug, Clone)]
enum RemapStage {
    /// A width change re-wrapped the rows.
    Reflow(ReflowStage),
    /// Blank rows were dropped from the bottom.
    Cut(CutStage),
}

impl RemapStage {
    fn map_start(&self, row: RowNumber) -> Option<RowNumber> {
        match self {
            Self::Reflow(stage) => stage.map_start(row),
            Self::Cut(stage) => stage.map_row(row),
        }
    }

    /// Like [`Self::map_start`], except that a cut moves a dropped row to the
    /// last kept row instead of losing it. A reflow stays strict.
    fn map_start_clamped(&self, row: RowNumber) -> Option<RowNumber> {
        match self {
            Self::Reflow(stage) => stage.map_start(row),
            Self::Cut(stage) => stage.map_clamped(row),
        }
    }

    fn map_end(&self, row: RowNumber) -> Option<RowNumber> {
        match self {
            Self::Reflow(stage) => stage.map_end(row),
            Self::Cut(stage) => stage.map_clamped(row),
        }
    }

    fn map_cell(&self, row: RowNumber, x: usize) -> Option<(RowNumber, usize)> {
        match self {
            Self::Reflow(stage) => stage.map_cell(row, x),
            Self::Cut(stage) => stage.map_row(row).map(|row| (row, x)),
        }
    }

    fn follow_cell(&self, row: RowNumber, x: usize) -> MappedCell {
        match self {
            Self::Reflow(stage) => stage.follow_cell(row, x),
            Self::Cut(stage) => stage.follow_cell(row, x),
        }
    }

    /// Number of the first row the stage covered.
    const fn old_base(&self) -> RowNumber {
        match self {
            Self::Reflow(stage) => stage.old_base,
            Self::Cut(stage) => stage.base,
        }
    }

    /// `true` if `row` is in the namespace this stage renumbers.
    const fn covers_namespace(&self, row: RowNumber) -> bool {
        row.is_alternate() == self.old_base().is_alternate()
    }
}

/// Where a cell reference lands after a resize. See [`ReflowRemap::follow_cell`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MappedCell {
    /// The cell's row and column after the resize. The column is not clamped
    /// to the new width.
    At(RowNumber, usize),
    /// The cell's row was evicted, or dropped from the bottom of the screen
    /// as blank, before the resize, so its text no longer exists.
    Gone,
}

/// The translation produced by one or more resizes, applied oldest first.
///
/// [`Buffer::take_reflow_remap`](super::Buffer::take_reflow_remap) hands the
/// accumulated remap to the consumers that keep row numbers outside the
/// buffer (the emulator's reflow log, and through it the GUI's anchors).
/// Several resizes between two takes simply chain: each stage translates the
/// output of the previous one.
///
/// Only rows in the namespace a stage covers are touched: a primary-screen
/// stage leaves alternate-screen numbers alone and vice versa.
#[derive(Debug, Clone, Default)]
pub struct ReflowRemap {
    stages: Vec<RemapStage>,
}

impl ReflowRemap {
    /// A remap of a single reflow.
    pub(in crate::buffer) fn single(
        old_base: RowNumber,
        new_base: RowNumber,
        old_rows: Vec<OldRowMeta>,
        line_new_starts: Vec<usize>,
        new_row_cells: Vec<usize>,
    ) -> Self {
        Self {
            stages: vec![RemapStage::Reflow(ReflowStage {
                old_base,
                new_base,
                old_rows,
                line_new_starts,
                new_row_cells,
            })],
        }
    }

    /// A remap of blank rows dropped from the bottom of the store that starts
    /// at `base`: `kept` rows remain and `dropped` were removed.
    pub(in crate::buffer) fn cut(base: RowNumber, kept: usize, dropped: usize) -> Self {
        Self {
            stages: vec![RemapStage::Cut(CutStage {
                base,
                kept,
                dropped,
            })],
        }
    }

    /// Append `later`'s stages, to run after this remap's.
    pub(in crate::buffer) fn chain(&mut self, later: Self) {
        self.stages.extend(later.stages);
    }

    /// Translate a "start" row reference (anchored to the first cell of the
    /// old row) to its post-reflow row number.
    ///
    /// `None` when the row is not covered by a stage that renumbers its
    /// namespace: it was already evicted, or lay past the end of the rows. A
    /// row in a namespace no stage renumbers is returned unchanged.
    #[must_use]
    pub fn map_start(&self, row: RowNumber) -> Option<RowNumber> {
        self.fold(row, RemapStage::map_start)
    }

    /// Translate a "start" row reference like [`Self::map_start`], except that
    /// one on a row dropped from the bottom of the screen moves to the last row
    /// that was kept (`None` if none was) instead of being lost.
    ///
    /// For a later boundary of a block that survived (where its command or
    /// output began): the block's earlier rows still exist, so it keeps what
    /// it can. A reflow stage is as strict as in [`Self::map_start`].
    #[must_use]
    pub fn map_start_clamped(&self, row: RowNumber) -> Option<RowNumber> {
        self.fold(row, RemapStage::map_start_clamped)
    }

    /// Translate an "end" row reference (anchored to the last cell of the old
    /// row). See [`Self::map_start`].
    ///
    /// The end of an inclusive region that fell on a row dropped from the
    /// bottom of the screen ends on the last row that was kept instead (`None`
    /// if none was), as the region reached as far as the screen did. Every
    /// other mapping treats a dropped row as gone.
    #[must_use]
    pub fn map_end(&self, row: RowNumber) -> Option<RowNumber> {
        self.fold(row, RemapStage::map_end)
    }

    /// Translate a cell reference, column `x` of the old row numbered `row`,
    /// to the row and column the same cell has after the reflow.
    ///
    /// Unlike [`Self::map_start`] this follows the cell, not the row: a row
    /// that re-wraps into several rows maps each of its cells to the piece
    /// that now holds it. The column is not clamped to the new width. `None`
    /// under the same conditions as [`Self::map_start`].
    #[must_use]
    pub fn map_cell(&self, row: RowNumber, x: usize) -> Option<(RowNumber, usize)> {
        let mut current = (row, x);
        for stage in &self.stages {
            if !stage.covers_namespace(current.0) {
                continue;
            }
            current = stage.map_cell(current.0, current.1)?;
        }
        Some(current)
    }

    /// Translate a cell reference like [`Self::map_cell`], but keep a cell
    /// that lay past the last row the buffer had created.
    ///
    /// A selection endpoint can name a row that does not exist yet (Select All
    /// in a terminal younger than its window is tall; a drag below the text).
    /// Such a row has no text to follow, so it keeps its distance from the
    /// end of the rows: after a stage it lies the same number of rows past the
    /// new last row, in the same column. Only a row evicted before a reflow is
    /// [`MappedCell::Gone`]. A row in a namespace a stage does not renumber
    /// passes through that stage unchanged. The column is not clamped.
    #[must_use]
    pub fn follow_cell(&self, row: RowNumber, x: usize) -> MappedCell {
        let mut current = (row, x);
        for stage in &self.stages {
            if !stage.covers_namespace(current.0) {
                continue;
            }
            match stage.follow_cell(current.0, current.1) {
                MappedCell::At(next_row, next_x) => current = (next_row, next_x),
                MappedCell::Gone => return MappedCell::Gone,
            }
        }
        MappedCell::At(current.0, current.1)
    }

    /// The first row at or after `row` that the reflow still had: `row`
    /// itself, or the oldest retained row of its namespace when `row` was
    /// already evicted before the reflow.
    ///
    /// For a reference that spans rows (a placement) and so can be followed
    /// through the part of it that survived. A row in a namespace no stage
    /// renumbers is returned unchanged.
    pub(in crate::buffer) fn first_retained(&self, row: RowNumber) -> RowNumber {
        self.stages
            .iter()
            .find(|stage| stage.covers_namespace(row))
            .map_or(row, |stage| row.max(stage.old_base()))
    }

    fn fold(
        &self,
        row: RowNumber,
        map: impl Fn(&RemapStage, RowNumber) -> Option<RowNumber>,
    ) -> Option<RowNumber> {
        let mut current = row;
        for stage in &self.stages {
            if !stage.covers_namespace(current) {
                continue;
            }
            current = map(stage, current)?;
        }
        Some(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stage modelling three old rows, `[0]` and `[1]` forming one logical
    /// line of 4 + 4 cells that re-wraps to 3 + 3 + 2, and `[2]` its own line
    /// of 2 cells that stays one row. New rows therefore are
    /// `[3, 3, 2]` (line 0) and `[2]` (line 1).
    fn stage() -> ReflowRemap {
        ReflowRemap::single(
            RowNumber::new(100),
            RowNumber::new(200),
            vec![
                OldRowMeta {
                    line: 0,
                    flat_start: 0,
                    cells: 4,
                },
                OldRowMeta {
                    line: 0,
                    flat_start: 4,
                    cells: 4,
                },
                OldRowMeta {
                    line: 1,
                    flat_start: 0,
                    cells: 2,
                },
            ],
            vec![0, 3],
            vec![3, 3, 2, 2],
        )
    }

    #[test]
    fn default_remap_maps_every_row_to_itself() {
        let remap = ReflowRemap::default();
        assert_eq!(remap.map_start(RowNumber::new(5)), Some(RowNumber::new(5)));
        assert_eq!(remap.map_end(RowNumber::new(5)), Some(RowNumber::new(5)));
    }

    #[test]
    fn start_anchors_to_the_first_cell_of_the_old_row() {
        let remap = stage();
        // Old row 0 starts at flat offset 0 -> new row 0.
        assert_eq!(
            remap.map_start(RowNumber::new(100)),
            Some(RowNumber::new(200))
        );
        // Old row 1 starts at flat offset 4 -> new row 1 (cells 3..6).
        assert_eq!(
            remap.map_start(RowNumber::new(101)),
            Some(RowNumber::new(201))
        );
        // Old row 2 is its own line -> new row 3.
        assert_eq!(
            remap.map_start(RowNumber::new(102)),
            Some(RowNumber::new(203))
        );
    }

    #[test]
    fn end_anchors_to_the_last_cell_of_the_old_row() {
        let remap = stage();
        // Old row 0's last cell is flat offset 3 -> new row 1 (cells 3..6).
        assert_eq!(
            remap.map_end(RowNumber::new(100)),
            Some(RowNumber::new(201))
        );
        // Old row 1's last cell is flat offset 7 -> new row 2 (cells 6..8).
        assert_eq!(
            remap.map_end(RowNumber::new(101)),
            Some(RowNumber::new(202))
        );
        assert_eq!(
            remap.map_end(RowNumber::new(102)),
            Some(RowNumber::new(203))
        );
    }

    #[test]
    fn rows_outside_the_old_range_are_unmappable() {
        let remap = stage();
        // Below the old base (already evicted) and past the old end.
        assert_eq!(remap.map_start(RowNumber::new(99)), None);
        assert_eq!(remap.map_start(RowNumber::new(103)), None);
        assert_eq!(remap.map_end(RowNumber::new(99)), None);
        assert_eq!(remap.map_end(RowNumber::new(103)), None);
    }

    #[test]
    fn other_namespace_is_untouched() {
        let remap = stage();
        let alt = RowNumber::ALTERNATE_BASE.saturating_add(7);
        assert_eq!(remap.map_start(alt), Some(alt));
        assert_eq!(remap.map_end(alt), Some(alt));
    }

    #[test]
    fn cell_follows_the_piece_of_the_old_row_that_holds_it() {
        let remap = stage();
        // Old row 0 (4 cells) re-wraps to 3 + 1 cells: column 2 stays on new
        // row 0, column 3 moves to column 0 of new row 1.
        assert_eq!(
            remap.map_cell(RowNumber::new(100), 2),
            Some((RowNumber::new(200), 2))
        );
        assert_eq!(
            remap.map_cell(RowNumber::new(100), 3),
            Some((RowNumber::new(201), 0))
        );
        // Old row 1 starts at flat offset 4: column 0 is new row 1 column 1,
        // column 3 (flat 7) is new row 2 column 1.
        assert_eq!(
            remap.map_cell(RowNumber::new(101), 0),
            Some((RowNumber::new(201), 1))
        );
        assert_eq!(
            remap.map_cell(RowNumber::new(101), 3),
            Some((RowNumber::new(202), 1))
        );
        assert_eq!(
            remap.map_cell(RowNumber::new(102), 1),
            Some((RowNumber::new(203), 1))
        );
    }

    #[test]
    fn cell_past_the_line_content_lands_past_the_last_new_row() {
        let remap = stage();
        // Old row 2 stores 2 cells; column 5 is blank space after them.
        assert_eq!(
            remap.map_cell(RowNumber::new(102), 5),
            Some((RowNumber::new(203), 5))
        );
    }

    #[test]
    fn cell_outside_the_old_range_is_unmappable() {
        let remap = stage();
        assert_eq!(remap.map_cell(RowNumber::new(99), 0), None);
        assert_eq!(remap.map_cell(RowNumber::new(103), 0), None);
    }

    #[test]
    fn stages_chain_oldest_first() {
        let mut remap = stage();
        // Second reflow: new rows 200..204 -> everything collapses to one row
        // per old row, renumbered from 300.
        let second = ReflowRemap::single(
            RowNumber::new(200),
            RowNumber::new(300),
            (0..4)
                .map(|i| OldRowMeta {
                    line: i,
                    flat_start: 0,
                    cells: 1,
                })
                .collect(),
            vec![0, 1, 2, 3],
            vec![1, 1, 1, 1],
        );
        remap.chain(second);
        // 100 -> 200 (first stage) -> 300 (second stage).
        assert_eq!(
            remap.map_start(RowNumber::new(100)),
            Some(RowNumber::new(300))
        );
        // 102 -> 203 -> 303.
        assert_eq!(
            remap.map_start(RowNumber::new(102)),
            Some(RowNumber::new(303))
        );
    }

    /// The reverse of [`stage`]: four old rows (one logical line of 3 + 3 + 2
    /// cells, then a line of 2) that re-wrap to two new rows, `[8, 2]`.
    fn widening_stage() -> ReflowRemap {
        ReflowRemap::single(
            RowNumber::new(100),
            RowNumber::new(200),
            vec![
                OldRowMeta {
                    line: 0,
                    flat_start: 0,
                    cells: 3,
                },
                OldRowMeta {
                    line: 0,
                    flat_start: 3,
                    cells: 3,
                },
                OldRowMeta {
                    line: 0,
                    flat_start: 6,
                    cells: 2,
                },
                OldRowMeta {
                    line: 1,
                    flat_start: 0,
                    cells: 2,
                },
            ],
            vec![0, 1],
            vec![8, 2],
        )
    }

    #[test]
    fn follow_cell_matches_map_cell_for_rows_that_exist() {
        let remap = stage();
        for (row, x) in [(100, 2), (100, 3), (101, 0), (101, 3), (102, 1), (102, 5)] {
            let row = RowNumber::new(row);
            assert_eq!(
                Some(remap.follow_cell(row, x)),
                remap.map_cell(row, x).map(|(r, c)| MappedCell::At(r, c)),
                "row {row:?} column {x}"
            );
        }
    }

    #[test]
    fn a_row_past_the_end_keeps_its_distance_from_the_end_when_narrowing() {
        let remap = stage();
        // Three old rows became four: the first row past the old end (103) is
        // the first row past the new end (204), the column unchanged.
        assert_eq!(
            remap.follow_cell(RowNumber::new(103), 7),
            MappedCell::At(RowNumber::new(204), 7)
        );
        assert_eq!(
            remap.follow_cell(RowNumber::new(106), 0),
            MappedCell::At(RowNumber::new(207), 0)
        );
        assert_eq!(remap.map_cell(RowNumber::new(103), 7), None);
    }

    #[test]
    fn a_row_past_the_end_keeps_its_distance_from_the_end_when_widening() {
        let remap = widening_stage();
        // Four old rows became two.
        assert_eq!(
            remap.follow_cell(RowNumber::new(104), 7),
            MappedCell::At(RowNumber::new(202), 7)
        );
        assert_eq!(
            remap.follow_cell(RowNumber::new(106), 0),
            MappedCell::At(RowNumber::new(204), 0)
        );
    }

    #[test]
    fn an_evicted_row_is_gone() {
        for remap in [stage(), widening_stage()] {
            assert_eq!(remap.follow_cell(RowNumber::new(99), 0), MappedCell::Gone);
            assert_eq!(remap.follow_cell(RowNumber::new(0), 3), MappedCell::Gone);
        }
    }

    #[test]
    fn follow_cell_leaves_the_other_namespace_alone() {
        let remap = stage();
        let alt = RowNumber::ALTERNATE_BASE.saturating_add(7);
        assert_eq!(remap.follow_cell(alt, 4), MappedCell::At(alt, 4));
    }

    #[test]
    fn follow_cell_chains_stages_for_a_row_past_the_end() {
        let mut remap = stage();
        remap.chain(ReflowRemap::single(
            RowNumber::new(200),
            RowNumber::new(300),
            (0..4)
                .map(|i| OldRowMeta {
                    line: i,
                    flat_start: 0,
                    cells: 1,
                })
                .collect(),
            vec![0, 1, 2, 3],
            vec![1, 1, 1, 1],
        ));
        // One row past the old end of the first stage: 104 -> 205 -> 305.
        assert_eq!(
            remap.follow_cell(RowNumber::new(104), 2),
            MappedCell::At(RowNumber::new(305), 2)
        );
        // A row that exists follows both stages like `map_cell`.
        assert_eq!(
            remap.follow_cell(RowNumber::new(102), 1),
            MappedCell::At(RowNumber::new(303), 1)
        );
        assert_eq!(
            remap.follow_cell(RowNumber::new(99), 0),
            MappedCell::Gone,
            "an evicted row stays gone through the chain"
        );
    }

    #[test]
    fn offset_past_line_content_clamps_to_the_last_row_of_the_line() {
        // Old row claims 10 cells but the line only produced 2 new rows of
        // 1 cell: the end anchor lands past the content and clamps.
        let remap = ReflowRemap::single(
            RowNumber::new(0),
            RowNumber::new(50),
            vec![OldRowMeta {
                line: 0,
                flat_start: 0,
                cells: 10,
            }],
            vec![0],
            vec![1, 1],
        );
        assert_eq!(remap.map_end(RowNumber::new(0)), Some(RowNumber::new(51)));
    }

    #[test]
    fn empty_row_anchors_to_offset_zero() {
        let remap = ReflowRemap::single(
            RowNumber::new(0),
            RowNumber::new(10),
            vec![OldRowMeta {
                line: 0,
                flat_start: 0,
                cells: 0,
            }],
            vec![0],
            vec![0],
        );
        assert_eq!(remap.map_start(RowNumber::new(0)), Some(RowNumber::new(10)));
        assert_eq!(remap.map_end(RowNumber::new(0)), Some(RowNumber::new(10)));
    }

    // ---- cut stage ----------------------------------------------------------

    /// Rows `100..105` were kept and `105..108` dropped; the old end was 108.
    fn cut() -> ReflowRemap {
        ReflowRemap::cut(RowNumber::new(100), 5, 3)
    }

    #[test]
    fn a_cut_keeps_kept_rows_and_loses_dropped_ones() {
        let remap = cut();
        assert_eq!(
            remap.map_start(RowNumber::new(104)),
            Some(RowNumber::new(104))
        );
        assert_eq!(
            remap.map_end(RowNumber::new(100)),
            Some(RowNumber::new(100))
        );
        assert_eq!(
            remap.map_cell(RowNumber::new(102), 7),
            Some((RowNumber::new(102), 7))
        );
        for dropped in [105, 106, 107] {
            let row = RowNumber::new(dropped);
            assert_eq!(remap.map_start(row), None);
            assert_eq!(remap.map_cell(row, 0), None);
            assert_eq!(remap.follow_cell(row, 0), MappedCell::Gone);
        }
        // Before the first row it is evicted; past the old end is not a row
        // the strict anchors know.
        assert_eq!(remap.map_start(RowNumber::new(99)), None);
        assert_eq!(remap.follow_cell(RowNumber::new(99), 0), MappedCell::Gone);
        assert_eq!(remap.map_start(RowNumber::new(108)), None);
    }

    #[test]
    fn a_cut_moves_a_row_past_the_old_end_up_with_the_end() {
        assert_eq!(
            cut().follow_cell(RowNumber::new(110), 4),
            MappedCell::At(RowNumber::new(107), 4),
            "two rows past the old end stays two rows past the new end"
        );
    }

    #[test]
    fn a_cut_leaves_the_other_namespace_alone() {
        let alternate = RowNumber::ALTERNATE_BASE.saturating_add(106);
        assert_eq!(cut().map_start(alternate), Some(alternate));
        assert_eq!(
            cut().follow_cell(alternate, 1),
            MappedCell::At(alternate, 1)
        );
    }

    #[test]
    fn a_cut_clamps_an_end_anchor_on_a_dropped_row_to_the_last_kept_row() {
        let remap = cut();
        for dropped in [105, 106, 107] {
            assert_eq!(
                remap.map_end(RowNumber::new(dropped)),
                Some(RowNumber::new(104)),
                "row {dropped}"
            );
        }
        // Past the old end or before the first row it is no row of the stage.
        assert_eq!(remap.map_end(RowNumber::new(108)), None);
        assert_eq!(remap.map_end(RowNumber::new(99)), None);
    }

    #[test]
    fn a_cut_that_kept_nothing_has_no_row_to_clamp_an_end_anchor_to() {
        let remap = ReflowRemap::cut(RowNumber::new(100), 0, 3);
        assert_eq!(remap.map_end(RowNumber::new(101)), None);
        assert_eq!(remap.map_start(RowNumber::new(101)), None);
    }

    #[test]
    fn a_clamped_end_anchor_follows_a_later_reflow() {
        // Rows 100..103 were kept and 103..105 dropped; a reflow follows. A
        // block ending on a dropped row ends on the last kept row (102), which
        // the reflow stage then moves.
        let mut remap = ReflowRemap::cut(RowNumber::new(100), 3, 2);
        let after_cut = remap.map_end(RowNumber::new(104));
        assert_eq!(after_cut, Some(RowNumber::new(102)));
        remap.chain(stage());
        assert_eq!(
            remap.map_end(RowNumber::new(104)),
            Some(RowNumber::new(203)),
            "row 102 is its own line, which lands on new row 3"
        );
    }

    #[test]
    fn a_clamped_start_keeps_kept_rows_and_clamps_dropped_ones_to_the_last_kept() {
        let remap = cut();
        assert_eq!(
            remap.map_start_clamped(RowNumber::new(102)),
            Some(RowNumber::new(102))
        );
        for dropped in [105, 106, 107] {
            assert_eq!(
                remap.map_start_clamped(RowNumber::new(dropped)),
                Some(RowNumber::new(104)),
                "row {dropped}"
            );
            assert_eq!(
                remap.map_start(RowNumber::new(dropped)),
                None,
                "the strict mapping is unchanged"
            );
        }
        assert_eq!(remap.map_start_clamped(RowNumber::new(108)), None);
        assert_eq!(remap.map_start_clamped(RowNumber::new(99)), None);
    }

    #[test]
    fn a_clamped_start_has_no_row_to_clamp_to_when_a_cut_kept_nothing() {
        let remap = ReflowRemap::cut(RowNumber::new(100), 0, 3);
        assert_eq!(remap.map_start_clamped(RowNumber::new(101)), None);
    }

    #[test]
    fn a_clamped_start_stays_strict_through_a_reflow_stage_and_follows_it() {
        // Reflow first, then a cut over the reflow's four new rows (200..204):
        // the last two were dropped.
        let mut remap = stage();
        remap.chain(ReflowRemap::cut(RowNumber::new(200), 2, 2));
        // Old row 0 starts on new row 200, which the cut kept.
        assert_eq!(
            remap.map_start_clamped(RowNumber::new(100)),
            Some(RowNumber::new(200))
        );
        // Old row 2 starts on new row 203, dropped by the cut: clamped to 201.
        assert_eq!(
            remap.map_start_clamped(RowNumber::new(102)),
            Some(RowNumber::new(201))
        );
        // The reflow stage itself is strict: a row it cannot map stays unmapped.
        assert_eq!(remap.map_start_clamped(RowNumber::new(103)), None);
    }

    #[test]
    fn a_cut_runs_ahead_of_a_reflow_in_a_chain() {
        // Old rows 100..103 were the reflow's input: the cut dropped the rows
        // after them, so the reflow stage's old end is 103.
        let mut remap = ReflowRemap::cut(RowNumber::new(100), 3, 2);
        remap.chain(stage());
        // Row 102 (its own line) survives the cut and lands on new row 203.
        assert_eq!(
            remap.map_start(RowNumber::new(102)),
            Some(RowNumber::new(203))
        );
        // Row 103 was dropped by the cut.
        assert_eq!(remap.map_start(RowNumber::new(103)), None);
        assert_eq!(remap.follow_cell(RowNumber::new(103), 0), MappedCell::Gone);
        // Row 106 lay one past the old end (105): after the cut it is at 104,
        // one past the reflow's old end, which is one past its new end (204).
        assert_eq!(
            remap.follow_cell(RowNumber::new(106), 0),
            MappedCell::At(RowNumber::new(205), 0)
        );
    }
}
