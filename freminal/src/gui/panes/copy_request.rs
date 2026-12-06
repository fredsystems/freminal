// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Asynchronous clipboard copy.
//!
//! A copy is a round trip: the GUI sends `InputEvent::ExtractSelection` to the
//! PTY thread, which owns the buffer, and the PTY thread answers on the pane's
//! `clipboard_rx` channel. The GUI thread must never wait for that answer, so
//! [`CopyTracker`] records the request when it is sent and the pane's frame
//! polls for the answer with `try_recv` on later frames.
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

/// What a frame tells the app about a copy, so it can raise the matching
/// toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyNotice {
    /// Nothing to report.
    None,
    /// Text was copied to the clipboard.
    Copied,
    /// A copy got no reply in time.
    Failed,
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

/// Whether two selections cover the same cells in the same shape. Endpoints
/// are logical row numbers, so they stay comparable across frames and
/// scrollback eviction.
fn same_selection(a: &SelectionState, b: &SelectionState) -> bool {
    a.anchor == b.anchor && a.end == b.end && a.is_block == b.is_block
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::view_state::LogicalCell;
    use freminal_common::buffer_states::row_number::RowNumber;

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

        sel.is_block = true;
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
