// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The search corpus oracle: the text scrollback search reads in place
//! ([`Buffer::search_text_corpus`]) is the text the full flattens give, and
//! reading it stores no row differently.
//!
//! Two buffers holding the same state are cut: the run's own, and one that
//! nothing has read. Reading a compacted row leaves a restored copy on it, so
//! on the run's buffer, where the other oracles have read the rows, a cut
//! that did the same would not be seen. Both texts are compared with the full
//! flatten of the second, which restores rows, so that the run's stay as they
//! are.

use freminal_buffer::buffer::Buffer;
use freminal_common::buffer_states::tchar::TChar;

use super::oracles::OracleFailure;

/// The characters of a corpus and the column span of each, in parallel.
pub(super) type Corpus = (Vec<TChar>, Vec<u8>);

/// How a retained row is stored: compacted or not, packed into a compressed
/// block or not, and the heap it holds.
type RowStorage = (bool, bool, usize);

/// Cut a corpus with `cut` from `buffer` and from `unread`, a buffer in the
/// same state that nothing has read, check that no retained row of either is
/// stored differently for it, and then that both corpora equal the full
/// flatten of `unread`.
///
/// # Errors
/// Returns the first rule the cut breaks.
pub(super) fn check_search_corpus(
    buffer: &mut Buffer,
    unread: &mut Buffer,
    mut cut: impl FnMut(&mut Buffer) -> Corpus,
) -> Result<(), OracleFailure> {
    let run_corpus = cut_in_place(buffer, &mut cut)?;
    let unread_corpus = cut_in_place(unread, &mut cut)?;
    let (flat_chars, flat_widths) = flattened(unread);
    for (chars, widths) in [run_corpus, unread_corpus] {
        if let Some(first_difference) = first_difference(&chars, &flat_chars) {
            return Err(OracleFailure::SearchCorpusCharsDiffer { first_difference });
        }
        if let Some(first_difference) = first_difference(&widths, &flat_widths) {
            return Err(OracleFailure::SearchCorpusWidthsDiffer { first_difference });
        }
    }
    Ok(())
}

/// The corpus `cut` takes from `buffer`, if every retained row is stored
/// afterwards as it was before.
fn cut_in_place(
    buffer: &mut Buffer,
    cut: &mut impl FnMut(&mut Buffer) -> Corpus,
) -> Result<Corpus, OracleFailure> {
    let before = storage_of(buffer);
    let corpus = cut(buffer);
    first_difference(&before, &storage_of(buffer)).map_or(Ok(corpus), |row| {
        Err(OracleFailure::SearchCutChangedStorage { row })
    })
}

fn storage_of(buffer: &Buffer) -> Vec<RowStorage> {
    buffer
        .rows()
        .iter()
        .map(|row| (row.is_compact(), row.is_evicted(), row.storage_heap_bytes()))
        .collect()
}

/// The index of the first entry at which the two differ, the shorter's length
/// when one is a prefix of the other.
fn first_difference<T: PartialEq>(left: &[T], right: &[T]) -> Option<usize> {
    left.iter()
        .zip(right)
        .position(|(a, b)| a != b)
        .or_else(|| (left.len() != right.len()).then(|| left.len().min(right.len())))
}

/// What the two full flattens give: the scrollback, a separator of no width
/// when it holds any row, then the live window.
fn flattened(buffer: &mut Buffer) -> Corpus {
    let (visible_chars, _, _, _, visible_widths) =
        buffer.visible_as_tchars_tags_widths_full_merge(0);
    let (mut chars, _, row_offsets, _, mut widths) = buffer.scrollback_as_tchars_tags_widths(0);
    if !row_offsets.is_empty() {
        chars.push(TChar::NewLine);
        widths.push(0);
    }
    chars.extend(visible_chars);
    widths.extend(visible_widths);
    (chars, widths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multicell_ops::{
        driver::Session,
        ops::{Header, Op},
    };

    const HEADER: Header = Header {
        columns: 10,
        rows: 4,
        scrollback_limit: 10,
        snapshot_spacing: 1,
    };

    /// A session with wide text in compressed scrollback and on the screen.
    fn packed_session() -> Session {
        let line = [
            Op::Text("a\u{4e2d}b".to_owned()),
            Op::CarriageReturn,
            Op::LineFeed,
        ];
        let mut ops: Vec<Op> = (0..8).flat_map(|_| line.clone()).collect();
        ops.extend([Op::CompactIdle(300), Op::CompressIdle(300)]);
        let mut session = Session::new(HEADER);
        for op in &ops {
            session.apply(op);
        }
        assert!(
            session
                .buffer()
                .rows()
                .iter()
                .any(freminal_buffer::row::Row::is_evicted),
            "setup: compressed rows"
        );
        session
    }

    fn check(cut: impl FnMut(&mut Buffer) -> Corpus) -> Result<(), OracleFailure> {
        let mut run = packed_session();
        let mut flat = packed_session();
        check_search_corpus(run.buffer_mut(), flat.buffer_mut(), cut)
    }

    /// Read the cells of every compacted row that is not packed, which leaves
    /// a restored copy on each.
    fn read_compacted_rows(buffer: &Buffer) {
        for row in buffer.rows() {
            if row.is_compact() && !row.is_evicted() {
                let _ = row.cells();
            }
        }
    }

    /// The run's rows have been read already, so only the second buffer can
    /// show a cut that reads them.
    #[test]
    fn a_cut_that_leaves_restored_copies_on_compacted_rows_is_reported() {
        let compacted = || {
            let mut session = Session::new(HEADER);
            for _ in 0..8 {
                session.apply(&Op::Text("ab".to_owned()));
                session.apply(&Op::CarriageReturn);
                session.apply(&Op::LineFeed);
            }
            session.apply(&Op::CompactIdle(300));
            session
        };
        let mut run = compacted();
        let mut unread = compacted();
        read_compacted_rows(run.buffer());

        let result = check_search_corpus(run.buffer_mut(), unread.buffer_mut(), |buffer| {
            read_compacted_rows(buffer);
            cut(buffer)
        });

        assert_eq!(
            result,
            Err(OracleFailure::SearchCutChangedStorage { row: 0 })
        );
    }

    fn cut(buffer: &mut Buffer) -> Corpus {
        buffer.search_text_corpus()
    }

    #[test]
    fn the_readers_cut_passes() {
        assert_eq!(check(cut), Ok(()));
    }

    #[test]
    fn a_cut_that_drops_a_separator_is_reported() {
        let mut at = 0;
        let result = check(|buffer| {
            let (mut chars, mut widths) = cut(buffer);
            at = chars
                .iter()
                .position(|c| *c == TChar::NewLine)
                .expect("setup: a separator");
            chars.remove(at);
            widths.remove(at);
            (chars, widths)
        });
        assert_eq!(
            result,
            Err(OracleFailure::SearchCorpusCharsDiffer {
                first_difference: at
            })
        );
    }

    #[test]
    fn a_cut_with_a_wrong_width_is_reported() {
        let result = check(|buffer| {
            let (chars, mut widths) = cut(buffer);
            widths[1] += 1;
            (chars, widths)
        });
        assert_eq!(
            result,
            Err(OracleFailure::SearchCorpusWidthsDiffer {
                first_difference: 1
            })
        );
    }

    #[test]
    fn a_cut_that_restores_a_compressed_row_is_reported() {
        let result = check(|buffer| {
            let _ = buffer.scrollback_as_tchars_tags_widths(0);
            cut(buffer)
        });
        assert_eq!(
            result,
            Err(OracleFailure::SearchCutChangedStorage { row: 0 })
        );
    }

    #[test]
    fn a_cut_that_is_wrong_only_on_the_buffer_nothing_has_read_is_reported() {
        let mut cuts = 0;
        let result = check(|buffer| {
            let (chars, mut widths) = cut(buffer);
            cuts += 1;
            if cuts == 2 {
                widths[1] += 1;
            }
            (chars, widths)
        });
        assert_eq!(
            result,
            Err(OracleFailure::SearchCorpusWidthsDiffer {
                first_difference: 1
            })
        );
    }
}
