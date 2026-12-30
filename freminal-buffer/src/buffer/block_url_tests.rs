// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: a plain-text URL in the text of a text sizing block.
//!
//! A block is one entry of its row whatever its text's length, so a URL that
//! ends inside the text of a block is one link covering the whole block.

use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::buffer_states::{
    cell_width::WidthSource, modes::irm::Irm, tchar::TChar, text_sizing::TextSizing,
};

use crate::buffer::{Buffer, MulticellBlock};

/// A 40 column buffer with a block of `block_text` (7 columns wide) at the
/// start of row 0, followed by `after` as ordinary text.
fn buffer_with_block(block_text: &str, after: &str) -> Buffer {
    let mut buf = Buffer::new(40, 3);
    assert_eq!(buf.url_detection(), UrlDetection::Enabled);
    let text = TChar::from_cluster(block_text, buf.clusters_mut());
    assert!(
        matches!(text, TChar::Cluster(_)),
        "setup: a multi-byte entry"
    );
    let block = MulticellBlock {
        text,
        width: 7,
        source: WidthSource::Explicit,
    };
    buf.insert_multicells(TextSizing::default(), &[block], Irm::Replace);
    let after: Vec<TChar> = after.chars().map(TChar::from).collect();
    buf.insert_text(&after);
    buf
}

/// The `(start, end, url)` of every URL tag of the visible rows.
fn url_ranges(buf: &mut Buffer) -> Vec<(usize, usize, String)> {
    let (_chars, tags, _offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
    url_indices
        .iter()
        .filter_map(|&index| {
            let tag = &tags[index];
            tag.url
                .as_ref()
                .map(|url| (tag.start, tag.end, url.url.clone()))
        })
        .collect()
}

#[test]
fn a_url_that_ends_inside_a_block_with_text_after_it_is_one_link_over_the_block() {
    let mut buf = buffer_with_block("see https://example.com/x ok", "tail");
    assert_eq!(
        url_ranges(&mut buf),
        vec![(0, 1, "https://example.com/x".to_string())]
    );
}

#[test]
fn a_url_that_ends_where_the_block_ends_is_unchanged() {
    let mut buf = buffer_with_block("https://example.com/x", " tail");
    assert_eq!(
        url_ranges(&mut buf),
        vec![(0, 1, "https://example.com/x".to_string())]
    );
}

#[test]
fn a_url_in_the_last_block_of_a_row_is_unchanged() {
    let mut buf = buffer_with_block("https://example.com/x", "");
    assert_eq!(
        url_ranges(&mut buf),
        vec![(0, 1, "https://example.com/x".to_string())]
    );
}
