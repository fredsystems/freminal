// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The narrow, hidden seam the style gallery example uses to draw the tab
//! bar's real tab frame and group chip.
//!
//! The frame and chip painters are private to the tab bar, so an example
//! cannot reach them. These wrappers draw one tab or chip without the bar's
//! interaction, so the gallery previews exactly what the bar draws.

use super::FreminalGui;

/// The states of a tab the style gallery draws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryTabState {
    /// The active tab.
    Active,
    /// A background tab under the pointer.
    Hovered,
    /// A background tab at rest.
    Idle,
    /// A background tab at rest with an unacknowledged bell.
    Belled,
}

/// Draw a tab's real frame around `label` in `state`, under `profile`'s
/// geometry, without the bar's interaction. The style gallery uses it so that
/// what it previews is the frame the bar draws.
pub fn gallery_tab(
    ui: &mut egui::Ui,
    profile: freminal_common::gui_theme::StyleProfile,
    state: GalleryTabState,
    label: &str,
) -> egui::Response {
    FreminalGui::gallery_tab(
        ui,
        super::tab_geometry::TabGeometry::of(profile),
        state,
        label,
    )
}

/// Draw a group's real chip named `name` in `color`, under `profile`'s
/// geometry and `palette`'s colours, without the bar's interaction.
pub fn gallery_chip(
    ui: &mut egui::Ui,
    profile: freminal_common::gui_theme::StyleProfile,
    palette: &freminal_common::themes::ThemePalette,
    color: freminal_common::tab_group::TabGroupColor,
    name: &str,
) -> egui::Response {
    let colors = palette.tab_group_colors(color);
    let ink = super::tab_strip_entries::GroupInk {
        fill: super::colors::rgb_to_color32(colors.fill),
        on_fill: super::colors::rgb_to_color32(colors.on_fill),
    };
    FreminalGui::gallery_chip(ui, super::tab_geometry::TabGeometry::of(profile), ink, name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gallery_draws_the_real_tab_frames_and_a_chip() {
        use freminal_common::gui_theme::StyleProfile;
        let ctx = egui::Context::default();
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let mut heights = Vec::new();
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                ui.horizontal(|ui| {
                    for state in [
                        GalleryTabState::Active,
                        GalleryTabState::Hovered,
                        GalleryTabState::Idle,
                        GalleryTabState::Belled,
                    ] {
                        heights.push(gallery_tab(ui, profile, state, "tab").rect.height());
                    }
                    heights.push(
                        gallery_chip(
                            ui,
                            profile,
                            &freminal_common::themes::CATPPUCCIN_MOCHA,
                            freminal_common::tab_group::TabGroupColor::Blue,
                            "group",
                        )
                        .rect
                        .height(),
                    );
                });
            });
            output.drop_without_applying_deltas();
            assert!(
                heights
                    .windows(2)
                    .all(|pair| (pair[0] - pair[1]).abs() < 0.01),
                "{profile:?}: every state and the chip are as tall as a tab: {heights:?}"
            );
        }
    }
}
