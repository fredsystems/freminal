// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The window of terminal content a shaping call is asked to shape.

use freminal_common::buffer_states::{
    cluster_table::ClusterLookup, format_tag::FormatTag, tchar::TChar,
};
use freminal_terminal_emulator::LineWidth;

use super::VisibleRowKeys;

/// The visible window of a snapshot, as `ShapingCache::shape_visible` takes it.
///
/// Every field describes the same window and is read, never written, by the
/// shaping call: the cell data (`chars`, `widths`, `tags`, `clusters`), the
/// per-line attributes (`line_widths`, `row_keys`) and the grid width the
/// lines wrap at (`term_width`). The inputs that configure the shaping itself
/// (the font manager, the cell width, the ligature setting) are not part of
/// the window and stay separate arguments.
pub struct VisibleContent<'a, C: ClusterLookup> {
    /// The characters of every visible line, one `TChar::NewLine` between
    /// lines.
    pub chars: &'a [TChar],
    /// The column span of each entry of `chars`; the same length as `chars`.
    pub widths: &'a [u8],
    /// The format tags covering `chars`.
    pub tags: &'a [FormatTag],
    /// Resolves the cluster ids that `chars` refers to.
    pub clusters: &'a C,
    /// The grid width, in columns.
    pub term_width: usize,
    /// The width attribute (single, double-width, double-height) of each
    /// line, top to bottom. A line past the end of the slice is single width.
    pub line_widths: &'a [LineWidth],
    /// The content identity of each line, or
    /// [`VisibleRowKeys::none`] when the lines are unkeyed. It also carries the
    /// window's text sizing blocks ([`VisibleRowKeys::with_multicells`]); a
    /// line shapes those cells as scaled block runs.
    pub row_keys: VisibleRowKeys<'a>,
}
