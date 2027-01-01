// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A history whose rows have another width than the screen.
//!
//! A column switch made by a program (DECCOLM, and XTRESTORE of `?3`) costs
//! what the screen costs, however long the history is: the history keeps the
//! widths it has. It is wrapped again once, by
//! [`Buffer::wrap_pending_history`] when the terminal goes quiet, or by a real
//! resize. Until then it can hold rows narrower or wider than the screen, and
//! every reader of it copes with both:
//!
//! - the rows on the screen always have the screen's width;
//! - a row brought back from the history onto the screen is fitted to it
//!   ([`Buffer::fit_rows_entering_screen`]);
//! - a scrolled-back view is cut at the screen's edge when it is flattened,
//!   without changing what is stored.
//!
//! The rows of a parked primary screen, its screen rows included, keep their
//! widths while it is parked, until the same quiet wrap reaches them there;
//! screen rows still of another width when it returns are fitted then.

use std::ops::Range;

use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::cursor::CursorState;

use super::images::NarrowedRows;
use super::{Buffer, RowStore};
use crate::row::{Row, RowJoin, RowOrigin, WrapRecord};

/// Whether [`Buffer::holds_split_line`] holds of `rows`.
fn has_split_line(rows: &RowStore, start: usize) -> bool {
    rows.iter()
        .zip(rows.iter().skip(1))
        .skip(start)
        .any(|(row, below)| below.join == RowJoin::ContinueLogicalLine && row.wraps_short())
}

/// Whether every row of the primary screen has the buffer's width.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryWidth {
    /// The history is wrapped to the current width.
    #[default]
    Current,
    /// A column switch has left rows that may have another width.
    Mixed,
}

impl Buffer {
    /// Whether the history may hold rows of another width than the screen.
    #[must_use]
    pub const fn history_width(&self) -> HistoryWidth {
        self.history_width
    }

    /// Whether [`Self::wrap_pending_history`] would do anything now: the
    /// history of the primary screen, active or parked, may have another
    /// width.
    #[must_use]
    pub fn history_wrap_due(&self) -> bool {
        self.history_width == HistoryWidth::Mixed
            && (self.kind == BufferType::Primary || self.parked_primary.is_some())
    }

    /// Wrap the history to the current width, if a column switch left any row
    /// with another one or split short, and say whether it did.
    ///
    /// This is a resize that changes no dimension: anchors, marks, command
    /// blocks, placements, the saved cursor and damage are carried as a real
    /// resize carries them, and the caller takes the remap afterwards. Call it
    /// only when the terminal is quiet: it costs what the history costs.
    pub fn wrap_pending_history(&mut self) -> HistoryWrap {
        if !self.history_wrap_due() {
            return HistoryWrap::NotNeeded;
        }
        let width = self.width;
        let rows = match (self.kind, &self.parked_primary) {
            (BufferType::Alternate, Some(parked)) => &parked.rows,
            (BufferType::Primary | BufferType::Alternate, _) => &self.rows,
        };
        if rows.iter().all(|row| row.max_width() == width) && !has_split_line(rows, 0) {
            self.history_width = HistoryWidth::Current;
            return HistoryWrap::NotNeeded;
        }
        match self.kind {
            BufferType::Primary => {
                let _ = self.set_size(width, self.height, 0);
            }
            // The alternate screen is not resized: only the screen behind it
            // is wrapped.
            BufferType::Alternate => {
                let size = (width, self.height);
                if let Some(parked) = self.parked_primary.take() {
                    let margins = self.shared_left_right_margins();
                    self.resize_parked_primary(parked, size, size, margins);
                }
                self.history_width = HistoryWidth::Current;
                self.debug_assert_invariants();
                #[cfg(debug_assertions)]
                self.debug_assert_full_scan();
            }
        }
        HistoryWrap::Wrapped
    }

    /// Whether a line from row `start` on is split short on a row that was
    /// widened without being wrapped again. Reads no cell.
    pub(in crate::buffer) fn holds_split_line(&self, start: usize) -> bool {
        has_split_line(&self.rows, start)
    }

    /// Give the screen a new width for a program's column switch, reading and
    /// writing no history row. The screen is blanked: every switch clears it.
    ///
    /// The one exception to leaving the history alone is what ED 2 does at the
    /// top of the screen: the last history row's wrap ends, and a text sizing
    /// block reaching onto the screen is erased whole.
    ///
    /// On the alternate screen only the screen is resized, and the parked
    /// primary screen is not touched.
    pub(in crate::buffer) fn switch_columns(&mut self, columns: usize) {
        let columns = columns.max(Self::MIN_COLUMNS);
        if columns == self.width {
            return;
        }

        if self.kind == BufferType::Alternate {
            // Taken out so that the resize leaves it alone.
            let parked = self.parked_primary.take();
            let history = self.history_width;
            let _ = self.set_size(columns, self.height, 0);
            self.parked_primary = parked;
            self.history_width = if self.parked_primary.is_some() {
                HistoryWidth::Mixed
            } else {
                history
            };
            return;
        }

        let old_width = self.width;
        let saved_pin = self.pin_saved_cursor();
        // At the old width: it finds the blocks and images on the screen.
        self.erase_display();

        self.resize_parked_alternate_to(columns);
        self.width = columns;
        self.revalidate_left_right_margins(old_width);
        self.resize_tab_stops(columns);

        let start = self.visible_window_start(0);
        let tag = self.erase_tag();
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows[start..].iter_mut().zip(cache[start..].iter_mut()) {
            row.set_max_width(columns);
            row.clear_with_tag_as_new_line(&tag);
            *entry = None;
        }
        self.merge_cache = None;
        self.clamp_cursor_after_resize();
        self.settle_saved_cursor(saved_pin);
        if start > 0 {
            self.history_width = HistoryWidth::Mixed;
        }
        self.debug_assert_invariants();
    }

    /// Fit the screen of a primary screen that has just returned to the
    /// current width, which a column switch made on the alternate screen may
    /// have changed. `anchor` is the cursor it was parked with.
    ///
    /// A wider screen only widens the rows. A narrower one wraps the screen's
    /// lines, and what no longer fits goes into the history. Neither brings a
    /// history row onto the screen, and neither reads one.
    pub(in crate::buffer) fn fit_returned_screen(&mut self, anchor: CursorState) {
        let start = self.visible_window_start(0);
        let width = self.width;
        let Some(held) = self
            .rows
            .iter()
            .skip(start)
            .map(Row::max_width)
            .find(|held| *held != width)
        else {
            return;
        };
        let saved_pin = &mut self.pin_saved_cursor();
        if held < width {
            self.fit_rows_entering_screen(start..self.rows.len());
        } else {
            self.wrap_screen_lines(start, anchor, saved_pin);
        }
        self.settle_saved_cursor(saved_pin.take());
        self.history_width = if self.visible_window_start(0) > 0 || self.holds_split_line(0) {
            HistoryWidth::Mixed
        } else {
            HistoryWidth::Current
        };
        self.merge_cache = None;
    }

    /// Wrap the lines of the rows from `start`, the first row of the screen,
    /// to the current width. The first of them keeps its join with the history
    /// row above it.
    fn wrap_screen_lines(
        &mut self,
        start: usize,
        anchor: CursorState,
        saved_pin: &mut Option<super::cursor::SavedCursorPin>,
    ) {
        // A block reaching from the history onto the screen cannot be wrapped
        // with only part of its rows.
        self.erase_blocks_continuing_into_row(start);

        let live = std::mem::replace(&mut self.cursor, anchor);
        let wrap_state = self.wrap_state;
        let old_len = self.rows.len();

        self.reflow_rows(self.width, saved_pin, start);

        // Blank rows below the cursor go before a line is pushed into the
        // history, as on a resize, but never so many that a history row comes
        // back onto the screen.
        let grown = self.rows.len().saturating_sub(old_len);
        if grown > 0 {
            let window_start = self.visible_window_start(0);
            let line_start = self.cursor_line_start(start);
            let needed = window_start.saturating_sub(line_start).min(grown);
            if needed > 0 {
                let _ = self.reclaim_trailing_blank_padding(needed);
            }
        }
        // Lines that were split short are whole again: fill the screen below.
        while self.rows.len() < old_len {
            self.push_row(RowOrigin::HardBreak, RowJoin::NewLogicalLine);
        }
        self.delete_placements_clipped_away(self.width, &NarrowedRows::WrappedFrom(start));
        let _ = self.enforce_scrollback_limit(0);

        self.cursor = live;
        self.wrap_state = wrap_state;
    }

    /// Fit the history rows at `range`, about to be shown on the screen, to
    /// the current width: a narrower row is widened and a wider one is cut at
    /// the edge, never through a wide character or a text sizing block.
    ///
    /// The cut text is lost, as xterm loses it. Reaching that takes a column
    /// switch and then a scroll back down (`CSI + T`) with no pause between
    /// them for the history to be wrapped in.
    ///
    /// The rows must not be compressed.
    pub(in crate::buffer) fn fit_rows_entering_screen(&mut self, range: Range<usize>) {
        let width = self.width;
        if self.rows[range.clone()]
            .iter()
            .all(|row| row.max_width() == width)
        {
            return;
        }
        // While the rows still have their cells past the edge.
        self.erase_blocks_cut_at(range.clone(), width);
        // The first and last rows that lose columns, if any does.
        let mut wider = range
            .clone()
            .filter(|&index| self.rows[index].max_width() > width);
        let cut = wider
            .next()
            .map(|first| first..wider.next_back().unwrap_or(first) + 1);
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows[range.clone()].iter_mut().zip(cache[range].iter_mut()) {
            if row.max_width() == width {
                continue;
            }
            if row.max_width() < width {
                row.widen(width);
            } else {
                row.set_max_width(width);
                row.truncate_cells_to_width(width);
            }
            if row.wrap_column().is_some_and(|col| col >= width) {
                row.set_wrap_record(WrapRecord::NoCell);
            }
            row.mark_dirty();
            *entry = None;
        }
        if let Some(cut) = cut {
            self.delete_placements_clipped_away(width, &NarrowedRows::Cut(cut));
        }
    }
}

/// What [`Buffer::wrap_pending_history`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryWrap {
    /// Nothing was pending, or every row already had the current width.
    NotNeeded,
    /// The history was wrapped to the current width.
    Wrapped,
}
