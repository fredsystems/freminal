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
//! A different query, a re-wrap or other renumbering that cannot be followed,
//! or closing. A newer corpus does not: while output streams one arrives
//! several times a second, and a scan longer than that gap would never finish.
//! It waits, replacing any other that waits, and is searched next.
//!
//! # Rows that move while a search runs
//!
//! A scroll above pinned lines, or an unscroll, renumbers rows by splicing.
//! That can happen on every frame, so it stops nothing. Instead the pane keeps
//! the splices it follows ([`SpliceHistory`]) and hands them over with the
//! query; the thread brings its matches up to date through them when a scan
//! ends, and says which generation they reached.
//!
//! The history folds the splices together wherever nothing can still need the
//! generation between two of them. Whatever can (a corpus, the text made from
//! it, a chain handed to the thread, an unread answer) holds a [`Boundary`]
//! for it, so the reference count says whether it is still wanted.

use std::fmt;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use arc_swap::{ArcSwap, ArcSwapOption};
use crossbeam_channel::{Receiver, Sender};
use freminal_terminal_emulator::{
    MappedCell, ReflowEntry, ReflowGeneration, ReflowRemap,
    io::SearchCorpus,
    snapshot::{BufferExtent, OutputGeneration},
};

use super::search_engine::{
    CaseMatching, CompiledQuery, MatchSpan, QueryError, QuerySyntax, ScanControl, ScanOutcome,
    ScanStep, SearchQuery, SearchResults, SearchText,
};

/// The revision that tells the worker to end.
const CLOSED: u64 = u64::MAX;

/// A reflow generation that something may still have to translate rows from.
///
/// Its holder keeps it alive; [`SpliceHistory`] keeps the splices on either
/// side of it apart for as long as anyone else holds it.
pub type Boundary = Arc<ReflowGeneration>;

/// The splices between two generations, folded into one translation.
#[derive(Debug, Clone)]
pub struct SpliceLink {
    start: ReflowGeneration,
    end: ReflowGeneration,
    remap: Arc<ReflowRemap>,
}

/// The remaps that carry rows numbered at `from` to the generation `end`,
/// where `links` lead. `None` when `from` cannot be translated: it is older
/// than the links reach, newer than `end`, or inside one of them.
fn links_since(
    links: &[SpliceLink],
    end: ReflowGeneration,
    from: ReflowGeneration,
) -> Option<&[SpliceLink]> {
    if from == end {
        return Some(&[]);
    }
    let first = links.iter().position(|link| link.start == from)?;
    links.get(first..)
}

/// Where `span` is after `stages`, or `None` when its text is gone. Only
/// meaningful for splice-only stages, which keep every row's text and columns,
/// so a single-row span stays a single-row span.
pub fn carry_span<'a>(
    stages: impl IntoIterator<Item = &'a ReflowRemap>,
    span: MatchSpan,
) -> Option<MatchSpan> {
    stages.into_iter().try_fold(span, |span, stage| {
        let MappedCell::At(row, col_start) = stage.follow_cell(span.row, span.col_start) else {
            return None;
        };
        let MappedCell::At(end_row, col_end) = stage.follow_cell(span.row, span.col_end) else {
            return None;
        };
        (row == end_row).then_some(MatchSpan {
            row,
            col_start,
            col_end,
        })
    })
}

/// The splices up to one generation, as handed to the worker.
#[derive(Debug, Default)]
pub struct SpliceChain {
    links: Vec<SpliceLink>,
    /// The generation the links lead to.
    end: Boundary,
}

/// The splices a searching pane has followed that something outstanding still
/// needs, oldest first.
#[derive(Debug, Default)]
pub struct SpliceHistory {
    links: Vec<SpliceLink>,
    /// The generation the pane had followed when links were last added.
    end: Boundary,
    /// Every other generation handed out, while someone still holds it.
    pins: Vec<Boundary>,
}

impl SpliceHistory {
    /// Add the entries the pane has just followed, up to `applied`.
    pub fn extend<'a>(
        &mut self,
        entries: impl IntoIterator<Item = &'a ReflowEntry>,
        applied: ReflowGeneration,
    ) {
        for entry in entries {
            // Links that do not lead on to this entry lead nowhere.
            if self
                .links
                .last()
                .is_some_and(|link| link.end != entry.start())
            {
                self.links.clear();
            }
            self.links.push(SpliceLink {
                start: entry.start(),
                end: entry.generation(),
                remap: Arc::new(entry.remap().clone()),
            });
        }
        let previous = std::mem::replace(&mut self.end, Arc::new(applied));
        self.pins.push(previous);
    }

    /// A boundary for something cut at `generation`.
    ///
    /// Markers no longer held by anyone are dropped first. A pane whose output
    /// only appends never splices, so never prunes, and would otherwise keep
    /// one for every corpus it ever accepted.
    ///
    /// At most seven are kept besides `end`, because each is held by one of
    /// these, and each of these holds one:
    ///
    /// - the corpus waiting in the slot for the search thread;
    /// - the corpus the thread has taken and not yet extracted;
    /// - the text the thread holds;
    /// - the order, or the answer made from it, that the thread is working on;
    /// - the answer waiting in the slot for the pane;
    /// - the answer the pane holds until it has followed that far;
    /// - the marker made here, for the corpus about to be posted.
    pub fn boundary(&mut self, generation: ReflowGeneration) -> Boundary {
        self.pins.retain(|pin| Arc::strong_count(pin) > 1);
        let boundary = Arc::new(generation);
        self.pins.push(Arc::clone(&boundary));
        boundary
    }

    /// Forget the splices nothing can need, and fold together those whose
    /// shared generation nothing can start at. A corpus still being requested
    /// will be cut at `requested` or later, at a generation not yet known.
    ///
    /// Returns whether the links changed.
    pub fn prune(&mut self, requested: Option<ReflowGeneration>) -> bool {
        self.pins.retain(|pin| Arc::strong_count(pin) > 1);
        let before = self.links.len();
        let Some(oldest) = self.pins.iter().map(|pin| **pin).chain(requested).min() else {
            self.links.clear();
            return before > 0;
        };
        self.links.retain(|link| link.end > oldest);
        let needed = |generation: ReflowGeneration| {
            requested.is_some_and(|since| generation >= since)
                || self.pins.iter().any(|pin| **pin == generation)
        };
        let mut folded: Vec<SpliceLink> = Vec::with_capacity(self.links.len());
        for link in self.links.drain(..) {
            match folded.last_mut() {
                Some(last) if !needed(last.end) => {
                    last.end = link.end;
                    Arc::make_mut(&mut last.remap).chain(Arc::unwrap_or_clone(link.remap));
                }
                _ => folded.push(link),
            }
        }
        self.links = folded;
        self.links.len() != before
    }

    /// What the worker is handed.
    #[must_use]
    pub fn chain(&self) -> Arc<SpliceChain> {
        Arc::new(SpliceChain {
            links: self.links.clone(),
            end: Arc::clone(&self.end),
        })
    }

    /// The stages kept, in all links.
    #[must_use]
    pub fn stage_count(&self) -> usize {
        self.links.iter().fold(0usize, |total, link| {
            total.saturating_add(link.remap.stage_count())
        })
    }

    /// The remaps that carry rows numbered at `from` to `applied`, where the
    /// pane is, or `None` when they cannot be. They never can when the pane has
    /// followed something that was not added here.
    pub fn since(
        &self,
        from: ReflowGeneration,
        applied: ReflowGeneration,
    ) -> Option<impl Iterator<Item = &ReflowRemap>> {
        links_since(&self.links, *self.end, from)
            .filter(|_| *self.end == applied)
            .map(|links| links.iter().map(|link| link.remap.as_ref()))
    }
}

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
    /// The output generation of that corpus.
    pub output_generation: OutputGeneration,
    /// The reflow generation the matches' rows are numbered in.
    pub reflow: Boundary,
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
    /// How many times the rows have been renumbered beyond following. Text and
    /// corpora from before the latest time name the wrong rows.
    era: u64,
    /// Counts the orders that stop a scan of the one before.
    revision: u64,
    /// The splices followed, to bring matches up to date through.
    chain: Arc<SpliceChain>,
}

/// A corpus on its way to the worker.
struct PostedCorpus {
    corpus: SearchCorpus,
    /// The generation it was cut at.
    reflow: Boundary,
    /// [`Order::era`] when the GUI handed it over.
    era: u64,
    /// Counts the corpora posted to this worker.
    serial: u64,
}

/// The slots the two threads share.
#[derive(Default)]
struct Shared {
    order: ArcSwap<Order>,
    /// The revision of the newest [`Order`], stored after it; [`CLOSED`] ends
    /// the worker. A scan reads it before each row.
    revision: AtomicU64,
    corpus: ArcSwapOption<PostedCorpus>,
    /// The [`PostedCorpus::serial`] of the newest corpus the worker has taken,
    /// to search it or to throw it away.
    taken: AtomicU64,
    /// The serial of the corpus the GUI is holding a request back for: taking
    /// it, or a later one, has to wake the window.
    awaited: AtomicU64,
    message: ArcSwapOption<WorkerMessage>,
    /// How many times the doorbell has been rung, for a test to compare
    /// [`Self::settled`] with.
    #[cfg(test)]
    rung: AtomicU64,
    /// The rings the worker had seen when it last found nothing to do;
    /// `u64::MAX` once the thread has ended. Every wake for that work has been
    /// sent by then.
    #[cfg(test)]
    settled: AtomicU64,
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
    chain: Arc<SpliceChain>,
    /// The serial of the last corpus posted.
    posted: u64,
    /// Corpora up to this serial will never be searched.
    abandoned: u64,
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
            chain: Arc::default(),
            posted: 0,
            abandoned: 0,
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

    /// The rows were renumbered in a way that cannot be followed: stop any
    /// scan, and forget the text and every corpus handed over so far.
    pub fn renumbered(&mut self) {
        self.era += 1;
        // A corpus still waiting is thrown away, so it holds no request back.
        self.abandoned = self.posted;
        self.chain = Arc::default();
        self.publish_order();
    }

    /// Hand over the splices followed. A running scan continues, and uses them
    /// when it ends.
    pub fn follow(&mut self, chain: Arc<SpliceChain>) {
        self.chain = chain;
        self.store_order();
    }

    /// Hand over a corpus, cut at `reflow`, to be searched, replacing one
    /// still waiting.
    pub fn post_corpus(&mut self, corpus: SearchCorpus, reflow: Boundary) {
        self.posted += 1;
        self.shared.corpus.store(Some(Arc::new(PostedCorpus {
            corpus,
            reflow,
            era: self.era,
            serial: self.posted,
        })));
        self.ring();
    }

    /// Whether a posted corpus is still to be searched: the worker has not yet
    /// taken it.
    #[must_use]
    pub fn corpus_is_waiting(&self) -> bool {
        self.posted > self.abandoned && self.shared.taken.load(Ordering::SeqCst) < self.posted
    }

    /// [`Self::corpus_is_waiting`], for a caller that holds something back
    /// while it is: when this returns `true` the worker wakes the window once
    /// it takes the corpus.
    #[must_use]
    pub fn hold_for_waiting_corpus(&self) -> bool {
        if !self.corpus_is_waiting() {
            return false;
        }
        self.shared.awaited.store(self.posted, Ordering::SeqCst);
        // Looked at again: it may have been taken before the worker could see
        // that the window has to be told. Both sides store and then load, in
        // one order for both, so at least one sees the other.
        self.corpus_is_waiting()
    }

    /// Take what the worker has left since the last call.
    #[must_use]
    pub fn take_message(&self) -> Option<WorkerMessage> {
        self.shared.message.swap(None).map(Arc::unwrap_or_clone)
    }

    fn publish_order(&mut self) {
        self.revision += 1;
        self.store_order();
        self.shared.revision.store(self.revision, Ordering::Release);
        self.ring();
    }

    fn store_order(&self) {
        self.shared.order.store(Arc::new(Order {
            query: self.query.clone(),
            era: self.era,
            revision: self.revision,
            chain: Arc::clone(&self.chain),
        }));
    }

    fn ring(&self) {
        // Full: a ring is already pending. Disconnected: the thread has ended,
        // which it reports in the message slot.
        #[cfg(test)]
        self.shared.rung.fetch_add(1, Ordering::SeqCst);
        let _ = self.doorbell.try_send(());
    }

    /// Block until the thread has done all it was rung for and sent the wakes
    /// for it, or has ended.
    ///
    /// # Panics
    ///
    /// When it does not get there in time.
    #[cfg(test)]
    pub fn wait_until_idle(&self) {
        let deadline = std::time::Instant::now() + tests::GUARD;
        while self.shared.settled.load(Ordering::SeqCst) < self.shared.rung.load(Ordering::SeqCst) {
            assert!(
                std::time::Instant::now() < deadline,
                "the search thread never went idle"
            );
            std::thread::yield_now();
        }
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
    output_generation: OutputGeneration,
    reflow: Boundary,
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

/// Bring the matches found in `text` up to where `order`'s splices lead.
///
/// Returns the answer's rows and generation, or `None` when there is nothing
/// to say: the splices do not reach back to the text, or a newer order stops
/// the work.
fn bring_forward(
    shared: &Shared,
    order: &Order,
    text: &Boundary,
    mut results: SearchResults,
) -> Option<(SearchResults, Boundary)> {
    let chain = &order.chain;
    // Text cut past the splices is already numbered as it will be: the answer
    // waits for the pane to get there.
    if **text > *chain.end {
        return Some((results, Arc::clone(text)));
    }
    let links = links_since(&chain.links, *chain.end, **text)?;
    if !links.is_empty() {
        let mut kept = Vec::with_capacity(results.matches.len());
        for span in results.matches {
            if shared.revision.load(Ordering::Acquire) > order.revision {
                return None;
            }
            kept.extend(carry_span(
                links.iter().map(|link| link.remap.as_ref()),
                span,
            ));
        }
        results.matches = kept;
    }
    Some((results, Arc::clone(&chain.end)))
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
    fn step(
        &mut self,
        shared: &Shared,
        wake: &WindowWake,
        #[cfg(test)] probe: &tests::WorkerProbe,
    ) -> Step {
        // The corpus before the order: the GUI stores an order before it posts
        // a corpus of that era.
        receive_corpus(shared, &mut self.waiting);
        let order = shared.order.load_full();
        // Told to the GUI before the corpus is worked on: it may be waiting
        // to ask for the next one, and nothing else need wake it.
        let take = |serial: u64| {
            shared.taken.store(serial, Ordering::SeqCst);
            if shared.awaited.load(Ordering::SeqCst) >= serial {
                wake.wake();
            }
        };
        if let Some(stale) = self.waiting.take_if(|posted| posted.era < order.era) {
            take(stale.serial);
        }
        self.text = self.text.take().filter(|text| text.era >= order.era);

        if let Some(posted) = self.waiting.take() {
            take(posted.serial);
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
                output_generation: corpus.output_generation,
                reflow: Arc::clone(&posted.reflow),
                era: posted.era,
                serial: self.extractions,
            });
        }

        let Some(query) = order.query.clone().filter(|query| !query.text.is_empty()) else {
            return Step::Idle;
        };
        let Some(text) = self.text.as_ref() else {
            return Step::Idle;
        };
        let revision = order.revision;
        if self.answered == Some((revision, text.serial)) {
            return Step::Idle;
        }
        // Its splices will be out of date by the time the scan ends, and
        // holding them would keep the pane from folding them.
        drop(order);

        let compiled = match self.compiled.take() {
            Some(compiled) if compiled.0 == query => compiled,
            _ => (
                Arc::clone(&query),
                CompiledQuery::new(SearchQuery::clone(&query)),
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

        let Some(outcome) = outcome else {
            return Step::Worked(None);
        };
        let latest = shared.order.load_full();
        if latest.era > text.era {
            return Step::Worked(None);
        }
        self.answered = Some((revision, text.serial));
        let numbered = match outcome {
            Ok(results) => bring_forward(shared, &latest, &text.reflow, results)
                .map(|(results, reflow)| (Ok(results), reflow)),
            // A refusal names no row.
            Err(error) => Some((Err(error), Arc::clone(&text.reflow))),
        };
        Step::Worked(numbered.map(|(outcome, reflow)| SearchAnswer {
            query,
            extent: text.extent,
            output_generation: text.output_generation,
            reflow,
            outcome,
        }))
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
        // After the last wake.
        #[cfg(test)]
        self.shared.settled.store(u64::MAX, Ordering::SeqCst);
    }
}

impl Worker {
    fn run(mut self) {
        let _notice = DeathNotice {
            shared: Arc::clone(&self.shared),
            wake: self.wake.clone(),
        };
        while self.shared.revision.load(Ordering::Acquire) != CLOSED {
            // Read before the work is looked at.
            #[cfg(test)]
            let rung = self.shared.rung.load(Ordering::SeqCst);
            let step = self.searcher.step(
                &self.shared,
                &self.wake,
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
                    #[cfg(test)]
                    self.shared.settled.store(rung, Ordering::SeqCst);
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
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::thread::ThreadId;
    use std::time::Duration;

    use freminal_common::buffer_states::cluster_table::{ClusterTable, ClusterTableView};
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::buffer_states::tchar::TChar;

    use conv2::ValueFrom;

    use crate::gui::search_engine::{
        COMPILATIONS, EXTRACTIONS, MATCH_CAP, MatchTotal, SCANS, SEARCH_TEXT_LIMIT, SearchedRows,
    };
    use crate::gui::test_support::ShowHarness;
    use crate::gui::view_state::{
        BufferRequestState, CorpusRequest, LogicalCell, SEARCH_CHAIN_STAGE_LIMIT, SearchState,
        SearchStatus, ViewState,
    };
    use freminal_terminal_emulator::{
        MAX_REFLOW_LOG_ENTRIES, ReflowLog, io::InputEvent, snapshot::TerminalSnapshot,
    };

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

        /// A probe whose worker stops at the first row it is asked about
        /// once the flag is set, and only that once.
        fn once_armed() -> (Self, WorkerProbe, Arc<AtomicBool>) {
            let armed = Arc::new(AtomicBool::new(false));
            let (entered_tx, entered) = crossbeam_channel::unbounded();
            let (release, release_rx) = crossbeam_channel::unbounded::<()>();
            let expired = Arc::new(AtomicUsize::new(0));
            let timed_out = Arc::clone(&expired);
            let flag = Arc::clone(&armed);
            let probe = WorkerProbe {
                before_row: Some(Arc::new(move || {
                    if flag.swap(false, Ordering::SeqCst) {
                        let _ = entered_tx.send(());
                        if release_rx.recv_timeout(GUARD).is_err() {
                            timed_out.fetch_add(1, Ordering::SeqCst);
                        }
                    }
                })),
                ..WorkerProbe::default()
            };
            let hold = Self {
                entered,
                release,
                expired,
            };
            (hold, probe, armed)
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
            output_generation: OutputGeneration::ZERO,
            cut_cost: Duration::ZERO,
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
            OutputGeneration::ZERO,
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
        harness.follow_reflow(&snap);
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        hold.wait_until_held();
        (harness, hold, wakes)
    }

    fn frames(harness: &mut ShowHarness, events: Vec<egui::Event>) {
        let snap = harness.feed(b"");
        harness.follow_reflow(&snap);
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

    /// The search thread applies the text limit, and says so with its answer.
    #[test]
    fn rows_past_the_text_limit_are_reported_as_not_searched() {
        let mut clusters = ClusterTable::new();
        let block = clusters
            .intern_multicell(&"x".repeat(4096))
            .expect("there is room for one");
        // One byte over the limit, with the row below it.
        let mut chars = vec![TChar::Cluster(block); SEARCH_TEXT_LIMIT / 4096];
        chars.extend([TChar::NewLine, TChar::Ascii(b'a')]);
        let corpus = SearchCorpus {
            widths: vec![1; chars.len()],
            chars,
            clusters: clusters.view(),
            ..corpus(&["-", "-"])
        };
        let (wake, wakes) = wake_channel();
        let mut search = SearchState {
            wake,
            ..open_search("a", WorkerProbe::default())
        };
        let _ = search.step_corpus(
            Some(corpus),
            extent(2),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.0,
        );
        advance(&mut search);
        next_answer(&mut search, &wakes);
        assert_eq!(matched_rows(&search), [1]);
        assert_eq!(search.searched_rows, SearchedRows::NewestOnly);

        "x".clone_into(&mut search.query);
        advance(&mut search);
        next_answer(&mut search, &wakes);
        assert!(search.found_nothing());
        assert_eq!(search.searched_rows, SearchedRows::NewestOnly);

        give(&mut search, &["x"]);
        advance(&mut search);
        next_answer(&mut search, &wakes);
        assert_eq!(matched_rows(&search), [0]);
        assert_eq!(search.searched_rows, SearchedRows::All, "it all fits again");
    }

    #[test]
    fn frames_return_while_a_scan_is_held_through_typing_and_a_new_corpus() {
        let (mut harness, hold, _wakes) = held_pane("alpha");
        frames(&mut harness, Vec::new());
        assert!(!painted(&harness, "Searching\u{2026}"), "held");
        // Past the hold, with no input and no answer. Each pass is a sixtieth
        // of a second.
        for _ in 0..5 {
            frames(&mut harness, Vec::new());
        }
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
            let _ = search.step_corpus(
                Some(corpus_at(&["x"], cut)),
                extent(1),
                OutputGeneration::ZERO,
                cut,
                0.0,
            );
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
        harness.follow_reflow(&snap);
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

    // ── Rows that move while a search runs ──────────────────────────────────

    /// A pane with search open for "needle" over lines that alternately hold
    /// it and do not, and a pinned last line holding it, under a scroll region
    /// that starts on the first row. Each line feed there renumbers the pinned
    /// line.
    fn pinned_pane(probe: WorkerProbe) -> (ShowHarness, TerminalSnapshot) {
        let mut harness = ShowHarness::new();
        harness.view_state.search_state = open_search("needle", probe);
        let _ = harness.feed("needle\r\n-\r\n".repeat(20).as_bytes());
        let snap = harness.feed(b"\x1b[12;1Hneedle pinned\x1b[1;11r\x1b[11;1H");
        harness.follow_reflow(&snap);
        (harness, snap)
    }

    /// Scroll the region by one line, as output does, and follow it.
    fn scroll(harness: &mut ShowHarness) -> TerminalSnapshot {
        let applied = harness.view_state.applied_reflow;
        let snap = harness.feed(b"\r\n-");
        harness.follow_reflow(&snap);
        assert!(
            harness.view_state.applied_reflow > applied,
            "fixture: the line feed spliced"
        );
        snap
    }

    /// Every match is on a "needle", and one is on the pinned line.
    fn assert_on_needles(harness: &ShowHarness, snap: &TerminalSnapshot) {
        let matches = &harness.view_state.search_state.matches;
        assert!(matches.len() >= 20, "{matches:?}");
        for m in matches {
            for (col, letter) in [(m.col_start, "n"), (m.col_end, "e")] {
                let cell = LogicalCell { row: m.row, col };
                assert_eq!(harness.text_at(cell), letter, "{m:?}");
            }
        }
        let pinned = harness.row_starting_with(snap, "needle pinned");
        assert!(
            matches.iter().any(|m| m.row == pinned),
            "no match on the pinned line, row {pinned:?}: {matches:?}"
        );
    }

    #[test]
    fn a_scan_held_while_the_region_scrolls_answers_with_the_rows_as_they_are_then() {
        let (hold, mut probe) = Hold::at_row(2);
        // How many scans the worker's thread has begun.
        let scans = Arc::new(AtomicUsize::new(0));
        let seen = Arc::clone(&scans);
        let stop_there = probe.before_row.take().expect("a hook");
        probe.before_row = Some(Arc::new(move || {
            seen.store(SCANS.with(std::cell::Cell::get), Ordering::SeqCst);
            stop_there();
        }));
        let (mut harness, snap) = pinned_pane(probe);
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        hold.wait_until_held();

        let mut snap = snap;
        for _ in 0..30 {
            snap = scroll(&mut harness);
        }
        hold.release();
        harness.settle_search();

        assert_on_needles(&harness, &snap);
        assert_eq!(scans.load(Ordering::SeqCst), 1, "the held scan ran on");
    }

    /// The thread holds the text of one corpus while the next waits, so the
    /// pane has to keep the generation of each apart from what follows.
    #[test]
    fn a_waiting_corpus_is_carried_through_splices_followed_after_it_arrived() {
        let (hold, probe) = Hold::at_row(2);
        let (mut harness, snap) = pinned_pane(probe);
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        hold.wait_until_held();

        let _ = scroll(&mut harness);
        let snap = harness.feed(b"\r\nneedle new");
        harness.follow_reflow(&snap);
        // As a frame does before the PTY thread cuts a corpus: a request is in
        // flight, so its generation is kept until the reply arrives.
        let search = &mut harness.view_state.search_state;
        search.buffer_request_state = BufferRequestState::Pending;
        search.requested_reflow = harness.view_state.applied_reflow;
        let second = harness.emulator_search_corpus();
        let snap = scroll(&mut harness);
        harness.send_corpus(second);
        harness.show_frame(&snap, Vec::new());
        let mut snap = snap;
        for _ in 0..5 {
            snap = scroll(&mut harness);
        }
        hold.release();
        // The held scan's answer, then the waiting corpus's.
        worker(&harness.view_state.search_state).wait_for_answer();
        worker(&harness.view_state.search_state).wait_for_answer();
        harness.show_frame(&snap, Vec::new());

        assert_on_needles(&harness, &snap);
        let new = harness.row_starting_with(&snap, "needle new");
        let matches = &harness.view_state.search_state.matches;
        assert!(matches.iter().any(|m| m.row == new), "{matches:?}");
    }

    // ── A search that output starves recovers by itself ─────────────────────

    /// A frame of a 60 Hz window.
    const FRAME: f64 = 1.0 / 60.0;

    /// A window that draws only when something asks it to, and takes no input.
    struct IdleWindow {
        harness: ShowHarness,
        wakes: Receiver<()>,
        now: f64,
        /// Corpus requests sent and not answered.
        requests: usize,
        /// What the bar's counter said after each frame drawn, and when.
        said: Vec<(f64, String)>,
    }

    impl IdleWindow {
        fn new(harness: ShowHarness, wakes: Receiver<()>) -> Self {
            Self {
                harness,
                wakes,
                now: 1.0,
                requests: 0,
                said: Vec::new(),
            }
        }

        /// An open search for `query` over what `setup` puts in the terminal,
        /// answered.
        fn searched(query: &str, setup: &[u8]) -> Self {
            let mut harness = ShowHarness::new();
            let (wake, wakes) = wake_channel();
            harness.view_state.search_state = SearchState {
                wake,
                ..open_search(query, WorkerProbe::default())
            };
            let _ = harness.feed(setup);
            let mut window = Self::new(harness, wakes);
            window.frame(&[]);
            let _ = window.idle();
            assert!(!window.matches().is_empty(), "fixture: searched");
            window
        }

        fn matches(&self) -> &[MatchSpan] {
            &self.harness.view_state.search_state.matches
        }

        /// Publish `batches` one by one, then follow them and draw.
        fn frame(&mut self, batches: &[&[u8]]) -> TerminalSnapshot {
            let mut snap = self.harness.feed(b"");
            for batch in batches {
                snap = self.harness.feed(batch);
            }
            self.harness.follow_reflow(&snap);
            self.draw(&snap);
            snap
        }

        fn draw(&mut self, snap: &TerminalSnapshot) {
            // One frame serves however many wakes came before it.
            while self.wakes.try_recv().is_ok() {}
            self.harness.frame_time = Some(self.now);
            self.harness.show_frame(snap, Vec::new());
            let counter = self
                .harness
                .text_paints
                .iter()
                .map(|(_, text, _)| text.as_str())
                .find(|text| is_counter(text))
                .unwrap_or_default()
                .to_owned();
            self.said.push((self.now, counter));
            while let Ok(sent) = self.harness.input_rx.try_recv() {
                match sent {
                    InputEvent::RequestSearchBuffer => self.requests += 1,
                    InputEvent::ReflowApplied(generation) => {
                        self.harness.acknowledge_reflow(generation);
                    }
                    _ => {}
                }
            }
        }

        /// Answer every request sent, as the PTY thread does.
        fn serve(&mut self) {
            for _ in 0..std::mem::take(&mut self.requests) {
                self.harness.send_search_reply();
            }
        }

        /// Draw, with no output and no input, every frame that is asked for,
        /// until nothing asks. Returns when each frame was drawn, in seconds
        /// from the start, what asked for it, and how many matches it left.
        ///
        /// A search takes no time on this clock: the thread finishes what it
        /// has been given before the next frame is chosen.
        fn idle(&mut self) -> Vec<(f64, &'static str, usize)> {
            let started = self.now;
            let mut drawn = Vec::new();
            let mut delay = self.harness.cache.take_pending_repaint_delay();
            while drawn.len() < 200 {
                let asked_by = if self.requests > 0 {
                    // The PTY thread repaints the window when it answers.
                    self.serve();
                    self.now += FRAME;
                    "corpus"
                } else {
                    if let WorkerSlot::Running(worker) =
                        &self.harness.view_state.search_state.worker
                    {
                        worker.wait_until_idle();
                    }
                    if self.wakes.try_recv().is_ok() {
                        self.now += FRAME;
                        "search"
                    } else if let Some(wait) = delay {
                        self.now += wait.as_secs_f64().max(FRAME);
                        "timer"
                    } else {
                        return drawn;
                    }
                };
                self.frame(&[]);
                delay = self.harness.cache.take_pending_repaint_delay();
                drawn.push((self.now - started, asked_by, self.matches().len()));
            }
            panic!("the window never goes idle: {drawn:?}");
        }

        /// Once output has stopped: the search comes back by itself, on the
        /// right rows, and stays.
        fn assert_recovers(&mut self, expected: usize, pinned: &str) {
            assert_eq!(self.matches(), [], "fixture: nothing is shown");
            let drawn = self.idle();
            assert_eq!(self.matches().len(), expected, "{drawn:?}");
            let found = drawn
                .iter()
                .find(|(_, _, matches)| *matches == expected)
                .map(|(at, ..)| *at);
            assert!(
                found.is_some_and(|at| {
                    at <= 4.0_f64.mul_add(FRAME, SearchState::CORPUS_REFRESH_INTERVAL_SECONDS)
                }),
                "one throttle and one search: {drawn:?}"
            );
            let results = self.matches().to_vec();
            for _ in 0..30 {
                self.now += FRAME;
                self.frame(&[]);
                assert_eq!(self.matches(), results, "the results stay");
            }
            let snap = self.harness.feed(b"");
            let pinned = self.harness.row_starting_with(&snap, pinned);
            assert!(results.iter().any(|m| m.row == pinned));
            let query = &self.harness.view_state.search_state.query;
            let ends = [query.chars().next(), query.chars().last()];
            for m in &results {
                for (col, letter) in [m.col_start, m.col_end].into_iter().zip(ends) {
                    let cell = LogicalCell { row: m.row, col };
                    let found = self.harness.text_at(cell);
                    assert_eq!(found.chars().next(), letter, "{m:?}");
                }
            }
        }
    }

    /// Whether `text` is something the bar's match counter says.
    fn is_counter(text: &str) -> bool {
        let count = |text: &str| !text.is_empty() && text.chars().all(|c| c.is_ascii_digit());
        text == "Searching\u{2026}"
            || text == "No matches"
            || text
                .split_once('/')
                .is_some_and(|(at, of)| count(at) && count(of.trim_end_matches('+')))
    }

    /// A line feed above the pinned last line, and the unscroll that takes it
    /// back. The two do not merge.
    const SCROLL: &[u8] = b"\n";
    const UNSCROLL: &[u8] = b"\x1b[1+T";

    #[test]
    fn matches_dropped_on_every_frame_come_back_once_the_output_stops() {
        let mut setup = format!("{}\r\n", "a".repeat(40)).repeat(2400);
        // Nine full rows and a tenth pinned under a two-row region, so that
        // every scroll renumbers their matches.
        let pinned = format!("{}\r\n", "a".repeat(40)).repeat(9);
        setup.push_str("\x1b[3;1H");
        setup.push_str(&pinned);
        setup.push_str("a pinned\x1b[1;2r\x1b[2;1H");
        let mut window = IdleWindow::searched("a", setup.as_bytes());
        let all = window.matches().len();
        assert!(all > 90_000, "fixture: {all}");

        // Enough stages that carrying the pinned matches is past the budget.
        let batch = [SCROLL, UNSCROLL].concat().repeat(50);
        let batches = [batch.as_slice(); 8];

        let mut shown = 0;
        for _ in 0..60 {
            window.now += FRAME;
            let mut snap = window.harness.feed(b"");
            for batch in batches {
                snap = window.harness.feed(batch);
            }
            window.harness.follow_reflow(&snap);
            assert_eq!(window.matches(), [], "no result outlives the output");
            window.draw(&snap);
            if window.requests > 0 {
                window.serve();
                window.now += FRAME;
                window.frame(&[]);
                // Let the search finish, and draw the frame it asks for.
                window.wakes.recv_timeout(GUARD).expect("a finished search");
                window.now += FRAME;
                window.frame(&[]);
                if !window.matches().is_empty() {
                    shown += 1;
                }
            }
        }
        let _ = window.frame(&batches);

        window.assert_recovers(all, "a pinned");
        assert!(shown > 0, "fixture: searches finished during the output");
    }

    #[test]
    fn a_search_dropped_at_the_stage_limit_comes_back_once_the_output_stops() {
        let mut setup = "needle\r\n-\r\n".repeat(20);
        setup.push_str("\x1b[12;1Hneedle pinned\x1b[1;11r\x1b[11;1H");
        let mut window = IdleWindow::searched("needle", setup.as_bytes());
        let all = window.matches().len();

        // Fifty scrolls and unscrolls a batch, within what one log entry
        // holds. The PTY thread answers no request while this lasts.
        let batch = [SCROLL, UNSCROLL].concat().repeat(50);
        let mut frames = 0;
        while !window.matches().is_empty() {
            window.now += FRAME;
            let _ = window.frame(&[batch.as_slice(); 4]);
            frames += 1;
            assert!(frames <= 8, "the stage limit was not reached");
        }
        assert!(
            frames * 400 > SEARCH_CHAIN_STAGE_LIMIT,
            "fixture: dropped by the limit, not before it: {frames}"
        );
        assert!(window.requests > 0, "a fresh search was asked for");

        window.assert_recovers(all, "needle pinned");
    }

    // ── The markers kept stay bounded ───────────────────────────────────────

    /// The most pins the history holds, as [`SpliceHistory::boundary`]
    /// documents.
    const MOST_PINS: usize = 7;

    /// Rows with a "needle" on the eleventh.
    fn needle_on_row_ten() -> Vec<&'static str> {
        let mut rows = vec!["-"; 10];
        rows.push("needle");
        rows
    }

    /// Accept a corpus cut at the newest generation of `log`, as a frame does.
    fn arrive(search: &mut SearchState, log: &ReflowLog) {
        let rows = needle_on_row_ten();
        let _ = search.step_corpus(
            Some(corpus_at(&rows, log.latest())),
            extent(rows.len()),
            OutputGeneration::ZERO,
            log.latest(),
            0.0,
        );
        assert!(
            search.splices.pins.len() <= MOST_PINS,
            "{} markers kept",
            search.splices.pins.len()
        );
    }

    /// Splice one row in below the fifth, and follow it.
    fn splice_and_follow(search: &mut SearchState, log: &mut ReflowLog, n: u64) {
        let followed = log.latest();
        log.push(ReflowRemap::splice(
            RowNumber::ZERO.saturating_add(5),
            0,
            1,
            RowNumber::ZERO.saturating_add(20 + usize::value_from(n).unwrap_or(0)),
        ));
        search.follow_splices(
            log.entries().filter(|entry| entry.generation() > followed),
            log.latest(),
        );
    }

    #[test]
    fn corpora_arriving_with_no_splice_leave_a_bounded_number_of_markers() {
        let mut search = open_search("needle", WorkerProbe::default());
        let log = ReflowLog::default();
        for _ in 0..5_000 {
            arrive(&mut search, &log);
            search.advance_search(log.latest());
        }
    }

    #[test]
    fn corpora_replaced_under_a_held_scan_leave_a_bounded_number_of_markers() {
        let (hold, probe) = Hold::at_row(2);
        let mut search = open_search("needle", probe);
        let mut log = ReflowLog::default();
        arrive(&mut search, &log);
        search.advance_search(log.latest());
        hold.wait_until_held();

        for n in 0..3_000u64 {
            if n % 100 == 0 {
                splice_and_follow(&mut search, &mut log, n / 100);
            }
            arrive(&mut search, &log);
            search.advance_search(log.latest());
        }
        hold.release();
        for n in 0..3_000u64 {
            if n % 100 == 0 {
                splice_and_follow(&mut search, &mut log, 30 + n / 100);
            }
            arrive(&mut search, &log);
            search.advance_search(log.latest());
        }
    }

    /// The scan in hand and the corpus waiting behind it each need their
    /// generation kept, however many corpora came and went between them.
    #[test]
    fn markers_in_use_survive_thousands_of_replaced_corpora() {
        let (hold, probe) = Hold::at_row(2);
        let mut search = open_search("needle", probe);
        let mut log = ReflowLog::default();
        arrive(&mut search, &log);
        search.advance_search(log.latest());
        hold.wait_until_held();

        splice_and_follow(&mut search, &mut log, 0);
        for _ in 0..5_000 {
            arrive(&mut search, &log);
        }
        splice_and_follow(&mut search, &mut log, 1);
        splice_and_follow(&mut search, &mut log, 2);
        hold.release();
        // The held scan's answer, which only its own generation can carry
        // forward, then the waiting corpus's.
        worker(&search).wait_for_answer();
        worker(&search).wait_for_answer();
        search.advance_search(log.latest());

        let rows: Vec<_> = search.matches.iter().map(|m| m.row).collect();
        assert_eq!(rows, [RowNumber::ZERO.saturating_add(12)]);
    }

    // ── What ends the markers ───────────────────────────────────────────────

    /// A weak handle on every marker a search has made while its thread was
    /// held scanning the first corpus, with splices followed now and then.
    fn markers_made(
        search: &mut SearchState,
        hold: &Hold,
    ) -> Vec<std::sync::Weak<ReflowGeneration>> {
        let mut log = ReflowLog::default();
        arrive(search, &log);
        search.advance_search(log.latest());
        hold.wait_until_held();
        // The first is the one the text being scanned holds.
        let mut markers: Vec<_> = search.splices.pins.iter().map(Arc::downgrade).collect();
        assert_eq!(markers.len(), 1, "fixture");
        for n in 0..1_000u64 {
            if n % 100 == 0 {
                splice_and_follow(search, &mut log, n / 100);
                markers.push(Arc::downgrade(&search.splices.end));
            }
            arrive(search, &log);
            markers.extend(search.splices.pins.last().map(Arc::downgrade));
        }
        assert!(markers[0].upgrade().is_some(), "fixture: still in use");
        markers
    }

    /// Wait for every one of `markers` to be dropped.
    fn assert_all_die(markers: &[std::sync::Weak<ReflowGeneration>]) {
        let deadline = std::time::Instant::now() + GUARD;
        loop {
            let alive = markers.iter().filter(|m| m.strong_count() > 0).count();
            if alive == 0 {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "{alive} of {} markers are still alive",
                markers.len()
            );
            std::thread::yield_now();
        }
    }

    #[test]
    fn closing_search_leaves_no_marker_alive() {
        let (hold, mut probe) = Hold::at_row(2);
        let (ended_tx, ended) = crossbeam_channel::unbounded();
        probe.ended = Some(ended_tx);
        let mut search = open_search("needle", probe);
        let markers = markers_made(&mut search, &hold);

        search.close();
        hold.release();
        ended.recv_timeout(GUARD).expect("the thread ends");

        assert_all_die(&markers);
    }

    /// The thread lives on through a re-wrap, so the markers go once it has
    /// read the new order and a frame has emptied the answer slot.
    #[test]
    fn a_re_wrap_leaves_no_marker_alive() {
        let (hold, probe) = Hold::at_row(2);
        let mut search = open_search("needle", probe);
        let markers = markers_made(&mut search, &hold);
        let applied = search.corpus_reflow;

        search.invalidate_for_reflow();
        hold.release();
        search.advance_search(applied);

        assert_all_die(&markers);
        assert!(matches!(search.worker, WorkerSlot::Running(_)));
    }

    #[test]
    fn a_closed_search_gains_no_markers_from_corpora_or_splices() {
        let (mut harness, mut snap) = pinned_pane(WorkerProbe::default());
        harness.view_state.search_state.close();
        for _ in 0..20 {
            harness.send_search_reply();
            harness.show_frame(&snap, Vec::new());
            snap = scroll(&mut harness);
        }

        let search = &harness.view_state.search_state;
        assert_eq!(harness.unread_search_replies(), 0, "fixture: replies taken");
        assert!(matches!(search.worker, WorkerSlot::NotStarted));
        assert_eq!(search.splices.pins.len(), 0);
        assert_eq!(search.splices.links.len(), 0);
    }

    #[test]
    fn frames_return_and_matches_arrive_with_a_splice_and_a_corpus_on_every_frame() {
        let (hold, probe) = Hold::at_row(2);
        let (mut harness, snap) = pinned_pane(probe);
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        hold.wait_until_held();

        let frame = |harness: &mut ShowHarness| {
            let snap = scroll(harness);
            harness.send_search_reply();
            harness.show_frame(&snap, Vec::new());
            snap
        };
        for _ in 0..30 {
            let _ = frame(&mut harness);
        }
        assert_eq!(harness.view_state.search_state.matches, Vec::new());
        hold.release();
        // The held scan's answer is read after yet another splice.
        worker(&harness.view_state.search_state).wait_for_answer();
        let snap = frame(&mut harness);

        assert_on_needles(&harness, &snap);
    }

    #[test]
    fn a_corpus_cut_before_splices_the_pane_has_followed_is_searched() {
        let (mut harness, snap) = pinned_pane(WorkerProbe::default());
        // The frame that asks for a corpus.
        harness.show_frame(&snap, Vec::new());
        let _ = scroll(&mut harness);
        let late = harness.emulator_search_corpus();
        let _ = scroll(&mut harness);
        let snap = scroll(&mut harness);
        harness.send_corpus(late);
        harness.show_frame(&snap, Vec::new());
        harness.settle_search();

        assert_on_needles(&harness, &snap);
    }

    #[test]
    fn an_answer_newer_than_the_pane_waits_and_is_not_translated_again() {
        let (mut harness, old) = pinned_pane(WorkerProbe::default());
        let new = harness.feed(b"\r\n-\r\n-");
        harness.send_search_reply();
        harness.show_frame(&old, Vec::new());
        worker(&harness.view_state.search_state).wait_for_answer();
        harness.show_frame(&old, Vec::new());

        let search = &harness.view_state.search_state;
        assert_eq!(search.matches, Vec::new(), "the pane is not there yet");
        assert!(search.waiting_answer.is_some());

        harness.follow_reflow(&new);
        harness.show_frame(&new, Vec::new());
        assert!(harness.view_state.search_state.waiting_answer.is_none());
        assert_on_needles(&harness, &new);
    }

    #[test]
    fn a_resize_during_a_scan_drops_its_result() {
        let (hold, probe) = Hold::at_row(2);
        let (mut harness, snap) = pinned_pane(probe);
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        hold.wait_until_held();

        let narrow = harness.resize_to_cols(20);
        harness.follow_reflow(&narrow);
        hold.release();
        harness.show_frame(&narrow, Vec::new());

        let search = &harness.view_state.search_state;
        assert_eq!(search.matches, Vec::new());
        assert_eq!(search.last_known_extent, None);
        assert_eq!(search.splices.stage_count(), 0);
    }

    #[test]
    fn many_scrolls_are_kept_as_one_stage() {
        let (mut harness, snap) = pinned_pane(WorkerProbe::default());
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        harness.settle_search();

        for _ in 0..50 {
            let _ = scroll(&mut harness);
            assert_eq!(harness.view_state.search_state.splices.stage_count(), 1);
        }
    }

    #[test]
    fn nothing_outstanding_keeps_no_splices() {
        let (mut harness, _) = pinned_pane(WorkerProbe::default());
        for _ in 0..3 {
            let _ = scroll(&mut harness);
        }
        assert_eq!(harness.view_state.search_state.splices.stage_count(), 0);
    }

    #[test]
    fn a_removed_row_loses_its_match_and_the_focus_stays_on_its_text() {
        let (hold, probe, armed) = Hold::once_armed();
        let (mut harness, snap) = pinned_pane(probe);
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        harness.settle_search();
        let before = harness.view_state.search_state.matches.len();
        // The pinned line is the newest match.
        harness.view_state.search_state.current_match = before - 1;

        // Search a second corpus, held, while an unscroll removes rows.
        armed.store(true, Ordering::SeqCst);
        harness.send_search_reply();
        harness.show_frame(&snap, Vec::new());
        hold.wait_until_held();
        let snap = harness.feed(b"\x1b[3+T");
        harness.follow_reflow(&snap);
        let followed = harness.view_state.search_state.matches.clone();
        assert!(
            followed.len() < before,
            "fixture: matched rows were removed"
        );
        hold.release();
        worker(&harness.view_state.search_state).wait_for_answer();
        harness.show_frame(&snap, Vec::new());

        let search = &harness.view_state.search_state;
        assert_eq!(search.matches, followed, "the scan's rows are gone too");
        let pinned = harness.row_starting_with(&snap, "needle pinned");
        assert_eq!(search.current().map(|m| m.row), Some(pinned));
    }

    #[test]
    fn a_splice_that_keeps_the_extent_still_makes_the_corpus_stale() {
        let mut search = open_search("x", WorkerProbe::default());
        give(&mut search, &["x"]);
        search.wait_until_corpus_taken();

        let spliced = ReflowGeneration::ZERO.next();
        assert_eq!(
            search.step_corpus(None, extent(1), OutputGeneration::ZERO, spliced, 10.0),
            CorpusRequest::Send
        );
    }

    /// A log of `count` splices that add one stage each to a chain that keeps
    /// them apart.
    fn splice_log(count: usize) -> ReflowLog {
        let mut log = ReflowLog::default();
        for _ in 0..count {
            log.push(ReflowRemap::splice(
                RowNumber::ZERO,
                0,
                1,
                RowNumber::ZERO.saturating_add(1),
            ));
        }
        log
    }

    #[test]
    fn a_reply_from_inside_a_folded_span_is_dropped_and_asked_for_again() {
        // One past what the log holds, so that its first two entries are
        // folded and the generation between them is gone.
        let log = splice_log(MAX_REFLOW_LOG_ENTRIES + 1);
        let inside = ReflowGeneration::ZERO.next();
        let applied = log.latest();
        for (cut, accepted) in [(inside, false), (inside.next(), true)] {
            let mut search = open_search("x", WorkerProbe::default());
            let request = search.step_corpus(
                None,
                extent(1),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.0,
            );
            assert_eq!(request, CorpusRequest::Send);
            search.follow_splices(log.entries(), applied);

            let _ = search.step_corpus(
                Some(corpus_at(&["x"], cut)),
                extent(1),
                OutputGeneration::ZERO,
                applied,
                1.0,
            );
            search.wait_until_corpus_taken();
            let _ = search.step_corpus(None, extent(1), OutputGeneration::ZERO, applied, 1.0);
            assert_eq!(
                search.last_known_extent.is_some(),
                accepted,
                "cut at {cut:?}"
            );
            // Stale either way, so another is asked for.
            assert_eq!(search.buffer_request_state, BufferRequestState::Pending);
        }
    }

    /// While a request is in flight every followed splice is a link of its
    /// own. Consecutive scrolls among them still cost one stage a match, so a
    /// full set of matches is brought up to date.
    #[test]
    fn an_answer_is_carried_through_separately_held_scrolls_as_one_stage() {
        let mut search = open_search("x", WorkerProbe::default());
        let _ = search.step_corpus(
            None,
            extent(1),
            OutputGeneration::ZERO,
            ReflowGeneration::ZERO,
            0.0,
        );
        let mut log = ReflowLog::default();
        for n in 0..3 {
            log.push(ReflowRemap::splice(
                RowNumber::ZERO.saturating_add(5 + n),
                0,
                1,
                RowNumber::ZERO.saturating_add(20 + n),
            ));
        }
        search.follow_splices(log.entries(), log.latest());
        assert_eq!(search.splices.stage_count(), 3, "fixture: held apart");

        let below = MatchSpan {
            row: RowNumber::ZERO.saturating_add(10),
            col_start: 0,
            col_end: 0,
        };
        search.waiting_answer = Some(SearchAnswer {
            query: Arc::new(SearchQuery {
                text: "x".to_owned(),
                syntax: QuerySyntax::Literal,
                case: CaseMatching::Insensitive,
            }),
            extent: extent(20),
            output_generation: OutputGeneration::ZERO,
            reflow: Arc::default(),
            outcome: Ok(SearchResults {
                matches: vec![below; MATCH_CAP],
                total: MatchTotal::Exact,
                searched: SearchedRows::All,
            }),
        });
        search.advance_search(log.latest());

        assert_eq!(search.matches.len(), MATCH_CAP);
        assert_eq!(search.matches[0].row, RowNumber::ZERO.saturating_add(13));
    }

    // ── Every answer belongs to its query ───────────────────────────────────

    /// One thing that can happen to an open search.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Event {
        /// To the next of two queries and an empty one.
        EditQuery,
        /// To the next of the four ways the two toggles can stand.
        ChangeModes,
        /// The thread answers what it was last asked, in rows numbered at this
        /// generation. The pane starts at zero.
        Answer(ReflowGeneration),
        /// The thread refuses what it was last asked.
        Refuse,
        ThreadDies,
        /// A frame, with the pane where it was.
        Frame,
        /// A frame after the pane has followed one renumbering.
        FollowAndFrame,
        /// What the bar does after an edit, later in the same frame.
        Submit,
        DropMatches,
        Reopen,
    }

    /// Where the pane is after [`Event::FollowAndFrame`].
    const FOLLOWED: ReflowGeneration = ReflowGeneration::ZERO.next();

    const EVENTS: [Event; 11] = [
        Event::EditQuery,
        Event::ChangeModes,
        Event::Answer(ReflowGeneration::ZERO),
        Event::Answer(FOLLOWED),
        Event::Refuse,
        Event::ThreadDies,
        Event::Frame,
        Event::FollowAndFrame,
        Event::Submit,
        Event::DropMatches,
        Event::Reopen,
    ];

    /// A search whose worker has no thread behind it: the test answers.
    struct Puppet {
        search: SearchState,
        shared: Arc<Shared>,
        thread: Thread,
        applied: ReflowGeneration,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Thread {
        Alive,
        Dead,
    }

    impl Puppet {
        fn new() -> Self {
            let mut puppet = Self {
                search: SearchState::default(),
                shared: Arc::default(),
                thread: Thread::Alive,
                applied: ReflowGeneration::ZERO,
            };
            puppet.open();
            puppet
        }

        fn open(&mut self) {
            self.shared = Arc::default();
            self.thread = Thread::Alive;
            self.search.is_open = true;
            self.search.query = "a".to_owned();
            self.search.worker = WorkerSlot::Running(SearchWorker {
                shared: Arc::clone(&self.shared),
                doorbell: crossbeam_channel::bounded(1).0,
                query: None,
                era: 0,
                revision: 0,
                chain: Arc::default(),
                posted: 0,
                abandoned: 0,
                answered: crossbeam_channel::unbounded().1,
            });
            self.search.submit_query();
        }

        /// The column that stands for a query in the answers given here.
        fn column_for(text: &str, syntax: QuerySyntax, case: CaseMatching) -> usize {
            usize::from(text == "b")
                + 2 * usize::from(syntax == QuerySyntax::Regex)
                + 4 * usize::from(case == CaseMatching::Sensitive)
        }

        /// Answer the query last asked, if there is one: the thread has nothing
        /// to say of an empty query.
        fn answer(
            &self,
            reflow: ReflowGeneration,
            outcome: impl FnOnce(usize) -> Result<SearchResults, QueryError>,
        ) {
            let order = self.shared.order.load_full();
            let query = order.query.clone().expect("a query was submitted");
            if query.text.is_empty() {
                return;
            }
            let column = Self::column_for(&query.text, query.syntax, query.case);
            self.post(WorkerMessage::Answered(SearchAnswer {
                query,
                extent: extent(1),
                output_generation: OutputGeneration::ZERO,
                reflow: Arc::new(reflow),
                outcome: outcome(column),
            }));
        }

        fn post(&self, message: WorkerMessage) {
            if self.thread == Thread::Alive {
                self.shared.message.store(Some(Arc::new(message)));
            }
        }

        fn happen(&mut self, event: Event) {
            match event {
                Event::EditQuery => {
                    let next = match self.search.query.as_str() {
                        "a" => "b",
                        "b" => "",
                        _ => "a",
                    };
                    next.clone_into(&mut self.search.query);
                }
                Event::ChangeModes => {
                    if self.search.regex_mode {
                        self.search.case_sensitive = !self.search.case_sensitive;
                    }
                    self.search.regex_mode = !self.search.regex_mode;
                }
                Event::Answer(generation) => self.answer(generation, |column| {
                    Ok(SearchResults {
                        matches: vec![MatchSpan {
                            row: RowNumber::ZERO,
                            col_start: column,
                            col_end: column,
                        }],
                        ..SearchResults::default()
                    })
                }),
                Event::Refuse => self.answer(ReflowGeneration::ZERO, |column| {
                    Err(QueryError::InvalidPattern {
                        reason: column.to_string(),
                    })
                }),
                Event::ThreadDies => {
                    self.post(WorkerMessage::Died);
                    self.thread = Thread::Dead;
                }
                Event::Frame => self.search.advance_search(self.applied),
                Event::FollowAndFrame => {
                    self.applied = FOLLOWED;
                    self.search.advance_search(self.applied);
                }
                Event::Submit => self.search.submit_query(),
                Event::DropMatches => self.search.drop_matches(),
                Event::Reopen => {
                    self.search.close();
                    self.open();
                }
            }
        }

        /// What is wrong with the search as it stands, if anything.
        fn fault(&self) -> Option<&'static str> {
            let search = &self.search;
            let syntax = if search.last_searched_regex {
                QuerySyntax::Regex
            } else {
                QuerySyntax::Literal
            };
            let case = if search.last_searched_case_sensitive {
                CaseMatching::Sensitive
            } else {
                CaseMatching::Insensitive
            };
            let column = Self::column_for(&search.last_searched_query, syntax, case);
            if search.matches.iter().any(|m| m.col_start != column) {
                return Some("the matches are another query's");
            }
            if let SearchStatus::Rejected(QueryError::InvalidPattern { reason }) = &search.status
                && *reason != column.to_string()
            {
                return Some("the error is another query's");
            }
            if matches!(search.worker, WorkerSlot::Failed) {
                if search.status != SearchStatus::Unavailable {
                    return Some("search failed and the bar does not say so");
                }
                if !search.matches.is_empty() {
                    return Some("search failed and still shows matches");
                }
                if search.waiting_answer.is_some() {
                    return Some("search failed and an answer still waits");
                }
            }
            None
        }
    }

    fn check_events(events: &[Event]) {
        let mut puppet = Puppet::new();
        for (at, &event) in events.iter().enumerate() {
            puppet.happen(event);
            if let Some(fault) = puppet.fault() {
                panic!("{fault}, after {:?}", &events[..=at]);
            }
        }
    }

    /// The answer waits for the pane to follow, and the thread dies meanwhile.
    #[test]
    fn a_waiting_answer_is_not_used_for_another_query_after_the_thread_dies() {
        check_events(&[
            Event::Answer(FOLLOWED),
            Event::Frame,
            Event::ThreadDies,
            Event::EditQuery,
            Event::FollowAndFrame,
        ]);
    }

    /// Its matches would be right, but no later edit would ever be answered.
    #[test]
    fn a_waiting_answer_does_not_hide_that_the_thread_died() {
        check_events(&[
            Event::Answer(FOLLOWED),
            Event::Frame,
            Event::ThreadDies,
            Event::FollowAndFrame,
        ]);
    }

    /// Carrying matches through a renumbering is not covered here: the pane
    /// records no splices, so an answer from before it is dropped.
    #[test]
    fn no_short_run_of_events_shows_matches_of_another_query() {
        const LONGEST: u32 = 5;
        for run in 0..EVENTS.len().pow(LONGEST) {
            let mut left = run;
            let events = [(); LONGEST as usize].map(|()| {
                let event = EVENTS[left % EVENTS.len()];
                left /= EVENTS.len();
                event
            });
            check_events(&events);
        }
    }

    #[test]
    fn the_stage_limit_is_kept_up_to_and_dropped_past() {
        for (stages, kept) in [
            (SEARCH_CHAIN_STAGE_LIMIT - 1, SEARCH_CHAIN_STAGE_LIMIT - 1),
            (SEARCH_CHAIN_STAGE_LIMIT, SEARCH_CHAIN_STAGE_LIMIT),
            (SEARCH_CHAIN_STAGE_LIMIT + 1, 0),
        ] {
            let mut search = open_search("x", WorkerProbe::default());
            // A request in flight keeps every boundary after it.
            let _ = search.step_corpus(
                None,
                extent(1),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                0.0,
            );
            let mut log = ReflowLog::default();
            for _ in 0..stages {
                let applied = log.latest();
                // As the PTY thread does once the pane acknowledges.
                log.prune_through(applied);
                log.push(ReflowRemap::splice(
                    RowNumber::ZERO,
                    0,
                    1,
                    RowNumber::ZERO.saturating_add(1),
                ));
                search.follow_splices(log.entries(), log.latest());
            }
            assert_eq!(search.splices.stage_count(), kept, "{stages} stages");
            assert_eq!(
                search.buffer_request_state == BufferRequestState::Pending,
                kept > 0,
                "past the limit the search starts again"
            );
        }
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
        harness.follow_reflow(&snap);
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
        harness.follow_reflow(&snap);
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
        harness.follow_reflow(&snap);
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
            match searcher.step(shared, &WindowWake::default(), &WorkerProbe::default()) {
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
                chain: Arc::default(),
            }));
        };
        let post = || {
            shared.corpus.store(Some(Arc::new(PostedCorpus {
                corpus: corpus(&["x"]),
                reflow: Arc::default(),
                era: 0,
                serial: 1,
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

    // ── Text that changes in place ──────────────────────────────────────────

    #[test]
    fn overwriting_a_match_removes_it_and_writing_one_adds_it() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\nhay\r\n");
        let extent = window.harness.feed(b"").extent();
        for (output, rows) in [
            (b"\x1b[1;1Ha thread".as_slice(), 0),
            (b"\x1b[2;1Ha needle", 1),
            (b"\x1b[1;1Ha needle", 2),
        ] {
            window.now += 1.0;
            let snap = window.frame(&[output]);
            assert_eq!(snap.extent(), extent, "fixture: written in place");
            let drawn = window.idle();
            assert_eq!(window.matches().len(), rows, "{drawn:?}");
        }
    }

    /// A line that lands after the snapshot was drawn and before the corpus
    /// was cut is in the reply already, though the reply's extent is not the
    /// drawn one's.
    #[test]
    fn a_reply_newer_than_the_drawn_snapshot_is_not_asked_for_again() {
        let setup = [b"a needle\r\n".as_slice(), &b"hay\r\n".repeat(60)].concat();
        let mut window = IdleWindow::searched("needle", &setup);
        window.now += 1.0;
        let drawn = window.frame(&[b"b needle\r\n"]);
        assert_eq!(window.requests, 1, "one for the change");

        let live = window.harness.feed(b"c needle\r\n");
        assert_ne!(live.extent(), drawn.extent(), "fixture: the line scrolled");
        window.serve();
        window.now += 1.0;
        window.draw(&drawn);
        window
            .harness
            .view_state
            .search_state
            .wait_until_corpus_taken();
        window.now += 1.0;
        window.draw(&drawn);
        assert_eq!(window.requests, 0, "none for a reply ahead of the screen");

        window.now += 1.0;
        window.draw(&live);
        assert_eq!(window.requests, 0, "nor once the screen catches up");
        let frames = window.idle();
        assert!(
            frames.iter().all(|(_, by, _)| *by != "corpus"),
            "{frames:?}"
        );
        assert_eq!(window.matches().len(), 3, "{frames:?}");
        let newest = window.harness.row_starting_with(&live, "c needle");
        assert!(window.matches().iter().any(|m| m.row == newest));
    }

    #[test]
    fn an_idle_terminal_asks_for_nothing() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        for _ in 0..600 {
            window.now += FRAME;
            window.frame(&[]);
            assert_eq!(window.requests, 0);
        }
    }

    /// Output on every frame that changes no match: the corpus is refreshed
    /// again and again and nothing shows it.
    #[test]
    fn a_refresh_that_finds_the_same_matches_is_not_seen() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\nb needle\r\n\x1b[5;1Hclock");
        window.harness.view_state.search_state.current_match = 1;
        let shown = window.matches().to_vec();
        let epoch = window.harness.view_state.search_state.render_epoch();
        let mut corpora = 0;
        let deadline = std::time::Instant::now() + GUARD;
        for frame in 0..240 {
            window.now += FRAME;
            corpora += window.requests;
            window.serve();
            let tick = format!("\x1b[5;1Htick {frame}");
            window.frame(&[tick.as_bytes()]);
            // Let the search of a posted corpus finish, drawing as it goes.
            loop {
                let search = &window.harness.view_state.search_state;
                assert_eq!(search.status, SearchStatus::Complete, "frame {frame}");
                assert_eq!(search.current_match, 1, "frame {frame}");
                assert_eq!(search.render_epoch(), epoch, "frame {frame}");
                assert_eq!(search.matches, shown, "frame {frame}");
                if search.searched_output == search.corpus_output {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "never searched");
                std::thread::yield_now();
                window.frame(&[]);
            }
        }
        assert!(corpora >= 10, "fixture: refreshed {corpora} times");
    }

    /// The text of a search held up by the hook, and the corpus after it
    /// waiting.
    fn window_with_a_waiting_corpus(
        hook: Arc<dyn Fn() + Send + Sync>,
        wake: WindowWake,
        wakes: Receiver<()>,
        held: &Receiver<()>,
        armed: &AtomicBool,
    ) -> IdleWindow {
        let mut harness = ShowHarness::new();
        harness.view_state.search_state = SearchState {
            wake,
            ..open_search(
                "needle",
                WorkerProbe {
                    before_row: Some(hook),
                    ..WorkerProbe::default()
                },
            )
        };
        let _ = harness.feed(b"a needle\r\n");
        let mut window = IdleWindow::new(harness, wakes);
        window.frame(&[]);
        let _ = window.idle();
        assert_eq!(window.matches().len(), 1, "fixture: searched");

        armed.store(true, Ordering::SeqCst);
        for (row, expected) in [(2, 1), (3, 1)] {
            window.now += 1.0;
            let line = format!("\x1b[{row};1Hb needle");
            window.frame(&[line.as_bytes()]);
            assert_eq!(window.requests, expected, "fixture: row {row}");
            window.serve();
            window.now += FRAME;
            window.frame(&[]);
            if row == 2 {
                held.recv_timeout(GUARD).expect("the scan is held");
            }
        }
        // Text changes once more: stale, but the corpus before still waits.
        window.now += 1.0;
        window.frame(&[b"\x1b[4;1Hc needle"]);
        assert_eq!(window.requests, 0, "no request while a corpus waits");
        let _ = window.harness.cache.take_pending_repaint_delay();
        while window.wakes.try_recv().is_ok() {}
        window
    }

    /// A hook that holds the worker at the first row it scans once `armed`,
    /// until the sender is used, then does `after`.
    fn hold_once(
        armed: Arc<AtomicBool>,
        after: fn(),
    ) -> (Arc<dyn Fn() + Send + Sync>, Receiver<()>, Sender<()>) {
        let (entered_tx, entered) = crossbeam_channel::unbounded();
        let (release, release_rx) = crossbeam_channel::unbounded::<()>();
        let hook = Arc::new(move || {
            if armed.swap(false, Ordering::SeqCst) {
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(GUARD);
                after();
            }
        });
        (hook, entered, release)
    }

    /// The thread dies holding one corpus back while the pane waits for it to
    /// take another. Nothing but the thread's last wake can tell the pane.
    #[test]
    fn a_thread_that_dies_with_a_corpus_waiting_leaves_search_unavailable() {
        let armed = Arc::new(AtomicBool::new(false));
        let (hook, held, release) =
            hold_once(Arc::clone(&armed), || panic!("the search thread dies here"));
        let (wake, wakes) = wake_channel();
        let mut window = window_with_a_waiting_corpus(hook, wake, wakes, &held, &armed);
        // As if the results on show had come from only the newest rows.
        window.harness.view_state.search_state.searched_rows = SearchedRows::NewestOnly;

        release.send(()).expect("the worker is held");
        window
            .wakes
            .recv_timeout(GUARD)
            .expect("the dead thread wakes the window");
        window.now += FRAME;
        window.frame(&[]);

        let search = &window.harness.view_state.search_state;
        assert_eq!(search.status, SearchStatus::Unavailable);
        assert_eq!(search.searched_rows, SearchedRows::All);
        assert_eq!(window.requests, 0);
        // The bar changed width to say so, and is drawn once more to move into
        // place.
        let drawn = window.idle();
        let asked_by: Vec<_> = drawn.iter().map(|frame| frame.1).collect();
        assert_eq!(asked_by, ["timer"], "and nothing is left waiting");
        assert!(drawn[0].0 < 1.5 * FRAME, "at once: {drawn:?}");
    }

    /// An idle terminal with a request held back for a waiting corpus: the
    /// wake the thread makes on taking it is what draws the frame that asks.
    /// Each wake holds the thread until the frame it asked for is drawn, so no
    /// later wake can draw that frame for it.
    #[test]
    fn taking_the_waiting_corpus_wakes_the_window_that_was_held_back() {
        let armed = Arc::new(AtomicBool::new(false));
        let (hook, held, release) = hold_once(Arc::clone(&armed), || {});
        let (woke_tx, wakes) = crossbeam_channel::unbounded();
        let (resume, resume_rx) = crossbeam_channel::unbounded::<()>();
        let stepping = Arc::new(AtomicBool::new(false));
        let wake = {
            let stepping = Arc::clone(&stepping);
            let wake: SearchWake = Arc::new(move || {
                let _ = woke_tx.send(());
                if stepping.load(Ordering::SeqCst) {
                    let _ = resume_rx.recv_timeout(GUARD);
                }
            });
            WindowWake(Some(wake))
        };
        let mut window = window_with_a_waiting_corpus(hook, wake, wakes, &held, &armed);
        stepping.store(true, Ordering::SeqCst);

        // The held scan answers, with the other corpus still not taken.
        release.send(()).expect("the worker is held");
        window.wakes.recv_timeout(GUARD).expect("the answer's wake");
        window.now += 1.0;
        window.frame(&[]);
        assert_eq!(window.requests, 0, "the corpus still waits");
        assert_eq!(window.harness.cache.take_pending_repaint_delay(), None);
        resume.send(()).expect("the worker is held in its wake");

        window
            .wakes
            .recv_timeout(GUARD)
            .expect("the wake on taking");
        window.now += FRAME;
        window.frame(&[]);
        assert_eq!(window.requests, 1, "asked from the wake on taking");
        let search = &window.harness.view_state.search_state;
        assert!(
            search.searched_output < search.corpus_output,
            "fixture: that corpus has not been answered yet"
        );
        stepping.store(false, Ordering::SeqCst);
        resume.send(()).expect("the worker is held in its wake");
    }

    /// A corpus posted before a renumbering will be thrown away, not searched,
    /// so it holds nothing back.
    #[test]
    fn a_corpus_posted_before_a_renumbering_holds_no_request_back() {
        let (hold, probe) = Hold::at_row(1);
        let mut search = open_search("x", probe);
        give(&mut search, &["x", "x"]);
        advance(&mut search);
        hold.wait_until_held();
        give(&mut search, &["x"]);
        assert!(worker(&search).corpus_is_waiting(), "fixture");

        search.invalidate_for_reflow();

        assert!(!worker(&search).corpus_is_waiting());
        assert_eq!(
            search.step_corpus(
                None,
                extent(1),
                OutputGeneration::ZERO,
                ReflowGeneration::ZERO,
                1.0
            ),
            CorpusRequest::Send
        );
        hold.release();
    }

    /// The last cut's cost still counts after a re-wrap, and the pane asks for
    /// the frame that will make the request.
    #[test]
    fn a_re_wrap_after_a_costly_cut_wakes_the_pane_when_the_cost_allows() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        window.harness.view_state.search_state.last_cut_cost = Duration::from_secs(1);
        let narrow = window.harness.resize_to_cols(20);
        window.harness.follow_reflow(&narrow);
        window.now += FRAME;
        window.draw(&narrow);
        assert_eq!(window.requests, 0, "the cost is not yet paid off");

        let drawn = window.idle();
        assert_eq!(window.matches().len(), 1, "{drawn:?}");
        let corpus = drawn
            .iter()
            .position(|(_, asked_by, _)| *asked_by == "corpus")
            .expect("a request was made");
        let (at, asked_by, _) = drawn[corpus - 1];
        assert_eq!(asked_by, "timer", "{drawn:?}");
        assert!(at > 8.0 && at < 10.5, "{drawn:?}");
    }

    /// A re-wrap drops the matches while the query stays the one searched for.
    /// Until the new answer the bar holds what it said, then says it is
    /// searching: never nothing, and never that there is no match.
    #[test]
    fn a_re_wrap_after_a_costly_cut_is_said_to_be_searching_until_answered() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        window.harness.view_state.search_state.last_cut_cost = Duration::from_secs(1);
        window.said.clear();
        let narrow = window.harness.resize_to_cols(20);
        window.harness.follow_reflow(&narrow);
        window.now += FRAME;
        let dropped_at = window.now;
        window.draw(&narrow);
        assert_eq!(window.matches(), [], "fixture: dropped");

        let drawn = window.idle();

        let said = &window.said;
        for (at, counter) in said {
            assert!(
                counter == "1/1" || counter == "Searching\u{2026}",
                "at {at}: {counter:?} in {said:?}"
            );
            if *at - dropped_at > 0.2 + FRAME && *at - dropped_at < 8.0 {
                assert_eq!(counter, "Searching\u{2026}", "at {at}: {said:?}");
            }
        }
        // The frame that ends the hold is asked for, long before the corpus.
        assert!(
            said.iter()
                .any(|(at, counter)| counter == "Searching\u{2026}"
                    && *at - dropped_at < 3.0_f64.mul_add(FRAME, 0.2)),
            "{said:?} {drawn:?}"
        );
        assert_eq!(said.last().map(|(_, c)| c.as_str()), Some("1/1"));
    }

    /// The same when the matches are dropped because carrying them is past the
    /// budget, and the PTY thread is slow to answer.
    #[test]
    fn matches_dropped_past_the_budget_are_said_to_be_searching() {
        let mut setup = format!("{}\r\n", "a".repeat(40)).repeat(2400);
        let pinned = format!("{}\r\n", "a".repeat(40)).repeat(9);
        setup.push_str("\x1b[3;1H");
        setup.push_str(&pinned);
        setup.push_str("a pinned\x1b[1;2r\x1b[2;1H");
        let mut window = IdleWindow::searched("a", setup.as_bytes());
        let before = window.said.last().expect("drawn").1.clone();
        assert!(before.starts_with("1/"), "fixture: {before}");

        let batch = [SCROLL, UNSCROLL].concat().repeat(50);
        window.now += FRAME;
        let _ = window.frame(&[batch.as_slice(); 8]);
        assert_eq!(window.matches(), [], "fixture: dropped");
        assert_eq!(window.said.last().map(|(_, c)| c), Some(&before), "held");

        window.now += 0.3;
        window.frame(&[]);
        assert_eq!(
            window.said.last().map(|(_, c)| c.as_str()),
            Some("Searching\u{2026}")
        );

        let _ = window.idle();
        assert_eq!(window.said.last().map(|(_, c)| c), Some(&before));
    }

    /// Answer every request sent with a corpus that took `cut_cost` to cut.
    fn serve_costing(window: &mut IdleWindow, cut_cost: Duration) {
        for _ in 0..std::mem::take(&mut window.requests) {
            let mut reply = window.harness.emulator_search_corpus();
            reply.cut_cost = cut_cost;
            window.harness.send_corpus(reply);
        }
    }

    /// Closing and opening search does not forget what the last cut cost: over
    /// any stretch, cuts take at most about a tenth of the PTY thread.
    #[test]
    fn closing_and_opening_search_keeps_the_cuts_within_their_share() {
        const COST: Duration = Duration::from_secs(1);
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        window.harness.view_state.search_state.last_cut_cost = COST;
        let mut requests = 0;
        // A minute, closed and opened again every half second.
        for toggle in 0..120 {
            let search = &mut window.harness.view_state.search_state;
            if toggle % 2 == 0 {
                search.close();
            } else {
                search.is_open = true;
            }
            window.now += 0.5;
            window.frame(&[]);
            requests += window.requests;
            serve_costing(&mut window, COST);
            window.frame(&[]);
        }
        assert!((4..=7).contains(&requests), "{requests} cuts of {COST:?}");
    }

    #[test]
    fn opening_search_long_after_the_last_request_asks_at_once() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        window.harness.view_state.search_state.last_cut_cost = Duration::from_secs(1);
        window.harness.view_state.search_state.close();
        window.now += 60.0;
        window.frame(&[]);
        window.harness.view_state.search_state.is_open = true;
        window.frame(&[]);
        assert_eq!(window.requests, 1);
    }

    #[test]
    fn an_open_held_back_by_the_last_cuts_cost_asks_from_a_scheduled_frame() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        window.harness.view_state.search_state.last_cut_cost = Duration::from_secs(1);
        window.harness.view_state.search_state.close();
        window.now += 1.0;
        window.frame(&[]);
        window.harness.view_state.search_state.is_open = true;
        window.frame(&[]);
        assert_eq!(window.requests, 0, "the cost is not yet paid off");

        let drawn = window.idle();

        assert_eq!(window.matches().len(), 1, "{drawn:?}");
        let corpus = drawn
            .iter()
            .position(|(_, asked_by, _)| *asked_by == "corpus")
            .expect("a request was made");
        let (at, asked_by, _) = drawn[corpus - 1];
        assert_eq!(asked_by, "timer", "{drawn:?}");
        assert!(at > 7.0 && at < 9.5, "{drawn:?}");
    }

    /// The interval of a fresh pane's first open is waived too: with a cut that
    /// cost nothing, opening again straight away asks at once.
    #[test]
    fn opening_again_after_a_free_cut_does_not_wait_the_minimum_interval() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        window.harness.view_state.search_state.last_cut_cost = Duration::ZERO;
        window.harness.view_state.search_state.close();
        window.frame(&[]);
        window.harness.view_state.search_state.is_open = true;
        window.frame(&[]);
        assert_eq!(window.requests, 1);
    }

    /// What a drop leaves for the bar when nothing is owed or nothing can be.
    #[test]
    fn a_drop_owes_no_search_without_a_query_or_after_a_refusal() {
        let dropped = |query: &str, status: SearchStatus| {
            let mut search = SearchState {
                status,
                ..open_search(query, WorkerProbe::default())
            };
            search.drop_matches();
            search.status
        };
        let refusal =
            SearchStatus::Rejected(crate::gui::search_engine::QueryError::PatternTooLarge);
        assert_eq!(dropped("", SearchStatus::Complete), SearchStatus::Idle);
        assert_eq!(dropped("x", refusal.clone()), refusal);
        assert_eq!(
            dropped("x", SearchStatus::Unavailable),
            SearchStatus::Unavailable
        );
        assert_eq!(
            dropped("x", SearchStatus::Complete),
            SearchStatus::Searching {
                previous_error: None
            }
        );
    }

    /// A thread that dies while dropped matches are owed again ends the search.
    #[test]
    fn a_thread_that_dies_after_a_drop_leaves_search_unavailable() {
        let armed = Arc::new(AtomicBool::new(false));
        let (hook, held, release) =
            hold_once(Arc::clone(&armed), || panic!("the search thread dies here"));
        let (wake, wakes) = wake_channel();
        let mut search = SearchState {
            wake,
            ..open_search(
                "x",
                WorkerProbe {
                    before_row: Some(hook),
                    ..WorkerProbe::default()
                },
            )
        };
        give(&mut search, &["x"]);
        advance(&mut search);
        next_answer(&mut search, &wakes);
        assert_eq!(search.status, SearchStatus::Complete, "fixture");
        search.drop_matches();
        assert!(search.awaits_answer(), "fixture: owed");

        armed.store(true, Ordering::SeqCst);
        give(&mut search, &["x", "x"]);
        advance(&mut search);
        held.recv_timeout(GUARD).expect("the scan is held");
        release.send(()).expect("the worker is held");
        next_answer(&mut search, &wakes);

        assert_eq!(search.status, SearchStatus::Unavailable);
        assert!(!search.awaits_answer());
    }

    /// Output that makes the corpus stale, long enough after the last request.
    fn ask_again(window: &mut IdleWindow) {
        window.now += 1.0;
        window.frame(&[b"\r\nmore"]);
        assert_eq!(window.requests, 1, "fixture: a request in flight");
    }

    #[test]
    fn a_reply_taken_while_closed_spaces_the_next_open_by_its_cost() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        ask_again(&mut window);
        window.harness.view_state.search_state.close();
        serve_costing(&mut window, Duration::from_secs(1));
        window.frame(&[]);
        assert_eq!(window.harness.unread_search_replies(), 0, "fixture: taken");
        window.now += 1.0;
        window.harness.view_state.search_state.is_open = true;
        window.frame(&[]);
        assert_eq!(window.requests, 0, "that cut is not yet paid off");

        let drawn = window.idle();

        let corpus = drawn
            .iter()
            .position(|(_, asked_by, _)| *asked_by == "corpus")
            .expect("a request was made");
        let at = drawn[corpus - 1].0;
        assert!(at > 7.0 && at < 9.5, "{drawn:?}");
    }

    #[test]
    fn a_reply_taken_while_closed_waives_the_minimum_interval_again() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        ask_again(&mut window);
        window.harness.view_state.search_state.close();
        serve_costing(&mut window, Duration::ZERO);
        window.now += FRAME;
        window.frame(&[]);
        window.harness.view_state.search_state.is_open = true;
        window.now += FRAME;
        window.frame(&[]);
        assert_eq!(window.requests, 1);
    }

    #[test]
    fn toggling_every_frame_before_any_reply_asks_at_most_four_times_a_second() {
        let mut harness = ShowHarness::new();
        let (wake, wakes) = wake_channel();
        harness.view_state.search_state = SearchState {
            wake,
            ..open_search("needle", WorkerProbe::default())
        };
        let _ = harness.feed(b"a needle\r\n");
        let mut window = IdleWindow::new(harness, wakes);
        // Two seconds, opened and closed on alternate frames.
        for frame in 0..120 {
            let search = &mut window.harness.view_state.search_state;
            if frame % 2 == 0 {
                search.is_open = true;
            } else {
                search.close();
            }
            window.now += FRAME;
            window.frame(&[]);
        }
        let requests = window.requests;
        assert!((4..=9).contains(&requests), "{requests} requests");
    }

    /// The pane's cache is what the window reads to replace the delay egui
    /// asks for while only ignored pointer motion has arrived.
    #[test]
    fn the_end_of_the_bars_hold_reaches_the_panes_repaint_delay() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        let _ = window.harness.cache.take_pending_repaint_delay();
        window.harness.view_state.search_state.query = "needl".to_owned();
        window.now += 1.0;
        window.frame(&[]);
        let delay = window.harness.cache.take_pending_repaint_delay();
        assert!(
            delay
                .is_some_and(|d| d > Duration::from_millis(190) && d <= Duration::from_millis(201)),
            "{delay:?}"
        );
    }

    #[test]
    fn an_open_with_a_request_unanswered_still_waits_out_the_known_cost() {
        let mut window = IdleWindow::searched("needle", b"a needle\r\n");
        window.harness.view_state.search_state.last_cut_cost = Duration::from_secs(1);
        window.now += 11.0;
        window.frame(&[b"\r\nmore"]);
        assert_eq!(window.requests, 1, "fixture: a request in flight");
        window.harness.view_state.search_state.close();
        window.frame(&[]);
        window.now += 1.0;
        window.harness.view_state.search_state.is_open = true;
        window.frame(&[]);
        assert_eq!(window.requests, 1, "ten times the cost is not up");
        window.now += 9.5;
        window.frame(&[]);
        assert_eq!(window.requests, 2);
    }
}
