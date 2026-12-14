// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Clipboard reads the application asked for, as opposed to the pastes the
//! windowing layer makes for itself (see `paste`).
//!
//! The application cannot be handed the clipboard's own tokens: they are
//! allocated when the request is applied on the event loop, and the
//! application needs a token back at the moment it queues the request. So the
//! application's tokens come from [`AppTokens`], a counter of their own, and
//! [`AppReads`] pairs each one with the clipboard token of the read that serves
//! it. An application token therefore cannot collide with a paste's token, and
//! a paste cannot take an application read's answer, or the reverse: each side
//! takes only the reads it recorded.
//!
//! Every request is answered exactly once, with the window it was made for,
//! whether or not that window still exists. The application decides what a
//! closed window's answer is worth; dropping it here would leave the
//! application's own record of the request waiting for ever.

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::Hash;

use freminal_clipboard::{
    BackendFailure, ClipboardError, CompletedRead, ReadOutcome, ReadToken, SelectionKind,
};
use tracing::debug;

use crate::clipboard::ReadSource;

/// The most application reads that may be waiting at once.
///
/// An application read costs the same thread and pipe a paste does, and the
/// application can be asked for one by the program running in a terminal, so
/// without a bound a stalled selection owner lets the number grow without
/// limit. A request over the bound is answered at once as a failed read.
pub const MAX_PENDING_APP_READS: usize = 16;

/// Allocator of the tokens the application's reads carry.
///
/// Shared by reference with every [`crate::WindowHandle`], which only has `&self`,
/// hence the `Cell`. The counter only grows, so a token is never reused while
/// its request can still be waiting.
#[derive(Debug, Default)]
pub struct AppTokens {
    next: Cell<u64>,
}

impl AppTokens {
    /// The next unused token.
    pub fn allocate(&self) -> ReadToken {
        let token = self.next.get();
        self.next.set(token.wrapping_add(1));
        ReadToken(token)
    }
}

/// The answer to one application read.
#[derive(Debug, PartialEq, Eq)]
pub struct AppReadAnswer<K> {
    /// The window the request was made for.
    pub window: K,
    /// The token [`AppTokens::allocate`] gave the request.
    pub token: ReadToken,
    /// The selection that was read.
    pub kind: SelectionKind,
    /// What the read produced.
    pub outcome: ReadOutcome,
}

/// A request that is waiting for its clipboard read.
struct Waiting<K> {
    window: K,
    token: ReadToken,
}

/// The application's reads that have been started and not yet answered.
///
/// `K` is the window key (`WindowId` in production).
pub struct AppReads<K> {
    /// Keyed by the clipboard's own token for the read.
    waiting: HashMap<ReadToken, Waiting<K>>,
    /// Requests that were refused at once and are waiting to be handed out.
    refused: Vec<AppReadAnswer<K>>,
    /// Reads the clipboard completed that were collected early, to count only
    /// reads still outstanding against the bound, and are waiting to be handed
    /// out.
    ready: Vec<AppReadAnswer<K>>,
}

impl<K> Default for AppReads<K> {
    fn default() -> Self {
        Self {
            waiting: HashMap::new(),
            refused: Vec::new(),
            ready: Vec::new(),
        }
    }
}

impl<K: Copy> AppReads<K> {
    /// Starts a read of `kind` for `window`, to be answered under `token`.
    ///
    /// With [`MAX_PENDING_APP_READS`] reads still outstanding the clipboard is
    /// not asked and the request is answered as a failed read. A read the
    /// clipboard has already completed is not outstanding, even though
    /// [`Self::take_answers`] has not handed it out yet, so a batch of requests
    /// that the clipboard answers at once is never refused for its size.
    pub fn request(
        &mut self,
        source: &mut impl ReadSource,
        window: K,
        kind: SelectionKind,
        token: ReadToken,
    ) {
        if self.waiting.len() >= MAX_PENDING_APP_READS {
            self.collect_completed(source);
        }
        if self.waiting.len() >= MAX_PENDING_APP_READS {
            debug!(
                waiting = self.waiting.len(),
                "too many application clipboard reads waiting, request answered as failed"
            );
            self.refused.push(AppReadAnswer {
                window,
                token,
                kind,
                outcome: ReadOutcome::Failed(ClipboardError::Backend(BackendFailure::Occupied)),
            });
            return;
        }
        let read = source.request_text(kind);
        self.waiting.insert(read, Waiting { window, token });
    }

    /// Moves the answer of every waiting read the clipboard has completed into
    /// `ready`, in the order they completed.
    fn collect_completed(&mut self, source: &mut impl ReadSource) {
        if self.waiting.is_empty() {
            return;
        }
        let waiting = &self.waiting;
        let reads: Vec<CompletedRead> =
            source.take_reads_where(|read| waiting.contains_key(&read.token));
        for read in reads {
            let Some(Waiting { window, token }) = self.waiting.remove(&read.token) else {
                continue;
            };
            self.ready.push(AppReadAnswer {
                window,
                token,
                kind: read.kind,
                outcome: read.outcome,
            });
        }
    }
}

impl<K: Copy + Eq + Hash> AppReads<K> {
    /// Takes the answer of every read this map is waiting for that has
    /// completed, plus the requests that were refused. Refused requests come
    /// first, then the completions in the order they completed.
    ///
    /// Takes nothing from `source` that this map did not record, and
    /// allocates nothing when nothing is waiting.
    pub fn take_answers(&mut self, source: &mut impl ReadSource) -> Vec<AppReadAnswer<K>> {
        if self.waiting.is_empty() && self.refused.is_empty() && self.ready.is_empty() {
            return Vec::new();
        }
        let mut answers = std::mem::take(&mut self.refused);
        self.collect_completed(source);
        answers.append(&mut self.ready);
        answers
    }

    /// The number of reads still waiting.
    #[cfg(test)]
    fn len(&self) -> usize {
        self.waiting.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::{ReadBackend, Reads};
    use crate::paste::{PasteWindow, PendingPastes};

    /// A [`ReadSource`] whose reads are completed by the test.
    #[derive(Default)]
    struct FakeSource {
        next: u64,
        requested: Vec<(SelectionKind, ReadToken)>,
        held: Vec<CompletedRead>,
        /// When set, every request is completed with this outcome before
        /// `request_text` returns (arboard's shape).
        answer_at_once: Option<ReadOutcome>,
    }

    impl FakeSource {
        /// Completes the read `token` names, for the selection it asked for,
        /// as a real backend does. A token nobody asked for (a stray
        /// completion) reports the clipboard.
        fn complete(&mut self, token: ReadToken, outcome: ReadOutcome) {
            let kind = self
                .requested
                .iter()
                .find_map(|(kind, requested)| (*requested == token).then_some(*kind))
                .unwrap_or(SelectionKind::Clipboard);
            self.held.push(CompletedRead {
                token,
                kind,
                outcome,
            });
        }
    }

    impl ReadSource for FakeSource {
        fn request_text(&mut self, kind: SelectionKind) -> ReadToken {
            // Starts away from zero so a clipboard token that equals an
            // application token by accident would show up in the tests.
            let token = ReadToken(1000 + self.next);
            self.next += 1;
            self.requested.push((kind, token));
            if let Some(outcome) = self.answer_at_once.clone() {
                self.held.push(CompletedRead {
                    token,
                    kind,
                    outcome,
                });
            }
            token
        }

        fn take_reads_where(
            &mut self,
            mut wanted: impl FnMut(&CompletedRead) -> bool,
        ) -> Vec<CompletedRead> {
            self.held.extract_if(.., |read| wanted(read)).collect()
        }
    }

    #[derive(Default)]
    struct FakeWindow {
        pastes: Vec<String>,
    }

    impl PasteWindow for FakeWindow {
        fn inject_paste(&mut self, text: String) {
            self.pastes.push(text);
        }

        fn inject_middle_click_paste(&mut self, _pos: egui::Pos2, text: String) {
            self.pastes.push(text);
        }

        fn schedule_input_repaint(&mut self) {}

        fn focused_text_edit(&self) -> Option<egui::Id> {
            None
        }

        fn text_edit_under_pointer(&self) -> Option<egui::Id> {
            None
        }
    }

    fn text(s: &str) -> ReadOutcome {
        ReadOutcome::Text(s.to_owned())
    }

    #[test]
    fn app_tokens_are_distinct_and_increasing() {
        let tokens = AppTokens::default();
        let a = tokens.allocate();
        let b = tokens.allocate();
        let c = tokens.allocate();
        assert_eq!([a, b, c], [ReadToken(0), ReadToken(1), ReadToken(2)]);
    }

    #[test]
    fn a_completed_read_is_answered_under_the_apps_token_for_its_window() {
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        reads.request(&mut source, 7, SelectionKind::Clipboard, ReadToken(42));
        assert_eq!(
            source.requested,
            [(SelectionKind::Clipboard, ReadToken(1000))]
        );
        assert!(
            reads.take_answers(&mut source).is_empty(),
            "nothing has completed yet"
        );
        assert_eq!(reads.len(), 1);

        source.complete(ReadToken(1000), text("hello"));
        assert_eq!(
            reads.take_answers(&mut source),
            [AppReadAnswer {
                window: 7,
                token: ReadToken(42),
                kind: SelectionKind::Clipboard,
                outcome: text("hello"),
            }]
        );
        assert_eq!(reads.len(), 0);
        assert!(reads.take_answers(&mut source).is_empty(), "answered once");
    }

    #[test]
    fn a_read_that_completed_during_the_request_is_answered_at_once() {
        // arboard answers inside `request_text`; the event loop takes the
        // answers right after applying the request instead of waiting for a
        // wake.
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        reads.request(&mut source, 1, SelectionKind::Primary, ReadToken(5));
        source.held.push(CompletedRead {
            token: ReadToken(1000),
            kind: SelectionKind::Primary,
            outcome: ReadOutcome::Empty,
        });
        let answers = reads.take_answers(&mut source);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].token, ReadToken(5));
        assert_eq!(answers[0].kind, SelectionKind::Primary);
        assert_eq!(answers[0].outcome, ReadOutcome::Empty);
    }

    #[test]
    fn two_requests_are_matched_to_their_own_answers_out_of_order() {
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(10));
        reads.request(&mut source, 2, SelectionKind::Clipboard, ReadToken(11));
        source.complete(ReadToken(1001), text("second"));
        source.complete(ReadToken(1000), text("first"));
        let answers = reads.take_answers(&mut source);
        let pairs: Vec<_> = answers
            .into_iter()
            .map(|a| (a.window, a.token, a.outcome))
            .collect();
        assert_eq!(
            pairs,
            [
                (2, ReadToken(11), text("second")),
                (1, ReadToken(10), text("first")),
            ]
        );
    }

    #[test]
    fn an_answer_is_delivered_for_a_window_that_no_longer_exists() {
        // The map does not know which windows are open: it hands the answer
        // over with the window key and the application decides.
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        reads.request(&mut source, 99, SelectionKind::Clipboard, ReadToken(1));
        source.complete(ReadToken(1000), text("x"));
        let answers = reads.take_answers(&mut source);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].window, 99);
    }

    #[test]
    fn a_failed_read_is_still_answered() {
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(1));
        source.complete(
            ReadToken(1000),
            ReadOutcome::Failed(ClipboardError::TimedOut),
        );
        let answers = reads.take_answers(&mut source);
        assert_eq!(
            answers[0].outcome,
            ReadOutcome::Failed(ClipboardError::TimedOut)
        );
    }

    #[test]
    fn a_request_over_the_bound_is_answered_as_failed_without_asking_the_clipboard() {
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        for token in (0_u64..).take(MAX_PENDING_APP_READS) {
            reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(token));
        }
        assert_eq!(source.requested.len(), MAX_PENDING_APP_READS);

        reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(500));
        assert_eq!(
            source.requested.len(),
            MAX_PENDING_APP_READS,
            "the clipboard was not asked"
        );
        let answers = reads.take_answers(&mut source);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].token, ReadToken(500));
        assert!(matches!(answers[0].outcome, ReadOutcome::Failed(_)));
        assert_eq!(reads.len(), MAX_PENDING_APP_READS, "the others still wait");
    }

    #[test]
    fn requests_the_clipboard_answers_at_once_are_never_refused_for_their_number() {
        // A read that has completed is no longer outstanding, even while its
        // answer is still waiting to be taken: a batch bigger than the bound
        // is answered in full.
        let mut source = FakeSource {
            answer_at_once: Some(text("now")),
            ..FakeSource::default()
        };
        let mut reads = AppReads::<u32>::default();
        let count = MAX_PENDING_APP_READS * 2 + 1;
        for token in (0_u64..).take(count) {
            reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(token));
        }
        assert_eq!(source.requested.len(), count, "every request was started");
        let answers = reads.take_answers(&mut source);
        assert_eq!(answers.len(), count);
        assert!(
            answers.iter().all(|answer| answer.outcome == text("now")),
            "none was refused"
        );
        let tokens: Vec<_> = answers.iter().map(|answer| answer.token.0).collect();
        assert_eq!(tokens, (0_u64..).take(count).collect::<Vec<_>>());
    }

    #[test]
    fn only_reads_still_outstanding_count_against_the_bound() {
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        for token in (0_u64..).take(MAX_PENDING_APP_READS) {
            reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(token));
        }
        // One read completes but has not been taken: its place is free.
        source.complete(ReadToken(1000), text("done"));
        reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(100));
        assert_eq!(
            source.requested.len(),
            MAX_PENDING_APP_READS + 1,
            "the freed place was used"
        );
        // Sixteen are outstanding again: the next request is refused.
        reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(101));
        assert_eq!(source.requested.len(), MAX_PENDING_APP_READS + 1);

        let answers = reads.take_answers(&mut source);
        let outcomes: Vec<_> = answers
            .iter()
            .map(|answer| {
                (
                    answer.token,
                    matches!(answer.outcome, ReadOutcome::Failed(_)),
                )
            })
            .collect();
        assert_eq!(
            outcomes,
            [(ReadToken(101), true), (ReadToken(0), false)],
            "the refusal first, then the early completion"
        );
        assert_eq!(reads.len(), MAX_PENDING_APP_READS);
    }

    #[test]
    fn a_pastes_read_and_an_app_read_do_not_steal_each_others_answers() {
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        let mut pastes = PendingPastes::<u32>::default();
        let mut windows: HashMap<u32, FakeWindow> = HashMap::from([(1, FakeWindow::default())]);

        // The paste's read is clipboard token 1000, the app's is 1001.
        let delivered = pastes.request(&mut source, &mut windows, 1);
        assert_eq!(delivered, 0);
        reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(1000));
        // The app's token equals the paste's clipboard token on purpose: the
        // two namespaces must not be confused.

        source.complete(ReadToken(1001), text("for the app"));
        source.complete(ReadToken(1000), text("for the paste"));

        // The app collects first. It takes only its own.
        let answers = reads.take_answers(&mut source);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].outcome, text("for the app"));
        assert_eq!(source.held.len(), 1, "the paste's read is still held");

        // The pastes then take theirs.
        assert_eq!(pastes.serve_completed(&mut source, &mut windows), 1);
        assert_eq!(windows[&1].pastes, ["for the paste"]);
        assert_eq!(source.held, Vec::new());
    }

    #[test]
    fn the_pastes_collecting_first_leaves_the_app_read_held() {
        let mut source = FakeSource::default();
        let mut reads = AppReads::<u32>::default();
        let mut pastes = PendingPastes::<u32>::default();
        let mut windows: HashMap<u32, FakeWindow> = HashMap::from([(1, FakeWindow::default())]);

        reads.request(&mut source, 1, SelectionKind::Clipboard, ReadToken(1));
        pastes.request(&mut source, &mut windows, 1);
        source.complete(ReadToken(1000), text("app"));
        source.complete(ReadToken(1001), text("paste"));

        assert_eq!(pastes.serve_completed(&mut source, &mut windows), 1);
        assert_eq!(windows[&1].pastes, ["paste"]);
        assert_eq!(source.held.len(), 1, "the app's read is untouched");

        let answers = reads.take_answers(&mut source);
        assert_eq!(answers[0].outcome, text("app"));
    }

    /// A clipboard backend that answers every request inside `request_text`
    /// (arboard's shape), or only when the test says so.
    #[derive(Default)]
    struct FakeBackend {
        answer_at_once: bool,
        done: Vec<CompletedRead>,
    }

    impl ReadBackend for FakeBackend {
        fn dispatch(&mut self) {}

        fn request_text(&mut self, kind: SelectionKind, token: ReadToken) {
            if self.answer_at_once {
                self.done.push(CompletedRead {
                    token,
                    kind,
                    outcome: text("now"),
                });
            }
        }

        fn take_completed(&mut self) -> Vec<CompletedRead> {
            std::mem::take(&mut self.done)
        }
    }

    /// The real token and hold bookkeeping over a fake backend: what the event
    /// loop's clipboard does, minus the wake.
    struct RealReads {
        reads: Reads,
        backend: FakeBackend,
    }

    impl ReadSource for RealReads {
        fn request_text(&mut self, kind: SelectionKind) -> ReadToken {
            self.reads.request(Some(&mut self.backend), kind)
        }

        fn take_reads_where(
            &mut self,
            wanted: impl FnMut(&CompletedRead) -> bool,
        ) -> Vec<CompletedRead> {
            self.reads.take_where(wanted)
        }
    }

    #[test]
    fn a_synchronous_backend_is_answered_without_a_wake() {
        let mut source = RealReads {
            reads: Reads::new(),
            backend: FakeBackend {
                answer_at_once: true,
                done: Vec::new(),
            },
        };
        let mut reads = AppReads::<u32>::default();
        reads.request(&mut source, 3, SelectionKind::Clipboard, ReadToken(9));
        // No `pump`, no event: the request itself took the answer.
        let answers = reads.take_answers(&mut source);
        assert_eq!(answers.len(), 1);
        assert_eq!((answers[0].window, answers[0].token), (3, ReadToken(9)));
        assert_eq!(answers[0].outcome, text("now"));
    }

    #[test]
    fn an_asynchronous_backend_is_answered_once_a_wake_pumps_it() {
        let mut source = RealReads {
            reads: Reads::new(),
            backend: FakeBackend::default(),
        };
        let mut reads = AppReads::<u32>::default();
        reads.request(&mut source, 3, SelectionKind::Clipboard, ReadToken(9));
        assert_eq!(reads.take_answers(&mut source), Vec::new());

        // The selection's owner finishes sending; the wake pumps the backend.
        let host_token = *reads
            .waiting
            .keys()
            .next()
            .unwrap_or_else(|| panic!("one read is waiting"));
        source.backend.done.push(CompletedRead {
            token: host_token,
            kind: SelectionKind::Clipboard,
            outcome: text("later"),
        });
        assert_eq!(source.reads.pump(Some(&mut source.backend)), 1);
        let answers = reads.take_answers(&mut source);
        assert_eq!(answers.len(), 1);
        assert_eq!(answers[0].outcome, text("later"));
        assert_eq!(answers[0].token, ReadToken(9));
    }

    #[test]
    fn an_idle_map_takes_nothing_from_the_source() {
        let mut source = FakeSource::default();
        source.complete(ReadToken(3), text("someone else's"));
        let mut reads = AppReads::<u32>::default();
        assert_eq!(reads.take_answers(&mut source), Vec::new());
        assert_eq!(source.held.len(), 1);
    }
}
