// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the compressed-block benchmarks' corpora are, checked where the test
//! suite runs: a benchmark target has no tests of its own.
//!
//! The library that compresses a block changes its method at 65,535 bytes of
//! input. Corpora that were all past it once measured a method that usual
//! scrollback does not use, and nothing said so.

#![allow(clippy::unwrap_used, clippy::expect_used)]

#[path = "../benches/block_corpora/mod.rs"]
mod block_corpora;

use block_corpora::{
    BLOCK_ROWS, BlockCorpus, HEIGHT, LZ4_TABLE_SWITCH_BYTES, SizeRegime, WIDTH,
    representative::Transcript, serialised_bytes, size_report,
};
use freminal_buffer::{compact_row::CompactRow, row::RowJoin};

#[test]
fn representative_blocks_are_below_the_table_switch_and_worst_cases_are_not() {
    for corpus in BlockCorpus::all() {
        let expected = match corpus {
            BlockCorpus::Representative(_) => SizeRegime::SmallTable,
            BlockCorpus::WorstCaseAscii | BlockCorpus::WorstCaseNonAscii(_) => {
                SizeRegime::LargeTable
            }
        };
        let bytes = serialised_bytes(&corpus.compact_rows());
        assert_eq!(
            SizeRegime::of(bytes),
            expected,
            "{} is {bytes} bytes",
            corpus.label()
        );
    }
}

/// The scroll and idle-tick benchmarks compress several blocks of a repeated
/// transcript, cut at other rows than the one block a corpus is.
#[test]
fn every_block_of_a_repeated_transcript_is_below_the_table_switch() {
    /// Twice the 4096 rows one idle tick compresses: the deepest fixture.
    const SCROLLBACK_ROWS: usize = 8192;

    for transcript in Transcript::ALL {
        let buf = transcript.buffer_of_rows(SCROLLBACK_ROWS + HEIGHT);
        let rows: Vec<CompactRow> = buf.rows()[..SCROLLBACK_ROWS]
            .iter()
            .map(CompactRow::from_row)
            .collect();
        for (i, block) in rows.chunks(BLOCK_ROWS).enumerate() {
            let bytes = serialised_bytes(block);
            assert_eq!(
                SizeRegime::of(bytes),
                SizeRegime::SmallTable,
                "{} block {i} is {bytes} bytes",
                transcript.label()
            );
        }
    }
}

#[test]
fn the_table_switch_is_at_its_first_large_input() {
    assert_eq!(
        SizeRegime::of(LZ4_TABLE_SWITCH_BYTES - 1),
        SizeRegime::SmallTable
    );
    assert_eq!(
        SizeRegime::of(LZ4_TABLE_SWITCH_BYTES),
        SizeRegime::LargeTable
    );
}

#[test]
fn every_corpus_is_one_full_block() {
    for corpus in BlockCorpus::all() {
        assert_eq!(
            corpus.compact_rows().len(),
            BLOCK_ROWS,
            "{}",
            corpus.label()
        );
    }
}

#[test]
fn labels_and_the_size_report_say_which_kind_a_corpus_is() {
    let report = size_report();
    for corpus in BlockCorpus::all() {
        let label = corpus.label();
        let (kind, regime) = match corpus {
            BlockCorpus::Representative(_) => ("representative_", "SmallTable"),
            BlockCorpus::WorstCaseAscii | BlockCorpus::WorstCaseNonAscii(_) => {
                ("worst_case_", "LargeTable")
            }
        };
        assert!(label.starts_with(kind), "{label}");
        let line = report
            .lines()
            .find(|line| line.split_whitespace().next() == Some(label.as_str()))
            .expect("every corpus is in the report");
        assert!(line.ends_with(regime), "{line}");
    }
}

#[test]
fn transcript_rows_are_mostly_short_and_change_colour_within_a_row() {
    for transcript in Transcript::ALL {
        let rows = BlockCorpus::Representative(transcript).compact_rows();
        let label = transcript.label();

        let cells: usize = rows.iter().map(CompactRow::stored_cell_count).sum();
        assert!(
            cells * 4 < BLOCK_ROWS * WIDTH * 3,
            "{label}: {cells} cells stored, at least three quarters of a full screen width"
        );
        assert!(
            rows.iter().any(|row| row.tag_run_count() >= 2),
            "{label}: no row changes format part way along"
        );
    }
}

#[test]
fn a_session_and_a_diff_hold_blank_rows_and_a_test_log_wraps() {
    for transcript in [Transcript::ShellSession, Transcript::ColouredDiff] {
        let rows = BlockCorpus::Representative(transcript).compact_rows();
        assert!(
            rows.iter().any(|row| row.stored_cell_count() == 0),
            "{} has no blank row",
            transcript.label()
        );
    }
    assert!(
        Transcript::BuildAndTest
            .buffer_of_rows(BLOCK_ROWS)
            .rows()
            .iter()
            .any(|row| row.join == RowJoin::ContinueLogicalLine),
        "a line longer than the screen must soft-wrap"
    );
}
