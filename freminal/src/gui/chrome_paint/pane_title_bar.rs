// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The title bar painted across the top of each pane of a split tab.
//!
//! The bar is an opaque strip in the colour of its pane's borders, so it says
//! which pane has the focus, and turns to the warning yellows while input is
//! broadcast. It is read-only; what a press on it does is the pane's business.
//! The bar senses drags, and not clicks, only so that egui gives the press to
//! it rather than to a divider beside it, and nothing here acts on them.

use conv2::ConvUtil;
use conv2::RoundToNearest;
use freminal_common::themes::black_or_white_on;

use super::pane_border::PaneBorderInk;
use crate::gui::colors::rgb_to_color32;

/// The size of the bar's text, as a fraction of the bar's height.
const TEXT_SIZE_OF_HEIGHT: f32 = 0.7;

/// The room, in points, either side of the bar's text.
const PADDING_X: f32 = 4.0;

/// The narrowest advance worth making room for, as a fraction of the text
/// size. It bounds how much of a title is cleaned and laid out: the characters
/// that could fit the bar if each were this narrow. A title of narrower
/// characters, such as thin and hair spaces or marks that take no room, is cut
/// while there is still room for more of it.
const NARROWEST_ADVANCE_OF_SIZE: f32 = 0.2;

/// What stands for the part of a title that was cut off.
pub(in crate::gui) const ELLIPSIS: char = '…';

/// The size of the text of a bar at `rect`.
fn text_size(rect: egui::Rect) -> f32 {
    rect.height() * TEXT_SIZE_OF_HEIGHT
}

/// The width there is for the text of a bar at `rect`.
fn text_room(rect: egui::Rect) -> f32 {
    2.0_f32.mul_add(-PADDING_X, rect.width())
}

/// The most characters that can fit in `room` at a text size of `size`.
fn characters_in(room: f32, size: f32) -> usize {
    (room / (size * NARROWEST_ADVANCE_OF_SIZE))
        .approx_as_by::<usize, RoundToNearest>()
        .unwrap_or(0)
}

/// The most characters a bar at `rect` can show.
pub(in crate::gui) fn most_characters(rect: egui::Rect) -> usize {
    characters_in(text_room(rect), text_size(rect))
}

/// Whether a bar belongs to the focused pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum PaneStanding {
    /// The pane the keyboard goes to.
    Focused,
    /// Any other pane.
    Unfocused,
}

/// Paint the title bar at `rect` saying `text`, which the caller has already
/// cleared of control and formatting characters.
///
/// `id` names the bar to screen readers, so it must be the pane's own.
/// `press_area` is the part of the bar that senses drags, so that no other
/// widget's reach takes a press there; the bar never takes keyboard focus.
/// With no such part it senses nothing.
///
/// The bar shows no pointing hand, although a press on it focuses its pane. A
/// press on the pane's text does the same without one, and while focus follows
/// the mouse, as it does by default, moving onto the bar has already focused
/// the pane: a hand would appear and vanish in one motion, then sit over a
/// press that does nothing. It would be right only with that option off, and an
/// arrow that always matches the pane is easier to predict.
pub(in crate::gui) fn title_bar(
    ui: &egui::Ui,
    id: egui::Id,
    rect: egui::Rect,
    press_area: Option<egui::Rect>,
    text: &str,
    ink: PaneBorderInk,
    standing: PaneStanding,
) {
    let fill = match standing {
        PaneStanding::Focused => ink.focused,
        PaneStanding::Unfocused => ink.unfocused,
    };
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, fill);

    let room = text_room(rect);
    let size = text_size(rect);
    if room > 0.0 && size > 0.0 {
        let ink = rgb_to_color32(black_or_white_on((fill.r(), fill.g(), fill.b())));
        let family = egui::TextStyle::Button.resolve(ui.style()).family;
        let galley = painter.layout_job(one_row(text, egui::FontId::new(size, family), ink, room));
        let corner = egui::pos2(
            rect.min.x + PADDING_X,
            rect.center().y - galley.size().y / 2.0,
        );
        painter.galley(corner, galley, ink);
    }

    // Drag alone takes a press from a neighbour's reach, without offering a
    // click to screen readers. `Sense::drag` would make the bar a Tab stop.
    let (area, sense) = press_area.map_or_else(
        || (rect, egui::Sense::empty()),
        |area| (area, egui::Sense::DRAG),
    );
    ui.interact(area, id, sense)
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, ui.is_enabled(), text));
}

/// The layout of `text` as one row no wider than `room`. Only as much of
/// `text` as could fit is handed to the layout, however long it is.
fn one_row(
    text: &str,
    font: egui::FontId,
    color: egui::Color32,
    room: f32,
) -> egui::text::LayoutJob {
    let most = characters_in(room, font.size);
    let cut = text.char_indices().nth(most).map(|(at, _)| at);
    let shown = cut.map_or_else(
        || text.to_owned(),
        |at| {
            let mut shown = text.get(..at).unwrap_or_default().to_owned();
            shown.push(ELLIPSIS);
            shown
        },
    );
    let mut job =
        egui::text::LayoutJob::single_section(shown, egui::TextFormat::simple(font, color));
    job.wrap = egui::text::TextWrapping {
        max_width: room,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some(ELLIPSIS),
    };
    job
}

#[cfg(test)]
mod tests {
    use freminal_common::gui_theme::StyleProfile;
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    use super::{PaneStanding, title_bar};
    use crate::gui::chrome_paint::pane_border::{KeyboardAudience, PaneBorderInk};
    use crate::gui::chrome_style::apply_chrome_spacing;
    use crate::gui::fonts::ChromeFonts;

    /// A bar 200 points wide and 20 tall: its text is 14 points, starts 4
    /// points in, and has 192 points of room.
    const BAR: egui::Rect = egui::Rect {
        min: egui::pos2(10.0, 20.0),
        max: egui::pos2(210.0, 40.0),
    };

    const BLACK: egui::Color32 = egui::Color32::from_rgb(0, 0, 0);
    const WHITE: egui::Color32 = egui::Color32::from_rgb(255, 255, 255);

    /// A light fill for the focused pane and a dark one for the others.
    const INK: PaneBorderInk = PaneBorderInk {
        focused: egui::Color32::from_rgb(200, 210, 220),
        unfocused: egui::Color32::from_rgb(40, 40, 50),
    };

    /// A context with freminal's own chrome fonts, styled as `profile` is.
    fn context(profile: StyleProfile) -> egui::Context {
        let ctx = egui::Context::default();
        let _fonts = ChromeFonts::without_system_fonts(&ctx, None);
        ctx.global_style_mut(|style| apply_chrome_spacing(style, &profile.defaults()));
        ctx
    }

    /// Draw one bar in a warmed-up context and return what was painted.
    fn paint(
        ctx: &egui::Context,
        rect: egui::Rect,
        text: &str,
        ink: PaneBorderInk,
        standing: PaneStanding,
    ) -> Vec<egui::epaint::ClippedShape> {
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let id = egui::Id::unique("bar");
                title_bar(ui, id, rect, Some(rect), text, ink, standing);
            });
            shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();
        }
        shapes
    }

    fn fill_of(shapes: &[egui::epaint::ClippedShape]) -> (egui::Rect, egui::Color32) {
        let fills: Vec<_> = shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Rect(shape) => Some((shape.rect, shape.fill)),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 1, "one fill");
        fills[0]
    }

    fn texts(shapes: &[egui::epaint::ClippedShape]) -> Vec<&egui::epaint::TextShape> {
        shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text),
                _ => None,
            })
            .collect()
    }

    /// The colour the glyphs of the one text are laid out in.
    fn text_colour(shapes: &[egui::epaint::ClippedShape]) -> egui::Color32 {
        let texts = texts(shapes);
        assert_eq!(texts.len(), 1, "one text");
        texts[0].galley.job.sections[0].format.color
    }

    #[test]
    fn the_whole_bar_is_filled_in_the_border_colour_of_its_pane() {
        let ctx = context(StyleProfile::Modern);
        for (standing, fill, text) in [
            (
                PaneStanding::Focused,
                egui::Color32::from_rgb(200, 210, 220),
                BLACK,
            ),
            (
                PaneStanding::Unfocused,
                egui::Color32::from_rgb(40, 40, 50),
                WHITE,
            ),
        ] {
            let shapes = paint(&ctx, BAR, "vim", INK, standing);
            assert_eq!(fill_of(&shapes), (BAR, fill), "{standing:?}");
            assert_eq!(text_colour(&shapes), text, "{standing:?}");
        }
    }

    #[test]
    fn the_bar_follows_the_theme_and_turns_yellow_under_broadcast() {
        let ctx = context(StyleProfile::Modern);
        let themed = PaneBorderInk::of(&CATPPUCCIN_MOCHA, KeyboardAudience::FocusedPane);
        let broadcast = PaneBorderInk::of(&CATPPUCCIN_MOCHA, KeyboardAudience::EveryPane);
        for (ink, standing, fill, text) in [
            (themed, PaneStanding::Focused, (137, 180, 250), BLACK),
            (themed, PaneStanding::Unfocused, (74, 76, 95), WHITE),
            (broadcast, PaneStanding::Focused, (240, 200, 60), BLACK),
            (broadcast, PaneStanding::Unfocused, (180, 150, 40), BLACK),
        ] {
            let shapes = paint(&ctx, BAR, "vim", ink, standing);
            let fill = egui::Color32::from_rgb(fill.0, fill.1, fill.2);
            assert_eq!(fill_of(&shapes), (BAR, fill), "{standing:?}");
            assert_eq!(text_colour(&shapes), text, "{fill:?}");
        }
    }

    #[test]
    fn the_text_is_one_row_left_aligned_centred_and_in_the_chrome_face() {
        for (profile, family) in [
            (StyleProfile::Modern, egui::FontFamily::Proportional),
            (StyleProfile::Retro, egui::FontFamily::Monospace),
        ] {
            let ctx = context(profile);
            let shapes = paint(&ctx, BAR, "vim", INK, PaneStanding::Focused);
            let text = texts(&shapes)[0];
            let font = &text.galley.job.sections[0].format.font_id;
            assert_eq!(font.family, family, "{profile:?}");
            assert!((font.size - 14.0).abs() < 1e-4, "{}", font.size);
            assert_eq!(text.galley.text(), "vim");
            assert_eq!(text.galley.rows.len(), 1);
            assert!((text.pos.x - 14.0).abs() < 1e-3, "{:?}", text.pos);
            // Centred on the bar's middle, to the pixel egui rounds to.
            let middle = text.pos.y + text.galley.size().y / 2.0;
            assert!((middle - 30.0).abs() <= 0.5, "{profile:?}: {middle}");
        }
    }

    #[test]
    fn the_row_is_no_taller_than_the_bar_in_either_style() {
        for profile in [StyleProfile::Modern, StyleProfile::Retro] {
            let ctx = context(profile);
            for height in 8_u16..=48 {
                let height = f32::from(height);
                let bar = egui::Rect::from_min_size(BAR.min, egui::vec2(200.0, height));
                // A letter with a descender, a symbol and an emoji, each from
                // its own face.
                let shapes = paint(&ctx, bar, "gÅ \u{f07b} 🦀", INK, PaneStanding::Focused);
                let row = texts(&shapes)[0].galley.size().y;
                assert!(row <= height, "{profile:?}: a {row} row in a {height} bar");
            }
        }
    }

    #[test]
    fn a_long_title_is_cut_before_it_is_laid_out_and_ends_in_an_ellipsis() {
        let ctx = context(StyleProfile::Modern);
        let long = "w".repeat(100_000);
        let shapes = paint(&ctx, BAR, &long, INK, PaneStanding::Focused);
        let galley = &texts(&shapes)[0].galley;
        // 192 points of room over 2.8 points a character, rounded, is 69
        // characters, and the ellipsis.
        assert_eq!(galley.job.text.chars().count(), 70);
        assert!(galley.job.text.ends_with('…'));
        assert_eq!(galley.rows.len(), 1);
        assert!(galley.elided);
        assert!(galley.size().x <= 192.0, "{}", galley.size().x);
    }

    #[test]
    fn a_title_that_fits_the_bound_but_not_the_bar_is_elided_too() {
        let ctx = context(StyleProfile::Modern);
        let shapes = paint(&ctx, BAR, &"w".repeat(40), INK, PaneStanding::Focused);
        let galley = &texts(&shapes)[0].galley;
        assert_eq!(galley.job.text, "w".repeat(40));
        assert!(galley.elided);
        assert_eq!(galley.rows.len(), 1);
        assert!(galley.rows[0].glyphs.last().is_some_and(|g| g.chr == '…'));
    }

    #[test]
    fn a_short_title_is_not_elided() {
        let ctx = context(StyleProfile::Modern);
        let shapes = paint(&ctx, BAR, "café", INK, PaneStanding::Focused);
        let galley = &texts(&shapes)[0].galley;
        assert_eq!(galley.job.text, "café");
        assert!(!galley.elided);
    }

    #[test]
    fn nothing_is_painted_outside_the_bar() {
        let ctx = context(StyleProfile::Retro);
        let long = "Wg".repeat(500);
        for width in [6.0, 8.0, 9.0, 12.0, 30.0, 200.0] {
            let bar = egui::Rect::from_min_size(BAR.min, egui::vec2(width, 20.0));
            let shapes = paint(&ctx, bar, &long, INK, PaneStanding::Focused);
            for clipped in &shapes {
                assert!(
                    bar.contains_rect(clipped.clip_rect),
                    "{width}: {:?}",
                    clipped.clip_rect
                );
            }
        }
    }

    #[test]
    fn a_bar_narrower_than_its_padding_is_filled_and_says_nothing() {
        let ctx = context(StyleProfile::Modern);
        for width in [0.0, 3.0, 8.0] {
            let bar = egui::Rect::from_min_size(BAR.min, egui::vec2(width, 20.0));
            let shapes = paint(&ctx, bar, "vim", INK, PaneStanding::Focused);
            assert!(texts(&shapes).is_empty(), "{width}");
        }
        let narrow = egui::Rect::from_min_size(BAR.min, egui::vec2(3.0, 20.0));
        let shapes = paint(&ctx, narrow, "vim", INK, PaneStanding::Focused);
        assert_eq!(fill_of(&shapes).0, narrow);
    }

    #[test]
    fn a_screen_reader_finds_each_bar_by_what_it_says() {
        let ctx = context(StyleProfile::Modern);
        ctx.enable_accesskit();
        let other = BAR.translate(egui::vec2(300.0, 0.0));
        let mut nodes = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                for (id, rect, text) in [("one", BAR, "vim"), ("two", other, "htop")] {
                    let id = egui::Id::unique(id);
                    title_bar(ui, id, rect, Some(rect), text, INK, PaneStanding::Focused);
                }
            });
            nodes = output
                .platform_output
                .accesskit_update
                .take()
                .expect("accesskit is enabled")
                .nodes;
            output.drop_without_applying_deltas();
        }
        for (text, rect) in [("vim", BAR), ("htop", other)] {
            let found = nodes.iter().map(|(_, node)| node).find(|node| {
                node.role() == egui::accesskit::Role::Label
                    && node.label().or_else(|| node.value()) == Some(text)
            });
            let bounds = found.and_then(egui::accesskit::Node::bounds);
            let bounds = bounds.expect("the bar is in the tree with a place");
            assert!(
                (bounds.x0 - f64::from(rect.min.x)).abs() < 0.5
                    && (bounds.y1 - f64::from(rect.max.y)).abs() < 0.5,
                "{text}: {bounds:?}"
            );
        }
    }

    /// Whether a widget under the bar is hovered, and then held, with the
    /// pointer on the bar and `press_area` sensing.
    fn pressed_under(press_area: Option<egui::Rect>) -> (bool, bool) {
        let ctx = context(StyleProfile::Modern);
        let pane = egui::Rect::from_min_max(BAR.min, egui::pos2(210.0, 200.0));
        let on_bar = egui::pos2(100.0, 30.0);
        let button = |pressed| egui::Event::PointerButton {
            pos: on_bar,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let frame = |events| {
            let raw = egui::RawInput {
                events,
                ..egui::RawInput::default()
            };
            let mut response = None;
            ctx.run_ui(raw, |ui| {
                let id = egui::Id::unique("pane");
                response = Some(ui.interact(pane, id, egui::Sense::click_and_drag()));
                title_bar(
                    ui,
                    id.with("bar"),
                    BAR,
                    press_area,
                    "vim",
                    INK,
                    PaneStanding::Focused,
                );
            })
            .drop_without_applying_deltas();
            response.expect("the pane was drawn")
        };
        frame(Vec::new());
        frame(vec![egui::Event::PointerMoved(on_bar)]);
        let hovered = frame(Vec::new()).hovered();
        let down = frame(vec![button(true)]).is_pointer_button_down_on();
        (hovered, down)
    }

    #[test]
    fn the_bar_takes_the_pointer_from_what_lies_under_its_press_area() {
        assert_eq!(pressed_under(Some(BAR)), (false, false));
        assert_eq!(pressed_under(None), (true, true));
        // A press area elsewhere on the bar leaves this position alone.
        let beside = egui::Rect::from_min_max(egui::pos2(150.0, BAR.min.y), BAR.max);
        assert_eq!(pressed_under(Some(beside)), (true, true));
    }
}
