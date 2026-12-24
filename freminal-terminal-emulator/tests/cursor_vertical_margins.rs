// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! CUU, CUD, CNL and CPL against the scroll margins.
//!
//! The expected rows are what xterm's `cursor.c` computes, which the VT510
//! descriptions of CUU and CUD match:
//!
//! ```text
//! CursorDown: max = (cur_row > bot_marg ? max_row : bot_marg); next = min(cur_row + n, max)
//! CursorUp:   min = (cur_row < top_marg ? 0 : top_marg);       next = max(cur_row - n, min)
//! ```
//!
//! CNL and CPL are `CursorDown` and `CursorUp` followed by a carriage return
//! (`CursorNextLine`, `CursorPrevLine`). Whether DECOM is set does not enter
//! into it, only where the cursor is.
//!
//! The screen is 24 rows; the region is rows 5 to 10 (1-based).

use freminal_terminal_emulator::ansi::FreminalAnsiParser;
use freminal_terminal_emulator::terminal_handler::TerminalHandler;

const REGION: &[u8] = b"\x1b[5;10r";

/// 1-based `(row, column)` of the cursor after `bytes`, starting from a
/// terminal with region 5 to 10, the cursor at row `from`, column 7.
fn after(from: usize, bytes: &str) -> (usize, usize) {
    let mut handler = TerminalHandler::new(80, 24);
    let mut parser = FreminalAnsiParser::default();
    let setup = [
        REGION,
        format!("\x1b[{from};7H").as_bytes(),
        bytes.as_bytes(),
    ]
    .concat();
    handler.process_outputs(&parser.push(&setup));
    let pos = handler.cursor_pos();
    (pos.y + 1, pos.x + 1)
}

#[test]
fn cuu_stops_at_the_top_margin_from_inside_the_region() {
    assert_eq!(after(8, "\x1b[20A").0, 5);
    assert_eq!(after(8, "\x1b[2A").0, 6);
}

#[test]
fn cud_stops_at_the_bottom_margin_from_inside_the_region() {
    assert_eq!(after(7, "\x1b[20B").0, 10);
    assert_eq!(after(7, "\x1b[2B").0, 9);
}

#[test]
fn cud_from_above_the_region_stops_at_the_bottom_margin() {
    assert_eq!(after(3, "\x1b[20B").0, 10);
    assert_eq!(after(3, "\x1b[1B").0, 4);
}

#[test]
fn cuu_from_below_the_region_stops_at_the_top_margin() {
    assert_eq!(after(12, "\x1b[20A").0, 5);
}

#[test]
fn cuu_from_above_the_region_stops_at_the_first_row() {
    assert_eq!(after(3, "\x1b[20A").0, 1);
}

#[test]
fn cud_from_below_the_region_stops_at_the_last_row() {
    assert_eq!(after(12, "\x1b[20B").0, 24);
}

#[test]
fn the_margin_rows_themselves_are_stops() {
    assert_eq!(after(5, "\x1b[A").0, 5);
    assert_eq!(after(10, "\x1b[B").0, 10);
}

#[test]
fn cnl_follows_cud_and_returns_to_column_one() {
    assert_eq!(after(7, "\x1b[20E"), (10, 1));
    assert_eq!(after(3, "\x1b[20E"), (10, 1));
    assert_eq!(after(12, "\x1b[20E"), (24, 1));
}

#[test]
fn cpl_follows_cuu_and_returns_to_column_one() {
    assert_eq!(after(8, "\x1b[20F"), (5, 1));
    assert_eq!(after(12, "\x1b[20F"), (5, 1));
    assert_eq!(after(3, "\x1b[20F"), (1, 1));
}

#[test]
fn origin_mode_does_not_change_the_rule() {
    // DECOM moves the home of CUP, not where CUU and CUD stop.
    let mut handler = TerminalHandler::new(80, 24);
    let mut parser = FreminalAnsiParser::default();
    handler.process_outputs(&parser.push(b"\x1b[5;10r\x1b[?6h\x1b[3;1H\x1b[20B"));
    assert_eq!(handler.cursor_pos().y + 1, 10);
    handler.process_outputs(&parser.push(b"\x1b[20A"));
    assert_eq!(handler.cursor_pos().y + 1, 5);
}

#[test]
fn a_move_that_stops_at_a_margin_still_clears_the_pending_wrap() {
    let mut handler = TerminalHandler::new(10, 24);
    let mut parser = FreminalAnsiParser::default();
    // Fill row 10 (the bottom margin) so the cursor holds a pending wrap, then
    // CUD against the margin and write. With the wrap cleared the character
    // overwrites the last column; with it kept the line would wrap and scroll.
    handler.process_outputs(&parser.push(b"\x1b[5;10r\x1b[10;1HAAAAAAAAAA\x1b[BZ"));
    let pos = handler.cursor_pos();
    assert_eq!((pos.y + 1, pos.x + 1), (10, 10));
}
