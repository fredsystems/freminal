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
//! The table is append-only and deduplicated: interning the same text twice
//! yields the same id, so two `Cluster` cells are equal exactly when their
//! text is equal. It never shrinks, which is what keeps every id held anywhere
//! (cells, compacted scrollback, saved state) valid for the table's lifetime.
//!
//! # Sharing with the GUI
//!
//! The entries live in an `Arc<Vec<Arc<str>>>`. [`ClusterTable::view`](crate::buffer_states::cluster_table::ClusterTable::view) clones
//! that `Arc` into a read-only [`ClusterTableView`](crate::buffer_states::cluster_table::ClusterTableView), which is what a snapshot
//! carries to the GUI thread. Interning a new entry goes through
//! [`Arc::make_mut`](std::sync::Arc::make_mut), so while a view is outstanding the first intern copies
//! the vector of `Arc<str>` handles (never the text) and leaves the view
//! untouched: a view always resolves every id that existed when it was taken
//! and never sees later entries.

use std::collections::HashMap;
use std::sync::Arc;

use super::tchar::{CLUSTER_MAX_INDEX, ClusterId};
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
/// the entries vector and a map slot, so this bounds that per-entry overhead
/// independently of the text size. A power of two just under the text cap's
/// worst case, it binds only for clusters of 15 or 16 bytes; longer clusters
/// reach the text cap first.
pub const MAX_CLUSTER_TABLE_ENTRIES: usize = 1 << 16;

/// Resolves a [`ClusterId`] to its text.
///
/// Implemented by the writable [`ClusterTable`] (buffer side) and the read-only
/// [`ClusterTableView`] (GUI side), so text-resolution code does not care which
/// one it was handed.
pub trait ClusterLookup {
    /// The text of `id`, or `None` when the id does not name an entry.
    fn cluster_str(&self, id: ClusterId) -> Option<&str>;
}

impl<T: ClusterLookup + ?Sized> ClusterLookup for &T {
    fn cluster_str(&self, id: ClusterId) -> Option<&str> {
        (**self).cluster_str(id)
    }
}

/// The append-only, deduplicated store of long grapheme clusters.
///
/// See the [module documentation](self) for the ownership and sharing model.
#[derive(Debug, Clone, Default)]
pub struct ClusterTable {
    /// Text to id, so interning an existing cluster finds it.
    ids: HashMap<Arc<str>, ClusterId>,
    /// The entries, indexed by [`ClusterId::index`].
    entries: Arc<Vec<Arc<str>>>,
    /// Sum of the byte lengths of every entry interned through
    /// [`ClusterTable::intern`].
    bytes: usize,
    /// Sum of the byte lengths of every entry that was first interned through
    /// [`ClusterTable::intern_multicell`].
    multicell_bytes: usize,
}

impl ClusterTable {
    /// An empty table.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Intern `text` and return its id.
    ///
    /// Returns the existing id when `text` is already present (even when the
    /// table is otherwise full). Returns `None`, leaving the table unchanged,
    /// when `text` is longer than [`MAX_CLUSTER_BYTES`], when adding it would
    /// take the table past [`MAX_CLUSTER_TABLE_BYTES`], or when the entry count
    /// would no longer fit an id. The caller substitutes U+FFFD in that case.
    pub fn intern(&mut self, text: &str) -> Option<ClusterId> {
        if let Some(id) = self.ids.get(text) {
            return Some(*id);
        }
        if text.len() > MAX_CLUSTER_BYTES || self.entries.len() >= MAX_CLUSTER_TABLE_ENTRIES {
            return None;
        }
        if self.bytes.checked_add(text.len())? > MAX_CLUSTER_TABLE_BYTES {
            return None;
        }
        let id = self.push_entry(text)?;
        self.bytes += text.len();
        Some(id)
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
    /// Like every entry in this table, block text is never reclaimed: each
    /// distinct text a session draws stays counted against the budget. A
    /// program that redraws a long block with ever-changing text, such as a
    /// clock with an explicit width updating every second, eventually exhausts
    /// it, and from then on new block texts longer than an inline cluster are
    /// dropped (an ordinary cluster falls back to U+FFFD instead).
    pub fn intern_multicell(&mut self, text: &str) -> Option<ClusterId> {
        if let Some(id) = self.ids.get(text) {
            return Some(*id);
        }
        if text.is_empty()
            || text.len() > MAX_MULTICELL_TEXT_BYTES
            || self.entries.len() >= MAX_CLUSTER_TABLE_ENTRIES
        {
            return None;
        }
        if self.multicell_bytes.checked_add(text.len())? > MAX_MULTICELL_TABLE_BYTES {
            return None;
        }
        let id = self.push_entry(text)?;
        self.multicell_bytes += text.len();
        Some(id)
    }

    /// Append `text` as a new entry and return its id. Does no cap check and
    /// no byte accounting: each caller applies its own caps first and counts
    /// the bytes against its own budget after.
    fn push_entry(&mut self, text: &str) -> Option<ClusterId> {
        let index = u32::try_from(self.entries.len()).ok()?;
        if index > CLUSTER_MAX_INDEX {
            return None;
        }
        let id = ClusterId::new(index, unicode_cells::natural_width(text))?;
        let entry: Arc<str> = Arc::from(text);
        Arc::make_mut(&mut self.entries).push(Arc::clone(&entry));
        self.ids.insert(entry, id);
        Some(id)
    }

    /// The text of `id`, or `None` when the id does not name an entry.
    #[must_use]
    pub fn get(&self, id: ClusterId) -> Option<&str> {
        self.entries.get(id.index()).map(AsRef::as_ref)
    }

    /// A read-only handle that resolves every id interned so far.
    ///
    /// Cheap: it clones at most one `Arc` (none for an empty table). The view
    /// is unaffected by later interning.
    #[must_use]
    pub fn view(&self) -> ClusterTableView {
        // A table that has never interned anything has nothing to resolve, so
        // its view holds no handle at all. Most terminals never see a cluster
        // long enough to need the table, and this keeps a snapshot from paying
        // an atomic reference-count increment (and the matching decrement on
        // drop) for a view that can never resolve an id.
        if self.entries.is_empty() {
            return ClusterTableView(None);
        }
        ClusterTableView(Some(Arc::clone(&self.entries)))
    }

    /// Number of entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `true` when the table has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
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
}

impl ClusterLookup for ClusterTable {
    fn cluster_str(&self, id: ClusterId) -> Option<&str> {
        self.get(id)
    }
}

/// A read-only, cheaply cloneable view of a [`ClusterTable`]'s entries.
///
/// Carried by a terminal snapshot so the GUI can resolve the `Cluster` cells in
/// it. Clones share the same entries. A view of an empty table holds no entries
/// handle (`None`) and resolves nothing.
#[derive(Debug, Clone, Default)]
pub struct ClusterTableView(Option<Arc<Vec<Arc<str>>>>);

impl ClusterTableView {
    /// Number of entries visible through this view.
    #[must_use]
    pub fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |entries| entries.len())
    }

    /// `true` when the view has no entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl ClusterLookup for ClusterTableView {
    fn cluster_str(&self, id: ClusterId) -> Option<&str> {
        self.0.as_ref()?.get(id.index()).map(AsRef::as_ref)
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
        let id = ClusterId::new(5, CellWidth::Single).unwrap();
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
}
