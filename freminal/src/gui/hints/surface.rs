// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Hints mode in a pane's frame: searching as it opens, reading its keys,
//! leaving on the pointer, and drawing the labels and footer.

use std::time::Duration;

use conv2::ApproxFrom;
use egui::{Color32, Event, FontId, Galley, Order, Pos2, Rect, Ui, Vec2};
use freminal_common::themes::black_or_white_on;
use freminal_terminal_emulator::{hints::find_hints, snapshot::TerminalSnapshot};

use super::TaggedTarget;
use super::{
    HintEffect, HintStage, HintsMode, HintsState, QuestionView,
    footer::{FooterSide, asking, footer_text},
    input::take_inputs,
    labels::{first_cell_on_screen, labels},
};
use crate::gui::panes::PaneId;
use crate::gui::select_list::ListInput;
use crate::gui::terminal::widget::FoldLayout;
use crate::gui::window_overlay::{PointerReach, pointer_reach};

/// The room, in points, around the footer's text.
const FOOTER_PADDING: f32 = 6.0;
/// The size of the footer's text, in points.
const FOOTER_FONT_SIZE: f32 = 12.0;
/// The room, in points, either side of a label's tag.
const LABEL_PADDING: f32 = 2.0;
/// How soon to draw again while what hints mode shows is held back by
/// something that may go without asking for a frame.
const RECHECK: Duration = Duration::from_millis(250);

/// What a frame of hints mode asks of the pane.
#[derive(Debug, Default)]
pub(in crate::gui) struct HintsFrame {
    /// Text to put on the clipboard.
    pub(in crate::gui) copy: Option<String>,
    /// An address to open.
    pub(in crate::gui) open: Option<String>,
    drawing: Drawing,
}

#[derive(Debug, Default, Clone, Copy)]
enum Drawing {
    #[default]
    Nothing,
    Overlay,
}

/// Search the screen if the mode is opening, drop what has gone from it, and
/// then act on the frame's keys.
///
/// Keys are read, the mode is closed and anything is drawn only with
/// [`ListInput::Takes`].
pub(in crate::gui) fn advance(
    ui: &Ui,
    mode: &mut HintsMode,
    snapshot: &TerminalSnapshot,
    layout: &FoldLayout,
    input: ListInput,
) -> HintsFrame {
    let mut frame = HintsFrame::default();
    match mode {
        HintsMode::Closed => return frame,
        HintsMode::Opening => {
            let state = HintsState::open(find_hints(snapshot), snapshot, |target| {
                first_cell_on_screen(target, snapshot, layout).is_some()
            });
            *mode = HintsMode::Open(Box::new(state));
        }
        HintsMode::Open(state) => state.follow(snapshot),
    }
    let HintsMode::Open(state) = mode else {
        return frame;
    };
    if input == ListInput::Leaves {
        // Nothing is drawn: no tag can be typed and Enter cannot open. A
        // question has to be seen again before it can be answered.
        state.question_drawn(QuestionView::NotDrawn);
        // The overlay is due as soon as the keyboard is back, and what had it
        // may close without asking for a frame.
        ui.ctx().request_repaint_after(RECHECK);
        return frame;
    }
    // What was on screen over the question is known only now: a toast, say,
    // is drawn after the panes.
    if let HintStage::Confirming(question) = state.stage()
        && let QuestionView::Asked(at) = question.view
        && is_covered(ui.ctx(), at)
    {
        state.question_drawn(QuestionView::Covered);
    }
    let keys = ui.input_mut(take_inputs);
    let effect = keys
        .into_iter()
        .map(|key| state.handle(key))
        .find(|effect| *effect != HintEffect::Stay)
        .unwrap_or(HintEffect::Stay);
    match effect {
        HintEffect::Stay => {
            frame.drawing = Drawing::Overlay;
            return frame;
        }
        HintEffect::Close => {}
        HintEffect::Copy(text) => frame.copy = Some(text),
        HintEffect::Open(address) => frame.open = Some(address),
    }
    mode.close();
    frame
}

/// Whether the pointer's gesture in this frame is one that left hints mode, so
/// that it does nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum PointerClaim {
    /// It is not.
    Free,
    /// A button that left the mode is down.
    Pressed,
    /// That button has just come up.
    Released,
    /// The wheel was turned.
    Wheel,
}

/// The button press that left hints mode, for as long as it lasts.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum PointerDismissal {
    #[default]
    Idle,
    ButtonHeld,
}

impl PointerDismissal {
    /// Leave the mode on a press of any button on the pane, or a turn of the
    /// wheel over it, and say what the pointer's gesture is claimed for.
    pub(in crate::gui) fn read(
        &mut self,
        ctx: &egui::Context,
        mode: &mut HintsMode,
        pane_rect: Rect,
        pane: PaneId,
        input: ListInput,
    ) -> PointerClaim {
        let down = ctx.input(|i| i.pointer.any_down());
        if *self == Self::ButtonHeld {
            if down {
                return PointerClaim::Pressed;
            }
            *self = Self::Idle;
            return PointerClaim::Released;
        }
        if !mode.is_open() || input == ListInput::Leaves {
            return PointerClaim::Free;
        }
        let on_pane = |at: Pos2| {
            pane_rect.contains(at) && pointer_reach(ctx, Some(at), pane) == PointerReach::Reaches
        };
        let (pressed_at, turned_at) = ctx.input(|i| {
            let pressed = i.events.iter().find_map(|event| match event {
                Event::PointerButton {
                    pos, pressed: true, ..
                } => Some(*pos),
                _ => None,
            });
            let turned = i
                .events
                .iter()
                .any(|event| matches!(event, Event::MouseWheel { .. }))
                .then(|| i.pointer.latest_pos())
                .flatten();
            (pressed, turned)
        });
        if pressed_at.is_some_and(on_pane) {
            mode.close();
            if down {
                *self = Self::ButtonHeld;
            }
            PointerClaim::Pressed
        } else if turned_at.is_some_and(on_pane) {
            mode.close();
            PointerClaim::Wheel
        } else {
            PointerClaim::Free
        }
    }
}

/// Whether a pane has room for all of a text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextFit {
    Fits,
    TooBig,
}

/// Where the pane's cells and the pane itself are.
#[derive(Debug, Clone, Copy)]
pub(in crate::gui) struct HintsGeometry {
    /// The cell grid.
    pub(in crate::gui) terminal_rect: Rect,
    /// One cell.
    pub(in crate::gui) cell: Vec2,
    /// The whole pane, which the footer is at the bottom of.
    pub(in crate::gui) pane_rect: Rect,
}

/// Draw the footer and then the labels, so that no tag is hidden by it, and
/// record what was seen of a question.
pub(in crate::gui) fn draw(
    ui: &Ui,
    mode: &mut HintsMode,
    frame: &HintsFrame,
    snapshot: &TerminalSnapshot,
    layout: &FoldLayout,
    geometry: HintsGeometry,
) {
    let (HintsMode::Open(state), Drawing::Overlay) = (mode, frame.drawing) else {
        return;
    };
    draw_footer(ui, state, snapshot, layout, geometry);
    draw_labels(ui, state, snapshot, layout, geometry);
    state.tags_drawn();
}

/// An opaque fill and a text colour that contrasts it on every theme.
fn ink(fill: Color32) -> (Color32, Color32) {
    let (r, g, b) = (fill.r(), fill.g(), fill.b());
    let (text_r, text_g, text_b) = black_or_white_on((r, g, b));
    (
        Color32::from_rgb(r, g, b),
        Color32::from_rgb(text_r, text_g, text_b),
    )
}

/// Whether anything was drawn above the panes over `rect` in the last frame.
///
/// Every dialog, menu, tooltip, toast and bar is an egui area above the panes'
/// own layer, so their rectangles are all there is to ask.
fn is_covered(ctx: &egui::Context, rect: Rect) -> bool {
    ctx.memory(|memory| {
        memory
            .layer_ids()
            .filter(|layer| {
                layer.order != Order::Background && memory.areas().visible_last_frame(layer)
            })
            .filter_map(|layer| memory.area_rect(layer.id))
            .any(|area| area.intersect(rect).is_positive())
    })
}

/// Whether text whose ink reaches `ink.x` across and `ink.y` down fits in the
/// footer of a pane of size `pane`.
fn fit_of(ink: Vec2, pane: Vec2) -> TextFit {
    let needed = ink + Vec2::splat(2.0 * FOOTER_PADDING);
    if needed.x <= pane.x && needed.y <= pane.y {
        TextFit::Fits
    } else {
        TextFit::TooBig
    }
}

/// Where a footer `height` tall is on `side` of the pane. One taller than the
/// pane keeps its start in view.
fn footer_rect(pane_rect: Rect, height: f32, side: FooterSide) -> Rect {
    let top = match side {
        FooterSide::Top => pane_rect.top(),
        FooterSide::Bottom => (pane_rect.bottom() - height).max(pane_rect.top()),
    };
    Rect::from_min_size(
        Pos2::new(pane_rect.left(), top),
        Vec2::new(pane_rect.width(), height),
    )
}

/// The side on which a footer `height` tall covers fewer of the tagged
/// targets, going by the row each label is on.
fn side_for(
    tagged: &[TaggedTarget],
    height: f32,
    snapshot: &TerminalSnapshot,
    layout: &FoldLayout,
    geometry: HintsGeometry,
) -> FooterSide {
    let covered = |side| {
        let footer = footer_rect(geometry.pane_rect, height, side);
        tagged
            .iter()
            .filter_map(|tagged| first_cell_on_screen(&tagged.target, snapshot, layout))
            .filter(|at| {
                let row = f32::approx_from(at.row).unwrap_or(0.0);
                let top = row.mul_add(geometry.cell.y, geometry.terminal_rect.top());
                top < footer.bottom() && top + geometry.cell.y > footer.top()
            })
            .count()
    };
    if covered(FooterSide::Top) < covered(FooterSide::Bottom) {
        FooterSide::Top
    } else {
        FooterSide::Bottom
    }
}

fn draw_footer(
    ui: &Ui,
    state: &mut HintsState,
    snapshot: &TerminalSnapshot,
    layout: &FoldLayout,
    geometry: HintsGeometry,
) {
    let pane_rect = geometry.pane_rect;
    let (fill, text_color) = ink(ui.visuals().window_fill);
    let painter = ui.painter().with_clip_rect(pane_rect);
    let set = |text: String| {
        painter.layout(
            text,
            FontId::monospace(FOOTER_FONT_SIZE),
            text_color,
            FOOTER_PADDING.mul_add(-2.0, pane_rect.width()),
        )
    };
    let height_of = |galley: &Galley| FOOTER_PADDING.mul_add(2.0, galley.size().y);
    let question = match state.stage() {
        HintStage::Confirming(question) => Some(set(asking(question))),
        HintStage::Choosing => None,
    };
    let mut view = question.as_deref().map(|galley| {
        let ink = Vec2::new(galley.mesh_bounds.right(), galley.size().y);
        match fit_of(ink, pane_rect.size()) {
            TextFit::Fits => QuestionView::Asked(galley.mesh_bounds),
            TextFit::TooBig => QuestionView::TooSmall,
        }
    });
    let mut moved_to = None;
    if let (Some(QuestionView::Asked(ink)), Some(galley)) = (view, question.as_deref()) {
        // Judged by where the question would be on each side. The question
        // alone moves off what covers it; the footer's own side is kept.
        let height = height_of(galley);
        let side = state.footer_side(|tagged| side_for(tagged, height, snapshot, layout, geometry));
        let at = |side| {
            let footer = footer_rect(pane_rect, height, side);
            ink.translate(footer.min.to_vec2() + Vec2::splat(FOOTER_PADDING))
        };
        view = Some(if !is_covered(ui.ctx(), at(side)) {
            QuestionView::Asked(at(side))
        } else if !is_covered(ui.ctx(), at(side.other())) {
            moved_to = Some(side.other());
            QuestionView::Asked(at(side.other()))
        } else {
            QuestionView::Covered
        });
    }
    if let Some(view) = view {
        state.question_drawn(view);
    }
    // What is said follows what was just recorded, as Enter will.
    let galley = match (view, question) {
        (Some(QuestionView::Asked(_)), Some(galley)) => galley,
        _ => set(footer_text(state)),
    };
    if view == Some(QuestionView::Covered) {
        // A cover that goes may ask for no frame of its own, as when the last
        // toast expires, and the notice would stay up.
        ui.ctx().request_repaint_after(RECHECK);
    }
    let height = height_of(&galley);
    let side = state.footer_side(|tagged| side_for(tagged, height, snapshot, layout, geometry));
    let rect = footer_rect(pane_rect, height, moved_to.unwrap_or(side));
    painter.rect_filled(rect, 0.0, fill);
    painter.galley(rect.min + Vec2::splat(FOOTER_PADDING), galley, text_color);
}

fn draw_labels(
    ui: &Ui,
    state: &HintsState,
    snapshot: &TerminalSnapshot,
    layout: &FoldLayout,
    geometry: HintsGeometry,
) {
    let HintsGeometry {
        terminal_rect,
        cell,
        ..
    } = geometry;
    let (fill, text_color) = ink(ui.visuals().warn_fg_color);
    let painter = ui.painter().with_clip_rect(terminal_rect);
    // Shrunk until a line of it is no taller than a cell.
    let line = ui.fonts_mut(|fonts| fonts.row_height(&FontId::monospace(cell.y)));
    let font = FontId::monospace(cell.y * (cell.y / line).min(1.0));
    for (tag, at) in labels(state, snapshot, layout) {
        let column = f32::approx_from(at.column).unwrap_or(0.0);
        let row = f32::approx_from(at.row).unwrap_or(0.0);
        let galley = painter.layout_no_wrap(
            format!("{}{}", tag.first(), tag.second()),
            font.clone(),
            text_color,
        );
        let size = Vec2::new(LABEL_PADDING.mul_add(2.0, galley.size().x), galley.size().y);
        let left = column
            .mul_add(cell.x, terminal_rect.left())
            .min(terminal_rect.right() - size.x)
            .max(terminal_rect.left());
        let top = row.mul_add(cell.y, terminal_rect.top());
        let rect = Rect::from_min_size(Pos2::new(left, top), size);
        painter.rect_filled(rect, 2.0, fill);
        painter.galley(rect.min + Vec2::new(LABEL_PADDING, 0.0), galley, text_color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_is_seen_only_when_it_fits_both_ways() {
        let pane = Vec2::new(200.0, 100.0);
        let room = pane - Vec2::splat(2.0 * FOOTER_PADDING);
        for (ink, view) in [
            (room, TextFit::Fits),
            (room + Vec2::new(1.0, 0.0), TextFit::TooBig),
            (room + Vec2::new(0.0, 1.0), TextFit::TooBig),
        ] {
            assert_eq!(fit_of(ink, pane), view, "{ink:?}");
        }
    }
}
