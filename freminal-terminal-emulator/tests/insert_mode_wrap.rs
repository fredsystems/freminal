// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Text typed in insert mode (IRM) wraps like any other text, end to end
//! through the parser.
//!
//! xterm's `dotext` (`charproc.c`) wraps first, and `WriteText` then calls
//! `InsertChar` on the row the text lands on.
//!
//! REP (`CSI Ps b`) repeats are written like typed text, so they shift the row
//! the same way: xterm's `CASE_REP` calls `dotext`.

use freminal_buffer::buffer::WrapState;
use freminal_buffer::row::RowJoin;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 5;

const INSERT: &str = "\x1b[4h";

fn make_state() -> TerminalState {
    // The receiver is dropped: nothing in these streams needs a reply.
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    state
}

fn feed(state: &mut TerminalState, stream: &str) {
    state.handle_incoming_data(stream.as_bytes());
}

fn run(stream: &str) -> TerminalState {
    let mut state = make_state();
    feed(&mut state, stream);
    state
}

/// The index of screen row `row` among the buffer's rows.
const fn row_index(state: &TerminalState, row: usize) -> usize {
    let buffer = state.handler.buffer();
    buffer.rows().len().saturating_sub(buffer.terminal_height()) + row
}

/// The text of screen row `row`: a space for an empty column, a wide
/// character once, trailing spaces removed.
fn row_text(state: &TerminalState, row: usize) -> String {
    let buffer = state.handler.buffer();
    let Some(line) = buffer.rows().get(row_index(state, row)) else {
        return String::new();
    };
    let text: String = line
        .cells()
        .iter()
        .filter(|cell| !cell.is_continuation())
        .map(|cell| cell.into_utf8(buffer.clusters()))
        .collect();
    text.trim_end().to_string()
}

const fn row_join(state: &TerminalState, row: usize) -> RowJoin {
    state.handler.buffer().rows()[row_index(state, row)].join
}

/// The cursor as `(column, row)` on the screen.
fn cursor(state: &TerminalState) -> (usize, usize) {
    let pos = state.handler.buffer().cursor_screen_pos();
    (pos.x, pos.y)
}

#[test]
fn inserted_text_wraps_onto_the_next_row() {
    let state = run(&format!("{INSERT}abcdefghijklmn"));
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(row_text(&state, 1), "klmn");
    assert_eq!(row_join(&state, 1), RowJoin::ContinueLogicalLine);
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn inserted_text_wraps_when_it_arrives_one_byte_at_a_time() {
    let mut state = make_state();
    for byte in format!("{INSERT}abcdefghijklmn").as_bytes() {
        state.handle_incoming_data(std::slice::from_ref(byte));
    }
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(row_text(&state, 1), "klmn");
    assert_eq!(row_join(&state, 1), RowJoin::ContinueLogicalLine);
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn inserted_wide_characters_wrap_without_losing_any() {
    let state = run(&format!("{INSERT}中文中文中文中"));
    assert_eq!(row_text(&state, 0), "中文中文中");
    assert_eq!(row_text(&state, 1), "文中");
    assert_eq!(row_join(&state, 1), RowJoin::ContinueLogicalLine);
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn a_wide_character_after_a_full_row_wraps() {
    let state = run(&format!("abcdefghij{INSERT}中"));
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(row_text(&state, 1), "中");
    assert_eq!(cursor(&state), (2, 1));
}

#[test]
fn a_wide_character_with_one_column_left_leaves_that_column_alone() {
    let state = run(&format!("abcdefghij\x1b[1;10H{INSERT}中"));
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(row_text(&state, 1), "中");
    assert_eq!(cursor(&state), (2, 1));
}

#[test]
fn text_on_the_row_wrapped_onto_is_shifted_right() {
    let state = run(&format!("\x1b[2;1HXYZ\x1b[1;1H{INSERT}abcdefghijkl"));
    assert_eq!(row_text(&state, 0), "abcdefghij");
    assert_eq!(row_text(&state, 1), "klXYZ");
    assert_eq!(row_join(&state, 1), RowJoin::ContinueLogicalLine);
    assert_eq!(cursor(&state), (2, 1));
}

#[test]
fn with_autowrap_off_insert_mode_matches_replace_mode_at_the_last_column() {
    for (text, expected) in [("XY", "abcdefghiY"), ("中", "abcdefgh中")] {
        let replace = run(&format!("abcdefghij\x1b[?7l\x1b[1;10H{text}"));
        let insert = run(&format!("abcdefghij\x1b[?7l\x1b[1;10H{INSERT}{text}"));
        for state in [&replace, &insert] {
            assert_eq!(row_text(state, 0), expected);
            assert_eq!(row_text(state, 1), "");
            assert_eq!(cursor(state), (9, 0));
        }
    }
}

#[test]
fn inserted_text_wraps_between_the_left_and_right_margins() {
    // Margins on columns 3 to 7 (one-based); the cursor starts on the left one.
    let state = run(&format!(
        "ABCDEFGHIJklmnopqrst\x1b[?69h\x1b[3;7s\x1b[1;3H{INSERT}1234567"
    ));
    assert_eq!(row_text(&state, 0), "AB12345HIJ");
    assert_eq!(row_text(&state, 1), "kl67mnorst");
    assert_eq!(row_join(&state, 1), RowJoin::ContinueLogicalLine);
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn inserted_text_outside_the_margins_overwrites() {
    let state = run(&format!("ABCDEFGHIJ\x1b[?69h\x1b[3;7s\x1b[1;1H{INSERT}x"));
    assert_eq!(row_text(&state, 0), "xBCDEFGHIJ");
}

#[test]
fn inserted_text_wraps_at_half_the_width_of_a_double_width_row() {
    let state = run(&format!("\x1b#6{INSERT}abcdefg"));
    assert_eq!(row_text(&state, 0), "abcde");
    assert_eq!(row_text(&state, 1), "fg");
    assert_eq!(cursor(&state), (2, 1));
}

#[test]
fn text_with_no_room_on_a_double_width_row_shifts_nothing() {
    let mut state = run(&format!("ABCDEFGHIJ\x1b[1;6H\x1b#6\x1b[1;6H{INSERT}x"));
    feed(&mut state, "\x1b#5");
    assert_eq!(row_text(&state, 0), "ABCDEFGHIJ");
}

#[test]
fn insert_characters_with_a_pending_wrap_shifts_the_last_column() {
    let state = run("abcdefghij\x1b[@");
    assert_eq!(row_text(&state, 0), "abcdefghi");
    assert_eq!(cursor(&state), (9, 0));
    assert_eq!(state.handler.buffer().wrap_state(), WrapState::Settled);
}

#[test]
fn inserted_text_wrapping_at_the_bottom_scrolls_into_scrollback() {
    let mut state = run("top\x1b[5;1H");
    let rows_before = state.handler.buffer().rows().len();
    feed(&mut state, &format!("{INSERT}abcdefghijklm"));
    assert_eq!(state.handler.buffer().rows().len(), rows_before + 1);
    assert_eq!(row_text(&state, 3), "abcdefghij");
    assert_eq!(row_text(&state, 4), "klm");
    assert_eq!(row_join(&state, 4), RowJoin::ContinueLogicalLine);
    assert_eq!(cursor(&state), (3, 4));
}

/// A cursor left of the left margin, under the lower row of a block: what is
/// written moves past the block and lands inside the margins, so its columns
/// open there, for text and for a block alike.
#[test]
fn moving_past_a_block_into_the_margins_opens_columns_there() {
    for decawm in ["\x1b[?7h", "\x1b[?7l"] {
        for written in ["q", "\x1b]66;w=1;q\x07"] {
            let state = run(&format!(
                "\x1b[2;1H  CDEFGHIJ\x1b[1;1H\x1b]66;s=2;x\x07\x1b[?69h\x1b[3;7s\
                 {decawm}\x1b[2;1H{INSERT}{written}"
            ));
            let case = format!("{decawm:?} {written:?}");
            let buffer = state.handler.buffer();

            for row in 0..2 {
                let cells = buffer.rows()[row_index(&state, row)].cells();
                assert!(cells[0].multicell().is_some(), "{case}: row {row}");
                assert!(cells[1].multicell().is_some(), "{case}: row {row}");
            }

            let after_block: String = buffer.rows()[row_index(&state, 1)].cells()[2..]
                .iter()
                .map(|cell| cell.into_utf8(buffer.clusters()))
                .collect();
            assert_eq!(after_block, "qCDEFHIJ", "{case}");
            assert_eq!(cursor(&state), (3, 1), "{case}");
        }
    }
}

#[test]
fn a_wide_character_that_can_never_fit_shifts_nothing() {
    // A double-width row on a two-column screen shows one column.
    for autowrap in ["\x1b[?7h", "\x1b[?7l"] {
        let mut state = make_state();
        state.set_win_size(2, ROWS, 8, 16);
        feed(
            &mut state,
            &format!("AB\x1b[1;1H\x1b#6{autowrap}{INSERT}中"),
        );
        assert_eq!(row_text(&state, 0), "AB");
        assert_eq!(row_text(&state, 1), "");
        assert_eq!(cursor(&state), (0, 0));
    }
}

#[test]
fn a_repeat_in_insert_mode_shifts_the_row() {
    let state = run(&format!("abcdef\x1b[1;2H{INSERT}x\x1b[3b"));
    assert_eq!(row_text(&state, 0), "axxxxbcdef");
    assert_eq!(cursor(&state), (5, 0));
}

#[test]
fn a_repeat_in_replace_mode_overwrites() {
    let state = run("abcdef\x1b[1;2Hx\x1b[3b");
    assert_eq!(row_text(&state, 0), "axxxxf");
    assert_eq!(cursor(&state), (5, 0));
}

/// A row's cells (`+` for a continuation) and join.
type RowPicture = (Vec<String>, RowJoin);

/// Every row, scrollback included, with the cursor and its wrap state.
fn picture(state: &TerminalState) -> (Vec<RowPicture>, (usize, usize), WrapState) {
    let buffer = state.handler.buffer();
    let rows = buffer
        .rows()
        .iter()
        .map(|row| {
            let cells = row
                .cells()
                .iter()
                .map(|cell| {
                    if cell.is_continuation() {
                        "+".to_string()
                    } else {
                        cell.into_utf8(buffer.clusters())
                    }
                })
                .collect();
            (cells, row.join)
        })
        .collect();
    (rows, cursor(state), buffer.wrap_state())
}

/// Writing `character` once and repeating it `repeats` times in insert mode,
/// over rows that already hold text, must match typing it `repeats + 1` times.
fn assert_repeat_matches_typing(character: &str, repeats: usize) {
    for decawm in ["\x1b[?7h", "\x1b[?7l"] {
        let setup = format!(
            "abcdefgh\x1b[2;1HSECOND\x1b[3;1HTHIRD\x1b[4;1HFOURTH\x1b[1;4H{decawm}{INSERT}"
        );
        let repeated = run(&format!("{setup}{character}\x1b[{repeats}b"));
        let typed = run(&format!("{setup}{}", character.repeat(repeats + 1)));
        assert_eq!(
            picture(&repeated),
            picture(&typed),
            "{decawm:?} {character:?} repeated {repeats} times"
        );
    }
}

#[test]
fn a_narrow_repeat_over_several_rows_matches_typing() {
    assert_repeat_matches_typing("x", 24);
}

#[test]
fn a_wide_repeat_over_several_rows_matches_typing() {
    assert_repeat_matches_typing("中", 12);
}

#[test]
fn a_repeat_longer_than_the_screen_matches_typing() {
    assert_repeat_matches_typing("x", 300);
    assert_repeat_matches_typing("中", 300);
}

#[test]
fn a_repeat_on_a_full_double_width_row_without_autowrap_matches_typing() {
    // One repeat leaves the old text on the row; the longer ones push it off.
    let setup = format!("\x1b#6abcde\x1b[1;2H\x1b[?7l{INSERT}");
    for character in ["x", "中"] {
        for repeats in [1, 255, 256, 257, 300] {
            let repeated = run(&format!("{setup}{character}\x1b[{repeats}b"));
            let typed = run(&format!("{setup}{}", character.repeat(repeats + 1)));
            assert_eq!(
                picture(&repeated),
                picture(&typed),
                "{character:?} repeated {repeats} times"
            );
        }
    }
}
