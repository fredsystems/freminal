// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The model of a tab that is being dragged along the tab strip.
//!
//! The tab bar drags tabs the way a browser does. The picked-up tab floats and
//! follows the pointer horizontally, clamped to the strip, and the slot it came
//! from is an empty gap. When the floating tab's centre crosses into a
//! neighbouring slot, that neighbour moves into the gap, so the gap is always
//! under the floating tab. Releasing drops the tab into the gap.
//!
//! Everything here is pure: it works on x positions, slot indices and the
//! frozen geometry of the strip, and draws nothing. Drawing is left to the tab
//! bar.
//!
//! # Slots and the crossing rule
//!
//! The strip shows a run of tabs of one width, `pitch` apart. Slot `i` of the
//! run is the span from its centre minus half a pitch to its centre plus half a
//! pitch. The gap moves from slot `i` to slot `i + 1` when the floating tab's
//! centre passes the midpoint between the two slot centres, which is the
//! boundary between their spans. A tab is thus never moved by a pointer that is
//! still over it: the centre of the floating tab, not the pointer, decides.

use std::ops::Range;

use conv2::ConvUtil;

use super::tabs::TabId;

/// How long a neighbour takes to slide into the gap, in seconds.
pub(super) const TAB_SLIDE_SECONDS: f32 = 0.1;

/// Where the slots of the shown run are: a left edge, a tab width and the
/// distance from one slot's left edge to the next (the width plus the gap
/// between tabs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Slots {
    /// The left edge of slot 0.
    pub(super) left: f32,
    /// The width of a tab.
    pub(super) width: f32,
    /// The distance between the left edges of neighbouring slots.
    pub(super) pitch: f32,
}

impl Slots {
    /// The left edge of slot `slot`.
    pub(super) fn slot_left(self, slot: usize) -> f32 {
        self.pitch
            .mul_add(slot.approx_as::<f32>().unwrap_or(f32::MAX), self.left)
    }

    /// The width of a strip of `run_len` slots, from the left edge of the
    /// first to the right edge of the last.
    pub(super) fn strip_width(self, run_len: usize) -> f32 {
        run_len.checked_sub(1).map_or(0.0, |last| {
            self.pitch
                .mul_add(last.approx_as::<f32>().unwrap_or(f32::MAX), self.width)
        })
    }
}

/// A tab picked up by the pointer, and the geometry the drag is frozen to.
///
/// The run and the slot geometry are those of the frame the tab was picked up
/// in. They stay fixed for the whole drag, so the slots do not move under the
/// pointer; a strip that no longer matches them cancels the drag instead.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct TabDrag {
    /// The dragged tab's index in the whole tab list.
    pub(super) from: usize,
    /// The pointer's x minus the tab's left edge at pickup, so the tab does
    /// not jump under the pointer.
    pub(super) grab_offset: f32,
    /// The tabs the strip showed at pickup, as indices into the whole list.
    pub(super) run: Range<usize>,
    /// The id of each tab of the run at pickup, in order. The dragged tab is
    /// the one at [`Self::start_slot`]. An index names a position, and tabs
    /// move under it (one before the run is closed, the list is reordered by
    /// a shortcut), so the drag follows the ids: it goes on only while the tabs
    /// at the run's indices are these.
    pub(super) run_ids: Vec<TabId>,
    /// The slots of the run at pickup.
    pub(super) slots: Slots,
    /// The height of a tab at pickup.
    pub(super) height: f32,
    /// The last x the pointer was seen at, kept for the frames on which the
    /// pointer is outside the window and egui reports no position.
    pub(super) pointer_x: f32,
}

/// Whether the press of a cancelled drag is still down.
///
/// A drag cancelled while the primary button is held (Escape, or a strip that
/// changed under it) leaves the rest of the press behind: the motion and the
/// release that follow are not the terminal's. The bar owns the pointer until
/// the button comes up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum CancelledPress {
    /// A drag was cancelled and the button is still down.
    Held,
    /// No cancelled press is down.
    #[default]
    Clear,
}

/// Where a drag's floating tab is, and the slot the gap is in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct DragPlacement {
    /// The left edge of the floating tab, held inside the strip.
    pub(super) floating_left: f32,
    /// The slot the gap is in, counted from the first slot of the run.
    pub(super) gap: usize,
}

impl TabDrag {
    /// The slot the dragged tab started in: its position in the run.
    pub(super) const fn start_slot(&self) -> usize {
        self.from.saturating_sub(self.run.start)
    }

    /// Where the floating tab is and where the gap is, for the pointer's last
    /// x, with the strip's first slot at `strip_left`.
    ///
    /// The strip spans [`Slots::strip_width`] of the run from `strip_left`,
    /// which is how this derives its right edge. The caller must have
    /// allocated the strip at exactly that width, as the strip draw does, so
    /// a change to how the strip is allocated has to change both. The left
    /// edge the drag froze at pickup is `self.slots.left`; the strip draws
    /// from where the layout puts it now, so it passes that.
    pub(super) fn placement(&self, strip_left: f32) -> DragPlacement {
        let run_len = self.run.len();
        let slots = Slots {
            left: strip_left,
            ..self.slots
        };
        let floating = floating_left(
            self.pointer_x,
            self.grab_offset,
            strip_left,
            strip_left + slots.strip_width(run_len),
            slots.width,
        );
        DragPlacement {
            floating_left: floating,
            gap: gap_slot(floating + slots.width / 2.0, slots, run_len),
        }
    }
}

/// The left edge of the floating tab: the pointer's x less where the tab was
/// grabbed, held so the tab stays inside the strip, which spans from
/// `strip_left` to `strip_right`.
///
/// A strip narrower than the tab pins the tab to its left edge.
pub(super) fn floating_left(
    pointer_x: f32,
    grab_offset: f32,
    strip_left: f32,
    strip_right: f32,
    tab_width: f32,
) -> f32 {
    let furthest = (strip_right - tab_width).max(strip_left);
    (pointer_x - grab_offset).max(strip_left).min(furthest)
}

/// The slot the gap is in, given the x of the floating tab's centre: the slot
/// whose span holds it, held to the run's `run_len` slots.
///
/// The boundary between two neighbouring slots is the midpoint of their
/// centres, so a one-slot move needs the centre to travel half a pitch.
pub(super) fn gap_slot(floating_centre: f32, slots: Slots, run_len: usize) -> usize {
    let Some(last) = run_len.checked_sub(1) else {
        return 0;
    };
    // The distance from the left edge of slot 0's span, which lies half the
    // gap to the left of the tab.
    let from_span_start = floating_centre - slots.left + (slots.pitch - slots.width) / 2.0;
    if from_span_start.is_nan() || from_span_start <= 0.0 || slots.pitch <= 0.0 {
        return 0;
    }
    (from_span_start / slots.pitch)
        .floor()
        .approx_as::<usize>()
        .unwrap_or(last)
        .min(last)
}

/// The slot the tab at position `run_pos` of the run sits in while tab
/// `from_pos` is dragged and the gap is in slot `gap`.
///
/// The dragged tab itself is in the gap. Every tab between the dragged tab's
/// slot and the gap shifts one slot toward the dragged tab's slot; the others
/// stay.
pub(super) const fn slot_of(run_pos: usize, from_pos: usize, gap: usize) -> usize {
    if run_pos == from_pos {
        gap
    } else if from_pos < run_pos && run_pos <= gap {
        run_pos - 1
    } else if gap <= run_pos && run_pos < from_pos {
        run_pos + 1
    } else {
        run_pos
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Five slots of 100 points, 110 apart, from x = 20.
    const SLOTS: Slots = Slots {
        left: 20.0,
        width: 100.0,
        pitch: 110.0,
    };
    const RUN_LEN: usize = 5;

    /// The x of the floating centre that sits at the boundary after `slot`:
    /// the midpoint of the centres of `slot` and the next one.
    fn boundary_after(slot: usize) -> f32 {
        SLOTS.slot_left(slot) + SLOTS.width / 2.0 + SLOTS.pitch / 2.0
    }

    /// A drag of the tab in slot 2 of [`SLOTS`], grabbed 40 points from its
    /// left edge, with the pointer at `pointer_x`.
    fn drag_with_pointer_at(pointer_x: f32) -> TabDrag {
        TabDrag {
            from: 2,
            grab_offset: 40.0,
            run: 0..RUN_LEN,
            run_ids: Vec::new(),
            slots: SLOTS,
            height: 28.0,
            pointer_x,
        }
    }

    #[test]
    fn the_placement_has_the_gap_under_the_floating_tab() {
        // The pointer is over the tab's own slot, at the grab offset.
        let own = drag_with_pointer_at(SLOTS.slot_left(2) + 40.0).placement(SLOTS.left);
        assert!((own.floating_left - SLOTS.slot_left(2)).abs() < f32::EPSILON);
        assert_eq!(own.gap, 2);

        // Dragged a pitch to the right, the tab is in the next slot.
        let next =
            drag_with_pointer_at(SLOTS.slot_left(2) + 40.0 + SLOTS.pitch).placement(SLOTS.left);
        assert!((next.floating_left - SLOTS.slot_left(3)).abs() < f32::EPSILON);
        assert_eq!(next.gap, 3);
    }

    #[test]
    fn the_placement_holds_the_tab_and_the_gap_inside_the_strip_at_both_ends() {
        let far_left = drag_with_pointer_at(-500.0).placement(SLOTS.left);
        assert!((far_left.floating_left - SLOTS.left).abs() < f32::EPSILON);
        assert_eq!(far_left.gap, 0);

        // The last tab's right edge is the strip's: left + strip width.
        let far_right = drag_with_pointer_at(5000.0).placement(SLOTS.left);
        assert!((far_right.floating_left - SLOTS.slot_left(RUN_LEN - 1)).abs() < f32::EPSILON);
        assert_eq!(far_right.gap, RUN_LEN - 1);
    }

    #[test]
    fn the_placement_follows_the_strip_left_it_is_given() {
        // The strip drawn 80 points right of where the drag froze its slots,
        // more than half a pitch.
        let moved = 80.0;
        let drag = drag_with_pointer_at(SLOTS.slot_left(2) + 40.0);
        let placement = drag.placement(SLOTS.left + moved);
        // The pointer has not moved, so the tab is now 80 points left of its
        // slot, and the gap is where that puts its centre.
        assert!((placement.floating_left - SLOTS.slot_left(2)).abs() < f32::EPSILON);
        assert_eq!(placement.gap, 1);
        // And the far left of the strip is the strip's left, not the frozen one.
        let pinned = drag_with_pointer_at(-500.0).placement(SLOTS.left + moved);
        assert!((pinned.floating_left - (SLOTS.left + moved)).abs() < f32::EPSILON);
    }

    #[test]
    fn slots_are_a_pitch_apart_and_the_strip_ends_at_the_last_tab() {
        assert!((SLOTS.slot_left(0) - 20.0).abs() < f32::EPSILON);
        assert!((SLOTS.slot_left(3) - 350.0).abs() < f32::EPSILON);
        // Four pitches and a width: 4 * 110 + 100.
        assert!((SLOTS.strip_width(RUN_LEN) - 540.0).abs() < f32::EPSILON);
        assert!((SLOTS.strip_width(1) - 100.0).abs() < f32::EPSILON);
        assert!(SLOTS.strip_width(0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_floating_tab_follows_the_pointer_by_the_grab_offset() {
        let left = floating_left(300.0, 40.0, 20.0, 560.0, 100.0);
        assert!((left - 260.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_floating_tab_is_held_inside_the_strip_at_both_ends() {
        // Far left of the strip: the tab sits at the strip's left edge.
        let left = floating_left(-500.0, 40.0, 20.0, 560.0, 100.0);
        assert!((left - 20.0).abs() < f32::EPSILON, "left end, got {left}");
        // Far right: the tab's right edge is the strip's right edge.
        let right = floating_left(5000.0, 40.0, 20.0, 560.0, 100.0);
        assert!(
            (right - 460.0).abs() < f32::EPSILON,
            "right end, got {right}"
        );
        // Exactly at the limits it is not moved.
        let at_left = floating_left(60.0, 40.0, 20.0, 560.0, 100.0);
        assert!((at_left - 20.0).abs() < f32::EPSILON);
        let at_right = floating_left(500.0, 40.0, 20.0, 560.0, 100.0);
        assert!((at_right - 460.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_strip_narrower_than_the_tab_pins_the_tab_to_its_left_edge() {
        let left = floating_left(100.0, 10.0, 20.0, 70.0, 100.0);
        assert!((left - 20.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_gap_stays_where_the_tab_started_until_the_centre_crosses_the_midpoint() {
        // Tab 2 is picked up: its own centre and a little either side of it.
        let centre = SLOTS.slot_left(2) + SLOTS.width / 2.0;
        for offset in [-50.0, -10.0, 0.0, 10.0, 50.0] {
            assert_eq!(
                gap_slot(centre + offset, SLOTS, RUN_LEN),
                2,
                "offset {offset}"
            );
        }
        // Just short of each neighbouring boundary it is still slot 2.
        assert_eq!(gap_slot(boundary_after(2) - 0.01, SLOTS, RUN_LEN), 2);
        assert_eq!(gap_slot(boundary_after(1) + 0.01, SLOTS, RUN_LEN), 2);
    }

    #[test]
    fn crossing_one_midpoint_moves_the_gap_one_slot() {
        assert_eq!(gap_slot(boundary_after(2) + 0.01, SLOTS, RUN_LEN), 3);
        assert_eq!(gap_slot(boundary_after(1) - 0.01, SLOTS, RUN_LEN), 1);
        // And the next boundary one more.
        assert_eq!(gap_slot(boundary_after(3) - 0.01, SLOTS, RUN_LEN), 3);
        assert_eq!(gap_slot(boundary_after(3) + 0.01, SLOTS, RUN_LEN), 4);
    }

    /// The neighbour moves once the dragged tab's centre has travelled half a
    /// pitch, which is the neighbour's own left edge when the tabs touch.
    #[test]
    fn the_midpoint_is_half_a_pitch_from_the_slot_centre() {
        let centre = SLOTS.slot_left(2) + SLOTS.width / 2.0;
        assert!((boundary_after(2) - (centre + SLOTS.pitch / 2.0)).abs() < f32::EPSILON);
    }

    #[test]
    fn dragging_past_either_end_of_the_run_keeps_the_gap_in_the_run() {
        assert_eq!(gap_slot(100_000.0, SLOTS, RUN_LEN), RUN_LEN - 1);
        assert_eq!(gap_slot(-100_000.0, SLOTS, RUN_LEN), 0);
        assert_eq!(gap_slot(f32::NAN, SLOTS, RUN_LEN), 0);
        assert_eq!(gap_slot(f32::INFINITY, SLOTS, RUN_LEN), RUN_LEN - 1);
    }

    #[test]
    fn an_empty_or_degenerate_run_has_its_gap_in_slot_zero() {
        assert_eq!(gap_slot(300.0, SLOTS, 0), 0);
        let flat = Slots {
            pitch: 0.0,
            ..SLOTS
        };
        assert_eq!(gap_slot(300.0, flat, RUN_LEN), 0);
    }

    #[test]
    fn a_neighbour_between_the_tab_and_a_gap_to_its_right_shifts_left() {
        // Tab 1 dragged to slot 3: tabs 2 and 3 move into slots 1 and 2.
        let slots: Vec<usize> = (0..RUN_LEN).map(|pos| slot_of(pos, 1, 3)).collect();
        assert_eq!(slots, [0, 3, 1, 2, 4]);
    }

    #[test]
    fn a_neighbour_between_the_tab_and_a_gap_to_its_left_shifts_right() {
        // Tab 3 dragged to slot 1: tabs 1 and 2 move into slots 2 and 3.
        let slots: Vec<usize> = (0..RUN_LEN).map(|pos| slot_of(pos, 3, 1)).collect();
        assert_eq!(slots, [0, 2, 3, 1, 4]);
    }

    #[test]
    fn with_the_gap_where_the_tab_started_nothing_moves() {
        for from in 0..RUN_LEN {
            let slots: Vec<usize> = (0..RUN_LEN).map(|pos| slot_of(pos, from, from)).collect();
            assert_eq!(slots, [0, 1, 2, 3, 4]);
        }
    }

    /// Every tab has a slot of its own, whatever the pickup and the gap.
    #[test]
    fn every_tab_gets_a_slot_of_its_own() {
        for from in 0..RUN_LEN {
            for gap in 0..RUN_LEN {
                let mut taken: Vec<usize> =
                    (0..RUN_LEN).map(|pos| slot_of(pos, from, gap)).collect();
                taken.sort_unstable();
                assert_eq!(taken, [0, 1, 2, 3, 4], "from {from}, gap {gap}");
            }
        }
    }

    #[test]
    fn one_crossing_moves_exactly_one_neighbour_into_the_gap() {
        // Tab 2 dragged right across the boundary to slot 3: only tab 3 moves,
        // into slot 2, the slot tab 2 left.
        let gap = gap_slot(boundary_after(2) + 0.01, SLOTS, RUN_LEN);
        let slots: Vec<usize> = (0..RUN_LEN).map(|pos| slot_of(pos, 2, gap)).collect();
        assert_eq!(slots, [0, 1, 3, 2, 4]);
    }

    #[test]
    fn the_dragged_tabs_position_is_its_index_less_the_run_start() {
        let drag = TabDrag {
            from: 5,
            grab_offset: 10.0,
            run: 3..8,
            run_ids: (3..8).map(TabId::offset).collect(),
            slots: SLOTS,
            height: 30.0,
            pointer_x: 0.0,
        };
        assert_eq!(drag.start_slot(), 2);
    }
}
