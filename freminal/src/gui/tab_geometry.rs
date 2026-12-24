// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The shape of the tab bar under a style profile: how far apart tabs sit,
//! how tall their frames and the bar's panel are, and how round their
//! corners are.
//!
//! The `Modern` profile draws pills: tabs sit [`PILL_GAP`] apart with no
//! divider, a frame is [`PILL_CORNER_RADIUS`] round, and the frame and the
//! panel are trimmed so the bar is shorter. The `Retro` profile keeps square
//! tabs with dividers between them. Colours are not decided here: this is the
//! geometry only, and it is the same in every state of a tab.

use freminal_common::gui_theme::StyleProfile;

/// The gap between neighbouring pills, in points.
pub(super) const PILL_GAP: f32 = 4.0;

/// The corner radius of a pill and of a group chip beside it, in points.
pub(super) const PILL_CORNER_RADIUS: u8 = 8;

/// The vertical margin of a pill's frame, per side, in points.
const PILL_FRAME_MARGIN_Y: i8 = 2;

/// The vertical margin of a square tab's frame, per side, in points.
const SQUARE_FRAME_MARGIN_Y: i8 = 4;

/// The horizontal margin of every tab's frame, per side, in points.
const FRAME_MARGIN_X: i8 = 8;

/// The vertical padding of the bar's buttons under pills, in points: the
/// "+" and overflow buttons are no taller than a pill, so they do not set the
/// bar's height.
const PILL_BUTTON_PADDING_Y: f32 = 4.0;

/// The vertical margin of the bar's panel under pills, per side, in points.
const PILL_PANEL_MARGIN_Y: i8 = 0;

/// The width of a pill's close button, in points: the room kept for it on
/// every tab, and the width of its hit area.
pub(super) const CLOSE_HIT_WIDTH: f32 = 22.0;

/// How far a pill's close button's hit area reaches above and below the room
/// kept for it, into the frame's own margin and stroke, in points. The room
/// is an interaction row tall (18 points), so the hit area is that plus twice
/// this, 24 points, without the layout growing. Not more than the pill
/// frame's vertical margin plus its stroke.
pub(super) const CLOSE_HIT_OVERHANG_Y: f32 = 3.0;

/// The diameter of the round fill under a pill's close button while the
/// pointer is on it, in points.
pub(super) const CLOSE_CIRCLE_DIAMETER: f32 = 18.0;

/// The font size of a pill's close glyph, in points.
pub(super) const CLOSE_GLYPH_SIZE: f32 = 10.0;

/// How much of the tab's text colour a pill's close glyph is drawn with while
/// the pointer is not on the button.
pub(super) const CLOSE_RESTING_GLYPH_STRENGTH: f32 = 0.85;

/// Whether a tab's close button is drawn, or its room is only kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CloseButton {
    /// The button is drawn and can be clicked.
    Shown,
    /// Nothing is drawn, but the button's room is kept so the label does not
    /// move when the button appears.
    Reserved,
}

/// How tabs are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabShape {
    /// Unfilled tabs with a hover fill, a filled active tab with round
    /// corners, no dividers and a short bar.
    Pill,
    /// Outlined square tabs with a divider between them.
    Square,
}

/// The geometry of the tab bar under one style profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TabGeometry {
    /// How the tabs are drawn.
    shape: TabShape,
}

impl TabGeometry {
    /// The geometry `profile` draws the tab bar with.
    pub(super) const fn of(profile: StyleProfile) -> Self {
        Self {
            shape: match profile {
                StyleProfile::Modern => TabShape::Pill,
                StyleProfile::Retro => TabShape::Square,
            },
        }
    }

    /// How the tabs are drawn.
    pub(super) const fn shape(self) -> TabShape {
        self.shape
    }

    /// The gap between one shown tab and the next, and between the last tab
    /// and the "+" button. Square tabs have the item spacing after the tab,
    /// a divider one item-spacing wide, and the item spacing after it; pills
    /// have [`PILL_GAP`].
    pub(super) fn gap(self, ui: &egui::Ui) -> f32 {
        match self.shape {
            TabShape::Pill => PILL_GAP,
            TabShape::Square => 3.0 * ui.spacing().item_spacing.x,
        }
    }

    /// Make the spacing of `ui` agree with [`Self::gap`] and the pill height:
    /// pills are laid out [`PILL_GAP`] apart with nothing between them, and
    /// the bar's buttons are trimmed to a pill's height.
    pub(super) fn apply_spacing(self, ui: &mut egui::Ui) {
        match self.shape {
            TabShape::Pill => {
                ui.spacing_mut().item_spacing.x = PILL_GAP;
                ui.spacing_mut().button_padding.y = PILL_BUTTON_PADDING_Y;
            }
            TabShape::Square => {}
        }
    }

    /// The padding inside a tab's frame, the same in every state.
    pub(super) const fn frame_margin(self) -> egui::Margin {
        let vertical = match self.shape {
            TabShape::Pill => PILL_FRAME_MARGIN_Y,
            TabShape::Square => SQUARE_FRAME_MARGIN_Y,
        };
        egui::Margin::symmetric(FRAME_MARGIN_X, vertical)
    }

    /// The corner radius of a tab's frame: a pill's own, or the square tab's
    /// menu radius from the live visuals.
    pub(super) fn corner_radius(self, ui: &egui::Ui) -> egui::CornerRadius {
        match self.shape {
            TabShape::Pill => egui::CornerRadius::same(PILL_CORNER_RADIUS),
            TabShape::Square => ui.visuals().menu_corner_radius,
        }
    }

    /// How far the colour line under a grouped tab is kept in from each side
    /// of the frame, so that it stays inside round corners.
    pub(super) fn line_inset(self) -> f32 {
        match self.shape {
            TabShape::Pill => f32::from(PILL_CORNER_RADIUS),
            TabShape::Square => 0.0,
        }
    }

    /// The frame of the bar's panel: egui's own, with pills trimming its
    /// vertical margin.
    pub(super) fn panel_frame(self, style: &egui::Style) -> egui::Frame {
        let frame = egui::Frame::side_top_panel(style);
        match self.shape {
            TabShape::Pill => frame.inner_margin(egui::Margin {
                top: PILL_PANEL_MARGIN_Y,
                bottom: PILL_PANEL_MARGIN_Y,
                ..frame.inner_margin
            }),
            TabShape::Square => frame,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::chrome_style::build_visuals;
    use freminal_common::gui_theme::GuiTheme;
    use freminal_common::themes::all_themes;

    /// The contrast a non-text interface component needs against what it sits
    /// on.
    const COMPONENT_CONTRAST: f32 = 3.0;

    /// A colour as linear-light-free sRGB channels in `0.0..=1.0`.
    type Rgb = [f32; 3];

    fn rgb(color: egui::Color32) -> Rgb {
        [color.r(), color.g(), color.b()].map(|c| f32::from(c) / 255.0)
    }

    fn linear(c: f32) -> f32 {
        if c <= 0.039_28 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    fn luminance(c: Rgb) -> f32 {
        0.0722f32.mul_add(
            linear(c[2]),
            0.2126f32.mul_add(linear(c[0]), 0.7152 * linear(c[1])),
        )
    }

    fn contrast(a: Rgb, b: Rgb) -> f32 {
        let (hi, lo) = (
            luminance(a).max(luminance(b)),
            luminance(a).min(luminance(b)),
        );
        (hi + 0.05) / (lo + 0.05)
    }

    /// `top` at `strength` drawn over the opaque `under`.
    fn over(top: Rgb, strength: f32, under: Rgb) -> Rgb {
        [0, 1, 2].map(|i| top[i].mul_add(strength, under[i] * (1.0 - strength)))
    }

    #[test]
    fn the_close_hit_area_stays_inside_the_pill_frames_margin_and_stroke() {
        // The frame's stroke is one point wide.
        assert!(CLOSE_HIT_OVERHANG_Y <= f32::from(PILL_FRAME_MARGIN_Y) + 1.0);
    }

    #[test]
    fn the_close_glyph_is_legible_on_the_active_pill_and_the_hover_fill_in_every_theme() {
        for theme in all_themes() {
            let v = build_visuals(&GuiTheme::default(), theme, 1.0);
            let bar = rgb(v.panel_fill);
            let cases = [
                ("active", v.selection.stroke.color, v.selection.bg_fill),
                (
                    "hovered",
                    v.widgets.inactive.fg_stroke.color,
                    v.widgets.hovered.bg_fill,
                ),
            ];
            for (what, text, fill) in cases {
                let text = rgb(text);
                let fill = over(rgb(fill), f32::from(v.selection.bg_fill.a()) / 255.0, bar);
                let resting = over(text, CLOSE_RESTING_GLYPH_STRENGTH, fill);
                assert!(
                    contrast(resting, fill) >= COMPONENT_CONTRAST,
                    "{} {what}: resting glyph {}",
                    theme.slug,
                    contrast(resting, fill)
                );
                // Under the pointer the circle is the text colour and the
                // glyph is the fill under it, so the circle against the fill
                // it sits on and the glyph against the circle are the same
                // pair.
                assert!(
                    contrast(text, fill) >= COMPONENT_CONTRAST,
                    "{} {what}: hovered circle and glyph {}",
                    theme.slug,
                    contrast(text, fill)
                );
            }
        }
    }
}
