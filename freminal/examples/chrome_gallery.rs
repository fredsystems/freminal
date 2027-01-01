// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Style-profile tuning gallery.
//!
//! A standalone developer tool — **not** part of the shipping product — used
//! to dial in the Modern / Retro [`StyleProfile`] geometry and lock the chrome
//! aesthetic before it is applied app-wide and rolled out per surface.
//!
//! Run with:
//!
//! ```text
//! cargo run -p freminal --example chrome_gallery
//! ```
//!
//! The gallery renders a representative slice of chrome (buttons, combo box,
//! slider, separator, tab pair, bordered frame, toast frame, selected text)
//! styled by the **real**
//! [`freminal::gui::chrome_style::build_visuals`](freminal::gui::chrome_style::build_visuals)
//! mapping — never a copy — so whatever is tuned here is exactly what the
//! product will render. Live controls edit an in-memory [`GuiTheme`] draft;
//! the styled region restyles every frame.
//!
//! When the look is signed off, copy the geometry values back into
//! [`StyleProfile::defaults`] (in `freminal-common`) and record them in
//! `Documents/DESIGN_DECISIONS.md`, "UI Chrome Styling and Bundled Assets".

use freminal::gui::chrome_preview::{
    GalleryTabState, gallery_chip, gallery_drop_prompt, gallery_group, gallery_list, gallery_tab,
};
use freminal::gui::chrome_style::build_visuals;
use freminal_common::gui_theme::{GuiTheme, StyleProfile};
use freminal_common::tab_group::TabGroupColor;
use freminal_common::themes::{self, ThemePalette};
use freminal_windowing::{App, WindowConfig, WindowHandle, WindowId};

/// All built-in themes, in registry order, so every theme can be audited
/// — not a curated subset.
fn palettes() -> &'static [&'static ThemePalette] {
    themes::all_themes()
}

/// The width the controls are laid out in, in points.
const CONTROLS_WIDTH: f32 = 340.0;
/// The least width the preview is laid out in, in points. A wider window gives
/// it all the room the controls leave.
const PREVIEW_MIN_WIDTH: f32 = 640.0;

/// Gallery application state.
struct ChromeGallery {
    /// The geometry draft being tuned. Edited live by the controls.
    draft: GuiTheme,
    /// Index into [`palettes`] of the palette currently driving the preview.
    palette_idx: usize,
    /// Background opacity passed to `build_visuals` (`panel_fill` alpha).
    bg_opacity: f32,
    /// Sample state for the gallery's combo box.
    combo_choice: usize,
    /// Sample state for the gallery's slider.
    slider_value: f32,
    /// The row chosen in the gallery's list.
    selected_row: usize,
}

impl Default for ChromeGallery {
    fn default() -> Self {
        Self {
            draft: StyleProfile::Modern.defaults(),
            palette_idx: 0,
            bg_opacity: 1.0,
            combo_choice: 0,
            slider_value: 0.5,
            selected_row: 0,
        }
    }
}

impl ChromeGallery {
    /// Currently selected palette.
    fn palette(&self) -> &'static ThemePalette {
        let all = palettes();
        all[self.palette_idx.min(all.len() - 1)]
    }

    /// Apply the draft style as the window's GLOBAL visuals so that top-level
    /// popup surfaces (combo dropdowns, context menus), which do not inherit a
    /// local `ui.scope` style, also follow the theme. The real app does the
    /// same via the per-frame hook.
    fn restyle(&self, ctx: &egui::Context) {
        ctx.set_visuals(build_visuals(&self.draft, self.palette(), self.bg_opacity));
        ctx.global_style_mut(|style| {
            freminal::gui::chrome_style::apply_chrome_spacing(style, &self.draft);
        });
    }

    /// Draw both columns side by side, and return where each one is.
    ///
    /// A window too small for them scrolls. Neither column is squeezed under
    /// the width its widgets need, and the second starts where the first ends.
    fn columns(&mut self, ui: &mut egui::Ui) -> [egui::Rect; 2] {
        let window = ui.available_width();
        egui::ScrollArea::both()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    let controls = ui.vertical(|ui| {
                        ui.set_width(CONTROLS_WIDTH);
                        self.controls(ui);
                    });
                    let left = CONTROLS_WIDTH + ui.spacing().item_spacing.x;
                    let preview = ui.vertical(|ui| {
                        ui.set_width((window - left).max(PREVIEW_MIN_WIDTH));
                        self.preview(ui);
                    });
                    [controls.response.rect, preview.response.rect]
                })
                .inner
            })
            .inner
    }

    /// Draw the control column (left): profile, geometry, palette, mode.
    ///
    /// These widgets render in the example window's own (default) style, not
    /// the previewed style — they are the instrument, not the specimen.
    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.heading("Controls");
        ui.add_space(4.0);

        ui.label("Style profile");
        ui.horizontal(|ui| {
            if ui
                .selectable_label(self.draft.profile == StyleProfile::Modern, "Modern")
                .clicked()
            {
                self.draft = StyleProfile::Modern.defaults();
            }
            if ui
                .selectable_label(self.draft.profile == StyleProfile::Retro, "Retro")
                .clicked()
            {
                self.draft = StyleProfile::Retro.defaults();
            }
        });

        ui.separator();
        ui.label("Geometry");
        ui.add(egui::Slider::new(&mut self.draft.corner_radius, 0..=24).text("corner_radius"));
        ui.add(
            egui::Slider::new(&mut self.draft.menu_corner_radius, 0..=24)
                .text("menu_corner_radius"),
        );
        ui.add(egui::Slider::new(&mut self.draft.stroke_width, 0.0..=4.0).text("stroke_width"));
        ui.add(
            egui::Slider::new(&mut self.draft.widget_hover_expansion, 0.0..=6.0)
                .text("hover_expansion"),
        );
        ui.add(
            egui::Slider::new(&mut self.draft.item_spacing.0, 0.0..=20.0).text("item_spacing.x"),
        );
        ui.add(
            egui::Slider::new(&mut self.draft.item_spacing.1, 0.0..=20.0).text("item_spacing.y"),
        );
        ui.add(
            egui::Slider::new(&mut self.draft.window_padding, 0.0..=24.0).text("window_padding"),
        );

        ui.separator();
        ui.label(format!("Theme ({} built-in)", palettes().len()));
        egui::ComboBox::from_id_salt("palette_picker")
            .selected_text(&*self.palette().name)
            .show_ui(ui, |ui| {
                for (idx, palette) in palettes().iter().enumerate() {
                    ui.selectable_value(&mut self.palette_idx, idx, &*palette.name);
                }
            });
        // Indicate whether this theme has authored chrome roles or is
        // resolver-driven (useful during the per-theme audit).
        let authored = self.palette().chrome_surface.is_some();
        ui.label(if authored {
            "roles: authored (upstream)"
        } else {
            "roles: resolver (best-fit/contrast)"
        });

        ui.separator();
        ui.label("Background opacity");
        ui.add(egui::Slider::new(&mut self.bg_opacity, 0.0..=1.0).text("bg_opacity"));

        ui.separator();
        ui.label(format!(
            "draft: radius {} / menu {} / stroke {:.1} / hover {:.1} / spacing ({:.0},{:.0}) / pad {:.0}",
            self.draft.corner_radius,
            self.draft.menu_corner_radius,
            self.draft.stroke_width,
            self.draft.widget_hover_expansion,
            self.draft.item_spacing.0,
            self.draft.item_spacing.1,
            self.draft.window_padding,
        ));
    }

    /// Draw collapsed group chips with one-, two- and three-digit counts.
    fn collapsed_chips(&self, ui: &mut egui::Ui, profile: StyleProfile) {
        ui.horizontal(|ui| {
            for (color, hidden) in [
                (TabGroupColor::Green, 3),
                (TabGroupColor::Orange, 12),
                (TabGroupColor::Magenta, 128),
            ] {
                let _ = gallery_chip(
                    ui,
                    profile,
                    self.palette(),
                    color,
                    "Collapsed",
                    Some(hidden),
                );
            }
        });
    }

    /// Draw the previewed chrome (right).
    ///
    /// The previewed style is applied as the window's **global** `Visuals` in
    /// [`update`](ChromeGallery::update), not scoped locally — this is
    /// deliberate: combo-box dropdowns and context menus render in egui's
    /// top-level popup layer, which reads the *global* style and ignores a
    /// local `ui.scope`. Applying globally is the only way to faithfully
    /// preview menu/dropdown theming, and is safe here because the gallery
    /// owns its whole window.
    fn preview(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style())
            .inner_margin(self.draft.window_padding)
            .show(ui, |ui| {
                ui.heading("Preview");
                ui.add_space(4.0);

                ui.label("Buttons");
                ui.horizontal(|ui| {
                    let _ = ui.button("Default");
                    let _ = ui.button("Cancel");
                    let _ = ui.button("Apply");
                });

                ui.add_space(6.0);
                ui.label("Combo box (dropdown popup follows the theme)");
                egui::ComboBox::from_id_salt("preview_combo")
                    .selected_text(format!("Option {}", self.combo_choice + 1))
                    .show_ui(ui, |ui| {
                        for idx in 0..4 {
                            ui.selectable_value(
                                &mut self.combo_choice,
                                idx,
                                format!("Option {}", idx + 1),
                            );
                        }
                    });
                ui.add(egui::Slider::new(&mut self.slider_value, 0.0..=1.0).text("value"));

                ui.add_space(6.0);
                ui.label("Right-click the button below for a context menu:");
                ui.button("Right-click me").context_menu(|ui| {
                    let _ = ui.button("Cut");
                    let _ = ui.button("Copy");
                    let _ = ui.button("Paste");
                    ui.separator();
                    let _ = ui.button("Select all");
                });

                ui.separator();

                ui.label("Tabs");
                let profile = self.draft.profile;
                ui.horizontal(|ui| {
                    let _ = gallery_tab(ui, profile, GalleryTabState::Active, "Active tab");
                    let _ = gallery_tab(ui, profile, GalleryTabState::Hovered, "Hovered tab");
                    let _ = gallery_tab(ui, profile, GalleryTabState::Idle, "Inactive tab");
                    let _ = gallery_tab(ui, profile, GalleryTabState::Belled, "Bell tab");
                    let _ = gallery_chip(
                        ui,
                        profile,
                        self.palette(),
                        TabGroupColor::Blue,
                        "Group",
                        None,
                    );
                });
                ui.add_space(6.0);
                ui.label("Collapsed chips (one, two and three digit counts)");
                self.collapsed_chips(ui, profile);
                ui.add_space(6.0);
                ui.label("Group (chip, tabs and the line under them)");
                let _ = gallery_group(
                    ui,
                    profile,
                    self.palette(),
                    TabGroupColor::Red,
                    "Work",
                    ["Active tab", "Inactive tab"],
                );

                ui.add_space(6.0);
                ui.label("Card with a list (hover and click the rows; the fourth is disabled)");
                let _ = gallery_list(ui, profile, &mut self.selected_row);

                ui.add_space(6.0);
                ui.label("Prompt shown while files are held over a pane");
                let _ = gallery_drop_prompt(ui);

                ui.add_space(6.0);
                ui.label("Bordered panel (corner radius + stroke)");
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.label("Panel content sits inside a stroked, rounded frame.");
                });

                ui.add_space(6.0);
                ui.label("Toast frame");
                let toast_fill = ui.visuals().widgets.inactive.bg_fill;
                egui::Frame::new()
                    .fill(toast_fill)
                    .stroke(ui.visuals().window_stroke)
                    .corner_radius(ui.visuals().window_corner_radius)
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        // A single vertically-centered, content-sized row. The
                        // previous nested right_to_left layout claimed the full
                        // available width (the "huge toast" bug); a plain
                        // centered horizontal row sizes to its contents and
                        // keeps the label and close button aligned.
                        ui.horizontal(|ui| {
                            ui.label("Notification text");
                            ui.add_space(12.0);
                            let _ = ui.button("x");
                        });
                    });

                ui.add_space(6.0);
                ui.label("Text edit (extreme_bg_color surface):");
                let mut sample = String::from("the quick brown fox");
                let margin = freminal::gui::chrome_style::text_edit_margin(&self.draft);
                ui.add(egui::TextEdit::singleline(&mut sample).margin(margin));
            });
    }
}

impl App for ChromeGallery {
    fn update(
        &mut self,
        _window_id: WindowId,
        ctx: &egui::Context,
        _gl: &glow::Context,
        _handle: &WindowHandle<'_>,
    ) {
        self.restyle(ctx);

        // Mirror the app's root-Ui + `show(ui, …)` idiom (the top-level
        // `CentralPanel::default().show(ctx, …)` form is gone in egui 0.35;
        // panels now take a `&mut Ui`).
        let mut root_ui = egui::Ui::new(
            ctx.clone(),
            egui::Id::unique("chrome_gallery_root"),
            egui::UiBuilder::default(),
        );
        egui::CentralPanel::default().show(&mut root_ui, |ui| {
            self.columns(ui);
        });
    }

    fn on_window_created(
        &mut self,
        _window_id: WindowId,
        _ctx: &egui::Context,
        _handle: &WindowHandle<'_>,
        _inner_size: (u32, u32),
    ) {
    }

    fn on_close_requested(&mut self, _window_id: WindowId) -> bool {
        true
    }

    fn clear_color(&self, _window_id: WindowId) -> [f32; 4] {
        [0.08, 0.08, 0.10, 1.0]
    }
}

fn main() -> Result<(), freminal_windowing::Error> {
    let config = WindowConfig {
        title: "Freminal — Chrome Style Gallery".to_owned(),
        inner_size: Some((1100, 760)),
        position: None,
        monitor: None,
        transparent: false,
        icon: None,
        app_id: Some("freminal-chrome-gallery".to_owned()),
        option_as_alt: freminal_windowing::OptionAsAlt::None,
    };
    freminal_windowing::run(config, ChromeGallery::default())
}

#[cfg(test)]
mod tests {
    use super::{ChromeGallery, StyleProfile};

    /// The bounds of every shape in `shape`, leaving out soft shadows, which
    /// spread past what casts them.
    fn bounds(shape: egui::Shape, into: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.into_iter().for_each(|s| bounds(s, into)),
            egui::Shape::Rect(rect) if rect.blur_width > 0.0 => {}
            shape => into.push(shape.visual_bounding_rect()),
        }
    }

    /// Where each column is in a window `size`, and the bounds of everything
    /// painted over them, once the scroll area has settled.
    fn draw(gallery: &mut ChromeGallery, size: egui::Vec2) -> ([egui::Rect; 2], Vec<egui::Rect>) {
        let ctx = egui::Context::default();
        let mut drawn = ([egui::Rect::NOTHING; 2], Vec::new());
        for _ in 0..3 {
            gallery.restyle(&ctx);
            // A scroll area fades its content out at the window's edges, across
            // both columns.
            ctx.global_style_mut(|style| style.spacing.scroll.fade.strength = 0.0);
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                ..Default::default()
            };
            let mut columns = [egui::Rect::NOTHING; 2];
            let mut output = ctx.run_ui(raw, |ui| columns = gallery.columns(ui));
            let mut painted = Vec::new();
            for clipped in std::mem::take(&mut output.shapes) {
                bounds(clipped.shape, &mut painted);
            }
            // The window's scroll bars stand in a strip at its bottom and
            // right edges, and belong to neither column.
            let scroll = ctx.global_style().spacing.scroll;
            let bar = scroll.bar_inner_margin + scroll.bar_width + scroll.bar_outer_margin;
            let strips = size - egui::Vec2::splat(bar);
            painted.retain(|bounds| {
                bounds.is_positive() && bounds.top() < strips.y && bounds.left() < strips.x
            });
            output.drop_without_applying_deltas();
            drawn = (columns, painted);
        }
        drawn
    }

    /// At no window size does a column reach into the other, and nothing is
    /// painted across the gap between them. The roomiest geometry the sliders
    /// offer is included.
    #[test]
    fn nothing_is_drawn_outside_its_own_column_at_any_window_size() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let mut roomy = profile.defaults();
            roomy.item_spacing = (20.0, 20.0);
            roomy.window_padding = 24.0;
            for draft in [profile.defaults(), roomy] {
                for (width, height) in [
                    (200.0, 200.0),
                    (700.0, 500.0),
                    (1100.0, 760.0),
                    (2500.0, 1400.0),
                ] {
                    let mut gallery = ChromeGallery {
                        draft,
                        ..ChromeGallery::default()
                    };
                    let ([controls, preview], painted) =
                        draw(&mut gallery, egui::vec2(width, height));
                    let what = format!("{profile:?} at {width}x{height}");
                    assert!(
                        controls.right() <= preview.left(),
                        "{what}: {controls:?} {preview:?}"
                    );
                    if draft == profile.defaults() && width >= 1100.0 {
                        assert!(preview.right() <= width, "{what}: {preview:?} is cut off");
                    }
                    assert!(!painted.is_empty(), "{what}: nothing drawn");
                    for bounds in painted {
                        let inside = |column: egui::Rect| {
                            column.expand(1.0).x_range().contains(bounds.left())
                                && column.expand(1.0).x_range().contains(bounds.right())
                        };
                        assert!(
                            inside(controls) || inside(preview),
                            "{what}: {bounds:?} is in neither {controls:?} nor {preview:?}"
                        );
                    }
                }
            }
        }
    }
}
