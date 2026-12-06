// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A narrow, hidden seam that exists only so benchmarks can time two
//! per-window decisions `update()` and the pointer path run: staging the
//! chrome-damage snapshot on a frame that changed nothing, and the
//! pointer-motion repaint gate for one `CursorMoved`.
//!
//! Both read a real `PerWindowState` and call private functions of
//! `app_impl`, so the seam is a child of `app_impl`. [`WindowFixture`] builds
//! that window once, from plain numbers, without a PTY, a GL context or an
//! event loop; the timed methods then call the real functions and nothing
//! else.
//!
//! # What each timed method covers
//!
//! * [`WindowFixture::stage_chrome_frame`] is the chrome part of one drawn
//!   frame: take the window's spare snapshot, refill its tab-bar sample and
//!   layout sample, `stage_chrome_snapshot` (pane ids, popups, bell flash,
//!   recording dot, diff against the previous snapshot), commit the snapshot
//!   and recycle the retired one, and publish the staged signals. It does not
//!   draw the tab bar, the panes or the menu bar, and it does not decide
//!   `FrameDamage`.
//! * [`WindowFixture::pointer_needs_repaint`] is the whole decision for one
//!   motion as `App::pointer_motion_needs_repaint` composes it: the chrome
//!   hit test, the overlay and animation terms, the selecting-pane scan, one
//!   layout and two `resolve_pane_under_pointer` calls (previous and current
//!   position, with the published per-pane geometry and `PaneHoverTargets`),
//!   every positional force term including `hover_target_force`, and
//!   `pointer_motion_needs_repaint_decision`. That method is a trait method on
//!   `FreminalGui` and needs a `WindowId`, which only a running event loop (or
//!   a test) can make, so the composition is repeated here call for call
//!   rather than called; a test pins the two to the same answer. Whenever
//!   `pointer_motion_needs_repaint` changes, this composition must change with
//!   it, and that test must keep passing. The toast
//!   stack is assumed empty and no resize overlay is showing.
//!
//! # Why the window is built here and not by the test fixtures
//!
//! The existing window fixtures are `cfg(test)`. This module builds the
//! minimal real state the functions read (one `PerWindowState` holding real
//! tabs, panes and published frame state) with the same pane fields the test
//! fixture fills, because a benchmark is compiled against the library without
//! `cfg(test)`.
//!
//! # Inputs a version without the newer decisions ignores
//!
//! A mirror of this seam built on a version that predates a feature accepts
//! the same plain inputs and ignores the ones it has no use for:
//!
//! * [`WindowFixture::publish_fold_placeholders`] feeds `PaneHoverTargets`,
//!   which a version without the hover term has no concept of.
//! * The chrome snapshot's layout, popup, bell and recording-dot samples, and
//!   the snapshot buffer recycling, are all part of the same real call, so a
//!   version without them simply runs the older staging step with the same
//!   tab, pane and window numbers.
//!
//! Not part of the supported API: the module is `#[doc(hidden)]` and its
//! contents may change whenever a benchmark needs them to.

use std::sync::{Arc, Mutex, OnceLock, atomic::AtomicBool};

use arc_swap::ArcSwap;
use freminal_common::buffer_states::pointer_shape::PointerShape;
use freminal_common::config::Config;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

use super::{ChromeSignalInputs, classify_selecting_panes, resolve_pointer_observations};
use crate::gui::chrome_damage::{self, ChromeSignals};
use crate::gui::frame_damage::PaneDamageInput;
use crate::gui::geometry_interop;
use crate::gui::panes::{Pane, PaneId, PaneIdGenerator, SplitDirection};
use crate::gui::pointer_motion::{
    self, PaneHoverTargets, PointerMotionInputs, animation_in_flight_composed,
    pointer_motion_needs_repaint_decision,
};
use crate::gui::published_frame_state::PanePointerReportInputs;
use crate::gui::renderer::{PaneFrameDamage, WindowPostRenderer};
use crate::gui::tabs::{Tab, TabId};
use crate::gui::terminal::{FreminalTerminalWidget, PaneRenderCache, new_render_state};
use crate::gui::title_stack::TitleStack;
use crate::gui::view_state::ViewState;
use crate::gui::window::PerWindowState;
use crate::gui::{FreminalGui, pty::WindowCommandBudget};

/// Height of the tab bar strip at the top of the window, in logical points.
/// The central area, where the panes live, is everything below it.
const TAB_BAR_HEIGHT: f32 = 30.0;

/// One character cell's logical size in the published pane geometry.
const CELL_WIDTH: f32 = 8.0;
/// One character cell's logical height in the published pane geometry.
const CELL_HEIGHT: f32 = 16.0;

/// The plain shape of the window to build.
#[derive(Debug, Clone, Copy)]
pub struct WindowShape {
    /// Number of tabs. The first is active.
    pub tabs: usize,
    /// Number of panes in the active tab, split side by side. Every other tab
    /// has one pane.
    pub panes_in_active_tab: usize,
    /// Window width in logical points.
    pub width: f32,
    /// Window height in logical points, tab bar included.
    pub height: f32,
}

/// A rectangle in logical points, window origin, top-left origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlainRect {
    /// Left edge.
    pub x: f32,
    /// Top edge.
    pub y: f32,
    /// Width.
    pub width: f32,
    /// Height.
    pub height: f32,
}

impl PlainRect {
    /// The same rectangle as an egui rect.
    fn to_egui(self) -> egui::Rect {
        egui::Rect::from_min_size(
            egui::pos2(self.x, self.y),
            egui::vec2(self.width, self.height),
        )
    }

    /// An egui rect as a plain one.
    fn from_egui(rect: egui::Rect) -> Self {
        Self {
            x: rect.min.x,
            y: rect.min.y,
            width: rect.width(),
            height: rect.height(),
        }
    }
}

/// A pointer position in logical points, window origin, top-left origin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerPx {
    /// Horizontal position.
    pub x: f32,
    /// Vertical position.
    pub y: f32,
}

impl PointerPx {
    /// The position as an egui point.
    const fn to_egui(self) -> egui::Pos2 {
        egui::pos2(self.x, self.y)
    }
}

/// What a staged chrome frame reported.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChromeVerdict {
    /// No chrome signal fired.
    Quiet,
    /// At least one chrome signal fired.
    Fired,
}

/// One real window, built once and driven repeatedly.
pub struct WindowFixture {
    /// The real per-window state both decisions read.
    win: PerWindowState,
    /// The configuration the decisions read (tab-title policy, command
    /// blocks, focus-follows-mouse), all at their defaults.
    config: Config,
    /// The central area the panes are laid out in.
    central_rect: egui::Rect,
    /// Where each pane of the active tab sits this frame.
    pane_layout: Vec<(PaneId, egui::Rect)>,
    /// One idle pane-damage entry per pane of the active tab.
    per_pane_damage: Vec<PaneDamageInput>,
}

impl WindowFixture {
    /// Build a window of `shape`, publish the geometry a drawn frame
    /// publishes, and run two chrome frames so the staged snapshot and its
    /// recycled spare are both settled.
    ///
    /// `None` if the bundled font cannot be loaded, which no benchmark can
    /// recover from.
    #[must_use]
    pub fn new(shape: WindowShape) -> Option<Self> {
        let config = Config::default();
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let widget = FreminalTerminalWidget::new(&egui::Context::default(), &config).ok()?;

        let mut ids = PaneIdGenerator::new(0);
        let first_pane = ids.next_id();
        let mut win = FreminalGui::new_per_window_state(
            Tab::new(TabId::first(), make_pane(first_pane)),
            widget,
            false,
            Arc::clone(&window_post),
            Arc::new(OnceLock::new()),
        );

        // Adding a tab makes it the active one, so the others go in first and
        // the window is switched back to the first tab before it is split.
        for offset in 1..shape.tabs {
            let id = TabId::offset(u64::try_from(offset).ok()?);
            win.tabs.add_tab(Tab::new(id, make_pane(ids.next_id())));
        }
        win.tabs.switch_to(0).ok()?;
        let mut last_pane = first_pane;
        for _ in 1..shape.panes_in_active_tab {
            let new_pane = ids.next_id();
            win.tabs
                .active_tab_mut()
                .pane_tree
                .split_with_id(last_pane, SplitDirection::Horizontal, make_pane(new_pane))
                .ok()?;
            last_pane = new_pane;
        }

        let width = shape.width;
        let tab_bar =
            egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(width, TAB_BAR_HEIGHT));
        let central_rect = egui::Rect::from_min_max(
            egui::pos2(0.0, TAB_BAR_HEIGHT),
            egui::pos2(width, shape.height),
        );
        let pane_layout: Vec<(PaneId, egui::Rect)> = win
            .tabs
            .active_tab()
            .pane_tree
            .layout(geometry_interop::rect_from_egui(central_rect))
            .ok()?
            .into_iter()
            .map(|(id, rect)| (id, geometry_interop::rect_to_egui(rect)))
            .collect();

        win.published.publish_chrome_head_rects(vec![tab_bar]);
        win.published.publish_cached_central_rect(central_rect);
        for (id, rect) in &pane_layout {
            win.published.publish_pane_pointer_report_inputs(
                *id,
                PanePointerReportInputs {
                    terminal_rect: *rect,
                    cell_size: egui::vec2(CELL_WIDTH, CELL_HEIGHT),
                    pixels_per_point: 1.0,
                    modal_or_drag: false,
                    context_menu: false,
                    search_overlay: false,
                    command_history: false,
                    scrollbar_drag: false,
                    scrollbar_hit_rect: None,
                },
            );
            win.published
                .publish_pane_hover_targets(*id, &PaneHoverTargets::default());
        }

        let per_pane_damage = pane_layout
            .iter()
            .map(|_| PaneDamageInput {
                bell_active: false,
                cursor_damage: PaneFrameDamage::Unchanged,
                search_overlay_rects: Vec::new(),
            })
            .collect();

        let mut fixture = Self {
            win,
            config,
            central_rect,
            pane_layout,
            per_pane_damage,
        };
        fixture.stage_signals();
        fixture.stage_signals();
        Some(fixture)
    }

    /// Where each pane of the active tab sits, in layout order.
    #[must_use]
    pub fn pane_rects(&self) -> Vec<PlainRect> {
        self.pane_layout
            .iter()
            .map(|(_, rect)| PlainRect::from_egui(*rect))
            .collect()
    }

    /// Publish the first pane's collapsed fold placeholder rows as hover
    /// targets, replacing any earlier ones.
    pub fn publish_fold_placeholders(&mut self, rects: &[PlainRect]) {
        let Some(&(pane, _)) = self.pane_layout.first() else {
            return;
        };
        let mut targets = PaneHoverTargets::default();
        targets.refresh(
            None,
            rects
                .iter()
                .map(|rect| geometry_interop::rect_from_egui(rect.to_egui())),
            PointerShape::default(),
        );
        self.win
            .published
            .publish_pane_hover_targets(pane, &targets);
    }

    /// Run the chrome part of one drawn frame and report whether any chrome
    /// signal fired. [`ChromeVerdict::Quiet`] for a frame that changed nothing.
    pub fn stage_chrome_frame(&mut self) -> ChromeVerdict {
        if self.stage_signals() == ChromeSignals::default() {
            ChromeVerdict::Quiet
        } else {
            ChromeVerdict::Fired
        }
    }

    /// The staging step of [`Self::stage_chrome_frame`], returning the signals.
    fn stage_signals(&mut self) -> ChromeSignals {
        let win = &mut self.win;
        let mut snapshot = win.take_chrome_snapshot_buffers();
        snapshot.tab_bar.refill(
            &win.tabs,
            self.config.tab_title.policy,
            &self.config.tab_title.separator,
        );
        snapshot.layout.refill(
            win.published.chrome_head_rects(),
            self.central_rect,
            &self.pane_layout,
        );
        let (snapshot, signals) = super::stage_chrome_snapshot(
            win,
            snapshot,
            &self.pane_layout,
            None,
            &self.per_pane_damage,
            &quiet_inputs(),
        );
        win.commit_chrome_snapshot(snapshot);
        win.published.publish_pending_chrome_signals(signals);
        signals
    }

    /// Whether a pointer motion from `previous` (`None` for the first motion
    /// since the pointer entered the window) to `current` needs a repaint.
    #[must_use]
    pub fn pointer_needs_repaint(&self, previous: Option<PointerPx>, current: PointerPx) -> bool {
        let win = &self.win;
        let positions = freminal_windowing::PointerMotionPositions {
            previous: previous.map(PointerPx::to_egui),
            current: current.to_egui(),
        };

        let chrome_interactive = chrome_damage::point_in_chrome_rects(
            positions.current,
            win.published.chrome_head_rects(),
            win.published.chrome_border_rects(),
            win.published.chrome_toast_rects(),
        );
        let animation_in_flight = animation_in_flight_composed(false, false);
        let overlay_open = win.published.pending_chrome_signals().any_overlay_open
            || win
                .published
                .pending_chrome_signals()
                .foreground_overlay_open
            || animation_in_flight;

        let active_tab = win.tabs.active_tab();
        let selecting_panes = classify_selecting_panes(active_tab);
        let pointer_pane_unresolved = win.published.cached_central_rect().is_none();
        let observations =
            resolve_pointer_observations(win, active_tab, &self.config.command_blocks, positions);
        let first_motion = positions.previous.is_none();

        let url_forced =
            pointer_motion::url_positional_force(observations.previous, observations.current);
        let gutter_forced =
            pointer_motion::gutter_positional_force(observations.previous, observations.current);
        let scrollbar_boundary_forced =
            pointer_motion::scrollbar_boundary_force(observations.previous, observations.current);
        let selection_forced = pointer_motion::selection_positional_force(
            observations.previous,
            observations.current,
            selecting_panes,
        );
        let hover_target_forced =
            pointer_motion::hover_target_force(observations.previous, observations.current);
        let unknown_geometry =
            pointer_motion::unknown_geometry_force(observations.previous, observations.current);
        let scrollbar_drag_forced = win.published.any_pane_scrollbar_dragging();
        let focus_change_pending = self.config.tabs.focus_follows_mouse
            && observations
                .current
                .pane
                .is_some_and(|id| id != active_tab.active_pane);

        pointer_motion_needs_repaint_decision(PointerMotionInputs {
            first_motion,
            focus_change_pending,
            chrome_interactive,
            overlay_open,
            pointer_pane_unresolved,
            unknown_geometry,
            url_forced,
            gutter_forced,
            hover_target_forced,
            scrollbar_boundary_forced,
            scrollbar_drag_forced,
            selection_forced,
        })
    }
}

/// The per-frame signals of a frame with nothing open and nothing changed
/// outside the snapshot itself.
const fn quiet_inputs() -> ChromeSignalInputs {
    ChromeSignalInputs {
        ui_overlay_open: false,
        chrome_style_changed: false,
        active_pane_changed: false,
        shader_recomposites: false,
        toast_active: false,
        chrome_size_changed: false,
        ppp_changed: false,
        chrome_focus_changed: false,
        chrome_warming_up: false,
        foreground_overlay_open: false,
        menu_dropdown: chrome_damage::MenuDropdown::Closed,
        pane_popups: Vec::new(),
        recording_dot: chrome_damage::RecordingDot::Hidden,
    }
}

/// A pane with no PTY behind it: its channel ends are dropped, its snapshot is
/// the empty one, and nothing in it is selecting or showing a popup.
fn make_pane(id: PaneId) -> Pane {
    let (input_tx, _input_rx) = crossbeam_channel::unbounded();
    let (_window_cmd_tx, window_cmd_rx) = crossbeam_channel::unbounded();
    let (_clipboard_tx, clipboard_rx) = crossbeam_channel::bounded(1);
    let (_search_buffer_tx, search_buffer_rx) = crossbeam_channel::bounded(1);
    let (_pty_dead_tx, pty_dead_rx) = crossbeam_channel::bounded(1);
    let (_command_event_tx, command_event_rx) = crossbeam_channel::unbounded();

    Pane {
        id,
        arc_swap: Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
        reply_tx: Arc::new(input_tx.clone()),
        input_tx,
        window_cmd_rx,
        clipboard_rx,
        search_buffer_rx,
        pty_dead_rx,
        command_event_rx,
        recent_commands: std::collections::VecDeque::new(),
        history_seed: crate::gui::shell_history::new_seeded_history(),
        shell_program: None,
        shell_histfile_last_seen: None,
        command_texts: std::collections::HashMap::new(),
        title: format!("pane-{id}"),
        bell_active: false,
        title_stack: TitleStack::new(),
        view_state: ViewState::new(),
        echo_off: Arc::new(AtomicBool::new(false)),
        window_cmd_budget: WindowCommandBudget::default(),
        child_pid: None,
        render_state: new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new()))),
        render_cache: PaneRenderCache::new(),
    }
}

#[cfg(test)]
mod tests {
    //! Each timed method must return exactly what the real code returns for
    //! the same state, so the seam cannot drift from production.
    use super::*;
    use crate::gui::chrome_damage::{ChromeLayoutSample, TabBarSample};
    use crate::gui::test_support::gui_with_windows;
    use freminal_windowing::{App, PointerMotionPositions, WindowId};

    const SHAPE: WindowShape = WindowShape {
        tabs: 4,
        panes_in_active_tab: 3,
        width: 1200.0,
        height: 800.0,
    };

    fn fixture() -> WindowFixture {
        WindowFixture::new(SHAPE).expect("the bundled font loads")
    }

    /// Two positions in the first pane's content, in the same cell.
    fn same_cell(fixture: &WindowFixture) -> (PointerPx, PointerPx) {
        let pane = fixture.pane_rects()[0];
        (
            PointerPx {
                x: pane.x + 100.0,
                y: pane.y + 100.0,
            },
            PointerPx {
                x: pane.x + 103.0,
                y: pane.y + 103.0,
            },
        )
    }

    /// The rect of a fold placeholder row in the first pane, and positions
    /// just above and inside it.
    fn placeholder_crossing(fixture: &WindowFixture) -> (PlainRect, PointerPx, PointerPx) {
        let pane = fixture.pane_rects()[0];
        let rect = PlainRect {
            x: pane.x,
            y: pane.y + 160.0,
            width: pane.width,
            height: CELL_HEIGHT,
        };
        (
            rect,
            PointerPx {
                x: pane.x + 40.0,
                y: pane.y + 140.0,
            },
            PointerPx {
                x: pane.x + 40.0,
                y: pane.y + 168.0,
            },
        )
    }

    /// The real gate, called through the `App` trait on a `FreminalGui` that
    /// holds `fixture`'s window.
    fn real_gate(fixture: WindowFixture, previous: Option<PointerPx>, current: PointerPx) -> bool {
        let (mut gui, _panes) = gui_with_windows(&fixture.config, &[]);
        let id = WindowId::for_test(1);
        gui.windows.insert(id, fixture.win);
        gui.pointer_motion_needs_repaint(
            id,
            PointerMotionPositions {
                previous: previous.map(PointerPx::to_egui),
                current: current.to_egui(),
            },
        )
    }

    /// The signals the direct call stages for the window's current state,
    /// from a freshly sampled tab bar and layout, with no recycled snapshot.
    fn direct_signals(fixture: &WindowFixture) -> ChromeSignals {
        let win = &fixture.win;
        let (_snapshot, signals) = super::super::stage_chrome_signals(
            win,
            TabBarSample::sample(
                &win.tabs,
                fixture.config.tab_title.policy,
                &fixture.config.tab_title.separator,
            ),
            ChromeLayoutSample::of(
                win.published.chrome_head_rects(),
                fixture.central_rect,
                &fixture.pane_layout,
            ),
            &fixture.pane_layout,
            None,
            &fixture.per_pane_damage,
            &quiet_inputs(),
        );
        signals
    }

    #[test]
    fn a_steady_chrome_frame_fires_nothing_and_matches_the_direct_call() {
        let mut fixture = fixture();
        let direct = direct_signals(&fixture);

        assert_eq!(fixture.stage_signals(), direct);
        assert_eq!(fixture.stage_chrome_frame(), ChromeVerdict::Quiet);
        assert_eq!(direct, ChromeSignals::default());
    }

    /// The staging reads the window's real state: a title change shows up in
    /// the signals, exactly as the direct call reports it.
    #[test]
    fn a_changed_tab_title_fires_the_same_signals_as_the_direct_call() {
        let mut fixture = fixture();
        let pane = fixture
            .win
            .tabs
            .iter_mut()
            .nth(1)
            .and_then(Tab::active_pane_mut)
            .expect("the second tab has an active pane");
        "renamed".clone_into(&mut pane.title);
        let direct = direct_signals(&fixture);

        assert_eq!(fixture.stage_signals(), direct);
        assert!(direct.tab_title_changed);
    }

    #[test]
    fn the_window_has_the_requested_tabs_and_panes() {
        let fixture = fixture();

        assert_eq!(fixture.win.tabs.tab_count(), 4);
        assert_eq!(fixture.win.tabs.active_index(), 0);
        assert_eq!(fixture.pane_rects().len(), 3);
        assert_eq!(fixture.per_pane_damage.len(), 3);
    }

    #[test]
    fn a_move_within_plain_content_matches_the_real_gate_and_is_suppressed() {
        let fixture = fixture();
        let (previous, current) = same_cell(&fixture);

        let via_seam = fixture.pointer_needs_repaint(Some(previous), current);

        assert!(!via_seam);
        assert_eq!(via_seam, real_gate(fixture, Some(previous), current));
    }

    #[test]
    fn a_move_into_a_fold_placeholder_matches_the_real_gate_and_repaints() {
        let mut fixture = fixture();
        let (rect, previous, current) = placeholder_crossing(&fixture);
        fixture.publish_fold_placeholders(&[rect]);

        let via_seam = fixture.pointer_needs_repaint(Some(previous), current);

        assert!(via_seam);
        assert_eq!(via_seam, real_gate(fixture, Some(previous), current));
    }

    /// The same crossing with no placeholder published is suppressed, which is
    /// what proves the placeholder, and not the cell change, forced the repaint.
    #[test]
    fn the_same_crossing_without_a_placeholder_is_suppressed() {
        let fixture = fixture();
        let (_rect, previous, current) = placeholder_crossing(&fixture);

        let via_seam = fixture.pointer_needs_repaint(Some(previous), current);

        assert!(!via_seam);
        assert_eq!(via_seam, real_gate(fixture, Some(previous), current));
    }

    #[test]
    fn the_first_motion_and_a_move_over_the_tab_bar_match_the_real_gate() {
        let fixture = fixture();
        let (previous, current) = same_cell(&fixture);
        let over_tab_bar = PointerPx { x: 20.0, y: 10.0 };

        assert!(fixture.pointer_needs_repaint(None, current));
        assert!(fixture.pointer_needs_repaint(Some(previous), over_tab_bar));
        assert!(real_gate(
            WindowFixture::new(SHAPE).expect("the bundled font loads"),
            None,
            current
        ));
        assert!(real_gate(fixture, Some(previous), over_tab_bar));
    }
}
