// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Benchmarks for the session recorder.
//!
//! Uses only the public recording API (`start_recording`, `emit`, `join`), so
//! the same file compiles unchanged against older commits and the numbers can
//! be compared before and after a change to the writer.
//!
//! Covers:
//! - `write_pty_output/4MiB`: 1024 PTY-output events of 4096 bytes of
//!   colour text (SGR sequences, words, CRLF). One iteration starts a
//!   recording, emits every event, drops the handle and waits for the writer
//!   to finalise the file, so it measures the whole write path including the
//!   output size on disk.
//! - `write_tui_redraw/4MiB`: the same shape with full-screen redraw data
//!   (cursor-position sequences, colours, box drawing).
//! - `write_mixed_small/10k`: 10,000 small events cycling keyboard, PTY
//!   input, mouse move, mouse button and pane resize.
//! - `emit_accepted/4KiB`: the cost of one `emit` of a 4096-byte PTY-output event
//!   that the channel accepts, which is what the producing PTY thread pays. Each
//!   iteration emits a batch of 512 events, smaller than the channel capacity, into
//!   a fresh recording, so every send is accepted whatever the writer is doing.
//!   The throughput is set in events, so Criterion's `thrpt` is events per second
//!   while `time` is for one iteration, the whole batch of 512 emits.
//! - `emit_under_load/4KiB`: the concurrent-load bench. One recording on a channel
//!   of the production capacity is emitted into continuously while the writer
//!   drains it. The writer (compression and disk) is slower than the emitter, so
//!   most sends find the channel full and take the drop path; the accepted/dropped
//!   mix is decided by the writer's timing, so compare it only against runs on the
//!   same machine.
//!
//! There is no deterministic drop-path bench: a full channel on demand needs the
//! writer stalled, which the public API cannot do, and a test hook for it is
//! deliberately not added.

// Benchmark harness, not production code: unwrap/expect on setup is acceptable.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{cell::RefCell, path::PathBuf, time::Duration};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use freminal_terminal_emulator::recording::{
    EventPayload, RecordingJoinHandle, RecordingMetadata, TopologySnapshot, start_recording,
};

/// Bytes in one PTY-output event.
const CHUNK: usize = 4096;
/// PTY-output events per large benchmark (4 MiB in total).
const CHUNK_COUNT: usize = 1024;
/// Events in the small-event benchmark.
const SMALL_COUNT: usize = 10_000;
/// The production recording channel capacity.
const PRODUCTION_CAPACITY: usize = 4096;
/// Events per `emit_accepted` iteration: well below [`PRODUCTION_CAPACITY`] and below
/// the channel capacity the iteration's recording is started with, so no send can
/// find the channel full.
const ACCEPTED_BATCH: usize = 512;

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(10)
        .warm_up_time(Duration::from_millis(500))
        .measurement_time(Duration::from_secs(4))
        .with_plots()
}

fn metadata() -> RecordingMetadata {
    RecordingMetadata {
        freminal_version: "bench".to_string(),
        created_at: 0,
        term: "xterm-freminal".to_string(),
        initial_topology: TopologySnapshot { windows: vec![] },
        scrollback_limit: 10_000,
    }
}

fn out_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name)
}

/// Deterministic pseudo-random generator (64-bit LCG).
struct Lcg(u64);

impl Lcg {
    const fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    /// A value in `0..bound`.
    fn below(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound).unwrap();
        usize::try_from(self.next() % bound).unwrap()
    }
}

const WORDS: [&str; 16] = [
    "error",
    "warning",
    "compiling",
    "freminal",
    "terminal",
    "buffer",
    "src/main.rs",
    "finished",
    "running",
    "test",
    "passed",
    "ok",
    "cargo",
    "release",
    "target",
    "0.13.4",
];
const COLOURS: [&str; 6] = [
    "\x1b[1;32m",
    "\x1b[0;33m",
    "\x1b[1;31m",
    "\x1b[36m",
    "\x1b[38;5;208m",
    "\x1b[38;2;120;200;40m",
];
const BOX: [&str; 8] = ["─", "│", "┌", "┐", "└", "┘", "├", "┤"];

/// Fill `CHUNK`-sized blocks by repeatedly calling `piece`.
fn build_chunks(seed: u64, piece: &dyn Fn(&mut Lcg, &mut Vec<u8>)) -> Vec<Vec<u8>> {
    let mut rng = Lcg(seed);
    (0..CHUNK_COUNT)
        .map(|_| {
            let mut data = Vec::with_capacity(CHUNK + 64);
            while data.len() < CHUNK {
                piece(&mut rng, &mut data);
            }
            data.truncate(CHUNK);
            data
        })
        .collect()
}

fn colour_text_chunks() -> Vec<Vec<u8>> {
    build_chunks(1, &|rng, out| {
        out.extend_from_slice(COLOURS[rng.below(COLOURS.len())].as_bytes());
        for _ in 0..=rng.below(4) {
            out.extend_from_slice(WORDS[rng.below(WORDS.len())].as_bytes());
            out.push(b' ');
        }
        out.extend_from_slice(b"\x1b[0m");
        if rng.below(3) == 0 {
            out.extend_from_slice(b"\r\n");
        }
    })
}

fn tui_redraw_chunks() -> Vec<Vec<u8>> {
    build_chunks(2, &|rng, out| {
        let row = 1 + rng.below(50);
        let col = 1 + rng.below(200);
        out.extend_from_slice(format!("\x1b[{row};{col}H").as_bytes());
        out.extend_from_slice(COLOURS[rng.below(COLOURS.len())].as_bytes());
        for _ in 0..=rng.below(6) {
            out.extend_from_slice(BOX[rng.below(BOX.len())].as_bytes());
        }
        out.extend_from_slice(WORDS[rng.below(WORDS.len())].as_bytes());
        out.extend_from_slice(b"\x1b[0m");
    })
}

fn small_events() -> Vec<EventPayload> {
    (0..SMALL_COUNT)
        .map(|i| {
            let n = u32::try_from(i).unwrap();
            match i % 5 {
                0 => EventPayload::KeyboardInput {
                    window_id: 0,
                    pane_id: 0,
                    key_name: "Ctrl+C".to_string(),
                    modifiers: 2,
                    encoded: vec![0x03],
                },
                1 => EventPayload::PtyInput {
                    pane_id: 0,
                    data: b"ls\r".to_vec(),
                },
                2 => EventPayload::MouseMove {
                    window_id: 0,
                    pane_id: 0,
                    x: n % 200,
                    y: n % 50,
                    coalesced_count: 3,
                },
                3 => EventPayload::MouseButton {
                    window_id: 0,
                    pane_id: 0,
                    button: 0,
                    pressed: n % 2 == 0,
                    x: n % 200,
                    y: n % 50,
                },
                _ => EventPayload::PaneResize {
                    pane_id: 0,
                    cols: 80 + n % 120,
                    rows: 24 + n % 40,
                },
            }
        })
        .collect()
}

fn pty_events(chunks: Vec<Vec<u8>>) -> Vec<EventPayload> {
    chunks
        .into_iter()
        .map(|data| EventPayload::PtyOutput { pane_id: 0, data })
        .collect()
}

/// One full recording: start, emit every event, finalise.
fn record_all(path: &std::path::Path, events: Vec<EventPayload>) {
    let (handle, mut join) = start_recording(path, metadata(), events.len() + 1).unwrap();
    for event in events {
        handle.emit(event);
    }
    drop(handle);
    join.join();
}

fn bench_write(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    id: &str,
    file: &str,
    events: &[EventPayload],
    throughput: Throughput,
) {
    let path = out_path(file);
    group.throughput(throughput);
    group.bench_function(id, |b| {
        b.iter_batched(
            || events.to_vec(),
            |batch| record_all(&path, batch),
            BatchSize::PerIteration,
        );
    });
}

/// `emit_accepted/4KiB`: a batch of events that always fits the channel, emitted
/// into a recording started in the untimed setup. The events are built there too,
/// so the timed routine is the `emit` calls and nothing else. The handle is
/// returned so its drop (which lets the writer finalise) is not timed; the next
/// setup waits for that writer, so two writers never share the output file.
///
/// The throughput is `Elements(ACCEPTED_BATCH)`: Criterion's `thrpt` is events per
/// second, and `time` is per iteration, one batch of `ACCEPTED_BATCH` emits.
fn bench_emit_accepted(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
    chunk: &[u8],
) {
    let path = out_path("bench_emit_accepted.frec");
    let pending: RefCell<Option<RecordingJoinHandle>> = RefCell::new(None);
    group.throughput(Throughput::Elements(u64::try_from(ACCEPTED_BATCH).unwrap()));
    group.bench_function("emit_accepted/4KiB", |b| {
        b.iter_batched(
            || {
                if let Some(mut previous) = pending.borrow_mut().take() {
                    previous.join();
                }
                let (handle, join) =
                    start_recording(&path, metadata(), PRODUCTION_CAPACITY).unwrap();
                let events: Vec<EventPayload> = (0..ACCEPTED_BATCH)
                    .map(|_| EventPayload::PtyOutput {
                        pane_id: 0,
                        data: chunk.to_vec(),
                    })
                    .collect();
                (handle, join, events)
            },
            |(handle, join, events)| {
                for event in events {
                    handle.emit(event);
                }
                *pending.borrow_mut() = Some(join);
                handle
            },
            BatchSize::PerIteration,
        );
    });
}

fn bench_recording(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_recording");
    let total_bytes = u64::try_from(CHUNK * CHUNK_COUNT).unwrap();

    let colour = pty_events(colour_text_chunks());
    bench_write(
        &mut group,
        "write_pty_output/4MiB",
        "bench_pty_output.frec",
        &colour,
        Throughput::Bytes(total_bytes),
    );

    let tui = pty_events(tui_redraw_chunks());
    bench_write(
        &mut group,
        "write_tui_redraw/4MiB",
        "bench_tui_redraw.frec",
        &tui,
        Throughput::Bytes(total_bytes),
    );

    let small = small_events();
    bench_write(
        &mut group,
        "write_mixed_small/10k",
        "bench_mixed_small.frec",
        &small,
        Throughput::Elements(u64::try_from(SMALL_COUNT).unwrap()),
    );

    let chunk = colour_text_chunks().swap_remove(0);
    bench_emit_accepted(&mut group, &chunk);

    group.throughput(Throughput::Bytes(u64::try_from(CHUNK).unwrap()));
    group.bench_function("emit_under_load/4KiB", |b| {
        let (handle, mut join) = start_recording(
            &out_path("bench_emit_only.frec"),
            metadata(),
            PRODUCTION_CAPACITY,
        )
        .unwrap();
        b.iter(|| {
            handle.emit(EventPayload::PtyOutput {
                pane_id: 0,
                data: chunk.clone(),
            });
        });
        drop(handle);
        join.join();
    });

    group.finish();
}

criterion_group! {
    name = benches;
    config = configure();
    targets = bench_recording
}
criterion_main!(benches);
