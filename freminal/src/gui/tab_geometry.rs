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
