// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Asynchronous clipboard copy.
//!
//! A copy is a round trip: the GUI sends `InputEvent::ExtractSelection` to the
//! PTY thread, which owns the buffer, and the PTY thread answers on the pane's
//! `clipboard_rx` channel. The GUI thread must never wait for that answer, so
//! [`CopyTracker`] records the request when it is sent and the window's frame
//! polls for the answer with `try_recv` on later frames. The poll covers every
//! pane of the window ([`poll_all_panes`]), including panes in background tabs
//! and panes hidden by a zoom: a copy must complete (and a stalled one must
//! fail) when its reply arrives or its deadline passes, not when its pane
//! next happens to be drawn.
//!
//! # Destinations
//!
//! A copy has a [`CopyDestination`]: the clipboard (an explicit Copy) or the
//! PRIMARY selection (a settled selection). The tracker keeps one in-flight
//! slot per destination, so a PRIMARY extraction never replaces an explicit
//! Copy, nor the reverse, and each slot has its own deadline.
//!
//! # Matching replies to requests
//!
//! The reply is a bare `String` with no request identity, and the PTY thread
//! answers every request, in order, on one channel. A copy that times out, or
//! is replaced by a newer one, therefore still has a reply on its way, and
//! that reply must not be mistaken for the answer to a later copy (which would
//! paste the previous selection's text). The tracker keeps a FIFO of the
//! destinations of the requests that have been sent and not yet answered. A
//! reply answers the front entry, and is that destination's answer only when
//! no later request for the same destination is still outstanding. Every other
//! reply is discarded.
//!
//! The FIFO stays small: each slot supersedes its previous request, and every
//! reply drains an entry, so it grows only by the requests sent while the PTY
//! thread is not answering, and those are user-driven.
//!
//! This relies on the reply channel never dropping a reply, which is why it is
//! unbounded (see `clipboard_channel` in `gui/pty.rs`).
//!
//! That rule orders requests within one pane. The clipboard and the PRIMARY
//! selection are shared by every pane and every window, and each pane's PTY
//! thread answers on its own schedule, so an older request to a busy pane can
//! finish after a newer one made in another pane. Writing it would replace the
//! newer text with the older. Every request is therefore stamped, when it is
//! begun, with a [`CopyGeneration`] from a process-wide counter, and
//! [`PublishedCopies`] remembers the newest generation delivered to each
//! destination. A completed copy older than that is dropped instead of
//! delivered.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;
use tracing::debug;

use crate::gui::panes::PaneId;
use crate::gui::tabs::TabManager;
use crate::gui::view_state::SelectionState;

/// How long a copy may wait for the PTY thread's reply before it is reported
/// as failed. The extraction itself is a bounded buffer walk, so a reply that
/// takes this long means the PTY thread is stalled (busy parsing a very large
/// burst of output, or gone), not that the selection is large.
pub const COPY_REPLY_TIMEOUT: Duration = Duration::from_secs(2);

/// What happens to the selection when its copy completes.
#[derive(Debug, Clone)]
pub enum SelectionAfterCopy {
    /// Leave the selection alone.
    Keep,
    /// Clear the selection, but only if it is still the one that was copied.
    /// The user may have started a new selection while the reply was in
    /// flight, and that one must survive.
    ClearIfUnchanged(SelectionState),
}

/// Where the text of a copy goes once the PTY thread has answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyDestination {
    /// The system clipboard: an explicit Copy.
    Clipboard,
    /// The PRIMARY selection: a settled selection.
    Primary,
}

/// The order in which copy requests were begun, across every pane and window
/// of the process: a later request has a greater generation.
///
/// Allocated by [`CopyTracker::begin`]. Compare generations only to decide
/// which of two requests was made first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct CopyGeneration(u64);

impl CopyGeneration {
    /// The next generation. Requests are begun on the GUI thread, so the
    /// counter only has to hand out each value once and in increasing order;
    /// it orders nothing else in memory, so `Relaxed` is enough.
    fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The copy of one destination that the pane is currently waiting for.
#[derive(Debug)]
struct InFlightCopy {
    after: SelectionAfterCopy,
    deadline: Instant,
    generation: CopyGeneration,
}

/// Result of one destination's part of a [`CopyTracker::poll`].
#[derive(Debug, PartialEq, Eq)]
pub enum CopyPoll {
    /// Nothing completed this frame.
    Quiet,
    /// The reply arrived with text to deliver to the destination.
    Copied(CopyDestination, String),
    /// No reply arrived before the deadline; the copy is abandoned.
    TimedOut(CopyDestination),
}

/// The outcomes of one [`CopyTracker::poll`], one per destination: a single
/// frame can complete both.
#[derive(Debug, PartialEq, Eq)]
pub struct CopyPolls {
    /// What happened to the clipboard copy.
    pub clipboard: CopyPoll,
    /// What happened to the PRIMARY copy.
    pub primary: CopyPoll,
}

impl CopyPolls {
    /// The outcomes that are not [`CopyPoll::Quiet`], clipboard first.
    pub fn into_outcomes(self) -> impl Iterator<Item = CopyPoll> {
        [self.clipboard, self.primary]
            .into_iter()
            .filter(|poll| *poll != CopyPoll::Quiet)
    }
}

/// The toast a copy outcome calls for. Each outcome is reported on its own:
/// a frame can complete several copies (one per pane, plus a link copied from
/// a context menu), and none of them may hide another's toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyNotice {
    /// Nothing to report.
    None,
    /// Text was copied to the clipboard.
    Copied,
    /// A copy got no reply in time.
    Failed,
}

impl From<&CopyPoll> for CopyNotice {
    /// Only explicit clipboard copies raise a toast: a PRIMARY copy happens
    /// without the user asking for it, so neither its success nor its timeout
    /// is reported.
    fn from(poll: &CopyPoll) -> Self {
        match poll {
            CopyPoll::Quiet
            | CopyPoll::Copied(CopyDestination::Primary, _)
            | CopyPoll::TimedOut(CopyDestination::Primary) => Self::None,
            CopyPoll::Copied(CopyDestination::Clipboard, _) => Self::Copied,
            CopyPoll::TimedOut(CopyDestination::Clipboard) => Self::Failed,
        }
    }
}

/// A copy that finished this frame, and the pane it belonged to.
#[derive(Debug, PartialEq, Eq)]
pub struct PaneCopyOutcome {
    /// The pane whose copy finished.
    pub pane_id: PaneId,
    /// How it finished: never [`CopyPoll::Quiet`].
    pub poll: CopyPoll,
    /// The generation of the request this outcome answers.
    pub generation: CopyGeneration,
}

/// The newest copy delivered to each destination, for the whole process.
///
/// The clipboard and the PRIMARY selection are system-wide, so one instance
/// serves every window; see "Matching replies to requests" in the module
/// documentation.
#[derive(Debug, Default)]
pub struct PublishedCopies {
    clipboard: Option<CopyGeneration>,
    primary: Option<CopyGeneration>,
}

impl PublishedCopies {
    const fn slot_mut(&mut self, destination: CopyDestination) -> &mut Option<CopyGeneration> {
        match destination {
            CopyDestination::Clipboard => &mut self.clipboard,
            CopyDestination::Primary => &mut self.primary,
        }
    }

    /// Decide whether `outcome` may be delivered.
    ///
    /// A [`CopyPoll::Copied`] that was requested before the newest copy
    /// already delivered to its destination is dropped (`None`): delivering it
    /// would replace newer text with older. Any other `Copied` is returned and
    /// becomes the newest. A [`CopyPoll::TimedOut`] writes nothing and passes
    /// through unchanged. The drop is logged without the text.
    #[must_use]
    pub fn admit(&mut self, outcome: PaneCopyOutcome) -> Option<PaneCopyOutcome> {
        let CopyPoll::Copied(destination, _) = &outcome.poll else {
            return Some(outcome);
        };
        let published = self.slot_mut(*destination);
        if published.is_some_and(|newest| newest > outcome.generation) {
            debug!(
                "dropped a {destination:?} copy from pane {} that finished after a newer one",
                outcome.pane_id
            );
            return None;
        }
        *published = Some(outcome.generation);
        Some(outcome)
    }
}

/// Per-pane state of the asynchronous copy: at most one copy per destination
/// is in flight.
#[derive(Debug, Default)]
pub struct CopyTracker {
    /// The destinations of the requests sent to the PTY thread whose reply has
    /// not been received yet, oldest first.
    outstanding: VecDeque<CopyDestination>,
    clipboard: Option<InFlightCopy>,
    primary: Option<InFlightCopy>,
}

impl CopyTracker {
    const fn slot_mut(&mut self, destination: CopyDestination) -> &mut Option<InFlightCopy> {
        match destination {
            CopyDestination::Clipboard => &mut self.clipboard,
            CopyDestination::Primary => &mut self.primary,
        }
    }

    /// Record that an `ExtractSelection` request for `destination` was just
    /// sent.
    ///
    /// Must be called right after the send, before the next [`Self::poll`],
    /// so the reply can never be seen before the request it answers. A copy
    /// already in flight for the same destination is replaced: its reply is
    /// still outstanding and is discarded when it arrives. A copy in flight
    /// for the other destination is not touched.
    pub fn begin(&mut self, destination: CopyDestination, after: SelectionAfterCopy, now: Instant) {
        self.outstanding.push_back(destination);
        *self.slot_mut(destination) = Some(InFlightCopy {
            after,
            deadline: now.checked_add(COPY_REPLY_TIMEOUT).unwrap_or(now),
            generation: CopyGeneration::next(),
        });
    }

    /// The generation of the copy in flight for `destination`, if any.
    #[must_use]
    pub fn in_flight_generation(&self, destination: CopyDestination) -> Option<CopyGeneration> {
        let slot = match destination {
            CopyDestination::Clipboard => &self.clipboard,
            CopyDestination::Primary => &self.primary,
        };
        slot.as_ref().map(|flight| flight.generation)
    }

    /// Whether a copy for either destination is waiting for its reply.
    #[must_use]
    pub const fn is_in_flight(&self) -> bool {
        self.clipboard.is_some() || self.primary.is_some()
    }

    /// Time left before the soonest in-flight copy times out, or `None` when
    /// no copy is in flight. The frame uses it to schedule a wake-up for the
    /// deadline.
    #[must_use]
    pub fn time_remaining(&self, now: Instant) -> Option<Duration> {
        [&self.clipboard, &self.primary]
            .into_iter()
            .flatten()
            .map(|flight| flight.deadline.saturating_duration_since(now))
            .min()
    }

    /// Rewrite the selection a [`SelectionAfterCopy::ClearIfUnchanged`] copy
    /// holds, when the live selection's row numbers have changed (a reflow).
    ///
    /// `remap` must be the function the live selection was rewritten with, so
    /// the later equality check between the two still holds. If it returns
    /// `None` the held selection no longer names any text: the copy becomes
    /// [`SelectionAfterCopy::Keep`], which leaves whatever selection the user
    /// has made since untouched when the copy completes. A copy that holds no
    /// selection (a PRIMARY copy never does), or none is in flight, is left
    /// alone.
    pub fn remap_held_selection(
        &mut self,
        mut remap: impl FnMut(&SelectionState) -> Option<SelectionState>,
    ) {
        for flight in [&mut self.clipboard, &mut self.primary]
            .into_iter()
            .flatten()
        {
            let SelectionAfterCopy::ClearIfUnchanged(held) = &flight.after else {
                continue;
            };
            flight.after = remap(held).map_or(
                SelectionAfterCopy::Keep,
                SelectionAfterCopy::ClearIfUnchanged,
            );
        }
    }

    /// Receive whatever replies have arrived, without blocking, and advance
    /// the in-flight copy of each destination.
    ///
    /// On a reply for an in-flight copy the selection is cleared when the
    /// copy asked for that and `selection` is still the one that was copied.
    /// An empty reply (nothing selected after all) ends the copy quietly.
    pub fn poll(
        &mut self,
        replies: &Receiver<String>,
        now: Instant,
        selection: &mut SelectionState,
    ) -> CopyPolls {
        let mut clipboard_answer = None;
        let mut primary_answer = None;
        while let Ok(text) = replies.try_recv() {
            // A reply with no request outstanding answers nothing.
            let Some(destination) = self.outstanding.pop_front() else {
                continue;
            };
            if self.outstanding.contains(&destination) {
                continue;
            }
            match destination {
                CopyDestination::Clipboard => clipboard_answer = Some(text),
                CopyDestination::Primary => primary_answer = Some(text),
            }
        }

        CopyPolls {
            clipboard: settle(
                &mut self.clipboard,
                CopyDestination::Clipboard,
                clipboard_answer,
                now,
                selection,
            ),
            primary: settle(
                &mut self.primary,
                CopyDestination::Primary,
                primary_answer,
                now,
                selection,
            ),
        }
    }
}

/// Advance one destination's in-flight copy with the answer that arrived for
/// it, if any. An answer for a slot that already timed out is discarded.
fn settle(
    slot: &mut Option<InFlightCopy>,
    destination: CopyDestination,
    answer: Option<String>,
    now: Instant,
    selection: &mut SelectionState,
) -> CopyPoll {
    if let Some(text) = answer
        && let Some(flight) = slot.take()
    {
        if text.is_empty() {
            return CopyPoll::Quiet;
        }
        if let SelectionAfterCopy::ClearIfUnchanged(requested) = &flight.after
            && same_selection(requested, selection)
        {
            selection.clear();
        }
        return CopyPoll::Copied(destination, text);
    }

    if slot.as_ref().is_some_and(|flight| now >= flight.deadline) {
        *slot = None;
        return CopyPoll::TimedOut(destination);
    }

    CopyPoll::Quiet
}

/// Poll the copy tracker of every pane in `tabs` -- the active tab's panes and
/// those of background tabs, shown or hidden -- and return the copies that
/// finished. The caller owns what completion means (the clipboard write and
/// the toast), so shown and hidden panes complete identically, and passes each
/// outcome through [`PublishedCopies::admit`] first.
pub fn poll_all_panes(tabs: &mut TabManager, now: Instant) -> Vec<PaneCopyOutcome> {
    let mut outcomes = Vec::new();
    for tab in tabs.iter_mut() {
        let Ok(panes) = tab.pane_tree.iter_panes_mut() else {
            continue;
        };
        for pane in panes {
            let view_state = &mut pane.view_state;
            // The slot a poll completes is the one in flight before it: a
            // poll never begins a request.
            let clipboard = view_state
                .copy_request
                .in_flight_generation(CopyDestination::Clipboard);
            let primary = view_state
                .copy_request
                .in_flight_generation(CopyDestination::Primary);
            let polls =
                view_state
                    .copy_request
                    .poll(&pane.clipboard_rx, now, &mut view_state.selection);
            outcomes.extend(polls.into_outcomes().filter_map(|poll| {
                let (CopyPoll::Copied(destination, _) | CopyPoll::TimedOut(destination)) = &poll
                else {
                    return None;
                };
                let generation = match destination {
                    CopyDestination::Clipboard => clipboard,
                    CopyDestination::Primary => primary,
                }?;
                Some(PaneCopyOutcome {
                    pane_id: pane.id,
                    poll,
                    generation,
                })
            }));
        }
    }
    outcomes
}

/// Time until the soonest in-flight copy among all panes in `tabs` times out,
/// or `None` when no pane has a copy in flight. The frame schedules a wake-up
/// for it so a copy whose reply never arrives still fails on time, even if its
/// pane is not on screen.
#[must_use]
pub fn earliest_copy_deadline(tabs: &TabManager, now: Instant) -> Option<Duration> {
    tabs.iter()
        .filter_map(|tab| tab.pane_tree.iter_panes().ok())
        .flatten()
        .filter_map(|pane| pane.view_state.copy_request.time_remaining(now))
        .min()
}

/// Whether two selections cover the same cells in the same shape. Endpoints
/// are logical row numbers, so they stay comparable across frames and
/// scrollback eviction.
fn same_selection(a: &SelectionState, b: &SelectionState) -> bool {
    a.anchor == b.anchor && a.end == b.end && a.shape == b.shape
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::view_state::LogicalCell;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_terminal_emulator::io::SelectionShape;

    fn selection(anchor_row: u64, end_row: u64) -> SelectionState {
        SelectionState {
            anchor: Some(LogicalCell {
                col: 0,
                row: RowNumber::new(anchor_row),
            }),
            end: Some(LogicalCell {
                col: 4,
                row: RowNumber::new(end_row),
            }),
            ..SelectionState::default()
        }
    }

    fn clear_if_unchanged(selection: &SelectionState) -> SelectionAfterCopy {
        SelectionAfterCopy::ClearIfUnchanged(selection.clone())
    }

    #[test]
    fn nothing_in_flight_polls_quietly() {
        let (_tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);

        assert_eq!(
            tracker.poll(&rx, Instant::now(), &mut sel).clipboard,
            CopyPoll::Quiet
        );
        assert!(!tracker.is_in_flight());
        assert_eq!(tracker.time_remaining(Instant::now()), None);
    }

    #[test]
    fn remapping_the_held_selection_keeps_the_copy_matching_the_remapped_live_one() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        tracker.begin(
            CopyDestination::Clipboard,
            clear_if_unchanged(&sel),
            Instant::now(),
        );

        // Both are renumbered by the same function, as a reflow does.
        let renumber = |s: &SelectionState| {
            let mut moved = s.clone();
            moved.anchor = s.anchor.map(|c| LogicalCell {
                row: RowNumber::new(50),
                ..c
            });
            Some(moved)
        };
        sel = renumber(&sel).unwrap();
        tracker.remap_held_selection(renumber);

        tx.send("hello".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, Instant::now(), &mut sel).clipboard,
            CopyPoll::Copied(CopyDestination::Clipboard, "hello".to_owned())
        );
        assert!(!sel.has_selection(), "the renumbered selection is cleared");
    }

    #[test]
    fn a_held_selection_that_cannot_be_remapped_no_longer_clears_anything() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        tracker.begin(
            CopyDestination::Clipboard,
            clear_if_unchanged(&sel),
            Instant::now(),
        );

        tracker.remap_held_selection(|_| None);

        tx.send("hello".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, Instant::now(), &mut sel).clipboard,
            CopyPoll::Copied(CopyDestination::Clipboard, "hello".to_owned())
        );
        assert!(
            sel.has_selection(),
            "the copy no longer holds the selection, so it clears nothing"
        );
    }

    #[test]
    fn remapping_with_no_copy_in_flight_or_a_kept_selection_does_nothing() {
        let mut tracker = CopyTracker::default();
        tracker.remap_held_selection(|_| panic!("nothing is held"));
        tracker.begin(
            CopyDestination::Clipboard,
            SelectionAfterCopy::Keep,
            Instant::now(),
        );
        tracker.remap_held_selection(|_| panic!("a kept selection is not held"));
        assert!(tracker.is_in_flight());
    }

    #[test]
    fn slow_reply_completes_on_a_later_poll_without_blocking() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);

        // The reply has not arrived: the poll returns at once with the copy
        // still in flight and the selection untouched.
        assert_eq!(tracker.poll(&rx, t0, &mut sel).clipboard, CopyPoll::Quiet);
        assert!(tracker.is_in_flight());
        assert!(sel.has_selection());
        assert_eq!(tracker.time_remaining(t0), Some(COPY_REPLY_TIMEOUT));

        // It arrives later; the next poll completes the copy.
        tx.send("hello".to_owned()).unwrap();
        assert_eq!(
            tracker
                .poll(&rx, t0 + Duration::from_millis(500), &mut sel)
                .clipboard,
            CopyPoll::Copied(CopyDestination::Clipboard, "hello".to_owned())
        );
        assert!(!tracker.is_in_flight());
        assert!(!sel.has_selection(), "an unchanged selection is cleared");
    }

    #[test]
    fn late_reply_of_a_timed_out_copy_is_not_applied_to_the_next_copy() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();

        // First copy times out.
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        assert_eq!(
            tracker
                .poll(&rx, t0 + COPY_REPLY_TIMEOUT, &mut sel)
                .clipboard,
            CopyPoll::TimedOut(CopyDestination::Clipboard)
        );

        // A second copy is requested; then the first one's late reply and the
        // second one's reply arrive, in request order.
        let t1 = t0 + Duration::from_secs(5);
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t1);
        tx.send("first selection".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t1, &mut sel).clipboard,
            CopyPoll::Quiet,
            "the stale reply must not complete the second copy"
        );
        assert!(tracker.is_in_flight());

        tx.send("second selection".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t1, &mut sel).clipboard,
            CopyPoll::Copied(CopyDestination::Clipboard, "second selection".to_owned())
        );
    }

    #[test]
    fn stale_and_current_replies_in_one_poll_yield_the_current_one() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();

        // Two requests without a poll between: the second replaces the first.
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        tx.send("older".to_owned()).unwrap();
        tx.send("newer".to_owned()).unwrap();

        assert_eq!(
            tracker.poll(&rx, t0, &mut sel).clipboard,
            CopyPoll::Copied(CopyDestination::Clipboard, "newer".to_owned())
        );
    }

    #[test]
    fn reply_of_a_replaced_copy_is_discarded_when_it_arrives_alone() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();

        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        tx.send("older".to_owned()).unwrap();

        assert_eq!(tracker.poll(&rx, t0, &mut sel).clipboard, CopyPoll::Quiet);
        assert!(tracker.is_in_flight(), "still waiting for the newer reply");
    }

    #[test]
    fn selection_is_cleared_only_if_unchanged() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);

        // The user drags a new selection while the reply is in flight.
        sel = selection(7, 9);
        tx.send("text".to_owned()).unwrap();

        assert_eq!(
            tracker.poll(&rx, t0, &mut sel).clipboard,
            CopyPoll::Copied(CopyDestination::Clipboard, "text".to_owned())
        );
        assert_eq!(sel.anchor.map(|c| c.row), Some(RowNumber::new(7)));
        assert!(sel.has_selection(), "the newer selection survives");
    }

    #[test]
    fn block_mode_change_counts_as_a_changed_selection() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);

        sel.shape = SelectionShape::Block;
        tx.send("text".to_owned()).unwrap();
        tracker.poll(&rx, t0, &mut sel);

        assert!(sel.has_selection());
    }

    #[test]
    fn keep_leaves_the_selection_alone() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, t0);
        tx.send("output".to_owned()).unwrap();

        assert_eq!(
            tracker.poll(&rx, t0, &mut sel).clipboard,
            CopyPoll::Copied(CopyDestination::Clipboard, "output".to_owned())
        );
        assert!(sel.has_selection());
    }

    #[test]
    fn empty_reply_ends_the_copy_without_clearing_or_copying() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        tx.send(String::new()).unwrap();

        assert_eq!(tracker.poll(&rx, t0, &mut sel).clipboard, CopyPoll::Quiet);
        assert!(!tracker.is_in_flight());
        assert!(sel.has_selection());
    }

    #[test]
    fn timeout_reports_failure_once_and_clears_the_in_flight_state() {
        let (_tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);

        // One tick before the deadline: still waiting.
        let just_before = t0 + Duration::from_millis(1999);
        assert_eq!(
            tracker.poll(&rx, just_before, &mut sel).clipboard,
            CopyPoll::Quiet
        );
        assert_eq!(
            tracker.time_remaining(just_before),
            Some(Duration::from_millis(1))
        );
        assert_eq!(COPY_REPLY_TIMEOUT, Duration::from_millis(2000));

        let deadline = t0 + COPY_REPLY_TIMEOUT;
        assert_eq!(
            tracker.poll(&rx, deadline, &mut sel).clipboard,
            CopyPoll::TimedOut(CopyDestination::Clipboard)
        );
        assert!(!tracker.is_in_flight());
        assert!(sel.has_selection(), "a failed copy keeps the selection");

        // The failure is reported only once.
        assert_eq!(
            tracker.poll(&rx, deadline, &mut sel).clipboard,
            CopyPoll::Quiet
        );
    }

    /// A two-tab window (tab 0 active) whose panes' reply channels are driven
    /// by the returned senders, in tab order. Each pane starts with `sel`
    /// selected.
    fn window_with_reply_senders(
        sel: &SelectionState,
    ) -> (
        TabManager,
        Vec<PaneId>,
        Vec<crossbeam_channel::Sender<String>>,
    ) {
        let mut ids = crate::gui::panes::PaneIdGenerator::new(0);
        let (mut tabs, _input_rxs) = crate::gui::test_support::window_of(&mut ids, 2);
        let mut pane_ids = Vec::new();
        let mut senders = Vec::new();
        for tab in tabs.iter_mut() {
            let pane = tab.active_pane_mut().unwrap();
            let (tx, rx) = crossbeam_channel::unbounded::<String>();
            pane.clipboard_rx = rx;
            pane.view_state.selection = sel.clone();
            pane_ids.push(pane.id);
            senders.push(tx);
        }
        tabs.switch_to(0).unwrap();
        (tabs, pane_ids, senders)
    }

    fn pane_mut(tabs: &mut TabManager, index: usize) -> &mut crate::gui::panes::Pane {
        tabs.iter_mut()
            .nth(index)
            .and_then(crate::gui::tabs::Tab::active_pane_mut)
            .unwrap()
    }

    /// The generation of the copy in flight for `destination` in the active
    /// pane of tab `index`.
    fn in_flight(
        tabs: &mut TabManager,
        index: usize,
        destination: CopyDestination,
    ) -> CopyGeneration {
        pane_mut(tabs, index)
            .view_state
            .copy_request
            .in_flight_generation(destination)
            .unwrap()
    }

    #[test]
    fn hidden_pane_reply_completes_its_copy() {
        let sel = selection(1, 2);
        let (mut tabs, pane_ids, senders) = window_with_reply_senders(&sel);
        let t0 = Instant::now();
        // The copy belongs to the background tab's pane.
        pane_mut(&mut tabs, 1).view_state.copy_request.begin(
            CopyDestination::Clipboard,
            clear_if_unchanged(&sel),
            t0,
        );
        let generation = in_flight(&mut tabs, 1, CopyDestination::Clipboard);
        senders[1].send("hidden text".to_owned()).unwrap();

        let outcomes = poll_all_panes(&mut tabs, t0);

        assert_eq!(
            outcomes,
            vec![PaneCopyOutcome {
                pane_id: pane_ids[1],
                poll: CopyPoll::Copied(CopyDestination::Clipboard, "hidden text".to_owned()),
                generation,
            }]
        );
        let pane = pane_mut(&mut tabs, 1);
        assert!(!pane.view_state.copy_request.is_in_flight());
        assert!(
            !pane.view_state.selection.has_selection(),
            "the unchanged selection is cleared on completion"
        );
        assert!(
            pane_mut(&mut tabs, 0).view_state.selection.has_selection(),
            "the other pane is untouched"
        );
    }

    #[test]
    fn hidden_pane_copy_times_out_without_being_drawn() {
        let sel = selection(1, 2);
        let (mut tabs, pane_ids, _senders) = window_with_reply_senders(&sel);
        let t0 = Instant::now();
        pane_mut(&mut tabs, 1).view_state.copy_request.begin(
            CopyDestination::Clipboard,
            clear_if_unchanged(&sel),
            t0,
        );
        let generation = in_flight(&mut tabs, 1, CopyDestination::Clipboard);

        assert_eq!(poll_all_panes(&mut tabs, t0), Vec::new());
        let outcomes = poll_all_panes(&mut tabs, t0 + COPY_REPLY_TIMEOUT);

        assert_eq!(
            outcomes,
            vec![PaneCopyOutcome {
                pane_id: pane_ids[1],
                poll: CopyPoll::TimedOut(CopyDestination::Clipboard),
                generation,
            }]
        );
    }

    #[test]
    fn copies_that_finish_in_one_poll_are_all_reported() {
        let sel = selection(1, 2);
        let (mut tabs, pane_ids, senders) = window_with_reply_senders(&sel);
        let t0 = Instant::now();
        // Pane 0's copy times out while pane 1's copy is answered: neither
        // outcome may displace the other.
        pane_mut(&mut tabs, 0).view_state.copy_request.begin(
            CopyDestination::Clipboard,
            clear_if_unchanged(&sel),
            t0,
        );
        let t1 = t0 + COPY_REPLY_TIMEOUT;
        pane_mut(&mut tabs, 1).view_state.copy_request.begin(
            CopyDestination::Clipboard,
            SelectionAfterCopy::Keep,
            t1,
        );
        let generations = [
            in_flight(&mut tabs, 0, CopyDestination::Clipboard),
            in_flight(&mut tabs, 1, CopyDestination::Clipboard),
        ];
        senders[1].send("answer".to_owned()).unwrap();

        let outcomes = poll_all_panes(&mut tabs, t1);

        assert_eq!(
            outcomes,
            vec![
                PaneCopyOutcome {
                    pane_id: pane_ids[0],
                    poll: CopyPoll::TimedOut(CopyDestination::Clipboard),
                    generation: generations[0],
                },
                PaneCopyOutcome {
                    pane_id: pane_ids[1],
                    poll: CopyPoll::Copied(CopyDestination::Clipboard, "answer".to_owned()),
                    generation: generations[1],
                },
            ]
        );
        let notices: Vec<CopyNotice> = outcomes
            .iter()
            .map(|outcome| CopyNotice::from(&outcome.poll))
            .collect();
        assert_eq!(notices, vec![CopyNotice::Failed, CopyNotice::Copied]);
    }

    #[test]
    fn earliest_deadline_covers_hidden_panes() {
        let sel = selection(1, 2);
        let (mut tabs, _pane_ids, _senders) = window_with_reply_senders(&sel);
        let t0 = Instant::now();
        assert_eq!(earliest_copy_deadline(&tabs, t0), None);

        // Only the background tab's pane has a copy in flight.
        let later = t0 + Duration::from_millis(500);
        pane_mut(&mut tabs, 1).view_state.copy_request.begin(
            CopyDestination::Clipboard,
            SelectionAfterCopy::Keep,
            later,
        );
        assert_eq!(
            earliest_copy_deadline(&tabs, later),
            Some(COPY_REPLY_TIMEOUT)
        );

        // The soonest deadline across panes wins: pane 0's copy began first.
        pane_mut(&mut tabs, 0).view_state.copy_request.begin(
            CopyDestination::Clipboard,
            SelectionAfterCopy::Keep,
            t0,
        );
        assert_eq!(
            earliest_copy_deadline(&tabs, later),
            Some(Duration::from_millis(1500))
        );
    }

    #[test]
    fn reply_arriving_at_the_deadline_wins_over_the_timeout() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        tx.send("just in time".to_owned()).unwrap();

        assert_eq!(
            tracker
                .poll(&rx, t0 + COPY_REPLY_TIMEOUT, &mut sel)
                .clipboard,
            CopyPoll::Copied(CopyDestination::Clipboard, "just in time".to_owned())
        );
    }

    fn copied(destination: CopyDestination, text: &str) -> CopyPoll {
        CopyPoll::Copied(destination, text.to_owned())
    }

    #[test]
    fn both_destinations_can_be_in_flight_and_complete_in_one_poll() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();

        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        tracker.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);
        tx.send("for the clipboard".to_owned()).unwrap();
        tx.send("for primary".to_owned()).unwrap();

        let polls = tracker.poll(&rx, t0, &mut sel);

        assert_eq!(
            polls,
            CopyPolls {
                clipboard: copied(CopyDestination::Clipboard, "for the clipboard"),
                primary: copied(CopyDestination::Primary, "for primary"),
            }
        );
        assert!(!tracker.is_in_flight());
        assert!(
            !sel.has_selection(),
            "the clipboard copy kept the selection it was begun with, and cleared it"
        );
    }

    #[test]
    fn a_primary_copy_does_not_replace_an_explicit_copy_or_the_reverse() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();

        tracker.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);
        // The PRIMARY reply arrives first and is that destination's answer,
        // even though a clipboard request was sent after it.
        tx.send("primary".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t0, &mut sel),
            CopyPolls {
                clipboard: CopyPoll::Quiet,
                primary: copied(CopyDestination::Primary, "primary"),
            }
        );
        assert!(tracker.is_in_flight(), "the clipboard copy still waits");
        assert!(sel.has_selection());

        tx.send("clipboard".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t0, &mut sel).clipboard,
            copied(CopyDestination::Clipboard, "clipboard")
        );
    }

    #[test]
    fn replies_interleaved_across_destinations_discard_only_superseded_ones() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();

        // Requests, oldest first: clipboard, primary, clipboard (supersedes
        // the first), primary (supersedes the second).
        tracker.begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, t0);
        tracker.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);
        tracker.begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, t0);
        tracker.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);

        tx.send("clipboard old".to_owned()).unwrap();
        tx.send("primary old".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t0, &mut sel),
            CopyPolls {
                clipboard: CopyPoll::Quiet,
                primary: CopyPoll::Quiet,
            },
            "a later request for each destination is still outstanding"
        );
        assert!(tracker.is_in_flight());

        tx.send("clipboard new".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t0, &mut sel),
            CopyPolls {
                clipboard: copied(CopyDestination::Clipboard, "clipboard new"),
                primary: CopyPoll::Quiet,
            }
        );

        tx.send("primary new".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t0, &mut sel).primary,
            copied(CopyDestination::Primary, "primary new")
        );
        assert!(!tracker.is_in_flight());
    }

    #[test]
    fn a_timeout_in_one_slot_leaves_the_other_and_its_late_reply_is_discarded() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_secs(1);

        tracker.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);
        tracker.begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, t1);

        // PRIMARY's deadline passes; the clipboard copy has a second left.
        let at_primary_deadline = t0 + COPY_REPLY_TIMEOUT;
        assert_eq!(
            tracker.poll(&rx, at_primary_deadline, &mut sel),
            CopyPolls {
                clipboard: CopyPoll::Quiet,
                primary: CopyPoll::TimedOut(CopyDestination::Primary),
            }
        );
        assert!(tracker.is_in_flight());
        assert_eq!(
            tracker.time_remaining(at_primary_deadline),
            Some(Duration::from_secs(1)),
            "only the clipboard slot remains"
        );

        // The PTY thread answers in request order: PRIMARY's late reply is
        // discarded, then the clipboard reply completes its copy.
        tx.send("late primary".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, at_primary_deadline, &mut sel),
            CopyPolls {
                clipboard: CopyPoll::Quiet,
                primary: CopyPoll::Quiet,
            }
        );
        tx.send("clipboard".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, at_primary_deadline, &mut sel).clipboard,
            copied(CopyDestination::Clipboard, "clipboard")
        );
    }

    #[test]
    fn both_slots_time_out_independently_on_their_own_deadlines() {
        let (_tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        let later = t0 + Duration::from_millis(500);

        tracker.begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, t0);
        tracker.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, later);
        assert_eq!(
            tracker.time_remaining(later),
            Some(Duration::from_millis(1500))
        );

        assert_eq!(
            tracker.poll(&rx, t0 + COPY_REPLY_TIMEOUT, &mut sel),
            CopyPolls {
                clipboard: CopyPoll::TimedOut(CopyDestination::Clipboard),
                primary: CopyPoll::Quiet,
            }
        );
        assert_eq!(
            tracker.poll(&rx, later + COPY_REPLY_TIMEOUT, &mut sel),
            CopyPolls {
                clipboard: CopyPoll::Quiet,
                primary: CopyPoll::TimedOut(CopyDestination::Primary),
            }
        );
        assert!(!tracker.is_in_flight());
    }

    #[test]
    fn only_clipboard_outcomes_raise_a_toast() {
        let clipboard = CopyDestination::Clipboard;
        let primary = CopyDestination::Primary;
        assert_eq!(CopyNotice::from(&CopyPoll::Quiet), CopyNotice::None);
        assert_eq!(
            CopyNotice::from(&copied(clipboard, "x")),
            CopyNotice::Copied
        );
        assert_eq!(
            CopyNotice::from(&CopyPoll::TimedOut(clipboard)),
            CopyNotice::Failed
        );
        assert_eq!(CopyNotice::from(&copied(primary, "x")), CopyNotice::None);
        assert_eq!(
            CopyNotice::from(&CopyPoll::TimedOut(primary)),
            CopyNotice::None
        );
    }

    #[test]
    fn remapping_reaches_the_slot_that_holds_a_selection_and_no_other() {
        let mut tracker = CopyTracker::default();
        let sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);
        tracker.begin(CopyDestination::Clipboard, clear_if_unchanged(&sel), t0);

        let mut calls = 0;
        tracker.remap_held_selection(|held| {
            calls += 1;
            Some(held.clone())
        });

        assert_eq!(calls, 1, "only the clipboard slot holds a selection");
    }

    #[test]
    fn a_pane_with_both_copies_answered_reports_two_outcomes_clipboard_first() {
        let sel = selection(1, 2);
        let (mut tabs, pane_ids, senders) = window_with_reply_senders(&sel);
        let t0 = Instant::now();
        let view = &mut pane_mut(&mut tabs, 0).view_state;
        view.copy_request
            .begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);
        view.copy_request
            .begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, t0);
        let clipboard_generation = in_flight(&mut tabs, 0, CopyDestination::Clipboard);
        let primary_generation = in_flight(&mut tabs, 0, CopyDestination::Primary);
        senders[0].send("p".to_owned()).unwrap();
        senders[0].send("c".to_owned()).unwrap();

        let outcomes = poll_all_panes(&mut tabs, t0);

        assert_eq!(
            outcomes,
            vec![
                PaneCopyOutcome {
                    pane_id: pane_ids[0],
                    poll: copied(CopyDestination::Clipboard, "c"),
                    generation: clipboard_generation,
                },
                PaneCopyOutcome {
                    pane_id: pane_ids[0],
                    poll: copied(CopyDestination::Primary, "p"),
                    generation: primary_generation,
                },
            ]
        );
    }

    #[test]
    fn earliest_deadline_covers_the_primary_slot() {
        let sel = selection(1, 2);
        let (mut tabs, _pane_ids, _senders) = window_with_reply_senders(&sel);
        let t0 = Instant::now();
        let later = t0 + Duration::from_millis(500);
        let view = &mut pane_mut(&mut tabs, 0).view_state;
        view.copy_request
            .begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, later);
        view.copy_request
            .begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);

        assert_eq!(
            earliest_copy_deadline(&tabs, later),
            Some(Duration::from_millis(1500)),
            "the older PRIMARY deadline wins"
        );
    }

    /// Begin a copy for `destination` in the active pane of tab `index`, and
    /// answer it later with `senders`.
    fn begin_in(tabs: &mut TabManager, index: usize, destination: CopyDestination, t0: Instant) {
        pane_mut(tabs, index).view_state.copy_request.begin(
            destination,
            SelectionAfterCopy::Keep,
            t0,
        );
    }

    /// One consumer frame: poll every pane and admit each outcome, as the
    /// window's frame does, returning what would be delivered.
    fn delivered(
        tabs: &mut TabManager,
        published: &mut PublishedCopies,
        now: Instant,
    ) -> Vec<CopyPoll> {
        poll_all_panes(tabs, now)
            .into_iter()
            .filter_map(|outcome| published.admit(outcome))
            .map(|outcome| outcome.poll)
            .collect()
    }

    #[test]
    fn generations_increase_with_each_begun_request() {
        let mut tracker = CopyTracker::default();
        let t0 = Instant::now();
        tracker.begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, t0);
        let first = tracker.in_flight_generation(CopyDestination::Clipboard);
        tracker.begin(CopyDestination::Primary, SelectionAfterCopy::Keep, t0);
        let second = tracker.in_flight_generation(CopyDestination::Primary);
        tracker.begin(CopyDestination::Clipboard, SelectionAfterCopy::Keep, t0);
        let third = tracker.in_flight_generation(CopyDestination::Clipboard);

        assert!(first < second && second < third);
        assert_eq!(
            CopyTracker::default().in_flight_generation(CopyDestination::Primary),
            None
        );
    }

    #[test]
    fn an_older_copy_finishing_after_a_newer_one_in_another_pane_is_dropped() {
        let sel = selection(1, 2);
        let (mut tabs, _pane_ids, senders) = window_with_reply_senders(&sel);
        let mut published = PublishedCopies::default();
        let t0 = Instant::now();
        // Pane 0's request is first, pane 1's second; pane 1 answers first.
        begin_in(&mut tabs, 0, CopyDestination::Primary, t0);
        begin_in(&mut tabs, 1, CopyDestination::Primary, t0);
        senders[1].send("newer".to_owned()).unwrap();
        assert_eq!(
            delivered(&mut tabs, &mut published, t0),
            vec![copied(CopyDestination::Primary, "newer")]
        );

        senders[0].send("older".to_owned()).unwrap();
        assert_eq!(
            delivered(&mut tabs, &mut published, t0),
            Vec::new(),
            "the older copy must not replace the newer one"
        );
        assert!(
            !pane_mut(&mut tabs, 0)
                .view_state
                .copy_request
                .is_in_flight(),
            "the dropped copy is finished, not retried"
        );
    }

    #[test]
    fn copies_finishing_in_request_order_are_both_delivered() {
        let sel = selection(1, 2);
        let (mut tabs, _pane_ids, senders) = window_with_reply_senders(&sel);
        let mut published = PublishedCopies::default();
        let t0 = Instant::now();
        begin_in(&mut tabs, 0, CopyDestination::Primary, t0);
        begin_in(&mut tabs, 1, CopyDestination::Primary, t0);
        senders[0].send("older".to_owned()).unwrap();
        assert_eq!(
            delivered(&mut tabs, &mut published, t0),
            vec![copied(CopyDestination::Primary, "older")]
        );

        senders[1].send("newer".to_owned()).unwrap();
        assert_eq!(
            delivered(&mut tabs, &mut published, t0),
            vec![copied(CopyDestination::Primary, "newer")]
        );
    }

    #[test]
    fn an_older_and_a_newer_copy_finishing_in_one_frame_deliver_only_the_newer_last() {
        let sel = selection(1, 2);
        let (mut tabs, _pane_ids, senders) = window_with_reply_senders(&sel);
        let mut published = PublishedCopies::default();
        let t0 = Instant::now();
        // Pane 1 is polled after pane 0 but its request is older.
        begin_in(&mut tabs, 1, CopyDestination::Primary, t0);
        begin_in(&mut tabs, 0, CopyDestination::Primary, t0);
        senders[0].send("newer".to_owned()).unwrap();
        senders[1].send("older".to_owned()).unwrap();

        assert_eq!(
            delivered(&mut tabs, &mut published, t0),
            vec![copied(CopyDestination::Primary, "newer")]
        );
    }

    #[test]
    fn clipboard_and_primary_generations_are_independent() {
        let sel = selection(1, 2);
        let (mut tabs, _pane_ids, senders) = window_with_reply_senders(&sel);
        let mut published = PublishedCopies::default();
        let t0 = Instant::now();
        // The clipboard copy is the older request, the PRIMARY copy the newer
        // one, and the PRIMARY copy is published first.
        begin_in(&mut tabs, 0, CopyDestination::Clipboard, t0);
        begin_in(&mut tabs, 1, CopyDestination::Primary, t0);
        senders[1].send("primary".to_owned()).unwrap();
        assert_eq!(
            delivered(&mut tabs, &mut published, t0),
            vec![copied(CopyDestination::Primary, "primary")]
        );

        senders[0].send("clipboard".to_owned()).unwrap();
        assert_eq!(
            delivered(&mut tabs, &mut published, t0),
            vec![copied(CopyDestination::Clipboard, "clipboard")],
            "a newer PRIMARY copy does not outdate an older clipboard copy"
        );
    }

    #[test]
    fn a_timeout_passes_through_whatever_was_published() {
        let sel = selection(1, 2);
        let (mut tabs, pane_ids, senders) = window_with_reply_senders(&sel);
        let mut published = PublishedCopies::default();
        let t0 = Instant::now();
        begin_in(&mut tabs, 0, CopyDestination::Clipboard, t0);
        begin_in(&mut tabs, 1, CopyDestination::Clipboard, t0);
        senders[1].send("newer".to_owned()).unwrap();
        // Pane 1's copy is published; pane 0's older one then times out.
        let _ = delivered(&mut tabs, &mut published, t0);

        let outcomes = poll_all_panes(&mut tabs, t0 + COPY_REPLY_TIMEOUT);
        let admitted: Vec<PaneId> = outcomes
            .into_iter()
            .filter_map(|outcome| published.admit(outcome))
            .map(|outcome| {
                assert_eq!(outcome.poll, CopyPoll::TimedOut(CopyDestination::Clipboard));
                outcome.pane_id
            })
            .collect();
        assert_eq!(admitted, vec![pane_ids[0]]);
    }
}
