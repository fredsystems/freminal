// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Attaching a code point to the cell before it.
//!
//! A combining mark, a variation selector or a similar code point does not
//! start a cell of its own: it joins the cell written just before it, and may
//! change that cell's text and its width (a VS16 widens a narrow cell, a VS15
//! narrows a wide one). This is the attach step of the text-sizing
//! segmentation algorithm.
//!
//! The lookup ([`Buffer::previous_cell_for_attach`]) is positional and keeps
//! no memory of earlier writes; the application ([`Buffer::apply_attach`])
//! rewrites the cell, widening it across a wrap or narrowing it as needed.
//!
//! When the cell is one of a text sizing block, the code point joins the whole
//! block: its text grows on every row of the block. A block widens only when
//! it is unscaled (`s = 1`), has no explicit width and is one column wide: a
//! variation selector 16 or SARA AM then widens it as it widens an ordinary
//! cell, with or without a fractional scale. A natural-width block of two
//! columns that a variation selector 15 narrows loses its right half on every
//! row.

use freminal_common::buffer_states::{
    cell_width::{CellWidth, WidthSource},
    format_tag::FormatTag,
    modes::{decawm::Decawm, declrmm::Declrmm},
    tchar::TChar,
    text_sizing::MulticellGeometry,
    unicode_cells::{self, Attach},
};

use crate::row::{LineWidth, RowJoin, WrapRecord, is_blank_at};

use super::{Buffer, WrapLanding, WrapState, WrappedLine};

/// The cell a code point arriving next would attach to, as found by
/// [`Buffer::previous_cell_for_attach`].
///
/// The handle is a snapshot of one cell's address and the facts the segmenter
/// needs about it (its text, width and where that width came from). It is only
/// meaningful until the buffer is next mutated: pass it straight to
/// [`Buffer::apply_attach`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrevCellRef {
    /// Index of the cell's row in the buffer (the same index space as the
    /// cursor's `y`).
    pub row: usize,
    /// Column of the cell. For a wide character this is the head, even when the
    /// cell the lookup landed on was the continuation.
    pub col: usize,
    /// The cell's full text. A `Cluster` is resolved through
    /// [`Buffer::clusters`]. For a cell of a text sizing block it is the text of
    /// the whole block.
    pub text: TChar,
    /// The columns the cell occupies. For a cell of a text sizing block it is
    /// the width of the block's text before scaling: double for a block two
    /// columns of text wide or more, single otherwise.
    pub width: CellWidth,
    /// Where that width came from.
    pub source: WidthSource,
    /// The geometry of the cell at (`row`, `col`), when it belongs to a text
    /// sizing block; `None` for ordinary text.
    pub multicell: Option<MulticellGeometry>,
}

/// The two cells a widening attach writes: the head's text, tags and width
/// source.
struct WidePair {
    text: TChar,
    head_tag: FormatTag,
    source: WidthSource,
    continuation_tag: FormatTag,
}

/// What a widening attach widens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Widened {
    /// An ordinary narrow cell, which becomes a wide character.
    Cell,
    /// A one-column text sizing block, which becomes a two-column block.
    Block {
        /// The geometry of the widened block's left cell.
        origin: MulticellGeometry,
        /// The geometry of the cell being widened.
        current: MulticellGeometry,
    },
}

/// What [`Buffer::apply_attach`] did with an attach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachOutcome {
    /// The cell was rewritten (and widened or narrowed if its width changed).
    /// The width is the one the cell has now, which differs from the width the
    /// attach asked for when a widen could only store the text.
    Applied(CellWidth),
    /// The code point joined a text sizing block: the block's text grew on
    /// every row, and the block was halved if a variation selector 15 narrowed
    /// it. No ordinary cell changed, so nothing is left for a repeat to
    /// repeat.
    JoinedBlock,
    /// The cell was left exactly as it was: it is a wide
    /// character's continuation, or no longer exists, or a widen, narrow or
    /// text rewrite could not be carried out (the row cannot hold the wide
    /// pair, or the cell cannot be rewritten). Nothing next to the cell was
    /// changed either: no placement was deleted and no row was added or scrolled.
    Ignored,
}

impl Buffer {
    /// The margin-derived `(wrap_col, wrap_start_col)` of an ordinary row: the
    /// right margin plus one and the left margin under DECLRMM, otherwise the
    /// screen width and zero. A wrap lands on the left margin of this line.
    pub(in crate::buffer) const fn base_wrap_bounds(&self) -> (usize, usize) {
        if matches!(self.declrmm_enabled, Declrmm::Enabled) {
            (self.scroll_region_right + 1, self.scroll_region_left)
        } else {
            (self.width, 0)
        }
    }

    /// The `(wrap_col, wrap_start_col)` of the line text starting at column
    /// `col` of a row lands on: where it wraps (exclusive) and the column a
    /// wrap returns to.
    ///
    /// This is xterm's `dotext`. The right margin is `rmargin`: the DECLRMM
    /// right margin, else the last screen column. On a DECDWL/DECDHL row it is
    /// halved (`real_rmargin = rmargin / 2`), as is the screen's last column
    /// (`LineMaxCol`). The line ends at `real_rmargin` when `col` is at or left
    /// of it, and at the last column when `col` is right of it (the right
    /// margin has no effect until the text wraps). A wrap returns to the left
    /// margin, which is not halved (`WrapLine`). Text and blocks both take their
    /// line from here so they cannot disagree.
    pub(in crate::buffer) const fn line_bounds(
        &self,
        line_width: LineWidth,
        col: usize,
    ) -> (usize, usize) {
        let double_width = line_width.is_double_width();
        let last_col = self.width.saturating_sub(1);
        let (right, left) = if matches!(self.declrmm_enabled, Declrmm::Enabled) {
            (self.scroll_region_right, self.scroll_region_left)
        } else {
            (last_col, 0)
        };
        let (real_right, line_max) = if double_width {
            (right / 2, last_col / 2)
        } else {
            (right, last_col)
        };
        let end = if col > real_right {
            line_max
        } else {
            real_right
        };
        (end + 1, left)
    }

    /// Where the line a write at column `col` of row `row_idx` lands on ends: its
    /// wrap column (see [`Self::line_bounds`]), never past the width.
    pub(in crate::buffer) fn line_end_at(&self, row_idx: usize, col: usize) -> usize {
        self.line_bounds(self.row_line_width(row_idx), col)
            .0
            .min(self.width)
    }

    /// The cell a code point arriving now would attach to, or `None` when it
    /// would start a cell of its own (or be discarded, if it has no width).
    ///
    /// The answer is positional; no memory of what was last written is kept, so
    /// cursor motion needs no special handling:
    ///
    /// - the cell at `x - 1` on the cursor's row, or the cell at `x` itself in
    ///   the pending-wrap state, where the cursor sits on the last column
    ///   written;
    /// - at the row's soft-wrap start column (column 0, or the left margin
    ///   under DECLRMM; the column text wraps to), the last column of the
    ///   previous row that holds text before it wraps (its right margin under
    ///   DECLRMM), but only when the cursor's row is a soft-wrap continuation
    ///   of it. On any other row there is no previous cell: the cell left of a
    ///   left margin is outside the region the text wrapped within;
    /// - a position past the row's stored cells has no previous cell. A stored
    ///   blank (erased or written) is a previous cell and accepts a mark;
    /// - if that position holds the continuation of a wide character, the
    ///   target is the wide head.
    ///
    /// Treating the left margin like column 0 is a freminal decision: the
    /// text-sizing specification does not say what a cluster that wrapped
    /// inside left/right margins attaches to, and kitty has no such margins.
    /// It keeps a mark that arrives after a margin wrap on the wrapped
    /// character instead of on a cell outside the scrolling region.
    ///
    /// The previous row can be a scrollback row held in a compressed block.
    /// This lookup runs for every printed chunk, so it must not unpack a block
    /// each time: the row is restored, as [`Self::apply_attach`] restores the
    /// row it writes, and read in place from then on. Restoring changes nothing
    /// that is drawn.
    #[must_use]
    pub fn previous_cell_for_attach(&mut self) -> Option<PrevCellRef> {
        let (x, y) = (self.cursor.pos.x, self.cursor.pos.y);
        let (_, wrap_start_col) = self.base_wrap_bounds();
        let (row_idx, col) = if self.wrap_state == WrapState::Pending {
            (y, x)
        } else if x == wrap_start_col {
            if y > 0
                && self
                    .rows
                    .get(y)
                    .is_some_and(|row| row.join == RowJoin::ContinueLogicalLine)
            {
                (y - 1, self.last_wrap_column(y - 1)?)
            } else {
                return None;
            }
        } else if x > 0 {
            (y, x - 1)
        } else {
            return None;
        };
        if row_idx >= self.rows.len() {
            return None;
        }

        // The cursor's row is on the screen, where no row is packed.
        if row_idx != y {
            self.ensure_decompressed(row_idx..row_idx + 1);
        }
        let cells = self.rows[row_idx].characters();
        // A wrap onto the cursor's row that left its column unwritten is
        // followed only if something stands there now.
        if row_idx != y
            && matches!(self.rows[row_idx].wrap_record(), WrapRecord::Unused(_))
            && is_blank_at(cells, col)
        {
            return None;
        }
        let mut head_col = col;
        while cells.get(head_col)?.is_continuation() {
            head_col = head_col.checked_sub(1)?;
        }
        let head = cells.get(head_col)?;
        if let Some(geometry) = head.multicell() {
            // A cell of a block stands for the whole block: its text is held by
            // the cell at the block's left edge, whichever cell it is.
            let text_cell = head_col
                .checked_sub(usize::from(geometry.dx()))
                .and_then(|left| cells.get(left))
                .unwrap_or(head);
            return Some(PrevCellRef {
                row: row_idx,
                col: head_col,
                text: *text_cell.tchar(),
                width: if geometry.width() >= 2 {
                    CellWidth::Double
                } else {
                    CellWidth::Single
                },
                source: head.width_source(),
                multicell: Some(geometry),
            });
        }
        Some(PrevCellRef {
            row: row_idx,
            col: head_col,
            text: *head.tchar(),
            width: if head.is_head() {
                CellWidth::Double
            } else {
                CellWidth::Single
            },
            source: head.width_source(),
            multicell: None,
        })
    }

    /// The column a row wrapped at, the last of its line: its wrap column
    /// (halved on a DECDWL/DECDHL row, bounded by the right margin under
    /// DECLRMM) minus one, as recorded when the row wrapped. A row with no
    /// record gets it from the current margins and width. `None` for a row with
    /// no columns, and for one with nothing to attach to.
    ///
    /// The wrap may not have written that column ([`WrapRecord::Unused`]), so
    /// it need not hold a cell.
    pub(in crate::buffer) fn last_wrap_column(&self, row_idx: usize) -> Option<usize> {
        match self.rows.get(row_idx).map(crate::row::Row::wrap_record) {
            Some(WrapRecord::Column(recorded) | WrapRecord::Unused(recorded)) => {
                return Some(recorded);
            }
            Some(WrapRecord::NoCell) => return None,
            Some(WrapRecord::Unrecorded) | None => {}
        }
        let (_, left) = self.base_wrap_bounds();
        self.line_end_at(row_idx, left).checked_sub(1)
    }

    /// Apply the effect of code points that attached to the cell `prev`
    /// names: its text becomes `attach.text`, and its width changes if
    /// `attach.width` differs.
    ///
    /// The row is marked dirty, so the snapshot's per-row content epoch moves.
    ///
    /// - **Same width.** Only the text is rewritten; the cursor does not move.
    /// - **Widening, room to the right.** The next column becomes the
    ///   continuation, overwriting whatever was there (a wide character there is
    ///   erased whole, its other half blanked). The continuation takes the
    ///   current format and the cursor moves one column right.
    /// - **Widening in the last column.** With DECAWM on and a line feed
    ///   possible, the old cell is blanked, the next row becomes a soft-wrap
    ///   continuation (scrolling if need be), and the widened cell is written
    ///   from the wrap start column with the cursor after it. With DECAWM off,
    ///   or when no line feed is possible, the widened cell is written over the
    ///   last two columns (losing the cell in the second-to-last) and the
    ///   cursor is left in the pending-wrap state. A line too narrow for a wide
    ///   cell keeps the narrow width.
    /// - **Narrowing.** The head becomes narrow and its continuation a blank that
    ///   keeps its format. The cursor moves back one column only if it is on
    ///   that row at or after the old end of the character.
    ///
    /// The result says whether the cell changed, so a caller does not treat
    /// dropped text as drawn. It is [`AttachOutcome::Ignored`] for every path
    /// that leaves the cell exactly as it was: a continuation,
    /// a missing row or cell, and a widen, narrow or text rewrite the row
    /// could not carry out. It is [`AttachOutcome::Applied`] whenever the
    /// cell's text changed, carrying the width the cell has afterwards, which
    /// is not the attach's when a widen could not happen: a widening attach on
    /// a cell outside the margins or on a line too narrow for a wide cell
    /// still stores the text and keeps the narrow width.
    pub fn apply_attach(&mut self, prev: PrevCellRef, attach: Attach) -> AttachOutcome {
        if prev.row >= self.rows.len() {
            return AttachOutcome::Ignored;
        }
        self.ensure_decompressed(prev.row..prev.row + 1);
        let Some(target) = self.rows[prev.row].char_at(prev.col) else {
            return AttachOutcome::Ignored;
        };
        if target.is_continuation() {
            return AttachOutcome::Ignored;
        }
        if let Some(geometry) = target.multicell() {
            return self.attach_to_block(prev, geometry, attach);
        }
        let current = if target.is_head() {
            CellWidth::Double
        } else {
            CellWidth::Single
        };
        match (current, attach.width) {
            (CellWidth::Single, CellWidth::Double) => self.widen_attached_cell(prev, attach.text),
            (CellWidth::Double, CellWidth::Single) => self.narrow_attached_cell(prev, attach.text),
            _ => {
                if self.rows[prev.row].replace_cell_text(prev.col, attach.text) {
                    AttachOutcome::Applied(current)
                } else {
                    AttachOutcome::Ignored
                }
            }
        }
    }

    /// Narrow the wide character `prev` names (a VS15 attach); see
    /// [`Self::apply_attach`].
    fn narrow_attached_cell(&mut self, prev: PrevCellRef, text: TChar) -> AttachOutcome {
        if !self.rows[prev.row].narrow_wide_head(prev.col, text) {
            return AttachOutcome::Ignored;
        }
        // The cursor was after the old end of the character: it follows the
        // new end back in. One holding a pending wrap is after the character
        // too, and is now on the blank column the narrowing left.
        let after_cell = self.next_write_column();
        if self.cursor.pos.y == prev.row && after_cell >= prev.col + 2 {
            self.cursor.pos.x = after_cell - 1;
            self.settle_wrap();
        }
        AttachOutcome::Applied(CellWidth::Single)
    }

    /// Join a code point to the text sizing block the cell `prev` names,
    /// whose geometry is `geometry`.
    ///
    /// - A code point that lands on a lower row of the block is discarded: the
    ///   block's text lives in its top row.
    /// - Otherwise the block's text becomes `attach.text` on every row, and the
    ///   block keeps its size, whatever width effect the code point had on an
    ///   ordinary cell. The exceptions are a variation selector 15 on a block
    ///   of natural width two, which halves it (its right half becomes blank
    ///   cells with the erase tag on every row and the rest is resized), and a
    ///   widening code point on an unscaled, natural-width, one-column block,
    ///   which widens it (see [`Self::widen_attached_block`]).
    /// - A text the cluster table cannot hold (or one that is not the block's
    ///   text with something added) drops the code point and keeps the block.
    fn attach_to_block(
        &mut self,
        prev: PrevCellRef,
        geometry: MulticellGeometry,
        attach: Attach,
    ) -> AttachOutcome {
        if geometry.dy() > 0 {
            return AttachOutcome::Ignored;
        }
        let start = prev.col.saturating_sub(usize::from(geometry.dx()));
        let Some(left) = self.rows[prev.row].char_at(start) else {
            return AttachOutcome::Ignored;
        };
        let (source, old_text) = (left.width_source(), *left.tchar());
        let Some(text) = self.block_text_after_attach(old_text, attach.text) else {
            return AttachOutcome::Ignored;
        };

        // Only a block that is not scaled (`s = 1`, with or without a
        // fraction), has no explicit width and is one column wide widens, as an
        // ordinary cell does. That is the segmenter's rule for a single write.
        let widens = source == WidthSource::Natural
            && geometry.rows() == 1
            && geometry.width() == 1
            && attach.width == CellWidth::Double;
        if widens {
            return self.widen_attached_block(prev, geometry, text);
        }

        let narrows = matches!(
            (source, geometry.width(), attach.width),
            (WidthSource::Natural, 2, CellWidth::Single)
        );
        let narrowed_tag = self.erase_tag();
        for offset in 0..geometry.rows() {
            let row_idx = prev.row + offset;
            if row_idx >= self.rows.len() {
                break;
            }
            let Some(row_geometry) = u8::try_from(offset)
                .ok()
                .and_then(|dy| geometry.with_offset(0, dy))
            else {
                continue;
            };
            self.ensure_decompressed(row_idx..row_idx + 1);
            if narrows {
                self.rows[row_idx].halve_block_row(start, row_geometry, text, &narrowed_tag);
            } else {
                self.rows[row_idx].replace_block_text(start, row_geometry, text);
            }
        }

        // A cursor that was past the block's right edge follows the edge in.
        let after_cell = self.next_write_column();
        if narrows && self.cursor.pos.y == prev.row && after_cell >= start + geometry.columns() {
            self.cursor.pos.x = after_cell - geometry.columns() / 2;
            self.settle_wrap();
        }
        AttachOutcome::JoinedBlock
    }

    /// The text a block holds after code points joined it.
    ///
    /// The segmenter was given only the tail of the block's `old` text (see
    /// `attach_tail`) as the previous cell, so that its per-cell byte cap does
    /// not apply to the block; `joined` is that tail with the code points
    /// added. What was added is appended to the whole of `old`, and the result
    /// is kept under the multicell caps.
    ///
    /// `None` when nothing was added (the segmenter fell back to a replacement
    /// character) or the table refuses the longer text: the code points are
    /// dropped and the block is kept.
    fn block_text_after_attach(&mut self, old: TChar, joined: TChar) -> Option<TChar> {
        let old_text = std::str::from_utf8(old.as_bytes_with(&self.clusters))
            .ok()?
            .to_owned();
        let joined_text = std::str::from_utf8(joined.as_bytes_with(&self.clusters))
            .ok()?
            .to_owned();
        let tail = unicode_cells::attach_tail(&old_text);
        let added = joined_text
            .strip_prefix(tail)
            .filter(|added| !added.is_empty())?;
        let mut text = old_text.clone();
        text.push_str(added);
        TChar::from_multicell_text(&text, &mut self.clusters)
    }

    /// Widen the narrow cell `prev` names to two columns (a VS16 or SARA AM
    /// attach); see [`Self::apply_attach`].
    fn widen_attached_cell(&mut self, prev: PrevCellRef, text: TChar) -> AttachOutcome {
        self.widen_attached(prev, text, Widened::Cell)
    }

    /// Widen the one-column block `geometry` names to two columns, as a
    /// variation selector 16 or SARA AM widens an ordinary cell: the same
    /// placement rules apply (the next cell is overwritten, the cursor
    /// advances, a block in the last column wraps or is drawn over the last two
    /// columns), and the result is the block a single write of the same text
    /// makes. The block keeps its scale, fraction and alignment.
    fn widen_attached_block(
        &mut self,
        prev: PrevCellRef,
        geometry: MulticellGeometry,
        text: TChar,
    ) -> AttachOutcome {
        let Some(origin) = MulticellGeometry::new(
            geometry.scale(),
            2,
            geometry.fractional(),
            geometry.vertical(),
            geometry.horizontal(),
            0,
            0,
        ) else {
            return AttachOutcome::Ignored;
        };
        match self.widen_attached(
            prev,
            text,
            Widened::Block {
                origin,
                current: geometry,
            },
        ) {
            AttachOutcome::Applied(_) => AttachOutcome::JoinedBlock,
            other => other,
        }
    }

    /// Write the widened pair of `pair` over the two columns at `col` of
    /// `row_idx`, in the shape `shape` says. Whatever was there is overwritten
    /// by the ordinary overwrite rules. Returns `false`, changing nothing, when
    /// the pair does not fit the row.
    fn place_widened(
        &mut self,
        row_idx: usize,
        col: usize,
        pair: &WidePair,
        shape: Widened,
    ) -> bool {
        if col + 2 > self.rows[row_idx].width() {
            return false;
        }
        // The pair overwrites two columns of `row_idx`, so a block more than one
        // row tall that has a cell in either is taken apart first, on every row
        // it covers, rows in the scrollback included.
        self.tear_tall_blocks(row_idx, col..col + 2);
        match shape {
            Widened::Cell => self.rows[row_idx].place_wide_pair(
                col,
                pair.text,
                pair.head_tag.clone(),
                pair.source,
                &pair.continuation_tag,
            ),
            Widened::Block { origin, .. } => self.rows[row_idx].place_multicell_block(
                col,
                pair.text,
                origin,
                &pair.head_tag,
                pair.source,
            ),
        }
    }

    /// Widen the narrow cell or one-column block `prev` names; see
    /// [`Self::widen_attached_cell`] and [`Self::widen_attached_block`].
    fn widen_attached(&mut self, prev: PrevCellRef, text: TChar, shape: Widened) -> AttachOutcome {
        let (row_idx, col) = (prev.row, prev.col);
        // The line the cell was written on: its own column decides, as the
        // column the write started at decided it for text (see
        // `wrap_bounds_at`). Anything that wraps lands inside the margins, so
        // the landing row uses the margin span.
        let (_, base_wrap_start_col) = self.base_wrap_bounds();
        let (wrap_col, wrap_start_col) = self.line_bounds(self.row_line_width(row_idx), col);
        let limit = wrap_col.min(self.width);
        let Some(target) = self.rows[row_idx].char_at(col) else {
            return AttachOutcome::Ignored;
        };
        let pair = WidePair {
            text,
            head_tag: target.tag().clone(),
            source: target.width_source(),
            continuation_tag: self.current_tag.clone(),
        };

        if col + 2 <= limit {
            // Checked before a placement over `col + 1` is deleted: a pair that
            // cannot be written must leave everything as it was.
            if col + 2 > self.rows[row_idx].width() {
                return AttachOutcome::Ignored;
            }
            self.clear_images_overwritten_by_text(row_idx, col + 1, 1);
            if !self.place_widened(row_idx, col, &pair, shape) {
                return AttachOutcome::Ignored;
            }
            if self.cursor.pos.y == row_idx
                && self.wrap_state == WrapState::Settled
                && self.cursor.pos.x == col + 1
            {
                self.leave_cursor_after_write(row_idx, col + 2, limit);
            }
            return AttachOutcome::Applied(CellWidth::Double);
        }

        // The cell sits in the last column, so the widened cell cannot stay
        // where it is. A cell outside the margins (the margins moved after it
        // was written) is only given its text.
        if col + 1 != limit {
            return self.store_text_without_widening(row_idx, col, text, shape);
        }

        let cursor_row = self.cursor.pos.y;
        let landing_span = if row_idx == cursor_row {
            self.landing_row_span_for_wrap(row_idx, wrap_col)
        } else {
            self.row_fresh_span(cursor_row)
        };
        let wraps = self.wrap_enabled == Decawm::AutoWrap
            && landing_span >= 2
            && (row_idx != cursor_row || self.can_line_feed_from_cursor_row());

        if wraps {
            // The cell moves to the next row. Checked before the old cell is
            // blanked, a row is pushed or scrolled, or a placement is deleted:
            // a pair that cannot be written must leave everything as it was.
            let landing_fits = if row_idx == cursor_row {
                match self.wrap_landing_row(row_idx, wrap_col) {
                    WrapLanding::Fresh => true,
                    WrapLanding::Existing(landing) => {
                        self.row_fits_wide_pair(landing, base_wrap_start_col)
                    }
                }
            } else {
                self.row_fits_wide_pair(cursor_row, base_wrap_start_col)
            };
            if !landing_fits {
                return AttachOutcome::Ignored;
            }
            // When the cursor is already on the landing row (the previous-row
            // lookup) no wrap is needed; otherwise wrap exactly as text
            // would, which marks the row a soft-wrap continuation and
            // scrolls if required.
            let target_row = if row_idx == cursor_row {
                // The cell's old column is blanked and left behind.
                self.rows[row_idx].blank_cell(col);
                self.advance_row_for_wrap_leaving(
                    row_idx,
                    base_wrap_start_col,
                    wrap_col,
                    WrappedLine::ShortOfTheEnd,
                )
            } else {
                self.blank_cell_after_its_wrap(row_idx, col);
                cursor_row
            };
            self.clear_images_overwritten_by_text(target_row, base_wrap_start_col, 2);
            let placed = self.place_widened(target_row, base_wrap_start_col, &pair, shape);
            if placed {
                let landing_end = self.wrap_column_for_row(target_row);
                self.leave_cursor_after_write(target_row, base_wrap_start_col + 2, landing_end);
            }
            let _ = self.enforce_scrollback_limit(0);
            // The old cell is blank by now, so the cell changed even if the
            // widened one could not be written; it is then a narrow blank.
            return AttachOutcome::Applied(if placed {
                CellWidth::Double
            } else {
                CellWidth::Single
            });
        }

        // No wrap: the widened cell is drawn over the last two columns and
        // the cursor is left pending wrap.
        if limit < wrap_start_col + 2 {
            return self.store_text_without_widening(row_idx, col, text, shape);
        }
        let start = limit - 2;
        if start + 2 > self.rows[row_idx].width() {
            return AttachOutcome::Ignored;
        }
        self.clear_images_overwritten_by_text(row_idx, start, 2);
        if !self.place_widened(row_idx, start, &pair, shape) {
            return AttachOutcome::Ignored;
        }
        if self.cursor.pos.y == row_idx {
            self.leave_cursor_after_write(row_idx, limit, limit);
        }
        AttachOutcome::Applied(CellWidth::Double)
    }

    /// Blank the cell at `col` of `row_idx`, which moves to a row the line has
    /// already wrapped onto. A wrap at that column recorded it as written; it
    /// is blank now, and the row below has nothing there to continue from.
    fn blank_cell_after_its_wrap(&mut self, row_idx: usize, col: usize) {
        // Read before the blank: whether the row wrapped at this column.
        let wrapped_at_cell = self.last_wrap_column(row_idx) == Some(col)
            && self
                .rows
                .get(row_idx + 1)
                .is_some_and(|below| below.join == RowJoin::ContinueLogicalLine);
        self.rows[row_idx].blank_cell(col);
        if wrapped_at_cell {
            let end = self.rows[row_idx].widened_end();
            self.rows[row_idx].carry_wrap_record(WrapRecord::Unused(col), end);
        }
    }

    /// Whether `row_idx` can hold a wide pair starting at `col`: a row that
    /// does not exist yet is pushed at the screen's width, which the wrap's
    /// span check already covers.
    fn row_fits_wide_pair(&self, row_idx: usize, col: usize) -> bool {
        self.rows
            .get(row_idx)
            .is_none_or(|row| col + 2 <= row.width())
    }

    /// Give the narrow cell at `col` the text of a widening attach that
    /// cannot widen it (it sits outside the margins, or the line is too narrow
    /// for a wide cell). The text is drawn, so the attach is `Applied`, with
    /// the narrow width the cell keeps.
    fn store_text_without_widening(
        &mut self,
        row_idx: usize,
        col: usize,
        text: TChar,
        shape: Widened,
    ) -> AttachOutcome {
        let stored = match shape {
            Widened::Cell => self.rows[row_idx].replace_cell_text(col, text),
            Widened::Block { current, .. } => {
                self.rows[row_idx].replace_block_text(col, current, text)
            }
        };
        if stored {
            AttachOutcome::Applied(CellWidth::Single)
        } else {
            AttachOutcome::Ignored
        }
    }

    /// Whether a line feed from the cursor's row would move the cursor or
    /// scroll: false below the bottom margin on the last screen row. At the
    /// bottom margin the region always scrolls, whatever its height, and with
    /// the cursor outside the margins the wrap lands on the same row.
    fn can_line_feed_from_cursor_row(&self) -> bool {
        self.is_cursor_at_scroll_region_bottom() || !self.is_cursor_on_last_screen_row()
    }
}

#[cfg(test)]
mod tests {
    //! The paths of a widening attach that the public setup cannot reach: a
    //! row whose own width is narrower than the margins' limit, so the wide
    //! pair does not fit. Rows are built that way by narrowing a row's width
    //! metadata after it was written.

    use freminal_common::buffer_states::{
        cell_width::{CellWidth, WidthSource},
        modes::{decawm::Decawm, irm::Irm},
        tchar::TChar,
        text_sizing::{FractionalScale, MulticellGeometry, TextScale, TextSizing},
        unicode_cells::Cluster,
    };

    use super::{Attach, AttachOutcome, Buffer, WrapState};
    use crate::buffer::MulticellBlock;
    use crate::buffer::images::native_size;
    use crate::cell::Cell;
    use crate::image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id,
        next_placement_instance_id,
    };
    use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;
    use std::sync::Arc;

    /// Record a one-cell sixel placement at retained row `row`, column `col`,
    /// and return its image id.
    fn put_sixel(buf: &mut Buffer, row: usize, col: usize) -> u64 {
        let id = next_image_id();
        buf.image_store_mut().insert(InlineImage {
            id,
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: 1,
            height_px: 1,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        });
        buf.place_image_at(
            id,
            row,
            col,
            native_size(1, 1),
            ImageProtocol::Sixel,
            None,
            None,
            0,
            None,
            next_placement_instance_id(),
            None,
        );
        id
    }

    fn is_placed(buf: &Buffer, id: u64) -> bool {
        buf.placements().iter().any(|p| p.key.image_id == id)
    }

    fn write(buf: &mut Buffer, text: &str) {
        let clusters: Vec<Cluster> = text
            .chars()
            .map(|c| Cluster {
                text: TChar::from(c),
                width: CellWidth::Single,
            })
            .collect();
        buf.insert_clusters(&clusters);
    }

    fn row_text(buf: &Buffer) -> Vec<String> {
        buf.rows()[0]
            .cells()
            .iter()
            .map(|cell| cell.into_utf8(buf.clusters()))
            .collect()
    }

    fn widen(buf: &mut Buffer) -> AttachOutcome {
        let prev = buf
            .previous_cell_for_attach()
            .unwrap_or_else(|| panic!("expected a previous cell"));
        let attach = Attach {
            text: TChar::from_cluster("e\u{FE0F}", buf.clusters_mut()),
            width: CellWidth::Double,
        };
        buf.apply_attach(prev, attach)
    }

    #[test]
    fn widening_in_place_is_ignored_when_the_row_cannot_hold_the_pair() {
        let mut buf = Buffer::new(10, 3);
        write(&mut buf, "ae");
        buf.rows[0].set_max_width(2);
        let before = row_text(&buf);
        let cursor = buf.cursor().pos;

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert_eq!(row_text(&buf), before, "the cell is untouched");
        assert_eq!(buf.cursor().pos, cursor);
    }

    #[test]
    fn widening_over_the_last_two_columns_is_ignored_when_the_row_cannot_hold_the_pair() {
        let mut buf = Buffer::new(5, 3);
        buf.set_wrap(Decawm::NoAutoWrap);
        write(&mut buf, "abcde");
        buf.rows[0].set_max_width(4);
        let before = row_text(&buf);
        let cursor = buf.cursor().pos;

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert_eq!(row_text(&buf), before, "the cell is untouched");
        assert_eq!(buf.cursor().pos, cursor);
    }

    #[test]
    fn a_widen_that_cannot_place_the_pair_leaves_the_image_beside_the_cell() {
        let mut buf = Buffer::new(10, 3);
        write(&mut buf, "ae");
        let id = put_sixel(&mut buf, 0, 2);
        buf.rows[0].set_max_width(2);
        assert!(is_placed(&buf, id));

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert!(
            is_placed(&buf, id),
            "the placement at the next column survives"
        );
    }

    #[test]
    fn a_last_two_columns_widen_that_cannot_place_the_pair_leaves_the_images() {
        let mut buf = Buffer::new(5, 3);
        buf.set_wrap(Decawm::NoAutoWrap);
        write(&mut buf, "abcde");
        let id = put_sixel(&mut buf, 0, 3);
        buf.rows[0].set_max_width(4);
        assert!(is_placed(&buf, id));

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert!(
            is_placed(&buf, id),
            "the placement in the columns the pair would cover survives"
        );
    }

    fn all_text(buf: &Buffer) -> Vec<Vec<String>> {
        buf.rows()
            .iter()
            .map(|row| {
                row.cells()
                    .iter()
                    .map(|cell| cell.into_utf8(buf.clusters()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_wrapping_widen_is_ignored_when_the_next_row_cannot_hold_the_pair() {
        // The cursor is pending wrap after the last column, so the wrap
        // would land on the next row, which cannot hold a wide pair.
        let mut buf = Buffer::new(5, 3);
        write(&mut buf, "abcde");
        while buf.rows.len() < 2 {
            buf.push_row(
                crate::row::RowOrigin::SoftWrap,
                crate::row::RowJoin::ContinueLogicalLine,
            );
        }
        buf.rows[1].set_max_width(1);
        let before = all_text(&buf);
        let cursor = buf.cursor().pos;
        let rows = buf.rows.len();

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert_eq!(all_text(&buf), before, "no cell was blanked or written");
        assert_eq!(buf.cursor().pos, cursor);
        assert_eq!(buf.rows.len(), rows, "no row was pushed or scrolled");
    }

    #[test]
    fn a_wrapping_widen_from_the_previous_row_leaves_everything_when_the_cursor_row_is_too_narrow()
    {
        // The mark arrives with the cursor at the start of a soft-wrapped
        // row; the cell to widen is the last one of the row above.
        let mut buf = Buffer::new(5, 3);
        write(&mut buf, "abcdef");
        let id = put_sixel(&mut buf, 1, 0);
        buf.cursor.pos.x = 0;
        buf.rows[1].set_max_width(1);
        let before = all_text(&buf);
        let cursor = buf.cursor().pos;
        assert!(is_placed(&buf, id));

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert_eq!(all_text(&buf), before, "the old cell is not blanked");
        assert!(
            is_placed(&buf, id),
            "the placement on the landing row survives"
        );
        assert_eq!(buf.cursor().pos, cursor);
    }

    /// A 6 by 3 buffer with a natural-width, one-column block holding `e` at
    /// the cursor, which `sizing` describes; the source says whether the width
    /// was named.
    fn buffer_with_block(sizing: TextSizing, source: WidthSource) -> Buffer {
        let mut buf = Buffer::new(6, 3);
        buf.insert_multicells(
            sizing,
            &[MulticellBlock {
                text: TChar::Ascii(b'e'),
                width: 1,
                source,
            }],
            Irm::Replace,
        );
        buf
    }

    fn fraction(sizing: TextSizing) -> TextSizing {
        TextSizing {
            fractional: FractionalScale::new(1, 2),
            ..sizing
        }
    }

    fn scale_of(scale: u8) -> TextSizing {
        TextSizing {
            scale: TextScale::new(scale).unwrap(),
            ..TextSizing::default()
        }
    }

    /// The columns of the block whose left cell is at column 0 of row 0.
    fn block_columns(buf: &Buffer) -> usize {
        buf.rows[0]
            .cells()
            .first()
            .and_then(Cell::multicell)
            .map_or(0, MulticellGeometry::columns)
    }

    #[test]
    fn a_later_widening_selector_widens_an_unscaled_block_with_or_without_a_fraction() {
        for sizing in [TextSizing::default(), fraction(TextSizing::default())] {
            let mut buf = buffer_with_block(sizing, WidthSource::Natural);
            assert_eq!(block_columns(&buf), 1);

            assert_eq!(widen(&mut buf), AttachOutcome::JoinedBlock);

            assert_eq!(block_columns(&buf), 2);
            let right = buf.rows[0].cells()[1].multicell().unwrap();
            assert_eq!((right.dx(), right.columns()), (1, 2));
            assert_eq!(buf.cursor().pos.x, 2, "the cursor follows the wider block");
        }
    }

    #[test]
    fn only_a_scale_above_one_counts_as_scaled_so_a_fraction_alone_still_widens() {
        let mut fractional =
            buffer_with_block(fraction(TextSizing::default()), WidthSource::Natural);
        assert_eq!(widen(&mut fractional), AttachOutcome::JoinedBlock);
        assert_eq!(block_columns(&fractional), 2);

        // A one-column block at scale 2 is two columns wide; widening it would
        // make it four.
        let mut doubled = buffer_with_block(scale_of(2), WidthSource::Natural);
        assert_eq!(widen(&mut doubled), AttachOutcome::JoinedBlock);
        assert_eq!(block_columns(&doubled), 2, "a scale of 2 never widens");

        let mut doubled_fractional = buffer_with_block(fraction(scale_of(2)), WidthSource::Natural);
        assert_eq!(widen(&mut doubled_fractional), AttachOutcome::JoinedBlock);
        assert_eq!(block_columns(&doubled_fractional), 2);
    }

    #[test]
    fn a_later_widening_selector_never_widens_an_explicit_width_block() {
        for sizing in [TextSizing::default(), fraction(TextSizing::default())] {
            let mut buf = buffer_with_block(sizing, WidthSource::Explicit);
            assert_eq!(widen(&mut buf), AttachOutcome::JoinedBlock);
            assert_eq!(block_columns(&buf), 1);
            assert_eq!(buf.cursor().pos.x, 1);
        }
    }

    #[test]
    fn a_widened_block_overwrites_the_cell_to_its_right() {
        let mut buf = buffer_with_block(fraction(TextSizing::default()), WidthSource::Natural);
        write(&mut buf, "z");
        buf.cursor.pos.x = 1;

        assert_eq!(widen(&mut buf), AttachOutcome::JoinedBlock);

        assert_eq!(row_text(&buf)[1], " ", "the cell to the right is gone");
        assert_eq!(block_columns(&buf), 2);
        assert_eq!(buf.cursor().pos.x, 2);
    }

    #[test]
    fn a_block_in_the_last_column_widens_by_wrapping_with_autowrap() {
        let mut buf = Buffer::new(4, 3);
        buf.cursor.pos.x = 3;
        buf.insert_multicells(
            fraction(TextSizing::default()),
            &[MulticellBlock {
                text: TChar::Ascii(b'e'),
                width: 1,
                source: WidthSource::Natural,
            }],
            Irm::Replace,
        );
        assert_eq!(
            (buf.cursor().pos.x, buf.wrap_state()),
            (3, WrapState::Pending),
            "pending wrap"
        );

        assert_eq!(widen(&mut buf), AttachOutcome::JoinedBlock);

        assert!(buf.rows[0].cells()[3].multicell().is_none(), "left blank");
        let moved = buf.rows[1].cells()[0].multicell().unwrap();
        assert_eq!(moved.columns(), 2);
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, 1));
    }

    #[test]
    fn a_block_in_the_last_column_widens_over_the_last_two_columns_without_autowrap() {
        let mut buf = Buffer::new(4, 3);
        buf.set_wrap(Decawm::NoAutoWrap);
        buf.cursor.pos.x = 3;
        buf.insert_multicells(
            fraction(TextSizing::default()),
            &[MulticellBlock {
                text: TChar::Ascii(b'e'),
                width: 1,
                source: WidthSource::Natural,
            }],
            Irm::Replace,
        );

        assert_eq!(widen(&mut buf), AttachOutcome::JoinedBlock);

        let left = buf.rows[0].cells()[2].multicell().unwrap();
        assert_eq!((left.dx(), left.columns()), (0, 2));
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (3, 0));
        assert_eq!(buf.wrap_state(), WrapState::Pending);
    }

    #[test]
    fn a_wrapping_widen_still_wraps_when_the_next_row_fits() {
        let mut buf = Buffer::new(5, 3);
        write(&mut buf, "abcde");

        assert_eq!(widen(&mut buf), AttachOutcome::Applied(CellWidth::Double));

        assert_eq!(buf.cursor().pos.y, 1);
        assert_eq!(buf.cursor().pos.x, 2);
        assert_eq!(all_text(&buf)[0][4], " ", "the old cell is blank");
    }
}
