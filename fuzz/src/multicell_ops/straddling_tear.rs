// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The oracle for blocks that reach into the scrollback across an erase.
//!
//! A text sizing block more than one row tall can have its top-left cell in
//! the scrollback while its lower rows are on the screen. Anything that erases
//! or takes apart such a block must erase it on every row it covers, the
//! scrollback rows included, and never leave those rows behind as a stub. That
//! holds for every control that can reach a block:
//!
//! - line moves: a scroll, a reverse index, an insert or delete of lines, an
//!   unscroll, and the line save of a region;
//! - edits of cells: insert, delete and erase of characters, EL, ED 0 to 2;
//! - a change of line size (DECDWL, DECDHL), which a block scaled above one
//!   cannot be drawn on;
//! - text, and blocks drawn over a block (in either insert mode), which take
//!   apart whatever they land on, and the columns that insert mode opens;
//! - the restore of saved screen rows;
//! - ED 3, which drops the scrollback: a block that reaches from it onto the
//!   screen is erased whole first.
//!
//! A control that does not reach the block leaves it whole, and a full screen
//! line feed carries it into the scrollback intact.
//!
//! So a block whose top-left cell was in the scrollback, and was whole,
//! before such an operation is, afterwards, either still whole at the row the
//! operation's translation sends its top row to (a cell edit records none, so
//! rows keep their numbers), or gone: no lower-row cell of it is left in any
//! retained row.
//!
//! A block whose top-left row has left the retained rows is judged by how it
//! left ([`TopRowLoss`]): eviction at the scrollback limit may leave the lower
//! rows behind, ED 3 may not. ED 22 is not checked: it moves whole rows into
//! the scrollback instead of erasing cells.
//!
//! A block whose top-left row was already evicted before the operation is not
//! followed, even if it still reaches from the scrollback onto the screen: only
//! a block that was whole is held to the rule.
//!
//! A block is followed by what it is (size, sizing, text, left column), as
//! the structure oracle follows a remnant, because rows have no identity the
//! oracle can read. A block that shares those four with another block or
//! fragment of one is not followed: the two cannot be told apart.
//!
//! A row packed into a compressed block is never read, since reading it would
//! decompress it and so disturb the storage the target is fuzzing. A block is
//! therefore captured only while every row it covers is readable, and one
//! captured before compaction and compression packed it is carried across them
//! (they change no row's content). After a move, a block whose top row is
//! still packed is checked from the rows below it: if it is read and none of
//! them holds the block, the move erased the block there and left the packed
//! top row behind.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

use freminal_buffer::{
    buffer::{Buffer, MappedCell, ReflowRemap},
    cell::Cell,
    row::Row,
};
use freminal_common::buffer_states::{row_number::RowNumber, text_sizing::MulticellGeometry};

use super::oracles::{BlockSignature, OracleFailure, check_block_rows};

/// How an operation may have taken a followed block's top-left row out of the
/// retained rows, which decides whether lower rows of the block may stay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TopRowLoss {
    /// The scrollback limit pushed the row out. The rows below it stay.
    Evicted,
    /// The operation erased the scrollback (ED 3), so the block goes on every
    /// row it covers.
    Erased,
}

/// A whole block whose top-left cell was in the scrollback.
struct FollowedBlock {
    /// The number of the row holding the block's top-left cell.
    origin: RowNumber,
    /// The block's geometry at its top-left cell.
    geometry: MulticellGeometry,
    /// What the block is.
    signature: BlockSignature,
    /// The numbers of the rows the capture could not read because they were
    /// packed. The block was judged unique among the rows it could read, so
    /// a block with its signature may hide in these, and a later move that
    /// decompresses them must not have it mistaken for a stub of this one.
    /// It is the set of the capture that judged this block: a block carried
    /// across compaction keeps its own, since rows packed after it was judged
    /// were read then.
    unread: Arc<HashSet<RowNumber>>,
}

impl FollowedBlock {
    /// Whether, of the rows `covered` that the block spans, at least one below
    /// the top is read and none of those read holds a cell of the block.
    fn lower_rows_gone(&self, covered: &[Row]) -> bool {
        let column = self.signature.column;
        let mut read_any = false;
        for (dy, row) in covered.iter().enumerate().skip(1) {
            if row.is_evicted() {
                continue;
            }
            read_any = true;
            let holds = u8::try_from(dy)
                .ok()
                .and_then(|dy| self.geometry.with_offset(0, dy))
                .is_some_and(|expected| {
                    row.cells()
                        .get(column)
                        .is_some_and(|cell| cell.multicell() == Some(expected))
                });
            if holds {
                return false;
            }
        }
        read_any
    }
}

/// The blocks to hold to the rule across one line move, captured before it.
pub struct StraddlingBlocks {
    followed: Vec<FollowedBlock>,
}

/// Whether the cell at `col` of row `index` continues a block fragment that
/// the row above holds, so it is not the start of a piece of its own.
fn continues_above(rows: &[Row], index: usize, col: usize, geometry: MulticellGeometry) -> bool {
    let Some(above_dy) = geometry.dy().checked_sub(1) else {
        return false;
    };
    let Some(above) = index
        .checked_sub(1)
        .and_then(|above| rows.get(above))
        .filter(|row| !row.is_evicted())
    else {
        return false;
    };
    above
        .cells()
        .get(col)
        .is_some_and(|cell| cell.multicell() == geometry.with_offset(0, above_dy))
}

/// How many separate pieces of each block signature the rows hold: a whole
/// block is one, and so is each run of rows of a block that lost the rows
/// above or below it. A row packed into a compressed block is not read.
fn pieces_by_signature(rows: &[Row]) -> HashMap<BlockSignature, usize> {
    let mut pieces = HashMap::new();
    for (index, row) in rows.iter().enumerate() {
        if row.is_evicted() {
            continue;
        }
        let cells = row.cells();
        for (col, cell) in cells.iter().enumerate() {
            let Some(geometry) = cell.multicell() else {
                continue;
            };
            if geometry.rows() < 2 || geometry.dx() != 0 {
                continue;
            }
            let Some(signature) = BlockSignature::of_cell(cells, col) else {
                continue;
            };
            if !continues_above(rows, index, col, geometry) {
                *pieces.entry(signature).or_insert(0) += 1;
            }
        }
    }
    pieces
}

/// Whether the block with its top-left cell at (`index`, `col`) is whole and
/// every row it covers is readable.
fn is_readable_whole(
    rows: &[Row],
    index: usize,
    col: usize,
    geometry: MulticellGeometry,
    signature: BlockSignature,
) -> bool {
    let Some(covered) = rows.get(index..index + geometry.rows()) else {
        return false;
    };
    !covered.iter().any(Row::is_evicted)
        && check_block_rows((index, col), geometry, Some(signature.text), rows).is_ok()
}

impl StraddlingBlocks {
    /// The whole blocks more than one row tall whose top-left cell is in the
    /// scrollback, and that nothing else in the retained rows can be mistaken
    /// for.
    #[must_use]
    pub fn capture(buffer: &Buffer) -> Self {
        let rows = buffer.rows();
        let screen_start = rows.len().saturating_sub(buffer.terminal_height());
        let pieces = pieces_by_signature(rows);
        let unread: Arc<HashSet<RowNumber>> = Arc::new(
            rows.iter()
                .enumerate()
                .filter(|(_, row)| row.is_evicted())
                .map(|(index, _)| buffer.row_number_at(index))
                .collect(),
        );
        let mut followed = Vec::new();
        for (index, row) in rows.iter().enumerate().take(screen_start) {
            if row.is_evicted() {
                continue;
            }
            let cells = row.cells();
            for (col, cell) in cells.iter().enumerate() {
                let Some(geometry) = cell.multicell() else {
                    continue;
                };
                if geometry.rows() < 2 || geometry.dx() != 0 || geometry.dy() != 0 {
                    continue;
                }
                let Some(signature) = BlockSignature::of_cell(cells, col) else {
                    continue;
                };
                if pieces.get(&signature) == Some(&1)
                    && is_readable_whole(rows, index, col, geometry, signature)
                {
                    followed.push(FollowedBlock {
                        origin: buffer.row_number_at(index),
                        geometry,
                        signature,
                        unread: Arc::clone(&unread),
                    });
                }
            }
        }
        Self { followed }
    }

    /// Also follow the blocks `earlier` followed that this capture could not
    /// read, because rows packed since have hidden them. Only sound while
    /// nothing but compaction and compression happened in between, which
    /// change no row's content and move none. A block is identified by its
    /// top-left cell, its row and its column: two blocks can share a row.
    pub fn absorb(&mut self, earlier: Self) {
        for block in earlier.followed {
            if !self.followed.iter().any(|kept| {
                kept.origin == block.origin && kept.signature.column == block.signature.column
            }) {
                self.followed.push(block);
            }
        }
    }

    /// How many blocks the rule is held for.
    #[must_use]
    pub const fn followed(&self) -> usize {
        self.followed.len()
    }

    /// After the line move: each followed block is whole at the row its top
    /// row was translated to, or no lower-row cell of it is left anywhere.
    ///
    /// `remap` is what the move recorded, `None` when it recorded none and
    /// rows kept their numbers. A block whose top row the translation removes,
    /// or a row of which is packed after the move, is not checked. One whose
    /// top row has left the retained rows is not checked either when `loss`
    /// is [`TopRowLoss::Evicted`]; when it is [`TopRowLoss::Erased`] no stub
    /// of it may be left.
    ///
    /// # Errors
    /// Returns the first block the move left torn.
    pub fn check(
        &self,
        remap: Option<&ReflowRemap>,
        buffer: &Buffer,
        loss: TopRowLoss,
    ) -> Result<(), OracleFailure> {
        let rows = buffer.rows();
        let first = buffer.row_number_at(0);
        for block in &self.followed {
            let number = match remap {
                Some(remap) => match remap.follow_cell(block.origin, block.signature.column) {
                    MappedCell::At(number, _) => number,
                    MappedCell::Gone => continue,
                },
                None => block.origin,
            };
            let old_origin_number = block.origin.get();
            if number < first {
                if loss == TopRowLoss::Erased && Self::remnant_left(buffer, block, remap) {
                    return Err(OracleFailure::TornBlockRemnant { old_origin_number });
                }
                continue;
            }
            let Some(index) = buffer.row_index_of(number) else {
                continue;
            };
            let Some(covered) = rows.get(index..index + block.geometry.rows()) else {
                continue;
            };
            if covered.iter().any(Row::is_evicted) {
                // A packed row is not read. A packed top row with the rows
                // below it read and none of them holding the block is the
                // stub of a block the move erased on the screen only.
                if rows[index].is_evicted() && block.lower_rows_gone(covered) {
                    return Err(OracleFailure::TornBlockRemnant { old_origin_number });
                }
                continue;
            }
            let column = block.signature.column;
            let holds_origin = rows[index].cells().get(column).is_some_and(|cell| {
                cell.multicell() == Some(block.geometry) && *cell.tchar() == block.signature.text
            });
            if holds_origin {
                check_block_rows(
                    (index, column),
                    block.geometry,
                    Some(block.signature.text),
                    rows,
                )
                .map_err(|_| OracleFailure::TrackedBlockNotWhole { old_origin_number })?;
            } else if Self::remnant_left(buffer, block, remap) {
                return Err(OracleFailure::TornBlockRemnant { old_origin_number });
            }
        }
        Ok(())
    }

    /// Whether any retained row still holds a lower-row cell of `block` that
    /// is part of a stub, leaving out the rows that were packed when the block
    /// was judged unique (their numbers followed through `remap`).
    ///
    /// A cell of a block that is whole from its own top-left cell, which the
    /// retained rows hold and can read, is never a stub: an operation can draw
    /// or restore a new block with the same size, text and column as the one
    /// followed. A stub's top-left cell is gone or elsewhere, so the check from
    /// the row the cell's offset names fails for it.
    fn remnant_left(buffer: &Buffer, block: &FollowedBlock, remap: Option<&ReflowRemap>) -> bool {
        let unread: HashSet<RowNumber> = block
            .unread
            .iter()
            .filter_map(|number| {
                remap.map_or(Some(*number), |remap| match remap.follow_cell(*number, 0) {
                    MappedCell::At(number, _) => Some(number),
                    MappedCell::Gone => None,
                })
            })
            .collect();
        let rows = buffer.rows();
        rows.iter()
            .enumerate()
            .filter(|(index, row)| {
                !row.is_evicted() && !unread.contains(&buffer.row_number_at(*index))
            })
            .any(|(index, row)| {
                let cells = row.cells();
                (0..cells.len()).any(|col| is_stub_cell(rows, (index, col), block.signature))
            })
    }
}

/// Whether the cell at (`index`, `col`) is a lower-row cell of a block with
/// `signature` that is not whole from its own top-left cell.
fn is_stub_cell(rows: &[Row], (index, col): (usize, usize), signature: BlockSignature) -> bool {
    let cells = rows[index].cells();
    let Some(geometry) = cells
        .get(col)
        .and_then(Cell::multicell)
        .filter(|geometry| geometry.dy() > 0)
    else {
        return false;
    };
    if BlockSignature::of_cell(cells, col) != Some(signature) {
        return false;
    }
    let whole_from_its_top = geometry
        .with_offset(0, 0)
        .zip(index.checked_sub(usize::from(geometry.dy())))
        .is_some_and(|(origin, top)| {
            is_readable_whole(rows, top, signature.column, origin, signature)
        });
    !whole_from_its_top
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};

    use super::super::{
        driver::Session,
        ops::{EraseDisplay, Header, Op},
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

    fn block(rows: u32) -> Op {
        Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(rows),
                ..TextSizing::default()
            },
            text: "a".to_owned(),
        }
    }

    /// A block `rows` tall drawn at the bottom of the screen and scrolled up
    /// by line feeds until its top row is in the scrollback and its last row
    /// is on the screen.
    fn straddling(rows: u32) -> Session {
        straddling_in(header(), rows)
    }

    /// [`straddling`] on a buffer made from `header`.
    fn straddling_in(header: Header, rows: u32) -> Session {
        let mut session = Session::new(header);
        session.apply(&Op::CursorPosition { x: 0, y: 3 });
        session.apply(&block(rows));
        for _ in 0..8 {
            if StraddlingBlocks::capture(session.buffer()).followed() == 1 {
                return session;
            }
            session.apply(&Op::LineFeed);
        }
        panic!("setup: the block never straddled the top of the window");
    }

    /// The failure `check` reports for `op` applied to a straddling block,
    /// with the rows keeping their numbers.
    fn check_after(session: &mut Session, op: &Op) -> Result<(), OracleFailure> {
        let before = StraddlingBlocks::capture(session.buffer());
        assert_eq!(before.followed(), 1, "setup: the block is followed");
        session.apply(op);
        before.check(None, session.buffer(), TopRowLoss::Evicted)
    }

    /// A block the way the capture follows it, but with its top row taken to
    /// be the one at buffer index `origin`: the block whose top-left cell is
    /// the first cell of row `block_row`.
    fn following_block_as_if_at(
        buffer: &Buffer,
        block_row: usize,
        origin: usize,
    ) -> StraddlingBlocks {
        let cells = buffer.rows()[block_row].cells();
        let geometry = cells[0].multicell().expect("a block's top-left cell");
        let signature = BlockSignature::of_cell(cells, 0).expect("a block's signature");
        StraddlingBlocks {
            followed: vec![FollowedBlock {
                origin: buffer.row_number_at(origin),
                geometry,
                signature,
                unread: Arc::default(),
            }],
        }
    }

    /// A block followed from one of its lower-row cells at (`row`, `col`), as
    /// if that cell were its top-left one: the record the oracle would hold
    /// for a block whose top-left cell is still where `row` is but whose rows
    /// below it are not the block's.
    fn following_lower_row_cell_as_origin(
        buffer: &Buffer,
        row: usize,
        col: usize,
    ) -> StraddlingBlocks {
        let cells = buffer.rows()[row].cells();
        let geometry = cells[col].multicell().expect("a block cell");
        assert!(geometry.dy() > 0, "setup: a lower-row cell");
        let signature = BlockSignature::of_cell(cells, col).expect("a block's signature");
        StraddlingBlocks {
            followed: vec![FollowedBlock {
                origin: buffer.row_number_at(row),
                geometry,
                signature,
                unread: Arc::default(),
            }],
        }
    }

    /// The buffer index of the first screen row.
    fn screen_start(session: &Session) -> usize {
        let buffer = session.buffer();
        buffer.rows().len().saturating_sub(buffer.terminal_height())
    }

    /// A block `rows` tall at column `col`, straddling the window top with
    /// the same row numbers as [`straddling`] (which draws it at column 0),
    /// and its scrollback packed.
    fn packed_straddling_at(col: usize, rows: u32) -> Session {
        let mut session = Session::new(header());
        session.apply(&Op::CursorPosition { x: col, y: 3 });
        session.apply(&block(rows));
        for _ in 0..8 {
            if StraddlingBlocks::capture(session.buffer()).followed() == 1 {
                break;
            }
            session.apply(&Op::LineFeed);
        }
        session.apply(&Op::CompactIdle(300));
        session.apply(&Op::CompressIdle(300));
        session
    }

    #[test]
    fn a_whole_block_below_the_followed_top_row_is_not_a_remnant() {
        // A block on rows 1 and 2, followed as though its top row were row 0,
        // which holds nothing: the block is whole from its own top-left cell,
        // so its lower row is not a stub of the followed block.
        let mut session = Session::new(header());
        session.apply(&Op::CursorPosition { x: 0, y: 1 });
        session.apply(&block(2));
        let followed = following_block_as_if_at(session.buffer(), 1, 0);
        assert_eq!(
            followed.check(None, session.buffer(), TopRowLoss::Evicted),
            Ok(())
        );
    }

    #[test]
    fn a_lower_row_whose_top_row_is_gone_is_a_stub() {
        let session = straddling(2);
        let buffer = session.buffer();
        let rows = buffer.rows();
        let signature = StraddlingBlocks::capture(buffer).followed[0].signature;
        let lower = rows.len() - buffer.terminal_height();
        // With the block's top row in place, its lower row is part of a whole
        // block.
        assert!(!is_stub_cell(rows, (lower, 0), signature));
        // With the top row dropped, the same lower row is a stub.
        assert!(is_stub_cell(&rows[lower..], (0, 0), signature));
    }

    #[test]
    fn a_whole_block_of_the_same_shape_elsewhere_is_not_a_stub_of_the_followed_one() {
        let session = straddling(2);
        let followed = StraddlingBlocks::capture(session.buffer());
        assert_eq!(followed.followed(), 1, "setup: the block is followed");
        let origin = followed.followed[0].origin;
        // The followed block is gone and the rows hold plain lines, with a new
        // whole block of the same size, text and column drawn on the screen.
        let mut other = Session::new(header());
        for _ in 0..8 {
            other.apply(&Op::LineFeed);
        }
        other.apply(&Op::CursorPosition { x: 0, y: 2 });
        other.apply(&block(2));
        assert!(
            other.buffer().row_index_of(origin).is_some(),
            "setup: the followed block's top row is retained, holding nothing"
        );
        assert_eq!(
            followed.check(None, other.buffer(), TopRowLoss::Evicted),
            Ok(())
        );
    }

    /// A straddling block followed before its scrollback row is packed.
    fn packed_straddling() -> (Session, StraddlingBlocks) {
        let mut session = straddling(2);
        let followed = StraddlingBlocks::capture(session.buffer());
        session.apply(&Op::CompactIdle(300));
        session.apply(&Op::CompressIdle(300));
        assert!(
            session.buffer().rows().iter().any(Row::is_evicted),
            "setup: the scrollback is packed"
        );
        assert_eq!(
            StraddlingBlocks::capture(session.buffer()).followed(),
            0,
            "setup: the packed block can no longer be captured"
        );
        (session, followed)
    }

    #[test]
    fn a_packed_top_row_left_with_every_row_below_it_erased_is_a_torn_block_remnant() {
        let (session, followed) = packed_straddling();
        let origin = followed.followed[0].origin;
        let old_origin_number = origin.get();
        // The same rows with the block elsewhere: the row that was the block's
        // packed top row is packed here too, and the rows below it, which are
        // read, hold nothing of a block at the followed column.
        let other = packed_straddling_at(5, 2);
        let index = other
            .buffer()
            .row_index_of(origin)
            .expect("setup: the top row is retained");
        assert!(
            other.buffer().rows()[index].is_evicted(),
            "setup: the top row is packed"
        );
        assert_eq!(
            other.buffer().row_number_at(screen_start(&other)),
            session.buffer().row_number_at(screen_start(&session)),
            "setup: the screens start at the same row"
        );
        assert_eq!(
            followed.check(None, other.buffer(), TopRowLoss::Evicted),
            Err(OracleFailure::TornBlockRemnant { old_origin_number })
        );
    }

    #[test]
    fn a_three_row_block_cut_on_its_screen_rows_with_a_packed_top_row_is_a_remnant() {
        // The screen-only erase of a cell edit, as the buffer once left it: the
        // packed history row stays and every screen row of the block is clear.
        let session = straddling(3);
        let followed = StraddlingBlocks::capture(session.buffer());
        assert_eq!(followed.followed(), 1, "setup: the block is followed");
        let old_origin_number = followed.followed[0].origin.get();
        let cut = packed_straddling_at(5, 3);
        let index = cut
            .buffer()
            .row_index_of(followed.followed[0].origin)
            .expect("setup: the top row is retained");
        assert!(
            cut.buffer().rows()[index].is_evicted(),
            "setup: the top row is packed"
        );
        assert_eq!(
            followed.check(None, cut.buffer(), TopRowLoss::Evicted),
            Err(OracleFailure::TornBlockRemnant { old_origin_number })
        );
    }

    #[test]
    fn a_packed_top_row_with_the_rows_below_it_intact_passes() {
        let (mut session, followed) = packed_straddling();
        session.apply(&Op::CarriageReturn);
        assert_eq!(
            followed.check(None, session.buffer(), TopRowLoss::Evicted),
            Ok(())
        );
    }

    #[test]
    fn a_block_followed_from_a_lower_row_cell_is_not_whole() {
        // The record names a lower-row cell as the top-left one: its origin
        // cell is there, and the rows below it are not the block's rows.
        let session = straddling(2);
        let buffer = session.buffer();
        let row = screen_start(&session);
        let followed = following_lower_row_cell_as_origin(buffer, row, 0);
        assert_eq!(
            followed.check(None, buffer, TopRowLoss::Evicted),
            Err(OracleFailure::TrackedBlockNotWhole {
                old_origin_number: buffer.row_number_at(row).get()
            })
        );
    }

    #[test]
    fn a_block_followed_from_a_middle_row_with_rows_below_it_is_not_whole() {
        let mut session = Session::new(header());
        session.apply(&Op::CursorPosition { x: 0, y: 0 });
        session.apply(&block(3));
        // A row below the block, so the rows the middle row would cover exist.
        session.apply(&Op::CursorPosition { x: 5, y: 3 });
        session.apply(&Op::Text("z".to_owned()));
        let buffer = session.buffer();
        let row = screen_start(&session) + 1;
        let followed = following_lower_row_cell_as_origin(buffer, row, 0);
        assert_eq!(
            followed.check(None, buffer, TopRowLoss::Evicted),
            Err(OracleFailure::TrackedBlockNotWhole {
                old_origin_number: buffer.row_number_at(row).get()
            })
        );
    }

    #[test]
    fn a_block_the_operation_leaves_alone_passes() {
        let mut session = straddling(2);
        assert_eq!(check_after(&mut session, &Op::CarriageReturn), Ok(()));
    }

    #[test]
    fn a_block_erased_on_every_row_by_a_scroll_down_passes() {
        let mut session = straddling(2);
        assert_eq!(check_after(&mut session, &Op::ScrollDown(1)), Ok(()));
        let buffer = session.buffer();
        assert!(
            buffer
                .rows()
                .iter()
                .all(|row| row.cells().iter().all(|cell| cell.multicell().is_none())),
            "the scroll erased the block"
        );
    }

    #[test]
    fn a_block_carried_into_the_scrollback_intact_by_a_line_feed_passes() {
        let mut session = straddling(3);
        assert_eq!(check_after(&mut session, &Op::LineFeed), Ok(()));
    }

    #[test]
    fn a_block_that_shares_what_it_is_with_another_is_not_followed() {
        let mut session = straddling(2);
        // Both blocks now have the same size, text and column; the first has
        // scrolled wholly into history.
        session.apply(&Op::CarriageReturn);
        session.apply(&block(2));
        for _ in 0..8 {
            session.apply(&Op::LineFeed);
        }
        let blocks = StraddlingBlocks::capture(session.buffer());
        assert_eq!(blocks.followed(), 0);
    }

    #[test]
    fn an_older_identical_block_decompressed_after_the_move_is_not_a_stub_of_the_followed_one() {
        let mut session = Session::new(Header {
            columns: 10,
            rows: 4,
            scrollback_limit: 24,
            snapshot_spacing: 1,
        });
        // B, an old block, scrolls wholly into the scrollback and is packed.
        session.apply(&Op::CursorPosition { x: 0, y: 3 });
        session.apply(&block(4));
        for _ in 0..8 {
            session.apply(&Op::LineFeed);
        }
        session.apply(&Op::CompactIdle(300));
        session.apply(&Op::CompressIdle(300));
        assert!(session.buffer().rows().iter().any(Row::is_evicted));
        // A, identical, on the screen, with its top row pushed into history.
        session.apply(&Op::CarriageReturn);
        session.apply(&Op::CursorPosition { x: 0, y: 0 });
        session.apply(&block(4));
        session.apply(&Op::CursorPosition { x: 0, y: 3 });
        session.apply(&Op::LineFeed);
        let followed = StraddlingBlocks::capture(session.buffer());
        assert_eq!(followed.followed(), 1, "setup: A is followed, B is hidden");
        // A scroll down erases A whole. A move that also reads or erases rows
        // of B's packed chunk decompresses them; reading the scrollback does
        // the same to B's rows.
        session.apply(&Op::ScrollDown(1));
        let _ = session.buffer_mut().scrollback_as_tchars_tags_widths(0);
        assert!(
            !session.buffer().rows().iter().any(Row::is_evicted),
            "setup: B's rows were decompressed"
        );
        assert_eq!(
            followed.check(None, session.buffer(), TopRowLoss::Evicted),
            Ok(())
        );
    }

    /// Two 2x2 blocks side by side on one row ("ab" at scale 2), straddling
    /// the window top.
    fn straddling_side_by_side() -> Session {
        let mut session = Session::new(header());
        session.apply(&Op::CursorPosition { x: 0, y: 3 });
        session.apply(&Op::Block {
            sizing: TextSizing {
                scale: TextScale::clamped(2),
                ..TextSizing::default()
            },
            text: "ab".to_owned(),
        });
        for _ in 0..8 {
            if StraddlingBlocks::capture(session.buffer()).followed() == 2 {
                return session;
            }
            session.apply(&Op::LineFeed);
        }
        panic!("setup: the blocks never straddled the top of the window");
    }

    #[test]
    fn two_blocks_sharing_a_packed_top_row_are_both_carried() {
        let mut session = straddling_side_by_side();
        let earlier = StraddlingBlocks::capture(session.buffer());
        session.apply(&Op::CompactIdle(300));
        session.apply(&Op::CompressIdle(300));
        let mut now = StraddlingBlocks::capture(session.buffer());
        assert_eq!(now.followed(), 0, "setup: the packed row cannot be read");
        now.absorb(earlier);
        assert_eq!(now.followed(), 2);
        // The same rows with only the first block drawn: its packed top row
        // and its screen row are there, and the second block's columns hold
        // nothing below the packed row, so only the second block is torn.
        let other = packed_straddling_at(0, 2);
        let index = other
            .buffer()
            .row_index_of(now.followed[1].origin)
            .expect("setup: the top row is retained");
        assert!(
            other.buffer().rows()[index].is_evicted(),
            "setup: the top row is packed"
        );
        let old_origin_number = now.followed[1].origin.get();
        assert_eq!(
            now.check(None, other.buffer(), TopRowLoss::Evicted),
            Err(OracleFailure::TornBlockRemnant { old_origin_number })
        );
    }

    #[test]
    fn ed_3_erasing_a_followed_block_passes() {
        let mut session = straddling(2);
        let followed = StraddlingBlocks::capture(session.buffer());
        assert_eq!(followed.followed(), 1, "setup: the block is followed");
        session.apply(&Op::EraseDisplay(EraseDisplay::Scrollback));
        assert_eq!(
            followed.check(None, session.buffer(), TopRowLoss::Erased),
            Ok(())
        );
    }

    /// The top row of a followed block leaves the buffer and its lower rows
    /// stay. Eviction may do that; ED 3 may not, so the same rows are judged
    /// both ways. The state is made by eviction, since a correct ED 3 cannot
    /// be made to leave it.
    #[test]
    fn a_stub_left_behind_a_dropped_top_row_is_a_remnant_after_ed_3_only() {
        let mut session = straddling_in(
            Header {
                scrollback_limit: 1,
                ..header()
            },
            3,
        );
        let followed = StraddlingBlocks::capture(session.buffer());
        assert_eq!(followed.followed(), 1, "setup: the block is followed");
        let origin = followed.followed[0].origin;
        session.apply(&Op::LineFeed);
        assert!(
            session.buffer().row_number_at(0) > origin,
            "setup: the block's top row is gone"
        );
        assert_eq!(
            followed.check(None, session.buffer(), TopRowLoss::Evicted),
            Ok(())
        );
        assert_eq!(
            followed.check(None, session.buffer(), TopRowLoss::Erased),
            Err(OracleFailure::TornBlockRemnant {
                old_origin_number: origin.get()
            })
        );
    }

    #[test]
    fn absorbing_the_same_block_again_keeps_one_entry() {
        let mut session = straddling(2);
        let mut blocks = StraddlingBlocks::capture(session.buffer());
        blocks.absorb(StraddlingBlocks::capture(session.buffer()));
        assert_eq!(blocks.followed(), 1);
        let earlier = StraddlingBlocks::capture(session.buffer());
        let earlier_again = StraddlingBlocks::capture(session.buffer());
        session.apply(&Op::CompactIdle(300));
        session.apply(&Op::CompressIdle(300));
        let mut packed = StraddlingBlocks::capture(session.buffer());
        assert_eq!(packed.followed(), 0, "setup: the packed row cannot be read");
        packed.absorb(earlier);
        packed.absorb(earlier_again);
        packed.absorb(StraddlingBlocks {
            followed: Vec::new(),
        });
        assert_eq!(packed.followed(), 1);
    }
}
