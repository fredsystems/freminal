// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Handler-level tests for what DECSC / DECRC save and restore, and what DECRC
//! does when nothing was saved.
//!
//! The reference is xterm's `CursorSave2` / `CursorRestoreFlags` (`cursor.c`):
//! DECSC saves the position, the SGR rendition, DECOM and the character set,
//! one slot per screen, and DECRC with an empty slot behaves as if a default
//! cursor at home had been saved.  Everything is driven through raw bytes,
//! exactly as the PTY thread does.

use freminal_buffer::buffer::WrapState;
use freminal_buffer::cell::Cell;
use freminal_common::buffer_states::{
    fonts::{
        BlinkState, FontWeight, Framing, IdeogramOverline, IdeogramStress, IdeogramUnderline,
        Overline, Subscript, Superscript,
    },
    format_tag::FormatTag,
    modes::decom::Decom,
};
use freminal_common::colors::TerminalColor;
use freminal_terminal_emulator::ansi::FreminalAnsiParser;
use freminal_terminal_emulator::terminal_handler::TerminalHandler;

/// Feed raw bytes through the parser into the handler.
fn feed(handler: &mut TerminalHandler, bytes: &str) {
    let mut parser = FreminalAnsiParser::default();
    let outputs = parser.push(bytes.as_bytes());
    handler.process_outputs(&outputs);
}

/// The cursor's 0-based `(x, y)` screen position.
fn pos(handler: &TerminalHandler) -> (usize, usize) {
    let p = handler.buffer().cursor_screen_pos();
    (p.x, p.y)
}

/// The cell at 0-based screen `(x, y)` of the active screen.
// Test helper; not a #[test] fn, so clippy.toml's allow-*-in-tests does not cover it.
#[allow(clippy::expect_used)]
fn cell_at(handler: &TerminalHandler, x: usize, y: usize) -> Cell {
    let rows = handler.buffer().visible_rows(0);
    let row = rows.get(y).expect("row exists");
    row.cells().get(x).expect("cell exists").clone()
}

/// The text of the cell at 0-based screen `(x, y)` of the active screen.
fn text_at(handler: &TerminalHandler, x: usize, y: usize) -> String {
    cell_at(handler, x, y).into_utf8(handler.buffer().clusters())
}

#[test]
fn decrc_restores_the_saved_sgr_rendition() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, "\x1b[1;31m\x1b7\x1b[0m\x1b8X");

    let cell = cell_at(&h, 0, 0);
    assert_eq!(cell.into_utf8(h.buffer().clusters()), "X");
    assert_eq!(cell.tag().attributes.font_weight(), FontWeight::Bold);
    assert_eq!(cell.tag().colors.color, TerminalColor::Red);
}

#[test]
fn decrc_writes_over_earlier_text_with_the_restored_rendition() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, "\x1b[1;31m\x1b7\x1b[0mA\x1b8B");

    let plain = cell_at(&h, 0, 0);
    assert_eq!(plain.into_utf8(h.buffer().clusters()), "B");
    assert_eq!(
        plain.tag().attributes.font_weight(),
        FontWeight::Bold,
        "B overwrote A at the restored position with the restored rendition"
    );
}

#[test]
fn decom_survives_decsc_decrc_without_homing() {
    let mut h = TerminalHandler::new(80, 24);
    // Margins rows 3..10, DECOM on, move inside the region, DECSC.
    feed(&mut h, "\x1b[3;10r\x1b[?6h\x1b[2;5H");
    assert_eq!(h.buffer().is_decom_enabled(), Decom::OriginMode);
    let saved = pos(&h);
    assert_eq!(saved, (4, 3), "row 2 of the region is screen row 3");
    feed(&mut h, "\x1b7");

    // DECOM off homes the cursor; DECRC must bring both back.
    feed(&mut h, "\x1b[?6l");
    assert_eq!(h.buffer().is_decom_enabled(), Decom::NormalCursor);
    assert_eq!(pos(&h), (0, 0));
    feed(&mut h, "\x1b8");

    assert_eq!(h.buffer().is_decom_enabled(), Decom::OriginMode);
    assert_eq!(pos(&h), saved, "DECRC must not home the cursor");

    // And DECOM is observably on: CUP 1;1 lands on the top margin.
    feed(&mut h, "\x1b[1;1H");
    assert_eq!(pos(&h), (0, 2));
}

#[test]
fn decrc_turns_decom_off_when_it_was_off_at_the_save() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, "\x1b[3;10r\x1b[5;5H\x1b7\x1b[?6h");
    assert_eq!(h.buffer().is_decom_enabled(), Decom::OriginMode);
    feed(&mut h, "\x1b8");
    assert_eq!(h.buffer().is_decom_enabled(), Decom::NormalCursor);
    assert_eq!(pos(&h), (4, 4));
}

#[test]
fn decrc_with_nothing_saved_homes_and_resets_sgr_and_charset() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, "\x1b[11;6H\x1b[1;31m\x1b(0");
    assert_eq!(pos(&h), (5, 10));
    assert!(!h.has_saved_cursor(), "precondition: nothing saved");

    feed(&mut h, "\x1b8");
    assert_eq!(pos(&h), (0, 0), "DECRC with no save homes the cursor");
    assert_eq!(*h.current_format(), FormatTag::default());

    feed(&mut h, "q");
    let cell = cell_at(&h, 0, 0);
    assert_eq!(
        cell.into_utf8(h.buffer().clusters()),
        "q",
        "the charset is reset, not DEC line"
    );
    assert_eq!(cell.tag().attributes.font_weight(), FontWeight::Normal);
    assert_eq!(cell.tag().colors.color, TerminalColor::Default);
}

#[test]
fn decrc_with_nothing_saved_turns_decom_off() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, "\x1b[3;10r\x1b[?6h\x1b[2;5H\x1b8");
    assert_eq!(h.buffer().is_decom_enabled(), Decom::NormalCursor);
    assert_eq!(pos(&h), (0, 0));
}

#[test]
fn decrc_on_a_fresh_alternate_screen_homes_even_though_the_primary_saved() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, "\x1b[3;4H\x1b[1;31m\x1b7");
    feed(&mut h, "\x1b[?47h\x1b[9;9H\x1b[0m");
    assert!(h.is_alternate_screen());
    assert!(!h.has_saved_cursor(), "the alternate slot is empty");

    feed(&mut h, "\x1b8");
    assert_eq!(pos(&h), (0, 0), "no save on this screen: home");
    assert_eq!(
        *h.current_format(),
        FormatTag::default(),
        "the primary's bold red is not the alternate's"
    );

    // The primary slot is untouched.
    feed(&mut h, "\x1b[?47l\x1b8");
    assert_eq!(pos(&h), (3, 2));
    assert_eq!(
        h.current_format().attributes.font_weight(),
        FontWeight::Bold
    );
}

#[test]
fn mode_1049_round_trip_restores_the_sgr_saved_at_entry() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, "\x1b[1m\x1b[?1049h\x1b[0m\x1b[?1049lY");

    assert!(!h.is_alternate_screen());
    let cell = cell_at(&h, 0, 0);
    assert_eq!(cell.into_utf8(h.buffer().clusters()), "Y");
    assert_eq!(cell.tag().attributes.font_weight(), FontWeight::Bold);
}

#[test]
fn decstr_then_decrc_restores_default_rendition_at_home() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, "\x1b[5;5H\x1b[1;31m\x1b7\x1b[10;10H\x1b[1m\x1b[!p");
    feed(&mut h, "\x1b8");
    assert_eq!(pos(&h), (0, 0));
    assert_eq!(*h.current_format(), FormatTag::default());
}

/// An open OSC 8 hyperlink is not part of the DECSC state (xterm saves none,
/// kitty keeps it on the screen, Ghostty's saved cursor has none): DECRC keeps
/// the hyperlink that is live when it runs, in both directions.
#[test]
fn decrc_keeps_the_live_hyperlink() {
    // Saved without a link, restored while one is open: the link stays open.
    let mut handler = TerminalHandler::new(80, 24);
    feed(&mut handler, "\x1b7\x1b]8;;https://example.com\x1b\\\x1b8");
    assert!(
        handler.current_format().url.is_some(),
        "DECRC must not close a hyperlink opened after the save"
    );

    // Saved inside a link, restored after it closed: no link is resurrected.
    let mut handler = TerminalHandler::new(80, 24);
    feed(
        &mut handler,
        "\x1b]8;;https://example.com\x1b\\\x1b7\x1b]8;;\x1b\\\x1b8",
    );
    assert!(
        handler.current_format().url.is_none(),
        "DECRC must not reopen a hyperlink that was closed after the save"
    );
}

/// DECSC saves the pending-wrap flag and DECRC restores it
/// (xterm `CursorSave` / `CursorRestore` keep `do_wrap`), so the next printed
/// character wraps instead of overwriting the last column. Covers all three
/// save paths: `ESC 7`, `CSI s`, and `?1048`.
#[test]
fn decrc_restores_pending_wrap_on_every_save_path() {
    for (label, save, restore) in [
        ("DECSC", "\x1b7", "\x1b8"),
        ("SCOSC", "\x1b[s", "\x1b[u"),
        ("?1048", "\x1b[?1048h", "\x1b[?1048l"),
    ] {
        let mut h = TerminalHandler::new(10, 5);
        feed(&mut h, "abcdefghij");
        feed(&mut h, save);
        feed(&mut h, "\x1b[4;1H");
        feed(&mut h, restore);
        feed(&mut h, "K");

        assert_eq!(pos(&h), (1, 1), "{label}: K wrapped to row 1");
        assert_eq!(text_at(&h, 0, 1), "K", "{label}");
        assert_eq!(text_at(&h, 9, 0), "j", "{label}: j not overwritten");
    }
}

#[test]
fn decrc_restores_pending_wrap_across_mode_1049() {
    let mut h = TerminalHandler::new(10, 5);
    feed(&mut h, "abcdefghij\x1b[?1049h\x1b[2;2Hxyz\x1b[?1049l");
    feed(&mut h, "K");

    assert_eq!(pos(&h), (1, 1), "K wrapped after leaving 1049");
    assert_eq!(text_at(&h, 0, 1), "K");
    assert_eq!(text_at(&h, 9, 0), "j");
}

#[test]
fn decrc_without_pending_wrap_overwrites_the_last_column() {
    for (label, save, restore) in [
        ("DECSC", "\x1b7", "\x1b8"),
        ("SCOSC", "\x1b[s", "\x1b[u"),
        ("?1048", "\x1b[?1048h", "\x1b[?1048l"),
    ] {
        let mut h = TerminalHandler::new(10, 5);
        feed(&mut h, "abcdefghi");
        feed(&mut h, save);
        feed(&mut h, "\x1b[4;1H");
        feed(&mut h, restore);
        feed(&mut h, "K");

        assert_eq!(text_at(&h, 9, 0), "K", "{label}");
        assert_eq!(pos(&h).1, 0, "{label}: no wrap");
    }
}

#[test]
fn decrc_after_a_narrowing_resize_keeps_pending_wrap_on_the_reflowed_cell() {
    let mut h = TerminalHandler::new(10, 5);
    feed(&mut h, "abcdefghij\x1b7\x1b[4;1H");
    h.handle_resize(5, 5, 0, 0);
    feed(&mut h, "\x1b8");

    // The saved 'j' reflowed to the last column of the second row, so the
    // cursor is still on it, with the wrap pending.
    let row = pos(&h).1;
    assert_eq!(text_at(&h, 4, row), "j");
    assert_eq!(pos(&h).0, 4, "pending wrap at the new right edge");
    assert_eq!(h.buffer().wrap_state(), WrapState::Pending);

    feed(&mut h, "K");
    assert_eq!(pos(&h).1, row + 1, "the print wrapped");
    assert_eq!(text_at(&h, 0, row + 1), "K");
}

#[test]
fn decrc_after_a_widening_resize_continues_after_the_saved_character() {
    let mut h = TerminalHandler::new(10, 5);
    feed(&mut h, "abcdefghij\x1b7\x1b[4;1H");
    h.handle_resize(20, 5, 0, 0);
    feed(&mut h, "\x1b8");

    assert_eq!(pos(&h), (10, 0), "the column after 'j'");
    feed(&mut h, "K");
    assert_eq!(text_at(&h, 10, 0), "K", "no wrap");
}

#[test]
fn mode_1049_leave_after_a_resize_restores_onto_the_saved_text() {
    // The classic case: `?1049h`, resize the window, `?1049l`.
    let mut h = TerminalHandler::new(20, 4);
    for i in 0..10 {
        feed(&mut h, &format!("row {i}\r\n"));
    }
    feed(&mut h, "\x1b[2;3H");
    let saved_row = pos(&h).1;
    assert_eq!(text_at(&h, 0, saved_row), "r");
    feed(&mut h, "\x1b[?1049h");
    assert!(h.is_alternate_screen());

    h.handle_resize(20, 8, 0, 0);
    feed(&mut h, "\x1b[?1049l");

    assert!(!h.is_alternate_screen());
    assert_eq!(pos(&h).0, 2);
    let row = pos(&h).1;
    let text: String = (0..5).map(|x| text_at(&h, x, row)).collect();
    assert_eq!(text, "row 8", "the cursor is on the row it was saved on");
}

/// Set 53;51;61;64;73 plus 74 and slow blink, so every new field and blink
/// carry a non-default value.
const SET_NEW_ATTRIBUTES: &str = "\x1b[53;51;61;62;64;73;74;5m";

/// The decorations and blink the current format carries, as the new fields.
fn assert_new_attributes_set(format: &FormatTag) {
    let d = format.attributes.decorations();
    assert_eq!(d.overline(), Overline::On);
    assert_eq!(d.framing(), Framing::Framed);
    assert_eq!(d.ideogram_underline(), IdeogramUnderline::Double);
    assert_eq!(d.ideogram_overline(), IdeogramOverline::Single);
    assert_eq!(d.ideogram_stress(), IdeogramStress::Marked);
    assert_eq!(d.superscript(), Superscript::On);
    assert_eq!(d.subscript(), Subscript::On);
    assert_eq!(format.attributes.blink(), BlinkState::Slow);
}

#[test]
fn decrc_restores_the_new_sgr_attributes_after_sgr_0() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, SET_NEW_ATTRIBUTES);
    feed(&mut h, "\x1b7\x1b[0m");
    assert_eq!(*h.current_format(), FormatTag::default());

    feed(&mut h, "\x1b8X");
    assert_new_attributes_set(h.current_format());
    // The restored rendition is what the next printed cell carries.
    assert_new_attributes_set(cell_at(&h, 0, 0).tag());
}

#[test]
fn mode_1049_round_trip_restores_the_new_sgr_attributes() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, SET_NEW_ATTRIBUTES);
    feed(&mut h, "\x1b[?1049h\x1b[0m\x1b[?1049lY");
    assert!(!h.is_alternate_screen());
    assert_new_attributes_set(h.current_format());
    assert_new_attributes_set(cell_at(&h, 0, 0).tag());
}

#[test]
fn mode_1048_round_trip_restores_the_new_sgr_attributes() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, SET_NEW_ATTRIBUTES);
    feed(&mut h, "\x1b[?1048h\x1b[0m\x1b[?1048l");
    assert_new_attributes_set(h.current_format());
}

#[test]
fn decstr_and_ris_clear_the_new_sgr_attributes() {
    let mut h = TerminalHandler::new(80, 24);
    feed(&mut h, SET_NEW_ATTRIBUTES);
    feed(&mut h, "\x1b[!p");
    assert_eq!(*h.current_format(), FormatTag::default());

    feed(&mut h, SET_NEW_ATTRIBUTES);
    feed(&mut h, "\x1b7\x1bc\x1b8");
    assert_eq!(*h.current_format(), FormatTag::default());
}

#[test]
fn decstr_from_a_pending_wrap_keeps_the_wrap_so_the_next_print_wraps() {
    let mut h = TerminalHandler::new(10, 5);
    feed(&mut h, "abcdefghij");
    assert_eq!(pos(&h), (9, 0));

    feed(&mut h, "\x1b[!pK");

    assert_eq!(text_at(&h, 9, 0), "j", "the last column is not overwritten");
    assert_eq!(text_at(&h, 0, 1), "K", "the print wrapped");
    assert_eq!(pos(&h), (1, 1));
}

#[test]
fn decstr_then_decrc_puts_the_cursor_home_without_a_pending_wrap() {
    let mut h = TerminalHandler::new(10, 5);
    feed(&mut h, "abcdefghij");

    feed(&mut h, "\x1b[!p\x1b8K");

    assert_eq!(text_at(&h, 0, 0), "K", "written at the home position");
    assert_eq!(text_at(&h, 1, 0), "b", "the rest of the row is untouched");
    assert_eq!(pos(&h), (1, 0), "the print did not wrap");
}

#[test]
fn decstr_from_a_settled_cursor_leaves_the_cursor_where_it_is() {
    let mut h = TerminalHandler::new(10, 5);
    feed(&mut h, "\x1b[3;4H\x1b[!p");
    assert_eq!(pos(&h), (3, 2));
    feed(&mut h, "K");
    assert_eq!(text_at(&h, 3, 2), "K");
}

#[test]
fn ht_from_a_pending_wrap_leaves_it_pending_so_the_next_print_wraps() {
    let mut h = TerminalHandler::new(10, 5);
    feed(&mut h, "abcdefghij\tK");
    assert_eq!(text_at(&h, 9, 0), "j");
    assert_eq!(text_at(&h, 0, 1), "K", "the tab did not clear the wrap");
}

#[test]
fn el_0_and_ech_from_a_pending_wrap_settle_it_so_the_next_print_overwrites() {
    for erase in ["\x1b[K", "\x1b[X"] {
        let mut h = TerminalHandler::new(10, 5);
        feed(&mut h, "abcdefghij");
        feed(&mut h, erase);
        feed(&mut h, "K");
        assert_eq!(text_at(&h, 9, 0), "K", "{erase:?}");
        assert_eq!(pos(&h).1, 0, "{erase:?}: no wrap");
    }
}

#[test]
fn el_1_and_el_2_from_a_pending_wrap_keep_it_so_the_next_print_wraps() {
    for erase in ["\x1b[1K", "\x1b[2K"] {
        let mut h = TerminalHandler::new(10, 5);
        feed(&mut h, "abcdefghij");
        feed(&mut h, erase);
        feed(&mut h, "K");
        assert_eq!(text_at(&h, 0, 1), "K", "{erase:?}");
    }
}
