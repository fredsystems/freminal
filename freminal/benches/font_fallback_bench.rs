// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What does finding a system fallback face cost, with and without the
//! coverage index?
//!
//! Without the index, a codepoint no loaded face covers makes the font manager
//! open and parse every file-backed face in the font database. With it, the
//! same codepoint is one binary search per face over a few small arrays.
//!
//! Every row runs against the same fixture, built once outside timed code: a
//! temp directory of 200 font files loaded into a `fontdb::Database`. Every
//! tenth file is a full `CaskaydiaCove` Nerd Font (about 2.8 MB, the realistic
//! cost of reading and parsing a large face); the rest are the small Thai,
//! Devanagari and Hebrew subsets, which stand in for the many small faces a
//! desktop carries. The walk row scales with the bytes in the fixture, so its
//! absolute number is only comparable with itself.
//!
//! * `fallback_index/build/200_faces`: build the index over the fixture; the
//!   one-time cost the background thread pays.
//! * `fallback_index/lookup/hit`: look up `A`, covered by the first face (the
//!   best case: the scan stops at once).
//! * `fallback_index/lookup/miss`: look up a codepoint no face covers (the
//!   worst case: a binary search in every face).
//! * `fallback_lookup/uncovered/walk` and `.../index`: resolve a codepoint no
//!   installed face covers through `FontManager::resolve_glyph`, with an empty
//!   handle (the file walk) and with a ready one (the index).
//!
//! The two `fallback_lookup` rows resolve distinct codepoints from the start
//! of supplementary private-use plane 16, so each iteration is a cache miss. The
//! caches are cleared (by a display-scale change, which is cheap and keeps the
//! font database and the index) before every run of at most
//! [`CHUNK`] resolutions, so the run never reaches a cache bound and no
//! iteration is answered from a cache however many iterations Criterion asks
//! for. Only the resolutions are timed.

use std::fmt::Debug;
use std::hint::black_box;
use std::time::{Duration, Instant};

use criterion::{Criterion, criterion_group, criterion_main};
use fontdb::Database;
use freminal::gui::font_fallback_index::{FallbackIndex, FallbackIndexHandle};
use freminal::gui::font_manager::{FaceId, FontManager, GlyphStyle};
use freminal_common::config::Config;

static CASKAYDIA: [&[u8]; 4] = [
    include_bytes!("../../res/CaskaydiaCoveNerdFont-Regular.ttf"),
    include_bytes!("../../res/CaskaydiaCoveNerdFont-Bold.ttf"),
    include_bytes!("../../res/CaskaydiaCoveNerdFont-Italic.ttf"),
    include_bytes!("../../res/CaskaydiaCoveNerdFont-BoldItalic.ttf"),
];

static SUBSETS: [&[u8]; 3] = [
    include_bytes!("../tests/data/fonts/NotoSansThai/NotoSansThai-Subset.ttf"),
    include_bytes!("../tests/data/fonts/NotoSansDevanagari/NotoSansDevanagari-Subset.ttf"),
    include_bytes!("../tests/data/fonts/NotoSansHebrew/NotoSansHebrew-Subset.ttf"),
];

const FACE_FILES: usize = 200;

/// Most resolutions between two cache clears: below the font manager's
/// 4096-entry fallback cache bound.
const CHUNK: u32 = 4000;

/// Unwrap a setup result; a benchmark cannot continue without its fixture.
fn must<T, E: Debug>(result: Result<T, E>, what: &str) -> T {
    match result {
        Ok(value) => value,
        Err(error) => panic!("{what}: {error:?}"),
    }
}

/// The font files and the database loaded from them. The directory is kept so
/// the files outlive every benchmark that reads them.
struct Fixture {
    _dir: tempfile::TempDir,
    db: Database,
}

fn fixture() -> Fixture {
    let dir = must(
        freminal_common::test_temp::tempdir(),
        "create the fixture directory",
    );
    let mut db = Database::new();
    for n in 0..FACE_FILES {
        let bytes = if n.is_multiple_of(10) {
            CASKAYDIA[(n / 10) % CASKAYDIA.len()]
        } else {
            SUBSETS[n % SUBSETS.len()]
        };
        let path = dir.path().join(format!("face_{n:03}.ttf"));
        must(std::fs::write(&path, bytes), "write a fixture face");
        must(db.load_font_file(&path), "load a fixture face");
    }
    assert_eq!(db.faces().count(), FACE_FILES, "every file is one face");
    Fixture { _dir: dir, db }
}

/// The `n`th benchmark codepoint, from supplementary private-use plane 16.
///
/// Plane 15 is not usable: `CaskaydiaCove` is a Nerd Font and maps the
/// Material Design icons there (from U+F0001).
fn uncovered_codepoint(n: u32) -> char {
    char::from_u32(0x10_0000 + n).unwrap_or('\u{10FFFD}')
}

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(10)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(3))
        .with_plots()
}

/// A font manager over the fixture's fonts with `handle` as its index.
fn manager(fixture: &Fixture, handle: FallbackIndexHandle) -> FontManager {
    // The real constructor, system-font scan included, on purpose: the
    // benches here measure fallback resolution against a font database, and a
    // bench build must stay on the production construction path.
    let mut fm = must(
        FontManager::new(&Config::default(), 1.0),
        "construct the font manager",
    );
    fm.replace_font_database_for_bench(fixture.db.clone());
    fm.set_fallback_index(handle);
    fm
}

/// Check that nothing resolves any codepoint a `fallback_lookup` row uses, so
/// every timed resolution really is an uncovered one.
fn assert_cycle_is_uncovered(fixture: &Fixture, handle: &FallbackIndexHandle) {
    let Some(index) = handle.get() else {
        panic!("the handle must be ready");
    };
    let mut fm = manager(fixture, handle.clone());
    let style = GlyphStyle::new(false, false);
    for n in 0..CHUNK {
        let c = uncovered_codepoint(n);
        assert!(index.lookup(c).is_none(), "the fixture covers {c:?}");
        assert_eq!(
            fm.resolve_glyph(c, style),
            (FaceId::PrimaryRegular, 0),
            "a face covers {c:?}"
        );
    }
}

/// Time `iters` resolutions of distinct uncovered codepoints on `fm`, clearing
/// its caches before each run of at most [`CHUNK`].
fn time_uncovered(fm: &mut FontManager, scaled: &mut bool, iters: u64) -> Duration {
    let config = Config::default();
    let style = GlyphStyle::new(false, false);
    let mut remaining = iters;
    let mut total = Duration::ZERO;
    while remaining > 0 {
        let run = remaining.min(u64::from(CHUNK));
        // A scale change that differs from the current one clears the glyph
        // and fallback caches without touching the database or the index.
        *scaled = !*scaled;
        let scale = if *scaled { 2.0 } else { 1.0 };
        must(fm.rebuild(&config, scale), "clear the font manager caches");

        let count = must(u32::try_from(run), "run length fits u32");
        let start = Instant::now();
        for n in 0..count {
            black_box(fm.resolve_glyph(black_box(uncovered_codepoint(n)), style));
        }
        total += start.elapsed();
        remaining -= run;
    }
    total
}

fn bench_index(c: &mut Criterion, fixture: &Fixture) {
    let mut group = c.benchmark_group("fallback_index");

    group.bench_function("build/200_faces", |b| {
        // The index is dropped by the harness after the timed section, so the
        // measurement is the build alone, not the build and its teardown.
        b.iter_with_large_drop(|| FallbackIndex::build(black_box(&fixture.db)));
    });

    let index = FallbackIndex::build(&fixture.db);
    assert_eq!(index.face_count(), FACE_FILES);
    assert!(index.lookup('A').is_some(), "the hit codepoint is covered");
    assert!(
        index.lookup('\u{FFFFF}').is_none(),
        "the miss codepoint is uncovered"
    );

    group.bench_function("lookup/hit", |b| {
        b.iter(|| black_box(index.lookup(black_box('A'))));
    });
    group.bench_function("lookup/miss", |b| {
        b.iter(|| black_box(index.lookup(black_box('\u{FFFFF}'))));
    });

    group.finish();
}

fn bench_fallback_lookup(c: &mut Criterion, fixture: &Fixture) {
    let ready = FallbackIndexHandle::ready(FallbackIndex::build(&fixture.db));
    assert_cycle_is_uncovered(fixture, &ready);

    let mut group = c.benchmark_group("fallback_lookup");

    let mut walk = manager(fixture, FallbackIndexHandle::empty());
    let mut walk_scaled = false;
    group.bench_function("uncovered/walk", |b| {
        b.iter_custom(|iters| time_uncovered(&mut walk, &mut walk_scaled, iters));
    });

    let mut indexed = manager(fixture, ready);
    let mut indexed_scaled = false;
    group.bench_function("uncovered/index", |b| {
        b.iter_custom(|iters| time_uncovered(&mut indexed, &mut indexed_scaled, iters));
    });

    group.finish();
}

fn benches(c: &mut Criterion) {
    let fixture = fixture();
    bench_index(c, &fixture);
    bench_fallback_lookup(c, &fixture);
}

criterion_group! {
    name = font_fallback;
    config = configure();
    targets = benches
}
criterion_main!(font_fallback);
