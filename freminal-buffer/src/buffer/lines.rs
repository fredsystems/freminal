// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Line feed, cursor movement, and line manipulation operations for [`Buffer`].
//!
//! Covers backspace (`handle_backspace`, `reverse_wrap_up`), line feed
//! variants (`handle_lf`, `handle_ind`, `handle_nel`, `handle_ri`), screen
//! alignment test (`screen_alignment_test`), and insert/delete line/character
//! operations (`insert_lines`, `delete_lines`, `insert_spaces`, `delete_chars`).

use freminal_common::buffer_states::{
    buffer_type::BufferType,
    modes::{
        decawm::Decawm, declrmm::Declrmm, lnm::Lnm, reverse_wrap_around::ReverseWrapAround,
        xt_rev_wrap2::XtRevWrap2,
    },
};

use crate::row::{Row, RowJoin, RowOrigin};

use crate::buffer::{
    Buffer,
    images::{IndexDirection, TouchedCells},
};

impl Buffer {
    /// A blank hard-break row for a line feed that needs one, backed by the
    /// row store's spare cell vector.
    ///
    /// In steady state at a full scrollback each line feed evicts a row and
    /// creates one; reusing the evicted row's allocation avoids an
    /// allocate/free pair per line. The row is otherwise identical to
    /// `Row::new_with_origin(width, HardBreak, NewLogicalLine)`: empty, dirty,
    /// default width attribute.
    fn new_line_feed_row(&mut self) -> Row {
        Row::from_cells(
            self.width,
            RowOrigin::HardBreak,
            RowJoin::NewLogicalLine,
            self.rows.take_spare(),
        )
    }

    /// Handle ANSI Backspace (BS, 0x08).
    ///
    /// Semantics (ECMA-48, VT100):
    /// - Move cursor left by one cell.
    /// - If the cursor is in the pending-wrap state (`cursor.pos.x == self.width`,
    ///   i.e. just wrote into the last column), BS treats the cursor as if it were
    ///   at `self.width - 1` (the last visible column) before subtracting, which
    ///   places it at `self.width - 2`.  This matches real VT100 hardware, where
    ///   the pending-wrap flag is separate from the reported column position and BS
    ///   clears the flag and moves left from the reported column.
    /// - It moves exactly one column, even onto the continuation cell of a wide
    ///   glyph. An application that backs over a wide glyph sends two
    ///   backspaces; the next write cleans up the overwritten glyph.
    /// - If cursor is at column 0 and `reverse_wrap` (`?45`) is false, do nothing.
    /// - If cursor is at column 0 and `reverse_wrap` is true, wrap to the
    ///   last column of the previous line, within the visible screen. At the
    ///   top of the screen the cursor stays put.
    /// - With `xt_rev_wrap2` (`?1045`) set and DECAWM on, the extended rules of
    ///   `backspace_extended_reverse_wrap` apply instead, whatever
    ///   `?45` says.
    /// - With DECAWM off, `?1045` alone does nothing at column 0. With `?45`
    ///   also set, the `?45` rules above apply, and they ignore DECAWM. xterm
    ///   requires DECAWM for both modes, so that combination differs from it.
    /// - Never deletes characters.
    pub fn handle_backspace(&mut self, reverse_wrap: ReverseWrapAround, xt_rev_wrap2: XtRevWrap2) {
        if xt_rev_wrap2 == XtRevWrap2::Enabled && self.wrap_enabled == Decawm::AutoWrap {
            self.backspace_extended_reverse_wrap();
            return;
        }

        if self.cursor.pos.x == 0 {
            if reverse_wrap == ReverseWrapAround::DontWrap {
                return;
            }
            self.reverse_wrap_up();
            return;
        }

        let row_idx = self.cursor.pos.y;

        // The bounds check protects the cursor invariant even though we no
        // longer index the row directly (BS no longer inspects cells).
        if row_idx >= self.rows.len() {
            return;
        }

        // When in pending-wrap state the internal x equals self.width (one past
        // the last column).  A real VT100 keeps the cursor at the last column with
        // a separate pending-wrap bit; BS clears the bit and moves left from the
        // reported column, landing at width-2 (0-based).  Clamp before subtracting.
        let effective_x = self.cursor.pos.x.min(self.width.saturating_sub(1));

        // BS (cursor backward) moves exactly one column, regardless of wide-glyph
        // continuation cells.  Applications that need to move the cursor over a
        // double-width glyph emit two backspaces (xterm/VT behaviour); skipping
        // continuation cells here would consume both backspaces as one move and
        // drift the cursor by one per wide glyph.  The cursor may legitimately
        // land on a continuation cell; the next write triggers wide-overwrite
        // cleanup at that position.
        //
        // `effective_x` is 0 only when `width == 1` and the cursor was in
        // pending-wrap (`x == 1 == width`): `x == 0` returned above, and for
        // `width >= 2` the clamp yields at least 1.  xterm's `CursorBack`
        // (`cursor.c`) handles `do_wrap` by either consuming only the pending
        // wrap (reverse-wrap enabled) or decrementing and clamping at the
        // left margin (otherwise); in a one-column terminal both leave the
        // cursor at column 0 with the wrap cleared, and neither reverse-wraps.
        let Some(new_x) = effective_x.checked_sub(1) else {
            self.cursor.pos.x = 0;
            return;
        };

        self.cursor.pos.x = new_x;

        // This MUST be the only post-condition for backspace.
        debug_assert!(self.cursor.pos.y < self.rows.len());
        debug_assert!(self.cursor.pos.x < self.width);
    }

    /// Move the cursor up one row and to the last column (reverse wrap).
    ///
    /// At the top of the visible screen the cursor stays put: it never enters
    /// scrollback.
    fn reverse_wrap_up(&mut self) {
        if self.cursor.pos.y > self.visible_window_start(0) {
            self.cursor.pos.y -= 1;
            self.cursor.pos.x = self.width.saturating_sub(1);
        }
    }

    /// One backspace under extended reverse-wraparound (`?1045`, XTREVWRAP2)
    /// with DECAWM on. xterm's `CursorBack` is the reference.
    ///
    /// The mode does not need `?45`. The cursor stays on the screen:
    /// - In the pending-wrap state the backspace only clears the pending wrap:
    ///   the cursor stays on the last column (the right margin under DECLRMM).
    /// - Right of the left margin the cursor moves one column left. A cursor
    ///   already left of the margin is held back by column 0, not by the margin.
    /// - At the left margin (or column 0) the cursor goes to the right margin
    ///   of the row above. That is the right margin with DECLRMM on, otherwise
    ///   the last column.
    /// - From the top row of the scroll region it goes to the bottom row of the
    ///   region instead, so a stream of backspaces cycles through the region.
    ///   Below the region it goes up one row, into the region if that is where
    ///   the row is. Above the region on the top screen row there is no row to
    ///   go to, and the cursor stays put (xterm leaves this case undefined).
    fn backspace_extended_reverse_wrap(&mut self) {
        let x = self.cursor.pos.x;
        let wrap_col = self.wrap_column_for_row(self.cursor.pos.y);
        if x == wrap_col {
            self.cursor.pos.x = wrap_col.saturating_sub(1);
            return;
        }

        let (margin_left, margin_right) = if self.declrmm_enabled == Declrmm::Enabled {
            (self.scroll_region_left, self.scroll_region_right)
        } else {
            (0, self.width.saturating_sub(1))
        };
        let left = if x < margin_left { 0 } else { margin_left };
        if x > left {
            self.cursor.pos.x = x - 1;
            return;
        }

        let screen_y = self.cursor_screen_y();
        let target = if screen_y == self.scroll_region_top {
            self.scroll_region_bottom
        } else if screen_y > 0 {
            screen_y - 1
        } else {
            return;
        };

        // A young primary buffer holds fewer rows than the screen is tall. The
        // window starts at row 0 until it is full, so the target row index is
        // fixed before the missing rows are made.
        let target_idx = self.visible_window_start(0) + target;
        while self.rows.len() <= target_idx {
            self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
        }
        self.cursor.pos.x = margin_right;
        self.cursor.pos.y = target_idx;
        self.debug_assert_invariants();
    }

    /// Fill the entire visible screen with 'E' characters (DECALN — ESC # 8).
    ///
    /// Also resets the scroll region to full screen and moves the cursor
    /// to the home position (0, 0).
    pub fn screen_alignment_test(&mut self) {
        use freminal_common::buffer_states::format_tag::FormatTag;
        use freminal_common::buffer_states::tchar::TChar;

        let visible_start = self.visible_window_start(0);
        let visible_end = visible_start + self.height;

        // Ensure we have enough rows
        while self.rows.len() < visible_end {
            self.rows.push(crate::row::Row::new(self.width));
        }

        // Every visible cell is overwritten, so a sixel or iTerm2 placement
        // over the screen goes whole, as it does for any text write.
        self.delete_overwritten_placements(&TouchedCells::whole_rows(visible_start..visible_end));

        let default_tag = FormatTag::default();
        let e_chars: Vec<TChar> = vec![TChar::Ascii(b'E'); self.width];
        for i in visible_start..visible_end.min(self.rows.len()) {
            self.rows[i].clear();
            self.rows[i].insert_text(0, &e_chars, &default_tag);
            // Invalidate row cache
            self.rows.invalidate(i);
        }

        // Reset scroll region to full screen
        self.scroll_region_top = 0;
        self.scroll_region_bottom = self.height.saturating_sub(1);

        // Move cursor to home position
        self.cursor.pos.x = 0;
        self.cursor.pos.y = visible_start;
    }

    /// Handle ANSI LF (line feed), IND-style advance, and LNM mode.
    ///
    /// Moves the cursor down one row within the current `DECSTBM` scroll region.
    /// When the cursor is at the bottom margin the region scrolls up by one line.
    /// In `LNM` (new-line) mode an implicit CR is also applied.
    pub fn handle_lf(&mut self) {
        // Clear the implicit pending-wrap state.  When the cursor is at
        // `x == width` (one past the last column) it means a character was
        // just written at the rightmost column and the next printable
        // character should wrap.  LF must cancel that deferred wrap —
        // the cursor stays at the last column of the current/new row
        // rather than wrapping on the next character write.
        if self.cursor.pos.x >= self.width {
            self.cursor.pos.x = self.width.saturating_sub(1);
        }

        match self.kind {
            BufferType::Primary => {
                // LNM: CR implied
                if self.lnm_enabled == Lnm::NewLine {
                    self.cursor.pos.x = 0;
                }

                let sy = self.cursor_screen_y();

                // --- DECSTBM applies ONLY when:
                //     - region is not full screen
                //     - not scrolled back (already ensured above)
                if self.scroll_region_top == 0
                    && self.scroll_region_bottom == self.height.saturating_sub(1)
                {
                    //
                    // FAST PATH: FULL-SCREEN REGION
                    //
                    // When the cursor is above the last visible row we simply move
                    // it down.  We must NOT clear the destination row if it already
                    // holds real content (e.g. logo lines written in a previous pass
                    // before a CUU brought the cursor back up).  We only clear when
                    // the destination is a pristine ScrollFill placeholder, and we
                    // only scroll-in a brand-new blank row when the cursor is at the
                    // very bottom of the visible window.
                    self.cursor.pos.y += 1;

                    if self.cursor.pos.y >= self.rows.len() {
                        // Row doesn't exist yet — create it fresh with a
                        // default (sparse) background.  A line feed only moves
                        // the active position; it is NOT an explicit erase, so
                        // BCE (back_color_erase) does not apply here.  Filling
                        // with `current_tag` would materialise full-width blank
                        // cells carrying whatever SGR happens to be active
                        // (e.g. a lingering bold from `ESC[1m`), which then
                        // survive reflow as spurious trailing cells and produce
                        // an extra blank continuation row on a narrower resize.
                        // This mirrors `push_row`, `scroll_slice_up`/`_down`,
                        // and the scrolled-in-row case below, all of which
                        // deliberately use default here.
                        let new_row = self.new_line_feed_row();
                        self.rows.push(new_row);
                    } else {
                        let row = &mut self.rows[self.cursor.pos.y];
                        if row.origin == RowOrigin::ScrollFill {
                            // Pristine placeholder: stamp it as a real hard-break
                            // line but leave its (empty) cell content alone.
                            row.origin = RowOrigin::HardBreak;
                            row.join = RowJoin::NewLogicalLine;
                        } else if sy == self.height.saturating_sub(1) {
                            // Cursor was at the bottom of the visible window and the
                            // next slot already has content from old scrollback — this
                            // is the newly-scrolled-in line, so wipe it.  Use default
                            // background (no BCE) — same rationale as `push_row`.
                            row.origin = RowOrigin::HardBreak;
                            row.join = RowJoin::NewLogicalLine;
                            row.clear();
                            // The row's cells are gone, so a sixel or iTerm2
                            // placement that covers it goes whole.
                            let wiped = self.cursor.pos.y;
                            self.delete_overwritten_placements(&TouchedCells::whole_rows(
                                wiped..wiped + 1,
                            ));
                        }
                        // Otherwise (cursor was above the bottom, row has real
                        // content): leave the row completely untouched.
                    }

                    // PTY always at scroll_offset=0; return value is always 0 here.
                    let _ = self.enforce_scrollback_limit(0);
                    self.debug_assert_invariants();
                    return;
                }

                //
                // PARTIAL REGION (true DECSTBM behavior)
                //
                if sy >= self.scroll_region_top && sy <= self.scroll_region_bottom {
                    if sy < self.scroll_region_bottom {
                        // Move cursor down inside region
                        self.cursor.pos.y += 1;
                        // If the row doesn't exist yet (buffer filling up), create it.
                        while self.cursor.pos.y >= self.rows.len() {
                            self.push_row(RowOrigin::HardBreak, RowJoin::NewLogicalLine);
                        }
                    } else {
                        // At bottom margin → scroll region UP
                        self.scroll_region_up_primary();
                        // cursor stays in place
                    }
                } else if self.is_cursor_on_last_screen_row() {
                    // Below the bottom margin on the last screen row: the
                    // cursor stays put; nothing scrolls and no row is pushed.
                    //
                    // xterm `xtermIndex` (cursor.c): "indexing when below
                    // scrolling region is cursor down" -- if `cur_row >
                    // bot_marg` it calls `CursorDown`, never `xtermScroll`;
                    // and `CursorDown` clamps to `max_row` when below the
                    // margin (`max = (cur_row > bot_marg ? max_row :
                    // bot_marg)`). Pushing a row here scrolled the whole
                    // screen, region included, into scrollback.
                } else {
                    // Outside DECSTBM, above the last row -> move down one
                    // row (`CursorDown`) with no scrolling.
                    if self.cursor.pos.y + 1 < self.rows.len() {
                        self.cursor.pos.y += 1;
                    } else {
                        // New row from a line feed uses default background, not
                        // BCE — see the full-screen fast-path comment above.
                        let new_row = self.new_line_feed_row();
                        self.rows.push(new_row);
                        self.cursor.pos.y = self.rows.len() - 1;
                    }
                }

                // PTY always at scroll_offset=0; return value is always 0 here.
                let _ = self.enforce_scrollback_limit(0);
                self.debug_assert_invariants();
            }

            BufferType::Alternate => {
                if self.lnm_enabled == Lnm::NewLine {
                    self.cursor.pos.x = 0;
                }

                let y = self.cursor.pos.y;

                if y >= self.scroll_region_top && y <= self.scroll_region_bottom {
                    if y < self.scroll_region_bottom {
                        if self.cursor.pos.y + 1 < self.height {
                            self.cursor.pos.y += 1;
                        }
                    } else {
                        // Confine to DECSLRM margins when DECLRMM is active
                        // (mirrors IL/DL); full-row scroll otherwise.
                        self.scroll_slice_up_confined(
                            self.scroll_region_top,
                            self.scroll_region_bottom,
                        );
                        self.scroll_placements_up(1);
                    }
                } else if self.cursor.pos.y + 1 < self.height {
                    self.cursor.pos.y += 1;
                }

                self.debug_assert_invariants();
            }
        }
    }

    /// Handle ANSI CR (carriage return) — move cursor to column 0.
    pub const fn handle_cr(&mut self) {
        self.cursor.pos.x = 0;
    }

    /// IND – Index (move down, scroll within DECSTBM region).
    /// Same as LF, but *does not* honor LNM (no implicit CR).
    pub fn handle_ind(&mut self) {
        // Temporarily disable LNM so `handle_lf` won't do CR.
        let old_lnm = self.lnm_enabled;
        self.lnm_enabled = Lnm::LineFeed;
        self.handle_lf();
        self.lnm_enabled = old_lnm;
    }

    /// NEL – Next Line (CR + LF with scrolling in DECSTBM region).
    pub fn handle_nel(&mut self) {
        // Explicit CR then LF – this is allowed to honor LNM.
        self.handle_cr();
        self.handle_lf();
    }

    /// RI – Reverse Index.
    /// Move the cursor up; at the top margin of DECSTBM region,
    /// scroll the region down by one line (blank line at top).
    pub fn handle_ri(&mut self) {
        // Clear implicit pending-wrap state (same as handle_lf).
        if self.cursor.pos.x >= self.width {
            self.cursor.pos.x = self.width.saturating_sub(1);
        }

        match self.kind {
            BufferType::Primary => {
                let sy = self.cursor_screen_y();

                if sy >= self.scroll_region_top && sy <= self.scroll_region_bottom {
                    if sy > self.scroll_region_top {
                        // move up inside region
                        self.cursor.pos.y -= 1;
                    } else {
                        // at top margin → scroll region DOWN
                        self.scroll_region_down_primary();
                    }
                } else {
                    // Outside the region RI never scrolls. It moves up one row
                    // and stops at the top of the screen, which is the top of
                    // the visible window: `cursor.pos.y` indexes every stored
                    // row, so testing it against 0 would step the cursor into
                    // scrollback.
                    if sy > 0 {
                        self.cursor.pos.y -= 1;
                    }
                }

                self.debug_assert_invariants();
            }

            BufferType::Alternate => {
                let y = self.cursor.pos.y;

                if y >= self.scroll_region_top && y <= self.scroll_region_bottom {
                    if y > self.scroll_region_top {
                        self.cursor.pos.y -= 1;
                    } else {
                        // Confine to DECSLRM margins when DECLRMM is active
                        // (mirrors IL/DL); full-row scroll otherwise.
                        self.scroll_slice_down_confined(
                            self.scroll_region_top,
                            self.scroll_region_bottom,
                        );
                        self.scroll_placements_down(1);
                    }
                } else if self.cursor.pos.y > 0 {
                    self.cursor.pos.y -= 1;
                }
                self.debug_assert_invariants();
            }
        }
    }

    /// Move or delete the sixel and iTerm2 placements for an IL or DL that
    /// shifted the text of the retained rows `range` by `count` rows (see
    /// [`Self::shift_placements_with_lines`]).
    ///
    /// With DECLRMM enabled the shift was confined to the margin columns, and
    /// the column-confined scroll has already deleted the placements over
    /// those columns, so there is nothing left to move.
    fn shift_placements_for_lines(
        &mut self,
        range: (usize, usize),
        direction: IndexDirection,
        count: usize,
    ) {
        if self.declrmm_enabled == Declrmm::Enabled {
            return;
        }
        self.shift_placements_with_lines(range, direction, count);
    }

    /// IL – Insert Lines within DECSTBM region.
    /// Insert `n` blank lines at the cursor row, shifting lines down and
    /// discarding at the bottom of the region.
    pub fn insert_lines(&mut self, n: usize) {
        if n == 0 {
            return;
        }

        match self.kind {
            BufferType::Alternate => {
                // leave as-is
                let y = self.cursor.pos.y;
                if y < self.scroll_region_top || y > self.scroll_region_bottom {
                    return;
                }

                let max_lines = self.scroll_region_bottom.saturating_sub(y) + 1;
                let count = n.min(max_lines);

                self.scroll_slice_down_confined_n(y, self.scroll_region_bottom, count);
                self.shift_placements_for_lines(
                    (y, self.scroll_region_bottom),
                    IndexDirection::Down,
                    count,
                );

                self.debug_assert_invariants();
            }

            BufferType::Primary => {
                let sy = self.cursor_screen_y();
                if sy < self.scroll_region_top || sy > self.scroll_region_bottom {
                    return;
                }

                let (t, b) = self.scroll_region_rows();
                let offset = sy - self.scroll_region_top;
                let row = t + offset;

                let count = n.min(b - row + 1);
                self.scroll_slice_down_confined_n(row, b, count);
                self.shift_placements_for_lines((row, b), IndexDirection::Down, count);

                self.debug_assert_invariants();
            }
        }
    }

    /// DL – Delete Lines within DECSTBM region.
    /// Delete `n` lines at the cursor row, shifting lines up and
    /// inserting blanks at the bottom of the region.
    pub fn delete_lines(&mut self, n: usize) {
        if n == 0 {
            return;
        }

        match self.kind {
            BufferType::Alternate => {
                let y = self.cursor.pos.y;
                if y < self.scroll_region_top || y > self.scroll_region_bottom {
                    return;
                }

                let max_lines = self.scroll_region_bottom.saturating_sub(y) + 1;
                let count = n.min(max_lines);

                for _ in 0..count {
                    self.scroll_slice_up_confined(y, self.scroll_region_bottom);
                }
                self.shift_placements_for_lines(
                    (y, self.scroll_region_bottom),
                    IndexDirection::Up,
                    count,
                );

                self.debug_assert_invariants();
            }

            BufferType::Primary => {
                let sy = self.cursor_screen_y();
                if sy < self.scroll_region_top || sy > self.scroll_region_bottom {
                    return;
                }

                let (t, b) = self.scroll_region_rows();
                let offset = sy - self.scroll_region_top;
                let row = t + offset;

                let count = n.min(b - row + 1);
                for _ in 0..count {
                    self.scroll_slice_up_confined(row, b);
                }
                self.shift_placements_for_lines((row, b), IndexDirection::Up, count);

                self.debug_assert_invariants();
            }
        }
    }

    /// Implements ICH – Insert Characters (spaces).
    pub fn insert_spaces(&mut self, n: usize) {
        let row = self.cursor.pos.y;
        let col = self.cursor.pos.x;

        if row >= self.rows.len() {
            return;
        }

        // Delete the sixel and iTerm2 placements over the cells that shift
        // (and the ones that fall off the right edge): from the cursor to the
        // right margin.
        let right = if self.declrmm_enabled == Declrmm::Enabled {
            self.scroll_region_right + 1
        } else {
            self.width
        };
        self.delete_overwritten_placements(&TouchedCells::in_rows(row..row + 1, col..right));

        let tag = self.erase_tag();
        if self.declrmm_enabled == Declrmm::Enabled {
            // ICH: shift only within [col, scroll_region_right]; cells that
            // fall off the right margin are discarded.
            self.rows[row].insert_spaces_at_with_right_limit(
                col,
                n,
                &tag,
                self.scroll_region_right + 1,
            );
        } else {
            self.rows[row].insert_spaces_at(col, n, &tag);
        }

        // Cursor does NOT move for ICH
    }

    /// Implements DCH – Delete Characters.
    ///
    /// Removes `n` cells starting at the cursor column on the cursor row, shifting
    /// the cells to the right of the deleted range left to fill the gap. Cells
    /// shifted off the right edge are discarded.  The cursor does not move.
    ///
    /// When DECLRMM is active, the operation is confined to
    /// `[col, scroll_region_right]`; cells outside the right margin are
    /// unaffected.
    ///
    /// Wide-glyph cleanup is delegated to [`Row::delete_cells_at`] /
    /// [`Row::delete_cells_at_with_right_limit`].
    pub fn delete_chars(&mut self, n: usize) {
        let row = self.cursor.pos.y;
        let col = self.cursor.pos.x;

        if row >= self.rows.len() {
            // Row doesn't even exist — nothing to delete.
            return;
        }

        // Delete the sixel and iTerm2 placements over the cells being
        // deleted.
        let end_col = if self.declrmm_enabled == Declrmm::Enabled {
            col.saturating_add(n).min(self.scroll_region_right + 1)
        } else {
            col.saturating_add(n)
        };
        self.delete_overwritten_placements(&TouchedCells::in_rows(row..row + 1, col..end_col));

        let tag = self.erase_tag();
        if self.declrmm_enabled == Declrmm::Enabled {
            self.rows[row].delete_cells_at_with_right_limit(
                col,
                n,
                self.scroll_region_right + 1,
                &tag,
            );
        } else {
            self.rows[row].delete_cells_at(col, n, &tag);
        }

        self.debug_assert_invariants();
    }
}

#[cfg(test)]
mod line_feed_row_reuse_tests {
    //! A line feed that creates a row takes its cell vector from the row
    //! store's spare, which the previous eviction filled.

    use freminal_common::buffer_states::tchar::TChar;

    use crate::buffer::Buffer;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(|c| TChar::Ascii(c as u8)).collect()
    }

    /// A 10x3 primary buffer capped at 5 rows of scrollback whose scrollback
    /// is full, with the cursor on the last line.
    fn full_scrollback_buffer() -> Buffer {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(5);
        for i in 0..20 {
            buf.insert_text(&text(&format!("line{i}")));
            buf.handle_lf();
            buf.handle_cr();
        }
        assert_eq!(
            buf.rows().len(),
            buf.terminal_height() + 5,
            "the scrollback must be at its limit for eviction to run"
        );
        buf
    }

    #[test]
    fn a_new_line_feed_row_reuses_the_evicted_rows_vector() {
        let mut buf = full_scrollback_buffer();

        // Each line feed at a full scrollback evicts a row holding text, so
        // the spare is non-empty by the time the next line feed runs. That
        // line feed pushes its row before evicting, so the row it creates is
        // the one backed by the previous eviction's vector.
        buf.handle_lf();
        let last = buf.rows().len() - 1;
        let row = &buf.rows()[last];
        assert!(row.cells().is_empty(), "the new row is blank");
        assert!(
            row.characters().capacity() >= 5,
            "the new row must carry the evicted row's capacity, got {}",
            row.characters().capacity()
        );
    }

    #[test]
    fn reusing_the_vector_does_not_leak_old_cells_into_the_new_row() {
        let mut buf = full_scrollback_buffer();
        for _ in 0..10 {
            buf.handle_lf();
            let last = buf.rows().len() - 1;
            assert_eq!(buf.rows()[last].cells(), []);
            assert_eq!(buf.rows().len(), buf.terminal_height() + 5);
        }
    }

    #[test]
    fn heap_bytes_counts_the_spare_vector() {
        let mut buf = full_scrollback_buffer();
        let spare_bytes = buf.rows.spare_heap_bytes();
        assert!(spare_bytes > 0, "eviction of a text row fills the spare");

        // The spare is consumed by the next line feed's new row, which then
        // owns the same allocation: the total does not drop to exclude it.
        let before = buf.heap_bytes().rows_bytes;
        let held = buf.rows.take_spare();
        let after = buf.heap_bytes().rows_bytes;
        assert_eq!(
            held.capacity() * core::mem::size_of::<crate::cell::Cell>(),
            spare_bytes
        );
        assert_eq!(before - after, spare_bytes);
    }
}
