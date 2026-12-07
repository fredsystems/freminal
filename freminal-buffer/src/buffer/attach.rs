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

use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cell_width::{CellWidth, WidthSource},
    modes::{decawm::Decawm, declrmm::Declrmm},
    tchar::TChar,
    unicode_cells::Attach,
};

use crate::row::RowJoin;

use super::{Buffer, WrapLanding, row_wrap_bounds};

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
    /// [`Buffer::clusters`].
    pub text: TChar,
    /// The columns the cell occupies.
    pub width: CellWidth,
    /// Where that width came from.
    pub source: WidthSource,
}

/// What [`Buffer::apply_attach`] did with an attach.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachOutcome {
    /// The cell was rewritten (and widened or narrowed if its width changed).
    /// The width is the one the cell has now, which differs from the width the
    /// attach asked for when a widen could only store the text.
    Applied(CellWidth),
    /// The cell was left exactly as it was: it holds an image, is a wide
    /// character's continuation, or no longer exists, or a widen, narrow or
    /// text rewrite could not be carried out (the row cannot hold the wide
    /// pair, or the cell cannot be rewritten). Nothing next to the cell was
    /// changed either: no image was cleared and no row was added or scrolled.
    Ignored,
}

impl Buffer {
    /// The margin-derived `(wrap_col, wrap_start_col)` before any per-row
    /// DECDWL/DECDHL halving: the right margin plus one and the left margin
    /// under DECLRMM, otherwise the screen width and zero.
    const fn base_wrap_bounds(&self) -> (usize, usize) {
        if matches!(self.declrmm_enabled, Declrmm::Enabled) {
            (self.scroll_region_right + 1, self.scroll_region_left)
        } else {
            (self.width, 0)
        }
    }

    /// The cell a code point arriving now would attach to, or `None` when it
    /// would start a cell of its own (or be discarded, if it has no width).
    ///
    /// The answer is positional; no memory of what was last written is kept, so
    /// cursor motion needs no special handling:
    ///
    /// - the cell at `x - 1` on the cursor's row (in the pending-wrap state `x`
    ///   is the wrap column, so this is the last column);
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
    #[must_use]
    pub fn previous_cell_for_attach(&self) -> Option<PrevCellRef> {
        let (x, y) = (self.cursor.pos.x, self.cursor.pos.y);
        let (base_wrap_col, base_wrap_start_col) = self.base_wrap_bounds();
        let (_, wrap_start_col) = row_wrap_bounds(
            self.row_is_double_width(y),
            base_wrap_col,
            base_wrap_start_col,
        );
        let (row_idx, col) = if x == wrap_start_col {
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
            (y, x.min(self.width).checked_sub(1)?)
        } else {
            return None;
        };
        if row_idx >= self.rows.len() {
            return None;
        }

        let cells = self.row_cells_for_read(row_idx);
        let mut head_col = col;
        while cells.get(head_col)?.is_continuation() {
            head_col = head_col.checked_sub(1)?;
        }
        let head = cells.get(head_col)?;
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
        })
    }

    /// The last column a row holds text in before it wraps: its wrap column
    /// (halved on a DECDWL/DECDHL row, bounded by the right margin under
    /// DECLRMM) minus one. `None` for a row with no columns.
    fn last_wrap_column(&self, row_idx: usize) -> Option<usize> {
        let (base_wrap_col, base_wrap_start_col) = self.base_wrap_bounds();
        let (wrap_col, _) = row_wrap_bounds(
            self.row_is_double_width(row_idx),
            base_wrap_col,
            base_wrap_start_col,
        );
        wrap_col.min(self.width).checked_sub(1)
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
    /// A cell holding an image is left exactly as it is: its text is not
    /// rewritten and its width does not change, so the image is neither
    /// disturbed nor re-stamped. Placeholder cells for the Kitty Unicode
    /// placeholder protocol are image cells, so a diacritic that arrives after
    /// its placeholder was already placed is dropped here.
    ///
    /// The result says whether the cell changed, so a caller does not treat
    /// dropped text as drawn. It is [`AttachOutcome::Ignored`] for every path
    /// that leaves the cell exactly as it was: an image cell, a continuation,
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
        if target.has_image() || target.is_continuation() {
            return AttachOutcome::Ignored;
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
        if self.cursor.pos.y == prev.row && self.cursor.pos.x >= prev.col + 2 {
            self.cursor.pos.x -= 1;
        }
        AttachOutcome::Applied(CellWidth::Single)
    }

    /// Widen the narrow cell `prev` names to two columns (a VS16 or SARA AM
    /// attach); see [`Self::apply_attach`].
    fn widen_attached_cell(&mut self, prev: PrevCellRef, text: TChar) -> AttachOutcome {
        let (row_idx, col) = (prev.row, prev.col);
        let (base_wrap_col, base_wrap_start_col) = self.base_wrap_bounds();
        let (wrap_col, wrap_start_col) = row_wrap_bounds(
            self.row_is_double_width(row_idx),
            base_wrap_col,
            base_wrap_start_col,
        );
        let limit = wrap_col.min(self.width);
        let Some(target) = self.rows[row_idx].char_at(col) else {
            return AttachOutcome::Ignored;
        };
        let head_tag = target.tag().clone();
        let source = target.width_source();
        let continuation_tag = self.current_tag.clone();

        if col + 2 <= limit {
            // Checked before the image at `col + 1` is destroyed: a pair that
            // cannot be written must leave everything as it was.
            if col + 2 > self.rows[row_idx].width() {
                return AttachOutcome::Ignored;
            }
            self.clear_images_for_attach(row_idx, col + 1, 1);
            if !self.rows[row_idx].place_wide_pair(col, text, head_tag, source, &continuation_tag) {
                return AttachOutcome::Ignored;
            }
            if self.cursor.pos.y == row_idx && self.cursor.pos.x == col + 1 {
                self.cursor.pos.x += 1;
            }
            return AttachOutcome::Applied(CellWidth::Double);
        }

        // The cell sits in the last column, so the widened cell cannot stay
        // where it is. A cell outside the margins (the margins moved after it
        // was written) is only given its text.
        if col + 1 != limit {
            return self.store_text_without_widening(row_idx, col, text);
        }

        let cursor_row = self.cursor.pos.y;
        let landing_span = if row_idx == cursor_row {
            self.landing_row_span_for_wrap(row_idx, base_wrap_col, base_wrap_start_col)
        } else {
            self.row_fresh_span(cursor_row, base_wrap_col, base_wrap_start_col)
        };
        let wraps = self.wrap_enabled == Decawm::AutoWrap
            && landing_span >= 2
            && (row_idx != cursor_row || self.can_line_feed_from_cursor_row());

        if wraps {
            // The cell moves to the next row. Checked before the old cell is
            // blanked, a row is pushed or scrolled, or an image is destroyed:
            // a pair that cannot be written must leave everything as it was.
            let landing_fits = if row_idx == cursor_row {
                match self.wrap_landing_row(row_idx) {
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
            self.rows[row_idx].blank_cell(col);
            let target_row = if row_idx == cursor_row {
                self.advance_row_for_wrap(row_idx, base_wrap_start_col)
            } else {
                cursor_row
            };
            self.clear_images_for_attach(target_row, base_wrap_start_col, 2);
            let placed = self.rows[target_row].place_wide_pair(
                base_wrap_start_col,
                text,
                head_tag,
                source,
                &continuation_tag,
            );
            if placed {
                self.cursor.pos.y = target_row;
                self.cursor.pos.x = base_wrap_start_col + 2;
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
            return self.store_text_without_widening(row_idx, col, text);
        }
        let start = limit - 2;
        if start + 2 > self.rows[row_idx].width() {
            return AttachOutcome::Ignored;
        }
        self.clear_images_for_attach(row_idx, start, 2);
        if !self.rows[row_idx].place_wide_pair(start, text, head_tag, source, &continuation_tag) {
            return AttachOutcome::Ignored;
        }
        if self.cursor.pos.y == row_idx {
            self.cursor.pos.x = limit;
        }
        AttachOutcome::Applied(CellWidth::Double)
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
    ) -> AttachOutcome {
        if self.rows[row_idx].replace_cell_text(col, text) {
            AttachOutcome::Applied(CellWidth::Single)
        } else {
            AttachOutcome::Ignored
        }
    }

    /// Whether a line feed from the cursor's row would move the cursor or
    /// scroll: false below the bottom margin on the last screen row, and at the
    /// bottom margin of a region that cannot scroll.
    fn can_line_feed_from_cursor_row(&self) -> bool {
        if !self.is_cursor_at_scroll_region_bottom() {
            return !self.is_cursor_on_last_screen_row();
        }
        let is_full_screen_region = self.scroll_region_top == 0
            && self.scroll_region_bottom == self.height.saturating_sub(1);
        (self.kind == BufferType::Primary && is_full_screen_region)
            || self.scroll_region_top < self.scroll_region_bottom
    }

    /// Delete the sixel and iTerm2 placements over columns `[col, col + span)`
    /// of `row_idx`, and keep the image-cell count right for the placeholder
    /// cells that are overwritten without being destroyed, as the text insert
    /// path does before it writes.
    fn clear_images_for_attach(&mut self, row_idx: usize, col: usize, span: usize) {
        self.clear_images_overwritten_by_text(row_idx, col, span);
        if self.image_cell_count == 0 {
            return;
        }
        let overwritten = self.rows[row_idx].count_image_cells_in_range(col, col + span);
        self.image_cell_count = self.image_cell_count.saturating_sub(overwritten);
    }
}

#[cfg(test)]
mod tests {
    //! The paths of a widening attach that the public setup cannot reach: a
    //! row whose own width is narrower than the margins' limit, so the wide
    //! pair does not fit. Rows are built that way by narrowing a row's width
    //! metadata after it was written.

    use freminal_common::buffer_states::{
        cell_width::CellWidth, format_tag::FormatTag, modes::decawm::Decawm, tchar::TChar,
        unicode_cells::Cluster,
    };

    use super::{Attach, AttachOutcome, Buffer};
    use crate::image_store::{ImagePlacement, ImageProtocol};

    const fn placement() -> ImagePlacement {
        ImagePlacement {
            image_id: 5,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: Some(1),
            z_index: 0,
            source_crop: None,
            placement_instance: 9,
            subcell_offset: None,
        }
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
        buf.set_image_cell_at(0, 2, placement(), FormatTag::default());
        buf.rows[0].set_max_width(2);
        assert_eq!(buf.image_cell_count, 1);

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert!(
            buf.rows()[0].cells()[2].image_placement().is_some(),
            "the image at the next column survives"
        );
        assert_eq!(buf.image_cell_count, 1);
    }

    #[test]
    fn a_last_two_columns_widen_that_cannot_place_the_pair_leaves_the_images() {
        let mut buf = Buffer::new(5, 3);
        buf.set_wrap(Decawm::NoAutoWrap);
        write(&mut buf, "abcde");
        buf.set_image_cell_at(0, 3, placement(), FormatTag::default());
        buf.rows[0].set_max_width(4);
        assert_eq!(buf.image_cell_count, 1);

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert!(
            buf.rows()[0].cells()[3].image_placement().is_some(),
            "the image in the columns the pair would cover survives"
        );
        assert_eq!(buf.image_cell_count, 1);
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
        buf.set_image_cell_at(1, 0, placement(), FormatTag::default());
        buf.cursor.pos.x = 0;
        buf.rows[1].set_max_width(1);
        let before = all_text(&buf);
        let cursor = buf.cursor().pos;
        assert_eq!(buf.image_cell_count, 1);

        assert_eq!(widen(&mut buf), AttachOutcome::Ignored);

        assert_eq!(all_text(&buf), before, "the old cell is not blanked");
        assert!(
            buf.rows()[1].cells()[0].image_placement().is_some(),
            "the image on the landing row survives"
        );
        assert_eq!(buf.image_cell_count, 1);
        assert_eq!(buf.cursor().pos, cursor);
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
