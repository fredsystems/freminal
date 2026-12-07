// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Erase operations for [`Buffer`].
//!
//! Covers character erase (ECH), line erase (EL 0/1/2), display erase
//! (ED 0/1/2), scrollback erase (ED 3), and the internal helper
//! `collect_and_clear_image_ids_in_rows` that sweeps the sixel and iTerm2
//! images whose cells a bulk clear is about to take. Kitty placements own no
//! cell, so only ED 2 and ED 3 touch them.

use freminal_common::buffer_states::{
    cursor::StateColors, format_tag::FormatTag, modes::declrmm::Declrmm,
};

use crate::buffer::Buffer;

impl Buffer {
    /// The format tag given to cells blanked by an erase (back-colour erase).
    ///
    /// It carries the stored background colour of the current format and
    /// nothing else: no foreground, weight, decoration, blink, reverse flag or
    /// hyperlink. The stored background is used as is, so SGR 7 (reverse video)
    /// does not swap it, as in xterm's `cur_background`. With a default
    /// background the tag is visually default, so rows erased with it stay
    /// sparse.
    ///
    /// Used by ED, EL, ECH, ICH, DCH, the DECLRMM column-confined scroll fills
    /// and [`Self::clear_alternate_screen`]. Whole-row fills (IL, DL, SU, SD
    /// and line feeds) deliberately use the default format instead.
    #[must_use]
    pub(in crate::buffer) fn erase_tag(&self) -> FormatTag {
        FormatTag {
            colors: StateColors::default()
                .with_background_color(self.current_tag.colors.background_color),
            ..FormatTag::default()
        }
    }

    /// Implements ECH – Erase Characters.
    ///
    /// Replaces `n` cells starting at the cursor column with blanks carrying only the
    /// current background colour (`Buffer::erase_tag`).  Cells to the right of the
    /// erased range are **not** shifted.
    /// The cursor does not move.
    ///
    /// When DECLRMM is active, `n` is clamped so the erase never crosses the
    /// right margin.
    ///
    /// Wide-glyph cleanup is delegated to [`Row::erase_cells_at`](crate::row::Row::erase_cells_at).
    pub fn erase_chars(&mut self, n: usize) {
        let row = self.cursor.pos.y;
        let col = self.cursor.pos.x;

        if row >= self.rows.len() {
            // Row doesn't exist yet — nothing to erase.
            return;
        }

        // Clamp erase count to right margin when DECLRMM is active.
        let effective_n = if self.declrmm_enabled == Declrmm::Enabled {
            let max_erase = self.scroll_region_right.saturating_sub(col) + 1;
            n.min(max_erase)
        } else {
            n
        };

        // Sweep the image cells that are about to be erased.
        self.collect_and_clear_image_ids_in_rows(
            row,
            row + 1,
            Some(col),
            Some(col.saturating_add(effective_n)),
        );

        let tag = self.erase_tag();
        self.rows[row].erase_cells_at(col, effective_n, &tag);

        self.debug_assert_invariants();
    }

    /// Return the current scroll region as 0-based inclusive `(top, bottom)`.
    #[must_use]
    pub const fn scroll_region(&self) -> (usize, usize) {
        (self.scroll_region_top, self.scroll_region_bottom)
    }

    /// Reset left/right margins to the full terminal width.
    /// Public so `TerminalHandler` can call it when DECLRMM is reset.
    pub const fn reset_scroll_region_left_right(&mut self) {
        self.scroll_region_left = 0;
        self.scroll_region_right = self.width.saturating_sub(1);
    }

    /// Enable or disable DECLRMM (`?69`).
    ///
    /// When disabled, left/right margins are also reset to full-screen.
    pub fn set_declrmm(&mut self, mode: Declrmm) {
        self.declrmm_enabled = mode;
        if self.declrmm_enabled == Declrmm::Disabled {
            self.reset_scroll_region_left_right();
        }
    }

    /// Returns the current DECLRMM (`?69`) state.
    #[must_use]
    pub const fn is_declrmm_enabled(&self) -> Declrmm {
        self.declrmm_enabled
    }

    /// Set DECSLRM left/right margins (1-based inclusive).
    ///
    /// Only effective when DECLRMM (`?69`) is active; the caller
    /// (`TerminalHandler::handle_set_left_right_margins`) must gate on that flag.
    /// If parameters are invalid, resets to full-width.
    pub fn set_left_right_margins(&mut self, left1: usize, right1: usize) {
        // 0 → treat as 1 (reset)
        if left1 == 0 || right1 == 0 {
            self.reset_scroll_region_left_right();
            self.set_cursor_pos(Some(0), Some(0));
            return;
        }

        let left = left1.saturating_sub(1);
        let right = right1.saturating_sub(1);

        if left >= right || right >= self.width {
            self.reset_scroll_region_left_right();
            self.set_cursor_pos(Some(0), Some(0));
            return;
        }

        self.scroll_region_left = left;
        self.scroll_region_right = right;

        // DECSLRM homes the cursor to (col 0, row 0) — just like DECSTBM.
        self.set_cursor_pos(Some(0), Some(0));
    }

    /// Return the current left/right margins as 0-based inclusive `(left, right)`.
    #[must_use]
    pub const fn left_right_margins(&self) -> (usize, usize) {
        (self.scroll_region_left, self.scroll_region_right)
    }

    /// Erase from cursor to end of display (ED 0)
    pub fn erase_to_end_of_display(&mut self) {
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        // PTY always operates at live bottom (scroll_offset = 0)
        let visible_start = self.visible_window_start(0);
        let visible_end = visible_start + self.height;

        // Sweep the image cells that are about to be erased (clears the
        // images buffer-wide and decrements image_cell_count for them).
        self.collect_and_clear_image_ids_in_rows(cursor_y, visible_end, Some(cursor_x), None);

        let tag = self.erase_tag();

        // Clear from cursor to end of current row
        if cursor_y < self.rows.len() {
            self.rows[cursor_y].clear_from(cursor_x, &tag);
        }

        // Clear all rows below cursor in the visible window
        for i in (cursor_y + 1)..visible_end.min(self.rows.len()) {
            self.rows[i].clear_with_tag(&tag);
        }

        self.debug_assert_invariants();
    }

    /// Erase from beginning of display to cursor (ED 1)
    pub fn erase_to_beginning_of_display(&mut self) {
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        // PTY always operates at live bottom (scroll_offset = 0)
        let visible_start = self.visible_window_start(0);

        // Sweep the image cells that are about to be erased (clears the
        // images buffer-wide and decrements image_cell_count for them).
        // First row being erased starts at col 0; the cursor row is erased
        // from col 0..=cursor_x.  For simplicity, sweep the entire row range.
        self.collect_and_clear_image_ids_in_rows(visible_start, cursor_y + 1, None, None);

        let tag = self.erase_tag();

        // Clear all rows above cursor in the visible window
        for i in visible_start..cursor_y.min(self.rows.len()) {
            self.rows[i].clear_with_tag(&tag);
        }

        // Clear from beginning of current row to cursor
        if cursor_y < self.rows.len() {
            self.rows[cursor_y].clear_to(cursor_x + 1, &tag);
        }

        self.debug_assert_invariants();
    }

    /// Erase entire display (ED 2)
    pub fn erase_display(&mut self) {
        // PTY always operates at live bottom (scroll_offset = 0)
        let visible_start = self.visible_window_start(0);
        let visible_end = visible_start + self.height;

        // Sweep the image cells that are about to be erased (clears the
        // images buffer-wide and decrements image_cell_count for them).
        self.collect_and_clear_image_ids_in_rows(visible_start, visible_end, None, None);

        let tag = self.erase_tag();
        for i in visible_start..visible_end.min(self.rows.len()) {
            self.rows[i].clear_with_tag(&tag);
        }

        // ED 2 also clears the images: every placement that touches the
        // visible window or lies below it goes, and then every image no
        // placement is left for, whether the client named it or not and
        // whether it was ever placed. A placement wholly in the scrollback
        // is untouched, and so is its image.
        self.drop_placements_from(self.rows.number_of(visible_start));
        self.free_images_without_placements();
        // Drop OSC 133 command blocks anchored on the rows we just blanked
        // so the duration overlay and gutters don't point at empty rows
        // after `clear`.
        self.drop_command_blocks_in_visible_window(visible_start, visible_end);
        self.debug_assert_invariants();
    }

    /// Erase from cursor to end of line (EL 0)
    pub fn erase_line_to_end(&mut self) {
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        if cursor_y < self.rows.len() {
            // Sweep the image cells that are about to be erased.
            self.collect_and_clear_image_ids_in_rows(cursor_y, cursor_y + 1, Some(cursor_x), None);

            let tag = self.erase_tag();
            self.rows[cursor_y].clear_from(cursor_x, &tag);
        }

        self.debug_assert_invariants();
    }

    /// Erase from beginning of line to cursor (EL 1)
    pub fn erase_line_to_beginning(&mut self) {
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        if cursor_y < self.rows.len() {
            // Sweep the image cells that are about to be erased.
            self.collect_and_clear_image_ids_in_rows(cursor_y, cursor_y + 1, None, None);

            let tag = self.erase_tag();
            self.rows[cursor_y].clear_to(cursor_x + 1, &tag);
        }

        self.debug_assert_invariants();
    }

    /// Erase entire line (EL 2)
    pub fn erase_line(&mut self) {
        let cursor_y = self.cursor.pos.y;

        if cursor_y < self.rows.len() {
            // Sweep the image cells that are about to be erased.
            self.collect_and_clear_image_ids_in_rows(cursor_y, cursor_y + 1, None, None);

            let tag = self.erase_tag();
            self.rows[cursor_y].clear_with_tag(&tag);
        }

        self.debug_assert_invariants();
    }

    /// Scan rows in `[row_start..row_end)` for image cells and clear every
    /// cell of each found image across the entire buffer.
    ///
    /// If `start_col` is `Some(col)`, only cells from `col..` on the first
    /// row (or single row) are scanned.  If `end_col` is `Some(ec)`, only
    /// cells up to (exclusive) `ec` are scanned on the first row.  If
    /// `None`, scanning goes to the end of the row.
    ///
    /// For rows after the first (when `row_end - row_start > 1`), all cells
    /// are always scanned.
    ///
    /// This is a no-op when no image cells are present.
    pub(in crate::buffer) fn collect_and_clear_image_ids_in_rows(
        &mut self,
        row_start: usize,
        row_end: usize,
        start_col: Option<usize>,
        end_col: Option<usize>,
    ) {
        let end = row_end.min(self.rows.len());
        if row_start >= end {
            return;
        }

        // Collect the unique image IDs of the targeted cells. A kitty
        // placement owns no cell, so none is found here.
        let mut ids_to_clear: Vec<u64> = Vec::new();
        for (idx, row) in self.rows[row_start..end].iter().enumerate() {
            let cells = row.cells();
            let skip = if idx == 0 {
                start_col.unwrap_or(0).min(cells.len())
            } else {
                0
            };
            let limit = if idx == 0 {
                end_col.unwrap_or(cells.len()).min(cells.len())
            } else {
                cells.len()
            };
            if skip >= limit {
                continue;
            }
            for cell in &cells[skip..limit] {
                if let Some(placement) = cell.image_placement() {
                    let id = placement.image_id;
                    if !ids_to_clear.contains(&id) {
                        ids_to_clear.push(id);
                    }
                }
            }
        }

        // Clear all cells of each affected image buffer-wide.
        for id in ids_to_clear {
            self.clear_image_placements_by_id(id);
        }
    }
}
