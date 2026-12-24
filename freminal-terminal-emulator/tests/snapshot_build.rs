// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Behavioural tests for `TerminalEmulator::build_snapshot`.
//!
//! Each test targets a specific invariant of the three-way branch logic in
//! `build_snapshot`:
//!
//! 1. **First-ever snapshot** — nothing dirty yet, no cache → flatten once,
//!    every visible row stamped with a fresh, distinct content epoch.
//! 2. **Clean path / cache hit** — no rows dirty after a snapshot with no new
//!    data → return Arc clones and element-for-element identical
//!    `row_epochs`, zero allocation.
//! 3. **Dirty path** — rows dirtied by `handle_incoming_data` → re-flatten,
//!    bump only the affected row(s)' epoch.
//!
//! Additional invariants covered:
//! - Alt-screen enter/leave invalidates the snapshot cache and re-stamps
//!   every visible row's epoch.
//! - Alt-screen always reports `scroll_offset = 0` and `max_scroll_offset = 0`.
//! - `show_cursor = false` when `scroll_offset > 0`.
//! - `scroll_changed` is `true` only on the first snapshot after the offset
//!   changed, then `false` on the subsequent one.
//! - New data while scrolled back keeps the view on the same text: the
//!   offset grows by the rows the output added, and the fold extra-row
//!   request is kept.
//! - Arc pointer identity on the clean path (no extra allocation).
//! - Cursor-only move does not bump any row's content epoch.
//! - A content change survives snapshots the GUI never renders (`row_epochs`
//!   is level-triggered against the consumer's own baseline, unlike the
//!   sticky `content_changed` bool it replaced — see
//!   `Documents/DESIGN_DECISIONS.md`, "Damage Model" / "A bool
//!   cannot cross a many-producers-to-one-consumer boundary").

use std::collections::HashSet;
use std::sync::Arc;

use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
use freminal_terminal_emulator::interface::TerminalEmulator;

// ─── helpers ────────────────────────────────────────────────────────────────

/// Construct a headless emulator with no PTY.
///
/// Returns `(emulator, _write_rx)` — keep `_write_rx` alive so the channel
/// is never disconnected (that would cause the handler to log errors on
/// write-back attempts).
fn make_emulator() -> (
    TerminalEmulator,
    crossbeam_channel::Receiver<freminal_common::pty_write::PtyWrite>,
) {
    TerminalEmulator::new_headless(None)
}

/// Write `n` numbered lines into `emu` to create scrollback history.
///
/// The default terminal size is 100 × 100.  Writing more than 100 lines causes
/// the oldest lines to be pushed into scrollback so that `max_scroll_offset > 0`.
/// Use `n >= 150` to guarantee scrollback with the default terminal dimensions.
fn fill_scrollback(emu: &mut TerminalEmulator, n: u32) {
    for i in 0..n {
        let line = format!("line {i:04}\r\n");
        emu.handle_incoming_data(line.as_bytes());
    }
}

// ─── 1. First-ever snapshot ──────────────────────────────────────────────────

#[test]
fn first_snapshot_has_correct_dimensions() {
    let (mut emu, _rx) = make_emulator();
    let snap = emu.build_snapshot();
    assert!(snap.term_width > 0, "term_width must be > 0");
    assert!(snap.term_height > 0, "term_height must be > 0");
    assert_eq!(
        snap.height, snap.term_height,
        "height must equal term_height"
    );
}

#[test]
fn first_snapshot_is_not_alternate_screen() {
    let (mut emu, _rx) = make_emulator();
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.active_screen,
        BufferType::Primary,
        "fresh emulator must start on primary screen"
    );
}

// ─── 2. Clean path / cache hit ───────────────────────────────────────────────

#[test]
fn clean_path_reuses_same_arc_allocation() {
    let (mut emu, _rx) = make_emulator();
    // Seed real content so the Arc is non-trivially populated.
    emu.handle_incoming_data(b"hello world");
    let first = emu.build_snapshot();
    // No new data — second snapshot must reuse the same Arc.
    let second = emu.build_snapshot();
    assert!(
        Arc::ptr_eq(&first.visible_chars, &second.visible_chars),
        "clean-path snapshots must share the same visible_chars Arc (no allocation)"
    );
    assert!(
        Arc::ptr_eq(&first.visible_tags, &second.visible_tags),
        "clean-path snapshots must share the same visible_tags Arc (no allocation)"
    );
}

// ─── 3. Dirty path ───────────────────────────────────────────────────────────

#[test]
fn dirty_path_produces_new_arc_allocation() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"first");
    let first = emu.build_snapshot();
    emu.handle_incoming_data(b"second");
    let second = emu.build_snapshot();
    assert!(
        !Arc::ptr_eq(&first.visible_chars, &second.visible_chars),
        "dirty-path snapshot must produce a new Arc allocation"
    );
}

#[test]
fn multiple_snapshots_after_successive_writes() {
    let (mut emu, _rx) = make_emulator();
    let mut previous_epochs: Option<Arc<[u64]>> = None;
    for i in 0..5u8 {
        let line = format!("line {i}\r\n");
        emu.handle_incoming_data(line.as_bytes());
        let snap = emu.build_snapshot();
        if let Some(previous) = &previous_epochs {
            assert_ne!(
                *previous, snap.row_epochs,
                "row_epochs immediately after write #{i} must differ from the \
                 previous snapshot's"
            );
        }
        // A second snapshot without new data must carry identical row_epochs.
        let clean = emu.build_snapshot();
        assert_eq!(
            snap.row_epochs, clean.row_epochs,
            "row_epochs for a snapshot with no new data after write #{i} must be \
             identical to the previous one"
        );
        previous_epochs = Some(clean.row_epochs);
    }
}

// ─── 5. Alternate screen ─────────────────────────────────────────────────────

#[test]
fn enter_alternate_screen_is_reflected_in_snapshot() {
    let (mut emu, _rx) = make_emulator();
    let _before = emu.build_snapshot();
    // ESC [ ? 1049 h  → enter alternate screen
    emu.handle_incoming_data(b"\x1b[?1049h");
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.active_screen,
        BufferType::Alternate,
        "snapshot must reflect active_screen = Alternate after \\x1b[?1049h"
    );
}

#[test]
fn leave_alternate_screen_is_reflected_in_snapshot() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"\x1b[?1049h"); // enter
    let _in_alt = emu.build_snapshot();
    emu.handle_incoming_data(b"\x1b[?1049l"); // leave
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.active_screen,
        BufferType::Primary,
        "snapshot must reflect active_screen = Primary after \\x1b[?1049l"
    );
}

#[test]
fn alternate_screen_always_has_zero_scroll_offsets() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"\x1b[?1049h");
    // Even if we attempt to set a non-zero scroll offset, alternate screen
    // must clamp both values to 0.
    emu.set_requested_scroll_offset(999);
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.scroll_offset, 0,
        "alternate screen must always report scroll_offset = 0"
    );
    assert_eq!(
        snap.max_scroll_offset, 0,
        "alternate screen must always report max_scroll_offset = 0"
    );
}

#[test]
fn alt_screen_leave_invalidates_cache() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"\x1b[?1049h"); // enter alt
    emu.handle_incoming_data(b"alt content");
    let alt = emu.build_snapshot(); // populate cache with alt content

    // Leave alternate screen — cache must be invalidated and every visible
    // row re-stamped, exactly as it is on entry (see
    // `entering_the_alternate_screen_changes_row_epochs`).
    emu.handle_incoming_data(b"\x1b[?1049l");
    let primary = emu.build_snapshot();
    assert_ne!(
        alt.row_epochs, primary.row_epochs,
        "first snapshot after leaving alternate screen must re-stamp every \
         visible row's epoch"
    );
}

// ─── 6. show_cursor suppression when scrolled back ───────────────────────────

#[test]
fn show_cursor_is_false_when_scrolled_back() {
    let (mut emu, _rx) = make_emulator();
    // Default terminal is 100×100; write 150 lines to guarantee scrollback.
    fill_scrollback(&mut emu, 150);

    let live = emu.build_snapshot();
    assert!(
        live.max_scroll_offset > 0,
        "expected scrollback after 150 lines; max_scroll_offset = {}",
        live.max_scroll_offset
    );
    // Cursor should be visible at the live view (scroll_offset = 0).
    assert!(
        live.show_cursor,
        "cursor must be visible at live view (scroll_offset = 0)"
    );

    // Scroll back by one row.
    emu.set_requested_scroll_offset(1);
    let scrolled = emu.build_snapshot();
    assert!(
        !scrolled.show_cursor,
        "cursor must be hidden when scrolled back (scroll_offset > 0)"
    );
}

// ─── 7. scroll_changed flag ──────────────────────────────────────────────────

#[test]
fn scroll_changed_is_false_on_first_snapshot_at_zero_offset() {
    let (mut emu, _rx) = make_emulator();
    let snap = emu.build_snapshot();
    assert!(
        !snap.scroll_changed,
        "scroll_changed must be false when offset was never changed"
    );
}

#[test]
fn scroll_changed_true_on_first_snapshot_after_offset_set() {
    let (mut emu, _rx) = make_emulator();
    // Default terminal is 100×100; write 150 lines to guarantee scrollback.
    fill_scrollback(&mut emu, 150);

    let live = emu.build_snapshot();
    assert!(
        live.max_scroll_offset > 0,
        "expected scrollback after 150 lines; max_scroll_offset = {}",
        live.max_scroll_offset
    );

    emu.set_requested_scroll_offset(5);
    let scrolled = emu.build_snapshot();
    assert!(
        scrolled.scroll_changed,
        "scroll_changed must be true on the first snapshot after offset changed"
    );
}

#[test]
fn scroll_changed_false_on_second_snapshot_at_same_offset() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);

    let live = emu.build_snapshot();
    assert!(
        live.max_scroll_offset > 0,
        "expected scrollback after 150 lines; max_scroll_offset = {}",
        live.max_scroll_offset
    );

    emu.set_requested_scroll_offset(5);
    let _first_scrolled = emu.build_snapshot(); // scroll_changed = true here
    // Same offset, no movement → scroll_changed must be false.
    let second_scrolled = emu.build_snapshot();
    assert!(
        !second_scrolled.scroll_changed,
        "scroll_changed must be false on repeated snapshots at the same offset"
    );
}

// ─── 8. New data while scrolled back ─────────────────────────────────────────

/// The text of the first row a snapshot shows, trailing blanks trimmed.
fn top_row_text(snap: &freminal_terminal_emulator::snapshot::TerminalSnapshot) -> String {
    use freminal_common::buffer_states::tchar::TChar;

    snap.visible_chars
        .iter()
        .take_while(|c| !matches!(c, TChar::NewLine))
        .map(|c| match c {
            TChar::Ascii(b) => char::from(*b),
            TChar::Space => ' ',
            _ => '?',
        })
        .collect::<String>()
        .trim_end()
        .to_string()
}

#[test]
fn new_data_while_scrolled_back_keeps_the_view_on_its_text() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);

    let live = emu.build_snapshot();
    assert!(
        live.max_scroll_offset > 0,
        "expected scrollback after 150 lines; max_scroll_offset = {}",
        live.max_scroll_offset
    );

    emu.set_requested_scroll_offset(10);
    let scrolled = emu.build_snapshot();
    assert_eq!(
        scrolled.scroll_offset, 10,
        "scroll_offset must reflect the requested value"
    );
    let top_before = top_row_text(&scrolled);

    // New PTY data arrives — the view stays on the same text, so the offset
    // grows by the rows added and the top row is unchanged.
    emu.handle_incoming_data(b"new output\r\nnewer output\r\nnewest output\r\n");
    let after_new_data = emu.build_snapshot();
    assert_eq!(
        after_new_data.scroll_offset, 13,
        "new PTY data must move the offset by the rows it added"
    );
    assert_eq!(top_row_text(&after_new_data), top_before);
    assert!(
        after_new_data.max_scroll_offset >= live.max_scroll_offset,
        "scrollback must not shrink"
    );
}

// ─── 9. scroll_offset clamped to max_scroll_offset ───────────────────────────

#[test]
fn scroll_offset_is_clamped_to_max() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);

    let live = emu.build_snapshot();
    let max = live.max_scroll_offset;
    assert!(
        max > 0,
        "expected scrollback after 150 lines; max_scroll_offset = {max}"
    );

    // Request an offset way beyond the max.
    emu.set_requested_scroll_offset(max + 9999);
    let clamped = emu.build_snapshot();
    assert_eq!(
        clamped.scroll_offset, max,
        "scroll_offset must be clamped to max_scroll_offset"
    );
}

// ─── 10. Snapshot dimensions reflect terminal size ────────────────────────────

#[test]
fn snapshot_dimensions_reflect_terminal_size() {
    let (mut emu, _rx) = make_emulator();
    let snap = emu.build_snapshot();
    let (w, h) = emu.win_size();
    assert_eq!(
        snap.term_width, w,
        "snap.term_width must match get_win_size().0"
    );
    assert_eq!(
        snap.term_height, h,
        "snap.term_height must match get_win_size().1"
    );
}

// ─── 11. total_rows tracking ──────────────────────────────────────────────────

#[test]
fn total_rows_grows_as_output_fills_buffer() {
    let (mut emu, _rx) = make_emulator();
    let initial = emu.build_snapshot();

    // Write enough lines to grow the buffer beyond the initial visible height.
    for i in 0..100u32 {
        let line = format!("line {i:04}\r\n");
        emu.handle_incoming_data(line.as_bytes());
    }
    let after = emu.build_snapshot();
    assert!(
        after.total_rows >= initial.total_rows,
        "total_rows must not shrink after writing more output"
    );
}

// ─── 12. screen_inversion ─────────────────────────────────────────────────────

#[test]
fn screen_inversion_normal_by_default() {
    let (mut emu, _rx) = make_emulator();
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.screen_inversion,
        ScreenInversion::Normal,
        "display must be in normal (non-inverted) mode by default"
    );
}

#[test]
fn screen_inversion_reversed_after_decscnm_set() {
    let (mut emu, _rx) = make_emulator();
    // ESC [ ? 5 h  → DECSCNM (reverse video / inverted display) on
    emu.handle_incoming_data(b"\x1b[?5h");
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.screen_inversion,
        ScreenInversion::Reversed,
        "screen_inversion must be Reversed after DECSCNM is set"
    );
}

#[test]
fn screen_inversion_restored_after_decscnm_reset() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"\x1b[?5h"); // enable reverse video
    emu.handle_incoming_data(b"\x1b[?5l"); // disable it again
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.screen_inversion,
        ScreenInversion::Normal,
        "screen_inversion must be restored to Normal after DECSCNM is unset"
    );
}

// ─── 13. Visible content matches what was written ────────────────────────────

#[test]
fn visible_chars_contains_written_text() {
    use freminal_common::buffer_states::tchar::TChar;

    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"ABC");
    let snap = emu.build_snapshot();

    // visible_chars must contain TChar representations of 'A', 'B', 'C'.
    let chars: Vec<u8> = snap
        .visible_chars
        .iter()
        .filter_map(|tc| match tc {
            TChar::Ascii(b) => Some(*b),
            _ => None,
        })
        .collect();

    assert!(
        chars.windows(3).any(|w| w == b"ABC"),
        "visible_chars must contain the bytes 'ABC' that were written; got: {chars:?}"
    );
}

// ─── 14. Round-trip: clear screen does not persist stale content ─────────────

#[test]
fn erase_display_bumps_row_epochs() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"some content");
    let first = emu.build_snapshot();

    // ESC [ 2 J → erase entire display
    emu.handle_incoming_data(b"\x1b[2J");
    let after_erase = emu.build_snapshot();
    assert_ne!(
        first.row_epochs, after_erase.row_epochs,
        "erase-display must mark visible rows dirty → row_epochs must differ"
    );
}

// ─── 15. has_blinking_text flag ──────────────────────────────────────────────

#[test]
fn has_blinking_text_false_for_plain_text() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"no blink here");
    let snap = emu.build_snapshot();
    assert!(
        !snap.has_blinking_text,
        "has_blinking_text must be false when no blink SGR was used"
    );
}

#[test]
fn has_blinking_text_true_after_sgr_5() {
    let (mut emu, _rx) = make_emulator();
    // ESC[5m → slow blink, then write text
    emu.handle_incoming_data(b"\x1b[5mBlinky");
    let snap = emu.build_snapshot();
    assert!(
        snap.has_blinking_text,
        "has_blinking_text must be true when visible text has SGR 5 (slow blink)"
    );
}

#[test]
fn has_blinking_text_true_after_sgr_6() {
    let (mut emu, _rx) = make_emulator();
    // ESC[6m → fast blink, then write text
    emu.handle_incoming_data(b"\x1b[6mRapidBlink");
    let snap = emu.build_snapshot();
    assert!(
        snap.has_blinking_text,
        "has_blinking_text must be true when visible text has SGR 6 (fast blink)"
    );
}

#[test]
fn has_blinking_text_false_after_blink_cleared() {
    let (mut emu, _rx) = make_emulator();
    // Write blinking text, then reset and overwrite with plain text
    emu.handle_incoming_data(b"\x1b[5mBlink\x1b[0m");
    // Move cursor back to start and overwrite with non-blinking text
    emu.handle_incoming_data(b"\x1b[H\x1b[0mPlain text here!!");
    let snap = emu.build_snapshot();
    // The blinking text was overwritten; whether has_blinking_text is true
    // depends on whether any visible tag still carries blink.
    // The "Blink" text at cols 0-4 was overwritten by "Plain text here!!"
    // (17 chars), so all original blinking cells are gone.
    assert!(
        !snap.has_blinking_text,
        "has_blinking_text must be false after all blinking cells are overwritten"
    );
}

// ─── 16. has_urls flag ───────────────────────────────────────────────────────

#[test]
fn has_urls_false_for_plain_text() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"no urls here");
    let snap = emu.build_snapshot();
    assert!(
        !snap.has_urls,
        "has_urls must be false when no OSC 8 hyperlinks are present"
    );
}

#[test]
fn has_urls_true_after_osc8_hyperlink() {
    let (mut emu, _rx) = make_emulator();
    // OSC 8 ; ; URL ST  text  OSC 8 ; ; ST
    emu.handle_incoming_data(b"\x1b]8;;https://example.com\x07Click Here\x1b]8;;\x07");
    let snap = emu.build_snapshot();
    assert!(
        snap.has_urls,
        "has_urls must be true when visible text contains an OSC 8 hyperlink"
    );
}

#[test]
fn has_urls_false_after_hyperlink_overwritten() {
    let (mut emu, _rx) = make_emulator();
    // Write a hyperlink
    emu.handle_incoming_data(b"\x1b]8;;https://example.com\x07Link\x1b]8;;\x07");
    // Move cursor home and overwrite with plain text
    emu.handle_incoming_data(b"\x1b[H\x1b[0mPlain text here!!");
    let snap = emu.build_snapshot();
    assert!(
        !snap.has_urls,
        "has_urls must be false after all hyperlink cells are overwritten"
    );
}

// ─── window_extra_rows (command-block fold support) ──────────────────────────

#[test]
fn extra_rows_zero_by_default() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.window_extra_rows, 0,
        "no fold request → window_extra_rows must be 0"
    );
    assert_eq!(
        snap.row_offsets.len(),
        snap.term_height,
        "default snapshot flattens exactly term_height rows"
    );
}

#[test]
fn extra_rows_extends_flattened_window() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);

    let baseline = emu.build_snapshot();
    let base_rows = baseline.row_offsets.len();
    assert_eq!(base_rows, baseline.term_height);

    // Request 5 extra rows above the live window (live bottom, offset 0).
    emu.set_requested_scroll_window(0, 5);
    let extended = emu.build_snapshot();
    assert_eq!(
        extended.window_extra_rows, 5,
        "snapshot must report the requested extra-row count"
    );
    assert_eq!(
        extended.row_offsets.len(),
        baseline.term_height + 5,
        "flattened window must carry term_height + extra rows"
    );
    assert_eq!(
        extended.scroll_offset, 0,
        "extra rows must NOT change the scroll offset (live bottom)"
    );
    assert!(
        extended.show_cursor,
        "extra rows must NOT hide the cursor (still at live bottom)"
    );
}

#[test]
fn extra_rows_clamped_to_available_scrollback() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);
    let max = emu.build_snapshot().max_scroll_offset;

    // Scroll to the very top, then request more extra rows than exist above.
    emu.set_requested_scroll_window(max, 9999);
    let snap = emu.build_snapshot();
    // At the top of scrollback there are no rows above the window, so the
    // effective extra-row count is clamped to 0.
    assert_eq!(
        snap.window_extra_rows, 0,
        "extra rows must clamp to available scrollback above the window"
    );
}

#[test]
fn extra_rows_forced_zero_on_alternate_screen() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);
    // Enter the alternate screen.
    emu.handle_incoming_data(b"\x1b[?1049h");
    emu.set_requested_scroll_window(0, 5);
    let snap = emu.build_snapshot();
    assert_eq!(snap.active_screen, BufferType::Alternate);
    assert_eq!(
        snap.window_extra_rows, 0,
        "alternate screen has no scrollback → extra rows must be 0"
    );
    assert_eq!(snap.row_offsets.len(), snap.term_height);
}

#[test]
fn extra_rows_change_invalidates_cache() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);

    emu.set_requested_scroll_window(0, 0);
    let _ = emu.build_snapshot();
    // Changing only the extra-row count must produce a fresh flatten with a
    // different row count (cache cannot be reused).
    emu.set_requested_scroll_window(0, 3);
    let snap = emu.build_snapshot();
    assert_eq!(snap.row_offsets.len(), snap.term_height + 3);
}

// ─────────────────────────────────────────────────────────────────────────────
// SMOKE TEST (permanent regression coverage).
//
// The fold extra-row request rides alongside the scroll offset and is kept
// exactly as long as the view stays scrolled back. When the view ends at the
// live bottom the request must go with the offset, or the flattened window
// stays extended above the live bottom against a buffer that no longer has a
// fold there.
//
//   cargo test -p freminal-terminal-emulator --test snapshot_build new_data_
//
// See Documents/DESIGN_DECISIONS.md "Primary-Buffer Height Grow"
// for the full diagnosis.
// ─────────────────────────────────────────────────────────────────────────────
#[test]
fn new_data_keeps_extra_rows_while_scrolled_back_and_clears_them_at_the_bottom() {
    let (mut emu, _rx) = make_emulator();
    fill_scrollback(&mut emu, 150);

    // Simulate the GUI scrolled back with a fold in view: a non-zero
    // extra-row request riding alongside a non-zero scroll offset.
    emu.set_requested_scroll_window(10, 5);
    let scrolled = emu.build_snapshot();
    assert_eq!(scrolled.scroll_offset, 10);
    assert_eq!(scrolled.window_extra_rows, 5);

    // New PTY output arrives: the view stays scrolled back, so the request
    // stays too.
    emu.handle_incoming_data(b"new output\r\n");
    let after = emu.build_snapshot();
    assert_eq!(after.scroll_offset, 11, "the view stays on its text");
    assert_eq!(after.window_extra_rows, 5, "the fold request is kept");

    // Output that takes the view to the live bottom (the alternate screen)
    // clears the request together with the offset.
    emu.handle_incoming_data(b"\x1b[?1049h");
    let alt = emu.build_snapshot();
    assert_eq!(alt.scroll_offset, 0);
    assert_eq!(
        alt.window_extra_rows, 0,
        "the fold request must go with the offset when the view ends at the bottom"
    );
}

// ─────────────────────────────────────────────────────────────────────────────
// `row_epochs` on `TerminalSnapshot`.
//
// `row_epochs[r]` is the per-row content epoch, parallel to `row_offsets[r]`.
// It changes exactly when the rendered content at window row `r` changed
// since the previous flatten of the window, and — unlike `content_changed` —
// it is level-triggered rather than edge-triggered: it survives the many
// snapshots the GUI never renders. See `Documents/DESIGN_DECISIONS.md`,
// "Damage Model" / "A bool cannot cross a many-producers-to-one-
// consumer boundary" and "Per-row content epoch".
// ─────────────────────────────────────────────────────────────────────────────

/// Resize `emu` to a small, exact-row-count terminal so tests can target one
/// row without guessing at the default 100×100 window.
// Test helper; not a #[test] fn, so clippy.toml's allow-*-in-tests does not cover it.
#[allow(clippy::expect_used)]
fn resize_small(emu: &mut TerminalEmulator, width: usize, height: usize) {
    emu.set_win_size(width, height, 0, 0)
        .expect("resizing a headless emulator must not fail");
}

/// Write `rows.len()` distinct lines into `emu` without a trailing `\r\n`
/// after the last one, so the cursor lands on the last written row instead
/// of scrolling the buffer by one extra line.
fn write_distinct_rows(emu: &mut TerminalEmulator, rows: &[&str]) {
    for (i, row) in rows.iter().enumerate() {
        emu.handle_incoming_data(row.as_bytes());
        if i + 1 < rows.len() {
            emu.handle_incoming_data(b"\r\n");
        }
    }
}

#[test]
fn row_epochs_has_one_entry_per_visible_row() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"hello world\r\nsecond line\r\n");
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.row_epochs.len(),
        snap.row_offsets.len(),
        "row_epochs must have exactly one entry per visible row, parallel to row_offsets, \
         so the GUI can index both with the same row number"
    );
}

#[test]
fn the_first_snapshot_stamps_every_row_distinctly() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"hello");
    let snap = emu.build_snapshot();
    let unique: HashSet<u64> = snap.row_epochs.iter().copied().collect();
    assert_eq!(
        unique.len(),
        snap.row_epochs.len(),
        "every row epoch on the first-ever snapshot must be distinct — a stamp is never reused"
    );
}

#[test]
fn a_snapshot_with_no_new_data_carries_identical_row_epochs() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"hello world");
    let first = emu.build_snapshot();
    let second = emu.build_snapshot();
    assert_eq!(
        first.row_epochs, second.row_epochs,
        "a snapshot built with no new PTY data must carry element-for-element \
         identical row epochs to the previous one"
    );
}

#[test]
fn new_pty_data_bumps_only_the_affected_rows_epoch() {
    let (mut emu, _rx) = make_emulator();
    resize_small(&mut emu, 20, 5);
    write_distinct_rows(&mut emu, &["row0", "row1", "row2", "row3", "row4"]);
    let first = emu.build_snapshot();
    assert_eq!(first.row_epochs.len(), 5);

    // Overwrite window row index 2 (1-indexed CUP row 3) with new content;
    // no other row is touched.
    emu.handle_incoming_data(b"\x1b[3;1Hchanged");
    let second = emu.build_snapshot();

    assert_ne!(
        first.row_epochs[2], second.row_epochs[2],
        "the overwritten row's epoch must differ from the previous snapshot"
    );

    // Patch the expected row into a copy of `first` and require the rest to
    // be byte-identical — a spurious bump anywhere else must fail this.
    let mut expected: Vec<u64> = first.row_epochs.to_vec();
    expected[2] = second.row_epochs[2];
    assert_eq!(
        expected,
        second.row_epochs.to_vec(),
        "only the changed row's epoch may differ; every other row's epoch \
         must be byte-identical to the previous snapshot"
    );
}

#[test]
fn a_cursor_only_move_bumps_no_row_epoch() {
    let (mut emu, _rx) = make_emulator();
    resize_small(&mut emu, 20, 5);
    write_distinct_rows(&mut emu, &["row0", "row1", "row2", "row3", "row4"]);
    let first = emu.build_snapshot();

    // Move the cursor via CUP without writing any text cells.
    emu.handle_incoming_data(b"\x1b[1;1H");
    let after_move = emu.build_snapshot();

    assert_eq!(
        first.row_epochs, after_move.row_epochs,
        "a cursor-only CUP must not bump any row's epoch (no cells mutated)"
    );
}

#[test]
fn a_change_survives_the_snapshots_the_gui_never_renders() {
    // This test originally asserted BOTH halves of a contrast: that the
    // now-deleted `content_changed` bool reported the change on the very
    // next snapshot (B) but had gone stale three unrendered snapshots later
    // (E) — the sticky-bool defect described in `DESIGN_DECISIONS.md` and the reason `row_epochs` exists at all. That
    // half was verified empirically when this test was first written and is
    // preserved in git history and `Documents/DESIGN_DECISIONS.md` ("Damage
    // Model"); it is no longer restatable here because the field it exercised
    // was deleted. What remains
    // is the surviving half: `row_epochs` must NOT go stale under the exact
    // same conditions that made the bool go stale.
    let (mut emu, _rx) = make_emulator();
    resize_small(&mut emu, 20, 5);
    write_distinct_rows(&mut emu, &["row0", "row1", "row2", "row3", "row4"]);
    let a = emu.build_snapshot();

    // Change window row index 2 (1-indexed CUP row 3).
    emu.handle_incoming_data(b"\x1b[3;1Hchanged");

    let _b = emu.build_snapshot();
    let _c = emu.build_snapshot();
    let _d = emu.build_snapshot();
    let e = emu.build_snapshot();

    // The epoch is level-triggered against whatever baseline the consumer
    // last rendered (here, snapshot A), so it cannot go stale across
    // snapshots the GUI never rendered, unlike the bool it replaced.
    assert_ne!(
        a.row_epochs, e.row_epochs,
        "row_epochs must still differ from the pre-change baseline, no matter \
         how many unrendered snapshots were built in between"
    );
    assert_ne!(
        a.row_epochs[2], e.row_epochs[2],
        "the specific changed row's epoch must still differ from its baseline value"
    );
}

// ─── progress (OSC 9;4) ──────────────────────────────────────────

#[test]
fn progress_is_inactive_by_default() {
    let (mut emu, _rx) = make_emulator();
    let snap = emu.build_snapshot();
    assert!(
        !snap.progress.is_active(),
        "progress must be inactive on the first snapshot"
    );
    assert_eq!(snap.progress.percent(), 0);
}

#[test]
fn progress_reflects_osc94_in_progress() {
    use freminal_common::buffer_states::progress::ProgressState;

    let (mut emu, _rx) = make_emulator();
    // OSC 9 ; 4 ; 1 ; 42  BEL  — In progress, 42%.
    emu.handle_incoming_data(b"\x1b]9;4;1;42\x07");
    let snap = emu.build_snapshot();

    assert_eq!(snap.progress.state(), ProgressState::InProgress);
    assert_eq!(snap.progress.percent(), 42);
}

#[test]
fn progress_survives_intervening_unrelated_snapshots() {
    use freminal_common::buffer_states::progress::ProgressState;

    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"\x1b]9;4;1;10\x07");
    let _ = emu.build_snapshot();

    // Unrelated activity that doesn't touch progress.
    emu.handle_incoming_data(b"more text");
    let snap = emu.build_snapshot();

    assert_eq!(snap.progress.state(), ProgressState::InProgress);
    assert_eq!(snap.progress.percent(), 10);
}

#[test]
fn progress_cleared_via_osc94_state_zero() {
    use freminal_common::buffer_states::progress::ProgressState;

    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"\x1b]9;4;1;50\x07");
    emu.handle_incoming_data(b"\x1b]9;4;0\x07");
    let snap = emu.build_snapshot();

    assert_eq!(snap.progress.state(), ProgressState::Inactive);
    assert_eq!(snap.progress.percent(), 0);
}

#[test]
fn progress_full_reset_clears_snapshot_progress() {
    use freminal_common::buffer_states::progress::ProgressState;

    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"\x1b]9;4;1;80\x07");
    // ESC c — RIS (full reset).
    emu.handle_incoming_data(b"\x1bc");
    let snap = emu.build_snapshot();

    assert_eq!(snap.progress.state(), ProgressState::Inactive);
    assert_eq!(snap.progress.percent(), 0);
}

#[test]
fn entering_the_alternate_screen_changes_row_epochs() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"primary text");
    let primary = emu.build_snapshot();

    // ESC [ ? 1049 h → enter alternate screen
    emu.handle_incoming_data(b"\x1b[?1049h");
    let alt = emu.build_snapshot();

    assert_ne!(
        primary.row_epochs, alt.row_epochs,
        "entering the alternate screen must invalidate the merge cache and \
         re-stamp every visible row's epoch"
    );
}

// ─── visible_widths ─────────────────────────────────────────────────────────

/// Assert the structural contract of `TerminalSnapshot::visible_widths`: one
/// entry per `visible_chars` entry, `0` exactly for `NewLine` separators, and a
/// column span of 1 or 2 for everything else.
fn assert_widths_parallel(snap: &freminal_terminal_emulator::snapshot::TerminalSnapshot) {
    use freminal_common::buffer_states::tchar::TChar;

    assert_eq!(
        snap.visible_widths.len(),
        snap.visible_chars.len(),
        "visible_widths must have one entry per visible_chars entry"
    );
    for (idx, (tc, width)) in snap
        .visible_chars
        .iter()
        .zip(snap.visible_widths.iter())
        .enumerate()
    {
        if matches!(tc, TChar::NewLine) {
            assert_eq!(*width, 0, "NewLine sentinel at {idx} must span 0 columns");
        } else {
            assert!(
                (1..=2).contains(width),
                "cell entry at {idx} must span 1 or 2 columns, got {width}"
            );
        }
    }
}

/// The widths of the first visible row (everything before the first
/// `NewLine`), taken from the row offsets.
fn first_row_widths(snap: &freminal_terminal_emulator::snapshot::TerminalSnapshot) -> Vec<u8> {
    let end = snap
        .row_offsets
        .get(1)
        .map_or(snap.visible_widths.len(), |next| next.saturating_sub(1));
    snap.visible_widths[..end].to_vec()
}

#[test]
fn visible_widths_match_cell_columns_for_mixed_width_row() {
    let (mut emu, _rx) = make_emulator();
    // ASCII, CJK (wide), emoji (wide), and a combining sequence (one column).
    emu.handle_incoming_data("a中b😀e\u{301}\r\nsecond".as_bytes());
    let snap = emu.build_snapshot();

    assert_widths_parallel(&snap);
    assert_eq!(
        first_row_widths(&snap),
        vec![1, 2, 1, 2, 1],
        "a / 中 / b / 😀 / e+combining spans 1,2,1,2,1 columns"
    );
    assert!(
        snap.visible_widths.contains(&0),
        "multi-row content must contain at least one NewLine sentinel width of 0"
    );
}

#[test]
fn visible_widths_len_matches_chars_for_empty_and_multi_row_screens() {
    let (mut emu, _rx) = make_emulator();
    let empty = emu.build_snapshot();
    assert_widths_parallel(&empty);

    emu.handle_incoming_data("日本語\r\nascii\r\n中\r\n".as_bytes());
    let snap = emu.build_snapshot();
    assert_widths_parallel(&snap);
}

#[test]
fn visible_widths_stay_parallel_while_scrolled_back() {
    let (mut emu, _rx) = make_emulator();
    for i in 0..200u32 {
        emu.handle_incoming_data(format!("行{i:04}a中😀\r\n").as_bytes());
    }
    let _ = emu.build_snapshot();

    for offset in [1usize, 17, 50, 10_000] {
        emu.set_requested_scroll_offset(offset);
        let snap = emu.build_snapshot();
        assert!(snap.scroll_offset > 0, "offset {offset} must scroll back");
        assert_widths_parallel(&snap);
    }

    emu.set_requested_scroll_offset(0);
    let live = emu.build_snapshot();
    assert_eq!(live.scroll_offset, 0);
    assert_widths_parallel(&live);
}

#[test]
fn visible_widths_stay_parallel_across_incremental_edits() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"one\r\ntwo\r\nthree\r\nfour");
    let _ = emu.build_snapshot();

    // Dirty a middle row: replace it with wide content so the incremental
    // merge must splice widths for the changed suffix while reusing the
    // prefix.
    emu.handle_incoming_data("\x1b[3;1H中中中".as_bytes());
    let snap = emu.build_snapshot();
    assert_widths_parallel(&snap);

    let third_start = snap.row_offsets[2];
    assert_eq!(
        &snap.visible_widths[third_start..third_start + 3],
        &[2, 2, 2],
        "the rewritten row's widths must come from the new cells, not the reused prefix"
    );
}

#[test]
fn visible_widths_clean_path_reuses_same_arc() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data("stable 中 content".as_bytes());
    let first = emu.build_snapshot();
    let second = emu.build_snapshot();

    assert!(
        Arc::ptr_eq(&first.visible_widths, &second.visible_widths),
        "an idle rebuild must reuse the same visible_widths allocation"
    );
    assert!(
        Arc::ptr_eq(&first.visible_chars, &second.visible_chars),
        "visible_chars and visible_widths must be reused together"
    );
    assert_widths_parallel(&second);
}

#[test]
fn visible_widths_dirty_path_produces_new_arc() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data(b"before");
    let before = emu.build_snapshot();
    emu.handle_incoming_data("中".as_bytes());
    let after = emu.build_snapshot();

    assert!(
        !Arc::ptr_eq(&before.visible_widths, &after.visible_widths),
        "a write must produce a fresh visible_widths allocation"
    );
    assert_widths_parallel(&after);
}

#[test]
fn visible_widths_travel_with_the_alternate_screen_stash() {
    let (mut emu, _rx) = make_emulator();
    emu.handle_incoming_data("primary 中 text".as_bytes());
    let _ = emu.build_snapshot();
    let primary = emu.build_snapshot();

    emu.handle_incoming_data(b"\x1b[?1049h");
    emu.handle_incoming_data("\x1b[Halt 😀".as_bytes());
    let alt = emu.build_snapshot();
    assert_eq!(alt.active_screen, BufferType::Alternate);
    assert_widths_parallel(&alt);
    assert_eq!(
        first_row_widths(&alt),
        vec![1, 1, 1, 1, 2],
        "alternate-screen content must carry its own widths, not primary's"
    );

    emu.handle_incoming_data(b"\x1b[?1049l");
    let returned = emu.build_snapshot();
    assert_eq!(returned.active_screen, BufferType::Primary);
    assert_widths_parallel(&returned);
    assert!(
        Arc::ptr_eq(&primary.visible_widths, &returned.visible_widths),
        "returning to a byte-identical primary screen must restore the stashed \
         visible_widths together with visible_chars"
    );
    assert!(Arc::ptr_eq(&primary.visible_chars, &returned.visible_chars));
}
