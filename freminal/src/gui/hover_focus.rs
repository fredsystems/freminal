// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Whether focus may follow the mouse on a frame: one answer for all panes,
//! and what has to be recorded at a frame's end to give it. Also what a pane's
//! title bar adds to taking the focus: the pointer on it, and a press on it.

use super::chrome_damage::ChromeTabSnapshot;
use super::panes::{HoverFocus, PaneId, TabBarPointer};
use super::tabs::TabId;
use super::window::PerWindowState;
use super::window_overlay::{PointerReach, TerminalHold, pointer_reach, primary_press_position};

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

/// Whether the pointer at `pos` is on a pane: on its `content`, or on its
/// title bar at `bar`.
pub(super) fn pointer_over_pane(
    pos: Option<egui::Pos2>,
    content: egui::Rect,
    bar: Option<egui::Rect>,
) -> bool {
    pos.is_some_and(|pos| content.contains(pos) || bar.is_some_and(|bar| bar.contains(pos)))
}

/// Whether this frame's primary press was on a pane's title bar and is meant
/// for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TitleBarPress {
    /// The bar was pressed.
    Pressed,
    /// It was not, or something else takes the press.
    Absent,
}

/// Whether one of the divider sensors at `dividers` would be given a press at
/// `at`: egui gives a widget the pointer within its interaction radius of it,
/// and a sensor's reach lies over the edges of the bars beside it.
///
/// egui itself judges by where the pointer is as the frame ends, so its answer
/// is not the one for a press made somewhere else earlier in the frame.
fn divider_has(ctx: &egui::Context, dividers: &[egui::Rect], at: egui::Pos2) -> bool {
    let reach = ctx.global_style().interaction.interact_radius;
    dividers
        .iter()
        .any(|sensor| sensor.distance_sq_to_pos(at) <= reach * reach)
}

/// Whether this frame presses the title bar of `pane` at `bar`.
///
/// The press counts where it was made, not where the pointer is by now. It
/// does not count while an overlay holds the terminals back, when a divider
/// between panes has the position (see [`divider_has`]), or when a dialog or
/// another pane's search bar or list covers it. `dividers` are this frame's
/// divider sensors. A border drag is the caller's to hold back.
pub(super) fn title_bar_press(
    ctx: &egui::Context,
    bar: Option<egui::Rect>,
    pane: PaneId,
    terminals: TerminalHold,
    dividers: &[egui::Rect],
) -> TitleBarPress {
    let counts = bar.is_some_and(|bar| {
        terminals == TerminalHold::Free
            && primary_press_position(ctx).is_some_and(|at| {
                bar.contains(at)
                    && !divider_has(ctx, dividers, at)
                    && pointer_reach(ctx, Some(at), pane) == PointerReach::Reaches
            })
    });
    if counts {
        TitleBarPress::Pressed
    } else {
        TitleBarPress::Absent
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
mod title_bar_tests {
    //! What a title bar adds to taking the focus, over frames of a real
    //! `egui::Context`.

    use super::{TitleBarPress, pointer_over_pane, title_bar_press};
    use crate::gui::panes::{HoverFocus, PaneId, PaneIdGenerator, should_focus_inactive_pane};
    use crate::gui::window_overlay::{PaneSurface, TerminalHold};

    /// A bar across the top of a pane, and the content below it.
    const BAR: egui::Rect = egui::Rect {
        min: egui::pos2(100.0, 40.0),
        max: egui::pos2(300.0, 60.0),
    };
    const CONTENT: egui::Rect = egui::Rect {
        min: egui::pos2(100.0, 60.0),
        max: egui::pos2(300.0, 200.0),
    };
    const ON_BAR: egui::Pos2 = egui::pos2(150.0, 50.0);
    const ON_CONTENT: egui::Pos2 = egui::pos2(150.0, 100.0);
    const ELSEWHERE: egui::Pos2 = egui::pos2(500.0, 400.0);

    fn ids() -> (PaneId, PaneId) {
        let mut ids = PaneIdGenerator::new(0);
        (ids.next_id(), ids.next_id())
    }

    fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn press(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(pos),
            button(pos, egui::PointerButton::Primary, true),
        ]
    }

    /// What the frame after `events` decides about the bar, with `cover`
    /// drawn over the bar in an area of that id.
    fn decide(
        events: Vec<egui::Event>,
        bar: Option<egui::Rect>,
        pane: PaneId,
        terminals: TerminalHold,
        dividers: &[egui::Rect],
        cover: Option<egui::Id>,
    ) -> TitleBarPress {
        let ctx = egui::Context::default();
        let mut decided = TitleBarPress::Absent;
        // The first two frames put the cover's layer in place.
        for events in [Vec::new(), Vec::new(), events] {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events,
                ..egui::RawInput::default()
            };
            ctx.run_ui(raw, |ui| {
                if let Some(id) = cover {
                    egui::Area::new(id)
                        .order(egui::Order::Foreground)
                        .fixed_pos(BAR.min)
                        .show(ui.ctx(), |ui| {
                            ui.allocate_exact_size(BAR.size(), egui::Sense::click());
                        });
                }
                decided = title_bar_press(ui.ctx(), bar, pane, terminals, dividers);
            })
            .drop_without_applying_deltas();
        }
        decided
    }

    fn free(events: Vec<egui::Event>) -> TitleBarPress {
        decide(events, Some(BAR), ids().0, TerminalHold::Free, &[], None)
    }

    #[test]
    fn a_primary_press_on_the_bar_counts() {
        assert_eq!(free(press(ON_BAR)), TitleBarPress::Pressed);
    }

    #[test]
    fn nothing_but_a_primary_press_on_the_bar_counts() {
        assert_eq!(free(Vec::new()), TitleBarPress::Absent);
        assert_eq!(free(press(ON_CONTENT)), TitleBarPress::Absent);
        assert_eq!(free(press(ELSEWHERE)), TitleBarPress::Absent);
        assert_eq!(
            free(vec![egui::Event::PointerMoved(ON_BAR)]),
            TitleBarPress::Absent
        );
        for other in [egui::PointerButton::Middle, egui::PointerButton::Secondary] {
            assert_eq!(
                free(vec![button(ON_BAR, other, true)]),
                TitleBarPress::Absent,
                "{other:?}"
            );
        }
        assert_eq!(
            free(vec![button(ON_BAR, egui::PointerButton::Primary, false)]),
            TitleBarPress::Absent,
            "a release"
        );
        assert_eq!(
            free(vec![
                egui::Event::PointerMoved(ON_BAR),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, 3.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                },
            ]),
            TitleBarPress::Absent,
            "the wheel"
        );
    }

    #[test]
    fn the_press_counts_where_it_was_made() {
        let mut left = press(ON_BAR);
        left.push(egui::Event::PointerMoved(ELSEWHERE));
        assert_eq!(free(left), TitleBarPress::Pressed);

        let mut arrived = press(ELSEWHERE);
        arrived.push(egui::Event::PointerMoved(ON_BAR));
        assert_eq!(free(arrived), TitleBarPress::Absent);
    }

    #[test]
    fn a_pane_without_a_bar_has_nothing_to_press() {
        let decided = decide(press(ON_BAR), None, ids().0, TerminalHold::Free, &[], None);
        assert_eq!(decided, TitleBarPress::Absent);
    }

    #[test]
    fn a_press_while_the_terminals_are_held_does_not_count() {
        for hold in [TerminalHold::Held, TerminalHold::HeldForThisFrame] {
            let decided = decide(press(ON_BAR), Some(BAR), ids().0, hold, &[], None);
            assert_eq!(decided, TitleBarPress::Absent, "{hold:?}");
        }
    }

    #[test]
    fn a_press_a_divider_has_does_not_count() {
        let decided = decide(
            press(ON_BAR),
            Some(BAR),
            ids().0,
            TerminalHold::Free,
            &[egui::Rect::from_center_size(ON_BAR, egui::vec2(6.0, 100.0))],
            None,
        );
        assert_eq!(decided, TitleBarPress::Absent);
    }

    #[test]
    fn a_press_on_something_over_the_bar_is_not_the_bars() {
        let (pane, neighbour) = ids();
        let covered = |id| {
            decide(
                press(ON_BAR),
                Some(BAR),
                pane,
                TerminalHold::Free,
                &[],
                Some(id),
            )
        };
        assert_eq!(covered(egui::Id::unique("a dialog")), TitleBarPress::Absent);
        for surface in PaneSurface::ALL {
            assert_eq!(covered(surface.area_id(neighbour)), TitleBarPress::Absent);
            // The pane's own surface does not take the pane's focus away.
            assert_eq!(covered(surface.area_id(pane)), TitleBarPress::Pressed);
        }
    }

    #[test]
    fn the_pointer_is_over_a_pane_on_its_content_or_its_bar() {
        let over = |pos, bar| pointer_over_pane(pos, CONTENT, bar);
        assert!(over(Some(ON_BAR), Some(BAR)));
        assert!(over(Some(ON_CONTENT), Some(BAR)));
        assert!(over(Some(ON_CONTENT), None));
        assert!(!over(Some(ON_BAR), None));
        assert!(!over(Some(ELSEWHERE), Some(BAR)));
        assert!(!over(None, Some(BAR)));
    }

    #[test]
    fn hovering_the_bar_focuses_unless_something_holds_hovering_back() {
        let focuses = |hover| {
            let over = pointer_over_pane(Some(ON_BAR), CONTENT, Some(BAR));
            should_focus_inactive_pane(false, true, over, hover)
        };
        assert!(focuses(HoverFocus::Follows));
        for held in [
            HoverFocus::OverlayOpen,
            HoverFocus::TabBarHasPointer,
            HoverFocus::PointerStill,
            HoverFocus::PanesChanged,
        ] {
            assert!(!focuses(held), "{held:?}");
        }
    }
}

#[cfg(test)]
mod title_bar_divider_tests {
    //! A title bar press beside a divider, against the divider's own drag
    //! sensor in a real `egui::Context`.

    use super::{TitleBarPress, title_bar_press};
    use crate::gui::panes::PaneIdGenerator;
    use crate::gui::window_overlay::TerminalHold;

    /// A bar that ends just short of a divider's centre, the content below it,
    /// and the divider's sensor, 3 points either side of x = 300.
    const BAR: egui::Rect = egui::Rect {
        min: egui::pos2(100.0, 40.0),
        max: egui::pos2(299.5, 60.0),
    };
    const CONTENT: egui::Rect = egui::Rect {
        min: egui::pos2(100.0, 60.0),
        max: egui::pos2(299.5, 400.0),
    };
    const SENSOR: egui::Rect = egui::Rect {
        min: egui::pos2(297.0, 0.0),
        max: egui::pos2(303.0, 400.0),
    };
    const ON_BAR: egui::Pos2 = egui::pos2(200.0, 50.0);
    const ON_DIVIDER: egui::Pos2 = egui::pos2(298.0, 50.0);

    /// What the last of `frames` decides about the bar, and whether egui gave
    /// the sensor at `sensor` the pointer's button.
    fn run(sensor: egui::Rect, frames: Vec<Vec<egui::Event>>) -> (TitleBarPress, bool) {
        let ctx = egui::Context::default();
        let pane = PaneIdGenerator::new(0).next_id();
        let mut decided = (TitleBarPress::Absent, false);
        for events in frames {
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events,
                ..egui::RawInput::default()
            };
            ctx.run_ui(raw, |ui| {
                let response = ui.interact(
                    sensor,
                    egui::Id::unique("sensor"),
                    egui::Sense::click_and_drag(),
                );
                ui.interact(
                    CONTENT,
                    egui::Id::unique("content"),
                    egui::Sense::click_and_drag(),
                );
                let press =
                    title_bar_press(ui.ctx(), Some(BAR), pane, TerminalHold::Free, &[sensor]);
                decided = (press, response.is_pointer_button_down_on());
            })
            .drop_without_applying_deltas();
        }
        decided
    }

    fn moved(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerMoved(pos)
    }

    fn pressed(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// The pointer rests at `from`, then `events` arrive in one frame.
    fn from_rest(from: egui::Pos2, events: Vec<egui::Event>) -> TitleBarPress {
        run(SENSOR, vec![vec![], vec![moved(from)], vec![], events]).0
    }

    #[test]
    fn a_press_on_the_bar_counts_though_the_pointer_then_reaches_a_divider() {
        let events = vec![pressed(ON_BAR), moved(egui::pos2(300.0, 50.0))];
        assert_eq!(from_rest(ON_BAR, events), TitleBarPress::Pressed);
    }

    #[test]
    fn a_press_on_a_divider_does_not_count_though_the_pointer_then_reaches_the_bar() {
        let events = vec![pressed(ON_DIVIDER), moved(ON_BAR)];
        assert_eq!(from_rest(ON_DIVIDER, events), TitleBarPress::Absent);
    }

    /// egui gives a sensor the presses within its interaction radius, 5
    /// points, of it: over the bar that is from x = 292.
    #[test]
    fn a_divider_has_a_press_as_far_from_its_sensor_as_egui_reaches() {
        for (x, expected) in [
            (291.9, TitleBarPress::Pressed),
            (292.0, TitleBarPress::Absent),
            (297.0, TitleBarPress::Absent),
            (299.0, TitleBarPress::Absent),
        ] {
            let at = egui::pos2(x, 50.0);
            let (press, sensor) = run(
                SENSOR,
                vec![vec![], vec![moved(at)], vec![], vec![pressed(at)]],
            );
            assert_eq!(press, expected, "at {x}");
            assert_eq!(sensor, expected == TitleBarPress::Absent, "egui at {x}");
        }
    }

    /// The reach is a distance, so it rounds the sensor's corners: a point 3.5
    /// across and 4 up from one is 5.3 away.
    #[test]
    fn the_reach_is_round_at_a_sensors_corner() {
        let sensor = egui::Rect::from_min_max(egui::pos2(297.0, 54.0), SENSOR.max);
        for (at, expected) in [
            (egui::pos2(293.5, 50.0), TitleBarPress::Pressed),
            (egui::pos2(294.5, 51.0), TitleBarPress::Absent),
        ] {
            let (press, on_sensor) = run(
                sensor,
                vec![vec![], vec![moved(at)], vec![], vec![pressed(at)]],
            );
            assert_eq!(press, expected, "at {at:?}");
            assert_eq!(
                on_sensor,
                expected == TitleBarPress::Absent,
                "egui at {at:?}"
            );
        }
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
        let outcome =
            close_dead_panes_and_record_visibility(&mut f.win, &mut RestoredSession::new());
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
        let outcome =
            close_dead_panes_and_record_visibility(&mut f.win, &mut RestoredSession::new());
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
