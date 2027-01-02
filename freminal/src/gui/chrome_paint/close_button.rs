// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The close button at the edge of an item, which an item can show only while
//! the pointer is on it.

use super::surface::ChromeShape;
use crate::gui::hover_cursor::HoverAffordance;
use crate::gui::icons::ChromeIcon;

/// The width of a soft close button, in points: the room kept for it, and the
/// width of its hit area.
pub(in crate::gui) const HIT_WIDTH: f32 = 22.0;

/// How far a soft close button's hit area reaches above and below the room
/// kept for it, into the frame's own margin and stroke, in points. The room
/// is an interaction row tall (18 points), so the hit area is that plus twice
/// this, 24 points, without the layout growing. Not more than the vertical
/// margin of a soft item's frame plus its stroke.
const HIT_OVERHANG_Y: f32 = 3.0;

/// The diameter of the round fill under a soft close button while the pointer
/// is on it, in points.
const CIRCLE_DIAMETER: f32 = 18.0;

/// How far each arm of the close cross reaches from its centre along
/// each axis, in points.
pub(in crate::gui) const CROSS_ARM: f32 = 3.5;

/// The stroke width of the close cross, in points, before it is rounded to
/// whole physical pixels.
const CROSS_STROKE: f32 = 1.5;

/// Where the close cross, and the round fill behind it, are drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CloseMark {
    /// The one centre of the cross and the circle, on the physical pixel grid
    /// (or half-way between lines, for an odd stroke), in points.
    centre: egui::Pos2,
    /// The stroke width, a whole number of physical pixels, in points.
    stroke_width: f32,
}

impl CloseMark {
    /// The mark for the close button whose room is `slot`, at
    /// `pixels_per_point`.
    ///
    /// The centre is the slot's centre. The stroke is rounded to whole physical
    /// pixels, at least one, and the centre is snapped to the pixel grid for
    /// an even stroke width and to the middle of a pixel for an odd one, so
    /// the lines cover whole pixels and stay crisp at any scale factor. The
    /// snap moves the centre by at most half a physical pixel.
    fn of(slot: egui::Rect, pixels_per_point: f32) -> Self {
        let pixels = (CROSS_STROKE * pixels_per_point).round().max(1.0);
        let odd = pixels.rem_euclid(2.0) > 0.5;
        let snap = |value: f32| {
            let on_grid = value * pixels_per_point;
            let snapped = if odd {
                (on_grid - 0.5).round() + 0.5
            } else {
                on_grid.round()
            };
            snapped / pixels_per_point
        };
        let centre = slot.center();
        Self {
            centre: egui::pos2(snap(centre.x), snap(centre.y)),
            stroke_width: pixels / pixels_per_point,
        }
    }

    /// The two segments of the cross.
    fn arms(self) -> [[egui::Pos2; 2]; 2] {
        let arm = egui::vec2(CROSS_ARM, CROSS_ARM);
        let flipped = egui::vec2(CROSS_ARM, -CROSS_ARM);
        [
            [self.centre - arm, self.centre + arm],
            [self.centre - flipped, self.centre + flipped],
        ]
    }
}

/// How much of the text colour the close cross is drawn with while the pointer
/// is not on the button.
pub(in crate::gui) const RESTING_GLYPH_STRENGTH: f32 = 0.85;

/// Whether a control that appears on hover is drawn, or its room is only kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum Reveal {
    /// The control is drawn and can be clicked.
    Shown,
    /// Nothing is drawn, but the control's room is kept so that what is beside
    /// it does not move when the control appears.
    Reserved,
}

/// The two colours a soft close button is drawn with.
#[derive(Debug, Clone, Copy)]
pub(in crate::gui) struct CloseInk {
    /// The text colour of the item the button belongs to: the cross at rest,
    /// and the round fill under the pointer.
    pub(in crate::gui) text: egui::Color32,
    /// The fill the button sits on: the cross under the pointer.
    pub(in crate::gui) under: egui::Color32,
}

/// The soft close buttons that were drawn, and the pass each was last drawn
/// in, kept in the context's temporary data under one key.
///
/// A button counts as drawn in an earlier frame once it has an entry made on
/// a frame with no pointer button down. An entry is refreshed on every pass
/// the button is drawn in and dropped when it was not drawn in the pass
/// before, so the table holds the buttons on screen and nothing of an item
/// that has since gone.
#[derive(Clone, Default)]
struct CloseDrawn(std::collections::HashMap<egui::Id, u64>);

impl CloseDrawn {
    /// The key the table is stored under.
    fn key() -> egui::Id {
        egui::Id::NULL.with("close_button_drawn")
    }

    /// Whether the button `id` was drawn in an earlier frame: an entry counts
    /// only if it was refreshed in the pass before this one, as
    /// [`Self::note_drawn`] drops older ones.
    fn was_drawn(ui: &egui::Ui, id: egui::Id) -> bool {
        let pass = ui.ctx().cumulative_pass_nr();
        ui.data(|data| {
            data.get_temp::<Self>(Self::key()).is_some_and(|table| {
                table
                    .0
                    .get(&id)
                    .is_some_and(|last| last.saturating_add(1) >= pass)
            })
        })
    }

    /// Note that the button `id` is drawn in this pass. A button not yet in
    /// the table is added only on a frame with no pointer button down.
    fn note_drawn(ui: &egui::Ui, id: egui::Id) {
        let pass = ui.ctx().cumulative_pass_nr();
        let button_down = ui.input(|i| i.pointer.any_down());
        ui.data_mut(|data| {
            let mut table = data.get_temp::<Self>(Self::key()).unwrap_or_default();
            table.0.retain(|_, last| last.saturating_add(1) >= pass);
            if let Some(last) = table.0.get_mut(&id) {
                *last = pass;
            } else if !button_down {
                table.0.insert(id, pass);
            }
            data.insert_temp(Self::key(), table);
        });
    }

    /// Forget the button `id`: it is not drawn, only its room is kept.
    fn forget(ui: &egui::Ui, id: egui::Id) {
        ui.data_mut(|data| {
            if let Some(mut table) = data.get_temp::<Self>(Self::key()) {
                table.0.remove(&id);
                data.insert_temp(Self::key(), table);
            }
        });
    }
}

/// Take a soft close button's room, as wide as the button and as tall as an
/// interaction row, and return the rect to draw in with the response of
/// its hit area. The hit area reaches [`HIT_OVERHANG_Y`] above and
/// below the room, into the frame's margin, so it is taller than the room
/// without the layout growing.
fn allocate_close_hit(ui: &mut egui::Ui, sense: egui::Sense) -> (egui::Rect, egui::Response) {
    let size = egui::vec2(HIT_WIDTH, ui.spacing().interact_size.y);
    let (rect, room) = ui.allocate_exact_size(size, egui::Sense::hover());
    let overhang = egui::vec2(0.0, HIT_OVERHANG_Y);
    // The row is clipped to the item's content, which would cut the
    // overhang off the hit area; widen the clip for the one call.
    let clip = ui.clip_rect();
    ui.set_clip_rect(clip.expand2(overhang));
    let hit = ui.interact(rect.expand2(overhang), room.id.with("hit"), sense);
    ui.set_clip_rect(clip);
    (rect, hit)
}

/// Draw the close button of an item, or keep its room, and return its response
/// and whether it acts as a close button.
///
/// A hard item has egui's small button, whatever `reveal` says; a soft one has
/// a round target with a small cross in a muted shade of the item's text
/// colour, and a round fill while the pointer is on it. A soft button closes
/// only once it has been drawn for a frame: a press that began on the kept
/// room, before the button appeared, belongs to the item (the caller joins
/// the response to the item's own), however the button looks when the press is
/// released.
///
/// `name` says what the button closes. The accessibility tree carries it, and nothing
/// while only the button's room is kept.
pub(in crate::gui) fn close_button(
    ui: &mut egui::Ui,
    shape: ChromeShape,
    reveal: Reveal,
    ink: CloseInk,
    name: &str,
) -> (egui::Response, Reveal) {
    let enabled = ui.is_enabled();
    let named = || egui::WidgetInfo::labeled(egui::Role::Button, enabled, name);
    match (shape, reveal) {
        (ChromeShape::Hard, _) => {
            let response = ui.small_button(ChromeIcon::Close.rich_text());
            // Over the name egui gave it, which is the icon's character.
            response.widget_info(named);
            (response, Reveal::Shown)
        }
        // The kept room answers the pointer like the rest of the item (the
        // caller joins it to the item's response), and shows no hand.
        (ChromeShape::Soft, Reveal::Reserved) => {
            // It is no control of its own, so the keyboard does not stop on
            // it and the accessibility tree leaves it out.
            let sense = egui::Sense::CLICK | egui::Sense::DRAG;
            let (_, response) = allocate_close_hit(ui, sense);
            CloseDrawn::forget(ui, response.id);
            (response, Reveal::Reserved)
        }
        (ChromeShape::Soft, Reveal::Shown) => {
            let (rect, response) = allocate_close_hit(ui, egui::Sense::click_and_drag());
            let was_drawn = CloseDrawn::was_drawn(ui, response.id);
            // Only frames with no button down count: a press that began in
            // the frame the button first appeared is the item's.
            CloseDrawn::note_drawn(ui, response.id);
            let hovered = response.hovered();
            // Under the pointer the colours swap: a circle in the text
            // colour, and the glyph in the fill that was under it.
            let mark = CloseMark::of(rect, ui.ctx().pixels_per_point());
            let ink_colour = if hovered {
                ui.painter()
                    .circle_filled(mark.centre, CIRCLE_DIAMETER / 2.0, ink.text);
                ink.under
            } else {
                ink.text.gamma_multiply(RESTING_GLYPH_STRENGTH)
            };
            let stroke = egui::Stroke::new(mark.stroke_width, ink_colour);
            for arm in mark.arms() {
                ui.painter().line_segment(arm, stroke);
            }
            // A hand-built target: the hand comes from the affordance
            // vocabulary, as for any widget made with `ui.interact`.
            let response = response.clickable();
            response.widget_info(named);
            let acts_as = if was_drawn {
                Reveal::Shown
            } else {
                Reveal::Reserved
            };
            (response, acts_as)
        }
    }
}

/// Draw the close button of something that floats over the terminal and always
/// shows the button. A click on it closes, whenever the button appeared: there
/// is no item under it that the press could have been meant for.
pub(in crate::gui) fn card_close_button(
    ui: &mut egui::Ui,
    shape: ChromeShape,
    name: &str,
) -> egui::Response {
    if shape == ChromeShape::Hard {
        // As tall as the buttons beside it. A tab's has to fit in the tab.
        let response = ui.button(ChromeIcon::Close.rich_text());
        let enabled = ui.is_enabled();
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
        return response;
    }
    let visuals = ui.visuals();
    let ink = CloseInk {
        text: visuals.text_color(),
        under: visuals.window_fill,
    };
    close_button(ui, shape, Reveal::Shown, ink, name).0
}

/// The room to keep for a [`close_button`] of `shape`: its width, or up to a
/// point and a half more where egui rounds the padding beside a border down.
pub(in crate::gui) fn close_button_width(ui: &egui::Ui, shape: ChromeShape) -> f32 {
    match shape {
        ChromeShape::Soft => HIT_WIDTH,
        ChromeShape::Hard => {
            let icon = egui::WidgetText::from(ChromeIcon::Close.rich_text()).into_galley(
                ui,
                Some(egui::TextWrapMode::Extend),
                f32::INFINITY,
                egui::TextStyle::Button,
            );
            2.0_f32.mul_add(ui.spacing().button_padding.x, icon.size().x)
        }
    }
}

/// How many close buttons `ctx` remembers as drawn.
#[cfg(test)]
pub(in crate::gui) fn remembered(ctx: &egui::Context) -> usize {
    ctx.data(|data| {
        data.get_temp::<CloseDrawn>(CloseDrawn::key())
            .map_or(0, |table| table.0.len())
    })
}

#[cfg(test)]
mod tests {
    use super::super::surface::{ChromeShape, SOFT_ITEM_MARGIN_Y};
    use super::{
        CloseDrawn, CloseInk, CloseMark, HIT_OVERHANG_Y, Reveal, card_close_button, close_button,
        close_button_width,
    };
    use crate::gui::chrome_style::apply_chrome;
    use crate::gui::icons::ChromeIcon;
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::{CATPPUCCIN_MOCHA, all_themes, contrast_ratio};

    #[test]
    fn the_close_mark_is_whole_pixel_lines_about_the_slots_centre_at_every_scale_factor() {
        for ppp in [1.0_f32, 1.25, 1.5, 2.0] {
            let slot = egui::Rect::from_min_size(egui::pos2(213.3, 3.1), egui::vec2(22.0, 20.0));
            let mark = CloseMark::of(slot, ppp);
            let half_pixel = 0.5 / ppp + 1e-3;
            assert!(
                (mark.centre.x - slot.center().x).abs() <= half_pixel,
                "{ppp}"
            );
            assert!(
                (mark.centre.y - slot.center().y).abs() <= half_pixel,
                "{ppp}"
            );
            // The stroke covers a whole number of physical pixels, and the
            // centre sits on a pixel line (even) or a pixel middle (odd).
            let pixels = mark.stroke_width * ppp;
            assert!((pixels - pixels.round()).abs() < 1e-3, "{ppp}: {pixels}");
            let odd = pixels.round().rem_euclid(2.0) > 0.5;
            for centre in [mark.centre.x, mark.centre.y] {
                let on_grid = centre * ppp;
                let fraction = on_grid - on_grid.floor();
                let want = if odd { 0.5 } else { 0.0 };
                assert!(
                    (fraction - want).abs() < 1e-3 || (fraction - 1.0 - want).abs() < 1e-3,
                    "{ppp}: {on_grid}"
                );
            }
            for arm in mark.arms() {
                let middle = (arm[0].to_vec2() + arm[1].to_vec2()) * 0.5;
                assert!((middle.x - mark.centre.x).abs() < 1e-3, "{ppp}");
                assert!((middle.y - mark.centre.y).abs() < 1e-3, "{ppp}");
            }
        }
    }

    #[test]
    fn the_close_hit_area_stays_inside_the_pill_frames_margin_and_stroke() {
        // The frame's stroke is one point wide.
        assert!(HIT_OVERHANG_Y <= f32::from(SOFT_ITEM_MARGIN_Y) + 1.0);
    }

    #[test]
    fn a_close_button_not_drawn_in_the_previous_pass_does_not_count_as_drawn() {
        let ctx = egui::Context::default();
        for _ in 0..5 {
            ctx.run_ui(egui::RawInput::default(), |_| {})
                .drop_without_applying_deltas();
        }
        let (fresh, stale) = (egui::Id::NULL.with("fresh"), egui::Id::NULL.with("stale"));
        ctx.run_ui(egui::RawInput::default(), |ui| {
            let pass = ui.ctx().cumulative_pass_nr();
            let mut table = CloseDrawn::default();
            table.0.insert(fresh, pass - 1);
            table.0.insert(stale, pass - 3);
            ui.data_mut(|data| data.insert_temp(CloseDrawn::key(), table));
            assert!(CloseDrawn::was_drawn(ui, fresh), "refreshed last pass");
            assert!(!CloseDrawn::was_drawn(ui, stale), "an old entry is stale");
        })
        .drop_without_applying_deltas();
    }

    /// Run one frame holding one soft close button in the state `reveal`, and
    /// return its response and what it acts as.
    fn button_frame(
        ctx: &egui::Context,
        reveal: Reveal,
        events: Vec<egui::Event>,
    ) -> (egui::Response, Reveal) {
        let ink = CloseInk {
            text: egui::Color32::WHITE,
            under: egui::Color32::BLACK,
        };
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(200.0, 100.0),
            )),
            events,
            ..Default::default()
        };
        let mut shown = None;
        ctx.run_ui(raw, |ui| {
            shown = Some(close_button(ui, ChromeShape::Soft, reveal, ink, "Close"));
        })
        .drop_without_applying_deltas();
        shown.expect("the frame ran")
    }

    fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn a_press_that_began_on_the_kept_room_does_not_act_as_a_close() {
        let ctx = egui::Context::default();
        let (kept, acts_as) = button_frame(&ctx, Reveal::Reserved, Vec::new());
        assert_eq!(acts_as, Reveal::Reserved);
        let at = kept.rect.center();

        // The pointer arrives and presses in one frame, before the button is
        // drawn; the button appears while the press is held.
        let arrive = vec![egui::Event::PointerMoved(at), press(at, true)];
        button_frame(&ctx, Reveal::Reserved, arrive);
        button_frame(&ctx, Reveal::Shown, Vec::new());
        let (released, acts_as) = button_frame(&ctx, Reveal::Shown, vec![press(at, false)]);
        assert!(released.clicked(), "setup: the click is reported");
        assert_eq!(acts_as, Reveal::Reserved, "and it is the item's");

        // A press on the button once it has been drawn is a close.
        button_frame(&ctx, Reveal::Shown, Vec::new());
        button_frame(&ctx, Reveal::Shown, vec![press(at, true)]);
        let (released, acts_as) = button_frame(&ctx, Reveal::Shown, vec![press(at, false)]);
        assert!(released.clicked());
        assert_eq!(acts_as, Reveal::Shown);
    }

    /// What `shape` adds to the colours a cross is drawn in, each with the fill
    /// that is under it at the time.
    fn cross_inks(
        shape: &egui::Shape,
        under: &mut egui::Color32,
        inks: &mut Vec<(egui::Color32, egui::Color32)>,
    ) {
        match shape {
            egui::Shape::LineSegment { stroke, .. } => inks.push((stroke.color, *under)),
            egui::Shape::Circle(circle) => *under = circle.fill,
            egui::Shape::Rect(rect) if rect.fill.a() == 255 => *under = rect.fill,
            egui::Shape::Text(text) => {
                let own = text.galley.job.sections.first();
                let own = own.map(|first| first.format.color);
                let ink = text
                    .override_text_color
                    .or_else(|| own.filter(|&color| color != egui::Color32::PLACEHOLDER));
                inks.push((ink.unwrap_or(text.fallback_color), *under));
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    cross_inks(shape, under, inks);
                }
            }
            _ => {}
        }
    }

    /// 3:1 is what a symbol needs to be made out, where a text needs 4.5:1.
    #[test]
    fn a_cards_cross_can_be_seen_in_every_theme_with_and_without_the_pointer() {
        for (profile, palette) in [StyleProfile::Modern, StyleProfile::Retro]
            .into_iter()
            .flat_map(|profile| all_themes().iter().map(move |theme| (profile, theme)))
        {
            let ctx = egui::Context::default();
            let _fonts = crate::gui::fonts::ChromeFonts::without_system_fonts(&ctx, None);
            apply_chrome(&ctx, &profile.defaults(), palette, 1.0);
            let fill = ctx.global_style().visuals.window_fill;
            for at in [None, Some(egui::pos2(11.0, 11.0))] {
                let mut inks = Vec::new();
                let mut was_hovered = false;
                for _ in 0..3 {
                    let mut hovered = false;
                    let input = egui::RawInput {
                        events: at.map(egui::Event::PointerMoved).into_iter().collect(),
                        ..Default::default()
                    };
                    let output = ctx.run_ui(input, |ui| {
                        let shape = ChromeShape::of(profile);
                        hovered = card_close_button(ui, shape, "Close").hovered();
                    });
                    inks.clear();
                    let mut under = fill;
                    for clipped in &output.shapes {
                        cross_inks(&clipped.shape, &mut under, &mut inks);
                    }
                    output.drop_without_applying_deltas();
                    was_hovered = hovered;
                }
                assert_eq!(was_hovered, at.is_some(), "setup");
                assert!(!inks.is_empty(), "the cross is drawn");
                for &(ink, under) in &inks {
                    let seen = under.blend(ink);
                    let contrast = contrast_ratio(
                        (seen.r(), seen.g(), seen.b()),
                        (under.r(), under.g(), under.b()),
                    );
                    assert!(
                        contrast >= 3.0,
                        "{} {profile:?} {at:?}: {contrast:.2}",
                        palette.slug
                    );
                }
            }
        }
    }

    #[test]
    fn a_card_button_takes_the_room_kept_for_it_and_is_as_tall_as_its_neighbours() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let ctx = egui::Context::default();
            let _fonts = crate::gui::fonts::ChromeFonts::without_system_fonts(&ctx, None);
            apply_chrome(&ctx, &profile.defaults(), &CATPPUCCIN_MOCHA, 1.0);
            let shape = ChromeShape::of(profile);
            ctx.run_ui(egui::RawInput::default(), |ui| {
                let said = close_button_width(ui, shape);
                let close = card_close_button(ui, shape, "Close").rect;
                let beside = ui.button(ChromeIcon::ChevronRight.rich_text()).rect;
                let over = said - close.width();
                assert!((0.0..=1.5).contains(&over), "{profile:?}: {over}");
                let shorter = beside.height() - close.height();
                assert!(shorter.abs() <= 1.5, "{profile:?}: {shorter}");
            })
            .drop_without_applying_deltas();
        }
    }

    #[test]
    fn the_button_takes_the_same_room_shown_or_reserved() {
        let ctx = egui::Context::default();
        let (reserved, _) = button_frame(&ctx, Reveal::Reserved, Vec::new());
        let (shown, _) = button_frame(&ctx, Reveal::Shown, Vec::new());
        assert_eq!(shown.rect, reserved.rect);
    }
}
