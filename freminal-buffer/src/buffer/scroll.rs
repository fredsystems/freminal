// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Scroll region management and scrolling operations for [`Buffer`].
//!
//! Covers DECSTBM scroll region setup (`set_scroll_region`,
//! `reset_scroll_region_to_full`), region-relative scrolling
//! (`scroll_region_up_n`, `scroll_region_down_n`, `scroll_region_up_for_wrap`),
//! low-level row/column shift primitives (`scroll_slice_up` and
//! `scroll_slice_down`, which move whole rows; `scroll_slice_up_columns` and
//! `scroll_slice_down_columns`, which exchange the cells between the left and
//! right margins of rows that stay where they are),
//! user-facing scrollback navigation (`scroll_back`, `scroll_forward`,
//! `scroll_to_bottom`, `scroll_up`), and visible-window helpers
//! (`visible_rows`, `visible_line_widths`, `visible_window_start`,
//! `any_visible_dirty`, `max_scroll_offset`, `erase_scrollback`).

use std::ops::Range;

use freminal_common::buffer_states::{buffer_type::BufferType, modes::declrmm::Declrmm};

use crate::{
    cell::Cell,
    row::{Row, RowBlocks, RowJoin, RowOrigin, WrapRecord},
};

use crate::buffer::{
    Buffer, HistoryWidth,
    compression::release_block_rows,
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

    /// Set the DECSTBM scroll region (1-based inclusive) and home the cursor.
    ///
    /// Defaults follow xterm's `CASE_DECSTBM` and the VT510 manual: a zero
    /// `top1` is line 1, and a zero or too-large `bottom1` (including
    /// `usize::MAX`, the parser's "no bottom given") is the last line. After
    /// the defaults, a region whose bottom is not below its top is ignored:
    /// neither the margins nor the cursor change.
    pub fn set_scroll_region(&mut self, top1: usize, bottom1: usize) {
        let top1 = top1.max(1);
        let bottom1 = if bottom1 == 0 || bottom1 > self.height {
            self.height
        } else {
            bottom1
        };

        if bottom1 <= top1 {
            return;
        }

        // Convert to 0-based
        let top = top1 - 1;
        let bottom = bottom1 - 1;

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
    /// When DECLRMM is on and the left/right margins are narrower than the
    /// screen the scroll is confined to them (`scroll_slice_up_columns`);
    /// otherwise the whole row is shifted (`scroll_slice_up`). Centralises the
    /// DECLRMM decision shared by SU, the LF/IND/RI/NEL paths, IL/DL and the
    /// autowrap scroll, on both screens.
    pub(in crate::buffer) fn scroll_slice_up_confined(&mut self, first: usize, last: usize) {
        self.scroll_slice_up_confined_n(first, last, 1);
    }

    /// Scroll rows `[first, last]` UP by `n` lines, honouring DECLRMM. With
    /// margins narrower than the screen the cells move once (see
    /// [`Buffer::scroll_slice_up_columns`]); otherwise the whole rows shift
    /// `n` times.
    pub(in crate::buffer) fn scroll_slice_up_confined_n(
        &mut self,
        first: usize,
        last: usize,
        n: usize,
    ) {
        if self.declrmm_margins_are_partial() {
            let (left, right) = (self.scroll_region_left, self.scroll_region_right);
            self.scroll_slice_up_columns((first, last), (left, right), n);
        } else {
            for _ in 0..n {
                self.scroll_slice_up(first, last);
            }
        }
    }

    /// Scroll rows `[first, last]` DOWN by one line, honouring DECLRMM.
    ///
    /// Mirror of [`scroll_slice_up_confined`] for downward scrolls (SD, the
    /// RI path, IL/DL).
    pub(in crate::buffer) fn scroll_slice_down_confined(&mut self, first: usize, last: usize) {
        self.scroll_slice_down_confined_n(first, last, 1);
    }

    /// Scroll rows `[first, last]` DOWN by `n` lines, honouring DECLRMM: confined
    /// to the margins when they are narrower than the screen, whole rows
    /// otherwise.
    pub(in crate::buffer) fn scroll_slice_down_confined_n(
        &mut self,
        first: usize,
        last: usize,
        n: usize,
    ) {
        if self.declrmm_margins_are_partial() {
            let (left, right) = (self.scroll_region_left, self.scroll_region_right);
            self.scroll_slice_down_columns((first, last), (left, right), n);
        } else {
            for _ in 0..n {
                self.scroll_slice_down(first, last);
            }
        }
    }

    /// Scroll DECSTBM region UP by 1 (primary buffer)
    pub(in crate::buffer) fn scroll_region_up_primary(&mut self) {
        let (t, b) = self.scroll_region_rows();
        debug_assert!(t <= b, "the scroll region is never inverted");
        self.erase_blocks_torn_by_scroll(t, b, IndexDirection::Up, 1);
        self.scroll_slice_up_confined(t, b);
        self.scroll_placements_up(1);
    }

    /// Scroll DECSTBM region DOWN by 1 (primary buffer)
    pub(in crate::buffer) fn scroll_region_down_primary(&mut self) {
        let (t, b) = self.scroll_region_rows();
        debug_assert!(t <= b, "the scroll region is never inverted");
        self.erase_blocks_torn_by_scroll(t, b, IndexDirection::Down, 1);
        self.scroll_slice_down_confined(t, b);
        self.scroll_placements_down(1);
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

    /// Whether a scroll at the bottom of the scroll region saves the top row
    /// by pushing a new row at the end of the store: the region adjoins the
    /// scrollback ([`Self::region_adjoins_scrollback`]) and also reaches the
    /// last row, so nothing lies below it and the save is a plain push. A
    /// region that stops short of the last row saves its top line too, but by
    /// splicing a row in below the region ([`Self::splice_below_region`]).
    ///
    /// xterm `xtermScroll` (util.c) saves the line that scrolls off only on the
    /// `scroll_full_line` path (`left == 0 && right == max_col`); with narrower
    /// margins it calls `scrollInMargins`, which moves only the margin columns
    /// and saves nothing, whatever the top and bottom margins are.
    pub(in crate::buffer) fn bottom_scroll_feeds_scrollback(&self) -> bool {
        self.region_adjoins_scrollback() && self.scroll_region_bottom + 1 >= self.height
    }

    /// Whether an autowrap at the bottom margin shifts whole rows up (the
    /// region has more than one row and the scroll is not confined to
    /// DECSLRM columns), as opposed to moving cells within columns or just
    /// clearing the only row of a one-row region. It decides whether the row
    /// the wrap lands on is marked as a continuation of the line that
    /// wrapped: a cleared one-row region has no row to carry that.
    ///
    /// Both screens confine the scroll only when the margins are narrower
    /// than the screen (xterm `xtermScroll`).
    pub(in crate::buffer) fn region_wrap_scrolls_whole_rows(&self) -> bool {
        !self.declrmm_margins_are_partial() && self.scroll_region_top < self.scroll_region_bottom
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
                // The shared slice scroll confines to the DECSLRM margins
                // only when they are narrower than the screen, as xterm
                // `xtermScroll` does on both screens.
                self.erase_blocks_torn_by_scroll(
                    self.scroll_region_top,
                    self.scroll_region_bottom,
                    IndexDirection::Up,
                    1,
                );
                self.scroll_slice_up_confined(self.scroll_region_top, self.scroll_region_bottom);
                self.scroll_placements_up(1);
            }
        }
    }

    /// SU — Scroll the scroll region UP by `n` lines.
    /// Content moves up; blank lines appear at the bottom.
    /// If no scroll region is set, operates on the whole screen.
    ///
    /// On the primary screen, when the top margin is the first row and no
    /// partial left/right margins confine the scroll, the lines that scroll off
    /// the top go into the scrollback whole (xterm `xtermScroll` saves them
    /// whenever the top margin is the first row), and the rows below the region
    /// keep their text and screen row. Otherwise the top lines are discarded.
    ///
    /// Placements in a top-anchored region that has rows below it follow
    /// kitty's scroll with margins: one wholly inside the region is clipped at
    /// the region top as its rows leave (and removed when none is left), while
    /// the text goes to the scrollback; one wholly below the region or
    /// straddling its bottom edge or the window's first row keeps its screen
    /// rows. A region that is the whole screen has no margins and every
    /// placement follows its text into the scrollback, unclipped.
    pub fn scroll_region_up_n(&mut self, n: usize) {
        let (t, b) = self.scroll_region_rows();
        debug_assert!(t <= b, "the scroll region is never inverted");
        // Region indices are inclusive, so region has (b - t + 1) rows.
        let region_size = b - t + 1;
        let clamped = n.min(region_size);
        if self.region_adjoins_scrollback() {
            // The window slides down over the region's top lines, which stay
            // where they are and become scrollback.
            self.splice_below_region(0, Some((clamped, RowJoin::NewLogicalLine)));
            let _ = self.enforce_scrollback_limit(0);
            self.debug_assert_invariants();
            return;
        }
        if clamped > 0 {
            self.erase_blocks_torn_by_scroll(t, b, IndexDirection::Up, clamped);
        }
        self.scroll_slice_up_confined_n(t, b, clamped);
        self.scroll_placements_up(clamped);
        // SU and SD keep the cursor's wrap state (xterm `xtermScroll`, `RevScroll`).
    }

    /// SD — Scroll the scroll region DOWN by `n` lines.
    /// Content moves down; blank lines appear at the top.
    /// If no scroll region is set, operates on the whole screen.
    pub fn scroll_region_down_n(&mut self, n: usize) {
        let (t, b) = self.scroll_region_rows();
        debug_assert!(t <= b, "the scroll region is never inverted");
        // Region indices are inclusive, so region has (b - t + 1) rows.
        let region_size = b - t + 1;
        let clamped = n.min(region_size);
        if clamped > 0 {
            self.erase_blocks_torn_by_scroll(t, b, IndexDirection::Down, clamped);
        }
        self.scroll_slice_down_confined_n(t, b, clamped);
        self.scroll_placements_down(clamped);
        // SU and SD keep the cursor's wrap state (xterm `xtermScroll`, `RevScroll`).
    }

    /// Whether the rows above the scroll region are the scrollback: the
    /// primary screen, a region whose top margin is the first row, and
    /// left/right margins that do not confine the scroll.
    ///
    /// xterm `xtermScroll` saves a line into the scrollback only when
    /// `scroll_all_lines` holds (the scroll widget exists, the screen is the
    /// primary one, `top_marg == 0`) and the scroll is a full-line one, so a
    /// scroll at the top of such a region trades lines with the history. kitty's
    /// unscroll (`CSI Ps + T`) pulls lines back out of it under the same
    /// conditions.
    pub(in crate::buffer) fn region_adjoins_scrollback(&self) -> bool {
        self.kind == BufferType::Primary
            && self.scroll_region_top == 0
            && !self.declrmm_margins_are_partial()
    }

    /// Take `removed` rows out of the bottom of the scroll region (the rows
    /// that end just above the row after the region) and, if `inserted` is
    /// `Some((count, first_join))`, put `count` blank rows in their place,
    /// the first with `first_join` and the rest starting new lines. Rows
    /// above the band stay where they are, rows below it move with the band's
    /// net height change, and the cursor keeps its screen row. The visible
    /// window is the last `height` rows, so the rows above the window move
    /// into or out of it as the band's height changes.
    ///
    /// The region must adjoin the scrollback ([`Self::region_adjoins_scrollback`]),
    /// the caller must have made the region's rows exist
    /// ([`Self::scroll_region_rows`]) and the rows the removal brings into
    /// the window must already be decompressed. Rows of the screen below the
    /// region that do not exist yet are made here.
    ///
    /// The cursor's wrap state is not touched. Tall blocks the removed rows
    /// meet, or that a pure insertion would cut in two, are erased whole.
    /// The row numbers below the band change, so the change is recorded as a
    /// remap for every holder of a row number (marks, blocks, placements, and
    /// through [`Self::take_reflow_remap`] the GUI's anchors). Placements
    /// follow a splice that only removes or only inserts by the screen
    /// ([`Self::remap_placements_by_screen`]): one wholly below the region or
    /// straddling its edge keeps its screen rows, and one wholly inside it
    /// moves with its text and is clipped where it leaves through the region
    /// edge (the top, for a saved line). Any other splice follows the first
    /// shown row
    /// ([`Self::remap_placements`]). A pure append
    /// (nothing removed, nothing below the band) renumbers nothing and records
    /// no remap.
    pub(in crate::buffer) fn splice_below_region(
        &mut self,
        removed: usize,
        inserted: Option<(usize, RowJoin)>,
    ) {
        debug_assert!(
            self.region_adjoins_scrollback(),
            "the splice is for a region that adjoins the scrollback"
        );
        // A fresh buffer holds fewer rows than the screen is tall, and
        // `scroll_region_rows` pads only down to the region's bottom. Rows
        // below the region must exist, or inserting one there would not slide
        // the window over the region's top lines. For a region that reaches
        // the last row `scroll_region_rows` already made every row, so this
        // costs one comparison.
        while self.rows.len() < self.height {
            self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
        }
        let window_start = self.visible_window_start(0);
        let region_end = window_start + self.scroll_region_bottom + 1;
        debug_assert!(
            region_end <= self.rows.len(),
            "the window's rows exist before the splice"
        );
        let inserted_count = inserted.map_or(0, |(count, _)| count);
        let removed = removed.min(self.scroll_region_bottom + 1);
        if removed == 0 && inserted_count == 0 {
            return;
        }
        let at_idx = region_end - removed;
        // Nothing below the band and nothing removed: the rows are appended,
        // which renumbers no row, exactly as a line feed pushing a row.
        let pure_append = removed == 0 && at_idx == self.rows.len();

        // Tall blocks first, while every row is still where it was. The
        // removed rows' blocks go whole, including their rows in the
        // scrollback that the removal brings onto the screen.
        let first_entering = window_start.saturating_sub(removed.saturating_sub(inserted_count));
        self.erase_blocks_met_by_removed_rows(at_idx..region_end, first_entering);
        if removed == 0 {
            self.erase_blocks_crossing_seam(at_idx);
        }

        // The row that follows the band must follow what is now above it, and
        // the remap needs the numbers as they were.
        let first_removed_join = self
            .rows
            .get(at_idx)
            .map_or(RowJoin::NewLogicalLine, |row| row.join);
        let old_end = self.rows.next_number();
        let at = self.rows.number_of(at_idx);
        let old_window_start = self.rows.number_of(window_start);

        let blocks = &mut self.blocks;
        self.rows.remove_rows(at_idx, removed, |id, count| {
            release_block_rows(blocks, id, count);
        });
        if let Some((count, first_join)) = inserted {
            self.rows
                .insert_rows(at_idx, (0..count).map(|_| Row::new(self.width)));
            if count > 0 {
                self.apply_slot_join(at_idx, first_join);
            }
        }

        let below = at_idx + inserted_count;
        if below < self.rows.len() {
            if inserted_count > 0 {
                self.set_slot_join(below, RowJoin::NewLogicalLine);
            } else {
                self.set_slot_join(below, first_removed_join);
            }
        }

        // The window moved over the rows, not the cursor over the screen.
        self.cursor.pos.y = self
            .cursor
            .pos
            .y
            .saturating_add(inserted_count)
            .saturating_sub(removed);

        // Rows kept their cached flat form, but every window row may have a
        // different row above or below it.
        let new_start = self.visible_window_start(0);
        let (rows, _, _) = self.rows.split_mut();
        for row in &mut rows[new_start..] {
            row.dirty = true;
        }

        if !pure_append {
            // Rows moved under their numbers: the numbers from `at` on now
            // name different content, which neither the merge cache's
            // fingerprint nor its dirty floor can see. A pure append moves
            // no row, only the window, and the fingerprint sees that, so the
            // cached merge (and the per-row epochs it carries) stays usable;
            // dropping it would restamp every row and repaint the whole pane
            // for every full-screen scroll.
            self.merge_cache = None;
            if removed == 0 || inserted_count == 0 {
                self.record_screen_splice_remap(
                    at,
                    removed,
                    inserted_count,
                    old_end,
                    old_window_start,
                );
            } else {
                self.record_splice_remap(at, removed, inserted_count, old_end);
            }
        }
    }

    /// Unscroll: kitty's `CSI Ps + T`. Scroll the scroll region DOWN by `n`
    /// lines, filling the new top lines from the scrollback.
    ///
    /// On the primary screen, with the top margin on the first row and no
    /// partial left/right margins, the
    /// newest scrollback lines come back onto the top of the screen in order
    /// and the same number of lines fall off the bottom of the region. Only as
    /// many lines come back as the region is tall, and when the scrollback runs
    /// out the remaining new lines are blank and go above the restored ones.
    /// In every other case this is exactly SD ([`Self::scroll_region_down_n`]).
    ///
    /// The cursor stays on its screen row and keeps its wrap state, as it does
    /// for SU and SD.
    ///
    /// Image placements follow kitty's scroll with margins: those wholly inside the region
    /// move down with their text and are clipped where they leave through its
    /// bottom edge, those below it or straddling one of its edges keep their
    /// screen rows, and those in the scrollback (the restored rows included)
    /// keep their row numbers, so they follow their text onto the screen. A
    /// region that is the whole screen has no margins: placements move with
    /// the text, as in SD, and none is clipped.
    pub fn unscroll_n(&mut self, n: usize) {
        if n == 0 {
            return;
        }
        if !self.region_adjoins_scrollback() {
            self.scroll_region_down_n(n);
            return;
        }
        let (t, b) = self.scroll_region_rows();
        let region_height = b - t + 1;
        let wanted = n.min(region_height);
        let window_start = self.visible_window_start(0);
        let restored = wanted.min(window_start);
        if restored > 0 {
            // The rows entering the window are written to, so none may stay
            // compressed.
            self.ensure_decompressed(window_start - restored..window_start);
            self.fit_rows_entering_screen(window_start - restored..window_start);
            self.splice_below_region(restored, None);
        }
        if wanted > restored {
            // The scrollback ran out. What is left is plain SD, which rotates
            // rows in place: prompt marks and command blocks stay on their
            // row numbers, as they do for every SD, and only the restored
            // lines above carry them along with their text.
            self.scroll_region_down_n(wanted - restored);
        }
        self.debug_assert_invariants();
    }

    /// Give the row in `slot` the `join` a whole-row scroll leaves it with:
    /// the join the top slot had before the scroll, or a new logical line for
    /// the row below a blank the scroll exposed.
    ///
    /// xterm keeps its "this line wrapped" flag on the line that wraps, so a
    /// scroll moves it with the rows and leaves the line above the scrolled
    /// slice alone. freminal records a wrap as `ContinueLogicalLine` on the
    /// continuation row, which makes a row's `join` a statement about the row
    /// above it. That row is outside the slice and did not change, so the
    /// statement about it must not change either; a row scrolled into the slot
    /// would otherwise claim to continue a row it was never wrapped from. For
    /// the same reason the row below an exposed blank starts a new line:
    /// xterm clears the wrapped flag of a cleared line (`ScrnClearLines`), so
    /// the line below it no longer continues anything. The
    /// origin follows the join (`SoftWrap` for a continuation, `HardBreak`
    /// for a line start) and is left alone when the join already agrees.
    ///
    /// This changes the statement the row makes about the row above it, so
    /// what that row recorded about where it wrapped no longer holds and is
    /// cleared. [`Self::restore_slot_join`] is for a slot that gets back the
    /// join it had.
    fn set_slot_join(&mut self, slot: usize, join: RowJoin) {
        if self.rows[slot].join == join {
            return;
        }
        if let Some(above) = slot.checked_sub(1) {
            self.rows[above].clear_wrap_column();
        }
        self.apply_slot_join(slot, join);
    }

    /// End the soft wrap of the row in slot `row`, as an erase of that row
    /// does: the row below, if there is one, starts a new logical line.
    ///
    /// The text the row wrapped onto no longer follows from what is left of
    /// it. Keeping the mark would join unrelated lines on a resize, in a line
    /// selection, in a copy and in URL detection; see `DESIGN_DECISIONS.md`,
    /// "An Erase Ends a Soft Wrap". The row's own mark, its statement about
    /// the row above it, is not touched.
    pub(in crate::buffer) fn end_wrap_of(&mut self, row: usize) {
        self.start_new_line_at(row.saturating_add(1));
    }

    /// Make the row in slot `slot`, if there is one, start a new logical line,
    /// ending the wrap of the row above it.
    ///
    /// Unlike [`Self::end_wrap_of`] this also reaches slot 0, which has no row
    /// above it but can still be marked as a continuation once eviction or ED 3
    /// has taken the row that wrapped onto it.
    pub(in crate::buffer) fn start_new_line_at(&mut self, slot: usize) {
        if self
            .rows
            .get(slot)
            .is_none_or(|row| row.join == RowJoin::NewLogicalLine)
        {
            return;
        }
        self.set_slot_join(slot, RowJoin::NewLogicalLine);
        // The erase may have changed no cell (it can fall wholly in columns
        // nobody wrote), and the snapshot only flattens again when a row is
        // dirty, so wrapped-URL grouping would keep the old line.
        self.rows[slot].mark_dirty();
    }

    /// Give the top slot of a scrolled slice back the join it had before the
    /// scroll. The row above the slice did not change, so the statement about
    /// it is the same and its record of where it wrapped stays (xterm's line
    /// scrolls touch only the lines of the region).
    fn restore_slot_join(&mut self, slot: usize, join: RowJoin) {
        if self.rows[slot].join != join {
            self.apply_slot_join(slot, join);
        }
    }

    /// Store `join` on the row in `slot`, with the origin it implies.
    fn apply_slot_join(&mut self, slot: usize, join: RowJoin) {
        self.rows[slot].set_join(join);
        // `join` and `origin` feed wrapped-URL grouping, so the cached flat
        // representation of the row is stale.
        self.rows.cache_mut()[slot] = None;
    }

    /// Scroll a contiguous vertical slice [first, last] UP by one line.
    /// Rows outside that range are untouched. New bottom line is blank. A
    /// one-row slice (`first == last`) is just cleared, as xterm clears the
    /// only line of a region that is one line tall.
    ///
    /// Rows move with their `join`, except the one landing in slot `first`:
    /// the row above the slice did not change, so the slot keeps the join it
    /// had. See [`Self::set_slot_join`].
    pub(in crate::buffer) fn scroll_slice_up(&mut self, first: usize, last: usize) {
        if first > last {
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

        self.restore_slot_join(first, top_slot_join);
        // The blank at `last` has no wrapped flag, so a row below the slice no
        // longer continues anything.
        if last + 1 < self.rows.len() {
            self.set_slot_join(last + 1, RowJoin::NewLogicalLine);
        }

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
    /// Rows outside that range are untouched. New top line is blank. A
    /// one-row slice (`first == last`) is just cleared.
    ///
    /// The blank row in slot `first` keeps the join the slot had (the row
    /// above the slice did not change), and the row pushed down to
    /// `first + 1` now follows a blank row, so it starts a new logical line.
    pub(in crate::buffer) fn scroll_slice_down(&mut self, first: usize, last: usize) {
        if first > last {
            return;
        }
        if last >= self.rows.len() {
            return;
        }

        let top_slot_join = self.rows[first].join;
        let bottom_slot_join = self.rows[last].join;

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

        self.restore_slot_join(first, top_slot_join);

        // The row after the blank (the old top row, or for a one-row slice the
        // row below it) follows a blank line, so a continuation it carried has
        // nothing to continue.
        if first + 1 < self.rows.len() {
            self.set_slot_join(first + 1, RowJoin::NewLogicalLine);
        }
        // The line now in slot `last` is the one that was above it and keeps
        // its wrapped flag, so the row below the slice continues it exactly
        // when the discarded bottom row did.
        if first < last && last + 1 < self.rows.len() {
            self.set_slot_join(last + 1, bottom_slot_join);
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
    /// on rows `[first, last]` up by `n` lines, without touching cells outside
    /// that horizontal range. Used by SU, IL/DL and the margin-confined line
    /// feed paths when the margins are narrower than the screen.
    ///
    /// The cells are moved, not copied, so none is cloned. Each row `r`
    /// exchanges its margin columns with row `r + n`, from the top down, which
    /// leaves it holding what `r + n` held. The `n` rows with no row `n` below
    /// them end up with unwanted cells and are blanked. The result is what `n`
    /// repeated one-line shifts leave. Only the raised block marks differ in
    /// how they are reached (see [`Buffer::raised_block_marks`]).
    pub(in crate::buffer) fn scroll_slice_up_columns(
        &mut self,
        (first, last): (usize, usize),
        (left_col, right_col): (usize, usize),
        n: usize,
    ) {
        if n == 0 || first > last || last >= self.rows.len() || left_col > right_col {
            return;
        }
        // Past the height of the region every row is blank; the clamp keeps
        // the arithmetic below from overflowing on a huge count.
        let n = n.min(last - first + 1);
        // A glyph across a margin would be left half behind; blank it first.
        self.blank_margin_straddlers((first, last), (left_col, right_col));
        // Delete the sixel and iTerm2 placements that cover a cell of the
        // columns [left_col, right_col] on any of the rows [first, last]:
        // the shift overwrites those cells, and a placement cannot be torn.
        self.delete_overwritten_placements(&TouchedCells::band(
            first..last + 1,
            left_col..right_col + 1,
        ));
        let tag = self.erase_tag();
        let marks =
            self.raised_block_marks((first, last), (left_col, right_col), n, IndexDirection::Up);
        // The rows before this one take the cells of the row `n` below them;
        // this one and those after it are left blank.
        let blank_from = last + 1 - n;
        // Every wrap record moves before any cell does: a record is taken
        // from the source row's cells as they are now.
        for row_idx in first..blank_from {
            self.move_wrap_record(row_idx, Some(row_idx + n), last, (left_col, right_col));
        }
        self.move_wrap_record(last, None, last, (left_col, right_col));
        for row_idx in blank_from..last {
            self.move_wrap_record(row_idx, None, last, (left_col, right_col));
        }
        let cols = left_col..right_col + 1;
        for row_idx in first..blank_from {
            self.swap_row_columns(row_idx, row_idx + n, cols.clone());
        }
        // The edge row is erased as an erase of those cells does it, which
        // also trims any default blanks left at its end.
        self.rows[last].erase_cells_at(left_col, right_col - left_col + 1, &tag);
        for row_idx in blank_from..last {
            self.rows[row_idx].blank_columns(cols.clone(), &tag);
        }
        self.mark_region_changed(first, last);
        self.apply_block_marks(first, &marks);
    }

    /// Column-selective scroll-down: shifts cells within `[left_col, right_col]`
    /// on rows `[first, last]` down by `n` lines, without touching cells
    /// outside that horizontal range. Mirror of [`Buffer::scroll_slice_up_columns`].
    pub(in crate::buffer) fn scroll_slice_down_columns(
        &mut self,
        (first, last): (usize, usize),
        (left_col, right_col): (usize, usize),
        n: usize,
    ) {
        if n == 0 || first > last || last >= self.rows.len() || left_col > right_col {
            return;
        }
        // Past the height of the region every row is blank; the clamp keeps
        // the arithmetic below from overflowing on a huge count.
        let n = n.min(last - first + 1);
        self.blank_margin_straddlers((first, last), (left_col, right_col));
        self.delete_overwritten_placements(&TouchedCells::band(
            first..last + 1,
            left_col..right_col + 1,
        ));
        let tag = self.erase_tag();
        let marks = self.raised_block_marks(
            (first, last),
            (left_col, right_col),
            n,
            IndexDirection::Down,
        );
        // This row and those after it take the cells of the row `n` above
        // them; the ones before it are left blank.
        let moved_from = first + n;
        for row_idx in (moved_from..=last).rev() {
            self.move_wrap_record(row_idx, Some(row_idx - n), last, (left_col, right_col));
        }
        self.move_wrap_record(first, None, last, (left_col, right_col));
        for row_idx in (first + 1..moved_from).rev() {
            self.move_wrap_record(row_idx, None, last, (left_col, right_col));
        }
        let cols = left_col..right_col + 1;
        for row_idx in (moved_from..=last).rev() {
            self.swap_row_columns(row_idx - n, row_idx, cols.clone());
        }
        self.rows[first].erase_cells_at(left_col, right_col - left_col + 1, &tag);
        for row_idx in first + 1..moved_from {
            self.rows[row_idx].blank_columns(cols.clone(), &tag);
        }
        self.mark_region_changed(first, last);
        self.apply_block_marks(first, &marks);
    }

    /// Exchange the cells of columns `cols` between row `upper` and the row
    /// `lower` below it (see [`Row::swap_columns`]).
    fn swap_row_columns(&mut self, upper: usize, lower: usize, cols: Range<usize>) {
        let (rows, _, _) = self.rows.split_mut();
        let (above, below) = rows.split_at_mut(lower);
        above[upper].swap_columns(&mut below[0], cols);
    }

    /// Mark the rows `[first, last]` dirty and drop their cached flat form.
    fn mark_region_changed(&mut self, first: usize, last: usize) {
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows[first..=last].iter_mut().zip(&mut cache[first..=last]) {
            row.mark_dirty();
            *entry = None;
        }
    }

    /// The record row `source` wrapped with, when a scroll of the columns
    /// `[left_col, right_col]` of the rows ending at `last` takes that text
    /// with it: the column (as [`Buffer::last_wrap_column`] answers it) is one
    /// of those scrolled, and the row below, also scrolled, continues it.
    ///
    /// A column written before the wrap must still hold a cell. One the wrap
    /// left unused need not: the text wrapped after is to its left, and a
    /// reader looks at the column when it needs it.
    fn wrap_record_taken_from(
        &self,
        source: usize,
        last: usize,
        (left_col, right_col): (usize, usize),
    ) -> Option<WrapRecord> {
        if source >= last || self.rows[source + 1].join != RowJoin::ContinueLogicalLine {
            return None;
        }
        let col = self
            .last_wrap_column(source)
            .filter(|col| (left_col..=right_col).contains(col))?;
        let row = &self.rows[source];
        if matches!(row.wrap_record(), WrapRecord::Unused(_)) {
            Some(WrapRecord::Unused(col))
        } else {
            (col < row.stored_cell_count()).then_some(WrapRecord::Column(col))
        }
    }

    /// Give row `dst` of a column-confined scroll the record of the text it
    /// receives from row `source`, or "nothing to attach to" when no row of
    /// the scroll (`None`) or no wrapped text comes to it. A row whose own
    /// column is outside the scrolled ones keeps its record: that text stays.
    ///
    /// A row widened since its wrap stays marked so (see [`Row::wrap_end`]),
    /// and so does one taking the record of such a row.
    ///
    /// Reads the record and line width of `dst` and of `source`, the stored
    /// cell count of `source` and the join of the row below it. So it must run
    /// before any cell of the scroll moves, and before the record of `source`
    /// is itself replaced, which taking the rows in the direction the cells
    /// come from guarantees. The wrap marks (`join`) do not move in such a
    /// scroll.
    pub(in crate::buffer) fn move_wrap_record(
        &mut self,
        dst: usize,
        source: Option<usize>,
        last: usize,
        (left_col, right_col): (usize, usize),
    ) {
        if self
            .last_wrap_column(dst)
            .is_some_and(|col| !(left_col..=right_col).contains(&col))
        {
            return;
        }
        let taken =
            source.and_then(|row| self.wrap_record_taken_from(row, last, (left_col, right_col)));
        let end = self.rows[dst].widened_end().or_else(|| {
            // The column taken is from the narrower text, whichever row it is
            // on.
            taken?;
            self.rows[source?].widened_end()
        });
        self.rows[dst].carry_wrap_record(taken.unwrap_or(WrapRecord::NoCell), end);
    }

    /// Blank, whole and with the erase tag, every wide glyph that straddles a
    /// margin on the rows `[first, last]`: one whose continuation is on
    /// `left_col` (its head just outside) or whose head is on `right_col` (its
    /// continuation just outside). A line move moves only the margin columns,
    /// so it would otherwise leave the outside half without its partner or
    /// carry one half away from the other.
    ///
    /// The sixel and iTerm2 placements over the half outside the margins are
    /// deleted too, one cell at a time: the move changes only that cell there,
    /// so a placement beside it on any other row is left alone. A row with no
    /// straddler costs two cell lookups.
    pub(in crate::buffer) fn blank_margin_straddlers(
        &mut self,
        (first, last): (usize, usize),
        (left_col, right_col): (usize, usize),
    ) {
        let tag = self.erase_tag();
        for row_idx in first..=last {
            let cells = self.rows[row_idx].cells();
            let split_left = left_col > 0 && cells.get(left_col).is_some_and(Cell::is_continuation);
            let split_right = cells.get(right_col + 1).is_some_and(Cell::is_continuation);
            if split_left {
                self.rows[row_idx].erase_cells_at(left_col, 1, &tag);
                self.delete_overwritten_placements(&TouchedCells::band(
                    row_idx..row_idx + 1,
                    left_col - 1..left_col,
                ));
            }
            if split_right {
                self.rows[row_idx].erase_cells_at(right_col, 1, &tag);
                self.delete_overwritten_placements(&TouchedCells::band(
                    row_idx..row_idx + 1,
                    right_col + 1..right_col + 2,
                ));
            }
            if split_left || split_right {
                self.rows.cache_mut()[row_idx] = None;
            }
        }
    }

    /// The block mark each row of `rows` ends up with after a column-confined
    /// scroll of `n` lines, indexed from `rows.0`.
    ///
    /// A one-line shift raises the mark of every row it writes to what the
    /// cells it receives need, and a mark is never lowered. Repeated `n` times,
    /// a row has been written with the margin columns of each of the `n` rows
    /// behind it (in the direction the cells travel from), so its mark is the
    /// highest of theirs. Moving the cells once must reach the same marks, or a
    /// row could carry a block cell its mark says it has not.
    ///
    /// Empty when no row of the region holds a block, as there is then no mark
    /// to raise.
    fn raised_block_marks(
        &self,
        (first, last): (usize, usize),
        (left_col, right_col): (usize, usize),
        n: usize,
        direction: IndexDirection,
    ) -> Vec<RowBlocks> {
        if (first..=last).all(|row_idx| self.rows[row_idx].blocks() == RowBlocks::Absent) {
            return Vec::new();
        }
        let needs: Vec<RowBlocks> = (first..=last)
            .map(|row_idx| {
                let row = &self.rows[row_idx];
                if row.blocks() == RowBlocks::Absent {
                    return RowBlocks::Absent;
                }
                let cells = row.cells();
                let end = (right_col + 1).min(cells.len());
                cells
                    .get(left_col..end)
                    .map_or(RowBlocks::Absent, RowBlocks::of_cells)
            })
            .collect();
        let count = needs.len();
        (0..count)
            .map(|offset| {
                let row_mark = self.rows[first + offset].blocks();
                let sources = match direction {
                    IndexDirection::Up => offset + 1..(offset + n + 1).min(count),
                    IndexDirection::Down => offset.saturating_sub(n)..offset,
                };
                sources.fold(row_mark, |mark, source| mark.max(needs[source]))
            })
            .collect()
    }

    /// Raise the marks of the rows from `first` on to `marks`, which
    /// [`Buffer::raised_block_marks`] computed before the cells moved.
    fn apply_block_marks(&mut self, first: usize, marks: &[RowBlocks]) {
        for (offset, mark) in marks.iter().enumerate() {
            self.rows[first + offset].raise_blocks(*mark);
        }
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
    /// On the primary screen every row above the visible window goes. A text
    /// sizing block that reaches from those rows onto the window is erased
    /// whole first, on the window too. On either screen every placement of
    /// every protocol goes with it, the ones on the visible window included,
    /// and then every image no placement is left for is freed, whether the
    /// client named it or not and whether it was ever placed. Virtual
    /// placements, and the images they keep, stay.
    pub fn erase_scrollback(&mut self) {
        if self.kind == BufferType::Primary {
            self.erase_scrollback_rows();
            // The rows go for good; a view noted before is not an eviction
            // victim to pin at the oldest row.
            self.history_epoch.advance();
            // Only screen rows are left, and they have the screen's width. A
            // line may still be split short on them, which the wrap joins.
            if !self.holds_split_line(0) {
                self.history_width = HistoryWidth::Current;
            }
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
            // A block that reaches from these rows onto the screen goes whole.
            // Dropping only its upper rows would leave lower rows that no
            // copy can give back.
            self.erase_blocks_crossing_seam(visible_start);
            // Each evicted compressed row releases its block's live-row count.
            // Do not clear `self.blocks` here: a compressed block of rows can
            // straddle the visible window (the window can grow over compressed
            // rows, which are only decompressed when read), and its surviving
            // rows still need it.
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

#[cfg(test)]
mod column_scroll_equivalence_tests {
    //! The `n`-line column shift leaves the grid exactly as `n` repeated
    //! one-line shifts do: the same cells and tags, the same row flags and
    //! block marks, the same cleared row caches. The reference below is the
    //! one-line shift as it was before cells moved once.

    use freminal_common::buffer_states::{
        cell_width::WidthSource,
        cursor::StateColors,
        format_tag::FormatTag,
        modes::{declrmm::Declrmm, irm::Irm},
        tchar::TChar,
        text_sizing::{TextScale, TextSizing},
    };
    use freminal_common::colors::TerminalColor;

    use crate::{
        buffer::{Buffer, MulticellBlock, images::TouchedCells},
        cell::Cell,
    };

    /// A small deterministic generator (xorshift64*).
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }

        fn below(&mut self, bound: usize) -> usize {
            usize::try_from(self.next() % u64::try_from(bound).unwrap_or(1)).unwrap_or(0)
        }
    }

    impl Buffer {
        fn reference_one_line_up(
            &mut self,
            first: usize,
            last: usize,
            left_col: usize,
            right_col: usize,
        ) {
            if first > last || last >= self.rows.len() || left_col > right_col {
                return;
            }
            // Delete the sixel and iTerm2 placements that cover a cell of the
            // columns [left_col, right_col] on any of the rows [first, last]:
            // the shift overwrites those cells, and a placement cannot be torn.
            // A glyph across a margin is blanked first, as the real shift does.
            self.blank_margin_straddlers((first, last), (left_col, right_col));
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
                if row.cells().len() < right_col + 1 {
                    let width = row.width();
                    while row.cells().len() < (right_col + 1).min(width) {
                        row.cells_mut_push(Cell::blank_with_tag(FormatTag::default()));
                    }
                }
                for (offset, cell) in src_cells.into_iter().enumerate() {
                    let dst = left_col + offset;
                    if dst <= right_col {
                        row.put_cell(dst, cell);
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
        /// horizontal range.  Used by `insert_lines` / `delete_lines` when the margins
        /// are narrower than the screen.
        fn reference_one_line_down(
            &mut self,
            first: usize,
            last: usize,
            left_col: usize,
            right_col: usize,
        ) {
            if first > last || last >= self.rows.len() || left_col > right_col {
                return;
            }
            // Delete the sixel and iTerm2 placements that cover a cell of the
            // columns [left_col, right_col] on any of the rows [first, last]:
            // the shift overwrites those cells, and a placement cannot be torn.
            // A glyph across a margin is blanked first, as the real shift does.
            self.blank_margin_straddlers((first, last), (left_col, right_col));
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
                if row.cells().len() < right_col + 1 {
                    let width = row.width();
                    while row.cells().len() < (right_col + 1).min(width) {
                        row.cells_mut_push(Cell::blank_with_tag(FormatTag::default()));
                    }
                }
                for (offset, cell) in src_cells.into_iter().enumerate() {
                    let dst = left_col + offset;
                    if dst <= right_col {
                        row.put_cell(dst, cell);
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
    }

    /// A grid built from `seed`: text, wide glyphs, background colours and
    /// blocks of several sizes, with DECLRMM margins. The same seed always
    /// builds the same grid.
    fn grid(seed: u64) -> (Buffer, Rng) {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let width = 6 + rng.below(10);
        let height = 4 + rng.below(8);
        let mut buf = Buffer::new(width, height);
        for row in 0..height {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            if rng.below(3) == 0 {
                buf.current_tag = FormatTag {
                    colors: StateColors::default().with_background_color(TerminalColor::Blue),
                    ..FormatTag::default()
                };
            } else {
                buf.current_tag = FormatTag::default();
            }
            let length = rng.below(width + 1);
            let text: Vec<TChar> = (0..length)
                .map(|_| match rng.below(6) {
                    0 => TChar::from('中'),
                    _ => TChar::Ascii(b'a' + u8::try_from(rng.below(26)).unwrap_or(0)),
                })
                .collect();
            buf.insert_text(&text);
        }
        buf.current_tag = FormatTag::default();
        for _ in 0..rng.below(4) {
            let scale = u8::try_from(1 + rng.below(3)).unwrap_or(1);
            let sizing = TextSizing {
                scale: TextScale::new(scale).expect("a valid scale"),
                ..TextSizing::default()
            };
            let block = MulticellBlock {
                text: TChar::Ascii(b'm'),
                width: 1,
                source: WidthSource::Natural,
            };
            buf.cursor.pos.y = rng.below(height);
            buf.cursor.pos.x = rng.below(width);
            buf.settle_wrap();
            buf.insert_multicells(sizing, &[block], Irm::Replace);
        }
        buf.set_declrmm(Declrmm::Enabled);
        let left = 1 + rng.below(width);
        let right = left + rng.below(width - left + 1);
        buf.set_left_right_margins(left, right);
        // Erase colour for the blanks the shift makes.
        if rng.below(2) == 0 {
            buf.current_tag = FormatTag {
                colors: StateColors::default().with_background_color(TerminalColor::Red),
                ..FormatTag::default()
            };
        }
        (buf, rng)
    }

    /// Everything a column shift can touch, row by row.
    fn state(buf: &Buffer) -> Vec<(Vec<Cell>, bool, String, bool)> {
        buf.rows
            .iter()
            .enumerate()
            .map(|(index, row)| {
                (
                    row.cells().to_vec(),
                    row.dirty,
                    format!("{:?}", row.blocks()),
                    buf.rows.cache()[index].is_none(),
                )
            })
            .collect()
    }

    #[derive(Clone, Copy)]
    enum Way {
        Up,
        Down,
    }

    fn check(seed: u64, way: Way) {
        let (mut fast, mut rng) = grid(seed);
        let (mut slow, _) = grid(seed);
        let rows = fast.rows.len();
        let first = rng.below(rows);
        let last = first + rng.below(rows - first);
        let (left, right) = (fast.scroll_region_left, fast.scroll_region_right);
        let n = rng.below(rows + 3);
        // The shift reads each row's cache flag after clearing, so start both
        // from the same rows with every cache slot filled or both empty.
        match way {
            Way::Up => {
                fast.scroll_slice_up_columns((first, last), (left, right), n);
                for _ in 0..n {
                    slow.reference_one_line_up(first, last, left, right);
                }
            }
            Way::Down => {
                fast.scroll_slice_down_columns((first, last), (left, right), n);
                for _ in 0..n {
                    slow.reference_one_line_down(first, last, left, right);
                }
            }
        }
        assert_eq!(
            state(&fast),
            state(&slow),
            "seed {seed}, rows {first}..={last}, margins {left}..={right}, n {n}"
        );
    }

    #[test]
    fn the_n_line_up_shift_equals_n_one_line_shifts_on_random_grids() {
        for seed in 0..600 {
            check(seed, Way::Up);
        }
    }

    #[test]
    fn the_n_line_down_shift_equals_n_one_line_shifts_on_random_grids() {
        for seed in 0..600 {
            check(seed, Way::Down);
        }
    }

    #[test]
    fn a_shift_by_the_largest_count_equals_a_shift_by_the_region_height() {
        for way in [Way::Up, Way::Down] {
            let (mut fast, mut rng) = grid(11);
            let (mut slow, _) = grid(11);
            let rows = fast.rows.len();
            let first = rng.below(rows - 1);
            let last = first + 1 + rng.below(rows - first - 1);
            let (left, right) = (fast.scroll_region_left, fast.scroll_region_right);
            match way {
                Way::Up => {
                    fast.scroll_slice_up_columns((first, last), (left, right), usize::MAX);
                    for _ in 0..=(last - first) {
                        slow.reference_one_line_up(first, last, left, right);
                    }
                }
                Way::Down => {
                    fast.scroll_slice_down_columns((first, last), (left, right), usize::MAX);
                    for _ in 0..=(last - first) {
                        slow.reference_one_line_down(first, last, left, right);
                    }
                }
            }
            assert_eq!(state(&fast), state(&slow));
        }
    }

    #[test]
    fn a_shift_by_more_than_the_region_blanks_it() {
        let (mut buf, _) = grid(7);
        let rows = buf.rows.len();
        let (left, right) = (buf.scroll_region_left, buf.scroll_region_right);
        buf.scroll_slice_up_columns((0, rows - 1), (left, right), rows + 5);
        for row in &buf.rows {
            for col in left..=right.min(row.cells().len().saturating_sub(1)) {
                assert_eq!(row.cells()[col].tchar(), &TChar::Space);
            }
        }
    }
}

#[cfg(test)]
mod blank_row_join_tests {
    //! A whole-row scroll exposes a blank line, and xterm clears the wrapped
    //! flag of a cleared line (`ScrnClearLines`). The row below the blank must
    //! then start a new logical line instead of continuing it, or a later
    //! reflow merges it into the blank and the blank line vanishes.

    use freminal_common::buffer_states::tchar::TChar;

    use crate::{buffer::Buffer, row::RowJoin};

    /// A 10 by 4 grid: `top`, `mid`, then `0123456789ABCDE` wrapped over rows 2
    /// and 3. The scroll region is rows 1 to 3 (1-based), leaving the continuation
    /// row below it.
    fn wrapped_pair_below_region() -> Buffer {
        let mut buf = Buffer::new(10, 4);
        for (row, text) in [(0, "top"), (1, "mid"), (2, "0123456789ABCDE")] {
            buf.set_cursor_pos(Some(0), Some(row));
            let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
            buf.insert_text(&cells);
        }
        assert_eq!(buf.rows()[3].join, RowJoin::ContinueLogicalLine);
        buf.set_scroll_region(1, 3);
        buf.set_cursor_pos(Some(0), Some(2));
        buf
    }

    fn texts(buf: &Buffer) -> Vec<String> {
        buf.rows()
            .iter()
            .map(|row| {
                (0..buf.terminal_width())
                    .map(|col| {
                        let text = row.resolve_cell(col).into_utf8(buf.clusters());
                        if text.is_empty() {
                            " ".to_owned()
                        } else {
                            text
                        }
                    })
                    .collect::<String>()
                    .trim_end()
                    .to_owned()
            })
            .collect()
    }

    #[test]
    fn insert_line_on_the_bottom_row_keeps_the_blank_line_through_a_reflow() {
        let mut buf = wrapped_pair_below_region();
        buf.insert_lines(1);
        assert_eq!(buf.rows()[3].join, RowJoin::NewLogicalLine);
        buf.set_size(20, 4, 0);
        assert_eq!(texts(&buf), ["top", "mid", "", "ABCDE"]);
    }

    #[test]
    fn delete_line_on_the_bottom_row_keeps_the_blank_line_through_a_reflow() {
        let mut buf = wrapped_pair_below_region();
        buf.delete_lines(1);
        assert_eq!(buf.rows()[3].join, RowJoin::NewLogicalLine);
        buf.set_size(20, 4, 0);
        assert_eq!(texts(&buf), ["top", "mid", "", "ABCDE"]);
    }

    #[test]
    fn scroll_up_leaves_the_row_below_the_exposed_blank_a_new_line() {
        let mut buf = wrapped_pair_below_region();
        buf.scroll_region_up_n(1);
        // The region's top line went into the scrollback and a blank row took
        // its place at the region's bottom, above the row below the region.
        assert_eq!(buf.rows()[3].join, RowJoin::NewLogicalLine);
        assert_eq!(buf.rows()[4].join, RowJoin::NewLogicalLine);
        buf.set_size(20, 4, 0);
        assert_eq!(texts(&buf), ["top", "mid", "0123456789", "", "ABCDE"]);
    }

    #[test]
    fn scroll_down_gives_the_row_below_the_region_the_join_of_the_discarded_bottom_row() {
        // The line that moves into the bottom slot keeps its wrapped flag, so
        // the row below continues it exactly when the discarded row did.
        let mut buf = wrapped_pair_below_region();
        buf.scroll_region_down_n(1);
        assert_eq!(buf.rows()[3].join, RowJoin::NewLogicalLine);

        let mut buf = Buffer::new(10, 4);
        for (row, text) in [(0, "top"), (1, "0123456789ABC"), (3, "tail")] {
            buf.set_cursor_pos(Some(0), Some(row));
            let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
            buf.insert_text(&cells);
        }
        // Rows 1 and 2 are one wrapped line; row 3 is a separate line.
        assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);
        assert_eq!(buf.rows()[3].join, RowJoin::NewLogicalLine);
        buf.set_scroll_region(2, 3);
        buf.scroll_region_down_n(1);
        // The first half of the wrapped line moved into the bottom slot with
        // its flag, ahead of `tail`.
        assert_eq!(buf.rows()[3].join, RowJoin::ContinueLogicalLine);
    }
}

#[cfg(test)]
mod decstbm_default_tests {
    //! `set_scroll_region` defaults: a missing, zero or too-large bottom is the
    //! last line, a zero top is line 1, and a region whose bottom is not below
    //! its top is ignored (xterm `CASE_DECSTBM`).

    use crate::buffer::Buffer;

    const HEIGHT: usize = 24;

    fn buffer_with_cursor_at(row: usize) -> Buffer {
        let mut buf = Buffer::new(80, HEIGHT);
        buf.set_cursor_pos(Some(7), Some(row));
        buf
    }

    #[test]
    fn a_top_with_no_bottom_runs_to_the_last_line_and_homes() {
        let mut buf = buffer_with_cursor_at(10);
        buf.set_scroll_region(5, usize::MAX);
        assert_eq!(buf.scroll_region(), (4, HEIGHT - 1));
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (0, 0));
    }

    #[test]
    fn a_zero_bottom_is_the_last_line() {
        let mut buf = buffer_with_cursor_at(10);
        buf.set_scroll_region(5, 0);
        assert_eq!(buf.scroll_region(), (4, HEIGHT - 1));
    }

    #[test]
    fn a_bottom_past_the_screen_is_the_last_line() {
        let mut buf = buffer_with_cursor_at(10);
        buf.set_scroll_region(5, 999);
        assert_eq!(buf.scroll_region(), (4, HEIGHT - 1));
    }

    #[test]
    fn a_zero_top_is_line_one() {
        let mut buf = buffer_with_cursor_at(10);
        buf.set_scroll_region(0, 10);
        assert_eq!(buf.scroll_region(), (0, 9));
    }

    #[test]
    fn no_parameters_reset_to_the_full_screen_and_home() {
        let mut buf = buffer_with_cursor_at(10);
        buf.set_scroll_region(5, 10);
        buf.set_cursor_pos(Some(7), Some(6));
        buf.set_scroll_region(1, usize::MAX);
        assert_eq!(buf.scroll_region(), (0, HEIGHT - 1));
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (0, 0));
    }

    #[test]
    fn an_inverted_region_changes_neither_the_margins_nor_the_cursor() {
        let mut buf = buffer_with_cursor_at(2);
        buf.set_scroll_region(3, 8);
        buf.set_cursor_pos(Some(7), Some(4));
        let cursor = (buf.cursor().pos.x, buf.cursor().pos.y);

        buf.set_scroll_region(10, 5);

        assert_eq!(buf.scroll_region(), (2, 7));
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), cursor);
    }

    #[test]
    fn a_top_below_the_last_line_is_ignored_not_reset() {
        let mut buf = buffer_with_cursor_at(2);
        buf.set_scroll_region(3, 8);
        buf.set_cursor_pos(Some(7), Some(4));
        let cursor = (buf.cursor().pos.x, buf.cursor().pos.y);

        // Bottom defaults to line 24, which is not below line 30.
        buf.set_scroll_region(30, usize::MAX);

        assert_eq!(buf.scroll_region(), (2, 7));
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), cursor);
    }

    #[test]
    fn a_bottom_equal_to_the_top_is_ignored() {
        let mut buf = buffer_with_cursor_at(2);
        buf.set_scroll_region(5, 5);
        assert_eq!(buf.scroll_region(), (0, HEIGHT - 1));
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (7, 2));
    }
}
