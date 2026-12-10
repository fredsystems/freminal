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
//! # Matching replies to requests
//!
//! The reply is a bare `String` with no request identity, and the PTY thread
//! answers every request, in order. A copy that times out, or is replaced by a
//! newer one, therefore still has a reply on its way, and that reply must not
//! be mistaken for the answer to a later copy (which would paste the previous
//! selection's text). The tracker counts the requests that have been sent and
//! not yet answered; a reply is the answer to the in-flight copy only when it
//! is the last one outstanding. Every other reply is discarded.
//!
//! This relies on the reply channel never dropping a reply, which is why it is
//! unbounded (see `clipboard_channel` in `gui/pty.rs`).

use std::time::{Duration, Instant};

use crossbeam_channel::Receiver;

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

/// The copy the pane is currently waiting for.
#[derive(Debug)]
struct InFlightCopy {
    after: SelectionAfterCopy,
    deadline: Instant,
}

/// Result of one [`CopyTracker::poll`].
#[derive(Debug, PartialEq, Eq)]
pub enum CopyPoll {
    /// Nothing completed this frame.
    Quiet,
    /// The reply arrived with text to put on the clipboard.
    Copied(String),
    /// No reply arrived before the deadline; the copy is abandoned.
    TimedOut,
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
    fn from(poll: &CopyPoll) -> Self {
        match poll {
            CopyPoll::Quiet => Self::None,
            CopyPoll::Copied(_) => Self::Copied,
            CopyPoll::TimedOut => Self::Failed,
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
}

/// Per-pane state of the asynchronous copy: at most one copy is in flight.
#[derive(Debug, Default)]
pub struct CopyTracker {
    /// Requests sent to the PTY thread whose reply has not been received yet.
    outstanding: usize,
    in_flight: Option<InFlightCopy>,
}

impl CopyTracker {
    /// Record that an `ExtractSelection` request was just sent.
    ///
    /// Must be called right after the send, before the next [`Self::poll`],
    /// so the reply can never be seen before the request it answers. A copy
    /// already in flight is replaced: its reply is still counted as
    /// outstanding and is discarded when it arrives.
    pub fn begin(&mut self, after: SelectionAfterCopy, now: Instant) {
        self.outstanding = self.outstanding.saturating_add(1);
        self.in_flight = Some(InFlightCopy {
            after,
            deadline: now.checked_add(COPY_REPLY_TIMEOUT).unwrap_or(now),
        });
    }

    /// Whether a copy is waiting for its reply.
    #[must_use]
    pub const fn is_in_flight(&self) -> bool {
        self.in_flight.is_some()
    }

    /// Time left before the in-flight copy times out, or `None` when no copy
    /// is in flight. The frame uses it to schedule a wake-up for the deadline.
    #[must_use]
    pub fn time_remaining(&self, now: Instant) -> Option<Duration> {
        self.in_flight
            .as_ref()
            .map(|flight| flight.deadline.saturating_duration_since(now))
    }

    /// Rewrite the selection a [`SelectionAfterCopy::ClearIfUnchanged`] copy
    /// holds, when the live selection's row numbers have changed (a reflow).
    ///
    /// `remap` must be the function the live selection was rewritten with, so
    /// the later equality check between the two still holds. If it returns
    /// `None` the held selection no longer names any text: the copy becomes
    /// [`SelectionAfterCopy::Keep`], which leaves whatever selection the user
    /// has made since untouched when the copy completes. A copy that holds no
    /// selection, or none is in flight, is left alone.
    pub fn remap_held_selection(
        &mut self,
        remap: impl FnOnce(&SelectionState) -> Option<SelectionState>,
    ) {
        let Some(flight) = self.in_flight.as_mut() else {
            return;
        };
        let SelectionAfterCopy::ClearIfUnchanged(held) = &flight.after else {
            return;
        };
        flight.after = remap(held).map_or(
            SelectionAfterCopy::Keep,
            SelectionAfterCopy::ClearIfUnchanged,
        );
    }

    /// Receive whatever replies have arrived, without blocking, and advance
    /// the in-flight copy.
    ///
    /// On a reply for the in-flight copy the selection is cleared when the
    /// copy asked for that and `selection` is still the one that was copied.
    /// An empty reply (nothing selected after all) ends the copy quietly.
    pub fn poll(
        &mut self,
        replies: &Receiver<String>,
        now: Instant,
        selection: &mut SelectionState,
    ) -> CopyPoll {
        let mut answer = None;
        while let Ok(text) = replies.try_recv() {
            self.outstanding = self.outstanding.saturating_sub(1);
            if self.outstanding == 0 {
                answer = Some(text);
            }
        }

        if let Some(text) = answer
            && let Some(flight) = self.in_flight.take()
        {
            if text.is_empty() {
                return CopyPoll::Quiet;
            }
            if let SelectionAfterCopy::ClearIfUnchanged(requested) = &flight.after
                && same_selection(requested, selection)
            {
                selection.clear();
            }
            return CopyPoll::Copied(text);
        }

        if self
            .in_flight
            .as_ref()
            .is_some_and(|flight| now >= flight.deadline)
        {
            self.in_flight = None;
            return CopyPoll::TimedOut;
        }

        CopyPoll::Quiet
    }
}

/// Poll the copy tracker of every pane in `tabs` -- the active tab's panes and
/// those of background tabs, shown or hidden -- and return the copies that
/// finished. The caller owns what completion means (the clipboard write and
/// the toast), so shown and hidden panes complete identically.
pub fn poll_all_panes(tabs: &mut TabManager, now: Instant) -> Vec<PaneCopyOutcome> {
    let mut outcomes = Vec::new();
    for tab in tabs.iter_mut() {
        let Ok(panes) = tab.pane_tree.iter_panes_mut() else {
            continue;
        };
        for pane in panes {
            let view_state = &mut pane.view_state;
            let poll =
                view_state
                    .copy_request
                    .poll(&pane.clipboard_rx, now, &mut view_state.selection);
            if poll != CopyPoll::Quiet {
                outcomes.push(PaneCopyOutcome {
                    pane_id: pane.id,
                    poll,
                });
            }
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

        assert_eq!(tracker.poll(&rx, Instant::now(), &mut sel), CopyPoll::Quiet);
        assert!(!tracker.is_in_flight());
        assert_eq!(tracker.time_remaining(Instant::now()), None);
    }

    #[test]
    fn remapping_the_held_selection_keeps_the_copy_matching_the_remapped_live_one() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        tracker.begin(clear_if_unchanged(&sel), Instant::now());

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
            tracker.poll(&rx, Instant::now(), &mut sel),
            CopyPoll::Copied("hello".to_owned())
        );
        assert!(!sel.has_selection(), "the renumbered selection is cleared");
    }

    #[test]
    fn a_held_selection_that_cannot_be_remapped_no_longer_clears_anything() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        tracker.begin(clear_if_unchanged(&sel), Instant::now());

        tracker.remap_held_selection(|_| None);

        tx.send("hello".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, Instant::now(), &mut sel),
            CopyPoll::Copied("hello".to_owned())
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
        tracker.begin(SelectionAfterCopy::Keep, Instant::now());
        tracker.remap_held_selection(|_| panic!("a kept selection is not held"));
        assert!(tracker.is_in_flight());
    }

    #[test]
    fn slow_reply_completes_on_a_later_poll_without_blocking() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(clear_if_unchanged(&sel), t0);

        // The reply has not arrived: the poll returns at once with the copy
        // still in flight and the selection untouched.
        assert_eq!(tracker.poll(&rx, t0, &mut sel), CopyPoll::Quiet);
        assert!(tracker.is_in_flight());
        assert!(sel.has_selection());
        assert_eq!(tracker.time_remaining(t0), Some(COPY_REPLY_TIMEOUT));

        // It arrives later; the next poll completes the copy.
        tx.send("hello".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t0 + Duration::from_millis(500), &mut sel),
            CopyPoll::Copied("hello".to_owned())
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
        tracker.begin(clear_if_unchanged(&sel), t0);
        assert_eq!(
            tracker.poll(&rx, t0 + COPY_REPLY_TIMEOUT, &mut sel),
            CopyPoll::TimedOut
        );

        // A second copy is requested; then the first one's late reply and the
        // second one's reply arrive, in request order.
        let t1 = t0 + Duration::from_secs(5);
        tracker.begin(clear_if_unchanged(&sel), t1);
        tx.send("first selection".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t1, &mut sel),
            CopyPoll::Quiet,
            "the stale reply must not complete the second copy"
        );
        assert!(tracker.is_in_flight());

        tx.send("second selection".to_owned()).unwrap();
        assert_eq!(
            tracker.poll(&rx, t1, &mut sel),
            CopyPoll::Copied("second selection".to_owned())
        );
    }

    #[test]
    fn stale_and_current_replies_in_one_poll_yield_the_current_one() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();

        // Two requests without a poll between: the second replaces the first.
        tracker.begin(clear_if_unchanged(&sel), t0);
        tracker.begin(clear_if_unchanged(&sel), t0);
        tx.send("older".to_owned()).unwrap();
        tx.send("newer".to_owned()).unwrap();

        assert_eq!(
            tracker.poll(&rx, t0, &mut sel),
            CopyPoll::Copied("newer".to_owned())
        );
    }

    #[test]
    fn reply_of_a_replaced_copy_is_discarded_when_it_arrives_alone() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();

        tracker.begin(clear_if_unchanged(&sel), t0);
        tracker.begin(clear_if_unchanged(&sel), t0);
        tx.send("older".to_owned()).unwrap();

        assert_eq!(tracker.poll(&rx, t0, &mut sel), CopyPoll::Quiet);
        assert!(tracker.is_in_flight(), "still waiting for the newer reply");
    }

    #[test]
    fn selection_is_cleared_only_if_unchanged() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(clear_if_unchanged(&sel), t0);

        // The user drags a new selection while the reply is in flight.
        sel = selection(7, 9);
        tx.send("text".to_owned()).unwrap();

        assert_eq!(
            tracker.poll(&rx, t0, &mut sel),
            CopyPoll::Copied("text".to_owned())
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
        tracker.begin(clear_if_unchanged(&sel), t0);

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
        tracker.begin(SelectionAfterCopy::Keep, t0);
        tx.send("output".to_owned()).unwrap();

        assert_eq!(
            tracker.poll(&rx, t0, &mut sel),
            CopyPoll::Copied("output".to_owned())
        );
        assert!(sel.has_selection());
    }

    #[test]
    fn empty_reply_ends_the_copy_without_clearing_or_copying() {
        let (tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(clear_if_unchanged(&sel), t0);
        tx.send(String::new()).unwrap();

        assert_eq!(tracker.poll(&rx, t0, &mut sel), CopyPoll::Quiet);
        assert!(!tracker.is_in_flight());
        assert!(sel.has_selection());
    }

    #[test]
    fn timeout_reports_failure_once_and_clears_the_in_flight_state() {
        let (_tx, rx) = crossbeam_channel::unbounded::<String>();
        let mut tracker = CopyTracker::default();
        let mut sel = selection(1, 2);
        let t0 = Instant::now();
        tracker.begin(clear_if_unchanged(&sel), t0);

        // One tick before the deadline: still waiting.
        let just_before = t0 + Duration::from_millis(1999);
        assert_eq!(tracker.poll(&rx, just_before, &mut sel), CopyPoll::Quiet);
        assert_eq!(
            tracker.time_remaining(just_before),
            Some(Duration::from_millis(1))
        );
        assert_eq!(COPY_REPLY_TIMEOUT, Duration::from_millis(2000));

        let deadline = t0 + COPY_REPLY_TIMEOUT;
        assert_eq!(tracker.poll(&rx, deadline, &mut sel), CopyPoll::TimedOut);
        assert!(!tracker.is_in_flight());
        assert!(sel.has_selection(), "a failed copy keeps the selection");

        // The failure is reported only once.
        assert_eq!(tracker.poll(&rx, deadline, &mut sel), CopyPoll::Quiet);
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

    #[test]
    fn hidden_pane_reply_completes_its_copy() {
        let sel = selection(1, 2);
        let (mut tabs, pane_ids, senders) = window_with_reply_senders(&sel);
        let t0 = Instant::now();
        // The copy belongs to the background tab's pane.
        pane_mut(&mut tabs, 1)
            .view_state
            .copy_request
            .begin(clear_if_unchanged(&sel), t0);
        senders[1].send("hidden text".to_owned()).unwrap();

        let outcomes = poll_all_panes(&mut tabs, t0);

        assert_eq!(
            outcomes,
            vec![PaneCopyOutcome {
                pane_id: pane_ids[1],
                poll: CopyPoll::Copied("hidden text".to_owned()),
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
        pane_mut(&mut tabs, 1)
            .view_state
            .copy_request
            .begin(clear_if_unchanged(&sel), t0);

        assert_eq!(poll_all_panes(&mut tabs, t0), Vec::new());
        let outcomes = poll_all_panes(&mut tabs, t0 + COPY_REPLY_TIMEOUT);

        assert_eq!(
            outcomes,
            vec![PaneCopyOutcome {
                pane_id: pane_ids[1],
                poll: CopyPoll::TimedOut,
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
        pane_mut(&mut tabs, 0)
            .view_state
            .copy_request
            .begin(clear_if_unchanged(&sel), t0);
        let t1 = t0 + COPY_REPLY_TIMEOUT;
        pane_mut(&mut tabs, 1)
            .view_state
            .copy_request
            .begin(SelectionAfterCopy::Keep, t1);
        senders[1].send("answer".to_owned()).unwrap();

        let outcomes = poll_all_panes(&mut tabs, t1);

        assert_eq!(
            outcomes,
            vec![
                PaneCopyOutcome {
                    pane_id: pane_ids[0],
                    poll: CopyPoll::TimedOut,
                },
                PaneCopyOutcome {
                    pane_id: pane_ids[1],
                    poll: CopyPoll::Copied("answer".to_owned()),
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
        pane_mut(&mut tabs, 1)
            .view_state
            .copy_request
            .begin(SelectionAfterCopy::Keep, later);
        assert_eq!(
            earliest_copy_deadline(&tabs, later),
            Some(COPY_REPLY_TIMEOUT)
        );

        // The soonest deadline across panes wins: pane 0's copy began first.
        pane_mut(&mut tabs, 0)
            .view_state
            .copy_request
            .begin(SelectionAfterCopy::Keep, t0);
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
        tracker.begin(clear_if_unchanged(&sel), t0);
        tx.send("just in time".to_owned()).unwrap();

        assert_eq!(
            tracker.poll(&rx, t0 + COPY_REPLY_TIMEOUT, &mut sel),
            CopyPoll::Copied("just in time".to_owned())
        );
    }
}
