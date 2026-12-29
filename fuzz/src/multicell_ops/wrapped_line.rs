// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What [`Op::EraseWrappedLine`](super::Op::EraseWrappedLine) does before its
//! erase: write a line that wraps if none on the screen does, and put the
//! cursor on a wrapped line.
//!
//! Only the text and the positions are chosen here. The driver runs them as
//! ordinary text, CUP and EL 0 operations, so neither the write nor the erase
//! has a model of its own. Random input seldom wraps a line and then moves back
//! onto it, which this reaches in one operation.

use freminal_buffer::{buffer::Buffer, row::RowJoin};
use freminal_common::buffer_states::modes::{declrmm::Declrmm, decom::Decom};

use super::ops::{Op, WrapColumn, WrapSide, WrapText};

/// The index of the first screen row.
const fn screen_top(buffer: &Buffer) -> usize {
    buffer.rows().len().saturating_sub(buffer.terminal_height())
}

/// The indices of the screen rows that wrap onto another screen row.
fn wraps_on_screen(buffer: &Buffer) -> impl Iterator<Item = usize> {
    let rows = buffer.rows();
    (screen_top(buffer)..rows.len()).filter(|index| {
        rows.get(index + 1)
            .is_some_and(|below| below.join == RowJoin::ContinueLogicalLine)
    })
}

/// The column a line starts at when CUP puts the cursor in column 0.
fn home_column(buffer: &Buffer) -> usize {
    if buffer.is_decom_enabled() == Decom::OriginMode
        && buffer.is_declrmm_enabled() == Declrmm::Enabled
    {
        buffer.left_right_margins().0
    } else {
        0
    }
}

/// When no line wraps on the screen, the CUP and the text that write one from
/// the start of screen row `start_row`: letters filling the row and running a
/// few columns onto the next, never onto a third. `None` when a wrap is
/// already there.
pub(super) fn wrap_to_make(buffer: &Buffer, start_row: usize, text: WrapText) -> Option<[Op; 2]> {
    if wraps_on_screen(buffer).next().is_some() {
        return None;
    }
    let width = buffer.terminal_width();
    let (left, right) = if buffer.is_declrmm_enabled() == Declrmm::Enabled {
        buffer.left_right_margins()
    } else {
        (0, width.saturating_sub(1))
    };
    let (region_top, region_bottom) = buffer.scroll_region();
    let screen_row = if buffer.is_decom_enabled() == Decom::OriginMode {
        region_top + start_row.min(region_bottom.saturating_sub(region_top))
    } else {
        start_row
    };
    // The column a screen row's text ends before: half the screen on a
    // double-width or double-height row.
    let end = |row: usize| {
        let double = buffer
            .rows()
            .get(screen_top(buffer) + row)
            .is_some_and(|row| row.line_width.is_double_width());
        let line_end = if double { width / 2 } else { width };
        (right + 1).min(line_end)
    };
    let fill = end(screen_row).saturating_sub(home_column(buffer)).max(1);
    let next_row = end(screen_row + 1).saturating_sub(left).max(1);
    let letters = |count: usize| ('a'..='z').cycle().take(count);
    let written: String = match text {
        WrapText::Narrow => letters(fill + next_row.min(3)).collect(),
        WrapText::Wide => letters(fill - 1)
            .chain(['\u{4e2d}'])
            .chain(letters(next_row.saturating_sub(2).min(1)))
            .collect(),
    };
    Some([Op::CursorPosition { x: 0, y: start_row }, Op::Text(written)])
}

/// The CUP, zero-based, that puts the cursor on the chosen column of the chosen
/// side of the `pair`th wrap on the screen (wrapping past the last), or `None`
/// when no line wraps from one screen row onto the next.
///
/// Both numbers are what [`Buffer::set_cursor_pos`] takes: under origin mode
/// they are relative to the scroll region, and with DECLRMM to the left margin.
/// A target outside the region or margins is then clamped onto their nearest
/// row or column, as any CUP is.
pub(super) fn cursor_on_wrapped_line(
    buffer: &Buffer,
    pair: usize,
    side: WrapSide,
    column: WrapColumn,
) -> Option<(usize, usize)> {
    let rows = buffer.rows();
    let top = screen_top(buffer);
    let wrapped: Vec<usize> = wraps_on_screen(buffer).collect();
    let above = *wrapped.get(pair.checked_rem(wrapped.len())?)?;
    let index = match side {
        WrapSide::Wrapped => above,
        WrapSide::Continuation => above + 1,
    };
    // The last column the row stores a cell in.
    let last_written = rows.get(index)?.stored_cell_count().saturating_sub(1);
    let col = match column {
        WrapColumn::First => 0,
        WrapColumn::Second => 1,
        WrapColumn::LastWritten => last_written,
        WrapColumn::BeforeLastWritten => last_written.saturating_sub(1),
        WrapColumn::PastLastWritten => last_written + 1,
        WrapColumn::RowEnd => buffer.terminal_width().saturating_sub(1),
    };
    let row = index - top;
    if buffer.is_decom_enabled() != Decom::OriginMode {
        return Some((col, row));
    }
    let left = if buffer.is_declrmm_enabled() == Declrmm::Enabled {
        buffer.left_right_margins().0
    } else {
        0
    };
    Some((
        col.saturating_sub(left),
        row.saturating_sub(buffer.scroll_region().0),
    ))
}

#[cfg(test)]
mod tests {
    use freminal_buffer::row::{LineWidth, Row};
    use freminal_common::buffer_states::modes::{
        decawm::Decawm, declrmm::Declrmm, decom::Decom, irm::Irm,
    };

    use super::super::{
        driver::Session,
        ops::{EraseLine, Header, Op},
    };
    use super::*;

    fn header() -> Header {
        Header {
            columns: 10,
            rows: 5,
            scrollback_limit: 24,
            snapshot_spacing: 1,
        }
    }

    fn session(ops: &[Op]) -> Session {
        let mut session = Session::new(header());
        assert_eq!(session.run(ops, 1), Ok(()));
        session
    }

    fn text(length: usize) -> Op {
        Op::Text("a".repeat(length))
    }

    fn at(x: usize, y: usize) -> Op {
        Op::CursorPosition { x, y }
    }

    fn erase(pair: usize, side: WrapSide, column: WrapColumn) -> Op {
        making(pair, side, column, 0, WrapText::Narrow)
    }

    fn making(
        pair: usize,
        side: WrapSide,
        column: WrapColumn,
        start_row: usize,
        text: WrapText,
    ) -> Op {
        Op::EraseWrappedLine {
            pair,
            side,
            column,
            start_row,
            text,
        }
    }

    #[test]
    fn a_made_wrap_from_a_double_width_row_stays_on_two_rows() {
        for text in [WrapText::Narrow, WrapText::Wide] {
            let setup = [at(0, 1), Op::LineWidth(LineWidth::DoubleWidth)];
            let mut session = session(&setup);
            let op = making(0, WrapSide::Wrapped, WrapColumn::First, 1, text);
            assert_eq!(session.run(&[op], 1), Ok(()), "{text:?}");
            let rows = session.buffer().rows();
            // The erase from column 0 ended the wrap; the text stays below.
            assert!(rows[2].stored_cell_count() > 0, "{text:?}: it wrapped");
            assert_eq!(rows.get(3).map_or(0, Row::stored_cell_count), 0, "{text:?}");
        }
    }

    /// Where the cursor is after `op` runs, under every oracle, on the state
    /// `ops` leave.
    fn cursor_after(ops: &[Op], op: Op) -> (usize, usize) {
        let mut session = session(ops);
        assert_eq!(session.run(&[op], 1), Ok(()));
        let pos = session.buffer().cursor().pos;
        (pos.x, pos.y)
    }

    /// Row 0 wraps onto row 1, which holds `abc`; row 2 wraps onto row 3,
    /// which holds two characters.
    fn two_wrapped_lines() -> Vec<Op> {
        vec![text(13), at(0, 2), text(12), at(5, 4)]
    }

    #[test]
    fn each_column_lands_where_the_table_says_on_either_side() {
        // (column, on the full row that wrapped, on its continuation `aaa`)
        let expected = [
            (WrapColumn::First, 0, 0),
            (WrapColumn::Second, 1, 1),
            (WrapColumn::LastWritten, 9, 2),
            (WrapColumn::BeforeLastWritten, 8, 1),
            (WrapColumn::PastLastWritten, 9, 3),
            (WrapColumn::RowEnd, 9, 9),
        ];
        for (column, wrapped, continuation) in expected {
            let ops = two_wrapped_lines();
            assert_eq!(
                cursor_after(&ops, erase(0, WrapSide::Wrapped, column)),
                (wrapped, 0),
                "{column:?}"
            );
            assert_eq!(
                cursor_after(&ops, erase(0, WrapSide::Continuation, column)),
                (continuation, 1),
                "{column:?}"
            );
        }
    }

    #[test]
    fn the_pair_byte_picks_among_the_wraps_and_wraps_past_the_last() {
        let ops = two_wrapped_lines();
        for (pair, row) in [(0, 0), (1, 2), (2, 0), (255, 2)] {
            assert_eq!(
                cursor_after(&ops, erase(pair, WrapSide::Wrapped, WrapColumn::Second)),
                (1, row),
                "pair {pair}"
            );
        }
    }

    /// The text of every row of the screen, trailing blanks kept.
    fn screen(session: &Session) -> Vec<String> {
        let buffer = session.buffer();
        buffer.rows()[screen_top(buffer)..]
            .iter()
            .map(|row| {
                row.cells()
                    .iter()
                    .filter(|cell| !cell.is_continuation())
                    .map(|cell| cell.into_utf8(buffer.clusters()))
                    .collect()
            })
            .collect()
    }

    /// Run `op` on the state `ops` leave, under every oracle.
    fn after(ops: &[Op], op: Op) -> Session {
        let mut session = session(ops);
        assert_eq!(session.run(&[op], 1), Ok(()));
        session
    }

    #[test]
    fn a_made_wrap_is_erased_on_either_side_at_each_column() {
        // Made from row 1 of a 10-column screen: 10 letters and 3 more.
        // (column, on the row that wrapped, on its continuation)
        let expected = [
            (WrapColumn::First, 0, 0),
            (WrapColumn::Second, 1, 1),
            (WrapColumn::LastWritten, 9, 2),
            (WrapColumn::BeforeLastWritten, 8, 1),
            (WrapColumn::PastLastWritten, 9, 3),
            (WrapColumn::RowEnd, 9, 9),
        ];
        for (column, wrapped, continuation) in expected {
            for (side, x, y) in [
                (WrapSide::Wrapped, wrapped, 1),
                (WrapSide::Continuation, continuation, 2),
            ] {
                let session = after(&[], making(0, side, column, 1, WrapText::Narrow));
                let pos = session.buffer().cursor().pos;
                assert_eq!((pos.x, pos.y), (x, y), "{side:?} {column:?}");
                // The oracle counts an EL 0 on the row that wraps; one on
                // the continuation is on a row nothing continues.
                let checks = session.wrap_checks();
                assert_eq!(
                    checks.el_0_from_column_0 + checks.el_0_past_column_0,
                    usize::from(side == WrapSide::Wrapped),
                    "{side:?} {column:?}"
                );
                // Only an EL 0 from column 0 of the row that wrapped ends
                // the wrap that was made.
                let ended = side == WrapSide::Wrapped && column == WrapColumn::First;
                let join = if ended {
                    RowJoin::NewLogicalLine
                } else {
                    RowJoin::ContinueLogicalLine
                };
                assert_eq!(
                    session.buffer().rows()[2].join,
                    join,
                    "{side:?} {column:?}: the wrap was made"
                );
            }
        }
    }

    #[test]
    fn a_wide_wrap_leaves_the_last_column_unused() {
        let op = making(0, WrapSide::Wrapped, WrapColumn::RowEnd, 0, WrapText::Wide);
        let session = after(&[], op);
        assert_eq!(screen(&session)[..2], ["abcdefghi", "\u{4e2d}a"]);
        assert_eq!(session.buffer().cursor().pos.x, 9, "the unused column");
        assert_eq!(session.wrap_checks().el_0_past_column_0, 1);
    }

    #[test]
    fn with_autowrap_off_it_writes_and_erases_where_the_cursor_is_left() {
        let ops = [Op::Autowrap(Decawm::NoAutoWrap)];
        let op = making(0, WrapSide::Wrapped, WrapColumn::First, 2, WrapText::Narrow);
        let session = after(&ops, op);
        let checks = session.wrap_checks();
        assert_eq!(checks.el_0_from_column_0 + checks.el_0_past_column_0, 0);
        assert_eq!(session.buffer().cursor().pos.y, 2);
        assert!(wraps_on_screen(session.buffer()).next().is_none());
    }

    #[test]
    fn a_wrap_is_made_inside_margins() {
        let margins = [
            Op::LeftRightMarginMode(Declrmm::Enabled),
            Op::LeftRightMargins { left: 3, right: 8 },
        ];
        let op = making(
            0,
            WrapSide::Continuation,
            WrapColumn::RowEnd,
            0,
            WrapText::Narrow,
        );
        // Outside origin mode the write starts in column 0, left of the
        // margin, wraps at the right one and goes on from the left one.
        let session = after(&margins, op.clone());
        assert_eq!(screen(&session)[..2], ["abcdefgh", "  ijk"]);
        assert_eq!(session.buffer().cursor().pos.x, 9);

        let mut origin = margins.to_vec();
        origin.push(Op::OriginMode(Decom::OriginMode));
        let session = after(&origin, op);
        assert_eq!(screen(&session)[..2], ["  abcdef", "  ghi"]);
        assert_eq!(session.buffer().cursor().pos.x, 7);
    }

    #[test]
    fn a_wrap_is_made_in_insert_mode() {
        let ops = [at(0, 0), text(4), Op::InsertMode(Irm::Insert)];
        let op = making(
            0,
            WrapSide::Wrapped,
            WrapColumn::Second,
            0,
            WrapText::Narrow,
        );
        let session = after(&ops, op);
        assert_eq!(session.wrap_checks().el_0_past_column_0, 1);
        assert_eq!(screen(&session)[0], "a");
    }

    #[test]
    fn a_wrap_on_screen_is_used_and_nothing_is_written() {
        let ops = two_wrapped_lines();
        let before = screen(&session(&ops));
        let op = making(0, WrapSide::Wrapped, WrapColumn::RowEnd, 4, WrapText::Wide);
        let mut expected = before;
        expected[0].pop();
        assert_eq!(screen(&after(&ops, op)), expected);
    }

    #[test]
    fn a_grid_too_small_to_hold_a_wrap_takes_a_plain_el_0() {
        for (columns, rows) in [(1, 5), (10, 1), (1, 1)] {
            let mut session = Session::new(Header {
                columns,
                rows,
                ..header()
            });
            let op = making(0, WrapSide::Wrapped, WrapColumn::First, 0, WrapText::Wide);
            assert_eq!(session.run(&[op], 1), Ok(()), "{columns}x{rows}");
        }
    }

    #[test]
    fn a_wrap_whose_first_row_left_the_screen_is_not_one_on_it() {
        let ops = [text(13), at(0, 4), Op::LineFeed];
        let mut session = session(&ops);
        assert_eq!(wraps_on_screen(session.buffer()).count(), 0, "setup");
        let op = erase(0, WrapSide::Continuation, WrapColumn::First);
        assert_eq!(session.run(&[op], 1), Ok(()));
        assert_eq!(wraps_on_screen(session.buffer()).count(), 1, "one was made");
    }

    #[test]
    fn it_is_held_to_the_el_0_rule_as_an_el_0_is() {
        for (column, from_column_0, past_column_0) in
            [(WrapColumn::First, 1, 0), (WrapColumn::Second, 0, 1)]
        {
            let mut session = session(&two_wrapped_lines());
            let op = erase(0, WrapSide::Wrapped, column);
            assert_eq!(session.run(&[op], 1), Ok(()));
            let checks = session.wrap_checks();
            assert_eq!(checks.el_0_from_column_0, from_column_0, "{column:?}");
            assert_eq!(checks.el_0_past_column_0, past_column_0, "{column:?}");
        }
    }

    #[test]
    fn applying_it_leaves_what_the_two_operations_leave() {
        let mut composite = session(&two_wrapped_lines());
        composite.apply(&erase(1, WrapSide::Wrapped, WrapColumn::Second));
        let mut spelled = session(&two_wrapped_lines());
        spelled.apply(&at(1, 2));
        spelled.apply(&Op::EraseLine(EraseLine::ToEnd));
        let rows = |session: &Session| format!("{:?}", session.buffer().rows());
        assert_eq!(rows(&composite), rows(&spelled));
        assert_eq!(
            composite.buffer().cursor().pos,
            spelled.buffer().cursor().pos
        );
    }

    #[test]
    fn origin_mode_and_margins_are_allowed_for_in_the_position() {
        let mut ops = vec![at(0, 1), text(13)];
        ops.extend([
            Op::ScrollRegion { top: 2, bottom: 4 },
            Op::LeftRightMarginMode(Declrmm::Enabled),
            Op::LeftRightMargins { left: 3, right: 8 },
            Op::OriginMode(Decom::OriginMode),
        ]);
        // Setting the margin mode resets line sizes and keeps the wrap.
        let second = erase(0, WrapSide::Continuation, WrapColumn::Second);
        assert_eq!(
            cursor_after(&ops, erase(0, WrapSide::Wrapped, WrapColumn::RowEnd)),
            (7, 1),
            "a column past the right margin is clamped onto it"
        );
        assert_eq!(
            cursor_after(&ops, second),
            (2, 2),
            "a column left of the margin is clamped onto it"
        );
    }
}
