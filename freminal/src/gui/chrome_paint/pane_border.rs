// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What marks the split panes of a tab: the colours of the borders between
//! them (which their title bars share), and the label a pane carries while
//! input is broadcast.

use freminal_common::themes::ThemePalette;

use super::super::colors::rgb_to_color32;

// The broadcast colours are the same under every theme. A theme has no colour
// for warnings that is known to stand out on its background, and a mode that
// sends every keystroke to several programs must not be drawn in one that may
// not.

/// The focused pane's borders, and the label's text, while input is broadcast.
const BROADCAST_FOCUSED: egui::Color32 = egui::Color32::from_rgb(240, 200, 60);

/// The other borders while input is broadcast.
const BROADCAST_UNFOCUSED: egui::Color32 = egui::Color32::from_rgb(180, 150, 40);

/// The text of the broadcast label.
const BROADCAST_LABEL: &str = "BROADCAST";

/// The size of the broadcast label's text, in points.
const BROADCAST_LABEL_SIZE: f32 = 10.0;

/// Which panes of a tab the keyboard goes to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum KeyboardAudience {
    /// Only the focused pane.
    FocusedPane,
    /// Every pane: broadcast input is on.
    EveryPane,
}

/// The colours the borders between a tab's panes are drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) struct PaneBorderInk {
    /// The edges of the focused pane.
    pub(in crate::gui) focused: egui::Color32,
    /// Every other edge.
    pub(in crate::gui) unfocused: egui::Color32,
}

impl PaneBorderInk {
    /// The colours under `theme`, or the warning yellows, whatever the theme
    /// is, while the keyboard goes to every pane.
    pub(in crate::gui) fn of(theme: &ThemePalette, audience: KeyboardAudience) -> Self {
        match audience {
            KeyboardAudience::EveryPane => Self {
                focused: BROADCAST_FOCUSED,
                unfocused: BROADCAST_UNFOCUSED,
            },
            KeyboardAudience::FocusedPane => {
                let colors = theme.pane_border_colors();
                Self {
                    focused: rgb_to_color32(colors.focused),
                    unfocused: rgb_to_color32(colors.unfocused),
                }
            }
        }
    }
}

/// The part of the pane at `pane` below its title bar at `bar`, or all of the
/// pane when it has none.
///
/// Only the top moves: the sides stay the pane's, not those of its content,
/// which the borders inset.
pub(in crate::gui) fn below_title_bar(pane: egui::Rect, bar: Option<egui::Rect>) -> egui::Rect {
    bar.map_or(pane, |bar| {
        egui::Rect::from_min_max(egui::pos2(pane.min.x, bar.max.y), pane.max)
    })
}

/// Draw the label that says input is broadcast in the top right corner of the
/// pane area at `pane`, over its terminal.
///
/// `id` names the label to screen readers, so it must be the pane's own. The
/// label senses nothing: a click or a hover on it is the pane's.
pub(in crate::gui) fn broadcast_label(ui: &egui::Ui, id: egui::Id, pane: egui::Rect) {
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(
        BROADCAST_LABEL.to_owned(),
        egui::FontId::monospace(BROADCAST_LABEL_SIZE),
        BROADCAST_FOCUSED,
    );
    let corner = egui::pos2(pane.max.x - 4.0, pane.min.y + 4.0);
    let rect = egui::Align2::RIGHT_TOP
        .anchor_size(corner, galley.size())
        .expand(2.0);
    let backing = egui::Color32::from_rgba_unmultiplied(0, 0, 0, 160);
    painter.rect_filled(rect, 2.0, backing);
    painter.galley(
        rect.left_top() + egui::vec2(2.0, 2.0),
        galley,
        BROADCAST_FOCUSED,
    );
    ui.interact(rect, id, egui::Sense::empty()).widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::Role::Label,
            ui.is_enabled(),
            "Broadcast: input goes to every pane",
        )
    });
}

#[cfg(test)]
mod tests {
    use freminal_common::themes::{CATPPUCCIN_MOCHA, all_themes};

    use super::{KeyboardAudience, PaneBorderInk, below_title_bar, broadcast_label};
    use crate::gui::colors::rgb_to_color32;

    const PANE: egui::Rect = egui::Rect {
        min: egui::pos2(20.0, 30.0),
        max: egui::pos2(320.0, 230.0),
    };

    /// A point on the label of a pane at [`PANE`].
    const ON_LABEL: egui::Pos2 = egui::pos2(300.0, 40.0);

    #[test]
    fn the_borders_follow_the_theme() {
        for theme in all_themes() {
            let ink = PaneBorderInk::of(theme, KeyboardAudience::FocusedPane);
            let colors = theme.pane_border_colors();
            assert_eq!(
                ink.focused,
                rgb_to_color32(colors.focused),
                "{}",
                theme.slug
            );
            assert_eq!(
                ink.unfocused,
                rgb_to_color32(colors.unfocused),
                "{}",
                theme.slug
            );
        }
    }

    #[test]
    fn broadcast_borders_are_the_same_yellows_under_every_theme() {
        for theme in all_themes() {
            let ink = PaneBorderInk::of(theme, KeyboardAudience::EveryPane);
            assert_eq!(ink.focused, egui::Color32::from_rgb(240, 200, 60));
            assert_eq!(ink.unfocused, egui::Color32::from_rgb(180, 150, 40));
            assert_ne!(ink, PaneBorderInk::of(theme, KeyboardAudience::FocusedPane));
        }
    }

    /// Whether a frame drew the label over the pane.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Label {
        Shown,
        Absent,
    }

    /// Draw a pane that senses clicks and drags, with the label over it or
    /// without, and return the pane's response.
    fn pane_frame(ctx: &egui::Context, label: Label, events: Vec<egui::Event>) -> egui::Response {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(400.0, 300.0),
            )),
            events,
            ..Default::default()
        };
        let mut pane = None;
        ctx.run_ui(raw, |ui| {
            let id = egui::Id::unique("pane");
            pane = Some(ui.interact(PANE, id, egui::Sense::click_and_drag()));
            if label == Label::Shown {
                broadcast_label(ui, id.with("broadcast"), PANE);
            }
        })
        .drop_without_applying_deltas();
        pane.expect("the pane was drawn")
    }

    fn button(pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos: ON_LABEL,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn the_pointer_on_the_label_is_still_the_panes() {
        for label in [Label::Absent, Label::Shown] {
            let ctx = egui::Context::default();
            pane_frame(&ctx, label, Vec::new());

            let moved = vec![egui::Event::PointerMoved(ON_LABEL)];
            pane_frame(&ctx, label, moved);
            let hover = pane_frame(&ctx, label, Vec::new());
            assert!(hover.hovered(), "{label:?}");
            assert!(hover.contains_pointer(), "{label:?}");

            let pressed = pane_frame(&ctx, label, vec![button(true)]);
            assert!(pressed.is_pointer_button_down_on(), "{label:?}");
            let released = pane_frame(&ctx, label, vec![button(false)]);
            assert!(released.clicked(), "{label:?}");
        }
    }

    #[test]
    fn a_screen_reader_finds_the_label_where_it_is_drawn() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut nodes = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                broadcast_label(ui, egui::Id::unique("label"), PANE);
            });
            nodes = output
                .platform_output
                .accesskit_update
                .take()
                .expect("accesskit is enabled")
                .nodes;
            output.drop_without_applying_deltas();
        }
        let label = nodes
            .iter()
            .map(|(_, node)| node)
            .find(|node| node.role() == egui::accesskit::Role::Label)
            .expect("the label is in the tree");
        let text = label.label().or_else(|| label.value());
        assert_eq!(text, Some("Broadcast: input goes to every pane"));
        let bounds = label.bounds().expect("the label has a place");
        assert!(bounds.x0 > 200.0 && bounds.x1 <= 320.0, "{bounds:?}");
        assert!(bounds.y0 >= 30.0 && bounds.y1 < 60.0, "{bounds:?}");
    }

    /// The backing of the label drawn for a pane at [`PANE`] whose title bar
    /// is `bar`.
    fn label_backing(bar: Option<egui::Rect>) -> egui::Rect {
        let ctx = egui::Context::default();
        let mut backing = None;
        for _ in 0..2 {
            let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                broadcast_label(ui, egui::Id::unique("label"), below_title_bar(PANE, bar));
            });
            backing = output
                .shapes
                .iter()
                .find_map(|clipped| match &clipped.shape {
                    egui::Shape::Rect(shape) => Some(shape.rect),
                    _ => None,
                });
            output.drop_without_applying_deltas();
        }
        backing.expect("the label has a backing")
    }

    #[test]
    fn the_label_sits_below_a_title_bar_and_is_otherwise_where_it_was() {
        // The label is 4 points in from the corner, and its backing reaches 2
        // beyond it: with no bar, 2 below the pane's top and 2 in from its
        // right side.
        let plain = label_backing(None);
        assert!((plain.top() - 32.0).abs() < 1e-3, "{plain:?}");
        assert!((plain.right() - 318.0).abs() < 1e-3, "{plain:?}");

        // A bar 16 tall, inset from the pane's sides by the border: only the
        // top moves.
        let bar = egui::Rect::from_min_max(egui::pos2(20.5, 30.5), egui::pos2(319.5, 46.5));
        let below = label_backing(Some(bar));
        assert!((below.top() - 48.5).abs() < 1e-3, "{below:?}");
        assert!((below.right() - 318.0).abs() < 1e-3, "{below:?}");
    }

    #[test]
    fn the_label_is_inside_the_top_right_corner_of_its_pane() {
        let ctx = egui::Context::default();
        let mut shapes = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                broadcast_label(ui, egui::Id::unique("label"), PANE);
            });
            shapes = std::mem::take(&mut output.shapes);
            output.drop_without_applying_deltas();
        }
        let ink = PaneBorderInk::of(&CATPPUCCIN_MOCHA, KeyboardAudience::EveryPane);
        let mut texts = 0;
        for clipped in &shapes {
            let bounds = clipped.shape.visual_bounding_rect();
            assert!(PANE.contains_rect(bounds), "{bounds:?} leaves the pane");
            assert!(bounds.left() > PANE.center().x && bounds.bottom() < PANE.top() + 30.0);
            if let egui::Shape::Text(text) = &clipped.shape {
                texts += 1;
                assert_eq!(text.galley.text(), "BROADCAST");
                assert_eq!(text.fallback_color, ink.focused);
            }
        }
        assert_eq!((shapes.len(), texts), (2, 1), "a backing and a text");
    }
}
