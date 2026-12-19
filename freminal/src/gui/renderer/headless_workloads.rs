// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Workload assertions against the headless recording harness.
//!
//! Each test below drives [`super::headless`] over a described synthetic
//! frame and asserts **concrete** derived-metric counts, so a future change
//! that alters how much GL work a frame costs fails here rather than being
//! noticed by eye months later. The counts are reproducible because
//! `synthetic_grid` generates content from cell coordinates rather than
//! randomly.
//!
//! # What these tests stand in for, and what they do not
//!
//! Each assertion must say which real GUI path it represents,
//! so a later reader can tell "this is exactly what production does" from
//! "this is a representative approximation". Each test carries that note.
//!
//! Two of the six intended workloads are **deliberately absent**, and
//! their absence is a finding rather than an omission:
//!
//! - **Pointer motion** (over inert content, and with a URL on screen).
//!   The renderer does nothing different on pointer motion; the cost lives
//!   in the GUI event layer (`gui/pointer_motion.rs`, `gui/frame_damage.rs`)
//!   multiplied by a compositor-determined event *rate* this harness cannot
//!   observe. Measuring it here would produce a number that looks
//!   authoritative and means nothing. It is covered instead by the
//!   decision-layer tests in `gui::frame_damage` and by
//!   `freminal/benches/pointer_motion_bench.rs`, which reports cost *per
//!   event* and leaves the rate as an explicit, unmeasured multiplier.
//! - **Alt screen.** Switching to the alternate screen changes what the
//!   buffer layer produces, not how the renderer draws it. There is no
//!   renderer-level distinction to assert, so asserting one would be
//!   inventing a difference.
//!
//! # Why byte volumes are not asserted here
//!
//! Decided before any test was written, per `flaky-tests-are-bugs`: these
//! tests assert **call counts** (draw calls, state changes, upload counts),
//! which are pure control flow and identical on every platform. They do
//! **not** assert upload *byte volumes* or glyph-rasterisation counts,
//! which depend on the bundled font's rasterised glyph extents. Those are
//! deterministic for a given font version but would shift if the bundled
//! font were replaced — pinning them would convert a font bump into a
//! mysterious test failure. Byte volumes are reported from a
//! single named reference platform instead.

// This module is declared `#[cfg(all(test, feature = "gl-recording"))]`, so
// it is test-only code and the repo's panic-free rule does not apply.

use super::gl_facade::recording::{GlCall, GlCallPayload};
use super::gl_facade::surface::{DRAW_CALL_METHODS, STATE_CHANGE_METHODS, UPLOAD_METHODS};
use super::headless::{
    CursorPresence, HeadlessRenderer, SyntheticFrame, ToastPresence, record_cursor_only,
    record_steady_state,
};

/// The derived metrics the workload tests assert on, computed from a recorded log using
/// the groupings frozen in [`super::gl_facade::surface`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Metrics {
    total: usize,
    draws: usize,
    state_changes: usize,
    uploads: usize,
}

impl Metrics {
    fn of(calls: &[GlCall]) -> Self {
        Self {
            total: calls.len(),
            draws: calls
                .iter()
                .filter(|c| DRAW_CALL_METHODS.contains(&c.method))
                .count(),
            state_changes: calls
                .iter()
                .filter(|c| STATE_CHANGE_METHODS.contains(&c.method))
                .count(),
            uploads: calls
                .iter()
                .filter(|c| UPLOAD_METHODS.contains(&c.method))
                .count(),
        }
    }
}

/// Total instances submitted across every draw call in `calls`.
fn instances(calls: &[GlCall]) -> u64 {
    calls
        .iter()
        .filter_map(|c| match c.payload {
            GlCallPayload::Draw { instances, .. } => Some(u64::from(instances)),
            GlCallPayload::None | GlCallPayload::Upload { .. } => None,
        })
        .sum()
}

/// Bytes uploaded across every upload call in `calls`.
fn uploaded_bytes(calls: &[GlCall]) -> u64 {
    calls
        .iter()
        .filter_map(|c| match c.payload {
            GlCallPayload::Upload { bytes } => Some(bytes),
            GlCallPayload::None | GlCallPayload::Draw { .. } => None,
        })
        .sum()
}

/// A standard 80x24 grid — the size `PROFILING.md` uses for the
/// full-screen-redraw workload.
const fn standard() -> SyntheticFrame {
    SyntheticFrame::new(80, 24)
}

#[test]
fn init_dominates_a_single_frame() {
    // Stands in for: application startup, the first `renderer.init(gl)`
    // inside the terminal `PaintCallback` (`widget.rs:2960`). Runs once per
    // GL context, never per frame.
    //
    // This is the measurement that justifies `record_steady_state`
    // discarding init: one-time setup is roughly five times a whole frame,
    // so a harness that mixed them would report per-frame costs that were
    // mostly setup at low frame counts.
    let gl = super::gl_facade::Gl::recording();
    let mut driver = HeadlessRenderer::new_for_tests().expect("headless driver constructs");
    driver
        .init(&gl)
        .expect("init succeeds against the recording arm");
    let init = gl
        .recorded()
        .map_or_else(Vec::new, super::gl_facade::recording::RecordingState::calls);
    let init = Metrics::of(&init);

    let frame = Metrics::of(&record_steady_state(&standard(), 1).expect("frame records"));

    // With `gpu-profiling`, `TerminalRenderer::init` also reads
    // `GL_VERSION` once to detect timer-query capability. The recording
    // arm's empty version string resolves `Unavailable`, so that is the
    // only extra call; no query is ever issued.
    //
    // The pane base-fill VBO (`create_buffer`) is created
    // alongside the decoration pass, and the instanced background program
    // looks up three uniform locations (viewport, cell width, cell height):
    // it has no opacity uniform. No per-frame count changes while no OSC 11
    // override is active.
    let expected_init_calls = if cfg!(feature = "gpu-profiling") {
        262
    } else {
        261
    };
    assert_eq!(
        init.total, expected_init_calls,
        "one-time GL setup call count"
    );
    assert_eq!(init.draws, 0, "init draws nothing");
    assert_eq!(init.state_changes, 30);
    assert!(
        init.total > frame.total * 4,
        "init ({}) should dwarf one frame ({}) — if this ever stops being \
         true, `record_steady_state`'s init-discarding is no longer \
         load-bearing and the reporting can be simplified",
        init.total,
        frame.total
    );
}

#[test]
fn full_screen_redraw_costs_two_draw_calls() {
    // Stands in for: the full-rebuild branch of the terminal
    // `PaintCallback` (`widget.rs`, the `else` arm of `is_cursor_only`) —
    // i.e. `TerminalRenderer::draw_with_verts` with non-empty background,
    // decoration and foreground buffers. This is the TUI-redraw workload.
    let m = Metrics::of(&record_steady_state(&standard(), 1).expect("frame records"));

    // Two draws: one instanced background pass, one instanced foreground
    // pass. The decoration pass draws the cursor quad and is counted in the
    // same instanced family.
    assert_eq!(m.draws, 2, "full redraw issues two draw calls");
    assert_eq!(m.state_changes, 21);
    assert_eq!(m.uploads, 5);
    assert_eq!(m.total, 53);
}

#[test]
fn call_count_is_independent_of_grid_size() {
    // Stands in for: the same full-rebuild path at two terminal sizes.
    //
    // This is a genuine (and reassuring) property of the instanced
    // renderer, not an artefact: an 8x2 grid and an 80x24 grid issue
    // byte-identical *call* sequences. What scales is the instance count
    // and the uploaded byte volume, not the number of GL entry points
    // crossed. Any future change that makes call count scale with grid
    // size is a serious regression, and this test is what catches it.
    let small = record_steady_state(&SyntheticFrame::new(8, 2), 1).expect("small frame");
    let large = record_steady_state(&standard(), 1).expect("large frame");

    assert_eq!(
        Metrics::of(&small),
        Metrics::of(&large),
        "call counts must not scale with grid size"
    );
    assert!(
        instances(&small) < instances(&large),
        "instance counts must scale with grid size ({} vs {})",
        instances(&small),
        instances(&large)
    );
}

#[test]
fn hiding_the_cursor_removes_exactly_one_draw_call() {
    // Stands in for: a frame where the cursor is hidden (DECTCEM reset, or
    // the pane is unfocused), versus the same frame with it shown. The
    // difference is the decoration pass, which exists this frame only
    // because the cursor quad is in it.
    let shown = Metrics::of(&record_steady_state(&standard(), 1).expect("cursor shown"));
    let hidden = Metrics::of(
        &record_steady_state(&standard().with_cursor(CursorPresence::Hidden), 1)
            .expect("cursor hidden"),
    );

    assert_eq!(shown.draws, 2);
    assert_eq!(hidden.draws, 1, "no cursor means no decoration draw");
    assert_eq!(hidden.total, 38);
    assert_eq!(hidden.uploads, 3, "the decoration buffer is not uploaded");
}

#[test]
fn a_toast_more_than_doubles_frame_cost() {
    // Stands in for: the toast overlay's own `PaintCallback`
    // (`gui/toast.rs:1851`), which runs in addition to the terminal pane's.
    // Both toast passes are fully separate programs, VAOs and textures.
    //
    // Worth having a number for: a toast is not a decoration on an existing
    // frame, it is a second frame's worth of GL work layered on top, and it
    // additionally forces a Full present (`decide_frame_damage`'s
    // `toast_active` short-circuit) — which is the confound Obligation 2
    // has to hold fixed.
    let plain = Metrics::of(&record_steady_state(&standard(), 1).expect("no toast"));
    let toasted = Metrics::of(
        &record_steady_state(&standard().with_toast(ToastPresence::Present), 1)
            .expect("with toast"),
    );

    assert_eq!(plain.draws, 2);
    assert_eq!(toasted.draws, 4, "the toast adds a pill and a text draw");
    assert_eq!(toasted.total, 121);
    assert!(
        toasted.total > plain.total * 2,
        "toast frame ({}) versus plain frame ({})",
        toasted.total,
        plain.total
    );
}

/// The toast atlas must not replay its rasterisations
/// either.
///
/// The single-frame assertion above could not see this defect and did not
/// change when it was fixed. `sync_atlas_to_texture` takes the full-upload
/// branch on the frame that first rasterises the toast's glyphs, so the
/// stale-dirty-rect cost lands entirely on **frame 2** — which a one-frame
/// workload never reaches. That is exactly how the duplicated copy in
/// `toast_text_pass` survived.
///
/// Measured across the fix: frame 2's uploads went from 14 to 8 against a
/// steady-state 7, and the three-frame total from 370 calls to 358.
///
/// The residual one upload above steady state is the decoration buffer's
/// second double-buffer slot being sized for the first time, which is
/// the decoration-buffer gate's expected and permanent warm-up cost, not a replay.
#[test]
fn a_toast_does_not_replay_its_glyph_uploads_on_the_second_frame() {
    let toast = standard().with_toast(ToastPresence::Present);
    let one = Metrics::of(&record_steady_state(&toast, 1).expect("toast frame 1"));
    let two = Metrics::of(&record_steady_state(&toast, 2).expect("toast frames 1-2"));
    let three = Metrics::of(&record_steady_state(&toast, 3).expect("toast frames 1-3"));

    let frame_two_uploads = two.uploads - one.uploads;
    let frame_three_uploads = three.uploads - two.uploads;

    assert_eq!(
        frame_two_uploads,
        frame_three_uploads + 1,
        "frame 2 must cost steady state plus only the decoration buffer's \
         one-off sizing orphan ({frame_two_uploads} versus \
         {frame_three_uploads}); anything more is the toast atlas replaying \
         glyphs its full upload already covered"
    );
}

#[test]
fn cursor_only_saves_bandwidth_not_call_count() {
    // Stands in for: the `is_cursor_only` fast path in the terminal
    // `PaintCallback` (`widget.rs`), i.e.
    // `TerminalRenderer::draw_with_cursor_only_update`. Compared against
    // the full-rebuild path over the same number of settled frames.
    //
    // The finding this pins is that the "fast path" is a *bandwidth*
    // optimisation, not a call-count one. It issues the same two draw
    // calls and a comparable number of GL entry points; what it avoids is
    // re-uploading the background and foreground instance buffers. Anyone
    // reasoning about it as "the cheap path" in call-count terms is
    // mistaken.
    let full = record_steady_state(&standard(), 3).expect("full frames");
    let cursor = record_cursor_only(&standard(), 3).expect("cursor-only frames");

    assert_eq!(
        Metrics::of(&full).draws,
        6,
        "three full frames, two draws each"
    );
    assert_eq!(
        Metrics::of(&cursor).draws,
        6,
        "cursor-only issues the same draws as a full rebuild"
    );
    assert!(
        uploaded_bytes(&cursor) * 10 < uploaded_bytes(&full),
        "cursor-only should move at least an order of magnitude fewer bytes \
         ({} vs {})",
        uploaded_bytes(&cursor),
        uploaded_bytes(&full)
    );
}

/// An extras-only change moves the decoration tail and nothing else.
///
/// Stands in for: a cursor-only frame whose only difference is the extra
/// cursors (an application moving or adding them). The extras ride in the
/// decoration buffer's cursor tail, so the bytes uploaded are the main
/// cursor's quad plus one quad per extra cell and nothing more: a payload
/// that is a function of the cell count, not of the grid, and that stays an
/// order of magnitude below a full rebuild's.
#[test]
fn an_extras_only_change_uploads_a_bounded_payload() {
    /// Bytes one solid block's quad adds to the recorded uploads: six
    /// vertices of six floats, counted twice because the buffer is both
    /// sized and filled.
    const QUAD_BYTES: u64 = 2 * 36 * 4;

    let plain = record_cursor_only(&standard(), 1).expect("plain cursor-only");
    let one_run = standard().with_extra_run(3, 4, 5);
    let two_runs = one_run.with_extra_run(10, 20, 7);
    let one = record_cursor_only(&one_run, 1).expect("one run");
    let two = record_cursor_only(&two_runs, 1).expect("two runs");
    let full = record_steady_state(&two_runs, 1).expect("full frame");

    let base = uploaded_bytes(&plain);
    assert_eq!(base, QUAD_BYTES, "the plain tail is the main cursor's quad");
    assert_eq!(
        uploaded_bytes(&one) - base,
        5 * QUAD_BYTES,
        "five extra cells add five quads to the plain cursor-only upload"
    );
    assert_eq!(
        uploaded_bytes(&two) - base,
        12 * QUAD_BYTES,
        "twelve extra cells add twelve quads, wherever they are"
    );
    assert!(
        uploaded_bytes(&two) * 10 < uploaded_bytes(&full),
        "the extras-only frame stays an order of magnitude below a full rebuild ({} vs {})",
        uploaded_bytes(&two),
        uploaded_bytes(&full)
    );
}

/// The decoration buffer stops orphaning once its slot is
/// already big enough for a small payload.
///
/// Stands in for: the idle cursor-blink frame, which re-uploads only
/// `deco_verts` and whose floor is the cursor quad alone
/// (`CURSOR_QUAD_FLOATS` = 36 floats = 144 bytes).
///
/// The honest size of this win is asserted here rather than described:
/// **one zero-byte GL call per gated upload, and no bytes at all.** The
/// cost model is bandwidth, not call count, so this
/// is deliberately not presented as a bandwidth improvement. The first
/// upload into each of the two double-buffer slots still orphans, because
/// it is what sizes the storage; only the reuses are gated.
#[test]
fn a_small_decoration_payload_reuses_its_allocation_instead_of_orphaning() {
    let cursor = record_cursor_only(&standard(), 3).expect("cursor-only frames");

    let orphans = cursor
        .iter()
        .filter(|c| c.method == "buffer_data_size")
        .count();
    let writes = cursor
        .iter()
        .filter(|c| c.method == "buffer_sub_data_u8_slice")
        .count();

    assert_eq!(
        writes, 3,
        "each of the three cursor-only frames still writes its decoration \
         payload; the gate removes the orphan, never the write"
    );
    assert!(
        orphans < writes,
        "at least one cursor-only frame must reuse its slot's existing \
         allocation, got {orphans} orphans for {writes} writes"
    );
}

#[test]
fn a_full_atlas_upload_consumes_the_dirty_rects_it_already_covered() {
    // REGRESSION GUARD — see `Documents/DESIGN_DECISIONS.md`, "Damage
    // Model". This test originally pinned the *defect*; it was inverted (not
    // deleted) when the defect was fixed, and is the only guard this
    // behaviour has.
    //
    // Stands in for: the first two frames after a GL context is created,
    // and after any later event that sets the atlas's `full_reupload` flag
    // (atlas growth, a font change, `RenderState::clear_atlas`).
    //
    // `TerminalRenderer::sync_atlas` takes the full-reupload branch on the
    // first frame and uploads the whole atlas with one `tex_image_2d`. That
    // upload covers every pixel, so the rects queued before it are redundant
    // by construction and are now dropped there. The *second* frame must
    // therefore look like steady state, not like a per-glyph replay of the
    // first frame's rasterisations.
    let one = Metrics::of(&record_steady_state(&standard(), 1).expect("frame 1"));
    let two = Metrics::of(&record_steady_state(&standard(), 2).expect("frames 1-2"));
    let three = Metrics::of(&record_steady_state(&standard(), 3).expect("frames 1-3"));

    let frame_two_uploads = two.uploads - one.uploads;
    let frame_three_uploads = three.uploads - two.uploads;

    // Exactly one more than steady state, and the one is nameable: the
    // decoration buffer's orphan is gated on the slot already being
    // large enough, and `deco_vbo` is double-buffered, so frames 1 and 2
    // each pay a one-off sizing orphan for their own slot and frame 3 is the
    // first to reuse one. That is a known interaction with a known cause,
    // not a tolerance widened to make a red test green -- before the fix this
    // difference was 30 versus 4.
    assert_eq!(
        frame_two_uploads,
        frame_three_uploads + 1,
        "frame 2 must cost steady state plus only the second decoration \
         slot's one-off sizing orphan; the frame-1 full atlas upload already \
         covered every queued glyph ({frame_two_uploads} versus \
         {frame_three_uploads})"
    );

    // The paired control: frame 1 genuinely does more work than frame 2, so
    // the assertion above is not the degenerate "every frame is identical".
    // Compared like-for-like against `frame_two_uploads` (an upload-only
    // delta) rather than `one.total` (which also counts draws and state
    // changes) -- the two are not the same unit.
    assert!(
        one.uploads > frame_two_uploads,
        "frame 1 should still carry the one-off full-upload cost \
         ({} upload calls) that later frames do not",
        one.uploads
    );
    assert!(
        two.total < one.total * 2,
        "frame 2 must no longer roughly double the running GL call count \
         ({} for frames 1-2 versus {} for frame 1 alone)",
        two.total,
        one.total
    );
}

/// The OSC 11 pane base fill is free when absent and costs
/// exactly one draw and one upload when present.
///
/// Stands in for: a pane whose resolved default background differs from the
/// configured theme's (`PaneBackground::base_fill` is `Some`), drawn on both
/// the full-rebuild arm and the cursor-only arm of the terminal
/// `PaintCallback`. The no-override case is the common one, and the claim
/// that matters there is that it made no GL call it did not make before.
mod base_fill {
    use super::*;

    const FILL: Option<[u8; 3]> = Some([0x12, 0x34, 0x56]);

    #[test]
    fn no_override_makes_exactly_todays_calls_on_a_full_frame() {
        let plain = record_steady_state(&standard(), 1).expect("plain frame");
        let explicit_none = record_steady_state(&standard().with_base_fill(None), 1)
            .expect("explicit no-override frame");

        assert_eq!(
            plain, explicit_none,
            "no override must produce a byte-identical call log"
        );
        let m = Metrics::of(&plain);
        assert_eq!(
            (m.total, m.draws, m.state_changes, m.uploads),
            (53, 2, 21, 5)
        );
    }

    #[test]
    fn an_override_adds_exactly_one_draw_and_one_upload_on_a_full_frame() {
        let plain = Metrics::of(&record_steady_state(&standard(), 1).expect("plain frame"));
        let filled = record_steady_state(&standard().with_base_fill(FILL), 1).expect("fill frame");
        let m = Metrics::of(&filled);

        assert_eq!(m.draws, plain.draws + 1, "one extra draw: the fill quad");
        assert_eq!(m.uploads, plain.uploads + 1, "one extra upload: the quad");
        assert_eq!(
            filled
                .iter()
                .filter(|c| c.method == "buffer_data_u8_slice")
                .count(),
            1,
            "the fill is uploaded with a single buffer_data_u8_slice"
        );
    }

    #[test]
    fn the_fill_is_the_first_draw_of_the_frame_and_covers_six_vertices() {
        let filled = record_steady_state(&standard().with_base_fill(FILL), 1).expect("fill frame");
        let first_draw = filled
            .iter()
            .find(|c| DRAW_CALL_METHODS.contains(&c.method))
            .expect("a frame draws");

        assert_eq!(first_draw.method, "draw_arrays");
        assert_eq!(
            first_draw.payload,
            GlCallPayload::Draw {
                vertices: 6,
                instances: 1
            },
            "the first draw is the 6-vertex fill quad, ahead of every cell \
             background instance"
        );
    }

    #[test]
    fn no_override_makes_exactly_todays_calls_on_a_cursor_only_frame() {
        let plain = record_cursor_only(&standard(), 1).expect("plain cursor-only");
        let explicit_none = record_cursor_only(&standard().with_base_fill(None), 1)
            .expect("explicit no-override cursor-only");

        assert_eq!(plain, explicit_none);
    }

    #[test]
    fn an_override_adds_exactly_one_draw_and_one_upload_on_a_cursor_only_frame() {
        let plain = Metrics::of(&record_cursor_only(&standard(), 1).expect("plain cursor-only"));
        let filled = Metrics::of(
            &record_cursor_only(&standard().with_base_fill(FILL), 1).expect("fill cursor-only"),
        );

        assert_eq!(filled.draws, plain.draws + 1);
        assert_eq!(filled.uploads, plain.uploads + 1);
    }
}

/// The order of the image passes relative to the other passes of a pane.
///
/// Represents the real draw path of both the full and the cursor-only frame:
/// the images are placed, laid out and drawn by the same `build_image_verts`
/// and `draw_pane_layers` a pane uses. The recording keeps no handles, so a
/// draw is told apart by its method and what precedes it: an image quad is a
/// `draw_arrays` right after its texture bind, the decoration quad (the
/// cursor) is any other `draw_arrays`, and the two instanced draws are the
/// cell backgrounds and then the glyphs.
mod image_layer_order {
    use super::super::gl_facade::recording::GlCall;
    use super::super::headless::{
        CursorPresence, HeadlessDriverError, SyntheticFrame, SyntheticImage, record_cursor_only,
        record_steady_state,
    };

    /// A draw of a pane, by what it paints.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Pass {
        Image,
        CellBackgrounds,
        Decorations,
        Glyphs,
    }

    use Pass::{CellBackgrounds, Decorations, Glyphs, Image};

    /// `z` of the first image layer: under cell backgrounds.
    const BELOW_BACKGROUND: i32 = i32::MIN;
    /// `z` of the second layer: over backgrounds, under text.
    const BELOW_TEXT: i32 = -1;
    /// `z` of the third layer: over text.
    const ABOVE_TEXT: i32 = 0;

    fn passes(calls: &[GlCall]) -> Vec<Pass> {
        let mut instanced = 0;
        let mut out = Vec::new();
        for (index, call) in calls.iter().enumerate() {
            match call.method {
                "draw_arrays" => {
                    let after_texture_bind = index
                        .checked_sub(1)
                        .and_then(|previous| calls.get(previous))
                        .is_some_and(|previous| previous.method == "bind_texture");
                    out.push(if after_texture_bind {
                        Image
                    } else {
                        Decorations
                    });
                }
                "draw_arrays_instanced" => {
                    out.push(if instanced == 0 {
                        CellBackgrounds
                    } else {
                        Glyphs
                    });
                    instanced += 1;
                }
                _ => {}
            }
        }
        out
    }

    /// A frame with a cursor (the decoration pass), one explicit-background
    /// cell (the cell-background pass) and an image of one cell at each of
    /// `zs`, side by side.
    fn frame_with_images(zs: &[i32]) -> SyntheticFrame {
        let mut frame = SyntheticFrame::new(8, 2)
            .with_cursor(CursorPresence::Shown)
            .with_explicit_background_cell(7, 1);
        for (col, &z_index) in zs.iter().enumerate() {
            frame = frame.with_image(SyntheticImage::stretched(
                z_index,
                (col, 0),
                (1, 1),
                [255, 0, 0, 255],
            ));
        }
        frame
    }

    fn full_frame(zs: &[i32]) -> Result<Vec<Pass>, HeadlessDriverError> {
        Ok(passes(&record_steady_state(&frame_with_images(zs), 1)?))
    }

    fn cursor_only_frame(zs: &[i32]) -> Result<Vec<Pass>, HeadlessDriverError> {
        Ok(passes(&record_cursor_only(&frame_with_images(zs), 1)?))
    }

    /// One image under the backgrounds, two under the text and three over it
    /// (listed in no particular order: the draw order is by `z`), so each pass
    /// is identified by how many image draws it makes.
    const LAYERS_1_2_3: [i32; 6] = [
        ABOVE_TEXT,
        BELOW_TEXT,
        ABOVE_TEXT,
        BELOW_BACKGROUND,
        ABOVE_TEXT,
        BELOW_TEXT,
    ];

    const EXPECTED_ALL_LAYERS: [Pass; 9] = [
        Image, // one below the backgrounds
        CellBackgrounds,
        Image, // two below the text
        Image,
        Decorations,
        Glyphs,
        Image, // three above the text
        Image,
        Image,
    ];

    #[test]
    fn a_full_frame_draws_each_image_layer_at_its_place_in_the_order()
    -> Result<(), HeadlessDriverError> {
        assert_eq!(full_frame(&LAYERS_1_2_3)?, EXPECTED_ALL_LAYERS);
        Ok(())
    }

    #[test]
    fn a_cursor_only_frame_draws_the_same_order() -> Result<(), HeadlessDriverError> {
        assert_eq!(cursor_only_frame(&LAYERS_1_2_3)?, EXPECTED_ALL_LAYERS);
        Ok(())
    }

    #[test]
    fn a_frame_without_images_makes_no_image_draw() -> Result<(), HeadlessDriverError> {
        let expected = [CellBackgrounds, Decorations, Glyphs];
        assert_eq!(full_frame(&[])?, expected);
        assert_eq!(cursor_only_frame(&[])?, expected);
        Ok(())
    }

    #[test]
    fn an_empty_layer_makes_no_draw_and_the_others_keep_their_place()
    -> Result<(), HeadlessDriverError> {
        for (zs, expected) in [
            (
                vec![BELOW_BACKGROUND],
                vec![Image, CellBackgrounds, Decorations, Glyphs],
            ),
            (
                vec![BELOW_TEXT],
                vec![CellBackgrounds, Image, Decorations, Glyphs],
            ),
            (
                vec![ABOVE_TEXT],
                vec![CellBackgrounds, Decorations, Glyphs, Image],
            ),
            (
                vec![BELOW_BACKGROUND, ABOVE_TEXT],
                vec![Image, CellBackgrounds, Decorations, Glyphs, Image],
            ),
        ] {
            assert_eq!(full_frame(&zs)?, expected, "full frame, z = {zs:?}");
            assert_eq!(
                cursor_only_frame(&zs)?,
                expected,
                "cursor-only frame, z = {zs:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn the_layer_boundary_z_decides_the_pass() -> Result<(), HeadlessDriverError> {
        // `-1_073_741_824` is the first `z` over the backgrounds; one below it
        // is still under them.
        assert_eq!(
            full_frame(&[-1_073_741_824])?,
            [CellBackgrounds, Image, Decorations, Glyphs]
        );
        assert_eq!(
            full_frame(&[-1_073_741_825])?,
            [Image, CellBackgrounds, Decorations, Glyphs]
        );
        Ok(())
    }
}
