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
//! chunk cannot freeze the display: every run of held snapshots ends in a drawn
//! snapshot within the limit (twice that when a synchronized update is
//! involved). A run that reached the limit is followed by
//! [`GRAPHICS_TRANSFER_HOLD_COOLDOWN`]; a run that ends inside the limit is
//! not, so a program sending replacing transfers back to back with only a
//! moment between them can keep the screen from showing a new frame, as it
//! already can with back-to-back `?2026` blocks.
//!
//! The state machine here is pure: the caller passes the current time and the
//! transfer in progress, so every transition is testable without sleeping.

use std::time::{Duration, Instant};

use crate::terminal_handler::KittyTransferSerial;

/// The auto-resume timeout for `?2026`, in milliseconds.
///
/// A program that sets `DontDraw` and then crashes or never resets it would
/// freeze rendering indefinitely. After this long, `build_snapshot` resets the
/// mode to `Draw` (`TerminalEmulator::apply_sync_updates_timeout`; spec
/// references are in `freminal-common`'s `sync_updates` mode).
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

/// How long after a run that reached the limit no transfer is held.
///
/// Without a pause, a stream of back-to-back transfers would be held again the
/// instant a run reached the limit, and the single drawn snapshot could be
/// replaced before the GUI loaded it, leaving the screen frozen. During the
/// cooldown no snapshot is held for a transfer, so unless a synchronized update
/// holds them, drawn snapshots keep being published for longer than the GUI's
/// frame interval (more than three frames at 60 Hz and one at 20 Hz, and far
/// beyond the 4 ms PTY coalescing window), so the screen updates.
///
/// The cooldown follows only runs that reached the limit. A run that ends
/// inside the limit (its transfer completes and a drawn snapshot is built)
/// gets none, so replacing transfers sent back to back with only a moment
/// between them are held for nearly all of their duration.
///
/// Eligibility is decided when a snapshot is built. A transfer already in
/// progress at the first snapshot built during the cooldown is never held. A
/// transfer parsed during the cooldown whose first snapshot is built after the
/// cooldown has ended counts as new and may be held; no snapshot built inside
/// the cooldown is held for a transfer, which is what the cooldown is for. The
/// cooldown does not affect a synchronized update: `?2026` begun during it
/// still holds snapshots.
pub const GRAPHICS_TRANSFER_HOLD_COOLDOWN: Duration = Duration::from_millis(50);

/// Whether `?2026` is suppressing drawing for the snapshot being built.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SyncHold {
    /// Synchronized updates are suppressing drawing.
    Holding,
    /// Synchronized updates are not suppressing drawing.
    #[default]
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
    /// No transfer that replaces a stored image is in progress.
    #[default]
    Inactive,
    /// This transfer is being held back.
    Holding(KittyTransferSerial),
    /// This transfer is never held: its limit passed, or it was already open
    /// when a cooldown after a release ended.
    Released(KittyTransferSerial),
}

/// Whether the limit has released a transfer in the current run without a
/// drawn snapshot yet showing it.
///
/// A synchronized update can keep holding the frame after the graphics limit
/// fires, so the release only counts (and the cooldown only starts) at the
/// drawn snapshot that ends the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum LimitRelease {
    /// The limit has not fired in this run, or its release was already shown.
    #[default]
    NotFired,
    /// The limit fired in this run; no drawn snapshot has followed yet.
    Unpresented,
}

/// Whether the current run of held snapshots included one a graphics transfer
/// held (alone or together with a synchronized update).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum GraphicsInRun {
    /// No snapshot of the run was held for a transfer, or no run is in progress.
    #[default]
    Absent,
    /// At least one snapshot of the run was held for a transfer.
    Present,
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
    /// Until when no snapshot is held for a transfer, after a run that reached
    /// the limit ended in a drawn snapshot. A transfer is judged by the
    /// snapshot that first finds it in progress, so one first seen after this
    /// instant is held even if it was parsed earlier.
    cooldown_until: Option<Instant>,
    /// Whether the limit has fired in the current run and not yet been shown.
    limit_release: LimitRelease,
    /// Whether a transfer held any snapshot of the current run.
    graphics_in_run: GraphicsInRun,
    /// The synchronized-update state of the last decision.
    last_sync: SyncHold,
    /// How many holds the limit has released into a drawn snapshot. Monotonic.
    expiries: u64,
}

impl DrawHold {
    /// Decide whether the snapshot being built is held.
    ///
    /// `transfer` is the chunked transfer that is replacing a stored image, if
    /// any. `now` is read only when something could hold the snapshot, so the
    /// common path takes no clock reading.
    pub fn decide(
        &mut self,
        now: impl FnOnce() -> Instant,
        sync: SyncHold,
        transfer: Option<KittyTransferSerial>,
    ) -> FrameHold {
        self.last_sync = sync;
        if sync == SyncHold::Drawing
            && transfer.is_none()
            && self.limit_release == LimitRelease::NotFired
            && self.graphics_in_run == GraphicsInRun::Absent
        {
            self.graphics = GraphicsTransferHold::Inactive;
            self.run_started_at = None;
            return FrameHold::Draw;
        }
        let now = now();

        let graphics_holds = match transfer {
            None => {
                self.graphics = GraphicsTransferHold::Inactive;
                false
            }
            Some(serial) if self.graphics == GraphicsTransferHold::Released(serial) => false,
            Some(serial) if self.cooldown_until.is_some_and(|until| now < until) => {
                self.graphics = GraphicsTransferHold::Released(serial);
                false
            }
            Some(serial) => {
                let run_started_at = *self.run_started_at.get_or_insert(now);
                if now.saturating_duration_since(run_started_at) >= GRAPHICS_TRANSFER_HOLD_LIMIT {
                    self.graphics = GraphicsTransferHold::Released(serial);
                    self.limit_release = LimitRelease::Unpresented;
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
            if graphics_holds {
                self.graphics_in_run = GraphicsInRun::Present;
            }
            FrameHold::Hold
        } else {
            let run_started_at = self.run_started_at.take();
            let ran_the_full_limit = run_started_at.is_some_and(|started| {
                now.saturating_duration_since(started) >= GRAPHICS_TRANSFER_HOLD_LIMIT
            });
            if self.limit_release == LimitRelease::Unpresented {
                // The run ends here, in a drawn snapshot: this is where the
                // release becomes visible, so the count and the cooldown
                // follow it rather than the moment the limit fired.
                self.limit_release = LimitRelease::NotFired;
                self.expiries = self.expiries.wrapping_add(1);
                self.cooldown_until = now.checked_add(GRAPHICS_TRANSFER_HOLD_COOLDOWN);
            } else if self.graphics_in_run == GraphicsInRun::Present && ran_the_full_limit {
                // A transfer held part of a run that a synchronized update
                // carried past the limit: the limit never fired, but the
                // single drawn snapshot ending the run needs the same
                // protection from a transfer starting at once. Nothing was
                // released by the limit, so it is not counted.
                self.cooldown_until = now.checked_add(GRAPHICS_TRANSFER_HOLD_COOLDOWN);
            }
            self.graphics_in_run = GraphicsInRun::Absent;
            FrameHold::Draw
        }
    }

    /// Time left before the limit releases the transfer being held.
    ///
    /// `None` unless a transfer is being held, a run has started, and
    /// releasing it would let a frame be drawn: while synchronized updates
    /// still hold the frame, their own timeout is what wakes the consumer.
    /// Read-only: it never starts, advances or clears the clock.
    pub fn time_until_graphics_limit(&self, now: Instant) -> Option<Duration> {
        let GraphicsTransferHold::Holding(_) = self.graphics else {
            return None;
        };
        if self.last_sync == SyncHold::Holding {
            return None;
        }
        let run_started_at = self.run_started_at?;
        Some(
            GRAPHICS_TRANSFER_HOLD_LIMIT
                .saturating_sub(now.saturating_duration_since(run_started_at)),
        )
    }

    /// How many holds the limit has released into a drawn snapshot so far.
    pub const fn expiries(&self) -> u64 {
        self.expiries
    }

    /// Test support: age the current run and any cooldown by `by`, so the
    /// limit and the cooldown can be passed without sleeping. A clock that has
    /// not started, or that the platform cannot represent `by` earlier, is
    /// left untouched.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn backdate(&mut self, by: Duration) {
        self.run_started_at = self
            .run_started_at
            .and_then(|started_at| started_at.checked_sub(by));
        self.cooldown_until = self.cooldown_until.and_then(|until| until.checked_sub(by));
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
        assert_eq!(hold.decide(|| t, SyncHold::Drawing, None), FrameHold::Draw);
        assert_eq!(hold.time_until_graphics_limit(t), None);
        assert_eq!(hold.run_started_at, None);
    }

    #[test]
    fn first_transfer_snapshot_holds_and_starts_the_run() {
        let mut hold = DrawHold::default();
        let t = base();
        assert_eq!(
            hold.decide(|| t, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Hold
        );
        assert_eq!(hold.run_started_at, Some(t));
    }

    #[test]
    fn completion_draws_and_clears_the_run() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(|| t, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(hold.decide(|| t, SyncHold::Drawing, None), FrameHold::Draw);
        assert_eq!(hold.run_started_at, None);
        assert_eq!(hold.expiries(), 0);
    }

    #[test]
    fn limit_releases_once_and_the_same_transfer_is_not_held_again() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(|| t, SyncHold::Drawing, Some(serial(1)));
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT;
        assert_eq!(
            hold.decide(|| due, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
        assert_eq!(hold.run_started_at, None);
        // The same transfer stays released and does not count again.
        assert_eq!(
            hold.decide(|| due, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn just_under_the_limit_still_holds() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(|| t, SyncHold::Drawing, Some(serial(1)));
        let almost = t + Duration::from_millis(199);
        assert_eq!(
            hold.decide(|| almost, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Hold
        );
        assert_eq!(hold.expiries(), 0);
    }

    /// Releases transfer 1 by its limit and returns the instants of the start
    /// and of the release.
    fn released_transfer_one(hold: &mut DrawHold) -> (Instant, Instant) {
        let t = base();
        hold.decide(|| t, SyncHold::Drawing, Some(serial(1)));
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT;
        assert_eq!(
            hold.decide(|| due, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
        (t, due)
    }

    #[test]
    fn a_new_transfer_during_the_cooldown_is_not_held() {
        let mut hold = DrawHold::default();
        let (_, due) = released_transfer_one(&mut hold);
        let during = due + GRAPHICS_TRANSFER_HOLD_COOLDOWN / 2;
        assert_eq!(
            hold.decide(|| during, SyncHold::Drawing, Some(serial(2))),
            FrameHold::Draw
        );
        assert_eq!(hold.time_until_graphics_limit(during), None);
        assert_eq!(hold.run_started_at, None);
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn a_new_transfer_after_the_cooldown_holds_with_a_fresh_run() {
        let mut hold = DrawHold::default();
        let (_, due) = released_transfer_one(&mut hold);
        let after = due + GRAPHICS_TRANSFER_HOLD_COOLDOWN;
        assert_eq!(
            hold.decide(|| after, SyncHold::Drawing, Some(serial(2))),
            FrameHold::Hold
        );
        assert_eq!(hold.run_started_at, Some(after));
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn the_transfer_that_hit_the_limit_stays_released_after_the_cooldown() {
        let mut hold = DrawHold::default();
        let (_, due) = released_transfer_one(&mut hold);
        let after = due + GRAPHICS_TRANSFER_HOLD_COOLDOWN * 2;
        assert_eq!(
            hold.decide(|| after, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn a_transfer_open_through_the_cooldown_is_not_held_when_it_ends() {
        let mut hold = DrawHold::default();
        let (_, due) = released_transfer_one(&mut hold);
        let during = due + GRAPHICS_TRANSFER_HOLD_COOLDOWN / 2;
        hold.decide(|| during, SyncHold::Drawing, Some(serial(2)));
        let after = due + GRAPHICS_TRANSFER_HOLD_COOLDOWN * 2;
        assert_eq!(
            hold.decide(|| after, SyncHold::Drawing, Some(serial(2))),
            FrameHold::Draw,
            "a transfer already shown mid-way is not paused part-way through"
        );
    }

    #[test]
    fn backdate_ages_the_cooldown() {
        let mut hold = DrawHold::default();
        let (_, due) = released_transfer_one(&mut hold);
        hold.backdate(GRAPHICS_TRANSFER_HOLD_COOLDOWN);
        assert_eq!(
            hold.decide(|| due, SyncHold::Drawing, Some(serial(2))),
            FrameHold::Hold
        );
    }

    #[test]
    fn nothing_to_hold_reads_no_clock() {
        let mut hold = DrawHold::default();
        let reads = std::cell::Cell::new(0_u32);
        let clock = || {
            reads.set(reads.get() + 1);
            base()
        };
        assert_eq!(hold.decide(clock, SyncHold::Drawing, None), FrameHold::Draw);
        assert_eq!(reads.get(), 0);
        assert_eq!(hold.decide(clock, SyncHold::Holding, None), FrameHold::Hold);
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn no_graphics_wake_while_synchronized_updates_still_hold() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(|| t, SyncHold::Holding, Some(serial(1)));
        assert_eq!(
            hold.time_until_graphics_limit(t),
            None,
            "releasing the transfer would not draw a frame"
        );
        hold.decide(|| t, SyncHold::Drawing, Some(serial(1)));
        assert!(hold.time_until_graphics_limit(t).is_some());
    }

    #[test]
    fn back_to_back_transfers_hit_the_limit_from_the_first() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(|| t, SyncHold::Drawing, Some(serial(1)));
        let mid = t + GRAPHICS_TRANSFER_HOLD_LIMIT / 2;
        // The first transfer ends and the next starts, with no drawn
        // snapshot between them.
        assert_eq!(
            hold.decide(|| mid, SyncHold::Drawing, Some(serial(2))),
            FrameHold::Hold
        );
        assert_eq!(hold.run_started_at, Some(t));
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT;
        assert_eq!(
            hold.decide(|| due, SyncHold::Drawing, Some(serial(3))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn sync_alone_holds_without_touching_graphics() {
        let mut hold = DrawHold::default();
        let t = base();
        assert_eq!(hold.decide(|| t, SyncHold::Holding, None), FrameHold::Hold);
        assert_eq!(hold.graphics, GraphicsTransferHold::Inactive);
        assert_eq!(hold.time_until_graphics_limit(t), None);
        assert_eq!(hold.decide(|| t, SyncHold::Drawing, None), FrameHold::Draw);
        assert_eq!(hold.run_started_at, None);
    }

    #[test]
    fn a_run_started_by_sync_counts_toward_the_graphics_limit() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.decide(|| t, SyncHold::Holding, None);
        let later = t + Duration::from_millis(150);
        assert_eq!(
            hold.decide(|| later, SyncHold::Holding, Some(serial(1))),
            FrameHold::Hold
        );
        let due = t + GRAPHICS_TRANSFER_HOLD_LIMIT;
        // The graphics limit fires, but sync still holds this snapshot.
        assert_eq!(
            hold.decide(|| due, SyncHold::Holding, Some(serial(1))),
            FrameHold::Hold
        );
        assert_eq!(
            hold.expiries(),
            0,
            "a release no drawn snapshot shows is not counted yet"
        );
        assert_eq!(hold.graphics, GraphicsTransferHold::Released(serial(1)));
        // The drawn snapshot that ends the run counts it, once.
        let drawn = due + Duration::from_millis(10);
        assert_eq!(
            hold.decide(|| drawn, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
        hold.decide(|| drawn, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(hold.expiries(), 1);
    }

    #[test]
    fn a_run_a_synchronized_update_extended_still_ends_with_a_cooldown() {
        let ms = Duration::from_millis;
        let mut hold = DrawHold::default();
        let t0 = base();
        hold.decide(|| t0, SyncHold::Drawing, Some(serial(1)));
        hold.decide(|| t0 + ms(150), SyncHold::Holding, Some(serial(1)));
        // The limit passes under the synchronized update.
        assert_eq!(
            hold.decide(|| t0 + ms(200), SyncHold::Holding, Some(serial(1))),
            FrameHold::Hold
        );
        assert_eq!(hold.expiries(), 0);
        // The synchronized-update timeout draws one snapshot.
        assert_eq!(
            hold.decide(|| t0 + ms(350), SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 1);
        // The next transfer does not replace that snapshot with a held one.
        assert_eq!(
            hold.decide(|| t0 + ms(351), SyncHold::Drawing, Some(serial(2))),
            FrameHold::Draw
        );
        assert_eq!(
            hold.decide(|| t0 + ms(399), SyncHold::Drawing, Some(serial(2))),
            FrameHold::Draw
        );
        assert_eq!(
            hold.decide(|| t0 + ms(400), SyncHold::Drawing, Some(serial(3))),
            FrameHold::Hold,
            "holding resumes once the cooldown has passed"
        );
    }

    #[test]
    fn a_transfer_completing_under_sync_after_a_release_starts_the_cooldown_when_drawn() {
        let ms = Duration::from_millis;
        let mut hold = DrawHold::default();
        let t0 = base();
        hold.decide(|| t0, SyncHold::Drawing, Some(serial(1)));
        hold.decide(|| t0 + ms(100), SyncHold::Holding, Some(serial(1)));
        assert_eq!(
            hold.decide(|| t0 + ms(200), SyncHold::Holding, Some(serial(1))),
            FrameHold::Hold
        );
        // The transfer completes while the synchronized update still holds.
        assert_eq!(
            hold.decide(|| t0 + ms(210), SyncHold::Holding, None),
            FrameHold::Hold
        );
        assert_eq!(
            hold.decide(|| t0 + ms(300), SyncHold::Drawing, None),
            FrameHold::Draw,
            "a drawn build after a pending release reads the clock"
        );
        assert_eq!(hold.expiries(), 1);
        assert_eq!(
            hold.decide(|| t0 + ms(330), SyncHold::Drawing, Some(serial(2))),
            FrameHold::Draw
        );
        assert_eq!(
            hold.decide(|| t0 + ms(350), SyncHold::Drawing, Some(serial(3))),
            FrameHold::Hold
        );
    }

    #[test]
    fn time_until_graphics_limit_reports_the_remaining_time() {
        let mut hold = DrawHold::default();
        let t = base();
        assert_eq!(hold.time_until_graphics_limit(t), None);
        hold.decide(|| t, SyncHold::Drawing, Some(serial(1)));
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
        hold.decide(|| due, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(hold.time_until_graphics_limit(due), None);
    }

    #[test]
    fn backdate_ages_the_run() {
        let mut hold = DrawHold::default();
        let t = base();
        hold.backdate(Duration::from_secs(1));
        assert_eq!(hold.run_started_at, None);
        hold.decide(|| t, SyncHold::Drawing, Some(serial(1)));
        hold.backdate(GRAPHICS_TRANSFER_HOLD_LIMIT);
        assert_eq!(
            hold.decide(|| t, SyncHold::Drawing, Some(serial(1))),
            FrameHold::Draw
        );
    }

    #[test]
    fn a_run_a_synchronized_update_carried_past_the_limit_gets_a_cooldown_without_a_release() {
        let ms = Duration::from_millis;
        let mut hold = DrawHold::default();
        let t0 = base();
        hold.decide(|| t0, SyncHold::Drawing, Some(serial(1)));
        hold.decide(|| t0 + ms(150), SyncHold::Holding, Some(serial(1)));
        // The transfer completes under the synchronized update, so the limit
        // never fires.
        assert_eq!(
            hold.decide(|| t0 + ms(160), SyncHold::Holding, None),
            FrameHold::Hold
        );
        assert_eq!(
            hold.decide(|| t0 + ms(350), SyncHold::Drawing, None),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 0, "no limit release happened");
        assert_eq!(
            hold.decide(|| t0 + ms(351), SyncHold::Drawing, Some(serial(2))),
            FrameHold::Draw
        );
        assert_eq!(
            hold.decide(|| t0 + ms(399), SyncHold::Drawing, Some(serial(2))),
            FrameHold::Draw
        );
        assert_eq!(
            hold.decide(|| t0 + ms(400), SyncHold::Drawing, Some(serial(3))),
            FrameHold::Hold
        );
    }

    #[test]
    fn a_graphics_only_run_that_completes_inside_the_limit_gets_no_cooldown() {
        let ms = Duration::from_millis;
        let mut hold = DrawHold::default();
        let t0 = base();
        hold.decide(|| t0, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(
            hold.decide(|| t0 + ms(100), SyncHold::Drawing, None),
            FrameHold::Draw
        );
        assert_eq!(
            hold.decide(|| t0 + ms(101), SyncHold::Drawing, Some(serial(2))),
            FrameHold::Hold
        );
    }

    #[test]
    fn a_sync_only_run_longer_than_the_limit_gets_no_cooldown() {
        let ms = Duration::from_millis;
        let mut hold = DrawHold::default();
        let t0 = base();
        hold.decide(|| t0, SyncHold::Holding, None);
        assert_eq!(
            hold.decide(|| t0 + ms(250), SyncHold::Drawing, None),
            FrameHold::Draw
        );
        assert_eq!(
            hold.decide(|| t0 + ms(251), SyncHold::Drawing, Some(serial(1))),
            FrameHold::Hold,
            "no transfer was part of that run"
        );
    }

    #[test]
    fn a_transfer_first_seen_after_the_cooldown_is_held() {
        let mut hold = DrawHold::default();
        let (_, due) = released_transfer_one(&mut hold);
        // The cooldown ends at `due + COOLDOWN`. Whatever was parsed in
        // between, the first snapshot that finds serial 2 in progress is built
        // after it.
        let first_seen = due + GRAPHICS_TRANSFER_HOLD_COOLDOWN + Duration::from_millis(1);
        assert_eq!(
            hold.decide(|| first_seen, SyncHold::Drawing, Some(serial(2))),
            FrameHold::Hold
        );
    }

    #[test]
    fn a_run_that_ends_inside_the_limit_gets_no_cooldown() {
        let ms = Duration::from_millis;
        let mut hold = DrawHold::default();
        let t0 = base();
        hold.decide(|| t0, SyncHold::Drawing, Some(serial(1)));
        assert_eq!(
            hold.decide(|| t0 + ms(199), SyncHold::Drawing, None),
            FrameHold::Draw
        );
        assert_eq!(hold.expiries(), 0);
        assert_eq!(
            hold.decide(|| t0 + ms(200), SyncHold::Drawing, Some(serial(2))),
            FrameHold::Hold,
            "back-to-back transfers that each end inside the limit stay held"
        );
    }
}
