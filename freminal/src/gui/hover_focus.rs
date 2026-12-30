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

/// The part of the title bar at `bar` that takes a press: what the divider
/// sensors at `dividers` leave of it, `None` when they leave nothing.
///
/// The bar senses this part, and so wins it from egui's reach past a sensor,
/// which would otherwise give a divider well more of the bar than the sensor
/// covers. Its edges count: egui gives the edge a sensor and this part share to
/// the bar, which is registered later.
///
/// Dividers run along a bar's edges, so each takes a whole strip from one side.
pub(super) fn title_bar_press_area(bar: egui::Rect, dividers: &[egui::Rect]) -> Option<egui::Rect> {
    let area = dividers
        .iter()
        .fold(bar, |area, sensor| clear_of(area, *sensor));
    area.is_positive().then_some(area)
}

/// `area` pulled back from the side of it that `sensor` lies over.
fn clear_of(area: egui::Rect, sensor: egui::Rect) -> egui::Rect {
    let mut clear = area;
    if !area.intersect(sensor).is_positive() {
        return clear;
    }
    let spans = sensor.x_range().contains(area.min.x) && sensor.x_range().contains(area.max.x);
    if spans {
        // A divider above or below.
        if sensor.center().y < area.center().y {
            clear.min.y = sensor.max.y;
        } else {
            clear.max.y = sensor.min.y;
        }
    } else if sensor.center().x < area.center().x {
        clear.min.x = sensor.max.x;
    } else {
        clear.max.x = sensor.min.x;
    }
    clear
}

/// Whether this frame presses the title bar of `pane` at `bar`.
///
/// The press counts where it was made, not where the pointer is by now. It
/// does not count outside the part of the bar the divider sensors leave (see
/// [`title_bar_press_area`]), while an overlay holds the terminals back, or
/// when a dialog or another pane's search bar or list covers the position.
/// `dividers` are this frame's divider sensors. A border drag is the caller's
/// to hold back.
pub(super) fn title_bar_press(
    ctx: &egui::Context,
    bar: Option<egui::Rect>,
    pane: PaneId,
    terminals: TerminalHold,
    dividers: &[egui::Rect],
) -> TitleBarPress {
    let area = bar.and_then(|bar| title_bar_press_area(bar, dividers));
    let counts = area.is_some_and(|area| {
        terminals == TerminalHold::Free
            && primary_press_position(ctx).is_some_and(|at| {
                area.contains(at) && pointer_reach(ctx, Some(at), pane) == PointerReach::Reaches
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
    //! Who gets a press beside a divider: the divider's drag sensor, or the
    //! title bar beside it. Passes of a real `egui::Context`, registering what
    //! `update()` does in its order: the sensors, a pane's content, then its
    //! bar.

    use std::time::Duration;

    use egui::{Rect, pos2, vec2};
    use freminal_common::config::Config;
    use freminal_windowing::{App, PointerMotionPositions, WindowId};

    use super::{TitleBarPress, title_bar_press, title_bar_press_area};
    use crate::gui::app_impl::window_bench::detached_pane;
    use crate::gui::chrome_paint::pane_border::PaneBorderInk;
    use crate::gui::chrome_paint::pane_title_bar::{PaneStanding, title_bar};
    use crate::gui::panes::{PaneIdGenerator, SplitDirection};
    use crate::gui::published_frame_state::PanePointerReportInputs;
    use crate::gui::test_support::gui_with_windows;
    use crate::gui::window_overlay::TerminalHold;

    /// Who egui gave the pointer's button.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Took {
        Divider,
        Bar,
        Nobody,
        Both,
    }

    /// Whether a divider drag began.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Resize {
        Starts,
        Never,
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    struct Outcome {
        took: Took,
        press: TitleBarPress,
        resize: Resize,
        /// The pointer's shape while it rested there, before the button.
        cursor: egui::CursorIcon,
    }

    const TO_DIVIDER: Outcome = Outcome {
        took: Took::Divider,
        press: TitleBarPress::Absent,
        resize: Resize::Starts,
        cursor: egui::CursorIcon::ResizeVertical,
    };
    const TO_SIDE_DIVIDER: Outcome = Outcome {
        cursor: egui::CursorIcon::ResizeHorizontal,
        ..TO_DIVIDER
    };
    const TO_BAR: Outcome = Outcome {
        took: Took::Bar,
        press: TitleBarPress::Pressed,
        resize: Resize::Never,
        cursor: egui::CursorIcon::Default,
    };
    const TO_NOBODY: Outcome = Outcome {
        took: Took::Nobody,
        press: TitleBarPress::Absent,
        resize: Resize::Never,
        cursor: egui::CursorIcon::Default,
    };

    /// A pane, its title bar if it has one, and the divider sensors around it,
    /// each with the cursor it shows.
    #[derive(Clone)]
    struct Scene {
        pane: Rect,
        bar: Option<Rect>,
        dividers: Vec<(Rect, egui::CursorIcon)>,
        sense: BarSense,
    }

    /// What a scene's bar senses.
    #[derive(Debug, Clone, Copy)]
    enum BarSense {
        /// What the dividers leave of it, as `update()` draws it.
        PressArea,
        /// Nothing at all, the baseline a sensing bar is compared with.
        Nothing,
    }

    /// The sensor of a horizontal divider along y = `at`, 3 points either side.
    fn across(at: f32) -> (Rect, egui::CursorIcon) {
        (
            Rect::from_min_max(pos2(0.0, at - 3.0), pos2(400.0, at + 3.0)),
            egui::CursorIcon::ResizeVertical,
        )
    }

    /// The sensor of a vertical divider along x = `at`.
    fn upright(at: f32) -> (Rect, egui::CursorIcon) {
        (
            Rect::from_min_max(pos2(at - 3.0, 0.0), pos2(at + 3.0, 400.0)),
            egui::CursorIcon::ResizeHorizontal,
        )
    }

    /// A pane from `min` to `max` with a bar 16 points high.
    fn barred(min: egui::Pos2, max: egui::Pos2, dividers: Vec<(Rect, egui::CursorIcon)>) -> Scene {
        let pane = Rect::from_min_max(min, max);
        Scene {
            pane,
            bar: Some(Rect::from_min_max(min, pos2(max.x, min.y + 16.0))),
            dividers,
            sense: BarSense::PressArea,
        }
    }

    /// The pane below a horizontal divider at y = 200.
    fn lower() -> Scene {
        barred(pos2(0.0, 200.5), pos2(400.0, 400.0), vec![across(200.0)])
    }

    /// The panes right and left of a vertical divider at x = 200.
    fn right() -> Scene {
        barred(pos2(200.5, 40.0), pos2(400.0, 400.0), vec![upright(200.0)])
    }

    fn left() -> Scene {
        barred(pos2(0.0, 40.0), pos2(199.5, 400.0), vec![upright(200.0)])
    }

    fn bar_id() -> egui::Id {
        egui::Id::unique("bar")
    }

    struct Pass {
        press: TitleBarPress,
        divider_down: bool,
        bar_down: bool,
        drag_started: bool,
        output: egui::PlatformOutput,
        asks: Asks,
        /// Why egui ran this pass, for a failure to name.
        causes: Vec<String>,
        shapes: Vec<egui::epaint::ClippedShape>,
        pointer: PointerState,
    }

    /// What a pass asks for by way of a further frame.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Asks {
        /// The root viewport's repaint delay.
        after: Duration,
        requested: Requested,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Requested {
        Yes,
        No,
    }

    const NO_FRAME: Asks = Asks {
        after: Duration::MAX,
        requested: Requested::No,
    };

    /// What egui says about the pointer after a pass.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum PointerState {
        Free,
        /// `egui_is_using_pointer` and `egui_wants_pointer_input`.
        Used,
        /// Only `egui_wants_pointer_input`.
        Wanted,
        /// Only `egui_is_using_pointer`.
        UsedUnwanted,
    }

    /// One pass of `scene`, the terminal's focus widget included.
    fn pass(ctx: &egui::Context, scene: &Scene, events: Vec<egui::Event>) -> Pass {
        let pane_id = PaneIdGenerator::new(0).next_id();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800.0, 600.0))),
            events,
            ..egui::RawInput::default()
        };
        let mut press = TitleBarPress::Absent;
        let (mut divider_down, mut bar_down, mut drag_started) = (false, false, false);
        let mut causes = Vec::new();
        let mut output = ctx.run_ui(raw, |ui| {
            causes = ui
                .ctx()
                .repaint_causes()
                .iter()
                .map(ToString::to_string)
                .collect();
            for (index, (sensor, cursor)) in scene.dividers.iter().enumerate() {
                let response = ui.interact(
                    *sensor,
                    egui::Id::unique(("sensor", index)),
                    egui::Sense::click_and_drag(),
                );
                if response.hovered() || response.dragged() {
                    ui.ctx().set_cursor_icon(*cursor);
                }
                divider_down |= response.is_pointer_button_down_on();
                drag_started |= response.drag_started();
            }
            let top = scene.bar.map_or(scene.pane.min.y, |bar| bar.max.y);
            let content = Rect::from_min_max(pos2(scene.pane.min.x, top), scene.pane.max);
            ui.scope_builder(egui::UiBuilder::new().max_rect(content), |ui| {
                ui.interact(
                    content,
                    egui::Id::unique("terminal"),
                    egui::Sense::focusable_noninteractive(),
                );
                ui.allocate_exact_size(content.size(), egui::Sense::hover());
            });
            let sensors: Vec<Rect> = scene.dividers.iter().map(|(rect, _)| *rect).collect();
            press = title_bar_press(ui.ctx(), scene.bar, pane_id, TerminalHold::Free, &sensors);
            if let Some(bar) = scene.bar {
                let ink = PaneBorderInk {
                    focused: egui::Color32::WHITE,
                    unfocused: egui::Color32::BLACK,
                };
                title_bar(
                    ui,
                    bar_id(),
                    bar,
                    match scene.sense {
                        BarSense::PressArea => title_bar_press_area(bar, &sensors),
                        BarSense::Nothing => None,
                    },
                    "a title",
                    ink,
                    PaneStanding::Unfocused,
                );
                bar_down = ui
                    .ctx()
                    .read_response(bar_id())
                    .is_some_and(|response| response.is_pointer_button_down_on());
            }
        });
        let platform = std::mem::take(&mut output.platform_output);
        let shapes = std::mem::take(&mut output.shapes);
        let asks = Asks {
            after: output.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
            requested: if ctx.has_requested_repaint() {
                Requested::Yes
            } else {
                Requested::No
            },
        };
        let pointer = match (ctx.egui_is_using_pointer(), ctx.egui_wants_pointer_input()) {
            (false, false) => PointerState::Free,
            (true, true) => PointerState::Used,
            (false, true) => PointerState::Wanted,
            (true, false) => PointerState::UsedUnwanted,
        };
        output.drop_without_applying_deltas();
        Pass {
            press,
            divider_down,
            bar_down,
            drag_started,
            output: platform,
            asks,
            causes,
            shapes,
            pointer,
        }
    }

    fn moved(pos: egui::Pos2) -> egui::Event {
        egui::Event::PointerMoved(pos)
    }

    fn button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn pressed(pos: egui::Pos2) -> egui::Event {
        button(pos, egui::PointerButton::Primary, true)
    }

    /// The pointer rests at `from`; `events` arrive in one frame; then it goes
    /// through `path`, a frame each, its button still down.
    fn gesture(
        scene: &Scene,
        from: egui::Pos2,
        events: Vec<egui::Event>,
        path: &[egui::Pos2],
    ) -> Outcome {
        let ctx = egui::Context::default();
        pass(&ctx, scene, Vec::new());
        pass(&ctx, scene, vec![moved(from)]);
        let cursor = pass(&ctx, scene, Vec::new()).output.cursor_icon;
        let at_press = pass(&ctx, scene, events);
        let mut resize = Resize::Never;
        let mut drag_started = at_press.drag_started;
        for &to in path {
            drag_started |= pass(&ctx, scene, vec![moved(to)]).drag_started;
        }
        drag_started |= pass(&ctx, scene, Vec::new()).drag_started;
        if drag_started {
            resize = Resize::Starts;
        }
        let took = match (at_press.divider_down, at_press.bar_down) {
            (true, false) => Took::Divider,
            (false, true) => Took::Bar,
            (false, false) => Took::Nobody,
            (true, true) => Took::Both,
        };
        Outcome {
            took,
            press: at_press.press,
            resize,
            cursor,
        }
    }

    /// A press on a resting pointer at `at`, then a drag well away.
    fn press_at(scene: &Scene, at: egui::Pos2) -> Outcome {
        gesture(scene, at, vec![pressed(at)], &[at + vec2(30.0, 30.0)])
    }

    #[test]
    fn a_divider_has_only_its_sensor_of_the_bar_below_it() {
        for (off, expected) in [
            (0.5, TO_DIVIDER),
            (2.0, TO_DIVIDER),
            // The edge the sensor and the bar's part share is the bar's.
            (3.0, TO_BAR),
            (3.5, TO_BAR),
            (6.0, TO_BAR),
            (9.0, TO_BAR),
        ] {
            assert_eq!(
                press_at(&lower(), pos2(150.0, 200.0 + off)),
                expected,
                "{off}"
            );
        }
    }

    #[test]
    fn a_divider_has_only_its_sensor_of_the_bars_beside_it() {
        for (off, expected) in [
            (0.5, TO_SIDE_DIVIDER),
            (2.0, TO_SIDE_DIVIDER),
            (3.0, TO_BAR),
            (3.5, TO_BAR),
            (6.0, TO_BAR),
            (9.0, TO_BAR),
        ] {
            let on_right = press_at(&right(), pos2(200.0 + off, 48.0));
            assert_eq!(on_right, expected, "right, {off}");
            let on_left = press_at(&left(), pos2(200.0 - off, 48.0));
            assert_eq!(on_left, expected, "left, {off}");
        }
    }

    /// With no bar in the way a divider keeps egui's reach past its sensor.
    #[test]
    fn over_terminal_content_a_divider_reaches_as_it_did() {
        let below = Scene {
            bar: None,
            ..lower()
        };
        let beside = Scene {
            bar: None,
            ..right()
        };
        for (off, expected, expected_side) in [
            (0.5, TO_DIVIDER, TO_SIDE_DIVIDER),
            (2.0, TO_DIVIDER, TO_SIDE_DIVIDER),
            (3.0, TO_DIVIDER, TO_SIDE_DIVIDER),
            (3.5, TO_DIVIDER, TO_SIDE_DIVIDER),
            (6.0, TO_DIVIDER, TO_SIDE_DIVIDER),
            (9.0, TO_NOBODY, TO_NOBODY),
        ] {
            let got = press_at(&below, pos2(150.0, 200.0 + off));
            assert_eq!(got, expected, "below, {off}");
            let side = press_at(&beside, pos2(200.0 + off, 100.0));
            assert_eq!(side, expected_side, "beside, {off}");
        }
    }

    /// The sensing part of a bar has egui's reach too. Where that is at least
    /// as near as a sensor's, under the end of a bar beside a divider, the
    /// divider loses the position. Nothing acts on the bar's holding it: the
    /// terminal reads the press for itself.
    #[test]
    fn under_the_end_of_a_bar_the_nearer_of_the_two_has_a_press() {
        let bar_holds = Outcome {
            press: TitleBarPress::Absent,
            ..TO_BAR
        };
        // The bar ends at y = 56 and the sensor at x = 203.
        for (x, y, expected) in [
            (205.0, 57.0, bar_holds),
            (207.0, 60.0, bar_holds),
            (205.0, 59.0, TO_SIDE_DIVIDER),
            (207.0, 62.0, TO_SIDE_DIVIDER),
        ] {
            assert_eq!(press_at(&right(), pos2(x, y)), expected, "({x}, {y})");
        }
    }

    #[test]
    fn a_bar_between_dividers_keeps_what_their_sensors_leave() {
        let scene = barred(
            pos2(200.5, 200.5),
            pos2(259.5, 400.0),
            vec![across(200.0), upright(200.0), upright(260.0)],
        );
        for (x, y, expected) in [
            (202.0, 210.0, TO_SIDE_DIVIDER),
            (203.5, 210.0, TO_BAR),
            (256.5, 210.0, TO_BAR),
            (258.0, 210.0, TO_SIDE_DIVIDER),
            (230.0, 202.0, TO_DIVIDER),
            (230.0, 203.5, TO_BAR),
            (203.5, 203.5, TO_BAR),
            (256.5, 216.0, TO_BAR),
            // Where two sensors cross, the one registered later has it.
            (201.0, 201.0, TO_SIDE_DIVIDER),
        ] {
            assert_eq!(press_at(&scene, pos2(x, y)), expected, "({x}, {y})");
        }
    }

    #[test]
    fn a_bar_the_sensors_cover_takes_nothing_and_leaves_no_press_untaken() {
        let narrow = barred(
            pos2(200.5, 200.5),
            pos2(203.5, 400.0),
            vec![upright(200.0), upright(204.0)],
        );
        for x in [200.5, 202.0, 203.5] {
            assert_eq!(press_at(&narrow, pos2(x, 210.0)), TO_SIDE_DIVIDER, "{x}");
        }
        let mut short = lower();
        short.bar = Some(Rect::from_min_max(pos2(0.0, 200.5), pos2(400.0, 202.5)));
        for y in [200.5, 202.5] {
            assert_eq!(press_at(&short, pos2(150.0, y)), TO_DIVIDER, "{y}");
        }
    }

    #[test]
    fn what_the_sensors_leave_of_a_bar() {
        let bar = Rect::from_min_max(pos2(200.5, 200.5), pos2(259.5, 216.5));
        let left_of = |dividers: &[(Rect, egui::CursorIcon)]| {
            let sensors: Vec<Rect> = dividers.iter().map(|(rect, _)| *rect).collect();
            title_bar_press_area(bar, &sensors)
        };
        let rect = |x0, y0, x1, y1| Some(Rect::from_min_max(pos2(x0, y0), pos2(x1, y1)));

        assert_eq!(left_of(&[]), Some(bar));
        assert_eq!(left_of(&[across(200.0)]), rect(200.5, 203.0, 259.5, 216.5));
        assert_eq!(left_of(&[across(218.0)]), rect(200.5, 200.5, 259.5, 215.0));
        assert_eq!(left_of(&[upright(200.0)]), rect(203.0, 200.5, 259.5, 216.5));
        assert_eq!(left_of(&[upright(260.0)]), rect(200.5, 200.5, 257.0, 216.5));
        let all = [upright(200.0), across(200.0), upright(260.0)];
        assert_eq!(left_of(&all), rect(203.0, 203.0, 257.0, 216.5));
        // A sensor that only meets the bar's edge takes none of it.
        assert_eq!(left_of(&[across(197.5)]), Some(bar));
        assert_eq!(
            left_of(&[across(214.0), across(203.0)]),
            rect(200.5, 206.0, 259.5, 211.0)
        );
        let narrow = Rect::from_min_max(pos2(200.5, 200.5), pos2(203.5, 216.5));
        let sensors = [upright(200.0).0, upright(204.0).0];
        assert_eq!(title_bar_press_area(narrow, &sensors), None);
    }

    #[test]
    fn a_press_on_the_bar_starts_no_resize_when_the_pointer_later_reaches_the_divider() {
        let at = pos2(150.0, 210.0);
        let path = [pos2(150.0, 200.0), pos2(150.0, 150.0)];
        let got = gesture(&lower(), at, vec![pressed(at)], &path);
        assert_eq!(got, TO_BAR);
    }

    /// egui judges by where the pointer is as a frame ends, so a press that
    /// reaches the divider within its own frame is the divider's as well.
    #[test]
    fn a_press_on_the_bar_counts_though_the_pointer_then_reaches_a_divider() {
        let at = pos2(150.0, 210.0);
        let on_divider = pos2(150.0, 201.0);
        let events = vec![pressed(at), moved(on_divider)];
        let got = gesture(&lower(), at, events, &[pos2(150.0, 150.0)]);
        assert_eq!(got.press, TitleBarPress::Pressed);
        assert_eq!(got.resize, Resize::Starts);
    }

    #[test]
    fn a_press_on_a_divider_does_not_count_though_the_pointer_then_reaches_the_bar() {
        let at = pos2(150.0, 201.0);
        let on_bar = pos2(150.0, 210.0);
        let events = vec![pressed(at), moved(on_bar)];
        let got = gesture(&lower(), at, events, &[pos2(150.0, 260.0)]);
        assert_eq!(got.press, TitleBarPress::Absent);
    }

    #[test]
    fn the_other_buttons_and_the_wheel_do_nothing_on_a_bar() {
        let at = pos2(150.0, 210.0);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: vec2(0.0, 3.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Wheel,
            modifiers: egui::Modifiers::NONE,
        };
        for event in [
            button(at, egui::PointerButton::Secondary, true),
            button(at, egui::PointerButton::Middle, true),
            wheel,
        ] {
            let path = [pos2(150.0, 201.0), pos2(150.0, 150.0)];
            let got = gesture(&lower(), at, vec![event.clone()], &path);
            assert_eq!(got.press, TitleBarPress::Absent, "{event:?}");
            assert_eq!(got.resize, Resize::Never, "{event:?}");
            assert_eq!(got.cursor, egui::CursorIcon::Default, "{event:?}");
        }
    }

    #[test]
    fn a_bar_takes_no_keyboard_focus_by_click_or_tab() {
        let at = pos2(150.0, 210.0);
        let scene = lower();
        let ctx = egui::Context::default();
        for events in [
            Vec::new(),
            vec![moved(at)],
            vec![pressed(at)],
            vec![button(at, egui::PointerButton::Primary, false)],
            Vec::new(),
        ] {
            pass(&ctx, &scene, events);
            assert_eq!(ctx.memory(egui::Memory::focused), None);
        }
        for _ in 0..6 {
            let tab = egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            pass(&ctx, &scene, vec![tab]);
            pass(&ctx, &scene, Vec::new());
            assert_ne!(ctx.memory(egui::Memory::focused), Some(bar_id()));
        }
    }

    #[test]
    fn a_bar_is_named_to_screen_readers_once_and_is_no_focus_stop() {
        let mut covered = lower();
        covered.bar = Some(Rect::from_min_max(pos2(0.0, 200.5), pos2(400.0, 202.5)));
        for scene in [lower(), covered] {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            pass(&ctx, &scene, Vec::new());
            let update = pass(&ctx, &scene, Vec::new())
                .output
                .accesskit_update
                .expect("an accessibility tree");
            let named: Vec<_> = update
                .nodes
                .iter()
                .filter(|(_, node)| {
                    node.value() == Some("a title") || node.label() == Some("a title")
                })
                .collect();
            assert_eq!(named.len(), 1);
            let (_, node) = named[0];
            assert_eq!(node.role(), egui::accesskit::Role::Label);
            assert!(!node.supports_action(egui::accesskit::Action::Focus));
            // Nothing happens on activating it, so none is offered.
            assert!(!node.supports_action(egui::accesskit::Action::Click));
        }
    }

    /// Inside a bar below a divider, well clear of it, and on the content
    /// under that bar.
    const WITHIN: egui::Pos2 = pos2(150.0, 212.0);
    const ON_CONTENT: egui::Pos2 = pos2(150.0, 300.0);

    /// Passes until egui asks for no more, as a window left alone does.
    fn settle(ctx: &egui::Context, scene: &Scene) {
        let quiet = (0..30).any(|_| pass(ctx, scene, Vec::new()).asks == NO_FRAME);
        assert!(quiet, "egui never stopped asking for frames");
    }

    /// Every way the pointer visits a bar: each step is one frame's events.
    fn visit() -> Vec<(&'static str, Vec<egui::Event>)> {
        let quiet = |name, count| (0..count).map(move |_| (name, Vec::new()));
        let mut steps = vec![
            ("onto the bar", vec![moved(WITHIN)]),
            ("across", vec![moved(pos2(200.0, 212.0))]),
            ("across", vec![moved(pos2(300.0, 209.0))]),
            ("by the divider", vec![moved(pos2(300.0, 205.0))]),
            ("across", vec![moved(pos2(300.0, 214.0))]),
            ("back", vec![moved(WITHIN)]),
        ];
        steps.extend(quiet("resting", 6));
        steps.push(("to content", vec![moved(ON_CONTENT)]));
        steps.extend(quiet("on content", 3));
        steps.push(("onto the bar", vec![moved(WITHIN)]));
        steps.push(("onto the divider", vec![moved(pos2(150.0, 200.0))]));
        steps.push(("back", vec![moved(WITHIN)]));
        steps.extend(quiet("resting", 3));
        for which in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
            steps.push(("press", vec![button(WITHIN, which, true)]));
            // Past egui's longest click, at its own 60 passes a second.
            steps.extend(quiet("held", 60));
            steps.push(("small move", vec![moved(pos2(152.0, 212.0))]));
            steps.extend(quiet("held", 3));
            steps.push(("release", vec![button(pos2(152.0, 212.0), which, false)]));
            steps.extend(quiet("released", 6));
            steps.push(("back", vec![moved(WITHIN)]));
            steps.extend(quiet("resting", 3));
        }
        steps.push(("gone", vec![egui::Event::PointerGone]));
        steps.extend(quiet("gone", 6));
        steps
    }

    fn asked_over_a_visit(sense: BarSense) -> Vec<(&'static str, Asks, Vec<String>)> {
        let scene = Scene { sense, ..lower() };
        let ctx = egui::Context::default();
        pass(&ctx, &scene, vec![moved(ON_CONTENT)]);
        settle(&ctx, &scene);
        visit()
            .into_iter()
            .map(|(name, events)| {
                let pass = pass(&ctx, &scene, events);
                (name, pass.asks, pass.causes)
            })
            .collect()
    }

    #[test]
    fn a_sensing_bar_asks_for_the_frames_a_bar_that_senses_nothing_does() {
        let before = asked_over_a_visit(BarSense::Nothing);
        let after = asked_over_a_visit(BarSense::PressArea);
        let differing: Vec<String> = before
            .iter()
            .zip(&after)
            .enumerate()
            .filter(|(_, (before, after))| before.1 != after.1)
            .map(|(frame, (before, after))| {
                format!(
                    "frame {frame} ({}): {:?} {:?} became {:?} {:?}",
                    before.0, before.1, before.2, after.1, after.2
                )
            })
            .collect();
        assert_eq!(before.len(), after.len());
        assert!(differing.is_empty(), "{differing:#?}");
    }

    #[test]
    fn a_pointer_resting_or_held_still_on_a_bar_asks_for_no_frames() {
        let ctx = egui::Context::default();
        let scene = lower();
        pass(&ctx, &scene, vec![moved(ON_CONTENT)]);
        settle(&ctx, &scene);
        for events in [
            vec![moved(WITHIN)],
            vec![pressed(WITHIN)],
            vec![button(WITHIN, egui::PointerButton::Primary, false)],
            vec![button(WITHIN, egui::PointerButton::Secondary, true)],
        ] {
            pass(&ctx, &scene, events.clone());
            settle(&ctx, &scene);
            for frame in 0..60 {
                let asked = pass(&ctx, &scene, Vec::new()).asks;
                assert_eq!(asked, NO_FRAME, "{events:?}, frame {frame}");
            }
        }
    }

    #[test]
    fn a_bar_is_painted_the_same_wherever_the_pointer_is_and_whatever_it_does() {
        let ctx = egui::Context::default();
        let scene = lower();
        pass(&ctx, &scene, vec![moved(ON_CONTENT)]);
        settle(&ctx, &scene);
        let away = pass(&ctx, &scene, Vec::new()).shapes;
        assert!(!away.is_empty(), "setup: the bar is painted");
        for events in [
            vec![moved(WITHIN)],
            vec![pressed(WITHIN)],
            vec![moved(pos2(152.0, 212.0))],
            vec![button(WITHIN, egui::PointerButton::Primary, false)],
            vec![button(WITHIN, egui::PointerButton::Secondary, true)],
            vec![button(WITHIN, egui::PointerButton::Secondary, false)],
            vec![moved(ON_CONTENT)],
        ] {
            let at_once = pass(&ctx, &scene, events.clone()).shapes;
            let next = pass(&ctx, &scene, Vec::new()).shapes;
            assert_eq!(at_once, away, "{events:?}");
            assert_eq!(next, away, "{events:?}, the frame after");
        }
    }

    /// With the pointer resting, egui wants it here with or without a sensing
    /// bar: the harness has no central panel, so all of it counts as egui's.
    /// Holding a button on a sensing bar also makes egui report it as using
    /// the pointer.
    #[test]
    fn egui_has_the_pointer_only_while_a_button_is_held_on_a_sensing_bar() {
        for (sense, held) in [
            (BarSense::Nothing, PointerState::Free),
            (BarSense::PressArea, PointerState::Used),
        ] {
            let ctx = egui::Context::default();
            let scene = Scene { sense, ..lower() };
            pass(&ctx, &scene, vec![moved(ON_CONTENT)]);
            settle(&ctx, &scene);
            for (events, expected) in [
                (vec![moved(WITHIN)], PointerState::Wanted),
                (vec![pressed(WITHIN)], held),
                (Vec::new(), held),
                (
                    vec![button(WITHIN, egui::PointerButton::Primary, false)],
                    PointerState::Wanted,
                ),
                (
                    vec![button(WITHIN, egui::PointerButton::Secondary, true)],
                    held,
                ),
                (Vec::new(), held),
                (
                    vec![button(WITHIN, egui::PointerButton::Secondary, false)],
                    PointerState::Wanted,
                ),
            ] {
                pass(&ctx, &scene, events.clone());
                let got = pass(&ctx, &scene, Vec::new()).pointer;
                assert_eq!(got, expected, "{sense:?}, {events:?}");
            }
        }
    }

    /// Frames for pointer motion are asked for by the app from where the
    /// pointer is, not by egui from what a widget senses.
    #[test]
    fn motion_within_a_bar_needs_no_frame() {
        let (mut gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let window_id = WindowId::for_test(1);
        let upper = panes[0][0].0;
        let under = PaneIdGenerator::new(100).next_id();
        let win = gui.windows.get_mut(&window_id).expect("the window");
        win.tabs
            .active_tab_mut()
            .pane_tree
            .split_with_id(upper, SplitDirection::Vertical, detached_pane(under).0)
            .expect("the split succeeds");
        // As hovering it leaves it: focus follows the mouse by default, and a
        // pointer over another pane than the focused one needs its frame.
        win.tabs.active_tab_mut().active_pane = under;
        // What a frame of an 800 by 600 window with the two panes publishes:
        // the lower pane's bar runs from y = 300.5 to 316.5.
        let whole = Rect::from_min_max(egui::Pos2::ZERO, pos2(800.0, 600.0));
        win.published.publish_cached_central_rect(whole);
        // No menu or tab bar. Unpublished, everywhere counts as chrome.
        win.published.publish_chrome_head_rects(Vec::new());
        win.published
            .publish_chrome_border_rects(vec![across(300.0).0]);
        win.published.publish_chrome_hover_reach(5.0);
        for (pane, top, bottom) in [(upper, 16.0, 299.5), (under, 316.5, 600.0)] {
            win.published.publish_pane_pointer_report_inputs(
                pane,
                PanePointerReportInputs {
                    terminal_rect: Rect::from_min_max(pos2(0.0, top), pos2(800.0, bottom)),
                    cell_size: vec2(8.0, 16.0),
                    pixels_per_point: 1.0,
                    ..PanePointerReportInputs::default()
                },
            );
        }
        let needs_frame = |from, to| {
            gui.pointer_motion_needs_repaint(
                window_id,
                PointerMotionPositions {
                    previous: Some(from),
                    current: to,
                },
            )
        };

        let within = pos2(150.0, 312.0);
        for to in [pos2(151.0, 312.0), pos2(400.0, 310.0), pos2(700.0, 315.0)] {
            assert!(!needs_frame(within, to), "to {to:?}");
        }
        // The divider's sensor and its reach are chrome, which does need one.
        assert!(needs_frame(within, pos2(150.0, 305.0)));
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
