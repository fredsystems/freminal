// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pixel proof that rows an undersized glyph atlas left blank are repainted
//! once the atlas has room, even though nothing else says they changed.
//!
//! A frame whose glyphs do not all fit the atlas is drawn with some rows
//! missing their text. When a later build has room, those rows' pixels differ
//! from what is on screen, but their content is unchanged, so no row epoch
//! names them. The bounded damage therefore carries them separately as
//! `BoundedDamageSpans::revived_rows`. The unit tests in `widget.rs` pin the
//! rects the damage function reports and `atlas_shortfall_rebuild_tests.rs`
//! pins the widget computing which rows are revived; only a pixel test can
//! show that repainting those rects actually fills the blank rows in.
//!
//! The test draws a frame with a different glyph on every row (so an atlas
//! without room for all of them leaves whole rows out) with an atlas too
//! small for it, swaps in a production-size atlas, changes one unrelated, fully
//! drawn row, and presents that frame through the real
//! [`build_bounded_damage`], one scissor per reported rect, on top of the
//! first frame's pixels. The revived rows are computed as production does:
//! left out before and not left out now. A negative control withholds them
//! from the same damage call and must leave the rows blank, which proves the
//! assertion can see the defect.
//!
//! The check is per-rect under-coverage: every reported rect is presented on
//! its own. It does not exercise production's single bounding-box
//! `PresentRegion`, `DamageHistory` or buffer age, and the per-rect clear to
//! transparent black stands in for the windowing layer's scissored clear.

use conv2::ConvUtil;

use super::*;
use crate::gui::atlas::GlyphAtlas;
use crate::gui::renderer::PaneFrameDamage;
use crate::gui::renderer::headless::{
    CursorPresence, GlyphPattern, HeadlessRenderer, SyntheticFrame,
};
use crate::gui::renderer::pixel_harness::tests::capture_or_skip;
use crate::gui::renderer::pixel_harness::{
    AtlasSwapCapture, PixelFrame, capture_atlas_swap_damage_step,
};
use crate::gui::terminal::frame_dirty::ChangedRows;

const COLS: usize = 24;
const ROWS: usize = 12;

/// The row whose content changes on the second frame. It is the first row
/// drawn, so an undersized atlas never leaves it out.
const CHANGED_ROW: usize = 0;
/// The column of the explicit-background cell that appears on [`CHANGED_ROW`].
const CHANGED_COL: usize = 10;

/// The result of a test or helper that can fail on a harness error.
type TestResult<T> = Result<T, Box<dyn std::error::Error>>;

/// An atlas too small to hold the frame's glyphs.
fn undersized_atlas() -> GlyphAtlas {
    GlyphAtlas::new(32, 32)
}

/// An atlas of the production size, with room for every glyph.
fn production_atlas() -> GlyphAtlas {
    GlyphAtlas::new(1024, 4096)
}

/// The frame before the change: many distinct glyphs, no cursor.
const fn before_frame() -> SyntheticFrame {
    SyntheticFrame::new(COLS, ROWS)
        .with_cursor(CursorPresence::Hidden)
        .with_glyph_pattern(GlyphPattern::OnePerRow)
}

/// The frame after the change: one cell of [`CHANGED_ROW`] gains an explicit
/// background; no glyph changes.
const fn after_frame() -> SyntheticFrame {
    before_frame().with_explicit_background_cell(CHANGED_COL, CHANGED_ROW)
}

/// The bounded-damage inputs of a frame whose only extra source is the
/// revived rows.
const fn revived_spans(revived_rows: &[usize]) -> BoundedDamageSpans<'_> {
    BoundedDamageSpans {
        text_override_rows: &[],
        revived_rows,
        current_selection: None,
        previous_selection: None,
        current_hover: None,
        previous_hover: None,
        current_search_rows: &[],
        previous_search_rows: &[],
        current_cursor_quad: None,
        previous_cursor_quad: None,
    }
}

/// How the damage of the second frame names the rows the first one left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RevivedRowsDamage {
    /// Production: rows left out before and not left out now are damaged.
    Named,
    /// A negative control: they are withheld.
    Withheld,
}

/// The result of the two-frame run beside a fresh render of the second frame.
struct ShortfallRun {
    capture: AtlasSwapCapture,
    /// A fresh render of the second frame with the production-size atlas.
    fresh: PixelFrame,
}

/// Run the two frames, or `Ok(None)` when this environment has no GL context
/// (the shared guard decides skip versus fail).
fn run_shortfall(damage: RevivedRowsDamage, what: &str) -> TestResult<Option<ShortfallRun>> {
    let after = after_frame();
    // Probing with a plain capture keeps the skip policy in one place;
    // everything after it needs the context the probe just proved.
    let Some(fresh) = capture_or_skip(&after, what) else {
        return Ok(None);
    };

    let driver = HeadlessRenderer::new_for_tests()?;
    let (_, cell_h) = driver.cell_size_px();
    let (vp_w, vp_h) = driver.viewport_px(&after);
    let geometry = RowDamageGeometry {
        row_h_f: cell_h.approx_as::<f32>()?,
        viewport_width_px: vp_w.approx_as::<f32>()?,
        vp_left_px: 0.0,
        vp_top_px: 0.0,
        fb_height_px: vp_h,
    };
    let layout = FoldLayout {
        flat_window_start: 0,
        row_map: RowMap::new(ROWS, &[]),
        render_skip: 0,
    };

    let before = before_frame();
    let capture = capture_atlas_swap_damage_step(
        (&before, undersized_atlas()),
        (&after, production_atlas()),
        |left_out_before, left_out_after| {
            let revived: Vec<usize> = match damage {
                RevivedRowsDamage::Named => left_out_before
                    .iter()
                    .copied()
                    .filter(|row| !left_out_after.contains(row))
                    .collect(),
                RevivedRowsDamage::Withheld => Vec::new(),
            };
            let damage = build_bounded_damage(
                &ChangedRows::Rows(vec![CHANGED_ROW]),
                revived_spans(&revived),
                &layout.row_map,
                &layout,
                geometry,
                EmptyBoundedDamage::Full,
            );
            match damage {
                PaneFrameDamage::Region(rects) => rects
                    .into_iter()
                    .map(|r| (r.x, r.y, r.width, r.height))
                    .collect(),
                other => panic!("a bounded frame must report rects, got {other:?}"),
            }
        },
    )?;

    Ok(Some(ShortfallRun { capture, fresh }))
}

/// The undersized atlas must leave rows blank on the first frame and none on
/// the second, or the scenario is not the one under test.
fn assert_premise(run: &ShortfallRun) {
    assert!(
        !run.capture.left_out_before.is_empty(),
        "the undersized atlas must leave at least one row without glyphs"
    );
    assert!(
        !run.capture.left_out_before.contains(&CHANGED_ROW),
        "the changed row must be fully drawn on the first frame"
    );
    assert!(
        run.capture.left_out_after.is_empty(),
        "the production-size atlas must leave no row out, left out: {:?}",
        run.capture.left_out_after
    );
}

/// Rows the undersized atlas left blank must be repainted when the next
/// frame has room, even though the only changed row is another one: the
/// presented framebuffer is identical to a fresh render of that frame.
#[test]
fn rows_left_blank_by_a_small_atlas_are_repainted_once_the_atlas_has_room() -> TestResult<()> {
    let Some(run) = run_shortfall(RevivedRowsDamage::Named, "atlas-shortfall-revived")? else {
        return Ok(());
    };

    assert_premise(&run);
    assert_eq!(
        run.capture.presented.differing_pixels(&run.fresh, 0),
        Some(0),
        "damage-scissored presentation after the atlas gained room must be \
         pixel-identical to a fresh render of the same frame"
    );
    Ok(())
}

/// The negative control for the test above: the same two frames and the same
/// damage call, but the revived rows are withheld. The rows the first frame
/// left blank must then stay blank, so the framebuffer differs from a fresh
/// render, proving the assertion above can detect the defect.
#[test]
fn withholding_revived_rows_from_damage_leaves_them_blank() -> TestResult<()> {
    let Some(run) = run_shortfall(
        RevivedRowsDamage::Withheld,
        "atlas-shortfall-revived-control",
    )?
    else {
        return Ok(());
    };

    assert_premise(&run);
    assert!(
        run.capture
            .presented
            .differing_pixels(&run.fresh, 0)
            .is_some_and(|differing| differing > 0),
        "withholding the revived rows must leave the framebuffer different \
         from a fresh render of the second frame"
    );
    Ok(())
}
