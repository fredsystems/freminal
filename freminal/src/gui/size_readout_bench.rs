// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A narrow, hidden seam that exists only so a benchmark can draw the size
//! readout shown while the window is resized.
//!
//! The painter is private to the GUI, so a benchmark cannot reach it.
//! [`SizeReadoutFixture`] is a styled egui context with the chrome fonts, and
//! one frame of it is `ctx.run_ui` with the readout as its only content, then
//! `ctx.tessellate` of the shapes, as the window's frame path does.
//!
//! A mirror on another version needs only
//! `size_readout(&egui::Ui, egui::Rect, (usize, usize), f32)`.
//!
//! Not part of the supported API: the module is `#[doc(hidden)]` and its
//! contents may change whenever a benchmark needs them to.

use freminal_common::gui_theme::StyleProfile;
use freminal_common::themes::CATPPUCCIN_MOCHA;

use super::chrome_paint::size_readout::size_readout;
use super::chrome_style::{apply_chrome_spacing, build_visuals};
use super::fonts::ChromeFonts;

/// The screen the readout is centred on, in logical points.
const SCREEN: egui::Vec2 = egui::vec2(1280.0, 800.0);

/// A styled context that draws the size readout and nothing else.
pub struct SizeReadoutFixture {
    ctx: egui::Context,
    /// Kept so the fonts stay registered as a window keeps them.
    _fonts: ChromeFonts,
}

impl SizeReadoutFixture {
    /// A context in `profile`'s style.
    #[must_use]
    pub fn new(profile: StyleProfile) -> Self {
        let ctx = egui::Context::default();
        #[cfg(test)]
        let fonts = ChromeFonts::without_system_fonts(&ctx, None);
        #[cfg(not(test))]
        let fonts = ChromeFonts::new(&ctx, None);
        let gui_theme = profile.defaults();
        ctx.all_styles_mut(|style| {
            style.visuals = build_visuals(&gui_theme, &CATPPUCCIN_MOCHA, 1.0);
            apply_chrome_spacing(style, &gui_theme);
        });
        Self { ctx, _fonts: fonts }
    }

    /// Draw one frame, with the readout of `size` at an opacity or with
    /// nothing, and return how many vertices it tessellated to.
    #[must_use]
    pub fn frame(&self, readout: Option<((usize, usize), f32)>) -> usize {
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, SCREEN);
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            ..Default::default()
        };
        let mut full = self.ctx.run_ui(raw, |ui| {
            if let Some((size, opacity)) = readout {
                size_readout(ui, screen, size, opacity);
            }
        });
        // No painter consumes this pass.
        full.textures_delta.clear();
        self.ctx
            .tessellate(full.shapes, self.ctx.pixels_per_point())
            .iter()
            .map(|primitive| match &primitive.primitive {
                egui::epaint::Primitive::Mesh(mesh) => mesh.vertices.len(),
                egui::epaint::Primitive::Callback(_) | egui::epaint::Primitive::Clear(_) => 0,
            })
            .sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_readout_is_what_the_frame_draws() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let fixture = SizeReadoutFixture::new(profile);
            let empty = fixture.frame(None);
            assert!(fixture.frame(Some(((120, 40), 1.0))) > empty, "{profile:?}");
            assert!(fixture.frame(Some(((120, 40), 0.5))) > empty, "{profile:?}");
        }
    }
}
