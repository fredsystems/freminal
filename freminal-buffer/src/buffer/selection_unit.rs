// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The soft wrap of the rows, and the whole-unit walks built on it.
//!
//! A logical line is a run of rows linked by [`RowJoin::ContinueLogicalLine`].
//! The flatten window shows only some of them, so a double or triple click
//! whose line or word reaches the window's edge needs the whole unit resolved
//! over the retained rows, scrollback included. [`Buffer::resolve_line_around`]
//! and [`Buffer::resolve_word_around`] do that on demand, for one clicked
//! cell; nothing here runs per snapshot.
//!
//! The line walk reads [`Row::join`] only to find the line's rows. It is a
//! plain field of the row and survives compaction and compression, so walking
//! it never decompresses anything. Only the rows whose cells decide a column
//! (the last non-blank cell of a line, the cells of a word's run) are read,
//! through `RowReader`, which decompresses a block once per walk.
//!
//! "A cell" here is an entry of the flattened row, as the GUI sees it in
//! `visible_chars`: a wide glyph is one entry spanning two columns (its
//! continuation filler is not an entry), and a text sizing block is one entry
//! spanning the block's columns (its other cells are not entries). The walks
//! build their entries with [`row_entry`], which follows the same rules as the
//! row flatten, so a column found here is a column the GUI can resolve.
//!
//! The wrap itself follows xterm's `Select_LINE` / `Select_WORD`
//! (`LineTstWrapped`, `isPrevWrapped`) and kitty's `continue_line_upwards` /
//! `continue_line_downwards`. The end of a line is freminal's own rule, built
//! on kitty's per-row trim in `screen_selection_range_for_line_` (a blank is an
//! empty cell or a space): the last non-blank cell of the whole line, scanning
//! its rows backward. Kitty itself ends at the last row's last non-blank cell,
//! or at column 0 of a blank last row. A word that reaches the end of a row
//! continues past a wide glyph that did not fit as xterm does (it stops at
//! `LastTextCol`, the last column holding text); kitty tests the physical last
//! column and stops there.
//!
//! Every resolved unit also says whether it holds text ([`UnitText`]), so a
//! consumer can tell a one-cell unit of text from a click on nothing.

use freminal_common::buffer_states::{
    buffer_type::BufferType, row_number::RowNumber, tchar::TChar,
};

use crate::{
    buffer::{Buffer, compression::RowReader, flatten::block_entry_text},
    cell::Cell,
    row::{Row, RowJoin},
};

/// A cell of the retained rows, named by its stable row number and column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitCell {
    /// The row's stable number.
    pub row: RowNumber,
    /// A column of the row: the first column of a unit's start cell, the last
    /// column (a wide glyph's right half) of its end cell.
    pub col: usize,
}

/// Whether a resolved unit holds text.
///
/// A unit that holds none (a line of blanks, a double click on a blank cell)
/// selects nothing and a release collapses it, as it collapses an empty
/// click. A unit that holds any text stays selected, even when it is one cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitText {
    /// The unit holds at least one non-blank cell.
    Present,
    /// Every cell of the unit is blank or unstored.
    Blank,
}

/// The extent of a resolved line or word: both ends are inclusive cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitExtent {
    /// The unit's first cell.
    pub start: UnitCell,
    /// The unit's last cell.
    pub end: UnitCell,
    /// Whether the unit holds text.
    pub text: UnitText,
}

/// One entry of a flattened row: what the GUI sees as a single cell.
#[derive(Debug, Clone, Copy)]
struct RowEntry {
    /// Column of the entry's first cell.
    first_col: usize,
    /// Column of the entry's last cell (a wide glyph's right half).
    last_col: usize,
    /// The text the flatten holds for the entry.
    text: TChar,
}

impl RowEntry {
    /// Whether the entry is empty for the purpose of trimming a line.
    const fn is_blank(&self) -> bool {
        self.text.is_selection_blank()
    }

    /// Whether the entry is a word character for selection.
    const fn is_word(&self) -> bool {
        self.text.is_selection_word_char()
    }
}

/// The entry the flatten makes of the cell at `col`, or `None` when the cell
/// is not an entry of its own (a wide continuation, or a text sizing block's
/// cell other than its first column).
fn row_entry(col: usize, cell: &Cell) -> Option<RowEntry> {
    if cell.is_continuation() {
        return None;
    }
    let Some(geometry) = cell.multicell() else {
        return Some(RowEntry {
            first_col: col,
            last_col: col + cell.columns().saturating_sub(1),
            text: *cell.tchar(),
        });
    };
    if geometry.dx() != 0 {
        return None;
    }
    // A block shows its text on its top row and a space on every lower row,
    // exactly as the row flatten does.
    let text = block_entry_text(geometry, *cell.tchar());
    Some(RowEntry {
        first_col: col,
        last_col: col + geometry.columns().saturating_sub(1),
        text,
    })
}

/// The entries of `cells` from the first column to the last.
fn entries_forward(cells: &[Cell]) -> impl Iterator<Item = RowEntry> + '_ {
    cells
        .iter()
        .enumerate()
        .filter_map(|(col, cell)| row_entry(col, cell))
}

/// The entries of `cells` from the last column to the first.
fn entries_backward(cells: &[Cell]) -> impl Iterator<Item = RowEntry> + '_ {
    cells
        .iter()
        .enumerate()
        .rev()
        .filter_map(|(col, cell)| row_entry(col, cell))
}

impl Buffer {
    /// The [`RowJoin`] of each row in the flatten window, top to bottom, with
    /// the window extended upward by `extra_rows` as in
    /// [`Self::visible_line_widths_extended`].
    ///
    /// One entry per window row, parallel to the width and offset vectors a
    /// snapshot carries. Each entry is the row's own `join`, the authority
    /// reflow and text extraction read; the row's `origin` is not consulted.
    #[must_use]
    pub fn visible_row_joins_extended(
        &self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> Vec<RowJoin> {
        let (start, end) = self.visible_window_bounds(scroll_offset, extra_rows);
        self.rows[start..end].iter().map(|r| r.join).collect()
    }

    /// The [`RowJoin`] of the retained row directly after the flatten window:
    /// [`RowJoin::ContinueLogicalLine`] when the window's last row soft-wraps
    /// onto it. [`RowJoin::NewLogicalLine`] when there is no such row (the
    /// window ends the buffer) and on the alternate screen, which has no
    /// scrollback to continue into.
    #[must_use]
    pub fn join_below_window(&self, scroll_offset: usize, extra_rows: usize) -> RowJoin {
        if self.kind == BufferType::Alternate {
            return RowJoin::NewLogicalLine;
        }
        let (_, end) = self.visible_window_bounds(scroll_offset, extra_rows);
        self.rows
            .get(end)
            .map_or(RowJoin::NewLogicalLine, |row| row.join)
    }

    /// The whole logical line that contains the retained row numbered `row`,
    /// scrollback included, or `None` when no retained row has that number.
    ///
    /// The line starts at column 0 of its first row (the oldest retained row
    /// when the head was evicted), as xterm's `Select_LINE` with
    /// `cutToBeginningOfLine`. It ends at the last non-blank cell of the line (a
    /// blank is an empty, unstored cell or a space; see the module docs for how
    /// this differs from kitty); a wide glyph ends at its right half. A line
    /// with no non-blank cell ends at column 0 of its first row.
    ///
    /// The rows of the line are found from `join` alone; cells are read from
    /// the line's last row backward until one holds a non-blank cell.
    #[must_use]
    pub fn resolve_line_around(&self, row: RowNumber) -> Option<UnitExtent> {
        let clicked = self.rows.index_of(row)?;
        let mut first = clicked;
        while first > 0 && self.continues_line(first) {
            first -= 1;
        }
        let mut last = clicked;
        while self.continues_line(last + 1) {
            last += 1;
        }
        let start = UnitCell {
            row: self.rows.number_of(first),
            col: 0,
        };
        let mut reader = RowReader::new(self);
        let end = (first..=last).rev().find_map(|idx| {
            let cells = reader.cells(idx);
            let entry = entries_backward(&cells).find(|entry| !entry.is_blank())?;
            Some(UnitCell {
                row: self.rows.number_of(idx),
                col: entry.last_col,
            })
        });
        Some(UnitExtent {
            start,
            end: end.unwrap_or(start),
            text: if end.is_some() {
                UnitText::Present
            } else {
                UnitText::Blank
            },
        })
    }

    /// The whole word that contains the cell at column `col` of the retained
    /// row numbered `row`, scrollback included, or `None` when no retained
    /// row has that number.
    ///
    /// A word is a run of [`TChar::is_selection_word_char`] cells. It
    /// continues over a soft wrap only when the two rows are joined and the
    /// upper row's last stored cell and the lower row's first cell are both
    /// word characters (xterm `Select_WORD` with `LineTstWrapped` and
    /// `isPrevWrapped`, kitty `continue_word_upwards_scrollback` and its
    /// siblings). A wide glyph that did not fit at the end of a row leaves no
    /// stored cell behind, so the upper row's last stored cell is the one
    /// before it.
    ///
    /// A cell that is not a word character, or a column past the stored
    /// cells, resolves to just its own span.
    #[must_use]
    pub fn resolve_word_around(&self, row: RowNumber, col: usize) -> Option<UnitExtent> {
        let clicked = self.rows.index_of(row)?;
        let mut reader = RowReader::new(self);
        let cells = reader.cells(clicked);
        let entries: Vec<RowEntry> = entries_forward(&cells).collect();
        let cell_at = |col: usize| UnitCell { row, col };
        let Some(hit) = entries
            .iter()
            .position(|entry| entry.first_col <= col && col <= entry.last_col)
        else {
            return Some(UnitExtent {
                start: cell_at(col),
                end: cell_at(col),
                text: UnitText::Blank,
            });
        };
        if !entries[hit].is_word() {
            return Some(UnitExtent {
                start: cell_at(entries[hit].first_col),
                end: cell_at(entries[hit].last_col),
                text: if entries[hit].is_blank() {
                    UnitText::Blank
                } else {
                    UnitText::Present
                },
            });
        }
        let mut lo = hit;
        while lo > 0 && entries[lo - 1].is_word() {
            lo -= 1;
        }
        let mut hi = hit;
        while hi + 1 < entries.len() && entries[hi + 1].is_word() {
            hi += 1;
        }
        let mut start = cell_at(entries[lo].first_col);
        let mut end = cell_at(entries[hi].last_col);

        if lo == 0 {
            let mut below = clicked;
            while below > 0 && self.continues_line(below) {
                let idx = below - 1;
                let prev = reader.cells(idx);
                let Some(run) = word_run_start(&prev) else {
                    break;
                };
                start = UnitCell {
                    row: self.rows.number_of(idx),
                    col: run.first_col,
                };
                if run.reach == RunReach::Inside {
                    break;
                }
                below = idx;
            }
        }
        if hi + 1 == entries.len() {
            let mut lower = clicked;
            while self.continues_line(lower + 1) {
                let idx = lower + 1;
                let next = reader.cells(idx);
                let Some(run) = word_run_end(&next) else {
                    break;
                };
                end = UnitCell {
                    row: self.rows.number_of(idx),
                    col: run.last_col,
                };
                if run.reach == RunReach::Inside {
                    break;
                }
                lower = idx;
            }
        }
        Some(UnitExtent {
            start,
            end,
            text: UnitText::Present,
        })
    }

    /// Whether the row at retained index `idx` exists and continues the row
    /// above it. Reads `join` only.
    fn continues_line(&self, idx: usize) -> bool {
        self.rows
            .get(idx)
            .is_some_and(|row: &Row| row.join == RowJoin::ContinueLogicalLine)
    }
}

/// Whether a word run stops inside its row or runs to the row's far edge, in
/// which case it may continue into the neighbouring row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RunReach {
    /// A non-word cell ends the run inside the row.
    Inside,
    /// Every flattened cell of the row up to the edge is part of the run.
    RowEdge,
}

/// The word run that ends at a row's last flattened cell, found from the end.
struct WordRunStart {
    /// First column of the run.
    first_col: usize,
    /// Whether the run reaches the row's first flattened cell, so it may
    /// continue into the row above.
    reach: RunReach,
}

/// The run of word characters ending at the last flattened cell of `cells`,
/// or `None` when that cell is not a word character (or the row is empty).
fn word_run_start(cells: &[Cell]) -> Option<WordRunStart> {
    let mut entries = entries_backward(cells).peekable();
    if !entries.peek()?.is_word() {
        return None;
    }
    let mut first_col = None;
    let mut reach = RunReach::RowEdge;
    for entry in entries {
        if entry.is_word() {
            first_col = Some(entry.first_col);
        } else {
            reach = RunReach::Inside;
            break;
        }
    }
    first_col.map(|first_col| WordRunStart { first_col, reach })
}

/// The word run that starts at a row's first flattened cell, found from the
/// start.
struct WordRunEnd {
    /// Last column of the run.
    last_col: usize,
    /// Whether the run reaches the row's last flattened cell, so it may
    /// continue into the row below.
    reach: RunReach,
}

/// The run of word characters starting at the first flattened cell of
/// `cells`, or `None` when that cell is not a word character (or the row is
/// empty).
fn word_run_end(cells: &[Cell]) -> Option<WordRunEnd> {
    let mut entries = entries_forward(cells).peekable();
    if !entries.peek()?.is_word() {
        return None;
    }
    let mut last_col = None;
    let mut reach = RunReach::RowEdge;
    for entry in entries {
        if entry.is_word() {
            last_col = Some(entry.last_col);
        } else {
            reach = RunReach::Inside;
            break;
        }
    }
    last_col.map(|last_col| WordRunEnd { last_col, reach })
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// Write `s` from the cursor, soft-wrapping at the buffer width.
    fn write(buf: &mut Buffer, s: &str) {
        buf.insert_text(&text(s));
    }

    fn hard_break(buf: &mut Buffer) {
        buf.handle_lf();
        buf.handle_cr();
    }

    /// A 5-column, 3-row buffer holding a single 20-character line of
    /// `a`..`t` (four rows) followed by a hard break and `Z`: the line fills
    /// scrollback and the window.
    fn long_line() -> Buffer {
        let mut buf = Buffer::new(5, 3).with_scrollback_limit(100);
        write(&mut buf, "abcdefghijklmnopqrst");
        hard_break(&mut buf);
        write(&mut buf, "Z");
        buf
    }

    fn rn(buf: &Buffer, idx: usize) -> RowNumber {
        buf.row_number_at(idx)
    }

    fn cell(buf: &Buffer, idx: usize, col: usize) -> UnitCell {
        UnitCell {
            row: rn(buf, idx),
            col,
        }
    }

    /// The text of every retained row with trailing blanks trimmed.
    fn rows_of(buf: &Buffer) -> Vec<String> {
        buf.rows()
            .iter()
            .map(|row| {
                row.cells()
                    .iter()
                    .map(|cell| cell.into_utf8(buf.clusters()))
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    fn compress_scrollback(buf: &mut Buffer, rows: usize) {
        let _ = buf.compact_idle_scrollback(usize::MAX);
        assert!(buf.compress_scrollback_block(0, rows));
        assert!(buf.rows()[0].is_evicted(), "setup: the rows are compressed");
    }

    fn line(buf: &Buffer, idx: usize) -> Option<UnitExtent> {
        buf.resolve_line_around(rn(buf, idx))
    }

    fn word(buf: &Buffer, idx: usize, col: usize) -> Option<UnitExtent> {
        buf.resolve_word_around(rn(buf, idx), col)
    }

    // ── Row joins ───────────────────────────────────────────────────────

    #[test]
    fn row_joins_match_each_window_rows_join() {
        let buf = long_line();
        let (start, end) = buf.visible_window_bounds(0, 0);
        let expected: Vec<RowJoin> = (start..end).map(|i| buf.rows()[i].join).collect();
        assert_eq!(buf.visible_row_joins_extended(0, 0), expected);
        assert!(expected.contains(&RowJoin::ContinueLogicalLine));
        assert!(expected.contains(&RowJoin::NewLogicalLine));
    }

    #[test]
    fn row_joins_cover_the_extra_rows_above_the_window() {
        let buf = long_line();
        let plain = buf.visible_row_joins_extended(0, 0);
        let extended = buf.visible_row_joins_extended(0, 2);
        assert_eq!(extended.len(), plain.len() + 2);
        assert_eq!(&extended[2..], &plain[..]);
        let (start, _) = buf.visible_window_bounds(0, 2);
        assert_eq!(extended[0], buf.rows()[start].join);
        assert_eq!(extended[1], buf.rows()[start + 1].join);
    }

    #[test]
    fn join_below_window_reports_a_continuation_below_a_scrolled_back_window() {
        let buf = long_line();
        // Rows: abcde fghij klmno pqrst Z. Scrolled back by 2 the window is
        // rows 0..3 and `pqrst` continues the line below it.
        assert_eq!(buf.join_below_window(2, 0), RowJoin::ContinueLogicalLine);
        // Scrolled back by 1 the row below the window is `Z`, a new line.
        assert_eq!(buf.join_below_window(1, 0), RowJoin::NewLogicalLine);
        // Live: nothing is below the window.
        assert_eq!(buf.join_below_window(0, 0), RowJoin::NewLogicalLine);
    }

    #[test]
    fn join_below_window_is_a_new_line_on_the_alternate_screen() {
        let mut buf = long_line();
        buf.switch_to_alternate();
        buf.clear_alternate_screen();
        buf.set_cursor_pos(Some(0), Some(0));
        write(&mut buf, "abcdefghijklmnopqrst");
        assert!(buf.is_alternate_screen());
        assert_eq!(buf.join_below_window(0, 0), RowJoin::NewLogicalLine);
        assert_eq!(buf.join_below_window(2, 0), RowJoin::NewLogicalLine);
    }

    // ── Lines ───────────────────────────────────────────────────────────

    #[test]
    fn a_line_resolves_to_the_same_extent_from_every_row_of_it() {
        let buf = long_line();
        let whole = UnitExtent {
            start: cell(&buf, 0, 0),
            end: cell(&buf, 3, 4),
            text: UnitText::Present,
        };
        for idx in 0..4 {
            assert_eq!(line(&buf, idx), Some(whole), "clicked row {idx}");
        }
    }

    #[test]
    fn a_line_starting_in_compressed_scrollback_resolves_whole() {
        let mut buf = long_line();
        compress_scrollback(&mut buf, 2);
        let whole = UnitExtent {
            start: cell(&buf, 0, 0),
            end: cell(&buf, 3, 4),
            text: UnitText::Present,
        };
        // Clicked on the live window's top row and on a compressed row.
        assert_eq!(line(&buf, 2), Some(whole));
        assert_eq!(line(&buf, 0), Some(whole));
    }

    #[test]
    fn a_line_wholly_inside_the_window_ends_at_its_last_cell() {
        let mut buf = Buffer::new(5, 4).with_scrollback_limit(100);
        write(&mut buf, "abcdefgh");
        assert_eq!(rows_of(&buf), ["abcde", "fgh"]);
        assert_eq!(
            line(&buf, 1),
            Some(UnitExtent {
                start: cell(&buf, 0, 0),
                end: cell(&buf, 1, 2),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_hard_break_ends_a_line() {
        let buf = long_line();
        assert_eq!(
            line(&buf, 4),
            Some(UnitExtent {
                start: cell(&buf, 4, 0),
                end: cell(&buf, 4, 0),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_line_whose_head_was_evicted_starts_at_the_oldest_retained_row() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(3);
        write(&mut buf, "abcdefghijklmnopqrstuvwxyz0123456789");
        assert!(buf.row_base() != RowNumber::new(0), "setup: eviction ran");
        assert_eq!(buf.rows()[0].join, RowJoin::ContinueLogicalLine);
        let extent = line(&buf, buf.rows().len() - 1).expect("the last row is retained");
        assert_eq!(
            extent.start,
            UnitCell {
                row: buf.row_base(),
                col: 0
            }
        );
        assert_eq!(extent.end, cell(&buf, buf.rows().len() - 1, 0));
    }

    #[test]
    fn a_row_erased_with_the_scrollback_no_longer_resolves() {
        let mut buf = long_line();
        let gone = rn(&buf, 0);
        let kept = rn(&buf, 2);
        buf.erase_scrollback();
        assert_eq!(buf.resolve_line_around(gone), None);
        assert_eq!(buf.resolve_word_around(gone, 0), None);
        // The rest of the line still resolves, from its new first row.
        let extent = buf.resolve_line_around(kept).expect("row 2 is retained");
        assert_eq!(extent.start, UnitCell { row: kept, col: 0 });
    }

    #[test]
    fn a_row_in_the_other_namespace_does_not_resolve() {
        let buf = long_line();
        assert_eq!(buf.resolve_line_around(RowNumber::ALTERNATE_BASE), None);
        assert_eq!(buf.resolve_word_around(RowNumber::ALTERNATE_BASE, 0), None);
        let past_the_end = rn(&buf, buf.rows().len());
        assert_eq!(buf.resolve_line_around(past_the_end), None);
    }

    #[test]
    fn a_line_of_blanks_selects_column_zero_of_its_first_row() {
        let mut buf = Buffer::new(5, 3).with_scrollback_limit(100);
        write(&mut buf, "          ");
        hard_break(&mut buf);
        write(&mut buf, "Z");
        assert_eq!(rows_of(&buf), ["", "", "Z"]);
        let blank = UnitExtent {
            start: cell(&buf, 0, 0),
            end: cell(&buf, 0, 0),
            text: UnitText::Blank,
        };
        assert_eq!(line(&buf, 0), Some(blank));
        assert_eq!(line(&buf, 1), Some(blank));
    }

    #[test]
    fn a_line_ends_at_its_last_non_blank_cell_not_at_a_blank_tail() {
        let mut buf = Buffer::new(5, 3).with_scrollback_limit(100);
        // `abcdefghij` then three written spaces: the third row is blank.
        write(&mut buf, "abcdefghij   ");
        hard_break(&mut buf);
        write(&mut buf, "Z");
        assert_eq!(rows_of(&buf), ["abcde", "fghij", "", "Z"]);
        let extent = line(&buf, 0).expect("retained");
        assert_eq!(extent.end, cell(&buf, 1, 4));
        // Clicking the blank tail resolves the same line.
        assert_eq!(line(&buf, 2), Some(extent));
    }

    #[test]
    fn a_trailing_blank_stored_as_an_ascii_space_is_trimmed_too() {
        let mut buf = Buffer::new(8, 2).with_scrollback_limit(100);
        // `abc` followed by spaces stored as `Ascii(b' ')`, not `Space`.
        buf.insert_text(&[
            TChar::Ascii(b'a'),
            TChar::Ascii(b'b'),
            TChar::Ascii(b'c'),
            TChar::Ascii(b' '),
            TChar::Ascii(b' '),
        ]);
        let extent = line(&buf, 0).expect("retained");
        assert_eq!(extent.end, cell(&buf, 0, 2));
    }

    #[test]
    fn a_line_keeps_its_leading_blanks() {
        let mut buf = Buffer::new(8, 2).with_scrollback_limit(100);
        write(&mut buf, "   ab");
        assert_eq!(
            line(&buf, 0),
            Some(UnitExtent {
                start: cell(&buf, 0, 0),
                end: cell(&buf, 0, 4),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_trailing_wide_glyph_ends_a_line_at_its_right_half() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
        write(&mut buf, "aaaaabbbbbc\u{3042}");
        assert_eq!(rows_of(&buf), ["aaaaa", "bbbbb", "c\u{3042}"]);
        assert_eq!(line(&buf, 0).map(|e| e.end), Some(cell(&buf, 2, 2)));
    }

    #[test]
    fn a_wide_glyph_that_did_not_fit_leaves_the_line_continuing() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
        // One column is left after `abcd`, so the wide glyph moves whole to
        // the next row and leaves no padding cell behind.
        write(&mut buf, "abcd\u{3042}efgh");
        assert_eq!(rows_of(&buf), ["abcd", "\u{3042} efg", "h"]);
        assert_eq!(
            line(&buf, 0),
            Some(UnitExtent {
                start: cell(&buf, 0, 0),
                end: cell(&buf, 2, 0),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_line_on_the_alternate_screen_resolves_within_its_rows() {
        let mut buf = long_line();
        buf.switch_to_alternate();
        buf.clear_alternate_screen();
        buf.set_cursor_pos(Some(0), Some(0));
        write(&mut buf, "abcdefghijkl");
        assert!(buf.is_alternate_screen());
        let extent = buf
            .resolve_line_around(buf.row_number_at(1))
            .expect("the alternate row is retained");
        assert_eq!(extent.start, cell(&buf, 0, 0));
        assert_eq!(extent.end, cell(&buf, 2, 1));
        assert!(extent.start.row.is_alternate());
    }

    // ── Words ───────────────────────────────────────────────────────────

    #[test]
    fn a_word_continues_over_wraps_from_any_of_its_rows() {
        let buf = long_line();
        let whole = UnitExtent {
            start: cell(&buf, 0, 0),
            end: cell(&buf, 3, 4),
            text: UnitText::Present,
        };
        for idx in 0..4 {
            assert_eq!(word(&buf, idx, 2), Some(whole), "clicked row {idx}");
        }
    }

    #[test]
    fn a_word_starting_in_compressed_scrollback_resolves_whole() {
        let mut buf = long_line();
        compress_scrollback(&mut buf, 2);
        let whole = UnitExtent {
            start: cell(&buf, 0, 0),
            end: cell(&buf, 3, 4),
            text: UnitText::Present,
        };
        assert_eq!(word(&buf, 2, 0), Some(whole));
        assert_eq!(word(&buf, 0, 3), Some(whole));
    }

    #[test]
    fn a_word_stops_at_a_non_word_character_on_both_sides() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
        write(&mut buf, "ab-cdefghijkl-mn");
        assert_eq!(rows_of(&buf), ["ab-cd", "efghi", "jkl-m", "n"]);
        assert_eq!(
            word(&buf, 1, 2),
            Some(UnitExtent {
                start: cell(&buf, 0, 3),
                end: cell(&buf, 2, 2),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_space_at_the_end_of_the_upper_row_stops_a_word() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
        write(&mut buf, "abcd efghijkl");
        assert_eq!(rows_of(&buf), ["abcd", "efghi", "jkl"]);
        assert_eq!(
            word(&buf, 1, 0),
            Some(UnitExtent {
                start: cell(&buf, 1, 0),
                end: cell(&buf, 2, 2),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_space_at_the_start_of_the_lower_row_stops_a_word() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
        write(&mut buf, "abcdefghij klmn");
        assert_eq!(rows_of(&buf), ["abcde", "fghij", " klmn"]);
        assert_eq!(
            word(&buf, 0, 1),
            Some(UnitExtent {
                start: cell(&buf, 0, 0),
                end: cell(&buf, 1, 4),
                text: UnitText::Present
            })
        );
        // The word on the far side starts after the space.
        assert_eq!(word(&buf, 2, 3).map(|e| e.start), Some(cell(&buf, 2, 1)));
    }

    #[test]
    fn a_word_resolves_through_a_wide_glyph_that_did_not_fit() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
        write(&mut buf, "abcd\u{3042}efgh");
        assert_eq!(rows_of(&buf), ["abcd", "\u{3042} efg", "h"]);
        let whole = UnitExtent {
            start: cell(&buf, 0, 0),
            end: cell(&buf, 2, 0),
            text: UnitText::Present,
        };
        assert_eq!(word(&buf, 0, 1), Some(whole));
        // The right half of the wide glyph belongs to the same word.
        assert_eq!(word(&buf, 1, 1), Some(whole));
    }

    #[test]
    fn a_word_ending_in_a_wide_glyph_ends_at_its_right_half() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
        write(&mut buf, "ab\u{3042}");
        assert_eq!(
            word(&buf, 0, 0),
            Some(UnitExtent {
                start: cell(&buf, 0, 0),
                end: cell(&buf, 0, 3),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_word_does_not_continue_into_a_row_that_starts_a_new_line() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
        write(&mut buf, "abcde");
        hard_break(&mut buf);
        write(&mut buf, "fghij");
        hard_break(&mut buf);
        write(&mut buf, "klmno");
        assert_eq!(rows_of(&buf), ["abcde", "fghij", "klmno"]);
        assert_eq!(
            word(&buf, 1, 2),
            Some(UnitExtent {
                start: cell(&buf, 1, 0),
                end: cell(&buf, 1, 4),
                text: UnitText::Present
            })
        );
    }

    #[test]
    fn a_word_whose_head_was_evicted_starts_at_the_oldest_retained_row() {
        let mut buf = Buffer::new(5, 2).with_scrollback_limit(3);
        write(&mut buf, "abcdefghijklmnopqrstuvwxyz0123456789");
        let last = buf.rows().len() - 1;
        let extent = word(&buf, last, 0).expect("retained");
        assert_eq!(
            extent.start,
            UnitCell {
                row: buf.row_base(),
                col: 0
            }
        );
    }

    #[test]
    fn a_word_clicked_on_a_space_is_just_that_cell() {
        let mut buf = Buffer::new(8, 2).with_scrollback_limit(100);
        write(&mut buf, "ab cd");
        let space = UnitExtent {
            start: cell(&buf, 0, 2),
            end: cell(&buf, 0, 2),
            text: UnitText::Blank,
        };
        assert_eq!(word(&buf, 0, 2), Some(space));
        // A column past the stored cells is its own span too.
        let past = UnitExtent {
            start: cell(&buf, 0, 7),
            end: cell(&buf, 0, 7),
            text: UnitText::Blank,
        };
        assert_eq!(word(&buf, 0, 7), Some(past));
    }

    #[test]
    fn a_line_of_one_cell_of_text_holds_text() {
        let mut buf = Buffer::new(8, 3).with_scrollback_limit(100);
        write(&mut buf, "x");
        let one = line(&buf, 0).expect("retained");
        assert_eq!((one.start, one.end), (cell(&buf, 0, 0), cell(&buf, 0, 0)));
        assert_eq!(one.text, UnitText::Present);
    }

    #[test]
    fn a_prompt_row_with_written_trailing_spaces_holds_text() {
        let mut buf = Buffer::new(8, 3).with_scrollback_limit(100);
        write(&mut buf, "$ ");
        let prompt = line(&buf, 0).expect("retained");
        assert_eq!(prompt.end, cell(&buf, 0, 0), "the space is trimmed");
        assert_eq!(prompt.text, UnitText::Present);
    }

    #[test]
    fn a_word_clicked_on_a_delimiter_or_one_letter_holds_text() {
        let mut buf = Buffer::new(8, 2).with_scrollback_limit(100);
        write(&mut buf, "a - b");
        assert_eq!(word(&buf, 0, 0).expect("retained").text, UnitText::Present);
        assert_eq!(word(&buf, 0, 2).expect("retained").text, UnitText::Present);
        assert_eq!(word(&buf, 0, 1).expect("retained").text, UnitText::Blank);
    }

    #[test]
    fn a_word_on_the_alternate_screen_resolves_within_its_rows() {
        let mut buf = long_line();
        buf.switch_to_alternate();
        buf.clear_alternate_screen();
        buf.set_cursor_pos(Some(0), Some(0));
        write(&mut buf, "abcdefghijkl");
        let extent = buf
            .resolve_word_around(buf.row_number_at(1), 2)
            .expect("retained");
        assert_eq!(extent.start, cell(&buf, 0, 0));
        assert_eq!(extent.end, cell(&buf, 2, 1));
    }
}
