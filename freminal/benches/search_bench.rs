// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Scrollback search benchmarks: extracting the text of a search corpus,
//! matching a query against it, and turning the matches into the highlights of
//! one screen.
//!
//! The corpus is cut from a real emulator holding a full scrollback of colored
//! log text on a 124-column grid. Building it is not timed here: that is the
//! PTY thread's share, measured by `bench_search_corpus` in the terminal
//! emulator crate.
//!
//! - `extract`: turning the corpus into the text that searches scan, done once
//!   for each corpus.
//! - `literal_hit`: a word on every row, the usual search.
//! - `literal_miss`: a word on no row. Nothing is collected, so this is the
//!   floor every search pays for reading the text.
//! - `regex_every_char`: `.`, the most matches a query can produce; the scan
//!   stops once it holds as many as a search keeps.
//! - `regex_heavy`: a counted repetition that matches nothing, so the regex
//!   engine does a lot of work and no limit on matches can shorten it.
//! - `highlights`: the matches of `regex_every_char` narrowed to the last
//!   screen, which a full redraw does while search is open.
//!
//! Each query ID compiles the query and scans the text, which is what a newly
//! typed query costs.
//!
//! The `search_frame` group times what search leaves on the GUI thread. The
//! search thread's scan is never inside a timed part.
//!
//! - `idle`: a frame with search open, results shown and nothing new: following
//!   reflows, the corpus exchange and taking in the search thread's work.
//! - `splice`: following one published scroll above a pinned last line. Every
//!   shown match is in scrollback, above the splice, so this times finding that
//!   none of them needs carrying.
//! - `splice_and_accept`: the frame that does both that and `accept`, with some
//!   matches on the pinned line, which the scroll renumbers. The shown matches
//!   are the answer as numbered before the scroll, but for the last.
//! - `splice_all`: following one scroll that renumbers every shown match, so
//!   that all are carried. A scroll renumbers rows of the window only, so the
//!   matches are all pinned below a scroll region, and at 100,000 the window is
//!   made 1,002 rows tall to hold them. No display is that tall: it bounds the
//!   cost, which at 124 by 50 cells stops at 5,952 matches.
//! - `splice_closed`: the same scroll followed with search closed.
//! - `splice_unmerged`: following three stages that do not merge, with the
//!   matches placed as for `splice`. None is carried, so none counts against
//!   the translation budget, however many there are.
//! - `accept`: taking in a finished answer that is one splice behind the pane:
//!   translating it and putting it in place of the shown matches, which frees
//!   them. The shown matches are the answer but for the last, which is focused
//!   and is not in the answer, so both the comparison of the two lists and the
//!   search for the focused match go through all of them.
//! - `refresh`: the frame in which a newer corpus arrives while results are
//!   shown: taking it and posting it to the search thread. **This is not the
//!   whole cost of a refresh**: the answer is taken in on a later frame, which
//!   `accept` times.
//!
//! The 100,000-row variants cost seconds of setup, so they run only when the
//! Criterion filter names `100k`.

// Benchmark harness, not production code: unwrap on setup is acceptable.
#![allow(clippy::unwrap_used)]

use std::cell::RefCell;
use std::fmt::Write as _;
use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::{BatchSize, BenchmarkId, Criterion, SamplingMode, criterion_group, criterion_main};
use crossbeam_channel::{Receiver, Sender};
use freminal::gui::panes::follow_reflow_for_bench;
use freminal::gui::search::matches_to_highlights;
use freminal::gui::search_engine::{
    CaseMatching, CompiledQuery, MATCH_CAP, MatchSpan, QuerySyntax, ScanOutcome, SearchQuery,
    SearchResults, SearchText, Uninterrupted,
};
use freminal::gui::view_state::{
    BufferRequestState, CorpusRequest, SearchState, SearchStatus, ViewState,
};
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::{InputEvent, SearchCorpus};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_terminal_emulator::{ReflowGeneration, ReflowRemap, ReflowSince};

const COLUMNS: usize = 124;
const SCREEN_ROWS: usize = 50;

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(20)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(3))
        .with_plots()
}

/// The search corpus of an emulator whose scrollback holds `limit` rows.
fn corpus(limit: usize) -> SearchCorpus {
    let (mut emulator, _write_rx) = TerminalEmulator::new_headless(Some(limit));
    let _ = emulator.set_win_size(COLUMNS, SCREEN_ROWS, 8, 16);
    let mut line = String::new();
    for i in 0..limit + SCREEN_ROWS {
        line.clear();
        write!(
            line,
            "\x1b[32m{i:06}\x1b[0m compiling needle {} \x1b[1;33mwarning\x1b[0m: the quick build of \
             src/gui/pane_{}.rs:{} took {}ms\r\n",
            i % 97,
            i % 31,
            i % 900,
            i % 1013
        )
        .unwrap();
        emulator.handle_incoming_data(line.as_bytes());
    }
    emulator.internal.handler.search_corpus(0)
}

/// One query of the group.
struct Query {
    id: &'static str,
    text: &'static str,
    syntax: QuerySyntax,
}

const QUERIES: [Query; 4] = [
    Query {
        id: "literal_hit",
        text: "needle",
        syntax: QuerySyntax::Literal,
    },
    Query {
        id: "literal_miss",
        text: "zzzz",
        syntax: QuerySyntax::Literal,
    },
    Query {
        id: "regex_every_char",
        text: ".",
        syntax: QuerySyntax::Regex,
    },
    Query {
        id: "regex_heavy",
        text: r"(\w{1,20} ){1,8}zq",
        syntax: QuerySyntax::Regex,
    },
];

/// The text of `corpus`, as a search caches it.
fn extract(corpus: &SearchCorpus) -> SearchText {
    SearchText::extract(
        &corpus.chars,
        &corpus.widths,
        &corpus.clusters,
        corpus.extent.row_base,
    )
}

/// Compile a query and scan `text` with it, ignoring case.
fn search(text: &SearchText, query: &str, syntax: QuerySyntax) -> SearchResults {
    let compiled = CompiledQuery::new(SearchQuery {
        text: query.to_owned(),
        syntax,
        case: CaseMatching::Insensitive,
    })
    .unwrap();
    match text.scan(&compiled, &mut Uninterrupted) {
        ScanOutcome::Finished(results) => results,
        ScanOutcome::Abandoned => SearchResults::default(),
    }
}

fn run_group(c: &mut Criterion, name: &str, limit: usize) {
    let corpus = corpus(limit);
    let text = extract(&corpus);

    let mut group = c.benchmark_group(name);
    group.bench_function(BenchmarkId::new("extract", limit), |b| {
        b.iter(|| black_box(extract(black_box(&corpus))));
    });
    for query in &QUERIES {
        group.bench_function(BenchmarkId::new(query.id, limit), |b| {
            b.iter(|| black_box(search(&text, black_box(query.text), query.syntax)));
        });
    }

    let state = SearchState {
        matches: search(&text, ".", QuerySyntax::Regex).matches,
        ..SearchState::default()
    };
    assert_eq!(state.matches.len(), MATCH_CAP, "the most a search keeps");
    let last_screen = corpus
        .extent
        .row_base
        .saturating_add(corpus.extent.total_rows - SCREEN_ROWS);
    assert_ne!(
        matches_to_highlights(&state, last_screen, SCREEN_ROWS).len(),
        0
    );
    group.bench_function(BenchmarkId::new("highlights", limit), |b| {
        b.iter(|| {
            black_box(matches_to_highlights(
                black_box(&state),
                last_screen,
                SCREEN_ROWS,
            ))
        });
    });
    group.finish();
}

fn bench_search(c: &mut Criterion) {
    run_group(c, "search", 10_000);
}

/// Whether the Criterion filter asks for the 100,000-row variants.
fn wants_100k() -> bool {
    std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .any(|f| f.contains("100k"))
}

fn bench_search_100k(c: &mut Criterion) {
    if wants_100k() {
        run_group(c, "search_100k", 100_000);
    }
}

/// The match counts of the `search_frame` IDs: a common search, and the most a
/// search keeps.
const SHOWN: [usize; 2] = [1_000, MATCH_CAP];

/// Matches on each row of the frame fixture that has any.
const PER_ROW: usize = 100;

/// Rows of scrollback in the frame fixture, whatever its match count.
const FRAME_ROWS: usize = 1_000;

/// A pane with search open, and the emulator behind it.
struct Pane {
    emulator: TerminalEmulator,
    view: ViewState,
    input_tx: Sender<InputEvent>,
    input_rx: Receiver<InputEvent>,
}

impl Pane {
    /// A pane whose buffer holds `matches` matches of the query, above a region
    /// that scrolls over a pinned last line, with its corpus cut and posted to
    /// the search thread.
    fn new(matches: usize) -> Self {
        Self::with_pinned(matches, "pinned")
    }

    /// [`Self::new`] with `pinned` as the last line, whose matches count
    /// towards `matches`.
    fn with_pinned(matches: usize, pinned: &str) -> Self {
        let (mut emulator, _write_rx) = TerminalEmulator::new_headless(Some(10_000));
        let _ = emulator.set_win_size(COLUMNS, SCREEN_ROWS, 8, 16);
        let found = format!("{}\r\n", "x".repeat(PER_ROW));
        let rows = (matches - pinned.matches('x').count()) / PER_ROW;
        emulator.handle_incoming_data(found.repeat(rows).as_bytes());
        emulator.handle_incoming_data("\r\n".repeat(FRAME_ROWS - rows).as_bytes());
        // Pin the last line, and scroll once so that the corpus is cut after a
        // reflow generation.
        let pin = format!("\x1b[50;1H{pinned}\x1b[1;49r\x1b[49;1H\n");
        emulator.handle_incoming_data(pin.as_bytes());
        Self::searching(emulator)
    }

    /// A pane whose `matches` matches are all pinned below a scroll region, so
    /// that a scroll of the region renumbers every one. The window is as tall
    /// as that takes, and no shorter than the other fixtures'.
    fn all_pinned(matches: usize) -> Self {
        let rows = matches / PER_ROW;
        let height = SCREEN_ROWS.max(rows + 2);
        let region = height - rows;
        let (mut emulator, _write_rx) = TerminalEmulator::new_headless(Some(10_000));
        let _ = emulator.set_win_size(COLUMNS, height, 8, 16);
        emulator.handle_incoming_data("\r\n".repeat(FRAME_ROWS).as_bytes());
        let found = vec!["x".repeat(PER_ROW); rows].join("\r\n");
        // The pinned lines, then the region above them, scrolled once so that
        // the corpus is cut after a reflow generation.
        let pin = format!(
            "\x1b[{};1H{found}\x1b[1;{region}r\x1b[{region};1H\n",
            region + 1
        );
        emulator.handle_incoming_data(pin.as_bytes());
        Self::searching(emulator)
    }

    /// Open a search on `emulator`, cut its corpus and post it to the search
    /// thread.
    fn searching(mut emulator: TerminalEmulator) -> Self {
        let (input_tx, input_rx) = crossbeam_channel::unbounded();
        let corpus = emulator.internal.handler.search_corpus(0);
        let mut view = ViewState::new();
        view.applied_reflow = corpus.reflow;
        view.search_state.is_open = true;
        "x".clone_into(&mut view.search_state.query);
        let extent = corpus.extent;
        let output = corpus.output_generation;
        let _ =
            view.search_state
                .step_corpus(Some(corpus), extent, output, view.applied_reflow, 0.0);
        Self {
            emulator,
            view,
            input_tx,
            input_rx,
        }
    }

    /// Run frames of the search thread's side until `done`, as if `applied`
    /// were the generation the pane had followed.
    fn wait(&mut self, applied: ReflowGeneration, done: impl Fn(&SearchState) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !done(&self.view.search_state) {
            assert!(Instant::now() < deadline, "the search never finished");
            self.view.search_state.advance_search(applied);
            std::thread::yield_now();
        }
    }

    /// Publish each of `batches`, returning the last snapshot.
    fn publish(&mut self, batches: &[&[u8]]) -> TerminalSnapshot {
        let mut snap = self.emulator.build_snapshot();
        for batch in batches {
            self.emulator.handle_incoming_data(batch);
            snap = self.emulator.build_snapshot();
        }
        snap
    }

    /// Follow the reflows `snap` publishes. The outcome's type cannot be named
    /// from here, so callers that check it compare its `Debug` form, outside
    /// any timing.
    fn follow(&mut self, snap: &TerminalSnapshot) -> impl std::fmt::Debug + use<> {
        follow_reflow_for_bench(&mut self.view, snap, &self.input_tx)
    }

    /// The search calls of one frame.
    fn frame(&mut self, snap: &TerminalSnapshot) -> CorpusRequest {
        self.frame_at(snap, 1.0)
    }

    /// [`Self::frame`] at frame time `now`.
    fn frame_at(&mut self, snap: &TerminalSnapshot, now: f64) -> CorpusRequest {
        let _ = follow_reflow_for_bench(&mut self.view, snap, &self.input_tx);
        let applied = self.view.applied_reflow;
        let request = self.view.search_state.step_corpus(
            None,
            snap.extent(),
            snap.output_generation,
            applied,
            now,
        );
        self.view.search_state.advance_search(applied);
        request
    }
}

fn bench_idle(c: &mut Criterion) {
    let mut pane = Pane::new(SHOWN[0]);
    let applied = pane.view.applied_reflow;
    pane.wait(applied, |search| search.status == SearchStatus::Complete);
    let snap = pane.publish(&[]);
    assert_eq!(format!("{:?}", pane.follow(&snap)), "Current");
    assert_eq!(pane.frame(&snap), CorpusRequest::NotNeeded);
    assert_eq!(pane.view.search_state.matches.len(), SHOWN[0]);

    c.benchmark_group("search_frame")
        .bench_function("idle", |b| b.iter(|| black_box(pane.frame(&snap))));
}

/// What following does to the matches a pane shows.
#[derive(Clone, Copy)]
struct Followed {
    /// Matches still shown.
    left: usize,
    /// Of those, the ones on another row.
    moved: usize,
}

/// Time `pane` following `batches` of output with `matches` matches shown,
/// which does `expected` to them.
fn bench_follow(
    c: &mut Criterion,
    id: &str,
    mut pane: Pane,
    matches: usize,
    batches: &[&[u8]],
    expected: Followed,
) {
    let applied = pane.view.applied_reflow;
    pane.wait(applied, |search| search.status == SearchStatus::Complete);
    let shown = pane.view.search_state.matches.clone();
    assert_eq!(shown.len(), matches);
    let snap = pane.publish(batches);
    let ReflowSince::Stages(stages) = snap.reflow_since(applied) else {
        unreachable!("the log reaches back to the pane");
    };
    let mut merged = ReflowRemap::default();
    for stage in stages {
        merged.chain(stage.clone());
    }
    assert_eq!(merged.stage_count(), batches.len(), "stages after merging");

    // Put the pane back where it was before it followed, with a corpus request
    // in flight, as under a flood.
    let rewind = |pane: &mut Pane| {
        pane.view.applied_reflow = applied;
        let search = &mut pane.view.search_state;
        search.matches.clone_from(&shown);
        search.status = SearchStatus::Complete;
        // Its type cannot be named from here.
        drop(std::mem::take(&mut search.splices));
        search.buffer_request_state = BufferRequestState::Pending;
        search.requested_reflow = applied;
        while pane.input_rx.try_recv().is_ok() {}
    };
    rewind(&mut pane);
    assert_eq!(format!("{:?}", pane.follow(&snap)), "Followed");
    let followed = &pane.view.search_state.matches;
    assert_eq!(followed.len(), expected.left);
    let moved = shown.iter().zip(followed).filter(|(a, b)| a.row != b.row);
    assert_eq!(moved.count(), expected.moved);

    let pane = RefCell::new(pane);
    c.benchmark_group("search_frame")
        .bench_function(BenchmarkId::new(id, matches), |b| {
            b.iter_batched(
                || rewind(&mut pane.borrow_mut()),
                |()| black_box(pane.borrow_mut().follow(&snap)),
                BatchSize::PerIteration,
            );
        });
}

fn bench_splice(c: &mut Criterion) {
    const SCROLL: &[u8] = b"\n";
    const UNSCROLL: &[u8] = b"\x1b[1+T";
    // These matches are in scrollback, where no row is renumbered.
    let still = |left| Followed { left, moved: 0 };
    for matches in SHOWN {
        let pane = Pane::new(matches);
        bench_follow(c, "splice", pane, matches, &[SCROLL], still(matches));
    }
    let unmerged = [SCROLL, UNSCROLL, SCROLL];
    for matches in SHOWN {
        let pane = Pane::new(matches);
        let all = still(matches);
        bench_follow(c, "splice_unmerged", pane, matches, &unmerged, all);
    }
}

/// `search_frame/splice_all`: following one published scroll that renumbers
/// every shown match.
fn bench_splice_all(c: &mut Criterion) {
    for matches in SHOWN {
        let all = Followed {
            left: matches,
            moved: matches,
        };
        let pane = Pane::all_pinned(matches);
        bench_follow(c, "splice_all", pane, matches, &[b"\n"], all);
    }
}

/// `search_frame/splice_closed`: following one published scroll above a pinned
/// last line with search closed, which every pane pays when nobody is
/// searching.
///
/// Each iteration puts the pane back before the scroll and takes the
/// acknowledgement off the channel; both are inside the timing, which is too
/// short to set up outside it.
fn bench_splice_closed(c: &mut Criterion) {
    let (mut emulator, _write_rx) = TerminalEmulator::new_headless(Some(10_000));
    let _ = emulator.set_win_size(COLUMNS, SCREEN_ROWS, 8, 16);
    emulator.handle_incoming_data("line\r\n".repeat(1_000).as_bytes());
    emulator.handle_incoming_data(b"\x1b[50;1Hpinned\x1b[1;49r\x1b[49;1H\n");
    let behind = emulator.build_snapshot().reflow_latest;
    emulator.handle_incoming_data(b"\n");
    let snap = emulator.build_snapshot();

    let (input_tx, input_rx) = crossbeam_channel::unbounded::<InputEvent>();
    let mut view = ViewState::new();
    view.applied_reflow = behind;
    let followed = follow_reflow_for_bench(&mut view, &snap, &input_tx);
    assert_eq!(format!("{followed:?}"), "Followed");
    assert!(!view.search_state.is_open);
    assert_eq!(view.search_state.matches.len(), 0);
    assert_eq!(view.search_state.splices.stage_count(), 0);
    assert!(input_rx.try_recv().is_ok(), "acknowledged");

    c.benchmark_group("search_frame")
        .bench_function("splice_closed", |b| {
            b.iter(|| {
                view.applied_reflow = black_box(behind);
                black_box(follow_reflow_for_bench(&mut view, &snap, &input_tx));
                black_box(input_rx.try_recv().is_ok());
            });
        });
}

/// Shown matches that make taking in `answer` cost the most: the same list but
/// for the last match, one column longer, which `answer` does not hold.
fn all_but_last(answer: &[MatchSpan]) -> Vec<MatchSpan> {
    let mut shown = answer.to_vec();
    shown.last_mut().unwrap().col_end += 1;
    shown
}

/// Check that `search` is about to take in `answer` the long way: its query is
/// the one already searched, so the focused match is looked for; the two lists
/// differ only in their last element; and the focus is on that element, which
/// `answer` does not hold.
fn assert_walks_everything(search: &SearchState, answer: &[MatchSpan]) {
    assert_eq!(search.last_searched_query, search.query);
    assert_eq!(search.last_searched_regex, search.regex_mode);
    assert_eq!(search.last_searched_case_sensitive, search.case_sensitive);
    assert_eq!(search.matches.len(), answer.len());
    let last = answer.len() - 1;
    assert_eq!(search.matches[..last], answer[..last]);
    assert_ne!(search.matches[last], answer[last]);
    assert_eq!(search.current_match, last);
    assert!(!answer.contains(&search.matches[last]));
}

/// `search_frame/splice_and_accept`: one frame of a flood with search open that
/// both follows a published scroll above a pinned last line, with `matches`
/// matches shown, and takes in a finished answer of as many, one splice behind.
/// The shown matches are the answer as numbered before the scroll, but for the
/// last, which is focused and is not in the answer.
fn bench_splice_and_accept(c: &mut Criterion) {
    for matches in SHOWN {
        // Matches on the pinned line, so that the follow has some to move:
        // those in scrollback keep their row numbers.
        let mut pane = Pane::with_pinned(matches, &"x".repeat(PER_ROW));
        pane.wait(ReflowGeneration::ZERO, |search| {
            search.waiting_answer.is_some()
        });
        let behind = pane.view.applied_reflow;
        let snap = pane.publish(&[b"\n"]);
        let answer = pane.view.search_state.waiting_answer.clone();
        let found = answer
            .as_ref()
            .and_then(|a| a.outcome.as_ref().ok())
            .map(|results| results.matches.clone())
            .unwrap();
        assert_eq!(found.len(), matches);
        // Numbered as the answer is, before the scroll.
        let older = all_but_last(&found);

        let rewind = |pane: &mut Pane| {
            pane.view.applied_reflow = behind;
            let search = &mut pane.view.search_state;
            search.matches.clone_from(&older);
            search.current_match = matches - 1;
            search.status = SearchStatus::Complete;
            // The query of the shown matches is the answer's.
            search.mark_fresh();
            search.waiting_answer.clone_from(&answer);
            // A corpus was asked for a moment ago, so the throttle holds the
            // next request back.
            search.buffer_request_state = BufferRequestState::Idle;
            search.last_corpus_request_at = Some(1.0);
            while pane.input_rx.try_recv().is_ok() {}
        };

        // The answer as it will be once translated, by following the same
        // scroll with the answer's own matches shown.
        rewind(&mut pane);
        pane.view.search_state.matches.clone_from(&found);
        assert_eq!(format!("{:?}", pane.follow(&snap)), "Followed");
        let translated = pane.view.search_state.matches.clone();
        assert_eq!(translated.len(), matches);

        // The frame's three calls one at a time, to see what each did.
        rewind(&mut pane);
        assert_eq!(format!("{:?}", pane.follow(&snap)), "Followed");
        let moved = pane.view.search_state.matches.clone();
        assert_eq!(moved.len(), matches);
        assert_ne!(moved, older, "the follow moved the shown matches");
        assert!(pane.view.search_state.waiting_answer.is_some());
        assert_eq!(pane.view.search_state.current_match, matches - 1);
        assert_walks_everything(&pane.view.search_state, &translated);
        let applied = pane.view.applied_reflow;
        let _ = pane.view.search_state.step_corpus(
            None,
            snap.extent(),
            snap.output_generation,
            applied,
            1.01,
        );
        pane.view.search_state.advance_search(applied);
        assert!(pane.view.search_state.waiting_answer.is_none(), "accepted");
        let shown = pane.view.search_state.matches.clone();
        assert_eq!(shown, translated, "the answer replaced them");
        assert_ne!(shown, found, "translated by the splice");
        assert_eq!(pane.view.search_state.current_match, 0);

        // And the frame as it is timed.
        rewind(&mut pane);
        let _ = pane.frame_at(&snap, 1.01);
        assert_eq!(pane.view.search_state.matches, shown);

        let pane = RefCell::new(pane);
        c.benchmark_group("search_frame").bench_function(
            BenchmarkId::new("splice_and_accept", matches),
            |b| {
                b.iter_batched(
                    || rewind(&mut pane.borrow_mut()),
                    |()| black_box(pane.borrow_mut().frame_at(&snap, 1.01)),
                    BatchSize::PerIteration,
                );
            },
        );
        // Still so after the iterations.
        let mut pane = pane.borrow_mut();
        rewind(&mut pane);
        let _ = pane.frame_at(&snap, 1.01);
        assert_eq!(pane.view.search_state.matches, shown);
    }
}

/// `search_frame/accept`: taking in a finished answer of `matches` matches, one
/// splice behind, over shown matches that are the answer but for the focused
/// last one.
fn bench_accept(c: &mut Criterion) {
    for matches in SHOWN {
        let mut pane = Pane::new(matches);
        // An answer numbered after the generation the pane is said to have
        // followed waits instead of being shown.
        pane.wait(ReflowGeneration::ZERO, |search| {
            search.waiting_answer.is_some()
        });
        let snap = pane.publish(&[b"\n"]);
        assert_eq!(format!("{:?}", pane.follow(&snap)), "Followed");
        let applied = pane.view.applied_reflow;
        let answer = pane.view.search_state.waiting_answer.clone();
        assert!(
            answer.as_ref().is_some_and(|a| *a.reflow < applied),
            "one splice behind"
        );
        pane.view.search_state.advance_search(applied);
        let found = pane.view.search_state.matches.clone();
        assert_eq!(found.len(), matches, "translated and accepted");
        // The answer's rows did not move: these matches are in scrollback.
        let older = all_but_last(&found);

        let rewind = |pane: &mut Pane| {
            let search = &mut pane.view.search_state;
            search.matches.clone_from(&older);
            search.current_match = matches - 1;
            search.waiting_answer.clone_from(&answer);
        };
        rewind(&mut pane);
        assert_walks_everything(&pane.view.search_state, &found);
        pane.view.search_state.advance_search(applied);
        assert!(pane.view.search_state.waiting_answer.is_none());
        assert_eq!(pane.view.search_state.matches, found);
        assert_eq!(pane.view.search_state.current_match, 0);

        let pane = RefCell::new(pane);
        c.benchmark_group("search_frame").bench_function(
            BenchmarkId::new("accept", matches),
            |b| {
                b.iter_batched(
                    || rewind(&mut pane.borrow_mut()),
                    |()| pane.borrow_mut().view.search_state.advance_search(applied),
                    BatchSize::PerIteration,
                );
            },
        );
    }
}

/// The queries of the `refresh` IDs: an ordinary search, and the slowest to
/// scan.
const REFRESHED: [&str; 2] = ["literal_hit", "regex_heavy"];

/// The GUI thread's work in the frame a corpus arrives.
fn refresh_frame(search: &mut SearchState, reply: SearchCorpus, applied: ReflowGeneration) {
    refresh_post(search, reply, applied);
    search.advance_search(applied);
}

/// The first half of [`refresh_frame`]: hand the corpus to the search thread.
fn refresh_post(search: &mut SearchState, reply: SearchCorpus, applied: ReflowGeneration) {
    let live = reply.extent;
    let output = reply.output_generation;
    let _ = black_box(search.step_corpus(Some(reply), live, output, applied, 1.0));
}

/// Wait, outside any timing, until the search of the last corpus has been
/// taken in and the search thread is idle.
fn refresh_finish(search: &mut SearchState, applied: ReflowGeneration) {
    let deadline = Instant::now() + Duration::from_secs(120);
    while search.needs_refresh() {
        assert!(Instant::now() < deadline, "the search never finished");
        search.advance_search(applied);
        std::thread::yield_now();
    }
}

/// `rows` names the size in the IDs, so that the filter `100k` selects them.
fn run_refresh(c: &mut Criterion, limit: usize, rows: &str) {
    let first = corpus(limit);
    let applied = first.reflow;
    // The same rows as a buffer of another size, so that each arrival is news.
    let mut second = first.clone();
    second.extent.total_rows += 1;

    let mut group = c.benchmark_group("search_frame");
    group.sampling_mode(SamplingMode::Flat);
    for query in QUERIES.iter().filter(|q| REFRESHED.contains(&q.id)) {
        let mut search = SearchState {
            is_open: true,
            query: query.text.to_owned(),
            regex_mode: matches!(query.syntax, QuerySyntax::Regex),
            ..SearchState::default()
        };
        // Answered once, so that the query is compiled.
        refresh_frame(&mut search, first.clone(), applied);
        refresh_finish(&mut search, applied);

        // One frame in its two halves. Only `advance_search` takes an answer,
        // so between them the corpus has been handed over and not yet searched
        // for, however fast the search thread is. After it, both are possible.
        refresh_post(&mut search, second.clone(), applied);
        assert_eq!(search.last_known_extent, Some(second.extent), "accepted");
        assert!(search.needs_refresh(), "handed over, not searched here");
        search.advance_search(applied);
        refresh_finish(&mut search, applied);
        assert_eq!(search.last_known_extent, Some(second.extent));
        assert_eq!(search.status, SearchStatus::Complete);
        assert_eq!(search.matches.is_empty(), query.id == "regex_heavy");

        let search = RefCell::new(search);
        let mut arrivals = [&first, &second].into_iter().cycle();
        group.bench_function(
            BenchmarkId::new(format!("refresh/{}", query.id), rows),
            |b| {
                b.iter_batched(
                    || {
                        let mut search = search.borrow_mut();
                        refresh_finish(&mut search, applied);
                        // The one that differs from what was searched last.
                        arrivals
                            .find(|c| search.last_known_extent != Some(c.extent))
                            .unwrap()
                            .clone()
                    },
                    |reply| refresh_frame(&mut search.borrow_mut(), reply, applied),
                    BatchSize::PerIteration,
                );
            },
        );
        // Not left scanning into the next ID.
        refresh_finish(&mut search.borrow_mut(), applied);
    }
    group.finish();
}

fn bench_refresh(c: &mut Criterion) {
    run_refresh(c, 10_000, "10k");
}

fn bench_refresh_100k(c: &mut Criterion) {
    if wants_100k() {
        run_refresh(c, 100_000, "100k");
    }
}

criterion_group!(
    name = benches;
    config = configure();
    targets = bench_search, bench_search_100k, bench_idle, bench_splice, bench_splice_all, bench_splice_closed,
        bench_accept,
        bench_splice_and_accept,
        bench_refresh, bench_refresh_100k,
);

criterion_main!(benches);
