//! Fuzz the whole emulator pipeline end to end, headlessly.
//!
//! Builds a PTY-less `TerminalEmulator` with `TerminalEmulator::new_headless`
//! (which wraps a `TerminalState` constructed with a live write channel),
//! resizes it, then feeds it the input in chunks through
//! `handle_incoming_data`: parser, handler, buffer, image store and reply
//! generation all run. At most `MAX_SNAPSHOTS` evenly spaced snapshots are
//! built per input, plus one after the last chunk, which exercises the
//! visible-window flattening and its change-tracking cache.
//!
//! Host capabilities are set before any byte is fed: OSC 99 (kitty desktop
//! notifications) is supported with every optional feature on (activation and
//! close reports, focus, auto-expiry, urgency, standard sound names, body,
//! buttons, icons), so the handler's reassembly, query, close and alive paths
//! run instead of returning at the unsupported gate. Kitty graphics file
//! transmission stays refused, which keeps this target away from host files.
//!
//! Input layout: byte 0 is the column count seed, byte 1 the row count seed,
//! byte 2 seeds the chunk lengths; the remainder is the terminal byte stream.
//! The size bytes index the `COLUMN_SIZES` and `ROW_SIZES` tables of the
//! `freminal_fuzz` crate (modulo their length), which hold the edge sizes
//! (1 to 5, 80, 132, 256, 300 columns; 1 to 5, 24, 120 rows) that a bare byte
//! would rarely or never reach. The cell is 8x16 pixels. Inputs shorter than
//! three bytes are ignored.
//!
//! The terminal is resized once, mid-stream, so reflow, placement rescaling,
//! eviction and the translation of saved cursors and anchors run on populated
//! content. The resize happens just before the chunk at index
//! `chunks.len() / 2` is fed. The new grid swaps the two header bytes (the row
//! seed gives the columns and the column seed gives the rows, each through
//! its table) and the cell becomes 10x20 pixels, so the resize always changes the
//! cell size even when the swapped grid equals the first one. It goes through
//! `handle_resize_event`, the call the PTY thread makes for a GUI resize.
//!
//! Every `IDLE_TICK_EVERY` chunks the idle tick the PTY thread runs is
//! repeated: compact scrollback rows, and compress them into blocks once
//! compaction has nothing left to do, with the GUI's budgets. Every second
//! snapshot is built with a scroll window requested (an offset and a number of
//! extra rows above it, both derived from the chunk-length seed and the chunk
//! index), so the scrolled and fold-extended flatten paths run too; the others
//! are built at the live bottom.
//!
//! After every chunk the reply channel (DA, CPR, ...) and the pending window
//! command queue are drained, so they cannot grow without bound across a long
//! input. Each reply is checked with `freminal_fuzz::check_reply_bytes`: no CR,
//! LF, NUL or DEL, no C0 control other than ESC and BEL, and no `DCS tmux;`
//! framing. Application text reaches a reply only through hex-encoded names,
//! numbers and sanitised identifiers, so a reply holding any of those bytes
//! means the application could inject input into itself. Resize
//! notifications and other non-reply messages are not checked.
//!
//! WARNING: this target can drive kitty graphics `t=f` / `t=t` / `t=s`
//! transmission, which reads arbitrary paths and deletes kitty-marked temporary
//! files and shared-memory segments. Run it only inside a sandbox (private
//! `/tmp`, `/dev/shm`, no network); no input filtering is done here.
//!
//! Invariant asserted: every reply passes `check_reply_bytes`, and the target
//! does not panic, hang or run out of memory.

#![no_main]

use freminal_common::host_capabilities::{
    HostCapabilities, KittyFileTransmission, Osc99ActivationReport, Osc99AutoExpiry,
    Osc99BodySupport, Osc99ButtonSupport, Osc99CloseEvents, Osc99Features, Osc99FocusSupport,
    Osc99IconSupport, Osc99SoundNames, Osc99Support, Osc99UrgencySupport,
};
use freminal_common::pty_write::PtyWrite;
use freminal_fuzz::{check_reply_bytes, grid_size, snapshot_spacing, split_chunks};
use freminal_terminal_emulator::interface::TerminalEmulator;
use libfuzzer_sys::fuzz_target;

/// Cell size before the resize, in pixels.
const CELL_WIDTH_PX: usize = 8;
const CELL_HEIGHT_PX: usize = 16;

/// Cell size after the resize, in pixels.
const RESIZED_CELL_WIDTH_PX: usize = 10;
const RESIZED_CELL_HEIGHT_PX: usize = 20;

/// Most snapshots built at even spacing per input; one more follows the last
/// chunk.
const MAX_SNAPSHOTS: usize = 16;

/// Run the idle tick after every this-many chunks.
const IDLE_TICK_EVERY: usize = 3;

/// Rows the idle tick may compact per call, as in the GUI's PTY thread.
const IDLE_COMPACTION_BUDGET: usize = 1024;

/// Rows the idle tick may compress per call, as in the GUI's PTY thread.
const IDLE_COMPRESSION_BUDGET: usize = 4096;

/// Requested scroll offsets cycle through `0..SCROLL_OFFSET_RANGE`.
const SCROLL_OFFSET_RANGE: usize = 48;

/// Requested extra fold rows cycle through `0..EXTRA_ROWS_RANGE`.
const EXTRA_ROWS_RANGE: usize = 6;

/// The host capabilities every run uses: OSC 99 with every optional feature,
/// and kitty graphics file transmission refused.
const HOST_CAPABILITIES: HostCapabilities = HostCapabilities {
    osc99: Osc99Support::Supported(Osc99Features {
        activation_report: Osc99ActivationReport::Reported,
        close_events: Osc99CloseEvents::Reported,
        activation_focus: Osc99FocusSupport::Supported,
        auto_expiry: Osc99AutoExpiry::Supported,
        urgency: Osc99UrgencySupport::Supported,
        sound_names: Osc99SoundNames::Standard,
        body: Osc99BodySupport::Supported,
        buttons: Osc99ButtonSupport::Supported,
        icons: Osc99IconSupport::Supported,
    }),
    kitty_file_transmission: KittyFileTransmission::Refused,
};

fuzz_target!(|data: &[u8]| {
    let [cols_byte, rows_byte, seed, stream @ ..] = data else {
        return;
    };
    let (cols, rows) = grid_size(*cols_byte, *rows_byte);
    let (resized_cols, resized_rows) = grid_size(*rows_byte, *cols_byte);

    let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
    emulator
        .internal
        .handler
        .set_host_capabilities(HOST_CAPABILITIES);
    if emulator
        .set_win_size(cols, rows, CELL_WIDTH_PX, CELL_HEIGHT_PX)
        .is_err()
    {
        return;
    }

    let chunks = split_chunks(*seed, 4, stream);
    let last = chunks.len().saturating_sub(1);
    let resize_at = chunks.len() / 2;
    let spacing = snapshot_spacing(chunks.len(), MAX_SNAPSHOTS);
    let mut snapshots_built = 0usize;
    for (index, chunk) in chunks.into_iter().enumerate() {
        if index == resize_at {
            emulator.handle_resize_event(
                resized_cols,
                resized_rows,
                RESIZED_CELL_WIDTH_PX,
                RESIZED_CELL_HEIGHT_PX,
            );
        }
        emulator.handle_incoming_data(chunk);

        emulator.internal.window_commands.clear();
        for write in write_rx.try_iter() {
            if let PtyWrite::Write(reply) = write {
                assert_eq!(
                    check_reply_bytes(&reply),
                    Ok(()),
                    "reply carries a byte replies must not: {reply:?}"
                );
            }
        }

        if index % IDLE_TICK_EVERY == IDLE_TICK_EVERY - 1 {
            // Compact first, compress second, as the PTY thread's idle tick does.
            let buffer = emulator.internal.handler.buffer_mut();
            if buffer.compact_idle_scrollback(IDLE_COMPACTION_BUDGET) == 0 {
                let _ = buffer.compress_idle_scrollback(IDLE_COMPRESSION_BUDGET);
            }
        }

        if (index + 1) % spacing == 0 || index == last {
            let (offset, extra_rows) = if snapshots_built % 2 == 1 {
                (
                    (usize::from(*seed) + index) % SCROLL_OFFSET_RANGE,
                    index % EXTRA_ROWS_RANGE,
                )
            } else {
                (0, 0)
            };
            emulator.set_requested_scroll_window(offset, extra_rows);
            drop(emulator.build_snapshot());
            snapshots_built += 1;
        }
    }
});
