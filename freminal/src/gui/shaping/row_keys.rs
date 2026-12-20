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

use std::hash::{Hash, Hasher};

use rustc_hash::FxHasher;

use freminal_common::buffer_states::{multicell_span::MulticellSpan, row_number::RowNumber};

/// The identity of one line's content: the buffer row it came from, that
/// row's content epoch, and the sizing of the text sizing blocks on it.
///
/// Two lines with equal keys hold the same rendered content, because an epoch
/// is stamped once per distinct content and never reused. Unequal keys say
/// nothing: the same content can be re-stamped, so a mismatch falls back to
/// the content hash.
///
/// The block sizing is part of the key although the epoch already changes
/// whenever a block does: the epoch names the content of the window the
/// caller took the keys from, while the spans are handed in separately, and a
/// key must not match a line shaped for different spans whatever the epoch
/// says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct LineKey {
    /// The logical number of the buffer row.
    row: RowNumber,
    /// The row's content epoch.
    epoch: u64,
    /// [`block_shape_digest`] of the line's blocks; `0` for a line with none.
    blocks: u64,
}

/// Feed `hasher` what decides how the blocks of one line are sized and
/// placed: each slice's column, columns, `dy` and sizing, in order. The
/// block text is left out because the row's content epoch (and the line hash,
/// which reads the text itself) already covers it.
pub(super) fn hash_block_shapes<H: Hasher>(blocks: &[MulticellSpan], hasher: &mut H) {
    blocks.len().hash(hasher);
    for block in blocks {
        block.col.hash(hasher);
        block.columns.hash(hasher);
        block.dy.hash(hasher);
        block.sizing.hash(hasher);
    }
}

/// A digest of [`hash_block_shapes`], or `0` for a line with no blocks, which
/// costs nothing.
fn block_shape_digest(blocks: &[MulticellSpan]) -> u64 {
    if blocks.is_empty() {
        return 0;
    }
    let mut hasher = FxHasher::default();
    hash_block_shapes(blocks, &mut hasher);
    hasher.finish()
}

/// The `LineKey`s of the lines of one `shape_visible` call, top to bottom.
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
///
/// The window's text sizing blocks ride along (see [`Self::with_multicells`]):
/// they are addressed by the same logical row numbers, and a line's block
/// slices are part of its identity.
#[derive(Debug, Clone, Copy)]
pub struct VisibleRowKeys<'a> {
    /// The logical number of the buffer row shown on the first line.
    first_row: RowNumber,
    /// One content epoch per line, top to bottom.
    epochs: &'a [u64],
    /// The block slices of the window, ascending by row, then by column. Empty
    /// when the window shows no block.
    multicells: &'a [MulticellSpan],
}

impl<'a> VisibleRowKeys<'a> {
    /// No line has a key: every line is found by hashing its content.
    #[must_use]
    pub const fn none() -> Self {
        Self {
            first_row: RowNumber::ZERO,
            epochs: &[],
            multicells: &[],
        }
    }

    /// The keys of a window whose first line is buffer row `first_row` and
    /// whose line `i` has content epoch `epochs[i]`.
    #[must_use]
    pub const fn new(first_row: RowNumber, epochs: &'a [u64]) -> Self {
        Self {
            first_row,
            epochs,
            multicells: &[],
        }
    }

    /// These keys, with the text sizing blocks of the same window.
    ///
    /// `multicells` is a snapshot's `multicells()` list: one slice per row a
    /// block covers, ascending by row number and, within a row, by column.
    /// A line draws its block cells as scaled runs instead of ordinary text.
    /// Without this call every cell is ordinary text. The spans are
    /// addressed by row number from the window's first row, so they take
    /// effect only on keys that cover the window ([`Self::none`] has no rows
    /// and ignores them).
    #[must_use]
    pub const fn with_multicells(self, multicells: &'a [MulticellSpan]) -> Self {
        Self { multicells, ..self }
    }

    /// These keys without any line's epoch: no line has a key, so every line
    /// is found by hashing its content, but the block slices stay, addressed
    /// by row number from the window's first row.
    ///
    /// For a window whose epochs do not line up with its lines: the epochs
    /// cannot be trusted, the block slices (one list, by row) still can.
    #[must_use]
    pub(super) const fn without_epochs(self) -> Self {
        Self {
            epochs: &[],
            ..self
        }
    }

    /// How many lines have a key.
    pub(super) const fn len(&self) -> usize {
        self.epochs.len()
    }

    /// The block slices on line `line`, in column order; empty for a line with
    /// none, which is every line of a window without blocks.
    #[inline]
    pub(super) fn blocks(&self, line: usize) -> &'a [MulticellSpan] {
        if self.multicells.is_empty() {
            return &[];
        }
        self.blocks_of_line(line)
    }

    /// The search behind [`Self::blocks`], out of line: a window with blocks
    /// is the rare case, and keeping this body out of the callers keeps the
    /// per-line key lookup small enough to inline into the cache-hit loop.
    #[inline(never)]
    fn blocks_of_line(&self, line: usize) -> &'a [MulticellSpan] {
        let row = self.first_row.saturating_add(line);
        let start = self.multicells.partition_point(|span| span.row < row);
        let rest = self.multicells.get(start..).unwrap_or_default();
        let count = rest.iter().take_while(|span| span.row == row).count();
        rest.get(..count).unwrap_or_default()
    }

    /// The key of line `line`, or `None` when the line has none.
    #[inline]
    pub(super) fn key(&self, line: usize) -> Option<LineKey> {
        let epoch = *self.epochs.get(line)?;
        let blocks = if self.multicells.is_empty() {
            0
        } else {
            block_shape_digest(self.blocks_of_line(line))
        };
        Some(LineKey {
            row: self.first_row.saturating_add(line),
            epoch,
            blocks,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::{
        tchar::TChar,
        text_sizing::{TextScale, TextSizing},
    };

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
                epoch: 7,
                blocks: 0
            })
        );
        assert_eq!(
            keys.key(2),
            Some(LineKey {
                row: RowNumber::new(102),
                epoch: 9,
                blocks: 0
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

    const NO_SPANS: &[MulticellSpan] = &[];

    fn span(row: u64, col: usize, scale: u8) -> MulticellSpan {
        MulticellSpan {
            row: RowNumber::new(row),
            col,
            columns: scale,
            dy: 0,
            sizing: TextSizing {
                scale: TextScale::clamped(u32::from(scale)),
                ..TextSizing::default()
            },
            text: TChar::Ascii(b'x'),
        }
    }

    #[test]
    fn blocks_of_a_line_are_the_slices_on_its_row() {
        let epochs = [1, 2, 3, 4];
        let spans = [span(11, 0, 2), span(11, 5, 2), span(13, 1, 3)];
        let keys = VisibleRowKeys::new(RowNumber::new(10), &epochs).with_multicells(&spans);
        assert_eq!(keys.blocks(0), NO_SPANS);
        assert_eq!(keys.blocks(1), &spans[..2]);
        assert_eq!(keys.blocks(2), NO_SPANS);
        assert_eq!(keys.blocks(3), &spans[2..]);
        assert_eq!(keys.blocks(4), NO_SPANS, "past the window");
    }

    #[test]
    fn without_epochs_drops_every_key_but_keeps_the_blocks() {
        let epochs = [1, 2];
        let spans = [span(11, 0, 2)];
        let keys = VisibleRowKeys::new(RowNumber::new(10), &epochs)
            .with_multicells(&spans)
            .without_epochs();
        assert_eq!(keys.len(), 0);
        assert_eq!(keys.key(1), None);
        assert_eq!(keys.blocks(1), &spans[..]);
    }

    #[test]
    fn a_window_without_blocks_has_no_blocks_on_any_line() {
        let epochs = [1, 2];
        let keys = VisibleRowKeys::new(RowNumber::new(10), &epochs);
        assert_eq!(keys.blocks(0), NO_SPANS);
        assert_eq!(keys.blocks(1), NO_SPANS);
    }

    #[test]
    fn the_block_sizing_is_part_of_the_line_key() {
        let epochs = [5];
        let double = [span(0, 0, 2)];
        let triple = [span(0, 0, 3)];
        let plain = VisibleRowKeys::new(RowNumber::ZERO, &epochs);
        let with_double = plain.with_multicells(&double);
        let with_triple = plain.with_multicells(&triple);
        assert_ne!(plain.key(0), with_double.key(0), "a block changes the key");
        assert_ne!(
            with_double.key(0),
            with_triple.key(0),
            "the same epoch at another scale is another key"
        );
        assert_eq!(
            with_double.key(0),
            plain.with_multicells(&double).key(0),
            "equal sizing gives equal keys"
        );
    }

    #[test]
    fn blocks_on_other_rows_do_not_change_a_line_key() {
        let epochs = [5, 6];
        let spans = [span(1, 0, 2)];
        let plain = VisibleRowKeys::new(RowNumber::ZERO, &epochs);
        let with = plain.with_multicells(&spans);
        assert_eq!(plain.key(0), with.key(0));
        assert_ne!(plain.key(1), with.key(1));
    }

    #[test]
    fn the_alternate_screen_numbers_rows_apart_from_the_primary() {
        let epochs = [5];
        let primary = VisibleRowKeys::new(RowNumber::ZERO, &epochs);
        let alternate = VisibleRowKeys::new(RowNumber::ALTERNATE_BASE, &epochs);
        assert_ne!(primary.key(0), alternate.key(0));
    }
}
