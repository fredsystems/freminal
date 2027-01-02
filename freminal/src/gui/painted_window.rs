// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A window painted into an offscreen framebuffer, for the pixel tests.
//!
//! Each frame is drawn through the real panel, pane widget, post-processing
//! callbacks and damage decision, painted by the real frame painter and read
//! back. `App::update` itself needs an event loop, so the order of the calls
//! it makes is repeated here (by [`Painted::frame`]); what it passes them is
//! not covered.
//!
//! The window has no menu bar, and no tab bar unless one is asked for.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex, PoisonError};

use freminal_common::buffer_states::tchar::TChar;
use freminal_common::colors::{ColorPalette, DynamicColorOverrides, ResolvedColors};
use freminal_common::config::{PaneTitleBar, TabBarPosition};
use freminal_common::gui_theme::GuiTheme;
use freminal_common::themes::{CATPPUCCIN_MOCHA, ThemePalette};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::frame_paint_harness::{
    HarnessDriver, HarnessError, HarnessFrameResult, PartialPresentSupport,
};
use freminal_windowing::{FrameDamage, FrameSignals, PresentRegion};

use crate::gui::app_impl::{FrameDamageInputs, stage_frame_damage};
use crate::gui::geometry_interop;
use crate::gui::live_window::{Live, PaneStage, draw_panes};
use crate::gui::pane_grid::{PaneGridMetrics, pane_rects, tab_pane_layout};
use crate::gui::pane_surround::visible_cells;
use crate::gui::panes::PaneId;
use crate::gui::program_status_watch::refresh_program_status;
use crate::gui::renderer::gpu::WindowFill;
use crate::gui::rendering::update_egui_theme;
use crate::gui::tab_bar_bench::sample_tab_bar;
use crate::gui::terminal::{FreminalTerminalWidget, new_render_state};
use crate::gui::test_support::ShowHarness;
use crate::gui::window_overlay::{KeyboardOwner, TerminalHold};
use crate::gui::window_post_pass;

pub(super) const WIDTH: u32 = 640;
pub(super) const HEIGHT: u32 = 400;
/// The margin egui's panel leaves around the panes.
pub(super) const MARGIN: u32 = 8;
/// The command-block gutter, left of each pane's cells.
pub(super) const GUTTER: f32 = 8.0;

/// Whether the frame is the window's first, which presents everything.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Present {
    Everything,
    WhatChanged,
}

/// One window in the Mocha theme, painted frame by frame.
pub(super) struct Painted {
    pub(super) live: Live,
    driver: HarnessDriver,
    present_region: Arc<Mutex<PresentRegion>>,
    opacity: f32,
    pub(super) title_bars: PaneTitleBar,
    /// Where the tab bar is drawn, if it is.
    tab_bar: Option<TabBarPosition>,
    /// The area the panes had in the last frame.
    terminal_area: egui::Rect,
}

impl Painted {
    /// `None` when there is no GL context to paint with, unless the
    /// environment has promised one.
    pub(super) fn new(mut live: Live, opacity: f32) -> Option<Self> {
        let mut driver =
            match HarnessDriver::new(WIDTH, HEIGHT, PartialPresentSupport::Supported, 1) {
                Ok(driver) => driver,
                Err(HarnessError::NoContext(e)) => {
                    let promised = std::env::var("FREMINAL_REQUIRE_GL")
                        .is_ok_and(|value| value != "0" && !value.is_empty());
                    assert!(!promised, "FREMINAL_REQUIRE_GL is set, but: {e}");
                    eprintln!("SKIP: no GL context ({e})");
                    return None;
                }
                Err(e) => panic!("{e}"),
            };
        let present_region = Arc::default();
        driver.publish_present_region_to(Arc::clone(&present_region));
        if opacity < 1.0 {
            driver.set_clear_color([0.0; 4]);
        }
        // The fonts a widget draws with belong to the context it was made in.
        live.win.terminal_widget = FreminalTerminalWidget::new_for_tests(
            driver.context(),
            &live.gui.config,
            crate::gui::font_fallback_index::FallbackIndexHandle::empty(),
        )
        .expect("the bundled fonts load");
        update_egui_theme(
            driver.context(),
            &CATPPUCCIN_MOCHA,
            opacity,
            &GuiTheme::default(),
        );
        Some(Self {
            live,
            driver,
            present_region,
            opacity,
            title_bars: PaneTitleBar::Never,
            tab_bar: None,
            terminal_area: egui::Rect::NOTHING,
        })
    }

    /// Paint subsequent frames at `scale` physical pixels per logical point.
    pub(super) const fn set_scale(&mut self, scale: f32) {
        self.driver.set_scale_factor(scale);
    }

    /// Draw the app's tab bar from the next frame on.
    pub(super) const fn show_tab_bar(&mut self, position: TabBarPosition) {
        self.live.gui.config.tabs.position = position;
        self.tab_bar = Some(position);
    }

    /// Queue `source` as the window's user shader, and have the panes draw
    /// through the window's post renderer, as the app's panes do.
    pub(super) fn set_shader(&mut self, source: &str) {
        let panes = self.panes();
        let holders = Arc::strong_count(&self.live.win.window_post);
        for &id in &panes {
            let state = new_render_state(Arc::clone(&self.live.win.window_post));
            self.live.pane_mut(id).render_state = state;
        }
        assert_eq!(
            Arc::strong_count(&self.live.win.window_post),
            holders + panes.len(),
            "premise: every pane shares the window's post renderer"
        );
        self.live
            .win
            .window_post
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .pending_shader = Some(Some(source.to_owned()));
    }

    pub(super) fn panes(&self) -> Vec<PaneId> {
        let area = geometry_interop::rect_from_egui(egui::Rect::EVERYTHING);
        tab_pane_layout(self.live.win.tabs.active_tab(), area)
            .panes
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    /// The area the panes had in the last frame.
    pub(super) const fn terminal_area(&self) -> egui::Rect {
        self.terminal_area
    }

    /// What each pane's terminal had to draw into in the last frame.
    pub(super) fn pane_contents(&self) -> Vec<(PaneId, egui::Rect)> {
        let central = geometry_interop::rect_from_egui(self.terminal_area);
        let layout = tab_pane_layout(self.live.win.tabs.active_tab(), central);
        let metrics = self.metrics();
        layout
            .panes
            .into_iter()
            .map(|(id, rect)| {
                let content = pane_rects(rect, central, layout.borders, &metrics).content;
                (id, geometry_interop::rect_to_egui(content))
            })
            .collect()
    }

    fn metrics(&self) -> PaneGridMetrics {
        let (cell_width, cell_height) = self.live.win.terminal_widget.cell_size();
        // The widget measures cells in physical pixels.
        let scale = self.driver.context().pixels_per_point();
        PaneGridMetrics {
            logical_char_w: f32::from(u16::try_from(cell_width).unwrap()) / scale,
            logical_char_h: f32::from(u16::try_from(cell_height).unwrap()) / scale,
            gutter_inset_logical: GUTTER,
            pane_title_bar: self.title_bars,
        }
    }

    pub(super) fn publish(&mut self, pane: PaneId, snapshot: TerminalSnapshot) {
        self.live.pane_mut(pane).arc_swap.store(Arc::new(snapshot));
    }

    pub(super) fn frame(&mut self, present: Present) -> HarnessFrameResult {
        let metrics = self.metrics();
        let Self {
            live,
            driver,
            present_region,
            opacity,
            tab_bar,
            terminal_area,
            ..
        } = self;
        let window_fill = WindowFill {
            color: CATPPUCCIN_MOCHA.background,
            opacity: *opacity,
        };
        let Live { gui, win, .. } = live;
        let active = win.tabs.active_tab().active_pane;
        let mut results = driver.run_frames(vec![Box::new(|ctx, _gl| {
            let mut root = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("root"),
                egui::UiBuilder::default(),
            );
            if let Some(position) = *tab_bar {
                let status_look = refresh_program_status(&mut win.tabs);
                let sampled = sample_tab_bar(gui, win, &status_look);
                let panel = match position {
                    TabBarPosition::Top => egui::Panel::top("tab_bar"),
                    TabBarPosition::Bottom => egui::Panel::bottom("tab_bar"),
                };
                let frame = gui.tab_geometry().panel_frame(&ctx.global_style());
                panel.frame(frame).show(&mut root, |ui| {
                    let _ = gui.show_tab_bar(win, ui, &status_look, sampled);
                });
            }
            let stage = PaneStage {
                panel: root.available_rect_before_wrap(),
                window_fill,
                metrics,
                present: Arc::clone(present_region),
            };
            let mut central = egui::Rect::NOTHING;
            egui::CentralPanel::default().show(&mut root, |ui| {
                central = ui.available_rect_before_wrap();
                let keyboard = KeyboardOwner::Terminal(active);
                window_post_pass::before_panes(ui.painter(), central, &win.window_post);
                draw_panes(ui, gui, win, keyboard, TerminalHold::Free, &stage);
                let shown: Vec<_> = tab_pane_layout(
                    win.tabs.active_tab(),
                    geometry_interop::rect_from_egui(central),
                )
                .panes
                .into_iter()
                .map(|(id, rect)| (id, geometry_interop::rect_to_egui(rect)))
                .collect();
                win.pane_surrounds.clear_cells_under_shader(
                    ui.painter(),
                    &win.window_post,
                    visible_cells(win.tabs.active_tab(), &shown),
                );
                let _ = window_post_pass::after_panes(
                    ui.painter(),
                    central,
                    &win.window_post,
                    ui.input(|i| i.stable_dt),
                );
            });
            *terminal_area = central;
            let layout: Vec<_> = tab_pane_layout(
                win.tabs.active_tab(),
                geometry_interop::rect_from_egui(central),
            )
            .panes
            .into_iter()
            .map(|(id, rect)| (id, geometry_interop::rect_to_egui(rect)))
            .collect();
            let inputs = FrameDamageInputs {
                ui_overlay_open: false,
                active_pane_changed: false,
                border_drag_active: false,
            };
            let (damage, _) = stage_frame_damage(win, ctx, &layout, active, &inputs, &gui.toasts);
            FrameSignals {
                frame_damage: match present {
                    Present::Everything => FrameDamage::Full,
                    Present::WhatChanged => damage,
                },
                band_range: 0..0,
                terminal_requested_delay: None,
            }
        })]);
        results.remove(0)
    }
}

/// An empty screen whose program printed `output`.
pub(super) fn screen(output: &[u8]) -> TerminalSnapshot {
    // The cursor is hidden so that the pane is one colour.
    let mut bytes = b"\x1b[?25l".to_vec();
    bytes.extend_from_slice(output);
    let snapshot = ShowHarness::new().feed(&bytes);
    assert!(
        snapshot
            .visible_chars
            .iter()
            .all(|c| matches!(c, TChar::Space | TChar::NewLine)),
        "premise: nothing is drawn but the background"
    );
    snapshot
}

/// `snapshot` as a pane whose preset gives it `theme` publishes it.
pub(super) fn themed(
    mut snapshot: TerminalSnapshot,
    theme: &'static ThemePalette,
) -> TerminalSnapshot {
    snapshot.theme = theme.into();
    snapshot.resolved_colors = Arc::new(ResolvedColors::resolve(
        theme,
        &ColorPalette::default(),
        &DynamicColorOverrides::default(),
    ));
    snapshot
}

/// An empty screen of a pane whose preset gives it `theme`.
pub(super) fn preset(theme: &'static ThemePalette) -> TerminalSnapshot {
    themed(screen(b""), theme)
}
