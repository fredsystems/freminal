// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Drawing text sizing blocks (the kitty text sizing protocol) into the grid.
//!
//! A block is a rectangle of cells that the protocol treats as one glyph, one
//! row or several rows tall. This module places blocks: it applies the
//! protocol's wrapping rules (a block that does not fit on the line either
//! wraps to the next line or, with autowrap off, backs up from the margin), the
//! rule for a block that reaches below the bottom of the screen or region (the
//! region scrolls up to make room), the insert-mode rule, and the cursor
//! advance.
//!
//! The rules for writing over and beside a block that is more than one row tall
//! live here too, because they need to look at rows other than the one being
//! written:
//!
//! - writing a cell of such a block's top row blanks the block on every row
//!   (the top-left cell erases it, any other cell turns it into spaces);
//! - writing where a lower row of such a block is moves the cursor past the
//!   block's cells on that row first, whatever autowrap says.
//!
//! A block one row tall is cleaned up by the row, in the one place every
//! overwritten cell passes through (`Row::cleanup_wide_overwrite`), so ordinary
//! text and blocks share those rules. A row only pays for the tall-block rules
//! once it has held a tall block (`RowBlocks`), so text on a screen that never
//! saw one takes the same path as before.

use std::{collections::HashSet, ops::Range};

use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cell_width::WidthSource,
    format_tag::FormatTag,
    modes::{decawm::Decawm, declrmm::Declrmm, irm::Irm},
    tchar::TChar,
    text_sizing::{MulticellGeometry, TextSizing},
    unicode_cells::Cluster,
};

use crate::{
    cell::Cell,
    row::{BlockContact, Row, RowBlocks, RowJoin, RowOrigin},
};

use super::{
    Buffer, WrapLanding, WrappedLine, drawn_over_last_columns, images::IndexDirection,
    text_col_span,
};

/// One block of a text sizing sequence, before it has a position: its text and
/// its width in cells (before scaling).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MulticellBlock {
    /// The text the block's top-left cell holds.
    pub text: TChar,
    /// The block's width in cells before scaling, 1 to 7.
    pub width: u8,
    /// Whether the sequence named the width (`Explicit`) or it came from the
    /// text (`Natural`).
    pub source: WidthSource,
}

/// How a row of text that overflows the line is wrapped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WrapRule {
    /// As DECAWM says: with autowrap set the text wraps, with it reset the text
    /// is drawn over the last columns.
    Decawm,
    /// To the start of the next line, whatever DECAWM says. Text that was moved
    /// past a block and has too little room left on the line is wrapped this
    /// way. It carries how much of the line being left was written.
    Forced(WrappedLine),
}

impl WrapRule {
    /// What a wrap taken at column `col` leaves behind it, the wrap leaving
    /// the line from `source_col`. Text moved past a block says so itself: it
    /// is at the line's end though it may not have written up to there.
    pub(super) const fn line_left(self, col: usize, source_col: usize) -> WrappedLine {
        match self {
            Self::Decawm => WrappedLine::written_up_to(col, source_col),
            Self::Forced(left) => left,
        }
    }
}

/// Where ordinary text must stop and resume because of a block that reaches
/// into the row from above.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LowerRowSkip {
    /// How many clusters are written before the cursor moves past the block.
    pub(super) prefix_len: usize,
    /// The column after the block's right edge, where the text resumes.
    pub(super) resume_col: usize,
}

/// Whether a block reaches across the boundary above or below a row
/// (see `Buffer::boundary_above` and `Buffer::boundary_below`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockBoundary {
    Crossed,
    Clear,
}

/// What blanking a block does to the cells it takes apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockBlanking {
    /// Every cell becomes a blank with the erase tag (the current background).
    Erase,
    /// Every cell becomes a space and keeps its own tag.
    Spaces,
}

/// Where the lines a scroll throws out of its region go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LinesLeave {
    /// Into the scrollback when the region is the whole screen (a scroll up),
    /// where a block is kept intact; otherwise they are discarded.
    ToHistory,
    /// They are discarded (IL and DL).
    Discarded,
}

/// Which way an editing control moves the cells to the right of its cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CellShift {
    /// ICH: the cells move right, and the ones that pass the limit are lost.
    Right,
    /// DCH: the cells move left into the gap.
    Left,
}

/// A block more than one row tall that a write meets, found on one row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TallBlockHit {
    /// The row the cell that was met is on.
    at_row: usize,
    /// The column of the block's left edge.
    start_col: usize,
    /// The geometry of the cell that was met.
    geometry: MulticellGeometry,
    /// What a write over that cell does to the block.
    blanking: BlockBlanking,
}

/// Where the top row of a block lands once the line's fit rules are applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BlockFit {
    row_idx: usize,
    col: usize,
    wrap_start_col: usize,
}

/// Whether a block's top row can be put on a given row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockVerdict {
    /// The block is drawn there.
    Placeable,
    /// The block is discarded there: taller than its region, or across a DECDWL
    /// or DECDHL row.
    Refused,
}

/// Whether a block that reaches below its region can make room by scrolling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollRoom {
    /// The cursor is inside the scroll region: it scrolls up.
    Region,
    /// The cursor is outside the region: there is nothing to scroll.
    NoScroll,
}

// Passes `place_multicell_block` has made on this thread, so a test can bound
// the work of a call without timing it.
#[cfg(test)]
thread_local! {
    static PLACEMENT_PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether placing a block may have moved what the rows hold: a position the
/// block tried before is then no longer the same place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenMotion {
    /// The rows of the screen may have scrolled or been added.
    Scrolled,
    /// Nothing was shifted.
    Still,
}

/// How far down a block placed on a row may reach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct BlockRoom {
    /// The buffer index of the last row the block may cover without scrolling:
    /// the bottom margin of the region the row is in, or the last screen row
    /// when the row is outside the region.
    bottom_idx: usize,
    /// How many rows tall a block may be: the region's height, or the screen's.
    region_rows: usize,
    scroll: ScrollRoom,
}

/// The column after the right edge of the first lower-row cell of a block in
/// `cols` of `cells`: where to resume to get past that block. `None` when no
/// cell in `cols` is a lower-row cell.
///
/// `rows_above` is how many rows of the write that covers `cols` lie above this
/// row (0 for text, which is one row). A block whose top row is among those rows
/// is not skipped: the write covers its top row too, which replaces the block.
fn lower_row_block_end(cells: &[Cell], cols: Range<usize>, rows_above: usize) -> Option<usize> {
    cols.into_iter().find_map(|col| {
        let geometry = cells.get(col).and_then(Cell::multicell)?;
        (usize::from(geometry.dy()) > rows_above)
            .then(|| col.saturating_sub(usize::from(geometry.dx())) + geometry.columns())
    })
}

impl Buffer {
    /// Draw `blocks` at the cursor, one after another, as one text sizing
    /// sequence.
    ///
    /// Each block is placed like a wide character is: it must fit on the line
    /// (see `Buffer::wrap_bounds_at`), and a block wider than the whole line is
    /// discarded. When it does not fit in what is left of the line, then with
    /// DECAWM set it is drawn at the start of the next line, which is entered
    /// as a soft wrap (scrolling if need be); with DECAWM reset the cursor
    /// first moves back so that the block ends at the right margin, and the
    /// block overwrites what is there.
    ///
    /// A block taller than the scroll region the cursor is in (the screen,
    /// outside a partial region), or on or across a DECDWL or DECDHL row, is
    /// discarded. A block that fits but would reach below the bottom of its
    /// region scrolls the region up by the missing rows first, as line feeds at
    /// the bottom margin would, and is drawn with its top row on the cursor's
    /// row after that. A block that would cover a lower-row cell of an existing
    /// block moves the cursor past that block first, to the next line if too
    /// little room is left, whatever DECAWM says.
    ///
    /// In insert mode the block's columns are opened first on every row it
    /// covers, as ICH opens them. The cursor ends on the block's top row, the
    /// width of the block to the right of where it started, and is in the
    /// pending-wrap state when that is the end of the line.
    pub fn insert_multicells(
        &mut self,
        sizing: TextSizing,
        blocks: &[MulticellBlock],
        insert_mode: Irm,
    ) {
        self.open_first_row();

        // One budget of passes past blocks for the whole call, so a crafted run
        // of blocks that all walk the same wall pays for it once, not once per
        // block; see `place_multicell_block`.
        let mut skips_left = self
            .width
            .saturating_add(1)
            .saturating_mul(self.height.saturating_add(1));
        for block in blocks {
            if skips_left == 0 {
                break;
            }
            self.place_multicell_block(sizing, *block, insert_mode, &mut skips_left);
        }
        // PTY always at scroll_offset=0; return value is always 0 here.
        let _ = self.enforce_scrollback_limit(0);
    }

    /// The first write into row 0 turns it into a real logical line, whether
    /// the write is text or a block.
    pub(super) fn open_first_row(&mut self) {
        if self.cursor.pos.y == 0 && self.rows[0].origin == RowOrigin::ScrollFill {
            let row = &mut self.rows[0];
            row.origin = RowOrigin::HardBreak;
            row.join = RowJoin::NewLogicalLine;
        }
    }

    /// Place one block; see [`Buffer::insert_multicells`].
    ///
    /// Each pass either places the block or moves the cursor past a block that
    /// is in the way, to the right or to a later line. Passes that move past a
    /// block are the only ones that can repeat, and they are bounded twice:
    /// each spends one of `skips_left`, which `insert_multicells` sets to the
    /// number of cells on the screen plus a line for the whole call; and a pass
    /// that comes back to a position this block already tried, with no scroll
    /// since, would repeat for ever, so the block is discarded at once. Every
    /// other pass places the block or discards it.
    fn place_multicell_block(
        &mut self,
        sizing: TextSizing,
        block: MulticellBlock,
        irm: Irm,
        skips_left: &mut usize,
    ) {
        let Some(origin) = MulticellGeometry::origin(sizing, block.width) else {
            return;
        };
        let (columns, rows) = (origin.columns(), origin.rows());
        if rows > self.block_room(self.cursor.pos.y).region_rows {
            return;
        }

        // Positions of the top-left cell tried since the screen last scrolled.
        let mut tried: HashSet<(usize, usize)> = HashSet::new();
        // The column the line started at where the block started, as text
        // takes it: fixed until a wrap, which lands on the left margin.
        let mut line_col = self.cursor.pos.x;
        loop {
            #[cfg(test)]
            PLACEMENT_PASSES.with(|passes| passes.set(passes.get() + 1));
            let Some(fit) = self.fit_block_top(columns, rows, &mut line_col) else {
                return;
            };
            self.push_missing_insert_row(fit.row_idx, fit.col, fit.wrap_start_col);
            let Some((top, room)) = self.make_room_below(fit.row_idx, rows) else {
                return;
            };
            if room == ScreenMotion::Scrolled {
                tried.clear();
            }
            let Some(resume) = self.block_lower_row_end(top, rows, fit.col, columns) else {
                self.draw_block(top, fit.col, origin, block, irm);
                return;
            };
            if !tried.insert((top, fit.col)) || *skips_left == 0 {
                return;
            }
            *skips_left = skips_left.saturating_sub(1);
            match self.skip_past_block(top, resume, columns, &mut line_col) {
                None => return,
                Some(ScreenMotion::Scrolled) => tried.clear(),
                Some(ScreenMotion::Still) => {}
            }
        }
    }

    /// Apply the line's fit rules to a block of `columns` by `rows` at the
    /// cursor: where its top row lands, after any wrap or back-up. `None` when
    /// the block is discarded: wider than the line, or on or across a DECDWL or
    /// DECDHL row when taller than one row.
    fn fit_block_top(
        &mut self,
        columns: usize,
        rows: usize,
        line_col: &mut usize,
    ) -> Option<BlockFit> {
        let mut row_idx = self.cursor.pos.y;
        let line_width = self.row_line_width(row_idx);
        if rows > 1 && line_width.is_double_width() {
            return None;
        }
        let (wrap_col, wrap_start_col) = self.line_bounds(line_width, *line_col);
        let limit = wrap_col.min(self.width);
        // A cursor holding a pending wrap starts the block at the line's end,
        // where it wraps; with DECAWM off it starts at the cursor.
        let mut col = self.first_insert_column(row_idx);
        if self.has_no_room_at_cursor(row_idx) {
            self.settle_wrap();
            return None;
        }
        if columns > self.fresh_span_of(wrap_col, wrap_start_col) {
            return None;
        }

        if col + columns > limit {
            if self.wrap_enabled == Decawm::NoAutoWrap {
                // Back up from the margin; the block overwrites what is there.
                col = limit - columns;
            } else {
                // Wrap only if the block fits the row the wrap lands on, so a
                // block no row can hold adds no blank line.
                let source_col = self.wrap_source_column(wrap_col);
                // Short of the margin, the block leaves columns unused.
                let left = WrappedLine::written_up_to(col, limit);
                // The wrap moves the cursor, scrolls or pushes a row, so the
                // block must be known to fit where it lands before anything
                // runs, the consumed wrap of a line with no room included. A
                // wrap onto a fresh row lands on a single-width row in the
                // same region, and nothing above it is reached.
                if let WrapLanding::Existing(landing) = self.wrap_landing_row(row_idx, source_col)
                    && self.block_verdict_at(landing, rows) == BlockVerdict::Refused
                {
                    return None;
                }
                let landing_span = self.landing_row_span_for_wrap(row_idx, source_col);
                if columns > landing_span {
                    self.wrap_onto_a_line_with_no_room(
                        row_idx,
                        wrap_start_col,
                        (source_col, left),
                        landing_span,
                    );
                    return None;
                }
                row_idx =
                    self.advance_row_for_wrap_leaving(row_idx, wrap_start_col, source_col, left);
                col = wrap_start_col;
                *line_col = wrap_start_col;
            }
        }
        Some(BlockFit {
            row_idx,
            col,
            wrap_start_col,
        })
    }

    /// How far down a block with its top row on `row_idx` may reach.
    fn block_room(&self, row_idx: usize) -> BlockRoom {
        let start = self.visible_window_start(0);
        let screen_row = row_idx.saturating_sub(start);
        if (self.scroll_region_top..=self.scroll_region_bottom).contains(&screen_row) {
            BlockRoom {
                bottom_idx: start + self.scroll_region_bottom,
                region_rows: self.scroll_region_bottom - self.scroll_region_top + 1,
                scroll: ScrollRoom::Region,
            }
        } else {
            BlockRoom {
                bottom_idx: start + self.height.saturating_sub(1),
                region_rows: self.height,
                scroll: ScrollRoom::NoScroll,
            }
        }
    }

    /// Make room for a block `rows` tall with its top row on `row_idx`: scroll
    /// the region up by the number of rows that would reach past its bottom,
    /// and make sure every row the block covers exists. Returns the buffer
    /// index its top row is on afterwards, which is `row_idx` moved up by the
    /// rows scrolled. `None` when the block is discarded: taller than the
    /// region, or across a DECDWL or DECDHL row.
    ///
    /// Outside the scroll region nothing scrolls: a block that reaches past the
    /// bottom of the screen is moved up instead.
    fn make_room_below(&mut self, row_idx: usize, rows: usize) -> Option<(usize, ScreenMotion)> {
        if self.block_verdict_at(row_idx, rows) == BlockVerdict::Refused {
            return None;
        }
        let room = self.block_room(row_idx);

        let missing = (row_idx + rows - 1).saturating_sub(room.bottom_idx);
        let top = if missing == 0 {
            row_idx
        } else {
            self.scroll_for_block(row_idx, room, missing)?
        };
        let motion = if missing > 0 && room.scroll == ScrollRoom::Region {
            ScreenMotion::Scrolled
        } else {
            ScreenMotion::Still
        };
        while self.rows.len() < top + rows {
            self.push_row(RowOrigin::HardBreak, RowJoin::NewLogicalLine);
        }
        Some((top, motion))
    }

    /// Whether a block `rows` tall with its top row on `row_idx` is discarded:
    /// taller than the region it is in, or across a DECDWL or DECDHL row.
    /// Reads only, so a caller can decide before it moves anything.
    fn block_verdict_at(&self, row_idx: usize, rows: usize) -> BlockVerdict {
        let room = self.block_room(row_idx);
        if rows > room.region_rows {
            return BlockVerdict::Refused;
        }
        if rows > 1 {
            // Every row the block ends up on, checked before anything moves:
            // outside the scroll region a block that reaches past the bottom is
            // moved up, so its rows start above `row_idx`. In the region, whole
            // rows scroll up with their widths, so `row_idx..` is the extent; a
            // scroll confined to the left and right margins moves only cells,
            // each destination row keeps its own width, and the extent is the
            // rows the block lands on.
            let moved_up = (row_idx + rows - 1).saturating_sub(room.bottom_idx);
            let (first, last) = match room.scroll {
                ScrollRoom::Region if !self.scroll_keeps_row_widths() => {
                    (row_idx, (row_idx + rows - 1).min(room.bottom_idx))
                }
                ScrollRoom::Region | ScrollRoom::NoScroll => {
                    let first = row_idx.saturating_sub(moved_up);
                    (first, first + rows - 1)
                }
            };
            if (first..=last).any(|idx| self.row_is_double_width(idx)) {
                return BlockVerdict::Refused;
            }
        }
        BlockVerdict::Placeable
    }

    /// Whether the scroll that line feeds at the bottom margin make moves only
    /// the cells between the left and right margins, so every row keeps its own
    /// width (DECDWL, DECDHL) instead of moving with its cells. DECLRMM
    /// margins narrower than the screen confine the scroll, whatever the region
    /// is; a scroll that pushes a whole row into the scrollback never has such
    /// margins.
    fn scroll_keeps_row_widths(&self) -> bool {
        self.declrmm_margins_are_partial()
    }

    /// Scroll the region the block is in up by `missing` rows, as that many line
    /// feeds at the bottom margin would (the rows that leave a primary-screen
    /// region whose top margin is the first row go to the scrollback), and
    /// return the buffer index the block's top row, which was on `row_idx`, is
    /// on afterwards. The cursor column is kept.
    fn scroll_for_block(
        &mut self,
        row_idx: usize,
        room: BlockRoom,
        missing: usize,
    ) -> Option<usize> {
        match room.scroll {
            ScrollRoom::NoScroll => row_idx.checked_sub(missing),
            ScrollRoom::Region => {
                if self.kind == BufferType::Primary {
                    // A screen that is still filling has no rows to scroll yet.
                    while self.rows.len() < self.height {
                        self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
                    }
                }
                // The block is inside the region and fits it, so the screen row
                // it lands on stays inside the region.
                let start = self.visible_window_start(0);
                let new_screen_row = row_idx.checked_sub(start)?.checked_sub(missing)?;

                let (column, wrap) = (self.cursor.pos.x, self.wrap_state);
                self.cursor.pos.y = start + self.scroll_region_bottom;
                for _ in 0..missing {
                    self.handle_ind();
                }
                self.cursor.pos.x = column;
                self.wrap_state = wrap;
                Some(self.visible_window_start(0) + new_screen_row)
            }
        }
    }

    /// The column after the right edge of the first lower-row cell of an
    /// existing block that a block of `columns` by `rows` with its top-left at
    /// (`top`, `col`) would cover, if there is one.
    ///
    /// An existing block whose top row the new block also covers is not
    /// counted: writing over a block's top row replaces the block, and only a
    /// write that reaches a block below its top row has to move past it.
    fn block_lower_row_end(
        &self,
        top: usize,
        rows: usize,
        col: usize,
        columns: usize,
    ) -> Option<usize> {
        (top..top + rows).find_map(|row_idx| {
            let row = self.rows.get(row_idx)?;
            if row.blocks() != RowBlocks::Tall {
                return None;
            }
            lower_row_block_end(row.cells(), col..col + columns, row_idx - top)
        })
    }

    /// When the line a wrap lands on has no room at all, take the wrap anyway
    /// and drop what was to follow, as xterm's `dotext` does: the pending wrap
    /// is consumed before the lack of room is found, so the cursor ends on the
    /// landing row at the wrap start column. A line with some room that is too
    /// narrow for the block leaves the cursor alone.
    fn wrap_onto_a_line_with_no_room(
        &mut self,
        row_idx: usize,
        wrap_start_col: usize,
        (wrap_col, left): (usize, WrappedLine),
        landing_span: usize,
    ) {
        if landing_span == 0 {
            self.advance_row_for_wrap_leaving(row_idx, wrap_start_col, wrap_col, left);
        }
    }

    /// Move the cursor on `row_idx` to `resume`, past a block that is in the
    /// way of one of `columns` columns. When too little room is left on the
    /// line, it goes to the start of the next line instead, whatever DECAWM
    /// says. `None` when the block cannot be placed on that line; otherwise
    /// whether the move may have shifted the rows.
    fn skip_past_block(
        &mut self,
        row_idx: usize,
        resume: usize,
        columns: usize,
        line_col: &mut usize,
    ) -> Option<ScreenMotion> {
        let (wrap_col, wrap_start_col) = self.line_bounds(self.row_line_width(row_idx), *line_col);
        self.leave_cursor_after_write(row_idx, resume, wrap_col);
        if resume + columns <= wrap_col.min(self.width) {
            return Some(ScreenMotion::Still);
        }
        // The block in the way may end short of the line's end.
        let left = WrappedLine::written_up_to(resume, wrap_col.min(self.width));
        let landing_span = self.landing_row_span_for_wrap(row_idx, wrap_col);
        if columns > landing_span {
            self.wrap_onto_a_line_with_no_room(
                row_idx,
                wrap_start_col,
                (wrap_col, left),
                landing_span,
            );
            return None;
        }
        // A wrap onto a fresh row pushes or scrolls; one onto an existing row
        // only moves the cursor.
        let motion = match self.wrap_landing_row(row_idx, wrap_col) {
            WrapLanding::Fresh => ScreenMotion::Scrolled,
            WrapLanding::Existing(_) => ScreenMotion::Still,
        };
        self.advance_row_for_wrap_leaving(row_idx, wrap_start_col, wrap_col, left);
        *line_col = wrap_start_col;
        Some(motion)
    }

    /// Write a block whose top row is on `top`, at `col`, once its place is
    /// settled: open the columns in insert mode, take apart what it lands on,
    /// write every row and move the cursor past it.
    fn draw_block(
        &mut self,
        top: usize,
        col: usize,
        origin: MulticellGeometry,
        block: MulticellBlock,
        irm: Irm,
    ) {
        let (columns, rows) = (origin.columns(), origin.rows());
        // Every row must be able to hold the block before any is written, so a
        // block is never drawn in part.
        let fits = (top..top + rows).all(|row_idx| {
            self.rows
                .get(row_idx)
                .is_some_and(|row| col + columns <= row.width())
        });
        if !fits {
            return;
        }
        self.cursor.pos.x = col;
        self.cursor.pos.y = top;
        self.settle_wrap();

        if irm.is_insert() {
            self.open_columns_for_block(top, rows, columns);
        }

        for row_idx in top..top + rows {
            self.clear_images_overwritten_by_text(row_idx, col, columns);
            self.tear_tall_blocks(row_idx, col..col + columns);
        }

        let tag = self.current_tag.clone();
        for offset in 0..rows {
            let Some(row_origin) = u8::try_from(offset)
                .ok()
                .and_then(|dy| origin.with_offset(0, dy))
            else {
                return;
            };
            if !self.rows[top + offset].place_multicell_block(
                col,
                block.text,
                row_origin,
                &tag,
                block.source,
            ) {
                return;
            }
        }
        let line_end = self.line_end_at(top, col);
        self.leave_cursor_after_write(top, col + columns, line_end);
    }

    /// Open `columns` blank cells at the cursor column on each of the `rows`
    /// rows from `top`, as ICH opens them (ICH erases the blocks the opening
    /// tears first). The cursor is left where it was.
    fn open_columns_for_block(&mut self, top: usize, rows: usize, columns: usize) {
        let cursor = self.cursor.pos;
        for row_idx in top..top + rows {
            self.cursor.pos.y = row_idx;
            self.insert_spaces(columns);
        }
        self.cursor.pos = cursor;
    }

    /// Erase the blocks an ICH or DCH of `n` cells at (`row_idx`, `col`),
    /// shifting cells in `[col, right_limit)` the way `shift` says, would tear,
    /// before the cells are shifted:
    ///
    /// - every block more than one row tall that meets the row at `col` or
    ///   beyond (up to `right_limit`), on all the rows it covers;
    /// - a block one row tall that the cut at `col` falls inside; and, for a
    ///   deletion only, one that the cut after the last cell deleted
    ///   (`col + n - 1`) falls inside (an insertion opens no such cut: the
    ///   cells after `col` move together);
    /// - a block one row tall that has cells on both sides of `right_limit`,
    ///   when that is a margin;
    /// - for an insertion, a block one row tall that is only partly pushed past
    ///   `right_limit`.
    ///
    /// Each blank takes `erase_tag` (the current background). A block that is
    /// pushed out whole, deleted whole or moved intact is left to the shift. A
    /// row that holds no block costs a few cell reads.
    #[inline]
    pub(in crate::buffer) fn erase_blocks_for_shift(
        &mut self,
        row_idx: usize,
        col: usize,
        n: usize,
        right_limit: usize,
        shift: CellShift,
        erase_tag: &FormatTag,
    ) {
        // Most rows hold no block: one comparison settles them.
        if self.rows.get(row_idx).map(Row::blocks) == Some(RowBlocks::Absent) {
            return;
        }
        let limit = right_limit.min(self.width);
        if n == 0 || col >= limit {
            return;
        }
        if self.shift_meets_blocks(row_idx, col, n, limit, shift) == BlockContact::Met {
            self.erase_blocks_met_by_shift(row_idx, col, n, limit, shift, erase_tag);
        }
    }

    /// Whether a shift of `n` cells at `col` of `row_idx`, within `limit`, may
    /// tear a block (see [`Buffer::erase_blocks_for_shift`]). Reads a few cells
    /// and never writes.
    #[inline]
    fn shift_meets_blocks(
        &self,
        row_idx: usize,
        col: usize,
        n: usize,
        limit: usize,
        shift: CellShift,
    ) -> BlockContact {
        let Some(row) = self.rows.get(row_idx) else {
            return BlockContact::Clear;
        };
        match row.blocks() {
            RowBlocks::Absent => return BlockContact::Clear,
            RowBlocks::Tall => return BlockContact::Met,
            RowBlocks::SingleRow => {}
        }
        let last = col.saturating_add(n - 1).min(limit - 1);
        if row.block_at_either(col, last) == BlockContact::Met {
            return BlockContact::Met;
        }
        if limit < self.width && row.block_in(limit..limit + 1) == BlockContact::Met {
            return BlockContact::Met;
        }
        match shift {
            CellShift::Right => row.block_in(col.max(limit.saturating_sub(n))..limit),
            CellShift::Left => BlockContact::Clear,
        }
    }

    #[cold]
    #[inline(never)]
    fn erase_blocks_met_by_shift(
        &mut self,
        row_idx: usize,
        col: usize,
        n: usize,
        limit: usize,
        shift: CellShift,
        erase_tag: &FormatTag,
    ) {
        self.erase_tall_blocks_found_in(row_idx, col..limit);
        let is_margin = limit < self.width;
        let Some(row) = self.rows.get_mut(row_idx) else {
            return;
        };
        match shift {
            // Opening cells cuts only before `col`: the cells after it move
            // whole, so a block that starts at `col` is moved intact.
            CellShift::Right => row.blank_block_across(col, erase_tag),
            // Deleting cuts before `col` and after the last cell deleted.
            CellShift::Left => {
                let last = col.saturating_add(n - 1).min(limit - 1);
                row.blank_blocks_split_at(col, last, erase_tag);
            }
        }
        if is_margin {
            row.blank_block_across(limit, erase_tag);
        }
        if shift == CellShift::Right {
            row.blank_blocks_pushed_past(col, n, limit, erase_tag);
        }
    }

    /// Erase the blocks that intersect the cells `cols` of `row_idx`, before an
    /// erase of those cells (ECH, EL): each is erased whole, a block more than
    /// one row tall on every row it covers. Each blank takes `erase_tag` (the
    /// current background). A row that holds no block costs a few cell reads.
    #[inline]
    pub(in crate::buffer) fn erase_blocks_in_range(
        &mut self,
        row_idx: usize,
        cols: Range<usize>,
        erase_tag: &FormatTag,
    ) {
        // Most rows hold no block: one comparison settles them.
        let Some(blocks) = self.rows.get(row_idx).map(Row::blocks) else {
            return;
        };
        if blocks == RowBlocks::Absent {
            return;
        }
        let end = cols.end.min(self.width);
        if cols.start >= end {
            return;
        }
        let clear = blocks == RowBlocks::SingleRow
            && self
                .rows
                .get(row_idx)
                .is_some_and(|row| row.block_at_either(cols.start, end - 1) == BlockContact::Clear);
        if !clear {
            self.erase_blocks_met_in_range(row_idx, cols.start..end, erase_tag);
        }
    }

    #[cold]
    #[inline(never)]
    fn erase_blocks_met_in_range(
        &mut self,
        row_idx: usize,
        cols: Range<usize>,
        erase_tag: &FormatTag,
    ) {
        let (start, end) = (cols.start, cols.end);
        self.erase_tall_blocks_found_in(row_idx, cols);
        if let Some(row) = self.rows.get_mut(row_idx) {
            row.blank_blocks_split_at(start, end - 1, erase_tag);
        }
    }

    /// Erase whole, on every row they cover (rows in the scrollback included),
    /// the blocks more than one row tall that have a cell in `cols` of
    /// `row_idx`.
    fn erase_tall_blocks_found_in(&mut self, row_idx: usize, cols: Range<usize>) {
        for hit in self.tall_block_hits(row_idx, cols) {
            self.erase_tall_block_whole(hit);
        }
    }

    /// The blocks more than one row tall that have a cell in `cols` of
    /// `row_idx`, each once. Empty, without looking at the cells, for a row that
    /// never held one.
    fn tall_block_hits(&self, row_idx: usize, cols: Range<usize>) -> Vec<TallBlockHit> {
        let mut hits: Vec<TallBlockHit> = Vec::new();
        let Some(row) = self.rows.get(row_idx) else {
            return hits;
        };
        if row.blocks() != RowBlocks::Tall {
            return hits;
        }
        let cells = row.cells();
        for col in cols {
            let Some(geometry) = cells.get(col).and_then(Cell::multicell) else {
                continue;
            };
            if geometry.rows() < 2 {
                continue;
            }
            let start_col = col.saturating_sub(usize::from(geometry.dx()));
            if hits.iter().any(|hit| hit.start_col == start_col) {
                continue;
            }
            let blanking = if geometry.is_origin() {
                BlockBlanking::Erase
            } else {
                BlockBlanking::Spaces
            };
            hits.push(TallBlockHit {
                at_row: row_idx,
                start_col,
                geometry,
                blanking,
            });
        }
        hits
    }

    /// Erase the whole of the block `hit` met, on every row it covers, rows in
    /// the scrollback included (decompressed first). A row above the first one
    /// the buffer holds (the block's top was evicted) is skipped. Rows of the
    /// scrollback the block does not cover are untouched. No soft wrap changes:
    /// an erase ends wraps only on the rows its sequence clears itself.
    fn erase_tall_block_whole(&mut self, hit: TallBlockHit) {
        self.blank_tall_block_from(hit, BlockBlanking::Erase, 0);
    }

    /// Blank the whole of the block `hit` met, on every row it covers from
    /// `first_row` down: rows above `first_row` are left as they are. A
    /// caller about to bring scrollback rows onto the screen passes the first
    /// of them, so a block reaching into those rows is erased there too
    /// instead of leaving a stub of itself on the screen. Every other caller
    /// passes 0, so every row the block covers goes, scrollback included.
    fn blank_tall_block_from(
        &mut self,
        hit: TallBlockHit,
        blanking: BlockBlanking,
        first_row: usize,
    ) {
        let erase_tag = self.erase_tag();
        let tag = match blanking {
            BlockBlanking::Erase => Some(&erase_tag),
            BlockBlanking::Spaces => None,
        };
        for offset in 0..hit.geometry.rows() {
            let Some(row_idx) = (hit.at_row + offset).checked_sub(usize::from(hit.geometry.dy()))
            else {
                continue;
            };
            if row_idx >= self.rows.len() {
                break;
            }
            if row_idx < first_row {
                continue;
            }
            let Some(row_geometry) = u8::try_from(offset)
                .ok()
                .and_then(|dy| hit.geometry.with_offset(0, dy))
            else {
                continue;
            };
            self.ensure_decompressed(row_idx..row_idx + 1);
            self.rows[row_idx].blank_block_row(hit.start_col, row_geometry, tag);
        }
    }

    /// Erase, whole, every block more than one row tall that has a cell in
    /// `rows`, before those rows are taken out of the grid. Rows from
    /// `first_row` down are edited, where `first_row` is the first scrollback
    /// row the removal brings onto the screen; a block that reaches up into
    /// scrollback rows above it is erased there too, after those rows are
    /// decompressed, so no stub of it is left. A row that never held a tall
    /// block costs one comparison.
    pub(in crate::buffer) fn erase_blocks_met_by_removed_rows(
        &mut self,
        rows: Range<usize>,
        first_row: usize,
    ) {
        let mut topmost: Option<usize> = None;
        for row_idx in rows.clone() {
            for hit in self.tall_block_hits(row_idx, 0..self.width) {
                let top = hit.at_row.saturating_sub(usize::from(hit.geometry.dy()));
                topmost = Some(topmost.map_or(top, |found| found.min(top)));
            }
        }
        let Some(topmost) = topmost else {
            return;
        };
        let first_row = first_row.min(topmost);
        self.ensure_decompressed(first_row..rows.start);
        for row_idx in rows {
            for hit in self.tall_block_hits(row_idx, 0..self.width) {
                self.blank_tall_block_from(hit, BlockBlanking::Erase, first_row);
            }
        }
    }

    /// Erase, whole, every block more than one row tall that has rows on both
    /// sides of the seam between the rows `seam - 1` and `seam`, before the
    /// two are parted: by rows put in at `seam`, or by dropping the rows above
    /// it. Either would cut the block in two. The block goes on every row it
    /// covers, rows in the scrollback included.
    pub(in crate::buffer) fn erase_blocks_crossing_seam(&mut self, seam: usize) {
        let above_is_tall = seam
            .checked_sub(1)
            .and_then(|above| self.rows.get(above))
            .is_some_and(|row| row.blocks() == RowBlocks::Tall);
        if !above_is_tall {
            return;
        }
        // The seam row's cells are read next, and it can be a compressed row.
        self.restore_tall_neighbour(seam);
        let hits = self.tall_block_hits(seam, 0..self.width);
        if !hits.is_empty() {
            self.restore_tall_neighbour(seam - 1);
        }
        for hit in hits {
            if self.boundary_above(hit) == BlockBoundary::Crossed {
                self.erase_tall_block_whole(hit);
            }
        }
    }

    /// Restore row `row_idx` if it may hold a cell of a tall block, before the
    /// hits of the row next to it are tested against it. Once for all the hits:
    /// a test for every hit must not unpack a block each time.
    fn restore_tall_neighbour(&mut self, row_idx: usize) {
        if self
            .rows
            .get(row_idx)
            .is_some_and(|row| row.blocks() == RowBlocks::Tall)
        {
            self.ensure_decompressed(row_idx..row_idx + 1);
        }
    }

    /// Whether the block `hit` met really reaches across the boundary above
    /// the row it was found on: the row above holds the block's previous row,
    /// in the cell at the block's left edge.
    ///
    /// The block's geometry alone cannot say. When the upper rows of a block
    /// are evicted the lower ones stay, still numbered from the lost top, and
    /// nothing above them is theirs. DECALN can also overwrite a block's lower
    /// rows and leave its top rows in the scrollback. Either way the question
    /// is only about this boundary, and the block crosses it exactly when the
    /// rows on both sides are its own, which the row found and the one above
    /// it settle. The row above is read in place, so the caller restores it
    /// first ([`Buffer::restore_tall_neighbour`]).
    fn boundary_above(&self, hit: TallBlockHit) -> BlockBoundary {
        let Some((above, expected)) = hit
            .at_row
            .checked_sub(1)
            .zip(hit.geometry.dy().checked_sub(1))
            .and_then(|(above, dy)| Some((above, hit.geometry.with_offset(0, dy)?)))
        else {
            return BlockBoundary::Clear;
        };
        if self
            .rows
            .get(above)
            .is_none_or(|row| row.blocks() != RowBlocks::Tall)
        {
            return BlockBoundary::Clear;
        }
        let held = self.rows[above]
            .cells()
            .get(hit.start_col)
            .and_then(Cell::multicell);
        if held == Some(expected) {
            BlockBoundary::Crossed
        } else {
            BlockBoundary::Clear
        }
    }

    /// Whether the block `hit` met really reaches across the boundary below
    /// the row it was found on: the row below holds the block's next row, in
    /// the cell at the block's left edge. The mirror of
    /// [`Buffer::boundary_above`], and for the same reason: DECALN can
    /// overwrite a block's lower rows and leave its top rows, so the geometry
    /// alone cannot say that the row below is still the block's. The row below
    /// is read in place, as the row above is.
    fn boundary_below(&self, hit: TallBlockHit) -> BlockBoundary {
        let below = hit.at_row + 1;
        let Some(expected) = hit
            .geometry
            .dy()
            .checked_add(1)
            .and_then(|dy| hit.geometry.with_offset(0, dy))
        else {
            return BlockBoundary::Clear;
        };
        if self
            .rows
            .get(below)
            .is_none_or(|row| row.blocks() != RowBlocks::Tall)
        {
            return BlockBoundary::Clear;
        }
        let held = self.rows[below]
            .cells()
            .get(hit.start_col)
            .and_then(Cell::multicell);
        if held == Some(expected) {
            BlockBoundary::Crossed
        } else {
            BlockBoundary::Clear
        }
    }

    /// Erase every block more than one row tall that has a cell in `rows`,
    /// whole rows of the screen about to be cleared. Blocks one row tall go
    /// with the clear itself. A row that never held a tall block costs one
    /// comparison.
    #[inline]
    pub(in crate::buffer) fn erase_blocks_in_screen_rows(&mut self, rows: Range<usize>) {
        let end = rows.end.min(self.rows.len());
        if rows.start >= end {
            return;
        }
        if self.rows[rows.start..end]
            .iter()
            .any(|row| row.blocks() == RowBlocks::Tall)
        {
            self.erase_tall_blocks_met_in_screen_rows(rows.start..end);
        }
    }

    #[cold]
    #[inline(never)]
    fn erase_tall_blocks_met_in_screen_rows(&mut self, rows: Range<usize>) {
        for row_idx in rows {
            self.erase_tall_blocks_found_in(row_idx, 0..self.width);
        }
    }

    /// Erase the blocks a scroll of the rows `first..=last` by `count` lines
    /// would tear, before the scroll (SU, SD, LF, IND, RI, a wrap at the
    /// bottom margin). A torn block is erased on every row it covers,
    /// including rows in the scrollback. A scroll up of the whole screen is
    /// left alone on both screens: on the primary screen the top row goes
    /// into the scrollback, so a block that reaches it is kept whole (its top
    /// rows in the scrollback, the rest on the screen); on the alternate
    /// screen, which has no scrollback, the top rows are dropped and the block
    /// keeps its lower rows. A primary-screen region that adjoins the
    /// scrollback saves its top lines the same way without coming through here
    /// (they stay where they are, and the rows below the region are spliced).
    /// A scroll of any other region erases a torn block whole, scrollback rows
    /// included.
    #[inline]
    pub(in crate::buffer) fn erase_blocks_torn_by_scroll(
        &mut self,
        first: usize,
        last: usize,
        direction: IndexDirection,
        count: usize,
    ) {
        self.erase_blocks_torn(first, last, direction, count, LinesLeave::ToHistory);
    }

    /// Whether the scroll region is the whole screen, rows and columns.
    #[inline]
    fn scroll_covers_whole_screen(&self) -> bool {
        self.scroll_region_top == 0
            && self.scroll_region_bottom + 1 >= self.height
            && !self.declrmm_margins_are_partial()
    }

    /// Erase the blocks that moving the rows `first..=last` by `count` lines
    /// in `direction` would tear, before the move (also IL and DL).
    ///
    /// The lines that leave the region are `first..first + count` going up and
    /// the last `count` going down. A block meeting them is erased whole, as is
    /// a block crossing the region's other edge, on every row it covers,
    /// including rows in the scrollback. Under partial DECLRMM margins
    /// the move is confined to the margin columns, so a block crossing a margin
    /// on any of the rows is erased too. Rows that hold no block cost one
    /// comparison each, and only the edge rows and the leaving rows are looked
    /// at unless margins confine the move.
    #[inline]
    pub(in crate::buffer) fn erase_blocks_torn_by_lines(
        &mut self,
        first: usize,
        last: usize,
        direction: IndexDirection,
        count: usize,
    ) {
        self.erase_blocks_torn(first, last, direction, count, LinesLeave::Discarded);
    }

    #[inline]
    fn erase_blocks_torn(
        &mut self,
        first: usize,
        last: usize,
        direction: IndexDirection,
        count: usize,
        leave: LinesLeave,
    ) {
        // Callers pass a non-empty span and a count of 1 to its length, as the
        // scrolls themselves need.
        debug_assert!(first <= last && (1..=last - first + 1).contains(&count));
        if self.lines_meet_blocks(first, last, direction, count) == BlockContact::Met {
            self.erase_blocks_met_by_lines(first, last, direction, count, leave);
        }
    }

    /// The rows a move of `first..=last` by `count` lines throws out, and the
    /// region edge a block may cross while the move is up or down.
    const fn lines_leaving(
        first: usize,
        last: usize,
        direction: IndexDirection,
        count: usize,
    ) -> (usize, usize, usize) {
        match direction {
            IndexDirection::Up => (first, first + count - 1, last),
            IndexDirection::Down => (last + 1 - count, last, first),
        }
    }

    /// Whether the move may tear a block (see
    /// [`Buffer::erase_blocks_torn_by_lines`]). Reads the rows' markers only.
    #[inline]
    fn lines_meet_blocks(
        &self,
        first: usize,
        last: usize,
        direction: IndexDirection,
        count: usize,
    ) -> BlockContact {
        let rows: &[Row] = &self.rows;
        let tall = |row_idx: usize| {
            rows.get(row_idx)
                .is_some_and(|row| row.blocks() == RowBlocks::Tall)
        };
        let (leave_first, leave_last, edge) = Self::lines_leaving(first, last, direction, count);
        if tall(edge) || tall(leave_first) {
            return BlockContact::Met;
        }
        // Only a move of several lines has more leaving rows to look at.
        let mut row_idx = leave_first + 1;
        while row_idx <= leave_last {
            if tall(row_idx) {
                return BlockContact::Met;
            }
            row_idx += 1;
        }
        if self.declrmm_enabled == Declrmm::Enabled {
            return self.lines_meet_blocks_under_margins(first, last);
        }
        BlockContact::Clear
    }

    /// The part of [`Buffer::lines_meet_blocks`] that only DECLRMM needs: with
    /// margins narrower than the screen the move is confined to columns, and a
    /// block of any height may cross a margin on any of the rows.
    #[inline(never)]
    fn lines_meet_blocks_under_margins(&self, first: usize, last: usize) -> BlockContact {
        let rows: &[Row] = &self.rows;
        if self.declrmm_margins_are_partial()
            && rows
                .get(first..=last)
                .is_some_and(|span| span.iter().any(|row| row.blocks() != RowBlocks::Absent))
        {
            return BlockContact::Met;
        }
        BlockContact::Clear
    }

    #[cold]
    #[inline(never)]
    fn erase_blocks_met_by_lines(
        &mut self,
        first: usize,
        last: usize,
        direction: IndexDirection,
        count: usize,
        leave: LinesLeave,
    ) {
        if leave == LinesLeave::ToHistory
            && direction == IndexDirection::Up
            && self.scroll_covers_whole_screen()
        {
            return;
        }
        let partial = self.declrmm_margins_are_partial();
        let (left, right) = (self.scroll_region_left, self.scroll_region_right);
        let cols = if partial {
            left..right + 1
        } else {
            0..self.width
        };
        let (leave_first, leave_last, edge) = Self::lines_leaving(first, last, direction, count);

        for row_idx in leave_first..=leave_last {
            self.erase_tall_blocks_found_in(row_idx, cols.clone());
        }
        // A block that reaches past the edge opposite the lines that leave.
        let hits = self.tall_block_hits(edge, cols);
        if !hits.is_empty() {
            let neighbour = match direction {
                IndexDirection::Up => edge.checked_add(1),
                IndexDirection::Down => edge.checked_sub(1),
            };
            if let Some(neighbour) = neighbour {
                self.restore_tall_neighbour(neighbour);
            }
        }
        for hit in hits {
            // Going up, the edge is the region's last row, and every hit is on
            // it.
            let boundary = match direction {
                IndexDirection::Up => self.boundary_below(hit),
                IndexDirection::Down => self.boundary_above(hit),
            };
            if boundary == BlockBoundary::Crossed {
                self.erase_tall_block_whole(hit);
            }
        }
        if partial {
            for row_idx in first..=last {
                self.erase_blocks_crossing_margins(row_idx, left, right);
            }
        }
    }

    /// Erase the blocks of `row_idx` that cross the left margin (`left`) or the
    /// right margin (`right`), whole.
    fn erase_blocks_crossing_margins(&mut self, row_idx: usize, left: usize, right: usize) {
        if self
            .rows
            .get(row_idx)
            .is_none_or(|row| row.blocks() == RowBlocks::Absent)
        {
            return;
        }
        for hit in self.tall_block_hits(row_idx, left..left + 1) {
            if hit.geometry.dx() > 0 {
                self.erase_tall_block_whole(hit);
            }
        }
        for hit in self.tall_block_hits(row_idx, right..right + 1) {
            if usize::from(hit.geometry.dx()) + 1 < hit.geometry.columns() {
                self.erase_tall_block_whole(hit);
            }
        }
        let erase_tag = self.erase_tag();
        if let Some(row) = self.rows.get_mut(row_idx) {
            row.blank_blocks_split_at(left, right, &erase_tag);
        }
    }

    /// Erase the blocks more than one row tall that touch the row `row_idx`,
    /// every row of them: DECDWL and DECDHL make the row double-size, and a
    /// block scaled above one cannot be drawn on it.
    pub(in crate::buffer) fn erase_scaled_blocks_on_row(&mut self, row_idx: usize) {
        if self
            .rows
            .get(row_idx)
            .is_some_and(|row| row.blocks() == RowBlocks::Tall)
        {
            self.erase_tall_blocks_found_in(row_idx, 0..self.width);
        }
    }

    /// Take apart the blocks more than one row tall that a write over `cols` of
    /// `row_idx` lands on. Writing a block's top-left cell erases it, and
    /// writing any other cell of it turns it into spaces, on every row the
    /// block covers, rows in the scrollback included. A write that lands on no
    /// such block does nothing.
    pub(in crate::buffer) fn tear_tall_blocks(&mut self, row_idx: usize, cols: Range<usize>) {
        for hit in self.tall_block_hits(row_idx, cols) {
            self.blank_tall_block_from(hit, hit.blanking, 0);
        }
    }

    /// What ordinary text written at `col` of `row_idx` (a row that has held a
    /// tall block) needs first: the blocks it lands on are taken apart, and if
    /// it would cover a lower-row cell of a block, where it must stop, move
    /// past the block and resume. Only the clusters before that point are
    /// written, so only they take blocks apart.
    #[inline]
    pub(super) fn tall_row_skip(
        &mut self,
        row_idx: usize,
        col: usize,
        wrap_col: usize,
        remaining: &[Cluster],
    ) -> Option<LowerRowSkip> {
        if self.rows[row_idx].blocks() == RowBlocks::Tall {
            self.prepare_tall_row_for_text(row_idx, col, wrap_col, remaining)
        } else {
            None
        }
    }

    #[cold]
    #[inline(never)]
    fn prepare_tall_row_for_text(
        &mut self,
        row_idx: usize,
        col: usize,
        wrap_col: usize,
        remaining: &[Cluster],
    ) -> Option<LowerRowSkip> {
        let skip = self.lower_row_skip(row_idx, col, wrap_col, remaining);
        let chunk = skip.map_or(remaining, |skip| &remaining[..skip.prefix_len]);
        let span = text_col_span(chunk, col, wrap_col);
        self.tear_tall_blocks(row_idx, col..col + span);
        skip
    }

    /// Whether drawing `remaining` over the last columns of `row_idx` (DECAWM
    /// off, text past the right margin) would land on a lower-row cell of a
    /// block. Text must not be drawn over such a cell: it moves past the block,
    /// and with no room left on the line it goes to the next line, whatever
    /// DECAWM says, as [`Buffer::resume_past_block`] does.
    pub(super) fn overwrite_meets_lower_row_block(
        &self,
        row_idx: usize,
        remaining: &[Cluster],
        (wrap_col, wrap_start_col): (usize, usize),
    ) -> bool {
        let Some(row) = self.rows.get(row_idx) else {
            return false;
        };
        if row.blocks() != RowBlocks::Tall {
            return false;
        }
        let limit = wrap_col.min(self.width);
        let span = self.fresh_span_of(wrap_col, wrap_start_col);
        let Some((wide_before, last)) = drawn_over_last_columns(remaining, span) else {
            return false;
        };
        wide_before.into_iter().chain(Some(last)).any(|cluster| {
            let start = limit.saturating_sub(cluster.width.columns());
            lower_row_block_end(row.cells(), start..limit, 0).is_some()
        })
    }

    /// Move the cursor on `row_idx` past the block `skip` stopped text at, and
    /// return the column the text carries on from and how it wraps. With too
    /// little room left for the `next` cluster the text
    /// goes to the next line, whatever DECAWM says.
    pub(super) fn resume_past_block(
        &mut self,
        skip: LowerRowSkip,
        row_idx: usize,
        next: Option<&Cluster>,
        wrap_col: usize,
    ) -> (usize, WrapRule) {
        self.leave_cursor_after_write(row_idx, skip.resume_col, wrap_col);
        let next_width = next.map_or(1, |cluster| cluster.width.columns());
        if skip.resume_col + next_width > wrap_col {
            let left = WrappedLine::written_up_to(skip.resume_col, wrap_col);
            (wrap_col, WrapRule::Forced(left))
        } else {
            (skip.resume_col, WrapRule::Decawm)
        }
    }

    /// Where `text`, written from `col` of `row_idx` up to `wrap_col`, first
    /// covers a lower-row cell of a block.
    fn lower_row_skip(
        &self,
        row_idx: usize,
        col: usize,
        wrap_col: usize,
        text: &[Cluster],
    ) -> Option<LowerRowSkip> {
        let cells = self.rows.get(row_idx)?.cells();
        let mut at = col;
        for (index, cluster) in text.iter().enumerate() {
            let width = cluster.width.columns();
            if at + width > wrap_col {
                break;
            }
            if let Some(resume_col) = lower_row_block_end(cells, at..at + width, 0) {
                return Some(LowerRowSkip {
                    prefix_len: index,
                    resume_col,
                });
            }
            at += width;
        }
        None
    }
}

#[cfg(test)]
mod cell_edit_tear_tests;
#[cfg(test)]
mod overwrite_tests;
#[cfg(test)]
mod packed_neighbour_tests;
mod resize;
#[cfg(test)]
mod scroll_room_tests;
#[cfg(test)]
mod scrollback_tear_tests;
#[cfg(test)]
mod shift_tests;
pub(in crate::buffer) use resize::{
    PlacedBlockCell, ScreenLimit, erase_unsound_blocks, placed_block_cells,
};

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::{
        cell_width::CellWidth,
        text_sizing::{ExplicitWidth, FractionalScale, TextScale},
        unicode_cells::Attach,
    };

    use crate::buffer::WrapState;

    use super::*;
    use crate::{buffer::AttachOutcome, cell::Cell, compact_row::CompactRow};

    pub(super) fn sizing() -> TextSizing {
        TextSizing::default()
    }

    pub(super) fn block(c: u8, width: u8) -> MulticellBlock {
        MulticellBlock {
            text: TChar::Ascii(c),
            width,
            source: WidthSource::Explicit,
        }
    }

    fn block_geometry(buf: &Buffer, row: usize, col: usize) -> Option<MulticellGeometry> {
        buf.rows[row].char_at(col).and_then(Cell::multicell)
    }

    #[test]
    fn a_block_fills_its_columns_and_moves_the_cursor_past_them() {
        let mut buf = Buffer::new(10, 3);
        buf.insert_multicells(sizing(), &[block(b'a', 3)], Irm::Replace);
        assert_eq!(buf.cursor.pos.x, 3);
        assert_eq!(buf.cursor.pos.y, 0);
        for col in 0..3 {
            let geometry = block_geometry(&buf, 0, col).unwrap();
            assert_eq!(usize::from(geometry.dx()), col);
            assert_eq!(geometry.columns(), 3);
        }
        assert_eq!(buf.rows[0].char_at(0).unwrap().tchar(), &TChar::Ascii(b'a'));
        assert_eq!(buf.rows[0].char_at(1).unwrap().tchar(), &TChar::Space);
    }

    #[test]
    fn a_block_wider_than_the_line_is_discarded_without_moving_the_cursor() {
        let mut buf = Buffer::new(5, 3);
        buf.insert_multicells(sizing(), &[block(b'a', 7)], Irm::Replace);
        assert_eq!(buf.cursor.pos.x, 0);
        assert_eq!(buf.cursor.pos.y, 0);
        assert_eq!(buf.rows[0].stored_cell_count(), 0);
    }

    #[test]
    fn a_block_that_ends_at_the_right_edge_leaves_the_cursor_pending_wrap() {
        let mut buf = Buffer::new(6, 3);
        buf.insert_multicells(sizing(), &[block(b'a', 6)], Irm::Replace);
        assert_eq!(
            (buf.cursor.pos.x, buf.wrap_state()),
            (5, WrapState::Pending)
        );
        assert_eq!(buf.cursor.pos.y, 0);
    }

    #[test]
    fn a_block_that_does_not_fit_wraps_as_a_soft_wrap() {
        let mut buf = Buffer::new(6, 3);
        buf.cursor.pos.x = 4;
        buf.insert_multicells(sizing(), &[block(b'a', 3)], Irm::Replace);
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (3, 1));
        assert_eq!(buf.rows[1].origin, RowOrigin::SoftWrap);
        assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine);
        assert!(block_geometry(&buf, 1, 0).is_some());
        assert!(block_geometry(&buf, 0, 4).is_none());
    }

    #[test]
    fn without_autowrap_a_block_backs_up_to_end_at_the_margin() {
        let mut buf = Buffer::new(6, 3);
        buf.wrap_enabled = Decawm::NoAutoWrap;
        buf.cursor.pos.x = 4;
        buf.insert_multicells(sizing(), &[block(b'a', 3)], Irm::Replace);
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (5, 0));
        assert_eq!(buf.wrap_state(), WrapState::Pending);
        assert_eq!(block_geometry(&buf, 0, 3).unwrap().dx(), 0);
        assert_eq!(block_geometry(&buf, 0, 5).unwrap().dx(), 2);
        assert!(block_geometry(&buf, 0, 2).is_none());
    }

    #[test]
    fn declrmm_uses_the_margin_span_as_the_line() {
        let mut buf = Buffer::new(20, 3);
        buf.declrmm_enabled = Declrmm::Enabled;
        buf.scroll_region_left = 5;
        buf.scroll_region_right = 9;
        buf.cursor.pos.x = 6;
        // 5 columns do not fit from column 6 to the margin at 9: wrap to the
        // left margin of the next row, where exactly 5 do.
        buf.insert_multicells(sizing(), &[block(b'a', 5)], Irm::Replace);
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (9, 1));
        assert_eq!(buf.wrap_state(), WrapState::Pending);
        assert_eq!(block_geometry(&buf, 1, 5).unwrap().dx(), 0);
        // 6 columns are wider than the margin span (5): discarded.
        let mut buf = Buffer::new(20, 3);
        buf.declrmm_enabled = Declrmm::Enabled;
        buf.scroll_region_left = 5;
        buf.scroll_region_right = 9;
        buf.cursor.pos.x = 5;
        buf.insert_multicells(sizing(), &[block(b'a', 6)], Irm::Replace);
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (5, 0));
        assert_eq!(buf.rows[0].stored_cell_count(), 0);
    }

    #[test]
    fn natural_blocks_with_a_fraction_keep_the_fraction_and_source() {
        let mut buf = Buffer::new(10, 3);
        let fractional = TextSizing {
            fractional: FractionalScale::new(1, 2),
            ..TextSizing::default()
        };
        let natural = MulticellBlock {
            text: TChar::Ascii(b'x'),
            width: 1,
            source: WidthSource::Natural,
        };
        buf.insert_multicells(fractional, &[natural, natural], Irm::Replace);
        assert_eq!(buf.cursor.pos.x, 2);
        let geometry = block_geometry(&buf, 0, 1).unwrap();
        assert_eq!(geometry.fractional(), FractionalScale::new(1, 2));
        assert_eq!(
            buf.rows[0].char_at(1).unwrap().width_source(),
            WidthSource::Natural
        );
        assert!(ExplicitWidth::NATURAL.is_natural());
    }

    #[test]
    fn writing_the_top_left_cell_erases_the_whole_block() {
        let mut buf = Buffer::new(10, 3);
        buf.insert_multicells(sizing(), &[block(b'a', 3)], Irm::Replace);
        buf.cursor.pos.x = 0;
        buf.insert_text(&[TChar::Ascii(b'z')]);
        for col in 1..3 {
            let cell = buf.rows[0].char_at(col).unwrap();
            assert!(cell.multicell().is_none());
            assert_eq!(cell.tchar(), &TChar::Space);
        }
        assert_eq!(buf.rows[0].char_at(0).unwrap().tchar(), &TChar::Ascii(b'z'));
    }

    #[test]
    fn writing_another_top_row_cell_replaces_the_block_with_spaces() {
        let mut buf = Buffer::new(10, 3);
        buf.insert_multicells(sizing(), &[block(b'a', 3)], Irm::Replace);
        buf.cursor.pos.x = 1;
        buf.insert_text(&[TChar::Ascii(b'z')]);
        let first = buf.rows[0].char_at(0).unwrap();
        assert!(first.multicell().is_none());
        assert_eq!(
            first.tchar(),
            &TChar::Space,
            "the text of the block is gone"
        );
        assert_eq!(buf.rows[0].char_at(1).unwrap().tchar(), &TChar::Ascii(b'z'));
        assert!(buf.rows[0].char_at(2).unwrap().multicell().is_none());
    }

    #[test]
    fn attaching_to_a_block_cell_leaves_every_block_cell_alone() {
        let mut buf = Buffer::new(10, 3);
        buf.insert_multicells(sizing(), &[block(b'a', 2)], Irm::Replace);
        let before: Vec<_> = buf.rows[0].cells().to_vec();
        let prev = buf.previous_cell_for_attach().unwrap();
        let outcome = buf.apply_attach(
            prev,
            Attach {
                text: TChar::Ascii(b'q'),
                width: CellWidth::Double,
            },
        );
        assert_eq!(outcome, AttachOutcome::Ignored);
        assert_eq!(buf.rows[0].cells(), before.as_slice());
    }

    /// A 20 by 4 buffer with a block `columns` wide at column `col` of row 0,
    /// every row marked clean.
    fn buffer_with_block(col: usize, columns: u8) -> Buffer {
        let mut buf = Buffer::new(20, 4);
        buf.cursor.pos.x = col;
        buf.insert_multicells(sizing(), &[block(b'a', columns)], Irm::Replace);
        buf.cursor.pos.x = 0;
        mark_rows_clean(&mut buf);
        buf
    }

    /// A 20 by 4 buffer whose four rows each hold a full line of text.
    fn buffer_of_text_rows() -> Buffer {
        let mut buf = Buffer::new(20, 4);
        for line in 0..4 {
            if line > 0 {
                buf.handle_lf();
                buf.handle_cr();
            }
            buf.insert_text(&[TChar::Ascii(b'a'); 20]);
        }
        assert_eq!(buf.rows.len(), 4);
        buf
    }

    fn mark_rows_clean(buf: &mut Buffer) {
        for index in 0..buf.rows.len() {
            buf.rows[index].dirty = false;
        }
    }

    #[test]
    fn a_control_on_a_row_without_blocks_marks_only_that_row_changed() {
        for control in 0..4 {
            let mut buf = buffer_of_text_rows();
            buf.cursor.pos.x = 5;
            buf.cursor.pos.y = 0;
            buf.settle_wrap();
            mark_rows_clean(&mut buf);
            match control {
                0 => buf.insert_spaces(2),
                1 => buf.delete_chars(2),
                2 => buf.erase_chars(2),
                _ => buf.erase_line_to_end(),
            }
            assert!(buf.rows[0].dirty, "control {control} changes its row");
            for row in 1..4 {
                assert!(!buf.rows[row].dirty, "control {control} touched row {row}");
            }
        }
    }

    #[test]
    fn erasing_a_tall_block_marks_every_row_it_covers_changed() {
        for control in 0..4 {
            let mut buf = buffer_of_text_rows();
            buf.cursor.pos.x = 8;
            buf.cursor.pos.y = 0;
            buf.settle_wrap();
            let scaled = TextSizing {
                scale: TextScale::new(3).unwrap(),
                ..TextSizing::default()
            };
            buf.insert_multicells(scaled, &[block(b'a', 1)], Irm::Replace);
            buf.cursor.pos.x = 2;
            buf.cursor.pos.y = 0;
            mark_rows_clean(&mut buf);
            match control {
                0 => buf.insert_spaces(1),
                1 => buf.delete_chars(1),
                2 => buf.erase_chars(8),
                _ => buf.erase_line_to_end(),
            }
            for row in 0..3 {
                assert!(
                    buf.rows[row].dirty,
                    "control {control} left row {row} clean"
                );
                assert!(
                    buf.rows[row]
                        .cells()
                        .iter()
                        .all(|cell| cell.multicell().is_none()),
                    "control {control} left a block cell on row {row}"
                );
            }
            assert!(!buf.rows[3].dirty, "control {control} touched row 3");
        }
    }

    #[test]
    fn controls_that_do_not_meet_a_block_leave_it_alone() {
        let mut buf = buffer_with_block(10, 3);
        // The cells the controls cut are columns 0 and 1; the block is at 10 to
        // 12, so it is only moved by the shift and never split.
        buf.insert_spaces(2);
        buf.erase_chars(2);
        buf.delete_chars(2);
        assert_eq!(
            buf.rows[0]
                .cells()
                .iter()
                .filter(|cell| cell.multicell().is_some())
                .count(),
            3
        );
    }

    #[test]
    fn a_block_across_the_right_margin_is_erased_by_a_shift_inside_it() {
        for control in 0..2 {
            let mut buf = buffer_with_block(8, 4);
            buf.declrmm_enabled = Declrmm::Enabled;
            buf.scroll_region_left = 0;
            buf.scroll_region_right = 9;
            buf.cursor.pos.x = 2;
            if control == 0 {
                buf.insert_spaces(1);
            } else {
                buf.delete_chars(1);
            }
            assert!(
                buf.rows[0]
                    .cells()
                    .iter()
                    .all(|cell| cell.multicell().is_none()),
                "control {control} tore the block across the margin"
            );
        }
    }

    #[test]
    fn a_block_beyond_the_right_margin_is_left_alone() {
        let mut buf = buffer_with_block(12, 3);
        buf.declrmm_enabled = Declrmm::Enabled;
        buf.scroll_region_left = 0;
        buf.scroll_region_right = 9;
        buf.cursor.pos.x = 2;
        buf.insert_spaces(2);
        buf.delete_chars(2);
        let kept = buf.rows[0]
            .cells()
            .iter()
            .filter(|cell| cell.multicell().is_some())
            .count();
        assert_eq!(kept, 3);
    }

    pub(super) fn scaled(scale: u8) -> TextSizing {
        TextSizing {
            scale: TextScale::new(scale).unwrap(),
            ..TextSizing::default()
        }
    }

    /// Every row's mark must be at least what its cells need: a mark that is
    /// too low would let an editing control tear a block.
    pub(super) fn assert_marks_cover_cells(buf: &Buffer) {
        for (index, row) in buf.rows.iter().enumerate() {
            assert!(
                row.blocks() >= RowBlocks::of_cells(row.cells()),
                "row {index} holds block cells but is marked {:?}",
                row.blocks()
            );
        }
    }

    #[test]
    fn a_row_reports_the_blocks_placed_on_it() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(sizing(), &[block(b'a', 2)], Irm::Replace);
        buf.cursor.pos.x = 10;
        buf.cursor.pos.y = 2;
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        assert_eq!(buf.rows[0].blocks(), RowBlocks::SingleRow);
        assert_eq!(buf.rows[2].blocks(), RowBlocks::Tall);
        assert_eq!(buf.rows[3].blocks(), RowBlocks::Tall);
        assert_eq!(buf.rows[1].blocks(), RowBlocks::Absent);
    }

    #[test]
    fn a_run_of_blocks_beside_a_wall_costs_one_budget_in_passes_not_one_per_block() {
        // The cursor is below the scroll region on the last rows, which are a
        // wall of three by three blocks. Nothing can scroll, and a two by two
        // block moved up to the last two rows meets the wall below its top row
        // only, so every later block walks the wall and finds no room.
        let (cols, rows, count) = (198, 40, 4096);
        let mut buf = Buffer::new(cols, rows);
        buf.set_scroll_region(1, 3);
        buf.set_cursor_pos(Some(0), Some(rows - 3));
        buf.insert_multicells(scaled(3), &vec![block(b'w', 1); cols / 3], Irm::Replace);
        buf.set_cursor_pos(Some(0), Some(rows - 1));

        PLACEMENT_PASSES.with(|passes| passes.set(0));
        buf.insert_multicells(scaled(2), &vec![block(b'a', 1); count], Irm::Replace);
        let passes = PLACEMENT_PASSES.with(std::cell::Cell::get);

        // One pass per block, plus the passes past blocks, which one budget of
        // (width + 1) * (height + 1) covers for the whole call.
        let bound = count + (cols + 1) * (rows + 1);
        assert!(passes <= bound, "{passes} passes, bound {bound}");
        for row in &buf.rows[rows - 3..] {
            for cell in row.cells() {
                let geometry = cell.multicell().unwrap();
                if geometry.is_origin() {
                    assert_eq!(cell.tchar(), &TChar::Ascii(b'w'), "the wall is intact");
                }
            }
        }
    }

    /// A 20 by 6 buffer with DECLRMM margins at columns 2 to 8 and four lines
    /// of plain text on rows 0 to 3.
    fn declrmm_buffer_of_text() -> Buffer {
        let mut buf = Buffer::new(20, 6);
        for row in 0..4 {
            buf.set_cursor_pos(Some(0), Some(row));
            buf.insert_text(&[TChar::Ascii(b'x'); 12]);
        }
        buf.declrmm_enabled = Declrmm::Enabled;
        buf.scroll_region_left = 2;
        buf.scroll_region_right = 8;
        buf
    }

    /// A 20 by 4 buffer with a block two rows tall on rows 0 and 1, and the
    /// cursor on the last row.
    fn buffer_with_block_on_the_top_rows() -> Buffer {
        let mut buf = Buffer::new(20, 4);
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        buf.set_cursor_pos(Some(0), Some(3));
        buf
    }

    #[test]
    fn a_line_feed_at_the_bottom_keeps_a_block_whole_with_its_top_row_in_the_scrollback() {
        let mut buf = buffer_with_block_on_the_top_rows();
        buf.handle_lf();
        assert_eq!(geometries(&buf).len(), 4, "both rows of the block remain");
        assert_eq!(buf.rows[0].blocks(), RowBlocks::Tall);
        assert!(
            buf.rows[0]
                .cells()
                .iter()
                .filter_map(Cell::multicell)
                .all(|geometry| geometry.dy() == 0),
            "the top row went into the scrollback"
        );
    }

    #[test]
    fn a_line_feed_at_the_bottom_of_the_alternate_screen_drops_the_top_row_of_a_block() {
        let mut buf = Buffer::new(20, 4);
        buf.switch_to_alternate();
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        buf.set_cursor_pos(Some(0), Some(3));
        buf.handle_lf();
        let kept = geometries(&buf);
        assert_eq!(kept.len(), 2, "only the lower row of the block is left");
        assert!(kept.iter().all(|geometry| geometry.dy() == 1));
    }

    #[test]
    fn scroll_up_on_the_whole_screen_keeps_a_block_whole_with_its_top_row_in_the_scrollback() {
        let mut buf = buffer_with_block_on_the_top_rows();
        buf.scroll_region_up_n(1);
        assert_eq!(geometries(&buf).len(), 4, "both rows of the block remain");
        assert_eq!(buf.rows[0].blocks(), RowBlocks::Tall);
        assert!(
            buf.rows[0]
                .cells()
                .iter()
                .filter_map(Cell::multicell)
                .all(|geometry| geometry.dy() == 0),
            "the top row went into the scrollback"
        );
        assert_eq!(buf.rows.len(), 5, "the top line went into the scrollback");
    }

    #[test]
    fn a_column_scroll_of_plain_rows_leaves_them_marked_free_of_blocks() {
        let mut buf = declrmm_buffer_of_text();
        buf.scroll_slice_up_columns((0, 3), (2, 8), 1);
        buf.scroll_slice_down_columns((0, 3), (2, 8), 1);
        for row in 0..4 {
            assert_eq!(buf.rows[row].blocks(), RowBlocks::Absent, "row {row}");
        }
    }

    #[test]
    fn a_column_scroll_marks_the_rows_that_receive_a_block_cell() {
        let mut buf = declrmm_buffer_of_text();
        buf.set_cursor_pos(Some(3), Some(1));
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        buf.scroll_slice_up_columns((0, 3), (2, 8), 1);
        assert_marks_cover_cells(&buf);
        assert_eq!(
            buf.rows[0].blocks(),
            RowBlocks::Tall,
            "received a block cell"
        );
        assert_eq!(buf.rows[3].blocks(), RowBlocks::Absent, "received none");
    }

    #[test]
    fn the_mark_never_drops_while_the_row_lives_and_resets_when_it_is_cleared() {
        let mut buf = Buffer::new(20, 4);
        buf.insert_multicells(scaled(2), &[block(b'a', 1)], Irm::Replace);
        buf.cursor.pos.x = 10;
        buf.cursor.pos.y = 0;
        buf.insert_multicells(sizing(), &[block(b'b', 2)], Irm::Replace);
        assert_eq!(
            buf.rows[0].blocks(),
            RowBlocks::Tall,
            "a single block does not lower it"
        );
        buf.cursor.pos.x = 0;
        buf.erase_line();
        assert_eq!(
            buf.rows[0].blocks(),
            RowBlocks::Absent,
            "no content is left"
        );
    }

    #[test]
    fn the_mark_survives_a_compact_round_trip() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(sizing(), &[block(b'a', 2)], Irm::Replace);
        buf.cursor.pos.x = 10;
        buf.cursor.pos.y = 2;
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        for index in [0usize, 1, 2, 3] {
            let row = &buf.rows[index];
            let rebuilt = CompactRow::from_row(row).to_row();
            assert_eq!(rebuilt.blocks(), row.blocks(), "row {index}");
        }
        let mut row = buf.rows[2].clone();
        assert!(row.compact());
        assert_eq!(row.blocks(), RowBlocks::Tall);
    }

    #[test]
    fn the_mark_survives_compaction_compression_and_decompression() {
        let mut buf = Buffer::new(20, 4).with_scrollback_limit(1000);
        buf.insert_multicells(scaled(2), &[block(b'a', 1)], Irm::Replace);
        for _ in 0..600 {
            buf.handle_lf();
            buf.handle_cr();
            buf.insert_text(&[TChar::Ascii(b'x'); 10]);
        }
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let _ = buf.compress_idle_scrollback(usize::MAX);
        let len = buf.rows.len();
        buf.ensure_decompressed(0..len);
        assert_marks_cover_cells(&buf);
        assert_eq!(buf.rows[0].blocks(), RowBlocks::Tall);
        assert_eq!(buf.rows[1].blocks(), RowBlocks::Tall);
    }

    #[test]
    fn the_mark_is_correct_after_a_reflow() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(sizing(), &[block(b'a', 2)], Irm::Replace);
        buf.cursor.pos.x = 10;
        buf.cursor.pos.y = 2;
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        for width in [12, 7, 30, 20] {
            let _ = buf.set_size(width, 6, 0);
            assert_marks_cover_cells(&buf);
        }
    }

    #[test]
    fn the_editing_controls_erase_blocks_after_a_compact_round_trip() {
        let mut buf = Buffer::new(20, 4);
        buf.cursor.pos.x = 4;
        buf.insert_multicells(sizing(), &[block(b'a', 3)], Irm::Replace);
        buf.cursor.pos.x = 12;
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        // Rebuild the rows the way a decompression does.
        for index in 0..buf.rows.len() {
            let rebuilt = CompactRow::from_row(&buf.rows[index]).to_row();
            buf.rows[index] = rebuilt;
        }
        buf.cursor.pos.x = 5;
        buf.cursor.pos.y = 0;
        buf.erase_chars(1);
        buf.cursor.pos.x = 13;
        buf.erase_chars(1);
        for row in 0..2 {
            assert!(
                buf.rows[row]
                    .cells()
                    .iter()
                    .all(|cell| cell.multicell().is_none()),
                "row {row} still holds block cells"
            );
        }
    }

    #[test]
    fn a_delete_that_erases_a_block_marks_its_row_above_the_deleted_line_dirty() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(scaled(2), &[block(b'a', 1)], Irm::Replace);
        for row in &mut buf.rows {
            row.dirty = false;
        }
        buf.cursor.pos.x = 0;
        buf.cursor.pos.y = 1;
        buf.delete_lines(1);
        assert!(buf.rows[0].dirty, "row 0 is outside the shifted rows");
        assert!(buf.rows[0].cells().iter().all(|c| c.multicell().is_none()));
    }

    #[test]
    fn ordinary_rows_are_not_looked_into_by_a_scroll() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_text(&[TChar::Ascii(b'x'); 10]);
        assert_eq!(
            buf.lines_meet_blocks(0, 5, IndexDirection::Up, 1),
            BlockContact::Clear
        );
        assert_eq!(
            buf.lines_meet_blocks(0, 5, IndexDirection::Down, 3),
            BlockContact::Clear
        );
    }

    #[test]
    fn a_scroll_meets_a_tall_block_on_a_leaving_or_edge_row_only() {
        let mut buf = Buffer::new(20, 8);
        buf.cursor.pos.y = 3;
        buf.insert_multicells(scaled(2), &[block(b'a', 1)], Irm::Replace);
        // Rows 3 and 4 hold the block.
        assert_eq!(
            buf.lines_meet_blocks(0, 7, IndexDirection::Up, 1),
            BlockContact::Clear,
            "neither the leaving row 0 nor the edge row 7"
        );
        assert_eq!(
            buf.lines_meet_blocks(0, 7, IndexDirection::Up, 4),
            BlockContact::Met,
            "row 3 leaves"
        );
        assert_eq!(
            buf.lines_meet_blocks(0, 4, IndexDirection::Up, 1),
            BlockContact::Met,
            "row 4 is the edge"
        );
        assert_eq!(
            buf.lines_meet_blocks(0, 7, IndexDirection::Down, 4),
            BlockContact::Met,
            "row 4 leaves"
        );
    }

    /// The geometry of every block cell on the rows, in order.
    pub(super) fn geometries(buf: &Buffer) -> Vec<MulticellGeometry> {
        buf.rows
            .iter()
            .flat_map(|row| row.cells().iter().filter_map(Cell::multicell))
            .collect()
    }

    #[test]
    fn rows_with_blocks_round_trip_through_compaction_with_geometry_and_mark() {
        let mut buf = Buffer::new(20, 6);
        buf.set_cursor_pos(Some(0), Some(5));
        buf.insert_text(&[TChar::Ascii(b'x'); 5]);
        buf.set_cursor_pos(Some(6), Some(0));
        buf.insert_multicells(sizing(), &[block(b'a', 3)], Irm::Replace);
        buf.set_cursor_pos(Some(12), Some(2));
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        for index in 0..buf.rows.len() {
            let row = &buf.rows[index];
            let rebuilt = CompactRow::from_row(row).to_row();
            assert_eq!(rebuilt.cells(), row.cells(), "row {index} cells");
            assert_eq!(rebuilt.blocks(), row.blocks(), "row {index} mark");
        }
        assert_eq!(buf.rows[0].blocks(), RowBlocks::SingleRow);
        assert_eq!(buf.rows[2].blocks(), RowBlocks::Tall);
        assert_eq!(buf.rows[4].blocks(), RowBlocks::Absent);
    }

    #[test]
    fn reflow_keeps_the_geometry_of_blocks_and_leaves_ordinary_rows_unmarked() {
        let mut buf = Buffer::new(20, 6);
        buf.insert_multicells(sizing(), &[block(b'a', 3)], Irm::Replace);
        buf.set_cursor_pos(Some(12), Some(2));
        buf.insert_multicells(scaled(2), &[block(b'b', 1)], Irm::Replace);
        buf.set_cursor_pos(Some(0), Some(5));
        buf.insert_text(&[TChar::Ascii(b'z'); 8]);
        let before = geometries(&buf);
        assert_ne!(before, Vec::new());
        let _ = buf.set_size(30, 6, 0);
        assert_eq!(geometries(&buf), before, "geometry and order survive");
        assert_marks_cover_cells(&buf);
        let last = buf.rows.len() - 1;
        assert_eq!(
            buf.rows[last].blocks(),
            RowBlocks::Absent,
            "an ordinary row stays on the unscanned path"
        );
        assert_eq!(buf.rows[0].blocks(), RowBlocks::SingleRow);
    }

    #[test]
    fn a_scale_above_one_is_a_block_that_many_rows_tall() {
        let mut buf = Buffer::new(10, 4);
        let scaled = TextSizing {
            scale: TextScale::new(2).unwrap(),
            ..TextSizing::default()
        };
        buf.insert_multicells(scaled, &[block(b'a', 1)], Irm::Replace);
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (2, 0));
        for row in 0..2 {
            for col in 0..2 {
                let geometry = block_geometry(&buf, row, col).unwrap();
                assert_eq!(usize::from(geometry.dx()), col);
                assert_eq!(usize::from(geometry.dy()), row);
            }
        }
    }
}
