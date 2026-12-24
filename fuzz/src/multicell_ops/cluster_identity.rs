// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The identity oracle: a cluster id names the same text for as long as any
//! cell holds it.
//!
//! The cluster table frees entries nothing holds and reuses their slots, so
//! the one way a sweep can corrupt a screen is to free an entry a cell still
//! names, then let new text take the slot. The table guards against the
//! second half (a reused slot's ids differ in the raw value), so this oracle
//! holds it to that over time: it remembers the text every raw id was ever
//! seen naming, and fails when a cell holds an id that now names other text
//! ([`OracleFailure::ClusterIdReissued`]) or no text at all
//! ([`OracleFailure::ClusterIdDangling`]).

use std::collections::HashMap;

use freminal_buffer::buffer::Buffer;
use freminal_common::buffer_states::{cluster_table::ClusterLookup, tchar::TChar};

use super::oracles::OracleFailure;

/// The text every raw cluster id has been seen naming.
#[derive(Debug, Default)]
pub struct ClusterHistory {
    seen: HashMap<u32, String>,
}

impl ClusterHistory {
    /// A history with nothing seen.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record that `raw` was seen naming `text`, as a test that wants to plant
    /// a past the buffer never had does.
    #[cfg(test)]
    pub fn pretend_seen(&mut self, raw: u32, text: &str) {
        self.seen.insert(raw, text.to_owned());
    }

    /// How many distinct raw ids have been seen.
    #[cfg(test)]
    #[must_use]
    pub fn len(&self) -> usize {
        self.seen.len()
    }

    /// Whether no raw id has been seen.
    #[cfg(test)]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.seen.is_empty()
    }

    /// Check every cluster cell of `chars`, resolved through `lookup`, against
    /// what its id was seen naming, and record the ones not seen yet.
    ///
    /// # Errors
    /// Returns the first id that names other text than it did, or none.
    pub fn observe(
        &mut self,
        chars: impl IntoIterator<Item = TChar>,
        lookup: &impl ClusterLookup,
    ) -> Result<(), OracleFailure> {
        for ch in chars {
            let TChar::Cluster(id) = ch else { continue };
            let raw = id.raw();
            let Some(text) = lookup.cluster_str(id) else {
                return Err(OracleFailure::ClusterIdDangling { raw });
            };
            match self.seen.get(&raw) {
                Some(before) if before != text => {
                    return Err(OracleFailure::ClusterIdReissued { raw });
                }
                Some(_) => {}
                None => {
                    self.seen.insert(raw, text.to_owned());
                }
            }
        }
        Ok(())
    }

    /// [`Self::observe`] over every retained row of the active screen that is
    /// stored as cells. A row moved into a compressed block is not read (that
    /// would decompress it), and neither is a parked screen.
    ///
    /// # Errors
    /// Returns the first id that names other text than it did, or none.
    pub fn observe_rows(&mut self, buffer: &Buffer) -> Result<(), OracleFailure> {
        let chars = buffer
            .rows()
            .iter()
            .filter(|row| !row.is_evicted())
            .flat_map(|row| row.cells().iter().map(|cell| *cell.tchar()));
        self.observe(chars, buffer.clusters())
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::cluster_table::{ClusterMarks, ClusterTable};

    use super::*;

    fn long(tag: char) -> String {
        format!("{tag}\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\u{307}")
    }

    fn cluster_cell(table: &mut ClusterTable, text: &str) -> TChar {
        TChar::from_cluster(text, table)
    }

    #[test]
    fn an_id_that_keeps_its_text_passes_however_often_it_is_seen() {
        let mut table = ClusterTable::new();
        let cell = cluster_cell(&mut table, &long('a'));
        let mut history = ClusterHistory::new();
        for _ in 0..3 {
            assert_eq!(history.observe([cell], &table), Ok(()));
        }
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn an_id_that_names_other_text_than_it_did_is_reported() {
        // Two separate tables hand out the same raw id (slot 0, generation 0)
        // for different text, which is what a reissue after a free would be.
        let mut first = ClusterTable::new();
        let mut second = ClusterTable::new();
        let one = cluster_cell(&mut first, &long('a'));
        let other = cluster_cell(&mut second, &long('b'));
        let (TChar::Cluster(a), TChar::Cluster(b)) = (one, other) else {
            panic!("setup: both must be clusters");
        };
        assert_eq!(a.raw(), b.raw(), "setup: the same raw id");

        let mut history = ClusterHistory::new();
        assert_eq!(history.observe([one], &first), Ok(()));
        assert_eq!(
            history.observe([other], &second),
            Err(OracleFailure::ClusterIdReissued { raw: a.raw() })
        );
    }

    #[test]
    fn a_cell_whose_id_no_longer_resolves_is_reported() {
        let mut table = ClusterTable::new();
        let cell = cluster_cell(&mut table, &long('a'));
        let TChar::Cluster(id) = cell else {
            panic!("setup: a cluster");
        };
        table.reclaim(&ClusterMarks::new());
        let mut history = ClusterHistory::new();
        assert_eq!(
            history.observe([cell], &table),
            Err(OracleFailure::ClusterIdDangling { raw: id.raw() })
        );
    }

    #[test]
    fn a_slot_reused_after_a_sweep_gives_a_new_raw_id_so_the_history_stays_quiet() {
        let mut table = ClusterTable::new();
        let old = cluster_cell(&mut table, &long('a'));
        let mut history = ClusterHistory::new();
        assert_eq!(history.observe([old], &table), Ok(()));
        table.reclaim(&ClusterMarks::new());
        let new = cluster_cell(&mut table, &long('b'));
        assert_eq!(history.observe([new], &table), Ok(()));
        assert_eq!(history.len(), 2);
    }

    #[test]
    fn cells_that_are_not_clusters_are_ignored() {
        let table = ClusterTable::new();
        let mut history = ClusterHistory::new();
        let cells = [TChar::Ascii(b'a'), TChar::Space, TChar::NewLine];
        assert_eq!(history.observe(cells, &table), Ok(()));
        assert!(history.is_empty());
    }
}
