// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Scrollback block compression.
//!
//! Deep-cold scrollback rows (already [`Row::is_compact`](crate::row::Row::is_compact)) can be
//! moved out of `Buffer::rows` entirely into an LZ4-compressed
//! [`CompressedBlock`], via the explicit, test-driven
//! [`Buffer::compress_scrollback_block`]. There is no idle-driven *policy*
//! deciding when to call it yet. Compressed content is
//! transparently restored at the flatten/read boundary via
//! [`Buffer::ensure_decompressed`], so no caller outside `crate::buffer`
//! ever observes a row being compressed.
//!
//! ## Single residency
//!
//! A row is always in exactly one of three states: `Live`,
//! `Compact` (in `self.rows[i]`, `block_map()[i] == None`), or compressed
//! (`block_map()[i] == Some(_)`, real content lives only in
//! `self.blocks`). [`Buffer::ensure_decompressed`] restores a touched block
//! back to `Compact` (not `Live` — preserving the memory win) and
//! removes it from `self.blocks`, so a block is never both compressed and
//! live at the same time.

use std::collections::HashMap;
use std::ops::Range;

use conv2::ValueFrom;

use freminal_common::buffer_states::buffer_type::BufferType;

use crate::cell::Cell;
use crate::compact_row::CompactRow;
use crate::compressed_block::CompressedBlock;

#[cfg(debug_assertions)]
use super::row_store::BlockWalk;
use super::{BlockId, BlockRowRef, Buffer};

/// Maximum number of contiguous eligible rows grouped into a single
/// `compress_scrollback_block` call by `Buffer::compress_idle_scrollback`.
///
/// The target range is ~128-256 logical scrollback rows: large
/// enough to amortize LZ4's fixed per-call overhead, small enough that
/// scrolling into a block (which decompresses the whole thing) stays well
/// under one frame budget. `256` is chosen here as the upper end of that
/// range; whether `128` yields a meaningfully better ratio/latency
/// trade-off is validated against measured behavior in the
/// compression benches, not here.
const BLOCK_SIZE: usize = 256;

/// One compressed block together with the number of buffer rows that still
/// reference it.
///
/// `live_rows` is the count of `Some(BlockRowRef)` entries in the row store's
/// block map that name this block. [`Buffer::compress_scrollback_block`] sets
/// it to the number of rows it evicted into the block; front eviction
/// ([`release_block_rows`]) decrements it per evicted row and frees the block
/// when it reaches zero, so reclaiming a fully-drained block is O(rows
/// evicted) instead of a whole-buffer reachability scan. The counts are
/// verified against the block map by `Buffer::debug_assert_invariants`.
#[derive(Debug, Clone)]
pub(in crate::buffer) struct BlockSlot {
    /// The compressed rows.
    pub(in crate::buffer) block: CompressedBlock,
    /// How many live rows reference this block.
    pub(in crate::buffer) live_rows: u32,
}

/// Account for `rows` rows that referenced block `id` having been evicted from
/// the front of the buffer, freeing the block once nothing references it.
///
/// A free function over the map (not a `Buffer` method) so the eviction
/// closure can borrow `Buffer::blocks` while `Buffer::rows` is mutably
/// borrowed. A release build ignores an unknown `id`, treating the block as
/// already removed.
///
/// Debug builds check the release exactly, on the blocks it touches only (so
/// the cost is O(evicted rows), not O(rows)): the block must be stored and
/// must hold at least `rows` live rows, so the `saturating_sub` below can
/// never hide a count that was already wrong, and the count must fall by
/// exactly `rows`. Every reference in the block map names a stored block
/// ([`Buffer::ensure_decompressed`] clears the references together with the
/// block), so an unknown `id` here is a dangling reference, which is a bug.
pub(in crate::buffer) fn release_block_rows(
    blocks: &mut HashMap<BlockId, BlockSlot>,
    id: BlockId,
    rows: u32,
) {
    let Some(slot) = blocks.get_mut(&id) else {
        debug_assert!(
            false,
            "{rows} rows released from block {id:?}, which is not stored"
        );
        return;
    };
    #[cfg(debug_assertions)]
    let live_before = slot.live_rows;
    #[cfg(debug_assertions)]
    debug_assert!(
        live_before >= rows,
        "{rows} rows released from block {id:?}, which has {live_before} live rows"
    );
    slot.live_rows = slot.live_rows.saturating_sub(rows);
    #[cfg(debug_assertions)]
    debug_assert_eq!(
        live_before.checked_sub(slot.live_rows),
        Some(rows),
        "block {id:?} live_rows must fall by exactly the rows released"
    );
    if slot.live_rows == 0 {
        blocks.remove(&id);
    }
}

impl Buffer {
    /// Compress up to `budget` rows of already-compact, cold
    /// scrollback into LZ4 blocks, returning the number of rows *newly
    /// compressed*.
    ///
    /// Intended to be called from the PTY thread's idle tick immediately
    /// AFTER `compact_idle_scrollback` has caught up for this same tick
    /// (see the idle-tick arm in `freminal/src/gui/pty.rs`): a row must be
    /// compacted before it is a compression candidate, so calling
    /// this while a compaction backlog is still draining would find
    /// nothing to do — compact first, compress the now-cold result second.
    ///
    /// Only contiguous runs of scrollback rows (below the visible window,
    /// `0..visible_window_start(0)`) that are ALL currently
    /// [`Row::is_compact`](crate::row::Row::is_compact) and not already evicted into a block are
    /// eligible. A `Live` (not-yet-compacted) row or an already-compressed
    /// row breaks the current run —
    /// those rows become eligible on a later tick once compaction (or a
    /// prior compression call) has processed them. A no-op (returns `0`)
    /// on the alternate screen and when there is no scrollback, no budget,
    /// or nothing left to compress.
    ///
    /// Each eligible run is grouped into chunks of at most `BLOCK_SIZE`
    /// rows and compressed via one `compress_scrollback_block` call per
    /// chunk. There is deliberately no minimum chunk length: even a
    /// single-row trailing run is still compressed, trading some
    /// compression ratio (a one-row block still pays LZ4's fixed per-call
    /// overhead) for algorithmic simplicity and testability — such a short
    /// run is rare in practice (only at scrollback's tail, near the visible
    /// window, or where a not-yet-compacted row bisects a run).
    ///
    /// `budget` bounds the number of rows *actually compressed* — i.e.
    /// rows inside chunks for which `compress_scrollback_block` returned
    /// `true` — mirroring `compact_idle_scrollback`'s "budget counts real
    /// work, not rows scanned" discipline: a chunk that fails to compress
    /// (should not happen given the eligibility scan performed here, but
    /// mirrors `compress_scrollback_block`'s own preconditions defensively)
    /// does not consume budget. A chunk that would exceed the remaining
    /// budget is shrunk to fit exactly, so every call makes forward
    /// progress up to `budget` rather than skipping a run entirely because
    /// its full size doesn't fit.
    #[must_use]
    pub fn compress_idle_scrollback(&mut self, budget: usize) -> usize {
        if self.kind == BufferType::Alternate || budget == 0 {
            return 0;
        }

        let visible_start = self.visible_window_start(0);
        if visible_start == 0 {
            return 0;
        }

        // Recount the block map once, after the last chunk, not once per
        // chunk.
        #[cfg(debug_assertions)]
        self.rows.set_block_walk(BlockWalk::DeferredToCaller);

        let mut compressed = 0usize;
        let mut i = 0usize;
        while i < visible_start && compressed < budget {
            if !self.row_is_compression_candidate(i) {
                i += 1;
                continue;
            }

            // Extend the run while rows stay eligible, bounded by the
            // visible window.
            let mut run_end = i + 1;
            while run_end < visible_start && self.row_is_compression_candidate(run_end) {
                run_end += 1;
            }

            // Compress the run in `BLOCK_SIZE` chunks, each further capped
            // by the remaining budget so `budget` is always respected
            // exactly.
            let mut chunk_start = i;
            while chunk_start < run_end && compressed < budget {
                let remaining_budget = budget - compressed;
                let chunk_len = (run_end - chunk_start)
                    .min(BLOCK_SIZE)
                    .min(remaining_budget);
                if chunk_len == 0 {
                    break;
                }
                if self.compress_scrollback_block(chunk_start, chunk_len) {
                    compressed += chunk_len;
                }
                chunk_start += chunk_len;
            }

            i = run_end;
        }

        self.debug_assert_invariants();
        #[cfg(debug_assertions)]
        {
            self.rows.set_block_walk(BlockWalk::AfterEachCompression);
            if compressed > 0 {
                self.debug_assert_block_walk();
            }
        }
        compressed
    }

    /// `true` if scrollback row `idx` is eligible to be grouped into a
    /// `compress_idle_scrollback` run: currently [`Row::is_compact`](crate::row::Row::is_compact)
    /// and not already evicted into a compressed block. Used only by the
    /// run scan in `compress_idle_scrollback`.
    fn row_is_compression_candidate(&self, idx: usize) -> bool {
        let Some(row) = self.rows.get(idx) else {
            return false;
        };
        row.is_compact()
            && !row.is_evicted()
            && self.rows.block_map().get(idx).copied().flatten().is_none()
    }

    /// Compress rows `[start, start + count)` into a single new
    /// LZ4-compressed block, evicting their real content out of
    /// `self.rows` and into `self.blocks`.
    ///
    /// This is the explicit, test-driven entry point — there
    /// is no automatic policy yet deciding *when* to call this.
    ///
    /// Every row in the range must currently be [`Row::is_compact`](crate::row::Row::is_compact)
    /// and not already evicted, and the range must lie entirely below the
    /// visible window (`Buffer::visible_window_start(0)`): the live/visible
    /// region and any not-yet-compacted `Live` scrollback row are never
    /// compressed. Returns `false` (no-op — no partial mutation) if
    /// `count == 0`, the range is out of bounds, the range reaches into the
    /// visible window, or any row in the range fails the
    /// compact-and-not-evicted precondition.
    #[must_use]
    pub fn compress_scrollback_block(&mut self, start: usize, count: usize) -> bool {
        if count == 0 {
            return false;
        }
        let Some(end) = start.checked_add(count) else {
            return false;
        };
        if end > self.rows.len() {
            return false;
        }
        // Never compress the visible region, nor any row at/after it.
        let visible_start = self.visible_window_start(0);
        if end > visible_start {
            return false;
        }

        // Validate every row up front and collect its `CompactRow` (borrowed,
        // not decompacted) before mutating anything, so a precondition
        // failure partway through never leaves the buffer half-compressed.
        let mut compact_rows: Vec<&CompactRow> = Vec::with_capacity(count);
        for row in &self.rows[start..end] {
            if row.is_evicted() {
                return false;
            }
            let Some(compact) = row.as_compact() else {
                return false;
            };
            compact_rows.push(compact);
        }

        let mut block = CompressedBlock::from_rows(&compact_rows);
        let block_id = BlockId::new(self.next_block_id);
        // Practically unreachable (would require ~4 billion compressions in
        // one buffer's lifetime); saturate rather than wrap so an id is
        // never silently reused — see the field doc on
        // `Buffer::next_block_id`.
        self.next_block_id = self.next_block_id.saturating_add(1);

        let mut live_rows: u32 = 0;
        for (i, row_idx) in (start..end).enumerate() {
            // `count` is bounded by a single compression call's row span
            // (never remotely close to `u32::MAX`); degrade to `u32::MAX`
            // rather than panicking in the unreachable overflow case,
            // mirroring `CompressedBlock::from_rows`'s own row-count
            // conversion.
            let offset_in_block = u32::value_from(i).unwrap_or(u32::MAX);
            self.rows[row_idx].evict_to_block();
            self.rows.block_map_mut()[row_idx] = Some(BlockRowRef::new(block_id, offset_in_block));
            self.rows.invalidate(row_idx);
            live_rows = live_rows.saturating_add(1);
        }

        // The rows' own storage is gone, so a link still held elsewhere is not theirs.
        block.pack_links();
        self.blocks.insert(block_id, BlockSlot { block, live_rows });

        // The references and the slot were created together, `count` of each.
        #[cfg(debug_assertions)]
        {
            let tally = self.rows.block_tally_mut();
            tally.add_refs(count);
            tally.add_live(usize::value_from(live_rows).unwrap_or(usize::MAX));
        }

        self.debug_assert_invariants();
        #[cfg(debug_assertions)]
        if self.rows.block_walk() == BlockWalk::AfterEachCompression {
            self.debug_assert_block_walk();
        }
        true
    }

    /// Ensure every row in `range` has real, readable content: decompress
    /// (once) every distinct compressed block referenced by
    /// the row store's block map over `range`, restoring every row across the **whole
    /// buffer** that references it back to `Compact` storage — not
    /// just the rows inside `range`.
    ///
    /// A block is all-or-nothing (its bytes are one LZ4 blob), so
    /// decompressing it restores every row it holds, wherever those rows
    /// currently sit in `self.rows`. Which rows those are is not recorded per
    /// block, so the block map is read through once, listing the referring
    /// rows of every wanted block together: the cost is the map plus the rows
    /// restored, not the map times the blocks. A `range` that names no block
    /// costs only a look at its own entries, which is what the single-row
    /// lookups on the output path rely on.
    ///
    /// After this call, no row in `range` is evicted
    /// (`Row::is_evicted() == false`) and every block referenced from
    /// `range` has been removed from `self.blocks` (single residency).
    ///
    /// This is the correctness-over-speed decompress-on-read seam.
    /// Callers include the scrollback flatten path
    /// (`Buffer::scrollback_as_tchars_and_tags`) and `Buffer::reflow_to_width`
    /// (called there over the *entire* buffer — deliberately unoptimized;
    /// correctness is what this seam guarantees).
    pub(in crate::buffer) fn ensure_decompressed(&mut self, range: Range<usize>) {
        let wanted = self.blocks_named_in(range);
        if wanted.is_empty() {
            return;
        }
        let referring = self.rows_referring_to(&wanted);

        for (block_id, rows_of_block) in wanted.into_iter().zip(referring) {
            #[cfg(debug_assertions)]
            let slot_live_rows = self.blocks.get(&block_id).map_or(0, |slot| {
                usize::value_from(slot.live_rows).unwrap_or(usize::MAX)
            });
            // Decompression fails only for a corrupt block, which should be
            // impossible per `CompressedBlock`'s own consistency checks. A
            // block missing from the table is handled the same way.
            let rows = self
                .blocks
                .remove(&block_id)
                .and_then(|slot| slot.block.decompress_into(&mut self.decompress_scratch));

            #[cfg(debug_assertions)]
            let cleared_refs = rows_of_block.len();

            for (i, offset) in rows_of_block {
                let offset = usize::value_from(offset).unwrap_or(usize::MAX);
                let compact = rows.as_ref().and_then(|rows| rows.get(offset)).cloned();
                if let Some(compact) = compact {
                    self.rows[i].restore_from_compact(compact);
                } else {
                    // A block that is missing or cannot be read, or an offset
                    // outside it.
                    // Best-effort recovery (see `Row::abandon_eviction`):
                    // leave the row blank but readable, so later reads do not
                    // assert forever on a row nothing can restore.
                    self.rows[i].abandon_eviction();
                }
                self.rows.block_map_mut()[i] = None;
            }

            // The slot is gone and so is every reference to it.
            #[cfg(debug_assertions)]
            {
                let tally = self.rows.block_tally_mut();
                tally.sub_refs(cleared_refs);
                tally.sub_live(slot_live_rows);
            }
        }

        // A restore changes the block map and the block table together.
        #[cfg(debug_assertions)]
        self.debug_assert_block_walk();
    }

    /// The distinct blocks the block map names over `range`, in id order.
    fn blocks_named_in(&self, range: Range<usize>) -> Vec<BlockId> {
        let map = self.rows.block_map();
        let end = range.end.min(map.len());
        let start = range.start.min(end);

        let mut ids: Vec<BlockId> = Vec::new();
        for r in map[start..end].iter().flatten() {
            // The rows of a block are mostly next to each other, so this
            // keeps the list close to one entry for each block.
            if ids.last() != Some(&r.block_id()) {
                ids.push(r.block_id());
            }
        }
        ids.sort_unstable_by_key(|id| id.0);
        ids.dedup();
        ids
    }

    /// For each block of `wanted` (in id order), the retained rows anywhere in
    /// the buffer that refer to it, each with its offset in the block. One
    /// pass over the block map.
    fn rows_referring_to(&self, wanted: &[BlockId]) -> Vec<Vec<(usize, u32)>> {
        let mut referring: Vec<Vec<(usize, u32)>> = wanted.iter().map(|_| Vec::new()).collect();
        // The last block looked up and its place in `wanted`, so that a run of
        // rows of one block is searched for once.
        let mut last: Option<(BlockId, Option<usize>)> = None;
        for (i, r) in self.rows.block_map().iter().enumerate() {
            let Some(r) = r else {
                continue;
            };
            let id = r.block_id();
            let place = match last {
                Some((seen, place)) if seen == id => place,
                _ => {
                    let place = wanted.binary_search_by_key(&id.0, |w| w.0).ok();
                    last = Some((id, place));
                    place
                }
            };
            if let Some(place) = place {
                referring[place].push((i, r.offset_in_block()));
            }
        }
        referring
    }
}

/// How many blocks a [`RowReader`] keeps. Two, because a text sizing block can
/// start in one compressed block and end in the next: with one, both would be
/// decompressed again for every such block on a row.
const CACHED_BLOCKS: usize = 2;

/// What a [`RowReader`] holds of one compressed block it has read.
enum BlockCache {
    /// Nothing has been read into this place.
    Empty,
    /// A block and its rows, in block order.
    Loaded(BlockId, Vec<CompactRow>),
    /// A block that failed to decompress. Remembered so a walk does not
    /// decompress a corrupt block again for every row it reads.
    Unreadable(BlockId),
}

impl BlockCache {
    /// Whether the cache already holds the outcome of reading block `id`.
    fn holds(&self, id: BlockId) -> bool {
        match self {
            Self::Empty => false,
            Self::Loaded(cached, _) | Self::Unreadable(cached) => *cached == id,
        }
    }
}

impl Buffer {
    /// The number of cells the row at retained index `idx` stores, restoring
    /// nothing to the buffer. A row held in a compressed block costs
    /// decompressing that block; any other row costs nothing.
    #[must_use]
    pub fn stored_row_len(&self, idx: usize) -> usize {
        self.rows.get(idx).map_or(0, |row| {
            if row.is_evicted() {
                RowReader::new(self).cells(idx).len()
            } else {
                row.stored_cell_count()
            }
        })
    }
}

/// A retained row as a reader sees it: the stored cells, borrowed, in whichever
/// form the row is held in.
///
/// A walk over text needs only each stored cell's column, role and text, and
/// neither form builds a [`Cell`] or a [`Row`] to give them.
#[derive(Clone, Copy)]
pub(in crate::buffer) enum RowView<'v> {
    /// A live row's cells (or no cells at all).
    Cells(&'v [Cell]),
    /// A compacted row, read in place: the text and format are borrowed from
    /// the run-length-encoded storage, and nothing is decompacted.
    Compact(&'v CompactRow),
}

/// What a [`RowReader`] does when asked for a row held in a compressed block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackedRows {
    /// Decompress its block and read it.
    Decompress,
    /// Read it as no cells, and remember having been asked.
    Refuse,
    /// [`Self::Refuse`], and at least one such row has been asked for.
    Refused,
}

/// Reads the cells of retained rows without mutating the buffer.
///
/// A row that is not in a compressed block is read where it is. A row in one is
/// read by decompressing the whole block, which holds many rows, into storage
/// of the reader's own: nothing is restored to the buffer. The reader keeps the
/// [`CACHED_BLOCKS`] blocks it used most recently and serves their other rows
/// from them, so a walk over many rows must use one reader for all of them.
///
/// A row whose block is missing or unreadable reads as no cells.
pub(in crate::buffer) struct RowReader<'a> {
    buffer: &'a Buffer,
    packed: PackedRows,
    /// The blocks held, the most recently used first.
    cache: [BlockCache; CACHED_BLOCKS],
    /// How many times a block has been decompressed.
    #[cfg(test)]
    decodes: usize,
}

impl<'a> RowReader<'a> {
    pub(in crate::buffer) const fn new(buffer: &'a Buffer) -> Self {
        Self {
            buffer,
            packed: PackedRows::Decompress,
            cache: [BlockCache::Empty, BlockCache::Empty],
            #[cfg(test)]
            decodes: 0,
        }
    }

    /// A reader that decompresses nothing: a row held in a compressed block
    /// reads as no cells, which [`Self::refused_a_row`] then reports.
    pub(in crate::buffer) const fn refusing_packed(buffer: &'a Buffer) -> Self {
        let mut reader = Self::new(buffer);
        reader.packed = PackedRows::Refuse;
        reader
    }

    /// Whether a row was asked for that this reader would not decompress.
    pub(in crate::buffer) fn refused_a_row(&self) -> bool {
        self.packed == PackedRows::Refused
    }

    /// The block row `row_idx` is held in and its place there, when it is held
    /// in a compressed block that exists. The block is put first in the cache,
    /// and decompressed unless the reader still holds it.
    fn block_offset(&mut self, row_idx: usize) -> Option<usize> {
        if self.packed != PackedRows::Decompress
            && self
                .buffer
                .rows
                .get(row_idx)
                .is_some_and(crate::row::Row::is_evicted)
        {
            self.packed = PackedRows::Refused;
            return None;
        }
        let block_ref = self.buffer.rows.block_map().get(row_idx).copied()??;
        let slot = self.buffer.blocks.get(&block_ref.block_id())?;
        let id = block_ref.block_id();
        if !self.cache[0].holds(id) {
            // The other place comes first: either it holds the block, or it is
            // the one used longest ago and is replaced.
            self.cache.rotate_right(1);
            if !self.cache[0].holds(id) {
                #[cfg(test)]
                {
                    self.decodes += 1;
                }
                self.cache[0] = slot
                    .block
                    .decompress_into(&mut Vec::new())
                    .map_or(BlockCache::Unreadable(id), |rows| {
                        BlockCache::Loaded(id, rows)
                    });
            }
        }
        // An offset that does not fit is past every block's rows: it reads as
        // no cells, as a missing row does.
        Some(usize::value_from(block_ref.offset_in_block()).unwrap_or(usize::MAX))
    }

    /// The row at retained index `row_idx` as a borrowed view.
    ///
    /// A live row is borrowed as it is. A compacted row is borrowed from its
    /// run-length-encoded form without decompacting it, so the row keeps no
    /// decompaction behind it. A row held in a compressed block is borrowed
    /// from the block's decompressed form, which is built once per block.
    pub(in crate::buffer) fn row(&mut self, row_idx: usize) -> RowView<'_> {
        if let Some(offset) = self.block_offset(row_idx) {
            return match &self.cache[0] {
                BlockCache::Loaded(_, rows) => rows
                    .get(offset)
                    .map_or(RowView::Cells(&[]), RowView::Compact),
                BlockCache::Empty | BlockCache::Unreadable(_) => RowView::Cells(&[]),
            };
        }
        let row = &self.buffer.rows[row_idx];
        // Still evicted: its block is missing, so there is nothing to read.
        if row.is_evicted() {
            return RowView::Cells(&[]);
        }
        row.as_compact().map_or_else(
            || RowView::Cells(row.characters().as_slice()),
            RowView::Compact,
        )
    }

    /// The cells of the row at retained index `row_idx`.
    ///
    /// A live row is borrowed. A row held in a compressed block is rebuilt
    /// from the block's decompressed form into one allocation.
    pub(in crate::buffer) fn cells(&mut self, row_idx: usize) -> std::borrow::Cow<'a, [Cell]> {
        let buffer = self.buffer;
        if let Some(offset) = self.block_offset(row_idx) {
            let cells = match &self.cache[0] {
                BlockCache::Loaded(_, rows) => rows
                    .get(offset)
                    .map(|compact| compact.to_row().into_cells())
                    .unwrap_or_default(),
                BlockCache::Empty | BlockCache::Unreadable(_) => Vec::new(),
            };
            return std::borrow::Cow::Owned(cells);
        }
        let row = &buffer.rows[row_idx];
        // Still evicted: its block is missing, so there is nothing to read.
        if row.is_evicted() {
            return std::borrow::Cow::Borrowed(&[]);
        }
        std::borrow::Cow::Borrowed(row.characters().as_slice())
    }
}

impl BlockId {
    /// Construct a `BlockId` from a raw counter value. Restricted to
    /// `crate::buffer` — outside this module a `BlockId` is an opaque
    /// handle obtained only from `Buffer::compress_scrollback_block`'s own
    /// bookkeeping.
    pub(in crate::buffer) const fn new(id: u32) -> Self {
        Self(id)
    }
}

impl BlockRowRef {
    /// Construct a `BlockRowRef` from its parts. Restricted to
    /// `crate::buffer` — see `BlockId::new`.
    pub(in crate::buffer) const fn new(block_id: BlockId, offset_in_block: u32) -> Self {
        Self {
            block_id,
            offset_in_block,
        }
    }

    /// The block this row's content lives in.
    pub(in crate::buffer) const fn block_id(self) -> BlockId {
        self.block_id
    }

    /// This row's block-relative position within `block_id`'s block.
    pub(in crate::buffer) const fn offset_in_block(self) -> u32 {
        self.offset_in_block
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::{
        cell_width::{CellWidth, WidthSource},
        modes::irm::Irm,
        row_number::RowNumber,
        tchar::TChar,
        text_sizing::{TextScale, TextSizing},
        unicode_cells::Cluster,
    };

    use crate::placement_store::{PlacementSelector, VirtualPolicy};
    use crate::row::Row;

    #[cfg(debug_assertions)]
    use super::super::row_store::BlockTally;
    use super::*;
    use crate::buffer::MulticellBlock;

    fn ascii(c: char) -> TChar {
        TChar::from(c)
    }

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(ascii).collect()
    }

    /// Push `n` numbered lines (each terminated by LF+CR, matching real PTY
    /// output). Mirrors `scrollback_compaction_tests::push_numbered_lines`
    /// in `buffer/mod.rs`.
    fn push_numbered_lines(buf: &mut Buffer, n: usize) {
        for i in 0..n {
            buf.insert_text(&text(&format!("line{i:04}content")));
            buf.handle_lf();
            buf.handle_cr();
        }
    }

    /// Build a buffer with `n` numbered scrollback lines, all compacted,
    /// ready for `compress_scrollback_block`.
    fn buffer_with_compact_scrollback(n: usize) -> Buffer {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(200);
        push_numbered_lines(&mut buf, n);
        let _ = buf.compact_idle_scrollback(usize::MAX);
        buf
    }

    #[test]
    fn the_length_of_a_packed_row_is_read_without_restoring_it() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(1000);
        for _ in 0..600 {
            buf.insert_text(&[TChar::Ascii(b'a'), TChar::Ascii(b'b')]);
            buf.handle_cr();
            buf.handle_lf();
        }
        assert_eq!(buf.stored_row_len(0), 2, "live");
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let _ = buf.compress_idle_scrollback(usize::MAX);
        assert!(buf.rows[0].is_evicted(), "setup");

        assert_eq!(buf.stored_row_len(0), 2);
        assert!(buf.rows[0].is_evicted());
        assert_eq!(buf.stored_row_len(usize::MAX), 0, "no such row");
    }

    #[test]
    fn a_row_reader_serves_every_row_of_a_compressed_block_as_a_single_read_does() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 8));
        assert!(buf.rows()[0].is_evicted(), "setup: the rows are compressed");

        let mut reader = RowReader::new(&buf);
        for idx in 0..8 {
            let from_reader = reader.cells(idx).into_owned();
            assert_eq!(
                from_reader,
                RowReader::new(&buf).cells(idx).into_owned(),
                "row {idx}"
            );
            let digit = char::from_digit(u32::try_from(idx).expect("small"), 10).expect("digit");
            assert_eq!(
                from_reader.get(7).map(|cell| *cell.tchar()),
                Some(ascii(digit)),
                "row {idx} has its own text"
            );
        }
    }

    /// The retained rows `0..8` in blocks `0..2`, `2..4`, `4..6` and `6..8`.
    fn four_blocks_of_two_rows() -> Buffer {
        let mut buf = buffer_with_compact_scrollback(12);
        for start in [0, 2, 4, 6] {
            assert!(buf.compress_scrollback_block(start, 2));
        }
        buf
    }

    /// How many decompressions reading `rows` in order with one reader takes.
    fn decodes_reading(buf: &Buffer, rows: &[usize]) -> usize {
        let mut reader = RowReader::new(buf);
        for &row in rows {
            assert!(!reader.cells(row).is_empty(), "row {row}");
        }
        reader.decodes
    }

    #[test]
    fn a_forward_walk_decompresses_each_block_once() {
        let buf = four_blocks_of_two_rows();
        assert_eq!(decodes_reading(&buf, &[0, 1, 2, 3, 4, 5, 6, 7]), 4);
    }

    #[test]
    fn going_back_and_forth_between_two_blocks_decompresses_each_once() {
        let buf = four_blocks_of_two_rows();
        assert_eq!(decodes_reading(&buf, &[1, 2, 1, 2, 0, 3, 1, 2]), 2);
    }

    #[test]
    fn the_block_used_longest_ago_is_the_one_replaced() {
        let buf = four_blocks_of_two_rows();
        // Blocks 0, 1, 0, 2: block 1 goes, so block 0 is still held and
        // block 1 is not.
        assert_eq!(decodes_reading(&buf, &[0, 2, 0, 4, 1]), 3);
        assert_eq!(decodes_reading(&buf, &[0, 2, 0, 4, 2]), 4);
    }

    /// How the scrollback of [`copy_source`] is held.
    #[derive(Debug, Clone, Copy)]
    enum Held {
        Live,
        Compacted,
        /// In compressed blocks of at most this many rows.
        Compressed(usize),
    }

    const COPY_WIDTH: usize = 10;

    /// A scrollback of wrapped lines, wide characters, a cluster and text
    /// sizing blocks three rows tall.
    fn copy_source(held: Held) -> Buffer {
        fn clusters(buf: &mut Buffer, parts: &[(&str, CellWidth)]) {
            let parts: Vec<Cluster> = parts
                .iter()
                .map(|&(part, width)| Cluster {
                    text: TChar::from_cluster(part, buf.clusters_mut()),
                    width,
                })
                .collect();
            buf.insert_clusters(&parts);
        }
        fn end_line(buf: &mut Buffer) {
            buf.handle_cr();
            buf.handle_lf();
        }

        let mut buf = Buffer::new(COPY_WIDTH, 3).with_scrollback_limit(200);
        buf.insert_text(&text("abcdefghijklmnopqrstuvwxy"));
        end_line(&mut buf);
        // The wide character does not fit the last column and moves down.
        buf.insert_text(&text("123456789"));
        clusters(
            &mut buf,
            &[("世", CellWidth::Double), ("界", CellWidth::Double)],
        );
        end_line(&mut buf);
        buf.insert_text(&text("x "));
        clusters(
            &mut buf,
            &[(
                "e\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\u{307}\u{308}",
                CellWidth::Single,
            )],
        );
        end_line(&mut buf);
        let sizing = TextSizing {
            scale: TextScale::new(3).expect("a scale"),
            ..TextSizing::default()
        };
        let block = |c: u8| MulticellBlock {
            text: TChar::Ascii(c),
            width: 1,
            source: WidthSource::Explicit,
        };
        buf.insert_multicells(
            sizing,
            &[block(b'X'), block(b'Y'), block(b'Z')],
            Irm::Replace,
        );
        for _ in 0..3 {
            end_line(&mut buf);
        }
        for line in ["after", "", "more", "and more", "last"] {
            buf.insert_text(&text(line));
            end_line(&mut buf);
        }

        match held {
            Held::Live => {}
            Held::Compacted => {
                let _ = buf.compact_idle_scrollback(usize::MAX);
            }
            Held::Compressed(rows) => {
                let _ = buf.compact_idle_scrollback(usize::MAX);
                let end = buf.visible_window_start(0);
                for start in (0..end).step_by(rows) {
                    assert!(buf.compress_scrollback_block(start, rows.min(end - start)));
                }
            }
        }
        buf
    }

    /// Every linear and block copy between two rows, over a few column pairs.
    fn every_copy(buf: &Buffer) -> Vec<(String, String)> {
        let rows = buf.rows().len();
        let columns = [(0, COPY_WIDTH - 1), (3, 5), (8, 1)];
        let mut copies = Vec::new();
        for start in 0..rows {
            for end in start..rows {
                for (first, last) in columns {
                    let from = buf.row_number_at(start);
                    let to = buf.row_number_at(end);
                    copies.push((
                        buf.extract_text(from, first, to, last),
                        buf.extract_block_text(from, first, to, last),
                    ));
                }
            }
        }
        copies
    }

    #[test]
    fn copies_are_the_same_however_the_scrollback_is_held() {
        let live = copy_source(Held::Live);
        let whole = live.extract_text(
            live.row_number_at(0),
            0,
            live.row_number_at(live.rows().len() - 1),
            COPY_WIDTH - 1,
        );
        for expected in ["opqrstuvwxy\n", "123456789世界\n", "XYZ", "after"] {
            assert!(whole.contains(expected), "setup: {expected:?} in {whole:?}");
        }
        let expected = every_copy(&live);

        // Blocks of one to four rows put a block boundary at every place in the
        // text sizing blocks' rows.
        for held in [
            Held::Compacted,
            Held::Compressed(1),
            Held::Compressed(2),
            Held::Compressed(3),
            Held::Compressed(4),
        ] {
            let buf = copy_source(held);
            let blocks = buf.blocks.len();
            assert_eq!(every_copy(&buf), expected, "{held:?}");
            assert_eq!(
                buf.blocks.len(),
                blocks,
                "{held:?}: copying restores nothing"
            );
        }
    }

    #[test]
    fn a_block_that_cannot_be_read_copies_as_empty_rows() {
        let mut buf = four_blocks_of_two_rows();
        // A block holding none of the rows that refer to it.
        let id = buf.rows.block_map()[2].expect("row 2 is packed").block_id();
        buf.blocks.get_mut(&id).expect("its block").block =
            CompressedBlock::from_rows::<CompactRow>(&[]);
        let from = buf.row_number_at(1);
        let to = buf.row_number_at(4);

        assert_eq!(
            buf.extract_text(from, 0, to, 11),
            "line0001content\n\n\nline0004cont"
        );
        assert_eq!(
            buf.extract_block_text(from, 0, to, 11),
            "line0001cont\n\n\nline0004cont"
        );
    }

    #[test]
    fn a_block_that_failed_to_decompress_reads_as_no_cells() {
        let buf = four_blocks_of_two_rows();
        let id = buf.rows.block_map()[0].expect("row 0 is packed").block_id();
        let mut reader = RowReader::new(&buf);
        reader.cache[0] = BlockCache::Unreadable(id);

        assert!(reader.cells(0).is_empty());
        assert!(reader.cells(1).is_empty());
        assert_eq!(reader.decodes, 0, "it is not tried again");
    }

    /// Take block `id` out of the table, leaving its rows referring to it. Its
    /// rows come off the live tally, so the tallies disagree by exactly the
    /// references that are left.
    fn lose_block(buf: &mut Buffer, id: BlockId) {
        let slot = buf.blocks.remove(&id).expect("its block");
        #[cfg(debug_assertions)]
        buf.rows
            .block_tally_mut()
            .sub_live(usize::value_from(slot.live_rows).unwrap());
        #[cfg(not(debug_assertions))]
        let _ = slot;
    }

    /// [`four_blocks_of_two_rows`] with row 0's block gone from the table.
    fn with_a_missing_block() -> Buffer {
        let mut buf = four_blocks_of_two_rows();
        let id = buf.rows.block_map()[0].expect("row 0 is packed").block_id();
        lose_block(&mut buf, id);
        assert!(buf.rows()[0].is_evicted(), "setup");
        buf
    }

    #[test]
    fn a_view_of_a_row_whose_block_is_missing_holds_no_cells() {
        let buf = with_a_missing_block();
        let mut reader = RowReader::new(&buf);
        assert!(matches!(reader.row(0), RowView::Cells([])));
    }

    #[test]
    fn a_row_whose_block_is_missing_has_no_cells() {
        let buf = with_a_missing_block();
        let mut reader = RowReader::new(&buf);
        assert!(reader.cells(0).is_empty());
    }

    /// The text of the retained rows `0..8`, one string for each.
    fn texts_of_first_eight(buf: &Buffer) -> Vec<String> {
        let mut reader = RowReader::new(buf);
        (0..8)
            .map(|row| {
                reader
                    .cells(row)
                    .iter()
                    .map(|cell| cell.into_utf8(buf.clusters()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn one_call_restores_several_blocks_wherever_their_rows_are() {
        let mut buf = four_blocks_of_two_rows();
        // Rows of one block are not next to each other: swap which row refers
        // to which place, between blocks 0 and 2 and between 1 and 3.
        buf.rows.block_map_mut().swap(1, 4);
        buf.rows.block_map_mut().swap(3, 6);
        let expected = texts_of_first_eight(&buf);
        assert!(expected[1].starts_with("line0004"), "setup: {expected:?}");

        buf.ensure_decompressed(0..8);

        assert!(buf.blocks.is_empty());
        assert!(buf.rows.block_map().iter().all(Option::is_none));
        assert_eq!(texts_of_first_eight(&buf), expected);
    }

    #[test]
    fn a_block_named_by_one_row_is_restored_to_all_its_rows_and_no_other() {
        let mut buf = four_blocks_of_two_rows();
        buf.rows.block_map_mut().swap(1, 4);
        let expected = texts_of_first_eight(&buf);

        // Row 0 names block 0, whose other row is now row 4.
        buf.ensure_decompressed(0..1);

        let evicted: Vec<usize> = (0..8).filter(|&i| buf.rows()[i].is_evicted()).collect();
        assert_eq!(evicted, [1, 2, 3, 5, 6, 7]);
        assert_eq!(buf.blocks.len(), 3);
        assert_eq!(texts_of_first_eight(&buf), expected);
    }

    #[test]
    fn a_range_that_names_no_block_changes_nothing() {
        let mut buf = four_blocks_of_two_rows();
        let visible = buf.visible_window_start(0);
        assert!(visible > 8, "setup: rows after the blocks");

        for range in [8..visible, 0..0, 3..3, 100..200] {
            buf.ensure_decompressed(range.clone());
            assert_eq!(buf.blocks.len(), 4, "{range:?}");
            assert!((0..8).all(|i| buf.rows()[i].is_evicted()), "{range:?}");
        }
    }

    #[test]
    fn a_block_with_rows_evicted_from_the_front_restores_the_rest() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(10);
        push_numbered_lines(&mut buf, 12);
        let _ = buf.compact_idle_scrollback(usize::MAX);
        assert!(buf.compress_scrollback_block(0, 8));
        let first_before = buf.row_number_at(0);
        push_numbered_lines(&mut buf, 3);
        assert_ne!(buf.row_number_at(0), first_before, "setup: rows evicted");
        let kept = (0..8).filter(|&i| buf.rows()[i].is_evicted()).count();
        assert!(
            (1..8).contains(&kept),
            "setup: {kept} rows of the block left"
        );
        let expected = texts_of_first_eight(&buf);

        buf.ensure_decompressed(0..1);

        assert!(buf.blocks.is_empty());
        assert!((0..8).all(|i| !buf.rows()[i].is_evicted()));
        assert_eq!(texts_of_first_eight(&buf), expected);
    }

    #[test]
    fn rows_whose_offset_is_outside_their_block_are_left_blank_and_readable() {
        let mut buf = four_blocks_of_two_rows();
        // Block 1 holds none of the rows that refer to it.
        let id = buf.rows.block_map()[2].expect("row 2 is packed").block_id();
        buf.blocks.get_mut(&id).expect("its block").block =
            CompressedBlock::from_rows::<CompactRow>(&[]);

        buf.ensure_decompressed(0..8);

        assert!(buf.blocks.is_empty());
        assert!(buf.rows.block_map().iter().all(Option::is_none));
        assert!((0..8).all(|i| !buf.rows()[i].is_evicted()));
        let texts = texts_of_first_eight(&buf);
        assert_eq!((texts[2].as_str(), texts[3].as_str()), ("", ""));
        assert!(texts[4].starts_with("line0004"), "{texts:?}");
    }

    #[test]
    fn restoring_over_a_missing_block_leaves_its_rows_blank_and_readable() {
        let mut buf = with_a_missing_block();

        buf.ensure_decompressed(0..8);

        assert!(buf.blocks.is_empty());
        assert!(buf.rows.block_map().iter().all(Option::is_none));
        assert!((0..8).all(|i| !buf.rows()[i].is_evicted()));
        assert_eq!(buf.rows()[0].characters().len(), 0);
        assert_eq!(buf.rows()[1].characters().len(), 0);
        let texts = texts_of_first_eight(&buf);
        assert!(texts[2].starts_with("line0002"), "{texts:?}");
        assert!(buf.blocks_named_in(0..8).is_empty(), "nothing left to do");
        buf.ensure_decompressed(0..8);
        assert_eq!(texts_of_first_eight(&buf), texts);
    }

    #[test]
    fn compress_scrollback_block_rejects_the_visible_region() {
        let mut buf = buffer_with_compact_scrollback(10);
        let visible_start = buf.visible_window_start(0);

        // A range reaching into (or starting at) the visible window must
        // be rejected outright.
        assert!(!buf.compress_scrollback_block(visible_start, 1));
        assert!(!buf.compress_scrollback_block(0, buf.rows.len() + 1));
    }

    #[test]
    fn compress_scrollback_block_rejects_non_compact_rows() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(200);
        push_numbered_lines(&mut buf, 10);
        // Deliberately do NOT call compact_idle_scrollback: rows are Live.
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start > 0, "test needs scrollback");
        assert!(!buf.compress_scrollback_block(0, visible_start));
    }

    #[test]
    fn compress_scrollback_block_zero_count_is_noop() {
        let mut buf = buffer_with_compact_scrollback(10);
        assert!(!buf.compress_scrollback_block(0, 0));
    }

    #[test]
    fn compressing_evicts_rows_and_populates_blocks() {
        let mut buf = buffer_with_compact_scrollback(10);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs scrollback");

        assert!(buf.compress_scrollback_block(0, visible_start));

        assert_eq!(buf.blocks.len(), 1);
        for i in 0..visible_start {
            assert!(buf.rows[i].is_evicted(), "row {i} should be evicted");
            assert!(
                buf.rows.block_map()[i].is_some(),
                "block_map()[{i}] should reference the new block"
            );
        }
        for i in visible_start..buf.rows.len() {
            assert!(
                !buf.rows[i].is_evicted(),
                "visible row {i} must be untouched"
            );
            assert!(buf.rows.block_map()[i].is_none());
        }
    }

    #[test]
    fn flatten_identical_before_and_after_compression() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs scrollback");

        let (chars_before, tags_before, offsets_before, urls_before) =
            buf.scrollback_as_tchars_and_tags(0);

        assert!(buf.compress_scrollback_block(0, visible_start));

        let (chars_after, tags_after, offsets_after, urls_after) =
            buf.scrollback_as_tchars_and_tags(0);

        assert_eq!(
            chars_before, chars_after,
            "flattened characters must be identical before/after compression"
        );
        assert_eq!(tags_before, tags_after, "format tags must be identical");
        assert_eq!(
            offsets_before, offsets_after,
            "row offsets must be identical"
        );
        assert_eq!(urls_before, urls_after, "url tag indices must be identical");

        // The flatten above must have transparently decompressed and
        // restored every row (single residency).
        assert!(buf.blocks.is_empty(), "block must be removed after a read");
        for i in 0..visible_start {
            assert!(!buf.rows[i].is_evicted());
            assert!(buf.rows.block_map()[i].is_none());
        }
    }

    #[test]
    fn scroll_into_compressed_block_decompresses_and_clears_mapping() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2);

        assert!(buf.compress_scrollback_block(0, visible_start));
        assert_eq!(buf.blocks.len(), 1);

        // Simulate "scrolling into" a compressed row by reading it directly
        // via ensure_decompressed (the seam every read path uses).
        buf.ensure_decompressed(0..visible_start);

        assert!(buf.blocks.is_empty());
        for i in 0..visible_start {
            assert!(!buf.rows[i].is_evicted());
            assert!(buf.rows.block_map()[i].is_none());
            assert!(
                buf.rows[i].is_compact(),
                "row {i} should restore to Compact, not Live"
            );
        }
    }

    #[test]
    fn extract_text_and_block_text_identical_over_compressed_scrollback() {
        let mut buf = buffer_with_compact_scrollback(10);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs at least 2 scrollback rows");

        let before_text = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(1), 14);
        let before_block = buf.extract_block_text(RowNumber::new(0), 0, RowNumber::new(1), 6);

        assert!(buf.compress_scrollback_block(0, visible_start));

        let after_text = buf.extract_text(RowNumber::new(0), 0, RowNumber::new(1), 14);
        let after_block = buf.extract_block_text(RowNumber::new(0), 0, RowNumber::new(1), 6);

        assert_eq!(before_text, after_text);
        assert_eq!(before_block, after_block);
        assert!(after_text.contains("line0000content"));
        assert!(after_text.contains("line0001content"));

        // extract_text/extract_block_text take `&self` and must not mutate
        // Buffer state: the block must still be resident afterward.
        assert_eq!(
            buf.blocks.len(),
            1,
            "extract_text must not decompress-and-cache"
        );
        assert!(buf.rows[0].is_evicted());
    }

    #[test]
    fn drain_bisecting_a_compressed_block_survives() {
        // Two otherwise-identical buffers, diverging only in whether the
        // first batch of scrollback was compressed before the second batch
        // pushes enough further output that `enforce_scrollback_limit`
        // drains some (but not all) of the original block's rows from the
        // front — bisecting it. Both must end up byte-identical.
        fn build(compress: bool) -> Buffer {
            let mut buf = Buffer::new(20, 3).with_scrollback_limit(5);
            // Push enough lines that the scrollback limit has already
            // engaged and stabilized at its cap
            // (`height + scrollback_limit == 8`), giving a comfortably
            // bisectable `visible_start` of 5.
            push_numbered_lines(&mut buf, 20);
            let _ = buf.compact_idle_scrollback(usize::MAX);

            if compress {
                let visible_start = buf.visible_window_start(0);
                assert!(visible_start >= 4, "test needs enough scrollback to bisect");
                assert!(buf.compress_scrollback_block(0, visible_start));
                assert_eq!(buf.blocks.len(), 1);
            }

            // Push enough further output that enforce_scrollback_limit
            // drains some (but not all) of the original block's rows from
            // the front.
            push_numbered_lines(&mut buf, 30);
            buf
        }

        let mut compressed = build(true);
        let mut plain = build(false);

        let max_rows = compressed.height + compressed.scrollback_limit();
        assert!(compressed.rows.len() <= max_rows);
        assert_eq!(compressed.rows.len(), plain.rows.len());
        assert_eq!(
            compressed.rows.block_map().len(),
            compressed.rows.len(),
            "block map must stay index-parallel to rows after a drain"
        );

        let (chars_c, tags_c, offsets_c, urls_c) = compressed.scrollback_as_tchars_and_tags(0);
        let (chars_p, tags_p, offsets_p, urls_p) = plain.scrollback_as_tchars_and_tags(0);
        assert_eq!(
            chars_c, chars_p,
            "surviving scrollback content must match exactly"
        );
        assert_eq!(tags_c, tags_p);
        assert_eq!(offsets_c, offsets_p);
        assert_eq!(urls_c, urls_p);

        let (vis_chars_c, ..) = compressed.visible_as_tchars_and_tags(0);
        let (vis_chars_p, ..) = plain.visible_as_tchars_and_tags(0);
        assert_eq!(
            vis_chars_c, vis_chars_p,
            "visible window must also match exactly"
        );
    }

    #[test]
    fn reflow_over_compressed_scrollback_matches_uncompressed_reflow() {
        fn build_and_reflow(compress: bool) -> Vec<Row> {
            let mut buf = Buffer::new(20, 3).with_scrollback_limit(200);
            push_numbered_lines(&mut buf, 20);
            let _ = buf.compact_idle_scrollback(usize::MAX);
            if compress {
                let visible_start = buf.visible_window_start(0);
                assert!(buf.compress_scrollback_block(0, visible_start));
            }
            buf.set_size(8, 3, 0);
            buf.rows.to_vec()
        }

        let compressed = build_and_reflow(true);
        let plain = build_and_reflow(false);

        assert_eq!(compressed.len(), plain.len());
        for (a, b) in compressed.iter().zip(plain.iter()) {
            assert_eq!(a.cells(), b.cells());
            assert_eq!(a.max_width(), b.max_width());
            assert_eq!(a.origin, b.origin);
            assert_eq!(a.join, b.join);
        }
    }

    #[test]
    fn alt_screen_round_trip_preserves_compressed_primary_scrollback() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2);

        assert!(buf.compress_scrollback_block(0, visible_start));
        assert_eq!(buf.blocks.len(), 1);

        let (chars_before, tags_before, ..) = buf.scrollback_as_tchars_and_tags(0);
        // The read above transparently decompressed everything back to
        // Compact; re-compress so the round trip actually exercises a
        // non-empty `blocks` map across the switch.
        assert!(buf.compress_scrollback_block(0, visible_start));
        assert_eq!(buf.blocks.len(), 1);

        buf.enter_fresh_alternate();
        assert!(
            buf.blocks.is_empty(),
            "alt screen must start with no blocks"
        );
        assert_eq!(
            buf.rows.block_map().iter().filter(|e| e.is_some()).count(),
            0
        );

        buf.switch_to_primary();

        assert_eq!(
            buf.blocks.len(),
            1,
            "compressed block must survive the round trip"
        );
        for i in 0..visible_start {
            assert!(buf.rows[i].is_evicted());
        }

        let (chars_after, tags_after, ..) = buf.scrollback_as_tchars_and_tags(0);
        assert_eq!(chars_before, chars_after);
        assert_eq!(tags_before, tags_after);
    }

    #[test]
    fn ensure_decompressed_clears_eviction_flag_so_reads_no_longer_assert() {
        let mut buf = buffer_with_compact_scrollback(10);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 1);

        assert!(buf.compress_scrollback_block(0, visible_start));
        assert!(buf.rows[0].is_evicted());

        buf.ensure_decompressed(0..visible_start);

        assert!(!buf.rows[0].is_evicted());
        // A direct read must now succeed without tripping the diagnostic
        // debug_assert in `Row::cells_ref`.
        let _ = buf.rows[0].cells();
    }

    /// Regression: the idle tick calls `compact_idle_scrollback`
    /// on every pass, and by then earlier passes have already compressed the
    /// oldest rows into blocks. Those rows are inert placeholders; compacting
    /// them tripped `Row::cells_ref`'s eviction `debug_assert` (and, in
    /// release, replaced the placeholder's storage). They must be skipped,
    /// stay evicted, and still round-trip their content.
    #[test]
    fn compact_idle_scrollback_skips_rows_evicted_to_a_block() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs scrollback");
        let (chars_before, tags_before, ..) =
            buf.visible_as_tchars_and_tags(buf.max_scroll_offset());

        assert!(buf.compress_scrollback_block(0, visible_start));
        assert!(buf.rows[0].is_evicted());

        // Second idle pass over an already-compressed region.
        let compacted = buf.compact_idle_scrollback(usize::MAX);

        assert_eq!(compacted, 0, "evicted rows consume no compaction budget");
        assert!(
            (0..visible_start).all(|i| buf.rows[i].is_evicted()),
            "the pass must leave compressed rows evicted"
        );
        assert!(
            (0..visible_start).all(|i| !buf.rows[i].is_compact()),
            "an evicted placeholder must not be turned into a compact row"
        );

        let (chars_after, tags_after, ..) = buf.visible_as_tchars_and_tags(buf.max_scroll_offset());
        assert_eq!(chars_before, chars_after);
        assert_eq!(tags_before, tags_after);
    }

    #[test]
    fn erase_scrollback_drops_compressed_blocks() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2);

        assert!(buf.compress_scrollback_block(0, visible_start));
        assert_eq!(buf.blocks.len(), 1);

        buf.erase_scrollback();

        assert!(buf.blocks.is_empty());
        assert_eq!(buf.rows.block_map().len(), buf.rows.len());
        assert!(buf.rows.block_map().iter().all(Option::is_none));
    }

    /// Regression: scrolling back into a
    /// compressed region via the *visible-window* flatten path
    /// (`visible_as_tchars_and_tags_extended` with a nonzero scroll offset)
    /// must decompress the evicted rows first, not trip `cells_ref`'s
    /// eviction `debug_assert` (debug) / render blank (release). This path is
    /// the one the GUI actually drives when the user scrolls up.
    #[test]
    fn scrolled_visible_window_flatten_decompresses_compressed_rows() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs scrollback");

        // Baseline: flatten the fully-scrolled-back view (offset large
        // enough to pin the window at the very top of the buffer) BEFORE
        // compressing, so we have a known-good comparison.
        let max_offset = buf.max_scroll_offset();
        assert!(max_offset > 0, "test needs a scrollable buffer");
        let (chars_before, tags_before, ..) = buf.visible_as_tchars_and_tags(max_offset);

        // Compress the entire scrollback region, then flatten the same
        // scrolled-back view again. Must be byte-identical and must not
        // panic on an evicted placeholder.
        assert!(buf.compress_scrollback_block(0, visible_start));
        assert!(!buf.blocks.is_empty(), "scrollback should be compressed");

        let (chars_after, tags_after, ..) = buf.visible_as_tchars_and_tags(max_offset);
        assert_eq!(
            chars_before, chars_after,
            "scrolled-back flatten must be identical before/after compression"
        );
        assert_eq!(tags_before, tags_after);
    }

    /// Regression: placement removal over a buffer with compressed
    /// scrollback decides by the placement store and must not read the
    /// evicted rows' cells (which would trip the eviction `debug_assert`) or
    /// decompress them.
    #[test]
    fn placement_removal_over_compressed_scrollback_does_not_panic() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs scrollback");

        assert!(buf.compress_scrollback_block(0, visible_start));
        assert!(!buf.blocks.is_empty());

        // None of these may panic or touch the compressed scrollback rows, so
        // the compressed block stays resident.
        buf.remove_placements_of_image(42);
        for selector in [
            PlacementSelector::VisibleOrBelow,
            PlacementSelector::WithZ(0),
            PlacementSelector::InColumn(0),
            PlacementSelector::Image(42),
        ] {
            let _ = buf.remove_placements_matching(selector, VirtualPolicy::AlsoRemove);
        }

        assert_eq!(
            buf.blocks.len(),
            1,
            "placement removal must not decompress/evict compressed rows"
        );
        for i in 0..visible_start {
            assert!(buf.rows[i].is_evicted(), "row {i} must stay evicted");
        }
    }

    // -------------------------------------------------------------------
    // compress_idle_scrollback
    // -------------------------------------------------------------------

    #[test]
    fn compress_idle_scrollback_compresses_already_compacted_rows() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(200);
        push_numbered_lines(&mut buf, 20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs scrollback");

        let (chars_before, tags_before, offsets_before, urls_before) =
            buf.scrollback_as_tchars_and_tags(0);

        // Compact first, then compress — mirrors
        // the idle-tick sequencing in `freminal/src/gui/pty.rs`.
        let compacted = buf.compact_idle_scrollback(usize::MAX);
        assert!(compacted > 0, "test needs rows to compact");

        let compressed = buf.compress_idle_scrollback(usize::MAX);
        assert!(compressed > 0, "expected some rows to be compressed");
        assert!(!buf.blocks.is_empty(), "expected at least one block");

        for i in 0..visible_start {
            assert!(buf.rows[i].is_evicted(), "row {i} should be evicted");
            assert!(buf.rows.block_map()[i].is_some());
        }
        for i in visible_start..buf.rows.len() {
            assert!(!buf.rows[i].is_evicted(), "visible row {i} untouched");
        }

        let (chars_after, tags_after, offsets_after, urls_after) =
            buf.scrollback_as_tchars_and_tags(0);
        assert_eq!(
            chars_before, chars_after,
            "flattened characters must be identical before/after idle compression"
        );
        assert_eq!(tags_before, tags_after);
        assert_eq!(offsets_before, offsets_after);
        assert_eq!(urls_before, urls_after);
    }

    #[test]
    fn compress_idle_scrollback_on_live_rows_compresses_nothing() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(200);
        push_numbered_lines(&mut buf, 20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs scrollback");

        // Deliberately do NOT compact: every scrollback row is still Live,
        // so compression must find nothing eligible.
        let compressed = buf.compress_idle_scrollback(usize::MAX);

        assert_eq!(compressed, 0);
        assert!(buf.blocks.is_empty());
        for i in 0..visible_start {
            assert!(!buf.rows[i].is_evicted());
            assert!(buf.rows.block_map().get(i).copied().flatten().is_none());
        }
    }

    #[test]
    fn compress_idle_scrollback_respects_budget_and_drains_over_multiple_calls() {
        let mut buf = buffer_with_compact_scrollback(2000);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 100, "test needs a large scrollback");

        let budget = 100usize;
        let mut total_compressed = 0usize;
        let mut iterations = 0usize;
        loop {
            let compressed = buf.compress_idle_scrollback(budget);
            assert!(
                compressed <= budget,
                "a single call must never compress more than its budget"
            );
            if compressed == 0 {
                break;
            }
            total_compressed += compressed;
            iterations += 1;
            assert!(
                iterations < 1_000,
                "compression should fully drain well within this many calls"
            );
        }

        assert!(
            iterations > 1,
            "a large scrollback should take more than one budgeted call to fully compress"
        );
        assert_eq!(total_compressed, visible_start);
        for i in 0..visible_start {
            assert!(buf.rows[i].is_evicted(), "row {i} should be evicted");
        }
    }

    #[test]
    fn compress_idle_scrollback_alternate_screen_is_noop() {
        let mut buf = buffer_with_compact_scrollback(20);
        buf.enter_fresh_alternate();
        assert_eq!(buf.kind, BufferType::Alternate);

        let compressed = buf.compress_idle_scrollback(usize::MAX);

        assert_eq!(compressed, 0);
        assert!(buf.blocks.is_empty());
    }

    #[test]
    fn compress_idle_scrollback_never_touches_the_visible_region() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 2, "test needs scrollback");

        let _ = buf.compress_idle_scrollback(usize::MAX);

        for i in visible_start..buf.rows.len() {
            assert!(
                !buf.rows[i].is_evicted(),
                "visible row {i} must never be compressed"
            );
            assert!(buf.rows.block_map().get(i).copied().flatten().is_none());
        }
    }

    #[test]
    fn compress_idle_scrollback_is_idempotent_once_fully_compressed() {
        let mut buf = buffer_with_compact_scrollback(20);

        let first_pass = buf.compress_idle_scrollback(usize::MAX);
        assert!(first_pass > 0, "test needs something to compress");

        // Fully compressed already: further calls must do no busy-work.
        assert_eq!(buf.compress_idle_scrollback(usize::MAX), 0);
        assert_eq!(buf.compress_idle_scrollback(usize::MAX), 0);
    }

    // ── Live-row counts ───────────────────────────────────

    /// Evict `n` rows from the front and keep the cursor on its row, as every
    /// production caller of `evict_front_rows` does for itself.
    fn evict(buf: &mut Buffer, n: usize) -> usize {
        let evicted = buf.evict_front_rows(n);
        buf.cursor.pos.y = buf.cursor.pos.y.saturating_sub(evicted);
        evicted
    }

    /// Number of block-map entries across the live rows that name a block.
    fn rows_referencing_blocks(buf: &Buffer) -> usize {
        buf.rows.block_map().iter().flatten().count()
    }

    /// Sum of every stored block's `live_rows`.
    fn total_live_rows(buf: &Buffer) -> usize {
        buf.blocks
            .values()
            .map(|slot| usize::value_from(slot.live_rows).unwrap())
            .sum()
    }

    /// The single block's id, asserting exactly one is stored.
    fn only_block_id(buf: &Buffer) -> BlockId {
        assert_eq!(buf.blocks.len(), 1);
        *buf.blocks.keys().next().unwrap()
    }

    #[test]
    fn compression_sets_live_rows_to_the_rows_it_evicted() {
        let mut buf = buffer_with_compact_scrollback(12);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 6, "test needs scrollback");

        assert!(buf.compress_scrollback_block(0, 4));
        assert!(buf.compress_scrollback_block(4, 2));

        assert_eq!(buf.blocks.len(), 2);
        let mut counts: Vec<u32> = buf.blocks.values().map(|s| s.live_rows).collect();
        counts.sort_unstable();
        assert_eq!(counts, vec![2, 4]);
        assert_eq!(total_live_rows(&buf), rows_referencing_blocks(&buf));
    }

    #[test]
    fn evicting_every_row_of_a_block_frees_it() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 6));
        assert_eq!(only_block_id_live_rows(&buf), 6);

        assert_eq!(evict(&mut buf, 6), 6);

        assert!(buf.blocks.is_empty(), "a fully evicted block must be freed");
        assert_eq!(rows_referencing_blocks(&buf), 0);
        buf.debug_assert_invariants();
    }

    fn only_block_id_live_rows(buf: &Buffer) -> u32 {
        buf.blocks[&only_block_id(buf)].live_rows
    }

    #[test]
    fn evicting_part_of_a_block_keeps_it_with_a_reduced_count() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 6));
        let id = only_block_id(&buf);

        assert_eq!(evict(&mut buf, 2), 2);

        assert_eq!(buf.blocks[&id].live_rows, 4);
        assert_eq!(rows_referencing_blocks(&buf), 4);
        buf.debug_assert_invariants();

        // The survivors still decompress to the right content: offsets are
        // block-relative, so evicting the front never remapped them.
        let (chars, ..) = buf.scrollback_as_tchars_and_tags(0);
        let text: String = chars
            .iter()
            .map(|c| match c {
                TChar::Ascii(b) => char::from(*b),
                _ => '?',
            })
            .collect();
        assert!(text.contains("line0002"), "row 2 must survive: {text}");
        assert!(!text.contains("line0001"), "row 1 was evicted: {text}");
    }

    #[test]
    fn a_bisected_block_is_freed_only_when_its_last_row_goes() {
        let mut buf = buffer_with_compact_scrollback(14);
        assert!(buf.compress_scrollback_block(0, 4));
        assert!(buf.compress_scrollback_block(4, 4));
        assert_eq!(buf.blocks.len(), 2);

        // 6 rows: all of block 0 and the first two rows of block 1.
        assert_eq!(evict(&mut buf, 6), 6);
        assert_eq!(buf.blocks.len(), 1, "block 0 freed, block 1 bisected");
        assert_eq!(only_block_id_live_rows(&buf), 2);
        buf.debug_assert_invariants();

        assert_eq!(evict(&mut buf, 2), 2);
        assert!(buf.blocks.is_empty());
        buf.debug_assert_invariants();
    }

    #[test]
    fn a_run_of_rows_from_one_block_is_released_in_one_call() {
        // The store coalesces consecutive evicted rows of one block into a
        // single release; the buffer-level count must still come out exact.
        let mut buf = buffer_with_compact_scrollback(20);
        assert!(buf.compress_scrollback_block(0, 8));
        assert!(buf.compress_scrollback_block(8, 8));
        assert_eq!(evict(&mut buf, 12), 12);
        assert_eq!(only_block_id_live_rows(&buf), 4);
        assert_eq!(total_live_rows(&buf), rows_referencing_blocks(&buf));
    }

    #[test]
    fn decompress_then_recompress_gets_a_new_block_id_and_count() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 6));
        let first = only_block_id(&buf);

        buf.ensure_decompressed(0..6);
        assert!(buf.blocks.is_empty(), "decompression removes the slot");
        assert_eq!(rows_referencing_blocks(&buf), 0);

        assert!(buf.compress_scrollback_block(0, 6));
        let second = only_block_id(&buf);
        assert_ne!(first, second, "recompression mints a new id");
        assert_eq!(buf.blocks[&second].live_rows, 6);

        // Evicting the rows frees the new block; the old id is long gone.
        assert_eq!(evict(&mut buf, 6), 6);
        assert!(buf.blocks.is_empty());
        buf.debug_assert_invariants();
    }

    #[test]
    fn decompressing_through_a_partly_evicted_block_clears_every_reference() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 6));
        assert_eq!(evict(&mut buf, 2), 2);

        buf.ensure_decompressed(0..buf.rows.len());

        assert!(buf.blocks.is_empty());
        assert_eq!(rows_referencing_blocks(&buf), 0);
        buf.debug_assert_invariants();
    }

    #[test]
    fn erase_scrollback_leaves_no_block_and_no_reference() {
        let mut buf = buffer_with_compact_scrollback(20);
        let visible_start = buf.visible_window_start(0);
        assert!(buf.compress_scrollback_block(0, visible_start / 2));
        assert!(
            buf.compress_scrollback_block(visible_start / 2, visible_start - visible_start / 2)
        );
        assert_eq!(buf.blocks.len(), 2);

        buf.erase_scrollback();

        assert!(buf.blocks.is_empty());
        assert_eq!(rows_referencing_blocks(&buf), 0);
        buf.debug_assert_invariants();
    }

    /// Eviction through the real hot path (`enforce_scrollback_limit`), with
    /// compressed rows at the front, keeps every block's count equal to the
    /// rows that reference it; the debug invariant asserts this on every line.
    #[test]
    fn counts_stay_exact_through_scrollback_limit_eviction() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(40);
        push_numbered_lines(&mut buf, 38);
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let _ = buf.compress_idle_scrollback(usize::MAX);
        let initial_blocks = buf.blocks.len();
        assert!(initial_blocks > 0, "the test must exercise blocks");

        let mut freed = false;
        for round in 0..10 {
            push_numbered_lines(&mut buf, 6);
            assert_eq!(
                total_live_rows(&buf),
                rows_referencing_blocks(&buf),
                "round {round}"
            );
            freed |= buf.blocks.len() < initial_blocks;
        }
        assert!(freed, "eviction must have released at least one block");
        assert_eq!(buf.rows.len(), 3 + 40, "limit stays exact");
    }

    /// The count survives an alternate-screen round trip: the blocks are
    /// parked with the primary rows and restored with them.
    #[test]
    fn counts_survive_an_alternate_screen_round_trip() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 6));
        buf.enter_fresh_alternate();
        buf.switch_to_primary();
        assert_eq!(only_block_id_live_rows(&buf), 6);
        buf.debug_assert_invariants();
    }

    /// ED 3 must not discard a block that still has rows in the visible
    /// window. If the window reaches up over compressed rows, the block
    /// straddles the scrollback boundary when `erase_scrollback` evicts
    /// everything above it.
    ///
    /// A height grow no longer produces that state (it restores the blocks it
    /// re-exposes), so the window is widened directly here:
    /// the guard in `erase_scrollback` is defence in depth for any path that
    /// leaves a compressed row inside the window, and must keep working.
    #[test]
    fn erase_scrollback_keeps_a_block_that_straddles_the_visible_window() {
        let mut buf = buffer_with_compact_scrollback(14);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start >= 8, "test needs scrollback");
        assert!(buf.compress_scrollback_block(0, visible_start));
        let id = only_block_id(&buf);

        // Widen the window over the last compressed rows (see above).
        buf.height = 3 + 4;
        let new_start = buf.visible_window_start(0);
        assert!(
            new_start > 0 && new_start < visible_start,
            "the window must now reach into the block: {new_start} vs {visible_start}"
        );

        buf.erase_scrollback();

        // The rows still in the window keep their compressed content.
        let straddling = visible_start - new_start;
        assert_eq!(buf.blocks.len(), 1, "the block must survive ED 3");
        assert_eq!(
            buf.blocks[&id].live_rows,
            u32::value_from(straddling).unwrap()
        );
        assert_eq!(rows_referencing_blocks(&buf), straddling);
        buf.debug_assert_invariants();

        // And they still read back correctly.
        let (chars, ..) = buf.visible_as_tchars_and_tags(0);
        let text: String = chars
            .iter()
            .map(|c| match c {
                TChar::Ascii(b) => char::from(*b),
                _ => '?',
            })
            .collect();
        assert!(
            text.contains(&format!("line{new_start:04}")),
            "the first surviving row must be intact: {text}"
        );
        assert!(buf.blocks.is_empty(), "reading restored the block");
    }
    // ── Debug bookkeeping checks ──────────────────────────

    /// Two stored blocks of four rows each (rows 0..4 and 4..8) in a buffer
    /// whose scrollback has been compacted.
    #[cfg(debug_assertions)]
    fn buffer_with_two_blocks() -> (Buffer, BlockId, BlockId) {
        let mut buf = buffer_with_compact_scrollback(14);
        assert!(buf.compress_scrollback_block(0, 4));
        assert!(buf.compress_scrollback_block(4, 4));
        let (first, second) = (BlockId::new(0), BlockId::new(1));
        (buf, first, second)
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_block_tally_follows_compression_eviction_and_restoration() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert_eq!(buf.rows.block_tally(), BlockTally::default());

        assert!(buf.compress_scrollback_block(0, 6));
        assert_eq!(buf.rows.block_tally(), BlockTally { refs: 6, live: 6 });

        assert_eq!(evict(&mut buf, 2), 2);
        assert_eq!(buf.rows.block_tally(), BlockTally { refs: 4, live: 4 });

        assert!(buf.compress_scrollback_block(4, 3));
        assert_eq!(buf.rows.block_tally(), BlockTally { refs: 7, live: 7 });

        buf.ensure_decompressed(0..buf.rows.len());
        assert_eq!(buf.rows.block_tally(), BlockTally::default());
        assert!(buf.blocks.is_empty());
    }

    #[cfg(debug_assertions)]
    #[test]
    fn evicting_every_row_of_a_block_returns_the_tally_to_zero() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 6));

        assert_eq!(evict(&mut buf, 6), 6);

        assert_eq!(buf.rows.block_tally(), BlockTally::default());
        assert!(buf.blocks.is_empty());
        buf.debug_assert_invariants();
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_parked_screen_keeps_its_tally_while_the_alternate_is_active() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 6));

        buf.enter_fresh_alternate();
        assert_eq!(buf.rows.block_tally(), BlockTally::default());
        let parked = buf.parked_primary.as_ref().unwrap();
        assert_eq!(parked.rows.block_tally(), BlockTally { refs: 6, live: 6 });
        buf.debug_assert_invariants();

        buf.switch_to_primary();
        assert_eq!(buf.rows.block_tally(), BlockTally { refs: 6, live: 6 });
        buf.debug_assert_invariants();
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "which has 2 live rows")]
    fn releasing_more_rows_than_a_block_holds_trips_the_debug_assertion() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 2));
        let id = only_block_id(&buf);

        release_block_rows(&mut buf.blocks, id, 3);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "which is not stored")]
    fn releasing_rows_of_an_unstored_block_trips_the_debug_assertion() {
        let mut buf = buffer_with_compact_scrollback(12);

        release_block_rows(&mut buf.blocks, BlockId::new(99), 1);
    }

    /// A block table that lost its slot while rows still name it is found by
    /// the very next eviction of one of those rows, with no walk involved.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "which is not stored")]
    fn evicting_a_row_whose_block_is_gone_trips_the_debug_assertion() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 4));
        buf.blocks.clear();

        let _ = buf.evict_front_rows(1);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "rows reference blocks but the stored blocks hold")]
    fn a_tally_whose_totals_disagree_is_reported_by_the_cheap_check() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 4));

        // As if a row's reference had been cleared with no matching release.
        buf.rows.block_tally_mut().sub_refs(1);

        buf.debug_assert_invariants();
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "blocks are stored but 0 rows reference blocks")]
    fn a_block_table_that_outlives_its_last_reference_is_reported_by_the_cheap_check() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 4));
        // The references and their tally go, the block stays.
        let count = buf.rows.block_map().iter().flatten().count();
        buf.rows.block_map_mut().fill(None);
        buf.rows.block_tally_mut().sub_refs(count);
        buf.rows.block_tally_mut().sub_live(count);

        Buffer::debug_assert_block_tally("active", &buf.rows, &buf.blocks);
    }

    /// What the O(1) check cannot see and the walk must: two blocks whose
    /// counts are off by one in opposite directions leave the totals equal.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "live_rows")]
    fn offsetting_live_row_drift_is_found_only_by_the_walk() {
        let (mut buf, first, second) = buffer_with_two_blocks();
        buf.blocks.get_mut(&first).unwrap().live_rows += 1;
        buf.blocks.get_mut(&second).unwrap().live_rows -= 1;

        // The totals still agree, so the O(1) check passes.
        Buffer::debug_assert_block_tally("active", &buf.rows, &buf.blocks);

        buf.debug_assert_block_walk();
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "tallied")]
    fn a_tally_that_agrees_with_itself_but_not_the_map_is_found_by_the_walk() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 4));
        buf.rows.block_tally_mut().add_refs(1);
        buf.rows.block_tally_mut().add_live(1);

        // Equal totals: the cheap check passes.
        Buffer::debug_assert_block_tally("active", &buf.rows, &buf.blocks);

        buf.debug_assert_block_walk();
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "live_rows")]
    fn compression_that_forgets_the_live_row_count_is_found_by_the_walk() {
        let mut buf = buffer_with_compact_scrollback(12);
        assert!(buf.compress_scrollback_block(0, 4));
        let id = only_block_id(&buf);
        buf.blocks.get_mut(&id).unwrap().live_rows = 3;

        buf.debug_assert_block_walk();
    }
    #[cfg(debug_assertions)]
    #[test]
    fn idle_compression_defers_the_recount_and_restores_the_default() {
        let mut buf = buffer_with_compact_scrollback(60);
        assert_eq!(buf.rows.block_walk(), BlockWalk::AfterEachCompression);

        let compressed = buf.compress_idle_scrollback(usize::MAX);

        assert!(compressed > 0);
        assert_eq!(buf.rows.block_walk(), BlockWalk::AfterEachCompression);
        // The deferred recount ran: the totals match the block map.
        buf.debug_assert_block_walk();
        assert_eq!(buf.rows.block_tally().refs, compressed);
    }

    /// A direct call recounts when it finishes: a count forged beforehand is
    /// reported by that call itself, not by a later one.
    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "tallied")]
    fn a_direct_compression_recounts_the_block_map() {
        let mut buf = buffer_with_compact_scrollback(12);
        buf.rows.block_tally_mut().add_refs(1);
        buf.rows.block_tally_mut().add_live(1);

        let _ = buf.compress_scrollback_block(0, 4);
    }
}
