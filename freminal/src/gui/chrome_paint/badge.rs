// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The small round pill that shows a count beside a name.

/// The room, in points, either side of the text inside its pill.
const PADDING_X: f32 = 4.0;

/// The two colours a badge is drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) struct BadgeInk {
    /// The fill of the pill.
    pub(in crate::gui) fill: egui::Color32,
    /// The text on the pill.
    pub(in crate::gui) text: egui::Color32,
}

/// Draw `text` at `size` in a round pill, and return the pill's response. The
/// text is in the typeface of the style's button text, as the name beside it is.
///
/// The pill is no taller than the interaction height (`interact_size.y`), so
/// it never makes its row taller, is at least as wide as it is tall (one digit
/// reads as a circle, or nearly), and senses nothing, so a click or drag on it
/// belongs to what it sits on.
pub(in crate::gui) fn count_badge(
    ui: &mut egui::Ui,
    text: String,
    size: f32,
    ink: BadgeInk,
) -> egui::Response {
    let family = egui::TextStyle::Button.resolve(ui.style()).family;
    let galley = ui
        .painter()
        .layout_no_wrap(text, egui::FontId::new(size, family), ink.text);
    let text_size = galley.size();
    let height = text_size.y.min(ui.spacing().interact_size.y);
    let width = 2.0_f32.mul_add(PADDING_X, text_size.x).max(height);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
    // The text is painted, not laid out as a label, so nothing else names the
    // pill to a screen reader. Register it the way egui's own `Label` does
    // (role `Label`, the text as its value).
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), galley.text())
    });
    let painter = ui.painter();
    painter.rect_filled(rect, egui::CornerRadius::from(height / 2.0), ink.fill);
    painter.galley(rect.center() - text_size / 2.0, galley, ink.text);
    response
}

#[cfg(test)]
mod tests {
    use super::{BadgeInk, count_badge};

    const INK: BadgeInk = BadgeInk {
        fill: egui::Color32::WHITE,
        text: egui::Color32::BLACK,
    };

    /// The rect of a badge reading `text` at `size`, and the pass's output.
    fn badge(text: &str, size: f32) -> (egui::Rect, f32, egui::FullOutput) {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut drawn = (egui::Rect::NOTHING, 0.0);
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = count_badge(ui, text.to_owned(), size, INK).rect;
            drawn = (rect, ui.spacing().interact_size.y);
        });
        (drawn.0, drawn.1, output)
    }

    #[test]
    fn a_badge_is_never_narrower_than_tall_and_grows_with_its_text() {
        // Narrower than the pill is tall, padding included.
        let (narrow, _, output) = badge("i", 13.0);
        output.drop_without_applying_deltas();
        assert!((narrow.width() - narrow.height()).abs() < 1e-3, "a circle");
        let (digit, _, output) = badge("7", 13.0);
        output.drop_without_applying_deltas();
        assert!(digit.width() >= digit.height(), "{digit:?}");
        let (three, _, output) = badge("128", 13.0);
        output.drop_without_applying_deltas();
        assert!(three.width() > digit.width());
        assert!((three.height() - digit.height()).abs() < 1e-3);
    }

    #[test]
    fn a_badge_is_never_taller_than_an_interaction_row() {
        let (rect, row, output) = badge("7", 40.0);
        output.drop_without_applying_deltas();
        assert!(rect.height() <= row + 1e-3, "{} over {row}", rect.height());
    }

    #[test]
    fn a_badges_digits_are_in_the_typeface_of_the_style() {
        use freminal_common::gui_theme::StyleProfile;
        for (profile, family) in [
            (StyleProfile::Modern, egui::FontFamily::Proportional),
            (StyleProfile::Retro, egui::FontFamily::Monospace),
        ] {
            let ctx = egui::Context::default();
            ctx.global_style_mut(|style| {
                crate::gui::chrome_style::apply_chrome_spacing(style, &profile.defaults());
            });
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                count_badge(ui, "12".to_owned(), 13.0, INK);
            });
            let drawn: Vec<egui::FontId> = std::mem::take(&mut output.shapes)
                .into_iter()
                .filter_map(|clipped| match clipped.shape {
                    egui::Shape::Text(text) => {
                        Some(text.galley.job.sections[0].format.font_id.clone())
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            assert_eq!(drawn, [egui::FontId::new(13.0, family)], "{profile:?}");
        }
    }

    #[test]
    fn a_badge_is_exposed_to_accessibility_once_with_its_text() {
        let (_, _, output) = badge("12", 13.0);
        let update = output
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("an accessibility tree");
        let named = update
            .nodes
            .iter()
            .filter(|(_, node)| node.value() == Some("12") || node.label() == Some("12"))
            .count();
        output.drop_without_applying_deltas();
        assert_eq!(named, 1);
    }
}
