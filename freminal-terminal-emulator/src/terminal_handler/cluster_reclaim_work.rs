// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The work bound on the end-of-output cluster sweep.
//!
//! A sweep scans every stored cell, so its cost grows with the scrollback, not
//! with what a program just printed. The backoff in the cluster table limits
//! how often refusals alone trigger a sweep, but a stream that alternates
//! between freeing and refusing entries keeps resetting it, and could make
//! every few-kilobyte call pay a full scan. This counter bounds the sweep by
//! work instead: the end-of-output check may sweep again only once the input
//! processed since the last sweep is at least `1 / RECLAIM_WORK_DIVISOR` of the
//! cells that sweep scanned. The cells scanned by those sweeps then total at
//! most `RECLAIM_WORK_DIVISOR` per input byte, plus one sweep.
//!
//! The idle tick is not held to the bound: it runs only at the idle cadence,
//! which is a bound of its own.

use freminal_common::buffer_states::cluster_table::RECLAIM_WORK_DIVISOR;

/// Whether enough input has been processed since the last sweep for the
/// end-of-output check to sweep again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WorkBound {
    /// At least `1 / RECLAIM_WORK_DIVISOR` of the last sweep's scan has been
    /// processed, or no sweep has run yet.
    Met,
    /// Less than that has been processed.
    Unmet,
}

/// Input processed since the last sweep and what that sweep scanned.
#[derive(Debug, Default)]
pub(super) struct ReclaimWork {
    /// Bytes handed to the emulator since the last sweep, saturating.
    bytes_since_sweep: usize,
    /// Cells the last sweep scanned. `None` until the first sweep.
    last_scanned: Option<usize>,
    /// Cells scanned by every sweep so far, for tests that bound the work a
    /// stream can force. Not compiled into production builds.
    #[cfg(any(test, feature = "test-utils"))]
    scanned_total: usize,
}

impl ReclaimWork {
    /// Count `bytes` of input. Called once per read, never per byte or cell.
    pub(super) const fn note_input(&mut self, bytes: usize) {
        self.bytes_since_sweep = self.bytes_since_sweep.saturating_add(bytes);
    }

    /// Record a sweep that scanned `scanned` cells: the input count restarts.
    pub(super) const fn note_sweep(&mut self, scanned: usize) {
        self.bytes_since_sweep = 0;
        self.last_scanned = Some(scanned);
        #[cfg(any(test, feature = "test-utils"))]
        {
            self.scanned_total = self.scanned_total.saturating_add(scanned);
        }
    }

    /// Whether the end-of-output check may sweep now.
    pub(super) const fn bound(&self) -> WorkBound {
        match self.last_scanned {
            None => WorkBound::Met,
            Some(scanned) => {
                if self.bytes_since_sweep.saturating_mul(RECLAIM_WORK_DIVISOR) >= scanned {
                    WorkBound::Met
                } else {
                    WorkBound::Unmet
                }
            }
        }
    }

    /// Cells scanned by every sweep so far.
    #[cfg(any(test, feature = "test-utils"))]
    pub(super) const fn scanned_total(&self) -> usize {
        self.scanned_total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_sweep_is_not_held_back() {
        let work = ReclaimWork::default();
        assert_eq!(work.bound(), WorkBound::Met);
    }

    #[test]
    fn a_sweep_is_held_back_until_a_divisor_th_of_its_scan_is_processed() {
        let mut work = ReclaimWork::default();
        work.note_sweep(1600);
        assert_eq!(work.bound(), WorkBound::Unmet, "nothing processed yet");

        let needed = 1600 / RECLAIM_WORK_DIVISOR;
        work.note_input(needed - 1);
        assert_eq!(work.bound(), WorkBound::Unmet, "one byte short");
        work.note_input(1);
        assert_eq!(work.bound(), WorkBound::Met, "exactly enough");
    }

    #[test]
    fn a_sweep_restarts_the_count() {
        let mut work = ReclaimWork::default();
        work.note_sweep(1600);
        work.note_input(1_000_000);
        assert_eq!(work.bound(), WorkBound::Met);
        work.note_sweep(1600);
        assert_eq!(work.bound(), WorkBound::Unmet);
    }

    #[test]
    fn a_sweep_that_scanned_nothing_never_holds_the_next_back() {
        let mut work = ReclaimWork::default();
        work.note_sweep(0);
        assert_eq!(work.bound(), WorkBound::Met);
    }

    #[test]
    fn the_count_saturates_and_the_total_accumulates() {
        let mut work = ReclaimWork::default();
        work.note_sweep(10);
        work.note_sweep(20);
        assert_eq!(work.scanned_total(), 30);
        work.note_input(usize::MAX);
        work.note_input(usize::MAX);
        assert_eq!(work.bound(), WorkBound::Met);
    }
}
