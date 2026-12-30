// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A narrow, hidden seam that exists only so a benchmark can run the real
//! tab bar, `FreminalGui::show_tab_bar`, one frame at a time.
//!
//! `show_tab_bar` is a private method of the private `FreminalGui` and takes
//! a `PerWindowState`, so a benchmark cannot reach it. [`TabBarFixture`]
//! builds the minimal real state it reads, from plain numbers and strings,
//! without a PTY, a GL context or an event loop, and drives the method
//! inside an egui pass.
//!
//! # What one frame covers
//!
//! [`TabBarFixture::frame`] is what a drawn frame costs the tab bar:
//!
//! * `ctx.run_ui` over a top panel named `tab_bar`, as `App::update` builds
//!   it, with the real `show_tab_bar` inside: the strip plan, its hidden
//!   sizing passes, every tab's layout, the overflow menu button, the "+"
//!   button, and the drag (when one is live).
//! * `ctx.tessellate` of the shapes that pass produced, as the window's frame
//!   path does after the pass.
//!
//! It does not dispatch the bar's action, publish chrome damage or paint
//! anything: the action is dropped. The menu bar and the panes are not drawn.
//! The panel is a top panel on a screen [`TabBarFixture::new`]'s `width` wide
//! and [`SCREEN_HEIGHT`] tall; the configuration is the default one.
//!
//! The fixture's inputs are plain: a tab count, a title for each tab, a
//! width, and egui events. [`pointer_moved`], [`pointer_pressed`] and
//! [`pointer_released`] build the three pointer events a drag needs.
//!
//! # What a mirror on an older version needs
//!
//! A mirror of this seam on a version whose tab bar differs (an older drag,
//! no overflow) compiles from the same text if these hold on that version:
//!
//! * `FreminalGui::show_tab_bar(&self, &mut PerWindowState, &mut egui::Ui, &ProgramStatusLook, ChromeSnapshotStart)`
//!   exists and is visible from `gui`. What it returns is dropped, so a
//!   `TabBarAction` and a `TabBarOutput` both work. A version whose tab bar
//!   draws from the live panes takes no sample, and needs [`sample_tab_bar`]
//!   and the last argument dropped.
//! * `PerWindowState::dragging_tab` exists and has an `is_some` (an
//!   `Option` of anything).
//! * The construction calls: `FreminalGui::with_startup_state`,
//!   `StartupState::default()`, `FreminalGui::new_per_window_state`,
//!   `TabManager::{add_tab, switch_to}`, `Tab::new`, `TabId::{first, offset}`
//!   and [`detached_pane`](super::window_bench::detached_pane) with a `title`
//!   field on `Pane`.
//!
//! The drag accessors, [`TabBarFixture::drag_slot_pitch`] and
//! [`TabBarFixture::drag_gap_slot`], need more of the drag than the frame
//! itself does. The `mid_drag` benchmark uses them: `drag_slot_pitch` sets the
//! distance between the two pointer positions its timed frames alternate
//! between, and both feed the setup's assertion that those positions put the
//! gap in different slots. They need:
//!
//! * `PerWindowState::dragging_tab` to be an `Option` of a drag that has a
//!   `slots` field with a `pitch` (the distance between neighbouring tab
//!   slots, in points).
//! * A way to ask that drag for the slot its gap is in from the pointer's
//!   last position and the strip's left edge: here `TabDrag::placement`, which
//!   is the one computation the strip draws with.
//!
//! A mirror on a version without those (an older drag that has no slots or
//! no gap computation) must provide equivalents for the accessors. Dropping
//! them instead means dropping the setup assertions and also replacing the
//! pitch in the benchmark's pointer trajectory with a fixed distance of at
//! least one tab width, so the timed frames still move the gap; with those two
//! changes the benchmark compiles from the rest of this text.
//!
//! Not part of the supported API: the module is `#[doc(hidden)]` and its
//! contents may change whenever a benchmark needs them to.

use std::sync::{Arc, Mutex, OnceLock};

use clap::Parser;
use freminal_common::args::Args;
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::config::Config;

use super::app_impl::TabBarVisibility;
use super::app_impl::window_bench::detached_pane;
use super::chrome_damage::{ChromeSnapshotStart, PasswordIndicator, TabBarSample};
use super::panes::PaneIdGenerator;
use super::program_status_watch::{ProgramStatusLook, refresh_program_status};
use super::renderer::WindowPostRenderer;
use super::tabs::{Tab, TabId};
use super::terminal::FreminalTerminalWidget;
use super::window::PerWindowState;
use super::{FreminalGui, StartupState};

/// Height of the egui screen the bar is drawn on, in logical points. The bar
/// is one row tall; the rest is the room a popup that hangs from it would
/// have.
pub const SCREEN_HEIGHT: f32 = 600.0;

/// A pointer move to `(x, y)`, in logical points from the top-left of the
/// screen.
#[must_use]
pub const fn pointer_moved(x: f32, y: f32) -> egui::Event {
    egui::Event::PointerMoved(egui::pos2(x, y))
}

/// A press of the primary button at `(x, y)`.
#[must_use]
pub const fn pointer_pressed(x: f32, y: f32) -> egui::Event {
    egui::Event::PointerButton {
        pos: egui::pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    }
}

/// A release of the primary button at `(x, y)`.
#[must_use]
pub const fn pointer_released(x: f32, y: f32) -> egui::Event {
    egui::Event::PointerButton {
        pos: egui::pos2(x, y),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Sample `win`'s chrome as a frame does before it draws the tab bar, which
/// draws the locks the sample holds.
pub(super) fn sample_tab_bar(
    gui: &FreminalGui,
    win: &mut PerWindowState,
    status_look: &ProgramStatusLook,
) -> ChromeSnapshotStart {
    let indicator = PasswordIndicator::from_config(gui.config.security.password_indicator);
    let menu_bar_lock = TabBarSample::lock_of(win.tabs.active_tab(), indicator);
    win.begin_chrome_snapshot(
        gui.config.tab_title.policy,
        &gui.config.tab_title.separator,
        indicator,
        status_look,
        TabBarVisibility::Shown,
        menu_bar_lock,
    )
}

/// One real window of tabs and the real tab bar drawn over it, built once and
/// driven frame by frame.
pub struct TabBarFixture {
    /// The app the tab bar is a method of, at its default configuration.
    gui: FreminalGui,
    /// The window whose tabs the bar draws.
    win: PerWindowState,
    /// The width of the screen, in logical points.
    width: f32,
    /// Where the vertical middle of the bar was in the last frame.
    bar_middle: f32,
    /// The proof the bar draws its badges from: the window's records were
    /// loaded once at construction, and the fixture's tabs never publish.
    status_look: ProgramStatusLook,
    /// Where the chrome sample the bar draws its locks from is, taken when the
    /// tabs were last set up. Sampling is the frame's cost, not the bar's, so
    /// it stays out of the timed frame.
    sampled: ChromeSnapshotStart,
}

impl TabBarFixture {
    /// Build a window of `tab_count` tabs, tab `n` titled `title(n)`, on a
    /// screen `width` logical points wide. The first tab is the active one.
    ///
    /// `None` if the bundled font cannot be loaded or a tab cannot be made,
    /// which no benchmark can recover from.
    #[must_use]
    pub fn new(tab_count: usize, title: impl Fn(usize) -> String, width: f32) -> Option<Self> {
        let config = Config::default();
        let window_post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let repaint_handle = Arc::new(OnceLock::new());
        // Empty injected startup state: the app reads no persisted state and
        // starts no font scan.
        let gui = FreminalGui::with_startup_state(
            config.clone(),
            Args::parse_from(["freminal"]),
            Arc::clone(&repaint_handle),
            freminal_common::config::ConfigFiles::default(),
            Arc::clone(&window_post),
            Arc::new(arc_swap::ArcSwapOption::empty()),
            StartupState::default(),
        );

        let ctx = egui::Context::default();
        let fallback_index = super::font_fallback_index::FallbackIndexHandle::empty();
        // Test builds skip the system-font scan, which nothing here depends
        // on; every other build (the benches) uses the production constructor.
        #[cfg(test)]
        let widget = FreminalTerminalWidget::new_for_tests(&ctx, &config, fallback_index).ok()?;
        #[cfg(not(test))]
        let widget = FreminalTerminalWidget::new(&ctx, &config, fallback_index).ok()?;

        let mut ids = PaneIdGenerator::new(0);
        let mut tabs = (0..tab_count.max(1)).map(|index| {
            let (mut pane, _input_rx) = detached_pane(ids.next_id());
            pane.title = title(index);
            let id = if index == 0 {
                TabId::first()
            } else {
                TabId::offset(u64::try_from(index).ok()?)
            };
            Some(Tab::new(id, pane))
        });
        let mut win = FreminalGui::new_per_window_state(
            tabs.next()??,
            widget,
            ColorScheme::Light,
            Arc::clone(&window_post),
            repaint_handle,
        );
        for tab in tabs {
            win.tabs.add_tab(tab?);
        }
        // Adding a tab makes it the active one.
        win.tabs.switch_to(0).ok()?;
        // The bar reads the records the frame's refresh loaded. A frame of the
        // real window does that before it draws the bar, so the refresh is the
        // program-status watch's cost and stays out of the timed frame.
        let status_look = refresh_program_status(&mut win.tabs);
        let sampled = sample_tab_bar(&gui, &mut win, &status_look);

        Some(Self {
            gui,
            win,
            width,
            bar_middle: 0.0,
            status_look,
            sampled,
        })
    }

    /// Put the tabs of each range of `runs` in a group of their own, through
    /// the window's real group operations, and collapse the group of the run
    /// `collapsed` names, if any. The ranges are tab indices and must not
    /// include tab 0, the active tab, which a collapse could not hide.
    ///
    /// `None` if a range is empty or names a tab the window does not have.
    #[must_use]
    pub fn with_groups(
        mut self,
        runs: &[std::ops::Range<usize>],
        collapsed: Option<usize>,
    ) -> Option<Self> {
        let mut collapse = None;
        for (position, run) in runs.iter().enumerate() {
            if run.is_empty() {
                return None;
            }
            let id = self.win.tabs.create_group_from_tab(run.start).ok()?;
            for index in run.start.checked_add(1)?..run.end {
                self.win.tabs.add_tab_to_group(index, id).ok()?;
            }
            if collapsed == Some(position) {
                collapse = Some(id);
            }
        }
        if let Some(id) = collapse {
            self.win.tabs.toggle_group_collapse(id).ok()?;
        }
        self.sampled = sample_tab_bar(&self.gui, &mut self.win, &self.status_look);
        Some(self)
    }

    /// Run one frame of the tab bar under `events`, and return how many
    /// primitives the frame tessellated to, so a timed call has a result to
    /// keep and the pass cannot be optimised away.
    ///
    /// The frame's textures delta is discarded and the bar's action is
    /// dropped, so nothing is dispatched: a click on "+" opens no tab.
    pub fn frame(&mut self, ctx: &egui::Context, events: Vec<egui::Event>) -> usize {
        let shapes = self.run_pass(ctx, events);
        ctx.tessellate(shapes, ctx.pixels_per_point()).len()
    }

    /// The egui pass of [`Self::frame`]: the shapes it painted.
    fn run_pass(
        &mut self,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> Vec<egui::epaint::ClippedShape> {
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(self.width, SCREEN_HEIGHT),
            )),
            events,
            ..Default::default()
        };
        let gui = &self.gui;
        let win = &mut self.win;
        let status_look = &self.status_look;
        let sampled = self.sampled;
        let mut bar_middle = self.bar_middle;
        let mut full = ctx.run_ui(raw_input, |root_ui| {
            let frame = gui
                .tab_geometry()
                .panel_frame(&root_ui.ctx().global_style());
            let bar = egui::Panel::top("tab_bar")
                .frame(frame)
                .show(root_ui, |ui| {
                    std::hint::black_box(gui.show_tab_bar(win, ui, status_look, sampled));
                });
            bar_middle = bar.response.rect.center().y;
        });
        self.bar_middle = bar_middle;
        // No painter consumes this pass, so the textures delta is cleared
        // here, as `chrome_cost_bench` does.
        full.textures_delta.clear();
        full.shapes
    }

    /// The vertical middle of the bar in the last frame, in logical points:
    /// a `y` at which a pointer is over the tabs. `0.0` before the first
    /// frame.
    #[must_use]
    pub const fn bar_middle(&self) -> f32 {
        self.bar_middle
    }

    /// Whether a tab is being dragged along the bar.
    #[must_use]
    pub const fn is_dragging(&self) -> bool {
        self.win.dragging_tab.is_some()
    }

    /// The distance between the left edges of neighbouring tab slots of the
    /// live drag, in logical points: a pointer that moves this far moves the
    /// floating tab's centre one slot. `None` when no tab is dragged.
    #[must_use]
    pub fn drag_slot_pitch(&self) -> Option<f32> {
        self.win.dragging_tab.as_ref().map(|drag| drag.slots.pitch)
    }

    /// The slot the live drag's insertion gap is in, as of the last frame's
    /// pointer position, counted from the first tab the strip shows. `None`
    /// when no tab is dragged.
    ///
    /// It is the placement the strip draws with, `TabDrag::placement`, at
    /// the left edge the drag froze at pickup, which is where the strip sits
    /// in the bar's layout.
    #[must_use]
    pub fn drag_gap_slot(&self) -> Option<usize> {
        let drag = self.win.dragging_tab.as_ref()?;
        Some(drag.placement(drag.slots.left).gap)
    }
}

#[cfg(test)]
mod tests {
    //! The seam must run the real bar: the tabs it draws are the tabs it was
    //! given, overflow and truncation happen, and a drag started by pointer
    //! events is live until the button is released.
    use super::*;

    const WIDTH: f32 = 1280.0;

    fn titled(index: usize) -> String {
        format!("tab-{index}")
    }

    fn fixture(tab_count: usize, title: impl Fn(usize) -> String) -> TabBarFixture {
        TabBarFixture::new(tab_count, title, WIDTH).expect("the bundled font loads")
    }

    /// The displayed text of every text shape in `shape`.
    fn collect_texts(shape: &egui::epaint::Shape, texts: &mut Vec<String>) {
        match shape {
            egui::epaint::Shape::Text(text) => {
                texts.push(text.galley.rows.iter().map(|row| row.text()).collect());
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect_texts(inner, texts);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn grouped_fixtures_build_and_draw_their_chips() {
        let mut few = fixture(12, titled)
            .with_groups(&[1..4, 5..8, 9..11], Some(1))
            .expect("the groups build");
        let texts = settled_texts(&mut few);
        assert!(texts.iter().any(|t| t == "tab-1"), "a grouped tab is drawn");
        assert!(
            !texts.iter().any(|t| t == "tab-5"),
            "a tab of the collapsed group is not"
        );

        let mut many = fixture(40, titled)
            .with_groups(&[1..10, 12..25, 30..38], Some(2))
            .expect("the groups build");
        let texts = settled_texts(&mut many);
        assert!(texts.iter().any(|t| t == "tab-0"), "the bar draws");
        assert!(
            fixture(4, titled)
                .with_groups(&[2..3, 4..4], None)
                .is_none(),
            "an empty run is refused"
        );
    }

    /// Run two frames (the second is the settled one) and return the text the
    /// second displayed.
    fn settled_texts(fixture: &mut TabBarFixture) -> Vec<String> {
        let ctx = egui::Context::default();
        fixture.run_pass(&ctx, Vec::new());
        let mut texts = Vec::new();
        for clipped in fixture.run_pass(&ctx, Vec::new()) {
            collect_texts(&clipped.shape, &mut texts);
        }
        texts
    }

    /// The displayed texts that are tab titles of [`titled`].
    fn shown_titles(texts: &[String]) -> Vec<&String> {
        texts
            .iter()
            .filter(|text| text.starts_with("tab-"))
            .collect()
    }

    #[test]
    fn four_short_tabs_all_show_their_titles() {
        let mut fixture = fixture(4, titled);

        let texts = settled_texts(&mut fixture);

        for index in 0..4 {
            assert!(
                texts.contains(&titled(index)),
                "tab {index} is drawn with its title: {texts:?}"
            );
        }
    }

    #[test]
    fn forty_tabs_on_the_bar_overflow() {
        let mut fixture = fixture(40, titled);

        let texts = settled_texts(&mut fixture);
        let shown = shown_titles(&texts).len();

        assert!(shown >= 1, "some tabs are drawn: {texts:?}");
        assert!(
            shown < 40,
            "the strip shows a window of the tabs, not all 40: {shown} shown"
        );
    }

    #[test]
    fn a_long_title_is_cut_to_fit_its_tab() {
        let long = |index: usize| format!("tab-{index}-{}", "x".repeat(200));
        let mut fixture = fixture(8, long);

        let texts = settled_texts(&mut fixture);
        let titles = shown_titles(&texts);

        assert!(!titles.is_empty(), "the tabs are drawn: {texts:?}");
        for title in titles {
            assert!(
                title.chars().count() < 100,
                "the 200 character title is truncated: {title}"
            );
        }
    }

    /// Press on the first tab and move past the drag threshold.
    fn begin_drag(fixture: &mut TabBarFixture, ctx: &egui::Context) -> f32 {
        let press_x = 40.0;
        fixture.frame(ctx, Vec::new());
        fixture.frame(ctx, Vec::new());
        let y = fixture.bar_middle();
        fixture.frame(ctx, vec![pointer_moved(press_x, y)]);
        fixture.frame(ctx, vec![pointer_pressed(press_x, y)]);
        fixture.frame(ctx, vec![pointer_moved(press_x + 30.0, y)]);
        y
    }

    #[test]
    fn pointer_events_start_a_drag_that_stays_live_until_release() {
        let mut fixture = fixture(8, titled);
        let ctx = egui::Context::default();
        assert!(!fixture.is_dragging());

        let y = begin_drag(&mut fixture, &ctx);
        assert!(fixture.is_dragging(), "a press and a move start the drag");

        for step in 0..6 {
            let x = if step % 2 == 0 { 90.0 } else { 70.0 };
            fixture.frame(&ctx, vec![pointer_moved(x, y)]);
            assert!(fixture.is_dragging(), "a small move keeps the drag live");
        }

        fixture.frame(&ctx, vec![pointer_released(70.0, y)]);
        assert!(!fixture.is_dragging(), "a release ends the drag");
    }

    #[test]
    fn moving_the_pointer_a_slot_pitch_moves_the_drags_gap_to_another_slot() {
        let mut fixture = fixture(8, titled);
        let ctx = egui::Context::default();
        assert_eq!(fixture.drag_gap_slot(), None, "no drag, no gap");
        assert_eq!(fixture.drag_slot_pitch(), None, "no drag, no pitch");

        let y = begin_drag(&mut fixture, &ctx);
        let pitch = fixture.drag_slot_pitch().expect("a drag is live");
        assert!(pitch > 0.0, "slots are a positive pitch apart: {pitch}");
        let near = 40.0 + 30.0;
        let far = near + pitch;

        fixture.frame(&ctx, vec![pointer_moved(near, y)]);
        let gap_near = fixture.drag_gap_slot().expect("a drag is live");
        fixture.frame(&ctx, vec![pointer_moved(far, y)]);
        let gap_far = fixture.drag_gap_slot().expect("a drag is live");
        assert_ne!(gap_near, gap_far, "one pitch moves the gap to another slot");
        assert!(fixture.is_dragging(), "the drag stays live");

        fixture.frame(&ctx, vec![pointer_moved(near, y)]);
        assert_eq!(fixture.drag_gap_slot(), Some(gap_near), "and back again");

        fixture.frame(&ctx, vec![pointer_released(near, y)]);
        assert_eq!(fixture.drag_gap_slot(), None, "a release ends the drag");
    }

    #[test]
    fn a_frame_tessellates_the_bar() {
        let mut fixture = fixture(4, titled);
        let ctx = egui::Context::default();

        assert!(fixture.frame(&ctx, Vec::new()) > 0);
        assert!(fixture.bar_middle() > 0.0);
    }
}
