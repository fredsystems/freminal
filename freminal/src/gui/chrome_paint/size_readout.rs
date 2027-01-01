// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The terminal's size, shown in the middle of the window while it is resized.

use conv2::ConvUtil;

/// Draw `size` (columns, then rows) in the middle of `area`, at `opacity`
/// from 1, opaque, to 0, invisible.
pub(in crate::gui) fn size_readout(
    ui: &egui::Ui,
    area: egui::Rect,
    size: (usize, usize),
    opacity: f32,
) {
    let text_alpha = (255.0 * opacity)
        .round()
        .clamp(0.0, 255.0)
        .approx_as::<u8>()
        .unwrap_or(255);
    let bg_alpha = (180.0 * opacity)
        .round()
        .clamp(0.0, 255.0)
        .approx_as::<u8>()
        .unwrap_or(180);
    let (cols, rows) = size;
    let text_color = egui::Color32::from_rgba_unmultiplied(255, 255, 255, text_alpha);
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(
        format!("{cols} × {rows}"),
        egui::FontId::monospace(28.0),
        text_color,
    );
    let text_rect = egui::Align2::CENTER_CENTER
        .anchor_size(area.center(), galley.size())
        .expand(12.0);
    painter.rect_filled(text_rect, 6.0, egui::Color32::from_black_alpha(bg_alpha));
    painter.galley(text_rect.min + egui::vec2(12.0, 12.0), galley, text_color);
}
