// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Content identity for the lines the shaping cache is asked to shape.
//!
//! The cache finds a line's cached run by hashing every character of the
//! line, which costs per character even when nothing changed. A snapshot
//! already says which rows changed: every visible row carries a content
//! epoch, a stamp the buffer issues once, never reuses, and changes exactly
//! when the row's rendered content changes (see
//! `TerminalSnapshot::row_epochs`). A [`LineKey`] pairs that epoch with the
//! row's logical number, so a line whose key is unchanged can reuse its run
//! without looking at its characters.
//!
//! The row number is part of the key because the epoch alone says "this
//! window position renders what it rendered", while the number says which
//! buffer row that is. A reflow or a screen switch renumbers rows, so every
//! key of the old numbering stops matching, and the content hash decides
//! instead. A screen position is never part of a key: it names a place on
//! screen, not a row, and scrolling moves rows under it.

use freminal_common::buffer_states::row_number::RowNumber;

/// The identity of one line's content: the buffer row it came from and that
/// row's content epoch.
///
/// Two lines with equal keys hold the same rendered content, because an epoch
/// is stamped once per distinct content and never reused. Unequal keys say
/// nothing: the same content can be re-stamped, so a mismatch falls back to
/// the content hash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LineKey {
    /// The logical number of the buffer row.
    row: RowNumber,
    /// The row's content epoch.
    epoch: u64,
}

/// The [`LineKey`]s of the lines of one `shape_visible` call, top to bottom.
///
/// Built from a snapshot's visible window: line `i` is buffer row
/// `first_row + i` with content epoch `epochs[i]`. Holds no allocation, only
/// the borrowed epochs.
///
/// `epochs` must have exactly one entry per line of the characters passed
/// alongside it. A line past the end of `epochs`, or any line of
/// [`Self::none`], has no key and is always found by hashing: that is the
/// right answer for a line the buffer did not stamp (anything synthesised for
/// the frame, such as a fold placeholder or a search overlay line).
#[derive(Debug, Clone, Copy)]
pub struct VisibleRowKeys<'a> {
    /// The logical number of the buffer row shown on the first line.
    first_row: RowNumber,
    /// One content epoch per line, top to bottom.
    epochs: &'a [u64],
}

impl<'a> VisibleRowKeys<'a> {
    /// No line has a key: every line is found by hashing its content.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            first_row: RowNumber::ZERO,
            epochs: &[],
        }
    }

    /// The keys of a window whose first line is buffer row `first_row` and
    /// whose line `i` has content epoch `epochs[i]`.
    #[must_use]
    pub const fn new(first_row: RowNumber, epochs: &'a [u64]) -> Self {
        Self { first_row, epochs }
    }

    /// How many lines have a key.
    pub(super) const fn len(&self) -> usize {
        self.epochs.len()
    }

    /// The key of line `line`, or `None` when the line has none.
    pub(super) fn key(&self, line: usize) -> Option<LineKey> {
        let epoch = *self.epochs.get(line)?;
        Some(LineKey {
            row: self.first_row.saturating_add(line),
            epoch,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn none_gives_no_line_a_key() {
        let keys = VisibleRowKeys::none();
        assert_eq!(keys.len(), 0);
        assert_eq!(keys.key(0), None);
    }

    #[test]
    fn a_line_is_keyed_by_its_row_number_and_epoch() {
        let epochs = [7, 7, 9];
        let keys = VisibleRowKeys::new(RowNumber::new(100), &epochs);
        assert_eq!(keys.len(), 3);
        assert_eq!(
            keys.key(0),
            Some(LineKey {
                row: RowNumber::new(100),
                epoch: 7
            })
        );
        assert_eq!(
            keys.key(2),
            Some(LineKey {
                row: RowNumber::new(102),
                epoch: 9
            })
        );
        // Equal epochs on two rows are still two keys.
        assert_ne!(keys.key(0), keys.key(1));
        assert_eq!(keys.key(3), None, "a line past the epochs has no key");
    }

    #[test]
    fn the_same_epoch_on_another_row_is_another_key() {
        let epochs = [5];
        let here = VisibleRowKeys::new(RowNumber::new(10), &epochs);
        let there = VisibleRowKeys::new(RowNumber::new(11), &epochs);
        assert_ne!(here.key(0), there.key(0));
    }

    #[test]
    fn the_alternate_screen_numbers_rows_apart_from_the_primary() {
        let epochs = [5];
        let primary = VisibleRowKeys::new(RowNumber::ZERO, &epochs);
        let alternate = VisibleRowKeys::new(RowNumber::ALTERNATE_BASE, &epochs);
        assert_ne!(primary.key(0), alternate.key(0));
    }
}
