// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Line feed, cursor movement, and line manipulation operations for [`Buffer`].
//!
//! Covers backspace and cursor-backward movement (`handle_backspace`,
//! `cursor_back`, which wrap under `?45` and `?1045`), line feed
//! variants (`handle_lf`, `handle_ind`, `handle_nel`, `handle_ri`), screen
//! alignment test (`screen_alignment_test`), and insert/delete line/character
//! operations (`insert_lines`, `delete_lines`, `insert_spaces`, `delete_chars`).

use freminal_common::buffer_states::{
    buffer_type::BufferType,
    modes::{
        decawm::Decawm, declrmm::Declrmm, decom::Decom, lnm::Lnm,
        reverse_wrap_around::ReverseWrapAround, xt_rev_wrap2::XtRevWrap2,
    },
};

use crate::cell::Cell;
use crate::row::{Row, RowJoin, RowOrigin};

use crate::buffer::{
    Buffer, WrapState,
    images::{IndexDirection, TouchedCells},
    multicell::CellShift,
};

/// Whether the cursor's column lets ICH, DCH, IL and DL act: with DECLRMM on
/// they have no effect while the cursor is outside the left and right margins.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MarginColumn {
    /// The cursor is between the margins, or DECLRMM is off.
    Inside,
    /// DECLRMM is on and the cursor is left or right of the margins.
    Outside,
}

/// What is opening blank columns, which decides whether a tall block the
/// opening tears apart ends the wraps of its rows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum ColumnOpening {
    /// ICH: an erase of the torn block, so its rows' wraps end.
    InsertCharacters,
    /// Room for text written in insert mode: a write does not end a wrap.
    Write,
}

/// Where [`Buffer::cursor_back`]'s walk up the screen ended, as a screen row.
enum RowWalk {
    /// Every wrap found a row to go to, and this is the last one.
    Reached(usize),
    /// A wrap had no row to go to; this is the last row the walk reached.
    Stopped(usize),
}

/// Which rows [`Buffer::cursor_back`]'s walk may step up onto.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RowsAbove {
    /// Every row has a row above it, and the top row of the scroll region has
    /// the region's bottom row (`?1045`).
    Any,
    /// A row has a row above it only when it continues that row's logical line
    /// (`?45`).
    SoftWrapped,
}

impl Buffer {
    /// Whether the cursor's column is between the left and right margins,
    /// always so while DECLRMM is off. A cursor holding a pending wrap at the
    /// right margin is on that margin column, so inside; one addressed to the
    /// column after it is outside.
    fn cursor_margin_column(&self) -> MarginColumn {
        if self.declrmm_enabled != Declrmm::Enabled {
            return MarginColumn::Inside;
        }
        if (self.scroll_region_left..=self.scroll_region_right).contains(&self.cursor.pos.x) {
            MarginColumn::Inside
        } else {
            MarginColumn::Outside
        }
    }

    /// Whether an autowrap from a line whose wrap column is `source_wrap_col`
    /// starts with the cursor outside the left and right margins: the text was
    /// written right of the right margin, so it ran to the screen edge. xterm
    /// indexes with `CursorDown` then (`xtermIndex`), which never scrolls.
    pub(super) const fn wrap_starts_outside_margins(&self, source_wrap_col: usize) -> bool {
        // The cursor sits on the last column the line held (in the row's own,
        // possibly halved, coordinates) and is compared with the unhalved
        // margins (`ScrnIsColInMargins`).
        let col = source_wrap_col.saturating_sub(1);
        matches!(self.declrmm_enabled, Declrmm::Enabled)
            && (col < self.scroll_region_left || col > self.scroll_region_right)
    }

    /// `cols` of `row`, widened to whole wide glyphs: a start on a filler
    /// moves back to its head, and an end on a filler moves on past it. ICH,
    /// DCH, ECH, EL and ED blank or move a glyph they cut whole, so what they
    /// touch is the widened range.
    pub(super) fn glyph_aligned_span(
        &self,
        row: usize,
        cols: std::ops::Range<usize>,
    ) -> std::ops::Range<usize> {
        let Some(row) = self.rows.get(row) else {
            return cols;
        };
        let is_filler = |col: usize| row.char_at(col).is_some_and(Cell::is_continuation);
        let mut start = cols.start;
        while start > 0 && is_filler(start) {
            start -= 1;
        }
        let mut end = cols.end;
        while end < self.width && is_filler(end) {
            end += 1;
        }
        start..end.max(start)
    }

    /// Delete the sixel and iTerm2 placements over `col_span` columns of text
    /// written at `col`, widened to whole wide glyphs. An empty span writes
    /// nothing on the row (a wide cluster that wraps instead), so it touches
    /// no placement.
    pub(super) fn clear_images_under_text(&mut self, row: usize, col: usize, col_span: usize) {
        if col_span == 0 {
            return;
        }
        let touched = self.glyph_aligned_span(row, col..col.saturating_add(col_span));
        self.clear_images_overwritten_by_text(row, touched.start, touched.len());
    }

    /// Move the cursor to the left margin (column 0 while DECLRMM is off), as
    /// IL and DL do: ECMA-48 puts the active position on the line home
    /// position, and xterm sets the column to the left margin.
    const fn move_cursor_to_left_margin(&mut self) {
        self.cursor.pos.x = if matches!(self.declrmm_enabled, Declrmm::Enabled) {
            self.scroll_region_left
        } else {
            0
        };
        self.settle_wrap();
    }
}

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

    /// Handle ANSI Backspace (BS, 0x08): [`Self::cursor_back`] by one column.
    ///
    /// - Without either reverse-wrap mode the cursor moves one column left and
    ///   stops at the left margin: column 0, or the DECSLRM margin with DECLRMM
    ///   on. It moves exactly one column, even onto the continuation cell of a
    ///   wide glyph. An application that backs over a wide glyph sends two
    ///   backspaces; the next write cleans up the overwritten glyph.
    /// - From the pending-wrap state without a reverse-wrap mode, BS moves left
    ///   from the last column, landing at `width - 2`. With a reverse-wrap mode
    ///   set (and DECAWM on) BS only clears the pending wrap.
    /// - With `reverse_wrap` (`?45`) or `xt_rev_wrap2` (`?1045`) set and DECAWM
    ///   on, BS at the left margin wraps to the row above; see
    ///   [`Self::cursor_back`] for which rows and which column.
    /// - Never deletes characters.
    pub fn handle_backspace(&mut self, reverse_wrap: ReverseWrapAround, xt_rev_wrap2: XtRevWrap2) {
        self.cursor_back(1, reverse_wrap, xt_rev_wrap2);
    }

    /// Move the cursor `n` columns backward, wrapping to the rows above as the
    /// reverse-wrap modes allow. This is the one routine behind BS and cursor
    /// backward movement; xterm's `CursorBack` (`cursor.c`) is the reference.
    ///
    /// Terms: the margins are the DECSLRM columns with DECLRMM on and
    /// `0..=width - 1` otherwise. The right margin is never reduced for a
    /// double-width row (DECDWL/DECDHL): a wrap onto such a row lands on the
    /// full right margin, as xterm does.
    ///
    /// Rules:
    /// - Both reverse-wrap modes require DECAWM. With it off neither counts.
    /// - A cursor in the pending-wrap state is on the last column of its row
    ///   (`wrap column - 1`) with the wrap flag set. `n == 0` only clears the
    ///   flag. With a reverse-wrap mode set the pending wrap consumes one of
    ///   the `n` moves; otherwise it consumes none and the moves start from
    ///   the last column.
    /// - A cursor already left of the left margin is held back by column 0, not
    ///   by the margin, on the row it is on and on every row it wraps onto.
    /// - Without a reverse-wrap mode the cursor stops at the left margin and
    ///   stays on its row.
    /// - Moving left from the left margin wraps: one move to the right margin
    ///   of the row above, then `right - left` more to reach its left margin.
    ///   - `?1045` wraps onto any row above. From the top row of the scroll
    ///     region it goes to the region's bottom row, so a long run cycles
    ///     through the region; from below the region it walks up and enters
    ///     the region from its bottom; above the region on the top screen row
    ///     there is no row to go to.
    ///   - `?45` alone wraps only onto a row that autowrap continued from the
    ///     row above ([`RowJoin::ContinueLogicalLine`]), never past the top of
    ///     the screen and never from the region's top row to its bottom.
    ///   - The cursor never enters scrollback.
    /// - When there is no row to go to, the cursor stops at the left margin of
    ///   the last row it reached. (Below a scroll region xterm leaves the
    ///   cursor on the row above after a failed wrap; this keeps it on the
    ///   last row reached.)
    ///
    /// The work is bounded by the screen height, not by `n`: the rows are
    /// walked at most once up to the region, the cycle through the region is
    /// reduced modulo its height, and the column is closed-form, so a count
    /// of `usize::MAX` returns at once. This is a trust boundary: `n` comes
    /// from the application.
    pub fn cursor_back(
        &mut self,
        n: usize,
        reverse_wrap: ReverseWrapAround,
        xt_rev_wrap2: XtRevWrap2,
    ) {
        let autowrap = self.wrap_enabled == Decawm::AutoWrap;
        let rev45 = autowrap && reverse_wrap == ReverseWrapAround::WrapAround;
        let rev1045 = autowrap && xt_rev_wrap2 == XtRevWrap2::Enabled;
        let reversing = rev45 || rev1045;

        let col = self.cursor.pos.x;
        let pending = self.wrap_state == WrapState::Pending;

        let (margin_left, right) = if self.declrmm_enabled == Declrmm::Enabled {
            (self.scroll_region_left, self.scroll_region_right)
        } else {
            (0, self.width.saturating_sub(1))
        };
        let left = if col < margin_left { 0 } else { margin_left };

        let moves = if n == 0 {
            0
        } else if pending && reversing {
            n - 1
        } else {
            n
        };

        let available = col.saturating_sub(left);
        if !reversing || moves <= available {
            self.cursor.pos.x = col.saturating_sub(moves).max(left);
            self.settle_wrap();
            self.debug_assert_invariants();
            return;
        }

        // Past the left margin: each wrap costs one move and lands on the
        // right margin, and the rest of that row is `right - left` more moves.
        let remaining = moves - available;
        let span = right.saturating_sub(left) + 1;
        let wraps = (remaining - 1) / span + 1;
        let rows_above = if rev1045 {
            RowsAbove::Any
        } else {
            RowsAbove::SoftWrapped
        };
        let (target_row, target_col) =
            match self.walk_rows_up(self.cursor_screen_y(), wraps, rows_above) {
                RowWalk::Reached(row) => (row, right - (remaining - 1) % span),
                RowWalk::Stopped(row) => (row, left),
            };

        // A young primary buffer holds fewer rows than the screen is tall. The
        // window starts at row 0 until it is full, so the target row index is
        // fixed before the missing rows are made.
        let target_idx = self.visible_window_start(0) + target_row;
        while self.rows.len() <= target_idx {
            self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
        }
        self.cursor.pos.x = target_col;
        self.cursor.pos.y = target_idx;
        self.settle_wrap();
        self.debug_assert_invariants();
    }

    /// Walk `wraps` rows up the screen from screen row `start` for
    /// [`Self::cursor_back`], and say where the walk ended.
    ///
    /// With [`RowsAbove::Any`] every row has a row above it, and the top row of
    /// the scroll region has the region's bottom row. With
    /// [`RowsAbove::SoftWrapped`] a row has a row above only when it continues
    /// that row's logical line. Either way the top screen row has none.
    ///
    /// Every step either moves up or ends the walk, so the loop runs at most
    /// `height` times. The one case where the sequence goes on without moving
    /// up, the cycle through the scroll region, is reduced modulo the region's
    /// height instead of being walked.
    fn walk_rows_up(&self, start: usize, wraps: usize, rows_above: RowsAbove) -> RowWalk {
        let window_start = self.visible_window_start(0);
        let top = self.scroll_region_top;
        let bottom = self.scroll_region_bottom.max(top);
        let mut row = start;
        let mut left_to_walk = wraps;

        while left_to_walk > 0 {
            if rows_above == RowsAbove::Any && row == top {
                let height = bottom - top + 1;
                let steps = left_to_walk % height;
                // After `steps` more wraps from the top: the bottom row for
                // one, the row above that for two, and so on.
                let row_after = if steps == 0 {
                    top
                } else {
                    bottom - (steps - 1)
                };
                return RowWalk::Reached(row_after);
            }

            let continues_above = || {
                self.rows
                    .get(window_start + row)
                    .is_some_and(|r| r.join == RowJoin::ContinueLogicalLine)
            };
            if row == 0 || !(rows_above == RowsAbove::Any || continues_above()) {
                return RowWalk::Stopped(row);
            }
            row -= 1;
            left_to_walk -= 1;
        }
        RowWalk::Reached(row)
    }

    /// Fill the entire visible screen with 'E' characters (DECALN — ESC # 8).
    ///
    /// Also makes every screen row single width, single height, resets the
    /// top/bottom and the left/right margins to the screen edges (DECLRMM
    /// itself stays as it is), turns origin mode off, and moves the cursor to
    /// the home position (0, 0), settling a pending wrap. This follows xterm's
    /// `CASE_DECALN` (`charproc.c`) and the VT510 DECALN page: "DECALN sets
    /// the margins to the extremes of the page, and moves the cursor to the
    /// home position." The SGR rendition is the handler's to reset.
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

        self.reset_line_sizes();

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
        self.reset_scroll_region_left_right();

        // The cursor goes home below, so origin mode is cleared without the
        // homing `set_decom` does.
        self.set_decom_without_homing(
            freminal_common::buffer_states::modes::decom::Decom::NormalCursor,
        );

        // Move cursor to home position
        self.cursor.pos.x = 0;
        self.cursor.pos.y = visible_start;
        self.settle_wrap();
    }

    /// Handle ANSI LF (line feed), IND-style advance, and LNM mode.
    ///
    /// Moves the cursor down one row within the current `DECSTBM` scroll region.
    /// When the cursor is at the bottom margin the region scrolls up by one line.
    /// In `LNM` (new-line) mode an implicit CR is also applied.
    pub fn handle_lf(&mut self) {
        // Outside the left and right margins the index is a cursor down that
        // stops at the bottom margin and never scrolls (xterm `xtermIndex`).
        let outside_margins = self.cursor_margin_column() == MarginColumn::Outside;
        // A line feed cancels a pending wrap: the cursor stays on its column
        // of the current or new row instead of wrapping on the next print
        // (xterm `xtermIndex`, through `CursorDown`, clears the flag).
        self.settle_wrap();

        match self.kind {
            BufferType::Primary => {
                // LNM: CR implied
                if self.lnm_enabled == Lnm::NewLine {
                    self.handle_cr();
                }

                let sy = self.cursor_screen_y();

                // --- DECSTBM (or confining left/right margins) applies ONLY when:
                //     - region is not full screen, or the margins are narrower
                //       than the screen
                //     - not scrolled back (already ensured above)
                if self.bottom_scroll_feeds_scrollback() {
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
                    } else if !outside_margins {
                        // At bottom margin → scroll region UP. A region that
                        // adjoins the scrollback saves its top line there
                        // (xterm `xtermScroll`, `scroll_all_lines`) by taking
                        // a new row in below the region; the cursor keeps its
                        // screen row.
                        if self.region_adjoins_scrollback() {
                            let _ = self.scroll_region_rows();
                            self.splice_below_region(0, Some((1, RowJoin::NewLogicalLine)));
                        } else {
                            self.scroll_region_up_primary();
                        }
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
                    self.handle_cr();
                }

                let y = self.cursor.pos.y;

                if y >= self.scroll_region_top && y <= self.scroll_region_bottom {
                    if y < self.scroll_region_bottom {
                        if self.cursor.pos.y + 1 < self.height {
                            self.cursor.pos.y += 1;
                        }
                    } else if !outside_margins {
                        // Confine to DECSLRM margins when they are narrower than
                        // the screen (mirrors IL/DL); full-row scroll otherwise.
                        self.erase_blocks_torn_by_scroll(
                            self.scroll_region_top,
                            self.scroll_region_bottom,
                            IndexDirection::Up,
                            1,
                        );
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

    /// Handle ANSI CR (carriage return): move the cursor to column 0, or to
    /// the left margin when origin mode is on (xterm `CarriageReturn`; the left
    /// margin is column 0 unless `DECLRMM` is set).
    pub const fn handle_cr(&mut self) {
        self.cursor.pos.x = self.carriage_return_column();
        self.settle_wrap();
    }

    /// The column a carriage return moves the cursor to: column 0, or the left
    /// margin when origin mode and `DECLRMM` are both on (xterm
    /// `CarriageReturn`).
    #[must_use]
    pub const fn carriage_return_column(&self) -> usize {
        match (self.decom_enabled, self.declrmm_enabled) {
            (Decom::OriginMode, Declrmm::Enabled) => self.scroll_region_left,
            _ => 0,
        }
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

    /// NEL – Next Line (index, then CR; scrolls in a DECSTBM region).
    pub fn handle_nel(&mut self) {
        // xterm `CASE_NEL`: index from the current column (a cursor outside
        // the left and right margins only moves down), then return the
        // carriage. The implied CR of LNM is the same CR.
        self.handle_ind();
        self.handle_cr();
    }

    /// RI – Reverse Index.
    /// Move the cursor up; at the top margin of DECSTBM region,
    /// scroll the region down by one line (blank line at top).
    pub fn handle_ri(&mut self) {
        // Outside the left and right margins the reverse index is a cursor up
        // that stops at the top margin and never scrolls (xterm `RevIndex`).
        let outside_margins = self.cursor_margin_column() == MarginColumn::Outside;
        // A reverse index cancels a pending wrap, as a line feed does.
        self.settle_wrap();

        match self.kind {
            BufferType::Primary => {
                let sy = self.cursor_screen_y();

                if sy >= self.scroll_region_top && sy <= self.scroll_region_bottom {
                    if sy > self.scroll_region_top {
                        // move up inside region
                        self.cursor.pos.y -= 1;
                    } else if !outside_margins {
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
                    } else if !outside_margins {
                        // Confine to DECSLRM margins when they are narrower than
                        // the screen (mirrors IL/DL); full-row scroll otherwise.
                        self.erase_blocks_torn_by_scroll(
                            self.scroll_region_top,
                            self.scroll_region_bottom,
                            IndexDirection::Down,
                            1,
                        );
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
    /// With DECLRMM margins narrower than the screen the shift was confined to
    /// the margin columns, and the column-confined scroll has already deleted
    /// the placements over those columns, so there is nothing left to move.
    fn shift_placements_for_lines(
        &mut self,
        range: (usize, usize),
        direction: IndexDirection,
        count: usize,
    ) {
        if self.declrmm_margins_are_partial() {
            return;
        }
        self.shift_placements_with_lines(range, direction, count);
    }

    /// IL – Insert Lines within DECSTBM region.
    ///
    /// With DECLRMM on, nothing happens while the cursor is outside the left
    /// and right margins. Otherwise the cursor moves to the left margin.
    /// Insert `n` blank lines at the cursor row, shifting lines down and
    /// discarding at the bottom of the region.
    pub fn insert_lines(&mut self, n: usize) {
        if n == 0 || self.cursor_margin_column() == MarginColumn::Outside {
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

                self.erase_blocks_torn_by_lines(
                    y,
                    self.scroll_region_bottom,
                    IndexDirection::Down,
                    count,
                );
                self.scroll_slice_down_confined_n(y, self.scroll_region_bottom, count);
                self.shift_placements_for_lines(
                    (y, self.scroll_region_bottom),
                    IndexDirection::Down,
                    count,
                );

                self.move_cursor_to_left_margin();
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
                self.erase_blocks_torn_by_lines(row, b, IndexDirection::Down, count);
                self.scroll_slice_down_confined_n(row, b, count);
                self.shift_placements_for_lines((row, b), IndexDirection::Down, count);

                self.move_cursor_to_left_margin();
                self.debug_assert_invariants();
            }
        }
    }

    /// DL – Delete Lines within DECSTBM region.
    ///
    /// With DECLRMM on, nothing happens while the cursor is outside the left
    /// and right margins. Otherwise the cursor moves to the left margin.
    /// Delete `n` lines at the cursor row, shifting lines up and
    /// inserting blanks at the bottom of the region.
    pub fn delete_lines(&mut self, n: usize) {
        if n == 0 || self.cursor_margin_column() == MarginColumn::Outside {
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

                self.erase_blocks_torn_by_lines(
                    y,
                    self.scroll_region_bottom,
                    IndexDirection::Up,
                    count,
                );
                self.scroll_slice_up_confined_n(y, self.scroll_region_bottom, count);
                self.shift_placements_for_lines(
                    (y, self.scroll_region_bottom),
                    IndexDirection::Up,
                    count,
                );

                self.move_cursor_to_left_margin();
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
                self.erase_blocks_torn_by_lines(row, b, IndexDirection::Up, count);
                self.scroll_slice_up_confined_n(row, b, count);
                self.shift_placements_for_lines((row, b), IndexDirection::Up, count);

                self.move_cursor_to_left_margin();
                self.debug_assert_invariants();
            }
        }
    }

    /// Implements ICH – Insert Characters (spaces).
    ///
    /// A tall block the shift tears is erased, which ends the soft wrap of each
    /// row whose last column it held.
    pub fn insert_spaces(&mut self, n: usize) {
        self.open_columns(n, ColumnOpening::InsertCharacters);
    }

    /// Open `columns` blank cells at the cursor for text about to be written in
    /// insert mode (IRM).
    ///
    /// Cells, image placements and margins are treated as ICH
    /// ([`Self::insert_spaces`]) treats them, including a torn tall block being
    /// erased. No soft wrap ends: a line still being written may overwrite a
    /// block's lower rows as it wraps.
    pub fn open_columns_for_write(&mut self, columns: usize) {
        self.open_columns(columns, ColumnOpening::Write);
    }

    fn open_columns(&mut self, n: usize, opening: ColumnOpening) {
        let row = self.cursor.pos.y;
        let col = self.cursor.pos.x;

        if n == 0 || row >= self.rows.len() || self.cursor_margin_column() == MarginColumn::Outside
        {
            return;
        }

        // Delete the sixel and iTerm2 placements over the cells that shift
        // (and the ones that fall off the right edge): from the cursor to the
        // right margin. A cursor holding a pending wrap is on the last
        // column, which is inserted at like any other (xterm `InsertChar`
        // clears the wrap flag).
        let right = if self.declrmm_enabled == Declrmm::Enabled {
            self.scroll_region_right + 1
        } else {
            self.width
        };
        self.settle_wrap();
        let touched = self.glyph_aligned_span(row, col..right);
        self.delete_overwritten_placements(&TouchedCells::in_rows(row..row + 1, touched));

        let tag = self.erase_tag();
        // Blocks the shift would tear are erased whole first, on every row
        // they cover. For a write the tall ones go here, without ending a
        // wrap, so the step after finds none of them.
        if opening == ColumnOpening::Write {
            self.blank_tall_blocks_in_range(row, col..right);
        }
        self.erase_blocks_for_shift(row, col, n, right, CellShift::Right, &tag);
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
    ///
    /// A delete ends the row's soft wrap, as xterm's `DeleteChar` does.
    pub fn delete_chars(&mut self, n: usize) {
        let row = self.cursor.pos.y;
        let col = self.cursor.pos.x;

        if n == 0 || row >= self.rows.len() || self.cursor_margin_column() == MarginColumn::Outside
        {
            // Nothing to delete: no cells asked for, no such row, or the
            // cursor is outside the margins.
            return;
        }

        let right = if self.declrmm_enabled == Declrmm::Enabled {
            self.scroll_region_right + 1
        } else {
            self.width
        };
        // A cursor holding a pending wrap is on the last column, which is
        // deleted like any other (xterm `DeleteChar` clears the wrap flag).
        self.settle_wrap();

        // Delete the sixel and iTerm2 placements over the cells being
        // deleted.
        let end_col = col.saturating_add(n).min(right);
        let touched = self.glyph_aligned_span(row, col..end_col);
        self.delete_overwritten_placements(&TouchedCells::in_rows(row..row + 1, touched));

        // A glyph that straddles the right margin is blanked whole, the half
        // outside the margin too, so the placements over it go as well.
        if self.declrmm_enabled == Declrmm::Enabled
            && self.rows[row]
                .char_at(right)
                .is_some_and(Cell::is_continuation)
        {
            let straddler = self.glyph_aligned_span(row, right..right);
            self.delete_overwritten_placements(&TouchedCells::in_rows(row..row + 1, straddler));
        }

        let tag = self.erase_tag();
        // Blocks the shift would tear are erased whole first, on every row
        // they cover.
        self.erase_blocks_for_shift(row, col, n, right, CellShift::Left, &tag);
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
        self.end_wrap_of(row);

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

#[cfg(test)]
mod carriage_return_column_tests {
    //! The column a carriage return targets.

    use freminal_common::buffer_states::modes::{declrmm::Declrmm, decom::Decom};

    use crate::buffer::Buffer;

    fn buffer_with_margins(origin: Decom, margins: Declrmm) -> Buffer {
        let mut buf = Buffer::new(10, 3);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8);
        buf.set_declrmm(margins);
        buf.set_decom_without_homing(origin);
        buf
    }

    #[test]
    fn it_is_column_zero_by_default() {
        assert_eq!(Buffer::new(10, 3).carriage_return_column(), 0);
    }

    #[test]
    fn it_is_the_left_margin_with_origin_mode_and_declrmm() {
        let buf = buffer_with_margins(Decom::OriginMode, Declrmm::Enabled);
        assert_eq!(buf.carriage_return_column(), 2);
    }

    #[test]
    fn it_is_column_zero_with_only_one_of_them() {
        let only_origin = buffer_with_margins(Decom::OriginMode, Declrmm::Disabled);
        assert_eq!(only_origin.carriage_return_column(), 0);
        let only_margins = buffer_with_margins(Decom::NormalCursor, Declrmm::Enabled);
        assert_eq!(only_margins.carriage_return_column(), 0);
    }
}

#[cfg(test)]
mod declrmm_wide_glyph_tests {
    //! ICH and DCH with left/right margins set keep wide glyphs whole.

    use freminal_common::{
        buffer_states::{cursor::StateColors, modes::declrmm::Declrmm, tchar::TChar},
        colors::TerminalColor,
    };

    use crate::{
        buffer::Buffer,
        cell::{Cell, CellRole},
    };

    /// A 10 column buffer holding `a中文x` with margins 2..9 set (columns 1
    /// to 8), the cursor at column 0, outside them: callers place it.
    fn buffer_with_margins() -> Buffer {
        let mut buf = Buffer::new(10, 3);
        let text: Vec<TChar> = "a中文x".chars().map(TChar::from).collect();
        buf.insert_text(&text);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(2, 9);
        buf
    }

    fn roles(buf: &Buffer) -> Vec<CellRole> {
        buf.rows()[0].cells().iter().map(Cell::role).collect()
    }

    #[test]
    fn dch_on_a_wide_head_with_margins_blanks_the_glyph_and_deletes_one_column() {
        let mut buf = buffer_with_margins();
        buf.set_cursor_pos(Some(1), Some(0));
        buf.delete_chars(1);
        // 中 is blanked and one column goes, so 文 moves exactly one column
        // and its head is on column 2.
        assert_eq!(
            roles(&buf),
            [
                CellRole::Narrow,
                CellRole::Narrow,
                CellRole::WideHead,
                CellRole::WideContinuation,
                CellRole::Narrow
            ]
        );
        assert_eq!(buf.rows()[0].cells()[2].tchar(), &TChar::from('文'));
    }

    #[test]
    fn dch_on_a_continuation_with_margins_blanks_the_glyph_and_deletes_one_column() {
        let mut buf = buffer_with_margins();
        buf.set_cursor_pos(Some(2), Some(0));
        buf.delete_chars(1);
        assert_eq!(
            roles(&buf),
            [
                CellRole::Narrow,
                CellRole::Narrow,
                CellRole::WideHead,
                CellRole::WideContinuation,
                CellRole::Narrow
            ]
        );
    }

    #[test]
    fn dch_ending_inside_a_glyph_with_margins_blanks_it_and_deletes_the_count() {
        // Two columns from column 0 of `a中b` end on 中's continuation.
        let mut buf = Buffer::new(10, 3);
        let text: Vec<TChar> = "a中b".chars().map(TChar::from).collect();
        buf.insert_text(&text);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 8);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.delete_chars(2);
        assert!(roles(&buf).iter().all(|role| *role == CellRole::Narrow));
        assert_eq!(buf.rows()[0].cells()[1].tchar(), &TChar::Ascii(b'b'));
    }

    #[test]
    fn dch_on_a_cut_glyph_with_margins_blanks_with_the_erase_tag() {
        let mut buf = buffer_with_margins();
        buf.set_cursor_pos(Some(2), Some(0));
        buf.current_tag.colors = StateColors::default().with_background_color(TerminalColor::Red);
        buf.delete_chars(1);
        // The blank left of 文 is half of what was 中.
        let cell = &buf.rows()[0].cells()[1];
        assert_eq!(roles(&buf)[1], CellRole::Narrow);
        assert_eq!(cell.tag().colors.background_color, TerminalColor::Red);
    }

    #[test]
    fn ich_on_a_continuation_with_margins_blanks_the_glyph_and_inserts_at_the_cursor() {
        let mut buf = buffer_with_margins();
        buf.set_cursor_pos(Some(2), Some(0));
        buf.insert_spaces(1);
        // 中 is blanked on both its columns, the inserted blank is a third, and
        // 文 moves exactly one column.
        assert_eq!(
            roles(&buf),
            [
                CellRole::Narrow,
                CellRole::Narrow,
                CellRole::Narrow,
                CellRole::Narrow,
                CellRole::WideHead,
                CellRole::WideContinuation,
                CellRole::Narrow
            ]
        );
    }

    #[test]
    fn ich_pushing_a_head_into_the_last_margin_column_blanks_it() {
        // 中 on columns 3 and 4, the margins on columns 0 to 4: one blank in
        // front of it pushes the head onto the last margin column and its
        // filler off it.
        let mut buf = Buffer::new(10, 3);
        let text: Vec<TChar> = "abc中xy".chars().map(TChar::from).collect();
        buf.insert_text(&text);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 5);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_spaces(1);
        assert!(roles(&buf).iter().all(|role| *role == CellRole::Narrow));
    }

    #[test]
    fn ich_on_a_continuation_with_margins_blanks_with_the_erase_tag() {
        let mut buf = buffer_with_margins();
        buf.set_cursor_pos(Some(2), Some(0));
        buf.current_tag.colors = StateColors::default().with_background_color(TerminalColor::Red);
        buf.insert_spaces(1);
        for col in 1..=3 {
            let cell = &buf.rows()[0].cells()[col];
            assert_eq!(roles(&buf)[col], CellRole::Narrow, "column {col}");
            assert_eq!(
                cell.tag().colors.background_color,
                TerminalColor::Red,
                "column {col}"
            );
        }
    }
}

#[cfg(test)]
mod margin_column_tests {
    //! With DECLRMM on, ICH, DCH, IL and DL do nothing while the cursor is
    //! outside the left and right margins, and IL and DL move the cursor to
    //! the left margin when they act.

    use freminal_common::buffer_states::{
        cell_width::WidthSource,
        modes::{declrmm::Declrmm, irm::Irm},
        tchar::TChar,
        text_sizing::{TextScale, TextSizing},
    };

    use crate::buffer::{Buffer, MulticellBlock};

    /// A 10x4 buffer with every row holding `abcdefghij`, margins on columns
    /// 2 to 5 (`cdef`), and the cursor on row 1.
    fn margined_buffer() -> Buffer {
        let mut buf = Buffer::new(10, 4);
        for row in 0..4 {
            buf.cursor.pos.y = row;
            buf.cursor.pos.x = 0;
            buf.settle_wrap();
            let text: Vec<TChar> = "abcdefghij".bytes().map(TChar::Ascii).collect();
            buf.insert_text(&text);
        }
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 6);
        buf.cursor.pos.y = 1;
        buf
    }

    /// Every cell's text, row by row, and the cursor position.
    fn state(buf: &Buffer) -> (Vec<Vec<TChar>>, (usize, usize)) {
        let rows = buf
            .rows()
            .iter()
            .map(|row| row.cells().iter().map(|cell| *cell.tchar()).collect())
            .collect();
        (rows, (buf.cursor.pos.x, buf.cursor.pos.y))
    }

    fn assert_no_op_at(column: usize, op: fn(&mut Buffer, usize)) {
        let mut buf = margined_buffer();
        buf.cursor.pos.x = column;
        let before = state(&buf);
        op(&mut buf, 1);
        assert_eq!(state(&buf), before);
    }

    #[test]
    fn ich_left_of_the_left_margin_does_nothing() {
        assert_no_op_at(1, Buffer::insert_spaces);
    }

    #[test]
    fn ich_right_of_the_right_margin_does_nothing() {
        assert_no_op_at(7, Buffer::insert_spaces);
    }

    #[test]
    fn dch_left_of_the_left_margin_does_nothing() {
        assert_no_op_at(1, Buffer::delete_chars);
    }

    #[test]
    fn dch_right_of_the_right_margin_does_nothing() {
        assert_no_op_at(7, Buffer::delete_chars);
    }

    #[test]
    fn il_left_of_the_left_margin_does_nothing() {
        assert_no_op_at(1, Buffer::insert_lines);
    }

    #[test]
    fn il_right_of_the_right_margin_does_nothing() {
        assert_no_op_at(7, Buffer::insert_lines);
    }

    #[test]
    fn dl_left_of_the_left_margin_does_nothing() {
        assert_no_op_at(1, Buffer::delete_lines);
    }

    #[test]
    fn dl_right_of_the_right_margin_does_nothing() {
        assert_no_op_at(7, Buffer::delete_lines);
    }

    #[test]
    fn ich_left_of_the_left_margin_leaves_a_block_to_its_right_alone() {
        let mut buf = margined_buffer();
        buf.set_declrmm(Declrmm::Disabled);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 4;
        let sizing = TextSizing {
            scale: TextScale::new(2).expect("a valid scale"),
            ..TextSizing::default()
        };
        let block = MulticellBlock {
            text: TChar::Ascii(b'm'),
            width: 1,
            source: WidthSource::Natural,
        };
        buf.insert_multicells(sizing, &[block], Irm::Replace);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(7, 9);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 1;
        let before = state(&buf);
        buf.insert_spaces(1);
        assert_eq!(state(&buf), before);
    }

    #[test]
    fn il_inside_the_margins_moves_the_cursor_to_the_left_margin() {
        let mut buf = margined_buffer();
        buf.cursor.pos.x = 4;
        buf.insert_lines(1);
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (2, 1));
    }

    #[test]
    fn dl_inside_the_margins_moves_the_cursor_to_the_left_margin() {
        let mut buf = margined_buffer();
        buf.cursor.pos.x = 4;
        buf.delete_lines(1);
        assert_eq!((buf.cursor.pos.x, buf.cursor.pos.y), (2, 1));
    }

    #[test]
    fn il_and_dl_without_margins_move_the_cursor_to_column_zero() {
        let mut buf = margined_buffer();
        buf.set_declrmm(Declrmm::Disabled);
        buf.cursor.pos.x = 4;
        buf.insert_lines(1);
        assert_eq!(buf.cursor.pos.x, 0);
        buf.cursor.pos.x = 4;
        buf.delete_lines(1);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    #[test]
    fn il_with_a_wrap_pending_at_the_right_margin_acts() {
        let mut buf = margined_buffer();
        // A cursor that has written the last margin column rests on it with a
        // pending wrap, which is inside the margins.
        buf.cursor.pos.x = buf.scroll_region_right;
        buf.wrap_state = crate::buffer::WrapState::Pending;
        buf.insert_lines(1);
        assert_eq!(buf.cursor.pos.x, 2);
        let blank_row = &buf.rows()[1];
        assert_eq!(blank_row.cells()[2].tchar(), &TChar::Space);
    }
}

#[cfg(test)]
mod left_margin_wide_glyph_tests {
    //! ICH and DCH with the cursor on the continuation of a wide glyph whose
    //! head is left of the left margin blank the glyph whole and then act from
    //! the cursor column as for a blank cell there.

    use freminal_common::buffer_states::{modes::declrmm::Declrmm, tchar::TChar};

    use crate::buffer::Buffer;

    /// `ab中cdefgh` on a 10 column row with margins on columns 4 to 9
    /// (1-based), so the glyph's head is column 2 and its filler column 3, the
    /// left margin. The cursor is on the filler.
    fn buffer_with_glyph_across_the_left_margin() -> Buffer {
        let mut buf = Buffer::new(10, 3);
        let text: Vec<TChar> = "ab中cdefgh".chars().map(TChar::from).collect();
        buf.insert_text(&text);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(4, 9);
        buf.set_cursor_pos(Some(3), Some(0));
        buf
    }

    fn shape(buf: &Buffer) -> String {
        (0..buf.terminal_width())
            .map(|col| {
                let cell = buf.rows()[0].resolve_cell(col);
                if cell.is_head() {
                    'W'
                } else if cell.is_continuation() {
                    '~'
                } else if let TChar::Ascii(byte) = cell.tchar() {
                    char::from(*byte)
                } else {
                    '_'
                }
            })
            .collect()
    }

    #[test]
    fn dch_on_a_filler_at_the_left_margin_blanks_the_head_and_shifts_the_margin() {
        let mut buf = buffer_with_glyph_across_the_left_margin();
        buf.delete_chars(1);
        // Columns 0 and 1 are untouched, the head's column is blank, the
        // margin shifts from the cursor column, and column 9 (outside the
        // right margin) keeps its cell.
        assert_eq!(shape(&buf), "ab_cdefg_h");
    }

    #[test]
    fn ich_on_a_filler_at_the_left_margin_blanks_the_head_and_shifts_the_margin() {
        let mut buf = buffer_with_glyph_across_the_left_margin();
        buf.insert_spaces(1);
        assert_eq!(shape(&buf), "ab___cdefh");
    }
}

#[cfg(test)]
mod dch_wide_glyph_placement_tests {
    //! DCH deletes the placements over a glyph it blanks, the half outside the
    //! deleted columns included.

    use std::sync::Arc;

    use freminal_common::buffer_states::{
        format_tag::FormatTag, kitty_graphics::ImageUsageHint, modes::declrmm::Declrmm,
        tchar::TChar,
    };

    use crate::{
        buffer::{Buffer, images::native_size},
        image_store::{
            AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id,
            next_placement_instance_id,
        },
    };

    /// A one-cell sixel image over column 1 of row 0, with `a中b` stored in the
    /// row beneath it (the glyph's head is column 1, its continuation column 2).
    fn glyph_under_placement() -> (Buffer, u64) {
        text_under_placement("a中b", 1)
    }

    /// A one-cell sixel image over column `placement_col` of row 0, with `text`
    /// stored in the row beneath it. The image is placed first, as a placement
    /// overwrites the cells under it.
    fn text_under_placement(text: &str, placement_col: usize) -> (Buffer, u64) {
        let mut buf = Buffer::new(10, 4);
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
            placement_col,
            native_size(1, 1),
            ImageProtocol::Sixel,
            None,
            None,
            0,
            None,
            next_placement_instance_id(),
            None,
        );
        let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
        buf.rows[0].insert_text(0, &cells, &FormatTag::default());
        assert!(is_placed(&buf, id));
        (buf, id)
    }

    /// Row 0 holds `abcdefg中` under a placement over the glyph's head at
    /// column 7, with the right margin at column 7 so the glyph straddles it
    /// (its continuation is column 8). The cursor holds a pending wrap on the
    /// right margin, column 7.
    fn glyph_across_the_right_margin_with_a_pending_wrap() -> (Buffer, u64) {
        let (mut buf, id) = text_under_placement("abcdefg中", 7);
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(1, 8);
        buf.cursor.pos.y = 0;
        buf.cursor.pos.x = 7;
        buf.wrap_state = crate::buffer::WrapState::Pending;
        (buf, id)
    }

    #[test]
    fn ich_at_a_pending_wrap_acts_on_the_last_margin_column_and_deletes_a_placement_over_the_glyph()
    {
        let (mut buf, id) = glyph_across_the_right_margin_with_a_pending_wrap();
        buf.insert_spaces(1);
        assert!(!is_placed(&buf, id), "the glyph under it was blanked whole");
        assert_ne!(buf.rows[0].resolve_cell(7).tchar(), &TChar::from('中'));
        assert!(!buf.rows[0].resolve_cell(8).is_continuation());
        assert_eq!(buf.wrap_state(), crate::buffer::WrapState::Settled);
    }

    #[test]
    fn dch_at_a_pending_wrap_acts_on_the_last_margin_column_and_deletes_a_placement_over_the_glyph()
    {
        let (mut buf, id) = glyph_across_the_right_margin_with_a_pending_wrap();
        buf.delete_chars(1);
        assert!(!is_placed(&buf, id), "the glyph under it was blanked whole");
        assert_ne!(buf.rows[0].resolve_cell(7).tchar(), &TChar::from('中'));
        assert!(!buf.rows[0].resolve_cell(8).is_continuation());
        assert_eq!(buf.wrap_state(), crate::buffer::WrapState::Settled);
    }

    fn is_placed(buf: &Buffer, id: u64) -> bool {
        buf.placements().iter().any(|p| p.key.image_id == id)
    }

    #[test]
    fn a_placement_over_the_blanked_head_is_deleted_by_dch_on_the_continuation() {
        let (mut buf, id) = glyph_under_placement();
        buf.set_cursor_pos(Some(2), Some(0));
        buf.delete_chars(1);
        assert!(!is_placed(&buf, id));
    }

    #[test]
    fn a_placement_over_the_blanked_head_is_deleted_by_dch_ending_on_the_continuation() {
        let (mut buf, id) = glyph_under_placement();
        buf.set_cursor_pos(Some(0), Some(0));
        buf.delete_chars(2);
        assert!(!is_placed(&buf, id));
    }

    #[test]
    fn dch_of_zero_cells_on_a_continuation_leaves_the_placement_and_row() {
        let (mut buf, id) = glyph_under_placement();
        buf.set_cursor_pos(Some(2), Some(0));
        buf.delete_chars(0);
        assert!(is_placed(&buf, id));
        assert_eq!(buf.rows[0].resolve_cell(1).tchar(), &TChar::from('中'));
        assert!(buf.rows[0].resolve_cell(2).is_continuation());
    }

    #[test]
    fn ich_of_zero_cells_leaves_the_placement_and_row() {
        let (mut buf, id) = glyph_under_placement();
        buf.set_cursor_pos(Some(2), Some(0));
        buf.insert_spaces(0);
        assert!(is_placed(&buf, id));
        assert_eq!(buf.rows[0].resolve_cell(1).tchar(), &TChar::from('中'));
        assert!(buf.rows[0].resolve_cell(2).is_continuation());
    }
}

#[cfg(test)]
mod declrmm_confinement_tests {
    //! A scroll is confined to the DECSLRM columns only when the margins are
    //! narrower than the screen (xterm `xtermScroll`: `scroll_full_line` is
    //! `left == 0 && right == max_col`). With DECLRMM on and the margins at the
    //! full width the scroll moves whole rows, on both screens: the rows keep
    //! their line width and join, the placements move with them and the
    //! exposed row has default attributes.
    //!
    //! The grid is ten columns by four rows with the scroll region on rows 2
    //! and 3 (1-based), so the region bottom is screen row 2.

    use std::sync::Arc;

    use freminal_common::{
        buffer_states::{
            cursor::StateColors, format_tag::FormatTag, kitty_graphics::ImageUsageHint,
            modes::declrmm::Declrmm, tchar::TChar,
        },
        colors::TerminalColor,
    };

    use crate::{
        buffer::{Buffer, images::native_size},
        image_store::{
            AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id,
            next_placement_instance_id,
        },
        placement_store::PlacementAnchor,
        row::{LineWidth, RowJoin},
    };

    const WIDTH: usize = 10;
    const HEIGHT: usize = 4;

    /// How the left and right margins are set.
    #[derive(Clone, Copy, Debug)]
    enum Margins {
        /// DECLRMM on, no margins set.
        Unset,
        /// DECLRMM on, margins set to the whole width.
        Full,
        /// DECLRMM on, margins on columns 2 to 9 (1-based).
        Partial,
    }

    /// Which screen the grid is on.
    #[derive(Clone, Copy, Debug)]
    enum Screen {
        Primary,
        Alternate,
    }

    const FULL_FORMS: [Margins; 2] = [Margins::Unset, Margins::Full];
    const BOTH_SCREENS: [Screen; 2] = [Screen::Primary, Screen::Alternate];

    /// The grid with `abcdefghij` on every row, the region on rows 2 and 3
    /// (1-based) and the cursor at the top left.
    fn grid(screen: Screen, margins: Margins) -> Buffer {
        let mut buf = Buffer::new(WIDTH, HEIGHT);
        if matches!(screen, Screen::Alternate) {
            buf.switch_to_alternate();
        }
        let text: Vec<TChar> = "abcdefghij".chars().map(TChar::from).collect();
        for row in 0..HEIGHT {
            buf.set_cursor_pos(Some(0), Some(row));
            buf.insert_text(&text);
        }
        buf.set_declrmm(Declrmm::Enabled);
        match margins {
            Margins::Unset => {}
            Margins::Full => buf.set_left_right_margins(1, WIDTH),
            Margins::Partial => buf.set_left_right_margins(2, WIDTH - 1),
        }
        buf.set_scroll_region(2, 3);
        buf
    }

    /// The buffer row index of screen row `row`.
    fn index(buf: &Buffer, row: usize) -> usize {
        buf.rows().len() - HEIGHT + row
    }

    fn background_of(buf: &Buffer, row: usize, col: usize) -> TerminalColor {
        let idx = index(buf, row);
        buf.rows()[idx]
            .resolve_cell(col)
            .tag()
            .colors
            .background_color()
    }

    fn red_background() -> FormatTag {
        FormatTag {
            colors: StateColors::default().with_background_color(TerminalColor::Red),
            ..FormatTag::default()
        }
    }

    /// A one-cell sixel over `(row, col)`, with the row's text put back under it.
    fn place_at(buf: &mut Buffer, row: usize, col: usize) -> u64 {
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
        let idx = index(buf, row);
        buf.place_image_at(
            id,
            idx,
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

    fn anchor_of(buf: &Buffer, id: u64) -> Option<PlacementAnchor> {
        buf.placements()
            .iter()
            .find(|p| p.key.image_id == id)
            .map(|p| p.anchor)
    }

    /// The anchor of a placement at column 0 of screen row `row`.
    fn at_row(buf: &Buffer, row: usize) -> PlacementAnchor {
        PlacementAnchor::Absolute {
            origin_row: buf.rows.number_of(index(buf, row)),
            origin_col: 0,
        }
    }

    fn make_row_double_width(buf: &mut Buffer, row: usize) {
        buf.set_cursor_pos(Some(0), Some(row));
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
    }

    #[test]
    fn a_region_bottom_autowrap_marks_the_landing_row_as_a_continuation() {
        for margins in FULL_FORMS {
            let mut buf = grid(Screen::Primary, margins);
            buf.set_cursor_pos(Some(0), Some(2));
            let text: Vec<TChar> = "abcdefghijk".chars().map(TChar::from).collect();
            buf.insert_text(&text);
            let idx = index(&buf, 2);
            assert_eq!(
                buf.rows()[idx].join,
                RowJoin::ContinueLogicalLine,
                "{margins:?}"
            );
        }
    }

    #[test]
    fn a_line_feed_at_the_region_bottom_moves_a_double_width_row_up_with_its_line() {
        for screen in BOTH_SCREENS {
            for margins in FULL_FORMS {
                let mut buf = grid(screen, margins);
                make_row_double_width(&mut buf, 2);
                buf.handle_lf();
                let idx = index(&buf, 1);
                assert_eq!(
                    buf.rows()[idx].line_width,
                    LineWidth::DoubleWidth,
                    "{screen:?} {margins:?}"
                );
            }
        }
    }

    #[test]
    fn scroll_up_moves_a_double_width_row_up_with_its_line() {
        for screen in BOTH_SCREENS {
            for margins in FULL_FORMS {
                let mut buf = grid(screen, margins);
                make_row_double_width(&mut buf, 2);
                buf.scroll_region_up_n(1);
                let idx = index(&buf, 1);
                assert_eq!(
                    buf.rows()[idx].line_width,
                    LineWidth::DoubleWidth,
                    "{screen:?} {margins:?}"
                );
            }
        }
    }

    #[test]
    fn insert_and_delete_lines_move_a_sixel_placement_with_the_rows() {
        for screen in BOTH_SCREENS {
            for margins in FULL_FORMS {
                // IL on the region top pushes the placement down a row.
                let mut buf = grid(screen, margins);
                let id = place_at(&mut buf, 1, 0);
                let before = anchor_of(&buf, id);
                assert!(before.is_some());
                buf.set_cursor_pos(Some(0), Some(1));
                buf.insert_lines(1);
                let after = anchor_of(&buf, id);
                assert_eq!(
                    after,
                    Some(at_row(&buf, 2)),
                    "IL {screen:?} {margins:?}: {before:?}"
                );

                // DL on the row above the placement pulls it up a row.
                let mut buf = grid(screen, margins);
                let id = place_at(&mut buf, 2, 0);
                let before = anchor_of(&buf, id);
                buf.set_cursor_pos(Some(0), Some(1));
                buf.delete_lines(1);
                let after = anchor_of(&buf, id);
                assert_eq!(
                    after,
                    Some(at_row(&buf, 1)),
                    "DL {screen:?} {margins:?}: {before:?}"
                );
            }
        }
    }

    #[test]
    fn scroll_up_with_full_margins_exposes_a_row_with_default_attributes() {
        for margins in FULL_FORMS {
            let mut buf = grid(Screen::Primary, margins);
            buf.set_format(red_background());
            buf.scroll_region_up_n(1);
            assert_eq!(
                background_of(&buf, 2, 4),
                TerminalColor::DefaultBackground,
                "{margins:?}"
            );
        }
    }

    #[test]
    fn scroll_up_with_partial_margins_stays_confined_and_takes_the_erase_tag() {
        for screen in BOTH_SCREENS {
            let mut buf = grid(screen, Margins::Partial);
            buf.set_format(red_background());
            buf.scroll_region_up_n(1);
            assert_eq!(background_of(&buf, 2, 4), TerminalColor::Red, "{screen:?}");
            // The columns outside the margins keep their own cells.
            assert_eq!(
                background_of(&buf, 2, 0),
                TerminalColor::DefaultBackground,
                "{screen:?}"
            );
            let bottom = index(&buf, 2);
            assert_eq!(text_of(&buf, bottom), "a        j", "{screen:?}");
        }
    }

    #[test]
    fn partial_margins_keep_each_rows_line_width_and_join() {
        for screen in BOTH_SCREENS {
            let mut buf = grid(screen, Margins::Partial);
            make_row_double_width(&mut buf, 2);
            // An index scrolls only with the cursor between the margins.
            buf.set_cursor_pos(Some(3), Some(2));
            buf.handle_lf();
            let idx = index(&buf, 1);
            assert_eq!(buf.rows()[idx].line_width, LineWidth::Normal, "{screen:?}");

            let mut buf = grid(screen, Margins::Partial);
            buf.set_cursor_pos(Some(0), Some(2));
            let text: Vec<TChar> = "abcdefghijk".chars().map(TChar::from).collect();
            buf.insert_text(&text);
            let idx = index(&buf, 2);
            assert_eq!(buf.rows()[idx].join, RowJoin::NewLogicalLine, "{screen:?}");
        }
    }

    #[test]
    fn partial_margins_delete_the_placement_the_confined_scroll_overwrites() {
        for screen in BOTH_SCREENS {
            let mut buf = grid(screen, Margins::Partial);
            let id = place_at(&mut buf, 1, 4);
            buf.set_cursor_pos(Some(4), Some(1));
            buf.insert_lines(1);
            assert!(anchor_of(&buf, id).is_none(), "{screen:?}");
        }
    }

    // ── A full-screen region ────────────────────────────────────────────

    const ROW_TEXTS: [&str; 3] = ["abcdefghij", "klmnopqrst", "uvwxyz0123"];

    /// A ten by three primary grid holding `ROW_TEXTS`, the region the whole
    /// screen, and the left and right margins on columns 3 to 5 (1-based) when
    /// `margins` is `Partial`. `None` leaves DECLRMM off. The cursor is at the
    /// left of the bottom row.
    fn full_screen_grid(margins: Option<Margins>) -> Buffer {
        full_screen_grid_on(Screen::Primary, margins)
    }

    /// [`full_screen_grid`] on `screen`.
    fn full_screen_grid_on(screen: Screen, margins: Option<Margins>) -> Buffer {
        let mut buf = Buffer::new(WIDTH, 3);
        if matches!(screen, Screen::Alternate) {
            buf.switch_to_alternate();
        }
        for (row, text) in ROW_TEXTS.iter().enumerate() {
            buf.set_cursor_pos(Some(0), Some(row));
            let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
            buf.insert_text(&cells);
        }
        if let Some(margins) = margins {
            buf.set_declrmm(Declrmm::Enabled);
            match margins {
                Margins::Unset => {}
                Margins::Full => buf.set_left_right_margins(1, WIDTH),
                Margins::Partial => buf.set_left_right_margins(3, 5),
            }
        }
        buf.set_cursor_pos(Some(0), Some(2));
        buf
    }

    /// The text of buffer row `idx`, a blank cell as a space.
    fn text_of(buf: &Buffer, idx: usize) -> String {
        (0..WIDTH)
            .map(|col| {
                let cell = buf.rows()[idx].resolve_cell(col);
                let text = cell.into_utf8(buf.clusters());
                if text.is_empty() {
                    " ".to_owned()
                } else {
                    text
                }
            })
            .collect()
    }

    fn screen_texts(buf: &Buffer) -> Vec<String> {
        (0..3)
            .map(|row| text_of(buf, buf.rows().len() - 3 + row))
            .collect()
    }

    #[test]
    fn a_line_feed_at_the_bottom_with_partial_margins_moves_only_the_margin_columns() {
        let mut buf = full_screen_grid(Some(Margins::Partial));
        // An index scrolls only with the cursor between the margins.
        buf.set_cursor_pos(Some(3), Some(2));
        buf.handle_lf();
        assert_eq!(
            screen_texts(&buf),
            ["abmnofghij", "klwxypqrst", "uv   z0123"]
        );
        assert_eq!(buf.rows().len(), 3, "no row was pushed");
        assert_eq!(buf.max_scroll_offset(), 0, "nothing entered the scrollback");
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (3, 2));
    }

    #[test]
    fn an_autowrap_at_the_bottom_with_partial_margins_lands_at_the_left_margin() {
        let mut buf = full_screen_grid(Some(Margins::Partial));
        buf.set_cursor_pos(Some(4), Some(2));
        let cells: Vec<TChar> = "XYZ".chars().map(TChar::from).collect();
        buf.insert_text(&cells);
        assert_eq!(
            screen_texts(&buf),
            ["abmnofghij", "klwxXpqrst", "uvYZ z0123"]
        );
        assert_eq!(buf.rows().len(), 3, "no row was pushed");
        assert_eq!(buf.max_scroll_offset(), 0, "nothing entered the scrollback");
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (4, 2));
    }

    #[test]
    fn a_line_feed_at_the_bottom_pushes_a_row_when_the_margins_do_not_confine_it() {
        for margins in [None, Some(Margins::Unset), Some(Margins::Full)] {
            let mut buf = full_screen_grid(margins);
            buf.handle_lf();
            assert_eq!(buf.rows().len(), 4, "{margins:?}");
            assert_eq!(buf.max_scroll_offset(), 1, "{margins:?}");
            assert_eq!(
                screen_texts(&buf),
                ["klmnopqrst", "uvwxyz0123", "          "],
                "{margins:?}"
            );
        }
    }

    #[test]
    fn an_autowrap_at_the_bottom_pushes_a_row_when_the_margins_do_not_confine_it() {
        for margins in [None, Some(Margins::Unset), Some(Margins::Full)] {
            let mut buf = full_screen_grid(margins);
            buf.set_cursor_pos(Some(9), Some(2));
            let cells: Vec<TChar> = "XY".chars().map(TChar::from).collect();
            buf.insert_text(&cells);
            assert_eq!(buf.max_scroll_offset(), 1, "{margins:?}");
            assert_eq!(
                screen_texts(&buf),
                ["klmnopqrst", "uvwxyz012X", "Y         "],
                "{margins:?}"
            );
        }
    }

    // ── The bottom row of a region, and a one-row screen ─────────────────

    /// The ten by four grid of [`grid`] with the cursor on the region bottom
    /// (screen row 2), inside the margins, a red background set, and DECLRMM
    /// off when `margins` is `None`.
    fn bottom_row_grid(screen: Screen, margins: Option<Margins>) -> Buffer {
        let mut buf = grid(screen, margins.unwrap_or(Margins::Unset));
        if margins.is_none() {
            buf.set_declrmm(Declrmm::Disabled);
        }
        buf.set_format(red_background());
        buf.set_cursor_pos(Some(3), Some(2));
        buf
    }

    const BOTTOM_ROW_FORMS: [Option<Margins>; 3] =
        [None, Some(Margins::Full), Some(Margins::Partial)];

    /// The text and the background of the bottom row's column 4 after IL or DL
    /// cleared it: the whole row with default attributes, or the margin
    /// columns (1 to 8) with the erase tag.
    fn cleared_bottom_row(margins: Option<Margins>) -> (&'static str, TerminalColor) {
        match margins {
            Some(Margins::Partial) => ("a        j", TerminalColor::Red),
            _ => ("          ", TerminalColor::DefaultBackground),
        }
    }

    #[test]
    fn insert_and_delete_lines_on_the_region_bottom_clear_the_row() {
        for screen in BOTH_SCREENS {
            for margins in BOTTOM_ROW_FORMS {
                let (text, fill) = cleared_bottom_row(margins);
                let left_margin = usize::from(matches!(margins, Some(Margins::Partial)));
                for insert in [true, false] {
                    let mut buf = bottom_row_grid(screen, margins);
                    if insert {
                        buf.insert_lines(1);
                    } else {
                        buf.delete_lines(1);
                    }
                    let label = format!("{screen:?} {margins:?} insert {insert}");
                    let top = index(&buf, 0);
                    assert_eq!(text_of(&buf, top), "abcdefghij", "{label}");
                    assert_eq!(text_of(&buf, top + 1), "abcdefghij", "{label}");
                    assert_eq!(text_of(&buf, top + 2), text, "{label}");
                    assert_eq!(text_of(&buf, top + 3), "abcdefghij", "{label}");
                    assert_eq!(background_of(&buf, 2, 4), fill, "{label}");
                    assert_eq!(buf.cursor().pos.x, left_margin, "{label}");
                    assert_eq!(buf.cursor().pos.y, index(&buf, 2), "{label}");
                }
            }
        }
    }

    #[test]
    fn insert_and_delete_lines_on_the_region_bottom_delete_a_placement_over_the_row() {
        for screen in BOTH_SCREENS {
            for margins in BOTTOM_ROW_FORMS {
                for insert in [true, false] {
                    let mut buf = bottom_row_grid(screen, margins);
                    let id = place_at(&mut buf, 2, 4);
                    assert!(anchor_of(&buf, id).is_some());
                    if insert {
                        buf.insert_lines(1);
                    } else {
                        buf.delete_lines(1);
                    }
                    assert!(
                        anchor_of(&buf, id).is_none(),
                        "{screen:?} {margins:?} insert {insert}"
                    );
                }
            }
        }
    }

    #[test]
    fn insert_and_delete_lines_one_row_above_the_bottom_still_shift_the_rows() {
        for screen in BOTH_SCREENS {
            let mut buf = bottom_row_grid(screen, None);
            buf.set_cursor_pos(Some(0), Some(1));
            buf.insert_lines(1);
            let top = index(&buf, 0);
            assert_eq!(text_of(&buf, top + 1), "          ", "{screen:?}");
            assert_eq!(text_of(&buf, top + 2), "abcdefghij", "{screen:?}");

            let mut buf = bottom_row_grid(screen, None);
            buf.set_cursor_pos(Some(0), Some(1));
            buf.delete_lines(1);
            let top = index(&buf, 0);
            assert_eq!(text_of(&buf, top + 1), "abcdefghij", "{screen:?}");
            assert_eq!(text_of(&buf, top + 2), "          ", "{screen:?}");
        }
    }

    #[test]
    fn scroll_up_and_down_still_clear_one_row_of_a_two_row_region() {
        for screen in BOTH_SCREENS {
            let mut buf = bottom_row_grid(screen, None);
            buf.scroll_region_up_n(1);
            let top = index(&buf, 0);
            assert_eq!(text_of(&buf, top + 1), "abcdefghij", "{screen:?}");
            assert_eq!(text_of(&buf, top + 2), "          ", "{screen:?}");

            let mut buf = bottom_row_grid(screen, None);
            buf.scroll_region_down_n(1);
            let top = index(&buf, 0);
            assert_eq!(text_of(&buf, top + 1), "          ", "{screen:?}");
            assert_eq!(text_of(&buf, top + 2), "abcdefghij", "{screen:?}");
        }
    }

    // ── A one-row screen ────────────────────────────────────────────────

    /// A ten by one grid holding `abcdefghij`, a red background set, the
    /// cursor at column 4, and the margins on columns 3 to 5 (1-based) when
    /// `margins` is `Partial`; DECLRMM is off when it is `None`.
    fn one_row_grid(screen: Screen, margins: Option<Margins>) -> Buffer {
        let mut buf = Buffer::new(WIDTH, 1);
        if matches!(screen, Screen::Alternate) {
            buf.switch_to_alternate();
        }
        let cells: Vec<TChar> = "abcdefghij".chars().map(TChar::from).collect();
        buf.insert_text(&cells);
        if let Some(margins) = margins {
            buf.set_declrmm(Declrmm::Enabled);
            match margins {
                Margins::Unset => {}
                Margins::Full => buf.set_left_right_margins(1, WIDTH),
                Margins::Partial => buf.set_left_right_margins(3, 5),
            }
        }
        buf.set_format(red_background());
        buf.set_cursor_pos(Some(4), Some(0));
        buf
    }

    /// What the one row holds after a scroll of the row: cleared whole with
    /// default attributes, or only columns 3 to 5 (1-based) with the erase tag.
    /// `saved_lines` is how many lines the scroll put into the scrollback.
    fn cleared_one_row(buf: &Buffer, margins: Option<Margins>, saved_lines: usize) {
        let idx = buf.rows().len() - 1;
        let (text, fill) = if matches!(margins, Some(Margins::Partial)) {
            ("ab   fghij", TerminalColor::Red)
        } else {
            ("          ", TerminalColor::DefaultBackground)
        };
        assert_eq!(text_of(buf, idx), text);
        assert_eq!(
            buf.rows()[idx]
                .resolve_cell(3)
                .tag()
                .colors
                .background_color(),
            fill
        );
        assert_eq!(buf.rows().len(), 1 + saved_lines);
        assert_eq!(buf.max_scroll_offset(), saved_lines);
    }

    const ONE_ROW_FORMS: [Option<Margins>; 4] = [
        None,
        Some(Margins::Unset),
        Some(Margins::Full),
        Some(Margins::Partial),
    ];

    #[test]
    fn scroll_up_and_down_clear_the_only_row_of_a_one_row_screen() {
        for screen in BOTH_SCREENS {
            for margins in ONE_ROW_FORMS {
                let mut buf = one_row_grid(screen, margins);
                buf.scroll_region_up_n(1);
                // SU saves the line on the primary screen unless partial
                // margins confine the scroll to columns.
                let saved = usize::from(
                    matches!(screen, Screen::Primary) && !matches!(margins, Some(Margins::Partial)),
                );
                cleared_one_row(&buf, margins, saved);

                let mut buf = one_row_grid(screen, margins);
                buf.scroll_region_down_n(1);
                cleared_one_row(&buf, margins, 0);
            }
        }
    }

    #[test]
    fn reverse_index_clears_the_only_row_of_a_one_row_screen() {
        for screen in BOTH_SCREENS {
            for margins in ONE_ROW_FORMS {
                let mut buf = one_row_grid(screen, margins);
                buf.handle_ri();
                cleared_one_row(&buf, margins, 0);
            }
        }
    }

    #[test]
    fn index_clears_the_only_row_of_a_one_row_screen_unless_it_feeds_scrollback() {
        for (screen, margins) in [
            (Screen::Alternate, None),
            (Screen::Alternate, Some(Margins::Partial)),
            (Screen::Primary, Some(Margins::Partial)),
        ] {
            let mut buf = one_row_grid(screen, margins);
            buf.handle_ind();
            cleared_one_row(&buf, margins, 0);
        }
    }

    #[test]
    fn an_autowrap_clears_the_only_row_of_a_one_row_screen_unless_it_feeds_scrollback() {
        // Partial margins: X sits on the right margin, Y wraps to the left
        // margin after the margin columns are cleared.
        for screen in BOTH_SCREENS {
            let mut buf = one_row_grid(screen, Some(Margins::Partial));
            let cells: Vec<TChar> = "XY".chars().map(TChar::from).collect();
            buf.insert_text(&cells);
            assert_eq!(text_of(&buf, 0), "abY  fghij", "{screen:?}");
            assert_eq!(buf.rows().len(), 1, "{screen:?}");
            assert_eq!(buf.max_scroll_offset(), 0, "{screen:?}");
        }
        // Whole row: the alternate screen clears it and Y starts the row.
        let mut buf = one_row_grid(Screen::Alternate, None);
        buf.set_cursor_pos(Some(9), Some(0));
        let cells: Vec<TChar> = "XY".chars().map(TChar::from).collect();
        buf.insert_text(&cells);
        assert_eq!(text_of(&buf, 0), "Y         ");
        assert_eq!(buf.rows().len(), 1);
    }

    #[test]
    fn a_primary_line_feed_on_a_one_row_screen_still_pushes_to_scrollback() {
        for margins in [None, Some(Margins::Unset), Some(Margins::Full)] {
            let mut buf = one_row_grid(Screen::Primary, margins);
            buf.handle_lf();
            assert_eq!(buf.max_scroll_offset(), 1, "{margins:?}");
            assert_eq!(text_of(&buf, 0), "abcdefghij", "{margins:?}");
            assert_eq!(text_of(&buf, 1), "          ", "{margins:?}");
        }
    }

    // ── The cursor outside the left and right margins ────────────────────

    /// The buffer row index of row `row` of the three-row grid.
    fn screen_index(buf: &Buffer, row: usize) -> usize {
        buf.rows().len() - 3 + row
    }

    fn assert_screen_untouched(buf: &Buffer, label: &str) {
        assert_eq!(screen_texts(buf), ROW_TEXTS, "{label}");
        assert_eq!(buf.rows().len(), 3, "{label}");
        assert_eq!(buf.max_scroll_offset(), 0, "{label}");
    }

    #[test]
    fn an_index_with_the_cursor_outside_the_margins_moves_the_cursor_without_scrolling() {
        for screen in BOTH_SCREENS {
            for outside in [0, 7] {
                let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
                buf.set_cursor_pos(Some(outside), Some(2));
                buf.handle_lf();
                assert_screen_untouched(&buf, &format!("{screen:?} LF at column {outside}"));
                assert_eq!(buf.cursor().pos.y, screen_index(&buf, 2), "{screen:?} LF");

                let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
                buf.set_cursor_pos(Some(outside), Some(2));
                buf.handle_nel();
                assert_screen_untouched(&buf, &format!("{screen:?} NEL at column {outside}"));
                assert_eq!(
                    (buf.cursor().pos.x, buf.cursor().pos.y),
                    (0, screen_index(&buf, 2)),
                    "{screen:?} NEL at column {outside} returns the carriage"
                );

                // Above the bottom margin the index still moves the cursor down.
                let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
                buf.set_cursor_pos(Some(outside), Some(0));
                buf.handle_lf();
                assert_eq!(
                    buf.cursor().pos.y,
                    screen_index(&buf, 1),
                    "{screen:?} LF above"
                );
            }
        }
    }

    #[test]
    fn a_reverse_index_with_the_cursor_outside_the_margins_moves_the_cursor_without_scrolling() {
        for screen in BOTH_SCREENS {
            for outside in [0, 7] {
                let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
                buf.set_cursor_pos(Some(outside), Some(0));
                buf.handle_ri();
                assert_screen_untouched(&buf, &format!("{screen:?} RI at column {outside}"));
                assert_eq!(buf.cursor().pos.y, screen_index(&buf, 0), "{screen:?} RI");

                let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
                buf.set_cursor_pos(Some(outside), Some(2));
                buf.handle_ri();
                assert_eq!(
                    buf.cursor().pos.y,
                    screen_index(&buf, 1),
                    "{screen:?} RI below"
                );
            }
        }
    }

    #[test]
    fn an_index_and_a_reverse_index_inside_the_margins_still_scroll() {
        for screen in BOTH_SCREENS {
            let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
            buf.set_cursor_pos(Some(2), Some(2));
            buf.handle_lf();
            assert_eq!(
                screen_texts(&buf),
                ["abmnofghij", "klwxypqrst", "uv   z0123"],
                "{screen:?}"
            );

            let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
            buf.set_cursor_pos(Some(4), Some(0));
            buf.handle_ri();
            assert_eq!(
                screen_texts(&buf),
                ["ab   fghij", "klcdepqrst", "uvmnoz0123"],
                "{screen:?}"
            );
        }
    }

    #[test]
    fn an_autowrap_from_outside_the_margins_stays_on_the_bottom_row_at_the_left_margin() {
        // The text starts right of the right margin, so it runs to the screen
        // edge (X and Y), and the wrap is a cursor down that stops at the
        // bottom margin (xterm `WrapLine` -> `xtermIndex`) and returns to the
        // left margin: Z overwrites column 2 of the same row.
        for screen in BOTH_SCREENS {
            let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
            buf.set_cursor_pos(Some(8), Some(2));
            let cells: Vec<TChar> = "XYZ".chars().map(TChar::from).collect();
            buf.insert_text(&cells);
            assert_eq!(
                screen_texts(&buf),
                ["abcdefghij", "klmnopqrst", "uvZxyz01XY"],
                "{screen:?}"
            );
            assert_eq!(buf.rows().len(), 3, "{screen:?}");
            assert_eq!(buf.max_scroll_offset(), 0, "{screen:?}");
            assert_eq!(
                (buf.cursor().pos.x, buf.cursor().pos.y),
                (3, screen_index(&buf, 2)),
                "{screen:?}"
            );
        }
    }

    #[test]
    fn an_autowrap_that_starts_left_of_the_margins_still_scrolls_at_the_right_margin() {
        // The text runs from column 0 to the right margin, so the cursor is
        // inside the margins when it wraps.
        for screen in BOTH_SCREENS {
            let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
            buf.set_cursor_pos(Some(0), Some(2));
            let cells: Vec<TChar> = "ABCDEF".chars().map(TChar::from).collect();
            buf.insert_text(&cells);
            assert_eq!(
                screen_texts(&buf),
                ["abmnofghij", "klCDEpqrst", "ABF  z0123"],
                "{screen:?}"
            );
            assert_eq!(buf.max_scroll_offset(), 0, "{screen:?}");
        }
    }

    // ── Full margins behave as no margins ────────────────────────────────

    #[test]
    fn reverse_index_and_scroll_down_move_a_double_width_row_down_with_its_line() {
        for screen in BOTH_SCREENS {
            for margins in FULL_FORMS {
                let mut buf = grid(screen, margins);
                make_row_double_width(&mut buf, 1);
                buf.set_cursor_pos(Some(0), Some(1));
                buf.handle_ri();
                let idx = index(&buf, 2);
                assert_eq!(
                    buf.rows()[idx].line_width,
                    LineWidth::DoubleWidth,
                    "RI {screen:?} {margins:?}"
                );

                let mut buf = grid(screen, margins);
                make_row_double_width(&mut buf, 1);
                buf.scroll_region_down_n(1);
                let idx = index(&buf, 2);
                assert_eq!(
                    buf.rows()[idx].line_width,
                    LineWidth::DoubleWidth,
                    "SD {screen:?} {margins:?}"
                );
            }
        }
    }

    #[test]
    fn whole_row_scrolls_expose_a_row_with_default_attributes() {
        for margins in FULL_FORMS {
            // SD and RI expose the top row of the region (row 1).
            let mut buf = grid(Screen::Primary, margins);
            buf.set_format(red_background());
            buf.scroll_region_down_n(1);
            assert_eq!(
                background_of(&buf, 1, 4),
                TerminalColor::DefaultBackground,
                "SD {margins:?}"
            );

            let mut buf = grid(Screen::Primary, margins);
            buf.set_format(red_background());
            buf.set_cursor_pos(Some(0), Some(1));
            buf.handle_ri();
            assert_eq!(
                background_of(&buf, 1, 4),
                TerminalColor::DefaultBackground,
                "RI {margins:?}"
            );

            // LF and an autowrap at the region bottom expose row 2.
            let mut buf = grid(Screen::Primary, margins);
            buf.set_format(red_background());
            buf.set_cursor_pos(Some(0), Some(2));
            buf.handle_lf();
            assert_eq!(
                background_of(&buf, 2, 4),
                TerminalColor::DefaultBackground,
                "LF {margins:?}"
            );

            let mut buf = grid(Screen::Primary, margins);
            buf.set_format(red_background());
            buf.set_cursor_pos(Some(0), Some(2));
            let text: Vec<TChar> = "abcdefghijk".chars().map(TChar::from).collect();
            buf.insert_text(&text);
            assert_eq!(
                background_of(&buf, 2, 4),
                TerminalColor::DefaultBackground,
                "wrap {margins:?}"
            );
        }
    }

    #[test]
    fn insert_and_delete_lines_move_line_width_and_keep_the_top_slot_join() {
        for screen in BOTH_SCREENS {
            for margins in FULL_FORMS {
                let label = format!("{screen:?} {margins:?}");
                // IL on row 1 pushes the double-width row 1 down to row 2.
                let mut buf = grid(screen, margins);
                make_row_double_width(&mut buf, 1);
                let top = index(&buf, 1);
                buf.rows[top].join = RowJoin::ContinueLogicalLine;
                buf.set_cursor_pos(Some(0), Some(1));
                buf.insert_lines(1);
                assert_eq!(buf.rows()[top].line_width, LineWidth::Normal, "IL {label}");
                assert_eq!(
                    buf.rows()[top + 1].line_width,
                    LineWidth::DoubleWidth,
                    "IL {label}"
                );
                assert_eq!(
                    buf.rows()[top].join,
                    RowJoin::ContinueLogicalLine,
                    "IL keeps the top slot's join {label}"
                );

                // DL on row 1 pulls the double-width row 2 up to row 1.
                let mut buf = grid(screen, margins);
                make_row_double_width(&mut buf, 2);
                let top = index(&buf, 1);
                buf.rows[top].join = RowJoin::ContinueLogicalLine;
                buf.set_cursor_pos(Some(0), Some(1));
                buf.delete_lines(1);
                assert_eq!(
                    buf.rows()[top].line_width,
                    LineWidth::DoubleWidth,
                    "DL {label}"
                );
                assert_eq!(
                    buf.rows()[top].join,
                    RowJoin::ContinueLogicalLine,
                    "DL keeps the top slot's join {label}"
                );
            }
        }
    }

    #[test]
    fn the_cleared_bottom_row_keeps_the_join_of_its_slot() {
        for screen in BOTH_SCREENS {
            for margins in FULL_FORMS {
                for insert in [true, false] {
                    let mut buf = grid(screen, margins);
                    let bottom = index(&buf, 2);
                    buf.rows[bottom].join = RowJoin::ContinueLogicalLine;
                    buf.set_cursor_pos(Some(0), Some(2));
                    if insert {
                        buf.insert_lines(1);
                    } else {
                        buf.delete_lines(1);
                    }
                    assert_eq!(
                        buf.rows()[bottom].join,
                        RowJoin::ContinueLogicalLine,
                        "{screen:?} {margins:?} insert {insert}"
                    );
                    assert_eq!(text_of(&buf, bottom), "          ");
                }
            }
        }
    }

    #[test]
    fn next_line_indexes_from_the_current_column_then_returns_the_carriage() {
        for screen in BOTH_SCREENS {
            // Inside the margins the margin columns scroll, and the cursor
            // returns to column 0 afterwards.
            let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
            buf.set_cursor_pos(Some(3), Some(2));
            buf.handle_nel();
            assert_eq!(
                screen_texts(&buf),
                ["abmnofghij", "klwxypqrst", "uv   z0123"],
                "{screen:?}"
            );
            assert_eq!(
                (buf.cursor().pos.x, buf.cursor().pos.y),
                (0, screen_index(&buf, 2)),
                "{screen:?}"
            );

            // Right of the margins nothing scrolls, and the carriage returns.
            let mut buf = full_screen_grid_on(screen, Some(Margins::Partial));
            buf.set_cursor_pos(Some(8), Some(2));
            buf.handle_nel();
            assert_screen_untouched(&buf, &format!("{screen:?}"));
            assert_eq!(
                (buf.cursor().pos.x, buf.cursor().pos.y),
                (0, screen_index(&buf, 2)),
                "{screen:?}"
            );

            // With the left margin at column 1, column 0 is inside the
            // margins, so only the order of index and carriage return decides
            // that a cursor right of them does not scroll.
            let mut buf = full_screen_grid_on(screen, None);
            buf.set_declrmm(Declrmm::Enabled);
            buf.set_left_right_margins(1, 5);
            buf.set_cursor_pos(Some(8), Some(2));
            buf.handle_nel();
            assert_screen_untouched(&buf, &format!("{screen:?} margins 1-5"));
            assert_eq!(
                (buf.cursor().pos.x, buf.cursor().pos.y),
                (0, screen_index(&buf, 2)),
                "{screen:?} margins 1-5"
            );
        }
    }
}
