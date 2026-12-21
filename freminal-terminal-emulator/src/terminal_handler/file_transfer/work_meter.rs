// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A running total of the work file-transfer jobs do, for tests and fuzzing.
//!
//! The pacing constants of the file-transfer jobs (how much a pump may read,
//! hash, copy or look at before it yields) are only worth anything if the work
//! stays under them, and no accessor shows the work a job does: it lives in a
//! streaming job inside a session's reply source. This module is the shared
//! sink the jobs add to. It is compiled only for this crate's tests and the
//! `test-utils` feature, so a normal build has no counter, no field to hold it
//! and no arithmetic to feed it.

use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

/// What a terminal's file-transfer jobs have done so far, shared by every
/// session of the terminal and kept after the session ends.
///
/// A clone counts into the same totals; [`Default`] makes a meter of its own,
/// which is what a job that was never attached to a terminal counts into.
#[derive(Debug, Clone, Default)]
pub struct WorkMeter {
    bytes: Arc<AtomicU64>,
    listing_steps: Arc<AtomicU64>,
}

impl WorkMeter {
    /// Add `amount` bytes of read, hashed, copied or written data.
    pub fn add_bytes(&self, amount: u64) {
        Self::add(&self.bytes, amount);
    }

    /// Add `amount` filesystem calls made while listing.
    pub fn add_listing_steps(&self, amount: u64) {
        Self::add(&self.listing_steps, amount);
    }

    /// The bytes added so far.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    /// The listing steps added so far.
    #[must_use]
    pub fn listing_steps(&self) -> u64 {
        self.listing_steps.load(Ordering::Relaxed)
    }

    fn add(total: &AtomicU64, amount: u64) {
        // The closure never returns `None`, so the update always applies.
        let _ = total.try_update(Ordering::Relaxed, Ordering::Relaxed, |held| {
            Some(held.saturating_add(amount))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_count_into_the_same_totals_and_a_default_meter_is_its_own() {
        let meter = WorkMeter::default();
        let clone = meter.clone();
        let separate = WorkMeter::default();

        meter.add_bytes(5);
        clone.add_bytes(7);
        clone.add_listing_steps(3);

        assert_eq!(meter.bytes(), 12);
        assert_eq!(clone.listing_steps(), 3);
        assert_eq!(separate.bytes(), 0);
        assert_eq!(separate.listing_steps(), 0);
    }

    #[test]
    fn a_total_saturates_instead_of_wrapping() {
        let meter = WorkMeter::default();

        meter.add_bytes(u64::MAX);
        meter.add_bytes(1);

        assert_eq!(meter.bytes(), u64::MAX);
    }
}
