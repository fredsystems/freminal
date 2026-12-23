// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Change attributes over an extent of the screen (DECCARA).
//!
//! Resolves the rectangle a DECCARA names against the screen, the origin mode
//! and the margins, walks the cells of the extent DECSACE selects, and applies
//! a change to each cell's format tag in place. Nothing but tags change: not
//! the cursor, the wrap state, the text, images, placements or marks.

use freminal_common::buffer_states::{
    attribute_change_extent::AttributeChangeExtent,
    format_tag::FormatTag,
    modes::{declrmm::Declrmm, decom::Decom},
    terminal_output::RectangleParams,
};

use crate::{
    buffer::Buffer,
    row::{RowJoin, RowOrigin, UndrawnColumns},
};

/// A rectangle resolved to 0-based screen coordinates, inclusive on all sides.
#[derive(Debug, Clone, Copy)]
struct ResolvedRect {
    top: usize,
    left: usize,
    bottom: usize,
    right: usize,
}

/// The change function with a one-entry memo of its last result.
///
/// The change is a pure function of a tag's rendition, so a cell whose
/// rendition equals the last input takes the last output without calling it
/// again; a run of equal tags costs one call. The tag's `start` and `end` are
/// not part of the key: they are positional, and a stored blank carries the
/// default span where a written cell carries an open one. A memo hit writes
/// the memoised rendition and keeps the cell's own `start` and `end`.
struct MemoisedChange<'a, F: Fn(&mut FormatTag)> {
    change: &'a F,
    last: Option<(FormatTag, FormatTag)>,
}

/// Whether two tags carry the same rendition, whatever their span.
///
/// `a` is destructured without `..`, so a field added to `FormatTag` fails to
/// compile here until it is either compared or named as positional.
fn same_rendition(a: &FormatTag, b: &FormatTag) -> bool {
    let FormatTag {
        start: _,
        end: _,
        colors,
        font_weight,
        font_decorations,
        url,
        blink,
    } = a;
    *colors == b.colors
        && *font_weight == b.font_weight
        && *font_decorations == b.font_decorations
        && *url == b.url
        && *blink == b.blink
}

impl<F: Fn(&mut FormatTag)> MemoisedChange<'_, F> {
    /// Apply the change to `tag`; `true` when the tag is different afterwards.
    fn apply(&mut self, tag: &mut FormatTag) -> bool {
        if let Some((input, output)) = &self.last
            && same_rendition(tag, input)
        {
            if same_rendition(tag, output) {
                return false;
            }
            let (start, end) = (tag.start, tag.end);
            tag.clone_from(output);
            tag.start = start;
            tag.end = end;
            return true;
        }
        let input = tag.clone();
        (self.change)(tag);
        let changed = *tag != input;
        self.last = Some((input, tag.clone()));
        changed
    }
}

/// Map a 1-based coordinate `value` (`None` or 0 meaning the default) onto
/// `min..=max`: the default is `default`, a value is offset from `min` and
/// clamped to the range.
fn resolve_coordinate(value: Option<usize>, default: usize, min: usize, max: usize) -> usize {
    match value {
        None | Some(0) => default,
        Some(p) => min.saturating_add(p - 1).clamp(min, max.max(min)),
    }
}

impl Buffer {
    /// Change the attributes of the cells in an extent of the visible screen
    /// by applying `change` to each cell's format tag (DECCARA).
    ///
    /// `area` holds the 1-based corners as sent (`None` or 0 is the default:
    /// the first row and column of the origin area, and its last). Without
    /// DECOM the origin area is the screen. With DECOM it is the scroll region:
    /// its rows, and its columns when DECLRMM is enabled. Values past the
    /// origin area are clamped to it: that follows xterm (`limitedParseRow` /
    /// `limitedParseCol`, through `getMinRow` / `getMaxCol`), not the VT510,
    /// which says DECCARA ignores the page margins. A rectangle whose top is below
    /// its bottom, or whose left is right of its right, changes nothing in
    /// either extent (VT510 DECCARA: Pl must not exceed Pr; xterm `validRect`).
    ///
    /// `extent` is the DECSACE selection (VT510 DECSACE, xterm
    /// `ScrnMarkRectangle`):
    ///
    /// - [`AttributeChangeExtent::Rectangle`]: the columns from left to right
    ///   on every row from top to bottom. A column where nothing is drawn is
    ///   first stored as a default blank, then changed.
    /// - [`AttributeChangeExtent::Stream`]: from the left column of the top row
    ///   to the right column of the bottom row, wrapping at the screen's edges
    ///   (the margins do not limit the wrap, even under DECOM); one row is left
    ///   to right. Only cells where a character was drawn change.
    ///
    /// A wide glyph is changed whole when its head's column is in the extent,
    /// and never otherwise. A text sizing block changes row by row: a row of
    /// the block changes, all its cells, when that row's leftmost block cell is
    /// in the extent.
    ///
    /// Only rows of the visible screen are touched, never scrollback. The
    /// cursor, its pending-wrap state, the current format, the text, images and
    /// placements are unchanged. A row is marked dirty only when a tag on it
    /// changed or a blank was stored, so the rows that did not change keep their
    /// flattened form and their epoch.
    ///
    /// `change` must be a pure function of the tag's rendition (colours,
    /// weight, decorations, URL, blink). It must not change the tag's `start`
    /// or `end`, and its result must not depend on them (it may carry them
    /// through, as SGR 0 does): the results are remembered, and a cell whose
    /// rendition equals the previous one's takes the previous result without a
    /// call, keeping its own span.
    pub fn change_attributes(
        &mut self,
        area: RectangleParams,
        extent: AttributeChangeExtent,
        change: &impl Fn(&mut FormatTag),
    ) {
        let Some(rect) = self.resolve_attribute_rect(area) else {
            return;
        };

        let mut memo = MemoisedChange { change, last: None };
        let mut apply = |tag: &mut FormatTag| memo.apply(tag);
        let window_start = self.visible_window_start(0);
        let last_column = self.width.saturating_sub(1);

        match extent {
            AttributeChangeExtent::Rectangle => {
                // A young primary buffer holds fewer rows than the screen is
                // tall; the missing screen rows are made, never more than the
                // screen's height, so no scrollback grows.
                while self.rows.len() <= window_start + rect.bottom {
                    self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
                }
                for y in rect.top..=rect.bottom {
                    self.rows[window_start + y].change_tags(
                        rect.left..=rect.right,
                        UndrawnColumns::StoreBlanks,
                        &mut apply,
                    );
                }
            }
            AttributeChangeExtent::Stream => {
                for y in rect.top..=rect.bottom {
                    let left = if y == rect.top { rect.left } else { 0 };
                    let right = if y == rect.bottom {
                        rect.right
                    } else {
                        last_column
                    };
                    if let Some(row) = self.rows.get_mut(window_start + y) {
                        row.change_tags(left..=right, UndrawnColumns::Skip, &mut apply);
                    }
                }
            }
        }

        self.debug_assert_invariants();
    }

    /// Resolve `area` against the screen, the origin mode and the margins
    /// (see [`Self::change_attributes`]); `None` when it names nothing.
    fn resolve_attribute_rect(&self, area: RectangleParams) -> Option<ResolvedRect> {
        if self.width == 0 || self.height == 0 {
            return None;
        }

        let (row_min, row_max) = if self.decom_enabled == Decom::OriginMode {
            (self.scroll_region_top, self.scroll_region_bottom)
        } else {
            (0, self.height - 1)
        };
        let (col_min, col_max) = if self.decom_enabled == Decom::OriginMode
            && self.declrmm_enabled == Declrmm::Enabled
        {
            (self.scroll_region_left, self.scroll_region_right)
        } else {
            (0, self.width - 1)
        };

        let top = resolve_coordinate(area.top, row_min, row_min, row_max);
        let bottom = resolve_coordinate(area.bottom, row_max, row_min, row_max);
        let left = resolve_coordinate(area.left, col_min, col_min, col_max);
        let right = resolve_coordinate(area.right, col_max, col_min, col_max);

        // VT510 DECCARA requires Pl <= Pr, and xterm's `validRect` rejects the
        // rectangle before DECSACE is consulted, so both extents agree.
        if top > bottom || left > right {
            return None;
        }

        Some(ResolvedRect {
            top,
            left,
            bottom,
            right,
        })
    }
}
