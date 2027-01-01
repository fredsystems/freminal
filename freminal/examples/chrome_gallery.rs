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

/// The least room a control's value and label are given beside its slider, in
/// points. Where they need more, as in Retro, the column is as wide as they are.
const CONTROL_LABELS_WIDTH: f32 = 175.0;

/// How long the controls' sliders are in a window with `room` points of width.
/// egui gives a slider one length whatever room there is, and the sliders are
/// what makes the control column as wide as it is.
fn control_slider_length(room: f32) -> f32 {
    egui::remap_clamp(room, 600.0..=1000.0, 50.0..=100.0)
}

/// Room enough for the widest tab or chip the preview draws at either profile's
/// own geometry, in points. Larger spacing and padding can need a little more,
/// and then the preview scrolls sideways.
const PILL_ROOM: f32 = 150.0;

/// Start a new line of a wrapped row unless it has room for another tab or
/// chip. Each of them learns its width by being drawn, which is too late for
/// egui to move it.
fn wrap_pill(ui: &mut egui::Ui) {
    if ui.available_size_before_wrap().x < PILL_ROOM {
        ui.end_row();
    }
}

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

    /// Draw both columns side by side. Returns where the controls are, where the
    /// preview is, and the part of the window that shows them.
    ///
    /// Both follow the window: the controls a little, by their sliders, and the
    /// preview by all the room they leave. What
    /// does not fit scrolls, with bars that always show: egui's own are
    /// invisible until the pointer is over the area, so that nothing tells of
    /// what is out of view.
    fn columns(&mut self, ui: &mut egui::Ui) -> [egui::Rect; 3] {
        ui.spacing_mut().scroll = egui::style::ScrollStyle::solid();
        let room = ui.available_width() - ui.spacing().scroll.allocated_width();
        let scrolled = egui::ScrollArea::both()
            .auto_shrink(false)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    let controls = ui.vertical(|ui| {
                        let slider = control_slider_length(room);
                        ui.spacing_mut().slider_width = slider;
                        ui.set_width(CONTROL_LABELS_WIDTH + slider);
                        self.controls(ui);
                    });
                    let taken = controls.response.rect.width() + ui.spacing().item_spacing.x;
                    let preview = ui.vertical(|ui| {
                        ui.set_width((room - taken).max(0.0));
                        self.preview(ui);
                    });
                    [controls.response.rect, preview.response.rect]
                })
                .inner
            });
        let [controls, preview] = scrolled.inner;
        [controls, preview, scrolled.inner_rect]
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

    /// Draw a tab in each state, and a group's chip.
    fn tab_row(&self, ui: &mut egui::Ui, profile: StyleProfile) {
        ui.horizontal_wrapped(|ui| {
            for (state, label) in [
                (GalleryTabState::Active, "Active tab"),
                (GalleryTabState::Hovered, "Hovered tab"),
                (GalleryTabState::Idle, "Inactive tab"),
                (GalleryTabState::Belled, "Bell tab"),
            ] {
                wrap_pill(ui);
                let _ = gallery_tab(ui, profile, state, label);
            }
            wrap_pill(ui);
            let _ = gallery_chip(
                ui,
                profile,
                self.palette(),
                TabGroupColor::Blue,
                "Group",
                None,
            );
        });
    }

    /// Draw collapsed group chips with one-, two- and three-digit counts.
    fn collapsed_chips(&self, ui: &mut egui::Ui, profile: StyleProfile) {
        ui.horizontal_wrapped(|ui| {
            for (color, hidden) in [
                (TabGroupColor::Green, 3),
                (TabGroupColor::Orange, 12),
                (TabGroupColor::Magenta, 128),
            ] {
                wrap_pill(ui);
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
                self.tab_row(ui, profile);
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

    /// The texts of every sample in the preview and of some of the controls,
    /// with how often each is painted. The list's longest row is here by its key
    /// binding, since its label is meant to be cut short.
    const SAMPLES: [(&str, usize); 32] = [
        ("Controls", 1),
        ("corner_radius", 1),
        ("bg_opacity", 1),
        ("Default", 1),
        ("Cancel", 1),
        ("Apply", 1),
        ("Option 1", 1),
        ("value", 1),
        ("Right-click me", 1),
        ("Active tab", 2),
        ("Hovered tab", 1),
        ("Inactive tab", 2),
        ("Bell tab", 1),
        ("Group", 1),
        ("Collapsed", 3),
        ("3", 1),
        ("12", 1),
        ("128", 1),
        ("Work", 1),
        ("New tab", 1),
        ("Ctrl+Shift+T", 1),
        ("Split pane to the right", 1),
        ("Ctrl+Shift+E", 1),
        ("Rename tab", 1),
        ("Reopen the last closed tab", 1),
        ("Ctrl+Shift+Z", 1),
        ("Ctrl+Alt+Shift+L", 1),
        ("Drop files here", 1),
        ("Panel content sits inside a stroked, rounded frame.", 1),
        ("Notification text", 1),
        ("x", 1),
        ("the quick brown fox", 1),
    ];

    /// One text as it was painted.
    struct Painted {
        text: String,
        cut_short: bool,
        bounds: egui::Rect,
        clip: egui::Rect,
    }

    fn texts(shape: &egui::Shape, clip: egui::Rect, into: &mut Vec<Painted>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, clip, into)),
            egui::Shape::Text(text) => into.push(Painted {
                text: text.galley.text().to_owned(),
                cut_short: text.galley.elided,
                bounds: text.visual_bounding_rect(),
                clip,
            }),
            _ => {}
        }
    }

    /// Where the columns are in a window `width` points wide and tall enough
    /// for everything, and every text painted, once the layout has settled.
    fn draw(profile: StyleProfile, width: f32) -> ([egui::Rect; 3], Vec<Painted>) {
        let mut gallery = ChromeGallery {
            draft: profile.defaults(),
            ..ChromeGallery::default()
        };
        let ctx = egui::Context::default();
        let mut drawn = ([egui::Rect::NOTHING; 3], Vec::new());
        for _ in 0..3 {
            gallery.restyle(&ctx);
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 1600.0));
            let raw = egui::RawInput {
                screen_rect: Some(window),
                ..Default::default()
            };
            let mut layout = [egui::Rect::NOTHING; 3];
            let output = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| layout = gallery.columns(ui));
            });
            let mut painted = Vec::new();
            for clipped in &output.shapes {
                texts(
                    &clipped.shape,
                    clipped.clip_rect.intersect(window),
                    &mut painted,
                );
            }
            output.drop_without_applying_deltas();
            drawn = (layout, painted);
        }
        drawn
    }

    /// What is wrong with the gallery in a window `width` points wide: samples
    /// missing or not wholly in view without scrolling sideways, a preview wider
    /// than the view, and columns that overlap.
    fn faults(profile: StyleProfile, width: f32) -> Vec<String> {
        let ([controls, preview, visible], painted) = draw(profile, width);
        let mut faults = Vec::new();
        if controls.right() > preview.left() {
            faults.push(format!("{controls:?} overlaps {preview:?}"));
        }
        if preview.right() > visible.right() + 0.5 {
            faults.push(format!("{preview:?} is cut by {visible:?}"));
        }
        for (sample, times) in SAMPLES {
            let found: Vec<_> = painted.iter().filter(|p| p.text == sample).collect();
            if found.len() != times {
                faults.push(format!(
                    "{sample:?} is painted {} times, not {times}",
                    found.len()
                ));
            }
            for p in found {
                if p.cut_short || !p.clip.expand(0.5).contains_rect(p.bounds) {
                    faults.push(format!(
                        "{sample:?} at {:?} is cut by {:?}",
                        p.bounds, p.clip
                    ));
                }
            }
        }
        faults
    }

    /// From 800 points up, every sample can be seen whole without scrolling
    /// sideways. Narrower windows may lose some: nothing is promised there.
    ///
    /// This knows where things are, not how they look. A sample painted over, or
    /// in the colour of what is behind it, passes; only a person sees that.
    #[test]
    fn every_sample_is_visible_in_a_window_of_ordinary_width() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            for step in 0..=12_u8 {
                let width = f32::from(step).mul_add(50.0, 800.0);
                let faults = faults(profile, width);
                assert!(faults.is_empty(), "{profile:?} at {width}: {faults:#?}");
            }
        }
    }
}
