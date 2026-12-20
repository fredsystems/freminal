//! Throughput of `FileDescriptor` reads and writes through a pipe.
//!
//! freminal's PTY thread reads the pseudo-terminal master in 4 KiB chunks
//! through `FileDescriptor`'s `Read` impl, and writes input through its
//! `Write` impl. A pipe exercises the same two calls without a pseudo-terminal
//! line discipline in the measurement. Each iteration writes four 4 KiB chunks
//! (well inside the 64 KiB Linux pipe buffer, so no write blocks) and reads
//! them back.

use std::hint::black_box;
use std::io::{Read, Write};

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use filedescriptor::Pipe;

const CHUNK: usize = 4096;
const CHUNKS: usize = 4;
const BYTES_PER_ITERATION: u64 = 16_384;

fn bench_pipe_io(c: &mut Criterion) {
    let mut group = c.benchmark_group("pipe_io");
    group.throughput(Throughput::Bytes(BYTES_PER_ITERATION));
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
            }
            for _ in 0..CHUNKS {
                if let Err(e) = pipe.read.read_exact(&mut inbuf) {
                    panic!("reading the pipe failed: {e}");
                }
            }
            black_box(&inbuf);
        });
    });
    group.finish();
}

criterion_group!(benches, bench_pipe_io);
criterion_main!(benches);
