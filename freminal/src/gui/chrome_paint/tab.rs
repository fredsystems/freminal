// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a tab looks like: shared by the tab bar of a terminal window, whose
//! tabs hold more than a label, and the tabs of the Settings window.

use crate::gui::chrome_damage::TabActivity;
use crate::gui::hover_cursor::HoverAffordance;

use super::row::focus_ring;
use super::surface::{ChromeShape, SurfaceLook};

/// The look of a tab at rest: selected if it is the active one, else idle.
pub(in crate::gui) const fn resting_look(activity: TabActivity) -> SurfaceLook {
    match activity {
        TabActivity::Active => SurfaceLook::Selected,
        TabActivity::Background => SurfaceLook::Idle,
    }
}

/// The text colour of a tab drawn in `look`: each look's fill has a colour
/// that is legible on it. A belled tab keeps it: the bell is marked by its
/// icon and the underline, because in some themes the warning colour is not
/// legible as text.
pub(in crate::gui) fn tab_text_color(ui: &egui::Ui, look: SurfaceLook) -> egui::Color32 {
    let v = ui.visuals();
    match look {
        SurfaceLook::Selected => v.selection.stroke.color,
        SurfaceLook::Hovered => v.widgets.hovered.fg_stroke.color,
        SurfaceLook::Idle => v.widgets.inactive.fg_stroke.color,
    }
}

/// Draw a tab that holds `label` and nothing else, as wide as the label needs.
///
/// Its size is the same in every look. With the keyboard focus a background
/// tab looks hovered, and the active one has a ring inside it.
pub(in crate::gui) fn label_tab(
    ui: &mut egui::Ui,
    shape: ChromeShape,
    activity: TabActivity,
    label: &str,
) -> egui::Response {
    let font = egui::TextStyle::Button.resolve(ui.style());
    // The colour is known once the response is.
    let uncoloured = egui::Color32::PLACEHOLDER;
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font, uncoloured);
    let margin = shape.item_frame(ui, SurfaceLook::Idle).total_margin();
    let line = galley.size().y.max(ui.spacing().interact_size.y);
    let size = egui::vec2(galley.size().x, line) + margin.sum();
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::Button,
            ui.is_enabled(),
            activity == TabActivity::Active,
            label,
        )
    });

    let look = match resting_look(activity) {
        SurfaceLook::Idle if response.hovered() || response.has_focus() => SurfaceLook::Hovered,
        resting => resting,
    };
    let ink = tab_text_color(ui, look);
    let content = rect - margin;
    ui.painter().add(shape.item_frame(ui, look).paint(content));
    if look == SurfaceLook::Selected && response.has_focus() {
        focus_ring(ui, shape, rect, ink);
    }
    let top = content.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(content.left(), top), galley, ink);
    response.clickable()
}

#[cfg(test)]
mod tests {
    use egui::epaint::Shape;
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::{CATPPUCCIN_MOCHA, ONE_DARK};

    use super::label_tab;
    use crate::gui::chrome_damage::TabActivity;
    use crate::gui::chrome_paint::surface::ChromeShape;
    use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};

    const PROFILES: [StyleProfile; 2] = [StyleProfile::Modern, StyleProfile::Retro];

    struct Drawn {
        response: egui::Response,
        rects: Vec<egui::epaint::RectShape>,
        text: egui::epaint::TextShape,
        selected: Option<bool>,
        cursor: egui::CursorIcon,
    }

    fn styled(profile: StyleProfile) -> egui::Context {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let gui_theme = profile.defaults();
        ctx.global_style_mut(|style| {
            style.visuals = build_visuals(&gui_theme, &CATPPUCCIN_MOCHA, 1.0);
            apply_chrome_spacing(style, &gui_theme);
        });
        ctx
    }

    fn draw(
        ctx: &egui::Context,
        (profile, activity): (StyleProfile, TabActivity),
        label: &str,
        events: Vec<egui::Event>,
    ) -> Drawn {
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut response = None;
        let mut output = ctx.run_ui(raw, |ui| {
            response = Some(label_tab(ui, ChromeShape::of(profile), activity, label));
        });
        let selected = output.platform_output.accesskit_update.take();
        let selected = selected
            .expect("an accessibility tree")
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(label))
                    .then(|| node.toggled() == Some(egui::accesskit::Toggled::True))
            });
        let mut rects = Vec::new();
        let mut text = None;
        for clipped in std::mem::take(&mut output.shapes) {
            match clipped.shape {
                Shape::Rect(rect) => rects.push(rect),
                Shape::Text(shape) => text = Some(shape),
                _ => {}
            }
        }
        let cursor = output.platform_output.cursor_icon;
        output.drop_without_applying_deltas();
        Drawn {
            response: response.expect("the frame ran"),
            rects,
            text: text.expect("the label is painted"),
            selected,
            cursor,
        }
    }

    #[test]
    fn no_state_moves_or_resizes_a_tab() {
        for profile in PROFILES {
            let ctx = styled(profile);
            let rest = draw(&ctx, (profile, TabActivity::Background), "Bell", Vec::new());
            let over = egui::Event::PointerMoved(rest.response.rect.center());
            draw(&ctx, (profile, TabActivity::Background), "Bell", vec![over]);
            let hovered = draw(&ctx, (profile, TabActivity::Background), "Bell", Vec::new());
            let active = draw(&ctx, (profile, TabActivity::Active), "Bell", Vec::new());
            assert!(hovered.response.hovered(), "setup");
            assert_eq!(hovered.cursor, egui::CursorIcon::PointingHand);
            for other in [&hovered, &active] {
                assert_eq!(other.response.rect, rest.response.rect, "{profile:?}");
                assert_eq!(other.text.pos, rest.text.pos, "{profile:?}");
                assert_ne!(other.rects[0].fill, rest.rects[0].fill, "{profile:?}");
            }
            assert_ne!(hovered.rects[0].fill, active.rects[0].fill, "{profile:?}");
            assert_eq!(rest.selected, Some(false));
            assert_eq!(active.selected, Some(true));
        }
    }

    /// The colour the label is painted in goes with the fill behind it.
    #[test]
    fn a_label_has_the_colour_made_for_its_fill() {
        for profile in PROFILES {
            let ctx = styled(profile);
            // In many themes the two colours are the same one.
            let v = build_visuals(&profile.defaults(), &ONE_DARK, 1.0);
            ctx.global_style_mut(|style| style.visuals = v.clone());
            assert_ne!(
                v.widgets.hovered.fg_stroke.color, v.widgets.inactive.fg_stroke.color,
                "setup"
            );
            let background = (profile, TabActivity::Background);
            let rest = draw(&ctx, background, "Bell", Vec::new());
            assert_eq!(rest.text.fallback_color, v.widgets.inactive.fg_stroke.color);
            let active = draw(&ctx, (profile, TabActivity::Active), "Bell", Vec::new());
            assert_eq!(active.text.fallback_color, v.selection.stroke.color);

            ctx.memory_mut(|memory| memory.request_focus(rest.response.id));
            let focused = draw(&ctx, background, "Bell", Vec::new());
            ctx.memory_mut(|memory| memory.surrender_focus(rest.response.id));
            let over = egui::Event::PointerMoved(rest.response.rect.center());
            draw(&ctx, background, "Bell", vec![over]);
            let hovered = draw(&ctx, background, "Bell", Vec::new());
            for drawn in [focused, hovered] {
                assert_eq!(drawn.rects[0].fill, v.widgets.hovered.bg_fill, "setup");
                assert_eq!(drawn.text.fallback_color, v.widgets.hovered.fg_stroke.color);
            }
        }
    }

    #[test]
    fn the_focus_can_be_seen_on_every_tab() {
        for profile in PROFILES {
            for activity in [TabActivity::Active, TabActivity::Background] {
                let ctx = styled(profile);
                let rest = draw(&ctx, (profile, activity), "Bell", Vec::new());
                ctx.memory_mut(|memory| memory.request_focus(rest.response.id));
                let focused = draw(&ctx, (profile, activity), "Bell", Vec::new());
                assert_ne!(focused.rects, rest.rects, "{profile:?} {activity:?}");
                assert_eq!(focused.response.rect, rest.response.rect);
                if activity == TabActivity::Active {
                    let ring = focused.rects.last().expect("a ring").rect.shrink(1.0);
                    let text = focused.text.visual_bounding_rect();
                    assert!(ring.contains_rect(text), "{ring:?} on {text:?}");
                }
            }
        }
    }

    /// A tab holds the whole of its label on one line, however long a
    /// translation makes it.
    #[test]
    fn a_tab_is_as_wide_as_its_label_needs() {
        for profile in PROFILES {
            for label in ["UI", "Shell Integration", "Benachrichtigungseinstellungen"] {
                let ctx = styled(profile);
                let drawn = draw(&ctx, (profile, TabActivity::Background), label, Vec::new());
                let text = drawn.text.visual_bounding_rect();
                let frame = drawn.rects[0].rect;
                assert!(
                    frame.shrink2(egui::vec2(6.0, 0.0)).contains_rect(text),
                    "{label}"
                );
                assert!(frame.width() - text.width() < 24.0, "{label}: {frame:?}");
                assert!(!drawn.text.galley.elided, "{label}");
                assert_eq!(drawn.text.galley.rows.len(), 1, "{label}");
            }
        }
    }
}
