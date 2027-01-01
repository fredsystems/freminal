// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A narrow, hidden seam that exists only so benchmarks can time
//! per-window decisions `update()` and the pointer path run: staging the
//! chrome-damage snapshot on a frame that changed nothing, one frame's pane
//! geometry and damage decisions, and the pointer-motion repaint gate for one
//! `CursorMoved`. A second fixture,
//! [`HiddenSizingFixture`], does the same for the hidden-pane sizing every
//! frame runs. [`detached_pane`] is the one constructor for a PTY-less
//! `Pane`, shared with the benches and the GUI unit tests.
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
//!   frame: begin the window's chrome snapshot (the tab-bar sample, taken only
//!   when the tab bar changed), `stage_chrome_frame` (compare the frame's
//!   observations with the previous snapshot, and when anything differs build,
//!   diff and commit the new one, recycling the retired one), and publish the
//!   staged signals. It does not draw the tab bar, the panes or the menu bar,
//!   and it does not decide `FrameDamage`.
//! * [`WindowFixture::decide_pane_frame`] is one frame's pane geometry and
//!   damage decisions, calling the real functions in the order `update()`
//!   does: `tab_pane_layout` for the active tab, `pane_rects` and
//!   `pane_grid` for each pane, the pane title bars' `refresh`,
//!   `decide_frame_damage` with the bars' damage added by
//!   `add_logical_damage`, the chrome staging above, then
//!   `decide_chrome_damage` composed by `compose_with_chrome_damage`. It draws
//!   nothing, its pane damage is the fixture's idle entries, and it models a
//!   window that draws its tab bar at a display scale of 1.
//! * [`WindowFixture::swap_inactive_pane_title`] is not timed by itself: it
//!   changes the title of a pane that is not active, so that the next
//!   `decide_pane_frame` follows a real change, which damages that pane's title
//!   bar and nothing else.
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
//! # What [`RecordingPassFixture`] covers
//!
//! It builds a real `FreminalGui` holding one window and times
//! [`RecordingPassFixture::pass`], the recording work at the end of every
//! frame (`FreminalGui::finish_recording_pass`), with a repaint sink that does
//! nothing. Starting and stopping a recording go through the same toggle the
//! user's key binding requests, and are never part of the timed call.
//!
//! # What [`HiddenSizingFixture`] covers
//!
//! It builds a `TabManager` of PTY-less panes (split trees, with their input
//! receivers kept) and a real `HiddenSizing`, and exposes four timed
//! operations:
//!
//! * [`HiddenSizingFixture::steady_frame`] is one `HiddenSizing::frame` in
//!   which nothing changed: targets for every hidden pane, the comparison with
//!   the last set, and a poll of the scheduler. This runs every frame.
//! * [`HiddenSizingFixture::drag`] is a whole simulated drag: 120 frames at
//!   different widths, the settle wait, then frames until every dispatched
//!   resize has been answered. The PTY thread's answer is a snapshot stored
//!   at the grid the pane was sent, so the timed work includes the simulated
//!   round trip. Each drag runs the other way from the last, so every one has
//!   work to do.
//! * [`HiddenSizingFixture::active_grid_cells`] is the active pane loop's grid
//!   computation for one tab, the cost the shared grid functions add to a
//!   frame that was always paid.
//! * [`HiddenSizingFixture::follow_reflows_frame`] is `follow_reflows_in_tabs`
//!   for one frame in which nothing was reflowed: one snapshot load and one
//!   generation comparison per pane of every tab, hidden ones included, with
//!   nothing translated or sent. This runs every frame.
//!
//! The batch size is `HiddenSizing::new()`'s, which depends on the machine's
//! core count, so a drag's frame count differs between machines.
//!
//! # What [`DrainFixture`] covers
//!
//! It builds a `TabManager` of PTY-less panes whose window-command channels
//! the fixture feeds, and times the per-frame drain of those channels:
//!
//! * [`DrainFixture::drain_frame`] queues a number of size reports on every
//!   pane (untimed), runs one egui pass, and times only the call to
//!   `drain_frame_window_commands` inside it: reading the frame's viewport
//!   facts, applying any queued effects, the drain of every pane of every tab
//!   (each queued command released from the pane's budget and answered on the
//!   pane's reply channel) and applying the effects the drain produced. The
//!   egui pass itself, the queueing and the reading of the replies are outside
//!   the timed span.
//!
//! * [`DrainFixture::program_status_frame`] times one call of the program-status
//!   drain over the same panes with no record changed: the cost every frame
//!   pays for watching every pane.
//!
//! * [`DrainFixture::program_status_one_change_frame`] times the same drain
//!   when one pane's records were replaced since the last look, alternating
//!   between two prebuilt lists so every call is a real change. Routing is off
//!   and attention is `off`, so the span is the watch, not a notification sink.
//!
//! * [`ProgramStatusFloodFixture::frame`] times it for one pane holding the
//!   most records a terminal stores, with long ids that share a prefix,
//!   one record's state differing between the two lists.
//!
//! The timed span is "one frame's drain of all panes", the function the frame
//! loop itself calls. When its signature changes, the seam's call changes with
//! it, and the measured span must stay exactly that.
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

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, atomic::AtomicBool};
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use conv2::ConvUtil;
use crossbeam_channel::{Receiver, Sender};
use freminal_common::args::Args;
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::buffer_states::pointer_shape::PointerShape;
use freminal_common::buffer_states::program_status::{
    MAX_PROGRAM_STATUS_RECORDS, ProgramStatusId, Progress, ReportedState,
};
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::config::{
    Config, ConfigFiles, FreminalToastRouting, NotificationsConfig, PaneTitleBar,
    ProgramStatusUrgency,
};
use freminal_common::geometry::{Rect, point};
use freminal_notify::PlainSink;
use freminal_terminal_emulator::io::{GuiReply, InputEvent, WindowCommand};
use freminal_terminal_emulator::snapshot::{ProgramStatusEntry, TerminalSnapshot};
use freminal_windowing::WindowId;

use super::{
    ChromeSignalInputs, TabBarVisibility, classify_selecting_panes, resolve_pointer_observations,
};
use crate::gui::chrome_damage::{self, ChromeSignals};
use crate::gui::follow_up_frame::RepaintSink;
use crate::gui::frame_damage::{self, PaneDamageInput};
use crate::gui::frame_drain::{
    CellPixels, ViewportMemory, WindowFocus, drain_frame_window_commands,
};
use crate::gui::geometry_interop;
use crate::gui::hidden_resize::SETTLE_DELAY;
use crate::gui::hidden_sizing::{CellSizes, FontSizes, HiddenGeometry, HiddenSizing};
use crate::gui::osc99::WindowMinimized;
use crate::gui::pane_grid::{PaneGridMetrics, pane_grid, pane_rects, tab_pane_layout};
use crate::gui::pane_visibility::PaneVisibilityHandle;
use crate::gui::panes::reflow_anchors::follow_reflows_in_tabs;
use crate::gui::panes::{Pane, PaneId, PaneIdGenerator, SplitDirection};
use crate::gui::pointer_motion::{
    self, PaneHoverTargets, PointerMotionInputs, animation_in_flight_composed,
    pointer_motion_needs_repaint_decision,
};
use crate::gui::program_status_watch::{
    ProgramStatusLook, WindowSight, drain_program_status_attention, refresh_program_status,
};
use crate::gui::pty::{CommandAdmission, WindowCommandBudget};
use crate::gui::published_frame_state::PanePointerReportInputs;
use crate::gui::renderer::{PaneFrameDamage, WindowPostRenderer};
use crate::gui::tabs::{Tab, TabId, TabManager};
use crate::gui::terminal::{FreminalTerminalWidget, PaneRenderCache, new_render_state};
use crate::gui::title_stack::{DEFAULT_WINDOW_LABEL, TitleStack};
use crate::gui::toast::ToastStack;
use crate::gui::view_state::ViewState;
use crate::gui::viewport_effects::{PendingViewportEffects, ViewportFacts};
use crate::gui::window::PerWindowState;
use crate::gui::{FreminalGui, StartupState};

/// The title [`WindowFixture::swap_inactive_pane_title`] first swaps in: the
/// same length as the `pane-<id>` title of a pane with a single-digit id, and
/// never equal to one.
const SPARE_PANE_TITLE: &str = "shell-prompt";

/// The length of the titles [`WindowFixture::give_long_titles`] gives: the
/// most the parser keeps of a title.
const LONG_TITLE_BYTES: usize = 4096;

/// What the long titles of [`WindowFixture::give_long_titles`] are made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LongTitle {
    /// Printable ASCII, every character of which is shown.
    Printable,
    /// Format characters, none of which is shown. Two-byte ones, so that the
    /// most of them fit, each of which is searched for in the table of them
    /// before it is removed. The parser refuses control characters, so a title
    /// cannot be made of anything cheaper to hold and dearer to remove.
    Invisible,
}

impl LongTitle {
    /// Two different titles of [`LONG_TITLE_BYTES`] bytes. They differ from
    /// their first character.
    fn pair(self) -> (String, String) {
        match self {
            Self::Printable => ("a".repeat(LONG_TITLE_BYTES), "b".repeat(LONG_TITLE_BYTES)),
            Self::Invisible => {
                let soft_hyphens = "\u{AD}".repeat(LONG_TITLE_BYTES / 2);
                let marked = format!("\u{61C}{}", &soft_hyphens['\u{AD}'.len_utf8()..]);
                (soft_hyphens, marked)
            }
        }
    }
}

/// Which folder [`WindowFixture::give_folders`] reports for every pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderPath {
    /// A short path, as an ordinary shell reports.
    Short,
    /// A folder name of 4,095 characters, all of them shown, in a path of as
    /// many bytes as a name is looked for in.
    Long,
    /// The dearest path found for a title bar to take a new name from, as long
    /// as [`Self::Long`]. It is a drive path, so two separators are looked for.
    /// Most of it is separators after the name, which are passed over a byte at
    /// a time where the other searches are of many bytes at once. The name is
    /// more two-byte format characters than the widest bar reads, each searched
    /// for in the table of them, after which `Terminal` is cleaned too.
    Dearest,
}

impl FolderPath {
    /// Two paths whose folders' names differ, from their first character.
    fn pair(self) -> (String, String) {
        match self {
            Self::Short => ("/srv/projects".to_owned(), "/srv/scripts".to_owned()),
            Self::Long => {
                let path = |first| format!("/{first}{}", "x".repeat(4094));
                (path('a'), path('b'))
            }
            Self::Dearest => {
                let path = |first| {
                    let name = format!("{first}{}", "\u{AD}".repeat(599));
                    let after = "\\".repeat(4096 - "C:\\".len() - name.len());
                    format!("C:\\{name}{after}")
                };
                (path('\u{AD}'), path('\u{61C}'))
            }
        }
    }
}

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
    /// The proof the chrome staging reads its badges under: the window's
    /// program-status records were loaded once, at construction. A frame of the
    /// real window loads them before it stages the chrome, so that load is the
    /// program-status watch's cost and is measured by the watch benchmarks, not
    /// by [`Self::stage_chrome_frame`].
    status_look: ProgramStatusLook,
    /// The title the inactive pane is not currently showing.
    spare_title: String,
    /// For each pane of [`Self::pane_layout`], the long title it is not
    /// currently showing. Empty until [`Self::give_long_titles`].
    spare_long_titles: Vec<String>,
    /// The snapshot [`Self::swap_folders`] publishes next for each pane.
    spare_folders: Vec<Arc<TerminalSnapshot>>,
    /// The window's height in physical pixels.
    framebuffer_height: i32,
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
        let ctx = egui::Context::default();
        let fallback_index = crate::gui::font_fallback_index::FallbackIndexHandle::empty();
        // Test builds skip the system-font scan, which nothing here depends
        // on; every other build (the benches) uses the production constructor.
        #[cfg(test)]
        let widget = FreminalTerminalWidget::new_for_tests(&ctx, &config, fallback_index).ok()?;
        #[cfg(not(test))]
        let widget = FreminalTerminalWidget::new(&ctx, &config, fallback_index).ok()?;

        let mut ids = PaneIdGenerator::new(0);
        let first_pane = ids.next_id();
        let mut win = FreminalGui::new_per_window_state(
            Tab::new(TabId::first(), make_pane(first_pane)),
            widget,
            ColorScheme::Light,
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
        // The reach egui hovers a widget from, as a drawn frame publishes it,
        // so the pointer gate runs the grown hit test.
        win.published
            .publish_chrome_hover_reach(ctx.global_style().interaction.interact_radius);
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

        let status_look = refresh_program_status(&mut win.tabs);
        let mut fixture = Self {
            win,
            config,
            central_rect,
            pane_layout,
            per_pane_damage,
            status_look,
            spare_title: SPARE_PANE_TITLE.to_owned(),
            spare_long_titles: Vec::new(),
            spare_folders: Vec::new(),
            framebuffer_height: shape.height.ceil().approx_as::<i32>().ok()?,
        };
        fixture.stage_signals();
        fixture.stage_signals();
        // The first frame reports every title bar as new.
        let _ = fixture.decide_pane_frame();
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

    /// Run one frame's pane geometry and damage decisions and return the
    /// composed frame damage.
    pub fn decide_pane_frame(&mut self) -> freminal_windowing::FrameDamage {
        let central = geometry_interop::rect_from_egui(self.central_rect);
        let layout = tab_pane_layout(self.win.tabs.active_tab(), central);
        let metrics = PaneGridMetrics {
            logical_char_w: CELL_WIDTH,
            logical_char_h: CELL_HEIGHT,
            gutter_inset_logical: 0.0,
            pane_title_bar: PaneTitleBar::Split,
        };
        for (_, pane_rect) in &layout.panes {
            let rects = pane_rects(*pane_rect, central, layout.borders, &metrics);
            std::hint::black_box(pane_grid(rects.content, &metrics));
        }

        self.win.pane_title_bars.refresh(
            self.win.tabs.active_tab(),
            &self.pane_layout,
            central,
            layout.borders,
            &metrics,
        );
        let mut damage = frame_damage::decide_frame_damage(false, false, &self.per_pane_damage);
        let bars = self.win.pane_title_bars.damaged();
        if !bars.is_empty() {
            damage = frame_damage::add_logical_damage(damage, bars, 1.0, self.framebuffer_height);
        }

        let signals = self.stage_signals();
        frame_damage::compose_with_chrome_damage(
            damage,
            chrome_damage::decide_chrome_damage(&signals, false, false),
        )
    }

    /// Change the title of the last pane in the active tab's layout, by
    /// swapping it with the fixture's spare, so a second call restores it.
    /// Nothing is allocated. Does nothing if that pane is the active one, which
    /// is so when it is the only pane.
    pub fn swap_inactive_pane_title(&mut self) {
        let Some(&(last, _)) = self.pane_layout.last() else {
            return;
        };
        let tab = self.win.tabs.active_tab_mut();
        if last == tab.active_pane {
            return;
        }
        if let Some(pane) = tab.pane_tree.find_mut(last) {
            std::mem::swap(&mut pane.title, &mut self.spare_title);
        }
    }

    /// Give every pane of the active tab a title of `kind`, keeping another
    /// for [`Self::swap_long_titles`].
    pub fn give_long_titles(&mut self, kind: LongTitle) {
        let (title, spare) = kind.pair();
        let tab = self.win.tabs.active_tab_mut();
        for (id, _) in &self.pane_layout {
            if let Some(pane) = tab.pane_tree.find_mut(*id) {
                pane.title.clone_from(&title);
            }
        }
        self.spare_long_titles = vec![spare; self.pane_layout.len()];
    }

    /// Change the title of every pane of the active tab, by swapping each with
    /// its spare, so a second call restores them. Nothing is allocated. Does
    /// nothing before [`Self::give_long_titles`].
    pub fn swap_long_titles(&mut self) {
        let tab = self.win.tabs.active_tab_mut();
        for ((id, _), spare) in self.pane_layout.iter().zip(&mut self.spare_long_titles) {
            if let Some(pane) = tab.pane_tree.find_mut(*id) {
                std::mem::swap(&mut pane.title, spare);
            }
        }
    }

    /// Give every pane of the active tab a long invisible title and the folder
    /// `/srv/projects`, so that each title bar falls back to the folder.
    pub fn give_blank_titles_and_folders(&mut self) {
        self.give_long_titles(LongTitle::Invisible);
        let tab = self.win.tabs.active_tab();
        for (id, _) in &self.pane_layout {
            if let Some(pane) = tab.pane_tree.find(*id) {
                let mut snapshot = TerminalSnapshot::empty();
                snapshot.cwd = Some("/srv/projects".to_owned());
                pane.arc_swap.store(Arc::new(snapshot));
            }
        }
    }

    /// Title every pane of the active tab `Terminal` and report the first of
    /// `kind`'s folders for it, so that each title bar shows the folder.
    pub fn give_folders(&mut self, kind: FolderPath) {
        let (path, spare) = kind.pair();
        let snapshot = |path: &str| {
            let mut snapshot = TerminalSnapshot::empty();
            snapshot.cwd = Some(path.to_owned());
            Arc::new(snapshot)
        };
        let (first, second) = (snapshot(&path), snapshot(&spare));
        let tab = self.win.tabs.active_tab_mut();
        for (id, _) in &self.pane_layout {
            if let Some(pane) = tab.pane_tree.find_mut(*id) {
                "Terminal".clone_into(&mut pane.title);
                pane.arc_swap.store(Arc::clone(&first));
            }
        }
        self.spare_folders = vec![second; self.pane_layout.len()];
    }

    /// Change the folder of every pane of the active tab, by publishing its
    /// spare snapshot and keeping the one that was published, so a second call
    /// restores them. Nothing is allocated. Does nothing before
    /// [`Self::give_folders`].
    pub fn swap_folders(&mut self) {
        let tab = self.win.tabs.active_tab();
        for ((id, _), spare) in self.pane_layout.iter().zip(&mut self.spare_folders) {
            if let Some(pane) = tab.pane_tree.find(*id) {
                *spare = pane.arc_swap.swap(Arc::clone(spare));
            }
        }
    }

    /// The staging step of [`Self::stage_chrome_frame`], returning the signals.
    fn stage_signals(&mut self) -> ChromeSignals {
        let win = &mut self.win;
        let indicator =
            chrome_damage::PasswordIndicator::from_config(self.config.security.password_indicator);
        let menu_bar_lock = chrome_damage::TabBarSample::lock_of(win.tabs.active_tab(), indicator);
        let start = win.begin_chrome_snapshot(
            self.config.tab_title.policy,
            &self.config.tab_title.separator,
            indicator,
            &self.status_look,
            TabBarVisibility::Shown,
            menu_bar_lock,
        );
        let signals = super::stage_chrome_frame(
            win,
            start,
            &self.pane_layout,
            self.central_rect,
            None,
            &self.per_pane_damage,
            &quiet_inputs(),
        );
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

        let chrome_interactive = win.published.pointer_over_chrome(positions.current);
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
        tab_bar_popup: chrome_damage::TabBarPopup::Closed,
        tab_bar_tooltip: chrome_damage::TabBarTooltip::Idle,
        tab_bar_drag: chrome_damage::TabBarDragState::Idle,
        pane_popups: Vec::new(),
        recording_dot: chrome_damage::RecordingDot::Hidden,
    }
}

/// A pane with no PTY behind it: its channel ends are dropped, its snapshot is
/// the empty one, and nothing in it is selecting or showing a popup.
fn make_pane(id: PaneId) -> Pane {
    detached_pane(id).0
}

/// The one constructor for a `Pane` with no PTY behind it, shared by the
/// fixtures here, the benches and the GUI unit tests.
///
/// The pane has the title `pane-<id>`, an empty snapshot and
/// `PaneLife::Running`; every channel end it does not own is dropped. The
/// receiving end of the pane's input channel is returned with it so a caller
/// can read what the window sends the pane. A caller that needs another title,
/// snapshot or channel end sets that field on the returned pane.
#[must_use]
pub fn detached_pane(id: PaneId) -> (Pane, Receiver<InputEvent>) {
    let (input_tx, input_rx) = crossbeam_channel::unbounded();
    let (_window_cmd_tx, window_cmd_rx) = crossbeam_channel::unbounded();
    let (_clipboard_tx, clipboard_rx) = crossbeam_channel::bounded(1);
    let (_search_buffer_tx, search_buffer_rx) = crossbeam_channel::bounded(1);
    let (_pty_dead_tx, pty_dead_rx) = crossbeam_channel::bounded(1);
    let (_command_event_tx, command_event_rx) = crossbeam_channel::unbounded();

    let pane = Pane {
        id,
        arc_swap: Arc::new(ArcSwap::from_pointee(TerminalSnapshot::empty())),
        reply_tx: Arc::new(input_tx.clone()),
        input_tx,
        window_cmd_rx,
        clipboard_rx,
        search_buffer_rx,
        pty_dead_rx,
        life: crate::gui::panes::PaneLife::Running,
        ended: None,
        command_event_rx,
        recent_commands: std::collections::VecDeque::new(),
        history_seed: crate::gui::shell_history::new_seeded_history(),
        shell_program: None,
        shell_histfile_last_seen: None,
        command_texts: std::collections::HashMap::new(),
        title: format!("pane-{id}"),
        bell_active: false,
        title_stack: TitleStack::new(),
        icon_name: DEFAULT_WINDOW_LABEL.to_owned(),
        preset: crate::gui::pane_preset::PanePreset::default(),
        ligature_toggle: crate::gui::pane_ligatures::LigatureToggle::default(),
        view_state: ViewState::new(),
        echo_off: Arc::new(AtomicBool::new(false)),
        window_cmd_budget: WindowCommandBudget::default(),
        visibility: PaneVisibilityHandle::default(),
        child_pid: None,
        render_state: new_render_state(Arc::new(Mutex::new(WindowPostRenderer::new()))),
        render_cache: PaneRenderCache::new(),
    };
    (pane, input_rx)
}

/// A repaint sink that asks nobody for anything.
struct NoRepaint;

impl RepaintSink for NoRepaint {
    fn request_repaint(&self, _window_id: WindowId) {}
}

/// An application holding one window, built once, whose end-of-frame recording
/// pass is driven repeatedly.
pub struct RecordingPassFixture {
    /// The real application state the pass runs on.
    gui: FreminalGui,
    /// The id its one window is held under.
    window_id: WindowId,
}

impl RecordingPassFixture {
    /// Build an application with one window of `shape`, not recording.
    /// `window_id` is the id the window is held under; the seam cannot make
    /// one.
    ///
    /// Recording toasts are switched off, so that starting and stopping a
    /// recording many times does not pile them up.
    ///
    /// `None` if the window cannot be built.
    #[must_use]
    pub fn new(shape: WindowShape, window_id: WindowId) -> Option<Self> {
        let mut config = Config::default();
        config.notifications.routing_recording = FreminalToastRouting::Disabled;
        let mut gui = FreminalGui::with_startup_state(
            config,
            Args::default(),
            Arc::default(),
            ConfigFiles::default(),
            Arc::new(Mutex::new(WindowPostRenderer::new())),
            freminal_terminal_emulator::recording::empty_recording_swap(),
            StartupState::default(),
        );
        gui.insert_terminal_window(window_id, WindowFixture::new(shape)?.win);
        Some(Self { gui, window_id })
    }

    /// Start a recording in a new file in `dir` and return the file's path.
    /// The file begins with the window's layout.
    ///
    /// `None` if no recording started.
    pub fn start_recording(&mut self, dir: &Path) -> Option<PathBuf> {
        self.gui.recording_dir_override = Some(dir.to_path_buf());
        self.gui.request_recording_toggle();
        self.pass();
        self.gui
            .is_recording()
            .then(|| self.gui.recording_path.clone())
            .flatten()
    }

    /// Stop the recording and wait until its file is complete.
    pub fn stop_recording(&mut self) {
        if self.gui.is_recording() {
            self.gui.request_recording_toggle();
            self.pass();
        }
    }

    /// Zoom the active tab's active pane, or unzoom it: a layout change.
    pub fn toggle_zoom(&mut self) {
        if let Some(win) = self.gui.windows.get_mut(&self.window_id) {
            let tab = win.tabs.active_tab_mut();
            tab.zoomed_pane = match tab.zoomed_pane {
                Some(_) => None,
                None => Some(tab.active_pane),
            };
        }
    }

    /// The recording work at the end of one frame. Not inlined, so that a
    /// profiler can count exactly this call.
    #[inline(never)]
    pub fn pass(&mut self) {
        self.gui.finish_recording_pass(&NoRepaint);
    }
}

/// Cell size, in logical points, the hidden-sizing fixture measures grids in.
const HIDDEN_CELL_LOGICAL: (f32, f32) = (8.0, 16.0);
/// Cell size, in physical pixels, sent with every hidden-pane resize.
const HIDDEN_CELL_PX: (usize, usize) = (8, 16);
/// Font size every pane of the hidden-sizing fixture uses.
const HIDDEN_FONT_SIZE: f32 = 14.0;
/// Height of the central area in the hidden-sizing fixture, in logical points.
const HIDDEN_CENTRAL_HEIGHT: f32 = 900.0;
/// The narrow end of a simulated drag, in logical points.
const HIDDEN_NARROW_WIDTH: f32 = 800.0;
/// The wide end of a simulated drag, in logical points.
const HIDDEN_WIDE_WIDTH: f32 = 1600.0;
/// Frames in one simulated drag.
const DRAG_FRAMES: u16 = 120;
/// Time between two frames of a simulated drag (60 Hz).
const FRAME_INTERVAL: Duration = Duration::from_millis(16);
/// Frames the settle phase may take before the fixture gives up; a queue that
/// does not drain within this many frames is a bug, not a slow run.
const SETTLE_FRAME_LIMIT: usize = 4096;

/// The plain shape of the hidden-sizing window to build.
#[derive(Debug, Clone, Copy)]
pub struct HiddenSizingShape {
    /// Number of tabs. The first is active; every other tab is hidden.
    pub tabs: usize,
    /// Number of panes in every tab, split alternately side by side and one
    /// above the other.
    pub panes_per_tab: usize,
}

/// Which way the next simulated drag moves the window's width.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragDirection {
    /// From the narrow width to the wide one.
    Widen,
    /// From the wide width back to the narrow one.
    Narrow,
}

impl DragDirection {
    /// The width this direction ends at.
    const fn target_width(self) -> f32 {
        match self {
            Self::Widen => HIDDEN_WIDE_WIDTH,
            Self::Narrow => HIDDEN_NARROW_WIDTH,
        }
    }

    /// The direction of the drag after this one.
    const fn reversed(self) -> Self {
        match self {
            Self::Widen => Self::Narrow,
            Self::Narrow => Self::Widen,
        }
    }
}

/// What a simulated drag, or the settle that follows it, did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragOutcome {
    /// Resizes sent to hidden panes.
    pub resizes: usize,
    /// Frames run after the drag itself until the queue was empty.
    pub settle_frames: usize,
}

/// A hidden pane's input channel, kept so the fixture can see what the window
/// sends it.
struct PaneChannel {
    /// The pane the channel belongs to.
    pane: PaneId,
    /// The receiving end of the pane's input channel.
    input_rx: Receiver<InputEvent>,
    /// Resizes read from it since the last [`HiddenSizingFixture`] reset.
    resizes: usize,
}

/// A window of tabs of PTY-less panes and the hidden-pane sizing that keeps
/// them at their real size, built once and driven repeatedly.
///
/// Every timed method calls the real `HiddenSizing::frame` with an injected
/// clock; nothing is mocked. The fixture stands in for the two things around
/// it: the PTY threads (a dispatched resize is read off the pane's input
/// channel and answered by storing a snapshot at the requested grid) and the
/// frame loop (the clock advances one frame interval per call).
///
/// The batch size is the machine's own, `HiddenSizing::new()`'s: half the
/// available cores, between 1 and 8.
pub struct HiddenSizingFixture {
    /// The window's tabs; the first is active.
    tabs: TabManager,
    /// One channel per pane, in tab order then layout order.
    channels: Vec<PaneChannel>,
    /// The real hidden-pane sizing under measurement.
    sizing: HiddenSizing,
    /// The injected clock.
    now: Instant,
    /// The window's current width, in logical points.
    width: f32,
    /// Which way the next drag goes.
    next_drag: DragDirection,
}

impl HiddenSizingFixture {
    /// Build a window of `shape` at the narrow width and run the startup
    /// sizing to the end, so the first timed operation starts from a settled
    /// window.
    ///
    /// `None` if a split fails, which no benchmark can recover from.
    #[must_use]
    pub fn new(shape: HiddenSizingShape) -> Option<Self> {
        let mut channels = Vec::new();
        let tabs = tab_manager_of(shape.tabs, shape.panes_per_tab, |id| {
            let (pane, input_rx) = detached_pane(id);
            channels.push(PaneChannel {
                pane: id,
                input_rx,
                resizes: 0,
            });
            pane
        })?;

        let mut fixture = Self {
            tabs,
            channels,
            sizing: HiddenSizing::new(),
            now: Instant::now(),
            width: HIDDEN_NARROW_WIDTH,
            next_drag: DragDirection::Widen,
        };
        fixture.settle(fixture.width)?;
        fixture.reset_counts();
        Some(fixture)
    }

    /// The central area at `width`, tab bar excluded.
    const fn central_rect(width: f32) -> Rect {
        Rect::from_min_max(point(0.0, 0.0), point(width, HIDDEN_CENTRAL_HEIGHT))
    }

    /// The cell and gutter sizes every grid is measured in.
    const fn metrics() -> PaneGridMetrics {
        PaneGridMetrics {
            logical_char_w: HIDDEN_CELL_LOGICAL.0,
            logical_char_h: HIDDEN_CELL_LOGICAL.1,
            gutter_inset_logical: 0.0,
            pane_title_bar: PaneTitleBar::Split,
        }
    }

    /// Advance the clock one frame interval and run one frame of hidden-pane
    /// sizing at `width`. Returns the instant the window asked to be woken at.
    fn frame(&mut self, width: f32) -> Option<Instant> {
        self.now = self.now.checked_add(FRAME_INTERVAL).unwrap_or(self.now);
        self.sizing.frame(
            &mut self.tabs,
            self.now,
            HiddenGeometry {
                central_rect: Self::central_rect(width),
                metrics: Self::metrics(),
                fonts: FontSizes {
                    base: HIDDEN_FONT_SIZE,
                    active: HIDDEN_FONT_SIZE,
                },
            },
            // No hidden tab is zoomed, so no other size is ever measured.
            CellSizes::new(HIDDEN_CELL_PX, 1.0, &|_| None),
            0,
        )
    }

    /// Read every resize sent to a pane since the last read, publish a
    /// snapshot at each one's grid (the PTY thread's answer), and return how
    /// many there were.
    fn complete_dispatched(&mut self) -> usize {
        let mut found = 0;
        for channel in &mut self.channels {
            let mut latest = None;
            for event in channel.input_rx.try_iter() {
                if let InputEvent::Resize(cols, rows, _, _) = event {
                    channel.resizes = channel.resizes.saturating_add(1);
                    found += 1;
                    latest = Some((cols, rows));
                }
            }
            let Some((cols, rows)) = latest else {
                continue;
            };
            let Some(pane) = self
                .tabs
                .iter()
                .find_map(|tab| tab.pane_tree.find(channel.pane))
            else {
                continue;
            };
            let mut snapshot = TerminalSnapshot::empty();
            snapshot.term_width = cols;
            snapshot.term_height = rows;
            pane.arc_swap.store(Arc::new(snapshot));
        }
        found
    }

    /// Run frames at `width`, answering every dispatched resize, until the
    /// scheduler asks for no wake-up and a frame sent nothing. At least two
    /// frames run: startup sizing waits for a second frame to confirm the
    /// layout before it sends anything.
    fn settle(&mut self, width: f32) -> Option<DragOutcome> {
        let mut resizes = 0;
        for settle_frames in 1..=SETTLE_FRAME_LIMIT {
            let wake = self.frame(width);
            let found = self.complete_dispatched();
            resizes += found;
            if settle_frames >= 2 && wake.is_none() && found == 0 {
                return Some(DragOutcome {
                    resizes,
                    settle_frames,
                });
            }
        }
        None
    }

    /// Forget the resizes counted so far.
    fn reset_counts(&mut self) {
        for channel in &mut self.channels {
            channel.resizes = 0;
        }
    }

    /// One frame in which nothing changed: the per-frame cost of hidden-pane
    /// sizing. Returns the instant the window asked to be woken at, if any.
    pub fn steady_frame(&mut self) -> Option<Instant> {
        self.frame(self.width)
    }

    /// One frame's reflow-anchor pass over every pane of every tab, as
    /// `App::update` runs it, in a window where nothing was reflowed: each pane
    /// loads its snapshot and finds its anchors already current.
    ///
    /// Returns how many panes were not already current, so a timed call has a
    /// result to keep and the pass cannot be optimised away; it is 0 here.
    pub fn follow_reflows_frame(&mut self) -> usize {
        follow_reflows_in_tabs(&mut self.tabs)
    }

    /// A whole simulated drag: [`DRAG_FRAMES`] frames, each at a different
    /// width, from the window's current width to the other end of its range
    /// (alternating wide and narrow, so every drag moves every grid); then the
    /// settle wait; then frames until every dispatched resize has been
    /// answered and the queue is empty.
    ///
    /// Counts the simulated PTY threads' side of every resize too, so the
    /// measurement covers the whole round trip. `None` if the queue never
    /// drains.
    pub fn drag(&mut self) -> Option<DragOutcome> {
        let from = self.width;
        let to = self.next_drag.target_width();
        for step in 1..=DRAG_FRAMES {
            let progress = f32::from(step) / f32::from(DRAG_FRAMES);
            let width = (to - from).mul_add(progress, from);
            self.frame(width);
        }
        self.width = to;
        self.next_drag = self.next_drag.reversed();
        self.now = self.now.checked_add(SETTLE_DELAY).unwrap_or(self.now);
        self.settle(to)
    }

    /// The active tab's grid computation as the active pane loop runs it:
    /// lay the tab out, then for each pane its content rectangle and grid.
    /// Returns the total number of cells, so the work cannot be elided.
    #[must_use]
    pub fn active_grid_cells(&self) -> usize {
        let central = Self::central_rect(self.width);
        let metrics = Self::metrics();
        let layout = tab_pane_layout(self.tabs.active_tab(), central);
        layout
            .panes
            .iter()
            .map(|(_, pane_rect)| {
                let rects = pane_rects(*pane_rect, central, layout.borders, &metrics);
                let grid = pane_grid(rects.content, &metrics);
                grid.cols.saturating_mul(grid.rows)
            })
            .fold(0, usize::saturating_add)
    }
}

/// Window size, in logical points, of the egui pass the drain runs in.
const DRAIN_SCREEN_SIZE: (f32, f32) = (800.0, 600.0);
/// Font cell size, in physical pixels, passed to the drain.
const DRAIN_CELL_PX: (usize, usize) = (8, 16);

/// A pane with no PTY behind it whose window-command channel the caller can
/// feed: [`detached_pane`], except the sending end of `window_cmd_rx` is kept
/// and returned instead of dropped.
fn detached_pane_with_window_commands(
    id: PaneId,
) -> (Pane, Receiver<InputEvent>, Sender<WindowCommand>) {
    let (mut pane, input_rx) = detached_pane(id);
    let (window_cmd_tx, window_cmd_rx) = crossbeam_channel::unbounded();
    pane.window_cmd_rx = window_cmd_rx;
    (pane, input_rx, window_cmd_tx)
}

/// Build a `TabManager` of `tabs` tabs of `panes_per_tab` panes each, split
/// alternately side by side and one above the other, the first tab active.
/// `build` makes each pane from its id.
///
/// `None` if a split fails, which no benchmark can recover from.
fn tab_manager_of(
    tabs: usize,
    panes_per_tab: usize,
    mut build: impl FnMut(PaneId) -> Pane,
) -> Option<TabManager> {
    let mut ids = PaneIdGenerator::new(0);
    let mut manager: Option<TabManager> = None;
    for offset in 0..tabs {
        let id = if offset == 0 {
            TabId::first()
        } else {
            TabId::offset(u64::try_from(offset).ok()?)
        };
        let first_pane = ids.next_id();
        let mut tab = Tab::new(id, build(first_pane));
        let mut last_pane = first_pane;
        for split in 1..panes_per_tab {
            let new_pane = ids.next_id();
            let direction = if split % 2 == 1 {
                SplitDirection::Horizontal
            } else {
                SplitDirection::Vertical
            };
            tab.pane_tree
                .split_with_id(last_pane, direction, build(new_pane))
                .ok()?;
            last_pane = new_pane;
        }
        match manager.as_mut() {
            None => manager = Some(TabManager::new(tab)),
            Some(existing) => existing.add_tab(tab),
        }
    }
    let mut manager = manager?;
    manager.switch_to(0).ok()?;
    Some(manager)
}

/// The ends of one pane's channels the drain fixture holds.
struct DrainPane {
    /// Where the fixture queues the pane's window commands.
    window_cmd_tx: Sender<WindowCommand>,
    /// The pane's own command budget (a clone sharing its counters), so each
    /// queued command is admitted the way the PTY thread admits it and the
    /// drain's release balances.
    budget: WindowCommandBudget,
    /// Where the pane's replies arrive.
    reply_rx: Receiver<InputEvent>,
}

/// A window of tabs of PTY-less panes whose window-command channels the
/// fixture feeds, built once and drained repeatedly.
///
/// The timed method calls the real `drain_frame_window_commands` for
/// every pane of every tab inside a real egui pass; the fixture stands in for
/// the PTY threads (queueing commands, reading replies) and for the frame loop
/// (one pass per call). Only the drain call is timed, not the pass around it.
pub struct DrainFixture {
    /// The window's tabs; the first is active.
    tabs: TabManager,
    /// One entry per pane, in tab order then layout order.
    panes: Vec<DrainPane>,
    /// The configuration the drain reads, at its defaults: window operations
    /// refused, bell and clipboard policies as shipped.
    config: Config,
    /// The egui context every pass runs in.
    ctx: egui::Context,
    /// What the window carries between frames: the last frame's viewport
    /// facts, and the (here always empty) effects a frameless pass queued.
    last_facts: Option<ViewportFacts>,
    pending: PendingViewportEffects,
    /// The two record lists [`Self::program_status_one_change_frame`]
    /// publishes in turn.
    changes: AlternatingRecords,
    /// The window the program-status drain runs for.
    window: DrainWindow,
}

/// Which of two lists comes next.
#[derive(Debug, Clone, Copy)]
enum ListTurn {
    First,
    Second,
}

impl ListTurn {
    const fn other(self) -> Self {
        match self {
            Self::First => Self::Second,
            Self::Second => Self::First,
        }
    }
}

/// Two prebuilt record lists handed out alternately, so each hand-out is a
/// different `Arc` from the one before and therefore a real change.
struct AlternatingRecords {
    first: Arc<[ProgramStatusEntry]>,
    second: Arc<[ProgramStatusEntry]>,
    next: ListTurn,
}

impl AlternatingRecords {
    const fn new(first: Arc<[ProgramStatusEntry]>, second: Arc<[ProgramStatusEntry]>) -> Self {
        Self {
            first,
            second,
            next: ListTurn::First,
        }
    }

    fn take_next(&mut self) -> Arc<[ProgramStatusEntry]> {
        let list = match self.next {
            ListTurn::First => Arc::clone(&self.first),
            ListTurn::Second => Arc::clone(&self.second),
        };
        self.next = self.next.other();
        list
    }
}

/// A program-status record with no text, last reported at `updated`.
const fn status_record(
    id: Option<ProgramStatusId>,
    state: ReportedState,
    updated: u64,
) -> ProgramStatusEntry {
    ProgramStatusEntry {
        id,
        state,
        app: None,
        title: None,
        msg: None,
        updated,
    }
}

/// A state that never announces.
const WORKING: ReportedState = ReportedState::Working {
    progress: Progress::Indeterminate,
};

/// Make `records` what `pane` publishes, leaving the rest of its snapshot.
fn publish_records(pane: &Pane, records: &Arc<[ProgramStatusEntry]>) {
    let mut snapshot = TerminalSnapshot::clone(&pane.arc_swap.load());
    snapshot.program_status = Arc::clone(records);
    pane.arc_swap.store(Arc::new(snapshot));
}

/// The notification settings under which no state routes anywhere and none
/// asks for attention, so a pass measures the watch and not a sink.
fn silent_notifications() -> NotificationsConfig {
    NotificationsConfig {
        enabled: false,
        program_status_attention: ProgramStatusUrgency::Off,
        ..NotificationsConfig::default()
    }
}

/// Where a program-status fixture's drain would send a system notification.
///
/// The drain calls it only when a notice is routed, which none of the
/// fixtures' configurations produce. The caller supplies it because
/// `freminal-notify` offers no sink every platform can build outside its
/// test support (`PlainSink::nowhere` exists in a release build only on
/// Linux and the BSDs), while the bench binary and the tests that use these
/// fixtures are built with that support and pass `PlainSink::nowhere`.
pub type SystemSinkFactory = fn() -> PlainSink;

/// The window a program-status fixture's drain runs for.
///
/// The caller supplies the id as well as the sink: an id comes only from a
/// running event loop or the windowing crate's `test-utils` feature.
#[derive(Debug, Clone, Copy)]
pub struct DrainWindow {
    /// The id the drain's notifications are marked with.
    pub window_id: WindowId,
    /// Where the drain would send a system notification.
    pub system: SystemSinkFactory,
}

/// Time one program-status pass over `tabs` in an unfocused window: the
/// refresh that loads every pane's records and the drain that reads them, so
/// the figure is the whole watch's cost for a frame.
fn timed_program_status_drain(
    tabs: &mut TabManager,
    config: &NotificationsConfig,
    window: DrainWindow,
) -> Duration {
    let toasts = std::cell::RefCell::new(ToastStack::default());
    let start = Instant::now();
    let look = refresh_program_status(tabs);
    let request = drain_program_status_attention(
        tabs,
        &look,
        WindowSight {
            window_id: window.window_id,
            focus: WindowFocus::Unfocused,
            minimized: WindowMinimized::Restored,
        },
        config,
        start,
        &toasts,
        window.system,
    );
    let elapsed = start.elapsed();
    std::hint::black_box(request);
    elapsed
}

impl DrainFixture {
    /// Build `tabs` tabs of `panes_per_tab` panes each, all with empty
    /// window-command channels. `window` is the window the program-status
    /// drain runs for.
    ///
    /// `None` if a split fails, which no benchmark can recover from.
    #[must_use]
    pub fn new(tabs: usize, panes_per_tab: usize, window: DrainWindow) -> Option<Self> {
        let mut panes = Vec::new();
        let tabs = tab_manager_of(tabs, panes_per_tab, |id| {
            let (pane, reply_rx, window_cmd_tx) = detached_pane_with_window_commands(id);
            panes.push(DrainPane {
                window_cmd_tx,
                budget: pane.window_cmd_budget.clone(),
                reply_rx,
            });
            pane
        })?;
        // Every watch looks at its pane's records once now, so the timed
        // drains of an unchanged window are all steady.
        let mut tabs = tabs;
        let _ = timed_program_status_drain(&mut tabs, &NotificationsConfig::default(), window);
        Some(Self {
            window,
            tabs,
            panes,
            config: Config::default(),
            ctx: egui::Context::default(),
            last_facts: None,
            pending: PendingViewportEffects::default(),
            changes: AlternatingRecords::new(
                Arc::from(vec![status_record(
                    ProgramStatusId::parse(b"job"),
                    WORKING,
                    1,
                )]),
                Arc::from(vec![status_record(
                    ProgramStatusId::parse(b"job"),
                    ReportedState::Done,
                    2,
                )]),
            ),
        })
    }

    /// Queue `queued_per_pane` window-size reports on every pane, run one
    /// egui pass, drain every pane's commands inside it as one frame's drain
    /// does, and return how long that drain took.
    ///
    /// Only the call to `drain_frame_window_commands` is timed: not the
    /// queueing, not the egui pass around the call, and not the reading of the
    /// replies, which is done afterwards so they cannot accumulate across
    /// calls. `window_id` is the id the window's OSC 99 requests are stamped
    /// with; the drain needs one and the seam cannot make one.
    pub fn drain_frame(&mut self, window_id: WindowId, queued_per_pane: usize) -> Duration {
        self.run_frame(window_id, queued_per_pane).0
    }

    /// Run one frame's program-status drain over every pane and return how
    /// long it took.
    ///
    /// No pane's records change between calls, and the fixture looked at
    /// every pane when it was built, so every call is the cost every frame
    /// pays: one snapshot load and one pointer comparison per pane. The window is unfocused, so a notice would reach
    /// the full routing path; none is due.
    pub fn program_status_frame(&mut self) -> Duration {
        timed_program_status_drain(&mut self.tabs, &NotificationsConfig::default(), self.window)
    }

    /// Replace the first pane's records with the other of two prebuilt lists
    /// (untimed), then run one frame's program-status drain over every pane and
    /// return how long it took.
    ///
    /// Every call is a real change for that one pane, and no notice is due:
    /// routing is off and attention is `off`, so the span is the watch's own
    /// work on a change frame.
    pub fn program_status_one_change_frame(&mut self) -> Duration {
        let records = self.changes.take_next();
        if let Some(pane) = self
            .tabs
            .iter()
            .next()
            .and_then(|tab| tab.pane_tree.iter_panes().ok())
            .and_then(|panes| panes.into_iter().next())
        {
            publish_records(pane, &records);
        }
        timed_program_status_drain(&mut self.tabs, &silent_notifications(), self.window)
    }

    /// [`Self::drain_frame`], also returning the replies the drain produced.
    fn run_frame(
        &mut self,
        window_id: WindowId,
        queued_per_pane: usize,
    ) -> (Duration, Vec<GuiReply>) {
        for pane in &self.panes {
            for _ in 0..queued_per_pane {
                let command = WindowCommand::Report(WindowManipulation::ReportWindowSizeInPixels);
                if pane.budget.admit(&command) == CommandAdmission::Dropped {
                    break;
                }
                if pane.window_cmd_tx.send(command).is_err() {
                    break;
                }
            }
        }

        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(DRAIN_SCREEN_SIZE.0, DRAIN_SCREEN_SIZE.1),
            )),
            ..Default::default()
        };
        let mut elapsed = Duration::ZERO;
        let tabs = &mut self.tabs;
        let config = &self.config;
        let last_facts = &mut self.last_facts;
        let pending = &mut self.pending;
        let full_output = self.ctx.run_ui(raw, |root_ui| {
            egui::CentralPanel::default().show(root_ui, |ui| {
                let start = Instant::now();
                let events = drain_frame_window_commands(
                    ui,
                    ViewportMemory {
                        last_facts,
                        pending,
                    },
                    tabs,
                    CellPixels {
                        width: DRAIN_CELL_PX.0,
                        height: DRAIN_CELL_PX.1,
                    },
                    WindowFocus::Focused,
                    window_id,
                    config,
                );
                elapsed = start.elapsed();
                std::hint::black_box(events);
            });
        });
        // No painter consumes this pass, so the unapplied-textures drop check
        // is defused here.
        full_output.drop_without_applying_deltas();

        let replies = self
            .panes
            .iter()
            .flat_map(|pane| pane.reply_rx.try_iter())
            .filter_map(|event| match event {
                InputEvent::Reply(reply) => Some(reply),
                _ => None,
            })
            .collect();
        (elapsed, replies)
    }
}

/// The bytes of one segment of a flood record's id.
const FLOOD_SEGMENT_BYTES: usize = 15;
/// The segments of a flood record's id; the last one tells the records apart.
const FLOOD_SEGMENTS: usize = 8;
/// The record whose state differs between the two flood lists.
const FLOOD_CHANGING_RECORD: usize = MAX_PROGRAM_STATUS_RECORDS / 2;

/// The id of the `index`th flood record: seven segments every record shares,
/// then one of its own, so ids differ only at their very end.
fn flood_id(index: usize) -> Option<ProgramStatusId> {
    let shared = "a".repeat(FLOOD_SEGMENT_BYTES);
    let own = format!("{index:0FLOOD_SEGMENT_BYTES$}");
    let mut id = String::new();
    for _ in 1..FLOOD_SEGMENTS {
        id.push_str(&shared);
        id.push('/');
    }
    id.push_str(&own);
    ProgramStatusId::parse(id.as_bytes())
}

/// A full set of records, all working but for the changing one, which is in
/// `changing`.
fn flood_records(changing: ReportedState) -> Arc<[ProgramStatusEntry]> {
    flood_window(0, changing)
}

/// A full set of records numbered from `first`, all working but for the
/// changing one, which is in `changing`. A window starting one later than
/// another is that other with its first record evicted and one pushed.
fn flood_window(first: usize, changing: ReportedState) -> Arc<[ProgramStatusEntry]> {
    (0..MAX_PROGRAM_STATUS_RECORDS)
        .map(|position| {
            let index = first.saturating_add(position);
            let state = if position == FLOOD_CHANGING_RECORD {
                changing
            } else {
                WORKING
            };
            status_record(flood_id(index), state, u64::try_from(index).unwrap_or(0))
        })
        .collect()
}

/// How many consecutive windows an eviction ring holds.
const FLOOD_EVICTION_WINDOWS: usize = 64;

/// What the next timed drain of an eviction ring needs published first.
enum RingStep {
    /// The next window, one eviction after the one the pane holds.
    Forward(Arc<[ProgramStatusEntry]>),
    /// The ring ran out: the pane goes back to the first window and is looked
    /// at there, off the timed path, and `then` is the window one eviction
    /// after it.
    Restart {
        start: Arc<[ProgramStatusEntry]>,
        then: Arc<[ProgramStatusEntry]>,
    },
}

/// Consecutive windows of a flood, window `k` holding ids `k..k + 256`, handed
/// out in order. Each is the one before with its front record dropped and a new
/// id pushed, which is what the emulator does to a full collection.
struct EvictionRing {
    windows: Vec<Arc<[ProgramStatusEntry]>>,
    /// The window the pane holds.
    position: usize,
}

impl EvictionRing {
    fn new(len: usize) -> Self {
        Self {
            windows: (0..len).map(|first| flood_window(first, WORKING)).collect(),
            position: 0,
        }
    }

    /// The window the pane holds before the first step.
    fn start(&self) -> Option<Arc<[ProgramStatusEntry]>> {
        self.windows.first().map(Arc::clone)
    }

    fn advance(&mut self) -> Option<RingStep> {
        let next = self.position.saturating_add(1);
        if let Some(window) = self.windows.get(next) {
            self.position = next;
            return Some(RingStep::Forward(Arc::clone(window)));
        }
        self.position = 1;
        Some(RingStep::Restart {
            start: Arc::clone(self.windows.first()?),
            then: Arc::clone(self.windows.get(1)?),
        })
    }
}

/// Where a flood fixture's lists come from.
enum FloodSource {
    /// Two lists in turn.
    Alternating(AlternatingRecords),
    /// A ring of forward evictions.
    Evicting(EvictionRing),
}

/// One pane holding the most records a terminal stores, whose records the
/// fixture replaces before each timed drain.
pub struct ProgramStatusFloodFixture {
    tabs: TabManager,
    source: FloodSource,
    /// The window the drain runs for.
    window: DrainWindow,
}

impl ProgramStatusFloodFixture {
    /// Build the window of one tab holding one pane. `window` is the window
    /// the drain runs for.
    ///
    /// `None` if the window cannot be built, which no benchmark can recover
    /// from.
    #[must_use]
    pub fn new(window: DrainWindow) -> Option<Self> {
        Some(Self {
            window,
            tabs: tab_manager_of(1, 1, |id| detached_pane(id).0)?,
            source: FloodSource::Alternating(AlternatingRecords::new(
                flood_records(WORKING),
                flood_records(ReportedState::Done),
            )),
        })
    }

    /// Build the same window, fed the way a full collection changes when a
    /// report with a new id arrives: each list is the one before with its
    /// front record dropped and a new id pushed, so every other record is one
    /// place earlier. No record changes state.
    ///
    /// A ring of 64 consecutive lists is walked forward. The pane starts
    /// primed on the first one. When the ring ends, the pane is put back on
    /// the first list and looked at there, off the timed path, so every timed
    /// drain is exactly one forward eviction and none is a reverse step.
    ///
    /// `None` if the window cannot be built.
    #[must_use]
    pub fn evicting(window: DrainWindow) -> Option<Self> {
        let ring = EvictionRing::new(FLOOD_EVICTION_WINDOWS);
        let mut tabs = tab_manager_of(1, 1, |id| detached_pane(id).0)?;
        publish_first_pane(&tabs, &ring.start()?);
        let _ = timed_program_status_drain(&mut tabs, &silent_notifications(), window);
        Some(Self {
            window,
            tabs,
            source: FloodSource::Evicting(ring),
        })
    }

    /// Publish the next list (untimed), then run the program-status drain and
    /// return how long it took.
    ///
    /// The ids of the 256 records are 127 bytes long and share all but their
    /// last 15. For [`Self::new`] one record's state differs between the two
    /// lists; for [`Self::evicting`] every timed drain follows a forward
    /// eviction. Routing is off and attention is `off`, so the span is the
    /// watch's own work.
    pub fn frame(&mut self) -> Duration {
        let records = match &mut self.source {
            FloodSource::Alternating(lists) => Some(lists.take_next()),
            FloodSource::Evicting(ring) => match ring.advance() {
                Some(RingStep::Forward(next)) => Some(next),
                Some(RingStep::Restart { start, then }) => {
                    publish_first_pane(&self.tabs, &start);
                    let _ = timed_program_status_drain(
                        &mut self.tabs,
                        &silent_notifications(),
                        self.window,
                    );
                    Some(then)
                }
                None => None,
            },
        };
        if let Some(records) = records {
            publish_first_pane(&self.tabs, &records);
        }
        timed_program_status_drain(&mut self.tabs, &silent_notifications(), self.window)
    }
}

/// Make `records` what the first pane of the first tab publishes.
fn publish_first_pane(tabs: &TabManager, records: &Arc<[ProgramStatusEntry]>) {
    if let Some(pane) = tabs
        .iter()
        .next()
        .and_then(|tab| tab.pane_tree.iter_panes().ok())
        .and_then(|panes| panes.into_iter().next())
    {
        publish_records(pane, records);
    }
}

#[cfg(test)]
mod tests {
    //! Each timed method must return exactly what the real code returns for
    //! the same state, so the seam cannot drift from production.
    use super::*;
    use crate::gui::chrome_damage::{ChromeLayoutSample, PasswordIndicator, TabBarSample};
    use crate::gui::pane_grid::tab_pane_grids;
    use crate::gui::test_support::gui_with_windows;
    use freminal_windowing::{App, PointerMotionPositions, WindowId};

    const SHAPE: WindowShape = WindowShape {
        tabs: 4,
        panes_in_active_tab: 3,
        width: 1200.0,
        height: 800.0,
    };

    /// Window 1, sending no system notification.
    fn drain_window() -> DrainWindow {
        DrainWindow {
            window_id: WindowId::for_test(1),
            system: PlainSink::nowhere,
        }
    }

    fn fixture() -> WindowFixture {
        WindowFixture::new(SHAPE).expect("the bundled font loads")
    }

    #[test]
    fn the_pointer_gate_counts_the_hover_reach_below_the_bar_as_chrome() {
        let fixture = fixture();
        let at = |y: f32| PointerPx { x: 100.0, y };
        let just_below = TAB_BAR_HEIGHT + 3.0;
        assert!(
            fixture.pointer_needs_repaint(Some(at(just_below + 1.0)), at(just_below)),
            "within egui's reach of the bar the pointer still hovers it"
        );
        assert!(
            !fixture
                .pointer_needs_repaint(Some(at(TAB_BAR_HEIGHT + 40.0)), at(TAB_BAR_HEIGHT + 43.0)),
            "beyond it the pointer is over the terminal"
        );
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
                PasswordIndicator::from_config(fixture.config.security.password_indicator),
                &fixture.status_look,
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

    /// The first pane's published records and whether its watch has looked at
    /// exactly that list.
    fn first_pane_records(tabs: &TabManager) -> (Arc<[ProgramStatusEntry]>, bool) {
        let panes = tabs
            .iter()
            .next()
            .expect("a tab")
            .pane_tree
            .iter_panes()
            .expect("the tree has panes");
        let pane = panes[0];
        let list = Arc::clone(&pane.arc_swap.load().program_status);
        let looked = pane.view_state.program_status_watch.has_seen(&list);
        (list, looked)
    }

    /// Every timed call publishes a list the pane's watch has not seen and
    /// then looks at it, so the span is always a real change.
    #[test]
    fn each_changing_program_status_frame_is_a_real_change_that_is_looked_at() {
        let mut fixture = DrainFixture::new(4, 4, drain_window()).expect("the window builds");
        let mut lists = Vec::new();
        for _ in 0..3 {
            let _ = fixture.program_status_one_change_frame();
            let (list, looked) = first_pane_records(&fixture.tabs);
            assert!(looked, "the drain looked at the list it was handed");
            lists.push(list);
        }
        assert!(!Arc::ptr_eq(&lists[0], &lists[1]));
        assert!(!Arc::ptr_eq(&lists[1], &lists[2]));
    }

    /// The flood lists hold the most records a terminal stores, with valid
    /// ids of 127 bytes that differ only in their last segment, and they
    /// differ in one record's state.
    #[test]
    fn the_flood_lists_are_full_with_long_ids_sharing_a_prefix() {
        let working = flood_records(WORKING);
        let done = flood_records(ReportedState::Done);
        assert_eq!(working.len(), MAX_PROGRAM_STATUS_RECORDS);
        assert_eq!(done.len(), MAX_PROGRAM_STATUS_RECORDS);

        let ids: Vec<&str> = working
            .iter()
            .map(|entry| entry.id.as_ref().expect("every id parses").as_str())
            .collect();
        assert!(ids.iter().all(|id| id.len() == 127));
        let prefix_len = 127 - FLOOD_SEGMENT_BYTES;
        assert!(
            ids.iter()
                .all(|id| id[..prefix_len] == ids[0][..prefix_len])
        );

        let differing = working
            .iter()
            .zip(done.iter())
            .filter(|(a, b)| a.state != b.state)
            .count();
        assert_eq!(differing, 1);
    }

    /// The number the id of a flood record ends in.
    fn flood_number(entry: &ProgramStatusEntry) -> usize {
        let id = entry.id.as_ref().expect("every id parses").as_str();
        id[id.len() - FLOOD_SEGMENT_BYTES..]
            .parse()
            .expect("the last segment is a number")
    }

    /// Consecutive windows are the same collection one eviction apart: the
    /// next holds the previous one's records from its second on, then one new
    /// id.
    #[test]
    fn the_evicting_windows_are_shifted_by_one() {
        let first = flood_window(0, WORKING);
        let second = flood_window(1, WORKING);
        assert_eq!(first.len(), MAX_PROGRAM_STATUS_RECORDS);
        assert_eq!(second.len(), MAX_PROGRAM_STATUS_RECORDS);
        assert!(
            first
                .iter()
                .skip(1)
                .zip(second.iter())
                .all(|(a, b)| a.id == b.id)
        );
        assert_ne!(first[0].id, second[0].id);
        assert!(first.iter().all(|a| a.id != second[255].id));
    }

    /// Every timed drain of the evicting fixture is one forward eviction from
    /// the list the pane held: the lists published run 1, 2, ... up to the end
    /// of the ring, and the ring then restarts from 1 after the pane was put
    /// back on 0 off the timed path.
    #[test]
    fn the_evicting_fixture_only_ever_steps_forward_by_one() {
        let mut fixture =
            ProgramStatusFloodFixture::evicting(drain_window()).expect("the window builds");
        let (primed, looked) = first_pane_records(&fixture.tabs);
        assert!(looked, "the pane is primed on the first window");
        assert_eq!(flood_number(&primed[0]), 0);

        let mut published = Vec::new();
        for _ in 0..(2 * FLOOD_EVICTION_WINDOWS) {
            let _ = fixture.frame();
            let (list, looked) = first_pane_records(&fixture.tabs);
            assert!(looked);
            published.push(flood_number(&list[0]));
        }
        let expected: Vec<usize> = (1..FLOOD_EVICTION_WINDOWS)
            .chain(1..FLOOD_EVICTION_WINDOWS)
            .chain(1..3)
            .take(2 * FLOOD_EVICTION_WINDOWS)
            .collect();
        assert_eq!(published, expected);
    }

    /// The steady fixture has looked at every pane before the first timed
    /// call, so no timed call observes anything.
    #[test]
    fn the_steady_program_status_frame_observes_nothing_from_the_first_call() {
        let mut fixture = DrainFixture::new(4, 4, drain_window()).expect("the window builds");
        let all_seen = |fixture: &DrainFixture| {
            fixture.tabs.iter().all(|tab| {
                tab.pane_tree
                    .iter_panes()
                    .expect("the tree has panes")
                    .into_iter()
                    .all(|pane| {
                        let list = Arc::clone(&pane.arc_swap.load().program_status);
                        pane.view_state.program_status_watch.has_seen(&list)
                    })
            })
        };
        assert!(all_seen(&fixture), "construction primes every watch");
        let _ = fixture.program_status_frame();
        assert!(all_seen(&fixture));
    }

    #[test]
    fn the_flood_fixture_looks_at_each_list_it_publishes() {
        let mut fixture =
            ProgramStatusFloodFixture::new(drain_window()).expect("the window builds");
        for _ in 0..3 {
            let _ = fixture.frame();
            let (list, looked) = first_pane_records(&fixture.tabs);
            assert!(looked);
            assert_eq!(list.len(), MAX_PROGRAM_STATUS_RECORDS);
        }
    }

    const HIDDEN_SHAPE: HiddenSizingShape = HiddenSizingShape {
        tabs: 5,
        panes_per_tab: 4,
    };

    fn hidden_fixture() -> HiddenSizingFixture {
        HiddenSizingFixture::new(HIDDEN_SHAPE).expect("the window builds")
    }

    /// Every pane of every hidden tab.
    fn hidden_panes(fixture: &HiddenSizingFixture) -> Vec<&Pane> {
        fixture
            .tabs
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != fixture.tabs.active_index())
            .flat_map(|(_, tab)| tab.pane_tree.iter_panes().expect("the tree has panes"))
            .collect()
    }

    /// The grid `pane` was last sent and the grid its snapshot reports.
    fn sent_and_observed(pane: &Pane) -> ((usize, usize), (usize, usize)) {
        let snapshot = pane.arc_swap.load();
        (
            pane.view_state.last_sent_size,
            (snapshot.term_width, snapshot.term_height),
        )
    }

    /// What the real grid functions give every hidden pane at the fixture's
    /// current width.
    fn expected_hidden_grids(fixture: &HiddenSizingFixture) -> Vec<(PaneId, (usize, usize))> {
        let central = HiddenSizingFixture::central_rect(fixture.width);
        fixture
            .tabs
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != fixture.tabs.active_index())
            .flat_map(|(_, tab)| {
                tab_pane_grids(tab, central, &HiddenSizingFixture::metrics())
                    .into_iter()
                    .map(|(id, grid)| (id, (grid.cols, grid.rows)))
            })
            .collect()
    }

    /// The drag the benchmark times does what the real behaviour is: every
    /// hidden pane is sent exactly one resize, to the final grid, and the
    /// queue is empty afterwards. A second drag goes the other way and does
    /// the same, so a repeated timed operation always has work to do.
    #[test]
    fn a_simulated_drag_resizes_every_hidden_pane_once_to_the_final_grid() {
        let mut fixture = hidden_fixture();
        let hidden = hidden_panes(&fixture).len();
        assert_eq!(hidden, 16, "four hidden tabs of four panes");
        assert!(
            fixture.channels.iter().all(|channel| channel.resizes == 0),
            "construction leaves the counts at zero"
        );

        for expected_width in [HIDDEN_WIDE_WIDTH, HIDDEN_NARROW_WIDTH, HIDDEN_WIDE_WIDTH] {
            let before = expected_hidden_grids(&fixture);
            let outcome = fixture.drag().expect("the queue drains");
            assert!((fixture.width - expected_width).abs() < f32::EPSILON);
            let after = expected_hidden_grids(&fixture);
            assert!(
                before
                    .iter()
                    .zip(&after)
                    .all(|((_, from), (_, to))| from != to),
                "every drag moves every hidden grid, so there is work to do"
            );

            assert_eq!(outcome.resizes, hidden, "one resize per hidden pane");
            for channel in &fixture.channels {
                let on_active_tab = fixture
                    .tabs
                    .active_tab()
                    .pane_tree
                    .find(channel.pane)
                    .is_some();
                let expected = usize::from(!on_active_tab);
                assert_eq!(
                    channel.resizes, expected,
                    "pane {} received {} resizes",
                    channel.pane, channel.resizes
                );
            }
            for (id, grid) in after {
                let pane = fixture
                    .tabs
                    .iter()
                    .find_map(|tab| tab.pane_tree.find(id))
                    .expect("the pane exists");
                assert_eq!(
                    sent_and_observed(pane),
                    (grid, grid),
                    "pane {id} ends at the final grid, sent and observed"
                );
            }
            assert!(
                fixture.steady_frame().is_none(),
                "the scheduler is idle: nothing waiting, nothing in flight"
            );
            assert_eq!(fixture.complete_dispatched(), 0);
            fixture.reset_counts();
        }
    }

    /// A frame in which nothing changed sends nothing and asks for no wake-up,
    /// which is what makes it the every-frame cost.
    #[test]
    fn a_steady_hidden_sizing_frame_sends_nothing_and_asks_for_no_wake() {
        let mut fixture = hidden_fixture();

        for _ in 0..3 {
            assert!(fixture.steady_frame().is_none());
            assert_eq!(fixture.complete_dispatched(), 0);
        }
    }

    /// Every `ReflowApplied` read off every pane's input channel.
    fn reflow_acknowledgements(fixture: &HiddenSizingFixture) -> usize {
        fixture
            .channels
            .iter()
            .flat_map(|channel| channel.input_rx.try_iter())
            .filter(|event| matches!(event, InputEvent::ReflowApplied(_)))
            .count()
    }

    /// With nothing reflowed the timed pass sends nothing, which is what makes
    /// it the every-frame cost; a pane whose snapshot publishes a reflow is
    /// acknowledged exactly once, hidden tab or not.
    #[test]
    fn a_follow_reflows_frame_acknowledges_only_panes_that_were_reflowed() {
        let mut fixture = hidden_fixture();

        assert_eq!(fixture.follow_reflows_frame(), 0);
        assert_eq!(reflow_acknowledgements(&fixture), 0);

        let hidden = fixture
            .tabs
            .iter()
            .enumerate()
            .find(|(index, _)| *index != fixture.tabs.active_index())
            .and_then(|(_, tab)| tab.pane_tree.iter_panes().ok())
            .and_then(|panes| panes.into_iter().next())
            .expect("a hidden tab has a pane");
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.reflow_latest = freminal_terminal_emulator::ReflowGeneration::ZERO.next();
        hidden.arc_swap.store(Arc::new(snapshot));

        assert_eq!(fixture.follow_reflows_frame(), 1);
        assert_eq!(reflow_acknowledgements(&fixture), 1);

        assert_eq!(fixture.follow_reflows_frame(), 0);
        assert_eq!(reflow_acknowledgements(&fixture), 0);
    }

    #[test]
    fn the_hidden_sizing_window_has_the_requested_tabs_and_panes() {
        let fixture = hidden_fixture();

        assert_eq!(fixture.tabs.tab_count(), 5);
        assert_eq!(fixture.tabs.active_index(), 0);
        assert_eq!(fixture.channels.len(), 20);
        assert!(
            fixture
                .tabs
                .iter()
                .all(|tab| tab.pane_tree.pane_count().expect("the tree has panes") == 4)
        );
    }

    #[test]
    fn the_active_grid_computation_covers_every_cell_of_the_active_tab() {
        let fixture = hidden_fixture();
        let central = HiddenSizingFixture::central_rect(fixture.width);
        let expected: usize = tab_pane_grids(
            fixture.tabs.active_tab(),
            central,
            &HiddenSizingFixture::metrics(),
        )
        .into_iter()
        .map(|(_, grid)| grid.cols * grid.rows)
        .sum();

        assert_eq!(fixture.active_grid_cells(), expected);
        assert!(expected > 0);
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

    fn drain_fixture() -> DrainFixture {
        DrainFixture::new(2, 2, drain_window()).expect("the window builds")
    }

    /// One queued size report per pane of a 2x2 window yields exactly one
    /// window-size reply per pane, so the timed drain does real work; and the
    /// drain releases every command it admitted.
    #[test]
    fn a_drain_frame_with_one_report_per_pane_answers_every_pane() {
        let mut fixture = drain_fixture();
        let (_, replies) = fixture.run_frame(WindowId::for_test(1), 1);

        assert_eq!(replies.len(), 4, "{replies:?}");
        assert!(
            replies
                .iter()
                .all(|reply| matches!(reply, GuiReply::WindowSizePixels { .. })),
            "{replies:?}"
        );
        for pane in &fixture.panes {
            assert_eq!(
                pane.budget
                    .reports
                    .load(std::sync::atomic::Ordering::Relaxed),
                0
            );
        }
    }

    /// With nothing queued the drain answers nothing, and a second frame after
    /// a busy one starts from empty channels: nothing accumulates.
    #[test]
    fn a_drain_frame_with_nothing_queued_answers_nothing() {
        let mut fixture = drain_fixture();
        let id = WindowId::for_test(1);

        assert_eq!(fixture.run_frame(id, 0).1.len(), 0);
        assert_eq!(fixture.run_frame(id, 1).1.len(), 4);
        assert_eq!(fixture.run_frame(id, 0).1.len(), 0);
        assert_eq!(fixture.run_frame(id, 3).1.len(), 12);
    }

    #[test]
    fn the_drain_window_has_the_requested_tabs_and_panes() {
        let fixture = drain_fixture();

        assert_eq!(fixture.tabs.tab_count(), 2);
        assert_eq!(fixture.tabs.active_index(), 0);
        assert_eq!(fixture.panes.len(), 4);
    }

    /// The titles of the active tab's panes, in layout order.
    fn active_tab_titles(fixture: &WindowFixture) -> Vec<String> {
        fixture
            .pane_layout
            .iter()
            .map(|(id, _)| {
                fixture
                    .win
                    .tabs
                    .active_tab()
                    .pane_tree
                    .find(*id)
                    .expect("the pane exists")
                    .title
                    .clone()
            })
            .collect()
    }

    #[test]
    fn an_unchanged_window_decides_no_frame_damage() {
        let mut fixture = fixture();

        for _ in 0..3 {
            let damage = fixture.decide_pane_frame();
            assert!(
                matches!(damage, freminal_windowing::FrameDamage::None),
                "{damage:?}"
            );
        }
    }

    #[test]
    fn swapping_the_inactive_title_changes_only_the_last_pane_and_swaps_back() {
        let mut fixture = fixture();
        let before = active_tab_titles(&fixture);
        let last = before.len() - 1;
        assert_ne!(
            fixture.pane_layout[last].0,
            fixture.win.tabs.active_tab().active_pane
        );

        fixture.swap_inactive_pane_title();
        let swapped = active_tab_titles(&fixture);
        assert_eq!(swapped[..last], before[..last]);
        assert_ne!(swapped[last], before[last]);
        assert_eq!(swapped[last].len(), before[last].len());

        fixture.swap_inactive_pane_title();
        assert_eq!(active_tab_titles(&fixture), before);
    }

    #[test]
    fn long_titles_fill_the_cap_and_swap_for_every_pane() {
        for kind in [LongTitle::Printable, LongTitle::Invisible] {
            let mut fixture = fixture();
            fixture.give_long_titles(kind);
            let first = active_tab_titles(&fixture);
            fixture.swap_long_titles();
            let second = active_tab_titles(&fixture);

            assert_eq!(first.len(), 3);
            for (before, after) in first.iter().zip(&second) {
                assert_eq!((before.len(), after.len()), (4096, 4096), "{kind:?}");
                assert_ne!(before, after, "{kind:?}");
            }
            let removed = |titles: &[String]| {
                titles.iter().all(|title| {
                    crate::gui::program_status_badge::sanitize_for_display(title).is_empty()
                })
            };
            assert_eq!(removed(&first), kind == LongTitle::Invisible);
            assert_eq!(removed(&second), kind == LongTitle::Invisible);
            fixture.swap_long_titles();
            assert_eq!(active_tab_titles(&fixture), first);
        }
    }

    #[test]
    fn blank_titles_leave_every_bar_showing_its_folder() {
        let mut fixture = fixture();
        fixture.give_blank_titles_and_folders();
        let _ = fixture.decide_pane_frame();

        let shown: Vec<&str> = fixture
            .win
            .pane_title_bars
            .bars()
            .map(|(_, _, text)| text)
            .collect();
        assert_eq!(shown, ["projects", "projects", "projects"]);
        assert!(matches!(
            fixture.decide_pane_frame(),
            freminal_windowing::FrameDamage::None
        ));
    }

    /// What the bars of the active tab's panes say, after one frame.
    fn bar_texts(fixture: &WindowFixture) -> Vec<String> {
        fixture
            .win
            .pane_title_bars
            .bars()
            .map(|(_, _, text)| text.to_owned())
            .collect()
    }

    /// Each kind of folder is shown by every bar as claimed, a frame with
    /// nothing changed damages nothing, and one after the folders changed
    /// damages every bar.
    #[test]
    fn folders_are_shown_by_every_bar_and_redrawn_when_they_change() {
        for kind in [FolderPath::Short, FolderPath::Long, FolderPath::Dearest] {
            let mut fixture = fixture();
            fixture.give_folders(kind);
            let _ = fixture.decide_pane_frame();
            assert!(matches!(
                fixture.decide_pane_frame(),
                freminal_windowing::FrameDamage::None
            ));
            let first = bar_texts(&fixture);

            fixture.swap_folders();
            let damage = fixture.decide_pane_frame();
            assert!(
                matches!(&damage, freminal_windowing::FrameDamage::Partial(rects) if rects.len() == 3),
                "{kind:?}: {damage:?}"
            );
            let second = bar_texts(&fixture);

            assert_eq!(first.len(), 3);
            for (before, after) in first.iter().zip(&second) {
                match kind {
                    FolderPath::Short => {
                        assert_eq!((before.as_str(), after.as_str()), ("projects", "scripts"));
                    }
                    FolderPath::Long => {
                        assert!(before.starts_with("axx") && before.ends_with('…'));
                        assert!(after.starts_with("bxx") && after.ends_with('…'));
                    }
                    FolderPath::Dearest => {
                        assert_eq!((before.as_str(), after.as_str()), ("Terminal", "Terminal"));
                    }
                }
            }
            fixture.swap_folders();
            let _ = fixture.decide_pane_frame();
            assert_eq!(bar_texts(&fixture), first);
        }
    }

    #[test]
    fn folder_paths_are_as_long_as_claimed_and_name_what_is_claimed() {
        for kind in [FolderPath::Long, FolderPath::Dearest] {
            let (first, second) = kind.pair();
            assert_eq!((first.len(), second.len()), (4096, 4096), "{kind:?}");
            assert_ne!(first, second, "{kind:?}");
        }
        let (long, _) = FolderPath::Long.pair();
        assert_eq!(long.chars().skip(1).count(), 4095);
        let (dearest, _) = FolderPath::Dearest.pair();
        assert!(dearest.starts_with("C:\\\u{AD}"));
        assert_eq!(dearest.trim_end_matches('\\').chars().count(), 3 + 600);
    }

    #[test]
    fn swapping_the_inactive_title_leaves_a_one_pane_window_alone() {
        let mut fixture = WindowFixture::new(WindowShape {
            panes_in_active_tab: 1,
            ..SHAPE
        })
        .expect("the bundled font loads");
        let before = active_tab_titles(&fixture);

        fixture.swap_inactive_pane_title();

        assert_eq!(active_tab_titles(&fixture), before);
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
