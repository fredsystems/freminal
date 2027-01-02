// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The headings and the help text of the Settings window.
//!
//! egui's own emphases are not for text here. Strong text takes the colour of
//! what is on the accent, which in most dark themes is the colour of the
//! window, and weak text is too faint to read in most themes.

use freminal_common::themes::contrast_ratio;

/// The least contrast help text has with the window.
const LEGIBLE: f32 = 4.5;

/// How much of the text colour help text has, the faintest first. The first
/// is as faint as egui's weak text.
const STRENGTHS: [f32; 8] = [0.6, 0.65, 0.7, 0.75, 0.8, 0.85, 0.9, 0.95];

/// Draw the title of a group of settings.
pub(in crate::gui) fn section_heading(ui: &mut egui::Ui, title: &str) {
    ui.heading(title);
}

/// Draw text that explains a setting, in a fainter colour than its label.
pub(in crate::gui) fn help_text(ui: &mut egui::Ui, text: impl Into<String>) {
    let ink = help_ink(ui.visuals());
    ui.label(egui::RichText::new(text).color(ink));
}

/// The faintest of [`STRENGTHS`] that is legible on the window, or the text
/// colour itself where none is.
fn help_ink(visuals: &egui::Visuals) -> egui::Color32 {
    let text = visuals.text_color();
    // The colour of the panel, which may be see-through where this is not: a
    // colour cannot be told from its see-through form, least of all at 0.
    let window = visuals.window_fill;
    let rgb = |color: egui::Color32| (color.r(), color.g(), color.b());
    STRENGTHS
        .into_iter()
        .map(|strength| window.lerp_to_gamma(text, strength))
        .find(|ink| contrast_ratio(rgb(*ink), rgb(window)) >= LEGIBLE)
        .unwrap_or(text)
}

#[cfg(test)]
mod tests {
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::{CATPPUCCIN_MOCHA, all_themes, contrast_ratio};

    use super::{LEGIBLE, help_ink, help_text};
    use crate::gui::chrome_style::build_visuals;

    const fn rgb(color: egui::Color32) -> (u8, u8, u8) {
        (color.r(), color.g(), color.b())
    }

    #[test]
    fn help_text_is_legible_in_every_theme_and_never_louder_than_its_label() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            for theme in all_themes() {
                let visuals = build_visuals(&profile.defaults(), theme, 1.0);
                let window = rgb(visuals.panel_fill);
                let help = contrast_ratio(rgb(help_ink(&visuals)), window);
                let label = contrast_ratio(rgb(visuals.text_color()), window);
                assert!(help >= LEGIBLE, "{} {profile:?}: {help:.2}", theme.slug);
                assert!(help <= label, "{} {profile:?}: {help:.2}", theme.slug);
            }
        }
    }

    /// Where the theme leaves room for it, help text is plainly fainter than a
    /// label, and it is as large as one.
    #[test]
    fn help_text_is_set_off_by_its_colour_alone() {
        let gui_theme = StyleProfile::Modern.defaults();
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| {
            style.visuals = build_visuals(&gui_theme, &CATPPUCCIN_MOCHA, 1.0);
        });
        let mut inks = Vec::new();
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.label("same");
            help_text(ui, "same");
            inks = vec![ui.visuals().text_color(), help_ink(ui.visuals())];
        });
        let texts: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.clone()),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        assert_eq!(texts[0].galley.size(), texts[1].galley.size());
        assert_eq!(texts[1].galley.job.sections[0].format.color, inks[1]);
        let window = rgb(ctx.global_style().visuals.panel_fill);
        let [label, help] = [inks[0], inks[1]].map(|ink| contrast_ratio(rgb(ink), window));
        assert!(help < label * 0.7, "{help:.2} beside {label:.2}");
    }

    /// A see-through window has the same ink: what is behind it is not known.
    #[test]
    fn the_opacity_of_the_window_does_not_change_the_ink() {
        let gui_theme = StyleProfile::Modern.defaults();
        for theme in all_themes() {
            let opaque = build_visuals(&gui_theme, theme, 1.0);
            assert_eq!(opaque.window_fill, opaque.panel_fill, "{}", theme.slug);
            for opacity in [0.0, 0.3, 0.8] {
                let clear = build_visuals(&gui_theme, theme, opacity);
                let case = format!("{} at {opacity}", theme.slug);
                assert_eq!(help_ink(&clear), help_ink(&opaque), "{case}");
            }
        }
    }
}
