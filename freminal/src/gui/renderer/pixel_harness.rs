// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pixel capture for the Phase 2 harness.
//!
//! One concept: rendering a [`SyntheticFrame`] into a real GL context and
//! getting the resulting pixels back. This is the half of the harness that
//! answers *what* was drawn; [`super::headless`] answers *how often* and
//! *how expensively*.
//!
//! `PROFILING.md` names the absence of this as freminal's single biggest
//! methodology gap: "a regression that changes what is drawn, rather than
//! how often, is undetectable in CI."
//!
//! # Requirements
//!
//! Mesa plus a live `$DISPLAY` — in practice the Linux `default` Nix dev
//! shell, under `xvfb-run`:
//!
//! ```sh
//! xvfb-run -a cargo test -p freminal --features gl-pixel
//! ```
//!
//! Every entry point returns [`PixelHarnessError::NoContext`] rather than
//! panicking when that is unavailable, so callers can skip cleanly.
//!
//! # What is rendered
//!
//! The same [`super::headless::HeadlessRenderer`] Phase 1 drives, but
//! against `Gl::real` instead of `Gl::recording` — so this exercises the
//! true `glow` path end to end: real shader compilation, real uploads, real
//! rasterisation. That reuse is deliberate. A separate rendering path for
//! pixels would have been a second thing to keep in sync with production,
//! and it would have made a pixel result and a call-count result
//! non-comparable.

use conv2::ConvUtil;
use freminal_windowing::gl_context_offscreen::OffscreenGl;
use glow::HasContext;

use super::gl_facade::Gl;
use super::headless::{HeadlessDriverError, HeadlessRenderer, SyntheticFrame};
#[cfg(test)]
use crate::gui::atlas::GlyphAtlas;

/// Failures from capturing a frame.
#[derive(Debug, thiserror::Error)]
pub enum PixelHarnessError {
    /// No offscreen GL context could be created — almost always a missing
    /// `$DISPLAY` (not under `xvfb-run`) or absent Mesa. Callers should
    /// skip rather than fail.
    #[error("no offscreen GL context: {0}")]
    NoContext(#[from] freminal_windowing::Error),
    /// The headless driver itself failed (font loading, GL init).
    #[error("headless driver: {0}")]
    Driver(#[from] HeadlessDriverError),
    /// The frame's computed pixel size was not usable.
    #[error("invalid frame size: {0}x{1}")]
    InvalidSize(i32, i32),
}

/// A captured RGBA8 image, top-left origin.
///
/// GL's `read_pixels` uses a bottom-left origin; [`capture`] flips rows on
/// the way out so this type matches every image format and every human
/// expectation. Doing the flip once here rather than at each comparison
/// site is what keeps golden files viewable in an ordinary image viewer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PixelFrame {
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// `width * height * 4` bytes, RGBA8, row-major from the top.
    pub rgba: Vec<u8>,
}

impl PixelFrame {
    /// The RGBA quadruple at `(x, y)`, top-left origin, or `None` if either
    /// coordinate is outside the image.
    ///
    /// `x` is bounds-checked against `width` explicitly, and that check is
    /// load-bearing rather than defensive: without it, an out-of-range `x`
    /// still lands inside `rgba` and silently resolves to a pixel on a
    /// later row — `pixel(width, 0)` would return `(0, 1)`. A wrong pixel
    /// is worse than no pixel in a comparison harness.
    #[must_use]
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let width: usize = self.width.value_as().ok()?;
        let idx = y
            .value_as::<usize>()
            .ok()?
            .checked_mul(width)?
            .checked_add(x.value_as::<usize>().ok()?)?
            .checked_mul(4)?;
        let slice = self.rgba.get(idx..idx.checked_add(4)?)?;
        Some([slice[0], slice[1], slice[2], slice[3]])
    }

    /// Count of pixels differing from `other` by more than `channel_bound`
    /// in any channel, or `None` if the two differ in dimensions.
    #[must_use]
    pub fn differing_pixels(&self, other: &Self, channel_bound: u8) -> Option<usize> {
        if self.width != other.width || self.height != other.height {
            return None;
        }
        let differing = self
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(other.rgba.as_chunks::<4>().0.iter())
            .filter(|(a, b)| {
                a.iter()
                    .zip(b.iter())
                    .any(|(x, y)| x.abs_diff(*y) > channel_bound)
            })
            .count();
        Some(differing)
    }
}

/// Shared setup for every pixel-capture entry point below: size the
/// viewport from `frame`, create a fresh offscreen GL context, wrap it in
/// a [`Gl`] just long enough to run `driver.init`, and hand back the
/// initialized driver alongside the still-live offscreen context.
///
/// This returns `(HeadlessRenderer, OffscreenGl, u32, u32)` rather than an
/// already-wrapped [`Gl`], because `Gl::real` borrows the [`OffscreenGl`]
/// it wraps (`Gl::real(off.gl())`) — a `Gl` tied to a local `off` cannot
/// outlive this function's return. Callers construct their own
/// `Gl::real(off.gl())` immediately after calling this, once `off` lives in
/// their own stack frame.
///
/// A new context per call is deliberate: it makes each capture independent,
/// so a test cannot be polluted by GL state a previous one left behind, and
/// it removes any ordering dependency between tests. Context creation under
/// llvmpipe is cheap enough that this is not worth optimising.
///
/// # Errors
///
/// [`PixelHarnessError::NoContext`] when no GL context is available (skip,
/// do not fail); [`PixelHarnessError::Driver`] for font or GL-init
/// failures; [`PixelHarnessError::InvalidSize`] for a degenerate frame.
fn setup_capture(
    frame: &SyntheticFrame,
) -> Result<(HeadlessRenderer, OffscreenGl, u32, u32), PixelHarnessError> {
    // The driver touches no GL in `new`, so it can be asked for the
    // viewport size before a context exists to size the pbuffer to match.
    let mut driver = HeadlessRenderer::for_harness()?;
    let (vp_w, vp_h) = driver.viewport_px(frame);
    let (width, height) = match (u32::try_from(vp_w), u32::try_from(vp_h)) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 => (w, h),
        _ => return Err(PixelHarnessError::InvalidSize(vp_w, vp_h)),
    };

    let off = OffscreenGl::new(width, height)?;
    {
        let gl = Gl::real(off.gl());
        driver.init(&gl)?;
    }
    set_blend_for(&off, frame);

    Ok((driver, off, width, height))
}

/// Set the blend state `frame` is drawn with.
///
/// Production draws into egui's blend state, which `prepare_painting` leaves
/// on with the premultiplied-alpha function before every pane callback, and the
/// renderer relies on that (the passes that draw with blending off switch it
/// back on afterwards). The blend function is therefore set explicitly for
/// every frame, opaque ones too. Blending itself is enabled only for a
/// translucent frame, whose pixels depend on it: the committed opaque-frame
/// results were captured with the offscreen context's overwrite, and with an
/// opaque frame the two agree except where antialiased glyph edges and
/// partly transparent images composite. Called before **every** drawn frame,
/// not once per context, so a capture of frames of different opacities on one
/// context does not draw a later frame with an earlier one's state.
fn set_blend_for(off: &OffscreenGl, frame: &SyntheticFrame) {
    // SAFETY: plain state calls on the context `off` owns.
    unsafe {
        off.gl().blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        if frame.opacity_percent < 100 {
            off.gl().enable(glow::BLEND);
        } else {
            off.gl().disable(glow::BLEND);
        }
    }
}

/// Render `frame` into a fresh offscreen context and capture the result.
///
/// # Errors
///
/// [`PixelHarnessError::NoContext`] when no GL context is available (skip,
/// do not fail); [`PixelHarnessError::Driver`] for font or GL-init
/// failures; [`PixelHarnessError::InvalidSize`] for a degenerate frame.
pub fn capture(frame: &SyntheticFrame) -> Result<PixelFrame, PixelHarnessError> {
    let (mut driver, off, width, height) = setup_capture(frame)?;
    let gl = Gl::real(off.gl());

    driver.draw_frame(&gl, frame);

    Ok(read_back(off.gl(), width, height))
}

/// Render `frame` once, then `cursor_only_frames` further **cursor-only**
/// frames on the same renderer, and capture the last one.
///
/// [`capture`] draws exactly one frame into a fresh
/// renderer, which cannot see any defect that only appears once a GPU buffer
/// is *reused* across frames — and buffer reuse is precisely what the
/// decoration-buffer gate introduces by letting a small decoration payload skip the orphan when the
/// slot's existing allocation is already large enough. The first upload into
/// each `deco_vbo` slot still orphans (it has to, to size the storage), so a
/// single-frame capture takes only the unchanged path.
///
/// Three cursor-only frames is the smallest count that exercises the gate on
/// both double-buffer slots and then again on the first, which is where a
/// stale-allocation bug would show.
///
/// # Errors
///
/// As [`capture`].
pub fn capture_after_cursor_only_frames(
    frame: &SyntheticFrame,
    cursor_only_frames: usize,
) -> Result<PixelFrame, PixelHarnessError> {
    let (mut driver, off, width, height) = setup_capture(frame)?;
    let gl = Gl::real(off.gl());

    driver.draw_frame(&gl, frame);
    for _ in 0..cursor_only_frames {
        driver.draw_cursor_only(&gl, frame);
    }

    Ok(read_back(off.gl(), width, height))
}

/// Render `frame` once, clear the framebuffer to transparent black, draw one
/// **cursor-only** frame, and capture the result.
///
/// [`capture_after_cursor_only_frames`] draws on a
/// framebuffer that already holds the full frame's pixels, so it cannot tell
/// whether the cursor-only arm paints a pane's base fill itself or merely
/// leaves the previous frame's fill in place. The clear in between removes
/// that ambiguity: whatever is in the capture was drawn by the cursor-only
/// frame, and nothing else. That is the production situation (a cursor-only
/// present is cleared to the theme colour, then repainted from retained
/// state), so a base fill missing from this arm would show as an unfilled
/// pane.
///
/// # Errors
///
/// As [`capture`].
pub fn capture_cursor_only_over_cleared_framebuffer(
    frame: &SyntheticFrame,
) -> Result<PixelFrame, PixelHarnessError> {
    let (mut driver, off, width, height) = setup_capture(frame)?;
    let gl = Gl::real(off.gl());

    driver.draw_frame(&gl, frame);
    unsafe {
        off.gl().clear_color(0.0, 0.0, 0.0, 0.0);
        off.gl().clear(glow::COLOR_BUFFER_BIT);
    }
    driver.draw_cursor_only(&gl, frame);

    Ok(read_back(off.gl(), width, height))
}

/// Draw `first` into a fresh offscreen context (unscissored), capture it,
/// then draw `second` on top with `SCISSOR_TEST` restricted to `scissor`.
///
/// The second draw lands on the SAME framebuffer -- no clear in between,
/// matching the production paint callback, where the clear is the
/// windowing layer's job and never this renderer's.
///
/// `scissor` is `(x, y, width, height)` in physical framebuffer pixels,
/// bottom-left origin, the same convention as `glScissor` and
/// [`freminal_windowing::DamageRect`].
///
/// Proving a scissored draw is contained means comparing the returned
/// `(before, after)` outside `scissor` -- any pixel that differs there is a
/// pixel the scissored second draw was not supposed to be able to touch.
///
/// # Errors
///
/// As [`capture`].
pub fn capture_scissored_overdraw(
    first: &SyntheticFrame,
    second: &SyntheticFrame,
    scissor: (i32, i32, i32, i32),
) -> Result<(PixelFrame, PixelFrame), PixelHarnessError> {
    let (mut driver, off, width, height) = setup_capture(first)?;
    let gl = Gl::real(off.gl());

    set_blend_for(&off, first);
    driver.draw_frame(&gl, first);
    let before = read_back(off.gl(), width, height);

    let (x, y, w, h) = scissor;
    unsafe {
        off.gl().enable(glow::SCISSOR_TEST);
        off.gl().scissor(x, y, w, h);
    }
    set_blend_for(&off, second);
    driver.draw_frame(&gl, second);
    unsafe {
        off.gl().disable(glow::SCISSOR_TEST);
    }

    let after = read_back(off.gl(), width, height);
    Ok((before, after))
}

/// The fill the window's panel paints under a pane: the theme background at the
/// window's opacity.
///
/// The offscreen context has no panel, so a test that depends on what a pane
/// is composited over supplies one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelFill {
    /// The panel's colour.
    pub rgb: (u8, u8, u8),
    /// The panel's opacity as a percentage (`100` is opaque).
    pub opacity_percent: u8,
}

/// Render `frame` over `panel`, in the blend state a pane is drawn in.
///
/// The framebuffer is first cleared to the panel's premultiplied colour (what
/// a panel fill drawn onto a transparent window clear produces), then blending
/// is set to egui's premultiplied-alpha state, with the separate alpha
/// function it uses, and the frame is drawn. A pass that draws with blending
/// off therefore replaces the panel, and one that draws blended composites
/// over it, exactly as in a window.
///
/// # Errors
///
/// As [`capture`].
pub fn capture_over_panel_fill(
    frame: &SyntheticFrame,
    panel: PanelFill,
) -> Result<PixelFrame, PixelHarnessError> {
    let (mut driver, off, width, height) = setup_capture(frame)?;
    let gl = Gl::real(off.gl());

    let alpha = f32::from(panel.opacity_percent) / 100.0;
    let channel = |c: u8| f32::from(c) / 255.0 * alpha;
    let (r, g, b) = panel.rgb;
    // SAFETY: plain state calls on the context `off` owns.
    unsafe {
        off.gl()
            .clear_color(channel(r), channel(g), channel(b), alpha);
        off.gl().clear(glow::COLOR_BUFFER_BIT);
        off.gl().enable(glow::BLEND);
        off.gl().blend_func_separate(
            glow::ONE,
            glow::ONE_MINUS_SRC_ALPHA,
            glow::ONE_MINUS_DST_ALPHA,
            glow::ONE,
        );
    }
    driver.draw_frame(&gl, frame);

    Ok(read_back(off.gl(), width, height))
}

/// Render the old base-fill behaviour on the GPU: over `panel`, draw one
/// full-viewport quad of `fill_rgb` at `fill_opacity_percent` with blending ON,
/// in the blend state a pane is drawn in.
///
/// The quad's fragment output matches the decoration shader the base fill is
/// drawn with (`vec4(rgb * a, a)`). `frame` only sizes the viewport. Before
/// the base fill was drawn with blending off, this is the pixel it produced.
///
/// # Errors
///
/// As [`capture`].
pub fn capture_blended_fill_over_panel(
    frame: &SyntheticFrame,
    panel: PanelFill,
    fill_rgb: (u8, u8, u8),
    fill_opacity_percent: u8,
) -> Result<PixelFrame, PixelHarnessError> {
    const VERT: &str = "#version 330 core\n\
        void main() {\n\
            vec2 p = vec2(float((gl_VertexID << 1) & 2), float(gl_VertexID & 2));\n\
            gl_Position = vec4(p * 2.0 - 1.0, 0.0, 1.0);\n\
        }\n";
    const FRAG: &str = "#version 330 core\n\
        uniform vec4 u_color;\n\
        out vec4 frag_color;\n\
        void main() { frag_color = vec4(u_color.rgb * u_color.a, u_color.a); }\n";

    let (_driver, off, width, height) = setup_capture(frame)?;
    let gl = off.gl();
    let channel = |c: u8| f32::from(c) / 255.0;
    let panel_alpha = f32::from(panel.opacity_percent) / 100.0;
    let fill_alpha = f32::from(fill_opacity_percent) / 100.0;
    let (pr, pg, pb) = panel.rgb;
    let (fr, fg, fb) = fill_rgb;

    // SAFETY: plain GL calls on the context `off` owns; every object created
    // here is deleted before returning.
    unsafe {
        gl.clear_color(
            channel(pr) * panel_alpha,
            channel(pg) * panel_alpha,
            channel(pb) * panel_alpha,
            panel_alpha,
        );
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.enable(glow::BLEND);
        gl.blend_func_separate(
            glow::ONE,
            glow::ONE_MINUS_SRC_ALPHA,
            glow::ONE_MINUS_DST_ALPHA,
            glow::ONE,
        );

        let program = gl.create_program().ok();
        let vao = gl.create_vertex_array().ok();
        let shaders: Vec<glow::Shader> =
            [(glow::VERTEX_SHADER, VERT), (glow::FRAGMENT_SHADER, FRAG)]
                .into_iter()
                .filter_map(|(kind, source)| {
                    let shader = gl.create_shader(kind).ok()?;
                    gl.shader_source(shader, source);
                    gl.compile_shader(shader);
                    Some(shader)
                })
                .collect();
        if let (Some(program), Some(vao)) = (program, vao) {
            for &shader in &shaders {
                gl.attach_shader(program, shader);
            }
            gl.link_program(program);
            gl.use_program(Some(program));
            let color = gl.get_uniform_location(program, "u_color");
            gl.uniform_4_f32(
                color.as_ref(),
                channel(fr),
                channel(fg),
                channel(fb),
                fill_alpha,
            );
            gl.bind_vertex_array(Some(vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.delete_vertex_array(vao);
            gl.delete_program(program);
        }
        for shader in shaders {
            gl.delete_shader(shader);
        }
    }

    Ok(read_back(gl, width, height))
}

/// How one step of [`capture_damage_scissored_sequence`] repaints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepRepaint {
    /// A full rebuild: the whole frame is drawn, clipped to each damage rect.
    FullRebuild,
    /// The cursor-only fast path: the retained content is redrawn with the
    /// step's cursor, clipped to each damage rect.
    CursorOnly,
}

/// One step of [`capture_damage_scissored_sequence`]: the frame to draw, how
/// to draw it, and the damage rects the present is restricted to.
#[derive(Debug, Clone)]
pub struct DamageScissoredStep {
    /// The state this step draws.
    pub frame: SyntheticFrame,
    /// Which draw arm repaints it.
    pub repaint: StepRepaint,
    /// The damage rects, each `(x, y, width, height)` in physical framebuffer
    /// pixels, bottom-left origin ([`capture_scissored_overdraw`]'s
    /// convention).
    pub scissors: Vec<(i32, i32, i32, i32)>,
}

/// Draw `initial` in full onto a fresh framebuffer, then apply `steps` in
/// order to that same framebuffer, and capture the result.
///
/// Each step is presented the way a damaged frame is in production: the
/// damage region is cleared to transparent black (the state a fresh
/// framebuffer starts in, standing in for the windowing layer's scissored
/// clear, which this renderer never issues itself) and the frame is drawn
/// clipped to it. Pixels outside every rect keep whatever earlier steps left
/// there. A pixel that should have been repainted but was not therefore
/// survives to the capture, which is what lets a test see stale pixels.
///
/// Every rect is cleared and drawn **separately**, with its own scissor,
/// rather than as one bounding box as production presents them. That is
/// strictly harder to pass: if every rect alone repaints what it must, their
/// bounding box does too, whereas a bounding box can hide a rect that was
/// itself too small.
///
/// # Errors
///
/// As [`capture`].
pub fn capture_damage_scissored_sequence(
    initial: &SyntheticFrame,
    steps: &[DamageScissoredStep],
) -> Result<PixelFrame, PixelHarnessError> {
    let (mut driver, off, width, height) = setup_capture(initial)?;
    let gl = Gl::real(off.gl());

    driver.draw_frame(&gl, initial);

    for step in steps {
        set_blend_for(&off, &step.frame);
        unsafe {
            off.gl().enable(glow::SCISSOR_TEST);
            off.gl().clear_color(0.0, 0.0, 0.0, 0.0);
        }
        for &(x, y, w, h) in &step.scissors {
            unsafe {
                off.gl().scissor(x, y, w, h);
                off.gl().clear(glow::COLOR_BUFFER_BIT);
            }
            match step.repaint {
                StepRepaint::FullRebuild => driver.draw_frame(&gl, &step.frame),
                StepRepaint::CursorOnly => driver.draw_cursor_only(&gl, &step.frame),
            }
        }
        unsafe {
            off.gl().disable(glow::SCISSOR_TEST);
        }
    }

    Ok(read_back(off.gl(), width, height))
}

/// What [`capture_atlas_swap_damage_step`] saw and presented.
#[cfg(test)]
pub(crate) struct AtlasSwapCapture {
    /// The framebuffer after the initial frame and the damaged step.
    pub presented: PixelFrame,
    /// The screen rows the initial frame left without a glyph.
    pub left_out_before: Vec<usize>,
    /// The screen rows the step's frame left without a glyph.
    pub left_out_after: Vec<usize>,
}

/// Draw `initial` in full with `initial_atlas`, then replace the atlas with
/// `step_atlas` and present `step` on the same framebuffer through the
/// scissors `scissors_for` chooses.
///
/// `scissors_for` is given the rows the initial frame left out and the rows
/// the step's frame leaves out, which are known only by building the step's
/// frame. That build is run first as a probe under an empty scissor, which
/// draws nothing, so the damage can depend on it as production's does. Each
/// scissor is then cleared and drawn separately, as
/// [`capture_damage_scissored_sequence`] does.
///
/// # Errors
///
/// As [`capture`].
#[cfg(test)]
pub(crate) fn capture_atlas_swap_damage_step(
    (initial, initial_atlas): (&SyntheticFrame, GlyphAtlas),
    (step, step_atlas): (&SyntheticFrame, GlyphAtlas),
    scissors_for: impl FnOnce(&[usize], &[usize]) -> Vec<(i32, i32, i32, i32)>,
) -> Result<AtlasSwapCapture, PixelHarnessError> {
    let (mut driver, off, width, height) = setup_capture(initial)?;
    let gl = Gl::real(off.gl());

    driver.set_atlas(initial_atlas);
    driver.draw_frame(&gl, initial);
    let left_out_before = driver.left_out_rows().to_vec();

    driver.set_atlas(step_atlas);
    set_blend_for(&off, step);
    // SAFETY: plain state calls on the context `off` owns, which is current
    // on this thread for the whole capture.
    unsafe {
        off.gl().enable(glow::SCISSOR_TEST);
        off.gl().scissor(0, 0, 0, 0);
    }
    driver.draw_frame(&gl, step);
    let left_out_after = driver.left_out_rows().to_vec();

    // SAFETY: plain state calls on the context `off` owns, which is current
    // on this thread for the whole capture.
    unsafe {
        off.gl().clear_color(0.0, 0.0, 0.0, 0.0);
    }
    for (x, y, w, h) in scissors_for(&left_out_before, &left_out_after) {
        // SAFETY: plain state calls on the context `off` owns, which is current
        // on this thread for the whole capture.
        unsafe {
            off.gl().scissor(x, y, w, h);
            off.gl().clear(glow::COLOR_BUFFER_BIT);
        }
        driver.draw_frame(&gl, step);
    }
    // SAFETY: plain state calls on the context `off` owns, which is current
    // on this thread for the whole capture.
    unsafe {
        off.gl().disable(glow::SCISSOR_TEST);
    }

    Ok(AtlasSwapCapture {
        presented: read_back(off.gl(), width, height),
        left_out_before,
        left_out_after,
    })
}

/// Draw `frame` once with `SCISSOR_TEST` enabled and set to exactly the
/// full viewport, then capture the result.
///
/// Used only to prove the [`freminal_windowing::PresentRegion::Full`]
/// no-op property: a scissor box covering the entire viewport
/// clips nothing, so this must be pixel-identical to [`capture`], which
/// never touches `SCISSOR_TEST` at all -- the exact case the full-draw
/// paint arm takes today, in the
/// single-pane case.
///
/// # Errors
///
/// As [`capture`].
pub fn capture_with_full_viewport_scissor(
    frame: &SyntheticFrame,
) -> Result<PixelFrame, PixelHarnessError> {
    let (mut driver, off, width, height) = setup_capture(frame)?;
    let gl = Gl::real(off.gl());
    let vp_w = width.value_as::<i32>().unwrap_or(0);
    let vp_h = height.value_as::<i32>().unwrap_or(0);

    unsafe {
        off.gl().enable(glow::SCISSOR_TEST);
        off.gl().scissor(0, 0, vp_w, vp_h);
    }
    driver.draw_frame(&gl, frame);
    unsafe {
        off.gl().disable(glow::SCISSOR_TEST);
    }

    Ok(read_back(off.gl(), width, height))
}

/// Draw `left` and `right` as two panes side by side into ONE framebuffer
/// and capture the whole thing.
///
/// This mirrors how the application draws a split tab:
/// every pane renders into the shared window framebuffer through its own
/// GL viewport, set by the caller before the pane's draw (in production
/// the egui paint callback; here this function). The renderer itself
/// never sets a viewport -- it only passes the pane's pixel size to its
/// shaders as `u_viewport_size` -- so offsetting the GL viewport is all it
/// takes to place a second pane, and the same [`HeadlessRenderer`] (shared
/// atlas, shared buffers) draws both, as one `TerminalRenderer` does for a
/// window's panes.
///
/// Both frames must have identical pixel dimensions. The result is
/// `2 * pane_width` wide: `left` occupies `x in [0, pane_width)` and
/// `right` occupies `x in [pane_width, 2 * pane_width)`.
///
/// # Errors
///
/// As [`capture`], plus [`PixelHarnessError::InvalidSize`] when the two
/// frames differ in size.
pub fn capture_side_by_side(
    left: &SyntheticFrame,
    right: &SyntheticFrame,
) -> Result<PixelFrame, PixelHarnessError> {
    let mut driver = HeadlessRenderer::for_harness()?;
    let (pane_w, pane_h) = driver.viewport_px(left);
    if driver.viewport_px(right) != (pane_w, pane_h) {
        let (rw, rh) = driver.viewport_px(right);
        return Err(PixelHarnessError::InvalidSize(rw, rh));
    }
    let (total_w, fb_height) = match (u32::try_from(pane_w), u32::try_from(pane_h)) {
        (Ok(w), Ok(h)) if w > 0 && h > 0 => (w.saturating_mul(2), h),
        _ => return Err(PixelHarnessError::InvalidSize(pane_w, pane_h)),
    };

    let off = OffscreenGl::new(total_w, fb_height)?;
    let gl = Gl::real(off.gl());
    driver.init(&gl)?;

    unsafe {
        off.gl().viewport(0, 0, pane_w, pane_h);
    }
    set_blend_for(&off, left);
    driver.draw_frame(&gl, left);
    unsafe {
        off.gl().viewport(pane_w, 0, pane_w, pane_h);
    }
    set_blend_for(&off, right);
    driver.draw_frame(&gl, right);

    Ok(read_back(off.gl(), total_w, fb_height))
}

/// The GL renderer string of a freshly-created offscreen context.
///
/// Reported alongside any pixel result: a golden image is only meaningful
/// relative to the rasteriser that produced it, and llvmpipe's output can
/// shift between Mesa releases.
///
/// # Errors
///
/// [`PixelHarnessError::NoContext`] when no GL context is available.
pub fn renderer_string() -> Result<String, PixelHarnessError> {
    Ok(OffscreenGl::new(1, 1)?.renderer())
}

/// Read the current framebuffer back as RGBA8, flipping to a top-left
/// origin.
fn read_back(gl: &glow::Context, width: u32, height: u32) -> PixelFrame {
    let w = width.value_as::<usize>().unwrap_or(0);
    let h = height.value_as::<usize>().unwrap_or(0);
    let row_bytes = w.saturating_mul(4);
    let mut bottom_up = vec![0u8; row_bytes.saturating_mul(h)];

    unsafe {
        // `finish` rather than `flush`: readback must observe a completed
        // frame, and llvmpipe is asynchronous enough that flush alone can
        // return a partially-rendered buffer.
        gl.finish();
        gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
        gl.read_pixels(
            0,
            0,
            width.value_as::<i32>().unwrap_or(0),
            height.value_as::<i32>().unwrap_or(0),
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut bottom_up)),
        );
    }

    let mut rgba = Vec::with_capacity(bottom_up.len());
    for row in bottom_up.chunks_exact(row_bytes).rev() {
        rgba.extend_from_slice(row);
    }

    PixelFrame {
        width,
        height,
        rgba,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::headless::{CursorPresence, SyntheticFrame, ToastPresence};
    use super::super::pixel_golden::{
        GoldenComparison, compare, recorded_renderer, update_requested, write_golden,
    };
    use super::super::pixel_harness::{PixelFrame, PixelHarnessError, capture, renderer_string};

    /// Capture `frame`, returning `None` **only** when no GL context exists
    /// and we are not running in CI.
    ///
    /// Two distinctions matter here, and an earlier version of this helper
    /// collapsed both:
    ///
    /// 1. **Only [`PixelHarnessError::NoContext`] is skippable.** A `Driver`
    ///    error (font loading, shader compilation, GL init) or an
    ///    `InvalidSize` is a genuine failure, and treating it as "skip"
    ///    meant a broken renderer would report success. Those now panic.
    /// 2. **Where a context is *promised*, a missing one is a hard
    ///    failure.** The `gl-pixel` job guarantees Mesa and Xvfb, so a missing
    ///    context there is a broken runner and must fail loudly rather than
    ///    produce a false green.
    ///
    /// The second condition keys on `FREMINAL_REQUIRE_GL`, which only the
    /// `gl-pixel` workflow sets — **not** on `CI`. An earlier revision used
    /// `CI`, which broke the ordinary `Test ubuntu-latest` job: GitHub sets
    /// `CI=true` on every job, and `cargo xtask test` passes
    /// `--all-features`, so these tests run there too — on a runner that
    /// has neither Mesa nor Xvfb and was never meant to. "In CI" and "in
    /// the job that provides a GL stack" are different predicates, and
    /// conflating them turned a correct skip into six spurious failures.
    ///
    /// Everywhere else a missing context still skips, because a developer
    /// on macOS or outside the Linux dev shell cannot have one, and a suite
    /// that always fails for them is a suite they learn to ignore.
    pub fn capture_or_skip(frame: &SyntheticFrame, what: &str) -> Option<PixelFrame> {
        match capture(frame) {
            Ok(f) => Some(f),
            Err(PixelHarnessError::NoContext(e)) => {
                assert!(
                    !gl_context_required(),
                    "{what}: no offscreen GL context ({e}) despite \
                     FREMINAL_REQUIRE_GL being set -- that variable means \
                     this environment promised Mesa and Xvfb, so this is a \
                     broken runner, not a reason to skip"
                );
                eprintln!(
                    "SKIP {what}: no GL context ({e})\n  (run under `xvfb-run -a \
                     cargo test -p freminal --features gl-pixel`)"
                );
                None
            }
            Err(other) => panic!("{what}: pixel harness failed: {other}"),
        }
    }

    /// [`capture_or_skip`] for a frame drawn over a panel fill.
    pub fn capture_over_panel_or_skip(
        frame: &SyntheticFrame,
        panel: super::PanelFill,
        what: &str,
    ) -> Option<PixelFrame> {
        match super::capture_over_panel_fill(frame, panel) {
            Ok(f) => Some(f),
            Err(PixelHarnessError::NoContext(e)) => {
                assert!(
                    !gl_context_required(),
                    "{what}: no offscreen GL context ({e}) despite FREMINAL_REQUIRE_GL being set"
                );
                eprintln!("SKIP {what}: no GL context ({e})");
                None
            }
            Err(other) => panic!("{what}: pixel harness failed: {other}"),
        }
    }

    /// Whether this environment has promised a working offscreen GL stack.
    ///
    /// Set only by `.github/workflows/gl-pixel.yml`. Deliberately not `CI`:
    /// every GitHub Actions job sets that, including ones with no GL stack
    /// that still run these tests via `cargo xtask test --all-features`.
    pub(super) fn gl_context_required() -> bool {
        std::env::var("FREMINAL_REQUIRE_GL").is_ok_and(|v| v != "0" && !v.is_empty())
    }

    /// `pixel` must reject out-of-range coordinates rather than silently
    /// returning a pixel from elsewhere in the image.
    ///
    /// Needs no GL context — it constructs a `PixelFrame` directly, so it
    /// runs everywhere. Regression test for the bug where `x` was not
    /// checked against `width`, so `pixel(width, 0)` returned `(0, 1)`.
    #[test]
    fn pixel_rejects_out_of_range_coordinates() {
        // 2x2, each pixel tagged with a distinct red channel.
        let frame = PixelFrame {
            width: 2,
            height: 2,
            rgba: vec![
                10, 0, 0, 255, // (0,0)
                20, 0, 0, 255, // (1,0)
                30, 0, 0, 255, // (0,1)
                40, 0, 0, 255, // (1,1)
            ],
        };

        assert_eq!(frame.pixel(0, 0), Some([10, 0, 0, 255]));
        assert_eq!(frame.pixel(1, 0), Some([20, 0, 0, 255]));
        assert_eq!(frame.pixel(0, 1), Some([30, 0, 0, 255]));
        assert_eq!(frame.pixel(1, 1), Some([40, 0, 0, 255]));

        // The bug: `x == width` used to wrap onto the next row and return
        // (0, 1) -- a plausible-looking but wrong pixel.
        assert_eq!(frame.pixel(2, 0), None, "x == width must be rejected");
        assert_eq!(frame.pixel(99, 0), None);
        assert_eq!(frame.pixel(0, 2), None, "y == height must be rejected");
        assert_eq!(frame.pixel(2, 2), None);
    }

    /// The stability check required **before** golden comparison is
    /// trusted at all: the same frame captured twice, on the same machine,
    /// must be bit-identical.
    ///
    /// This is what justifies the exact tolerance in `pixel_golden`'s policy.
    /// If it ever fails, the tolerance is not what should change — the
    /// nondeterminism is the bug, per `flaky-tests-are-bugs`.
    #[test]
    fn repeated_capture_is_bit_identical() {
        let frame = SyntheticFrame::new(40, 10);
        let Some(first) = capture_or_skip(&frame, "stability") else {
            return;
        };
        let second = capture(&frame).expect("second capture after a successful first");

        assert_eq!(
            first.differing_pixels(&second, 0),
            Some(0),
            "two captures of the same frame must be bit-identical; if this \
             fails the rasteriser is nondeterministic and the tolerance is \
             NOT the thing to change"
        );
    }

    /// A rendered frame must actually contain rendered text.
    ///
    /// Guards the failure mode where the harness "passes" because it is
    /// capturing an empty framebuffer — which would make every golden
    /// comparison vacuously stable and the whole of Phase 2 worthless.
    #[test]
    fn a_captured_frame_contains_rendered_content() {
        let frame = SyntheticFrame::new(40, 10);
        let Some(captured) = capture_or_skip(&frame, "content") else {
            return;
        };

        let lit = captured
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] | p[1] | p[2] != 0)
            .count();

        assert!(
            lit > 1000,
            "expected a substantial number of non-black pixels from a 40x10 \
             grid of text, got {lit}"
        );
    }

    /// Changing what is drawn must change the pixels — the property that
    /// makes golden comparison meaningful.
    #[test]
    fn visual_changes_are_visible_in_the_capture() {
        let base = SyntheticFrame::new(40, 10);
        let Some(shown) = capture_or_skip(&base, "cursor") else {
            return;
        };
        let hidden = capture(&base.with_cursor(CursorPresence::Hidden)).expect("hidden capture");
        let toasted = capture(&base.with_toast(ToastPresence::Present)).expect("toast capture");

        let cursor_delta = shown.differing_pixels(&hidden, 0).expect("same size");
        assert!(
            cursor_delta > 0,
            "hiding the cursor must change pixels, got no difference"
        );

        let toast_delta = shown.differing_pixels(&toasted, 0).expect("same size");
        assert!(
            toast_delta > cursor_delta,
            "a toast overlay must change more pixels than a cursor \
             ({toast_delta} vs {cursor_delta})"
        );
    }

    /// The golden mechanism itself, proved on one trivial scene.
    #[test]
    fn golden_round_trips_for_a_reference_frame() {
        let name = "reference_40x10";
        let frame = SyntheticFrame::new(40, 10);
        let Some(captured) = capture_or_skip(&frame, "golden") else {
            return;
        };
        check_or_update_golden(name, &captured);
    }

    /// Compare `captured` against the golden `name` (or regenerate it when
    /// `UPDATE_GOLDEN=1`), declining to compare across rasterisers.
    ///
    /// Shared by every golden test so the renderer-sidecar policy below
    /// lives in one place.
    pub(super) fn check_or_update_golden(name: &str, captured: &PixelFrame) {
        let renderer = renderer_string().expect("renderer string after a successful capture");

        if update_requested() {
            write_golden(name, captured, &renderer).expect("golden written");
            eprintln!("wrote golden {name} for renderer {renderer}");
            return;
        }

        // A pixel golden is only meaningful relative to the rasteriser that
        // produced it -- this module's own header says so. Previously the
        // `default` dev shell exported `LIBGL_ALWAYS_SOFTWARE=1`, so every
        // local run was llvmpipe and matched the recorded golden by
        // accident. That export was later confined to the `gl-pixel` shell,
        // which left this test comparing an llvmpipe golden against whatever
        // GPU the developer has -- 9648/80000 pixels differ on a Radeon
        // 7900 XTX. Since the pre-commit hook runs `cargo test
        // --all-features`, that failure blocked EVERY commit on any machine
        // with a real GPU.
        //
        // So: decline to compare two images that were never comparable.
        // This is NOT a widened tolerance -- the comparison below is still
        // exact, at zero differing pixels. It is a guard on whether the
        // comparison means anything at all.
        //
        // The `gl_context_required()` split is load-bearing in the same way
        // it is in `capture_or_skip`. In the dedicated `gl-pixel` CI job
        // that variable is set and the renderer is pinned to llvmpipe by
        // `glPixelEnv`, so a mismatch THERE cannot be a developer's GPU --
        // it means the golden was regenerated under the wrong rasteriser,
        // which would otherwise silently skip this test in CI forever.
        // That must fail loudly, not skip.
        if let Some(recorded) = recorded_renderer(name)
            && recorded != renderer
        {
            assert!(
                !gl_context_required(),
                "golden {name} was captured under `{recorded}` but this \
                 environment renders with `{renderer}`, despite \
                 FREMINAL_REQUIRE_GL being set -- that variable means this \
                 is the pinned-llvmpipe gl-pixel job, so the golden was \
                 regenerated under the wrong rasteriser. Regenerate it \
                 under `.#gl-pixel`, not from the `default` shell."
            );
            eprintln!(
                "SKIP golden {name}: captured under `{recorded}`, this run \
                 renders with `{renderer}`.\n  A pixel golden is only \
                 meaningful against its own rasteriser. Compare it with:\n    \
                 nix develop .#gl-pixel --command xvfb-run -a cargo test -p \
                 freminal --features gl-pixel {name}"
            );
            return;
        }

        match compare(name, captured).expect("comparison ran") {
            GoldenComparison::Match => {}
            GoldenComparison::Missing { path } => {
                panic!(
                    "golden not found: {}\n  Create it with:\n    \
                     UPDATE_GOLDEN=1 xvfb-run -a cargo test -p freminal \
                     --features gl-pixel {name}",
                    path.display()
                );
            }
            GoldenComparison::Mismatch {
                path,
                differing,
                total,
            } => {
                let recorded = recorded_renderer(name).unwrap_or_else(|| "unknown".to_owned());
                panic!(
                    "{differing}/{total} pixels differ from {}\n  \
                     golden captured under: {recorded}\n  \
                     this run: {renderer}\n  \
                     If the renderers differ, this is a Mesa change, NOT a \
                     regression -- regenerate the golden and let the sidecar \
                     record the new version. Do NOT widen the tolerance.\n  \
                     Regenerate with:\n    UPDATE_GOLDEN=1 xvfb-run -a cargo \
                     test -p freminal --features gl-pixel {name}",
                    path.display()
                );
            }
            GoldenComparison::SizeMismatch { golden, actual } => {
                panic!(
                    "golden is {}x{} but the capture is {}x{} -- font metrics \
                     or grid size changed; regenerate deliberately",
                    golden.0, golden.1, actual.0, actual.1
                );
            }
        }
    }
}

#[cfg(test)]
mod wasted_work_tests {
    use super::super::headless::SyntheticFrame;
    use super::{capture, capture_after_cursor_only_frames};
    // Reuse the tests module's variant-aware guard rather than duplicating
    // it: an "any error is a skip" guard is exactly the bug this file was
    // reviewed for.

    /// The pixel-level proof that a repaint of unchanged state is **wasted
    /// work** — the finding Phase 1 could price but could not demonstrate.
    ///
    /// Phase 1 established that a frame in which nothing changed still costs
    /// a full clear and a full present (`frame_damage.rs`'s `Unchanged` ->
    /// `Full` fallback: no damage rect is pushed, so `rects.is_empty()`
    /// returns `Full`). What it could not show is that the *output* of that
    /// repaint is identical — only that the calls were made.
    ///
    /// This closes that. Rendering the same unchanged state twice produces
    /// byte-identical pixels. So the ~52 GL calls and ~200 KB of uploads a
    /// no-change frame pays produce, provably, not one different pixel.
    ///
    /// That is the empirical case for a third `FrameDamage` state meaning
    /// "nothing changed, present nothing". Without a
    /// pixel harness this could only be argued from the code; with one it
    /// is measured.
    #[test]
    fn repainting_unchanged_state_produces_identical_pixels() {
        let frame = SyntheticFrame::new(40, 10);
        let Some(first) = super::tests::capture_or_skip(&frame, "unchanged-repaint") else {
            return;
        };
        let second = capture(&frame).expect("second capture");

        assert_eq!(
            first.differing_pixels(&second, 0),
            Some(0),
            "a full repaint of unchanged state must produce identical \
             pixels; if it does not, the renderer is nondeterministic and \
             that is a far larger bug than the wasted work"
        );
    }

    /// The default background is never drawn, and the harness can see it.
    ///
    /// The renderer deliberately skips cells with
    /// `DefaultBackground`, leaving those pixels untouched so the window's
    /// background (and any transparency) shows through. That has been an
    /// architectural claim with no direct verification.
    ///
    /// Measured on a 40x10 grid of dense text: **56,157 of 80,000 pixels
    /// (70%) are left fully transparent**, and only 1,762 are fully opaque.
    /// The skip is real and is doing most of the work of the frame.
    ///
    /// Worth pinning because any change to damage tracking or partial presents
    /// has to preserve this. A "cheaper" path
    /// that started clearing to an opaque colour would silently break
    /// background transparency, and no call-count test would notice.
    #[test]
    fn default_background_cells_are_left_untouched() {
        let frame = SyntheticFrame::new(40, 10);
        let Some(captured) = super::tests::capture_or_skip(&frame, "default-background") else {
            return;
        };

        let pixels = captured.rgba.as_chunks::<4>().0;
        let total = pixels.len();
        let transparent = pixels.iter().filter(|p| p[3] == 0).count();

        assert!(
            transparent * 2 > total,
            "most of a text frame should be untouched default background, \
             got {transparent} transparent of {total}"
        );
    }

    /// Correctness guard: reusing a decoration-buffer
    /// allocation instead of orphaning it must not change a single pixel.
    ///
    /// `upload_deco_verts` skips the orphan when the payload is
    /// small and the slot is already big enough. The failure mode of getting
    /// that wrong is **silent visual corruption** — the class of bug
    /// that no call-count test can see, which is exactly why it needs a pixel
    /// harness.
    ///
    /// The comparison is a cursor-only frame reached by reuse against the
    /// same state reached without it. `capture` draws one frame into a fresh
    /// renderer, so every upload in it orphans; `capture_after_cursor_only_frames`
    /// drives further cursor-only frames, and from the second onward the
    /// decoration upload takes the gated no-orphan path. Identical pixels at
    /// a channel bound of zero is the only acceptable result.
    #[test]
    fn reusing_a_decoration_allocation_changes_no_pixels() {
        let frame = SyntheticFrame::new(40, 10);
        let Some(orphaned) = super::tests::capture_or_skip(&frame, "deco-orphan-baseline") else {
            return;
        };
        let reused =
            capture_after_cursor_only_frames(&frame, 3).expect("reused-allocation capture");

        assert_eq!(
            orphaned.differing_pixels(&reused, 0),
            Some(0),
            "skipping the decoration buffer's orphan must be invisible; any \
             difference here is the silent-corruption class this pixel \
             test exists to rule out"
        );
    }
}

/// Tests for the full-draw paint arm, which scissors to the
/// windowing-published `PresentRegion`, exactly as the cursor-only arm
/// already did. See `widget.rs`'s `draw_scissored_to_present_region` for
/// the production change.
///
/// Note on what this module deliberately does NOT attempt: a
/// best-effort test -- reproducing a pane's semi-transparent quads
/// blending against stale (rather than cleared) pixels at
/// `background_opacity < 1.0` -- is not expressible here. This renderer
/// (`gpu.rs`'s `draw_with_verts` / `draw_with_cursor_only_update`) issues
/// no `glClear` call at all, in this file or in `headless.rs`; the clear
/// that the defect skips happens in the windowing layer, entirely outside
/// what `HeadlessRenderer` drives. There is consequently no "clear
/// happened" vs "clear was skipped" distinction this harness can even
/// pose, let alone assert on. Confirming that would require instrumenting
/// `freminal-windowing`, which is out of scope here. (The opacity knob the
/// reproduction needs does exist: `SyntheticFrame::with_opacity_percent`
/// sets the pane's `background_opacity`, and the translucent-fill tests
/// use it. The missing half is the clear.)
#[cfg(test)]
mod present_region_scissor_tests {
    use super::super::headless::{CursorPresence, SyntheticFrame};
    use super::{capture, capture_scissored_overdraw, capture_with_full_viewport_scissor};

    /// The core property: a scissored draw writes no
    /// pixels outside the scissor rect, even when the geometry it is asked
    /// to draw would otherwise have changed pixels there.
    ///
    /// The synthetic cursor is always drawn at cell (0, 0) (`headless.rs`'s
    /// `synthetic_cursor`: `col: 0.0, row: 0.0`), so hiding it changes pixels only
    /// within that top-left cell's column -- `first`'s cursor-shown draw
    /// and `second`'s cursor-hidden draw are pixel-identical everywhere
    /// else. That is confirmed here directly (the "control" check) rather
    /// than assumed, so a stale assumption about cursor placement fails
    /// loudly instead of silently making the main assertion vacuous.
    ///
    /// The scissored second draw is then restricted to every column
    /// *except* the leftmost one -- deliberately excluding the one region
    /// that would otherwise change. If the scissor mechanism confines the
    /// draw as it must, the leftmost column is left exactly as the first
    /// (cursor-shown) draw left it, even though the second draw's own data
    /// says the cursor should be gone there.
    #[test]
    fn scissored_full_draw_writes_no_pixels_outside_the_scissor_rect() {
        let cols = 20;
        let rows = 6;
        let shown = SyntheticFrame::new(cols, rows);
        let hidden = shown.with_cursor(CursorPresence::Hidden);

        let Some(shown_alone) = super::tests::capture_or_skip(&shown, "scissor-mechanism-control")
        else {
            return;
        };
        let hidden_alone = capture(&hidden).expect("unscissored control capture");

        let cols_u32 = u32::try_from(cols).expect("cols fits u32");
        let cell_w = shown_alone.width / cols_u32;
        assert!(cell_w > 0, "cell width must be positive, got {cell_w}");

        // Control: the cursor-visibility difference must be real, and must
        // land within the leftmost `cell_w` columns. Without this, the
        // "outside the scissor" region below could trivially match
        // regardless of whether the scissor mechanism works at all.
        let mut control_differs = false;
        'control: for y in 0..shown_alone.height {
            for x in 0..cell_w {
                if shown_alone.pixel(x, y) != hidden_alone.pixel(x, y) {
                    control_differs = true;
                    break 'control;
                }
            }
        }
        assert!(
            control_differs,
            "expected the cursor-visibility difference to land in the \
             leftmost column (cell (0, 0)); either the driver changed or \
             this test's assumption about cursor placement is stale"
        );

        let vp_w = i32::try_from(shown_alone.width).expect("width fits i32");
        let vp_h = i32::try_from(shown_alone.height).expect("height fits i32");
        let cell_w_i = i32::try_from(cell_w).expect("cell_w fits i32");

        // Allowed (scissored) region: every column except the leftmost.
        let (before, after) =
            capture_scissored_overdraw(&shown, &hidden, (cell_w_i, 0, vp_w - cell_w_i, vp_h))
                .expect("scissored overdraw capture");

        for y in 0..before.height {
            for x in 0..cell_w {
                assert_eq!(
                    before.pixel(x, y),
                    after.pixel(x, y),
                    "pixel ({x}, {y}) is outside the scissor rect and must \
                     be left untouched by the second (scissored) draw, but \
                     it changed -- the scissor failed to confine the write"
                );
            }
        }
    }

    /// Pins the scissor **convention** the full-draw scissor helper relies on: a box
    /// covering the entire viewport, expressed in physical framebuffer
    /// pixels with a bottom-left origin, must clip nothing.
    ///
    /// Read what this does and does not establish, because the distinction
    /// matters. `PresentRegion::Full` makes
    /// `draw_scissored_to_present_region` touch no GL state at all — it does
    /// **not** set a full-viewport scissor — so that arm's no-op property is
    /// structural and has nothing observable for a pixel test to compare.
    /// This test is therefore *not* a direct test of that arm.
    ///
    /// What it does catch is a wrong convention in the other arm. If the
    /// helper's rect were interpreted in logical points, or with a top-left
    /// origin, or off by the viewport offset, then a box nominally covering
    /// the whole viewport would clip part of it and this would fail. That is
    /// the assumption `PresentRegion::Region` silently depends on, and it is
    /// otherwise only exercised by geometry that happens to look plausible.
    #[test]
    fn a_full_viewport_scissor_box_clips_nothing() {
        let frame = SyntheticFrame::new(40, 10);
        let Some(baseline) =
            super::tests::capture_or_skip(&frame, "full-viewport-scissor-convention")
        else {
            return;
        };
        let scissored =
            capture_with_full_viewport_scissor(&frame).expect("full-viewport-scissor capture");

        assert_eq!(
            baseline.differing_pixels(&scissored, 0),
            Some(0),
            "a scissor box covering the entire viewport must be \
             pixel-identical to no scissor at all -- if this fails, the \
             rect convention the PresentRegion scissor uses (physical \
             pixels, bottom-left origin) is wrong"
        );
    }
}

/// Pixel test for the `Region` damage correctness argument: a `Region` frame
/// and a `Full` frame of the same state must produce identical pixels. The
/// argument has to be verified, not assumed.
///
/// Read the module doc above `present_region_scissor_tests` before reading
/// this: this harness drives [`HeadlessRenderer`] directly and issues no
/// `glClear` anywhere. That is why
/// the test below is built the way it is, rather than actually invoking
/// two different `PaneFrameDamage` variants (there is nothing in this
/// renderer that reads that type at all -- it lives in `widget.rs` and
/// `frame_damage.rs`, entirely above this harness).
///
/// What IS expressible, and what the property actually reduces
/// to at this layer: [`capture_scissored_overdraw`] already models
/// "render once (the `Full` frame), then render again on the SAME,
/// never-cleared framebuffer restricted to a scissor rect (the `Region`
/// frame's bounded present)". A `Region` frame's whole safety argument is
/// that its content is byte-identical to what a `Full` rebuild of the same
/// state would produce -- `VertexRebuild::Bounded` runs the exact same
/// full-rebuild code as `VertexRebuild::ReevaluateFullRebuild`
/// (`frame_dirty.rs`'s doc on `VertexRebuild::Bounded`), so the vertices fed
/// to the second draw are identical to the first's. Passing the *same*
/// [`SyntheticFrame`] as both `first` and `second` reproduces exactly that:
/// "this frame's rebuild, presented in full" versus "this frame's
/// identical rebuild, presented through a bounded scissor" -- of the same
/// state, per the deliverable's own wording.
#[cfg(test)]
mod region_present_matches_full_present_tests {
    use super::super::headless::SyntheticFrame;
    use super::capture_scissored_overdraw;

    /// A `Region` present of unchanged state must be pixel-identical,
    /// everywhere in the framebuffer (not merely inside the scissor rect),
    /// to a `Full` present of that same state.
    ///
    /// Outside the scissor rect this is nearly definitional -- the second
    /// draw cannot touch those pixels at all, so they are left exactly as
    /// the first (`Full`) draw already rendered them, which is what
    /// `scissored_full_draw_writes_no_pixels_outside_the_scissor_rect`
    /// (`present_region_scissor_tests`) already pins for a *differing*
    /// second frame. The property this test adds is the part that is NOT
    /// definitional: *inside* the scissor rect, redrawing the identical
    /// content a second time (no clear in between, and this renderer
    /// enables no `GL_BLEND` anywhere -- verified by grep, not assumed)
    /// must not perturb a single channel. If it did -- e.g. some
    /// undiscovered blending or dithering path -- a `Region` frame would
    /// be observably different from a `Full` one even though nothing in
    /// the underlying state changed, which is exactly the silent
    /// corruption class the `Region` correctness argument exists to rule out.
    ///
    /// The rect is deliberately a genuine interior sub-region (not the
    /// full viewport, which `a_full_viewport_scissor_box_clips_nothing`
    /// already covers, and not edge-aligned, so an off-by-one in either
    /// bound would still land inside the checked area) -- a stand-in for
    /// one of `build_bounded_damage`'s row-range rects.
    #[test]
    fn a_region_present_of_unchanged_state_matches_a_full_present_everywhere() {
        let frame = SyntheticFrame::new(40, 10);
        let Some(baseline) =
            super::tests::capture_or_skip(&frame, "region-present-matches-full-present")
        else {
            return;
        };

        let vp_w = i32::try_from(baseline.width).expect("viewport width fits i32");
        let vp_h = i32::try_from(baseline.height).expect("viewport height fits i32");
        assert!(
            vp_w >= 4 && vp_h >= 4,
            "viewport too small ({vp_w}x{vp_h}) to carve a non-trivial \
             interior scissor rect out of it"
        );
        // An interior quarter of the viewport, offset from every edge.
        let region = (vp_w / 4, vp_h / 4, vp_w / 2, vp_h / 2);

        // `first` and `second` are the SAME frame: this stands in for "the
        // state did not change between the Full rebuild and the Region
        // rebuild", which is precisely the precondition that makes a
        // Region frame safe to bound in production (the correctness
        // argument: outside the rects, the previous frame's pixels remain
        // valid because nothing there changed).
        let (full, region_present) = capture_scissored_overdraw(&frame, &frame, region)
            .expect("scissored overdraw capture of identical state");

        assert_eq!(
            full.differing_pixels(&region_present, 0),
            Some(0),
            "a Region frame (bounded redraw of unchanged state) must be \
             pixel-identical to a Full frame of the same state, at every \
             pixel -- any difference here means bounding the presented \
             damage silently changed what got drawn, which is the exact \
             hazard the `Region` correctness argument exists to rule out"
        );
    }
}

/// The focused pane's cursor is solid, a non-focused pane's is
/// a hollow block, and both appear in one framebuffer exactly as a split
/// tab draws them.
///
/// The scene is two panes side by side, each a 20x6 grid of the same text,
/// each with its cursor at cell (0, 0). The active (left) pane draws the
/// steady **block** DECSCUSR style so the solid-versus-hollow difference is
/// unambiguous; the inactive (right) pane draws [`CursorPresence::Hollow`].
///
/// Approach: both panes are drawn into ONE offscreen framebuffer by
/// [`capture_side_by_side`], which sets a per-pane GL viewport the way the
/// application's paint callbacks do. No composition-after-the-fact was
/// needed, because the renderer never sets a viewport itself.
#[cfg(test)]
mod unfocused_cursor_tests {
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    use super::super::headless::{CursorPresence, SyntheticFrame};
    use super::{PixelFrame, capture, capture_side_by_side};

    const COLS: usize = 20;
    const ROWS: usize = 6;

    /// The theme's cursor colour as the opaque RGBA the renderer writes.
    fn cursor_rgba() -> [u8; 4] {
        let (r, g, b) = CATPPUCCIN_MOCHA.cursor;
        [r, g, b, 255]
    }

    fn active_pane() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS).with_cursor(CursorPresence::Shown)
    }

    fn inactive_pane() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS).with_cursor(CursorPresence::Hollow)
    }

    /// Both panes in one framebuffer, or `None` when this environment has
    /// no GL context (the shared guard decides skip versus fail).
    fn composite_or_skip(what: &str) -> Option<PixelFrame> {
        // The shared guard owns the skip/fail policy for a missing context;
        // probing with the active pane alone keeps that policy in one place.
        super::tests::capture_or_skip(&active_pane(), what)?;
        Some(
            capture_side_by_side(&active_pane(), &inactive_pane())
                .expect("side-by-side capture after a successful solo capture"),
        )
    }

    /// Assert that `frame` has the cursor colour at `(x, y)` and say which
    /// probe it was if not.
    fn assert_cursor_colour(frame: &PixelFrame, x: u32, y: u32, what: &str) {
        assert_eq!(
            frame.pixel(x, y),
            Some(cursor_rgba()),
            "{what} at ({x}, {y}) must be the cursor colour"
        );
    }

    /// Assert that `frame` does NOT have the cursor colour at `(x, y)`.
    fn assert_not_cursor_colour(frame: &PixelFrame, x: u32, y: u32, what: &str) {
        let px = frame.pixel(x, y);
        assert!(px.is_some(), "{what}: ({x}, {y}) is outside the image");
        assert_ne!(
            px,
            Some(cursor_rgba()),
            "{what} at ({x}, {y}) must NOT be the cursor colour"
        );
    }

    /// The focused pane's cursor is a solid block and the non-focused
    /// pane's is a hollow one: border pixels are cursor-coloured in both,
    /// but the interior is cursor-coloured only in the solid one.
    #[test]
    fn active_pane_is_solid_and_inactive_pane_is_hollow() {
        let Some(composite) = composite_or_skip("unfocused-cursor-asserts") else {
            return;
        };

        let pane_w = composite.width / 2;
        let cell_w = pane_w / u32::try_from(COLS).unwrap();
        let cell_h = composite.height / u32::try_from(ROWS).unwrap();
        assert!(
            cell_w >= 8 && cell_h >= 8,
            "cell {cell_w}x{cell_h} is too small for a border/centre probe"
        );
        let (mid_x, mid_y) = (cell_w / 2, cell_h / 2);

        // The synthetic grid puts a glyph ('a') in this very cell, and the
        // renderer draws text over the cursor without blending in this
        // harness (no GL_BLEND is enabled), so the glyph's rows -- roughly
        // the middle of the cell -- overwrite the cursor colour, including
        // the exact centre pixel and the cell's left and right edges in
        // those rows. Every probe below therefore sits in the glyph-free
        // upper quarter (`probe_y`) or bottom row, where only the cursor
        // itself has drawn.
        let probe_y = cell_h / 4;

        // Active (left) pane: a solid block fills the cell.
        assert_cursor_colour(&composite, mid_x, probe_y, "active pane upper centre");
        assert_cursor_colour(&composite, 0, probe_y, "active pane left edge");
        assert_cursor_colour(&composite, 1, probe_y, "active pane near-edge interior");
        assert_cursor_colour(&composite, mid_x, cell_h - 2, "active pane lower centre");

        // Inactive (right) pane: the same cell, offset by one pane width.
        let x0 = pane_w;
        assert_cursor_colour(&composite, x0, probe_y, "inactive pane left border");
        assert_cursor_colour(
            &composite,
            x0 + cell_w - 1,
            probe_y,
            "inactive pane right border",
        );
        assert_cursor_colour(&composite, x0 + mid_x, 0, "inactive pane top border");
        assert_cursor_colour(
            &composite,
            x0 + mid_x,
            cell_h - 1,
            "inactive pane bottom border",
        );
        assert_cursor_colour(&composite, x0, 0, "inactive pane top-left corner");
        assert_cursor_colour(
            &composite,
            x0 + cell_w - 1,
            cell_h - 1,
            "inactive pane bottom-right corner",
        );
        // The same upper-quarter row that is cursor-coloured at the border
        // is NOT cursor-coloured one pixel inside it, and neither is the
        // block's centre: that is the hollow-versus-solid difference.
        assert_not_cursor_colour(&composite, x0 + 1, probe_y, "inactive pane inside border");
        assert_not_cursor_colour(
            &composite,
            x0 + mid_x,
            probe_y,
            "inactive pane upper centre",
        );
        assert_not_cursor_colour(&composite, x0 + mid_x, mid_y, "inactive pane centre");

        // The hollow interior is not merely un-coloured by a glyph: the
        // whole interior (inside a one-pixel-thicker margin than the
        // border) must contain no cursor-coloured pixel at all.
        let margin = 3;
        for y in margin..cell_h - margin {
            for x in margin..cell_w - margin {
                assert_not_cursor_colour(&composite, x0 + x, y, "inactive pane interior");
            }
        }

        // Overall coverage: the solid block paints far more of its cell in
        // the cursor colour than the hollow one does, whatever the glyph
        // covers.
        let coverage = |x0: u32| {
            (0..cell_h)
                .flat_map(|y| (0..cell_w).map(move |x| (x0 + x, y)))
                .filter(|&(x, y)| composite.pixel(x, y) == Some(cursor_rgba()))
                .count()
        };
        let (solid, hollow) = (coverage(0), coverage(x0));
        assert!(
            hollow > 0 && solid > hollow * 2,
            "solid cursor coverage ({solid}) must exceed twice the hollow \
             cursor's ({hollow}), and the hollow cursor must draw something"
        );
    }

    /// Drawing two panes through per-pane viewports into one framebuffer
    /// must give each half exactly the pixels a lone capture of that pane
    /// would -- the property that makes this composite a faithful model of
    /// a split tab rather than a lookalike.
    #[test]
    fn each_half_of_the_composite_equals_a_solo_capture() {
        let Some(composite) = composite_or_skip("unfocused-cursor-halves") else {
            return;
        };
        let pane_w = composite.width / 2;

        for (frame, x0, what) in [
            (active_pane(), 0, "active (left)"),
            (inactive_pane(), pane_w, "inactive (right)"),
        ] {
            let solo = capture(&frame).expect("solo capture");
            assert_eq!(solo.width, pane_w, "{what}: solo width");
            assert_eq!(solo.height, composite.height, "{what}: solo height");
            for y in 0..solo.height {
                for x in 0..solo.width {
                    assert_eq!(
                        composite.pixel(x0 + x, y),
                        solo.pixel(x, y),
                        "{what} pane pixel ({x}, {y}) differs between the \
                         shared-framebuffer draw and a solo draw"
                    );
                }
            }
        }
    }

    /// The side-by-side capture is deterministic: repeated runs are
    /// bit-identical, which is what licenses the exact golden below.
    #[test]
    fn side_by_side_capture_is_bit_identical() {
        let Some(first) = composite_or_skip("unfocused-cursor-stability") else {
            return;
        };
        for _ in 0..2 {
            let again = capture_side_by_side(&active_pane(), &inactive_pane())
                .expect("repeat side-by-side capture");
            assert_eq!(
                first.differing_pixels(&again, 0),
                Some(0),
                "two side-by-side captures of the same scene must be \
                 bit-identical; the tolerance is NOT the thing to change"
            );
        }
    }

    /// The pixel golden for the same scene, so a change to either cursor's
    /// look (border thickness, colour, geometry) is a visible diff.
    #[test]
    fn solid_and_hollow_cursor_golden() {
        let Some(composite) = composite_or_skip("unfocused-cursor-golden") else {
            return;
        };
        super::tests::check_or_update_golden("cursor_active_solid_inactive_hollow", &composite);
    }
}

/// The OSC 11 pane base fill, pixel-verified.
///
/// A call-count test (`headless_workloads::base_fill`) proves the fill is
/// *issued*; only a readback proves it lands on the right pixels, over the
/// right extent, and underneath everything else.
///
/// Every frame here hides the cursor unless stated, so the only things in
/// the framebuffer are the fill and the synthetic grid's glyphs. The
/// synthetic grid draws a glyph in every cell, but a cell's top-left pixel
/// lies outside its glyph's quad, so it shows whatever is underneath.
#[cfg(test)]
mod base_fill_pixel_tests {
    use super::super::headless::{CursorPresence, SyntheticFrame};
    use super::{
        PixelFrame, capture, capture_after_cursor_only_frames,
        capture_cursor_only_over_cleared_framebuffer, capture_scissored_overdraw,
    };

    const COLS: usize = 20;
    const ROWS: usize = 6;
    const FILL: [u8; 3] = [200, 60, 30];
    const FILL_RGBA: [u8; 4] = [200, 60, 30, 255];
    /// Sub-cell remainder, right and below the grid, in pixels.
    const REMAINDER: (u32, u32) = (7, 5);

    fn plain() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_remainder(REMAINDER)
    }

    fn filled() -> SyntheticFrame {
        plain().with_base_fill(Some(FILL))
    }

    /// `(cell_w, cell_h)` of a capture of [`plain`] / [`filled`], derived
    /// from the pixels rather than from the font manager so the assertion
    /// cannot share a bug with the code under test.
    fn cell_size(frame: &PixelFrame) -> (u32, u32) {
        let grid_w = frame.width - REMAINDER.0;
        let grid_h = frame.height - REMAINDER.1;
        (
            grid_w / u32::try_from(COLS).unwrap(),
            grid_h / u32::try_from(ROWS).unwrap(),
        )
    }

    /// A pixel inside cell `(col, row)` that no glyph reaches: its top-left
    /// corner.
    fn cell_corner(frame: &PixelFrame, col: u32, row: u32) -> (u32, u32) {
        let (cw, ch) = cell_size(frame);
        (col * cw, row * ch)
    }

    /// (1) An unoverridden frame draws nothing in a cell corner, and an
    /// overridden one reads back exactly the override at a cell pixel AND
    /// everywhere in the remainder strip -- the strip is where a fill
    /// sized to the cell grid rather than the viewport would leave a hole.
    #[test]
    fn the_fill_covers_cells_and_the_whole_remainder_strip_exactly() {
        let Some(bare) = super::tests::capture_or_skip(&plain(), "base-fill-bare") else {
            return;
        };
        let with_fill = capture(&filled()).expect("filled capture");

        // The premise: without an override the corner is untouched, so
        // matching the fill below is the fill's doing.
        let (cx, cy) = cell_corner(&bare, 3, 2);
        assert_eq!(bare.pixel(cx, cy), Some([0, 0, 0, 0]), "premise: bare cell");

        assert_eq!(
            with_fill.pixel(cx, cy),
            Some(FILL_RGBA),
            "a cell pixel must read back exactly the override"
        );
        for (x, y) in [(0, 0), (cx, cy), cell_corner(&with_fill, 19, 5)] {
            assert_eq!(
                with_fill.pixel(x, y),
                Some(FILL_RGBA),
                "cell pixel ({x}, {y})"
            );
        }

        let (grid_w, grid_h) = (
            with_fill.width - REMAINDER.0,
            with_fill.height - REMAINDER.1,
        );
        for y in 0..with_fill.height {
            for x in 0..with_fill.width {
                if x >= grid_w || y >= grid_h {
                    assert_eq!(
                        with_fill.pixel(x, y),
                        Some(FILL_RGBA),
                        "remainder pixel ({x}, {y}) must carry the fill: the \
                         quad covers the whole viewport, not just the grid"
                    );
                    assert_eq!(
                        bare.pixel(x, y),
                        Some([0, 0, 0, 0]),
                        "premise: bare remainder pixel ({x}, {y})"
                    );
                }
            }
        }
    }

    /// (2) The fill is underneath: glyphs are drawn over it.
    ///
    /// Font-independent ordering property over two captures of the same
    /// glyph-bearing frame, without and with a base fill. This harness
    /// enables no `GL_BLEND`, so a glyph quad *overwrites* its whole
    /// rectangle, including the texels with no coverage, which come out
    /// fully transparent. The property is therefore stated on what the
    /// glyph pass wrote, not on a blend:
    ///
    /// - where the bare capture is opaque (full glyph coverage), the filled
    ///   capture is the identical pixel: the glyph is drawn over the fill;
    /// - where the bare capture is fully transparent (no coverage), the
    ///   filled capture is either exactly the fill (no glyph quad reached
    ///   it) or exactly the bare pixel (a glyph quad overwrote it) -- never
    ///   anything else, so nothing else corrupts the fill;
    /// - partially covered pixels are not compared.
    #[test]
    fn glyphs_are_drawn_over_the_fill_and_empty_pixels_show_it() {
        let Some(bare) = super::tests::capture_or_skip(&plain(), "base-fill-under-glyphs") else {
            return;
        };
        let with_fill = capture(&filled()).expect("filled capture");
        assert_eq!(
            (bare.width, bare.height),
            (with_fill.width, with_fill.height)
        );

        let mut covered = 0usize;
        let mut shows_fill = 0usize;
        for y in 0..bare.height {
            for x in 0..bare.width {
                let before = bare.pixel(x, y).unwrap();
                let after = with_fill.pixel(x, y).unwrap();
                match before[3] {
                    255 => {
                        covered += 1;
                        assert_ne!(
                            before, FILL_RGBA,
                            "premise: pixel ({x}, {y}) must be distinguishable from the fill"
                        );
                        assert_eq!(
                            after, before,
                            "fully covered pixel ({x}, {y}) must be the glyph, drawn over the fill"
                        );
                    }
                    0 => {
                        if after == FILL_RGBA {
                            shows_fill += 1;
                        } else {
                            assert_eq!(
                                after, before,
                                "uncovered pixel ({x}, {y}) must be the fill or what the \
                                 glyph pass itself wrote"
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
        assert!(
            covered > 0,
            "premise: the frame must have fully covered glyph pixels"
        );
        assert!(
            shows_fill > 0,
            "premise: the frame must have uncovered pixels that show the fill"
        );
    }

    /// (3) A scissored full draw of a filled frame over an unfilled one
    /// fills exactly the scissor rect and changes nothing outside it.
    #[test]
    fn a_scissored_fill_changes_only_pixels_inside_the_scissor() {
        let Some(probe) = super::tests::capture_or_skip(&plain(), "base-fill-scissor") else {
            return;
        };
        let (w, h) = (probe.width, probe.height);
        let (vp_w, vp_h) = (i32::try_from(w).unwrap(), i32::try_from(h).unwrap());
        // Scissor is bottom-left origin: an interior rect.
        let (sx, sy, sw, sh) = (vp_w / 4, vp_h / 4, vp_w / 2, vp_h / 2);

        let (before, after) = capture_scissored_overdraw(&plain(), &filled(), (sx, sy, sw, sh))
            .expect("scissored overdraw capture");

        // Image coordinates (top-left origin) of the scissor rect.
        let (ix0, ix1) = (u32::try_from(sx).unwrap(), u32::try_from(sx + sw).unwrap());
        let iy0 = u32::try_from(vp_h - (sy + sh)).unwrap();
        let iy1 = u32::try_from(vp_h - sy).unwrap();

        // A cell corner strictly inside the rect.
        let (cw, ch) = cell_size(&before);
        let (col, row) = ((ix0 / cw) + 1, (iy0 / ch) + 1);
        let (px, py) = (col * cw, row * ch);
        assert!(
            (ix0..ix1).contains(&px) && (iy0..iy1).contains(&py),
            "probe ({px}, {py}) must lie inside the scissor"
        );
        assert_eq!(before.pixel(px, py), Some([0, 0, 0, 0]), "premise");
        assert_eq!(
            after.pixel(px, py),
            Some(FILL_RGBA),
            "inside the scissor the fill must land"
        );

        for y in 0..h {
            for x in 0..w {
                let inside = (ix0..ix1).contains(&x) && (iy0..iy1).contains(&y);
                if !inside {
                    assert_eq!(
                        before.pixel(x, y),
                        after.pixel(x, y),
                        "pixel ({x}, {y}) is outside the scissor and must be \
                         unchanged by the filled second draw"
                    );
                }
            }
        }
    }

    /// (4a) A filled frame followed by cursor-only frames equals the filled
    /// frame alone.
    #[test]
    fn the_fill_survives_cursor_only_frames() {
        let Some(single) = super::tests::capture_or_skip(&filled(), "base-fill-cursor-only") else {
            return;
        };
        let after_cursor_only =
            capture_after_cursor_only_frames(&filled(), 3).expect("cursor-only capture");

        assert_eq!(
            single.differing_pixels(&after_cursor_only, 0),
            Some(0),
            "a filled frame must be pixel-identical after cursor-only frames"
        );
        let (cx, cy) = cell_corner(&after_cursor_only, 3, 2);
        assert_eq!(after_cursor_only.pixel(cx, cy), Some(FILL_RGBA));
    }

    /// (4b) The cursor-only arm paints the fill itself. On a framebuffer
    /// cleared after the full frame, the cursor-only draw alone must put the
    /// fill back everywhere a cell backgrounds nothing, remainder included;
    /// and with no override it must put nothing there.
    #[test]
    fn the_cursor_only_arm_repaints_the_fill_on_a_cleared_framebuffer() {
        let Some(repainted) = super::tests::capture_or_skip(&filled(), "base-fill-cursor-repaint")
        else {
            return;
        };
        drop(repainted);
        let cursor_only = capture_cursor_only_over_cleared_framebuffer(&filled())
            .expect("cursor-only over cleared framebuffer");
        let (cx, cy) = cell_corner(&cursor_only, 3, 2);
        assert_eq!(cursor_only.pixel(cx, cy), Some(FILL_RGBA), "cell pixel");
        assert_eq!(
            cursor_only.pixel(cursor_only.width - 1, cursor_only.height - 1),
            Some(FILL_RGBA),
            "bottom-right remainder pixel"
        );

        let bare = capture_cursor_only_over_cleared_framebuffer(&plain())
            .expect("bare cursor-only over cleared framebuffer");
        assert_eq!(
            bare.pixel(cx, cy),
            Some([0, 0, 0, 0]),
            "with no override the cursor-only arm must draw nothing underneath"
        );
    }
}

/// DECSCNM inverts the whole pane, including the sub-cell
/// remainder strip, and the cell-background skip rule is "skip only when the
/// effective background equals what lies beneath".
///
/// The frames hide the cursor, so the framebuffer holds only the base fill,
/// any cell-background quads and the synthetic grid's glyphs; a cell's
/// top-left pixel lies outside its glyph's quad and shows what is beneath
/// the glyph.
#[cfg(test)]
mod decscnm_pixel_tests {
    use super::super::headless::{CursorPresence, SyntheticFrame};
    use super::{PixelFrame, capture, capture_after_cursor_only_frames};
    use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    const COLS: usize = 20;
    const ROWS: usize = 6;
    /// Sub-cell remainder, right and below the grid, in pixels.
    const REMAINDER: (u32, u32) = (7, 5);
    /// The cell carrying SGR 7 where a test places one.
    const REVERSED_CELL: (usize, usize) = (3, 2);

    fn rgba((r, g, b): (u8, u8, u8)) -> [u8; 4] {
        [r, g, b, 255]
    }

    /// The theme's default foreground: what DECSCNM paints beneath the pane.
    fn fg() -> [u8; 4] {
        rgba(CATPPUCCIN_MOCHA.foreground)
    }

    /// The theme's default background: what a double-reversed cell shows.
    fn bg() -> [u8; 4] {
        rgba(CATPPUCCIN_MOCHA.background)
    }

    fn plain() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_remainder(REMAINDER)
    }

    fn reversed_screen() -> SyntheticFrame {
        plain().with_screen_inversion(ScreenInversion::Reversed)
    }

    /// `(cell_w, cell_h)` derived from the pixels, not the font manager, so
    /// the assertion cannot share a bug with the code under test.
    fn cell_size(frame: &PixelFrame) -> (u32, u32) {
        (
            (frame.width - REMAINDER.0) / u32::try_from(COLS).unwrap(),
            (frame.height - REMAINDER.1) / u32::try_from(ROWS).unwrap(),
        )
    }

    /// The top-left pixel of cell `(col, row)`, which no glyph reaches.
    fn corner(frame: &PixelFrame, (col, row): (usize, usize)) -> (u32, u32) {
        let (cw, ch) = cell_size(frame);
        (
            u32::try_from(col).unwrap() * cw,
            u32::try_from(row).unwrap() * ch,
        )
    }

    fn assert_remainder_is(frame: &PixelFrame, expected: [u8; 4], what: &str) {
        let (grid_w, grid_h) = (frame.width - REMAINDER.0, frame.height - REMAINDER.1);
        for y in 0..frame.height {
            for x in 0..frame.width {
                if x >= grid_w || y >= grid_h {
                    assert_eq!(
                        frame.pixel(x, y),
                        Some(expected),
                        "{what}: remainder pixel ({x}, {y})"
                    );
                }
            }
        }
    }

    /// (1) Under DECSCNM the remainder strip, and every cell corner, reads
    /// back the reversed default background: the resolved foreground.
    /// Without DECSCNM the same frame leaves both untouched, so the match is
    /// the inversion's doing.
    #[test]
    fn the_remainder_strip_is_inverted_with_the_cells() {
        let Some(normal) = super::tests::capture_or_skip(&plain(), "decscnm-normal-premise") else {
            return;
        };
        let reversed = capture(&reversed_screen()).expect("reversed capture");

        assert_remainder_is(&normal, [0, 0, 0, 0], "premise, normal video");
        let (nx, ny) = corner(&normal, (3, 2));
        assert_eq!(normal.pixel(nx, ny), Some([0, 0, 0, 0]), "premise: cell");

        assert_remainder_is(&reversed, fg(), "DECSCNM");
        for cell in [(0, 0), (3, 2), (COLS - 1, ROWS - 1)] {
            let (x, y) = corner(&reversed, cell);
            assert_eq!(
                reversed.pixel(x, y),
                Some(fg()),
                "DECSCNM: cell {cell:?} corner must be the reversed default background"
            );
        }
    }

    /// (2) SGR 7 under DECSCNM is a double reversal: the cell shows the
    /// *default background*, not the base fill (the foreground) that lies
    /// beneath it, and its neighbours and the remainder still show the fill.
    #[test]
    fn sgr7_under_decscnm_shows_the_default_background() {
        let frame = reversed_screen().with_reversed_cell(REVERSED_CELL.0, REVERSED_CELL.1);
        let Some(captured) = super::tests::capture_or_skip(&frame, "decscnm-double-reversal")
        else {
            return;
        };

        let (x, y) = corner(&captured, REVERSED_CELL);
        assert_eq!(
            captured.pixel(x, y),
            Some(bg()),
            "a double-reversed cell must show the default background"
        );
        for neighbour in [(REVERSED_CELL.0 + 1, REVERSED_CELL.1), (3, 3), (2, 2)] {
            let (nx, ny) = corner(&captured, neighbour);
            assert_eq!(
                captured.pixel(nx, ny),
                Some(fg()),
                "neighbour {neighbour:?} must keep the base fill"
            );
        }
        assert_remainder_is(&captured, fg(), "DECSCNM with a double-reversed cell");
    }

    /// (3) The rule change must not alter normal video: SGR 7 alone still
    /// paints the default *foreground* behind the cell, and everything else
    /// stays untouched.
    #[test]
    fn sgr7_in_normal_video_is_unchanged() {
        let frame = plain().with_reversed_cell(REVERSED_CELL.0, REVERSED_CELL.1);
        let Some(captured) = super::tests::capture_or_skip(&frame, "sgr7-normal-video") else {
            return;
        };

        let (x, y) = corner(&captured, REVERSED_CELL);
        assert_eq!(captured.pixel(x, y), Some(fg()), "SGR 7 cell");
        let (nx, ny) = corner(&captured, (REVERSED_CELL.0 + 1, REVERSED_CELL.1));
        assert_eq!(captured.pixel(nx, ny), Some([0, 0, 0, 0]), "neighbour");
        assert_remainder_is(&captured, [0, 0, 0, 0], "normal video");
    }

    /// (4) Cursor-only frames after a reversed full frame leave it intact:
    /// the cursor-only arm redraws the same base fill and cell quads.
    #[test]
    fn the_inverted_pane_survives_cursor_only_frames() {
        let frame = reversed_screen().with_reversed_cell(REVERSED_CELL.0, REVERSED_CELL.1);
        let Some(single) = super::tests::capture_or_skip(&frame, "decscnm-cursor-only") else {
            return;
        };
        let after = capture_after_cursor_only_frames(&frame, 3).expect("cursor-only capture");

        assert_eq!(
            single.differing_pixels(&after, 0),
            Some(0),
            "an inverted pane must be pixel-identical after cursor-only frames"
        );
        let (x, y) = corner(&after, REVERSED_CELL);
        assert_eq!(after.pixel(x, y), Some(bg()));
        assert_remainder_is(&after, fg(), "after cursor-only frames");
    }
}

/// With `background_opacity < 1` only the pane's default background follows
/// the opacity (a default-background cell emits no instance, so what shows is
/// the base fill or the panel beneath); every other cell background is drawn
/// opaque (a colour a program lists as transparent is the exception, covered
/// by `transparent_background_pixel_tests`).
///
/// * Normal video draws no base fill. A default cell shows what lies beneath
///   the pane; an explicit background is the colour itself, alpha 1.
/// * DECSCNM draws the foreground as its base fill at every opacity, the
///   sub-cell remainder included: a default cell shows it at the opacity and
///   an explicit background is opaque over it.
/// * An OSC 11 override draws its base fill at the opacity; an explicit
///   background over it replaces it (it is not composited a second time).
#[cfg(test)]
mod translucent_base_fill_pixel_tests {
    use super::super::headless::{CursorPresence, EXPLICIT_BACKGROUND, SyntheticFrame};
    use super::{
        PixelFrame, capture_cursor_only_over_cleared_framebuffer, capture_scissored_overdraw,
    };
    use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
    use freminal_common::colors::{ColorPalette, DynamicColorOverrides, ResolvedColors};
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    const COLS: usize = 20;
    const ROWS: usize = 6;
    const CELL: (usize, usize) = (3, 2);
    const OPACITY_PERCENT: u8 = 50;
    /// Sub-cell remainder, right and below the grid, in pixels.
    const REMAINDER: (u32, u32) = (7, 5);

    fn frame() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_opacity_percent(OPACITY_PERCENT)
    }

    fn corner(captured: &PixelFrame, (col, row): (usize, usize)) -> (u32, u32) {
        (
            u32::try_from(col).unwrap() * (captured.width / u32::try_from(COLS).unwrap()),
            u32::try_from(row).unwrap() * (captured.height / u32::try_from(ROWS).unwrap()),
        )
    }

    fn pixel_at(captured: &PixelFrame, cell: (usize, usize)) -> [u8; 4] {
        let (x, y) = corner(captured, cell);
        captured.pixel(x, y).expect("pixel inside the frame")
    }

    /// The premultiplied RGBA8 a colour drawn at `OPACITY_PERCENT` over a
    /// transparent framebuffer reads back as.
    fn translucent(rgb: (u8, u8, u8)) -> [u8; 4] {
        translucent_at(OPACITY_PERCENT, rgb)
    }

    /// [`translucent`] at an explicit opacity percentage.
    fn translucent_at(percent: u8, (r, g, b): (u8, u8, u8)) -> [u8; 4] {
        let scale = |c: u8| u8::try_from((u32::from(c) * u32::from(percent) + 50) / 100).unwrap();
        [
            scale(r),
            scale(g),
            scale(b),
            u8::try_from((255 * u32::from(percent) + 50) / 100).unwrap(),
        ]
    }

    fn explicit_rgb() -> (u8, u8, u8) {
        ResolvedColors::resolve(
            &CATPPUCCIN_MOCHA,
            &ColorPalette::default(),
            &DynamicColorOverrides::default(),
        )
        .rgb(EXPLICIT_BACKGROUND)
    }

    fn assert_close(actual: [u8; 4], expected: [u8; 4], what: &str) {
        let close = actual
            .iter()
            .zip(expected)
            .all(|(&a, e)| a.abs_diff(e) <= 1);
        assert!(close, "{what}: expected {expected:?} (+-1), got {actual:?}");
    }

    /// The colour `explicit_rgb` as the opaque pixel it must read back as.
    fn opaque_explicit() -> [u8; 4] {
        let (r, g, b) = explicit_rgb();
        [r, g, b, 255]
    }

    /// The reference: in normal video there is no base fill, the explicit
    /// cell is the colour itself, fully opaque despite the pane's opacity,
    /// and a default cell is untouched.
    #[test]
    fn an_explicit_background_in_normal_video_is_opaque() {
        let f = frame().with_explicit_background_cell(CELL.0, CELL.1);
        let Some(captured) = super::tests::capture_or_skip(&f, "translucent-normal") else {
            return;
        };

        assert_eq!(
            pixel_at(&captured, CELL),
            opaque_explicit(),
            "explicit cell"
        );
        assert_eq!(pixel_at(&captured, (0, 0)), [0, 0, 0, 0], "default cell");
    }

    /// Under DECSCNM every cell swaps its colours, so an SGR 7 cell over an
    /// explicit background shows that background (the double reversal). Below
    /// full opacity the explicit cell is opaque and a default cell is the
    /// reversed default background at the pane's opacity (the base fill).
    #[test]
    fn an_explicit_background_under_decscnm_is_opaque() {
        let f = decscnm_frame()
            .with_reversed_cell(CELL.0, CELL.1)
            .with_explicit_background_cell(CELL.0, CELL.1);
        let Some(captured) = super::tests::capture_or_skip(&f, "translucent-decscnm") else {
            return;
        };

        assert_decscnm_cells(&captured);
    }

    /// The same frame as a cursor-only redraw over a cleared framebuffer: the
    /// cursor-only arm must produce the cells and the (absent) base fill
    /// exactly as the full draw does.
    #[test]
    fn a_decscnm_cursor_only_redraw_draws_the_same_cells() {
        let f = decscnm_frame()
            .with_reversed_cell(CELL.0, CELL.1)
            .with_explicit_background_cell(CELL.0, CELL.1);
        if super::tests::capture_or_skip(&f, "translucent-decscnm-cursor-only").is_none() {
            return;
        }
        let captured =
            capture_cursor_only_over_cleared_framebuffer(&f).expect("cursor-only capture");

        assert_decscnm_cells(&captured);
    }

    /// A DECSCNM frame at the test opacity with a sub-cell remainder strip.
    fn decscnm_frame() -> SyntheticFrame {
        frame()
            .with_screen_inversion(ScreenInversion::Reversed)
            .with_remainder(REMAINDER)
    }

    /// The pixels of [`decscnm_frame`] with an SGR 7 cell and an explicit
    /// background cell at [`CELL`]: a default cell is the translucent
    /// reversed default background, the explicit cell is its colour at full
    /// alpha, and the remainder is reversed with the cells (the same
    /// translucent colour as a default cell).
    fn assert_decscnm_cells(captured: &PixelFrame) {
        assert_close(
            pixel_at(captured, (0, 0)),
            translucent(CATPPUCCIN_MOCHA.foreground),
            "a default cell is the reversed default background at the opacity",
        );
        assert_eq!(
            pixel_at(captured, CELL),
            opaque_explicit(),
            "the explicit background is opaque"
        );
        assert_close(
            captured
                .pixel(captured.width - 1, captured.height - 1)
                .expect("pixel inside the frame"),
            translucent(CATPPUCCIN_MOCHA.foreground),
            "the sub-cell remainder is reversed with the cells below full opacity",
        );
    }

    /// SGR 7 under DECSCNM resolves to the normal-video default background,
    /// which is not the pane's default while DECSCNM is set, so below full
    /// opacity the cell is drawn opaque (not translucent, not the panel).
    #[test]
    fn a_double_reversed_cell_is_the_opaque_default_background_below_full_opacity() {
        let f = frame()
            .with_screen_inversion(ScreenInversion::Reversed)
            .with_reversed_cell(CELL.0, CELL.1);
        let Some(captured) = super::tests::capture_or_skip(&f, "translucent-double-reversal")
        else {
            return;
        };

        let (r, g, b) = CATPPUCCIN_MOCHA.background;
        assert_eq!(pixel_at(&captured, CELL), [r, g, b, 255]);
        assert_close(
            pixel_at(&captured, (0, 0)),
            translucent(CATPPUCCIN_MOCHA.foreground),
            "a default cell is the reversed default background at the opacity",
        );
    }

    /// At full opacity DECSCNM keeps its foreground base fill, the remainder
    /// included.
    #[test]
    fn an_opaque_decscnm_pane_keeps_the_base_fill_in_the_remainder() {
        let f = SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_remainder(REMAINDER)
            .with_screen_inversion(ScreenInversion::Reversed);
        let Some(captured) = super::tests::capture_or_skip(&f, "opaque-decscnm-remainder") else {
            return;
        };

        let (r, g, b) = CATPPUCCIN_MOCHA.foreground;
        assert_eq!(
            captured.pixel(captured.width - 1, captured.height - 1),
            Some([r, g, b, 255])
        );
    }

    /// An opaque first frame (an OSC 11 fill) and a translucent second frame
    /// inside a scissor: the second frame's translucent base fill replaces the
    /// first frame's pixels (it shows its own colour at its own opacity, with
    /// nothing of what was under it), and nothing outside the scissor changes.
    #[test]
    fn a_translucent_second_frame_replaces_an_opaque_first_frame_inside_the_scissor() {
        const SCISSOR_CELL: (usize, usize) = (14, 2);
        const FILL: [u8; 3] = [10, 200, 30];
        let first = SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_base_fill(Some(FILL));
        // Under DECSCNM below full opacity the base fill is the reversed
        // default background at the pane's opacity, so it is translucent.
        let second = frame().with_screen_inversion(ScreenInversion::Reversed);
        let Some(probe) = super::tests::capture_or_skip(&first, "translucent-second-frame") else {
            return;
        };
        let (w, h) = (probe.width, probe.height);
        let (vp_w, vp_h) = (i32::try_from(w).unwrap(), i32::try_from(h).unwrap());
        // The right half, full height (the scissor box is bottom-left origin).
        let (sx, sw) = (vp_w / 2, vp_w - vp_w / 2);

        let (before, after) = capture_scissored_overdraw(&first, &second, (sx, 0, sw, vp_h))
            .expect("scissored overdraw capture");

        let fill = [FILL[0], FILL[1], FILL[2], 255];
        assert_eq!(pixel_at(&before, SCISSOR_CELL), fill, "premise");
        assert_close(
            pixel_at(&after, SCISSOR_CELL),
            translucent(CATPPUCCIN_MOCHA.foreground),
            "inside the scissor the translucent fill replaces the first frame's pixels",
        );
        let ix0 = u32::try_from(sx).unwrap();
        for y in 0..h {
            for x in 0..ix0 {
                assert_eq!(
                    before.pixel(x, y),
                    after.pixel(x, y),
                    "pixel ({x}, {y}) is outside the scissor and must be unchanged"
                );
            }
        }
    }

    /// The same through the OSC 11 override: an explicit background over an
    /// overridden default background replaces it (exactly the explicit
    /// colour at full alpha, no tint from the fill) while a default cell
    /// shows the override at the pane's opacity.
    #[test]
    fn an_explicit_background_over_an_osc_11_override_replaces_it() {
        let f = frame()
            .with_base_fill(Some([10, 200, 30]))
            .with_explicit_background_cell(CELL.0, CELL.1);
        let Some(captured) = super::tests::capture_or_skip(&f, "translucent-osc11") else {
            return;
        };

        let fill = translucent((10, 200, 30));
        assert_close(
            pixel_at(&captured, (0, 0)),
            fill,
            "a default cell shows the override at the opacity",
        );
        assert_eq!(
            pixel_at(&captured, CELL),
            opaque_explicit(),
            "the explicit background is opaque over the OSC 11 fill"
        );
    }

    /// Several opacities leave an explicit background exactly the same
    /// pixel, and a default cell follows the opacity, under every kind of
    /// pane default (none, an OSC 11 override).
    #[test]
    fn an_explicit_background_does_not_depend_on_the_opacity() {
        for opacity_percent in [10_u8, 50, 99] {
            for fill in [None, Some([10_u8, 200, 30])] {
                let f = frame()
                    .with_opacity_percent(opacity_percent)
                    .with_base_fill(fill)
                    .with_explicit_background_cell(CELL.0, CELL.1);
                let Some(captured) =
                    super::tests::capture_or_skip(&f, "translucent-opacity-independent")
                else {
                    return;
                };
                assert_eq!(
                    pixel_at(&captured, CELL),
                    opaque_explicit(),
                    "explicit cell at {opacity_percent}% over {fill:?}"
                );
                let expected_default = fill.map_or([0, 0, 0, 0], |rgb| {
                    translucent_at(opacity_percent, rgb.into())
                });
                assert_close(
                    pixel_at(&captured, (0, 0)),
                    expected_default,
                    "a default cell follows the opacity",
                );
            }
        }
    }

    /// Opaque panes are unaffected: with opacity 1 an explicit cell covers
    /// the base fill completely, so the defect needs `opacity < 1`.
    #[test]
    fn an_opaque_pane_shows_the_explicit_background_exactly() {
        let f = SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_screen_inversion(ScreenInversion::Reversed)
            .with_reversed_cell(CELL.0, CELL.1)
            .with_explicit_background_cell(CELL.0, CELL.1);
        let Some(captured) = super::tests::capture_or_skip(&f, "opaque-decscnm") else {
            return;
        };

        let (r, g, b) = explicit_rgb();
        assert_eq!(pixel_at(&captured, CELL), [r, g, b, 255]);
    }
}

#[cfg(test)]
mod image_layer_pixel_tests {
    use super::super::headless::{
        CursorPresence, EXPLICIT_BACKGROUND, SyntheticFrame, SyntheticImage,
    };
    use super::{PixelFrame, capture, capture_cursor_only_over_cleared_framebuffer};
    use freminal_common::colors::{ColorPalette, DynamicColorOverrides, ResolvedColors};
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    const COLS: usize = 6;
    const ROWS: usize = 3;
    /// The cell holding the explicit background, and the default-background
    /// cell to its right.
    const EXPLICIT_CELL: (usize, usize) = (2, 1);
    const DEFAULT_CELL: (usize, usize) = (3, 1);
    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];
    const BLUE: [u8; 4] = [0, 0, 255, 255];
    const BELOW_BACKGROUND: i32 = i32::MIN;
    const BELOW_TEXT: i32 = -1;
    const ABOVE_TEXT: i32 = 0;

    fn base() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_explicit_background_cell(EXPLICIT_CELL.0, EXPLICIT_CELL.1)
    }

    /// An image of `rgba` at `z` over the explicit cell and the default cell
    /// beside it.
    fn over_both_cells(z_index: i32, rgba: [u8; 4]) -> SyntheticImage {
        SyntheticImage::stretched(z_index, EXPLICIT_CELL, (2, 1), rgba)
    }

    fn cell_size(frame: &PixelFrame) -> (u32, u32) {
        (
            frame.width / u32::try_from(COLS).unwrap(),
            frame.height / u32::try_from(ROWS).unwrap(),
        )
    }

    /// The top-left pixel of `cell`, which no glyph reaches.
    fn corner(frame: &PixelFrame, (col, row): (usize, usize)) -> (u32, u32) {
        let (cw, ch) = cell_size(frame);
        (
            u32::try_from(col).unwrap() * cw,
            u32::try_from(row).unwrap() * ch,
        )
    }

    fn corner_pixel(frame: &PixelFrame, cell: (usize, usize)) -> [u8; 4] {
        let (x, y) = corner(frame, cell);
        frame.pixel(x, y).expect("pixel inside the frame")
    }

    /// The pixels of `cell` that `bare` (the frame without images) draws as
    /// fully opaque, glyph pixels over a default background, with what they
    /// read.
    fn opaque_glyph_pixels(bare: &PixelFrame, cell: (usize, usize)) -> Vec<(u32, u32, [u8; 4])> {
        let (cw, ch) = cell_size(bare);
        let (x0, y0) = corner(bare, cell);
        let mut found = Vec::new();
        for y in y0..y0 + ch {
            for x in x0..x0 + cw {
                let px = bare.pixel(x, y).expect("pixel inside the frame");
                if px[3] == 255 {
                    found.push((x, y, px));
                }
            }
        }
        found
    }

    fn explicit_background() -> [u8; 4] {
        let (r, g, b) = ResolvedColors::resolve(
            &CATPPUCCIN_MOCHA,
            &ColorPalette::default(),
            &DynamicColorOverrides::default(),
        )
        .rgb(EXPLICIT_BACKGROUND);
        [r, g, b, 255]
    }

    /// An image under the text covers a default background and an explicit
    /// one, and the text is drawn over it.
    #[test]
    fn an_image_below_text_covers_backgrounds_and_sits_under_the_glyphs() {
        let Some(bare) = super::tests::capture_or_skip(&base(), "image-below-text-bare") else {
            return;
        };
        let with = capture(&base().with_image(over_both_cells(BELOW_TEXT, RED))).expect("capture");

        assert_eq!(
            corner_pixel(&bare, EXPLICIT_CELL),
            explicit_background(),
            "premise: the explicit cell shows its background"
        );
        assert_eq!(corner_pixel(&bare, DEFAULT_CELL), [0, 0, 0, 0], "premise");
        for cell in [EXPLICIT_CELL, DEFAULT_CELL] {
            assert_eq!(
                corner_pixel(&with, cell),
                RED,
                "the image covers the {cell:?} cell's background"
            );
        }

        for cell in [EXPLICIT_CELL, DEFAULT_CELL] {
            let glyphs = opaque_glyph_pixels(&bare, cell);
            let text: Vec<_> = glyphs
                .iter()
                .filter(|(_, _, px)| *px != explicit_background())
                .collect();
            assert!(
                !text.is_empty(),
                "premise: the {cell:?} cell has text pixels"
            );
            for &&(x, y, px) in &text {
                assert_ne!(px, RED, "premise: the text is not red");
                assert_eq!(
                    with.pixel(x, y),
                    Some(px),
                    "the glyph pixel ({x}, {y}) of the {cell:?} cell is drawn over the image"
                );
            }
        }
    }

    /// An image over the text covers the glyphs.
    #[test]
    fn an_image_above_text_covers_the_glyphs() {
        let Some(bare) = super::tests::capture_or_skip(&base(), "image-above-text-bare") else {
            return;
        };
        let with = capture(&base().with_image(over_both_cells(ABOVE_TEXT, RED))).expect("capture");

        for cell in [EXPLICIT_CELL, DEFAULT_CELL] {
            assert_eq!(corner_pixel(&with, cell), RED, "the {cell:?} cell's corner");
            let glyphs = opaque_glyph_pixels(&bare, cell);
            assert!(
                !glyphs.is_empty(),
                "premise: the {cell:?} cell has glyph pixels"
            );
            for (x, y, px) in glyphs {
                assert_ne!(px, RED, "premise: the pixel is not red");
                assert_eq!(
                    with.pixel(x, y),
                    Some(RED),
                    "the glyph pixel ({x}, {y}) of the {cell:?} cell is covered"
                );
            }
        }
    }

    /// An image under the backgrounds is hidden by an explicit background and
    /// shows where the background is the default, with the glyphs over it.
    #[test]
    fn an_image_below_the_backgrounds_shows_only_under_default_backgrounds() {
        let Some(bare) = super::tests::capture_or_skip(&base(), "image-below-background-bare")
        else {
            return;
        };
        let with =
            capture(&base().with_image(over_both_cells(BELOW_BACKGROUND, RED))).expect("capture");

        assert_eq!(
            corner_pixel(&with, EXPLICIT_CELL),
            explicit_background(),
            "the explicit background hides the image"
        );
        assert_eq!(
            corner_pixel(&with, DEFAULT_CELL),
            RED,
            "a default background shows the image"
        );

        let glyphs = opaque_glyph_pixels(&bare, DEFAULT_CELL);
        assert!(
            !glyphs.is_empty(),
            "premise: the default cell has glyph pixels"
        );
        for (x, y, px) in glyphs {
            assert_eq!(
                with.pixel(x, y),
                Some(px),
                "the glyph pixel ({x}, {y}) is drawn over the image"
            );
        }
    }

    /// Below full opacity the same holds: an explicit background is opaque, so
    /// it hides an image under the backgrounds completely (the image does not
    /// show through it), while a default background still shows the image.
    #[test]
    fn an_image_below_the_backgrounds_is_hidden_by_an_opaque_explicit_background() {
        let frame = base()
            .with_opacity_percent(50)
            .with_image(over_both_cells(BELOW_BACKGROUND, RED));
        let Some(with) = super::tests::capture_or_skip(&frame, "image-below-background-50") else {
            return;
        };

        assert_eq!(
            corner_pixel(&with, EXPLICIT_CELL),
            explicit_background(),
            "the opaque explicit background hides the image"
        );
        assert_eq!(
            corner_pixel(&with, DEFAULT_CELL),
            RED,
            "a default background shows the image"
        );
    }

    /// Images of all three layers stack in order where they overlap: over the
    /// default cell the one above the text wins, and a cursor-only frame
    /// redrawn over a cleared framebuffer draws exactly the full frame.
    #[test]
    fn all_three_layers_stack_and_a_cursor_only_frame_draws_them_alike() {
        let frame = base()
            .with_image(over_both_cells(BELOW_BACKGROUND, RED))
            .with_image(SyntheticImage::stretched(BELOW_TEXT, (0, 0), (1, 1), GREEN))
            .with_image(SyntheticImage::stretched(
                ABOVE_TEXT,
                DEFAULT_CELL,
                (1, 1),
                BLUE,
            ));
        let Some(full) = super::tests::capture_or_skip(&frame, "image-layers-full") else {
            return;
        };
        let redrawn = capture_cursor_only_over_cleared_framebuffer(&frame).expect("capture");

        assert_eq!(corner_pixel(&full, EXPLICIT_CELL), explicit_background());
        assert_eq!(corner_pixel(&full, (0, 0)), GREEN);
        assert_eq!(corner_pixel(&full, DEFAULT_CELL), BLUE);
        assert_eq!(
            full.differing_pixels(&redrawn, 0),
            Some(0),
            "the cursor-only frame must draw every layer as the full frame does"
        );
    }
}

/// A native-size image is drawn at its own pixel size, and the cells the
/// terminal says it covers are the cells that pixel rectangle lies in, after a
/// change of the cell size.
///
/// Each case drives a real emulator: an image is displayed on cells of one
/// size, the cells change to the harness's cell size, and the placement the
/// emulator then publishes (its extent) is what the frame is drawn from.
#[cfg(test)]
mod native_image_cell_size_pixel_tests {
    use freminal_terminal_emulator::ImageSizeMode;
    use freminal_terminal_emulator::interface::TerminalEmulator;

    use super::super::headless::{CursorPresence, SyntheticFrame, SyntheticImage};
    use super::{PixelFrame, capture};

    const COLS: usize = 10;
    const ROWS: usize = 8;
    /// The cell the image's top-left sits in.
    const ORIGIN: (usize, usize) = (1, 1);
    const RED: [u8; 4] = [255, 0, 0, 255];
    const ABOVE_TEXT: i32 = 0;

    fn base() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS).with_cursor(CursorPresence::Hidden)
    }

    fn cell_of(bare: &PixelFrame) -> (u32, u32) {
        (
            bare.width / u32::try_from(COLS).unwrap(),
            bare.height / u32::try_from(ROWS).unwrap(),
        )
    }

    /// `bytes` zero bytes, base64 encoded.
    fn base64_zeros(bytes: usize) -> String {
        let tail = match bytes % 3 {
            0 => "",
            1 => "AA==",
            _ => "AAA=",
        };
        format!("{}{tail}", "AAAA".repeat(bytes / 3))
    }

    /// The `(cols, rows)` a terminal that placed an image of `image_px` pixels
    /// (with `keys` added to the put) on cells of `old_cell` pixels has for it
    /// after the cells become `new_cell`, and the same before.
    fn extents(
        image_px: (u32, u32),
        keys: &str,
        old_cell: (u32, u32),
        new_cell: (u32, u32),
    ) -> ((u32, u32), (u32, u32)) {
        let to_usize = |n: u32| usize::try_from(n).unwrap();
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(COLS, ROWS, to_usize(old_cell.0), to_usize(old_cell.1));
        // The put starts at the cursor: move it to the origin cell.
        emu.handle_incoming_data(format!("\x1b[{};{}H", ORIGIN.1 + 1, ORIGIN.0 + 1).as_bytes());
        let payload = base64_zeros(to_usize(image_px.0) * to_usize(image_px.1) * 4);
        let put = format!(
            "\x1b_Ga=T,f=32,s={},v={},i=1,q=2{keys};{payload}\x1b\\",
            image_px.0, image_px.1
        );
        emu.handle_incoming_data(put.as_bytes());

        let extent = |emu: &mut TerminalEmulator| {
            let snap = emu.build_snapshot();
            let placements = snap.image_placements();
            assert_eq!(placements.len(), 1, "the image is placed");
            let placement = &placements[0];
            assert_eq!(
                (
                    placement.origin_col,
                    placement.origin_row.rows_after(snap.row_number_at(0))
                ),
                (i64::try_from(ORIGIN.0).unwrap(), Some(ORIGIN.1),),
                "the image sits at the origin cell"
            );
            (placement.size.cols, placement.size.rows)
        };
        let before = extent(&mut emu);
        let _ = emu.set_win_size(COLS, ROWS, to_usize(new_cell.0), to_usize(new_cell.1));
        let after = extent(&mut emu);
        (before, after)
    }

    /// Whether every pixel of the rectangle `[x0, x0 + w) x [y0, y0 + h)` of
    /// `frame` is [`RED`].
    fn filled(frame: &PixelFrame, (x0, y0): (u32, u32), (w, h): (u32, u32)) -> bool {
        (y0..y0 + h).all(|y| (x0..x0 + w).all(|x| frame.pixel(x, y) == Some(RED)))
    }

    fn origin_px(cell: (u32, u32)) -> (u32, u32) {
        (
            u32::try_from(ORIGIN.0).unwrap() * cell.0,
            u32::try_from(ORIGIN.1).unwrap() * cell.1,
        )
    }

    /// A native image of 2.5 x 1.5 cells, drawn from the extent the terminal
    /// derives once its cells have become the harness's, after they were
    /// `old_cell`: it is drawn at its pixel size, nothing beyond it is drawn,
    /// and its pixel rectangle ends inside the last cell of the extent.
    fn native_image_follows_the_cell_size(old_cell_of: impl Fn((u32, u32)) -> (u32, u32)) {
        let Some(bare) = super::tests::capture_or_skip(&base(), "native-cell-size-bare") else {
            return;
        };
        let cell = cell_of(&bare);
        let image_px = (cell.0 * 5 / 2, cell.1 * 3 / 2);
        let old_cell = old_cell_of(cell);

        let (before, after) = extents(image_px, "", old_cell, cell);

        let expected = (image_px.0.div_ceil(cell.0), image_px.1.div_ceil(cell.1));
        assert_eq!(expected, (3, 2), "premise: 2.5 x 1.5 cells span 3 x 2");
        assert_eq!(after, expected, "the extent follows the new cell size");
        assert_ne!(before, after, "premise: the cells did change the extent");

        let frame = base().with_image(SyntheticImage {
            z_index: ABOVE_TEXT,
            origin: ORIGIN,
            span: after,
            rgba: RED,
            source_px: image_px,
            mode: ImageSizeMode::NativePixels,
            rows_above_grid: 0,
        });
        let drawn = capture(&frame).expect("capture");

        let (x0, y0) = origin_px(cell);
        assert!(
            filled(&drawn, (x0, y0), image_px),
            "the image is drawn at its own pixel size"
        );
        assert_eq!(
            drawn.pixel(x0 + image_px.0, y0),
            bare.pixel(x0 + image_px.0, y0),
            "nothing is drawn right of the image"
        );
        assert_eq!(
            drawn.pixel(x0, y0 + image_px.1),
            bare.pixel(x0, y0 + image_px.1),
            "nothing is drawn below the image"
        );
        // One region: the rectangle drawn ends inside the last cell the
        // extent names, so damage over those cells covers every drawn pixel.
        assert!(image_px.0 <= after.0 * cell.0 && image_px.0 > (after.0 - 1) * cell.0);
        assert!(image_px.1 <= after.1 * cell.1 && image_px.1 > (after.1 - 1) * cell.1);
    }

    /// The cells shrank (they were twice the size): the image covers more.
    #[test]
    fn a_native_image_covers_more_cells_after_the_cells_shrink() {
        native_image_follows_the_cell_size(|cell| (cell.0 * 2, cell.1 * 2));
    }

    /// The cells grew (they were half the size): the image covers fewer.
    #[test]
    fn a_native_image_covers_fewer_cells_after_the_cells_grow() {
        native_image_follows_the_cell_size(|cell| (cell.0 / 2, cell.1 / 2));
    }

    /// An image given both `c` and `r` keeps its cells and stretches over them
    /// whatever the cells measure.
    #[test]
    fn an_image_with_c_and_r_keeps_its_cells_and_stretches_over_them() {
        let Some(bare) = super::tests::capture_or_skip(&base(), "explicit-cell-size-bare") else {
            return;
        };
        let cell = cell_of(&bare);
        let image_px = (cell.0 * 5 / 2, cell.1 * 3 / 2);

        let (before, after) = extents(image_px, ",c=3,r=2", (cell.0 * 2, cell.1 * 2), cell);

        assert_eq!((before, after), ((3, 2), (3, 2)));
        let frame = base().with_image(SyntheticImage::stretched(ABOVE_TEXT, ORIGIN, after, RED));
        let drawn = capture(&frame).expect("capture");
        let (x0, y0) = origin_px(cell);
        let (w, h) = (after.0 * cell.0, after.1 * cell.1);
        assert!(filled(&drawn, (x0, y0), (w, h)));
        assert_eq!(drawn.pixel(x0 + w, y0), bare.pixel(x0 + w, y0));
        assert_eq!(drawn.pixel(x0, y0 + h), bare.pixel(x0, y0 + h));
    }
}

/// A native-size image taller than the screen, scrolled so its origin is above
/// the grid: every row the renderer draws it on is a row the terminal damages
/// when the image goes.
///
/// A real emulator places the image, so the extent and the damage are the
/// terminal's, and the frame is drawn from the placement it published.
#[cfg(test)]
mod tall_native_image_pixel_tests {
    use freminal_terminal_emulator::interface::TerminalEmulator;
    use freminal_terminal_emulator::{ImageSizeMode, MAX_PLACEMENT_EXTENT};

    use super::super::headless::{CursorPresence, SyntheticFrame, SyntheticImage};
    use super::{PixelFrame, capture};

    const COLS: usize = 10;
    const ROWS: usize = 3;
    /// The image is this many rows tall, two more than the grid.
    const IMAGE_ROWS: u32 = 5;
    const RED: [u8; 4] = [255, 0, 0, 255];

    fn base() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS).with_cursor(CursorPresence::Hidden)
    }

    fn base64_zeros(bytes: usize) -> String {
        let tail = match bytes % 3 {
            0 => "",
            1 => "AA==",
            _ => "AAA=",
        };
        format!("{}{tail}", "AAAA".repeat(bytes / 3))
    }

    /// Whether any pixel of grid row `row` of `frame` is [`RED`], in the first
    /// `width` pixels from the left.
    fn row_is_drawn(frame: &PixelFrame, cell: (u32, u32), row: u32, width: u32) -> bool {
        (row * cell.1..(row + 1) * cell.1)
            .any(|y| (0..width).any(|x| frame.pixel(x, y) == Some(RED)))
    }

    #[test]
    fn every_row_a_scrolled_tall_image_is_drawn_on_is_damaged_when_it_goes() {
        let Some(bare) = super::tests::capture_or_skip(&base(), "tall-native-bare") else {
            return;
        };
        let cell = (
            bare.width / u32::try_from(COLS).unwrap(),
            bare.height / u32::try_from(ROWS).unwrap(),
        );
        let image_px = (cell.0, cell.1 * IMAGE_ROWS);

        // The emulator places the image at its first row: it is two rows
        // taller than the grid, so three rows are above the grid afterwards.
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(
            COLS,
            ROWS,
            usize::try_from(cell.0).unwrap(),
            usize::try_from(cell.1).unwrap(),
        );
        emu.handle_incoming_data(b"\x1b[1;1H");
        let payload = base64_zeros(
            usize::try_from(image_px.0).unwrap() * usize::try_from(image_px.1).unwrap() * 4,
        );
        let put = format!(
            "\x1b_Ga=T,f=32,s={},v={},i=1,q=2;{payload}\x1b\\",
            image_px.0, image_px.1
        );
        emu.handle_incoming_data(put.as_bytes());
        let placed = emu.build_snapshot();
        let placement = placed.image_placements()[0];
        assert_eq!(
            (placement.size.cols, placement.size.rows),
            (1, IMAGE_ROWS),
            "the terminal keeps all five rows on a three-row screen"
        );
        let live_start =
            placed.row_base.get() + u64::try_from(placed.total_rows - placed.term_height).unwrap();
        let above_grid = live_start - placement.origin_row.get();
        assert_eq!(above_grid, 3, "premise: three rows are above the grid");

        // What the terminal repaints when the image is deleted.
        emu.handle_incoming_data(b"\x1b_Ga=d,d=i,i=1,q=2\x1b\\");
        let deleted = emu.build_snapshot();
        let damaged: Vec<u32> = (0..ROWS)
            .filter(|&row| placed.row_epochs[row] != deleted.row_epochs[row])
            .map(|row| u32::try_from(row).unwrap())
            .collect();

        // What the renderer draws from the placement the terminal published.
        let frame = base().with_image(SyntheticImage {
            z_index: 0,
            origin: (0, 0),
            span: (placement.size.cols, placement.size.rows),
            rgba: RED,
            source_px: image_px,
            mode: ImageSizeMode::NativePixels,
            rows_above_grid: u32::try_from(above_grid).unwrap(),
        });
        let drawn_frame = capture(&frame).expect("capture");
        let drawn: Vec<u32> = (0..u32::try_from(ROWS).unwrap())
            .filter(|&row| row_is_drawn(&drawn_frame, cell, row, cell.0))
            .collect();

        assert_eq!(
            drawn,
            vec![0, 1],
            "the last two image rows are on the grid; the row below is the cursor's"
        );
        for row in &drawn {
            assert!(
                damaged.contains(row),
                "row {row} is drawn on but not damaged when the image goes: {damaged:?}"
            );
        }
    }
    /// A one-axis placement whose derived rows came to more than the cap is
    /// cut to the cap: its last two stored rows are on the grid and the row
    /// after them, which the terminal neither damages nor lists, is not drawn.
    ///
    /// The image is one pixel wide and 16 000 tall, four columns wide: on any
    /// cell it is far more than 10 000 rows tall.
    #[test]
    fn nothing_is_drawn_below_the_stored_extent_of_a_placement_cut_to_the_cap() {
        let Some(bare) = super::tests::capture_or_skip(&base(), "cut-extent-bare") else {
            return;
        };
        let cell = (
            bare.width / u32::try_from(COLS).unwrap(),
            bare.height / u32::try_from(ROWS).unwrap(),
        );
        let source_px = (1, 16_000);
        let cols = 4;
        // Rows the picture is drawn over: 4 columns of cell-width pixels wide,
        // scaled to the image's 1 : 16 000 aspect.
        let derived_rows = u64::from(cols) * u64::from(cell.0) * u64::from(source_px.1)
            / u64::from(source_px.0)
            / u64::from(cell.1);
        assert!(
            derived_rows > 2 * u64::from(MAX_PLACEMENT_EXTENT),
            "premise: cut"
        );

        // The last two stored rows are the first two rows of the grid.
        let frame = base().with_image(SyntheticImage {
            z_index: 0,
            origin: (0, 0),
            span: (cols, MAX_PLACEMENT_EXTENT),
            rgba: RED,
            source_px,
            mode: ImageSizeMode::ExplicitColumns,
            rows_above_grid: MAX_PLACEMENT_EXTENT - 2,
        });
        let drawn_frame = capture(&frame).expect("capture");

        let drawn: Vec<u32> = (0..u32::try_from(ROWS).unwrap())
            .filter(|&row| row_is_drawn(&drawn_frame, cell, row, cell.0))
            .collect();
        assert_eq!(
            drawn,
            vec![0, 1],
            "the stored rows are drawn and the row below them is not"
        );
    }
}

/// What an extra cursor's colour pair does on screen: the quad the production
/// colour table picks and the text it recolours, read back as pixels of the
/// extra's own cell.
#[cfg(test)]
mod extra_cursor_colour_pixel_tests {
    use freminal_common::buffer_states::multi_cursor::ResolvedExtraCursorColor;
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    use super::super::headless::{CursorPresence, SyntheticFrame};
    use super::PixelFrame;

    const COLS: usize = 20;
    const ROWS: usize = 6;
    /// The extra's cell.
    const CELL: (u16, u16) = (3, 2);
    const TEXT_RGB: (u8, u8, u8) = (255, 0, 51);

    const UNSET: ResolvedExtraCursorColor = ResolvedExtraCursorColor::Unset;
    const SPECIAL: ResolvedExtraCursorColor = ResolvedExtraCursorColor::Special;

    fn rgba((r, g, b): (u8, u8, u8)) -> [u8; 4] {
        [r, g, b, 255]
    }

    /// The captured frame and the pixel rectangle `(x0, y0, w, h)` of the
    /// extra's cell, or `None` when no GL context exists.
    fn capture_extra(
        text: ResolvedExtraCursorColor,
        cursor: ResolvedExtraCursorColor,
        what: &str,
    ) -> Option<(PixelFrame, (u32, u32, u32, u32))> {
        let frame = SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_extra_run(CELL.0, CELL.1, 1)
            .with_extra_colors(text, cursor);
        let captured = super::tests::capture_or_skip(&frame, what)?;
        let cell_w = captured.width / u32::try_from(COLS).unwrap();
        let cell_h = captured.height / u32::try_from(ROWS).unwrap();
        Some((
            captured,
            (
                u32::from(CELL.0) * cell_w,
                u32::from(CELL.1) * cell_h,
                cell_w,
                cell_h,
            ),
        ))
    }

    /// The glyph-free upper quarter of the cell, where only the quad draws.
    fn quad_pixel(captured: &PixelFrame, (x0, y0, w, h): (u32, u32, u32, u32)) -> [u8; 4] {
        captured
            .pixel(x0 + w / 2, y0 + h / 8)
            .expect("pixel inside the frame")
    }

    /// Whether any pixel of the cell is `want` to within antialiasing: the
    /// glyph's solid core blends a few levels short of its exact colour.
    fn cell_has(
        captured: &PixelFrame,
        (x0, y0, w, h): (u32, u32, u32, u32),
        want: [u8; 4],
    ) -> bool {
        let near = |a: u8, b: u8| a.abs_diff(b) <= 6;
        (y0..y0 + h).any(|y| {
            (x0..x0 + w).any(|x| {
                captured
                    .pixel(x, y)
                    .is_some_and(|px| px.iter().zip(want).all(|(&a, b)| near(a, b)))
            })
        })
    }

    /// `40` special: a block in the cell's foreground, text in its background.
    #[test]
    fn special_cursor_colour_is_reverse_video() {
        let Some((captured, cell)) = capture_extra(UNSET, SPECIAL, "extra-reverse-video") else {
            return;
        };
        assert_eq!(
            quad_pixel(&captured, cell),
            rgba(CATPPUCCIN_MOCHA.foreground)
        );
        assert!(
            cell_has(&captured, cell, rgba(CATPPUCCIN_MOCHA.background)),
            "the glyph is drawn in the cell's background"
        );
    }

    /// `30` special with an ordinary `40`: the text takes the cell background.
    #[test]
    fn special_text_colour_over_an_ordinary_cursor_colour() {
        let Some((captured, cell)) = capture_extra(
            SPECIAL,
            ResolvedExtraCursorColor::Rgb(TEXT_RGB.0, TEXT_RGB.1, TEXT_RGB.2),
            "extra-special-text",
        ) else {
            return;
        };
        assert_eq!(quad_pixel(&captured, cell), rgba(TEXT_RGB));
        assert!(cell_has(&captured, cell, rgba(CATPPUCCIN_MOCHA.background)));
    }

    /// `30` as an ordinary colour recolours the text under the block.
    #[test]
    fn ordinary_text_colour_recolours_the_glyph() {
        let Some((captured, cell)) = capture_extra(
            ResolvedExtraCursorColor::Rgb(TEXT_RGB.0, TEXT_RGB.1, TEXT_RGB.2),
            UNSET,
            "extra-text-colour",
        ) else {
            return;
        };
        assert_eq!(quad_pixel(&captured, cell), rgba(CATPPUCCIN_MOCHA.cursor));
        assert!(cell_has(&captured, cell, rgba(TEXT_RGB)));
    }

    /// An unset pair is the main cursor's colour and leaves the text alone.
    #[test]
    fn unset_pair_matches_the_main_cursor_colour() {
        let Some((captured, cell)) = capture_extra(UNSET, UNSET, "extra-unset") else {
            return;
        };
        assert_eq!(quad_pixel(&captured, cell), rgba(CATPPUCCIN_MOCHA.cursor));
        assert!(
            cell_has(&captured, cell, rgba(CATPPUCCIN_MOCHA.foreground)),
            "the glyph keeps its own colour"
        );
    }
}

/// A double-size glyph read back as pixels: it occupies the two-by-two cells
/// of its block, spills into none of the cells around them, and is drawn in
/// both of the block's rows.
#[cfg(test)]
mod text_sizing_block_pixel_tests {
    use super::super::headless::{CursorPresence, SyntheticFrame};
    use super::PixelFrame;

    const COLS: usize = 20;
    const ROWS: usize = 6;
    /// The block's top-left cell; the block covers two columns by two rows.
    const BLOCK: (u32, u32) = (4, 1);

    fn plain() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS).with_cursor(CursorPresence::Hidden)
    }

    /// The pixels that differ between two captures of the same size, as
    /// `(x, y)`.
    fn differing(a: &PixelFrame, b: &PixelFrame) -> Vec<(u32, u32)> {
        let mut out = Vec::new();
        for y in 0..a.height {
            for x in 0..a.width {
                if a.pixel(x, y) != b.pixel(x, y) {
                    out.push((x, y));
                }
            }
        }
        out
    }

    #[test]
    fn a_double_size_glyph_fills_its_block_rows_and_nothing_around_them() {
        let block = plain().with_double_block(4, 1);
        let Some(with) = super::tests::capture_or_skip(&block, "text-sizing-block") else {
            return;
        };
        // The same block with no text: the grid's letters under it are taken
        // out in both, so only the block's own glyph can differ.
        let blank = plain().with_blank_double_block(4, 1);
        let Some(without) = super::tests::capture_or_skip(&blank, "text-sizing-blank") else {
            return;
        };
        let cw = with.width / u32::try_from(COLS).unwrap();
        let ch = with.height / u32::try_from(ROWS).unwrap();
        let changed = differing(&with, &without);
        assert!(!changed.is_empty(), "the block drew something");

        let (left, top) = (BLOCK.0 * cw, BLOCK.1 * ch);
        for &(x, y) in &changed {
            assert!(
                x >= left && x < left + 2 * cw && y >= top && y < top + 2 * ch,
                "pixel ({x}, {y}) changed outside the block ({left}, {top}) {}x{}",
                2 * cw,
                2 * ch
            );
        }
        let in_row = |row: u32| {
            changed
                .iter()
                .filter(|&&(_, y)| y >= (BLOCK.1 + row) * ch && y < (BLOCK.1 + row + 1) * ch)
                .count()
        };
        assert!(in_row(0) > 0, "the top row draws its slice");
        assert!(in_row(1) > 0, "the lower row draws its slice");

        let ys: Vec<u32> = changed.iter().map(|&(_, y)| y).collect();
        let height = ys.iter().max().unwrap() - ys.iter().min().unwrap();
        assert!(
            height > ch,
            "the glyph is taller than one cell: {height} px"
        );
    }
}

/// Backgrounds a program listed as transparent, and the pane base fill, read
/// back as pixels over a simulated panel fill (the theme background at the
/// window opacity, which is what lies under a pane in a window).
///
/// Colours are premultiplied RGBA8, as the framebuffer holds them.
#[cfg(test)]
mod transparent_background_pixel_tests {
    use super::super::headless::{
        CursorPresence, EXPLICIT_BACKGROUND, SyntheticFrame, SyntheticImage,
    };
    use super::tests::capture_over_panel_or_skip;
    use super::{PanelFill, PixelFrame, capture_blended_fill_over_panel};
    use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
    use freminal_common::colors::{
        ColorPalette, DynamicColorOverrides, ResolvedColors, TransparentBackgroundColor,
        TransparentBackgroundColors, TransparentColorIndex, TransparentOpacity, UnitOpacity,
    };
    use freminal_common::themes::CATPPUCCIN_MOCHA;

    const COLS: usize = 20;
    const ROWS: usize = 6;
    const CELL: (usize, usize) = (3, 2);
    const WINDOW_PERCENT: u8 = 50;
    const BELOW_BACKGROUND: i32 = i32::MIN;
    const FILL: [u8; 3] = [10, 200, 30];

    fn theme_panel(opacity_percent: u8) -> PanelFill {
        PanelFill {
            rgb: CATPPUCCIN_MOCHA.background,
            opacity_percent,
        }
    }

    fn frame_at(opacity_percent: u8) -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_opacity_percent(opacity_percent)
    }

    fn explicit_rgb() -> (u8, u8, u8) {
        ResolvedColors::resolve(
            &CATPPUCCIN_MOCHA,
            &ColorPalette::default(),
            &DynamicColorOverrides::default(),
        )
        .rgb(EXPLICIT_BACKGROUND)
    }

    /// `rgb` listed in slot 1 at `opacity`.
    fn listing(rgb: (u8, u8, u8), opacity: TransparentOpacity) -> TransparentBackgroundColors {
        TransparentBackgroundColors::empty().with(
            TransparentColorIndex::new(1).unwrap(),
            Some(TransparentBackgroundColor { rgb, opacity }),
        )
    }

    fn fixed(percent: u8) -> TransparentOpacity {
        TransparentOpacity::Fixed(UnitOpacity::new(f32::from(percent) / 100.0).unwrap())
    }

    /// A frame with the explicit-background cell at [`CELL`], whose colour is
    /// listed at `opacity`, at `window_percent`.
    fn listed_cell_frame(window_percent: u8, opacity: TransparentOpacity) -> SyntheticFrame {
        frame_at(window_percent)
            .with_explicit_background_cell(CELL.0, CELL.1)
            .with_transparent_colors(listing(explicit_rgb(), opacity))
    }

    fn pixel_at(captured: &PixelFrame, (col, row): (usize, usize)) -> [u8; 4] {
        let x = u32::try_from(col).unwrap() * (captured.width / u32::try_from(COLS).unwrap());
        let y = u32::try_from(row).unwrap() * (captured.height / u32::try_from(ROWS).unwrap());
        captured.pixel(x, y).expect("pixel inside the frame")
    }

    /// The premultiplied RGBA8 of `rgb` at `percent` over a transparent
    /// framebuffer.
    fn translucent_at(percent: u8, (r, g, b): (u8, u8, u8)) -> [u8; 4] {
        let scale = |c: u8| u8::try_from((u32::from(c) * u32::from(percent) + 50) / 100).unwrap();
        [
            scale(r),
            scale(g),
            scale(b),
            u8::try_from((255 * u32::from(percent) + 50) / 100).unwrap(),
        ]
    }

    /// `src` composited over `dst`, both premultiplied, in the blend state a
    /// pane is drawn in: `ONE, ONE_MINUS_SRC_ALPHA` for the colour and
    /// `ONE_MINUS_DST_ALPHA, ONE` for the alpha.
    fn over(src: [u8; 4], dst: [u8; 4]) -> [u8; 4] {
        let mix = |s: u8, d: u8, keep: u8| {
            u8::try_from((u32::from(s) * 255 + u32::from(d) * u32::from(keep) + 127) / 255).unwrap()
        };
        let keep = 255 - src[3];
        [
            mix(src[0], dst[0], keep),
            mix(src[1], dst[1], keep),
            mix(src[2], dst[2], keep),
            u8::try_from(
                (u32::from(src[3]) * u32::from(255 - dst[3]) + u32::from(dst[3]) * 255 + 127) / 255,
            )
            .unwrap(),
        ]
    }

    /// The pixel a translucent fill of `rgb` gave **before** the fill was
    /// drawn with blending off: composited over the panel, so the theme
    /// showed through in proportion to the fill's transparency.
    fn blended_over_panel(percent: u8, rgb: (u8, u8, u8)) -> [u8; 4] {
        over(
            translucent_at(percent, rgb),
            translucent_at(percent, CATPPUCCIN_MOCHA.background),
        )
    }

    fn assert_close(actual: [u8; 4], expected: [u8; 4], what: &str) {
        let close = actual
            .iter()
            .zip(expected)
            .all(|(&a, e)| a.abs_diff(e) <= 1);
        assert!(close, "{what}: expected {expected:?} (+-1), got {actual:?}");
    }

    #[test]
    fn a_listed_colour_more_transparent_than_the_window_reads_back_at_its_alpha() {
        let f = listed_cell_frame(WINDOW_PERCENT, fixed(20));
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "listed-more")
        else {
            return;
        };

        assert_close(
            pixel_at(&captured, CELL),
            translucent_at(20, explicit_rgb()),
            "the cell shows its listed 20% alone, not blended over the 50% panel",
        );
    }

    #[test]
    fn a_listed_colour_less_transparent_than_the_window_reads_back_at_its_alpha() {
        let f = listed_cell_frame(WINDOW_PERCENT, fixed(80));
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "listed-less")
        else {
            return;
        };

        assert_close(
            pixel_at(&captured, CELL),
            translucent_at(80, explicit_rgb()),
            "the cell shows its listed 80%",
        );
    }

    #[test]
    fn a_listed_colour_following_the_window_reads_back_at_the_window_opacity() {
        let f = listed_cell_frame(WINDOW_PERCENT, TransparentOpacity::Window);
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "listed-window")
        else {
            return;
        };

        assert_close(
            pixel_at(&captured, CELL),
            translucent_at(WINDOW_PERCENT, explicit_rgb()),
            "a window-following cell is the window's opacity",
        );
    }

    #[test]
    fn a_faint_listed_colour_reads_back_at_half_its_alpha() {
        let f = listed_cell_frame(WINDOW_PERCENT, fixed(80)).with_faint_cell(CELL.0, CELL.1);
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "listed-faint")
        else {
            return;
        };

        assert_close(
            pixel_at(&captured, CELL),
            translucent_at(40, explicit_rgb()),
            "a faint cell is drawn at half the listed opacity",
        );
    }

    /// The listed range is drawn from a non-zero instance offset: an opaque
    /// non-default cell comes first in the buffer, and both it and the listed
    /// cell after it read back correctly. A listed range read from offset zero
    /// would draw the opaque cell's instance at the listed alpha, or the listed
    /// cell from the opaque one.
    #[test]
    fn a_listed_cell_after_an_opaque_cell_is_drawn_from_its_own_offset() {
        const OPAQUE_CELL: (usize, usize) = (1, 1);
        let f = listed_cell_frame(WINDOW_PERCENT, fixed(20))
            .with_reversed_cell(OPAQUE_CELL.0, OPAQUE_CELL.1);
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "listed-offset")
        else {
            return;
        };

        let (r, g, b) = CATPPUCCIN_MOCHA.foreground;
        assert_eq!(
            pixel_at(&captured, OPAQUE_CELL),
            [r, g, b, 255],
            "the opaque cell ahead of the listed range is exact"
        );
        assert_close(
            pixel_at(&captured, CELL),
            translucent_at(20, explicit_rgb()),
            "the listed cell is at its listed opacity",
        );
    }

    /// Listing a colour no cell has changes nothing: an explicit background
    /// that is not the listed colour stays opaque.
    #[test]
    fn an_explicit_background_stays_opaque_when_another_colour_is_listed() {
        let other = (1, 2, 3);
        let f = frame_at(WINDOW_PERCENT)
            .with_explicit_background_cell(CELL.0, CELL.1)
            .with_transparent_colors(listing(other, fixed(20)));
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "unlisted")
        else {
            return;
        };

        let (r, g, b) = explicit_rgb();
        assert_eq!(pixel_at(&captured, CELL), [r, g, b, 255]);
    }

    #[test]
    fn at_full_window_opacity_a_listed_colour_is_drawn_exactly_as_if_unlisted() {
        let listed = listed_cell_frame(100, fixed(20));
        let unlisted = frame_at(100).with_explicit_background_cell(CELL.0, CELL.1);
        let Some(with) = capture_over_panel_or_skip(&listed, theme_panel(100), "listed-opaque")
        else {
            return;
        };
        let Some(without) =
            capture_over_panel_or_skip(&unlisted, theme_panel(100), "unlisted-opaque")
        else {
            return;
        };

        let (r, g, b) = explicit_rgb();
        assert_eq!(pixel_at(&with, CELL), [r, g, b, 255]);
        assert_eq!(with.differing_pixels(&without, 0), Some(0));
    }

    #[test]
    fn a_listed_colour_over_an_image_below_the_backgrounds_blends_over_it() {
        // A green image under the cell: the listed cell composites over it
        // instead of replacing it.
        let image = SyntheticImage::stretched(BELOW_BACKGROUND, CELL, (1, 1), [0, 255, 0, 255]);
        let f = listed_cell_frame(WINDOW_PERCENT, fixed(40)).with_image(image);
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "listed-image")
        else {
            return;
        };

        assert_close(
            pixel_at(&captured, CELL),
            over(translucent_at(40, explicit_rgb()), [0, 255, 0, 255]),
            "the listed cell is composited over the image",
        );
    }

    /// The choice between replacing and blending is per pane: with an image
    /// below the backgrounds anywhere in the pane, a listed cell the image does
    /// not cover still composites over what lies beneath it.
    #[test]
    fn uncovered_listed_cells_blend_while_a_below_background_image_is_in_the_pane() {
        // The image sits well away from CELL, so nothing covers the listed cell.
        let image = SyntheticImage::stretched(BELOW_BACKGROUND, (15, 4), (1, 1), [0, 255, 0, 255]);
        let with_image = listed_cell_frame(WINDOW_PERCENT, fixed(40)).with_image(image);
        let without_image = listed_cell_frame(WINDOW_PERCENT, fixed(40));
        let Some(with) =
            capture_over_panel_or_skip(&with_image, theme_panel(WINDOW_PERCENT), "uncovered-image")
        else {
            return;
        };
        let Some(without) = capture_over_panel_or_skip(
            &without_image,
            theme_panel(WINDOW_PERCENT),
            "uncovered-no-image",
        ) else {
            return;
        };

        let listed = translucent_at(40, explicit_rgb());
        let beneath = translucent_at(WINDOW_PERCENT, CATPPUCCIN_MOCHA.background);
        assert_close(
            pixel_at(&without, CELL),
            listed,
            "with no image in the pane the listed cell replaces and shows exactly 40%",
        );
        let blended = over(listed, beneath);
        assert_close(
            pixel_at(&with, CELL),
            blended,
            "with an image in the pane the uncovered listed cell composites over the base",
        );
        assert_ne!(
            pixel_at(&with, CELL),
            pixel_at(&without, CELL),
            "the image's presence changes how the listed cell is drawn"
        );
    }

    #[test]
    fn an_unchanged_translucent_pane_leaves_the_panel_fill_untouched() {
        let f = frame_at(WINDOW_PERCENT);
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "unchanged")
        else {
            return;
        };

        assert_eq!(
            pixel_at(&captured, (0, 0)),
            translucent_at(WINDOW_PERCENT, CATPPUCCIN_MOCHA.background),
            "a pane with no override draws nothing over the panel"
        );
    }

    #[test]
    fn a_listed_default_background_is_filled_at_its_listed_opacity_without_theme_bleed() {
        let f = frame_at(WINDOW_PERCENT)
            .with_transparent_colors(listing(CATPPUCCIN_MOCHA.background, fixed(30)));
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "listed-default")
        else {
            return;
        };

        assert_close(
            pixel_at(&captured, (0, 0)),
            translucent_at(30, CATPPUCCIN_MOCHA.background),
            "the default background shows its listed 30%, not blended over the 50% panel",
        );
    }

    /// The before-and-after of drawing the base fill with blending off, for a
    /// fill of `rgb`. `old` is a quad of the fill drawn on the GPU with
    /// blending ON over the panel (what the fill did before); `new` is the
    /// real draw path.
    fn assert_fill_has_no_theme_bleed(old: &PixelFrame, new: &PixelFrame, rgb: (u8, u8, u8)) {
        let (old, new) = (pixel_at(old, (0, 0)), pixel_at(new, (0, 0)));

        // The expected old result is c*a + theme*a*(1-a), alpha a*(2-a): the
        // theme bleeds through. Integer arithmetic at the window's percentage
        // keeps the formula free of float casts.
        let p = u32::from(WINDOW_PERCENT);
        let model = |c: u8, t: u8| {
            let value = (u32::from(c) * p * 100 + u32::from(t) * p * (100 - p) + 5000) / 10_000;
            u8::try_from(value).unwrap()
        };
        // The blended alpha is a*(2-a), as a percentage of 255.
        let alpha = u8::try_from((255 * (10_000 - (100 - p) * (100 - p)) + 5000) / 10_000).unwrap();
        let (r, g, b) = rgb;
        let (tr, tg, tb) = CATPPUCCIN_MOCHA.background;
        assert_close(
            old,
            [model(r, tr), model(g, tg), model(b, tb), alpha],
            "the blended GPU draw is c*a + theme*a*(1-a), alpha a*(2-a)",
        );
        assert_close(
            new,
            translucent_at(WINDOW_PERCENT, rgb),
            "the real fill shows its colour at exactly its opacity: c*a, alpha a",
        );
        assert_ne!(new, old, "the bleed is gone");
    }

    /// Both draws of a fill of `rgb` for `new_frame`, over the theme panel.
    fn assert_real_fill_replaces_the_blended_one(
        new_frame: &SyntheticFrame,
        rgb: (u8, u8, u8),
        what: &str,
    ) {
        let panel = theme_panel(WINDOW_PERCENT);
        let Some(new) = capture_over_panel_or_skip(new_frame, panel, what) else {
            return;
        };
        let old = capture_blended_fill_over_panel(new_frame, panel, rgb, WINDOW_PERCENT)
            .expect("blended fill capture");
        assert_fill_has_no_theme_bleed(&old, &new, rgb);
    }

    #[test]
    fn the_osc_11_fill_shows_no_theme_bleed_below_full_opacity() {
        let f = frame_at(WINDOW_PERCENT).with_base_fill(Some(FILL));
        assert_real_fill_replaces_the_blended_one(&f, <(u8, u8, u8)>::from(FILL), "osc11-bleed");
    }

    #[test]
    fn the_decscnm_fill_shows_no_theme_bleed_below_full_opacity() {
        let f = frame_at(WINDOW_PERCENT).with_screen_inversion(ScreenInversion::Reversed);
        assert_real_fill_replaces_the_blended_one(&f, CATPPUCCIN_MOCHA.foreground, "decscnm-bleed");
    }

    #[test]
    fn an_image_over_the_base_fill_sees_no_theme_in_it() {
        // A half-transparent image over the cell, drawn over the base fill.
        let image = SyntheticImage::stretched(BELOW_BACKGROUND, CELL, (1, 1), [255, 0, 0, 128]);
        let f = frame_at(WINDOW_PERCENT)
            .with_base_fill(Some(FILL))
            .with_image(image);
        let Some(captured) =
            capture_over_panel_or_skip(&f, theme_panel(WINDOW_PERCENT), "fill-image")
        else {
            return;
        };

        let fill = <(u8, u8, u8)>::from(FILL);
        assert_close(
            pixel_at(&captured, CELL),
            over([128, 0, 0, 128], translucent_at(WINDOW_PERCENT, fill)),
            "the image composites over the fill alone",
        );
        let with_theme = over([128, 0, 0, 128], blended_over_panel(WINDOW_PERCENT, fill));
        assert_ne!(
            pixel_at(&captured, CELL),
            with_theme,
            "none of the panel's theme colour is in the result"
        );
    }

    #[test]
    fn an_opaque_osc_11_fill_matches_the_old_blended_result() {
        // Source alpha 1 makes ONE_MINUS_SRC_ALPHA zero, so replacing and
        // blending agree.
        let f = frame_at(100).with_base_fill(Some(FILL));
        let Some(captured) = capture_over_panel_or_skip(&f, theme_panel(100), "osc11-opaque")
        else {
            return;
        };

        let fill = [FILL[0], FILL[1], FILL[2], 255];
        let old = over(fill, translucent_at(100, CATPPUCCIN_MOCHA.background));
        assert_eq!(old, fill, "premise: blending an opaque fill is the fill");
        assert_eq!(pixel_at(&captured, (0, 0)), old);
    }
}

/// Placement of the decoration attributes read back as pixels: which part of
/// its cell each one inks.
///
/// The grid's letters are the foreground ink; every decoration is measured as
/// the pixels it adds to an undecorated capture of the same frame, or (for
/// the half-size scripts, which replace the glyph) as the ink inside the
/// cell. Bounds carry a stroke or two of slack rather than exact pixels, so a
/// change of font rasteriser does not break them.
#[cfg(test)]
mod decoration_pixel_tests {
    use super::super::headless::{CursorPresence, SyntheticFrame};
    use super::PixelFrame;
    use freminal_common::buffer_states::fonts::{
        FontDecorationFlags, Framing, IdeogramStress, Overline, Subscript, Superscript,
    };

    const COLS: usize = 12;
    const ROWS: usize = 6;
    /// The first cell of every decorated run.
    const CELL: (usize, usize) = (4, 2);

    /// The frame under test. The opacity is just under 100 because the harness
    /// leaves blending off at exactly 100, and a glyph quad would then
    /// overwrite the decorations under it with its transparent texels, which a
    /// real, blended draw never does.
    fn plain() -> SyntheticFrame {
        SyntheticFrame::new(COLS, ROWS)
            .with_cursor(CursorPresence::Hidden)
            .with_opacity_percent(99)
    }

    /// A cell's pixel box: `(left, top, width, height)`.
    type CellBox = (u32, u32, u32, u32);

    fn cell_box(frame: &PixelFrame, (col, row): (usize, usize), cells: usize) -> CellBox {
        let cw = frame.width / u32::try_from(COLS).unwrap();
        let ch = frame.height / u32::try_from(ROWS).unwrap();
        (
            u32::try_from(col).unwrap() * cw,
            u32::try_from(row).unwrap() * ch,
            u32::try_from(cells).unwrap() * cw,
            ch,
        )
    }

    /// The inclusive bounding box `(x0, y0, x1, y1)` of the pixels inside
    /// `area` that `is_ink` accepts, or `None` if there are none.
    fn bounds(
        (left, top, w, h): CellBox,
        is_ink: impl Fn(u32, u32) -> bool,
    ) -> Option<(u32, u32, u32, u32)> {
        let mut found: Option<(u32, u32, u32, u32)> = None;
        for y in top..top + h {
            for x in left..left + w {
                if is_ink(x, y) {
                    found = Some(match found {
                        None => (x, y, x, y),
                        Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
                    });
                }
            }
        }
        found
    }

    /// Ink of `decorated` inside `area` that the same pixel of `bare` lacks.
    fn added(
        decorated: &PixelFrame,
        bare: &PixelFrame,
        area: CellBox,
    ) -> Option<(u32, u32, u32, u32)> {
        bounds(area, |x, y| decorated.pixel(x, y) != bare.pixel(x, y))
    }

    /// Ink of `frame` inside `area`: anything but the cell background.
    fn ink(frame: &PixelFrame, area: CellBox) -> Option<(u32, u32, u32, u32)> {
        let background = frame.pixel(0, 0);
        bounds(area, |x, y| frame.pixel(x, y) != background)
    }

    fn decorated(flags: FontDecorationFlags, cells: usize) -> Option<(PixelFrame, PixelFrame)> {
        let bare = super::tests::capture_or_skip(&plain(), "decoration-bare")?;
        let with = super::tests::capture_or_skip(
            &plain().with_decorated_run(CELL.0, CELL.1, cells, flags),
            "decoration-run",
        )?;
        Some((bare, with))
    }

    fn script(flags: impl FnOnce(&mut FontDecorationFlags)) -> FontDecorationFlags {
        let mut set = FontDecorationFlags::empty();
        flags(&mut set);
        set
    }

    /// A one-cell run's capture and its cell, or `None` with no GL context.
    fn one_cell(flags: FontDecorationFlags) -> Option<(PixelFrame, PixelFrame, CellBox)> {
        let (bare, with) = decorated(flags, 1)?;
        let area = cell_box(&with, CELL, 1);
        Some((bare, with, area))
    }

    /// Superscript is a half-size glyph in the top half of its cell, at the
    /// cell's left; it replaces the full-size glyph, so every ink pixel of the
    /// cell is measured.
    #[test]
    fn superscript_ink_lies_in_the_top_left_of_its_cell() {
        let Some((bare, with, area)) = one_cell(script(|f| f.set_superscript(Superscript::On)))
        else {
            return;
        };
        let (left, top, w, h) = area;
        let (x0, y0, x1, y1) = ink(&with, area).expect("the glyph is drawn");
        assert!(
            y1 < top + h / 2,
            "ink ends in the top half: {y1} of {top}+{h}"
        );
        assert!(
            x0 <= left + 1,
            "ink starts at the cell's left: {x0} of {left}"
        );
        assert!(
            x1 < left + w / 2 + 1,
            "a half-width glyph: {x1} of {left}+{w}"
        );
        assert!(y0 >= top, "ink stays inside the cell");
        let full = ink(&bare, area).expect("the plain glyph is drawn");
        assert!(
            full.3 > top + h / 2,
            "premise: the plain glyph reaches the lower half"
        );
    }

    /// Subscript is the mirror: the bottom half of the cell, at the left.
    #[test]
    fn subscript_ink_lies_in_the_bottom_left_of_its_cell() {
        let Some((_, with, area)) = one_cell(script(|f| f.set_subscript(Subscript::On))) else {
            return;
        };
        let (left, top, w, h) = area;
        let (x0, y0, x1, y1) = ink(&with, area).expect("the glyph is drawn");
        assert!(
            y0 >= top + h / 2,
            "ink starts in the bottom half: {y0} of {top}+{h}"
        );
        assert!(y1 < top + h, "ink stays inside the cell");
        assert!(
            x0 <= left + 1,
            "ink starts at the cell's left: {x0} of {left}"
        );
        assert!(
            x1 < left + w / 2 + 1,
            "a half-width glyph: {x1} of {left}+{w}"
        );
    }

    /// Both together centre a half-size glyph in the cell.
    #[test]
    fn superscript_with_subscript_is_centred_vertically() {
        let both = script(|f| {
            f.set_superscript(Superscript::On);
            f.set_subscript(Subscript::On);
        });
        let Some((_, with, area)) = one_cell(both) else {
            return;
        };
        let (_, top, _, h) = area;
        let (_, y0, _, y1) = ink(&with, area).expect("the glyph is drawn");
        assert!(y0 > top, "clear of the top edge: {y0}");
        assert!(y1 < top + h - 1, "clear of the bottom edge: {y1}");
        let middle = y0.midpoint(y1);
        assert!(
            middle.abs_diff(top + h / 2) <= h / 6,
            "centred on the cell's middle: {middle} of {top}+{h}"
        );
    }

    /// The overline is a stroke-thick line along the top of the cell box
    /// across its whole width, and adds nothing below the top stroke rows.
    #[test]
    fn overline_ink_is_the_top_stroke_rows_across_the_cell() {
        let Some((bare, with, area)) = one_cell(script(|f| f.set_overline(Overline::On))) else {
            return;
        };
        let (left, top, w, h) = area;
        let (x0, y0, x1, y1) = added(&with, &bare, area).expect("the overline is drawn");
        assert_eq!(y0, top, "starts at the top of the cell box");
        assert!(y1 < top + h / 5, "no thicker than a stroke or two: {y1}");
        assert_eq!((x0, x1), (left, left + w - 1), "spans the full cell width");
    }

    /// A framed run is one rectangle: its outer edges are inked at the run's
    /// ends, and there is no side stroke between two adjacent framed cells.
    #[test]
    fn a_framed_run_has_sides_only_at_its_ends() {
        let framed = script(|f| f.set_framing(Framing::Framed));
        let Some((bare, with)) = decorated(framed, 3) else {
            return;
        };
        let area = cell_box(&with, CELL, 3);
        let (left, top, w, h) = area;
        let right = left + w - 1;
        let is_added = |x: u32, y: u32| with.pixel(x, y) != bare.pixel(x, y);
        let mid = top + h / 2;
        for y in mid - 2..=mid + 2 {
            assert!(is_added(left, y), "left edge inked at row {y}");
            assert!(is_added(right, y), "right edge inked at row {y}");
            // The two joins between the three cells.
            for join in [left + w / 3, left + 2 * w / 3] {
                for x in join - 1..=join {
                    assert!(
                        !is_added(x, y),
                        "no side stroke at ({x}, {y}) between cells"
                    );
                }
            }
        }
        for x in left..=right {
            assert!(is_added(x, top), "top edge inked at column {x}");
            assert!(is_added(x, top + h - 1), "bottom edge inked at column {x}");
        }
    }

    /// An encircled cell has an ellipse inside it: inked at the left and
    /// right at its mid-height, empty at the centre.
    #[test]
    fn an_encircled_cell_is_inked_at_the_sides_and_empty_in_the_middle() {
        let Some((bare, with, area)) = one_cell(script(|f| f.set_framing(Framing::Encircled)))
        else {
            return;
        };
        let (left, top, w, h) = area;
        let (x0, y0, x1, y1) = added(&with, &bare, area).expect("the ellipse is drawn");
        assert!(
            x0 <= left + 1 && x1 >= left + w - 2,
            "reaches both sides: {x0}..{x1}"
        );
        assert!(
            y0 < top + h / 3 && y1 > top + h / 2,
            "spans the cell's height: {y0}..{y1}"
        );
        let is_added = |x: u32, y: u32| with.pixel(x, y) != bare.pixel(x, y);
        let mid = y0.midpoint(y1);
        assert!(
            (mid - 2..=mid + 2).any(|y| is_added(x0, y) || is_added(x0 + 1, y)),
            "left side inked at mid-height"
        );
        assert!(
            (mid - 2..=mid + 2).any(|y| is_added(x1, y) || is_added(x1 - 1, y)),
            "right side inked at mid-height"
        );
        for y in mid - 2..=mid + 2 {
            for x in left + w / 2 - 1..=left + w / 2 {
                assert!(!is_added(x, y), "the centre ({x}, {y}) is empty");
            }
        }
    }

    /// The stress mark is a small dot centred over the character, inside the
    /// top of the cell.
    #[test]
    fn a_stress_dot_is_centred_near_the_top_of_its_cell() {
        let Some((bare, with, area)) =
            one_cell(script(|f| f.set_ideogram_stress(IdeogramStress::Marked)))
        else {
            return;
        };
        let (left, top, w, h) = area;
        let (x0, y0, x1, y1) = added(&with, &bare, area).expect("the dot is drawn");
        assert!(y1 < top + h / 4, "inside the top of the cell: {y1}");
        assert!(y0 > top, "one stroke below the top edge: {y0}");
        assert!(
            x1 - x0 < w / 2 && y1 - y0 < h / 4,
            "small: {x0}..{x1} x {y0}..{y1}"
        );
        let centre = x0.midpoint(x1);
        assert!(
            centre.abs_diff(left + w / 2) <= 1,
            "centred horizontally: {centre} of {left}+{w}"
        );
    }
}
