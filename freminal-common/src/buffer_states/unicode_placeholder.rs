// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Kitty Unicode placeholder support.
//!
//! The Kitty graphics protocol allows encoding image cell references using
//! the Unicode Private Use character U+10EEEE followed by combining
//! diacritics that encode the row, column, and optional MSB of the image ID.
//!
//! The image ID is encoded in the foreground color of the placeholder cell:
//! - 256-color mode: 8-bit image ID
//! - True color (RGB): 24-bit image ID (R << 16 | G << 8 | B)
//!
//! The placement ID is encoded in the underline color (same scheme).
//!
//! Reference: <https://sw.kovidgoyal.net/kitty/graphics-protocol/#unicode-placeholders>

use crate::colors::TerminalColor;

/// UTF-8 encoding of U+10EEEE: F4 8E BB AE (4 bytes).
pub(crate) const PLACEHOLDER_UTF8: [u8; 4] = [0xF4, 0x8E, 0xBB, 0xAE];

/// Diacritics used to encode row/column indices in Kitty Unicode placeholders.
///
/// Derived from Unicode 6.0 combining marks of class 230 (above), excluding
/// characters with decomposition mappings or that may fuse during
/// normalization. The index in this array is the row/column value.
///
/// Source: <https://github.com/nicm/tmux/blob/master/graphics.c> /
/// Kitty `gen/rowcolumn-diacritics.txt`.
const DIACRITICS: [u32; 297] = [
    0x0305, 0x030D, 0x030E, 0x0310, 0x0312, 0x033D, 0x033E, 0x033F, 0x0346, 0x034A, 0x034B, 0x034C,
    0x0350, 0x0351, 0x0352, 0x0357, 0x035B, 0x0363, 0x0364, 0x0365, 0x0366, 0x0367, 0x0368, 0x0369,
    0x036A, 0x036B, 0x036C, 0x036D, 0x036E, 0x036F, 0x0483, 0x0484, 0x0485, 0x0486, 0x0487, 0x0592,
    0x0593, 0x0594, 0x0595, 0x0597, 0x0598, 0x0599, 0x059C, 0x059D, 0x059E, 0x059F, 0x05A0, 0x05A1,
    0x05A8, 0x05A9, 0x05AB, 0x05AC, 0x05AF, 0x05C4, 0x0610, 0x0611, 0x0612, 0x0613, 0x0614, 0x0615,
    0x0616, 0x0617, 0x0657, 0x0658, 0x0659, 0x065A, 0x065B, 0x065D, 0x065E, 0x06D6, 0x06D7, 0x06D8,
    0x06D9, 0x06DA, 0x06DB, 0x06DC, 0x06DF, 0x06E0, 0x06E1, 0x06E2, 0x06E4, 0x06E7, 0x06E8, 0x06EB,
    0x06EC, 0x0730, 0x0732, 0x0733, 0x0735, 0x0736, 0x073A, 0x073D, 0x073F, 0x0740, 0x0741, 0x0743,
    0x0745, 0x0747, 0x0749, 0x074A, 0x07EB, 0x07EC, 0x07ED, 0x07EE, 0x07EF, 0x07F0, 0x07F1, 0x07F3,
    0x0816, 0x0817, 0x0818, 0x0819, 0x081B, 0x081C, 0x081D, 0x081E, 0x081F, 0x0820, 0x0821, 0x0822,
    0x0823, 0x0825, 0x0826, 0x0827, 0x0829, 0x082A, 0x082B, 0x082C, 0x082D, 0x0951, 0x0953, 0x0954,
    0x0F82, 0x0F83, 0x0F86, 0x0F87, 0x135D, 0x135E, 0x135F, 0x17DD, 0x193A, 0x1A17, 0x1A75, 0x1A76,
    0x1A77, 0x1A78, 0x1A79, 0x1A7A, 0x1A7B, 0x1A7C, 0x1B6B, 0x1B6D, 0x1B6E, 0x1B6F, 0x1B70, 0x1B71,
    0x1B72, 0x1B73, 0x1CD0, 0x1CD1, 0x1CD2, 0x1CDA, 0x1CDB, 0x1CE0, 0x1DC0, 0x1DC1, 0x1DC3, 0x1DC4,
    0x1DC5, 0x1DC6, 0x1DC7, 0x1DC8, 0x1DC9, 0x1DCB, 0x1DCC, 0x1DD1, 0x1DD2, 0x1DD3, 0x1DD4, 0x1DD5,
    0x1DD6, 0x1DD7, 0x1DD8, 0x1DD9, 0x1DDA, 0x1DDB, 0x1DDC, 0x1DDD, 0x1DDE, 0x1DDF, 0x1DE0, 0x1DE1,
    0x1DE2, 0x1DE3, 0x1DE4, 0x1DE5, 0x1DE6, 0x1DFE, 0x20D0, 0x20D1, 0x20D4, 0x20D5, 0x20D6, 0x20D7,
    0x20DB, 0x20DC, 0x20E1, 0x20E7, 0x20E9, 0x20F0, 0x2CEF, 0x2CF0, 0x2CF1, 0x2DE0, 0x2DE1, 0x2DE2,
    0x2DE3, 0x2DE4, 0x2DE5, 0x2DE6, 0x2DE7, 0x2DE8, 0x2DE9, 0x2DEA, 0x2DEB, 0x2DEC, 0x2DED, 0x2DEE,
    0x2DEF, 0x2DF0, 0x2DF1, 0x2DF2, 0x2DF3, 0x2DF4, 0x2DF5, 0x2DF6, 0x2DF7, 0x2DF8, 0x2DF9, 0x2DFA,
    0x2DFB, 0x2DFC, 0x2DFD, 0x2DFE, 0x2DFF, 0xA66F, 0xA67C, 0xA67D, 0xA6F0, 0xA6F1, 0xA8E0, 0xA8E1,
    0xA8E2, 0xA8E3, 0xA8E4, 0xA8E5, 0xA8E6, 0xA8E7, 0xA8E8, 0xA8E9, 0xA8EA, 0xA8EB, 0xA8EC, 0xA8ED,
    0xA8EE, 0xA8EF, 0xA8F0, 0xA8F1, 0xAAB0, 0xAAB2, 0xAAB3, 0xAAB7, 0xAAB8, 0xAABE, 0xAABF, 0xAAC1,
    0xFE20, 0xFE21, 0xFE22, 0xFE23, 0xFE24, 0xFE25, 0xFE26, 0x10A0F, 0x10A38, 0x1D185, 0x1D186,
    0x1D187, 0x1D188, 0x1D189, 0x1D1AA, 0x1D1AB, 0x1D1AC, 0x1D1AD, 0x1D242, 0x1D243, 0x1D244,
];

/// Map a combining diacritic codepoint to its row/column index (0-based).
///
/// Returns `None` if the codepoint is not in the Kitty placeholder
/// diacritics table.
#[must_use]
pub(crate) fn diacritic_to_index(codepoint: u32) -> Option<u16> {
    DIACRITICS
        .binary_search(&codepoint)
        .ok()
        .and_then(|i| u16::try_from(i).ok())
}

/// Parsed data from a Kitty Unicode placeholder grapheme.
///
/// Extracted from a single grapheme cluster beginning with U+10EEEE followed
/// by 0–3 combining diacritics encoding row, column, and optional image ID
/// MSB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceholderDiacritics {
    /// Row index within the image (from the 1st diacritic, or 0 if absent).
    pub row: u16,
    /// Column index within the image (from the 2nd diacritic, or 0 if absent).
    pub col: u16,
    /// Most-significant byte of the image ID (from the 3rd diacritic, or 0).
    pub id_msb: u16,
    /// How many diacritics were present (0, 1, 2, or 3).
    pub diacritic_count: u8,
}

/// Parse the combining diacritics that follow U+10EEEE in a grapheme cluster.
///
/// `bytes` is the full UTF-8 byte sequence of the grapheme cluster (including
/// the leading U+10EEEE bytes). Returns `None` if the bytes don't start with
/// the placeholder character.
#[must_use]
pub fn parse_placeholder_diacritics(bytes: &[u8]) -> Option<PlaceholderDiacritics> {
    // Must start with U+10EEEE (4 bytes: F4 8E BB AE).
    if bytes.len() < 4 || bytes[..4] != PLACEHOLDER_UTF8 {
        return None;
    }

    let remaining = &bytes[4..];
    // The remaining bytes are combining diacritics encoded as UTF-8 chars.
    let s = std::str::from_utf8(remaining).ok()?;

    let mut row: u16 = 0;
    let mut col: u16 = 0;
    let mut id_msb: u16 = 0;
    let mut count: u8 = 0;

    for ch in s.chars() {
        let idx = diacritic_to_index(u32::from(ch))?;
        match count {
            0 => row = idx,
            1 => col = idx,
            2 => id_msb = idx,
            _ => break, // Ignore any further diacritics.
        }
        count += 1;
    }

    Some(PlaceholderDiacritics {
        row,
        col,
        id_msb,
        diacritic_count: count,
    })
}

/// Extract a 24-bit image ID from a `TerminalColor` foreground value.
///
/// - `Custom(r, g, b)` → `(r << 16) | (g << 8) | b`
/// - `PaletteIndex(n)` → `n` (8-bit ID)
/// - Named colors / defaults → 0 (no image)
#[must_use]
pub fn color_to_image_id(color: &TerminalColor) -> u32 {
    match color {
        TerminalColor::Custom(r, g, b) => {
            (u32::from(*r) << 16) | (u32::from(*g) << 8) | u32::from(*b)
        }
        TerminalColor::PaletteIndex(n) => u32::from(*n),
        _ => 0,
    }
}

/// Extract a placement ID from a `TerminalColor` underline color value.
///
/// Same encoding as `color_to_image_id` but for the underline color field.
#[must_use]
pub fn color_to_placement_id(color: &TerminalColor) -> u32 {
    match color {
        TerminalColor::Custom(r, g, b) => {
            (u32::from(*r) << 16) | (u32::from(*g) << 8) | u32::from(*b)
        }
        TerminalColor::PaletteIndex(n) => u32::from(*n),
        // DefaultUnderlineColor means placement_id = 0 (any virtual placement).
        _ => 0,
    }
}

/// Returns `true` if the given UTF-8 byte slice starts with the Kitty
/// placeholder character U+10EEEE.
#[must_use]
pub fn is_placeholder(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes[..4] == PLACEHOLDER_UTF8
}

/// The Unicode code point of the placeholder character.
const PLACEHOLDER_CODEPOINT: char = '\u{10EEEE}';

/// How many combining marks after the placeholder character carry a value: the
/// row, the column and the most significant byte of the image id. Marks after
/// the third are ignored.
const DIACRITIC_SLOTS: usize = 3;

/// What the resolver reads from one cell: its whole grapheme cluster and the
/// two colours that name the image.
///
/// Borrowed, so the caller needs no copy of the cell: the buffer crate builds
/// these straight from its cells and this crate never sees a cell type.
#[derive(Debug, Clone, Copy)]
pub struct PlaceholderCellInput<'a> {
    /// The cell's whole cluster: U+10EEEE and the combining marks that follow.
    pub text: &'a str,
    /// The foreground colour; it carries the low 24 bits of the image id.
    pub fg: &'a TerminalColor,
    /// The underline colour; it carries the placement id.
    pub underline: &'a TerminalColor,
}

/// A placeholder cell after its omitted values were inherited from the cell on
/// its left, naming one cell of one image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedPlaceholder {
    /// The column of the cell in its row.
    pub col: usize,
    /// The image id: the low 24 bits from the foreground colour, with the most
    /// significant byte (the third mark's table index) above them.
    pub image_id: u64,
    /// The placement id from the underline colour; 0 when it is the default.
    pub placement_id: u32,
    /// The row of the image tile this cell shows.
    pub tile_row: u32,
    /// The column of the image tile this cell shows.
    pub tile_col: u32,
}

/// The id a placeholder reads from a colour: SGR 30-37 and 90-97 name 0-15,
/// `38;5;N` names `N`, a true colour its 24 bits, and any other colour 0.
fn color_id(color: TerminalColor) -> u32 {
    match color {
        TerminalColor::Red => 1,
        TerminalColor::Green => 2,
        TerminalColor::Yellow => 3,
        TerminalColor::Blue => 4,
        TerminalColor::Magenta => 5,
        TerminalColor::Cyan => 6,
        TerminalColor::White => 7,
        TerminalColor::BrightBlack => 8,
        TerminalColor::BrightRed => 9,
        TerminalColor::BrightGreen => 10,
        TerminalColor::BrightYellow => 11,
        TerminalColor::BrightBlue => 12,
        TerminalColor::BrightMagenta => 13,
        TerminalColor::BrightCyan => 14,
        TerminalColor::BrightWhite => 15,
        TerminalColor::PaletteIndex(n) => u32::from(n),
        TerminalColor::Custom(r, g, b) => (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b),
        TerminalColor::Black
        | TerminalColor::Default
        | TerminalColor::DefaultBackground
        | TerminalColor::DefaultUnderlineColor
        | TerminalColor::DefaultCursorColor => 0,
    }
}

/// The combining marks of one placeholder cell, by position.
struct CellMarks {
    /// The table index of the mark in each position (row, column, most
    /// significant byte); `None` for an absent mark and for a mark that is not
    /// in the table: either way the slot is absent.
    indices: [Option<u32>; DIACRITIC_SLOTS],
}

impl CellMarks {
    /// The marks of `text`, or `None` when it does not start with U+10EEEE.
    ///
    /// A character after the placeholder that is not in the table (including
    /// one that is not a combining mark at all) still occupies its position, so
    /// the marks after it keep theirs, but it leaves its slot absent and never
    /// discards the placeholder.
    fn of(text: &str) -> Option<Self> {
        let mut chars = text.chars();
        if chars.next() != Some(PLACEHOLDER_CODEPOINT) {
            return None;
        }
        let mut marks = Self {
            indices: [None; DIACRITIC_SLOTS],
        };
        for (slot, ch) in marks.indices.iter_mut().zip(chars) {
            *slot = diacritic_to_index(u32::from(ch)).map(u32::from);
        }
        Some(marks)
    }
}

/// What the next cell inherits from a placeholder cell on its left.
#[derive(Clone, Copy)]
struct LeftPlaceholder {
    col: usize,
    tile_row: u32,
    tile_col: u32,
    id_msb: u32,
    fg: TerminalColor,
    underline: TerminalColor,
}

/// Resolve the placeholder cells of one row.
///
/// `cells` yields `(column, cell)` in ascending column order; a cell that is
/// not a placeholder is `None`, and a cell whose text does not start with
/// U+10EEEE counts as `None` too. A caller may leave out the cells that are
/// not placeholders: inheritance only ever reads the cell immediately to the
/// left (the previous column), so a gap in the columns ends it just as a `None`
/// does.
///
/// A cell's row, column and most significant image-id byte come from its
/// combining marks, by position. A slot is absent when its mark is omitted and
/// also when its mark is not in the diacritic table; the marks after an absent
/// one still fill their own positions. When a slot is absent the value is
/// inherited from the placeholder cell to the left (kitty graphics protocol,
/// "Unicode placeholders"), where "same" for the left cell means the same
/// foreground and underline colours as well. The spec gives three rules, for
/// the shapes of the known slots:
///
/// 1. No slot known: the row of the left cell, its column plus one and its most
///    significant byte.
/// 2. Only the row known, and the left cell has that row: its column plus one
///    and its most significant byte.
/// 3. Only the row and column known, and the left cell has that row and the
///    column one less: its most significant byte.
///
/// Any other shape (a known column or byte with an earlier slot absent, or a
/// known row and byte with the column absent) is not covered by the spec's
/// rules. Each absent slot then continues on its own from the left cell, as
/// kitty does slot by slot: the row from the left cell's row; the column from
/// the left cell's column plus one, and the byte from its byte, when the row
/// (given or inherited) equals the left cell's row. Rules 1 and 2 are this
/// same continuation, so only rule 3's stricter column test is separate.
///
/// A value that is neither given nor inherited is 0.
#[must_use]
pub fn resolve_placeholder_row<'a>(
    cells: impl Iterator<Item = (usize, Option<PlaceholderCellInput<'a>>)>,
) -> Vec<ResolvedPlaceholder> {
    let mut resolved = Vec::new();
    let mut left: Option<LeftPlaceholder> = None;
    for (col, cell) in cells {
        let Some((input, marks)) =
            cell.and_then(|input| CellMarks::of(input.text).map(|marks| (input, marks)))
        else {
            left = None;
            continue;
        };

        // Only the cell immediately to the left, with the same colours, can
        // lend its values.
        let lender = left.filter(|l| {
            l.col.checked_add(1) == Some(col)
                && l.fg == *input.fg
                && l.underline == *input.underline
        });

        let (tile_row, tile_col, id_msb) = match marks.indices {
            // Rule 3: the byte follows only a column that follows.
            [Some(row), Some(column), None] => {
                let id_msb = lender
                    .filter(|l| l.tile_row == row && l.tile_col.checked_add(1) == Some(column))
                    .map_or(0, |l| l.id_msb);
                (row, column, id_msb)
            }
            [Some(row), Some(column), Some(id_msb)] => (row, column, id_msb),
            // Rules 1 and 2, and every shape the spec does not cover.
            [row, column, id_msb] => {
                let row = row.or_else(|| lender.map(|l| l.tile_row)).unwrap_or(0);
                let follows = lender.filter(|l| l.tile_row == row);
                (
                    row,
                    column
                        .or_else(|| follows.map(|l| l.tile_col.saturating_add(1)))
                        .unwrap_or(0),
                    id_msb.or_else(|| follows.map(|l| l.id_msb)).unwrap_or(0),
                )
            }
        };

        resolved.push(ResolvedPlaceholder {
            col,
            image_id: u64::from(color_id(*input.fg)) | (u64::from(id_msb) << 24),
            placement_id: color_id(*input.underline),
            tile_row,
            tile_col,
        });
        left = Some(LeftPlaceholder {
            col,
            tile_row,
            tile_col,
            id_msb,
            fg: *input.fg,
            underline: *input.underline,
        });
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Unicode codepoint used as the Kitty image placeholder character.
    const PLACEHOLDER_CHAR: char = '\u{10EEEE}';

    #[test]
    fn test_diacritic_to_index_known_values() {
        // From the Kitty spec examples:
        assert_eq!(diacritic_to_index(0x0305), Some(0));
        assert_eq!(diacritic_to_index(0x030D), Some(1));
        assert_eq!(diacritic_to_index(0x030E), Some(2));
    }

    #[test]
    fn test_diacritic_to_index_last_entry() {
        assert_eq!(diacritic_to_index(0x1D244), Some(296));
    }

    #[test]
    fn test_diacritic_to_index_unknown() {
        assert_eq!(diacritic_to_index(0x0041), None); // 'A' is not a diacritic
        assert_eq!(diacritic_to_index(0x0300), None); // Excluded combining grave
        assert_eq!(diacritic_to_index(0xFFFF), None);
    }

    #[test]
    fn test_placeholder_utf8_encoding() {
        let mut buf = [0u8; 4];
        let s = PLACEHOLDER_CHAR.encode_utf8(&mut buf);
        assert_eq!(s.as_bytes(), &PLACEHOLDER_UTF8);
    }

    #[test]
    fn test_parse_placeholder_no_diacritics() {
        let result = parse_placeholder_diacritics(&PLACEHOLDER_UTF8);
        assert_eq!(
            result,
            Some(PlaceholderDiacritics {
                row: 0,
                col: 0,
                id_msb: 0,
                diacritic_count: 0,
            })
        );
    }

    #[test]
    fn test_parse_placeholder_one_diacritic() {
        // U+10EEEE followed by U+030E (index 2 = row 2)
        let mut bytes = PLACEHOLDER_UTF8.to_vec();
        bytes.extend_from_slice("\u{030E}".as_bytes());
        let result = parse_placeholder_diacritics(&bytes).unwrap();
        assert_eq!(result.row, 2);
        assert_eq!(result.col, 0);
        assert_eq!(result.id_msb, 0);
        assert_eq!(result.diacritic_count, 1);
    }

    #[test]
    fn test_parse_placeholder_two_diacritics() {
        // row=1 (U+030D), col=2 (U+030E)
        let mut bytes = PLACEHOLDER_UTF8.to_vec();
        bytes.extend_from_slice("\u{030D}\u{030E}".as_bytes());
        let result = parse_placeholder_diacritics(&bytes).unwrap();
        assert_eq!(result.row, 1);
        assert_eq!(result.col, 2);
        assert_eq!(result.id_msb, 0);
        assert_eq!(result.diacritic_count, 2);
    }

    #[test]
    fn test_parse_placeholder_three_diacritics() {
        // row=0 (U+0305), col=1 (U+030D), msb=2 (U+030E)
        let mut bytes = PLACEHOLDER_UTF8.to_vec();
        bytes.extend_from_slice("\u{0305}\u{030D}\u{030E}".as_bytes());
        let result = parse_placeholder_diacritics(&bytes).unwrap();
        assert_eq!(result.row, 0);
        assert_eq!(result.col, 1);
        assert_eq!(result.id_msb, 2);
        assert_eq!(result.diacritic_count, 3);
    }

    #[test]
    fn test_parse_placeholder_not_placeholder() {
        assert_eq!(parse_placeholder_diacritics(b"hello"), None);
        assert_eq!(parse_placeholder_diacritics(&[0xF4, 0x8E, 0xBB]), None);
    }

    #[test]
    fn test_is_placeholder() {
        assert!(is_placeholder(&PLACEHOLDER_UTF8));
        let mut with_diacritics = PLACEHOLDER_UTF8.to_vec();
        with_diacritics.extend_from_slice("\u{0305}".as_bytes());
        assert!(is_placeholder(&with_diacritics));
        assert!(!is_placeholder(b"hello"));
        assert!(!is_placeholder(&[0xF4, 0x8E]));
    }

    #[test]
    fn test_color_to_image_id_custom() {
        assert_eq!(
            color_to_image_id(&TerminalColor::Custom(0x12, 0x34, 0x56)),
            0x0012_3456
        );
    }

    #[test]
    fn test_color_to_image_id_palette() {
        assert_eq!(color_to_image_id(&TerminalColor::PaletteIndex(42)), 42);
    }

    #[test]
    fn test_color_to_image_id_default() {
        assert_eq!(color_to_image_id(&TerminalColor::Default), 0);
    }

    #[test]
    fn test_color_to_placement_id() {
        assert_eq!(color_to_placement_id(&TerminalColor::Custom(0, 0, 5)), 5);
        assert_eq!(
            color_to_placement_id(&TerminalColor::DefaultUnderlineColor),
            0
        );
    }

    #[test]
    fn test_diacritics_table_is_sorted() {
        for pair in DIACRITICS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "Diacritics table not sorted: {:#06X} >= {:#06X}",
                pair[0],
                pair[1]
            );
        }
    }

    #[test]
    fn test_diacritics_table_length() {
        assert_eq!(DIACRITICS.len(), 297);
    }

    // --- color_to_placement_id with PaletteIndex ---

    #[test]
    fn test_color_to_placement_id_palette_index() {
        // Exercises the `PaletteIndex(n) => u32::from(*n)` arm (line 173).
        assert_eq!(color_to_placement_id(&TerminalColor::PaletteIndex(7)), 7);
        assert_eq!(
            color_to_placement_id(&TerminalColor::PaletteIndex(255)),
            255
        );
    }

    // --- parse_placeholder_diacritics: 4+ diacritics triggers `_ => break` ---

    #[test]
    fn test_parse_placeholder_four_diacritics_break() {
        // Four diacritics: after the first three the loop hits `_ => break` (line 117).
        // The 4th diacritic must be silently ignored and diacritic_count stays 3.
        let mut bytes = PLACEHOLDER_UTF8.to_vec();
        // U+0305 (idx 0), U+030D (idx 1), U+030E (idx 2), U+0310 (idx 3)
        // U+0310 is at DIACRITICS index 3 per the spec.
        bytes.extend_from_slice("\u{0305}\u{030D}\u{030E}\u{0310}".as_bytes());
        let result = parse_placeholder_diacritics(&bytes).unwrap();
        assert_eq!(result.diacritic_count, 3, "4th diacritic must be ignored");
        assert_eq!(result.row, 0);
        assert_eq!(result.col, 1);
        assert_eq!(result.id_msb, 2);
    }

    // --- resolve_placeholder_row ---

    /// U+0305, U+030D, U+030E: the table indices 0, 1 and 2.
    const M0: char = '\u{0305}';
    const M1: char = '\u{030D}';
    const M2: char = '\u{030E}';
    /// A combining mark that is not in the table.
    const UNKNOWN: char = '\u{0300}';

    /// A placeholder cluster: U+10EEEE and `marks`.
    fn cluster(marks: &[char]) -> String {
        std::iter::once(PLACEHOLDER_CHAR)
            .chain(marks.iter().copied())
            .collect()
    }

    /// Resolve consecutive cells starting at column `first`, all with the same
    /// colours.
    fn resolve_same_colours(
        first: usize,
        clusters: &[String],
        fg: TerminalColor,
        underline: TerminalColor,
    ) -> Vec<ResolvedPlaceholder> {
        resolve_placeholder_row(clusters.iter().enumerate().map(|(i, text)| {
            (
                first + i,
                Some(PlaceholderCellInput {
                    text,
                    fg: &fg,
                    underline: &underline,
                }),
            )
        }))
    }

    /// `(tile_row, tile_col)` of every resolved cell.
    fn tiles(resolved: &[ResolvedPlaceholder]) -> Vec<(u32, u32)> {
        resolved.iter().map(|r| (r.tile_row, r.tile_col)).collect()
    }

    /// Image 42 with most significant byte 2 (the spec's 33554474), and with
    /// byte 296 (the last table index).
    const BYTE_2_ID_42: u64 = 0x0200_002A;
    const BYTE_1_ID_42: u64 = 0x0100_002A;
    const BYTE_296_ID_42: u64 = 0x1_2800_002A;

    const FG: TerminalColor = TerminalColor::PaletteIndex(42);
    const UL: TerminalColor = TerminalColor::DefaultUnderlineColor;

    #[test]
    fn rule_one_inherits_row_next_column_and_byte_from_the_left_cell() {
        // The first cell gives all three values; the next two give nothing.
        let cells = [cluster(&[M1, M2, M2]), cluster(&[]), cluster(&[])];
        let resolved = resolve_same_colours(4, &cells, FG, UL);
        assert_eq!(tiles(&resolved), vec![(1, 2), (1, 3), (1, 4)]);
        assert!(resolved.iter().all(|r| r.image_id == BYTE_2_ID_42));
        assert_eq!(
            resolved.iter().map(|r| r.col).collect::<Vec<_>>(),
            vec![4, 5, 6]
        );
    }

    #[test]
    fn rule_one_needs_the_same_foreground_colour() {
        let other = TerminalColor::PaletteIndex(43);
        let first = cluster(&[M1, M1, M2]);
        let second = cluster(&[]);
        let resolved = resolve_placeholder_row(
            [
                (
                    0,
                    Some(PlaceholderCellInput {
                        text: &first,
                        fg: &FG,
                        underline: &UL,
                    }),
                ),
                (
                    1,
                    Some(PlaceholderCellInput {
                        text: &second,
                        fg: &other,
                        underline: &UL,
                    }),
                ),
            ]
            .into_iter(),
        );
        assert_eq!(tiles(&resolved), vec![(1, 1), (0, 0)]);
        assert_eq!(resolved[1].image_id, 43, "nothing is inherited, byte 0");
    }

    #[test]
    fn rule_one_needs_the_same_underline_colour() {
        let other = TerminalColor::PaletteIndex(9);
        let first = cluster(&[M1, M1]);
        let second = cluster(&[]);
        let resolved = resolve_placeholder_row(
            [
                (
                    0,
                    Some(PlaceholderCellInput {
                        text: &first,
                        fg: &FG,
                        underline: &UL,
                    }),
                ),
                (
                    1,
                    Some(PlaceholderCellInput {
                        text: &second,
                        fg: &FG,
                        underline: &other,
                    }),
                ),
            ]
            .into_iter(),
        );
        assert_eq!(tiles(&resolved), vec![(1, 1), (0, 0)]);
        assert_eq!(resolved[1].placement_id, 9);
    }

    #[test]
    fn rule_two_inherits_the_next_column_and_byte_when_the_row_matches() {
        let cells = [cluster(&[M1, M0, M2]), cluster(&[M1])];
        let resolved = resolve_same_colours(0, &cells, FG, UL);
        assert_eq!(tiles(&resolved), vec![(1, 0), (1, 1)]);
        assert_eq!(resolved[1].image_id, BYTE_2_ID_42);
    }

    #[test]
    fn rule_two_starts_a_new_row_at_column_zero_without_the_byte() {
        let cells = [cluster(&[M0, M1, M2]), cluster(&[M1])];
        let resolved = resolve_same_colours(0, &cells, FG, UL);
        assert_eq!(tiles(&resolved), vec![(0, 1), (1, 0)]);
        assert_eq!(resolved[1].image_id, 42, "a different row inherits nothing");
    }

    #[test]
    fn rule_three_inherits_the_byte_when_the_column_follows() {
        let cells = [cluster(&[M0, M0, M2]), cluster(&[M0, M1])];
        let resolved = resolve_same_colours(0, &cells, FG, UL);
        assert_eq!(tiles(&resolved), vec![(0, 0), (0, 1)]);
        assert_eq!(resolved[1].image_id, BYTE_2_ID_42);
    }

    #[test]
    fn rule_three_gives_no_byte_for_a_column_that_does_not_follow() {
        // The left cell is column 0; this one says column 2.
        let cells = [cluster(&[M0, M0, M2]), cluster(&[M0, M2])];
        let resolved = resolve_same_colours(0, &cells, FG, UL);
        assert_eq!(tiles(&resolved), vec![(0, 0), (0, 2)]);
        assert_eq!(resolved[1].image_id, 42);
    }

    #[test]
    fn rule_three_gives_no_byte_for_a_different_row() {
        let cells = [cluster(&[M0, M0, M2]), cluster(&[M1, M1])];
        let resolved = resolve_same_colours(0, &cells, FG, UL);
        assert_eq!(tiles(&resolved), vec![(0, 0), (1, 1)]);
        assert_eq!(resolved[1].image_id, 42);
    }

    #[test]
    fn rule_three_gives_no_byte_for_different_colours() {
        let other = TerminalColor::Custom(0, 0, 42);
        let first = cluster(&[M0, M0, M2]);
        let second = cluster(&[M0, M1]);
        let resolved = resolve_placeholder_row(
            [
                (
                    0,
                    Some(PlaceholderCellInput {
                        text: &first,
                        fg: &FG,
                        underline: &UL,
                    }),
                ),
                (
                    1,
                    Some(PlaceholderCellInput {
                        text: &second,
                        fg: &other,
                        underline: &UL,
                    }),
                ),
            ]
            .into_iter(),
        );
        assert_eq!(resolved[1].image_id, 42, "the colour differs, so no byte");
    }

    #[test]
    fn no_left_neighbour_defaults_every_omitted_value_to_zero() {
        let resolved = resolve_same_colours(0, &[cluster(&[])], FG, UL);
        assert_eq!(tiles(&resolved), vec![(0, 0)]);
        assert_eq!(resolved[0].image_id, 42);
        let resolved = resolve_same_colours(0, &[cluster(&[M1])], FG, UL);
        assert_eq!(tiles(&resolved), vec![(1, 0)]);
        let resolved = resolve_same_colours(0, &[cluster(&[M1, M2])], FG, UL);
        assert_eq!(tiles(&resolved), vec![(1, 2)]);
        assert_eq!(resolved[0].image_id, 42);
    }

    #[test]
    fn a_left_cell_that_is_not_a_placeholder_lends_nothing() {
        let first = cluster(&[M1, M1, M2]);
        let second = cluster(&[]);
        let input = |text| PlaceholderCellInput {
            text,
            fg: &FG,
            underline: &UL,
        };
        let resolved = resolve_placeholder_row(
            [
                (0, Some(input(&first))),
                (1, None),
                (2, Some(input(&second))),
            ]
            .into_iter(),
        );
        assert_eq!(tiles(&resolved), vec![(1, 1), (0, 0)]);
        assert_eq!(
            resolved.iter().map(|r| r.col).collect::<Vec<_>>(),
            vec![0, 2]
        );
    }

    #[test]
    fn a_cell_whose_text_is_not_a_placeholder_lends_nothing() {
        let first = cluster(&[M1, M1, M2]);
        let plain = String::from("A");
        let second = cluster(&[]);
        let input = |text| PlaceholderCellInput {
            text,
            fg: &FG,
            underline: &UL,
        };
        let resolved = resolve_placeholder_row(
            [
                (0, Some(input(&first))),
                (1, Some(input(&plain))),
                (2, Some(input(&second))),
            ]
            .into_iter(),
        );
        assert_eq!(resolved.len(), 2, "the plain cell is not resolved");
        assert_eq!(tiles(&resolved), vec![(1, 1), (0, 0)]);
    }

    #[test]
    fn a_gap_in_the_columns_ends_inheritance_even_with_no_none_between() {
        let first = cluster(&[M1, M1, M2]);
        let second = cluster(&[]);
        let input = |text| PlaceholderCellInput {
            text,
            fg: &FG,
            underline: &UL,
        };
        let resolved = resolve_placeholder_row(
            [(0, Some(input(&first))), (5, Some(input(&second)))].into_iter(),
        );
        assert_eq!(tiles(&resolved), vec![(1, 1), (0, 0)]);
    }

    #[test]
    fn an_unknown_mark_leaves_only_its_own_slot_absent() {
        // Absent row, known column and byte: the positions still count.
        let resolved = resolve_same_colours(0, &[cluster(&[UNKNOWN, M1, M2])], FG, UL);
        assert_eq!(tiles(&resolved), vec![(0, 1)]);
        assert_eq!(resolved[0].image_id, BYTE_2_ID_42);
        // Absent column.
        let resolved = resolve_same_colours(0, &[cluster(&[M1, UNKNOWN, M2])], FG, UL);
        assert_eq!(tiles(&resolved), vec![(1, 0)]);
        assert_eq!(resolved[0].image_id, BYTE_2_ID_42);
        // Absent byte.
        let resolved = resolve_same_colours(0, &[cluster(&[M1, M1, UNKNOWN])], FG, UL);
        assert_eq!(tiles(&resolved), vec![(1, 1)]);
        assert_eq!(resolved[0].image_id, 42);
    }

    /// A left cell on row 1, column 4, with most significant byte 2.
    fn left_row1_col4_byte2() -> String {
        cluster(&[M1, MARK_4, M2])
    }
    /// The marks for table indices 4 and 5.
    const MARK_4: char = '\u{0312}';
    const MARK_5: char = '\u{033D}';

    /// Resolve `second` right after `left`, with `second` in colours `fg`.
    fn after_left(left: &str, second: &str, fg: TerminalColor) -> ResolvedPlaceholder {
        let left_fg = FG;
        let underline = UL;
        let resolved = resolve_placeholder_row(
            [
                (
                    0,
                    Some(PlaceholderCellInput {
                        text: left,
                        fg: &left_fg,
                        underline: &underline,
                    }),
                ),
                (
                    1,
                    Some(PlaceholderCellInput {
                        text: second,
                        fg: &fg,
                        underline: &underline,
                    }),
                ),
            ]
            .into_iter(),
        );
        resolved[1]
    }

    #[test]
    fn an_absent_row_with_a_known_column_continues_from_a_matching_left_cell() {
        // The row continues (1), the column is given (2), and the byte follows
        // because the row equals the left cell's.
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[UNKNOWN, M2]), FG);
        assert_eq!((resolved.tile_row, resolved.tile_col), (1, 2));
        assert_eq!(resolved.image_id, BYTE_2_ID_42);
    }

    #[test]
    fn an_absent_row_with_a_known_column_is_zero_without_a_matching_left_cell() {
        let other = TerminalColor::PaletteIndex(43);
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[UNKNOWN, M2]), other);
        assert_eq!((resolved.tile_row, resolved.tile_col), (0, 2));
        assert_eq!(resolved.image_id, 43, "no left cell, so no byte either");

        // And with no left cell at all.
        let resolved = resolve_same_colours(0, &[cluster(&[UNKNOWN, M2])], FG, UL);
        assert_eq!(tiles(&resolved), vec![(0, 2)]);
        assert_eq!(resolved[0].image_id, 42);
    }

    #[test]
    fn an_absent_column_with_a_known_byte_continues_when_the_row_matches() {
        // Row given as 1, the left cell's row: the column continues to 5.
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[M1, UNKNOWN, M2]), FG);
        assert_eq!((resolved.tile_row, resolved.tile_col), (1, 5));
        assert_eq!(resolved.image_id, BYTE_2_ID_42);
    }

    #[test]
    fn an_absent_column_with_a_known_byte_is_zero_when_the_row_differs() {
        // Row given as 0, not the left cell's 1: nothing continues.
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[M0, UNKNOWN, M2]), FG);
        assert_eq!((resolved.tile_row, resolved.tile_col), (0, 0));
        assert_eq!(resolved.image_id, BYTE_2_ID_42, "the given byte stands");
    }

    #[test]
    fn a_known_row_and_byte_with_an_absent_column_gives_the_byte_by_itself() {
        // The left cell's byte is 2; this cell says byte 1 and a different row.
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[M0, UNKNOWN, M1]), FG);
        assert_eq!((resolved.tile_row, resolved.tile_col), (0, 0));
        assert_eq!(resolved.image_id, BYTE_1_ID_42);
    }

    #[test]
    fn a_last_unknown_mark_in_the_row_slot_is_rule_one() {
        // No known slot: the row, the next column and the byte all continue.
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[UNKNOWN]), FG);
        assert_eq!((resolved.tile_row, resolved.tile_col), (1, 5));
        assert_eq!(resolved.image_id, BYTE_2_ID_42);
        let other = TerminalColor::PaletteIndex(43);
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[UNKNOWN]), other);
        assert_eq!((resolved.tile_row, resolved.tile_col), (0, 0));
    }

    #[test]
    fn a_last_unknown_mark_in_the_column_slot_is_rule_two() {
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[M1, UNKNOWN]), FG);
        assert_eq!((resolved.tile_row, resolved.tile_col), (1, 5));
        assert_eq!(resolved.image_id, BYTE_2_ID_42);
        // A different row inherits neither the column nor the byte.
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[M0, UNKNOWN]), FG);
        assert_eq!((resolved.tile_row, resolved.tile_col), (0, 0));
        assert_eq!(resolved.image_id, 42);
    }

    #[test]
    fn a_last_unknown_mark_in_the_byte_slot_is_rule_three() {
        // The column follows the left cell's (4 then 5): the byte is inherited.
        let resolved = after_left(
            &left_row1_col4_byte2(),
            &cluster(&[M1, MARK_5, UNKNOWN]),
            FG,
        );
        assert_eq!((resolved.tile_row, resolved.tile_col), (1, 5));
        assert_eq!(resolved.image_id, BYTE_2_ID_42);
        // A column that does not follow gets no byte.
        let resolved = after_left(&left_row1_col4_byte2(), &cluster(&[M1, M0, UNKNOWN]), FG);
        assert_eq!((resolved.tile_row, resolved.tile_col), (1, 0));
        assert_eq!(resolved.image_id, 42);
    }

    #[test]
    fn marks_after_the_third_are_ignored() {
        let resolved = resolve_same_colours(0, &[cluster(&[M1, M1, M2, M2, UNKNOWN])], FG, UL);
        assert_eq!(tiles(&resolved), vec![(1, 1)]);
        assert_eq!(resolved[0].image_id, BYTE_2_ID_42);
    }

    #[test]
    fn colours_name_ids_by_the_documented_rules() {
        let id_of =
            |color: TerminalColor| resolve_same_colours(0, &[cluster(&[])], color, UL)[0].image_id;
        assert_eq!(id_of(TerminalColor::Black), 0);
        assert_eq!(id_of(TerminalColor::Red), 1);
        assert_eq!(id_of(TerminalColor::White), 7);
        assert_eq!(id_of(TerminalColor::BrightBlack), 8);
        assert_eq!(id_of(TerminalColor::BrightRed), 9);
        assert_eq!(id_of(TerminalColor::BrightYellow), 11);
        assert_eq!(id_of(TerminalColor::BrightWhite), 15);
        assert_eq!(id_of(TerminalColor::PaletteIndex(200)), 200);
        assert_eq!(id_of(TerminalColor::Custom(0x12, 0x34, 0x56)), 0x0012_3456);
        assert_eq!(id_of(TerminalColor::Default), 0);
        assert_eq!(id_of(TerminalColor::DefaultBackground), 0);
    }

    #[test]
    fn the_underline_colour_names_the_placement_by_the_same_rules() {
        let pid_of = |color: TerminalColor| {
            resolve_same_colours(0, &[cluster(&[])], FG, color)[0].placement_id
        };
        assert_eq!(pid_of(TerminalColor::DefaultUnderlineColor), 0);
        assert_eq!(pid_of(TerminalColor::Green), 2);
        assert_eq!(pid_of(TerminalColor::PaletteIndex(7)), 7);
        assert_eq!(pid_of(TerminalColor::Custom(0, 1, 2)), 258);
    }

    #[test]
    fn the_third_mark_is_the_most_significant_byte() {
        // The spec's example: id 33554474 = 42 + (2 << 24).
        let resolved = resolve_same_colours(0, &[cluster(&[M0, M0, M2])], FG, UL);
        assert_eq!(resolved[0].image_id, 33_554_474);
        // The byte can exceed one octet: the table has 297 entries.
        let last = char::from_u32(0x1D244).unwrap();
        let resolved = resolve_same_colours(0, &[cluster(&[M0, M0, last])], FG, UL);
        assert_eq!(resolved[0].image_id, BYTE_296_ID_42);
    }

    #[test]
    fn the_spec_two_by_three_block_resolves_to_the_right_tiles() {
        // Row diacritics only on the first column of each line; the rest of
        // each line gives nothing and inherits.
        let line0 = [cluster(&[M0]), cluster(&[]), cluster(&[])];
        let line1 = [cluster(&[M1]), cluster(&[]), cluster(&[])];
        let first = resolve_same_colours(2, &line0, FG, UL);
        let second = resolve_same_colours(2, &line1, FG, UL);
        assert_eq!(tiles(&first), vec![(0, 0), (0, 1), (0, 2)]);
        assert_eq!(tiles(&second), vec![(1, 0), (1, 1), (1, 2)]);
        assert!(first.iter().chain(&second).all(|r| r.image_id == 42));
    }

    #[test]
    fn an_empty_row_resolves_to_nothing() {
        assert_eq!(resolve_placeholder_row(std::iter::empty()), Vec::new());
    }
}
