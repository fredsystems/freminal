// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the unwritten columns before a soft wrap are.
//!
//! They are either the room a wrapped glyph or block did not fit in, or blanks
//! of the line.

/// The first entry of a row that soft-wraps from the row above it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrappedHead {
    /// Anything that cannot have moved to the next row because it did not fit:
    /// a narrow cell, the lower row of a tall text sizing block, or an entry
    /// whose text is blank.
    Ordinary,
    /// A wide glyph, two columns.
    WideGlyph,
    /// The top-left cell of a text sizing block `columns` wide (its scale times
    /// its width).
    BlockOrigin {
        /// The columns the whole block covers.
        columns: usize,
    },
}

impl WrappedHead {
    /// The columns the head needs on one row: more than one only for a glyph
    /// or block that can have moved whole.
    #[must_use]
    pub const fn columns(self) -> usize {
        match self {
            Self::Ordinary => 1,
            Self::WideGlyph => 2,
            Self::BlockOrigin { columns } => columns,
        }
    }
}

/// Whether a soft-wrapped row whose stored content stops `gap` columns short of
/// its wrap column continues the line without anything between the rows.
///
/// A gap of 0 always does. A gap of `gap` columns also does when it is smaller
/// than the columns `head` needs: the head did not fit in what was left, and
/// the terminal moved it to the next row, leaving columns nobody wrote. The
/// kitty text sizing specification ("Wrapping and overwriting behavior") says
/// of a block: "When drawing a multicell character, if wrapping is enabled
/// (DECAWM is set) and the character's width (`s * w`) does not fit on the
/// current line, the cursor is moved to the start of the next line and the
/// character is drawn there." A wide glyph is moved the same way.
///
/// Any other gap is blanks of the line: a copy pads it with spaces and a word
/// stops there. It is left when a wrapped head is overwritten or erased, and
/// what is at the start of the row now needs fewer columns. An erase of the
/// upper row ends its wrap, but an EL 0 starting past column 0 keeps it when
/// it erases no text, and when it erases text over at least one column and
/// fewer than `head` needs, and those columns are then taken for this gap.
#[must_use]
pub const fn wrap_gap_joins(gap: usize, head: WrappedHead) -> bool {
    gap == 0 || gap < head.columns()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_gap_always_joins() {
        for head in [
            WrappedHead::Ordinary,
            WrappedHead::WideGlyph,
            WrappedHead::BlockOrigin { columns: 4 },
        ] {
            assert!(wrap_gap_joins(0, head), "{head:?}");
        }
    }

    #[test]
    fn a_gap_joins_only_when_the_head_needs_more_columns_than_it_left() {
        assert!(!wrap_gap_joins(1, WrappedHead::Ordinary));
        assert!(wrap_gap_joins(1, WrappedHead::WideGlyph));
        assert!(!wrap_gap_joins(2, WrappedHead::WideGlyph));
        let block = WrappedHead::BlockOrigin { columns: 4 };
        assert!(wrap_gap_joins(1, block));
        assert!(wrap_gap_joins(3, block));
        assert!(!wrap_gap_joins(4, block));
        assert!(!wrap_gap_joins(5, block));
    }

    #[test]
    fn a_one_column_block_is_never_moved() {
        assert!(!wrap_gap_joins(1, WrappedHead::BlockOrigin { columns: 1 }));
    }
}
