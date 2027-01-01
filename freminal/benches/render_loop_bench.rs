// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! GUI render-loop benchmarks.
//!
//! These benchmarks measure the cost of feeding PTY data through the terminal
//! emulator and rendering a frame via `FreminalTerminalWidget::show()`.
//!
//! Three workloads are covered:
//!
//! 1. `feed_data_incremental` — feed N lines of plain text in 80-byte chunks,
//!    simulating a scrolling shell session.
//! 2. `feed_data_ansi_heavy` — feed a payload dense with SGR colour changes and
//!    CUP cursor positioning, simulating a TUI application (e.g. htop, lazygit).
//! 3. `feed_data_bursty` — alternating small and large PTY chunks, simulating
//!    bursty network / shell output.
//!
//! Each variant measures **only the data-feed path** — the `show()` call is
//! deliberately excluded because it requires a GPU context that is unavailable
//! in CI headless environments.  A separate `render_full_egui` benchmark is
//! included but is gated so it only runs when an egui `Context` can be
//! constructed without panicking.

// Benchmark harness, not production code: unwrap/expect on setup is acceptable.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use criterion::measurement::WallTime;
use criterion::{
    BatchSize, BenchmarkGroup, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main,
};
use freminal::gui::atlas::GlyphAtlas;
use freminal::gui::colors::cursor_f;
use freminal::gui::font_manager::{FontManager, GlyphStyle};
use freminal::gui::ligature_shaping::LigatureShaping;
use freminal::gui::renderer::{
    BackgroundFrame, CursorBlinkPhase, CursorDrawParams, ExtraCursorDraw, ExtraCursorTextColor,
    ExtraCursorTextOverrides, ExtraCursorTextRun, FgRenderOptions, PaneDamageRect, PaneFrameDamage,
    build_background_instances, build_foreground_instances,
    vertex::{ListedBackgrounds, build_background_instances_listed},
};
use freminal::gui::shaping::{ShapingCache, VisibleContent, VisibleRowKeys};
use freminal::gui::terminal::cursor_appearance::CursorAppearance;
use freminal::gui::terminal::damage_bench::{
    BenchLayout, CursorQuadPx, DamageGeometryPx, aggregate, bounded_frame, cursor_only_frame,
};
use freminal::gui::terminal::dirty_bench::{BenchImage, DirtyFrame, DirtyFrameScenario};
use freminal::gui::window_bench::{
    ChromeVerdict, DrainFixture, DrainWindow, PlainRect, PointerPx, ProgramStatusFloodFixture,
    RecordingPassFixture, WindowFixture, WindowShape,
};
use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::cluster_table::{ClusterTable, ClusterTableView};
use freminal_common::buffer_states::cursor::StateColors;
use freminal_common::buffer_states::fonts::{FontDecorationFlags, FontDecorations, UnderlineStyle};
use freminal_common::buffer_states::format_tag::FormatTag;
use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::text_attributes::TextAttributes;
use freminal_common::colors::{
    CellRelativeColor, ColorPalette, ColorSetting, DynamicColorOverrides, ResolvedColors,
    TerminalColor, TransparentBackgroundColor, TransparentBackgroundColors, TransparentColorIndex,
    TransparentOpacity, UnitOpacity,
};
use freminal_common::config::Config;
use freminal_common::cursor::CursorVisualStyle;
use freminal_common::themes::CATPPUCCIN_MOCHA;
use freminal_notify::PlainSink;
use freminal_terminal_emulator::LineWidth;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::SelectionShape;
use freminal_terminal_emulator::recording::parse_recording;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::WindowId;
use std::sync::Arc;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------
// Shared resolved colours
// ---------------------------------------------------------------
/// Resolved terminal-content colours for the bench theme, with no OSC 4 /
/// dynamic overrides. Built once per bench function, outside the timed loop.
fn mocha_colors() -> ResolvedColors {
    ResolvedColors::resolve(
        &CATPPUCCIN_MOCHA,
        &ColorPalette::default(),
        &DynamicColorOverrides::default(),
    )
}

// ---------------------------------------------------------------
// Criterion configuration
// ---------------------------------------------------------------
fn configure() -> Criterion {
    Criterion::default()
        .sample_size(10)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2))
        .with_plots()
}

// ---------------------------------------------------------------
// Payload builders
// ---------------------------------------------------------------

/// Plain-text payload: `num_lines` lines, each ~50 bytes, no ANSI sequences.
fn plain_text_payload(num_lines: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(num_lines * 52);
    for i in 0..num_lines {
        let line = format!("Benchmark output line {i:>6}: lorem ipsum dolor sit\n");
        out.extend_from_slice(line.as_bytes());
    }
    out
}

/// ANSI-heavy payload: every 8 characters gets a new SGR RGB colour + a CUP
/// repositioning every line, simulating a dense TUI application.
fn ansi_heavy_payload(num_lines: usize, width: usize) -> Vec<u8> {
    let colors: &[(u8, u8, u8)] = &[
        (255, 0, 0),
        (0, 255, 0),
        (0, 0, 255),
        (255, 255, 0),
        (0, 255, 255),
        (255, 0, 255),
        (128, 0, 128),
        (0, 128, 0),
    ];
    let mut out = Vec::new();
    for row in 1..=num_lines {
        // CUP to start of row
        out.extend_from_slice(format!("\x1b[{row};1H").as_bytes());
        let mut col = 0;
        let mut seg = 0usize;
        while col < width {
            let (r, g, b) = colors[seg % colors.len()];
            out.extend_from_slice(format!("\x1b[38;2;{r};{g};{b}m").as_bytes());
            for _ in 0..8.min(width - col) {
                out.push(b'a' + u8::try_from(col % 26).unwrap());
                col += 1;
            }
            seg += 1;
        }
        // Reset colours at end of line
        out.extend_from_slice(b"\x1b[0m");
    }
    out
}

/// Indexed-colour screen payload: every row is positioned with CUP and filled
/// with 8-character segments, each preceded by `ESC[38;5;Nm ESC[48;5;Mm`.
/// N cycles 0..=255 with stride 1, M with stride 7 (coprime with 256, so out
/// of phase with N).  Equivalent to `sgr_indexed_payload` in
/// `buffer_benches.rs`, shaped as a full screen.
fn indexed_screen_payload(num_lines: usize, width: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut seg = 0usize;
    for row in 1..=num_lines {
        out.extend_from_slice(format!("\x1b[{row};1H").as_bytes());
        let mut col = 0;
        while col < width {
            let n = seg % 256;
            let m = (seg * 7) % 256;
            out.extend_from_slice(format!("\x1b[38;5;{n}m\x1b[48;5;{m}m").as_bytes());
            for _ in 0..8.min(width - col) {
                out.push(b'a' + u8::try_from(col % 26).unwrap());
                col += 1;
            }
            seg += 1;
        }
        out.extend_from_slice(b"\x1b[0m");
    }
    out
}

/// Bursty payload: 10 small chunks (≤ 64 bytes) followed by one large chunk
/// (~4 096 bytes), repeated `rounds` times.  Returns a `Vec<Vec<u8>>`.
fn bursty_payload(rounds: usize) -> Vec<Vec<u8>> {
    let large_chunk = plain_text_payload(80); // ~4 160 bytes
    let mut chunks = Vec::with_capacity(rounds * 11);
    for r in 0..rounds {
        for i in 0u8..10 {
            let len = ((r + i as usize) % 60) + 4;
            let small: Vec<u8> = (0..len)
                .map(|j| b'a' + u8::try_from((r + usize::from(i) + j) % 26).unwrap())
                .collect();
            chunks.push(small);
        }
        chunks.push(large_chunk.clone());
    }
    chunks
}

/// The non-ASCII text families the snapshot benchmark exercises alongside the
/// ASCII and SGR payloads. Every grapheme cluster in every family is at most
/// 16 UTF-8 bytes (the longest grapheme `TChar` accepts); a longer cluster would
/// make the handler drop the whole chunk and the workload would measure
/// nothing. `non_ascii_screen_payload` checks that.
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

    /// The fixed text a payload repeats: lines of ASCII spaces and `\n`
    /// between non-ASCII words.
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

/// About a screen's worth (~4 KB) of `kind`'s seed, repeated as many whole
/// times as fit, with CR LF line ends so each line starts at column 0 and the
/// visible window fills the way a real program's output does.
fn non_ascii_screen_payload(kind: NonAsciiCorpus) -> Vec<u8> {
    let seed = kind.seed();
    let text = seed.repeat((4096 / seed.len()).max(1));
    text.replace('\n', "\r\n").into_bytes()
}

// ---------------------------------------------------------------
// Helper: make a fresh DummyIo terminal
// ---------------------------------------------------------------
fn make_terminal() -> TerminalEmulator {
    TerminalEmulator::dummy_for_bench()
}

// ---------------------------------------------------------------
// bench_feed_data_incremental
// ---------------------------------------------------------------
fn bench_feed_data_incremental(c: &mut Criterion) {
    let num_lines: &[usize] = &[100, 1_000];

    let mut group = c.benchmark_group("render_terminal_text");

    for &lines in num_lines {
        let payload = plain_text_payload(lines);
        let chunk_size = 80;
        let chunks: Vec<Vec<u8>> = payload.chunks(chunk_size).map(<[u8]>::to_vec).collect();
        let total_bytes = payload.len();

        group.throughput(Throughput::Bytes(total_bytes as u64));

        group.bench_function(
            BenchmarkId::new("feed_data_incremental", format!("{lines}_lines")),
            |b| {
                b.iter_batched(
                    make_terminal,
                    |mut terminal| {
                        for chunk in &chunks {
                            terminal.internal.handle_incoming_data(chunk);
                        }
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_feed_data_ansi_heavy
// ---------------------------------------------------------------
fn bench_feed_data_ansi_heavy(c: &mut Criterion) {
    let num_lines: &[usize] = &[24, 240];

    let mut group = c.benchmark_group("render_terminal_text_ansi_heavy");

    for &lines in num_lines {
        let payload = ansi_heavy_payload(lines, 80);
        let total_bytes = payload.len() as u64;

        group.throughput(Throughput::Bytes(total_bytes));

        group.bench_function(
            BenchmarkId::new("feed_data_ansi_heavy", format!("{lines}_lines")),
            |b| {
                b.iter_batched(
                    make_terminal,
                    |mut terminal| {
                        terminal.internal.handle_incoming_data(&payload);
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_feed_data_bursty
// ---------------------------------------------------------------
fn bench_feed_data_bursty(c: &mut Criterion) {
    let chunks = bursty_payload(5); // 5 rounds × 11 chunks
    let total_bytes: u64 = chunks.iter().map(|c| c.len() as u64).sum();

    let mut group = c.benchmark_group("render_terminal_text_bursty");
    group.throughput(Throughput::Bytes(total_bytes));

    group.bench_function("feed_data_bursty_5_rounds", |b| {
        b.iter_batched(
            make_terminal,
            |mut terminal| {
                for chunk in &chunks {
                    terminal.internal.handle_incoming_data(chunk);
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_build_snapshot_after_feed
// ---------------------------------------------------------------
fn bench_build_snapshot_after_feed(c: &mut Criterion) {
    // Pre-populate with a full 80×24 screen then measure the snapshot cost.
    let payload = ansi_heavy_payload(24, 80);

    let mut group = c.benchmark_group("render_terminal_text_snapshot");
    group.throughput(Throughput::Elements((80 * 24) as u64));

    group.bench_function("build_snapshot_after_ansi_feed", |b| {
        b.iter_batched(
            || {
                let mut terminal = make_terminal();
                terminal.internal.handle_incoming_data(&payload);
                terminal
            },
            |mut terminal| {
                std::hint::black_box(terminal.build_snapshot());
            },
            BatchSize::SmallInput,
        );
    });

    // Non-ASCII workloads: the same fill-then-snapshot over each corpus. Each
    // payload is checked once, outside timing, to leave multi-byte cells in
    // the visible window.
    for kind in NonAsciiCorpus::ALL {
        let screen = non_ascii_screen_payload(kind);
        {
            let mut terminal = make_terminal();
            terminal.internal.handle_incoming_data(&screen);
            let snapshot = terminal.build_snapshot();
            assert!(
                snapshot
                    .visible_chars
                    .iter()
                    .any(|t| matches!(t, TChar::Utf8(..))),
                "non-ASCII payload must produce multi-byte cells in the snapshot"
            );
        }

        group.bench_function(format!("build_snapshot_after_feed_{}", kind.label()), |b| {
            b.iter_batched(
                || {
                    let mut terminal = make_terminal();
                    terminal.internal.handle_incoming_data(&screen);
                    terminal
                },
                |mut terminal| {
                    std::hint::black_box(terminal.build_snapshot());
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_arcswap_roundtrip
// ---------------------------------------------------------------
fn bench_arcswap_roundtrip(c: &mut Criterion) {
    use arc_swap::ArcSwap;

    // Build a realistic snapshot to store/load.
    let mut terminal = make_terminal();
    let payload = ansi_heavy_payload(24, 80);
    terminal.internal.handle_incoming_data(&payload);
    let snap = terminal.build_snapshot();
    let arc_swap: Arc<ArcSwap<TerminalSnapshot>> =
        Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty()));

    let mut group = c.benchmark_group("render_terminal_text_arcswap");

    // Measure store + load (the hot path that runs every PTY batch).
    group.bench_function("store_and_load", |b| {
        let snap_arc = Arc::new(snap.clone());
        b.iter(|| {
            arc_swap.store(Arc::clone(&snap_arc));
            std::hint::black_box(arc_swap.load());
        });
    });

    // Measure load-only (the GUI poll path).
    group.bench_function("load_only", |b| {
        arc_swap.store(Arc::new(snap.clone()));
        b.iter(|| {
            std::hint::black_box(arc_swap.load());
        });
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_shaping_ligatures
// ---------------------------------------------------------------

/// How many lines `chars` splits into at its `NewLine` separators.
fn line_count(chars: &[TChar]) -> usize {
    chars.iter().filter(|c| matches!(c, TChar::NewLine)).count() + 1
}

/// Content epochs for `lines` lines, as the buffer stamps them: distinct
/// across generations, so a line that changed between two generations has a
/// different epoch and a line that did not keeps the one it had.
fn row_epochs(lines: usize, generation: u64) -> Vec<u64> {
    let lines = u64::try_from(lines).unwrap();
    let first = generation * lines + 1;
    (first..first + lines).collect()
}

/// The column span of each entry of an ASCII-and-`NewLine` payload, as the
/// snapshot's `visible_widths` carries it: one column per character, none for
/// the row separator.
fn ascii_widths(chars: &[freminal_common::buffer_states::tchar::TChar]) -> Vec<u8> {
    chars
        .iter()
        .map(|c| {
            u8::from(!matches!(
                c,
                freminal_common::buffer_states::tchar::TChar::NewLine
            ))
        })
        .collect()
}

/// One cell's `TChar`.
fn cell_tchar(cell: &str) -> TChar {
    TChar::from_cluster(cell, &mut ClusterTable::new())
}

/// The column span of each entry, as the snapshot's `visible_widths` carries
/// it: the cell's natural width, none for the row separator.
fn natural_cell_widths(chars: &[TChar]) -> Vec<u8> {
    chars
        .iter()
        .map(|c| match c {
            TChar::NewLine => 0,
            other => u8::try_from(other.natural_width().columns()).unwrap(),
        })
        .collect()
}

/// The cells of the cluster-bearing shaping workload, one entry per cell: base
/// letters with combining marks, Indic and Thai vowel signs, a Hebrew point and
/// ZWJ sequences. Every cell is at most 14 UTF-8 bytes, so it is stored inline
/// on both sides of a before/after comparison.
const CLUSTER_CELL_POOL: [&str; 10] = [
    "e\u{301}",
    "a\u{308}\u{304}",
    "n\u{303}",
    "\u{915}\u{93F}",
    "\u{928}\u{94D}",
    "\u{E01}\u{E34}",
    "\u{E17}\u{E35}\u{E48}",
    "\u{5E9}\u{5BC}",
    "\u{1F468}\u{200D}\u{1F4BB}",
    "\u{1F469}\u{200D}\u{1F680}",
];

/// The text of one row of the cluster-bearing workload: a cluster cell from
/// [`CLUSTER_CELL_POOL`] alternating with an ASCII letter, 40 cells per row.
fn cluster_row_cells(line: usize) -> Vec<String> {
    (0..40)
        .map(|k| {
            if k % 2 == 0 {
                CLUSTER_CELL_POOL[(k / 2 + line) % CLUSTER_CELL_POOL.len()].to_owned()
            } else {
                char::from(b'a' + u8::try_from((k + line) % 26).unwrap()).to_string()
            }
        })
        .collect()
}

/// Lines of mixed cluster-bearing and ASCII cells, `height` rows separated by
/// `NewLine`, with one format tag covering them all.
fn cluster_heavy_visible_chars(height: usize) -> (Vec<TChar>, Vec<FormatTag>) {
    let mut chars = Vec::new();
    for line in 0..height {
        if line > 0 {
            chars.push(TChar::NewLine);
        }
        chars.extend(cluster_row_cells(line).iter().map(|c| cell_tchar(c)));
    }
    let tags = vec![FormatTag {
        start: 0,
        end: chars.len(),
        ..FormatTag::default()
    }];
    (chars, tags)
}

/// Build a ligature-heavy payload: lines containing `->`, `=>`, `!=`, `==`,
/// `<=`, `>=`, `::`, `//`, `&&`, `||` interspersed with regular text.
fn ligature_heavy_visible_chars(
    width: usize,
    height: usize,
) -> (
    Vec<freminal_common::buffer_states::tchar::TChar>,
    Vec<freminal_common::buffer_states::format_tag::FormatTag>,
) {
    use freminal_common::buffer_states::format_tag::FormatTag;
    use freminal_common::buffer_states::tchar::TChar;

    let ligature_sequences = ["->", "=>", "!=", "==", "<=", ">=", "::", "//", "&&", "||"];
    let mut chars = Vec::with_capacity(width * height + height);
    let mut col = 0;
    let mut line = 0;

    while line < height {
        if col + 4 <= width {
            // Insert "a" + ligature_seq + "b" pattern
            let seq = ligature_sequences[(col / 4 + line) % ligature_sequences.len()];
            chars.push(TChar::Ascii(b'a'));
            for b in seq.bytes() {
                chars.push(TChar::Ascii(b));
            }
            chars.push(TChar::Ascii(b'b'));
            col += 2 + seq.len();
        } else {
            // Fill remaining with ASCII
            while col < width {
                chars.push(TChar::Ascii(b'x'));
                col += 1;
            }
        }

        if col >= width {
            chars.push(TChar::NewLine);
            col = 0;
            line += 1;
        }
    }

    let tags = vec![FormatTag {
        start: 0,
        end: chars.len(),
        ..FormatTag::default()
    }];

    (chars, tags)
}

/// One screen shaped once, then shaped again unchanged on every iteration:
/// every line is a cache hit.
///
/// With `line_epochs` every line carries its buffer row's content epoch, as the
/// render loop gives it, and a hit is found by its key. With `None` no line has
/// a key, so every hit is found by hashing the line's characters.
fn bench_shape_unchanged_redraw(
    group: &mut BenchmarkGroup<'_, WallTime>,
    name: &str,
    (chars, widths, tags): (&[TChar], &[u8], &[FormatTag]),
    width: usize,
    line_epochs: Option<&[u64]>,
) {
    let keys = line_epochs.map_or(VisibleRowKeys::none(), |e| {
        VisibleRowKeys::new(RowNumber::ZERO, e)
    });
    group.bench_function(name, |b| {
        // The real constructor, system-font scan included, on purpose: benches
        // stay on the production construction path (the scan is outside the
        // timed span).
        let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
        let mut cache = ShapingCache::new();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        // Prime the cache.
        let _ = cache.shape_visible(
            &VisibleContent {
                chars,
                widths,
                tags,
                clusters: &ClusterTableView::default(),
                term_width: width,
                line_widths: &[],
                row_keys: keys,
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );

        b.iter(|| {
            std::hint::black_box(cache.shape_visible(
                &VisibleContent {
                    chars,
                    widths,
                    tags,
                    clusters: &ClusterTableView::default(),
                    term_width: width,
                    line_widths: &[],
                    row_keys: keys,
                },
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
            ));
        });
        // The row measures the lookup it names, not a silent fallback.
        assert_eq!(
            cache.stats().keyed_hits > 0,
            line_epochs.is_some(),
            "{name}: keyed hits do not match the keys given"
        );
    });
}

/// Partial-dirty path: prime the cache, then change a
/// single visible row's content each sample and re-shape. `ShapingCache` is
/// per-row content-hashed, so only the one changed row re-shapes (harfrust)
/// while every other row is an `Arc::clone` hit. This isolates the shaping
/// stage's genuinely-incremental behaviour — in contrast to the downstream
/// vertex builders (`build_bg_instances`/`build_fg_instances`), which are
/// NOT per-row incremental and rebuild all instances regardless (see
/// `instanced_bg`/`instanced_fg`). Comparing this against
/// `shape_visible_cache_hit` (0 changed) and the cold shape (all changed)
/// quantifies the per-row shaping win that the deferred vertex-incremental
/// work would need to preserve end-to-end.
fn bench_shape_partial_dirty(group: &mut BenchmarkGroup<'_, WallTime>) {
    let width = 200usize;
    let height = 50usize;
    let (base_chars, base_tags) = ligature_heavy_visible_chars(width, height);
    // The edited variant only replaces a character in place, so the base
    // spans stay parallel to it.
    let base_widths = ascii_widths(&base_chars);
    let base_epochs = row_epochs(line_count(&base_chars), 0);
    group.bench_function("shape_visible_partial_dirty_200x50", |b| {
        // `iter_batched_ref` (not `iter_batched`): the routine takes the
        // primed `FontManager`/`ShapingCache` by `&mut`, so their teardown
        // (freeing the cached `harfrust::Font` and compiled `ShapePlan`)
        // happens OUTSIDE the timed region. In production the
        // `FontManager` lives for the whole session and is never dropped
        // per frame, so timing its `Drop` here would measure a cost that
        // never occurs in the real render loop. See `shape_visible_persistent_fm_cache`
        // for the faithful cross-frame model where the manager persists.
        b.iter_batched_ref(
            || {
                let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
                let mut cache = ShapingCache::new();
                #[allow(clippy::cast_precision_loss)]
                let cell_w = fm.cell_width() as f32;
                // Prime the cache with the base content.
                let _ = cache.shape_visible(
                    &VisibleContent {
                        chars: &base_chars,
                        widths: &base_widths,
                        tags: &base_tags,
                        clusters: &ClusterTableView::default(),
                        term_width: width,
                        line_widths: &[],
                        row_keys: VisibleRowKeys::new(RowNumber::ZERO, &base_epochs),
                    },
                    &mut fm,
                    cell_w,
                    LigatureShaping::Disabled,
                );
                // Produce a variant with exactly one row changed. Rows are
                // NewLine-delimited; flip one character on the ~middle row.
                let mut edited = base_chars.clone();
                let newline_positions: Vec<usize> = edited
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| {
                        matches!(c, freminal_common::buffer_states::tchar::TChar::NewLine)
                    })
                    .map(|(i, _)| i)
                    .collect();
                // First char of the middle row (after the preceding newline).
                let mid = newline_positions.len() / 2;
                let target = if mid == 0 {
                    0
                } else {
                    newline_positions[mid - 1] + 1
                };
                if let Some(slot) = edited.get_mut(target) {
                    *slot = freminal_common::buffer_states::tchar::TChar::Ascii(b'Q');
                }
                // The buffer gives the edited row a fresh epoch and leaves
                // every other row's alone.
                let mut edited_epochs = base_epochs.clone();
                if let Some(slot) = edited_epochs.get_mut(mid) {
                    *slot = u64::try_from(base_epochs.len()).unwrap() + 1;
                }
                (fm, cache, cell_w, edited, edited_epochs)
            },
            |(fm, cache, cell_w, edited, edited_epochs)| {
                std::hint::black_box(cache.shape_visible(
                    &VisibleContent {
                        chars: edited,
                        widths: &base_widths,
                        tags: &base_tags,
                        clusters: &ClusterTableView::default(),
                        term_width: width,
                        line_widths: &[],
                        row_keys: VisibleRowKeys::new(RowNumber::ZERO, edited_epochs),
                    },
                    fm,
                    *cell_w,
                    LigatureShaping::Disabled,
                ));
            },
            BatchSize::SmallInput,
        );
    });
}

fn bench_shaping_ligatures(c: &mut Criterion) {
    let width = 80;
    let height = 50;
    let (chars, tags) = ligature_heavy_visible_chars(width, height);
    let widths = ascii_widths(&chars);
    let total_chars = (width * height) as u64;

    let mut group = c.benchmark_group("shaping_ligatures");
    // Rows that build a `FontManager` per iteration use `iter_batched_ref`, so
    // dropping it (thousands of frees) stays outside the timed span.
    group.throughput(Throughput::Elements(total_chars));

    for (ligatures, label) in [
        (LigatureShaping::Disabled, "ligatures_off"),
        (LigatureShaping::Enabled, "ligatures_on"),
    ] {
        group.bench_function(BenchmarkId::new("shape_visible", label), |b| {
            b.iter_batched_ref(
                || {
                    let fm = FontManager::new(&Config::default(), 1.0).unwrap();
                    let cache = ShapingCache::new();
                    (fm, cache)
                },
                |(fm, cache)| {
                    #[allow(clippy::cast_precision_loss)]
                    let cell_w = fm.cell_width() as f32;
                    std::hint::black_box(cache.shape_visible(
                        &VisibleContent {
                            chars: &chars,
                            widths: &widths,
                            tags: &tags,
                            clusters: &ClusterTableView::default(),
                            term_width: width,
                            line_widths: &[],
                            row_keys: VisibleRowKeys::none(),
                        },
                        fm,
                        cell_w,
                        ligatures,
                    ));
                },
                BatchSize::SmallInput,
            );
        });
    }

    // Also benchmark cache hit path (second call with same data). The keyed
    // row is the render loop's: every line carries its buffer row's content
    // epoch. The hash-only row gives no line a key, so every hit is found by
    // hashing the line's characters.
    let epochs = row_epochs(line_count(&chars), 0);
    let screen = (chars.as_slice(), widths.as_slice(), tags.as_slice());
    bench_shape_unchanged_redraw(
        &mut group,
        "shape_visible_cache_hit",
        screen,
        width,
        Some(&epochs),
    );
    bench_shape_unchanged_redraw(
        &mut group,
        "shape_visible_cache_hit_hash_only",
        screen,
        width,
        None,
    );

    bench_shape_partial_dirty(&mut group);

    // Cluster-bearing lines: marks, Indic and Thai vowel signs, ZWJ
    // sequences, mixed with ASCII. A cold shape, like the `shape_visible` rows
    // above, with the fallback faces already loaded (see the setup closure).
    let (cluster_chars, cluster_tags) = cluster_heavy_visible_chars(height);
    let cluster_widths = natural_cell_widths(&cluster_chars);
    group.bench_function("shape_visible_clusters", |b| {
        b.iter_batched_ref(
            || {
                let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
                // Resolve every code point of the workload once, here, so the
                // system fallback faces (found lazily, by scanning the font
                // database) are loaded before the clock starts. What stays
                // inside the timed span is shaping into a cold `ShapingCache`;
                // the font-discovery scan, which dwarfs it and varies with the
                // disk cache, does not.
                for cell in CLUSTER_CELL_POOL {
                    for ch in cell.chars() {
                        fm.resolve_glyph(ch, GlyphStyle::new(false, false));
                    }
                }
                let cache = ShapingCache::new();
                (fm, cache)
            },
            |(fm, cache)| {
                let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
                std::hint::black_box(cache.shape_visible(
                    &VisibleContent {
                        chars: &cluster_chars,
                        widths: &cluster_widths,
                        tags: &cluster_tags,
                        clusters: &ClusterTableView::default(),
                        term_width: width,
                        line_widths: &[],
                        row_keys: VisibleRowKeys::none(),
                    },
                    fm,
                    cell_w,
                    LigatureShaping::Disabled,
                ));
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_shaping_crossframe — persistent FontManager/ShapingCache across
// many differing "frames" (btop-like full-screen TUI redraw)
// ---------------------------------------------------------------

/// Rotating character pool used to mutate rows across synthetic frames
/// without needing a numeric-to-`u8` cast.
const CROSSFRAME_ROTATING_CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";

/// Build `num_frames` distinct content frames derived from
/// [`ligature_heavy_visible_chars`] at `width`x`height`. Each frame mutates
/// the first character of roughly half its rows with a rotating letter, so
/// that most rows differ from the previous frame — modelling a full-screen
/// TUI redraw (e.g. btop) rather than the single-row change already covered
/// by `shape_visible_partial_dirty_200x50`.
fn crossframe_shaping_frames(
    width: usize,
    height: usize,
    num_frames: usize,
) -> Vec<(
    Vec<freminal_common::buffer_states::tchar::TChar>,
    Vec<freminal_common::buffer_states::format_tag::FormatTag>,
)> {
    use freminal_common::buffer_states::tchar::TChar;

    let (base_chars, base_tags) = ligature_heavy_visible_chars(width, height);
    let newline_positions: Vec<usize> = base_chars
        .iter()
        .enumerate()
        .filter(|(_, c)| matches!(c, TChar::NewLine))
        .map(|(i, _)| i)
        .collect();

    let mut frames = Vec::with_capacity(num_frames);
    for frame_idx in 0..num_frames {
        let mut frame_chars = base_chars.clone();
        let mut row_start = 0usize;
        for (row_idx, &nl_pos) in newline_positions.iter().enumerate() {
            // Mutate roughly half the rows each frame so most rows are
            // cache misses, but not every row (a uniform full rebuild would
            // be indistinguishable from a cold shape of the whole screen).
            if (row_idx + frame_idx) % 2 == 0 {
                let ch = CROSSFRAME_ROTATING_CHARS
                    [(frame_idx + row_idx) % CROSSFRAME_ROTATING_CHARS.len()];
                if let Some(slot) = frame_chars.get_mut(row_start) {
                    *slot = TChar::Ascii(ch);
                }
            }
            row_start = nl_pos + 1;
        }
        frames.push((frame_chars, base_tags.clone()));
    }
    frames
}

/// Cost of shaping a screen scrolled by one line each frame.
///
/// `ShapingCache` is keyed by **line index**,
/// so every line lands in a different slot and the whole cache misses,
/// even though all but one line is byte-identical to a line shaped on
/// the previous frame. This is the measured case for the
/// content-addressed run-level cache.
///
/// Expect this to cost about the same as a cold full-screen shape, and
/// roughly the reciprocal of `shape_visible_identical_redraw`. That gap
/// is the prize.
fn bench_shape_scroll_by_one_line(
    group: &mut BenchmarkGroup<'_, WallTime>,
    width: usize,
    height: usize,
) {
    let (tall_chars, tags) = ligature_heavy_visible_chars(width, height + 32);
    let lines: Vec<Vec<TChar>> = tall_chars
        .split(|c| matches!(c, TChar::NewLine))
        .map(<[TChar]>::to_vec)
        .collect();
    let windows: Vec<Vec<TChar>> = (0..32)
        .map(|top| {
            let mut out = Vec::new();
            for (i, line) in lines.iter().skip(top).take(height).enumerate() {
                if i > 0 {
                    out.push(TChar::NewLine);
                }
                out.extend_from_slice(line);
            }
            out
        })
        .collect();

    let window_widths: Vec<Vec<u8>> = windows.iter().map(|w| ascii_widths(w)).collect();
    // Scrolling moves every row to another position, so the buffer stamps each
    // position of each window afresh: no line of one window shares a key with
    // the line of the previous window it replaces.
    let window_epochs: Vec<Vec<u64>> = windows
        .iter()
        .enumerate()
        .map(|(top, w)| row_epochs(line_count(w), u64::try_from(top).unwrap()))
        .collect();

    group.bench_function("shape_visible_scroll_by_one_line", |b| {
        let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
        let mut cache = ShapingCache::new();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let mut idx = 0usize;

        b.iter(|| {
            let w = &windows[idx % windows.len()];
            let w_widths = &window_widths[idx % windows.len()];
            let w_epochs = &window_epochs[idx % windows.len()];
            let first_row = RowNumber::new(u64::try_from(idx % windows.len()).unwrap());
            idx += 1;
            std::hint::black_box(cache.shape_visible(
                &VisibleContent {
                    chars: w,
                    widths: w_widths,
                    tags: &tags,
                    clusters: &ClusterTableView::default(),
                    term_width: width,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::new(first_row, w_epochs),
                },
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
            ));
        });
    });
}

/// Measures cross-frame text-shaping cost when the `FontManager` and
/// `ShapingCache` are reused across "frames" (like the real render loop,
/// which keeps one of each for the whole session) but the visible content
/// changes on many rows every frame. This models a full-screen TUI like
/// btop that rewrites most cells every frame.
///
/// Because the `FontManager` persists across frames, this benchmark exercises
/// the cross-frame shaper/`ShapePlan` cache: the cached
/// `harfrust::Font` and compiled `ShapePlan` are reused across every
/// frame, so a changed row re-shapes via the cached plan without rebuilding
/// the font or recompiling the plan. It is the faithful cross-frame
/// model of the production render loop, in contrast to
/// `shape_visible_partial_dirty_200x50` (which rebuilds the manager per
/// iteration) — see that bench's note.
fn bench_shaping_crossframe(c: &mut Criterion) {
    let width = 200usize;
    let height = 50usize;
    let total_chars = (width * height) as u64;
    let num_frames = 30usize;

    let frames = crossframe_shaping_frames(width, height, num_frames);
    // Every frame mutates characters in place, so the spans never change.
    let frame_widths = frames
        .first()
        .map(|(chars, _)| ascii_widths(chars))
        .unwrap_or_default();

    // Every frame changes every row (see `crossframe_shaping_frames`), so each
    // frame's rows carry epochs no earlier frame had.
    let frame_epochs: Vec<Vec<u64>> = (0..num_frames)
        .map(|frame| row_epochs(line_count(&frames[frame].0), u64::try_from(frame).unwrap()))
        .collect();

    let mut group = c.benchmark_group("shaping_crossframe");
    group.throughput(Throughput::Elements(total_chars));

    group.bench_function("shape_visible_persistent_fm_cache", |b| {
        let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
        let mut cache = ShapingCache::new();
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
        let mut idx = 0usize;

        b.iter(|| {
            let (frame_chars, frame_tags) = &frames[idx % frames.len()];
            let epochs = &frame_epochs[idx % frames.len()];
            idx += 1;
            std::hint::black_box(cache.shape_visible(
                &VisibleContent {
                    chars: frame_chars,
                    widths: &frame_widths,
                    tags: frame_tags,
                    clusters: &ClusterTableView::default(),
                    term_width: width,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::new(RowNumber::ZERO, epochs),
                },
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
            ));
        });
    });

    // ── Redundant-redraw workloads ──────────────────────────────────
    //
    // The bench above models a TUI whose content genuinely *changes* on
    // half its rows. The two below model the workloads the damage model
    // exists for, neither of which was covered.

    // (1) A full-screen redraw of IDENTICAL content — the full-screen TUI
    // idiom of rewriting unchanged bytes every tick, which is the workload
    // the damage model is built for. Against
    // `shape_visible_persistent_fm_cache` (half the rows changed) this is
    // the floor: every line is an `Arc` refcount bump.
    //
    // Finding, pinned by
    // `gui::shaping::shaping_cache_hit_rate::identical_full_screen_redraw_is_a_total_hit`:
    // shaping already handles this perfectly at a 100% hit rate. So shaping
    // is NOT where that workload's cost lives, and a run-level cache would not
    // be justified by it.
    {
        let (chars, tags) = ligature_heavy_visible_chars(width, height);
        let widths = ascii_widths(&chars);
        // Keyed as the render loop keys it, and with no keys for comparison.
        let epochs = row_epochs(line_count(&chars), 0);
        let screen = (chars.as_slice(), widths.as_slice(), tags.as_slice());
        bench_shape_unchanged_redraw(
            &mut group,
            "shape_visible_identical_redraw",
            screen,
            width,
            Some(&epochs),
        );
        bench_shape_unchanged_redraw(
            &mut group,
            "shape_visible_identical_redraw_hash_only",
            screen,
            width,
            None,
        );
    }

    bench_shape_scroll_by_one_line(&mut group, width, height);

    group.finish();
}

// ---------------------------------------------------------------
// bench_shaping_full_redraw — fixture for a screen on which every row
// changed between frames
// ---------------------------------------------------------------

/// One frame: the flat characters, their column spans, the format tags and
/// the per-row content epochs.
type FullRedrawFrame = (Vec<TChar>, Vec<u8>, Vec<FormatTag>, Vec<u64>);

/// Whether the `ShapingCache` is emptied before each shape.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FullRedrawCacheState {
    Warm,
    Cold,
}

const FULL_REDRAW_NUM_FRAMES: usize = 30;
const FULL_REDRAW_ROW_LABELS: [&str; 8] = ["cpu", "mem", "net", "dsk", "swp", "tmp", "prc", "ld "];
const FULL_REDRAW_PALETTE: [TerminalColor; 12] = [
    TerminalColor::Default,
    TerminalColor::Red,
    TerminalColor::Green,
    TerminalColor::Yellow,
    TerminalColor::Blue,
    TerminalColor::Magenta,
    TerminalColor::Cyan,
    TerminalColor::BrightBlack,
    TerminalColor::BrightGreen,
    TerminalColor::BrightYellow,
    TerminalColor::PaletteIndex(39),
    TerminalColor::Custom(255, 135, 0),
];

/// A digit that differs between consecutive frames and between rows.
fn full_redraw_digit(frame: usize, line: usize, k: usize) -> String {
    char::from(b'0' + u8::try_from((frame * 7 + line * 13 + k * 3) % 10).unwrap()).to_string()
}

/// A braille cell (U+2800–U+28FF) that differs between consecutive frames.
fn full_redraw_braille(frame: usize, line: usize, k: usize) -> String {
    let dots = u32::try_from((frame * 37 + line * 11 + k * 5) % 256).unwrap();
    char::from_u32(0x2800 + dots).unwrap().to_string()
}

/// The cells of one row, each with its column span; they total `width`.
fn full_redraw_row_cells(
    width: usize,
    height: usize,
    line: usize,
    frame: usize,
) -> Vec<(String, usize)> {
    let one = |s: &str| (s.to_owned(), 1usize);
    let (left, right) = if line == 0 {
        ("┌", "┐")
    } else if line + 1 == height {
        ("└", "┘")
    } else if line % 8 == 7 {
        ("├", "┤")
    } else {
        ("│", "│")
    };
    let bordered = left != "│";
    let mut cells = vec![one(left)];
    if bordered {
        cells.push(one("─"));
    }
    cells.push(one(" "));
    cells.extend(
        FULL_REDRAW_ROW_LABELS[line % FULL_REDRAW_ROW_LABELS.len()]
            .chars()
            .map(|ch| {
                let mut buf = [0u8; 4];
                one(ch.encode_utf8(&mut buf))
            }),
    );
    cells.push(one(" "));
    let digits = if bordered { 3 } else { 4 };
    cells.extend((0..digits).map(|k| (full_redraw_digit(frame, line, k), 1)));
    if !bordered {
        cells.push(one("%"));
        cells.push(one(" "));
        cells.push(one("°"));
        cells.push(one("µ"));
        cells.push(one(" "));
        if line.is_multiple_of(5) {
            cells.push(("日".to_owned(), 2));
            cells.push(("本".to_owned(), 2));
            cells.push(one(" "));
        }
    }
    let used: usize = cells.iter().map(|(_, span)| span).sum();
    let fill = width - 1 - used;
    if bordered {
        cells.extend((0..fill).map(|_| one("─")));
    } else {
        cells.extend((0..fill).map(|k| (full_redraw_braille(frame, line, k), 1)));
    }
    cells.push(one(right));
    cells
}

/// One frame of `width`x`height`: rows separated by `NewLine`, a width per
/// entry as the snapshot carries it, tags contiguous and sorted by start,
/// and epochs that differ from the previous frame's.
fn full_redraw_build_frame(width: usize, height: usize, frame: usize) -> FullRedrawFrame {
    let mut chars = Vec::new();
    for line in 0..height {
        if line > 0 {
            chars.push(TChar::NewLine);
        }
        let cells = full_redraw_row_cells(width, height, line, frame);
        let total: usize = cells.iter().map(|(_, span)| span).sum();
        assert_eq!(total, width, "row {line} of frame {frame} is not full");
        chars.extend(cells.iter().map(|(cell, _)| cell_tchar(cell)));
    }
    let widths = natural_cell_widths(&chars);
    let mut tags = Vec::new();
    let (mut start, mut k) = (0usize, 0usize);
    while start < chars.len() {
        let end = (start + 3 + k % 4).min(chars.len());
        tags.push(FormatTag {
            start,
            end,
            colors: StateColors {
                color: FULL_REDRAW_PALETTE[(k * 5 + frame) % FULL_REDRAW_PALETTE.len()],
                ..StateColors::default()
            },
            ..FormatTag::default()
        });
        start = end;
        k += 1;
    }
    let epochs = row_epochs(line_count(&chars), u64::try_from(frame).unwrap());
    (chars, widths, tags, epochs)
}

/// One row: shape every frame in turn on a persistent fixture, asserting a
/// miss for every line of every shape. `FullRedrawCacheState::Cold` empties the
/// `ShapingCache` before each shape.
fn full_redraw_run_case(
    group: &mut BenchmarkGroup<'_, WallTime>,
    (grid, mode): (&str, &str),
    frames: &[FullRedrawFrame],
    width: usize,
    ligatures: LigatureShaping,
    cache_state: FullRedrawCacheState,
) {
    let name = format!("{grid}/{mode}");
    let lines = u64::try_from(line_count(&frames[0].0)).unwrap();
    group.bench_function(BenchmarkId::new(grid, mode), |b| {
        let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
        let mut cache = ShapingCache::new();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let shape = |cache: &mut ShapingCache, fm: &mut FontManager, frame: &FullRedrawFrame| {
            let (chars, widths, tags, epochs) = frame;
            std::hint::black_box(cache.shape_visible(
                &VisibleContent {
                    chars,
                    widths,
                    tags,
                    clusters: &ClusterTableView::default(),
                    term_width: width,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::new(RowNumber::ZERO, epochs),
                },
                fm,
                cell_w,
                ligatures,
            ));
        };
        // Shape every frame once: this loads any fallback face the content
        // needs and fills the cache before anything is timed.
        for frame in frames {
            shape(&mut cache, &mut fm, frame);
        }
        let mut idx = 0usize;

        b.iter(|| {
            let frame = &frames[idx % frames.len()];
            idx += 1;
            if cache_state == FullRedrawCacheState::Cold {
                cache.clear();
            }
            let before = cache.stats().misses;
            shape(&mut cache, &mut fm, frame);
            assert_eq!(
                cache.stats().misses - before,
                lines,
                "{name}: not every line was a miss"
            );
        });
    });
}

/// Cost of shaping a screen on which every row changed, with the
/// `FontManager` and `ShapingCache` persisting across frames.
///
/// The content models a btop-like full-screen TUI: box-drawing borders and
/// separators, labelled rows of digits, braille graph cells, a few non-ASCII
/// symbols and, on every fifth row, two width-2 cells. A palette of twelve
/// colours changes every three to six cells, so every row is several runs.
/// A cycle of 30 frames changes the digits and graph cells of every row, so
/// each row of each frame is a line-cache miss: the work measured is the whole
/// screen being segmented and shaped. The epochs repeat every 30-frame cycle,
/// but each frame's epochs differ from the previous frame's, and the
/// per-iteration miss guard below proves every line misses.
///
/// Each iteration asserts that exactly one miss per row was counted, so the
/// row measures the full re-shape it names rather than a silent cache hit.
/// The `ligatures_on_cold` row clears the `ShapingCache` before every shape,
/// so the line and run caches contribute nothing and the font manager's
/// cached faces and shape plans are the only state carried over.
fn bench_shaping_full_redraw(c: &mut Criterion) {
    let mut group = c.benchmark_group("shaping_full_redraw");
    for (width, height) in [(124usize, 31usize), (200, 50)] {
        let frames: Vec<FullRedrawFrame> = (0..FULL_REDRAW_NUM_FRAMES)
            .map(|frame| full_redraw_build_frame(width, height, frame))
            .collect();
        group.throughput(Throughput::Elements(u64::try_from(width * height).unwrap()));
        let grid = format!("w{width}x{height}");
        for (mode, ligatures) in [
            ("ligatures_on", LigatureShaping::Enabled),
            ("ligatures_off", LigatureShaping::Disabled),
        ] {
            full_redraw_run_case(
                &mut group,
                (&grid, mode),
                &frames,
                width,
                ligatures,
                FullRedrawCacheState::Warm,
            );
        }
        if width == 124 {
            full_redraw_run_case(
                &mut group,
                (&grid, "ligatures_on_cold"),
                &frames,
                width,
                LigatureShaping::Enabled,
                FullRedrawCacheState::Cold,
            );
        }
    }
    group.finish();
}

// ---------------------------------------------------------------
// Helper: build shaped lines for a given terminal size
// ---------------------------------------------------------------

/// Build shaped lines from an ANSI-heavy payload at the given terminal size.
///
/// Returns `(shaped_lines, font_manager)` — the `FontManager` is needed by the
/// foreground instance builder.
fn build_shaped_lines_for_size(
    width: usize,
    height: usize,
) -> (
    Vec<std::sync::Arc<freminal::gui::shaping::ShapedLine>>,
    FontManager,
) {
    let (chars, tags) = ligature_heavy_visible_chars(width, height);
    let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
    let mut cache = ShapingCache::new();
    #[allow(clippy::cast_precision_loss)]
    let cell_w = fm.cell_width() as f32;
    let lines = cache.shape_visible(
        &VisibleContent {
            chars: &chars,
            widths: &ascii_widths(&chars),
            tags: &tags,
            clusters: &ClusterTableView::default(),
            term_width: width,
            line_widths: &[],
            row_keys: VisibleRowKeys::none(),
        },
        &mut fm,
        cell_w,
        LigatureShaping::Disabled,
    );
    (lines, fm)
}

#[derive(Clone, Copy)]
enum BackgroundCorpus {
    AllDefault,
    Sparse,
    Dense,
}

impl BackgroundCorpus {
    const fn label(self) -> &'static str {
        match self {
            Self::AllDefault => "all_default",
            Self::Sparse => "sparse_10_percent",
            Self::Dense => "dense_100_percent",
        }
    }
}

fn build_shaped_lines_for_background_corpus(
    width: usize,
    height: usize,
    corpus: BackgroundCorpus,
) -> (
    Vec<std::sync::Arc<freminal::gui::shaping::ShapedLine>>,
    FontManager,
) {
    let (chars, _) = ligature_heavy_visible_chars(width, height);
    let mut tags = Vec::new();
    let mut range_start = 0;
    let mut current_background = TerminalColor::DefaultBackground;
    let mut cell_index = 0;

    for (char_index, character) in chars.iter().enumerate() {
        let background = if matches!(character, TChar::NewLine) {
            current_background
        } else {
            let background = match corpus {
                BackgroundCorpus::Sparse if cell_index % 10 == 0 => TerminalColor::Blue,
                BackgroundCorpus::AllDefault | BackgroundCorpus::Sparse => {
                    TerminalColor::DefaultBackground
                }
                BackgroundCorpus::Dense => TerminalColor::Blue,
            };
            cell_index += 1;
            background
        };

        if background != current_background {
            if range_start < char_index {
                tags.push(FormatTag {
                    start: range_start,
                    end: char_index,
                    colors: StateColors::default().with_background_color(current_background),
                    ..FormatTag::default()
                });
            }
            range_start = char_index;
            current_background = background;
        }
    }
    tags.push(FormatTag {
        start: range_start,
        end: chars.len(),
        colors: StateColors::default().with_background_color(current_background),
        ..FormatTag::default()
    });

    let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
    let mut cache = ShapingCache::new();
    #[allow(clippy::cast_precision_loss)]
    let cell_w = fm.cell_width() as f32;
    let lines = cache.shape_visible(
        &VisibleContent {
            chars: &chars,
            widths: &ascii_widths(&chars),
            tags: &tags,
            clusters: &ClusterTableView::default(),
            term_width: width,
            line_widths: &[],
            row_keys: VisibleRowKeys::none(),
        },
        &mut fm,
        cell_w,
        LigatureShaping::Disabled,
    );
    (lines, fm)
}

/// Decoration state for one cell of the decorated corpus.
#[derive(Clone, Copy, PartialEq, Eq)]
struct DecoratedCell {
    foreground: TerminalColor,
    decorations: FontDecorationFlags,
}

/// Cells per decoration segment in the decorated corpus. The foreground colour
/// changes at every segment boundary, so one decoration spans several runs.
const DECORATED_SEGMENT_COLS: usize = 5;

/// Decoration for the cell at `col` of `line` in the decorated corpus: every
/// underline style, strikethrough and an undecorated stretch cycle across each
/// line, and the foreground colour changes every segment so shaping splits
/// the text into many runs.
const fn decorated_cell(line: usize, col: usize) -> DecoratedCell {
    let segment = col / DECORATED_SEGMENT_COLS;
    let foreground = match segment % 3 {
        0 => TerminalColor::Red,
        1 => TerminalColor::Green,
        _ => TerminalColor::Blue,
    };
    let mut decorations = FontDecorationFlags::empty();
    match (segment / 2 + line) % 7 {
        0 => decorations.set_underline_style(UnderlineStyle::Single),
        1 => decorations.set_underline_style(UnderlineStyle::Double),
        2 => decorations.set_underline_style(UnderlineStyle::Curly),
        3 => decorations.set_underline_style(UnderlineStyle::Dotted),
        4 => decorations.set_underline_style(UnderlineStyle::Dashed),
        5 => decorations.insert(FontDecorations::Strikethrough),
        _ => {}
    }
    DecoratedCell {
        foreground,
        decorations,
    }
}

/// Build shaped lines whose text carries every underline style plus
/// strikethrough, with foreground colour changes splitting the decorated runs.
///
/// `line_widths` is the per-line DEC line width handed to the shaping cache
/// (`&[]` for all-normal lines). A `DoubleHeightBottom` line takes the same
/// decorations as the `DoubleHeightTop` line above it, as a real DECDHL pair
/// does.
fn build_shaped_lines_for_decorated_size(
    width: usize,
    height: usize,
    line_widths: &[LineWidth],
) -> (
    Vec<std::sync::Arc<freminal::gui::shaping::ShapedLine>>,
    FontManager,
) {
    let (chars, _) = ligature_heavy_visible_chars(width, height);
    let mut tags = Vec::new();
    let mut range_start = 0;
    let mut current = decorated_cell(0, 0);
    let mut line = 0;
    let mut col = 0;

    let tag_for = |start: usize, end: usize, cell: DecoratedCell| FormatTag {
        start,
        end,
        colors: StateColors::default().with_color(cell.foreground),
        attributes: {
            let mut attributes = TextAttributes::default();
            attributes.set_decorations(cell.decorations);
            attributes
        },
        ..FormatTag::default()
    };

    for (char_index, character) in chars.iter().enumerate() {
        if matches!(character, TChar::NewLine) {
            line += 1;
            col = 0;
            continue;
        }
        let decoration_line = match line_widths.get(line) {
            Some(LineWidth::DoubleHeightBottom) => line.saturating_sub(1),
            _ => line,
        };
        let cell = decorated_cell(decoration_line, col);
        col += 1;
        if cell != current {
            if range_start < char_index {
                tags.push(tag_for(range_start, char_index, current));
            }
            range_start = char_index;
            current = cell;
        }
    }
    tags.push(tag_for(range_start, chars.len(), current));

    let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
    let mut cache = ShapingCache::new();
    #[allow(clippy::cast_precision_loss)]
    let cell_w = fm.cell_width() as f32;
    let lines = cache.shape_visible(
        &VisibleContent {
            chars: &chars,
            widths: &ascii_widths(&chars),
            tags: &tags,
            clusters: &ClusterTableView::default(),
            term_width: width,
            line_widths,
            row_keys: VisibleRowKeys::none(),
        },
        &mut fm,
        cell_w,
        LigatureShaping::Disabled,
    );
    (lines, fm)
}

/// Build shaped lines from a real emulator snapshot produced by feeding the
/// indexed-colour screen payload (`ESC[38;5;Nm` / `ESC[48;5;Mm` runs).
///
/// Unlike `build_shaped_lines_for_size`, the tags come from the parser and
/// handler, so they carry whatever colour representation the emulator emits
/// for indexed colours.
fn build_shaped_lines_for_indexed_size(
    width: usize,
    height: usize,
) -> (
    Vec<std::sync::Arc<freminal::gui::shaping::ShapedLine>>,
    FontManager,
) {
    let mut terminal = make_terminal();
    terminal.internal.set_win_size(width, height, 8, 16);
    terminal
        .internal
        .handle_incoming_data(&indexed_screen_payload(height, width));
    let snap = terminal.build_snapshot();

    let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
    let mut cache = ShapingCache::new();
    #[allow(clippy::cast_precision_loss)]
    let cell_w = fm.cell_width() as f32;
    let lines = cache.shape_visible(
        &VisibleContent {
            chars: &snap.visible_chars,
            widths: &snap.visible_widths,
            tags: &snap.visible_tags,
            clusters: &snap.clusters,
            term_width: width,
            line_widths: &[],
            row_keys: VisibleRowKeys::none(),
        },
        &mut fm,
        cell_w,
        LigatureShaping::Disabled,
    );
    (lines, fm)
}

// ---------------------------------------------------------------
// bench_bg_instances — instanced background buffer builder
// ---------------------------------------------------------------
fn bench_bg_instances(c: &mut Criterion) {
    let colors = mocha_colors();
    let sizes: &[(usize, usize)] = &[(80, 24), (200, 50)];

    let mut group = c.benchmark_group("instanced_bg");

    for &(width, height) in sizes {
        let (lines, fm) = build_shaped_lines_for_size(width, height);
        let total_cells = (width * height) as u64;

        group.throughput(Throughput::Elements(total_cells));

        let cell_width = fm.cell_width();
        let cell_height = fm.cell_height();
        let ascent = fm.ascent();
        let underline_offset = fm.underline_offset();
        let strikeout_offset = fm.strikeout_offset();
        let stroke_size = fm.stroke_size();

        let cursor = CursorDrawParams {
            appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            col: 0.0,
            row: 0.0,
            color: cursor_f(&CATPPUCCIN_MOCHA, ColorSetting::Default),
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        };

        group.bench_function(
            BenchmarkId::new("build_bg_instances", format!("{width}x{height}")),
            |b| {
                let build = |instances: &mut Vec<f32>, deco: &mut Vec<f32>| {
                    build_background_instances(
                        &BackgroundFrame {
                            shaped_lines: &lines,
                            cell_width,
                            cell_height,
                            ascent,
                            underline_offset,
                            strikeout_offset,
                            stroke_size,
                            cursor: &cursor,
                            selection: None,
                            selection_shape: SelectionShape::Linear,
                            selected_blocks: &[],
                            match_highlights: &[],
                            command_block_hover_rows: None,
                            term_width_cols: 0,
                            colors: &colors,
                            screen_inversion: ScreenInversion::Normal,
                        },
                        instances,
                        deco,
                    )
                };
                let mut instances = Vec::new();
                let mut deco = Vec::new();
                // One untimed build grows both buffers to their steady-state
                // capacity, as the renderer's reused per-frame buffers are.
                // Without it the first timed iteration pays the growth
                // reallocations, whose cost depends on the allocator's heap
                // state rather than on the code under test.
                let _ = build(&mut instances, &mut deco);
                b.iter(|| {
                    let _cursor_range = build(&mut instances, &mut deco);
                    std::hint::black_box(instances.len());
                    std::hint::black_box(deco.len());
                });
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_bg_instances_full_extras: the cursor builder with every cell of
// the grid an extra cursor, against `instanced_bg`'s single cursor.
// ---------------------------------------------------------------
fn bench_bg_instances_full_extras(c: &mut Criterion) {
    let colors = mocha_colors();
    let mut group = c.benchmark_group("instanced_bg_extras");
    for &(width, height) in &[(80usize, 24usize), (200, 50)] {
        let (lines, fm) = build_shaped_lines_for_size(width, height);
        let cell_width = fm.cell_width();
        let cell_height = fm.cell_height();
        let ascent = fm.ascent();
        let underline_offset = fm.underline_offset();
        let strikeout_offset = fm.strikeout_offset();
        let stroke_size = fm.stroke_size();
        let cursor = CursorDrawParams {
            appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            col: 0.0,
            row: 0.0,
            color: cursor_f(&CATPPUCCIN_MOCHA, ColorSetting::Default),
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        };
        // Every cell of the grid an extra cursor, one run per row.
        let full_extras = CursorDrawParams {
            extras: (0..height)
                .map(|row| ExtraCursorDraw {
                    appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
                    row: f32::from(u16::try_from(row).unwrap_or(0)),
                    col: 0.0,
                    cells: width,
                    color: cursor_f(&CATPPUCCIN_MOCHA, ColorSetting::Default),
                    x_scale: 1.0,
                    blink_on: CursorBlinkPhase::On,
                })
                .collect(),
            ..cursor
        };
        group.bench_function(
            BenchmarkId::new(
                "build_bg_instances_full_extras",
                format!("{width}x{height}"),
            ),
            |b| {
                let mut instances = Vec::new();
                let mut deco = Vec::new();
                b.iter(|| {
                    let _range = build_background_instances(
                        &BackgroundFrame {
                            shaped_lines: &lines,
                            cell_width,
                            cell_height,
                            ascent,
                            underline_offset,
                            strikeout_offset,
                            stroke_size,
                            cursor: &full_extras,
                            selection: None,
                            selection_shape: SelectionShape::Linear,
                            selected_blocks: &[],
                            match_highlights: &[],
                            command_block_hover_rows: None,
                            term_width_cols: 0,
                            colors: &colors,
                            screen_inversion: ScreenInversion::Normal,
                        },
                        &mut instances,
                        &mut deco,
                    );
                    std::hint::black_box(deco.len());
                });
            },
        );
    }
    group.finish();
}

// ---------------------------------------------------------------
// bench_bg_instances_decorated — same builder as `instanced_bg`, fed by a
// corpus dense in underline styles and strikethrough (baseline).
// ---------------------------------------------------------------
fn bench_bg_instances_decorated(c: &mut Criterion) {
    bench_bg_instances_decorated_group(c, "instanced_bg_decorated", LineWidthPattern::Normal);
}

// ---------------------------------------------------------------
// bench_bg_instances_decorated_dhl — the decorated corpus with every row
// pair set to DECDHL top/bottom, so the decorations are laid out in the
// doubled box and clipped to each half (`clip_quads_to_rows`).
// ---------------------------------------------------------------
fn bench_bg_instances_decorated_dhl(c: &mut Criterion) {
    bench_bg_instances_decorated_group(
        c,
        "instanced_bg_decorated_dhl",
        LineWidthPattern::DoubleHeightPairs,
    );
}

/// Per-line DEC line widths of a decorated corpus.
#[derive(Clone, Copy)]
enum LineWidthPattern {
    Normal,
    DoubleHeightPairs,
}

impl LineWidthPattern {
    fn line_widths(self, height: usize) -> Vec<LineWidth> {
        match self {
            Self::Normal => Vec::new(),
            Self::DoubleHeightPairs => (0..height)
                .map(|line| {
                    if line % 2 == 0 {
                        LineWidth::DoubleHeightTop
                    } else {
                        LineWidth::DoubleHeightBottom
                    }
                })
                .collect(),
        }
    }
}

fn bench_bg_instances_decorated_group(
    c: &mut Criterion,
    group_name: &str,
    pattern: LineWidthPattern,
) {
    let colors = mocha_colors();
    let sizes: &[(usize, usize)] = &[(80, 24), (200, 50)];

    let mut group = c.benchmark_group(group_name);

    for &(width, height) in sizes {
        let (lines, fm) =
            build_shaped_lines_for_decorated_size(width, height, &pattern.line_widths(height));
        let total_cells = (width * height) as u64;

        group.throughput(Throughput::Elements(total_cells));

        let cell_width = fm.cell_width();
        let cell_height = fm.cell_height();
        let ascent = fm.ascent();
        let underline_offset = fm.underline_offset();
        let strikeout_offset = fm.strikeout_offset();
        let stroke_size = fm.stroke_size();

        let cursor = CursorDrawParams {
            appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            col: 0.0,
            row: 0.0,
            color: cursor_f(&CATPPUCCIN_MOCHA, ColorSetting::Default),
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        };

        group.bench_function(
            BenchmarkId::new("build_bg_instances", format!("{width}x{height}")),
            |b| {
                let build = |instances: &mut Vec<f32>, deco: &mut Vec<f32>| {
                    build_background_instances(
                        &BackgroundFrame {
                            shaped_lines: &lines,
                            cell_width,
                            cell_height,
                            ascent,
                            underline_offset,
                            strikeout_offset,
                            stroke_size,
                            cursor: &cursor,
                            selection: None,
                            selection_shape: SelectionShape::Linear,
                            selected_blocks: &[],
                            match_highlights: &[],
                            command_block_hover_rows: None,
                            term_width_cols: 0,
                            colors: &colors,
                            screen_inversion: ScreenInversion::Normal,
                        },
                        instances,
                        deco,
                    )
                };
                let mut instances = Vec::new();
                let mut deco = Vec::new();
                // One untimed build grows both buffers to their steady-state
                // capacity, as the renderer's reused per-frame buffers are.
                // Without it the first timed iteration pays the growth
                // reallocations, whose cost depends on the allocator's heap
                // state rather than on the code under test.
                let _ = build(&mut instances, &mut deco);
                b.iter(|| {
                    let _cursor_range = build(&mut instances, &mut deco);
                    std::hint::black_box(instances.len());
                    std::hint::black_box(deco.len());
                });
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_fg_instances — instanced foreground buffer builder
// ---------------------------------------------------------------
fn bench_fg_instances(c: &mut Criterion) {
    let colors = mocha_colors();
    let sizes: &[(usize, usize)] = &[(80, 24), (200, 50)];

    let mut group = c.benchmark_group("instanced_fg");

    for &(width, height) in sizes {
        let (lines, fm) = build_shaped_lines_for_size(width, height);
        let total_cells = (width * height) as u64;

        group.throughput(Throughput::Elements(total_cells));

        let cell_height = fm.cell_height();
        let ascent = fm.ascent();
        let opts = FgRenderOptions::all_visible(None);

        group.bench_function(
            BenchmarkId::new("build_fg_instances", format!("{width}x{height}")),
            |b| {
                b.iter_batched(
                    || (GlyphAtlas::default(), Vec::new()),
                    |(mut atlas, mut instances)| {
                        build_foreground_instances(
                            &lines,
                            &mut atlas,
                            &fm,
                            cell_height,
                            ascent,
                            &opts,
                            &colors,
                            &mut instances,
                        );
                        std::hint::black_box(instances.len());
                    },
                    BatchSize::SmallInput,
                );
            },
        );

        // Many block extras recolouring their text: a run of eight cells on
        // every row, alternating a fixed colour and the cell's background.
        let overrides = ExtraCursorTextOverrides::new(
            (0..height)
                .flat_map(|row| {
                    (0..width / 10).map(move |slot| ExtraCursorTextRun {
                        row,
                        left: slot * 10,
                        right: slot * 10 + 7,
                        color: if slot % 2 == 0 {
                            ExtraCursorTextColor::Color([0.1, 0.2, 0.3, 1.0])
                        } else {
                            ExtraCursorTextColor::CellBackground
                        },
                    })
                })
                .collect(),
        );
        let overriding = FgRenderOptions {
            extra_text: Some(&overrides),
            ..FgRenderOptions::all_visible(None)
        };
        group.bench_function(
            BenchmarkId::new(
                "build_fg_instances_text_overrides",
                format!("{width}x{height}"),
            ),
            |b| {
                b.iter_batched(
                    || (GlyphAtlas::default(), Vec::new()),
                    |(mut atlas, mut instances)| {
                        build_foreground_instances(
                            &lines,
                            &mut atlas,
                            &fm,
                            cell_height,
                            ascent,
                            &overriding,
                            &colors,
                            &mut instances,
                        );
                        std::hint::black_box(instances.len());
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }

    group.finish();
}

/// Build the background instances for `frame`: with the listed transparent
/// colours when `listed` is given, and through the default entry point
/// otherwise.
fn build_bg_with_listed(
    frame: &BackgroundFrame<'_>,
    listed: Option<ListedBackgrounds<'_>>,
    instances: &mut Vec<f32>,
    deco: &mut Vec<f32>,
) {
    match listed {
        None => {
            let _cursor_range = build_background_instances(frame, instances, deco);
        }
        Some(listed) => {
            let build = build_background_instances_listed(frame, listed, instances, deco);
            std::hint::black_box(build.listed_floats);
        }
    }
}

/// Two distinct non-default background colours that occur in `lines`, listed as
/// transparent at an opacity the window does not have, so the bench's listed
/// frame has cells in both instance ranges.
fn listed_corpus_backgrounds(
    lines: &[std::sync::Arc<freminal::gui::shaping::ShapedLine>],
    colors: &ResolvedColors,
) -> TransparentBackgroundColors {
    let mut found: Vec<(u8, u8, u8)> = Vec::new();
    for run in lines.iter().flat_map(|line| line.runs.iter()) {
        let background = run.colors.background_color();
        if background == TerminalColor::DefaultBackground {
            continue;
        }
        let rgb = colors.rgb(background);
        if !found.contains(&rgb) {
            found.push(rgb);
        }
        if found.len() == 2 {
            break;
        }
    }
    assert_eq!(found.len(), 2, "the corpus has two distinct backgrounds");
    found.iter().zip(1_u8..).fold(
        TransparentBackgroundColors::empty(),
        |list, (&rgb, slot)| {
            let index = TransparentColorIndex::new(slot).expect("slots 1 and 2 exist");
            let opacity = UnitOpacity::new(0.25).expect("0.25 is an opacity");
            list.with(
                index,
                Some(TransparentBackgroundColor {
                    rgb,
                    opacity: TransparentOpacity::Fixed(opacity),
                }),
            )
        },
    )
}

// ---------------------------------------------------------------
// bench_bg_instances_indexed / bench_fg_instances_indexed — same builders as
// above, fed by a real emulator snapshot of indexed-colour (`38;5;N` /
// `48;5;M`) output (baseline).
// ---------------------------------------------------------------
fn bench_bg_instances_indexed(c: &mut Criterion) {
    let colors = mocha_colors();
    let sizes: &[(usize, usize)] = &[(80, 24), (200, 50)];

    let mut group = c.benchmark_group("instanced_bg_indexed");

    for &(width, height) in sizes {
        let (lines, fm) = build_shaped_lines_for_indexed_size(width, height);
        let total_cells = (width * height) as u64;

        group.throughput(Throughput::Elements(total_cells));

        let cell_width = fm.cell_width();
        let cell_height = fm.cell_height();
        let ascent = fm.ascent();
        let underline_offset = fm.underline_offset();
        let strikeout_offset = fm.strikeout_offset();
        let stroke_size = fm.stroke_size();

        let cursor = CursorDrawParams {
            appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            col: 0.0,
            row: 0.0,
            color: cursor_f(&CATPPUCCIN_MOCHA, ColorSetting::Default),
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        };

        // `build_bg_instances_transparent_colours` measures the same corpus in
        // a translucent window with two of the corpus's own background colours
        // listed as transparent, so the listed path (the colour match per run
        // and the second instance range) is what is timed. `build_bg_instances`
        // is the default path, with no listed colours.
        let listed_colours = listed_corpus_backgrounds(&lines, &colors);
        let translucent = Some(ListedBackgrounds::gate(&listed_colours, 0.5));
        for (id, listed) in [
            ("build_bg_instances", None),
            ("build_bg_instances_transparent_colours", translucent),
        ] {
            group.bench_function(BenchmarkId::new(id, format!("{width}x{height}")), |b| {
                let mut instances = Vec::new();
                let mut deco = Vec::new();
                b.iter(|| {
                    let frame = BackgroundFrame {
                        shaped_lines: &lines,
                        cell_width,
                        cell_height,
                        ascent,
                        underline_offset,
                        strikeout_offset,
                        stroke_size,
                        cursor: &cursor,
                        selection: None,
                        selection_shape: SelectionShape::Linear,
                        selected_blocks: &[],
                        match_highlights: &[],
                        command_block_hover_rows: None,
                        term_width_cols: 0,
                        colors: &colors,
                        screen_inversion: ScreenInversion::Normal,
                    };
                    build_bg_with_listed(&frame, listed, &mut instances, &mut deco);
                    std::hint::black_box(instances.len());
                    std::hint::black_box(deco.len());
                });
            });
        }

        // The whole grid selected with a cell-relative (dynamic) selection
        // background, over the coloured cells: every selected cell resolves
        // its selection colour from the cell it covers.
        let dynamic_selection_colors = ResolvedColors {
            selection_background: CellRelativeColor::CellForeground,
            ..mocha_colors()
        };
        group.bench_function(
            BenchmarkId::new(
                "build_bg_instances_dynamic_selection",
                format!("{width}x{height}"),
            ),
            |b| {
                let mut instances = Vec::new();
                let mut deco = Vec::new();
                b.iter(|| {
                    let _cursor_range = build_background_instances(
                        &BackgroundFrame {
                            shaped_lines: &lines,
                            cell_width,
                            cell_height,
                            ascent,
                            underline_offset,
                            strikeout_offset,
                            stroke_size,
                            cursor: &cursor,
                            selection: Some((0, 0, width - 1, height - 1)),
                            selection_shape: SelectionShape::Linear,
                            selected_blocks: &[],
                            match_highlights: &[],
                            command_block_hover_rows: None,
                            term_width_cols: 0,
                            colors: &dynamic_selection_colors,
                            screen_inversion: ScreenInversion::Normal,
                        },
                        &mut instances,
                        &mut deco,
                    );
                    std::hint::black_box(instances.len());
                    std::hint::black_box(deco.len());
                });
            },
        );
    }

    group.finish();
}

fn bench_fg_instances_indexed(c: &mut Criterion) {
    let colors = mocha_colors();
    let sizes: &[(usize, usize)] = &[(80, 24), (200, 50)];

    let mut group = c.benchmark_group("instanced_fg_indexed");

    for &(width, height) in sizes {
        let (lines, fm) = build_shaped_lines_for_indexed_size(width, height);
        let total_cells = (width * height) as u64;

        group.throughput(Throughput::Elements(total_cells));

        let cell_height = fm.cell_height();
        let ascent = fm.ascent();
        let opts = FgRenderOptions::all_visible(None);

        group.bench_function(
            BenchmarkId::new("build_fg_instances", format!("{width}x{height}")),
            |b| {
                b.iter_batched(
                    || (GlyphAtlas::default(), Vec::new()),
                    |(mut atlas, mut instances)| {
                        build_foreground_instances(
                            &lines,
                            &mut atlas,
                            &fm,
                            cell_height,
                            ascent,
                            &opts,
                            &colors,
                            &mut instances,
                        );
                        std::hint::black_box(instances.len());
                    },
                    BatchSize::SmallInput,
                );
            },
        );

        // The main cursor's text override (OSC 21 `cursor_text`): one
        // recoloured cell, over the coloured cells.
        let cursor_text =
            ExtraCursorTextOverrides::default().with_run_unless_covered(ExtraCursorTextRun {
                row: 0,
                left: 0,
                right: 0,
                color: ExtraCursorTextColor::Color([0.1, 0.2, 0.3, 1.0]),
            });
        let with_cursor_text = FgRenderOptions {
            extra_text: Some(&cursor_text),
            ..FgRenderOptions::all_visible(None)
        };
        group.bench_function(
            BenchmarkId::new(
                "build_fg_instances_cursor_text",
                format!("{width}x{height}"),
            ),
            |b| {
                b.iter_batched(
                    || (GlyphAtlas::default(), Vec::new()),
                    |(mut atlas, mut instances)| {
                        build_foreground_instances(
                            &lines,
                            &mut atlas,
                            &fm,
                            cell_height,
                            ascent,
                            &with_cursor_text,
                            &colors,
                            &mut instances,
                        );
                        std::hint::black_box(instances.len());
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_bg_instances_partial_dirty — all-rows-vs-one-row headroom
// for `build_background_instances`.
// ---------------------------------------------------------------
//
// `build_background_instances` `clear()`s its output buffers and walks every
// visible row unconditionally — there is no per-row incremental path today.
// This benchmark measures the theoretical recoverable cost: building
// instances for the FULL 200x50 `shaped_lines` slice vs. building instances
// for a slice of exactly ONE row. The delta between the two is the headroom
// a future per-row incremental build could recover; it is not itself an
// incremental build (none exists yet).
fn bench_bg_instances_partial_dirty(c: &mut Criterion) {
    let colors = mocha_colors();
    let width = 200;
    let height = 50;
    let mut group = c.benchmark_group("instanced_bg_partial_dirty");
    let cursor = CursorDrawParams {
        appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
        col: 0.0,
        row: 0.0,
        color: cursor_f(&CATPPUCCIN_MOCHA, ColorSetting::Default),
        x_scale: 1.0,
        blink_on: CursorBlinkPhase::On,
        block: None,
        extras: Vec::new(),
    };

    for corpus in [
        BackgroundCorpus::AllDefault,
        BackgroundCorpus::Sparse,
        BackgroundCorpus::Dense,
    ] {
        let (lines, fm) = build_shaped_lines_for_background_corpus(width, height, corpus);
        let cell_width = fm.cell_width();
        let cell_height = fm.cell_height();
        let underline_offset = fm.underline_offset();
        let strikeout_offset = fm.strikeout_offset();
        let parameter = if matches!(corpus, BackgroundCorpus::AllDefault) {
            "200x50".to_owned()
        } else {
            format!("200x50_{}", corpus.label())
        };

        group.throughput(Throughput::Elements((width * height) as u64));
        group.bench_function(
            BenchmarkId::new("build_bg_instances_all_rows", &parameter),
            |b| {
                let mut instances = Vec::with_capacity(width * height * 6);
                let mut deco = Vec::with_capacity(width * height * 12);
                b.iter(|| {
                    let _cursor_range = build_background_instances(
                        &BackgroundFrame {
                            shaped_lines: &lines,
                            cell_width,
                            cell_height,
                            ascent: fm.ascent(),
                            underline_offset,
                            strikeout_offset,
                            stroke_size: fm.stroke_size(),
                            cursor: &cursor,
                            selection: None,
                            selection_shape: SelectionShape::Linear,
                            selected_blocks: &[],
                            match_highlights: &[],
                            command_block_hover_rows: None,
                            term_width_cols: 0,
                            colors: &colors,
                            screen_inversion: ScreenInversion::Normal,
                        },
                        &mut instances,
                        &mut deco,
                    );
                    std::hint::black_box(instances.len());
                    std::hint::black_box(deco.len());
                });
            },
        );

        group.throughput(Throughput::Elements(width as u64));
        let single_row = &lines[24..25];
        group.bench_function(
            BenchmarkId::new("build_bg_instances_one_row", &parameter),
            |b| {
                let mut instances = Vec::with_capacity(width * 6);
                let mut deco = Vec::with_capacity(width * 12);
                b.iter(|| {
                    let _cursor_range = build_background_instances(
                        &BackgroundFrame {
                            shaped_lines: single_row,
                            cell_width,
                            cell_height,
                            ascent: fm.ascent(),
                            underline_offset,
                            strikeout_offset,
                            stroke_size: fm.stroke_size(),
                            cursor: &cursor,
                            selection: None,
                            selection_shape: SelectionShape::Linear,
                            selected_blocks: &[],
                            match_highlights: &[],
                            command_block_hover_rows: None,
                            term_width_cols: 0,
                            colors: &colors,
                            screen_inversion: ScreenInversion::Normal,
                        },
                        &mut instances,
                        &mut deco,
                    );
                    std::hint::black_box(instances.len());
                    std::hint::black_box(deco.len());
                });
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_fg_instances_partial_dirty — all-rows-vs-one-row headroom
// for `build_foreground_instances`.
// ---------------------------------------------------------------
//
// Same rationale as `bench_bg_instances_partial_dirty`, applied to
// `build_foreground_instances`: builds instances for the full 200x50
// `shaped_lines` slice vs. a slice of exactly one row, quantifying the
// per-row headroom a future incremental foreground build could recover.
fn bench_fg_instances_partial_dirty(c: &mut Criterion) {
    let colors = mocha_colors();
    let width = 200;
    let height = 50;
    let (lines, fm) = build_shaped_lines_for_size(width, height);

    let mut group = c.benchmark_group("instanced_fg_partial_dirty");

    let cell_height = fm.cell_height();
    let ascent = fm.ascent();
    let opts = FgRenderOptions::all_visible(None);

    let mut all_rows_atlas = GlyphAtlas::default();
    let mut all_rows_instances = Vec::with_capacity(width * height * 13);
    build_foreground_instances(
        &lines,
        &mut all_rows_atlas,
        &fm,
        cell_height,
        ascent,
        &opts,
        &colors,
        &mut all_rows_instances,
    );

    group.throughput(Throughput::Elements((width * height) as u64));
    group.bench_function(
        BenchmarkId::new("build_fg_instances_all_rows", "200x50"),
        |b| {
            b.iter(|| {
                build_foreground_instances(
                    &lines,
                    &mut all_rows_atlas,
                    &fm,
                    cell_height,
                    ascent,
                    &opts,
                    &colors,
                    &mut all_rows_instances,
                );
                std::hint::black_box(all_rows_instances.len());
            });
        },
    );

    group.throughput(Throughput::Elements(width as u64));
    let single_row = &lines[24..25];
    let mut one_row_atlas = GlyphAtlas::default();
    let mut one_row_instances = Vec::with_capacity(width * 13);
    build_foreground_instances(
        &lines,
        &mut one_row_atlas,
        &fm,
        cell_height,
        ascent,
        &opts,
        &colors,
        &mut one_row_instances,
    );
    group.bench_function(
        BenchmarkId::new("build_fg_instances_one_row", "200x50"),
        |b| {
            b.iter(|| {
                build_foreground_instances(
                    single_row,
                    &mut one_row_atlas,
                    &fm,
                    cell_height,
                    ascent,
                    &opts,
                    &colors,
                    &mut one_row_instances,
                );
                std::hint::black_box(one_row_instances.len());
            });
        },
    );

    group.finish();
}

fn bench_fg_atlas_rasterization(c: &mut Criterion) {
    let colors = mocha_colors();
    let width = 200;
    let height = 50;
    let (lines, fm) = build_shaped_lines_for_size(width, height);
    let cell_height = fm.cell_height();
    let ascent = fm.ascent();
    let opts = FgRenderOptions::all_visible(None);
    let mut group = c.benchmark_group("instanced_fg_atlas_rasterization");

    group.throughput(Throughput::Elements((width * height) as u64));
    group.bench_function(
        BenchmarkId::new("build_fg_instances_cold_atlas", "200x50"),
        |b| {
            b.iter_batched(
                || {
                    (
                        GlyphAtlas::default(),
                        Vec::with_capacity(width * height * 13),
                    )
                },
                |(mut atlas, mut instances)| {
                    build_foreground_instances(
                        &lines,
                        &mut atlas,
                        &fm,
                        cell_height,
                        ascent,
                        &opts,
                        &colors,
                        &mut instances,
                    );
                    std::hint::black_box(instances.len());
                },
                BatchSize::SmallInput,
            );
        },
    );

    group.finish();
}

// ---------------------------------------------------------------
// bench_shape_placeholder_line — fold-placeholder shaping
// ---------------------------------------------------------------
//
// Measures the cost of shaping a single fold-placeholder row, which is
// invoked once per folded command block on the full-rebuild path. Folded
// workspaces with many command blocks call this for each
// collapsed range; the per-line cost must stay well below the per-row
// cost of `shape_visible` for it to remain free.
fn bench_shape_placeholder_line(c: &mut Criterion) {
    use freminal::gui::shaping::shape_placeholder_line;
    use freminal_common::colors::TerminalColor;

    let mut group = c.benchmark_group("shape_placeholder_line");
    // Rows that build a `FontManager` per iteration use `iter_batched_ref`, so
    // dropping it (thousands of frees) stays outside the timed span.
    // One element per call — each invocation shapes one row.
    group.throughput(Throughput::Elements(1));

    // Typical case: width 80, 7 lines hidden.
    group.bench_function("typical_w80", |b| {
        b.iter_batched_ref(
            // The real constructor, system-font scan included, on purpose; it
            // runs in the untimed setup.
            || FontManager::new(&Config::default(), 1.0).unwrap(),
            |fm| {
                #[allow(clippy::cast_precision_loss)]
                let cell_w = fm.cell_width() as f32;
                let text = "▶ 7 lines hidden — click to unfold".to_string();
                std::hint::black_box(shape_placeholder_line(
                    &text,
                    TerminalColor::BrightBlack,
                    fm,
                    cell_w,
                    LigatureShaping::Disabled,
                ));
            },
            BatchSize::SmallInput,
        );
    });

    // Wide terminal — still one row, same text.
    group.bench_function("wide_w200", |b| {
        b.iter_batched_ref(
            || FontManager::new(&Config::default(), 1.0).unwrap(),
            |fm| {
                #[allow(clippy::cast_precision_loss)]
                let cell_w = fm.cell_width() as f32;
                let text = "▶ 1234 lines hidden — click to unfold".to_string();
                std::hint::black_box(shape_placeholder_line(
                    &text,
                    TerminalColor::BrightBlack,
                    fm,
                    cell_w,
                    LigatureShaping::Disabled,
                ));
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// Chrome style: build_visuals
// ---------------------------------------------------------------
//
// `build_visuals` maps a `(GuiTheme, ThemePalette)` pair to a fully-specified
// egui `Visuals`.  It is invoked by the per-frame style hook in
// `app_impl::update`, but **only when the style cache key changes** (theme /
// profile / opacity).  On the steady-state path the cache short-circuits the
// call entirely, so this measures the worst case: the cost paid on a
// theme/profile switch, and the cost that *would* be paid every frame if the
// cache regressed.  It must be far below a frame budget so that even a
// per-frame call (a cache regression) would be invisible.
fn bench_build_visuals(c: &mut Criterion) {
    use freminal::gui::chrome_style::build_visuals;
    use freminal_common::gui_theme::StyleProfile;

    let mut group = c.benchmark_group("build_visuals");
    group.throughput(Throughput::Elements(1));

    for (label, profile) in [
        ("modern", StyleProfile::Modern),
        ("retro", StyleProfile::Retro),
    ] {
        let gui_theme = profile.defaults();
        group.bench_function(BenchmarkId::new("normal_display", label), |b| {
            b.iter(|| {
                std::hint::black_box(build_visuals(
                    std::hint::black_box(&gui_theme),
                    std::hint::black_box(&CATPPUCCIN_MOCHA),
                    std::hint::black_box(1.0),
                ));
            });
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_image_animation_tick — GUI wall-clock animation frame selector.
// Measures the per-frame CPU cost of
// `ViewState::tick_image_animations` against a representative set of
// concurrently-animating kitty images (e.g. multiple animated GIFs/spinners
// visible at once).
// ---------------------------------------------------------------
fn bench_image_animation_tick(c: &mut Criterion) {
    use freminal::gui::view_state::ViewState;
    use freminal_terminal_emulator::{
        AnimationControl, AnimationRunMode, ImageFrame, ImageUsageHint, InlineImage,
    };
    use std::collections::HashMap;

    const NUM_IMAGES: u64 = 8;
    const EXTRA_FRAMES: usize = 9; // frame_count() == 10
    const GAP_MS: u32 = 40;

    let mut images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
    for id in 1..=NUM_IMAGES {
        let frames = (0..EXTRA_FRAMES)
            .map(|_| ImageFrame {
                pixels: Arc::from(vec![0u8; 4]),
                gap_ms: GAP_MS,
                usage_hint: ImageUsageHint::Persistent,
            })
            .collect();
        images.insert(
            id,
            Arc::new(InlineImage {
                id,
                pixels: Arc::from(vec![0u8; 4]),
                pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
                width_px: 1,
                height_px: 1,
                frames,
                root_gap_ms: GAP_MS,
                animation: AnimationControl {
                    run_mode: AnimationRunMode::Running,
                    loop_count: 1,
                    ..AnimationControl::default()
                },
                usage_hint: ImageUsageHint::Persistent,
            }),
        );
    }

    let mut group = c.benchmark_group("image_animation_tick");
    group.throughput(Throughput::Elements(NUM_IMAGES));
    group.bench_function("tick_8_images_10_frames", |b| {
        b.iter_batched(
            ViewState::default,
            |mut view_state| {
                std::hint::black_box(
                    view_state.tick_image_animations(BufferType::Primary, &images),
                );
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

// ---------------------------------------------------------------
// bench_build_image_verts — image-quad vertex generation.
// Measures the per-frame CPU cost of `build_image_verts` (row mapping,
// native-size geometry, grid clip and draw-order sort per entry) against a
// representative set of concurrently-displayed placements laid out across the
// cell grid: 8 placements of 4x4 cells on an 80x4 grid of 8x16 cells.
// ---------------------------------------------------------------
fn bench_build_image_verts(c: &mut Criterion) {
    use freminal::gui::renderer::{CellGrid, ImageVertsInput, ScreenRows, build_image_verts};
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_terminal_emulator::{
        AnimationControl, ImageLayer, ImageSizeMode, ImageUsageHint, InlineImage,
        PlacementInstance, PlacementSize, PlacementsGeneration, ResolvedPlacement, RowClip,
    };
    use std::collections::HashMap;

    const NUM_IMAGES: u64 = 8;
    const IMG_COLS: u32 = 4;
    const IMG_ROWS: u32 = 4;
    const TERM_WIDTH: usize = 80;
    const TERM_ROWS: usize = 4;
    const CELL_WIDTH: u32 = 8;
    const CELL_HEIGHT: u32 = 16;

    let mut images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
    for id in 1..=NUM_IMAGES {
        images.insert(
            id,
            Arc::new(InlineImage {
                id,
                pixels: Arc::from(vec![0u8; 4]),
                pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
                width_px: 20,
                height_px: 40,
                frames: Vec::new(),
                root_gap_ms: 0,
                animation: AnimationControl::default(),
                usage_hint: ImageUsageHint::Persistent,
            }),
        );
    }

    // Each image is its own placement, in its own non-overlapping
    // IMG_COLS x IMG_ROWS block of the cell grid: image `id` (1-indexed)
    // occupies columns `(id-1)*IMG_COLS .. id*IMG_COLS`, all rows.
    let window_start = RowNumber::ZERO;
    let placements: Vec<ResolvedPlacement> = (1..=NUM_IMAGES)
        .map(|id| ResolvedPlacement {
            instance: PlacementInstance::new(),
            image_id: id,
            layer: ImageLayer::from_z(0),
            z_index: 0,
            origin_row: window_start,
            origin_col: i64::try_from((id - 1) * u64::from(IMG_COLS)).unwrap_or(0),
            size: PlacementSize {
                cols: IMG_COLS,
                rows: IMG_ROWS,
                mode: ImageSizeMode::NativePixels,
            },
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        })
        .collect();

    let rows = ScreenRows {
        window_start,
        window_rows: TERM_ROWS,
        screen_row_of: &Some,
    };
    let input = ImageVertsInput {
        placements: &placements,
        runs: &[],
        images: &images,
        rows: &rows,
        grid: CellGrid {
            cols: TERM_WIDTH,
            rows: TERM_ROWS,
            cell_width: CELL_WIDTH,
            cell_height: CELL_HEIGHT,
        },
    };

    let mut group = c.benchmark_group("build_image_verts");
    group.throughput(Throughput::Elements(NUM_IMAGES));
    group.bench_function("8_images_4x4_cells", |b| {
        b.iter_batched(
            || (Vec::new(), Vec::new()),
            |(mut verts, mut draw_order)| {
                build_image_verts(std::hint::black_box(&input), &mut verts, &mut draw_order);
                std::hint::black_box((verts, draw_order));
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

// ---------------------------------------------------------------
// bench_chrome_frame_record — per-frame chrome construct + tessellate cost
// ---------------------------------------------------------------
//
// This benchmark measures what it costs, every frame, to run the egui UI
// closure and tessellate the resulting shapes for a representative chrome
// layout (menu bar + tab bar + empty central area), with NO GL paint
// callbacks and NO terminal content.
//
// HISTORY, because the framing changed and the numbers did not. It was
// written for the chrome cache, which cached egui chrome primitives and
// skipped `run_ui` + `tessellate` on a `ChromeMode::Replay` frame; it
// measured the cost such a frame *avoided*. **That machinery was deleted**:
// it was structurally unsound (egui resolves hit-testing against the previous
// frame's widget set, so unbuilt widgets are uninteractable) and had been
// disabled by default before that. There is no REPLAY path any more, and this
// bench no longer measures an avoided cost.
//
// It measures a cost that is now always paid, which is why it is kept
// rather than deleted. That figure is a live input to the damage model: now
// that `FrameDamage::None` exists, chrome construction is the thing
// forcing a full frame on frames the terminal grid would otherwise skip
// entirely, so this is the baseline that trade is judged against. A
// different harness measured the same quantity at 43.2 us
// (32.9 construct + 10.3 tessellate); this bench is the repeatable form.
//
// It mirrors `freminal-windowing`'s frame path — `EguiState::new` constructs
// a bare `egui::Context::default()` (no GL), and `run_frame` does
// `ctx.run_ui(raw_input, ...)` then `ctx.tessellate(shapes, ppp)`. Only the
// `egui_glow::Painter` needs a GL context; `run_ui`/`tessellate` are pure CPU
// and run headless (like every other bench in this file).
//
// The chrome is a **synthetic approximation** of freminal's real menu/tab bars
// (`show_menu_bar` / `show_tab_bar` in `gui::menu`), which are private methods
// on the non-`pub` `FreminalGui`/`PerWindowState` and cannot be reached from
// this bench. It uses the same egui panel/widget shape (`Panel::top` menu row,
// `Panel::top` tab row, `CentralPanel`) so the tessellation cost is
// directionally representative. The real tab bar is measured by
// `tab_bar_bench`, through the hidden `gui::tab_bar_bench` fixture; this
// bench's tab row stays synthetic so its numbers remain comparable over time.
//
// The `egui::Context` is warmed once (outside the timed region) so the
// steady-state recurring per-frame cost is measured, not the one-time
// first-pass font-atlas population that only happens on the very first frame.

/// Physical/logical screen size for the synthetic chrome frame.
const CHROME_BENCH_WIDTH: f32 = 1280.0;
const CHROME_BENCH_HEIGHT: f32 = 800.0;
/// Representative number of open tabs in the synthetic tab bar.
const CHROME_BENCH_NUM_TABS: usize = 6;

/// Build the `RawInput` for one synthetic chrome frame at a fixed size / scale.
fn chrome_bench_raw_input() -> egui::RawInput {
    let mut raw_input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(CHROME_BENCH_WIDTH, CHROME_BENCH_HEIGHT),
        )),
        ..Default::default()
    };
    if let Some(vp) = raw_input.viewports.get_mut(&egui::ViewportId::ROOT) {
        vp.native_pixels_per_point = Some(1.0);
    }
    raw_input
}

/// Draw the synthetic chrome (menu bar + tab bar + empty central area) into a
/// running egui frame. Matches freminal's real panel shape (`Panel::top` for
/// both bars, `CentralPanel` for the terminal viewport) without terminal
/// content or GL callbacks.
fn chrome_bench_ui(root_ui: &mut egui::Ui) {
    egui::Panel::top("bench_menu_bar").show(root_ui, |ui| {
        ui.horizontal(|ui| {
            for label in ["Freminal", "Tab", "View", "Help"] {
                let _ = ui.button(label);
            }
        });
    });

    egui::Panel::top("bench_tab_bar").show(root_ui, |ui| {
        ui.horizontal(|ui| {
            for i in 0..CHROME_BENCH_NUM_TABS {
                let _ = ui.button(format!("tab {i}"));
            }
        });
    });

    egui::CentralPanel::default().show(root_ui, |_ui| {});
}

fn bench_chrome_frame_record(c: &mut Criterion) {
    let mut group = c.benchmark_group("chrome_frame_record");
    group.throughput(Throughput::Elements(1));

    group.bench_function("run_ui_and_tessellate", |b| {
        // Warm the context once so the timed region measures the recurring
        // steady-state cost, not the first-frame font-atlas population.
        let ctx = egui::Context::default();
        // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
        // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
        let discarded_output = ctx.run_ui(chrome_bench_raw_input(), chrome_bench_ui);
        discarded_output.drop_without_applying_deltas();

        b.iter(|| {
            // No painter here, so the egui 0.36 `TexturesDelta` drop-bomb (egui#8356)
            // must be defused explicitly -- see A2 in EGUI_UPGRADE_ASSUMPTIONS.md.
            let mut full_output = ctx.run_ui(chrome_bench_raw_input(), chrome_bench_ui);
            full_output.textures_delta.clear();
            let ppp = ctx.pixels_per_point();
            let clipped = ctx.tessellate(full_output.shapes, ppp);
            std::hint::black_box(clipped);
        });
    });

    group.finish();
}

// ---------------------------------------------------------------
// Damage decision
// ---------------------------------------------------------------

/// Isolates the per-frame decisions that run between "something happened" and
/// "pixels are drawn": the pane-level functions that turn a frame's changes
/// into rects (`bounded_*`, `cursor_only_*`), the terminal-wide aggregation
/// over panes (`unchanged_frame`, `aggregate_mixed_panes`), the per-pane
/// dirty decision (`evaluate_dirty_*`), the window's chrome-snapshot staging
/// (`stage_chrome_steady_frame`) and the pointer-motion repaint gate
/// (`pointer_gate_*`). All of it is pure CPU: no GL context, no painter.
///
/// The aggregation inputs are literal `PaneFrameDamage` values, so they do not
/// depend on the pane-level decision under test.
///
/// Every input is built outside the timed closure; only the decision runs
/// inside it. The grid is 80 columns by 50 rows with 10x20 px cells (an
/// 800 px wide viewport in a 1000 px tall framebuffer), and the cursor quads
/// sit at fractional pixel positions, as a trail-animated cursor does.
///
/// * `evaluate_dirty_steady_frame` / `evaluate_dirty_image_style_change`: the
///   real `evaluate_frame_dirty_state` for one pane of an 80x50 grid whose
///   render cache matches its snapshot, with the background image style equal
///   to / different from the recorded one.
/// * `stage_chrome_steady_frame`: the chrome part of one drawn frame of a
///   4-tab, 3-pane window that changed nothing: snapshot take, tab-bar and
///   layout refill, staging and diff, commit and recycle. The window's
///   program-status records are loaded once when the fixture is built, as a
///   real frame loads them before it stages the chrome; that load is the
///   program-status watch's cost, measured by the `program_status_watch_*`
///   benchmarks, so this one times chrome staging only.
/// * `pointer_gate_move_within_content` / `pointer_gate_move_into_fold_placeholder`:
///   the whole repaint decision for one `CursorMoved` in that window, within a
///   cell of plain content and across the edge of a fold placeholder.
/// * `drain_window_commands_steady` / `drain_window_commands_reports`: one
///   frame's window-command drain over 4 tabs of 4 panes, with empty channels
///   and with one size report queued per pane.
/// * `recording_pass_off` / `recording_pass_unchanged` /
///   `recording_pass_changed`: the recording work at the end of one frame.
fn bench_damage_decision(c: &mut Criterion) {
    const ROWS: usize = 50;
    let geometry = DamageGeometryPx {
        cell_width: 10.0,
        cell_height: 20.0,
        viewport_width: 800.0,
        fb_height: 1000,
    };
    let previous = CursorQuadPx {
        x: 35.6,
        y: 44.4,
        width: 10.0,
        height: 20.0,
    };
    let current = CursorQuadPx {
        x: 32.2,
        y: 56.8,
        width: 10.0,
        height: 20.0,
    };
    let layout = BenchLayout::identity(ROWS);
    let scattered_rows: Vec<usize> = (0..ROWS).step_by(3).collect();

    // The aggregation inputs are literal values, not the pane-level results
    // above, so they stay identical on both sides of a before/after
    // comparison whatever the pane-level decision under test returns.
    // Rects are physical pixels with a bottom-left origin in the 1000 px tall
    // framebuffer; the last pane is 17 full-width row runs, every third row.
    let unchanged_panes = vec![PaneFrameDamage::Unchanged; 4];
    let mixed_panes = vec![
        PaneFrameDamage::CursorOnly(Some(PaneDamageRect {
            x: 28,
            y: 922,
            width: 24,
            height: 44,
        })),
        PaneFrameDamage::Region(vec![
            PaneDamageRect {
                x: 0,
                y: 580,
                width: 800,
                height: 20,
            },
            PaneDamageRect {
                x: 28,
                y: 922,
                width: 24,
                height: 44,
            },
            PaneDamageRect {
                x: 120,
                y: 300,
                width: 200,
                height: 40,
            },
        ]),
        PaneFrameDamage::Unchanged,
        PaneFrameDamage::Region(
            (0..17)
                .map(|run| PaneDamageRect {
                    x: 0,
                    y: 980 - 60 * run,
                    width: 800,
                    height: 20,
                })
                .collect(),
        ),
    ];

    let mut group = c.benchmark_group("damage_decision");

    group.bench_function("cursor_only_steady_glide", |b| {
        b.iter(|| {
            std::hint::black_box(cursor_only_frame(
                std::hint::black_box(Some(previous)),
                std::hint::black_box(current),
                geometry,
            ))
        });
    });

    group.bench_function("bounded_row_and_cursor_move", |b| {
        b.iter(|| {
            std::hint::black_box(bounded_frame(
                std::hint::black_box(&[30]),
                std::hint::black_box(Some(previous)),
                std::hint::black_box(Some(current)),
                geometry,
                &layout,
            ))
        });
    });

    group.bench_function("bounded_scattered_rows", |b| {
        b.iter(|| {
            std::hint::black_box(bounded_frame(
                std::hint::black_box(&scattered_rows),
                std::hint::black_box(Some(previous)),
                std::hint::black_box(Some(current)),
                geometry,
                &layout,
            ))
        });
    });

    group.bench_function("unchanged_frame", |b| {
        b.iter(|| std::hint::black_box(aggregate(std::hint::black_box(&unchanged_panes))));
    });

    group.bench_function("aggregate_mixed_panes", |b| {
        b.iter(|| std::hint::black_box(aggregate(std::hint::black_box(&mixed_panes))));
    });
    bench_dirty_and_window_decisions(group, ROWS);
}

/// The `damage_decision` ids that need a real pane or window rather than
/// plain numbers: the per-pane dirty decision, the chrome-snapshot staging and
/// the pointer-motion repaint gate. Added to the same group as the pane-level
/// ids so a run reports them side by side, and finishes it. `rows` is the grid
/// height of the dirty-decision pane.
fn bench_dirty_and_window_decisions(mut group: BenchmarkGroup<'_, WallTime>, rows: usize) {
    let mut steady_pane = DirtyFrame::new(DirtyFrameScenario {
        cols: 80,
        rows,
        recorded_image_opacity: 0.5,
        drawn_image_opacity: 0.5,
        image: BenchImage::Absent,
    });
    group.bench_function("evaluate_dirty_steady_frame", |b| {
        b.iter(|| std::hint::black_box(steady_pane.evaluate()));
    });

    let mut image_changed_pane = DirtyFrame::new(DirtyFrameScenario {
        cols: 80,
        rows,
        recorded_image_opacity: 0.5,
        drawn_image_opacity: 0.8,
        image: BenchImage::Configured,
    });
    group.bench_function("evaluate_dirty_image_style_change", |b| {
        b.iter(|| std::hint::black_box(image_changed_pane.evaluate()));
    });

    let mut window = WindowFixture::new(WindowShape {
        tabs: 4,
        panes_in_active_tab: 3,
        width: 1200.0,
        height: 800.0,
    })
    .expect("the bundled font loads");
    assert_eq!(window.stage_chrome_frame(), ChromeVerdict::Quiet);
    group.bench_function("stage_chrome_steady_frame", |b| {
        b.iter(|| std::hint::black_box(window.stage_chrome_frame()));
    });

    // Two positions a few points apart inside the first pane's content: the
    // same 8x16 cell, so the gate has nothing to repaint for.
    let pane = window.pane_rects()[0];
    let in_cell = (
        PointerPx {
            x: pane.x + 100.0,
            y: pane.y + 100.0,
        },
        PointerPx {
            x: pane.x + 103.0,
            y: pane.y + 103.0,
        },
    );
    assert!(!window.pointer_needs_repaint(Some(in_cell.0), in_cell.1));
    group.bench_function("pointer_gate_move_within_content", |b| {
        b.iter(|| {
            std::hint::black_box(window.pointer_needs_repaint(
                std::hint::black_box(Some(in_cell.0)),
                std::hint::black_box(in_cell.1),
            ))
        });
    });

    // A fold placeholder row 160 points down the first pane; the pointer
    // moves from just above it to inside it.
    window.publish_fold_placeholders(&[PlainRect {
        x: pane.x,
        y: pane.y + 160.0,
        width: pane.width,
        height: 16.0,
    }]);
    let into_placeholder = (
        PointerPx {
            x: pane.x + 40.0,
            y: pane.y + 140.0,
        },
        PointerPx {
            x: pane.x + 40.0,
            y: pane.y + 168.0,
        },
    );
    assert!(window.pointer_needs_repaint(Some(into_placeholder.0), into_placeholder.1));
    group.bench_function("pointer_gate_move_into_fold_placeholder", |b| {
        b.iter(|| {
            std::hint::black_box(window.pointer_needs_repaint(
                std::hint::black_box(Some(into_placeholder.0)),
                std::hint::black_box(into_placeholder.1),
            ))
        });
    });

    bench_window_command_drain(&mut group);
    bench_recording_pass(&mut group);

    group.finish();
}

/// The `damage_decision` ids for the per-frame window-command drain: one
/// frame's drain of every pane of a 4-tab, 4-pane-per-tab window, through the
/// `window_bench` seam's `DrainFixture`.
///
/// * `drain_window_commands_steady`: every channel empty, the cost every frame
///   pays.
/// * `drain_window_commands_reports`: one size report queued on each of the 16
///   panes, each released from its budget and answered on its reply channel.
/// * `program_status_watch_steady`: the program-status drain over the same
///   panes with no record changed.
/// * `program_status_watch_one_change`: the same drain with one pane's records
///   replaced every iteration, no notice due.
/// * `program_status_watch_flood_256`: the same drain over one pane of 256
///   records with long, prefix-sharing ids, one record's state alternating.
/// * `program_status_watch_flood_evict_256`: the same pane where each change
///   drops the front record and pushes a new id, shifting every other record.
///
/// Only the drain call is timed (`iter_custom` sums the durations the fixture
/// measures); queueing the commands, the surrounding egui pass and reading the
/// replies are outside the measurement.
fn bench_window_command_drain(group: &mut BenchmarkGroup<'_, WallTime>) {
    let window_id = WindowId::for_test(1);
    let drain_window = DrainWindow {
        window_id,
        system: PlainSink::nowhere,
    };
    let mut fixture = DrainFixture::new(4, 4, drain_window).expect("the window builds");

    group.bench_function("drain_window_commands_steady", |b| {
        b.iter_custom(|iters| {
            (0..iters)
                .map(|_| fixture.drain_frame(window_id, std::hint::black_box(0)))
                .sum()
        });
    });

    group.bench_function("drain_window_commands_reports", |b| {
        b.iter_custom(|iters| {
            (0..iters)
                .map(|_| fixture.drain_frame(window_id, std::hint::black_box(1)))
                .sum()
        });
    });

    // The program-status drain over the same 16 panes with no record
    // changed: one snapshot load and one pointer comparison per pane.
    group.bench_function("program_status_watch_steady", |b| {
        b.iter_custom(|iters| (0..iters).map(|_| fixture.program_status_frame()).sum());
    });

    // The same drain when one pane's records change every iteration (two
    // prebuilt lists in turn), with routing and attention off so no notice
    // reaches a sink: the cost of a change frame.
    group.bench_function("program_status_watch_one_change", |b| {
        b.iter_custom(|iters| {
            (0..iters)
                .map(|_| fixture.program_status_one_change_frame())
                .sum()
        });
    });

    // One pane holding 256 records with 127-byte ids that share a long
    // prefix, one record's state alternating between two lists.
    let mut flood = ProgramStatusFloodFixture::new(drain_window).expect("the window builds");
    group.bench_function("program_status_watch_flood_256", |b| {
        b.iter_custom(|iters| (0..iters).map(|_| flood.frame()).sum());
    });

    // The same pane when each change is an eviction: the second list is the
    // first with its front record dropped and a new id pushed, so every later
    // record moves one place.
    let mut evicting =
        ProgramStatusFloodFixture::evicting(drain_window).expect("the window builds");
    group.bench_function("program_status_watch_flood_evict_256", |b| {
        b.iter_custom(|iters| (0..iters).map(|_| evicting.frame()).sum());
    });
}

/// Layout changes recorded into one file before the recording is replaced.
/// Fewer than the recorder's queue holds (4096 events), so no pass can find the
/// queue full and take the shorter path that writes nothing.
const RECORDING_BATCH: u64 = 2048;

/// Events in the finished recording at `path`, none of which was dropped.
fn recorded_events(path: &std::path::Path) -> usize {
    let parsed = parse_recording(path).expect("the recording parses");
    assert_eq!(parsed.dropped_events, 0, "the recorder dropped events");
    parsed.events.len()
}

/// The `damage_decision` ids for the recording work at the end of every frame,
/// in one window of 4 tabs with 4 panes in the active tab, through the
/// `window_bench` seam's `RecordingPassFixture`.
///
/// * `recording_pass_off`: no recording.
/// * `recording_pass_unchanged`: recording, with no change to the layout.
/// * `recording_pass_changed`: recording, with the active pane zoomed or
///   unzoomed before each pass, so each pass writes the window's layout. Only
///   the pass is timed. A recording takes `RECORDING_BATCH` changes and is
///   then stopped, which waits for the writer, and checked: one event per
///   pass after the first layout, none dropped.
fn bench_recording_pass(group: &mut BenchmarkGroup<'_, WallTime>) {
    let shape = WindowShape {
        tabs: 4,
        panes_in_active_tab: 4,
        width: 1200.0,
        height: 800.0,
    };
    let mut fixture =
        RecordingPassFixture::new(shape, WindowId::for_test(1)).expect("the bundled font loads");

    group.bench_function("recording_pass_off", |b| b.iter(|| fixture.pass()));

    let dir = tempfile::tempdir().expect("a temporary directory");
    let path = fixture
        .start_recording(dir.path())
        .expect("the recording starts");
    group.bench_function("recording_pass_unchanged", |b| b.iter(|| fixture.pass()));
    fixture.stop_recording();
    assert_eq!(recorded_events(&path), 1);

    group.bench_function("recording_pass_changed", |b| {
        b.iter_custom(|iters| {
            let mut elapsed = Duration::ZERO;
            let mut left = iters;
            while left > 0 {
                let batch = left.min(RECORDING_BATCH);
                let path = fixture
                    .start_recording(dir.path())
                    .expect("the recording starts");
                for _ in 0..batch {
                    fixture.toggle_zoom();
                    let start = Instant::now();
                    fixture.pass();
                    elapsed += start.elapsed();
                }
                fixture.stop_recording();
                let written = usize::try_from(batch).expect("a batch fits") + 1;
                assert_eq!(recorded_events(&path), written);
                std::fs::remove_file(&path).expect("the recording can be removed");
                left -= batch;
            }
            elapsed
        });
    });
}

// ---------------------------------------------------------------
// render_sgr_decorations — emulator bytes to instances, decoration SGR
// ---------------------------------------------------------------

/// Columns of the decoration screens.
const SGR_SCREEN_COLS: usize = 80;
/// Rows of the decoration screens.
const SGR_SCREEN_ROWS: usize = 24;
/// Characters printed under each SGR run.
const SGR_SCREEN_RUN_LEN: usize = 8;

/// Runs of the decorated screen: each decoration SGR paired with the
/// sequence that switches it off.
const DECORATED_SCREEN_RUNS: [(&str, &str); 14] = [
    ("4:1", "24"),
    ("4:2", "24"),
    ("4:3", "24"),
    ("4:4", "24"),
    ("4:5", "24"),
    ("9", "29"),
    ("21", "24"),
    ("53", "55"),
    ("51", "54"),
    ("52", "54"),
    ("60", "65"),
    ("61;62", "65"),
    ("63", "65"),
    ("64;4:3;9", "0"),
];

/// Runs of the super/subscript screen: 73/74/75 interleaved with plain text.
const SUPER_SUBSCRIPT_SCREEN_RUNS: [(&str, &str); 4] =
    [("73", "75"), ("", ""), ("74", "75"), ("", "")];

/// One screen of text whose runs cycle through `runs`, built only from
/// escape-sequence bytes. An empty `on` leaves the run plain.
fn sgr_screen_payload(runs: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut seg = 0usize;
    for row in 1..=SGR_SCREEN_ROWS {
        out.extend_from_slice(format!("\x1b[{row};1H").as_bytes());
        let mut col = 0;
        while col < SGR_SCREEN_COLS {
            let (on, off) = runs[seg % runs.len()];
            if !on.is_empty() {
                out.extend_from_slice(format!("\x1b[{on}m").as_bytes());
            }
            for _ in 0..SGR_SCREEN_RUN_LEN.min(SGR_SCREEN_COLS - col) {
                out.push(b'a' + u8::try_from(col % 26).unwrap_or(0));
                col += 1;
            }
            if !off.is_empty() {
                out.extend_from_slice(format!("\x1b[{off}m").as_bytes());
            }
            seg += 1;
        }
    }
    out
}

/// Per-frame CPU work from an emulator snapshot to render instances, for
/// screens built from decoration SGR codes.
///
/// * `decorated_80x24`: underline styles `4:1`-`4:5`, `9`, `21`, frame,
///   encircle and overline (`51`-`53`) and ideogram lines (`60`-`64`).
///   Isolates the cost of decoration-heavy cells: run splitting in shaping
///   and the decoration instances.
/// * `super_subscript_80x24`: `73`/`74`/`75` mixed with plain text. Isolates
///   the cost of baseline-shifted and scaled runs in shaping and the
///   foreground instances.
///
/// The codes are fed to the emulator as bytes, never as attribute values, so
/// this source compiles unchanged when the attribute storage behind the
/// snapshot changes. The snapshot is built outside the timed region; shaping
/// (cold cache), `build_background_instances` and
/// `build_foreground_instances` are timed together.
fn bench_render_sgr_decorations(c: &mut Criterion) {
    let colors = mocha_colors();
    let mut group = c.benchmark_group("render_sgr_decorations");
    group.throughput(Throughput::Elements(
        u64::try_from(SGR_SCREEN_COLS * SGR_SCREEN_ROWS).unwrap_or(0),
    ));

    let screens: [(&str, &[(&str, &str)]); 2] = [
        ("decorated_80x24", &DECORATED_SCREEN_RUNS),
        ("super_subscript_80x24", &SUPER_SUBSCRIPT_SCREEN_RUNS),
    ];

    for (id, runs) in screens {
        let mut terminal = make_terminal();
        terminal
            .internal
            .set_win_size(SGR_SCREEN_COLS, SGR_SCREEN_ROWS, 8, 16);
        terminal
            .internal
            .handle_incoming_data(&sgr_screen_payload(runs));
        let snap = terminal.build_snapshot();

        let mut fm = FontManager::new(&Config::default(), 1.0).unwrap();
        let cell_width = fm.cell_width();
        let cell_height = fm.cell_height();
        let ascent = fm.ascent();
        let underline_offset = fm.underline_offset();
        let strikeout_offset = fm.strikeout_offset();
        let stroke_size = fm.stroke_size();
        let shaping_cell_width = f32::from(u16::try_from(cell_width).unwrap_or(0));

        let cursor = CursorDrawParams {
            appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            col: 0.0,
            row: 0.0,
            color: [1.0; 4],
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        };
        let opts = FgRenderOptions::all_visible(None);

        group.bench_function(id, |b| {
            b.iter_batched(
                || (ShapingCache::new(), GlyphAtlas::default()),
                |(mut cache, mut atlas)| {
                    let lines = cache.shape_visible(
                        &VisibleContent {
                            chars: &snap.visible_chars,
                            widths: &snap.visible_widths,
                            tags: &snap.visible_tags,
                            clusters: &snap.clusters,
                            term_width: SGR_SCREEN_COLS,
                            line_widths: &[],
                            row_keys: VisibleRowKeys::none(),
                        },
                        &mut fm,
                        shaping_cell_width,
                        LigatureShaping::Disabled,
                    );
                    let mut bg = Vec::new();
                    let mut deco = Vec::new();
                    let _cursor_range = build_background_instances(
                        &BackgroundFrame {
                            shaped_lines: &lines,
                            cell_width,
                            cell_height,
                            ascent,
                            underline_offset,
                            strikeout_offset,
                            stroke_size,
                            cursor: &cursor,
                            selection: None,
                            selection_shape: SelectionShape::Linear,
                            selected_blocks: &[],
                            match_highlights: &[],
                            command_block_hover_rows: None,
                            term_width_cols: 0,
                            colors: &colors,
                            screen_inversion: ScreenInversion::Normal,
                        },
                        &mut bg,
                        &mut deco,
                    );
                    let mut fg = Vec::new();
                    build_foreground_instances(
                        &lines,
                        &mut atlas,
                        &fm,
                        cell_height,
                        ascent,
                        &opts,
                        &colors,
                        &mut fg,
                    );
                    std::hint::black_box((bg.len(), deco.len(), fg.len()));
                    // Returned so Criterion drops the cache, atlas, lines and
                    // instance buffers after timing.
                    (cache, atlas, lines, bg, deco, fg)
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// Criterion bootstrap
// ---------------------------------------------------------------
criterion_group!(
    name = benches;
    config = configure();
    targets =
        bench_feed_data_incremental,
        bench_feed_data_ansi_heavy,
        bench_feed_data_bursty,
        bench_build_snapshot_after_feed,
        bench_arcswap_roundtrip,
        bench_shaping_ligatures,
        bench_shaping_crossframe,
        bench_shaping_full_redraw,
        bench_bg_instances,
        bench_bg_instances_full_extras,
        bench_bg_instances_decorated,
        bench_bg_instances_decorated_dhl,
        bench_fg_instances,
        bench_bg_instances_indexed,
        bench_fg_instances_indexed,
        bench_bg_instances_partial_dirty,
        bench_fg_instances_partial_dirty,
        bench_fg_atlas_rasterization,
        bench_shape_placeholder_line,
        bench_build_visuals,
        bench_image_animation_tick,
        bench_build_image_verts,
        bench_chrome_frame_record,
        bench_damage_decision,
        bench_render_sgr_decorations,
);

criterion_main!(benches);
