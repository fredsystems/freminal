// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! When a snapshot must not be drawn.
//!
//! Two things keep the GUI from redrawing a snapshot: a `?2026` synchronized
//! update, and a chunked kitty graphics transfer that has started but not
//! finished. In both the snapshot is still published; it carries `skip_draw`
//! and the GUI keeps its last drawn frame.
//!
//! The transfer hold exists because a retransmitted image is deleted when its
//! first chunk arrives and replaced only when its last one does. A frame drawn
//! between the two shows the image missing. The hold is bounded by
//! [`GRAPHICS_TRANSFER_HOLD_LIMIT`], so a program that never sends the final
//! chunk cannot freeze the display.
//!
//! The state machine here is pure: the caller passes the current time and the
//! transfer in progress, so every transition is testable without sleeping.

use std::time::{Duration, Instant};

use crate::terminal_handler::KittyTransferSerial;

/// The auto-resume timeout for `?2026`, in milliseconds.
///
/// If a program sets `DontDraw` but never resets it, rendering would freeze.
/// After this long, `build_snapshot` resets the mode to `Draw`.
pub const SYNC_UPDATES_TIMEOUT_MS: u64 = 200;

/// The longest a chunked graphics transfer may keep a run of snapshots from
/// being drawn.
///
/// It is the same bound freminal applies to synchronized updates: the longest
/// a program may keep the screen from updating. It is more than twenty times
/// the longest measured transfer (9 ms), so a real transfer is not cut short,
/// and short enough that a stuck transfer reads as a brief pause.
///
/// The synchronized-update timeout itself is not shared: on expiry it resets
/// the `?2026` mode, which DECRQM reports, and the graphics hold must change
/// nothing a program can observe.
pub const GRAPHICS_TRANSFER_HOLD_LIMIT: Duration = Duration::from_millis(SYNC_UPDATES_TIMEOUT_MS);

/// Whether `?2026` is suppressing drawing for the snapshot being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncHold {
    /// Synchronized updates are suppressing drawing.
    Holding,
    /// Synchronized updates are not suppressing drawing.
    Drawing,
}

/// Whether the snapshot being built may be drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameHold {
    /// Publish the snapshot with `skip_draw` set.
    Hold,
    /// Publish the snapshot to be drawn.
    Draw,
}

/// Where the graphics hold stands for the transfer currently in progress.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum GraphicsTransferHold {
    /// No display-changing transfer is in progress.
    #[default]
    Inactive,
    /// This transfer is being held back.
    Holding(KittyTransferSerial),
    /// The limit passed for this transfer; it is not held again.
    Released(KittyTransferSerial),
}

/// The hold state for one terminal emulator.
#[derive(Debug, Default)]
pub struct DrawHold {
    /// The graphics hold's state.
    graphics: GraphicsTransferHold,
    /// When the current run of held snapshots began, for either reason.
    ///
    /// Only a drawn snapshot ends a run, so back-to-back transfers cannot
    /// extend one past the limit.
    run_started_at: Option<Instant>,
    /// How many holds the limit has released. Monotonic.
    expiries: u64,
}

impl DrawHold {
    /// Decide whether the snapshot being built is held.
    ///
    /// `transfer` is the display-changing chunked transfer in progress, if any.
    pub fn decide(
        &mut self,
        now: Instant,
        sync: SyncHold,
        transfer: Option<KittyTransferSerial>,
    ) -> FrameHold {
        let graphics_holds = match transfer {
            None => {
                self.graphics = GraphicsTransferHold::Inactive;
                false
            }
            Some(serial) if self.graphics == GraphicsTransferHold::Released(serial) => false,
            Some(serial) => {
                let run_started_at = *self.run_started_at.get_or_insert(now);
                if now.saturating_duration_since(run_started_at) >= GRAPHICS_TRANSFER_HOLD_LIMIT {
                    self.graphics = GraphicsTransferHold::Released(serial);
                    self.expiries = self.expiries.wrapping_add(1);
                    tracing::debug!(
                        "Kitty graphics: transfer hold released after {} ms",
                        GRAPHICS_TRANSFER_HOLD_LIMIT.as_millis(),
                    );
                    false
                } else {
                    self.graphics = GraphicsTransferHold::Holding(serial);
                    true
                }
            }
        };

        if sync == SyncHold::Holding || graphics_holds {
            self.run_started_at.get_or_insert(now);
            FrameHold::Hold
        } else {
            self.run_started_at = None;
            FrameHold::Draw
        }
    }

    /// Time left before the limit releases the transfer being held.
    ///
    /// `None` unless a transfer is being held and a run has started. Read-only:
    /// it never starts, advances or clears the clock.
    pub fn time_until_graphics_limit(&self, now: Instant) -> Option<Duration> {
        let GraphicsTransferHold::Holding(_) = self.graphics else {
            return None;
        };
        let run_started_at = self.run_started_at?;
        Some(
            GRAPHICS_TRANSFER_HOLD_LIMIT
                .saturating_sub(now.saturating_duration_since(run_started_at)),
        )
    }

    /// How many holds the limit has released so far.
    pub const fn expiries(&self) -> u64 {
        self.expiries
    }

    /// Test support: age the current run by `by`, so the limit can be reached
    /// without sleeping. Does nothing when no run has started or the platform
    /// cannot represent an instant that far back.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn backdate(&mut self, by: Duration) {
        self.run_started_at = self
            .run_started_at
            .and_then(|started_at| started_at.checked_sub(by));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn serial(n: u64) -> KittyTransferSerial {
        KittyTransferSerial::for_test(n)
    }

    fn base() -> Instant {
        Instant::now()
    }

    #[test]
    fn inactive_draws() {
        let mut hold = DrawHold::default();
        let t = base();
        assert_eq!(hold.decide(t, SyncHold::Drawing, None), FrameHold::Draw);
        assert_eq!(hold.time_until_graphics_limit(t), None);
        assert_eq!(hold.run_started_at, None);
    }

    #[test]
    fn first_transfer_snapshot_holds_and_starts_the_run() {
        let mut hold = DrawHold::default();
        let t = base();
        assert_eq!(
            hold.decide(t, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Hold
        );
        assert_eq!(hold.run_started_at, Some(t));
    }

    #[test]
    fn completion_draws_and_clears_the_run() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(t, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(hold.decide(t, SyncHold::Drawing, None), FrameHold::Draw);
        assert_eq!(hold.run_started_at, None);
        assert_eq!(hold.expiries(), 0);
    }

    #[test]
    fn limit_releases_once_and_the_same_transfer_is_not_held_again() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(t, SyncHold::Drawing, Some(serial(1)));
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT;
        assert_eq!(
            hold.decide(due, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
        assert_eq!(hold.run_started_at, None);
        // The same transfer stays released and does not count again.
        assert_eq!(
            hold.decide(due, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn just_under_the_limit_still_holds() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(t, SyncHold::Drawing, Some(serial(1)));
        let almost = t + Duration::from_millis(199);
        assert_eq!(
            hold.decide(almost, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Hold
        );
        assert_eq!(hold.expiries(), 0);
    }

    #[test]
    fn new_transfer_after_release_holds_with_a_fresh_run() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(t, SyncHold::Drawing, Some(serial(1)));
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT;
        hold.decide(due, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(
            hold.decide(due, SyncHold::Drawing, Some(serial(2))),
            FrameHold::Hold
        );
        assert_eq!(hold.run_started_at, Some(due));
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn back_to_back_transfers_hit_the_limit_from_the_first() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(t, SyncHold::Drawing, Some(serial(1)));
        let mid = t + GRAPHICS_TRANSFER_HOLD_LIMIT / 2;
        // The first transfer ends and the next starts, with no drawn
        // snapshot between them.
        assert_eq!(
            hold.decide(mid, SyncHold::Drawing, Some(serial(2))),
            FrameHold::Hold
        );
        assert_eq!(hold.run_started_at, Some(t));
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT;
        assert_eq!(
            hold.decide(due, SyncHold::Drawing, Some(serial(3))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn sync_alone_holds_without_touching_graphics() {
        let mut hold = DrawHold::default();
        let t = base();
        assert_eq!(hold.decide(t, SyncHold::Holding, None), FrameHold::Hold);
        assert_eq!(hold.graphics, GraphicsTransferHold::Inactive);
        assert_eq!(hold.time_until_graphics_limit(t), None);
        assert_eq!(hold.decide(t, SyncHold::Drawing, None), FrameHold::Draw);
        assert_eq!(hold.run_started_at, None);
    }

    #[test]
    fn a_run_started_by_sync_counts_toward_the_graphics_limit() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(t, SyncHold::Holding, None);
        let later = t + Duration::from_millis(150);
        assert_eq!(
            hold.decide(later, SyncHold::Holding, Some(serial(1))),
            FrameHold::Hold
        );
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT;
        // The graphics limit fires, but sync still holds this snapshot.
        assert_eq!(
            hold.decide(due, SyncHold::Holding, Some(serial(1))),
            FrameHold::Hold
        );
        assert_eq!(hold.expiries(), 1);
        assert_eq!(hold.graphics, GraphicsTransferHold::Released(serial(1)));
    }

    #[test]
    fn time_until_graphics_limit_reports_the_remaining_time() {
        let mut hold = DrawHold::default();
        let t = base();
        assert_eq!(hold.time_until_graphics_limit(t), None);
        hold.decide(t, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(
            hold.time_until_graphics_limit(t),
            Some(GRAPHICS_TRANSFER_HOLD_LIMIT)
        );
        let later = t + Duration::from_millis(50);
        assert_eq!(
            hold.time_until_graphics_limit(later),
            Some(Duration::from_millis(150))
        );
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT + Duration::from_millis(5);
        assert_eq!(hold.time_until_graphics_limit(due), Some(Duration::ZERO));
        // Once released, there is nothing left to wait for.
        hold.decide(due, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(hold.time_until_graphics_limit(due), None);
    }

    #[test]
    fn backdate_ages_the_run() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.backdate(Duration::from_secs(1));
        assert_eq!(hold.run_started_at, None);
        hold.decide(t, SyncHold::Drawing, Some(serial(1)));
        hold.backdate(GRAPHICS_TRANSFER_HOLD_LIMIT);
        assert_eq!(
            hold.decide(t, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
    }
}
