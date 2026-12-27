// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The oracle for soft wraps across an erase.
//!
//! A row wraps when the row below it continues its logical line. An erase that
//! blanks the last column of such a row (the halved width on a double-width
//! row) must end that wrap: kept, it would join unrelated text on a resize, in
//! a line selection, in a copy and in URL detection.
//!
//! So, for every row that wrapped with something other than a blank on its
//! last column before an erase of characters, DCH, EL or ED 0 to 2: if that
//! column is blank afterwards, the row below no longer continues it. This
//! holds whichever row the control named, since a tall block is erased on
//! every row it covers. DCH and ECH end the cursor row's wrap whatever they
//! blank, so for that row this is weaker than the buffer's own rule.
//!
//! The rule is not held for insert characters, scrolls or text writes. They
//! move or draw cells rather than erase rows, so they can put blanks in the
//! last column of a row that rightly still wraps. ED 3 and ED 22 drop or move
//! whole rows and are not checked either.
//!
//! A row packed into a compressed block is never read, since reading it would
//! decompress it and so disturb the storage the target is fuzzing. Rows are
//! followed by number, which these controls leave alone.

use freminal_buffer::{
    buffer::Buffer,
    cell::CellRole,
    row::{Row, RowJoin},
};
use freminal_common::buffer_states::{row_number::RowNumber, tchar::TChar};

use super::oracles::OracleFailure;

/// The last column a row's text wraps at.
const fn last_column(row: &Row) -> usize {
    let width = if row.line_width.is_double_width() {
        row.width() / 2
    } else {
        row.width()
    };
    width.saturating_sub(1)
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

/// A wrapping row with something on its last column.
struct FilledRow {
    number: RowNumber,
    column: usize,
}

/// The rows to hold to the rule across one erase, captured before it.
pub struct WrappedRows {
    rows: Vec<FilledRow>,
}

impl WrappedRows {
    /// Every readable row that wraps and holds something on its last column.
    #[must_use]
    pub fn capture(buffer: &Buffer) -> Self {
        let rows = buffer
            .rows()
            .iter()
            .enumerate()
            .filter(|(index, row)| !row.is_evicted() && wraps(buffer, *index))
            .filter_map(|(index, row)| {
                let column = last_column(row);
                (!is_blank(row, column)).then(|| FilledRow {
                    number: buffer.row_number_at(index),
                    column,
                })
            })
            .collect();
        Self { rows }
    }

    /// After the erase: no captured row whose last column is now blank still
    /// wraps. Returns how many rows had that column blanked.
    ///
    /// # Errors
    /// Returns the first such row the erase left wrapping.
    pub fn check(&self, buffer: &Buffer) -> Result<usize, OracleFailure> {
        let mut blanked = 0;
        for filled in &self.rows {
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
                return Err(OracleFailure::WrapOutlivedBlankedColumn {
                    row_number: filled.number.get(),
                    column: filled.column,
                });
            }
            blanked += 1;
        }
        Ok(blanked)
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

    use super::super::{
        driver::Session,
        ops::{EraseDisplay, EraseLine, Header, Op},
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

    /// Row 0 full of text and wrapped onto row 1.
    fn wrapped() -> Session {
        let mut session = Session::new(header());
        for _ in 0..11 {
            session.apply(&Op::Text("a".to_owned()));
        }
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");
        session
    }

    #[test]
    fn a_last_column_blanked_with_the_wrap_kept_is_reported() {
        let mut session = wrapped();
        let before = WrappedRows::capture(session.buffer());
        // A written space blanks the column and, being a write, keeps the wrap:
        // the state no erase may leave.
        session.apply(&Op::CursorPosition { x: 9, y: 0 });
        session.apply(&Op::Text(" ".to_owned()));
        assert!(wraps(session.buffer(), 0), "setup");

        assert_eq!(
            before.check(session.buffer()),
            Err(OracleFailure::WrapOutlivedBlankedColumn {
                row_number: session.buffer().row_number_at(0).get(),
                column: 9,
            })
        );
    }

    #[test]
    fn a_wrap_kept_over_a_filled_last_column_is_accepted_and_not_counted() {
        let mut session = wrapped();
        let before = WrappedRows::capture(session.buffer());
        session.apply(&Op::CursorPosition { x: 4, y: 0 });
        session.apply(&Op::EraseLine(EraseLine::ToStart));

        assert_eq!(before.check(session.buffer()), Ok(0));
    }

    #[test]
    fn the_oracle_runs_after_the_erases_and_counts_the_rows_they_blank() {
        let erases = [
            ("ECH", Op::EraseChars(1), 9),
            ("DCH", Op::DeleteChars(1), 9),
            ("EL 0", Op::EraseLine(EraseLine::ToEnd), 4),
            ("EL 1", Op::EraseLine(EraseLine::ToStart), 9),
            ("EL 2", Op::EraseLine(EraseLine::All), 4),
            ("ED 0", Op::EraseDisplay(EraseDisplay::ToEnd), 4),
            ("ED 2", Op::EraseDisplay(EraseDisplay::All), 4),
        ];
        for (name, op, x) in erases {
            let mut session = wrapped();
            session.apply(&Op::CursorPosition { x, y: 0 });
            assert_eq!(session.run(&[op], 1), Ok(()), "{name}");
            assert_eq!(session.blanked_wraps_checked(), 1, "{name}");
        }
        // ED 1 reaches row 0 from the row below it.
        let mut session = wrapped();
        session.apply(&Op::CursorPosition { x: 0, y: 1 });
        let ed_1 = Op::EraseDisplay(EraseDisplay::ToStart);
        assert_eq!(session.run(&[ed_1], 1), Ok(()));
        assert_eq!(session.blanked_wraps_checked(), 1);
    }

    #[test]
    fn the_oracle_does_not_run_after_a_write_or_an_insert() {
        for (name, op) in [
            ("text", Op::Text(" ".to_owned())),
            ("ICH", Op::InsertChars(9)),
            ("ED 3", Op::EraseDisplay(EraseDisplay::Scrollback)),
        ] {
            let mut session = wrapped();
            session.apply(&Op::CursorPosition { x: 9, y: 0 });
            assert_eq!(session.run(&[op], 1), Ok(()), "{name}");
            assert_eq!(session.blanked_wraps_checked(), 0, "{name}");
        }
    }

    #[test]
    fn a_tall_block_erased_from_its_lower_row_is_checked_on_the_row_above() {
        let mut session = Session::new(header());
        session.apply(&Op::CursorPosition { x: 8, y: 0 });
        session.apply(&Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: "a".to_owned(),
        });
        session.apply(&Op::Text("b".to_owned()));
        assert!(wraps(session.buffer(), 0), "setup: row 0 wraps");

        session.apply(&Op::CursorPosition { x: 0, y: 1 });
        let el_2 = Op::EraseLine(EraseLine::All);
        assert_eq!(session.run(&[el_2], 1), Ok(()));
        assert_eq!(session.blanked_wraps_checked(), 1);
    }
}
