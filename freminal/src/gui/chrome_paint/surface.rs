// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The filled shapes the chrome's items sit on, and the row that lays an
//! item's content out inside one.

use freminal_common::gui_theme::StyleProfile;

/// The corner radius of a soft item, in points.
pub(in crate::gui) const SOFT_ITEM_RADIUS: u8 = 8;

/// The vertical margin of a soft item's frame, per side, in points.
pub(in crate::gui) const SOFT_ITEM_MARGIN_Y: i8 = 2;

/// The vertical margin of a hard item's frame, per side, in points.
const HARD_ITEM_MARGIN_Y: i8 = 4;

/// The horizontal margin of every item's frame, per side, in points.
const ITEM_MARGIN_X: i8 = 8;

/// The family of shapes a style profile draws its items in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum ChromeShape {
    /// Pills: round corners and no border; an item at rest has no fill.
    Soft,
    /// Outlined boxes, filled in every state.
    Hard,
}

/// How an item is coloured. Its frame has the same size in every look.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum SurfaceLook {
    /// The chosen one of its kind, such as the active tab.
    Selected,
    /// Under the pointer, or picked up by it.
    Hovered,
    /// At rest.
    Idle,
}

impl ChromeShape {
    /// The shapes `profile` draws in.
    pub(in crate::gui) const fn of(profile: StyleProfile) -> Self {
        match profile {
            StyleProfile::Modern => Self::Soft,
            StyleProfile::Retro => Self::Hard,
        }
    }

    /// The padding inside an item's frame, the same in every look.
    pub(in crate::gui) const fn item_margin(self) -> egui::Margin {
        let vertical = match self {
            Self::Soft => SOFT_ITEM_MARGIN_Y,
            Self::Hard => HARD_ITEM_MARGIN_Y,
        };
        egui::Margin::symmetric(ITEM_MARGIN_X, vertical)
    }

    /// The corner radius of an item's frame: a pill's own, or the menu radius
    /// of the live visuals.
    pub(in crate::gui) fn item_radius(self, ui: &egui::Ui) -> egui::CornerRadius {
        match self {
            Self::Soft => egui::CornerRadius::same(SOFT_ITEM_RADIUS),
            Self::Hard => ui.visuals().menu_corner_radius,
        }
    }

    /// The [`egui::Frame`] of an item in `look`.
    ///
    /// The frame owns the item's whole surface: its fill, border and corners.
    /// Its margin and the width of its stroke are the same in every look, so
    /// an item that is hovered or chosen never changes size and never moves
    /// what is beside or below it. Only the colours change:
    ///
    /// - **selected**: the accent fill. A hard item's border is the colour of
    ///   the text on the accent.
    /// - **hovered**: the hover fill, and a hard item keeps its border.
    /// - **idle**: a hard item has the resting fill and its border, so it is
    ///   always outlined; a soft one has no fill, so its content sits on what
    ///   is behind it.
    ///
    /// A soft item has no visible border in any look: the stroke keeps its
    /// width and is transparent.
    pub(in crate::gui) fn item_frame(self, ui: &egui::Ui, look: SurfaceLook) -> egui::Frame {
        let v = ui.visuals();
        let outline = v.widgets.inactive.bg_stroke.color;
        let none = egui::Color32::TRANSPARENT;
        let (fill, border) = match (self, look) {
            (Self::Hard, SurfaceLook::Selected) => (v.selection.bg_fill, v.selection.stroke.color),
            (Self::Hard, SurfaceLook::Hovered) => (v.widgets.hovered.bg_fill, outline),
            (Self::Hard, SurfaceLook::Idle) => (v.widgets.inactive.bg_fill, outline),
            (Self::Soft, SurfaceLook::Selected) => (v.selection.bg_fill, none),
            (Self::Soft, SurfaceLook::Hovered) => (v.widgets.hovered.bg_fill, none),
            (Self::Soft, SurfaceLook::Idle) => (none, none),
        };
        egui::Frame::NONE
            .fill(fill)
            .stroke(egui::Stroke::new(item_stroke_width(ui), border))
            .corner_radius(self.item_radius(ui))
            .inner_margin(self.item_margin())
    }
}

/// The stroke width of an item's frame, the same in every look.
pub(in crate::gui) fn item_stroke_width(ui: &egui::Ui) -> f32 {
    ui.visuals().widgets.inactive.bg_stroke.width.max(1.0)
}

/// The frame of a card: a panel that floats over the terminal or the chrome.
///
/// Its fill is opaque whatever the background opacity is, so what is on it
/// stays legible, and its border, corners, shadow and margin are the live
/// style's, so a card looks like the windows beside it under both profiles.
pub(in crate::gui) fn card_frame(ui: &egui::Ui) -> egui::Frame {
    egui::Frame::window(ui.style())
}

/// Lay `add_contents` out in the room `ui` has left, and keep it inside that
/// room: what does not fit across the row is clipped, and the row takes no
/// more width than it was given.
///
/// An item of a fixed width uses this so that it stays exactly that wide
/// however much it holds.
pub(in crate::gui) fn clipped_row<R>(
    ui: &mut egui::Ui,
    layout: egui::Layout,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let room = ui.available_rect_before_wrap();
    let mut row = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(layout));
    let clip = ui.clip_rect();
    row.set_clip_rect(egui::Rect::from_x_y_ranges(
        room.x_range().intersection(clip.x_range()),
        clip.y_range(),
    ));
    let inner = add_contents(&mut row);
    let used = row.min_rect();
    ui.allocate_rect(
        egui::Rect::from_x_y_ranges(used.x_range().intersection(room.x_range()), used.y_range()),
        egui::Sense::hover(),
    );
    inner
}

#[cfg(test)]
mod tests {
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::{ChromeRole, all_themes};

    use super::{ChromeShape, SurfaceLook, card_frame, clipped_row};
    use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};
    use crate::gui::colors::rgb_to_color32;

    const LOOKS: [SurfaceLook; 3] = [
        SurfaceLook::Selected,
        SurfaceLook::Hovered,
        SurfaceLook::Idle,
    ];

    /// Run `check` in a ui styled by `profile` and `theme`.
    fn styled(
        profile: StyleProfile,
        theme: &freminal_common::themes::ThemePalette,
        mut check: impl FnMut(&mut egui::Ui),
    ) {
        let gui_theme = profile.defaults();
        let ctx = egui::Context::default();
        ctx.global_style_mut(|style| {
            style.visuals = build_visuals(&gui_theme, theme, 1.0);
            apply_chrome_spacing(style, &gui_theme);
        });
        ctx.run_ui(egui::RawInput::default(), |ui| check(ui))
            .drop_without_applying_deltas();
    }

    #[test]
    fn each_profile_has_its_own_shape() {
        assert_eq!(ChromeShape::of(StyleProfile::Modern), ChromeShape::Soft);
        assert_eq!(ChromeShape::of(StyleProfile::Retro), ChromeShape::Hard);
    }

    #[test]
    fn a_soft_item_is_a_borderless_pill_filled_only_when_hovered_or_selected() {
        for theme in all_themes() {
            styled(StyleProfile::Modern, theme, |ui| {
                let role = |role| rgb_to_color32(theme.chrome_role(role));
                for (look, fill) in [
                    (SurfaceLook::Selected, role(ChromeRole::Accent)),
                    (SurfaceLook::Hovered, role(ChromeRole::SurfaceHover)),
                    (SurfaceLook::Idle, egui::Color32::TRANSPARENT),
                ] {
                    let expected = egui::Frame::NONE
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.0, egui::Color32::TRANSPARENT))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(8, 2));
                    let frame = ChromeShape::Soft.item_frame(ui, look);
                    assert_eq!(frame, expected, "{} {look:?}", theme.slug);
                }
            });
        }
    }

    #[test]
    fn a_hard_item_is_an_outlined_box_filled_in_every_look() {
        for theme in all_themes() {
            styled(StyleProfile::Retro, theme, |ui| {
                let role = |role| rgb_to_color32(theme.chrome_role(role));
                let border = role(ChromeRole::Border);
                for (look, fill, border) in [
                    (
                        SurfaceLook::Selected,
                        role(ChromeRole::Accent),
                        role(ChromeRole::OnAccent),
                    ),
                    (SurfaceLook::Hovered, role(ChromeRole::SurfaceHover), border),
                    (SurfaceLook::Idle, role(ChromeRole::SurfaceVariant), border),
                ] {
                    let expected = egui::Frame::NONE
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.5, border))
                        .corner_radius(0)
                        .inner_margin(egui::Margin::symmetric(8, 4));
                    let frame = ChromeShape::Hard.item_frame(ui, look);
                    assert_eq!(frame, expected, "{} {look:?}", theme.slug);
                }
            });
        }
    }

    #[test]
    fn an_item_takes_the_same_room_in_every_look() {
        let theme = &freminal_common::themes::CATPPUCCIN_MOCHA;
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            styled(profile, theme, |ui| {
                let shape = ChromeShape::of(profile);
                let rooms = LOOKS.map(|look| shape.item_frame(ui, look).total_margin());
                assert_eq!(rooms, [rooms[0]; 3], "{profile:?}");
            });
        }
    }

    #[test]
    fn a_card_is_opaque_and_bordered_over_a_see_through_background() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let gui_theme = profile.defaults();
            for theme in all_themes() {
                let ctx = egui::Context::default();
                ctx.global_style_mut(|style| {
                    style.visuals = build_visuals(&gui_theme, theme, 0.3);
                    apply_chrome_spacing(style, &gui_theme);
                });
                ctx.run_ui(egui::RawInput::default(), |ui| {
                    let card = card_frame(ui);
                    let border = rgb_to_color32(theme.chrome_role(ChromeRole::Border));
                    assert_eq!(
                        card.fill,
                        rgb_to_color32(theme.background),
                        "{}",
                        theme.slug
                    );
                    assert_eq!(
                        card.stroke,
                        egui::Stroke::new(gui_theme.stroke_width, border),
                        "{}",
                        theme.slug
                    );
                    assert_eq!(
                        card.corner_radius,
                        egui::CornerRadius::same(gui_theme.corner_radius)
                    );
                })
                .drop_without_applying_deltas();
            }
        }
    }

    #[test]
    fn a_clipped_row_takes_no_more_width_than_it_is_given_and_cuts_the_rest() {
        let theme = &freminal_common::themes::CATPPUCCIN_MOCHA;
        styled(StyleProfile::Modern, theme, |ui| {
            let room = egui::Rect::from_min_size(egui::pos2(10.0, 10.0), egui::vec2(50.0, 20.0));
            let mut narrow = ui.new_child(egui::UiBuilder::new().max_rect(room));
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            let clip = clipped_row(&mut narrow, layout, |row| {
                row.allocate_exact_size(egui::vec2(400.0, 12.0), egui::Sense::hover());
                row.clip_rect()
            });
            assert_eq!(clip.x_range(), room.x_range(), "the overflow is cut");
            assert!(
                narrow.min_rect().width() <= room.width(),
                "the row grew its parent to {}",
                narrow.min_rect().width()
            );
        });
    }
}
