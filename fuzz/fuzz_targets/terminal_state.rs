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
//! OSC 52 clipboard reads stay denied (the production default): the emulator
//! then answers a query itself, in stream order, which puts that reply, and the
//! sanitising of the selection name in it, under the reply check below. The
//! allowed setting only hands the query to the GUI as a window command that
//! this target drops, so it would reach less. Switching it means setting
//! `ClipboardRead::Allowed` in `HOST_CAPABILITIES`.
//!
//! The kitty clipboard (OSC 5522) is set to ask for reads, with PRIMARY
//! available and any MIME type carried, so the consent request, the `EBUSY`
//! answer to a second read while one waits, the PRIMARY paths and any-MIME
//! writes all run. This target drops window commands, so a read is never
//! answered and waits for consent for the rest of the input. The consent
//! answers, the read data and the write completions the GUI would send are the
//! `kitty_clipboard_session` target's job.
//!
//! Input layout: byte 0 is the column count seed, byte 1 the row count seed,
//! byte 2 seeds the chunk lengths; the remainder is the terminal byte stream.
//! The size bytes index the `COLUMN_SIZES` and `ROW_SIZES` tables of the
//! `freminal_fuzz` crate (modulo their length), which hold the edge sizes
//! (1 to 5, 80, 132, 256, 300 columns; 1 to 5, 24, 120 rows) that a bare byte
//! would rarely or never reach. A terminal asked for 1 column gets 2. The cell
//! is 8x16 pixels. Inputs shorter than three bytes are ignored.
//!
//! Legacy inputs: a header whose two size bytes are both `0xFF` marks a
//! reproducer committed before the size tables, and the harness then replays it
//! the way it was committed. Its layout is `FF FF <seed> <cols> <rows>
//! <stream>`; the original size bytes decode with the old mapping
//! (`1 + byte % 300` columns, `1 + byte % 120` rows), and nothing else the
//! harness does today happens: no host capabilities, no resize, no idle tick,
//! no scroll window, and a snapshot every fourth chunk. That is what the
//! committed inputs in `fuzz/regressions/terminal_state/` rely on (those that
//! asked for one column now run at two and no longer reach what they were saved
//! for; the tests of `freminal-buffer` build one-column buffers), and the
//! only cost to fuzzing is that inputs starting `FF FF` (one in 65,536) take
//! this path.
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
//! The Reset Terminal action runs on some inputs, the way the PTY thread runs it:
//! the open shell prompt is captured, the reset bytes are fed, and the prompt is
//! put back when there was one. The selector shares the seed byte with the
//! chunk splitting: the low two bits choose whether it runs and where. They
//! select it at 2 (after the chunk at index `chunks.len() / 2`) and 3 (after the
//! last chunk), and nothing at 0 and 1. No committed seed or regression has
//! those bits at 2 or 3 except the seed written for this step, so every other
//! input behaves as it did before the reset existed. The snapshot checks that
//! follow are the oracle. A stream with an open prompt block (an OSC 133 `A`,
//! the prompt text, `B`, typed text) is what reaches the restore.
//!
//! Every `IDLE_TICK_EVERY` chunks the idle tick the PTY thread runs is
//! repeated: compact scrollback rows, and compress them into blocks once
//! compaction has nothing left to do, with the GUI's budgets. Before that, the
//! history a column switch left at another width is wrapped, as the PTY thread
//! does once output pauses: afterwards no wrap is due, and on the primary
//! screen every row has the screen's width. After every chunk the rows on
//! screen have the screen's width, whatever the history holds. Every second
//! snapshot is built with a scroll window requested (an offset and a number of
//! extra rows above it, both derived from the chunk-length seed and the chunk
//! index), so the scrolled and fold-extended flatten paths run too; the others
//! are built at the live bottom. Every other live-bottom snapshot also keeps
//! the scroll request the GUI would build from it (the top row of a view, with
//! the reflow generation and history it is numbered in); the next
//! scroll-window snapshot applies that held request instead of a plain offset,
//! after more input, a resize or a screen switch have made it stale. A stale
//! request must still leave the offset within the maximum, and one from a
//! replaced history must land on the live bottom.
//!
//! After every chunk the reply channel (DA, CPR, ...) and the pending window
//! command queue are drained, so they cannot grow without bound across a long
//! input. Each reply is checked with `freminal_fuzz::check_reply_bytes`: it is
//! one well-framed sequence (introducer, body, string terminator), ESC and BEL
//! appear only as that framing, the body holds no C0 control or DEL and is valid
//! UTF-8, it is not a `DCS tmux;` envelope, and a CSI reply is parameter bytes,
//! then intermediate bytes, then exactly one final byte that ends it (so a
//! bare `ESC [`, an unfinished parameter run or trailing text is a failure).
//! Application text reaches a reply only through hex-encoded names, numbers and
//! sanitised identifiers, so a reply failing the check means the application
//! could inject input into itself. Resize notifications and other non-reply
//! messages are not checked.
//!
//! WARNING: this target runs the full emulator on arbitrary bytes, with no
//! input filtering. File transmission is refused, so kitty graphics `t=f` /
//! `t=t` / `t=s` open nothing, but a change to that policy would let it read
//! arbitrary paths and delete kitty-marked temporary files and shared-memory
//! segments. Run it inside a sandbox (private `/tmp`, `/dev/shm`, no network),
//! as `cargo xtask fuzz` does by default.
//!
//! Every snapshot's OSC 133 command blocks pass
//! `freminal_fuzz::command_blocks::check_command_blocks`: there are at most as
//! many blocks as the scrollback limit, no open block from another emitter
//! sits beside a block from freminal's own integration (the presence latch),
//! no `aid` exceeds `MAX_FTCS_AID_LEN` and no working directory
//! `MAX_REPORTED_CWD_BYTES`, and block ids strictly increase. Row
//! order within a block is not checked: a program may move the cursor between
//! markers. The legacy path checks them too: the check only reads the
//! snapshot, so it changes nothing that path does.
//!
//! Every reply whose body starts with `21;` (kitty colour control, OSC 21; 7-
//! or 8-bit framing) also passes `freminal_fuzz::color_control::
//! check_color_control_reply`: printable ASCII only, and every field after
//! `21` is `key=value` with a slot name, a decimal palette index (leading zeros allowed) or
//! `unknown` as the key, and an empty value, an `rgb:rr/gg/bb` colour or
//! (for `unknown`) a non-empty unpadded base64 string as the value, and the
//! body is no longer than any sequence within the OSC 21 cap can draw. Every
//! colour-stack report (`CSI ? used ; last # Q`, 7- or 8-bit) also passes
//! `check_color_stack_report`: `used <= last <= COLOR_STACK_DEPTH`. Both
//! oracles read the reply only. The legacy path checks them too.
//!
//! Every cursor information report (DECCIR, `DCS 1 $ u`) matches
//! `Pr;Pc;1;R;@;F;g;h;@;DDDD` exactly and every tab stop report (DECTABSR,
//! `DCS 2 $ u`) is empty or strictly increasing columns joined by `/`; see
//! `freminal_fuzz::presentation_state`. The row and column are checked as
//! positive decimals without a leading zero, not against the grid, because
//! DECCOLM can change the width inside a chunk. A restore (DECRSPS) and a
//! terminal state report request (DECRQTSR) write nothing, so the framing check on
//! every reply is all they need.
//!
//! At the end of every input (the current layout, not the legacy replay) the
//! harness asks for the cursor information report and the tab stop report,
//! feeds each back as a DECRSPS and asks again: the two reports must be
//! identical, because a restore of a just-taken report is the identity. A
//! request that gets no report fails unless a reply was counted as dropped or
//! the terminal is in VT52 mode, and a restore must write and push nothing.
//!
//! A transparent background colour key (`transparent_background_color1` to
//! `7`) is answered with an empty value or `rgb:rr/gg/bb@x.xxxx` (an opacity
//! in `0.0000..=1.0000` to four decimals); any other index is answered as an
//! unknown key. Before the first byte the harness delivers the host's
//! background transparency (the `BackgroundTransparencyChange` value: a window
//! opacity, NaN and out-of-range values included, and a list of configured
//! colours), derived from the seed and column bytes, and again at the
//! mid-stream resize, derived from the column and row bytes. Both bytes are
//! already part of the input, so no input decodes any differently. The legacy
//! path delivers nothing, as before.
//!
//! The snapshot after the last chunk is counted: `freminal_fuzz::work` gives how
//! much source code building it ran, and `freminal_fuzz::snapshot_work` allows a
//! fixed amount plus a multiple of what the terminal holds. Work that grows with
//! the square of the state fails here on any machine, however loaded. Only that
//! one snapshot is counted, because a measurement takes over a millisecond and
//! a small input runs in a few. The legacy path counts nothing. The binary must be
//! built and started for counting, which `xtask` does; otherwise it panics on
//! the first input that reaches its last snapshot.
//!
//! Invariants asserted: every reply passes `check_reply_bytes`, every OSC 21
//! reply passes `check_color_control_reply`, every colour-stack report passes
//! `check_color_stack_report`, every snapshot's command blocks pass
//! `check_command_blocks`, the counted snapshot passes `check_snapshot_work`,
//! and the target does not panic, hang or run out of
//! memory.

#![no_main]

use freminal_common::config::KittyClipboardReadPolicy;
use freminal_common::host_capabilities::{
    ClipboardMimeSupport, ClipboardRead, CommandEndModeReset, FileTransferPolicy, HostCapabilities,
    KittyClipboardSupport, KittyFileTransmission, Osc99ActivationReport, Osc99AutoExpiry,
    Osc99BodySupport, Osc99ButtonSupport, Osc99CloseEvents, Osc99Features, Osc99FocusSupport,
    Osc99IconSupport, Osc99SoundNames, Osc99Support, Osc99UrgencySupport, PrimarySelection,
};
use freminal_common::pty_write::PtyWrite;
use freminal_fuzz::color_control::{
    background_transparency, check_color_control_reply, check_color_stack_report,
    is_color_control_reply, is_color_stack_report,
};
use freminal_fuzz::command_blocks::check_command_blocks;
use freminal_fuzz::presentation_state::{
    ReportKind, check_cursor_information_report, check_report_present, check_restore_silent,
    check_round_trip, check_tab_stop_report, is_cursor_information_report, is_tab_stop_report,
};
use freminal_fuzz::snapshot_work::{check_snapshot_work, held};
use freminal_fuzz::work::Counting;
use freminal_fuzz::{
    BelFed, check_reply_bytes, check_unrequested_bel, grid_size, legacy_grid_size,
    snapshot_spacing, split_chunks,
};
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::ScrollTarget;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use libfuzzer_sys::fuzz_target;
use std::cell::RefCell;

thread_local! {
    /// The process's work counter, opened by the first snapshot that is counted.
    static COUNTING: RefCell<Option<Counting>> = const { RefCell::new(None) };
}

/// What the GUI feeds the emulator for the Reset Terminal action: CAN, CAN, then
/// `ESC <` and RIS. Copied from `RESET_TERMINAL_BYTES` in the `freminal` binary
/// crate: this target is built without the GUI crate, which only targets that
/// need the `gui` feature link.
const RESET_TERMINAL_BYTES: &[u8] = b"\x18\x18\x1b<\x1bc";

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

/// Both size bytes of a legacy input (see the module documentation).
const LEGACY_MARKER: u8 = 0xFF;

/// The host capabilities every run uses: OSC 99 with every optional feature,
/// kitty graphics file transmission and OSC 5113 file transfer refused (both
/// would touch host files), OSC 52 reads denied, kitty clipboard reads asked,
/// PRIMARY available and any MIME type carried, and the command-end
/// input-reporting reset on, as the default config has it.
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
    clipboard_read: ClipboardRead::Denied,
    command_end_mode_reset: CommandEndModeReset::Enabled,
    file_transfer: FileTransferPolicy::Refused,
    kitty_clipboard: KittyClipboardSupport {
        read_policy: KittyClipboardReadPolicy::Ask,
        primary: PrimarySelection::Available,
        mime: ClipboardMimeSupport::AnyMime,
    },
};

/// Assert the reply invariant on every reply written since the last call.
///
/// `bel` says whether a BEL has been fed at any point in the run, this chunk
/// included. A reply to an OSC query ends with the query's terminator, so an
/// OSC reply that ends with BEL needs one; the reply can come in a later chunk
/// than its BEL (a split `DCS tmux;` wrapper), so it is not tied to this chunk. Window commands are dropped after every chunk, so the OSC 52
/// answer the GUI would send later never occurs here.
fn check_replies(bel: BelFed, writes: impl Iterator<Item = PtyWrite>) {
    for write in writes {
        if let PtyWrite::Write(reply) = write {
            assert_eq!(
                check_unrequested_bel(bel, &reply),
                Ok(()),
                "OSC reply ends with BEL though no BEL was fed: {reply:?}"
            );
            assert_eq!(
                check_reply_bytes(&reply),
                Ok(()),
                "reply violates the reply rules: {reply:?}"
            );
            if is_color_control_reply(&reply) {
                assert_eq!(
                    check_color_control_reply(&reply),
                    Ok(()),
                    "OSC 21 reply violates its format: {reply:?}"
                );
            }
            if is_color_stack_report(&reply) {
                assert_eq!(
                    check_color_stack_report(&reply),
                    Ok(()),
                    "colour-stack report violates its format: {reply:?}"
                );
            }
            if is_cursor_information_report(&reply) {
                assert_eq!(
                    check_cursor_information_report(&reply),
                    Ok(()),
                    "cursor information report violates its format: {reply:?}"
                );
            }
            if is_tab_stop_report(&reply) {
                assert_eq!(
                    check_tab_stop_report(&reply),
                    Ok(()),
                    "tab stop report violates its format: {reply:?}"
                );
            }
        }
    }
}

/// Send `input` and return the report of `kind` it provokes, after the usual
/// per-reply checks on everything written. `None` when no report came back.
fn report_after(
    emulator: &mut TerminalEmulator,
    drain: &impl Fn() -> Vec<PtyWrite>,
    bel: BelFed,
    input: &[u8],
    kind: ReportKind,
) -> Option<Vec<u8>> {
    emulator.handle_incoming_data(input);
    emulator.internal.window_commands.clear();
    let writes = drain();
    let found = writes.iter().find_map(|write| match write {
        PtyWrite::Write(reply) if kind.is_report(reply) => Some(reply.clone()),
        _ => None,
    });
    check_replies(bel, writes.into_iter());
    found
}

/// Restore a just-taken report and assert that asking again gives the same
/// report. The cancel first ends any string the input left open, so the
/// requests are read as sequences.
fn assert_restore_is_identity(
    emulator: &mut TerminalEmulator,
    drain: &impl Fn() -> Vec<PtyWrite>,
    bel: BelFed,
) {
    emulator.handle_incoming_data(b"\x18");
    emulator.internal.window_commands.clear();
    check_replies(bel, drain().into_iter());
    for kind in [ReportKind::CursorInformation, ReportKind::TabStops] {
        let dropped_before = emulator.internal.handler.dropped_replies();
        let mode = emulator.internal.handler.vt52_mode();
        let first = report_after(emulator, drain, bel, kind.request(), kind);
        assert_eq!(
            check_report_present(
                first.as_deref(),
                dropped_before,
                emulator.internal.handler.dropped_replies(),
                mode
            ),
            Ok(()),
            "no {kind:?} report came back, and no drop or VT52 mode explains it"
        );
        let Some(before) = first else {
            continue;
        };
        let Some(restore) = kind.restore_request(&before) else {
            continue;
        };
        emulator.handle_incoming_data(&restore);
        let drained = drain();
        let writes: Vec<Vec<u8>> = drained
            .iter()
            .filter_map(|write| match write {
                PtyWrite::Write(reply) => Some(reply.clone()),
                _ => None,
            })
            .collect();
        // Nothing owed by earlier input can come out here: replies are
        // written while their own bytes are processed, a paced stream is only
        // released by a pump the harness never runs, and file transfer is
        // refused, so held output never resumes. Output held behind a
        // file-transfer packet would be the exception, hence the guard.
        if !emulator.has_deferred_output() {
            assert_eq!(
                check_restore_silent(&writes, emulator.internal.window_commands.len()),
                Ok(()),
                "a {kind:?} restore produced output"
            );
        }
        check_replies(bel, drained.into_iter());
        emulator.internal.window_commands.clear();
        let after = report_after(emulator, drain, bel, kind.request(), kind);
        assert!(
            after.is_some(),
            "no {kind:?} report after restoring {before:?}"
        );
        assert_eq!(
            check_round_trip(kind, &before, &after.unwrap_or_default()),
            Ok(()),
            "restoring a {kind:?} report changed it"
        );
    }
}

/// Whether the work of building a snapshot is counted.
#[derive(Clone, Copy)]
enum SnapshotWork {
    Counted,
    Uncounted,
}

/// The rows on screen have the screen's width, however wide the history is.
fn assert_screen_width(emulator: &TerminalEmulator) {
    let buffer = emulator.internal.handler.buffer();
    let height = buffer.terminal_height();
    let width = buffer.terminal_width();
    assert!(
        buffer
            .rows()
            .iter()
            .rev()
            .take(height)
            .all(|row| row.max_width() == width),
        "a screen row has another width than the screen"
    );
}

/// Wrap a history left at another width, and assert that it is then whole.
fn wrap_history_and_check(emulator: &mut TerminalEmulator) {
    emulator.wrap_pending_history();
    let buffer = emulator.internal.handler.buffer();
    let width = buffer.terminal_width();
    assert!(!buffer.history_wrap_due(), "the wrap left work behind");
    assert!(
        buffer.is_alternate_screen() || buffer.rows().iter().all(|row| row.max_width() == width),
        "a row kept another width after the wrap"
    );
}

/// Build a snapshot, counting the work it takes, and assert its limit.
fn counted_snapshot(emulator: &mut TerminalEmulator) -> TerminalSnapshot {
    let (snapshot, counted) = COUNTING.with_borrow_mut(|counting| {
        counting
            .get_or_insert_with(Counting::start)
            .measure(|| emulator.build_snapshot())
    });
    if let Some(counted) = counted {
        assert_eq!(
            check_snapshot_work(counted, held(&snapshot)),
            Ok(()),
            "building a snapshot ran more code than its state accounts for"
        );
    }
    snapshot
}

/// Build a snapshot and assert the command-block invariants on it, and its work
/// limit when `work` is counted.
fn snapshot_and_check(emulator: &mut TerminalEmulator, work: SnapshotWork) -> TerminalSnapshot {
    let cap = emulator.internal.handler.buffer().scrollback_limit();
    let snapshot = match work {
        SnapshotWork::Counted => counted_snapshot(emulator),
        SnapshotWork::Uncounted => emulator.build_snapshot(),
    };
    assert_eq!(
        check_command_blocks(&snapshot.command_blocks, cap),
        Ok(()),
        "command blocks violate their invariants: {:?}",
        snapshot.command_blocks
    );
    snapshot
}

/// The scroll request the GUI builds for a view `offset` rows above the
/// bottom of `snapshot`: the live bottom when nothing can scroll, otherwise
/// the row at the top of that view with the generation and history it is
/// numbered in.
fn scroll_target_for(snapshot: &TerminalSnapshot, offset: usize) -> ScrollTarget {
    let clamped = offset.min(snapshot.max_scroll_offset);
    if clamped == 0 {
        return ScrollTarget::LiveBottom;
    }
    let top_index = snapshot
        .total_rows
        .saturating_sub(snapshot.term_height)
        .saturating_sub(clamped);
    ScrollTarget::TopRow {
        row: snapshot.row_base.saturating_add(top_index),
        numbered_in: snapshot.reflow_latest,
        history: snapshot.history_epoch,
    }
}

/// Replay a legacy input the way it was committed: the old size mapping, the
/// default host capabilities, no resize, no idle tick, no scroll window, and a
/// snapshot after every fourth chunk and the last.
fn run_legacy(seed: u8, cols_byte: u8, rows_byte: u8, stream: &[u8]) {
    let (cols, rows) = legacy_grid_size(cols_byte, rows_byte);
    let (mut emulator, write_rx) = TerminalEmulator::new_headless(None);
    if emulator
        .set_win_size(cols, rows, CELL_WIDTH_PX, CELL_HEIGHT_PX)
        .is_err()
    {
        return;
    }
    let chunks = split_chunks(seed, 4, stream);
    let last = chunks.len().saturating_sub(1);
    let mut bel = BelFed::Not;
    for (index, chunk) in chunks.into_iter().enumerate() {
        bel = bel.after(chunk);
        emulator.handle_incoming_data(chunk);
        emulator.internal.window_commands.clear();
        check_replies(bel, write_rx.try_iter());
        if index % 4 == 3 || index == last {
            snapshot_and_check(&mut emulator, SnapshotWork::Uncounted);
        }
    }
}

fuzz_target!(|data: &[u8]| {
    if let [
        LEGACY_MARKER,
        LEGACY_MARKER,
        seed,
        cols_byte,
        rows_byte,
        stream @ ..,
    ] = data
    {
        run_legacy(*seed, *cols_byte, *rows_byte, stream);
        return;
    }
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
    emulator
        .internal
        .handler
        .set_background_transparency(background_transparency(*seed, *cols_byte));
    if emulator
        .set_win_size(cols, rows, CELL_WIDTH_PX, CELL_HEIGHT_PX)
        .is_err()
    {
        return;
    }

    let chunks = split_chunks(*seed, 4, stream);
    let last = chunks.len().saturating_sub(1);
    let resize_at = chunks.len() / 2;
    let reset_at = match seed & 3 {
        2 => Some(chunks.len() / 2),
        3 => Some(last),
        _ => None,
    };
    let spacing = snapshot_spacing(chunks.len(), MAX_SNAPSHOTS);
    let mut snapshots_built = 0usize;
    let mut held: Option<ScrollTarget> = None;
    let mut bel = BelFed::Not;
    for (index, chunk) in chunks.into_iter().enumerate() {
        bel = bel.after(chunk);
        if index == resize_at {
            // The GUI sends the transparency again when the window opacity or
            // the configured colours change; here that happens at the resize.
            emulator
                .internal
                .handler
                .set_background_transparency(background_transparency(*cols_byte, *rows_byte));
            emulator.handle_resize_event(
                resized_cols,
                resized_rows,
                RESIZED_CELL_WIDTH_PX,
                RESIZED_CELL_HEIGHT_PX,
            );
        }
        emulator.handle_incoming_data(chunk);

        if reset_at == Some(index) {
            let prompt = emulator.capture_prompt_for_reset();
            emulator.handle_incoming_data(RESET_TERMINAL_BYTES);
            if let Some(prompt) = prompt {
                emulator.restore_prompt_after_reset(prompt);
            }
        }

        emulator.internal.window_commands.clear();
        check_replies(bel, write_rx.try_iter());
        assert_screen_width(&emulator);

        if index % IDLE_TICK_EVERY == IDLE_TICK_EVERY - 1 {
            wrap_history_and_check(&mut emulator);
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
            // A request the GUI built from an earlier snapshot is applied
            // after the input since, so its generation, history and row
            // numbers may all be stale; it replaces the plain offset request.
            let held_history = if let Some(held) = held.take() {
                let history = match &held {
                    ScrollTarget::TopRow { history, .. } => Some(*history),
                    ScrollTarget::LiveBottom => None,
                };
                emulator.set_requested_scroll_target(held, extra_rows);
                history
            } else {
                emulator.set_requested_scroll_window(offset, extra_rows);
                None
            };
            let work = if index == last {
                SnapshotWork::Counted
            } else {
                SnapshotWork::Uncounted
            };
            let snapshot = snapshot_and_check(&mut emulator, work);
            assert!(
                snapshot.scroll_offset <= snapshot.max_scroll_offset,
                "scroll offset {} exceeds the maximum {}",
                snapshot.scroll_offset,
                snapshot.max_scroll_offset
            );
            if let Some(history) = held_history
                && history != snapshot.history_epoch
            {
                assert_eq!(
                    snapshot.scroll_offset, 0,
                    "a request from a replaced history must land on the live bottom"
                );
            }
            if snapshots_built % 2 == 0 {
                held = Some(scroll_target_for(
                    &snapshot,
                    (usize::from(*seed) + index) % SCROLL_OFFSET_RANGE,
                ));
            }
            snapshots_built += 1;
        }
    }
    assert_restore_is_identity(&mut emulator, &|| write_rx.try_iter().collect(), bel);
});
