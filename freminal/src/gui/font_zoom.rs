// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Font zoom: the change in font size a user makes with the zoom actions.

/// The smallest font size, in points, that zooming gives.
const MIN_FONT_SIZE: f32 = 4.0;

/// The largest font size, in points, that zooming gives.
const MAX_FONT_SIZE: f32 = 96.0;

/// A tab's font zoom: a number of points added to the configured font size.
///
/// It lasts for the session only and is never persisted. It changes the font
/// size, and is unrelated to `Tab::zoomed_pane`, which hides a tab's other
/// panes.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FontZoom {
    delta: f32,
}

impl FontZoom {
    /// The font size to draw at, given the configured `base_size`: the zoom
    /// applied to it, clamped to `[4.0, 96.0]`.
    #[must_use]
    pub(super) fn effective_size(self, base_size: f32) -> f32 {
        (base_size + self.delta).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
    }

    /// Zoom by `step` points, clamping the effective size.
    ///
    /// After clamping, the delta is back-derived so that `base_size + delta`
    /// equals the clamped effective size exactly.
    pub(super) fn adjust(&mut self, base_size: f32, step: f32) {
        let effective = (base_size + self.delta + step).clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        self.delta = effective - base_size;
    }

    /// Go back to the configured font size.
    pub(super) const fn reset(&mut self) {
        self.delta = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::FontZoom;

    #[track_caller]
    fn assert_size(zoom: FontZoom, base: f32, expected: f32) {
        let effective = zoom.effective_size(base);
        assert!(
            (effective - expected).abs() < f32::EPSILON,
            "at a base of {base}pt expected {expected}pt, got {effective}pt"
        );
    }

    #[test]
    fn a_new_zoom_adds_nothing() {
        let zoom = FontZoom::default();
        assert_size(zoom, 8.0, 8.0);
        assert_size(zoom, 30.0, 30.0);
    }

    #[test]
    fn effective_size_without_zoom_is_the_base() {
        assert_size(FontZoom::default(), 14.0, 14.0);
    }

    #[test]
    fn effective_size_with_positive_delta() {
        assert_size(FontZoom { delta: 4.0 }, 14.0, 18.0);
    }

    #[test]
    fn effective_size_with_negative_delta() {
        assert_size(FontZoom { delta: -6.0 }, 14.0, 8.0);
    }

    #[test]
    fn effective_size_clamps_to_minimum() {
        assert_size(FontZoom { delta: -100.0 }, 14.0, 4.0);
    }

    #[test]
    fn effective_size_clamps_to_maximum() {
        assert_size(FontZoom { delta: 200.0 }, 14.0, 96.0);
    }

    #[test]
    fn adjust_applies_step() {
        let mut zoom = FontZoom::default();
        zoom.adjust(14.0, 2.0);
        assert_size(zoom, 14.0, 16.0);
    }

    #[test]
    fn adjust_accumulates() {
        let mut zoom = FontZoom::default();
        zoom.adjust(14.0, 1.0);
        zoom.adjust(14.0, 1.0);
        zoom.adjust(14.0, 1.0);
        assert_size(zoom, 14.0, 17.0);
    }

    #[test]
    fn adjust_negative_step() {
        let mut zoom = FontZoom::default();
        zoom.adjust(14.0, -3.0);
        assert_size(zoom, 14.0, 11.0);
    }

    #[test]
    fn adjust_clamps_at_minimum() {
        let mut zoom = FontZoom::default();
        zoom.adjust(6.0, -10.0);
        assert_size(zoom, 6.0, 4.0);
        // The delta kept is the clamped one, 4 - 6 = -2, which another base
        // shows.
        assert_size(zoom, 20.0, 18.0);
    }

    #[test]
    fn adjust_clamps_at_maximum() {
        let mut zoom = FontZoom::default();
        zoom.adjust(90.0, 100.0);
        assert_size(zoom, 90.0, 96.0);
        // The delta kept is the clamped one, 96 - 90 = 6, which another base
        // shows.
        assert_size(zoom, 20.0, 26.0);
    }

    #[test]
    fn reset_returns_to_the_base() {
        let mut zoom = FontZoom { delta: 5.0 };
        zoom.reset();
        assert_size(zoom, 14.0, 14.0);
    }

    #[test]
    fn the_zoom_is_kept_across_a_base_size_change() {
        let mut zoom = FontZoom::default();
        zoom.adjust(14.0, 4.0);
        assert_size(zoom, 14.0, 18.0);
        // The settings change the base to 16: the same 4pt are added to it.
        assert_size(zoom, 16.0, 20.0);
    }
}

/// How a tab's zoom reaches its panes. Each frame here runs the steps a real
/// one takes to size the panes: the font sync, the cell metrics of the window's
/// font manager, and the sizing pass.
#[cfg(test)]
mod tab_tests {
    use std::time::Instant;

    use crossbeam_channel::Receiver;
    use freminal_common::config::{Config, PaneTitleBar};
    use freminal_common::geometry::{Rect, point};
    use freminal_common::keybindings::KeyAction;
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::WindowId;

    use conv2::{ApproxFrom, ValueFrom};

    use crate::gui::FreminalGui;
    use crate::gui::actions::TabFontSync;
    use crate::gui::geometry_interop;
    use crate::gui::hidden_sizing::{CellSizes, FontSizes, HiddenGeometry, size_window_panes};
    use crate::gui::pane_grid::{PaneGridMetrics, tab_pane_layout};
    use crate::gui::panes::{PaneId, PaneIdGenerator, SplitDirection};
    use crate::gui::test_support::{gui_with_windows, pane_with_input_rx};
    use crate::gui::window::PerWindowState;

    fn window_id() -> WindowId {
        WindowId::for_test(1)
    }

    fn central() -> Rect {
        Rect::from_min_max(point(0.0, 0.0), point(800.0, 600.0))
    }

    /// The cell width and height a resize carries.
    type CellPx = (usize, usize);

    /// What one frame decided.
    struct Frame {
        sync: TabFontSync,
        cell_px: CellPx,
    }

    struct Window {
        gui: FreminalGui,
        win: PerWindowState,
        /// Every pane and its input channel, in the order they were made.
        panes: Vec<(PaneId, Receiver<InputEvent>)>,
        ids: PaneIdGenerator,
    }

    impl Window {
        /// A window of `tabs` tabs of one pane each, the first one shown.
        fn new(tabs: u64) -> Self {
            let (mut gui, mut windows) = gui_with_windows(&Config::default(), &[tabs]);
            let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
            win.tabs.switch_to(0).expect("there is a first tab");
            Self {
                gui,
                win,
                panes: windows.remove(0),
                ids: PaneIdGenerator::new(100),
            }
        }

        /// One tab of two panes side by side, the left one focused, drawn once.
        /// Returns it with the left and right panes.
        fn split_pair() -> (Self, PaneId, PaneId) {
            let mut window = Self::new(1);
            let left = window.active_pane();
            let right = window.split_active_pane();
            window.focus(left);
            window.frame();
            window.resizes();
            (window, left, right)
        }

        fn base(&self) -> f32 {
            self.gui.config.font.size
        }

        fn active_pane(&self) -> PaneId {
            self.win.tabs.active_tab().active_pane
        }

        /// Split the active pane side by side; the new pane takes focus.
        fn split_active_pane(&mut self) -> PaneId {
            let id = self.ids.next_id();
            let (pane, rx) = pane_with_input_rx(id, TerminalSnapshot::empty());
            let tab = self.win.tabs.active_tab_mut();
            tab.pane_tree
                .split_with_id(tab.active_pane, SplitDirection::Horizontal, pane)
                .expect("the split succeeds");
            tab.active_pane = id;
            self.panes.push((id, rx));
            id
        }

        fn apply(&mut self, action: KeyAction) {
            self.gui
                .apply_deferred_action(action, &mut self.win, window_id());
        }

        /// Move focus the way hovering over or clicking a pane does.
        fn focus(&mut self, pane: PaneId) {
            self.win.focus_pane_in_active_tab(pane);
        }

        /// Move focus the way the directional focus keys do.
        fn focus_towards(&mut self, action: KeyAction) {
            self.apply(action);
            let direction = self
                .win
                .take_pending_focus_direction()
                .expect("the key asked for a focus move");
            FreminalGui::focus_pane_in_direction(
                direction,
                geometry_interop::rect_to_egui(central()),
                &mut self.win,
            );
        }

        fn close(&mut self, pane: PaneId) {
            let win = &mut self.win;
            let mut output = egui::Context::default().run_ui(egui::RawInput::default(), |ui| {
                FreminalGui::close_pane(ui, win, pane);
            });
            // Nothing paints the pass, so its font textures go nowhere.
            output.textures_delta.clear();
        }

        fn frame(&mut self) -> Frame {
            let base = self.base();
            let sync = self.win.sync_tab_font(base, 1.0);
            let (width, height) = self.win.terminal_widget.cell_size();
            let logical = |px: u32| f32::approx_from(px).expect("a cell is a few pixels");
            let px = |px: u32| usize::value_from(px).expect("a cell is a few pixels");
            let cell_px = (px(width), px(height));
            let layout = tab_pane_layout(self.win.tabs.active_tab(), central());
            let widget = &self.win.terminal_widget;
            let _ = size_window_panes(
                &mut self.win.tabs,
                &mut self.win.hidden_sizing,
                &layout,
                HiddenGeometry {
                    central_rect: central(),
                    metrics: PaneGridMetrics {
                        logical_char_w: logical(width),
                        logical_char_h: logical(height),
                        gutter_inset_logical: 0.0,
                        pane_title_bar: PaneTitleBar::Never,
                    },
                    fonts: FontSizes {
                        base,
                        active: sync.effective_size,
                    },
                },
                CellSizes::new(cell_px, 1.0, &|size_pt| {
                    let (w, h) = widget.cell_size_at(size_pt)?;
                    Some((px(w), px(h)))
                }),
                Instant::now(),
                0,
            );
            Frame { sync, cell_px }
        }

        /// The cell sizes of the resizes each pane has been sent since the last
        /// call, in the order the panes were made.
        fn resizes(&self) -> Vec<Vec<CellPx>> {
            self.panes
                .iter()
                .map(|(_, rx)| {
                    rx.try_iter()
                        .filter_map(|event| match event {
                            InputEvent::Resize(_, _, w, h) => Some((w, h)),
                            _ => None,
                        })
                        .collect()
                })
                .collect()
        }

        /// The atlas layout epoch of every pane of every tab.
        fn atlas_epochs(&self) -> Vec<u64> {
            self.win
                .tabs
                .iter()
                .flat_map(|tab| tab.pane_tree.iter_panes().expect("the tree has panes"))
                .map(|pane| {
                    pane.render_state
                        .lock()
                        .expect("no frame panicked")
                        .atlas_layout_epoch()
                })
                .collect()
        }

        /// Zoom in far enough that the cell size changes, and draw the frame.
        fn zoom_in_four_steps(&mut self) -> Frame {
            for _ in 0..4 {
                self.apply(KeyAction::ZoomIn);
            }
            self.frame()
        }

        #[track_caller]
        fn assert_size(&mut self, expected: f32, when: &str) {
            let size = self.frame().sync.effective_size;
            assert!(
                (size - expected).abs() < f32::EPSILON,
                "{when}: the window draws at {size}pt, not {expected}pt"
            );
        }
    }

    #[test]
    fn zooming_one_pane_of_a_split_tab_resizes_every_pane_of_it() {
        let (mut window, _left, _right) = Window::split_pair();
        let before = window.frame().cell_px;

        let zoomed = window.zoom_in_four_steps().cell_px;
        assert_ne!(zoomed, before, "setup: the zoom changes the cell size");

        let resizes = window.resizes();
        assert_eq!(resizes.len(), 2, "setup: two panes");
        for sent in &resizes {
            assert_eq!(sent.as_slice(), [zoomed], "{resizes:?}");
        }
    }

    // Glyphs already in an atlas are rasterised for the old size.
    #[test]
    fn every_zoom_action_clears_the_atlas_of_every_pane_of_every_tab() {
        let mut window = Window::new(2);
        window.split_active_pane();

        for action in [KeyAction::ZoomIn, KeyAction::ZoomOut, KeyAction::ZoomReset] {
            let before = window.atlas_epochs();
            assert_eq!(before.len(), 3, "setup: three panes in two tabs");

            window.apply(action);

            let after = window.atlas_epochs();
            assert!(
                before.iter().zip(&after).all(|(old, new)| new > old),
                "{action:?}: {before:?} -> {after:?}"
            );
        }
    }

    // A new display scale rasterises the same font size differently.
    #[test]
    fn a_display_scale_change_clears_the_atlas_of_every_pane_of_every_tab() {
        let mut window = Window::new(2);
        window.split_active_pane();
        let base = window.base();
        window.win.sync_tab_font(base, 1.0);
        let before = window.atlas_epochs();
        assert_eq!(before.len(), 3, "setup: three panes in two tabs");

        let scaled = window.win.sync_tab_font(base, 2.0);

        assert!(scaled.ppp_changed && !scaled.size_changed, "{scaled:?}");
        let after = window.atlas_epochs();
        assert!(
            before.iter().zip(&after).all(|(old, new)| new > old),
            "a new scale: {before:?} -> {after:?}"
        );

        window.win.sync_tab_font(base, 2.0);
        assert_eq!(window.atlas_epochs(), after, "the same scale again");
    }

    #[test]
    fn moving_focus_within_a_zoomed_tab_resizes_and_rebuilds_nothing() {
        type Route = fn(&mut Window, PaneId, KeyAction);
        let routes: [(&str, Route); 2] = [
            ("directional keys", |window, _, key| {
                window.focus_towards(key);
            }),
            ("hover or click", |window, pane, _| window.focus(pane)),
        ];

        for (route, move_focus) in routes {
            let (mut window, left, right) = Window::split_pair();
            let size = window.zoom_in_four_steps().sync.effective_size;
            window.resizes();
            let epochs = window.atlas_epochs();

            for (pane, key) in [
                (right, KeyAction::FocusPaneRight),
                (left, KeyAction::FocusPaneLeft),
            ] {
                move_focus(&mut window, pane, key);
                assert_eq!(window.active_pane(), pane, "setup, {route}: focus moved");

                let sync = window.frame().sync;
                let resizes = window.resizes();
                let epochs_after = window.atlas_epochs();
                assert_eq!(
                    resizes,
                    [Vec::new(), Vec::new()],
                    "{route}, focus on {pane}"
                );
                assert_eq!(epochs_after, epochs, "{route}, focus on {pane}");
                assert_eq!(
                    sync,
                    TabFontSync {
                        effective_size: size,
                        ppp_changed: false,
                        size_changed: false,
                    },
                    "{route}, focus on {pane}"
                );
            }
        }
    }

    // The real split, which spawns a real child (a plain shell), so this is
    // Unix only.
    #[cfg(unix)]
    #[test]
    fn splitting_a_zoomed_tab_keeps_its_font_size() {
        use std::sync::Arc;

        use clap::Parser as _;
        use freminal_common::args::Args;

        let mut window = Window::new(1);
        window.gui.args = Args::parse_from(["freminal", "--shell", "/bin/sh"]);
        // The split starts in the focused pane's directory. With none, the
        // child starts in `$HOME`, which does not exist in a build sandbox.
        let pane = window.win.tabs.active_tab().active_pane();
        let pane = pane.expect("the tab has an active pane");
        let mut snapshot = TerminalSnapshot::clone(&pane.arc_swap.load());
        snapshot.cwd = Some("/".to_owned());
        pane.arc_swap.store(Arc::new(snapshot));
        let old = window.active_pane();
        let size = window.zoom_in_four_steps().sync.effective_size;

        window
            .gui
            .spawn_split_pane(&mut window.win, SplitDirection::Horizontal);

        assert_ne!(window.active_pane(), old, "setup: a new pane has focus");
        window.assert_size(size, "the new pane has focus");
    }

    #[test]
    fn closing_the_pane_zoomed_in_keeps_the_size_for_the_pane_left() {
        let (mut window, left, right) = Window::split_pair();
        let zoomed = window.zoom_in_four_steps();
        window.resizes();

        window.close(left);
        assert_eq!(window.active_pane(), right, "setup: the other pane is left");

        window.assert_size(zoomed.sync.effective_size, "the zoomed-in pane closed");
        assert_eq!(
            window.resizes()[1],
            [zoomed.cell_px],
            "the pane left fills the tab at the zoomed cell size"
        );
    }

    #[test]
    fn each_tab_keeps_its_own_zoom() {
        let mut window = Window::new(2);
        let base = window.base();
        window.apply(KeyAction::ZoomIn);
        window.apply(KeyAction::ZoomIn);
        window.assert_size(base + 2.0, "tab 1 zoomed");

        window.apply(KeyAction::SwitchToTab2);
        window.assert_size(base, "tab 2 was never zoomed");
        window.apply(KeyAction::ZoomOut);
        window.assert_size(base - 1.0, "tab 2 zoomed");

        window.apply(KeyAction::SwitchToTab1);
        window.assert_size(base + 2.0, "back on tab 1");
        window.apply(KeyAction::ZoomReset);
        window.assert_size(base, "tab 1 reset");

        window.apply(KeyAction::SwitchToTab2);
        window.assert_size(base - 1.0, "tab 2 after tab 1's reset");
    }

    #[test]
    fn zoom_actions_from_either_pane_change_one_factor() {
        let (mut window, left, right) = Window::split_pair();
        let base = window.base();

        window.apply(KeyAction::ZoomIn);
        window.apply(KeyAction::ZoomIn);
        window.assert_size(base + 2.0, "zoomed in from the left pane");

        window.focus(right);
        window.apply(KeyAction::ZoomOut);
        window.assert_size(base + 1.0, "zoomed out from the right pane");

        window.focus(left);
        window.apply(KeyAction::ZoomIn);
        window.assert_size(base + 2.0, "zoomed in from the left pane again");

        window.focus(right);
        window.apply(KeyAction::ZoomReset);
        window.assert_size(base, "reset from the right pane");

        window.focus(left);
        window.assert_size(base, "the left pane after that reset");
    }
}
