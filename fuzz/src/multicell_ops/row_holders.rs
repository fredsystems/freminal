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
//! Placements have a rule of their own, which follows kitty's scroll with
//! margins. When a splice only takes rows out or only puts rows in, with rows
//! below the scroll region, a placement is classified by the rows it showed
//! before: wholly in the scrollback, straddling the region's bottom edge or
//! the window's top, wholly below the region, or wholly inside it. A
//! straddler and a placement below keep their screen rows; one inside moves
//! with its text and loses the rows that leave through the edge the rows
//! leave by (the bottom after a removal, the top after an insertion), and is
//! gone only when none is left; one in the scrollback follows its text. When
//! nothing is below the region, or the splice both takes rows out and puts
//! rows in, every placement follows its text. The splice's kind and extent are
//! read from the translation and the captured rows, never from the buffer's
//! own placement code. The one exception to "a straddler and a placement below
//! are never lost" is an origin that, moved with the window, would be before
//! row 0: the buffer cannot number it and removes the placement, as a reflow
//! does, so that loss is excused.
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
    /// The row the image's origin is on, which is above `first` when a scroll
    /// has clipped the top of the image.
    origin: RowNumber,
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
    covered_from_origin(placement).map(|(first, last, column, _)| (first, last, column))
}

/// [`covered`], and the row of the placement's origin as the fourth value.
fn covered_from_origin(placement: &Placement) -> Option<(RowNumber, RowNumber, u32, RowNumber)> {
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
        origin_row,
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

/// What the splice an operation recorded did, as far as placements are
/// concerned: read from the translation and the rows captured before it.
struct Splice {
    /// The number of the window's first row before the splice.
    old_window: RowNumber,
    shape: SpliceShape,
}

/// The kind of splice, and the rows it is made of.
#[derive(Clone, Copy)]
enum SpliceShape {
    /// Placements stay on their text: nothing is below the scroll region, the
    /// splice both took rows out and put rows in, or it is not one splice.
    FollowsText,
    /// Rows `at..band_end` were taken out of the bottom of the region, and
    /// rows lie below it.
    Removal { at: RowNumber, band_end: RowNumber },
    /// Rows were put in at `band_end`, the end of the region, with rows below
    /// it; the region's first `inserted` rows left it for the scrollback.
    Insertion {
        band_end: RowNumber,
        inserted: usize,
    },
}

/// What a splice does to one placement, from the rows it showed before.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Fate {
    /// It follows its text.
    FollowsText,
    /// It straddles the region's bottom edge or the window's top, and keeps
    /// its screen rows.
    Straddles,
    /// It is wholly below the region, and keeps its screen rows.
    Below,
    /// It is wholly inside the region and shows these rows afterwards, first
    /// and last; `None` when the rows that left through the edge were all it
    /// showed.
    Clipped(Option<(RowNumber, RowNumber)>),
}

impl Splice {
    /// Read the splice from `remap` and `rows` (captured before the
    /// operation, on a screen `height` rows tall). The rows the buffer pads
    /// the store with before it splices are counted, since the translation
    /// covers them.
    fn read(rows: &NumberedRows, remap: &ReflowRemap, height: usize) -> Self {
        let Some(oldest) = rows.first_number() else {
            return Self {
                old_window: RowNumber::new(0),
                shape: SpliceShape::FollowsText,
            };
        };
        let old_window = oldest.saturating_add(rows.scrollback_rows());
        let on_text = Self {
            old_window,
            shape: SpliceShape::FollowsText,
        };
        if remap.stage_count() != 1 || !remap.is_splice_only() {
            return on_text;
        }
        let total = rows.retained_rows().max(height);
        let old_end = oldest.saturating_add(total);
        let numbers = || (0..total).map(|offset| oldest.saturating_add(offset));
        let gone: Vec<RowNumber> = numbers()
            .filter(|number| remap.map_start(*number).is_none())
            .collect();
        let shape = if let Some(&at) = gone.first() {
            let band_end = at.saturating_add(gone.len());
            let taken = i64::try_from(gone.len()).unwrap_or(i64::MAX);
            // Pure: the first row below the band moved up by exactly the rows
            // removed, so nothing was put in their place.
            let pure = band_end < old_end
                && remap.map_start(band_end) == Some(band_end.offset(taken.saturating_neg()));
            if pure {
                SpliceShape::Removal { at, band_end }
            } else {
                SpliceShape::FollowsText
            }
        } else if let Some(at) = numbers().find(|number| remap.map_start(*number) != Some(*number))
        {
            let inserted = remap
                .map_start(at)
                .and_then(|moved| moved.rows_after(at))
                .filter(|inserted| *inserted > 0);
            inserted.map_or(SpliceShape::FollowsText, |inserted| {
                SpliceShape::Insertion {
                    band_end: at,
                    inserted,
                }
            })
        } else {
            SpliceShape::FollowsText
        };
        Self { old_window, shape }
    }

    /// What the splice does to a placement that showed rows `first` to
    /// `last` before it.
    fn fate(&self, first: RowNumber, last: RowNumber) -> Fate {
        let window = self.old_window;
        let band_end = match self.shape {
            SpliceShape::FollowsText => return Fate::FollowsText,
            SpliceShape::Removal { band_end, .. } | SpliceShape::Insertion { band_end, .. } => {
                band_end
            }
        };
        if last < window {
            return Fate::FollowsText;
        }
        if first >= band_end {
            return Fate::Below;
        }
        if first < window || last >= band_end {
            return Fate::Straddles;
        }
        match self.shape {
            SpliceShape::Removal { at, .. } => {
                // The rows on the removed band leave through the bottom.
                if first >= at {
                    Fate::Clipped(None)
                } else {
                    Fate::Clipped(Some((first, last.min(at.offset(-1)))))
                }
            }
            SpliceShape::Insertion { inserted, .. } => {
                // The region's first rows leave through the top.
                let top_edge = window.saturating_add(inserted);
                if last < top_edge {
                    Fate::Clipped(None)
                } else {
                    Fate::Clipped(Some((first.max(top_edge), last)))
                }
            }
            SpliceShape::FollowsText => Fate::FollowsText,
        }
    }
}

/// How far the window's first row moved: what a placement that keeps its
/// screen rows moves by.
fn window_shift(old: RowNumber, new: RowNumber) -> i64 {
    i64::try_from(new.get())
        .unwrap_or(i64::MAX)
        .saturating_sub(i64::try_from(old.get()).unwrap_or(0))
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
                let (first, last, column, origin) = covered_from_origin(placement)?;
                Some(HeldPlacement {
                    instance: placement.instance,
                    first,
                    last,
                    column,
                    origin,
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
        let splice = Splice::read(rows, remap, buffer.terminal_height());
        self.check_placements(rows, remap, &splice, buffer)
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

    /// Hold each placement to what the splice does to it
    /// ([`Splice::fate`]). One that follows its text is gone only when no row
    /// it covered is kept, and its first row (when the translation keeps that
    /// one) is on the row holding what the old one held. One that keeps its
    /// screen rows is on the same rows relative to the window. One inside the
    /// region shows exactly the rows left after the cut, on the content they
    /// held, and is gone only when none is left. Every survivor keeps its
    /// column.
    ///
    /// The one excuse for a missing placement that keeps its screen rows: its
    /// origin, moved by the window's shift, would be before row 0 and cannot
    /// be numbered, so the buffer removes it as a reflow does. Every other
    /// loss is an error.
    ///
    /// Placements positioned from another are not held here, so those that go
    /// with a dropped parent are not checked.
    fn check_placements(
        &self,
        rows: &NumberedRows,
        remap: &ReflowRemap,
        splice: &Splice,
        buffer: &Buffer,
    ) -> Result<(), OracleFailure> {
        let oldest = buffer.row_number_at(0);
        let new_window =
            buffer.row_number_at(buffer.rows().len().saturating_sub(buffer.terminal_height()));
        let shift = window_shift(splice.old_window, new_window);
        for held in &self.placements {
            let fate = splice.fate(held.first, held.last);
            let now = buffer
                .placements()
                .iter()
                .find(|placement| placement.instance == held.instance)
                .and_then(covered);
            let Some((now_first, now_last, now_column)) = now else {
                let kept = match fate {
                    Fate::FollowsText => {
                        let any_kept = (held.first.get()..=held.last.get()).any(|raw| {
                            remap
                                .map_start(RowNumber::new(raw))
                                .is_some_and(|new| new >= oldest)
                        });
                        if any_kept {
                            return Err(OracleFailure::PlacementDropped);
                        }
                        false
                    }
                    Fate::Clipped(None) => false,
                    // Keeping the screen rows moves the origin by the window's
                    // shift. An origin that cannot be numbered (before row 0)
                    // is removed by the buffer's documented rule.
                    Fate::Straddles | Fate::Below => held.origin.checked_offset(shift).is_some(),
                    Fate::Clipped(Some(_)) => true,
                };
                if kept {
                    return Err(OracleFailure::PlacementDroppedWhileVisible);
                }
                continue;
            };
            match fate {
                Fate::FollowsText => {
                    if remap.map_start(held.first).is_some_and(|new| new >= oldest)
                        && !on_content(rows, buffer, held.first, Some(now_first))
                    {
                        return Err(OracleFailure::PlacementRowMoved);
                    }
                }
                Fate::Straddles | Fate::Below => {
                    if (now_first, now_last) != (held.first.offset(shift), held.last.offset(shift))
                    {
                        return Err(OracleFailure::PlacementLeftScreenRows);
                    }
                    if fate == Fate::Below && !on_content(rows, buffer, held.first, Some(now_first))
                    {
                        return Err(OracleFailure::PlacementRowMoved);
                    }
                }
                Fate::Clipped(None) => return Err(OracleFailure::PlacementClipWrong),
                Fate::Clipped(Some((first, last))) => {
                    if (now_first, now_last) != (first, last) {
                        return Err(OracleFailure::PlacementClipWrong);
                    }
                    if !on_content(rows, buffer, first, Some(now_first)) {
                        return Err(OracleFailure::PlacementRowMoved);
                    }
                }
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

    /// No holders.
    const NOTHING: Holds = Holds {
        block: false,
        image_column: None,
    };

    /// The history of [`session`], and a region that is the whole screen, so
    /// that no row lies below it.
    fn full_screen_session() -> Session {
        let mut session = session(NOTHING);
        session.apply(&Op::ScrollRegion { top: 1, bottom: 4 });
        session
    }

    /// An image two rows tall on the region's last row and the status row
    /// below it.
    fn straddling_session() -> Session {
        let mut run = session(NOTHING);
        run.apply(&Op::CursorPosition { x: 0, y: 2 });
        run.apply(&Op::PlaceImage {
            columns: 1,
            rows: 2,
        });
        run
    }

    /// An image `rows` tall at the region's top row.
    fn inside_session(rows: usize) -> Session {
        let mut run = session(NOTHING);
        run.apply(&Op::CursorPosition { x: 0, y: 0 });
        run.apply(&Op::PlaceImage { columns: 1, rows });
        run
    }

    /// The screen rows (first and last, counted from the window's top) the
    /// only placement shows.
    fn screen_rows_of_only_placement(buffer: &Buffer) -> (usize, usize) {
        let placement = buffer
            .placements()
            .iter()
            .next()
            .expect("one placement is left");
        let (first, last, _) = covered(placement).expect("it is absolutely anchored");
        let window = buffer.rows().len().saturating_sub(buffer.terminal_height());
        let at = |number: RowNumber| {
            buffer.row_index_of(number).expect("its rows are retained") - window
        };
        (at(first), at(last))
    }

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
        // The whole screen is the region, so nothing is below it and the
        // placements follow their text.
        let mut run = full_screen_session();
        run.apply(&Op::CursorPosition { x: 0, y: 2 });
        run.apply(&Op::PlaceImage {
            columns: 1,
            rows: 2,
        });
        let (mut holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(1));
        assert_eq!(holders.check(&rows, remap.as_ref(), run.buffer()), Ok(()));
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
    fn a_placement_below_the_region_that_the_buffer_lost_is_found() {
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
            Err(OracleFailure::PlacementDroppedWhileVisible)
        );
    }

    #[test]
    fn a_placement_straddling_the_regions_bottom_keeps_its_screen_rows() {
        let mut run = straddling_session();
        let before = screen_rows_of_only_placement(run.buffer());
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(2));
        assert_eq!(
            screen_rows_of_only_placement(run.buffer()),
            before,
            "the unscroll leaves the straddler on its screen rows"
        );
        assert_eq!(holders.check(&rows, remap.as_ref(), run.buffer()), Ok(()));
    }

    /// An image two rows tall on the first row of a fresh screen, scrolled up
    /// one so it straddles the window's top with its origin on row 0, in a
    /// region that leaves the last row out.
    fn straddling_the_window_top_from_row_zero() -> Session {
        let mut run = Session::new(Header {
            columns: 10,
            rows: 5,
            scrollback_limit: 4,
            snapshot_spacing: 1,
        });
        run.apply(&Op::PlaceImage {
            columns: 2,
            rows: 2,
        });
        run.apply(&SCROLL);
        run.apply(&Op::ScrollRegion { top: 1, bottom: 4 });
        run
    }

    #[test]
    fn a_straddler_whose_origin_would_be_before_row_zero_may_be_gone() {
        let mut run = straddling_the_window_top_from_row_zero();
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(1));
        assert_eq!(
            run.buffer().placements().iter().count(),
            0,
            "the buffer cannot number the origin and removes the placement"
        );
        assert_eq!(holders.check(&rows, remap.as_ref(), run.buffer()), Ok(()));
    }

    #[test]
    fn a_straddler_with_a_numberable_origin_that_the_buffer_lost_is_found() {
        let mut run = straddling_the_window_top_from_row_zero();
        let (mut holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(1));
        // Claim the origin was one row lower: the shifted origin is then row
        // 0, which can be numbered, so the missing placement is a bug.
        holders.placements[0].origin = holders.placements[0].origin.offset(1);
        assert_eq!(
            holders.check(&rows, remap.as_ref(), run.buffer()),
            Err(OracleFailure::PlacementDroppedWhileVisible)
        );
    }

    #[test]
    fn a_straddler_that_moved_is_found() {
        let mut run = straddling_session();
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(2));
        // The same unscroll with the image one row tall on the status row:
        // the placement is on the bottom screen row only.
        let mut elsewhere = session(Holds {
            block: false,
            image_column: Some(0),
        });
        elsewhere.apply(&Op::Unscroll(2));
        assert_eq!(
            holders.check(&rows, remap.as_ref(), elsewhere.buffer()),
            Err(OracleFailure::PlacementLeftScreenRows)
        );
    }

    #[test]
    fn a_straddler_the_buffer_dropped_is_found() {
        let mut run = straddling_session();
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(2));
        let mut without = session(NOTHING);
        without.apply(&Op::Unscroll(2));
        assert_eq!(
            holders.check(&rows, remap.as_ref(), without.buffer()),
            Err(OracleFailure::PlacementDroppedWhileVisible)
        );
    }

    #[test]
    fn a_placement_inside_the_region_is_clipped_at_the_bottom_and_goes_when_none_is_left() {
        // Two rows tall on the region's first two rows; an unscroll of two
        // takes the region's bottom two rows out, so one row is left.
        let mut run = inside_session(2);
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(2));
        let shown = screen_rows_of_only_placement(run.buffer());
        assert_eq!(shown.1 - shown.0, 0, "one row is left");
        assert_eq!(holders.check(&rows, remap.as_ref(), run.buffer()), Ok(()));
        // A one row image on the region's last row is all in the removed band.
        let mut gone = inside_session(1);
        gone.apply(&Op::CursorPosition { x: 0, y: 2 });
        gone.apply(&Op::PlaceImage {
            columns: 1,
            rows: 1,
        });
        let (holders, rows, remap) = before_and_remap(&mut gone, &Op::Unscroll(1));
        assert_eq!(
            gone.buffer().placements().iter().count(),
            1,
            "only the image above the band is left"
        );
        assert_eq!(holders.check(&rows, remap.as_ref(), gone.buffer()), Ok(()));
    }

    #[test]
    fn a_placement_inside_the_region_that_is_not_clipped_is_found() {
        let mut run = inside_session(2);
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(2));
        // An unscroll of one takes out only the region's last row: nothing of
        // the image is cut.
        let mut loose = inside_session(2);
        loose.apply(&Op::Unscroll(1));
        assert_eq!(
            holders.check(&rows, remap.as_ref(), loose.buffer()),
            Err(OracleFailure::PlacementClipWrong)
        );
    }

    #[test]
    fn a_placement_with_no_row_left_that_the_buffer_kept_is_found() {
        let mut run = inside_session(1);
        run.apply(&Op::CursorPosition { x: 0, y: 2 });
        run.apply(&Op::PlaceImage {
            columns: 1,
            rows: 1,
        });
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(1));
        // The same state, with nothing unscrolled.
        let mut kept = inside_session(1);
        kept.apply(&Op::CursorPosition { x: 0, y: 2 });
        kept.apply(&Op::PlaceImage {
            columns: 1,
            rows: 1,
        });
        assert_eq!(
            holders.check(&rows, remap.as_ref(), kept.buffer()),
            Err(OracleFailure::PlacementClipWrong)
        );
    }

    #[test]
    fn a_placement_with_rows_left_inside_the_region_that_the_buffer_lost_is_found() {
        let mut run = inside_session(2);
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(1));
        let mut without = session(NOTHING);
        without.apply(&Op::Unscroll(1));
        assert_eq!(
            holders.check(&rows, remap.as_ref(), without.buffer()),
            Err(OracleFailure::PlacementDroppedWhileVisible)
        );
    }

    #[test]
    fn a_placement_inside_the_region_is_clipped_at_the_top_by_a_saved_line() {
        // Two rows tall on the region's first rows; a scroll saves the top
        // line into the scrollback, which cuts the image's first row.
        let mut run = inside_session(2);
        let (holders, rows, remap) = before_and_remap(&mut run, &SCROLL);
        let shown = screen_rows_of_only_placement(run.buffer());
        assert_eq!(shown, (0, 0), "the image's second row is on the top row");
        assert_eq!(holders.check(&rows, remap.as_ref(), run.buffer()), Ok(()));
        // The same image where the scroll did nothing: not cut at the top.
        let mut loose = inside_session(2);
        loose.apply(&Op::ScrollUp(0));
        assert_eq!(
            holders.check(&rows, remap.as_ref(), loose.buffer()),
            Err(OracleFailure::PlacementClipWrong)
        );
    }

    #[test]
    fn a_saved_line_that_cut_the_wrong_edge_is_found() {
        let mut run = inside_session(2);
        let (mut holders, rows, remap) = before_and_remap(&mut run, &SCROLL);
        // Claim the image sat one row lower: the expectation is then the
        // bottom row left over, which the buffer's top cut does not match.
        holders.placements[0].first = holders.placements[0].first.offset(1);
        holders.placements[0].last = holders.placements[0].last.offset(1);
        assert_eq!(
            holders.check(&rows, remap.as_ref(), run.buffer()),
            Err(OracleFailure::PlacementClipWrong)
        );
    }

    #[test]
    fn the_splice_is_read_from_the_translation_and_the_rows() {
        let mut run = inside_session(1);
        let _ = run.take_remap();
        let rows = Oracles::capture_numbered(run.buffer());
        let height = run.buffer().terminal_height();
        run.apply(&Op::Unscroll(2));
        let remap = run.take_remap().expect("the unscroll recorded a splice");
        let removal = Splice::read(&rows, &remap, height);
        assert!(
            matches!(removal.shape, SpliceShape::Removal { at, band_end }
                if band_end.get() - at.get() == 2),
            "two rows removed from the region's bottom"
        );
        let rows = Oracles::capture_numbered(run.buffer());
        run.apply(&Op::ScrollUp(2));
        let remap = run.take_remap().expect("the scroll recorded a splice");
        let insertion = Splice::read(&rows, &remap, height);
        assert!(
            matches!(insertion.shape, SpliceShape::Insertion { inserted: 2, .. }),
            "two rows put in below the region"
        );
        assert_eq!(
            Splice::read(&rows, &ReflowRemap::default(), height)
                .fate(RowNumber::new(0), RowNumber::new(1)),
            Fate::FollowsText
        );
    }

    #[test]
    fn each_fate_follows_the_rule() {
        let number = RowNumber::new;
        // The window starts at row 10; the region ends before row 14; the
        // unscroll took out rows 12 and 13.
        let removal = Splice {
            old_window: number(10),
            shape: SpliceShape::Removal {
                at: number(12),
                band_end: number(14),
            },
        };
        let fate = |splice: &Splice, first, last| splice.fate(number(first), number(last));
        assert_eq!(fate(&removal, 7, 9), Fate::FollowsText, "scrollback");
        assert_eq!(fate(&removal, 8, 10), Fate::Straddles, "window top");
        assert_eq!(fate(&removal, 13, 14), Fate::Straddles, "bottom edge");
        assert_eq!(fate(&removal, 14, 15), Fate::Below);
        assert_eq!(
            fate(&removal, 10, 11),
            Fate::Clipped(Some((number(10), number(11)))),
            "above the band, nothing cut"
        );
        assert_eq!(
            fate(&removal, 11, 13),
            Fate::Clipped(Some((number(11), number(11)))),
            "cut at the bottom"
        );
        assert_eq!(fate(&removal, 12, 13), Fate::Clipped(None), "all cut");
        // A saved line: two rows put in at row 14, so the region's first two
        // rows leave through the top.
        let insertion = Splice {
            old_window: number(10),
            shape: SpliceShape::Insertion {
                band_end: number(14),
                inserted: 2,
            },
        };
        assert_eq!(fate(&insertion, 7, 9), Fate::FollowsText);
        assert_eq!(fate(&insertion, 9, 10), Fate::Straddles);
        assert_eq!(fate(&insertion, 14, 14), Fate::Below);
        assert_eq!(
            fate(&insertion, 11, 13),
            Fate::Clipped(Some((number(12), number(13)))),
            "cut at the top"
        );
        assert_eq!(
            fate(&insertion, 12, 13),
            Fate::Clipped(Some((number(12), number(13))))
        );
        assert_eq!(fate(&insertion, 10, 11), Fate::Clipped(None), "all cut");
    }

    #[test]
    fn a_placement_that_follows_its_text_and_was_lost_is_found() {
        // Nothing is below the region, so the unscroll leaves the placement
        // on its text; a buffer that lost it is wrong.
        let mut run = full_screen_session();
        run.apply(&Op::CursorPosition { x: 0, y: 2 });
        run.apply(&Op::PlaceImage {
            columns: 1,
            rows: 2,
        });
        let (holders, rows, remap) = before_and_remap(&mut run, &Op::Unscroll(1));
        let mut without = full_screen_session();
        without.apply(&Op::Unscroll(1));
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
