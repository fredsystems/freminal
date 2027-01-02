// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A full-width row of a list the user picks from.

use crate::gui::hover_cursor::HoverAffordance;

use super::surface::{ChromeShape, SurfaceLook, clipped_row, item_stroke_width};

/// What a row is, apart from where the pointer is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum RowState {
    /// The chosen row.
    Selected,
    /// A row that can be chosen.
    Idle,
    /// A row that is listed but cannot be chosen now.
    Disabled,
}

/// What a row says: the text it shows, and what assistive technology calls it
/// where that text alone would not tell the row from another.
///
/// Anything that converts to [`egui::WidgetText`] is a label named by its text.
pub(in crate::gui) struct RowLabel {
    text: egui::WidgetText,
    name: Option<String>,
}

impl RowLabel {
    /// A row that shows `text` and is called `name` by assistive technology.
    pub(in crate::gui) fn named(
        text: impl Into<egui::WidgetText>,
        name: impl Into<String>,
    ) -> Self {
        Self {
            text: text.into(),
            name: Some(name.into()),
        }
    }
}

impl<T: Into<egui::WidgetText>> From<T> for RowLabel {
    fn from(text: T) -> Self {
        Self {
            text: text.into(),
            name: None,
        }
    }
}

/// Whether Tab reaches a row. A row it skips still takes clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum TabStop {
    Stop,
    /// A row that is not a stop cannot hold the keyboard focus either: it
    /// gives the focus up when it is drawn.
    Skipped,
}

/// The text colour of a row drawn in `look`.
fn row_ink(ui: &egui::Ui, shape: ChromeShape, look: SurfaceLook) -> egui::Color32 {
    let v = ui.visuals();
    match (look, shape) {
        (SurfaceLook::Selected, _) => v.selection.stroke.color,
        (SurfaceLook::Hovered, _) => v.widgets.hovered.fg_stroke.color,
        // A hard row is filled at rest; a soft one sits on what is behind it,
        // as a plain label does.
        (SurfaceLook::Idle, ChromeShape::Hard) => v.widgets.inactive.fg_stroke.color,
        (SurfaceLook::Idle, ChromeShape::Soft) => v.widgets.noninteractive.fg_stroke.color,
    }
}

/// Draw a ring in `ink` just inside the border of the item at `rect`. It is in
/// the item's padding, so nothing moves.
///
/// A hard item's border is in `ink` too. One point between them can be rounded
/// away on a display with one pixel to the point, so there are two.
pub(super) fn focus_ring(ui: &egui::Ui, shape: ChromeShape, rect: egui::Rect, ink: egui::Color32) {
    let gap = match shape {
        ChromeShape::Soft => 1.0,
        ChromeShape::Hard => 2.0,
    };
    let inset = item_stroke_width(ui) + gap;
    ui.painter().rect_stroke(
        rect.shrink(inset),
        egui::epaint::CornerRadiusF32::from(shape.item_radius(ui))
            - egui::epaint::CornerRadiusF32::same(inset),
        egui::Stroke::new(1.0, ink),
        egui::StrokeKind::Inside,
    );
}

/// Draw one row of a list, as wide as `ui` has room for, and return its
/// response.
///
/// The row is one line tall in every state, so a list never moves as the
/// pointer or the selection goes through it. `label` is cut with an ellipsis
/// where it does not fit. `trailing` is laid out from the row's right edge
/// inwards, in the row's text colour, and `label` has the room it leaves; a
/// row with nothing there passes `|_| {}`.
///
/// Under the pointer, or with the keyboard focus, an idle row takes the hover
/// fill. A selected one keeps its own, and the focus puts a ring inside it: in
/// a list where moving also selects, nothing else says the focus is there. A
/// disabled row is faded and never reports a click. With the pointer over a
/// label that was cut, a tooltip says all of it, in every state.
pub(in crate::gui) fn item_row(
    ui: &mut egui::Ui,
    shape: ChromeShape,
    state: RowState,
    label: impl Into<RowLabel>,
    trailing: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    draw_row(ui, shape, state, TabStop::Stop, label.into(), trailing)
}

/// [`item_row`] for a list that says which of its rows Tab reaches.
///
/// A skipped row still offers assistive technology the focus, and the list has
/// to give it on request.
pub(in crate::gui) fn item_row_with_stop(
    ui: &mut egui::Ui,
    shape: ChromeShape,
    state: RowState,
    stop: TabStop,
    label: impl Into<RowLabel>,
    trailing: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    draw_row(ui, shape, state, stop, label.into(), trailing)
}

fn draw_row(
    ui: &mut egui::Ui,
    shape: ChromeShape,
    state: RowState,
    stop: TabStop,
    label: RowLabel,
    trailing: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let RowLabel { text: label, name } = label;
    let enabled = state != RowState::Disabled;
    ui.add_enabled_ui(enabled, |ui| {
        let font = egui::TextStyle::Button;
        let line = ui
            .text_style_height(&font)
            .max(ui.spacing().interact_size.y);
        let margin = shape.item_frame(ui, SurfaceLook::Idle).total_margin();
        let size = egui::vec2(ui.available_width(), line + margin.sum().y);
        let sense = match stop {
            TabStop::Stop => egui::Sense::click(),
            TabStop::Skipped => egui::Sense::CLICK,
        };
        let (rect, response) = ui.allocate_exact_size(size, sense);
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::Role::Button,
                ui.is_enabled(),
                state == RowState::Selected,
                name.as_deref().unwrap_or_else(|| label.text()),
            )
        });
        // egui offers this only for what it can focus itself. The list obeys
        // the request for a row Tab skips.
        if stop == TabStop::Skipped && ui.is_enabled() {
            ui.ctx().accesskit_node_builder(response.id, |node| {
                node.add_action(egui::accesskit::Action::Focus);
            });
        }
        if !ui.is_rect_visible(rect) {
            return response.clickable_when(enabled);
        }

        let look = if state == RowState::Selected {
            SurfaceLook::Selected
        } else if response.hovered() || response.has_focus() {
            SurfaceLook::Hovered
        } else {
            SurfaceLook::Idle
        };
        let ink = row_ink(ui, shape, look);
        let content = rect - margin;
        ui.painter().add(shape.item_frame(ui, look).paint(content));
        if state == RowState::Selected && response.has_focus() {
            focus_ring(ui, shape, rect, ink);
        }

        let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(content));
        let style = inside.style_mut();
        style.visuals.override_text_color = Some(ink);
        // Text that can be selected would take the row's clicks.
        style.interaction.selectable_labels = false;
        let right_to_left = egui::Layout::right_to_left(egui::Align::Center);
        let cut = clipped_row(&mut inside, right_to_left, |row| {
            trailing(row);
            let room = row.available_rect_before_wrap();
            let galley = label.into_galley(
                row,
                Some(egui::TextWrapMode::Truncate),
                room.width().max(0.0),
                font,
            );
            let top = room.center().y - galley.size().y / 2.0;
            let whole = galley.elided.then(|| galley.text().to_owned());
            row.painter()
                .galley(egui::pos2(content.left(), top), galley, ink);
            // What stands at the right may have a tooltip of its own.
            let over = egui::Rect::from_x_y_ranges(rect.left()..=room.right(), rect.y_range());
            whole.filter(|_| row.rect_contains_pointer(over))
        });
        let response = response.clickable_when(enabled);
        match cut {
            Some(whole) if enabled => response.on_hover_text(whole),
            Some(whole) => response.on_disabled_hover_text(whole),
            None => response,
        }
    })
    .inner
}

#[cfg(test)]
mod tests {
    use egui::epaint::{RectShape, Shape, TextShape};
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::{CATPPUCCIN_MOCHA, ThemePalette, all_themes};

    use super::{RowLabel, RowState, TabStop, item_row, item_row_with_stop};
    use crate::gui::chrome_paint::surface::ChromeShape;
    use crate::gui::chrome_style::{apply_chrome_spacing, build_visuals};

    const PROFILES: [StyleProfile; 2] = [StyleProfile::Modern, StyleProfile::Retro];
    const STATES: [RowState; 3] = [RowState::Selected, RowState::Idle, RowState::Disabled];
    const WIDTH: f32 = 300.0;

    /// What one frame holding one row gave.
    struct Drawn {
        response: egui::Response,
        rects: Vec<RectShape>,
        texts: Vec<TextShape>,
        cursor: egui::CursorIcon,
        /// Every accessible node's name or value, with its selected state.
        nodes: Vec<(String, Option<bool>, bool)>,
    }

    fn styled(profile: StyleProfile, theme: &ThemePalette) -> egui::Context {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let gui_theme = profile.defaults();
        ctx.global_style_mut(|style| {
            style.visuals = build_visuals(&gui_theme, theme, 1.0);
            apply_chrome_spacing(style, &gui_theme);
        });
        ctx
    }

    fn flatten(shape: Shape, drawn: &mut Drawn) {
        match shape {
            Shape::Rect(rect) => drawn.rects.push(rect),
            Shape::Text(text) => drawn.texts.push(text),
            Shape::Vec(shapes) => {
                for shape in shapes {
                    flatten(shape, drawn);
                }
            }
            _ => {}
        }
    }

    /// Draw one row reading `label`, with `trailing` as text at its right.
    fn row(
        ctx: &egui::Context,
        (profile, state): (StyleProfile, RowState),
        (label, trailing): (&str, Option<&str>),
        events: Vec<egui::Event>,
    ) -> Drawn {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDTH, 200.0),
            )),
            events,
            ..Default::default()
        };
        let mut response = None;
        let mut output = ctx.run_ui(raw, |ui| {
            response = Some(item_row(ui, ChromeShape::of(profile), state, label, |ui| {
                if let Some(text) = trailing {
                    ui.label(text);
                }
            }));
        });
        let nodes = output
            .platform_output
            .accesskit_update
            .take()
            .expect("an accessibility tree")
            .nodes
            .iter()
            .filter_map(|(_, node)| {
                let name = node.label().or_else(|| node.value())?.to_owned();
                let pressed = node
                    .toggled()
                    .map(|on| on == egui::accesskit::Toggled::True);
                Some((name, pressed, node.is_disabled()))
            })
            .collect();
        let mut drawn = Drawn {
            response: response.expect("the frame ran"),
            rects: Vec::new(),
            texts: Vec::new(),
            cursor: output.platform_output.cursor_icon,
            nodes,
        };
        for clipped in std::mem::take(&mut output.shapes) {
            flatten(clipped.shape, &mut drawn);
        }
        output.drop_without_applying_deltas();
        drawn
    }

    fn pointer_at(pos: egui::Pos2) -> Vec<egui::Event> {
        vec![egui::Event::PointerMoved(pos)]
    }

    fn click_at(pos: egui::Pos2) -> Vec<egui::Event> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(pos), button(true), button(false)]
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
    fn the_focus_shows_on_a_selected_row_and_moves_nothing() {
        for profile in PROFILES {
            let ctx = styled(profile, &CATPPUCCIN_MOCHA);
            let what = (profile, RowState::Selected);
            let rest = row(&ctx, what, ("name", None), Vec::new());
            ctx.memory_mut(|memory| memory.request_focus(rest.response.id));
            let focused = row(&ctx, what, ("name", None), Vec::new());

            assert_eq!(focused.response.rect, rest.response.rect, "{profile:?}");
            assert_eq!(focused.texts[0].pos, rest.texts[0].pos, "{profile:?}");
            assert_eq!(focused.rects.len(), rest.rects.len() + 1, "{profile:?}");
            let fill = focused.rects[0].fill;
            let ring = &focused.rects[focused.rects.len() - 1];
            let text = focused.texts[0].visual_bounding_rect();
            assert_eq!(ring.fill, egui::Color32::TRANSPARENT, "{profile:?}");
            assert!(ring.stroke.width >= 1.0, "{profile:?}");
            assert_ne!(ring.stroke.color, fill, "{profile:?}");
            assert_eq!(ring.stroke.color.a(), 255, "{profile:?}");
            assert!(focused.response.rect.contains_rect(ring.rect), "{ring:?}");
            assert!(
                ring.rect.shrink(1.0).contains_rect(text),
                "{ring:?} on {text:?}"
            );

            // Clear of the border, by more where the border can be seen.
            let border = &focused.rects[0];
            let least = if border.stroke.color == egui::Color32::TRANSPARENT {
                1.0
            } else {
                2.0
            };
            let inside = border.rect.shrink(border.stroke.width + least - 0.01);
            assert!(inside.contains_rect(ring.rect), "{ring:?} in {border:?}");
            // And as far from it round the corners as along the sides.
            let inset = ring.rect.left() - border.rect.left();
            let round = (f32::from(border.corner_radius.nw) - inset).max(0.0);
            let drawn = f32::from(ring.corner_radius.nw);
            assert!((drawn - round).abs() <= 0.5, "{ring:?} in {border:?}");
        }
    }

    #[test]
    fn a_row_with_the_keyboard_focus_looks_hovered() {
        for profile in PROFILES {
            let ctx = styled(profile, &CATPPUCCIN_MOCHA);
            let draw = |events| row(&ctx, (profile, RowState::Idle), ("a", None), events);
            let rest = draw(Vec::new());
            draw(pointer_at(rest.response.rect.center()));
            let hovered = draw(Vec::new());
            draw(pointer_at(egui::pos2(10.0, 190.0)));
            ctx.memory_mut(|memory| memory.request_focus(rest.response.id));
            let focused = draw(Vec::new());
            assert!(!focused.response.hovered(), "setup: {profile:?}");
            assert_eq!(focused.rects[0].fill, hovered.rects[0].fill, "{profile:?}");
            assert_ne!(focused.rects[0].fill, rest.rects[0].fill, "{profile:?}");
        }
    }

    #[test]
    fn a_row_is_as_wide_as_its_list_and_as_tall_in_every_state() {
        for profile in PROFILES {
            let ctx = styled(profile, &CATPPUCCIN_MOCHA);
            let idle = row(&ctx, (profile, RowState::Idle), ("a", None), Vec::new());
            let rect = idle.response.rect;
            assert!((rect.width() - WIDTH).abs() < 1e-3, "{rect:?}");
            for state in STATES {
                let events = pointer_at(rect.center());
                row(&ctx, (profile, state), ("a", None), events);
                let on = row(&ctx, (profile, state), ("a", Some("Ctrl+A")), Vec::new());
                assert_eq!(on.response.rect, rect, "{profile:?} {state:?}, hovered");
                let events = pointer_at(egui::pos2(10.0, 190.0));
                row(&ctx, (profile, state), ("a", None), events);
                let off = row(&ctx, (profile, state), ("a", None), Vec::new());
                assert_eq!(off.response.rect, rect, "{profile:?} {state:?}");
            }
        }
    }

    #[test]
    fn a_rows_text_is_legible_on_a_card_in_every_theme_unless_it_is_disabled() {
        for profile in PROFILES {
            for theme in all_themes() {
                let ctx = styled(profile, theme);
                let card = ctx.global_style().visuals.window_fill;
                for (state, over) in [
                    (RowState::Selected, false),
                    (RowState::Idle, false),
                    (RowState::Idle, true),
                ] {
                    let rest = row(&ctx, (profile, state), ("name", None), Vec::new());
                    let at = if over {
                        rest.response.rect.center()
                    } else {
                        egui::pos2(10.0, 190.0)
                    };
                    row(&ctx, (profile, state), ("name", None), pointer_at(at));
                    let drawn = row(&ctx, (profile, state), ("name", Some("key")), Vec::new());
                    assert_eq!(drawn.response.hovered(), over, "setup");
                    let fill = drawn.rects[0].fill;
                    let under = if fill == egui::Color32::TRANSPARENT {
                        card
                    } else {
                        fill
                    };
                    assert_eq!(drawn.texts.len(), 2, "the label and the key");
                    for text in &drawn.texts {
                        let ink = text.override_text_color.unwrap_or(text.fallback_color);
                        let ratio = contrast(ink, under);
                        assert!(
                            ratio >= 4.5,
                            "{} {profile:?} {state:?} hovered {over}: {ratio:.2}",
                            theme.slug
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_hovered_look_is_neither_the_idle_nor_the_selected_one() {
        for profile in PROFILES {
            let ctx = styled(profile, &CATPPUCCIN_MOCHA);
            let idle = row(&ctx, (profile, RowState::Idle), ("a", None), Vec::new());
            let selected = row(&ctx, (profile, RowState::Selected), ("a", None), Vec::new());
            let on = pointer_at(idle.response.rect.center());
            row(&ctx, (profile, RowState::Idle), ("a", None), on);
            let hovered = row(&ctx, (profile, RowState::Idle), ("a", None), Vec::new());
            assert_ne!(hovered.rects[0].fill, idle.rects[0].fill);
            assert_ne!(hovered.rects[0].fill, selected.rects[0].fill);
            assert_eq!(hovered.cursor, egui::CursorIcon::PointingHand);
            let still = row(&ctx, (profile, RowState::Selected), ("a", None), Vec::new());
            assert_eq!(still.rects[0].fill, selected.rects[0].fill);
        }
    }

    #[test]
    fn a_click_anywhere_on_a_row_is_the_rows_unless_it_is_disabled() {
        for state in STATES {
            let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
            let of = (StyleProfile::Modern, state);
            let rect = row(&ctx, of, ("a", Some("key")), Vec::new()).response.rect;
            // The label, the bare middle and the trailing text.
            for x in [rect.left() + 12.0, rect.center().x, rect.right() - 14.0] {
                let at = egui::pos2(x, rect.center().y);
                let clicked = row(&ctx, of, ("a", Some("key")), click_at(at));
                assert_eq!(
                    clicked.response.clicked(),
                    state != RowState::Disabled,
                    "{state:?} at {x}"
                );
            }
        }
    }

    #[test]
    fn a_label_too_long_for_the_row_is_cut_before_the_trailing_text() {
        let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
        let of = (StyleProfile::Modern, RowState::Idle);
        let long = "a name far longer than the row it is shown in ".repeat(4);
        let drawn = row(&ctx, of, (&long, Some("Ctrl+A")), Vec::new());
        let find = |wanted: fn(&str) -> bool| {
            drawn
                .texts
                .iter()
                .find(|text| wanted(text.galley.text()))
                .expect("the text is painted")
        };
        let key = find(|text| text == "Ctrl+A");
        let label = find(|text| text != "Ctrl+A");
        assert!(label.galley.elided);
        assert!(label.visual_bounding_rect().right() <= key.pos.x);
        assert!(key.visual_bounding_rect().right() <= drawn.response.rect.right());
    }

    /// How often `whole` is painted in full once the pointer has rested on `at`.
    fn whole_after_resting(
        of: (StyleProfile, RowState),
        (label, trailing): (&str, Option<&str>),
        at: fn(&Drawn) -> egui::Pos2,
        whole: &str,
    ) -> usize {
        let ctx = styled(of.0, &CATPPUCCIN_MOCHA);
        let at = at(&row(&ctx, of, (label, trailing), Vec::new()));
        row(&ctx, of, (label, trailing), pointer_at(at));
        let mut drawn = row(&ctx, of, (label, trailing), Vec::new());
        for _ in 0..90 {
            drawn = row(&ctx, of, (label, trailing), Vec::new());
        }
        drawn
            .texts
            .iter()
            .filter(|text| text.galley.text() == whole && !text.galley.elided)
            .count()
    }

    #[test]
    fn a_cut_label_has_a_tooltip_in_every_state_and_a_whole_one_has_none() {
        let long = "a name far longer than the row it is shown in ".repeat(4);
        let left: fn(&Drawn) -> egui::Pos2 =
            |drawn| drawn.response.rect.left_center() + egui::vec2(20.0, 0.0);
        let right: fn(&Drawn) -> egui::Pos2 =
            |drawn| drawn.response.rect.right_center() - egui::vec2(20.0, 0.0);
        for profile in PROFILES {
            for state in STATES {
                let shown = |label, trailing, at| {
                    whole_after_resting((profile, state), (label, trailing), at, label)
                };
                assert_eq!(shown(&long, None, left), 1, "{profile:?} {state:?}");
                assert_eq!(shown(&long, None, right), 1, "{profile:?} {state:?}");
                // Only the row itself says it.
                assert_eq!(shown("short", None, left), 1, "{profile:?} {state:?}");
                // What stands at the right is not the label.
                let beside = shown(&long, Some("Ctrl+Alt+A"), right);
                assert_eq!(beside, 0, "{profile:?} {state:?}");
            }
        }
    }

    #[test]
    fn a_label_of_many_lines_keeps_the_row_one_line_tall() {
        let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
        let of = (StyleProfile::Modern, RowState::Idle);
        let one = row(&ctx, of, ("one", None), Vec::new());
        let many = row(&ctx, of, ("one\ntwo\nthree", None), Vec::new());
        assert_eq!(one.response.rect.height(), many.response.rect.height());
        assert!(many.texts[0].galley.elided);
        assert_eq!(many.texts[0].galley.rows.len(), 1);
    }

    /// The names in the accessibility tree and the texts painted by one row
    /// reading `label`.
    fn said_and_shown(label: impl Into<RowLabel>) -> (Vec<String>, Vec<String>) {
        let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
        let shape = ChromeShape::of(StyleProfile::Modern);
        let mut label = Some(label.into());
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            if let Some(label) = label.take() {
                item_row(ui, shape, RowState::Idle, label, |_| {});
            }
        });
        let said = output
            .platform_output
            .accesskit_update
            .take()
            .expect("an accessibility tree")
            .nodes
            .iter()
            .filter_map(|(_, node)| Some(node.label().or_else(|| node.value())?.to_owned()))
            .collect();
        let shown = std::mem::take(&mut output.shapes)
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        (said, shown)
    }

    #[test]
    fn a_row_with_its_own_name_announces_it_and_paints_only_its_text() {
        let (said, shown) = said_and_shown(RowLabel::named("Dracula", "Dracula, dark theme"));

        assert_eq!(said, ["Dracula, dark theme"]);
        assert_eq!(shown, ["Dracula"]);
    }

    #[test]
    fn a_row_given_plain_text_announces_that_text() {
        for label in [
            RowLabel::from("Dracula"),
            RowLabel::from(String::from("Dracula")),
            RowLabel::from(egui::RichText::new("Dracula").strong()),
        ] {
            let (said, shown) = said_and_shown(label);

            assert_eq!(said, ["Dracula"]);
            assert_eq!(shown, ["Dracula"]);
        }
    }

    /// One frame of a row Tab skips above a row it reaches.
    fn skipped_then_stop(
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> (egui::Response, egui::Response) {
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let mut rows = None;
        let output = ctx.run_ui(raw, |ui| {
            let shape = ChromeShape::of(StyleProfile::Modern);
            let mut row = |stop, label: &str| {
                item_row_with_stop(ui, shape, RowState::Idle, stop, label, |_| {})
            };
            rows = Some((row(TabStop::Skipped, "a"), row(TabStop::Stop, "b")));
        });
        output.drop_without_applying_deltas();
        rows.expect("the frame ran")
    }

    #[test]
    fn a_row_that_is_not_a_tab_stop_is_skipped_by_tab_and_still_takes_a_click() {
        let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
        let (skipped, stop) = skipped_then_stop(&ctx, Vec::new());
        let tab = egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        skipped_then_stop(&ctx, vec![tab]);
        let (first, second) = skipped_then_stop(&ctx, Vec::new());
        assert!(!first.has_focus());
        assert!(second.has_focus(), "one Tab passes over the first row");
        assert_eq!(skipped.rect.size(), stop.rect.size());

        let (clicked, other) = skipped_then_stop(&ctx, click_at(skipped.rect.center()));
        assert!(clicked.clicked());
        assert!(!other.clicked());
    }

    #[test]
    fn a_row_that_is_not_a_tab_stop_is_drawn_the_same() {
        let drawn = |stop| {
            let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
            let shape = ChromeShape::of(StyleProfile::Modern);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                for state in STATES {
                    item_row_with_stop(ui, shape, state, stop, "name", |_| {});
                }
            });
            let shapes = format!("{:?}", std::mem::take(&mut output.shapes));
            output.drop_without_applying_deltas();
            shapes
        };

        assert_eq!(drawn(TabStop::Skipped), drawn(TabStop::Stop));
    }

    #[test]
    fn a_row_is_exposed_to_accessibility_once_with_its_state() {
        let ctx = styled(StyleProfile::Modern, &CATPPUCCIN_MOCHA);
        for state in STATES {
            let drawn = row(
                &ctx,
                (StyleProfile::Modern, state),
                ("name", None),
                Vec::new(),
            );
            let named: Vec<_> = drawn.nodes.iter().filter(|node| node.0 == "name").collect();
            let expected = (
                "name".to_owned(),
                Some(state == RowState::Selected),
                state == RowState::Disabled,
            );
            assert_eq!(named, [&expected], "{state:?}");
        }
    }
}
