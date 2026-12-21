// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `MulticellSpan`: one row's slice of a text sizing block, as a snapshot
//! carries it.
//!
//! The flattened characters of a snapshot hold a block as a single entry per
//! row (see `Buffer::visible_as_tchars_and_tags`), so a renderer cannot recover
//! the block's size or text from them. A snapshot therefore carries a sparse
//! list of spans next to the characters, one per row a block covers, and a
//! frame that shows no block carries the shared empty list.

use std::sync::{Arc, LazyLock};

use super::{row_number::RowNumber, tchar::TChar, text_sizing::TextSizing};

/// One row's slice of a text sizing block.
///
/// Every row a block covers has one span, so each row can be drawn on its own:
/// a bounded rebuild of a single row stays correct without looking at the
/// block's other rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MulticellSpan {
    /// The row this slice is on, as a logical [`RowNumber`] (the addressing
    /// image placements use), not a window position.
    pub row: RowNumber,
    /// The column of the slice's first cell (the block's `dx == 0` cell).
    pub col: usize,
    /// The columns the block covers on this row: the scale times the width,
    /// 1 to 49.
    pub columns: u8,
    /// Which row of the block this is, counted from the block's top row.
    pub dy: u8,
    /// The block's sizing. The width is the block's resolved width in cells
    /// before scaling, never the natural-width marker, because a block only
    /// exists once its width is known.
    pub sizing: TextSizing,
    /// The block's text.
    pub text: TChar,
}

impl MulticellSpan {
    /// Whether `other` draws the same as `self` would if it were on `self`'s
    /// row: every field but the row number.
    ///
    /// The comparison the epoch of a row needs, where the same content at the
    /// same window position must compare equal even though a scrolled window
    /// names its rows differently.
    #[must_use]
    pub fn draws_like(&self, other: &Self) -> bool {
        self.col == other.col
            && self.columns == other.columns
            && self.dy == other.dy
            && self.sizing == other.sizing
            && self.text == other.text
    }

    /// The list a frame without any block carries.
    ///
    /// One shared allocation: every call hands out a clone of the same `Arc`,
    /// so a frame without blocks allocates nothing for the field and two such
    /// frames compare equal with `Arc::ptr_eq`.
    #[must_use]
    pub fn none() -> Arc<[Self]> {
        static NONE: LazyLock<Arc<[MulticellSpan]>> = LazyLock::new(|| Arc::from([]));
        Arc::clone(&NONE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::text_sizing::ExplicitWidth;

    fn span(row: u64, col: usize) -> MulticellSpan {
        MulticellSpan {
            row: RowNumber::new(row),
            col,
            columns: 2,
            dy: 0,
            sizing: TextSizing {
                width: ExplicitWidth::clamped(1),
                ..TextSizing::default()
            },
            text: TChar::Ascii(b'x'),
        }
    }

    #[test]
    fn draws_like_ignores_only_the_row() {
        assert!(span(3, 4).draws_like(&span(9, 4)));
        assert!(!span(3, 4).draws_like(&span(3, 5)));
        let mut other = span(3, 4);
        other.dy = 1;
        assert!(!span(3, 4).draws_like(&other));
        other = span(3, 4);
        other.text = TChar::Ascii(b'y');
        assert!(!span(3, 4).draws_like(&other));
    }

    #[test]
    fn none_is_one_shared_empty_list() {
        let a = MulticellSpan::none();
        let b = MulticellSpan::none();
        assert!(a.is_empty());
        assert!(Arc::ptr_eq(&a, &b));
    }
}
