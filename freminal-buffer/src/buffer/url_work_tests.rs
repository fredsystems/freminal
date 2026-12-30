// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: placing detected URLs costs work in step with what is on screen.
//!
//! Terminal output chooses how many URLs a row holds and how many tags it is
//! cut into, and the placing runs on the thread that owns the emulator. These
//! tests count steps, not time, and check the one-pass splice against the
//! simple one that walks every tag for every URL.

use std::sync::Arc;

use freminal_common::buffer_states::{
    fonts::{BlinkState, FontDecorationFlags, FontWeight},
    format_tag::FormatTag,
    tchar::TChar,
    text_attributes::TextAttributes,
    url::Url,
};

use crate::buffer::Buffer;
use crate::buffer::flatten::{AutoUrlRange, URL_WORK, UrlWork, splice_auto_urls};

fn link(name: &str) -> Arc<Url> {
    Arc::new(Url {
        id: None,
        url: name.to_string(),
    })
}

/// The splice by its definition: every tag is walked again for every range.
fn splice_one_range_at_a_time(tags: &[FormatTag], ranges: &[AutoUrlRange]) -> Vec<FormatTag> {
    let mut current = tags.to_vec();
    for range in ranges {
        let mut next = Vec::new();
        for tag in &current {
            if tag.end <= range.char_start || tag.start >= range.char_end || tag.url.is_some() {
                next.push(tag.clone());
                continue;
            }
            let from = range.char_start.max(tag.start);
            let to = range.char_end.min(tag.end);
            let piece = |start, end, url| FormatTag {
                start,
                end,
                url,
                ..tag.clone()
            };
            if tag.start < from {
                next.push(piece(tag.start, from, None));
            }
            next.push(piece(from, to, Some(Arc::clone(&range.url))));
            if to < tag.end {
                next.push(piece(to, tag.end, None));
            }
        }
        current = next;
    }
    current
}

/// Every row of up to `most` touching tags over `0..=width`, empty ones
/// included, each either plain or an OSC 8 link.
fn every_tag_list(width: usize, most: usize) -> Vec<Vec<FormatTag>> {
    let osc8 = link("osc8");
    let mut all = vec![Vec::new()];
    let mut longest: Vec<Vec<FormatTag>> = vec![Vec::new()];
    for _ in 0..most {
        let mut longer = Vec::new();
        for tags in &longest {
            let start = tags.last().map_or(0, |tag| tag.end);
            for end in start..=width {
                for url in [None, Some(Arc::clone(&osc8))] {
                    let mut tags = tags.clone();
                    tags.push(FormatTag {
                        start,
                        end,
                        url,
                        ..FormatTag::default()
                    });
                    longer.push(tags);
                }
            }
        }
        all.extend(longer.iter().cloned());
        longest = longer;
    }
    all
}

/// Every list of up to `most` ranges over `0..=width` that ascends by start
/// and by end, ranges that share characters included.
fn every_range_list(width: usize, most: usize) -> Vec<Vec<AutoUrlRange>> {
    let mut all = vec![Vec::new()];
    let mut longest: Vec<Vec<AutoUrlRange>> = vec![Vec::new()];
    for nth in 0..most {
        let url = link(&format!("auto{nth}"));
        let mut longer = Vec::new();
        for ranges in &longest {
            let (min_start, min_end) = ranges
                .last()
                .map_or((0, 1), |range| (range.char_start, range.char_end));
            for char_start in min_start..width {
                for char_end in min_end.max(char_start + 1)..=width {
                    let mut ranges = ranges.clone();
                    ranges.push(AutoUrlRange {
                        char_start,
                        char_end,
                        url: Arc::clone(&url),
                        touches_row_end: false,
                    });
                    longer.push(ranges);
                }
            }
        }
        all.extend(longer.iter().cloned());
        longest = longer;
    }
    all
}

#[test]
fn the_one_pass_splice_matches_the_simple_one_for_every_small_row() {
    let range_lists = every_range_list(4, 3);
    for tags in every_tag_list(4, 3) {
        for ranges in &range_lists {
            assert_eq!(
                splice_auto_urls(&tags, ranges),
                splice_one_range_at_a_time(&tags, ranges),
                "tags {tags:?}, ranges {ranges:?}"
            );
        }
    }
}

/// The work of flattening `buf`'s visible window.
fn flatten_work(buf: &mut Buffer) -> UrlWork {
    URL_WORK.set(UrlWork::default());
    let _ = buf.visible_as_tchars_and_tags(0);
    URL_WORK.get()
}

/// `mailto:a ` repeated to about `len` bytes: the most URLs a text can hold.
fn dense_urls(len: usize) -> String {
    "mailto:a ".repeat(len / 9)
}

#[test]
fn splicing_many_urls_into_many_tags_steps_over_each_once() {
    const COUNT: usize = 5_000;
    let tags: Vec<FormatTag> = (0..COUNT)
        .map(|start| FormatTag {
            start: 2 * start,
            end: 2 * start + 2,
            ..FormatTag::default()
        })
        .collect();
    let url = link("mailto:a");
    let ranges: Vec<AutoUrlRange> = (0..COUNT)
        .map(|start| AutoUrlRange {
            char_start: 2 * start,
            char_end: 2 * start + 1,
            url: Arc::clone(&url),
            touches_row_end: false,
        })
        .collect();

    URL_WORK.set(UrlWork::default());
    let spliced = splice_auto_urls(&tags, &ranges);
    let work = URL_WORK.get();

    assert_eq!(spliced.len(), 2 * COUNT);
    // Walking the tags again for each URL takes over a thousand times this.
    assert!(work.splice_steps <= 3 * COUNT, "{work:?}");
}

#[test]
fn placing_the_urls_of_a_wrapped_line_does_not_try_every_row_for_each() {
    const WIDTH: usize = 80;
    const ROWS: usize = 200;
    let mut buf = Buffer::new(WIDTH, ROWS);
    let text: Vec<TChar> = dense_urls(WIDTH * ROWS).chars().map(TChar::from).collect();
    let urls = text.len() / 9;
    buf.insert_text(&text);

    let work = flatten_work(&mut buf);
    assert!(work.group_row_visits >= urls, "setup: {work:?}");
    assert!(
        work.group_row_visits <= 2 * (urls + ROWS),
        "{urls} URLs over {ROWS} rows: {work:?}"
    );
}

#[test]
fn a_url_cut_into_many_tags_is_compared_once_a_row_with_the_last_frame() {
    const WIDTH: usize = 100;
    const ROWS: usize = 10;
    let mut buf = Buffer::new(WIDTH, ROWS);
    // One URL over the whole window, its weight changing at every character.
    let url: Vec<TChar> = "https://example.com/"
        .chars()
        .chain(std::iter::repeat('a'))
        .take(WIDTH * ROWS)
        .map(TChar::from)
        .collect();
    for (nth, character) in url.iter().enumerate() {
        let weight = if nth % 2 == 0 {
            FontWeight::Normal
        } else {
            FontWeight::Bold
        };
        buf.set_format(FormatTag {
            attributes: TextAttributes::new(weight, FontDecorationFlags::empty(), BlinkState::None),
            ..FormatTag::default()
        });
        buf.insert_text(std::slice::from_ref(character));
    }
    let (_chars, tags, _offsets, url_tags) = buf.visible_as_tchars_and_tags(0);
    assert_eq!(url_tags.len(), WIDTH * ROWS, "setup: {} tags", tags.len());

    // Writing the last character again detects the URL again.
    buf.set_cursor_pos(Some(WIDTH - 1), Some(ROWS - 1));
    buf.insert_text(&url[url.len() - 1..]);
    let work = flatten_work(&mut buf);
    assert!(work.url_texts_compared >= 1, "setup: {work:?}");
    // Once in the merge, and once more in the cross-check debug builds do.
    assert!(work.url_texts_compared <= 2 * ROWS, "{work:?}");
}

#[test]
fn a_url_cut_up_by_osc8_links_is_compared_once_a_row_with_the_last_frame() {
    const PIECES: usize = 20;
    // The merge compares the row once; debug builds cross-check it once more.
    let passes = if cfg!(debug_assertions) { 2 } else { 1 };
    for links_between in 1..=3 {
        let links = PIECES * links_between;
        // The URL's tail is one plain character and then `links_between` that
        // are an OSC 8 link each, opened anew, over and over. The links differ,
        // because neighbours with one address become one tag.
        let write = |buf: &mut Buffer| {
            buf.set_cursor_pos(Some(0), Some(0));
            buf.set_format(FormatTag::default());
            let head: Vec<TChar> = "https://example.com/".chars().map(TChar::from).collect();
            buf.insert_text(&head);
            for nth in 0..PIECES * (links_between + 1) {
                let declared = nth % (links_between + 1) != 0;
                buf.set_format(FormatTag {
                    url: declared.then(|| link(&format!("https://declared.example/{nth}"))),
                    ..FormatTag::default()
                });
                buf.insert_text(&[TChar::from('a')]);
            }
        };
        let mut buf = Buffer::new(110, 2);
        write(&mut buf);
        let _ = buf.visible_as_tchars_and_tags(0);

        write(&mut buf);
        let work = flatten_work(&mut buf);
        assert!(work.url_texts_compared > PIECES, "setup: {work:?}");
        // Each OSC 8 link is a pair of its own; the detected URL is one more.
        assert!(
            work.url_texts_compared <= passes * (links + 1),
            "{links_between} links between pieces: {work:?}"
        );
    }
}

#[test]
fn an_edit_of_the_first_line_searches_each_wrapped_line_once() {
    const WIDTH: usize = 40;
    const LINES: usize = 4;
    let mut buf = Buffer::new(WIDTH, 2 * LINES);
    let url = |nth: usize| format!("https://example.com/{nth}/{}", "a".repeat(WIDTH));
    for nth in 0..LINES {
        let line: Vec<TChar> = url(nth).chars().map(TChar::from).collect();
        buf.insert_text(&line);
        if nth + 1 < LINES {
            buf.handle_lf();
            buf.handle_cr();
        }
    }
    let _ = buf.visible_as_tchars_and_tags(0);

    buf.set_cursor_pos(Some(30), Some(0));
    buf.insert_text(&[TChar::from('b')]);
    let work = flatten_work(&mut buf);
    assert_eq!(work.lines_searched, LINES, "{work:?}");

    let merged = buf.visible_as_tchars_and_tags(0);
    assert_eq!(merged, buf.visible_as_tchars_and_tags_full_merge(0));
}
