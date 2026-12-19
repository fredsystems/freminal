//! The clocks a read on an X connection is held to.
//!
//! A read thread waits against [`Deadlines`], so a peer that never answers
//! cannot hold a thread for ever. The socket wait itself is the shared
//! `fd_wait` helper.

use std::time::{Duration, Instant};

/// The two clocks a read is held to: no progress for `stall`, and no more than
/// `total` in all.
///
/// The stall clock restarts whenever something arrives; the total clock never
/// does. It is what bounds an owner that trickles data just inside the stall
/// timeout for ever.
#[derive(Debug, Clone, Copy)]
pub struct Deadlines {
    started: Instant,
    last_progress: Instant,
    stall: Duration,
    total: Duration,
}

impl Deadlines {
    /// Clocks started at `now`.
    pub const fn new(now: Instant, stall: Duration, total: Duration) -> Self {
        Self {
            started: now,
            last_progress: now,
            stall,
            total,
        }
    }

    /// Records that something arrived at `now`, restarting the stall clock.
    pub const fn progress(&mut self, now: Instant) {
        self.last_progress = now;
    }

    /// How long may still be waited at `now`: the shorter of the two clocks'
    /// remainders, or `None` when either has run out.
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        let stall_left = self
            .stall
            .checked_sub(now.saturating_duration_since(self.last_progress))?;
        let total_left = self
            .total
            .checked_sub(now.saturating_duration_since(self.started))?;
        Some(stall_left.min(total_left)).filter(|left| !left.is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPSILON: Duration = Duration::from_millis(1);
    const STALL: Duration = Duration::from_secs(2);
    const TOTAL: Duration = Duration::from_secs(60);

    #[test]
    fn a_fresh_clock_has_the_shorter_limit_left() {
        let start = Instant::now();
        let clocks = Deadlines::new(start, STALL, TOTAL);
        assert_eq!(clocks.remaining(start), Some(STALL));
    }

    #[test]
    fn the_stall_clock_expires_exactly_at_the_stall_timeout() {
        let start = Instant::now();
        let clocks = Deadlines::new(start, STALL, TOTAL);
        assert_eq!(
            clocks.remaining(start + STALL.saturating_sub(EPSILON)),
            Some(Duration::from_millis(1))
        );
        assert_eq!(clocks.remaining(start + STALL), None);
        assert_eq!(
            clocks.remaining(start + STALL + Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn progress_restarts_the_stall_clock_but_not_the_total() {
        let start = Instant::now();
        let mut clocks = Deadlines::new(start, STALL, TOTAL);
        let mut now = start;
        // Progress just inside the stall timeout, again and again.
        while now + STALL.saturating_sub(EPSILON) < start + TOTAL {
            now += STALL.saturating_sub(EPSILON);
            assert!(clocks.remaining(now).is_some(), "still within the stall");
            clocks.progress(now);
        }
        // The total clock now has less than a stall left, and wins.
        let left = clocks.remaining(now).expect("time remains");
        assert!(left < STALL, "{left:?}");
        assert_eq!(clocks.remaining(start + TOTAL), None);
    }

    #[test]
    fn the_total_clock_bounds_a_read_that_never_stalls() {
        let start = Instant::now();
        let mut clocks = Deadlines::new(start, STALL, TOTAL);
        clocks.progress(start + TOTAL.saturating_sub(EPSILON));
        assert_eq!(
            clocks.remaining(start + TOTAL.saturating_sub(EPSILON)),
            Some(Duration::from_millis(1))
        );
        assert_eq!(clocks.remaining(start + TOTAL), None);
    }

    #[test]
    fn a_clock_that_went_backwards_does_not_panic() {
        let start = Instant::now();
        let clocks = Deadlines::new(start + Duration::from_secs(5), STALL, TOTAL);
        assert_eq!(clocks.remaining(start), Some(STALL));
    }
}
