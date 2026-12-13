// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A narrowing resize, a scroll region and a burst of reverse indexes, with the
//! idle tick compressing scrollback in between, must not write text onto a
//! compressed scrollback row.
//!
//! The byte stream is a `terminal_state` fuzz finding, replayed here with the
//! harness's own schedule: a 300x120 grid resized to 3x24 before chunk 5 of 10,
//! the idle tick (compact, then compress once compaction has nothing left)
//! after every third chunk, and a snapshot after every chunk, every second one
//! with a scroll window requested. The stream sets `DECSTBM 5;12`, so after the
//! shrink the cursor sits above the region on the top screen row, where a
//! reverse index outside the region used to step it into scrollback.

use freminal_terminal_emulator::interface::TerminalEmulator;

const CHUNKS: [&[u8]; 10] = [
    b" MM4\xff\xff\xff\x05K\x1b\\\x1b",
    b"[5;12r\x1b[5c=\n\xf4\xcc\x92maltoc 14",
    b"5\n\x00 146\n=\x00M",
    b"W\x00G\x00\x00\x00\nM\x1bM\x1b\x00M\x1b\n1H\x1bM\x1bM\x01\xca\x9a;tt",
    b"\x00\x00\nM\x1bM\x1b\x00M\x1b\n\x1b",
    b"M\x1bM\x1b\x00\x1bttp\x00M\x1b\nMW\x00G\x00\x00\x00\nM\x1b",
    b"M\x1b\x00M\x1b\n1H\x1b",
    b"M\x1b",
    b"M\x1b\x00",
    b"M",
];

/// The chunk before which the grid is resized.
const RESIZE_AT: usize = 5;
/// The idle tick runs after every this-many chunks.
const IDLE_TICK_EVERY: usize = 3;
/// Screen height before and after the resize, in rows.
const ROWS_BEFORE_RESIZE: usize = 120;
const ROWS_AFTER_RESIZE: usize = 24;
/// The harness's scroll-window seed byte.
const SEED: usize = 0x20;

#[test]
fn ri_burst_after_a_narrowing_resize_never_writes_to_compressed_scrollback() {
    let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
    emulator
        .set_win_size(300, ROWS_BEFORE_RESIZE, 8, 16)
        .expect("the initial size is valid");

    for (index, chunk) in CHUNKS.iter().enumerate() {
        if index == RESIZE_AT {
            emulator.handle_resize_event(3, ROWS_AFTER_RESIZE, 10, 20);
        }
        emulator.handle_incoming_data(chunk);
        emulator.internal.window_commands.clear();

        // The cursor row is never above the visible window. This is the
        // absolute row index, which a debug-assertion-free build would let
        // slide into scrollback without any other symptom.
        let height = if index < RESIZE_AT {
            ROWS_BEFORE_RESIZE
        } else {
            ROWS_AFTER_RESIZE
        };
        let buffer = emulator.internal.handler.buffer();
        let window_start = buffer.rows().len().saturating_sub(height);
        assert!(
            buffer.cursor().pos.y >= window_start,
            "chunk {index}: cursor row {} is above the window start {window_start}",
            buffer.cursor().pos.y
        );

        if index % IDLE_TICK_EVERY == IDLE_TICK_EVERY - 1 {
            let buffer = emulator.internal.handler.buffer_mut();
            if buffer.compact_idle_scrollback(1024) == 0 {
                let _ = buffer.compress_idle_scrollback(4096);
            }
        }

        let (offset, extra_rows) = if index % 2 == 1 {
            ((SEED + index) % 48, index % 6)
        } else {
            (0, 0)
        };
        emulator.set_requested_scroll_window(offset, extra_rows);
        drop(emulator.build_snapshot());
    }
}
