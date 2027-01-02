// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The pixels around the panes, as a window paints them.
//!
//! Each frame is drawn through the real panel, pane widget and damage decision
//! and painted by the real frame painter into an offscreen framebuffer, which
//! is then read back. `App::update` itself needs an event loop, so the order of
//! the calls it makes is repeated here (by [`draw_panes`]); what it passes them
//! is not covered.
//!
//! The window has no menu bar or tab bar, so its panel is the whole frame.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use freminal_common::buffer_states::tchar::TChar;
use freminal_common::colors::{ColorPalette, DynamicColorOverrides, ResolvedColors};
use freminal_common::config::PaneTitleBar;
use freminal_common::gui_theme::GuiTheme;
use freminal_common::themes::{CATPPUCCIN_MOCHA, DRACULA, NORD, ThemePalette};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::frame_paint_harness::{
    HarnessDriver, HarnessError, HarnessFrameResult, PartialPresentDecision, PartialPresentSupport,
};
use freminal_windowing::{FrameDamage, FrameSignals, PresentRegion};

use crate::gui::app_impl::{FrameDamageInputs, stage_frame_damage};
use crate::gui::geometry_interop;
use crate::gui::live_window::{Live, PaneStage, draw_panes};
use crate::gui::pane_grid::{PaneGridMetrics, tab_pane_layout};
use crate::gui::panes::{PaneId, SplitDirection};
use crate::gui::renderer::gpu::WindowFill;
use crate::gui::rendering::update_egui_theme;
use crate::gui::terminal::FreminalTerminalWidget;
use crate::gui::test_support::ShowHarness;
use crate::gui::window_overlay::{KeyboardOwner, TerminalHold};

const WIDTH: u32 = 640;
const HEIGHT: u32 = 400;
/// The margin egui's panel leaves around the panes.
const MARGIN: u32 = 8;
/// The command-block gutter, left of each pane's cells.
const GUTTER: f32 = 8.0;

/// Whether the frame is the window's first, which presents everything.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Present {
    Everything,
    WhatChanged,
}

/// One window in the Mocha theme, painted frame by frame.
struct Painted {
    live: Live,
    driver: HarnessDriver,
    present_region: Arc<Mutex<PresentRegion>>,
    opacity: f32,
    title_bars: PaneTitleBar,
}

impl Painted {
    /// `None` when there is no GL context to paint with, unless the
    /// environment has promised one.
    fn new(mut live: Live, opacity: f32) -> Option<Self> {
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
        })
    }

    fn panes(&self) -> Vec<PaneId> {
        let area = geometry_interop::rect_from_egui(egui::Rect::EVERYTHING);
        tab_pane_layout(self.live.win.tabs.active_tab(), area)
            .panes
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    fn publish(&mut self, pane: PaneId, snapshot: TerminalSnapshot) {
        self.live.pane_mut(pane).arc_swap.store(Arc::new(snapshot));
    }

    fn frame(&mut self, present: Present) -> HarnessFrameResult {
        let Self {
            live,
            driver,
            present_region,
            opacity,
            title_bars,
        } = self;
        let window_fill = WindowFill {
            color: CATPPUCCIN_MOCHA.background,
            opacity: *opacity,
        };
        let Live { gui, win, .. } = live;
        let (cell_width, cell_height) = win.terminal_widget.cell_size();
        let active = win.tabs.active_tab().active_pane;
        let mut results = driver.run_frames(vec![Box::new(|ctx, _gl| {
            let mut root = egui::Ui::new(
                ctx.clone(),
                egui::Id::unique("root"),
                egui::UiBuilder::default(),
            );
            let stage = PaneStage {
                panel: root.available_rect_before_wrap(),
                window_fill,
                metrics: PaneGridMetrics {
                    logical_char_w: f32::from(u16::try_from(cell_width).unwrap()),
                    logical_char_h: f32::from(u16::try_from(cell_height).unwrap()),
                    gutter_inset_logical: GUTTER,
                    pane_title_bar: *title_bars,
                },
                present: Arc::clone(present_region),
            };
            let mut central = egui::Rect::NOTHING;
            egui::CentralPanel::default().show(&mut root, |ui| {
                central = ui.available_rect_before_wrap();
                let keyboard = KeyboardOwner::Terminal(active);
                draw_panes(ui, gui, win, keyboard, TerminalHold::Free, &stage);
            });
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
fn screen(output: &[u8]) -> TerminalSnapshot {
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
fn themed(mut snapshot: TerminalSnapshot, theme: &'static ThemePalette) -> TerminalSnapshot {
    snapshot.theme = theme.into();
    snapshot.resolved_colors = Arc::new(ResolvedColors::resolve(
        theme,
        &ColorPalette::default(),
        &DynamicColorOverrides::default(),
    ));
    snapshot
}

/// An empty screen of a pane whose preset gives it `theme`.
fn preset(theme: &'static ThemePalette) -> TerminalSnapshot {
    themed(screen(b""), theme)
}

const fn opaque((r, g, b): (u8, u8, u8)) -> [u8; 4] {
    [r, g, b, 255]
}

/// Assert that every pixel of the columns `xs` and rows `ys` is `expected`.
#[track_caller]
fn assert_all(
    frame: &HarnessFrameResult,
    xs: std::ops::Range<u32>,
    ys: std::ops::Range<u32>,
    expected: [u8; 4],
) {
    for y in ys {
        for x in xs.clone() {
            assert_eq!(
                frame.readback.pixel(x, y),
                Some(expected),
                "the pixel at ({x}, {y})"
            );
        }
    }
}

/// Whether anything but Nord's background is drawn in the rows `ys`.
fn has_text(frame: &HarnessFrameResult, ys: std::ops::Range<u32>) -> bool {
    let nord = Some(opaque(NORD.background));
    ys.into_iter()
        .any(|y| (0..WIDTH).any(|x| frame.readback.pixel(x, y) != nord))
}

#[test]
fn a_single_panes_preset_reaches_every_edge_of_the_window() {
    let Some(mut window) = Painted::new(Live::new(1), 1.0) else {
        return;
    };
    let pane = window.live.focused();
    window.publish(pane, preset(&NORD));

    let frame = window.frame(Present::Everything);

    assert_all(&frame, 0..WIDTH, 0..HEIGHT, opaque(NORD.background));
}

#[test]
fn a_programs_own_background_reaches_every_edge_with_no_preset() {
    let Some(mut window) = Painted::new(Live::new(1), 1.0) else {
        return;
    };
    let pane = window.live.focused();
    window.publish(pane, screen(b"\x1b]11;#102030\x07"));

    let frame = window.frame(Present::Everything);

    assert_all(&frame, 0..WIDTH, 0..HEIGHT, [0x10, 0x20, 0x30, 255]);
}

#[test]
fn a_reversed_screen_reverses_its_margin() {
    let Some(mut window) = Painted::new(Live::new(1), 1.0) else {
        return;
    };
    let pane = window.live.focused();
    window.publish(pane, screen(b"\x1b[?5h"));

    let frame = window.frame(Present::Everything);

    assert_all(
        &frame,
        0..WIDTH,
        0..HEIGHT,
        opaque(CATPPUCCIN_MOCHA.foreground),
    );
}

#[test]
fn side_by_side_panes_each_colour_their_own_margin_and_gutter() {
    let Some(mut window) = Painted::new(Live::split(), 1.0) else {
        return;
    };
    let panes = window.panes();
    window.publish(panes[0], preset(&DRACULA));
    window.publish(panes[1], preset(&NORD));

    let frame = window.frame(Present::Everything);

    // The line between them is the divider's, out to the edges of the window.
    let middle = WIDTH / 2;
    let window = opaque(CATPPUCCIN_MOCHA.background);
    assert_all(&frame, 0..middle, 0..HEIGHT, opaque(DRACULA.background));
    assert_all(&frame, middle..middle + 1, 0..HEIGHT, window);
    assert_all(
        &frame,
        middle + 1..WIDTH,
        0..HEIGHT,
        opaque(NORD.background),
    );
}

#[test]
fn stacked_panes_each_colour_their_own_margin_and_gutter() {
    let Some(mut window) = Painted::new(Live::split_as(SplitDirection::Vertical), 1.0) else {
        return;
    };
    let panes = window.panes();
    window.publish(panes[0], preset(&DRACULA));
    window.publish(panes[1], preset(&NORD));

    let frame = window.frame(Present::Everything);

    let middle = HEIGHT / 2;
    let window = opaque(CATPPUCCIN_MOCHA.background);
    assert_all(&frame, 0..WIDTH, 0..middle, opaque(DRACULA.background));
    assert_all(&frame, 0..WIDTH, middle..middle + 1, window);
    assert_all(
        &frame,
        0..WIDTH,
        middle + 1..HEIGHT,
        opaque(NORD.background),
    );
}

/// The bars themselves are the window's to draw, over its own colour.
#[test]
fn the_margin_beside_a_title_bar_keeps_the_windows_colour() {
    let Some(mut window) = Painted::new(Live::split_as(SplitDirection::Vertical), 1.0) else {
        return;
    };
    window.title_bars = PaneTitleBar::Split;
    let panes = window.panes();
    window.publish(panes[0], preset(&DRACULA));
    window.publish(panes[1], preset(&NORD));

    let frame = window.frame(Present::Everything);

    let (_, bar) = window.live.win.terminal_widget.cell_size();
    let middle = HEIGHT / 2;
    let mocha = opaque(CATPPUCCIN_MOCHA.background);
    let first_pane = MARGIN + bar..middle;
    let second_bar = middle..middle + 1 + bar;
    assert_all(&frame, 0..WIDTH, 0..first_pane.start, mocha);
    assert_all(&frame, 0..WIDTH, first_pane, opaque(DRACULA.background));
    assert_all(&frame, 0..WIDTH, second_bar.clone(), mocha);
    assert_all(
        &frame,
        0..WIDTH,
        second_bar.end..HEIGHT,
        opaque(NORD.background),
    );
}

/// The pane's own damage stops at the pane, so the margin needs its own.
#[test]
fn a_preset_switched_on_a_running_pane_recolours_the_margin_in_a_partial_frame() {
    let Some(mut window) = Painted::new(Live::split(), 1.0) else {
        return;
    };
    let panes = window.panes();
    window.publish(panes[0], preset(&DRACULA));
    window.publish(panes[1], screen(b""));
    window.frame(Present::Everything);
    let middle = WIDTH / 2;

    for theme in [&NORD, &DRACULA, &CATPPUCCIN_MOCHA] {
        window.publish(panes[1], preset(theme));

        let frame = window.frame(Present::WhatChanged);

        assert!(
            matches!(frame.decision, PartialPresentDecision::Taken { .. }),
            "premise: only what changed was presented: {:?}",
            frame.decision
        );
        assert_all(
            &frame,
            middle + 1..WIDTH,
            0..HEIGHT,
            opaque(theme.background),
        );
        assert_all(&frame, 0..middle, 0..HEIGHT, opaque(DRACULA.background));
    }
}

/// The fill goes beneath the text, and only where the frame redraws: text it
/// does not redraw has to survive it.
#[test]
fn a_line_changed_in_the_pane_leaves_its_other_text_and_its_margin_alone() {
    let Some(mut window) = Painted::new(Live::new(1), 1.0) else {
        return;
    };
    let pane = window.live.focused();
    let mut program = ShowHarness::new();
    // The last line too, so that the screen has all its rows from the start.
    let first = program.feed(b"\x1b[?25lfirst line\x1b[99;1Hlast line");
    let first = themed(first, &NORD);
    let (theme, colors) = (first.theme.clone(), Arc::clone(&first.resolved_colors));
    window.publish(pane, first);
    let before = window.frame(Present::Everything);
    let second = program.feed(b"\x1b[10;1Htenth line");
    // The program publishes the same colours until one changes.
    window.publish(
        pane,
        TerminalSnapshot {
            theme,
            resolved_colors: colors,
            ..second
        },
    );

    let after = window.frame(Present::WhatChanged);

    let PartialPresentDecision::Taken { region, .. } = after.decision else {
        panic!("premise: a partial frame, not {:?}", after.decision);
    };
    let (_, cell_height) = window.live.win.terminal_widget.cell_size();
    let first_line = MARGIN..MARGIN + cell_height;
    let redrawn_from_the_top = i32::try_from(HEIGHT).unwrap() - region.y - region.height;
    assert!(
        u32::try_from(redrawn_from_the_top).unwrap() > first_line.end,
        "premise: the first line is not redrawn: {region:?}"
    );
    assert!(
        has_text(&before, first_line.clone()),
        "premise: it is drawn"
    );
    for y in first_line {
        for x in 0..WIDTH {
            assert_eq!(
                after.readback.pixel(x, y),
                before.readback.pixel(x, y),
                "the first line at ({x}, {y})"
            );
        }
    }
    let tenth_line = MARGIN + 9 * cell_height..MARGIN + 10 * cell_height;
    assert!(has_text(&after, tenth_line), "the new line is drawn");
    let nord = opaque(NORD.background);
    assert_all(&after, 0..MARGIN, 0..HEIGHT, nord);
    assert_all(&after, WIDTH - MARGIN..WIDTH, 0..HEIGHT, nord);
    assert_all(&after, 0..WIDTH, 0..MARGIN, nord);
    assert_all(&after, 0..WIDTH, HEIGHT - MARGIN..HEIGHT, nord);
}

/// Blended over the window's fill, the margin would be more opaque than the
/// pane and would keep some of the window's colour.
#[test]
fn a_translucent_margin_is_as_translucent_as_its_pane() {
    let Some(mut window) = Painted::new(Live::new(1), 0.5) else {
        return;
    };
    let pane = window.live.focused();
    window.publish(pane, preset(&NORD));

    let frame = window.frame(Present::Everything);

    let inside = frame
        .readback
        .pixel(WIDTH / 2, HEIGHT / 2)
        .expect("the middle of the frame");
    let (r, g, b) = NORD.background;
    for (got, want) in inside.into_iter().zip([r / 2, g / 2, b / 2, 127]) {
        assert!(got.abs_diff(want) <= 1, "premise: half of Nord: {inside:?}");
    }
    assert_all(&frame, 0..WIDTH, 0..HEIGHT, inside);
}
