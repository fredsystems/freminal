// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Benchmarks for the kitty file-transfer protocol (OSC 5113).
//!
//! Every benchmark drives a real [`TerminalState`] the way the PTY thread
//! does: OSC 5113 bytes go in through `handle_incoming_data`, the paced reply
//! streams are pumped, and the replies are drained from the bounded channel
//! the writer thread would read. Home is a temporary directory, so nothing
//! touches the real one. Session creation, consent and file creation happen in
//! the untimed setup of each iteration.
//!
//! Covers (all on a 4 MiB file, half compressible and half noise, in
//! 4096-byte data packets, unless the ID says otherwise):
//! - `send_plain`: a send session writing the file, through to the committed
//!   file at `finish`
//! - `send_zlib`: the same with `zip=zlib`
//! - `receive_serve`: a receive session serving the file as data replies
//! - `rsync_signature`: a send session offering an existing file as a delta;
//!   the signature of the old file is produced and drained
//! - `rsync_delta_apply`: the delta (a few blocks differ) is streamed in and
//!   the new file is committed
//! - `rsync_delta_generate`: a receive session fed the client's signature
//!   produces the delta of the local file
//! - `chunk_parse/4096`: one 4096-byte data packet parsed and written to a
//!   live session

// Benchmark harness, not production code: unwrap/expect on setup is acceptable.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use criterion::{BatchSize, BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use crossbeam_channel::{Receiver, bounded};
use freminal_common::{
    base64,
    buffer_states::{consent::ConsentDecision, window_manipulation::WindowManipulation},
    host_capabilities::{FileTransferPolicy, HostCapabilities},
    pty_write::PtyWrite,
};
use freminal_terminal_emulator::{
    interface::REPLY_QUEUE_CAPACITY,
    state::internal::TerminalState,
    terminal_handler::{PacedProgress, PumpTrigger},
};

/// The size of the file every benchmark moves.
const FILE_LEN: usize = 4 * 1024 * 1024;
/// The raw bytes in one data packet.
const CHUNK: usize = 4096;

fn configure() -> Criterion {
    Criterion::default()
        .sample_size(10)
        .warm_up_time(Duration::from_millis(300))
        .measurement_time(Duration::from_secs(2))
        .with_plots()
}

// ---------------------------------------------------------------
// Rig
// ---------------------------------------------------------------

/// A state wired to a bounded reply channel, with a byte counter standing in
/// for the writer thread.
struct Rig {
    state: TerminalState,
    rx: Receiver<PtyWrite>,
    queued: Arc<AtomicUsize>,
    home: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let (tx, rx) = bounded(REPLY_QUEUE_CAPACITY);
        let queued = Arc::new(AtomicUsize::new(0));
        let mut state = TerminalState::new(tx, None);
        state.handler.set_reply_budget(Arc::clone(&queued));
        state.handler.set_host_capabilities(HostCapabilities {
            file_transfer: FileTransferPolicy::Ask,
            ..HostCapabilities::default()
        });
        let home = freminal_common::test_temp::tempdir().expect("temporary home");
        state.handler.set_file_transfer_home(home.path());
        Self {
            state,
            rx,
            queued,
            home,
        }
    }

    fn home(&self) -> &Path {
        self.home.path()
    }

    fn feed_bytes(&mut self, bytes: &[u8]) {
        self.state.handle_incoming_data(bytes);
    }

    /// Feed one OSC 5113 command whose body is `key=value;...` text.
    fn feed(&mut self, body: &str) {
        self.feed_bytes(format!("\x1b]5113;{body}\x1b\\").as_bytes());
    }

    /// The user agrees to the one pending consent request.
    fn allow(&mut self) {
        let id = std::mem::take(&mut self.state.window_commands)
            .into_iter()
            .find_map(|command| match command {
                WindowManipulation::RequestConsent { id, .. } => Some(id),
                _ => None,
            })
            .expect("a consent request");
        let _ = self.state.handler.deliver_consent(
            id,
            freminal_common::buffer_states::consent::ConsentAnswer::Decided(
                ConsentDecision::Allowed,
            ),
        );
    }

    fn pump_once(&mut self) -> PacedProgress {
        let progress = self.state.pump_paced_replies(PumpTrigger::Activity);
        let queued = self.state.handler.take_window_commands();
        self.state.window_commands.extend(queued);
        progress
    }

    fn drain(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Ok(PtyWrite::Write(bytes)) = self.rx.try_recv() {
            self.queued.fetch_sub(bytes.len(), Ordering::Relaxed);
            out.push(bytes);
        }
        out
    }

    /// Pump until the writer has everything there is to send, and return it.
    ///
    /// It stops only when no pump is due at once. That covers output waiting
    /// behind a partly applied packet, which the handler reports as due, and an
    /// empty drain alone does not say it: a pump can yield with its replies
    /// still to come. A run that never settles panics instead of hanging.
    fn replies(&mut self) -> Vec<Vec<u8>> {
        const SAFETY_ROUNDS: usize = 1_000_000;
        let mut out = Vec::new();
        for _ in 0..SAFETY_ROUNDS {
            for _ in 0..64 {
                if !matches!(self.pump_once(), PacedProgress::Yielded) {
                    break;
                }
            }
            let got = self.drain();
            let due = self.state.handler.time_until_paced_retry() == Some(Duration::ZERO);
            if got.is_empty() && !due {
                return out;
            }
            out.extend(got);
        }
        panic!("the transfer did not settle");
    }

    /// A send session `s1` at quiet level `q`, accepted by the user, its
    /// replies read.
    fn accepted_send(q: u8) -> Self {
        let mut rig = Self::new();
        rig.feed(&format!("ac=send;id=s1;q={q}"));
        rig.allow();
        let _ = rig.replies();
        rig
    }
}

// ---------------------------------------------------------------
// Data and wire helpers
// ---------------------------------------------------------------

/// `len` bytes that do not repeat, the same every time for one `seed`.
fn noise(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state.to_le_bytes()[3]
        })
        .collect()
}

/// The benchmark file: a compressible first half, then noise.
fn content() -> Vec<u8> {
    let mut bytes = b"hello file transfer world\n"
        .iter()
        .copied()
        .cycle()
        .take(FILE_LEN / 2)
        .collect::<Vec<u8>>();
    bytes.extend(noise(FILE_LEN / 2, 7));
    bytes
}

/// `content()` with a few whole blocks rewritten.
#[cfg(unix)]
fn edited(old: &[u8]) -> Vec<u8> {
    let mut new = old.to_vec();
    for at in [old.len() / 8, old.len() / 2, old.len() - old.len() / 8] {
        new[at..at + CHUNK].fill(0xAA);
    }
    new
}

fn zlib(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(bytes).expect("compress");
    encoder.finish().expect("finish compression")
}

fn b64(text: &str) -> String {
    base64::encode_unpadded(text.as_bytes())
}

/// The `file` command for `path`, with `extra` keys.
fn file_command(id: &str, fid: &str, path: &str, extra: &str) -> String {
    format!("ac=file;id={id};fid={fid};n={}{extra}", b64(path))
}

/// `bytes` as complete OSC 5113 `data` packets of [`CHUNK`] bytes and a final
/// `end_data`.
fn frames(id: &str, fid: &str, bytes: &[u8]) -> Vec<Vec<u8>> {
    let chunks: Vec<&[u8]> = bytes.chunks(CHUNK).collect();
    chunks
        .iter()
        .enumerate()
        .map(|(n, chunk)| {
            let action = if n + 1 == chunks.len() {
                "end_data"
            } else {
                "data"
            };
            format!(
                "\x1b]5113;ac={action};id={id};fid={fid};d={}\x1b\\",
                base64::encode_unpadded(chunk)
            )
            .into_bytes()
        })
        .collect()
}

/// The decoded bytes carried by the `data` and `end_data` replies.
#[cfg(unix)]
fn payload(replies: &[Vec<u8>]) -> Vec<u8> {
    replies
        .iter()
        .filter_map(|raw| {
            let text = String::from_utf8_lossy(raw);
            let body = text.strip_prefix("\x1b]5113;")?.strip_suffix("\x1b\\")?;
            let mut items = body.split(';');
            if !matches!(items.next()?, "ac=data" | "ac=end_data") {
                return None;
            }
            let encoded = items.find_map(|item| item.strip_prefix("d="))?;
            base64::decode(encoded.as_bytes()).ok()
        })
        .flatten()
        .collect()
}

fn bytes_throughput(len: usize) -> Throughput {
    Throughput::Bytes(u64::try_from(len).expect("fits"))
}

fn feed_all(rig: &mut Rig, frames: &[Vec<u8>]) {
    for frame in frames {
        rig.feed_bytes(frame);
    }
}

// ---------------------------------------------------------------
// Send direction
// ---------------------------------------------------------------

/// A send session with file `f1` (`a.bin`) opened, `extra` keys on its `file`
/// command, ready for data.
fn send_ready(extra: &str) -> Rig {
    let mut rig = Rig::accepted_send(2);
    rig.feed(&file_command("s1", "f1", "a.bin", extra));
    let _ = rig.replies();
    rig
}

/// Stream `frames` into the session and finish it.
fn send_and_finish(rig: &mut Rig, frames: &[Vec<u8>]) {
    feed_all(rig, frames);
    rig.feed("ac=finish;id=s1");
    let _ = rig.replies();
}

fn bench_send(group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>) {
    let original = content();
    let plain = frames("s1", "f1", &original);
    let zipped = frames("s1", "f1", &zlib(&original));

    for (name, extra, packets) in [
        ("send_plain", "", &plain),
        ("send_zlib", ";zip=zlib", &zipped),
    ] {
        // Once, outside the measurement: the file really is committed.
        let mut rig = send_ready(extra);
        send_and_finish(&mut rig, packets);
        assert_eq!(
            std::fs::read(rig.home().join("a.bin")).expect("committed file"),
            original,
            "{name} committed the wrong bytes"
        );

        group.throughput(bytes_throughput(FILE_LEN));
        group.bench_function(BenchmarkId::new(name, "4MiB"), |b| {
            b.iter_batched_ref(
                || send_ready(extra),
                |rig| send_and_finish(rig, packets),
                BatchSize::PerIteration,
            );
        });
    }
}

fn bench_chunk_parse(group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>) {
    let data = noise(CHUNK * 2, 3);
    let packet = frames("s1", "f1", &data)
        .into_iter()
        .next()
        .expect("a data packet");

    // Once, outside the measurement: the packet is accepted. A session commits
    // only when its stream ends, so the measured packet, followed by the
    // closing one, must commit the whole of `data`. Errors are hidden at the
    // quiet level the session runs at, so the file is what proves it.
    {
        let mut rig = send_ready("");
        rig.feed_bytes(&packet);
        send_and_finish(&mut rig, &frames("s1", "f1", &data)[1..]);
        assert_eq!(
            std::fs::read(rig.home().join("a.bin")).expect("committed file"),
            data,
            "chunk_parse: the packet was not accepted"
        );
    }
    group.throughput(bytes_throughput(CHUNK));
    group.bench_function(BenchmarkId::new("chunk_parse", CHUNK), |b| {
        b.iter_batched_ref(
            || send_ready(""),
            |rig| rig.feed_bytes(&packet),
            BatchSize::PerIteration,
        );
    });
}

// ---------------------------------------------------------------
// Receive direction
// ---------------------------------------------------------------

/// A receive session `r1` over `~/src.bin`, accepted, listing read, with the
/// file's data requested as `d1` (`extra` keys on the request) but not yet
/// answered.
///
/// Unix only: the request names an absolute path in the form the listing
/// reports it, and there is no helper that gives that wire form for a Windows
/// path.
#[cfg(unix)]
fn receive_ready(old: &[u8], extra: &str) -> (Rig, String) {
    let mut rig = Rig::new();
    std::fs::write(rig.home().join("src.bin"), old).expect("write the served file");
    rig.feed("ac=receive;id=r1;sz=1;q=2");
    rig.feed(&file_command("r1", "f1", "~/src.bin", ""));
    rig.allow();
    let _ = rig.replies();
    // A data request names the path as the listing reported it, which is the
    // absolute path; the tests' own helpers write it the same way.
    let path = rig.home().join("src.bin");
    let request = file_command("r1", "d1", path.to_str().expect("UTF-8 path"), extra);
    (rig, request)
}

#[cfg(unix)]
fn bench_receive_serve(
    group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>,
) {
    let original = content();

    let (mut rig, request) = receive_ready(&original, "");
    rig.feed(&request);
    let served = rig.replies();
    assert_eq!(served.len(), FILE_LEN / CHUNK, "the file was served whole");
    assert!(
        served
            .last()
            .is_some_and(|raw| raw.starts_with(b"\x1b]5113;ac=end_data;")),
        "the stream ends with end_data"
    );
    assert_eq!(payload(&served), original, "the served bytes are the file");

    group.throughput(bytes_throughput(FILE_LEN));
    group.bench_function(BenchmarkId::new("receive_serve", "4MiB"), |b| {
        b.iter_batched_ref(
            || receive_ready(&original, ""),
            |(rig, request)| {
                rig.feed(request);
                rig.replies()
            },
            BatchSize::PerIteration,
        );
    });
}

// ---------------------------------------------------------------
// rsync
// ---------------------------------------------------------------

#[cfg(unix)]
mod rsync_benches {
    use freminal_terminal_emulator::terminal_handler::rsync::{
        DeltaGenerator, Progress, SignatureParser, SignatureWriter, default_block_size,
    };

    use super::{
        BatchSize, BenchmarkId, FILE_LEN, Rig, bytes_throughput, content, edited, feed_all,
        file_command, frames, payload, receive_ready, send_and_finish,
    };

    /// The signature of `old`, as a client would produce it.
    fn signature_of(old: &[u8]) -> Vec<u8> {
        let mut writer = SignatureWriter::new(
            std::io::Cursor::new(old.to_vec()),
            default_block_size(u64::try_from(old.len()).expect("fits")),
        )
        .expect("signature writer");
        let mut out = Vec::new();
        while matches!(
            writer.fill(&mut out, 1 << 20).expect("signature"),
            Progress::More
        ) {}
        out
    }

    /// The delta that turns the file `signature` describes into `new`.
    fn delta_against(signature: &[u8], new: &[u8]) -> Vec<u8> {
        let mut parser = SignatureParser::new();
        parser.feed(signature).expect("parse signature");
        let parsed = parser.finish().expect("finish signature");
        let mut generator =
            DeltaGenerator::new(parsed, std::io::Cursor::new(new.to_vec())).expect("generator");
        let mut delta = Vec::new();
        while matches!(
            generator.fill(&mut delta, 1 << 20).expect("delta"),
            Progress::More
        ) {}
        delta
    }

    /// A send session with `old` at `a.bin` and the file offered as a delta.
    /// The signature is produced when the session is next pumped.
    fn send_rsync_ready(old: &[u8]) -> Rig {
        let mut rig = Rig::accepted_send(0);
        std::fs::write(rig.home().join("a.bin"), old).expect("write the old file");
        rig.feed(&file_command("s1", "f1", "a.bin", ";tt=rsync"));
        rig
    }

    pub fn bench(group: &mut criterion::BenchmarkGroup<'_, criterion::measurement::WallTime>) {
        let old = content();
        let new = edited(&old);
        let signature = signature_of(&old);
        let delta = delta_against(&signature, &new);
        let delta_frames = frames("s1", "f1", &delta);
        let signature_frames = frames("r1", "d1", &signature);

        // Once, outside the measurement: the paths do what the names say.
        {
            let mut rig = send_rsync_ready(&old);
            let heard = rig.replies();
            assert_eq!(payload(&heard), signature, "the signature is the client's");
            send_and_finish(&mut rig, &delta_frames);
            assert_eq!(
                std::fs::read(rig.home().join("a.bin")).expect("updated file"),
                new,
                "the delta was applied"
            );

            let (mut rig, request) = receive_ready(&new, ";tt=rsync");
            rig.feed(&request);
            let _ = rig.replies();
            feed_all(&mut rig, &signature_frames);
            assert_eq!(
                payload(&rig.replies()),
                delta,
                "the delta of the local file is produced"
            );
        }

        group.throughput(bytes_throughput(FILE_LEN));
        group.bench_function(BenchmarkId::new("rsync_signature", "4MiB"), |b| {
            b.iter_batched_ref(
                || {
                    let rig = Rig::accepted_send(0);
                    std::fs::write(rig.home().join("a.bin"), &old).expect("write the old file");
                    rig
                },
                |rig| {
                    rig.feed(&file_command("s1", "f1", "a.bin", ";tt=rsync"));
                    rig.replies()
                },
                BatchSize::PerIteration,
            );
        });

        group.bench_function(BenchmarkId::new("rsync_delta_apply", "4MiB"), |b| {
            b.iter_batched_ref(
                || {
                    let mut rig = send_rsync_ready(&old);
                    let _ = rig.replies();
                    rig
                },
                |rig| send_and_finish(rig, &delta_frames),
                BatchSize::PerIteration,
            );
        });

        group.bench_function(BenchmarkId::new("rsync_delta_generate", "4MiB"), |b| {
            b.iter_batched_ref(
                || {
                    let (mut rig, request) = receive_ready(&new, ";tt=rsync");
                    rig.feed(&request);
                    let _ = rig.replies();
                    rig
                },
                |rig| {
                    feed_all(rig, &signature_frames);
                    rig.replies()
                },
                BatchSize::PerIteration,
            );
        });
    }
}

// ---------------------------------------------------------------
// Group
// ---------------------------------------------------------------

fn bench_file_transfer(c: &mut Criterion) {
    let mut group = c.benchmark_group("bench_file_transfer");
    bench_send(&mut group);
    #[cfg(unix)]
    bench_receive_serve(&mut group);
    #[cfg(unix)]
    rsync_benches::bench(&mut group);
    bench_chunk_parse(&mut group);
    group.finish();
}

criterion_group!(
    name = benches;
    config = configure();
    targets = bench_file_transfer,
);

criterion_main!(benches);
