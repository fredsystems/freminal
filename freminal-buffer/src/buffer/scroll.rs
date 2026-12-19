// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Scroll region management and scrolling operations for [`Buffer`].
//!
//! Covers DECSTBM scroll region setup (`set_scroll_region`,
//! `reset_scroll_region_to_full`), region-relative scrolling
//! (`scroll_region_up_n`, `scroll_region_down_n`, `scroll_region_up_for_wrap`),
//! low-level row/column shift primitives (`scroll_slice_up`,
//! `scroll_slice_down`, `scroll_slice_up_columns`, `scroll_slice_down_columns`),
//! user-facing scrollback navigation (`scroll_back`, `scroll_forward`,
//! `scroll_to_bottom`, `scroll_up`), and visible-window helpers
//! (`visible_rows`, `visible_line_widths`, `visible_window_start`,
//! `any_visible_dirty`, `max_scroll_offset`, `erase_scrollback`).

use freminal_common::buffer_states::{
    buffer_type::BufferType, format_tag::FormatTag, modes::declrmm::Declrmm,
};

use crate::{
    cell::Cell,
    row::{Row, RowJoin, RowOrigin},
};

use crate::buffer::{
    Buffer,
    images::{IndexDirection, TouchedCells},
};

impl Buffer {
    /// Return the [`LineWidth`](crate::row::LineWidth) for each row in the visible window.
    ///
    /// The returned vector has `min(term_height, row_count)` entries, one per
    /// visible row in top-to-bottom order.  Used by `build_snapshot` to thread
    /// per-row line-width data through to the renderer.
    #[must_use]
    pub fn visible_line_widths(&self, scroll_offset: usize) -> Vec<crate::row::LineWidth> {
        self.visible_line_widths_extended(scroll_offset, 0)
    }

    /// Like [`Self::visible_line_widths`] but extends the window upward by
    /// `extra_rows` (see `Self::visible_window_bounds`). The returned vector
    /// has one entry per row in the extended window, top-to-bottom.
    #[must_use]
    pub fn visible_line_widths_extended(
        &self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> Vec<crate::row::LineWidth> {
        let (start, end) = self.visible_window_bounds(scroll_offset, extra_rows);
        self.rows[start..end].iter().map(|r| r.line_width).collect()
    }

    /// Get the rows that should be *visually displayed* in the GUI.
    ///
    /// Contract:
    /// - Returns a contiguous slice of `self.rows`.
    /// - `visible_rows(scroll_offset).len() <= self.height`.
    /// - When `self.rows.len() <= self.height`, the slice is the entire buffer.
    /// - When `scroll_offset == 0`, the slice is the last `height` rows
    ///   (the live bottom).
    /// - When `scroll_offset > 0`, the slice is shifted upwards into
    ///   scrollback, clamped so it never goes before the oldest row.
    /// - Never allocates; always borrows from `self.rows`.
    ///
    /// `scroll_offset` is owned by the caller (e.g. `ViewState`) and is never
    /// stored inside `Buffer`.
    #[must_use]
    pub fn visible_rows(&self, scroll_offset: usize) -> &[Row] {
        if self.rows.is_empty() {
            return &[];
        }

        let total = self.rows.len();
        let h = self.height;

        // Clamp scroll_offset within bounds.
        let max_offset = self.max_scroll_offset();
        let offset = scroll_offset.min(max_offset);

        let start = total.saturating_sub(h + offset);
        let end = start + h;

        &self.rows[start.min(total)..end.min(total)]
    }

    /// Reset the DECSTBM scroll region to the full page (top = row 0,
    /// bottom = last row).
    ///
    /// As a side effect, homes the cursor to (0, 0) — same as DECSTBM with
    /// no parameters. Callers that must not move the live cursor (e.g.
    /// DECSTR / soft reset) need to capture and restore the cursor position
    /// around this call.
    ///
    /// Public so `TerminalHandler` can call it when DECSTR (`CSI ! p`)
    /// resets the scroll region per Table 5-9 of the VT510 Programmer
    /// Reference.
    pub fn reset_scroll_region_to_full(&mut self) {
        self.scroll_region_top = 0;
        self.scroll_region_bottom = self.height.saturating_sub(1);
        // Reset cursor to home position (screen row 0, col 0).
        // Use set_cursor_pos so rows are created if they don't exist yet.
        self.set_cursor_pos(Some(0), Some(0));
    }

    /// Set DECSTBM scroll region (1-based inclusive).
    /// If invalid, resets to full screen.
    pub fn set_scroll_region(&mut self, top1: usize, bottom1: usize) {
        // 0 or missing → ignore and reset
        if top1 == 0 || bottom1 == 0 {
            self.reset_scroll_region_to_full();
            return;
        }

        // Convert to 0-based
        let top = top1.saturating_sub(1);
        let bottom = bottom1.saturating_sub(1);

        // Validate
        if top >= bottom || bottom >= self.height {
            self.reset_scroll_region_to_full();
            return;
        }

        self.scroll_region_top = top;
        self.scroll_region_bottom = bottom;

        // DECSTBM always homes the cursor to (0, 0).
        // When DECOM is enabled, set_cursor_pos interprets y=0 as
        // scroll_region_top.  When DECOM is disabled, y=0 is screen top.
        // Both cases are handled correctly by a single call.
        self.set_cursor_pos(Some(0), Some(0));
    }

    /// Compute the index into `self.rows` of the first visible row for a given
    /// `scroll_offset`.
    ///
    /// `scroll_offset` is always the caller's `ViewState` value — `Buffer`
    /// itself never stores it.  The PTY thread always passes `0`; the GUI
    /// passes the value from `ViewState`.
    #[must_use]
    pub(in crate::buffer) fn visible_window_start(&self, scroll_offset: usize) -> usize {
        if self.rows.is_empty() || self.height == 0 {
            return 0;
        }

        let total = self.rows.len();
        let h = self.height.min(total);
        let offset = scroll_offset.min(self.max_scroll_offset());

        total.saturating_sub(h + offset)
    }

    /// Compute the `[start, end)` row-index bounds of the flatten window for a
    /// given `scroll_offset`, optionally extended **upward** by `extra_rows`.
    ///
    /// The window always ends at `visible_window_start(scroll_offset) +
    /// height` (clamped to the buffer length); `extra_rows` pulls the *start*
    /// earlier into scrollback so the window contains extra rows **above** the
    /// normal visible window. This is what the GUI uses when command-block
    /// folds collapse rows in the visible window: the renderer needs extra
    /// real rows above the fold so that, after collapsing, a full screen of
    /// rendered rows can still be painted with the live bottom pinned.
    ///
    /// `extra_rows` is clamped so the start never underflows past row 0.
    /// When `extra_rows == 0` this is exactly the normal visible window.
    #[must_use]
    pub(in crate::buffer) fn visible_window_bounds(
        &self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> (usize, usize) {
        let base_start = self.visible_window_start(scroll_offset);
        let end = (base_start + self.height).min(self.rows.len());
        let start = base_start.saturating_sub(extra_rows);
        (start, end)
    }

    /// Return `true` if any row in the visible window is dirty (needs re-flattening).
    ///
    /// The PTY thread calls this with `scroll_offset = 0`.  A `false` result means
    /// the cached flat representation for every visible row is still valid, so
    /// `build_snapshot` can skip the flatten step entirely and reuse the previous
    /// `visible_chars` / `visible_tags` vectors.
    #[must_use]
    pub fn any_visible_dirty(&self, scroll_offset: usize) -> bool {
        self.any_visible_dirty_extended(scroll_offset, 0)
    }

    /// Like [`Self::any_visible_dirty`] but checks the window extended upward
    /// by `extra_rows` (see `Self::visible_window_bounds`).
    #[must_use]
    pub fn any_visible_dirty_extended(&self, scroll_offset: usize, extra_rows: usize) -> bool {
        if self.rows.is_empty() || self.height == 0 {
            return false;
        }
        // A placement change dirties no row, but it changes what the window
        // renders (and the per-row damage basis), so it counts as dirty until
        // a merge has accounted for it.
        if self.placements_changed_since_merge() {
            return true;
        }
        let (vis_start, vis_end) = self.visible_window_bounds(scroll_offset, extra_rows);
        self.rows[vis_start..vis_end].iter().any(|r| r.dirty)
    }

    /// Convert DECSTBM region (screen coords) into buffer row indices (rows[])
    ///
    /// Ensures `self.rows` is extended to at least `height` entries so that
    /// the returned indices always point to real rows.  Without this, an early
    /// buffer (`rows.len()` < height) would clamp both top and bottom to the
    /// same index, causing every scroll operation to silently no-op.
    pub(in crate::buffer) fn scroll_region_rows(&mut self) -> (usize, usize) {
        let start = self.visible_window_start(0);
        let required = start + self.scroll_region_bottom + 1;
        while self.rows.len() < required {
            self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
        }
        let top = start + self.scroll_region_top;
        let bottom = start + self.scroll_region_bottom;
        (top, bottom)
    }

    /// Scroll rows `[first, last]` UP by one line, honouring DECLRMM.
    ///
    /// When DECLRMM is active the scroll is confined to the DECSLRM
    /// left/right margins (`scroll_slice_up_columns`); otherwise the whole row
    /// is shifted (`scroll_slice_up`). Centralises the DECLRMM decision shared
    /// by SU, the primary LF/IND/RI/NEL path, and IL/DL.
    pub(in crate::buffer) fn scroll_slice_up_confined(&mut self, first: usize, last: usize) {
        if self.declrmm_enabled == Declrmm::Enabled {
            let (left, right) = (self.scroll_region_left, self.scroll_region_right);
            self.scroll_slice_up_columns(first, last, left, right);
        } else {
            self.scroll_slice_up(first, last);
        }
    }

    /// Scroll rows `[first, last]` DOWN by one line, honouring DECLRMM.
    ///
    /// Mirror of [`scroll_slice_up_confined`] for downward scrolls (SD, the
    /// primary RI path, IL/DL).
    pub(in crate::buffer) fn scroll_slice_down_confined(&mut self, first: usize, last: usize) {
        self.scroll_slice_down_confined_n(first, last, 1);
    }

    /// Scroll rows `[first, last]` DOWN by `n` lines, honouring DECLRMM.
    pub(in crate::buffer) fn scroll_slice_down_confined_n(
        &mut self,
        first: usize,
        last: usize,
        n: usize,
    ) {
        for _ in 0..n {
            if self.declrmm_enabled == Declrmm::Enabled {
                let (left, right) = (self.scroll_region_left, self.scroll_region_right);
                self.scroll_slice_down_columns(first, last, left, right);
            } else {
                self.scroll_slice_down(first, last);
            }
        }
    }

    /// Scroll DECSTBM region UP by 1 (primary buffer)
    pub(in crate::buffer) fn scroll_region_up_primary(&mut self) {
        let (t, b) = self.scroll_region_rows();
        if t < b {
            self.erase_blocks_torn_by_scroll(t, b, IndexDirection::Up, 1);
            self.scroll_slice_up_confined(t, b);
            self.scroll_placements_up(1);
        }
    }

    /// Scroll DECSTBM region DOWN by 1 (primary buffer)
    pub(in crate::buffer) fn scroll_region_down_primary(&mut self) {
        let (t, b) = self.scroll_region_rows();
        if t < b {
            self.erase_blocks_torn_by_scroll(t, b, IndexDirection::Down, 1);
            self.scroll_slice_down_confined(t, b);
            self.scroll_placements_down(1);
        }
    }

    /// Check whether the cursor is at the bottom margin of the DECSTBM
    /// scroll region.  Used by `insert_text` to decide whether a right-margin
    /// wrap should scroll the region instead of advancing past it.
    pub(in crate::buffer) fn is_cursor_at_scroll_region_bottom(&self) -> bool {
        match self.kind {
            BufferType::Primary => {
                let sy = self.cursor_screen_y();
                sy == self.scroll_region_bottom
            }
            BufferType::Alternate => self.cursor.pos.y == self.scroll_region_bottom,
        }
    }

    /// Whether DECLRMM is enabled with left/right margins narrower than the
    /// screen, so a scroll must be confined to columns rather than shift whole
    /// rows (xterm `xtermScroll`: `scroll_full_line` is false).
    pub(in crate::buffer) fn declrmm_margins_are_partial(&self) -> bool {
        self.declrmm_enabled == Declrmm::Enabled
            && !(self.scroll_region_left == 0 && self.scroll_region_right + 1 >= self.width)
    }

    /// Whether an autowrap at the bottom margin shifts whole rows up (the
    /// region has more than one row and the scroll is not confined to
    /// DECSLRM columns), as opposed to moving cells within columns or not
    /// scrolling at all for a one-row region.
    ///
    /// The confinement rule differs by screen: the primary screen confines
    /// the scroll whenever DECLRMM is on, the alternate screen only when the
    /// margins are narrower than the screen (xterm `xtermScroll`). The
    /// landing-row prediction and the wrap itself both ask this one question.
    pub(in crate::buffer) fn region_wrap_scrolls_whole_rows(&self) -> bool {
        let confined_to_columns = match self.kind {
            BufferType::Primary => self.declrmm_enabled == Declrmm::Enabled,
            BufferType::Alternate => self.declrmm_margins_are_partial(),
        };
        !confined_to_columns && self.scroll_region_top < self.scroll_region_bottom
    }

    /// Scroll the DECSTBM region up by one line during an autowrap at the
    /// bottom margin.  Handles both Primary (with scrollback) and Alternate
    /// (fixed grid) buffer types.
    pub(in crate::buffer) fn scroll_region_up_for_wrap(&mut self) {
        match self.kind {
            BufferType::Primary => {
                self.scroll_region_up_primary();
            }
            BufferType::Alternate => {
                if self.scroll_region_top < self.scroll_region_bottom {
                    // xterm `xtermScroll` (util.c): `scroll_full_line` is
                    // `left == 0 && right == max_col`; otherwise
                    // `scrollInMargins` confines the scroll to the DECSLRM
                    // margins. This applies to both screens (WrapLine ->
                    // xtermIndex -> xtermScroll), matching the primary path.
                    self.erase_blocks_torn_by_scroll(
                        self.scroll_region_top,
                        self.scroll_region_bottom,
                        IndexDirection::Up,
                        1,
                    );
                    if self.declrmm_margins_are_partial() {
                        self.scroll_slice_up_confined(
                            self.scroll_region_top,
                            self.scroll_region_bottom,
                        );
                    } else {
                        self.scroll_slice_up(self.scroll_region_top, self.scroll_region_bottom);
                    }
                    self.scroll_placements_up(1);
                }
            }
        }
    }

    /// SU — Scroll the scroll region UP by `n` lines.
    /// Content moves up; blank lines appear at the bottom.
    /// If no scroll region is set, operates on the whole screen.
    pub fn scroll_region_up_n(&mut self, n: usize) {
        let (t, b) = self.scroll_region_rows();
        if t >= b {
            return;
        }
        // Region indices are inclusive, so region has (b - t + 1) rows.
        let region_size = b - t + 1;
        let clamped = n.min(region_size);
        if clamped > 0 {
            self.erase_blocks_torn_by_scroll(t, b, IndexDirection::Up, clamped);
        }
        for _ in 0..clamped {
            self.scroll_slice_up_confined(t, b);
        }
        self.scroll_placements_up(clamped);
    }

    /// SD — Scroll the scroll region DOWN by `n` lines.
    /// Content moves down; blank lines appear at the top.
    /// If no scroll region is set, operates on the whole screen.
    pub fn scroll_region_down_n(&mut self, n: usize) {
        let (t, b) = self.scroll_region_rows();
        if t >= b {
            return;
        }
        // Region indices are inclusive, so region has (b - t + 1) rows.
        let region_size = b - t + 1;
        let clamped = n.min(region_size);
        if clamped > 0 {
            self.erase_blocks_torn_by_scroll(t, b, IndexDirection::Down, clamped);
        }
        self.scroll_slice_down_confined_n(t, b, clamped);
        self.scroll_placements_down(clamped);
    }

    /// Give the row in `slot`, the top slot of a whole-row scroll, the `join`
    /// the slot had before the scroll.
    ///
    /// xterm keeps its "this line wrapped" flag on the line that wraps, so a
    /// scroll moves it with the rows and leaves the line above the scrolled
    /// slice alone. freminal records a wrap as `ContinueLogicalLine` on the
    /// continuation row, which makes a row's `join` a statement about the row
    /// above it. That row is outside the slice and did not change, so the
    /// statement about it must not change either; a row scrolled into the slot
    /// would otherwise claim to continue a row it was never wrapped from. The
    /// origin follows the join (`SoftWrap` for a continuation, `HardBreak`
    /// for a line start) and is left alone when the join already agrees.
    fn restore_top_slot_join(&mut self, slot: usize, join: RowJoin) {
        let row = &mut self.rows[slot];
        if row.join == join {
            return;
        }
        row.join = join;
        row.origin = match join {
            RowJoin::ContinueLogicalLine => RowOrigin::SoftWrap,
            RowJoin::NewLogicalLine => RowOrigin::HardBreak,
        };
        // `join` and `origin` feed wrapped-URL grouping, so the cached flat
        // representation of the row is stale.
        self.rows.cache_mut()[slot] = None;
    }

    /// Scroll a contiguous vertical slice [first, last] UP by one line.
    /// Rows outside that range are untouched. New bottom line is blank.
    ///
    /// Rows move with their `join`, except the one landing in slot `first`:
    /// the row above the slice did not change, so the slot keeps the join it
    /// had. See [`Self::restore_top_slot_join`].
    pub(in crate::buffer) fn scroll_slice_up(&mut self, first: usize, last: usize) {
        if first >= last {
            return;
        }
        if last >= self.rows.len() {
            return;
        }

        let top_slot_join = self.rows[first].join;

        // Each row moves up by swapping with the one below it, so no row is
        // cloned (a clone copies every cell and allocates): the row that was in
        // slot `first` is carried down to `last` and replaced below.
        for row_idx in first..last {
            self.rows.swap(row_idx, row_idx + 1);
            // Rotate the cache entry in lockstep: a moved row keeps its cached
            // flat representation (it hasn't changed content, only position).
            let cache = self.rows.cache_mut();
            cache[row_idx] = cache[row_idx + 1].take();
        }

        // The swaps carried the row that was in slot `first` (the one
        // scrolled out of the slice) down to `last`. Replace it with a blank.
        let new_row = Row::new(self.width);
        // Scroll-created blank rows use default background (no BCE).
        // See `push_row` comment for rationale.
        self.rows[last] = new_row;
        // New blank row at `last` — no cached representation yet.
        self.rows.cache_mut()[last] = None;

        self.restore_top_slot_join(first, top_slot_join);

        // This loop rotates already-clean row-cache
        // entries between row indices (a moved row's cache moves with it)
        // without marking the moved rows dirty or nulling their cache, and
        // without changing `self.rows.len()`. Neither the visible-window
        // fingerprint nor the per-call first-rebuilt-row tracking in
        // `flatten.rs` can observe that row *content* moved to a different
        // index, so a cached incremental merge built before this rotation
        // would serve stale, pre-rotation row content at the rotated
        // indices. Null the merge cache so the next flatten does a full
        // re-merge. See `Buffer::merge_cache`'s field doc.
        self.merge_cache = None;
    }

    /// Scroll a contiguous vertical slice [first, last] DOWN by one line.
    /// Rows outside that range are untouched. New top line is blank.
    ///
    /// The blank row in slot `first` keeps the join the slot had (the row
    /// above the slice did not change), and the row pushed down to
    /// `first + 1` now follows a blank row, so it starts a new logical line.
    pub(in crate::buffer) fn scroll_slice_down(&mut self, first: usize, last: usize) {
        if first >= last {
            return;
        }
        if last >= self.rows.len() {
            return;
        }

        let top_slot_join = self.rows[first].join;

        // As in `scroll_slice_up`, rows move by swapping, not by cloning: the
        // row that was in slot `last` is carried up to `first` and replaced
        // below.
        for row_idx in (first + 1..=last).rev() {
            self.rows.swap(row_idx - 1, row_idx);
            // Rotate the cache entry in lockstep.
            let cache = self.rows.cache_mut();
            cache[row_idx] = cache[row_idx - 1].take();
        }

        // The swaps carried the row that was in slot `last` (the one scrolled
        // out of the slice) up to `first`. Replace it with a blank.
        let new_row = Row::new(self.width);
        // Scroll-created blank rows use default background (no BCE).
        // See `push_row` comment for rationale.
        self.rows[first] = new_row;
        // New blank row at `first` — no cached representation yet.
        self.rows.cache_mut()[first] = None;

        self.restore_top_slot_join(first, top_slot_join);

        // The old top row now follows the blank row, not the row above the
        // slice, so a continuation it carried no longer has anything to
        // continue.
        let moved = &mut self.rows[first + 1];
        if moved.join == RowJoin::ContinueLogicalLine {
            moved.join = RowJoin::NewLogicalLine;
            moved.origin = RowOrigin::HardBreak;
            self.rows.cache_mut()[first + 1] = None;
        }

        // Same rationale as the equivalent comment in
        // `scroll_slice_up` — this loop rotates already-clean row-cache
        // entries between row indices without dirtying the moved rows or
        // changing `self.rows.len()`, which the fingerprint + first-rebuilt
        // -row invalidation cannot observe. Null the merge cache to force a
        // full re-merge next flatten. See `Buffer::merge_cache`'s field doc.
        self.merge_cache = None;
    }

    /// Column-selective scroll-up: shifts cells within `[left_col, right_col]`
    /// on rows `[first, last]` up by one, without touching cells outside that
    /// horizontal range.  Used by `insert_lines` / `delete_lines` when DECLRMM
    /// is active.
    pub(in crate::buffer) fn scroll_slice_up_columns(
        &mut self,
        first: usize,
        last: usize,
        left_col: usize,
        right_col: usize,
    ) {
        if first >= last || last >= self.rows.len() || left_col > right_col {
            return;
        }
        // Delete the sixel and iTerm2 placements that cover a cell of the
        // columns [left_col, right_col] on any of the rows [first, last]:
        // the shift overwrites those cells, and a placement cannot be torn.
        self.delete_overwritten_placements(&TouchedCells::band(
            first..last + 1,
            left_col..right_col + 1,
        ));
        let tag = self.erase_tag();
        for row_idx in first..last {
            // Copy cells [left_col, right_col] from row_idx+1 into row_idx.
            // Use resolve_cell to handle sparse rows correctly — columns
            // beyond the stored cell count are treated as implicit blanks.
            let src_cells: Vec<_> = (left_col..=right_col)
                .map(|col| self.rows[row_idx + 1].resolve_cell(col))
                .collect();
            let row = &mut self.rows[row_idx];
            // Ensure storage.
            if row.cells_mut().len() < right_col + 1 {
                let width = row.width();
                while row.cells_mut().len() < (right_col + 1).min(width) {
                    row.cells_mut_push(Cell::blank_with_tag(FormatTag::default()));
                }
            }
            for (offset, cell) in src_cells.into_iter().enumerate() {
                let dst = left_col + offset;
                if dst <= right_col && dst < row.cells().len() {
                    row.cells_mut()[dst] = cell;
                }
            }
            row.mark_dirty();
            self.rows.cache_mut()[row_idx] = None;
        }
        // Blank [left_col, right_col] on the last row.
        let row = &mut self.rows[last];
        row.erase_cells_at(left_col, right_col - left_col + 1, &tag);
        self.rows.cache_mut()[last] = None;
    }

    /// Column-selective scroll-down: shifts cells within `[left_col, right_col]`
    /// on rows `[first, last]` down by one, without touching cells outside that
    /// horizontal range.  Used by `insert_lines` / `delete_lines` when DECLRMM
    /// is active.
    pub(in crate::buffer) fn scroll_slice_down_columns(
        &mut self,
        first: usize,
        last: usize,
        left_col: usize,
        right_col: usize,
    ) {
        if first >= last || last >= self.rows.len() || left_col > right_col {
            return;
        }
        // Delete the sixel and iTerm2 placements that cover a cell of the
        // columns [left_col, right_col] on any of the rows [first, last]:
        // the shift overwrites those cells, and a placement cannot be torn.
        self.delete_overwritten_placements(&TouchedCells::band(
            first..last + 1,
            left_col..right_col + 1,
        ));
        let tag = self.erase_tag();
        for row_idx in (first + 1..=last).rev() {
            // Copy cells [left_col, right_col] from row_idx-1 into row_idx.
            // Use resolve_cell to handle sparse rows correctly — columns
            // beyond the stored cell count are treated as implicit blanks.
            let src_cells: Vec<_> = (left_col..=right_col)
                .map(|col| self.rows[row_idx - 1].resolve_cell(col))
                .collect();
            let row = &mut self.rows[row_idx];
            if row.cells_mut().len() < right_col + 1 {
                let width = row.width();
                while row.cells_mut().len() < (right_col + 1).min(width) {
                    row.cells_mut_push(Cell::blank_with_tag(FormatTag::default()));
                }
            }
            for (offset, cell) in src_cells.into_iter().enumerate() {
                let dst = left_col + offset;
                if dst <= right_col && dst < row.cells().len() {
                    row.cells_mut()[dst] = cell;
                }
            }
            row.mark_dirty();
            self.rows.cache_mut()[row_idx] = None;
        }
        // Blank [left_col, right_col] on the first row.
        let row = &mut self.rows[first];
        row.erase_cells_at(left_col, right_col - left_col + 1, &tag);
        self.rows.cache_mut()[first] = None;
    }

    // ----------------------------------------------------------
    // Scrollback: only valid in the PRIMARY buffer
    // ----------------------------------------------------------

    /// How many lines above the live bottom the user can scroll.
    #[must_use]
    pub const fn max_scroll_offset(&self) -> usize {
        if self.rows.len() <= self.height {
            0
        } else {
            self.rows.len() - self.height
        }
    }

    /// Compute a new scroll offset after scrolling upward by `lines`.
    ///
    /// Alternate buffer always returns 0 (no scrollback).
    /// The caller is responsible for storing the returned value into `ViewState`.
    #[must_use]
    pub fn scroll_back(&self, scroll_offset: usize, lines: usize) -> usize {
        if self.kind != BufferType::Primary {
            return 0; // Alternate buffer: no scrollback
        }

        let max = self.max_scroll_offset();
        if max == 0 {
            return 0;
        }

        (scroll_offset + lines).min(max)
    }

    /// Compute a new scroll offset after scrolling downward by `lines`.
    ///
    /// The caller is responsible for storing the returned value into `ViewState`.
    #[must_use]
    pub fn scroll_forward(&self, scroll_offset: usize, lines: usize) -> usize {
        if self.kind != BufferType::Primary {
            return 0;
        }

        scroll_offset.saturating_sub(lines)
    }

    /// Returns `0` — the scroll offset for the live bottom view.
    ///
    /// Provided as a convenience so call sites read clearly.
    #[must_use]
    pub const fn scroll_to_bottom() -> usize {
        0
    }

    /// Scroll the visible window up by one row, discarding the top row and appending a blank row at
    /// the bottom.
    ///
    /// In the primary buffer the cursor row index is also decremented to follow the visible window.
    pub fn scroll_up(&mut self) {
        // Remove the topmost row (and its cache entry and block reference).
        // The eviction releases anything that only the row kept alive: a
        // compressed block, a placement and its image.
        let _ = self.evict_front_rows(1);

        // add a new empty row at the bottom, using default background (no BCE).
        // Scrolling only moves content; it is not an explicit erase, so the
        // scrolled-in row must not inherit the active SGR background — same
        // rationale as `push_row` and `scroll_slice_up`/`_down`.
        let new_row = Row::new(self.width);
        self.rows.push(new_row);

        // No explicit `merge_cache` invalidation: the eviction
        // above advances the row store's base, so a merge cached before this
        // call has a different first-row logical number than the window the
        // next flatten sees. See `Buffer::merge_cache`'s field doc.

        // DO NOT move the cursor in alternate buffer
        if self.kind == BufferType::Primary {
            // primary buffer uses scrollback: move cursor with the visible window
            if self.cursor.pos.y > 0 {
                self.cursor.pos.y -= 1;
            }
        }
    }

    /// Erase the scrollback (ED 3).
    ///
    /// On the primary screen every row above the visible window goes. On
    /// either screen every placement of every protocol goes with it, the ones
    /// on the visible window included, and then every image no placement is
    /// left for is freed, whether the client named it or not and whether it
    /// was ever placed. Virtual placements, and the images they keep, stay.
    pub fn erase_scrollback(&mut self) {
        if self.kind == BufferType::Primary {
            self.erase_scrollback_rows();
        }
        self.drop_real_placements();
        self.free_images_without_placements();
        self.debug_assert_invariants();
        // Erasing scrollback evicts compressed rows in bulk, some of them from
        // a block that survives.
        #[cfg(debug_assertions)]
        self.debug_assert_block_walk();
    }

    /// Remove every row above the visible window of the primary screen.
    fn erase_scrollback_rows(&mut self) {
        let visible_start = self.visible_window_start(0);

        // Remove all scrollback rows (everything before visible window)
        if visible_start > 0 {
            // Each evicted compressed row releases its block's live-row count.
            // Do not clear `self.blocks` here: a block can straddle the visible
            // window (the window can grow over compressed rows, which are only
            // decompressed when read), and its surviving rows still need it.
            let _ = self.evict_front_rows(visible_start);
            // Adjust cursor
            if self.cursor.pos.y >= visible_start {
                self.cursor.pos.y -= visible_start;
            } else {
                self.cursor.pos.y = 0;
            }

            // scroll_offset is owned by the caller (ViewState); erase_scrollback
            // removes all rows before the visible window so the caller should
            // reset their scroll_offset to 0 after calling this method.
        }
    }
}
