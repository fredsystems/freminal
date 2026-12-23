// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which history of the primary screen a row number belongs to.
//!
//! Row numbers are never reused, so a consumer holding one can tell a row that
//! was evicted from the front (its number fell below the oldest retained row)
//! from one that is still there. That cannot tell *eviction* from the history
//! being *replaced*: after the scrollback is erased, or after a reset, the
//! numbers a consumer noted also fall below the new oldest row, though nothing
//! was evicted and the text they named is gone for good. Entering or leaving
//! the alternate screen swaps the history out of sight in the same way.
//! [`HistoryEpoch`] names which history a number was taken from, so such a
//! consumer can tell the two apart.

/// Identifies one history of the primary screen.
///
/// Advances when the history a scrolled-back view could be looking at is
/// erased or swapped away: the scrollback is erased, the buffer is reset, or
/// the active screen changes. It does not advance on eviction, on ordinary
/// scrolling or on a reflow, which keep the history (the row translation of a
/// reflow is recorded separately). Equal epochs mean the same history; epochs
/// are otherwise opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HistoryEpoch(u64);

impl HistoryEpoch {
    /// Move to the next history.
    pub(in crate::buffer) const fn advance(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
}
