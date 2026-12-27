// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The thread that searches one pane's scrollback, so that no frame waits for
//! a search.
//!
//! A pane with search open has one `freminal-search` thread. The GUI hands it
//! corpora and queries and picks answers up on later frames; extracting the
//! text, compiling the query and scanning all happen on the thread.
//!
//! # Why the GUI cannot block on it
//!
//! Everything passes through single-value slots that are swapped atomically,
//! never queued and never locked: the newest query ([`Order`]), the newest
//! corpus not yet extracted, and the newest answer not yet read. A newer value
//! replaces an unread one, so nothing accumulates. A one-slot doorbell wakes an
//! idle worker and is only ever rung with `try_send`: a full slot means a ring
//! is already pending. The thread is never joined. Dropping the
//! [`SearchWorker`] tells it to stop, and it ends at the next row.
//!
//! # What stops a scan
//!
//! A different query, a renumbering of the buffer's rows, or closing. A newer
//! corpus does not: while output streams one arrives several times a second,
//! and a scan longer than that gap would never finish. It waits, replacing any
//! other that waits, and is searched next.

use std::fmt;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use arc_swap::{ArcSwap, ArcSwapOption};
use crossbeam_channel::{Receiver, Sender};
use freminal_terminal_emulator::{ReflowGeneration, io::SearchCorpus, snapshot::BufferExtent};

use super::search_engine::{
    CaseMatching, CompiledQuery, QueryError, QuerySyntax, ScanControl, ScanOutcome, ScanStep,
    SearchQuery, SearchResults, SearchText,
};

/// The revision that tells the worker to end.
const CLOSED: u64 = u64::MAX;

/// Asks the window that draws the pane for a frame.
pub type SearchWake = Arc<dyn Fn() + Send + Sync>;

/// The wake a worker is started with. It does nothing until one is set.
#[derive(Clone, Default)]
pub struct WindowWake(pub Option<SearchWake>);

impl WindowWake {
    fn wake(&self) {
        if let Some(wake) = &self.0 {
            wake();
        }
    }
}

impl fmt::Debug for WindowWake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("WindowWake").finish_non_exhaustive()
    }
}

/// What a finished search found.
#[derive(Debug, Clone)]
pub struct SearchAnswer {
    /// The query that was searched for.
    pub query: Arc<SearchQuery>,
    /// The extent of the corpus it was searched in.
    pub extent: BufferExtent,
    /// The reflow generation that corpus numbers its rows in.
    pub reflow: ReflowGeneration,
    /// The matches, or why the query could not be searched for.
    pub outcome: Result<SearchResults, QueryError>,
}

/// What the worker leaves for the GUI.
#[derive(Debug, Clone)]
pub enum WorkerMessage {
    /// A search finished.
    Answered(SearchAnswer),
    /// The thread ended without being told to. No answer will follow.
    Died,
}

/// What the GUI currently wants searched for.
#[derive(Default)]
struct Order {
    /// `None` until a query has been submitted.
    query: Option<Arc<SearchQuery>>,
    /// How many times the buffer's rows have been renumbered. Text and corpora
    /// from before the latest renumbering name the wrong rows.
    era: u64,
    /// Counts orders, so that a scan can tell that a newer one exists.
    revision: u64,
}

/// A corpus on its way to the worker.
struct PostedCorpus {
    corpus: SearchCorpus,
    /// [`Order::era`] when the GUI handed it over.
    era: u64,
}

/// The slots the two threads share.
#[derive(Default)]
struct Shared {
    order: ArcSwap<Order>,
    /// The revision of the newest [`Order`], stored after it; [`CLOSED`] ends
    /// the worker. A scan reads it before each row.
    revision: AtomicU64,
    corpus: ArcSwapOption<PostedCorpus>,
    message: ArcSwapOption<WorkerMessage>,
}

/// The GUI's handle on a pane's search thread. Dropping it ends the thread
/// without waiting for it.
pub struct SearchWorker {
    // Declared before the doorbell so that it is released first: the worker is
    // then the last holder, and frees whatever the slots still hold.
    shared: Arc<Shared>,
    doorbell: Sender<()>,
    query: Option<Arc<SearchQuery>>,
    era: u64,
    revision: u64,
    /// One item for each answer published, for a test to wait on.
    #[cfg(test)]
    answered: Receiver<()>,
}

impl SearchWorker {
    /// Start a search thread that calls `wake` after each answer.
    ///
    /// # Errors
    ///
    /// When the operating system cannot start the thread.
    pub fn spawn(
        wake: WindowWake,
        #[cfg(test)] probe: tests::WorkerProbe,
    ) -> std::io::Result<Self> {
        #[cfg(test)]
        probe.check_start()?;

        let shared = Arc::new(Shared::default());
        let (doorbell, ring) = crossbeam_channel::bounded(1);
        #[cfg(test)]
        let (answered_tx, answered) = crossbeam_channel::unbounded();
        let worker = Worker {
            shared: Arc::clone(&shared),
            doorbell: ring,
            wake,
            searcher: Searcher::default(),
            #[cfg(test)]
            probe,
            #[cfg(test)]
            answered: answered_tx,
        };
        // The join handle is dropped: nothing may wait for this thread.
        std::thread::Builder::new()
            .name("freminal-search".to_owned())
            .spawn(move || worker.run())?;
        Ok(Self {
            shared,
            doorbell,
            query: None,
            era: 0,
            revision: 0,
            #[cfg(test)]
            answered,
        })
    }

    /// Search for this query from now on. Does nothing when it is already the
    /// one being searched for.
    pub fn submit(&mut self, text: &str, syntax: QuerySyntax, case: CaseMatching) {
        let unchanged = self.query.as_ref().is_some_and(|query| {
            query.text == text && query.syntax == syntax && query.case == case
        });
        if unchanged {
            return;
        }
        self.query = Some(Arc::new(SearchQuery {
            text: text.to_owned(),
            syntax,
            case,
        }));
        self.publish_order();
    }

    /// The buffer's rows were renumbered: stop any scan, and forget the text
    /// and every corpus handed over so far.
    pub fn renumbered(&mut self) {
        self.era += 1;
        self.publish_order();
    }

    /// Hand over a corpus to be searched, replacing one still waiting.
    pub fn post_corpus(&self, corpus: SearchCorpus) {
        self.shared.corpus.store(Some(Arc::new(PostedCorpus {
            corpus,
            era: self.era,
        })));
        self.ring();
    }

    /// Take what the worker has left since the last call.
    #[must_use]
    pub fn take_message(&self) -> Option<WorkerMessage> {
        self.shared.message.swap(None).map(Arc::unwrap_or_clone)
    }

    fn publish_order(&mut self) {
        self.revision += 1;
        self.shared.order.store(Arc::new(Order {
            query: self.query.clone(),
            era: self.era,
            revision: self.revision,
        }));
        self.shared.revision.store(self.revision, Ordering::Release);
        self.ring();
    }

    fn ring(&self) {
        // Full: a ring is already pending. Disconnected: the thread has ended,
        // which it reports in the message slot.
        let _ = self.doorbell.try_send(());
    }

    /// Block until the worker has published another answer.
    #[cfg(test)]
    pub fn wait_for_answer(&self) {
        self.answered
            .recv_timeout(tests::GUARD)
            .unwrap_or_else(|e| panic!("no search answer: {e}"));
    }
}

impl Drop for SearchWorker {
    fn drop(&mut self) {
        // No ring: dropping the doorbell, after `shared`, wakes an idle worker.
        self.shared.revision.store(CLOSED, Ordering::Release);
    }
}

impl fmt::Debug for SearchWorker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchWorker")
            .field("era", &self.era)
            .finish_non_exhaustive()
    }
}

/// A pane's search thread, or why it has none.
#[derive(Debug, Default)]
pub enum WorkerSlot {
    /// Nothing has needed one since search was opened.
    #[default]
    NotStarted,
    Running(SearchWorker),
    /// It could not be started, or it died. Search stays unavailable until it
    /// is closed and opened again.
    Failed,
}

/// The text a corpus was turned into, and where that corpus came from.
struct Extracted {
    text: SearchText,
    extent: BufferExtent,
    reflow: ReflowGeneration,
    era: u64,
    /// Counts extractions, to tell one corpus from the next.
    serial: u64,
}

/// What [`Searcher::step`] did.
enum Step {
    /// Something may be left to do.
    Worked(Option<SearchAnswer>),
    /// Nothing to do until the GUI says more.
    Idle,
}

/// The work of the thread, apart from the waiting.
#[derive(Default)]
struct Searcher {
    /// The newest corpus not yet extracted.
    waiting: Option<Arc<PostedCorpus>>,
    text: Option<Extracted>,
    /// The last query compiled, or why it could not be, kept so that a new
    /// corpus does not compile it again.
    compiled: Option<(Arc<SearchQuery>, Result<CompiledQuery, QueryError>)>,
    extractions: u64,
    /// The revision and text serial of the last answer.
    answered: Option<(u64, u64)>,
}

/// Stops a scan once the order it serves is no longer the newest, and picks up
/// corpora that arrive meanwhile.
struct Watch<'a> {
    shared: &'a Shared,
    revision: u64,
    waiting: &'a mut Option<Arc<PostedCorpus>>,
    #[cfg(test)]
    probe: &'a tests::WorkerProbe,
}

impl ScanControl for Watch<'_> {
    fn before_row(&mut self) -> ScanStep {
        #[cfg(test)]
        self.probe.before_row();
        // Only a newer one: the order can be read before its revision is
        // stored.
        if self.shared.revision.load(Ordering::Acquire) > self.revision {
            return ScanStep::Abandon;
        }
        receive_corpus(self.shared, self.waiting);
        ScanStep::Continue
    }
}

/// Move a posted corpus into `waiting`, freeing the one it replaces here and
/// not on the GUI thread.
fn receive_corpus(shared: &Shared, waiting: &mut Option<Arc<PostedCorpus>>) {
    if shared.corpus.load().is_some()
        && let Some(posted) = shared.corpus.swap(None)
    {
        *waiting = Some(posted);
    }
}

impl Searcher {
    /// Do the next piece of work for the newest order.
    fn step(&mut self, shared: &Shared, #[cfg(test)] probe: &tests::WorkerProbe) -> Step {
        // The corpus before the order: the GUI stores an order before it posts
        // a corpus of that era.
        receive_corpus(shared, &mut self.waiting);
        let order = shared.order.load_full();
        self.waiting = self.waiting.take().filter(|posted| posted.era >= order.era);
        self.text = self.text.take().filter(|text| text.era >= order.era);

        if let Some(posted) = self.waiting.take() {
            // Dropped first, so that the old text is not held alongside the
            // new corpus and the text extracted from it.
            self.text = None;
            self.extractions += 1;
            let corpus = &posted.corpus;
            self.text = Some(Extracted {
                // Corpus row `i` is buffer row `extent.row_base + i`.
                text: SearchText::extract(
                    &corpus.chars,
                    &corpus.widths,
                    &corpus.clusters,
                    corpus.extent.row_base,
                ),
                extent: corpus.extent,
                reflow: corpus.reflow,
                era: posted.era,
                serial: self.extractions,
            });
        }

        let Some(query) = order.query.as_ref().filter(|query| !query.text.is_empty()) else {
            return Step::Idle;
        };
        let Some(text) = self.text.as_ref() else {
            return Step::Idle;
        };
        let revision = order.revision;
        if self.answered == Some((revision, text.serial)) {
            return Step::Idle;
        }

        let compiled = match self.compiled.take() {
            Some(compiled) if compiled.0 == *query => compiled,
            _ => (
                Arc::clone(query),
                CompiledQuery::new(SearchQuery::clone(query)),
            ),
        };
        let outcome = match &compiled.1 {
            Ok(regex) => {
                let mut watch = Watch {
                    shared,
                    revision,
                    waiting: &mut self.waiting,
                    #[cfg(test)]
                    probe,
                };
                match text.text.scan(regex, &mut watch) {
                    ScanOutcome::Finished(results) => Some(Ok(results)),
                    ScanOutcome::Abandoned => None,
                }
            }
            Err(error) => Some(Err(error.clone())),
        };
        self.compiled = Some(compiled);

        let answer = outcome.map(|outcome| {
            self.answered = Some((revision, text.serial));
            SearchAnswer {
                query: Arc::clone(query),
                extent: text.extent,
                reflow: text.reflow,
                outcome,
            }
        });
        Step::Worked(answer)
    }
}

/// What the thread owns.
struct Worker {
    shared: Arc<Shared>,
    doorbell: Receiver<()>,
    wake: WindowWake,
    searcher: Searcher,
    #[cfg(test)]
    probe: tests::WorkerProbe,
    #[cfg(test)]
    answered: Sender<()>,
}

/// Reports a thread that ends without being told to, which only a panic can
/// make it do.
struct DeathNotice {
    shared: Arc<Shared>,
    wake: WindowWake,
}

impl Drop for DeathNotice {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.shared
                .message
                .store(Some(Arc::new(WorkerMessage::Died)));
            self.wake.wake();
        }
    }
}

impl Worker {
    fn run(mut self) {
        let _notice = DeathNotice {
            shared: Arc::clone(&self.shared),
            wake: self.wake.clone(),
        };
        while self.shared.revision.load(Ordering::Acquire) != CLOSED {
            let step = self.searcher.step(
                &self.shared,
                #[cfg(test)]
                &self.probe,
            );
            match step {
                Step::Worked(Some(answer)) => {
                    self.shared
                        .message
                        .store(Some(Arc::new(WorkerMessage::Answered(answer))));
                    #[cfg(test)]
                    let _ = self.answered.send(());
                    self.wake.wake();
                }
                Step::Worked(None) => {}
                Step::Idle => {
                    if self.doorbell.recv().is_err() {
                        break;
                    }
                }
            }
        }
        #[cfg(test)]
        self.probe.ended();
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    use std::sync::Mutex;
    use std::sync::atomic::AtomicUsize;
    use std::thread::ThreadId;
    use std::time::Duration;

    use freminal_common::buffer_states::cluster_table::ClusterTableView;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::buffer_states::tchar::TChar;

    use crate::gui::search_engine::{COMPILATIONS, EXTRACTIONS, SCANS};
    use crate::gui::test_support::ShowHarness;
    use crate::gui::view_state::{SearchState, SearchStatus, ViewState};

    /// How long a test waits for the worker before it fails. Only a failure
    /// gets this far.
    pub const GUARD: Duration = Duration::from_secs(30);

    /// How a test's worker starts.
    #[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
    pub enum Start {
        #[default]
        Allowed,
        Refused,
    }

    /// What a test does to, and sees of, a worker.
    #[derive(Clone, Default)]
    pub struct WorkerProbe {
        pub start: Start,
        before_row: Option<Arc<dyn Fn() + Send + Sync>>,
        ended: Option<Sender<()>>,
    }

    impl WorkerProbe {
        pub(super) fn check_start(&self) -> std::io::Result<()> {
            match self.start {
                Start::Allowed => Ok(()),
                Start::Refused => Err(std::io::Error::other("refused by the test")),
            }
        }

        pub(super) fn before_row(&self) {
            if let Some(hook) = &self.before_row {
                hook();
            }
        }

        pub(super) fn ended(&self) {
            if let Some(ended) = &self.ended {
                let _ = ended.send(());
            }
        }
    }

    impl fmt::Debug for WorkerProbe {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.debug_struct("WorkerProbe")
                .field("start", &self.start)
                .finish_non_exhaustive()
        }
    }

    /// Holds a worker inside a scan until the test lets it go.
    struct Hold {
        entered: Receiver<()>,
        release: Sender<()>,
        /// Counts holds that nobody released in time.
        expired: Arc<AtomicUsize>,
    }

    impl Hold {
        /// A probe whose worker stops before the `row`th row it is asked
        /// about, counting from 1 over all its scans, and only that once.
        fn at_row(row: usize) -> (Self, WorkerProbe) {
            let (entered_tx, entered) = crossbeam_channel::unbounded();
            let (release, release_rx) = crossbeam_channel::unbounded::<()>();
            let expired = Arc::new(AtomicUsize::new(0));
            let asked = AtomicUsize::new(0);
            let timed_out = Arc::clone(&expired);
            let probe = WorkerProbe {
                before_row: Some(Arc::new(move || {
                    if asked.fetch_add(1, Ordering::SeqCst) + 1 == row {
                        let _ = entered_tx.send(());
                        if release_rx.recv_timeout(GUARD).is_err() {
                            timed_out.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                })),
                ..WorkerProbe::default()
            };
            (
                Self {
                    entered,
                    release,
                    expired,
                },
                probe,
            )
        }

        fn wait_until_held(&self) {
            self.entered
                .recv_timeout(GUARD)
                .expect("the worker reaches the held row");
        }

        /// The worker has been held all along: whatever the test did since
        /// [`Self::wait_until_held`] did not wait for it.
        fn assert_still_held(&self) {
            assert_eq!(
                self.expired.load(Ordering::SeqCst),
                0,
                "something waited for the held worker"
            );
        }

        fn release(&self) {
            self.assert_still_held();
            self.release.send(()).expect("the worker is waiting");
        }
    }

    /// A wake that can be waited for.
    fn wake_channel() -> (WindowWake, Receiver<()>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let wake: SearchWake = Arc::new(move || {
            let _ = tx.send(());
        });
        (WindowWake(Some(wake)), rx)
    }

    /// A corpus of `rows`, numbered from zero and cut at `reflow`.
    fn corpus_at(rows: &[&str], reflow: ReflowGeneration) -> SearchCorpus {
        let mut chars = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                chars.push(TChar::NewLine);
            }
            chars.extend(row.chars().map(TChar::from));
        }
        SearchCorpus {
            extent: extent(rows.len()),
            reflow,
            widths: crate::gui::test_support::natural_widths(&chars),
            chars,
            clusters: ClusterTableView::default(),
        }
    }

    fn corpus(rows: &[&str]) -> SearchCorpus {
        corpus_at(rows, ReflowGeneration::ZERO)
    }

    fn extent(total_rows: usize) -> BufferExtent {
        BufferExtent {
            row_base: RowNumber::ZERO,
            total_rows,
        }
    }

    /// An open search for `query` whose worker carries `probe`.
    fn open_search(query: &str, probe: WorkerProbe) -> SearchState {
        SearchState {
            is_open: true,
            query: query.to_owned(),
            probe,
            ..SearchState::default()
        }
    }

    /// Hand `search` a corpus of `rows`, as a frame does with a reply.
    fn give(search: &mut SearchState, rows: &[&str]) {
        let _ = search.step_corpus(
            Some(corpus(rows)),
            extent(rows.len()),
            ReflowGeneration::ZERO,
            0.0,
        );
    }

    fn advance(search: &mut SearchState) {
        search.advance_search(ReflowGeneration::ZERO);
    }

    fn matched_rows(search: &SearchState) -> Vec<usize> {
        search
            .matches
            .iter()
            .map(|m| m.row.rows_after(RowNumber::ZERO).expect("primary row"))
            .collect()
    }

    fn worker(search: &SearchState) -> &SearchWorker {
        match &search.worker {
            WorkerSlot::Running(worker) => worker,
            other => panic!("no worker: {other:?}"),
        }
    }

    /// Wait for the next wake and let `search` read what caused it.
    fn next_answer(search: &mut SearchState, wakes: &Receiver<()>) {
        wakes.recv_timeout(GUARD).expect("a wake");
        advance(search);
    }

    // ── The worker does not hold up its caller ──────────────────────────────

    fn painted(harness: &ShowHarness, text: &str) -> bool {
        harness.text_paints.iter().any(|(_, t, _)| t == text)
    }

    /// A pane with search open for `query`, after the frame that took its
    /// first corpus, with the worker held in the middle of scanning it.
    fn held_pane(query: &str) -> (ShowHarness, Hold, Receiver<()>) {
        let mut harness = ShowHarness::new();
        let (hold, probe) = Hold::at_row(2);
        let (wake, wakes) = wake_channel();
        harness.view_state.search_state = SearchState {
            wake,
            ..open_search(query, probe)
        };
        let snap = harness.feed(b"alpha one\r\nbeta two\r\ngamma three\r\n");
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        hold.wait_until_held();
        (harness, hold, wakes)
    }

    fn frames(harness: &mut ShowHarness, events: Vec<egui::Event>) {
        let snap = harness.feed(b"");
        harness.show_frame(&snap, events);
        harness.show_frame(&snap, Vec::new());
        harness.show_frame(&snap, Vec::new());
    }

    fn settle_frames(harness: &mut ShowHarness) {
        harness
            .view_state
            .search_state
            .settle(ReflowGeneration::ZERO);
        frames(harness, Vec::new());
    }

    #[test]
    fn frames_return_while_a_scan_is_held_through_typing_and_a_new_corpus() {
        let (mut harness, hold, _wakes) = held_pane("alpha");
        frames(&mut harness, Vec::new());
        assert!(painted(&harness, "Searching\u{2026}"));
        assert!(!painted(&harness, "No matches"));

        // Typed into the search field, which the first frames gave the focus.
        frames(&mut harness, vec![egui::Event::Text("x".to_owned())]);
        assert_eq!(harness.view_state.search_state.query, "alphax");
        frames(&mut harness, vec![egui::Event::Text("y".to_owned())]);
        harness.view_state.search_state.query = "delta".to_owned();
        frames(&mut harness, Vec::new());

        let _ = harness.feed(b"delta four\r\n");
        harness.send_search_reply();
        frames(&mut harness, Vec::new());
        assert_eq!(harness.unread_search_replies(), 0, "the reply was taken");
        assert!(painted(&harness, "Searching\u{2026}"));
        assert_eq!(harness.view_state.search_state.matches, Vec::new());

        hold.release();
        settle_frames(&mut harness);
        assert_eq!(harness.view_state.search_state.matches.len(), 1);
        assert!(
            painted(&harness, "1/1"),
            "the query as it is now, in the corpus that arrived during the scan: {:?}",
            harness.text_paints
        );
    }

    #[test]
    fn frames_return_while_a_scan_is_held_through_closing_and_reopening() {
        let (mut harness, hold, _wakes) = held_pane("alpha");

        harness.view_state.search_state.close();
        frames(&mut harness, Vec::new());

        harness.view_state.search_state.is_open = true;
        harness.view_state.search_state.query = "beta".to_owned();
        harness.send_search_reply();
        frames(&mut harness, Vec::new());
        // The new search has a thread of its own, so it finishes while the
        // old one is still held.
        settle_frames(&mut harness);
        assert_eq!(harness.view_state.search_state.matches.len(), 1);
        assert!(painted(&harness, "1/1"));
        hold.release();
    }

    #[test]
    fn frames_return_while_the_pane_holding_a_scan_is_dropped() {
        let (mut harness, hold, _wakes) = held_pane("alpha");

        // Dropping the pane's view state is what drops its search.
        harness.view_state = ViewState::new();
        frames(&mut harness, Vec::new());
        hold.release();
    }

    // ── Corpora and queries while a scan runs ───────────────────────────────

    #[test]
    fn newer_corpora_do_not_abandon_a_scan_and_the_newest_is_searched_next() {
        let (hold, probe) = Hold::at_row(2);
        let (wake, wakes) = wake_channel();
        let mut search = SearchState {
            wake,
            ..open_search("x", probe)
        };
        give(&mut search, &["x", "-", "-"]);
        advance(&mut search);
        hold.wait_until_held();

        // As output streaming during the scan does.
        for rows in [
            ["x", "x", "-", "-"].as_slice(),
            &["x", "x", "x", "-", "-"],
            &["x", "x", "x", "x", "-", "-"],
        ] {
            give(&mut search, rows);
            advance(&mut search);
        }
        hold.release();

        next_answer(&mut search, &wakes);
        // The held scan's answer, unless the next has already replaced it.
        assert!(matches!(matched_rows(&search).len(), 1 | 4));
        next_answer(&mut search, &wakes);
        assert_eq!(matched_rows(&search), [0, 1, 2, 3]);

        // Ending the worker ends its wake sender, so the count is complete.
        search.close();
        search.wake = WindowWake::default();
        assert_eq!(wakes.iter().count(), 0, "the two in between are skipped");
    }

    #[test]
    fn a_held_scan_is_answered_from_its_own_corpus() {
        let (hold, probe) = Hold::at_row(1);
        let (wake, wakes) = wake_channel();
        let (second, second_probe) = Hold::at_row(4);
        // Hold the first row of the first scan, then the first row of the next.
        let first_hook = probe.before_row.expect("a hook");
        let second_hook = second_probe.before_row.expect("a hook");
        let probe = WorkerProbe {
            before_row: Some(Arc::new(move || {
                first_hook();
                second_hook();
            })),
            ..WorkerProbe::default()
        };
        let mut search = SearchState {
            wake,
            ..open_search("x", probe)
        };
        give(&mut search, &["x", "-", "-"]);
        advance(&mut search);
        hold.wait_until_held();
        give(&mut search, &["x", "x", "x"]);
        hold.release();

        second.wait_until_held();
        next_answer(&mut search, &wakes);
        assert_eq!(matched_rows(&search), [0], "the first scan ran to its end");
        second.release();
        next_answer(&mut search, &wakes);
        assert_eq!(matched_rows(&search), [0, 1, 2]);
    }

    #[test]
    fn a_query_submitted_before_the_corpus_is_extracted_searches_it() {
        let (hold, probe) = Hold::at_row(1);
        let (wake, wakes) = wake_channel();
        let mut search = SearchState {
            wake,
            ..open_search("first", probe)
        };
        give(&mut search, &["-"]);
        advance(&mut search);
        hold.wait_until_held();

        // Both wait for the worker: the corpus first, then the new query.
        give(&mut search, &["second"]);
        "second".clone_into(&mut search.query);
        advance(&mut search);
        hold.release();

        next_answer(&mut search, &wakes);
        assert_eq!(matched_rows(&search), [0]);
    }

    #[test]
    fn a_burst_of_queries_finishes_only_the_last() {
        let (hold, probe) = Hold::at_row(1);
        let (wake, wakes) = wake_channel();
        let mut search = SearchState {
            wake,
            ..open_search("a", probe)
        };
        give(&mut search, &["abcdef", "-"]);
        advance(&mut search);
        hold.wait_until_held();
        for query in ["ab", "abc", "abcd", "abcde"] {
            query.clone_into(&mut search.query);
            advance(&mut search);
        }
        hold.release();

        next_answer(&mut search, &wakes);
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0].col_end, 4);
        // Ending the worker ends its wake sender, so the count is complete.
        search.close();
        search.wake = WindowWake::default();
        assert_eq!(wakes.iter().count(), 0, "one finished scan, one wake");
    }

    #[test]
    fn an_answer_for_a_superseded_query_is_ignored() {
        let mut search = open_search("old", WorkerProbe::default());
        give(&mut search, &["old new"]);
        advance(&mut search);
        worker(&search).wait_for_answer();

        "new".clone_into(&mut search.query);
        // Reads the answer for "old", which is waiting, before it asks for
        // "new".
        advance(&mut search);
        assert_eq!(search.matches, Vec::new());
        assert!(matches!(search.status, SearchStatus::Searching { .. }));

        search.settle(ReflowGeneration::ZERO);
        assert_eq!(search.matches.len(), 1);
        assert_eq!(search.matches[0].col_start, 4);
    }

    #[test]
    fn an_answer_older_than_the_applied_reflow_is_dropped() {
        let applied = ReflowGeneration::ZERO.next();
        for (cut, matches) in [(ReflowGeneration::ZERO, 0), (applied, 1)] {
            let mut search = open_search("x", WorkerProbe::default());
            let _ = search.step_corpus(Some(corpus_at(&["x"], cut)), extent(1), cut, 0.0);
            search.advance_search(cut);
            worker(&search).wait_for_answer();

            search.advance_search(applied);
            assert_eq!(search.matches.len(), matches, "cut at {cut:?}");
        }
    }

    /// The scan has finished and its answer is waiting when the pane follows a
    /// renumbering: there is no scan left to stop, so only the frame's check of
    /// the answer keeps highlights off the old rows.
    #[test]
    fn a_frame_drops_an_unread_answer_after_following_a_renumbering() {
        let mut harness = ShowHarness::new();
        harness.view_state.search_state = open_search("alpha", WorkerProbe::default());
        let snap = harness.feed(b"alpha one\r\n");
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        worker(&harness.view_state.search_state).wait_for_answer();

        let narrow = harness.resize_to_cols(20);
        harness.follow_reflow(&narrow);
        assert!(harness.view_state.applied_reflow > ReflowGeneration::ZERO);
        harness.show_frame(&narrow, Vec::new());

        assert_eq!(harness.view_state.search_state.matches, Vec::new());
        assert!(matches!(
            harness.view_state.search_state.status,
            SearchStatus::Searching { .. }
        ));
    }

    #[test]
    fn a_renumbering_stops_the_scan_and_forgets_the_old_text() {
        let (hold, probe) = Hold::at_row(1);
        let (wake, wakes) = wake_channel();
        let mut search = SearchState {
            wake,
            ..open_search("x", probe)
        };
        give(&mut search, &["x", "x"]);
        advance(&mut search);
        hold.wait_until_held();

        search.invalidate_for_reflow();
        hold.release();
        give(&mut search, &["x"]);
        advance(&mut search);

        next_answer(&mut search, &wakes);
        assert_eq!(matched_rows(&search), [0]);
        search.close();
        search.wake = WindowWake::default();
        assert_eq!(wakes.iter().count(), 0, "the scan of old text never ended");
    }

    // ── What the bar is told ────────────────────────────────────────────────

    #[test]
    fn a_pending_search_keeps_the_old_matches_and_claims_nothing() {
        let (hold, probe) = Hold::at_row(3);
        let mut search = open_search("x", probe);
        give(&mut search, &["x", "-"]);
        search.settle(ReflowGeneration::ZERO);
        assert_eq!(search.matches.len(), 1);

        "absent".clone_into(&mut search.query);
        advance(&mut search);
        hold.wait_until_held();
        assert!(matches!(search.status, SearchStatus::Searching { .. }));
        assert_eq!(search.matches.len(), 1, "the old match stays");
        assert!(!search.found_nothing());

        hold.release();
        search.settle(ReflowGeneration::ZERO);
        assert!(search.found_nothing());
    }

    #[test]
    fn a_pattern_error_outlasts_the_search_of_the_next_query() {
        let (hold, probe) = Hold::at_row(1);
        let mut search = SearchState {
            regex_mode: true,
            ..open_search("(x", probe)
        };
        give(&mut search, &["x"]);
        search.settle(ReflowGeneration::ZERO);
        let error = search.query_error().cloned().expect("refused");

        "x".clone_into(&mut search.query);
        advance(&mut search);
        hold.wait_until_held();
        assert_eq!(search.query_error(), Some(&error));
        assert!(!search.found_nothing());
        hold.release();
        search.settle(ReflowGeneration::ZERO);
        assert_eq!(search.query_error(), None);
    }

    #[test]
    fn a_refused_start_reports_search_unavailable() {
        let mut harness = ShowHarness::new();
        let probe = WorkerProbe {
            start: Start::Refused,
            ..WorkerProbe::default()
        };
        harness.view_state.search_state = open_search("x", probe);
        let snap = harness.feed(b"x");
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        harness.show_frame(&snap, Vec::new());

        assert_eq!(
            harness.view_state.search_state.status,
            SearchStatus::Unavailable
        );
        assert!(painted(&harness, "Search unavailable"));
        assert!(!painted(&harness, "No matches"));
        // Nothing more is fetched for a search that cannot run.
        let _ = harness.input_rx.try_iter().count();
        let snap = harness.feed(b"\r\nmore");
        harness.show_frame(&snap, Vec::new());
        assert!(
            harness.input_rx.try_iter().all(|event| !matches!(
                event,
                freminal_terminal_emulator::io::InputEvent::RequestSearchBuffer
            )),
            "no corpus is requested"
        );
    }

    #[test]
    fn a_dead_worker_wakes_the_window_and_reports_search_unavailable() {
        let probe = WorkerProbe {
            before_row: Some(Arc::new(|| panic!("the test kills the search thread"))),
            ..WorkerProbe::default()
        };
        let (wake, wakes) = wake_channel();
        let mut search = SearchState {
            wake,
            ..open_search("x", probe)
        };
        give(&mut search, &["x"]);
        advance(&mut search);

        next_answer(&mut search, &wakes);
        assert_eq!(search.status, SearchStatus::Unavailable);

        // Closing and opening again tries a new thread.
        search.close();
        search.is_open = true;
        search.probe = WorkerProbe::default();
        give(&mut search, &["x"]);
        search.settle(ReflowGeneration::ZERO);
        assert_eq!(search.matches.len(), 1);
    }

    #[test]
    fn a_finished_search_wakes_the_window_once() {
        let (wake, wakes) = wake_channel();
        let mut search = SearchState {
            wake,
            ..open_search("x", WorkerProbe::default())
        };
        give(&mut search, &["x"]);
        advance(&mut search);
        next_answer(&mut search, &wakes);
        assert_eq!(search.matches.len(), 1);

        search.close();
        search.wake = WindowWake::default();
        assert_eq!(wakes.iter().count(), 0);
    }

    // ── The thread's life ───────────────────────────────────────────────────

    #[test]
    fn closing_and_dropping_both_end_the_thread() {
        for end in [
            (|mut search: SearchState| {
                search.close();
                Some(search)
            }) as fn(SearchState) -> Option<SearchState>,
            |search| {
                drop(search);
                None
            },
        ] {
            let (ended_tx, ended) = crossbeam_channel::unbounded();
            let probe = WorkerProbe {
                ended: Some(ended_tx),
                ..WorkerProbe::default()
            };
            let mut search = open_search("x", probe);
            give(&mut search, &["x"]);
            search.settle(ReflowGeneration::ZERO);
            assert!(ended.try_recv().is_err(), "still running");

            let _kept = end(search);
            ended.recv_timeout(GUARD).expect("the thread ends");
        }
    }

    // ── Where the work happens ──────────────────────────────────────────────

    /// Extractions, compilations and scans made by the calling thread.
    fn work_here() -> (usize, usize, usize) {
        (
            EXTRACTIONS.with(std::cell::Cell::get),
            COMPILATIONS.with(std::cell::Cell::get),
            SCANS.with(std::cell::Cell::get),
        )
    }

    #[test]
    fn the_gui_thread_neither_extracts_compiles_nor_scans() {
        let mut harness = ShowHarness::new();
        let threads: Arc<Mutex<Vec<ThreadId>>> = Arc::default();
        let seen = Arc::clone(&threads);
        let probe = WorkerProbe {
            before_row: Some(Arc::new(move || {
                seen.lock()
                    .expect("no poison")
                    .push(std::thread::current().id());
            })),
            ..WorkerProbe::default()
        };
        let before = work_here();

        // An empty query first: its corpus is extracted too, but not here.
        harness.view_state.search_state = open_search("", probe);
        let snap = harness.feed(b"hello");
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        harness.view_state.search_state.query = "hello".to_owned();
        harness.show_frame(&snap, Vec::new());
        settle_frames(&mut harness);

        assert_eq!(harness.view_state.search_state.matches.len(), 1);
        assert_eq!(work_here(), before);
        let threads = threads.lock().expect("no poison");
        assert!(!threads.is_empty());
        assert!(threads.iter().all(|&id| id != std::thread::current().id()));
        drop(threads);
    }

    // ── The work itself ─────────────────────────────────────────────────────

    /// Run `searcher` until it has nothing left to do, returning its answers.
    fn run(searcher: &mut Searcher, shared: &Shared) -> Vec<SearchAnswer> {
        let mut answers = Vec::new();
        loop {
            match searcher.step(shared, &WorkerProbe::default()) {
                Step::Worked(answer) => answers.extend(answer),
                Step::Idle => return answers,
            }
        }
    }

    /// The query is compiled again only when it or a toggle changes, and a
    /// refused one is not compiled again for a new corpus.
    #[test]
    fn a_compiled_query_is_reused_until_the_query_changes() {
        let shared = Shared::default();
        let mut searcher = Searcher::default();
        let order = |text: &str, syntax, case| {
            let revision = shared.revision.fetch_add(1, Ordering::Release) + 1;
            shared.order.store(Arc::new(Order {
                query: Some(Arc::new(SearchQuery {
                    text: text.to_owned(),
                    syntax,
                    case,
                })),
                era: 0,
                revision,
            }));
        };
        let post = || {
            shared.corpus.store(Some(Arc::new(PostedCorpus {
                corpus: corpus(&["x"]),
                era: 0,
            })));
        };
        let compilations = || COMPILATIONS.with(std::cell::Cell::get);
        let before = compilations();

        order("x", QuerySyntax::Literal, CaseMatching::Insensitive);
        post();
        assert_eq!(run(&mut searcher, &shared).len(), 1);
        post();
        assert_eq!(run(&mut searcher, &shared).len(), 1);
        assert_eq!(compilations() - before, 1);

        order("xy", QuerySyntax::Literal, CaseMatching::Insensitive);
        let _ = run(&mut searcher, &shared);
        order("xy", QuerySyntax::Regex, CaseMatching::Insensitive);
        let _ = run(&mut searcher, &shared);
        order("xy", QuerySyntax::Regex, CaseMatching::Sensitive);
        let _ = run(&mut searcher, &shared);
        assert_eq!(compilations() - before, 4);

        order("(", QuerySyntax::Regex, CaseMatching::Sensitive);
        for _ in 0..2 {
            post();
            let answers = run(&mut searcher, &shared);
            assert!(answers[0].outcome.is_err());
        }
        assert_eq!(compilations() - before, 5);
    }

    #[test]
    fn debug_output_holds_no_query_text() {
        let mut search = open_search("secret", WorkerProbe::default());
        give(&mut search, &["secret"]);
        advance(&mut search);
        let printed = format!("{:?}", search.worker);
        assert!(!printed.contains("secret"), "{printed}");
    }
}
