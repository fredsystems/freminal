// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a pane shows while files are held over it: a prompt to drop them.

use super::card_label::card_label;

/// What the prompt says.
pub(in crate::gui) const DROP_PROMPT: &str = "Drop files here";

/// The size of the prompt's text, in points.
const TEXT_SIZE: f32 = 20.0;

/// How strongly the scrim covers the terminal. It is light, because the user
/// is aiming at what is under it; the prompt does not rely on it, since its
/// text is on an opaque card.
const SCRIM_STRENGTH: f32 = 0.4;

/// Dim the terminal at `area` with the theme's background colour, and draw the
/// prompt in the middle of it.
pub(in crate::gui) fn drop_prompt(ui: &egui::Ui, area: egui::Rect) {
    let scrim = ui.visuals().window_fill.gamma_multiply(SCRIM_STRENGTH);
    ui.painter().rect_filled(area, 0.0, scrim);
    // The files are held over one pane at a time, so one name is enough.
    let id = egui::Id::unique("drop_prompt");
    card_label(ui, id, area, DROP_PROMPT, TEXT_SIZE, 1.0);
}

/// Where a pane last drew the prompt, and what of the screen that changed.
///
/// The prompt is drawn by the egui painter over the terminal, so the pane's own
/// damage does not cover it. While it stays where it is its pixels do not
/// change, so only the frame it appears, moves or goes on has any. That damage
/// is bounded: the prompt is clipped to its pane, and the old and the new area
/// are both known when the frame's damage is decided.
#[derive(Debug, Default)]
pub(in crate::gui) struct DropPromptTrace {
    drawn: Option<egui::Rect>,
    changed: Vec<egui::Rect>,
}

impl DropPromptTrace {
    /// Note the area this frame drew the prompt over, or `None` if it drew
    /// none.
    pub(in crate::gui) fn note(&mut self, drawn: Option<egui::Rect>) {
        self.changed.clear();
        if self.drawn != drawn {
            self.changed.extend(self.drawn);
            self.changed.extend(drawn);
            self.drawn = drawn;
        }
    }

    /// The areas, in logical points, that the last [`Self::note`] found to
    /// have changed: where the prompt was and where it is.
    pub(in crate::gui) fn changed(&self) -> &[egui::Rect] {
        &self.changed
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::all_themes;

    use super::{DropPromptTrace, drop_prompt};
    use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};
    use crate::gui::colors::rgb_to_color32;

    #[test]
    fn only_a_prompt_that_appears_moves_or_goes_changes_the_screen() {
        let here = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(10.0, 10.0));
        let there = here.translate(egui::vec2(20.0, 0.0));
        let mut trace = DropPromptTrace::default();
        for (drawn, changed) in [
            (None, vec![]),
            (Some(here), vec![here]),
            (Some(here), vec![]),
            (Some(there), vec![here, there]),
            (None, vec![there]),
            (None, vec![]),
        ] {
            trace.note(drawn);
            assert_eq!(trace.changed(), changed, "{drawn:?}");
        }
    }

    /// The terminal stays visible under a scrim of the theme's own background,
    /// whatever the background opacity is, and the whole of it is covered.
    #[test]
    fn the_scrim_is_a_light_wash_of_the_themes_background_over_the_whole_area() {
        let area = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(400.0, 300.0));
        for theme in all_themes() {
            for profile in [StyleProfile::Modern, StyleProfile::Retro] {
                let ctx = egui::Context::default();
                let gui_theme = profile.defaults();
                ctx.all_styles_mut(|style| {
                    style.visuals = build_visuals(&gui_theme, theme, 0.3);
                    apply_chrome_spacing(style, &gui_theme);
                });
                let mut output = ctx.run_ui(egui::RawInput::default(), |ui| drop_prompt(ui, area));
                let first = output.shapes.first().map(|clipped| clipped.shape.clone());
                output.shapes.clear();
                output.drop_without_applying_deltas();
                let Some(egui::Shape::Rect(scrim)) = first else {
                    panic!("{}: the scrim is drawn first, got {first:?}", theme.slug);
                };
                assert_eq!(scrim.rect, area);
                let expected = rgb_to_color32(theme.background).gamma_multiply(0.4);
                assert_eq!(scrim.fill, expected, "{}", theme.slug);
            }
        }
    }
}
