// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Detects a requested frame that never arrives.
//!
//! Some platforms withhold redraw events from a window the user cannot see.
//! On Wayland, winit delivers `RedrawRequested` only once the compositor's
//! frame callback fires, and a hidden or occluded surface never gets one, so
//! a redraw that was asked for simply does not happen. Everything else the
//! event loop does (user events, `about_to_wait`) keeps running, so work that
//! only runs inside a frame stalls for as long as the window stays hidden.
//!
//! [`FrameWatchdog`] turns that silence into an observable fact. It is armed
//! when a redraw is requested and disarmed when a frame runs; if the deadline
//! passes while it is still armed, the event loop reports the withheld frame
//! so the application can do the work that must not wait for one. It knows
//! nothing about what that work is, and it holds no winit types, so it is
//! tested here with plain [`Instant`]s.

use std::time::{Duration, Instant};

/// How long a requested redraw may go unanswered before the frame is
/// considered withheld.
///
/// Three 60fps frame periods: well above the delay of a frame that is merely
/// slow on a platform that does deliver redraws to hidden windows (so it does
/// not fire for them in practice, and firing early would be harmless anyway),
/// and well below the timeouts applications give a reply they are waiting on.
pub const FRAME_WITHHELD_AFTER: Duration = Duration::from_millis(50);

/// A per-window timer: "a frame was requested; has one run yet?".
///
/// Holds at most one deadline. It fires at most once per arming, so a window
/// that keeps receiving redraw requests without frames is reported once per
/// [`FRAME_WITHHELD_AFTER`], not on every wake.
#[derive(Debug, Default, Clone, Copy)]
pub struct FrameWatchdog {
    /// The instant at which the pending request counts as withheld, or `None`
    /// when no request is outstanding.
    deadline: Option<Instant>,
}

impl FrameWatchdog {
    /// Record that a redraw was requested at `now`.
    ///
    /// Starts the clock if it is not already running. A request made while one
    /// is already outstanding keeps the existing deadline: otherwise a steady
    /// stream of requests would keep pushing it later and it would never fire.
    pub(crate) fn arm(&mut self, now: Instant) {
        if self.deadline.is_none() {
            self.deadline = Some(now + FRAME_WITHHELD_AFTER);
        }
    }

    /// Record that a frame ran: nothing is outstanding any more.
    pub(crate) const fn frame_ran(&mut self) {
        self.deadline = None;
    }

    /// Whether the outstanding request has gone unanswered past its deadline.
    ///
    /// Returns `true` exactly once per arming: it disarms on firing, so the
    /// next `true` needs a fresh [`Self::arm`].
    pub(crate) fn take_expired(&mut self, now: Instant) -> bool {
        match self.deadline {
            Some(deadline) if now >= deadline => {
                self.deadline = None;
                true
            }
            _ => false,
        }
    }

    /// The instant at which the watchdog will fire, or `None` when disarmed.
    ///
    /// The event loop folds this into its wake deadline so it wakes in time.
    pub(crate) const fn deadline(&self) -> Option<Instant> {
        self.deadline
    }
}

#[cfg(test)]
mod tests {
    use super::{FRAME_WITHHELD_AFTER, FrameWatchdog};
    use std::time::{Duration, Instant};

    #[test]
    fn a_new_watchdog_is_disarmed() {
        let mut watchdog = FrameWatchdog::default();
        assert_eq!(watchdog.deadline(), None);
        assert!(!watchdog.take_expired(Instant::now() + Duration::from_secs(60)));
    }

    #[test]
    fn arming_sets_the_deadline_one_interval_ahead() {
        let now = Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        assert_eq!(watchdog.deadline(), Some(now + FRAME_WITHHELD_AFTER));
    }

    #[test]
    fn arming_again_while_armed_keeps_the_original_deadline() {
        let now = Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        watchdog.arm(now + Duration::from_millis(30));
        assert_eq!(watchdog.deadline(), Some(now + FRAME_WITHHELD_AFTER));
    }

    #[test]
    fn a_frame_disarms_the_watchdog() {
        let now = Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        watchdog.frame_ran();
        assert_eq!(watchdog.deadline(), None);
        assert!(!watchdog.take_expired(now + FRAME_WITHHELD_AFTER * 2));
    }

    #[test]
    fn fires_at_the_deadline_and_not_before() {
        let now = Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        let deadline = now + FRAME_WITHHELD_AFTER;

        assert!(!watchdog.take_expired(now));
        let just_before = now + FRAME_WITHHELD_AFTER.saturating_sub(Duration::from_millis(1));
        assert!(!watchdog.take_expired(just_before));
        assert_eq!(
            watchdog.deadline(),
            Some(deadline),
            "an early check must not disarm it"
        );
        assert!(watchdog.take_expired(deadline));
    }

    #[test]
    fn fires_once_until_armed_again() {
        let now = Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        let late = now + FRAME_WITHHELD_AFTER * 4;

        assert!(watchdog.take_expired(late));
        assert!(!watchdog.take_expired(late));
        assert!(!watchdog.take_expired(late + FRAME_WITHHELD_AFTER));
        assert_eq!(watchdog.deadline(), None);
    }

    #[test]
    fn arming_after_firing_sets_a_fresh_deadline() {
        let now = Instant::now();
        let mut watchdog = FrameWatchdog::default();
        watchdog.arm(now);
        let fired_at = now + FRAME_WITHHELD_AFTER;
        assert!(watchdog.take_expired(fired_at));

        let rearmed_at = fired_at + Duration::from_millis(10);
        watchdog.arm(rearmed_at);
        assert_eq!(watchdog.deadline(), Some(rearmed_at + FRAME_WITHHELD_AFTER));
        assert!(!watchdog.take_expired(fired_at + FRAME_WITHHELD_AFTER));
        assert!(watchdog.take_expired(rearmed_at + FRAME_WITHHELD_AFTER));
    }
}
