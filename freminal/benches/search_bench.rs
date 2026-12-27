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
//! The 100,000-row variants cost seconds of setup, so they run only when the
//! Criterion filter names `100k`.

// Benchmark harness, not production code: unwrap on setup is acceptable.
#![allow(clippy::unwrap_used)]

use std::fmt::Write as _;
use std::hint::black_box;
use std::time::Duration;

use criterion::{BenchmarkId, Criterion, criterion_group, criterion_main};
use freminal::gui::search::matches_to_highlights;
use freminal::gui::search_engine::{
    CaseMatching, CompiledQuery, MATCH_CAP, QuerySyntax, ScanOutcome, SearchQuery, SearchResults,
    SearchText, Uninterrupted,
};
use freminal::gui::view_state::SearchState;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::SearchCorpus;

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

fn bench_search_100k(c: &mut Criterion) {
    let wanted = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .any(|f| f.contains("100k"));
    if wanted {
        run_group(c, "search_100k", 100_000);
    }
}

criterion_group!(
    name = benches;
    config = configure();
    targets = bench_search, bench_search_100k,
);

criterion_main!(benches);
