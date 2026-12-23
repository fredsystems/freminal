// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The differential oracle for what the buffer keeps under row numbers beyond
//! the rows themselves: command blocks and image placements.
//!
//! A scroll that saves its top lines into the scrollback, or an unscroll,
//! splices rows in or out of the middle of the row store and records the
//! translation of every row number. The buffer applies it to the prompt marks
//! (which `Oracles::check_moved_rows` follows), to the rows each command block
//! names, and to every placement. This reads the same translation back after
//! the operation and holds those two to it: each survivor must sit on the
//! content it sat on, and a holder may be gone only where the translation
//! has nothing left for it.
//!
//! The expectation is the content of the rows, never the numbers the buffer
//! computed, so a remap that is wrong in the same way twice (for the holder
//! and for the row it names) is not what this reads. Rows that are not
//! expected to keep their content are skipped, as the row oracle skips them.

use freminal_buffer::{
    buffer::{Buffer, ReflowRemap},
    placement_store::{Placement, PlacementAnchor, PlacementInstance},
    row::RowBlocks,
};
use freminal_common::buffer_states::{command_block::CommandBlockId, row_number::RowNumber};

use super::oracles::{NumberedRows, OracleFailure, content_of};

/// Which row of a command block a failure is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockBoundary {
    /// Where the prompt started (OSC 133 `A`).
    Prompt,
    /// Where the command started (`B`).
    Command,
    /// Where the output started (`C`).
    Output,
    /// Where the block ended (`D`).
    End,
}

/// The boundaries of a block, in the order [`HeldBlock::rows`] lists them.
const BOUNDARIES: [BlockBoundary; 4] = [
    BlockBoundary::Prompt,
    BlockBoundary::Command,
    BlockBoundary::Output,
    BlockBoundary::End,
];

/// The rows a command block names: its prompt, and the boundaries it had
/// reached, in [`BOUNDARIES`] order.
struct HeldBlock {
    id: CommandBlockId,
    rows: [Option<RowNumber>; 4],
}

/// The rows an absolutely anchored placement covers, and its column.
struct HeldPlacement {
    instance: PlacementInstance,
    first: RowNumber,
    last: RowNumber,
    column: u32,
}

/// The command blocks and placements of the active screen, as they were
/// before an operation that moves rows.
pub struct RowHolders {
    blocks: Vec<HeldBlock>,
    placements: Vec<HeldPlacement>,
}

/// Where a placement is, as the rows it still shows: the first and last row,
/// after what a scroll has clipped from its top and bottom, and its origin
/// column. `None` for a placement positioned from another.
fn covered(placement: &Placement) -> Option<(RowNumber, RowNumber, u32)> {
    let PlacementAnchor::Absolute {
        origin_row,
        origin_col,
    } = placement.anchor
    else {
        return None;
    };
    let clipped_top = usize::try_from(placement.clip.top).unwrap_or(usize::MAX);
    let below_first = placement
        .size
        .rows
        .saturating_sub(1)
        .saturating_sub(placement.clip.bottom);
    let below_first = usize::try_from(below_first).unwrap_or(usize::MAX);
    Some((
        origin_row.saturating_add(clipped_top),
        origin_row.saturating_add(below_first),
        origin_col,
    ))
}

/// Whether `old`, a row a holder named before the operation, is now held by
/// `now` with the content it had. A row the operation is not expected to
/// leave alone (part of a tall block, or one not captured) always is.
fn on_content(
    rows: &NumberedRows,
    buffer: &Buffer,
    old: RowNumber,
    now: Option<RowNumber>,
) -> bool {
    let Some((_, (_, Some(content), blocks))) = rows.row_numbered(old) else {
        return true;
    };
    if *blocks == RowBlocks::Tall {
        return true;
    }
    now.and_then(|number| buffer.row_index_of(number))
        .and_then(|at| content_of(&buffer.rows()[at]))
        .as_ref()
        == Some(content)
}

// TODO(193): once splices keep a placement that straddles the region's bottom
// at its screen rows, require that here and fail every other drop.
/// Whether `first`, the first row a placement showed (or the oldest retained
/// row when that was already gone), was removed by the splice: it was a
/// retained row and the translation has no row for it.
fn first_row_removed(rows: &NumberedRows, remap: &ReflowRemap, first: RowNumber) -> bool {
    let shown = rows
        .first_number()
        .map_or(first, |oldest| first.max(oldest));
    rows.row_numbered(shown).is_some() && remap.map_start(shown).is_none()
}

impl RowHolders {
    /// What the active screen's blocks and placements name now.
    #[must_use]
    pub fn capture(buffer: &Buffer) -> Self {
        let blocks = buffer
            .command_blocks()
            .iter()
            .map(|block| HeldBlock {
                id: block.id,
                rows: [
                    Some(block.prompt_start_row),
                    block.command_start_row,
                    block.output_start_row,
                    block.end_row,
                ],
            })
            .collect();
        let placements = buffer
            .placements()
            .iter()
            .filter_map(|placement| {
                let (first, last, column) = covered(placement)?;
                Some(HeldPlacement {
                    instance: placement.instance,
                    first,
                    last,
                    column,
                })
            })
            .collect();
        Self { blocks, placements }
    }

    /// After an operation that moved rows, with `rows` captured at the same
    /// time as `self` and `remap` what the operation recorded: every block
    /// and placement the translation keeps is there, and sits on the content
    /// it sat on.
    ///
    /// Without a translation nothing is renumbered, and a screen that
    /// scrolls in place moves its placements by their own rule rather than
    /// through one, so nothing is checked.
    ///
    /// # Errors
    /// Returns the first holder that is gone or sits on other content.
    pub fn check(
        &self,
        rows: &NumberedRows,
        remap: Option<&ReflowRemap>,
        buffer: &Buffer,
    ) -> Result<(), OracleFailure> {
        let Some(remap) = remap else {
            return Ok(());
        };
        let first = buffer.row_number_at(0);
        self.check_blocks(rows, remap, first, buffer)?;
        self.check_placements(rows, remap, first, buffer)
    }

    /// The buffer drops a block whose prompt row the translation loses, and
    /// the eviction after it trims one whose prompt row left the retained
    /// rows; nothing else may take it. Each boundary the translation keeps
    /// exactly (a clamped or lost one has no row known to hold its content)
    /// is on the row that holds what its old row held.
    fn check_blocks(
        &self,
        rows: &NumberedRows,
        remap: &ReflowRemap,
        first: RowNumber,
        buffer: &Buffer,
    ) -> Result<(), OracleFailure> {
        for held in &self.blocks {
            let moved_prompt = held.rows[0].and_then(|prompt| remap.map_start(prompt));
            let kept = moved_prompt.is_some_and(|new| new >= first);
            let Some(now) = buffer.command_blocks().iter().find(|b| b.id == held.id) else {
                if kept {
                    return Err(OracleFailure::CommandBlockDropped);
                }
                continue;
            };
            // A prompt row the translation lost was removed by the splice, and
            // takes its block with it: a block left behind names whatever row
            // took the number.
            if moved_prompt.is_none()
                && held.rows[0].is_some_and(|row| rows.row_numbered(row).is_some())
            {
                return Err(OracleFailure::CommandBlockSurvivedLoss);
            }
            let after = [
                Some(now.prompt_start_row),
                now.command_start_row,
                now.output_start_row,
                now.end_row,
            ];
            for (boundary, (old, new)) in
                BOUNDARIES.into_iter().zip(held.rows.into_iter().zip(after))
            {
                let Some(old) = old else { continue };
                if remap.map_start(old).is_none_or(|row| row < first) {
                    continue;
                }
                if !on_content(rows, buffer, old, new) {
                    return Err(OracleFailure::CommandBlockBoundaryMoved { boundary });
                }
            }
        }
        Ok(())
    }

    /// A placement is gone only when no row it covered is kept, or when the
    /// first row it showed was removed by the splice; one that stays keeps its
    /// column, and its first row (when the translation keeps that one) is on
    /// the row holding what the old one held.
    ///
    /// The second case is what the buffer does today and is due to change: it
    /// follows a placement through the first row it shows (at least the oldest
    /// retained row), and when a splice removed that row the whole placement
    /// goes, although a lower row of it may be kept. The intended rule, which
    /// follows kitty, is that a placement straddling the scroll region's
    /// boundary stays at its screen rows, and one wholly inside the region
    /// moves, is clipped at the region's edge and goes only when nothing is
    /// left. The buffer's own documentation of placement remapping already
    /// says a placement goes only when none of its shown rows is retained.
    /// Until the buffer follows that rule only today's case is accepted and
    /// every other drop fails.
    /// Placements positioned from another are not held here, so those that go
    /// with a dropped parent are not checked.
    fn check_placements(
        &self,
        rows: &NumberedRows,
        remap: &ReflowRemap,
        first: RowNumber,
        buffer: &Buffer,
    ) -> Result<(), OracleFailure> {
        for held in &self.placements {
            let now = buffer
                .placements()
                .iter()
                .find(|placement| placement.instance == held.instance)
                .and_then(covered);
            let any_kept = (held.first.get()..=held.last.get()).any(|raw| {
                remap
                    .map_start(RowNumber::new(raw))
                    .is_some_and(|new| new >= first)
            });
            let Some((now_first, _, now_column)) = now else {
                if any_kept && !first_row_removed(rows, remap, held.first) {
                    return Err(OracleFailure::PlacementDropped);
                }
                continue;
            };
            if remap.map_start(held.first).is_some_and(|new| new >= first)
                && !on_content(rows, buffer, held.first, Some(now_first))
            {
                return Err(OracleFailure::PlacementRowMoved);
            }
            if now_column != held.column {
                return Err(OracleFailure::PlacementColumnChanged);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multicell_ops::{
        driver::Session,
        ops::{BlockStep, Header, Op},
        oracles::Oracles,
    };

    const HEADER: Header = Header {
        columns: 10,
        rows: 4,
        scrollback_limit: 24,
        snapshot_spacing: 1,
    };

    /// What a scenario holds: a block opened on the "marked" row and closed
    /// on the status row below the region, and an image placed on the status
    /// row at a column. Only rows at or below the bottom of the region are
    /// renumbered by a scroll in it, so that is where the holders sit.
    #[derive(Clone, Copy)]
    struct Holds {
        block: bool,
        image_column: Option<usize>,
    }

    /// Lines of history, a region that leaves the bottom row out, "marked" on
    /// the second screen row and "status" on the bottom one, with whatever
    /// `holds` puts on them.
    fn session(holds: Holds) -> Session {
        let mut session = Session::new(HEADER);
        for line in ["one", "two", "three", "four", "five", "six"] {
            session.apply(&Op::Text(line.to_owned()));
            session.apply(&Op::LineFeed);
            session.apply(&Op::CarriageReturn);
        }
        // A scroll in the region saves its top line into the scrollback and
        // splices the rows that remain.
        session.apply(&Op::ScrollRegion { top: 1, bottom: 3 });
        session.apply(&Op::CursorPosition { x: 0, y: 3 });
        session.apply(&Op::Text("status".to_owned()));
        session.apply(&Op::CursorPosition { x: 0, y: 1 });
        session.apply(&Op::Text("marked".to_owned()));
        session.apply(&Op::CursorPosition { x: 0, y: 1 });
        if holds.block {
            session.apply(&Op::CommandBlock(BlockStep::Open));
            session.apply(&Op::CursorPosition { x: 0, y: 3 });
            for step in [
                BlockStep::CommandStart,
                BlockStep::OutputStart,
                BlockStep::Close,
            ] {
                session.apply(&Op::CommandBlock(step));
            }
        }
        if let Some(x) = holds.image_column {
            session.apply(&Op::CursorPosition { x, y: 3 });
            session.apply(&Op::PlaceImage {
                columns: 1,
                rows: 1,
            });
        }
        session
    }

    const BOTH: Holds = Holds {
        block: true,
        image_column: Some(0),
    };

    /// What the holders and the rows were before `op`, and the translation it
    /// recorded.
    fn before_and_remap(
        session: &mut Session,
        op: &Op,
    ) -> (RowHolders, NumberedRows, Option<ReflowRemap>) {
        let _ = session.take_remap();
        let holders = RowHolders::capture(session.buffer());
        let rows = Oracles::capture_numbered(session.buffer());
        session.apply(op);
        (holders, rows, session.take_remap())
    }

    /// Scroll the region up by one, which saves its top line into the
    /// scrollback and moves the rows below it up.
    const SCROLL: Op = Op::ScrollUp(1);

    #[test]
    fn a_real_splice_keeps_every_holder_on_its_content() {
        let mut session = session(BOTH);
        let (holders, rows, remap) = before_and_remap(&mut session, &SCROLL);
        assert!(remap.is_some(), "the scroll recorded a translation");
        assert_eq!(
            holders.check(&rows, remap.as_ref(), session.buffer()),
            Ok(())
        );
    }

    #[test]
    fn a_block_boundary_on_other_content_than_it_was_on_is_found() {
        let mut run = session(Holds {
            block: true,
            image_column: None,
        });
        let (holders, rows, remap) = before_and_remap(&mut run, &SCROLL);
        // Claim the prompt sat on the row above: the block now sits on the
        // line that was below that one.
        for boundary in 0..BOUNDARIES.len() {
            let mut claimed = RowHolders {
                blocks: vec![HeldBlock {
                    id: holders.blocks[0].id,
                    rows: holders.blocks[0].rows,
                }],
                placements: Vec::new(),
            };
            claimed.blocks[0].rows[boundary] =
                claimed.blocks[0].rows[boundary].map(|row| row.offset(-1));
            assert_eq!(
                claimed.check(&rows, remap.as_ref(), run.buffer()),
                Err(OracleFailure::CommandBlockBoundaryMoved {
                    boundary: BOUNDARIES[boundary]
                }),
                "boundary {boundary}"
            );
        }
    }

    #[test]
    fn a_placement_on_other_content_than_it_was_on_is_found() {
        let mut run = session(Holds {
            block: false,
            image_column: Some(0),
        });
        let (mut holders, rows, remap) = before_and_remap(&mut run, &SCROLL);
        holders.placements[0].first = holders.placements[0].first.offset(-1);
        assert_eq!(
            holders.check(&rows, remap.as_ref(), run.buffer()),
            Err(OracleFailure::PlacementRowMoved)
        );
    }

    #[test]
    fn a_block_the_translation_keeps_but_the_buffer_lost_is_found() {
        let mut with = session(BOTH);
        let (holders, rows, remap) = before_and_remap(&mut with, &SCROLL);
        // The same scroll on a buffer that never held the block.
        let mut without = session(Holds {
            block: false,
            image_column: Some(0),
        });
        without.apply(&SCROLL);
        assert_eq!(
            holders.check(&rows, remap.as_ref(), without.buffer()),
            Err(OracleFailure::CommandBlockDropped)
        );
    }

    #[test]
    fn a_placement_the_translation_keeps_but_the_buffer_lost_is_found() {
        let image = Holds {
            block: false,
            image_column: Some(0),
        };
        let mut with = session(image);
        let (holders, rows, remap) = before_and_remap(&mut with, &SCROLL);
        let mut without = session(Holds {
            image_column: None,
            ..image
        });
        without.apply(&SCROLL);
        assert_eq!(
            holders.check(&rows, remap.as_ref(), without.buffer()),
            Err(OracleFailure::PlacementDropped)
        );
    }

    #[test]
    fn a_placement_whose_first_row_the_splice_removed_may_go() {
        // An image two rows tall on the region's last row and the status row
        // below it, and an unscroll that removes the region's bottom rows.
        let mut run = session(Holds {
            block: false,
            image_column: None,
        });
        run.apply(&Op::CursorPosition { x: 0, y: 2 });
        run.apply(&Op::PlaceImage {
            columns: 1,
            rows: 2,
        });
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(2));
        assert!(
            run.buffer().placements().iter().next().is_none(),
            "the buffer drops the placement"
        );
        assert_eq!(holders.check(&rows, remap.as_ref(), run.buffer()), Ok(()));
    }

    #[test]
    fn a_drop_the_removed_rows_do_not_explain_is_found() {
        // The same image, dropped by something other than a splice that
        // removed its first row: the translation of a plain scroll keeps it.
        let mut with = session(Holds {
            block: false,
            image_column: Some(0),
        });
        let (holders, rows, remap) = before_and_remap(&mut with, &SCROLL);
        let mut without = session(Holds {
            block: false,
            image_column: None,
        });
        without.apply(&SCROLL);
        assert_eq!(
            holders.check(&rows, remap.as_ref(), without.buffer()),
            Err(OracleFailure::PlacementDropped)
        );
    }

    #[test]
    fn a_placement_that_changed_column_is_found() {
        let image = Holds {
            block: false,
            image_column: Some(0),
        };
        let mut with = session(image);
        let (holders, rows, remap) = before_and_remap(&mut with, &SCROLL);
        let mut shifted = session(Holds {
            image_column: Some(3),
            ..image
        });
        shifted.apply(&SCROLL);
        assert_eq!(
            holders.check(&rows, remap.as_ref(), shifted.buffer()),
            Err(OracleFailure::PlacementColumnChanged)
        );
    }

    #[test]
    fn nothing_is_held_to_a_translation_that_was_not_recorded() {
        let mut session = session(BOTH);
        let (holders, rows, _) = before_and_remap(&mut session, &SCROLL);
        assert_eq!(holders.check(&rows, None, session.buffer()), Ok(()));
    }
}
