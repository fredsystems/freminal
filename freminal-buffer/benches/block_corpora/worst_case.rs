// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Blocks with every cell of every row filled, and one format run per row.
//!
//! They put a block on the large-table side of `lz4_flex`'s switch, which usual
//! output does not reach. They are not an upper bound: a wider terminal or more
//! changes of format make a larger block. Each repeats a short text, so it
//! compresses far better than real output does, and its compressed size says
//! nothing about a usual block.

use freminal_buffer::{compact_row::CompactRow, row::Row};
use freminal_common::{
    buffer_states::{cursor::StateColors, format_tag::FormatTag, tchar::TChar},
    colors::TerminalColor,
};

use super::non_ascii_text::{NonAsciiCorpus, non_ascii_tchars};

/// Rows of repeated ASCII text, each filled to `width` columns and in one colour.
pub fn dense_ascii_block(rows: usize, width: usize) -> Vec<CompactRow> {
    let colors = [
        TerminalColor::Custom(0, 200, 0),
        TerminalColor::Custom(200, 200, 0),
        TerminalColor::Default,
    ];

    (0..rows)
        .map(|i| {
            let mut row = Row::new(width);
            let color = colors[i % colors.len()];
            let tag = FormatTag {
                start: 0,
                end: usize::MAX,
                colors: StateColors {
                    color,
                    ..StateColors::default()
                },
                ..FormatTag::default()
            };
            let text = format!("scrollback line {i:06} of representative shell output data");
            let chars: Vec<TChar> = text.bytes().cycle().take(width).map(TChar::Ascii).collect();
            row.insert_text(0, &chars, &tag);
            CompactRow::from_row(&row)
        })
        .collect()
}

/// Like `dense_ascii_block`, but each row holds non-ASCII
/// text from `kind`, so the compact rows carry multi-byte `TChar::Utf8` cells
/// and wide-glyph head/continuation runs. Row `i` starts `7 * i` graphemes into
/// the corpus (newlines dropped) and takes as many graphemes as fit in `width`
/// columns, so consecutive rows differ the way real scrollback lines do.
pub fn dense_non_ascii_block(kind: NonAsciiCorpus, rows: usize, width: usize) -> Vec<CompactRow> {
    let graphemes: Vec<TChar> = non_ascii_tchars(kind, 4096)
        .into_iter()
        .filter(|t| !matches!(t, TChar::NewLine))
        .collect();
    let tag = FormatTag::default();

    (0..rows)
        .map(|i| {
            let mut row = Row::new(width);
            let mut cols = 0usize;
            let chars: Vec<TChar> = graphemes
                .iter()
                .cycle()
                .skip(7 * i)
                .take_while(|t| {
                    cols += t.natural_width().columns();
                    cols <= width
                })
                .copied()
                .collect();
            assert!(
                chars.iter().any(|t| matches!(t, TChar::Utf8(..))),
                "every non-ASCII row must hold at least one multi-byte cell"
            );
            row.insert_text(0, &chars, &tag);
            CompactRow::from_row(&row)
        })
        .collect()
}
