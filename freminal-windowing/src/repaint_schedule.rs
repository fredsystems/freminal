// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Per-window repaint deadlines.

use std::time::{Duration, Instant};

/// Minimum interval between *delay-scheduled* repaints — the 60fps frame
/// budget.
///
/// Every path that schedules a repaint *after a delay* (both the cross-thread
/// [`crate::UserEvent::RequestRepaintAfter`] and the same-thread
/// [`crate::WindowOp::RequestRepaintAfter`], plus egui's own
/// `frame_output.repaint_delay`) floors that delay to this value so that no
/// single source can drive the GUI faster than ~60fps while idle. (Discrete
/// *immediate* repaints — `RequestRepaint`, resize/scale/occlusion redraws —
/// are one-shot responses to real events, not continuous streams, and are
/// intentionally not throttled here.)
///
/// This closes a loophole where the cross-thread
/// [`crate::UserEvent::RequestRepaintAfter`] path (used by the PTY consumer
/// thread) accepted an unclamped sub-16ms delay and `min`'d below any
/// already-floored deadline, letting a bursty PTY output stream (btop, htop,
/// vim, less) drive ~40+ full frames/sec for a screen that visually changes
/// ~2x/sec.
pub const MIN_REPAINT_INTERVAL: Duration = Duration::from_millis(16);

/// Floor a requested repaint delay to [`MIN_REPAINT_INTERVAL`].
///
/// Pure so it can be unit-tested without a running event loop. A caller may
/// legitimately request a longer delay (e.g. a 500ms cursor-blink wake or a
/// 250ms toast-fade); those pass through unchanged. Only sub-16ms requests
/// are raised to the floor.
pub fn clamp_repaint_delay(delay: Duration) -> Duration {
    delay.max(MIN_REPAINT_INTERVAL)
}

/// The most explicit future deadlines one window keeps.
///
/// A burst of distinct requests cannot grow the schedule without limit: past
/// this count the two deadlines closest together are merged into the later
/// one. Eight is far above what the app produces (a settings debounce plus a
/// couple of follow-ups) while keeping the schedule a handful of words.
const MAX_AT_OR_AFTER_DEADLINES: usize = 8;

/// Egui's "no further frame needed" delay is `Duration::MAX`-sized; anything at
/// or beyond this is treated as "park the window" rather than scheduled.
const PARK_THRESHOLD: Duration = Duration::from_hours(1);

/// One or more at-or-after requests that fall within [`MIN_REPAINT_INTERVAL`]
/// of the group's `earliest` member and are therefore served by a single frame.
///
/// `latest` is the instant the group is scheduled for: a frame there satisfies
/// every member. `earliest` only anchors membership, so a group spans less than
/// the floor (apart from the cap merge, see
/// [`RepaintSchedule::request_at_or_after`]).
#[derive(Debug, Clone, Copy)]
struct AtOrAfterGroup {
    earliest: Instant,
    latest: Instant,
}

/// What the frame that just ran left for the *next* frame to consume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameFollowUp {
    /// Nothing was injected during the frame.
    None,
    /// Input (a clipboard paste) was injected into egui during the frame, so
    /// it sits in egui's queue for the next frame and that frame must run.
    InjectedInput,
}

/// One window's repaint deadlines, in two deliberately different kinds.
///
/// **Next-frame requests** (`next_frame`) mean "run a frame no later than
/// this". *Any* frame satisfies one, so the first frame that runs clears it.
/// Input events, the per-frame egui/app-derived delay, and the throttled PTY
/// wake are all this kind. They merge by taking the earliest, and the
/// per-frame derived deadline *replaces* the previous one instead of
/// accumulating — otherwise a blink deadline set by an earlier frame would add
/// an extra frame on top of the one the current frame asks for.
///
/// **At-or-after deadlines** (`at_or_after`) mean "run a frame at or after
/// this instant". A frame that runs *before* the instant does not satisfy one:
/// it survives until a frame runs at or after it. A settings debounce asking
/// for a frame 200ms from now must still get one even though a 16ms follow-up
/// frame runs first. They are kept sorted, deduplicated (deadlines closer
/// together than [`MIN_REPAINT_INTERVAL`] collapse into the later one, which a
/// frame at the later instant satisfies for both, measured from the group's
/// first member so a stream of requests cannot chain into one far deadline)
/// and bounded by
/// [`MAX_AT_OR_AFTER_DEADLINES`].
#[derive(Debug, Default)]
pub struct RepaintSchedule {
    next_frame: Option<Instant>,
    at_or_after: Vec<AtOrAfterGroup>,
}

impl RepaintSchedule {
    /// Ask for a frame no later than `deadline`, keeping any earlier request.
    pub fn request_next_frame(&mut self, deadline: Instant) {
        self.next_frame = Some(
            self.next_frame
                .map_or(deadline, |existing| existing.min(deadline)),
        );
    }

    /// Ask for a frame at or after `deadline`. A frame that runs earlier
    /// leaves the request in place.
    ///
    /// Requests closer together than [`MIN_REPAINT_INTERVAL`] share one
    /// [`AtOrAfterGroup`]. Membership is measured against the group's
    /// *earliest* member, so a steady stream of requests ten milliseconds
    /// apart forms a run of groups each spanning less than the floor instead
    /// of chaining into one distant deadline that delays the first request
    /// without bound. The schedule is edited in place: a call never allocates
    /// once the (at most `MAX_AT_OR_AFTER_DEADLINES + 1`) entries have been
    /// reserved.
    pub fn request_at_or_after(&mut self, deadline: Instant) {
        // `index` is the first group that starts after `deadline`; the group
        // before it (if any) starts at or before it.
        let index = self
            .at_or_after
            .partition_point(|group| group.earliest <= deadline);

        let joins_previous = index
            .checked_sub(1)
            .and_then(|previous| self.at_or_after.get_mut(previous))
            .filter(|group| deadline.duration_since(group.earliest) < MIN_REPAINT_INTERVAL);
        if let Some(group) = joins_previous {
            group.latest = group.latest.max(deadline);
            return;
        }

        if let Some(group) = self
            .at_or_after
            .get_mut(index)
            .filter(|group| group.latest.duration_since(deadline) < MIN_REPAINT_INTERVAL)
        {
            group.earliest = deadline;
            return;
        }

        self.at_or_after.insert(
            index,
            AtOrAfterGroup {
                earliest: deadline,
                latest: deadline,
            },
        );

        // Past the cap, merge the closest pair into the later deadline. This is
        // the one place a group may span more than the floor: an unbounded
        // burst has to give something up.
        while self.at_or_after.len() > MAX_AT_OR_AFTER_DEADLINES {
            let closest = (1..self.at_or_after.len())
                .min_by_key(|&i| {
                    self.at_or_after[i]
                        .latest
                        .duration_since(self.at_or_after[i - 1].latest)
                })
                .unwrap_or(1);
            let merged = self.at_or_after.remove(closest);
            self.at_or_after[closest - 1].latest = merged.latest;
        }
    }

    /// Record that a frame ran at `now`, then schedule what follows it.
    ///
    /// The frame satisfied every next-frame request, so they are all cleared,
    /// and it satisfied each at-or-after deadline at or before `now` (later
    /// ones survive). Then `effective_delay`, the frame's own derived repaint
    /// delay, *replaces* the cleared next-frame request, floored to
    /// [`MIN_REPAINT_INTERVAL`]; a delay of an hour or more means the frame
    /// needs nothing further and parks the next-frame slot.
    ///
    /// `follow_up` is applied *after* the frame's own scheduling so that input
    /// injected during the frame still gets its next frame: asking for it
    /// before the clear would erase it.
    ///
    /// Call this before applying requests queued during the frame, which
    /// belong to the schedule that follows the frame.
    pub fn finish_frame(
        &mut self,
        now: Instant,
        effective_delay: Duration,
        follow_up: FrameFollowUp,
    ) {
        self.next_frame = None;
        self.at_or_after.retain(|group| group.latest > now);

        if effective_delay < PARK_THRESHOLD {
            self.next_frame = Some(now + clamp_repaint_delay(effective_delay));
        }

        match follow_up {
            FrameFollowUp::None => {}
            FrameFollowUp::InjectedInput => self.request_next_frame(now),
        }
    }

    /// Remove every deadline at or before `now`, returning whether any was
    /// due (so the caller should request a redraw).
    ///
    /// Clearing at the wake-up rather than at the frame stops spurious
    /// wake-ups between now and the redraw's delivery from re-requesting a
    /// redraw on every pass.
    pub fn take_due(&mut self, now: Instant) -> bool {
        let next_frame_due = self.next_frame.is_some_and(|deadline| deadline <= now);
        if next_frame_due {
            self.next_frame = None;
        }
        let before = self.at_or_after.len();
        self.at_or_after.retain(|group| group.latest > now);
        next_frame_due || self.at_or_after.len() != before
    }

    /// The soonest instant the event loop must wake for this window.
    pub fn earliest(&self) -> Option<Instant> {
        let explicit = self.at_or_after.first().map(|group| group.latest);
        match (self.next_frame, explicit) {
            (Some(next), Some(explicit)) => Some(next.min(explicit)),
            (next, explicit) => next.or(explicit),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        FrameFollowUp, MAX_AT_OR_AFTER_DEADLINES, MIN_REPAINT_INTERVAL, RepaintSchedule,
        clamp_repaint_delay,
    };
    use std::time::{Duration, Instant};

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn clamp_repaint_delay_raises_sub_floor_delays_to_the_floor() {
        // The PTY consumer thread once requested an 8ms
        // repaint delay through the unclamped cross-thread path, bypassing the
        // 60fps floor and letting bursty output (btop, htop, vim, less) drive
        // the GUI past 60fps. Any sub-16ms request must now be raised.
        assert_eq!(
            clamp_repaint_delay(Duration::from_millis(8)),
            MIN_REPAINT_INTERVAL,
            "the historical 8ms bypass must be floored to 16ms"
        );
        assert_eq!(
            clamp_repaint_delay(Duration::ZERO),
            MIN_REPAINT_INTERVAL,
            "a zero-delay (immediate) request must still respect the floor"
        );
        assert_eq!(
            clamp_repaint_delay(Duration::from_millis(15)),
            MIN_REPAINT_INTERVAL,
            "just-below-floor must be raised"
        );
    }

    #[test]
    fn clamp_repaint_delay_passes_through_at_and_above_the_floor() {
        // Exactly the floor is unchanged.
        assert_eq!(
            clamp_repaint_delay(MIN_REPAINT_INTERVAL),
            MIN_REPAINT_INTERVAL
        );
        // Longer legitimate delays (cursor-blink ~500ms, toast-fade ~250ms)
        // must pass through untouched — the floor is a minimum, not a cap.
        for n in [17u64, 50, 100, 250, 500, 1000] {
            let d = Duration::from_millis(n);
            assert_eq!(
                clamp_repaint_delay(d),
                d,
                "delay {n}ms >= floor must pass through unchanged"
            );
        }
    }

    #[test]
    fn an_empty_schedule_has_no_deadline() {
        assert_eq!(RepaintSchedule::default().earliest(), None);
    }

    #[test]
    fn at_or_after_deadline_survives_a_frame_that_runs_before_it() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_next_frame(t0 + ms(16));
        schedule.request_at_or_after(t0 + ms(200));

        // The 16ms follow-up frame runs and asks for nothing further.
        schedule.finish_frame(t0 + ms(16), Duration::MAX, FrameFollowUp::None);

        assert_eq!(
            schedule.earliest(),
            Some(t0 + ms(200)),
            "a frame at 16ms must not satisfy a request for a frame at or after 200ms"
        );
    }

    #[test]
    fn at_or_after_deadline_is_dropped_by_a_frame_at_or_after_it() {
        let t0 = Instant::now();
        for frame_at in [200u64, 201, 500] {
            let mut schedule = RepaintSchedule::default();
            schedule.request_at_or_after(t0 + ms(200));
            schedule.finish_frame(t0 + ms(frame_at), Duration::MAX, FrameFollowUp::None);
            assert_eq!(
                schedule.earliest(),
                None,
                "a frame at {frame_at}ms satisfies a deadline at 200ms"
            );
        }
    }

    #[test]
    fn a_frame_drops_only_the_at_or_after_deadlines_it_satisfies() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_at_or_after(t0 + ms(100));
        schedule.request_at_or_after(t0 + ms(300));

        schedule.finish_frame(t0 + ms(150), Duration::MAX, FrameFollowUp::None);

        assert_eq!(schedule.earliest(), Some(t0 + ms(300)));
    }

    #[test]
    fn next_frame_requests_are_cleared_by_any_frame() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        // A throttled 16ms PTY wake and an input-driven immediate request.
        schedule.request_next_frame(t0 + ms(16));
        schedule.request_next_frame(t0);

        // A frame runs well before the later one would have: both are spent.
        schedule.finish_frame(t0 + ms(1), Duration::MAX, FrameFollowUp::None);

        assert_eq!(schedule.earliest(), None);
    }

    #[test]
    fn next_frame_requests_keep_the_earliest() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_next_frame(t0 + ms(500));
        schedule.request_next_frame(t0 + ms(16));
        schedule.request_next_frame(t0 + ms(100));
        assert_eq!(schedule.earliest(), Some(t0 + ms(16)));
    }

    #[test]
    fn earliest_is_the_soonest_of_both_kinds() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_at_or_after(t0 + ms(200));
        schedule.request_next_frame(t0 + ms(16));
        assert_eq!(schedule.earliest(), Some(t0 + ms(16)));

        let mut schedule = RepaintSchedule::default();
        schedule.request_at_or_after(t0 + ms(200));
        schedule.request_next_frame(t0 + ms(500));
        assert_eq!(schedule.earliest(), Some(t0 + ms(200)));

        let mut schedule = RepaintSchedule::default();
        schedule.request_at_or_after(t0 + ms(200));
        assert_eq!(schedule.earliest(), Some(t0 + ms(200)));
    }

    #[test]
    fn the_frames_own_delay_replaces_the_previous_one_instead_of_accumulating() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();

        // Frame one derives a 500ms blink deadline.
        schedule.finish_frame(t0, ms(500), FrameFollowUp::None);
        assert_eq!(schedule.earliest(), Some(t0 + ms(500)));

        // An input-driven frame at 16ms derives a fresh 500ms deadline. The
        // blink deadline from frame one must be gone, not kept alongside it:
        // keeping both would wake the window for a frame at 500ms that no
        // longer has a reason to run.
        schedule.finish_frame(t0 + ms(16), ms(500), FrameFollowUp::None);
        assert_eq!(schedule.earliest(), Some(t0 + ms(516)));

        // A frame that asks for nothing further parks the slot entirely.
        schedule.finish_frame(t0 + ms(32), Duration::MAX, FrameFollowUp::None);
        assert_eq!(schedule.earliest(), None);
    }

    #[test]
    fn the_frames_own_delay_is_floored_to_the_frame_interval() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.finish_frame(t0, Duration::ZERO, FrameFollowUp::None);
        assert_eq!(schedule.earliest(), Some(t0 + MIN_REPAINT_INTERVAL));
    }

    #[test]
    fn the_frames_own_delay_does_not_discard_an_at_or_after_deadline() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_at_or_after(t0 + ms(200));

        schedule.finish_frame(t0 + ms(16), ms(500), FrameFollowUp::None);

        // Both kinds coexist: the explicit one is the earlier wake.
        assert_eq!(schedule.earliest(), Some(t0 + ms(200)));
    }

    #[test]
    fn injected_input_schedules_the_next_frame_after_the_frames_own_scheduling() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();

        // The frame itself asked for nothing further, but it injected a paste
        // that egui has not yet seen.
        schedule.finish_frame(t0, Duration::MAX, FrameFollowUp::InjectedInput);

        assert_eq!(
            schedule.earliest(),
            Some(t0),
            "the injected paste must get its next frame immediately"
        );
    }

    #[test]
    fn injected_input_is_not_lost_when_the_frame_derives_a_later_delay() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.finish_frame(t0, ms(500), FrameFollowUp::InjectedInput);
        assert_eq!(schedule.earliest(), Some(t0));
    }

    #[test]
    fn a_request_applied_after_the_frame_survives_but_one_applied_before_is_spent() {
        // Ops queued during a frame are applied after `finish_frame`, so their
        // deadlines belong to the schedule that follows the frame.
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_next_frame(t0);
        schedule.finish_frame(t0, Duration::MAX, FrameFollowUp::None);
        assert_eq!(schedule.earliest(), None);

        schedule.request_at_or_after(t0 + ms(200));
        assert_eq!(schedule.earliest(), Some(t0 + ms(200)));
    }

    #[test]
    fn at_or_after_deadlines_closer_than_the_floor_collapse_into_the_later_one() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_at_or_after(t0 + ms(200));
        schedule.request_at_or_after(t0 + ms(210));
        schedule.request_at_or_after(t0 + ms(195));

        // One entry, at the latest of the three, so a frame there satisfies all.
        assert_eq!(schedule.earliest(), Some(t0 + ms(210)));
        schedule.finish_frame(t0 + ms(210), Duration::MAX, FrameFollowUp::None);
        assert_eq!(schedule.earliest(), None);
    }

    #[test]
    fn a_chain_of_close_requests_does_not_delay_the_first_without_bound() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        // Requests ten milliseconds apart: each is within the floor of its
        // neighbour, but the run as a whole is far longer than the floor.
        let requests: Vec<u64> = (0..=10).map(|i| 200 + i * 10).collect();
        for &at in &requests {
            schedule.request_at_or_after(t0 + ms(at));
        }

        // Frame at each scheduled wake until nothing is left, recording where
        // each fired.
        let mut fired = Vec::new();
        while let Some(next) = schedule.earliest() {
            fired.push(next);
            schedule.finish_frame(next, Duration::MAX, FrameFollowUp::None);
        }

        for &at in &requests {
            let requested = t0 + ms(at);
            let served = fired
                .iter()
                .copied()
                .find(|&fired_at| fired_at >= requested)
                .expect("every request is served by a frame at or after it");
            assert!(
                served.duration_since(requested) < MIN_REPAINT_INTERVAL,
                "request at {at}ms was served {:?} late",
                served.duration_since(requested)
            );
        }
    }

    #[test]
    fn at_or_after_deadlines_a_floor_apart_stay_distinct() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_at_or_after(t0 + ms(200));
        schedule.request_at_or_after(t0 + ms(200) + MIN_REPAINT_INTERVAL);

        schedule.finish_frame(t0 + ms(200), Duration::MAX, FrameFollowUp::None);

        assert_eq!(
            schedule.earliest(),
            Some(t0 + ms(200) + MIN_REPAINT_INTERVAL)
        );
    }

    #[test]
    fn at_or_after_deadlines_are_bounded() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        for i in 0..100u64 {
            // Far enough apart that none collapse by the floor rule.
            schedule.request_at_or_after(t0 + ms(1000 + i * 100));
        }

        // Drop them one frame at a time and count; a bounded schedule yields at
        // most the cap.
        let mut remaining = 0usize;
        let mut now = t0;
        while let Some(next) = schedule.earliest() {
            remaining += 1;
            now = next;
            schedule.finish_frame(now, Duration::MAX, FrameFollowUp::None);
        }
        assert!(
            remaining <= MAX_AT_OR_AFTER_DEADLINES,
            "kept {remaining} deadlines, cap is {MAX_AT_OR_AFTER_DEADLINES}"
        );
        // The latest requested deadline is never the one discarded.
        assert_eq!(now, t0 + ms(1000 + 99 * 100));
    }

    #[test]
    fn take_due_removes_only_due_deadlines_and_reports_them() {
        let t0 = Instant::now();
        let mut schedule = RepaintSchedule::default();
        schedule.request_next_frame(t0 + ms(16));
        schedule.request_at_or_after(t0 + ms(200));

        assert!(!schedule.take_due(t0 + ms(10)), "nothing is due yet");
        assert_eq!(schedule.earliest(), Some(t0 + ms(16)));

        assert!(schedule.take_due(t0 + ms(16)), "the next frame is due");
        assert_eq!(schedule.earliest(), Some(t0 + ms(200)));

        assert!(
            schedule.take_due(t0 + ms(250)),
            "the explicit deadline is due"
        );
        assert_eq!(schedule.earliest(), None);

        assert!(!schedule.take_due(t0 + ms(300)), "nothing left to fire");
    }
}
