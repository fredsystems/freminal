// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: the limits on how much text is searched for URLs.
//!
//! A URL or a row past its limit has no detected links. A wrapped line past its
//! limit has none when a URL may run from one of its rows into the next. No URL
//! is shortened to fit.

use freminal_common::buffer_states::{
    cell_width::WidthSource, modes::irm::Irm, tchar::TChar, text_sizing::TextSizing,
    url::MAX_DETECTED_URL_BYTES,
};

use crate::buffer::{Buffer, MulticellBlock};
use crate::row::RowJoin;
use crate::url_detect::{MAX_ROW_SCAN_BYTES, MAX_WRAPPED_LINE_SCAN_BYTES, find_urls_bytes};

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(TChar::from).collect()
}

/// `https://x` padded with `a` to `len` bytes.
fn url_of(len: usize) -> String {
    format!("{:a<len$}", "https://x")
}

/// The distinct detected URLs of the visible rows, in order.
fn links(buf: &mut Buffer) -> Vec<String> {
    let (_chars, tags, _offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
    let mut links: Vec<String> = url_indices
        .iter()
        .filter_map(|&index| tags[index].url.as_ref().map(|url| url.url.clone()))
        .collect();
    links.dedup();
    links
}

/// Write `s` as text sizing blocks one column wide, `per_block` bytes in each.
fn write_blocks(buf: &mut Buffer, s: &str, per_block: usize) {
    for piece in s.as_bytes().chunks(per_block) {
        let piece = std::str::from_utf8(piece).expect("ASCII");
        let block = MulticellBlock {
            text: TChar::from_multicell_text(piece, buf.clusters_mut()).expect("fits in a block"),
            width: 1,
            source: WidthSource::Explicit,
        };
        buf.insert_multicells(TextSizing::default(), &[block], Irm::Replace);
    }
}

#[test]
fn a_url_at_the_limit_is_found_and_one_byte_more_is_not() {
    let at = url_of(MAX_DETECTED_URL_BYTES);
    let found = find_urls_bytes(at.as_bytes());
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].byte_end - found[0].byte_start,
        MAX_DETECTED_URL_BYTES
    );

    assert_eq!(
        find_urls_bytes(url_of(MAX_DETECTED_URL_BYTES + 1).as_bytes()),
        []
    );
}

#[test]
fn a_url_over_the_limit_does_not_hide_the_next_one() {
    let line = format!("{} https://example.com", url_of(MAX_DETECTED_URL_BYTES + 1));
    let found = find_urls_bytes(line.as_bytes());
    assert_eq!(found.len(), 1);
    assert_eq!(
        &line[found[0].byte_start..found[0].byte_end],
        "https://example.com"
    );
}

#[test]
fn a_wrapped_url_over_the_limit_has_no_link_on_any_row() {
    let width = 200;
    let mut buf = Buffer::new(width, 60);
    buf.insert_text(&text(&url_of(MAX_DETECTED_URL_BYTES)));
    assert_eq!(links(&mut buf), vec![url_of(MAX_DETECTED_URL_BYTES)]);

    let mut buf = Buffer::new(width, 60);
    buf.insert_text(&text(&url_of(MAX_DETECTED_URL_BYTES + 1)));
    assert_eq!(links(&mut buf), Vec::<String>::new());
}

#[test]
fn a_row_at_the_limit_is_searched_and_one_byte_more_is_not() {
    let link = "https://example.com ";
    let padded = |len: usize| format!("{link}{:b<1$}", "", len - link.len());

    let mut buf = Buffer::new(40, 3);
    write_blocks(&mut buf, &padded(MAX_ROW_SCAN_BYTES), 1024);
    assert_eq!(links(&mut buf), vec!["https://example.com"]);

    let mut buf = Buffer::new(40, 3);
    write_blocks(&mut buf, &padded(MAX_ROW_SCAN_BYTES + 1), 1024);
    assert_eq!(links(&mut buf), Vec::<String>::new());
}

#[test]
fn a_row_of_single_byte_cells_has_the_same_limit() {
    let link = "https://example.com ";
    let mut buf = Buffer::new(MAX_ROW_SCAN_BYTES, 2);
    buf.insert_text(&text(&format!("{link:b<MAX_ROW_SCAN_BYTES$}")));
    assert_eq!(links(&mut buf), vec!["https://example.com"]);

    let mut buf = Buffer::new(MAX_ROW_SCAN_BYTES + 1, 2);
    buf.insert_text(&text(&format!("{link:b<MAX_ROW_SCAN_BYTES$}b")));
    assert_eq!(links(&mut buf), Vec::<String>::new());
}

#[test]
fn a_row_over_the_limit_leaves_other_lines_their_links() {
    let mut buf = Buffer::new(40, 3);
    write_blocks(&mut buf, &url_of(MAX_ROW_SCAN_BYTES + 1), 1024);
    buf.handle_lf();
    buf.handle_cr();
    buf.insert_text(&text("https://example.com"));
    assert_eq!(links(&mut buf), vec!["https://example.com"]);
}

/// A window of one wrapped line: `https://example.com ` and then `b` to `len`
/// bytes in blocks of 40, with a URL that runs over the first row's end.
fn wrapped_line(len: usize) -> Buffer {
    let columns = 100;
    let mut buf = Buffer::new(columns, len.div_ceil(40 * columns) + 1);
    let mut line = format!("{:c<3990}", "https://example.com ");
    line.push_str(" https://wrapped.example ");
    line.push_str(&"b".repeat(len - line.len()));
    write_blocks(&mut buf, &line, 40);
    buf
}

#[test]
fn a_wrapped_line_at_the_limit_is_searched_and_one_byte_more_is_not() {
    assert_eq!(
        links(&mut wrapped_line(MAX_WRAPPED_LINE_SCAN_BYTES)),
        vec!["https://example.com", "https://wrapped.example"]
    );
    assert_eq!(
        links(&mut wrapped_line(MAX_WRAPPED_LINE_SCAN_BYTES + 1)),
        Vec::<String>::new()
    );
}

#[test]
fn a_wrapped_line_over_the_limit_keeps_links_that_reach_no_row_end() {
    let columns = 100;
    let link = "https://example.com ";
    let len = MAX_WRAPPED_LINE_SCAN_BYTES + 1;
    let mut buf = Buffer::new(columns, len.div_ceil(40 * columns) + 1);
    write_blocks(
        &mut buf,
        &format!("{link}{}", "b".repeat(len - link.len())),
        40,
    );
    assert_eq!(links(&mut buf), vec!["https://example.com"]);
}

#[test]
fn a_wrapped_line_with_a_row_over_the_limit_does_not_join_the_text_around_it() {
    let mut buf = Buffer::new(8, 5);
    // Row 0 is the start of a URL, row 1 is too long to search, row 2 is text.
    write_blocks(&mut buf, "https://", 1);
    write_blocks(&mut buf, &"a".repeat(8 * 1100), 1100);
    write_blocks(&mut buf, "tail", 1);
    assert_eq!(links(&mut buf), Vec::<String>::new());
}

#[test]
fn a_link_comes_back_when_the_row_that_hid_it_is_no_longer_joined() {
    let mut buf = Buffer::new(22, 5);
    buf.insert_text(&text("head"));
    buf.handle_lf();
    buf.handle_cr();
    // Row 1 holds a whole link and wraps into a row too long to search.
    buf.insert_text(&text("https://example.com ab"));
    write_blocks(&mut buf, &"a".repeat(22 * 400), 400);
    assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);
    assert_eq!(links(&mut buf), Vec::<String>::new());

    // The long row becomes a line of its own. Row 1 itself does not change.
    buf.rows[2].join = RowJoin::NewLogicalLine;
    buf.rows[2].mark_dirty();
    assert_eq!(links(&mut buf), vec!["https://example.com"]);
}
