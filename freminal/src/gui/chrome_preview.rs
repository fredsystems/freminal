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
    /// The active tab, with its close button.
    Active,
    /// A background tab under the pointer, with its close button.
    Hovered,
    /// A background tab at rest, its close button's room kept empty.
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
///
/// With `hidden` set the chip is a collapsed group's, showing that many hidden tabs.
pub fn gallery_chip(
    ui: &mut egui::Ui,
    profile: freminal_common::gui_theme::StyleProfile,
    palette: &freminal_common::themes::ThemePalette,
    color: freminal_common::tab_group::TabGroupColor,
    name: &str,
    hidden: Option<usize>,
) -> egui::Response {
    let colors = palette.tab_group_colors(color);
    let ink = super::tab_strip_entries::GroupInk {
        fill: super::colors::rgb_to_color32(colors.fill),
        on_fill: super::colors::rgb_to_color32(colors.on_fill),
    };
    let summary = hidden.map(|count| super::tab_strip_entries::CollapsedSummary {
        count,
        attention: super::tab_strip_entries::ChipAttention::Quiet,
    });
    FreminalGui::gallery_chip(
        ui,
        super::tab_geometry::TabGeometry::of(profile),
        ink,
        name,
        summary,
    )
}

/// Draw a group as the bar does, without the bar's interaction.
///
/// It is the real chip named `name`, then two tabs labelled `labels` (the
/// first active, the second at rest), with the group line under all three, in
/// `color` under `palette` and `profile`'s geometry.
pub fn gallery_group(
    ui: &mut egui::Ui,
    profile: freminal_common::gui_theme::StyleProfile,
    palette: &freminal_common::themes::ThemePalette,
    color: freminal_common::tab_group::TabGroupColor,
    name: &str,
    labels: [&str; 2],
) -> egui::Response {
    let colors = palette.tab_group_colors(color);
    let ink = super::tab_strip_entries::GroupInk {
        fill: super::colors::rgb_to_color32(colors.fill),
        on_fill: super::colors::rgb_to_color32(colors.on_fill),
    };
    FreminalGui::gallery_group(
        ui,
        super::tab_geometry::TabGeometry::of(profile),
        ink,
        name,
        labels,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gallery_draws_a_group_with_its_line_under_the_chip_and_both_tabs() {
        use freminal_common::gui_theme::StyleProfile;
        use freminal_common::tab_group::TabGroupColor;
        let palette = &freminal_common::themes::CATPPUCCIN_MOCHA;
        let fill =
            crate::gui::colors::rgb_to_color32(palette.tab_group_colors(TabGroupColor::Blue).fill);
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let ctx = egui::Context::default();
            let mut painted: Vec<(egui::Rect, egui::Color32, f32)> = Vec::new();
            let mut group = egui::Rect::NOTHING;
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                group =
                    gallery_group(ui, profile, palette, TabGroupColor::Blue, "g", ["a", "b"]).rect;
            });
            for clipped in &output.shapes {
                flat_rects(&clipped.shape, &mut painted);
            }
            output.drop_without_applying_deltas();
            let lines: Vec<egui::Rect> = painted
                .iter()
                .filter(|(_, color, stroke)| *color == fill && *stroke <= 0.0)
                .map(|(rect, _, _)| *rect)
                .collect();
            assert_eq!(lines.len(), 1, "{profile:?}: one segment: {painted:?}");
            let frames: Vec<egui::Rect> = painted
                .iter()
                .filter(|(_, _, stroke)| *stroke > 0.0)
                .map(|(rect, _, _)| *rect)
                .collect();
            assert!(frames.len() >= 3, "{profile:?}: chip and two tabs");
            let line = lines[0];
            assert!(group.contains_rect(line), "{profile:?}: inside the group");
            for frame in &frames {
                assert!(
                    line.top() - frame.bottom() >= crate::gui::tab_geometry::GROUP_LINE_GAP - 0.01,
                    "{profile:?}: clear of {frame:?}"
                );
            }
            let leftmost = frames.iter().map(egui::Rect::left).fold(f32::MAX, f32::min);
            let rightmost = frames
                .iter()
                .map(egui::Rect::right)
                .fold(f32::MIN, f32::max);
            assert!((line.left() - leftmost).abs() < 0.01, "{profile:?}");
            assert!((line.right() - rightmost).abs() < 0.01, "{profile:?}");
        }
    }

    /// Every painted rectangle's rect, fill and stroke width.
    fn flat_rects(shape: &egui::epaint::Shape, out: &mut Vec<(egui::Rect, egui::Color32, f32)>) {
        match shape {
            egui::epaint::Shape::Rect(rect) => out.push((rect.rect, rect.fill, rect.stroke.width)),
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    flat_rects(inner, out);
                }
            }
            _ => {}
        }
    }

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
                            None,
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

    /// The text of every text shape in `shapes`, and the close glyph for every
    /// segment of a pill's close cross (which is drawn as strokes).
    fn texts(shape: &egui::epaint::Shape, out: &mut Vec<String>) {
        match shape {
            egui::epaint::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::epaint::Shape::LineSegment { points, .. } => {
                let span = points[1] - points[0];
                let arm = 2.0 * crate::gui::chrome_paint::close_button::CROSS_ARM;
                if (span.x.abs() - arm).abs() < 1e-3 && (span.y.abs() - arm).abs() < 1e-3 {
                    out.push(crate::gui::icons::ChromeIcon::Close.glyph());
                }
            }
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    texts(inner, out);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn the_gallery_draws_the_close_button_on_the_active_and_hovered_tabs_only_under_modern() {
        use crate::gui::icons::ChromeIcon;
        use freminal_common::gui_theme::StyleProfile;
        let glyph = ChromeIcon::Close.glyph();
        for (profile, shown) in [
            (StyleProfile::Modern, [true, true, false]),
            (StyleProfile::Retro, [true, true, true]),
        ] {
            let mut widths = Vec::new();
            let mut painted = Vec::new();
            for state in [
                GalleryTabState::Active,
                GalleryTabState::Hovered,
                GalleryTabState::Idle,
            ] {
                let ctx = egui::Context::default();
                let mut width = 0.0;
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    width = gallery_tab(ui, profile, state, "tab").rect.width();
                });
                let mut found = Vec::new();
                for clipped in &output.shapes {
                    texts(&clipped.shape, &mut found);
                }
                output.drop_without_applying_deltas();
                painted.push(found.contains(&glyph));
                widths.push(width);
            }
            assert_eq!(painted, shown, "{profile:?}");
            assert!(
                widths
                    .windows(2)
                    .all(|pair| (pair[0] - pair[1]).abs() < 0.01),
                "{profile:?}: the button's room is kept, so the tabs are as wide: {widths:?}"
            );
        }
    }

    #[test]
    fn the_gallery_draws_the_bell_icon_on_the_belled_tab_only() {
        use crate::gui::icons::ChromeIcon;
        use freminal_common::gui_theme::StyleProfile;
        let glyph = ChromeIcon::Bell.glyph();
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let mut painted = Vec::new();
            for state in [
                GalleryTabState::Active,
                GalleryTabState::Hovered,
                GalleryTabState::Idle,
                GalleryTabState::Belled,
            ] {
                let ctx = egui::Context::default();
                let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                    gallery_tab(ui, profile, state, "tab");
                });
                let mut found = Vec::new();
                for clipped in &output.shapes {
                    texts(&clipped.shape, &mut found);
                }
                output.drop_without_applying_deltas();
                painted.push(found.contains(&glyph));
            }
            assert_eq!(painted, [false, false, false, true], "{profile:?}");
        }
    }
}
