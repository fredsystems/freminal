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

use std::ops::ControlFlow;

use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cluster_table::ClusterLookup,
    row_number::RowNumber,
    tchar::TChar,
    word_characters::{WordCharacters, WordMembership, WordScan},
    wrap_gap::{WrappedHead, wrap_gap_joins},
};

use crate::{
    buffer::{
        Buffer,
        compression::{RowReader, RowView},
        flatten::block_entry_text,
    },
    cell::CellRole,
    compact_row::RunRoles,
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
    /// The part the entry's cell plays in the column layout.
    role: CellRole,
}

impl RowEntry {
    /// Whether the entry is empty for the purpose of trimming a line.
    const fn is_blank(&self) -> bool {
        self.text.is_selection_blank()
    }
}

/// The entry the flatten makes of the cell at `col` with `role` and `text`, or
/// `None` when the cell is not an entry of its own (a wide continuation, or a
/// text sizing block's cell other than its first column).
fn row_entry(col: usize, role: CellRole, text: TChar) -> Option<RowEntry> {
    match role {
        CellRole::WideContinuation => None,
        CellRole::Multicell(geometry) => {
            if geometry.dx() != 0 {
                return None;
            }
            // A block shows its text on its top row and a space on every lower
            // row, exactly as the row flatten does.
            Some(RowEntry {
                first_col: col,
                last_col: col + geometry.columns().saturating_sub(1),
                text: block_entry_text(geometry, text),
                role,
            })
        }
        CellRole::Narrow | CellRole::WideHead => Some(RowEntry {
            first_col: col,
            last_col: col + role.columns().saturating_sub(1),
            text,
            role,
        }),
    }
}

/// Call `visit` with each entry of `row`, from the first column to the last,
/// until it breaks.
///
/// A compacted row is read a run of cells of one class at a time, so the cells
/// of ordinary text (nearly every cell) cost a loop over a slice and nothing
/// more; the entry rule is [`row_entry`] for every form.
fn try_for_each_entry<B>(
    row: RowView<'_>,
    mut visit: impl FnMut(RowEntry) -> ControlFlow<B>,
) -> ControlFlow<B> {
    match row {
        RowView::Cells(cells) => {
            for (col, cell) in cells.iter().enumerate() {
                if let Some(entry) = row_entry(col, cell.role(), *cell.tchar()) {
                    visit(entry)?;
                }
            }
        }
        RowView::Compact(compact) => {
            for run in compact.text_runs() {
                match run.roles {
                    RunRoles::Uniform(CellRole::Narrow) => {
                        for (col, text) in (run.col..).zip(run.texts) {
                            visit(RowEntry {
                                first_col: col,
                                last_col: col,
                                text: *text,
                                role: CellRole::Narrow,
                            })?;
                        }
                    }
                    RunRoles::Uniform(role) => {
                        for (i, text) in run.texts.iter().enumerate() {
                            if let Some(entry) = row_entry(run.col + i, role, *text) {
                                visit(entry)?;
                            }
                        }
                    }
                    RunRoles::Blocks(geometries) => {
                        for (i, text) in run.texts.iter().enumerate() {
                            let role = geometries.get(i).map_or(CellRole::Narrow, |geometry| {
                                CellRole::Multicell(*geometry)
                            });
                            if let Some(entry) = row_entry(run.col + i, role, *text) {
                                visit(entry)?;
                            }
                        }
                    }
                }
            }
        }
    }
    ControlFlow::Continue(())
}

/// The entries of `row` from the first column to the last.
fn entries_of(row: RowView<'_>) -> Vec<RowEntry> {
    let mut entries = Vec::new();
    let _ = try_for_each_entry(row, |entry| {
        entries.push(entry);
        ControlFlow::<()>::Continue(())
    });
    entries
}

impl Buffer {
    /// The [`RowJoin`] of each row in the flatten window, top to bottom, with
    /// the window extended upward by `extra_rows` as in
    /// [`Self::visible_line_widths_extended`].
    ///
    /// One entry per window row, parallel to the width and offset vectors a
    /// snapshot carries. Each entry is the row's own `join`, the authority
    /// reflow and text extraction read; the row's `origin` is not consulted.
    /// An exact-size iterator, so a caller collects it into one allocation.
    pub fn window_row_joins(
        &self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> impl ExactSizeIterator<Item = RowJoin> + '_ {
        let (start, end) = self.visible_window_bounds(scroll_offset, extra_rows);
        self.rows
            .get(start..end)
            .unwrap_or_default()
            .iter()
            .map(|row| row.join)
    }

    /// Whether the window's row joins (see [`Self::window_row_joins`]) are
    /// exactly `joins`: the same length and the same value for every row.
    /// Allocates nothing.
    #[must_use]
    pub fn window_row_joins_equal(
        &self,
        scroll_offset: usize,
        extra_rows: usize,
        joins: &[RowJoin],
    ) -> bool {
        let (start, end) = self.visible_window_bounds(scroll_offset, extra_rows);
        self.rows.get(start..end).is_some_and(|rows| {
            rows.len() == joins.len() && rows.iter().zip(joins).all(|(row, held)| row.join == *held)
        })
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
            // The last entry that is not blank, found in one pass from the
            // first column: the row's form need not be read backward.
            let mut last = None;
            let _ = try_for_each_entry(reader.row(idx), |entry| {
                if !entry.is_blank() {
                    last = Some(entry);
                }
                ControlFlow::<()>::Continue(())
            });
            let last = last?;
            Some(UnitCell {
                row: self.rows.number_of(idx),
                col: last.last_col,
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
    /// A word is a run of cells that are word characters under the buffer's
    /// [`WordCharacters`] rule: Unicode letters and numbers, the configured
    /// set (the forward set to the right of the click and in the rows below,
    /// when it is not empty), and a `:` that begins a `://`. It continues
    /// over a soft wrap only when the two rows are joined and the upper row's
    /// last stored cell and the lower row's first cell are both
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
        let entries = entries_of(reader.row(clicked));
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
        let rule = &*self.word_characters;
        let clusters = &self.clusters;
        let is_word = |index: usize, scan: WordScan| {
            rule.is_word_at(&entries, index, |entry| entry.text, scan, clusters)
        };
        if !is_word(hit, WordScan::Backward) {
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
        while lo > 0 && is_word(lo - 1, WordScan::Backward) {
            lo -= 1;
        }
        let mut hi = hit;
        while hi + 1 < entries.len() && is_word(hi + 1, WordScan::Forward) {
            hi += 1;
        }
        let mut start = cell_at(entries[lo].first_col);
        let mut end = cell_at(entries[hi].last_col);

        if lo == 0 {
            let mut below = clicked;
            let mut lower_first = entries[0].role;
            while below > 0 && self.continues_line(below) {
                let idx = below - 1;
                let Some(run) = word_run_start(reader.row(idx), rule, clusters) else {
                    break;
                };
                if !wraps_over_gap(self.wrap_width(idx), run.end_col, lower_first) {
                    break;
                }
                lower_first = run.first_role;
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
            let mut upper_end = entries[hi].last_col;
            while self.continues_line(lower + 1) {
                let idx = lower + 1;
                let Some(run) = word_run_end(reader.row(idx), rule, clusters) else {
                    break;
                };
                if !wraps_over_gap(self.wrap_width(lower), upper_end, run.first_role) {
                    break;
                }
                upper_end = run.last_col;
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

    /// The column a text write wraps at on the row at retained index `idx`:
    /// the row's own width, halved on a double-width or double-height row.
    ///
    /// The same width the text extraction pads a wrapping row to
    /// (`wrapped_row_padding`), so a word stops where a copy would insert
    /// blanks.
    fn wrap_width(&self, idx: usize) -> usize {
        self.rows.get(idx).map_or(0, |row| {
            if row.line_width.is_double_width() {
                (row.width() / 2).max(1)
            } else {
                row.width()
            }
        })
    }

    /// The last column the row at retained index `idx` wrapped at, as
    /// recorded when a write wrapped off it, else the last column a write
    /// would wrap at now. Only EL 0's exception for a wide character that did
    /// not fit uses it, and only for an erase of text; no other erase judges a
    /// wrap by a column.
    ///
    /// The record can be missing on a row that wraps (the alternate screen was
    /// narrowed past it, or a row operation put a continuation under the row),
    /// and after a scroll confined to margins it can be stale. Ending the
    /// row's wrap, or clearing the row, forgets it, so ask before doing
    /// either.
    pub(super) fn wrapped_column(&self, idx: usize) -> usize {
        self.rows
            .get(idx)
            .and_then(Row::wrap_column)
            .unwrap_or_else(|| self.wrap_width(idx).saturating_sub(1))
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
    /// The part the run's first entry plays in the column layout.
    first_role: CellRole,
    /// Last column of the row's last entry, which the run ends at.
    end_col: usize,
    /// Whether the run reaches the row's first flattened cell, so it may
    /// continue into the row above.
    reach: RunReach,
}

/// The run of word characters (the backward rule) ending at the last flattened
/// cell of `row`, or `None` when that cell is not a word character (or the row
/// is empty).
///
/// Found in one pass from the first column: a non-word entry restarts the run,
/// and the run that is open at the end is the one that ends at the last entry.
fn word_run_start(
    row: RowView<'_>,
    rule: &WordCharacters,
    clusters: &(impl ClusterLookup + ?Sized),
) -> Option<WordRunStart> {
    let mut first = None;
    let mut end_col = 0;
    let mut reach = RunReach::RowEdge;
    let mut emit = |entry: RowEntry, membership: WordMembership| {
        if membership == WordMembership::Word {
            if first.is_none() {
                first = Some((entry.first_col, entry.role));
            }
            end_col = entry.last_col;
        } else {
            first = None;
            reach = RunReach::Inside;
        }
        ControlFlow::<()>::Continue(())
    };
    let mut flags = rule.flags(WordScan::Backward, clusters);
    let _ = try_for_each_entry(
        row,
        #[inline(always)]
        |entry| match flags.settled(entry.text) {
            Some(word) => emit(entry, word),
            None => flags.push_held(entry, entry.text, &mut emit),
        },
    );
    let _ = flags.finish(&mut emit);
    first.map(|(first_col, first_role)| WordRunStart {
        first_col,
        first_role,
        end_col,
        reach,
    })
}

/// The word run that starts at a row's first flattened cell, found from the
/// start.
struct WordRunEnd {
    /// Last column of the run.
    last_col: usize,
    /// The part the row's first entry plays in the column layout.
    first_role: CellRole,
    /// Whether the run reaches the row's last flattened cell, so it may
    /// continue into the row below.
    reach: RunReach,
}

/// The run of word characters (the forward rule) starting at the first
/// flattened cell of `row`, or `None` when that cell is not a word character
/// (or the row is empty).
fn word_run_end(
    row: RowView<'_>,
    rule: &WordCharacters,
    clusters: &(impl ClusterLookup + ?Sized),
) -> Option<WordRunEnd> {
    let mut last_col = None;
    let mut first_role = CellRole::Narrow;
    let mut reach = RunReach::RowEdge;
    let mut emit = |entry: RowEntry, membership: WordMembership| {
        if membership == WordMembership::Word {
            if last_col.is_none() {
                first_role = entry.role;
            }
            last_col = Some(entry.last_col);
            ControlFlow::Continue(())
        } else {
            // A row that starts with a non-word entry has no run.
            reach = RunReach::Inside;
            ControlFlow::Break(())
        }
    };
    let mut flags = rule.flags(WordScan::Forward, clusters);
    let walked = try_for_each_entry(
        row,
        #[inline(always)]
        |entry| match flags.settled(entry.text) {
            Some(word) => emit(entry, word),
            None => flags.push_held(entry, entry.text, &mut emit),
        },
    );
    if walked.is_continue() {
        let _ = flags.finish(&mut emit);
    }
    last_col.map(|last_col| WordRunEnd {
        last_col,
        first_role,
        reach,
    })
}

/// Whether a word continues from an upper row onto the row that soft-wraps
/// from it, given the upper row's wrap column, the last column its last entry
/// reaches, and the part the lower row's first entry plays.
///
/// A row only wraps once it is full, so the last entry reaches the wrap
/// column; stored cells stop short of it when a wide glyph or text sizing
/// block did not fit and moved whole to the next row ([`wrap_gap_joins`]). A
/// wider gap is left when that head is overwritten by something narrower or
/// erased, or when an EL 0 blanks the end of the upper row and keeps its wrap:
/// the text extraction copies those columns as blanks, so a word stops there.
fn wraps_over_gap(wrap_width: usize, upper_end: usize, lower_first: CellRole) -> bool {
    wrap_gap_joins(
        wrap_width.saturating_sub(upper_end.saturating_add(1)),
        wrapped_head_of(lower_first),
    )
}

/// What a row's first cell, with `role`, is when the row soft-wraps from the
/// row above it.
pub(super) fn wrapped_head_of(role: CellRole) -> WrappedHead {
    match role {
        CellRole::WideHead => WrappedHead::WideGlyph,
        CellRole::Multicell(geometry) if geometry.dx() == 0 && geometry.dy() == 0 => {
            WrappedHead::BlockOrigin {
                columns: geometry.columns(),
            }
        }
        CellRole::Narrow | CellRole::WideContinuation | CellRole::Multicell(_) => {
            WrappedHead::Ordinary
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::buffer_states::word_characters::{WordCharacterSet, WordCharacters};
    use std::sync::Arc;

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
        assert_eq!(buf.window_row_joins(0, 0).collect::<Vec<_>>(), expected);
        assert!(expected.contains(&RowJoin::ContinueLogicalLine));
        assert!(expected.contains(&RowJoin::NewLogicalLine));
    }

    #[test]
    fn row_joins_cover_the_extra_rows_above_the_window() {
        let buf = long_line();
        let plain: Vec<RowJoin> = buf.window_row_joins(0, 0).collect();
        let extended: Vec<RowJoin> = buf.window_row_joins(0, 2).collect();
        assert_eq!(extended.len(), plain.len() + 2);
        assert_eq!(&extended[2..], &plain[..]);
        let (start, _) = buf.visible_window_bounds(0, 2);
        assert_eq!(extended[0], buf.rows()[start].join);
        assert_eq!(extended[1], buf.rows()[start + 1].join);
    }

    #[test]
    fn row_joins_equal_compares_length_and_every_value() {
        let buf = long_line();
        let joins: Vec<RowJoin> = buf.window_row_joins(0, 0).collect();
        assert!(buf.window_row_joins_equal(0, 0, &joins));

        let mut flipped = joins.clone();
        flipped[1] = match flipped[1] {
            RowJoin::NewLogicalLine => RowJoin::ContinueLogicalLine,
            RowJoin::ContinueLogicalLine => RowJoin::NewLogicalLine,
        };
        assert!(
            !buf.window_row_joins_equal(0, 0, &flipped),
            "a value differs"
        );
        assert!(!buf.window_row_joins_equal(0, 0, &joins[1..]), "shorter");
        assert!(!buf.window_row_joins_equal(0, 2, &joins), "longer window");
        assert!(!buf.window_row_joins_equal(0, 0, &[]));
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
        write(&mut buf, "ab,cdefghijkl,mn");
        assert_eq!(rows_of(&buf), ["ab,cd", "efghi", "jkl,m", "n"]);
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

    // ── The same walk over a live, compacted and compressed row ─────────

    /// A soft-wrapped line of word text, text sizing blocks two columns wide,
    /// wide glyphs and spaces, over several rows of scrollback and the window.
    fn mixed_line() -> Buffer {
        use freminal_common::buffer_states::{
            cell_width::WidthSource, modes::irm::Irm, text_sizing::TextSizing,
        };

        let mut buf = Buffer::new(10, 3).with_scrollback_limit(100);
        for _ in 0..8 {
            write(&mut buf, "ab");
            buf.insert_multicells(
                TextSizing::default(),
                &[crate::buffer::MulticellBlock {
                    text: TChar::Ascii(b'x'),
                    width: 2,
                    source: WidthSource::Explicit,
                }],
                Irm::Replace,
            );
            write(&mut buf, " \u{4e2d}cdef ");
        }
        buf
    }

    fn compacted(mut buf: Buffer) -> Buffer {
        let _ = buf.compact_idle_scrollback(usize::MAX);
        assert!(buf.rows()[0].is_compact(), "setup: the rows are compacted");
        buf
    }

    fn compressed(mut buf: Buffer) -> Buffer {
        let scrollback = buf.visible_window_start(0);
        compress_scrollback(&mut buf, scrollback);
        buf
    }

    /// Every line and every word the buffer resolves, over every row and every
    /// column.
    fn every_resolution(buf: &Buffer) -> Vec<Option<UnitExtent>> {
        let width = buf.width;
        (0..buf.rows().len())
            .flat_map(|idx| {
                std::iter::once(line(buf, idx))
                    .chain((0..width).map(move |col| word(buf, idx, col)))
            })
            .collect()
    }

    #[test]
    fn walks_resolve_the_same_over_live_compacted_and_compressed_rows() {
        let live = every_resolution(&mixed_line());
        assert_eq!(
            every_resolution(&compacted(mixed_line())),
            live,
            "compacted"
        );
        assert_eq!(
            every_resolution(&compressed(mixed_line())),
            live,
            "compressed"
        );
        // The fixture exercises what it is for: a word that crosses a wrap and
        // ends on a block's last column.
        let buf = mixed_line();
        let crossing = (0..buf.rows().len())
            .filter_map(|idx| word(&buf, idx, 0))
            .any(|unit| unit.start.row != unit.end.row);
        assert!(crossing, "a word crosses a wrap");
        let on_block = word(&buf, 0, 2).expect("row 0");
        assert_eq!(on_block.start.col, 0);
        assert_eq!(
            on_block.end.col, 3,
            "the word ends on the block's last column"
        );
    }

    #[test]
    fn a_word_walk_over_compacted_rows_decompacts_nothing() {
        let buf = compacted(mixed_line());
        let heap = |buf: &Buffer| -> usize { buf.rows().iter().map(Row::storage_heap_bytes).sum() };
        let before = heap(&buf);

        let _ = every_resolution(&buf);

        assert_eq!(heap(&buf), before, "no row kept a decompaction behind");
    }

    // ── A wrap over a short upper row ───────────────────────────────────

    /// A 10-column buffer that holds `upper` on its first row and `lower`
    /// soft wrapped onto its second.
    fn two_rows(upper: &str, lower: &str) -> Buffer {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(100);
        write(&mut buf, upper);
        write(&mut buf, lower);
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
        buf
    }

    /// Write `text` from the first column of the second row, over the head
    /// that wrapped there. The first row stays as short as the head left it.
    fn overwrite_the_head(buf: &mut Buffer, text: &str) {
        buf.set_cursor_pos(Some(0), Some(1));
        write(buf, text);
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
    }

    /// The word from either half of the wrap, as `(upper click, lower click)`.
    fn both_halves(buf: &Buffer, upper_col: usize) -> (Option<UnitExtent>, Option<UnitExtent>) {
        (word(buf, 0, upper_col), word(buf, 1, 0))
    }

    #[test]
    fn an_erased_wrapped_head_is_copied_as_blanks_and_ends_a_word() {
        let mut buf = two_rows("abcdefghi", "\u{4e2d}xy");
        buf.set_cursor_pos(Some(0), Some(1));
        buf.erase_chars(2);
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");

        // The column the glyph did not fit in is now a blank of the line, like
        // the two erased ones.
        assert_eq!(
            buf.extract_text(buf.row_number_at(0), 0, buf.row_number_at(1), 9),
            "abcdefghi   xy"
        );
        assert_eq!(
            word(&buf, 0, 5).map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 8)))
        );
        assert_eq!(
            word(&buf, 1, 2).map(|u| (u.start, u.end)),
            Some((cell(&buf, 1, 2), cell(&buf, 1, 3)))
        );
    }

    #[test]
    fn a_word_stops_at_an_erased_tail_of_the_upper_row() {
        // The erase ends the wrap, so the rows are two lines.
        let mut buf = two_rows("abcdefghij", "klm");
        buf.set_cursor_pos(Some(6), Some(0));
        buf.erase_line_to_end();
        assert_eq!(buf.rows()[1].join, RowJoin::NewLogicalLine);
        let (upper, lower) = both_halves(&buf, 5);
        assert_eq!(
            upper.map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 5))),
            "clicked above the gap"
        );
        assert_eq!(
            lower.map(|u| (u.start, u.end)),
            Some((cell(&buf, 1, 0), cell(&buf, 1, 2))),
            "clicked below the gap"
        );
    }

    #[test]
    fn a_word_joins_over_a_wrap_with_no_gap() {
        let buf = two_rows("abcdefghij", "klm");
        let (upper, lower) = both_halves(&buf, 5);
        let whole = Some((cell(&buf, 0, 0), cell(&buf, 1, 2)));
        assert_eq!(upper.map(|u| (u.start, u.end)), whole);
        assert_eq!(lower.map(|u| (u.start, u.end)), whole);
    }

    #[test]
    fn a_word_joins_over_a_gap_of_one_before_a_wide_head() {
        let buf = two_rows("abcdefghi", "\u{4e2d}xy");
        assert_eq!(buf.rows()[0].cells().len(), 9, "setup: one column short");
        let (upper, lower) = both_halves(&buf, 5);
        let whole = Some((cell(&buf, 0, 0), cell(&buf, 1, 3)));
        assert_eq!(upper.map(|u| (u.start, u.end)), whole);
        assert_eq!(lower.map(|u| (u.start, u.end)), whole);
    }

    #[test]
    fn a_word_stops_at_a_gap_of_one_before_a_narrow_head() {
        let mut buf = two_rows("abcdefghi", "\u{4e2d}xy");
        overwrite_the_head(&mut buf, "kl");
        let (upper, lower) = both_halves(&buf, 5);
        assert_eq!(
            upper.map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 8)))
        );
        assert_eq!(
            lower.map(|u| (u.start, u.end)),
            Some((cell(&buf, 1, 0), cell(&buf, 1, 3)))
        );
    }

    #[test]
    fn a_word_stops_at_a_gap_of_several_columns_before_a_narrow_head() {
        let mut buf = block_after("abcdefg", 1, 4);
        overwrite_the_head(&mut buf, "klm");
        assert_eq!(buf.rows()[0].cells().len(), 7, "setup: three short");
        let (upper, lower) = both_halves(&buf, 5);
        assert_eq!(
            upper.map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 6)))
        );
        assert_eq!(
            lower.map(|u| (u.start, u.end)),
            Some((cell(&buf, 1, 0), cell(&buf, 1, 2)))
        );
    }

    #[test]
    fn a_word_joins_over_a_double_width_row_whose_halved_width_is_filled() {
        use crate::row::LineWidth;

        let mut buf = Buffer::new(10, 4).with_scrollback_limit(100);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        write(&mut buf, "abcdefgh");
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
        assert_eq!(buf.rows()[0].cells().len(), 5, "setup: the halved width");
        let (upper, lower) = both_halves(&buf, 2);
        let whole = Some((cell(&buf, 0, 0), cell(&buf, 1, 2)));
        assert_eq!(upper.map(|u| (u.start, u.end)), whole);
        assert_eq!(lower.map(|u| (u.start, u.end)), whole);
    }

    #[test]
    fn a_word_stops_at_a_gap_of_one_on_a_double_width_row() {
        use crate::row::LineWidth;

        let mut buf = Buffer::new(10, 4).with_scrollback_limit(100);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        write(&mut buf, "abcd\u{4e2d}");
        assert_eq!(buf.rows()[0].cells().len(), 4, "setup: one column short");
        overwrite_the_head(&mut buf, "klm");
        let (upper, lower) = both_halves(&buf, 2);
        assert_eq!(
            upper.map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 3)))
        );
        assert_eq!(
            lower.map(|u| (u.start, u.end)),
            Some((cell(&buf, 1, 0), cell(&buf, 1, 2)))
        );
    }

    #[test]
    fn a_word_stops_at_a_gap_of_several_columns_on_a_double_width_row() {
        use freminal_common::buffer_states::{
            cell_width::WidthSource, modes::irm::Irm, text_sizing::TextSizing,
        };

        use crate::row::LineWidth;

        // A four-column block after two letters: three columns are left of the
        // halved width of five.
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(100);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        write(&mut buf, "ab");
        buf.insert_multicells(
            TextSizing::default(),
            &[crate::buffer::MulticellBlock {
                text: TChar::Ascii(b'x'),
                width: 4,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
        assert_eq!(buf.rows()[0].cells().len(), 2, "setup: three short");
        overwrite_the_head(&mut buf, "klm");
        let (upper, lower) = both_halves(&buf, 1);
        assert_eq!(
            upper.map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 1)))
        );
        assert_eq!(
            lower.map(|u| (u.start, u.end)),
            Some((cell(&buf, 1, 0), cell(&buf, 1, 2)))
        );
    }

    // ── A wrap over the gap a block left ────────────────────────────────

    /// `prefix`, then one text sizing block of `scale` and `width` holding
    /// `x`, in a ten-column buffer tall enough for the block.
    fn block_after(prefix: &str, scale: u8, width: u8) -> Buffer {
        use freminal_common::buffer_states::{
            cell_width::WidthSource,
            modes::irm::Irm,
            text_sizing::{TextScale, TextSizing},
        };

        let mut buf = Buffer::new(10, 6).with_scrollback_limit(100);
        write(&mut buf, prefix);
        buf.insert_multicells(
            TextSizing {
                scale: TextScale::new(scale).expect("a valid scale"),
                ..TextSizing::default()
            },
            &[crate::buffer::MulticellBlock {
                text: TChar::Ascii(b'x'),
                width,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
        buf
    }

    #[test]
    fn a_word_joins_a_block_that_wrapped_for_lack_of_room() {
        // (prefix, scale, width, the block's last column)
        for (prefix, scale, width, last) in [
            ("abcdefghi", 1, 2, 1),
            ("abcdefgh", 1, 3, 2),
            ("abcdefg", 2, 2, 3),
            ("abcdefghi", 2, 2, 3),
        ] {
            let buf = block_after(prefix, scale, width);
            let (upper, lower) = both_halves(&buf, 2);
            let whole = Some((cell(&buf, 0, 0), cell(&buf, 1, last)));
            let case = format!("{prefix} {scale} {width}");
            assert_eq!(upper.map(|u| (u.start, u.end)), whole, "{case}: upper");
            assert_eq!(lower.map(|u| (u.start, u.end)), whole, "{case}: lower");
        }
    }

    /// A block of `columns` columns written over the head that wrapped onto the
    /// second row.
    fn overwrite_the_head_with_a_block(buf: &mut Buffer, columns: u8) {
        use freminal_common::buffer_states::{
            cell_width::WidthSource, modes::irm::Irm, text_sizing::TextSizing,
        };

        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_multicells(
            TextSizing::default(),
            &[crate::buffer::MulticellBlock {
                text: TChar::Ascii(b'y'),
                width: columns,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
    }

    #[test]
    fn a_word_stops_at_a_tail_wider_than_the_block_after_it() {
        // A four-column block left three columns; a two-column one replaces
        // it.
        let mut buf = block_after("abcdefg", 1, 4);
        overwrite_the_head_with_a_block(&mut buf, 2);
        let (upper, lower) = both_halves(&buf, 2);
        assert_eq!(
            upper.map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 6)))
        );
        assert_eq!(
            lower.map(|u| (u.start, u.end)),
            Some((cell(&buf, 1, 0), cell(&buf, 1, 1)))
        );
    }

    #[test]
    fn a_word_stops_at_a_tail_as_wide_as_the_block_after_it() {
        let mut buf = block_after("abcdefgh", 1, 3);
        overwrite_the_head_with_a_block(&mut buf, 2);
        let (upper, lower) = both_halves(&buf, 2);
        assert_eq!(
            upper.map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 7)))
        );
        assert_eq!(
            lower.map(|u| (u.start, u.end)),
            Some((cell(&buf, 1, 0), cell(&buf, 1, 1)))
        );
    }

    // ── The configured word-character rule ──────────────────────────────

    fn rule(main: &str, forward: &str) -> Arc<WordCharacters> {
        Arc::new(WordCharacters::new(
            WordCharacterSet::new(main),
            WordCharacterSet::new(forward),
        ))
    }

    /// A 20-column, 3-row buffer holding `s` on its first row, with `rule`.
    fn one_line(s: &str, rule: Arc<WordCharacters>) -> Buffer {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(100);
        buf.set_word_characters(rule);
        write(&mut buf, s);
        buf
    }

    /// The columns `(first, last)` of the word at `col` of the first row.
    fn span(buf: &Buffer, col: usize) -> (usize, usize) {
        let found = word(buf, 0, col).expect("the row exists");
        assert_eq!(found.start.row, found.end.row, "one row");
        (found.start.col, found.end.col)
    }

    #[test]
    fn a_path_is_one_word_by_default() {
        let buf = one_line("cd /usr/local/bin x", Arc::default());
        assert_eq!(span(&buf, 5), (3, 16));
        assert_eq!(span(&buf, 0), (0, 1));
    }

    #[test]
    fn a_configured_character_joins_a_word() {
        let plain = one_line("a,b", Arc::default());
        assert_eq!(span(&plain, 0), (0, 0));
        let comma = one_line("a,b", rule(",", ""));
        assert_eq!(span(&comma, 0), (0, 2));
        assert_eq!(span(&comma, 2), (0, 2));
    }

    #[test]
    fn an_empty_set_splits_a_word_at_punctuation() {
        let buf = one_line("ab-cd.ef", rule("", ""));
        assert_eq!(span(&buf, 1), (0, 1));
        assert_eq!(span(&buf, 3), (3, 4));
        assert_eq!(span(&buf, 2), (2, 2), "the delimiter selects itself");
    }

    #[test]
    fn the_forward_set_decides_to_the_right_of_the_click() {
        // Left of the click the main set (the defaults, so `-` and `.` are word
        // characters); right of it only `-`.
        let buf = one_line("a-b.c", rule("@-./_~?&=%+#", "-"));
        assert_eq!(span(&buf, 2), (0, 2), "right of `b`: `.` is not forward");
        assert_eq!(span(&buf, 0), (0, 2));
        assert_eq!(
            span(&buf, 4),
            (0, 4),
            "left of `c`: `.` is a main character"
        );
    }

    #[test]
    fn a_url_is_one_word() {
        let buf = one_line("https://host/x?a=1 z", Arc::default());
        assert_eq!(span(&buf, 0), (0, 17));
        assert_eq!(span(&buf, 5), (0, 17), "the colon of `://` is part of it");
        assert_eq!(span(&buf, 12), (0, 17));
    }

    #[test]
    fn a_colon_without_two_slashes_ends_a_word() {
        let buf = one_line("ab:cd a:/b", Arc::default());
        assert_eq!(span(&buf, 0), (0, 1));
        assert_eq!(span(&buf, 3), (3, 4));
        assert_eq!(span(&buf, 6), (6, 6));
    }

    #[test]
    fn box_drawing_delimits_words_unless_configured() {
        let default = one_line("ab\u{2502}cd", Arc::default());
        assert_eq!(span(&default, 0), (0, 1));
        assert_eq!(span(&default, 3), (3, 4));
        let joined = one_line("ab\u{2502}cd", rule("\u{2502}", ""));
        assert_eq!(span(&joined, 0), (0, 4));
    }

    #[test]
    fn non_ascii_letters_and_numbers_are_word_characters() {
        let buf = one_line("\u{e9}t\u{e9} x", Arc::default());
        assert_eq!(span(&buf, 0), (0, 2));
    }

    /// A 5-column buffer holding `s`, wrapped, with `rule`.
    fn wrapped(s: &str, rule: Arc<WordCharacters>) -> Buffer {
        let mut buf = Buffer::new(5, 3).with_scrollback_limit(100);
        buf.set_word_characters(rule);
        write(&mut buf, s);
        buf
    }

    #[test]
    fn a_word_continues_over_a_wrap_through_a_set_character() {
        let buf = wrapped("abcd_ef", Arc::default());
        assert_eq!(rows_of(&buf), ["abcd_", "ef"]);
        let whole = Some((cell(&buf, 0, 0), cell(&buf, 1, 1)));
        let extent = |idx, col| word(&buf, idx, col).map(|u| (u.start, u.end));
        assert_eq!(extent(0, 1), whole);
        assert_eq!(extent(1, 0), whole);
        let split = wrapped("abcd_ef", rule("", ""));
        assert_eq!(
            word(&split, 0, 1).map(|u| (u.start, u.end)),
            Some((cell(&split, 0, 0), cell(&split, 0, 3)))
        );
    }

    #[test]
    fn a_wrap_over_a_forward_only_character_continues_downward_only() {
        let buf = wrapped("abcd-ef", rule("", "-"));
        assert_eq!(rows_of(&buf), ["abcd-", "ef"]);
        let extent = |idx, col| word(&buf, idx, col).map(|u| (u.start, u.end));
        assert_eq!(
            extent(0, 1),
            Some((cell(&buf, 0, 0), cell(&buf, 1, 1))),
            "downward the forward set applies"
        );
        assert_eq!(
            extent(1, 0),
            Some((cell(&buf, 1, 0), cell(&buf, 1, 1))),
            "upward the main set applies"
        );
    }

    #[test]
    fn a_colon_that_ends_a_row_does_not_look_across_the_wrap() {
        let buf = wrapped("abcd://x", Arc::default());
        assert_eq!(rows_of(&buf), ["abcd:", "//x"]);
        // The colon is the last cell of its row: the slashes are on the next
        // row, so it is not a word character.
        assert_eq!(
            word(&buf, 0, 1).map(|u| (u.start, u.end)),
            Some((cell(&buf, 0, 0), cell(&buf, 0, 3)))
        );
    }

    #[test]
    fn the_rule_is_replaced_without_touching_the_rows() {
        let mut buf = one_line("a,b", Arc::default());
        let before = rows_of(&buf);
        let custom = rule(",", "");
        buf.set_word_characters(Arc::clone(&custom));
        assert!(Arc::ptr_eq(buf.word_characters(), &custom));
        assert_eq!(rows_of(&buf), before);
        assert_eq!(span(&buf, 0), (0, 2));
    }

    #[test]
    fn a_full_reset_keeps_the_rule() {
        let custom = rule(",", "");
        let mut buf = one_line("a,b", Arc::clone(&custom));
        buf.full_reset();
        assert!(Arc::ptr_eq(buf.word_characters(), &custom));
    }

    #[test]
    fn the_alternate_screen_keeps_the_rule_both_ways() {
        let custom = rule(",", "");
        let mut buf = one_line("a,b", Arc::clone(&custom));
        buf.switch_to_alternate();
        assert!(Arc::ptr_eq(buf.word_characters(), &custom));
        buf.switch_to_primary();
        assert!(Arc::ptr_eq(buf.word_characters(), &custom));
    }

    #[test]
    fn a_resize_while_the_alternate_screen_is_up_keeps_the_rule() {
        let custom = rule(",", "");
        let mut buf = one_line("a,b", Arc::clone(&custom));
        buf.switch_to_alternate();
        let _ = buf.set_size(10, 3, 0);
        buf.switch_to_primary();
        assert!(Arc::ptr_eq(buf.word_characters(), &custom));
    }
}
