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
//! An operation that splices rows into or out of the *middle* of a store is
//! recorded as a *splice* stage: `removed` rows starting at `at` are gone
//! (a boundary of a surviving region is clamped to the row just above them),
//! `inserted` new rows take their place, and every row from the end of the
//! removed band on moves by `inserted - removed`. Rows above `at` are untouched.
//! A row past the old end keeps its distance from the end, like a cut. Two
//! adjacent splices that compose into one (consecutive inserts, or removes
//! that continue upward) are merged, so a long run of single-line scrolls stays
//! one record.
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

/// What a reflow did to the rows numbered before its first one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowsAbove {
    /// There are none: a row numbered there was evicted.
    Evicted,
    /// They were not part of the reflow and keep their numbers and cells.
    Unmoved,
}

/// One reflow's row translation. See the module docs.
#[derive(Debug, Clone)]
struct ReflowStage {
    /// What the rows numbered before `old_base` became.
    above: RowsAbove,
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

    /// Whether `row`, of this stage's namespace, is one it left where it was.
    fn leaves(&self, row: RowNumber) -> bool {
        self.above == RowsAbove::Unmoved
            && row.is_alternate() == self.old_base.is_alternate()
            && row < self.old_base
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
        if self.leaves(row) {
            return Some((row, x));
        }
        let meta = self.old_rows.get(self.old_index(row)?)?;
        let (new_idx, new_x) = self.offset_to_new_cell(meta.line, meta.flat_start + x)?;
        Some((self.new_base.saturating_add(new_idx), new_x))
    }

    /// Like [`Self::map_cell`], but a row past the end of the pre-reflow rows
    /// keeps its distance from the end instead of being unmappable.
    ///
    /// `row` must be in the namespace this stage renumbers.
    fn follow_cell(&self, row: RowNumber, x: usize) -> MappedCell {
        if self.leaves(row) {
            return MappedCell::At(row, x);
        }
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
        if self.leaves(row) {
            return Some(row);
        }
        let meta = self.old_rows.get(self.old_index(row)?)?;
        let new_idx = self.offset_to_new_row(meta.line, meta.flat_start)?;
        Some(self.new_base.saturating_add(new_idx))
    }

    fn map_end(&self, row: RowNumber) -> Option<RowNumber> {
        if self.leaves(row) {
            return Some(row);
        }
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

/// Where a row lies relative to a [`SpliceStage`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpliceBand {
    /// Above the splice point (or already evicted): not moved.
    Before,
    /// One of the removed rows.
    Removed,
    /// Below the removed band and before the old end: moved.
    Shifted,
    /// At or past the old end: not a row the store had.
    PastEnd,
}

/// Rows removed from and/or inserted into the middle of a store.
#[derive(Debug, Clone, Copy)]
struct SpliceStage {
    /// Number of the first removed row, or of the first inserted row.
    at: RowNumber,
    /// Rows removed, starting at `at`.
    removed: usize,
    /// Rows inserted in their place.
    inserted: usize,
    /// The store's next row number before the splice.
    old_end: RowNumber,
}

impl SpliceStage {
    /// Rows from the end of the removed band on move by this many rows.
    fn delta(&self) -> Option<i64> {
        let inserted = i64::value_from(self.inserted).ok()?;
        let removed = i64::value_from(self.removed).ok()?;
        inserted.checked_sub(removed)
    }

    fn band(&self, row: RowNumber) -> SpliceBand {
        let Some(index) = row.rows_after(self.at) else {
            return SpliceBand::Before;
        };
        if index < self.removed {
            SpliceBand::Removed
        } else if row.rows_after(self.old_end).is_some() {
            SpliceBand::PastEnd
        } else {
            SpliceBand::Shifted
        }
    }

    /// `row` moved by the splice, `None` if the move leaves its namespace.
    fn shifted(&self, row: RowNumber) -> Option<RowNumber> {
        row.checked_offset(self.delta()?)
    }

    /// The row just above the removed band, `None` when `at` is the first
    /// number of its namespace.
    fn above(&self) -> Option<RowNumber> {
        self.at.checked_offset(-1)
    }

    fn map_row(&self, row: RowNumber) -> Option<RowNumber> {
        match self.band(row) {
            SpliceBand::Before => Some(row),
            SpliceBand::Shifted => self.shifted(row),
            SpliceBand::Removed | SpliceBand::PastEnd => None,
        }
    }

    /// Like [`Self::map_row`], except that a removed row moves to the row just
    /// above the removed band, the last row of a region that still exists.
    fn map_clamped(&self, row: RowNumber) -> Option<RowNumber> {
        match self.band(row) {
            SpliceBand::Removed => self.above(),
            SpliceBand::Before | SpliceBand::Shifted | SpliceBand::PastEnd => self.map_row(row),
        }
    }

    /// Removed rows are gone; a row past the old end keeps its distance from
    /// the end, which moved by the same amount as the rows below the band.
    fn follow_cell(&self, row: RowNumber, x: usize) -> MappedCell {
        match self.band(row) {
            SpliceBand::Before => MappedCell::At(row, x),
            SpliceBand::Removed => MappedCell::Gone,
            SpliceBand::Shifted | SpliceBand::PastEnd => self
                .shifted(row)
                .map_or(MappedCell::Gone, |moved| MappedCell::At(moved, x)),
        }
    }

    /// The single splice equivalent to `self` followed by `later`, if there is
    /// one: consecutive pure inserts, or pure removes that continue upward from
    /// the earlier removal. `later` must also start where `self` ended; a
    /// mismatch means the two do not describe one store and are kept apart.
    fn merged_with(&self, later: &Self) -> Option<Self> {
        if self.at.is_alternate() != later.at.is_alternate() {
            return None;
        }
        if self.old_end.checked_offset(self.delta()?)? != later.old_end {
            return None;
        }
        if self.removed == 0
            && later.removed == 0
            && self.at.checked_offset(i64::value_from(self.inserted).ok()?) == Some(later.at)
        {
            return Some(Self {
                at: self.at,
                removed: 0,
                inserted: self.inserted.checked_add(later.inserted)?,
                old_end: self.old_end,
            });
        }
        if self.inserted == 0
            && later.inserted == 0
            && later
                .at
                .checked_offset(i64::value_from(later.removed).ok()?)
                == Some(self.at)
        {
            return Some(Self {
                at: later.at,
                removed: self.removed.checked_add(later.removed)?,
                inserted: 0,
                old_end: self.old_end,
            });
        }
        None
    }
}

/// One step of a [`ReflowRemap`].
#[derive(Debug, Clone)]
enum RemapStage {
    /// A width change re-wrapped the rows.
    Reflow(ReflowStage),
    /// Blank rows were dropped from the bottom.
    Cut(CutStage),
    /// Rows were removed from and/or inserted into the middle.
    Splice(SpliceStage),
}

impl RemapStage {
    fn map_start(&self, row: RowNumber) -> Option<RowNumber> {
        match self {
            Self::Reflow(stage) => stage.map_start(row),
            Self::Cut(stage) => stage.map_row(row),
            Self::Splice(stage) => stage.map_row(row),
        }
    }

    /// Like [`Self::map_start`], except that a cut or splice moves a removed
    /// row to the nearest surviving row above it instead of losing it. A
    /// reflow stays strict.
    fn map_start_clamped(&self, row: RowNumber) -> Option<RowNumber> {
        match self {
            Self::Reflow(stage) => stage.map_start(row),
            Self::Cut(stage) => stage.map_clamped(row),
            Self::Splice(stage) => stage.map_clamped(row),
        }
    }

    fn map_end(&self, row: RowNumber) -> Option<RowNumber> {
        match self {
            Self::Reflow(stage) => stage.map_end(row),
            Self::Cut(stage) => stage.map_clamped(row),
            Self::Splice(stage) => stage.map_clamped(row),
        }
    }

    fn map_cell(&self, row: RowNumber, x: usize) -> Option<(RowNumber, usize)> {
        match self {
            Self::Reflow(stage) => stage.map_cell(row, x),
            Self::Cut(stage) => stage.map_row(row).map(|row| (row, x)),
            Self::Splice(stage) => stage.map_row(row).map(|row| (row, x)),
        }
    }

    fn follow_cell(&self, row: RowNumber, x: usize) -> MappedCell {
        match self {
            Self::Reflow(stage) => stage.follow_cell(row, x),
            Self::Cut(stage) => stage.follow_cell(row, x),
            Self::Splice(stage) => stage.follow_cell(row, x),
        }
    }

    /// [`ReflowRemap::follow_end`] through one stage.
    fn follow_end(&self, row: RowNumber, x: Option<usize>) -> Option<(RowNumber, Option<usize>)> {
        let followed = |x| match self.follow_cell(row, x) {
            MappedCell::At(row, x) => Some((row, x)),
            MappedCell::Gone => None,
        };
        if let Some(x) = x {
            return followed(x).map(|(row, x)| (row, Some(x)));
        }
        if let Self::Reflow(stage) = self
            && !stage.leaves(row)
            && let Some(meta) = stage.old_index(row).and_then(|at| stage.old_rows.get(at))
        {
            return stage
                .map_cell(row, meta.cells.saturating_sub(1))
                .map(|(row, x)| (row, Some(x)));
        }
        self.map_end(row)
            .or_else(|| followed(0).map(|(row, _)| row))
            .map(|row| (row, None))
    }

    /// Number of the first row the stage covered. A splice does not evict
    /// anything, so it covers its namespace from the first number on.
    const fn old_base(&self) -> RowNumber {
        match self {
            // Rows left above the first one re-wrapped are covered too.
            Self::Reflow(stage) if matches!(stage.above, RowsAbove::Unmoved) => {
                if stage.old_base.is_alternate() {
                    RowNumber::ALTERNATE_BASE
                } else {
                    RowNumber::ZERO
                }
            }
            Self::Reflow(stage) => stage.old_base,
            Self::Cut(stage) => stage.base,
            Self::Splice(stage) => {
                if stage.at.is_alternate() {
                    RowNumber::ALTERNATE_BASE
                } else {
                    RowNumber::ZERO
                }
            }
        }
    }

    /// No row ordered before the returned one is moved or dropped by this
    /// stage.
    ///
    /// A splice answers with where it was made, even one that removes and
    /// inserts nothing: the `map_*` methods still have no translation for a row
    /// past its old end. A reflow renumbers every row, and a cut drops any row
    /// numbered before its base, which was evicted, so both answer with the
    /// first number of their namespace.
    const fn first_affected_row(&self) -> RowNumber {
        match self {
            Self::Splice(stage) => stage.at,
            Self::Reflow(_) | Self::Cut(_) => {
                if self.old_base().is_alternate() {
                    RowNumber::ALTERNATE_BASE
                } else {
                    RowNumber::ZERO
                }
            }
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
                above: RowsAbove::Evicted,
                old_base,
                new_base,
                old_rows,
                line_new_starts,
                new_row_cells,
            })],
        }
    }

    /// A reflow of only the rows from number `first` on: the rows before it
    /// keep their numbers and cells, and the re-wrapped rows are numbered from
    /// `first`.
    pub(in crate::buffer) fn suffix(
        first: RowNumber,
        old_rows: Vec<OldRowMeta>,
        line_new_starts: Vec<usize>,
        new_row_cells: Vec<usize>,
    ) -> Self {
        let mut remap = Self::single(first, first, old_rows, line_new_starts, new_row_cells);
        if let Some(RemapStage::Reflow(stage)) = remap.stages.first_mut() {
            stage.above = RowsAbove::Unmoved;
        }
        remap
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

    /// A remap of `removed` rows taken out of the store at row number `at`
    /// and `inserted` rows put in their place. `old_end` is the store's next
    /// row number before the splice.
    #[must_use]
    pub fn splice(at: RowNumber, removed: usize, inserted: usize, old_end: RowNumber) -> Self {
        Self {
            stages: vec![RemapStage::Splice(SpliceStage {
                at,
                removed,
                inserted,
                old_end,
            })],
        }
    }

    /// `true` if the remap has stages and every one is a splice: no row was
    /// re-wrapped or cut, so rows only moved up or down and a consumer may
    /// translate them without re-deriving any row's content.
    #[must_use]
    pub fn is_splice_only(&self) -> bool {
        !self.stages.is_empty()
            && self
                .stages
                .iter()
                .all(|stage| matches!(stage, RemapStage::Splice(_)))
    }

    /// Append `later`'s stages, to run after this remap's, so the result
    /// translates a row number through this remap and then through `later`.
    ///
    /// A splice that composes with the stage before it into one splice is
    /// merged into it, so chaining a run of single-line scrolls does not grow
    /// the remap. Splices that do not compose (an insert followed by a
    /// remove, say) each add a stage: see [`Self::stage_count_after_chain`] to
    /// learn the size before committing to a chain.
    pub fn chain(&mut self, later: Self) {
        for stage in later.stages {
            if let (Some(RemapStage::Splice(previous)), RemapStage::Splice(next)) =
                (self.stages.last_mut(), &stage)
                && let Some(merged) = previous.merged_with(next)
            {
                *previous = merged;
                continue;
            }
            self.stages.push(stage);
        }
    }

    /// Append `later`'s stages without merging: the reference the merge is
    /// checked against.
    #[cfg(test)]
    fn chain_unmerged(&mut self, later: Self) {
        self.stages.extend(later.stages);
    }

    /// Number of stages: the work a consumer does per anchor to translate it
    /// through this remap, and the memory the remap holds.
    #[must_use]
    pub const fn stage_count(&self) -> usize {
        self.stages.len()
    }

    /// The number of stages [`Self::chain`] with `later` would leave,
    /// computed without changing or copying either remap. Follows the same
    /// merging rule as `chain`, so it is exact.
    #[must_use]
    pub fn stage_count_after_chain(&self, later: &Self) -> usize {
        let mut count = self.stages.len();
        let mut previous = match self.stages.last() {
            Some(RemapStage::Splice(splice)) => Some(*splice),
            _ => None,
        };
        for stage in &later.stages {
            if let (Some(before), RemapStage::Splice(next)) = (previous, stage)
                && let Some(merged) = before.merged_with(next)
            {
                previous = Some(merged);
                continue;
            }
            count = count.saturating_add(1);
            previous = match stage {
                RemapStage::Splice(splice) => Some(*splice),
                RemapStage::Reflow(_) | RemapStage::Cut(_) => None,
            };
        }
        count
    }

    /// A bound on what the remap touches: every row ordered before the
    /// returned one maps to itself, column included, through all the stages.
    /// `None` when every row does, as for an empty remap.
    ///
    /// A consumer holding references in row order can leave everything before
    /// this row alone. It is a lower bound: the returned row, and rows after
    /// it, may also map to themselves.
    ///
    /// It is the least of the stages' own first rows. That covers a chain,
    /// although each stage numbers rows as the ones before it left them: a row
    /// before the least of them passes the first stage unchanged, so it is
    /// still before the next stage's first row, and so on.
    ///
    /// Alternate-screen numbers order after all primary ones. A bound on the
    /// alternate screen therefore leaves every primary row before it, which is
    /// right, as an alternate-screen stage does not touch them. A bound on the
    /// primary screen leaves no alternate row before it, which only claims less.
    #[must_use]
    pub fn first_affected_row(&self) -> Option<RowNumber> {
        self.stages.iter().map(RemapStage::first_affected_row).min()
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

    /// Translate the end of a selection through `remaps`, oldest first: column
    /// `x` of the row numbered `row`, or, with no column, the end of that row,
    /// however far it reaches.
    ///
    /// The end of a row stays one (no column) until a reflow re-wraps the row,
    /// and from then on is the cell that was its last, so that rows joined
    /// onto it are not taken in. An end of row on a row that a cut or a splice
    /// removes moves to the last row kept above it, as in [`Self::map_end`].
    /// Otherwise `None` under the conditions in which [`Self::follow_cell`] is
    /// [`MappedCell::Gone`].
    #[must_use]
    pub fn follow_end<'a>(
        remaps: impl IntoIterator<Item = &'a Self>,
        row: RowNumber,
        x: Option<usize>,
    ) -> Option<(RowNumber, Option<usize>)> {
        remaps.into_iter().flat_map(|remap| &remap.stages).try_fold(
            (row, x),
            |(row, column), stage| {
                if !stage.covers_namespace(row) {
                    return Some((row, column));
                }
                // A re-wrap gives an end of row a column, and the row that
                // column is on can still be dropped.
                stage.follow_end(row, column).or_else(|| {
                    x.is_none()
                        .then(|| stage.map_end(row))
                        .flatten()
                        .map(|row| (row, None))
                })
            },
        )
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

    // ---- splice stage -------------------------------------------------------

    fn rn(raw: u64) -> RowNumber {
        RowNumber::new(raw)
    }

    /// Every mapping method of `remap` for `row`, for whole-result comparison.
    #[derive(Debug, PartialEq, Eq)]
    struct Mapped {
        start: Option<RowNumber>,
        clamped: Option<RowNumber>,
        end: Option<RowNumber>,
        cell: Option<(RowNumber, usize)>,
        follow: MappedCell,
    }

    fn mapped(remap: &ReflowRemap, row: RowNumber) -> Mapped {
        Mapped {
            start: remap.map_start(row),
            clamped: remap.map_start_clamped(row),
            end: remap.map_end(row),
            cell: remap.map_cell(row, 3),
            follow: remap.follow_cell(row, 3),
        }
    }

    #[test]
    fn a_pure_insert_shifts_the_rows_below_it() {
        // Three rows inserted at 10 into rows 0..20.
        let remap = ReflowRemap::splice(rn(10), 0, 3, rn(20));
        for row in [0, 5, 9] {
            assert_eq!(
                mapped(&remap, rn(row)),
                Mapped {
                    start: Some(rn(row)),
                    clamped: Some(rn(row)),
                    end: Some(rn(row)),
                    cell: Some((rn(row), 3)),
                    follow: MappedCell::At(rn(row), 3),
                },
                "row {row} above the splice"
            );
        }
        for (row, moved) in [(10, 13), (15, 18), (19, 22)] {
            assert_eq!(
                mapped(&remap, rn(row)),
                Mapped {
                    start: Some(rn(moved)),
                    clamped: Some(rn(moved)),
                    end: Some(rn(moved)),
                    cell: Some((rn(moved), 3)),
                    follow: MappedCell::At(rn(moved), 3),
                },
                "row {row} below the splice"
            );
        }
        // Past the old end: not a row, but a followed cell keeps its distance.
        assert_eq!(
            mapped(&remap, rn(20)),
            Mapped {
                start: None,
                clamped: None,
                end: None,
                cell: None,
                follow: MappedCell::At(rn(23), 3),
            }
        );
        assert_eq!(remap.follow_cell(rn(25), 0), MappedCell::At(rn(28), 0));
    }

    #[test]
    fn a_pure_remove_drops_a_band_and_shifts_the_rows_below_it() {
        // Rows 10 and 11 removed from rows 0..20.
        let remap = ReflowRemap::splice(rn(10), 2, 0, rn(20));
        assert_eq!(remap.map_start(rn(9)), Some(rn(9)));
        for row in [10, 11] {
            assert_eq!(
                mapped(&remap, rn(row)),
                Mapped {
                    start: None,
                    clamped: Some(rn(9)),
                    end: Some(rn(9)),
                    cell: None,
                    follow: MappedCell::Gone,
                },
                "removed row {row}"
            );
        }
        for (row, moved) in [(12, 10), (19, 17)] {
            assert_eq!(
                mapped(&remap, rn(row)),
                Mapped {
                    start: Some(rn(moved)),
                    clamped: Some(rn(moved)),
                    end: Some(rn(moved)),
                    cell: Some((rn(moved), 3)),
                    follow: MappedCell::At(rn(moved), 3),
                },
                "row {row} below the band"
            );
        }
        assert_eq!(
            mapped(&remap, rn(20)),
            Mapped {
                start: None,
                clamped: None,
                end: None,
                cell: None,
                follow: MappedCell::At(rn(18), 3),
            }
        );
    }

    #[test]
    fn a_mixed_splice_shifts_by_the_difference() {
        // Two rows removed at 10, five inserted: rows below move by +3.
        let remap = ReflowRemap::splice(rn(10), 2, 5, rn(20));
        assert_eq!(remap.map_start(rn(9)), Some(rn(9)));
        assert_eq!(remap.map_start(rn(10)), None);
        assert_eq!(remap.map_end(rn(11)), Some(rn(9)));
        assert_eq!(remap.map_start_clamped(rn(10)), Some(rn(9)));
        assert_eq!(remap.map_cell(rn(11), 0), None);
        assert_eq!(remap.follow_cell(rn(10), 0), MappedCell::Gone);
        assert_eq!(remap.map_start(rn(12)), Some(rn(15)));
        assert_eq!(remap.map_end(rn(19)), Some(rn(22)));
        assert_eq!(remap.map_cell(rn(12), 4), Some((rn(15), 4)));
        assert_eq!(remap.follow_cell(rn(19), 1), MappedCell::At(rn(22), 1));
        assert_eq!(remap.map_start(rn(20)), None);
        assert_eq!(remap.follow_cell(rn(21), 2), MappedCell::At(rn(24), 2));
    }

    #[test]
    fn a_splice_leaves_rows_below_the_store_alone() {
        // Rows well below `at` may already be evicted; they are not renumbered.
        let remap = ReflowRemap::splice(rn(100), 2, 0, rn(120));
        assert_eq!(remap.map_start(rn(3)), Some(rn(3)));
        assert_eq!(remap.follow_cell(rn(3), 1), MappedCell::At(rn(3), 1));
    }

    #[test]
    fn removing_from_the_first_row_has_nothing_above_to_clamp_to() {
        let remap = ReflowRemap::splice(rn(0), 2, 0, rn(10));
        assert_eq!(remap.map_end(rn(0)), None);
        assert_eq!(remap.map_end(rn(1)), None);
        assert_eq!(remap.map_start_clamped(rn(1)), None);
        assert_eq!(remap.map_start(rn(0)), None);
        assert_eq!(remap.follow_cell(rn(1), 0), MappedCell::Gone);
        assert_eq!(remap.map_start(rn(2)), Some(rn(0)));

        let alternate = RowNumber::ALTERNATE_BASE;
        let remap = ReflowRemap::splice(alternate, 1, 0, alternate.saturating_add(5));
        assert_eq!(remap.map_end(alternate), None);
        assert_eq!(
            remap.map_end(alternate.saturating_add(1)),
            Some(alternate),
            "the row below the band moves up onto the first number"
        );
    }

    #[test]
    fn a_splice_only_touches_its_own_namespace() {
        let alternate = RowNumber::ALTERNATE_BASE.saturating_add(12);
        let primary = ReflowRemap::splice(rn(10), 2, 5, rn(20));
        assert_eq!(primary.map_start(alternate), Some(alternate));
        assert_eq!(primary.map_end(alternate), Some(alternate));
        assert_eq!(
            primary.map_cell(alternate, 2),
            Some((alternate, 2)),
            "an alternate row passes through a primary splice"
        );
        assert_eq!(
            primary.follow_cell(alternate, 2),
            MappedCell::At(alternate, 2)
        );

        let base = RowNumber::ALTERNATE_BASE;
        let alt = ReflowRemap::splice(base.saturating_add(10), 2, 0, base.saturating_add(20));
        assert_eq!(alt.map_start(rn(12)), Some(rn(12)));
        assert_eq!(alt.map_end(rn(12)), Some(rn(12)));
        assert_eq!(alt.follow_cell(rn(12), 2), MappedCell::At(rn(12), 2));
        assert_eq!(
            alt.map_start(base.saturating_add(12)),
            Some(base.saturating_add(10))
        );
    }

    #[test]
    fn a_splice_whose_shift_overflows_loses_the_row() {
        // The last primary number.
        let top = RowNumber::new(RowNumber::ALTERNATE_BASE.get() - 1);
        let remap = ReflowRemap::splice(rn(top.get() - 3), 0, 5, rn(top.get() + 1));
        assert_eq!(
            remap.map_start(top),
            None,
            "would cross into the alternate namespace"
        );
        assert_eq!(remap.follow_cell(top, 0), MappedCell::Gone);
    }

    #[test]
    fn consecutive_inserts_merge_into_one_stage() {
        let mut remap = ReflowRemap::splice(rn(10), 0, 3, rn(20));
        remap.chain(ReflowRemap::splice(rn(13), 0, 2, rn(23)));
        assert_eq!(remap.stage_count(), 1);
        assert!(remap.is_splice_only());
        assert_eq!(remap.map_start(rn(9)), Some(rn(9)));
        assert_eq!(remap.map_start(rn(10)), Some(rn(15)));
        assert_eq!(remap.map_start(rn(19)), Some(rn(24)));
        assert_eq!(remap.map_start(rn(20)), None);
        assert_eq!(remap.follow_cell(rn(20), 0), MappedCell::At(rn(25), 0));
    }

    #[test]
    fn removes_continuing_upward_merge_into_one_stage() {
        let mut remap = ReflowRemap::splice(rn(10), 2, 0, rn(20));
        remap.chain(ReflowRemap::splice(rn(8), 2, 0, rn(18)));
        assert_eq!(remap.stage_count(), 1);
        assert_eq!(remap.map_start(rn(7)), Some(rn(7)));
        for gone in 8..12 {
            assert_eq!(remap.map_start(rn(gone)), None, "row {gone}");
            assert_eq!(remap.map_end(rn(gone)), Some(rn(7)), "row {gone}");
        }
        assert_eq!(remap.map_start(rn(12)), Some(rn(8)));
        assert_eq!(remap.follow_cell(rn(20), 0), MappedCell::At(rn(16), 0));
    }

    #[test]
    fn splices_that_do_not_compose_stay_separate() {
        // A later insert somewhere else.
        let mut remap = ReflowRemap::splice(rn(10), 0, 3, rn(20));
        remap.chain(ReflowRemap::splice(rn(20), 0, 1, rn(23)));
        assert_eq!(remap.stage_count(), 2);

        // An insert followed by a remove.
        let mut remap = ReflowRemap::splice(rn(10), 0, 3, rn(20));
        remap.chain(ReflowRemap::splice(rn(13), 2, 0, rn(23)));
        assert_eq!(remap.stage_count(), 2);

        // Removes that do not touch.
        let mut remap = ReflowRemap::splice(rn(10), 2, 0, rn(20));
        remap.chain(ReflowRemap::splice(rn(5), 2, 0, rn(18)));
        assert_eq!(remap.stage_count(), 2);

        // Removes going downward instead of upward.
        let mut remap = ReflowRemap::splice(rn(10), 2, 0, rn(20));
        remap.chain(ReflowRemap::splice(rn(10), 2, 0, rn(18)));
        assert_eq!(remap.stage_count(), 2);

        // A later splice that does not start where the earlier one ended.
        let mut remap = ReflowRemap::splice(rn(10), 0, 3, rn(20));
        remap.chain(ReflowRemap::splice(rn(13), 0, 2, rn(40)));
        assert_eq!(remap.stage_count(), 2);

        // Different namespaces.
        let mut remap = ReflowRemap::splice(rn(10), 0, 3, rn(20));
        let base = RowNumber::ALTERNATE_BASE;
        remap.chain(ReflowRemap::splice(
            base.saturating_add(13),
            0,
            2,
            base.saturating_add(23),
        ));
        assert_eq!(remap.stage_count(), 2);

        // A cut or reflow in between is never merged into.
        let mut remap = ReflowRemap::cut(rn(0), 20, 0);
        remap.chain(ReflowRemap::splice(rn(10), 0, 3, rn(20)));
        assert_eq!(remap.stage_count(), 2);
        assert!(!remap.is_splice_only());
    }

    #[test]
    fn is_splice_only_needs_stages_and_only_splices() {
        assert!(!ReflowRemap::default().is_splice_only());
        assert!(ReflowRemap::splice(rn(1), 1, 1, rn(5)).is_splice_only());
        assert!(!stage().is_splice_only());
        let mut remap = ReflowRemap::splice(rn(1), 1, 1, rn(5));
        remap.chain(cut());
        assert!(!remap.is_splice_only());
    }

    /// A small deterministic generator (the output of a 64-bit LCG).
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0 >> 33
        }

        /// A value in `0..bound` (`bound` > 0).
        fn below(&mut self, bound: u64) -> u64 {
            self.next() % bound
        }
    }

    /// Splice sequences whose merged chain must map every row exactly as the
    /// unmerged chain does, for every method.
    #[test]
    fn a_merged_chain_maps_every_row_like_the_unmerged_chain() {
        let mut merged_somewhere = false;
        for seed in 0..400u64 {
            let mut rng = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xDEAD_BEEF);
            let origin = if seed % 3 == 0 { 0 } else { 50 };
            let start_end = origin + 5 + rng.below(20);
            let mut end = start_end;
            let mut merged = ReflowRemap::default();
            let mut unmerged = ReflowRemap::default();
            // The previous splice, so some picks can be made to compose.
            let mut previous: Option<(u64, u64, u64)> = None;

            for _ in 0..(2 + rng.below(4)) {
                let span = end - origin;
                let (at, removed, inserted) = match (rng.below(5), previous) {
                    // Insert right where the previous insert ended.
                    (0 | 1, Some((at, 0, inserted))) if inserted > 0 => {
                        (at + inserted, 0, 1 + rng.below(3))
                    }
                    // Remove ending where the previous removal began.
                    (2 | 3, Some((at, removed, 0))) if removed > 0 && at > origin => {
                        let take = 1 + rng.below(at - origin);
                        (at - take, take.min(3), 0)
                    }
                    (0, _) => (origin + rng.below(span + 1), 0, 1 + rng.below(4)),
                    (1, _) if span > 0 => {
                        let at = origin + rng.below(span);
                        (at, 1 + rng.below(end - at), 0)
                    }
                    (_, _) if span > 0 => {
                        let at = origin + rng.below(span);
                        (at, 1 + rng.below(end - at), 1 + rng.below(4))
                    }
                    _ => (origin, 0, 1),
                };
                let at_row = rn(at);
                let step = || {
                    ReflowRemap::splice(
                        at_row,
                        usize::try_from(removed).unwrap(),
                        usize::try_from(inserted).unwrap(),
                        rn(end),
                    )
                };
                merged.chain(step());
                unmerged.chain_unmerged(step());
                end = end + inserted - removed;
                previous = Some((at, removed, inserted));
            }

            if merged.stage_count() < unmerged.stage_count() {
                merged_somewhere = true;
            }
            let alternate = RowNumber::ALTERNATE_BASE.saturating_add(7);
            for raw in 0..(start_end + end + 12) {
                assert_eq!(
                    mapped(&merged, rn(raw)),
                    mapped(&unmerged, rn(raw)),
                    "seed {seed} row {raw}"
                );
            }
            assert_eq!(mapped(&merged, alternate), mapped(&unmerged, alternate));
        }
        assert!(merged_somewhere, "no generated sequence exercised a merge");
    }

    /// A random remap of splices, cuts and reflows on both screens.
    fn random_remap(rng: &mut Lcg) -> ReflowRemap {
        let mut remap = ReflowRemap::default();
        for _ in 0..rng.below(5) {
            let base = if rng.below(4) == 0 {
                RowNumber::ALTERNATE_BASE
            } else {
                RowNumber::ZERO
            };
            let at = base.saturating_add(usize::try_from(rng.below(40)).unwrap());
            let count = |rng: &mut Lcg| usize::try_from(rng.below(4)).unwrap();
            let later = match rng.below(12) {
                0 => ReflowRemap::cut(at, count(rng), count(rng)),
                1 => ReflowRemap::single(
                    at,
                    base.saturating_add(100),
                    vec![OldRowMeta {
                        line: 0,
                        flat_start: 0,
                        cells: 4,
                    }],
                    vec![0],
                    vec![4],
                ),
                _ => ReflowRemap::splice(
                    at,
                    count(rng),
                    count(rng),
                    at.saturating_add(count(rng) * 8),
                ),
            };
            remap.chain(later);
        }
        remap
    }

    #[test]
    fn rows_before_the_first_affected_row_map_to_themselves() {
        let rows: Vec<_> = (0..160_usize)
            .flat_map(|row| {
                [RowNumber::ZERO, RowNumber::ALTERNATE_BASE].map(|base| base.saturating_add(row))
            })
            .collect();
        let (mut bounded, mut unaffected, mut chained) = (0, 0, 0);
        for seed in 0..4_000u64 {
            let mut rng = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xFEED_FACE);
            let remap = random_remap(&mut rng);
            let first = remap.first_affected_row();
            chained += usize::from(remap.stage_count() > 1);
            unaffected += usize::from(first.is_none());
            for &row in &rows {
                if first.is_some_and(|first| row >= first) {
                    continue;
                }
                bounded += 1;
                assert_eq!(
                    remap.follow_cell(row, 3),
                    MappedCell::At(row, 3),
                    "seed {seed} {row:?} {remap:?}"
                );
                assert_eq!(remap.map_cell(row, 3), Some((row, 3)), "seed {seed}");
                assert_eq!(mapped(&remap, row), mapped(&ReflowRemap::default(), row));
            }
        }
        assert!(bounded > 1_000 && unaffected > 100 && chained > 1_000);
    }

    #[test]
    fn the_first_affected_row_of_one_splice_is_affected() {
        for base in [RowNumber::ZERO, RowNumber::ALTERNATE_BASE] {
            for (at, removed, inserted) in
                (0..6).flat_map(|at| (0..4).flat_map(move |r| (0..4).map(move |i| (at, r, i))))
            {
                let at = base.saturating_add(at);
                let remap = ReflowRemap::splice(at, removed, inserted, base.saturating_add(10));
                assert_eq!(remap.first_affected_row(), Some(at));
                // Nothing moves when nothing is removed or inserted.
                if removed > 0 || inserted > 0 {
                    assert_ne!(remap.follow_cell(at, 0), MappedCell::At(at, 0));
                }
            }
        }
    }

    #[test]
    fn a_chain_is_bounded_by_its_earliest_stage_on_either_screen() {
        let splice = |at: RowNumber| ReflowRemap::splice(at, 1, 0, at.saturating_add(5));
        let alternate = RowNumber::ALTERNATE_BASE.saturating_add(2);
        assert_eq!(ReflowRemap::default().first_affected_row(), None);

        let mut remap = splice(alternate);
        assert_eq!(remap.first_affected_row(), Some(alternate));
        remap.chain(splice(rn(30)));
        remap.chain(splice(rn(7)));
        assert_eq!(remap.first_affected_row(), Some(rn(7)));

        remap.chain(ReflowRemap::cut(rn(3), 4, 1));
        assert_eq!(remap.first_affected_row(), Some(RowNumber::ZERO));
        assert_eq!(
            ReflowRemap::cut(RowNumber::ALTERNATE_BASE, 4, 1).first_affected_row(),
            Some(RowNumber::ALTERNATE_BASE)
        );
    }

    /// Keeps three of five rows from 100 on.
    fn blank_rows_cut() -> ReflowRemap {
        ReflowRemap::cut(RowNumber::new(100), 3, 2)
    }

    #[test]
    fn the_end_of_a_blank_row_that_is_kept_stays_on_it() {
        assert_eq!(
            ReflowRemap::follow_end([&blank_rows_cut()], RowNumber::new(102), None),
            Some((RowNumber::new(102), None))
        );
    }

    #[test]
    fn the_end_of_a_blank_row_that_is_dropped_moves_to_the_last_row_kept() {
        assert_eq!(
            ReflowRemap::follow_end([&blank_rows_cut()], RowNumber::new(104), None),
            Some((RowNumber::new(102), None))
        );
        assert_eq!(
            ReflowRemap::follow_end([&blank_rows_cut()], RowNumber::new(104), Some(3)),
            None,
            "a column of a dropped row names nothing"
        );
    }

    /// The re-wrap turns the end of a row into its last cell, and the row that
    /// cell is on can then be dropped.
    #[test]
    fn the_end_of_a_row_is_followed_through_a_re_wrap_and_then_a_drop() {
        let mut remap = stage();
        // The four new rows from 200 on: the last is dropped.
        remap.chain(ReflowRemap::cut(RowNumber::new(200), 3, 1));

        assert_eq!(
            ReflowRemap::follow_end([&remap], RowNumber::new(102), None),
            Some((RowNumber::new(202), None))
        );
    }
}
