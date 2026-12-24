// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Reclaiming the cluster table from the emulator: the holder the buffer
//! cannot see (REP's character), the idle-tick and after-output triggers, and
//! a clock that redraws a text-sizing block far more times than the table has
//! room for.

use freminal_common::buffer_states::cluster_table::{
    MAX_CLUSTER_TABLE_BYTES, MAX_MULTICELL_TABLE_BYTES, RECLAIM_WORK_DIVISOR, ReclaimOutcome,
};
use freminal_terminal_emulator::{
    state::internal::TerminalState,
    terminal_handler::{ClusterSweep, ReclaimTrigger},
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

/// Input that changes nothing on screen: `bytes` bytes (rounded up to a whole
/// sequence) of SGR reset. It counts toward the end-of-output sweep's work
/// bound without touching the table.
fn no_op_padding(bytes: usize) -> String {
    "\x1b[m".repeat(bytes / 3 + 1)
}

/// Enough padding that the work bound is met for the small screens of the
/// tests that do not fill the scrollback: a sweep of a few thousand units of work is
/// allowed again after a few hundred bytes.
const WORK_PADDING_BYTES: usize = 4096;

/// Lines of output that fill the scrollback to its limit, so a sweep scans
/// hundreds of thousands of units of work. A row stores only its content, so the
/// lines are nearly as wide as the screen.
const SCROLLBACK_FILL_LINES: usize = 12_000;

fn fill_scrollback(state: &mut TerminalState) {
    let line = format!("{}\r\n", "x".repeat(78));
    for _ in 0..SCROLLBACK_FILL_LINES / 1000 {
        state.handle_incoming_data(line.repeat(1000).as_bytes());
    }
}

/// The PTY loop's rule for the idle tick, written down for these tests: the
/// loop arms the tick while a sweep is due, and the tick sweeps. The streams
/// here never move the scrollback extent, never read it and have no deadline
/// pending, so the due state is the only thing that would arm it.
///
/// This does not test the loop; the arming itself is pinned by the tests in
/// the binary's `pty.rs`. What it guards is that `cluster_sweep_due` and the
/// condition the `IdleTick` sweep acts on do not drift apart: a tick that is
/// armed whenever `cluster_sweep_due` says `Due` must then sweep.
fn idle_tick_when_armed(state: &mut TerminalState) -> Option<ReclaimOutcome> {
    match state.handler.cluster_sweep_due() {
        ClusterSweep::Due => state
            .handler
            .reclaim_clusters_if_due(ReclaimTrigger::IdleTick),
        ClusterSweep::NotDue => None,
    }
}

/// A block text of exactly 4,096 bytes, distinct for each `seed`.
fn block_text(seed: usize) -> String {
    let mut text = format!("{seed:08}-");
    text.push_str(&"x".repeat(4096 - text.len()));
    text
}

fn block(seed: usize) -> String {
    format!("\x1b]66;w=2;{}\x1b\\", block_text(seed))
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
        // Enough harmless input that the end-of-output sweep's work bound is
        // met, so the call's sweep is decided by the refusals alone.
        let mut refused = no_op_padding(WORK_PADDING_BYTES);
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
        let _ = idle_tick_when_armed(&mut state);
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

/// A clock redrawn 20 000 times, with the idle tick run after each redraw
/// only when the PTY loop would arm it (a sweep is due: see
/// [`idle_tick_when_armed`]), draws every redraw and ends with a table that
/// never came near its cap.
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
        if idle_tick_when_armed(&mut state).is_some() {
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

/// A stream that fills the block-text budget with 60 live texts and 4
/// rotating ones, then on each call erases the row of the rotating ones,
/// writes four new 4 KiB texts and is refused a fifth, makes the table
/// refuse on every call and (without a work bound) sweep on every call, each
/// sweep scanning the whole scrollback.
///
/// The end-of-output sweeps may do at most `RECLAIM_WORK_DIVISOR` units of work
/// per input byte, plus one sweep (the first one has no previous sweep to be
/// held to). The count is work, not time, so the test is deterministic.
#[test]
fn a_stream_of_refused_blocks_cannot_make_sweeps_do_more_work_than_the_work_bound_allows() {
    const CALLS: usize = 500;
    let mut state = TerminalState::default();
    fill_scrollback(&mut state);

    // 60 texts that stay on screen, and the 4 that the calls below rotate.
    let mut live = String::from("\x1b[3;1H");
    for seed in 0..60 {
        live.push_str(&block(100_000 + seed));
    }
    live.push_str("\x1b[1;1H");
    for seed in 0..4 {
        live.push_str(&block(200_000 + seed));
    }
    state.handle_incoming_data(live.as_bytes());

    // One full sweep, to know what a sweep costs here.
    let sweep_cost = state.handler.reclaim_clusters().work;
    let call_len = {
        let mut probe = String::from("\x1b[1;1H\x1b[2K");
        for seed in 0..5 {
            probe.push_str(&block(seed));
        }
        probe.len()
    };
    assert!(
        sweep_cost >= RECLAIM_WORK_DIVISOR * call_len,
        "a sweep of {sweep_cost} units of work must cost more than {RECLAIM_WORK_DIVISOR} calls of \
         {call_len} bytes, or the bound would never hold one back"
    );

    let work_before = state.handler.cluster_sweep_work();
    let sweeps_before = sweeps(&state);
    let mut fed = 0_usize;
    for n in 0..CALLS {
        let mut call = String::from("\x1b[1;1H\x1b[2K");
        for j in 0..5 {
            call.push_str(&block(1_000 + n * 5 + j));
        }
        fed += call.len();
        state.handle_incoming_data(call.as_bytes());
    }

    let swept = sweeps(&state) - sweeps_before;
    let swept_work = state.handler.cluster_sweep_work() - work_before;
    assert!(swept > 0, "the backstop still runs");
    assert!(
        swept_work <= RECLAIM_WORK_DIVISOR * fed + sweep_cost,
        "{swept} sweeps did {swept_work} units of work for {fed} bytes of input"
    );
}

/// While the input since the last sweep is under `1 / RECLAIM_WORK_DIVISOR` of
/// what that sweep did, refusals alone do not sweep at the end of a call;
/// once the input reaches it, the end of the next call does.
#[test]
fn the_end_of_output_sweep_waits_for_the_work_bound_and_then_runs() {
    let mut state = TerminalState::default();
    fill_scrollback(&mut state);
    fill_cluster_budget(&mut state, 1);
    // A sweep that frees nothing doubles the refusal threshold to 2.
    let cost = state.handler.reclaim_clusters().work;
    assert!(cost > 16 * 64, "{cost}");
    let before = sweeps(&state);

    let refused = format!("\r{}\r{}", small(1, 2), small(2, 2));
    state.handle_incoming_data(refused.as_bytes());
    assert_eq!(sweeps(&state), before, "two refusals but too little input");
    assert_eq!(state.handler.cluster_sweep_due(), ClusterSweep::Due);

    let needed = cost.div_ceil(RECLAIM_WORK_DIVISOR);
    state.handle_incoming_data(no_op_padding(needed / 2).as_bytes());
    assert_eq!(sweeps(&state), before, "half the input is not enough");

    state.handle_incoming_data(no_op_padding(needed).as_bytes());
    assert_eq!(sweeps(&state), before + 1, "the bound is met");
}

/// A flood of refused clusters that never leaves a quiet moment is not swept
/// for by the end-of-output check once the bound holds it back, but when the
/// flood stops the table is due, the idle tick sweeps it and new clusters draw
/// again.
#[test]
fn a_refusing_flood_recovers_at_the_next_idle_tick() {
    let mut state = TerminalState::default();
    fill_scrollback(&mut state);
    fill_cluster_budget(&mut state, 1);
    let cost = state.handler.reclaim_clusters().work;
    // Everything on screen and in scrollback is dead from here on, but the
    // last sweep was a large one.
    state.handle_incoming_data(b"\x1b[2J\x1b[3J\x1b[H");
    let before = sweeps(&state);

    for n in 0..300 {
        let call = format!("\r{}\r{}\r{}", small(n, 0), small(n, 1), small(n, 2));
        state.handle_incoming_data(call.as_bytes());
    }
    assert_eq!(
        sweeps(&state),
        before,
        "the work bound held every end-of-output sweep back ({cost} units of work to repay)"
    );
    assert_eq!(state.handler.cluster_sweep_due(), ClusterSweep::Due);

    let outcome = idle_tick_when_armed(&mut state).expect("the tick is armed and sweeps");
    assert!(outcome.freed > 0, "the dead entries are freed");
    assert_eq!(state.handler.cluster_sweep_due(), ClusterSweep::NotDue);

    state.handle_incoming_data(format!("\x1b[5;1H{}", small(9_999, 3)).as_bytes());
    assert_eq!(cell_text(&state, 4, 0), small(9_999, 3));
}

/// A text sizing sequence with `meta` as its metadata and the 4,096-byte text
/// of `seed`, at the top left of the screen.
fn sized_block(meta: &str, seed: usize) -> String {
    format!("\x1b[H\x1b]66;{meta};{}\x1b\\", block_text(seed))
}

/// A 40-column, 70-row screen, so 64 blocks of 4 KiB fit below the top rows.
fn tall_screen() -> TerminalState {
    let mut state = TerminalState::default();
    state.set_win_size(40, 70, 8, 16);
    state
}

/// A screen whose block-text budget is held in full by live blocks (rows 6
/// and below), leaving the top rows free for the block a test draws.
fn screen_with_full_block_budget() -> TerminalState {
    let mut state = tall_screen();
    let live: String = (0..MAX_MULTICELL_TABLE_BYTES / 4096)
        .map(|n| ["\x1b[", &(6 + n).to_string(), ";1H", &block(500_000 + n)].concat())
        .collect();
    state.handle_incoming_data(live.as_bytes());
    assert_eq!(
        state.handler.buffer().clusters().multicell_byte_len(),
        MAX_MULTICELL_TABLE_BYTES,
        "every byte of the budget is held by text on screen"
    );
    state
}

/// The block geometry of every cell in the top `rows` rows and `cols` columns.
fn block_geometry(state: &TerminalState, rows: usize, cols: usize) -> Vec<String> {
    let buffer = state.handler.buffer();
    let mut grid = Vec::new();
    for row in buffer.visible_rows(0).iter().take(rows) {
        for cell in row.cells().iter().take(cols) {
            grid.push(format!("{:?}", cell.multicell()));
        }
    }
    grid
}

/// Draw `meta`'s block as a program does when the budget is full (`refused`)
/// and on an empty table (`stored`), then write `after` on each.
fn refused_and_stored(meta: &str, after: &str) -> (TerminalState, TerminalState) {
    let mut refused = screen_with_full_block_budget();
    let mut stored = tall_screen();
    refused.handle_incoming_data(sized_block(meta, 900_000).as_bytes());
    stored.handle_incoming_data(sized_block(meta, 900_000).as_bytes());
    refused.handle_incoming_data(after.as_bytes());
    stored.handle_incoming_data(after.as_bytes());
    (refused, stored)
}

const fn cursor(state: &TerminalState) -> (usize, usize) {
    let pos = state.handler.buffer().cursor().pos;
    (pos.x, pos.y)
}

#[test]
fn a_block_turned_away_for_room_keeps_its_size() {
    let (refused, stored) = refused_and_stored("w=3", "");
    assert_eq!(
        block_geometry(&refused, 1, 6),
        block_geometry(&stored, 1, 6),
        "the same three block cells and nothing else"
    );
    assert!(
        block_geometry(&refused, 1, 3)
            .iter()
            .all(|geometry| geometry != "None"),
        "the cells are block cells"
    );
}

#[test]
fn a_block_turned_away_for_room_shows_a_replacement_character() {
    let (refused, stored) = refused_and_stored("w=3", "");
    assert_eq!(cell_text(&refused, 0, 0), "\u{FFFD}");
    assert_eq!(cell_text(&stored, 0, 0), block_text(900_000));
}

#[test]
fn a_block_turned_away_for_room_moves_the_cursor_as_a_stored_one_does() {
    let (refused, stored) = refused_and_stored("w=3", "");
    assert_eq!(cursor(&refused), cursor(&stored));
    assert_eq!(cursor(&refused), (3, 0));
}

#[test]
fn text_after_a_block_turned_away_for_room_lands_where_it_does_after_a_stored_one() {
    let (refused, stored) = refused_and_stored("w=3", "Z");
    assert_eq!(cell_text(&refused, 0, 3), "Z");
    assert_eq!(cell_text(&stored, 0, 3), "Z");
    assert_eq!(cursor(&refused), cursor(&stored));
}

#[test]
fn a_tall_block_turned_away_for_room_keeps_all_its_rows() {
    let (refused, stored) = refused_and_stored("s=3:w=2", "Z");
    assert_eq!(
        block_geometry(&refused, 4, 8),
        block_geometry(&stored, 4, 8),
        "a block 6 columns wide and 3 rows tall, and nothing around it"
    );
    let drawn = block_geometry(&refused, 3, 6)
        .iter()
        .filter(|geometry| geometry.as_str() != "None")
        .count();
    assert_eq!(drawn, 18, "all three rows of six cells are block cells");
    assert_eq!(cell_text(&refused, 0, 0), "\u{FFFD}");
    assert_eq!(cursor(&refused), cursor(&stored));
    assert_eq!(cell_text(&refused, 0, 6), "Z");
}

/// A text the table would never hold, whatever room it had, is still
/// discarded: nothing is drawn and the cursor stays.
#[test]
fn text_the_table_refuses_for_itself_is_still_discarded_when_the_budget_is_full() {
    let too_long = format!("\x1b[H\x1b]66;w=3;{}\x1b\\", "x".repeat(4097));
    let c1_control = "\x1b[H\x1b]66;w=3;\u{85}some text long enough to be interned\x1b\\";
    for sequence in [too_long.as_str(), c1_control] {
        let mut state = screen_with_full_block_budget();
        state.handle_incoming_data(sequence.as_bytes());
        assert_eq!(cursor(&state), (0, 0), "the cursor did not move");
        assert_eq!(cell_text(&state, 0, 0), "", "nothing was drawn");
        assert!(
            block_geometry(&state, 1, 4)
                .iter()
                .all(|geometry| geometry == "None"),
            "no block cells"
        );
    }
}
