// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The buffer's row storage: rows plus the two per-row side tables that must
//! stay index-parallel with them.
//!
//! [`RowStore`] owns, as one unit:
//!
//! - `rows` — the [`Row`]s themselves (scrollback + visible region);
//! - `cache` — each row's flat-representation cache entry
//!   ([`RowCacheEntry`]), boxed so an empty slot is one pointer rather than
//!   the entry's full size (the table is moved and drained on eviction, and
//!   most rows in scrollback hold no entry); `None` means "dirty, re-flatten
//!   on next snapshot";
//! - `blocks` — each row's reference into a compressed scrollback block
//!   ([`BlockRowRef`]); `None` means "not currently compressed".
//!
//! Before this type existed those were three `Vec`s on [`Buffer`](super::Buffer)
//! that every structural edit had to update by hand, with one documented
//! exception (the block map was allowed to lag the rows). Every *structural*
//! mutation — anything that changes the number or order of rows — now goes
//! through a [`RowStore`] method that updates all three together, so the three
//! lengths are equal by construction and the "block map may lag" relaxation no
//! longer exists.
//!
//! Row *content* is still edited in place through `DerefMut<Target = [Row]>`;
//! that never changes any length. The two side tables are reached through
//! [`RowStore::cache`] / [`RowStore::block_map`] and their `_mut` forms, or
//! all at once, as disjoint borrows, through [`RowStore::split_mut`].
//!
//! # Logical row numbers
//!
//! The store also owns a `base`: the [`RowNumber`] of the row at index `0`.
//! Row `i` is numbered `base + i`. Front eviction advances `base` by the number
//! of rows removed, so a surviving row's number never changes; anything that
//! must keep pointing at a row across eviction stores its [`RowNumber`] and
//! converts back with [`RowStore::index_of`]. A number is never re-issued after
//! front eviction. A trailing [`RowStore::pop`] (or [`RowStore::remove_rows`]
//! with nothing below the range) does re-issue the removed rows' numbers, and
//! [`RowStore::insert_rows`] / [`RowStore::remove_rows`] in the middle shift
//! the numbers of every row after the point; the caller records the remap
//! for each of those, since the store itself only does the table surgery.
//!
//! # Moving-head storage and O(evicted) eviction
//!
//! Storage is three plain `Vec`s sharing one `head`. The *live* region is
//! `[head..]`; `[..head]` holds *dead slots*: the zero-width placeholder row,
//! `None` cache entry and `None` block reference that
//! [`RowStore::evict_front`] leaves behind. Evicting from the front therefore
//! costs O(rows evicted): each evicted slot's payload (cell storage, flatten
//! cache bytes) is dropped immediately, `head` and `base` advance, and no
//! surviving row moves.
//!
//! Every read accessor (`Deref`, `len`, iteration, `cache`, `block_map`,
//! [`RowStore::split_mut`]) exposes only the live region, so the dead slots
//! are invisible: indices are always live-relative and the logical length is
//! exact at every moment. The dead slots are reclaimed in bulk by
//! *compaction* (`drain(..head)` on all three `Vec`s) once
//! `head >= max(live / COMPACT_LIVE_DIVISOR, MIN_COMPACT_DEAD_SLOTS)`, which
//! keeps the amortised cost of compaction at O(1) moved rows per eviction
//! while bounding the dead-slot overhead to a fixed fraction of the live rows.
//! Compaction changes no row number and no live index.
//!
//! [`RowStore::capacity`] and [`RowStore::cache_capacity`] report the full
//! allocations, dead slots included, so memory accounting stays honest.
//!
//! # The spare cell vector
//!
//! Under sustained output a full scrollback evicts one row per line feed
//! while the line feed creates one. Freeing the evicted row's cell vector and
//! allocating a fresh one for the new row is pure allocator traffic, so the
//! store keeps one *spare*: an empty `Vec<Cell>` that retains the capacity of
//! the most recently evicted row. [`RowStore::take_spare`] hands it to the
//! next row created, which then fills it without growing. The spare is a bare
//! allocation, not a row: it is never reachable through `Deref`, `len`,
//! iteration or the side tables, and it carries no row number, epoch, cache
//! entry or block reference.

use std::ops::{Deref, DerefMut};

use freminal_common::buffer_states::row_number::RowNumber;

use crate::cell::Cell;
use crate::row::Row;

use super::{BlockId, BlockRowRef, RowCacheEntry};

/// Compaction never runs while fewer than this many dead slots exist, so a
/// small store (the alternate screen, a short test buffer) is not re-packed on
/// every few evictions.
const MIN_COMPACT_DEAD_SLOTS: usize = 64;

/// Compaction runs once the dead slots reach `live / COMPACT_LIVE_DIVISOR`
/// (and at least [`MIN_COMPACT_DEAD_SLOTS`]).
///
/// With the divisor `2`, compaction moves the live rows once per `live / 2`
/// evictions: the amortised cost is at most two row moves per evicted row,
/// and the dead slots never exceed half the live rows (so the slot arrays
/// stay within 1.5x the live size). A larger divisor compacts sooner and
/// wastes less memory at the price of more frequent moves; a smaller one is
/// the reverse. Valid range: `live / 4 ..= live`.
const COMPACT_LIVE_DIVISOR: usize = 2;

/// Largest cell-vector capacity, in cells, the spare will keep: 512 cells,
/// about 32 KiB.
///
/// A row whose vector grew past this (a very wide terminal, or a row that
/// once held a long soft-wrapped run) is the exception, not the steady state;
/// holding its allocation would pin memory for as long as the store lives to
/// save one allocation on a row that is unlikely to need it.
pub(in crate::buffer) const MAX_SPARE_CELL_CAPACITY: usize = 512;

/// The inert row left in a dead slot. Zero-width and unallocated, so keeping
/// a dead slot costs only the `Row` struct itself.
const fn dead_row() -> Row {
    Row::new(0)
}

/// The live region `[head..]` of one of the store's tables.
///
/// `head <= table.len()` is a `RowStore` invariant; a violation degrades to an
/// empty slice rather than panicking.
const fn live<T>(table: &[T], head: usize) -> &[T] {
    match table.split_at_checked(head) {
        Some((_, live)) => live,
        None => &[],
    }
}

/// Mutable form of [`live`].
const fn live_mut<T>(table: &mut [T], head: usize) -> &mut [T] {
    match table.split_at_mut_checked(head) {
        Some((_, live)) => live,
        None => &mut [],
    }
}

/// Keep `cells`' allocation as the spare when it is worth keeping.
///
/// Worth keeping means strictly larger than the current spare (so the largest
/// recent allocation wins, and a run of evictions settles on the best one) and
/// no larger than [`MAX_SPARE_CELL_CAPACITY`]. The cells are dropped before
/// the allocation is kept, so the spare is always empty. Anything not kept is
/// simply dropped, exactly as it would have been with the row.
fn keep_as_spare(spare: &mut Vec<Cell>, mut cells: Vec<Cell>) {
    let capacity = cells.capacity();
    if capacity > spare.capacity() && capacity <= MAX_SPARE_CELL_CAPACITY {
        cells.clear();
        *spare = cells;
    }
}

/// What a [`RowStore::evict_front`] call did.
///
/// Deliberately minimal: it carries only what every current caller needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::buffer) struct EvictionReport {
    /// Number of rows actually removed from the front. Equals the requested
    /// count unless that exceeded the number of stored rows, in which case it
    /// is clamped to the row count.
    pub rows: usize,
}

/// One slot of the per-row flatten-cache table: `None` when the row must be
/// re-flattened, otherwise the entry behind a `Box`.
///
/// The box keeps the table at one pointer per row. The entry is large, the
/// table is drained from the front on every eviction, and a scrollback row
/// usually holds no entry, so an inline entry would make every empty slot pay
/// for the full size.
pub(in crate::buffer) type RowCacheSlot = Option<Box<RowCacheEntry>>;

/// Debug-only running totals of the compressed-block bookkeeping paired with
/// one [`RowStore`]: how many block-map entries name a block, and the sum of
/// the paired block table's `live_rows`.
///
/// The two are equal whenever the buffer is consistent (each slot's
/// `live_rows` is the number of map entries naming it), so comparing them is
/// an O(1) stand-in for the O(rows) walk that recounts the map. They are
/// maintained where the block map and the block table change, and the walk
/// verifies them against a recount, so a site that forgets to update one is
/// found at the next structural change rather than silently accepted. See
/// `Buffer::debug_assert_block_tally` for what the comparison can and cannot
/// see.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::buffer) struct BlockTally {
    /// Block-map entries that name a block.
    pub(in crate::buffer) refs: usize,
    /// Sum of every stored block's `live_rows`.
    pub(in crate::buffer) live: usize,
}

#[cfg(debug_assertions)]
impl BlockTally {
    /// `n` more block-map entries name a block.
    pub(in crate::buffer) const fn add_refs(&mut self, n: usize) {
        self.refs = self.refs.saturating_add(n);
    }

    /// `n` fewer block-map entries name a block. More than are tallied is a
    /// bookkeeping bug (a site that dropped references without the tally being
    /// raised for them), so it asserts rather than clamping.
    pub(in crate::buffer) const fn sub_refs(&mut self, n: usize) {
        debug_assert!(
            self.refs.checked_sub(n).is_some(),
            "more block references removed than are tallied"
        );
        self.refs = self.refs.saturating_sub(n);
    }

    /// The stored blocks' `live_rows` grew by `n` in total.
    pub(in crate::buffer) const fn add_live(&mut self, n: usize) {
        self.live = self.live.saturating_add(n);
    }

    /// The stored blocks' `live_rows` shrank by `n` in total. Asserts, like
    /// [`Self::sub_refs`], when `n` exceeds what is tallied.
    pub(in crate::buffer) const fn sub_live(&mut self, n: usize) {
        debug_assert!(
            self.live.checked_sub(n).is_some(),
            "more live rows released than are tallied"
        );
        self.live = self.live.saturating_sub(n);
    }
}

/// Debug-only: when `compress_scrollback_block` recounts the block map.
///
/// The recount is O(rows). A caller that compresses many blocks in a row
/// defers it to its own end, so the recount runs once, not once per block.
#[cfg(debug_assertions)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(in crate::buffer) enum BlockWalk {
    /// Each compression recounts when it finishes.
    #[default]
    AfterEachCompression,
    /// The caller recounts after its last compression.
    DeferredToCaller,
}

/// Rows, their flatten-cache entries, and their compressed-block references,
/// kept index-parallel by construction. See the module docs.
///
/// Invariants: the three tables have equal length; `head <= rows.len()`; every
/// slot in `[..head]` is a dead slot (placeholder row, `None`, `None`).
#[derive(Debug, Clone)]
pub(in crate::buffer) struct RowStore {
    rows: Vec<Row>,
    cache: Vec<RowCacheSlot>,
    blocks: Vec<Option<BlockRowRef>>,
    /// Number of dead slots at the front of each table; the live region is
    /// `[head..]`. See the module docs.
    head: usize,
    /// Logical number of the live row at index `0`. See the module docs.
    base: RowNumber,
    /// The spare cell vector: always empty (`len() == 0`), keeping only its
    /// capacity, which never exceeds [`MAX_SPARE_CELL_CAPACITY`]. See the
    /// module docs.
    ///
    /// A clone starts with an empty, unallocated spare: `Vec::clone` of an
    /// empty vector keeps no capacity, and a clone has no evicted-row history
    /// to recycle.
    spare: Vec<Cell>,
    /// Running totals for the block bookkeeping paired with this store; see
    /// [`BlockTally`]. Reset whenever the whole store is replaced.
    #[cfg(debug_assertions)]
    block_tally: BlockTally,
    /// When `compress_scrollback_block` recounts the block map; see
    /// [`BlockWalk`].
    #[cfg(debug_assertions)]
    block_walk: BlockWalk,
}

impl RowStore {
    // ----------------------------------------------------------------
    // Logical row numbers
    // ----------------------------------------------------------------

    /// Logical number of the oldest retained row (index `0`).
    pub(in crate::buffer) const fn base(&self) -> RowNumber {
        self.base
    }

    /// Logical number the next pushed row would receive: `base + len`.
    pub(in crate::buffer) fn next_number(&self) -> RowNumber {
        self.base.saturating_add(self.len())
    }

    /// Logical number of the row at `index`.
    ///
    /// Defined for any index, including one past the end (the number the next
    /// pushed row will get); it is plain arithmetic, not a bounds check.
    pub(in crate::buffer) fn number_of(&self, index: usize) -> RowNumber {
        self.base.saturating_add(index)
    }

    /// Retained index of the row numbered `number`, or `None` when no such row
    /// is stored: evicted (below `base`), not yet created (at or past
    /// `next_number`), or in a different namespace.
    pub(in crate::buffer) fn index_of(&self, number: RowNumber) -> Option<usize> {
        number
            .rows_after(self.base)
            .filter(|&index| index < self.len())
    }

    /// A store of `rows` whose first row is numbered `base`; every cache entry
    /// and block reference is `None`.
    pub(in crate::buffer) fn from_rows_at(
        base: RowNumber,
        rows: impl IntoIterator<Item = Row>,
    ) -> Self {
        let mut store: Self = rows.into_iter().collect();
        store.base = base;
        store
    }

    // ----------------------------------------------------------------
    // Read access (live region only)
    // ----------------------------------------------------------------

    /// All live rows as a slice. `const`, unlike going through `Deref`.
    pub(in crate::buffer) const fn as_slice(&self) -> &[Row] {
        live(self.rows.as_slice(), self.head)
    }

    /// Number of live rows. Also available through `Deref`, but that path is
    /// not `const`, and `const fn` buffer methods need this.
    pub(in crate::buffer) const fn len(&self) -> usize {
        self.rows.len().saturating_sub(self.head)
    }

    /// `true` if there are no live rows. See [`Self::len`] for why this is
    /// inherent.
    pub(in crate::buffer) const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Capacity of the row allocation, in rows, **dead slots included**. Used
    /// by memory accounting.
    pub(in crate::buffer) const fn capacity(&self) -> usize {
        self.rows.capacity()
    }

    /// Capacity of the flatten-cache allocation, in entries, **dead slots
    /// included**. Used by memory accounting, which reports the cache
    /// allocation separately from rows.
    pub(in crate::buffer) const fn cache_capacity(&self) -> usize {
        self.cache.capacity()
    }

    /// Heap bytes held by the spare cell vector: its capacity, which is
    /// allocated even though it holds no cell. Used by memory accounting.
    pub(in crate::buffer) const fn spare_heap_bytes(&self) -> usize {
        self.spare.capacity() * core::mem::size_of::<Cell>()
    }

    /// Take the spare cell vector, leaving the spare empty and unallocated.
    ///
    /// The returned vector is empty but may have capacity; it is meant to
    /// back a newly created row (see [`Row::from_cells`]).
    pub(in crate::buffer) fn take_spare(&mut self) -> Vec<Cell> {
        debug_assert!(self.spare.is_empty(), "the spare must never hold a cell");
        std::mem::take(&mut self.spare)
    }

    /// Per-row flatten-cache entries, index-parallel to the live rows.
    pub(in crate::buffer) const fn cache(&self) -> &[RowCacheSlot] {
        live(self.cache.as_slice(), self.head)
    }

    /// Mutable per-row flatten-cache entries, index-parallel to the live rows.
    pub(in crate::buffer) const fn cache_mut(&mut self) -> &mut [RowCacheSlot] {
        live_mut(self.cache.as_mut_slice(), self.head)
    }

    /// Per-row compressed-block references, index-parallel to the live rows.
    pub(in crate::buffer) const fn block_map(&self) -> &[Option<BlockRowRef>] {
        live(self.blocks.as_slice(), self.head)
    }

    /// Mutable per-row compressed-block references, index-parallel to the live
    /// rows.
    pub(in crate::buffer) const fn block_map_mut(&mut self) -> &mut [Option<BlockRowRef>] {
        live_mut(self.blocks.as_mut_slice(), self.head)
    }

    /// The block bookkeeping totals; see [`BlockTally`].
    #[cfg(debug_assertions)]
    pub(in crate::buffer) const fn block_tally(&self) -> BlockTally {
        self.block_tally
    }

    /// Mutable block bookkeeping totals, for the sites that edit the block map
    /// or the paired block table.
    #[cfg(debug_assertions)]
    pub(in crate::buffer) const fn block_tally_mut(&mut self) -> &mut BlockTally {
        &mut self.block_tally
    }

    /// When `compress_scrollback_block` recounts the block map.
    #[cfg(debug_assertions)]
    pub(in crate::buffer) const fn block_walk(&self) -> BlockWalk {
        self.block_walk
    }

    /// Set when `compress_scrollback_block` recounts the block map.
    #[cfg(debug_assertions)]
    pub(in crate::buffer) const fn set_block_walk(&mut self, walk: BlockWalk) {
        self.block_walk = walk;
    }

    /// Borrow rows, cache entries and block references mutably *at once*.
    ///
    /// The three slices are disjoint (they are different allocations), cover
    /// the live region only, and all have the same length. This exists for the
    /// sites that must hold a mutable window over the rows and the matching
    /// window over the cache simultaneously, which separate `&mut self`
    /// accessors cannot express.
    pub(in crate::buffer) const fn split_mut(
        &mut self,
    ) -> (&mut [Row], &mut [RowCacheSlot], &mut [Option<BlockRowRef>]) {
        (
            live_mut(self.rows.as_mut_slice(), self.head),
            live_mut(self.cache.as_mut_slice(), self.head),
            live_mut(self.blocks.as_mut_slice(), self.head),
        )
    }

    // ----------------------------------------------------------------
    // Cache invalidation
    // ----------------------------------------------------------------

    /// Drop row `index`'s flatten-cache entry so the next flatten rebuilds it.
    ///
    /// Out-of-range indices are ignored. This is the one tolerant accessor:
    /// it exists for the call sites that were already written as
    /// `if i < cache.len() { cache[i] = None }`. It does **not** touch the
    /// row's own `dirty` flag.
    pub(in crate::buffer) fn invalidate(&mut self, index: usize) {
        if let Some(entry) = self.cache_mut().get_mut(index) {
            *entry = None;
        }
    }

    // ----------------------------------------------------------------
    // Structural mutators: all three tables move together
    // ----------------------------------------------------------------

    /// Append `row` at the bottom with an empty cache entry and no block
    /// reference.
    pub(in crate::buffer) fn push(&mut self, row: Row) {
        self.rows.push(row);
        self.cache.push(None);
        self.blocks.push(None);
    }

    /// Remove and return the bottom row together with its cache entry and
    /// block reference (both discarded).
    ///
    /// Popping a row re-issues its number to the next push, so every caller
    /// records a remap covering the popped rows: anything that named one of
    /// them must be translated, not left to alias the row pushed next.
    ///
    /// The caller is responsible for any bookkeeping keyed on a discarded
    /// block reference; the rows popped are window rows, which are never
    /// compressed.
    pub(in crate::buffer) fn pop(&mut self) -> Option<Row> {
        if self.is_empty() {
            return None;
        }
        let row = self.rows.pop()?;
        self.cache.pop();
        let block = self.blocks.pop();
        debug_assert!(
            block.is_none_or(|slot| slot.is_none()),
            "pop discarded a compressed-block reference; the caller owns its live-row count"
        );
        self.reset_if_drained();
        Some(row)
    }

    /// Insert `rows` before live index `at`, each with an empty cache entry
    /// and no block reference. `at == len()` appends.
    ///
    /// The three tables are spliced at the same physical position, so they
    /// stay in lockstep; `head`, `base`, the spare cell vector and the block
    /// tally are untouched. The numbers of the rows from `at` onwards grow by
    /// the count inserted, and the inserted rows take the numbers starting at
    /// `number_of(at)`: the caller records the remap for that shift.
    ///
    /// An `at` past the end is a caller bug; it asserts in debug builds and is
    /// clamped to the end in release builds rather than panicking.
    pub(in crate::buffer) fn insert_rows(
        &mut self,
        at: usize,
        rows: impl IntoIterator<Item = Row>,
    ) {
        debug_assert!(at <= self.len(), "insert_rows past the end of the store");
        // Appended and rotated into place. `Vec::splice` does the same, but
        // what it costs for one row, the usual case, depends on whether the
        // compiler inlines it.
        let physical = self.head + at.min(self.len());
        let before = self.rows.len();
        self.rows.extend(rows);
        let stored = self.rows.len();
        let count = stored - before;
        self.rows[physical..].rotate_right(count);
        self.cache.resize_with(stored, || None);
        self.cache[physical..].rotate_right(count);
        self.blocks.resize_with(stored, || None);
        self.blocks[physical..].rotate_right(count);
    }

    /// Remove the live rows `[at, at + count)` (clamped to the rows stored)
    /// from all three tables and drop them.
    ///
    /// `head`, `base` and the spare are untouched. The numbers of the rows
    /// after the removed range fall by the number removed; when nothing lies
    /// below, the removed numbers are issued again by later pushes, exactly as
    /// after [`Self::pop`]. The caller records the remap for either case.
    ///
    /// A removed row that still references a compressed block settles that
    /// reference the way [`Self::evict_front`] does: `release_block_rows` is
    /// called once per run of consecutive removed rows of the same block, so
    /// the caller keeps the block's live-row count right (and frees the block
    /// at zero). The rows a caller removes are normally window rows, which
    /// are never compressed, so the callback is normally not called. If no
    /// live row remains afterwards the all-dead tables are discarded, as after
    /// [`Self::pop`] and eviction.
    pub(in crate::buffer) fn remove_rows(
        &mut self,
        at: usize,
        count: usize,
        mut release_block_rows: impl FnMut(BlockId, u32),
    ) {
        let start = at.min(self.len());
        let end = start.saturating_add(count).min(self.len());
        if start == end {
            return;
        }
        let range = self.head + start..self.head + end;

        let mut run: Option<(BlockId, u32)> = None;
        #[cfg(debug_assertions)]
        let mut refs_dropped = 0usize;
        for block_ref in self.blocks[range.clone()].iter().flatten() {
            #[cfg(debug_assertions)]
            {
                refs_dropped += 1;
            }
            let id = block_ref.block_id();
            run = match run {
                Some((run_id, run_count)) if run_id == id => {
                    Some((run_id, run_count.saturating_add(1)))
                }
                Some((run_id, run_count)) => {
                    release_block_rows(run_id, run_count);
                    Some((id, 1))
                }
                None => Some((id, 1)),
            };
        }
        if let Some((run_id, run_count)) = run {
            release_block_rows(run_id, run_count);
        }
        #[cfg(debug_assertions)]
        {
            self.block_tally.sub_refs(refs_dropped);
            self.block_tally.sub_live(refs_dropped);
        }

        self.rows.drain(range.clone());
        self.cache.drain(range.clone());
        self.blocks.drain(range);
        self.reset_if_drained();
    }

    /// Remove the first `n` rows (clamped to the number stored) along with
    /// their cache entries and block references, in O(`n`).
    ///
    /// Each evicted slot becomes a dead slot (see the module docs): its row,
    /// cache entry and block reference are dropped immediately, so no payload
    /// outlives the eviction, and `head` / [`Self::base`] advance. No
    /// surviving row moves, so every surviving row keeps its index-relative
    /// order and its logical number. Compaction of the dead slots is deferred
    /// until enough have accumulated.
    ///
    /// `BlockRowRef::offset_in_block` is block-relative, so the surviving
    /// references need no remapping. For every evicted row that referenced a
    /// compressed block, `release_block_rows(block, count)` is called with the
    /// number of consecutive evicted rows of that block (a run), so the
    /// caller can maintain per-block live-row counts. The caller remains
    /// responsible for any other bookkeeping keyed on the removed rows (image
    /// cell counts, image reachability, marks).
    pub(in crate::buffer) fn evict_front(
        &mut self,
        n: usize,
        mut release_block_rows: impl FnMut(BlockId, u32),
    ) -> EvictionReport {
        let n = n.min(self.len());
        if n == 0 {
            return EvictionReport { rows: 0 };
        }
        let evicted = self.head..self.head + n;

        // A run of consecutive evicted rows that share one block, flushed to
        // `release_block_rows` when the block changes or the range ends.
        let mut run: Option<(BlockId, u32)> = None;
        #[cfg(debug_assertions)]
        let mut refs_dropped = 0usize;
        for ((row, entry), block) in self.rows[evicted.clone()]
            .iter_mut()
            .zip(self.cache[evicted.clone()].iter_mut())
            .zip(self.blocks[evicted].iter_mut())
        {
            // A row that owns its cells offers their allocation to the spare
            // before the row is discarded. Compact and block-evicted rows own
            // none, so they leave the spare as it was.
            if let Some(cells) = row.take_live_cells() {
                keep_as_spare(&mut self.spare, cells);
            }
            // Assigning drops the old values in place, which frees their
            // payloads right here without first moving a row and a cache
            // entry out of their slots.
            *row = dead_row();
            *entry = None;
            if let Some(block_ref) = block.take() {
                #[cfg(debug_assertions)]
                {
                    refs_dropped += 1;
                }
                let id = block_ref.block_id();
                run = match run {
                    Some((run_id, count)) if run_id == id => {
                        Some((run_id, count.saturating_add(1)))
                    }
                    Some((run_id, count)) => {
                        release_block_rows(run_id, count);
                        Some((id, 1))
                    }
                    None => Some((id, 1)),
                };
            }
        }
        if let Some((run_id, count)) = run {
            release_block_rows(run_id, count);
        }
        // Each dropped reference was released from its block one for one
        // (the release asserts it), so the two totals fall by the same count.
        #[cfg(debug_assertions)]
        {
            self.block_tally.sub_refs(refs_dropped);
            self.block_tally.sub_live(refs_dropped);
        }

        self.head += n;
        self.base = self.base.saturating_add(n);
        if !self.reset_if_drained() && self.head >= self.compaction_threshold() {
            self.compact();
        }
        EvictionReport { rows: n }
    }

    /// Replace every row with `rows`, resetting the cache and block map to
    /// match: every entry `None`.
    ///
    /// The new rows are numbered from the *old* [`Self::next_number`], so no
    /// row number is ever reused: anything still holding a number from the
    /// replaced content falls below the new `base` and is detectably invalid
    /// rather than aliasing a new row.
    pub(in crate::buffer) fn replace_all(&mut self, rows: Vec<Row>) {
        let base = self.next_number();
        *self = Self::from_rows_at(base, rows);
    }

    /// Remove and return every live row, leaving the store empty (all three
    /// tables empty, so still in lockstep). The cache entries and block
    /// references are discarded with the store's old contents. [`Self::base`]
    /// advances past the removed rows so numbers are not reused.
    pub(in crate::buffer) fn take_rows(&mut self) -> Vec<Row> {
        let next = self.next_number();
        let mut taken = std::mem::take(self);
        self.base = next;
        taken.rows.drain(..taken.head);
        taken.rows
    }

    /// Remove every row, cache entry and block reference. [`Self::base`]
    /// advances past the removed rows.
    #[cfg(test)]
    pub(in crate::buffer) fn clear_all(&mut self) {
        self.base = self.next_number();
        self.rows.clear();
        self.cache.clear();
        self.blocks.clear();
        self.head = 0;
        #[cfg(debug_assertions)]
        {
            self.block_tally = BlockTally::default();
        }
    }

    // ----------------------------------------------------------------
    // Dead-slot management
    // ----------------------------------------------------------------

    /// Number of dead slots currently held at the front of the tables.
    #[cfg(test)]
    pub(in crate::buffer) const fn dead_slots(&self) -> usize {
        self.head
    }

    /// Dead-slot count at which [`Self::evict_front`] compacts:
    /// `max(live / COMPACT_LIVE_DIVISOR, MIN_COMPACT_DEAD_SLOTS)`.
    const fn compaction_threshold(&self) -> usize {
        let proportional = self.len() / COMPACT_LIVE_DIVISOR;
        if proportional > MIN_COMPACT_DEAD_SLOTS {
            proportional
        } else {
            MIN_COMPACT_DEAD_SLOTS
        }
    }

    /// Drop the dead slots from all three tables. O(live rows); changes no
    /// live index and no row number.
    fn compact(&mut self) {
        self.rows.drain(..self.head);
        self.cache.drain(..self.head);
        self.blocks.drain(..self.head);
        self.head = 0;
    }

    /// If no live row remains, discard the (all-dead) tables outright instead
    /// of waiting for the compaction threshold. Returns whether it did.
    fn reset_if_drained(&mut self) -> bool {
        if self.rows.len() != self.head {
            return false;
        }
        self.rows.clear();
        self.cache.clear();
        self.blocks.clear();
        self.head = 0;
        true
    }
}

impl Default for RowStore {
    /// An empty store numbered from [`RowNumber::ZERO`].
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            cache: Vec::new(),
            blocks: Vec::new(),
            head: 0,
            base: RowNumber::ZERO,
            spare: Vec::new(),
            #[cfg(debug_assertions)]
            block_tally: BlockTally::default(),
            #[cfg(debug_assertions)]
            block_walk: BlockWalk::default(),
        }
    }
}

impl Deref for RowStore {
    type Target = [Row];

    fn deref(&self) -> &[Row] {
        self.as_slice()
    }
}

impl DerefMut for RowStore {
    /// Mutable access to row *content* (live rows only). The slice cannot
    /// change the number of rows, so the side tables stay parallel. Reordering
    /// through the slice (`swap`, `rotate_*`, ...) would **not** move the side
    /// tables; callers that relocate rows are responsible for relocating the
    /// matching cache entries themselves, exactly as before this type existed.
    fn deref_mut(&mut self) -> &mut [Row] {
        live_mut(self.rows.as_mut_slice(), self.head)
    }
}

impl<'a> IntoIterator for &'a RowStore {
    type Item = &'a Row;
    type IntoIter = std::slice::Iter<'a, Row>;

    fn into_iter(self) -> Self::IntoIter {
        self.as_slice().iter()
    }
}

impl<'a> IntoIterator for &'a mut RowStore {
    type Item = &'a mut Row;
    type IntoIter = std::slice::IterMut<'a, Row>;

    fn into_iter(self) -> Self::IntoIter {
        live_mut(self.rows.as_mut_slice(), self.head).iter_mut()
    }
}

impl FromIterator<Row> for RowStore {
    /// Build a store from rows, giving each an empty cache entry and no block
    /// reference. Numbering starts at [`RowNumber::ZERO`]; use
    /// [`RowStore::from_rows_at`] for another base.
    fn from_iter<I: IntoIterator<Item = Row>>(iter: I) -> Self {
        let rows: Vec<Row> = iter.into_iter().collect();
        let len = rows.len();
        Self {
            rows,
            cache: vec![None; len],
            blocks: vec![None; len],
            head: 0,
            base: RowNumber::ZERO,
            spare: Vec::new(),
            #[cfg(debug_assertions)]
            block_tally: BlockTally::default(),
            #[cfg(debug_assertions)]
            block_walk: BlockWalk::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::BlockId;

    /// A row identifiable by its width.
    fn marked_row(marker: usize) -> Row {
        Row::new(marker)
    }

    fn marker_of(row: &Row) -> usize {
        row.max_width()
    }

    /// A block reference identifiable by its block id (`BlockId` is opaque
    /// outside `crate::buffer`, so compare through `block_id()`).
    fn marked_ref(marker: u32) -> BlockRowRef {
        BlockRowRef::new(BlockId::new(marker), 0)
    }

    fn ref_marker(r: Option<BlockRowRef>) -> Option<BlockId> {
        r.map(BlockRowRef::block_id)
    }

    /// Bring the block tally in line with the block map a test just planted by
    /// hand, as `compress_scrollback_block` does for the references it makes.
    #[cfg(debug_assertions)]
    fn retally(store: &mut RowStore) {
        let n = store.block_map().iter().flatten().count();
        *store.block_tally_mut() = BlockTally { refs: n, live: n };
    }

    /// A store of `n` rows marked `0..n`, where every cache entry is `Some`
    /// and every block reference is `Some`, so a lockstep failure in any
    /// mutator shows up as a mismatched marker rather than a silent `None`.
    fn full_store(n: usize) -> RowStore {
        let mut store: RowStore = (0..n).map(marked_row).collect();
        for (i, entry) in store.cache_mut().iter_mut().enumerate() {
            let mut e = RowCacheEntry::empty();
            e.bytes = vec![0; i + 1];
            *entry = Some(Box::new(e));
        }
        for (i, r) in store.block_map_mut().iter_mut().enumerate() {
            *r = Some(marked_ref(u32::try_from(i).unwrap()));
        }
        #[cfg(debug_assertions)]
        retally(&mut store);
        store
    }

    /// The three tables have equal length.
    fn assert_lockstep(store: &RowStore) {
        assert_eq!(store.cache().len(), store.len(), "cache length");
        assert_eq!(store.block_map().len(), store.len(), "block map length");
    }

    /// Row `i`, its cache entry and its block reference all still carry the
    /// marker the store was built with, `expected[i]`.
    fn assert_markers(store: &RowStore, expected: &[usize]) {
        assert_lockstep(store);
        assert_eq!(store.len(), expected.len());
        for (i, &m) in expected.iter().enumerate() {
            assert_eq!(marker_of(&store[i]), m, "row {i}");
            assert_eq!(
                store.cache()[i].as_ref().map(|e| e.bytes.len()),
                Some(m + 1),
                "cache {i}"
            );
            assert_eq!(
                ref_marker(store.block_map()[i]),
                Some(BlockId::new(u32::try_from(m).unwrap())),
                "block ref {i}"
            );
        }
    }

    #[test]
    fn default_store_is_empty_and_in_lockstep() {
        let store = RowStore::default();
        assert!(store.is_empty());
        assert_lockstep(&store);
        assert_eq!(store.as_slice().len(), 0);
    }

    #[test]
    fn from_iter_creates_matching_none_entries() {
        let store: RowStore = (0..5).map(marked_row).collect();
        assert_eq!(store.len(), 5);
        assert_lockstep(&store);
        assert!(store.cache().iter().all(Option::is_none));
        assert!(store.block_map().iter().all(Option::is_none));
        for (i, row) in store.iter().enumerate() {
            assert_eq!(marker_of(row), i);
        }
    }

    #[test]
    fn from_iter_of_nothing_is_empty() {
        let store: RowStore = std::iter::empty().collect();
        assert!(store.is_empty());
        assert_lockstep(&store);
    }

    #[test]
    fn push_extends_all_three_with_none() {
        let mut store = full_store(3);
        store.push(marked_row(99));
        assert_eq!(store.len(), 4);
        assert_lockstep(&store);
        assert_eq!(marker_of(&store[3]), 99);
        assert!(store.cache()[3].is_none());
        assert!(store.block_map()[3].is_none());
        // Existing entries are untouched.
        assert_markers_prefix(&store, 3);
    }

    /// The first `n` entries of a `full_store` are still `0..n`.
    fn assert_markers_prefix(store: &RowStore, n: usize) {
        for i in 0..n {
            assert_eq!(marker_of(&store[i]), i);
            assert!(store.cache()[i].is_some());
            assert!(store.block_map()[i].is_some());
        }
    }

    #[test]
    fn push_onto_empty_store() {
        let mut store = RowStore::default();
        store.push(marked_row(7));
        assert_eq!(store.len(), 1);
        assert_lockstep(&store);
    }

    #[test]
    fn pop_shrinks_all_three_and_returns_the_row() {
        let mut store = full_store(4);
        let popped = pop_clean(&mut store).unwrap();
        assert_eq!(marker_of(&popped), 3);
        assert_markers(&store, &[0, 1, 2]);
    }

    #[test]
    fn pop_on_empty_store_is_none_and_keeps_lockstep() {
        let mut store = RowStore::default();
        assert!(store.pop().is_none());
        assert_lockstep(&store);
    }

    #[test]
    fn evict_front_drops_front_of_all_three() {
        let mut store = full_store(6);
        let report = store.evict_front(2, |_, _| {});
        assert_eq!(report, EvictionReport { rows: 2 });
        assert_markers(&store, &[2, 3, 4, 5]);
    }

    #[test]
    fn evict_front_zero_is_a_no_op() {
        let mut store = full_store(3);
        let report = store.evict_front(0, |_, _| {});
        assert_eq!(report.rows, 0);
        assert_markers(&store, &[0, 1, 2]);
    }

    #[test]
    fn evict_front_clamps_to_len_and_reports_actual() {
        let mut store = full_store(3);
        let report = store.evict_front(10, |_, _| {});
        assert_eq!(report.rows, 3);
        assert!(store.is_empty());
        assert_lockstep(&store);
    }

    #[test]
    fn evict_front_all_rows_exactly() {
        let mut store = full_store(3);
        let report = store.evict_front(3, |_, _| {});
        assert_eq!(report.rows, 3);
        assert!(store.is_empty());
        assert_lockstep(&store);
    }

    #[test]
    fn evict_front_then_push_keeps_lockstep() {
        let mut store = full_store(4);
        let _ = store.evict_front(1, |_, _| {});
        store.push(marked_row(50));
        assert_lockstep(&store);
        assert_eq!(store.len(), 4);
        assert_eq!(marker_of(&store[0]), 1);
        assert_eq!(marker_of(&store[3]), 50);
        assert!(store.cache()[3].is_none());
        assert!(store.block_map()[3].is_none());
    }

    #[test]
    fn replace_all_resets_side_tables_to_none() {
        let mut store = full_store(4);
        store.replace_all(vec![marked_row(10), marked_row(11)]);
        assert_eq!(store.len(), 2);
        assert_lockstep(&store);
        assert_eq!(marker_of(&store[0]), 10);
        assert!(store.cache().iter().all(Option::is_none));
        assert!(store.block_map().iter().all(Option::is_none));
    }

    #[test]
    fn replace_all_with_nothing_empties_the_store() {
        let mut store = full_store(4);
        store.replace_all(Vec::new());
        assert!(store.is_empty());
        assert_lockstep(&store);
    }

    #[test]
    fn take_rows_returns_the_rows_and_leaves_an_empty_lockstep_store() {
        let mut store = full_store(3);
        let rows = store.take_rows();
        let markers: Vec<usize> = rows.iter().map(marker_of).collect();
        assert_eq!(markers, vec![0, 1, 2]);
        assert!(store.is_empty());
        assert_lockstep(&store);
        // The store is reusable afterwards.
        store.push(marked_row(9));
        assert_eq!(store.len(), 1);
        assert_lockstep(&store);
    }

    #[test]
    fn clear_all_empties_all_three() {
        let mut store = full_store(4);
        store.clear_all();
        assert!(store.is_empty());
        assert_lockstep(&store);
    }

    #[test]
    fn invalidate_clears_only_that_cache_entry() {
        let mut store = full_store(3);
        store.invalidate(1);
        assert!(store.cache()[0].is_some());
        assert!(store.cache()[1].is_none());
        assert!(store.cache()[2].is_some());
        // Block references are untouched by cache invalidation.
        assert!(store.block_map().iter().all(Option::is_some));
        assert_lockstep(&store);
    }

    #[test]
    fn invalidate_out_of_range_is_ignored() {
        let mut store = full_store(2);
        store.invalidate(2);
        store.invalidate(usize::MAX);
        assert_markers(&store, &[0, 1]);
    }

    #[test]
    fn split_mut_slices_are_equal_length_and_independently_mutable() {
        let mut store = full_store(4);
        {
            let (rows, cache, blocks) = store.split_mut();
            assert_eq!(rows.len(), 4);
            assert_eq!(cache.len(), 4);
            assert_eq!(blocks.len(), 4);
            // All three held mutably at the same time.
            rows[0].dirty = true;
            cache[1] = None;
            blocks[2] = None;
        }
        assert!(store[0].dirty);
        assert!(store.cache()[1].is_none());
        assert!(store.block_map()[2].is_none());
        // Nothing else moved.
        assert!(store.cache()[0].is_some());
        assert!(store.cache()[2].is_some());
        assert!(store.block_map()[1].is_some());
        assert_lockstep(&store);
    }

    #[test]
    fn split_mut_windows_can_be_taken_over_a_sub_range() {
        let mut store = full_store(5);
        // Freshly built rows start dirty; start from all-clean so the
        // assertions below can see exactly which window was touched.
        for row in &mut store {
            row.dirty = false;
        }
        let (rows, cache, _) = store.split_mut();
        let (rows, cache) = (&mut rows[1..4], &mut cache[1..4]);
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            row.dirty = true;
            *entry = None;
        }
        assert!(!store[0].dirty);
        assert!(store[1].dirty && store[2].dirty && store[3].dirty);
        assert!(!store[4].dirty);
        assert!(store.cache()[0].is_some());
        assert!(store.cache()[1..4].iter().all(Option::is_none));
        assert!(store.cache()[4].is_some());
    }

    #[test]
    fn deref_mut_edits_row_content_without_changing_lengths() {
        let mut store = full_store(3);
        store[1].dirty = true;
        for row in &mut store {
            row.dirty = true;
        }
        assert!(store.iter().all(|r| r.dirty));
        assert_markers(&store, &[0, 1, 2]);
    }

    #[test]
    fn into_iterator_for_shared_ref_yields_rows_in_order() {
        let store = full_store(3);
        let markers: Vec<usize> = (&store).into_iter().map(marker_of).collect();
        assert_eq!(markers, vec![0, 1, 2]);
    }

    #[test]
    fn clone_copies_all_three_tables() {
        let store = full_store(3);
        let copy = store.clone();
        assert_markers(&copy, &[0, 1, 2]);
        assert_markers(&store, &[0, 1, 2]);
    }

    #[test]
    fn capacities_cover_the_stored_rows() {
        let store = full_store(5);
        assert!(store.capacity() >= 5);
        assert!(store.cache_capacity() >= 5);
    }

    #[test]
    fn mixed_mutation_sequence_keeps_lockstep() {
        let mut store = full_store(5);
        let _ = store.evict_front(2, |_, _| {});
        store.push(marked_row(40));
        store.push(marked_row(41));
        let _ = pop_clean(&mut store);
        let _ = store.evict_front(1, |_, _| {});
        store.push(marked_row(42));
        assert_lockstep(&store);
        let markers: Vec<usize> = store.iter().map(marker_of).collect();
        assert_eq!(markers, vec![3, 4, 40, 42]);
        // The two surviving original rows kept their own cache/block entries.
        assert_eq!(store.cache()[0].as_ref().map(|e| e.bytes.len()), Some(4));
        assert_eq!(store.cache()[1].as_ref().map(|e| e.bytes.len()), Some(5));
        assert!(store.cache()[2..].iter().all(Option::is_none));
        assert!(store.block_map()[2..].iter().all(Option::is_none));
    }

    // ── Logical row numbers ───────────────────────────────

    #[test]
    fn default_and_from_iter_stores_are_numbered_from_zero() {
        assert_eq!(RowStore::default().base(), RowNumber::ZERO);
        let store = full_store(3);
        assert_eq!(store.base(), RowNumber::ZERO);
        assert_eq!(store.next_number(), RowNumber::new(3));
    }

    #[test]
    fn from_rows_at_numbers_the_first_row_at_the_given_base() {
        let store = RowStore::from_rows_at(RowNumber::new(40), (0..3).map(marked_row));
        assert_eq!(store.base(), RowNumber::new(40));
        assert_eq!(store.next_number(), RowNumber::new(43));
        assert_eq!(store.number_of(2), RowNumber::new(42));
        assert_lockstep(&store);
    }

    #[test]
    fn number_of_and_index_of_are_inverse_within_the_stored_rows() {
        let store = RowStore::from_rows_at(RowNumber::new(10), (0..4).map(marked_row));
        for i in 0..4 {
            assert_eq!(store.index_of(store.number_of(i)), Some(i));
        }
    }

    #[test]
    fn index_of_rejects_numbers_outside_the_stored_rows() {
        let store = RowStore::from_rows_at(RowNumber::new(10), (0..4).map(marked_row));
        assert_eq!(store.index_of(RowNumber::new(9)), None, "below the base");
        assert_eq!(store.index_of(RowNumber::new(14)), None, "past the end");
        assert_eq!(store.index_of(RowNumber::ZERO), None);
        assert_eq!(
            store.index_of(RowNumber::ALTERNATE_BASE),
            None,
            "other namespace"
        );
    }

    #[test]
    fn number_of_past_the_end_is_the_next_number() {
        let store = full_store(3);
        assert_eq!(store.number_of(3), store.next_number());
    }

    #[test]
    fn evict_front_advances_the_base_and_keeps_surviving_numbers() {
        let mut store = full_store(6);
        let survivor = store.number_of(4);
        let _ = store.evict_front(2, |_, _| {});
        assert_eq!(store.base(), RowNumber::new(2));
        assert_eq!(store.index_of(survivor), Some(2));
        assert_eq!(marker_of(&store[2]), 4, "the number still names row 4");
        assert_eq!(store.index_of(RowNumber::new(1)), None, "evicted");
    }

    #[test]
    fn evict_front_advances_the_base_by_the_clamped_count_only() {
        let mut store = full_store(3);
        let _ = store.evict_front(10, |_, _| {});
        assert_eq!(store.base(), RowNumber::new(3));
        assert_eq!(store.next_number(), RowNumber::new(3));
        let _ = store.evict_front(0, |_, _| {});
        assert_eq!(store.base(), RowNumber::new(3));
    }

    #[test]
    fn numbers_are_not_reissued_after_front_eviction() {
        let mut store = full_store(4);
        let _ = store.evict_front(2, |_, _| {});
        store.push(marked_row(50));
        store.push(marked_row(51));
        // 4 rows existed (numbers 0..4); 2 evicted; 2 pushed: next numbers 4, 5.
        assert_eq!(store.number_of(2), RowNumber::new(4));
        assert_eq!(store.next_number(), RowNumber::new(6));
        assert_eq!(store.index_of(RowNumber::new(0)), None);
        assert_eq!(store.index_of(RowNumber::new(1)), None);
    }

    #[test]
    fn pop_reissues_only_the_trailing_rows_number() {
        let mut store = full_store(3);
        let _ = pop_clean(&mut store);
        assert_eq!(store.base(), RowNumber::ZERO, "pop never moves the base");
        assert_eq!(store.next_number(), RowNumber::new(2));
        store.push(marked_row(9));
        assert_eq!(
            store.number_of(2),
            RowNumber::new(2),
            "tail number re-issued"
        );
    }

    #[test]
    fn replace_all_numbers_the_new_rows_past_the_old_ones() {
        let mut store = full_store(4);
        let old_row = store.number_of(1);
        store.replace_all(vec![marked_row(10), marked_row(11)]);
        assert_eq!(
            store.base(),
            RowNumber::new(4),
            "numbered from old next_number"
        );
        assert_eq!(store.index_of(old_row), None, "old numbers do not alias");
        assert_eq!(store.index_of(RowNumber::new(5)), Some(1));
    }

    #[test]
    fn take_rows_advances_the_base_past_the_removed_rows() {
        let mut store = full_store(3);
        let _ = store.take_rows();
        assert_eq!(store.base(), RowNumber::new(3));
        assert!(store.is_empty());
        // A following replace_all keeps counting forward.
        store.replace_all(vec![marked_row(1)]);
        assert_eq!(store.base(), RowNumber::new(3));
        assert_eq!(store.number_of(0), RowNumber::new(3));
    }

    #[test]
    fn clear_all_advances_the_base_past_the_removed_rows() {
        let mut store = full_store(4);
        store.clear_all();
        assert_eq!(store.base(), RowNumber::new(4));
        assert_eq!(store.next_number(), RowNumber::new(4));
    }

    #[test]
    fn clone_preserves_the_base() {
        let mut store = full_store(5);
        let _ = store.evict_front(3, |_, _| {});
        assert_eq!(store.clone().base(), RowNumber::new(3));
    }

    // ── Moving head ───────────────────────────────────────

    /// A big enough store that its compaction threshold is the proportional
    /// one, not the fixed minimum.
    const BIG: usize = 400;

    /// Pop the bottom row after dropping its block reference, which `pop`
    /// requires to be `None` (nothing owns the live-row count of a block
    /// reference it discards).
    fn pop_clean(store: &mut RowStore) -> Option<Row> {
        if let Some(last) = store.block_map_mut().last_mut() {
            *last = None;
        }
        store.pop()
    }

    fn evict(store: &mut RowStore, n: usize) -> EvictionReport {
        store.evict_front(n, |_, _| {})
    }

    #[test]
    fn evict_front_leaves_dead_slots_and_moves_nothing() {
        let mut store = full_store(10);
        let _ = evict(&mut store, 3);
        assert_eq!(store.dead_slots(), 3);
        assert_eq!(store.len(), 7);
        assert_markers(&store, &[3, 4, 5, 6, 7, 8, 9]);
        // The physical tables still hold the dead prefix.
        assert_eq!(store.rows.len(), 10);
        assert_eq!(store.cache.len(), 10);
        assert_eq!(store.blocks.len(), 10);
    }

    #[test]
    fn evicted_payloads_are_dropped_immediately() {
        let mut store = full_store(6);
        let _ = evict(&mut store, 4);
        for dead in 0..4 {
            assert_eq!(store.rows[dead].max_width(), 0, "dead row {dead}");
            assert!(store.cache[dead].is_none(), "dead cache {dead}");
            assert!(store.blocks[dead].is_none(), "dead block ref {dead}");
        }
    }

    #[test]
    fn dead_slots_are_invisible_to_every_accessor() {
        let mut store = full_store(8);
        let _ = evict(&mut store, 5);
        assert_eq!(store.len(), 3);
        assert_eq!(store.as_slice().len(), 3);
        assert_eq!(store.iter().count(), 3);
        assert_eq!((&store).into_iter().count(), 3);
        assert_eq!((&mut store).into_iter().count(), 3);
        assert_eq!(store.cache().len(), 3);
        assert_eq!(store.cache_mut().len(), 3);
        assert_eq!(store.block_map().len(), 3);
        assert_eq!(store.block_map_mut().len(), 3);
        assert_eq!(marker_of(&store[0]), 5);
        assert_eq!(marker_of(store.last().unwrap()), 7);
        assert_eq!(store.first().map(marker_of), Some(5));
    }

    #[test]
    fn logical_length_is_exact_through_a_run_of_evict_and_push() {
        let mut store = full_store(BIG);
        for step in 0..3 * BIG {
            let _ = evict(&mut store, 1);
            store.push(marked_row(1000 + step));
            assert_eq!(store.len(), BIG, "step {step}");
            assert_lockstep(&store);
        }
    }

    #[test]
    fn small_stores_do_not_compact_below_the_minimum() {
        let mut store = full_store(MIN_COMPACT_DEAD_SLOTS + 10);
        let _ = evict(&mut store, MIN_COMPACT_DEAD_SLOTS - 1);
        assert_eq!(
            store.dead_slots(),
            MIN_COMPACT_DEAD_SLOTS - 1,
            "below the minimum nothing compacts"
        );
    }

    #[test]
    fn compaction_runs_exactly_when_the_dead_slots_reach_the_threshold() {
        // After evicting `k` rows one at a time, `k` slots are dead and
        // `BIG - k` are live, so compaction fires at the first `k` with
        // `k >= max((BIG - k) / divisor, minimum)`.
        let expected = (1..BIG)
            .find(|&k| k >= ((BIG - k) / COMPACT_LIVE_DIVISOR).max(MIN_COMPACT_DEAD_SLOTS))
            .unwrap();

        let mut store = full_store(BIG);
        for k in 1..expected {
            let _ = evict(&mut store, 1);
            assert_eq!(store.dead_slots(), k, "no compaction after {k} evictions");
        }
        let _ = evict(&mut store, 1);
        assert_eq!(
            store.dead_slots(),
            0,
            "compacted after {expected} evictions"
        );
        assert_eq!(store.rows.len(), store.len(), "tables are packed again");
        assert_eq!(store.len(), BIG - expected);
        assert_lockstep(&store);
    }

    #[test]
    fn compaction_threshold_is_half_the_live_rows_but_never_below_the_minimum() {
        let big = full_store(BIG);
        assert_eq!(big.compaction_threshold(), BIG / COMPACT_LIVE_DIVISOR);
        let small = full_store(10);
        assert_eq!(small.compaction_threshold(), MIN_COMPACT_DEAD_SLOTS);
    }

    #[test]
    fn numbers_and_indices_are_stable_across_compaction() {
        let mut store = full_store(BIG);
        let survivor_number = store.number_of(BIG - 1);
        let marker_before = marker_of(&store[BIG - 1]);

        // Evict enough, one batch, to force a compaction.
        let batch = store.compaction_threshold();
        let _ = evict(&mut store, batch);
        assert_eq!(store.dead_slots(), 0, "the batch compacted");

        assert_eq!(store.base(), RowNumber::new(u64::try_from(batch).unwrap()));
        let index = store.index_of(survivor_number).unwrap();
        assert_eq!(index, BIG - 1 - batch);
        assert_eq!(marker_of(&store[index]), marker_before);
        // The survivor's side tables moved with it.
        assert_eq!(
            store.cache()[index].as_ref().map(|e| e.bytes.len()),
            Some(marker_before + 1)
        );
        assert_eq!(
            ref_marker(store.block_map()[index]),
            Some(BlockId::new(u32::try_from(marker_before).unwrap()))
        );
    }

    #[test]
    fn numbers_stay_stable_over_many_compactions() {
        let mut store = full_store(BIG);
        let mut expected_base = 0u64;
        for step in 0..4 * BIG {
            let _ = evict(&mut store, 1);
            expected_base += 1;
            store.push(marked_row(BIG + step));
            assert_eq!(store.base(), RowNumber::new(expected_base), "step {step}");
            // The row at the top of the store is always the one numbered
            // `base`, whatever the physical layout is.
            assert_eq!(store.index_of(store.base()), Some(0));
            assert_eq!(
                marker_of(&store[0]),
                usize::try_from(expected_base).unwrap(),
                "step {step}"
            );
        }
    }

    #[test]
    fn evicting_everything_resets_the_dead_prefix() {
        let mut store = full_store(10);
        let _ = evict(&mut store, 4);
        let report = evict(&mut store, 100);
        assert_eq!(report.rows, 6);
        assert!(store.is_empty());
        assert_eq!(store.dead_slots(), 0);
        assert_eq!(store.rows.len(), 0, "an empty store holds no dead slots");
        assert_eq!(store.base(), RowNumber::new(10));
        // Reusable, and numbering continues.
        store.push(marked_row(1));
        assert_eq!(store.number_of(0), RowNumber::new(10));
        assert_lockstep(&store);
    }

    #[test]
    fn pop_never_reaches_into_the_dead_prefix() {
        let mut store = full_store(4);
        let _ = evict(&mut store, 3);
        assert_eq!(store.len(), 1);
        let popped = pop_clean(&mut store).unwrap();
        assert_eq!(marker_of(&popped), 3);
        assert!(store.is_empty());
        assert!(store.pop().is_none(), "a dead slot is never popped");
        assert_lockstep(&store);
    }

    #[test]
    fn push_after_evict_appends_after_the_live_rows() {
        let mut store = full_store(5);
        let _ = evict(&mut store, 2);
        store.push(marked_row(77));
        assert_eq!(store.len(), 4);
        assert_eq!(marker_of(&store[3]), 77);
        assert!(store.cache()[3].is_none());
        assert!(store.block_map()[3].is_none());
        assert_eq!(store.next_number(), RowNumber::new(6));
    }

    #[test]
    fn invalidate_addresses_live_indices_not_physical_ones() {
        let mut store = full_store(5);
        let _ = evict(&mut store, 2);
        store.invalidate(0);
        assert!(store.cache()[0].is_none());
        assert!(store.cache()[1].is_some());
        // Live index 2 is the last row; 3 is out of range and ignored (it is
        // not a dead slot.
        store.invalidate(2);
        store.invalidate(3);
        assert!(store.cache()[1].is_some());
        assert!(store.cache()[2].is_none());
        assert_eq!(store.cache().len(), 3);
    }

    #[test]
    fn split_mut_windows_are_live_and_disjoint_after_the_head_moves() {
        let mut store = full_store(8);
        let _ = evict(&mut store, 3);
        {
            let (rows, cache, blocks) = store.split_mut();
            assert_eq!((rows.len(), cache.len(), blocks.len()), (5, 5, 5));
            // All three are held mutably at once, over the live region.
            assert_eq!(marker_of(&rows[0]), 3);
            rows[0].dirty = false;
            cache[1] = None;
            blocks[2] = None;
        }
        assert!(!store[0].dirty);
        assert!(store.cache()[1].is_none());
        assert!(store.block_map()[2].is_none());
        // Neighbours are untouched.
        assert!(store.cache()[0].is_some());
        assert!(store.cache()[2].is_some());
        assert!(store.block_map()[1].is_some());
    }

    #[test]
    fn split_mut_sub_windows_work_over_a_moved_head() {
        let mut store = full_store(8);
        let _ = evict(&mut store, 2);
        for row in &mut store {
            row.dirty = false;
        }
        let (rows, cache, _) = store.split_mut();
        for (row, entry) in rows[1..3].iter_mut().zip(cache[1..3].iter_mut()) {
            row.dirty = true;
            *entry = None;
        }
        assert!(!store[0].dirty && store[1].dirty && store[2].dirty && !store[3].dirty);
        assert!(store.cache()[1].is_none() && store.cache()[2].is_none());
        assert!(store.cache()[0].is_some() && store.cache()[3].is_some());
    }

    #[test]
    fn replace_all_after_eviction_starts_a_fresh_packed_store() {
        let mut store = full_store(10);
        let _ = evict(&mut store, 4);
        store.replace_all(vec![marked_row(50), marked_row(51)]);
        assert_eq!(store.dead_slots(), 0);
        assert_eq!(store.len(), 2);
        assert_eq!(store.rows.len(), 2);
        assert_eq!(store.base(), RowNumber::new(10), "numbered from old next");
        assert_eq!(marker_of(&store[0]), 50);
        assert!(store.cache().iter().all(Option::is_none));
        assert_lockstep(&store);
    }

    #[test]
    fn take_rows_after_eviction_returns_only_the_live_rows() {
        let mut store = full_store(6);
        let _ = evict(&mut store, 2);
        let rows = store.take_rows();
        let markers: Vec<usize> = rows.iter().map(marker_of).collect();
        assert_eq!(markers, vec![2, 3, 4, 5], "no dead placeholder returned");
        assert!(store.is_empty());
        assert_eq!(store.dead_slots(), 0);
        assert_eq!(store.base(), RowNumber::new(6));
        assert_lockstep(&store);
    }

    #[test]
    fn from_iter_and_from_rows_at_start_without_dead_slots() {
        let store: RowStore = (0..5).map(marked_row).collect();
        assert_eq!(store.dead_slots(), 0);
        let store = RowStore::from_rows_at(RowNumber::new(9), (0..5).map(marked_row));
        assert_eq!(store.dead_slots(), 0);
        assert_eq!(store.rows.len(), 5);
    }

    #[test]
    fn clear_all_resets_the_dead_prefix() {
        let mut store = full_store(6);
        let _ = evict(&mut store, 2);
        store.clear_all();
        assert_eq!(store.dead_slots(), 0);
        assert_eq!(store.rows.len(), 0);
        assert_eq!(store.base(), RowNumber::new(6));
    }

    #[test]
    fn capacity_includes_the_dead_slots() {
        let mut store = full_store(10);
        let capacity = store.capacity();
        let cache_capacity = store.cache_capacity();
        let _ = evict(&mut store, 4);
        assert_eq!(store.capacity(), capacity, "eviction frees no allocation");
        assert_eq!(store.cache_capacity(), cache_capacity);
        assert!(store.capacity() >= store.len() + store.dead_slots());
    }

    #[test]
    fn clone_preserves_the_dead_prefix_and_the_live_view() {
        let mut store = full_store(6);
        let _ = evict(&mut store, 2);
        let copy = store.clone();
        assert_markers(&copy, &[2, 3, 4, 5]);
        assert_eq!(copy.base(), store.base());
        assert_eq!(copy.dead_slots(), store.dead_slots());
    }

    #[test]
    fn release_callback_receives_one_run_per_block() {
        let mut store = full_store(8);
        // Rows 0-2 reference block 7, rows 3-4 block 9, rows 5-7 none.
        for (i, r) in store.block_map_mut().iter_mut().enumerate() {
            *r = match i {
                0..=2 => Some(marked_ref(7)),
                3..=4 => Some(marked_ref(9)),
                _ => None,
            };
        }
        #[cfg(debug_assertions)]
        retally(&mut store);
        let mut releases: Vec<(BlockId, u32)> = Vec::new();
        let report = store.evict_front(6, |id, count| releases.push((id, count)));
        assert_eq!(report.rows, 6);
        assert_eq!(
            releases,
            vec![(BlockId::new(7), 3), (BlockId::new(9), 2)],
            "one release per run of consecutive rows of the same block"
        );
    }

    #[test]
    fn release_callback_covers_a_block_that_reappears_after_a_gap() {
        let mut store = full_store(6);
        for (i, r) in store.block_map_mut().iter_mut().enumerate() {
            *r = match i {
                0 | 2 => Some(marked_ref(1)),
                _ => None,
            };
        }
        #[cfg(debug_assertions)]
        retally(&mut store);
        let mut releases: Vec<(BlockId, u32)> = Vec::new();
        let _ = store.evict_front(4, |id, count| releases.push((id, count)));
        let total: u32 = releases.iter().map(|&(_, c)| c).sum();
        assert_eq!(total, 2, "every evicted reference is released exactly once");
        assert!(releases.iter().all(|&(id, _)| id == BlockId::new(1)));
    }

    #[test]
    fn release_callback_is_not_called_when_nothing_is_compressed() {
        let mut store: RowStore = (0..6).map(marked_row).collect();
        let mut calls = 0;
        let _ = store.evict_front(4, |_, _| calls += 1);
        assert_eq!(calls, 0);
    }

    #[test]
    fn surviving_references_are_not_released() {
        let mut store = full_store(6);
        let mut released: Vec<BlockId> = Vec::new();
        let _ = store.evict_front(2, |id, _| released.push(id));
        assert_eq!(released, vec![BlockId::new(0), BlockId::new(1)]);
        // Survivors 2..6 keep their references.
        assert!(store.block_map().iter().all(Option::is_some));
    }

    // ----------------------------------------------------------------
    // The spare cell vector
    // ----------------------------------------------------------------

    fn ascii_cell(ch: u8) -> Cell {
        use freminal_common::buffer_states::{
            cell_width::{CellWidth, WidthSource},
            format_tag::FormatTag,
            tchar::TChar,
        };
        Cell::new(
            TChar::Ascii(ch),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        )
    }

    /// A live row whose cell vector holds one cell and has at least
    /// `capacity` cells of room.
    fn row_with_capacity(capacity: usize) -> Row {
        use crate::row::{RowJoin, RowOrigin};
        let mut cells = Vec::with_capacity(capacity);
        cells.push(ascii_cell(b'x'));
        Row::from_cells(10, RowOrigin::HardBreak, RowJoin::NewLogicalLine, cells)
    }

    /// A store of `rows`, none with a cache entry or block reference.
    fn store_of(rows: Vec<Row>) -> RowStore {
        rows.into_iter().collect()
    }

    #[test]
    fn evicting_a_live_row_keeps_its_vector_as_the_spare() {
        let mut store = store_of(vec![row_with_capacity(100), marked_row(1)]);
        let _ = evict(&mut store, 1);

        let spare = store.take_spare();
        assert!(spare.is_empty(), "the spare holds capacity, never a cell");
        assert!(spare.capacity() >= 100, "got {}", spare.capacity());
    }

    #[test]
    fn taking_the_spare_leaves_it_empty_and_unallocated() {
        let mut store = store_of(vec![row_with_capacity(100), marked_row(1)]);
        let _ = evict(&mut store, 1);
        assert!(store.take_spare().capacity() >= 100);

        assert_eq!(store.spare_heap_bytes(), 0);
        assert_eq!(store.take_spare().capacity(), 0);
    }

    #[test]
    fn a_row_built_from_the_spare_keeps_the_evicted_rows_capacity() {
        use crate::row::{RowJoin, RowOrigin};
        let mut store = store_of(vec![row_with_capacity(100), marked_row(1)]);
        let _ = evict(&mut store, 1);

        let row = Row::from_cells(
            10,
            RowOrigin::HardBreak,
            RowJoin::NewLogicalLine,
            store.take_spare(),
        );
        assert_eq!(row.cells(), []);
        assert!(row.characters().capacity() >= 100);
        assert_eq!(store.spare_heap_bytes(), 0, "the spare is consumed");
    }

    #[test]
    fn a_row_above_the_cap_is_not_kept() {
        let mut store = store_of(vec![
            row_with_capacity(MAX_SPARE_CELL_CAPACITY + 1),
            marked_row(1),
        ]);
        let _ = evict(&mut store, 1);
        assert_eq!(store.spare_heap_bytes(), 0);
        assert_eq!(store.take_spare().capacity(), 0);
    }

    #[test]
    fn a_row_at_the_cap_is_kept() {
        let mut store = store_of(vec![
            row_with_capacity(MAX_SPARE_CELL_CAPACITY),
            marked_row(1),
        ]);
        let _ = evict(&mut store, 1);
        let spare = store.take_spare();
        assert!(spare.capacity() >= MAX_SPARE_CELL_CAPACITY);
    }

    #[test]
    fn the_spare_never_exceeds_the_cap() {
        // `Vec::with_capacity` may round up, so assert on what was kept
        // rather than on the request: whatever is kept is within the cap.
        for request in [1, 64, 511, 512, 513, 4096] {
            let mut store = store_of(vec![row_with_capacity(request), marked_row(1)]);
            let _ = evict(&mut store, 1);
            assert!(
                store.take_spare().capacity() <= MAX_SPARE_CELL_CAPACITY,
                "request {request}"
            );
        }
    }

    #[test]
    fn a_smaller_vector_does_not_replace_a_larger_spare() {
        let mut store = store_of(vec![
            row_with_capacity(200),
            row_with_capacity(50),
            marked_row(2),
        ]);
        let _ = evict(&mut store, 2);
        assert!(store.take_spare().capacity() >= 200);
    }

    #[test]
    fn a_larger_vector_replaces_a_smaller_spare() {
        let mut store = store_of(vec![
            row_with_capacity(50),
            row_with_capacity(200),
            marked_row(2),
        ]);
        let _ = evict(&mut store, 2);
        assert!(store.take_spare().capacity() >= 200);
    }

    #[test]
    fn evicted_cells_are_cleared_before_the_vector_is_kept() {
        let mut row = row_with_capacity(100);
        row.cells_mut_push(ascii_cell(b'y'));
        let mut store = store_of(vec![row, marked_row(1)]);
        let _ = evict(&mut store, 1);
        assert_eq!(store.take_spare().len(), 0);
    }

    #[test]
    fn a_compact_front_row_leaves_the_spare_as_it_was() {
        let mut compact = row_with_capacity(300);
        assert!(compact.compact());
        // Warm the memoized decompaction: it is a cache, never the spare.
        assert_eq!(compact.cells().len(), 1);
        let mut store = store_of(vec![row_with_capacity(100), compact, marked_row(2)]);
        let _ = evict(&mut store, 1);
        let kept = store.spare_heap_bytes();
        assert!(kept > 0);

        let _ = evict(&mut store, 1);
        assert_eq!(store.spare_heap_bytes(), kept);
    }

    #[test]
    fn a_block_evicted_front_row_leaves_the_spare_as_it_was() {
        let mut placeholder = row_with_capacity(300);
        assert!(placeholder.compact());
        placeholder.evict_to_block();
        let mut store = store_of(vec![row_with_capacity(100), placeholder, marked_row(2)]);
        store.block_map_mut()[1] = Some(marked_ref(7));
        #[cfg(debug_assertions)]
        retally(&mut store);
        let _ = evict(&mut store, 1);
        let kept = store.spare_heap_bytes();
        assert!(kept > 0);

        let mut released = 0;
        let _ = store.evict_front(1, |_, n| released += n);
        assert_eq!(released, 1, "the block reference is still released");
        assert_eq!(store.spare_heap_bytes(), kept);
    }

    #[test]
    fn the_spare_is_never_visible_as_a_row() {
        let mut store = store_of(vec![row_with_capacity(100), marked_row(1), marked_row(2)]);
        let _ = evict(&mut store, 1);
        assert!(store.spare_heap_bytes() > 0);

        assert_eq!(store.len(), 2);
        assert_eq!(store.as_slice().len(), 2);
        assert_eq!((&store).into_iter().count(), 2);
        assert_eq!(store.iter().count(), 2);
        assert_lockstep(&store);
        let markers: Vec<usize> = store.iter().map(marker_of).collect();
        assert_eq!(markers, vec![1, 2]);
    }

    #[test]
    fn spare_heap_bytes_counts_the_spare_capacity() {
        let mut store = store_of(vec![row_with_capacity(100), marked_row(1)]);
        assert_eq!(store.spare_heap_bytes(), 0);
        let _ = evict(&mut store, 1);
        assert!(store.spare_heap_bytes() >= 100 * core::mem::size_of::<Cell>());
    }

    /// A store that has just evicted a live row, so its spare holds capacity.
    fn store_with_a_spare() -> RowStore {
        let mut store = store_of(vec![row_with_capacity(100), marked_row(1), marked_row(2)]);
        let _ = evict(&mut store, 1);
        assert!(
            store.spare_heap_bytes() > 0,
            "the precondition: a non-empty spare"
        );
        store
    }

    #[test]
    fn clone_and_the_bulk_operations_leave_the_spare_empty() {
        let store = store_with_a_spare();
        let mut cloned = store.clone();
        assert_eq!(cloned.spare_heap_bytes(), 0);
        cloned.push(marked_row(9));
        assert_eq!(cloned.len(), store.len() + 1);
        assert!(
            store.spare_heap_bytes() > 0,
            "the clone leaves the original's spare alone"
        );

        // These two start from a store whose spare is occupied, so each fails
        // if it carries the spare over.
        let mut replaced = store_with_a_spare();
        replaced.replace_all(vec![marked_row(3)]);
        assert_eq!(replaced.spare_heap_bytes(), 0);
        let mut taken = store_with_a_spare();
        let _ = taken.take_rows();
        assert_eq!(taken.spare_heap_bytes(), 0);

        // Construction only: a store built from scratch has no spare to carry.
        assert_eq!(RowStore::default().spare_heap_bytes(), 0);
        assert_eq!(
            RowStore::from_rows_at(RowNumber::ZERO, vec![marked_row(1)]).spare_heap_bytes(),
            0
        );
    }

    #[test]
    fn the_spare_changes_no_row_number_or_side_table_entry() {
        let mut store = full_store(4);
        store.rows[0] = row_with_capacity(100);
        let base = store.base();
        let _ = evict(&mut store, 1);
        assert!(store.spare_heap_bytes() > 0);
        assert_eq!(store.base(), base.saturating_add(1));
        assert_markers(&store, &[1, 2, 3]);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "compressed-block reference")]
    fn pop_of_a_row_with_a_block_reference_trips_the_debug_assertion() {
        let mut store = full_store(2);
        let _ = store.pop();
    }
    // ── Middle insert and remove ──────────────────────────

    /// Each live row as `(row marker, cache entry length, block id)`.
    type Layout = Vec<(usize, Option<usize>, Option<BlockId>)>;

    fn layout(store: &RowStore) -> Layout {
        assert_lockstep(store);
        (0..store.len())
            .map(|i| {
                (
                    marker_of(&store[i]),
                    store.cache()[i].as_ref().map(|e| e.bytes.len()),
                    ref_marker(store.block_map()[i]),
                )
            })
            .collect()
    }

    /// What `full_store` gave the original row `m`.
    fn original(m: usize) -> (usize, Option<usize>, Option<BlockId>) {
        (
            m,
            Some(m + 1),
            Some(BlockId::new(u32::try_from(m).unwrap())),
        )
    }

    /// What an inserted row looks like: no cache entry, no block reference.
    const fn inserted(m: usize) -> (usize, Option<usize>, Option<BlockId>) {
        (m, None, None)
    }

    /// Drop the block references of live rows `range`, as a window row has
    /// none, and bring the tally in line.
    fn clear_refs(store: &mut RowStore, range: std::ops::Range<usize>) {
        for r in &mut store.block_map_mut()[range] {
            *r = None;
        }
        #[cfg(debug_assertions)]
        retally(store);
    }

    #[test]
    fn insert_rows_at_the_start_shifts_everything_down() {
        let mut store = full_store(3);
        store.insert_rows(0, [marked_row(100), marked_row(101)]);
        assert_eq!(
            layout(&store),
            vec![
                inserted(100),
                inserted(101),
                original(0),
                original(1),
                original(2)
            ]
        );
        assert_eq!(store.next_number(), RowNumber::new(5));
        assert_eq!(store.index_of(RowNumber::new(2)), Some(2));
    }

    #[test]
    fn insert_rows_in_the_middle_moves_the_side_tables_with_their_rows() {
        let mut store = full_store(4);
        store.insert_rows(2, [marked_row(100)]);
        assert_eq!(
            layout(&store),
            vec![
                original(0),
                original(1),
                inserted(100),
                original(2),
                original(3)
            ]
        );
        assert_eq!(store.number_of(2), RowNumber::new(2));
        assert_eq!(store.index_of(RowNumber::new(4)), Some(4));
        assert_eq!(store.next_number(), RowNumber::new(5));
    }

    #[test]
    fn insert_rows_at_the_end_appends() {
        let mut store = full_store(2);
        store.insert_rows(2, [marked_row(100), marked_row(101)]);
        assert_eq!(
            layout(&store),
            vec![original(0), original(1), inserted(100), inserted(101)]
        );
        assert_eq!(store.next_number(), RowNumber::new(4));
    }

    #[test]
    fn insert_rows_of_nothing_changes_nothing() {
        let mut store = full_store(3);
        store.insert_rows(1, std::iter::empty());
        assert_eq!(layout(&store), vec![original(0), original(1), original(2)]);
    }

    #[test]
    fn insert_rows_into_an_empty_store() {
        let mut store = RowStore::default();
        store.insert_rows(0, [marked_row(7)]);
        assert_eq!(layout(&store), vec![inserted(7)]);
    }

    #[test]
    fn insert_rows_is_live_relative_after_the_head_moves() {
        let mut store = full_store(6);
        let _ = evict(&mut store, 2);
        store.insert_rows(1, [marked_row(100)]);
        assert_eq!(
            layout(&store),
            vec![
                original(2),
                inserted(100),
                original(3),
                original(4),
                original(5)
            ]
        );
        assert_eq!(store.dead_slots(), 2, "head is untouched");
        assert_eq!(store.base(), RowNumber::new(2), "base is untouched");
        assert_eq!(store.index_of(RowNumber::new(3)), Some(1));
        assert_eq!(store.index_of(RowNumber::new(4)), Some(2));
        assert_eq!(store.next_number(), RowNumber::new(7));
        // The dead prefix is still dead.
        assert_eq!(store.rows[1].max_width(), 0);
        assert!(store.cache[1].is_none() && store.blocks[1].is_none());
    }

    #[test]
    fn insert_rows_leaves_the_spare_alone() {
        let mut store = store_with_a_spare();
        let kept = store.spare_heap_bytes();
        store.insert_rows(0, [marked_row(100)]);
        assert_eq!(store.spare_heap_bytes(), kept);
    }

    #[test]
    fn remove_rows_at_the_start() {
        let mut store = full_store(5);
        clear_refs(&mut store, 0..2);
        store.remove_rows(0, 2, |_, _| {});
        assert_eq!(layout(&store), vec![original(2), original(3), original(4)]);
        assert_eq!(store.base(), RowNumber::ZERO);
        assert_eq!(
            store.index_of(RowNumber::new(2)),
            Some(2),
            "number 2 now names the row that was at index 4"
        );
        assert_eq!(store.index_of(RowNumber::new(3)), None, "past the end");
        assert_eq!(store.next_number(), RowNumber::new(3));
    }

    #[test]
    fn remove_rows_in_the_middle_moves_the_side_tables_with_their_rows() {
        let mut store = full_store(6);
        clear_refs(&mut store, 2..4);
        store.remove_rows(2, 2, |_, _| {});
        assert_eq!(
            layout(&store),
            vec![original(0), original(1), original(4), original(5)]
        );
        assert_eq!(store.number_of(2), RowNumber::new(2));
        assert_eq!(store.next_number(), RowNumber::new(4));
        assert_eq!(store.index_of(RowNumber::new(3)), Some(3));
    }

    #[test]
    fn remove_rows_at_the_end_reissues_the_numbers() {
        let mut store = full_store(4);
        clear_refs(&mut store, 2..4);
        store.remove_rows(2, 2, |_, _| {});
        assert_eq!(layout(&store), vec![original(0), original(1)]);
        assert_eq!(store.next_number(), RowNumber::new(2));
        store.push(marked_row(9));
        assert_eq!(store.number_of(2), RowNumber::new(2), "numbers re-issued");
    }

    #[test]
    fn remove_rows_clamps_a_count_past_the_end() {
        let mut store = full_store(4);
        clear_refs(&mut store, 1..4);
        store.remove_rows(1, 100, |_, _| {});
        assert_eq!(layout(&store), vec![original(0)]);
        store.remove_rows(usize::MAX, usize::MAX, |_, _| {});
        store.remove_rows(5, 1, |_, _| {});
        assert_eq!(layout(&store), vec![original(0)], "past the end is a no-op");
    }

    #[test]
    fn remove_rows_of_zero_is_a_no_op() {
        let mut store = full_store(3);
        store.remove_rows(1, 0, |_, _| {});
        assert_eq!(layout(&store), vec![original(0), original(1), original(2)]);
    }

    #[test]
    fn remove_rows_is_live_relative_after_the_head_moves() {
        let mut store = full_store(8);
        let _ = evict(&mut store, 3);
        clear_refs(&mut store, 1..3);
        store.remove_rows(1, 2, |_, _| {});
        assert_eq!(layout(&store), vec![original(3), original(6), original(7)]);
        assert_eq!(store.dead_slots(), 3, "head is untouched");
        assert_eq!(store.base(), RowNumber::new(3), "base is untouched");
        assert_eq!(store.index_of(RowNumber::new(5)), Some(2));
        assert_eq!(store.index_of(RowNumber::new(6)), None, "past the end");
        assert_eq!(store.next_number(), RowNumber::new(6));
        // The dead prefix is still dead.
        assert!(store.rows[..3].iter().all(|r| r.max_width() == 0));
    }

    #[test]
    fn remove_rows_of_everything_leaves_an_empty_consistent_store() {
        let mut store = full_store(5);
        let _ = evict(&mut store, 2);
        clear_refs(&mut store, 0..3);
        store.remove_rows(0, 3, |_, _| {});
        assert!(store.is_empty());
        assert_lockstep(&store);
        assert_eq!(store.dead_slots(), 0, "the all-dead tables were discarded");
        assert_eq!(store.rows.len(), 0);
        assert_eq!(store.cache.len(), 0);
        assert_eq!(store.blocks.len(), 0);
        assert_eq!(store.base(), RowNumber::new(2));
        // Still usable.
        store.push(marked_row(1));
        assert_eq!(store.len(), 1);
        assert_lockstep(&store);
    }

    #[test]
    fn insert_then_remove_round_trips() {
        let mut store = full_store(4);
        store.insert_rows(1, [marked_row(100), marked_row(101)]);
        store.remove_rows(1, 2, |_, _| {});
        assert_eq!(
            layout(&store),
            (0..4).map(original).collect::<Layout>(),
            "the original rows and their entries are back"
        );
        assert_eq!(store.next_number(), RowNumber::new(4));
    }

    #[test]
    fn remove_rows_releases_the_block_references_of_the_rows_it_removes() {
        let mut store = full_store(6);
        // Rows 1-2 reference block 7, row 3 block 9, row 4 block 7 again.
        for (i, r) in store.block_map_mut().iter_mut().enumerate() {
            *r = match i {
                1 | 2 | 4 => Some(marked_ref(7)),
                3 => Some(marked_ref(9)),
                _ => None,
            };
        }
        #[cfg(debug_assertions)]
        retally(&mut store);
        let mut releases: Vec<(BlockId, u32)> = Vec::new();
        store.remove_rows(1, 4, |id, count| releases.push((id, count)));
        assert_eq!(
            releases,
            vec![
                (BlockId::new(7), 2),
                (BlockId::new(9), 1),
                (BlockId::new(7), 1)
            ],
            "one release per run of consecutive rows of the same block"
        );
        assert_lockstep(&store);
        assert_eq!(store.len(), 2);
        assert!(store.block_map().iter().all(Option::is_none));
        // The tally followed the removals, so the next structural change does
        // not trip over a count the removal left behind.
        #[cfg(debug_assertions)]
        assert_eq!(store.block_tally(), BlockTally { refs: 0, live: 0 });
    }

    #[test]
    fn remove_rows_does_not_call_the_release_for_rows_without_a_reference() {
        let mut store = full_store(4);
        clear_refs(&mut store, 0..4);
        let mut calls = 0;
        store.remove_rows(1, 2, |_, _| calls += 1);
        assert_eq!(calls, 0);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "past the end")]
    fn insert_rows_past_the_end_trips_the_debug_assertion() {
        let mut store = full_store(2);
        store.insert_rows(3, [marked_row(1)]);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "more block references removed than are tallied")]
    fn removing_more_block_references_than_are_tallied_trips_the_debug_assertion() {
        let mut tally = BlockTally { refs: 2, live: 2 };
        tally.sub_refs(3);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "more live rows released than are tallied")]
    fn releasing_more_live_rows_than_are_tallied_trips_the_debug_assertion() {
        let mut tally = BlockTally { refs: 2, live: 2 };
        tally.sub_live(3);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "more block references removed than are tallied")]
    fn evicting_a_reference_the_tally_never_counted_trips_the_debug_assertion() {
        let mut store: RowStore = (0..3).map(marked_row).collect();
        store.block_map_mut()[0] = Some(marked_ref(1));

        let _ = store.evict_front(1, |_, _| {});
    }
}
