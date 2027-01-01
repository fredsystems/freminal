// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The terminal's size, shown in the middle of the window while it is resized.

use super::card_label::card_label;

/// The size of the readout's text, in points.
const TEXT_SIZE: f32 = 28.0;

/// Draw `size` (columns, then rows) in the middle of `area`, at `opacity`
/// from 1, opaque, to 0, where nothing is drawn.
pub(in crate::gui) fn size_readout(
    ui: &egui::Ui,
    area: egui::Rect,
    size: (usize, usize),
    opacity: f32,
) {
    let (cols, rows) = size;
    card_label(
        ui,
        // A window shows one readout.
        egui::Id::unique("size_readout"),
        area,
        &format!("{cols} × {rows}"),
        TEXT_SIZE,
        opacity,
    );
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use freminal_common::config::PaneTitleBar;
    use freminal_common::geometry::{Rect, point};
    use freminal_common::themes::CATPPUCCIN_LATTE;

    use super::size_readout;
    use crate::gui::chrome_style::build_visuals;
    use crate::gui::colors::rgb_to_color32;
    use crate::gui::pane_grid::{PaneGridMetrics, pane_grid};
    use crate::gui::window::{RESIZE_OVERLAY_FADE, RESIZE_OVERLAY_LINGER, resize_overlay_alpha};

    const AREA: egui::Rect = egui::Rect {
        min: egui::pos2(0.0, 0.0),
        max: egui::pos2(400.0, 300.0),
    };

    /// The text one frame drew, the fill of its card, and the strongest alpha
    /// of any vertex.
    fn paint(size: (usize, usize), opacity: f32) -> (Option<String>, Option<egui::Color32>, u8) {
        let ctx = egui::Context::default();
        let gui_theme = freminal_common::gui_theme::StyleProfile::Modern.defaults();
        ctx.all_styles_mut(|style| {
            style.visuals = build_visuals(&gui_theme, &CATPPUCCIN_LATTE, 1.0);
        });
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            size_readout(ui, AREA, size, opacity);
        });
        let shapes = std::mem::take(&mut output.shapes);
        output.drop_without_applying_deltas();
        let (mut text, mut card) = (None, None);
        for clipped in &shapes {
            match &clipped.shape {
                egui::Shape::Text(drawn) => text = Some(drawn.galley.text().to_owned()),
                egui::Shape::Vec(parts) => {
                    if let Some(egui::Shape::Rect(rect)) = parts.last() {
                        card = Some(rect.fill);
                    }
                }
                _ => {}
            }
        }
        let strongest = ctx
            .tessellate(shapes, 1.0)
            .into_iter()
            .filter_map(|primitive| match primitive.primitive {
                egui::epaint::Primitive::Mesh(mesh) => {
                    mesh.vertices.iter().map(|vertex| vertex.color.a()).max()
                }
                _ => None,
            })
            .max()
            .unwrap_or(0);
        (text, card, strongest)
    }

    #[test]
    fn the_readout_is_on_a_card_in_the_themes_colours() {
        let (text, card, _) = paint((120, 40), 1.0);
        assert_eq!(text.as_deref(), Some("120 × 40"));
        assert_eq!(card, Some(rgb_to_color32(CATPPUCCIN_LATTE.background)));
    }

    /// Followed over its whole life, the readout stays opaque until the fade
    /// starts, only ever gets weaker, and ends at nothing.
    #[test]
    fn the_fade_ends_with_nothing_drawn() {
        let drawn_after = |elapsed| {
            let opacity = resize_overlay_alpha(elapsed, RESIZE_OVERLAY_LINGER, RESIZE_OVERLAY_FADE);
            paint((120, 40), opacity).2
        };
        let fade_start = RESIZE_OVERLAY_LINGER.saturating_sub(RESIZE_OVERLAY_FADE);
        assert_eq!(drawn_after(fade_start), 255);
        let step = RESIZE_OVERLAY_FADE / 10;
        let mut before = 255;
        for frame in 1..10 {
            let now = drawn_after(fade_start + step * frame);
            assert!(now < before, "frame {frame}: {now} after {before}");
            before = now;
        }
        let last = drawn_after(RESIZE_OVERLAY_LINGER.saturating_sub(Duration::from_millis(1)));
        assert!(last <= 2, "the last frame is all but gone: {last}");
        assert_eq!(drawn_after(RESIZE_OVERLAY_LINGER), 0);
        assert_eq!(paint((120, 40), 0.0).0, None);
    }

    #[test]
    fn the_readout_shows_the_two_columns_a_grid_never_goes_below() {
        let metrics = PaneGridMetrics {
            logical_char_w: 10.0,
            logical_char_h: 20.0,
            gutter_inset_logical: 0.0,
            pane_title_bar: PaneTitleBar::Never,
        };
        for width in [0.0, 9.0, 19.0] {
            let content = Rect::from_min_max(point(0.0, 0.0), point(width, 200.0));
            let grid = pane_grid(content, &metrics);
            let (text, _, _) = paint((grid.cols, grid.rows), 1.0);
            assert_eq!(text.as_deref(), Some("2 × 10"), "{width} points wide");
        }
    }
}
