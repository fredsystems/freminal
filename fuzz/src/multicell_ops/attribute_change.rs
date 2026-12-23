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
//! - **Every cell's tag is exact.** Each cell has a deciding column: the
//!   head's for a wide continuation, the row's leftmost block cell's
//!   (`column - dx`) for a text sizing block cell, its own otherwise. When the
//!   deciding column is in the extent the cell's tag must equal the operation's
//!   attribute choice applied to its old tag; when it is not, the tag must be
//!   unchanged. The extent is the rows the corners name and, per DECSACE, the
//!   rectangle's columns or in the stream the part of the first row from the
//!   left corner and of the last row up to the right corner; under origin mode
//!   the corners are resolved against the margins (the scroll region's rows; the
//!   left and right margins when DECLRMM is enabled, the full width otherwise).
//!   A wide glyph's halves keep their own tags, so they need not end up equal.
//! - **Padding is bounded.** Only the rectangle stores cells, only on rows of
//!   the band, only default blanks (changed when their column is in the extent,
//!   as the choice applied to a default tag), and no row grows past the screen's width;
//!   the buffer holds no more rows than before unless it was younger than the
//!   screen, and then no more than the screen's height.
//!
//! This is checked after every operation on every row, so a cell that should
//! have changed and did not is reported as surely as one that changed and
//! should not have. The existing structure oracles (blocks whole, wide glyphs
//! whole, flatten equal to the full merge) run after this operation like any
//! other.

use freminal_buffer::{buffer::Buffer, cell::Cell, row::LineWidth};
use freminal_common::buffer_states::{
    attribute_change_extent::AttributeChangeExtent,
    fonts::FontWeight,
    format_tag::FormatTag,
    modes::{declrmm::Declrmm, decom::Decom},
    tchar::TChar,
    terminal_output::RectangleParams,
};

use super::{ops::AttributeChoice, oracles::OracleFailure};

/// The SGR effect a choice stands for, applied to one tag. A pure function of
/// the tag's rendition that keeps its `start`, `end` and hyperlink, as
/// `change_attributes` requires and as DECCARA's SGR 0 does. The driver
/// applies it to the buffer and the oracle applies it to the old tags, so the
/// two cannot disagree about what a choice means.
pub fn apply_choice(choice: AttributeChoice, tag: &mut FormatTag) {
    match choice {
        AttributeChoice::Reset => {
            // SGR 0 resets every field but keeps the hyperlink and the span.
            *tag = FormatTag {
                start: tag.start,
                end: tag.end,
                url: tag.url.take(),
                ..FormatTag::default()
            };
        }
        AttributeChoice::Bold => tag.font_weight = FontWeight::Bold,
        AttributeChoice::Background(color) => tag.colors.set_background_color(color),
    }
}

/// What the oracle needs from before the operation.
pub struct AttributeSnapshot {
    area: RectangleParams,
    extent: AttributeChangeExtent,
    choice: AttributeChoice,
    origin_mode: Decom,
    region: (usize, usize),
    /// The columns the corners resolve against: the left and right margins
    /// under origin mode with DECLRMM enabled, the full width otherwise.
    columns: (usize, usize),
    height: usize,
    width: usize,
    /// Index among the retained rows of the first visible row.
    window_start: usize,
    /// Every retained row's cells and line width; `None` for a scrollback row
    /// packed into a compressed block, which an attribute change never
    /// touches and which is not read here (reading it would decompress it).
    rows: Vec<Option<(Vec<Cell>, LineWidth)>>,
}

/// A 1-based corner parameter resolved onto `min..=max` (`None` and 0 are
/// `default`), as the sequence defines it.
fn resolve(value: Option<usize>, default: usize, min: usize, max: usize) -> usize {
    match value {
        None | Some(0) => default,
        Some(p) => min.saturating_add(p - 1).clamp(min, max.max(min)),
    }
}

impl AttributeSnapshot {
    /// Read the buffer before an attribute change.
    #[must_use]
    pub fn capture(
        buffer: &Buffer,
        area: RectangleParams,
        extent: AttributeChangeExtent,
        choice: AttributeChoice,
    ) -> Self {
        let rows = buffer
            .rows()
            .iter()
            .map(|row| (!row.is_evicted()).then(|| (row.cells().to_vec(), row.line_width)))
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
            choice,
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
    /// rectangle names nothing (its top is below its bottom, or its left is
    /// right of its right).
    fn band(&self) -> Option<(usize, usize)> {
        let (min, max) = if self.origin_mode == Decom::OriginMode {
            self.region
        } else {
            (0, self.height.saturating_sub(1))
        };
        let top = resolve(self.area.top, min, min, max);
        let bottom = resolve(self.area.bottom, max, min, max);
        // A rectangle whose left is right of its right names nothing, in
        // either extent.
        let (left, right) = self.corner_columns();
        (top <= bottom && left <= right).then_some((top, bottom))
    }

    /// The left and right corner columns, resolved against the columns.
    fn corner_columns(&self) -> (usize, usize) {
        let (min, max) = self.columns;
        (
            resolve(self.area.left, min, min, max),
            resolve(self.area.right, max, min, max),
        )
    }

    /// Whether a cell at `column` of window row `y` is in the extent's columns.
    fn column_may_change(&self, y: usize, top: usize, bottom: usize, column: usize) -> bool {
        let (left, right) = self.corner_columns();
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
            let y = index.checked_sub(self.window_start);
            // A packed row is scrollback, which the attribute change leaves
            // alone: nothing to read, and nothing on the screen is skipped.
            if y.is_none() && row.is_evicted() {
                continue;
            }
            let before = self.rows.get(index).and_then(Option::as_ref);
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
                // A stored blank: default text, and a default tag changed like
                // any cell when its column is in the extent.
                if *cell.tchar() != TChar::Space || cell.multicell().is_some() {
                    return Err(OracleFailure::AttributeChangeText { row: index });
                }
                let decided = self.in_extent(in_band, y, column);
                let want = self.expected(&FormatTag::default(), decided);
                if *cell.tag() != want {
                    return Err(if decided {
                        OracleFailure::AttributeChangeNotApplied { row: index, column }
                    } else {
                        OracleFailure::AttributeChangeOutsideExtent { row: index, column }
                    });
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
            let decided = Self::deciding_column(now, column)
                .is_some_and(|deciding| self.in_extent(in_band, y, deciding));
            if *cell.tag() != self.expected(was.tag(), decided) {
                return Err(if decided {
                    OracleFailure::AttributeChangeNotApplied { row: index, column }
                } else if cell.is_continuation() {
                    OracleFailure::AttributeChangeSplitGlyph { row: index, column }
                } else {
                    OracleFailure::AttributeChangeOutsideExtent { row: index, column }
                });
            }
        }
        Ok(())
    }

    /// The tag a cell must have afterwards: the choice applied to `was` when
    /// its deciding column is in the extent, `was` otherwise.
    fn expected(&self, was: &FormatTag, decided: bool) -> FormatTag {
        let mut tag = was.clone();
        if decided {
            apply_choice(self.choice, &mut tag);
        }
        tag
    }

    /// The column whose position in the extent decides `column`'s cell: the
    /// head of a wide glyph for its continuations, the row's leftmost block
    /// cell for a block cell, the cell itself otherwise. `None` for an orphan
    /// continuation, which is never changed.
    fn deciding_column(now: &[Cell], column: usize) -> Option<usize> {
        let cell = now.get(column)?;
        if cell.is_continuation() {
            let mut head = column;
            while head > 0 && now[head].is_continuation() {
                head -= 1;
            }
            return now[head].is_head().then_some(head);
        }
        Some(cell.multicell().map_or(column, |geometry| {
            column.saturating_sub(usize::from(geometry.dx()))
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_buffer::buffer::MulticellBlock;
    use freminal_common::buffer_states::{
        cell_width::WidthSource,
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

    const RED: AttributeChoice = AttributeChoice::Background(TerminalColor::Red);

    fn red(buffer: &mut Buffer, rectangle: RectangleParams, extent: AttributeChangeExtent) {
        buffer.change_attributes(rectangle, extent, &|tag| apply_choice(RED, tag));
    }

    #[test]
    fn a_change_inside_its_extent_passes_in_both_extents() {
        for extent in [
            AttributeChangeExtent::Stream,
            AttributeChangeExtent::Rectangle,
        ] {
            let mut buffer = filled();
            let rectangle = area(2, 3, 4, 6);
            let before = AttributeSnapshot::capture(&buffer, rectangle, extent, RED);
            red(&mut buffer, rectangle, extent);
            assert_eq!(before.check(&buffer), Ok(()), "{extent:?}");
        }
    }

    #[test]
    fn rectangle_padding_on_the_empty_rows_passes() {
        let mut buffer = filled();
        let rectangle = area(1, 1, 5, 10);
        let before =
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle, RED);
        red(&mut buffer, rectangle, AttributeChangeExtent::Rectangle);
        assert_eq!(before.check(&buffer), Ok(()));
    }

    #[test]
    fn a_tag_changed_on_a_row_outside_the_corners_is_reported() {
        let mut buffer = filled();
        let declared = area(1, 1, 2, 10);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle, RED);
        // The buffer changes rows 1 to 3, one row more.
        red(
            &mut buffer,
            area(1, 1, 3, 10),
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
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle, RED);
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
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Stream, RED);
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
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle, RED);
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
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle, RED);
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
        buffer.change_attributes(rectangle, extent, &|tag| {
            apply_choice(AttributeChoice::Bold, tag);
        });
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
        let before = AttributeSnapshot::capture(
            &buffer,
            rectangle,
            AttributeChangeExtent::Rectangle,
            AttributeChoice::Bold,
        );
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
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle, RED);
        // The head was red already and does not change; the continuation does.
        red(&mut buffer, rectangle, AttributeChangeExtent::Rectangle);
        assert_eq!(before.check(&buffer), Ok(()));
    }

    #[test]
    fn a_continuation_changed_without_its_head_in_the_extent_is_reported() {
        let mut buffer = red_glyph();
        let declared = area(1, 4, 1, 10);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle, RED);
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
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle, RED);
        // The block's leftmost cell (column 2) is outside the declared columns.
        red(
            &mut buffer,
            area(1, 1, 1, 4),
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
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle, RED);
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
            let before = AttributeSnapshot::capture(&buffer, declared, extent, RED);
            red(&mut buffer, declared, extent);
            assert_eq!(before.check(&buffer), Ok(()), "{extent:?}");
        }
    }

    #[test]
    fn under_origin_mode_a_change_past_the_margin_relative_columns_is_reported() {
        let mut buffer = margined();
        let declared = area(1, 1, 1, 2);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Rectangle, RED);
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

    #[test]
    fn a_cell_in_the_extent_left_unchanged_is_reported() {
        let buffer = filled();
        let rectangle = area(1, 1, 1, 10);
        let before =
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle, RED);
        assert_eq!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeNotApplied { row: 0, column: 0 })
        );
    }

    #[test]
    fn a_cell_given_another_choice_is_reported() {
        let mut buffer = filled();
        let rectangle = area(1, 1, 1, 10);
        let before =
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle, RED);
        bold(&mut buffer, rectangle, AttributeChangeExtent::Rectangle);
        assert_eq!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeNotApplied { row: 0, column: 0 })
        );
    }

    #[test]
    fn a_continuation_left_unchanged_under_a_changed_head_is_reported() {
        // The head and its continuation share a deciding column; a continuation
        // that kept its old tag where the head's column is in the extent fails.
        let mut buffer = red_glyph();
        let rectangle = area(1, 1, 1, 10);
        let before =
            AttributeSnapshot::capture(&buffer, rectangle, AttributeChangeExtent::Rectangle, RED);
        // Change only `a` and the head by hand: columns 1..=1 would change
        // the continuation too, so apply to column 0 and leave the glyph.
        red(
            &mut buffer,
            area(1, 1, 1, 1),
            AttributeChangeExtent::Rectangle,
        );
        assert_eq!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeNotApplied { row: 0, column: 2 })
        );
    }

    #[test]
    fn a_stream_whose_left_is_right_of_its_right_must_change_nothing() {
        let mut buffer = filled();
        let declared = area(1, 9, 3, 5);
        let before =
            AttributeSnapshot::capture(&buffer, declared, AttributeChangeExtent::Stream, RED);
        // Nothing changed: passes. Changing it as a stream of columns 9.. and
        // ..5 would be reported.
        assert_eq!(before.check(&buffer), Ok(()));
        red(&mut buffer, declared, AttributeChangeExtent::Stream);
        assert_eq!(before.check(&buffer), Ok(()));
        red(&mut buffer, area(1, 1, 3, 5), AttributeChangeExtent::Stream);
        assert!(matches!(
            before.check(&buffer),
            Err(OracleFailure::AttributeChangeOutsideExtent { .. })
        ));
    }
}
