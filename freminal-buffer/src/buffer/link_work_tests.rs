// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: a hyperlink costs work and memory once, not once for every place on
//! screen or in scrollback that carries it.
//!
//! A program chooses how long a link is and how often the style changes under
//! it, so either cost repeated for each styled run is the product of the two.
//! These tests count bytes and comparisons, not time.

use std::sync::Arc;

use freminal_common::{
    buffer_states::{
        tchar::TChar,
        url::{MAX_DECLARED_URL_BYTES, Url, text_comparisons},
    },
    colors::TerminalColor,
};

use crate::buffer::Buffer;

/// Text of the longest link allowed, different for each `seed`, that does not
/// compress.
fn longest_link(seed: u32) -> Arc<Url> {
    let mut state = seed;
    let text = (0..MAX_DECLARED_URL_BYTES)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            char::from(b'0' + u8::try_from((state >> 24) % 75).unwrap())
        })
        .collect();
    Arc::new(Url::new(None, text))
}

/// Fill the cursor's row, changing the color and the link in every cell.
fn fill_row(buf: &mut Buffer, links: &[Arc<Url>]) {
    for column in 0..buf.terminal_width() {
        let color = u8::try_from(column % 2).unwrap();
        buf.current_tag
            .colors
            .set_color(TerminalColor::Custom(color, 0, 0));
        buf.current_tag.url = Some(Arc::clone(&links[column % links.len()]));
        buf.insert_text(&[TChar::Ascii(b'x')]);
    }
}

fn idle_pass(buf: &mut Buffer) {
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
}

/// A program that pauses after every line gets a compressed block for every
/// line, so the link must not be copied for each block either.
#[test]
fn scrollback_holds_a_link_once_however_the_rows_are_cut_into_blocks() {
    const ROWS: usize = 100;
    const COLUMNS: usize = 40;

    let mut buf = Buffer::new(COLUMNS, 3).with_scrollback_limit(ROWS * 2);
    let link = longest_link(1);
    for _ in 0..ROWS {
        fill_row(&mut buf, std::slice::from_ref(&link));
        buf.handle_cr();
        buf.handle_lf();
        idle_pass(&mut buf);
    }
    assert!(buf.blocks.len() > ROWS / 2, "nearly every row is a block");

    // Scroll the link off the screen, so that only blocks hold it on the buffer's
    // side: their links are what is counted.
    buf.current_tag.url = None;
    for _ in 0..3 {
        buf.handle_lf();
    }
    idle_pass(&mut buf);

    let bounded = |buf: &Buffer, when: &str| {
        let heap = buf.heap_bytes();
        assert_eq!(heap.url_bytes, MAX_DECLARED_URL_BYTES, "{when}");
        assert!(
            heap.blocks_bytes < ROWS * COLUMNS * 32,
            "{when}: {} bytes of blocks",
            heap.blocks_bytes
        );
    };
    bounded(&buf, "compressed");

    // A new width decompresses every row; the next pass compresses them again.
    let _ = buf.set_size(COLUMNS - 1, 3, 0);
    bounded(&buf, "resized");
    idle_pass(&mut buf);
    bounded(&buf, "compressed again");
}

/// A listing with a different link on every name: once the rows are the only
/// holders, the text is compressed with them, and it survives a resize.
#[test]
fn scrollback_compresses_links_that_nothing_else_holds() {
    const ROWS: usize = 200;

    let mut buf = Buffer::new(40, 3).with_scrollback_limit(ROWS * 2);
    let name = |row: usize| format!("file://host/home/user/a/rather/long/path/{row}.txt");
    for row in 0..ROWS {
        buf.current_tag.url = Some(Arc::new(Url::new(None, name(row))));
        buf.insert_text(&[TChar::Ascii(b'x')]);
        buf.current_tag.url = None;
        buf.handle_cr();
        buf.handle_lf();
    }
    let sent: usize = (0..ROWS).map(|row| name(row).len()).sum();
    idle_pass(&mut buf);
    let heap = buf.heap_bytes();
    assert!(
        heap.url_bytes < 5 * name(ROWS).len(),
        "only the visible rows"
    );
    assert!(heap.blocks_bytes < sent / 2, "{} bytes", heap.blocks_bytes);

    let _ = buf.set_size(39, 3, 0);
    for row in 0..ROWS {
        let link = buf.rows()[row].cells()[0].tag().url.as_ref();
        assert_eq!(link.map(|link| link.url.clone()), Some(name(row)));
    }
}

#[test]
fn drawing_different_links_side_by_side_reads_no_link_text() {
    let mut buf = Buffer::new(40, 10).with_scrollback_limit(50);
    let links = [longest_link(1), longest_link(2)];
    let _ = text_comparisons::take();
    for _ in 0..20 {
        fill_row(&mut buf, &links);
        buf.handle_cr();
        buf.handle_lf();
        let (_, tags, ..) = buf.visible_as_tchars_and_tags(0);
        assert!(tags.len() >= 40, "every cell has a tag of its own");
    }
    assert_eq!(text_comparisons::take(), 0);
}
