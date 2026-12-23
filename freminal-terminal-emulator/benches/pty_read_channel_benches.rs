// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Benchmark of the channel that carries a pane's PTY reads from its reader
//! thread to its consumer thread.
//!
//! The channel is built by the constructor production uses
//! (`pty_read_channel`). A producer thread stands in for the reader and sends
//! full 4096-byte [`PtyRead`]s; the consuming side drains them the way the GUI
//! consumer does: one blocking receive, then up to 64 more with `try_recv`,
//! once per batch. No parsing happens, so the number is the cost of moving the
//! reads (the sends, the receives, the wake-ups and, with a bounded channel,
//! the producer waiting for room), which the parse benchmarks do not include.
//!
//! Covers `bench_pty_read_channel`: `drain_batch64_4k` (2048 reads, 8 MiB).

// Benchmark harness, not production code: unwrap/expect on setup is acceptable.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use freminal_terminal_emulator::io::{PtyRead, pty_read_channel};
use std::hint::black_box;

/// Bytes in one read: the reader thread's buffer size.
const READ_BYTES: usize = 4096;

/// Reads sent per iteration.
const READS: usize = 2048;

/// The most reads the consumer takes after the one it waited for: the GUI
/// consumer's batch.
const BATCH_AFTER_FIRST: usize = 64;

fn bench_pty_read_channel(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_pty_read_channel");
    group.throughput(Throughput::Bytes(
        u64::try_from(READS * READ_BYTES).unwrap(),
    ));
    group.bench_function("drain_batch64_4k", |b| {
        b.iter(|| {
            let (tx, rx) = pty_read_channel();
            std::thread::scope(|scope| {
                scope.spawn(move || {
                    for _ in 0..READS {
                        tx.send(PtyRead {
                            buf: vec![b'x'; READ_BYTES],
                            read_amount: READ_BYTES,
                        })
                        .unwrap();
                    }
                });
                let mut total = 0_usize;
                while let Ok(first) = rx.recv() {
                    total += first.read_amount;
                    for _ in 0..BATCH_AFTER_FIRST {
                        match rx.try_recv() {
                            Ok(read) => total += read.read_amount,
                            Err(_) => break,
                        }
                    }
                }
                black_box(total)
            })
        });
    });
    group.finish();
}

criterion_group!(benches, bench_pty_read_channel);
criterion_main!(benches);
