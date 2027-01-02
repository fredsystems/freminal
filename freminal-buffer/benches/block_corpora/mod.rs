// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The rows the compressed-block benchmarks compress, and how large they are.
//!
//! Size matters as much as content. `lz4_flex` picks its match table by input
//! length ([`LZ4_TABLE_SWITCH_BYTES`]), so two blocks on either side of that
//! length run different code, and a measurement on one side says nothing about
//! the other. A corpus therefore names the side it is on ([`SizeRegime`]), and
//! `tests/block_corpora_sizes.rs` checks it.

use freminal_buffer::{compact_row::CompactRow, compressed_block::CompressedBlock};

pub mod non_ascii_text;
pub mod representative;
pub mod worst_case;

use non_ascii_text::NonAsciiCorpus;
use representative::Transcript;

/// Rows in one block: the most `Buffer::compress_idle_scrollback` puts in one.
pub const BLOCK_ROWS: usize = 256;

/// Columns of the terminal the rows come from.
pub const WIDTH: usize = 120;

/// Rows of that terminal's screen.
pub const HEIGHT: usize = 24;

/// The input length from which `lz4_flex`'s block compressor uses its table for
/// large inputs; shorter inputs use another one.
///
/// Read from the library's source, in `compress_into_sink_with_dict`: the small
/// table is used while dictionary plus input is shorter than `u16::MAX`. That
/// holds for 0.14.2 and 1.0.1. Nothing here can notice the library moving it, so
/// check it again when upgrading.
pub const LZ4_TABLE_SWITCH_BYTES: usize = 65_535;

/// Which of `lz4_flex`'s match tables a block is compressed with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SizeRegime {
    /// Shorter than [`LZ4_TABLE_SWITCH_BYTES`].
    SmallTable,
    /// [`LZ4_TABLE_SWITCH_BYTES`] or longer.
    LargeTable,
}

impl SizeRegime {
    pub const fn of(serialised_bytes: usize) -> Self {
        if serialised_bytes < LZ4_TABLE_SWITCH_BYTES {
            Self::SmallTable
        } else {
            Self::LargeTable
        }
    }
}

/// One block's worth of rows to measure.
#[derive(Clone, Copy, Debug)]
pub enum BlockCorpus {
    /// Captured terminal output.
    Representative(Transcript),
    /// Repeated ASCII text filling every row.
    WorstCaseAscii,
    /// Non-ASCII text filling every row.
    WorstCaseNonAscii(NonAsciiCorpus),
}

impl BlockCorpus {
    pub fn all() -> impl Iterator<Item = Self> {
        Transcript::ALL
            .into_iter()
            .map(Self::Representative)
            .chain([Self::WorstCaseAscii])
            .chain(NonAsciiCorpus::ALL.into_iter().map(Self::WorstCaseNonAscii))
    }

    /// Benchmark-id suffix. It always says which kind of corpus this is.
    pub fn label(self) -> String {
        match self {
            Self::Representative(transcript) => format!("representative_{}", transcript.label()),
            Self::WorstCaseAscii => "worst_case_ascii".to_owned(),
            Self::WorstCaseNonAscii(kind) => format!("worst_case_{}", kind.label()),
        }
    }

    /// The block's rows, in the compact form that is serialised.
    pub fn compact_rows(self) -> Vec<CompactRow> {
        match self {
            Self::Representative(transcript) => transcript
                .buffer_of_rows(BLOCK_ROWS + HEIGHT)
                .rows()
                .iter()
                .take(BLOCK_ROWS)
                .map(CompactRow::from_row)
                .collect(),
            Self::WorstCaseAscii => worst_case::dense_ascii_block(BLOCK_ROWS, WIDTH),
            Self::WorstCaseNonAscii(kind) => {
                worst_case::dense_non_ascii_block(kind, BLOCK_ROWS, WIDTH)
            }
        }
    }
}

/// The length of what LZ4 is given for a block of `rows`, read back from a real
/// block: decompressing one leaves exactly those bytes in the scratch buffer.
pub fn serialised_bytes(rows: &[CompactRow]) -> usize {
    let mut scratch = Vec::new();
    CompressedBlock::from_rows(rows)
        .decompress_into(&mut scratch)
        .expect("a block just built must decompress");
    scratch.len()
}

/// One line for each corpus: its size and the regime that puts it in.
pub fn size_report() -> String {
    BlockCorpus::all()
        .map(|corpus| {
            let bytes = serialised_bytes(&corpus.compact_rows());
            format!(
                "{:<32} {bytes:>7} bytes serialised, {:?}",
                corpus.label(),
                SizeRegime::of(bytes)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
