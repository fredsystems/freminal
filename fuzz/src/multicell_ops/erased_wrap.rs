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
//! An erase ends wraps only on the rows its sequence clears itself. A tall
//! block is erased on every row it covers, whatever erases it, and that changes
//! no other row's wrap. So what may and must end follows from the operation and
//! the cursor alone, not from which cells changed or where a row wrapped.
//!
//! Wraps that must end:
//!
//! - **The cursor row**, after ECH, DCH or EL 2, whatever they blanked. Not
//!   after a count of zero, or DCH with the cursor outside the left and right
//!   margins, which do nothing.
//! - **The cursor row after EL 0** that starts at column 0, or that erases
//!   text of the line where nothing in the next row could have left a gap
//!   (both below). It starts at the
//!   cursor, or at the head of a wide glyph or the left edge of a block under
//!   the cursor. It erases text of the line when a stored cell from there to
//!   the column the row wrapped at is anything but a narrow space outside any
//!   block, a lower row of a block excepted: that belongs to the line the
//!   block starts on, and what stands right of the column is left over from
//!   something else. The column is the one the buffer recorded when a write
//!   wrapped off the row, else the last column.
//! - **The rows ED clears**: the cursor row and every row below it (ED 0), the
//!   screen rows above the cursor (ED 1), every screen row (ED 2).
//! - **The cursor row after EL 1 or ED 1**, exactly when no text is left on
//!   it: every stored cell is a narrow space outside any block.
//! - **The first screen row's own mark**, after a full clear (ED 2, ED 0 from
//!   the top left, ED 1 from the last cell): it no longer continues the
//!   scrollback.
//!
//! The cursor row keeps its wrap after an EL 0 that erases such text over a
//! gap: it blanks, up to the column the row wrapped at, fewer columns than
//! the wide glyph or text sizing block starting the next row needs. A shell
//! clears the column such a character did not fit in before printing it, and
//! the gap may hold text from before the line wrapped. That character is
//! looked for at the next row's first text, a block's lower row excepted,
//! and, while DECLRMM is on, at the left margin.
//!
//! Either is right after an EL 0 past column 0 that erases such text when
//! neither of those two places holds a wide glyph or block too big for the
//! columns blanked, but some other cell of the next row does. Margins since
//! moved leave the one that did not fit anywhere in the row, and nothing
//! records where it landed.
//!
//! Wraps that must not end, so every row that wrapped still does:
//!
//! - **The cursor row after EL 0** past column 0 that erases no text of the
//!   line, or erases it over a gap (above).
//! - **After ECH, DCH, ICH, EL, ED 0 or 1 short of a full clear, DECDWL,
//!   DECDHL or DECSWL**, every wrapping row the rules above do not name,
//!   whatever its cells did. The cursor row is one of them after ICH and a
//!   line size change, and after EL 1 or ED 1 when text is left on it.
//! - **After a text write that caused no scroll**, in either insert mode. A
//!   write scrolls only by wrapping off the bottom margin or the last screen
//!   row, and leaves the cursor there, since nothing in a write moves it back
//!   up. So the rule is held when the cursor was on neither row before the
//!   write and is on neither after it, and no row was added or evicted.
//!
//! Not held, so a wrong wrap after these goes unseen: a wrap kept, or ended,
//! by EL 0 because the recorded column is missing or older than the row's
//! text, since the same record is read here; a wrap kept because the next
//! row's first text, or its cell at the left margin now in force, is a wide
//! glyph or block other than the one that did not fit; either outcome of the
//! EL 0 above that may keep or end it; scrolls, line inserts and deletes,
//! unscrolls, resizes and restores of saved rows; block draws, which can
//! scroll the screen to make room and leave the cursor above the bottom; a
//! write that scrolls or adds a row; the rows a full clear does not clear; ED
//! 3 and ED 22, which drop or move whole rows; and what the cells of packed
//! rows hold, which are never read, since reading them would decompress them
//! and so disturb the storage the target is fuzzing.
//!
//! These rules go by the record the buffer keeps of the column a row wrapped
//! at, and by no record of where the next row's first character landed. A
//! buffer that kept a truer one would be reported by them where it is right,
//! so they have to change with such a record.
//!
//! The joins are metadata and are read for every row. Rows are followed by
//! number, which these operations leave alone.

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
    /// Wrapping cursor rows ECH, DCH, EL 0, EL 2 or ED 0 ended.
    pub cursor_rows: usize,
    /// Cursor rows left wrapping by an EL 0 that erased text over fewer
    /// columns than the next row's first character needs.
    pub kept_over_gap: usize,
    /// Cursor rows left wrapping by an EL 0 past column 0 that erased no text
    /// of the line.
    pub kept_over_blanks: usize,
    /// Wrapping cursor rows of an EL 0 over text that may keep or end the
    /// wrap, whichever the buffer did.
    pub undecided_over_gap: usize,
    /// Wrapping rows other than the cursor row that ED ended.
    pub cleared_rows: usize,
    /// Wrapping cursor rows EL 1 or ED 1 left blank, and so ended.
    pub blank_rows: usize,
    /// Wrapping cursor rows EL 1 or ED 1 left text on, and so kept.
    pub rows_with_text: usize,
    /// Full clears with a first screen row that was a continuation.
    pub full_clears: usize,
    /// Continuations held across a text write.
    pub kept_by_write: usize,
    /// Wraps held across an erase or a line size change that does not name
    /// their rows.
    pub held: usize,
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

/// Whether the cell is anything but a narrow space outside any block.
fn is_text(cell: &Cell) -> bool {
    cell.role() != CellRole::Narrow || !matches!(cell.tchar(), TChar::Space | TChar::Ascii(b' '))
}

/// Whether the cell is text of the line its row holds: any text but a lower
/// row of a block.
fn is_line_text(cell: &Cell) -> bool {
    let lower_row = matches!(cell.role(), CellRole::Multicell(block) if block.dy() > 0);
    !lower_row && is_text(cell)
}

/// Whether no text of any kind is left on the row.
fn holds_no_text(row: &Row) -> bool {
    !row.cells().iter().any(is_text)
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

/// What an EL 0 must do to the cursor row's wrap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum El0 {
    End,
    /// Keep it, having erased no text of the line.
    KeepOverBlanks,
    /// Keep it, having erased text over a gap.
    KeepOverGap,
    /// Either: it erased text, and a cell of the next row that neither place
    /// looked at may be the one that did not fit.
    Undecided,
}

/// What `op` must do to the cursor row's wrap, when it is an EL 0: see the
/// module documentation. Worked out from the cells before the erase.
fn el_0_verdict(buffer: &Buffer, op: &Op) -> Option<El0> {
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
    let end = wrap_column(row) + 1;
    let erases_text = row.cells().iter().take(end).skip(first).any(is_line_text);
    Some(if first == 0 {
        El0::End
    } else if !erases_text {
        El0::KeepOverBlanks
    } else {
        over_text(buffer, end.saturating_sub(first))
    })
}

/// The verdict for an EL 0 past column 0 that erased text over the last
/// `blanked` columns of the cursor row.
fn over_text(buffer: &Buffer, blanked: usize) -> El0 {
    let Some(below) = buffer
        .rows()
        .get(buffer.cursor().pos.y + 1)
        .filter(|below| !below.is_evicted())
    else {
        return El0::End;
    };
    let too_big = |role: CellRole| {
        let needs = match role {
            CellRole::WideHead => 2,
            CellRole::Multicell(block) if block.dx() == 0 && block.dy() == 0 => block.columns(),
            CellRole::Narrow | CellRole::WideContinuation | CellRole::Multicell(_) => 1,
        };
        blanked < needs
    };
    let first_text = below.cells().iter().position(is_line_text);
    let left_margin =
        (buffer.is_declrmm_enabled() == Declrmm::Enabled).then(|| buffer.left_right_margins().0);
    if first_text
        .into_iter()
        .chain(left_margin)
        .any(|col| too_big(below.resolve_cell(col).role()))
    {
        El0::KeepOverGap
    } else if below.cells().iter().any(|cell| too_big(cell.role())) {
        El0::Undecided
    } else {
        El0::End
    }
}

/// What `op` does to wraps by what its sequence clears, with the cursor where
/// it is.
struct Cleared {
    /// The indices of the rows whose wraps it ends.
    ends: Range<usize>,
    /// The cursor row, when its wrap depends on what is left on it.
    by_text: Option<usize>,
}

/// What `op` clears, or `None` when no rule for the rows it leaves alone
/// applies to it.
fn cleared_by(buffer: &Buffer, op: &Op) -> Option<Cleared> {
    let cursor = buffer.cursor().pos.y;
    let top = screen_start(buffer);
    let cursor_row = |acts: bool| cursor..cursor + usize::from(acts);
    let ends = match op {
        Op::EraseChars(n) => cursor_row(*n > 0),
        Op::DeleteChars(n) => cursor_row(*n > 0 && !outside_margins(buffer)),
        Op::EraseLine(EraseLine::ToEnd | EraseLine::All) => cursor_row(true),
        Op::EraseDisplay(EraseDisplay::ToEnd) => cursor..buffer.rows().len(),
        Op::EraseDisplay(EraseDisplay::ToStart) => top..cursor,
        Op::EraseDisplay(EraseDisplay::All) => top..buffer.rows().len(),
        Op::InsertChars(_) | Op::LineWidth(_) | Op::EraseLine(EraseLine::ToStart) => {
            cursor_row(false)
        }
        _ => return None,
    };
    let by_text = matches!(
        op,
        Op::EraseLine(EraseLine::ToStart) | Op::EraseDisplay(EraseDisplay::ToStart)
    )
    .then_some(cursor);
    Some(Cleared { ends, by_text })
}

/// What a text write must leave in place.
struct Written {
    continuations: Vec<RowNumber>,
    retained: usize,
    first: RowNumber,
}

/// What one operation is held to, captured before it. Each row is one that
/// wrapped.
#[derive(Default)]
pub struct WrapCapture {
    /// Rows that must go on wrapping.
    held: Vec<RowNumber>,
    /// Rows the operation clears, which must no longer wrap.
    ended: Vec<RowNumber>,
    /// The cursor row, when its wrap ends exactly if no text is left on it.
    by_text: Option<RowNumber>,
    /// The cursor row of an EL 0 that need not end its wrap, with the verdict.
    spared_by_el_0: Option<(RowNumber, El0)>,
    /// The cursor row.
    cursor: Option<RowNumber>,
    cleared_top: Option<RowNumber>,
    written: Option<Written>,
}

impl WrapCapture {
    /// What `op` is held to on `buffer`.
    #[must_use]
    pub fn capture(buffer: &Buffer, op: &Op) -> Self {
        let cursor = buffer.cursor().pos.y;
        let clears_screen = clears_screen(buffer, op);
        let top = screen_start(buffer);
        let el_0 = el_0_verdict(buffer, op);
        let mut capture = Self {
            cursor: (cursor < buffer.rows().len()).then(|| buffer.row_number_at(cursor)),
            cleared_top: (clears_screen
                && buffer
                    .rows()
                    .get(top)
                    .is_some_and(|row| row.join == RowJoin::ContinueLogicalLine))
            .then(|| buffer.row_number_at(top)),
            written: (matches!(op, Op::Text(_) | Op::LongClusters(_)) && !at_a_bottom(buffer))
                .then(|| Written {
                    continuations: continuations(buffer),
                    retained: buffer.rows().len(),
                    first: buffer.row_number_at(0),
                }),
            ..Self::default()
        };
        let Some(cleared) = cleared_by(buffer, op) else {
            return capture;
        };
        for index in (0..buffer.rows().len()).filter(|index| wraps(buffer, *index)) {
            let number = buffer.row_number_at(index);
            if cleared.by_text == Some(index) {
                capture.by_text = Some(number);
            } else if index == cursor && el_0.is_some_and(|verdict| verdict != El0::End) {
                capture.spared_by_el_0 = el_0.map(|verdict| (number, verdict));
            } else if cleared.ends.contains(&index) {
                capture.ended.push(number);
            } else if !clears_screen {
                capture.held.push(number);
            }
        }
        capture
    }

    /// Hold `buffer`, after the operation, to the capture, counting in
    /// `checks` what there was to check.
    ///
    /// # Errors
    /// Returns the first row whose wrap is wrong.
    pub fn check(&self, buffer: &Buffer, checks: &mut WrapChecks) -> Result<(), OracleFailure> {
        for &number in &self.ended {
            let still_wraps = buffer
                .row_index_of(number)
                .is_some_and(|index| wraps(buffer, index));
            if still_wraps {
                return Err(OracleFailure::ErasedRowStillWraps {
                    row_number: number.get(),
                });
            } else if self.cursor == Some(number) {
                checks.cursor_rows += 1;
            } else {
                checks.cleared_rows += 1;
            }
        }
        for &number in &self.held {
            let Some(index) = buffer.row_index_of(number) else {
                continue;
            };
            if !wraps(buffer, index) {
                return Err(ended_wrongly(buffer, index));
            }
            checks.held += 1;
        }
        self.check_by_text(buffer, checks)?;
        self.check_spared_by_el_0(buffer, checks)?;
        if let Some(number) = self.cleared_top {
            if continues(buffer, number) {
                return Err(OracleFailure::FullClearLeftContinuation {
                    row_number: number.get(),
                });
            }
            checks.full_clears += 1;
        }
        if let Some(written) = &self.written
            && !at_a_bottom(buffer)
            && buffer.rows().len() == written.retained
            && buffer.row_number_at(0) == written.first
        {
            Self::check_written(buffer, written)?;
            checks.kept_by_write += written.continuations.len();
        }
        Ok(())
    }

    /// The cursor row of EL 1 or ED 1 still wraps exactly when text is left on
    /// it.
    fn check_by_text(&self, buffer: &Buffer, checks: &mut WrapChecks) -> Result<(), OracleFailure> {
        let Some(number) = self.by_text else {
            return Ok(());
        };
        let Some(index) = buffer.row_index_of(number) else {
            return Ok(());
        };
        let blank = buffer.rows().get(index).is_some_and(holds_no_text);
        match (blank, wraps(buffer, index)) {
            (true, true) => Err(OracleFailure::ErasedRowStillWraps {
                row_number: number.get(),
            }),
            (false, false) => Err(ended_wrongly(buffer, index)),
            (true, false) => {
                checks.blank_rows += 1;
                Ok(())
            }
            (false, true) => {
                checks.rows_with_text += 1;
                Ok(())
            }
        }
    }

    /// The cursor row of an EL 0 that must keep its wrap still wraps.
    fn check_spared_by_el_0(
        &self,
        buffer: &Buffer,
        checks: &mut WrapChecks,
    ) -> Result<(), OracleFailure> {
        let Some((number, verdict)) = self.spared_by_el_0 else {
            return Ok(());
        };
        let Some(index) = buffer.row_index_of(number) else {
            return Ok(());
        };
        if verdict == El0::Undecided {
            checks.undecided_over_gap += 1;
            return Ok(());
        }
        if !wraps(buffer, index) {
            return Err(ended_wrongly(buffer, index));
        }
        if verdict == El0::KeepOverGap {
            checks.kept_over_gap += 1;
        } else {
            checks.kept_over_blanks += 1;
        }
        Ok(())
    }

    /// Every row a write found continuing still does.
    fn check_written(buffer: &Buffer, written: &Written) -> Result<(), OracleFailure> {
        written
            .continuations
            .iter()
            .find(|number| !continues(buffer, **number))
            .map_or(Ok(()), |number| {
                Err(OracleFailure::WrapEndedWrongly {
                    row_number: number.get(),
                })
            })
    }
}

/// The failure for the row at `index`, whose wrap was ended: it names the row
/// that no longer continues it.
fn ended_wrongly(buffer: &Buffer, index: usize) -> OracleFailure {
    OracleFailure::WrapEndedWrongly {
        row_number: buffer.row_number_at(index + 1).get(),
    }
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
    fn a_row_ed_clears_left_wrapping_is_reported() {
        for (kind, y) in [(EraseDisplay::ToEnd, 0), (EraseDisplay::ToStart, 2)] {
            let mut session = wrapped_twice();
            session.apply(&at(4, y));
            assert!(
                matches!(
                    check_as(&mut session, &Op::EraseDisplay(kind), &[]),
                    Err(OracleFailure::ErasedRowStillWraps { .. })
                ),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_blank_cursor_row_left_wrapping_by_el_1_or_ed_1_is_reported() {
        for claimed in [
            Op::EraseLine(EraseLine::ToStart),
            Op::EraseDisplay(EraseDisplay::ToStart),
        ] {
            let mut session = wrapped();
            // Spaces written over the whole row, which a write keeps wrapped.
            session.apply(&at(0, 0));
            for _ in 0..10 {
                session.apply(&text(" "));
            }
            session.apply(&at(9, 0));
            let row_number = session.buffer().row_number_at(0).get();
            assert_eq!(
                check_as(&mut session, &claimed, &[]),
                Err(OracleFailure::ErasedRowStillWraps { row_number }),
                "{claimed:?}"
            );
        }
    }

    #[test]
    fn a_last_column_blanked_with_text_left_keeps_the_wrap_unreported() {
        let mut session = wrapped();
        session.apply(&at(4, 0));
        // A written space blanks the column and keeps the wrap, and the row
        // still holds text, so EL 1 may leave it so.
        assert_eq!(
            check_as(
                &mut session,
                &Op::EraseLine(EraseLine::ToStart),
                &[at(9, 0), text(" ")],
            ),
            Ok(())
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
                Err(OracleFailure::ErasedRowStillWraps { row_number }),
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
        for (line, over_blanks, over_gap) in
            [("abcdefghi\u{4e2d}", 1, 0), ("abcdefghij\u{4e2d}", 0, 1)]
        {
            let mut session = wrapped_before(line);
            session.apply(&at(9, 0));
            let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
            assert_eq!(checks.kept_over_blanks, over_blanks, "{line}");
            assert_eq!(checks.kept_over_gap, over_gap, "{line}");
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
                Err(OracleFailure::ErasedRowStillWraps { row_number }),
                "column {x}"
            );
        }
    }

    #[test]
    fn an_el_0_past_the_end_of_a_double_width_row_must_keep_the_wrap() {
        // The row wraps at column 5, so the erase blanks no column.
        let mut session = Session::new(header());
        session.apply(&Op::LineWidth(LineWidth::DoubleWidth));
        session.apply(&text("abcdefg"));
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session.apply(&at(5, 0));
        let el_0 = Op::EraseLine(EraseLine::ToEnd);
        assert_eq!(check_as(&mut session, &el_0, &[]), Ok(()));
        let row_number = session.buffer().row_number_at(1).get();
        assert_eq!(
            check_as(&mut session, &el_0, &[Op::EraseLine(EraseLine::All)]),
            Err(OracleFailure::WrapEndedWrongly { row_number })
        );
    }

    /// Ten columns under margins from column 3, old text overwritten by a line
    /// whose wide glyph starts the next row at the margin, and `left` written
    /// left of the margin there.
    fn wrapped_at_a_left_margin(left: &str) -> Session {
        let mut session = Session::new(header());
        session.apply(&Op::LeftRightMarginMode(Declrmm::Enabled));
        session.apply(&Op::LeftRightMargins { left: 3, right: 10 });
        session.apply(&at(0, 1));
        session.apply(&text(left));
        for line in ["xxxxxxxx", "abcdefg\u{4e2d}"] {
            session.apply(&at(2, 0));
            session.apply(&text(line));
        }
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session
    }

    #[test]
    fn the_el_0_allowance_looks_at_the_first_text_and_at_the_left_margin() {
        for left in ["", "P"] {
            let mut session = wrapped_at_a_left_margin(left);
            session.apply(&at(9, 0));
            let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
            assert_eq!(checks.kept_over_gap, 1, "{left:?}");
        }
        // With the margins off, the glyph is the row's first text.
        let mut session = wrapped_at_a_left_margin("");
        session.apply(&Op::LeftRightMarginMode(Declrmm::Disabled));
        session.apply(&at(9, 0));
        let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
        assert_eq!(checks.kept_over_gap, 1);
    }

    #[test]
    fn a_glyph_left_where_the_margins_were_allows_either_outcome() {
        // The `P` is now the next row's first text, and neither margin in
        // force is where the glyph landed.
        for moved in [
            Op::LeftRightMarginMode(Declrmm::Disabled),
            Op::LeftRightMargins { left: 2, right: 10 },
        ] {
            let el_0 = Op::EraseLine(EraseLine::ToEnd);
            let at_the_gap = || {
                let mut session = wrapped_at_a_left_margin("P");
                session.apply(&moved);
                session.apply(&at(9, 0));
                session
            };

            // Kept: nothing is done after the capture.
            let mut session = at_the_gap();
            let capture = WrapCapture::capture(session.buffer(), &el_0);
            let mut checks = WrapChecks::default();
            assert_eq!(capture.check(session.buffer(), &mut checks), Ok(()));
            assert_eq!(checks.undecided_over_gap, 1, "{moved:?}");

            // Ended, as the buffer does.
            assert_eq!(session.run(std::slice::from_ref(&el_0), 1), Ok(()));
            assert!(!wraps(session.buffer(), 0), "{moved:?}");
            assert_eq!(session.wrap_checks().undecided_over_gap, 1, "{moved:?}");
        }
    }

    #[test]
    fn a_wrap_kept_where_no_cell_below_could_have_left_a_gap_is_reported() {
        // Narrow text below: over one column, over two, and from column 0
        // before a glyph that would otherwise allow either.
        let narrow = |x| {
            let mut session = wrapped_before("abcdefghijklm");
            session.apply(&at(x, 0));
            session
        };
        let mut from_column_0 = wrapped_at_a_left_margin("P");
        from_column_0.apply(&Op::LeftRightMarginMode(Declrmm::Disabled));
        from_column_0.apply(&at(0, 0));
        for mut session in [narrow(9), narrow(8), from_column_0] {
            let row_number = session.buffer().row_number_at(0).get();
            assert_eq!(
                check_as(&mut session, &Op::EraseLine(EraseLine::ToEnd), &[]),
                Err(OracleFailure::ErasedRowStillWraps { row_number })
            );
        }
    }

    #[test]
    fn a_wrap_ended_by_an_el_0_over_a_gap_is_reported() {
        let mut session = wrapped_before("abcdefghij\u{4e2d}");
        session.apply(&at(9, 0));
        let row_number = session.buffer().row_number_at(1).get();
        assert_eq!(
            check_as(
                &mut session,
                &Op::EraseLine(EraseLine::ToEnd),
                &[Op::EraseLine(EraseLine::All)]
            ),
            Err(OracleFailure::WrapEndedWrongly { row_number })
        );
    }

    #[test]
    fn el_0_right_of_the_column_the_row_wrapped_at_erases_no_text_of_the_line() {
        let mut session = wrapped_at_a_margin();
        session.apply(&at(6, 0));
        session.apply(&text("x"));
        session.apply(&at(6, 0));
        let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
        assert_eq!(checks.kept_over_blanks, 1);
    }

    /// A scale-2 block ending rows 0 and 1, and a line written from the start
    /// of row 1, which wraps before the block's lower row.
    fn wrapped_before_a_lower_row() -> Session {
        let mut session = Session::new(header());
        session.apply(&at(8, 0));
        session.apply(&tall_block());
        session.apply(&at(0, 1));
        session.apply(&text("abcdefghij"));
        assert!(wraps(session.buffer(), 1), "setup: row 1 wraps");
        session
    }

    #[test]
    fn el_0_over_a_lower_row_erases_no_text_of_the_line() {
        let mut session = wrapped_before_a_lower_row();
        session.apply(&at(8, 1));
        let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
        assert_eq!(checks.kept_over_blanks, 1);
    }

    #[test]
    fn el_0_looks_past_a_lower_row_for_the_glyph_that_did_not_fit() {
        let mut session = Session::new(header());
        session.apply(&tall_block());
        session.apply(&text("xxxxxxxx"));
        session.apply(&at(2, 0));
        session.apply(&text("abcdefg\u{4e2d}"));
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session.apply(&at(9, 0));
        let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
        assert_eq!(checks.kept_over_gap, 1);
    }

    #[test]
    fn a_wrap_ended_by_an_el_0_over_blank_columns_is_reported() {
        let mut session = wrapped_before("abcdefghi\u{4e2d}");
        session.apply(&at(9, 0));
        let row_number = session.buffer().row_number_at(1).get();
        assert_eq!(
            check_as(
                &mut session,
                &Op::EraseLine(EraseLine::ToEnd),
                &[Op::EraseLine(EraseLine::All)]
            ),
            Err(OracleFailure::WrapEndedWrongly { row_number })
        );
    }

    #[test]
    fn an_el_0_over_a_gap_may_keep_the_wrap_where_it_erases_a_tall_block() {
        // Two columns are named, fewer than the three-column block below
        // needs; that the block they hold goes whole changes nothing.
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
        let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
        assert_eq!(checks.kept_over_gap, 1);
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
    fn a_wrap_ended_by_a_write_or_an_el_1_leaving_text_is_reported() {
        for claimed in [text("z"), Op::EraseLine(EraseLine::ToStart)] {
            let mut session = wrapped();
            session.apply(&at(4, 0));
            let row_number = session.buffer().row_number_at(1).get();
            assert_eq!(
                check_as(&mut session, &claimed, &[at(9, 0), Op::EraseChars(1)]),
                Err(OracleFailure::WrapEndedWrongly { row_number }),
                "{claimed:?}"
            );
        }
    }

    #[test]
    fn the_oracle_counts_the_erases_give_it_to_check() {
        // (name, operation, cursor column, cursor rows, blank rows, rows with
        // text)
        let erases = [
            ("ECH", Op::EraseChars(1), 9, 1, 0, 0),
            ("DCH", Op::DeleteChars(1), 9, 1, 0, 0),
            ("EL 0", Op::EraseLine(EraseLine::ToEnd), 4, 1, 0, 0),
            (
                "EL 1 to the end",
                Op::EraseLine(EraseLine::ToStart),
                9,
                0,
                1,
                0,
            ),
            ("EL 1 short", Op::EraseLine(EraseLine::ToStart), 4, 0, 0, 1),
            ("EL 2", Op::EraseLine(EraseLine::All), 4, 1, 0, 0),
            ("ED 0", Op::EraseDisplay(EraseDisplay::ToEnd), 4, 1, 0, 0),
            ("ED 1", Op::EraseDisplay(EraseDisplay::ToStart), 4, 0, 0, 1),
        ];
        for (name, op, x, cursor_rows, blank_rows, rows_with_text) in erases {
            let mut session = wrapped();
            session.apply(&at(x, 0));
            let checks = checks_of(session, op);
            assert_eq!(checks.cursor_rows, cursor_rows, "{name}");
            assert_eq!(checks.blank_rows, blank_rows, "{name}");
            assert_eq!(checks.rows_with_text, rows_with_text, "{name}");
        }
        // ED 1 reaches row 0 from the row below it, and ED 2 from anywhere.
        for kind in [EraseDisplay::ToStart, EraseDisplay::All] {
            let mut session = wrapped();
            session.apply(&at(0, 1));
            let checks = checks_of(session, Op::EraseDisplay(kind));
            assert_eq!(checks.cleared_rows, 1, "{kind:?}");
        }
    }

    #[test]
    fn the_oracle_counts_a_full_clear_under_a_continuation() {
        let mut session = wrapped_into_scrollback();
        session.apply(&at(4, 1));
        let ed_2 = Op::EraseDisplay(EraseDisplay::All);
        assert_eq!(checks_of(session, ed_2).full_clears, 1);
    }

    #[test]
    fn the_oracle_counts_the_continuations_a_write_keeps() {
        let mut session = wrapped();
        session.apply(&at(4, 0));
        assert_eq!(checks_of(session, text("z")).kept_by_write, 1);
    }

    #[test]
    fn a_write_from_the_last_row_is_not_held_to_it() {
        let mut session = wrapped();
        session.apply(&at(0, 3));
        assert_eq!(checks_of(session, text("z")).kept_by_write, 0);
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
    fn a_wrap_ended_on_a_row_the_operation_does_not_name_is_reported() {
        for claimed in [
            Op::EraseChars(1),
            Op::InsertChars(1),
            Op::LineWidth(LineWidth::DoubleWidth),
            Op::EraseDisplay(EraseDisplay::ToEnd),
        ] {
            let mut session = wrapped_twice();
            session.apply(&at(0, 2));
            // EL 2 on row 1 ends its wrap, and changes its cells.
            let row_number = session.buffer().row_number_at(2).get();
            let capture = WrapCapture::capture(session.buffer(), &claimed);
            session.apply(&at(4, 1));
            session.apply(&Op::EraseLine(EraseLine::All));
            assert_eq!(
                capture.check(session.buffer(), &mut WrapChecks::default()),
                Err(OracleFailure::WrapEndedWrongly { row_number }),
                "{claimed:?}"
            );
        }
    }

    #[test]
    fn the_oracle_counts_the_wraps_held_beside_an_operation() {
        // (name, operation, cursor, rows held)
        let operations = [
            ("ECH", Op::EraseChars(1), (0, 2), 2),
            ("DCH", Op::DeleteChars(1), (0, 2), 2),
            ("ICH", Op::InsertChars(1), (0, 1), 2),
            ("EL 0", Op::EraseLine(EraseLine::ToEnd), (4, 1), 1),
            ("EL 1", Op::EraseLine(EraseLine::ToStart), (9, 1), 1),
            ("EL 2", Op::EraseLine(EraseLine::All), (0, 2), 2),
            ("ED 0", Op::EraseDisplay(EraseDisplay::ToEnd), (4, 1), 1),
            ("ED 1", Op::EraseDisplay(EraseDisplay::ToStart), (0, 1), 0),
            ("DECDWL", Op::LineWidth(LineWidth::DoubleWidth), (0, 0), 2),
            ("ED 2", Op::EraseDisplay(EraseDisplay::All), (0, 1), 0),
        ];
        for (name, op, (x, y), held) in operations {
            let mut session = wrapped_twice();
            session.apply(&at(x, y));
            assert_eq!(checks_of(session, op).held, held, "{name}");
        }
    }

    /// Row 0 wrapped at column 5, a right margin, onto a wide glyph, with the
    /// margins off again.
    fn wrapped_at_a_margin() -> Session {
        let mut session = Session::new(header());
        session.apply(&Op::LeftRightMarginMode(Declrmm::Enabled));
        session.apply(&Op::LeftRightMargins { left: 1, right: 6 });
        session.apply(&at(0, 0));
        session.apply(&text("abcde\u{4e2d}"));
        session.apply(&Op::LeftRightMarginMode(Declrmm::Disabled));
        assert_eq!(session.buffer().rows()[0].wrap_column(), Some(5), "setup");
        session
    }

    #[test]
    fn the_el_0_allowance_goes_by_the_column_the_row_wrapped_at() {
        // Column 5 holds nothing until a character is written there.
        for (written, over_blanks, over_gap) in [("", 1, 0), ("x", 0, 1)] {
            let mut session = wrapped_at_a_margin();
            session.apply(&at(5, 0));
            session.apply(&text(written));
            session.apply(&at(5, 0));
            let checks = checks_of(session, Op::EraseLine(EraseLine::ToEnd));
            assert_eq!(checks.kept_over_blanks, over_blanks, "{written:?}");
            assert_eq!(checks.kept_over_gap, over_gap, "{written:?}");
        }
    }

    #[test]
    fn a_margin_wrapped_row_is_ended_by_el_1_only_when_left_blank() {
        for (x, blank_rows, rows_with_text) in [(4, 1, 0), (3, 0, 1)] {
            let mut session = wrapped_at_a_margin();
            session.apply(&at(x, 0));
            let checks = checks_of(session, Op::EraseLine(EraseLine::ToStart));
            assert_eq!(checks.blank_rows, blank_rows, "column {x}");
            assert_eq!(checks.rows_with_text, rows_with_text, "column {x}");
        }
    }

    #[test]
    fn an_el_1_to_the_end_or_over_a_tall_block_is_judged_by_what_it_leaves() {
        let mut session = wrapped();
        session.apply(&at(9, 0));
        let el_1 = Op::EraseLine(EraseLine::ToStart);
        assert_eq!(checks_of(session, el_1.clone()).blank_rows, 1);

        let mut session = wrapped_after_a_tall_block();
        session.apply(&at(8, 1));
        assert_eq!(checks_of(session, el_1).held, 1);
    }

    #[test]
    fn the_oracle_counts_the_wraps_held_across_a_line_size_change() {
        let mut session = wrapped();
        session.apply(&at(0, 0));
        let dwl = Op::LineWidth(LineWidth::DoubleWidth);
        assert_eq!(checks_of(session, dwl).held, 1);
    }

    #[test]
    fn a_short_el_1_or_ed_1_over_a_tall_block_keeps_the_cursor_rows_wrap() {
        for op in [
            Op::EraseLine(EraseLine::ToStart),
            Op::EraseDisplay(EraseDisplay::ToStart),
        ] {
            let mut session = Session::new(header());
            session.apply(&tall_block());
            session.apply(&text("abcdefghi"));
            assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
            session.apply(&at(0, 0));
            assert_eq!(checks_of(session, op.clone()).rows_with_text, 1, "{op:?}");
        }
    }

    #[test]
    fn a_tall_block_erased_from_its_lower_row_is_held_to_the_wrap_above() {
        let mut session = wrapped_after_a_tall_block();
        session.apply(&at(0, 1));
        let el_2 = Op::EraseLine(EraseLine::All);
        assert_eq!(checks_of(session, el_2).held, 1);
    }
}
