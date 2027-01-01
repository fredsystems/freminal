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
use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};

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
}

struct Look {
    ctx: egui::Context,
    modal: SettingsModal,
    size: Vec2,
    window_fill: Color32,
    /// Every filled or outlined shape of the last frame.
    rects: Vec<egui::epaint::RectShape>,
    _dir: freminal_common::test_temp::TempDir,
}

impl Look {
    fn new(profile: StyleProfile, theme: &ThemePalette, size: Vec2) -> Self {
        let ctx = egui::Context::default();
        let gui_theme = profile.defaults();
        ctx.global_style_mut(|style| {
            style.visuals = build_visuals(&gui_theme, theme, 1.0);
            apply_chrome_spacing(style, &gui_theme);
        });
        // Without a file it can write, Settings is read-only and all faded.
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "").expect("write the config");
        let mut modal = SettingsModal::new(Some(path));
        let mut config = Config::default();
        config.chrome.profile = profile;
        modal.open(&config, Vec::new());
        let window_fill = ctx.global_style().visuals.panel_fill;
        Self {
            ctx,
            modal,
            size,
            window_fill,
            rects: Vec::new(),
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
                    fills.push((rect.rect.intersect(clip), rect.fill));
                }
                self.rects.push(rect.clone());
            }
            Shape::Text(text) => {
                let place = text.visual_bounding_rect();
                let format = text.galley.job.sections.first().map(|first| &first.format);
                let own = format
                    .map(|format| format.color)
                    .filter(|&color| color != Color32::PLACEHOLDER);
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
                        .unwrap_or(text.fallback_color),
                    ground: ground.unwrap_or(self.window_fill),
                    elided: text.galley.elided,
                    size: format.map_or(0.0, |format| format.font_id.size),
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
fn may_be_faint(seen: &Seen) -> bool {
    [
        "Trail Duration (ms):",
        "150",
        "app:^slack$",
        "red@0.5",
        "The quick brown fox",
    ]
    .iter()
    .any(|text| seen.text.starts_with(text))
}

/// Every text on every tab contrasts with what it is on, as it is painted: in
/// every theme and both profiles, with the pointer away.
///
/// This is not a look at what a person makes of it. It does not say that help
/// text is easy to tell from a label, or that a heading stands out.
#[test]
fn all_text_is_legible_in_every_theme() {
    for profile in PROFILES {
        for theme in all_themes() {
            // Wide enough for every tab's label to be painted.
            let mut look = Look::new(profile, theme, egui::vec2(2000.0, 8000.0));
            for tab in SettingsTab::ALL {
                let seen = look.show(tab, 1);
                for group in SettingsGroup::ALL.iter().filter(|group| group.tab() == tab) {
                    let heading =
                        look.ctx.global_style().text_styles[&egui::TextStyle::Heading].size;
                    assert!(
                        seen.iter().any(|seen| {
                            seen.text == group.label() && (seen.size - heading).abs() < 0.1
                        }),
                        "{group:?} is not painted as a heading"
                    );
                }
                for seen in seen.iter().filter(|seen| !may_be_faint(seen)) {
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
