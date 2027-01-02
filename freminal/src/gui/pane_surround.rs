// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The colour around each pane's text: its command-block gutter and the
//! window's margin beside it.
//!
//! The window paints its whole terminal area in its own theme's background,
//! margin included. A pane whose background is another colour (its own theme,
//! or one a program set) or has another opacity covers only its cells with it, which would leave a
//! band of the window's colour around them. So such a pane first fills its
//! *surround*, the rectangle [`pane_grid::pane_surround`] gives it, and the
//! gutter, the cells and everything else is drawn over that.
//!
//! The colour is the pane's base fill, so the band is always the colour behind
//! the text: a reversed screen (DECSCNM) reverses its band with it. A pane that
//! needs no base fill gets none here, and issues no draw.
//!
//! # Opacity
//!
//! The fill replaces what is beneath it rather than blending with it, as the
//! base fill does. Blended, it would mix with the window's fill and be more
//! opaque than the pane beside it.
//!
//! Under a user shader the cells are not drawn into the window but into the
//! shader's buffer, which is blended over the window afterwards. The surround
//! would then lie beneath the pane's own translucent background and add to its
//! opacity, so the callback of a translucent surround also clears the cells to
//! transparent. It does so beneath the pane, so that what egui paints over the
//! cells before the shader is composited is not cleared with them. An opaque
//! surround is left whole: nothing shows through an opaque background twice,
//! and cleared cells would show the desktop wherever a shader outputs
//! transparency.
//!
//! # Damage
//!
//! Classification: **bounded, with both extents known when the damage is
//! decided**. A pane's own damage stops at the pane, which the margin is
//! outside of. What the surrounds paint is a list of rectangles and colours, so
//! only an entry that is in one frame's list and not in the other's can have
//! changed a pixel, and its rectangle bounds the change. Clearing the cells
//! under a shader adds no trigger: a window with a shader presents in full.
//!
//! [`pane_grid::pane_surround`]: super::pane_grid::pane_surround

use std::sync::{Arc, Mutex, PoisonError};

use super::panes::PaneId;
use super::renderer::gl_facade::Gl;
use super::renderer::{PaneBackground, WindowPostRenderer};
use super::tabs::Tab;
use super::terminal::RenderState;
use super::window_post_pass::ShaderPass;
use egui_glow::CallbackFn;

/// The colour of one surround, and where it is.
#[derive(Debug, Clone, Copy, PartialEq)]
struct SurroundFill {
    /// In logical points.
    rect: egui::Rect,
    /// The colour, each channel in `0.0..=1.0`, not multiplied by the opacity.
    color: [f32; 3],
    /// In `0.0..=1.0`.
    opacity: f32,
}

impl SurroundFill {
    /// The fill of a pane with `background` and its surround at `rect`, or
    /// `None` when the pane is what the window around it is, in colour and in
    /// opacity.
    fn of(rect: egui::Rect, background: PaneBackground) -> Option<Self> {
        background.base_fill.map(|color| Self {
            rect,
            color,
            opacity: background.opacity,
        })
    }

    /// The shape that paints it.
    fn shape(self) -> egui::Shape {
        egui::Shape::Callback(egui::PaintCallback {
            rect: self.rect,
            callback: Arc::new(CallbackFn::new(move |info, painter| {
                self.paint(&info, &Gl::real(painter.gl()));
            })),
        })
    }

    /// [`Self::shape`] for a pane drawn through `post`'s shader: `cells`,
    /// where the pane draws, are left transparent in the window.
    fn shape_under_shader(
        self,
        cells: egui::Rect,
        post: Arc<Mutex<WindowPostRenderer>>,
    ) -> egui::Shape {
        egui::Shape::Callback(egui::PaintCallback {
            rect: self.rect,
            callback: Arc::new(CallbackFn::new(move |info, painter| {
                let gl = Gl::real(painter.gl());
                self.paint(&info, &gl);
                // Asked here, not when the shape was made: the callback before
                // the panes' may since have created the shader's buffer or
                // removed it, and without one the pane draws on this fill.
                let buffered = post
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .is_active();
                if buffered {
                    clear_redrawn(&info, cells, [0.0; 4], &gl);
                }
            })),
        })
    }

    /// Replace the pixels of the surround that this frame redraws.
    fn paint(self, info: &egui::PaintCallbackInfo, gl: &Gl<'_>) {
        let [r, g, b] = self.color.map(|channel| channel * self.opacity);
        clear_redrawn(info, self.rect, [r, g, b, self.opacity], gl);
    }
}

/// Set the pixels of `rect` that this frame redraws to `rgba`.
///
/// egui narrows the clip rectangle to the part of the window the frame
/// redraws, so what is left of `rect` inside it is all there is to paint. The
/// pixels are rounded as a paint callback's viewport is.
fn clear_redrawn(info: &egui::PaintCallbackInfo, rect: egui::Rect, rgba: [f32; 4], gl: &Gl<'_>) {
    let visible = egui::PaintCallbackInfo {
        viewport: rect.intersect(info.clip_rect),
        ..*info
    }
    .viewport_in_pixels();
    if visible.width_px <= 0 || visible.height_px <= 0 {
        return;
    }
    let [r, g, b, a] = rgba;
    // SAFETY: plain state calls on the context egui is painting with. It
    // sets its own scissor and blending again after a callback, and
    // whoever clears the window sets the clear colour each time.
    unsafe {
        gl.enable(glow::SCISSOR_TEST);
        gl.scissor(
            visible.left_px,
            visible.from_bottom_px,
            visible.width_px,
            visible.height_px,
        );
        gl.clear_color(r, g, b, a);
        gl.clear(glow::COLOR_BUFFER_BIT);
    }
}

/// A place in the painting order, beneath a pane, for its surround.
///
/// A pane's background is settled while the pane is drawn, and its surround
/// has to be painted before the rest of it, so the place is taken first and
/// filled in afterwards.
#[must_use]
pub(super) struct ReservedSurround {
    shape: egui::layers::ShapeIdx,
    rect: egui::Rect,
}

/// The surrounds one window painted, and where they differ from those of its
/// last frame.
#[derive(Debug, Default)]
pub(super) struct PaneSurrounds {
    /// This frame's fills, in the order the panes were drawn.
    drawn: Vec<SurroundFill>,
    /// The last frame's.
    previous: Vec<SurroundFill>,
    /// Where the two differ, in logical points.
    damaged: Vec<egui::Rect>,
    /// Where this frame's fills are in the painting order.
    places: Vec<(egui::layers::ShapeIdx, SurroundFill)>,
}

impl PaneSurrounds {
    /// Start a frame, before any of its panes is drawn.
    pub(super) fn begin(&mut self) {
        std::mem::swap(&mut self.previous, &mut self.drawn);
        self.drawn.clear();
        self.damaged.clear();
        self.places.clear();
    }

    /// Take the place of the surround at `rect`, beneath everything `painter`
    /// is given from here on. Call before the pane is drawn.
    pub(super) fn reserve(painter: &egui::Painter, rect: egui::Rect) -> ReservedSurround {
        ReservedSurround {
            shape: painter.add(egui::Shape::Noop),
            rect,
        }
    }

    /// Paint a reserved surround in the background the pane was just drawn
    /// with. `painter` is the one it was reserved on.
    pub(super) fn paint(
        &mut self,
        painter: &egui::Painter,
        reserved: &ReservedSurround,
        pane: &Mutex<RenderState>,
    ) {
        let background = pane
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .background();
        if let Some(fill) = SurroundFill::of(reserved.rect, background) {
            painter.set(reserved.shape, fill.shape());
            self.drawn.push(fill);
            self.places.push((reserved.shape, fill));
        }
    }

    /// Work out where this frame's surrounds differ from the last frame's.
    /// Call once every pane is drawn.
    pub(super) fn finish(&mut self) {
        let Self {
            drawn,
            previous,
            damaged,
            places: _,
        } = self;
        for (these, those) in [(&*drawn, &*previous), (&*previous, &*drawn)] {
            for fill in these {
                if !those.contains(fill) && !damaged.contains(&fill.rect) {
                    damaged.push(fill.rect);
                }
            }
        }
    }

    /// Under a user shader, have each translucent surround leave the cells
    /// inside it transparent. Call after [`Self::finish`], with the painter the
    /// surrounds were reserved on.
    ///
    /// `cells` are where the panes on screen draw, as [`visible_cells`] gives
    /// them, and are not looked at without a shader.
    pub(super) fn clear_cells_under_shader(
        &self,
        painter: &egui::Painter,
        post: &Arc<Mutex<WindowPostRenderer>>,
        cells: impl IntoIterator<Item = egui::Rect>,
    ) {
        let pass = ShaderPass::of(&post.lock().unwrap_or_else(PoisonError::into_inner));
        if pass == ShaderPass::Absent {
            return;
        }
        let cells: Vec<egui::Rect> = cells.into_iter().collect();
        for &(shape, fill) in &self.places {
            // Under an opaque fill nothing is blended twice, and clearing it
            // would let a shader's transparency through to the desktop.
            if fill.opacity >= 1.0 {
                continue;
            }
            if let Some(&inside) = cells.iter().find(|&&cells| fill.rect.contains_rect(cells)) {
                painter.set(shape, fill.shape_under_shader(inside, Arc::clone(post)));
            }
        }
    }

    /// The rectangles, in logical points, whose pixels the last
    /// [`Self::finish`] found to have changed.
    pub(super) fn damaged(&self) -> &[egui::Rect] {
        &self.damaged
    }
}

/// Where each pane of `layout` drew its cells in the frame just shown, which is
/// the viewport of its paint callback.
///
/// `layout` is the frame's: a pane it leaves out, as a zoom does, still holds
/// the rectangle of the last frame it was shown in.
pub(super) fn visible_cells<'a>(
    tab: &'a Tab,
    layout: &'a [(PaneId, egui::Rect)],
) -> impl Iterator<Item = egui::Rect> + 'a {
    layout
        .iter()
        .filter_map(|&(id, _)| tab.pane_tree.find(id))
        .map(|pane| pane.render_cache.pointer_report_inputs.terminal_rect)
}

#[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
mod pixel_harness_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: egui::Rect = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(100.0, 200.0));
    const RIGHT: egui::Rect =
        egui::Rect::from_min_max(egui::pos2(101.0, 0.0), egui::pos2(200.0, 200.0));
    const NORD: [f32; 3] = [0.18, 0.2, 0.25];
    const DRACULA: [f32; 3] = [0.16, 0.16, 0.21];

    /// The rectangles damaged by a frame whose panes have surrounds at these
    /// places and base fills of these colours, all opaque.
    fn frame(
        surrounds: &mut PaneSurrounds,
        panes: &[(egui::Rect, Option<[f32; 3]>)],
    ) -> Vec<egui::Rect> {
        surrounds.begin();
        for &(rect, base_fill) in panes {
            let background = PaneBackground {
                opacity: 1.0,
                base_fill,
            };
            surrounds.drawn.extend(SurroundFill::of(rect, background));
        }
        surrounds.finish();
        surrounds.damaged().to_vec()
    }

    #[test]
    fn a_pane_of_the_windows_colour_has_no_surround_and_no_damage() {
        let mut surrounds = PaneSurrounds::default();

        let damaged = frame(&mut surrounds, &[(LEFT, None), (RIGHT, None)]);

        assert_eq!(damaged, [] as [egui::Rect; 0]);
        assert_eq!(surrounds.drawn, [] as [SurroundFill; 0]);
    }

    #[test]
    fn a_surround_that_comes_changes_colour_or_goes_damages_its_own_rectangle() {
        let mut surrounds = PaneSurrounds::default();

        let came = frame(&mut surrounds, &[(LEFT, Some(NORD)), (RIGHT, None)]);
        assert_eq!(came, [LEFT]);

        let same = frame(&mut surrounds, &[(LEFT, Some(NORD)), (RIGHT, None)]);
        assert_eq!(
            same,
            [] as [egui::Rect; 0],
            "an unchanged frame damages nothing"
        );

        let changed = frame(&mut surrounds, &[(LEFT, Some(DRACULA)), (RIGHT, None)]);
        assert_eq!(changed, [LEFT], "one rectangle, reported once");

        let gone = frame(&mut surrounds, &[(LEFT, None), (RIGHT, None)]);
        assert_eq!(gone, [LEFT]);
    }

    /// A title bar that appears takes the margin above it away from the pane,
    /// though the pane is where it was and the colour it was.
    #[test]
    fn a_surround_that_changes_size_damages_its_old_rectangle_and_its_new_one() {
        let mut surrounds = PaneSurrounds::default();
        frame(&mut surrounds, &[(LEFT, Some(NORD))]);
        let below_a_bar = LEFT.with_min_y(30.0);

        let damaged = frame(&mut surrounds, &[(below_a_bar, Some(NORD))]);

        assert_eq!(damaged, [below_a_bar, LEFT]);
    }

    /// The shapes of the background layer.
    fn shapes(ctx: &egui::Context) -> Vec<egui::Shape> {
        ctx.graphics(|graphics| {
            graphics
                .get(egui::LayerId::background())
                .map(|list| {
                    list.all_entries()
                        .map(|entry| entry.shape.clone())
                        .collect()
                })
                .unwrap_or_default()
        })
    }

    #[test]
    fn only_the_surround_holding_the_cells_is_repainted_and_damage_is_unchanged() {
        let post = Arc::new(Mutex::new(WindowPostRenderer::new()));
        let ctx = egui::Context::default();
        let cells = RIGHT.shrink(8.0);
        let mut surrounds = PaneSurrounds::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let painter = ui.ctx().layer_painter(egui::LayerId::background());
            surrounds.begin();
            for rect in [LEFT, RIGHT] {
                let reserved = PaneSurrounds::reserve(&painter, rect);
                let fill = SurroundFill::of(
                    rect,
                    PaneBackground {
                        opacity: 0.5,
                        base_fill: Some(NORD),
                    },
                )
                .expect("a base fill");
                painter.set(reserved.shape, fill.shape());
                surrounds.drawn.push(fill);
                surrounds.places.push((reserved.shape, fill));
            }
            surrounds.finish();
            let (before, damaged) = (shapes(ui.ctx()), surrounds.damaged().to_vec());

            surrounds.clear_cells_under_shader(&painter, &post, [cells]);
            assert_eq!(shapes(ui.ctx()), before, "no shader, nothing to do");

            post.lock().expect("unpoisoned").pending_shader = Some(Some(String::new()));
            surrounds.clear_cells_under_shader(&painter, &post, [cells]);

            let after = shapes(ui.ctx());
            let changed: Vec<usize> = (0..after.len())
                .filter(|&i| after[i] != before[i])
                .collect();
            assert_eq!(changed, [1], "the right pane's surround");
            assert_eq!(surrounds.damaged(), damaged);
        });
        output.textures_delta.clear();
    }

    #[test]
    fn a_change_of_opacity_alone_damages_the_surround() {
        let fill = |opacity| {
            SurroundFill::of(
                LEFT,
                PaneBackground {
                    opacity,
                    base_fill: Some(NORD),
                },
            )
        };
        let mut surrounds = PaneSurrounds::default();
        surrounds.drawn.extend(fill(1.0));

        surrounds.begin();
        surrounds.drawn.extend(fill(0.5));
        surrounds.finish();

        assert_eq!(surrounds.damaged(), [LEFT]);
    }
}
