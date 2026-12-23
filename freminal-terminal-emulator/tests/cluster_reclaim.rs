// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Reclaiming the cluster table from the emulator: the holder the buffer
//! cannot see (REP's character), the idle-tick and after-output triggers, and
//! a clock that redraws a text-sizing block far more times than the table has
//! room for.

use freminal_common::buffer_states::cluster_table::{
    MAX_CLUSTER_TABLE_BYTES, MAX_MULTICELL_TABLE_BYTES,
};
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

/// The text of the cell at `row`, `col` of the visible screen.
fn cell_text(state: &TerminalState, row: usize, col: usize) -> String {
    let buffer = state.handler.buffer();
    buffer
        .visible_rows(0)
        .get(row)
        .and_then(|r| r.cells().get(col))
        .map_or_else(String::new, |cell| cell.into_utf8(buffer.clusters()))
}

/// A grapheme cluster: `base` followed by combining marks U+0300..=U+036F
/// chosen by the offsets in `marks`, the first of which vary with `n`. It is
/// `1 + 2 * marks` bytes long, and distinct for distinct `(base, n)` as long
/// as `n` stays under 112 ^ 3.
fn cluster(base: char, n: usize, marks: usize) -> String {
    let mut text = String::from(base);
    for index in 0..marks {
        let offset = match index {
            0 => n % 112,
            1 => (n / 112) % 112,
            2 => (n / (112 * 112)) % 112,
            _ => 1,
        };
        let mark = u32::try_from(offset)
            .ok()
            .and_then(|offset| char::from_u32(0x300 + offset))
            .unwrap_or('\u{301}');
        text.push(mark);
    }
    text
}

/// A 15-byte cluster, the shortest the table stores, distinct per `(n, tag)`.
fn small(n: usize, tag: u8) -> String {
    cluster(char::from(b'a' + tag), n, 7)
}

/// Fill the cluster-byte budget with clusters that stay on screen, leaving
/// `leave` bytes free: 4,096 of 255 bytes, then as many of 15 as fit. The
/// cursor is left at the start of a blank line.
fn fill_cluster_budget(state: &mut TerminalState, leave: usize) {
    let mut text = String::new();
    for n in 0..4096 {
        text.push_str(&cluster('f', n, 127));
    }
    for n in 0..(4096 - leave) / 15 {
        text.push_str(&cluster('g', n, 7));
    }
    // End on a blank line, so what a test then writes at its start does not
    // overwrite (and so free) a cluster from the fill.
    text.push_str("\r\n");
    state.handle_incoming_data(text.as_bytes());
    assert_eq!(
        state.handler.buffer().clusters().byte_len(),
        MAX_CLUSTER_TABLE_BYTES - leave
    );
}

const fn sweeps(state: &TerminalState) -> usize {
    state.handler.buffer().clusters().sweep_count()
}

/// A table whose cluster budget is full of live text turns every new long
/// cluster away. Six calls that each refuse twice as many as the last grow the
/// end-of-output backoff to 64 refusals. Then everything on screen and in
/// scrollback goes (`reset`), and new long clusters must draw again once an
/// idle tick has run: the backoff must not stand between the program and the
/// room that is free.
fn assert_room_recovers_after(reset: &[u8]) {
    let mut state = TerminalState::default();
    fill_cluster_budget(&mut state, 1);
    for k in 0..6 {
        let mut refused = String::new();
        for i in 0..(1_usize << k) {
            refused.push('\r');
            refused.push_str(&small(k * 100 + i, 0));
        }
        state.handle_incoming_data(refused.as_bytes());
    }
    assert_eq!(sweeps(&state), 6, "each call ended in a fruitless sweep");

    state.handle_incoming_data(reset);

    let mut unrecovered = Vec::new();
    for i in 0..100 {
        state.handle_incoming_data(format!("\x1b[5;1H{}", small(1000 + i, 1)).as_bytes());
        let _ = state
            .handler
            .reclaim_clusters_if_due(ReclaimTrigger::IdleTick);
        // The first cluster is the one the table turned away to start with;
        // the idle tick that follows it is what frees the room.
        if i > 0 && cell_text(&state, 4, 0) == "\u{FFFD}" {
            unrecovered.push(i);
        }
    }
    assert_eq!(unrecovered, Vec::<usize>::new(), "cells left as U+FFFD");
}

#[test]
fn room_recovers_for_new_clusters_after_a_clear_and_ed_3() {
    assert_room_recovers_after(b"\x1b[2J\x1b[3J\x1b[Hx\x1b[2J\x1b[H");
}

#[test]
fn room_recovers_for_new_clusters_after_ris() {
    assert_room_recovers_after(b"\x1bc");
}

/// Each 32-byte call interns one cluster, overwrites it, and is refused the
/// next; the end-of-output sweep then frees exactly that one entry. If that
/// reset the backoff, every call would sweep the whole table.
#[test]
fn a_stream_that_frees_one_entry_per_refusal_cannot_force_a_sweep_per_call() {
    const CALLS: usize = 500;
    // The backoff doubles on each such sweep: about log2(CALLS) of them, and
    // a small margin.
    const BOUND: usize = 2 * 9 + 3;
    let mut state = TerminalState::default();
    fill_cluster_budget(&mut state, 16);
    let before = sweeps(&state);
    for n in 0..CALLS {
        let call = format!("\r{}\r{}", small(n, 3), small(n, 4));
        state.handle_incoming_data(call.as_bytes());
    }
    let swept = sweeps(&state) - before;
    assert!(swept <= BOUND, "{swept} sweeps in {CALLS} calls");
    assert!(swept > 0, "the backstop still runs");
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
