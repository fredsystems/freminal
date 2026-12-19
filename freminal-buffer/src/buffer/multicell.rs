// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Drawing text sizing blocks (the kitty text sizing protocol) into the grid.
//!
//! A block is a rectangle of cells that the protocol treats as one glyph. This
//! module places blocks one row tall: it applies the protocol's wrapping rules
//! (a block that does not fit on the line either wraps to the next line or, with
//! autowrap off, backs up from the margin), the insert-mode rule, and the cursor
//! advance. The overwrite rules that ordinary text obeys when it lands on a
//! block are applied by the row, in the one place every overwritten cell passes
//! through (`Row::cleanup_wide_overwrite`), so ordinary text and blocks share
//! them.

use freminal_common::buffer_states::{
    cell_width::WidthSource,
    modes::{decawm::Decawm, declrmm::Declrmm, irm::Irm},
    tchar::TChar,
    text_sizing::{MulticellGeometry, TextScale, TextSizing},
};

use crate::row::{RowJoin, RowOrigin};

use super::{Buffer, row_wrap_bounds};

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

impl Buffer {
    /// The `(wrap_col, wrap_start_col)` of the line a block is placed on.
    ///
    /// With DECLRMM active and the cursor inside the left and right margins
    /// (the column after the right margin counts: it is the pending-wrap
    /// position), the line is the margin span. Otherwise it is the whole width.
    const fn multicell_line_bounds(&self) -> (usize, usize) {
        if matches!(self.declrmm_enabled, Declrmm::Enabled) {
            let (left, right) = (self.scroll_region_left, self.scroll_region_right);
            let x = self.cursor.pos.x;
            if x >= left && x <= right + 1 {
                return (right + 1, left);
            }
        }
        (self.width, 0)
    }

    /// Draw `blocks` at the cursor, one after another, as one text sizing
    /// sequence.
    ///
    /// Each block is placed like a wide character is: it must fit on the line
    /// (see `multicell_line_bounds`), and a block wider than the whole line is
    /// discarded. When it does not fit in what is left of the line, then with
    /// DECAWM set it is drawn at the start of the next line, which is entered
    /// as a soft wrap (scrolling if need be); with DECAWM reset the cursor
    /// first moves back so that the block ends at the right margin, and the
    /// block overwrites what is there. In insert mode the block's columns are
    /// opened first, as ICH opens them. The cursor ends the width of the block
    /// to the right of where it started, on the same row, and is in the
    /// pending-wrap state when that is the end of the line.
    ///
    /// Only blocks of scale 1 (one row tall) are drawn; a sizing with a larger
    /// scale draws nothing.
    pub fn insert_multicells(
        &mut self,
        sizing: TextSizing,
        blocks: &[MulticellBlock],
        insert_mode: Irm,
    ) {
        if sizing.scale != TextScale::default() {
            return;
        }

        // First write into row 0 turns it into a real logical line, as for text.
        if self.cursor.pos.y == 0 && self.rows[0].origin == RowOrigin::ScrollFill {
            let row = &mut self.rows[0];
            row.origin = RowOrigin::HardBreak;
            row.join = RowJoin::NewLogicalLine;
        }

        for block in blocks {
            self.place_multicell_block(sizing, *block, insert_mode);
        }
        // PTY always at scroll_offset=0; return value is always 0 here.
        let _ = self.enforce_scrollback_limit(0);
    }

    /// Place one block; see [`Buffer::insert_multicells`].
    fn place_multicell_block(&mut self, sizing: TextSizing, block: MulticellBlock, irm: Irm) {
        let Some(origin) = MulticellGeometry::origin(sizing, block.width) else {
            return;
        };
        let columns = origin.columns();

        let (base_wrap_col, base_wrap_start_col) = self.multicell_line_bounds();
        let mut row_idx = self.cursor.pos.y;
        let mut col = self.cursor.pos.x;
        let (wrap_col, wrap_start_col) = row_wrap_bounds(
            self.row_is_double_width(row_idx),
            base_wrap_col,
            base_wrap_start_col,
        );
        let limit = wrap_col.min(self.width);
        if columns > self.fresh_span_of(wrap_col, wrap_start_col) {
            return;
        }

        if col + columns > limit {
            if self.wrap_enabled == Decawm::NoAutoWrap {
                // Back up from the margin; the block overwrites what is there.
                col = limit - columns;
            } else {
                // Wrap only if the block fits the row the wrap lands on, so a
                // block no row can hold adds no blank line.
                let landing_span =
                    self.landing_row_span_for_wrap(row_idx, base_wrap_col, base_wrap_start_col);
                if columns > landing_span {
                    return;
                }
                row_idx = self.advance_row_for_wrap(row_idx, wrap_start_col);
                col = wrap_start_col;
            }
        }

        self.push_missing_insert_row(row_idx, col, wrap_start_col);
        self.cursor.pos.x = col;
        self.cursor.pos.y = row_idx;

        if irm.is_insert() {
            let right = if self.declrmm_enabled == Declrmm::Enabled {
                self.scroll_region_right + 1
            } else {
                self.width
            };
            let erase_tag = self.erase_tag();
            self.rows[row_idx].blank_multicells_split_by_insert(col, columns, right, &erase_tag);
            self.insert_spaces(columns);
        }

        self.clear_images_overwritten_by_text(row_idx, col, columns);

        let tag = self.current_tag.clone();
        if self.rows[row_idx].place_multicell_block(col, block.text, origin, &tag, block.source) {
            self.cursor.pos.x = col + columns;
        }
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::{
        cell_width::CellWidth,
        text_sizing::{ExplicitWidth, FractionalScale},
        unicode_cells::Attach,
    };

    use super::*;
    use crate::{buffer::AttachOutcome, cell::Cell};

    fn sizing() -> TextSizing {
        TextSizing::default()
    }

    fn block(c: u8, width: u8) -> MulticellBlock {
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
    fn a_scale_above_one_draws_nothing() {
        let mut buf = Buffer::new(10, 3);
        let scaled = TextSizing {
            scale: TextScale::new(2).unwrap(),
            ..TextSizing::default()
        };
        buf.insert_multicells(scaled, &[block(b'a', 1)], Irm::Replace);
        assert_eq!(buf.cursor.pos.x, 0);
        assert_eq!(buf.rows[0].stored_cell_count(), 0);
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
        assert_eq!(buf.cursor.pos.x, 6);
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
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (6, 0));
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
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (10, 1));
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
}
