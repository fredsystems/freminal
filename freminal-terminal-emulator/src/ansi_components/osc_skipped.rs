// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Payload-free reporting of the values one OSC sequence skipped.
//!
//! A colour sequence can carry many invalid values. They are reported once per
//! sequence, by a count in a `warn!`, with the first few distinct reason
//! classes and the sequence's length in an adjacent `debug!`. The reasons are
//! supplied by each caller as a small `Copy` type whose `Display` names the
//! class of the error only, never a byte of the offending value.

use std::fmt::Display;

/// How many distinct skip reasons one sequence logs at most.
pub(super) const MAX_LOGGED_REASONS: usize = 4;

/// The invalid values skipped in one sequence: a count, plus the first few
/// distinct reasons (bounded, so a long malformed body cannot grow it).
#[derive(Debug)]
pub(super) struct Skipped<R> {
    pub(super) count: usize,
    pub(super) reasons: Vec<R>,
}

impl<R> Default for Skipped<R> {
    fn default() -> Self {
        Self {
            count: 0,
            reasons: Vec::new(),
        }
    }
}

impl<R: Copy + PartialEq + Display> Skipped<R> {
    /// Record one skipped value.
    pub(super) fn record(&mut self, reason: R) {
        self.count += 1;
        if self.reasons.len() < MAX_LOGGED_REASONS && !self.reasons.contains(&reason) {
            self.reasons.push(reason);
        }
    }

    /// Report the skipped values of one sequence.
    ///
    /// `osc` names the sequence and `noun` what was skipped (`value(s)`,
    /// `field(s)`). One payload-free `warn!` per sequence (never one per value,
    /// so a long malformed body cannot flood the log) and one `debug!` with the
    /// reason classes and the sequence's length. The body is not repeated: an
    /// invalid value can be any text up to the OSC size cap. Nothing is logged
    /// when no value was skipped.
    pub(super) fn log(&self, osc: &str, noun: &str, raw_params: &[u8]) {
        if self.count == 0 {
            return;
        }
        let reasons = self
            .reasons
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        tracing::warn!("{osc}: {} invalid {noun} skipped", self.count);
        tracing::debug!(
            "{osc}: invalid {noun} skipped ({reasons}); sequence is {} bytes",
            raw_params.len()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_LOGGED_REASONS, Skipped};

    #[derive(Clone, Copy, PartialEq)]
    struct Reason(usize);

    impl std::fmt::Display for Reason {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "reason {}", self.0)
        }
    }

    #[test]
    fn reasons_are_bounded_and_distinct() {
        let mut skipped = Skipped::default();
        for n in 0..50 {
            skipped.record(Reason(n));
        }
        skipped.record(Reason(0));
        assert_eq!(skipped.count, 51);
        assert_eq!(skipped.reasons.len(), MAX_LOGGED_REASONS);
    }

    #[test]
    fn log_uses_the_noun_and_names_no_payload() {
        let mut skipped = Skipped::default();
        skipped.record(Reason(1));
        let events = crate::log_capture::capture(|| skipped.log("OSC 99", "field(s)", b"99;x"));
        let warns = crate::log_capture::warnings(&events);
        assert_eq!(warns.len(), 1, "{events:?}");
        assert!(warns[0].1.contains("OSC 99: 1 invalid field(s) skipped"));
        assert!(events.iter().any(|(level, text)| {
            *level == tracing::Level::DEBUG
                && text.contains("skipped (reason 1)")
                && text.contains("4 bytes")
        }));
    }

    #[test]
    fn nothing_is_logged_when_nothing_was_skipped() {
        let skipped = Skipped::<Reason>::default();
        let events = crate::log_capture::capture(|| skipped.log("OSC 99", "field(s)", b"99"));
        assert!(events.is_empty(), "{events:?}");
    }
}
