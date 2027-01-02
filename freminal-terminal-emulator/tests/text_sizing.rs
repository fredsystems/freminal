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
use freminal_buffer::buffer::WrapState;
use freminal_buffer::cell::Cell;
use freminal_buffer::row::RowOrigin;
use freminal_common::buffer_states::cell_width::WidthSource;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::text_sizing::{FractionalScale, MulticellGeometry};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::interface::TerminalEmulator;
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
fn a_leading_mark_never_joins_the_block_before_the_cursor() {
    // Overwrite rule 1 of the spec would add the mark to the block; kitty
    // splits the escape's text with no previous cell and drops it, and
    // freminal follows kitty.
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, &osc66("s=2", "e"));
    feed(&mut state, &osc66("", "\u{0301}b"));
    assert_eq!(text_at(&state, 0, 0), "e", "the block's text is unchanged");
    assert_eq!(text_at(&state, 1, 0), "e");
    assert_eq!(text_at(&state, 0, 2), "b");
    assert_eq!(cursor(&state), (3, 0));
}

#[test]
fn the_spec_cpr_probe_reports_columns_one_three_and_five() {
    // The protocol page's detection sequence: a terminal that supports the
    // protocol advances two columns for `w=2` and two more for `s=2` (a
    // one-column block at scale 2).
    let (mut state, rx) = make_state(20, 4);
    feed(&mut state, "\r");
    assert_eq!(cpr(&mut state, &rx), "\x1b[1;1R");
    feed(&mut state, &osc66("w=2", " "));
    assert_eq!(cpr(&mut state, &rx), "\x1b[1;3R", "w=2 moves two columns");
    feed(&mut state, &osc66("s=2", " "));
    assert_eq!(
        cpr(&mut state, &rx),
        "\x1b[1;5R",
        "s=2 moves two more columns; a terminal that ignores s moves one"
    );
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

/// A cell as its text and packed block geometry.
type ScreenCell = (String, Option<u32>);

/// Every visible row of cells, and the cursor.
type Screen = (Vec<Vec<ScreenCell>>, (usize, usize));

/// Every visible cell as its text and block geometry, with the cursor, so two
/// screens can be compared whole.
fn screen(state: &TerminalState) -> Screen {
    let buffer = state.handler.buffer();
    let rows = buffer
        .visible_rows(0)
        .iter()
        .map(|row| {
            let mut cells: Vec<ScreenCell> = row
                .cells()
                .iter()
                .map(|cell| {
                    (
                        cell.into_utf8(buffer.clusters()),
                        cell.multicell().map(MulticellGeometry::to_bits),
                    )
                })
                .collect();
            // A row that was padded with blanks and one that was not look the
            // same on screen.
            while cells
                .last()
                .is_some_and(|cell| *cell == (" ".to_string(), None))
            {
                cells.pop();
            }
            cells
        })
        .collect();
    (rows, cursor(state))
}

/// How a base and its selector reach the terminal.
#[derive(Debug, Clone, Copy)]
enum Writes {
    /// The selector is inside the OSC 66 text.
    One,
    /// The selector arrives as ordinary text after the sequence.
    Two,
}

/// Draw `base` as an OSC 66 sequence with `metadata`, then `selector`, in one
/// write or in two, on a terminal set up by `setup`.
fn base_and_selector(
    (cols, rows): (usize, usize),
    setup: &str,
    (metadata, base, selector): (&str, &str, &str),
    writes: Writes,
) -> TerminalState {
    let (mut state, _rx) = make_state(cols, rows);
    feed(&mut state, setup);
    match writes {
        Writes::Two => {
            feed(&mut state, &osc66(metadata, base));
            feed(&mut state, selector);
        }
        Writes::One => {
            feed(&mut state, &osc66(metadata, &format!("{base}{selector}")));
        }
    }
    state
}

#[test]
fn a_width_effect_gives_the_same_cells_in_one_write_or_two() {
    // A fraction with no explicit width makes natural-width blocks of scale 1,
    // which a variation selector 16 or SARA AM widens however the application
    // splits its writes: in the middle of a line, in the last column with
    // autowrap on, and in the last column with autowrap off.
    let selectors = [
        ("\u{2764}", "\u{FE0F}"),
        ("\u{0E01}", "\u{0E33}"),
        ("\u{2764}", "\u{FE0E}"),
    ];
    for (base, selector) in selectors {
        for (setup, size) in [
            ("", (10, 3)),
            ("\x1b[1;4H", (4, 3)),
            ("\x1b[?7l\x1b[1;4H", (4, 3)),
        ] {
            for metadata in ["n=1:d=2", "n=1:d=2:v=1", "s=1:n=1:d=2"] {
                let case = (metadata, base, selector);
                let whole = base_and_selector(size, setup, case, Writes::One);
                let split = base_and_selector(size, setup, case, Writes::Two);
                assert_eq!(
                    screen(&whole),
                    screen(&split),
                    "{metadata} {base:?} {selector:?} setup {setup:?}"
                );
            }
        }
    }
}

#[test]
fn a_later_variation_selector_widens_a_fractional_block_to_two_columns() {
    let (mut state, _rx) = make_state(10, 3);
    feed(&mut state, &osc66("n=1:d=2", "\u{2764}"));
    assert_eq!(block_at(&state, 0, 0), Some((0, 1)));
    feed(&mut state, "\u{FE0F}");
    assert_eq!(text_at(&state, 0, 0), "\u{2764}\u{FE0F}");
    assert_eq!(block_at(&state, 0, 0), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 1), Some((1, 2)));
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn a_later_sara_am_widens_a_fractional_block_to_two_columns() {
    let (mut state, _rx) = make_state(10, 3);
    feed(&mut state, &osc66("n=1:d=2", "\u{0E01}"));
    feed(&mut state, "\u{0E33}");
    assert_eq!(text_at(&state, 0, 0), "\u{0E01}\u{0E33}");
    assert_eq!(block_at(&state, 0, 0), Some((0, 2)));
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn a_later_widening_selector_overwrites_the_cell_after_the_block() {
    let (mut state, _rx) = make_state(10, 3);
    feed(&mut state, &osc66("n=1:d=2", "\u{2764}"));
    feed(&mut state, "z\x1b[1;2H\u{FE0F}");
    assert_eq!(text_at(&state, 0, 1), " ", "z is overwritten");
    assert_eq!(block_at(&state, 0, 1), Some((1, 2)));
    assert_eq!(cursor(&state), (2, 0));
}

#[test]
fn a_widening_selector_never_widens_an_explicit_width_or_scaled_block_in_either_write() {
    for metadata in ["w=1", "s=2", "s=2:n=1:d=3", "s=2:w=1"] {
        for writes in [Writes::One, Writes::Two] {
            let state = base_and_selector((10, 4), "", (metadata, "\u{2764}", "\u{FE0F}"), writes);
            let columns = block_at(&state, 0, 0).map(|(_, columns)| columns);
            let expected = if metadata.starts_with("s=2") { 2 } else { 1 };
            assert_eq!(columns, Some(expected), "{metadata} {writes:?}");
        }
    }
}

#[test]
fn a_scaled_heart_with_vs16_is_as_wide_as_its_scale_and_a_wide_emoji_twice_that() {
    // A variation selector 16 widens only a single, unscaled cell, so at
    // `s=2` the heart stays one cell wide (a 2 x 2 block) while an emoji that
    // is wide on its own is 4 x 2. An explicit width is the program's choice
    // of block, whatever the text.
    for (metadata, text, columns) in [
        ("s=2", "\u{1F680}", 4),
        ("s=2", "\u{2764}\u{FE0F}", 2),
        ("s=2:w=1", "\u{2764}\u{FE0F}", 2),
        ("s=2:w=2", "\u{2764}\u{FE0F}", 4),
        ("n=1:d=2", "\u{2764}\u{FE0F}", 2),
    ] {
        let (mut state, _rx) = make_state(20, 4);
        feed(&mut state, &osc66(metadata, text));
        assert_eq!(
            block_at(&state, 0, 0),
            Some((0, columns)),
            "{metadata} {text:?}"
        );
        assert_eq!(cursor(&state), (columns, 0), "{metadata} {text:?}");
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
// Wrapping (a block that does not fit the line)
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
    assert_eq!(cursor(&state), (5, 0));
    assert_eq!(state.handler.buffer().wrap_state(), WrapState::Pending);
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
    assert_eq!(cursor(&state), (5, 0));
    feed(&mut state, "q");
    assert_eq!(text_at(&state, 1, 0), "q", "the next character wraps");
    assert_eq!(cursor(&state), (1, 1));
}

// ---------------------------------------------------------------------------
// Text written at the last column over a block's lower row
// ---------------------------------------------------------------------------

/// A 4 by 4 terminal with an `s=2` block at columns 2 and 3 (it ends at the
/// right margin) and the cursor on the block's lower row in the pending-wrap
/// state, with autowrap as `autowrap` says.
fn pending_wrap_on_a_lower_row(autowrap: &str) -> (TerminalState, Receiver<PtyWrite>) {
    let (mut state, rx) = make_state(4, 4);
    // Fill the last column of row 2, save the pending-wrap cursor there, draw
    // the block over it and restore the cursor.
    feed(&mut state, "\x1b[2;4Hx\x1b7\x1b[1;3H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b8");
    assert_eq!(cursor(&state), (3, 1), "pending wrap on the lower row");
    feed(&mut state, autowrap);
    (state, rx)
}

#[test]
fn text_in_the_pending_wrap_state_on_a_lower_row_moves_past_the_block_whatever_autowrap_says() {
    for autowrap in ["\x1b[?7h", "\x1b[?7l"] {
        let (mut state, _rx) = pending_wrap_on_a_lower_row(autowrap);
        feed(&mut state, "x");
        for y in 0..2 {
            assert_eq!(
                offset_at(&state, y, 2),
                Some((0, y)),
                "{autowrap:?} row {y}"
            );
            assert_eq!(
                offset_at(&state, y, 3),
                Some((1, y)),
                "{autowrap:?} row {y}"
            );
        }
        assert_eq!(text_at(&state, 0, 2), "a", "{autowrap:?}: the block text");
        assert_eq!(text_at(&state, 1, 2), "a", "{autowrap:?}: the block text");
        assert_eq!(text_at(&state, 2, 0), "x", "{autowrap:?}: moved past");
        assert_eq!(cursor(&state), (1, 2), "{autowrap:?}");
    }
}

#[test]
fn a_wide_character_with_no_room_beside_a_block_goes_past_it_whatever_autowrap_says() {
    for autowrap in ["\x1b[?7h", "\x1b[?7l"] {
        let (mut state, _rx) = make_state(4, 4);
        feed(&mut state, autowrap);
        // A block at columns 1 and 2; column 3 is free on its rows.
        feed(&mut state, "\x1b[1;2H");
        feed(&mut state, &osc66("s=2", "a"));
        // A wide character at column 3 of the block's lower row has no room
        // beside the block, and drawing it over the last two columns would
        // cover the block's lower row.
        feed(&mut state, "\x1b[2;4H\u{3042}");
        for y in 0..2 {
            for x in 1..3 {
                assert_eq!(
                    offset_at(&state, y, x),
                    Some((x - 1, y)),
                    "{autowrap:?} ({y}, {x}) is intact"
                );
            }
        }
        assert_eq!(text_at(&state, 0, 1), "a", "{autowrap:?}");
        assert_eq!(text_at(&state, 1, 1), "a", "{autowrap:?}");
        assert_eq!(text_at(&state, 2, 0), "\u{3042}", "{autowrap:?}: wrapped");
        assert_eq!(cursor(&state), (2, 2), "{autowrap:?}");
    }
}

#[test]
fn a_wide_character_that_wraps_onto_a_blocks_lower_row_is_drawn_after_the_block() {
    let (mut state, _rx) = make_state(4, 5);
    // A 3 by 3 block at columns 0 to 2; column 3 is free on its rows.
    feed(&mut state, &osc66("s=3", "a"));
    // A wide character at column 3 has no room there; the wrap lands on the
    // block's second row, past which there is no room either, so it goes on to
    // the first row below the block.
    feed(&mut state, "\x1b[1;4H\u{3042}");
    for y in 0..3 {
        for x in 0..3 {
            assert_eq!(offset_at(&state, y, x), Some((x, y)), "({y}, {x}) intact");
        }
    }
    assert_eq!(text_at(&state, 3, 0), "\u{3042}", "{:?}", screen(&state));
    assert_eq!(cursor(&state), (2, 3));
}

#[test]
fn wide_text_beside_a_block_on_a_row_that_cannot_scroll_ends_without_looping() {
    // The cursor is below the bottom margin on the last screen row, where a
    // wrap lands on the same row: with a block's lower row in the way and no
    // room beside it, every wrap comes back to the same place. The text must
    // end, with the block intact and no glyph drawn over it.
    let (mut state, _rx) = make_state(4, 5);
    feed(&mut state, "\x1b[4;2H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[1;2r\x1b[5;4H");
    feed(&mut state, &"\u{3042}".repeat(2000));
    for y in 3..5 {
        for x in 1..3 {
            assert_eq!(
                offset_at(&state, y, x),
                Some((x - 1, y - 3)),
                "({y}, {x}) intact"
            );
        }
    }
    // The terminal still works afterwards.
    feed(&mut state, "\x1b[1;1Hz");
    assert_eq!(text_at(&state, 0, 0), "z");
}

#[test]
fn a_block_that_wraps_from_right_of_the_right_margin_lands_on_the_left_margin() {
    // xterm: a cursor moved right of the right margin has no right margin until
    // the text wraps, and a wrap returns to the left margin.
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[?69h\x1b[4;5s\x1b[1;20H");
    feed(&mut state, &osc66("w=2", "a"));
    assert_eq!(text_at(&state, 1, 3), "a");
    assert_eq!(block_at(&state, 1, 3), Some((0, 2)));
    assert_eq!(block_at(&state, 0, 18), None);
}

#[test]
fn a_block_right_of_the_right_margin_that_fits_stays_on_the_line() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[?69h\x1b[4;5s\x1b[1;10H");
    feed(&mut state, &osc66("w=2", "a"));
    assert_eq!(block_at(&state, 0, 9), Some((0, 2)));
    assert_eq!(cursor(&state), (11, 0));
}

#[test]
fn a_block_moved_past_one_that_ends_right_of_the_margin_keeps_the_margin_line() {
    // The line is fixed where the block started, as it is for text: moving past
    // a block that ends right of the right margin does not turn the margin line
    // into the whole screen, so the block wraps to the left margin.
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, "\x1b[1;8H");
    feed(&mut state, &osc66("s=2", "a"));
    // The new block starts on the old block's second row, so it is moved past
    // the old block rather than replacing it.
    feed(&mut state, "\x1b[?69h\x1b[4;8s\x1b[2;7H");
    feed(&mut state, &osc66("s=2", "b"));
    assert_eq!(text_at(&state, 1, 9), " ", "not placed right of the margin");
    assert_eq!(text_at(&state, 2, 3), "b");
    assert_eq!(block_at(&state, 2, 3), Some((0, 2)));
}

// A cursor addressed to the column after the right margin is an ordinary
// column right of the margin, not a pending wrap: xterm (`cur_col > rmargin`)
// prints in it, and its line runs to the screen edge.

#[test]
fn text_written_in_the_column_after_the_right_margin_is_drawn_there() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[?69h\x1b[4;5s\x1b[1;6Ha");
    assert_eq!(text_at(&state, 0, 5), "a", "printed in that column");
    assert_eq!(text_at(&state, 1, 3), " ", "nothing wrapped");
    assert_eq!(cursor(&state), (6, 0));
}

#[test]
fn a_block_written_in_the_column_after_the_right_margin_is_drawn_there() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[?69h\x1b[4;5s\x1b[1;6H");
    feed(&mut state, &osc66("w=1", "a"));
    assert_eq!(block_at(&state, 0, 5), Some((0, 1)), "drawn in that column");
    assert_eq!(block_at(&state, 1, 3), None, "nothing wrapped");
    assert_eq!(cursor(&state), (6, 0));
}

#[test]
fn a_block_left_of_the_left_margin_is_held_to_the_margin_span() {
    // Margins at columns 3 and 4: the right margin applies from column 0, so a
    // block three columns wide is wider than the line and is dropped, where one
    // that fits the span is drawn.
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[?69h\x1b[4;5s\x1b[1;1H");
    feed(&mut state, &osc66("w=3", "a"));
    assert_eq!(block_cell_count(&state, 0), 0, "wider than the margin span");
    feed(&mut state, &osc66("w=2", "b"));
    assert_eq!(block_at(&state, 0, 0), Some((0, 2)));
}

/// A terminal `cols` wide with a scale-2 block at row 0, column 1, and a
/// narrow heart at column 0 whose variation selector has not arrived.
fn heart_beside_a_tall_block(cols: usize, setup: &str) -> TerminalState {
    let (mut state, _rx) = make_state(cols, 6);
    feed(&mut state, setup);
    feed(&mut state, "\x1b[1;2H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[1;1H\u{2764}");
    state
}

#[test]
fn widening_a_cell_over_a_tall_block_erases_the_block_on_every_row() {
    let mut state = heart_beside_a_tall_block(20, "");
    assert_eq!(
        block_cell_count(&state, 1),
        2,
        "setup: the block's lower row"
    );
    feed(&mut state, "\u{FE0F}");
    assert_eq!(block_at(&state, 0, 0), None);
    assert_eq!(text_at(&state, 0, 0), "\u{2764}\u{FE0F}");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(block_cell_count(&state, 1), 0, "no orphaned lower row");
    assert_eq!(text_at(&state, 1, 1), " ");
}

#[test]
fn widening_a_cell_that_wraps_erases_the_block_on_the_row_it_lands_on() {
    // The heart is in the last column, so the widened cell moves to the next
    // row, over a block whose top row is there.
    let (mut state, _rx) = make_state(10, 6);
    feed(&mut state, "\x1b[2;2H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[1;10H\u{2764}");
    feed(&mut state, "\u{FE0F}");
    assert_eq!(text_at(&state, 1, 0), "\u{2764}\u{FE0F}", "landed on row 1");
    assert_eq!(block_cell_count(&state, 1), 0);
    assert_eq!(block_cell_count(&state, 2), 0, "no orphaned lower row");
}

#[test]
fn widening_a_cell_over_the_last_two_columns_erases_the_block_there() {
    // With autowrap off the widened cell is drawn over the last two columns,
    // over a block that starts in the second to last.
    let (mut state, _rx) = make_state(10, 6);
    feed(&mut state, "\x1b[?7l\x1b[1;8H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[1;10H\u{2764}");
    feed(&mut state, "\u{FE0F}");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(block_cell_count(&state, 1), 0, "no orphaned lower row");
}

#[test]
fn a_tall_block_outside_the_region_is_refused_over_a_double_width_row() {
    // Rows 0 and 1 are the scroll region and the cursor is below it, so the
    // block cannot scroll and is moved up to rows 4 and 5: onto row 4, which is
    // double width.
    let (mut state, _rx) = make_state(10, 6);
    feed(&mut state, "\x1b[1;2r\x1b[5;1H\x1b#6\x1b[6;1H");
    feed(&mut state, &osc66("s=2", "a"));
    for y in 0..6 {
        assert_eq!(block_cell_count(&state, y), 0, "row {y}");
    }
    assert_eq!(
        text_at(&state, 4, 0),
        " ",
        "the double width row is untouched"
    );
    assert_eq!(cursor(&state), (0, 5));
}

#[test]
fn a_tall_block_outside_the_region_is_moved_up_over_normal_rows() {
    let (mut state, _rx) = make_state(10, 6);
    feed(&mut state, "\x1b[1;2r\x1b[6;1H");
    feed(&mut state, &osc66("s=2", "a"));
    assert_eq!(block_at(&state, 4, 0), Some((0, 2)));
    assert_eq!(block_at(&state, 5, 0), Some((0, 2)));
}

#[test]
fn a_run_of_blocks_that_cannot_be_placed_beside_a_wall_ends_with_the_wall_intact() {
    // The cursor is below the scroll region on the last rows, which are a wall
    // of three by three blocks. Nothing can scroll, and a two by two block
    // moved up to the last two rows meets the wall below its top row only, so
    // every later block walks the wall and wraps back to where it started: each
    // must be discarded. The work bound is asserted where the passes can be
    // counted, in the buffer's tests.
    let (cols, rows) = (198, 40);
    let (mut state, _rx) = make_state(cols, rows);
    feed(&mut state, "\x1b[1;3r");
    feed(&mut state, &format!("\x1b[{};1H", rows - 2));
    feed(&mut state, &osc66("s=3", &"w".repeat(cols / 3)));
    assert_eq!(
        block_at(&state, rows - 3, 0),
        Some((0, 3)),
        "the wall exists"
    );
    feed(&mut state, &format!("\x1b[{rows};1H"));
    feed(&mut state, &osc66("s=2", &"a".repeat(4096)));

    for y in rows - 3..rows {
        for x in 0..cols {
            assert_eq!(
                offset_at(&state, y, x),
                Some((x % 3, y - (rows - 3))),
                "({y}, {x}) is still the wall"
            );
        }
        assert_eq!(text_at(&state, y, 0), "w");
    }
    feed(&mut state, "\x1b[1;1Hz");
    assert_eq!(text_at(&state, 0, 0), "z", "the terminal still works");
}

#[test]
fn text_in_the_pending_wrap_state_beside_a_block_is_still_drawn_over_the_last_column() {
    // The block ends one column before the margin: there is nothing to move
    // past, so autowrap off draws over the last column as it always does.
    let (mut state, _rx) = make_state(5, 4);
    feed(&mut state, "\x1b[?7l\x1b[1;3H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[2;5Hxy");
    assert_eq!(text_at(&state, 1, 4), "y");
    assert_eq!(offset_at(&state, 1, 2), Some((0, 1)), "the block is intact");
    assert_eq!(cursor(&state), (4, 1));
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
    assert_eq!(cursor(&state), (9, 1));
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

// ---------------------------------------------------------------------------
// The in-line editing controls: ICH, DCH, ECH and EL
// ---------------------------------------------------------------------------

use freminal_common::colors::TerminalColor;

/// A 20 by 6 terminal with a block `columns` wide on the top row from the
/// one-based column `col`, and the cursor left where `go_to` puts it.
fn with_block(col: usize, columns: usize, go_to: &str) -> TerminalState {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, &format!("\x1b[1;{col}H"));
    feed(&mut state, &osc66(&format!("w={columns}"), "X"));
    feed(&mut state, go_to);
    state
}

/// A 20 by 6 terminal with a block two rows tall from the one-based column
/// `col`, and the cursor left where `go_to` puts it.
fn with_tall_block(col: usize, go_to: &str) -> TerminalState {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, &format!("\x1b[1;{col}H"));
    feed(&mut state, &osc66("s=2", "X"));
    feed(&mut state, go_to);
    state
}

/// The blue background every erased cell must take in the colour tests.
const BLUE: Option<TerminalColor> = Some(TerminalColor::Blue);

// --- ICH --------------------------------------------------------------------

#[test]
fn ich_erases_a_block_the_cursor_falls_inside() {
    // The block fills columns 5 to 7 (one-based); the cursor is on its middle.
    let mut state = with_block(5, 3, "\x1b[1;6H");
    feed(&mut state, "\x1b[1@");
    assert_eq!(block_cell_count(&state, 0), 0);
}

#[test]
fn ich_moves_a_block_the_last_inserted_cell_lands_beside_intact() {
    // Three cells opened at column 3 end on the block's first cell. An
    // insertion cuts only before the cursor, so the cells after it, the whole
    // block, move together.
    let mut state = with_block(5, 3, "\x1b[1;3H");
    feed(&mut state, "\x1b[3@");
    assert_eq!(block_at(&state, 0, 7), Some((0, 3)));
    assert_eq!(block_at(&state, 0, 9), Some((2, 3)));
    assert_eq!(block_cell_count(&state, 0), 3);
    assert_eq!(text_at(&state, 0, 7), "X");
}

#[test]
fn ich_moves_a_block_it_does_not_split() {
    let mut state = with_block(5, 3, "\x1b[1;3H");
    feed(&mut state, "\x1b[2@");
    assert_eq!(block_at(&state, 0, 6), Some((0, 3)));
    assert_eq!(block_at(&state, 0, 8), Some((2, 3)));
    assert_eq!(block_cell_count(&state, 0), 3);
    assert_eq!(text_at(&state, 0, 6), "X");
}

#[test]
fn ich_erases_a_block_it_pushes_partly_off_the_edge() {
    let mut state = with_block(18, 3, "\x1b[1;1H");
    feed(&mut state, "\x1b[2@");
    assert_eq!(block_cell_count(&state, 0), 0);
}

#[test]
fn ich_erases_a_tall_block_to_its_right_on_every_row() {
    let mut state = with_tall_block(9, "\x1b[1;3H");
    feed(&mut state, "\x1b[1@");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(
        block_cell_count(&state, 1),
        0,
        "the lower row is erased too"
    );
}

#[test]
fn ich_on_a_lower_row_erases_a_tall_block_on_the_row_above_too() {
    let mut state = with_tall_block(9, "\x1b[2;3H");
    feed(&mut state, "\x1b[1@");
    assert_eq!(
        block_cell_count(&state, 0),
        0,
        "the upper row is erased too"
    );
    assert_eq!(block_cell_count(&state, 1), 0);
}

#[test]
fn ich_leaves_a_tall_block_to_its_left_alone() {
    let mut state = with_tall_block(1, "\x1b[1;6H");
    feed(&mut state, "\x1b[1@");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

#[test]
fn ich_blanks_the_erased_block_with_the_current_background() {
    let mut state = with_tall_block(9, "\x1b[1;3H\x1b[44m");
    feed(&mut state, "\x1b[1@");
    // The cursor row moved its erased cells one column right with the rest of
    // the line; the block's other row was only erased.
    for (y, columns) in [(0, 9..11), (1, 8..10)] {
        for x in columns {
            assert_eq!(background_at(&state, y, x), BLUE, "({y}, {x})");
        }
    }
}

// --- DCH --------------------------------------------------------------------

#[test]
fn dch_erases_a_block_the_cursor_falls_inside() {
    let mut state = with_block(5, 3, "\x1b[1;6H");
    feed(&mut state, "\x1b[1P");
    assert_eq!(block_cell_count(&state, 0), 0);
}

#[test]
fn dch_erases_a_block_the_last_deleted_cell_falls_inside() {
    // Columns 3 to 5 are deleted, and the last of them is the block's first.
    let mut state = with_block(5, 3, "\x1b[1;3H");
    feed(&mut state, "\x1b[3P");
    assert_eq!(block_cell_count(&state, 0), 0);
}

#[test]
fn dch_takes_a_block_inside_the_deleted_cells_with_them() {
    let mut state = with_block(5, 3, "\x1b[1;9Hq\x1b[1;4H");
    feed(&mut state, "\x1b[5P");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(text_at(&state, 0, 3), "q", "the text after it moved left");
}

#[test]
fn dch_moves_a_block_it_does_not_split() {
    let mut state = with_block(7, 3, "\x1b[1;3H");
    feed(&mut state, "\x1b[2P");
    assert_eq!(block_at(&state, 0, 4), Some((0, 3)));
    assert_eq!(block_at(&state, 0, 6), Some((2, 3)));
    assert_eq!(block_cell_count(&state, 0), 3);
    assert_eq!(text_at(&state, 0, 4), "X");
}

#[test]
fn dch_erases_a_tall_block_to_its_right_on_every_row() {
    let mut state = with_tall_block(9, "\x1b[1;3H");
    feed(&mut state, "\x1b[1P");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(
        block_cell_count(&state, 1),
        0,
        "the lower row is erased too"
    );
}

#[test]
fn dch_on_a_lower_row_erases_a_tall_block_on_the_row_above_too() {
    let mut state = with_tall_block(9, "\x1b[2;3H");
    feed(&mut state, "\x1b[1P");
    assert_eq!(
        block_cell_count(&state, 0),
        0,
        "the upper row is erased too"
    );
    assert_eq!(block_cell_count(&state, 1), 0);
}

#[test]
fn dch_leaves_a_tall_block_to_its_left_alone() {
    let mut state = with_tall_block(1, "\x1b[1;6H");
    feed(&mut state, "\x1b[1P");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

#[test]
fn dch_blanks_the_erased_block_with_the_current_background() {
    let mut state = with_tall_block(9, "\x1b[1;3H\x1b[44m");
    feed(&mut state, "\x1b[1P");
    // The cursor row moved its erased cells one column left with the rest of
    // the line; the block's other row was only erased.
    for (y, columns) in [(0, 7..9), (1, 8..10)] {
        for x in columns {
            assert_eq!(background_at(&state, y, x), BLUE, "({y}, {x})");
        }
    }
}

// --- ECH --------------------------------------------------------------------

#[test]
fn ech_erases_the_whole_block_when_it_meets_one_cell_of_it() {
    let mut state = with_block(5, 3, "\x1b[1;6H\x1b[44m");
    feed(&mut state, "\x1b[1X");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(text_at(&state, 0, 4), " ", "the block's text is gone");
    assert_eq!(
        background_at(&state, 0, 4),
        BLUE,
        "the cell before the range"
    );
    assert_eq!(
        background_at(&state, 0, 6),
        BLUE,
        "the cell after the range"
    );
}

#[test]
fn ech_erases_a_block_the_last_erased_cell_falls_inside() {
    let mut state = with_block(5, 3, "\x1b[1;3H");
    feed(&mut state, "\x1b[3X");
    assert_eq!(block_cell_count(&state, 0), 0);
}

#[test]
fn ech_erases_a_block_the_first_erased_cell_falls_inside() {
    let mut state = with_block(5, 3, "\x1b[1;7H");
    feed(&mut state, "\x1b[4X");
    assert_eq!(block_cell_count(&state, 0), 0);
}

#[test]
fn ech_leaves_a_block_beside_the_erased_cells_alone() {
    let mut state = with_block(5, 3, "\x1b[1;1H");
    feed(&mut state, "\x1b[4X");
    assert_eq!(block_cell_count(&state, 0), 3);
    assert_eq!(text_at(&state, 0, 4), "X");
}

#[test]
fn ech_erases_a_tall_block_on_every_row_from_either_row() {
    let mut state = with_tall_block(9, "\x1b[2;9H");
    feed(&mut state, "\x1b[1X");
    assert_eq!(
        block_cell_count(&state, 0),
        0,
        "the upper row is erased too"
    );
    assert_eq!(block_cell_count(&state, 1), 0);

    let mut state = with_tall_block(9, "\x1b[1;10H");
    feed(&mut state, "\x1b[1X");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(
        block_cell_count(&state, 1),
        0,
        "the lower row is erased too"
    );
}

#[test]
fn ech_leaves_a_tall_block_beside_the_erased_cells_alone() {
    let mut state = with_tall_block(9, "\x1b[1;1H");
    feed(&mut state, "\x1b[8X");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

#[test]
fn ech_blanks_a_tall_blocks_other_row_with_the_current_background() {
    let mut state = with_tall_block(9, "\x1b[1;9H\x1b[44m");
    feed(&mut state, "\x1b[1X");
    for y in 0..2 {
        for x in 8..10 {
            assert_eq!(background_at(&state, y, x), BLUE, "({y}, {x})");
        }
    }
}

// --- EL ---------------------------------------------------------------------

#[test]
fn el_to_the_end_erases_a_block_the_cursor_falls_inside() {
    let mut state = with_block(5, 3, "\x1b[1;6H\x1b[44m");
    feed(&mut state, "\x1b[K");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(
        background_at(&state, 0, 4),
        BLUE,
        "the part before the cursor"
    );
}

#[test]
fn el_to_the_end_leaves_a_block_before_the_cursor_alone() {
    let mut state = with_block(5, 3, "\x1b[1;8H");
    feed(&mut state, "\x1b[K");
    assert_eq!(block_cell_count(&state, 0), 3);
}

#[test]
fn el_to_the_start_erases_a_block_the_cursor_falls_inside() {
    let mut state = with_block(5, 3, "\x1b[1;6H\x1b[44m");
    feed(&mut state, "\x1b[1K");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(
        background_at(&state, 0, 6),
        BLUE,
        "the part after the cursor"
    );
}

#[test]
fn el_to_the_start_leaves_a_block_after_the_cursor_alone() {
    let mut state = with_block(5, 3, "\x1b[1;3H");
    feed(&mut state, "\x1b[1K");
    assert_eq!(block_cell_count(&state, 0), 3);
}

#[test]
fn el_of_the_whole_line_erases_every_block_on_it() {
    let mut state = with_block(5, 3, "\x1b[1;12H");
    feed(&mut state, &osc66("w=2", "Y"));
    feed(&mut state, "\x1b[2K");
    assert_eq!(block_cell_count(&state, 0), 0);
}

#[test]
fn el_erases_a_tall_block_on_every_row() {
    for (go_to, control) in [
        ("\x1b[2;9H", "\x1b[K"),
        ("\x1b[1;10H", "\x1b[1K"),
        ("\x1b[2;1H", "\x1b[2K"),
    ] {
        let mut state = with_tall_block(9, go_to);
        feed(&mut state, control);
        assert_eq!(block_cell_count(&state, 0), 0, "{control:?} upper row");
        assert_eq!(block_cell_count(&state, 1), 0, "{control:?} lower row");
    }
}

#[test]
fn el_leaves_a_tall_block_outside_the_erased_cells_alone() {
    let mut state = with_tall_block(9, "\x1b[2;4H");
    feed(&mut state, "\x1b[1K");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
    let mut state = with_tall_block(1, "\x1b[2;4H");
    feed(&mut state, "\x1b[K");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

#[test]
fn el_blanks_a_tall_blocks_other_row_with_the_current_background() {
    let mut state = with_tall_block(9, "\x1b[2;9H\x1b[44m");
    feed(&mut state, "\x1b[K");
    for y in 0..2 {
        for x in 8..10 {
            assert_eq!(background_at(&state, y, x), BLUE, "({y}, {x})");
        }
    }
}

// --- ED, IL, DL, scrolling and line attributes --------------------------------

/// How many cells of the screen belong to a block.
fn screen_block_cells(state: &TerminalState) -> usize {
    (0..state.handler.buffer().visible_rows(0).len())
        .map(|y| block_cell_count(state, y))
        .sum()
}

/// How many cells of row `y` of the screen scrolled back by `offset` rows
/// belong to a block.
fn block_cells_scrolled_back(state: &TerminalState, offset: usize, y: usize) -> usize {
    state
        .handler
        .buffer()
        .visible_rows(offset)
        .get(y)
        .map_or(0, |row| {
            row.cells()
                .iter()
                .filter(|cell| cell.multicell().is_some())
                .count()
        })
}

/// A 20 by 6 terminal with a block two rows tall whose top-left cell is at the
/// one-based `row` and `col`, and the cursor left where `go_to` puts it.
fn with_tall_block_at(row: usize, col: usize, go_to: &str) -> TerminalState {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, &format!("\x1b[{row};{col}H"));
    feed(&mut state, &osc66("s=2", "X"));
    feed(&mut state, go_to);
    state
}

// --- ED ---------------------------------------------------------------------

#[test]
fn ed_zero_erases_a_block_whole_when_its_lower_row_is_erased() {
    let mut state = with_tall_block_at(1, 9, "\x1b[2;1H");
    feed(&mut state, "\x1b[J");
    assert_eq!(block_cell_count(&state, 0), 0, "the upper row too");
    assert_eq!(block_cell_count(&state, 1), 0);
}

#[test]
fn ed_zero_erases_a_block_whole_when_its_row_below_the_cursor_row_is_erased() {
    let mut state = with_tall_block_at(2, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[J");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn ed_zero_leaves_a_block_above_the_cursor_alone() {
    let mut state = with_tall_block_at(1, 9, "\x1b[3;1H");
    feed(&mut state, "\x1b[J");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

#[test]
fn ed_zero_erases_a_block_the_cursor_row_cuts() {
    let mut state = with_tall_block_at(1, 9, "\x1b[1;10H");
    feed(&mut state, "\x1b[J");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn ed_one_erases_a_block_whole_when_its_upper_row_is_erased() {
    let mut state = with_tall_block_at(1, 9, "\x1b[2;1H");
    feed(&mut state, "\x1b[1J");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(
        block_cell_count(&state, 1),
        0,
        "the lower row is past the cursor but the block is erased whole"
    );
}

#[test]
fn ed_one_leaves_a_block_below_the_cursor_alone() {
    let mut state = with_tall_block_at(4, 9, "\x1b[2;1H");
    feed(&mut state, "\x1b[1J");
    assert_eq!(block_cell_count(&state, 3), 2);
    assert_eq!(block_cell_count(&state, 4), 2);
}

#[test]
fn ed_two_erases_every_block_on_the_screen() {
    let mut state = with_tall_block_at(2, 3, "\x1b[5;12H");
    feed(&mut state, &osc66("w=3", "Y"));
    assert!(screen_block_cells(&state) > 0);
    feed(&mut state, "\x1b[2J");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn ed_blanks_the_other_rows_of_an_erased_block_with_the_current_background() {
    let mut state = with_tall_block_at(1, 9, "\x1b[2;1H\x1b[44m");
    feed(&mut state, "\x1b[J");
    for x in 8..10 {
        assert_eq!(background_at(&state, 0, x), BLUE, "upper row, column {x}");
    }
}

/// A terminal three rows high with a block two rows tall scrolled so that its
/// top row is in the scrollback and its lower row is the first screen row.
fn with_block_half_in_the_scrollback() -> TerminalState {
    let (mut state, _rx) = make_state(20, 3);
    feed(&mut state, "\x1b[2;9H");
    feed(&mut state, &osc66("s=2", "X"));
    feed(&mut state, "\x1b[3;1H\n\n");
    state
}

#[test]
fn a_full_screen_line_feed_moves_a_block_into_the_scrollback_intact() {
    let state = with_block_half_in_the_scrollback();
    assert_eq!(
        block_cells_scrolled_back(&state, 1, 0),
        2,
        "top row, history"
    );
    assert_eq!(block_cell_count(&state, 0), 2, "lower row, on the screen");
    assert_eq!(block_at(&state, 0, 8), Some((0, 2)));
}

#[test]
fn ed_erases_a_block_whole_including_its_scrollback_rows() {
    for (name, sequence) in [
        ("ED 0", "\x1b[1;1H\x1b[J"),
        ("ED 1", "\x1b[1;10H\x1b[1J"),
        ("ED 2", "\x1b[2J"),
    ] {
        let mut state = with_block_half_in_the_scrollback();
        feed(&mut state, sequence);
        assert_block_erased_whole(&state, name);
    }
}

#[test]
fn ed_twenty_two_moves_the_screen_into_the_scrollback_with_blocks_intact() {
    let mut state = with_tall_block_at(1, 9, "\x1b[3;1H");
    feed(&mut state, "\x1b[22J");
    assert_eq!(screen_block_cells(&state), 0, "the new screen is clear");
    assert_eq!(block_cells_scrolled_back(&state, 6, 0), 2);
    assert_eq!(block_cells_scrolled_back(&state, 6, 1), 2);
    let row = &state.handler.buffer().visible_rows(6)[0];
    let geometry = row.cells()[8].multicell();
    assert_eq!(
        geometry.map(|g| (g.rows(), g.dy())),
        Some((2, 0)),
        "geometry unchanged"
    );
}

// --- IL ---------------------------------------------------------------------

#[test]
fn il_on_a_blocks_lower_row_erases_the_block() {
    let mut state = with_tall_block_at(1, 9, "\x1b[2;1H");
    feed(&mut state, "\x1b[L");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn il_on_a_blocks_top_row_moves_it_down_intact() {
    let mut state = with_tall_block_at(2, 9, "\x1b[2;1H");
    feed(&mut state, "\x1b[L");
    assert_eq!(block_cell_count(&state, 1), 0);
    assert_eq!(block_cell_count(&state, 2), 2);
    assert_eq!(block_cell_count(&state, 3), 2);
}

#[test]
fn il_above_a_block_moves_it_down_intact() {
    let mut state = with_tall_block_at(3, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[2L");
    assert_eq!(block_cell_count(&state, 4), 2);
    assert_eq!(block_cell_count(&state, 5), 2);
    assert_eq!(block_at(&state, 5, 8), Some((0, 2)));
}

#[test]
fn il_erases_a_block_it_would_push_partly_off_the_bottom() {
    let mut state = with_tall_block_at(5, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[L");
    assert_eq!(screen_block_cells(&state), 0, "erased at once, not clipped");
}

#[test]
fn il_erases_a_block_crossing_the_bottom_margin() {
    let mut state = with_tall_block_at(4, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[1;4r\x1b[L");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn il_leaves_a_block_wholly_above_the_cursor_row_alone() {
    let mut state = with_tall_block_at(1, 9, "\x1b[3;1H");
    feed(&mut state, "\x1b[L");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

// --- DL ---------------------------------------------------------------------

#[test]
fn dl_erases_a_block_meeting_the_deleted_line_from_either_row() {
    for go_to in ["\x1b[2;1H", "\x1b[3;1H"] {
        let mut state = with_tall_block_at(2, 9, go_to);
        feed(&mut state, "\x1b[M");
        assert_eq!(screen_block_cells(&state), 0, "{go_to:?}");
    }
}

#[test]
fn dl_above_a_block_moves_it_up_intact() {
    let mut state = with_tall_block_at(2, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[M");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
    assert_eq!(block_cell_count(&state, 2), 0);
}

#[test]
fn dl_erases_every_block_in_the_lines_it_deletes() {
    let mut state = with_tall_block_at(2, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[3M");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn dl_erases_a_block_crossing_the_bottom_margin() {
    let mut state = with_tall_block_at(4, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[1;4r\x1b[M");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn dl_blanks_the_other_rows_of_an_erased_block_with_the_current_background() {
    let mut state = with_tall_block_at(2, 9, "\x1b[3;1H\x1b[44m");
    feed(&mut state, "\x1b[M");
    for x in 8..10 {
        assert_eq!(background_at(&state, 1, x), BLUE, "column {x}");
    }
}

// --- Scrolling inside a region ------------------------------------------------

#[test]
fn su_in_a_partial_region_erases_a_block_crossing_its_bottom_edge() {
    let mut state = with_tall_block_at(4, 9, "\x1b[1;4r");
    feed(&mut state, "\x1b[S");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn su_in_a_region_below_the_first_row_erases_a_block_it_would_scroll_partly_out() {
    // The lines that leave the top of such a region are discarded, so a block
    // that reaches them is erased whole.
    let mut state = with_tall_block_at(2, 9, "\x1b[2;5r");
    feed(&mut state, "\x1b[S");
    assert_eq!(
        screen_block_cells(&state),
        0,
        "one row would leave, one stay"
    );
}

#[test]
fn su_in_a_top_anchored_region_keeps_a_block_whole_with_its_top_row_in_the_scrollback() {
    // The region's top margin is the first row, so the line that leaves goes
    // into the scrollback and the block is not torn.
    let mut state = with_tall_block_at(1, 9, "\x1b[1;4r");
    feed(&mut state, "\x1b[S");
    assert_eq!(
        block_cells_scrolled_back(&state, 1, 0),
        2,
        "the block's top row is the newest scrollback line"
    );
    assert_eq!(
        block_cell_count(&state, 0),
        2,
        "its lower row is on the first screen row"
    );
    assert_eq!(block_cell_count(&state, 1), 0);
}

#[test]
fn su_in_a_partial_region_moves_a_block_wholly_inside_it_intact() {
    let mut state = with_tall_block_at(2, 9, "\x1b[1;4r");
    feed(&mut state, "\x1b[S");
    assert_eq!(block_cell_count(&state, 0), 2, "the block moved up a row");
    assert_eq!(block_cell_count(&state, 1), 2);
    assert_eq!(block_cell_count(&state, 2), 0);
}

#[test]
fn lf_at_the_bottom_of_a_partial_region_erases_a_block_crossing_its_edge() {
    let mut state = with_tall_block_at(4, 9, "\x1b[1;4r");
    feed(&mut state, "\x1b[4;1H\n");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn ri_at_the_top_of_a_partial_region_erases_a_block_crossing_its_top_edge() {
    let mut state = with_tall_block_at(1, 9, "\x1b[2;5r");
    feed(&mut state, "\x1b[2;1H\x1bM");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn a_wrap_at_the_bottom_of_a_partial_region_erases_a_block_crossing_its_edge() {
    let mut state = with_tall_block_at(4, 9, "\x1b[1;4r");
    feed(&mut state, "\x1b[4;20Hab");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn a_block_drawn_at_the_bottom_of_a_region_below_the_first_row_scrolls_out_the_older_block() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, "\x1b[2;5r\x1b[2;1H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[5;9H");
    feed(&mut state, &osc66("s=2", "b"));
    assert_eq!(block_cell_count(&state, 3), 2, "the new block's top row");
    assert_eq!(block_cell_count(&state, 4), 2);
    assert_eq!(
        block_cell_count(&state, 1) + block_cell_count(&state, 2),
        0,
        "the older block was torn by the discarded line and erased"
    );
}

#[test]
fn a_block_drawn_at_the_bottom_of_a_top_anchored_region_saves_the_older_block_whole() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, "\x1b[1;4r\x1b[1;1H");
    feed(&mut state, &osc66("s=2", "a"));
    feed(&mut state, "\x1b[4;9H");
    feed(&mut state, &osc66("s=2", "b"));
    assert_eq!(block_cell_count(&state, 2), 2, "the new block's top row");
    assert_eq!(block_cell_count(&state, 3), 2);
    assert_eq!(
        block_cells_scrolled_back(&state, 1, 0),
        2,
        "the older block's top row is in the scrollback"
    );
    assert_eq!(
        block_cell_count(&state, 0),
        2,
        "its lower row is on the first screen row"
    );
}

#[test]
fn sd_of_the_whole_screen_erases_a_block_pushed_partly_off_the_bottom() {
    let mut state = with_tall_block_at(5, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[T");
    assert_eq!(screen_block_cells(&state), 0, "erased at once, not clipped");
}

#[test]
fn sd_of_the_whole_screen_moves_other_blocks_down_intact() {
    let mut state = with_tall_block_at(1, 9, "\x1b[1;1H");
    feed(&mut state, "\x1b[T");
    assert_eq!(block_cell_count(&state, 1), 2);
    assert_eq!(block_cell_count(&state, 2), 2);
    assert_eq!(block_at(&state, 2, 8), Some((0, 2)));
}

#[test]
fn ri_at_the_top_of_the_screen_erases_a_block_it_pushes_partly_off_the_bottom() {
    let mut state = with_tall_block_at(5, 9, "\x1b[1;1H");
    feed(&mut state, "\x1bM");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn a_scroll_of_rows_without_blocks_leaves_other_rows_alone() {
    let mut state = with_tall_block_at(1, 9, "\x1b[3;5r");
    feed(&mut state, "\x1b[S\x1b[T");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

// --- DECLRMM ------------------------------------------------------------------

#[test]
fn il_inside_margins_erases_a_block_crossing_the_right_margin() {
    let mut state = with_tall_block_at(1, 12, "");
    feed(&mut state, "\x1b[?69h\x1b[5;12s\x1b[1;5H\x1b[L");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn il_inside_margins_erases_a_block_crossing_the_left_margin() {
    let mut state = with_tall_block_at(1, 4, "");
    feed(&mut state, "\x1b[?69h\x1b[5;12s\x1b[1;5H\x1b[L");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn il_inside_margins_moves_a_block_inside_them_intact() {
    let mut state = with_tall_block_at(1, 7, "");
    feed(&mut state, "\x1b[?69h\x1b[5;12s\x1b[1;5H\x1b[L");
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(block_cell_count(&state, 1), 2);
    assert_eq!(block_cell_count(&state, 2), 2);
}

#[test]
fn su_inside_margins_erases_a_single_row_block_crossing_a_margin() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, "\x1b[3;12H");
    feed(&mut state, &osc66("w=3", "X"));
    feed(&mut state, "\x1b[?69h\x1b[5;12s\x1b[S");
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn su_inside_margins_leaves_a_block_outside_them_alone() {
    let mut state = with_tall_block_at(1, 16, "");
    feed(&mut state, "\x1b[?69h\x1b[5;12s\x1b[S");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

#[test]
fn a_block_wider_than_the_margin_span_is_discarded() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[?69h\x1b[5;8s\x1b[1;5H");
    feed(&mut state, &osc66("w=5", "X"));
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn a_block_that_does_not_fit_before_the_right_margin_wraps_to_the_left_margin() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b[?69h\x1b[5;8s\x1b[1;7H");
    feed(&mut state, &osc66("w=3", "X"));
    assert_eq!(block_cell_count(&state, 0), 0);
    assert_eq!(block_at(&state, 1, 4), Some((0, 3)), "at the left margin");
}

// --- DECDWL and DECDHL --------------------------------------------------------

#[test]
fn setting_double_width_erases_a_block_scaled_above_one_on_every_row() {
    for go_to in ["\x1b[1;1H", "\x1b[2;1H"] {
        let mut state = with_tall_block_at(1, 9, go_to);
        feed(&mut state, "\x1b#6");
        assert_eq!(screen_block_cells(&state), 0, "{go_to:?}");
    }
}

#[test]
fn setting_double_height_erases_a_block_scaled_above_one_on_every_row() {
    for sequence in ["\x1b#3", "\x1b#4"] {
        let mut state = with_tall_block_at(1, 9, "\x1b[2;1H");
        feed(&mut state, sequence);
        assert_eq!(screen_block_cells(&state), 0, "{sequence:?}");
    }
}

#[test]
fn setting_double_width_leaves_a_block_on_another_row_alone() {
    let mut state = with_tall_block_at(1, 9, "\x1b[3;1H");
    feed(&mut state, "\x1b#6");
    assert_eq!(block_cell_count(&state, 0), 2);
    assert_eq!(block_cell_count(&state, 1), 2);
}

#[test]
fn setting_double_width_keeps_a_block_at_scale_one() {
    let mut state = with_block(5, 3, "\x1b[1;1H");
    feed(&mut state, "\x1b#6");
    assert_eq!(block_cell_count(&state, 0), 3);
}

#[test]
fn setting_the_row_back_to_normal_changes_nothing() {
    let mut state = with_block(5, 3, "\x1b[1;1H\x1b#6");
    feed(&mut state, "\x1b#5");
    assert_eq!(block_cell_count(&state, 0), 3);
}

#[test]
fn a_block_scaled_above_one_is_discarded_on_a_double_height_row() {
    for sequence in ["\x1b#3", "\x1b#4"] {
        let (mut state, _rx) = make_state(20, 4);
        feed(&mut state, sequence);
        feed(&mut state, &osc66("s=2", "a"));
        assert_eq!(screen_block_cells(&state), 0, "{sequence:?}");
    }
}

#[test]
fn a_block_at_scale_one_is_kept_on_a_double_width_row() {
    let (mut state, _rx) = make_state(20, 4);
    feed(&mut state, "\x1b#6");
    feed(&mut state, &osc66("w=2", "a"));
    assert_eq!(block_cell_count(&state, 0), 2);
}

#[test]
fn su_of_the_whole_screen_keeps_a_block_whose_top_row_leaves() {
    let mut state = with_tall_block_at(1, 9, "\x1b[3;1H");
    feed(&mut state, "\x1b[S");
    assert_eq!(
        block_cell_count(&state, 0),
        2,
        "the lower row moved up, intact"
    );
    assert_eq!(
        block_at(&state, 0, 8),
        Some((0, 2)),
        "its cells are unchanged"
    );
}

// --- Erasing a block whose top row is in the scrollback ---------------------

#[test]
fn editing_controls_erase_a_block_in_the_scrollback_whole() {
    for (name, sequence) in [
        ("ECH", "\x1b[1;9H\x1b[1X"),
        ("EL 0", "\x1b[1;9H\x1b[K"),
        ("EL 1", "\x1b[1;10H\x1b[1K"),
        ("EL 2", "\x1b[1;1H\x1b[2K"),
        ("ICH", "\x1b[1;9H\x1b[1@"),
        ("DCH", "\x1b[1;9H\x1b[1P"),
    ] {
        let mut state = with_block_half_in_the_scrollback();
        feed(&mut state, sequence);
        assert_block_erased_whole(&state, name);
    }
}

#[test]
fn insert_mode_over_a_block_in_the_scrollback_erases_it_whole() {
    let mut state = with_block_half_in_the_scrollback();
    feed(&mut state, "\x1b[1;9H\x1b[4hz\x1b[4l");
    assert_block_erased_whole(&state, "IRM text");
}

#[test]
fn double_width_erases_a_block_in_the_scrollback_whole() {
    let mut state = with_block_half_in_the_scrollback();
    feed(&mut state, "\x1b[1;1H\x1b#6");
    assert_block_erased_whole(&state, "DECDWL");
}

// Line moves that cut a block in two erase it whole too, its scrollback rows
// included, as the cell edits above do.

/// Assert that no cell of the half-scrolled block is left, on the screen or in
/// the scrollback.
fn assert_block_erased_whole(state: &TerminalState, what: &str) {
    assert_eq!(screen_block_cells(state), 0, "{what}: the screen is clear");
    assert_eq!(
        block_cells_scrolled_back(state, 1, 0),
        0,
        "{what}: the scrollback row is erased too"
    );
}

#[test]
fn sd_of_the_whole_screen_erases_a_block_in_the_scrollback_whole() {
    let mut state = with_block_half_in_the_scrollback();
    feed(&mut state, "\x1b[T");
    assert_block_erased_whole(&state, "SD");
}

#[test]
fn ri_at_the_top_row_erases_a_block_in_the_scrollback_whole() {
    let mut state = with_block_half_in_the_scrollback();
    feed(&mut state, "\x1b[1;1H\x1bM");
    assert_block_erased_whole(&state, "RI");
}

#[test]
fn il_at_the_top_row_erases_a_block_in_the_scrollback_whole() {
    let mut state = with_block_half_in_the_scrollback();
    feed(&mut state, "\x1b[1;1H\x1b[L");
    assert_block_erased_whole(&state, "IL");
}

#[test]
fn dl_at_the_top_row_erases_a_block_in_the_scrollback_whole() {
    let mut state = with_block_half_in_the_scrollback();
    feed(&mut state, "\x1b[1;1H\x1b[M");
    assert_block_erased_whole(&state, "DL");
}

// --- Resizing ---------------------------------------------------------------

#[test]
fn a_block_keeps_its_columns_through_a_wider_and_a_narrower_screen() {
    let mut state = with_tall_block_at(1, 9, "");
    let cells = screen_block_cells(&state);
    assert_eq!(cells, 4);
    state.set_win_size(30, 6, 8, 16);
    assert_eq!(screen_block_cells(&state), cells);
    state.set_win_size(10, 6, 8, 16);
    assert_eq!(screen_block_cells(&state), cells);
}

#[test]
fn a_block_the_new_width_cuts_is_erased_from_the_screen() {
    let mut state = with_tall_block_at(1, 9, "");
    state.set_win_size(9, 6, 8, 16);
    assert_eq!(screen_block_cells(&state), 0);
}

#[test]
fn a_block_taller_than_the_new_screen_is_erased() {
    let mut state = with_tall_block_at(1, 9, "");
    state.set_win_size(20, 1, 8, 16);
    assert_eq!(screen_block_cells(&state), 0);
}

// --- Copy, search and URL text ----------------------------------------------

/// Count the cells of `needle` in the visible text the search and URL
/// detection read.
fn corpus_count(state: &mut TerminalState, needle: u8) -> usize {
    let (chars, ..) = state
        .handler
        .buffer_mut()
        .visible_as_tchars_and_tags_full_merge(0);
    chars
        .iter()
        .filter(|c| **c == freminal_common::buffer_states::tchar::TChar::Ascii(needle))
        .count()
}

#[test]
fn the_text_search_reads_holds_a_block_once() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, &osc66("s=3", "Q"));
    assert_eq!(corpus_count(&mut state, b'Q'), 1);
}

#[test]
fn a_selection_copies_a_block_once_at_its_top_left_position() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, &format!("ab{}cd\r\n", osc66("s=2", "X")));
    let buffer = state.handler.buffer();
    let row = buffer.row_base();
    assert_eq!(buffer.extract_text(row, 0, row, 19), "abXcd");
    assert_eq!(buffer.extract_block_text(row, 2, row, 3), "X");
    // A selection that starts on a cell other than the top-left one still
    // covers the block, so the block is copied where the selection reaches it.
    assert_eq!(buffer.extract_text(row, 3, row, 19), "Xcd");
}

/// `ab`, a block two rows tall and fourteen columns wide holding "Copy me",
/// then `cd`; below it `xy`, the block's lower row, `ZZ`; two rows down
/// `below`.
fn copy_me_block() -> TerminalState {
    let (mut state, _rx) = make_state(30, 6);
    feed(
        &mut state,
        &format!(
            "ab{}cd\r\nxy\x1b[17GZZ\r\n\r\nbelow",
            osc66("s=2:w=7", "Copy me")
        ),
    );
    state
}

#[test]
fn a_linear_selection_starting_on_a_lower_row_of_a_block_copies_it_once_in_order() {
    let state = copy_me_block();
    let buffer = state.handler.buffer();
    let top = buffer.row_base();
    let lower = top.saturating_add(1);
    let last = top.saturating_add(3);
    // From the middle of the lower row: the block is reached first, then the
    // text after it, then the row below.
    assert_eq!(buffer.extract_text(lower, 5, last, 4), "Copy meZZ\n\nbelow");
    // Over the whole block, the surrounding text keeps its order.
    assert_eq!(
        buffer.extract_text(top, 0, last, 4),
        "abCopy mecd\nxyZZ\n\nbelow"
    );
}

#[test]
fn a_linear_selection_over_only_non_origin_cells_of_the_top_row_copies_the_block() {
    let state = copy_me_block();
    let buffer = state.handler.buffer();
    let top = buffer.row_base();
    assert_eq!(buffer.extract_text(top, 10, top, 17), "Copy mecd");
    assert_eq!(buffer.extract_text(top, 2, top, 2), "Copy me");
}

#[test]
fn a_rectangular_selection_touching_only_the_lower_row_of_a_block_copies_it_once() {
    let state = copy_me_block();
    let buffer = state.handler.buffer();
    let lower = buffer.row_base().saturating_add(1);
    assert_eq!(buffer.extract_block_text(lower, 4, lower, 8), "Copy me");
    assert_eq!(buffer.extract_block_text(lower, 15, lower, 17), "Copy meZZ");
    // Both rows of the block in the rectangle: still once.
    let top = buffer.row_base();
    assert_eq!(buffer.extract_block_text(top, 4, lower, 8), "Copy me\n");
}

#[test]
fn a_block_whose_top_row_was_evicted_copies_nothing() {
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, Some(1));
    state.set_win_size(20, 4, 8, 16);
    feed(&mut state, "\x1b[2;1Hab\x1b[1;13H");
    feed(&mut state, &osc66("s=2", "X"));
    feed(&mut state, "\x1b[4;1H\n\n");
    let buffer = state.handler.buffer();
    let oldest = buffer.row_base();
    assert_eq!(buffer.extract_text(oldest, 0, oldest, 19), "ab");
    assert_eq!(buffer.extract_text(oldest, 12, oldest, 13), "");
    assert_eq!(buffer.extract_block_text(oldest, 12, oldest, 13), "");
}

#[test]
fn a_url_inside_a_block_is_detected_once() {
    let (mut state, _rx) = make_state(20, 6);
    feed(&mut state, &osc66("s=2:w=7", "http://a.io"));
    let (_, tags, ..) = state
        .handler
        .buffer_mut()
        .visible_as_tchars_and_tags_full_merge(0);
    let linked = tags.iter().filter(|tag| tag.url.is_some()).count();
    assert_eq!(linked, 1, "one stretch of the corpus is a link");
}

mod snapshot_spans {
    use std::sync::Arc;

    use freminal_common::buffer_states::tchar::TChar;
    use freminal_terminal_emulator::interface::TerminalEmulator;

    /// An emulator that has been fed `stream`.
    fn emulator(stream: &[u8]) -> TerminalEmulator {
        let mut emu = TerminalEmulator::dummy_for_bench();
        emu.handle_incoming_data(stream);
        emu
    }

    /// `ab`, a block two rows tall and two columns wide, then `cd`; the next
    /// row has `ef`, then the block's lower row, then `gh`.
    const BLOCK_STREAM: &[u8] = b"ab\x1b]66;s=2:w=1;X\x07cd\r\nef\x1b[5Ggh";

    #[test]
    fn a_snapshot_carries_one_span_per_row_of_a_block() {
        let mut emu = emulator(BLOCK_STREAM);
        let snap = emu.build_snapshot();
        assert_eq!(snap.multicells().len(), 2);
        let (top, lower) = (&snap.multicells()[0], &snap.multicells()[1]);
        assert_eq!((top.dy, lower.dy), (0, 1));
        assert_eq!(snap.row_base.saturating_add(0), top.row);
        assert_eq!(top.row.saturating_add(1), lower.row);
        assert_eq!((top.col, top.columns), (2, 2));
        assert_eq!(top.text, TChar::Ascii(b'X'));
        assert_eq!(lower.text, TChar::Ascii(b'X'));
    }

    #[test]
    fn a_snapshot_without_a_block_carries_the_shared_empty_list() {
        let mut emu = emulator(b"plain text\r\nmore");
        let snap = emu.build_snapshot();
        assert!(snap.multicells.is_none());
    }

    #[test]
    fn an_unchanged_frame_reuses_the_span_list() {
        let mut emu = emulator(BLOCK_STREAM);
        let first = emu.build_snapshot();
        let second = emu.build_snapshot();
        assert!(first.multicells.is_some());
        assert!(Arc::ptr_eq(
            first.multicells.as_ref().unwrap(),
            second.multicells.as_ref().unwrap()
        ));

        // A row elsewhere changed, so the window is merged again.
        emu.handle_incoming_data(b"\x1b[10;1Hmore text");
        let third = emu.build_snapshot();
        assert!(!Arc::ptr_eq(&first.visible_chars, &third.visible_chars));
        assert!(Arc::ptr_eq(
            first.multicells.as_ref().unwrap(),
            third.multicells.as_ref().unwrap()
        ));
    }

    #[test]
    fn text_after_a_block_maps_to_the_right_column_on_every_row() {
        let mut emu = emulator(BLOCK_STREAM);
        let snap = emu.build_snapshot();
        let column_of = |row: usize, wanted: u8| {
            let start = snap.row_offsets[row];
            let mut column = 0usize;
            for (i, ch) in snap.visible_chars[start..].iter().enumerate() {
                if *ch == TChar::Ascii(wanted) {
                    return Some(column);
                }
                if *ch == TChar::NewLine {
                    return None;
                }
                column += usize::from(snap.visible_widths[start + i]);
            }
            None
        };
        assert_eq!(column_of(0, b'c'), Some(4));
        assert_eq!(column_of(1, b'g'), Some(4));
    }

    #[test]
    fn a_scrolled_back_snapshot_carries_the_spans_of_its_rows() {
        let mut stream = BLOCK_STREAM.to_vec();
        // More rows than the headless terminal is tall (100).
        for _ in 0..160 {
            stream.extend_from_slice(b"\r\nfiller");
        }
        let mut emu = emulator(&stream);

        let live = emu.build_snapshot();
        assert!(live.multicells().is_empty(), "the block scrolled out");

        let top = live.max_scroll_offset;
        assert!(top > 0);
        emu.set_requested_scroll_offset(top);
        let back = emu.build_snapshot();
        assert_eq!(back.scroll_offset, top);
        assert_eq!(back.multicells().len(), 2);
        assert_eq!(back.multicells()[0].row, back.row_base);
    }
}

/// `CSI 3 J` erases a block reaching from the scrollback onto the screen, and
/// the next snapshot says that the screen row it was on changed.
#[test]
fn ed_3_takes_a_straddling_block_out_of_the_next_snapshot() {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(10, 4, 8, 16);
    for i in 0..8 {
        emu.handle_incoming_data(format!("line{i}\r\n").as_bytes());
    }
    emu.handle_incoming_data(osc66("s=2", "Z").as_bytes());
    // Down to the bottom row, then three scrolls: the block's top row leaves.
    emu.handle_incoming_data(b"\r\n\r\n\r\n\r\n");

    let before = emu.build_snapshot();
    let spans: Vec<(u8, TChar)> = before
        .multicells()
        .iter()
        .map(|span| (span.dy, span.text))
        .collect();
    assert_eq!(
        spans,
        [(1, TChar::Ascii(b'Z'))],
        "setup: only the block's lower row is in view"
    );

    emu.handle_incoming_data(b"\x1b[3J");
    let after = emu.build_snapshot();

    assert!(after.multicells().is_empty(), "no block is drawn");
    let buffer = emu.internal.handler.buffer();
    assert!(
        buffer
            .rows()
            .iter()
            .all(|row| row.cells().iter().all(|cell| cell.multicell().is_none())),
        "no cell of the block is left"
    );
    assert_ne!(
        before.row_epochs[0], after.row_epochs[0],
        "the row the block was on has changed"
    );
    assert_eq!(
        before.row_epochs[1..],
        after.row_epochs[1..],
        "no other screen row has"
    );
}
