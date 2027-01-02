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
//! reflows, both alternate-screen entries, idle compaction and compression,
//! sweeps of the cluster table over text made of long grapheme clusters,
//! command blocks opened and closed at the cursor, small image placements, and
//! a full reset, and saving screen rows and restoring them at the top of the
//! screen (XTSAVE and XTRESTORE), the cut of the text scrollback search
//! reads, and an EL 0 on a soft-wrapped line on the screen, which is written
//! first if there is none (`wrapped_line`).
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
//!   the same text; a text held in the cluster table resolves, and a block
//!   that reaches into the scrollback is held to the same rule as any other.
//!   One case is not checked, the place the buffer is documented to leave a
//!   partial block: a block whose top rows have left the retained rows
//!   (scrollback eviction, or the alternate screen dropping top rows), and the
//!   lower rows that are left of it as they move. Each screen's memory of them
//!   is forgotten when that screen's rows are replaced, by a reflow (the parked
//!   primary's too), a reset or a cleared alternate screen. While any retained
//!   row is packed into a compressed block, the partial blocks remembered from
//!   earlier checks are kept even when no cell of them is seen: what is left
//!   of one can sit in a packed row, out of the scan's sight, and come back
//!   when that row is unpacked. The memory is dropped again once no row is
//!   packed.
//!
//!   Compressed history is not read while the input runs, nor is the primary
//!   screen while the alternate one shows. After the last operation the
//!   history is unpacked and these structure rules are run over the primary
//!   screen once more ([`Session::judge_history`]): when it has packed rows,
//!   and always when the input ends on the alternate screen. Left unjudged:
//!   damage in rows dropped before the input ends; a torn block with the size,
//!   sizing, text and column of a partial one that is remembered, whether or
//!   not any row is packed, and, while one is, even after the partial one is
//!   gone; and a block whose top row left the buffer while a row it should
//!   still cover was packed, which is taken to be partial.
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
//! - **A cluster id never changes meaning** (`cluster_identity`): the first time
//!   a raw cluster id is seen in a cell, the text it names is recorded; every
//!   later sighting must name the same text, and a cell's id must resolve at
//!   all. A freed slot's id is handed out again only with a new raw value, so
//!   this catches an entry freed while a holder could still name it, and new
//!   text taking its place. It reads the rows the buffer holds as cells after
//!   every operation: the active screen's live and compact rows. Rows packed
//!   into compressed blocks and the screen that is not showing are not read
//!   there, because reading them would decompress them; they are covered at
//!   each sweep, below.
//! - **A sweep changes no cell's text** (`reclaim_text`): at an
//!   `Op::ReclaimClusters` the operations before it are replayed on a fresh
//!   buffer, and so are they and the sweep. Replays are disposable, so each is
//!   read in full (scrollback decompressed, then the screen, then the other
//!   screen after switching to it) without disturbing the run's own storage,
//!   and the two readings must hold the same text, character for character.
//!   The ids in the second reading go through the identity oracle, which is
//!   what covers compressed rows and the parked screen. The run's buffer is
//!   compared with the second replay (cluster table counters, retained row
//!   count, visible cells) so a replay that is not the run is reported as a
//!   harness fault, not a finding. A replay costs the operations before the
//!   sweep, twice, so an input of `n` operations costs up to `n` squared in
//!   operation applications; [`MAX_OPS`] keeps that small, and
//!   `TWIN_COMPARISONS_PER_INPUT` caps how many sweeps per input are compared.
//! - **A refused tall block changes nothing** (`refused_block`): when a block
//!   more than one row tall draws nothing, the retained rows (cells, line
//!   widths, origin and join), their count and first number, the cursor and
//!   the pending wrap equal what they were before it; the buffer must refuse
//!   a block before it wraps, scrolls or moves the cursor. Held only where
//!   that is sound: the screen held no lower-row cell of a block beforehand
//!   (a block that meets one is moved past it first, which moves the cursor
//!   legitimately, and cannot be told from a first-fit refusal from outside),
//!   and holds none afterwards (so nothing was drawn). Blocks one row tall
//!   are not covered, since a discard for width may take a wrap on purpose.
//!   Reads public accessors only; a row packed into a compressed block is
//!   not decompressed. Operations that do not meet those conditions are not
//!   checked, so a refusal that follows a tall block on screen goes unseen
//!   until the screen is cleared. A block whose text the cluster table has no
//!   room for is drawn (U+FFFD as its text, its size and place kept), so the
//!   rule counts it as drawn. The fuzz input cannot hold the 256 KiB of live
//!   block text that makes the table refuse, so that fallback is covered by a
//!   unit test in `refused_block`, not by the target.
//! - **Command blocks and placements follow the rows** (`row_holders`): after an
//!   operation that moves rows and recorded a translation (a scroll in a region
//!   that adjoins the scrollback, an unscroll), every command block whose prompt
//!   row the translation keeps is still there, each of its rows the translation
//!   keeps exactly (prompt, command, output, end) is on a row holding what the
//!   old row held, and a block whose prompt row the translation removes is gone.
//!   Placements follow kitty's scroll with margins. A splice that only takes
//!   rows out (unscroll) or only puts rows in (a scroll that saves its top
//!   lines), with rows below the scroll region, treats a placement by the rows
//!   it showed before: one that straddles the region's bottom edge or the
//!   window's top, or lies wholly below the region, keeps its screen rows; one
//!   wholly inside moves with its text, loses the rows that leave through the
//!   edge (the bottom after a removal, the top after a save) and is gone only
//!   when none is left; one wholly in the scrollback follows its text. The
//!   splice's kind and extent are read from the recorded translation and the
//!   rows captured before, not from the buffer's placement code. With nothing
//!   below the region, or a splice that does both, a placement follows its
//!   text: it is still there, in its column, with its first row on the content
//!   it was on, unless the translation keeps none of its rows. A block or
//!   placement the translation has nothing left for may be gone. Rows that are
//!   not expected to keep their content (part of a tall block) are skipped as
//!   in the row oracle.
//!   Only rows at or after the splice are renumbered, so the holders that
//!   matter sit on or below the bottom of the region. Without a translation
//!   (a scroll that rotates the screen's rows in place) nothing is checked.
//! - **No erase leaves a stub of a block from the scrollback**
//!   (`straddling_tear`): a block more than one row tall whose top-left cell was
//!   in the scrollback, and which was whole, is after a line move (scroll,
//!   reverse index, insert or delete of lines, unscroll, the line save of a
//!   region), a cell edit (insert, delete or erase of characters, EL, ED 0 to
//!   2), a change of line size, text or a block drawn in either insert mode, the
//!   restore of saved screen rows, or ED 3, either still whole where the
//!   operation's translation sends its top row, or gone: no lower-row cell of
//!   it is left in any retained row. Eviction at the scrollback limit may take
//!   the top row and leave the lower ones; ED 3 may not. A block that cannot be
//!   told from another (same size, text and left column), or that has a packed
//!   row, is not followed.
//! - **The search corpus is the flatten's text** (`search_corpus`): at an
//!   `Op::SearchCorpus` the text cut in place from the screen showing, and its
//!   scrollback, has the characters and column spans of the full flattens,
//!   and the cut leaves every retained row stored as it was: none
//!   decompressed, none given a restored copy. A replay of the operations is
//!   cut too, under the same rule, since the run's compacted rows may already
//!   hold the copies earlier oracles left. The flattens read that replay, so
//!   the run's compressed rows stay compressed.
//! - **Soft wraps end when they must, and only then** (`erased_wrap`): an erase
//!   ends wraps only on the rows its sequence clears itself. The cursor row
//!   after ECH, DCH or EL 2 and after an EL 0 with the cursor in column 0, the
//!   rows ED clears, and the first screen row's mark after a full clear are not
//!   left wrapped; the cursor row after EL 1 or ED 1 ends its wrap exactly when
//!   no text is left on it; every other wrapping row, the cursor row of an EL 0
//!   from any other column among them, still wraps after ECH, DCH, ICH, EL,
//!   partial ED and a line size change, whatever its cells did; and a text
//!   write that caused no scroll (either insert mode) ends no wrap. What is not
//!   held is listed there.
//! - **Grouped inserts change nothing** (`insert_grouping`): text written in
//!   insert mode leaves the rows, the cursor, the pending wrap and the
//!   placements that writing its clusters one at a time leaves. Two replays of
//!   the operations before the write are built, and the write is made each way
//!   on one of them. `INSERT_COMPARISONS_PER_INPUT` caps how many writes per
//!   input are compared.
//! - The cluster table's own accounting (counters against slots, lookup map,
//!   free list) is asserted by a debug assertion at the end of every sweep.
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
mod cluster_identity;
mod driver;
mod erased_wrap;
mod insert_grouping;
mod ops;
mod oracles;
mod reclaim_text;
mod refused_block;
mod row_holders;
mod search_corpus;
mod straddling_tear;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
mod wrapped_line;

pub use driver::{HistoryJudgement, RunFailure, Session};
pub use ops::{
    AlternateEntry, AttributeChoice, EraseDisplay, EraseLine, Header, Input, MAX_OPS, Op,
    SCROLLBACK_LIMITS, SNAPSHOT_SPACINGS, WrapColumn, WrapSide, WrapText, decode_input,
};
pub use oracles::{FlattenVector, OracleFailure};
pub use refused_block::RefusedBlockChange;
