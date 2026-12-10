// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Scheduling of resizes for panes that are not on screen.
//!
//! The active tab's panes follow the window live: every frame computes their
//! grids and sends a resize when one changed. Panes in other tabs are not
//! drawn, so nothing computes their grids; left alone they keep the size they
//! were spawned with and reflow on first show. This module decides *when* to
//! resize them, not how big they should be.
//!
//! A drag resize changes the window dozens of times a second. Resizing a
//! hidden pane for each change would reflow its scrollback for each one, so
//! the scheduler waits until the size has stopped changing for
//! [`SETTLE_DELAY`] and only then resizes every hidden pane once. Reflowing
//! many panes at the same moment would starve the machine, so at most a
//! batch of panes is outstanding at once; a pane is finished when its
//! published snapshot reports the grid it was sent, which also frees the slot
//! for the next waiting pane. Tabs shown most recently are served first.
//!
//! The batch is a budget shared by every window of the application, so the
//! scheduler does not know its size: the caller says how many slots are free
//! each time it polls.
//!
//! A pane that never reports the grid it was sent (a program in DECCOLM, or
//! one holding a synchronized update open) holds its slot for the whole of
//! [`IN_FLIGHT_TIMEOUT`] before the next pane may use it. That is deliberate:
//! the scheduler cannot tell a slow pane from one that will never answer, and
//! waiting out the timeout keeps the batch bound honest.
//!
//! The scheduler is a pure state machine: it holds no clock (every
//! time-dependent method takes `now`), no threads and no GUI types. The
//! caller supplies targets and observed grids and acts on the dispatches it
//! returns.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use super::pane_grid::PaneGrid;
use super::panes::PaneId;
use super::tabs::TabId;

/// How long the target sizes must stay unchanged before waiting panes are
/// resized, in response to a [`RetargetUrgency::Settle`] retarget.
pub(super) const SETTLE_DELAY: Duration = Duration::from_millis(150);

/// How long a dispatched resize may go unobserved before the pane's slot is
/// released anyway. A program in DECCOLM, or a dead PTY, never reports the
/// grid it was sent.
pub(super) const IN_FLIGHT_TIMEOUT: Duration = Duration::from_secs(1);

/// The most panes ever resized at once.
const MAX_BATCH: usize = 8;

/// The number of hidden panes that may reflow at once on a machine with
/// `cores` cores: half of them, at least one, at most [`MAX_BATCH`].
pub(super) fn batch_limit_for(cores: usize) -> usize {
    (cores / 2).clamp(1, MAX_BATCH)
}

/// [`batch_limit_for`] applied to this machine's available parallelism (one
/// core when it cannot be determined).
pub(super) fn batch_limit() -> usize {
    batch_limit_for(std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get))
}

/// Tabs in most-recently-shown order.
///
/// Recorded where a tab is actually drawn, so a tab that is switched to
/// temporarily without being shown does not count.
#[derive(Debug, Clone, Default)]
pub(super) struct TabRecency {
    /// Most recently shown first.
    order: Vec<TabId>,
}

impl TabRecency {
    /// Record that `tab` is being shown now, making it the most recent.
    pub(super) fn shown(&mut self, tab: TabId) {
        if self.order.first() == Some(&tab) {
            return;
        }
        self.order.retain(|&t| t != tab);
        self.order.insert(0, tab);
    }

    /// Forget every tab for which `keep` returns false (closed tabs).
    pub(super) fn retain(&mut self, mut keep: impl FnMut(TabId) -> bool) {
        self.order.retain(|&t| keep(t));
    }

    /// Position of `tab` in the recency order, `0` being the most recent;
    /// `None` when it has never been shown.
    pub(super) fn rank(&self, tab: TabId) -> Option<usize> {
        self.order.iter().position(|&t| t == tab)
    }
}

/// The grid one hidden pane should have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct HiddenPaneTarget {
    /// The tab the pane belongs to.
    pub(super) tab: TabId,
    /// The pane itself.
    pub(super) pane: PaneId,
    /// The grid the pane should be resized to.
    pub(super) target: PaneGrid,
    /// The grid last sent to the pane (its `last_sent_size`); `None` when no
    /// resize was ever sent.
    pub(super) last_sent: Option<PaneGrid>,
}

/// How soon a retarget's waiting panes become eligible for dispatch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RetargetUrgency {
    /// The size is still changing: wait [`SETTLE_DELAY`] after this call, and
    /// restart that wait if another retarget arrives first.
    Settle,
    /// The size is final (startup sizing): dispatch on the next poll.
    Immediate,
    /// The sizes are not moving, only the set of panes changed (a tab was
    /// switched, opened or closed): replace the waiting set but leave the
    /// current eligibility alone. A pending settle deadline keeps its instant,
    /// and a queue that is already eligible stays eligible.
    KeepEligibility,
}

/// Whether waiting panes may be dispatched yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Eligibility {
    /// Waiting panes are dispatched as slots free up.
    Eligible,
    /// Nothing is dispatched until this instant.
    SettlingUntil(Instant),
}

/// Where a tracked pane is in its resize.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EntryState {
    /// Queued; will be sent `target` when eligible and a slot is free.
    Waiting {
        /// The grid to send.
        target: PaneGrid,
    },
    /// Sent `sent` at `since`; occupies a slot until its snapshot reports
    /// `sent` or the timeout passes.
    InFlight {
        /// The grid that was sent.
        sent: PaneGrid,
        /// When it was sent.
        since: Instant,
        /// A newer target that differs from `sent`, to send once this
        /// resize completes.
        requeue: Option<PaneGrid>,
    },
}

/// One pane the scheduler is tracking.
#[derive(Debug, Clone, Copy)]
struct Entry {
    /// The tab the pane belongs to.
    tab: TabId,
    /// The pane.
    pane: PaneId,
    /// Position of this pane in the most recent target list; dispatch order
    /// within a tab and among never-shown tabs.
    order: usize,
    /// Where the pane is in its resize.
    state: EntryState,
}

/// What a [`HiddenResizeScheduler::poll`] asks its caller to do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct SchedulerStep {
    /// Panes to send a resize to now, in dispatch order.
    pub(super) dispatch: Vec<(PaneId, PaneGrid)>,
    /// The earliest instant the scheduler needs to be polled again without
    /// any other event: the earlier of the settle deadline (while panes wait
    /// on it) and the earliest in-flight timeout. `None` when idle.
    pub(super) next_wake: Option<Instant>,
}

/// Decides when each hidden pane is sent its resize.
#[derive(Debug, Clone)]
pub(super) struct HiddenResizeScheduler {
    /// Whether waiting panes may be dispatched yet.
    eligibility: Eligibility,
    /// Every waiting or in-flight pane.
    entries: Vec<Entry>,
}

impl HiddenResizeScheduler {
    /// A scheduler with nothing waiting and nothing in flight.
    pub(super) const fn new() -> Self {
        Self {
            eligibility: Eligibility::Eligible,
            entries: Vec::new(),
        }
    }

    /// Replace the waiting set with `targets`.
    ///
    /// A pane missing from `targets` stops waiting; a waiting pane is sent
    /// only its latest target. A target equal to the pane's `last_sent` is
    /// not queued. A pane already in flight keeps its slot: when its new
    /// target differs from the grid in flight it is queued again with that
    /// target once the current resize completes, otherwise nothing more is
    /// queued for it.
    ///
    /// [`RetargetUrgency::Settle`] sets the eligibility deadline to
    /// `now + SETTLE_DELAY`, restarting it on every call;
    /// [`RetargetUrgency::Immediate`] makes the queue eligible at once;
    /// [`RetargetUrgency::KeepEligibility`] changes neither. Once eligible the
    /// queue stays eligible until the next `Settle` retarget.
    pub(super) fn retarget(
        &mut self,
        now: Instant,
        targets: Vec<HiddenPaneTarget>,
        urgency: RetargetUrgency,
    ) {
        self.entries
            .retain(|entry| matches!(entry.state, EntryState::InFlight { .. }));
        for entry in &mut self.entries {
            if let EntryState::InFlight { requeue, .. } = &mut entry.state {
                *requeue = None;
            }
        }

        for (order, target) in targets.into_iter().enumerate() {
            self.apply_target(order, target);
        }

        self.eligibility = match urgency {
            RetargetUrgency::Settle => {
                Eligibility::SettlingUntil(now.checked_add(SETTLE_DELAY).unwrap_or(now))
            }
            RetargetUrgency::Immediate => Eligibility::Eligible,
            RetargetUrgency::KeepEligibility => self.eligibility,
        };
    }

    /// Fold one target into the tracked entries.
    fn apply_target(&mut self, order: usize, target: HiddenPaneTarget) {
        if let Some(entry) = self.entries.iter_mut().find(|e| e.pane == target.pane) {
            entry.tab = target.tab;
            entry.order = order;
            match &mut entry.state {
                EntryState::InFlight { sent, requeue, .. } => {
                    *requeue = (target.target != *sent).then_some(target.target);
                }
                EntryState::Waiting { target: queued } => {
                    // The same pane listed twice: the later entry wins.
                    *queued = target.target;
                }
            }
            return;
        }

        if target.last_sent == Some(target.target) {
            return;
        }
        self.entries.push(Entry {
            tab: target.tab,
            pane: target.pane,
            order,
            state: EntryState::Waiting {
                target: target.target,
            },
        });
    }

    /// Stop tracking `tab`'s panes, waiting or in flight, freeing their
    /// slots. Called when the tab becomes the active one, whose panes are
    /// then resized live.
    pub(super) fn promote(&mut self, tab: TabId) {
        self.entries.retain(|entry| entry.tab != tab);
    }

    /// Stop tracking `pane`, wherever it is (it was closed).
    pub(super) fn forget(&mut self, pane: PaneId) {
        self.entries.retain(|entry| entry.pane != pane);
    }

    /// Advance the scheduler to `now`.
    ///
    /// First, in-flight panes complete when `observed` reports the grid that
    /// was sent, or when [`IN_FLIGHT_TIMEOUT`] has passed since the dispatch;
    /// a pane `observed` reports as `None` is gone and is forgotten. Then, if
    /// the queue is eligible, at most `free_slots` waiting panes are
    /// dispatched: tabs in `recency` order (shown tabs, most recent first,
    /// then never-shown tabs in the order their targets were given), and
    /// panes within a tab in the order given.
    ///
    /// `free_slots` is how many more panes may be sent a resize right now,
    /// counting this scheduler's own in-flight panes and any other source of
    /// resizes sharing the batch. A caller that counts its own in-flight
    /// panes should call [`Self::complete_in_flight`] first, so a slot freed
    /// by a completion this frame is counted as free.
    pub(super) fn poll(
        &mut self,
        now: Instant,
        free_slots: usize,
        observed: impl Fn(PaneId) -> Option<PaneGrid>,
        recency: &TabRecency,
    ) -> SchedulerStep {
        self.complete_in_flight(now, &observed);

        if let Eligibility::SettlingUntil(deadline) = self.eligibility
            && now >= deadline
        {
            self.eligibility = Eligibility::Eligible;
        }

        let dispatch = match self.eligibility {
            Eligibility::Eligible => self.dispatch_waiting(now, free_slots, recency),
            Eligibility::SettlingUntil(_) => Vec::new(),
        };

        SchedulerStep {
            dispatch,
            next_wake: self.next_wake(),
        }
    }

    /// Release the slot of every in-flight pane that finished or timed out,
    /// moving a pane with a newer target back to waiting. Does nothing a
    /// second time at the same `now`, so [`Self::poll`] repeats it harmlessly.
    pub(super) fn complete_in_flight(
        &mut self,
        now: Instant,
        observed: &impl Fn(PaneId) -> Option<PaneGrid>,
    ) {
        self.entries.retain_mut(|entry| {
            let EntryState::InFlight {
                sent,
                since,
                requeue,
            } = entry.state
            else {
                return true;
            };
            let Some(grid) = observed(entry.pane) else {
                return false;
            };
            if grid != sent && now.saturating_duration_since(since) < IN_FLIGHT_TIMEOUT {
                return true;
            }
            match requeue {
                Some(target) => {
                    entry.state = EntryState::Waiting { target };
                    true
                }
                None => false,
            }
        });
    }

    /// Send up to `free` waiting panes, in dispatch order.
    fn dispatch_waiting(
        &mut self,
        now: Instant,
        free: usize,
        recency: &TabRecency,
    ) -> Vec<(PaneId, PaneGrid)> {
        if free == 0 || self.waiting_len() == 0 {
            return Vec::new();
        }

        // A never-shown tab sorts by where its first pane was given, so its
        // panes stay together.
        let mut first_order: HashMap<TabId, usize> = HashMap::new();
        for entry in &self.entries {
            if matches!(entry.state, EntryState::Waiting { .. }) {
                first_order
                    .entry(entry.tab)
                    .and_modify(|first| *first = (*first).min(entry.order))
                    .or_insert(entry.order);
            }
        }

        let mut candidates: Vec<usize> = self
            .entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(entry.state, EntryState::Waiting { .. }))
            .map(|(index, _)| index)
            .collect();
        candidates.sort_by_key(|&index| {
            let entry = &self.entries[index];
            recency.rank(entry.tab).map_or_else(
                || {
                    (
                        1,
                        first_order.get(&entry.tab).copied().unwrap_or(entry.order),
                        entry.order,
                    )
                },
                |rank| (0, rank, entry.order),
            )
        });
        candidates.truncate(free);

        let mut dispatch = Vec::with_capacity(candidates.len());
        for index in candidates {
            let entry = &mut self.entries[index];
            if let EntryState::Waiting { target } = entry.state {
                entry.state = EntryState::InFlight {
                    sent: target,
                    since: now,
                    requeue: None,
                };
                dispatch.push((entry.pane, target));
            }
        }
        dispatch
    }

    /// When the scheduler next needs a poll that no snapshot publish will
    /// trigger: the earlier of the settle deadline (while panes wait on it)
    /// and the earliest in-flight timeout. Taking the minimum keeps a stuck
    /// in-flight pane from being noticed late while a drag keeps the queue
    /// settling.
    fn next_wake(&self) -> Option<Instant> {
        let settle_deadline = match self.eligibility {
            Eligibility::SettlingUntil(deadline) if self.waiting_len() > 0 => Some(deadline),
            Eligibility::SettlingUntil(_) | Eligibility::Eligible => None,
        };
        let earliest_timeout = self
            .entries
            .iter()
            .filter_map(|entry| match entry.state {
                EntryState::InFlight { since, .. } => since.checked_add(IN_FLIGHT_TIMEOUT),
                EntryState::Waiting { .. } => None,
            })
            .min();
        match (settle_deadline, earliest_timeout) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Whether nothing is waiting or in flight, so a poll would dispatch
    /// nothing, free no slot and ask for no wake.
    pub(super) const fn is_idle(&self) -> bool {
        self.entries.is_empty()
    }

    /// Number of panes sent a resize and not yet finished.
    pub(super) fn in_flight_len(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.state, EntryState::InFlight { .. }))
            .count()
    }

    /// Number of panes queued and not yet sent.
    pub(super) fn waiting_len(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| matches!(entry.state, EntryState::Waiting { .. }))
            .count()
    }

    /// Whether `pane` is waiting or in flight.
    #[cfg(test)]
    pub(super) fn is_pending(&self, pane: PaneId) -> bool {
        self.entries.iter().any(|entry| entry.pane == pane)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::panes::PaneIdGenerator;

    fn grid(cols: usize, rows: usize) -> PaneGrid {
        PaneGrid { cols, rows }
    }

    fn tab(n: u64) -> TabId {
        TabId::offset(n)
    }

    fn panes(count: usize) -> Vec<PaneId> {
        let mut generator = PaneIdGenerator::default();
        (0..count).map(|_| generator.next_id()).collect()
    }

    fn target(tab: TabId, pane: PaneId, grid: PaneGrid) -> HiddenPaneTarget {
        HiddenPaneTarget {
            tab,
            pane,
            target: grid,
            last_sent: None,
        }
    }

    /// Observed grids keyed by pane; a pane absent from the map is gone.
    type Observed = HashMap<PaneId, PaneGrid>;

    /// Poll the way the caller does: complete finished panes first, then
    /// offer however many of the `batch` slots are free.
    fn poll(
        scheduler: &mut HiddenResizeScheduler,
        batch: usize,
        now: Instant,
        observed: &Observed,
        recency: &TabRecency,
    ) -> SchedulerStep {
        let grid_of = |pane: PaneId| observed.get(&pane).copied();
        scheduler.complete_in_flight(now, &grid_of);
        let free = batch.saturating_sub(scheduler.in_flight_len());
        scheduler.poll(now, free, grid_of, recency)
    }

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    fn no_dispatch() -> Vec<(PaneId, PaneGrid)> {
        Vec::new()
    }

    fn dispatched_panes(step: &SchedulerStep) -> Vec<PaneId> {
        step.dispatch.iter().map(|(pane, _)| *pane).collect()
    }

    #[test]
    fn drag_dispatches_each_pane_once_after_it_settles() {
        let base = Instant::now();
        let ids = panes(3);
        let old = grid(80, 24);
        let observed: Observed = ids.iter().map(|&p| (p, old)).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        let mut total = Vec::new();

        // Forty retargets 10 ms apart, each a different size: always inside
        // the settle window of the previous one.
        for step in 0..40_u64 {
            let size = grid(80 + usize::try_from(step).unwrap_or(0), 24);
            let targets = ids.iter().map(|&p| target(tab(1), p, size)).collect();
            scheduler.retarget(at(base, step * 10), targets, RetargetUrgency::Settle);
            let result = poll(&mut scheduler, 8, at(base, step * 10), &observed, &recency);
            total.extend(result.dispatch);
        }
        assert!(total.is_empty(), "nothing is sent while the size is moving");

        let last = grid(80 + 39, 24);
        let after = poll(
            &mut scheduler,
            8,
            at(base, 39 * 10 + 150),
            &observed,
            &recency,
        );
        assert_eq!(
            after.dispatch,
            ids.iter().map(|&p| (p, last)).collect::<Vec<_>>(),
            "every pane gets exactly one resize, to the final size"
        );

        let later = poll(
            &mut scheduler,
            8,
            at(base, 39 * 10 + 400),
            &observed,
            &recency,
        );
        assert_eq!(
            later.dispatch,
            no_dispatch(),
            "no pane is sent a second resize"
        );
    }

    #[test]
    fn nothing_is_dispatched_before_the_settle_deadline() {
        let base = Instant::now();
        let ids = panes(1);
        let observed: Observed = HashMap::from([(ids[0], grid(80, 24))]);
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            vec![target(tab(1), ids[0], grid(100, 30))],
            RetargetUrgency::Settle,
        );

        let early = poll(&mut scheduler, 4, at(base, 149), &observed, &recency);
        assert_eq!(early.dispatch, no_dispatch());
        let on_time = poll(&mut scheduler, 4, at(base, 150), &observed, &recency);
        assert_eq!(on_time.dispatch, vec![(ids[0], grid(100, 30))]);
    }

    #[test]
    fn settle_restarts_the_deadline_on_every_retarget() {
        let base = Instant::now();
        let ids = panes(1);
        let observed: Observed = HashMap::from([(ids[0], grid(80, 24))]);
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        let targets = vec![target(tab(1), ids[0], grid(100, 30))];
        scheduler.retarget(base, targets.clone(), RetargetUrgency::Settle);
        scheduler.retarget(at(base, 100), targets, RetargetUrgency::Settle);

        let first_deadline = poll(&mut scheduler, 4, at(base, 150), &observed, &recency);
        assert_eq!(first_deadline.dispatch, no_dispatch());
        let second_deadline = poll(&mut scheduler, 4, at(base, 250), &observed, &recency);
        assert_eq!(second_deadline.dispatch.len(), 1);
    }

    #[test]
    fn immediate_dispatches_on_the_first_poll() {
        let base = Instant::now();
        let ids = panes(2);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Immediate,
        );

        let step = poll(&mut scheduler, 4, base, &observed, &recency);
        assert_eq!(dispatched_panes(&step), ids);
    }

    #[test]
    fn eligible_queue_stays_eligible_until_the_next_settle() {
        let base = Instant::now();
        let ids = panes(2);
        let mut observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Immediate,
        );
        let first = poll(&mut scheduler, 1, base, &observed, &recency);
        assert_eq!(dispatched_panes(&first), vec![ids[0]]);

        // The first pane finishes much later; the second is sent at once with
        // no further settle wait.
        observed.insert(ids[0], grid(100, 30));
        let second = poll(&mut scheduler, 1, at(base, 700), &observed, &recency);
        assert_eq!(dispatched_panes(&second), vec![ids[1]]);

        // A Settle retarget defers again.
        observed.insert(ids[1], grid(100, 30));
        scheduler.retarget(
            at(base, 800),
            ids.iter()
                .map(|&p| target(tab(1), p, grid(120, 40)))
                .collect(),
            RetargetUrgency::Settle,
        );
        let deferred = poll(&mut scheduler, 1, at(base, 900), &observed, &recency);
        assert_eq!(deferred.dispatch, no_dispatch());
    }

    #[test]
    fn keep_eligibility_leaves_a_pending_settle_deadline_where_it_was() {
        let base = Instant::now();
        let ids = panes(2);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        let size = grid(100, 30);
        scheduler.retarget(
            at(base, 0),
            vec![target(tab(1), ids[0], size), target(tab(2), ids[1], size)],
            RetargetUrgency::Settle,
        );

        // Only the set of panes changes, 100 ms into the wait.
        scheduler.retarget(
            at(base, 100),
            vec![target(tab(2), ids[1], size)],
            RetargetUrgency::KeepEligibility,
        );

        let early = poll(&mut scheduler, 4, at(base, 149), &observed, &recency);
        assert_eq!(early.dispatch, no_dispatch());
        assert_eq!(
            early.next_wake,
            Some(at(base, 150)),
            "the deadline keeps the instant the Settle retarget gave it"
        );
        let due = poll(&mut scheduler, 4, at(base, 150), &observed, &recency);
        assert_eq!(dispatched_panes(&due), vec![ids[1]]);
    }

    #[test]
    fn keep_eligibility_leaves_an_eligible_queue_eligible() {
        let base = Instant::now();
        let ids = panes(3);
        let mut observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        let size = grid(100, 30);
        scheduler.retarget(
            base,
            ids.iter().map(|&p| target(tab(1), p, size)).collect(),
            RetargetUrgency::Immediate,
        );
        let first = poll(&mut scheduler, 1, base, &observed, &recency);
        assert_eq!(dispatched_panes(&first), vec![ids[0]]);

        // The set changes while a pane is still in flight.
        scheduler.retarget(
            at(base, 10),
            vec![target(tab(1), ids[1], size), target(tab(1), ids[2], size)],
            RetargetUrgency::KeepEligibility,
        );

        // As soon as the slot frees, the next pane goes: no settle wait.
        observed.insert(ids[0], size);
        let next = poll(&mut scheduler, 1, at(base, 20), &observed, &recency);
        assert_eq!(dispatched_panes(&next), vec![ids[1]]);
    }

    #[test]
    fn never_more_than_the_batch_is_in_flight() {
        let base = Instant::now();
        let ids = panes(5);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Immediate,
        );

        let first = poll(&mut scheduler, 2, base, &observed, &recency);
        assert_eq!(first.dispatch.len(), 2);
        let second = poll(&mut scheduler, 2, at(base, 10), &observed, &recency);
        assert_eq!(
            second.dispatch,
            no_dispatch(),
            "no completion, so no new slot"
        );
        assert_eq!(scheduler.in_flight_len(), 2);
        assert_eq!(scheduler.waiting_len(), 3);
    }

    #[test]
    fn poll_dispatches_at_most_the_free_slots_it_is_given() {
        let base = Instant::now();
        let ids = panes(3);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Immediate,
        );
        let grid_of = |pane: PaneId| observed.get(&pane).copied();

        let none_free = scheduler.poll(base, 0, grid_of, &recency);
        assert_eq!(
            none_free.dispatch,
            no_dispatch(),
            "no free slot, no dispatch"
        );
        assert_eq!(scheduler.waiting_len(), 3);

        let one_free = scheduler.poll(at(base, 1), 1, grid_of, &recency);
        assert_eq!(dispatched_panes(&one_free), vec![ids[0]]);

        let many_free = scheduler.poll(at(base, 2), 99, grid_of, &recency);
        assert_eq!(
            dispatched_panes(&many_free),
            vec![ids[1], ids[2]],
            "never more than are waiting"
        );
    }

    #[test]
    fn next_pane_is_dispatched_only_after_an_observed_completion() {
        let base = Instant::now();
        let ids = panes(2);
        let mut observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Immediate,
        );

        let first = poll(&mut scheduler, 1, base, &observed, &recency);
        assert_eq!(dispatched_panes(&first), vec![ids[0]]);

        let stalled = poll(&mut scheduler, 1, at(base, 50), &observed, &recency);
        assert_eq!(stalled.dispatch, no_dispatch());

        // An unrelated grid is not a completion.
        observed.insert(ids[0], grid(90, 30));
        let wrong = poll(&mut scheduler, 1, at(base, 60), &observed, &recency);
        assert_eq!(wrong.dispatch, no_dispatch());

        observed.insert(ids[0], grid(100, 30));
        let done = poll(&mut scheduler, 1, at(base, 70), &observed, &recency);
        assert_eq!(dispatched_panes(&done), vec![ids[1]]);
        assert!(!scheduler.is_pending(ids[0]));
    }

    #[test]
    fn dispatch_follows_recency_then_given_order() {
        let base = Instant::now();
        let ids = panes(7);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let mut recency = TabRecency::default();
        recency.shown(tab(1));
        recency.shown(tab(2));
        // Recency is now: tab 2, tab 1. Tabs 3 and 4 were never shown.

        let size = grid(100, 30);
        let targets = vec![
            target(tab(3), ids[0], size),
            target(tab(3), ids[1], size),
            target(tab(1), ids[2], size),
            target(tab(1), ids[3], size),
            target(tab(4), ids[4], size),
            target(tab(2), ids[5], size),
            target(tab(2), ids[6], size),
        ];
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(base, targets, RetargetUrgency::Immediate);

        let step = poll(&mut scheduler, 8, base, &observed, &recency);
        assert_eq!(
            dispatched_panes(&step),
            vec![ids[5], ids[6], ids[2], ids[3], ids[0], ids[1], ids[4]],
            "shown tabs most recent first, then never-shown tabs as given"
        );
    }

    #[test]
    fn a_full_batch_is_filled_from_the_most_recent_tab() {
        let base = Instant::now();
        let ids = panes(3);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let mut recency = TabRecency::default();
        recency.shown(tab(2));
        recency.shown(tab(1));

        let size = grid(100, 30);
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            vec![
                target(tab(2), ids[0], size),
                target(tab(2), ids[1], size),
                target(tab(1), ids[2], size),
            ],
            RetargetUrgency::Immediate,
        );

        let step = poll(&mut scheduler, 2, base, &observed, &recency);
        assert_eq!(dispatched_panes(&step), vec![ids[2], ids[0]]);
    }

    #[test]
    fn promoted_tab_leaves_the_queue_and_frees_its_slots() {
        let base = Instant::now();
        let ids = panes(3);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        let size = grid(100, 30);
        scheduler.retarget(
            base,
            vec![
                target(tab(1), ids[0], size),
                target(tab(1), ids[1], size),
                target(tab(2), ids[2], size),
            ],
            RetargetUrgency::Immediate,
        );
        let first = poll(&mut scheduler, 1, base, &observed, &recency);
        assert_eq!(dispatched_panes(&first), vec![ids[0]]);

        scheduler.promote(tab(1));
        assert!(!scheduler.is_pending(ids[0]), "in-flight pane is dropped");
        assert!(!scheduler.is_pending(ids[1]), "waiting pane is dropped");
        assert_eq!(scheduler.in_flight_len(), 0);

        let next = poll(&mut scheduler, 1, at(base, 10), &observed, &recency);
        assert_eq!(dispatched_panes(&next), vec![ids[2]]);
    }

    #[test]
    fn retarget_in_flight_requeues_once_with_the_latest_target() {
        let base = Instant::now();
        let ids = panes(1);
        let mut observed: Observed = HashMap::from([(ids[0], grid(80, 24))]);
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            vec![target(tab(1), ids[0], grid(100, 30))],
            RetargetUrgency::Immediate,
        );
        let first = poll(&mut scheduler, 4, base, &observed, &recency);
        assert_eq!(first.dispatch, vec![(ids[0], grid(100, 30))]);

        for size in [grid(110, 35), grid(120, 40)] {
            scheduler.retarget(
                at(base, 10),
                vec![target(tab(1), ids[0], size)],
                RetargetUrgency::Immediate,
            );
        }
        assert_eq!(scheduler.in_flight_len(), 1, "the slot is kept");
        assert_eq!(scheduler.waiting_len(), 0);

        observed.insert(ids[0], grid(100, 30));
        let requeued = poll(&mut scheduler, 4, at(base, 20), &observed, &recency);
        assert_eq!(
            requeued.dispatch,
            vec![(ids[0], grid(120, 40))],
            "queued again once, with the latest target"
        );

        observed.insert(ids[0], grid(120, 40));
        let done = poll(&mut scheduler, 4, at(base, 30), &observed, &recency);
        assert_eq!(done.dispatch, no_dispatch());
        assert!(!scheduler.is_pending(ids[0]));
    }

    #[test]
    fn retarget_in_flight_to_the_grid_in_flight_queues_nothing() {
        let base = Instant::now();
        let ids = panes(1);
        let mut observed: Observed = HashMap::from([(ids[0], grid(80, 24))]);
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            vec![target(tab(1), ids[0], grid(100, 30))],
            RetargetUrgency::Immediate,
        );
        poll(&mut scheduler, 4, base, &observed, &recency);

        // Moves away and back before completion: the requeue is withdrawn.
        for size in [grid(110, 35), grid(100, 30)] {
            scheduler.retarget(
                at(base, 10),
                vec![target(tab(1), ids[0], size)],
                RetargetUrgency::Immediate,
            );
        }

        observed.insert(ids[0], grid(100, 30));
        let done = poll(&mut scheduler, 4, at(base, 20), &observed, &recency);
        assert_eq!(done.dispatch, no_dispatch());
        assert!(!scheduler.is_pending(ids[0]));
    }

    #[test]
    fn retarget_replaces_the_waiting_set() {
        let base = Instant::now();
        let ids = panes(3);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Settle,
        );
        assert_eq!(scheduler.waiting_len(), 3);

        scheduler.retarget(
            at(base, 10),
            vec![target(tab(1), ids[1], grid(110, 35))],
            RetargetUrgency::Settle,
        );
        assert!(!scheduler.is_pending(ids[0]));
        assert!(scheduler.is_pending(ids[1]));
        assert!(!scheduler.is_pending(ids[2]));

        let step = poll(&mut scheduler, 8, at(base, 160), &observed, &recency);
        assert_eq!(step.dispatch, vec![(ids[1], grid(110, 35))]);
    }

    #[test]
    fn target_equal_to_last_sent_is_not_queued() {
        let base = Instant::now();
        let ids = panes(2);
        let observed: Observed = ids.iter().map(|&p| (p, grid(100, 30))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        let already = HiddenPaneTarget {
            last_sent: Some(grid(100, 30)),
            ..target(tab(1), ids[0], grid(100, 30))
        };
        let stale = HiddenPaneTarget {
            last_sent: Some(grid(80, 24)),
            ..target(tab(1), ids[1], grid(100, 30))
        };
        scheduler.retarget(base, vec![already, stale], RetargetUrgency::Immediate);

        assert!(!scheduler.is_pending(ids[0]));
        let step = poll(&mut scheduler, 8, base, &observed, &recency);
        assert_eq!(dispatched_panes(&step), vec![ids[1]]);
    }

    #[test]
    fn timeout_completes_a_pane_that_never_reports_the_target() {
        let base = Instant::now();
        let ids = panes(2);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Immediate,
        );
        let first = poll(&mut scheduler, 1, base, &observed, &recency);
        assert_eq!(dispatched_panes(&first), vec![ids[0]]);

        let almost = poll(&mut scheduler, 1, at(base, 999), &observed, &recency);
        assert_eq!(almost.dispatch, no_dispatch());
        assert!(scheduler.is_pending(ids[0]));

        let timed_out = poll(&mut scheduler, 1, at(base, 1000), &observed, &recency);
        assert_eq!(dispatched_panes(&timed_out), vec![ids[1]]);
        assert!(!scheduler.is_pending(ids[0]));
    }

    #[test]
    fn observed_none_forgets_the_pane_and_frees_its_slot() {
        let base = Instant::now();
        let ids = panes(2);
        let mut observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Immediate,
        );
        poll(&mut scheduler, 1, base, &observed, &recency);

        observed.remove(&ids[0]);
        let step = poll(&mut scheduler, 1, at(base, 10), &observed, &recency);
        assert!(!scheduler.is_pending(ids[0]));
        assert_eq!(dispatched_panes(&step), vec![ids[1]]);
    }

    #[test]
    fn forget_drops_a_pane_wherever_it_is() {
        let base = Instant::now();
        let ids = panes(2);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Immediate,
        );
        poll(&mut scheduler, 1, base, &observed, &recency);

        scheduler.forget(ids[0]);
        scheduler.forget(ids[1]);
        assert!(!scheduler.is_pending(ids[0]));
        assert!(!scheduler.is_pending(ids[1]));
        assert_eq!(scheduler.in_flight_len(), 0);
        assert_eq!(scheduler.waiting_len(), 0);
    }

    #[test]
    fn a_scheduler_is_idle_exactly_when_nothing_waits_or_is_in_flight() {
        let base = Instant::now();
        let ids = panes(1);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();
        assert!(scheduler.is_idle(), "a new scheduler tracks nothing");

        scheduler.retarget(
            base,
            vec![target(tab(1), ids[0], grid(100, 30))],
            RetargetUrgency::Settle,
        );
        assert!(!scheduler.is_idle(), "a waiting pane is work");

        poll(&mut scheduler, 1, at(base, 1_000), &observed, &recency);
        assert_eq!(scheduler.in_flight_len(), 1);
        assert!(!scheduler.is_idle(), "a pane in flight is work");

        scheduler.forget(ids[0]);
        assert!(
            scheduler.is_idle(),
            "nothing is tracked once it is forgotten"
        );
    }

    #[test]
    fn next_wake_tracks_the_settle_deadline_then_the_in_flight_timeout() {
        let base = Instant::now();
        let ids = panes(3);
        let mut observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();

        let idle = poll(&mut scheduler, 2, base, &observed, &recency);
        assert_eq!(idle.next_wake, None, "idle scheduler needs no wake");

        scheduler.retarget(
            base,
            ids.iter()
                .map(|&p| target(tab(1), p, grid(100, 30)))
                .collect(),
            RetargetUrgency::Settle,
        );
        let settling = poll(&mut scheduler, 2, at(base, 50), &observed, &recency);
        assert_eq!(settling.next_wake, Some(at(base, 150)));

        // Past the deadline two panes go out at t=200: the wake is their
        // timeout, even though a third pane still waits for a slot.
        let sent = poll(&mut scheduler, 2, at(base, 200), &observed, &recency);
        assert_eq!(sent.dispatch.len(), 2);
        assert_eq!(sent.next_wake, Some(at(base, 1200)));

        // One completes and the third goes out later; the earliest timeout
        // is still the older dispatch.
        observed.insert(ids[0], grid(100, 30));
        let third = poll(&mut scheduler, 2, at(base, 500), &observed, &recency);
        assert_eq!(dispatched_panes(&third), vec![ids[2]]);
        assert_eq!(third.next_wake, Some(at(base, 1200)));

        for &p in &ids {
            observed.insert(p, grid(100, 30));
        }
        let done = poll(&mut scheduler, 2, at(base, 600), &observed, &recency);
        assert_eq!(done.next_wake, None);
    }

    #[test]
    fn next_wake_is_the_earlier_of_settle_deadline_and_in_flight_timeout() {
        let base = Instant::now();
        let ids = panes(2);
        let observed: Observed = ids.iter().map(|&p| (p, grid(80, 24))).collect();
        let recency = TabRecency::default();
        let mut scheduler = HiddenResizeScheduler::new();

        // One pane goes out at t=0; its timeout is t=1000.
        scheduler.retarget(
            base,
            vec![target(tab(1), ids[0], grid(100, 30))],
            RetargetUrgency::Immediate,
        );
        poll(&mut scheduler, 1, base, &observed, &recency);

        // A drag keeps retargeting; the settle deadline is later than the
        // in-flight timeout, which must win.
        scheduler.retarget(
            at(base, 900),
            vec![
                target(tab(1), ids[0], grid(100, 30)),
                target(tab(1), ids[1], grid(110, 35)),
            ],
            RetargetUrgency::Settle,
        );
        let timeout_first = poll(&mut scheduler, 1, at(base, 950), &observed, &recency);
        assert_eq!(timeout_first.next_wake, Some(at(base, 1000)));

        // A pane sent at t=900 times out at t=1900, after the settle
        // deadline set at t=910, so the deadline wins.
        let mut late = HiddenResizeScheduler::new();
        late.retarget(
            at(base, 900),
            vec![target(tab(1), ids[0], grid(100, 30))],
            RetargetUrgency::Immediate,
        );
        poll(&mut late, 1, at(base, 900), &observed, &recency);
        late.retarget(
            at(base, 910),
            vec![
                target(tab(1), ids[0], grid(100, 30)),
                target(tab(1), ids[1], grid(110, 35)),
            ],
            RetargetUrgency::Settle,
        );
        let deadline_first = poll(&mut late, 1, at(base, 920), &observed, &recency);
        assert_eq!(deadline_first.next_wake, Some(at(base, 1060)));
    }

    #[test]
    fn batch_limit_for_is_half_the_cores_between_one_and_eight() {
        assert_eq!(batch_limit_for(0), 1);
        assert_eq!(batch_limit_for(1), 1);
        assert_eq!(batch_limit_for(2), 1);
        assert_eq!(batch_limit_for(3), 1);
        assert_eq!(batch_limit_for(4), 2);
        assert_eq!(batch_limit_for(16), 8);
        assert_eq!(batch_limit_for(64), 8);
    }

    #[test]
    fn batch_limit_is_within_bounds_on_this_machine() {
        assert!((1..=8).contains(&batch_limit()));
    }

    #[test]
    fn recency_orders_most_recently_shown_first() {
        let mut recency = TabRecency::default();
        assert_eq!(recency.rank(tab(1)), None);

        recency.shown(tab(1));
        recency.shown(tab(2));
        recency.shown(tab(3));
        assert_eq!(recency.rank(tab(3)), Some(0));
        assert_eq!(recency.rank(tab(2)), Some(1));
        assert_eq!(recency.rank(tab(1)), Some(2));

        recency.shown(tab(1));
        assert_eq!(recency.rank(tab(1)), Some(0));
        assert_eq!(recency.rank(tab(3)), Some(1));
        assert_eq!(recency.rank(tab(2)), Some(2));

        recency.shown(tab(1));
        assert_eq!(
            recency.rank(tab(1)),
            Some(0),
            "re-showing the front is a no-op"
        );
        assert_eq!(recency.rank(tab(3)), Some(1));
        assert_eq!(recency.rank(tab(4)), None);
    }

    #[test]
    fn recency_retain_drops_closed_tabs_and_keeps_order() {
        let mut recency = TabRecency::default();
        recency.shown(tab(1));
        recency.shown(tab(2));
        recency.shown(tab(3));

        recency.retain(|t| t != tab(2));
        assert_eq!(recency.rank(tab(3)), Some(0));
        assert_eq!(recency.rank(tab(2)), None);
        assert_eq!(recency.rank(tab(1)), Some(1));
    }
}
