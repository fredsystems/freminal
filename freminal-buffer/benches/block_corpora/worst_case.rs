// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Blocks whose every row is filled to the last column.
//!
//! No terminal session looks like this. They are kept as the largest blocks of
//! their kind of text, which bounds how many bytes and cells one block can make
//! the code handle. They are the worst case for size only: each repeats a short
//! text, so it compresses far better than real output does, and its compressed
//! size says nothing useful.

use freminal_buffer::{compact_row::CompactRow, row::Row};
use freminal_common::{
    buffer_states::{
        cluster_table::ClusterTable, cursor::StateColors, format_tag::FormatTag, tchar::TChar,
    },
    colors::TerminalColor,
};

/// The non-ASCII text families the benchmarks exercise alongside the ASCII
/// workload. Every grapheme cluster in every family is at most 16 UTF-8 bytes
/// (the inline capacity of `TChar::Utf8`), so each corpus converts to `TChar`s
/// in full. A corpus is lines of ASCII spaces and `\n` between non-ASCII words,
/// the same shape as the ASCII workload.
#[derive(Clone, Copy, Debug)]
pub enum NonAsciiCorpus {
    /// Wide (two-column) Han, Hiragana, Katakana and Hangul text: every
    /// grapheme is a single wide scalar.
    Cjk,
    /// Latin letters followed by one or more combining marks: multi-scalar
    /// grapheme clusters that occupy a single column.
    Combining,
    /// Single emoji, emoji with a variation selector, skin-tone modifiers,
    /// ZWJ sequences, flag pairs and a keycap: wide multi-scalar clusters.
    EmojiZwjFlags,
    /// ASCII words interleaved with the other three families.
    Mixed,
}

impl NonAsciiCorpus {
    pub const ALL: [Self; 4] = [Self::Cjk, Self::Combining, Self::EmojiZwjFlags, Self::Mixed];

    /// Benchmark-id suffix for this family.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cjk => "cjk",
            Self::Combining => "combining",
            Self::EmojiZwjFlags => "emoji_zwj_flags",
            Self::Mixed => "mixed",
        }
    }

    /// The fixed text a corpus repeats.
    const fn seed(self) -> &'static str {
        match self {
            Self::Cjk => {
                "日本語のテキストを表示します 漢字かなカナ\n\
                 한국어 텍스트 렌더링 시험 입니다\n\
                 中文字符宽度测试 全角文字混合\n\
                 東京 大阪 京都 名古屋 札幌 福岡\n"
            }
            Self::Combining => {
                "cafe\u{301} re\u{301}sume\u{301} nai\u{308}ve a\u{308}\u{304} o\u{302}\u{323} n\u{303}\n\
                 u\u{308}\u{301}\u{300} a\u{300}\u{301}\u{302}\u{303}\u{304} e\u{301} i\u{308} o\u{308}\n\
                 t\u{300}\u{301}h\u{302}\u{303}e\u{304}\u{305} q\u{306}u\u{307}i\u{308}c\u{309}k\u{30a}\n"
            }
            Self::EmojiZwjFlags => {
                "\u{1F600} \u{1F680} \u{1F389} \u{2764}\u{FE0F} \u{2600}\u{FE0F} \u{2714}\u{FE0F}\n\
                 \u{1F44D}\u{1F3FD} \u{1F44B}\u{1F3FB} \u{1F9D1}\u{1F3FF}\n\
                 \u{1F468}\u{200D}\u{1F4BB} \u{1F469}\u{200D}\u{1F680} \
                 \u{1F469}\u{1F3FD}\u{200D}\u{1F4BB} \u{1F3F3}\u{FE0F}\u{200D}\u{1F308}\n\
                 \u{1F1FA}\u{1F1F8} \u{1F1EF}\u{1F1F5} \u{1F1E9}\u{1F1EA} \u{1F1EB}\u{1F1F7} 1\u{FE0F}\u{20E3}\n"
            }
            Self::Mixed => {
                "Build \u{2714}\u{FE0F} finished in 日本語 mode for na\u{ef}ve and nai\u{308}ve\n\
                 deploy \u{1F680} to \u{1F1FA}\u{1F1F8} region \u{1F468}\u{200D}\u{1F4BB} on-call: 山田 さん\n\
                 n\u{303}o\u{308} warning \u{26A0}\u{FE0F} disk 92% 한국어 ok \u{1F44D}\u{1F3FD}\n\
                 plain ascii line with no special characters at all, only words\n"
            }
        }
    }
}

/// `kind`'s seed repeated as many whole times as fit in `target_bytes` (at
/// least once), so the corpus always ends on a line boundary.
fn non_ascii_corpus(kind: NonAsciiCorpus, target_bytes: usize) -> String {
    let seed = kind.seed();
    seed.repeat((target_bytes / seed.len()).max(1))
}

/// `non_ascii_corpus` converted to `TChar`s on grapheme boundaries, the way the
/// buffer-level benchmarks take their input. The cluster table is local to
/// this helper: the workload is the text and its cell count, not the cluster
/// storage.
pub fn non_ascii_tchars(kind: NonAsciiCorpus, target_bytes: usize) -> Vec<TChar> {
    TChar::from_str_lossy(
        &non_ascii_corpus(kind, target_bytes),
        &mut ClusterTable::new(),
    )
}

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
