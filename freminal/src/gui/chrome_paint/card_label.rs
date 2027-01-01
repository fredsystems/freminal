// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A short text on a card in the middle of an area.

use super::surface::card_frame;

/// Draw `text` at `size` points on a card in the middle of `area`, at
/// `opacity` from 1, opaque, to 0, where nothing is drawn.
///
/// The card's fill is opaque before `opacity` is applied, so the text is as
/// legible over a busy terminal as it is in a window. The opacity applies to
/// the shadow, the fill, the border and the text alike. Nothing is drawn
/// outside `area`, not even the shadow.
///
/// `id` names the label to screen readers. The label senses nothing: a click
/// or a hover on it belongs to what is under it.
pub(in crate::gui) fn card_label(
    ui: &egui::Ui,
    id: egui::Id,
    area: egui::Rect,
    text: &str,
    size: f32,
    opacity: f32,
) {
    let mut painter = ui.painter_at(area);
    painter.multiply_opacity(opacity);
    if painter.opacity() <= 0.0 {
        return;
    }
    let ink = ui.visuals().text_color();
    let family = egui::TextStyle::Button.resolve(ui.style()).family;
    let galley = painter.layout_no_wrap(text.to_owned(), egui::FontId::new(size, family), ink);
    let content = egui::Align2::CENTER_CENTER.anchor_size(area.center(), galley.size());
    let card = card_frame(ui);
    painter.add(card.paint(content));
    painter.galley(content.min, galley, ink);
    ui.interact(
        card.widget_rect(content).intersect(area),
        id,
        egui::Sense::empty(),
    )
    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), text));
}

#[cfg(test)]
mod tests {
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::{CATPPUCCIN_MOCHA, ThemePalette, all_themes};

    use super::card_label;
    use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};

    const PROFILES: [StyleProfile; 2] = [StyleProfile::Modern, StyleProfile::Retro];

    const AREA: egui::Rect = egui::Rect {
        min: egui::pos2(100.0, 50.0),
        max: egui::pos2(500.0, 350.0),
    };

    /// A context styled by `profile` and `theme`, over a background that is
    /// mostly see-through.
    fn styled(profile: StyleProfile, theme: &ThemePalette) -> egui::Context {
        let ctx = egui::Context::default();
        let gui_theme = profile.defaults();
        ctx.all_styles_mut(|style| {
            style.visuals = build_visuals(&gui_theme, theme, 0.3);
            apply_chrome_spacing(style, &gui_theme);
        });
        ctx
    }

    /// What one frame with the label painted.
    struct Painted {
        /// The card's shadow and the card, in that order.
        rects: Vec<egui::epaint::RectShape>,
        /// The text, its colour and its typeface.
        texts: Vec<(String, egui::Color32, egui::FontFamily)>,
        /// The part of the screen each shape is confined to.
        clips: Vec<egui::Rect>,
        /// The strongest alpha of any vertex.
        strongest: u8,
    }

    fn flatten(shape: egui::Shape, painted: &mut Painted) {
        match shape {
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    flatten(shape, painted);
                }
            }
            egui::Shape::Rect(rect) => painted.rects.push(rect),
            egui::Shape::Text(text) => {
                let format = &text.galley.job.sections[0].format;
                painted.texts.push((
                    text.galley.text().to_owned(),
                    format.color,
                    format.font_id.family.clone(),
                ));
            }
            _ => {}
        }
    }

    fn paint(ctx: &egui::Context, area: egui::Rect, opacity: f32) -> Painted {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            card_label(
                ui,
                egui::Id::unique("label"),
                area,
                "A label",
                20.0,
                opacity,
            );
        });
        let shapes = std::mem::take(&mut output.shapes);
        output.drop_without_applying_deltas();
        let strongest = ctx
            .tessellate(shapes.clone(), 1.0)
            .into_iter()
            .filter_map(|primitive| match primitive.primitive {
                egui::epaint::Primitive::Mesh(mesh) => {
                    mesh.vertices.iter().map(|vertex| vertex.color.a()).max()
                }
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let mut painted = Painted {
            rects: Vec::new(),
            texts: Vec::new(),
            clips: Vec::new(),
            strongest,
        };
        for clipped in shapes {
            if !matches!(clipped.shape, egui::Shape::Noop) {
                painted.clips.push(clipped.clip_rect);
                flatten(clipped.shape, &mut painted);
            }
        }
        painted
    }

    /// The WCAG contrast of two opaque colours.
    fn contrast(a: egui::Color32, b: egui::Color32) -> f32 {
        let luminance = |c: egui::Color32| {
            let linear = egui::Rgba::from(c);
            0.0722_f32.mul_add(
                linear.b(),
                0.2126_f32.mul_add(linear.r(), 0.7152 * linear.g()),
            )
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn the_text_is_legible_on_its_opaque_card_in_every_theme_and_both_profiles() {
        for theme in all_themes() {
            for profile in PROFILES {
                let painted = paint(&styled(profile, theme), AREA, 1.0);
                let card = painted.rects.last().expect("the card");
                assert_eq!(card.fill.a(), 255, "{} {profile:?}", theme.slug);
                let (_, ink, _) = painted.texts.first().expect("the text");
                let ratio = contrast(*ink, card.fill);
                assert!(ratio >= 4.5, "{} {profile:?}: {ratio:.2}", theme.slug);
            }
        }
    }

    /// Why the text is on a card and not straight on a scrim: over content of
    /// any colour, a scrim would have to hide nearly all of it first.
    #[test]
    fn without_the_card_the_text_would_need_a_scrim_that_hides_the_terminal() {
        for slug in ["solarized-light", "everforest-light", "solarized-dark"] {
            let theme = freminal_common::themes::by_slug(slug).expect("a bundled theme");
            let ctx = styled(StyleProfile::Modern, theme);
            let visuals = ctx.global_style().visuals.clone();
            let legible = |percent: u8| {
                let strength = f32::from(percent) / 100.0;
                [egui::Color32::BLACK, egui::Color32::WHITE]
                    .into_iter()
                    .all(|content| {
                        let under = content.lerp_to_gamma(visuals.window_fill, strength);
                        contrast(visuals.text_color(), under) >= 4.5
                    })
            };
            let needed = (0..=100).find(|percent| legible(*percent));
            assert!(
                needed.is_some_and(|percent| percent >= 90),
                "{slug}: {needed:?}"
            );
        }
    }

    #[test]
    fn the_label_is_in_the_typeface_of_the_chrome_style() {
        for (profile, family) in [
            (StyleProfile::Modern, egui::FontFamily::Proportional),
            (StyleProfile::Retro, egui::FontFamily::Monospace),
        ] {
            let painted = paint(&styled(profile, &CATPPUCCIN_MOCHA), AREA, 1.0);
            let (text, _, drawn) = painted.texts.first().expect("the text");
            assert_eq!((text.as_str(), drawn), ("A label", &family), "{profile:?}");
        }
    }

    #[test]
    fn the_label_is_centred_and_nothing_of_it_leaves_its_area() {
        let narrow = egui::Rect::from_center_size(AREA.center(), egui::vec2(30.0, 20.0));
        for profile in PROFILES {
            let ctx = styled(profile, &CATPPUCCIN_MOCHA);
            for area in [AREA, narrow] {
                let painted = paint(&ctx, area, 1.0);
                let card = painted.rects.last().expect("the card");
                let off = card.rect.center() - area.center();
                assert!(off.length() < 1.0, "{profile:?} {area:?}: {off:?}");
                assert!(
                    painted.clips.iter().all(|clip| area.contains_rect(*clip)),
                    "{profile:?}: {:?}",
                    painted.clips
                );
            }
        }
    }

    #[test]
    fn the_whole_label_fades_together_and_is_gone_at_zero() {
        for profile in PROFILES {
            let ctx = styled(profile, &CATPPUCCIN_MOCHA);
            let opaque = paint(&ctx, AREA, 1.0);
            assert_eq!(opaque.strongest, 255, "{profile:?}");
            for (opacity, most) in [(0.75, 192), (0.5, 128), (0.25, 64), (0.01, 3)] {
                let painted = paint(&ctx, AREA, opacity);
                assert!(
                    painted.strongest > 0 && painted.strongest <= most,
                    "{profile:?} at {opacity}: {}",
                    painted.strongest
                );
            }
            let gone = paint(&ctx, AREA, 0.0);
            assert_eq!(gone.strongest, 0, "{profile:?}");
            assert!(gone.clips.is_empty(), "{profile:?}: nothing is drawn");
        }
    }

    /// The text and place a screen reader is given for a label at `opacity`.
    fn named(opacity: f32) -> Option<(String, egui::accesskit::Rect)> {
        let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
        ctx.enable_accesskit();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            card_label(
                ui,
                egui::Id::unique("label"),
                AREA,
                "A label",
                20.0,
                opacity,
            );
        });
        let update = output.platform_output.accesskit_update.take();
        output.drop_without_applying_deltas();
        update
            .expect("accesskit is enabled")
            .nodes
            .into_iter()
            .map(|(_, node)| node)
            .find(|node| node.role() == egui::accesskit::Role::Label)
            .map(|node| {
                let text = node.label().or_else(|| node.value()).unwrap_or_default();
                (
                    text.to_owned(),
                    node.bounds().expect("the label has a place"),
                )
            })
    }

    #[test]
    fn a_screen_reader_finds_the_label_while_it_is_drawn() {
        let (text, place) = named(1.0).expect("the label is in the tree");
        assert_eq!(text, "A label");
        assert!(place.x0 > 100.0 && place.x1 < 500.0, "{place:?}");
        assert!(place.y0 > 50.0 && place.y1 < 350.0, "{place:?}");
        assert!(
            named(0.0).is_none(),
            "nothing is named once nothing is drawn"
        );
    }

    #[test]
    fn the_pointer_on_the_label_belongs_to_what_is_under_it() {
        let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
        let frame = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let mut under = None;
            ctx.run_ui(raw, |ui| {
                under = Some(ui.interact(
                    AREA,
                    egui::Id::unique("under"),
                    egui::Sense::click_and_drag(),
                ));
                card_label(ui, egui::Id::unique("label"), AREA, "A label", 20.0, 1.0);
            })
            .drop_without_applying_deltas();
            under.expect("the frame ran")
        };
        let button = |pressed| egui::Event::PointerButton {
            pos: AREA.center(),
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        frame(Vec::new());
        frame(vec![egui::Event::PointerMoved(AREA.center())]);
        assert!(frame(Vec::new()).hovered());
        frame(vec![button(true)]);
        assert!(frame(vec![button(false)]).clicked());
    }
}
