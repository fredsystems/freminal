// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use freminal_common::buffer_states::{
    cluster_table::ClusterLookup, format_tag::FormatTag, tchar::TChar,
};

use crate::image_store::ImagePlacement;

/// A single terminal cell containing a character glyph and its formatting.
///
/// Each cell holds a [`TChar`] (the rendered character), a [`FormatTag`] (colors and
/// attributes), wide-character bookkeeping flags, and an optional inline image reference.
/// Empty (unwritten) cells are represented explicitly rather than by absence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    value: TChar,
    format: FormatTag,
    is_wide_head: bool,
    is_wide_continuation: bool,
    /// If this cell is part of an inline image, the placement reference.
    /// `None` for normal text cells (the overwhelming majority).
    /// Boxed to keep the common case at 8 bytes (a null pointer).
    image: Option<Box<ImagePlacement>>,
}

impl Cell {
    /// Create a new cell with the given character and format tag.
    ///
    /// Wide characters (display width > 1) are automatically marked as heads;
    /// callers must also insert a [`Cell::wide_continuation`] for each extra column.
    #[must_use]
    pub fn new(value: TChar, format: FormatTag) -> Self {
        let width = value.display_width();

        Self {
            value,
            format,
            is_wide_head: width > 1,
            is_wide_continuation: false,
            image: None,
        }
    }

    /// Create a blank cell (space character) carrying the given format tag.
    #[must_use]
    pub const fn blank_with_tag(format: FormatTag) -> Self {
        Self {
            value: TChar::Space,
            format,
            is_wide_head: false,
            is_wide_continuation: false,
            image: None,
        }
    }

    /// Create a wide-character continuation filler cell.
    ///
    /// Continuation cells occupy the extra columns beyond the head cell of a
    /// double-wide glyph and carry no visible character.
    #[must_use]
    pub fn wide_continuation() -> Self {
        Self {
            value: TChar::Space, // filler glyph
            format: FormatTag::default(),
            is_wide_continuation: true,
            is_wide_head: false,
            image: None,
        }
    }

    /// Reconstruct a cell from its raw parts, exactly preserving the wide-glyph
    /// flags as given rather than re-deriving them from `value`'s display width.
    ///
    /// This is an internal reconstruction primitive used by
    /// [`crate::compact_row::CompactRow::to_row`] to losslessly rebuild cells
    /// whose `is_wide_head` / `is_wide_continuation` flags may not agree with
    /// what [`Cell::new`] would derive — e.g. orphan continuation cells (a
    /// continuation with no preceding head), or a head cell whose flag was set
    /// independently of `value.display_width()`. Compact rows never hold
    /// images, so `image` is always `None`.
    #[must_use]
    pub(crate) const fn from_parts(
        value: TChar,
        format: FormatTag,
        is_wide_head: bool,
        is_wide_continuation: bool,
    ) -> Self {
        Self {
            value,
            format,
            is_wide_head,
            is_wide_continuation,
            image: None,
        }
    }

    /// Returns `true` if this cell is the head (first column) of a wide glyph.
    #[must_use]
    pub const fn is_head(&self) -> bool {
        self.is_wide_head
    }

    /// Returns a reference to the character value stored in this cell.
    #[must_use]
    pub const fn tchar(&self) -> &TChar {
        &self.value
    }

    /// Returns a reference to the format tag (colors and text attributes) for this cell.
    #[must_use]
    pub const fn tag(&self) -> &FormatTag {
        &self.format
    }

    /// Returns the display column width of this cell's character (0, 1, or 2).
    #[must_use]
    pub fn display_width(&self) -> usize {
        self.value.display_width()
    }

    /// Converts the cell's character value to a UTF-8 `String`, resolving a
    /// `Cluster` through `clusters`.
    #[must_use]
    pub fn into_utf8(&self, clusters: &impl ClusterLookup) -> String {
        match self.value {
            TChar::Ascii(c) => (c as char).to_string(),
            TChar::Utf8(_, _) | TChar::Cluster(_) => {
                String::from_utf8_lossy(self.value.as_bytes_with(clusters)).to_string()
            }
            TChar::Space => " ".to_string(),
            TChar::NewLine => "\n".to_string(),
        }
    }

    /// Returns `true` if this cell is a wide-character continuation filler.
    #[must_use]
    pub const fn is_continuation(&self) -> bool {
        self.is_wide_continuation
    }

    /// Create a cell that represents a portion of an inline image.
    #[must_use]
    pub fn image_cell(placement: ImagePlacement, format: FormatTag) -> Self {
        Self {
            value: TChar::Space,
            format,
            is_wide_head: false,
            is_wide_continuation: false,
            image: Some(Box::new(placement)),
        }
    }

    /// Returns the image placement for this cell, if any.
    #[must_use]
    pub fn image_placement(&self) -> Option<&ImagePlacement> {
        self.image.as_deref()
    }

    /// Returns `true` if this cell is part of an inline image.
    #[must_use]
    pub const fn has_image(&self) -> bool {
        self.image.is_some()
    }

    /// Clear any image placement from this cell.
    pub fn clear_image(&mut self) {
        self.image = None;
    }
}

#[cfg(test)]
mod cell_tests {
    use super::*;
    use freminal_common::buffer_states::{cluster_table::ClusterTable, tchar::TChar};

    #[test]
    fn test_cell_creation() {
        let cell = Cell::new(TChar::Ascii(b'A'), FormatTag::default());
        assert_eq!(cell.tchar(), &TChar::Ascii(b'A'));
        assert!(!cell.is_head());
        assert!(!cell.is_continuation());

        let wide_char = TChar::from('あ');
        let wide_cell = Cell::new(wide_char, FormatTag::default());
        assert_eq!(wide_cell.tchar(), &wide_char);
        assert!(wide_cell.is_head());
        assert!(!wide_cell.is_continuation());

        let continuation_cell = Cell::wide_continuation();
        assert!(continuation_cell.is_continuation());
        assert!(!continuation_cell.is_head());
    }

    #[test]
    fn test_cell_from_parts_preserves_arbitrary_flag_combinations() {
        // Orphan continuation: is_continuation set, but with a non-default
        // value/format that `Cell::wide_continuation()` could never produce.
        let orphan = Cell::from_parts(TChar::Ascii(b'X'), FormatTag::default(), false, true);
        assert_eq!(orphan.tchar(), &TChar::Ascii(b'X'));
        assert!(!orphan.is_head());
        assert!(orphan.is_continuation());
        assert!(!orphan.has_image());

        // Head flag disagreeing with display_width (narrow char marked as head).
        let mismatched_head =
            Cell::from_parts(TChar::Ascii(b'A'), FormatTag::default(), true, false);
        assert!(mismatched_head.is_head());
        assert!(!mismatched_head.is_continuation());

        // Both flags set simultaneously — never produced by public constructors,
        // but `from_parts` must still round-trip it exactly.
        let both = Cell::from_parts(TChar::Space, FormatTag::default(), true, true);
        assert!(both.is_head());
        assert!(both.is_continuation());
    }

    #[test]
    fn test_cell_display_width() {
        let ascii_cell = Cell::new(TChar::Ascii(b'A'), FormatTag::default());
        assert_eq!(ascii_cell.display_width(), 1);

        let wide_cell = Cell::new(TChar::from('あ'), FormatTag::default());
        assert_eq!(wide_cell.display_width(), 2);

        let space_cell = Cell::new(TChar::Space, FormatTag::default());
        assert_eq!(space_cell.display_width(), 1);

        let newline_cell = Cell::new(TChar::NewLine, FormatTag::default());
        assert_eq!(newline_cell.display_width(), 0);
    }

    #[test]
    fn test_cell_into_utf8() {
        let table = ClusterTable::new();
        let ascii_cell = Cell::new(TChar::Ascii(b'A'), FormatTag::default());
        assert_eq!(ascii_cell.into_utf8(&table), "A");

        let wide_cell = Cell::new(TChar::from('あ'), FormatTag::default());
        assert_eq!(wide_cell.into_utf8(&table), "あ");

        let space_cell = Cell::new(TChar::Space, FormatTag::default());
        assert_eq!(space_cell.into_utf8(&table), " ");

        let newline_cell = Cell::new(TChar::NewLine, FormatTag::default());
        assert_eq!(newline_cell.into_utf8(&table), "\n");
    }

    #[test]
    fn test_cell_into_utf8_resolves_a_cluster_through_the_table() {
        let mut table = ClusterTable::new();
        let text = "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let cell = Cell::new(TChar::from_cluster(text, &mut table), FormatTag::default());
        assert_eq!(cell.into_utf8(&table), text);
        assert_eq!(cell.into_utf8(&ClusterTable::new()), "\u{FFFD}");
    }
}
