// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

// Benchmark harness, not production code: unwrap/expect on setup is acceptable.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use criterion::measurement::WallTime;
use criterion::{
    BatchSize, BenchmarkGroup, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main,
};

use conv2::{ApproxFrom, RoundToZero};
use freminal_buffer::buffer::{Buffer, ImagePlacementMode, MulticellBlock, PlaceImageRequest};
use freminal_buffer::compact_row::CompactRow;
use freminal_buffer::compressed_block::CompressedBlock;
use freminal_buffer::image_store::{
    AnimationControl, ImageProtocol, ImageSizeMode, ImageStore, InlineImage,
};
use freminal_buffer::placement_store::PlacementSize;
use freminal_buffer::row::{Row, RowJoin};
use freminal_buffer::url_detect::MAX_ROW_SCAN_BYTES;
use freminal_common::buffer_states::attribute_change_extent::AttributeChangeExtent;
use freminal_common::buffer_states::ftcs::MarkerKey;
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;
use freminal_common::buffer_states::{
    cell_width::WidthSource, cluster_table::ClusterTable, cursor::StateColors,
    format_tag::FormatTag, modes::declrmm::Declrmm, modes::irm::Irm, tchar::TChar,
    terminal_output::RectangleParams, text_attributes::TextAttributes, text_sizing::TextSizing,
};
use freminal_common::colors::TerminalColor;

use std::sync::Once;
use std::time::Duration;

// ---------------------------------------------------------------
// Criterion configuration: FAST RUNS
// ---------------------------------------------------------------
fn configure() -> Criterion {
    Criterion::default()
        .sample_size(10)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2))
        .with_plots()
}

// ---------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------

/// The 26 lowercase ASCII letters as `TChar`s, so a timed routine can pick one
/// with a plain table lookup (`letters[i % 26]`) instead of converting and
/// unwrapping inside the measured region.
fn lowercase_tchars() -> [TChar; 26] {
    std::array::from_fn(|k| TChar::Ascii(b'a' + u8::try_from(k).unwrap()))
}

/// Generate `n` ASCII `TChar` values cycling through printable characters.
fn gen_ascii_tchars(n: usize) -> Vec<TChar> {
    (0..n)
        .map(|i| TChar::Ascii(b'a' + u8::try_from(i % 26).unwrap()))
        .collect()
}

/// Generate `n` `TChar` values with a newline inserted every `line_len` chars,
/// simulating a file with many short lines.
#[allow(dead_code)]
fn gen_line_tchars(n: usize, line_len: usize) -> Vec<TChar> {
    (0..n)
        .map(|i| {
            if i % line_len == line_len - 1 {
                TChar::NewLine
            } else {
                TChar::Ascii(b'a' + u8::try_from(i % 26).unwrap())
            }
        })
        .collect()
}

/// Load benchmark data from the external fixture file when the `bench_fixtures`
/// feature is enabled. Falls back to inline generated data otherwise.
fn load_tchars_for_large_bench() -> Vec<TChar> {
    #[cfg(feature = "bench_fixtures")]
    {
        use std::fs::File;
        use std::io::Read;
        let mut file =
            File::open("../speed_tests/10000_lines.txt").expect("bench_fixtures file missing");
        let mut buf = Vec::new();
        file.read_to_end(&mut buf).expect("read failed");
        buf.into_iter().map(TChar::from).collect()
    }
    #[cfg(not(feature = "bench_fixtures"))]
    {
        // ~500 KB inline substitute: 10 000 lines of 49 chars + newline
        gen_line_tchars(500_000, 50)
    }
}

/// Target size, in UTF-8 bytes, of the non-ASCII workloads. Matches the ~500 KB
/// of the inline ASCII workload so the two read as the same amount of text.
const NON_ASCII_CORPUS_BYTES: usize = 500_000;

/// The non-ASCII text families the benchmarks exercise alongside the ASCII
/// workload. Every grapheme cluster in every family is at most 16 UTF-8 bytes
/// (the inline capacity of `TChar::Utf8`), so each corpus converts to `TChar`s
/// in full. A corpus is lines of ASCII spaces and `\n` between non-ASCII words,
/// the same shape as the ASCII workload.
#[derive(Clone, Copy)]
enum NonAsciiCorpus {
    /// Wide (two-column) Han, Hiragana, Katakana and Hangul text: every
    /// grapheme is a single wide scalar.
    Cjk,
    /// Latin letters followed by one or more combining marks: multi-scalar
    /// grapheme clusters that occupy a single column.
    Combining,
    /// Single emoji, emoji with a variation selector, skin-tone modifiers,
    /// ZWJ sequences, flag pairs and a keycap: wide multi-scalar clusters.
    EmojiZwjFlags,
    /// ASCII words interleaved with the other three families.
    Mixed,
}

impl NonAsciiCorpus {
    const ALL: [Self; 4] = [Self::Cjk, Self::Combining, Self::EmojiZwjFlags, Self::Mixed];

    /// Benchmark-id suffix for this family.
    const fn label(self) -> &'static str {
        match self {
            Self::Cjk => "cjk",
            Self::Combining => "combining",
            Self::EmojiZwjFlags => "emoji_zwj_flags",
            Self::Mixed => "mixed",
        }
    }

    /// The fixed text a corpus repeats.
    const fn seed(self) -> &'static str {
        match self {
            Self::Cjk => {
                "日本語のテキストを表示します 漢字かなカナ\n\
                 한국어 텍스트 렌더링 시험 입니다\n\
                 中文字符宽度测试 全角文字混合\n\
                 東京 大阪 京都 名古屋 札幌 福岡\n"
            }
            Self::Combining => {
                "cafe\u{301} re\u{301}sume\u{301} nai\u{308}ve a\u{308}\u{304} o\u{302}\u{323} n\u{303}\n\
                 u\u{308}\u{301}\u{300} a\u{300}\u{301}\u{302}\u{303}\u{304} e\u{301} i\u{308} o\u{308}\n\
                 t\u{300}\u{301}h\u{302}\u{303}e\u{304}\u{305} q\u{306}u\u{307}i\u{308}c\u{309}k\u{30a}\n"
            }
            Self::EmojiZwjFlags => {
                "\u{1F600} \u{1F680} \u{1F389} \u{2764}\u{FE0F} \u{2600}\u{FE0F} \u{2714}\u{FE0F}\n\
                 \u{1F44D}\u{1F3FD} \u{1F44B}\u{1F3FB} \u{1F9D1}\u{1F3FF}\n\
                 \u{1F468}\u{200D}\u{1F4BB} \u{1F469}\u{200D}\u{1F680} \
                 \u{1F469}\u{1F3FD}\u{200D}\u{1F4BB} \u{1F3F3}\u{FE0F}\u{200D}\u{1F308}\n\
                 \u{1F1FA}\u{1F1F8} \u{1F1EF}\u{1F1F5} \u{1F1E9}\u{1F1EA} \u{1F1EB}\u{1F1F7} 1\u{FE0F}\u{20E3}\n"
            }
            Self::Mixed => {
                "Build \u{2714}\u{FE0F} finished in 日本語 mode for na\u{ef}ve and nai\u{308}ve\n\
                 deploy \u{1F680} to \u{1F1FA}\u{1F1F8} region \u{1F468}\u{200D}\u{1F4BB} on-call: 山田 さん\n\
                 n\u{303}o\u{308} warning \u{26A0}\u{FE0F} disk 92% 한국어 ok \u{1F44D}\u{1F3FD}\n\
                 plain ascii line with no special characters at all, only words\n"
            }
        }
    }
}

/// `kind`'s seed repeated as many whole times as fit in `target_bytes` (at
/// least once), so the corpus always ends on a line boundary.
fn non_ascii_corpus(kind: NonAsciiCorpus, target_bytes: usize) -> String {
    let seed = kind.seed();
    seed.repeat((target_bytes / seed.len()).max(1))
}

/// `non_ascii_corpus` converted to `TChar`s on grapheme boundaries, the way the
/// buffer-level benchmarks take their input. The cluster table is local to
/// this helper: the workload is the text and its cell count, not the cluster
/// storage.
fn non_ascii_tchars(kind: NonAsciiCorpus, target_bytes: usize) -> Vec<TChar> {
    TChar::from_str_lossy(
        &non_ascii_corpus(kind, target_bytes),
        &mut ClusterTable::new(),
    )
}

// ---------------------------------------------------------------
// Benchmark: inserting a large Vec<TChar> in one go
// ---------------------------------------------------------------
fn bench_insert_large_line(c: &mut Criterion) {
    let data = load_tchars_for_large_bench();

    let mut group = c.benchmark_group("buffer_insert_large_line");
    group.throughput(Throughput::Elements(data.len() as u64));

    group.bench_function(BenchmarkId::new("insert_full", data.len()), |b| {
        b.iter(|| {
            let mut buf = Buffer::new(100, 80);
            buf.insert_text(&data);
        });
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: inserting in chunks
// ---------------------------------------------------------------
fn bench_insert_chunks(c: &mut Criterion) {
    let data = load_tchars_for_large_bench();
    let chunks: Vec<Vec<TChar>> = data.chunks(1000).map(<[TChar]>::to_vec).collect();

    let mut group = c.benchmark_group("buffer_insert_chunks");
    group.throughput(Throughput::Elements(data.len() as u64));

    group.bench_function(BenchmarkId::new("insert_chunks_1000", chunks.len()), |b| {
        b.iter(|| {
            let mut buf = Buffer::new(100, 80);
            for chunk in &chunks {
                buf.insert_text(chunk);
            }
        });
    });

    // Non-ASCII workloads: the same 1000-`TChar` chunking over each corpus.
    for kind in NonAsciiCorpus::ALL {
        let non_ascii = non_ascii_tchars(kind, NON_ASCII_CORPUS_BYTES);
        let non_ascii_chunks: Vec<Vec<TChar>> =
            non_ascii.chunks(1000).map(<[TChar]>::to_vec).collect();
        group.throughput(Throughput::Elements(
            conv2::ConvUtil::value_as::<u64>(non_ascii.len()).unwrap(),
        ));

        group.bench_function(
            BenchmarkId::new(
                format!("insert_chunks_1000_{}", kind.label()),
                non_ascii_chunks.len(),
            ),
            |b| {
                b.iter(|| {
                    let mut buf = Buffer::new(100, 80);
                    for chunk in &non_ascii_chunks {
                        buf.insert_text(chunk);
                    }
                });
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: resizing
// ---------------------------------------------------------------
fn bench_resize(c: &mut Criterion) {
    let data = load_tchars_for_large_bench();

    let mut group = c.benchmark_group("buffer_resize");

    group.bench_with_input(BenchmarkId::new("reflow_width", 40), &data, |b, data| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(100, 80);
                buf.insert_text(data);
                buf
            },
            |mut buf| {
                std::hint::black_box(buf.set_size(40, 80, 0));
            },
            BatchSize::LargeInput,
        );
    });

    group.bench_with_input(BenchmarkId::new("shrink_height", 20), &data, |b, data| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(100, 200);
                buf.insert_text(data);
                buf
            },
            |mut buf| {
                std::hint::black_box(buf.set_size(100, 20, 0));
            },
            BatchSize::LargeInput,
        );
    });

    // Width reflow over non-ASCII text: wide and multi-scalar cells wrap and
    // re-wrap at a different boundary than single-column ASCII.
    for kind in NonAsciiCorpus::ALL {
        let non_ascii = non_ascii_tchars(kind, NON_ASCII_CORPUS_BYTES);
        group.bench_with_input(
            BenchmarkId::new(format!("reflow_width_{}", kind.label()), 40),
            &non_ascii,
            |b, data| {
                b.iter_batched(
                    || {
                        let mut buf = Buffer::new(100, 80);
                        buf.insert_text(data);
                        buf
                    },
                    |mut buf| {
                        std::hint::black_box(buf.set_size(40, 80, 0));
                    },
                    BatchSize::LargeInput,
                );
            },
        );
    }

    // Height grow — the primary-buffer grow path. Exercises the primary-buffer grow
    // branch, which now reclaims trailing blank screen-padding below the live
    // cursor instead of appending an unreclaimable blank tail.
    group.bench_with_input(BenchmarkId::new("grow_height", 200), &data, |b, data| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(100, 80);
                buf.insert_text(data);
                buf
            },
            |mut buf| {
                std::hint::black_box(buf.set_size(100, 200, 0));
            },
            BatchSize::LargeInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: extreme softwrap behavior
// ---------------------------------------------------------------
fn bench_softwrap_heavy(c: &mut Criterion) {
    let long_line = "a".repeat(5000);
    let data: Vec<TChar> = long_line.chars().map(TChar::from).collect();

    let mut group = c.benchmark_group("softwrap_heavy");

    group.bench_function("wrap_long_line_to_width_10", |b| {
        b.iter(|| {
            let mut buf = Buffer::new(100, 80);
            buf.insert_text(&data);
            buf.set_size(10, 80, 0);
        });
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmarks: line-feed eviction at the real default scrollback capacity.
//
// Once scrollback is full, every line feed runs
// `Buffer::enforce_scrollback_limit`, which front-drains `rows`, `row_cache`
// and `row_block_map` (a memmove of ~10 000 entries per line feed) and then
// scans the whole block map / every live cell. These benches measure that
// steady-state eviction path at the DEFAULT 10 000-row limit (see
// `Buffer::new` in `buffer/lifecycle.rs`), so the `RowStore`
// storage change could be compared before/after under a named
// Criterion baseline.
//
// They use only public `Buffer` methods (`insert_text`, `handle_cr`,
// `handle_lf`, the prompt / command-block marks, `place_image`, and the idle
// compaction / compression entry points) and never touch `rows`, `row_cache`
// or `row_block_map`, so they compile unchanged across the RowStore refactor.
//
// Geometry is the 124x31 grid used by the matched-protocol
// capture against other terminals. The timed unit is `EVICTION_LF_BURST` (200) lines, each a short
// text insert followed by CR + LF (a real PTY's `\r\n` after ONLCR) — the
// size of one `seq 1 200` style burst. Every LF in the burst evicts exactly
// one row because the buffer already sits at `height + limit` rows.
//
// Harness choice: every scenario builds a FRESH buffer per iteration in the
// untimed setup (`iter_batched_ref` + `BatchSize::PerIteration`) and the
// buffer is dropped outside the timed span. A single reused buffer would stay
// at capacity indefinitely, but it would not stay in the scenario's state: the
// compressed blocks, the image and the prompt marks all scroll off the top
// after enough bursts (each burst evicts 200 rows), silently degenerating
// every scenario into `plain`. Rebuilding per iteration keeps all four
// scenarios and the scaling sweep on one identical methodology, at the cost of
// wall-clock time spent in (untimed) setup.
// ---------------------------------------------------------------

/// Width of the matched-protocol Freminal grid.
const EVICTION_WIDTH: usize = 124;

/// Height of the matched-protocol Freminal grid.
const EVICTION_HEIGHT: usize = 31;

/// Compiled-in default scrollback limit — mirrors `Buffer::new`
/// (`lifecycle.rs`) and `ScrollbackConfig::default`.
const EVICTION_DEFAULT_LIMIT: usize = 10_000;

/// Lines per timed iteration (one `seq 1 200`-sized burst).
const EVICTION_LF_BURST: usize = 200;

/// A prompt mark / command block is recorded every this many filled lines in
/// the `prompts` scenario (~500 marks across a 10 000-row scrollback).
const EVICTION_PROMPT_INTERVAL: usize = 20;

/// Which retained-state the eviction scenario carries in its scrollback.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EvictionScenario {
    /// Plain rows only.
    Plain,
    /// Whole scrollback compacted and compressed.
    Compressed,
    /// OSC 133-style prompt marks and command blocks every
    /// `EVICTION_PROMPT_INTERVAL` lines.
    Prompts,
    /// One inline image placed mid-scrollback.
    Image,
}

/// Record one step of a prompt / command-block cycle for filled line `line`:
/// prompt + command start on line 0 of the interval, output start on line 1,
/// finish on the last line.
fn drive_prompt_cycle(buf: &mut Buffer, line: usize) {
    let phase = line % EVICTION_PROMPT_INTERVAL;
    if phase > 1 && phase != EVICTION_PROMPT_INTERVAL - 1 {
        return;
    }
    let key = MarkerKey::freminal(format!("bench-aid-{}", line / EVICTION_PROMPT_INTERVAL));
    if phase == 0 {
        buf.mark_prompt_row();
        let _id = buf.start_command_block(None, key.clone());
        buf.mark_command_start_row(&key);
    } else if phase == 1 {
        buf.mark_output_start_row(&key);
    } else {
        let _ = buf.finish_command_block(Some(0), &key);
    }
}

/// Build a primary buffer sitting exactly at capacity (`height + limit` rows)
/// in the requested scenario. Untimed setup.
fn build_eviction_buffer(scenario: EvictionScenario, limit: usize) -> Buffer {
    let mut buf = Buffer::new(EVICTION_WIDTH, EVICTION_HEIGHT).with_scrollback_limit(limit);

    // Fill past capacity so the scrollback is at its steady-state cap before
    // any timed work runs.
    let total_lines = EVICTION_HEIGHT + limit + 8;
    let image_line = total_lines / 2;
    for i in 0..total_lines {
        if scenario == EvictionScenario::Prompts {
            drive_prompt_cycle(&mut buf, i);
        }
        if scenario == EvictionScenario::Image && i == image_line {
            let _ = buf.place_image(
                make_bench_image(1),
                0,
                PlaceImageRequest {
                    protocol: ImageProtocol::Kitty,
                    image_number: None,
                    placement_id: None,
                    z_index: 0,
                    source_crop: None,
                    placement_instance: 1,
                    subcell_offset: None,
                    mode: ImagePlacementMode::Inline,
                    size: PlacementSize {
                        cols: 4,
                        rows: 2,
                        mode: ImageSizeMode::NativePixels,
                    },
                },
            );
        }
        let text: Vec<TChar> = format!("line{i:06}")
            .bytes()
            .cycle()
            .take(EVICTION_WIDTH)
            .map(TChar::Ascii)
            .collect();
        buf.insert_text(&text);
        buf.handle_cr();
        buf.handle_lf();
    }

    if scenario == EvictionScenario::Compressed {
        // The two entry points the PTY idle tick drives, run to completion
        // (usize::MAX budget) so the whole scrollback is compressed and the
        // timed evictions hit compressed blocks.
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let _ = buf.compress_idle_scrollback(usize::MAX);
    }

    buf
}

/// Verify (once, outside any timing) that a scenario's buffer really is at
/// capacity and really carries the state the scenario claims to measure.
fn assert_eviction_scenario(scenario: EvictionScenario, limit: usize) {
    let buf = build_eviction_buffer(scenario, limit);
    let heap = buf.heap_bytes();
    assert_eq!(
        heap.total_rows,
        EVICTION_HEIGHT + limit,
        "scenario buffer must sit exactly at capacity"
    );
    match scenario {
        EvictionScenario::Plain => {}
        EvictionScenario::Compressed => assert!(
            heap.blocks_bytes > 0,
            "compressed scenario must hold compressed blocks"
        ),
        EvictionScenario::Prompts => {
            assert!(
                buf.prompt_rows().len() >= limit / EVICTION_PROMPT_INTERVAL - 2,
                "prompts scenario must retain ~one mark per interval"
            );
            assert!(buf.command_blocks().len() >= limit / EVICTION_PROMPT_INTERVAL - 2);
        }
        EvictionScenario::Image => assert!(
            !buf.placements().is_empty(),
            "image scenario must retain image placements"
        ),
    }
}

/// The timed unit: one burst of `EVICTION_LF_BURST` short lines.
fn eviction_burst(buf: &mut Buffer, payload: &[TChar]) {
    for _ in 0..EVICTION_LF_BURST {
        buf.insert_text(payload);
        buf.handle_cr();
        buf.handle_lf();
    }
}

fn eviction_payload() -> Vec<TChar> {
    b"sustained output burst line 12345"
        .iter()
        .copied()
        .map(TChar::Ascii)
        .collect()
}

fn run_eviction_scenario(
    group: &mut BenchmarkGroup<'_, WallTime>,
    id: BenchmarkId,
    scenario: EvictionScenario,
    limit: usize,
    payload: &[TChar],
) {
    assert_eviction_scenario(scenario, limit);
    group.bench_function(id, |b| {
        b.iter_batched_ref(
            || build_eviction_buffer(scenario, limit),
            |buf| eviction_burst(buf, payload),
            BatchSize::PerIteration,
        );
    });
}

// IDs: plain | compressed | prompts | image. Each times
// `EVICTION_LF_BURST` (200) line feeds, each with a short text insert, on a
// 124x31 buffer already at the default 10 000-row capacity.
fn bench_lf_eviction_at_capacity(c: &mut Criterion) {
    let payload = eviction_payload();
    let mut group = c.benchmark_group("bench_lf_eviction_at_capacity");
    group.throughput(Throughput::Elements(EVICTION_LF_BURST as u64));
    // Per-group override of the file-wide 2 s: the `image` scenario is the
    // slowest because eviction also drops the placements whose rows leave the
    // buffer and frees the images they leave unplaced (a cost proportional to
    // the placements held). A longer window keeps Criterion
    // from warning that it cannot finish 10 samples in the default time.
    group.measurement_time(Duration::from_secs(5));

    for (name, scenario) in [
        ("plain", EvictionScenario::Plain),
        ("compressed", EvictionScenario::Compressed),
        ("prompts", EvictionScenario::Prompts),
        ("image", EvictionScenario::Image),
    ] {
        run_eviction_scenario(
            &mut group,
            BenchmarkId::from_parameter(name),
            scenario,
            EVICTION_DEFAULT_LIMIT,
            &payload,
        );
    }

    group.finish();
}

// Retained-row-count sweep: the `plain` scenario at scrollback limits 1 000,
// 10 000 and 50 000, with identical timed work (one 200-line burst). If
// eviction is O(retained rows) the per-burst time scales with the limit; if it
// is O(evicted rows) the three IDs are flat.
fn bench_lf_eviction_scaling(c: &mut Criterion) {
    let payload = eviction_payload();
    let mut group = c.benchmark_group("bench_lf_eviction_scaling");
    group.throughput(Throughput::Elements(EVICTION_LF_BURST as u64));
    // Per-group override of the file-wide 2 s: the 50 000-row burst takes
    // ~20 ms and 10 samples exceed the default budget.
    group.measurement_time(Duration::from_secs(3));

    for limit in [1_000usize, 10_000, 50_000] {
        run_eviction_scenario(
            &mut group,
            BenchmarkId::new("plain", limit),
            EvictionScenario::Plain,
            limit,
            &payload,
        );
    }

    group.finish();
}

// Long-run eviction. The at-capacity benches above time ONE
// 200-line burst on a freshly built buffer, so the moving head never gets as
// far as the compaction threshold (`max(live / 2, 64)` dead slots, ~5 000
// evictions at the default limit) and `RowStore::compact` is never inside a
// measurement. This bench times one buffer across at least TWO live-buffer
// lengths of line feeds, so every iteration includes several compactions, and
// the Criterion mean is the amortised cost per line feed with compaction.
//
// The mean hides a stall: compaction moves every live row at once, inside one
// line feed. `report_burst_latency` is an untimed-by-Criterion probe that
// times every 200-line burst of the same run and prints the mean, p99 and the
// worst burst. It is a bench helper, not a test: it asserts nothing, because a
// latency ceiling is a judgement on a particular machine.

/// Line feeds per long-run iteration: two full live-buffer lengths, plus slack
/// so the final partial burst cannot leave the second compaction out.
const fn long_run_line_feeds(limit: usize) -> usize {
    2 * (limit + EVICTION_HEIGHT) + 2 * EVICTION_LF_BURST
}

/// Print per-burst latency over `long_run_line_feeds(limit)` line feeds,
/// repeated `passes` times on one at-capacity buffer.
fn report_burst_latency(limit: usize, passes: usize) {
    let payload = eviction_payload();
    let mut buf = build_eviction_buffer(EvictionScenario::Plain, limit);
    let bursts_per_pass = long_run_line_feeds(limit) / EVICTION_LF_BURST;
    let mut samples: Vec<Duration> = Vec::with_capacity(bursts_per_pass * passes);
    for _ in 0..passes {
        for _ in 0..bursts_per_pass {
            let start = std::time::Instant::now();
            eviction_burst(&mut buf, &payload);
            samples.push(start.elapsed());
        }
    }
    samples.sort_unstable();
    let total: Duration = samples.iter().sum();
    let count = u32::try_from(samples.len()).unwrap_or(u32::MAX).max(1);
    let mean = total / count;
    let at = |q: f64| {
        let len_f = f64::approx_from(samples.len())
            .expect("sample count is far below 2^53, so it converts to f64 exactly");
        let idx = <usize as ApproxFrom<f64, RoundToZero>>::approx_from(len_f * q)
            .expect("a quantile in [0, 1] of the sample count fits in usize");
        samples[idx.min(samples.len() - 1)]
    };
    // A burst that contains a compaction is far above the median; count the
    // bursts more than 3x the median as compaction bursts.
    let median = at(0.5);
    let slow = samples.iter().filter(|d| **d > median * 3).count();
    eprintln!(
        "[burst-latency limit={limit}] {} bursts of {EVICTION_LF_BURST} LF: mean {mean:?}, \
         median {median:?}, p99 {:?}, max {:?}; {slow} burst(s) > 3x median \
         (compaction); worst-burst overhead {:?} over the median",
        samples.len(),
        at(0.99),
        samples[samples.len() - 1],
        samples[samples.len() - 1].saturating_sub(median),
    );
}

// IDs: plain/<limit>. Times `long_run_line_feeds(limit)` line feeds (with a
// short text insert each) on one at-capacity buffer, compactions included.
fn bench_lf_eviction_long_run(c: &mut Criterion) {
    let payload = eviction_payload();
    // The probe runs at registration time, so honour a Criterion name filter
    // (any positional argument) rather than adding it to every unrelated run.
    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    if filters.is_empty() || filters.iter().any(|f| f.contains("long_run")) {
        for limit in [EVICTION_DEFAULT_LIMIT, 50_000] {
            report_burst_latency(limit, 3);
        }
    }

    let mut group = c.benchmark_group("bench_lf_eviction_long_run");
    group.measurement_time(Duration::from_secs(5));
    let limit = EVICTION_DEFAULT_LIMIT;
    let line_feeds = long_run_line_feeds(limit);
    group.throughput(Throughput::Elements(line_feeds as u64));
    assert_eviction_scenario(EvictionScenario::Plain, limit);
    group.bench_function(BenchmarkId::new("plain", limit), |b| {
        b.iter_batched_ref(
            || build_eviction_buffer(EvictionScenario::Plain, limit),
            |buf| {
                for _ in 0..line_feeds / EVICTION_LF_BURST {
                    eviction_burst(buf, &payload);
                }
            },
            BatchSize::PerIteration,
        );
    });
    group.finish();
}

// ---------------------------------------------------------------
// Criterion bootstrap
// ---------------------------------------------------------------
fn bench_visible_flatten(c: &mut Criterion) {
    // Pre-populate a 200×50 buffer with content so all visible rows are non-empty.
    let data: Vec<TChar> = gen_ascii_tchars(200 * 50);
    let mut buf = Buffer::new(200, 50);
    buf.insert_text(&data);

    let mut group = c.benchmark_group("bench_visible_flatten");
    group.throughput(Throughput::Elements((200 * 50) as u64));

    group.bench_function("visible_200x50", |b| {
        b.iter(|| {
            std::hint::black_box(buf.visible_as_tchars_and_tags(0));
        });
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: flatten scrollback rows
// ---------------------------------------------------------------
fn bench_scrollback_flatten(c: &mut Criterion) {
    // Fill enough lines to create ~1000 scrollback rows.
    // With width=80 and height=24, each line is 80 chars + LF.
    // 1024 extra lines above the visible window.
    let lines = 1024 + 24;
    let mut data = Vec::with_capacity(lines * 81);
    for _ in 0..lines {
        for _ in 0..80 {
            data.push(TChar::Ascii(b'x'));
        }
        data.push(TChar::NewLine);
    }
    let mut buf = Buffer::new(80, 24);
    buf.insert_text(&data);

    let mut group = c.benchmark_group("bench_scrollback_flatten");
    group.throughput(Throughput::Elements(1024 * 80));

    group.bench_function("scrollback_1024_rows", |b| {
        b.iter(|| {
            std::hint::black_box(buf.scrollback_as_tchars_and_tags(0));
        });
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: copying a selection that covers a full scrollback.
//
// 10,000 rows of coloured shell-like content, copied whole, with the
// scrollback as written and with it compressed as the idle tick leaves it.
// Copying only reads, so one buffer serves every iteration.
// ---------------------------------------------------------------
fn bench_extract_text(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_extract_text");
    for storage in [ReflowStorage::Live, ReflowStorage::Compressed] {
        let buf = build_reflow_buffer(10_000, storage);
        let first = buf.row_number_at(0);
        let last = buf.row_number_at(buf.rows().len() - 1);
        // Outside the timing: a range that resolves to nothing would time
        // nothing.
        for copied in [
            buf.extract_text(first, 0, last, REFLOW_WIDTH - 1),
            buf.extract_block_text(first, 0, last, REFLOW_WIDTH - 1),
        ] {
            assert!(copied.len() > 500_000, "{} bytes copied", copied.len());
        }
        group.bench_function(BenchmarkId::new("linear", storage.label()), |b| {
            b.iter(|| {
                std::hint::black_box(buf.extract_text(first, 0, last, REFLOW_WIDTH - 1));
            });
        });
        group.bench_function(BenchmarkId::new("block", storage.label()), |b| {
            b.iter(|| {
                std::hint::black_box(buf.extract_block_text(first, 0, last, REFLOW_WIDTH - 1));
            });
        });
    }
    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: insert with frequent color-tag changes
// ---------------------------------------------------------------
fn bench_insert_with_color_changes(c: &mut Criterion) {
    // Build a sequence where the format tag changes every 8 characters,
    // alternating between two different foreground colors.
    const SEGMENT: usize = 8;
    const TOTAL: usize = 4_000;
    let colors = [
        TerminalColor::Custom(255, 0, 0),
        TerminalColor::Custom(0, 255, 0),
        TerminalColor::Custom(0, 0, 255),
        TerminalColor::Custom(255, 255, 0),
    ];

    let mut group = c.benchmark_group("bench_insert_with_color_changes");
    group.throughput(Throughput::Elements(TOTAL as u64));

    group.bench_function("color_change_every_8_chars", |b| {
        b.iter_batched(
            // Setup: build (tag, chars) pairs outside the timed section.
            || {
                (0..TOTAL / SEGMENT)
                    .map(|i| {
                        let color = colors[i % colors.len()];
                        let tag = FormatTag {
                            start: 0,
                            end: usize::MAX,
                            colors: StateColors {
                                color,
                                ..StateColors::default()
                            },
                            attributes: TextAttributes::default(),
                            url: None,
                        };
                        let chars: Vec<TChar> = (0..SEGMENT)
                            .map(|j| TChar::Ascii(b'a' + u8::try_from(j).unwrap()))
                            .collect();
                        (tag, chars)
                    })
                    .collect::<Vec<_>>()
            },
            // Timed section: insert each segment with its own format tag.
            |segments| {
                let mut buf = Buffer::new(80, 50);
                for (tag, chars) in segments {
                    buf.set_format(tag);
                    buf.insert_text(&chars);
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: cursor ops (CUP + data) — TUI screen redraw pattern
// ---------------------------------------------------------------
fn bench_cursor_ops(c: &mut Criterion) {
    // Simulate a TUI app: for each of 24 rows, position the cursor then write
    // a full line of 80 characters.
    const ROWS: usize = 24;
    const COLS: usize = 80;

    let letters = lowercase_tchars();

    let mut group = c.benchmark_group("bench_cursor_ops");
    group.throughput(Throughput::Elements((ROWS * COLS) as u64));

    group.bench_function("cup_then_data_24x80", |b| {
        b.iter_batched(
            || Buffer::new(80, 24),
            |mut buf| {
                for row in 0..ROWS {
                    buf.set_cursor_pos(Some(0), Some(row));
                    let line: Vec<TChar> = (0..COLS).map(|i| letters[i % 26]).collect();
                    buf.insert_text(&line);
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

/// Put the allocator into the state a long-running process converges to.
///
/// glibc returns the top of the heap to the OS whenever the free chunk there
/// exceeds a trim threshold, and it raises that threshold dynamically to
/// match the largest mmapped block the process has freed (capped at 32 MiB,
/// with the trim threshold set to twice that). A benchmark that builds and
/// drops about 25 MB of rows per iteration is therefore either trimmed and
/// re-faulted every iteration or not, depending on what ran earlier in the
/// process. Freeing one large block just under the cap, once, makes the
/// outcome deterministic. On other allocators this is a harmless allocation.
fn settle_heap_trim_threshold() {
    static SETTLE: Once = Once::new();
    SETTLE.call_once(|| {
        let block = Vec::<u8>::with_capacity(31 << 20);
        drop(std::hint::black_box(block));
    });
}

// ---------------------------------------------------------------
// Benchmark: LF until scrollback limit — stress handle_lf + limit enforcement
// ---------------------------------------------------------------
fn bench_lf_heavy(c: &mut Criterion) {
    // Push 4 100 LFs through `handle_lf` on a default `Buffer::new(80, 24)`.
    //
    // The compiled-in default scrollback limit is now 10 000 rows (it was
    // raised from 4 000), so 4 100 LFs no longer reach capacity: this
    // bench measures buffer growth (`push_row` below the limit), NOT the
    // `enforce_scrollback_limit` front-drain. The ID and workload are kept
    // unchanged so historical baselines stay comparable. Eviction at the real
    // default capacity is covered by `bench_lf_eviction_at_capacity` and
    // `bench_lf_eviction_scaling`.
    //
    // The allocator is settled first, so the freed rows are not trimmed back
    // to the OS between iterations: the ID measures the line-feed and growth
    // cost, not page faults.
    const LF_COUNT: usize = 4_100;

    settle_heap_trim_threshold();

    let letters = lowercase_tchars();

    let mut group = c.benchmark_group("bench_lf_heavy");
    group.throughput(Throughput::Elements(LF_COUNT as u64));

    group.bench_function("lf_4100_times", |b| {
        b.iter_batched(
            || Buffer::new(80, 24),
            |mut buf| {
                for i in 0..LF_COUNT {
                    // Write one character per line so rows are not empty.
                    buf.insert_text(&[letters[i % 26]]);
                    buf.handle_lf();
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: steady-state LF at scrollback capacity — `merge_cache`
// rotation invalidation cost.
//
// At scrollback capacity every line feed evicts a row, so the visible
// window's first logical row number advances and the merge-cache
// fingerprint (keyed by that number) misses (see
// `Buffer::merge_cache`'s field doc and the
// `incremental_merge_matches_oracle_after_scrollback_capacity_rotation`
// regression test in `flatten.rs`). The very next
// `visible_as_tchars_and_tags` flatten therefore cannot take the
// incremental fast path and must fully re-merge the whole visible window. This benchmark isolates that worst case: a
// buffer already sitting at its scrollback cap, then one LF (which always
// rotates) immediately followed by one flatten, repeated every iteration
// so the flatten never gets to reuse a warm cache. Two window heights are
// measured to show the cost scales with `height` (a full-window re-merge),
// not with `scrollback_limit`.
// ---------------------------------------------------------------
fn build_buffer_at_scrollback_capacity(
    width: usize,
    height: usize,
    scrollback_limit: usize,
) -> Buffer {
    let mut buf = Buffer::new(width, height).with_scrollback_limit(scrollback_limit);
    // Fill well past capacity so scrollback is already at its steady-state
    // cap before any timed iteration runs (pre-fill happens outside the
    // timed closure via `iter_batched`'s setup callback).
    let total_lines = height + scrollback_limit + 8;
    for i in 0..total_lines {
        let text: Vec<TChar> = format!("line{i:06}")
            .bytes()
            .cycle()
            .take(width)
            .map(TChar::Ascii)
            .collect();
        buf.insert_text(&text);
        buf.handle_lf();
        buf.handle_cr();
    }
    buf
}

fn bench_lf_flatten_at_capacity(c: &mut Criterion) {
    const WIDTH: usize = 200;
    const SCROLLBACK_LIMIT: usize = 4_000;

    let mut group = c.benchmark_group("bench_lf_flatten_at_capacity");

    for height in [24usize, 100usize] {
        group.bench_with_input(
            BenchmarkId::new("lf_then_flatten_steady_state", height),
            &height,
            |b, &height| {
                // `iter_batched_ref` (not `iter_batched`): the routine takes
                // `&mut Buffer`, so the ~`height + SCROLLBACK_LIMIT`-row
                // buffer's destructor runs when the batch's input `Vec` is
                // dropped — OUTSIDE the timed span — instead of inside the
                // routine on every iteration. With by-value `iter_batched`
                // the per-iteration buffer drop dominated the measurement
                // (thousands of `Row` frees), swamping the single LF+flatten
                // this bench isolates and making the result track
                // `SCROLLBACK_LIMIT` rather than `height`. The buffer stays at
                // capacity across the reused iterations (each LF is a
                // push+drain that nets `rows.len()` unchanged), so every timed
                // iteration remains in the exact steady state under test.
                b.iter_batched_ref(
                    || {
                        let mut buf =
                            build_buffer_at_scrollback_capacity(WIDTH, height, SCROLLBACK_LIMIT);
                        // Warm the merge cache once, outside the timed
                        // section, so the timed rotation+flatten pair below
                        // starts from a populated (not merely absent) cache
                        // — matching the real steady-state PTY loop, where
                        // the previous frame already warmed it.
                        let _ = buf.visible_as_tchars_and_tags(0);
                        buf
                    },
                    |buf| {
                        buf.insert_text(&[TChar::Ascii(b'x')]);
                        buf.handle_lf();
                        buf.handle_cr();
                        std::hint::black_box(buf.visible_as_tchars_and_tags(0));
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: batched LF then flatten at scrollback capacity — amortized
// re-merge cost under realistic PTY-read batching.
//
// `bench_lf_flatten_at_capacity` above measures the worst case: exactly one
// LF (which always rotates scrollback and nulls `merge_cache` once already
// at capacity) immediately followed by one flatten, so the O(window-height)
// full re-merge is paid on every single line. That is not how
// `visible_as_tchars_and_tags` (via `build_snapshot`) is actually driven in
// production: the GUI/PTY thread batches up to 64 read chunks (up to
// ~256 KiB) before publishing a single snapshot, so many LFs typically
// happen between two flatten calls. This benchmark isolates that amortized
// case instead: for a buffer already at scrollback capacity, perform `K`
// LFs back-to-back, then exactly ONE flatten, as a single timed iteration —
// for `K` in `[1, 8, 32, 128, 512]`. If PTY-read batching already mitigates
// the re-merge cost identified above in realistic usage, the
// per-LF amortized cost (total time / K) should fall sharply as `K` grows,
// since the single full re-merge's cost is spread across all K lines
// instead of being paid once per line as in the worst-case benchmark above.
//
// Only height=100 is measured (a deliberate limit): it is the more realistic,
// interesting window size, and crossing every K with both heights adds
// little beyond what `bench_lf_flatten_at_capacity` already shows about the
// height dependency.
// ---------------------------------------------------------------
fn bench_lf_batch_then_flatten_at_capacity(c: &mut Criterion) {
    const WIDTH: usize = 200;
    const SCROLLBACK_LIMIT: usize = 4_000;
    const HEIGHT: usize = 100;

    let mut group = c.benchmark_group("bench_lf_batch_then_flatten_at_capacity");

    for k in [1usize, 8, 32, 128, 512] {
        group.bench_with_input(
            BenchmarkId::new("lf_batch_then_flatten_steady_state", k),
            &k,
            |b, &k| {
                // Same `iter_batched_ref` care as `bench_lf_flatten_at_capacity`:
                // the routine takes `&mut Buffer`, so the ~`HEIGHT +
                // SCROLLBACK_LIMIT`-row buffer's destructor runs when the
                // batch's input `Vec` is dropped — OUTSIDE the timed span —
                // instead of inside the routine on every iteration. The
                // buffer stays at capacity across all K LFs within one
                // iteration: each LF's push+drain nets `rows.len()`
                // unchanged, so this holds for any K, and every timed
                // iteration remains in the exact steady state under test.
                b.iter_batched_ref(
                    || {
                        let mut buf =
                            build_buffer_at_scrollback_capacity(WIDTH, HEIGHT, SCROLLBACK_LIMIT);
                        // Warm the merge cache once, outside the timed
                        // section, matching the real steady-state PTY loop
                        // where the previous frame already warmed it.
                        let _ = buf.visible_as_tchars_and_tags(0);
                        buf
                    },
                    |buf| {
                        for _ in 0..k {
                            buf.insert_text(&[TChar::Ascii(b'x')]);
                            buf.handle_lf();
                            buf.handle_cr();
                        }
                        std::hint::black_box(buf.visible_as_tchars_and_tags(0));
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: erase display (ED) on a full buffer
// ---------------------------------------------------------------
fn bench_erase_display(c: &mut Criterion) {
    // Fill a 80×24 buffer then erase it. Measure only the erase.
    let data = gen_ascii_tchars(80 * 24);

    let mut group = c.benchmark_group("bench_erase_display");

    group.bench_function("erase_to_end_of_display_80x24", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(80, 24);
                buf.insert_text(&data);
                buf
            },
            |mut buf| {
                buf.erase_to_end_of_display();
            },
            BatchSize::SmallInput,
        );
    });

    // The fill above leaves the cursor on the last cell, so that case erases
    // almost nothing. From home the whole screen is erased.
    group.bench_function("erase_to_end_of_display_from_home_80x24", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(80, 24);
                buf.insert_text(&data);
                buf.set_cursor_pos(Some(0), Some(0));
                buf
            },
            |mut buf| {
                buf.erase_to_end_of_display();
                // Returned, so that dropping it is not timed.
                std::hint::black_box(buf)
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: scrollback rendering at various offsets
// ---------------------------------------------------------------
fn bench_scrollback_render(c: &mut Criterion) {
    // Pre-populate a buffer with ~5000 rows of scrollback.
    // width=80, height=24 → 5000+24 lines needed for 5000 scrollback rows.
    let total_lines = 5024;
    let mut data = Vec::with_capacity(total_lines * 81);
    for i in 0..total_lines {
        for j in 0..80 {
            data.push(TChar::Ascii(b'a' + u8::try_from((i + j) % 26).unwrap()));
        }
        data.push(TChar::NewLine);
    }
    let mut buf = Buffer::new(80, 24);
    buf.insert_text(&data);

    let mut group = c.benchmark_group("bench_scrollback_render");
    group.throughput(Throughput::Elements((80 * 24) as u64));

    for offset in [0, 1000, 4000] {
        group.bench_with_input(
            BenchmarkId::new("visible_at_offset", offset),
            &offset,
            |b, &offset| {
                b.iter(|| {
                    std::hint::black_box(buf.visible_as_tchars_and_tags(offset));
                });
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: alternate screen switch
// ---------------------------------------------------------------
fn bench_alternate_screen_switch(c: &mut Criterion) {
    // Measure the cost of entering and leaving the alternate screen on a
    // populated buffer, in the shape `?1049h` / `?1049l` drive: DECSC, cleared
    // switch on the way in; switch, DECRC on the way out. The IDs are the
    // pre-existing ones so the before/after comparison lines up. Every routine
    // returns the buffer so criterion drops it outside the timed region: the
    // measurement is the switch, not the deallocation of two screens.
    let primary_data = gen_ascii_tchars(80 * 100); // 100 lines in primary
    let alt_data = gen_ascii_tchars(80 * 24); // full alternate screen

    let mut group = c.benchmark_group("bench_alternate_screen_switch");

    group.bench_function("enter_alternate", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(80, 24);
                buf.insert_text(&primary_data);
                buf
            },
            |mut buf| {
                buf.save_cursor();
                buf.switch_to_alternate_cleared();
                // Returned, so the buffer is dropped outside the timed region.
                buf
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("leave_alternate", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(80, 24);
                buf.insert_text(&primary_data);
                buf.save_cursor();
                buf.switch_to_alternate_cleared();
                buf.insert_text(&alt_data);
                buf
            },
            |mut buf| {
                buf.switch_to_primary();
                buf.restore_cursor();
                buf
            },
            BatchSize::SmallInput,
        );
    });

    // Re-entry onto an alternate screen that is already parked with content:
    // the persisted path, a pure move of the parked store with no allocation
    // of a fresh blank screen.
    group.bench_function("alternate_reenter", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(80, 24);
                buf.insert_text(&primary_data);
                buf.switch_to_alternate_cleared();
                buf.insert_text(&alt_data);
                buf.switch_to_primary();
                buf
            },
            |mut buf| {
                buf.switch_to_alternate();
                buf
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: erase entire display — ED Ps=2
// ---------------------------------------------------------------
fn bench_erase_display_full(c: &mut Criterion) {
    // Fill a 200×50 buffer then erase entire display.
    let data = gen_ascii_tchars(200 * 50);

    let mut group = c.benchmark_group("bench_erase_display_full");

    group.bench_function("erase_display_200x50", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(200, 50);
                buf.insert_text(&data);
                buf
            },
            |mut buf| {
                buf.erase_display();
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: LF-heavy scroll with BCE (non-default background)
// ---------------------------------------------------------------
fn bench_lf_heavy_bce(c: &mut Criterion) {
    // Same workload as bench_lf_heavy but with a non-default background
    // color set, exercising the BCE fill path in push_row / handle_lf. As
    // with `bench_lf_heavy`, 4 100 LFs stay below the default 10 000-row
    // scrollback limit, so no eviction occurs (see the note there).
    const LF_COUNT: usize = 4_100;

    settle_heap_trim_threshold();

    let bce_tag = FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Blue),
        ..FormatTag::default()
    };

    let letters = lowercase_tchars();

    let mut group = c.benchmark_group("bench_lf_heavy_bce");
    group.throughput(Throughput::Elements(LF_COUNT as u64));

    group.bench_function("lf_4100_times_bce", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(80, 24);
                buf.set_format(bce_tag.clone());
                buf
            },
            |mut buf| {
                for i in 0..LF_COUNT {
                    buf.insert_text(&[letters[i % 26]]);
                    buf.handle_lf();
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: erase display with BCE (non-default background)
// ---------------------------------------------------------------
fn bench_erase_display_bce(c: &mut Criterion) {
    // Fill a 80×24 buffer then erase it with a non-default background,
    // exercising the BCE path in row clearing.
    let data = gen_ascii_tchars(80 * 24);

    let bce_tag = FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Red),
        ..FormatTag::default()
    };

    let mut group = c.benchmark_group("bench_erase_display_bce");

    group.bench_function("erase_display_80x24_bce", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(80, 24);
                buf.set_format(bce_tag.clone());
                buf.insert_text(&data);
                buf
            },
            |mut buf| {
                buf.erase_display();
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: push the screen into the scrollback — ED Ps=22
// ---------------------------------------------------------------
fn bench_erase_display_to_scrollback(c: &mut Criterion) {
    // The scrollback is at its cap, so every pushed row evicts the oldest
    // one; the last case has room, so nothing is evicted.
    const LIMIT: usize = 1_000;

    let mut group = c.benchmark_group("bench_erase_display_to_scrollback");

    for (width, height, limit, name) in [
        (200, 50, LIMIT, "to_scrollback_200x50_full"),
        (80, 24, LIMIT, "to_scrollback_80x24_full"),
        (80, 24, 10 * LIMIT, "to_scrollback_80x24_room"),
    ] {
        group.bench_function(name, |b| {
            // By reference, so dropping the large buffer is not timed.
            b.iter_batched_ref(
                || build_buffer_at_scrollback_capacity(width, height, limit),
                |buf| {
                    buf.erase_display_to_scrollback();
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: move_cursor_relative — stress the CUU/CUD/CUF/CUB hot path.
// This is the path that clamped_offset() runs on; it exercises the
// usize<->i32 conversions used by relative cursor motion.
// ---------------------------------------------------------------
fn bench_move_cursor_relative(c: &mut Criterion) {
    const ITERS: usize = 10_000;

    let mut group = c.benchmark_group("bench_move_cursor_relative");
    group.throughput(Throughput::Elements(ITERS as u64));

    group.bench_function("alternating_dx_dy_80x24", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(80, 24);
                buf.set_cursor_pos(Some(40), Some(12));
                buf
            },
            |mut buf| {
                // Alternate between +1/-1 in x and y; clamping kicks in at edges.
                for i in 0..ITERS {
                    let dx = if i % 2 == 0 { 1 } else { -1 };
                    let dy = if i % 4 < 2 { 1 } else { -1 };
                    buf.move_cursor_relative(dx, dy);
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: flatten a buffer whose visible rows each contain a plain URL.
//
// Measures the cost of the single-pass URL detection + tag splicing.
// Each iteration builds a fresh buffer so the flatten cache
// starts cold; this captures the full work of byte-mirror construction,
// regex scanning, and tag splicing across the full visible window.
// ---------------------------------------------------------------
fn bench_flatten_url_heavy(c: &mut Criterion) {
    let width = 80usize;
    let height = 50usize;
    let url = b"https://example.com/path?q=1&r=2";
    let prefix = b"see ";
    let suffix_template = b" for more info xyz";

    // One row's content. A real hard break is driven per row via
    // `handle_lf`/`handle_cr` below (matching how the PTY thread actually
    // terminates a line) rather than embedding a `TChar::NewLine` cell in the
    // inserted text: `TChar::NewLine` is an ordinary printable cell to
    // `insert_text`, not a line-break instruction, so embedding it does not
    // produce a hard break and would make every row after the first a DECAWM
    // soft-wrap continuation of one giant logical line — defeating the
    // point of this benchmark (one complete, self-contained URL per row).
    let mut row_data: Vec<TChar> = Vec::with_capacity(width);
    let mut row_len = 0usize;
    for &b in prefix {
        row_data.push(TChar::Ascii(b));
        row_len += 1;
    }
    for &b in url {
        row_data.push(TChar::Ascii(b));
        row_len += 1;
    }
    for &b in suffix_template {
        if row_len >= width {
            break;
        }
        row_data.push(TChar::Ascii(b));
        row_len += 1;
    }
    while row_len < width {
        row_data.push(TChar::Ascii(b' '));
        row_len += 1;
    }

    let mut group = c.benchmark_group("bench_flatten_url_heavy");
    group.throughput(Throughput::Elements((width * height) as u64));

    group.bench_function("visible_80x50_with_urls", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(width, height);
                for i in 0..height {
                    buf.insert_text(&row_data);
                    if i + 1 < height {
                        buf.handle_lf();
                        buf.handle_cr();
                    }
                }
                buf
            },
            |mut buf| {
                std::hint::black_box(buf.visible_as_tchars_and_tags(0));
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: URL auto-detection when it wraps across rows
//
// Unlike `bench_flatten_url_heavy` (one complete URL per row, hard-broken by
// a real newline), this benchmark fills every row edge-to-edge with URL
// content that DECAWM soft-wraps across many rows, so the group-level
// redetect path (URLs wrapping across rows must
// be detected in full) is actually exercised on every flatten.
// ---------------------------------------------------------------
fn bench_flatten_wrapped_url_heavy(c: &mut Criterion) {
    let width = 80usize;
    let height = 50usize;

    // One continuous URL, longer than the whole screen, so it soft-wraps
    // across every row with no hard breaks at all.
    let mut url = String::from("https://example.com/");
    while url.len() < width * height {
        url.push_str("a/very/long/path/segment/");
    }
    let data: Vec<TChar> = url.chars().map(TChar::from).collect();

    let mut group = c.benchmark_group("bench_flatten_wrapped_url_heavy");
    group.throughput(Throughput::Elements((width * height) as u64));

    group.bench_function("visible_80x50_one_wrapped_url", |b| {
        b.iter_batched(
            || {
                let mut buf = Buffer::new(width, height);
                buf.insert_text(&data);
                buf
            },
            |mut buf| {
                std::hint::black_box(buf.visible_as_tchars_and_tags(0));
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: URL auto-detection on text made to be expensive
//
// Terminal output chooses how much text a cell holds (a text sizing block
// holds up to 4096 bytes) and how many URLs are in it. Each ID updates every
// row of a populated window and flattens it. Each row is a line of its own;
// rows that wrap into one another are not covered. The cost is bounded by the
// limits in `url_detect`; `prose` is the ordinary screen to read the others
// against.
//
// - `prose`: 200x50 of ordinary text, no URLs.
// - `dense_urls`: every row just under the row limit, filled with the shortest URLs.
// - `closers`: every row just under the row limit, one URL ending in closing brackets.
// - `over_limit`: every row far past the row limit.
// ---------------------------------------------------------------
fn bench_flatten_url_hostile(c: &mut Criterion) {
    const WIDTH: usize = 200;
    const HEIGHT: usize = 50;
    const BLOCK_BYTES: usize = 4096;

    /// `unit` repeated to `len` bytes after `start`.
    fn filled(start: &str, unit: &str, len: usize) -> String {
        let mut text = start.to_string();
        while text.len() < len {
            text.push_str(unit);
        }
        text.truncate(len);
        text
    }

    /// A window whose every row starts with `blocks` blocks of `text`.
    fn window(text: &str, blocks: usize) -> Buffer {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        let text = TChar::from_multicell_text(text, buf.clusters_mut()).expect("fits in a block");
        let block = MulticellBlock {
            text,
            width: 1,
            source: WidthSource::Explicit,
        };
        for row in 0..HEIGHT {
            buf.set_cursor_pos(Some(0), Some(row));
            buf.insert_multicells(TextSizing::default(), &vec![block; blocks], Irm::Replace);
        }
        buf
    }

    let prose = || {
        let line: Vec<TChar> = filled("", "the quick brown fox ", WIDTH - 1)
            .chars()
            .map(TChar::from)
            .collect();
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        for row in 0..HEIGHT {
            buf.set_cursor_pos(Some(0), Some(row));
            buf.insert_text(&line);
        }
        buf
    };
    // Two blocks and the row's ordinary cells stay in the limit.
    let half_row = (MAX_ROW_SCAN_BYTES - WIDTH) / 2;
    let dense = filled("", "mailto:a ", half_row);
    let closers = filled("https://x", ")", half_row);
    let over = filled("", "mailto:a ", BLOCK_BYTES);

    let mut group = c.benchmark_group("bench_flatten_url_hostile");
    for (id, mut buf) in [
        ("prose", prose()),
        ("dense_urls", window(&dense, 2)),
        ("closers", window(&closers, 2)),
        ("over_limit", window(&over, 100)),
    ] {
        let _ = buf.visible_as_tchars_and_tags(0);
        let mut letters = ['x', 'y'].into_iter().cycle();
        group.bench_function(id, |b| {
            b.iter(|| {
                let letter = TChar::from(letters.next().unwrap_or('x'));
                for row in 0..HEIGHT {
                    buf.set_cursor_pos(Some(150), Some(row));
                    buf.insert_text(&[letter]);
                }
                std::hint::black_box(buf.visible_as_tchars_and_tags(0));
            });
        });
    }
    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: command-block record/finish cycle
//
// Measures the cost of recording 10,000 start/finish command-block cycles.
// Captures the new VecDeque<CommandBlock> machinery added in 72.2.
// ---------------------------------------------------------------
fn bench_command_block_record(c: &mut Criterion) {
    c.bench_function("command_block_record_10k", |b| {
        b.iter_batched(
            || Buffer::new(80, 24),
            |mut buffer| {
                for i in 0..10_000u32 {
                    let key = MarkerKey::freminal(format!("bench-{i}"));
                    let _id = buffer.start_command_block(None, key.clone());
                    let _ = buffer.finish_command_block(Some(0), &key);
                }
            },
            criterion::BatchSize::SmallInput,
        );
    });
}

// ---------------------------------------------------------------
// Benchmark: ImageStore::insert per-insert quota-scan cost
//
// Every insert() now scans all stored images to sum base/anim pool byte
// totals via enforce_quota(). This measures that scan cost at a realistic
// store size (256 stored images) without allocating anywhere near the real
// 320 MB quota — the scan cost scales with image COUNT, not pixel size, so
// images are kept intentionally small (4 KB) to keep setup fast.
//
// Only the insert is timed: the routine returns the store, so Criterion drops
// it outside the timed region. Teardown has its own benchmark below.
// ---------------------------------------------------------------
fn make_bench_image(id: u64) -> InlineImage {
    InlineImage {
        id,
        pixels: std::sync::Arc::from(vec![0u8; 4096]),
        pixel_format: freminal_buffer::image_store::ImagePixelFormat::Rgba8,
        width_px: 32,
        height_px: 32,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

fn bench_image_store_insert_at_quota(c: &mut Criterion) {
    const PRELOAD_COUNT: u64 = 256;

    c.bench_function("image_store_insert_at_quota", |b| {
        b.iter_batched(
            || {
                let mut store = ImageStore::new();
                for id in 0..PRELOAD_COUNT {
                    store.insert(make_bench_image(id));
                }
                store
            },
            |mut store| {
                store.insert(make_bench_image(PRELOAD_COUNT));
                store
            },
            BatchSize::SmallInput,
        );
    });
}

// ---------------------------------------------------------------
// Benchmark: dropping a full ImageStore
//
// Times dropping a store of 257 images, the state the insert benchmark above
// ends in. Production does this only on rare whole-store paths (pane close,
// RIS, alternate-screen clear), so it is measured separately from the insert.
// ---------------------------------------------------------------
fn bench_image_store_teardown(c: &mut Criterion) {
    const PRELOAD_COUNT: u64 = 256;

    c.bench_function("image_store_teardown_full", |b| {
        b.iter_batched(
            || {
                let mut store = ImageStore::new();
                for id in 0..=PRELOAD_COUNT {
                    store.insert(make_bench_image(id));
                }
                store
            },
            drop,
            BatchSize::SmallInput,
        );
    });
}

// ---------------------------------------------------------------
// Benchmark: CompressedBlock compress/decompress round trip
//
// Builds a representative 256-row, ~120-col block of colored content (the
// "shell session" style bracket from the feasibility spike — many
// rows sharing structure with a handful of color changes) and separately
// measures CompressedBlock::from_rows (compress) and decompress_into
// (decompress). Used to justify the IDLE_COMPRESSION_BUDGET tuning in
// freminal/src/gui/pty.rs: per-block decompress cost must stay well under
// one 16.6ms frame (target: ~34µs/256-line block at LZ4 speed).
// ---------------------------------------------------------------
fn build_representative_compact_block(rows: usize, width: usize) -> Vec<CompactRow> {
    let colors = [
        TerminalColor::Custom(0, 200, 0),
        TerminalColor::Custom(200, 200, 0),
        TerminalColor::Default,
    ];

    (0..rows)
        .map(|i| {
            let mut row = Row::new(width);
            let color = colors[i % colors.len()];
            let tag = FormatTag {
                start: 0,
                end: usize::MAX,
                colors: StateColors {
                    color,
                    ..StateColors::default()
                },
                ..FormatTag::default()
            };
            let text = format!("scrollback line {i:06} of representative shell output data");
            let chars: Vec<TChar> = text.bytes().cycle().take(width).map(TChar::Ascii).collect();
            row.insert_text(0, &chars, &tag);
            CompactRow::from_row(&row)
        })
        .collect()
}

/// Like `build_representative_compact_block`, but each row holds non-ASCII
/// text from `kind`, so the compact rows carry multi-byte `TChar::Utf8` cells
/// and wide-glyph head/continuation runs. Row `i` starts `7 * i` graphemes into
/// the corpus (newlines dropped) and takes as many graphemes as fit in `width`
/// columns, so consecutive rows differ the way real scrollback lines do.
fn build_non_ascii_compact_block(
    kind: NonAsciiCorpus,
    rows: usize,
    width: usize,
) -> Vec<CompactRow> {
    let graphemes: Vec<TChar> = non_ascii_tchars(kind, 4096)
        .into_iter()
        .filter(|t| !matches!(t, TChar::NewLine))
        .collect();
    let tag = FormatTag::default();

    (0..rows)
        .map(|i| {
            let mut row = Row::new(width);
            let mut cols = 0usize;
            let chars: Vec<TChar> = graphemes
                .iter()
                .cycle()
                .skip(7 * i)
                .take_while(|t| {
                    cols += t.natural_width().columns();
                    cols <= width
                })
                .copied()
                .collect();
            assert!(
                chars.iter().any(|t| matches!(t, TChar::Utf8(..))),
                "every non-ASCII row must hold at least one multi-byte cell"
            );
            row.insert_text(0, &chars, &tag);
            CompactRow::from_row(&row)
        })
        .collect()
}

fn bench_compressed_block_round_trip(c: &mut Criterion) {
    const ROWS: usize = 256;
    const WIDTH: usize = 120;

    let compact_rows = build_representative_compact_block(ROWS, WIDTH);

    let mut group = c.benchmark_group("bench_compressed_block_round_trip");
    group.throughput(Throughput::Elements(ROWS as u64));

    group.bench_function(BenchmarkId::new("compress", ROWS), |b| {
        b.iter(|| {
            std::hint::black_box(CompressedBlock::from_rows(&compact_rows));
        });
    });

    let block = CompressedBlock::from_rows(&compact_rows);
    let mut scratch = Vec::new();
    group.bench_function(BenchmarkId::new("decompress", ROWS), |b| {
        b.iter(|| {
            std::hint::black_box(block.decompress_into(&mut scratch));
        });
    });

    // Non-ASCII rows: the same compress / decompress pair over each corpus.
    for kind in NonAsciiCorpus::ALL {
        let non_ascii_rows = build_non_ascii_compact_block(kind, ROWS, WIDTH);

        group.bench_function(
            BenchmarkId::new(format!("compress_{}", kind.label()), ROWS),
            |b| {
                b.iter(|| {
                    std::hint::black_box(CompressedBlock::from_rows(&non_ascii_rows));
                });
            },
        );

        let non_ascii_block = CompressedBlock::from_rows(&non_ascii_rows);
        let mut non_ascii_scratch = Vec::new();
        group.bench_function(
            BenchmarkId::new(format!("decompress_{}", kind.label()), ROWS),
            |b| {
                b.iter(|| {
                    std::hint::black_box(non_ascii_block.decompress_into(&mut non_ascii_scratch));
                });
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: scrolling into a compressed scrollback region
//
// Builds a buffer whose entire scrollback has been compacted and
// compressed (mirroring the idle-tick's settled state), then
// measures the real decompress-on-scroll cost paid by a flatten that
// touches the compressed region. Each iteration rebuilds the compressed
// buffer from scratch (`iter_batched` + `BatchSize::LargeInput`) because
// decompression mutates state (single residency — Buffer::ensure_decompressed
// restores rows to Compact and empties `self.blocks`), so a stale
// already-decompressed buffer would not measure the cold path a second time.
// ---------------------------------------------------------------
fn build_compressed_scrollback_buffer() -> Buffer {
    let total_lines = 1024 + 24;
    let mut data = Vec::with_capacity(total_lines * 81);
    for _ in 0..total_lines {
        for _ in 0..80 {
            data.push(TChar::Ascii(b'x'));
        }
        data.push(TChar::NewLine);
    }
    let mut buf = Buffer::new(80, 24);
    buf.insert_text(&data);
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
    buf
}

fn bench_scroll_into_compressed_region(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_scroll_into_compressed_region");
    group.throughput(Throughput::Elements(1024 * 80));

    group.bench_function("scrollback_flatten_1024_compressed_rows", |b| {
        b.iter_batched(
            build_compressed_scrollback_buffer,
            |mut buf| {
                std::hint::black_box(buf.scrollback_as_tchars_and_tags(0));
            },
            BatchSize::LargeInput,
        );
    });

    // Also measure the GUI's actual scroll path: a scrolled-back visible
    // window flatten (the path `scrolled_visible_window_flatten_decompresses_compressed_rows`
    // in `buffer/compression.rs` regression-tests for correctness) reaching
    // all the way into the compressed region.
    group.bench_function("visible_flatten_scrolled_into_compressed", |b| {
        b.iter_batched(
            build_compressed_scrollback_buffer,
            |mut buf| {
                let max_offset = buf.max_scroll_offset();
                std::hint::black_box(buf.visible_as_tchars_and_tags(max_offset));
            },
            BatchSize::LargeInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: absolute per-idle-tick cost of the budgeted background work.
//
// These measure the CPU cost of ONE real idle tick's worth of work, in
// isolation, at the SAME per-tick budgets production uses in
// `freminal/src/gui/pty.rs`. The point is an ABSOLUTE time figure (µs to
// process one tick's rows), not a wall-clock CPU% on the dev box: a machine
// Nx slower simply multiplies the measured µs by N, and the justification for
// the budgets is that even Nx that figure stays far below the 100ms idle-tick
// interval, so a full-scrollback catch-up burst never stalls the PTY tick loop
// or pegs a core on modest hardware.
//
// The two budgets differ (matching production): compaction runs 1024 rows/tick,
// compression 4096 rows/tick. Each bench uses its own production budget so its
// result is directly "one real tick" — no mental scaling needed.
//
// Each iteration rebuilds fresh state (`iter_batched` + `BatchSize::LargeInput`)
// because both operations mutate the buffer (compaction converts Live -> Compact;
// compression evicts Compact -> block with single residency), so a second call
// on the same buffer would find less/no work.
// ---------------------------------------------------------------

/// Matches `IDLE_COMPACTION_BUDGET` in `freminal/src/gui/pty.rs`, so
/// `bench_idle_compaction_tick` measures exactly one production compaction
/// tick's worth of work.
const IDLE_COMPACTION_BUDGET_BENCH: usize = 1024;

/// Matches `IDLE_COMPRESSION_BUDGET` in `freminal/src/gui/pty.rs`, so
/// `bench_idle_compression_tick` measures exactly one production compression
/// tick's worth of work (16 blocks of 256 rows).
const IDLE_COMPRESSION_BUDGET_BENCH: usize = 4096;

/// Build a buffer with `scrollback_rows` rows of representative ~120-col
/// content, all still `Live` (not compacted) — the worst case a compaction
/// tick faces.
fn build_live_scrollback_buffer(scrollback_rows: usize) -> Buffer {
    const WIDTH: usize = 120;
    // + a screen's worth so the visible window sits below the scrollback we
    // want compacted.
    let total_lines = scrollback_rows + 24;
    let mut data = Vec::with_capacity(total_lines * (WIDTH + 1));
    for i in 0..total_lines {
        let text = format!("scrollback line {i:06} of representative shell output data");
        for b in text.bytes().cycle().take(WIDTH) {
            data.push(TChar::Ascii(b));
        }
        data.push(TChar::NewLine);
    }
    let mut buf = Buffer::new(WIDTH, 24);
    buf.insert_text(&data);
    buf
}

fn bench_idle_compaction_tick(c: &mut Criterion) {
    // Twice the budget of all-Live scrollback rows so a full budget's worth of
    // work is available for the tick under test.
    let scrollback_rows = 2 * IDLE_COMPACTION_BUDGET_BENCH;

    let mut group = c.benchmark_group("bench_idle_compaction_tick");
    group.throughput(Throughput::Elements(IDLE_COMPACTION_BUDGET_BENCH as u64));
    group.bench_function(
        BenchmarkId::new("compact", IDLE_COMPACTION_BUDGET_BENCH),
        |b| {
            b.iter_batched(
                || build_live_scrollback_buffer(scrollback_rows),
                |mut buf| {
                    std::hint::black_box(buf.compact_idle_scrollback(IDLE_COMPACTION_BUDGET_BENCH));
                },
                BatchSize::LargeInput,
            );
        },
    );
    group.finish();
}

fn bench_idle_compression_tick(c: &mut Criterion) {
    // Twice the budget of fully-compacted (but uncompressed) scrollback rows so
    // a full compression tick's worth of work (16 blocks of 256 rows) exists.
    let scrollback_rows = 2 * IDLE_COMPRESSION_BUDGET_BENCH;

    let mut group = c.benchmark_group("bench_idle_compression_tick");
    group.throughput(Throughput::Elements(IDLE_COMPRESSION_BUDGET_BENCH as u64));
    group.bench_function(
        BenchmarkId::new("compress", IDLE_COMPRESSION_BUDGET_BENCH),
        |b| {
            b.iter_batched(
                || {
                    let mut buf = build_live_scrollback_buffer(scrollback_rows);
                    // Fully compact first: compression only touches already-compact
                    // rows, so the tick under test starts from the settled-compact
                    // state the real idle loop reaches before compressing.
                    let _ = buf.compact_idle_scrollback(usize::MAX);
                    buf
                },
                |mut buf| {
                    std::hint::black_box(
                        buf.compress_idle_scrollback(IDLE_COMPRESSION_BUDGET_BENCH),
                    );
                },
                BatchSize::LargeInput,
            );
        },
    );
    group.finish();
}

// ---------------------------------------------------------------
// Benchmarks: full-depth width-change reflow.
//
// `buffer_resize` and `softwrap_heavy` reflow small buffers and do not show
// the cost a real pane pays: a width change reflows the WHOLE scrollback
// (`Buffer::reflow_to_width`), so its cost is proportional to scrollback
// depth, not to the width delta. These groups fill the default 10,000-row
// scrollback with realistic shell-like content -- ~70-char lines carrying a
// few colour runs, ~15% of lines long enough to soft-wrap -- bring it to one
// of the three storage states the idle tick produces, and time ONE
// `set_size` width change.
//
// Storage states (via the public idle-tick entry points, run to completion):
// - `live`: rows exactly as written (the state right after output);
// - `compacted`: `compact_idle_scrollback(usize::MAX)`;
// - `compressed`: compacted, then `compress_idle_scrollback(usize::MAX)`,
// so reflow must first decompress every LZ4 block.
//
// Width changes from the 100-column fill width: `widen` (100 -> 160),
// `narrow` (100 -> 60) and `one_col` (100 -> 99). The 1-column case is the
// one a drag resize produces on almost every frame.
//
// Each iteration rebuilds the buffer in untimed setup (`iter_batched` +
// `BatchSize::LargeInput`): reflow replaces every row and leaves them `Live`,
// so a reused buffer would no longer be in the stated storage state. The
// reflowed buffer is returned from the routine so its drop is not timed.
//
// The 100,000-row variant (`reflow_full_depth_100k`, `one_col` only) costs
// over a second per iteration plus setup, so it is opt-in: it runs only when
// the Criterion filter names `100k`, e.g.
// `cargo bench -p freminal-buffer --bench buffer_row_bench -- reflow_full_depth_100k`.
// ---------------------------------------------------------------

/// Fill width of the reflow benches (columns).
const REFLOW_WIDTH: usize = 100;

/// Screen height of the reflow benches (rows).
const REFLOW_HEIGHT: usize = 40;

/// Storage state of the scrollback when the timed reflow runs.
#[derive(Clone, Copy)]
enum ReflowStorage {
    Live,
    Compacted,
    Compressed,
}

impl ReflowStorage {
    const ALL: [Self; 3] = [Self::Live, Self::Compacted, Self::Compressed];

    const fn label(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Compacted => "compacted",
            Self::Compressed => "compressed",
        }
    }
}

/// The width changes timed, as `(label, new_width)`.
const REFLOW_WIDTH_CHANGES: [(&str, usize); 3] = [
    ("widen", 160),
    ("narrow", 60),
    ("one_col", REFLOW_WIDTH - 1),
];

/// A foreground-only format tag in `color`.
fn reflow_tag(color: TerminalColor) -> FormatTag {
    FormatTag {
        colors: StateColors {
            color,
            ..StateColors::default()
        },
        ..FormatTag::default()
    }
}

/// Write one shell-like line `i`: alternating default and coloured runs,
/// ~70 chars in total. Every 7th line (~15%) is extended past `REFLOW_WIDTH`
/// so it soft-wraps onto a continuation row.
fn write_reflow_line(buf: &mut Buffer, i: usize, tags: &[FormatTag; 4]) {
    let wraps = i.is_multiple_of(7);
    let total = if wraps { 130 + (i % 40) } else { 60 + (i % 21) };
    let words = format!("line {i:06} drwxr-xr-x fred users 4096 Oct 08 src/buffer/resize.rs ");
    let mut written = 0usize;
    let mut run = 0usize;
    while written < total {
        // Alternate default and coloured runs of 8..=19 chars.
        let run_len = (8 + (i + run * 5) % 12).min(total - written);
        let tag = if run.is_multiple_of(2) {
            &tags[0]
        } else {
            &tags[1 + (run / 2) % 3]
        };
        buf.set_format(tag.clone());
        let text: Vec<TChar> = words
            .bytes()
            .cycle()
            .skip(written)
            .take(run_len)
            .map(TChar::Ascii)
            .collect();
        buf.insert_text(&text);
        written += run_len;
        run += 1;
    }
    buf.set_format(tags[0].clone());
    buf.handle_cr();
    buf.handle_lf();
}

/// Build a `REFLOW_WIDTH` x `REFLOW_HEIGHT` buffer whose scrollback is full at
/// `limit` rows, in the given storage state.
fn build_reflow_buffer(limit: usize, storage: ReflowStorage) -> Buffer {
    let tags = [
        FormatTag::default(),
        reflow_tag(TerminalColor::Custom(220, 80, 80)),
        reflow_tag(TerminalColor::Custom(80, 200, 120)),
        reflow_tag(TerminalColor::Custom(90, 140, 230)),
    ];
    let mut buf = Buffer::new(REFLOW_WIDTH, REFLOW_HEIGHT).with_scrollback_limit(limit);
    // Logical lines, not rows: ~15% of lines take two rows, so this
    // overfills the row budget and the buffer settles at capacity.
    for i in 0..limit + REFLOW_HEIGHT {
        write_reflow_line(&mut buf, i, &tags);
    }
    match storage {
        ReflowStorage::Live => {}
        ReflowStorage::Compacted => {
            let _ = buf.compact_idle_scrollback(usize::MAX);
        }
        ReflowStorage::Compressed => {
            let _ = buf.compact_idle_scrollback(usize::MAX);
            let _ = buf.compress_idle_scrollback(usize::MAX);
        }
    }
    buf
}

/// Verify (once, outside timing) that a reflow buffer is at capacity and in
/// the storage state its label claims.
fn assert_reflow_buffer(limit: usize, storage: ReflowStorage, live_rows_bytes: usize) {
    let buf = build_reflow_buffer(limit, storage);
    let heap = buf.heap_bytes();
    assert_eq!(
        heap.total_rows,
        REFLOW_HEIGHT + limit,
        "reflow buffer must sit exactly at capacity"
    );
    match storage {
        ReflowStorage::Live => assert_eq!(heap.blocks_bytes, 0),
        ReflowStorage::Compacted => {
            assert_eq!(heap.blocks_bytes, 0, "compacted state must not compress");
            assert!(
                heap.rows_bytes < live_rows_bytes / 2,
                "compacted state must shrink row storage"
            );
        }
        ReflowStorage::Compressed => assert!(
            heap.blocks_bytes > 0,
            "compressed state must hold compressed blocks"
        ),
    }
}

fn run_reflow_group(
    group: &mut BenchmarkGroup<'_, WallTime>,
    limit: usize,
    changes: &[(&str, usize)],
) {
    let live_rows_bytes = build_reflow_buffer(limit, ReflowStorage::Live)
        .heap_bytes()
        .rows_bytes;
    for storage in ReflowStorage::ALL {
        assert_reflow_buffer(limit, storage, live_rows_bytes);
        for &(change, new_width) in changes {
            group.bench_function(BenchmarkId::new(storage.label(), change), |b| {
                b.iter_batched(
                    || build_reflow_buffer(limit, storage),
                    |mut buf| {
                        std::hint::black_box(buf.set_size(new_width, REFLOW_HEIGHT, 0));
                        buf
                    },
                    BatchSize::LargeInput,
                );
            });
        }
    }
}

fn bench_reflow_full_depth(c: &mut Criterion) {
    let mut group = c.benchmark_group("reflow_full_depth");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(12));
    run_reflow_group(&mut group, 10_000, &REFLOW_WIDTH_CHANGES);
    group.finish();
}

fn bench_reflow_full_depth_100k(c: &mut Criterion) {
    // Opt-in: see the section comment. Runs only when a filter names `100k`.
    let wanted = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .any(|f| f.contains("100k"));
    if !wanted {
        return;
    }
    let mut group = c.benchmark_group("reflow_full_depth_100k");
    group.sample_size(10);
    group.measurement_time(Duration::from_secs(20));
    run_reflow_group(&mut group, 100_000, &REFLOW_WIDTH_CHANGES[2..]);
    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: scrolls inside a partial DECSTBM region
// ---------------------------------------------------------------

/// Which screen a region benchmark runs on.
#[derive(Clone, Copy)]
enum RegionScreen {
    Primary,
    Alternate,
}

/// First and last 1-based rows of the benchmark region on an 80x24 screen
/// (0-based rows 2..=21).
const REGION_TOP: usize = 3;
const REGION_BOTTOM: usize = 22;
/// 0-based screen rows of the region's edges.
const REGION_TOP_ROW: usize = REGION_TOP - 1;
const REGION_BOTTOM_ROW: usize = REGION_BOTTOM - 1;
/// Operations per timed iteration: one iteration lands in the tens of
/// microseconds.
const REGION_OPS: usize = 100;

/// An 80x24 buffer with the region set, its rows filled with short lines, and
/// the cursor at the left margin of the region's bottom row. Built untimed.
fn region_buffer(screen: RegionScreen) -> Buffer {
    let mut buf = Buffer::new(80, 24);
    if matches!(screen, RegionScreen::Alternate) {
        buf.switch_to_alternate_cleared();
    }
    buf.set_scroll_region(REGION_TOP, REGION_BOTTOM);
    assert_eq!(buf.scroll_region(), (REGION_TOP_ROW, REGION_BOTTOM_ROW));
    let line = gen_ascii_tchars(20);
    buf.set_cursor_pos(Some(0), Some(REGION_TOP_ROW));
    for _ in REGION_TOP..=REGION_BOTTOM {
        buf.insert_text(&line);
        buf.handle_cr();
        buf.handle_lf();
    }
    buf.set_cursor_pos(Some(0), Some(REGION_BOTTOM_ROW));
    buf
}

/// Lines pushed into the scrollback before an unscroll benchmark: more than
/// `REGION_OPS`, so every unscroll restores a real line.
const UNSCROLL_HISTORY: usize = 200;

/// An 80x24 primary-screen buffer holding `UNSCROLL_HISTORY` lines of
/// scrollback, with the region set to the 1-based `region` rows when given
/// (the full screen otherwise). Built untimed.
fn unscroll_buffer(region: Option<(usize, usize)>) -> Buffer {
    let mut buf = Buffer::new(80, 24);
    let line = gen_ascii_tchars(20);
    for _ in 0..(UNSCROLL_HISTORY + 24) {
        buf.insert_text(&line);
        buf.handle_cr();
        buf.handle_lf();
    }
    if let Some((top, bottom)) = region {
        buf.set_scroll_region(top, bottom);
    }
    buf.set_cursor_pos(Some(0), Some(0));
    buf
}

/// The scrollback-saving SU and unscroll IDs of `bench_region_scroll`.
fn bench_saving_and_unscroll(group: &mut BenchmarkGroup<'_, WallTime>) {
    // SU under a status line: the region starts at the first row, so the
    // lines scrolled off the top are saved to the scrollback.
    group.bench_function("su_saving_region", |b| {
        b.iter_batched(
            || unscroll_buffer(Some((1, 23))),
            |mut buf| {
                for _ in 0..REGION_OPS {
                    buf.scroll_region_up_n(1);
                }
                buf
            },
            BatchSize::SmallInput,
        );
    });

    // Unscroll restores scrollback lines when the region starts at the first
    // row, and is plain SD when it starts lower.
    for (id, region) in [
        ("unscroll_full_screen", None),
        ("unscroll_top_anchored_region", Some((1, 23))),
        (
            "unscroll_lower_top_region",
            Some((REGION_TOP, REGION_BOTTOM)),
        ),
    ] {
        group.bench_function(id, |b| {
            b.iter_batched(
                || unscroll_buffer(region),
                |mut buf| {
                    for _ in 0..REGION_OPS {
                        buf.unscroll_n(1);
                    }
                    buf
                },
                BatchSize::SmallInput,
            );
        });
    }
}

/// Prompt marks the marked-scrollback line-feed IDs hold.
const MARKED_HISTORY: usize = 10_000;

/// An 80x24 primary-screen buffer whose scrollback holds `MARKED_HISTORY`
/// prompt marks, one per line, with the region set to the 1-based `region`
/// rows when given (the full screen otherwise) and the cursor on the region's
/// bottom row. Built untimed.
fn marked_scrollback_buffer(region: Option<(usize, usize)>) -> Buffer {
    let mut buf = Buffer::new(80, 24).with_scrollback_limit(MARKED_HISTORY * 2);
    let line = gen_ascii_tchars(20);
    for _ in 0..(MARKED_HISTORY + 24) {
        buf.mark_prompt_row();
        buf.insert_text(&line);
        buf.handle_cr();
        buf.handle_lf();
    }
    let bottom = match region {
        Some((top, bottom)) => {
            buf.set_scroll_region(top, bottom);
            bottom - 1
        }
        None => 23,
    };
    buf.set_cursor_pos(Some(0), Some(bottom));
    buf
}

/// Line feeds at the bottom of the scroll region with 10,000 prompt marks in
/// the scrollback. A region that starts on the first row takes the splice
/// path, which renumbers the rows below the region; the cost of that must not
/// depend on how many marks lie above it.
fn bench_marked_scrollback_lf(group: &mut BenchmarkGroup<'_, WallTime>) {
    for (id, region) in [
        ("lf_region_1_23_10k_marks", Some((1, 23))),
        ("lf_full_screen_10k_marks", None),
    ] {
        group.bench_function(id, |b| {
            b.iter_batched(
                || marked_scrollback_buffer(region),
                |mut buf| {
                    for _ in 0..REGION_OPS {
                        buf.handle_lf();
                    }
                    buf
                },
                BatchSize::SmallInput,
            );
        });
    }
}

fn bench_region_scroll(c: &mut Criterion) {
    // Scrolls that stay inside a partial region take the whole-row shift of
    // the region's rows (`scroll_slice_up` / `scroll_slice_down`), not the
    // full-screen push-a-row path `bench_lf_heavy` covers. Each ID does
    // `REGION_OPS` operations on an 80x24 screen with region rows 3..=22.
    // Every routine returns the buffer so it is dropped outside the timed
    // region.
    let line = gen_ascii_tchars(10);
    // 80 cells per wrapped row at the bottom margin: one scroll per row.
    let wrapped = gen_ascii_tchars(80 * REGION_OPS);

    let mut group = c.benchmark_group("bench_region_scroll");
    group.throughput(Throughput::Elements(REGION_OPS as u64));

    for (id, screen) in [
        ("lf_at_region_bottom", RegionScreen::Primary),
        ("alt_lf_at_region_bottom", RegionScreen::Alternate),
    ] {
        group.bench_function(id, |b| {
            b.iter_batched(
                || region_buffer(screen),
                |mut buf| {
                    for _ in 0..REGION_OPS {
                        buf.insert_text(&line);
                        buf.handle_cr();
                        buf.handle_lf();
                    }
                    buf
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.bench_function("wrap_at_region_bottom", |b| {
        b.iter_batched(
            || region_buffer(RegionScreen::Primary),
            |mut buf| {
                buf.insert_text(&wrapped);
                buf
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("su", |b| {
        b.iter_batched(
            || region_buffer(RegionScreen::Primary),
            |mut buf| {
                for _ in 0..REGION_OPS {
                    buf.scroll_region_up_n(1);
                }
                buf
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("sd", |b| {
        b.iter_batched(
            || region_buffer(RegionScreen::Primary),
            |mut buf| {
                for _ in 0..REGION_OPS {
                    buf.scroll_region_down_n(1);
                }
                buf
            },
            BatchSize::SmallInput,
        );
    });

    bench_saving_and_unscroll(&mut group);
    bench_marked_scrollback_lf(&mut group);

    // IL and DL at the region's top row move every row of the region.
    group.bench_function("il", |b| {
        b.iter_batched(
            || {
                let mut buf = region_buffer(RegionScreen::Primary);
                buf.set_cursor_pos(Some(0), Some(REGION_TOP_ROW));
                buf
            },
            |mut buf| {
                for _ in 0..REGION_OPS {
                    buf.insert_lines(1);
                }
                buf
            },
            BatchSize::SmallInput,
        );
    });

    group.bench_function("dl", |b| {
        b.iter_batched(
            || {
                let mut buf = region_buffer(RegionScreen::Primary);
                buf.set_cursor_pos(Some(0), Some(REGION_TOP_ROW));
                buf
            },
            |mut buf| {
                for _ in 0..REGION_OPS {
                    buf.delete_lines(1);
                }
                buf
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

/// A 300x120 buffer with every row full of text and left/right margins on
/// columns 11 to 290 (1-based), as a terminal on a tall window with `?69` set.
fn declrmm_scroll_buffer() -> Buffer {
    let mut buf = Buffer::new(300, 120);
    let line = gen_ascii_tchars(299);
    for _ in 0..120 {
        buf.insert_text(&line);
        buf.handle_cr();
        buf.handle_lf();
    }
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(11, 290);
    buf
}

/// Columns of text on each row of the partial-margin line-feed screen.
const LF_MARGIN_TEXT_COLS: usize = 299;

/// A 300x120 screen with text on every row and the 1-based left/right
/// `margins` set, with the cursor inside them on the bottom row. Each row
/// starts at a different letter of the alphabet from its neighbours, so a
/// shifted cell can be told from the one it replaced. Built untimed.
fn declrmm_lf_buffer(screen: RegionScreen, margins: (usize, usize)) -> Buffer {
    let mut buf = Buffer::new(300, 120);
    if matches!(screen, RegionScreen::Alternate) {
        buf.switch_to_alternate_cleared();
    }
    let text = gen_ascii_tchars(LF_MARGIN_TEXT_COLS + 26);
    buf.set_cursor_pos(Some(0), Some(0));
    for row in 0..120 {
        // No line feed after the last row: it would scroll a blank row in.
        if row > 0 {
            buf.handle_cr();
            buf.handle_lf();
        }
        buf.insert_text(&text[row % 26..][..LF_MARGIN_TEXT_COLS]);
    }
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(margins.0, margins.1);
    buf.set_cursor_pos(Some(20), Some(119));
    buf
}

/// Panics unless one line feed on the fixture scrolls the cells between the
/// margins and leaves the others alone. A line feed with the cursor outside
/// the margins does not scroll, and the benchmark would then time nothing.
fn assert_lf_scrolls_between_margins(screen: RegionScreen, margins: (usize, usize)) {
    let mut buf = declrmm_lf_buffer(screen, margins);
    let before: Vec<_> = buf
        .visible_rows(0)
        .iter()
        .map(|row| row.characters().clone())
        .collect();
    assert_eq!(before.len(), 120);
    assert!(before.iter().all(|row| row.len() == LF_MARGIN_TEXT_COLS));

    buf.handle_lf();

    let after = buf.visible_rows(0);
    assert_eq!(after.len(), 120);
    let (left, right) = (margins.0 - 1, margins.1 - 1);
    for (row, pair) in before.windows(2).enumerate() {
        let cells = after[row].characters();
        for col in 0..LF_MARGIN_TEXT_COLS {
            let source = usize::from((left..=right).contains(&col));
            assert_eq!(cells[col], pair[source][col], "row {row}, column {col}");
        }
    }
}

fn bench_region_scroll_declrmm(c: &mut Criterion) {
    // SU and SD with DECLRMM on shift cells inside the margin columns, not
    // whole rows, so their cost grows with the line count. One operation per
    // iteration: the largest count moves every row of a 120-row region.
    let mut group = c.benchmark_group("bench_region_scroll_declrmm");
    group.throughput(Throughput::Elements(1));

    for lines in [1_usize, 10, 120] {
        group.bench_function(format!("su_n{lines}"), |b| {
            b.iter_batched(
                declrmm_scroll_buffer,
                |mut buf| {
                    buf.scroll_region_up_n(lines);
                    buf
                },
                BatchSize::LargeInput,
            );
        });
        group.bench_function(format!("sd_n{lines}"), |b| {
            b.iter_batched(
                declrmm_scroll_buffer,
                |mut buf| {
                    buf.scroll_region_down_n(lines);
                    buf
                },
                BatchSize::LargeInput,
            );
        });
    }

    // A line feed at the bottom margin between partial margins is a one-line
    // scroll of the same cell-shifting kind, and programs issue it once per
    // line of output. `wide` margins leave 280 of 300 columns to shift and
    // `half` margins 150, on each screen.
    group.throughput(Throughput::Elements(REGION_OPS as u64));
    for (id, screen, margins) in [
        ("lf_wide", RegionScreen::Primary, (11, 290)),
        ("lf_half", RegionScreen::Primary, (1, 150)),
        ("alt_lf_wide", RegionScreen::Alternate, (11, 290)),
        ("alt_lf_half", RegionScreen::Alternate, (1, 150)),
    ] {
        group.bench_function(id, |b| {
            assert_lf_scrolls_between_margins(screen, margins);
            b.iter_batched(
                || declrmm_lf_buffer(screen, margins),
                |mut buf| {
                    for _ in 0..REGION_OPS {
                        buf.handle_lf();
                    }
                    buf
                },
                BatchSize::LargeInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: line edits over wide glyphs
// ---------------------------------------------------------------

/// Columns of the wide-glyph screen.
const WIDE_COLS: usize = 120;
/// Rows of the wide-glyph screen.
const WIDE_ROWS: usize = 40;
/// Odd column: the continuation cell of the wide glyph whose head is column 20.
const WIDE_ODD_COLUMN: usize = 21;

/// A 120x40 screen whose every row holds 60 wide glyphs (`中`), so every even
/// column is a head and every odd column a continuation. Built untimed.
fn wide_glyph_buffer() -> Buffer {
    let row: Vec<TChar> = TChar::from_str_lossy(&"中".repeat(60), &mut ClusterTable::new());
    let mut buf = Buffer::new(WIDE_COLS, WIDE_ROWS);
    for y in 0..WIDE_ROWS {
        buf.insert_text(&row);
        if y + 1 < WIDE_ROWS {
            buf.handle_cr();
            buf.handle_lf();
        }
    }
    buf
}

/// A line edit applied to the row under the cursor.
type WideRowOp = Box<dyn Fn(&mut Buffer)>;

/// Run `op` once on each screen row with the cursor at `column`.
fn apply_on_every_row(buf: &mut Buffer, column: usize, op: impl Fn(&mut Buffer)) {
    for y in 0..WIDE_ROWS {
        buf.set_cursor_pos(Some(column), Some(y));
        op(buf);
    }
}

// IDs: one per operation. Each times the operation once on each of the 40
// rows of a full 120x40 CJK screen, at an odd (continuation) column unless the
// ID says otherwise; the `su_`/`sd_` IDs time one whole-screen scroll between
// DECLRMM margins that split a wide glyph.
fn bench_wide_line_edits(c: &mut Criterion) {
    let over: Vec<TChar> = TChar::from_str_lossy("文文文文", &mut ClusterTable::new());

    let mut group = c.benchmark_group("bench_wide_line_edits");

    let per_row_ops: [(&str, usize, WideRowOp); 6] = [
        (
            "ich_on_continuation",
            WIDE_ODD_COLUMN,
            Box::new(|buf| buf.insert_spaces(3)),
        ),
        (
            "dch_on_continuation",
            WIDE_ODD_COLUMN,
            Box::new(|buf| buf.delete_chars(3)),
        ),
        (
            "ech_from_continuation",
            WIDE_ODD_COLUMN,
            Box::new(|buf| buf.erase_chars(5)),
        ),
        (
            "el0_from_continuation",
            WIDE_ODD_COLUMN,
            Box::new(Buffer::erase_line_to_end),
        ),
        (
            "el1_to_head",
            WIDE_ODD_COLUMN - 1,
            Box::new(Buffer::erase_line_to_beginning),
        ),
        (
            "text_over_offset",
            WIDE_ODD_COLUMN,
            Box::new(move |buf| buf.insert_text(&over)),
        ),
    ];

    for (id, column, op) in &per_row_ops {
        group.bench_function(*id, |b| {
            b.iter_batched(
                wide_glyph_buffer,
                |mut buf| {
                    apply_on_every_row(&mut buf, *column, op);
                    std::hint::black_box(buf)
                },
                BatchSize::LargeInput,
            );
        });
    }

    // Margins from column 2 to 119 (1-based) cut the glyphs at both edges.
    let margined = || {
        let mut buf = wide_glyph_buffer();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(2, WIDE_COLS - 1);
        buf
    };

    group.bench_function("su_margins_straddle", |b| {
        b.iter_batched(
            margined,
            |mut buf| {
                buf.scroll_region_up_n(1);
                std::hint::black_box(buf)
            },
            BatchSize::LargeInput,
        );
    });

    group.bench_function("sd_margins_straddle", |b| {
        b.iter_batched(
            margined,
            |mut buf| {
                buf.scroll_region_down_n(1);
                std::hint::black_box(buf)
            },
            BatchSize::LargeInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: EL 0 on rows that do not wrap, and on a wide glyph's gap, empty
// and holding old text
// ---------------------------------------------------------------

/// Columns of the EL 0 screens.
const EL_COLS: usize = 80;
/// Rows EL 0 is run on in each sample.
const EL_ROWS: usize = 24;
/// The column the text of the wrapped screens leaves a gap on each row.
const EL_GAP_COLUMN: usize = EL_COLS - 1;

/// An 80x24 screen of 24 short lines, so no row continues the one above it.
fn unwrapped_el_buffer() -> Buffer {
    let line = gen_ascii_tchars(60);
    let mut buf = Buffer::new(EL_COLS, EL_ROWS);
    for y in 0..EL_ROWS {
        buf.insert_text(&line);
        if y + 1 < EL_ROWS {
            buf.handle_cr();
            buf.handle_lf();
        }
    }
    assert!(
        buf.rows()
            .iter()
            .all(|row| row.join == RowJoin::NewLogicalLine)
    );
    buf
}

/// One logical line in which each of the first 24 rows ends one column short,
/// because the wide glyph that follows did not fit. The screen has one row
/// more than that, to hold the last of those glyphs.
fn wide_gap_el_buffer() -> Buffer {
    let text =
        "a".repeat(EL_GAP_COLUMN) + &format!("中{}", "a".repeat(EL_COLS - 3)).repeat(EL_ROWS);
    let mut buf = Buffer::new(EL_COLS, EL_ROWS + 1);
    buf.insert_text(&TChar::from_str_lossy(&text, &mut ClusterTable::new()));
    assert_wide_gaps(&buf, &TChar::Space);
    buf
}

/// The letter [`wide_gap_old_text_el_buffer`] leaves in each gap.
const EL_OLD_LETTER: TChar = TChar::Ascii(b'b');

/// [`wide_gap_el_buffer`] with a letter in each row's gap, as old text there
/// would be. Writing it ends no wrap.
fn wide_gap_old_text_el_buffer() -> Buffer {
    let mut buf = wide_gap_el_buffer();
    for y in 0..EL_ROWS {
        buf.set_cursor_pos(Some(EL_GAP_COLUMN), Some(y));
        buf.insert_text(&[EL_OLD_LETTER]);
    }
    assert_wide_gaps(&buf, &EL_OLD_LETTER);
    buf
}

/// Every row after the first continues the line, past a one-column gap holding
/// `gap`, onto a wide glyph.
fn assert_wide_gaps(buf: &Buffer, gap: &TChar) {
    assert_eq!(buf.rows().len(), EL_ROWS + 1);
    for pair in buf.rows().windows(2) {
        assert_eq!(pair[1].join, RowJoin::ContinueLogicalLine);
        assert_eq!(pair[0].resolve_cell(EL_GAP_COLUMN).tchar(), gap);
        assert!(pair[1].resolve_cell(0).is_head());
    }
}

/// Run EL 0 once on each of the first 24 rows with the cursor at `column`.
fn el0_on_every_row(buf: &mut Buffer, column: usize) {
    for y in 0..EL_ROWS {
        buf.set_cursor_pos(Some(column), Some(y));
        buf.erase_line_to_end();
    }
}

/// A benchmark id, the screen it runs on and the column EL 0 starts at.
type ElCase = (&'static str, fn() -> Buffer, usize);

fn bench_erase_line(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_erase_line");

    // No EL 0 may run here: a count of its instructions would include it,
    // whichever benchmark is selected. Every one of these erases starts past
    // column 0, and so keeps every wrap; the tests of the erase functions
    // check that.
    let cases: [ElCase; 3] = [
        ("el0_unwrapped_80x24", unwrapped_el_buffer, 40),
        ("el0_wide_gap_80x24", wide_gap_el_buffer, EL_GAP_COLUMN),
        (
            "el0_wide_gap_old_text_80x24",
            wide_gap_old_text_el_buffer,
            EL_GAP_COLUMN,
        ),
    ];
    for (id, build, column) in cases {
        group.bench_function(id, |b| {
            b.iter_batched(
                build,
                |mut buf| {
                    el0_on_every_row(&mut buf, column);
                    std::hint::black_box(buf)
                },
                BatchSize::LargeInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmark: rectangular attribute change (DECCARA) on an 80x24 screen
// ---------------------------------------------------------------

/// Characters per run of one colour in the mixed-tag screen.
const ATTRIBUTE_RUN_LEN: usize = 8;

/// An 80x24 buffer full of text. With `mixed_tags` the foreground colour
/// changes every `ATTRIBUTE_RUN_LEN` characters, so each row holds ten tags and
/// the change's memo (which reuses the previous result for an equal tag) is
/// not hit on every cell; otherwise the whole screen carries one tag.
fn build_attribute_screen(mixed_tags: bool) -> Buffer {
    let colors = [
        TerminalColor::Custom(255, 0, 0),
        TerminalColor::Custom(0, 255, 0),
        TerminalColor::Custom(0, 0, 255),
    ];
    let letters = lowercase_tchars();
    let mut buf = Buffer::new(80, 24);
    for i in 0..(80 * 24 / ATTRIBUTE_RUN_LEN) {
        if mixed_tags {
            buf.set_format(FormatTag {
                colors: StateColors::default().with_color(colors[i % colors.len()]),
                ..FormatTag::default()
            });
        }
        let run: Vec<TChar> = (0..ATTRIBUTE_RUN_LEN)
            .map(|j| letters[(i * ATTRIBUTE_RUN_LEN + j) % 26])
            .collect();
        buf.insert_text(&run);
    }
    buf
}

// IDs: rectangle_full_screen | rectangle_full_screen_mixed_tags |
// stream_full_screen | one_row. Each applies a background-colour change.
//
// The measured work is real on every iteration: `iter_batched` builds a fresh
// buffer in untimed setup, so the background is never already the target
// colour, and the buffer is returned so it is dropped outside the timed span.
fn bench_change_attributes(c: &mut Criterion) {
    let set_background = |tag: &mut FormatTag| {
        tag.colors.set_background_color(TerminalColor::Blue);
    };
    let full_screen = RectangleParams {
        top: Some(1),
        left: Some(1),
        bottom: Some(24),
        right: Some(80),
    };
    let one_row = RectangleParams {
        top: Some(12),
        left: Some(1),
        bottom: Some(12),
        right: Some(80),
    };

    let mut group = c.benchmark_group("bench_change_attributes");

    let cases = [
        (
            "rectangle_full_screen",
            full_screen,
            AttributeChangeExtent::Rectangle,
            false,
            80 * 24,
        ),
        (
            "rectangle_full_screen_mixed_tags",
            full_screen,
            AttributeChangeExtent::Rectangle,
            true,
            80 * 24,
        ),
        (
            "stream_full_screen",
            full_screen,
            AttributeChangeExtent::Stream,
            false,
            80 * 24,
        ),
        (
            "one_row",
            one_row,
            AttributeChangeExtent::Rectangle,
            false,
            80,
        ),
    ];

    for (name, area, extent, mixed_tags, cells) in cases {
        group.throughput(Throughput::Elements(cells));
        group.bench_function(name, |b| {
            b.iter_batched(
                || build_attribute_screen(mixed_tags),
                |mut buf| {
                    buf.change_attributes(area, extent, &set_background);
                    buf
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// Benchmarks: the cluster-table sweep.
//
// `reclaim_clusters` marks every id the rows and compressed blocks of both
// screens hold and frees the rest. It reads only: compact rows are walked
// through their stored characters and compressed blocks through the id list
// recorded when they were built. Each fixture is a 124x31 buffer holding
// 10,000 rows of scrollback, built once outside the timed region; every sweep
// frees nothing (the steady state), so repeated calls on one buffer measure
// the same work.
//
// - `sweep_plain/10000`: plain coloured scrollback, compacted and compressed
//   through the idle entry points.
// - `sweep_clusters/10000`: the same shape, but every row holds a cluster of
//   its own; about half the scrollback is compressed and the rest compacted.
// - `due_check`: `cluster_reclaim_due` on the cluster-heavy buffer, the
//   constant-time test the idle tick runs on every pass.
// ---------------------------------------------------------------
const RECLAIM_WIDTH: usize = 124;
const RECLAIM_HEIGHT: usize = 31;
const RECLAIM_SCROLLBACK: usize = 10_000;

/// What the scrollback rows of a sweep fixture hold.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReclaimRows {
    /// Plain text only.
    Plain,
    /// Plain text and a distinct long cluster on every row.
    WithClusters,
}

/// A buffer holding `RECLAIM_SCROLLBACK` rows of scrollback, whose rows hold
/// what `rows` says.
fn build_reclaim_buffer(rows: ReclaimRows) -> Buffer {
    let mut buf =
        Buffer::new(RECLAIM_WIDTH, RECLAIM_HEIGHT).with_scrollback_limit(RECLAIM_SCROLLBACK + 100);
    let red = FormatTag {
        colors: StateColors::default().with_color(TerminalColor::Red),
        ..FormatTag::default()
    };
    for i in 0..RECLAIM_SCROLLBACK + RECLAIM_HEIGHT {
        if i % 2 == 0 {
            buf.set_format(red.clone());
        } else {
            buf.set_format(FormatTag::default());
        }
        let mut line: Vec<TChar> = format!("scrollback line {i:06} of shell output")
            .bytes()
            .map(TChar::Ascii)
            .collect();
        if rows == ReclaimRows::WithClusters {
            let text = format!("{i:06}\u{0301}\u{0302}\u{0303}\u{0304}\u{0305}\u{0306}");
            line.push(TChar::from_cluster(&text, buf.clusters_mut()));
        }
        // A `TChar::NewLine` passed to `insert_text` is only a stored cell; the
        // row advances through the line-feed and carriage-return controls.
        buf.insert_text(&line);
        buf.handle_cr();
        buf.handle_lf();
    }
    buf.set_format(FormatTag::default());
    // Compact everything, then compress about half of it.
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let compressed = buf.compress_idle_scrollback(if rows == ReclaimRows::WithClusters {
        RECLAIM_SCROLLBACK / 2
    } else {
        usize::MAX
    });

    let scrollback = buf.heap_bytes().scrollback_lines;
    assert!(
        (RECLAIM_SCROLLBACK..=RECLAIM_SCROLLBACK + RECLAIM_HEIGHT).contains(&scrollback),
        "setup: about {RECLAIM_SCROLLBACK} scrollback rows, got {scrollback}"
    );
    match rows {
        ReclaimRows::Plain => assert!(
            compressed >= RECLAIM_SCROLLBACK,
            "setup: a plain buffer is compressed throughout, got {compressed} rows"
        ),
        ReclaimRows::WithClusters => {
            assert_eq!(
                compressed,
                RECLAIM_SCROLLBACK / 2,
                "setup: half the cluster scrollback is compressed"
            );
            assert!(
                scrollback - compressed >= RECLAIM_SCROLLBACK / 2,
                "setup: the other half stays compact"
            );
        }
    }
    buf
}

fn bench_cluster_reclaim(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_cluster_reclaim");

    let mut plain = build_reclaim_buffer(ReclaimRows::Plain);
    let plain_outcome = plain.reclaim_clusters(&[]);
    assert_eq!(
        plain_outcome.freed, 0,
        "setup: a plain buffer frees nothing"
    );
    group.bench_function(BenchmarkId::new("sweep_plain", RECLAIM_SCROLLBACK), |b| {
        b.iter(|| std::hint::black_box(plain.reclaim_clusters(&[])));
    });

    let mut clusters = build_reclaim_buffer(ReclaimRows::WithClusters);
    let held = clusters.clusters().len();
    assert!(held >= RECLAIM_SCROLLBACK, "setup: a cluster on every row");
    let first = clusters.reclaim_clusters(&[]);
    assert_eq!(first.freed, 0, "setup: every cluster is held by a row");
    group.bench_function(
        BenchmarkId::new("sweep_clusters", RECLAIM_SCROLLBACK),
        |b| {
            b.iter(|| std::hint::black_box(clusters.reclaim_clusters(&[])));
        },
    );

    group.bench_function("due_check", |b| {
        b.iter(|| std::hint::black_box(clusters.cluster_reclaim_due()));
    });

    group.finish();
}

// ---------------------------------------------------------------
// Criterion bootstrap
// ---------------------------------------------------------------
criterion_group!(
    name = benches;
    config = configure();
    targets =
        bench_insert_large_line,
        bench_insert_chunks,
        bench_resize,
        bench_softwrap_heavy,
        bench_visible_flatten,
        bench_scrollback_flatten,
        bench_extract_text,
        bench_flatten_url_heavy,
        bench_flatten_wrapped_url_heavy,
        bench_flatten_url_hostile,
        bench_insert_with_color_changes,
        bench_cursor_ops,
        bench_move_cursor_relative,
        bench_lf_heavy,
        bench_region_scroll,
        bench_region_scroll_declrmm,
        bench_wide_line_edits,
        bench_erase_line,
        bench_lf_flatten_at_capacity,
        bench_lf_batch_then_flatten_at_capacity,
        bench_erase_display,
        bench_scrollback_render,
        bench_alternate_screen_switch,
        bench_erase_display_full,
        bench_lf_heavy_bce,
        bench_erase_display_bce,
        bench_change_attributes,
        bench_erase_display_to_scrollback,
        bench_command_block_record,
        bench_image_store_insert_at_quota,
        bench_image_store_teardown,
        bench_compressed_block_round_trip,
        bench_scroll_into_compressed_region,
        bench_idle_compaction_tick,
        bench_idle_compression_tick,
        bench_lf_eviction_at_capacity,
        bench_lf_eviction_scaling,
        bench_lf_eviction_long_run,
        bench_reflow_full_depth,
        bench_reflow_full_depth_100k,
        bench_cluster_reclaim,
);

criterion_main!(benches);
