// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Cutting history rows that are wider than the screen out of a flatten.
//!
//! Until the history is wrapped again after a column switch, a scrolled-back
//! view can hold rows wider than the screen. The merge is given copies of
//! those rows' entries cut at the edge, so nothing that reads a snapshot
//! receives a row wider than the screen. The stored rows and the row cache are
//! not touched: the whole text is there again once the history is wrapped.
//!
//! URLs are found on the whole rows first and cut with them, so a link that
//! runs past the edge still opens what it says.

use freminal_common::buffer_states::tchar::TChar;

use super::{AutoUrlRange, RowCacheEntry, RowMulticells, RowUrlScan};
use crate::buffer::row_store::RowCacheSlot;
use crate::row::Row;

/// The refined URL ranges of a window: `(window row, ranges)`, ascending.
pub(super) type RefinedUrls = Vec<(usize, Vec<AutoUrlRange>)>;

/// A window's entries and refined URL ranges with every row cut at the edge.
pub(super) struct CutWindow {
    pub(super) cache: Vec<RowCacheSlot>,
    pub(super) refined: RefinedUrls,
}

/// The entries of a window of `rows` cut at column `width`, or `None` when no
/// row is wider than that, which is the only time anything is copied.
pub(super) fn cut_window(
    rows: &[Row],
    cache: &[RowCacheSlot],
    refined: &[(usize, Vec<AutoUrlRange>)],
    width: usize,
) -> Option<CutWindow> {
    if rows.iter().all(|row| row.max_width() <= width) {
        return None;
    }
    let mut refined = refined.to_vec();
    let cache = rows
        .iter()
        .zip(cache)
        .enumerate()
        .map(|(index, (row, slot))| {
            let entry = slot.as_ref()?;
            if row.max_width() <= width {
                return Some(entry.clone());
            }
            let columns = if row.line_width.is_double_width() {
                (width / 2).max(1)
            } else {
                width
            };
            let entry = cut_entry(entry, columns);
            if let Ok(at) = refined.binary_search_by_key(&index, |(row, _)| *row) {
                refined[at].1 = cut_urls(&refined[at].1, entry.chars.len());
            }
            Some(Box::new(entry))
        })
        .collect();
    Some(CutWindow { cache, refined })
}

/// `ranges` with everything past the first `len` characters removed.
fn cut_urls(ranges: &[AutoUrlRange], len: usize) -> Vec<AutoUrlRange> {
    ranges
        .iter()
        .filter(|range| range.char_start < len)
        .map(|range| AutoUrlRange {
            char_start: range.char_start,
            char_end: range.char_end.min(len),
            url: range.url.clone(),
            touches_row_end: range.touches_row_end,
        })
        .collect()
}

/// `entry` cut at column `columns`. A wide character or a text sizing block the
/// edge would cut through is left blank.
fn cut_entry(entry: &RowCacheEntry, columns: usize) -> RowCacheEntry {
    let slices = entry
        .multicells
        .as_deref()
        .map_or(&[][..], |blocks| &blocks.slices);
    let mut wide_heads = entry.wide_heads.iter().copied().peekable();
    let mut blocks = slices.iter().peekable();

    // The entries that fit whole, and the columns they take.
    let mut kept = 0;
    let mut col = 0;
    let mut blanks = 0;
    while kept < entry.chars.len() && col < columns {
        let wide = wide_heads.next_if_eq(&kept).is_some();
        let block = blocks.next_if(|slice| slice.char_idx == kept);
        let span = block.map_or(if wide { 2 } else { 1 }, |slice| usize::from(slice.columns));
        if col + span > columns {
            blanks = columns - col;
            break;
        }
        col += span;
        kept += 1;
    }
    let len = kept + blanks;

    let mut chars = entry.chars[..kept].to_vec();
    chars.resize(len, TChar::Space);
    let mut tags: Vec<_> = entry
        .tags
        .iter()
        .take_while(|tag| tag.start < len || tag.start == 0)
        .cloned()
        .collect();
    for tag in &mut tags {
        tag.end = tag.end.min(len);
    }
    // The blanks take the format of what they replace.
    if let Some(last) = tags.last_mut() {
        last.end = len;
    }

    RowCacheEntry {
        chars,
        wide_heads: entry
            .wide_heads
            .iter()
            .copied()
            .filter(|&head| head < kept)
            .collect(),
        tags,
        bytes: Vec::new(),
        byte_to_char: Vec::new(),
        auto_urls: cut_urls(&entry.auto_urls, len).into_boxed_slice(),
        url_scan: RowUrlScan::Off,
        line_width: entry.line_width,
        graphics: entry.graphics.clone(),
        multicells: RowMulticells::of(
            slices
                .iter()
                .filter(|slice| slice.char_idx < kept)
                .copied()
                .collect(),
        ),
    }
}
