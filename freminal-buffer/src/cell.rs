// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use freminal_common::buffer_states::{
    cell_width::{CellWidth, WidthSource},
    cluster_table::ClusterLookup,
    format_tag::FormatTag,
    tchar::TChar,
    text_sizing::MulticellGeometry,
    unicode_cells::Cluster,
};

/// The part a cell plays in the column layout of a row.
///
/// A narrow glyph occupies one cell. A wide glyph occupies a head cell followed
/// by a continuation filler cell for each extra column. A cell of a text sizing
/// block carries the block's geometry.
///
/// The size is four bytes, the size of [`MulticellGeometry`]: that type's scale
/// byte takes only seven values, and the unit variants live in the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellRole {
    /// A cell that occupies exactly one column on its own.
    Narrow,
    /// The first column of a wide glyph.
    WideHead,
    /// A filler for a column beyond the head of a wide glyph.
    WideContinuation,
    /// One cell of a text sizing block, whatever the block's size: the cell
    /// holds one column of one row of it. Every cell the block covers carries
    /// the block's geometry and its own offset in the block.
    Multicell(MulticellGeometry),
}

impl CellRole {
    /// The number of columns a cell with this role contributes to a row.
    ///
    /// A continuation cell contributes none: its column is already counted by
    /// the head that precedes it. A multicell cell contributes one; the size
    /// of its block is in its geometry.
    #[must_use]
    pub const fn columns(self) -> usize {
        match self {
            Self::Narrow | Self::Multicell(_) => 1,
            Self::WideHead => 2,
            Self::WideContinuation => 0,
        }
    }
}

/// The cell a piece of text gets when nothing but the text itself decides its
/// width.
///
/// The width is the text's [`TChar::natural_width`]: the width of its first
/// code point under the terminal's width tables, with the variation-selector
/// and spacing-mark effects of the code points after it. A cell never spans
/// more than two columns, so there is no wider width to round down.
#[must_use]
pub fn natural_cluster(text: TChar) -> Cluster {
    Cluster {
        text,
        width: text.natural_width(),
    }
}

/// A single terminal cell containing a character glyph and its formatting.
///
/// Each cell holds a [`TChar`] (the rendered character), a [`FormatTag`] (colors and
/// attributes), and its column [`CellRole`] and [`WidthSource`].
/// Empty (unwritten) cells are represented explicitly rather than by absence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cell {
    value: TChar,
    format: FormatTag,
    role: CellRole,
    width_source: WidthSource,
}

impl Cell {
    /// Create a new cell holding `value` with the given format tag, occupying
    /// `width` columns.
    ///
    /// A [`CellWidth::Double`] cell is a head; callers must also insert one
    /// [`Cell::wide_continuation`] for the extra column. `source` records
    /// where `width` came from.
    #[must_use]
    pub const fn new(
        value: TChar,
        format: FormatTag,
        width: CellWidth,
        source: WidthSource,
    ) -> Self {
        let role = match width {
            CellWidth::Single => CellRole::Narrow,
            CellWidth::Double => CellRole::WideHead,
        };

        Self {
            value,
            format,
            role,
            width_source: source,
        }
    }

    /// Create a cell of a text sizing block.
    ///
    /// `value` is the block's text for the cell at the block's left edge of
    /// each row (`geometry.dx() == 0`), and `TChar::Space` for every other
    /// cell the block covers. `source` is `Explicit` when the sequence named a
    /// width and `Natural` when the width came from the text.
    #[must_use]
    pub const fn new_multicell(
        value: TChar,
        format: FormatTag,
        geometry: MulticellGeometry,
        source: WidthSource,
    ) -> Self {
        Self {
            value,
            format,
            role: CellRole::Multicell(geometry),
            width_source: source,
        }
    }

    /// Create a blank cell (space character) carrying the given format tag.
    #[must_use]
    pub const fn blank_with_tag(format: FormatTag) -> Self {
        Self {
            value: TChar::Space,
            format,
            role: CellRole::Narrow,
            width_source: WidthSource::Natural,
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
            role: CellRole::WideContinuation,
            width_source: WidthSource::Natural,
        }
    }

    /// Reconstruct a cell from its raw parts, exactly preserving the role and
    /// width source as given.
    ///
    /// This is an internal reconstruction primitive used by
    /// [`crate::compact_row::CompactRow::to_row`] to losslessly rebuild cells
    /// whose role may not agree with what [`Cell::new`] would produce — e.g.
    /// orphan continuation cells (a continuation with no preceding head).
    #[must_use]
    pub(crate) const fn from_parts(
        value: TChar,
        format: FormatTag,
        role: CellRole,
        width_source: WidthSource,
    ) -> Self {
        Self {
            value,
            format,
            role,
            width_source,
        }
    }

    /// Returns the part this cell plays in the column layout of its row.
    #[must_use]
    pub const fn role(&self) -> CellRole {
        self.role
    }

    /// The geometry of the text sizing block this cell belongs to, or `None`
    /// for a cell of ordinary text.
    #[must_use]
    pub const fn multicell(&self) -> Option<MulticellGeometry> {
        match self.role {
            CellRole::Multicell(geometry) => Some(geometry),
            CellRole::Narrow | CellRole::WideHead | CellRole::WideContinuation => None,
        }
    }

    /// Returns where this cell's width came from.
    #[must_use]
    pub const fn width_source(&self) -> WidthSource {
        self.width_source
    }

    /// Returns the number of columns this cell contributes to its row:
    /// 1 for a narrow cell, 2 for a wide head, 0 for a continuation filler.
    #[must_use]
    pub const fn columns(&self) -> usize {
        self.role.columns()
    }

    /// Returns `true` if this cell is the head (first column) of a wide glyph.
    #[must_use]
    pub const fn is_head(&self) -> bool {
        matches!(self.role, CellRole::WideHead)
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

    /// Mutable access to the format tag, for changing a cell's attributes in
    /// place without touching its text, role or width.
    pub(crate) const fn tag_mut(&mut self) -> &mut FormatTag {
        &mut self.format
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
        matches!(self.role, CellRole::WideContinuation)
    }
}

#[cfg(test)]
mod cell_tests {
    use super::*;
    use freminal_common::buffer_states::{cluster_table::ClusterTable, tchar::TChar};

    #[test]
    fn test_cell_creation() {
        let cell = Cell::new(
            TChar::Ascii(b'A'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        );
        assert_eq!(cell.tchar(), &TChar::Ascii(b'A'));
        assert!(!cell.is_head());
        assert!(!cell.is_continuation());

        let wide_char = TChar::from('あ');
        let wide_cell = Cell::new(
            wide_char,
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Natural,
        );
        assert_eq!(wide_cell.tchar(), &wide_char);
        assert!(wide_cell.is_head());
        assert!(!wide_cell.is_continuation());

        let continuation_cell = Cell::wide_continuation();
        assert!(continuation_cell.is_continuation());
        assert!(!continuation_cell.is_head());
    }

    #[test]
    fn test_cell_role_accessors_follow_the_constructor() {
        let narrow = Cell::new(
            TChar::Ascii(b'A'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        );
        assert_eq!(narrow.role(), CellRole::Narrow);
        assert_eq!(narrow.width_source(), WidthSource::Natural);

        let head = Cell::new(
            TChar::from('あ'),
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Natural,
        );
        assert_eq!(head.role(), CellRole::WideHead);
        assert_eq!(head.width_source(), WidthSource::Natural);

        let continuation = Cell::wide_continuation();
        assert_eq!(continuation.role(), CellRole::WideContinuation);
        assert_eq!(continuation.width_source(), WidthSource::Natural);

        let blank = Cell::blank_with_tag(FormatTag::default());
        assert_eq!(blank.role(), CellRole::Narrow);
        assert_eq!(blank.width_source(), WidthSource::Natural);
    }

    #[test]
    fn test_cell_from_parts_preserves_role_and_width_source() {
        // Orphan continuation: a non-default value that
        // `Cell::wide_continuation()` could never produce.
        let orphan = Cell::from_parts(
            TChar::Ascii(b'X'),
            FormatTag::default(),
            CellRole::WideContinuation,
            WidthSource::Natural,
        );
        assert_eq!(orphan.tchar(), &TChar::Ascii(b'X'));
        assert!(!orphan.is_head());
        assert!(orphan.is_continuation());

        // Head role disagreeing with the character's width (narrow char marked as head).
        let mismatched_head = Cell::from_parts(
            TChar::Ascii(b'A'),
            FormatTag::default(),
            CellRole::WideHead,
            WidthSource::Explicit,
        );
        assert!(mismatched_head.is_head());
        assert!(!mismatched_head.is_continuation());
        assert_eq!(mismatched_head.width_source(), WidthSource::Explicit);
    }

    #[test]
    fn test_cell_columns_follows_the_role() {
        assert_eq!(CellRole::Narrow.columns(), 1);
        assert_eq!(CellRole::WideHead.columns(), 2);
        assert_eq!(CellRole::WideContinuation.columns(), 0);

        assert_eq!(
            Cell::new(
                TChar::Ascii(b'A'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural
            )
            .columns(),
            1
        );
        assert_eq!(
            Cell::new(
                TChar::from('あ'),
                FormatTag::default(),
                CellWidth::Double,
                WidthSource::Natural
            )
            .columns(),
            2
        );
        assert_eq!(Cell::wide_continuation().columns(), 0);
        assert_eq!(Cell::blank_with_tag(FormatTag::default()).columns(), 1);
    }

    fn block_geometry(dx: u8, dy: u8) -> MulticellGeometry {
        use freminal_common::buffer_states::text_sizing::{
            HorizontalAlign, TextScale, VerticalAlign,
        };
        MulticellGeometry::new(
            TextScale::new(2).unwrap(),
            2,
            None,
            VerticalAlign::Top,
            HorizontalAlign::Left,
            dx,
            dy,
        )
        .unwrap()
    }

    #[test]
    fn test_multicell_cell_carries_its_geometry_and_is_one_column() {
        let geometry = block_geometry(3, 1);
        let cell = Cell::new_multicell(
            TChar::Space,
            FormatTag::default(),
            geometry,
            WidthSource::Explicit,
        );
        assert_eq!(cell.role(), CellRole::Multicell(geometry));
        assert_eq!(cell.multicell(), Some(geometry));
        assert_eq!(cell.width_source(), WidthSource::Explicit);
        assert_eq!(cell.columns(), 1);
        assert_eq!(CellRole::Multicell(geometry).columns(), 1);
        assert!(!cell.is_head());
        assert!(!cell.is_continuation());
    }

    #[test]
    fn test_ordinary_cells_have_no_multicell_geometry() {
        assert_eq!(Cell::wide_continuation().multicell(), None);
        assert_eq!(Cell::blank_with_tag(FormatTag::default()).multicell(), None);
        let head = Cell::new(
            TChar::from('あ'),
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Natural,
        );
        assert_eq!(head.multicell(), None);
    }

    /// `CellRole` takes its niche from the geometry's scale byte, so adding the
    /// multicell variant costs no space: a `Cell` stays 64 bytes. A larger
    /// payload (a `NonZeroU32` has one niche, not the three the unit variants
    /// need) would make the role 8 bytes and the cell 72, a 12 % cost on every
    /// cell of every row.
    #[test]
    fn test_multicell_role_does_not_grow_the_cell() {
        assert_eq!(core::mem::size_of::<MulticellGeometry>(), 4);
        assert_eq!(core::mem::size_of::<CellRole>(), 4);
        assert_eq!(core::mem::size_of::<Cell>(), 64);
    }

    #[test]
    fn test_natural_cluster_takes_the_width_of_the_text() {
        assert_eq!(natural_cluster(TChar::Ascii(b'A')).width, CellWidth::Single);
        assert_eq!(natural_cluster(TChar::Space).width, CellWidth::Single);
        // A newline is not a cell; it maps to a single column.
        assert_eq!(natural_cluster(TChar::NewLine).width, CellWidth::Single);
        assert_eq!(natural_cluster(TChar::from('あ')).width, CellWidth::Double);
        // KHMER SIGN BEYYAL is one column under the width tables.
        assert_eq!(
            natural_cluster(TChar::from('\u{17D8}')).width,
            CellWidth::Single
        );
        let text = TChar::from('あ');
        assert_eq!(natural_cluster(text).text, text);
    }

    #[test]
    fn test_natural_cluster_applies_the_variation_selector_effect() {
        let mut table = ClusterTable::new();
        let heart = TChar::from_cluster("\u{2764}\u{FE0F}", &mut table);
        assert_eq!(natural_cluster(heart).width, CellWidth::Double);
    }

    #[test]
    fn test_cell_new_follows_the_stored_width_not_the_text() {
        // A narrow glyph stored Double is a head; a wide glyph stored Single
        // is narrow. The text never overrides the width given to the cell.
        let widened = Cell::new(
            TChar::Ascii(b'A'),
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Explicit,
        );
        assert_eq!(widened.role(), CellRole::WideHead);
        assert_eq!(widened.columns(), 2);
        assert_eq!(widened.width_source(), WidthSource::Explicit);

        let narrowed = Cell::new(
            TChar::from('あ'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Explicit,
        );
        assert_eq!(narrowed.role(), CellRole::Narrow);
        assert_eq!(narrowed.columns(), 1);
    }

    #[test]
    fn test_cell_into_utf8() {
        let table = ClusterTable::new();
        let ascii_cell = Cell::new(
            TChar::Ascii(b'A'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        );
        assert_eq!(ascii_cell.into_utf8(&table), "A");

        let wide_cell = Cell::new(
            TChar::from('あ'),
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Natural,
        );
        assert_eq!(wide_cell.into_utf8(&table), "あ");

        let space_cell = Cell::new(
            TChar::Space,
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        );
        assert_eq!(space_cell.into_utf8(&table), " ");

        let newline_cell = Cell::new(
            TChar::NewLine,
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        );
        assert_eq!(newline_cell.into_utf8(&table), "\n");
    }

    #[test]
    fn test_cell_into_utf8_resolves_a_cluster_through_the_table() {
        let mut table = ClusterTable::new();
        let text = "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}";
        let cell = Cell::new(
            TChar::from_cluster(text, &mut table),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        );
        assert_eq!(cell.into_utf8(&table), text);
        assert_eq!(cell.into_utf8(&ClusterTable::new()), "\u{FFFD}");
    }
}
