// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A grapheme cluster that arrives in pieces ends up in the same cells as one
//! that arrives whole.
//!
//! Each case feeds the same text three ways: in one chunk, in two chunks, and
//! in one chunk with an SGR between the pieces (which the parser hands to the
//! handler as two separate runs of text). All three must produce the same
//! cells and cursor. Cells are read back as (text, role) pairs with trailing
//! blanks trimmed, because a narrowing attach leaves a blank where a wide
//! character's second half was.

use crossbeam_channel::{Receiver, unbounded};
use freminal_buffer::cell::CellRole;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const WIDTH: usize = 20;

type Cells = Vec<(String, CellRole)>;

fn make_state(width: usize) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(width, 5, 8, 16);
    (state, rx)
}

/// Row `row` as (text, role) pairs, trailing blank cells removed.
fn row_cells(state: &TerminalState, row: usize) -> Cells {
    let buffer = state.handler.buffer();
    let Some(row) = buffer.rows().get(row) else {
        return Vec::new();
    };
    let mut cells: Cells = row
        .cells()
        .iter()
        .map(|cell| (cell.into_utf8(buffer.clusters()), cell.role()))
        .collect();
    while cells
        .last()
        .is_some_and(|(text, role)| text == " " && *role == CellRole::Narrow)
    {
        cells.pop();
    }
    cells
}

/// A state of the given width with its scrollback capped at `scrollback_limit`
/// rows.
fn make_state_with_scrollback(
    width: usize,
    scrollback_limit: usize,
) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, Some(scrollback_limit));
    state.set_win_size(width, 5, 8, 16);
    (state, rx)
}

const fn cursor(state: &TerminalState) -> (usize, usize) {
    let pos = state.handler.buffer().cursor().pos;
    (pos.x, pos.y)
}

fn cells(expected: &[(&str, CellRole)]) -> Cells {
    expected
        .iter()
        .map(|(text, role)| ((*text).to_string(), *role))
        .collect()
}

const SGR: &str = "\x1b[1m";

/// Feed `prefix` (setup, always one chunk), then `first` and `second` three
/// ways, and check each outcome against `expected_rows` and `cursor_pos`.
fn assert_split_outcome(
    width: usize,
    prefix: &str,
    first: &str,
    second: &str,
    expected_rows: &[&[(&str, CellRole)]],
    cursor_pos: (usize, usize),
) {
    assert_split_feeds(width, prefix, first, second, expected_rows, cursor_pos);

    let (mut whole, _rx) = make_state(width);
    whole.handle_incoming_data(format!("{prefix}{first}{second}").as_bytes());
    check(&whole, "one chunk", expected_rows, cursor_pos);
}

/// Like [`assert_split_outcome`] without the one-chunk feed, for cases whose
/// whole-chunk outcome is a different (and separately specified) behaviour.
fn assert_split_feeds(
    width: usize,
    prefix: &str,
    first: &str,
    second: &str,
    expected_rows: &[&[(&str, CellRole)]],
    cursor_pos: (usize, usize),
) {
    let (mut two, _rx) = make_state(width);
    two.handle_incoming_data(prefix.as_bytes());
    two.handle_incoming_data(first.as_bytes());
    two.handle_incoming_data(second.as_bytes());
    check(&two, "two chunks", expected_rows, cursor_pos);

    let (mut sgr, _rx) = make_state(width);
    sgr.handle_incoming_data(format!("{prefix}{first}{SGR}{second}").as_bytes());
    check(&sgr, "across an SGR", expected_rows, cursor_pos);
}

fn check(
    state: &TerminalState,
    how: &str,
    expected_rows: &[&[(&str, CellRole)]],
    cursor_pos: (usize, usize),
) {
    for (index, expected) in expected_rows.iter().enumerate() {
        assert_eq!(
            row_cells(state, index),
            cells(expected),
            "row {index}, fed {how}"
        );
    }
    assert_eq!(cursor(state), cursor_pos, "cursor, fed {how}");
}

use CellRole::{Narrow, WideContinuation, WideHead};

// ── one cluster in pieces ────────────────────────────────────────────────

#[test]
fn a_combining_mark_attaches_across_the_split() {
    assert_split_outcome(
        WIDTH,
        "",
        "e",
        "\u{301}",
        &[&[("e\u{301}", Narrow)]],
        (1, 0),
    );
}

#[test]
fn a_following_cell_is_not_disturbed_by_a_mark_arriving_late() {
    assert_split_outcome(
        WIDTH,
        "",
        "ab",
        "\u{301}c",
        &[&[("a", Narrow), ("b\u{301}", Narrow), ("c", Narrow)]],
        (3, 0),
    );
}

#[test]
fn vs16_widens_a_heart_across_the_split() {
    assert_split_outcome(
        WIDTH,
        "",
        "\u{2764}",
        "\u{FE0F}",
        &[&[("\u{2764}\u{FE0F}", WideHead), (" ", WideContinuation)]],
        (2, 0),
    );
}

#[test]
fn vs16_widening_overwrites_the_next_cell_and_the_cursor_follows() {
    // "<heart>x": the late VS16 takes the column the heart's neighbour held,
    // so a following character lands after the widened heart.
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data("\u{2764}x".as_bytes());
    state.handle_incoming_data(b"\x1b[1;2H");
    assert_eq!(cursor(&state), (1, 0));
    state.handle_incoming_data("\u{FE0F}y".as_bytes());

    assert_eq!(
        row_cells(&state, 0),
        cells(&[
            ("\u{2764}\u{FE0F}", WideHead),
            (" ", WideContinuation),
            ("y", Narrow)
        ])
    );
    assert_eq!(cursor(&state), (3, 0));
}

#[test]
fn vs15_narrows_a_wide_emoji_across_the_split() {
    assert_split_outcome(
        WIDTH,
        "",
        "\u{1F600}",
        "\u{FE0E}",
        &[&[("\u{1F600}\u{FE0E}", Narrow)]],
        (1, 0),
    );
}

#[test]
fn a_zwj_emoji_joins_across_the_split() {
    assert_split_outcome(
        WIDTH,
        "",
        "\u{1F468}\u{200D}",
        "\u{1F469}",
        &[&[
            ("\u{1F468}\u{200D}\u{1F469}", WideHead),
            (" ", WideContinuation),
        ]],
        (2, 0),
    );
}

#[test]
fn a_regional_indicator_pair_joins_across_the_split() {
    assert_split_outcome(
        WIDTH,
        "",
        "\u{1F1FA}",
        "\u{1F1F8}",
        &[&[("\u{1F1FA}\u{1F1F8}", WideHead), (" ", WideContinuation)]],
        (2, 0),
    );
}

#[test]
fn sara_am_attaches_and_widens_across_the_split() {
    assert_split_outcome(
        WIDTH,
        "",
        "\u{0E01}",
        "\u{0E33}",
        &[&[("\u{0E01}\u{0E33}", WideHead), (" ", WideContinuation)]],
        (2, 0),
    );
}

#[test]
fn a_prepend_character_takes_the_letter_that_follows_across_the_split() {
    assert_split_outcome(
        WIDTH,
        "",
        "\u{0D4E}",
        "\u{0D15}",
        &[&[("\u{0D4E}\u{0D15}", Narrow)]],
        (1, 0),
    );
}

#[test]
fn a_prepend_character_takes_an_ascii_letter_that_follows_across_the_split() {
    // The first byte of an ASCII run is still checked against the cell before
    // it, because that cell may end in a Prepend character.
    assert_split_outcome(
        WIDTH,
        "",
        "\u{0D4E}",
        "abc",
        &[&[("\u{0D4E}a", Narrow), ("b", Narrow), ("c", Narrow)]],
        (3, 0),
    );
}

#[test]
fn an_ascii_run_after_ascii_never_attaches() {
    assert_split_outcome(
        WIDTH,
        "",
        "abc",
        "def",
        &[&[
            ("a", Narrow),
            ("b", Narrow),
            ("c", Narrow),
            ("d", Narrow),
            ("e", Narrow),
            ("f", Narrow),
        ]],
        (6, 0),
    );
}

// ── the previous cell is positional ──────────────────────────────────────

#[test]
fn a_mark_at_column_zero_of_a_soft_wrapped_row_attaches_to_the_row_above() {
    let (mut state, _rx) = make_state(5);
    state.handle_incoming_data(b"abcdef\r");
    assert_eq!(cursor(&state), (0, 1));
    state.handle_incoming_data("\u{301}".as_bytes());

    assert_eq!(
        row_cells(&state, 0),
        cells(&[
            ("a", Narrow),
            ("b", Narrow),
            ("c", Narrow),
            ("d", Narrow),
            ("e\u{301}", Narrow)
        ])
    );
    assert_eq!(row_cells(&state, 1), cells(&[("f", Narrow)]));
    assert_eq!(
        cursor(&state),
        (0, 1),
        "a non-widening attach does not move"
    );
}

#[test]
fn a_mark_at_the_left_margin_of_a_margin_wrapped_row_attaches_to_the_last_cell_within_the_margins()
{
    // DECLRMM margins at columns 3..=8 (1-based); `g` wraps to the left margin
    // of the second row. The mark arrives in its own chunk once the cursor is
    // back at that left margin.
    let (mut state, _rx) = make_state(10);
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;8s\x1b[1;3Habcdefg\x1b[2;3H");
    assert_eq!(cursor(&state), (2, 1));
    state.handle_incoming_data("\u{301}".as_bytes());

    assert_eq!(
        row_cells(&state, 0),
        cells(&[
            (" ", Narrow),
            (" ", Narrow),
            ("a", Narrow),
            ("b", Narrow),
            ("c", Narrow),
            ("d", Narrow),
            ("e", Narrow),
            ("f\u{301}", Narrow)
        ])
    );
    assert_eq!(
        row_cells(&state, 1),
        cells(&[(" ", Narrow), (" ", Narrow), ("g", Narrow)]),
        "the cell at the left margin is not the mark's target"
    );
    assert_eq!(cursor(&state), (2, 1));
}

#[test]
fn a_mark_after_cursor_positioning_attaches_to_the_cell_left_of_the_cursor() {
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data(b"abc\x1b[1;3H");
    assert_eq!(cursor(&state), (2, 0));
    state.handle_incoming_data("\u{301}".as_bytes());

    assert_eq!(
        row_cells(&state, 0),
        cells(&[("a", Narrow), ("b\u{301}", Narrow), ("c", Narrow)])
    );
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn a_mark_after_an_erased_cell_attaches_to_it() {
    // ECH blanks the cell but leaves it stored, so it is a previous cell.
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data(b"abc\x1b[1;2H\x1b[1X\x1b[1;3H");
    state.handle_incoming_data("\u{301}".as_bytes());

    assert_eq!(
        row_cells(&state, 0),
        cells(&[("a", Narrow), (" \u{301}", Narrow), ("c", Narrow)])
    );
}

#[test]
fn a_mark_at_column_zero_of_a_hard_broken_row_is_discarded() {
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data(b"ab\r\n");
    state.handle_incoming_data("\u{301}".as_bytes());
    assert_eq!(row_cells(&state, 1), Vec::new());
    assert_eq!(cursor(&state), (0, 1));

    state.handle_incoming_data(b"x");
    assert_eq!(row_cells(&state, 1), cells(&[("x", Narrow)]));
    assert_eq!(row_cells(&state, 0), cells(&[("a", Narrow), ("b", Narrow)]));
}

#[test]
fn a_zero_width_code_point_with_no_previous_cell_is_discarded() {
    for text in ["\u{200B}", "\u{301}", "\u{FE0F}", "\u{200D}"] {
        let (mut state, _rx) = make_state(WIDTH);
        state.handle_incoming_data(text.as_bytes());
        assert_eq!(row_cells(&state, 0), Vec::new(), "{text:?}");
        assert_eq!(cursor(&state), (0, 0), "{text:?}");

        state.handle_incoming_data(b"a");
        assert_eq!(row_cells(&state, 0), cells(&[("a", Narrow)]), "{text:?}");
    }
}

// ── the right edge ───────────────────────────────────────────────────────

#[test]
fn vs16_in_the_last_column_moves_the_cell_to_the_next_row_with_autowrap_on() {
    assert_split_outcome(
        5,
        "",
        "abcd\u{2764}",
        "\u{FE0F}",
        &[
            &[("a", Narrow), ("b", Narrow), ("c", Narrow), ("d", Narrow)],
            &[("\u{2764}\u{FE0F}", WideHead), (" ", WideContinuation)],
        ],
        (2, 1),
    );
}

#[test]
fn the_row_a_widened_cell_moves_to_is_a_soft_wrap_continuation() {
    use freminal_buffer::row::RowJoin;

    let (mut state, _rx) = make_state(5);
    state.handle_incoming_data("abcd\u{2764}".as_bytes());
    state.handle_incoming_data("\u{FE0F}".as_bytes());
    assert_eq!(
        state.handler.buffer().rows()[1].join,
        RowJoin::ContinueLogicalLine
    );
}

#[test]
fn vs16_in_the_last_column_overwrites_the_last_two_columns_with_autowrap_off() {
    assert_split_feeds(
        5,
        "\x1b[?7l",
        "abcd\u{2764}",
        "\u{FE0F}",
        &[&[
            ("a", Narrow),
            ("b", Narrow),
            ("c", Narrow),
            ("\u{2764}\u{FE0F}", WideHead),
            (" ", WideContinuation),
        ]],
        (4, 0),
    );
}

#[test]
fn vs16_in_the_last_column_of_the_last_row_at_full_scrollback_keeps_the_scrollback_limit() {
    const LIMIT: usize = 2;
    let (mut state, _rx) = make_state_with_scrollback(5, LIMIT);
    for line in 0..12 {
        state.handle_incoming_data(format!("{line}\r\n").as_bytes());
    }
    state.handle_incoming_data("abcd\u{2764}".as_bytes());
    let max_rows = 5 + LIMIT;
    assert_eq!(
        state.handler.buffer().rows().len(),
        max_rows,
        "the scrollback is full"
    );
    let last = max_rows - 1;
    assert_eq!(cursor(&state), (4, last), "pending wrap on the last row");

    state.handle_incoming_data("\u{FE0F}".as_bytes());

    assert_eq!(
        state.handler.buffer().rows().len(),
        max_rows,
        "the oldest row was evicted"
    );
    assert_eq!(
        row_cells(&state, last - 1),
        cells(&[("a", Narrow), ("b", Narrow), ("c", Narrow), ("d", Narrow)]),
        "the old cell was blanked"
    );
    assert_eq!(
        row_cells(&state, last),
        cells(&[("\u{2764}\u{FE0F}", WideHead), (" ", WideContinuation)]),
        "the widened cell is on the new last row"
    );
    assert_eq!(cursor(&state), (2, last));
}

// ── REP ──────────────────────────────────────────────────────────────────

#[test]
fn rep_repeats_a_wide_cluster_with_its_width() {
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data("\u{4E2D}\x1b[2b".as_bytes());

    assert_eq!(
        row_cells(&state, 0),
        cells(&[
            ("\u{4E2D}", WideHead),
            (" ", WideContinuation),
            ("\u{4E2D}", WideHead),
            (" ", WideContinuation),
            ("\u{4E2D}", WideHead),
            (" ", WideContinuation),
        ])
    );
    assert_eq!(cursor(&state), (6, 0));
}

#[test]
fn rep_after_an_attach_repeats_the_whole_attached_cell() {
    // The last thing written was a mark attaching to an earlier chunk's cell,
    // so REP repeats that cell with the mark.
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data(b"e");
    state.handle_incoming_data("\u{301}".as_bytes());
    state.handle_incoming_data(b"\x1b[2b");

    assert_eq!(
        row_cells(&state, 0),
        cells(&[
            ("e\u{301}", Narrow),
            ("e\u{301}", Narrow),
            ("e\u{301}", Narrow)
        ])
    );
    assert_eq!(cursor(&state), (3, 0));
}

#[test]
fn rep_after_a_widening_attach_repeats_the_cell_at_its_new_width() {
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data("\u{2764}".as_bytes());
    state.handle_incoming_data("\u{FE0F}".as_bytes());
    state.handle_incoming_data(b"\x1b[1b");

    assert_eq!(
        row_cells(&state, 0),
        cells(&[
            ("\u{2764}\u{FE0F}", WideHead),
            (" ", WideContinuation),
            ("\u{2764}\u{FE0F}", WideHead),
            (" ", WideContinuation),
        ])
    );
    assert_eq!(cursor(&state), (4, 0));
}

#[test]
fn a_discarded_mark_does_not_change_what_rep_repeats() {
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data(b"a\r\n");
    state.handle_incoming_data("\u{301}".as_bytes());
    state.handle_incoming_data(b"\x1b[2b");

    assert_eq!(row_cells(&state, 1), cells(&[("a", Narrow), ("a", Narrow)]));
}

/// The colour that names image 1 (24-bit, blue byte 1), then a placeholder.
const PLACEHOLDER_PREFIX: &str = "a\x1b[38;2;0;0;1m";

#[test]
fn a_late_mark_on_a_placeholder_attaches_to_its_cell_however_the_text_is_split() {
    // A Unicode placeholder is ordinary text: a mark arriving after it joins
    // its cell, in one chunk, in two, or with an SGR between them.
    assert_split_outcome(
        WIDTH,
        PLACEHOLDER_PREFIX,
        "\u{10EEEE}\u{0305}",
        "\u{030D}",
        &[&[("a", Narrow), ("\u{10EEEE}\u{0305}\u{030D}", Narrow)]],
        (2, 0),
    );
}

#[test]
fn a_late_mark_changes_the_tile_a_placeholder_shows() {
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,U=1,c=4,r=4,q=2;AAAA\x1b\\");
    state.handle_incoming_data(PLACEHOLDER_PREFIX.as_bytes());
    state.handle_incoming_data("\u{10EEEE}\u{0305}".as_bytes());

    // Cell (0, 1): the row mark names row 0 and, with nothing to its left to
    // continue from, column 0.
    let tile = |state: &TerminalState| {
        state
            .handler
            .buffer()
            .placeholder_runs_in_window(0, 0)
            .iter()
            .find(|run| run.origin_col <= 1 && 1 < run.origin_col + run.len)
            .map(|run| {
                (
                    run.image_id,
                    run.tile_row,
                    run.tile_col + (1 - run.origin_col),
                )
            })
    };
    assert_eq!(tile(&state), Some((1, 0, 0)));

    // The next chunk is only the column mark (table index 1): it attaches to
    // the same cell, which now names column 1.
    state.handle_incoming_data("\u{030D}".as_bytes());

    assert_eq!(tile(&state), Some((1, 0, 1)));
    assert_eq!(
        row_cells(&state, 0),
        cells(&[("a", Narrow), ("\u{10EEEE}\u{0305}\u{030D}", Narrow)])
    );
}

#[test]
fn rep_after_a_late_mark_on_a_placeholder_repeats_the_placeholder_with_its_marks() {
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data(b"\x1b_Ga=T,f=24,s=1,v=1,i=1,U=1,c=4,r=4,q=2;AAAA\x1b\\");
    state.handle_incoming_data(PLACEHOLDER_PREFIX.as_bytes());
    state.handle_incoming_data("\u{10EEEE}\u{0305}".as_bytes());
    state.handle_incoming_data("\u{030D}".as_bytes());
    state.handle_incoming_data(b"\x1b[2b");

    assert_eq!(
        row_cells(&state, 0),
        cells(&[
            ("a", Narrow),
            ("\u{10EEEE}\u{0305}\u{030D}", Narrow),
            ("\u{10EEEE}\u{0305}\u{030D}", Narrow),
            ("\u{10EEEE}\u{0305}\u{030D}", Narrow),
        ]),
        "REP repeats the cell as it now is, mark included"
    );
}

#[test]
fn rep_after_a_widen_right_of_the_right_margin_repeats_a_wide_cell() {
    // The heart sits in the column after the right margin, an ordinary column
    // whose line runs to the screen edge (xterm `dotext`), so VS16 widens it
    // into the last column. That fills the line, leaving a pending wrap, so
    // REP wraps (to the left margin) and repeats the cell as two columns.
    let (mut state, _rx) = make_state(10);
    state.handle_incoming_data(b"\x1b[1;9H\xe2\x9d\xa4\x1b[?69h\x1b[3;8s\x1b[1;10H");
    state.handle_incoming_data("\u{FE0F}".as_bytes());
    assert_eq!(
        (row_cells(&state, 0)[8].clone(), row_cells(&state, 0)[9].1),
        (("\u{2764}\u{FE0F}".to_string(), WideHead), WideContinuation),
        "the heart widened into the last column"
    );
    assert_eq!(cursor(&state), (9, 0));
    state.handle_incoming_data(b"\x1b[1b");

    let row = row_cells(&state, 1);
    assert_eq!(
        (row[2].clone(), row[3].1),
        (("\u{2764}\u{FE0F}".to_string(), WideHead), WideContinuation),
        "REP wrote the wide cell at the left margin of the next row"
    );
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn a_variation_selector_right_of_the_right_margin_widens_the_cell_in_one_write_or_two() {
    // A cursor right of the right margin has no right margin until the text
    // wraps, so the heart takes columns 9 and 10 of a 12 column line, whether
    // VS16 arrives with it or later.
    let setup = b"\x1b[?69h\x1b[3;8s\x1b[1;10H";
    let (mut whole, _rx) = make_state(12);
    whole.handle_incoming_data(setup);
    whole.handle_incoming_data("\u{2764}\u{FE0F}".as_bytes());
    let (mut split, _rx) = make_state(12);
    split.handle_incoming_data(setup);
    split.handle_incoming_data("\u{2764}".as_bytes());
    split.handle_incoming_data("\u{FE0F}".as_bytes());

    assert_eq!(row_cells(&whole, 0)[9].1, WideHead, "one write");
    assert_eq!(row_cells(&split, 0), row_cells(&whole, 0));
    assert_eq!(cursor(&split), cursor(&whole));
}

// ── narrow width of U+17D8 ───────────────────────────────────────────────

#[test]
fn khmer_sign_beyyal_takes_one_column() {
    // The width tables rate it one column; `unicode-width` said three.
    let (mut state, _rx) = make_state(WIDTH);
    state.handle_incoming_data("a\u{17D8}b".as_bytes());

    assert_eq!(
        row_cells(&state, 0),
        cells(&[("a", Narrow), ("\u{17D8}", Narrow), ("b", Narrow)])
    );
    assert_eq!(cursor(&state), (3, 0));
}

// ── chunk boundaries never change the cells ──────────────────────────────

/// Text pieces covering every way a chunk can start or end: printable ASCII,
/// a Prepend character (which the next code point attaches to, ASCII
/// included), a ZWJ, marks, an emoji, a regional indicator, a wide letter, a
/// spacing mark and a cluster too long to be stored inline.
const PIECES: [&str; 16] = [
    "a",
    " ",
    "xy",
    "\u{0D4E}",
    "\u{0600}",
    "\u{200D}",
    "\u{0301}",
    "e\u{0301}",
    "\u{1F600}",
    "\u{2764}",
    "\u{FE0F}",
    "\u{1F1FA}",
    "\u{4E2D}",
    "\u{0E33}",
    "a\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
    "\u{1F468}\u{200D}\u{1F469}",
];

/// The row and cursor after feeding `chunks` as separate reads.
fn fed(chunks: &[&str]) -> (Cells, (usize, usize)) {
    let (mut state, _rx) = make_state(WIDTH);
    for chunk in chunks {
        state.handle_incoming_data(chunk.as_bytes());
    }
    (row_cells(&state, 0), cursor(&state))
}

/// The shortcut for an ASCII chunk after an ASCII cell skips the previous-cell
/// lookup; every other combination takes the general path. Both must leave the
/// cells exactly as the whole text fed in one chunk does, for every ordered
/// pair of pieces and every triple from a smaller set that includes the
/// Prepend-then-ASCII case.
#[test]
fn every_split_of_a_piece_sequence_matches_the_whole_text() {
    for first in PIECES {
        for second in PIECES {
            assert_eq!(
                fed(&[first, second]),
                fed(&[&format!("{first}{second}")]),
                "{first:?} then {second:?}"
            );
        }
    }
    let small = [
        "a",
        "xy",
        "\u{0D4E}",
        "\u{200D}",
        "\u{0301}",
        "\u{1F600}",
        "\u{FE0F}",
        "\u{4E2D}",
    ];
    for first in small {
        for second in small {
            for third in small {
                assert_eq!(
                    fed(&[first, second, third]),
                    fed(&[&format!("{first}{second}{third}")]),
                    "{first:?} then {second:?} then {third:?}"
                );
            }
        }
    }
}

/// Text written from right of the right margin runs to the screen edge, wraps
/// to the left margin of the next row, and a mark that arrives there in a later
/// write lands on the cell the one-write form attaches it to.
///
/// 12 columns, margins on columns 3 to 8, the cursor on column 10: `ab` and
/// `target` fill columns 10 to 12, `d` wraps to the left margin of the next row.
fn assert_mark_after_a_line_that_ran_to_the_screen_edge(target: &str, mark: &str) {
    let setup = "\x1b[?69h\x1b[3;8s\x1b[1;10H";

    let (mut whole, _rx) = make_state(12);
    whole.handle_incoming_data(format!("{setup}ab{target}{mark}d").as_bytes());

    let (mut split, _rx) = make_state(12);
    split.handle_incoming_data(format!("{setup}ab{target}d\x1b[2;3H").as_bytes());
    assert_eq!(cursor(&split), (2, 1), "the cursor is at the left margin");
    split.handle_incoming_data(mark.as_bytes());

    // Only the first row is compared: a mark that widens its cell wraps the
    // cell onto the next row, over the `d` the two-write form already put there.
    assert_eq!(
        row_cells(&split, 0),
        row_cells(&whole, 0),
        "the mark that arrives later attaches as in one write"
    );
}

#[test]
fn a_combining_mark_at_the_left_margin_after_a_line_run_to_the_screen_edge_attaches_to_its_last_cell()
 {
    assert_mark_after_a_line_that_ran_to_the_screen_edge("c", "\u{301}");

    let (mut state, _rx) = make_state(12);
    state.handle_incoming_data(b"\x1b[?69h\x1b[3;8s\x1b[1;10Habcd\x1b[2;3H");
    state.handle_incoming_data("\u{301}".as_bytes());
    assert_eq!(
        row_cells(&state, 0).last(),
        Some(&("c\u{301}".to_string(), Narrow))
    );
}

#[test]
fn a_sara_am_at_the_left_margin_after_a_line_run_to_the_screen_edge_attaches_to_its_last_cell() {
    assert_mark_after_a_line_that_ran_to_the_screen_edge("\u{0E01}", "\u{0E33}");
}

#[test]
fn a_vs16_at_the_left_margin_after_a_line_run_to_the_screen_edge_attaches_to_its_last_cell() {
    assert_mark_after_a_line_that_ran_to_the_screen_edge("\u{2764}", "\u{FE0F}");
}
