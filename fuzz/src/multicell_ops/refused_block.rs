// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The refused-block oracle: a tall block that draws nothing leaves the
//! screen as it found it.
//!
//! A block the buffer discards (taller than its region, or across a DECDWL or
//! DECDHL row) must be discarded before anything moves: no wrap taken, no
//! scroll, no row pushed, no cursor motion. A refusal found only after the
//! wrap has run leaves the cursor on a row it never wrote to.
//!
//! A block whose text the cluster table has no room for is not refused: it is
//! drawn with U+FFFD as its text and its size and place unchanged, so it
//! leaves lower-row cells on the screen and the rule counts it as drawn. Only
//! a block discarded for its geometry, or for text that could never be a
//! block's, draws nothing. The room fallback itself is covered by a unit test
//! below, not by the fuzz target, which cannot hold 256 KiB of live block text
//! on a screen this small.
//!
//! # What the rule covers
//!
//! The rule is checked only where it is sound, and says nothing elsewhere:
//!
//! - **Tall blocks only.** A block one row tall can be discarded for being too
//!   wide, and a discard of that kind may consume a pending wrap or take one
//!   (the buffer documents it, as xterm's `dotext` does). The sizing's scale
//!   is the block's height, so a scale of 1 is skipped.
//! - **No tall block on the screen beforehand.** A block that meets the lower
//!   row of an existing block first moves the cursor past it, and may then be
//!   discarded: that motion is legitimate, and moving past a block and being
//!   discarded at the first fit cannot be told apart from outside. With no
//!   lower-row cell on the screen there is nothing to move past.
//! - **Nothing drawn.** After the operation the screen holds no lower-row cell
//!   either. Every tall block drawn leaves lower-row cells on the screen it is
//!   drawn on, so none means the operation placed nothing.
//!
//! What is compared is everything a refused block must leave alone: every
//! retained row's cells, line width and origin and join, the number of
//! retained rows and the number of the first one (a push, a scroll into
//! history or an eviction moves one of them), the cursor position and the
//! pending-wrap state. Reads use the buffer's public accessors only and
//! decompress nothing: a row packed into a compressed block is not read and
//! stands for "packed".
//!
//! The one change the buffer makes to a refused block's screen on purpose is
//! the first write into row 0 turning it from scroll fill into a real logical
//! line, which happens before a block is considered; the captured state has
//! that applied.

use freminal_buffer::{
    buffer::{Buffer, WrapState},
    cell::Cell,
    row::{LineWidth, Row, RowJoin, RowOrigin},
};
use freminal_common::buffer_states::{row_number::RowNumber, text_sizing::TextSizing};

use super::oracles::OracleFailure;

/// What a refused block changed, first in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefusedBlockChange {
    /// The number of retained rows, or the number of the first one, differs:
    /// a row was pushed, scrolled into history or evicted.
    RowCount,
    /// A retained row's cells, line width, origin or join differ.
    Row { index: usize },
    /// The cursor is on another cell.
    Cursor,
    /// The cursor's pending-wrap state differs.
    PendingWrap,
}

/// Whether a block operation that the rule applied to placed anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Examined {
    /// The operation drew no block: the state was compared and is unchanged.
    NothingDrawn,
    /// The operation drew a block, so the state moves legitimately.
    Drawn,
}

/// What a retained row holds, as far as a refused block must leave alone;
/// `None` for a row packed into a compressed block, which is not read.
type RowState = Option<(Vec<Cell>, LineWidth, RowOrigin, RowJoin)>;

/// The state a refused block must leave alone.
#[derive(Debug, Clone, PartialEq)]
struct ScreenState {
    rows: Vec<RowState>,
    first_row: RowNumber,
    cursor: (usize, usize),
    wrap: WrapState,
}

fn row_state(row: &Row) -> RowState {
    (!row.is_evicted()).then(|| (row.cells().to_vec(), row.line_width, row.origin, row.join))
}

impl ScreenState {
    fn read(buffer: &Buffer) -> Self {
        let cursor = buffer.cursor().pos;
        let mut rows: Vec<RowState> = buffer.rows().iter().map(row_state).collect();
        if cursor.y == 0
            && let Some(Some((_, _, origin, join))) = rows.first_mut()
            && *origin == RowOrigin::ScrollFill
        {
            *origin = RowOrigin::HardBreak;
            *join = RowJoin::NewLogicalLine;
        }
        Self {
            rows,
            first_row: buffer.row_number_at(0),
            cursor: (cursor.x, cursor.y),
            wrap: buffer.wrap_state(),
        }
    }

    /// The first thing that differs from `other`.
    fn first_difference(&self, other: &Self) -> Option<RefusedBlockChange> {
        if self.rows.len() != other.rows.len() || self.first_row != other.first_row {
            return Some(RefusedBlockChange::RowCount);
        }
        if let Some(index) = self.rows.iter().zip(&other.rows).position(|(a, b)| a != b) {
            return Some(RefusedBlockChange::Row { index });
        }
        if self.cursor != other.cursor {
            return Some(RefusedBlockChange::Cursor);
        }
        (self.wrap != other.wrap).then_some(RefusedBlockChange::PendingWrap)
    }
}

/// Whether the screen the buffer shows holds a cell below the top row of a
/// block, among the rows that are not packed into a compressed block (reading
/// those would decompress them).
fn screen_holds_lower_block_row(buffer: &Buffer) -> bool {
    buffer
        .visible_rows(0)
        .iter()
        .filter(|row| !row.is_evicted())
        .flat_map(|row| row.cells().iter())
        .any(|cell| cell.multicell().is_some_and(|geometry| geometry.dy() > 0))
}

/// A block operation's state before it ran, kept while the rule can be
/// checked on it.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockAttempt {
    before: ScreenState,
}

impl BlockAttempt {
    /// The state before a block of `sizing` is drawn, or `None` when the rule
    /// does not apply to it (see the module documentation).
    #[must_use]
    pub fn capture(buffer: &Buffer, sizing: TextSizing) -> Option<Self> {
        if sizing.scale.get() <= 1 || screen_holds_lower_block_row(buffer) {
            return None;
        }
        Some(Self {
            before: ScreenState::read(buffer),
        })
    }

    /// Compare the buffer with the captured state when the operation drew no
    /// block.
    ///
    /// # Errors
    /// Returns what changed when nothing was drawn and the state differs.
    pub fn check(&self, buffer: &Buffer) -> Result<Examined, OracleFailure> {
        if screen_holds_lower_block_row(buffer) {
            return Ok(Examined::Drawn);
        }
        self.before
            .first_difference(&ScreenState::read(buffer))
            .map_or(Ok(Examined::NothingDrawn), |what| {
                Err(OracleFailure::RefusedBlockChangedScreen { what })
            })
    }
}

#[cfg(test)]
mod tests {
    use freminal_buffer::buffer::MulticellBlock;
    use freminal_common::buffer_states::{
        cell_width::WidthSource, modes::irm::Irm, tchar::TChar, text_sizing::TextScale,
    };

    use super::*;
    use crate::multicell_ops::{
        driver::Session,
        ops::{Header, Op},
    };

    fn tall() -> TextSizing {
        TextSizing {
            scale: TextScale::clamped(2),
            ..TextSizing::default()
        }
    }

    /// A 10 by 4 buffer with a character on every row, the cursor mid-screen.
    fn buffer() -> Buffer {
        let mut buffer = Buffer::new(10, 4);
        for row in 0..4 {
            buffer.set_cursor_pos(Some(0), Some(row));
            buffer.insert_text(&[TChar::Ascii(b'm')]);
        }
        buffer.set_cursor_pos(Some(3), Some(1));
        buffer
    }

    fn attempt(buffer: &Buffer) -> BlockAttempt {
        BlockAttempt::capture(buffer, tall()).expect("the rule applies to an empty screen")
    }

    #[test]
    fn an_unchanged_screen_after_nothing_was_drawn_passes() {
        let buffer = buffer();
        assert_eq!(attempt(&buffer).check(&buffer), Ok(Examined::NothingDrawn));
    }

    #[test]
    fn a_refused_block_that_moved_the_cursor_fires() {
        let mut buffer = buffer();
        let attempt = attempt(&buffer);
        buffer.set_cursor_pos(Some(0), Some(2));
        assert_eq!(
            attempt.check(&buffer),
            Err(OracleFailure::RefusedBlockChangedScreen {
                what: RefusedBlockChange::Cursor
            })
        );
    }

    #[test]
    fn a_refused_block_that_changed_a_row_fires() {
        let mut buffer = buffer();
        let attempt = attempt(&buffer);
        buffer.insert_text(&[TChar::Ascii(b'z')]);
        buffer.set_cursor_pos(Some(3), Some(1));
        assert_eq!(
            attempt.check(&buffer),
            Err(OracleFailure::RefusedBlockChangedScreen {
                what: RefusedBlockChange::Row { index: 1 }
            })
        );
    }

    #[test]
    fn a_refused_block_that_changed_the_pending_wrap_fires() {
        let buffer = buffer();
        let mut attempt = attempt(&buffer);
        attempt.before.wrap = WrapState::Pending;
        assert_eq!(
            attempt.check(&buffer),
            Err(OracleFailure::RefusedBlockChangedScreen {
                what: RefusedBlockChange::PendingWrap
            })
        );
    }

    #[test]
    fn a_refused_block_that_pushed_or_scrolled_a_row_fires() {
        let buffer = buffer();
        let mut attempt = attempt(&buffer);
        attempt.before.rows.pop();
        assert_eq!(
            attempt.check(&buffer),
            Err(OracleFailure::RefusedBlockChangedScreen {
                what: RefusedBlockChange::RowCount
            })
        );
        let mut attempt = self::attempt(&buffer);
        attempt.before.first_row = attempt.before.first_row.saturating_add(1);
        assert_eq!(
            attempt.check(&buffer),
            Err(OracleFailure::RefusedBlockChangedScreen {
                what: RefusedBlockChange::RowCount
            })
        );
    }

    #[test]
    fn a_block_that_was_drawn_may_move_everything() {
        let mut buffer = buffer();
        let attempt = attempt(&buffer);
        let block = MulticellBlock {
            text: TChar::Ascii(b'b'),
            width: 1,
            source: WidthSource::Natural,
        };
        buffer.insert_multicells(tall(), &[block], Irm::Replace);
        assert_eq!(attempt.check(&buffer), Ok(Examined::Drawn));
    }

    #[test]
    fn a_block_one_row_tall_is_not_held_to_the_rule() {
        assert_eq!(
            BlockAttempt::capture(&buffer(), TextSizing::default()),
            None
        );
    }

    #[test]
    fn row_zero_turning_into_a_real_line_is_not_a_change() {
        // A fresh buffer's first row is scroll fill; the first write into row
        // 0 makes it a logical line even when the block is then refused.
        let mut buffer = Buffer::new(10, 4);
        buffer.set_cursor_pos(Some(0), Some(0));
        let attempt = attempt(&buffer);
        buffer.insert_multicells(tall(), &[], Irm::Replace);
        assert_eq!(attempt.check(&buffer), Ok(Examined::NothingDrawn));
    }

    fn header() -> Header {
        Header {
            columns: 6,
            rows: 4,
            scrollback_limit: 4,
            snapshot_spacing: 1,
        }
    }

    fn block_op() -> Op {
        Op::Block {
            sizing: tall(),
            text: "a".to_owned(),
        }
    }

    /// A block that meets the lower row of another, is moved past it to the
    /// next line, and is discarded there because the row below that is DECDWL: the
    /// cursor legitimately ends on another row, and the rule stays out of it.
    #[test]
    fn a_block_moved_past_another_and_then_discarded_is_not_held_to_the_rule() {
        let setup = [
            Op::CursorPosition { x: 0, y: 3 },
            Op::LineWidth(LineWidth::DoubleWidth),
            Op::CursorPosition { x: 4, y: 0 },
            block_op(),
            Op::CursorPosition { x: 4, y: 1 },
        ];
        let mut session = Session::new(header());
        for op in &setup {
            session.apply(op);
        }
        assert_eq!(
            BlockAttempt::capture(session.buffer(), tall()),
            None,
            "a lower block row on the screen keeps the rule out"
        );
        let cursor = session.buffer().cursor().pos;
        session.apply(&block_op());
        let moved = session.buffer().cursor().pos;
        assert_ne!(
            (moved.x, moved.y),
            (cursor.x, cursor.y),
            "the block was moved past the other one before it was discarded"
        );
        assert_eq!(session.run(&[block_op()], 1), Ok(()));
    }

    #[test]
    fn a_tall_block_the_table_has_no_room_for_is_drawn_whole_with_a_replacement_character() {
        use freminal_common::buffer_states::{
            cluster_table::{MAX_MULTICELL_TABLE_BYTES, MAX_MULTICELL_TEXT_BYTES},
            text_sizing::ExplicitWidth,
        };

        let mut session = Session::new(Header {
            columns: 12,
            rows: 70,
            scrollback_limit: 4,
            snapshot_spacing: 1,
        });
        let wide = |scale| TextSizing {
            scale: TextScale::clamped(scale),
            width: ExplicitWidth::clamped(2),
            ..TextSizing::default()
        };
        let text = |n: usize| {
            let mut text = format!("{n:08}");
            text.push_str(&"y".repeat(MAX_MULTICELL_TEXT_BYTES - text.len()));
            text
        };
        // Live one-row blocks hold the whole budget.
        let mut ops = Vec::new();
        for n in 0..MAX_MULTICELL_TABLE_BYTES / MAX_MULTICELL_TEXT_BYTES {
            ops.push(Op::CursorPosition { x: 0, y: 6 + n });
            ops.push(Op::Block {
                sizing: wide(1),
                text: text(n),
            });
        }
        ops.push(Op::CursorPosition { x: 0, y: 0 });
        ops.push(Op::Block {
            sizing: wide(2),
            text: text(900_000),
        });
        // Every oracle runs after each operation, the refused-block rule among
        // them: the block was drawn, so the rule does not hold it to "nothing
        // changed".
        assert_eq!(session.run(&ops, 1), Ok(()));

        let buffer = session.buffer();
        let rows = buffer.visible_rows(0);
        for (y, row) in rows.iter().take(2).enumerate() {
            let cells = row.cells();
            assert_eq!(cells.len(), 4, "row {y} of a 4-column block");
            assert!(cells.iter().all(|cell| cell.multicell().is_some()));
        }
        let head = rows[0].cells()[0].tchar();
        assert_eq!(head.as_bytes_with(buffer.clusters()), "\u{FFFD}".as_bytes());
    }

    #[test]
    fn a_block_refused_beside_a_double_width_row_passes_through_the_session() {
        let mut session = Session::new(header());
        let ops = [
            Op::CursorPosition { x: 0, y: 1 },
            Op::LineWidth(LineWidth::DoubleWidth),
            Op::CursorPosition { x: 1, y: 0 },
            block_op(),
        ];
        assert_eq!(session.run(&ops, 1), Ok(()));
        assert!(session.refused_blocks_examined() >= 1);
    }
}
