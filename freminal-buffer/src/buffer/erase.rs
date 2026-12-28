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
//!
//! ECH, the line erases and the display erases also end the soft wrap of the
//! rows they erase: the row below each starts a new logical line
//! (`Buffer::end_wrap_of`). The cursor row of EL 1 and ED 1 is the exception:
//! its wrap ends only when the erase leaves no text anywhere on the row. So is
//! the cursor row of EL 0: its wrap ends when the erase starts at column 0 or
//! erases text, except over a gap that the wide glyph or text sizing block
//! starting the next row did not fit in. Text there is the wrapped line's own:
//! what stands from the first column blanked to the column the row wrapped at,
//! a lower row of a text sizing block excepted. Only
//! the rows a sequence clears itself lose their wraps: a tall block is erased
//! on every row it covers, and the wraps of the other rows stay. An erase of the
//! whole screen (ED 2, ED 0 from the top left, ED 1 from the bottom right) also
//! starts a new line on the first screen row. See `DESIGN_DECISIONS.md`, "An
//! Erase Ends a Soft Wrap".

use freminal_common::buffer_states::{
    buffer_type::BufferType, cursor::StateColors, format_tag::FormatTag, modes::declrmm::Declrmm,
    wrap_gap::wrap_gap_joins,
};

use crate::buffer::{Buffer, images::TouchedCells, selection_unit::wrapped_head_of};
use crate::row::{Row, RowBlocks, RowJoin, RowOrigin};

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
    ///
    /// Any erase ends the row's soft wrap, even one that does not reach the
    /// last column, as xterm's `ClearRight` does.
    pub fn erase_chars(&mut self, n: usize) {
        let row = self.cursor.pos.y;
        let col = self.cursor.pos.x;

        // A cursor holding a pending wrap is on the last column, which is
        // erased like any other, and with the right part cleared the line
        // cannot be wrapping (xterm `ClearRight` ends in `ResetWrap`).
        self.settle_wrap();

        if row >= self.rows.len() || n == 0 {
            // Row doesn't exist yet, or no cell is erased.
            return;
        }

        // Delete the sixel and iTerm2 placements over the cells about to be
        // erased.
        let touched = self.glyph_aligned_span(row, col..col.saturating_add(n));
        self.clear_images_overwritten_by_text(row, touched.start, touched.len());

        let tag = self.erase_tag();
        // A block that meets the erased cells is erased whole, on every row it
        // covers.
        self.erase_blocks_in_range(row, col..col.saturating_add(n), &tag);
        self.rows[row].erase_cells_at(col, n, &tag);
        self.end_wrap_of(row);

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
    ///
    /// Follows xterm's `CASE_ANSI_SC` (`charproc.c`): a left of 0 is 1, and a
    /// right of 0 or past the width is the width, so `usize::MAX` means "the
    /// right edge". Only when the right margin is then greater than the left
    /// are the margins set and the cursor homed (with the current origin
    /// mode, as DECSTBM does); otherwise nothing changes and the cursor stays.
    pub fn set_left_right_margins(&mut self, left1: usize, right1: usize) {
        let left = left1.max(1);
        let right = if right1 == 0 || right1 > self.width {
            self.width
        } else {
            right1
        };

        if right > left {
            self.scroll_region_left = left - 1;
            self.scroll_region_right = right - 1;
            self.set_cursor_pos(Some(0), Some(0));
        }
    }

    /// Put back left/right margins that were in force earlier, as 0-based
    /// inclusive `(left, right)`, **without** moving the cursor.
    ///
    /// [`Self::set_left_right_margins`] (DECSLRM) homes the cursor, which a
    /// restore must not do. Margins that no longer fit the width (a resize
    /// since they were captured) or are not a valid pair fall back to the full
    /// width; this fallback exists only for a restore, DECSLRM itself ignores
    /// an invalid pair.
    ///
    /// Does nothing unless DECLRMM (`?69`) is enabled: with it off the margins
    /// are full width by construction ([`Self::set_declrmm`]).
    pub const fn restore_left_right_margins(&mut self, left: usize, right: usize) {
        if !matches!(self.declrmm_enabled, Declrmm::Enabled) {
            return;
        }
        if left >= right || right >= self.width {
            self.reset_scroll_region_left_right();
        } else {
            self.scroll_region_left = left;
            self.scroll_region_right = right;
        }
    }

    /// Return the current left/right margins as 0-based inclusive `(left, right)`.
    #[must_use]
    pub const fn left_right_margins(&self) -> (usize, usize) {
        (self.scroll_region_left, self.scroll_region_right)
    }

    /// Erase from cursor to end of display (ED 0). Settles a pending wrap (xterm
    /// `ClearBelow` starts with `ClearRight`).
    ///
    /// Ends the soft wrap of the cursor row and of every screen row below. With
    /// the cursor at the top left of the screen this clears the whole screen
    /// (xterm's `do_erase_display` turns it into ED 2), so the first screen row
    /// also starts a new line, as [`Self::erase_display`] explains.
    pub fn erase_to_end_of_display(&mut self) {
        self.settle_wrap();
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        // PTY always operates at live bottom (scroll_offset = 0)
        let visible_start = self.visible_window_start(0);
        let visible_end = visible_start + self.height;

        // Delete the sixel and iTerm2 placements over the cells about to be
        // erased: the cursor row from the cursor on, and every row below.
        let first_col = self.glyph_aligned_span(cursor_y, cursor_x..cursor_x).start;
        self.delete_overwritten_placements(&TouchedCells::in_rows(
            cursor_y..visible_end,
            first_col..usize::MAX,
        ));

        let tag = self.erase_tag();

        // A block that meets the erased cells is erased whole, on every row it
        // covers, rows in the scrollback included.
        self.erase_blocks_in_range(cursor_y, cursor_x..self.width, &tag);
        self.erase_blocks_in_screen_rows(cursor_y + 1..visible_end);

        // Clear from cursor to end of current row
        if cursor_y < self.rows.len() {
            self.rows[cursor_y].clear_from(cursor_x, &tag);
        }
        // Before the rows below are cleared: while the next one still says it
        // was wrapped onto, ending the wrap also drops the wrap column.
        self.end_wrap_of(cursor_y);

        // Clear all rows below cursor in the visible window, each of which
        // continues an erased row.
        for i in (cursor_y + 1)..visible_end.min(self.rows.len()) {
            self.rows[i].clear_with_tag_as_new_line(&tag);
        }

        if cursor_y == visible_start && cursor_x == 0 {
            self.start_new_line_at(visible_start);
        }

        self.debug_assert_invariants();
    }

    /// Erase from beginning of display to cursor (ED 1).
    ///
    /// Keeps a pending wrap (xterm `ClearAbove` calls only `ClearLeft`), except
    /// with the cursor on the screen's last column of its last row, where
    /// xterm's `do_erase_display` turns ED 1 into ED 2 (`ClearScreen`), which
    /// settles it.
    ///
    /// Ends the soft wrap of every screen row above the cursor, so the cursor
    /// row starts a new line when a cleared row is above it. The cursor row's
    /// own wrap follows EL 1 ([`Self::erase_line_to_beginning`]). In the ED 2
    /// case the first screen row also starts a new line, as
    /// [`Self::erase_display`] explains.
    pub fn erase_to_beginning_of_display(&mut self) {
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;
        let clears_screen = self.is_cursor_on_last_screen_row() && cursor_x + 1 >= self.width;
        if clears_screen {
            self.settle_wrap();
        }

        // PTY always operates at live bottom (scroll_offset = 0)
        let visible_start = self.visible_window_start(0);

        // Delete the sixel and iTerm2 placements over the cells about to be
        // erased. The cursor row is erased only up to the cursor, but a
        // placement is deleted whole, so every row up to it counts entirely.
        self.delete_overwritten_placements(&TouchedCells::whole_rows(visible_start..cursor_y + 1));

        let tag = self.erase_tag();

        // A block that meets the erased cells is erased whole, on every row it
        // covers, rows in the scrollback included.
        self.erase_blocks_in_range(cursor_y, 0..cursor_x + 1, &tag);
        self.erase_blocks_in_screen_rows(visible_start..cursor_y);

        // Clear all rows above cursor in the visible window. The first keeps
        // its own mark, since the row above it is not erased; each of the
        // others continues an erased row.
        let above_end = cursor_y.min(self.rows.len());
        if visible_start < above_end {
            self.rows[visible_start].clear_with_tag(&tag);
        }
        for i in (visible_start + 1)..above_end {
            self.rows[i].clear_with_tag_as_new_line(&tag);
        }

        // Clear from beginning of current row to cursor
        if cursor_y < self.rows.len() {
            self.rows[cursor_y].clear_to(cursor_x + 1, &tag);
        }

        if clears_screen {
            self.start_new_line_at(visible_start);
        }
        // The cursor row no longer continues anything when a row above it was
        // cleared.
        if visible_start < cursor_y {
            self.start_new_line_at(cursor_y);
        }
        self.end_wrap_if_left_blank(cursor_y);

        self.debug_assert_invariants();
    }

    /// Erase entire display (ED 2). Settles a pending wrap (xterm
    /// `ClearScreen` calls `ResetWrap`).
    ///
    /// Ends the soft wrap of every screen row, and the first screen row starts
    /// a new line. On the primary screen that ends the wrap of the last
    /// scrollback row, which xterm does not do: a prompt printed after a clear
    /// would otherwise continue old output, and widening would join them. tmux
    /// ends that wrap too when it clears in place. See `DESIGN_DECISIONS.md`,
    /// "An Erase Ends a Soft Wrap".
    pub fn erase_display(&mut self) {
        self.settle_wrap();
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

        // A block meeting the screen is erased whole, on every row it covers,
        // rows in the scrollback included.
        self.erase_blocks_in_screen_rows(visible_start..visible_end);

        let tag = self.erase_tag();
        // The first screen row has a predecessor in the scrollback, whose wrap
        // column goes with the wrap.
        self.start_new_line_at(visible_start);
        for i in visible_start..visible_end.min(self.rows.len()) {
            self.rows[i].clear_with_tag_as_new_line(&tag);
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
        self.settle_wrap();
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

    /// The first column EL 0 blanks on row `row` with the cursor on column
    /// `col`: a wide glyph or a text sizing block under the cursor is blanked
    /// whole, so it can lie left of the cursor.
    ///
    /// `glyph_start` is where `glyph_aligned_span` puts the start of the glyph
    /// at `col`, which the caller already has.
    fn start_of_erase_to_end(&self, row: usize, col: usize, glyph_start: usize) -> usize {
        let block_start = self
            .rows
            .get(row)
            .filter(|cells| cells.blocks() != RowBlocks::Absent)
            .and_then(|cells| cells.resolve_cell(col).multicell())
            .map_or(col, |block| col.saturating_sub(usize::from(block.dx())));
        glyph_start.min(block_start)
    }

    /// Whether EL 0 erasing text on row `row`, from column `first` to the
    /// column `wrapped_at` that the row wrapped at, leaves the row's wrap in
    /// place all the same: it blanks fewer columns than the wide glyph or text
    /// sizing block starting the next row needs. A shell clears the column
    /// such a character did not fit in before printing it on the next row,
    /// and a gap can still hold text from before the line wrapped. The rule
    /// goes by the number of columns alone, and cannot tell that old text from
    /// the line's own.
    ///
    /// Ask only when there was text to erase, so `first` is not past
    /// `wrapped_at`, and `first` is not column 0: an erase from there leaves
    /// nothing of the line.
    fn erase_to_end_keeps_wrap(&self, row: usize, first: usize, wrapped_at: usize) -> bool {
        self.rows.get(row.saturating_add(1)).is_some_and(|below| {
            let blanked = wrapped_at.saturating_add(1).saturating_sub(first);
            self.gap_fits_head_of(below, blanked)
        })
    }

    /// Whether `blanked` columns are a gap that the character starting `below`
    /// could not fit in ([`wrap_gap_joins`]).
    ///
    /// That character is looked for in two places. It is normally the first
    /// text of the row's line, wherever the margins it wrapped under have
    /// since gone. Unrelated text can stand left of a left margin, though, so
    /// while DECLRMM is on the cell at the left margin is tried as well.
    /// Nothing records the column the character landed on. With the margins
    /// turned off, reset or changed since the wrap, and other text left of
    /// that column, the character is not found and the wrap ends.
    fn gap_fits_head_of(&self, below: &Row, blanked: usize) -> bool {
        // Column 0 without DECLRMM, where a head is also the first text.
        let at_margin = below.resolve_cell(self.base_wrap_bounds().1);
        below
            .first_line_text_cell()
            .into_iter()
            .chain([&at_margin])
            .any(|cell| wrap_gap_joins(blanked, wrapped_head_of(cell.role())))
    }

    /// Erase from cursor to end of line (EL 0). Settles a pending wrap (xterm
    /// `ClearRight` ends in `ResetWrap`).
    ///
    /// Ends the row's soft wrap if the erase starts at column 0, or if it
    /// erases text of the line that wrapped: some cell from the first column
    /// blanked to the column the row wrapped at (`Buffer::wrapped_column`) is
    /// neither an ordinary blank nor part of a text sizing block's lower row.
    /// Cells right of that column are left over from something else, and a
    /// lower row belongs to the line its block starts on. Text erased past
    /// column 0 still leaves the wrap where the columns blanked, counted to
    /// that column, are fewer than the character starting the next row needs
    /// (`Buffer::erase_to_end_keeps_wrap`).
    pub fn erase_line_to_end(&mut self) {
        self.settle_wrap();
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        if cursor_y < self.rows.len() {
            let first_col = self.glyph_aligned_span(cursor_y, cursor_x..cursor_x).start;
            self.delete_overwritten_placements(&TouchedCells::in_rows(
                cursor_y..cursor_y + 1,
                first_col..usize::MAX,
            ));
            // Most rows do not wrap, and then there is no wrap to judge or end.
            // It is judged while the cells still say what the erase takes.
            let ends_wrap = self
                .rows
                .get(cursor_y + 1)
                .is_some_and(|below| below.join == RowJoin::ContinueLogicalLine)
                && {
                    let first = self.start_of_erase_to_end(cursor_y, cursor_x, first_col);
                    first == 0 || {
                        let wrapped_at = self.wrapped_column(cursor_y);
                        self.rows[cursor_y].holds_line_text_in(first..=wrapped_at)
                            && !self.erase_to_end_keeps_wrap(cursor_y, first, wrapped_at)
                    }
                };

            let tag = self.erase_tag();
            self.erase_blocks_in_range(cursor_y, cursor_x..self.width, &tag);
            self.rows[cursor_y].clear_from(cursor_x, &tag);
            if ends_wrap {
                self.end_wrap_of(cursor_y);
            }
        }

        self.debug_assert_invariants();
    }

    /// End the soft wrap of row `row`, after EL 1 or ED 1 has erased its
    /// start, when the erase has left no text anywhere on it. With any left,
    /// the line that wrapped is still there.
    ///
    /// Most rows do not wrap, so that is asked first and their cells are not
    /// read.
    fn end_wrap_if_left_blank(&mut self, row: usize) {
        let wraps = self
            .rows
            .get(row.saturating_add(1))
            .is_some_and(|below| below.join == RowJoin::ContinueLogicalLine);
        if wraps && self.rows.get(row).is_some_and(Row::holds_no_text) {
            self.end_wrap_of(row);
        }
    }

    /// Erase from beginning of line to cursor (EL 1). Keeps a pending wrap
    /// (xterm `ClearLeft` does not call `ResetWrap`). Ends the row's soft wrap
    /// only when the erase leaves no text anywhere on the row.
    pub fn erase_line_to_beginning(&mut self) {
        let cursor_y = self.cursor.pos.y;
        let cursor_x = self.cursor.pos.x;

        if cursor_y < self.rows.len() {
            self.delete_overwritten_placements(&TouchedCells::whole_rows(cursor_y..cursor_y + 1));

            let tag = self.erase_tag();
            self.erase_blocks_in_range(cursor_y, 0..cursor_x + 1, &tag);
            self.rows[cursor_y].clear_to(cursor_x + 1, &tag);
            self.end_wrap_if_left_blank(cursor_y);
        }

        self.debug_assert_invariants();
    }

    /// Erase entire line (EL 2). Keeps a pending wrap (xterm `ClearLine` does not
    /// call `ResetWrap`).
    ///
    /// Ends the row's soft wrap, which xterm does not: xterm keeps its wrap
    /// flag here, but never rewraps a line on a resize, so the flag cannot
    /// paste unrelated lines together there. See `DESIGN_DECISIONS.md`, "An
    /// Erase Ends a Soft Wrap".
    pub fn erase_line(&mut self) {
        let cursor_y = self.cursor.pos.y;

        if cursor_y < self.rows.len() {
            self.delete_overwritten_placements(&TouchedCells::whole_rows(cursor_y..cursor_y + 1));

            let tag = self.erase_tag();
            self.erase_blocks_in_range(cursor_y, 0..self.width, &tag);
            self.rows[cursor_y].clear_with_tag(&tag);
            self.end_wrap_of(cursor_y);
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

#[cfg(test)]
mod wide_glyph_edge_tests {
    //! ECH, EL and ED blank a wide glyph whole when the cursor or the end of the
    //! erase meets one of its halves, and delete the placements over the whole
    //! blanked glyph.

    use std::sync::Arc;

    use freminal_common::{
        buffer_states::{
            cursor::StateColors, format_tag::FormatTag, kitty_graphics::ImageUsageHint,
            tchar::TChar,
        },
        colors::TerminalColor,
    };

    use crate::{
        buffer::{Buffer, images::native_size},
        cell::CellRole,
        image_store::{
            AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id,
            next_placement_instance_id,
        },
    };

    /// `a中b` on row 0 of a 10x4 buffer: `a` at 0, `中` at 1 and 2, `b` at 3.
    fn glyph_buffer() -> Buffer {
        let mut buf = Buffer::new(10, 4);
        let cells: Vec<TChar> = "a中b".chars().map(TChar::from).collect();
        buf.insert_text(&cells);
        buf
    }

    /// The first four cells of row 0 by role: `n`, `H`, `C`, `M` (multicell).
    fn roles(buf: &Buffer) -> String {
        (0..4)
            .map(|col| match buf.rows()[0].resolve_cell(col).role() {
                CellRole::Narrow => 'n',
                CellRole::WideHead => 'H',
                CellRole::WideContinuation => 'C',
                CellRole::Multicell(_) => 'M',
            })
            .collect()
    }

    fn text(buf: &Buffer) -> String {
        (0..4)
            .map(|col| match buf.rows()[0].resolve_cell(col).tchar() {
                TChar::Ascii(byte) if *byte != b' ' => char::from(*byte),
                _ => '.',
            })
            .collect()
    }

    fn cursor_at(buf: &mut Buffer, x: usize) {
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = x;
    }

    #[test]
    fn ech_on_a_continuation_blanks_the_whole_glyph() {
        let mut buf = glyph_buffer();
        assert_eq!(roles(&buf), "nHCn");
        cursor_at(&mut buf, 2);
        buf.erase_chars(1);
        assert_eq!(roles(&buf), "nnnn");
        assert_eq!(text(&buf), "a..b");
    }

    #[test]
    fn el_0_on_a_continuation_blanks_the_whole_glyph() {
        let mut buf = glyph_buffer();
        cursor_at(&mut buf, 2);
        buf.erase_line_to_end();
        assert_eq!(roles(&buf), "nnnn");
        assert_eq!(text(&buf), "a...");
    }

    #[test]
    fn ed_0_on_a_continuation_blanks_the_whole_glyph() {
        let mut buf = glyph_buffer();
        cursor_at(&mut buf, 2);
        buf.erase_to_end_of_display();
        assert_eq!(roles(&buf), "nnnn");
        assert_eq!(text(&buf), "a...");
    }

    #[test]
    fn el_1_on_a_head_blanks_the_whole_glyph() {
        let mut buf = glyph_buffer();
        cursor_at(&mut buf, 1);
        buf.erase_line_to_beginning();
        assert_eq!(roles(&buf), "nnnn");
        assert_eq!(text(&buf), "...b");
    }

    #[test]
    fn ed_1_on_a_head_blanks_the_whole_glyph() {
        let mut buf = glyph_buffer();
        cursor_at(&mut buf, 1);
        buf.erase_to_beginning_of_display();
        assert_eq!(roles(&buf), "nnnn");
        assert_eq!(text(&buf), "...b");
    }

    #[test]
    fn widened_blanks_carry_the_current_background() {
        let red = FormatTag {
            colors: StateColors::default().with_background_color(TerminalColor::Red),
            ..FormatTag::default()
        };
        for col_and_erase in [0, 1, 2] {
            let mut buf = glyph_buffer();
            buf.current_tag.colors = red.colors;
            match col_and_erase {
                0 => {
                    cursor_at(&mut buf, 2);
                    buf.erase_chars(1);
                }
                1 => {
                    cursor_at(&mut buf, 2);
                    buf.erase_line_to_end();
                }
                _ => {
                    cursor_at(&mut buf, 1);
                    buf.erase_line_to_beginning();
                }
            }
            // Columns 1 and 2 are the glyph's two halves.
            for col in 1..3 {
                let cell = buf.rows()[0].resolve_cell(col);
                assert_eq!(cell.role(), CellRole::Narrow, "case {col_and_erase}");
                assert_eq!(*cell.tag(), red, "case {col_and_erase} column {col}");
            }
        }
    }

    /// A one-cell sixel image over column `col` of row 0, with `a中b` stored
    /// in the row beneath it.
    ///
    /// Placing an image blanks the cells it covers and a text write deletes
    /// the placements it lands on, so the glyph is stored straight into the row
    /// after the image is placed.
    fn glyph_under_placement(col: usize) -> (Buffer, u64) {
        let mut buf = Buffer::new(10, 4);
        let id = place_at(&mut buf, col);
        let cells: Vec<TChar> = "a中b".chars().map(TChar::from).collect();
        buf.rows[0].insert_text(0, &cells, &FormatTag::default());
        assert_eq!(roles(&buf), "nHCn");
        assert!(is_placed(&buf, id));
        (buf, id)
    }

    /// Place a one-cell sixel image at row 0, column `col`.
    fn place_at(buf: &mut Buffer, col: usize) -> u64 {
        let image = InlineImage {
            id: next_image_id(),
            pixels: Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: 8,
            height_px: 16,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        };
        let id = image.id;
        buf.image_store_mut().insert(image);
        buf.place_image_at(
            id,
            0,
            col,
            native_size(1, 1),
            ImageProtocol::Sixel,
            None,
            None,
            0,
            None,
            next_placement_instance_id(),
            None,
        );
        id
    }

    fn is_placed(buf: &Buffer, id: u64) -> bool {
        buf.placements().iter().any(|p| p.key.image_id == id)
    }

    #[test]
    fn a_placement_over_the_blanked_head_is_deleted_by_ech_from_the_continuation() {
        let (mut buf, id) = glyph_under_placement(1);
        cursor_at(&mut buf, 2);
        buf.erase_chars(1);
        assert!(!is_placed(&buf, id));
    }

    #[test]
    fn a_placement_over_the_blanked_head_is_deleted_by_el_0_from_the_continuation() {
        let (mut buf, id) = glyph_under_placement(1);
        cursor_at(&mut buf, 2);
        buf.erase_line_to_end();
        assert!(!is_placed(&buf, id));
    }

    #[test]
    fn a_placement_over_the_blanked_head_is_deleted_by_ed_0_from_the_continuation() {
        let (mut buf, id) = glyph_under_placement(1);
        cursor_at(&mut buf, 2);
        buf.erase_to_end_of_display();
        assert!(!is_placed(&buf, id));
    }

    #[test]
    fn ech_of_zero_cells_on_a_continuation_leaves_the_placement_and_row() {
        let (mut buf, id) = glyph_under_placement(1);
        cursor_at(&mut buf, 2);
        buf.erase_chars(0);
        assert!(is_placed(&buf, id));
        assert_eq!(roles(&buf), "nHCn");
        assert_eq!(buf.rows()[0].resolve_cell(1).tchar(), &TChar::from('中'));
    }

    #[test]
    fn a_placement_left_of_the_blanked_glyph_survives() {
        let (mut buf, id) = glyph_under_placement(0);
        cursor_at(&mut buf, 2);
        buf.erase_chars(1);
        assert!(is_placed(&buf, id));
    }
}
