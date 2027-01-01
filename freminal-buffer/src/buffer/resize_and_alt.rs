// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Buffer resize, reflow, and alternate-screen management.
//!
//! This module contains methods for resizing the terminal buffer (width and
//! height), reflowing soft-wrapped lines to a new width, enforcing the
//! scrollback row limit, and switching between the primary and alternate
//! screen buffers.

use std::sync::Arc;

use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cluster_table::ClusterTable,
    cursor::CursorState,
    format_tag::FormatTag,
    modes::{decawm::Decawm, declrmm::Declrmm, decom::Decom, lnm::Lnm},
    row_number::RowNumber,
    word_characters::WordCharacters,
};

use crate::row::{Row, RowBlocks, RowJoin, RowOrigin, WrapRecord, is_blank_at};

use super::command_block_log::{BlockRemap, CommandBlockLog};
use super::cursor::SavedCursorPin;
use super::history_width::HistoryWidth;
use super::images::NarrowedRows;
use super::multicell::{PlacedBlockCell, ScreenLimit, erase_unsound_blocks, placed_block_cells};
use super::reflow_remap::{OldRowMeta, ReflowRemap};
use super::{Buffer, HistoryEpoch, ParkedScreen, RowStore, WrapState};
use crate::image_store::ImageStore;

/// What [`Buffer::restore_column_mode`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnRestore {
    /// The saved width differed, so the buffer was resized.
    Resized,
    /// The saved width was the current one; only the clear and home ran.
    SameWidth,
}
use crate::placement_store::PlacementStore;

/// What entering the alternate screen does to its contents.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AlternateContents {
    /// Keep a parked alternate screen as it was; a first-ever one is blank.
    Keep,
    /// The alternate screen comes up blank, with the current background.
    Clear,
}

/// The left/right margin state both screens share (DECLRMM and DECSLRM).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::buffer) struct LeftRightMargins {
    declrmm: Declrmm,
    left: usize,
    right: usize,
}

/// Whether a row shows nothing: every cell it stores is a default blank, a
/// space with no colour, weight, decoration, hyperlink or blink. A row with no
/// stored cells is blank. A row compressed into a block is not read.
///
/// A coloured blank (background colour erase) is not blank: the colour is
/// content, and neither is a cell of a text sizing block.
fn row_is_blank_by_content(row: &Row) -> bool {
    !row.is_evicted()
        && row.characters().iter().all(|cell| {
            *cell.tchar() == b' ' && cell.tag().is_visually_default()
        })
        // A block of spaces is content: dropping its row would tear it. The
        // row's mark is read first, so an ordinary row pays one comparison.
        && (row.blocks() == RowBlocks::Absent
            || row.characters().iter().all(|cell| cell.multicell().is_none()))
}

/// Which screen a parked store holds, and the state of its history.
#[derive(Debug, Clone, Copy)]
struct ParkedKind {
    kind: BufferType,
    history: HistoryWidth,
}

/// What resizing the parked primary screen takes from the buffer holding it.
#[derive(Debug)]
struct LentToPrimary<'a> {
    history: HistoryWidth,
    clusters: &'a mut ClusterTable,
}

impl Buffer {
    /// The fewest columns a resize can leave: the width of one wide character.
    ///
    /// Text that does not fit is blanked, and stays so when the width
    /// returns. In one column that is every wide character, and in none it is
    /// everything. A text sizing block wider than this is still lost.
    pub const MIN_COLUMNS: usize = 2;

    /// Resize the terminal buffer and return the adjusted `scroll_offset`.
    ///
    /// The caller passes in the current `scroll_offset` (from `ViewState`) and
    /// receives back the clamped/reset value that should be stored into `ViewState`.
    ///
    /// A width below [`Self::MIN_COLUMNS`] is taken as that many. A narrow
    /// width can still lose text for good, because the extra rows that long
    /// lines wrap into count against the scrollback limit.
    pub fn set_size(&mut self, new_width: usize, new_height: usize, scroll_offset: usize) -> usize {
        let new_width = new_width.max(Self::MIN_COLUMNS);
        let width_changed = new_width != self.width;
        let height_changed = new_height != self.height;

        // A history left at another width by a column switch is wrapped by
        // any resize, one that changes neither dimension included. The
        // alternate screen leaves it to the parked primary's resize below.
        let pending = self.history_width == HistoryWidth::Mixed;
        let wrap_history = pending && self.kind != BufferType::Alternate;

        if !width_changed && !height_changed && !pending {
            return scroll_offset;
        }

        let (old_width, old_height) = (self.width, self.height);

        // The parked screens are resized last, from the old dimensions. They
        // are taken out for the duration so that the invariant checks run by
        // the steps below never see a parked store whose size has not caught
        // up with `self.width` / `self.height` yet.
        let parked_primary = self.parked_primary.take();
        let parked_alternate = self.parked_alternate.take();
        // The left/right margins are shared by both screens and are
        // revalidated below; the parked screens are resized under the same
        // pre-resize margins so their saved cursors settle on the same edge.
        let margins = self.shared_left_right_margins();

        // The saved cursor (DECSC) is kept in screen coordinates, which this
        // resize invalidates. Pin its cell now, carry it through the reflow,
        // height change and any dropped rows below, and read it back at the
        // end.
        let mut saved_pin = self.pin_saved_cursor();

        // ---- NO BLANKET DECOMPACT NEEDED ----
        // An earlier version of this function force-decompacted every row
        // (including all of scrollback) up front on every resize, which was a
        // severe CPU regression on height-only resizes (`shrink_height`,
        // `grow_height`): those never read cell content at all, so the
        // decompact-all-then-recompact-all round trip was pure waste. No
        // explicit decompaction pass is needed here:
        //   - A width change reflows via `reflow_to_width`, which takes every
        //     row's cells by value through `Row::into_cells` — which decompacts
        //     a compact row — and then replaces `self.rows` wholesale with fresh
        //     `Live` rows built by `Row::from_cells`. Scrollback ends up
        //     all-`Live` as a side effect of reflow, not an explicit pass.
        //   - A height-only resize never reads cell content: it only touches
        //     `row.dirty` (a bool) and `row.set_max_width` (a `usize` field),
        //     neither of which requires the row to be `Live`.
        //   - `Row::truncate_cells_to_width` (called below when width
        //     changes) now no-ops without decompacting whenever the stored
        //     cell count already fits the new width — the common case for a
        //     height-only resize, where width didn't change at all.
        // Out-of-window rows are left `Live` after a resize; (re-)compacting
        // them is deferred to the PTY thread's idle tick via
        // `Buffer::compact_idle_scrollback`, not
        // performed synchronously here.

        // ---- WIDTH CHANGE → REFLOW ----
        // Alternate buffers must never reflow (they represent a fixed-size screen,
        // not a scrollback history).  Reflow re-wraps logical lines which can
        // create more or fewer rows than `height`, breaking the invariant that
        // alternate buffers always have exactly `height` rows.  Instead, just
        // update each row's max_width (content that extends beyond the new width
        // is simply clipped, which matches xterm/VT behaviour).
        let after_reflow = if (width_changed || wrap_history) && self.kind != BufferType::Alternate
        {
            self.reflow_rows(new_width, &mut saved_pin, 0);
            0
        } else {
            scroll_offset
        };

        // ---- HEIGHT CHANGE → GROW/SHRINK SCREEN ----
        // For alternate buffers we must ALWAYS reconcile row count with the
        // target height, even when only the width changed (reflow was skipped
        // above, so rows.len() is still the old height — but we also guard
        // against any future code path that could desync them).
        let needs_height_adjust =
            height_changed || (self.kind == BufferType::Alternate && self.rows.len() != new_height);

        let mut after_resize = if needs_height_adjust {
            let adjusted = self.resize_height(new_height, after_reflow);

            // Validate scroll region against new height.
            //
            // `self.height` is still the OLD height here (updated at line 785).
            //
            // If the scroll region covered the entire old screen (which is the
            // default after a DECSTBM reset), expand it
            // to cover the entire NEW screen.  Without this, growing the buffer
            // (e.g. from 29→58 rows when a split pane is closed) leaves the
            // scroll region at the old height.  Full-screen TUIs like nvim that
            // redraw via space-fill + LF rather than ED hit the old
            // scroll_region_bottom and start scrolling prematurely, causing the
            // lower half of the screen to never be written.
            let old_max_bottom = self.height.saturating_sub(1);
            let new_max_bottom = new_height.saturating_sub(1);

            let was_full_screen =
                self.scroll_region_top == 0 && self.scroll_region_bottom == old_max_bottom;

            if was_full_screen {
                // Region was full-screen → keep it full-screen at the new size.
                self.scroll_region_top = 0;
                self.scroll_region_bottom = new_max_bottom;
            } else if self.scroll_region_bottom >= new_height
                || self.scroll_region_top >= new_height
                || self.scroll_region_top >= self.scroll_region_bottom
            {
                // Region is now invalid → reset to full screen.
                self.scroll_region_top = 0;
                self.scroll_region_bottom = new_max_bottom;
            } else {
                // Partial region still valid → just clamp bottom.
                self.scroll_region_bottom = self.scroll_region_bottom.min(new_max_bottom);
            }

            adjusted
        } else {
            after_reflow
        };

        // Update buffer scalars
        self.width = new_width;
        self.height = new_height;

        if width_changed {
            self.revalidate_left_right_margins(old_width);
        }

        if width_changed {
            self.resize_tab_stops(new_width);
        }

        // Ensure every row's max_width matches the new buffer width.
        // For alternate buffers (which skip reflow), the row-level cache
        // entries still contain flattened data at the old width — we must
        // invalidate them so the next `flatten_visible` re-flattens every
        // row at the new width.  Without this, nvim (and any full-screen
        // TUI on the alternate screen) renders with stale row data after a
        // resize, causing gaps, uncolored cells, and mispositioned content.
        // Before the clip below cuts a block at the new right edge.
        self.erase_blocks_that_do_not_fit(ScreenLimit::new(new_width, new_height));

        if width_changed || wrap_history {
            self.clip_rows_to_width(new_width);
        }

        self.move_cursor_past_pending_wrap();

        // Always clamp cursor after size change
        self.clamp_cursor_after_resize();

        if self.kind != BufferType::Alternate {
            // Rows dropped from the bottom move a view measured up from the
            // bottom by as many rows. Follow the content, not the row count.
            let dropped_rows = self.drop_blank_rows_the_cursor_needs(&mut saved_pin);
            after_resize = after_resize.saturating_sub(dropped_rows);
            self.keep_cursor_on_writable_screen();
        }

        // Enforce scrollback limit after resize (reflow may have created extra rows).
        // No compaction happens here — rows that end up out of the visible
        // window are left `Live`; compaction is deferred to
        // `Buffer::compact_idle_scrollback`, called from the PTY thread's
        // idle tick.
        let final_offset = self.enforce_scrollback_limit(after_resize);

        self.settle_saved_cursor(saved_pin);

        // Resize whichever screen is parked, so every store matches the
        // buffer's dimensions and a later switch installs a screen of the
        // current size. Without this, leaving a full-screen TUI (e.g. nvim)
        // after a pane resize would restore a screen at the old dimensions,
        // causing immediate rendering artifacts.
        if let Some(parked) = parked_primary {
            self.resize_parked_primary(
                parked,
                (old_width, old_height),
                (new_width, new_height),
                margins,
            );
        }
        if let Some(parked) = parked_alternate {
            // The alternate screen never reflows and its marks are dropped
            // whenever it is left, so there is no remap and nothing to prune.
            self.parked_alternate = Some(Self::resize_parked_alternate(
                parked,
                (old_width, old_height),
                (new_width, new_height),
                self.scrollback_limit,
                margins,
                &mut self.clusters,
            ));
        }
        // Every history there is has been wrapped: the active one, or the
        // parked primary's.
        self.history_width = HistoryWidth::Current;

        self.debug_assert_invariants();
        // A resize reflows or clips both screens and can evict rows, and the
        // parked screens are resized with it.
        #[cfg(debug_assertions)]
        self.debug_assert_full_scan();

        final_offset
    }

    /// Resize the parked primary screen from `old_size` to `new_size`, and
    /// translate every row number the buffer holds for it. With the sizes
    /// equal, this wraps a history a column switch left at another width.
    pub(in crate::buffer) fn resize_parked_primary(
        &mut self,
        parked: ParkedScreen,
        old_size: (usize, usize),
        new_size: (usize, usize),
        margins: LeftRightMargins,
    ) {
        let (parked, remap) = Self::resize_saved_primary(
            parked,
            old_size,
            new_size,
            self.scrollback_limit,
            margins,
            LentToPrimary {
                history: self.history_width,
                clusters: &mut self.clusters,
            },
        );
        // The primary marks held in `self` belong to the store that was
        // just reflowed / trimmed; translate them with it (primary marks
        // were otherwise left pointing at pre-resize rows).
        let primary_base = parked.rows.base();
        self.parked_primary = Some(parked);
        // The remap carries the blank rows the parked store dropped from
        // its end as well as any reflow, and applies to the marks held
        // here: a mark on a dropped row goes, a block that started on one
        // goes, and a finished block's end is clamped to the last row
        // that survived, as on the live screen. It also tells every other
        // consumer those rows are gone.
        if let Some(remap) = remap {
            self.record_reflow_remap(remap);
        }
        self.prune_marks_below(primary_base);
    }

    /// Resize the parked alternate screen to `new_width`, keeping the height.
    pub(in crate::buffer) fn resize_parked_alternate_to(&mut self, new_width: usize) {
        let size = (self.width, self.height);
        let margins = self.shared_left_right_margins();
        if let Some(parked) = self.parked_alternate.take() {
            self.parked_alternate = Some(Self::resize_parked_alternate(
                parked,
                size,
                (new_width, self.height),
                self.scrollback_limit,
                margins,
                &mut self.clusters,
            ));
        }
    }

    /// Keep the tab stops across a width change: new columns get the default
    /// stops (every eighth column) and columns that went are forgotten.
    pub(in crate::buffer) fn resize_tab_stops(&mut self, new_width: usize) {
        let old_width = self.tab_stops.len();
        if new_width > old_width {
            self.tab_stops.resize(new_width, false);
            // Only in the newly added range; default stops are at 8, 16, 24,
            // ... (matching `default_tab_stops`).
            for col in (8..new_width).step_by(8).filter(|&c| c >= old_width) {
                self.tab_stops[col] = true;
            }
        } else if new_width < old_width {
            self.tab_stops.truncate(new_width);
        }
    }

    /// Set every row's logical width to `new_width`, clipping any stored cell
    /// at or beyond it, and invalidate the row caches.
    ///
    /// Alternate buffers never reflow, so a width change only clips: on the
    /// alternate screen a shrink leaves stale cells beyond the new width in
    /// `row.cells`. `flatten_row` iterates `row.cells` directly, so those would
    /// leak into the snapshot as a strip of old content at the right edge, and
    /// (for a full-screen TUI such as nvim) the row-level cache entries still
    /// hold data flattened at the old width. `Row::truncate_cells_to_width` is a
    /// no-op when `cells.len() <= new_width`, so this is safe on a grow too.
    ///
    /// A sixel or iTerm2 placement that starts at or past the new width has
    /// nothing left to show and is deleted with its image; one that only
    /// reaches past it stays and is clipped when drawn.
    fn clip_rows_to_width(&mut self, new_width: usize) {
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            row.set_max_width(new_width);
            row.truncate_cells_to_width(new_width);
            // The alternate screen does not reflow, so a wrap recorded at a
            // column it no longer has is one whose text is cut off: the record
            // would name a column that is gone, and working one out from the
            // margins would give a mark to whatever text is left there.
            if row.wrap_column().is_some_and(|col| col >= new_width) {
                row.set_wrap_record(WrapRecord::NoCell);
            }
            row.dirty = true;
            *entry = None;
        }
        self.delete_placements_clipped_away(new_width, &NarrowedRows::Every);
    }

    /// Resize the parked primary screen to new dimensions.
    ///
    /// Builds a temporary primary `Buffer`, applies `set_size`, and extracts
    /// the updated state back into a [`ParkedScreen`].  This reuses all
    /// the existing resize logic (reflow, height adjust, cursor clamping,
    /// scrollback limit enforcement) instead of duplicating it.
    ///
    /// Also returns the [`ReflowRemap`] of the reflow, if one happened, so the
    /// caller can translate the primary-screen row references it holds
    /// (prompt marks, command blocks, kitty placements) the same way.
    fn resize_saved_primary(
        parked: ParkedScreen,
        old_size: (usize, usize),
        new_size: (usize, usize),
        scrollback_limit: usize,
        margins: LeftRightMargins,
        lent: LentToPrimary<'_>,
    ) -> (ParkedScreen, Option<ReflowRemap>) {
        let LentToPrimary { history, clusters } = lent;
        Self::resize_parked_screen(
            parked,
            ParkedKind {
                kind: BufferType::Primary,
                history,
            },
            old_size,
            new_size,
            scrollback_limit,
            margins,
            clusters,
        )
    }

    /// Resize the parked alternate screen to new dimensions.
    ///
    /// The same mechanism as [`Self::resize_saved_primary`], with the
    /// temporary `Buffer` of kind `Alternate`, so `set_size` takes its
    /// no-reflow branch (clip to the new width, reconcile the row count with
    /// the new height).
    fn resize_parked_alternate(
        parked: ParkedScreen,
        old_size: (usize, usize),
        new_size: (usize, usize),
        scrollback_limit: usize,
        margins: LeftRightMargins,
        clusters: &mut ClusterTable,
    ) -> ParkedScreen {
        Self::resize_parked_screen(
            parked,
            ParkedKind {
                kind: BufferType::Alternate,
                history: HistoryWidth::Current,
            },
            old_size,
            new_size,
            scrollback_limit,
            margins,
            clusters,
        )
        .0
    }

    /// Shared body of [`Self::resize_saved_primary`] and
    /// [`Self::resize_parked_alternate`]: run `set_size` on a throwaway
    /// `Buffer` of the given `kind` that holds the parked screen's state.
    ///
    /// The temporary buffer's cursor is the screen's `reflow_anchor`, which is
    /// what a reflow or height shrink anchors on. The left/right margins are
    /// the real buffer's pre-resize ones (`margins`), so the saved cursor
    /// settles against the same wrap edge; the temporary buffer's margins are
    /// discarded afterwards (they are shared and live on the real buffer).
    ///
    /// `clusters` is the real buffer's cluster table. It is moved into the
    /// temporary buffer for the resize and moved back before this returns, so
    /// nothing is copied and an id interned meanwhile stays valid (no sweep
    /// runs during a resize).
    fn resize_parked_screen(
        parked: ParkedScreen,
        parked_kind: ParkedKind,
        (old_width, old_height): (usize, usize),
        (new_width, new_height): (usize, usize),
        scrollback_limit: usize,
        margins: LeftRightMargins,
        clusters: &mut ClusterTable,
    ) -> (ParkedScreen, Option<ReflowRemap>) {
        let ParkedKind {
            kind,
            history: history_width,
        } = parked_kind;
        let mut tmp = Self {
            rows: parked.rows,
            // A throwaway temporary `Buffer` reconstructed fresh from the
            // `ParkedScreen` on every call (it has no `merge_cache` field of
            // its own to restore), so there is no stale merge to invalidate:
            // it starts `None` like any other freshly constructed `Buffer`.
            merge_cache: None,
            // Nothing ever flattens this throwaway buffer, so no epoch stamp
            // is ever issued from it and it cannot collide with the real
            // buffer's counter. (`Buffer::row_epoch_counter`'s never-reset
            // rule is about the *live* buffer; this one has no history to
            // preserve.)
            row_epoch_counter: 0,
            width: old_width,
            height: old_height,
            cursor: parked.reflow_anchor,
            // The anchor only places the reflow; it carries no wrap of its
            // own, so it stands for the cell it is on.
            wrap_state: WrapState::Settled,
            current_tag: FormatTag::default(),
            // The caller's configured limit, not the compiled-in default: this
            // buffer's `enforce_scrollback_limit` evicts whatever exceeds it,
            // so a lower default here would silently discard primary
            // scrollback on a resize while the alternate screen is up.
            scrollback_limit,
            url_detection: UrlDetection::Enabled,
            // Throwaway, like the epoch counter below: nothing reads it.
            word_characters: Arc::new(WordCharacters::default()),
            kind,
            parked_primary: None,
            parked_alternate: None,
            next_alt_base: RowNumber::ALTERNATE_BASE,
            // Throwaway, like the epoch counter above: nothing reads it.
            history_epoch: HistoryEpoch::default(),
            history_width,
            pending_reflow_remap: None,
            saved_cursor: parked.saved_cursor,
            lnm_enabled: Lnm::LineFeed,
            wrap_enabled: Decawm::AutoWrap,
            preserve_scrollback_anchor: false,
            scroll_region_top: 0,
            scroll_region_bottom: old_height.saturating_sub(1),
            scroll_region_left: margins.left,
            scroll_region_right: margins.right,
            declrmm_enabled: margins.declrmm,
            tab_stops: Self::default_tab_stops(old_width),
            decom_enabled: Decom::NormalCursor,
            image_store: parked.image_store,
            placements: parked.placements,
            prompt_rows: Vec::new(),
            command_blocks: CommandBlockLog::new(),
            // Carried through so a resize while the other screen is
            // up (which reflows/enforces-scrollback-limit against this
            // throwaway `Buffer`, not `self`) keeps any compressed primary
            // scrollback blocks correctly in lockstep.
            blocks: parked.blocks,
            next_block_id: parked.next_block_id,
            decompress_scratch: Vec::new(),
            // The buffer's own table, lent for the resize and handed back
            // below. The blank-row drop reads placeholder cells to find the
            // rows a child of a virtual placement covers, and a placeholder
            // whose text is too long to store inline is only an id into this
            // table; an empty one would hide that row and let the drop remove
            // it.
            clusters: std::mem::take(clusters),
            // No sweep runs on this throwaway buffer.
            cluster_marks: None,
        };

        // A parked screen has no scroll offset: the view is not tied to it.
        tmp.set_size(new_width, new_height, 0);
        let remap = tmp.pending_reflow_remap.take();
        *clusters = tmp.clusters;

        let resized = ParkedScreen {
            rows: tmp.rows,
            reflow_anchor: tmp.cursor,
            saved_cursor: tmp.saved_cursor,
            image_store: tmp.image_store,
            placements: tmp.placements,
            blocks: tmp.blocks,
            next_block_id: tmp.next_block_id,
        };
        (resized, remap)
    }

    /// Re-wrap all rows to `new_width` columns without losing any text.
    ///
    /// ## Algorithm
    ///
    /// 1. **Group into logical lines.** Rows are joined by a `RowJoin` flag:
    ///    `NewLogicalLine` starts a new logical line and `ContinueLogicalLine`
    ///    means this row is a soft-wrapped continuation of the previous one.
    ///    We split `self.rows` into groups where each group represents one
    ///    original logical line (a paragraph, in word-processor terms).
    ///
    /// 2. **Flatten each logical line.** The cells from every physical row in
    ///    the group are concatenated into a single `Vec<Cell>`, discarding the
    ///    old row boundaries.
    ///
    /// 3. **Re-wrap at the new width.** Wide glyphs (display width > 1) are
    ///    kept whole — if a glyph does not fit at the current column it is
    ///    moved to the next row rather than split.  Each flushed row records
    ///    whether it is the first physical row of its logical line
    ///    (`RowJoin::NewLogicalLine`) or a continuation (`ContinueLogicalLine`),
    ///    and inherits the original `RowOrigin` of its logical line.
    ///
    /// 4. **Install the new rows.** `self.rows` is replaced with the reflow
    ///    result, `self.width` is updated, and the row cache is reset to
    ///    all-`None` (every row is dirty after reflow). The new rows get
    ///    *fresh* logical row numbers (past the last pre-reflow number), and
    ///    a [`ReflowRemap`] translating every old number is applied to the
    ///    prompt marks and command blocks and kept for
    ///    [`Buffer::take_reflow_remap`].
    ///
    /// The saved cursor (DECSC) follows its cell through the reflow.
    ///
    /// The operation is O(total cells) — linear in the amount of text.
    pub fn reflow_to_width(&mut self, new_width: usize) {
        if new_width == self.width && self.history_width == HistoryWidth::Current {
            return;
        }
        let mut saved_pin = self.pin_saved_cursor();
        self.reflow_rows(new_width, &mut saved_pin, 0);
        self.settle_saved_cursor(saved_pin);
    }

    /// The reflow itself, carrying `saved_pin` (the pinned saved cursor, see
    /// [`SavedCursorPin`]) through the row renumbering. The caller settles it
    /// once the dimensions are final.
    ///
    /// Only the rows from index `from` on are re-wrapped. With `from` above 0
    /// (a screen returning from being parked) the rows above keep their
    /// content and numbers, none is read, and the first row wrapped keeps its
    /// join with the one above it.
    // Inherently large: the reflow algorithm walks every logical line,
    // splits/joins rows at the new width, and preserves all cell content and
    // tags. The size reflects algorithmic complexity, not lack of structure.
    #[allow(clippy::too_many_lines)]
    pub(in crate::buffer) fn reflow_rows(
        &mut self,
        new_width: usize,
        saved_pin: &mut Option<SavedCursorPin>,
        from: usize,
    ) {
        if new_width == 0 || from >= self.rows.len() {
            // Nothing to do
            return;
        }

        // Restore every deep-cold compressed row across the
        // WHOLE buffer back to real (`Compact`) content before the
        // reflow algorithm below reads any cell. This is deliberately the
        // slow-but-correct decompress-everything path — the existing
        // synchronous reflow must keep working correctly with compressed
        // scrollback present; only decompressing the bands reflow actually
        // needs is a deferred windowed-reflow design, not done here.
        self.ensure_decompressed(from..self.rows.len());

        let old_cursor_y = self.cursor.pos.y.checked_sub(from);
        // A cursor holding a pending wrap goes to the column after the last
        // cell it wrote, wherever the reflow puts that.
        let old_cursor_x = self.next_write_column();
        let old_base = self.rows.number_of(from);

        // Take ownership of the old rows
        let old_rows = if from == 0 {
            self.rows.take_rows()
        } else {
            let mut taken = Vec::with_capacity(self.rows.len() - from);
            while self.rows.len() > from {
                let Some(row) = self.rows.pop() else { break };
                taken.push(row);
            }
            taken.reverse();
            taken
        };
        let old_rows_len = old_rows.len();
        // The first row wrapped may continue the history row above `from`.
        let first_join = old_rows
            .first()
            .filter(|_| from > 0)
            .map_or(RowJoin::NewLogicalLine, |row| row.join);

        // Note: reflow takes each row's cells exactly once, by value, via
        // `Row::into_cells` below, which decompacts a compact row on that
        // single move, so no up-front `ensure_live` pass is needed. Every
        // row is now guaranteed to be `Live` or `Compact` (never
        // evicted) thanks to the `ensure_decompressed` call above.

        // 1) Group rows into logical lines based on RowJoin.
        //    While grouping, identify which logical line contains the cursor
        //    and compute the cursor's flat cell offset within that line.
        //
        //    We also record, for EVERY old row, the logical line it belongs to
        //    and the flat cell offset of its first cell within that line
        //    (`old_row_meta`).  After re-wrapping we use this to translate the
        //    buffer-absolute row indices stored on `command_blocks` and
        //    `prompt_rows` to their post-reflow positions — those indices are
        //    absolute and would otherwise dangle once reflow changes the row
        //    count.
        let mut logical_lines: Vec<Vec<Row>> = Vec::new();
        let mut current_line: Vec<Row> = Vec::new();

        let mut cursor_logical_line: Option<usize> = None;
        let mut cursor_flat_offset: usize = 0;

        // Per old row: its logical line, the flat offset of its first cell
        // within that line, and its stored cell count.
        let mut old_row_meta: Vec<OldRowMeta> = Vec::with_capacity(old_rows_len);

        // Running flat-cell offset of the current logical line, maintained
        // incrementally instead of re-summed from scratch on every row (that
        // re-summing was O(n^2) `.characters()` calls for a long run of
        // soft-wrap-only rows). Reset to 0 whenever a new logical line
        // starts, before that line's first row records its (zero) offset.
        let mut current_line_flat_len: usize = 0;

        for (old_row_idx, row) in old_rows.into_iter().enumerate() {
            if row.join == RowJoin::NewLogicalLine && !current_line.is_empty() {
                logical_lines.push(std::mem::take(&mut current_line));
                current_line_flat_len = 0;
            }

            // Flat offset of this row's first cell within its logical line =
            // the running total of cells already accumulated in `current_line`.
            let row_start_flat_offset = current_line_flat_len;
            let row_cell_count = row.stored_cell_count();
            old_row_meta.push(OldRowMeta {
                line: logical_lines.len(),
                flat_start: row_start_flat_offset,
                cells: row_cell_count,
            });

            if Some(old_row_idx) == old_cursor_y {
                cursor_logical_line = Some(logical_lines.len());
                // Flat offset = cells from preceding rows in this logical line + cursor X.
                cursor_flat_offset = row_start_flat_offset + old_cursor_x;
            }

            current_line_flat_len += row_cell_count;
            current_line.push(row);
        }
        if !current_line.is_empty() {
            logical_lines.push(current_line);
        }

        // 2) For each logical line, flatten its cells and re-wrap
        let mut new_rows: Vec<Row> = Vec::new();
        let mut new_cursor_y: Option<usize> = None;
        let mut new_cursor_x: Option<usize> = None;

        // Per logical line: the index in `new_rows` at which that line's
        // re-wrapped rows begin.  Used together with `old_row_meta` to remap
        // command-block / prompt / placement row numbers after reflow.
        let mut line_new_starts: Vec<usize> = Vec::with_capacity(old_row_meta.len());

        // The cells of blocks, over every line that holds a block, with where
        // each was before the reflow.
        let mut placed_block_cells_found: Vec<PlacedBlockCell> = Vec::new();
        // The row number the next logical line's first old row had.
        let mut old_row_cursor: usize = 0;
        let mut any_block_line = false;

        for (line_idx, line) in logical_lines.into_iter().enumerate() {
            // Determine origin for the first row of this logical line.
            let first_origin = line.first().map_or(RowOrigin::HardBreak, |r| r.origin);
            let is_cursor_line = cursor_logical_line == Some(line_idx);
            let line_old_first_row = old_row_cursor;
            old_row_cursor += line.len();

            // Record where this logical line's new rows start (for cursor and
            // block/prompt row mapping).
            let line_start_idx = new_rows.len();
            line_new_starts.push(line_start_idx);

            // Flatten all rows in this logical line into a single Vec<Cell>.
            // The old rows are discarded here, so their cells are moved, not
            // cloned; a single-row line hands over its vector.
            // What the line's old rows hold, taken from their marks so that the
            // re-wrapped rows of a line without blocks are not scanned for
            // them cell by cell.
            let line_blocks = line
                .iter()
                .map(Row::blocks)
                .max()
                .unwrap_or(RowBlocks::Absent);
            let new_row = |origin: RowOrigin, join: RowJoin, cells: Vec<crate::cell::Cell>| {
                if line_blocks == RowBlocks::Absent {
                    Row::from_cells_marked(new_width, origin, join, cells, RowBlocks::Absent)
                } else {
                    Row::from_cells(new_width, origin, join, cells)
                }
            };
            // The offsets in the line's cells at which an old row's wrap has
            // to be carried to a new row that wraps there, each list ascending:
            // the old row had nothing to attach to, or it ends in the blank its
            // own wrap left unused.
            let mut no_cell_at: Vec<usize> = Vec::new();
            let mut left_blank_at: Vec<usize> = Vec::new();
            let mut old_row_end = 0;
            for row in &line {
                old_row_end += row.stored_cell_count();
                match row.wrap_record() {
                    WrapRecord::NoCell => no_cell_at.push(old_row_end),
                    WrapRecord::Unused(col)
                        if row.stored_cell_count() == col + 1 && is_blank_at(row.cells(), col) =>
                    {
                        left_blank_at.push(old_row_end);
                    }
                    WrapRecord::Unused(_) | WrapRecord::Column(_) | WrapRecord::Unrecorded => {}
                }
            }
            // The line wrapped at the new width, after `wrapped_cells` cells,
            // the last row holding `col` columns. Short of the width, what
            // came next was too wide for the columns left.
            let record_wrap = |row: &mut Row, wrapped_cells: usize, col: usize| {
                let last = new_width.saturating_sub(1);
                row.set_wrap_record(if no_cell_at.binary_search(&wrapped_cells).is_ok() {
                    WrapRecord::NoCell
                } else if col < new_width || left_blank_at.binary_search(&wrapped_cells).is_ok() {
                    WrapRecord::Unused(last)
                } else {
                    WrapRecord::Column(last)
                });
            };
            let line_join = if line_idx == 0 {
                first_join
            } else {
                RowJoin::NewLogicalLine
            };
            let mut old_rows_of_line = line.into_iter();
            let mut flat_cells: Vec<crate::cell::Cell> = old_rows_of_line
                .next()
                .map(Row::into_cells)
                .unwrap_or_default();
            // Where each old row began in the line's cells, kept only for a line
            // that holds blocks: a block must stay in the columns it had.
            let mut old_row_starts: Vec<usize> = Vec::new();
            if line_blocks == RowBlocks::Absent {
                for row in old_rows_of_line {
                    flat_cells.extend(row.into_cells());
                }
            } else {
                for row in old_rows_of_line {
                    old_row_starts.push(flat_cells.len());
                    flat_cells.extend(row.into_cells());
                }
            }

            if flat_cells.is_empty() {
                // Empty logical line → keep a single empty row
                new_rows.push(Row::new_with_origin(new_width, first_origin, line_join));
                if is_cursor_line {
                    new_cursor_y = Some(new_rows.len() - 1);
                    new_cursor_x = Some(old_cursor_x.min(new_width.saturating_sub(1)));
                }
                continue;
            }

            let mut col = 0;
            let mut cur_cells: Vec<crate::cell::Cell> = Vec::new();
            let mut is_first_row_for_line = true;
            let mut wrapped_cells = 0;

            // Consume the flattened line by value so every cell is moved
            // into its new row rather than cloned.
            let mut flat_iter = flat_cells.into_iter().peekable();
            while let Some(cell) = flat_iter.next() {
                if cell.is_head() {
                    let w = cell.columns();

                    // If this glyph doesn't fit on the current row (and we already have content),
                    // flush the current row and start a new one.
                    if col + w > new_width && col > 0 {
                        let origin = if is_first_row_for_line {
                            first_origin
                        } else {
                            RowOrigin::SoftWrap
                        };
                        let join = if is_first_row_for_line {
                            line_join
                        } else {
                            RowJoin::ContinueLogicalLine
                        };

                        wrapped_cells += cur_cells.len();
                        new_rows.push(new_row(origin, join, std::mem::take(&mut cur_cells)));
                        if let Some(wrapped) = new_rows.last_mut() {
                            record_wrap(wrapped, wrapped_cells, col);
                        }

                        col = 0;
                        is_first_row_for_line = false;
                    }

                    // Now place this glyph (head + continuations) onto the row.
                    cur_cells.push(cell);

                    let mut consumed = 1;
                    while consumed < w {
                        let Some(continuation) =
                            flat_iter.next_if(crate::cell::Cell::is_continuation)
                        else {
                            break;
                        };
                        cur_cells.push(continuation);
                        consumed += 1;
                    }

                    col += w.min(new_width);
                } else {
                    // Stray continuation (should be rare): treat as width 1 column.
                    if col + 1 > new_width && col > 0 {
                        let origin = if is_first_row_for_line {
                            first_origin
                        } else {
                            RowOrigin::SoftWrap
                        };
                        let join = if is_first_row_for_line {
                            line_join
                        } else {
                            RowJoin::ContinueLogicalLine
                        };

                        wrapped_cells += cur_cells.len();
                        new_rows.push(new_row(origin, join, std::mem::take(&mut cur_cells)));
                        if let Some(wrapped) = new_rows.last_mut() {
                            record_wrap(wrapped, wrapped_cells, col);
                        }

                        col = 0;
                        is_first_row_for_line = false;
                    }

                    cur_cells.push(cell);
                    col += 1;
                }
            }

            // Flush any remaining cells as the final row of this logical line.
            if !cur_cells.is_empty() {
                let origin = if is_first_row_for_line {
                    first_origin
                } else {
                    RowOrigin::SoftWrap
                };
                let join = if is_first_row_for_line {
                    line_join
                } else {
                    RowJoin::ContinueLogicalLine
                };

                new_rows.push(new_row(origin, join, cur_cells));
            }

            if line_blocks != RowBlocks::Absent {
                any_block_line = true;
                placed_block_cells(
                    &new_rows[line_start_idx..],
                    line_start_idx,
                    line_old_first_row,
                    &old_row_starts,
                    &mut placed_block_cells_found,
                );
            }

            // If this logical line contains the cursor, map the old cursor
            // position to the correct new row and column.
            if is_cursor_line {
                let mut flat_col: usize = 0;
                let mut found = false;
                for (i, new_row) in new_rows[line_start_idx..].iter().enumerate() {
                    let row_cells = new_row.characters().len();
                    if flat_col + row_cells > cursor_flat_offset {
                        new_cursor_y = Some(line_start_idx + i);
                        new_cursor_x = Some(cursor_flat_offset - flat_col);
                        found = true;
                        break;
                    }
                    flat_col += row_cells;
                }
                if !found {
                    // Cursor is past the end of content (in blank space).
                    // Place it on the last row of this logical line.
                    let last_row_idx = new_rows.len() - 1;
                    let last_row_len = new_rows[last_row_idx].characters().len();
                    new_cursor_y = Some(last_row_idx);
                    new_cursor_x = Some(cursor_flat_offset.saturating_sub(flat_col) + last_row_len);
                }
            }
        }

        // 3) Install the new rows and update width
        //
        // All rows are freshly constructed (dirty=true by construction), so
        // the entire cache is invalid; `replace_all` resets the cache to match
        // the new row count.
        //
        // Every new row is freshly built `Live` content (never compressed);
        // the `ensure_decompressed` call at the top of this function already
        // decompressed everything the old `self.rows` referenced, so
        // `self.blocks` is empty here — `replace_all` likewise resets the
        // block map to match the new row count.
        //
        // `replace_all` numbers the new rows from the old `next_number()`, so
        // every pre-reflow row number is below the new base until the remap
        // below translates it.
        // A block survives only whole, in the columns it had, on consecutive rows
        // and small enough for the screen; any other is blanked, in history too.
        if any_block_line {
            erase_unsound_blocks(
                &mut new_rows,
                &placed_block_cells_found,
                ScreenLimit {
                    width: new_width,
                    height: self.height,
                },
            );
        }
        let new_row_cells: Vec<usize> = new_rows.iter().map(|r| r.characters().len()).collect();
        // A screen whose rows come out as they went in has moved nothing, and
        // recording it would only grow the log of a program switching back
        // and forth.
        let moved = from == 0
            || new_row_cells.len() != old_row_meta.len()
            || old_row_meta
                .iter()
                .zip(&new_row_cells)
                .any(|(old, new)| old.cells != *new);
        if from == 0 {
            self.rows.replace_all(new_rows);
        } else {
            for row in new_rows {
                self.rows.push(row);
            }
        }
        // The row cache was just replaced wholesale with
        // fresh entries for an entirely re-wrapped row layout — a stale
        // `merge_cache` (which could coincidentally still have a matching
        // `fp` if the window's row count happens to land on the same
        // bounds post-reflow) must not be reused against it.
        self.merge_cache = None;
        self.width = new_width;
        // 4) Remap cursor position based on reflow tracking.
        if let (Some(cy), Some(cx)) = (new_cursor_y, new_cursor_x) {
            self.cursor.pos.y = (from + cy).min(self.rows.len().saturating_sub(1));
            self.cursor.pos.x = cx.min(self.width.saturating_sub(1));
        } else if self.cursor.pos.y >= self.rows.len() {
            if self.rows.is_empty() {
                self.cursor.pos.y = 0;
            } else {
                self.cursor.pos.y = self.rows.len() - 1;
            }
            self.cursor.pos.x = 0;
        } else if self.cursor.pos.x >= self.width {
            self.cursor.pos.x = self.width.saturating_sub(1);
        }
        // The cursor is on the column after the last cell it wrote, settled.
        self.settle_wrap();

        // 5) Translate every stored row number. Reflow changed the row boundaries, so command blocks and
        //    prompt rows would otherwise point at the wrong rows (or, now that
        //    rows are renumbered, at nothing), corrupting the command-block
        //    gutter and fold layout.
        let remap = if from == 0 {
            ReflowRemap::single(
                old_base,
                self.rows.base(),
                old_row_meta,
                line_new_starts,
                new_row_cells,
            )
        } else {
            ReflowRemap::suffix(old_base, old_row_meta, line_new_starts, new_row_cells)
        };
        if let Some(pin) = saved_pin.as_mut()
            && let SavedCursorPin::Cell { row, x } = *pin
        {
            *pin = remap
                .map_cell(row, x)
                .map_or(SavedCursorPin::Lost, |(row, x)| SavedCursorPin::Cell {
                    row,
                    x,
                });
        }
        if moved {
            if from == 0 {
                self.record_reflow_remap(remap);
            } else {
                // Rows above `from` keep their numbers, so what names only
                // them needs no change: this runs on a screen's return, whose
                // cost must not grow with the history. A command block opened
                // before the first one that names a later row is not visited.
                self.record_splice(remap, old_base);
            }
        }
    }

    /// Apply a [`ReflowRemap`] to every row number the buffer holds
    /// (prompt marks, command blocks, placement origins) and remember it for
    /// [`Self::take_reflow_remap`].
    ///
    /// Marks that no longer map onto a real row (already evicted, or past the
    /// end of the pre-reflow rows) are dropped, as fully-scrolled-out blocks
    /// are by eviction pruning. Block ordering and the `command_blocks` deque
    /// cap are preserved (this only rewrites row fields and may drop whole
    /// entries; it never reorders). Only marks in the namespace the remap
    /// renumbers are affected.
    pub(in crate::buffer) fn record_reflow_remap(&mut self, remap: ReflowRemap) {
        self.prompt_rows.retain_mut(|r| {
            remap.map_start(*r).is_some_and(|new_r| {
                *r = new_r;
                true
            })
        });

        self.command_blocks.retain_mut(|b| {
            // The prompt-start row anchors the block; if it cannot be mapped,
            // the block has no valid home and is dropped.
            let Some(new_prompt) = remap.map_start(b.prompt_start_row) else {
                return false;
            };
            b.prompt_start_row = new_prompt;
            // Optional later fields are remapped where present; if a field no
            // longer maps it is cleared rather than left dangling. A "start"
            // field anchors to the FIRST cell of its old row; `end_row` marks
            // the LAST row of an inclusive region, so it anchors to the LAST
            // cell of its old row (otherwise a row that re-wraps into several
            // narrower rows would shrink the region to its first piece). A
            // boundary on a row dropped from the bottom moves to the last
            // surviving row, as it does on the live screen, rather than being
            // cleared.
            b.command_start_row = b.command_start_row.and_then(|r| remap.map_start_clamped(r));
            b.output_start_row = b.output_start_row.and_then(|r| remap.map_start_clamped(r));
            b.end_row = b.end_row.and_then(|r| remap.map_end(r));
            true
        });

        self.remap_placements(&remap);

        self.chain_pending_remap(remap);
    }

    /// Record a splice -- `removed` rows taken out of the primary rows at row
    /// number `at` and `inserted` put in their place, with `old_end` the next
    /// row number before the splice -- exactly as
    /// `record_reflow_remap(ReflowRemap::splice(..))` would, but touching only
    /// what the splice can reach.
    ///
    /// A splice leaves every row number below `at` alone, and this runs on
    /// every line feed at the bottom of a region that adjoins the scrollback,
    /// so its cost must not grow with the history:
    ///
    /// - Prompt marks are kept ascending ([`Self::mark_prompt_row`]), so the
    ///   ones from `at` on are a suffix found by binary search.
    /// - Command blocks keep a running maximum of the rows they name
    ///   ([`CommandBlockLog::remap_rows_from`]), which finds the first block
    ///   that can reach `at` the same way.
    /// - Placements are read without allocating, and are only remapped when
    ///   one can be affected.
    ///
    /// Placements here follow their first shown row through the splice. A
    /// splice that only takes rows out or only puts rows in uses
    /// [`Self::record_screen_splice_remap`] instead.
    pub(in crate::buffer) fn record_splice_remap(
        &mut self,
        at: RowNumber,
        removed: usize,
        inserted: usize,
        old_end: RowNumber,
    ) {
        self.record_splice(ReflowRemap::splice(at, removed, inserted, old_end), at);
    }

    /// Apply a remap that leaves every row below `at` alone, as
    /// [`Self::record_splice_remap`] describes.
    fn record_splice(&mut self, remap: ReflowRemap, at: RowNumber) {
        self.remap_marks_and_blocks_for_splice(&remap, at);

        if !self.splice_leaves_placements(at) {
            self.remap_placements(&remap);
        }

        self.chain_pending_remap(remap);
    }

    /// Record a splice that only takes rows out (`inserted` is 0) or only puts
    /// rows in (`removed` is 0): [`Self::record_splice_remap`] for the marks,
    /// blocks and the remap handed to the GUI, with the placements following
    /// the screen instead
    /// ([`Self::remap_placements_by_screen`]). `old_window_start` is the
    /// number of the window's first row before the splice.
    pub(in crate::buffer) fn record_screen_splice_remap(
        &mut self,
        at: RowNumber,
        removed: usize,
        inserted: usize,
        old_end: RowNumber,
        old_window_start: RowNumber,
    ) {
        let remap = ReflowRemap::splice(at, removed, inserted, old_end);
        self.remap_marks_and_blocks_for_splice(&remap, at);
        self.remap_placements_by_screen(at, removed, inserted, old_end, old_window_start);
        self.chain_pending_remap(remap);
    }

    /// Translate the prompt marks and command blocks that a splice at `at`
    /// can reach through `remap`, leaving every one below `at` alone.
    fn remap_marks_and_blocks_for_splice(&mut self, remap: &ReflowRemap, at: RowNumber) {
        // A mark below `at` maps to itself, so only the suffix is visited.
        // The survivors are compacted in place; they stay ascending because
        // the map is monotone.
        let first = self.prompt_rows.partition_point(|&row| row < at);
        let mut write = first;
        for read in first..self.prompt_rows.len() {
            if let Some(mapped) = remap.map_start(self.prompt_rows[read]) {
                self.prompt_rows[write] = mapped;
                write += 1;
            }
        }
        self.prompt_rows.truncate(write);

        self.command_blocks.remap_rows_from(at, |block| {
            let Some(new_prompt) = remap.map_start(block.prompt_start_row) else {
                return BlockRemap::Drop;
            };
            block.prompt_start_row = new_prompt;
            block.command_start_row = block
                .command_start_row
                .and_then(|row| remap.map_start_clamped(row));
            block.output_start_row = block
                .output_start_row
                .and_then(|row| remap.map_start_clamped(row));
            block.end_row = block.end_row.and_then(|row| remap.map_end(row));
            BlockRemap::Keep
        });
    }

    /// Remember `remap` for [`Self::take_reflow_remap`], after any already
    /// pending: each stage translates the output of the one before.
    fn chain_pending_remap(&mut self, remap: ReflowRemap) {
        match self.pending_reflow_remap.as_mut() {
            Some(pending) => pending.chain(remap),
            None => self.pending_reflow_remap = Some(remap),
        }
    }

    /// Take the translation produced by every reflow, every drop of blank
    /// rows from the bottom of the primary screen, and every splice (rows
    /// removed from or inserted into the middle of the primary rows, by a
    /// scroll that saves its top lines into the scrollback or by an unscroll)
    /// since the last call, or `None` if there was none.
    ///
    /// The buffer applies the remap to the row numbers it owns itself (prompt
    /// marks, command blocks, placements). A consumer that keeps row numbers
    /// elsewhere -- the emulator's reflow log, and through it the GUI's
    /// anchors -- calls this once per batch of input, after the batch has been
    /// applied (not per operation: a batch of line feeds in such a region
    /// chains into one remap), and translates its own numbers with
    /// [`ReflowRemap::map_start`] or [`ReflowRemap::follow_cell`]. A number the
    /// remap cannot translate names a row that is gone: evicted, removed by a
    /// splice, or dropped from the bottom, whose number the next row written
    /// takes.
    pub const fn take_reflow_remap(&mut self) -> Option<ReflowRemap> {
        self.pending_reflow_remap.take()
    }

    /// Adjust the buffer rows for a new height and return the adjusted `scroll_offset`.
    pub(in crate::buffer) fn resize_height(
        &mut self,
        new_height: usize,
        scroll_offset: usize,
    ) -> usize {
        let old_height = self.height;

        if new_height > old_height {
            if self.kind == BufferType::Alternate {
                // Alternate buffer has no scrollback and a strict
                // `rows.len() == height` invariant.  Grow by appending exactly
                // enough blank rows at the bottom to reach the new height; the
                // live region is top-anchored, so this is correct.
                let grow = new_height.saturating_sub(self.rows.len());
                for _ in 0..grow {
                    self.rows.push(Row::new(self.width));
                }
            } else {
                // Primary buffer: the visible window is anchored to the BOTTOM
                // of the buffer (`visible_window_start` = rows.len() - height).
                // A taller window is filled by RE-EXPOSING existing
                // scrollback ABOVE the live bottom, and nothing is appended
                // BELOW it. Appending blank rows at the bottom instead let a
                // sequence of grow/shrink cycles — exactly what an interactive
                // tiling-WM resize or repeated font-size changes produce —
                // accumulate an unreclaimable tail of blank rows below the
                // live cursor, which a later shrink then showed instead of the
                // prompt and output stranded above it.
                //
                // A grow needs no room unless the first row of the cursor's
                // line is still above the taller window, so it drops no rows in
                // the common case: the blank rows below the cursor stay, and
                // the screen fills back up through the normal `handle_lf`
                // row-push path. A line still not in view drops the blank
                // rows below the cursor that bring it back (see
                // `drop_blank_rows_the_cursor_needs`), and so does a later
                // shrink that needs room, so a blank tail cannot strand the
                // content above it.
            }
            // Invalidate the row-level cache for the rows now in the (taller)
            // visible window.  The visible window is bottom-anchored
            // (`visible_window_start(0) == rows.len() - height`), so growing
            // the height re-exposes rows from the TOP of scrollback into the
            // bottom-anchored window; those rows plus the previously-visible
            // ones must be re-flattened for the new height, or full-screen TUIs
            // (e.g. nvim) that rely on absolute cursor positioning after
            // SIGWINCH see gaps and mispositioned content.
            //
            // The previous range `0..old_height` invalidated
            // the WRONG rows whenever scrollback existed — those are the OLDEST
            // scrollback rows at the top of the buffer, not the visible window
            // at the bottom.  It over-invalidated cold scrollback (wasting cache
            // rebuilds, and now needlessly touching compact rows) while leaving
            // the genuinely-newly-visible rows stale.  Invalidate the new
            // visible window instead.
            let new_visible_start = self.rows.len().saturating_sub(new_height);
            // Re-exposing scrollback can expose rows that were compressed into
            // a block: they are inert placeholders until restored,
            // and the window is writable (cursor addressing, IL/DL and scroll
            // rotations touch its rows directly, before any flatten would
            // decompress them). Restore them now, as the flatten path does.
            self.ensure_decompressed(new_visible_start..self.rows.len());
            let (rows, cache, _) = self.rows.split_mut();
            for (row, entry) in rows[new_visible_start..]
                .iter_mut()
                .zip(cache[new_visible_start..].iter_mut())
            {
                row.dirty = true;
                *entry = None;
            }
        } else if new_height < old_height {
            if self.kind == BufferType::Alternate {
                // Alternate buffer must never have scrollback.  When shrinking,
                // keep the bottom `new_height` rows (the ones the user can see)
                // and discard the top ones.  This preserves the invariant
                // `rows.len() == height` which all alternate-buffer coordinate
                // logic depends on (handle_lf, handle_ri, insert_lines,
                // delete_lines all compare cursor.pos.y against
                // scroll_region_top/bottom directly without an offset).
                let excess = self.rows.len().saturating_sub(new_height);
                if excess > 0 {
                    // A block that straddles the cut loses its top rows with them,
                    // so it goes whole.
                    self.erase_blocks_continuing_into_row(excess);
                    // The alternate screen never accumulates scrollback and
                    // so never compresses anything; the store evicts the
                    // (all-`None`) block map in lockstep regardless.
                    let _ = self.evict_front_rows(excess);
                    // Adjust cursor Y for the removed rows.
                    self.cursor.pos.y = self.cursor.pos.y.saturating_sub(excess);
                }
            } else {
                // Primary buffer: the rows stay and the extra ones at the top
                // become scrollback, because `visible_window_start(0)` anchors
                // the window to the bottom of the buffer. If that leaves the
                // first row of the cursor's line above the window, `set_size`
                // drops the blank rows below the cursor that the window needs (see
                // `drop_blank_rows_the_cursor_needs`), so a screen with blank
                // space under the cursor keeps its top lines in view.
                //
                // The cursor's absolute row index is left unchanged here:
                // `cursor.pos.y` is an index into `self.rows`, not a
                // screen-relative position, and clamping it to `new_height - 1`
                // would move the cursor from its real row (e.g. the shell
                // prompt) into the middle of whatever content happens to be at
                // that row, so the redraw after SIGWINCH would overwrite it.
                // If the cursor's row did fall into scrollback (content below
                // it keeps the window low), `set_size` brings the cursor back
                // to the window's top row once the new height is in place.
            }
        }

        if self.preserve_scrollback_anchor {
            // IMPORTANT: use new_height, not self.height (which is still old here)
            let max_offset = if self.rows.len() > new_height {
                self.rows.len() - new_height
            } else {
                0
            };
            scroll_offset.min(max_offset)
        } else {
            // xterm-style: reset to live bottom
            0
        }
    }

    /// Reclaim up to `limit` blank rows at the bottom of the buffer that lie
    /// strictly below the live cursor (primary buffer only), and return how
    /// many.
    ///
    /// In the primary buffer the cursor is the furthest-written point at the
    /// live bottom: every real content and scrollback row lies at or above it.
    /// A row below it that holds nothing to show is screen padding, however it
    /// came to be empty (never written, erased by ED or EL, or written with
    /// default spaces). Such rows are removed from the bottom up to, but never
    /// including, the cursor's row.
    ///
    /// The scan stops at the first row that is not blank (see
    /// [`row_is_blank_by_content`]) and at any row an image placement touches,
    /// so it never removes content, a coloured or hyperlinked fill, an image,
    /// or scrollback. A removed row that continued the soft-wrapped line above
    /// it leaves nothing behind: the wrap is recorded on the continuation row
    /// itself, so the row above simply becomes the end of its line.
    pub(in crate::buffer) fn reclaim_trailing_blank_padding(&mut self, limit: usize) -> usize {
        // The lookup reads the rows the drop could bring on screen, some of
        // which may be compressed scrollback; restore them so a placeholder
        // there is seen.
        self.restore_rows_above_window_for_resolution(limit);
        // Looked up once: a placement's rows are not blank, and the lookup
        // costs nothing when there is no placement.
        let placement_floor = self.last_row_touched_by_a_placement(limit);
        let mut popped = 0;
        while popped < limit && self.rows.len() > self.cursor.pos.y + 1 {
            // Safe: loop guard guarantees rows.len() >= 2 here.
            let Some(last) = self.rows.last() else { break };
            let last_number = self.rows.number_of(self.rows.len() - 1);
            if placement_floor.is_some_and(|floor| last_number <= floor)
                || !row_is_blank_by_content(last)
            {
                break;
            }
            // The store pops the cache entry and block reference (always
            // `None` here: rows below the cursor are in the visible window,
            // which is never compressed) in lockstep with the row.
            self.rows.pop();
            popped += 1;
        }
        if popped > 0 {
            // A popped row's number is issued again to whatever is pushed
            // next (`RowStore::pop` is the one place a number is re-issued).
            // A mark taken on a popped row would then name that unrelated new
            // row, so forget every mark at or past the next number to issue.
            // No placement can be on a popped row, so none needs the same.
            // This clamps the later boundaries of a surviving block, which
            // a remap would clear; the remap below is only for the holders
            // outside the buffer.
            self.prune_marks_from(self.rows.next_number());
            // Anchors held elsewhere (the GUI's selection, a copy in flight)
            // must not name a popped row either: tell them it is gone and
            // that the rows past the old end moved up with the new end.
            self.chain_pending_remap(ReflowRemap::cut(self.rows.base(), self.rows.len(), popped));
        }
        popped
    }

    /// Drop the blank rows below the cursor that a primary-screen resize needs
    /// to keep the cursor's line on the screen, and return how many went (none
    /// on the alternate screen).
    ///
    /// Runs once the reflow and the height change are done. The window is
    /// anchored to the bottom, so a first row of the cursor's logical line above
    /// it means too many rows below the line: the rows a shrink cut, or the rows
    /// a narrowing added when it wrapped the line or the lines under it. The
    /// count is taken from that first row, not from the cursor's own row: after
    /// `clear` a narrowing that wraps the prompt (or a long typed command) moves
    /// the cursor down with its piece, yet the prompt should stay on the top
    /// row. Dropping as many blank rows as the line's first row sits above the
    /// window puts that row on the first row of the window and keeps the top
    /// lines in view, rather than scrolling them away to make room for blank
    /// space. A resize that needs no room, a width-only grow or a height grow
    /// that leaves the line's first row in view, drops none. After `clear`, a
    /// width-only grow keeps the prompt on the top row; a height grow keeps every
    /// row too, and reveals scrollback above the prompt as the bottom-anchored
    /// window grows.
    ///
    /// Only rows below the cursor go, so the cursor stays inside the window:
    /// the window is the last `height` rows, and the cursor is never on the last
    /// row removed. Fewer rows than needed are dropped when the rows nearest the
    /// bottom are not blank; the cursor is then pulled onto the screen.
    ///
    /// A saved cursor on a dropped row is then below every stored row, which
    /// keeps its screen position (clamped into the new height), so its pin
    /// becomes [`SavedCursorPin::Dropped`].
    fn drop_blank_rows_the_cursor_needs(
        &mut self,
        saved_pin: &mut Option<SavedCursorPin>,
    ) -> usize {
        let window_start = self.visible_window_start(0);
        // Rows below the cursor are the most that can go, so the walk to the
        // line's first row stops once it is that far above the window.
        let rows_below_cursor = self.rows.len().saturating_sub(self.cursor.pos.y + 1);
        let line_start = self.cursor_line_start(window_start.saturating_sub(rows_below_cursor));
        let needed = window_start.saturating_sub(line_start);
        if needed == 0 {
            return 0;
        }
        let dropped = self.reclaim_trailing_blank_padding(needed);
        if let Some(SavedCursorPin::Cell { row, .. }) = *saved_pin
            && dropped > 0
            && self.row_index_of(row).is_none()
        {
            *saved_pin = Some(SavedCursorPin::Dropped);
        }
        dropped
    }

    /// Index of the first row of the cursor's logical line: the cursor's row,
    /// or the nearest row above it that does not continue the line before it.
    ///
    /// Reads only each row's `join`, which is row metadata and stays readable
    /// on a compact row or one whose cells live in a compressed block, so the
    /// walk decompresses nothing. It is bounded by the length of the line, and
    /// it stops at `floor`, an index above which the exact answer no longer
    /// matters to the caller; a line that starts higher is reported as
    /// starting at `floor`.
    pub(in crate::buffer) fn cursor_line_start(&self, floor: usize) -> usize {
        let mut start = self.cursor.pos.y;
        while start > floor
            && self
                .rows
                .get(start)
                .is_some_and(|row| row.join == RowJoin::ContinueLogicalLine)
        {
            start -= 1;
        }
        start
    }

    /// Make the visible window of a resized primary screen safe to write to:
    /// restore any compressed rows in it, and bring a cursor that is in
    /// scrollback onto its top row.
    ///
    /// Dropping the blank rows below the cursor shortens the store, so the
    /// bottom-anchored window can now start on scrollback the idle tick has
    /// compressed (the shrink branch of the height change never restores
    /// rows; only a grow does). The window is written to directly. This needs
    /// the final height, and the rows are restored before the cursor is moved
    /// onto the window's first row. A width change has already restored every
    /// row by reflowing.
    ///
    /// A reflow or a height shrink can push the cursor's row up into
    /// scrollback. Output must land on the screen, so the cursor goes back
    /// onto it. This runs before the scrollback limit is enforced, which
    /// shifts the cursor and the window by the same number of rows.
    fn keep_cursor_on_writable_screen(&mut self) {
        self.ensure_decompressed(self.visible_window_start(0)..self.rows.len());
        self.pull_cursor_into_visible_window();
    }

    /// Move a cursor that is in scrollback to the visible window's top row,
    /// keeping its column (primary buffer only).
    ///
    /// Content below the cursor keeps the bottom-anchored window low, so a
    /// resize that shrinks the screen or wraps lines into more rows can leave
    /// the cursor's own row above it. Output after the resize would then
    /// overwrite a history row. The cursor leaves its line only in that case;
    /// kitty and `WezTerm` do the same, and no row is dropped or moved.
    ///
    /// Reads `self.height`, so it runs once the new height is in place.
    fn pull_cursor_into_visible_window(&mut self) {
        let window_top = self.visible_window_start(0);
        if self.cursor.pos.y < window_top {
            self.cursor.pos.y = window_top;
        }
    }

    /// Bring the DECSLRM left/right margins in line with a new `self.width`.
    ///
    /// Called from [`Self::set_size`] after `self.width` has been updated;
    /// `old_width` is the width the margins were last valid for. Mirrors the
    /// top/bottom handling in `set_size`:
    ///
    /// - margins that spanned the whole old width keep spanning the whole new
    ///   width (this is the default state, and is what DECLRMM-off leaves);
    /// - margins that no longer fit (`right >= width` or `left >= right`) are
    ///   reset to the full width;
    /// - any other margin pair is kept.
    ///
    /// Without this, a narrowing resize left `scroll_region_right` at the old
    /// right edge, so text written under DECLRMM wrapped at a column past the
    /// buffer width and parked the cursor beyond it, and a later CBT sliced
    /// the tab-stop table out of range.
    ///
    /// xterm's `ScreenResize` (screen.c, "adjust scrolling region") calls
    /// `resetMargins`, and `set_lr_margins` (charproc.c) clamps both margins
    /// to `max_col`; this keeps freminal's existing preserve-a-valid-partial-
    /// region behaviour for the cases where the result is still in range.
    /// The shared left/right margin state, for resizing a parked screen.
    pub(in crate::buffer) const fn shared_left_right_margins(&self) -> LeftRightMargins {
        LeftRightMargins {
            declrmm: self.declrmm_enabled,
            left: self.scroll_region_left,
            right: self.scroll_region_right,
        }
    }

    pub(in crate::buffer) const fn revalidate_left_right_margins(&mut self, old_width: usize) {
        let was_full_width =
            self.scroll_region_left == 0 && self.scroll_region_right == old_width.saturating_sub(1);
        let no_longer_fits = self.scroll_region_right >= self.width
            || self.scroll_region_left >= self.scroll_region_right;
        if was_full_width || no_longer_fits {
            self.reset_scroll_region_left_right();
        }
    }

    /// For a resize that does not reflow (the alternate screen, or a change of
    /// height only): a cursor holding a pending wrap goes to the column after
    /// the last cell it wrote, as the reflow does. The clamp that follows keeps
    /// it on the screen and settles the wrap. A reflow has already settled the
    /// wrap, so for it this does nothing.
    const fn move_cursor_past_pending_wrap(&mut self) {
        self.cursor.pos.x = self.next_write_column();
    }

    pub(in crate::buffer) const fn clamp_cursor_after_resize(&mut self) {
        // Clamp Y
        if self.cursor.pos.y >= self.rows.len() {
            self.cursor.pos.y = self.rows.len().saturating_sub(1);
        }

        if self.cursor.pos.x >= self.width {
            self.cursor.pos.x = self.width.saturating_sub(1);
        }

        if self.rows.is_empty() {
            self.cursor.pos.x = 0;
            self.cursor.pos.y = 0;
        }

        // A resize always settles a wrap the cursor held: the cursor is on the
        // reflowed column after the last cell it wrote, clamped to the last
        // column, so a line the reflow left full is overwritten from its last
        // column rather than wrapped.
        self.settle_wrap();
    }

    /// Enforce the scrollback row limit, adjusting the caller's `scroll_offset` if
    /// rows are trimmed from the top.  Returns the (possibly reduced) scroll offset
    /// that the caller should store into `ViewState`.
    #[must_use]
    pub(in crate::buffer) fn enforce_scrollback_limit(&mut self, scroll_offset: usize) -> usize {
        // Only primary buffer keeps scrollback.
        if self.kind == BufferType::Alternate {
            return scroll_offset;
        }

        let max_rows = self.height + self.scrollback_limit;

        // Nothing to trim, but still make sure scroll_offset is not insane.
        //
        // Rows may have grown past the visible window without overflowing
        // the scrollback limit (e.g. the very first row pushed into
        // scrollback) — those rows are left `Live` here. Compaction is a
        // deferred, budgeted background task (`Buffer::compact_idle_scrollback`)
        // driven from the PTY thread's idle tick, never performed
        // synchronously on this hot per-line ingest path (doing
        // so caused a +23% `softwrap_heavy` bench regression).
        if self.rows.len() <= max_rows {
            let max_offset = self.max_scroll_offset();
            return scroll_offset.min(max_offset);
        }

        // Number of rows to drop from the top of the scrollback.
        let overflow = self.rows.len() - max_rows;

        // --- Adjust scroll_offset BEFORE modifying the rows ---
        //
        // If the user is scrolled back into the area we're about to delete,
        // reduce their offset by the number of deleted rows. If that wipes
        // out all their scrollback, snap them to live view.
        let adjusted_offset = scroll_offset.saturating_sub(overflow);

        // --- Drop the oldest rows (and their cache entries) ---
        //
        // `evict_front_rows` settles everything keyed on the dropped rows --
        // the compressed blocks' live-row counts (a
        // block whose every row was drained is freed), the images
        // whose last row went and the marks that
        // pointed at them -- in time proportional to the rows dropped, not the
        // rows kept.
        let overflow = self.evict_front_rows(overflow);

        // Once scrollback is at capacity, every line feed
        // pushes one row at the bottom and this eviction then removes
        // `overflow` rows from the front in the same logical step, netting
        // `self.rows.len()` unchanged. No explicit `merge_cache` invalidation
        // is needed: the surviving rows keep their logical numbers and the
        // eviction advances the store's base, so the merge fingerprint (keyed
        // by the window's first row number, see `flatten::MergeWindowFp`)
        // observes that the window now starts on a different row.

        // --- Adjust cursor row index ---
        //
        // Cursor is always measured relative to self.rows, so subtract
        // `overflow` from its y-coordinate when possible.
        if self.cursor.pos.y >= overflow {
            self.cursor.pos.y -= overflow;
        } else {
            self.cursor.pos.y = 0;
        }

        // Finally, clamp scroll_offset to the new max_scroll_offset().
        let max_offset = self.max_scroll_offset();
        let final_offset = adjusted_offset.min(max_offset);

        // No compaction here: rows that just scrolled out of the visible
        // window are left `Live`. Compaction is deferred to the PTY
        // thread's idle tick via `Buffer::compact_idle_scrollback`, never
        // performed synchronously on this hot path (see the doc comment
        // above).

        self.debug_assert_invariants();

        final_offset
    }

    /// Set the current format tag for subsequent text insertions
    pub fn set_format(&mut self, tag: FormatTag) {
        self.current_tag = tag;
    }

    /// Get the current format tag
    #[must_use]
    pub const fn format(&self) -> &FormatTag {
        &self.current_tag
    }

    /// Set whether Line Feed Mode (LNM) is enabled.
    ///
    /// `Lnm::NewLine`: LF behaves like CRLF (cursor moves to column 0 on line feed).
    /// `Lnm::LineFeed` (default): LF only advances the row; column is unchanged.
    pub const fn set_lnm(&mut self, mode: Lnm) {
        self.lnm_enabled = mode;
    }

    /// Return whether Line Feed Mode is currently enabled.
    #[must_use]
    pub const fn is_lnm_enabled(&self) -> Lnm {
        self.lnm_enabled
    }

    /// Set whether soft-wrapping is enabled (DECAWM).
    ///
    /// `Decawm::AutoWrap` (default): text wraps at the terminal width onto the next row.
    /// `Decawm::NoAutoWrap`: text is clamped to the last column; any characters that would
    /// overflow the current row are discarded.
    pub const fn set_wrap(&mut self, mode: Decawm) {
        self.wrap_enabled = mode;
    }

    /// Return whether soft-wrapping is currently enabled.
    #[must_use]
    pub const fn is_wrap_enabled(&self) -> Decawm {
        self.wrap_enabled
    }

    /// Enable or disable DECOM (Origin Mode).
    ///
    /// When origin mode is enabled, cursor positioning (CUP, HVP, and similar
    /// commands) is relative to the scroll region rather than the full screen.
    /// Cursor movement is also constrained to the scroll region boundaries.
    ///
    /// Per DEC spec: enabling or disabling DECOM homes the cursor.
    ///
    /// This homing must stay **unconditional** (no early return when `mode`
    /// equals the current `decom_enabled`): `TerminalHandler::soft_reset`
    /// (DECSTR) relies on this call always homing the cursor so it can
    /// capture that homed position into the saved-cursor (DECSC) state
    /// before restoring the live cursor to where it actually was. Adding a
    /// no-op-when-unchanged guard here would silently break that in the
    /// common case (DECOM already off), with no compiler error to catch it.
    /// The regression test `test_decrc_after_decstr_restores_home_with_default_attributes`
    /// (`freminal-terminal-emulator/tests/terminal_handler_integration.rs`)
    /// would fail if this guarantee were violated.
    pub fn set_decom(&mut self, mode: Decom) {
        self.decom_enabled = mode;
        // DEC spec: changing DECOM homes the cursor to position (1,1) in the
        // current addressing mode.  With `set_cursor_pos` already DECOM-aware,
        // passing (0, 0) does the right thing for both modes.
        self.set_cursor_pos(Some(0), Some(0));
    }

    /// Set DECOM (Origin Mode) **without** homing the cursor.
    ///
    /// For callers that take a mode away and later put it back as a pair
    /// (VT52 entry and exit), where moving the cursor would be wrong. Every
    /// other caller wants [`Self::set_decom`], whose homing is the DEC
    /// behaviour of the real `?6` sequence.
    pub const fn set_decom_without_homing(&mut self, mode: Decom) {
        self.decom_enabled = mode;
    }

    /// Return whether DECOM (Origin Mode) is currently enabled.
    #[must_use]
    pub const fn is_decom_enabled(&self) -> Decom {
        self.decom_enabled
    }

    /// Switch the buffer to a different column width (DECCOLM).
    ///
    /// This performs all the side effects mandated by the DEC spec:
    /// - Gives the screen the new width; the history keeps the widths it has
    ///   until [`Self::wrap_pending_history`] or a real resize wraps it
    /// - Clears the screen
    /// - Resets the top/bottom scroll region and the left/right margins to the
    ///   full screen
    /// - Turns DECLRMM (left and right margin mode) off
    /// - Makes every screen row single width, single height
    /// - Resets DECOM (Origin Mode), but only when the width changes
    /// - Homes the cursor to (0, 0)
    ///
    /// xterm's `set_column_mode` (`charproc.c`) calls `xterm_ResetDouble`,
    /// `resetMargins` and `CursorSet(0, 0)`. The line sizes and the right
    /// margin are reset after the resize, so they apply to the new width.
    ///
    /// Two points differ from xterm's code: DECLRMM is turned off ("DECCOLM
    /// resets vertical split screen mode (DECLRMM) to unavailable",
    /// DECCOLM.html), which xterm's `set_column_mode` does not do, and the
    /// bottom row's line size is reset too, where xterm's `xterm_ResetDouble`
    /// skips it (`row < max_row`).
    ///
    /// Origin mode is cleared only when the width changes, as in xterm, where
    /// only `ScreenResize` clears it.
    pub fn set_column_mode(&mut self, columns: usize) {
        let width_changes = columns != self.width;

        // The screen takes the new width; the history is left as it is (see
        // `history_width`).
        self.switch_columns(columns);

        // Clear the visible screen.
        self.erase_display();

        // Reset scroll region to full screen; DECLRMM off resets the
        // left/right margins to the new width.
        self.scroll_region_top = 0;
        self.scroll_region_bottom = self.height.saturating_sub(1);
        self.set_declrmm(Declrmm::Disabled);
        self.reset_line_sizes();

        // Reset DECOM without the cursor-home side effect (we home below).
        if width_changes {
            self.decom_enabled = Decom::NormalCursor;
        }

        // Home cursor. With the margins reset, the origin-relative home is
        // the screen's top left whether or not DECOM is still set.
        self.set_cursor_pos(Some(0), Some(0));
    }

    /// Restore a saved `?3` (XTRESTORE), as xterm's `restoremodes` does for
    /// `srm_DECCOLM`: clear the screen, home the cursor with the current flags
    /// (origin-relative under DECOM), and only when `columns` differs from the
    /// current width resize to it. That resize (`ScreenResize`) resets every
    /// margin and clears origin mode. DECLRMM is not touched, and line sizes
    /// are kept at the same width; a width change blanks them with the
    /// screen.
    ///
    /// The home is computed before the width change, with the old margins and
    /// origin mode in force, and applied after it, clamped to the new width,
    /// because the resize does not move xterm's cursor.
    pub fn restore_column_mode(&mut self, columns: usize) -> ColumnRestore {
        if columns == self.width {
            self.erase_display();
            self.set_cursor_pos(Some(0), Some(0));
            return ColumnRestore::SameWidth;
        }
        self.set_cursor_pos(Some(0), Some(0));
        let home = self.cursor_screen_pos();
        self.switch_columns(columns);
        self.erase_display();
        self.scroll_region_top = 0;
        self.scroll_region_bottom = self.height.saturating_sub(1);
        self.reset_scroll_region_left_right();
        self.decom_enabled = Decom::NormalCursor;
        self.set_cursor_pos(Some(home.x.min(columns.saturating_sub(1))), Some(home.y));
        ColumnRestore::Resized
    }

    /// Switch to the alternate screen.
    ///
    /// Idempotent: a no-op when the alternate screen is already active. The
    /// primary screen is parked (rows, DECSC slot, image store, compressed
    /// blocks) and the alternate screen is installed from where it was last
    /// parked, so its contents persist across sessions; a first-ever (or
    /// post-RIS) alternate screen is a blank `height`-row store. This does
    /// **not** clear: callers that want a blank alternate screen follow with
    /// [`Self::clear_alternate_screen`].
    ///
    /// The cursor keeps its **screen** position and every cursor field (the
    /// alternate screen has no scrollback, so the row index on it is the
    /// screen row). The scroll margins are shared by both screens and are not
    /// touched. Tab stops are shared too, matching xterm.
    pub fn switch_to_alternate(&mut self) {
        self.enter_alternate(AlternateContents::Keep);
    }

    /// Switch to the alternate screen and blank it: [`Self::switch_to_alternate`]
    /// followed by [`Self::clear_alternate_screen`], which is the `?1049` entry.
    ///
    /// For a first-ever (or post-RIS) alternate screen the incoming store is
    /// built once, already blank with the current background (BCE), where the
    /// pair builds a blank store and then a second to replace it. A parked
    /// alternate screen is switched in and cleared by the ordinary rebuild, so
    /// its rows are renumbered past the parked store's. When the alternate
    /// screen is already active this only clears it, as the pair does.
    pub fn switch_to_alternate_cleared(&mut self) {
        if self.kind == BufferType::Alternate {
            self.clear_alternate_screen();
        } else {
            self.enter_alternate(AlternateContents::Clear);
        }
    }

    /// Shared body of [`Self::switch_to_alternate`] and
    /// [`Self::switch_to_alternate_cleared`]; a no-op when the alternate screen
    /// is already active.
    fn enter_alternate(&mut self, contents: AlternateContents) {
        if self.kind == BufferType::Alternate {
            return;
        }

        // An entry that clears does so through xterm's `ClearScreen`, which
        // resets the wrap flag; one that keeps the contents leaves it.
        if contents == AlternateContents::Clear {
            self.settle_wrap();
        }

        let screen_y = self.cursor_screen_pos().y;

        let parked = self.parked_alternate.take();
        let needs_clear = parked.is_some() && contents == AlternateContents::Clear;
        let incoming = parked.unwrap_or_else(|| {
            // Blank with the erase background when the entry clears, which is
            // exactly what `clear_alternate_screen` would make of it; the
            // default tag leaves plain sparse rows.
            let blank_tag = match contents {
                AlternateContents::Keep => FormatTag::default(),
                AlternateContents::Clear => self.erase_tag(),
            };
            // The alternate screen's rows are numbered in their own
            // namespace, so a primary row number can never
            // alias an alternate row.
            ParkedScreen {
                rows: Self::blank_alternate_store(
                    self.next_alt_base,
                    (self.width, self.height),
                    &blank_tag,
                ),
                reflow_anchor: CursorState::default(),
                saved_cursor: None,
                image_store: ImageStore::new(),
                placements: PlacementStore::new(),
                blocks: std::collections::HashMap::new(),
                next_block_id: self.next_block_id,
            }
        });
        self.parked_primary = Some(self.swap_active_screen(incoming));
        self.kind = BufferType::Alternate;
        // The primary history is out of sight: a view scrolled into it has
        // nothing to show.
        self.history_epoch.advance();

        // The row cache was just replaced wholesale — the
        // outgoing screen's `merge_cache` must not be reused against it (a
        // matching `fp` here would be entirely coincidental).
        self.merge_cache = None;

        self.cursor.pos.y = self.buffer_row_for_screen_row(screen_y);

        if needs_clear {
            self.clear_alternate_screen();
        }

        self.debug_assert_invariants();
        self.debug_assert_screen_parking();
        // The screens just changed places.
        #[cfg(debug_assertions)]
        self.debug_assert_full_scan();
    }

    /// Switch to the primary screen.
    ///
    /// Idempotent: a no-op when the primary screen is already active. The
    /// alternate screen is parked intact (its contents persist) and the
    /// primary screen is restored, with its rows, DECSC slot, image store and
    /// compressed blocks.
    ///
    /// Marks in the alternate namespace are dropped: the GUI never shows
    /// gutters on the alternate screen, and keeping them would resurrect stale
    /// marks on a later session.
    ///
    /// The cursor keeps its screen position and every cursor field, and the
    /// scroll margins are not touched (see [`Self::switch_to_alternate`]).
    pub fn switch_to_primary(&mut self) {
        if self.kind == BufferType::Primary {
            return;
        }

        let Some(incoming) = self.parked_primary.take() else {
            // Impossible by the parking invariant (the alternate screen is
            // only ever entered through `switch_to_alternate`, which parks
            // the primary).
            debug_assert!(false, "alternate screen active without a parked primary");
            return;
        };

        let screen_y = self.cursor_screen_pos().y;
        let anchor = incoming.reflow_anchor.clone();

        self.parked_alternate = Some(self.swap_active_screen(incoming));
        self.kind = BufferType::Primary;
        // A view noted before the visit must not be resumed after it: the
        // screen the user was looking at changed in between.
        self.history_epoch.advance();
        self.drop_alternate_marks();

        // As in `switch_to_alternate`: the row cache was replaced wholesale.
        self.merge_cache = None;

        self.fit_returned_screen(anchor);

        self.cursor.pos.y = self.buffer_row_for_screen_row(screen_y);

        self.debug_assert_invariants();
        self.debug_assert_screen_parking();
        // The screens just changed places.
        #[cfg(debug_assertions)]
        self.debug_assert_full_scan();
    }

    /// Blank the alternate screen.
    ///
    /// Valid only while the alternate screen is active; on the primary screen
    /// it is a no-op. The rows are replaced by a fresh `height`-row store
    /// numbered from the old store's `next_number`, so every blank row has a
    /// number no earlier alternate row had: a mark or placement
    /// referring to the old rows can never alias the new ones. The alternate
    /// image store is emptied and alternate-namespace marks are dropped.
    ///
    /// The cursor is not moved: its row index stays valid because the
    /// alternate store always holds exactly `height` rows.
    ///
    /// The blank cells apply the current background (BCE), as xterm's
    /// `ClearScreen` and Ghostty's `eraseDisplay(.complete)` do: they carry the
    /// background colour of the current format and nothing else (no
    /// foreground, weight, decoration, hyperlink or blink). The blanks are
    /// stored with the same mechanism ED uses ([`Row::clear_with_tag`]): with a
    /// default background the rows stay sparse, otherwise every cell is an
    /// explicit blank. ED, EL and the other erases blank with the same
    /// tag (`Self::erase_tag`).
    pub fn clear_alternate_screen(&mut self) {
        if self.kind != BufferType::Alternate {
            return;
        }

        // xterm's `ClearScreen` resets the wrap flag.
        self.settle_wrap();
        let blank_tag = self.erase_tag();
        self.rows = Self::blank_alternate_store(
            self.rows.next_number(),
            (self.width, self.height),
            &blank_tag,
        );
        self.image_store.clear();
        self.placements.clear();
        self.drop_alternate_marks();
        self.merge_cache = None;

        self.debug_assert_invariants();
    }

    /// A store of `height` blank alternate-screen rows numbered from `base`,
    /// each carrying `blank_tag`'s background (BCE) as
    /// [`Self::clear_alternate_screen`] documents.
    fn blank_alternate_store(
        base: RowNumber,
        (width, height): (usize, usize),
        blank_tag: &FormatTag,
    ) -> RowStore {
        RowStore::from_rows_at(
            base,
            (0..height).map(|_| {
                let mut row = Row::new(width);
                if !blank_tag.is_visually_default() {
                    row.clear_with_tag(blank_tag);
                }
                row
            }),
        )
    }

    /// Exchange the active screen's per-screen state with `incoming`'s,
    /// returning the outgoing screen as a [`ParkedScreen`] whose
    /// `reflow_anchor` is the current cursor.
    ///
    /// Moves, never clones (`mem::replace` / `mem::take`), so a screen with
    /// images or compressed scrollback costs the same to park as an empty one.
    fn swap_active_screen(&mut self, incoming: ParkedScreen) -> ParkedScreen {
        ParkedScreen {
            rows: std::mem::replace(&mut self.rows, incoming.rows),
            reflow_anchor: self.cursor.clone(),
            saved_cursor: std::mem::replace(&mut self.saved_cursor, incoming.saved_cursor),
            image_store: std::mem::replace(&mut self.image_store, incoming.image_store),
            placements: std::mem::replace(&mut self.placements, incoming.placements),
            blocks: std::mem::replace(&mut self.blocks, incoming.blocks),
            next_block_id: std::mem::replace(&mut self.next_block_id, incoming.next_block_id),
        }
    }
}
