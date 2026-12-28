// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The oracles for soft wraps: which operations must end one, and which must
//! not.
//!
//! A row wraps when the row below it continues its logical line. A wrap that
//! outlives the text it describes joins unrelated text on a resize, in a line
//! selection, in a copy and in URL detection; one ended while its line is
//! still there splits it.
//!
//! The column a row wrapped at is the one the buffer recorded when a write
//! wrapped off it, else its last column (the halved width on a double-width
//! row). A right margin, DECDWL or a widened alternate screen leave the two
//! apart.
//!
//! Wraps that must end:
//!
//! - **A blanked wrap column.** For every row that wrapped with something
//!   other than a blank on the column it wrapped at before an erase of
//!   characters, DCH, EL or ED 0 to 2: if that column is blank afterwards, the
//!   row no longer wraps. This holds whichever row the control named, since a
//!   tall block is erased on every row it covers. DECDWL, DECDHL and DECSWL
//!   are held to it too, on rows with a recorded column.
//! - **The cursor row**, after ECH, DCH, EL 0 or EL 2, whatever they blanked.
//!   Not after a count of zero, or DCH with the cursor outside the left and
//!   right margins, which do nothing.
//! - **The first screen row's own mark**, after a full clear (ED 2, ED 0 from
//!   the top left, ED 1 from the last cell): it no longer continues the
//!   scrollback.
//!
//! The blanked wrap column and cursor row rules both allow one wrap to stay,
//! the cursor row's after EL 0: when the erase starts past column 0 and blanks
//! at least one column and fewer than the wide glyph or text sizing block
//! starting the next row needs, and no tall block holds the column the row
//! wrapped at. A shell clears the column such a character did not fit in
//! before printing it. The rule goes by the number of columns alone, and
//! cannot tell a gap from text there.
//!
//! Wraps that must not end, so every row that continued the one above still
//! does:
//!
//! - **After a text write that caused no scroll**, in either insert mode. A
//!   write scrolls only by wrapping off the bottom margin or the last screen
//!   row, and leaves the cursor there, since nothing in a write moves it back
//!   up. So the rule is held when the cursor was on neither row before the
//!   write and is on neither after it, and no row was added or evicted.
//! - **After EL 1 short of the wrap column** that met no tall block: neither
//!   the cursor nor the glyph or block under it reaches the column the row
//!   wrapped at, and no cell up to the cursor belongs to a block more than one
//!   row tall.
//! - **Beside an erase.** After ECH, DCH, EL 0, EL 2, ED short of a full clear
//!   or an EL 1 that the rule above does not cover, a row other than the cursor
//!   row that wrapped before still wraps unless the cell on the column it
//!   wrapped at changed. ED 0 is not held to the rows below the cursor, nor
//!   ED 1 to the screen rows above it, which they blank themselves. The cursor
//!   row is held to it after an EL 1 or ED 1 that stops short of its wrap
//!   column.
//! - **Beside a line size change.** After DECDWL, DECDHL or DECSWL every row
//!   with a recorded column, the cursor row included, is held the same way.
//!
//! Not held, so a wrong wrap after these goes unseen: insert characters,
//! scrolls, line inserts and deletes, unscrolls, resizes and restores of
//! saved rows (the first four of which move or draw blanks into the last
//! column of a row that may rightly still wrap); a lower half of a block, its
//! upper rows evicted, erased by a line move that does not cut it; a line size
//! change on a row with no recorded column; an EL 0 over a gap that ends a
//! wrap it may keep; block draws, which can scroll the screen to make room and
//! leave the cursor above the bottom; a write that scrolls or adds a row; a
//! wrap ended wrongly on a row whose wrap column the same erase changed; and
//! ED 3 and ED 22, which drop or move whole rows.
//!
//! The cells of a row packed into a compressed block are never read, since
//! reading them would decompress it and so disturb the storage the target is
//! fuzzing. The joins are metadata and are read for every row. Rows are
//! followed by number, which these operations leave alone.

use std::ops::Range;

use freminal_buffer::{
    buffer::Buffer,
    cell::{Cell, CellRole},
    row::{Row, RowJoin},
};
use freminal_common::buffer_states::{
    modes::declrmm::Declrmm, row_number::RowNumber, tchar::TChar,
};

use super::{
    ops::{EraseDisplay, EraseLine, Op},
    oracles::OracleFailure,
};

/// How many times each rule has had something to check.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WrapChecks {
    /// Wrapping rows whose wrap column an erase blanked.
    pub blanked_rows: usize,
    /// Wrapping cursor rows after ECH, DCH, EL 0 or EL 2.
    pub cursor_rows: usize,
    /// Cursor rows left wrapping by an EL 0 over fewer columns than the next
    /// row's first character needs.
    pub kept_over_gap: usize,
    /// Full clears with a first screen row that was a continuation.
    pub full_clears: usize,
    /// Continuations held across a text write.
    pub kept_by_write: usize,
    /// Continuations held across an EL 1 short of the wrap column.
    pub kept_by_el_1: usize,
    /// Wraps held across an erase beside the rows it blanked.
    pub kept_beside_erase: usize,
}

/// The column a row wrapped at: the recorded one, else its last column.
fn wrap_column(row: &Row) -> usize {
    row.wrap_column().unwrap_or_else(|| {
        let width = if row.line_width.is_double_width() {
            row.width() / 2
        } else {
            row.width()
        };
        width.saturating_sub(1)
    })
}

fn is_blank(row: &Row, col: usize) -> bool {
    let cell = row.resolve_cell(col);
    cell.role() == CellRole::Narrow && matches!(cell.tchar(), TChar::Space | TChar::Ascii(b' '))
}

/// Whether the row below the row at `index` continues it.
fn wraps(buffer: &Buffer, index: usize) -> bool {
    buffer
        .rows()
        .get(index + 1)
        .is_some_and(|below| below.join == RowJoin::ContinueLogicalLine)
}

/// The index of the first screen row.
const fn screen_start(buffer: &Buffer) -> usize {
    buffer.rows().len().saturating_sub(buffer.terminal_height())
}

/// The cursor's screen row.
const fn cursor_screen_row(buffer: &Buffer) -> usize {
    buffer.cursor().pos.y.saturating_sub(screen_start(buffer))
}

/// Whether the cursor is on a row a wrapping write can scroll from.
const fn at_a_bottom(buffer: &Buffer) -> bool {
    let row = cursor_screen_row(buffer);
    row == buffer.scroll_region().1 || row + 1 >= buffer.terminal_height()
}

/// The numbers of the rows that continue the row above them.
fn continuations(buffer: &Buffer) -> Vec<RowNumber> {
    buffer
        .rows()
        .iter()
        .enumerate()
        .filter(|(_, row)| row.join == RowJoin::ContinueLogicalLine)
        .map(|(index, _)| buffer.row_number_at(index))
        .collect()
}

/// Whether DCH with the cursor where it is does nothing.
fn outside_margins(buffer: &Buffer) -> bool {
    let (left, right) = buffer.left_right_margins();
    buffer.is_declrmm_enabled() == Declrmm::Enabled
        && !(left..=right).contains(&buffer.cursor().pos.x)
}

/// The cursor row, when `op` must end its wrap and it has one.
fn cursor_row_to_end(buffer: &Buffer, op: &Op) -> Option<RowNumber> {
    let acts = match op {
        Op::EraseChars(n) => *n > 0,
        Op::DeleteChars(n) => *n > 0 && !outside_margins(buffer),
        Op::EraseLine(EraseLine::ToEnd | EraseLine::All) => true,
        _ => false,
    };
    let index = buffer.cursor().pos.y;
    (acts && wraps(buffer, index)).then(|| buffer.row_number_at(index))
}

/// Whether `op`, with the cursor where it is, clears the whole screen.
const fn clears_screen(buffer: &Buffer, op: &Op) -> bool {
    let cursor = buffer.cursor().pos;
    match op {
        Op::EraseDisplay(EraseDisplay::All) => true,
        Op::EraseDisplay(EraseDisplay::ToEnd) => cursor.x == 0 && cursor.y == screen_start(buffer),
        Op::EraseDisplay(EraseDisplay::ToStart) => {
            cursor.x + 1 >= buffer.terminal_width()
                && cursor_screen_row(buffer) + 1 >= buffer.terminal_height()
        }
        _ => false,
    }
}

/// The cursor row, when `op` is an EL 0 that may leave its wrap: see the
/// module documentation. Worked out from the cells before the erase.
fn el_0_gap_row(buffer: &Buffer, op: &Op) -> Option<RowNumber> {
    if !matches!(op, Op::EraseLine(EraseLine::ToEnd)) {
        return None;
    }
    let cursor = buffer.cursor().pos;
    let row = buffer.rows().get(cursor.y)?;
    let first = match row.resolve_cell(cursor.x).role() {
        CellRole::Multicell(block) => cursor.x.saturating_sub(usize::from(block.dx())),
        CellRole::WideContinuation => cursor.x.saturating_sub(1),
        CellRole::Narrow | CellRole::WideHead => cursor.x,
    };
    let gap = (wrap_column(row) + 1).saturating_sub(first);
    let below = buffer
        .rows()
        .get(cursor.y + 1)
        .filter(|below| !below.is_evicted())?;
    let needs = match below.resolve_cell(0).role() {
        CellRole::WideHead => 2,
        CellRole::Multicell(block) if block.dx() == 0 && block.dy() == 0 => block.columns(),
        CellRole::Narrow | CellRole::WideContinuation | CellRole::Multicell(_) => 1,
    };
    let tall_block_at_the_edge = row
        .resolve_cell(wrap_column(row))
        .multicell()
        .is_some_and(|block| block.rows() > 1);
    (first > 0 && gap > 0 && gap < needs && !tall_block_at_the_edge)
        .then(|| buffer.row_number_at(cursor.y))
}

/// Whether EL 1 (or ED 1) at the cursor stops short of the column its row
/// wrapped at.
fn stops_short_of_wrap(buffer: &Buffer) -> bool {
    let cursor = buffer.cursor().pos;
    let Some(row) = buffer.rows().get(cursor.y) else {
        return false;
    };
    let end = match row.resolve_cell(cursor.x).role() {
        CellRole::Multicell(block) => {
            cursor.x.saturating_sub(usize::from(block.dx())) + block.columns()
        }
        CellRole::WideHead => cursor.x + 2,
        CellRole::Narrow | CellRole::WideContinuation => cursor.x + 1,
    };
    end <= wrap_column(row)
}

/// Whether EL 1 at the cursor stops short of the wrap column and meets no
/// tall block.
fn el_1_stops_short(buffer: &Buffer) -> bool {
    let cursor = buffer.cursor().pos;
    stops_short_of_wrap(buffer)
        && buffer.rows().get(cursor.y).is_some_and(|row| {
            !(0..=cursor.x).any(|col| {
                row.resolve_cell(col)
                    .multicell()
                    .is_some_and(|block| block.rows() > 1)
            })
        })
}

/// What an operation must leave in place.
enum Kept {
    /// Nothing is held to it.
    Nothing,
    /// Every continuation, after a text write that causes no scroll.
    AcrossWrite {
        rows: Vec<RowNumber>,
        retained: usize,
        first: RowNumber,
    },
    /// Every continuation, after an EL 1 short of the last column.
    AcrossEl1 { rows: Vec<RowNumber> },
}

/// A wrapping row an operation must leave wrapping while the column it wrapped
/// at is unchanged.
struct BesideRow {
    number: RowNumber,
    column: usize,
    cell: Cell,
}

/// The rows `op` blanks itself besides the cursor row, as indices; `None` when
/// the rules for the rows beside an erase or a line size change do not apply
/// to `op`.
fn blanked_by(buffer: &Buffer, op: &Op) -> Option<Range<usize>> {
    let cursor = buffer.cursor().pos.y;
    let applies = match op {
        Op::EraseChars(n) => *n > 0,
        Op::DeleteChars(n) => *n > 0 && !outside_margins(buffer),
        Op::EraseLine(EraseLine::ToEnd | EraseLine::All) | Op::LineWidth(_) => true,
        Op::EraseLine(EraseLine::ToStart) => !el_1_stops_short(buffer),
        Op::EraseDisplay(EraseDisplay::ToEnd | EraseDisplay::ToStart) => !clears_screen(buffer, op),
        _ => false,
    };
    applies.then(|| match op {
        Op::EraseDisplay(EraseDisplay::ToEnd) => cursor + 1..buffer.rows().len(),
        Op::EraseDisplay(EraseDisplay::ToStart) => screen_start(buffer)..cursor,
        _ => cursor..cursor,
    })
}

/// Whether the cursor row too is held to the rule for the rows beside `op`.
fn holds_cursor_row_beside(buffer: &Buffer, op: &Op) -> bool {
    match op {
        Op::LineWidth(_) => true,
        Op::EraseLine(EraseLine::ToStart) | Op::EraseDisplay(EraseDisplay::ToStart) => {
            stops_short_of_wrap(buffer)
        }
        _ => false,
    }
}

/// A wrapping row with something on the column it wrapped at.
struct FilledRow {
    number: RowNumber,
    column: usize,
}

/// What one operation is held to, captured before it.
pub struct WrapCapture {
    filled: Vec<FilledRow>,
    cursor_row: Option<RowNumber>,
    /// The cursor row, when its wrap may stay: no rule then ends it.
    gap_row: Option<RowNumber>,
    cleared_top: Option<RowNumber>,
    kept: Kept,
    /// The rows beside an erase that must go on wrapping.
    beside: Vec<BesideRow>,
}

impl WrapCapture {
    /// What `op` is held to on `buffer`.
    #[must_use]
    pub fn capture(buffer: &Buffer, op: &Op) -> Self {
        let erases = matches!(
            op,
            Op::DeleteChars(_)
                | Op::EraseChars(_)
                | Op::EraseLine(_)
                | Op::EraseDisplay(EraseDisplay::ToEnd | EraseDisplay::ToStart | EraseDisplay::All)
        );
        let filled = match op {
            _ if erases => Self::filled_rows(buffer),
            Op::LineWidth(_) => {
                let mut filled = Self::filled_rows(buffer);
                filled.retain(|row| has_record(buffer, row.number));
                filled
            }
            _ => Vec::new(),
        };
        let top = screen_start(buffer);
        let cleared_top = (clears_screen(buffer, op)
            && buffer
                .rows()
                .get(top)
                .is_some_and(|row| row.join == RowJoin::ContinueLogicalLine))
        .then(|| buffer.row_number_at(top));
        let kept = match op {
            Op::Text(_) | Op::LongClusters(_) if !at_a_bottom(buffer) => Kept::AcrossWrite {
                rows: continuations(buffer),
                retained: buffer.rows().len(),
                first: buffer.row_number_at(0),
            },
            Op::EraseLine(EraseLine::ToStart) if el_1_stops_short(buffer) => Kept::AcrossEl1 {
                rows: continuations(buffer),
            },
            _ => Kept::Nothing,
        };
        Self {
            filled,
            cursor_row: cursor_row_to_end(buffer, op),
            gap_row: el_0_gap_row(buffer, op),
            cleared_top,
            kept,
            beside: Self::beside_rows(buffer, op),
        }
    }

    /// Every readable row that wraps and must go on doing so: not the rows
    /// `op` blanks itself, nor the cursor row unless it is held too.
    fn beside_rows(buffer: &Buffer, op: &Op) -> Vec<BesideRow> {
        let Some(blanked) = blanked_by(buffer, op) else {
            return Vec::new();
        };
        let cursor = buffer.cursor().pos.y;
        let cursor_held = holds_cursor_row_beside(buffer, op);
        // A line size change moves the column a row with no record is judged
        // by, so only recorded rows are held to it.
        let recorded_only = matches!(op, Op::LineWidth(_));
        buffer
            .rows()
            .iter()
            .enumerate()
            .filter(|(index, row)| {
                (*index != cursor || cursor_held)
                    && !blanked.contains(index)
                    && !row.is_evicted()
                    && (!recorded_only || row.wrap_column().is_some())
                    && wraps(buffer, *index)
            })
            .map(|(index, row)| {
                let column = wrap_column(row);
                BesideRow {
                    number: buffer.row_number_at(index),
                    column,
                    cell: row.resolve_cell(column),
                }
            })
            .collect()
    }

    /// Every readable row that wraps and holds something on the column it
    /// wrapped at.
    fn filled_rows(buffer: &Buffer) -> Vec<FilledRow> {
        buffer
            .rows()
            .iter()
            .enumerate()
            .filter(|(index, row)| !row.is_evicted() && wraps(buffer, *index))
            .filter_map(|(index, row)| {
                let column = wrap_column(row);
                (!is_blank(row, column)).then(|| FilledRow {
                    number: buffer.row_number_at(index),
                    column,
                })
            })
            .collect()
    }

    /// Hold `buffer`, after the operation, to the capture, counting in
    /// `checks` what there was to check.
    ///
    /// # Errors
    /// Returns the first row whose wrap is wrong.
    pub fn check(&self, buffer: &Buffer, checks: &mut WrapChecks) -> Result<(), OracleFailure> {
        self.check_blanked(buffer, checks)?;
        self.check_beside(buffer, checks)?;
        if let Some(number) = self.cursor_row {
            let still_wraps = buffer
                .row_index_of(number)
                .is_some_and(|index| wraps(buffer, index));
            if !still_wraps {
                checks.cursor_rows += 1;
            } else if self.gap_row == Some(number) {
                checks.kept_over_gap += 1;
            } else {
                return Err(OracleFailure::CursorRowStillWraps {
                    row_number: number.get(),
                });
            }
        }
        if let Some(number) = self.cleared_top {
            if continues(buffer, number) {
                return Err(OracleFailure::FullClearLeftContinuation {
                    row_number: number.get(),
                });
            }
            checks.full_clears += 1;
        }
        match &self.kept {
            Kept::Nothing => {}
            Kept::AcrossWrite {
                rows,
                retained,
                first,
            } => {
                if !at_a_bottom(buffer)
                    && buffer.rows().len() == *retained
                    && buffer.row_number_at(0) == *first
                {
                    Self::check_kept(buffer, rows)?;
                    checks.kept_by_write += rows.len();
                }
            }
            Kept::AcrossEl1 { rows } => {
                Self::check_kept(buffer, rows)?;
                checks.kept_by_el_1 += rows.len();
            }
        }
        Ok(())
    }

    /// No captured row whose wrap column is now blank still wraps.
    fn check_blanked(&self, buffer: &Buffer, checks: &mut WrapChecks) -> Result<(), OracleFailure> {
        for filled in &self.filled {
            let Some(index) = buffer.row_index_of(filled.number) else {
                continue;
            };
            let Some(row) = buffer.rows().get(index).filter(|row| !row.is_evicted()) else {
                continue;
            };
            if !is_blank(row, filled.column) {
                continue;
            }
            if wraps(buffer, index) {
                if self.gap_row == Some(filled.number) {
                    continue;
                }
                return Err(OracleFailure::WrapOutlivedBlankedColumn {
                    row_number: filled.number.get(),
                    column: filled.column,
                });
            }
            checks.blanked_rows += 1;
        }
        Ok(())
    }

    /// Every captured row beside the operation whose wrap column is unchanged
    /// still wraps.
    fn check_beside(&self, buffer: &Buffer, checks: &mut WrapChecks) -> Result<(), OracleFailure> {
        for beside in &self.beside {
            let Some(index) = buffer.row_index_of(beside.number) else {
                continue;
            };
            let unchanged = buffer.rows().get(index).is_some_and(|row| {
                !row.is_evicted() && row.resolve_cell(beside.column) == beside.cell
            });
            if !unchanged {
                continue;
            }
            if !wraps(buffer, index) {
                return Err(OracleFailure::WrapEndedWrongly {
                    row_number: buffer.row_number_at(index + 1).get(),
                });
            }
            checks.kept_beside_erase += 1;
        }
        Ok(())
    }

    /// Every row in `rows` still continues the row above it.
    fn check_kept(buffer: &Buffer, rows: &[RowNumber]) -> Result<(), OracleFailure> {
        rows.iter()
            .find(|number| !continues(buffer, **number))
            .map_or(Ok(()), |number| {
                Err(OracleFailure::WrapEndedWrongly {
                    row_number: number.get(),
                })
            })
    }
}

/// Whether the row numbered `number` has a recorded wrap column.
fn has_record(buffer: &Buffer, number: RowNumber) -> bool {
    buffer
        .row_index_of(number)
        .and_then(|index| buffer.rows().get(index))
        .is_some_and(|row| row.wrap_column().is_some())
}

/// Whether the row numbered `number` continues the row above it.
fn continues(buffer: &Buffer, number: RowNumber) -> bool {
    buffer
        .row_index_of(number)
        .and_then(|index| buffer.rows().get(index))
        .is_some_and(|row| row.join == RowJoin::ContinueLogicalLine)
}

#[cfg(test)]
mod tests {
    use freminal_buffer::row::LineWidth;
    use freminal_common::buffer_states::{
        modes::irm::Irm,
        text_sizing::{TextScale, TextSizing},
    };

    use super::super::{
        driver::Session,
        ops::{Header, Op},
    };
    use super::*;

    fn header() -> Header {
        Header {
            columns: 10,
            rows: 4,
            scrollback_limit: 24,
            snapshot_spacing: 1,
        }
    }

    fn text(s: &str) -> Op {
        Op::Text(s.to_owned())
    }

    fn at(x: usize, y: usize) -> Op {
        Op::CursorPosition { x, y }
    }

    /// Row 0 full of text and wrapped onto row 1.
    fn wrapped() -> Session {
        let mut session = Session::new(header());
        for _ in 0..11 {
            session.apply(&text("a"));
        }
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session
    }

    /// The first screen row continues the last scrollback row.
    fn wrapped_into_scrollback() -> Session {
        let mut session = wrapped();
        session.apply(&at(0, 3));
        session.apply(&Op::LineFeed);
        assert_eq!(screen_start(session.buffer()), 1, "setup");
        assert!(wraps(session.buffer(), 0), "setup");
        session
    }

    fn tall_block() -> Op {
        Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: "a".to_owned(),
        }
    }

    /// A scale-2 block ending row 0, which wraps onto row 1.
    fn wrapped_after_a_tall_block() -> Session {
        let mut session = Session::new(header());
        session.apply(&at(8, 0));
        session.apply(&tall_block());
        session.apply(&text("b"));
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session
    }

    /// Hold the state `after` leaves to what `claimed` must do, as if
    /// `claimed` had done it.
    fn check_as(session: &mut Session, claimed: &Op, after: &[Op]) -> Result<(), OracleFailure> {
        let capture = WrapCapture::capture(session.buffer(), claimed);
        for op in after {
            session.apply(op);
        }
        capture.check(session.buffer(), &mut WrapChecks::default())
    }

    /// Run `op` under every oracle and return what the wrap oracle checked.
    fn checks_of(mut session: Session, op: Op) -> WrapChecks {
        assert_eq!(session.run(&[op], 1), Ok(()));
        session.wrap_checks()
    }

    #[test]
    fn a_last_column_blanked_with_the_wrap_kept_is_reported() {
        let mut session = wrapped();
        session.apply(&at(4, 0));
        // A written space blanks the column and, being a write, keeps the
        // wrap: the state no erase may leave.
        let failure = check_as(
            &mut session,
            &Op::EraseLine(EraseLine::ToStart),
            &[at(9, 0), text(" ")],
        );
        assert_eq!(
            failure,
            Err(OracleFailure::WrapOutlivedBlankedColumn {
                row_number: session.buffer().row_number_at(0).get(),
                column: 9,
            })
        );
    }

    #[test]
    fn a_cursor_row_left_wrapping_is_reported() {
        let mut session = wrapped();
        session.apply(&at(4, 0));
        let row_number = session.buffer().row_number_at(0).get();
        for op in [
            Op::EraseChars(1),
            Op::DeleteChars(1),
            Op::EraseLine(EraseLine::ToEnd),
            Op::EraseLine(EraseLine::All),
        ] {
            assert_eq!(
                check_as(&mut session, &op, &[]),
                Err(OracleFailure::CursorRowStillWraps { row_number }),
                "{op:?}"
            );
        }
    }

    /// `line`, which wraps before its last character.
    fn wrapped_before(line: &str) -> Session {
        let mut session = Session::new(header());
        session.apply(&text(line));
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session
    }

    #[test]
    fn an_el_0_over_the_gap_a_wide_glyph_left_keeps_the_wrap() {
        // The gap alone, and the gap under text the erase blanks.
        for line in ["abcdefghi\u{4e2d}", "abcdefghij\u{4e2d}"] {
            let mut session = wrapped_before(line);
            session.apply(&at(9, 0));
            let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
            assert_eq!(checks.kept_over_gap, 1, "{line}");
            assert_eq!(checks.cursor_rows, 0, "{line}");
        }
    }

    #[test]
    fn a_wrap_kept_by_an_el_0_wider_than_the_gap_is_reported() {
        for x in [0, 8] {
            let mut session = wrapped_before("abcdefghi\u{4e2d}");
            session.apply(&at(x, 0));
            let row_number = session.buffer().row_number_at(0).get();
            assert_eq!(
                check_as(&mut session, &Op::EraseLine(EraseLine::ToEnd), &[]),
                Err(OracleFailure::CursorRowStillWraps { row_number }),
                "column {x}"
            );
        }
    }

    #[test]
    fn a_wrap_kept_by_an_el_0_past_the_end_of_a_double_width_row_is_reported() {
        // The row wraps at column 5, so the erase blanks no column.
        let mut session = Session::new(header());
        session.apply(&Op::LineWidth(LineWidth::DoubleWidth));
        session.apply(&text("abcdefg"));
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session.apply(&at(5, 0));
        let row_number = session.buffer().row_number_at(0).get();
        assert_eq!(
            check_as(&mut session, &Op::EraseLine(EraseLine::ToEnd), &[]),
            Err(OracleFailure::CursorRowStillWraps { row_number })
        );
    }

    #[test]
    fn a_wrap_kept_by_an_el_0_over_a_tall_block_at_the_edge_is_reported() {
        // Two columns are named, fewer than the three-column block below
        // needs, but the block they hold is tall and goes whole.
        let mut session = Session::new(header());
        session.apply(&at(8, 0));
        session.apply(&tall_block());
        session.apply(&Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(3),
                ..TextSizing::default()
            },
            text: "b".to_owned(),
        });
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session.apply(&at(8, 0));
        let row_number = session.buffer().row_number_at(0).get();
        assert_eq!(
            check_as(&mut session, &Op::EraseLine(EraseLine::ToEnd), &[]),
            Err(OracleFailure::CursorRowStillWraps { row_number })
        );
    }

    #[test]
    fn a_full_clear_leaving_the_first_row_a_continuation_is_reported() {
        for (x, y, kind) in [
            (4, 1, EraseDisplay::All),
            (0, 0, EraseDisplay::ToEnd),
            (9, 3, EraseDisplay::ToStart),
        ] {
            let mut session = wrapped_into_scrollback();
            session.apply(&at(x, y));
            let row_number = session.buffer().row_number_at(1).get();
            assert_eq!(
                check_as(&mut session, &Op::EraseDisplay(kind), &[]),
                Err(OracleFailure::FullClearLeftContinuation { row_number }),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_wrap_ended_by_a_write_or_a_short_el_1_is_reported() {
        for claimed in [text("z"), Op::EraseLine(EraseLine::ToStart)] {
            let mut session = wrapped();
            session.apply(&at(4, 0));
            let row_number = session.buffer().row_number_at(1).get();
            assert_eq!(
                check_as(&mut session, &claimed, &[Op::EraseLine(EraseLine::All)]),
                Err(OracleFailure::WrapEndedWrongly { row_number }),
                "{claimed:?}"
            );
        }
    }

    #[test]
    fn the_oracle_counts_what_the_erases_give_it_to_check() {
        let erases = [
            ("ECH", Op::EraseChars(1), 9, 1, 1),
            ("DCH", Op::DeleteChars(1), 9, 1, 1),
            ("EL 0", Op::EraseLine(EraseLine::ToEnd), 4, 1, 1),
            ("EL 1", Op::EraseLine(EraseLine::ToStart), 9, 1, 0),
            ("EL 2", Op::EraseLine(EraseLine::All), 4, 1, 1),
            ("ED 0", Op::EraseDisplay(EraseDisplay::ToEnd), 4, 1, 0),
            ("ED 2", Op::EraseDisplay(EraseDisplay::All), 4, 1, 0),
        ];
        for (name, op, x, blanked_rows, cursor_rows) in erases {
            let mut session = wrapped();
            session.apply(&at(x, 0));
            let checks = checks_of(session, op);
            assert_eq!(checks.blanked_rows, blanked_rows, "{name}");
            assert_eq!(checks.cursor_rows, cursor_rows, "{name}");
        }
        // ED 1 reaches row 0 from the row below it.
        let mut session = wrapped();
        session.apply(&at(0, 1));
        let ed_1 = Op::EraseDisplay(EraseDisplay::ToStart);
        assert_eq!(checks_of(session, ed_1).blanked_rows, 1);
    }

    #[test]
    fn the_oracle_counts_a_full_clear_under_a_continuation() {
        let mut session = wrapped_into_scrollback();
        session.apply(&at(4, 1));
        let ed_2 = Op::EraseDisplay(EraseDisplay::All);
        assert_eq!(checks_of(session, ed_2).full_clears, 1);
    }

    #[test]
    fn the_oracle_counts_the_continuations_writes_and_a_short_el_1_keep() {
        let mut session = wrapped();
        session.apply(&at(4, 0));
        assert_eq!(checks_of(session, text("z")).kept_by_write, 1);

        let mut session = wrapped();
        session.apply(&at(4, 0));
        let el_1 = Op::EraseLine(EraseLine::ToStart);
        assert_eq!(checks_of(session, el_1).kept_by_el_1, 1);
    }

    #[test]
    fn a_write_or_el_1_the_rule_does_not_cover_is_not_held_to_it() {
        // A write from the last screen row, and an EL 1 to the last column or
        // over a tall block.
        let mut session = wrapped();
        session.apply(&at(0, 3));
        assert_eq!(checks_of(session, text("z")).kept_by_write, 0);

        let mut session = wrapped();
        session.apply(&at(9, 0));
        let el_1 = Op::EraseLine(EraseLine::ToStart);
        assert_eq!(checks_of(session, el_1.clone()).kept_by_el_1, 0);

        let mut session = wrapped_after_a_tall_block();
        session.apply(&at(8, 1));
        assert_eq!(checks_of(session, el_1).kept_by_el_1, 0);
    }

    #[test]
    fn a_write_that_scrolls_is_not_held_to_it() {
        let mut session = wrapped();
        session.apply(&at(9, 3));
        assert_eq!(checks_of(session, text("zz")).kept_by_write, 0);
    }

    #[test]
    fn text_in_insert_mode_tearing_a_tall_block_is_held_to_its_wrap() {
        let mut session = wrapped_after_a_tall_block();
        session.apply(&Op::InsertMode(Irm::Insert));
        session.apply(&at(3, 1));
        assert_eq!(session.run(&[text("z")], 1), Ok(()));
        assert_eq!(session.wrap_checks().kept_by_write, 1);
        assert_eq!(session.buffer().rows()[0].resolve_cell(9).multicell(), None);
    }

    /// Rows 0 and 1 wrapped, the cursor on row 2 of the same line.
    fn wrapped_twice() -> Session {
        let mut session = Session::new(header());
        for _ in 0..21 {
            session.apply(&text("a"));
        }
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        assert!(wraps(session.buffer(), 1), "setup: row 1 wraps");
        session
    }

    #[test]
    fn a_wrap_ended_beside_an_erase_on_an_unchanged_row_is_reported() {
        let mut session = wrapped_twice();
        session.apply(&at(0, 2));
        // EL 2 on row 1 ends its wrap; the claimed ECH on row 2 may not.
        let row_number = session.buffer().row_number_at(2).get();
        let claimed = Op::EraseChars(1);
        let capture = WrapCapture::capture(session.buffer(), &claimed);
        session.apply(&at(4, 1));
        session.apply(&Op::EraseLine(EraseLine::ToEnd));
        session.apply(&text("aaaaaa"));
        assert!(!wraps(session.buffer(), 1), "setup: the wrap is ended");
        assert_eq!(
            capture.check(session.buffer(), &mut WrapChecks::default()),
            Err(OracleFailure::WrapEndedWrongly { row_number })
        );
    }

    #[test]
    fn the_oracle_counts_the_wraps_held_beside_an_erase() {
        // (name, operation, cursor, rows held)
        let erases = [
            ("ECH", Op::EraseChars(1), (0, 2), 2),
            ("DCH", Op::DeleteChars(1), (0, 2), 2),
            ("EL 0", Op::EraseLine(EraseLine::ToEnd), (4, 1), 1),
            ("EL 1", Op::EraseLine(EraseLine::ToStart), (9, 1), 1),
            ("EL 2", Op::EraseLine(EraseLine::All), (0, 2), 2),
            ("ED 0", Op::EraseDisplay(EraseDisplay::ToEnd), (4, 1), 1),
            ("ED 1", Op::EraseDisplay(EraseDisplay::ToStart), (0, 1), 1),
            ("ED 2", Op::EraseDisplay(EraseDisplay::All), (0, 1), 0),
        ];
        for (name, op, (x, y), held) in erases {
            let mut session = wrapped_twice();
            session.apply(&at(x, y));
            assert_eq!(checks_of(session, op).kept_beside_erase, held, "{name}");
        }
    }

    /// Row 0 wrapped at column 5, a right margin, with the margins off again.
    fn wrapped_at_a_margin() -> Session {
        let mut session = Session::new(header());
        session.apply(&Op::LeftRightMarginMode(Declrmm::Enabled));
        session.apply(&Op::LeftRightMargins { left: 1, right: 6 });
        session.apply(&at(0, 0));
        session.apply(&text("abcdefg"));
        session.apply(&Op::LeftRightMarginMode(Declrmm::Disabled));
        assert_eq!(session.buffer().rows()[0].wrap_column(), Some(5), "setup");
        session
    }

    #[test]
    fn a_wrap_is_judged_by_the_column_it_wrapped_at() {
        let mut session = wrapped_at_a_margin();
        session.apply(&at(5, 0));
        let el_1 = Op::EraseLine(EraseLine::ToStart);
        assert_eq!(checks_of(session, el_1).blanked_rows, 1);

        let mut session = wrapped_at_a_margin();
        session.apply(&at(4, 0));
        let el_1 = Op::EraseLine(EraseLine::ToStart);
        assert_eq!(checks_of(session, el_1).kept_by_el_1, 1);
    }

    #[test]
    fn the_oracle_counts_the_wraps_held_across_a_line_size_change() {
        let mut session = wrapped();
        session.apply(&at(0, 0));
        let dwl = Op::LineWidth(LineWidth::DoubleWidth);
        assert_eq!(checks_of(session, dwl).kept_beside_erase, 1);
    }

    #[test]
    fn a_short_el_1_or_ed_1_over_a_tall_block_holds_the_cursor_row() {
        for op in [
            Op::EraseLine(EraseLine::ToStart),
            Op::EraseDisplay(EraseDisplay::ToStart),
        ] {
            let mut session = Session::new(header());
            session.apply(&tall_block());
            session.apply(&text("abcdefghi"));
            assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
            session.apply(&at(0, 0));
            assert_eq!(
                checks_of(session, op.clone()).kept_beside_erase,
                1,
                "{op:?}"
            );
        }
    }

    #[test]
    fn a_tall_block_erased_from_its_lower_row_is_checked_on_the_row_above() {
        let mut session = wrapped_after_a_tall_block();
        session.apply(&at(0, 1));
        let el_2 = Op::EraseLine(EraseLine::All);
        assert_eq!(checks_of(session, el_2).blanked_rows, 1);
    }
}
