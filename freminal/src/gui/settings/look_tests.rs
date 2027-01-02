// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the Settings window paints, looked at without a window.

use egui::epaint::Shape;
use egui::{Color32, Rect, Vec2};
use freminal_common::config::Config;
use freminal_common::config_reference::{SettingsGroup, SettingsTab};
use freminal_common::gui_theme::StyleProfile;
use freminal_common::themes::{ThemePalette, all_themes, contrast_ratio};

use super::SettingsModal;
use crate::gui::chrome_paint::surface::{ChromeShape, SurfaceLook};
use crate::gui::chrome_style::apply_chrome;
use crate::gui::fonts::ChromeFonts;
use crate::gui::test_support::{accessible_rect, fields_of, is_padded};

const PROFILES: [StyleProfile; 2] = [StyleProfile::Modern, StyleProfile::Retro];

/// A text as it was painted.
#[derive(Debug, Clone)]
struct Seen {
    text: String,
    place: Rect,
    /// The part of the window the text may be painted in.
    clip: Rect,
    ink: Color32,
    /// The colour of the topmost filled shape under its middle.
    ground: Color32,
    elided: bool,
    /// The size of its font.
    size: f32,
    /// The top left corner it was put at.
    at: egui::Pos2,
    /// Something opaque is painted over it.
    covered: bool,
}

struct Look {
    ctx: egui::Context,
    modal: SettingsModal,
    size: Vec2,
    window_fill: Color32,
    /// Every filled or outlined shape of the last frame.
    rects: Vec<egui::epaint::RectShape>,
    /// What assistive technology was last told, if the test turned that on.
    tree: Option<egui::accesskit::TreeUpdate>,
    _fonts: ChromeFonts,
    _dir: freminal_common::test_temp::TempDir,
}

impl Look {
    fn new(profile: StyleProfile, theme: &ThemePalette, size: Vec2) -> Self {
        Self::with(Config::default(), profile, theme, size)
    }

    fn with(mut config: Config, profile: StyleProfile, theme: &ThemePalette, size: Vec2) -> Self {
        let ctx = egui::Context::default();
        let gui_theme = profile.defaults();
        apply_chrome(&ctx, &gui_theme, theme, 1.0);
        // Without a file it can write, Settings is read-only and all faded.
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "").expect("write the config");
        let mut modal = SettingsModal::new(Some(path));
        config.chrome.profile = profile;
        modal.open(&config, Vec::new());
        // The real one is the user's, and may be of any length.
        modal.log_dir_display = "/var/log/freminal".to_owned();
        let window_fill = ctx.global_style().visuals.panel_fill;
        Self {
            ctx: ctx.clone(),
            modal,
            size,
            window_fill,
            rects: Vec::new(),
            tree: None,
            _fonts: ChromeFonts::without_system_fonts(&ctx, None),
            _dir: dir,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<Seen> {
        let input = egui::RawInput {
            events,
            screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, self.size)),
            ..Default::default()
        };
        let modal = &mut self.modal;
        let mut output = self.ctx.run_ui(input, |ui| {
            let _ = modal.show_standalone(ui.ctx());
        });
        let mut fills = Vec::new();
        let mut seen = Vec::new();
        self.rects.clear();
        for clipped in std::mem::take(&mut output.shapes) {
            self.look_at(&clipped.shape, clipped.clip_rect, &mut fills, &mut seen);
        }
        self.tree = output.platform_output.accesskit_update.take();
        output.drop_without_applying_deltas();
        seen
    }

    fn look_at(
        &mut self,
        shape: &Shape,
        clip: Rect,
        fills: &mut Vec<(Rect, Color32)>,
        seen: &mut Vec<Seen>,
    ) {
        match shape {
            Shape::Rect(rect) => {
                if rect.fill.a() == 255 {
                    let painted = rect.rect.intersect(clip);
                    for under in seen.iter_mut() {
                        let over = under.place.intersect(under.clip).intersect(painted);
                        under.covered |= over.width() > 0.5 && over.height() > 0.5;
                    }
                    fills.push((painted, rect.fill));
                }
                self.rects.push(rect.clone());
            }
            Shape::Text(text) => {
                let place = text.visual_bounding_rect();
                let format = text.galley.job.sections.first().map(|first| &first.format);
                // The colour on the screen is the one of the glyphs' corners:
                // what fades a text changes only those.
                let own = text.galley.rows.iter().find_map(|row| {
                    let visuals = &row.visuals;
                    visuals
                        .mesh
                        .vertices
                        .get(visuals.glyph_vertex_range.clone())?
                        .first()
                        .map(|corner| corner.color)
                });
                let own = own.filter(|&color| color != Color32::PLACEHOLDER);
                let ground = fills
                    .iter()
                    .rev()
                    .find_map(|(rect, fill)| rect.contains(place.center()).then_some(*fill));
                seen.push(Seen {
                    text: text.galley.text().to_owned(),
                    place,
                    clip,
                    ink: text
                        .override_text_color
                        .or(own)
                        .unwrap_or(text.fallback_color)
                        .gamma_multiply(text.opacity_factor),
                    ground: ground.unwrap_or(self.window_fill),
                    elided: text.galley.elided,
                    size: format.map_or(0.0, |format| format.font_id.size),
                    at: text.pos,
                    covered: false,
                });
            }
            Shape::Vec(shapes) => {
                for inner in shapes {
                    self.look_at(inner, clip, fills, seen);
                }
            }
            _ => {}
        }
    }

    /// Show `tab` for `frames` frames: 30 let egui's longest scrolling end.
    fn show(&mut self, tab: SettingsTab, frames: usize) -> Vec<Seen> {
        self.modal.set_active_tab(tab);
        for _ in 0..frames {
            self.frame(Vec::new());
        }
        self.frame(Vec::new())
    }

    /// Where the tabs are: between the window's title and the line below them.
    fn strip(&self) -> Rect {
        let style = self.ctx.global_style();
        let line = style.text_styles[&egui::TextStyle::Button]
            .size
            .max(style.spacing.interact_size.y);
        let top = style.text_styles[&egui::TextStyle::Heading].size + 16.0;
        Rect::from_x_y_ranges(0.0..=self.size.x, top..=top + line + 20.0)
    }
}

const fn rgb(color: Color32) -> (u8, u8, u8) {
    (color.r(), color.g(), color.b())
}

/// What may be fainter than the rest of the window: a switched-off control, a
/// box's hint, and the sample of the terminal's font on its own ground.
fn may_be_faint(tab: SettingsTab, seen: &Seen) -> bool {
    match tab {
        SettingsTab::Cursor => ["Trail Duration (ms):", "150"].contains(&seen.text.as_str()),
        SettingsTab::Font => seen.text.starts_with("The quick brown fox "),
        SettingsTab::Notifications => seen.text.starts_with("app:^slack$\n"),
        SettingsTab::Ui => seen.text == "red@0.5\n#00ff00@0.3",
        _ => false,
    }
}

/// Every text on every tab contrasts with what it is on, as it is painted: in
/// every theme and both profiles, with the pointer away.
///
/// This is not a look at what a person makes of it. It does not say that help
/// text is easy to tell from a label, or that a heading stands out.
fn assert_all_text_is_legible(profile: StyleProfile) {
    for theme in all_themes() {
        // Wide enough for every tab's label to be painted.
        let mut look = Look::new(profile, theme, egui::vec2(2000.0, 8000.0));
        for tab in SettingsTab::ALL {
            let seen = look.show(tab, 1);
            for group in SettingsGroup::ALL.iter().filter(|group| group.tab() == tab) {
                let heading = look.ctx.global_style().text_styles[&egui::TextStyle::Heading].size;
                assert!(
                    seen.iter().any(|seen| {
                        seen.text == group.label() && (seen.size - heading).abs() < 0.1
                    }),
                    "{group:?} is not painted as a heading"
                );
            }
            let sizes = look.ctx.global_style().text_styles.clone();
            for seen in seen.iter().filter(|seen| !may_be_faint(tab, seen)) {
                assert!(!seen.covered, "{profile:?} {tab:?}: {seen:?}");
                assert!(
                    seen.text.is_empty()
                        || [&egui::TextStyle::Body, &egui::TextStyle::Heading]
                            .iter()
                            .any(|style| (sizes[style].size - seen.size).abs() < 0.1),
                    "neither a heading's size nor a label's: {tab:?} {seen:?}"
                );
                let ink = seen.ground.blend(seen.ink);
                let contrast = contrast_ratio(rgb(ink), rgb(seen.ground));
                assert!(
                    contrast >= 4.5 || seen.text.is_empty(),
                    "{} {profile:?} {tab:?} {contrast:.2}: {seen:?}",
                    theme.slug
                );
            }
        }
    }
}

#[test]
fn all_text_is_legible_in_every_theme_in_modern() {
    assert_all_text_is_legible(StyleProfile::Modern);
}

#[test]
fn all_text_is_legible_in_every_theme_in_retro() {
    assert_all_text_is_legible(StyleProfile::Retro);
}

/// Nothing on any tab is shortened or painted over something else, and at the
/// width Settings opens in nothing but the tab strip runs out of the window.
/// Narrower, what does is reached by scrolling sideways.
#[test]
fn nothing_is_shortened_overlapping_or_out_of_sight() {
    for profile in PROFILES {
        for width in [400.0, 600.0] {
            let mut look = Look::new(profile, all_themes()[0], egui::vec2(width, 8000.0));
            for tab in SettingsTab::ALL {
                let mut seen = look.show(tab, 30);
                // An empty text has no place.
                seen.retain(|seen| !seen.text.trim().is_empty());
                let strip = look.strip();
                for (index, one) in seen.iter().enumerate() {
                    let what = format!("{profile:?} {width} {tab:?}: {one:?}");
                    assert!(!one.elided, "shortened: {what}");
                    assert!(
                        one.place.right() <= one.clip.right() + 0.5
                            || width < 600.0
                            || strip.y_range().contains(one.place.center().y),
                        "out of sight: {what}"
                    );
                    for other in &seen[index + 1..] {
                        let both = one
                            .place
                            .intersect(one.clip)
                            .intersect(other.place.intersect(other.clip));
                        assert!(
                            both.width() <= 0.5 || both.height() <= 0.5,
                            "painted over: {what} and {other:?}"
                        );
                    }
                }
            }
        }
    }
}

/// The selected tab, and no other, is painted as a selected item of the
/// profile, and all of them are alike in height and in line.
#[test]
fn the_tabs_are_the_profiles_items() {
    for profile in PROFILES {
        let mut look = Look::new(profile, all_themes()[0], egui::vec2(2000.0, 900.0));
        for active in [SettingsTab::Font, SettingsTab::Notifications] {
            look.show(active, 3);
            let mut frames = Vec::new();
            look.ctx
                .clone()
                .run_ui(egui::RawInput::default(), |ui| {
                    let shape = ChromeShape::of(profile);
                    frames = [SurfaceLook::Selected, SurfaceLook::Idle]
                        .map(|look| shape.item_frame(ui, look))
                        .to_vec();
                })
                .drop_without_applying_deltas();
            let seen = look.frame(Vec::new());
            let strip = look.strip();
            let mut heights = Vec::new();
            let mut right = f32::NEG_INFINITY;
            for tab in SettingsTab::ALL {
                let label = seen
                    .iter()
                    .find(|seen| seen.text == tab.label() && strip.contains(seen.place.center()))
                    .expect("the label is painted");
                let around = look
                    .rects
                    .iter()
                    .rfind(|rect| rect.rect.contains_rect(label.place) && rect.rect.height() < 60.0)
                    .expect("the tab has a frame");
                let expected = &frames[usize::from(tab != active)];
                assert_eq!(around.fill, expected.fill, "{profile:?} {tab:?}");
                assert_eq!(around.stroke, expected.stroke, "{profile:?} {tab:?}");
                assert_eq!(around.corner_radius, expected.corner_radius, "{tab:?}");
                assert!(around.rect.left() >= right, "{tab:?} is on its neighbour");
                right = around.rect.right();
                heights.push(around.rect.y_range());
            }
            assert!(
                heights.iter().all(|range| *range == heights[0]),
                "{heights:?}"
            );
        }
    }
}

/// The theme lists have the corners of the drafted profile's items.
#[test]
fn the_theme_lists_are_the_profiles_items() {
    for profile in PROFILES {
        let mut look = Look::new(profile, all_themes()[0], egui::vec2(900.0, 3000.0));
        let seen = look.show(SettingsTab::Theme, 3);
        let below = look.strip().bottom();
        let visuals = look.ctx.global_style().visuals.clone();
        let selected = look
            .rects
            .iter()
            .find(|rect| {
                rect.fill == visuals.selection.bg_fill
                    && rect.rect.top() > below
                    && rect.rect.width() > 300.0
            })
            .expect("the selected theme has a frame");
        assert!(
            seen.iter()
                .any(|seen| selected.rect.contains_rect(seen.place)),
            "it holds a name"
        );
        let outlined = selected.stroke.color != Color32::TRANSPARENT;
        assert_eq!(outlined, profile == StyleProfile::Retro, "{selected:?}");
        let round = selected.corner_radius != egui::CornerRadius::ZERO;
        assert_eq!(round, profile == StyleProfile::Modern, "{selected:?}");
    }
}

/// Settings can be opened on a tab whose label is outside a narrow strip, and
/// a click or a key can choose one that is partly outside.
#[test]
fn the_active_tab_is_in_view_and_the_content_stays_where_it_was() {
    for profile in PROFILES {
        let mut look = Look::new(profile, all_themes()[0], egui::vec2(300.0, 500.0));
        for active in [
            SettingsTab::Startup,
            SettingsTab::Font,
            SettingsTab::Security,
        ] {
            let seen = look.show(active, 30);
            let strip = look.strip();
            let label = seen
                .iter()
                .find(|seen| seen.text == active.label() && strip.contains(seen.place.center()))
                .expect("the active tab is painted");
            assert!(
                label.clip.contains_rect(label.place),
                "{profile:?} {label:?}"
            );
            // The first line of the tab is still at its top.
            let first = seen
                .iter()
                .filter(|seen| seen.clip.top() > strip.bottom() - 1.0)
                .map(|seen| seen.place.top())
                .fold(f32::INFINITY, f32::min);
            assert!(first >= strip.bottom(), "{profile:?} {active:?}: {first}");
        }
    }
}

/// A strip scrolled by the user stays there: only a change of tab moves it.
#[test]
fn the_strip_does_not_pull_back_to_the_active_tab() {
    let mut look = Look::new(PROFILES[0], all_themes()[0], egui::vec2(300.0, 500.0));
    look.show(SettingsTab::Font, 30);
    let over = look.strip().center();
    look.frame(vec![
        egui::Event::PointerMoved(over),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-400.0, 0.0),
            phase: egui::TouchPhase::Move,
            modifiers: egui::Modifiers::NONE,
            source: egui::MouseWheelSource::Unknown,
        },
    ]);
    let strip = look.strip();
    let seen = look.show(SettingsTab::Font, 60);
    let visible = seen.iter().any(|seen| {
        seen.text == SettingsTab::Font.label()
            && strip.contains(seen.place.center())
            && seen.clip.intersects(seen.place)
    });
    assert!(!visible, "the strip went back");
}

/// Tab goes through the tabs in order, and each is in view when it has the
/// focus. Enter shows it.
#[test]
fn a_tab_reached_by_keys_is_in_view_and_enter_shows_it() {
    let key = |key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    for profile in PROFILES {
        let mut look = Look::new(profile, all_themes()[0], egui::vec2(300.0, 500.0));
        look.show(SettingsTab::Font, 30);
        let strip = look.strip();
        let mut reached = 0;
        for _ in 0..40 {
            look.frame(vec![key(egui::Key::Tab)]);
            for _ in 0..30 {
                look.frame(Vec::new());
            }
            let focused = look.ctx.memory(egui::Memory::focused);
            let Some(at) = focused.and_then(|id| look.ctx.read_response(id)) else {
                continue;
            };
            if !strip.y_range().contains(at.rect.center().y) {
                continue;
            }
            let window = Rect::from_min_size(egui::Pos2::ZERO, look.size);
            assert!(
                window.contains_rect(at.rect),
                "{profile:?} {reached}: {at:?}"
            );
            look.frame(vec![key(egui::Key::Enter)]);
            look.frame(Vec::new());
            assert_eq!(look.modal.active_tab, SettingsTab::ALL[reached]);
            reached += 1;
            if reached == SettingsTab::ALL.len() {
                break;
            }
        }
        assert_eq!(reached, SettingsTab::ALL.len(), "{profile:?}");
    }
}

/// The label of `tab` in the strip, if any of it can be seen.
fn in_strip(look: &Look, seen: &[Seen], tab: SettingsTab) -> Option<Seen> {
    let strip = look.strip();
    seen.iter()
        .find(|seen| seen.text == tab.label() && strip.contains(seen.place.center()))
        .filter(|seen| seen.clip.intersects(seen.place))
        .cloned()
}

fn click(look: &mut Look, pos: egui::Pos2) {
    let button = |pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    look.frame(vec![egui::Event::PointerMoved(pos)]);
    look.frame(vec![button(true)]);
    look.frame(vec![button(false)]);
    for _ in 0..30 {
        look.frame(Vec::new());
    }
}

/// A click shows a tab, and one that was cut off by the edge comes into view.
#[test]
fn a_click_shows_a_tab() {
    for profile in PROFILES {
        let mut cut_off = 0;
        for tab in SettingsTab::ALL {
            for width in [270.0, 300.0] {
                let mut look = Look::new(profile, all_themes()[0], egui::vec2(width, 500.0));
                let seen = look.show(SettingsTab::Cursor, 30);
                let Some(label) = in_strip(&look, &seen, tab) else {
                    continue;
                };
                let visible = label.place.intersect(label.clip);
                if visible.width() < 2.0 {
                    continue;
                }
                cut_off += usize::from(!label.clip.contains_rect(label.place));
                click(&mut look, visible.center());
                assert_eq!(look.modal.active_tab, tab, "{profile:?} {width}");
                let seen = look.frame(Vec::new());
                let label = in_strip(&look, &seen, tab).expect("it is in view");
                assert!(label.clip.contains_rect(label.place), "{label:?}");
            }
        }
        assert!(cut_off > 0, "setup: {profile:?} had no tab at the edge");
    }
}

/// The active tab stays in view when the window gets narrower, and when the
/// drafted profile makes the tabs before it wider.
#[test]
fn the_active_tab_stays_in_view_when_the_strip_changes() {
    for active in [
        SettingsTab::Tabs,
        SettingsTab::Security,
        SettingsTab::Startup,
    ] {
        for (from, to) in [(1100.0, 600.0), (700.0, 600.0), (2000.0, 300.0)] {
            let mut look = Look::new(PROFILES[0], all_themes()[0], egui::vec2(from, 500.0));
            look.show(active, 30);
            look.size.x = to;
            let seen = look.show(active, 30);
            let label = in_strip(&look, &seen, active).expect("it is in view");
            assert!(
                label.clip.contains_rect(label.place),
                "{from} {to}: {label:?}"
            );
        }
    }
    for active in [SettingsTab::Ui, SettingsTab::Tabs, SettingsTab::Security] {
        for width in [500.0, 600.0] {
            let mut look = Look::new(PROFILES[0], all_themes()[0], egui::vec2(width, 500.0));
            look.show(active, 30);
            look.modal.draft.chrome.profile = StyleProfile::Retro;
            let gui_theme = StyleProfile::Retro.defaults();
            apply_chrome(&look.ctx, &gui_theme, all_themes()[0], 1.0);
            let seen = look.show(active, 30);
            let label = in_strip(&look, &seen, active).expect("it is in view");
            assert!(label.clip.contains_rect(label.place), "{width}: {label:?}");
        }
    }
}

/// A new Settings window starts with its strip at the beginning, whatever the
/// last one was scrolled to.
#[test]
fn a_reopened_window_has_its_tab_in_view() {
    let size = egui::vec2(300.0, 500.0);
    let mut look = Look::new(PROFILES[0], all_themes()[0], size);
    look.show(SettingsTab::Startup, 30);
    let mut new = Look::new(PROFILES[0], all_themes()[0], size);
    std::mem::swap(&mut look.modal, &mut new.modal);
    let (mut look, _last) = (new, look);
    look.modal.open(&Config::default(), Vec::new());

    let seen = look.show(SettingsTab::Startup, 30);

    let label = in_strip(&look, &seen, SettingsTab::Startup).expect("it is in view");
    assert!(label.clip.contains_rect(label.place), "{label:?}");
}

/// The strip's scroll bar has room of its own below the tabs.
#[test]
fn the_strips_scroll_bar_is_not_over_the_tabs() {
    for profile in PROFILES {
        let [without, with] = [2000.0, 300.0].map(|width| {
            let mut look = Look::new(profile, all_themes()[0], egui::vec2(width, 500.0));
            let seen = look.show(SettingsTab::Font, 30);
            let content = seen.iter().find(|seen| seen.text == "Font Family:");
            content.expect("the tab is painted").clip.top()
        });
        assert!(with - without >= 6.0, "{profile:?}: {without} {with}");
    }
}

/// Settings with something in every list, so that every field there is drawn.
const EVERY_FIELD: &str = r##"
[custom_themes.mine]
foreground = "#ffffff"
background = "#000000"
ansi = [
    "#000000", "#110000", "#220000", "#330000", "#440000", "#550000", "#660000", "#770000",
    "#880000", "#990000", "#aa0000", "#bb0000", "#cc0000", "#dd0000", "#ee0000", "#ff0000",
]

[presets.work]
shell = "/bin/zsh"

[presets.work.env]
EDITOR = "vi"
"##;

/// Every field of the Settings window pads its text as the profile says, and is
/// inside the window at the width Settings opens in, with what shares its row.
#[test]
fn every_field_has_the_profiles_padding_and_fits() {
    for profile in PROFILES {
        let config = Config::from_toml_str(EVERY_FIELD).expect("the config loads");
        let size = egui::vec2(600.0, 8000.0);
        let mut look = Look::with(config, profile, all_themes()[0], size);
        look.ctx.enable_accesskit();
        let padding = look.ctx.global_style().spacing.button_padding;
        let mut counted = Vec::new();
        for tab in SettingsTab::ALL {
            let mut seen = look.show(tab, 30);
            if tab == SettingsTab::Theme {
                let rows = seen.iter().filter(|seen| seen.text == "mine");
                let row = rows.map(|seen| seen.place.center()).next();
                let at = row.expect("the custom theme is listed");
                look.frame(vec![egui::Event::PointerMoved(at)]);
                for pressed in [true, false] {
                    look.frame(vec![egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }]);
                }
                seen = look.show(tab, 30);
            }
            let tree = look.tree.take().expect("a tree");
            let fields = fields_of(&tree);
            for field in &fields {
                let case = format!("{profile:?} {tab:?}: {field:?}");
                assert!(
                    seen.iter().any(|seen| is_padded(*field, seen.at, padding)),
                    "{case}"
                );
                assert!(field.right() <= 600.0, "{case}");
                let row = tree.nodes.iter().filter_map(|(_, node)| {
                    (node.role() == egui::accesskit::Role::Button)
                        .then(|| accessible_rect(node))
                        .flatten()
                });
                for button in row.filter(|rect| rect.y_range().contains(field.center().y)) {
                    assert!(button.right() <= 600.0, "{case} beside {button:?}");
                }
            }
            counted.push((tab, fields.len()));
        }
        let of = |tab| {
            counted
                .iter()
                .find(|(other, _)| *other == tab)
                .map_or(0, |(_, n)| *n)
        };
        assert!(of(SettingsTab::Theme) >= 2, "the theme editor: {counted:?}");
        assert!(of(SettingsTab::Presets) >= 5, "{counted:?}");
        let others = counted
            .iter()
            .filter(|(tab, _)| ![SettingsTab::Theme, SettingsTab::Presets].contains(tab));
        assert!(others.map(|(_, n)| n).sum::<usize>() >= 18, "{counted:?}");
    }
}
