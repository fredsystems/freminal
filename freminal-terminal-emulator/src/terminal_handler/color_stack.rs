// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The colour stack: `XTPUSHCOLORS` / `XTPOPCOLORS` / `XTREPORTCOLORS`
//! (`CSI Ps # P`, `CSI Ps # Q`, `CSI # R`) and kitty's `OSC 30001` /
//! `OSC 30101`, for [`TerminalHandler`].
//!
//! The stack saves the colour **overrides** (the OSC 4 palette entries and the
//! OSC 10/11/12/17/19/21 dynamic settings and the OSC 21 transparent
//! background colours), not the colours they resolve to,
//! so an entry saved as "default" follows whatever theme is current when it is
//! restored. The theme itself and the screen-wide reverse-video state are not
//! part of an entry.
//!
//! One stack serves a pane: the primary and the alternate screen share it.
//!
//! The stack has [`COLOR_STACK_DEPTH`] slots and a stack pointer.
//!
//! - A push without a slot stores at the pointer and advances it; at full
//!   depth the push is ignored.
//! - A pop without a slot moves the pointer back and restores that entry. The
//!   entry stays stored, so a later restore addressed by slot still finds it.
//! - A push or pop with a slot stores or restores that slot and leaves the
//!   pointer alone; restoring an empty slot does nothing.
//!
//! The indexed forms follow xterm's control-sequence document ("without
//! pushing", "without popping"). xterm's own code differs: it moves the
//! pointer on an indexed push (`s->used = value`) and pop (`s->used =
//! actual`) in `xtermPushColors` / `xtermPopColors`. freminal keeps the
//! documented behaviour.
//!
//! See the `XTPUSHCOLORS`, `XTPOPCOLORS` and `XTREPORTCOLORS` entries of xterm's
//! control-sequence document and
//! <https://sw.kovidgoyal.net/kitty/color-stack/#saving-and-restoring-colors>.

use freminal_common::{
    buffer_states::color_stack::{COLOR_STACK_DEPTH, ColorStackIndex},
    colors::{ColorPalette, DynamicColorOverrides, TransparentColorOverrides},
};

use super::TerminalHandler;

/// One saved set of colour overrides.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ColorStackEntry {
    /// The OSC 4 palette overrides.
    pub(super) palette: ColorPalette,
    /// Every dynamic-colour setting, the cursor, cursor-text and visual-bell
    /// slots included.
    pub(super) dynamic: DynamicColorOverrides,
    /// Every transparent background colour setting.
    pub(super) transparent: TransparentColorOverrides,
}

/// The saved colour entries and the stack pointer.
#[derive(Debug, Default)]
pub(super) struct ColorStack {
    /// The stored entries; `None` is a slot nothing has been stored in.
    slots: [Option<ColorStackEntry>; COLOR_STACK_DEPTH],
    /// The stack pointer: the number of entries pushed and not yet popped,
    /// `0..=COLOR_STACK_DEPTH`. It is also the slot the next push stores at.
    depth: usize,
    /// The greatest pointer a push without a slot has reached since the stack
    /// was last cleared (xterm's `last`). Pops and indexed operations leave it
    /// alone.
    high_water: usize,
}

impl ColorStack {
    /// The number of entries pushed and not yet popped.
    pub(super) const fn depth(&self) -> usize {
        self.depth
    }

    /// The greatest pointer a push without a slot has reached since the last
    /// [`Self::clear`]. Never below [`Self::depth`] while only such pushes
    /// and pops have run.
    pub(super) const fn high_water(&self) -> usize {
        self.high_water
    }

    /// Empty every slot and move the pointer to the bottom.
    pub(super) fn clear(&mut self) {
        *self = Self::default();
    }

    /// Store the entry `entry` produces, if the push has somewhere to go.
    ///
    /// `entry` is not called when the push is ignored (a push without a slot
    /// at full depth), so a flood of pushes costs no allocation.
    pub(super) fn push(&mut self, index: ColorStackIndex, entry: impl FnOnce() -> ColorStackEntry) {
        match index {
            ColorStackIndex::Top => {
                // `get_mut` is `None` once the pointer is at full depth.
                if let Some(slot) = self.slots.get_mut(self.depth) {
                    *slot = Some(entry());
                    self.depth += 1;
                    self.high_water = self.high_water.max(self.depth);
                }
            }
            ColorStackIndex::Slot(n) => {
                if let Some(slot) = self.slots.get_mut(n.index()) {
                    *slot = Some(entry());
                }
            }
        }
    }

    /// The entry a pop restores, or `None` when there is nothing to restore.
    ///
    /// A pop without a slot moves the pointer back even though the entry stays
    /// stored.
    pub(super) fn pop(&mut self, index: ColorStackIndex) -> Option<&ColorStackEntry> {
        let position = match index {
            ColorStackIndex::Top => {
                let below = self.depth.checked_sub(1)?;
                self.depth = below;
                below
            }
            ColorStackIndex::Slot(n) => n.index(),
        };
        self.slots.get(position).and_then(Option::as_ref)
    }
}

impl TerminalHandler {
    /// Save the current colour overrides (`XTPUSHCOLORS`, `OSC 30001`).
    pub(super) fn push_colors(&mut self, index: ColorStackIndex) {
        let color_state = &self.color_state;
        self.color_stack
            .push(index, || color_state.snapshot_overrides());
    }

    /// Restore saved colour overrides (`XTPOPCOLORS`, `OSC 30101`).
    pub(super) fn pop_colors(&mut self, index: ColorStackIndex) {
        if let Some(entry) = self.color_stack.pop(index) {
            self.color_state.restore_overrides(entry);
        }
    }

    /// Answer `XTREPORTCOLORS` with `CSI ? used ; last # Q`, as xterm does
    /// (`xtermReportColors` in xterm's `misc.c`).
    ///
    /// `used` is the stack pointer: the 1-based slot of the top entry, 0 when
    /// empty, so `CSI used # Q` restores that entry. `last` is the greatest
    /// pointer a push without a slot has reached since the stack was last
    /// cleared; a pop does not lower it. xterm's control-sequence document
    /// describes the reply as the current entry and the number of palettes
    /// stored, without the `?`; xterm's code sends the `?` and these two
    /// values, and freminal matches the code.
    pub(super) fn report_color_stack(&self) {
        let used = self.color_stack.depth();
        let last = self.color_stack.high_water();
        self.write_csi_response(&format!("?{used};{last}#Q"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::internal::TerminalState;
    use freminal_common::{
        buffer_states::color_stack::ColorStackSlot,
        colors::{ColorSetting, DynamicColorSlot},
        pty_write::PtyWrite,
        themes::{CATPPUCCIN_MOCHA, DRACULA},
    };
    use std::sync::Arc;

    // ------------------------------------------------------------------
    // The stack on its own
    // ------------------------------------------------------------------

    /// An entry told apart from the others by palette entry 0.
    fn entry(n: u8) -> ColorStackEntry {
        let mut palette = ColorPalette::default();
        palette.set(0, n, n, n);
        ColorStackEntry {
            palette,
            dynamic: DynamicColorOverrides::default(),
            transparent: TransparentColorOverrides::default(),
        }
    }

    /// The marker of the entry a pop returned.
    fn marker(entry: &ColorStackEntry) -> u8 {
        entry.palette.rgb(0, &CATPPUCCIN_MOCHA).0
    }

    fn slot(n: u16) -> ColorStackIndex {
        ColorStackIndex::Slot(ColorStackSlot::new(n).expect("slot in range"))
    }

    #[test]
    fn push_and_pop_are_last_in_first_out() {
        let mut stack = ColorStack::default();
        stack.push(ColorStackIndex::Top, || entry(1));
        stack.push(ColorStackIndex::Top, || entry(2));
        assert_eq!(stack.depth(), 2);
        assert_eq!(stack.pop(ColorStackIndex::Top).map(marker), Some(2));
        assert_eq!(stack.pop(ColorStackIndex::Top).map(marker), Some(1));
        assert_eq!(stack.depth(), 0);
    }

    #[test]
    fn pop_of_an_empty_stack_yields_nothing() {
        let mut stack = ColorStack::default();
        assert_eq!(stack.pop(ColorStackIndex::Top).map(marker), None);
        assert_eq!(stack.depth(), 0);
    }

    #[test]
    fn push_at_full_depth_is_ignored_without_building_the_entry() {
        let mut stack = ColorStack::default();
        for n in 1..=10 {
            stack.push(ColorStackIndex::Top, || entry(n));
        }
        stack.push(ColorStackIndex::Top, || {
            unreachable!("an ignored push must not build its entry")
        });
        assert_eq!(stack.depth(), COLOR_STACK_DEPTH);
        assert_eq!(stack.pop(ColorStackIndex::Top).map(marker), Some(10));
    }

    #[test]
    fn indexed_push_and_pop_leave_the_pointer_alone() {
        let mut stack = ColorStack::default();
        stack.push(slot(3), || entry(7));
        assert_eq!(stack.depth(), 0);
        assert_eq!(stack.pop(slot(3)).map(marker), Some(7));
        assert_eq!(stack.depth(), 0);
    }

    #[test]
    fn indexed_pop_of_an_unfilled_slot_yields_nothing() {
        let mut stack = ColorStack::default();
        stack.push(slot(2), || entry(1));
        assert_eq!(stack.pop(slot(4)).map(marker), None);
        assert_eq!(stack.depth(), 0);
    }

    #[test]
    fn a_top_pop_keeps_the_entry_for_an_indexed_pop() {
        let mut stack = ColorStack::default();
        stack.push(ColorStackIndex::Top, || entry(9));
        assert_eq!(stack.pop(ColorStackIndex::Top).map(marker), Some(9));
        assert_eq!(stack.pop(slot(1)).map(marker), Some(9));
        assert_eq!(stack.depth(), 0);
    }

    #[test]
    fn the_high_water_mark_rises_with_top_pushes_only() {
        let mut stack = ColorStack::default();
        assert_eq!(stack.high_water(), 0);
        stack.push(slot(7), || entry(1));
        assert_eq!(stack.high_water(), 0);
        stack.push(ColorStackIndex::Top, || entry(2));
        stack.push(ColorStackIndex::Top, || entry(3));
        assert_eq!(stack.high_water(), 2);
        let _ = stack.pop(ColorStackIndex::Top);
        let _ = stack.pop(slot(1));
        assert_eq!((stack.depth(), stack.high_water()), (1, 2));
        stack.push(ColorStackIndex::Top, || entry(4));
        assert_eq!((stack.depth(), stack.high_water()), (2, 2));
    }

    #[test]
    fn clear_empties_every_slot_and_the_pointer() {
        let mut stack = ColorStack::default();
        stack.push(ColorStackIndex::Top, || entry(1));
        stack.push(slot(5), || entry(2));
        stack.clear();
        assert_eq!(stack.depth(), 0);
        assert_eq!(stack.high_water(), 0);
        assert_eq!(stack.pop(slot(1)).map(marker), None);
        assert_eq!(stack.pop(slot(5)).map(marker), None);
    }

    // ------------------------------------------------------------------
    // Through real bytes
    // ------------------------------------------------------------------

    const RIS: &[u8] = b"\x1bc";
    const DECSTR: &[u8] = b"\x1b[!p";
    const PUSH: &[u8] = b"\x1b[#P";
    const POP: &[u8] = b"\x1b[#Q";
    const REPORT: &[u8] = b"\x1b[#R";

    struct Rig {
        state: TerminalState,
        rx: crossbeam_channel::Receiver<PtyWrite>,
    }

    impl Rig {
        fn new() -> Self {
            let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
            let mut state = TerminalState::new(tx, None);
            state.set_win_size(80, 24, 8, 16);
            let rig = Self { state, rx };
            rig.replies();
            rig
        }

        fn feed(&mut self, bytes: &[u8]) {
            self.state.handle_incoming_data(bytes);
        }

        /// Every PTY write since the last call, in order.
        fn replies(&self) -> Vec<Vec<u8>> {
            self.rx
                .try_iter()
                .filter_map(|msg| match msg {
                    PtyWrite::Write(bytes) => Some(bytes),
                    PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
                })
                .collect()
        }

        /// The reply to `CSI # R`.
        fn report(&mut self) -> Vec<u8> {
            self.replies();
            self.feed(REPORT);
            self.replies().concat()
        }

        fn palette(&self, index: u8) -> (u8, u8, u8) {
            self.state.handler.color_state.palette_rgb(index)
        }

        fn fg(&self) -> Option<(u8, u8, u8)> {
            self.state
                .handler
                .color_state
                .effective_dynamic(DynamicColorSlot::Foreground)
        }

        fn cursor_text(&self) -> ColorSetting {
            self.state
                .handler
                .color_state
                .setting(DynamicColorSlot::CursorText)
        }

        fn depth(&self) -> usize {
            self.state.handler.color_stack.depth()
        }

        fn resolved(&mut self) -> Arc<freminal_common::colors::ResolvedColors> {
            self.state.handler.color_state.resolved()
        }
    }

    #[test]
    fn the_depth_tracks_pushes_and_stops_at_the_cap() {
        let mut rig = Rig::new();
        assert_eq!(rig.depth(), 0);
        for _ in 0..COLOR_STACK_DEPTH + 3 {
            rig.feed(PUSH);
        }
        assert_eq!(rig.depth(), COLOR_STACK_DEPTH);
        rig.feed(POP);
        assert_eq!(rig.depth(), COLOR_STACK_DEPTH - 1);
    }

    fn osc4(index: u8, r: u8, g: u8, b: u8) -> Vec<u8> {
        format!("\x1b]4;{index};rgb:{r:02x}/{g:02x}/{b:02x}\x1b\\").into_bytes()
    }

    fn osc10(r: u8, g: u8, b: u8) -> Vec<u8> {
        format!("\x1b]10;rgb:{r:02x}/{g:02x}/{b:02x}\x1b\\").into_bytes()
    }

    const OSC21_CURSOR_TEXT: &[u8] = b"\x1b]21;cursor_text=#010203\x1b\\";

    #[test]
    fn pop_restores_the_palette_the_foreground_and_cursor_text() {
        let mut rig = Rig::new();
        let palette = rig.palette(1);
        let fg = rig.fg();
        rig.feed(PUSH);
        rig.feed(&osc10(1, 2, 3));
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(OSC21_CURSOR_TEXT);
        assert_eq!(rig.palette(1), (9, 9, 9));
        assert_eq!(rig.fg(), Some((1, 2, 3)));
        assert_eq!(rig.cursor_text(), ColorSetting::Fixed((1, 2, 3)));

        rig.feed(POP);

        assert_eq!(rig.palette(1), palette);
        assert_eq!(rig.fg(), fg);
        assert_eq!(rig.cursor_text(), ColorSetting::Default);
    }

    #[test]
    fn pop_on_an_empty_stack_changes_nothing() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(&osc10(1, 2, 3));
        rig.feed(POP);
        assert_eq!(rig.palette(1), (9, 9, 9));
        assert_eq!(rig.fg(), Some((1, 2, 3)));
        assert_eq!(rig.depth(), 0);
    }

    #[test]
    fn eleven_pushes_keep_ten_and_ten_pops_restore_them_in_order() {
        let mut rig = Rig::new();
        for i in 1..=11u8 {
            rig.feed(&osc4(1, i, i, i));
            rig.feed(PUSH);
        }
        assert_eq!(rig.depth(), 10);
        rig.feed(&osc4(1, 99, 99, 99));
        for i in (1..=10u8).rev() {
            rig.feed(POP);
            assert_eq!(rig.palette(1), (i, i, i));
        }
        assert_eq!(rig.depth(), 0);
        // Nothing is left below the first entry.
        rig.feed(POP);
        assert_eq!(rig.palette(1), (1, 1, 1));
    }

    #[test]
    fn indexed_store_and_restore_leave_the_depth_alone() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 5, 5, 5));
        rig.feed(b"\x1b[3#P");
        assert_eq!(rig.depth(), 0);
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(b"\x1b[3#Q");
        assert_eq!(rig.palette(1), (5, 5, 5));
        assert_eq!(rig.depth(), 0);
    }

    #[test]
    fn indexed_restore_of_an_unfilled_slot_does_nothing() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(b"\x1b[4#Q");
        assert_eq!(rig.palette(1), (9, 9, 9));
    }

    #[test]
    fn a_popped_slot_can_still_be_restored_by_number() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 5, 5, 5));
        rig.feed(PUSH);
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(POP);
        assert_eq!(rig.palette(1), (5, 5, 5));
        rig.feed(&osc4(1, 7, 7, 7));
        rig.feed(b"\x1b[1#Q");
        assert_eq!(rig.palette(1), (5, 5, 5));
    }

    #[test]
    fn report_is_exact_in_seven_and_eight_bit_framing() {
        let mut rig = Rig::new();
        assert_eq!(rig.report(), b"\x1b[?0;0#Q");
        rig.feed(PUSH);
        rig.feed(PUSH);
        assert_eq!(rig.report(), b"\x1b[?2;2#Q");

        rig.feed(b"\x1b G");
        assert_eq!(rig.report(), b"\x9b?2;2#Q");
        rig.feed(b"\x1b F");
        rig.feed(POP);
        rig.feed(POP);
        // The high-water mark is not lowered by pops.
        assert_eq!(rig.report(), b"\x1b[?0;2#Q");
    }

    #[test]
    fn the_reported_pointer_is_the_slot_that_restores_the_top_entry() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 1, 1, 1));
        rig.feed(PUSH);
        rig.feed(&osc4(1, 2, 2, 2));
        rig.feed(PUSH);
        assert_eq!(rig.report(), b"\x1b[?2;2#Q");
        rig.feed(&osc4(1, 9, 9, 9));
        // `CSI 2 # Q`: the reported index names the second push.
        rig.feed(b"\x1b[2#Q");
        assert_eq!(rig.palette(1), (2, 2, 2));
        // An indexed restore leaves the pointer where it was.
        assert_eq!(rig.report(), b"\x1b[?2;2#Q");
    }

    #[test]
    fn a_pop_lowers_the_pointer_but_not_the_high_water_mark() {
        let mut rig = Rig::new();
        rig.feed(PUSH);
        rig.feed(PUSH);
        rig.feed(POP);
        assert_eq!(rig.report(), b"\x1b[?1;2#Q");
        rig.feed(PUSH);
        assert_eq!(rig.report(), b"\x1b[?2;2#Q");
    }

    #[test]
    fn eleven_pushes_report_ten_and_ten() {
        let mut rig = Rig::new();
        for _ in 0..11 {
            rig.feed(PUSH);
        }
        assert_eq!(rig.report(), b"\x1b[?10;10#Q");
    }

    #[test]
    fn an_indexed_push_after_two_pushes_leaves_the_pointer_and_the_pop_restores_the_top() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 1, 1, 1));
        rig.feed(PUSH);
        rig.feed(&osc4(1, 2, 2, 2));
        rig.feed(PUSH);
        assert_eq!(rig.depth(), 2);

        rig.feed(&osc4(1, 3, 3, 3));
        rig.feed(b"\x1b[5#P");
        assert_eq!(rig.depth(), 2);
        assert_eq!(rig.report(), b"\x1b[?2;2#Q");

        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(POP);
        assert_eq!(rig.palette(1), (2, 2, 2));
        assert_eq!(rig.depth(), 1);
        assert_eq!(rig.report(), b"\x1b[?1;2#Q");
    }

    #[test]
    fn an_indexed_pop_leaves_the_reported_depth_unchanged() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 1, 1, 1));
        rig.feed(PUSH);
        rig.feed(PUSH);
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(b"\x1b[1#Q");
        assert_eq!(rig.palette(1), (1, 1, 1));
        assert_eq!(rig.report(), b"\x1b[?2;2#Q");
    }

    #[test]
    fn report_precedes_the_reply_to_a_following_da1() {
        let mut rig = Rig::new();
        rig.replies();
        rig.feed(b"\x1b[#R\x1b[c");
        let replies = rig.replies().concat();
        assert!(replies.starts_with(b"\x1b[?0;0#Q\x1b[?"), "{replies:?}");
    }

    #[test]
    fn osc_30001_pushes_and_csi_pop_restores() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 5, 5, 5));
        rig.feed(b"\x1b]30001\x1b\\");
        assert_eq!(rig.depth(), 1);
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(POP);
        assert_eq!(rig.palette(1), (5, 5, 5));
    }

    #[test]
    fn csi_push_and_osc_30101_restores() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 5, 5, 5));
        rig.feed(PUSH);
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(b"\x1b]30101\x1b\\");
        assert_eq!(rig.palette(1), (5, 5, 5));
        assert_eq!(rig.depth(), 0);
    }

    #[test]
    fn explicit_csi_0_push_is_a_parameterless_push() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 5, 5, 5));
        rig.feed(b"\x1b[0#P");
        assert_eq!(rig.report(), b"\x1b[?1;1#Q");
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(POP);
        assert_eq!(rig.palette(1), (5, 5, 5));
    }

    #[test]
    fn ris_clears_the_stack() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 5, 5, 5));
        rig.feed(PUSH);
        rig.feed(b"\x1b[2#P");
        rig.feed(RIS);
        assert_eq!(rig.report(), b"\x1b[?0;0#Q");
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(POP);
        rig.feed(b"\x1b[2#Q");
        assert_eq!(rig.palette(1), (9, 9, 9));
    }

    #[test]
    fn decstr_keeps_the_stack() {
        let mut rig = Rig::new();
        rig.feed(&osc10(1, 2, 3));
        rig.feed(PUSH);
        rig.feed(DECSTR);
        assert_eq!(rig.report(), b"\x1b[?1;1#Q");
        rig.feed(POP);
        assert_eq!(rig.fg(), Some((1, 2, 3)));
    }

    #[test]
    fn a_pop_that_changes_nothing_keeps_the_resolved_arc() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 5, 5, 5));
        rig.feed(PUSH);
        let before = rig.resolved();
        rig.feed(POP);
        assert!(Arc::ptr_eq(&before, &rig.resolved()));
    }

    #[test]
    fn a_pop_that_changes_a_palette_entry_or_the_foreground_builds_a_new_arc() {
        let mut rig = Rig::new();
        rig.feed(PUSH);
        rig.feed(&osc4(1, 9, 9, 9));
        let before = rig.resolved();
        rig.feed(POP);
        let after = rig.resolved();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(after.palette[1], CATPPUCCIN_MOCHA.ansi[1]);

        rig.feed(PUSH);
        rig.feed(&osc10(1, 2, 3));
        let before = rig.resolved();
        rig.feed(POP);
        let after = rig.resolved();
        assert!(!Arc::ptr_eq(&before, &after));
        assert_eq!(after.foreground, CATPPUCCIN_MOCHA.foreground);
    }

    #[test]
    fn a_pop_that_changes_only_cursor_text_keeps_the_resolved_arc() {
        let mut rig = Rig::new();
        rig.feed(PUSH);
        rig.feed(OSC21_CURSOR_TEXT);
        let before = rig.resolved();
        rig.feed(POP);
        assert!(Arc::ptr_eq(&before, &rig.resolved()));
        assert_eq!(rig.cursor_text(), ColorSetting::Default);
    }

    #[test]
    fn the_stack_is_shared_across_an_alternate_screen_switch() {
        let mut rig = Rig::new();
        rig.feed(&osc4(1, 5, 5, 5));
        rig.feed(PUSH);
        rig.feed(&osc4(1, 9, 9, 9));
        rig.feed(b"\x1b[?1049h");
        rig.feed(POP);
        assert_eq!(rig.palette(1), (5, 5, 5));
    }

    #[test]
    fn a_default_entry_restores_to_the_theme_current_at_pop_time() {
        let mut rig = Rig::new();
        rig.feed(PUSH);
        rig.feed(&osc10(1, 2, 3));
        rig.state.handler.set_theme(&DRACULA);
        rig.feed(POP);
        assert_eq!(rig.fg(), Some(DRACULA.foreground));
        assert_eq!(rig.palette(1), DRACULA.ansi[1]);
    }
}
