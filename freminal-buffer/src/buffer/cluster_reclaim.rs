// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Sweeping the buffer's cluster table.
//!
//! The table frees an entry only when the sweep did not mark its id, so the
//! sweep's whole job is to name every holder. An id is held by a cell, and a
//! cell lives in exactly one of these places:
//!
//! - a row of the active screen's [`RowStore`], as a `Live` cell or in a
//!   `Compact` row's stored characters;
//! - a compressed block of the active screen, which records the ids of its
//!   rows (so a block is marked without decompressing it). The record covers
//!   the whole block: when some of its rows are evicted from the scrollback
//!   the block stays stored, with its record unchanged, until its last row
//!   goes, so the ids of the evicted rows stay alive that long. The excess is
//!   bounded by the size of one block;
//! - a row or compressed block of a parked screen, the primary while the
//!   alternate is up and the alternate while the primary is up;
//! - the caller's own holders outside the buffer (the emulator keeps the
//!   character REP repeats), passed as extra roots.
//!
//! The caches derived from rows (the per-row flatten entries, the merge cache)
//! are not roots: they mirror rows, and a raw id is never reissued, so a cache
//! that outlives the row it mirrored can only fail to match, never match the
//! wrong text.

use std::collections::HashMap;

use freminal_common::buffer_states::{
    cluster_table::{ClusterMarks, ReclaimDue, ReclaimOutcome},
    tchar::ClusterId,
};

use super::{BlockId, Buffer, compression::BlockSlot, row_store::RowStore};

/// Mark every id held by the rows of `rows`, never decompacting a compact row.
/// Returns the units of work: the stored cells looked at, with a row that has
/// none counting 1 (it is still visited).
fn mark_rows(marks: &mut ClusterMarks, rows: &RowStore) -> usize {
    rows.as_slice()
        .iter()
        .map(|row| row.mark_clusters(marks).max(1))
        .sum()
}

/// Mark every id recorded by the compressed blocks in `blocks`, never
/// decompressing one. Returns the units of work: the ids looked at, with a
/// block that records none counting 1 (it is still visited).
fn mark_blocks(marks: &mut ClusterMarks, blocks: &HashMap<BlockId, BlockSlot>) -> usize {
    let mut work = 0_usize;
    for slot in blocks.values() {
        let ids = slot.block.cluster_ids();
        for id in ids {
            marks.mark(*id);
        }
        work += ids.len().max(1);
    }
    work
}

impl Buffer {
    /// Free every cluster-table entry no holder still uses, and return what
    /// was freed.
    ///
    /// Marks every id held by the rows and compressed blocks of the active
    /// screen and of both parked screens, plus `extra_roots` (ids the caller
    /// holds outside the buffer), then lets the table free the rest. Always
    /// sweeps; [`Buffer::cluster_reclaim_due`] says when a sweep is worth its
    /// cost.
    ///
    /// The marks set is kept in the buffer and cleared per sweep, so a sweep
    /// allocates nothing after the first.
    ///
    /// Reads only: no row is decompacted and no block is decompressed. The
    /// cost is one pass over the stored cells of the uncompressed rows plus
    /// the id lists of the compressed blocks, then the table's walks over its
    /// slots. The outcome's `work` counts all of it in the units described on
    /// [`ReclaimOutcome::work`], including one for each row or block that
    /// holds nothing, so even a sweep of an empty-looking buffer reports what
    /// it cost.
    pub fn reclaim_clusters(&mut self, extra_roots: &[ClusterId]) -> ReclaimOutcome {
        let mut marks = self.cluster_marks.take().unwrap_or_default();
        marks.clear();

        let mut work = mark_rows(&mut marks, &self.rows);
        work += mark_blocks(&mut marks, &self.blocks);
        for parked in [&self.parked_primary, &self.parked_alternate]
            .into_iter()
            .flatten()
        {
            work += mark_rows(&mut marks, &parked.rows);
            work += mark_blocks(&mut marks, &parked.blocks);
        }
        for id in extra_roots {
            marks.mark(*id);
        }
        work += extra_roots.len();

        let mut outcome = self.clusters.reclaim(&marks);
        outcome.work = outcome.work.saturating_add(work);
        self.cluster_marks = Some(marks);
        outcome
    }

    /// Whether a [`Buffer::reclaim_clusters`] sweep is worth doing now.
    ///
    /// Constant time: it reads counters the table keeps when entries are
    /// interned or refused.
    #[must_use]
    pub const fn cluster_reclaim_due(&self) -> ReclaimDue {
        self.clusters.reclaim_due()
    }
}
