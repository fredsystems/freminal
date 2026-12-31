// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! SGR 0 and an OSC 8 hyperlink.
//!
//! A hyperlink is not part of the rendition SGR 0 resets: it ends at
//! `OSC 8 ; ;` and nowhere else on the SGR path. DECSTR and RIS reset the
//! whole format, hyperlink included.

use freminal_common::buffer_states::cursor::StateColors;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::text_attributes::TextAttributes;
use freminal_terminal_emulator::ansi::FreminalAnsiParser;
use freminal_terminal_emulator::terminal_handler::TerminalHandler;

const URL: &str = "http://example.com";
const OPEN: &str = "\x1b]8;;http://example.com\x1b\\";
const CLOSE: &str = "\x1b]8;;\x1b\\";

/// The URL carried by each of the first `text.len()` cells after `input`
/// (`None` where a cell has no link).
fn links_after(input: &str, text: &str) -> Vec<Option<String>> {
    let mut handler = TerminalHandler::new(40, 4);
    let mut parser = FreminalAnsiParser::default();
    handler.process_outputs(&parser.push(input.as_bytes()));
    let (chars, tags, _, _) = handler.buffer_mut().visible_as_tchars_and_tags(0);
    let shown: String = chars
        .iter()
        .take(text.len())
        .map(|c| match c {
            TChar::Ascii(byte) => char::from(*byte),
            other => panic!("unexpected cell {other:?}"),
        })
        .collect();
    assert_eq!(shown, text, "the cells hold the written text");
    (0..text.len())
        .map(|index| {
            tags.iter()
                .find(|tag| tag.start <= index && index < tag.end)
                .and_then(|tag| tag.url.as_ref().map(|url| url.url.clone()))
        })
        .collect()
}

const LINK: Option<&str> = Some(URL);

fn assert_links(actual: &[Option<String>], expected: &[Option<&str>]) {
    let actual: Vec<Option<&str>> = actual.iter().map(Option::as_deref).collect();
    assert_eq!(actual, expected);
}

#[test]
fn sgr_0_does_not_end_a_hyperlink_only_osc_8_does() {
    let input = format!("{OPEN}a\x1b[0mb{CLOSE}c");
    assert_links(&links_after(&input, "abc"), &[LINK, LINK, None]);
}

#[test]
fn a_bare_csi_m_does_not_end_a_hyperlink() {
    let input = format!("{OPEN}a\x1b[mb{CLOSE}c");
    assert_links(&links_after(&input, "abc"), &[LINK, LINK, None]);
}

#[test]
fn sgr_0_still_resets_the_rendition_under_a_hyperlink() {
    let mut handler = TerminalHandler::new(40, 4);
    let mut parser = FreminalAnsiParser::default();
    handler.process_outputs(&parser.push(format!("{OPEN}\x1b[1;31m").as_bytes()));
    handler.process_outputs(&parser.push(b"\x1b[0m"));
    let format = handler.current_format();
    assert_eq!(format.attributes, TextAttributes::default());
    assert_eq!(format.colors, StateColors::default());
    assert!(format.url.is_some(), "the link is still open");
}

#[test]
fn a_soft_reset_ends_a_hyperlink() {
    let input = format!("{OPEN}a\x1b[!pb");
    assert_links(&links_after(&input, "ab"), &[LINK, None]);
}

#[test]
fn a_full_reset_ends_a_hyperlink() {
    let input = format!("{OPEN}a\x1bcb");
    assert_links(&links_after(&input, "b"), &[None]);
}

#[test]
fn deccara_sgr_0_leaves_a_hyperlink_on_the_cells() {
    // `CSI 1;1;1;2 ; 1 $ r` bolds the first two cells, then `0` resets them.
    let input = format!("{OPEN}ab{CLOSE}\x1b[1;1;1;2;1$r\x1b[1;1;1;2;0$r");
    assert_links(&links_after(&input, "ab"), &[LINK, LINK]);
}

/// A URI over the link limit ends the link before it. A sequence over the
/// parser's own limit is dropped whole, so it does not.
#[test]
fn an_over_long_uri_ends_the_link_unless_the_whole_sequence_is_dropped() {
    let over = |bytes: usize| format!("\x1b]8;;{}\x1b\\", "u".repeat(bytes));
    let input = format!("{OPEN}a{}b", over(9_000));
    assert_links(&links_after(&input, "ab"), &[LINK, None]);
    let input = format!("{OPEN}a{}b", over(1_100_000));
    assert_links(&links_after(&input, "ab"), &[LINK, LINK]);
}
