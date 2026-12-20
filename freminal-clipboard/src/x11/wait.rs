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

/// The loop behind a read's next event: the clocks are checked first on every
/// pass, so events that keep arriving cannot hold a read open past its limits.
///
/// `poll` takes one event if one is ready, `wait` blocks for at most the given
/// time for more to arrive. `Ok(None)` means a clock ran out.
pub fn next_within<E, X>(
    clocks: &Deadlines,
    now: impl Fn() -> Instant,
    mut poll: impl FnMut() -> Result<Option<E>, X>,
    mut wait: impl FnMut(Duration) -> Result<(), X>,
) -> Result<Option<E>, X> {
    loop {
        let Some(left) = clocks.remaining(now()) else {
            return Ok(None);
        };
        if let Some(event) = poll()? {
            return Ok(Some(event));
        }
        wait(left)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPSILON: Duration = Duration::from_millis(1);
    const STALL: Duration = Duration::from_secs(2);
    const TOTAL: Duration = Duration::from_secs(60);

    #[test]
    fn events_that_never_stop_arriving_still_end_at_the_total_limit() {
        use std::cell::Cell;
        let start = Instant::now();
        let clocks = Deadlines::new(start, STALL, TOTAL);
        // Every poll finds an event and takes a second.
        let elapsed = Cell::new(Duration::ZERO);
        let result: Result<Option<()>, ()> = next_within(
            &clocks,
            || start + elapsed.get(),
            || Ok(Some(())),
            |_| Ok(()),
        );
        assert_eq!(result, Ok(Some(())), "an event ready at once is returned");
        // The clocks have run out: the ready event is not taken.
        elapsed.set(TOTAL);
        let result: Result<Option<()>, ()> = next_within(
            &clocks,
            || start + elapsed.get(),
            || {
                panic!("polled after the clocks ran out");
            },
            |_| Ok(()),
        );
        assert_eq!(result, Ok(None));
    }

    #[test]
    fn a_wait_is_bounded_by_what_the_clocks_have_left() {
        use std::cell::Cell;
        let start = Instant::now();
        let clocks = Deadlines::new(start, STALL, TOTAL);
        let elapsed = Cell::new(Duration::ZERO);
        let waited = Cell::new(Duration::ZERO);
        let result: Result<Option<()>, ()> = next_within(
            &clocks,
            || start + elapsed.get(),
            || Ok(None),
            |left| {
                waited.set(waited.get() + left);
                elapsed.set(elapsed.get() + left);
                Ok(())
            },
        );
        assert_eq!(result, Ok(None));
        assert_eq!(waited.get(), STALL, "waits the stall limit, then gives up");
    }

    #[test]
    fn steady_progress_cannot_carry_a_read_past_its_total_limit() {
        let start = Instant::now();
        let mut clocks = Deadlines::new(start, STALL, TOTAL);
        let mut now = start;
        while now < start + TOTAL {
            now += STALL / 2;
            clocks.progress(now);
        }
        assert_eq!(clocks.remaining(now), None, "stall clock was just reset");
    }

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
