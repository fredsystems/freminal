// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Reclaiming the cluster table from the emulator: the holder the buffer
//! cannot see (REP's character), the idle-tick and after-output triggers, and
//! a clock that redraws a text-sizing block far more times than the table has
//! room for.

use freminal_common::buffer_states::cluster_table::MAX_MULTICELL_TABLE_BYTES;
use freminal_terminal_emulator::{
    state::internal::TerminalState, terminal_handler::ReclaimTrigger,
};

/// A 15-byte grapheme: too long for an inline cell, so it is a table entry.
fn cluster_a() -> String {
    format!("a{}", "\u{0301}".repeat(7))
}

/// The text of the cell at `col` on the top row of the visible screen.
fn top_row_cell_text(state: &TerminalState, col: usize) -> String {
    let buffer = state.handler.buffer();
    buffer
        .visible_rows(0)
        .first()
        .and_then(|row| row.cells().get(col))
        .map_or_else(String::new, |cell| cell.into_utf8(buffer.clusters()))
}

fn clock_text(tick: usize) -> String {
    format!("12:34:56 tick {tick:06}")
}

fn clock_redraw(tick: usize) -> Vec<u8> {
    format!("\x1b[1;1H\x1b]66;w=2;{}\x1b\\", clock_text(tick)).into_bytes()
}

/// REP repeats a character that no cell holds any more; a sweep that did not
/// count it as a holder would free it and REP would draw U+FFFD.
#[test]
fn rep_still_repeats_a_cluster_no_cell_holds_after_a_reclaim() {
    let mut state = TerminalState::default();
    let a = cluster_a();
    state.handle_incoming_data(a.as_bytes());
    assert_eq!(state.handler.buffer().clusters().len(), 1);

    // Erase the only cell holding it. Erasing draws nothing, so REP's
    // character is still the cluster.
    state.handle_incoming_data(b"\x1b[H\x1b[2K");
    assert_eq!(top_row_cell_text(&state, 0), "");

    let outcome = state.handler.reclaim_clusters();
    assert_eq!(outcome.freed, 0, "REP's character is a root");

    state.handle_incoming_data(b"\x1b[H\x1b[1b");
    assert_eq!(top_row_cell_text(&state, 0), a);
}

/// Once something else is the last graphic character, nothing roots the
/// cluster and the sweep frees it.
#[test]
fn a_cluster_nothing_holds_is_freed() {
    let mut state = TerminalState::default();
    state.handle_incoming_data(cluster_a().as_bytes());
    state.handle_incoming_data(b"\x1b[H\x1b[2Kx");

    let outcome = state.handler.reclaim_clusters();
    assert_eq!(outcome.freed, 1);
    assert_eq!(state.handler.buffer().clusters().len(), 0);
}

/// A clock redrawn 20 000 times, with the idle tick checked after each
/// redraw, ends with its last text on screen and a table that never came near
/// its cap.
#[test]
fn a_redrawing_clock_with_idle_ticks_keeps_the_table_small() {
    const REDRAWS: usize = 20_000;
    let mut state = TerminalState::default();
    let mut sweeps = 0_usize;
    for tick in 1..=REDRAWS {
        state.handle_incoming_data(&clock_redraw(tick));
        assert_eq!(
            top_row_cell_text(&state, 0),
            clock_text(tick),
            "redraw {tick} was drawn"
        );
        if state
            .handler
            .reclaim_clusters_if_due(ReclaimTrigger::IdleTick)
            .is_some()
        {
            sweeps += 1;
        }
    }

    assert_eq!(top_row_cell_text(&state, 0), clock_text(REDRAWS));
    assert!(sweeps > 0, "the idle tick must have swept");
    let bytes = state.handler.buffer().clusters().multicell_byte_len();
    assert!(
        bytes < MAX_MULTICELL_TABLE_BYTES / 2,
        "table holds {bytes} bytes of block text"
    );
}

/// With no idle tick at all, the check at the end of each output call still
/// recovers room once the table has refused an entry, so the last redraw is
/// drawn.
///
/// One redraw in roughly 13,000 is refused by design: the table turns away the
/// entry that finds it full, and that refusal is what triggers the backstop
/// sweep at the end of the call. So the test checks the last redraw, not every
/// one.
#[test]
fn a_redrawing_clock_without_idle_ticks_still_draws_its_last_text() {
    const REDRAWS: usize = 20_000;
    let mut state = TerminalState::default();
    for tick in 1..=REDRAWS {
        state.handle_incoming_data(&clock_redraw(tick));
    }
    assert_eq!(top_row_cell_text(&state, 0), clock_text(REDRAWS));
}

/// The check at the end of an output call does not sweep a table that has
/// refused nothing: a freed-but-unswept entry stays counted.
#[test]
fn output_does_not_sweep_a_table_that_refused_nothing() {
    let mut state = TerminalState::default();
    state.handle_incoming_data(cluster_a().as_bytes());
    state.handle_incoming_data(b"\x1b[H\x1b[2Kx");
    state.handle_incoming_data(b"plain text");
    assert_eq!(
        state.handler.buffer().clusters().len(),
        1,
        "nothing was refused, so nothing was swept"
    );

    // The idle tick is not due either (the table is nearly empty); an
    // explicit sweep is what frees it.
    assert!(
        state
            .handler
            .reclaim_clusters_if_due(ReclaimTrigger::IdleTick)
            .is_none()
    );
    assert_eq!(state.handler.reclaim_clusters().freed, 1);
    assert_eq!(state.handler.buffer().clusters().len(), 0);
}
