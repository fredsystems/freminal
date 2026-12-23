// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The model behind the `multicell_ops` fuzz target.
//!
//! The input is decoded into operations ([`decode_input`]) that are applied
//! straight to a small `Buffer`, skipping the parser: text sizing blocks of
//! every sizing, text with combining marks and selectors, every editing
//! control, scrolling regions and margins, line attributes, resizes and
//! reflows, both alternate-screen entries, idle compaction and a full reset.
//! The driver ([`Session`]) does what the terminal handler does around each
//! call, so a block or a mark reaches the buffer the way it does from a real
//! sequence. Reaching a state like "a 3-row block, cut by ICH, then
//! reflowed" is a few bytes here and a long, specific stream in
//! `terminal_state`.
//!
//! # What the oracles hold the buffer to
//!
//! After every operation (structure):
//!
//! - **Blocks are whole.** Every cell of a block exists, inside the row, with
//!   the block's fields and its own offset, and every row of the block holds
//!   the same text; a text held in the cluster table resolves. Three cases
//!   are not checked, each a place the buffer is documented to leave a partial block:
//!   a block whose top rows have left the retained rows (scrollback eviction,
//!   or the alternate screen dropping top rows), a block lying partly in the
//!   scrollback and partly on the screen (edits reach only the rows on the
//!   screen, never history, so such a block can be torn), and a block that
//!   was in that state earlier and has since scrolled wholly into history.
//! - **Row marks cover the cells**: a row's block mark is at least what its
//!   cells need.
//! - **Wide glyphs are whole**: every filler cell directly follows a head,
//!   and every head is directly followed by its filler, with no exception for
//!   a head that is the last stored cell. What is drawn must match what is
//!   stored, and a head without its filler draws one column wide while the
//!   buffer holds it as two.
//! - **The cursor is on a row** and on a column: a pending wrap waits on the
//!   last column, never past it.
//! - **An attribute change touches only tags, only inside its extent**: text,
//!   geometry and line widths are unchanged, no row outside the rows the
//!   corners name changes, no cell outside the columns changes (a wide glyph
//!   or block row decided by its head or leftmost cell excepted), and padding
//!   is default blanks within the screen's width (see `attribute_change`).
//! - **Compaction is lossless**: after an idle compaction every retained row
//!   holds exactly what it held before.
//!
//! After every snapshot (the flatten runs every few operations, as often as
//! every one):
//!
//! - **Spans**: the block spans the flatten carries equal the ones rebuilt
//!   from the visible rows' cells, row number, column, size, sizing and text,
//!   in order.
//! - **Epochs**: one per visible row, and a window row that renders
//!   differently from the previous snapshot has a new epoch. The reverse is
//!   not asserted: a row reported changed that did not change only costs a
//!   repaint.
//! - **The incremental flatten equals the full merge**, vector by vector.
//! - The crate's own debug assertions (cursor, row counts, scroll region,
//!   epochs carried forward are identical) run inside the buffer and panic
//!   under the fuzz build's debug assertions.
//!
//! Spec: <https://sw.kovidgoyal.net/kitty/text-sizing-protocol/>.

mod attribute_change;
mod driver;
mod ops;
mod oracles;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

pub use driver::{RunFailure, Session};
pub use ops::{
    AlternateEntry, AttributeChoice, EraseDisplay, EraseLine, Header, Input, MAX_OPS, Op,
    SCROLLBACK_LIMITS, SNAPSHOT_SPACINGS, decode_input,
};
pub use oracles::{FlattenVector, OracleFailure};
