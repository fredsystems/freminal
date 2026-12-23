// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Which history of the primary screen a row number belongs to.
//!
//! Row numbers are never reused, so a consumer holding one can tell a row that
//! was evicted from the front (its number fell below the oldest retained row)
//! from one that is still there. That cannot tell *eviction* from the history
//! being *replaced*: after the scrollback is erased, or after a reset, the
//! numbers a consumer noted also fall below the new oldest row, though nothing
//! was evicted and the text they named is gone for good. Entering or leaving
//! the alternate screen swaps the history out of sight in the same way.
//! [`HistoryEpoch`] names which history a number was taken from, so such a
//! consumer can tell the two apart.

use crate::buffer::Buffer;

/// Identifies one history of the primary screen.
///
/// Advances when the history a scrolled-back view could be looking at is
/// erased or swapped away: the scrollback is erased, the buffer is reset, or
/// the active screen changes. It does not advance on eviction, on ordinary
/// scrolling or on a reflow, which keep the history (the row translation of a
/// reflow is recorded separately). Equal epochs mean the same history; epochs
/// are otherwise opaque.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HistoryEpoch(u64);

impl HistoryEpoch {
    /// Move to the next history.
    pub(in crate::buffer) const fn advance(&mut self) {
        self.0 = self.0.wrapping_add(1);
    }
}

impl Buffer {
    /// Which history of the primary screen is current: changes when the
    /// scrollback is erased, on a full reset and whenever the active screen
    /// changes, and not on eviction, scrolling or reflow. See [`HistoryEpoch`].
    #[must_use]
    pub const fn history_epoch(&self) -> HistoryEpoch {
        self.history_epoch
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::tchar::TChar;

    use super::HistoryEpoch;
    use crate::buffer::Buffer;

    /// A 10x4 primary screen holding `lines` full lines, so that most of them
    /// are scrollback, with room for `limit` rows of scrollback.
    fn buffer_with_scrollback(limit: usize, lines: usize) -> Buffer {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(limit);
        for i in 0..lines {
            let text: Vec<TChar> = format!("line{i}").bytes().map(TChar::Ascii).collect();
            buf.insert_text(&text);
            buf.handle_lf();
            buf.handle_cr();
        }
        buf
    }

    fn epoch(buf: &Buffer) -> HistoryEpoch {
        buf.history_epoch()
    }

    #[test]
    fn erasing_the_primary_scrollback_advances_the_epoch() {
        let mut buf = buffer_with_scrollback(50, 12);
        let before = epoch(&buf);

        buf.erase_scrollback();

        assert_ne!(epoch(&buf), before);
    }

    #[test]
    fn a_full_reset_advances_the_epoch() {
        let mut buf = buffer_with_scrollback(50, 12);
        let before = epoch(&buf);

        buf.full_reset();

        assert_ne!(epoch(&buf), before);
    }

    #[test]
    fn entering_and_leaving_the_alternate_screen_each_advance_the_epoch() {
        let mut buf = buffer_with_scrollback(50, 12);
        let primary = epoch(&buf);

        buf.switch_to_alternate();
        let alternate = epoch(&buf);
        assert_ne!(alternate, primary);

        buf.switch_to_primary();
        assert_ne!(epoch(&buf), alternate);
        assert_ne!(epoch(&buf), primary, "the visit is a different history");
    }

    #[test]
    fn eviction_at_capacity_keeps_the_epoch() {
        let mut buf = buffer_with_scrollback(5, 4);
        let before = epoch(&buf);
        let base = buf.row_base();

        for i in 0..30 {
            let text: Vec<TChar> = format!("more{i}").bytes().map(TChar::Ascii).collect();
            buf.insert_text(&text);
            buf.handle_lf();
            buf.handle_cr();
        }

        assert!(buf.row_base() > base, "setup: rows were evicted");
        assert_eq!(epoch(&buf), before);
    }

    #[test]
    fn a_width_change_with_scrollback_keeps_the_epoch() {
        let mut buf = buffer_with_scrollback(50, 12);
        let before = epoch(&buf);

        let _ = buf.set_size(6, 4, 0);
        let _ = buf.set_size(14, 4, 0);

        assert_eq!(epoch(&buf), before);
    }

    #[test]
    fn clearing_the_screen_and_ordinary_scrolling_keep_the_epoch() {
        let mut buf = buffer_with_scrollback(50, 12);
        let before = epoch(&buf);

        buf.erase_display();
        buf.scroll_up();
        buf.handle_lf();

        assert_eq!(epoch(&buf), before);
    }

    #[test]
    fn switching_to_the_screen_that_is_already_active_keeps_the_epoch() {
        let mut buf = buffer_with_scrollback(50, 12);
        let before = epoch(&buf);

        buf.switch_to_primary();
        assert_eq!(epoch(&buf), before, "already primary");

        buf.switch_to_alternate();
        let alternate = epoch(&buf);
        buf.switch_to_alternate();
        assert_eq!(epoch(&buf), alternate, "already alternate");
    }

    #[test]
    fn erasing_scrollback_on_the_alternate_screen_keeps_the_epoch() {
        let mut buf = buffer_with_scrollback(50, 12);
        buf.switch_to_alternate();
        let before = epoch(&buf);

        buf.erase_scrollback();

        assert_eq!(epoch(&buf), before);
    }
}
