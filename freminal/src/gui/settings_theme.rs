// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The Theme tab of the Settings window: the light or dark mode, and the theme
//! used in each.

use egui::Ui;
use freminal_common::config::{ThemeConfig, ThemeMode};
use freminal_common::themes::{self, ThemePalette};

use super::chrome_paint::row::{RowLabel, RowState, item_row};
use super::chrome_paint::surface::ChromeShape;
use super::hover_cursor::HoverAffordance;
use super::settings_scroll::{SCROLL_HINT, keep_in_view, scroll_by_keys};

/// Whether the theme may be changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ThemeAccess {
    /// A mode and themes can be chosen.
    Editable,
    /// The config is managed or read-only: the caller has disabled the tab.
    ReadOnly,
}

/// Which of the two theme lists is being drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThemeList {
    Dark,
    Light,
}

impl ThemeList {
    const fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark Theme:",
            Self::Light => "Light Theme:",
        }
    }

    /// What a row of this list is called by assistive technology. Every theme
    /// is in both lists, so the visible name alone would be said twice.
    fn row_name(self, theme: &str) -> String {
        match self {
            Self::Dark => format!("{theme}, dark theme"),
            Self::Light => format!("{theme}, light theme"),
        }
    }

    /// Keeps the rows of one list apart from the same names in the other.
    const fn id_salt(self) -> &'static str {
        match self {
            Self::Dark => "theme_dark_name",
            Self::Light => "theme_light_name",
        }
    }
}

/// Draw the tab.
pub(super) fn show(ui: &mut Ui, theme: &mut ThemeConfig, shape: ChromeShape, access: ThemeAccess) {
    if access == ThemeAccess::ReadOnly {
        ui.label(SCROLL_HINT);
        scroll_by_keys(ui);
    }

    show_mode_selector(ui, &mut theme.mode);
    ui.add_space(8.0);

    // Not `dark_name`: the deprecated `name` key wins over its default.
    let dark = themes::by_slug(theme.effective_dark_name());
    let sample = dark.filter(|_| theme.mode != ThemeMode::Light);
    if let Some(slug) = show_list(ui, shape, ThemeList::Dark, dark, sample) {
        slug.clone_into(&mut theme.dark_name);
        // Left set, `name` would override a choice of the default theme.
        theme.name = None;
    }
    ui.add_space(8.0);

    let light = themes::by_slug(&theme.light_name);
    let sample = light.filter(|_| theme.mode == ThemeMode::Light);
    if let Some(slug) = show_list(ui, shape, ThemeList::Light, light, sample) {
        slug.clone_into(&mut theme.light_name);
    }
}

fn show_mode_selector(ui: &mut Ui, mode: &mut ThemeMode) {
    ui.label("Theme Mode:");
    ui.horizontal(|ui| {
        for (value, name) in [
            (ThemeMode::Dark, "Dark"),
            (ThemeMode::Light, "Light"),
            (ThemeMode::Auto, "Auto (follow OS)"),
        ] {
            keep_in_view(ui.selectable_value(mode, value, name)).clickable();
        }
    });
    ui.add_space(4.0);
    if *mode == ThemeMode::Auto {
        ui.colored_label(
            ui.visuals().weak_text_color(),
            "Auto mode uses the dark theme when the OS is in dark mode,\nand the light theme when the OS is in light mode.",
        );
    }
}

/// One list of every theme under its label, with the colour `sample` between
/// them. Returns the slug of the theme chosen this frame.
fn show_list(
    ui: &mut Ui,
    shape: ChromeShape,
    list: ThemeList,
    chosen: Option<&ThemePalette>,
    sample: Option<&ThemePalette>,
) -> Option<&'static str> {
    ui.label(list.label());
    ui.add_space(4.0);
    if let Some(theme) = sample {
        show_theme_preview(ui, theme);
        ui.add_space(4.0);
    }
    let mut picked = None;
    ui.push_id(list.id_salt(), |ui| {
        for theme in themes::all_themes() {
            let state = if chosen.is_some_and(|chosen| chosen.slug == theme.slug) {
                RowState::Selected
            } else {
                RowState::Idle
            };
            let label = RowLabel::named(theme.name, list.row_name(theme.name));
            if keep_in_view(item_row(ui, shape, state, label, |_| {})).clicked() {
                picked = Some(theme.slug);
            }
        }
    });
    picked
}

/// Paint a small colored rectangle as an inline swatch.
fn color_swatch(ui: &mut Ui, (r, g, b): (u8, u8, u8), size: egui::Vec2) {
    let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 2.0, egui::Color32::from_rgb(r, g, b));
}

/// Render a compact color preview strip for the given theme.
fn show_theme_preview(ui: &mut Ui, theme: &ThemePalette) {
    let swatch_size = egui::vec2(16.0, 16.0);

    // Foreground / Background swatches.
    ui.horizontal(|ui| {
        ui.label("FG:");
        color_swatch(ui, theme.foreground, swatch_size);
        ui.add_space(4.0);
        ui.label("BG:");
        color_swatch(ui, theme.background, swatch_size);
        ui.add_space(4.0);
        ui.label("Cursor:");
        color_swatch(ui, theme.cursor, swatch_size);
    });
    ui.add_space(4.0);

    // 16 ANSI color swatches in two rows (normal + bright).
    ui.label("ANSI Colors:");
    ui.horizontal(|ui| {
        for color in &theme.ansi[..8] {
            color_swatch(ui, *color, swatch_size);
        }
    });
    ui.horizontal(|ui| {
        for color in &theme.ansi[8..] {
            color_swatch(ui, *color, swatch_size);
        }
    });
}

#[cfg(test)]
mod tests {
    //! Every test drives the real Settings window. A row is told apart from the
    //! row of the same name in the other list by where it is painted, and
    //! followed from then on by its `AccessKit` id.

    use std::path::PathBuf;

    use egui::accesskit::{Node, NodeId, Toggled, TreeUpdate};
    use egui::{Event, Key, Modifiers};
    use freminal_common::buffer_states::modes::theme::ColorScheme;
    use freminal_common::config::{self, Config};

    use super::*;
    use crate::gui::settings::{SettingsModal, SettingsTab};

    /// A window tall enough for both lists, and one that is not.
    const TALL: egui::Vec2 = egui::vec2(900.0, 4000.0);
    const SHORT: egui::Vec2 = egui::vec2(900.0, 500.0);

    /// Which list a row is in: the order their names are painted in.
    const DARK: usize = 0;
    const LIGHT: usize = 1;

    struct Painted {
        text: String,
        place: egui::Rect,
        clip: egui::Rect,
    }

    struct Window {
        ctx: egui::Context,
        modal: SettingsModal,
        tree: Option<TreeUpdate>,
        painted: Vec<Painted>,
        fills: Vec<egui::Color32>,
        size: egui::Vec2,
        _path: PathBuf,
        _dir: tempfile::TempDir,
    }

    fn collect(shape: &egui::epaint::Shape, clip: egui::Rect, window: &mut Window) {
        match shape {
            egui::epaint::Shape::Text(text) => window.painted.push(Painted {
                text: text.galley.text().to_owned(),
                place: text.visual_bounding_rect(),
                clip,
            }),
            egui::epaint::Shape::Rect(rect) => window.fills.push(rect.fill),
            egui::epaint::Shape::Vec(shapes) => {
                for inner in shapes {
                    collect(inner, clip, window);
                }
            }
            _ => {}
        }
    }

    impl Window {
        /// Settings opened on a config file holding `toml`, on the Theme tab.
        fn open(toml: &str) -> Self {
            let dir = freminal_common::test_temp::tempdir().expect("tempdir");
            let path = dir.path().join("config.toml");
            std::fs::write(&path, toml).expect("write the config");
            let loaded: Config = config::load_config(Some(&path)).expect("the config loads");
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut modal = SettingsModal::new(Some(path.clone()));
            modal.open(&loaded, Vec::new(), ColorScheme::Dark);
            modal.set_active_tab(SettingsTab::Theme);
            let mut window = Self {
                ctx,
                modal,
                tree: None,
                painted: Vec::new(),
                fills: Vec::new(),
                size: TALL,
                _path: path,
                _dir: dir,
            };
            window.settle();
            window
        }

        fn frame(&mut self, events: Vec<Event>) {
            let input = egui::RawInput {
                events,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, self.size)),
                ..Default::default()
            };
            let modal = &mut self.modal;
            let mut output = self.ctx.run_ui(input, |ui| {
                let _ = modal.show_standalone(ui.ctx(), ColorScheme::Dark);
            });
            self.painted.clear();
            self.fills.clear();
            for clipped in std::mem::take(&mut output.shapes) {
                collect(&clipped.shape, clipped.clip_rect, self);
            }
            if let Some(tree) = output.platform_output.accesskit_update.take() {
                self.tree = Some(tree);
            }
            output.drop_without_applying_deltas();
        }

        /// Long enough for a scroll animation to finish.
        fn settle(&mut self) {
            for _ in 0..40 {
                self.frame(Vec::new());
            }
        }

        fn key_with(&mut self, key: Key, modifiers: Modifiers) {
            let event = |pressed| Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers,
            };
            self.frame(vec![event(true), event(false)]);
            self.settle();
        }

        fn key(&mut self, key: Key) {
            self.key_with(key, Modifiers::NONE);
        }

        fn click(&mut self, pos: egui::Pos2) {
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(Vec::new());
            self.frame(vec![button(false)]);
            self.settle();
        }

        /// The `nth` painting of `text`, from the top.
        fn painted(&self, text: &str, nth: usize) -> &Painted {
            self.painted
                .iter()
                .filter(|painted| painted.text == text)
                .nth(nth)
                .unwrap_or_else(|| panic!("{text:?} is not painted {} times", nth + 1))
        }

        fn shows(&self, text: &str) -> bool {
            self.painted.iter().any(|painted| painted.text == text)
        }

        fn node(&self, id: NodeId) -> &Node {
            let tree = self.tree.as_ref().expect("an accessibility tree");
            tree.nodes
                .iter()
                .find_map(|(node_id, node)| (*node_id == id).then_some(node))
                .expect("the node is in the tree")
        }

        fn bounds(&self, id: NodeId) -> egui::Rect {
            let bounds = self.node(id).bounds().expect("the node has bounds");
            let point = |x: f64, y: f64| {
                use conv2::ConvUtil;
                egui::pos2(
                    x.approx_as::<f32>().expect("finite"),
                    y.approx_as::<f32>().expect("finite"),
                )
            };
            egui::Rect::from_min_max(point(bounds.x0, bounds.y0), point(bounds.x1, bounds.y1))
        }

        /// The row called `name` in `list`. The window must be showing both.
        fn row(&self, list: usize, name: &str) -> NodeId {
            let at = self.painted(name, list).place.center();
            let tree = self.tree.as_ref().expect("an accessibility tree");
            let rows: Vec<NodeId> = tree
                .nodes
                .iter()
                .filter(|(_, node)| node.toggled().is_some() && node.bounds().is_some())
                .map(|(id, _)| *id)
                .filter(|id| self.bounds(*id).contains(at))
                .collect();
            assert_eq!(rows.len(), 1, "one row at {name:?}");
            rows[0]
        }

        fn is_selected(&self, row: NodeId) -> bool {
            self.node(row).toggled() == Some(Toggled::True)
        }

        fn focus(&self) -> NodeId {
            self.tree.as_ref().expect("an accessibility tree").focus
        }

        /// Press Tab until `row` has the focus.
        fn tab_to(&mut self, row: NodeId) {
            for _ in 0..200 {
                self.key(Key::Tab);
                if self.focus() == row {
                    return;
                }
            }
            panic!("Tab never reached the row");
        }

        /// Whether the whole height of `row` is on screen. A row's label is
        /// clipped to the scrolled area vertically, but to the row's own
        /// content across, so only the height says anything.
        fn is_in_view(&self, row: NodeId) -> bool {
            let bounds = self.bounds(row);
            self.painted.iter().any(|painted| {
                let shown = painted.clip.y_range().expand(0.5);
                bounds.contains(painted.place.center())
                    && shown.contains(bounds.top())
                    && shown.contains(bounds.bottom())
            })
        }

        fn theme(&self) -> &ThemeConfig {
            &self.modal.applied_config().theme
        }
    }

    fn color((r, g, b): (u8, u8, u8)) -> egui::Color32 {
        egui::Color32::from_rgb(r, g, b)
    }

    fn last_theme() -> &'static str {
        themes::all_themes().last().expect("there are themes").name
    }

    #[test]
    fn the_two_rows_of_a_theme_are_named_by_their_list() {
        let window = Window::open("");

        for (list, name) in [
            (DARK, "Dracula, dark theme"),
            (LIGHT, "Dracula, light theme"),
        ] {
            // Found by where the plain theme name is painted.
            let row = window.row(list, "Dracula");
            assert_eq!(window.node(row).label(), Some(name));
            assert!(!window.shows(name), "the name is not painted");
        }
    }

    #[test]
    fn a_click_chooses_the_theme_in_the_list_clicked() {
        let mut window = Window::open("");
        let dark = window.row(DARK, "Dracula");
        let light = window.row(LIGHT, "Nord");
        assert!(!window.is_selected(dark));

        window.click(window.painted("Dracula", DARK).place.center());

        assert_eq!(window.theme().dark_name, "dracula");
        assert_eq!(window.theme().light_name, "catppuccin-latte");
        assert!(window.is_selected(dark));

        window.click(window.painted("Nord", LIGHT).place.center());

        assert_eq!(window.theme().light_name, "nord");
        assert_eq!(window.theme().dark_name, "dracula");
        assert!(window.is_selected(light));
    }

    #[test]
    fn enter_and_space_choose_the_focused_theme_in_either_list() {
        for key in [Key::Enter, Key::Space] {
            let mut window = Window::open("");
            let dark = window.row(DARK, "Dracula");
            let light = window.row(LIGHT, "Nord");

            window.tab_to(dark);
            assert_eq!(window.theme().dark_name, "catppuccin-mocha", "focus alone");
            window.key(key);
            assert_eq!(window.theme().dark_name, "dracula", "{key:?}");

            window.tab_to(light);
            window.key(key);
            assert_eq!(window.theme().light_name, "nord", "{key:?}");
            assert_eq!(window.theme().dark_name, "dracula", "{key:?}");
        }
    }

    #[test]
    fn a_row_reached_by_keyboard_is_scrolled_into_view() {
        let mut window = Window::open("");
        let first = window.row(DARK, themes::all_themes()[0].name);
        let last = window.row(LIGHT, last_theme());
        window.size = SHORT;
        window.settle();
        assert!(!window.is_in_view(last), "setup: the window is too short");

        window.tab_to(last);
        assert!(window.is_in_view(last));
        assert!(!window.is_in_view(first));

        for _ in 0..200 {
            window.key_with(Key::Tab, Modifiers::SHIFT);
            if window.focus() == first {
                break;
            }
        }
        assert_eq!(window.focus(), first);
        assert!(window.is_in_view(first));
    }

    #[test]
    fn a_managed_config_cannot_be_changed_by_click_or_key() {
        let mut window =
            Window::open("managed_by = \"Home Manager\"\n[theme]\ndark_name = \"nord\"\n");
        let chosen = window.row(DARK, "Nord");
        let other = window.row(DARK, "Dracula");
        let light = window.row(LIGHT, "Nord");
        assert!(window.is_selected(chosen), "the theme in use still shows");
        assert!(window.shows(SCROLL_HINT));

        window.click(window.painted("Dracula", DARK).place.center());
        window.click(window.painted("Nord", LIGHT).place.center());
        window.click(window.painted("Light", 0).place.center());
        for _ in 0..40 {
            window.key(Key::Tab);
            assert!(![chosen, other, light].contains(&window.focus()));
            window.key(Key::Enter);
            window.key(Key::Space);
        }

        assert_eq!(window.theme().dark_name, "nord");
        assert_eq!(window.theme().light_name, "catppuccin-latte");
        assert_eq!(window.theme().mode, ThemeMode::Dark);
    }

    #[test]
    fn a_managed_config_scrolls_by_page_keys() {
        let mut window = Window::open("managed_by = \"Home Manager\"\n");
        let last = window.row(LIGHT, last_theme());
        window.size = SHORT;
        window.settle();
        assert!(!window.is_in_view(last), "setup: the window is too short");

        for _ in 0..30 {
            window.key(Key::PageDown);
        }
        assert!(window.is_in_view(last));
        assert!(!window.shows("Theme Mode:"));

        for _ in 0..30 {
            window.key(Key::PageUp);
        }
        assert!(window.shows("Theme Mode:"));
        assert!(!window.is_in_view(last));
    }

    #[test]
    fn an_editable_tab_has_no_scroll_hint() {
        assert!(!Window::open("").shows(SCROLL_HINT));
    }

    #[test]
    fn the_colour_sample_sits_between_its_label_and_its_list() {
        for (mode, label, list) in [
            ("dark", "Dark Theme:", DARK),
            ("auto", "Dark Theme:", DARK),
            ("light", "Light Theme:", LIGHT),
        ] {
            let window = Window::open(&format!("[theme]\nmode = \"{mode}\"\n"));
            let top = |text, nth| window.painted(text, nth).place.top();
            let sample = top("ANSI Colors:", 0);
            assert!(top(label, 0) < sample, "{mode}");
            assert!(sample < top(themes::all_themes()[0].name, list), "{mode}");
            let samples = window.painted.iter().filter(|p| p.text == "ANSI Colors:");
            assert_eq!(samples.count(), 1, "{mode}");
        }
    }

    const LEGACY: &str = "[theme]\nname = \"gruvbox-dark\"\n";

    #[test]
    fn the_legacy_theme_name_shows_as_the_dark_theme_in_use() {
        let window = Window::open(LEGACY);

        assert!(window.is_selected(window.row(DARK, "Gruvbox Dark")));
        assert!(!window.is_selected(window.row(DARK, "Catppuccin Mocha")));
        let gruvbox = themes::by_slug("gruvbox-dark").expect("a built-in theme");
        assert!(window.fills.contains(&color(gruvbox.cursor)));
        assert!(
            !window
                .fills
                .contains(&color(themes::CATPPUCCIN_MOCHA.cursor))
        );
        // Looking at the tab is not an edit.
        assert!(!window.modal.has_unsaved_changes());
        assert_eq!(window.theme().name.as_deref(), Some("gruvbox-dark"));
    }

    #[test]
    fn the_default_dark_theme_can_be_chosen_over_the_legacy_name() {
        let mut window = Window::open(LEGACY);
        let mocha = window.row(DARK, "Catppuccin Mocha");

        window.click(window.painted("Catppuccin Mocha", DARK).place.center());

        assert_eq!(
            window.theme().active_slug(ColorScheme::Dark),
            "catppuccin-mocha"
        );
        assert!(window.is_selected(mocha));
    }

    #[test]
    fn choosing_a_light_theme_leaves_the_legacy_name_alone() {
        let mut window = Window::open(LEGACY);

        window.click(window.painted("Nord", LIGHT).place.center());

        assert_eq!(window.theme().light_name, "nord");
        assert_eq!(window.theme().name.as_deref(), Some("gruvbox-dark"));
        assert_eq!(window.theme().dark_name, "catppuccin-mocha");
    }
}
