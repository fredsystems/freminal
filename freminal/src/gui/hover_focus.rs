// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whether focus may follow the mouse on a frame: one answer for all panes,
//! and what has to be recorded at a frame's end to give it.

use super::chrome_damage::ChromeTabSnapshot;
use super::panes::{HoverFocus, PaneId, TabBarPointer};
use super::tabs::TabId;
use super::window::PerWindowState;
use super::window_overlay::TerminalHold;

/// Whether a pointer position still means what it meant when the last frame
/// was drawn.
///
/// A motion too slight to be drawn stays queued until the next frame, so it can
/// be older than a change made since. This is the one place that asks whether
/// it is: which tab and pane are active, and which pane is where. Any further
/// thing that changes what a position means belongs here.
///
/// The other reasons hovering holds back answer other questions and are not
/// part of this: whether there is a motion at all, and who owns the pointer
/// (an overlay, the tab bar).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PanesUnderPointer {
    /// As the last frame left them, or there has been no frame yet.
    AsLastFrame,
    /// Focus is elsewhere, or a pane is.
    Changed,
}

/// Compare this frame's panes with the last frame's: the `active` tab and pane
/// with `last_active`, recorded at its end, and `layout` with what it `drew`.
/// Ids and rects are compared exactly. Nothing is allocated.
///
/// `last_active` is `None` only before the first frame, when nothing has been
/// drawn to compare with.
pub(super) fn panes_under_pointer(
    last_active: Option<(TabId, PaneId)>,
    active: (TabId, PaneId),
    drew: &ChromeTabSnapshot,
    layout: &[(PaneId, egui::Rect)],
) -> PanesUnderPointer {
    let Some(last_active) = last_active else {
        return PanesUnderPointer::AsLastFrame;
    };
    let ids = layout.iter().map(|(id, _)| *id);
    let rects = layout.iter().map(|(_, rect)| rect);
    if last_active == active
        && drew.pane_ids.iter().copied().eq(ids)
        && drew.layout.pane_rects().iter().eq(rects)
    {
        PanesUnderPointer::AsLastFrame
    } else {
        PanesUnderPointer::Changed
    }
}

/// The active tab and its active pane.
pub(super) fn shown_pane(win: &PerWindowState) -> (TabId, PaneId) {
    let tab = win.tabs.active_tab();
    (tab.id, tab.active_pane)
}

/// Record which pane this frame leaves active. Called once nothing more in the
/// frame can move focus.
pub(super) fn record_active_pane_at_frame_end(win: &mut PerWindowState) {
    win.active_pane_at_frame_end = Some(shown_pane(win));
}

/// Whether focus may follow the mouse on this frame, and if not, why.
///
/// Hovering follows only on a frame that holds a motion event. That is a fact
/// about the frame, so nothing has to be remembered between frames. Neither
/// `Pointer::delta` nor `Pointer::is_moving` answers it: the delta is zero on
/// the frame the pointer enters the window, and `is_moving` follows recent
/// velocity. A motion that was not worth a frame of its own stays queued in
/// egui until the next frame drawn, which is why hovering also holds back when
/// the panes under the pointer have changed (see [`PanesUnderPointer`]).
pub(super) fn hover_focus_this_frame(
    ctx: &egui::Context,
    terminals: TerminalHold,
    tab_bar: TabBarPointer,
    panes: PanesUnderPointer,
) -> HoverFocus {
    if terminals != TerminalHold::Free {
        return HoverFocus::OverlayOpen;
    }
    let from_tab_bar = HoverFocus::from(tab_bar);
    if from_tab_bar != HoverFocus::Follows {
        return from_tab_bar;
    }
    let moved = ctx.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::PointerMoved(_)))
    });
    if !moved {
        return HoverFocus::PointerStill;
    }
    match panes {
        PanesUnderPointer::Changed => HoverFocus::PanesChanged,
        PanesUnderPointer::AsLastFrame => HoverFocus::Follows,
    }
}

#[cfg(test)]
mod hover_focus_tests {
    //! Focus following the mouse, decided by the real per-frame function over
    //! frames of a real `egui::Context`. The pane loop of `update()` needs a GL
    //! context, so `Fixture::frame` repeats its per-pane step: the same calls,
    //! in the same order, on a real window's pane tree.

    use super::{
        PanesUnderPointer, hover_focus_this_frame, panes_under_pointer,
        record_active_pane_at_frame_end, shown_pane,
    };
    use crate::gui::FreminalGui;
    use crate::gui::actions::focus_pane_in_tabs;
    use crate::gui::app_impl::close_dead_panes_and_record_visibility;
    use crate::gui::chrome_damage::{ChromeLayoutSample, ChromeTabSnapshot};
    use crate::gui::frame_drain::DeadPaneOutcome;
    use crate::gui::geometry_interop;
    use crate::gui::pane_grid::tab_pane_layout;
    use crate::gui::panes::{
        HoverFocus, PaneId, PaneIdGenerator, PaneLife, SplitDirection, TabBarPointer,
        should_focus_inactive_pane,
    };
    use crate::gui::restored_session::RestoredSession;
    use crate::gui::tabs::TabId;
    use crate::gui::test_support::{gui_with_windows, pane_with_input_rx};
    use crate::gui::window::PerWindowState;
    use crate::gui::window_overlay::{PointerReach, TerminalHold, pointer_reach};
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_terminal_emulator::recording::RecordingSwap;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::WindowId;

    /// Over the left half of the window, and over the right half.
    const LEFT: egui::Pos2 = egui::pos2(100.0, 300.0);
    const RIGHT: egui::Pos2 = egui::pos2(700.0, 300.0);

    /// Whether a frame's primary button was pressed over a pane.
    #[derive(Debug, Clone, Copy)]
    enum Click {
        Pressed,
        Absent,
    }

    struct Fixture {
        ctx: egui::Context,
        gui: FreminalGui,
        /// The size of the window the next frame is drawn in.
        window: egui::Vec2,
        win: PerWindowState,
        ids: PaneIdGenerator,
        /// A pane the next frame focuses after its pane loop, as a key
        /// action does.
        focused_after_the_panes: Option<PaneId>,
    }

    impl Fixture {
        /// One window with one pane.
        fn new() -> (Self, PaneId) {
            let (mut gui, _panes) = gui_with_windows(&Config::default(), &[1]);
            let win = gui
                .windows
                .remove(&WindowId::for_test(1))
                .expect("window 1 exists");
            let first = win.tabs.active_tab().active_pane;
            let ctx = egui::Context::default();
            let fixture = Self {
                ctx,
                gui,
                window: egui::vec2(800.0, 600.0),
                win,
                ids: PaneIdGenerator::new(100),
                focused_after_the_panes: None,
            };
            (fixture, first)
        }

        /// Split the active pane side by side and focus the new one, as the
        /// split key does.
        fn split_active(&mut self) -> PaneId {
            let id = self.ids.next_id();
            let (pane, _rx) = pane_with_input_rx(id, TerminalSnapshot::empty());
            let tab = self.win.tabs.active_tab_mut();
            tab.pane_tree
                .split_with_id(tab.active_pane, SplitDirection::Horizontal, pane)
                .expect("the split succeeds");
            self.win.focus_pane_in_active_tab(id);
            id
        }

        fn active(&self) -> PaneId {
            self.win.tabs.active_tab().active_pane
        }

        /// Draw one frame with `events`, and return what it decided about
        /// hovering.
        fn frame(
            &mut self,
            events: Vec<egui::Event>,
            hold: TerminalHold,
            tab_bar: TabBarPointer,
            click: Click,
        ) -> HoverFocus {
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, self.window);
            let raw = egui::RawInput {
                screen_rect: Some(window),
                events,
                ..egui::RawInput::default()
            };
            let win = &mut self.win;
            let focused_after_the_panes = self.focused_after_the_panes.take();
            let mut decided = None;
            self.ctx
                .run_ui(raw, |ui| {
                    let layout: Vec<(PaneId, egui::Rect)> = tab_pane_layout(
                        win.tabs.active_tab(),
                        geometry_interop::rect_from_egui(window),
                    )
                    .panes
                    .iter()
                    .map(|(id, rect)| (*id, geometry_interop::rect_to_egui(*rect)))
                    .collect();
                    let panes = panes_under_pointer(
                        win.active_pane_at_frame_end,
                        shown_pane(win),
                        &win.prev_chrome_tab_snapshot,
                        &layout,
                    );
                    let hover = hover_focus_this_frame(ui.ctx(), hold, tab_bar, panes);
                    decided = Some(hover);
                    let active = win.tabs.active_tab().active_pane;
                    for &(pane_id, rect) in &layout {
                        let pos = ui.ctx().pointer_hover_pos();
                        let over = pos.is_some_and(|pos| rect.contains(pos));
                        let clicked = over && matches!(click, Click::Pressed);
                        if pane_id != active
                            && pointer_reach(ui.ctx(), pos, pane_id) == PointerReach::Reaches
                            && should_focus_inactive_pane(clicked, true, over, hover)
                        {
                            win.focus_pane_in_active_tab(pane_id);
                        }
                    }
                    // The layout this frame drew, kept as the chrome snapshot
                    // keeps it.
                    let mut drew = win.take_chrome_snapshot_buffers();
                    drew.pane_ids.clear();
                    drew.pane_ids.extend(layout.iter().map(|(id, _)| *id));
                    drew.layout.refill(None, window, &layout);
                    win.commit_chrome_snapshot(drew);
                    if let Some(pane) = focused_after_the_panes {
                        win.focus_pane_in_active_tab(pane);
                    }
                    record_active_pane_at_frame_end(win);
                })
                .drop_without_applying_deltas();
            decided.expect("the frame ran")
        }

        /// A frame with nothing held back.
        fn plain_frame(&mut self, events: Vec<egui::Event>) -> HoverFocus {
            self.frame(
                events,
                TerminalHold::Free,
                TabBarPointer::Free,
                Click::Absent,
            )
        }
    }

    fn moved_to(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![egui::Event::PointerMoved(pos)]
    }

    #[test]
    fn a_pointer_resting_over_an_inactive_pane_does_not_take_focus() {
        let (mut f, first) = Fixture::new();
        let second = f.split_active();
        f.plain_frame(moved_to(LEFT));
        assert_eq!(f.active(), first, "moving there takes focus");

        // Focus moves by another route; the pointer stays where it is.
        f.win.focus_pane_in_active_tab(second);
        assert_eq!(f.plain_frame(Vec::new()), HoverFocus::PointerStill);
        assert_eq!(f.active(), second);
    }

    #[test]
    fn a_new_split_keeps_focus_while_the_pointer_rests_over_the_old_pane() {
        let (mut f, first) = Fixture::new();
        f.plain_frame(moved_to(LEFT));
        let second = f.split_active();
        assert_ne!(first, second);
        f.plain_frame(Vec::new());
        assert_eq!(f.active(), second);
    }

    #[test]
    fn the_pointer_entering_the_window_takes_focus() {
        let (mut f, first) = Fixture::new();
        f.split_active();
        assert_eq!(f.plain_frame(moved_to(LEFT)), HoverFocus::Follows);
        assert_eq!(f.active(), first);
    }

    #[test]
    fn a_motion_event_at_an_unchanged_position_takes_focus() {
        let (mut f, first) = Fixture::new();
        let second = f.split_active();
        f.plain_frame(moved_to(LEFT));
        f.win.focus_pane_in_active_tab(second);
        f.plain_frame(Vec::new());
        assert_eq!(f.plain_frame(moved_to(LEFT)), HoverFocus::Follows);
        assert_eq!(f.active(), first);
    }

    /// Over the left half, the third quarter and the last quarter of a row of
    /// three panes.
    const ROW: [egui::Pos2; 3] = [
        egui::pos2(100.0, 300.0),
        egui::pos2(500.0, 300.0),
        egui::pos2(700.0, 300.0),
    ];

    /// Three panes side by side, the last one active, in layout order.
    fn row() -> (Fixture, [PaneId; 3]) {
        let (mut f, first) = Fixture::new();
        let second = f.split_active();
        let third = f.split_active();
        (f, [first, second, third])
    }

    #[test]
    fn an_old_motion_does_not_take_focus_back_from_a_pane_focused_between_frames() {
        let (mut f, first) = Fixture::new();
        let second = f.split_active();
        f.plain_frame(moved_to(LEFT));
        assert_eq!(f.active(), first);

        // The motion inside the first pane is queued for the next frame when
        // something else, a notification say, focuses the second.
        let _ = focus_pane_in_tabs(&mut f.win.tabs, second);
        assert_eq!(f.plain_frame(moved_to(LEFT)), HoverFocus::PanesChanged);
        assert_eq!(f.active(), second);

        assert_eq!(f.plain_frame(moved_to(LEFT)), HoverFocus::Follows);
        assert_eq!(f.active(), first, "it is held back for one frame");
    }

    #[test]
    fn an_old_motion_does_not_take_focus_from_the_replacement_of_an_exited_pane() {
        let (mut f, panes) = row();
        f.plain_frame(Vec::new());
        let dying = panes[2];
        assert_eq!(f.active(), dying);

        f.win
            .tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(dying)
            .expect("the pane exists")
            .life = PaneLife::CloseRequested;
        let outcome = close_dead_panes_and_record_visibility(
            &mut f.win,
            &RecordingSwap::default(),
            &mut RestoredSession::new(),
        );
        assert!(matches!(outcome, DeadPaneOutcome::Continue));
        let replacement = f.active();
        assert_ne!(replacement, dying);

        // Two panes are left, each half the window.
        let other = panes[..2]
            .iter()
            .position(|&pane| pane != replacement)
            .expect("another pane is left");
        let over_other = [LEFT, RIGHT][other];
        f.plain_frame(moved_to(over_other));
        assert_eq!(f.active(), replacement);
    }

    #[test]
    fn a_pointer_sweeping_over_three_panes_focuses_the_last() {
        let (mut f, panes) = row();
        f.plain_frame(Vec::new());
        for (pos, pane) in ROW.into_iter().zip(panes) {
            assert_eq!(f.plain_frame(moved_to(pos)), HoverFocus::Follows);
            assert_eq!(f.active(), pane);
        }
    }

    #[test]
    fn a_focus_change_made_by_a_frame_does_not_hold_back_the_next_motion() {
        let (mut f, first) = Fixture::new();
        let second = f.split_active();
        f.focused_after_the_panes = Some(first);
        f.plain_frame(Vec::new());
        assert_eq!(f.active(), first);

        assert_eq!(f.plain_frame(moved_to(RIGHT)), HoverFocus::Follows);
        assert_eq!(f.active(), second);
    }

    #[test]
    fn a_click_takes_focus_on_a_held_back_frame() {
        let (mut f, first) = Fixture::new();
        let second = f.split_active();
        f.plain_frame(moved_to(LEFT));
        let _ = focus_pane_in_tabs(&mut f.win.tabs, second);
        let hover = f.frame(
            moved_to(LEFT),
            TerminalHold::Free,
            TabBarPointer::Free,
            Click::Pressed,
        );
        assert_eq!(hover, HoverFocus::PanesChanged);
        assert_eq!(f.active(), first);
    }

    #[test]
    fn a_tab_switch_between_frames_holds_back_an_old_motion() {
        let (mut f, _first) = Fixture::new();
        let pane = f.ids.next_id();
        let (tab, _rx) = crate::gui::test_support::tab_with_input_rx(TabId::offset(1), pane);
        f.win.tabs.add_tab(tab);
        let second = f.split_active();
        let _ = f.win.tabs.switch_to(0);
        f.plain_frame(moved_to(LEFT));

        f.win.switch_to_tab_n(1);
        assert_eq!(f.plain_frame(moved_to(LEFT)), HoverFocus::PanesChanged);
        assert_eq!(f.active(), second);
    }

    #[test]
    fn a_pane_closing_under_the_queued_motion_leaves_focus_where_it_was() {
        let (mut f, [first, second, third]) = row();
        f.win.focus_pane_in_active_tab(second);
        f.plain_frame(Vec::new());

        // Over the second pane now; over the third once the first has closed.
        let pos = ROW[1];
        f.win
            .tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(first)
            .expect("the pane exists")
            .life = PaneLife::CloseRequested;
        let outcome = close_dead_panes_and_record_visibility(
            &mut f.win,
            &RecordingSwap::default(),
            &mut RestoredSession::new(),
        );
        assert!(matches!(outcome, DeadPaneOutcome::Continue));
        assert_eq!(f.active(), second);

        assert_eq!(f.plain_frame(moved_to(pos)), HoverFocus::PanesChanged);
        assert_eq!(f.active(), second);
        assert_eq!(f.plain_frame(moved_to(pos)), HoverFocus::Follows);
        assert_eq!(f.active(), third);
    }

    /// Move the active pane left with the pointer resting at `pos`, over it,
    /// and check that `other`, which takes its place, waits for a new motion.
    fn assert_a_move_holds_an_old_motion_back(f: &mut Fixture, pos: egui::Pos2, other: PaneId) {
        let moved = f.active();
        f.plain_frame(moved_to(pos));
        assert_eq!(f.active(), moved);

        f.gui
            .apply_deferred_action(KeyAction::MovePaneLeft, &mut f.win, WindowId::for_test(1));
        assert_eq!(f.plain_frame(moved_to(pos)), HoverFocus::PanesChanged);
        assert_eq!(f.active(), moved);
        assert_eq!(f.plain_frame(moved_to(pos)), HoverFocus::Follows);
        assert_eq!(f.active(), other);
    }

    #[test]
    fn a_pane_move_holds_an_old_motion_back() {
        let (mut f, [first, second, _third]) = row();
        f.win.focus_pane_in_active_tab(second);
        f.plain_frame(Vec::new());
        assert_a_move_holds_an_old_motion_back(&mut f, ROW[1], first);
    }

    #[test]
    fn a_swap_of_equal_panes_holds_an_old_motion_back() {
        let (mut f, first) = Fixture::new();
        f.split_active();
        f.plain_frame(Vec::new());
        assert_a_move_holds_an_old_motion_back(&mut f, RIGHT, first);
    }

    #[test]
    fn a_window_resize_holds_an_old_motion_back() {
        let (mut f, [first, second, _third]) = row();
        f.win.focus_pane_in_active_tab(second);
        f.plain_frame(Vec::new());
        f.plain_frame(moved_to(ROW[1]));
        assert_eq!(f.active(), second);

        // Twice as wide: the first pane now reaches past the pointer.
        f.window = egui::vec2(1600.0, 600.0);
        assert_eq!(f.plain_frame(moved_to(ROW[1])), HoverFocus::PanesChanged);
        assert_eq!(f.active(), second);
        assert_eq!(f.plain_frame(moved_to(ROW[1])), HoverFocus::Follows);
        assert_eq!(f.active(), first);
    }

    #[test]
    fn the_panes_are_changed_by_another_active_pane_or_another_place() {
        let mut ids = PaneIdGenerator::new(100);
        let (a, b) = (ids.next_id(), ids.next_id());
        let tab = TabId::first();
        let left = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(400.0, 600.0));
        let right = egui::Rect::from_min_max(egui::pos2(400.0, 0.0), egui::pos2(800.0, 600.0));
        let wider = egui::Rect::from_min_max(egui::pos2(400.0, 0.0), egui::pos2(800.5, 600.0));
        let layout = [(a, left), (b, right)];
        let drew = ChromeTabSnapshot {
            pane_ids: vec![a, b],
            layout: ChromeLayoutSample::of(None, left.union(right), &layout),
            ..ChromeTabSnapshot::default()
        };
        let now = (tab, a);
        for (what, last_active, now_drawn, expected) in [
            (
                "the same",
                Some(now),
                layout.to_vec(),
                PanesUnderPointer::AsLastFrame,
            ),
            (
                "ids swapped",
                Some(now),
                vec![(b, left), (a, right)],
                PanesUnderPointer::Changed,
            ),
            (
                "a rect changed",
                Some(now),
                vec![(a, left), (b, wider)],
                PanesUnderPointer::Changed,
            ),
            (
                "a pane gone",
                Some(now),
                vec![(a, left)],
                PanesUnderPointer::Changed,
            ),
            (
                "another active pane",
                Some((tab, b)),
                layout.to_vec(),
                PanesUnderPointer::Changed,
            ),
            (
                "another tab",
                Some((TabId::offset(1), a)),
                layout.to_vec(),
                PanesUnderPointer::Changed,
            ),
            (
                "no previous frame",
                None,
                vec![(b, wider)],
                PanesUnderPointer::AsLastFrame,
            ),
        ] {
            assert_eq!(
                panes_under_pointer(last_active, now, &drew, &now_drawn),
                expected,
                "{what}"
            );
        }
    }

    #[test]
    fn a_click_takes_focus_with_the_pointer_still() {
        let (mut f, first) = Fixture::new();
        let second = f.split_active();
        f.plain_frame(moved_to(LEFT));
        f.win.focus_pane_in_active_tab(second);
        f.frame(
            Vec::new(),
            TerminalHold::Free,
            TabBarPointer::Free,
            Click::Pressed,
        );
        assert_eq!(f.active(), first);
    }

    #[test]
    fn an_overlay_that_closes_in_this_frame_holds_hover_back_for_that_frame_only() {
        let (mut f, first) = Fixture::new();
        let second = f.split_active();
        f.plain_frame(moved_to(RIGHT));
        let closing = f.frame(
            moved_to(LEFT),
            TerminalHold::HeldForThisFrame,
            TabBarPointer::Free,
            Click::Absent,
        );
        assert_eq!(closing, HoverFocus::OverlayOpen);
        assert_eq!(f.active(), second);
        f.plain_frame(moved_to(LEFT));
        assert_eq!(f.active(), first);
    }

    #[test]
    fn the_tab_bar_and_an_open_overlay_hold_hover_back_from_a_moving_pointer() {
        let (mut f, _first) = Fixture::new();
        let second = f.split_active();
        f.plain_frame(moved_to(RIGHT));
        for (hold, tab_bar, expected) in [
            (
                TerminalHold::Free,
                TabBarPointer::Owned,
                HoverFocus::TabBarHasPointer,
            ),
            (
                TerminalHold::Held,
                TabBarPointer::Free,
                HoverFocus::OverlayOpen,
            ),
            (
                TerminalHold::Held,
                TabBarPointer::Owned,
                HoverFocus::OverlayOpen,
            ),
        ] {
            for events in [moved_to(LEFT), Vec::new()] {
                assert_eq!(f.frame(events, hold, tab_bar, Click::Absent), expected);
                assert_eq!(f.active(), second);
            }
        }
    }
}
