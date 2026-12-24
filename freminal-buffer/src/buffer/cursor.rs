// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Cursor position and state operations for [`Buffer`].
//!
//! Covers absolute cursor placement (`set_cursor_pos`, `set_cursor_pos_raw`),
//! relative movement (`move_cursor_relative`), screen-coordinate projection
//! (`get_cursor_screen_pos`, `cursor_screen_y`), and DECSC/DECRC save/restore.

use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cursor::{CursorPos, CursorState},
    modes::{declrmm::Declrmm, decom::Decom},
    row_number::RowNumber,
};

use crate::row::{RowJoin, RowOrigin};

use super::clamped_offset;
use crate::buffer::Buffer;

/// Whether the cursor is holding a pending wrap, the state xterm keeps in its
/// `do_wrap` flag.
///
/// A print that reaches the last column of its line leaves the cursor on that
/// column, `Pending`: the next printable character wraps to the next line
/// before it is written. The cursor column never passes the last column of the
/// line it is on, so a column is always a cell that exists.
///
/// Anything that places the cursor leaves it `Settled`, a cursor addressed to
/// the column after a DECLRMM right margin included: that column is an
/// ordinary one, to the right of the margin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WrapState {
    /// The cursor sat on a real column; the next print stays on the row.
    Settled,
    /// The cursor had written the last column; the next print wraps.
    Pending,
}

/// A DECSC-saved cursor.
///
/// DECSC saves the cursor's *screen* position, not a place in the content:
/// xterm stores `screen->cur_row`, a row relative to the top of
/// the screen, and DECRC restores it through `CursorSet`, which clamps it to
/// the screen. The VT510 manual defines the saved item only as "cursor
/// position" on a terminal that has no scrollback.
///
/// `cursor.pos` is therefore in **screen coordinates** (row 0 is the top of
/// the visible window), unlike the live cursor, whose `pos.y` indexes the
/// retained rows. Because the saved row never names a stored row, scrolling,
/// eviction and a switch between the primary and alternate screens cannot
/// invalidate it.
///
/// A resize is the exception: it changes which screen row holds a given
/// cell (reflow re-wraps it, a taller window pulls rows back from
/// scrollback, a shorter one pushes them out), so the slot follows its cell
/// through [`Buffer::set_size`]. See [`SavedCursorPin`].
///
/// Each screen has its own slot (`Buffer::saved_cursor` for the active screen,
/// `ParkedScreen::saved_cursor` for the parked one), so a switch parks the
/// outgoing screen's slot with it rather than carrying it across; a DECSC on
/// one screen is never restored by a DECRC on the other.
///
/// DECSC also saves the pending-wrap flag and DECRC restores it (xterm
/// `CursorSave`/`CursorRestore` keep `do_wrap` in `DECSC_FLAGS`; Ghostty and
/// `WezTerm` do the same). A resize that leaves the saved cell short of the
/// line's last column converts pending wrap into the column after the cell.
#[derive(Debug, Clone)]
pub(in crate::buffer) struct SavedCursor {
    /// The cursor state at the time of the save, with `pos` in screen
    /// coordinates.
    pub(in crate::buffer) cursor: CursorState,
    /// The origin-mode (DECOM) state at the time of the save. xterm's
    /// `DECSC_FLAGS` include `ORIGIN`, so DECRC restores it.
    pub(in crate::buffer) decom: Decom,
    /// Whether the cursor held a pending wrap at the time of the save. The
    /// column is the cursor's own, the last column written when `Pending`.
    pub(in crate::buffer) wrap: WrapState,
}

/// Where a screen's saved cursor sits for the duration of a resize.
///
/// The slot is kept in screen coordinates, which a resize invalidates, so
/// [`Buffer::set_size`] pins the saved cell to its row number and column
/// first, carries that through the reflow, height change and eviction like
/// the live cursor, and reads it back as screen coordinates afterwards
/// ([`Buffer::settle_saved_cursor`]). This is Ghostty's `saved_cursor_pin`
/// (`Screen.zig` `resize`); xterm's `AdjustSavedCursor` is the same idea for
/// the one case it handles, rows pulled back from scrollback.
#[derive(Debug, Clone, Copy)]
pub(in crate::buffer) enum SavedCursorPin {
    /// The saved cell, as a row of the screen's row store and a column.
    /// Row numbers survive eviction and popped rows; a reflow translates it.
    Cell { row: RowNumber, x: usize },
    /// The cell's row was dropped as blank padding below the cursor, so it is
    /// below every stored row. The slot keeps its screen position, clamped into
    /// the new height.
    Dropped,
    /// The reflow could not place the cell.
    Lost,
}

impl Buffer {
    /// The column at which a print on buffer row `row_idx` wraps when it
    /// starts at the left margin, as `insert_text` computes it (see
    /// [`Buffer::line_bounds`]). A cursor on the column before this holds a
    /// pending wrap.
    pub(in crate::buffer) fn wrap_column_for_row(&self, row_idx: usize) -> usize {
        let (_, left) = self.base_wrap_bounds();
        self.line_bounds(self.row_line_width(row_idx), left).0
    }

    /// Whether the cursor holds a pending wrap: a print reached the last
    /// column of its line and the next printable character wraps first.
    #[must_use]
    pub const fn wrap_state(&self) -> WrapState {
        self.wrap_state
    }

    /// Put back a wrap state read earlier with [`Buffer::wrap_state`], after an
    /// operation that places the cursor again (which settles it) but must not
    /// change it, as xterm's soft reset leaves the live wrap flag alone. The
    /// caller restores the column the state was read at.
    pub const fn set_wrap_state(&mut self, state: WrapState) {
        self.wrap_state = state;
    }

    /// Record that the cursor was placed on a column: nothing is pending.
    pub(in crate::buffer) const fn settle_wrap(&mut self) {
        self.wrap_state = WrapState::Settled;
    }

    /// The column the next print starts at: the cursor's column, or the one
    /// after it while a wrap is pending (the line's end, where the print
    /// wraps).
    pub(in crate::buffer) const fn next_write_column(&self) -> usize {
        match self.wrap_state {
            WrapState::Pending => self.cursor.pos.x + 1,
            WrapState::Settled => self.cursor.pos.x,
        }
    }

    /// Leave the cursor on row `row_idx` after a write that ended before
    /// column `col`, on a line that ends at `line_end` (a wrap column, so one
    /// past its last column).
    ///
    /// A write that reached the end leaves the cursor on the line's last
    /// column with a pending wrap; any other leaves it on `col`, settled.
    pub(in crate::buffer) const fn leave_cursor_after_write(
        &mut self,
        row_idx: usize,
        col: usize,
        line_end: usize,
    ) {
        let end = if line_end < self.width {
            line_end
        } else {
            self.width
        };
        self.cursor.pos.y = row_idx;
        if end > 0 && col >= end {
            self.cursor.pos.x = end - 1;
            self.wrap_state = WrapState::Pending;
        } else {
            self.cursor.pos.x = col;
            self.wrap_state = WrapState::Settled;
        }
    }

    /// Pin the saved cursor's cell ahead of a resize, or `None` when there is
    /// nothing to follow: no saved cursor, or one saved below every stored
    /// row (blank screen space no text occupies), which keeps its screen
    /// position.
    pub(in crate::buffer) fn pin_saved_cursor(&self) -> Option<SavedCursorPin> {
        let saved = self.saved_cursor.as_ref()?;
        let index = self.visible_window_start(0) + saved.cursor.pos.y;
        (index < self.rows.len()).then(|| SavedCursorPin::Cell {
            row: self.rows.number_of(index),
            x: saved.cursor.pos.x,
        })
    }

    /// Read a pinned saved cursor back as screen coordinates, once the
    /// resize has settled the dimensions and the rows.
    ///
    /// When the cell left the active area (evicted, or in scrollback now) the
    /// slot goes to the top-left with no pending wrap, as Ghostty does. A
    /// cell held in pending wrap that is no longer in the last column loses
    /// the pending state and its column advances by one, so the next print
    /// lands where it would have wrapped to (Ghostty `Screen.resize`).
    ///
    /// A cell whose row was dropped as blank padding keeps its screen position,
    /// clamped into the new height, and the same wrap rule applies against the
    /// last column of the row it is clamped onto: a pending wrap survives only
    /// if the cell is still at that edge, so a simultaneous width increase
    /// cannot leave a pending wrap away from it.
    pub(in crate::buffer) fn settle_saved_cursor(&mut self, pin: Option<SavedCursorPin>) {
        let Some(pin) = pin else {
            return;
        };
        // Where the slot lands on the screen: its row and its column before
        // the wrap rule below. `None` sends it to the top-left.
        let placed = match pin {
            SavedCursorPin::Cell { row, x } => row
                .rows_after(self.rows.base())
                .and_then(|index| index.checked_sub(self.visible_window_start(0)))
                .filter(|&y| y < self.height)
                .map(|y| (y, x)),
            // The row is below every stored row, so the slot keeps its screen
            // position, clamped into the new height. DECRC would clamp it
            // anyway; clamping now keeps the slot a valid screen row for
            // anything that reads it before then.
            SavedCursorPin::Dropped => self.saved_cursor.as_ref().map(|saved| {
                (
                    saved.cursor.pos.y.min(self.height.saturating_sub(1)),
                    saved.cursor.pos.x,
                )
            }),
            SavedCursorPin::Lost => None,
        };
        let last_screen_column = self.width.saturating_sub(1);
        let last_column = placed.map_or(last_screen_column, |(y, _)| {
            self.wrap_column_for_row(self.visible_window_start(0) + y)
                .saturating_sub(1)
        });
        let Some(saved) = self.saved_cursor.as_mut() else {
            return;
        };
        if let Some((y, x)) = placed {
            saved.cursor.pos.y = y;
            // A pending wrap survives only while its cell is exactly at the
            // edge; a cell that settled left or right of it becomes the next
            // column (bounded by the screen), as Ghostty's resize does.
            if saved.wrap == WrapState::Pending && x != last_column {
                saved.cursor.pos.x = (x + 1).min(last_screen_column);
                saved.wrap = WrapState::Settled;
            } else {
                saved.cursor.pos.x = x.min(last_screen_column);
            }
        } else {
            saved.cursor.pos = CursorPos::default();
            saved.wrap = WrapState::Settled;
        }
    }

    /// Logical number of the oldest retained row of the active screen.
    ///
    /// Row `i` of [`Self::rows`] is numbered `row_base() + i`. Advances when
    /// rows are evicted from the front; never moves backwards.
    #[must_use]
    pub const fn row_base(&self) -> RowNumber {
        self.rows.base()
    }

    /// The retained scrollback of the active screen as the logical numbers
    /// `(oldest retained row, first visible row)`: the rows numbered from the
    /// first up to, not including, the second are the scrollback. `None` on
    /// the alternate screen, which has no scrollback.
    ///
    /// Scrolling output moves the second number forward and eviction at the
    /// scrollback limit moves both. The second number can move *backwards*
    /// when a taller window pulls scrollback rows back into view, so a caller
    /// should compare it for inequality rather than for advance.
    #[must_use]
    pub fn scrollback_extent(&self) -> Option<(RowNumber, RowNumber)> {
        if self.kind == BufferType::Alternate {
            return None;
        }
        Some((
            self.rows.base(),
            self.rows.number_of(self.visible_window_start(0)),
        ))
    }

    /// Logical number the next row appended to the active screen will get:
    /// `row_base() + rows().len()`.
    #[must_use]
    pub fn next_row_number(&self) -> RowNumber {
        self.rows.next_number()
    }

    /// The live row-number span `(base, next_number)` of the *parked* store of
    /// `screen`, or `None` when `screen` is the active screen or has never been
    /// parked (the alternate screen before its first use).
    ///
    /// A row of the parked screen is numbered `n` and still retained iff
    /// `base <= n < next_number`. This lets a caller that keeps state anchored
    /// to a parked screen's rows (the kitty placement maps) judge that state
    /// after a resize that trimmed or evicted rows of the parked store.
    #[must_use]
    pub fn parked_row_span(&self, screen: BufferType) -> Option<(RowNumber, RowNumber)> {
        if screen == self.kind {
            return None;
        }
        let parked = match screen {
            BufferType::Primary => self.parked_primary.as_ref(),
            BufferType::Alternate => self.parked_alternate.as_ref(),
        }?;
        Some((parked.rows.base(), parked.rows.next_number()))
    }

    /// Logical number of the row at retained index `index` of the active screen.
    ///
    /// Plain arithmetic: it does not check that `index` is in range.
    #[must_use]
    pub fn row_number_at(&self, index: usize) -> RowNumber {
        self.rows.number_of(index)
    }

    /// Retained index of the row numbered `number`, or `None` if it is no
    /// longer (or not yet) stored on the active screen: evicted, past the end,
    /// or numbered in the other screen's namespace.
    #[must_use]
    pub fn row_index_of(&self, number: RowNumber) -> Option<usize> {
        self.rows.index_of(number)
    }

    /// Logical number of the row the cursor is on.
    #[must_use]
    pub fn cursor_row_number(&self) -> RowNumber {
        self.rows.number_of(self.cursor.pos.y)
    }

    /// Set the cursor to an absolute buffer position without any DECOM or
    /// screen-relative translation.
    ///
    /// The position is clamped to the current buffer dimensions, not to the
    /// live window: `y` is a retained index and may name a scrollback row, so
    /// a caller must pass one that is already on screen.  Used by the iTerm2
    /// `doNotMoveCursor` restore, which clamps its row to the live window first.
    /// The kitty `C=1` rule never reaches it: that placement does not move the
    /// cursor or scroll.
    pub fn set_cursor_pos_raw(&mut self, pos: CursorPos) {
        self.cursor.pos.x = if self.width > 0 {
            pos.x.min(self.width - 1)
        } else {
            0
        };
        self.cursor.pos.y = pos.y.min(self.rows.len().saturating_sub(1));
        self.settle_wrap();
    }

    /// Set the [`LineWidth`](crate::row::LineWidth) attribute on the row under the cursor.
    ///
    /// This is the buffer-level primitive called by the terminal handler in
    /// response to `ESC # 3` (double-height top), `ESC # 4` (double-height
    /// bottom), `ESC # 5` (single-width), and `ESC # 6` (double-width).
    ///
    /// The row is marked dirty so the next snapshot rebuild re-flattens it.
    ///
    /// When the row's size changes to double width or double height, a cursor
    /// past half the screen width goes to that column (xterm `repaint_line`).
    /// A pending wrap is left as it is. A switch back to single width, a repeat
    /// of the current size, and a screen with left and right margins leave the
    /// cursor where it is.
    ///
    /// The terminal never calls this while left and right margin mode is set,
    /// because the line-size controls are ignored then. The margins-set branch
    /// keeps the primitive faithful to xterm's `repaint_line` for direct
    /// callers.
    pub fn set_cursor_line_width(&mut self, lw: crate::row::LineWidth) {
        let row_idx = self.cursor.pos.y;
        if let Some(row) = self.rows.get_mut(row_idx)
            && row.line_width != lw
        {
            row.line_width = lw;
            row.dirty = true;
            if lw.is_double_width() && self.declrmm_enabled != Declrmm::Enabled {
                self.cursor.pos.x = self.cursor.pos.x.min(self.width / 2);
            }
            // A double-size row cannot hold a block scaled above one, so the
            // ones that touch it are erased, on every row they cover. Going
            // back to a normal row changes nothing.
            if lw != crate::row::LineWidth::Normal {
                self.erase_scaled_blocks_on_row(row_idx);
            }
        }
    }

    /// Make every row of the active screen single width, single height.
    ///
    /// The rows are the `height` rows of the live window, the ones the PTY
    /// thread operates on. Scrollback rows and the parked other screen keep
    /// their size, as in xterm's `xterm_ResetDouble` (`doublechr.c`), which
    /// walks the current screen only. A row that changes is marked dirty, as
    /// [`Self::set_cursor_line_width`] does. The cursor and its pending wrap
    /// are not touched.
    ///
    /// The VT510 manual (DECLRMM) says setting left and right margin mode
    /// sets "all line attributes" to single width, single height. xterm's
    /// loop (`row < max_row`) skips the bottom row; this resets it too, as
    /// the manual says.
    pub fn reset_line_sizes(&mut self) {
        let start = self.visible_window_start(0);
        let end = (start + self.height).min(self.rows.len());
        for row_idx in start..end {
            if let Some(row) = self.rows.get_mut(row_idx)
                && row.line_width != crate::row::LineWidth::Normal
            {
                row.line_width = crate::row::LineWidth::Normal;
                row.dirty = true;
            }
        }
    }

    /// Return the cursor position in **screen coordinates** (0-indexed, relative
    /// to the top of the visible window).
    ///
    /// Unlike `get_cursor().pos.y`, which is an absolute index into `self.rows`,
    /// this subtracts `visible_window_start()` so the result is always in the
    /// range `0..height` and matches what the GUI painter expects.
    #[must_use]
    pub fn cursor_screen_pos(&self) -> CursorPos {
        let screen_y = self.cursor_screen_y();
        CursorPos {
            x: self.cursor.pos.x,
            y: screen_y,
        }
    }

    /// Retained index of the row at 0-based screen row `screen_row` of the live
    /// window (the one the PTY thread operates on), or `None` when that screen
    /// row does not exist: it is at or past the screen height, or the buffer has
    /// not grown a row there yet.
    ///
    /// The inverse of the subtraction in [`Self::cursor_screen_pos`]. Use it to
    /// resolve a protocol coordinate that names a screen cell (kitty graphics
    /// `d=p`/`d=q`) to a row of [`Self::rows`], rather than treating the screen
    /// coordinate as a buffer index, which is wrong whenever scrollback exists.
    #[must_use]
    pub fn screen_row_index(&self, screen_row: usize) -> Option<usize> {
        if screen_row >= self.height {
            return None;
        }
        let index = self.visible_window_start(0) + screen_row;
        (index < self.rows.len()).then_some(index)
    }

    /// Move cursor to absolute position (CUP, HVP).
    ///
    /// `x` and `y` are 0-indexed screen coordinates.  `None` means "leave this
    /// axis unchanged" (e.g. CHA only supplies x, VPA only supplies y, CUP
    /// supplies both).
    ///
    /// When DECOM (origin mode) is enabled, `y` is relative to `scroll_region_top`
    /// and is clamped to the scroll region height.  When DECOM is disabled, `y` is
    /// relative to the top of the visible window and clamped to the screen height.
    ///
    /// When DECOM is enabled and DECLRMM (left/right margin mode) is on, `x` is
    /// likewise relative to the left margin and clamped to the right margin, as
    /// in xterm's `CursorSet` (`cursor.c`).  With DECLRMM off the margins are the
    /// full width, so `x` stays an absolute column.
    pub fn set_cursor_pos(&mut self, x: Option<usize>, y: Option<usize>) {
        // `None` means "leave this axis unchanged" (e.g. CHA only supplies x,
        // VPA only supplies y, CUP supplies both).
        let new_x = match x {
            Some(col) => {
                let last_column = self.width.saturating_sub(1);
                if self.decom_enabled == Decom::OriginMode
                    && self.declrmm_enabled == Declrmm::Enabled
                {
                    self.scroll_region_left
                        .saturating_add(col)
                        .min(self.scroll_region_right)
                        .min(last_column)
                } else {
                    col.min(last_column)
                }
            }
            None => self.cursor.pos.x,
        };

        // y is a screen-relative coordinate (0 = top of visible window in normal
        // mode, or 0 = top of scroll region in DECOM mode).
        let new_buffer_y = match y {
            Some(row) => {
                if self.decom_enabled == Decom::OriginMode {
                    // DECOM: row is relative to scroll_region_top, clamped to
                    // the scroll region height.
                    let region_height = self
                        .scroll_region_bottom
                        .saturating_sub(self.scroll_region_top);
                    let clamped = row.min(region_height);
                    let screen_row = self.scroll_region_top + clamped;
                    self.visible_window_start(0) + screen_row
                } else {
                    let clamped = row.min(self.height.saturating_sub(1));
                    // PTY always operates at live bottom (scroll_offset = 0)
                    self.visible_window_start(0) + clamped
                }
            }
            None => self.cursor.pos.y,
        };

        // Ensure rows exist up to the target position
        while new_buffer_y >= self.rows.len() {
            self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
        }

        self.cursor.pos.x = new_x;
        self.cursor.pos.y = new_buffer_y;
        // Addressing a cursor places it, whichever axis it names (xterm's
        // `CursorSet` clears the wrap flag).
        self.settle_wrap();
        self.debug_assert_invariants();
    }

    /// Move the cursor to the absolute 0-indexed screen position `(x, y)`,
    /// clamped to the screen, whatever DECOM and DECLRMM say.
    ///
    /// Unlike [`Self::set_cursor_pos`] neither coordinate is relative to the
    /// scroll region or the margins. The cursor is placed, so any pending wrap
    /// is settled.
    pub fn set_cursor_screen_pos_absolute(&mut self, x: usize, y: usize) {
        let new_buffer_y = self.visible_window_start(0) + y.min(self.height.saturating_sub(1));
        while new_buffer_y >= self.rows.len() {
            self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
        }
        self.cursor.pos.x = x.min(self.width.saturating_sub(1));
        self.cursor.pos.y = new_buffer_y;
        self.settle_wrap();
        self.debug_assert_invariants();
    }

    /// Mark the cursor as holding a pending wrap, but only when it is on the
    /// column where a print leaves one (the last column of its line, as
    /// [`Self::wrap_column_for_row`] computes it). On any other column nothing
    /// changes.
    ///
    /// A buffer only ever holds a pending wrap on that column, so a caller
    /// restoring saved state must not be able to create one elsewhere.
    pub fn set_pending_wrap_at_wrap_column(&mut self) {
        let last_column = self
            .wrap_column_for_row(self.cursor.pos.y)
            .saturating_sub(1);
        if self.cursor.pos.x == last_column {
            self.wrap_state = WrapState::Pending;
        }
    }

    /// The column a cursor forward (CUF) by `dx` lands on (xterm
    /// `CursorForward`): it stops at the right margin under `DECLRMM`, unless
    /// the cursor is already right of it, when at the last screen column;
    /// otherwise at the last column of the cursor's line, which is half as far
    /// on a double-width row. The row is only looked up when the move goes past
    /// the halved last column, the one case where its width can matter.
    fn cursor_forward_target(&self, dx: i32) -> usize {
        let x = self.cursor.pos.x;
        let last_col = self.width.saturating_sub(1);
        if self.declrmm_enabled == Declrmm::Enabled {
            let limit = if x > self.scroll_region_right {
                last_col
            } else {
                self.scroll_region_right
            };
            return clamped_offset(x, dx, 0, limit);
        }
        let target = clamped_offset(x, dx, 0, last_col);
        let half = last_col / 2;
        if target > half && self.row_is_double_width(self.cursor.pos.y) {
            half
        } else {
            target
        }
    }

    /// Move cursor relatively (CUU, CUD, CUF, CUB)
    /// Move the cursor by a relative offset `(dx, dy)` in screen coordinates.
    ///
    /// Positive `dx` moves right; negative moves left. Positive `dy` moves down; negative moves
    /// up.  The cursor is clamped to the visible screen boundaries and never enters scrollback.
    /// A downward move also stops at the bottom margin unless the cursor starts below it, and an
    /// upward move at the top margin unless the cursor starts above it, as xterm's `CursorDown`
    /// and `CursorUp` do (see `vertical_target`).
    pub fn move_cursor_relative(&mut self, dx: i32, dy: i32) {
        // When DECLRMM is active and moving horizontally, clamp to the
        // left/right margins if the cursor is currently within the margin zone.
        let new_x = if dx > 0 {
            // CUF follows xterm's `CursorForward`.
            self.cursor_forward_target(dx)
        } else if self.declrmm_enabled == Declrmm::Enabled && dx != 0 {
            let cx = self.cursor.pos.x;
            if cx >= self.scroll_region_left && cx <= self.scroll_region_right {
                // Cursor is inside the margin zone: clamp to [left, right].
                clamped_offset(cx, dx, self.scroll_region_left, self.scroll_region_right)
            } else {
                // Cursor is outside the margin zone: use normal full-width clamp.
                clamped_offset(cx, dx, 0, self.width.saturating_sub(1))
            }
        } else {
            clamped_offset(self.cursor.pos.x, dx, 0, self.width.saturating_sub(1))
        };

        let current_screen_y = self.cursor_screen_y();
        let new_screen_y = self.vertical_target(current_screen_y, dy);

        // PTY always operates at live bottom (scroll_offset = 0)
        let new_buffer_y = self.visible_window_start(0) + new_screen_y;

        // Ensure rows exist
        while new_buffer_y >= self.rows.len() {
            self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
        }

        self.cursor.pos.x = new_x;
        self.cursor.pos.y = new_buffer_y;
        // CUU, CUD, CUF and CUB all clear the wrap flag, even when they stop
        // against an edge.
        self.settle_wrap();
        self.debug_assert_invariants();
    }

    /// The screen row a vertical relative move of `dy` from `screen_y` lands on.
    ///
    /// Follows xterm's `CursorDown` and `CursorUp`, which the VT510 CUD and CUU
    /// descriptions match: a cursor inside the scroll region stops at its
    /// bottom or top margin, a cursor below the region moving down stops at the
    /// last row, and one above it moving up stops at the first. A cursor above
    /// the region moving down still stops at the bottom margin, and one below
    /// it moving up at the top margin. Whether DECOM
    /// is set does not matter; only where the cursor is.
    fn vertical_target(&self, screen_y: usize, dy: i32) -> usize {
        let last_row = self.height.saturating_sub(1);
        if dy > 0 {
            let limit = if screen_y > self.scroll_region_bottom {
                last_row
            } else {
                self.scroll_region_bottom.min(last_row)
            };
            clamped_offset(screen_y, dy, 0, limit)
        } else {
            let limit = if screen_y < self.scroll_region_top {
                0
            } else {
                self.scroll_region_top
            };
            clamped_offset(screen_y, dy, limit, last_row)
        }
    }

    /// Implements DECSC – Save Cursor.
    ///
    /// Saves the cursor's **screen** position (see `SavedCursor`) together
    /// with its associated `CursorState`, the DECOM (origin mode) state and
    /// whether the cursor holds a pending wrap. The column is the cursor's
    /// own, so a cursor addressed to the column after a right margin is saved
    /// there, settled.
    pub fn save_cursor(&mut self) {
        let mut cursor = self.cursor.clone();
        cursor.pos = self.cursor_screen_pos();
        self.saved_cursor = Some(SavedCursor {
            cursor,
            decom: self.decom_enabled,
            wrap: self.wrap_state,
        });
    }

    /// Implements DECRC – Restore Cursor.
    ///
    /// Restores the previously saved cursor and the saved DECOM state. DECOM
    /// is restored directly, **without** the homing that [`Self::set_decom`]
    /// performs, because the saved position is the one that must win.
    ///
    /// If nothing has been saved on the active screen, this behaves as if a
    /// default cursor at screen home had been saved, with DECOM off: the
    /// cursor goes home with default cursor state (xterm `CursorRestoreFlags`
    /// with `sc->saved == False`, Ghostty `restoreCursor`).
    ///
    /// The saved position is screen-relative, so the cursor returns to the
    /// same screen row and column however much output has scrolled or evicted
    /// the content in between (xterm `CursorRestore`). A resize in between
    /// moves the slot with its cell (see `SavedCursorPin`), and the position
    /// is clamped to the current screen dimensions, so the cursor is never
    /// out of bounds nor placed in off-screen scrollback.
    ///
    /// With the restored DECOM on, the position is placed as xterm's
    /// `CursorRestoreFlags` places it, through `CursorSet` with the origin
    /// flag: the row is clamped to the bottom margin of the scroll region and,
    /// while DECLRMM is on, the column to the right margin. Both clamps are
    /// upper bounds only. xterm turns the saved position into an
    /// origin-relative one by subtracting the top and left margins, and
    /// `CursorSet` adds them back before it floors the result at zero, so a
    /// saved position above or left of the margins comes back where it was,
    /// not moved onto the margin. With DECOM off the position is clamped to
    /// the screen only.
    ///
    /// The saved wrap state is restored unconditionally, after the cursor is
    /// placed (xterm `CursorRestoreFlags` sets the wrap flag after
    /// `CursorSet`). A save made on a last column with a pending wrap therefore
    /// restores a pending wrap whatever the margins or the width have become
    /// since: the next printed character wraps from that column. A resize in
    /// between has already moved the slot with its cell, and turns a pending
    /// wrap whose cell is no longer on the last column into the column after
    /// it (see `settle_saved_cursor`).
    ///
    /// The slot is per screen: each screen has its own DECSC slot, parked and
    /// restored with the screen (xterm `sc[]`, Ghostty `saved_cursor` per
    /// screen). A save made on one screen is therefore **not** visible on the
    /// other, and a DECRC on a screen that has not saved behaves as above even
    /// if the other screen has.
    pub fn restore_cursor(&mut self) {
        let saved = self.saved_cursor.clone().unwrap_or_else(|| SavedCursor {
            cursor: CursorState::default(),
            decom: Decom::NormalCursor,
            wrap: WrapState::Settled,
        });
        let mut screen_y = saved.cursor.pos.y;
        let mut column = saved.cursor.pos.x;
        if saved.decom == Decom::OriginMode {
            screen_y = screen_y.min(self.scroll_region_bottom);
            if self.declrmm_enabled == Declrmm::Enabled {
                column = column.min(self.scroll_region_right);
            }
        }
        let buffer_y = self.buffer_row_for_screen_row(screen_y);

        self.cursor = saved.cursor;
        self.decom_enabled = saved.decom;
        self.cursor.pos.x = column.min(self.width.saturating_sub(1));
        self.cursor.pos.y = buffer_y;
        self.wrap_state = saved.wrap;
        self.debug_assert_invariants();
    }

    /// Index into `self.rows` of the live-window row at `screen_y`, clamped to
    /// the screen height, growing the store with `ScrollFill` rows until that
    /// row exists (as CUP does).
    ///
    /// Shared by DECRC and the alternate-screen switch, which both place the
    /// cursor at a screen row recorded on another store.
    pub(in crate::buffer) fn buffer_row_for_screen_row(&mut self, screen_y: usize) -> usize {
        let screen_y = screen_y.min(self.height.saturating_sub(1));
        let buffer_y = self.visible_window_start(0) + screen_y;

        while buffer_y >= self.rows.len() {
            self.push_row(RowOrigin::ScrollFill, RowJoin::NewLogicalLine);
        }
        buffer_y
    }

    /// Cursor Y expressed in "screen coordinates" (0..height-1).
    /// If the buffer is shorter than the height, we just return the raw Y.
    /// Always computed relative to the live bottom (`scroll_offset` = 0), because the
    /// PTY thread only ever mutates the buffer at the live bottom.
    pub(in crate::buffer) fn cursor_screen_y(&self) -> usize {
        if self.rows.is_empty() || self.height == 0 {
            return 0;
        }

        let start = self.visible_window_start(0);
        self.cursor.pos.y.saturating_sub(start)
    }
}
