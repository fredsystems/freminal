// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The prompt a click may land in, driven through raw bytes.
//!
//! The handler keeps one target from the OSC 133 markers that act in the pane
//! and publishes a copy in every snapshot, along with the cursor's wrap
//! state. These tests cover the target's lifecycle, its survival through
//! reflow, eviction, ED 3 and the alternate screen, and the snapshot fields.

use std::ops::{Deref, DerefMut};

use crossbeam_channel::Receiver;
use freminal_buffer::buffer::WrapState;
use freminal_common::{
    buffer_states::{
        buffer_type::BufferType,
        prompt_click::{
            ClickEventRows, CursorKeySet, PromptCell, PromptClickRequest, PromptClickTarget,
        },
        row_number::RowNumber,
    },
    pty_write::PtyWrite,
};
use freminal_terminal_emulator::{interface::TerminalEmulator, snapshot::TerminalSnapshot};

const KEYS: PromptClickRequest = PromptClickRequest::CursorKeys(CursorKeySet::Arrows);
const PRIVATE: PromptClickRequest = PromptClickRequest::CursorKeys(CursorKeySet::FreminalPrivate);
const EVENTS_ABS: PromptClickRequest = PromptClickRequest::ClickEvents(ClickEventRows::Absolute);

/// `OSC 133 ; <body> ST`.
fn osc(body: &str) -> Vec<u8> {
    format!("\x1b]133;{body}\x1b\\").into_bytes()
}

/// A headless emulator that keeps its PTY channel open, so a resize can send.
struct Rig {
    emu: TerminalEmulator,
    _rx: Receiver<PtyWrite>,
}

impl Deref for Rig {
    type Target = TerminalEmulator;

    fn deref(&self) -> &TerminalEmulator {
        &self.emu
    }
}

impl DerefMut for Rig {
    fn deref_mut(&mut self) -> &mut TerminalEmulator {
        &mut self.emu
    }
}

/// A headless emulator of the given size and scrollback limit.
fn emulator(cols: usize, rows: usize, scrollback: Option<usize>) -> Rig {
    let (mut emu, rx) = TerminalEmulator::new_headless(scrollback);
    assert!(emu.set_win_size(cols, rows, 8, 16).is_ok());
    Rig { emu, _rx: rx }
}

/// Feed one marker.
fn marker(emu: &mut TerminalEmulator, body: &str) {
    emu.handle_incoming_data(&osc(body));
}

fn text(emu: &mut TerminalEmulator, text: &str) {
    emu.handle_incoming_data(text.as_bytes());
}

const fn target(emu: &TerminalEmulator) -> Option<PromptClickTarget> {
    emu.internal.handler.prompt_click()
}

/// The logical row the cursor is on.
fn cursor_row(emu: &TerminalEmulator) -> RowNumber {
    emu.internal.handler.buffer().cursor_row_number()
}

/// A prompt with an `A` carrying `cl=line`, from freminal's own emitter.
const OWN_A: &str = "A;aid=freminal-1;cl=line";

#[test]
fn a_prompt_that_asks_records_its_request_and_row() {
    let mut emu = emulator(40, 10, None);
    text(&mut emu, "output\r\n");

    marker(&mut emu, OWN_A);

    assert_eq!(
        target(&emu),
        Some(PromptClickTarget {
            request: KEYS,
            prompt_row: cursor_row(&emu),
            input_start: None,
        })
    );
}

#[test]
fn a_prompt_that_asks_for_nothing_clears_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    assert!(target(&emu).is_some());

    marker(&mut emu, "A;aid=freminal-1");

    assert_eq!(target(&emu), None);
}

#[test]
fn the_private_key_set_is_recorded_only_for_freminal_markers() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, "A;aid=freminal-1;cl=line;freminal_move_keys=1");
    assert_eq!(target(&emu).map(|t| t.request), Some(PRIVATE));

    // A foreign marker never yields the private set, whether or not freminal's
    // own integration has latched in the pane.
    let mut unlatched = emulator(40, 10, None);
    marker(&mut unlatched, "A;aid=other;cl=line;freminal_move_keys=1");
    assert_eq!(target(&unlatched).map(|t| t.request), Some(KEYS));

    let mut latched = emulator(40, 10, None);
    marker(&mut latched, "A;aid=freminal-1");
    marker(&mut latched, "A;aid=other;cl=line;freminal_move_keys=1");
    assert_ne!(target(&latched).map(|t| t.request), Some(PRIVATE));
}

#[test]
fn click_events_are_recorded_as_asked() {
    let mut emu = emulator(40, 10, None);

    marker(&mut emu, "A;aid=freminal-1;click_events=1");

    assert_eq!(target(&emu).map(|t| t.request), Some(EVENTS_ABS));
}

#[test]
fn a_new_command_marker_replaces_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    text(&mut emu, "\r\n");

    marker(&mut emu, "N;aid=freminal-1;click_events=2");

    assert_eq!(
        target(&emu),
        Some(PromptClickTarget {
            request: PromptClickRequest::ClickEvents(ClickEventRows::PromptRelative),
            prompt_row: cursor_row(&emu),
            input_start: None,
        })
    );
}

#[test]
fn a_repeated_prompt_start_moves_the_row_and_forgets_the_input_start() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    marker(&mut emu, "B;aid=freminal-1");
    let first = target(&emu).expect("a target");
    assert!(first.input_start.is_some());
    text(&mut emu, "\r\n");

    // The block is already open, so the repeated `A` is a no-op for blocks.
    marker(&mut emu, OWN_A);

    let redrawn = target(&emu).expect("a target");
    assert_eq!(redrawn.prompt_row, cursor_row(&emu));
    assert_ne!(redrawn.prompt_row, first.prompt_row);
    assert_eq!(redrawn.input_start, None);
}

#[test]
fn a_secondary_or_continuation_prompt_replaces_the_target() {
    for kind in ["s", "c"] {
        let mut emu = emulator(40, 10, None);
        marker(&mut emu, OWN_A);
        text(&mut emu, "\r\n");

        marker(
            &mut emu,
            &format!("A;aid=freminal-1;k={kind};click_events=1"),
        );

        assert_eq!(
            target(&emu),
            Some(PromptClickTarget {
                request: EVENTS_ABS,
                prompt_row: cursor_row(&emu),
                input_start: None,
            }),
            "k={kind}"
        );
    }
}

#[test]
fn a_secondary_prompt_that_asks_for_nothing_clears_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);

    marker(&mut emu, "A;aid=freminal-1;k=s");

    assert_eq!(target(&emu), None);
}

#[test]
fn a_right_prompt_leaves_the_target_alone() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    marker(&mut emu, "B;aid=freminal-1");
    let before = target(&emu);
    text(&mut emu, "\r\n");

    marker(&mut emu, "A;aid=freminal-1;k=r");
    marker(&mut emu, "A;aid=freminal-1;k=r;click_events=1");

    assert_eq!(target(&emu), before);
}

#[test]
fn the_input_start_is_the_cursor_cell_at_b() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    text(&mut emu, "$ ");

    marker(&mut emu, "B;aid=freminal-1");

    let t = target(&emu).expect("a target");
    assert_eq!(
        t.input_start,
        Some(PromptCell {
            row: cursor_row(&emu),
            col: 2
        })
    );
}

#[test]
fn an_i_marker_records_the_input_start_like_b() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    text(&mut emu, "> ");

    marker(&mut emu, "I;aid=freminal-1");

    assert_eq!(
        target(&emu).and_then(|t| t.input_start),
        Some(PromptCell {
            row: cursor_row(&emu),
            col: 2
        })
    );
}

#[test]
fn b_without_a_target_records_nothing() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, "A;aid=freminal-1");

    marker(&mut emu, "B;aid=freminal-1");

    assert_eq!(target(&emu), None);
}

#[test]
fn b_that_acts_on_no_block_does_not_move_the_input_start() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    text(&mut emu, "$ ");
    marker(&mut emu, "B;aid=freminal-1");
    let before = target(&emu);
    text(&mut emu, "ls");

    // No open block has this identifier, so the marker does nothing.
    marker(&mut emu, "B;aid=freminal-2");

    assert_eq!(target(&emu), before);
}

#[test]
fn c_ends_the_prompt_and_clears_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    marker(&mut emu, "B;aid=freminal-1");

    marker(&mut emu, "C;aid=freminal-1");

    assert_eq!(target(&emu), None);
}

#[test]
fn c_that_acts_on_no_block_keeps_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);

    marker(&mut emu, "C;aid=freminal-2");

    assert!(target(&emu).is_some());
}

#[test]
fn d_clears_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);

    marker(&mut emu, "D;0;aid=freminal-1");

    assert_eq!(target(&emu), None);
}

#[test]
fn d_that_names_nothing_keeps_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);

    marker(&mut emu, "D;0;aid=freminal-2");

    assert!(target(&emu).is_some());
}

#[test]
fn ris_clears_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    marker(&mut emu, "B;aid=freminal-1");
    assert!(target(&emu).is_some());

    text(&mut emu, "\x1bc");

    assert_eq!(target(&emu), None);
}

#[test]
fn decstr_keeps_the_target() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    text(&mut emu, "$ ");
    marker(&mut emu, "B;aid=freminal-1");
    let before = target(&emu);
    assert!(before.is_some());

    text(&mut emu, "\x1b[!p");

    assert_eq!(target(&emu), before);
}

#[test]
fn a_foreign_prompt_records_a_target_until_the_latch_turns_on() {
    let mut emu = emulator(40, 10, None);

    marker(&mut emu, "A;cl=line");
    assert_eq!(target(&emu).map(|t| t.request), Some(KEYS));

    // Freminal's own marker turns the latch on and drops the foreign target,
    // whether or not it acts.
    marker(&mut emu, "C;aid=freminal-1");
    assert_eq!(target(&emu), None);
}

#[test]
fn foreign_markers_are_ignored_once_the_latch_is_on() {
    let mut emu = emulator(40, 10, None);
    marker(&mut emu, OWN_A);
    text(&mut emu, "$ ");
    marker(&mut emu, "B;aid=freminal-1");
    let before = target(&emu);
    text(&mut emu, "\r\n");

    marker(&mut emu, "A;click_events=1");
    marker(&mut emu, "A");
    marker(&mut emu, "N;cl=line");
    marker(&mut emu, "B");
    marker(&mut emu, "C");
    marker(&mut emu, "D;0");

    assert_eq!(target(&emu), before);
}

#[test]
fn a_target_survives_a_narrowing_reflow_that_moves_the_prompt() {
    let mut emu = emulator(20, 10, None);
    // Twenty-five characters wrap onto a second row at width 20, and onto
    // three rows at width 10, pushing the prompt down.
    text(&mut emu, "0123456789012345678901234\r\n");
    marker(&mut emu, OWN_A);
    text(&mut emu, "$ ");
    marker(&mut emu, "B;aid=freminal-1");
    text(&mut emu, "ls");
    let before = target(&emu).expect("a target");
    assert_eq!(before.prompt_row, cursor_row(&emu));

    emu.set_win_size(10, 10, 8, 16).expect("a window size");

    let after = target(&emu).expect("the target survives");
    assert_ne!(after.prompt_row, before.prompt_row, "the prompt moved");
    assert_eq!(after.prompt_row, cursor_row(&emu));
    assert_eq!(
        after.input_start,
        Some(PromptCell {
            row: cursor_row(&emu),
            col: 2
        })
    );
    assert_eq!(after.request, KEYS);
}

#[test]
fn a_target_survives_a_widening_reflow_that_moves_the_prompt() {
    let mut emu = emulator(10, 10, None);
    text(&mut emu, "0123456789012345678901234\r\n");
    marker(&mut emu, OWN_A);
    text(&mut emu, "$ ");
    marker(&mut emu, "B;aid=freminal-1");
    text(&mut emu, "ls");
    let before = target(&emu).expect("a target");

    emu.set_win_size(40, 10, 8, 16).expect("a window size");

    let after = target(&emu).expect("the target survives");
    assert_ne!(after.prompt_row, before.prompt_row, "the prompt moved");
    assert_eq!(after.prompt_row, cursor_row(&emu));
    assert_eq!(
        after.input_start,
        Some(PromptCell {
            row: cursor_row(&emu),
            col: 2
        })
    );
}

/// A prompt that exactly fills a row of width 10, then `B`.
fn full_row_prompt() -> Rig {
    let mut emu = emulator(10, 10, None);
    marker(&mut emu, OWN_A);
    text(&mut emu, "abcdefghij");
    marker(&mut emu, "B;aid=freminal-1");
    emu
}

#[test]
fn b_after_a_prompt_that_fills_the_row_starts_the_input_after_its_last_cell() {
    let emu = full_row_prompt();

    assert_eq!(
        emu.internal.handler.buffer().wrap_state(),
        WrapState::Pending
    );
    assert_eq!(
        target(&emu).and_then(|t| t.input_start),
        Some(PromptCell {
            row: cursor_row(&emu),
            col: 10
        })
    );
}

#[test]
fn a_full_row_input_start_follows_a_narrowing_reflow_to_the_new_width() {
    let mut emu = full_row_prompt();
    let before = target(&emu).expect("a target");

    emu.set_win_size(5, 10, 8, 16).expect("a window size");

    // The ten characters now take two rows of five; the input starts after
    // the second one's last cell: its row, column five (the new width).
    let after = target(&emu).expect("the target survives");
    assert_ne!(after.prompt_row, before.prompt_row);
    let start = after.input_start.expect("an input start");
    assert_eq!(start.col, 5);
    assert_eq!(start.row, cursor_row(&emu));
    assert_ne!(start.row, after.prompt_row, "the prompt is the row above");
}

#[test]
fn a_full_row_input_start_follows_a_widening_reflow_to_just_after_the_text() {
    let mut emu = full_row_prompt();

    emu.set_win_size(40, 10, 8, 16).expect("a window size");

    // The ten characters sit on one wide row; the input starts right after
    // them on that same row.
    let after = target(&emu).expect("the target survives");
    assert_eq!(
        after.input_start,
        Some(PromptCell {
            row: after.prompt_row,
            col: 10
        })
    );
}

/// The oldest retained row of the active screen, from a snapshot.
const fn row_base(snap: &TerminalSnapshot) -> RowNumber {
    snap.row_base
}

#[test]
fn eviction_leaves_the_target_on_a_row_the_snapshot_no_longer_retains() {
    let mut emu = emulator(20, 5, Some(5));
    marker(&mut emu, OWN_A);
    let before = target(&emu).expect("a target");

    for i in 0..40 {
        text(&mut emu, &format!("line {i}\r\n"));
    }

    // Row numbers are never reused, so the target keeps naming the evicted
    // row; it is below the oldest retained row, not aliased to another.
    let snap = emu.build_snapshot();
    assert_eq!(snap.prompt_click, Some(before));
    assert!(before.prompt_row < row_base(&snap));
}

#[test]
fn ed_3_keeps_a_target_whose_prompt_is_on_the_screen() {
    let mut emu = emulator(20, 5, None);
    for i in 0..12 {
        text(&mut emu, &format!("line {i}\r\n"));
    }
    marker(&mut emu, OWN_A);
    text(&mut emu, "$ ");
    marker(&mut emu, "B;aid=freminal-1");
    let before = target(&emu).expect("a target");

    text(&mut emu, "\x1b[3J");

    // ED 3 drops the scrollback only; the screen's rows keep their numbers.
    assert_eq!(target(&emu), Some(before));
    let snap = emu.build_snapshot();
    assert!(before.prompt_row >= row_base(&snap));
}

#[test]
fn ed_3_leaves_a_scrolled_off_target_on_a_row_that_stays_unretained() {
    let mut emu = emulator(20, 5, None);
    marker(&mut emu, OWN_A);
    let before = target(&emu).expect("a target");
    for i in 0..12 {
        text(&mut emu, &format!("line {i}\r\n"));
    }

    text(&mut emu, "\x1b[3J");
    // Row numbers are never reused: what is printed afterwards takes new
    // numbers, so the row the target names stays unretained.
    for i in 0..12 {
        text(&mut emu, &format!("new {i}\r\n"));
    }

    let snap = emu.build_snapshot();
    assert_eq!(snap.prompt_click, Some(before));
    assert!(
        before.prompt_row < row_base(&snap),
        "the row {:?} must not be retained (base {:?})",
        before.prompt_row,
        row_base(&snap)
    );
}

#[test]
fn the_target_is_kept_across_a_visit_to_the_alternate_screen() {
    let mut emu = emulator(20, 5, None);
    marker(&mut emu, OWN_A);
    text(&mut emu, "$ ");
    marker(&mut emu, "B;aid=freminal-1");
    let before = target(&emu);

    text(&mut emu, "\x1b[?1049h");
    let on_alt = emu.build_snapshot();
    assert_eq!(on_alt.active_screen, BufferType::Alternate);
    assert_eq!(on_alt.prompt_click, before);
    text(&mut emu, "full screen\x1b[?1049l");

    let back = emu.build_snapshot();
    assert_eq!(back.active_screen, BufferType::Primary);
    assert_eq!(back.prompt_click, before);
}

#[test]
fn the_snapshot_carries_the_target() {
    let mut emu = emulator(40, 10, None);
    assert_eq!(emu.build_snapshot().prompt_click, None);

    marker(&mut emu, OWN_A);

    assert_eq!(emu.build_snapshot().prompt_click, target(&emu));
    assert!(emu.build_snapshot().prompt_click.is_some());
}

#[test]
fn the_snapshot_reports_a_pending_wrap_after_a_print_to_the_last_column() {
    let mut emu = emulator(10, 5, None);

    text(&mut emu, "abcdefghi");
    let before = emu.build_snapshot();
    assert_eq!(before.cursor_wrap, WrapState::Settled);
    assert_eq!(before.cursor_pos.x, 9);

    text(&mut emu, "j");
    let full = emu.build_snapshot();
    assert_eq!(full.cursor_wrap, WrapState::Pending);
    assert_eq!(full.cursor_pos.x, 9, "the cursor is drawn on the last cell");

    text(&mut emu, "k");
    let wrapped = emu.build_snapshot();
    assert_eq!(wrapped.cursor_wrap, WrapState::Settled);
    assert_eq!(wrapped.cursor_pos.x, 1);
}
