// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The narrow, hidden seam the style gallery example uses to draw the
//! chrome's real tab frame, group chip, card and list rows.
//!
//! The painters are private to the GUI, so an example cannot reach them. The
//! tab wrappers draw one tab or chip without the bar's interaction, so the
//! gallery previews exactly what the bar draws.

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

/// Draw a real card holding a list of the chrome's real rows, under
/// `profile`.
///
/// Row `selected` is the selected one, and a click on another selects it. The
/// rows show the pointer on themselves, one is disabled, some have a key
/// binding at their right, and one is too long for the card.
pub fn gallery_list(
    ui: &mut egui::Ui,
    profile: freminal_common::gui_theme::StyleProfile,
    selected: &mut usize,
) -> egui::Response {
    use super::chrome_paint::row::{RowState, item_row};
    use super::chrome_paint::surface::{ChromeShape, card_frame};

    const ROWS: [(&str, &str); 5] = [
        ("New tab", "Ctrl+Shift+T"),
        ("Split pane to the right", "Ctrl+Shift+E"),
        ("Rename tab", ""),
        ("Reopen the last closed tab", "Ctrl+Shift+Z"),
        (
            "A command whose name is far too long to fit on one row of the card",
            "Ctrl+Alt+Shift+L",
        ),
    ];
    const DISABLED: usize = 3;

    card_frame(ui)
        .show(ui, |ui| {
            for (index, (label, binding)) in ROWS.into_iter().enumerate() {
                let state = if index == DISABLED {
                    RowState::Disabled
                } else if index == *selected {
                    RowState::Selected
                } else {
                    RowState::Idle
                };
                let row = item_row(ui, ChromeShape::of(profile), state, label, |ui| {
                    if !binding.is_empty() {
                        ui.label(binding);
                    }
                });
                if row.clicked() {
                    *selected = index;
                }
            }
        })
        .response
}

/// Draw the real prompt shown while files are held over a pane, over a few
/// lines of plain black on white and white on black, the hardest content to
/// read a text over.
pub fn gallery_drop_prompt(ui: &mut egui::Ui) -> egui::Response {
    const LINES: usize = 10;
    let size = egui::vec2(ui.available_width().min(420.0), 160.0);
    let (area, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let painter = ui.painter_at(area);
    let (left, right) = area.split_left_right_at_fraction(0.5);
    let text = ["the quick brown fox jumps over the lazy dog"; LINES].join("\n");
    for (half, paper, ink) in [
        (left, egui::Color32::BLACK, egui::Color32::WHITE),
        (right, egui::Color32::WHITE, egui::Color32::BLACK),
    ] {
        let painter = painter.with_clip_rect(half);
        painter.rect_filled(half, 0.0, paper);
        painter.text(
            half.min,
            egui::Align2::LEFT_TOP,
            &text,
            egui::FontId::monospace(13.0),
            ink,
        );
    }
    super::chrome_paint::drop_prompt::drop_prompt(ui, area);
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gallerys_drop_prompt_is_the_one_a_pane_shows() {
        let ctx = egui::Context::default();
        let mut area = egui::Rect::NOTHING;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            area = gallery_drop_prompt(ui).rect;
        });
        let prompt =
            std::mem::take(&mut output.shapes)
                .into_iter()
                .find_map(|clipped| match clipped.shape {
                    egui::Shape::Text(text)
                        if text.galley.text()
                            == crate::gui::chrome_paint::drop_prompt::DROP_PROMPT =>
                    {
                        Some(text.visual_bounding_rect())
                    }
                    _ => None,
                });
        output.drop_without_applying_deltas();
        assert!(
            prompt.is_some_and(|text| area.contains_rect(text)),
            "{prompt:?}"
        );
    }

    #[test]
    fn a_click_on_a_gallery_row_selects_it_and_one_on_the_disabled_row_does_not() {
        use freminal_common::gui_theme::StyleProfile;
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let ctx = egui::Context::default();
            let mut selected = 0;
            let frame = |events: Vec<egui::Event>, selected: &mut usize| {
                let raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(400.0, 400.0),
                    )),
                    events,
                    ..Default::default()
                };
                let mut card = egui::Rect::NOTHING;
                ctx.run_ui(raw, |ui| card = gallery_list(ui, profile, selected).rect)
                    .drop_without_applying_deltas();
                card
            };
            let card = frame(Vec::new(), &mut selected);
            let row_height = card.height() / 5.0;
            for (row, expected) in [(2_u8, 2), (3, 2), (0, 0)] {
                let at = egui::pos2(
                    card.center().x,
                    row_height.mul_add(f32::from(row) + 0.5, card.top()),
                );
                let button = |pressed| egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let click = vec![egui::Event::PointerMoved(at), button(true), button(false)];
                frame(click, &mut selected);
                assert_eq!(selected, expected, "{profile:?}: a click on row {row}");
            }
        }
    }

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
