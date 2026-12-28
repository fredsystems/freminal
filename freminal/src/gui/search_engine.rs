// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The bounded search engine behind scrollback search.
//!
//! A search corpus is turned into a [`SearchText`] once: the rows' text plus,
//! only for the rows that need it, where each cell starts. A query is compiled
//! into a [`CompiledQuery`], which is reused while the query stays the same,
//! and [`SearchText::scan`] matches one against the other.
//!
//! Nothing here knows about the GUI. Every type owns what it needs and can be
//! moved to another thread.
//!
//! Query text, corpus text and patterns are private to the user, so none of
//! them appears in the `Debug` output of these types.

use std::borrow::Cow;
use std::fmt;

use freminal_common::buffer_states::{
    cluster_table::ClusterLookup,
    row_number::RowNumber,
    tchar::{TCHAR_MAX_UTF8_LEN, TChar},
};
use regex::{Regex, RegexBuilder};

// ---------------------------------------------------------------------------
//  Limits
// ---------------------------------------------------------------------------

/// The most matches a search keeps.
///
/// A query such as `.` matches every character of the scrollback, millions of
/// spans that would all be held and walked. No one steps through more than
/// this. When there are more, the newest are kept, because they are the ones
/// nearest the live screen.
pub const MATCH_CAP: usize = 100_000;

/// The most text a search reads, in bytes of UTF-8 (256 MiB).
///
/// The scrollback does not bound this by itself: the buffer stores the text of
/// a repeated text sizing block or long combining sequence once, up to 4,096
/// bytes for one column, and a search needs it written out for each. A few
/// kilobytes of output can repeat one across the whole scrollback. The newest rows are read, as many as
/// fit whole. 100,000 full rows of 200 four-byte characters are 80 MB.
///
/// Only text counts. Where each cell starts is held as well, but takes a fixed
/// size per cell, which the scrollback does bound.
pub const SEARCH_TEXT_LIMIT: usize = 256 * (1 << 20);

/// The longest query, in characters.
///
/// The search field stops accepting input here. A search term or a pattern
/// typed by hand is far shorter; only a paste of the wrong thing is longer,
/// and compiling and matching it would cost time for no useful result.
pub const QUERY_CHAR_LIMIT: usize = 1_024;

/// The most memory a compiled pattern may take.
///
/// This is the `regex` crate's own default, written down so that it cannot
/// change unnoticed. A much smaller limit would refuse ordinary patterns: a
/// Unicode `\w` is large and a counted repetition copies it, so
/// `(?i)\w{0,60}zq` needs more than a mebibyte.
pub const REGEX_SIZE_LIMIT: usize = 10 * (1 << 20);

/// The most memory the regex engine's lazy DFA may cache.
///
/// The `regex` crate's own default, written down for the same reason. Going
/// over it does not fail a search: the engine falls back to a slower matcher.
pub const REGEX_DFA_SIZE_LIMIT: usize = 2 * (1 << 20);

// ---------------------------------------------------------------------------
//  Queries
// ---------------------------------------------------------------------------

/// How a query's text is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuerySyntax {
    /// The text is searched for as written.
    Literal,
    /// The text is a regular expression.
    Regex,
}

/// Whether letter case has to agree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseMatching {
    /// Only the same case matches.
    Sensitive,
    /// Either case matches, by Unicode simple case folding: one character
    /// folds to one character, so `é` matches `É` but `ß` does not match `SS`.
    Insensitive,
}

/// What to search for.
#[derive(Clone, PartialEq, Eq)]
pub struct SearchQuery {
    /// The text the user typed.
    pub text: String,
    /// How [`Self::text`] is read.
    pub syntax: QuerySyntax,
    /// Whether letter case has to agree.
    pub case: CaseMatching,
}

impl fmt::Debug for SearchQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchQuery")
            .field("text_len", &self.text.len())
            .field("syntax", &self.syntax)
            .field("case", &self.case)
            .finish()
    }
}

/// Why a query could not be searched for. The `Display` form is one line, for
/// the search bar.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum QueryError {
    /// The query is not a valid regular expression.
    #[error("Invalid pattern: {reason}")]
    InvalidPattern {
        /// What is wrong with it, as one short phrase that does not quote the
        /// pattern.
        reason: String,
    },
    /// The query is a valid regular expression, but compiling it would take
    /// more memory than [`REGEX_SIZE_LIMIT`].
    #[error("Pattern too large")]
    PatternTooLarge,
    /// The query is longer than [`QUERY_CHAR_LIMIT`].
    ///
    /// The search field cannot produce one. It is refused rather than cut
    /// short, because a cut pattern would search for something else.
    #[error("Query too long")]
    QueryTooLong,
}

impl From<regex::Error> for QueryError {
    fn from(error: regex::Error) -> Self {
        match error {
            regex::Error::CompiledTooBig(_) => Self::PatternTooLarge,
            other => {
                // The message quotes the pattern over several lines, marks the
                // place, and ends with a line `error: <reason>`.
                let message = other.to_string();
                let reason = message
                    .lines()
                    .rev()
                    .find_map(|line| line.strip_prefix("error: "))
                    .unwrap_or("not a valid regular expression");
                Self::InvalidPattern {
                    reason: reason.to_owned(),
                }
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    /// How many queries this thread has compiled, so that a test can tell a
    /// reused compilation from a repeated one.
    pub(super) static COMPILATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many corpora this thread has extracted, and how many scans it has
    /// begun, so that a test can tell which thread does the work.
    pub(super) static EXTRACTIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(super) static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A [`SearchQuery`] ready to be matched.
///
/// A literal query is compiled as an escaped pattern, so that both syntaxes
/// share one matcher and agree on what ignoring case means.
#[derive(Clone)]
pub struct CompiledQuery {
    query: SearchQuery,
    regex: Regex,
}

impl CompiledQuery {
    /// Compile `query`.
    ///
    /// # Errors
    ///
    /// When the query is longer than [`QUERY_CHAR_LIMIT`], is not a valid
    /// regular expression, or compiles to more than [`REGEX_SIZE_LIMIT`].
    pub fn new(query: SearchQuery) -> Result<Self, QueryError> {
        if query.text.chars().nth(QUERY_CHAR_LIMIT).is_some() {
            return Err(QueryError::QueryTooLong);
        }
        #[cfg(test)]
        COMPILATIONS.with(|count| count.set(count.get() + 1));

        // In a block of its own: the pattern borrows the query, which moves
        // into the result.
        let regex = {
            let pattern = match query.syntax {
                QuerySyntax::Literal => Cow::Owned(regex::escape(&query.text)),
                QuerySyntax::Regex => Cow::Borrowed(query.text.as_str()),
            };
            RegexBuilder::new(&pattern)
                .case_insensitive(query.case == CaseMatching::Insensitive)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
                .build()?
        };
        Ok(Self { query, regex })
    }
}

impl fmt::Debug for CompiledQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CompiledQuery")
            .field("query", &self.query)
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------
//  Results and control
// ---------------------------------------------------------------------------

/// A single search match span within the terminal buffer.
///
/// `row` is a stable logical [`RowNumber`], so a match stays
/// attached to its text while scrollback rows are evicted. `col_start` and
/// `col_end` are inclusive display-column indices within that row.
///
/// When rendering highlights, only matches whose row falls within the
/// visible window are converted to screen-relative coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchSpan {
    /// Logical number of the matching row.
    pub row: RowNumber,
    /// First matching column (inclusive).
    pub col_start: usize,
    /// Last matching column (inclusive).
    pub col_end: usize,
}

/// Whether the matches of a search are all there are.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum MatchTotal {
    /// Every match was returned.
    #[default]
    Exact,
    /// [`MATCH_CAP`] matches were returned and there is at least one more.
    Capped,
}

/// Which rows a search read.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SearchedRows {
    /// All of them.
    #[default]
    All,
    /// Only the newest: the older ones did not fit in [`SEARCH_TEXT_LIMIT`].
    NewestOnly,
}

/// What a finished scan found.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SearchResults {
    /// The matches in document order: oldest row first, left to right within
    /// a row.
    pub matches: Vec<MatchSpan>,
    /// Whether there are more matches than [`Self::matches`] holds.
    pub total: MatchTotal,
    /// Whether every row was read. Finding nothing in the newest rows says
    /// nothing about the older ones.
    pub searched: SearchedRows,
}

/// How a scan ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanOutcome {
    /// The scan ran to its end.
    Finished(SearchResults),
    /// The [`ScanControl`] stopped it, and what it had found is discarded.
    Abandoned,
}

/// Whether a scan goes on to its next row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStep {
    /// Read the next row.
    Continue,
    /// Stop: the result is no longer wanted.
    Abandon,
}

/// Lets the caller of [`SearchText::scan`] stop it.
///
/// A scan has no time limit. It is bounded by [`MATCH_CAP`] and by whoever
/// implements this.
pub trait ScanControl {
    /// Asked before each row is read.
    fn before_row(&mut self) -> ScanStep;
}

/// A [`ScanControl`] that never stops the scan.
#[derive(Debug, Default, Clone, Copy)]
pub struct Uninterrupted;

impl ScanControl for Uninterrupted {
    fn before_row(&mut self) -> ScanStep {
        ScanStep::Continue
    }
}

// ---------------------------------------------------------------------------
//  Text
// ---------------------------------------------------------------------------

/// Where one row ends in the shared buffers of a [`SearchText`]. It starts
/// where the row before it ends.
#[derive(Clone, Copy)]
struct RowEnd {
    text: usize,
    marks: usize,
}

/// Where a cell starts, both as a byte of its row's text and as a display
/// column.
#[derive(Clone, Copy)]
struct CellMark {
    byte: usize,
    col: usize,
}

/// One row of a [`SearchText`].
struct Row<'a> {
    text: &'a str,
    /// One mark per cell and one more for the end of the row. Empty when every
    /// cell is one ASCII byte in one column, so that a byte's offset is its
    /// column.
    marks: &'a [CellMark],
}

impl Row<'_> {
    /// The first and last display column of the cells holding the bytes
    /// `start..end` of the row's text.
    ///
    /// A cell is covered when any of its bytes is in the range, so a match
    /// ending partway through a cell (the base letter of a cell that also
    /// holds a combining mark) covers the whole cell, and a wide cell counts
    /// both its columns. `None` for an empty range or one covering no column.
    fn columns(&self, start: usize, end: usize) -> Option<(usize, usize)> {
        let last = end.checked_sub(1).filter(|&last| last >= start)?;
        if self.marks.is_empty() {
            return Some((start, last));
        }
        let cell_of = |byte: usize| {
            self.marks
                .partition_point(|mark| mark.byte <= byte)
                .checked_sub(1)
        };
        let col_start = self.marks.get(cell_of(start)?)?.col;
        let col_end = self.marks.get(cell_of(last)? + 1)?.col;
        (col_end > col_start).then(|| (col_start, col_end - 1))
    }
}

/// The text of a search corpus, row by row.
pub struct SearchText {
    /// The stable row number of the first row.
    first_row: RowNumber,
    /// Every row's text, with no separators.
    text: String,
    rows: Vec<RowEnd>,
    /// The marks of the rows that need them; see [`Row::marks`].
    marks: Vec<CellMark>,
    /// Whether the corpus had older rows that are not here.
    searched: SearchedRows,
}

/// The text of `cell`. A damaged cell reads as U+FFFD.
fn cell_text<'a>(cell: &'a TChar, clusters: &'a impl ClusterLookup) -> &'a str {
    std::str::from_utf8(cell.as_bytes_with(clusters)).unwrap_or("\u{FFFD}")
}

/// The length of [`cell_text`], without decoding a cell whose length is known.
fn cell_text_len(cell: &TChar, clusters: &impl ClusterLookup) -> usize {
    match cell {
        TChar::Ascii(byte) if byte.is_ascii() => 1,
        TChar::Space => 1,
        _ => cell_text(cell, clusters).len(),
    }
}

/// The newest rows of a corpus whose text fits in a limit.
struct NewestRows {
    /// Index of their first cell.
    start: usize,
    /// The bytes to set aside for their text: its length where that had to be
    /// measured, and otherwise one for each cell.
    capacity: usize,
}

impl NewestRows {
    /// Take whole rows from the end of `chars` while their text is no longer
    /// than `limit`. Reads no further back than the first row that does not
    /// fit.
    fn fitting(chars: &[TChar], clusters: &impl ClusterLookup, limit: usize) -> Self {
        // Only a cluster can be longer than an inline cell. Without any, most
        // text is known to fit by the number of its cells.
        if chars.len().saturating_mul(TCHAR_MAX_UTF8_LEN) <= limit
            && !chars.iter().any(|cell| matches!(cell, TChar::Cluster(_)))
        {
            return Self {
                start: 0,
                capacity: chars.len(),
            };
        }
        let mut kept = Self {
            start: chars.len(),
            capacity: 0,
        };
        let mut text_len: usize = 0;
        for (index, cell) in chars.iter().enumerate().rev() {
            if matches!(cell, TChar::NewLine) {
                // The row after this one is complete, and fits.
                kept = Self {
                    start: index + 1,
                    capacity: text_len,
                };
                continue;
            }
            text_len = text_len.saturating_add(cell_text_len(cell, clusters));
            if text_len > limit {
                return kept;
            }
        }
        Self {
            start: 0,
            capacity: text_len,
        }
    }
}

impl SearchText {
    /// Extract the text of a corpus.
    ///
    /// `chars` holds rows separated by [`TChar::NewLine`] and `widths` the
    /// stored column span of each entry. Columns come from those spans, never
    /// from the text, so a cell carrying an attached zero-width mark takes the
    /// one column the buffer gave it and a wide cell takes two. A span missing
    /// from a short slice counts as one column (a caller bug, caught by a
    /// debug assertion). Row `i` is numbered `first_row + i`.
    ///
    /// At most [`SEARCH_TEXT_LIMIT`] bytes of text are taken, from the newest
    /// rows.
    #[must_use]
    pub fn extract(
        chars: &[TChar],
        widths: &[u8],
        clusters: &impl ClusterLookup,
        first_row: RowNumber,
    ) -> Self {
        Self::extract_within(chars, widths, clusters, first_row, SEARCH_TEXT_LIMIT)
    }

    /// [`Self::extract`] with a limit of `limit` bytes.
    fn extract_within(
        chars: &[TChar],
        widths: &[u8],
        clusters: &impl ClusterLookup,
        first_row: RowNumber,
        limit: usize,
    ) -> Self {
        debug_assert_eq!(
            chars.len(),
            widths.len(),
            "corpus widths must be parallel to corpus chars"
        );
        #[cfg(test)]
        EXTRACTIONS.with(|count| count.set(count.get() + 1));
        let NewestRows { start, capacity } = NewestRows::fitting(chars, clusters, limit);
        let (skipped, chars) = chars.split_at(start);
        let widths = widths.get(start..).unwrap_or_default();
        // Every row left out ends with a newline.
        let skipped_rows = skipped
            .iter()
            .filter(|cell| matches!(cell, TChar::NewLine))
            .count();
        let mut extracted = Self {
            first_row: first_row.saturating_add(skipped_rows),
            text: String::with_capacity(capacity),
            rows: Vec::new(),
            marks: Vec::new(),
            searched: if start == 0 {
                SearchedRows::All
            } else {
                SearchedRows::NewestOnly
            },
        };
        let mut row_start = 0;
        let mut marks_start = 0;
        let mut col = 0;
        for (index, cell) in chars.iter().enumerate() {
            if matches!(cell, TChar::NewLine) {
                extracted.end_row(row_start, marks_start, col);
                row_start = extracted.text.len();
                marks_start = extracted.marks.len();
                col = 0;
                continue;
            }
            // A cell takes its columns whether or not its bytes decode, so a
            // damaged cell cannot shift every later match on the row.
            let text = cell_text(cell, clusters);
            let width = widths.get(index).copied().map_or(1, usize::from);
            let byte = extracted.text.len() - row_start;
            let one_to_one = text.len() == 1 && width == 1;
            let marked = extracted.marks.len() > marks_start;
            if !marked && !one_to_one {
                // The first cell of the row that needs marks: every cell
                // before it was one byte in one column.
                extracted
                    .marks
                    .extend((0..byte).map(|at| CellMark { byte: at, col: at }));
            }
            if marked || !one_to_one {
                extracted.marks.push(CellMark { byte, col });
            }
            extracted.text.push_str(text);
            col += width;
        }
        if !matches!(chars.last(), None | Some(TChar::NewLine)) {
            extracted.end_row(row_start, marks_start, col);
        }
        extracted.text.shrink_to_fit();
        extracted.marks.shrink_to_fit();
        extracted
    }

    /// Close the row that started at `row_start` in the text and `marks_start`
    /// in the marks, and is `cols` columns long.
    fn end_row(&mut self, row_start: usize, marks_start: usize, cols: usize) {
        if self.marks.len() > marks_start {
            self.marks.push(CellMark {
                byte: self.text.len() - row_start,
                col: cols,
            });
        }
        self.rows.push(RowEnd {
            text: self.text.len(),
            marks: self.marks.len(),
        });
    }

    /// Row `index`, or `None` past the last.
    fn row(&self, index: usize) -> Option<Row<'_>> {
        let end = *self.rows.get(index)?;
        let start = index
            .checked_sub(1)
            .and_then(|previous| self.rows.get(previous).copied())
            .unwrap_or(RowEnd { text: 0, marks: 0 });
        Some(Row {
            text: self.text.get(start.text..end.text)?,
            marks: self.marks.get(start.marks..end.marks)?,
        })
    }

    /// Search the rows for `query`, newest first.
    ///
    /// Matching is per row: no match crosses a row boundary, and `^` and `$`
    /// are the start and end of a row. Empty matches are skipped. At most
    /// [`MATCH_CAP`] matches are returned, the newest ones.
    pub fn scan(&self, query: &CompiledQuery, control: &mut impl ScanControl) -> ScanOutcome {
        #[cfg(test)]
        SCANS.with(|count| count.set(count.get() + 1));
        if query.query.text.is_empty() {
            return ScanOutcome::Finished(SearchResults::default());
        }
        let mut results = SearchResults {
            searched: self.searched,
            ..SearchResults::default()
        };
        // The columns of one row's matches, left to right: the last ones, no
        // more than there is room for. A row can hold far more matches than it
        // has columns, because a single text sizing block can carry thousands
        // of characters in one column.
        let mut found = Vec::new();
        for index in (0..self.rows.len()).rev() {
            if control.before_row() == ScanStep::Abandon {
                return ScanOutcome::Abandoned;
            }
            let Some(row) = self.row(index) else {
                continue;
            };
            let mut spans = query
                .regex
                .find_iter(row.text)
                .filter_map(|hit| row.columns(hit.start(), hit.end()));
            let room = MATCH_CAP.saturating_sub(results.matches.len());
            if room == 0 {
                // Full. One more match anywhere makes the total a capped one.
                if spans.next().is_some() {
                    results.total = MatchTotal::Capped;
                    break;
                }
                continue;
            }
            results.total = keep_last(&mut found, spans, room);
            let number = self.first_row.saturating_add(index);
            // Newest first, so reversed here and put back in order at the end.
            results
                .matches
                .extend(found.iter().rev().map(|&(col_start, col_end)| MatchSpan {
                    row: number,
                    col_start,
                    col_end,
                }));
            if results.total == MatchTotal::Capped {
                break;
            }
        }
        results.matches.reverse();
        ScanOutcome::Finished(results)
    }
}

/// Put the last `room` of `spans` in `kept`, in order, holding no more than
/// that at any time. `Capped` when there were more.
fn keep_last<T>(kept: &mut Vec<T>, mut spans: impl Iterator<Item = T>, room: usize) -> MatchTotal {
    kept.clear();
    kept.extend(spans.by_ref().take(room));
    if kept.len() < room {
        // All of them. Asking for another would search the row's end again.
        return MatchTotal::Exact;
    }
    let mut total = MatchTotal::Exact;
    // Past the room, each one more takes the place of the oldest kept.
    let mut oldest = 0;
    for span in spans {
        total = MatchTotal::Capped;
        if let Some(slot) = kept.get_mut(oldest) {
            *slot = span;
        }
        oldest = if oldest + 1 < kept.len() {
            oldest + 1
        } else {
            0
        };
    }
    kept.rotate_left(oldest);
    total
}

impl fmt::Debug for SearchText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchText")
            .field("first_row", &self.first_row)
            .field("rows", &self.rows.len())
            .field("text_len", &self.text.len())
            .finish_non_exhaustive()
    }
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::test_support::natural_widths;

    use freminal_common::buffer_states::cluster_table::ClusterTable;
    use proptest::prelude::*;

    fn literal(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.to_owned(),
            syntax: QuerySyntax::Literal,
            case: CaseMatching::Insensitive,
        }
    }

    fn pattern(text: &str) -> SearchQuery {
        SearchQuery {
            syntax: QuerySyntax::Regex,
            ..literal(text)
        }
    }

    fn compiled(query: SearchQuery) -> CompiledQuery {
        CompiledQuery::new(query).expect("the query compiles")
    }

    /// The text of `rows`, numbered from zero.
    fn text_of<S: AsRef<str>>(rows: &[S]) -> SearchText {
        let mut chars = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                chars.push(TChar::NewLine);
            }
            chars.extend(row.as_ref().chars().map(TChar::from));
        }
        SearchText::extract(
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
        )
    }

    fn scan(text: &SearchText, query: SearchQuery) -> SearchResults {
        match text.scan(&compiled(query), &mut Uninterrupted) {
            ScanOutcome::Finished(results) => results,
            ScanOutcome::Abandoned => panic!("nothing abandons the scan"),
        }
    }

    /// `(row, col_start)` of every match.
    fn positions(results: &SearchResults) -> Vec<(u64, usize)> {
        results
            .matches
            .iter()
            .map(|m| {
                let row = m.row.rows_after(RowNumber::ZERO).expect("primary row");
                (u64::try_from(row).expect("small"), m.col_start)
            })
            .collect()
    }

    #[test]
    fn the_engine_can_be_moved_to_another_thread() {
        fn assert_send<T: Send>() {}
        assert_send::<SearchText>();
        assert_send::<CompiledQuery>();
        assert_send::<ScanOutcome>();
    }

    #[test]
    fn debug_output_holds_no_query_or_corpus_text() {
        let text = text_of(&["secret"]);
        let query = compiled(literal("secret"));
        let printed = format!("{text:?} {query:?} {:?}", literal("secret"));
        assert!(!printed.contains("secret"), "{printed}");
    }

    // ── Rows ──────────────────────────────────────────────────────────────

    #[test]
    fn rows_are_split_at_newlines_and_a_trailing_one_adds_none() {
        let none = ClusterTable::new();
        for (chars, expected) in [
            (vec![], 0),
            (vec![TChar::NewLine], 1),
            (vec![TChar::Ascii(b'a'), TChar::NewLine], 1),
            (vec![TChar::Ascii(b'a'), TChar::NewLine, TChar::NewLine], 2),
            (
                vec![TChar::Ascii(b'a'), TChar::NewLine, TChar::Ascii(b'b')],
                2,
            ),
        ] {
            let text = SearchText::extract(&chars, &natural_widths(&chars), &none, RowNumber::ZERO);
            assert_eq!(text.rows.len(), expected, "{chars:?}");
        }
    }

    #[test]
    fn only_rows_that_are_not_one_byte_per_column_keep_column_data() {
        let text = text_of(&["plain ascii", "a\u{4E16}b", "", "also plain"]);
        let marked: Vec<bool> = (0..4)
            .map(|index| !text.row(index).expect("row").marks.is_empty())
            .collect();
        assert_eq!(marked, [false, true, false, false]);
    }

    #[test]
    fn anchors_are_the_ends_of_a_row_and_no_match_crosses_rows() {
        let text = text_of(&["xy", "xy"]);
        assert_eq!(positions(&scan(&text, pattern("^x"))), [(0, 0), (1, 0)]);
        assert_eq!(positions(&scan(&text, pattern("y$"))), [(0, 1), (1, 1)]);
        // The end of the first row and the start of the second.
        assert_eq!(positions(&scan(&text, pattern("yx"))), []);
    }

    #[test]
    fn empty_matches_and_an_empty_query_find_nothing() {
        let text = text_of(&["abc"]);
        assert_eq!(scan(&text, pattern("x*")).matches, []);
        assert_eq!(scan(&text, literal("")).matches, []);
        assert_eq!(scan(&text, pattern("")).matches, []);
    }

    #[test]
    fn extract_keeps_every_code_point_of_a_cell() {
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";
        let stacked = "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let mut table = ClusterTable::new();
        let chars = vec![
            TChar::Ascii(b'a'),
            TChar::from_cluster("e\u{0301}", &mut table),
            TChar::from_cluster("\u{0915}\u{093F}", &mut table),
            TChar::from_cluster(family, &mut table),
            TChar::from_cluster(stacked, &mut table),
            TChar::Ascii(b'b'),
        ];
        assert!(matches!(chars[1], TChar::Utf8(..)));
        assert!(matches!(chars[3], TChar::Cluster(_)));
        assert!(matches!(chars[4], TChar::Cluster(_)));
        let widths = [1, 1, 1, 2, 1, 1];

        let text = SearchText::extract(&chars, &widths, &table, RowNumber::ZERO);
        let row = text.row(0).expect("one row");
        assert_eq!(
            row.text,
            format!("ae\u{0301}\u{0915}\u{093F}{family}{stacked}b")
        );
        assert_eq!(
            row.columns(row.text.len() - 1, row.text.len()),
            Some((6, 6)),
            "b is at column 6"
        );
    }

    // ── Case folding ──────────────────────────────────────────────────────

    #[test]
    fn ignoring_case_folds_unicode_in_both_syntaxes() {
        let text = text_of(&["\u{C9}t\u{C9}"]);
        for query in [literal("\u{E9}"), pattern("\u{E9}")] {
            assert_eq!(positions(&scan(&text, query)), [(0, 0), (0, 2)]);
        }
        for query in [literal("\u{E9}"), pattern("\u{E9}")] {
            let query = SearchQuery {
                case: CaseMatching::Sensitive,
                ..query
            };
            assert_eq!(scan(&text, query).matches, []);
        }
    }

    /// Folding is one character to one character, and the two syntaxes agree
    /// on it.
    #[test]
    fn neither_syntax_folds_sharp_s_to_two_letters() {
        let text = text_of(&["STRASSE"]);
        assert_eq!(scan(&text, literal("stra\u{DF}e")).matches, []);
        assert_eq!(scan(&text, pattern("stra\u{DF}e")).matches, []);
    }

    #[test]
    fn a_literal_query_is_not_read_as_a_pattern() {
        let text = text_of(&["a.c abc (x)"]);
        assert_eq!(positions(&scan(&text, literal("a.c"))), [(0, 0)]);
        assert_eq!(positions(&scan(&text, literal("(x)"))), [(0, 8)]);
    }

    // ── The match cap ─────────────────────────────────────────────────────

    /// Rows of `a`, as many per row as `counts` says.
    fn rows_of_a(counts: &[usize]) -> SearchText {
        let rows: Vec<String> = counts.iter().map(|&count| "a".repeat(count)).collect();
        text_of(&rows)
    }

    /// Row lengths adding up to `total`.
    fn lengths(total: usize) -> Vec<usize> {
        let mut counts = vec![1_000; total / 1_000];
        if total % 1_000 > 0 {
            counts.push(total % 1_000);
        }
        counts
    }

    #[test]
    fn the_match_cap_is_exact_up_to_the_limit_and_capped_past_it() {
        for (there, returned, total) in [
            (MATCH_CAP - 1, MATCH_CAP - 1, MatchTotal::Exact),
            (MATCH_CAP, MATCH_CAP, MatchTotal::Exact),
            (MATCH_CAP + 1, MATCH_CAP, MatchTotal::Capped),
        ] {
            let results = scan(&rows_of_a(&lengths(there)), literal("a"));
            assert_eq!(results.matches.len(), returned, "{there} matches");
            assert_eq!(results.total, total, "{there} matches");
        }
    }

    #[test]
    fn older_rows_without_a_match_do_not_make_a_full_result_capped() {
        let mut rows = vec!["z".repeat(3); 2];
        rows.extend(lengths(MATCH_CAP).iter().map(|&count| "a".repeat(count)));
        let results = scan(&text_of(&rows), literal("a"));
        assert_eq!(results.matches.len(), MATCH_CAP);
        assert_eq!(results.total, MatchTotal::Exact);
    }

    /// The newer rows fill the cap exactly at the end of a row, so the one
    /// match too many is only seen by reading on. A scan that stopped once it
    /// was full would call the total exact, and the counter would show it
    /// without its `+`.
    #[test]
    fn a_match_in_a_row_older_than_a_full_result_makes_it_capped() {
        let mut rows = vec!["a".to_owned(), "zzz".to_owned()];
        rows.extend(lengths(MATCH_CAP).iter().map(|&count| "a".repeat(count)));
        let results = scan(&text_of(&rows), literal("a"));
        assert_eq!(results.matches.len(), MATCH_CAP);
        assert_eq!(results.total, MatchTotal::Capped);
        assert_eq!(positions(&results).first(), Some(&(2, 0)));
    }

    // ── The text limit ────────────────────────────────────────────────────

    /// Rows of `a`, `lens` long, oldest first and numbered from zero, read
    /// with a limit of `limit` bytes.
    fn limited(lens: &[usize], limit: usize) -> SearchText {
        let mut chars = Vec::new();
        for &len in lens {
            chars.resize(chars.len() + len, TChar::Ascii(b'a'));
            chars.push(TChar::NewLine);
        }
        SearchText::extract_within(
            &chars,
            &natural_widths(&chars),
            &ClusterTable::new(),
            RowNumber::ZERO,
            limit,
        )
    }

    #[test]
    fn the_newest_rows_that_fit_whole_are_read() {
        use SearchedRows::{All, NewestOnly};
        for (what, limit, rows, first, searched) in [
            ("a row under the limit", 40, 3, 0, All),
            ("exactly at the limit", 30, 3, 0, All),
            ("one byte over it", 29, 2, 1, NewestOnly),
            ("a row over it", 20, 2, 1, NewestOnly),
            ("room for one row", 19, 1, 2, NewestOnly),
            ("no row fits", 9, 0, 3, NewestOnly),
        ] {
            let text = limited(&[10, 10, 10], limit);
            assert_eq!(text.searched, searched, "{what}");
            assert_eq!(text.rows.len(), rows, "{what}");
            assert_eq!(text.text.len(), rows * 10, "{what}");
            assert_eq!(text.text.capacity(), text.text.len(), "{what}");
            // The rows keep the numbers they have in the buffer.
            assert_eq!(text.first_row, RowNumber::ZERO.saturating_add(first));
            let results = scan(&text, literal("aaaaaaaaaa"));
            let expected: Vec<(u64, usize)> = (first..3)
                .map(|row| (u64::try_from(row).expect("small"), 0))
                .collect();
            assert_eq!(positions(&results), expected, "{what}");
            assert_eq!(results.searched, searched, "{what}");
        }
    }

    /// The widths are cut at the same cell as the text: the row that is left
    /// out is narrow and the one that stays is not.
    #[test]
    fn a_kept_row_keeps_its_own_widths() {
        let mut chars = vec![TChar::Ascii(b'a'); 4];
        chars.push(TChar::NewLine);
        chars.extend([TChar::from('\u{4E16}'), TChar::Ascii(b'b')]);
        let widths = [1, 1, 1, 1, 0, 2, 1];
        let text =
            SearchText::extract_within(&chars, &widths, &ClusterTable::new(), RowNumber::ZERO, 4);
        assert_eq!(text.searched, SearchedRows::NewestOnly);
        assert_eq!(positions(&scan(&text, literal("b"))), [(1, 2)]);
    }

    #[test]
    fn a_row_that_does_not_fit_hides_the_shorter_ones_above_it() {
        // The rows read have no gaps, so what was not searched is one block.
        let text = limited(&[1, 50, 1], 10);
        assert_eq!(text.rows.len(), 1);
        assert_eq!(text.searched, SearchedRows::NewestOnly);
    }

    #[test]
    fn a_last_row_with_no_newline_counts_towards_the_limit() {
        let chars = [
            TChar::Ascii(b'a'),
            TChar::NewLine,
            TChar::Ascii(b'b'),
            TChar::Ascii(b'c'),
        ];
        for (limit, start, text_len) in [(3, 0, 3), (2, 2, 2), (1, 4, 0)] {
            let kept = NewestRows::fitting(&chars, &ClusterTable::new(), limit);
            assert_eq!((kept.start, kept.capacity), (start, text_len), "{limit}");
        }
    }

    /// Text known to fit by its cells is not measured. The longest inline cells
    /// must not get past the limit that way.
    #[test]
    fn the_longest_inline_cells_are_held_to_the_limit() {
        let longest = TChar::Utf8([b'x'; TCHAR_MAX_UTF8_LEN], 14);
        let chars = [longest, TChar::NewLine, longest];
        for (limit, start) in [(3 * 14, 0), (3 * 14 - 1, 0), (2 * 14, 0), (2 * 14 - 1, 2)] {
            let kept = NewestRows::fitting(&chars, &ClusterTable::new(), limit);
            assert_eq!(kept.start, start, "{limit}");
        }
    }

    /// The limit itself, with the repeated blocks it exists for. Only measured,
    /// not written out.
    #[test]
    fn the_text_limit_counts_a_repeated_block_every_time() {
        let mut clusters = ClusterTable::new();
        let id = clusters
            .intern_multicell(&"x".repeat(4096))
            .expect("there is room for one");
        // 65,536 blocks of 4,096 bytes are the limit exactly.
        let row = 256;
        let mut chars = vec![TChar::Cluster(id); row * 256];
        assert_eq!(chars.len() * 4096, SEARCH_TEXT_LIMIT);
        for at in (1..256).rev() {
            chars.insert(at * row, TChar::NewLine);
        }
        let start_with = |top: &[TChar]| {
            let chars = [top, &chars].concat();
            NewestRows::fitting(&chars, &clusters, SEARCH_TEXT_LIMIT).start
        };
        assert_eq!(start_with(&[]), 0, "at the limit");
        assert_eq!(start_with(&[TChar::NewLine]), 0, "a blank row adds nothing");
        let over = [TChar::Ascii(b'a'), TChar::NewLine];
        assert_eq!(start_with(&over), 2, "one byte over");
        assert_eq!(
            NewestRows::fitting(&chars[row + 1..], &clusters, SEARCH_TEXT_LIMIT).start,
            0,
            "a row under"
        );
    }

    #[test]
    fn a_search_can_pass_both_limits() {
        let text = limited(&[10, MATCH_CAP + 5], MATCH_CAP + 5);
        let results = scan(&text, literal("a"));
        assert_eq!(results.total, MatchTotal::Capped);
        assert_eq!(results.searched, SearchedRows::NewestOnly);
        assert_eq!(results.matches.len(), MATCH_CAP);

        let text = limited(&[10, MATCH_CAP], MATCH_CAP);
        let results = scan(&text, literal("a"));
        assert_eq!(results.total, MatchTotal::Exact, "all that were read");
        assert_eq!(results.searched, SearchedRows::NewestOnly);
    }

    /// One row alone can pass the cap: a program can put thousands of
    /// characters in each column of it.
    #[test]
    fn one_row_past_the_cap_keeps_its_rightmost_matches() {
        let results = scan(&rows_of_a(&[MATCH_CAP + 5]), literal("a"));
        assert_eq!(results.total, MatchTotal::Capped);
        assert_eq!(results.matches.len(), MATCH_CAP);
        assert_eq!(results.matches[0].col_start, 5);
        assert_eq!(results.matches[MATCH_CAP - 1].col_start, MATCH_CAP + 4);
    }

    #[test]
    fn keeping_the_last_matches_never_holds_more_than_there_is_room_for() {
        for (there, total) in [
            (9, MatchTotal::Exact),
            (10, MatchTotal::Exact),
            (11, MatchTotal::Capped),
            (100_000, MatchTotal::Capped),
        ] {
            let mut kept = Vec::new();
            assert_eq!(keep_last(&mut kept, 0..there, 10), total, "{there}");
            let expected: Vec<i32> = ((there - 10).max(0)..there).collect();
            assert_eq!(kept, expected);
            assert!(kept.capacity() <= 40, "held {} at once", kept.capacity());
        }
    }

    /// The cap falls inside the oldest row, which gives up its leftmost
    /// matches, and the result stays in document order.
    #[test]
    fn the_match_cap_keeps_the_newest_matches_in_document_order() {
        let mut counts = vec![3];
        counts.extend(lengths(MATCH_CAP - 1));
        let results = scan(&rows_of_a(&counts), literal("a"));
        assert_eq!(results.total, MatchTotal::Capped);
        assert_eq!(results.matches.len(), MATCH_CAP);
        assert_eq!(positions(&results)[..3], [(0, 2), (1, 0), (1, 1)]);
        assert_eq!(
            positions(&results).last(),
            Some(&(u64::try_from(counts.len() - 1).expect("small"), 998))
        );
        assert!(
            results
                .matches
                .windows(2)
                .all(|pair| (pair[0].row, pair[0].col_start) < (pair[1].row, pair[1].col_start))
        );
    }

    // ── Cancelling ────────────────────────────────────────────────────────

    /// Stops the scan once it has let `rows` rows through.
    struct StopAfter {
        rows: usize,
        asked: usize,
    }

    impl ScanControl for StopAfter {
        fn before_row(&mut self) -> ScanStep {
            self.asked += 1;
            if self.asked > self.rows {
                ScanStep::Abandon
            } else {
                ScanStep::Continue
            }
        }
    }

    #[test]
    fn a_scan_stops_between_rows_when_told_to() {
        let text = text_of(&["a", "a", "a", "a"]);
        let mut control = StopAfter { rows: 2, asked: 0 };
        assert_eq!(
            text.scan(&compiled(literal("a")), &mut control),
            ScanOutcome::Abandoned
        );
        assert_eq!(control.asked, 3, "nothing is read after the refusal");
    }

    // ── The query and regex limits ────────────────────────────────────────

    #[test]
    fn the_query_limit_counts_characters_not_bytes() {
        for syntax in [QuerySyntax::Literal, QuerySyntax::Regex] {
            for (length, accepted) in [
                (QUERY_CHAR_LIMIT - 1, true),
                (QUERY_CHAR_LIMIT, true),
                (QUERY_CHAR_LIMIT + 1, false),
            ] {
                let query = SearchQuery {
                    text: "\u{E9}".repeat(length),
                    syntax,
                    case: CaseMatching::Insensitive,
                };
                let result = CompiledQuery::new(query);
                if accepted {
                    assert!(result.is_ok(), "{length} {syntax:?}");
                } else {
                    assert_eq!(result.err(), Some(QueryError::QueryTooLong));
                }
            }
        }
    }

    fn words(count: usize) -> SearchQuery {
        SearchQuery {
            case: CaseMatching::Sensitive,
            ..pattern(&format!(r"\w{{{count}}}"))
        }
    }

    /// The limit on compiled patterns is the one the `regex` crate applies by
    /// itself: the largest repetition that fits is the same for both.
    #[test]
    fn the_compiled_size_limit_refuses_exactly_what_the_crate_default_does() {
        assert_eq!(REGEX_SIZE_LIMIT, 10 * 1024 * 1024);
        let (mut fits, mut too_big) = (1, 2_000);
        assert!(CompiledQuery::new(words(fits)).is_ok());
        assert!(CompiledQuery::new(words(too_big)).is_err());
        while too_big - fits > 1 {
            let middle = usize::midpoint(fits, too_big);
            if CompiledQuery::new(words(middle)).is_ok() {
                fits = middle;
            } else {
                too_big = middle;
            }
        }
        assert!(Regex::new(&words(fits).text).is_ok());
        assert!(Regex::new(&words(too_big).text).is_err());
        assert_eq!(
            CompiledQuery::new(words(too_big)).err(),
            Some(QueryError::PatternTooLarge)
        );
    }

    #[test]
    fn an_ordinary_counted_unicode_pattern_compiles() {
        assert!(CompiledQuery::new(pattern(r"(?i)\w{0,60}zq")).is_ok());
    }

    /// There is no observable boundary for the DFA cache: a pattern that
    /// overflows it is matched by a slower engine, and still found.
    #[test]
    fn a_pattern_that_overflows_the_dfa_cache_is_still_found() {
        assert_eq!(REGEX_DFA_SIZE_LIMIT, 2 * 1024 * 1024);
        let mut state = 1_u32;
        let mut row: String = std::iter::repeat_with(|| {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            if state & (1 << 16) == 0 { '0' } else { '1' }
        })
        .take(50_000)
        .collect();
        row.push('1');
        row.push_str(&"0".repeat(20));
        row.push('2');
        let results = scan(&text_of(&[row]), pattern("1[01]{20}2"));
        assert_eq!(positions(&results), [(0, 50_000)]);
    }

    // ── Errors ────────────────────────────────────────────────────────────

    fn compile_error(text: &str) -> QueryError {
        CompiledQuery::new(pattern(text)).expect_err("the pattern must be refused")
    }

    #[test]
    fn a_syntax_error_becomes_one_line_naming_the_problem() {
        let error = compile_error("(foo");
        assert_eq!(error.to_string(), "Invalid pattern: unclosed group");
    }

    #[test]
    fn a_syntax_error_never_quotes_the_pattern() {
        for text in [
            "(secret",
            "secret[",
            "secret{2,1}",
            "*secret",
            r"secret\p{Nope}",
        ] {
            let label = compile_error(text).to_string();
            assert!(!label.contains("secret"), "{text}: {label}");
            assert_eq!(label.lines().count(), 1, "{text}: {label}");
        }
    }

    #[test]
    fn a_pattern_over_the_size_limit_is_reported_as_too_large() {
        let error = compile_error(r"(\w{1000}){100}");
        assert_eq!(error, QueryError::PatternTooLarge);
        assert_eq!(error.to_string(), "Pattern too large");
    }

    // ── Columns against per-byte maps ─────────────────────────────────────

    /// A row's text and, for each of its bytes, the first column of the cell
    /// holding it and the column just past that cell. The plain and wasteful
    /// way to the columns [`Row::columns`] works out from its marks.
    struct PerByte {
        text: String,
        start: Vec<usize>,
        end: Vec<usize>,
    }

    fn per_byte(cells: &[(TChar, u8)], clusters: &ClusterTable) -> PerByte {
        let mut row = PerByte {
            text: String::new(),
            start: Vec::new(),
            end: Vec::new(),
        };
        let mut col = 0;
        for (cell, width) in cells {
            let text = std::str::from_utf8(cell.as_bytes_with(clusters)).unwrap_or("\u{FFFD}");
            let width = usize::from(*width);
            for _ in 0..text.len() {
                row.start.push(col);
                row.end.push(col + width);
            }
            row.text.push_str(text);
            col += width;
        }
        row
    }

    /// The kinds of cell a row can hold.
    fn cell_kind() -> impl Strategy<Value = (u8, u8)> {
        (
            prop_oneof![6 => Just(0_u8), 1 => 1_u8..6],
            prop_oneof![6 => Just(1_u8), 1 => Just(2_u8)],
        )
    }

    fn cell(kind: u8, clusters: &mut ClusterTable) -> TChar {
        match kind {
            0 => TChar::Ascii(b'a'),
            1 => TChar::Space,
            2 => TChar::from('\u{E9}'),
            3 => TChar::from('\u{4E16}'),
            4 => TChar::from_cluster(
                "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
                clusters,
            ),
            _ => TChar::Utf8([0xFF; TCHAR_MAX_UTF8_LEN], 1),
        }
    }

    proptest! {
        #[test]
        fn columns_agree_with_per_byte_maps(
            kinds in prop::collection::vec(prop::collection::vec(cell_kind(), 0..12), 1..5),
        ) {
            let mut clusters = ClusterTable::new();
            let rows: Vec<Vec<(TChar, u8)>> = kinds
                .iter()
                .map(|row| {
                    row.iter()
                        .map(|&(kind, width)| (cell(kind, &mut clusters), width))
                        .collect()
                })
                .collect();
            let mut chars = Vec::new();
            let mut widths = Vec::new();
            for row in &rows {
                for &(cell, width) in row {
                    chars.push(cell);
                    widths.push(width);
                }
                chars.push(TChar::NewLine);
                widths.push(0);
            }

            let text = SearchText::extract(&chars, &widths, &clusters, RowNumber::ZERO);
            prop_assert_eq!(text.rows.len(), rows.len());

            for (index, cells) in rows.iter().enumerate() {
                let expected = per_byte(cells, &clusters);
                let row = text.row(index).expect("row");
                prop_assert_eq!(row.text, expected.text.as_str());
                let measured: usize = cells
                    .iter()
                    .map(|(cell, _)| cell_text_len(cell, &clusters))
                    .sum();
                prop_assert_eq!(measured, expected.text.len());
                let boundaries: Vec<usize> = (0..=row.text.len())
                    .filter(|&at| row.text.is_char_boundary(at))
                    .collect();
                for &start in &boundaries {
                    for &end in boundaries.iter().filter(|&&end| end > start) {
                        prop_assert_eq!(
                            row.columns(start, end),
                            Some((expected.start[start], expected.end[end - 1] - 1)),
                            "bytes {}..{}", start, end
                        );
                    }
                }
            }
        }
    }
}
