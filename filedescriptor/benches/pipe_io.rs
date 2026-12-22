//! Throughput of `FileDescriptor` reads and writes through a pipe.
//!
//! freminal's PTY thread reads the pseudo-terminal master in 4 KiB chunks
//! through `FileDescriptor`'s `Read` impl, and writes input through its
//! `Write` impl. A pipe exercises the same two calls without a pseudo-terminal
//! line discipline in the measurement. Each iteration writes one 4 KiB chunk
//! and reads it back, four times in turn. Only one chunk is ever in flight, so
//! no write can block: a chunk fits the default pipe buffer of every platform
//! (about 4 KiB on Windows, 64 KiB on Linux).
//!
//! Two IDs:
//!
//! - `write_read_4x4k` is the write-then-read loop above.
//! - `poll_read_4x4k` (Unix only) does the same loop but calls `poll` with no
//!   timeout before each read, on the data pipe's read end and on the read end
//!   of a second, idle pipe, as the PTY reader waits on the master and its wake
//!   pipe. Each iteration does `CHUNKS` (4) polls and reads, so the difference
//!   between the two IDs is the cost of four waits; the per-read cost is that
//!   difference divided by `CHUNKS`.

use std::hint::black_box;
use std::io::{Read, Write};

use conv2::ValueInto;
use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use filedescriptor::Pipe;
#[cfg(unix)]
use filedescriptor::{AsRawFileDescriptor, POLLIN, pollfd};

const CHUNK: usize = 4096;
const CHUNKS: usize = 4;

fn bench_pipe_io(c: &mut Criterion) {
    let bytes_per_iteration: u64 = match (CHUNK * CHUNKS).value_into() {
        Ok(bytes) => bytes,
        Err(e) => panic!("the iteration size does not fit a u64: {e}"),
    };
    let mut group = c.benchmark_group("pipe_io");
    group.throughput(Throughput::Bytes(bytes_per_iteration));
    let mut pipe = match Pipe::new() {
        Ok(pipe) => pipe,
        Err(e) => panic!("creating the pipe failed: {e}"),
    };
    let out = [0x41_u8; CHUNK];
    let mut inbuf = [0_u8; CHUNK];
    group.bench_function("write_read_4x4k", |b| {
        b.iter(|| {
            for _ in 0..CHUNKS {
                if let Err(e) = pipe.write.write_all(black_box(&out)) {
                    panic!("writing the pipe failed: {e}");
                }
                if let Err(e) = pipe.read.read_exact(&mut inbuf) {
                    panic!("reading the pipe failed: {e}");
                }
            }
            black_box(&inbuf);
        });
    });
    // Gated to Unix: filedescriptor's Windows `poll` only works with sockets,
    // so a pipe cannot be polled there.
    #[cfg(unix)]
    {
        let idle = match Pipe::new() {
            Ok(pipe) => pipe,
            Err(e) => panic!("creating the idle pipe failed: {e}"),
        };
        let mut fds = [
            pollfd {
                fd: pipe.read.as_raw_file_descriptor(),
                events: POLLIN,
                revents: 0,
            },
            pollfd {
                fd: idle.read.as_raw_file_descriptor(),
                events: POLLIN,
                revents: 0,
            },
        ];
        group.bench_function("poll_read_4x4k", |b| {
            b.iter(|| {
                for _ in 0..CHUNKS {
                    if let Err(e) = pipe.write.write_all(black_box(&out)) {
                        panic!("writing the pipe failed: {e}");
                    }
                    for fd in &mut fds {
                        fd.revents = 0;
                    }
                    if let Err(e) = filedescriptor::poll(&mut fds, None) {
                        panic!("polling the pipes failed: {e}");
                    }
                    assert!(
                        fds[0].revents & POLLIN != 0,
                        "the data pipe was not reported readable"
                    );
                    if let Err(e) = pipe.read.read_exact(&mut inbuf) {
                        panic!("reading the pipe failed: {e}");
                    }
                }
                black_box(&inbuf);
            });
        });
    }
    group.finish();
}

criterion_group!(benches, bench_pipe_io);
criterion_main!(benches);
