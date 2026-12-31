//! A search of the simplest possible kind, to hold the search engine to.
//!
//! It follows what `SearchText::scan` documents, working from the cells of a
//! search corpus and their column spans and not from the engine's own text:
//! rows are separate, matches in a row do not overlap and are leftmost first,
//! a match covers every cell any of its bytes is in, and past the cap the
//! newest matches are kept.

use freminal::gui::search_engine::MatchSpan;
use freminal_common::buffer_states::cluster_table::ClusterLookup;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::buffer_states::tchar::TChar;

/// The text of one cell. A damaged cell reads as U+FFFD.
fn cell_text<'a>(cell: &'a TChar, clusters: &'a impl ClusterLookup) -> &'a str {
    match cell {
        TChar::Cluster(id) => clusters.cluster_str(*id).unwrap_or("\u{fffd}"),
        TChar::Space => " ",
        TChar::Ascii(_) | TChar::Utf8(..) | TChar::NewLine => {
            std::str::from_utf8(cell.as_bytes_with(clusters)).unwrap_or("\u{fffd}")
        }
    }
}

/// The matches in one row of cells, as inclusive columns, left to right.
fn row_matches(
    cells: &[TChar],
    widths: &[u8],
    clusters: &impl ClusterLookup,
    query: &str,
) -> Vec<(usize, usize)> {
    let mut text = String::new();
    // For every byte of the row's text, the columns of the cell it is in.
    let mut columns_of = Vec::new();
    let mut column = 0;
    for (cell, &width) in cells.iter().zip(widths) {
        let cell = cell_text(cell, clusters);
        let next = column + usize::from(width);
        columns_of.extend(std::iter::repeat_n((column, next), cell.len()));
        text.push_str(cell);
        column = next;
    }
    text.match_indices(query)
        .filter_map(|(start, found)| {
            let &(first, _) = columns_of.get(start)?;
            let &(_, end) = columns_of.get((start + found.len()).checked_sub(1)?)?;
            (end > first).then(|| (first, end - 1))
        })
        .collect()
}

/// What a search found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// Oldest row first, left to right within a row.
    pub matches: Vec<MatchSpan>,
    /// Whether there were more than `cap`.
    pub capped: bool,
}

/// Every match of `query` in the corpus `chars`, whose first row is
/// `first_row`, keeping at most the newest `cap`.
#[must_use]
pub fn search(
    chars: &[TChar],
    widths: &[u8],
    clusters: &impl ClusterLookup,
    first_row: RowNumber,
    query: &str,
    cap: usize,
) -> Found {
    let mut matches = Vec::new();
    let mut start = 0;
    let mut row = 0;
    while start < chars.len() && !query.is_empty() {
        let end = chars[start..]
            .iter()
            .position(|cell| matches!(cell, TChar::NewLine))
            .map_or(chars.len(), |length| start + length);
        let number = first_row.saturating_add(row);
        matches.extend(
            row_matches(
                &chars[start..end],
                widths.get(start..end).unwrap_or_default(),
                clusters,
                query,
            )
            .into_iter()
            .map(|(col_start, col_end)| MatchSpan {
                row: number,
                col_start,
                col_end,
            }),
        );
        start = end + 1;
        row += 1;
    }
    let capped = matches.len() > cap;
    if capped {
        matches.drain(..matches.len() - cap);
    }
    Found { matches, capped }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::cluster_table::ClusterTable;

    use super::*;

    fn chars(text: &str) -> Vec<TChar> {
        text.chars()
            .map(|c| {
                if c == '\n' {
                    TChar::NewLine
                } else {
                    TChar::from(c)
                }
            })
            .collect()
    }

    fn widths(cells: &[TChar]) -> Vec<u8> {
        cells
            .iter()
            .map(|cell| match cell {
                TChar::NewLine => 0,
                TChar::Utf8(..) => 2,
                _ => 1,
            })
            .collect()
    }

    /// `(row, col_start, col_end)` of every match.
    fn found(text: &str, query: &str, cap: usize) -> (Vec<(usize, usize, usize)>, bool) {
        let cells = chars(text);
        let widths = widths(&cells);
        let found = search(
            &cells,
            &widths,
            &ClusterTable::new(),
            RowNumber::ZERO,
            query,
            cap,
        );
        let matches = found
            .matches
            .iter()
            .map(|m| {
                (
                    m.row.rows_after(RowNumber::ZERO).unwrap(),
                    m.col_start,
                    m.col_end,
                )
            })
            .collect();
        (matches, found.capped)
    }

    #[test]
    fn matches_are_per_row_leftmost_and_do_not_overlap() {
        assert_eq!(found("aaaaa", "aa", 9).0, [(0, 0, 1), (0, 2, 3)]);
        assert_eq!(found("ab\nab", "ab", 9).0, [(0, 0, 1), (1, 0, 1)]);
        assert_eq!(found("xy\nxy", "yx", 9).0, []);
        assert_eq!(found("\n\nx", "x", 9).0, [(2, 0, 0)]);
        assert_eq!(found("abc", "", 9).0, []);
        assert_eq!(found("Abc", "a", 9).0, []);
    }

    #[test]
    fn a_wide_cell_counts_both_its_columns() {
        assert_eq!(
            found("a\u{6f22}b\u{6f22}", "\u{6f22}", 9).0,
            [(0, 1, 2), (0, 4, 5)]
        );
        assert_eq!(found("\u{6f22}b", "b", 9).0, [(0, 2, 2)]);
    }

    #[test]
    fn past_the_cap_the_newest_are_kept() {
        assert_eq!(
            found("a a\na a", "a", 4),
            (vec![(0, 0, 0), (0, 2, 2), (1, 0, 0), (1, 2, 2)], false)
        );
        assert_eq!(
            found("a a\na a", "a", 3),
            (vec![(0, 2, 2), (1, 0, 0), (1, 2, 2)], true)
        );
    }
}
