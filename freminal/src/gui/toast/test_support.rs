// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Fixtures shared by the toast module's test modules.

use std::time::Instant;

use freminal_windowing::WindowId;

use super::input::{ToastButtonInput, ToastLayoutInput};
use super::layout::{ToastGeometry, ToastLayoutOutput, layout_toasts};
use super::{
    ANIM_IN, SCALE_IN, SLIDE_IN_PTS, Toast, ToastAnim, ToastFrameResources, ToastKind,
    ToastLifetime, ToastMeasureSizes, ToastPlacement, ToastPosition, ToastStack,
};
use crate::gui::font_manager::FontManager;
use crate::gui::renderer::{ToastRenderState, ToastTextMetrics};

impl ToastStack {
    /// Push a toast whose entry animation is already over and that never
    /// expires, so that a test of where it is drawn and what clicks it takes
    /// does not depend on how fast the test runs. A click still dismisses it.
    pub(in crate::gui) fn push_arrived(&mut self, title: &str, placement: ToastPlacement) {
        let id = self.alloc_id();
        let mut toast = Toast::new(ToastKind::Info, title.to_owned(), None, id, placement);
        let arrived = Instant::now().checked_sub(ANIM_IN).unwrap();
        toast.created = arrived;
        toast.life_start = arrived;
        toast.lifetime = ToastLifetime::UntilDismissed;
        self.push_entry(toast);
    }

    /// Draw the stack in a frame of `ctx`, as the window does after its
    /// dialogs, so that the toasts' click areas exist.
    pub(in crate::gui) fn draw_for_test(&mut self, ctx: &egui::Context, fonts: &mut FontManager) {
        let resources = ToastFrameResources {
            render_state: &ToastRenderState::new_shared(),
            font_manager: fonts,
        };
        let outcome = self.show(
            ctx,
            ctx.content_rect(),
            WindowId::for_test(1),
            |_| None,
            resources,
            1.0,
        );
        assert_eq!(outcome.rects.len(), self.len(), "every toast is shown");
    }

    /// Whether a toast titled `title` is on the stack.
    pub(in crate::gui) fn holds(&self, title: &str) -> bool {
        self.entries.iter().any(|toast| toast.title == title)
    }

    /// The title and detail of the newest toast as they are drawn, shaped with
    /// the real fonts, with the detail's lines joined. Text cut to fit ends in
    /// an ellipsis, unlike [`ToastStack::last_text`].
    pub(in crate::gui) fn last_drawn_text(&self) -> (String, String) {
        let mut fonts =
            FontManager::new_for_tests(&freminal_common::config::Config::default(), 1.0).unwrap();
        let (title, detail) = self.last_drawn_lines(&mut fonts);
        (title, detail.concat())
    }

    /// The title and the detail lines of the newest toast as they are drawn.
    pub(in crate::gui) fn last_drawn_lines(
        &self,
        fonts: &mut FontManager,
    ) -> (String, Vec<String>) {
        let sizes = ToastMeasureSizes {
            label_size_px: Self::LABEL_SIZE_PTS,
            detail_size_px: Self::DETAIL_SIZE_PTS,
            icon_size_px: Self::LABEL_SIZE_PTS,
            ppp: 1.0,
        };
        let (inputs, _) = self.measure_inputs(
            &ToastRenderState::default(),
            fonts,
            sizes,
            std::time::Instant::now(),
        );
        let geom = ToastGeometry {
            content_rect: test_window_rect(),
            active_pane_rect: None,
        };
        let newest = &inputs[inputs.len() - 1..];
        let drawn = layout_toasts(
            newest,
            ToastPosition::TopRightStack,
            geom,
            &egui::Visuals::dark(),
            1.0,
        )
        .remove(0);
        let details = newest[0].detail_lines.len();
        // The runs are the icon, the title, the detail's lines, then the rest.
        let detail = drawn.runs[2..2 + details]
            .iter()
            .map(|run| run.text.clone())
            .collect();
        (drawn.runs[1].text.clone(), detail)
    }
}

pub(super) const SETTLED_ANIM: ToastAnim = ToastAnim {
    opacity: 1.0,
    slide_x: 0.0,
    scale: 1.0,
};

pub(super) const ENTRY_ANIM: ToastAnim = ToastAnim {
    opacity: 0.0,
    slide_x: SLIDE_IN_PTS,
    scale: SCALE_IN,
};

/// Whether a test toast has a detail line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DetailLine {
    /// Title only.
    Absent,
    /// Title and a detail line.
    Present,
}

/// Build a [`ToastLayoutInput`] from simple numbers, so layout tests
/// never need real shaping/rasterisation.
pub(super) fn test_input(
    id: u64,
    label_width: f32,
    detail_line: DetailLine,
    anim: ToastAnim,
) -> ToastLayoutInput {
    ToastLayoutInput {
        id,
        kind: ToastKind::Info,
        icon_glyph: ToastKind::Info.icon(),
        label_text: "Info: hello".to_owned(),
        label_size_px: 16.0,
        label: ToastTextMetrics {
            width: label_width,
            height: 20.0,
            ascent: 15.0,
        },
        detail_lines: match detail_line {
            DetailLine::Present => vec!["detail line".to_owned()],
            DetailLine::Absent => Vec::new(),
        },
        detail_size_px: 13.0,
        detail: ToastTextMetrics {
            width: 80.0,
            height: 16.0,
            ascent: 12.0,
        },
        icon_size_px: 16.0,
        icon: ToastTextMetrics {
            width: 16.0,
            height: 16.0,
            ascent: 12.0,
        },
        close_size_px: 16.0,
        close: ToastTextMetrics {
            width: 16.0,
            height: 16.0,
            ascent: 12.0,
        },
        anim,
        buttons: Vec::new(),
    }
}

pub(super) fn test_window_rect() -> egui::Rect {
    egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 600.0))
}

/// Build layout outputs for a single settled error toast (helper for the
/// `topmost_hit` geometry tests). The interactive `hit_test` egui path is
/// covered separately with a headless egui context (see `hit`'s tests); these
/// cover the pure hit-precedence geometry it relies on.
pub(super) fn single_toast_outputs(id: u64) -> Vec<ToastLayoutOutput> {
    let geom = ToastGeometry {
        content_rect: test_window_rect(),
        active_pane_rect: None,
    };
    let visuals = egui::Visuals::dark();
    layout_toasts(
        &[test_input(id, 100.0, DetailLine::Absent, SETTLED_ANIM)],
        ToastPosition::TopRightStack,
        geom,
        &visuals,
        1.0,
    )
}

/// A measured button label `label_width` wide (12 px text, 14 tall).
pub(super) fn button_input(label: &str, label_width: f32) -> ToastButtonInput {
    ToastButtonInput {
        label_text: label.to_owned(),
        size_px: 12.0,
        label: ToastTextMetrics {
            width: label_width,
            height: 14.0,
            ascent: 11.0,
        },
    }
}

pub(super) fn buttons_output(
    buttons: Vec<ToastButtonInput>,
    detail_line: DetailLine,
    anim: ToastAnim,
    ppp: f32,
) -> ToastLayoutOutput {
    let geom = ToastGeometry {
        content_rect: test_window_rect(),
        active_pane_rect: None,
    };
    let mut input = test_input(3, 100.0, detail_line, anim);
    input.buttons = buttons;
    layout_toasts(
        &[input],
        ToastPosition::TopRightStack,
        geom,
        &egui::Visuals::dark(),
        ppp,
    )
    .remove(0)
}

pub(super) fn rect_inside(inner: [f32; 4], outer: [f32; 4]) -> bool {
    inner[0] >= outer[0] - 0.01
        && inner[1] >= outer[1] - 0.01
        && inner[2] <= outer[2] + 0.01
        && inner[3] <= outer[3] + 0.01
}
