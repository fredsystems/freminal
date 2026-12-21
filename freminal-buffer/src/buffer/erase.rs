// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Erase operations for [`Buffer`].
//!
//! Covers character erase (ECH), line erase (EL 0/1/2), display erase
//! (ED 0/1/2), screen-to-scrollback (ED 22), and scrollback erase (ED 3).
//! Each erase deletes the sixel and iTerm2 placements that cover a cell it
//! takes (see [`Buffer::delete_overwritten_placements`]); kitty placements
//! are touched only by ED 2, ED 3 and ED 22 (which moves those on the screen
//! into the scrollback rather than deleting them).

use freminal_common::buffer_states::{
    buffer_type::BufferType, cursor::StateColors, format_tag::FormatTag, modes::declrmm::Declrmm,
};

use crate::buffer::{Buffer, images::TouchedCells};
use crate::row::{RowJoin, RowOrigin};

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
    /// The left and right margins do not matter, even with DECLRMM active: `n`
    /// cells are erased from the cursor towards the screen edge (the row's
    /// width clamps the count), wherever the cursor is. VT510 ECH works inside
    /// or outside the scrolling margins, and xterm's `ClearRight` has no margin
    /// check.
    ///
    /// Wide-glyph cleanup is delegated to [`Row::erase_cells_at`](crate::row::Row::erase_cells_at).
    pub fn erase_chars(&mut self, n: usize) {
        let row = self.cursor.pos.y;
        let col = self.cursor.pos.x;

        if row >= self.rows.len() {
            // Row doesn't exist yet — nothing to erase.
            return;
        }

        // Delete the sixel and iTerm2 placements over the cells about to be
        // erased.
        self.clear_images_overwritten_by_text(row, col, n);

        let tag = self.erase_tag();
        // A block that meets the erased cells is erased whole, on every row it
        // covers.
        self.erase_blocks_in_range(row, col..col.saturating_add(n), &tag);
        self.rows[row].erase_cells_at(col, n, &tag);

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

    /// Put back left/right margins that were in force earlier, as 0-based
    /// inclusive `(left, right)`, **without** moving the cursor.
    ///
    /// [`Self::set_left_right_margins`] (DECSLRM) homes the cursor, which a
    /// restore must not do. Margins that no longer fit the width (a resize
    /// since they were captured) or are not a valid pair fall back to the full
    /// width, as DECSLRM does for invalid parameters.
    ///
    /// Does nothing unless DECLRMM (`?69`) is enabled: with it off the margins
    /// are full width by construction ([`Self::set_declrmm`]).
    pub const fn restore_left_right_margins(&mut self, left: usize, right: usize) {
        if !matches!(self.declrmm_enabled, Declrmm::Enabled) {
            return;
        }
        if left >= right || right >= self.width {
            self.reset_scroll_region_left_right();
            return;
        }
        self.scroll_region_left = left;
        self.scroll_region_right = right;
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

        // Delete the sixel and iTerm2 placements over the cells about to be
        // erased: the cursor row from the cursor on, and every row below.
        self.delete_overwritten_placements(&TouchedCells::in_rows(
            cursor_y..visible_end,
            cursor_x..usize::MAX,
        ));

        let tag = self.erase_tag();

        // A block that meets the erased cells is erased whole, on the screen
        // rows it covers; its rows in the scrollback stay.
        self.erase_blocks_in_range(cursor_y, cursor_x..self.width, &tag);
        self.erase_blocks_in_screen_rows(cursor_y + 1..visible_end);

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

        // Delete the sixel and iTerm2 placements over the cells about to be
        // erased. The cursor row is erased only up to the cursor, but a
        // placement is deleted whole, so every row up to it counts entirely.
        self.delete_overwritten_placements(&TouchedCells::whole_rows(visible_start..cursor_y + 1));

        let tag = self.erase_tag();

        // A block that meets the erased cells is erased whole, on the screen
        // rows it covers; its rows in the scrollback stay.
        self.erase_blocks_in_range(cursor_y, 0..cursor_x + 1, &tag);
        self.erase_blocks_in_screen_rows(visible_start..cursor_y);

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

        // ED 2 also clears the images: every placement of every protocol that
        // touches the visible window or lies below it goes, and then every
        // image no placement is left for, whether the client named it or not
        // and whether it was ever placed. A placement wholly in the
        // scrollback is untouched, and so is its image. This runs before the
        // rows are blanked: a child of a virtual placement is positioned from
        // the placeholders still on the screen, and blanking them first would
        // leave it with no position to judge.
        self.drop_placements_from(self.rows.number_of(visible_start));
        self.free_images_without_placements();

        // A block meeting the screen is erased whole on its screen rows; its
        // rows in the scrollback stay.
        self.erase_blocks_in_screen_rows(visible_start..visible_end);

        let tag = self.erase_tag();
        for i in visible_start..visible_end.min(self.rows.len()) {
            self.rows[i].clear_with_tag(&tag);
        }
        // Drop OSC 133 command blocks anchored on the rows we just blanked
        // so the duration overlay and gutters don't point at empty rows
        // after `clear`.
        self.drop_command_blocks_in_visible_window(visible_start, visible_end);
        self.debug_assert_invariants();
    }

    /// Push the visible screen into the scrollback, then leave the screen as
    /// ED 2 does (`CSI 22 J`; kitty's misc protocol, "Scrolling the screen
    /// into the scrollback").
    ///
    /// The screen slides up by pushing `height` blank rows, as a line feed at
    /// the bottom does, whatever the scroll region or margins. The old rows
    /// keep their row numbers, so their text, image placements and command
    /// blocks stay where they are and simply become scrollback, and the
    /// scrollback limit evicts the oldest rows as it does for output. The new
    /// screen is then cleared with the erase tag, exactly as ED 2 clears it.
    ///
    /// Image placements follow ED 2's rule for the screen: one that reaches
    /// below the old screen's last row, onto the new screen, is dropped (with
    /// its image, if nothing else uses it). Only placements wholly on the old
    /// screen, or above it, move into the scrollback.
    ///
    /// The cursor keeps its screen position (ED 2 does not move it), so its
    /// row index moves down with the screen. On the alternate screen, which
    /// has no scrollback, this is ED 2.
    pub fn erase_display_to_scrollback(&mut self) {
        if self.kind == BufferType::Alternate || self.height == 0 {
            self.erase_display();
            return;
        }

        // The cursor's row index moves down with the screen: the new screen
        // starts at the current end of the row store, so the cursor keeps its
        // offset from the old screen start. Not taken from `cursor_screen_y`:
        // when fewer rows than the height exist the old screen starts at 0.
        let old_len = self.rows.len();
        let old_start = self.visible_window_start(0);
        let offset_on_screen = self.cursor.pos.y.saturating_sub(old_start);

        for _ in 0..self.height {
            self.push_row(RowOrigin::HardBreak, RowJoin::NewLogicalLine);
        }
        self.cursor.pos.y = old_len + offset_on_screen;

        // Trims the oldest rows past the limit and moves the cursor index
        // back by what it trims. The PTY thread views the live bottom, so the
        // returned scroll offset is always 0.
        let _ = self.enforce_scrollback_limit(0);

        // The ED 2 tail on the new screen. Placements wholly on the old screen
        // end above the new screen's first row, so they and their images
        // survive; one reaching below the old screen is dropped, as ED 2
        // drops it. Command blocks are not dropped, since none is anchored on
        // the new rows and those on the old rows are now scrollback.
        let visible_start = self.visible_window_start(0);
        let visible_end = visible_start + self.height;
        self.drop_placements_from(self.rows.number_of(visible_start));
        self.free_images_without_placements();

        let tag = self.erase_tag();
        for i in visible_start..visible_end.min(self.rows.len()) {
            self.rows[i].clear_with_tag(&tag);
        }
        self.debug_assert_invariants();
    }

    /// Erase from cursor to end of line (EL 0)
    pub fn erase_line_to_end(&mut self) {
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        if cursor_y < self.rows.len() {
            self.delete_overwritten_placements(&TouchedCells::in_rows(
                cursor_y..cursor_y + 1,
                cursor_x..usize::MAX,
            ));

            let tag = self.erase_tag();
            self.erase_blocks_in_range(cursor_y, cursor_x..self.width, &tag);
            self.rows[cursor_y].clear_from(cursor_x, &tag);
        }

        self.debug_assert_invariants();
    }

    /// Erase from beginning of line to cursor (EL 1)
    pub fn erase_line_to_beginning(&mut self) {
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        if cursor_y < self.rows.len() {
            self.delete_overwritten_placements(&TouchedCells::whole_rows(cursor_y..cursor_y + 1));

            let tag = self.erase_tag();
            self.erase_blocks_in_range(cursor_y, 0..cursor_x + 1, &tag);
            self.rows[cursor_y].clear_to(cursor_x + 1, &tag);
        }

        self.debug_assert_invariants();
    }

    /// Erase entire line (EL 2)
    pub fn erase_line(&mut self) {
        let cursor_y = self.cursor.pos.y;

        if cursor_y < self.rows.len() {
            self.delete_overwritten_placements(&TouchedCells::whole_rows(cursor_y..cursor_y + 1));

            let tag = self.erase_tag();
            self.erase_blocks_in_range(cursor_y, 0..self.width, &tag);
            self.rows[cursor_y].clear_with_tag(&tag);
        }

        self.debug_assert_invariants();
    }
}

#[cfg(test)]
mod ech_margin_tests {
    //! ECH ignores the left and right margins: it erases `n` cells from the
    //! cursor towards the screen edge, wherever the cursor is.

    use freminal_common::buffer_states::{
        cell_width::WidthSource,
        modes::{declrmm::Declrmm, irm::Irm},
        tchar::TChar,
        text_sizing::{TextScale, TextSizing},
    };

    use crate::{
        buffer::{Buffer, MulticellBlock},
        cell::CellRole,
    };

    fn put(buf: &mut Buffer, row: usize, text: &str) {
        buf.cursor.pos.y = row;
        buf.cursor.pos.x = 0;
        let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
        buf.insert_text(&cells);
    }

    /// A 10x4 buffer whose rows hold `abcdefghij`, with margins on columns 2
    /// to 5 (`cdef`).
    fn margined_buffer() -> Buffer {
        let mut buf = Buffer::new(10, 4);
        for row in 0..4 {
            put(&mut buf, row, "abcdefghij");
        }
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        buf
    }

    /// Row 0 as text, `.` for a blank.
    fn row_text(buf: &Buffer) -> String {
        (0..buf.width)
            .map(|col| match buf.rows()[0].resolve_cell(col).tchar() {
                TChar::Ascii(byte) => char::from(*byte),
                _ => '.',
            })
            .collect()
    }

    fn erase_at(buf: &mut Buffer, col: usize, n: usize) {
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = col;
        buf.erase_chars(n);
    }

    #[test]
    fn inside_the_margins_the_erase_continues_past_the_right_margin() {
        let mut buf = margined_buffer();
        erase_at(&mut buf, 3, 5);
        assert_eq!(row_text(&buf), "abc.....ij");
    }

    #[test]
    fn left_of_the_left_margin_the_erase_runs_across_the_margins() {
        let mut buf = margined_buffer();
        erase_at(&mut buf, 0, 8);
        assert_eq!(row_text(&buf), "........ij");
    }

    #[test]
    fn right_of_the_right_margin_all_n_cells_are_erased() {
        let mut buf = margined_buffer();
        erase_at(&mut buf, 7, 3);
        assert_eq!(row_text(&buf), "abcdefg...");
    }

    #[test]
    fn the_erase_is_clamped_at_the_screen_edge() {
        let mut buf = margined_buffer();
        erase_at(&mut buf, 8, 100);
        assert_eq!(row_text(&buf), "abcdefgh..");
        let mut buf = margined_buffer();
        erase_at(&mut buf, 4, usize::MAX);
        assert_eq!(row_text(&buf), "abcd......");
    }

    #[test]
    fn a_wide_glyph_cut_by_the_end_of_the_erase_past_the_margin_is_blanked_whole() {
        let mut buf = Buffer::new(10, 4);
        put(&mut buf, 0, "abcdef中xy");
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        // The erase ends on the glyph's continuation (column 7).
        erase_at(&mut buf, 2, 5);
        assert_eq!(row_text(&buf), "ab......xy");
        assert!(
            buf.rows()[0]
                .cells()
                .iter()
                .all(|cell| cell.role() == CellRole::Narrow)
        );
    }

    #[test]
    fn a_block_past_the_right_margin_that_the_erase_reaches_is_erased_whole() {
        let mut buf = Buffer::new(10, 4);
        let sizing = TextSizing {
            scale: TextScale::new(2).expect("a valid scale"),
            ..TextSizing::default()
        };
        let block = MulticellBlock {
            text: TChar::Ascii(b'm'),
            width: 1,
            source: WidthSource::Natural,
        };
        buf.cursor.pos.x = 7;
        buf.insert_multicells(sizing, &[block], Irm::Replace);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        // The block fills columns 7 and 8 of rows 0 and 1.
        assert!(buf.rows()[1].resolve_cell(7).multicell().is_some());
        erase_at(&mut buf, 3, 5);
        for row in 0..2 {
            for col in 7..9 {
                assert_eq!(
                    buf.rows()[row].resolve_cell(col).multicell(),
                    None,
                    "row {row} col {col}"
                );
            }
        }
    }
}
