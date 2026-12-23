// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The oracle for a rectangular attribute change.
//!
//! An attribute change rewrites format tags and nothing else, and only inside
//! the extent it names. This oracle reads the rows before and after and holds
//! the buffer to what that promises, without redoing the change:
//!
//! - **Text is untouched.** Every cell that existed keeps its text, role,
//!   width source and block geometry, and every row keeps its line width.
//! - **Rows outside the rows the corners name keep their tags.** The corners
//!   resolve to a row band by clamping (to the scroll region under origin
//!   mode, to the screen otherwise); a band whose top is below its bottom
//!   changes nothing. Scrollback rows are outside every band, so history is
//!   never touched.
//! - **Cells outside the columns keep their tags**: the rectangle's columns,
//!   or in the stream the part of the first row left of the left corner and
//!   the part of the last row right of the right corner. Under origin mode
//!   the columns are the corners resolved against the margins (the scroll
//!   region's rows; the left and right margins when DECLRMM is enabled, the
//!   full width otherwise), as the sequence defines them. A cell of a text
//!   sizing block is held to the column of its row's leftmost block cell
//!   (`dx == 0`), which decides for the whole row of the block.
//! - **The head of a wide glyph decides.** A continuation keeps its own tag
//!   (default when written) and the change runs on each half's own tag, so the
//!   halves need not end up equal. A continuation's tag changes only when its
//!   head's tag changed, or when the head's column is in the extent (the change
//!   ran on a head that already had the new rendition).
//! - **Padding is bounded.** Only the rectangle stores cells, only on rows of
//!   the band, only default blanks, and no row grows past the screen's width;
//!   the buffer holds no more rows than before unless it was younger than the
//!   screen, and then no more than the screen's height.
//!
//! That is every promise the operation makes about what it must leave alone,
//! and it is checked after every operation on every row. What it changes
//! inside the extent is left to the buffer's own tests and to the existing
//! structure oracles (blocks whole, wide glyphs whole, flatten equal to the
//! full merge), which run after this operation like any other.

use freminal_buffer::{buffer::Buffer, cell::Cell, row::LineWidth};
use freminal_common::buffer_states::{
    attribute_change_extent::AttributeChangeExtent,
    modes::{declrmm::Declrmm, decom::Decom},
    tchar::TChar,
    terminal_output::RectangleParams,
};

use super::oracles::OracleFailure;

/// What the oracle needs from before the operation.
pub struct AttributeSnapshot {
    area: RectangleParams,
    extent: AttributeChangeExtent,
    origin_mode: Decom,
    region: (usize, usize),
    /// The columns the corners resolve against: the left and right margins
    /// under origin mode with DECLRMM enabled, the full width otherwise.
    columns: (usize, usize),
    height: usize,
    width: usize,
    /// Index among the retained rows of the first visible row.
    window_start: usize,
    rows: Vec<(Vec<Cell>, LineWidth)>,
}

/// A 1-based corner parameter resolved onto `min..=max` (`None` and 0 are
/// `default`), as the sequence defines it.
fn resolve(value: Option<usize>, default: usize, min: usize, max: usize) -> usize {
    match value {
        None | Some(0) => default,
        Some(p) => (min + (p - 1)).clamp(min, max.max(min)),
    }
}

impl AttributeSnapshot {
    /// Read the buffer before an attribute change.
    #[must_use]
    pub fn capture(buffer: &Buffer, area: RectangleParams, extent: AttributeChangeExtent) -> Self {
        let rows = buffer
            .rows()
            .iter()
            .map(|row| (row.cells().to_vec(), row.line_width))
            .collect::<Vec<_>>();
        let origin_mode = buffer.is_decom_enabled();
        let columns = if origin_mode == Decom::OriginMode
            && buffer.is_declrmm_enabled() == Declrmm::Enabled
        {
            buffer.left_right_margins()
        } else {
            (0, buffer.terminal_width().saturating_sub(1))
        };
        Self {
            area,
            extent,
            origin_mode,
            region: buffer.scroll_region(),
            columns,
            height: buffer.terminal_height(),
            width: buffer.terminal_width(),
            window_start: rows.len() - buffer.visible_rows(0).len(),
            rows,
        }
    }

    /// The first and last row of the window the corners name, `None` when the
    /// rectangle names nothing.
    fn band(&self) -> Option<(usize, usize)> {
        let (min, max) = if self.origin_mode == Decom::OriginMode {
            self.region
        } else {
            (0, self.height.saturating_sub(1))
        };
        let top = resolve(self.area.top, min, min, max);
        let bottom = resolve(self.area.bottom, max, min, max);
        (top <= bottom).then_some((top, bottom))
    }

    /// Whether a cell at `column` of window row `y` is in the extent's columns.
    fn column_may_change(&self, y: usize, top: usize, bottom: usize, column: usize) -> bool {
        let (min, max) = self.columns;
        let left = resolve(self.area.left, min, min, max);
        let right = resolve(self.area.right, max, min, max);
        match self.extent {
            AttributeChangeExtent::Rectangle => (left..=right).contains(&column),
            // The stream wraps at the screen's edges, not the margins.
            AttributeChangeExtent::Stream => {
                (y != top || column >= left) && (y != bottom || column <= right)
            }
        }
    }

    /// Whether the cell at `column` of retained row `y` is in the extent.
    fn in_extent(&self, in_band: bool, y: Option<usize>, column: usize) -> bool {
        match (in_band, self.band(), y) {
            (true, Some((top, bottom)), Some(y)) => self.column_may_change(y, top, bottom, column),
            _ => false,
        }
    }

    /// Check the buffer after the operation against the capture.
    ///
    /// # Errors
    /// Returns the first rule broken, with the retained-row index and column.
    pub fn check(&self, buffer: &Buffer) -> Result<(), OracleFailure> {
        let after = buffer.rows();
        let grown = after.len().saturating_sub(self.rows.len());
        if after.len() < self.rows.len()
            || (grown > 0
                && (self.extent == AttributeChangeExtent::Stream
                    || after.len() > self.height.max(self.rows.len())))
        {
            return Err(OracleFailure::AttributeChangeRowCount);
        }
        let band = self.band();
        for (index, row) in after.iter().enumerate() {
            let before = self.rows.get(index);
            let y = index.checked_sub(self.window_start);
            let in_band = match (band, y) {
                (Some((top, bottom)), Some(y)) => (top..=bottom).contains(&y),
                _ => false,
            };
            let empty: &[Cell] = &[];
            let old = before.map_or(empty, |(cells, _)| cells.as_slice());
            if let Some((_, line_width)) = before
                && *line_width != row.line_width
            {
                return Err(OracleFailure::AttributeChangeText { row: index });
            }
            self.check_row(index, row.cells(), old, in_band, y)?;
        }
        Ok(())
    }

    fn check_row(
        &self,
        index: usize,
        now: &[Cell],
        old: &[Cell],
        in_band: bool,
        y: Option<usize>,
    ) -> Result<(), OracleFailure> {
        let grew = now.len() > old.len();
        if now.len() < old.len() || (grew && (!in_band || now.len() > self.width.max(old.len()))) {
            return Err(OracleFailure::AttributeChangeRowCount);
        }
        for (column, cell) in now.iter().enumerate() {
            let Some(was) = old.get(column) else {
                // A stored blank: default text, nothing else.
                if *cell.tchar() != TChar::Space || cell.multicell().is_some() {
                    return Err(OracleFailure::AttributeChangeText { row: index });
                }
                continue;
            };
            if cell.tchar() != was.tchar()
                || cell.role() != was.role()
                || cell.width_source() != was.width_source()
                || cell.multicell() != was.multicell()
            {
                return Err(OracleFailure::AttributeChangeText { row: index });
            }
            if cell.tag() == was.tag() {
                continue;
            }
            if cell.is_continuation() {
                // The head decides: it changed, or its column is in the extent
                // and it already had the new rendition.
                let head = column.checked_sub(1);
                let head_changed = head.and_then(|h| now.get(h).zip(old.get(h))).is_some_and(
                    |(head_now, head_was)| head_now.is_head() && head_now.tag() != head_was.tag(),
                );
                let head_in_extent = head
                    .and_then(|h| now.get(h).map(|cell| (h, cell)))
                    .is_some_and(|(h, cell)| cell.is_head() && self.in_extent(in_band, y, h));
                if !(head_changed || head_in_extent) {
                    return Err(OracleFailure::AttributeChangeSplitGlyph { row: index, column });
                }
                continue;
            }
            // A block cell follows its row's leftmost block cell.
            let decisive = cell.multicell().map_or(column, |geometry| {
                column.saturating_sub(usize::from(geometry.dx()))
            });
            if !self.in_extent(in_band, y, decisive) {
                return Err(OracleFailure::AttributeChangeOutsideExtent { row: index, column });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_buffer::buffer::MulticellBlock;
    use freminal_common::buffer_states::{
        cell_width::WidthSource,
        fonts::FontWeight,
        format_tag::FormatTag,
        modes::irm::Irm,
        terminal_output::RectangleParams,
        text_sizing::{TextScale, TextSizing},
    };
    use freminal_common::colors::TerminalColor;

    fn filled() -> Buffer {
        let mut buffer = Buffer::new(10, 5);
        buffer.insert_text(&vec![TChar::Ascii(b'a'); 40]);
        buffer
    }

    fn area(top: usize, left: usize, bottom: usize, right: usize) -> RectangleParams {
        RectangleParams {
            top: Some(top),
            left: Some(left),
            bottom: Some(bottom),
            right: Some(right),
        }
    }

    fn red(buffer: &mut Buffer, rectangle: RectangleParams, extent: AttributeChangeExtent) {
        buffer.change_attributes(rectangle, extent, &|tag| {
            tag.colors.set_background_color(TerminalColor::Red);
        });
    }

    #[test]
    fn a_change_inside_its_extent_passes_in_both_extents() {
        for extent in [
            AttributeChangeExtent::Stream,
            AttributeChangeExtent::Rectangle,
        ] {
            let mut buffer = filled();
            let rectangle = area(2, 3, 4, 6);
            let before = AttributeSnapshot::capture(&buffer, rectangle, extent);
            red(&mut buffer, rectangle, extent);
            assert_eq!(before.check(&buffer), Ok(()), "{extent:?}");
        }
    }

    #[test]
    fn rectangle_padding_on_the_empty_rows_passes() {
        let mut buffer = filled();
        let rectangle = area(1, 1, 5, 10);
        let before =
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle);
        red(&mut buffer, rectangle, AttributeChangeExtent::Rectangle);
        assert_eq!(before.check(&buffer), Ok(()));
    }

    #[test]
    fn a_tag_changed_on_a_row_outside_the_corners_is_reported() {
        let mut buffer = filled();
        let declared = area(1, 1, 2, 10);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle);
        // The buffer changes rows 3 to 4 instead.
        red(
            &mut buffer,
            area(3, 1, 4, 10),
            AttributeChangeExtent::Rectangle,
        );
        assert!(matches!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeOutsideExtent { row: 2, column: 0 })
        ));
    }

    #[test]
    fn a_tag_changed_outside_the_columns_is_reported() {
        let mut buffer = filled();
        let declared = area(1, 3, 2, 5);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle);
        red(
            &mut buffer,
            area(1, 3, 2, 6),
            AttributeChangeExtent::Rectangle,
        );
        assert!(matches!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeOutsideExtent { row: 0, column: 5 })
        ));
    }

    #[test]
    fn a_stream_change_past_its_last_row_is_reported() {
        let mut buffer = filled();
        let declared = area(1, 4, 2, 6);
        let before = AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Stream);
        // A stream ending at column 9 of row 2 changes cells right of the sixth column.
        red(&mut buffer, area(1, 4, 2, 9), AttributeChangeExtent::Stream);
        assert!(matches!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeOutsideExtent { row: 1, column: 6 })
        ));
    }

    #[test]
    fn a_rectangle_naming_nothing_must_change_nothing() {
        let mut buffer = filled();
        let declared = area(3, 1, 2, 10);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle);
        red(
            &mut buffer,
            area(2, 1, 3, 10),
            AttributeChangeExtent::Rectangle,
        );
        assert!(matches!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeOutsideExtent { .. })
        ));
    }

    #[test]
    fn altered_text_is_reported() {
        let mut buffer = filled();
        let rectangle = area(1, 1, 1, 10);
        let before =
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle);
        buffer.set_cursor_pos(Some(0), Some(0));
        buffer.insert_text(&[TChar::Ascii(b'b')]);
        assert_eq!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeText { row: 0 })
        );
    }

    fn red_tag() -> FormatTag {
        let mut tag = FormatTag::default();
        tag.colors.set_background_color(TerminalColor::Red);
        tag
    }

    fn bold(buffer: &mut Buffer, rectangle: RectangleParams, extent: AttributeChangeExtent) {
        buffer.change_attributes(rectangle, extent, &|tag| tag.font_weight = FontWeight::Bold);
    }

    /// `a`, a wide glyph on columns 1 and 2 whose head is red, `b`.
    fn red_glyph() -> Buffer {
        let mut buffer = Buffer::new(10, 5);
        buffer.insert_text(&[TChar::Ascii(b'a')]);
        buffer.set_format(red_tag());
        buffer.insert_text(&[TChar::from('\u{4e2d}')]);
        buffer.set_format(FormatTag::default());
        buffer.insert_text(&[TChar::Ascii(b'b')]);
        buffer
    }

    #[test]
    fn a_wide_glyph_whose_halves_end_up_with_different_tags_passes() {
        let mut buffer = red_glyph();
        let rectangle = area(1, 1, 1, 10);
        let before =
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle);
        // The head is red and bold, the continuation (default when written) bold.
        bold(&mut buffer, rectangle, AttributeChangeExtent::Rectangle);
        assert_ne!(
            buffer.rows()[0].cells()[1].tag(),
            buffer.rows()[0].cells()[2].tag()
        );
        assert_eq!(before.check(&buffer), Ok(()));
    }

    #[test]
    fn a_continuation_changing_under_a_head_that_already_matches_passes() {
        let mut buffer = red_glyph();
        let rectangle = area(1, 2, 1, 3);
        let before =
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle);
        // The head was red already and does not change; the continuation does.
        red(&mut buffer, rectangle, AttributeChangeExtent::Rectangle);
        assert_eq!(before.check(&buffer), Ok(()));
    }

    #[test]
    fn a_continuation_changed_without_its_head_in_the_extent_is_reported() {
        let mut buffer = red_glyph();
        let declared = area(1, 4, 1, 10);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle);
        // The head (already red) is unchanged and left of the declared columns;
        // the continuation changes.
        red(
            &mut buffer,
            area(1, 2, 1, 3),
            AttributeChangeExtent::Rectangle,
        );
        assert_eq!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeSplitGlyph { row: 0, column: 2 })
        );
    }

    /// `ab`, then a block two columns wide and two rows tall at columns 2 and 3.
    fn blocked() -> Buffer {
        let mut buffer = Buffer::new(10, 5);
        buffer.insert_text(&[TChar::Ascii(b'a'), TChar::Ascii(b'b')]);
        buffer.insert_multicells(
            TextSizing {
                scale: TextScale::new(2).unwrap(),
                ..TextSizing::default()
            },
            &[MulticellBlock {
                text: TChar::Ascii(b'x'),
                width: 1,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
        buffer
    }

    #[test]
    fn a_block_row_changed_from_outside_the_extent_is_reported() {
        let mut buffer = blocked();
        let declared = area(1, 1, 1, 2);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle);
        // The block's leftmost cell (column 2) is outside the declared columns.
        red(
            &mut buffer,
            area(1, 3, 1, 3),
            AttributeChangeExtent::Rectangle,
        );
        assert_eq!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeOutsideExtent { row: 0, column: 2 })
        );
    }

    #[test]
    fn a_block_row_changed_from_its_leftmost_cell_passes() {
        let mut buffer = blocked();
        let declared = area(1, 3, 1, 3);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle);
        red(&mut buffer, declared, AttributeChangeExtent::Rectangle);
        assert_eq!(before.check(&buffer), Ok(()));
    }

    /// Origin mode with the left and right margins on columns 3 to 8.
    fn margined() -> Buffer {
        let mut buffer = filled();
        buffer.set_declrmm(Declrmm::Enabled);
        buffer.set_left_right_margins(3, 8);
        buffer.set_decom(Decom::OriginMode);
        buffer
    }

    #[test]
    fn under_origin_mode_the_columns_are_resolved_against_the_margins() {
        for extent in [
            AttributeChangeExtent::Rectangle,
            AttributeChangeExtent::Stream,
        ] {
            let mut buffer = margined();
            let declared = area(1, 1, 1, 2);
            let before = AttributeSnapshot::capture(&buffer, declared, extent);
            red(&mut buffer, declared, extent);
            assert_eq!(before.check(&buffer), Ok(()), "{extent:?}");
        }
    }

    #[test]
    fn under_origin_mode_a_change_past_the_margin_relative_columns_is_reported() {
        let mut buffer = margined();
        let declared = area(1, 1, 1, 2);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle);
        // Columns 3 to 5 instead of 3 and 4.
        red(
            &mut buffer,
            area(1, 1, 1, 3),
            AttributeChangeExtent::Rectangle,
        );
        assert_eq!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeOutsideExtent { row: 0, column: 4 })
        );
    }
}
