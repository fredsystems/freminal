// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the screen alignment test (`ESC # 8`, DECALN) resets, end to end
//! through the parser.
//!
//! xterm's `CASE_DECALN` (`charproc.c`) clears origin mode and the wrap flag,
//! resets the rendition (`resetRendition`), the top/bottom and left/right
//! margins (`resetMargins`) and the line sizes (`xterm_ResetDouble`), homes the
//! cursor and fills the screen with `E`. The VT510 DECALN page: "DECALN sets
//! the margins to the extremes of the page, and moves the cursor to the home
//! position." The colours are kept; xterm's direct-colour flag side effect is
//! not copied.

use crossbeam_channel::Receiver;
use freminal_buffer::row::LineWidth;
use freminal_common::buffer_states::cursor::ReverseVideo;
use freminal_common::buffer_states::fonts::{BlinkState, FontDecorationFlags, FontWeight};
use freminal_common::buffer_states::text_attributes::TextAttributes;
use freminal_common::colors::TerminalColor;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 4;

fn run(stream: &[u8]) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    state.handle_incoming_data(stream);
    (state, rx)
}

const fn screen_start(state: &TerminalState) -> usize {
    let buffer = state.handler.buffer();
    buffer.rows().len().saturating_sub(buffer.terminal_height())
}

fn row_text(state: &TerminalState, row: usize) -> String {
    let buffer = state.handler.buffer();
    let start = screen_start(state);
    (0..buffer.terminal_width())
        .map(|col| {
            buffer
                .rows()
                .get(start + row)
                .and_then(|r| r.cells().get(col))
                .map_or_else(|| " ".to_string(), |cell| cell.into_utf8(buffer.clusters()))
        })
        .collect()
}

/// Every byte the terminal has written back so far.
fn replies(rx: &Receiver<PtyWrite>) -> Vec<u8> {
    rx.try_iter()
        .filter_map(|w| match w {
            PtyWrite::Write(bytes) => Some(bytes),
            _ => None,
        })
        .flatten()
        .collect()
}

#[test]
fn every_screen_row_becomes_single_width() {
    let (state, _rx) = run(b"\x1b#6\r\n\x1b#3\r\n\x1b#4\r\n\x1b#6\x1b#8");
    let buffer = state.handler.buffer();
    let start = screen_start(&state);
    for row in 0..ROWS {
        assert_eq!(
            buffer.rows()[start + row].line_width,
            LineWidth::Normal,
            "row {row}"
        );
    }
}

#[test]
fn the_screen_is_still_filled_with_e_and_the_cursor_is_home() {
    let (state, _rx) = run(b"abc\r\n\x1b[3;5H\x1b#8");
    for row in 0..ROWS {
        assert_eq!(row_text(&state, row), "EEEEEEEEEE", "row {row}");
    }
    let pos = state.handler.buffer().cursor_screen_pos();
    assert_eq!((pos.x, pos.y), (0, 0));
}

#[test]
fn margins_go_back_to_the_screen_edges_and_text_wraps_at_the_right_edge() {
    let (state, _rx) = run(b"\x1b[?69h\x1b[3;6s\x1b#8\x1b[1;1H0123456789AB");
    assert_eq!(state.handler.buffer().left_right_margins(), (0, COLS - 1));
    assert_eq!(row_text(&state, 0), "0123456789");
    assert_eq!(row_text(&state, 1), "ABEEEEEEEE");
}

#[test]
fn origin_mode_is_cleared_and_reports_reset() {
    let (state, rx) = run(b"\x1b[2;3r\x1b[?6h\x1b#8\x1b[?6$p");
    assert_eq!(
        state.handler.buffer().is_decom_enabled(),
        freminal_common::buffer_states::modes::decom::Decom::NormalCursor
    );
    assert_eq!(replies(&rx), b"\x1b[?6;2$y");
}

#[test]
fn after_decaln_cup_addresses_the_screen_not_the_old_region() {
    let (state, _rx) = run(b"\x1b[3;4r\x1b[?6h\x1b#8\x1b[2;2HX");
    assert_eq!(row_text(&state, 1), "EXEEEEEEEE");
}

#[test]
fn a_pending_wrap_is_cleared() {
    let (state, _rx) = run(b"abcdefghij\x1b#8Z");
    assert_eq!(row_text(&state, 0), "ZEEEEEEEEE");
    assert_eq!(row_text(&state, 1), "EEEEEEEEEE");
}

#[test]
fn the_rendition_is_cleared_and_the_colours_are_kept() {
    // Bold, faint, italic, curly underline, slow blink, reverse, strikethrough,
    // a 24-bit foreground, an indexed background and an indexed underline colour.
    let (state, _rx) = run(b"\x1b[1;2;3;4:3;5;7;9;38;2;10;20;30;48;5;100;58;5;7m\x1b#8\x1b[1;1HZ");
    let format = state.handler.current_format();
    assert_eq!(format.attributes.font_weight(), FontWeight::Normal);
    assert_eq!(
        format.attributes.decorations(),
        FontDecorationFlags::empty()
    );
    assert_eq!(format.attributes.blink(), BlinkState::None);
    assert_eq!(format.colors.reverse_video, ReverseVideo::Off);
    assert_eq!(format.colors.color, TerminalColor::Custom(10, 20, 30));
    assert_eq!(
        format.colors.background_color,
        TerminalColor::PaletteIndex(100)
    );
    assert_eq!(
        format.colors.underline_color,
        TerminalColor::PaletteIndex(7)
    );

    // The text written afterwards carries the same.
    let buffer = state.handler.buffer();
    let start = screen_start(&state);
    let cell = &buffer.rows()[start].cells()[0];
    assert_eq!(cell.tag(), format);
}

#[test]
fn a_rapid_blink_is_cleared_too() {
    let (state, _rx) = run(b"\x1b[6m\x1b#8");
    assert_eq!(
        state.handler.current_format().attributes.blink(),
        BlinkState::None
    );
}

#[test]
fn overline_framing_ideogram_and_script_attributes_are_cleared_too() {
    // Overline, encircled, ideogram double underline, ideogram overline,
    // stress marking, superscript and subscript, with a palette foreground.
    let (state, _rx) = run(b"\x1b[53;52;61;62;64;73;74;38;5;100m\x1b#8");
    let format = state.handler.current_format();
    assert_eq!(format.attributes, TextAttributes::DEFAULT);
    assert_eq!(format.colors.color, TerminalColor::PaletteIndex(100));
}

#[test]
fn the_hyperlink_is_not_a_rendition_attribute_and_is_kept() {
    let (state, _rx) = run(b"\x1b]8;;http://example.com\x1b\\\x1b#8");
    assert!(state.handler.current_format().url.is_some());
}
