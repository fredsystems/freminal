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
//! - **Cells outside the columns keep their tags** when origin mode is off
//!   (under it the margins would have to be read as well): the rectangle's
//!   columns, or in the stream the part of the first row left of the left
//!   corner and the part of the last row right of the right corner. A
//!   continuation cell and a block cell are exempt, because the head decides
//!   for a wide glyph and the leftmost block cell decides for a block row, so
//!   those cells legitimately change from a column outside the extent.
//! - **A wide glyph keeps one tag**: if either half's tag changed, both halves
//!   now agree.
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
    attribute_change_extent::AttributeChangeExtent, modes::decom::Decom, tchar::TChar,
    terminal_output::RectangleParams,
};

use super::oracles::OracleFailure;

/// What the oracle needs from before the operation.
pub struct AttributeSnapshot {
    area: RectangleParams,
    extent: AttributeChangeExtent,
    origin_mode: Decom,
    region: (usize, usize),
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
        Self {
            area,
            extent,
            origin_mode: buffer.is_decom_enabled(),
            region: buffer.scroll_region(),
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

    /// Whether a cell at `column` of window row `y` may change by column,
    /// `true` when the columns are not checked.
    fn column_may_change(&self, y: usize, top: usize, bottom: usize, column: usize) -> bool {
        if self.origin_mode == Decom::OriginMode {
            return true;
        }
        let last = self.width.saturating_sub(1);
        let left = resolve(self.area.left, 0, 0, last);
        let right = resolve(self.area.right, last, 0, last);
        match self.extent {
            AttributeChangeExtent::Rectangle => (left..=right).contains(&column),
            AttributeChangeExtent::Stream => {
                (y != top || column >= left) && (y != bottom || column <= right)
            }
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
            self.check_row(index, row.cells(), old, in_band, band, y)?;
        }
        Ok(())
    }

    fn check_row(
        &self,
        index: usize,
        now: &[Cell],
        old: &[Cell],
        in_band: bool,
        band: Option<(usize, usize)>,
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
            let exempt = cell.is_continuation() || cell.multicell().is_some();
            let may_change = in_band
                && match (band, y) {
                    (Some((top, bottom)), Some(y)) => {
                        exempt || self.column_may_change(y, top, bottom, column)
                    }
                    _ => false,
                };
            if !may_change {
                return Err(OracleFailure::AttributeChangeOutsideExtent { row: index, column });
            }
            Self::check_glyph_pair(index, column, now)?;
        }
        Ok(())
    }

    /// A wide glyph whose head or filler changed has the same tag on both.
    fn check_glyph_pair(index: usize, column: usize, now: &[Cell]) -> Result<(), OracleFailure> {
        let head = if now[column].is_continuation() {
            column.checked_sub(1)
        } else if now[column].is_head() {
            Some(column)
        } else {
            None
        };
        let Some(head) = head else { return Ok(()) };
        let (Some(first), Some(second)) = (now.get(head), now.get(head + 1)) else {
            return Ok(());
        };
        let plain = |cell: &Cell| cell.multicell().is_none();
        if plain(first) && plain(second) && second.is_continuation() && first.tag() != second.tag()
        {
            return Err(OracleFailure::AttributeChangeSplitGlyph { row: index, column });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::terminal_output::RectangleParams;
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
}
