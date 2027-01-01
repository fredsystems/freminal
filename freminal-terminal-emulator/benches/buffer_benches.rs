// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Benchmarks for the terminal emulator's parser and processing pipeline.
//!
//! Covers:
//! - `FreminalAnsiParser::push()` in isolation (plain text and SGR-heavy)
//! - Parser + handler together (CUP-writes, bursty PTY output)
//! - Text typed in insert mode (IRM, `CSI 4 h`): mid-row and wrapping
//! - Full `handle_incoming_data()` (includes UTF-8 reassembly overhead)
//! - `data_and_format_data_for_gui()` on a pre-populated handler
//! - `build_snapshot()` on a pre-populated emulator
//! - End-to-end alternate-screen transitions (parse `?1049h`/`?1049l` ->
//!   `build_snapshot()`)
//! - `build_snapshot()` with visible kitty image placements and Unicode
//!   placeholder cells, kitty `a=p` placement bursts, and text inserted over
//!   images (all through the byte path)
//! - Sustained output at the default 10,000-row scrollback capacity
//!   (`handle_incoming_data()` with every line feed evicting a row)
//! - The flood pipeline: 4 KiB `seq` chunks through `handle_incoming_data()`
//!   in batches of 64 and 1, each batch followed by one `build_snapshot()`,
//!   and in batches of 1 above a pinned last line, with the reflow log full
//! - Cutting the scrollback search corpus (`search_corpus()`) from live,
//!   compacted and compressed scrollback
//! - Sixel decoding (`parse_sixel()`) of a 400x300 image
//! - Key-event encoding (`KeyEvent::encode`) over a representative key mix and
//!   over a mix exercising every kitty-keyboard flag
//!
//! Every `build_snapshot()` fixture measures the steady state: its setup
//! resize's reflow is acknowledged, as the GUI does on its next frame, so
//! snapshots carry no reflow log. `build_snapshot_80x24_clean_pending_reflow`
//! is the one exception and isolates the cost while a reflow is unacknowledged.

// Benchmark harness, not production code: unwrap/expect on setup is acceptable.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use criterion::measurement::WallTime;
use criterion::{
    BatchSize, BenchmarkGroup, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main,
};
use freminal_common::buffer_states::{
    modes::{
        application_escape_key::ApplicationEscapeKey, decanm::Decanm, decbkm::Decbkm,
        decckm::Decckm, keypad::KeypadMode, lnm::Lnm, meta_sends_escape::MetaSendsEscape,
        s8c1t::S8c1t,
    },
    sixel::parse_sixel,
    tchar::TChar,
};
use freminal_terminal_emulator::{
    MAX_REFLOW_LOG_ENTRIES, ReflowGeneration,
    ansi::FreminalAnsiParser,
    hints::{HintPresence, HintSearch, HintTarget, MAX_HINT_ADDRESS_BYTES, find_hints, presences},
    input::{
        EncodeModes, FunctionKeyNumber, FunctionalKey, KeyEvent, KeyEventType, KeyId, KeyModifiers,
        KeypadKey, TerminalInputPayload, TextKey,
    },
    interface::TerminalEmulator,
    snapshot::TerminalSnapshot,
    state::internal::TerminalState,
    terminal_handler::ReclaimTrigger,
};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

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
// Payloads
// ---------------------------------------------------------------

/// 4 096 bytes of plain ASCII text with no escape sequences.
fn plain_text_payload() -> Vec<u8> {
    let line = b"Hello, world! This is a plain ASCII line with no escapes.\n";
    let mut out = Vec::with_capacity(4096);
    while out.len() < 4096 {
        let remaining = 4096 - out.len();
        out.extend_from_slice(&line[..line.len().min(remaining)]);
    }
    out.truncate(4096);
    out
}

/// ~4 KB payload dense with SGR color-change escape sequences.
/// Each segment is: ESC[38;2;R;G;Bm + 8 ASCII chars.
fn sgr_heavy_payload() -> Vec<u8> {
    let mut out = Vec::with_capacity(4096);
    let colors: &[(u8, u8, u8)] = &[
        (255, 0, 0),
        (0, 255, 0),
        (0, 0, 255),
        (255, 255, 0),
        (0, 255, 255),
        (255, 0, 255),
        (128, 128, 0),
        (0, 128, 128),
    ];
    let mut i = 0usize;
    while out.len() < 4096 {
        let (r, g, b) = colors[i % colors.len()];
        let esc = format!("\x1b[38;2;{r};{g};{b}m");
        out.extend_from_slice(esc.as_bytes());
        out.extend_from_slice(b"abcdefgh");
        i += 1;
    }
    out
}

/// ~4 KB payload dense with indexed-colour SGR sequences.
/// Each segment is: ESC[38;5;Nm ESC[48;5;Mm + 8 ASCII chars, where N cycles
/// 0..=255 with stride 1 and M cycles 0..=255 with stride 7 (coprime with
/// 256, so M visits every index but out of phase with N).
/// Same total size as `sgr_heavy_payload` (loop-until-4096, may overshoot by
/// less than one segment).
fn sgr_indexed_payload() -> Vec<u8> {
    let mut out = Vec::with_capacity(4096);
    let mut i = 0usize;
    while out.len() < 4096 {
        let n = i % 256;
        let m = (i * 7) % 256;
        let esc = format!("\x1b[38;5;{n}m\x1b[48;5;{m}m");
        out.extend_from_slice(esc.as_bytes());
        out.extend_from_slice(b"abcdefgh");
        i += 1;
    }
    out
}

/// ~4 KB payload simulating a TUI screen draw: ESC[row;colH + line data.
fn cup_writes_payload(width: usize, height: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for row in 1..=height {
        let esc = format!("\x1b[{row};1H");
        out.extend_from_slice(esc.as_bytes());
        let line: Vec<u8> = (0..width)
            .map(|i| b'a' + u8::try_from(i % 26).unwrap())
            .collect();
        out.extend_from_slice(&line);
    }
    out
}

/// Bursty payload: 10 small chunks (< 100 bytes) followed by one 4 096-byte chunk.
fn bursty_payload() -> Vec<Vec<u8>> {
    let mut chunks = Vec::new();
    // 10 small chunks
    for i in 0u8..10 {
        let small: Vec<u8> = (0..usize::from((i % 7) + 3))
            .map(|j| b'a' + u8::try_from((usize::from(i) + j) % 26).unwrap())
            .collect();
        chunks.push(small);
    }
    // one large chunk
    chunks.push(plain_text_payload());
    chunks
}

// ---------------------------------------------------------------
// Non-ASCII corpora
//
// The same text families as the ASCII payloads above, in UTF-8, so the parser
// and handler are measured on multi-byte, wide and multi-scalar graphemes.
// ---------------------------------------------------------------

/// The non-ASCII text families the benchmarks exercise alongside the ASCII
/// payloads. Every grapheme cluster in every family is at most 16 UTF-8 bytes
/// (the inline capacity of `TChar::Utf8`); a longer cluster would make the
/// handler drop the whole chunk and the workload would measure nothing. A corpus is lines of ASCII spaces and
/// `\n` between non-ASCII words, the same shape as the ASCII payload.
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

    /// The fixed text a payload repeats.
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
/// least once), as UTF-8 bytes ending on a line boundary.
fn non_ascii_payload(kind: NonAsciiCorpus, target_bytes: usize) -> Vec<u8> {
    let seed = kind.seed();
    let text = seed.repeat((target_bytes / seed.len()).max(1));
    text.into_bytes()
}

/// A screen's worth of `non_ascii_payload` text with CR LF line ends, so each
/// line starts at column 0 and the visible window fills the way a real
/// program's output does.
fn non_ascii_screen_payload(kind: NonAsciiCorpus) -> Vec<u8> {
    let text = String::from_utf8(non_ascii_payload(kind, 4096))
        .expect("a payload built from a str is valid UTF-8");
    text.replace('\n', "\r\n").into_bytes()
}

/// Verify (once, outside timing) that feeding `payload` leaves non-ASCII cells
/// in the visible buffer, so a benchmark built on it measures real text.
fn assert_payload_inserts_text(payload: &[u8]) {
    let mut emulator = TerminalEmulator::dummy_for_bench();
    emulator.internal.set_win_size(80, 24, 8, 16);
    emulator.internal.handle_incoming_data(payload);
    let (chars, _, _, _) = emulator
        .internal
        .handler
        .buffer_mut()
        .visible_as_tchars_and_tags(0);
    assert!(
        chars.iter().any(|t| matches!(t, TChar::Utf8(..))),
        "non-ASCII payload must insert multi-byte cells"
    );
}

// ---------------------------------------------------------------
// Real-world colored scrollback corpora (memory bench)
//
// These generate authentic ANSI byte streams that are fed through the REAL
// parser (`handle_incoming_data`), so the resulting `FormatTag`s are produced
// exactly as they would be from a live shell — not hand-constructed. They
// model realistic developer output where formatting is *sparse-to-moderate*
// (a few SGR runs per line), which is the common case scrollback compaction
// targets, as opposed to the synthetic `high_entropy_colored` worst case in
// the freminal-buffer harness.
// ---------------------------------------------------------------

/// SGR reset.
const SGR_RESET: &str = "\x1b[0m";

/// Colored build/compiler-style output (cargo/gcc flavour): mostly-default
/// lines with sparse SGR bursts — bold paths, red `error`, yellow `warning`,
/// green `ok`/`Compiling`, dim notes. A realistic dev scrollback: the majority
/// of lines carry only one or two format runs.
fn build_output_payload(lines: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(lines * 80);
    for i in 0..lines {
        let line = match i % 8 {
            0 => format!("\x1b[1;32m   Compiling\x1b[0m freminal-buffer v0.11.2 (crate {i})"),
            1 => format!("\x1b[1;32m   Compiling\x1b[0m freminal-common v0.11.2 (crate {i})"),
            2 => format!("\x1b[1;33mwarning\x1b[0m: unused variable: \x1b[1m`tmp_{i}`\x1b[0m"),
            3 => format!(
                "  \x1b[1;34m-->\x1b[0m src/buffer/mod.rs:{}:{}",
                i % 900,
                i % 80
            ),
            4 => format!("\x1b[1;31merror[E0308]\x1b[0m: mismatched types in expr {i}"),
            5 => "   |".to_string(),
            6 => format!("   = \x1b[1mnote\x1b[0m: expected `usize`, found `u32` (site {i})"),
            _ => format!("    Finished dev [unoptimized + debuginfo] target(s) in {i}.0s"),
        };
        out.extend_from_slice(line.as_bytes());
        out.extend_from_slice(SGR_RESET.as_bytes());
        out.extend_from_slice(b"\r\n");
    }
    out
}

/// `ls --color` / `eza`-style colored file listing: each filename colored by
/// type (blue dirs, green executables, cyan symlinks, default regular files),
/// a few runs per line. Common interactive output that lands in scrollback.
fn ls_color_payload(lines: usize) -> Vec<u8> {
    // (sgr, name-suffix) by "file type"
    let kinds: &[(&str, &str)] = &[
        ("\x1b[1;34m", "/"), // directory (bold blue)
        ("\x1b[1;32m", "*"), // executable (bold green)
        ("\x1b[1;36m", "@"), // symlink (bold cyan)
        ("\x1b[0m", ""),     // regular file (default)
        ("\x1b[0m", ""),     // regular file (default) — weight toward plain
    ];
    let mut out = Vec::with_capacity(lines * 80);
    for i in 0..lines {
        // 4 colored entries per line, like a wide `ls` listing.
        for col in 0..4 {
            let (sgr, suffix) = kinds[(i + col) % kinds.len()];
            let entry = format!("{sgr}entry_{i}_{col}{suffix}\x1b[0m  ");
            out.extend_from_slice(entry.as_bytes());
        }
        out.extend_from_slice(b"\r\n");
    }
    out
}

// ---------------------------------------------------------------
// bench_parse_plain_text
// ---------------------------------------------------------------
fn bench_parse_plain_text(c: &mut Criterion) {
    let payload = plain_text_payload();

    let mut group = c.benchmark_group("bench_parse_plain_text");
    group.throughput(Throughput::Bytes(payload.len() as u64));

    group.bench_function(BenchmarkId::new("parser_push", payload.len()), |b| {
        b.iter_batched(
            FreminalAnsiParser::new,
            |mut parser| {
                std::hint::black_box(parser.push(&payload));
            },
            BatchSize::SmallInput,
        );
    });

    // Non-ASCII workloads: the same ~4 KB parser pass over each corpus.
    for kind in NonAsciiCorpus::ALL {
        let non_ascii = non_ascii_payload(kind, 4096);
        group.throughput(Throughput::Bytes(
            conv2::ConvUtil::value_as::<u64>(non_ascii.len()).unwrap(),
        ));

        group.bench_function(
            BenchmarkId::new(format!("parser_push_{}", kind.label()), non_ascii.len()),
            |b| {
                b.iter_batched(
                    FreminalAnsiParser::new,
                    |mut parser| {
                        std::hint::black_box(parser.push(&non_ascii));
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_sgr_heavy
// ---------------------------------------------------------------
fn bench_parse_sgr_heavy(c: &mut Criterion) {
    let payload = sgr_heavy_payload();

    let mut group = c.benchmark_group("bench_parse_sgr_heavy");
    group.throughput(Throughput::Bytes(payload.len() as u64));

    group.bench_function(BenchmarkId::new("parser_push_sgr", payload.len()), |b| {
        b.iter_batched(
            FreminalAnsiParser::new,
            |mut parser| {
                std::hint::black_box(parser.push(&payload));
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_sgr_indexed
// ---------------------------------------------------------------
fn bench_parse_sgr_indexed(c: &mut Criterion) {
    let payload = sgr_indexed_payload();

    let mut group = c.benchmark_group("bench_parse_sgr_indexed");
    group.throughput(Throughput::Bytes(payload.len() as u64));

    group.bench_function(BenchmarkId::new("parser_push_sgr", payload.len()), |b| {
        b.iter_batched(
            FreminalAnsiParser::new,
            |mut parser| {
                std::hint::black_box(parser.push(&payload));
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_sgr_decorations
// ---------------------------------------------------------------

/// Columns of the decoration screen.
const SGR_DECO_COLS: usize = 80;
/// Rows of the decoration screen.
const SGR_DECO_ROWS: usize = 24;
/// Characters printed under each SGR run.
const SGR_DECO_RUN_LEN: usize = 8;

/// Each decoration SGR the screen cycles through, paired with the sequence
/// that switches it off again. Codes are fed as bytes only, so the same
/// source runs against any attribute-storage layout behind the parser.
const SGR_DECO_RUNS: [(&str, &str); 24] = [
    ("1", "22"),
    ("2", "22"),
    ("3", "23"),
    ("4:1", "24"),
    ("4:2", "24"),
    ("4:3", "24"),
    ("4:4", "24"),
    ("4:5", "24"),
    ("5", "25"),
    ("9", "29"),
    ("21", "24"),
    ("51", "54"),
    ("52", "54"),
    ("53", "55"),
    ("60", "65"),
    ("61", "65"),
    ("62", "65"),
    ("63", "65"),
    ("64", "65"),
    ("73", "75"),
    ("74", "75"),
    ("75", "0"),
    ("1;3;4:3;9", "0"),
    ("53;62;74", "0"),
];

/// One 80x24 screen, a few KB, whose runs cycle through the decoration SGR
/// codes and their resets, with an occasional `SGR 0`.
fn sgr_decorations_payload() -> Vec<u8> {
    let mut out = Vec::with_capacity(8192);
    let mut seg = 0usize;
    for row in 1..=SGR_DECO_ROWS {
        out.extend_from_slice(format!("\x1b[{row};1H").as_bytes());
        let mut col = 0;
        while col < SGR_DECO_COLS {
            let (on, off) = SGR_DECO_RUNS[seg % SGR_DECO_RUNS.len()];
            out.extend_from_slice(format!("\x1b[{on}m").as_bytes());
            for _ in 0..SGR_DECO_RUN_LEN.min(SGR_DECO_COLS - col) {
                out.push(b'a' + u8::try_from(col % 26).unwrap_or(0));
                col += 1;
            }
            out.extend_from_slice(format!("\x1b[{off}m").as_bytes());
            if seg.is_multiple_of(7) {
                out.extend_from_slice(b"\x1b[0m");
            }
            seg += 1;
        }
    }
    out
}

/// Parse and handle a screen of decoration SGR runs (bold through
/// ideogram and super/subscript codes) through `handle_incoming_data`.
fn bench_parse_sgr_decorations(c: &mut Criterion) {
    let payload = sgr_decorations_payload();

    let mut group = c.benchmark_group("bench_parse_sgr_decorations");
    group.throughput(Throughput::Bytes(
        conv2::ConvUtil::value_as::<u64>(payload.len()).unwrap(),
    ));

    group.bench_function(
        BenchmarkId::new("handle_incoming_data", payload.len()),
        |b| {
            b.iter_batched(
                TerminalState::default,
                // The state is returned so Criterion drops it after timing.
                |mut state| {
                    state.handle_incoming_data(&payload);
                    state
                },
                BatchSize::SmallInput,
            );
        },
    );

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_osc9
// ---------------------------------------------------------------
fn bench_parse_osc9(c: &mut Criterion) {
    let payloads: &[(&str, &[u8])] = &[
        ("notification", b"\x1b]9;Build finished\x1b\\"),
        ("progress", b"\x1b]9;4;1;50\x1b\\"),
    ];

    let mut group = c.benchmark_group("bench_parse_osc9");
    for &(name, payload) in payloads {
        group.throughput(Throughput::Bytes(payload.len() as u64));
        group.bench_with_input(
            BenchmarkId::new("parser_push", name),
            payload,
            |b, payload| {
                b.iter_batched(
                    FreminalAnsiParser::new,
                    |mut parser| {
                        std::hint::black_box(parser.push(payload));
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }
    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_kitty_apc_chunks
// ---------------------------------------------------------------

/// Number of 4096-byte chunks in the kitty graphics APC stream.
const KITTY_APC_CHUNK_COUNT: usize = 16;
/// Base64 payload bytes per chunk (kitty's maximum chunk size).
const KITTY_APC_CHUNK_PAYLOAD: usize = 4096;

/// A chunked kitty graphics transmission: `KITTY_APC_CHUNK_COUNT` APC
/// sequences, each `ESC _ G <control> ; <4096 bytes of base64> ESC \`. Every
/// chunk but the last carries `m=1`; the last carries `m=0`.
fn kitty_apc_chunks_payload() -> Vec<u8> {
    let mut payload = Vec::with_capacity(KITTY_APC_CHUNK_COUNT * (KITTY_APC_CHUNK_PAYLOAD + 32));
    for i in 0..KITTY_APC_CHUNK_COUNT {
        // `m=1` means more chunks follow; `m=0` marks the final chunk.
        // (`i32::from(bool)` is the form clippy::bool_to_int_with_if requires.)
        let more = i32::from(i + 1 != KITTY_APC_CHUNK_COUNT);
        payload.extend_from_slice(b"\x1b_Ga=t,f=100,i=1,m=");
        payload.extend_from_slice(more.to_string().as_bytes());
        payload.push(b';');
        payload.extend(std::iter::repeat_n(b'A', KITTY_APC_CHUNK_PAYLOAD));
        payload.extend_from_slice(b"\x1b\\");
    }
    payload
}

fn bench_parse_kitty_apc_chunks(c: &mut Criterion) {
    let payload = kitty_apc_chunks_payload();

    let mut group = c.benchmark_group("bench_parse_kitty_apc_chunks");
    group.throughput(Throughput::Bytes(
        u64::try_from(payload.len()).unwrap_or(u64::MAX),
    ));

    group.bench_function(BenchmarkId::new("parser_push", payload.len()), |b| {
        b.iter_batched(
            FreminalAnsiParser::new,
            |mut parser| {
                std::hint::black_box(parser.push(&payload));
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_osc_heavy
// ---------------------------------------------------------------

/// Number of hyperlinked file names in the `hyperlinks` corpus.
const OSC_HYPERLINK_LINES: usize = 2000;
/// Number of shell prompt/command cycles in the `prompts` corpus.
const OSC_PROMPT_CYCLES: usize = 500;
/// Number of OSC 21 set/query/reset cycles in the `transparent_colours` corpus.
const OSC_TRANSPARENT_CYCLES: usize = 500;

/// `ls --hyperlink`-style output: each line wraps a file name in an OSC 8
/// open/close pair, terminated with ST.
fn osc_hyperlinks_payload() -> Vec<u8> {
    let mut payload = Vec::with_capacity(OSC_HYPERLINK_LINES * 80);
    for i in 0..OSC_HYPERLINK_LINES {
        let name = format!("file_{i:04}.txt");
        payload.extend_from_slice(b"\x1b]8;;file:///home/user/dir/");
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(b"\x1b\\");
        payload.extend_from_slice(name.as_bytes());
        payload.extend_from_slice(b"\x1b]8;;\x1b\\\r\n");
    }
    payload
}

/// Shell-integration output: each cycle emits OSC 133 prompt/command/finish
/// marks, an OSC 2 title and an OSC 7 working directory, BEL-terminated,
/// around a prompt line and three lines of plain command output.
fn osc_prompts_payload() -> Vec<u8> {
    let mut payload = Vec::with_capacity(OSC_PROMPT_CYCLES * 220);
    for _ in 0..OSC_PROMPT_CYCLES {
        payload.extend_from_slice(b"\x1b]133;A;freminal=1\x07");
        payload.extend_from_slice(b"\x1b]2;user@host: ~/dir\x07");
        payload.extend_from_slice(b"\x1b]7;file://host/home/user/dir\x07");
        payload.extend_from_slice(b"user@host ~/dir $ ls\r\n");
        payload.extend_from_slice(b"\x1b]133;C\x07");
        payload.extend_from_slice(b"first line of command output\r\n");
        payload.extend_from_slice(b"second line of command output\r\n");
        payload.extend_from_slice(b"third line of command output\r\n");
        payload.extend_from_slice(b"\x1b]133;D;0\x07");
    }
    payload
}

/// Colour-control output: each cycle emits an OSC 21 that sets two
/// transparent-background keys, one that queries one key and resets another,
/// and one that sets a key with a negative opacity, cycling the key index
/// over 1..=7, with ST and BEL terminators, between two short text lines.
fn osc_transparent_colours_payload() -> Vec<u8> {
    let mut payload = Vec::with_capacity(OSC_TRANSPARENT_CYCLES * 280);
    for i in 0..OSC_TRANSPARENT_CYCLES {
        let a = i % 7 + 1;
        let b = (i + 1) % 7 + 1;
        let c = (i + 2) % 7 + 1;
        let set = format!(
            "\x1b]21;transparent_background_color{a}=red@0.5;transparent_background_color{b}=#00ff00\x1b\\"
        );
        let query = format!(
            "\x1b]21;transparent_background_color{a}=?;transparent_background_color{c}\x07"
        );
        let negative = format!("\x1b]21;transparent_background_color{c}=rgb:12/34/56@-1\x1b\\");
        payload.extend_from_slice(set.as_bytes());
        payload.extend_from_slice(b"first line of plain output\r\n");
        payload.extend_from_slice(query.as_bytes());
        payload.extend_from_slice(b"second line of plain output\r\n");
        payload.extend_from_slice(negative.as_bytes());
    }
    payload
}

fn bench_parse_osc_heavy(c: &mut Criterion) {
    let corpora = [
        ("hyperlinks", osc_hyperlinks_payload()),
        ("prompts", osc_prompts_payload()),
        ("transparent_colours", osc_transparent_colours_payload()),
    ];

    let mut group = c.benchmark_group("bench_parse_osc_heavy");
    for (name, payload) in &corpora {
        group.throughput(Throughput::Bytes(
            u64::try_from(payload.len()).unwrap_or(u64::MAX),
        ));
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            b.iter_batched(
                FreminalAnsiParser::new,
                |mut parser| {
                    std::hint::black_box(parser.push(payload));
                },
                BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_osc_bulk
// ---------------------------------------------------------------

/// Base64 bytes in the large OSC 52 body.
const OSC_BULK_1MIB: usize = 1024 * 1024;
/// Number of OSC 5113 data packets in the `osc5113_packets` stream.
const OSC_BULK_PACKETS: usize = 64;
/// Base64 bytes per OSC 5113 data packet: unpadded base64 of exactly
/// `MAX_FT_DATA_BYTES` (4096) decoded bytes, so each packet is a valid,
/// full-size data chunk rather than one the decoder rejects as over the cap.
const OSC_BULK_PACKET_BODY: usize = 5462;
/// Number of OSC 2 titles in the `osc2_utf8_titles` stream.
const OSC_BULK_TITLES: usize = 2000;
/// Exact byte length of each OSC 2 title body.
const OSC_BULK_TITLE_LEN: usize = 200;
/// Body size of the over-cap OSC 2 sequence (the parser drops it).
const OSC_BULK_OVERSIZE: usize = 4 * 1024 * 1024;
/// Read size for the chunked-feed variant.
const OSC_BULK_READ_SIZE: usize = 4096;

/// `len` deterministic bytes drawn from the base64 alphabet `A-Za-z0-9+/`.
fn base64_body(len: usize) -> Vec<u8> {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    (0..len).map(|i| ALPHABET[(i * 7 + i / 64) % 64]).collect()
}

/// One OSC 52 clipboard write of 1 MiB of base64, `ESC \`-terminated.
fn osc52_1mib_payload() -> Vec<u8> {
    let mut payload = Vec::with_capacity(OSC_BULK_1MIB + 16);
    payload.extend_from_slice(b"\x1b]52;c;");
    payload.extend_from_slice(&base64_body(OSC_BULK_1MIB));
    payload.extend_from_slice(b"\x1b\\");
    payload
}

/// A file-transfer stream: `OSC_BULK_PACKETS` OSC 5113 data packets, each
/// carrying `OSC_BULK_PACKET_BODY` bytes of base64, `ESC \`-terminated.
fn osc5113_packets_payload() -> Vec<u8> {
    let body = base64_body(OSC_BULK_PACKET_BODY);
    let mut payload = Vec::with_capacity(OSC_BULK_PACKETS * (OSC_BULK_PACKET_BODY + 40));
    for i in 0..OSC_BULK_PACKETS {
        payload.extend_from_slice(format!("\x1b]5113;ac=data;id=t{i};d=").as_bytes());
        payload.extend_from_slice(&body);
        payload.extend_from_slice(b"\x1b\\");
    }
    payload
}

/// A title body of exactly `OSC_BULK_TITLE_LEN` bytes of valid UTF-8 mixing
/// CJK, accented Latin and ASCII: a repeated sample cut at a char boundary,
/// then padded with ASCII.
fn utf8_title_body() -> String {
    let sample = "日本語のタイトル café déjà vu naïve ascii title ";
    let mut text = sample.repeat(OSC_BULK_TITLE_LEN / sample.len() + 2);
    let mut cut = OSC_BULK_TITLE_LEN;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    text.truncate(cut);
    while text.len() < OSC_BULK_TITLE_LEN {
        text.push('x');
    }
    text
}

/// `OSC_BULK_TITLES` OSC 2 window titles of 200 UTF-8 bytes, BEL-terminated.
fn osc2_utf8_titles_payload() -> Vec<u8> {
    let title = utf8_title_body();
    let mut payload = Vec::with_capacity(OSC_BULK_TITLES * (OSC_BULK_TITLE_LEN + 8));
    for _ in 0..OSC_BULK_TITLES {
        payload.extend_from_slice(b"\x1b]2;");
        payload.extend_from_slice(title.as_bytes());
        payload.push(0x07);
    }
    payload
}

/// The same titles under S8C1T: `ESC SP G` first, then each title introduced by
/// the 8-bit OSC (0x9D) and ended by the 8-bit ST (0x9C). The CJK text has
/// UTF-8 continuation bytes in `0x80..=0xBF`, 0x9C among them, which must stay
/// text and not end the title early.
fn osc2_utf8_titles_s8c1t_payload() -> Vec<u8> {
    let title = utf8_title_body();
    let mut payload = Vec::with_capacity(OSC_BULK_TITLES * (OSC_BULK_TITLE_LEN + 8));
    payload.extend_from_slice(b"\x1b G");
    for _ in 0..OSC_BULK_TITLES {
        payload.extend_from_slice(b"\x9d2;");
        payload.extend_from_slice(title.as_bytes());
        payload.push(0x9C);
    }
    payload
}

/// Check, once and outside the timed region, that the 8-bit stream parses as
/// `OSC_BULK_TITLES` whole titles.
fn assert_s8c1t_titles_parse(payload: &[u8]) {
    use freminal_common::buffer_states::{osc::AnsiOscType, terminal_output::TerminalOutput};
    let titles = FreminalAnsiParser::new()
        .push(payload)
        .iter()
        .filter(|o| matches!(o, TerminalOutput::OscResponse(AnsiOscType::SetTitleBar(_))))
        .count();
    assert_eq!(titles, OSC_BULK_TITLES, "the 8-bit title stream must parse");
}

/// The 1 MiB OSC 52 write under S8C1T: `ESC SP G` first, then the 8-bit OSC
/// (0x9D) introducer and the 8-bit ST (0x9C) terminator.
fn osc52_s8c1t_payload() -> Vec<u8> {
    let mut payload = Vec::with_capacity(OSC_BULK_1MIB + 16);
    payload.extend_from_slice(b"\x1b G");
    payload.push(0x9D);
    payload.extend_from_slice(b"52;c;");
    payload.extend_from_slice(&base64_body(OSC_BULK_1MIB));
    payload.push(0x9C);
    payload
}

/// An OSC 2 body of 4 MiB, over the parser's OSC size cap, BEL-terminated.
fn osc_oversize_payload() -> Vec<u8> {
    let mut payload = Vec::with_capacity(OSC_BULK_OVERSIZE + 8);
    payload.extend_from_slice(b"\x1b]2;");
    payload.extend_from_slice(&base64_body(OSC_BULK_OVERSIZE));
    payload.push(0x07);
    payload
}

fn bench_parse_osc_bulk(c: &mut Criterion) {
    let osc52 = osc52_1mib_payload();
    let titles_s8c1t = osc2_utf8_titles_s8c1t_payload();
    assert_s8c1t_titles_parse(&titles_s8c1t);
    let whole_stream = [
        ("osc52_1mib", osc52.clone()),
        ("osc5113_packets", osc5113_packets_payload()),
        ("osc2_utf8_titles", osc2_utf8_titles_payload()),
        ("osc2_utf8_titles_s8c1t", titles_s8c1t),
        ("osc52_s8c1t", osc52_s8c1t_payload()),
        ("osc_oversize_4mib", osc_oversize_payload()),
    ];

    let mut group = c.benchmark_group("bench_parse_osc_bulk");
    for (name, payload) in &whole_stream {
        group.throughput(Throughput::Bytes(
            u64::try_from(payload.len()).unwrap_or(u64::MAX),
        ));
        group.bench_function(BenchmarkId::from_parameter(name), |b| {
            b.iter_batched(
                FreminalAnsiParser::new,
                |mut parser| {
                    std::hint::black_box(parser.push(payload));
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.throughput(Throughput::Bytes(
        u64::try_from(osc52.len()).unwrap_or(u64::MAX),
    ));
    group.bench_function(BenchmarkId::from_parameter("osc52_1mib_reads_4096"), |b| {
        b.iter_batched(
            FreminalAnsiParser::new,
            |mut parser| {
                for read in osc52.chunks(OSC_BULK_READ_SIZE) {
                    std::hint::black_box(parser.push(read));
                }
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_sixel — Sixel decoder on a realistic 400x300 image
// ---------------------------------------------------------------

/// Inner DCS content (`P1;P2;P3 q <data>`) for a deterministic 400x300 sixel
/// image: raster attributes, 16 colour registers, and 50 bands each drawn with
/// four colour passes mixing literal sixel characters and `!` repeats.
fn sixel_400x300_payload() -> Vec<u8> {
    let width = 400usize;
    let height = 300usize;
    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(b"0;0;0q");
    out.extend_from_slice(format!("\"1;1;{width};{height}").as_bytes());
    for idx in 0..16u32 {
        let r = (idx * 6) % 101;
        let g = (idx * 11) % 101;
        let b = (idx * 17) % 101;
        out.extend_from_slice(format!("#{idx};2;{r};{g};{b}").as_bytes());
    }
    for band in 0..(height / 6) {
        for pass in 0..4usize {
            let colour = (band + pass * 3) % 16;
            out.extend_from_slice(format!("#{colour}").as_bytes());
            let mut x = 0usize;
            let mut step = 0usize;
            while x < width {
                // Deterministic pattern: alternate literal columns and repeats.
                let ch =
                    u8::try_from(0x3F + ((band * 7 + pass * 13 + step * 5) % 64)).unwrap_or(b'~');
                if step.is_multiple_of(3) {
                    let run = (5 + (step * 11 + band) % 24).min(width - x);
                    out.extend_from_slice(format!("!{run}").as_bytes());
                    out.push(ch);
                    x += run;
                } else {
                    out.push(ch);
                    x += 1;
                }
                step += 1;
            }
            out.push(b'$');
        }
        out.push(b'-');
    }
    out
}

fn bench_parse_sixel(c: &mut Criterion) {
    let payload = sixel_400x300_payload();

    let mut group = c.benchmark_group("bench_parse_sixel");
    group.throughput(Throughput::Bytes(
        u64::try_from(payload.len()).unwrap_or(u64::MAX),
    ));

    group.bench_function("400x300", |b| {
        b.iter(|| {
            std::hint::black_box(parse_sixel(std::hint::black_box(&payload)));
        });
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_encode_key — key-event encoding
// ---------------------------------------------------------------

/// The modes `KeyEvent::encode` is benchmarked under, with `kitty_keyboard_flags` set.
const fn encode_modes(kitty_keyboard_flags: u32) -> EncodeModes {
    EncodeModes {
        cursor_key_app_mode: Decckm::Ansi,
        keypad_app_mode: KeypadMode::Numeric,
        modify_other_keys: 0,
        application_escape_key: ApplicationEscapeKey::Reset,
        backarrow_sends_bs: Decbkm::BackarrowSendsDel,
        line_feed_mode: Lnm::LineFeed,
        s8c1t: S8c1t::SevenBit,
        kitty_keyboard_flags,
        meta_sends_escape: MetaSendsEscape::Set,
        vt52: Decanm::Ansi,
    }
}

fn text_event(c: char, mods: KeyModifiers, event: KeyEventType, text: Option<&str>) -> KeyEvent {
    KeyEvent {
        key: KeyId::Text(TextKey {
            unshifted: c,
            shifted: None,
            base_layout: None,
        }),
        mods,
        event,
        text: text.map(Into::into),
    }
}

const fn functional_event(key: FunctionalKey, mods: KeyModifiers, event: KeyEventType) -> KeyEvent {
    KeyEvent {
        key: KeyId::Functional(key),
        mods,
        event,
        text: None,
    }
}

const fn function_key(n: u8) -> FunctionalKey {
    FunctionalKey::F(FunctionKeyNumber::new(n).unwrap())
}

/// A representative key mix: printable and control keys, arrows, Home/End, the
/// `CSI ~` keys, and function keys in the SS3 and CSI forms.
fn event_mix() -> Vec<KeyEvent> {
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::NONE
    };
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::NONE
    };
    let none = KeyModifiers::NONE;
    let press = KeyEventType::Press;
    vec![
        text_event('a', none, press, Some("a")),
        text_event('c', ctrl, press, None),
        functional_event(FunctionalKey::Enter, none, press),
        functional_event(FunctionalKey::Backspace, none, press),
        functional_event(FunctionalKey::Up, none, press),
        functional_event(FunctionalKey::Down, none, press),
        functional_event(FunctionalKey::Left, shift, press),
        functional_event(FunctionalKey::Home, none, press),
        functional_event(FunctionalKey::End, none, press),
        functional_event(FunctionalKey::Delete, none, press),
        functional_event(FunctionalKey::PageUp, shift, press),
        functional_event(function_key(1), none, press),
        functional_event(function_key(5), none, press),
        functional_event(function_key(9), shift, press),
    ]
}

/// A mix for every kitty-keyboard flag: modified text keys, every event type,
/// keypad keys, and events carrying associated text.
fn full_event_mix() -> Vec<KeyEvent> {
    let shift = KeyModifiers {
        shift: true,
        ..KeyModifiers::NONE
    };
    let ctrl = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::NONE
    };
    let alt = KeyModifiers {
        alt: true,
        ..KeyModifiers::NONE
    };
    let ctrl_shift = KeyModifiers {
        ctrl: true,
        shift: true,
        ..KeyModifiers::NONE
    };
    let none = KeyModifiers::NONE;
    let (press, repeat, release) = (
        KeyEventType::Press,
        KeyEventType::Repeat,
        KeyEventType::Release,
    );
    vec![
        text_event('a', none, press, Some("a")),
        text_event('a', shift, press, Some("A")),
        text_event('a', alt, press, Some("a")),
        text_event('c', ctrl, press, None),
        text_event('c', ctrl_shift, release, None),
        text_event('1', shift, repeat, Some("!")),
        text_event('e', none, press, Some("\u{e9}")),
        text_event('a', none, release, Some("a")),
        functional_event(FunctionalKey::Enter, none, press),
        functional_event(FunctionalKey::Tab, shift, press),
        functional_event(FunctionalKey::Escape, none, release),
        functional_event(FunctionalKey::Up, ctrl, repeat),
        functional_event(function_key(3), shift, release),
        functional_event(function_key(14), none, press),
        functional_event(FunctionalKey::Keypad(KeypadKey::Digit5), none, press),
        functional_event(FunctionalKey::Keypad(KeypadKey::Add), shift, repeat),
        functional_event(FunctionalKey::Keypad(KeypadKey::Enter), none, release),
        KeyEvent {
            key: KeyId::PureText,
            mods: none,
            event: press,
            text: Some("ab".into()),
        },
    ]
}

fn bench_encode_key(c: &mut Criterion) {
    let mix = event_mix();
    let full_mix = full_event_mix();
    let mut group = c.benchmark_group("bench_encode_key");

    // IDs are fixed so results stay comparable across encoder revisions.
    for (id, events, kitty_flags) in [
        ("legacy_mix", &mix, 0_u32),
        ("kkp_mix", &mix, 1_u32),
        ("kkp_full_mix", &full_mix, 31_u32),
    ] {
        let modes = encode_modes(kitty_flags);
        group.throughput(Throughput::Elements(
            u64::try_from(events.len()).unwrap_or(u64::MAX),
        ));
        group.bench_function(id, |b| {
            b.iter(|| {
                let mut total = 0_usize;
                for event in events {
                    let payload = std::hint::black_box(event).encode(&modes);
                    total += match payload {
                        TerminalInputPayload::Single(_) => 1,
                        TerminalInputPayload::Many(bytes) => bytes.len(),
                        TerminalInputPayload::Owned(bytes) => bytes.len(),
                    };
                }
                std::hint::black_box(total)
            });
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_cup_writes — parser + handler together
// ---------------------------------------------------------------
fn bench_parse_cup_writes(c: &mut Criterion) {
    let payload = cup_writes_payload(80, 24);

    let mut group = c.benchmark_group("bench_parse_cup_writes");
    group.throughput(Throughput::Bytes(payload.len() as u64));

    group.bench_function("parse_and_handle_80x24", |b| {
        b.iter_batched(
            || {
                let mut state = TerminalState::default();
                // Pre-resize to 80×24 so the handler dimensions match the payload.
                state.set_win_size(80, 24, 8, 16);
                state
            },
            |mut state| {
                let parsed = state.parser.push(&payload);
                state.handler.process_outputs(&parsed);
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_cursor_back — CUB through the parser and the handler
// ---------------------------------------------------------------

/// A CUB-heavy stream for default modes: 10 000 `CUF`/`CUB` pairs, then 1 000
/// pairs of `ESC[5D` / `ESC[5C`. Every cursor-back is on the common path,
/// reverse-wrap off.
fn cursor_back_payload() -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..10_000 {
        out.extend_from_slice(b"\x1b[C\x1b[D");
    }
    for _ in 0..1_000 {
        out.extend_from_slice(b"\x1b[5D\x1b[5C");
    }
    out
}

/// A CUB stream that walks up a soft-wrapped screen: 2 000 repetitions of a
/// jump to the bottom-right cell and a 500-column cursor back.
fn cursor_back_reverse_wrap_payload() -> Vec<u8> {
    let mut out = Vec::new();
    for _ in 0..2_000 {
        out.extend_from_slice(b"\x1b[24;80H\x1b[500D");
    }
    out
}

fn bench_parse_cursor_back(c: &mut Criterion) {
    let payload = cursor_back_payload();
    let wrap_payload = cursor_back_reverse_wrap_payload();

    let mut group = c.benchmark_group("bench_parse_cursor_back");

    group.throughput(Throughput::Bytes(payload.len() as u64));
    group.bench_function("default_modes_80x24", |b| {
        b.iter_batched_ref(
            || {
                let mut state = TerminalState::default();
                state.set_win_size(80, 24, 8, 16);
                state
            },
            |state| {
                state.handle_incoming_data(&payload);
            },
            BatchSize::SmallInput,
        );
    });

    group.throughput(Throughput::Bytes(wrap_payload.len() as u64));
    group.bench_function("reverse_wrap_45_soft_wrapped_80x24", |b| {
        b.iter_batched_ref(
            || {
                let mut state = TerminalState::default();
                state.set_win_size(80, 24, 8, 16);
                // `?45` on, then one soft-wrapped logical line that fills the
                // screen (80 x 24 characters, no newline).
                state.handle_incoming_data(b"\x1b[?45h");
                state.handle_incoming_data(&vec![b'x'; 80 * 24]);
                state
            },
            |state| {
                state.handle_incoming_data(&wrap_payload);
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_insert_mode — text written in insert mode (IRM)
// ---------------------------------------------------------------

/// Rows of the insert-mode screen.
const INSERT_ROWS: usize = 24;
/// ASCII characters inserted into each row, and the columns the wide insert
/// covers.
const INSERT_COLS_PER_ROW: usize = 20;
/// A wrapping insert's length in columns: this many full 80-column rows.
const INSERT_WRAP_ROWS: usize = 20;

/// The CUP that puts the cursor on column 11 of `row` (1-based).
fn insert_cup(row: usize) -> Vec<u8> {
    format!("\x1b[{row};11H").into_bytes()
}

/// For each row, a CUP to column 11 followed by `text`.
fn mid_row_insert_payload(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for row in 1..=INSERT_ROWS {
        out.extend_from_slice(&insert_cup(row));
        out.extend_from_slice(text.as_bytes());
    }
    out
}

/// `mid_row_insert_payload` split as a person types it: each CUP is one chunk
/// and every byte of `text` is a chunk of its own.
fn keystroke_insert_chunks(text: &str) -> Vec<Vec<u8>> {
    let mut chunks = Vec::new();
    for row in 1..=INSERT_ROWS {
        chunks.push(insert_cup(row));
        chunks.extend(text.bytes().map(|byte| vec![byte]));
    }
    chunks
}

/// An 80x24 state with `setup` applied. The bytes go through the parser and the
/// handler directly, not through `handle_incoming_data`: a Callgrind run counts
/// every call of that function, so only the measured work may make one.
fn insert_bench_state(setup: &[u8]) -> TerminalState {
    let mut state = TerminalState::default();
    state.set_win_size(80, 24, 8, 16);
    let parsed = state.parser.push(setup);
    state.handler.process_outputs(&parsed);
    state
}

/// Text written in insert mode (IRM) on an 80x24 screen.
///
/// - `mid_row_ascii`: ASCII inserted in the middle of 24 half-filled rows,
///   one run per row; nothing wraps or leaves the row.
/// - `mid_row_wide`: the same with two-column characters.
/// - `keystrokes_ascii`: `mid_row_ascii` delivered one byte per
///   `handle_incoming_data` call, so the per-call cost of a single inserted
///   character dominates.
/// - `wrapping_ascii` / `wrapping_wide`: one run 20 rows long on an empty
///   screen, with no newline, so the insert path has to wrap. Before
///   insert-mode text wrapped, the text stayed on one row and these two did
///   different work, so read them as absolute costs, not as a change across
///   that fix.
/// - `replace_mid_row_ascii`: `mid_row_ascii` with insert mode off, as the
///   control.
fn bench_parse_insert_mode(c: &mut Criterion) {
    let mut insert_fill = cup_writes_payload(40, INSERT_ROWS);
    let replace_fill = insert_fill.clone();
    insert_fill.extend_from_slice(b"\x1b[4h");
    let insert_empty = b"\x1b[4h".to_vec();

    let ascii = "x".repeat(INSERT_COLS_PER_ROW);
    let wide = "\u{4E2D}".repeat(INSERT_COLS_PER_ROW / 2);
    let mid_ascii = mid_row_insert_payload(&ascii);
    let mid_wide = mid_row_insert_payload(&wide);
    let wrapping_ascii = "x".repeat(80 * INSERT_WRAP_ROWS).into_bytes();
    let wrapping_wide = "\u{4E2D}".repeat(40 * INSERT_WRAP_ROWS).into_bytes();

    let mut group = c.benchmark_group("bench_parse_insert_mode");

    for (id, setup, payload) in [
        ("mid_row_ascii", &insert_fill, &mid_ascii),
        ("mid_row_wide", &insert_fill, &mid_wide),
        ("wrapping_ascii", &insert_empty, &wrapping_ascii),
        ("wrapping_wide", &insert_empty, &wrapping_wide),
        ("replace_mid_row_ascii", &replace_fill, &mid_ascii),
    ] {
        group.throughput(Throughput::Bytes(u64::try_from(payload.len()).unwrap()));
        group.bench_function(id, |b| {
            b.iter_batched_ref(
                || insert_bench_state(setup),
                |state| {
                    state.handle_incoming_data(payload);
                },
                BatchSize::SmallInput,
            );
        });
    }

    let keystrokes = keystroke_insert_chunks(&ascii);
    let keystroke_bytes: usize = keystrokes.iter().map(Vec::len).sum();
    group.throughput(Throughput::Bytes(u64::try_from(keystroke_bytes).unwrap()));
    group.bench_function("keystrokes_ascii", |b| {
        b.iter_batched_ref(
            || insert_bench_state(&insert_fill),
            |state| {
                for chunk in &keystrokes {
                    state.handle_incoming_data(chunk);
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_parse_bursty — bursty PTY output pattern
// ---------------------------------------------------------------
fn bench_parse_bursty(c: &mut Criterion) {
    let chunks = bursty_payload();
    let total_bytes: usize = chunks.iter().map(Vec::len).sum();

    let mut group = c.benchmark_group("bench_parse_bursty");
    group.throughput(Throughput::Bytes(total_bytes as u64));

    group.bench_function("bursty_10_small_plus_1_large", |b| {
        b.iter_batched(
            TerminalState::default,
            |mut state| {
                for chunk in &chunks {
                    let parsed = state.parser.push(chunk);
                    state.handler.process_outputs(&parsed);
                }
            },
            BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_handle_incoming_data — full path including UTF-8 reassembly
// ---------------------------------------------------------------
fn bench_handle_incoming_data(c: &mut Criterion) {
    let payload = plain_text_payload();

    let mut group = c.benchmark_group("bench_handle_incoming_data");
    group.throughput(Throughput::Bytes(payload.len() as u64));

    group.bench_function("handle_incoming_data_4096", |b| {
        b.iter_batched(
            TerminalState::default,
            |mut state| {
                state.handle_incoming_data(&payload);
            },
            BatchSize::SmallInput,
        );
    });

    // Non-ASCII workloads: the same ~4 KB feed over each corpus.
    for kind in NonAsciiCorpus::ALL {
        let non_ascii = non_ascii_payload(kind, 4096);
        assert_payload_inserts_text(&non_ascii);
        group.throughput(Throughput::Bytes(
            conv2::ConvUtil::value_as::<u64>(non_ascii.len()).unwrap(),
        ));

        group.bench_function(
            BenchmarkId::new(
                format!("handle_incoming_data_{}", kind.label()),
                non_ascii.len(),
            ),
            |b| {
                b.iter_batched(
                    TerminalState::default,
                    |mut state| {
                        state.handle_incoming_data(&non_ascii);
                    },
                    BatchSize::SmallInput,
                );
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_handle_sgr_indexed — handler-level cost of indexed-colour SGR
// ---------------------------------------------------------------
fn bench_handle_sgr_indexed(c: &mut Criterion) {
    let payload = sgr_indexed_payload();

    let mut group = c.benchmark_group("bench_handle_sgr_indexed");
    group.throughput(Throughput::Bytes(payload.len() as u64));

    group.bench_function(
        BenchmarkId::new("handle_incoming_data", payload.len()),
        |b| {
            b.iter_batched(
                TerminalState::default,
                |mut state| {
                    state.handle_incoming_data(&payload);
                },
                BatchSize::SmallInput,
            );
        },
    );

    group.finish();
}

// ---------------------------------------------------------------
// bench_handle_deccara — parse + handle of a rectangular attribute change
// ---------------------------------------------------------------

/// A DECCARA carrying 256 values: the four rectangle parameters followed by 252
/// attribute values, repeating `1`, `38;5;n` and `48;2;r;g;b` (1 + 3 + 5 = 9
/// values per cycle, 28 cycles).
fn deccara_max_params_payload() -> Vec<u8> {
    let mut values: Vec<String> = ["1", "1", "24", "80"].map(String::from).to_vec();
    for i in 0..28usize {
        values.push("1".to_owned());
        values.extend(["38".to_owned(), "5".to_owned(), (i * 9 % 256).to_string()]);
        values.extend([
            "48".to_owned(),
            "2".to_owned(),
            (i * 7 % 256).to_string(),
            (i * 11 % 256).to_string(),
            (i * 13 % 256).to_string(),
        ]);
    }
    assert_eq!(values.len(), 256, "payload must carry exactly 256 values");
    format!("\x1b[{}$r", values.join(";")).into_bytes()
}

/// An 80x24 screen of text where every cell carries a different foreground and
/// background, so no two neighbours share a tag and the attribute change's memo
/// never hits.
fn mixed_tag_fill() -> Vec<u8> {
    let mut fill = String::new();
    for i in 0..80 * 24usize {
        let letter = char::from(b'a' + u8::try_from(i % 26).unwrap());
        write!(
            fill,
            "\x1b[38;5;{};48;5;{}m{letter}",
            i % 256,
            (i / 3 + 1) % 256
        )
        .unwrap();
    }
    fill.push_str("\x1b[0m");
    fill.into_bytes()
}

// IDs: full_screen_one_attribute | max_params | max_params_mixed_tags. Each
// parses and handles one
// DECCARA on an 80x24 terminal already filled with text. The terminal is built
// fresh in untimed setup for every iteration, so the attribute change is never
// a no-op against already-changed cells, and it is returned so it is dropped
// outside the timed span.
fn bench_handle_deccara(c: &mut Criterion) {
    let fill: Vec<u8> = (0..80 * 24)
        .map(|i| b'a' + u8::try_from(i % 26).unwrap())
        .collect();
    let mixed_fill = mixed_tag_fill();
    let cases = [
        (
            "full_screen_one_attribute",
            b"\x1b[1;1;24;80;41$r".to_vec(),
            &fill,
        ),
        ("max_params", deccara_max_params_payload(), &fill),
        (
            "max_params_mixed_tags",
            deccara_max_params_payload(),
            &mixed_fill,
        ),
    ];

    let mut group = c.benchmark_group("bench_handle_deccara");

    for (name, payload, fill) in &cases {
        group.throughput(Throughput::Bytes(u64::try_from(payload.len()).unwrap()));
        group.bench_function(*name, |b| {
            b.iter_batched(
                || {
                    let mut state = TerminalState::default();
                    state.set_win_size(80, 24, 8, 16);
                    state.handle_incoming_data(fill);
                    state
                },
                |mut state| {
                    let parsed = state.parser.push(payload);
                    state.handler.process_outputs(&parsed);
                    state
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_data_and_format_for_gui — flatten cost on pre-populated handler
// ---------------------------------------------------------------
fn bench_data_and_format_for_gui(c: &mut Criterion) {
    // Pre-populate with a full 80×24 screen of content.
    let mut state = TerminalState::default();
    state.set_win_size(80, 24, 8, 16);
    let payload = cup_writes_payload(80, 24);
    let parsed = state.parser.push(&payload);
    state.handler.process_outputs(&parsed);

    let mut group = c.benchmark_group("bench_data_and_format_for_gui");
    group.throughput(Throughput::Elements((80 * 24) as u64));

    group.bench_function("flatten_80x24", |b| {
        b.iter(|| {
            std::hint::black_box(state.handler.data_and_format_data_for_gui(0));
        });
    });

    group.finish();
}

/// Put `emulator` into the steady state the GUI sees: the setup resize's
/// reflow is acknowledged, as the GUI does on its next frame, so snapshots
/// carry no reflow log.
///
/// Acknowledges the newest reflow generation straight from the handler and
/// asserts the log is empty afterwards. It builds no snapshot, so it neither
/// warms caches nor marks rows clean: a fixture's own snapshot builds are the
/// same with or without it. Call it from fixture setup, never from a timed
/// routine.
fn settle_setup_reflow(emulator: &mut TerminalEmulator) {
    let latest = emulator.internal.handler.reflow_log().latest();
    emulator.acknowledge_reflow(latest);
    assert!(
        emulator.internal.handler.reflow_log().is_empty(),
        "steady-state fixture must carry no reflow log"
    );
}

/// The partial-dirty path with a line erase as the edit, on a screen that is
/// one soft-wrapped line and on one of 24 separate lines. EL 2 on the middle
/// row ends its wrap onto the row below it, which only the first screen has.
/// The wrap onto the erased row itself stays.
fn bench_snapshot_after_el2(
    group: &mut criterion::BenchmarkGroup<criterion::measurement::WallTime>,
) {
    let text_row = [b'a'; 80];
    // EL 2 on screen row 11, counting from 0.
    let erase = b"\x1b[12;1H\x1b[2K";
    for (id, separator, join) in [
        (
            "build_snapshot_80x24_after_el2_wrapped",
            &b""[..],
            freminal_terminal_emulator::RowJoin::ContinueLogicalLine,
        ),
        (
            "build_snapshot_80x24_after_el2_unwrapped",
            &b"\r\n"[..],
            freminal_terminal_emulator::RowJoin::NewLogicalLine,
        ),
    ] {
        let screen = [&text_row[..]; 24].join(separator);
        let build = || {
            let mut emulator = TerminalEmulator::dummy_for_bench();
            emulator.internal.set_win_size(80, 24, 8, 16);
            emulator.internal.handle_incoming_data(&screen);
            // Warm the cache: mark all rows clean.
            let warm = emulator.build_snapshot();
            settle_setup_reflow(&mut emulator);
            (emulator, warm)
        };

        let (_, warm) = build();
        assert_eq!(warm.row_joins.len(), 24, "fixture must fill the screen");
        assert!(
            warm.row_joins[1..].iter().all(|row| *row == join),
            "fixture rows must be joined as the id says"
        );

        group.bench_function(id, |b| {
            // The emulator is borrowed and the snapshot returned, so that
            // dropping them is not timed.
            b.iter_batched_ref(
                || {
                    let (mut emulator, _) = build();
                    emulator.internal.handle_incoming_data(erase);
                    emulator
                },
                |emulator| std::hint::black_box(emulator.build_snapshot()),
                criterion::BatchSize::PerIteration,
            );
        });
    }
}

// ---------------------------------------------------------------
// bench_build_snapshot — snapshot production cost on pre-populated emulator
//
// Every fixture measures the steady state: its setup resize's reflow is
// acknowledged, as the GUI does on its next frame, so snapshots carry no
// reflow log. `build_snapshot_80x24_clean_pending_reflow` is the one
// exception.
//
//   build_snapshot_80x24_dirty
//     Measures the *dirty path*: every iteration re-marks all visible rows
//     as dirty (by re-processing the fill payload) before calling
//     `build_snapshot`.  This reflects the worst-case cost — a full screen
//     repaint after every PTY data batch.
//
//   build_snapshot_80x24_clean
//     Measures the *clean path*: `build_snapshot` is called on an emulator
//     whose rows are all clean (no mutation since the last snapshot).  This
//     reflects the typical cost when the PTY is idle and the GUI polls for
//     a fresh snapshot — the cached vectors are simply cloned.
//
//   build_snapshot_80x24_clean_pending_reflow
//     The clean path without the acknowledgement: every snapshot carries one
//     pending reflow entry, as between a resize and the GUI's next frame.
//
//   build_snapshot_80x24_after_el2_wrapped / _unwrapped
//     The partial-dirty path after EL 2 on one middle row, on a screen of one
//     soft-wrapped line (the erase ends one wrap) and on one of 24 lines.
//
//   build_snapshot_80x24_partial_dirty
//     Measures the *partial-dirty path*: exactly ONE visible row is dirtied
//     per sample (a single-character edit), then `build_snapshot` is called.
//     This is the "1-of-N rows changed" scenario. The
//     buffer flatten/merge step is now incremental: the
//     merge reuses the cached prefix strictly before the first dirty row and
//     only re-merges from that row onward, sharing the result via `Arc` with
//     the buffer's merge cache (no extra deep copy). At 80x24 this is a wash
//     versus the previous full-merge (the merge copy is not the dominant cost
//     at this size); the win shows at larger windows with a dirty row near the
//     bottom (interactive typing). This bench exists to track that path.
// ---------------------------------------------------------------
fn bench_build_snapshot(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_build_snapshot");
    group.throughput(Throughput::Elements((80 * 24) as u64));
    // 100 samples over 5 s: the per-iteration ids below vary by a few percent
    // per sample, so the file-wide 10 samples cannot resolve a 5% change.
    group.sample_size(100);
    group.measurement_time(Duration::from_secs(5));

    // ── Dirty path ──────────────────────────────────────────────────────────
    // Re-feed the fill payload before every snapshot call so every visible
    // row is dirty. Uses iter_batched with one input per iteration: a batch of
    // freshly set-up emulators held alive together grows with criterion's
    // iteration count and makes later samples slower (colder caches), so each
    // timed call runs right after its own setup with one emulator alive.
    group.bench_function("build_snapshot_80x24_dirty", |b| {
        b.iter_batched(
            || {
                let mut emulator = TerminalEmulator::dummy_for_bench();
                emulator.internal.set_win_size(80, 24, 8, 16);
                let payload = cup_writes_payload(80, 24);
                let parsed = emulator.internal.parser.push(&payload);
                emulator.internal.handler.process_outputs(&parsed);
                settle_setup_reflow(&mut emulator);
                emulator
            },
            |mut emulator| {
                std::hint::black_box(emulator.build_snapshot());
            },
            criterion::BatchSize::PerIteration,
        );
    });

    // ── Clean path ──────────────────────────────────────────────────────────
    // Build one snapshot to warm the cache (marking all rows clean), then
    // measure repeated calls where nothing has changed.
    {
        let mut emulator = TerminalEmulator::dummy_for_bench();
        emulator.internal.set_win_size(80, 24, 8, 16);
        let payload = cup_writes_payload(80, 24);
        let parsed = emulator.internal.parser.push(&payload);
        emulator.internal.handler.process_outputs(&parsed);
        // Warm the cache: first build_snapshot marks all rows clean.
        let _ = emulator.build_snapshot();
        settle_setup_reflow(&mut emulator);

        group.bench_function("build_snapshot_80x24_clean", |b| {
            b.iter(|| {
                std::hint::black_box(emulator.build_snapshot());
            });
        });
    }

    // ── Clean path, reflow not yet acknowledged ─────────────────────────────
    // The same fixture as above without the acknowledgement, so every snapshot
    // carries the pending reflow entry from the setup resize. This isolates
    // the per-snapshot cost while a reflow is unacknowledged, i.e. between a
    // resize and the GUI's next frame.
    {
        let mut emulator = TerminalEmulator::dummy_for_bench();
        emulator.internal.set_win_size(80, 24, 8, 16);
        let payload = cup_writes_payload(80, 24);
        let parsed = emulator.internal.parser.push(&payload);
        emulator.internal.handler.process_outputs(&parsed);
        let warm = emulator.build_snapshot();
        assert_eq!(
            warm.reflow_log.as_ref().map(|log| log.entries().len()),
            Some(1),
            "fixture must carry exactly one pending reflow entry"
        );
        drop(warm);

        group.bench_function("build_snapshot_80x24_clean_pending_reflow", |b| {
            b.iter(|| {
                std::hint::black_box(emulator.build_snapshot());
            });
        });
    }

    // ── Partial-dirty path (exactly 1 of 24 visible rows changed) ────────────
    // Warm the cache once, then per sample dirty a single row (rewrite one
    // character on row 12) and build a snapshot. iter_batched sets up the
    // one-row edit per sample so each measured call sees exactly one dirty row.
    group.bench_function("build_snapshot_80x24_partial_dirty", |b| {
        b.iter_batched(
            || {
                let mut emulator = TerminalEmulator::dummy_for_bench();
                emulator.internal.set_win_size(80, 24, 8, 16);
                let payload = cup_writes_payload(80, 24);
                let parsed = emulator.internal.parser.push(&payload);
                emulator.internal.handler.process_outputs(&parsed);
                // Warm the cache: mark all rows clean.
                let _ = emulator.build_snapshot();
                settle_setup_reflow(&mut emulator);
                // Dirty exactly one visible row: move to row 12, col 1, write
                // a single character.
                let edit = b"\x1b[12;1HZ";
                let parsed = emulator.internal.parser.push(edit);
                emulator.internal.handler.process_outputs(&parsed);
                emulator
            },
            |mut emulator| {
                std::hint::black_box(emulator.build_snapshot());
            },
            criterion::BatchSize::PerIteration,
        );
    });

    bench_snapshot_after_el2(&mut group);

    // ── Dirty path over non-ASCII text ──────────────────────────────────────
    // Same shape as the dirty path above: a freshly filled emulator and one
    // timed snapshot, so every visible row is dirty. The screen is filled
    // through `handle_incoming_data` with each non-ASCII corpus.
    for kind in NonAsciiCorpus::ALL {
        let screen = non_ascii_screen_payload(kind);
        assert_payload_inserts_text(&screen);

        group.bench_function(
            format!("build_snapshot_80x24_dirty_{}", kind.label()),
            |b| {
                b.iter_batched(
                    || {
                        let mut emulator = TerminalEmulator::dummy_for_bench();
                        emulator.internal.set_win_size(80, 24, 8, 16);
                        emulator.internal.handle_incoming_data(&screen);
                        settle_setup_reflow(&mut emulator);
                        emulator
                    },
                    |mut emulator| {
                        std::hint::black_box(emulator.build_snapshot());
                    },
                    criterion::BatchSize::PerIteration,
                );
            },
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_build_snapshot_with_scrollback — snapshot cost with large scrollback
//
// Pre-populates 10,000 rows of scrollback, then measures snapshot building.
// The visible window is 80×24 at the bottom, but Arc<Vec<Row>> wraps all rows.
// Both fixtures acknowledge their setup resize's reflow, as the GUI does on its
// next frame, so snapshots carry no reflow log.
// ---------------------------------------------------------------
fn bench_build_snapshot_with_scrollback(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_build_snapshot_with_scrollback");
    group.throughput(Throughput::Elements((80 * 24) as u64));

    // Build a payload that produces ~10,000 scrollback rows.
    // Each line: 80 chars + \n = ~81 bytes. 10024 lines → 10000 scrollback + 24 visible.
    let mut payload = Vec::with_capacity(10_024 * 81);
    for row in 0..10_024 {
        for col in 0..80 {
            payload.push(b'a' + u8::try_from((row + col) % 26).unwrap());
        }
        payload.push(b'\n');
    }

    // ── Dirty path (first snapshot after full data feed) ────────────────────
    group.bench_function("snapshot_10k_scrollback_dirty", |b| {
        b.iter_batched(
            || {
                let mut emulator = TerminalEmulator::dummy_for_bench();
                emulator.internal.set_win_size(80, 24, 8, 16);
                emulator.internal.handle_incoming_data(&payload);
                settle_setup_reflow(&mut emulator);
                emulator
            },
            |mut emulator| {
                std::hint::black_box(emulator.build_snapshot());
            },
            criterion::BatchSize::LargeInput,
        );
    });

    // ── Clean path (snapshot already built, no changes) ─────────────────────
    {
        let mut emulator = TerminalEmulator::dummy_for_bench();
        emulator.internal.set_win_size(80, 24, 8, 16);
        emulator.internal.handle_incoming_data(&payload);
        // Warm cache
        let _ = emulator.build_snapshot();
        settle_setup_reflow(&mut emulator);

        group.bench_function("snapshot_10k_scrollback_clean", |b| {
            b.iter(|| {
                std::hint::black_box(emulator.build_snapshot());
            });
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_build_snapshot_wrapped_line — a window inside one huge soft-wrapped line
//
// One logical line, soft-wrapped over the whole 10,000-row scrollback, with
// the view scrolled to its middle: the window's top row continues the line
// above it and its bottom row continues below. A snapshot publishes only the
// per-row joins and the join below the window, so it must cost the same as any
// other snapshot; the walks over the line run only for a click. Idle
// compaction and compression have run, as on the PTY thread, so the rows a
// walk reads are compressed. Both snapshot fixtures acknowledge their setup
// resize's reflow.
//
//   snapshot_10k_wrapped_line_mid_dirty
//     First snapshot after the data feed (every window row dirty).
//
//   snapshot_10k_wrapped_line_mid_clean
//     Repeated snapshots with nothing changed.
//
//   resolve_line_mid / resolve_word_mid
//     One whole-unit resolution of a click in the window's middle row: the
//     per-request cost of `resolve_selection_unit`. The word is all word
//     characters, so its walk reads every row of the line.
//
//     The line walk reads only each row's `join` to find the line's rows
//     (10k of them, no decompression) and the cells of the one row it ends
//     on. The word walk must read every cell of every row it continues over,
//     so it is O(cells): one decompression of each compressed block it
//     touches, then each compacted row is read in place, as runs of text
//     slices, without building a `Row` or a `Cell` and without leaving a
//     decompaction behind. Per request that is dominated by the block
//     decompression (a `CompactRow` per row) and by one visit per cell.
// ---------------------------------------------------------------
fn bench_build_snapshot_wrapped_line(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_build_snapshot_wrapped_line");
    group.throughput(Throughput::Elements((80 * 24) as u64));

    // 10,024 rows of 80 word characters and no line break: one logical line.
    let payload: Vec<u8> = (0..10_024 * 80)
        .map(|i| b'a' + u8::try_from(i % 26).unwrap())
        .collect();

    let build = || {
        let mut emulator = TerminalEmulator::dummy_for_bench();
        emulator.internal.set_win_size(80, 24, 8, 16);
        emulator.internal.handle_incoming_data(&payload);
        let buffer = emulator.internal.handler.buffer_mut();
        let _ = buffer.compact_idle_scrollback(usize::MAX);
        let _ = buffer.compress_idle_scrollback(usize::MAX);
        settle_setup_reflow(&mut emulator);
        emulator.set_requested_scroll_offset(5_000);
        emulator
    };

    group.bench_function("snapshot_10k_wrapped_line_mid_dirty", |b| {
        b.iter_batched(
            build,
            |mut emulator| {
                // The emulator (a 10k-row buffer) and the snapshot are returned,
                // so criterion drops them outside the measured interval.
                let snapshot = emulator.build_snapshot();
                (emulator, snapshot)
            },
            criterion::BatchSize::LargeInput,
        );
    });

    {
        let mut emulator = build();
        // Warm the cache, and check the fixture is the worst case: the window
        // sits inside the line, so both of its edges continue past it.
        let warm = emulator.build_snapshot();
        assert_eq!(
            warm.row_joins.first(),
            Some(&freminal_terminal_emulator::RowJoin::ContinueLogicalLine),
            "the window's top row must continue the line above it"
        );
        assert_eq!(
            warm.join_below_window,
            freminal_terminal_emulator::RowJoin::ContinueLogicalLine,
            "the row below the window must continue the window's line"
        );
        drop(warm);

        group.bench_function("snapshot_10k_wrapped_line_mid_clean", |b| {
            b.iter(|| {
                std::hint::black_box(emulator.build_snapshot());
            });
        });
    }

    // ── One on-demand resolution of the whole line or word ──────────────────
    {
        use freminal_common::buffer_states::row_number::RowNumber;
        use freminal_terminal_emulator::io::{SelectionUnitKind, UnitRequestId, UnitRequestSlot};

        let mut emulator = build();
        let snap = emulator.build_snapshot();
        let middle = RowNumber::new(snap.row_base.get() + 5_012);
        let reflow = snap.reflow_latest;
        drop(snap);

        for (id, kind) in [
            ("resolve_line_mid", SelectionUnitKind::Line),
            ("resolve_word_mid", SelectionUnitKind::Word),
        ] {
            group.bench_function(id, |b| {
                b.iter(|| {
                    emulator.resolve_selection_unit(
                        UnitRequestId::FIRST,
                        UnitRequestSlot::ClickedUnit,
                        kind,
                        std::hint::black_box(middle),
                        40,
                        reflow,
                    );
                });
            });
        }
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_build_snapshot_command_blocks
//
// `build_snapshot` copies the buffer's command blocks into the snapshot's
// `Arc<[CommandBlock]>` on every call; each `CommandBlock` owns heap `String`s
// (`key.aid`, `cwd`), so the copy is O(blocks) allocations whether or not any
// block changed. This group measures that cost with 0 / 500 / 10 000 blocks
// (10 000 is the retained-block cap at the default scrollback limit):
//
// Every fixture acknowledges its setup resize's reflow, as the GUI does on its
// next frame, so snapshots carry no reflow log.
//
//   clean_<N>
//     Snapshot already built, nothing changed -- the repeat-snapshot path.
//   text_change_<N>
//     One character rewritten at a fixed cell (CUP + alternating `x` / `y`)
//     between snapshots, command blocks untouched. The cursor never reaches
//     the bottom margin, so the buffer never scrolls and no block is ever
//     evicted: the block count is identical on every iteration, and the
//     group asserts that after measurement.
//
// Each fixture block also records one OSC 133 prompt row, and every snapshot
// copies the `prompt_rows` slice, so `<case>_<N> - <case>_0` is the combined
// command-block and prompt-row cost of N shell-integrated commands, not the
// `CommandBlock` cost alone. That is the realistic quantity: real blocks always
// come with their prompt rows.
// ---------------------------------------------------------------
fn bench_build_snapshot_command_blocks(c: &mut Criterion) {
    const WIDTH: usize = 124;
    const HEIGHT: usize = 31;

    // One shell-integration cycle per line: `A`, `B`, `C`, a line of output,
    // `D;0`. Every block therefore sits on its own row, so up to the retained
    // row count of blocks can coexist.
    let build = |blocks: usize| {
        let mut emulator = TerminalEmulator::dummy_for_bench();
        emulator.internal.set_win_size(WIDTH, HEIGHT, 8, 16);
        for i in 0..blocks {
            let cycle = format!(
                "\x1b]133;A;aid=freminal-bench-{i}\x07$ \x1b]133;B;aid=freminal-bench-{i}\x07\
                 \x1b]133;C;aid=freminal-bench-{i}\x07out {i}\r\n\
                 \x1b]133;D;0;aid=freminal-bench-{i}\x07"
            );
            emulator.internal.handle_incoming_data(cycle.as_bytes());
        }
        let _ = emulator.build_snapshot();
        emulator
    };

    let mut group = c.benchmark_group("bench_build_snapshot_command_blocks");
    group.throughput(Throughput::Elements(1));

    for blocks in [0usize, 500, 10_000] {
        let mut emulator = build(blocks);
        let held = emulator.internal.handler.buffer().command_blocks().len();
        assert_eq!(held, blocks, "fixture must hold exactly {blocks} blocks");

        // Acknowledge the setup resize's reflow, as the GUI does on its next
        // frame. The `text_change` case below reuses this emulator.
        settle_setup_reflow(&mut emulator);

        group.bench_function(BenchmarkId::new("clean", blocks), |b| {
            b.iter(|| std::hint::black_box(emulator.build_snapshot()));
        });
        // Rewrite one cell in place instead of appending: appending would
        // wrap and scroll after a few hundred iterations and evict blocks,
        // so the measured block count would drift with the iteration count.
        let mut flip = false;
        group.bench_function(BenchmarkId::new("text_change", blocks), |b| {
            b.iter(|| {
                flip = !flip;
                let change: &[u8] = if flip { b"\x1b[1;1Hx" } else { b"\x1b[1;1Hy" };
                emulator.internal.handle_incoming_data(change);
                std::hint::black_box(emulator.build_snapshot())
            });
        });

        // Outside the timed spans: the block count must not have drifted.
        let held_after = emulator.internal.handler.buffer().command_blocks().len();
        assert_eq!(
            held_after, blocks,
            "block count drifted during measurement ({held_after} != {blocks})"
        );
        let snapshot_blocks = emulator.build_snapshot().command_blocks.len();
        assert_eq!(
            snapshot_blocks, blocks,
            "snapshot block count drifted during measurement"
        );
    }

    group.finish();
}

// ---------------------------------------------------------------
// Kitty graphics fixtures (byte path only)
//
// Everything below is built from kitty graphics APC sequences fed through
// `handle_incoming_data` and observed through `build_snapshot`, so the
// workloads depend only on the wire protocol and the public snapshot, not on
// how the emulator stores placements internally.
// ---------------------------------------------------------------

/// Width of the emulator grid the kitty-graphics groups use.
const KITTY_COLS: usize = 80;
/// Height of the emulator grid the kitty-graphics groups use.
const KITTY_ROWS: usize = 24;
/// Pixel width of the transmitted test image.
const KITTY_IMAGE_WIDTH: usize = 16;
/// Pixel height of the transmitted test image.
const KITTY_IMAGE_HEIGHT: usize = 32;

/// Standard (padded) base64 of `data`.
fn base64_encode(data: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = chunk.get(1).copied().map_or(0, u32::from);
        let b2 = chunk.get(2).copied().map_or(0, u32::from);
        let n = (b0 << 16) | (b1 << 8) | b2;
        let sextet =
            |shift: u32| char::from(ALPHABET[usize::try_from((n >> shift) & 0x3F).unwrap()]);
        out.push(sextet(18));
        out.push(sextet(12));
        out.push(if chunk.len() > 1 { sextet(6) } else { '=' });
        out.push(if chunk.len() > 2 { sextet(0) } else { '=' });
    }
    out
}

/// A quiet (`q=2`) kitty transmit-only (`a=t`) of a 16x32 RGBA image with
/// image id `id`. The pixel data is a deterministic gradient.
fn kitty_transmit(id: u32) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(KITTY_IMAGE_WIDTH * KITTY_IMAGE_HEIGHT * 4);
    for y in 0..KITTY_IMAGE_HEIGHT {
        for x in 0..KITTY_IMAGE_WIDTH {
            pixels.push(u8::try_from(x * 16).unwrap());
            pixels.push(u8::try_from(y * 8).unwrap());
            pixels.push(128);
            pixels.push(255);
        }
    }
    format!(
        "\x1b_Ga=t,f=32,s={KITTY_IMAGE_WIDTH},v={KITTY_IMAGE_HEIGHT},i={id},q=2;{}\x1b\\",
        base64_encode(&pixels)
    )
    .into_bytes()
}

/// 1-based `(row, col)` of grid slot `slot`: slots are 4 columns apart, 20 per
/// row, on every other row starting at row 2, so 2x1-cell placements never
/// touch each other and the last row stays free for text.
const fn kitty_grid_slot(slot: usize) -> (usize, usize) {
    (2 + 2 * (slot / 20), 1 + 4 * (slot % 20))
}

/// `count` quiet kitty puts of image `id` at consecutive grid slots, each
/// preceded by a CUP and carrying `C=1` so the cursor does not move. `cells` is
/// the `(c, r)` size of every put; `key` says whether each put names its own
/// placement id.
fn kitty_put_run(
    id: u32,
    count: usize,
    cells: (usize, usize),
    distinct_p: KittyPlacementKey,
) -> Vec<u8> {
    let (c, r) = cells;
    let mut out = Vec::new();
    for slot in 0..count {
        let (row, col) = kitty_grid_slot(slot);
        out.extend_from_slice(format!("\x1b[{row};{col}H").as_bytes());
        let p = match distinct_p {
            KittyPlacementKey::Distinct => format!(",p={}", slot + 1),
            KittyPlacementKey::Omitted => String::new(),
        };
        out.extend_from_slice(format!("\x1b_Ga=p,i={id}{p},c={c},r={r},C=1,q=2\x1b\\").as_bytes());
    }
    out
}

/// Whether each kitty put in a run names its own placement id.
#[derive(Clone, Copy)]
enum KittyPlacementKey {
    /// Every put carries a distinct `p=` key.
    Distinct,
    /// No put carries a `p=` key.
    Omitted,
}

/// A fresh 80x24 emulator that has been fed the transmit of image `id`.
fn kitty_emulator_with_image(id: u32) -> TerminalEmulator {
    let mut emulator = TerminalEmulator::dummy_for_bench();
    emulator
        .internal
        .set_win_size(KITTY_COLS, KITTY_ROWS, 8, 16);
    emulator.internal.handle_incoming_data(&kitty_transmit(id));
    emulator
}

/// Number of image entries in `emulator`'s next snapshot: the listed
/// placements plus the cells of every placeholder run.
fn visible_image_entries(emulator: &mut TerminalEmulator) -> usize {
    let snapshot = emulator.build_snapshot();
    let run_cells: usize = snapshot
        .image_placeholder_runs()
        .iter()
        .map(|run| usize::try_from(run.len).unwrap())
        .sum();
    snapshot.image_placements().len() + run_cells
}

/// Assert (outside timing) that `emulator`'s snapshot shows exactly
/// `expected_entries` image entries (listed placements plus placeholder-run
/// cells), and that it holds image data iff any are expected, so a benchmark
/// built on the fixture measures what it claims.
fn assert_image_entries(emulator: &mut TerminalEmulator, expected_entries: usize, what: &str) {
    assert_eq!(
        visible_image_entries(emulator),
        expected_entries,
        "{what}: visible image entry count"
    );
    assert_eq!(
        emulator.build_snapshot().images().is_empty(),
        expected_entries == 0,
        "{what}: snapshot image map must be non-empty iff images are visible"
    );
}

// ---------------------------------------------------------------
// bench_build_snapshot_images
//
// `build_snapshot` assembles the placement list, the placeholder runs and the
// image map for the visible window on every call. This group measures that cost with
// 0 / 8 / 64 visible kitty placements (2x1 cells each, laid out on a grid so
// none overlap and none scroll off) and with one image shown through a 10x5
// block of Unicode placeholder cells. Every fixture acknowledges its setup
// resize's reflow, as the GUI does on its next frame, so snapshots carry no
// reflow log:
//
//   clean/<N>
//     Snapshot already built, nothing changed -- the repeat-snapshot path.
//   text_change/<N>
//     One short line rewritten on the last row (never over an image) between
//     snapshots, the images untouched. The cursor never reaches the bottom
//     margin as a line feed, so nothing scrolls and every placement stays
//     visible on every iteration; the group asserts that after measurement.
//   placeholder/1x10x5
//     One image, one virtual placement, displayed by 50 placeholder cells
//     (10 columns x 5 rows, row diacritics, colour-inherited ids), then the
//     same text-change measurement.
// ---------------------------------------------------------------

/// Image id used by the Unicode-placeholder case (must be < 256 so it fits
/// the 256-colour foreground that encodes it).
const KITTY_PLACEHOLDER_ID: u32 = 42;

/// Combining marks that encode placeholder rows 0..5.
const PLACEHOLDER_ROW_DIACRITICS: [char; 5] =
    ['\u{0305}', '\u{030D}', '\u{030E}', '\u{0310}', '\u{0312}'];

/// A 10x5 block of Unicode placeholder cells for [`KITTY_PLACEHOLDER_ID`],
/// positioned with CUP per row from row 2, column 1.
fn placeholder_block_payload() -> Vec<u8> {
    let mut out = Vec::new();
    for (row, diacritic) in PLACEHOLDER_ROW_DIACRITICS.iter().enumerate() {
        out.extend_from_slice(
            format!("\x1b[{};1H\x1b[38;5;{KITTY_PLACEHOLDER_ID}m", row + 2).as_bytes(),
        );
        let mut cells = String::from('\u{10EEEE}');
        cells.push(*diacritic);
        cells.extend(std::iter::repeat_n('\u{10EEEE}', 9));
        out.extend_from_slice(cells.as_bytes());
        out.extend_from_slice(b"\x1b[0m");
    }
    out
}

fn bench_build_snapshot_images(c: &mut Criterion) {
    // Every grid placement covers 2x1 cells.
    const PLACEMENT_CELLS: usize = 2;

    let mut group = c.benchmark_group("bench_build_snapshot_images");
    group.throughput(Throughput::Elements(1));

    // Alternating one-line rewrite on the last row, clear of every image.
    let change = |flip: bool| -> &'static [u8] {
        if flip {
            b"\x1b[24;1Hbuild x"
        } else {
            b"\x1b[24;1Hbuild y"
        }
    };

    for count in [0usize, 8, 64] {
        let build = || {
            let mut emulator = kitty_emulator_with_image(1);
            emulator.internal.handle_incoming_data(&kitty_put_run(
                1,
                count,
                (PLACEMENT_CELLS, 1),
                KittyPlacementKey::Distinct,
            ));
            let _ = emulator.build_snapshot();
            settle_setup_reflow(&mut emulator);
            emulator
        };
        let expected_entries = count;

        let mut emulator = build();
        assert_image_entries(&mut emulator, expected_entries, "fixture");
        group.bench_function(BenchmarkId::new("clean", count), |b| {
            b.iter(|| std::hint::black_box(emulator.build_snapshot()));
        });
        assert_image_entries(&mut emulator, expected_entries, "after clean");

        let mut emulator = build();
        let mut flip = false;
        group.bench_function(BenchmarkId::new("text_change", count), |b| {
            b.iter(|| {
                flip = !flip;
                emulator.internal.handle_incoming_data(change(flip));
                std::hint::black_box(emulator.build_snapshot())
            });
        });
        assert_image_entries(&mut emulator, expected_entries, "after text_change");
    }

    // One virtual placement shown through a 10x5 block of placeholder cells.
    {
        let mut emulator = kitty_emulator_with_image(KITTY_PLACEHOLDER_ID);
        emulator.internal.handle_incoming_data(
            format!("\x1b_Ga=p,U=1,i={KITTY_PLACEHOLDER_ID},c=10,r=5,q=2\x1b\\").as_bytes(),
        );
        emulator
            .internal
            .handle_incoming_data(&placeholder_block_payload());
        let _ = emulator.build_snapshot();
        settle_setup_reflow(&mut emulator);
        assert_image_entries(&mut emulator, 50, "placeholder fixture");

        let mut flip = false;
        group.bench_function("placeholder/1x10x5", |b| {
            b.iter(|| {
                flip = !flip;
                emulator.internal.handle_incoming_data(change(flip));
                std::hint::black_box(emulator.build_snapshot())
            });
        });
        assert_image_entries(&mut emulator, 50, "placeholder after text_change");
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_kitty_place
//
// The cost of placing images: parsing and executing a burst of kitty `a=p`
// puts against an image that is already transmitted. Each timed call feeds
// 64 puts (a CUP, then a 2x1-cell put with `C=1`) through
// `handle_incoming_data` on a fresh 80x24 emulator, so placements never
// accumulate across iterations.
//
//   p0
//     No `p=` key: the 64 puts coexist as 64 independent placements.
//   pN
//     `p=1..=64`: 64 distinct placement ids.
//
// Each case asserts once, outside timing, that the burst leaves 64 placements
// visible.
// ---------------------------------------------------------------
fn bench_kitty_place(c: &mut Criterion) {
    const PUTS: usize = 64;

    let mut group = c.benchmark_group("bench_kitty_place");
    group.throughput(Throughput::Elements(u64::try_from(PUTS).unwrap()));

    for (id, key) in [
        ("p0", KittyPlacementKey::Omitted),
        ("pN", KittyPlacementKey::Distinct),
    ] {
        let puts = kitty_put_run(1, PUTS, (2, 1), key);

        let mut check = kitty_emulator_with_image(1);
        check.internal.handle_incoming_data(&puts);
        assert_image_entries(&mut check, PUTS, id);

        group.bench_function(id, |b| {
            b.iter_batched_ref(
                || kitty_emulator_with_image(1),
                |emulator| {
                    emulator.internal.handle_incoming_data(&puts);
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_kitty_chunked_retransmit
//
// The cost of a game-shaped retransmission: an image that is already placed is
// re-sent as a chunked `a=T` transfer (four APC chunks, `m=1` on all but the
// last), and the PTY consumer builds a snapshot after every chunk because the
// reads arrive apart. The image is 40x30 RGBA (4800 bytes, 6400 base64
// characters), split into four 1600-character payloads.
//
//   four_chunks_snapshot_each
//     One iteration feeds the four chunks in order through
//     `handle_incoming_data`, building a snapshot after each. The emulator
//     persists across iterations; every iteration ends with the image
//     re-created and placed, so each starts from the same state.
//
// The group asserts once, outside timing, that a full retransmission leaves
// exactly one placement of image 1 in the snapshot.
// ---------------------------------------------------------------
fn bench_kitty_chunked_retransmit(c: &mut Criterion) {
    const WIDTH: usize = 40;
    const HEIGHT: usize = 30;
    const CHUNKS: usize = 4;
    const KEYS: &str = "a=T,f=32,s=40,v=30,i=1,p=1,C=1,z=-1";

    let mut pixels = Vec::with_capacity(WIDTH * HEIGHT * 4);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            pixels.push(u8::try_from(x * 6).unwrap());
            pixels.push(u8::try_from(y * 8).unwrap());
            pixels.push(128);
            pixels.push(255);
        }
    }
    let payload = base64_encode(&pixels);
    assert_eq!(payload.len() % (CHUNKS * 4), 0, "parts must be 4-aligned");
    let part_len = payload.len() / CHUNKS;
    let parts: Vec<&str> = (0..CHUNKS)
        .map(|i| &payload[i * part_len..(i + 1) * part_len])
        .collect();

    let single = format!("\x1b_G{KEYS},q=2;{payload}\x1b\\").into_bytes();
    let chunks: Vec<Vec<u8>> = parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let more = u8::from(i + 1 != CHUNKS);
            if i == 0 {
                format!("\x1b_G{KEYS},q=2,m={more};{part}\x1b\\").into_bytes()
            } else {
                format!("\x1b_Gm={more};{part}\x1b\\").into_bytes()
            }
        })
        .collect();

    let mut emulator = TerminalEmulator::dummy_for_bench();
    emulator
        .internal
        .set_win_size(KITTY_COLS, KITTY_ROWS, 8, 16);
    emulator.internal.handle_incoming_data(&single);
    let _ = emulator.build_snapshot();
    settle_setup_reflow(&mut emulator);

    for chunk in &chunks {
        emulator.internal.handle_incoming_data(chunk);
        let _ = emulator.build_snapshot();
    }
    let snapshot = emulator.build_snapshot();
    let placements = snapshot
        .image_placements()
        .iter()
        .filter(|placement| placement.image_id == 1)
        .count();
    assert_eq!(placements, 1, "retransmission must leave one placement");
    drop(snapshot);

    let mut group = c.benchmark_group("bench_kitty_chunked_retransmit");
    group.throughput(Throughput::Elements(u64::try_from(CHUNKS).unwrap()));
    group.bench_function("four_chunks_snapshot_each", |b| {
        b.iter(|| {
            for chunk in &chunks {
                emulator.internal.handle_incoming_data(chunk);
                std::hint::black_box(emulator.build_snapshot());
            }
        });
    });
    group.finish();
}

// ---------------------------------------------------------------
// bench_paced_replies
//
// The paced reply stream (large replies written to the child without ever
// being dropped), measured at two points:
//
// - `pump_idle`: one pump of a handler with no source. The PTY consumer calls
//   the pump on every pass of its loop, so this is the cost every pane pays
//   whether or not a transfer is running.
// - `drain_64_chunks`: one source emitting 64 bodies of about 5.5 KiB (a
//   4096-byte file chunk after base64, plus keys) into an unbounded reply
//   channel, pumped to completion. Each run gets a fresh handler, channel and
//   source in setup, so the timed region is the pump alone and no run starts
//   behind another run's queued replies.
// ---------------------------------------------------------------
fn bench_paced_replies(c: &mut Criterion) {
    use freminal_common::pty_write::PtyWrite;
    use freminal_terminal_emulator::terminal_handler::{
        PacedProgress, PacedSource, PacedStep, ProtocolOwner, PumpTrigger, SessionKey,
        TerminalHandler,
    };
    use std::collections::VecDeque;

    const CHUNKS: usize = 64;
    const BODY_BYTES: usize = 5_500;

    struct Bodies(VecDeque<String>);

    impl PacedSource for Bodies {
        fn next_chunk(&mut self, out: &mut String) -> PacedStep {
            self.0.pop_front().map_or(PacedStep::Done, |body| {
                out.push_str(&body);
                PacedStep::Emitted
            })
        }
    }

    let mut group = c.benchmark_group("bench_paced_replies");

    group.bench_function("pump_idle", |b| {
        let mut handler = TerminalHandler::new(80, 24);
        b.iter(|| std::hint::black_box(handler.pump_paced_replies(PumpTrigger::Activity)));
    });

    group.throughput(Throughput::Bytes(
        u64::try_from(CHUNKS * BODY_BYTES).unwrap(),
    ));
    group.bench_function("drain_64_chunks", |b| {
        /// One timed run's inputs. The receiver lives as long as the handler,
        /// so the channel is open for the pump and dropped with the fixture,
        /// outside timing.
        struct Fixture {
            handler: TerminalHandler,
            rx: crossbeam_channel::Receiver<PtyWrite>,
            source: Option<Bodies>,
        }

        let bodies: VecDeque<String> = (0..CHUNKS)
            .map(|i| format!("5113;i={i};{}", "A".repeat(BODY_BYTES)))
            .collect();
        let owner = ProtocolOwner::FileTransfer(SessionKey::new(1));
        // A fresh handler and channel per run: replies queued by one run must
        // not eat the paced ceiling of the next.
        let fixture = || {
            let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
            let mut handler = TerminalHandler::new(80, 24);
            handler.set_write_tx(tx);
            Fixture {
                handler,
                rx,
                source: Some(Bodies(bodies.clone())),
            }
        };

        // One pump, outside timing, to confirm the whole run is written.
        {
            let mut check = fixture();
            let source = check.source.take().unwrap();
            let _ = check.handler.start_paced_replies(owner, Box::new(source));
            assert_eq!(
                check.handler.pump_paced_replies(PumpTrigger::Activity),
                PacedProgress::Idle
            );
            assert_eq!(check.rx.try_iter().count(), CHUNKS);
        }

        // Each input holds about 350 KiB of bodies, so batches stay small.
        b.iter_batched_ref(
            fixture,
            |run| {
                if let Some(source) = run.source.take() {
                    let _ = run.handler.start_paced_replies(owner, Box::new(source));
                }
                std::hint::black_box(run.handler.pump_paced_replies(PumpTrigger::Activity))
            },
            BatchSize::LargeInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_insert_text_over_images
//
// The cost of writing ordinary text onto a screen that carries images:
// 8 placements of 4x2 cells spread over the upper 16 rows, then a full
// 24x80-character screen of printable text written with one CUP per row (no
// line feeds, so nothing scrolls) through `handle_incoming_data`. The text
// lands on the cells the images cover, so this isolates whatever per-cell
// work inserting text does where images live. A fresh emulator per batch
// keeps every timed call starting from the same 8 placements.
// ---------------------------------------------------------------
fn bench_insert_text_over_images(c: &mut Criterion) {
    // 8 placements of 4x2 cells, two rows apart, columns spread out.
    let mut placements = Vec::new();
    for slot in 0..8usize {
        let row = 1 + 2 * slot;
        let col = 1 + 8 * slot;
        placements.extend_from_slice(format!("\x1b[{row};{col}H").as_bytes());
        placements.extend_from_slice(
            format!("\x1b_Ga=p,i=1,p={},c=4,r=2,C=1,q=2\x1b\\", slot + 1).as_bytes(),
        );
    }
    let build = || {
        let mut emulator = kitty_emulator_with_image(1);
        emulator.internal.handle_incoming_data(&placements);
        emulator
    };

    let mut text = Vec::with_capacity(KITTY_ROWS * (KITTY_COLS + 8));
    for row in 1..=KITTY_ROWS {
        text.extend_from_slice(format!("\x1b[{row};1H").as_bytes());
        text.extend((0..KITTY_COLS).map(|i| b'a' + u8::try_from((row + i) % 26).unwrap()));
    }

    let mut fixture = build();
    assert_image_entries(&mut fixture, 8, "fixture");
    let before = visible_image_entries(&mut fixture);
    fixture.internal.handle_incoming_data(&text);
    assert!(
        visible_image_entries(&mut fixture) <= before,
        "text must not add image entries"
    );

    let mut group = c.benchmark_group("bench_insert_text_over_images");
    group.throughput(Throughput::Bytes(u64::try_from(text.len()).unwrap()));
    group.bench_function("full_screen_8_placements", |b| {
        b.iter_batched_ref(
            build,
            |emulator| {
                emulator.internal.handle_incoming_data(&text);
            },
            BatchSize::SmallInput,
        );
    });
    group.finish();
}

// ---------------------------------------------------------------
// bench_sustained_output_at_capacity
//
// Profiling found that sustained output (`seq`, `cat` of a large file) is
// dominated by `Buffer::enforce_scrollback_limit` once scrollback is full:
// every line feed front-drains the row storage. This group drives that path
// end to end through the REAL parser and handler via `handle_incoming_data`,
// on a 124x31 emulator (the matched-protocol grid used for
// cross-terminal comparison) whose
// scrollback is already at the default 10,000-row capacity.
//
//   seq_200_burst
//     Timed: one burst of the bytes `seq 1 200` produces on a real PTY,
//     `1\r\n2\r\n...200\r\n` (the tty's ONLCR turns each LF into CR LF), fed
//     through `TerminalState::handle_incoming_data` in a single call. Each of
//     the 200 line feeds evicts one row.
//
// One emulator is pre-filled outside the timed loop and every timed burst runs
// on it, so each burst evicts 200 rows from a full scrollback and each sample
// averages many bursts on a warmed heap: the steady state sustained output
// reaches. A burst leaves the emulator exactly at capacity, which is asserted
// before and after measurement. The pre-fill is 10,100 lines — past the
// 10,031-row (`height + limit`) capacity. (Building a fresh emulator per burst
// made every sample a single burst on a freshly built heap.)
// ---------------------------------------------------------------
fn bench_sustained_output_at_capacity(c: &mut Criterion) {
    const WIDTH: usize = 124;
    const HEIGHT: usize = 31;
    const DEFAULT_LIMIT: usize = 10_000;
    const FILL_LINES: usize = 10_100;
    const BURST_LINES: usize = 200;

    // Pre-fill payload: dense 80-column-ish lines as shell output would be.
    let mut fill = Vec::with_capacity(FILL_LINES * 82);
    for row in 0..FILL_LINES {
        for col in 0..80 {
            fill.push(b'a' + u8::try_from((row + col) % 26).unwrap());
        }
        fill.extend_from_slice(b"\r\n");
    }

    // `seq 1 BURST_LINES`, as it arrives from a PTY.
    let mut burst = Vec::new();
    for n in 1..=BURST_LINES {
        burst.extend_from_slice(n.to_string().as_bytes());
        burst.extend_from_slice(b"\r\n");
    }

    let build_at_capacity = || {
        let mut emulator = TerminalEmulator::dummy_for_bench();
        emulator.internal.set_win_size(WIDTH, HEIGHT, 8, 16);
        emulator.internal.handle_incoming_data(&fill);
        emulator
    };

    let assert_at_capacity = |emulator: &TerminalEmulator| {
        let buffer = emulator.internal.handler.buffer();
        assert_eq!(buffer.scrollback_limit(), DEFAULT_LIMIT);
        assert_eq!(
            buffer.heap_bytes().total_rows,
            HEIGHT + DEFAULT_LIMIT,
            "emulator must sit exactly at the default scrollback capacity"
        );
    };

    let mut emulator = build_at_capacity();
    assert_at_capacity(&emulator);

    {
        let mut group = c.benchmark_group("bench_sustained_output_at_capacity");
        group.throughput(Throughput::Bytes(burst.len() as u64));
        group.bench_function("seq_200_burst", |b| {
            b.iter(|| emulator.internal.handle_incoming_data(&burst));
        });
        group.finish();
    }

    // Outside the timed spans: bursts kept the emulator at capacity.
    assert_at_capacity(&emulator);
}

// ---------------------------------------------------------------
// Shared flood fixture, used by `bench_flood_pipeline` and
// `bench_scrolled_back_output` so both measure the same input on the same
// emulator state.
// ---------------------------------------------------------------
const FLOOD_WIDTH: usize = 124;
const FLOOD_HEIGHT: usize = 31;
const FLOOD_DEFAULT_LIMIT: usize = 10_000;
const FLOOD_FILL_LINES: usize = 10_100;
const FLOOD_CHUNK_BYTES: usize = 4096;
/// A multiple of every batch size the flood groups use, so a ring pass is a
/// whole number of batches.
const FLOOD_RING_CHUNKS: usize = 256;

/// Pre-fill payload: dense 80-column-ish lines as shell output would be.
fn flood_fill_payload() -> Vec<u8> {
    let mut fill = Vec::with_capacity(FLOOD_FILL_LINES * 82);
    for row in 0..FLOOD_FILL_LINES {
        for col in 0..80 {
            fill.push(b'a' + u8::try_from((row + col) % 26).unwrap());
        }
        fill.extend_from_slice(b"\r\n");
    }
    fill
}

/// A continuous `seq` stream, long enough for the ring.
fn flood_seq_stream() -> Vec<u8> {
    let mut stream = Vec::with_capacity(FLOOD_RING_CHUNKS * FLOOD_CHUNK_BYTES + 16);
    let mut n: usize = 1;
    while stream.len() < FLOOD_RING_CHUNKS * FLOOD_CHUNK_BYTES {
        stream.extend_from_slice(n.to_string().as_bytes());
        stream.extend_from_slice(b"\r\n");
        n += 1;
    }
    stream
}

/// The stream cut into the ring of whole chunks.
fn flood_ring(stream: &[u8]) -> &[[u8; FLOOD_CHUNK_BYTES]] {
    let (whole_chunks, _) = stream.as_chunks::<FLOOD_CHUNK_BYTES>();
    &whole_chunks[..FLOOD_RING_CHUNKS]
}

fn flood_emulator_at_capacity(fill: &[u8]) -> TerminalEmulator {
    let mut emulator = TerminalEmulator::dummy_for_bench();
    emulator
        .internal
        .set_win_size(FLOOD_WIDTH, FLOOD_HEIGHT, 8, 16);
    emulator.handle_incoming_data(fill);
    // The PTY thread has published a snapshot before any flood starts.
    let _ = emulator.build_snapshot();
    settle_setup_reflow(&mut emulator);
    emulator
}

fn assert_flood_at_capacity(emulator: &TerminalEmulator) {
    let buffer = emulator.internal.handler.buffer();
    assert_eq!(buffer.scrollback_limit(), FLOOD_DEFAULT_LIMIT);
    assert_eq!(
        buffer.heap_bytes().total_rows,
        FLOOD_HEIGHT + FLOOD_DEFAULT_LIMIT,
        "emulator must sit exactly at the default scrollback capacity"
    );
}

// ---------------------------------------------------------------
// bench_flood_pipeline
//
// The PTY consumer thread takes the first received chunk of a wake and then
// up to `MAX_PTY_READ_BATCH` (64) more, so a full drain is up to 65 chunks. It
// feeds each to `TerminalEmulator::handle_incoming_data`, and then publishes
// ONE snapshot built by `build_snapshot()`. This group mirrors that per-drain
// work on a 124x31 emulator (the matched-protocol grid) whose scrollback is
// already at the default 10,000-row capacity, so every line feed evicts a row,
// and measures the whole drain: the parse and buffer work plus the snapshot
// build and its drop (the publish replaces, and so drops, the previous
// snapshot). The full-drain case here uses 64 chunks per batch, not 65: the
// baseline ids and numbers depend on that size.
//
// The input is a continuous `seq` stream (`1\r\n2\r\n...`, as a PTY delivers
// it after ONLCR) cut into exactly 4,096-byte chunks, so lines straddle chunk
// boundaries as they do for real PTY reads.
//
//   seq_batch64
//     Timed: 64 chunks, each through `handle_incoming_data`, then one
//     `build_snapshot()`. The full-drain case a flood produces.
//
//   seq_batch1
//     Timed: 1 chunk through `handle_incoming_data`, then one
//     `build_snapshot()`. The same drain at batch size one, so the snapshot
//     build is amortised over 64x fewer bytes.
//
//   seq_pinned_batch1
//     seq_batch1 with a scroll region from the first row to the second-last
//     and a pinned last line, as a status line has. Every drain then moves rows
//     through the middle of the store, so the publish pushes a reflow log
//     entry. Nothing acknowledges the log, as when the pane has not drawn, so
//     it stays full and every publish sheds an entry by folding two. A search
//     corpus is cut once in set-up, at a generation that stays the log's
//     oldest entry for as long as the log keeps it as a boundary.
//
// Throughput is the bytes fed per iteration. Not covered: the channel hop
// from the reader thread, the consumer wake, and the `ArcSwap` store itself
// (the snapshot is dropped in place instead); none of those are reachable
// from this crate.
//
// The chunks are precomputed as a ring and cycled, so no allocation happens
// in the timed region. The ring is 256 fixed chunks (1 MiB) of distinct `seq`
// lines that repeat once it is exhausted. One emulator per id persists across
// iterations: the steady state at capacity, as in
// `bench_sustained_output_at_capacity`. The pre-fill is past the 10,031-row
// (`height + limit`) capacity, one warm-up snapshot is built (the PTY thread
// has always published one already) and the setup reflow is acknowledged, as
// the GUI does on its next frame. Capacity is asserted before and after
// measurement.
// ---------------------------------------------------------------
fn bench_flood_pipeline(c: &mut Criterion) {
    let fill = flood_fill_payload();
    let stream = flood_seq_stream();
    let ring = flood_ring(&stream);

    let mut group = c.benchmark_group("flood_pipeline");
    for (id, chunks_per_batch) in [("seq_batch64", 64_usize), ("seq_batch1", 1_usize)] {
        let mut emulator = flood_emulator_at_capacity(&fill);
        assert_flood_at_capacity(&emulator);

        group.throughput(Throughput::Bytes(
            u64::try_from(chunks_per_batch * FLOOD_CHUNK_BYTES).unwrap(),
        ));
        let mut next = 0_usize;
        group.bench_function(id, |b| {
            b.iter(|| {
                for _ in 0..chunks_per_batch {
                    emulator.handle_incoming_data(&ring[next]);
                    next = (next + 1) % FLOOD_RING_CHUNKS;
                }
                // Dropped inside the timed region, as the publish drops the
                // previous snapshot.
                std::hint::black_box(emulator.build_snapshot());
            });
        });

        // Outside the timed spans: drains kept the emulator at capacity.
        assert_flood_at_capacity(&emulator);
    }
    bench_flood_pinned(&mut group, &fill, ring);
    group.finish();
}

/// One drain of `chunk`, published.
fn flood_publish(emulator: &mut TerminalEmulator, chunk: &[u8]) -> TerminalSnapshot {
    emulator.handle_incoming_data(chunk);
    emulator.build_snapshot()
}

/// The entries the reflow log of `snap` holds, and its newest generation.
fn flood_reflow_log(snap: &TerminalSnapshot) -> (usize, ReflowGeneration) {
    let entries = snap
        .reflow_log
        .as_ref()
        .map_or(0, |log| log.entries().len());
    (entries, snap.reflow_latest)
}

/// `flood_pipeline/seq_pinned_batch1`.
fn bench_flood_pinned(
    group: &mut BenchmarkGroup<'_, WallTime>,
    fill: &[u8],
    ring: &[[u8; FLOOD_CHUNK_BYTES]],
) {
    let mut emulator = flood_emulator_at_capacity(fill);
    let pin = format!(
        "\x1b[{FLOOD_HEIGHT};1Hpinned\x1b[1;{}r\x1b[{};1H\r\n",
        FLOOD_HEIGHT - 1,
        FLOOD_HEIGHT - 1,
    );
    let (_, unpinned) = flood_reflow_log(&flood_publish(&mut emulator, pin.as_bytes()));
    // A whole pass of the ring, then the corpus, then enough drains that the
    // log is full and the corpus's entry has reached its oldest end.
    let mut next = 0_usize;
    let mut drain = |emulator: &mut TerminalEmulator| {
        let snap = flood_publish(emulator, &ring[next]);
        next = (next + 1) % FLOOD_RING_CHUNKS;
        snap
    };
    for _ in 0..FLOOD_RING_CHUNKS {
        std::hint::black_box(drain(&mut emulator));
    }
    std::hint::black_box(emulator.internal.handler.search_corpus(0));
    for _ in 0..2 * MAX_REFLOW_LOG_ENTRIES {
        std::hint::black_box(drain(&mut emulator));
    }
    let (entries, before) = flood_reflow_log(&drain(&mut emulator));
    assert_eq!(entries, MAX_REFLOW_LOG_ENTRIES, "the log is full");
    assert!(before > unpinned, "the pinned region splices");
    assert_flood_at_capacity(&emulator);

    group.throughput(Throughput::Bytes(u64::try_from(FLOOD_CHUNK_BYTES).unwrap()));
    let mut drained = false;
    group.bench_function("seq_pinned_batch1", |b| {
        b.iter(|| {
            drained = true;
            // Dropped inside the timed region, as the publish drops the
            // previous snapshot.
            std::hint::black_box(drain(&mut emulator));
        });
    });

    let (entries, after) = flood_reflow_log(&emulator.build_snapshot());
    assert_eq!(entries, MAX_REFLOW_LOG_ENTRIES, "the log stayed full");
    assert!(!drained || after > before, "every drain spliced");
    assert_flood_at_capacity(&emulator);
}

// ---------------------------------------------------------------
// bench_scrolled_back_output
//
// The `bench_flood_pipeline` drain (124x31, scrollback at the default
// 10,000-row capacity, a continuous `seq` stream in 4,096-byte chunks, parse
// plus one `build_snapshot()` per drain), measured while the user is scrolled
// back into history. The scroll offset is requested before every drain with
// `set_requested_scroll_offset`.
//
// The offset is requested again on every drain so the same input measures the
// same scenario on every build. On a build where output resets the view to
// the live screen, the request is cleared by the drain and this group measures
// the live path; on a build that keeps a scrolled-back view through output,
// it measures the scrolled-back path. Comparing the two across versions shows
// what keeping the view costs.
//
//   seq_batch64  64 chunks, then one `build_snapshot()`.
//   seq_batch1   1 chunk, then one `build_snapshot()`.
//
// Throughput is the bytes fed per iteration.
// ---------------------------------------------------------------
fn bench_scrolled_back_output(c: &mut Criterion) {
    // Rows back from the live screen, well inside the scrollback.
    const SCROLLED_BACK_ROWS: usize = 200;

    let fill = flood_fill_payload();
    let stream = flood_seq_stream();
    let ring = flood_ring(&stream);

    let mut group = c.benchmark_group("scrolled_back_output");
    for (id, chunks_per_batch) in [("seq_batch64", 64_usize), ("seq_batch1", 1_usize)] {
        let mut emulator = flood_emulator_at_capacity(&fill);
        assert_flood_at_capacity(&emulator);

        group.throughput(Throughput::Bytes(
            u64::try_from(chunks_per_batch * FLOOD_CHUNK_BYTES).unwrap(),
        ));
        let mut next = 0_usize;
        group.bench_function(id, |b| {
            b.iter(|| {
                emulator.set_requested_scroll_offset(SCROLLED_BACK_ROWS);
                for _ in 0..chunks_per_batch {
                    emulator.handle_incoming_data(&ring[next]);
                    next = (next + 1) % FLOOD_RING_CHUNKS;
                }
                std::hint::black_box(emulator.build_snapshot());
            });
        });

        assert_flood_at_capacity(&emulator);
    }
    group.finish();
}

// ---------------------------------------------------------------
// bench_alt_screen_transition_e2e — end-to-end alternate-screen transition
// cost, driven through the REAL parser and `build_snapshot()`.
//
// The existing `bench_alternate_screen_switch` in
// `freminal-buffer/benches/buffer_row_bench.rs` measures only the raw
// `Buffer::switch_to_alternate` / `switch_to_primary` screen swap in isolation. It
// does NOT drive the full pipeline (parse `?1049h`/`?1049l` -> handler ->
// `build_snapshot`), so it cannot see the one-frame cache-invalidation tax
// that `interface.rs` pays on the alt/primary transition: entering or
// leaving the alternate screen clears/swaps `previous_visible_snap` (see
// `interface.rs` around the alternate-screen enter/leave handling),
// forcing the next `build_snapshot()` to rebuild rather than reuse the
// cached visible-row vectors. This group quantifies that end-to-end cost.
// Every fixture acknowledges its setup resize's reflow, as the GUI does on its
// next frame, so snapshots carry no reflow log.
//
// Three sub-benchmarks:
//
//   enter_alt_80x24
//     Fill + warm the primary screen, then MEASURE: parse `ESC[?1049h`
//     (enter alternate), process, and build the first alt-screen snapshot.
//
//   leave_alt_to_primary_80x24
//     Fill + warm primary, enter alt and warm an alt-screen snapshot, then
//     MEASURE: parse `ESC[?1049l` (leave alternate, restore primary),
//     process, and build_snapshot. This is the return-to-primary path that
//     pays the `previous_visible_snap` invalidation tax — the specific
//     scenario item 4 targets.
//
//   alt_roundtrip_80x24
//     Fill + warm primary, then MEASURE a full enter-then-leave round trip
//     (enter alt + snapshot, leave alt + snapshot) — the vim/tmux
//     open-then-close pattern.
// ---------------------------------------------------------------
fn bench_alt_screen_transition_e2e(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_alt_screen_transition_e2e");
    group.throughput(Throughput::Elements((80 * 24) as u64));
    // `iter_batched_ref` keeps dropping the emulator out of the timed span:
    // with `iter_batched` the routine consumed it by value, and the drop of
    // its rows dominated what was measured.

    // ── Enter alternate screen ───────────────────────────────────────────────
    group.bench_function("enter_alt_80x24", |b| {
        b.iter_batched_ref(
            || {
                let mut emulator = TerminalEmulator::dummy_for_bench();
                emulator.internal.set_win_size(80, 24, 8, 16);
                let payload = cup_writes_payload(80, 24);
                let parsed = emulator.internal.parser.push(&payload);
                emulator.internal.handler.process_outputs(&parsed);
                // Warm the cache on the primary screen before entering alt.
                let _ = emulator.build_snapshot();
                settle_setup_reflow(&mut emulator);
                emulator
            },
            |emulator| {
                let parsed = emulator.internal.parser.push(b"\x1b[?1049h");
                emulator.internal.handler.process_outputs(&parsed);
                std::hint::black_box(emulator.build_snapshot());
            },
            criterion::BatchSize::SmallInput,
        );
    });

    // ── Leave alternate screen, restore primary ──────────────────────────────
    group.bench_function("leave_alt_to_primary_80x24", |b| {
        b.iter_batched_ref(
            || {
                let mut emulator = TerminalEmulator::dummy_for_bench();
                emulator.internal.set_win_size(80, 24, 8, 16);
                let payload = cup_writes_payload(80, 24);
                let parsed = emulator.internal.parser.push(&payload);
                emulator.internal.handler.process_outputs(&parsed);
                // Warm the cache on the primary screen.
                let _ = emulator.build_snapshot();
                settle_setup_reflow(&mut emulator);
                // Enter alternate and establish an alt-screen snapshot baseline.
                let parsed = emulator.internal.parser.push(b"\x1b[?1049h");
                emulator.internal.handler.process_outputs(&parsed);
                let _ = emulator.build_snapshot();
                // Write a little content into the alt screen so the return
                // path has something to invalidate against.
                let edit = b"\x1b[1;1Halt screen content";
                let parsed = emulator.internal.parser.push(edit);
                emulator.internal.handler.process_outputs(&parsed);
                let _ = emulator.build_snapshot();
                emulator
            },
            |emulator| {
                let parsed = emulator.internal.parser.push(b"\x1b[?1049l");
                emulator.internal.handler.process_outputs(&parsed);
                std::hint::black_box(emulator.build_snapshot());
            },
            criterion::BatchSize::SmallInput,
        );
    });

    // ── Full round trip: enter alt, snapshot, leave alt, snapshot ────────────
    group.bench_function("alt_roundtrip_80x24", |b| {
        b.iter_batched_ref(
            || {
                let mut emulator = TerminalEmulator::dummy_for_bench();
                emulator.internal.set_win_size(80, 24, 8, 16);
                let payload = cup_writes_payload(80, 24);
                let parsed = emulator.internal.parser.push(&payload);
                emulator.internal.handler.process_outputs(&parsed);
                // Warm the cache on the primary screen.
                let _ = emulator.build_snapshot();
                settle_setup_reflow(&mut emulator);
                emulator
            },
            |emulator| {
                let parsed = emulator.internal.parser.push(b"\x1b[?1049h");
                emulator.internal.handler.process_outputs(&parsed);
                std::hint::black_box(emulator.build_snapshot());

                let parsed = emulator.internal.parser.push(b"\x1b[?1049l");
                emulator.internal.handler.process_outputs(&parsed);
                std::hint::black_box(emulator.build_snapshot());
            },
            criterion::BatchSize::SmallInput,
        );
    });

    group.finish();
}

// ---------------------------------------------------------------
// bench_scrollback_memory_realworld — resident memory of a large scrollback
// filled with REAL colored output, fed through the real ANSI parser.
//
// Reports bytes-per-scrollback-line in two labelled states:
//   * steady-state   : what build_snapshot does (visible flatten only) — the
//                       state the terminal is in ~always.
//   * post-search     : after a full-scrollback flatten (the Ctrl-F /
//                       RequestSearchBuffer path) — the transient worst case.
//
// This is a *reporting* bench (prints B/line); it also registers a trivial
// timing loop so it participates in `cargo bench` normally.
// ---------------------------------------------------------------
fn bench_scrollback_memory_realworld(c: &mut Criterion) {
    const LINES: usize = 5_000;
    // Bytes fed per `handle_incoming_data` call below (~one PTY read burst).
    const CHUNK_BYTES: usize = 4096;

    type CorpusGen = fn(usize) -> Vec<u8>;
    let corpora: &[(&str, CorpusGen)] = &[
        ("build_output", build_output_payload),
        ("ls_color", ls_color_payload),
    ];

    for (label, generate) in corpora {
        let payload = generate(LINES);

        // Build a fresh emulator, feed the corpus through the REAL parser in
        // CHUNKS with a `build_snapshot` between chunks. This models real
        // streaming output: the GUI renders every frame while data arrives, so
        // `build_snapshot` (→ `visible_as_tchars_and_tags`) runs repeatedly as
        // rows scroll through the visible window, leaving each row with a
        // populated `RowCacheEntry` that is NOT cleared on scroll-out. Feeding
        // the whole payload in one shot with a single final snapshot never
        // reproduces that per-row scrollback-cache accumulation (the ~180 MB
        // stale cache a 100k-line scrollback showed in the live app), giving
        // falsely optimistic numbers. ~4 KB per chunk approximates a PTY read
        // burst.
        let build = || {
            let mut emulator = TerminalEmulator::dummy_for_bench();
            emulator.internal.set_win_size(80, 24, 8, 16);
            for chunk in payload.chunks(CHUNK_BYTES) {
                emulator.internal.handle_incoming_data(chunk);
                // Model a rendered frame after each read burst.
                let _ = emulator.build_snapshot();
            }
            emulator
        };

        // (1) Fresh fill, BEFORE idle compaction — compaction is deferred off
        //     the hot path, so nothing is compact yet. This is the
        //     transient state for ~250ms right after a burst of output.
        let mut fresh = build();
        let _ = fresh.build_snapshot();
        let fresh_bpl = report_emulator_memory(label, "fresh fill, pre-idle (transient)", &fresh);

        // (2) SETTLED steady state — idle compaction has run to completion (as
        //     the PTY idle tick would ~250ms after output stops), then the
        //     render path warms the visible window. THIS is the real win.
        let mut settled = build();
        let _ = settled
            .internal
            .handler
            .buffer_mut()
            .compact_idle_scrollback(usize::MAX);
        let _ = settled.build_snapshot();
        let settled_bpl = report_emulator_memory(
            label,
            "settled steady-state (post-idle-compaction)",
            &settled,
        );

        // (3) SETTLED + post-search: Ctrl-F full-scrollback flatten on the
        //     settled buffer; eviction reclaims the transient
        //     copies, returning to ~the settled number.
        let mut searched = build();
        let _ = searched
            .internal
            .handler
            .buffer_mut()
            .compact_idle_scrollback(usize::MAX);
        let _ = searched.build_snapshot();
        let _ = searched.internal.handler.data_and_format_data_for_gui(0);
        let search_bpl = report_emulator_memory(label, "settled + post-search (Ctrl-F)", &searched);

        println!(
            " -> {label}: fresh(pre-idle) {fresh_bpl} B/line, settled {settled_bpl} B/line, \
             settled+search {search_bpl} B/line\n"
        );

        let measured = build();
        c.bench_function(&format!("scrollback_memory_realworld_{label}"), |b| {
            b.iter(|| {
                std::hint::black_box(measured.internal.handler.buffer().heap_bytes());
            });
        });
    }
}

// ---------------------------------------------------------------
// bench_search_corpus
//
// Cutting the whole-buffer corpus the GUI searches: one
// `TerminalHandler::search_corpus(0)` call, which runs on the PTY thread and
// holds up child output for as long as it takes. The scrollback is full, on a
// 124x50 grid, and in one of three storage states when the call starts:
//
// - `live`: as output left it, before any idle pass, and never cut before.
// - `compacted`: every scrollback row in its compact form.
// - `compressed`: every eligible row then packed into LZ4 blocks, which is
//   where an idle terminal settles.
//
// The state is restored before every sample, untimed, so that the group does
// not depend on a cut leaving the rows as it found them. A cut made through the
// full flattens does not: it decompresses blocks, and it leaves a flatten cache
// on every live row that makes the next cut cheaper. Compacting the rows again
// drops those caches; for `live` the emulator is rebuilt.
// The reply is dropped outside the timed region, because the GUI drops it.
//
// The 100,000-row variant runs only when the Criterion filter names `100k`.
// ---------------------------------------------------------------

/// Storage state of the scrollback when the timed corpus cut starts.
#[derive(Clone, Copy)]
enum CorpusStorage {
    Live,
    Compacted,
    Compressed,
}

impl CorpusStorage {
    const ALL: [Self; 3] = [Self::Live, Self::Compacted, Self::Compressed];

    const fn label(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Compacted => "compacted",
            Self::Compressed => "compressed",
        }
    }

    /// Put the emulator's scrollback into this state. `rebuild` makes an
    /// emulator that has only just received its output.
    fn restore(self, emulator: &mut TerminalEmulator, rebuild: impl FnOnce() -> TerminalEmulator) {
        if matches!(self, Self::Live) {
            *emulator = rebuild();
        }
        let buffer = emulator.internal.handler.buffer_mut();
        match self {
            Self::Live => {}
            Self::Compacted => {
                let _ = buffer.compact_idle_scrollback(usize::MAX);
            }
            Self::Compressed => {
                let _ = buffer.compact_idle_scrollback(usize::MAX);
                let _ = buffer.compress_idle_scrollback(usize::MAX);
            }
        }
    }

    /// Fail unless the rows are stored as this state's name says, so that a
    /// figure is never recorded under the wrong ID. Only reads the rows'
    /// storage flags.
    fn assert_stored_as_named(self, emulator: &TerminalEmulator, screen_rows: usize) {
        let rows = emulator.internal.handler.buffer().rows();
        let scrollback = rows.len() - screen_rows;
        let compacted = rows.iter().filter(|row| row.is_compact()).count();
        let compressed = rows.iter().filter(|row| row.is_evicted()).count();
        let as_named = match self {
            Self::Live => compacted == 0 && compressed == 0,
            Self::Compacted => compacted == scrollback && compressed == 0,
            Self::Compressed => compacted == 0 && compressed == scrollback,
        };
        assert!(
            as_named,
            "{}: of {} rows ({scrollback} scrollback), {compacted} compacted, \
             {compressed} compressed",
            self.label(),
            rows.len()
        );
    }
}

fn run_search_corpus_group(c: &mut Criterion, name: &str, limit: usize) {
    const COLUMNS: usize = 124;
    const SCREEN_ROWS: usize = 50;

    let payload = build_output_payload(limit + SCREEN_ROWS);
    let build = || {
        let (mut emulator, _write_rx) = TerminalEmulator::new_headless(Some(limit));
        let _ = emulator.set_win_size(COLUMNS, SCREEN_ROWS, 8, 16);
        // One rendered frame per read burst, as while a window is shown: the
        // rows a frame drew carry a flatten cache, the ones that scrolled past
        // between two frames do not.
        for chunk in payload.chunks(4096) {
            emulator.handle_incoming_data(chunk);
            let _ = emulator.build_snapshot();
        }
        assert_eq!(
            emulator.internal.handler.buffer().rows().len(),
            limit + SCREEN_ROWS,
            "the scrollback must be full"
        );
        emulator
    };
    let mut group = c.benchmark_group(name);
    for storage in CorpusStorage::ALL {
        let mut emulator = build();
        // The state the samples start from, both on a new emulator and after a
        // cut. Checked here so that the sample loop does nothing but restore
        // and cut.
        storage.restore(&mut emulator, build);
        storage.assert_stored_as_named(&emulator, SCREEN_ROWS);
        drop(std::hint::black_box(
            emulator.internal.handler.search_corpus(0),
        ));
        storage.restore(&mut emulator, build);
        storage.assert_stored_as_named(&emulator, SCREEN_ROWS);
        group.bench_function(BenchmarkId::new(storage.label(), limit), |b| {
            b.iter_custom(|iters| {
                (0..iters)
                    .map(|_| {
                        storage.restore(&mut emulator, build);
                        let start = Instant::now();
                        let corpus = emulator.internal.handler.search_corpus(0);
                        let elapsed = start.elapsed();
                        drop(std::hint::black_box(corpus));
                        elapsed
                    })
                    .sum()
            });
        });
    }
    group.finish();
}

fn bench_search_corpus(c: &mut Criterion) {
    run_search_corpus_group(c, "bench_search_corpus", 10_000);
}

fn bench_search_corpus_100k(c: &mut Criterion) {
    let wanted = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .any(|f| f.contains("100k"));
    if wanted {
        run_search_corpus_group(c, "bench_search_corpus_100k", 100_000);
    }
}

/// Print one labelled memory report block for an emulator's buffer and return
/// bytes-per-scrollback-line.
fn report_emulator_memory(label: &str, state: &str, emulator: &TerminalEmulator) -> usize {
    let breakdown = emulator.internal.handler.buffer().heap_bytes();
    let total = breakdown.rows_bytes + breakdown.row_cache_bytes + breakdown.url_bytes;
    let bpl = total.checked_div(breakdown.scrollback_lines).unwrap_or(0);

    println!("==================================================================");
    println!(" Realworld scrollback memory: {label}  [{state}]");
    println!("------------------------------------------------------------------");
    println!(" scrollback_lines    : {}", breakdown.scrollback_lines);
    println!(" rows_bytes          : {}", breakdown.rows_bytes);
    println!(" row_cache_bytes     : {}", breakdown.row_cache_bytes);
    println!(" url_bytes           : {}", breakdown.url_bytes);
    println!(" total_bytes         : {total}");
    println!(" bytes/scrollback_ln : {bpl}");
    println!("==================================================================");

    bpl
}

// ---------------------------------------------------------------
// bench_reply_path
//
// The PTY reply path: queries in the output stream answered by the handler on
// the PTY thread (`write_csi_response` / `write_osc_response` ->
// `write_bytes_to_pty` -> bounded `try_send` with the `reply_budget` byte
// counter), wired as the real PTY path wires it.
//
// - `queries_mixed_4096`: about 4 KiB of ordinary lines interleaved with DA1,
//   DSR (status and cursor position) and an OSC 10 colour query.
// - `text_only_4096`: the same lines without queries, the control.
//
// Each iteration gets a fresh state bound to its own empty bounded channel and
// a zero byte counter, so no reply is dropped; the fixture is built in setup
// and the timed region is `handle_incoming_data` alone.
// ---------------------------------------------------------------

/// About 4 KiB of output: lines of text, each optionally followed by a block of
/// queries the handler answers.
fn reply_path_payload(kind: ReplyPayload) -> Vec<u8> {
    let line = b"Hello, world! This is a plain ASCII line with no escapes.\r\n";
    let queries: &[u8] = b"\x1b[c\x1b[6n\x1b[5n\x1b]10;?\x1b\\";
    let mut out = Vec::with_capacity(4096 + queries.len());
    while out.len() < 4096 {
        out.extend_from_slice(line);
        if kind == ReplyPayload::QueriesMixed {
            out.extend_from_slice(queries);
        }
    }
    out
}

/// Whether the `bench_reply_path` payload carries queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyPayload {
    /// Lines of text, each followed by a block of queries the handler answers.
    QueriesMixed,
    /// The same lines with no queries.
    TextOnly,
}

fn bench_reply_path(c: &mut Criterion) {
    use freminal_common::pty_write::PtyWrite;
    use freminal_terminal_emulator::interface::REPLY_QUEUE_CAPACITY;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    /// A state wired to a bounded reply channel and byte counter, as the real
    /// PTY path wires its handler.
    fn fixture() -> (
        TerminalState,
        crossbeam_channel::Receiver<PtyWrite>,
        Arc<AtomicUsize>,
    ) {
        let (tx, rx) = crossbeam_channel::bounded(REPLY_QUEUE_CAPACITY);
        let queued = Arc::new(AtomicUsize::new(0));
        let mut state = TerminalState::new(tx, None);
        state.handler.set_reply_budget(Arc::clone(&queued));
        (state, rx, queued)
    }

    let mut group = c.benchmark_group("bench_reply_path");

    for (id, kind) in [
        ("queries_mixed_4096", ReplyPayload::QueriesMixed),
        ("text_only_4096", ReplyPayload::TextOnly),
    ] {
        let payload = reply_path_payload(kind);

        // Outside timing: queries are answered, nothing is dropped, and the
        // byte counter saw the replies.
        {
            let (mut state, rx, queued) = fixture();
            state.handle_incoming_data(&payload);
            assert_eq!(state.handler.dropped_replies(), 0);
            match kind {
                ReplyPayload::QueriesMixed => {
                    assert!(!rx.is_empty(), "queries must be answered");
                    assert!(queued.load(Ordering::Relaxed) > 0);
                }
                ReplyPayload::TextOnly => {
                    assert_eq!(rx.len(), 0, "text alone must not be answered");
                }
            }
        }

        group.throughput(Throughput::Bytes(
            u64::try_from(payload.len()).unwrap_or(u64::MAX),
        ));
        group.bench_function(id, |b| {
            // By reference: the state, receiver and queued replies are dropped
            // by the harness after the timed region.
            b.iter_batched_ref(
                fixture,
                |(state, rx, queued)| {
                    state.handle_incoming_data(&payload);
                    std::hint::black_box((&*state, &*rx, &*queued));
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

// ---------------------------------------------------------------
// bench_cluster_text — long grapheme clusters and text-sizing block text
// ---------------------------------------------------------------
//
// Both workloads intern text in the per-pane cluster table. Every iteration
// starts from a freshly built terminal in untimed setup, so the table is empty
// at the start of each measurement: with a warm table, dedup and the table caps
// would make later iterations measure something other than interning.
//
// IDs:
//   distinct_clusters_4096  4096 distinct 20-byte clusters, each interned once
//   repeated_cluster_4096   one 20-byte cluster 4096 times (dedup path)
//   text_sizing_clock_1000  1000 redraws of a width-2 text-sizing block, each
//                           with different 20-byte text, at a fixed position

/// Combining marks used to build clusters: U+0300..=U+033F, 64 of them.
const CLUSTER_MARK_BASE: u32 = 0x0300;
const CLUSTER_MARK_RADIX: usize = 64;

/// A 20-byte grapheme cluster: `é` (2 bytes) plus nine 2-byte combining marks.
/// The first two marks encode `n` in base 64, so every `n` below 4096 gives a
/// different cluster; the rest are fixed. 20 bytes exceeds the 14-byte inline
/// limit, so the cluster is interned rather than stored in the cell.
fn long_cluster(n: usize) -> String {
    let mark = |i: usize| char::from_u32(CLUSTER_MARK_BASE + u32::try_from(i).unwrap()).unwrap();
    let mut s = String::from("\u{e9}");
    s.push(mark(n % CLUSTER_MARK_RADIX));
    s.push(mark((n / CLUSTER_MARK_RADIX) % CLUSTER_MARK_RADIX));
    for fixed in 0..7 {
        s.push(mark(fixed));
    }
    s
}

/// `count` clusters laid out as text rows of 80, separated by CR LF.
fn cluster_rows_payload(count: usize, cluster_for: impl Fn(usize) -> String) -> Vec<u8> {
    const PER_ROW: usize = 80;
    let mut out = String::new();
    for n in 0..count {
        if n > 0 && n % PER_ROW == 0 {
            out.push_str("\r\n");
        }
        out.push_str(&cluster_for(n));
    }
    out.into_bytes()
}

/// One clock redraw: CUP to the home cell, then a width-2 text-sizing block
/// whose text is exactly 20 bytes and different for every `tick`.
fn clock_text(tick: usize) -> String {
    format!("12:34:56 tick {tick:06}")
}

fn clock_redraws_payload(redraws: usize) -> Vec<u8> {
    let mut out = String::new();
    for tick in 1..=redraws {
        write!(out, "\x1b[1;1H\x1b]66;w=2;{}\x1b\\", clock_text(tick)).unwrap();
    }
    out.into_bytes()
}

/// The text of the cell at the top-left of the visible screen.
fn top_left_text(state: &TerminalState) -> String {
    let buffer = state.handler.buffer();
    buffer
        .visible_rows(0)
        .first()
        .and_then(|row| row.cells().first())
        .map_or_else(String::new, |cell| cell.into_utf8(buffer.clusters()))
}

fn bench_cluster_text(c: &mut Criterion) {
    let distinct = cluster_rows_payload(4096, long_cluster);
    let repeated = cluster_rows_payload(4096, |_| long_cluster(0));
    let clock = clock_redraws_payload(1000);

    // Outside timing: each workload does what its ID says.
    {
        let mut state = TerminalState::default();
        state.handle_incoming_data(&distinct);
        let entries = state.handler.buffer().clusters().len();
        assert!(
            entries >= 4096,
            "distinct clusters must all be interned, table holds {entries}"
        );

        let mut state = TerminalState::default();
        state.handle_incoming_data(&repeated);
        assert_eq!(
            state.handler.buffer().clusters().len(),
            1,
            "one repeated cluster is interned once"
        );

        let mut state = TerminalState::default();
        state.handle_incoming_data(&clock);
        assert_eq!(
            top_left_text(&state),
            clock_text(1000),
            "the last redraw must be on screen"
        );
    }

    let mut group = c.benchmark_group("bench_cluster_text");

    for (id, payload) in [
        ("distinct_clusters_4096", &distinct),
        ("repeated_cluster_4096", &repeated),
        ("text_sizing_clock_1000", &clock),
    ] {
        group.throughput(Throughput::Bytes(
            u64::try_from(payload.len()).unwrap_or(u64::MAX),
        ));
        group.bench_function(id, |b| {
            // By reference: the populated state is dropped by the harness
            // after the timed region.
            b.iter_batched_ref(
                TerminalState::default,
                |state| {
                    state.handle_incoming_data(payload);
                },
                BatchSize::SmallInput,
            );
        });
    }

    group.finish();
}

/// Resident set size in KiB, from `/proc/self/status`. Linux only.
#[cfg(target_os = "linux")]
fn rss_kib() -> Option<usize> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[cfg(not(target_os = "linux"))]
const fn rss_kib() -> Option<usize> {
    None
}

fn rss_label() -> String {
    rss_kib().map_or_else(|| "n/a".to_string(), |kib| kib.to_string())
}

/// Print how the cluster table fares under a long-running clock: 20 000
/// redraws on one terminal. It asserts nothing: the numbers are a record of
/// behaviour on a given build, not a ceiling. The probe runs at registration
/// time, so it honours a Criterion name filter (any positional argument)
/// rather than adding itself to every unrelated run.
fn cluster_clock_probe(_c: &mut Criterion) {
    const REDRAWS: usize = 20_000;
    let filters: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    if !(filters.is_empty() || filters.iter().any(|f| f.contains("cluster_clock_probe"))) {
        return;
    }

    let mut state = TerminalState::default();
    let rss_before = rss_label();
    // Each redraw is its own call, and the idle tick a real once-a-second
    // clock would get is stood in for by one check after each.
    let mut sweeps = 0_usize;
    for tick in 1..=REDRAWS {
        let redraw = format!("\x1b[1;1H\x1b]66;w=2;{}\x1b\\", clock_text(tick));
        state.handle_incoming_data(redraw.as_bytes());
        if state
            .handler
            .reclaim_clusters_if_due(ReclaimTrigger::IdleTick)
            .is_some()
        {
            sweeps += 1;
        }
    }
    let rss_after = rss_label();

    let clusters = state.handler.buffer().clusters();
    let drawn = if top_left_text(&state) == clock_text(REDRAWS) {
        "yes"
    } else {
        "no"
    };
    eprintln!(
        "[cluster-table clock redraws={REDRAWS}] entries={} cluster_bytes={} \
         multicell_bytes={} last_block_drawn={drawn} rss_kib_before={rss_before} \
         rss_kib_after={rss_after} sweeps={sweeps}",
        clusters.len(),
        clusters.byte_len(),
        clusters.multicell_byte_len(),
    );
}

// ---------------------------------------------------------------
// Hints: the links and detected targets of one window
// (`hints::find_hints`), and asking whether they are still there
// (`hints::presences`).
//
// The snapshot is built outside the timed code. Every fixture asserts
// that it holds what its name says.
// ---------------------------------------------------------------

/// The tags that two letters give, the most targets that are followed.
const HINT_TAGS: usize = 676;

#[derive(Clone, Copy)]
enum HintScreen {
    /// Ordinary text with a few targets.
    Prose,
    /// Four-digit numbers packed as close as they can be.
    DenseTargets,
    /// Every cell a link of its own.
    DenseLinks,
    /// The longest address, sent again for every cell. The colour alternates
    /// so that the cells stay separate runs, each with its own copy, and every
    /// comparison of neighbours reads the address. The search ends at the
    /// limit on those reads.
    OneLinkResent,
    /// The same with an address just short enough for the whole window to be
    /// compared within that limit.
    OneLinkResentWithinLimit,
    /// More text than the window limit: two text sizing blocks of 4000 bytes
    /// on every row.
    OverLimit,
}

/// The length of address whose comparisons, one for each cell of the window,
/// just fit [`MAX_HINT_ADDRESS_BYTES`].
const fn within_limit(width: usize, height: usize) -> usize {
    MAX_HINT_ADDRESS_BYTES / (width * height - 1)
}

/// A row of one link whose address, `len` bytes long, is sent for every cell.
fn resent_row(out: &mut String, len: usize, width: usize) {
    let address = format!("http://e/{}", "a".repeat(len - 9));
    for column in 0..width {
        let colour = 31 + column % 2;
        write!(out, "\x1b[{colour}m\x1b]8;;{address}\x1b\\x").unwrap();
    }
}

fn hint_row(screen: HintScreen, row: usize, width: usize, height: usize) -> String {
    let mut out = String::new();
    match screen {
        HintScreen::Prose => {
            out.push_str("the quick brown fox jumps over the lazy dog and runs on");
            if row % 5 == 0 {
                write!(out, " at 10.0.{row}.1 pid {}", 10_000 + row).unwrap();
            }
            out.truncate(width);
            out.push_str("\r\n");
        }
        HintScreen::DenseTargets => {
            for column in 0..width / 5 {
                write!(out, "{} ", 1000 + (row * 7 + column) % 9000).unwrap();
            }
        }
        HintScreen::DenseLinks => {
            for column in 0..width {
                let address = if column % 2 == 0 { "a:b" } else { "a:c" };
                write!(out, "\x1b]8;;{address}\x1b\\x").unwrap();
            }
        }
        HintScreen::OneLinkResent => resent_row(&mut out, 8192, width),
        HintScreen::OneLinkResentWithinLimit => {
            resent_row(&mut out, within_limit(width, height), width);
        }
        HintScreen::OverLimit => {
            let text = "1234 ".repeat(800);
            write!(out, "\x1b]66;w=7;{text}\x1b\\").unwrap();
            write!(out, "\x1b]66;w=7;{text}\x1b\\\r\n").unwrap();
        }
    }
    out
}

fn hint_snapshot(screen: HintScreen, width: usize, height: usize) -> TerminalSnapshot {
    let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
    let _ = emulator.set_win_size(width, height, 8, 16);
    // A row that ends in CR LF must not scroll the first one away.
    let rows = match screen {
        HintScreen::Prose | HintScreen::OverLimit => height - 1,
        HintScreen::DenseTargets
        | HintScreen::DenseLinks
        | HintScreen::OneLinkResent
        | HintScreen::OneLinkResentWithinLimit => height,
    };
    for row in 0..rows {
        emulator.handle_incoming_data(hint_row(screen, row, width, height).as_bytes());
    }
    let snapshot = emulator.build_snapshot();
    assert_eq!(snapshot.max_scroll_offset, 0, "all of it is shown");

    let found = find_hints(&snapshot);
    let (targets, search) = (found.targets.len(), found.search);
    let cells = width * height;
    match screen {
        HintScreen::Prose => {
            assert_eq!(targets, 2 * height.div_ceil(5));
            assert_eq!(search, HintSearch::Complete);
        }
        HintScreen::DenseTargets => {
            assert_eq!(targets, (cells / 5).min(4096));
            assert_eq!(search == HintSearch::Incomplete, cells / 5 > 4096);
        }
        HintScreen::DenseLinks => {
            assert_eq!(targets, 4096);
            assert_eq!(search, HintSearch::Incomplete);
        }
        HintScreen::OneLinkResent | HintScreen::OneLinkResentWithinLimit => {
            if matches!(screen, HintScreen::OneLinkResent) {
                assert_eq!(targets, 0);
                assert_eq!(search, HintSearch::Incomplete);
            } else {
                assert_eq!(targets, 1, "one wrapped line, one link");
                assert_eq!(search, HintSearch::Complete);
            }
            let links: Vec<_> = snapshot
                .visible_tags
                .iter()
                .filter_map(|tag| tag.url.as_ref())
                .collect();
            assert_eq!(links.len(), cells, "a run for every cell");
            assert!(
                links
                    .windows(2)
                    .all(|pair| !std::sync::Arc::ptr_eq(pair[0], pair[1])),
                "every neighbouring pair is two copies"
            );
        }
        HintScreen::OverLimit => {
            // 262,144 bytes are 32 rows of 8,000, one target for each block.
            assert_eq!(targets, 64);
            assert_eq!(search, HintSearch::Incomplete);
        }
    }
    snapshot
}

/// The one link of a window, found with its address sent once, and the screen
/// as it is after the same text is written again with a copy for every cell.
fn resent_presence_fixture(width: usize, height: usize) -> (TerminalSnapshot, Vec<HintTarget>) {
    let (mut emulator, _rx) = TerminalEmulator::new_headless(None);
    let _ = emulator.set_win_size(width, height, 8, 16);
    let len = within_limit(width, height);
    let once = format!(
        "\x1b]8;;http://e/{}\x1b\\{}",
        "a".repeat(len - 9),
        "x".repeat(width * height)
    );
    emulator.handle_incoming_data(once.as_bytes());
    let targets = find_hints(&emulator.build_snapshot()).targets;
    assert_eq!(targets.len(), 1);

    emulator.handle_incoming_data(b"\x1b[H");
    for row in 0..height {
        let text = hint_row(HintScreen::OneLinkResentWithinLimit, row, width, height);
        emulator.handle_incoming_data(text.as_bytes());
    }
    let snapshot = emulator.build_snapshot();
    assert_eq!(snapshot.max_scroll_offset, 0, "all of it is shown");
    assert_eq!(snapshot.url_tag_indices.len(), width * height);
    assert_eq!(presences(&targets, &snapshot), [HintPresence::Shown]);
    (snapshot, targets)
}

fn bench_hint_targets(c: &mut Criterion) {
    const SIZES: [(usize, usize); 2] = [(200, 50), (400, 100)];
    const CASES: [(&str, HintScreen); 6] = [
        ("prose", HintScreen::Prose),
        ("dense_targets", HintScreen::DenseTargets),
        ("dense_links", HintScreen::DenseLinks),
        ("one_link_resent", HintScreen::OneLinkResent),
        (
            "one_link_resent_within_limit",
            HintScreen::OneLinkResentWithinLimit,
        ),
        ("over_limit", HintScreen::OverLimit),
    ];

    let mut group = c.benchmark_group("bench_hint_targets");
    group.throughput(Throughput::Elements(1));
    for (width, height) in SIZES {
        let size = format!("{width}x{height}");
        for (name, screen) in CASES {
            let id = BenchmarkId::new(name, &size);
            // Building a fixture is costly, so only for the IDs that run.
            let mut snapshot = None;
            group.bench_function(id, |b| {
                let snapshot = snapshot.get_or_insert_with(|| hint_snapshot(screen, width, height));
                b.iter(|| std::hint::black_box(find_hints(std::hint::black_box(snapshot))));
            });
        }

        let mut fixture = None;
        group.bench_function(BenchmarkId::new("presence_676", &size), |b| {
            let (snapshot, targets) = fixture.get_or_insert_with(|| {
                let snapshot = hint_snapshot(HintScreen::DenseTargets, width, height);
                let mut targets = find_hints(&snapshot).targets;
                // The ones nearest the bottom, which are the ones labelled.
                let targets: Vec<HintTarget> = targets.split_off(targets.len() - HINT_TAGS);
                assert!(
                    presences(&targets, &snapshot)
                        .iter()
                        .all(|&presence| presence == HintPresence::Shown)
                );
                (snapshot, targets)
            });
            b.iter(|| {
                std::hint::black_box(presences(targets.iter(), std::hint::black_box(snapshot)))
            });
        });

        let mut fixture = None;
        group.bench_function(BenchmarkId::new("presence_resent", &size), |b| {
            let (snapshot, targets) =
                fixture.get_or_insert_with(|| resent_presence_fixture(width, height));
            b.iter(|| {
                std::hint::black_box(presences(targets.iter(), std::hint::black_box(snapshot)))
            });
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
        bench_parse_plain_text,
        bench_parse_sgr_heavy,
        bench_parse_sgr_indexed,
        bench_parse_sgr_decorations,
        bench_parse_osc9,
        bench_parse_kitty_apc_chunks,
        bench_parse_osc_heavy,
        bench_parse_osc_bulk,
        bench_parse_sixel,
        bench_encode_key,
        bench_parse_cup_writes,
        bench_parse_bursty,
        bench_parse_cursor_back,
        bench_parse_insert_mode,
        bench_handle_incoming_data,
        bench_handle_sgr_indexed,
        bench_handle_deccara,
        bench_data_and_format_for_gui,
        bench_build_snapshot,
        bench_build_snapshot_with_scrollback,
        bench_build_snapshot_wrapped_line,
        bench_build_snapshot_command_blocks,
        bench_build_snapshot_images,
        bench_kitty_place,
        bench_kitty_chunked_retransmit,
        bench_paced_replies,
        bench_reply_path,
        bench_insert_text_over_images,
        bench_sustained_output_at_capacity,
        bench_flood_pipeline,
        bench_scrolled_back_output,
        bench_alt_screen_transition_e2e,
        bench_scrollback_memory_realworld,
        bench_search_corpus,
        bench_search_corpus_100k,
        bench_cluster_text,
        bench_hint_targets,
        cluster_clock_probe,
);

criterion_main!(benches);
