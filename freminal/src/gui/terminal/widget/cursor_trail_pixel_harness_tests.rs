// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pixel proof that a cursor gliding at fractional trail positions leaves no
//! stale cursor pixels behind when each frame presents only its damage.
//!
//! The cursor trail draws the cursor quad at an animated, fractional
//! position that need not sit on the real cursor row. The damage of a frame
//! must therefore cover the quad drawn last frame as well as the one drawn
//! now, or the old quad is never repainted and survives on screen. The unit
//! tests in `widget.rs` pin the rects the damage functions report; only a
//! pixel test can show that repainting those rects actually erases the old
//! quad.
//!
//! The test calls the real [`build_bounded_damage`] (a content-changing
//! frame) and [`cursor_only_damage`] (a content-unchanged glide frame) with
//! the quads the renderer really draws, then presents each frame through
//! `capture_damage_scissored_sequence`, one scissor per reported rect. A
//! negative control withholds the previous quad from the same damage
//! calls and must leave stale pixels, which proves the assertions can see
//! the defect. A second control reproduces the original defect: it damages
//! the real cursor rows instead of the drawn quads.
//!
//! The check is per-rect under-coverage: every reported rect is presented
//! on its own. It does not exercise production's single bounding-box
//! `PresentRegion`, `DamageHistory` or buffer age, and the per-rect clear to
//! transparent black stands in for the windowing layer's scissored clear.

use conv2::ConvUtil;
use freminal_common::themes::CATPPUCCIN_MOCHA;

use super::*;
use crate::gui::renderer::headless::{HeadlessRenderer, SyntheticFrame, synthetic_cursor};
use crate::gui::renderer::pixel_harness::tests::capture_or_skip;
use crate::gui::renderer::pixel_harness::{
    DamageScissoredStep, PixelFrame, StepRepaint, capture, capture_damage_scissored_sequence,
};
use crate::gui::renderer::{PaneDamageRect, PaneFrameDamage};
use crate::gui::terminal::frame_dirty::ChangedRows;

const COLS: usize = 24;
const ROWS: usize = 12;

/// The result of a test or helper that can fail on a harness error.
type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

/// The row whose content changes on every content-changing step, far from the
/// rows the cursor glides through.
const CHANGED_ROW: usize = 8;
/// The column of the cell that toggles on [`CHANGED_ROW`].
const CHANGED_COL: usize = 10;

/// Whether the explicit-background cell on [`CHANGED_ROW`] is present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangedRowContent {
    Plain,
    Marked,
}

/// What a glide step changes besides the cursor position.
#[derive(Debug, Clone, Copy)]
enum StepKind {
    /// The content of [`CHANGED_ROW`] changes: a full rebuild bounded to that
    /// row and the cursor quads.
    ContentChange(ChangedRowContent),
    /// Nothing but the cursor moves: the cursor-only fast path.
    CursorOnly,
}

/// One frame of the glide: the cursor position in hundredths of a cell.
#[derive(Debug, Clone, Copy)]
struct GlideStep {
    col_centi: u16,
    row_centi: u16,
    kind: StepKind,
}

/// Where the cursor sits (and what is drawn) before the glide starts.
const START_CENTI: (u16, u16) = (300, 200);

/// The glide: down through rows 2 to 4 at fractional columns, with the
/// content-changing and cursor-only frames interleaved. The cursor never
/// shares a row with [`CHANGED_ROW`], and the final quad is disjoint from
/// every earlier one.
const GLIDE: [GlideStep; 5] = [
    GlideStep {
        col_centi: 340,
        row_centi: 240,
        kind: StepKind::ContentChange(ChangedRowContent::Marked),
    },
    GlideStep {
        col_centi: 420,
        row_centi: 290,
        kind: StepKind::CursorOnly,
    },
    GlideStep {
        col_centi: 470,
        row_centi: 330,
        kind: StepKind::ContentChange(ChangedRowContent::Plain),
    },
    GlideStep {
        col_centi: 510,
        row_centi: 360,
        kind: StepKind::CursorOnly,
    },
    GlideStep {
        col_centi: 550,
        row_centi: 400,
        kind: StepKind::ContentChange(ChangedRowContent::Marked),
    },
];

/// What the damage calls of the glide are built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CursorDamageModel {
    /// The production behaviour: the drawn quads, previous and current, are
    /// damaged.
    DrawnQuads,
    /// A negative control: the previous drawn quad is withheld.
    DrawnQuadsWithoutPrevious,
    /// A negative control reproducing the original defect: the real cursor
    /// cell is damaged instead of the drawn quads. The real cursor is at the
    /// glide's target cell from the first step on, and the trail only
    /// animates the drawn quad toward it. Content-changing frames damage the
    /// real rows of the previous and current real cells as full-width runs
    /// and no quads; cursor-only frames damage the current quad plus the
    /// previous real cell, and only when the real cell changed (so, once the
    /// real cell has reached the target, not at all).
    RealCursorCells,
}

/// A complete glide, presented through damage-scissored frames, beside a
/// fresh full render of its final state.
struct GlideRun {
    /// The framebuffer after the initial frame and every damaged step.
    presented: PixelFrame,
    /// A fresh full render of the final step.
    fresh: PixelFrame,
    /// The quad drawn on each frame, the initial frame first.
    quads: Vec<CursorQuadRect>,
}

const fn frame_at(col_centi: u16, row_centi: u16, content: ChangedRowContent) -> SyntheticFrame {
    let frame = SyntheticFrame::new(COLS, ROWS).with_cursor_at_centicells(col_centi, row_centi);
    match content {
        ChangedRowContent::Plain => frame,
        ChangedRowContent::Marked => frame.with_explicit_background_cell(CHANGED_COL, CHANGED_ROW),
    }
}

/// The bounded-damage inputs of a frame whose only cursor sources are its two
/// quads: nothing is selected, hovered or searched.
const fn cursor_spans(
    current: Option<CursorQuadRect>,
    previous: Option<CursorQuadRect>,
) -> BoundedDamageSpans<'static> {
    BoundedDamageSpans {
        text_override_rows: &[],
        revived_rows: &[],
        current_selection: None,
        previous_selection: None,
        current_hover: None,
        previous_hover: None,
        current_search_rows: &[],
        previous_search_rows: &[],
        current_cursor_quad: current,
        previous_cursor_quad: previous,
    }
}

/// The scissor rects a damage report asks the present to cover.
fn scissors_of(damage: PaneFrameDamage) -> Vec<(i32, i32, i32, i32)> {
    let as_scissor = |r: PaneDamageRect| (r.x, r.y, r.width, r.height);
    match damage {
        PaneFrameDamage::Region(rects) => rects.into_iter().map(as_scissor).collect(),
        PaneFrameDamage::CursorOnly(Some(rect)) => vec![as_scissor(rect)],
        other => panic!("a bounded frame must report rects, got {other:?}"),
    }
}

/// The fixed surroundings every step's damage decision runs in.
struct DamageEnv {
    geometry: RowDamageGeometry,
    layout: FoldLayout,
    fb_height_px: i32,
}

/// What one glide step's damage decision is built from.
struct StepDamageInputs {
    model: CursorDamageModel,
    kind: StepKind,
    /// The quad drawn on this step.
    current: CursorQuadRect,
    /// The quad drawn on the previous frame, as production tracks it, or
    /// `None` when the model withholds it.
    drawn_previous: Option<CursorQuadRect>,
    /// The previous real cursor cell's quad, or `None` when the real cell
    /// did not change since the previous step.
    real_vacated_quad: Option<CursorQuadRect>,
    /// The previous and current real cursor rows.
    real_rows: (u16, u16),
}

/// The repaint kind and damage `inputs.model` reports for one glide step.
fn step_damage(inputs: &StepDamageInputs, env: &DamageEnv) -> (StepRepaint, PaneFrameDamage) {
    let real_cells = inputs.model == CursorDamageModel::RealCursorCells;
    match inputs.kind {
        StepKind::ContentChange(_) => {
            let (rows, spans) = if real_cells {
                (
                    vec![
                        CHANGED_ROW,
                        usize::from(inputs.real_rows.0),
                        usize::from(inputs.real_rows.1),
                    ],
                    cursor_spans(None, None),
                )
            } else {
                (
                    vec![CHANGED_ROW],
                    cursor_spans(Some(inputs.current), inputs.drawn_previous),
                )
            };
            (
                StepRepaint::FullRebuild,
                build_bounded_damage(
                    &ChangedRows::Rows(rows),
                    spans,
                    &env.layout.row_map,
                    &env.layout,
                    env.geometry,
                    EmptyBoundedDamage::Full,
                ),
            )
        }
        StepKind::CursorOnly => {
            let previous = if real_cells {
                inputs.real_vacated_quad
            } else {
                inputs.drawn_previous
            };
            (
                StepRepaint::CursorOnly,
                cursor_only_damage(inputs.current, previous, 0.0, 0.0, env.fb_height_px),
            )
        }
    }
}

/// Run the glide, or `Ok(None)` when this environment has no GL context (the
/// shared guard decides skip versus fail).
fn run_glide(model: CursorDamageModel, what: &str) -> TestResult<Option<GlideRun>> {
    let initial = frame_at(START_CENTI.0, START_CENTI.1, ChangedRowContent::Plain);
    // Probing with the initial frame alone keeps the skip policy in one
    // place; everything after it needs the context the probe just proved.
    if capture_or_skip(&initial, what).is_none() {
        return Ok(None);
    }

    let driver = HeadlessRenderer::new_for_tests()?;
    let (cell_w, cell_h) = driver.cell_size_px();
    let (vp_w, vp_h) = driver.viewport_px(&initial);
    let geometry = RowDamageGeometry {
        row_h_f: cell_h.approx_as::<f32>()?,
        viewport_width_px: vp_w.approx_as::<f32>()?,
        vp_left_px: 0.0,
        vp_top_px: 0.0,
        fb_height_px: vp_h,
    };
    let env = DamageEnv {
        geometry,
        layout: FoldLayout {
            flat_window_start: 0,
            row_map: RowMap::new(ROWS, &[]),
            render_skip: 0,
        },
        fb_height_px: vp_h,
    };
    let quad_of = |frame: &SyntheticFrame| {
        CursorQuadRect::of(
            &synthetic_cursor(frame),
            cell_w,
            cell_h,
            (f32::MAX, f32::MAX),
        )
    };

    // The real cursor cell is the integer part of a position in hundredths of
    // a cell. Before the glide it is the start cell; from the first step on
    // it is the target cell, the glide's final position.
    let real_cell_of = |col_centi: u16, row_centi: u16| (col_centi / 100, row_centi / 100);
    let Some(target) = GLIDE.last() else {
        return Err("the glide has no steps".into());
    };
    let target_real = real_cell_of(target.col_centi, target.row_centi);
    let real_cell_quad =
        |(col, row): (u16, u16)| quad_of(&frame_at(col * 100, row * 100, ChangedRowContent::Plain));

    let mut quads = vec![quad_of(&initial)];
    let mut previous_real = real_cell_of(START_CENTI.0, START_CENTI.1);
    let mut content = ChangedRowContent::Plain;
    let mut last_frame = initial;
    let mut steps = Vec::new();
    for step in GLIDE {
        if let StepKind::ContentChange(changed) = step.kind {
            content = changed;
        }
        let frame = frame_at(step.col_centi, step.row_centi, content);
        let current = quad_of(&frame);
        let current_real = target_real;
        let previous = match model {
            CursorDamageModel::DrawnQuads => quads.last().copied(),
            CursorDamageModel::DrawnQuadsWithoutPrevious | CursorDamageModel::RealCursorCells => {
                None
            }
        };
        let inputs = StepDamageInputs {
            model,
            kind: step.kind,
            current,
            drawn_previous: previous,
            real_vacated_quad: (current_real != previous_real)
                .then(|| real_cell_quad(previous_real)),
            real_rows: (previous_real.1, current_real.1),
        };
        let (repaint, damage) = step_damage(&inputs, &env);
        steps.push(DamageScissoredStep {
            frame,
            repaint,
            scissors: scissors_of(damage),
        });
        quads.push(current);
        previous_real = current_real;
        last_frame = frame;
    }

    let presented = capture_damage_scissored_sequence(
        &frame_at(START_CENTI.0, START_CENTI.1, ChangedRowContent::Plain),
        &steps,
    )?;
    let fresh = capture(&last_frame)?;

    Ok(Some(GlideRun {
        presented,
        fresh,
        quads,
    }))
}

/// The theme's cursor colour as the opaque RGBA the renderer writes.
const fn cursor_rgba() -> [u8; 4] {
    let (r, g, b) = CATPPUCCIN_MOCHA.cursor;
    [r, g, b, 255]
}

/// Whether the pixel whose centre is `(cx, cy)` (top-left origin) lies in
/// `quad` grown by one pixel on every side, the slack rasterisation edges
/// need.
const fn in_padded_quad(quad: &CursorQuadRect, cx: f32, cy: f32) -> bool {
    cx >= quad.x - 1.0
        && cx < quad.x + quad.width + 1.0
        && cy >= quad.y - 1.0
        && cy < quad.y + quad.height + 1.0
}

/// How many pixels inside `quads[index]` are the cursor colour in `frame`,
/// ignoring pixels near any later quad (those may legitimately be cursor
/// coloured because a later frame drew the cursor there).
fn cursor_pixels_only_in_quad(
    frame: &PixelFrame,
    quads: &[CursorQuadRect],
    index: usize,
) -> TestResult<usize> {
    let (Some(quad), Some(later)) = (quads.get(index), quads.get(index + 1..)) else {
        return Err(format!("no quad at index {index}").into());
    };
    let x_range =
        quad.x.floor().approx_as::<u32>()?..(quad.x + quad.width).ceil().approx_as::<u32>()?;
    let y_range =
        quad.y.floor().approx_as::<u32>()?..(quad.y + quad.height).ceil().approx_as::<u32>()?;

    let mut count = 0;
    for y in y_range {
        for x in x_range.clone() {
            let cx = x.approx_as::<f32>()? + 0.5;
            let cy = y.approx_as::<f32>()? + 0.5;
            let near_later = later.iter().any(|l| in_padded_quad(l, cx, cy));
            if !near_later && frame.pixel(x, y) == Some(cursor_rgba()) {
                count += 1;
            }
        }
    }
    Ok(count)
}

/// Gliding the cursor through rows whose content never changes, while a
/// distant row changes on every content-changing frame, must leave no stale
/// cursor pixel when each frame presents only its reported damage: the
/// presented framebuffer is identical to a fresh render of the final state,
/// and no earlier quad still shows the cursor colour.
#[test]
fn a_gliding_cursor_leaves_no_stale_pixels_under_damage_scissoring() -> TestResult<()> {
    let Some(run) = run_glide(CursorDamageModel::DrawnQuads, "cursor-trail-glide")? else {
        return Ok(());
    };

    for index in 0..run.quads.len().saturating_sub(1) {
        assert_eq!(
            cursor_pixels_only_in_quad(&run.presented, &run.quads, index)?,
            0,
            "quad {index} of the glide still shows stale cursor pixels"
        );
    }
    assert_eq!(
        run.presented.differing_pixels(&run.fresh, 0),
        Some(0),
        "damage-scissored presentation of the glide must be pixel-identical \
         to a fresh render of its final state"
    );
    Ok(())
}

/// The negative control for the test above: the same glide and the same
/// damage calls, but the previous quad is withheld. The old quads must then
/// survive as stale cursor pixels and the framebuffer must differ from a
/// fresh render, proving the assertions above can detect the defect.
#[test]
fn omitting_the_previous_quad_from_damage_leaves_stale_cursor_pixels() -> TestResult<()> {
    let Some(run) = run_glide(
        CursorDamageModel::DrawnQuadsWithoutPrevious,
        "cursor-trail-glide-control",
    )?
    else {
        return Ok(());
    };

    assert!(
        cursor_pixels_only_in_quad(&run.presented, &run.quads, 0)? > 0,
        "the quad drawn before the glide began must still be on screen when \
         no frame damages the previous quad"
    );
    assert!(
        cursor_pixels_only_in_quad(&run.presented, &run.quads, 1)? > 0,
        "the quad of the first glide step must still be on screen when no \
         frame damages the previous quad"
    );
    assert!(
        run.presented
            .differing_pixels(&run.fresh, 0)
            .is_some_and(|differing| differing > 0),
        "withholding the previous quad must leave the framebuffer different \
         from a fresh render of the final state"
    );
    Ok(())
}

/// The second negative control, reproducing the original defect: the real
/// cursor sits at the glide's target cell while the trail draws the quad at
/// animated positions behind it, so damaging the real cursor rows (as
/// full-width row runs) and the real cursor cell, never the quads actually
/// drawn, misses the old quads. Stale cursor pixels must remain among the
/// earlier quads and the framebuffer must differ from a fresh render.
///
/// Modelling the real cell as the integer part of each animated position
/// instead would not reproduce the defect here: the previous real cell and
/// row runs then happen to cover every drawn quad of this glide.
#[test]
fn damaging_real_cursor_rows_instead_of_drawn_quads_leaves_stale_cursor_pixels() -> TestResult<()> {
    let Some(run) = run_glide(
        CursorDamageModel::RealCursorCells,
        "cursor-trail-glide-real-rows-control",
    )?
    else {
        return Ok(());
    };

    let mut stale_quads = 0;
    for index in 0..run.quads.len().saturating_sub(1) {
        if cursor_pixels_only_in_quad(&run.presented, &run.quads, index)? > 0 {
            stale_quads += 1;
        }
    }
    assert!(
        stale_quads > 0,
        "damaging only the real cursor rows must leave stale cursor pixels \
         among the earlier quads"
    );
    assert!(
        run.presented
            .differing_pixels(&run.fresh, 0)
            .is_some_and(|differing| differing > 0),
        "damaging only the real cursor rows must leave the framebuffer \
         different from a fresh render of the final state"
    );
    Ok(())
}
