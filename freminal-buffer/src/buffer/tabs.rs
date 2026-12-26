// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tab stop manipulation for [`Buffer`].
//!
//! Covers HT (horizontal tab), HTS (set tab stop), TBC (clear tab stops), CBT
//! (cursor backward tab), and CHT (cursor horizontal tab) operations. Tab
//! stops are stored as a `Vec<bool>` indexed by column; default stops are at
//! every 8 columns.

use freminal_common::buffer_states::modes::{declrmm::Declrmm, decom::Decom};

use crate::buffer::Buffer;

impl Buffer {
    /// Advance the cursor to the next tab stop (HT / 0x09).
    ///
    /// This is xterm's `TabToNextStop`. The search starts after the cursor's
    /// own column (a cursor holding a pending wrap is on the last column
    /// written, so the search starts there, not after it). The limit is the
    /// line's last column (halved on a DECDWL/DECDHL row), or under DECLRMM
    /// the right margin, always: a cursor right of it is moved back to it. A
    /// column with no stop ahead of it goes to the limit. HT never wraps to the
    /// next line, and it does not change a pending wrap.
    pub fn advance_to_next_tab_stop(&mut self) {
        let col = self.cursor.pos.x;
        let limit = self.tab_limit_column();

        let next = self
            .tab_stops
            .iter()
            .enumerate()
            .skip(col + 1)
            .find(|&(_, &is_stop)| is_stop)
            .map_or(limit, |(stop, _)| stop.min(limit));

        self.cursor.pos.x = next;
    }

    /// The last column a forward tab can reach: the right margin under DECLRMM
    /// (xterm `TabToNextStop` uses it whatever the row), otherwise the line's
    /// last column, which a DECDWL/DECDHL row halves (`LineMaxCol`).
    fn tab_limit_column(&self) -> usize {
        if self.declrmm_enabled == Declrmm::Enabled {
            return self.scroll_region_right;
        }
        let last = self.width.saturating_sub(1);
        if self.row_is_double_width(self.cursor.pos.y) {
            last / 2
        } else {
            last
        }
    }

    /// Set a tab stop at the current cursor column (HTS — ESC H).
    pub fn set_tab_stop(&mut self) {
        let col = self.cursor.pos.x;
        if col < self.tab_stops.len() {
            self.tab_stops[col] = true;
        }
    }

    /// Set a tab stop at the 0-based column `col`. A column outside the
    /// table (at or past the width) is ignored.
    pub fn set_tab_stop_at_column(&mut self, col: usize) {
        if let Some(stop) = self.tab_stops.get_mut(col) {
            *stop = true;
        }
    }

    /// Clear the tab stop at the current cursor column (TBC Ps=0).
    pub fn clear_tab_stop_at_cursor(&mut self) {
        let col = self.cursor.pos.x;
        if col < self.tab_stops.len() {
            self.tab_stops[col] = false;
        }
    }

    /// The tab stops, one entry per column: `tab_stops()[c]` is `true` when
    /// column `c` (0-based) holds a stop. Read-only; the table follows the
    /// width through a resize.
    #[must_use]
    pub fn tab_stops(&self) -> &[bool] {
        &self.tab_stops
    }

    /// Clear all tab stops (TBC Ps=3).
    pub fn clear_all_tab_stops(&mut self) {
        self.tab_stops.iter_mut().for_each(|s| *s = false);
    }

    /// Reset the tab stops to the default set: one every 8 columns starting
    /// at column 9, i.e. column index 8, 16, 24, and so on (DECST8C —
    /// `CSI ? 5 W`). Every custom stop is discarded and every cleared default
    /// stop is restored, for the buffer's current width.
    pub fn reset_tab_stops(&mut self) {
        self.tab_stops = Self::default_tab_stops(self.width);
    }

    /// Move cursor backward to the Ps-th previous tab stop (CBT — CSI Z).
    ///
    /// This is xterm's `TabToPrevStop`, repeated while the cursor moves. The
    /// search starts before the cursor's own column, so a cursor holding a
    /// pending wrap (it is on the last column written) moves left and keeps
    /// the wrap pending. If there is no previous stop the cursor goes to column
    /// 0, or under DECOM to the left margin, which a stop left of it is clamped
    /// to. CBT never wraps to the previous line.
    ///
    /// The starting column is clamped to the tab-stop table's length before the
    /// table is sliced, so a stale column (e.g. one stranded by a resize) can
    /// not index past the table.
    ///
    /// `count` is attacker-controlled, but the loop ends as soon as the cursor
    /// stops moving, and every iteration that moves it moves it strictly left,
    /// so it runs at most `width + 1` times whatever `count` is.
    pub fn tab_backward(&mut self, count: usize) {
        let left = if self.decom_enabled == Decom::OriginMode
            && self.declrmm_enabled == Declrmm::Enabled
        {
            self.scroll_region_left
        } else {
            0
        };
        // A stale column past the last one (nothing produces one now) is
        // brought back before it is searched from.
        self.cursor.pos.x = self.cursor.pos.x.min(self.width.saturating_sub(1));
        for _ in 0..count {
            let col = self.cursor.pos.x;
            let from = col.min(self.tab_stops.len());
            let prev = self
                .tab_stops
                .get(..from)
                .and_then(|stops| stops.iter().rposition(|&is_stop| is_stop))
                .unwrap_or(0)
                .max(left);
            self.cursor.pos.x = prev;
            if prev >= col {
                break;
            }
        }
    }

    /// Move cursor forward by `count` tab stops (CHT — CSI I).
    ///
    /// This is xterm's `CASE_CHT`: [`Buffer::advance_to_next_tab_stop`] is
    /// repeated while the cursor moves. If there are fewer than `count` tab
    /// stops remaining, the cursor ends on the limit column. CHT never wraps to
    /// the next line, and does not change a pending wrap.
    ///
    /// `count` comes straight from the escape sequence and can be as large as
    /// `usize::MAX`, so the loop ends as soon as a step does not move the
    /// cursor right; every step that does moves it strictly right, so the loop
    /// runs at most `width + 1` times.
    pub fn tab_forward(&mut self, count: usize) {
        for _ in 0..count {
            let before = self.cursor.pos.x;
            self.advance_to_next_tab_stop();
            if self.cursor.pos.x <= before {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 28-column buffer (stops at 8, 16, 24) whose cursor has been stranded
    /// at `stale_x`, past the right edge. No operation should produce this
    /// any more; the tab operations must still tolerate it, because a
    /// producer that leaks one would otherwise turn into a panic (CBT sliced
    /// the 28-entry table at 99).
    fn stranded(stale_x: usize) -> Buffer {
        let mut buf = Buffer::new(28, 5);
        buf.cursor.pos.x = stale_x;
        buf
    }

    #[test]
    fn tab_backward_from_stale_column_does_not_panic() {
        let mut buf = stranded(99);
        buf.tab_backward(1);
        // Treated as "from the right edge": the previous stop is the last one
        // in the table.
        assert_eq!(buf.cursor.pos.x, 24);
    }

    #[test]
    fn tab_backward_from_stale_column_walks_the_table() {
        let mut buf = stranded(99);
        buf.tab_backward(3);
        assert_eq!(buf.cursor.pos.x, 8);
        buf.tab_backward(100);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    #[test]
    fn tab_backward_zero_count_from_stale_column_lands_in_bounds() {
        let mut buf = stranded(99);
        buf.tab_backward(0);
        assert!(buf.cursor.pos.x <= buf.width);
    }

    #[test]
    fn tab_backward_from_stale_column_with_no_stops_goes_home() {
        let mut buf = stranded(99);
        buf.clear_all_tab_stops();
        buf.tab_backward(1);
        assert_eq!(buf.cursor.pos.x, 0);
    }

    #[test]
    fn tab_backward_in_range_is_unchanged() {
        let mut buf = stranded(20);
        buf.tab_backward(1);
        assert_eq!(buf.cursor.pos.x, 16);
        // The last column is a legitimate start, as it is for a pending wrap.
        buf.cursor.pos.x = buf.width - 1;
        buf.tab_backward(1);
        assert_eq!(buf.cursor.pos.x, 24);
    }

    #[test]
    fn tab_forward_from_stale_column_goes_to_the_last_column() {
        let mut buf = stranded(99);
        buf.tab_forward(1);
        assert_eq!(buf.cursor.pos.x, 27);
        let mut buf = stranded(99);
        buf.advance_to_next_tab_stop();
        assert_eq!(buf.cursor.pos.x, 27);
    }

    /// Run `tab_forward(count)` from column 0 on an 80-column buffer
    /// (stops at 8, 16, ... 72) and return the resulting column.
    fn forward_from_origin(count: usize) -> usize {
        let mut buf = Buffer::new(80, 5);
        buf.tab_forward(count);
        buf.cursor.pos.x
    }

    #[test]
    fn tab_forward_usize_max_lands_on_the_last_column() {
        // Hangs on the unfixed loop (CHT with a huge Ps).
        assert_eq!(forward_from_origin(usize::MAX), 79);
        assert_eq!(forward_from_origin(usize::MAX), forward_from_origin(100));
    }

    #[test]
    fn tab_forward_small_counts_walk_the_stops() {
        // 9 stops lie ahead of column 0: 8, 16, ..., 72.
        assert_eq!(forward_from_origin(0), 0);
        assert_eq!(forward_from_origin(1), 8);
        assert_eq!(forward_from_origin(2), 16);
        assert_eq!(forward_from_origin(9), 72);
        // One more than the number of stops: the right margin.
        assert_eq!(forward_from_origin(10), 79);
        assert_eq!(forward_from_origin(11), 79);
    }

    #[test]
    fn tab_forward_without_stops_goes_to_the_last_column() {
        let mut buf = Buffer::new(80, 5);
        buf.clear_all_tab_stops();
        buf.tab_forward(usize::MAX);
        assert_eq!(buf.cursor.pos.x, 79);
    }

    #[test]
    fn tab_forward_huge_count_from_stale_column_lands_in_bounds() {
        let mut buf = stranded(99);
        buf.tab_forward(usize::MAX);
        assert_eq!(buf.cursor.pos.x, 27);
    }

    #[test]
    fn reset_tab_stops_restores_exactly_the_default_set() {
        let mut buf = Buffer::new(40, 5);
        // Custom stops at odd columns, default stops cleared.
        buf.clear_all_tab_stops();
        for col in [3, 11, 25] {
            buf.cursor.pos.x = col;
            buf.set_tab_stop();
        }
        buf.reset_tab_stops();
        let expected: Vec<bool> = (0..40).map(|c| c != 0 && c % 8 == 0).collect();
        assert_eq!(buf.tab_stops, expected);
    }

    #[test]
    fn tab_stops_accessor_exposes_one_entry_per_column() {
        let mut buf = Buffer::new(20, 5);
        assert_eq!(buf.tab_stops().len(), 20);
        assert!(buf.tab_stops()[8] && buf.tab_stops()[16]);
        assert!(!buf.tab_stops()[0]);
        buf.clear_all_tab_stops();
        assert!(buf.tab_stops().iter().all(|&stop| !stop));
    }

    #[test]
    fn set_tab_stop_at_column_sets_in_range_and_ignores_the_rest() {
        let mut buf = Buffer::new(20, 5);
        buf.clear_all_tab_stops();
        buf.set_tab_stop_at_column(0);
        buf.set_tab_stop_at_column(19);
        buf.set_tab_stop_at_column(20);
        buf.set_tab_stop_at_column(usize::MAX);
        let set: Vec<usize> = (0..20).filter(|&c| buf.tab_stops()[c]).collect();
        assert_eq!(set, vec![0, 19]);
        assert_eq!(buf.tab_stops().len(), 20);
    }

    #[test]
    fn reset_tab_stops_restores_cleared_defaults() {
        let mut buf = Buffer::new(80, 5);
        buf.clear_all_tab_stops();
        buf.reset_tab_stops();
        assert_eq!(forward_from_origin_on(&mut buf, 1), 8);
    }

    /// Tab forward `count` stops on `buf` from column 0.
    fn forward_from_origin_on(buf: &mut Buffer, count: usize) -> usize {
        buf.cursor.pos.x = 0;
        buf.tab_forward(count);
        buf.cursor.pos.x
    }

    #[test]
    fn tab_backward_usize_max_goes_home() {
        let mut buf = Buffer::new(80, 5);
        buf.cursor.pos.x = 79;
        buf.tab_backward(usize::MAX);
        assert_eq!(buf.cursor.pos.x, 0);
        // No earlier stop at all: straight to column 0.
        let mut buf = Buffer::new(80, 5);
        buf.clear_all_tab_stops();
        buf.cursor.pos.x = 40;
        buf.tab_backward(usize::MAX);
        assert_eq!(buf.cursor.pos.x, 0);
    }
}
