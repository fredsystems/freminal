// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Scroll, margin, line-feed, and resize dispatch for [`TerminalHandler`].
//!
//! Covers scroll up/down, DECSTBM/DECSLRM margins, IND/RI/NEL, LF/BS/TAB,
//! alternate screen entry/exit, scroll-back offset helpers, and terminal resize.

use std::sync::Arc;

use conv2::ValueFrom;
use freminal_common::{
    buffer_states::{
        buffer_type::BufferType,
        modes::{
            decawm::Decawm, declrmm::Declrmm, in_band_resize_mode::InBandResizeMode, lnm::Lnm,
        },
        row_number::RowNumber,
    },
    pty_write::{FreminalTerminalSize, PtyWrite},
    send_or_log,
};

use freminal_buffer::buffer::{Buffer, MappedCell, WrapState};

use super::TerminalHandler;
use crate::reflow_log::{ReflowGeneration, ReflowSince};
use freminal_buffer::buffer::HistoryWrap;

/// Which DEC private mode drives an alternate-screen transition.
///
/// The three modes share the screen switch but differ in what accompanies it;
/// see [`TerminalHandler::handle_alternate_screen`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AltScreenMode {
    /// `?47` -- switch only.
    Legacy47,
    /// `?1047` -- switch; clear the alternate screen on leave.
    Clearing1047,
    /// `?1049` -- DECSC, switch and clear on enter; switch and DECRC on leave.
    SaveClear1049,
}

/// Direction of an alternate-screen transition.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AltScreenAction {
    /// Set the mode (`CSI ? Pm h`).
    Enter,
    /// Reset the mode (`CSI ? Pm l`).
    Leave,
}

/// Whether the handler's cell pixel size came from the GUI.
///
/// The stored cell size starts at a placeholder so image layout has something
/// to divide by; the placeholder must not be mistaken for the real font
/// metrics when telling the child a pixel size, so the child is told 0
/// (unknown) until a resize carries a real cell size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CellSizeKnowledge {
    /// No resize has carried a cell size yet; the stored size is a placeholder.
    Unknown,
    /// A resize carried a non-zero cell width and height.
    Reported,
}

impl TerminalHandler {
    /// Handle LF (Line Feed) — advance cursor to the next line, scrolling if needed.
    pub fn handle_newline(&mut self) {
        self.buffer.handle_lf();
    }

    /// Handle CR (Carriage Return): move the cursor to column 0 of the current
    /// row, or to the left margin when origin mode is on.
    pub const fn handle_carriage_return(&mut self) {
        self.buffer.handle_cr();
    }

    /// Handle a fresh-line request (`OSC 133 ; L`, the semantic-prompts
    /// proposal): make sure the cursor is at the start of a line.
    ///
    /// When the cursor is already on the column a CR would move it to (column
    /// 0, or the left margin under DECLRMM with origin mode) and no wrap is
    /// pending, nothing happens. Otherwise the cursor moves exactly as CR then
    /// LF would move it, so scrolling and scroll regions behave as for a real
    /// CR LF.
    pub fn handle_fresh_line(&mut self) {
        let at_line_start = self.cursor_pos().x == self.buffer.carriage_return_column()
            && self.buffer.wrap_state() == WrapState::Settled;
        if at_line_start {
            return;
        }
        self.handle_carriage_return();
        self.handle_newline();
    }

    /// Handle BS (Backspace) — move cursor one column to the left, respecting reverse-wrap modes.
    pub fn handle_backspace(&mut self) {
        self.buffer
            .handle_backspace(self.reverse_wrap, self.xt_rev_wrap2);
    }

    /// Handle HT (Horizontal Tab) — advance cursor to the next tab stop.
    pub fn handle_tab(&mut self) {
        self.buffer.advance_to_next_tab_stop();
    }

    /// Handle set top and bottom margins (DECSTBM)
    ///
    /// `top` and `bottom` are **1-based inclusive** row numbers, exactly as the
    /// ANSI parser delivers them.  `Buffer::set_scroll_region` already converts
    /// 1-based → 0-based internally, so we must NOT subtract here.
    pub fn handle_set_scroll_region(&mut self, top: usize, bottom: usize) {
        self.buffer.set_scroll_region(top, bottom);
    }

    /// Set DECSLRM left/right margins.
    ///
    /// `left` and `right` are **1-based inclusive** column numbers as delivered
    /// by the parser.  Only effective when DECLRMM (`?69`) is active.
    pub fn handle_set_left_right_margins(&mut self, left: usize, right: usize) {
        if self.buffer.is_declrmm_enabled() == Declrmm::Enabled {
            self.buffer.set_left_right_margins(left, right);
        }
    }

    /// Handle IND — Index: move cursor down one row, scrolling the scroll region up if at the bottom margin.
    pub fn handle_index(&mut self) {
        self.buffer.handle_ind();
    }

    /// Handle RI — Reverse Index: move cursor up one row, scrolling the scroll region down if at the top margin.
    pub fn handle_reverse_index(&mut self) {
        self.buffer.handle_ri();
    }

    /// Handle NEL — Next Line: perform a carriage return followed by an index (move to start of next line).
    pub fn handle_next_line(&mut self) {
        self.buffer.handle_nel();
    }

    /// Handle SU — Scroll Up `n` lines within the scroll region.
    /// Content moves up; blank lines appear at the bottom of the region.
    pub fn handle_scroll_up(&mut self, n: usize) {
        self.buffer.scroll_region_up_n(n);
    }

    /// Handle SD — Scroll Down `n` lines within the scroll region.
    /// Content moves down; blank lines appear at the top of the region.
    pub fn handle_scroll_down(&mut self, n: usize) {
        self.buffer.scroll_region_down_n(n);
    }

    /// Handle unscroll (kitty `CSI Ps + T`) — scroll down `n` lines within the
    /// scroll region, pulling the newest scrollback lines back onto the top.
    /// Where the buffer cannot restore scrollback (alternate screen, a region
    /// not starting at the first row, partial left/right margins) it is
    /// exactly SD.
    pub fn handle_unscroll(&mut self, n: usize) {
        self.buffer.unscroll_n(n);
    }

    /// Handle an alternate-screen mode transition.
    ///
    /// The three DEC modes differ in what accompanies the screen switch, and
    /// follow the consensus of xterm, Ghostty, `WezTerm` and kitty:
    ///
    /// | Mode / action | Effect |
    /// | --- | --- |
    /// | `?47` enter | switch to the alternate screen; nothing else |
    /// | `?47` leave | switch to the primary screen; nothing else |
    /// | `?1047` enter | same as `?47` enter |
    /// | `?1047` leave | if on the alternate screen, clear it, then switch to primary |
    /// | `?1049` enter | DECSC on the *current* screen, switch to alternate, clear it |
    /// | `?1049` leave | switch to primary, then DECRC unconditionally |
    ///
    /// Every switch is idempotent and keeps the cursor's screen position and
    /// attributes; the scroll margins are shared and never touched.  The
    /// alternate screen's contents persist across sessions: only a `?1049`
    /// enter and a `?1047` leave clear them.  Because `?1049` enter saves on
    /// the current screen, a second `?1049h` while already on the alternate
    /// screen re-saves into the alternate screen's DECSC slot (the primary's
    /// save is untouched) and clears the alternate screen again.  `?1049l`
    /// while already on the primary screen performs a DECRC from the primary
    /// slot.
    ///
    /// The kitty placement stores are per screen, so a switch does not touch
    /// them: the alternate screen's placements persist with its image store
    /// across `?47` and `?1047` re-entry.  They are cleared together with the
    /// screen ([`Self::clear_alternate_screen`]).
    ///
    /// A switch that actually changes the active screen also ends the live
    /// OSC 8 hyperlink and removes the extra cursors (see
    /// [`Self::end_screen_scoped_state`]); an idempotent request (already on the
    /// target screen) does neither.
    pub(super) fn handle_alternate_screen(&mut self, mode: AltScreenMode, action: AltScreenAction) {
        let kind_before = self.buffer.kind();
        self.apply_alternate_screen(mode, action);
        if self.buffer.kind() != kind_before {
            self.end_screen_scoped_state();
        }
    }

    /// End the state that must not outlive the screen it was produced on.
    ///
    /// * The live OSC 8 hyperlink: kitty (`screen_toggle_screen_buffer` zeroes
    ///   `active_hyperlink_id`) and Ghostty (`switchScreen` ends it) both end
    ///   the link on a screen switch, so text printed on the new screen is not
    ///   silently linked to a URL opened on the other one.
    /// * The extra cursors of the multiple-cursors protocol: the spec removes
    ///   them on a switch between the main and alternate screens. Their shared
    ///   colour pair is kept.
    fn end_screen_scoped_state(&mut self) {
        self.current_format.url = None;
        self.buffer.set_format(self.current_format.clone());
        self.clear_multi_cursor_cells();
    }

    /// Perform the mode-specific part of an alternate-screen transition.
    fn apply_alternate_screen(&mut self, mode: AltScreenMode, action: AltScreenAction) {
        match (mode, action) {
            (AltScreenMode::Legacy47 | AltScreenMode::Clearing1047, AltScreenAction::Enter) => {
                self.buffer.switch_to_alternate();
            }
            (AltScreenMode::Legacy47, AltScreenAction::Leave) => {
                self.buffer.switch_to_primary();
            }
            (AltScreenMode::Clearing1047, AltScreenAction::Leave) => {
                // `clear_alternate_screen` is only valid while the alternate
                // screen is active; leaving from the primary is a no-op.
                if self.buffer.kind() == BufferType::Alternate {
                    self.clear_alternate_screen();
                    self.buffer.switch_to_primary();
                }
            }
            (AltScreenMode::SaveClear1049, AltScreenAction::Enter) => {
                self.handle_save_cursor();
                self.switch_to_alternate_cleared();
            }
            (AltScreenMode::SaveClear1049, AltScreenAction::Leave) => {
                self.buffer.switch_to_primary();
                self.handle_restore_cursor();
            }
        }
    }

    /// Handle DECAWM — enable or disable soft-wrapping.
    pub const fn handle_set_wrap(&mut self, mode: Decawm) {
        self.buffer.set_wrap(mode);
    }

    /// Handle LNM — enable or disable Line Feed Mode.
    pub const fn handle_set_lnm(&mut self, mode: Lnm) {
        self.buffer.set_lnm(mode);
    }

    /// Compute new `scroll_offset` after scrolling back by `lines`.
    ///
    /// The caller must pass the current offset and store the returned value
    /// into `ViewState::scroll_offset`.
    #[must_use]
    pub fn handle_scroll_back(&self, scroll_offset: usize, lines: usize) -> usize {
        self.buffer.scroll_back(scroll_offset, lines)
    }

    /// Compute new `scroll_offset` after scrolling forward by `lines`.
    ///
    /// The caller must pass the current offset and store the returned value
    /// into `ViewState::scroll_offset`.
    #[must_use]
    pub fn handle_scroll_forward(&self, scroll_offset: usize, lines: usize) -> usize {
        self.buffer.scroll_forward(scroll_offset, lines)
    }

    /// Returns 0 — the scroll offset for the live bottom view.
    ///
    /// The caller should store this into `ViewState::scroll_offset`.
    #[must_use]
    pub const fn handle_scroll_to_bottom() -> usize {
        Buffer::scroll_to_bottom()
    }

    /// The logical number of the row at the top of the view that is
    /// `scroll_offset` rows above the live bottom, for a view that has to be
    /// found again after a resize or after output has moved the live bottom.
    ///
    /// The offset is clamped to what the scrollback allows. `None` on the
    /// alternate screen, which has no scrollback to be scrolled into.
    #[must_use]
    pub(crate) fn scrolled_view_top_row(&self, scroll_offset: usize) -> Option<RowNumber> {
        if self.buffer.is_alternate_screen() {
            return None;
        }
        let total = self.buffer.rows().len();
        let shown = self.buffer.terminal_height().min(total);
        let offset = scroll_offset.min(self.buffer.max_scroll_offset());
        let top_index = total.saturating_sub(shown + offset);
        Some(self.buffer.row_base().saturating_add(top_index))
    }

    /// The scroll offset that puts the text that was at row `top` before the
    /// resizes or output since `resized_from` back at the top of the view.
    ///
    /// `top` is followed through every reflow and drop of blank rows the log
    /// recorded after `resized_from`, so it names the same text in the new
    /// row numbering. Where the text cannot be found the view goes to a
    /// nearby edge instead:
    ///
    /// - A row the scrollback limit evicted has nothing left to show, and the
    ///   view goes to the oldest row retained (the largest offset). Output
    ///   evicts rows one by one; a resize enforces the limit after the
    ///   reflow.
    /// - A row dropped from the bottom as blank ([`MappedCell::Gone`]) goes to
    ///   the live bottom, the nearest surviving text. It cannot occur for a
    ///   scrolled view, because the drop removes only rows strictly below the
    ///   cursor and the cursor is in the live window, below a scrolled view's
    ///   top.
    /// - A log with a gap ([`ReflowSince::Gap`]) says nothing about where the
    ///   row went, so the view goes to the live bottom. It cannot occur within
    ///   one resize, which adds at most two entries to a log that holds many.
    ///   Output can cause one: a chunk that reflows more often than the log
    ///   holds entries (many DECCOLM switches in one chunk, say) pushes the
    ///   noted generation out of the log.
    ///
    /// A row whose history was erased or swapped away is not answered here:
    /// the caller compares [`freminal_buffer::buffer::HistoryEpoch`]s first,
    /// because after such a change the row's number looks like an eviction.
    ///
    /// A top row too near the bottom for a full window below it clamps to the
    /// live bottom.
    #[must_use]
    pub(crate) fn scroll_offset_for_top_row(
        &self,
        top: RowNumber,
        resized_from: ReflowGeneration,
    ) -> usize {
        const LIVE_BOTTOM: usize = 0;
        let oldest_retained = self.buffer.max_scroll_offset();
        let followed = match self.reflow_log.since(resized_from) {
            ReflowSince::Current => top,
            ReflowSince::Stages(stages) => {
                let mut row = top;
                for remap in stages {
                    match remap.follow_cell(row, 0) {
                        MappedCell::At(next, _) => row = next,
                        MappedCell::Gone => return LIVE_BOTTOM,
                    }
                }
                row
            }
            ReflowSince::Gap => return LIVE_BOTTOM,
        };
        let Some(top_index) = followed.rows_after(self.buffer.row_base()) else {
            return oldest_retained;
        };
        let total = self.buffer.rows().len();
        let shown = self.buffer.terminal_height().min(total);
        total.saturating_sub(shown + top_index).min(oldest_retained)
    }

    /// Resize the terminal grid to `width` × `height` characters.
    ///
    /// Also updates the stored pixel-per-cell dimensions used for building
    /// `PtyWrite::Resize` payloads.  Zero values for the pixel dimensions are
    /// ignored (the stored value is not overwritten).  The cell size counts as
    /// known once a single call carries both a non-zero width and a non-zero
    /// height; a call with a zero dimension leaves that knowledge unchanged.
    ///
    /// The buffer is always resized with a scroll offset of `0`: the offset of
    /// a scrolled-back view is held by the emulator (the GUI's copy mirrors
    /// the one published in the snapshot), not by the buffer, and an offset
    /// measured in rows from the bottom does not survive a resize. The
    /// emulator's resize path instead notes the row at the top of the view
    /// before the resize (`scrolled_view_top_row`) and recomputes the
    /// offset from the row's new number after it
    /// (`scroll_offset_for_top_row`).
    ///
    /// The underlying `Buffer::set_size` call triggers `reflow_to_width` when
    /// the column count changes, and drops as many blank rows below the cursor
    /// of the primary screen as it needs to keep the cursor on screen. Either
    /// leaves a row translation behind (a resize that reflows nothing and
    /// drops no row leaves none), which goes into the reflow log so a consumer
    /// holding row anchors can follow them.
    pub fn handle_resize(
        &mut self,
        width: usize,
        height: usize,
        cell_pixel_width: u32,
        cell_pixel_height: u32,
    ) {
        let (old_width, old_height) = self.win_size();
        let old_cell = (self.cell_pixel_width, self.cell_pixel_height);

        if cell_pixel_width > 0 {
            self.cell_pixel_width = cell_pixel_width;
        }
        if cell_pixel_height > 0 {
            self.cell_pixel_height = cell_pixel_height;
        }
        if cell_pixel_width > 0 && cell_pixel_height > 0 {
            self.cell_size_knowledge = CellSizeKnowledge::Reported;
        }
        // The buffer does not track the view; the caller translates it from
        // the row numbers (see above), so the offset it returns is not used.
        let _new_offset = self.buffer.set_size(width, height, 0);
        // Extra cursors outside the new screen are dropped; the rest stay.
        self.refit_multi_cursor();
        // A width change reflows the buffer, and any resize may drop blank
        // rows from its end; each leaves its row translation behind, which
        // goes into the reflow log for consumers outside the emulator that
        // hold row numbers.
        self.record_reflow_remap();
        // A new cell size changes how many cells a placement covers; the grid
        // and the anchors are final now, so the new extents are held to them.
        self.rescale_placements_to_cell(old_cell);

        if self.in_band_resize_enabled == InBandResizeMode::Set
            && (old_width != width || old_height != height)
        {
            self.send_in_band_resize();
        }
    }

    /// Whether a column switch has left the primary screen's history still to
    /// be wrapped, whether that screen is showing or behind the alternate one.
    #[must_use]
    pub fn history_wrap_due(&self) -> bool {
        self.buffer.history_wrap_due()
    }

    /// Wrap the history a column switch left at another width (see
    /// [`freminal_buffer::buffer::Buffer::wrap_pending_history`]), carrying
    /// everything that holds a row number as a resize does.
    pub(crate) fn wrap_pending_history(&mut self) -> HistoryWrap {
        let wrapped = self.buffer.wrap_pending_history();
        if wrapped == HistoryWrap::Wrapped {
            self.refit_multi_cursor();
            self.record_reflow_remap();
        }
        wrapped
    }

    /// Send an in-band resize notification to the PTY.
    /// Format: `CSI 48 ; height_chars ; width_chars ; height_pixels ; width_pixels t`
    pub(super) fn send_in_band_resize(&self) {
        let (width, height) = self.win_size();
        let Ok(width_u32) = u32::value_from(width) else {
            return;
        };
        let Ok(height_u32) = u32::value_from(height) else {
            return;
        };
        let (grid_px_w, grid_px_h) = self.grid_pixel_size(width, height);
        let px_w = u32::value_from(grid_px_w).unwrap_or(u32::MAX);
        let px_h = u32::value_from(grid_px_h).unwrap_or(u32::MAX);
        self.write_csi_response(&format!("48;{height_u32};{width_u32};{px_h};{px_w}t"));
    }

    /// The pixel size of a `cols` x `rows` grid at the handler's cell size:
    /// `(cols x cell width, rows x cell height)`, saturating.
    ///
    /// This is the size `CSI 14 t` reports and the pixel size the kernel's
    /// window size (`TIOCGWINSZ`) carries. The cell size is the one the GUI
    /// last reported; until its first resize the size is unknown and both
    /// dimensions are 0, which is how the window size ioctl and the report
    /// sequences express "no pixel size".
    pub(super) fn grid_pixel_size(&self, cols: usize, rows: usize) -> (usize, usize) {
        match self.cell_size_knowledge {
            CellSizeKnowledge::Unknown => (0, 0),
            CellSizeKnowledge::Reported => {
                let cell_w = usize::value_from(self.cell_pixel_width).unwrap_or(usize::MAX);
                let cell_h = usize::value_from(self.cell_pixel_height).unwrap_or(usize::MAX);
                (cols.saturating_mul(cell_w), rows.saturating_mul(cell_h))
            }
        }
    }

    /// Notify the PTY of a column-mode resize (DECCOLM).
    ///
    /// The pixel size is the new grid at the handler's cell size (see
    /// [`Self::grid_pixel_size`]), matching what every other resize path sends.
    ///
    /// With a shared pending-resize slot the size is coalesced to the latest
    /// value: the slot is overwritten and a `PtyWrite::ApplyPendingResize`
    /// marker is queued only if the slot was empty.  Without a slot (headless,
    /// tests) a `PtyWrite::Resize` is sent directly.
    ///
    /// Why the control channel stays bounded: the slot is emptied only by the
    /// writer, and only *after* it has dequeued a marker, while a marker is
    /// queued only by the handler that finds the slot empty.  So while a
    /// marker is queued the slot is non-empty and no second marker is sent;
    /// the next one can only be queued after the writer has dequeued the
    /// first.  At most one marker is queued, and one more may be in flight in
    /// the writer.  The applied size is always the latest: a store that lands
    /// before the writer's `swap(None)` is applied by that very swap, and one
    /// that lands after finds the slot empty and queues a fresh marker.
    pub(super) fn send_pty_resize(&self, new_width: usize) {
        let height = self.buffer.terminal_height();
        let (pixel_width, pixel_height) = self.grid_pixel_size(new_width, height);
        let size = FreminalTerminalSize {
            width: new_width,
            height,
            pixel_width,
            pixel_height,
        };
        // Not a reply: prefer the unbounded control channel so a full reply
        // queue cannot stall the PTY thread on this blocking send.
        let Some(tx) = self.control_tx.as_ref().or(self.write_tx.as_ref()) else {
            return;
        };
        match self.route_pty_resize(size) {
            PtyResizeSend::NothingToSend => {}
            PtyResizeSend::Message(msg) => {
                send_or_log!(tx, msg, "Failed to send PTY resize");
            }
        }
    }

    /// Route a PTY resize through the pending-resize slot, when there is one.
    ///
    /// Every runtime resize must take this path, the DECCOLM resize and the
    /// GUI's window resizes alike (`TerminalEmulator::set_win_size` and
    /// `handle_resize_event`). With the slot, only the latest size survives and
    /// at most one `ApplyPendingResize` marker is queued, so a marker can never
    /// apply an older size after a newer one: whichever size was stored last
    /// is the one the writer applies. Mixing slot markers with direct
    /// `PtyWrite::Resize` messages would reorder them.
    /// Without a slot (headless, tests) the resize is sent directly.
    pub fn route_pty_resize(&self, size: FreminalTerminalSize) -> PtyResizeSend {
        let Some(slot) = &self.pending_resize else {
            return PtyResizeSend::Message(PtyWrite::Resize(size));
        };
        if slot.swap(Some(Arc::new(size))).is_some() {
            // A marker is already queued; it will pick up this newer size.
            PtyResizeSend::NothingToSend
        } else {
            PtyResizeSend::Message(PtyWrite::ApplyPendingResize)
        }
    }
}

/// What, if anything, to send to the PTY writer for a resize (see
/// [`TerminalHandler::route_pty_resize`]).
#[derive(Debug)]
pub enum PtyResizeSend {
    /// A marker is already queued and will apply the newly stored size.
    NothingToSend,
    /// Send this message (the resize itself, or an `ApplyPendingResize`).
    Message(PtyWrite),
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{CellSizeKnowledge, TerminalHandler};
    use crate::ansi_components::csi_commands::ed::EraseDisplayMode;
    use freminal_common::buffer_states::modes::in_band_resize_mode::InBandResizeMode;
    use freminal_common::buffer_states::row_number::RowNumber;
    use freminal_common::pty_write::PtyWrite;

    /// A handler of `width` x `height` that has written `lines` short lines, so
    /// the scrollback holds the older ones, and then homed the cursor and
    /// erased below it. The window is left with the cursor on its top row and
    /// blank rows under it, which a shrink may drop.
    fn handler_with_scrollback_and_blank_rows(
        width: usize,
        height: usize,
        lines: usize,
        limit: usize,
    ) -> TerminalHandler {
        let mut handler = TerminalHandler::new(width, height).with_scrollback_limit(limit);
        for i in 0..lines {
            handler.handle_data(format!("L{i}").as_bytes());
            handler.handle_carriage_return();
            handler.handle_newline();
        }
        handler.handle_cursor_pos(Some(1), Some(1));
        handler.handle_erase_in_display(EraseDisplayMode::CursorToEnd);
        handler
    }

    #[test]
    fn a_top_row_dropped_as_blank_goes_to_the_live_bottom() {
        let mut handler = handler_with_scrollback_and_blank_rows(5, 4, 14, 100);
        let last = handler.buffer.rows().len() - 1;
        let top = handler.buffer.row_base().saturating_add(last);
        let resized_from = handler.reflow_log().latest();

        handler.handle_resize(5, 2, 8, 16);

        assert!(
            handler.buffer.max_scroll_offset() > 0,
            "setup: the answer differs from the oldest row retained"
        );
        assert!(
            handler.reflow_log().latest() > resized_from,
            "setup: the resize dropped rows and logged it"
        );
        assert_eq!(handler.scroll_offset_for_top_row(top, resized_from), 0);
    }

    #[test]
    fn a_log_with_a_gap_sends_the_view_to_the_live_bottom() {
        let mut handler = handler_with_scrollback_and_blank_rows(5, 4, 14, 100);
        let top = handler.buffer.row_base().saturating_add(3);
        let resized_from = handler.reflow_log().latest();
        Arc::make_mut(&mut handler.reflow_log).invalidate();

        assert!(handler.buffer.max_scroll_offset() > 0, "setup");
        assert_eq!(handler.scroll_offset_for_top_row(top, resized_from), 0);
    }

    #[test]
    fn a_top_row_the_scrollback_limit_evicted_goes_to_the_oldest_row_retained() {
        let handler = handler_with_scrollback_and_blank_rows(5, 4, 30, 6);
        let resized_from = handler.reflow_log().latest();

        assert!(
            handler.buffer.row_base() > RowNumber::new(0),
            "setup: rows were evicted"
        );
        let evicted = RowNumber::new(0);

        let offset = handler.scroll_offset_for_top_row(evicted, resized_from);

        assert!(handler.buffer.max_scroll_offset() > 0, "setup");
        assert_eq!(offset, handler.buffer.max_scroll_offset());
    }

    #[test]
    fn grid_pixel_size_is_cells_times_cell_size() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_resize(80, 24, 9, 17);
        assert_eq!(handler.grid_pixel_size(132, 24), (132 * 9, 24 * 17));
        assert_eq!(handler.grid_pixel_size(0, 0), (0, 0));
    }

    #[test]
    fn column_mode_resize_carries_the_grid_pixel_size() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);
        handler.handle_resize(80, 24, 9, 17);

        handler.send_pty_resize(132);

        let Ok(PtyWrite::Resize(size)) = rx.try_recv() else {
            panic!("DECCOLM must send a PtyWrite::Resize");
        };
        assert_eq!(size.width, 132);
        assert_eq!(size.height, 24);
        assert_eq!(size.pixel_width, 132 * 9, "columns x cell width");
        assert_eq!(size.pixel_height, 24 * 17, "rows x cell height");
    }

    #[test]
    fn column_mode_resize_before_any_cell_size_carries_no_pixel_size() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);

        handler.send_pty_resize(132);

        let Ok(PtyWrite::Resize(size)) = rx.try_recv() else {
            panic!("DECCOLM must send a PtyWrite::Resize");
        };
        assert_eq!(size.width, 132);
        assert_eq!(size.height, 24);
        assert_eq!(size.pixel_width, 0, "the placeholder cell size is not sent");
        assert_eq!(
            size.pixel_height, 0,
            "the placeholder cell size is not sent"
        );
    }

    #[test]
    fn grid_pixel_size_is_zero_until_a_cell_size_is_reported() {
        let mut handler = TerminalHandler::new(80, 24);
        assert_eq!(handler.grid_pixel_size(80, 24), (0, 0));

        handler.handle_resize(80, 24, 9, 17);
        assert_eq!(handler.grid_pixel_size(80, 24), (80 * 9, 24 * 17));
    }

    #[test]
    fn a_resize_without_a_full_cell_size_keeps_the_pixel_size_unknown() {
        for (cell_w, cell_h) in [(0, 0), (9, 0), (0, 17)] {
            let mut handler = TerminalHandler::new(80, 24);
            handler.handle_resize(100, 30, cell_w, cell_h);
            assert_eq!(
                handler.grid_pixel_size(100, 30),
                (0, 0),
                "cell size {cell_w}x{cell_h} must not count as reported"
            );
        }
    }

    #[test]
    fn a_resize_with_a_zero_cell_size_keeps_a_reported_cell_size() {
        let mut handler = TerminalHandler::new(80, 24);
        handler.handle_resize(80, 24, 9, 17);

        handler.handle_resize(100, 30, 0, 0);

        assert_eq!(handler.cell_size_knowledge, CellSizeKnowledge::Reported);
        assert_eq!(handler.grid_pixel_size(100, 30), (100 * 9, 30 * 17));
    }

    #[test]
    fn the_stored_cell_size_for_image_layout_stays_the_placeholder_while_unknown() {
        let handler = TerminalHandler::new(80, 24);
        assert_eq!(handler.cell_size_knowledge, CellSizeKnowledge::Unknown);
        assert_eq!(
            (handler.cell_pixel_width, handler.cell_pixel_height),
            (8, 16)
        );
    }

    /// The bytes of the one reply a handler wrote.
    fn only_reply(rx: &crossbeam_channel::Receiver<PtyWrite>) -> String {
        let mut bytes = Vec::new();
        for msg in rx.try_iter() {
            if let PtyWrite::Write(b) = msg {
                bytes.extend(b);
            }
        }
        String::from_utf8_lossy(&bytes).into_owned()
    }

    #[test]
    fn in_band_resize_carries_the_grid_pixel_size() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);
        handler.in_band_resize_enabled = InBandResizeMode::Set;

        handler.handle_resize(100, 30, 9, 17);

        assert_eq!(
            only_reply(&rx),
            format!("\x1b[48;30;100;{};{}t", 30 * 17, 100 * 9)
        );
    }

    #[test]
    fn in_band_resize_before_any_cell_size_reports_zero_pixels() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);
        handler.in_band_resize_enabled = InBandResizeMode::Set;

        handler.handle_resize(100, 30, 0, 0);

        assert_eq!(only_reply(&rx), "\x1b[48;30;100;0;0t");
    }

    #[test]
    fn in_band_resize_saturates_instead_of_overflowing() {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        let mut handler = TerminalHandler::new(80, 24);
        handler.set_write_tx(tx);
        handler.in_band_resize_enabled = InBandResizeMode::Set;

        // 100 columns x u32::MAX pixels exceeds u32::MAX.
        handler.handle_resize(100, 30, u32::MAX, u32::MAX);

        let max = u32::MAX;
        assert_eq!(only_reply(&rx), format!("\x1b[48;30;100;{max};{max}t"));
    }
}
