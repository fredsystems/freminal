// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The per-pane table of grapheme clusters too long to store inline in a cell.
//!
//! A [`TChar`](crate::buffer_states::tchar::TChar) holds a grapheme of up to
//! [`TCHAR_MAX_UTF8_LEN`](crate::buffer_states::tchar::TCHAR_MAX_UTF8_LEN) bytes inline. A
//! longer cluster is stored once in a [`ClusterTable`](crate::buffer_states::cluster_table::ClusterTable) and the cell holds a
//! small copyable [`ClusterId`](crate::buffer_states::tchar::ClusterId) naming the entry, which keeps `TChar` `Copy`
//! and 16 bytes.
//!
//! The table is deduplicated: interning the same text twice yields the same
//! id, so two `Cluster` cells are equal exactly when their text is equal.
//!
//! # Reclaiming entries
//!
//! The table does not only grow. Its owner can sweep it: it marks the slot of
//! every id a holder still uses in a [`ClusterMarks`](crate::buffer_states::cluster_table::ClusterMarks) and calls
//! [`ClusterTable::reclaim`](crate::buffer_states::cluster_table::ClusterTable::reclaim),
//! which frees every entry whose slot nobody marked and returns the bytes to
//! the budget the entry was counted against. Marks are per slot, not per id, so
//! a holder of an older id of a slot keeps its current entry alive until a
//! later sweep. A freed storage slot is reused by a later entry,
//! but an id is never reissued:
//!
//! - an id carries the slot's *generation*, which is bumped when the slot is
//!   freed, so the raw value of a reused slot's id differs from every id the
//!   slot issued before. A cache that compares raw ids over time never mistakes
//!   new text for old;
//! - a slot whose generation is used up is retired and never reused again;
//! - an id from before the free resolves to nothing (U+FFFD in a cell), never
//!   to whatever text now sits in the slot;
//! - a [`ClusterTableView`](crate::buffer_states::cluster_table::ClusterTableView) resolves exactly the ids that were live when it was
//!   taken, whatever the table does afterwards.
//!
//! [`ClusterTable::reclaim_due`](crate::buffer_states::cluster_table::ClusterTable::reclaim_due) says when a sweep is worth its cost; it is
//! constant time and is updated only when entries are interned or refused,
//! never per cell.
//!
//! # Sharing with the GUI
//!
//! The slots live in an `Arc<Vec<ClusterSlot>>`. [`ClusterTable::view`](crate::buffer_states::cluster_table::ClusterTable::view) clones
//! that `Arc` into a read-only [`ClusterTableView`](crate::buffer_states::cluster_table::ClusterTableView), which is what a snapshot
//! carries to the GUI thread. Interning a new entry or freeing one goes through
//! [`Arc::make_mut`](std::sync::Arc::make_mut), so while a view is outstanding the first change copies
//! the vector of slots (the text is shared `Arc<str>`, never copied) and leaves
//! the view untouched. A reclaim that frees nothing does not copy.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use super::tchar::{CLUSTER_MAX_GENERATION, CLUSTER_SLOT_COUNT, ClusterId};
use super::unicode_cells;

/// Longest cluster, in bytes, that [`ClusterTable::intern`] accepts.
pub const MAX_CLUSTER_BYTES: usize = 256;

/// Total bytes of cluster text one [`ClusterTable`] holds before it refuses
/// further entries (1 MiB).
pub const MAX_CLUSTER_TABLE_BYTES: usize = 1 << 20;

/// Longest text, in bytes, that [`ClusterTable::intern_multicell`] accepts: the
/// most text one text sizing sequence carries.
pub const MAX_MULTICELL_TEXT_BYTES: usize = 4096;

/// Total bytes of multicell text one [`ClusterTable`] holds before it refuses
/// further multicell entries (256 KiB).
///
/// Counted apart from [`MAX_CLUSTER_TABLE_BYTES`]. At 4096 bytes an entry, the
/// shared 1 MiB would be full after 256 distinct multicell texts and refuse
/// every ordinary cluster after that; a separate budget lets a program that
/// floods text sizing sequences use up only its own.
pub const MAX_MULTICELL_TABLE_BYTES: usize = 256 * 1024;

/// Most entries one [`ClusterTable`] holds before it refuses further ones
/// (65,536).
///
/// The count is shared by ordinary and multicell entries.
///
/// The text cap alone allows 1 MiB / 15 bytes, about 69,900, entries, because
/// the shortest cluster that reaches the table is 15 bytes (anything shorter is
/// stored inline in the cell). Every entry also costs an `Arc<str>`, a slot in
/// the slot vector and a map slot, so this bounds that per-entry overhead
/// independently of the text size. A power of two just under the text cap's
/// worst case, it binds only for clusters of 15 or 16 bytes; longer clusters
/// reach the text cap first.
pub const MAX_CLUSTER_TABLE_ENTRIES: usize = 1 << 16;

// A `ClusterId` holds a slot index in 16 bits; every slot the table can create
// must be addressable.
const _: () = assert!(MAX_CLUSTER_TABLE_ENTRIES <= CLUSTER_SLOT_COUNT);

/// A sweep is due by pressure once the table holds at least
/// `1 / RECLAIM_PRESSURE_DIVISOR` of any of its caps (entries, cluster bytes or
/// block-text bytes): half.
pub const RECLAIM_PRESSURE_DIVISOR: usize = 2;

/// The growth a sweep needs to be due by pressure: a sixteenth of a cap.
///
/// A sweep is due by pressure only once at least `1 / RECLAIM_GROWTH_DIVISOR`
/// of a cap has been interned since the last sweep, counted against the same
/// cap that is half used. Without it a table that
/// stays above half full, with every entry in use, would sweep again and again
/// to free nothing.
pub const RECLAIM_GROWTH_DIVISOR: usize = 16;

/// The input a sweep triggered by refusals alone waits for: a sixteenth of the
/// work the previous sweep did.
///
/// A sweep of that kind is held back until at least
/// `1 / RECLAIM_WORK_DIVISOR` as many input bytes have been read as the
/// previous sweep did units of work ([`ReclaimOutcome::work`]). A sweep walks
/// every stored cell, so without this a stream of a few KB per call could make
/// each call pay a walk of the whole scrollback. With it the work done by
/// backstop sweeps totals at most this many units per input byte, plus one
/// sweep.
pub const RECLAIM_WORK_DIVISOR: usize = 16;

/// Number of 64-bit words in a [`ClusterMarks`]: one bit per possible slot.
const MARK_WORDS: usize = MAX_CLUSTER_TABLE_ENTRIES.div_ceil(64);

/// Resolves a [`ClusterId`] to its text.
///
/// Implemented by the writable [`ClusterTable`] (buffer side) and the read-only
/// [`ClusterTableView`] (GUI side), so text-resolution code does not care which
/// one it was handed.
pub trait ClusterLookup {
    /// The text of `id`, or `None` when the id does not name a live entry.
    fn cluster_str(&self, id: ClusterId) -> Option<&str>;
}

impl<T: ClusterLookup + ?Sized> ClusterLookup for &T {
    fn cluster_str(&self, id: ClusterId) -> Option<&str> {
        (**self).cluster_str(id)
    }
}

/// Which byte budget an entry is counted against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterBudget {
    /// Interned through [`ClusterTable::intern`]: counted against
    /// [`MAX_CLUSTER_TABLE_BYTES`].
    Cluster,
    /// Interned through [`ClusterTable::intern_multicell`]: counted against
    /// [`MAX_MULTICELL_TABLE_BYTES`].
    BlockText,
}

/// Why [`ClusterTable::try_intern_multicell`] refused a block's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MulticellRefusal {
    /// The text itself cannot be a block's: it is empty or longer than
    /// [`MAX_MULTICELL_TEXT_BYTES`].
    Text,
    /// The text is acceptable but the table has no room for it now.
    Room,
}

/// What a storage slot holds.
#[derive(Debug, Clone)]
enum SlotState {
    /// Holds an entry.
    Occupied {
        text: Arc<str>,
        budget: ClusterBudget,
    },
    /// Empty and queued for reuse.
    Free,
    /// Empty and never to be used again: its generation is used up.
    Retired,
}

/// One storage slot of the table.
#[derive(Debug, Clone)]
struct ClusterSlot {
    /// Bumped each time the slot is freed. Held as `u32` because that is what
    /// [`ClusterId`] packs and compares; it never exceeds the table's
    /// generation ceiling.
    generation: u32,
    state: SlotState,
}

/// The text of `id` in `slots`, when the slot is occupied and the id was issued
/// for its current generation.
fn resolve(slots: &[ClusterSlot], id: ClusterId) -> Option<&str> {
    let slot = slots.get(id.index())?;
    match &slot.state {
        SlotState::Occupied { text, .. } if slot.generation == id.generation() => {
            Some(text.as_ref())
        }
        _ => None,
    }
}

/// The slots a holder still uses, for [`ClusterTable::reclaim`].
///
/// A bitset with one bit per possible slot, reusable across sweeps with
/// [`ClusterMarks::clear`]. Marking is by slot index: a holder that still
/// carries an id of an older generation keeps the slot alive. That is
/// conservative and harmless: the slot is merely freed a sweep later.
#[derive(Debug, Clone)]
pub struct ClusterMarks {
    words: Box<[u64]>,
}

impl ClusterMarks {
    /// A set with nothing marked.
    #[must_use]
    pub fn new() -> Self {
        Self {
            words: vec![0u64; MARK_WORDS].into_boxed_slice(),
        }
    }

    /// Unmark everything.
    pub fn clear(&mut self) {
        self.words.fill(0);
    }

    /// Mark the slot `id` names. An id whose index is out of range is ignored.
    pub fn mark(&mut self, id: ClusterId) {
        let index = id.index();
        if let Some(word) = self.words.get_mut(index / 64) {
            *word |= 1u64 << (index % 64);
        }
    }

    /// `true` when the slot at `index` is marked.
    #[must_use]
    pub fn is_marked_index(&self, index: usize) -> bool {
        self.words
            .get(index / 64)
            .is_some_and(|word| word & (1u64 << (index % 64)) != 0)
    }
}

impl Default for ClusterMarks {
    fn default() -> Self {
        Self::new()
    }
}

/// What one [`ClusterTable::reclaim`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReclaimOutcome {
    /// Entries freed, including those whose slot was retired.
    pub freed: usize,
    /// Of the freed entries, those whose slot ran out of generations and will
    /// never be reused.
    pub retired: usize,
    /// Units of work the sweep did: one for each stored cell of every row it
    /// marked (a row with none counts 1), each id recorded by a compressed
    /// block (a block with none counts 1), each slot of the table for every
    /// pass over the slots, and each word of the marks set it cleared.
    /// [`ClusterTable::reclaim`] counts the slots and the marks words; the
    /// buffer, which walks rows and blocks, adds those.
    pub work: usize,
}

/// Whether a sweep is worth doing now, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReclaimDue {
    /// No sweep needed.
    NotDue,
    /// The table is at least half full of some cap and has grown by a sixteenth
    /// of it since the last sweep.
    Pressure,
    /// The table refused entries since the last sweep, as many times as the
    /// current backoff allows.
    Refusal,
    /// The table refused at least one entry since the last sweep, but fewer
    /// than the current backoff allows. A caller that is idle may sweep anyway
    /// (a sweep then costs nothing a busy caller would miss); a caller that is
    /// in the middle of a flood should not.
    RefusedBelowThreshold,
}

/// Counters behind [`ClusterTable::reclaim_due`]. All reset by a sweep,
/// except `refusal_threshold`, which a sweep adjusts.
#[derive(Debug, Clone)]
struct ReclaimPressure {
    /// Entries interned since the last sweep.
    entries: usize,
    /// Cluster bytes interned since the last sweep.
    cluster_bytes: usize,
    /// Block-text bytes interned since the last sweep.
    block_bytes: usize,
    /// Budget or entry-cap refusals since the last sweep.
    refusals: usize,
    /// Of `refusals`, those because no slot was free and the entry cap was
    /// reached. A refusal can count against the entry cap and a byte budget
    /// at once.
    refused_entries: usize,
    /// Of `refusals`, those because the cluster byte budget had no room.
    refused_cluster_bytes: usize,
    /// Of `refusals`, those because the block-text byte budget had no room.
    refused_block_bytes: usize,
    /// Refusals that make an end-of-output sweep due. A sweep that frees at
    /// least `1 / RECLAIM_GROWTH_DIVISOR` of the capacity of a budget that was
    /// refusing resets it to 1; any other sweep doubles it (up to
    /// [`MAX_CLUSTER_TABLE_ENTRIES`]), so a table full of text still in use,
    /// or a stream that makes each sweep free one entry, is not swept on
    /// every refusal. A sweep with no refusal since the previous one (a
    /// pressure sweep) resets it when it freed anything and doubles it when
    /// it freed nothing.
    refusal_threshold: usize,
}

impl Default for ReclaimPressure {
    fn default() -> Self {
        Self {
            entries: 0,
            cluster_bytes: 0,
            block_bytes: 0,
            refusals: 0,
            refused_entries: 0,
            refused_cluster_bytes: 0,
            refused_block_bytes: 0,
            refusal_threshold: 1,
        }
    }
}

/// The deduplicated store of long grapheme clusters.
///
/// See the [module documentation](self) for the ownership, sharing and
/// reclaiming model.
#[derive(Debug, Clone)]
pub struct ClusterTable {
    /// Text to id, so interning an existing cluster finds it. Holds live
    /// entries only.
    ids: HashMap<Arc<str>, ClusterId>,
    /// The slots, indexed by [`ClusterId::index`].
    slots: Arc<Vec<ClusterSlot>>,
    /// Indices of free slots, oldest first, so reuse is spread across slots.
    free: VecDeque<u32>,
    /// Number of occupied slots.
    occupied: usize,
    /// Sum of the byte lengths of every live entry counted against
    /// [`ClusterBudget::Cluster`].
    bytes: usize,
    /// Sum of the byte lengths of every live entry counted against
    /// [`ClusterBudget::BlockText`].
    multicell_bytes: usize,
    /// A slot whose generation would pass this when freed is retired.
    generation_ceiling: u32,
    pressure: ReclaimPressure,
    /// Sweeps run so far, for tests that bound how often a stream can force
    /// one. Not compiled into production builds.
    #[cfg(any(test, feature = "test-utils"))]
    sweeps: usize,
}

impl Default for ClusterTable {
    fn default() -> Self {
        Self {
            ids: HashMap::new(),
            slots: Arc::new(Vec::new()),
            free: VecDeque::new(),
            occupied: 0,
            bytes: 0,
            multicell_bytes: 0,
            generation_ceiling: CLUSTER_MAX_GENERATION,
            pressure: ReclaimPressure::default(),
            #[cfg(any(test, feature = "test-utils"))]
            sweeps: 0,
        }
    }
}

impl ClusterTable {
    /// An empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty table whose slots retire after `ceiling` generations, so tests
    /// can reach retirement without thousands of cycles.
    #[cfg(test)]
    fn with_generation_ceiling(ceiling: u32) -> Self {
        Self {
            generation_ceiling: ceiling.min(CLUSTER_MAX_GENERATION),
            ..Self::default()
        }
    }

    /// Intern `text` and return its id.
    ///
    /// Returns the existing id when `text` is already present (even when the
    /// table is otherwise full). Returns `None`, leaving the table unchanged,
    /// when `text` is longer than [`MAX_CLUSTER_BYTES`], when adding it would
    /// take the table past [`MAX_CLUSTER_TABLE_BYTES`], or when no slot is
    /// free and the table already holds [`MAX_CLUSTER_TABLE_ENTRIES`] slots.
    /// The caller substitutes U+FFFD in that case. A text that was freed by a
    /// sweep and is interned again gets a new id.
    pub fn intern(&mut self, text: &str) -> Option<ClusterId> {
        if let Some(id) = self.ids.get(text) {
            return Some(*id);
        }
        if text.len() > MAX_CLUSTER_BYTES {
            return None;
        }
        self.admit(text, ClusterBudget::Cluster)
    }

    /// Intern the text of a text sizing block and return its id.
    ///
    /// The text is not a grapheme cluster: it is up to
    /// [`MAX_MULTICELL_TEXT_BYTES`] of text that one block carries. It has its
    /// own byte budget, [`MAX_MULTICELL_TABLE_BYTES`], so it cannot use up the
    /// room [`ClusterTable::intern`] has; the entry count is shared.
    ///
    /// Returns the existing id when `text` is already present, whichever call
    /// interned it. Returns `None`, leaving the table unchanged, when `text` is
    /// empty or longer than [`MAX_MULTICELL_TEXT_BYTES`], when adding it would
    /// take the multicell text past [`MAX_MULTICELL_TABLE_BYTES`], or when the
    /// entry count would no longer fit.
    ///
    /// Entries no holder uses any more are reclaimed by the owner's sweep
    /// ([`ClusterTable::reclaim`]), so the budget is exhausted only by text
    /// that is still in use. A program that redraws a long block with
    /// ever-changing text, such as a clock with an explicit width updating
    /// every second, therefore does not run the budget out: the superseded
    /// texts are freed. Only when more than the budget's worth of distinct
    /// block text is on screen or in scrollback at once is a new block text
    /// longer than an inline cluster refused, and the block is then drawn with
    /// U+FFFD as its text (see `TChar::from_block_text`).
    ///
    /// [`ClusterTable::try_intern_multicell`] says why a text was refused.
    pub fn intern_multicell(&mut self, text: &str) -> Option<ClusterId> {
        self.try_intern_multicell(text).ok()
    }

    /// As [`ClusterTable::intern_multicell`], saying why `text` was refused.
    ///
    /// # Errors
    /// [`MulticellRefusal::Text`] when `text` is empty or longer than
    /// [`MAX_MULTICELL_TEXT_BYTES`]: no amount of room would help.
    /// [`MulticellRefusal::Room`] when the multicell byte budget or the entry
    /// count has no room for it: a sweep, or text leaving the screen and the
    /// scrollback, would make room. A room refusal is the one the pressure
    /// counters record.
    pub fn try_intern_multicell(&mut self, text: &str) -> Result<ClusterId, MulticellRefusal> {
        if let Some(id) = self.ids.get(text) {
            return Ok(*id);
        }
        if text.is_empty() || text.len() > MAX_MULTICELL_TEXT_BYTES {
            return Err(MulticellRefusal::Text);
        }
        self.admit(text, ClusterBudget::BlockText)
            .ok_or(MulticellRefusal::Room)
    }

    /// Apply the budget and entry caps to a text that is not yet present and
    /// whose length is acceptable, then store it. A refusal here is one a
    /// sweep could fix and is counted toward [`ClusterTable::reclaim_due`].
    fn admit(&mut self, text: &str, budget: ClusterBudget) -> Option<ClusterId> {
        let (used, cap) = match budget {
            ClusterBudget::Cluster => (self.bytes, MAX_CLUSTER_TABLE_BYTES),
            ClusterBudget::BlockText => (self.multicell_bytes, MAX_MULTICELL_TABLE_BYTES),
        };
        let fits_bytes = used
            .checked_add(text.len())
            .is_some_and(|total| total <= cap);
        let has_slot = !self.free.is_empty() || self.slots.len() < MAX_CLUSTER_TABLE_ENTRIES;
        if !fits_bytes || !has_slot {
            let pressure = &mut self.pressure;
            pressure.refusals = pressure.refusals.saturating_add(1);
            if !has_slot {
                pressure.refused_entries = pressure.refused_entries.saturating_add(1);
            }
            if !fits_bytes {
                let counter = match budget {
                    ClusterBudget::Cluster => &mut pressure.refused_cluster_bytes,
                    ClusterBudget::BlockText => &mut pressure.refused_block_bytes,
                };
                *counter = counter.saturating_add(1);
            }
            return None;
        }
        self.place(text, budget)
    }

    /// Store `text` in the oldest free slot, or a new one, and return its id.
    /// Does no cap check; the caller has applied them. Changes nothing when it
    /// returns `None`.
    fn place(&mut self, text: &str, budget: ClusterBudget) -> Option<ClusterId> {
        let width = unicode_cells::natural_width(text);
        let reused = self.free.front().copied();
        let (index, generation) = match reused {
            Some(index) => {
                let slot = self.slots.get(usize::try_from(index).ok()?)?;
                (index, slot.generation)
            }
            None => (u32::try_from(self.slots.len()).ok()?, 0),
        };
        let id = ClusterId::new(index, generation, width)?;

        let entry: Arc<str> = Arc::from(text);
        let state = SlotState::Occupied {
            text: Arc::clone(&entry),
            budget,
        };
        let slots = Arc::make_mut(&mut self.slots);
        if reused.is_some() {
            self.free.pop_front();
            if let Some(slot) = slots.get_mut(id.index()) {
                slot.state = state;
            }
        } else {
            slots.push(ClusterSlot { generation, state });
        }
        self.ids.insert(entry, id);
        self.occupied += 1;
        self.pressure.entries = self.pressure.entries.saturating_add(1);
        match budget {
            ClusterBudget::Cluster => {
                self.bytes += text.len();
                self.pressure.cluster_bytes =
                    self.pressure.cluster_bytes.saturating_add(text.len());
            }
            ClusterBudget::BlockText => {
                self.multicell_bytes += text.len();
                self.pressure.block_bytes = self.pressure.block_bytes.saturating_add(text.len());
            }
        }
        Some(id)
    }

    /// The text of `id`, or `None` when the id does not name a live entry:
    /// its slot is empty, or holds an entry of another generation.
    #[must_use]
    pub fn get(&self, id: ClusterId) -> Option<&str> {
        resolve(&self.slots, id)
    }

    /// A read-only handle that resolves every id live now.
    ///
    /// Cheap: it clones at most one `Arc` (none for a table that never held an
    /// entry). The view is unaffected by later interning and by later sweeps.
    #[must_use]
    pub fn view(&self) -> ClusterTableView {
        // A table that has never interned anything has nothing to resolve, so
        // its view holds no handle at all. Most terminals never see a cluster
        // long enough to need the table, and this keeps a snapshot from paying
        // an atomic reference-count increment (and the matching decrement on
        // drop) for a view that can never resolve an id.
        if self.slots.is_empty() {
            return ClusterTableView(None);
        }
        ClusterTableView(Some(Arc::clone(&self.slots)))
    }

    /// Number of live entries.
    #[must_use]
    pub const fn len(&self) -> usize {
        self.occupied
    }

    /// Number of storage slots, including free and retired ones.
    #[must_use]
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// `true` when the table has no live entries.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.occupied == 0
    }

    /// How many sweeps ([`ClusterTable::reclaim`]) this table has run. Only
    /// for tests that bound how often a stream can force a sweep.
    #[cfg(any(test, feature = "test-utils"))]
    #[must_use]
    pub const fn sweep_count(&self) -> usize {
        self.sweeps
    }

    /// Total bytes of cluster text held, not counting multicell text.
    #[must_use]
    pub const fn byte_len(&self) -> usize {
        self.bytes
    }

    /// Total bytes of multicell text held.
    #[must_use]
    pub const fn multicell_byte_len(&self) -> usize {
        self.multicell_bytes
    }

    /// Free every live entry whose slot is not marked in `marks`.
    ///
    /// For each freed entry the text leaves the lookup map, its bytes go back
    /// to the budget it was counted against, and its slot's generation is
    /// bumped, so no id issued before resolves to the slot again. The slot is
    /// queued for reuse, or retired when the bump would pass the generation
    /// ceiling. The slot vector is copied (when a view shares it) only if
    /// something is freed.
    ///
    /// Resets the counters behind [`ClusterTable::reclaim_due`] and adjusts
    /// the refusal threshold. A sweep is *fruitful* only if it freed at least
    /// `1 / RECLAIM_GROWTH_DIVISOR` of the capacity of a budget that was
    /// refusing since the last sweep: entries freed for the entry cap, bytes
    /// freed for a byte budget. A fruitful sweep returns the threshold to 1;
    /// any other sweep that followed a refusal doubles it (up to
    /// [`MAX_CLUSTER_TABLE_ENTRIES`]). A sweep that followed no refusal (one
    /// due by pressure) returns it to 1 if it freed anything and doubles it
    /// if it freed nothing. So freeing a single entry before each refusal does
    /// not reset the backoff. The backoff does not bound the work a stream can
    /// make sweeps cost; the caller's check of bytes processed against
    /// [`RECLAIM_WORK_DIVISOR`] does.
    pub fn reclaim(&mut self, marks: &ClusterMarks) -> ReclaimOutcome {
        #[cfg(any(test, feature = "test-utils"))]
        {
            self.sweeps += 1;
        }
        let mut outcome = ReclaimOutcome {
            // The marks set was cleared word by word, and the slots are
            // walked once to look for something to free.
            work: MARK_WORDS.saturating_add(self.slots.len()),
            ..ReclaimOutcome::default()
        };
        let (mut freed_cluster_bytes, mut freed_block_bytes) = (0usize, 0usize);
        let anything_to_free = self.slots.iter().enumerate().any(|(index, slot)| {
            matches!(slot.state, SlotState::Occupied { .. }) && !marks.is_marked_index(index)
        });
        if anything_to_free {
            // A second walk frees what the first found.
            outcome.work = outcome.work.saturating_add(self.slots.len());
            let ceiling = self.generation_ceiling;
            let slots = Arc::make_mut(&mut self.slots);
            for (index, slot) in slots.iter_mut().enumerate() {
                if marks.is_marked_index(index) {
                    continue;
                }
                let Ok(index) = u32::try_from(index) else {
                    continue;
                };
                let (len, budget) = match &slot.state {
                    SlotState::Occupied { text, budget } => {
                        self.ids.remove(&**text);
                        (text.len(), *budget)
                    }
                    SlotState::Free | SlotState::Retired => continue,
                };
                match budget {
                    ClusterBudget::Cluster => {
                        self.bytes = self.bytes.saturating_sub(len);
                        freed_cluster_bytes += len;
                    }
                    ClusterBudget::BlockText => {
                        self.multicell_bytes = self.multicell_bytes.saturating_sub(len);
                        freed_block_bytes += len;
                    }
                }
                self.occupied = self.occupied.saturating_sub(1);
                outcome.freed += 1;
                let next = slot.generation.saturating_add(1);
                if next > ceiling {
                    slot.state = SlotState::Retired;
                    outcome.retired += 1;
                } else {
                    slot.generation = next;
                    slot.state = SlotState::Free;
                    self.free.push_back(index);
                }
            }
        }
        debug_assert!(
            self.accounting_is_consistent(),
            "the cluster table's counters, lookup map and free list disagree with its slots"
        );
        let pressure = &self.pressure;
        let fruitful = if pressure.refusals == 0 {
            outcome.freed > 0
        } else {
            (pressure.refused_entries > 0
                && outcome.freed >= MAX_CLUSTER_TABLE_ENTRIES / RECLAIM_GROWTH_DIVISOR)
                || (pressure.refused_cluster_bytes > 0
                    && freed_cluster_bytes >= MAX_CLUSTER_TABLE_BYTES / RECLAIM_GROWTH_DIVISOR)
                || (pressure.refused_block_bytes > 0
                    && freed_block_bytes >= MAX_MULTICELL_TABLE_BYTES / RECLAIM_GROWTH_DIVISOR)
        };
        let threshold = pressure.refusal_threshold;
        self.pressure = ReclaimPressure {
            refusal_threshold: if fruitful {
                1
            } else {
                threshold.saturating_mul(2).min(MAX_CLUSTER_TABLE_ENTRIES)
            },
            ..ReclaimPressure::default()
        };
        outcome
    }

    /// Whether the table's bookkeeping agrees with its slots: the entry and
    /// byte counters equal what the occupied slots add up to (each against the
    /// budget the slot recorded), the lookup map holds exactly the occupied
    /// texts, each mapped to the id of its slot's current generation, and the
    /// free list names exactly the free slots.
    ///
    /// Walks every slot, so it is for debug assertions after a sweep, never a
    /// hot path.
    fn accounting_is_consistent(&self) -> bool {
        let (mut occupied, mut free, mut bytes, mut multicell_bytes) = (0usize, 0usize, 0, 0);
        for (index, slot) in self.slots.iter().enumerate() {
            match &slot.state {
                SlotState::Occupied { text, budget } => {
                    occupied += 1;
                    match budget {
                        ClusterBudget::Cluster => bytes += text.len(),
                        ClusterBudget::BlockText => multicell_bytes += text.len(),
                    }
                    let mapped = self.ids.get(&**text).is_some_and(|id| {
                        id.index() == index && id.generation() == slot.generation
                    });
                    if !mapped {
                        return false;
                    }
                }
                SlotState::Free => free += 1,
                SlotState::Retired => {}
            }
        }
        let queued_slots_are_free = self.free.iter().all(|index| {
            usize::try_from(*index)
                .ok()
                .and_then(|index| self.slots.get(index))
                .is_some_and(|slot| matches!(slot.state, SlotState::Free))
        });
        occupied == self.occupied
            && self.ids.len() == occupied
            && bytes == self.bytes
            && multicell_bytes == self.multicell_bytes
            && free == self.free.len()
            && queued_slots_are_free
    }

    /// Whether a sweep is worth its cost now. Constant time.
    ///
    /// [`ReclaimDue::NotDue`] when the table holds no live entry: a sweep frees
    /// only live entries, so with none (for instance when every slot has been
    /// retired) no refusal can make one worthwhile. Otherwise
    /// [`ReclaimDue::Refusal`] once the table has refused as many entries since
    /// the last sweep as the current backoff allows, else
    /// [`ReclaimDue::Pressure`] when, for some one budget (entries, cluster
    /// bytes or block-text bytes), that budget is at least
    /// 1 / [`RECLAIM_PRESSURE_DIVISOR`] used *and* the same budget has grown by
    /// at least 1 / [`RECLAIM_GROWTH_DIVISOR`] of its cap since the last sweep.
    /// Two different budgets cannot satisfy the two halves between them. Else
    /// [`ReclaimDue::RefusedBelowThreshold`] when anything was refused since
    /// the last sweep. Refusals caused by a text's own length (too long, or
    /// empty) are not counted: a sweep cannot fix them.
    #[must_use]
    pub const fn reclaim_due(&self) -> ReclaimDue {
        let pressure = &self.pressure;
        if self.occupied == 0 {
            return ReclaimDue::NotDue;
        }
        if pressure.refusals >= pressure.refusal_threshold {
            return ReclaimDue::Refusal;
        }
        let entries = self.occupied.saturating_mul(RECLAIM_PRESSURE_DIVISOR)
            >= MAX_CLUSTER_TABLE_ENTRIES
            && pressure.entries >= MAX_CLUSTER_TABLE_ENTRIES / RECLAIM_GROWTH_DIVISOR;
        let cluster_bytes = self.bytes.saturating_mul(RECLAIM_PRESSURE_DIVISOR)
            >= MAX_CLUSTER_TABLE_BYTES
            && pressure.cluster_bytes >= MAX_CLUSTER_TABLE_BYTES / RECLAIM_GROWTH_DIVISOR;
        let block_bytes = self
            .multicell_bytes
            .saturating_mul(RECLAIM_PRESSURE_DIVISOR)
            >= MAX_MULTICELL_TABLE_BYTES
            && pressure.block_bytes >= MAX_MULTICELL_TABLE_BYTES / RECLAIM_GROWTH_DIVISOR;
        if entries || cluster_bytes || block_bytes {
            ReclaimDue::Pressure
        } else if pressure.refusals > 0 {
            ReclaimDue::RefusedBelowThreshold
        } else {
            ReclaimDue::NotDue
        }
    }

    /// `true` when `view` shares this table's slot storage: no change has
    /// copied the slots since the view was taken.
    #[cfg(test)]
    fn shares_slots_with(&self, view: &ClusterTableView) -> bool {
        view.0
            .as_ref()
            .is_some_and(|slots| Arc::ptr_eq(slots, &self.slots))
    }
}

impl ClusterLookup for ClusterTable {
    fn cluster_str(&self, id: ClusterId) -> Option<&str> {
        self.get(id)
    }
}

/// A read-only, cheaply cloneable view of a [`ClusterTable`]'s slots.
///
/// Carried by a terminal snapshot so the GUI can resolve the `Cluster` cells in
/// it. Clones share the same slots. A view resolves exactly the ids that were
/// live when it was taken. A view of a table that never held an entry holds no
/// handle (`None`) and resolves nothing.
#[derive(Debug, Clone, Default)]
pub struct ClusterTableView(Option<Arc<Vec<ClusterSlot>>>);

impl ClusterTableView {
    /// Number of slots visible through this view, including free and retired
    /// ones: not the number of live entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |slots| slots.len())
    }

    /// `true` when the view has no slots.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl ClusterLookup for ClusterTableView {
    fn cluster_str(&self, id: ClusterId) -> Option<&str> {
        resolve(self.0.as_ref()?, id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::cell_width::CellWidth;

    /// A distinct ASCII string of exactly `len` bytes derived from `n`.
    fn distinct(n: usize, len: usize) -> String {
        let mut s = format!("{n:08}");
        while s.len() < len {
            s.push('x');
        }
        s.truncate(len);
        s
    }

    #[test]
    fn intern_round_trips_through_get() {
        let mut t = ClusterTable::new();
        for len in [15usize, 17, 64, 256] {
            let text = distinct(len, len);
            let id = t.intern(&text).unwrap();
            assert_eq!(t.get(id), Some(text.as_str()), "len {len}");
        }
    }

    #[test]
    fn intern_same_text_twice_gives_same_id_and_adds_no_bytes() {
        let mut t = ClusterTable::new();
        let text = distinct(1, 40);
        let a = t.intern(&text).unwrap();
        let bytes_after_first = t.byte_len();
        let len_after_first = t.len();
        let b = t.intern(&text).unwrap();
        assert_eq!(a, b);
        assert_eq!(t.byte_len(), bytes_after_first);
        assert_eq!(t.len(), len_after_first);
    }

    #[test]
    fn intern_different_text_gives_different_ids() {
        let mut t = ClusterTable::new();
        let a = t.intern(&distinct(1, 20)).unwrap();
        let b = t.intern(&distinct(2, 20)).unwrap();
        assert_ne!(a, b);
        assert_eq!(a.index(), 0);
        assert_eq!(b.index(), 1);
    }

    #[test]
    fn entry_cap_boundary() {
        let mut t = ClusterTable::new();
        assert!(t.intern(&distinct(1, MAX_CLUSTER_BYTES)).is_some());
        let before = (t.len(), t.byte_len());
        assert!(t.intern(&distinct(2, MAX_CLUSTER_BYTES + 1)).is_none());
        assert_eq!(
            (t.len(), t.byte_len()),
            before,
            "a rejection changes nothing"
        );
    }

    #[test]
    fn table_cap_boundary_exact_fill_then_reject() {
        let mut t = ClusterTable::new();
        let entries = MAX_CLUSTER_TABLE_BYTES / MAX_CLUSTER_BYTES;
        for n in 0..entries {
            assert!(
                t.intern(&distinct(n, MAX_CLUSTER_BYTES)).is_some(),
                "entry {n} must fit"
            );
        }
        assert_eq!(t.byte_len(), MAX_CLUSTER_TABLE_BYTES);
        assert!(t.intern("a-brand-new-cluster").is_none());
        assert_eq!(t.byte_len(), MAX_CLUSTER_TABLE_BYTES);
        // An existing entry still resolves when the table is full.
        assert!(t.intern(&distinct(0, MAX_CLUSTER_BYTES)).is_some());
    }

    #[test]
    fn table_cap_boundary_one_byte_over_is_rejected_and_exact_fit_accepted() {
        let mut t = ClusterTable::new();
        let full_entries = MAX_CLUSTER_TABLE_BYTES / MAX_CLUSTER_BYTES - 1;
        for n in 0..full_entries {
            assert!(t.intern(&distinct(n, MAX_CLUSTER_BYTES)).is_some());
        }
        // Leave exactly 100 bytes of room.
        let filler = MAX_CLUSTER_BYTES - 100;
        assert!(t.intern(&distinct(900_000, filler)).is_some());
        let room = MAX_CLUSTER_TABLE_BYTES - t.byte_len();
        assert_eq!(room, 100);
        assert!(t.intern(&distinct(900_001, room + 1)).is_none());
        assert!(t.intern(&distinct(900_002, room)).is_some());
        assert_eq!(t.byte_len(), MAX_CLUSTER_TABLE_BYTES);
    }

    #[test]
    fn entry_count_cap_boundary() {
        // 15-byte clusters: the shortest that reach the table, and few enough
        // bytes that the entry count is what runs out first.
        const SHORTEST: usize = 15;
        let mut t = ClusterTable::new();
        for n in 0..MAX_CLUSTER_TABLE_ENTRIES {
            assert!(
                t.intern(&distinct(n, SHORTEST)).is_some(),
                "entry {n} must fit"
            );
        }
        assert_eq!(t.len(), MAX_CLUSTER_TABLE_ENTRIES);
        assert!(
            t.byte_len() < MAX_CLUSTER_TABLE_BYTES,
            "the byte cap is not what stopped it"
        );

        let before = (t.len(), t.byte_len());
        assert!(
            t.intern(&distinct(MAX_CLUSTER_TABLE_ENTRIES, SHORTEST))
                .is_none(),
            "the entry after the last is refused"
        );
        assert_eq!((t.len(), t.byte_len()), before, "a refusal changes nothing");

        let first = t.intern(&distinct(0, SHORTEST));
        let last = t.intern(&distinct(MAX_CLUSTER_TABLE_ENTRIES - 1, SHORTEST));
        assert_eq!(first.map(ClusterId::index), Some(0));
        assert_eq!(
            last.map(ClusterId::index),
            Some(MAX_CLUSTER_TABLE_ENTRIES - 1),
            "existing entries are still found when the table is full"
        );
    }

    #[test]
    fn multicell_text_cap_boundary() {
        let mut t = ClusterTable::new();
        let at_cap = distinct(1, MAX_MULTICELL_TEXT_BYTES);
        let id = t.intern_multicell(&at_cap).unwrap();
        assert_eq!(t.get(id), Some(at_cap.as_str()));
        assert_eq!(t.multicell_byte_len(), MAX_MULTICELL_TEXT_BYTES);

        let before = (t.len(), t.byte_len(), t.multicell_byte_len());
        assert!(
            t.intern_multicell(&distinct(2, MAX_MULTICELL_TEXT_BYTES + 1))
                .is_none()
        );
        assert_eq!(
            (t.len(), t.byte_len(), t.multicell_byte_len()),
            before,
            "a refusal changes nothing"
        );
    }

    #[test]
    fn multicell_text_is_not_held_to_the_cluster_cap() {
        let mut t = ClusterTable::new();
        let long = distinct(1, MAX_CLUSTER_BYTES + 1);
        assert!(t.intern(&long).is_none());
        assert!(t.intern_multicell(&long).is_some());
    }

    #[test]
    fn multicell_empty_text_is_refused() {
        let mut t = ClusterTable::new();
        assert!(t.intern_multicell("").is_none());
        assert!(t.is_empty());
    }

    #[test]
    fn multicell_interning_deduplicates_and_adds_no_bytes() {
        let mut t = ClusterTable::new();
        let text = distinct(1, 100);
        let a = t.intern_multicell(&text).unwrap();
        let bytes = (t.len(), t.byte_len(), t.multicell_byte_len());
        let b = t.intern_multicell(&text).unwrap();
        assert_eq!(a, b);
        assert_eq!((t.len(), t.byte_len(), t.multicell_byte_len()), bytes);
    }

    #[test]
    fn multicell_text_is_counted_apart_from_cluster_text() {
        let mut t = ClusterTable::new();
        t.intern_multicell(&distinct(1, 1000)).unwrap();
        assert_eq!(t.byte_len(), 0, "multicell text is not cluster text");
        assert_eq!(t.multicell_byte_len(), 1000);
        t.intern(&distinct(2, 40)).unwrap();
        assert_eq!(t.byte_len(), 40);
        assert_eq!(t.multicell_byte_len(), 1000);
    }

    #[test]
    fn multicell_budget_exact_fill_then_refusal_leaves_clusters_unaffected() {
        let mut t = ClusterTable::new();
        let entries = MAX_MULTICELL_TABLE_BYTES / MAX_MULTICELL_TEXT_BYTES;
        for n in 0..entries {
            assert!(
                t.intern_multicell(&distinct(n, MAX_MULTICELL_TEXT_BYTES))
                    .is_some(),
                "entry {n} must fit"
            );
        }
        assert_eq!(t.multicell_byte_len(), MAX_MULTICELL_TABLE_BYTES);

        let before = (t.len(), t.byte_len(), t.multicell_byte_len());
        assert!(t.intern_multicell("one more byte").is_none());
        assert_eq!((t.len(), t.byte_len(), t.multicell_byte_len()), before);

        // Text already held is still found, and ordinary clusters still fit.
        assert!(
            t.intern_multicell(&distinct(0, MAX_MULTICELL_TEXT_BYTES))
                .is_some()
        );
        assert!(t.intern(&distinct(9_999, MAX_CLUSTER_BYTES)).is_some());
        assert_eq!(t.byte_len(), MAX_CLUSTER_BYTES);
    }

    #[test]
    fn multicell_budget_one_byte_over_is_refused_and_exact_fit_accepted() {
        let mut t = ClusterTable::new();
        let full_entries = MAX_MULTICELL_TABLE_BYTES / MAX_MULTICELL_TEXT_BYTES - 1;
        for n in 0..full_entries {
            assert!(
                t.intern_multicell(&distinct(n, MAX_MULTICELL_TEXT_BYTES))
                    .is_some()
            );
        }
        let filler = MAX_MULTICELL_TEXT_BYTES - 100;
        assert!(t.intern_multicell(&distinct(900_000, filler)).is_some());
        let room = MAX_MULTICELL_TABLE_BYTES - t.multicell_byte_len();
        assert_eq!(room, 100);
        assert!(t.intern_multicell(&distinct(900_001, room + 1)).is_none());
        assert!(t.intern_multicell(&distinct(900_002, room)).is_some());
        assert_eq!(t.multicell_byte_len(), MAX_MULTICELL_TABLE_BYTES);
    }

    #[test]
    fn a_multicell_refusal_says_whether_it_was_for_the_text_or_for_room() {
        let mut t = ClusterTable::new();
        assert_eq!(t.try_intern_multicell(""), Err(MulticellRefusal::Text));
        assert_eq!(
            t.try_intern_multicell(&distinct(1, MAX_MULTICELL_TEXT_BYTES + 1)),
            Err(MulticellRefusal::Text)
        );
        for n in 0..MAX_MULTICELL_TABLE_BYTES / MAX_MULTICELL_TEXT_BYTES {
            assert!(
                t.try_intern_multicell(&distinct(n, MAX_MULTICELL_TEXT_BYTES))
                    .is_ok()
            );
        }
        assert_eq!(
            t.try_intern_multicell("one more byte"),
            Err(MulticellRefusal::Room)
        );
        // Over the cap is still the text's own fault when the table is full.
        assert_eq!(
            t.try_intern_multicell(&distinct(2, MAX_MULTICELL_TEXT_BYTES + 1)),
            Err(MulticellRefusal::Text)
        );
        // A text already held is found whatever the room.
        assert!(
            t.try_intern_multicell(&distinct(0, MAX_MULTICELL_TEXT_BYTES))
                .is_ok()
        );
    }

    #[test]
    fn multicell_text_does_not_starve_the_cluster_budget() {
        let mut t = ClusterTable::new();
        let entries = MAX_CLUSTER_TABLE_BYTES / MAX_CLUSTER_BYTES;
        for n in 0..entries {
            assert!(t.intern(&distinct(n, MAX_CLUSTER_BYTES)).is_some());
        }
        assert!(t.intern("a-brand-new-cluster").is_none());
        // A full cluster budget leaves the multicell budget untouched.
        assert!(
            t.intern_multicell(&distinct(1_000_000, MAX_MULTICELL_TEXT_BYTES))
                .is_some()
        );
    }

    #[test]
    fn multicell_shares_the_entry_count_cap() {
        const SHORTEST: usize = 15;
        let mut t = ClusterTable::new();
        for n in 0..MAX_CLUSTER_TABLE_ENTRIES {
            assert!(t.intern(&distinct(n, SHORTEST)).is_some());
        }
        let before = (t.len(), t.multicell_byte_len());
        assert!(
            t.intern_multicell(&distinct(MAX_CLUSTER_TABLE_ENTRIES, 64))
                .is_none(),
            "the entry after the last is refused"
        );
        assert_eq!((t.len(), t.multicell_byte_len()), before);
    }

    #[test]
    fn multicell_id_carries_the_natural_width() {
        let mut t = ClusterTable::new();
        let narrow = t.intern_multicell(&"a".repeat(300)).unwrap();
        assert_eq!(narrow.width(), CellWidth::Single);
        let wide = t.intern_multicell(&"\u{4E2D}".repeat(300)).unwrap();
        assert_eq!(wide.width(), CellWidth::Double);
    }

    #[test]
    fn get_unknown_id_is_none() {
        let t = ClusterTable::new();
        let id = ClusterId::new(5, 0, CellWidth::Single).unwrap();
        assert_eq!(t.get(id), None);
        assert_eq!(t.view().cluster_str(id), None);
    }

    #[test]
    fn view_taken_before_more_interning_keeps_old_ids_and_misses_new_ones() {
        let mut t = ClusterTable::new();
        let old = t.intern(&distinct(1, 30)).unwrap();
        let view = t.view();
        let new = t.intern(&distinct(2, 30)).unwrap();

        assert_eq!(view.cluster_str(old), Some(distinct(1, 30).as_str()));
        assert_eq!(
            view.cluster_str(new),
            None,
            "a view never sees later entries"
        );
        assert_eq!(view.len(), 1);
        assert_eq!(t.get(old), Some(distinct(1, 30).as_str()));
        assert_eq!(t.get(new), Some(distinct(2, 30).as_str()));
        assert_eq!(t.view().len(), 2);
    }

    #[test]
    fn view_clones_share_entries() {
        let mut t = ClusterTable::new();
        let id = t.intern(&distinct(1, 30)).unwrap();
        let a = t.view();
        let b = a.clone();
        assert_eq!(a.cluster_str(id), b.cluster_str(id));
        assert!(ClusterTableView::default().is_empty());
    }

    #[test]
    fn view_of_an_empty_table_resolves_nothing_and_stays_empty_after_interning() {
        let mut t = ClusterTable::new();
        let early = t.view();
        assert!(early.is_empty());
        assert_eq!(early.len(), 0);
        assert_eq!(early.cluster_str(ClusterId::from_raw(0)), None);

        let id = t.intern(&distinct(1, 30)).unwrap();
        // A view never sees later entries, including one taken while empty.
        assert_eq!(early.cluster_str(id), None);
        assert!(early.is_empty());
        let later = t.view();
        assert_eq!(later.len(), 1);
        assert_eq!(later.cluster_str(id), Some(distinct(1, 30).as_str()));
    }

    #[test]
    fn id_carries_the_natural_width() {
        let mut t = ClusterTable::new();
        let narrow = t
            .intern("a\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}")
            .unwrap();
        assert_eq!(narrow.width(), CellWidth::Single);
        let wide = t
            .intern("\u{4E2D}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}")
            .unwrap();
        assert_eq!(wide.width(), CellWidth::Double);
    }

    #[test]
    fn id_width_follows_the_terminal_width_rules_not_a_column_sum() {
        let mut t = ClusterTable::new();
        // Five wide scalars: a cell is at most two columns.
        let wide_run = t.intern(&"\u{4E2D}".repeat(5)).unwrap();
        assert_eq!(wide_run.width(), CellWidth::Double);
        // A text-default emoji that VS16 widens, padded past the inline limit.
        let heart = t
            .intern("\u{2764}\u{FE0F}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}")
            .unwrap();
        assert_eq!(heart.width(), CellWidth::Double);
        // KHMER SIGN BEYYAL is one column under the width tables.
        let khmer = t
            .intern("\u{17D8}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}")
            .unwrap();
        assert_eq!(khmer.width(), CellWidth::Single);
    }

    #[test]
    fn reference_implements_lookup() {
        let mut t = ClusterTable::new();
        let id = t.intern(&distinct(1, 30)).unwrap();
        let r = &t;
        assert_eq!(ClusterLookup::cluster_str(&r, id), t.get(id));
    }

    // ---- reclaiming ----

    use crate::buffer_states::tchar::TChar;

    fn marks_of(ids: &[ClusterId]) -> ClusterMarks {
        let mut marks = ClusterMarks::new();
        for id in ids {
            marks.mark(*id);
        }
        marks
    }

    const REPLACEMENT: &[u8] = "\u{FFFD}".as_bytes();

    #[test]
    fn reclaim_frees_exactly_the_unmarked_entries() {
        let mut t = ClusterTable::new();
        let ids: Vec<ClusterId> = (0..4)
            .map(|n| t.intern(&distinct(n, 20)).unwrap())
            .collect();
        let outcome = t.reclaim(&marks_of(&[ids[0], ids[2]]));
        assert_eq!(
            outcome,
            ReclaimOutcome {
                freed: 2,
                retired: 0,
                work: 4 + 4 + MARK_WORDS
            }
        );
        assert_eq!(t.len(), 2);
        assert_eq!(t.slot_count(), 4);
        assert_eq!(t.get(ids[0]), Some(distinct(0, 20).as_str()));
        assert_eq!(t.get(ids[2]), Some(distinct(2, 20).as_str()));
        assert_eq!(t.get(ids[1]), None);
        assert_eq!(t.get(ids[3]), None);
        // Marked entries keep their id: interning finds them.
        assert_eq!(t.intern(&distinct(0, 20)), Some(ids[0]));
        assert_eq!(t.byte_len(), 40);
    }

    #[test]
    fn view_taken_before_reclaim_still_resolves_freed_ids_and_one_after_does_not() {
        let mut t = ClusterTable::new();
        let keep = t.intern(&distinct(1, 30)).unwrap();
        let gone = t.intern(&distinct(2, 30)).unwrap();
        let before = t.view();
        t.reclaim(&marks_of(&[keep]));
        let after = t.view();

        assert_eq!(before.cluster_str(keep), Some(distinct(1, 30).as_str()));
        assert_eq!(before.cluster_str(gone), Some(distinct(2, 30).as_str()));
        assert_eq!(after.cluster_str(keep), Some(distinct(1, 30).as_str()));
        assert_eq!(after.cluster_str(gone), None);
        assert_eq!(t.get(gone), None);

        // Reusing the freed slot does not disturb the older view either.
        let reused = t.intern(&distinct(3, 30)).unwrap();
        assert_eq!(reused.index(), gone.index());
        assert_eq!(before.cluster_str(gone), Some(distinct(2, 30).as_str()));
        assert_eq!(before.cluster_str(reused), None);
    }

    #[test]
    fn stale_id_never_resolves_to_the_text_now_in_its_slot() {
        let mut t = ClusterTable::new();
        let stale = t.intern(&distinct(1, 30)).unwrap();
        t.reclaim(&ClusterMarks::new());
        let fresh = t.intern(&distinct(2, 30)).unwrap();
        assert_eq!(fresh.index(), stale.index(), "the slot was reused");

        assert_eq!(t.get(stale), None);
        assert_eq!(t.view().cluster_str(stale), None);
        assert_eq!(t.get(fresh), Some(distinct(2, 30).as_str()));

        let cell = TChar::Cluster(stale);
        assert_eq!(cell.as_bytes_with(&t), REPLACEMENT);
        assert_eq!(cell.as_bytes_with(&t.view()), REPLACEMENT);
    }

    #[test]
    fn a_reused_slot_never_reissues_a_raw_id() {
        let mut t = ClusterTable::new();
        let mut seen = std::collections::HashSet::new();
        for n in 0..50 {
            let id = t.intern(&distinct(n, 20)).unwrap();
            assert_eq!(id.index(), 0, "one slot, reused every cycle");
            assert!(
                seen.insert(id.raw()),
                "raw id {} was issued twice",
                id.raw()
            );
            t.reclaim(&ClusterMarks::new());
        }
    }

    #[test]
    fn interning_the_same_text_after_it_was_freed_gives_a_new_raw_id() {
        let mut t = ClusterTable::new();
        let first = t.intern(&distinct(1, 20)).unwrap();
        t.reclaim(&ClusterMarks::new());
        let second = t.intern(&distinct(1, 20)).unwrap();
        assert_ne!(first.raw(), second.raw());
        assert_eq!(first.index(), second.index());
        assert_eq!(second.generation(), first.generation() + 1);
    }

    #[test]
    fn freeing_restores_len_and_the_budget_each_entry_was_counted_against() {
        let mut t = ClusterTable::new();
        let cluster = t.intern(&distinct(1, 40)).unwrap();
        let block = t.intern_multicell(&distinct(2, 1000)).unwrap();
        assert_eq!(
            (t.len(), t.byte_len(), t.multicell_byte_len()),
            (2, 40, 1000)
        );

        t.reclaim(&marks_of(&[cluster]));
        assert_eq!(
            (t.len(), t.byte_len(), t.multicell_byte_len()),
            (1, 40, 0),
            "block text returns its bytes to the block-text budget only"
        );
        t.reclaim(&ClusterMarks::new());
        assert_eq!((t.len(), t.byte_len(), t.multicell_byte_len()), (0, 0, 0));
        assert!(t.is_empty());
        assert_eq!(t.slot_count(), 2, "slots stay, free");
        assert_eq!(t.get(block), None);

        // Freed room can be used again, per budget.
        t.intern(&distinct(3, MAX_CLUSTER_BYTES)).unwrap();
        assert_eq!(t.byte_len(), MAX_CLUSTER_BYTES);
    }

    #[test]
    fn a_text_present_keeps_the_budget_of_the_call_that_interned_it() {
        let mut t = ClusterTable::new();
        let text = distinct(1, 300);
        let id = t.intern_multicell(&text).unwrap();
        assert_eq!(t.intern_multicell(&text), Some(id));
        t.reclaim(&ClusterMarks::new());
        assert_eq!((t.byte_len(), t.multicell_byte_len()), (0, 0));
    }

    #[test]
    fn freed_slots_are_reused_oldest_first() {
        let mut t = ClusterTable::new();
        let ids: Vec<ClusterId> = (0..3)
            .map(|n| t.intern(&distinct(n, 20)).unwrap())
            .collect();
        // Free slot 2 first, then slot 0: the queue is [2, 0].
        t.reclaim(&marks_of(&[ids[0], ids[1]]));
        t.reclaim(&marks_of(&[ids[1]]));
        let a = t.intern(&distinct(10, 20)).unwrap();
        let b = t.intern(&distinct(11, 20)).unwrap();
        let c = t.intern(&distinct(12, 20)).unwrap();
        assert_eq!(a.index(), 2);
        assert_eq!(b.index(), 0);
        assert_eq!(c.index(), 3, "no free slot left: a new one is appended");
    }

    #[test]
    fn a_slot_out_of_generations_is_retired_and_never_reused() {
        let mut t = ClusterTable::with_generation_ceiling(2);
        let mut last = None;
        for n in 0..2 {
            let id = t.intern(&distinct(n, 20)).unwrap();
            assert_eq!(id.index(), 0);
            assert_eq!(t.reclaim(&ClusterMarks::new()).retired, 0);
            last = Some(id);
        }
        // Generations 0 and 1 are spent; the third use is generation 2.
        let third = t.intern(&distinct(2, 20)).unwrap();
        assert_eq!((third.index(), third.generation()), (0, 2));
        assert_ne!(Some(third), last);
        let outcome = t.reclaim(&ClusterMarks::new());
        assert_eq!(
            outcome,
            ReclaimOutcome {
                freed: 1,
                retired: 1,
                work: 1 + 1 + MARK_WORDS
            }
        );

        let next = t.intern(&distinct(3, 20)).unwrap();
        assert_eq!(next.index(), 1, "the retired slot is not reused");
        assert_eq!(t.slot_count(), 2);
        assert_eq!(t.len(), 1);
        assert_eq!(t.get(third), None);
    }

    #[test]
    fn a_reclaim_that_frees_nothing_does_not_copy_the_slots() {
        let mut t = ClusterTable::new();
        let id = t.intern(&distinct(1, 20)).unwrap();
        let view = t.view();
        assert!(t.shares_slots_with(&view));

        let outcome = t.reclaim(&marks_of(&[id]));
        assert_eq!(
            outcome,
            ReclaimOutcome {
                freed: 0,
                retired: 0,
                work: 1 + MARK_WORDS
            },
            "one walk of the slots finds nothing to free"
        );
        assert!(t.shares_slots_with(&view), "a no-op sweep leaves the share");

        t.reclaim(&ClusterMarks::new());
        assert!(!t.shares_slots_with(&view), "a real sweep copies");
        assert_eq!(view.cluster_str(id), Some(distinct(1, 20).as_str()));
    }

    #[test]
    fn marks_set_clear_and_ignore_nothing_in_range() {
        let mut marks = ClusterMarks::new();
        let a = ClusterId::new(0, 0, CellWidth::Single).unwrap();
        let b = ClusterId::new(65_535, 7, CellWidth::Double).unwrap();
        assert!(!marks.is_marked_index(0));
        marks.mark(a);
        marks.mark(b);
        assert!(marks.is_marked_index(0));
        assert!(marks.is_marked_index(65_535));
        assert!(!marks.is_marked_index(1));
        assert!(!marks.is_marked_index(70_000), "out of range is unmarked");
        marks.clear();
        assert!(!marks.is_marked_index(0));
        assert!(!marks.is_marked_index(65_535));
    }

    #[test]
    fn a_mark_with_a_stale_generation_keeps_the_slot_alive() {
        let mut t = ClusterTable::new();
        let id = t.intern(&distinct(1, 20)).unwrap();
        let stale = ClusterId::new(0, id.generation() + 1, CellWidth::Single).unwrap();
        assert_eq!(t.reclaim(&marks_of(&[stale])).freed, 0);
        assert_eq!(t.get(id), Some(distinct(1, 20).as_str()));
    }

    #[test]
    fn the_accounting_check_holds_through_interning_sweeps_and_reuse() {
        let mut t = ClusterTable::new();
        assert!(t.accounting_is_consistent(), "empty");
        let ids: Vec<ClusterId> = (0..6)
            .map(|n| {
                if n % 2 == 0 {
                    t.intern(&distinct(n, 20)).unwrap()
                } else {
                    t.intern_multicell(&distinct(n, 300)).unwrap()
                }
            })
            .collect();
        assert!(t.accounting_is_consistent(), "after interning");
        t.reclaim(&marks_of(&[ids[0], ids[3]]));
        assert!(t.accounting_is_consistent(), "after a sweep");
        t.intern(&distinct(10, 20)).unwrap();
        t.intern_multicell(&distinct(11, 400)).unwrap();
        assert!(t.accounting_is_consistent(), "after reusing freed slots");
        t.reclaim(&ClusterMarks::new());
        assert!(t.accounting_is_consistent(), "after freeing everything");
    }

    #[test]
    fn the_accounting_check_notices_each_kind_of_disagreement() {
        let mut t = ClusterTable::new();
        let a = t.intern(&distinct(1, 20)).unwrap();
        t.intern_multicell(&distinct(2, 300)).unwrap();
        t.reclaim(&marks_of(&[a]));
        assert!(t.accounting_is_consistent());

        let mut skewed = t.clone();
        skewed.occupied += 1;
        assert!(!skewed.accounting_is_consistent(), "entry count");

        let mut skewed = t.clone();
        skewed.bytes += 1;
        assert!(!skewed.accounting_is_consistent(), "cluster bytes");

        let mut skewed = t.clone();
        skewed.multicell_bytes += 1;
        assert!(!skewed.accounting_is_consistent(), "block-text bytes");

        let mut skewed = t.clone();
        skewed.ids.clear();
        assert!(!skewed.accounting_is_consistent(), "lookup map");

        let mut skewed = t.clone();
        skewed.free.push_back(0);
        assert!(
            !skewed.accounting_is_consistent(),
            "a free list naming an occupied slot"
        );

        let mut skewed = t.clone();
        skewed.free.clear();
        assert!(
            !skewed.accounting_is_consistent(),
            "a free slot nobody queued"
        );
    }

    // ---- when a reclaim is due ----

    fn fill_block_text(t: &mut ClusterTable, texts: usize, first: usize) -> Vec<ClusterId> {
        (first..first + texts)
            .map(|n| {
                t.intern_multicell(&distinct(n, MAX_MULTICELL_TEXT_BYTES))
                    .unwrap()
            })
            .collect()
    }

    #[test]
    fn reclaim_is_not_due_for_an_empty_table() {
        assert_eq!(ClusterTable::new().reclaim_due(), ReclaimDue::NotDue);
    }

    #[test]
    fn pressure_needs_the_table_half_full() {
        let mut t = ClusterTable::new();
        let mut live = fill_block_text(&mut t, 27, 0);
        t.reclaim(&marks_of(&live)); // nothing freed; resets the growth counters
        // Growth is satisfied (exactly a sixteenth interned) but 31 of 64
        // block texts is under half.
        live.extend(fill_block_text(&mut t, 4, 100));
        assert_eq!(t.multicell_byte_len(), 31 * MAX_MULTICELL_TEXT_BYTES);
        assert_eq!(t.reclaim_due(), ReclaimDue::NotDue);
        // The 32nd text is exactly half.
        live.extend(fill_block_text(&mut t, 1, 200));
        assert_eq!(t.multicell_byte_len() * 2, MAX_MULTICELL_TABLE_BYTES);
        assert_eq!(t.reclaim_due(), ReclaimDue::Pressure);
    }

    #[test]
    fn pressure_needs_a_sixteenth_interned_since_the_last_sweep() {
        let mut t = ClusterTable::new();
        let live = fill_block_text(&mut t, 32, 0);
        t.reclaim(&marks_of(&live)); // exactly half full, nothing freed
        fill_block_text(&mut t, 3, 100);
        assert_eq!(
            t.reclaim_due(),
            ReclaimDue::NotDue,
            "just under a sixteenth of the budget"
        );
        fill_block_text(&mut t, 1, 200);
        assert_eq!(t.reclaim_due(), ReclaimDue::Pressure, "exactly a sixteenth");
    }

    #[test]
    fn pressure_needs_one_budget_to_be_both_full_and_grown() {
        let mut t = ClusterTable::new();
        // The block-text budget is exactly half used, and a sweep resets the
        // growth counters, so it has not grown.
        let mut live = fill_block_text(&mut t, 32, 0);
        t.reclaim(&marks_of(&live));
        // The cluster-bytes budget grows by exactly a sixteenth of its cap but
        // is nowhere near half used.
        let clusters = MAX_CLUSTER_TABLE_BYTES / RECLAIM_GROWTH_DIVISOR / MAX_CLUSTER_BYTES;
        for n in 0..clusters {
            live.push(t.intern(&distinct(n, MAX_CLUSTER_BYTES)).unwrap());
        }
        assert_eq!(
            t.byte_len(),
            MAX_CLUSTER_TABLE_BYTES / RECLAIM_GROWTH_DIVISOR
        );
        assert_eq!(t.multicell_byte_len() * 2, MAX_MULTICELL_TABLE_BYTES);
        assert_eq!(
            t.reclaim_due(),
            ReclaimDue::NotDue,
            "one budget is full and another has grown, but no budget is both"
        );
    }

    #[test]
    fn a_sweep_resets_the_pressure_counters() {
        let mut t = ClusterTable::new();
        let live = fill_block_text(&mut t, 40, 0);
        assert_eq!(t.reclaim_due(), ReclaimDue::Pressure);
        t.reclaim(&marks_of(&live));
        assert_eq!(t.reclaim_due(), ReclaimDue::NotDue);
    }

    #[test]
    fn a_budget_refusal_makes_a_reclaim_due() {
        let mut t = ClusterTable::new();
        fill_block_text(&mut t, 64, 0);
        assert!(t.intern_multicell("one more").is_none());
        assert_eq!(t.reclaim_due(), ReclaimDue::Refusal);
    }

    #[test]
    fn refusals_caused_by_the_texts_own_length_are_not_counted() {
        let mut t = ClusterTable::new();
        assert!(t.intern(&distinct(1, MAX_CLUSTER_BYTES + 1)).is_none());
        assert!(t.intern_multicell("").is_none());
        assert!(
            t.intern_multicell(&distinct(2, MAX_MULTICELL_TEXT_BYTES + 1))
                .is_none()
        );
        assert_eq!(t.reclaim_due(), ReclaimDue::NotDue);
    }

    #[test]
    fn the_refusal_threshold_doubles_after_a_fruitless_sweep_and_resets_after_a_fruitful_one() {
        let mut t = ClusterTable::new();
        let live = fill_block_text(&mut t, 64, 0);
        assert!(t.intern_multicell("refused-1").is_none());
        assert_eq!(t.reclaim_due(), ReclaimDue::Refusal);

        // Everything is in use: nothing is freed, the backoff doubles to 2.
        assert_eq!(t.reclaim(&marks_of(&live)).freed, 0);
        assert_eq!(t.reclaim_due(), ReclaimDue::NotDue);
        assert!(t.intern_multicell("refused-2").is_none());
        assert_eq!(
            t.reclaim_due(),
            ReclaimDue::RefusedBelowThreshold,
            "one refusal of two"
        );
        assert!(t.intern_multicell("refused-3").is_none());
        assert_eq!(t.reclaim_due(), ReclaimDue::Refusal);

        // A sweep that frees something resets the backoff to one refusal.
        assert_eq!(t.reclaim(&marks_of(&live[..10])).freed, 54);
        assert_eq!(t.reclaim_due(), ReclaimDue::NotDue);
        fill_block_text(&mut t, 54, 1000);
        assert!(t.intern_multicell("refused-4").is_none());
        assert_eq!(t.reclaim_due(), ReclaimDue::Refusal);
    }

    #[test]
    fn a_sweep_frees_a_sixteenth_of_the_refusing_budget_to_reset_the_threshold() {
        const TEXTS_PER_SIXTEENTH: usize =
            MAX_MULTICELL_TABLE_BYTES / RECLAIM_GROWTH_DIVISOR / MAX_MULTICELL_TEXT_BYTES;
        assert_eq!(TEXTS_PER_SIXTEENTH, 4);
        let mut t = ClusterTable::new();
        let live = fill_block_text(&mut t, 64, 0);
        assert!(t.intern_multicell("refused-1").is_none());

        // Three texts are a little under a sixteenth of the budget: not
        // fruitful, so the backoff doubles even though something was freed.
        let kept = 64 - (TEXTS_PER_SIXTEENTH - 1);
        assert_eq!(
            t.reclaim(&marks_of(&live[..kept])).freed,
            TEXTS_PER_SIXTEENTH - 1
        );
        assert_eq!(t.pressure.refusal_threshold, 2);

        // Refill, refuse again, and free exactly a sixteenth: fruitful.
        fill_block_text(&mut t, TEXTS_PER_SIXTEENTH - 1, 1000);
        assert!(t.intern_multicell("refused-2").is_none());
        let kept = 64 - TEXTS_PER_SIXTEENTH;
        assert_eq!(
            t.reclaim(&marks_of(&live[..kept])).freed,
            TEXTS_PER_SIXTEENTH
        );
        assert_eq!(t.pressure.refusal_threshold, 1);
    }

    #[test]
    fn freeing_another_budget_does_not_make_a_sweep_fruitful() {
        let mut t = ClusterTable::new();
        let live = fill_block_text(&mut t, 64, 0);
        // More bytes than a sixteenth of the block-text budget, but from the
        // cluster budget, which is not the one refusing.
        let clusters = MAX_MULTICELL_TABLE_BYTES / RECLAIM_GROWTH_DIVISOR / MAX_CLUSTER_BYTES + 1;
        for n in 0..clusters {
            t.intern(&distinct(n, MAX_CLUSTER_BYTES)).unwrap();
        }
        assert!(t.intern_multicell("refused").is_none());
        assert_eq!(t.reclaim(&marks_of(&live)).freed, clusters);
        assert_eq!(t.pressure.refusal_threshold, 2);
    }

    #[test]
    fn a_sweep_with_no_refusal_keeps_the_old_threshold_rule() {
        let mut t = ClusterTable::new();
        let live = fill_block_text(&mut t, 40, 0);
        assert_eq!(t.reclaim_due(), ReclaimDue::Pressure);
        // Nothing freed by a pressure sweep: the threshold doubles.
        t.reclaim(&marks_of(&live));
        assert_eq!(t.pressure.refusal_threshold, 2);
        // Anything freed by one: it returns to 1.
        t.reclaim(&marks_of(&live[..39]));
        assert_eq!(t.pressure.refusal_threshold, 1);
    }

    #[test]
    fn an_entry_cap_refusal_needs_a_sixteenth_of_the_entries_freed() {
        const SHORTEST: usize = 15;
        const SIXTEENTH: usize = MAX_CLUSTER_TABLE_ENTRIES / RECLAIM_GROWTH_DIVISOR;
        const SIXTEEN_MINUS_ONE: usize = SIXTEENTH - 1;
        let mut t = ClusterTable::new();
        let ids: Vec<ClusterId> = (0..MAX_CLUSTER_TABLE_ENTRIES)
            .map(|n| t.intern(&distinct(n, SHORTEST)).unwrap())
            .collect();
        assert!(
            t.intern(&distinct(MAX_CLUSTER_TABLE_ENTRIES, SHORTEST))
                .is_none()
        );
        t.reclaim(&marks_of(&ids[SIXTEEN_MINUS_ONE..]));
        assert_eq!(t.pressure.refusal_threshold, 2, "one entry short");

        for n in 0..SIXTEEN_MINUS_ONE {
            t.intern(&distinct(MAX_CLUSTER_TABLE_ENTRIES + n, SHORTEST))
                .unwrap();
        }
        assert!(
            t.intern(&distinct(2 * MAX_CLUSTER_TABLE_ENTRIES, SHORTEST))
                .is_none()
        );
        t.reclaim(&marks_of(&ids[SIXTEENTH..]));
        assert_eq!(t.pressure.refusal_threshold, 1, "a sixteenth freed");
    }

    /// A table of [`MAX_CLUSTER_TABLE_ENTRIES`] 15-byte entries, every slot
    /// then retired by a single use (generation ceiling 0), except those
    /// whose id is in `ids[..keep]`. Returns the ids it issued.
    fn exhausted_table(keep: usize) -> (ClusterTable, Vec<ClusterId>) {
        const SHORTEST: usize = 15;
        let mut t = ClusterTable::with_generation_ceiling(0);
        let ids: Vec<ClusterId> = (0..MAX_CLUSTER_TABLE_ENTRIES)
            .map(|n| t.intern(&distinct(n, SHORTEST)).unwrap())
            .collect();
        let outcome = t.reclaim(&marks_of(&ids[..keep]));
        assert_eq!(outcome.freed, MAX_CLUSTER_TABLE_ENTRIES - keep);
        assert_eq!(outcome.retired, MAX_CLUSTER_TABLE_ENTRIES - keep);
        (t, ids)
    }

    #[test]
    fn a_table_with_every_slot_retired_refuses_like_a_full_one_and_is_never_due() {
        let (mut t, ids) = exhausted_table(0);
        assert!(t.is_empty());
        assert!(t.accounting_is_consistent());
        assert_eq!(t.slot_count(), MAX_CLUSTER_TABLE_ENTRIES);
        for id in ids.iter().step_by(997) {
            assert_eq!(t.get(*id), None, "an old id still resolves to nothing");
        }

        for n in 0..200 {
            let fresh = MAX_CLUSTER_TABLE_ENTRIES + n;
            assert!(t.intern(&distinct(fresh, 15)).is_none());
            assert!(t.intern_multicell(&distinct(fresh, 300)).is_none());
            assert_eq!(
                t.reclaim_due(),
                ReclaimDue::NotDue,
                "nothing live: no sweep could free anything"
            );
        }
        assert!(t.is_empty(), "nothing was admitted");
    }

    #[test]
    fn a_table_with_retired_slots_and_a_live_entry_sweeps_a_bounded_number_of_times() {
        let (mut t, ids) = exhausted_table(1);
        assert_eq!(t.len(), 1);
        let mut sweeps = 0_usize;
        for n in 0..1000 {
            let fresh = MAX_CLUSTER_TABLE_ENTRIES + n;
            assert!(t.intern(&distinct(fresh, 15)).is_none());
            if t.reclaim_due() == ReclaimDue::Refusal {
                assert_eq!(t.reclaim(&marks_of(&ids[..1])).freed, 0);
                sweeps += 1;
                assert_eq!(
                    t.reclaim_due(),
                    ReclaimDue::NotDue,
                    "no sweep is due straight after one that freed nothing"
                );
            }
        }
        assert!(sweeps <= 10, "{sweeps} sweeps for 1000 refusals");
        assert_eq!(t.get(ids[0]), Some(distinct(0, 15).as_str()));
    }

    #[test]
    fn a_full_block_text_budget_has_room_again_after_a_sweep() {
        let mut t = ClusterTable::new();
        fill_block_text(&mut t, 64, 0);
        assert_eq!(t.multicell_byte_len(), MAX_MULTICELL_TABLE_BYTES);
        assert!(t.intern_multicell("a new block text").is_none());

        let outcome = t.reclaim(&ClusterMarks::new());
        assert_eq!(outcome.freed, 64);
        assert_eq!(t.multicell_byte_len(), 0);
        let id = t.intern_multicell("a new block text").unwrap();
        assert_eq!(t.get(id), Some("a new block text"));
        assert_eq!(t.multicell_byte_len(), "a new block text".len());
    }

    #[test]
    fn a_full_slot_vector_accepts_entries_through_freed_slots() {
        const SHORTEST: usize = 15;
        let mut t = ClusterTable::new();
        let ids: Vec<ClusterId> = (0..MAX_CLUSTER_TABLE_ENTRIES)
            .map(|n| t.intern(&distinct(n, SHORTEST)).unwrap())
            .collect();
        assert!(
            t.intern(&distinct(MAX_CLUSTER_TABLE_ENTRIES, SHORTEST))
                .is_none()
        );
        assert_eq!(t.reclaim_due(), ReclaimDue::Refusal);
        t.reclaim(&marks_of(&ids[1..]));
        let id = t
            .intern(&distinct(MAX_CLUSTER_TABLE_ENTRIES, SHORTEST))
            .unwrap();
        assert_eq!(id.index(), 0);
        assert_eq!(t.slot_count(), MAX_CLUSTER_TABLE_ENTRIES);
        assert_eq!(t.len(), MAX_CLUSTER_TABLE_ENTRIES);
    }
}
