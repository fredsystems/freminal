// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Compressed scrollback through the public API only.
//!
//! An integration test builds `freminal-buffer` without `cfg(test)`, so this
//! runs the debug-build consistency checks the way every other crate's tests
//! and the fuzz targets do: the O(1) tallies on every operation, and the
//! O(rows) walks only at the operations that can change what they check. It
//! drives every way a compressed block's row count can change (compression,
//! front eviction through line feeds, restoration, ED 3, a resize, a screen
//! switch) and relies on those checks to panic if the bookkeeping drifts.

use freminal_buffer::buffer::Buffer;
use freminal_common::buffer_states::tchar::TChar;

const WIDTH: usize = 16;
const HEIGHT: usize = 4;
const SCROLLBACK_LIMIT: usize = 120;

fn write_line(buf: &mut Buffer, number: usize) {
    let text: Vec<TChar> = format!("line{number:05}")
        .bytes()
        .map(TChar::Ascii)
        .collect();
    buf.insert_text(&text);
    buf.handle_lf();
    buf.handle_cr();
}

/// Write `count` lines starting at `first`, compacting and compressing the
/// scrollback every `period` lines the way the idle tick does.
fn write_lines(buf: &mut Buffer, first: usize, count: usize, period: usize) {
    for n in first..first + count {
        write_line(buf, n);
        if n % period == 0 {
            let _ = buf.compact_idle_scrollback(usize::MAX);
            let _ = buf.compress_idle_scrollback(usize::MAX);
        }
    }
}

fn compressed_bytes(buf: &Buffer) -> usize {
    buf.heap_bytes().blocks_bytes
}

#[test]
fn line_feeds_past_the_scrollback_limit_evict_compressed_rows() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(SCROLLBACK_LIMIT);

    write_lines(&mut buf, 0, 3 * SCROLLBACK_LIMIT, 40);

    assert!(
        compressed_bytes(&buf) > 0,
        "the run must leave compressed scrollback behind"
    );
}

#[test]
fn erasing_scrollback_after_compression_keeps_the_bookkeeping_consistent() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(SCROLLBACK_LIMIT);
    write_lines(&mut buf, 0, SCROLLBACK_LIMIT, 30);
    assert!(compressed_bytes(&buf) > 0);

    buf.erase_scrollback();
    write_lines(&mut buf, 1000, SCROLLBACK_LIMIT, 30);

    assert!(compressed_bytes(&buf) > 0);
}

#[test]
fn resizing_and_switching_screens_over_compressed_scrollback() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(SCROLLBACK_LIMIT);
    write_lines(&mut buf, 0, SCROLLBACK_LIMIT, 30);
    assert!(compressed_bytes(&buf) > 0);

    // The compressed primary is parked while the alternate screen is up, and
    // is resized there.
    buf.switch_to_alternate();
    let _ = buf.set_size(WIDTH - 4, HEIGHT + 2, 0);
    write_lines(&mut buf, 2000, 20, 1000);
    buf.switch_to_primary();

    let _ = buf.set_size(WIDTH + 4, HEIGHT, 0);
    write_lines(&mut buf, 3000, SCROLLBACK_LIMIT, 30);
    buf.full_reset();

    assert_eq!(compressed_bytes(&buf), 0, "a reset frees every block");
}
