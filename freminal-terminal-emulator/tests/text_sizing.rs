// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The kitty text sizing protocol (`OSC 66`), width-only stage: sequences at
//! scale 1 drawn through the full parser -> handler -> buffer pipeline.
//!
//! The expectations come from the protocol page (`text-sizing-protocol.rst`,
//! kitty 0.51.1): the block rules (a block of `w` cells), the wrapping rules,
//! the overwrite rules 2 and 3, the cursor advance and the CPR probe.

use crossbeam_channel::Receiver;
use freminal_buffer::cell::Cell;
use freminal_buffer::row::RowOrigin;
use freminal_common::buffer_states::cell_width::WidthSource;
use freminal_common::buffer_states::text_sizing::{FractionalScale, MulticellGeometry};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

/// A terminal of `cols` x `rows`, plus the receiver for its replies.
fn make_state(cols: usize, rows: usize) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(cols, rows, 8, 16);
    (state, rx)
}

fn feed(state: &mut TerminalState, stream: &str) {
    state.handle_incoming_data(stream.as_bytes());
}

/// One OSC 66 sequence ended by BEL.
fn osc66(metadata: &str, text: &str) -> String {
    format!("\x1b]66;{metadata};{text}\x07")
}

/// The text of the cell at column `x` of row `y` (a space for a cell that was
/// never written).
fn text_at(state: &TerminalState, y: usize, x: usize) -> String {
    let buffer = state.handler.buffer();
    buffer
        .visible_rows(0)
        .get(y)
        .and_then(|row| row.cells().get(x))
        .map_or_else(|| " ".to_string(), |cell| cell.into_utf8(buffer.clusters()))
}

/// `(dx, columns)` of the block cell at column `x` of row `y`, if it is one.
fn block_at(state: &TerminalState, y: usize, x: usize) -> Option<(usize, usize)> {
    state
        .handler
        .buffer()
        .visible_rows(0)
        .get(y)
        .and_then(|row| row.cells().get(x))
        .and_then(Cell::multicell)
        .map(|geometry| (usize::from(geometry.dx()), geometry.columns()))
}

/// How many cells of row `y` belong to a block.
fn block_cell_count(state: &TerminalState, y: usize) -> usize {
    state
        .handler
        .buffer()
        .visible_rows(0)
        .get(y)
        .map_or(0, |row| {
            row.cells()
                .iter()
                .filter(|cell| cell.multicell().is_some())
                .count()
        })
}

/// The cursor as `(x, y)`, zero-based.
const fn cursor(state: &TerminalState) -> (usize, usize) {
    let pos = state.handler.buffer().cursor().pos;
    (pos.x, pos.y)
}

/// Ask for the cursor position (CPR) and return the reply, one-based.
fn cpr(state: &mut TerminalState, rx: &Receiver<PtyWrite>) -> String {
    feed(state, "\x1b[6n");
    let mut reply = Vec::new();
    for write in rx.try_iter() {
        if let PtyWrite::Write(bytes) = write {
            reply.extend(bytes);
        }
    }
    String::from_utf8_lossy(&reply).into_owned()
}

/// The background colour of the cell at column `x` of row `y`.
fn background_at(
    state: &TerminalState,
    y: usize,
    x: usize,
) -> Option<freminal_common::colors::TerminalColor> {
    state
        .handler
        .buffer()
        .visible_rows(0)
        .get(y)
        .and_then(|row| row.cells().get(x))
        .map(|cell| cell.tag().colors.background_color)
}

// ---------------------------------------------------------------------------
// The block and the cursor advance
// ---------------------------------------------------------------------------

#[test]
fn width_one_block_holds_its_text_and_moves_the_cursor_one_cell() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("w=1", "a"));
    assert_eq!(text_at(&state, 0, 0), "a");
    assert_eq!(block_at(&state, 0, 0), Some((0, 1)));
    assert_eq!(block_at(&state, 0, 1), None);
    assert_eq!(cursor(&state), (1, 0));
    assert_eq!(
        state.handler.buffer().visible_rows(0)[0].cells()[0].width_source(),
        WidthSource::Explicit
    );
}

#[test]
fn the_spec_example_cool_with_a_two_cell_cat() {
    let (mut state, _rx) = make_state(20, 4);
    // The protocol page's expansion of "cool-" followed by a w=2 cat.
    for letter in ["c", "o", "o", "l", "-"] {
        feed(&mut state, &osc66("w=1", letter));
    }
    feed(&mut state, &osc66("w=2", "\u{1F408}"));
    let row: String = (0..5).map(|x| text_at(&state, 0, x)).collect();
    assert_eq!(row, "cool-");
    assert_eq!(text_at(&state, 0, 5), "\u{1F408}");
    assert_eq!(block_at(&state, 0, 5), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 6), Some((1, 2)));
    assert_eq!(cursor(&state), (7, 0));
}

#[test]
fn a_fraction_with_an_explicit_width_keeps_all_the_text_in_one_cell() {
    let (mut state, _rx) = make_state(20, 4);
    // "Ha" in one cell, as in the protocol page's first example.
    feed(&mut state, &osc66("n=1:d=2:w=1", "Ha"));
    assert_eq!(text_at(&state, 0, 0), "Ha");
    assert_eq!(block_at(&state, 0, 0), Some((0, 1)));
    assert_eq!(cursor(&state), (1, 0));
    let geometry = state.handler.buffer().visible_rows(0)[0].cells()[0].multicell();
    assert_eq!(
        geometry.map(MulticellGeometry::fractional),
        Some(FractionalScale::new(1, 2))
    );
}

#[test]
fn a_fraction_without_a_width_makes_each_cell_its_own_natural_block() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("n=1:d=2", "a\u{732B}b"));
    assert_eq!(text_at(&state, 0, 0), "a");
    assert_eq!(block_at(&state, 0, 0), Some((0, 1)));
    assert_eq!(text_at(&state, 0, 1), "\u{732B}");
    assert_eq!(block_at(&state, 0, 1), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 2), Some((1, 2)));
    assert_eq!(text_at(&state, 0, 3), "b");
    assert_eq!(cursor(&state), (4, 0));
    assert_eq!(
        state.handler.buffer().visible_rows(0)[0].cells()[1].width_source(),
        WidthSource::Natural
    );
}

#[test]
fn text_with_no_width_and_no_fraction_is_ordinary_text() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=1", "abc"));
    assert_eq!(text_at(&state, 0, 0), "a");
    assert_eq!(text_at(&state, 0, 2), "c");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(cursor(&state), (3, 0));
}

#[test]
fn a_leading_zero_width_code_point_never_joins_the_cell_before_the_cursor() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "a");
    feed(&mut state, &osc66("", "\u{0301}b"));
    assert_eq!(
        text_at(&state, 0, 0),
        "a",
        "the combining mark must not attach to the earlier cell"
    );
    assert_eq!(text_at(&state, 0, 1), "b");
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn the_cpr_probe_a_width_two_block_moves_two_and_a_scale_two_block_not_at_all() {
    let (mut state, rx) = make_state(20, 4);
    feed(&mut state, "\r");
    assert_eq!(cpr(&mut state, &rx), "\x1b[1;1R");
    feed(&mut state, &osc66("w=2", " "));
    assert_eq!(cpr(&mut state, &rx), "\x1b[1;3R");
    feed(&mut state, "\r");
    feed(&mut state, &osc66("s=2:w=2", " "));
    assert_eq!(
        cpr(&mut state, &rx),
        "\x1b[1;5R",
        "a scale of 2 makes the block twice as wide: two more cells than w=2"
    );
    assert_eq!(
        block_cell_count(&state, 0),
        4,
        "the four-column block replaced the two-column one"
    );
    assert_eq!(block_cell_count(&state, 1), 4);
}

// ---------------------------------------------------------------------------
// Blocks more than one row tall
// ---------------------------------------------------------------------------

/// `(dx, dy)` of the block cell at column `x` of row `y`, if it is one.
fn offset_at(state: &TerminalState, y: usize, x: usize) -> Option<(usize, usize)> {
    state
        .handler
        .buffer()
        .visible_rows(0)
        .get(y)
        .and_then(|row| row.cells().get(x))
        .and_then(Cell::multicell)
        .map(|geometry| (usize::from(geometry.dx()), usize::from(geometry.dy())))
}

#[test]
fn a_scale_of_two_is_a_two_by_two_block_with_its_text_on_each_row() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2", "a"));
    assert_eq!(cursor(&state), (2, 0));
    for y in 0..2 {
        for x in 0..2 {
            assert_eq!(offset_at(&state, y, x), Some((x, y)), "({y}, {x})");
        }
        assert_eq!(text_at(&state, y, 0), "a", "row {y}");
        assert_eq!(text_at(&state, y, 1), " ", "row {y}");
    }
    assert_eq!(block_cell_count(&state, 2), 0);
}

#[test]
fn a_scale_of_three_makes_each_cell_of_the_text_its_own_block() {
    let (mut state, _rx) = make_state(20, 5);
    feed(&mut state, &osc66("s=3", "ab"));
    assert_eq!(cursor(&state), (6, 0));
    for y in 0..3 {
        assert_eq!(text_at(&state, y, 0), "a");
        assert_eq!(text_at(&state, y, 3), "b");
        assert_eq!(offset_at(&state, y, 5), Some((2, y)));
    }
    assert_eq!(block_cell_count(&state, 3), 0);
}

#[test]
fn a_scale_with_a_fraction_is_still_a_block_scale_rows_tall() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("n=1:d=2", "a"));
    assert_eq!(cursor(&state), (1, 0));
    assert_eq!(block_cell_count(&state, 1), 0);
    feed(&mut state, "\r\n");
    feed(&mut state, &osc66("s=2:n=1:d=2:w=1", "a"));
    assert_eq!(block_cell_count(&state, 1), 2);
    assert_eq!(block_cell_count(&state, 2), 2);
}

#[test]
fn a_word_of_wide_text_at_scale_two_is_four_columns_per_character() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2", "\u{4E2D}"));
    assert_eq!(cursor(&state), (4, 0));
    assert_eq!(offset_at(&state, 1, 3), Some((3, 1)));
}

#[test]
fn a_block_that_reaches_below_the_screen_scrolls_the_screen_up() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "1\r\n2\r\n3\x1b[4;1H");
    feed(&mut state, &osc66("s=2", "a"));
    assert_eq!(text_at(&state, 0, 0), "2", "the screen scrolled one row");
    assert_eq!(text_at(&state, 1, 0), "3");
    assert_eq!(offset_at(&state, 2, 0), Some((0, 0)));
    assert_eq!(offset_at(&state, 3, 1), Some((1, 1)));
    // The cursor row counts the row that went to the scrollback.
    assert_eq!(cursor(&state), (2, 3));
}

#[test]
fn a_block_at_the_bottom_of_a_scroll_region_scrolls_only_the_region() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, "T\x1b[2;4r\x1b[2;1H1\r\n2\r\n3");
    feed(&mut state, "\x1b[4;1H");
    feed(&mut state, &osc66("s=2", "a"));
    assert_eq!(text_at(&state, 0, 0), "T", "outside the region: unchanged");
    assert_eq!(text_at(&state, 1, 0), "2", "the region scrolled one row");
    assert_eq!(text_at(&state, 2, 0), "a");
    assert_eq!(text_at(&state, 3, 0), "a");
    assert_eq!(cursor(&state), (2, 2));
}

#[test]
fn a_block_taller_than_the_screen_is_discarded() {
    let (mut state, _rx) = make_state(20, 3);
    feed(&mut state, "x");
    feed(&mut state, &osc66("s=4", "a"));
    assert_eq!(cursor(&state), (1, 0));
    assert_eq!(block_cell_count(&state, 0), 0);
    // A block as tall as the screen is drawn.
    feed(&mut state, "\r");
    feed(&mut state, &osc66("s=3", "a"));
    assert_eq!(block_cell_count(&state, 2), 3);
}

#[test]
fn a_block_taller_than_the_scroll_region_is_discarded() {
    let (mut state, _rx) = make_state(20, 8);
    feed(&mut state, "\x1b[2;3r\x1b[2;1H");
    feed(&mut state, &osc66("s=3", "a"));
    assert_eq!(block_cell_count(&state, 1), 0);
    assert_eq!(cursor(&state), (0, 1));
}

#[test]
fn a_block_on_a_double_width_row_is_discarded_at_scale_above_one() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b#6");
    feed(&mut state, &osc66("s=2", "a"));
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(block_cell_count(&state, 1), 0);
    feed(&mut state, "\x1b[2;1H\x1b#6\x1b[1;1H");
    feed(&mut state, &osc66("s=2", "a"));
    assert_eq!(
        block_cell_count(&state, 0),
        0,
        "the row below the block is a double-width row"
    );
}

#[test]
fn text_written_at_a_lower_row_cell_moves_past_the_block() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2", "a"));
    // Row two, column one: inside the block's second row.
    feed(&mut state, "\x1b[2;1Hxy");
    assert_eq!(offset_at(&state, 1, 0), Some((0, 1)), "the block is intact");
    assert_eq!(text_at(&state, 1, 2), "x");
    assert_eq!(text_at(&state, 1, 3), "y");
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn moving_past_a_block_wraps_with_autowrap_when_the_text_runs_out_of_room() {
    let (mut state, _rx) = make_state(4, 4);
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[2;1Habc");
    assert_eq!(text_at(&state, 1, 2), "a");
    assert_eq!(text_at(&state, 1, 3), "b");
    assert_eq!(text_at(&state, 2, 0), "c");
}

#[test]
fn moving_past_a_block_overwrites_the_last_column_with_autowrap_off() {
    let (mut state, _rx) = make_state(4, 4);
    feed(&mut state, "\x1b[?7l");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[2;1Habc");
    assert_eq!(text_at(&state, 1, 2), "a");
    assert_eq!(text_at(&state, 1, 3), "c", "the last column is overwritten");
    assert_eq!(text_at(&state, 2, 0), " ");
}

#[test]
fn text_with_no_room_left_beside_a_block_goes_to_the_next_line_even_without_autowrap() {
    let (mut state, _rx) = make_state(4, 4);
    feed(&mut state, "\x1b[?7l\x1b[1;3H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[2;3Hx");
    assert_eq!(text_at(&state, 2, 0), "x");
    assert_eq!(offset_at(&state, 1, 2), Some((0, 1)), "the block is intact");
}

#[test]
fn a_block_that_would_cover_a_lower_row_cell_is_drawn_after_the_block() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[2;1H");
    feed(&mut state, &osc66("s=2", "b"));
    assert_eq!(offset_at(&state, 0, 0), Some((0, 0)), "the old block stays");
    assert_eq!(text_at(&state, 1, 2), "b");
    assert_eq!(offset_at(&state, 2, 3), Some((1, 1)));
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn a_mark_after_a_block_joins_the_text_of_every_row() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2", "e"));
    feed(&mut state, "\u{0301}");
    assert_eq!(text_at(&state, 0, 0), "e\u{0301}");
    assert_eq!(text_at(&state, 1, 0), "e\u{0301}");
    assert_eq!(
        block_at(&state, 0, 0),
        Some((0, 2)),
        "the block keeps its size"
    );
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn a_mark_after_an_explicit_block_joins_the_text_and_does_not_widen_it() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2:w=1", "\u{2764}"));
    feed(&mut state, "\u{FE0F}");
    assert_eq!(text_at(&state, 0, 0), "\u{2764}\u{FE0F}");
    assert_eq!(text_at(&state, 1, 0), "\u{2764}\u{FE0F}");
    assert_eq!(cursor(&state), (2, 0));
    assert_eq!(block_cell_count(&state, 0), 2);
}

#[test]
fn a_mark_joins_a_block_whose_text_is_past_the_per_cell_cap() {
    // 300 bytes is over the 256 a segmented cell holds, under the 4096 a block
    // holds.
    let base = "x".repeat(300);
    for metadata in ["w=1", "s=2:w=1"] {
        let (mut state, _rx) = make_state(20, 4);
        feed(&mut state, &osc66(metadata, &base));
        feed(&mut state, "\u{0301}");
        assert_eq!(
            text_at(&state, 0, 0),
            format!("{base}\u{0301}"),
            "{metadata}"
        );
    }
}

#[test]
fn a_mark_joins_a_block_up_to_the_text_cap_and_no_further() {
    // 4094 bytes plus a two-byte mark is exactly 4096.
    let (mut state, _rx) = make_state(20, 4);
    let at_cap = "x".repeat(4094);
    feed(&mut state, &osc66("w=1", &at_cap));
    feed(&mut state, "\u{0301}");
    assert_eq!(text_at(&state, 0, 0), format!("{at_cap}\u{0301}"));

    // 4095 bytes plus the mark would be 4097: the mark is dropped and the
    // block is kept as it was.
    let (mut state, _rx) = make_state(20, 4);
    let near = "x".repeat(4095);
    feed(&mut state, &osc66("w=1", &near));
    feed(&mut state, "\u{0301}");
    assert_eq!(text_at(&state, 0, 0), near);
    assert_eq!(block_at(&state, 0, 0), Some((0, 1)));
    assert_eq!(cursor(&state), (1, 0));
}

#[test]
fn a_mark_that_lands_on_a_lower_row_of_a_block_is_discarded() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2", "e"));
    feed(&mut state, "\x1b[2;3H\u{0301}");
    assert_eq!(text_at(&state, 0, 0), "e");
    assert_eq!(text_at(&state, 1, 0), "e");
}

#[test]
fn variation_selector_fifteen_halves_a_natural_block_on_every_row() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2", "\u{1F600}"));
    assert_eq!(cursor(&state), (4, 0));
    feed(&mut state, "\u{FE0E}");
    assert_eq!(cursor(&state), (2, 0));
    for y in 0..2 {
        assert_eq!(block_at(&state, y, 0), Some((0, 2)), "row {y}");
        assert_eq!(block_at(&state, y, 1), Some((1, 2)), "row {y}");
        assert_eq!(block_at(&state, y, 2), None, "row {y}");
        assert_eq!(block_at(&state, y, 3), None, "row {y}");
        assert_eq!(offset_at(&state, y, 1), Some((1, y)));
    }
}

#[test]
fn rep_after_a_tall_block_repeats_the_earlier_character() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "x");
    feed(&mut state, &osc66("s=2", "y"));
    feed(&mut state, "\u{0301}");
    feed(&mut state, "\x1b[2b");
    assert_eq!(text_at(&state, 0, 3), "x");
    assert_eq!(text_at(&state, 0, 4), "x");
}

#[test]
fn ordinary_text_over_a_tall_blocks_top_left_cell_erases_it_on_every_row() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[44m");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[41m\x1b[1;1Hz");
    assert_eq!(text_at(&state, 0, 0), "z");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(block_cell_count(&state, 1), 0);
    assert_eq!(text_at(&state, 1, 0), " ");
    assert_eq!(
        background_at(&state, 1, 1),
        background_at(&state, 0, 0),
        "the lower row is erased with the current background"
    );
}

#[test]
fn ordinary_text_over_another_top_row_cell_turns_a_tall_block_into_spaces() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[44m");
    feed(&mut state, &osc66("s=2", "a"));
    let blue = background_at(&state, 1, 1);
    feed(&mut state, "\x1b[0m\x1b[1;2Hz");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(block_cell_count(&state, 1), 0);
    assert_eq!(text_at(&state, 0, 0), " ");
    assert_eq!(text_at(&state, 1, 0), " ");
    assert_eq!(text_at(&state, 0, 1), "z");
    assert_eq!(background_at(&state, 1, 1), blue, "each cell keeps its tag");
    assert_eq!(background_at(&state, 1, 0), blue);
}

#[test]
fn a_block_over_a_tall_block_takes_it_apart_on_every_row() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[1;2H");
    feed(&mut state, &osc66("w=1", "b"));
    assert_eq!(block_cell_count(&state, 1), 0, "the lower row is blanked");
    assert_eq!(block_cell_count(&state, 0), 1);
    assert_eq!(text_at(&state, 0, 1), "b");
}

#[test]
fn insert_mode_opens_the_columns_of_every_row_of_a_tall_block() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "abcdef\r\nabcdef\x1b[1;1H\x1b[4h");
    feed(&mut state, &osc66("s=2", "Z"));
    for y in 0..2 {
        assert_eq!(offset_at(&state, y, 0), Some((0, y)));
        assert_eq!(offset_at(&state, y, 1), Some((1, y)));
        let rest: String = (2..8).map(|x| text_at(&state, y, x)).collect();
        assert_eq!(rest, "abcdef", "row {y}");
    }
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn insert_mode_erases_a_tall_block_on_every_row_when_the_shift_meets_it() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, "\x1b[1;5H");
    feed(&mut state, &osc66("s=2", "B"));
    feed(&mut state, "\x1b[4h\x1b[1;1H");
    feed(&mut state, &osc66("w=1", "N"));
    assert_eq!(block_at(&state, 0, 0), Some((0, 1)));
    assert_eq!(block_cell_count(&state, 0), 1, "only the new block is left");
    assert_eq!(
        block_cell_count(&state, 1),
        0,
        "the lower row is erased too"
    );
}

#[test]
fn a_wall_of_tall_blocks_ends() {
    let (mut state, _rx) = make_state(12, 6);
    for _ in 0..8 {
        feed(&mut state, &osc66("s=2", "a"));
    }
    feed(&mut state, "\x1b[1;1H");
    for _ in 0..60 {
        feed(&mut state, &osc66("s=2:w=3", "x"));
        feed(&mut state, &osc66("s=3", "yz"));
        feed(&mut state, "text");
    }
    let (x, y) = cursor(&state);
    assert!(x <= 12, "cursor stays on the line: ({x}, {y})");
}

// ---------------------------------------------------------------------------
// Wrapping (the protocol's TS11 to TS13)
// ---------------------------------------------------------------------------

#[test]
fn a_block_that_does_not_fit_wraps_to_the_next_line() {
    let (mut state, _rx) = make_state(6, 4);
    feed(&mut state, "abcd");
    feed(&mut state, &osc66("w=3", "Z"));
    assert_eq!(block_at(&state, 0, 4), None);
    assert_eq!(block_at(&state, 1, 0), Some((0, 3)));
    assert_eq!(text_at(&state, 1, 0), "Z");
    assert_eq!(cursor(&state), (3, 1));
    let row = &state.handler.buffer().visible_rows(0)[1];
    assert_eq!(
        row.origin,
        RowOrigin::SoftWrap,
        "the wrap is a soft wrap, as for ordinary text"
    );
}

#[test]
fn without_autowrap_a_block_backs_up_so_it_ends_at_the_right_margin() {
    let (mut state, _rx) = make_state(6, 4);
    feed(&mut state, "\x1b[?7l");
    feed(&mut state, "abcd");
    feed(&mut state, &osc66("w=3", "Z"));
    assert_eq!(text_at(&state, 0, 2), "c");
    assert_eq!(block_at(&state, 0, 2), None);
    assert_eq!(block_at(&state, 0, 3), Some((0, 3)));
    assert_eq!(block_at(&state, 0, 5), Some((2, 3)));
    assert_eq!(cursor(&state), (6, 0));
    assert_eq!(block_cell_count(&state, 1), 0, "nothing wrapped");
}

#[test]
fn a_block_wider_than_the_line_is_discarded() {
    let (mut state, _rx) = make_state(5, 4);
    feed(&mut state, "ab");
    feed(&mut state, &osc66("w=7", "Z"));
    assert_eq!(cursor(&state), (2, 0));
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(block_cell_count(&state, 1), 0);
}

#[test]
fn a_block_that_ends_at_the_right_edge_leaves_the_cursor_pending_wrap() {
    let (mut state, _rx) = make_state(6, 4);
    feed(&mut state, &osc66("w=6", "Z"));
    assert_eq!(cursor(&state), (6, 0));
    feed(&mut state, "q");
    assert_eq!(text_at(&state, 1, 0), "q", "the next character wraps");
    assert_eq!(cursor(&state), (1, 1));
}

#[test]
fn left_and_right_margins_are_the_line_for_the_fit() {
    let (mut state, _rx) = make_state(20, 4);
    // DECLRMM on, margins at columns 6 to 10 (one-based), cursor at column 7.
    feed(&mut state, "\x1b[?69h\x1b[6;10s\x1b[1;7H");
    feed(&mut state, &osc66("w=5", "Z"));
    assert_eq!(
        block_at(&state, 1, 5),
        Some((0, 5)),
        "wrapped to the left margin"
    );
    assert_eq!(cursor(&state), (10, 1));
    // A block wider than the margin span is discarded.
    feed(&mut state, "\x1b[1;6H");
    feed(&mut state, &osc66("w=6", "Y"));
    assert_eq!(cursor(&state), (5, 0));
    assert_eq!(block_cell_count(&state, 0), 0);
}

// ---------------------------------------------------------------------------
// Overwrite rules 2 and 3
// ---------------------------------------------------------------------------

#[test]
fn ordinary_text_over_the_top_left_cell_erases_the_whole_block() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("w=3", "Z"));
    feed(&mut state, "\rz");
    assert_eq!(text_at(&state, 0, 0), "z");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(text_at(&state, 0, 1), " ");
    assert_eq!(text_at(&state, 0, 2), " ");
}

#[test]
fn ordinary_text_over_another_cell_replaces_the_block_with_spaces() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("w=3", "Z"));
    feed(&mut state, "\x1b[2Gz");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(text_at(&state, 0, 0), " ", "the block's text is gone");
    assert_eq!(text_at(&state, 0, 1), "z");
    assert_eq!(text_at(&state, 0, 2), " ");
}

#[test]
fn a_block_over_the_middle_of_a_block_replaces_the_old_block_with_spaces() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("w=3", "A"));
    feed(&mut state, "\x1b[3G");
    feed(&mut state, &osc66("w=2", "B"));
    assert_eq!(block_at(&state, 0, 0), None);
    assert_eq!(block_at(&state, 0, 1), None);
    assert_eq!(text_at(&state, 0, 0), " ");
    assert_eq!(block_at(&state, 0, 2), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 3), Some((1, 2)));
    assert_eq!(text_at(&state, 0, 2), "B");
}

#[test]
fn a_block_over_the_top_left_cell_erases_the_old_block() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("w=3", "A"));
    feed(&mut state, "\r");
    feed(&mut state, &osc66("w=1", "B"));
    assert_eq!(block_at(&state, 0, 0), Some((0, 1)));
    assert_eq!(text_at(&state, 0, 0), "B");
    assert_eq!(block_cell_count(&state, 0), 1);
    assert_eq!(text_at(&state, 0, 1), " ");
    assert_eq!(text_at(&state, 0, 2), " ");
}

#[test]
fn rule_two_blanks_take_the_erase_background_and_rule_three_blanks_keep_their_own() {
    let (mut state, _rx) = make_state(20, 4);
    // Rule 3: the block was drawn on a red background; writing its middle cell
    // under a blue background leaves the red on the other cells.
    feed(&mut state, "\x1b[41m");
    feed(&mut state, &osc66("w=3", "A"));
    feed(&mut state, "\x1b[44m\x1b[2Gz");
    let red = background_at(&state, 0, 0);
    let blue = background_at(&state, 0, 1);
    assert!(red.is_some() && blue.is_some());
    assert_ne!(red, blue);
    assert_eq!(background_at(&state, 0, 2), red);

    // Rule 2: writing the top-left cell erases the block, and the erased cells
    // take the current (blue) background, not the block's red.
    feed(&mut state, "\x1b[2;1H\x1b[41m");
    feed(&mut state, &osc66("w=3", "A"));
    feed(&mut state, "\x1b[44m\x1b[2;1Hz");
    assert_eq!(background_at(&state, 1, 1), blue);
    assert_eq!(background_at(&state, 1, 2), blue);
    assert_eq!(block_cell_count(&state, 1), 0);
}

#[test]
fn ordinary_text_leaves_a_block_it_does_not_touch_alone() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("w=2", "A"));
    feed(&mut state, "\x1b[4Gz");
    assert_eq!(block_at(&state, 0, 0), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 1), Some((1, 2)));
    assert_eq!(text_at(&state, 0, 3), "z");
}

#[test]
fn no_auto_wrap_overwrite_of_the_last_columns_applies_the_rules() {
    let (mut state, _rx) = make_state(6, 4);
    feed(&mut state, &osc66("w=3", "A"));
    feed(&mut state, "\x1b[4G");
    feed(&mut state, &osc66("w=3", "B"));
    feed(&mut state, "\x1b[?7l");
    // Ordinary text past the margin lands in the last column, inside block B.
    feed(&mut state, "\x1b[6Gxyz");
    assert_eq!(block_cell_count(&state, 0), 3, "block A remains");
    assert_eq!(text_at(&state, 0, 5), "z");
    assert_eq!(block_at(&state, 0, 3), None);
    assert_eq!(block_at(&state, 0, 4), None);
}

// ---------------------------------------------------------------------------
// Width effects, REP and IRM
// ---------------------------------------------------------------------------

#[test]
fn variation_selectors_and_sara_am_join_an_explicit_width_block_without_widening_it() {
    // VS16 on a text-default emoji, then SARA AM on a Thai base.
    for (text, mark) in [("\u{2764}", "\u{FE0F}"), ("\u{0E01}", "\u{0E33}")] {
        let (mut state, _rx) = make_state(20, 4);
        feed(&mut state, &osc66("w=1", text));
        feed(&mut state, mark);
        assert_eq!(
            text_at(&state, 0, 0),
            format!("{text}{mark}"),
            "the mark joins the block's text"
        );
        assert_eq!(block_at(&state, 0, 0), Some((0, 1)), "and so is its width");
        assert_eq!(block_at(&state, 0, 1), None);
        assert_eq!(block_cell_count(&state, 0), 1);
    }
    // VS15 on an explicit width-two emoji block joins its text; the block
    // keeps both columns.
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("w=2", "\u{1F600}"));
    feed(&mut state, "\u{FE0E}");
    assert_eq!(text_at(&state, 0, 0), "\u{1F600}\u{FE0E}");
    assert_eq!(block_at(&state, 0, 1), Some((1, 2)));
    assert_eq!(block_cell_count(&state, 0), 2);
}

#[test]
fn rep_after_a_sized_sequence_repeats_the_earlier_character() {
    for (metadata, text) in [("w=1", "y"), ("n=1:d=2", "y"), ("s=1", "y")] {
        let (mut state, _rx) = make_state(20, 4);
        feed(&mut state, "x");
        feed(&mut state, &osc66(metadata, text));
        feed(&mut state, "\x1b[3b");
        assert_eq!(text_at(&state, 0, 0), "x", "{metadata}");
        assert_eq!(text_at(&state, 0, 1), "y", "{metadata}");
        let repeated: String = (2..5).map(|x| text_at(&state, 0, x)).collect();
        assert_eq!(repeated, "xxx", "{metadata}: REP repeats the ordinary x");
    }
}

#[test]
fn insert_mode_opens_the_block_columns_first() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "abcdef\r\x1b[4h");
    feed(&mut state, &osc66("w=2", "Z"));
    assert_eq!(block_at(&state, 0, 0), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 1), Some((1, 2)));
    let rest: String = (2..8).map(|x| text_at(&state, 0, x)).collect();
    assert_eq!(rest, "abcdef");
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn insert_mode_erases_a_block_the_insertion_splits() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "abcd");
    feed(&mut state, &osc66("w=3", "B"));
    // The cursor is in the middle of the block (its second cell).
    feed(&mut state, "\x1b[4h\x1b[1;6H");
    feed(&mut state, &osc66("w=1", "N"));
    assert_eq!(
        block_cell_count(&state, 0),
        1,
        "only the new one-cell block remains: the torn block is erased"
    );
    assert_eq!(text_at(&state, 0, 5), "N");
    assert_eq!(text_at(&state, 0, 4), " ");
    assert_eq!(text_at(&state, 0, 6), " ");
}

#[test]
fn insert_mode_keeps_a_block_that_is_shifted_whole() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "ab");
    feed(&mut state, &osc66("w=2", "B"));
    feed(&mut state, "\x1b[4h\x1b[1;1H");
    feed(&mut state, &osc66("w=1", "N"));
    assert_eq!(block_at(&state, 0, 0), Some((0, 1)));
    assert_eq!(block_at(&state, 0, 3), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 4), Some((1, 2)));
    assert_eq!(text_at(&state, 0, 3), "B");
}

#[test]
fn erasing_cells_before_a_trailing_block_does_not_trim_the_block() {
    let (mut state, _rx) = make_state(20, 4);
    // A block whose text is a space ends the row; its cells all look blank.
    feed(&mut state, "\x1b[4G");
    feed(&mut state, &osc66("w=2", " "));
    feed(&mut state, "\x1b[1G\x1b[1X");
    assert_eq!(block_at(&state, 0, 3), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 4), Some((1, 2)));
}
