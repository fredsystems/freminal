// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! GL shader programs, vertex buffers, and draw calls for the terminal renderer.
//!
//! [`TerminalRenderer`] owns all GPU state for the custom terminal rendering
//! pipeline: six shader programs (decoration, instanced background, foreground,
//! image, background image, post-processing), VAOs, double-buffered VBOs, the
//! atlas GL texture, an optional background image texture, and an optional
//! offscreen FBO for custom post-processing shaders.
//!
//! Rendering is triggered via egui's [`egui_glow::CallbackFn`] mechanism.
//! The CPU-side instance/vertex builders live in [`super::vertex`] and are pure
//! functions that are fully testable without a GL context.

use std::borrow::Cow;
use std::sync::Arc;

use conv2::{ApproxFrom, ConvUtil, ValueFrom};
use tracing::{debug, error};

use super::super::atlas::GlyphAtlas;
use super::errors::{BufferAllocError, GpuInitError, ShaderCompileError, TextureUploadError};
use super::gl_facade::Gl;
use super::gl_init_state::GlInitState;
use super::image_geometry::{ImageDrawEntry, ImageLayerRanges};
use super::image_palette::{ImagePalette, ImagePaletteGeneration, resolve_indexed};
use super::retire::GlRetireQueue;
use super::shaders::{
    BG_IMG_FRAG_SRC, BG_IMG_VERT_SRC, BG_INST_FRAG_SRC, BG_INST_VERT_SRC, DECO_FRAG_SRC,
    DECO_VERT_SRC, FG_FRAG_SRC, FG_VERT_SRC, IMG_FRAG_SRC, IMG_VERT_SRC, POST_PASSTHROUGH_FRAG_SRC,
    POST_VERT_SRC,
};
use super::vertex::{
    BG_INSTANCE_FLOATS, DECO_VERTEX_FLOATS, FG_INSTANCE_FLOATS, IMG_VERTEX_FLOATS,
    ListedBackgrounds, VERTS_PER_QUAD, extract_atlas_rect, pane_base_color, quad_vertices,
};
use freminal_common::buffer_states::buffer_type::BufferType;
use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
use freminal_common::colors::ResolvedColors;
use freminal_terminal_emulator::snapshot::ImageKey;
use freminal_terminal_emulator::{ImagePixelFormat, InlineImage};

// Real per-buffer upload-byte attribution, feature-gated the
// same way `gui::renderer::profiling` itself is -- see `DrawUploadCounts`'s
// doc for why the draw methods' return type is aliased rather than
// unconditionally naming `UploadByteCounts`.
#[cfg(feature = "frame-profiling")]
use super::profiling::UploadByteCounts;

// The per-pane asynchronous GPU timing adapter, feature-gated
// the same way `gui::renderer::gpu_profiling` itself is.
#[cfg(feature = "gpu-profiling")]
use super::gpu_profiling::{GpuTimingReport, PaneGpuTimingProfile};

/// The per-callback upload-byte measurement [`TerminalRenderer::draw_with_verts`]
/// and [`TerminalRenderer::draw_with_cursor_only_update`] return.
///
/// Aliased to `()` in a default build so neither draw method's signature,
/// nor any call site, ever names a type from the `frame-profiling`-only
/// `profiling` module when the feature is disabled -- matching the
/// "entirely absent from a default build" invariant for
/// everything `renderer::profiling` defines. The two draw methods share a
/// single function body regardless of this alias (no cfg'd duplicate
/// definitions): every statement that produces a byte count too is itself
/// `#[cfg(feature = "frame-profiling")]`-gated at the call site, mirroring
/// the `not(feature = "frame-profiling")` arm that simply discards it, so
/// default builds compute nothing extra and bind no unused bindings.
#[cfg(feature = "frame-profiling")]
type DrawUploadCounts = UploadByteCounts;
#[cfg(not(feature = "frame-profiling"))]
type DrawUploadCounts = ();

/// The window's fill: what lies beneath every pane of a window, as its
/// chrome painted it. It follows the window's theme, which a pane's own theme
/// need not match.
///
/// It has no default: whoever shows a pane states what is behind it, because
/// a pane that assumes the window matches it paints the wrong background.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowFill {
    /// The fill's colour: the background of the theme the chrome is drawn in.
    pub color: (u8, u8, u8),
    /// The window's background opacity in `0.0..=1.0`.
    pub opacity: f32,
}

/// What a pane draws *underneath* its cells, bundled so the two draw
/// entry points take one value instead of growing a positional parameter
/// per background concern.
///
/// `DefaultBackground` cells emit no instance, so a pane's visible default
/// colour is whatever lies beneath it: the window clear and the egui panel
/// fill, both of which follow the *window's theme* ([`WindowFill`]). A pane
/// may have another default background (its own theme, or an OSC 11
/// override) without the window changing, so the pane must paint that
/// colour itself, as a base fill that every later layer (background image,
/// cell backgrounds, decorations, glyphs) draws over.
///
/// DECSCNM is the same mechanism: the pane's effective default
/// background becomes the resolved foreground, so the fill is that colour and
/// the sub-cell remainder strip is reversed together with the cells, at every
/// opacity.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaneBackground {
    /// The opacity of [`Self::base_fill`] in `0.0..=1.0`: the
    /// `background_opacity` config value, or the opacity a program listed for
    /// the pane's default background colour. Applied to the fill only:
    /// default-background cells emit no instance, so the fill (or the panel
    /// beneath, when there is none) is what shows for them, and every other
    /// cell background is drawn over it, which also means nothing composites
    /// twice.
    pub opacity: f32,
    /// The base fill (the pane's effective default background when it is
    /// not the colour beneath the pane: the pane's own theme, an OSC 11
    /// override, or the foreground under DECSCNM) as `[r, g, b]` channels
    /// normalised to `0.0..=1.0`, or `None` when it is that colour (the
    /// common case, in which **no GL call at all** is made for it).
    pub base_fill: Option<[f32; 3]>,
}

impl PaneBackground {
    /// The base fill a pane needs, given the colour beneath it (the window
    /// fill's), the pane's resolved colours (theme values or OSC 10/11
    /// overrides) and whether DECSCNM is reversing the screen.
    ///
    /// The fill is the pane's *effective default background*: the resolved
    /// background in normal video, the resolved foreground under DECSCNM. It
    /// covers the whole `terminal_rect`, so the sub-cell remainder strip is
    /// inverted along with the cells, at every opacity (the opacity itself is
    /// applied when the fill is drawn, see [`PaneBackground::opacity`]). It
    /// must agree with the cell-background skip rule in `vertex.rs`, which
    /// skips exactly the cells whose effective background is this colour;
    /// both therefore read `pane_base_color`.
    ///
    /// `Some` exactly when that colour differs from the one beneath: an
    /// effective default that happens to equal it draws nothing, because the
    /// colour underneath is already right and the draw would only add a
    /// full-viewport quad's worth of fill rate.
    #[must_use]
    pub fn base_fill_for(
        beneath: (u8, u8, u8),
        resolved: &ResolvedColors,
        screen_inversion: ScreenInversion,
    ) -> Option<[f32; 3]> {
        let effective_background = resolved.rgb(pane_base_color(screen_inversion));
        if beneath == effective_background {
            return None;
        }
        Some(Self::fill_channels(effective_background.into()))
    }

    /// What a pane draws under its cells, given the window's background
    /// opacity and the colours a program listed as transparent.
    ///
    /// When the pane's effective default background is listed (and the
    /// listed-colour gate is on), the base fill carries the **listed**
    /// opacity, not the window's multiplied by it. The fill is then needed
    /// whenever its colour or its opacity differs from what the panel beneath
    /// already shows (`beneath` at the window opacity), so a listed default
    /// background of that colour still draws.
    ///
    /// With the gate off this is exactly [`Self::base_fill_for`] at the window
    /// opacity.
    #[must_use]
    pub fn resolve(
        beneath: (u8, u8, u8),
        resolved: &ResolvedColors,
        screen_inversion: ScreenInversion,
        window_opacity: f32,
        listed: ListedBackgrounds<'_>,
    ) -> Self {
        Self::for_effective_background(
            beneath,
            resolved.rgb(pane_base_color(screen_inversion)),
            window_opacity,
            listed,
        )
    }

    /// [`Self::resolve`] for a pane whose effective default background is
    /// already known.
    #[must_use]
    pub fn for_effective_background(
        beneath: (u8, u8, u8),
        effective_background: (u8, u8, u8),
        window_opacity: f32,
        listed: ListedBackgrounds<'_>,
    ) -> Self {
        let opacity = listed
            .alpha_for(effective_background)
            .unwrap_or(window_opacity);
        let differs_from_panel =
            beneath != effective_background || opacity.to_bits() != window_opacity.to_bits();
        let base_fill =
            differs_from_panel.then(|| Self::fill_channels(effective_background.into()));
        Self { opacity, base_fill }
    }

    /// 8-bit `[r, g, b]` channels as the normalised `[r, g, b]`
    /// [`Self::base_fill`] carries, in `0.0..=1.0`.
    #[must_use]
    pub(super) fn fill_channels([r, g, b]: [u8; 3]) -> [f32; 3] {
        [
            f32::from(r) / 255.0,
            f32::from(g) / 255.0,
            f32::from(b) / 255.0,
        ]
    }
}

/// The images a frame draws: the snapshot's own shared images, which are never
/// changed here, and the frame each animated one is showing.
#[derive(Debug, Clone, Copy)]
pub struct SceneImages<'a> {
    /// The images visible in the snapshot, keyed by image id.
    pub snap_images: &'a std::collections::HashMap<u64, Arc<InlineImage>>,
    /// For an animated image, the pixel buffer of the frame the GUI's playback
    /// clock selected, by image id. An image with no entry shows its own
    /// `pixels`. This is how the selected frame reaches the texture upload
    /// without the shared image being altered.
    pub selected_pixels: &'a std::collections::HashMap<u64, Arc<[u8]>>,
}

/// Everything one full pane draw reads that is not a GL handle: the
/// pre-built vertex buffers, the images and the colours they resolve
/// through, the viewport and cell geometry, and the background settings.
///
/// Borrowed for the duration of a single [`TerminalRenderer::draw_with_verts`]
/// call, so a new per-frame input is one field here rather than another
/// positional parameter on the draw entry point and on each of its callers.
/// The GL context, the glyph atlas and the framebuffer to restore stay
/// separate parameters: they are the renderer's collaborators, not frame
/// data.
#[derive(Debug, Clone, Copy)]
pub struct FrameDrawInputs<'a> {
    /// Cell-background instance data (one instance per painted cell run).
    pub bg_instances: &'a [f32],
    /// How many floats at the end of `bg_instances` are cells drawn with a
    /// listed transparent opacity (see
    /// [`super::vertex::BackgroundBuild::listed_floats`]); `0` when none are.
    pub listed_bg_floats: usize,
    /// Decoration vertices: underline, strikethrough, search, hover,
    /// selection and cursor quads.
    pub deco_verts: &'a [f32],
    /// Foreground glyph instance data.
    pub fg_instances: &'a [f32],
    /// Inline-image quad vertices.
    pub image_verts: &'a [f32],
    /// The per-image draw runs `image_verts` is partitioned into.
    pub image_draw_order: &'a [ImageDrawEntry],
    /// The ranges of `image_draw_order` each image pass draws.
    pub image_layers: &'a ImageLayerRanges,
    /// The images visible in this snapshot and the frame each shows.
    pub images: SceneImages<'a>,
    /// The screen `snap_images` belongs to. The texture cache is keyed by
    /// screen and id, so a switch to the other screen never reuses the
    /// textures of the screen that was showing.
    pub active_screen: BufferType,
    /// The pane's colours that palette-indexed images resolve through (see
    /// [`ImagePalette`]); direct-colour images ignore them.
    pub image_colors: &'a ImagePalette,
    /// Viewport width in pixels.
    pub viewport_width: i32,
    /// Viewport height in pixels.
    pub viewport_height: i32,
    /// Cell width in pixels.
    pub cell_width: f32,
    /// Cell height in pixels.
    pub cell_height: f32,
    /// What the pane draws underneath its cells.
    pub background: PaneBackground,
    /// Background-image opacity in `0.0..=1.0`.
    pub bg_image_opacity: f32,
    /// How the background image is fitted to the viewport.
    pub bg_image_mode: freminal_common::config::BackgroundImageMode,
}

/// Everything one cursor-only pane draw reads that is not a GL handle.
///
/// Borrowed for the duration of a single
/// [`TerminalRenderer::draw_with_cursor_only_update`] call. It is deliberately
/// not [`FrameDrawInputs`]: the cursor-only path re-uploads nothing but the
/// decoration vertices and redraws the background, foreground and image
/// buffers the last full rebuild left in place, so it neither receives those
/// buffers nor the image map and palette. It receives only the float counts
/// to draw from them, and the draw order the last rebuild retained.
#[derive(Debug, Clone, Copy)]
pub struct CursorOnlyDrawInputs<'a> {
    /// The complete, current decoration vertices, with the cursor quad
    /// already patched in.
    pub deco_verts: &'a [f32],
    /// Number of floats in the cell-background instance buffer last uploaded.
    pub bg_inst_total_floats: usize,
    /// How many of those floats, at the end, are cells drawn with a listed
    /// transparent opacity; `0` when none are.
    pub listed_bg_floats: usize,
    /// Number of floats in the foreground instance buffer last uploaded.
    pub fg_total_floats: usize,
    /// Number of floats in the image vertex buffer last uploaded.
    pub image_total_floats: usize,
    /// The per-image draw runs the retained image vertices are partitioned
    /// into.
    pub image_draw_order: &'a [ImageDrawEntry],
    /// The ranges of `image_draw_order` each image pass draws.
    pub image_layers: &'a ImageLayerRanges,
    /// The screen the retained images belong to: the screen of the last full
    /// rebuild, whose textures are the ones to bind.
    pub active_screen: BufferType,
    /// Viewport width in pixels.
    pub viewport_width: i32,
    /// Viewport height in pixels.
    pub viewport_height: i32,
    /// Cell width in pixels.
    pub cell_width: f32,
    /// Cell height in pixels.
    pub cell_height: f32,
    /// What the pane draws underneath its cells.
    pub background: PaneBackground,
    /// Background-image opacity in `0.0..=1.0`.
    pub bg_image_opacity: f32,
    /// How the background image is fitted to the viewport.
    pub bg_image_mode: freminal_common::config::BackgroundImageMode,
}

/// The per-draw uniforms of the instanced cell-background pass: the
/// viewport and cell size in pixels.
#[derive(Debug, Clone, Copy)]
struct BackgroundInstanceUniforms {
    /// Viewport width in pixels.
    vp_w: f32,
    /// Viewport height in pixels.
    vp_h: f32,
    /// Cell width in pixels.
    cell_width: f32,
    /// Cell height in pixels.
    cell_height: f32,
}

/// How a range of instances is composited onto what is already drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RangeBlend {
    /// Write the colour and alpha as they are, so the pixel shows exactly the
    /// range's own opacity and nothing of what lies beneath.
    Replace,
    /// Composite with the pane's normal premultiplied-alpha blending.
    Over,
}

/// The cell-background instance buffer's layout and how to draw its second
/// range.
#[derive(Debug, Clone, Copy)]
struct BgInstanceRanges {
    /// Floats in the whole buffer.
    total_floats: usize,
    /// Floats at the end of the buffer that are listed-opacity cells; the
    /// floats before them are opaque cells.
    listed_floats: usize,
    /// How the listed range is composited.
    listed_blend: RangeBlend,
}

/// One image pass: the slice of the draw order to draw and the size of the
/// vertex buffer its quads sit in.
struct ImagePass<'a> {
    /// Number of floats in the image vertex buffer.
    vert_floats: usize,
    /// The whole draw order; vertex slab `n` belongs to `draw_order[n]`.
    draw_order: &'a [ImageDrawEntry],
    /// The screen whose textures the pass binds.
    screen: BufferType,
    /// The indices of `draw_order` this pass draws.
    range: std::ops::Range<usize>,
}

/// Everything the layered pane draw reads: what lies under the cells, how
/// much each buffer holds, which slots to draw from, and the draw order and
/// layer ranges of the images.
///
/// The full and the cursor-only paths both draw the pane from this, so the
/// order of the layers is written once.
#[derive(Debug, Clone, Copy)]
struct LayeredDraw<'a> {
    /// What the pane draws underneath its cells.
    background: PaneBackground,
    /// Background-image opacity in `0.0..=1.0`.
    bg_image_opacity: f32,
    /// How the background image is fitted to the viewport.
    bg_image_mode: freminal_common::config::BackgroundImageMode,
    /// Floats in the cell-background instance buffer.
    bg_inst_floats: usize,
    /// Floats at the end of the cell-background instance buffer that are
    /// listed-opacity cells.
    listed_bg_floats: usize,
    /// Floats in the decoration vertex buffer.
    deco_floats: usize,
    /// Floats in the foreground instance buffer.
    fg_floats: usize,
    /// Floats in the image vertex buffer.
    image_floats: usize,
    /// The image draw order the image vertex buffer is partitioned into.
    image_draw_order: &'a [ImageDrawEntry],
    /// The ranges of `image_draw_order` each image pass draws.
    image_layers: &'a ImageLayerRanges,
    /// The screen whose image textures the passes bind.
    active_screen: BufferType,
    /// Viewport width in pixels.
    viewport_width: i32,
    /// Viewport height in pixels.
    viewport_height: i32,
    /// Cell width in pixels.
    cell_width: f32,
    /// Cell height in pixels.
    cell_height: f32,
    /// The slot of the background, foreground and image buffers.
    buf_idx: usize,
    /// The slot of the decoration buffer.
    deco_buf_idx: usize,
}

// ---------------------------------------------------------------------------
//  GL numeric conversion helpers
// ---------------------------------------------------------------------------
//
// The OpenGL API (`glow`) requires `i32` for vertex counts, strides, and byte
// offsets, and `f32` for viewport dimensions, coordinate math, and uniforms.
// These helpers centralise the checked conversions so call sites stay concise.
//
// Fallback rationale: terminal dimensions and buffer sizes cannot realistically
// overflow `i32` (max ≈ 2 billion) or lose significant `f32` precision (24-bit
// mantissa ≫ any terminal cell count), so the fallback paths are purely
// defensive.

/// Convert a `usize` to `i32` for OpenGL counts, strides, or byte offsets.
/// Returns `0` on overflow (astronomically unlikely for terminal dimensions)
/// and logs an error so the impossible is visible if it ever occurs.
///
/// `pub(super)` so sibling passes under `renderer/` (e.g. [`super::toast_pass`])
/// can reuse this conversion instead of duplicating it.
#[inline]
pub(super) fn gl_i32(val: usize) -> i32 {
    i32::value_from(val).unwrap_or_else(|_| {
        error!("gl_i32: usize {val} overflows i32");
        0
    })
}

/// Convert a `u32` to `i32` for OpenGL texture dimensions.
/// Returns `0` on overflow (texture sizes are always well within `i32` range)
/// and logs an error so the impossible is visible if it ever occurs.
#[inline]
pub(super) fn gl_i32_u32(val: u32) -> i32 {
    i32::value_from(val).unwrap_or_else(|_| {
        error!("gl_i32_u32: u32 {val} overflows i32");
        0
    })
}

/// Convert an `i32` to `f32` for GPU viewport uniforms.
/// Returns `0.0` on precision loss (viewport sizes are always small)
/// and logs an error so the impossible is visible if it ever occurs.
///
/// `pub(super)` so sibling passes under `renderer/` (e.g. [`super::toast_pass`])
/// can reuse this conversion instead of duplicating it.
#[inline]
pub(super) fn gl_f32_i32(val: i32) -> f32 {
    f32::approx_from(val).unwrap_or_else(|_| {
        error!("gl_f32_i32: i32 {val} cannot be approximated as f32");
        0.0
    })
}

// ---------------------------------------------------------------------------
//  Constants
// ---------------------------------------------------------------------------

/// Static unit quad for instanced background rendering (2 triangles = 6 vertices).
///
/// Each vertex is `vec2 a_pos` in [0,1]² space.  The vertex shader scales by
/// `(u_cell_width, u_cell_height)` and offsets by the per-instance cell position.
const UNIT_QUAD: [f32; 12] = [
    0.0, 0.0, 1.0, 0.0, 0.0, 1.0, // triangle 1
    1.0, 0.0, 1.0, 1.0, 0.0, 1.0, // triangle 2
];

/// Which colours the pixels in an image's GL texture were resolved under.
///
/// A direct-colour (RGBA) image never depends on the pane's colours. A
/// palette-indexed image is resolved to RGBA at upload, so its texture is
/// stale the moment any colour it can resolve through changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextureColors {
    /// RGBA pixels uploaded as they are.
    Direct,
    /// Palette indices resolved under this generation of the pane's colours.
    Resolved(ImagePaletteGeneration),
}

impl TextureColors {
    /// The colours a texture for an image in `format` must have been
    /// uploaded under to be current against `palette`.
    const fn wanted(format: ImagePixelFormat, palette: &ImagePalette) -> Self {
        if format.is_indexed() {
            Self::Resolved(palette.generation())
        } else {
            Self::Direct
        }
    }
}

/// A GL texture uploaded for one `InlineImage`, plus enough bookkeeping to
/// detect an animation frame swap without re-uploading on
/// every frame.
struct ImageTexture {
    /// The GL texture object.
    texture: glow::Texture,
    /// Pointer identity (as `usize`) of the pixel `Arc` last uploaded into
    /// `texture`. Used only for identity comparison — never dereferenced —
    /// to detect when the GUI's frame selector has swapped in a different
    /// frame's pixels for the same image id.
    uploaded_pixels_ptr: usize,
    /// The colours the uploaded pixels were resolved under; a palette-indexed
    /// image is re-uploaded when this no longer matches the pane's colours.
    uploaded_colors: TextureColors,
    /// Width of the uploaded texture, in pixels.
    width_px: u32,
    /// Height of the uploaded texture, in pixels.
    height_px: u32,
}

/// The RGBA bytes to upload for one image, with what they were resolved from.
struct ImageUpload<'a> {
    /// The bytes handed to the texture upload: the image's own pixels
    /// (borrowed, no copy) when it is direct-colour, or the resolved indices
    /// (an owned buffer of exactly `width * height * 4` bytes) when it is
    /// palette-indexed.
    rgba: Cow<'a, [u8]>,
    /// Pointer identity of the pixel `Arc` these bytes came from.
    pixels_ptr: usize,
    /// The colours `rgba` was resolved under.
    colors: TextureColors,
}

/// The bytes to upload for `img`, or `None` for a palette-indexed image
/// whose resolved size is not `width * height * 4` (it would make the upload
/// read past the buffer).
///
/// A direct-colour image borrows its own pixels: no allocation, no copy, and
/// unchanged behaviour. Only a palette-indexed image allocates, and only on
/// the frames its texture is actually (re)uploaded.
fn prepare_image_upload<'a>(
    img: &InlineImage,
    pixels: &'a Arc<[u8]>,
    palette: &ImagePalette,
) -> Option<ImageUpload<'a>> {
    let pixels_ptr = Arc::as_ptr(pixels).addr();
    if !img.pixel_format.is_indexed() {
        return Some(ImageUpload {
            rgba: Cow::Borrowed(&**pixels),
            pixels_ptr,
            colors: TextureColors::Direct,
        });
    }

    let resolved = resolve_indexed(pixels, img.pixel_format, palette.colors());
    let expected = usize::value_from(img.width_px)
        .ok()?
        .checked_mul(usize::value_from(img.height_px).ok()?)?
        .checked_mul(4)?;
    (resolved.len() == expected).then(|| ImageUpload {
        rgba: Cow::Owned(resolved),
        pixels_ptr,
        colors: TextureColors::wanted(img.pixel_format, palette),
    })
}

// ---------------------------------------------------------------------------
//  TerminalRenderer
// ---------------------------------------------------------------------------

/// Holds all GPU resources for the custom terminal rendering pipeline.
///
/// Call [`TerminalRenderer::init`] once (inside the first `PaintCallback`
/// invocation) to create shaders, VAOs, VBOs, and the atlas texture.  Then call
/// [`TerminalRenderer::draw_with_verts`] every frame.
pub struct TerminalRenderer {
    /// Where `init` stands: not run, succeeded, or failed (latched).
    init_state: GlInitState,

    // ---- instanced background pass ----
    bg_inst_program: Option<glow::Program>,
    bg_inst_vao: Option<glow::VertexArray>,
    /// Static unit-quad VBO (uploaded once, never changes).
    bg_unit_quad_vbo: Option<glow::Buffer>,
    /// Double-buffered instance VBOs for per-cell background data.
    bg_inst_vbo: [Option<glow::Buffer>; 2],

    // ---- decoration pass (underline, strikethrough, cursor, selection) ----
    deco_program: Option<glow::Program>,
    deco_vao: Option<glow::VertexArray>,
    deco_vbo: [Option<glow::Buffer>; 2],
    /// Dedicated VBO for the OSC 11 pane base-fill quad.
    ///
    /// Drawn through the decoration program/VAO but **not** through
    /// `deco_vbo`: that double-buffered pair carries per-frame decoration
    /// data whose slot and orphan bookkeeping (`deco_vbo_index`,
    /// `deco_vbo_allocated_bytes`) must not be disturbed by a quad that is
    /// uploaded afresh, at a size of exactly one quad, on every draw that
    /// has an override. Created in [`Self::init_deco_pass`]; never touched
    /// when no override is active.
    base_fill_vbo: Option<glow::Buffer>,

    // ---- foreground pass ----
    fg_program: Option<glow::Program>,
    fg_vao: Option<glow::VertexArray>,
    fg_vbo: [Option<glow::Buffer>; 2],

    // ---- atlas texture ----
    atlas_texture: Option<glow::Texture>,

    // ---- image pass ----
    img_program: Option<glow::Program>,
    img_vao: Option<glow::VertexArray>,
    img_vbo: [Option<glow::Buffer>; 2],
    /// Per-image GL textures, keyed by screen and `InlineImage::id`.
    ///
    /// Populated on first use and evicted when the image is no longer visible
    /// on the active screen, which includes every texture of the other screen:
    /// the cache holds one screen's textures at a time, and a same-id image on
    /// the other screen is uploaded afresh rather than reusing the old
    /// texture.
    image_textures: std::collections::HashMap<ImageKey, ImageTexture>,

    // ---- background image pass ----
    /// Shader program for the background image quad.
    bg_img_program: Option<glow::Program>,
    /// VAO for the background image fullscreen quad.
    bg_img_vao: Option<glow::VertexArray>,
    /// VBO for the background image quad vertices (6 × vec2+vec2 = 24 f32s).
    bg_img_vbo: Option<glow::Buffer>,
    /// Uploaded background image GL texture.
    bg_img_texture: Option<glow::Texture>,
    /// Size (width, height) of the uploaded background image texture, in pixels.
    bg_img_size: Option<(u32, u32)>,
    // Background image uniform locations.
    bg_img_u_viewport: Option<glow::UniformLocation>,
    bg_img_u_image: Option<glow::UniformLocation>,
    bg_img_u_opacity: Option<glow::UniformLocation>,

    // ---- uniform locations ----
    // instanced background
    bg_inst_u_viewport: Option<glow::UniformLocation>,
    bg_inst_u_cell_width: Option<glow::UniformLocation>,
    bg_inst_u_cell_height: Option<glow::UniformLocation>,
    // decorations
    deco_u_viewport: Option<glow::UniformLocation>,
    // foreground
    fg_u_viewport: Option<glow::UniformLocation>,
    fg_u_atlas: Option<glow::UniformLocation>,
    // images
    img_u_viewport: Option<glow::UniformLocation>,
    img_u_image: Option<glow::UniformLocation>,

    // ---- double-buffer index ----
    vbo_index: usize,
    /// Independent double-buffer index for `deco_vbo` only.
    ///
    /// The decoration buffer (underline/strike/search/hover/selection/cursor
    /// quads) is the one buffer that changes on a "cursor-only" frame (the
    /// cursor blinks or moves while everything else stays the same). Unlike
    /// `bg_inst_vbo`/`fg_vbo`/`img_vbo` — which are simply *not* re-uploaded
    /// on a cursor-only frame and so can safely keep reading from whichever
    /// slot the last full rebuild wrote — `deco_vbo` genuinely needs a fresh
    /// upload every such frame. Giving it its own index lets a cursor-only
    /// frame always orphan-then-write into the slot the GPU is *not*
    /// currently reading (see [`Self::draw_with_cursor_only_update`]),
    /// instead of patching live bytes into a buffer a pending draw from the
    /// previous frame may still be reading.
    deco_vbo_index: usize,
    /// Bytes currently allocated in each `deco_vbo` slot by
    /// the last orphaning upload, so a same-or-smaller small payload can
    /// skip the orphan. See [`Self::upload_deco_verts`] for why only the
    /// decoration buffer is gated, and
    /// [`SMALL_UPLOAD_ORPHAN_THRESHOLD_BYTES`] for the threshold's meaning.
    ///
    /// Reset to zero wherever `deco_vbo` is (re)created or deleted — a stale
    /// capacity against a fresh buffer would skip an orphan the new,
    /// zero-sized storage genuinely needs.
    deco_vbo_allocated_bytes: [usize; 2],

    /// This pane's asynchronous GPU upload/draw timing
    /// adapter. Capability is detected once per GL-resource lifetime, in
    /// [`Self::init`] (which runs lazily inside the first paint callback,
    /// so the context is current); the ring is drained and every pending
    /// handle destroyed once, in [`Self::destroy`]. Entirely inert (no GL
    /// call issued) unless capability detection resolves
    /// `freminal_windowing::gpu_profiling::GpuTimerCapability::Available` --
    /// see [`PaneGpuTimingProfile`]'s doc.
    #[cfg(feature = "gpu-profiling")]
    gpu_profile: PaneGpuTimingProfile,
}

impl Default for TerminalRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalRenderer {
    /// Create a new, uninitialized renderer.
    ///
    /// GPU resources are created lazily on the first call to [`Self::init`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            init_state: GlInitState::Uninitialized,
            // instanced background
            bg_inst_program: None,
            bg_inst_vao: None,
            bg_unit_quad_vbo: None,
            bg_inst_vbo: [None, None],
            // decoration
            deco_program: None,
            deco_vao: None,
            deco_vbo: [None, None],
            base_fill_vbo: None,
            // foreground
            fg_program: None,
            fg_vao: None,
            fg_vbo: [None, None],
            atlas_texture: None,
            // images
            img_program: None,
            img_vao: None,
            img_vbo: [None, None],
            image_textures: std::collections::HashMap::new(),
            // background image
            bg_img_program: None,
            bg_img_vao: None,
            bg_img_vbo: None,
            bg_img_texture: None,
            bg_img_size: None,
            bg_img_u_viewport: None,
            bg_img_u_image: None,
            bg_img_u_opacity: None,
            // uniform locations
            bg_inst_u_viewport: None,
            bg_inst_u_cell_width: None,
            bg_inst_u_cell_height: None,
            deco_u_viewport: None,
            fg_u_viewport: None,
            fg_u_atlas: None,
            img_u_viewport: None,
            img_u_image: None,
            vbo_index: 0,
            deco_vbo_index: 0,
            deco_vbo_allocated_bytes: [0, 0],
            #[cfg(feature = "gpu-profiling")]
            gpu_profile: PaneGpuTimingProfile::new(),
        }
    }

    /// Return whether `init` succeeded and the renderer can draw.
    #[must_use]
    pub const fn initialized(&self) -> bool {
        self.init_state.is_ready()
    }

    /// Whether a lazy caller (the paint callback) should attempt [`Self::init`]
    /// now. `false` after a failed `init`: the failure is latched rather than
    /// retried every frame.
    #[must_use]
    pub const fn should_attempt_init(&self) -> bool {
        self.init_state.should_attempt_init()
    }

    /// Whether this renderer currently owns any GL object.
    ///
    /// Distinct from [`Self::initialized`]: a renderer whose `init` failed
    /// midway released what it created, and one that is mid-`init` holds
    /// objects without being ready. What the retire queue must delete is
    /// exactly what this reports.
    #[must_use]
    pub fn holds_gl_objects(&self) -> bool {
        self.bg_inst_program.is_some()
            || self.bg_inst_vao.is_some()
            || self.bg_unit_quad_vbo.is_some()
            || self.bg_inst_vbo.iter().any(Option::is_some)
            || self.deco_program.is_some()
            || self.deco_vao.is_some()
            || self.deco_vbo.iter().any(Option::is_some)
            || self.base_fill_vbo.is_some()
            || self.fg_program.is_some()
            || self.fg_vao.is_some()
            || self.fg_vbo.iter().any(Option::is_some)
            || self.atlas_texture.is_some()
            || self.img_program.is_some()
            || self.img_vao.is_some()
            || self.img_vbo.iter().any(Option::is_some)
            || !self.image_textures.is_empty()
            || self.bg_img_program.is_some()
            || self.bg_img_vao.is_some()
            || self.bg_img_vbo.is_some()
            || self.bg_img_texture.is_some()
    }

    /// Create all GPU resources.
    ///
    /// Must be called from within a `glow` context (e.g. inside a
    /// `PaintCallback` or `CreationContext::gl`). Any objects a previous
    /// partial attempt left behind are released first, and a failure
    /// releases everything this attempt created before returning, so a failed
    /// `init` never leaks GL objects and a retry starts clean. A failure is
    /// latched ([`GlInitState::Failed`]); see [`Self::should_attempt_init`].
    ///
    /// # Errors
    ///
    /// Returns [`GpuInitError`] if shader compilation/linking fails or if any
    /// GL object creation fails.
    pub fn init(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        self.release_gl_objects(gl);
        match self.init_passes(gl) {
            Ok(()) => {
                self.init_state = GlInitState::Ready;
                Ok(())
            }
            Err(e) => {
                self.release_gl_objects(gl);
                self.init_state = GlInitState::Failed;
                Err(e)
            }
        }
    }

    /// Run every pass's initialisation. Each pass stores its handles as it
    /// creates them, so on error the caller can release the partial set.
    fn init_passes(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        self.init_bg_inst_pass(gl)?;
        self.init_deco_pass(gl)?;
        self.init_fg_pass(gl)?;
        self.init_atlas_texture(gl)?;
        self.init_image_pass(gl)?;
        self.init_bg_image_pass(gl)?;

        // Detect GPU timer capability once, from the real
        // context this pane will draw through for the rest of its
        // lifetime.
        #[cfg(feature = "gpu-profiling")]
        self.gpu_profile.detect_capability(gl);

        Ok(())
    }

    /// Initialise the instanced background pass (shader, VAO, unit-quad VBO,
    /// double-buffered instance VBOs).
    fn init_bg_inst_pass(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        let program = compile_program(gl, BG_INST_VERT_SRC, BG_INST_FRAG_SRC, "bg_instanced")?;
        // Every handle is stored the moment it exists: a later failure in
        // this pass (or a later pass) is then cleaned up by
        // `release_gl_objects` instead of leaking it.
        self.bg_inst_program = Some(program);

        self.bg_inst_u_viewport = unsafe { gl.get_uniform_location(program, "u_viewport_size") };
        self.bg_inst_u_cell_width = unsafe { gl.get_uniform_location(program, "u_cell_width") };
        self.bg_inst_u_cell_height = unsafe { gl.get_uniform_location(program, "u_cell_height") };

        let vao = unsafe {
            gl.create_vertex_array()
                .map_err(|e| BufferAllocError::new("bg_inst VAO", e))?
        };
        self.bg_inst_vao = Some(vao);
        let unit_quad_vbo = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("bg unit-quad VBO", e))?
        };
        self.bg_unit_quad_vbo = Some(unit_quad_vbo);
        let inst_vbo0 = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("bg instance VBO 0", e))?
        };
        self.bg_inst_vbo[0] = Some(inst_vbo0);
        let inst_vbo1 = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("bg instance VBO 1", e))?
        };
        self.bg_inst_vbo[1] = Some(inst_vbo1);

        // Upload the static unit quad (never changes).
        let unit_quad_bytes = unsafe {
            std::slice::from_raw_parts(
                UNIT_QUAD.as_ptr().cast::<u8>(),
                std::mem::size_of_val(&UNIT_QUAD),
            )
        };
        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(unit_quad_vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, unit_quad_bytes, glow::STATIC_DRAW);
        }

        // Configure the instanced VAO.
        unsafe {
            gl.bind_vertex_array(Some(vao));
            setup_bg_inst_attribs(gl, unit_quad_vbo, inst_vbo0, 0);
            gl.bind_vertex_array(None);
        }

        Ok(())
    }

    /// Initialise the decoration pass (shader, VAO, double-buffered VBOs,
    /// and the dedicated base-fill VBO).
    fn init_deco_pass(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        let program = compile_program(gl, DECO_VERT_SRC, DECO_FRAG_SRC, "decoration")?;
        self.deco_program = Some(program);

        self.deco_u_viewport = unsafe { gl.get_uniform_location(program, "u_viewport_size") };

        let vao = unsafe {
            gl.create_vertex_array()
                .map_err(|e| BufferAllocError::new("deco VAO", e))?
        };
        self.deco_vao = Some(vao);
        let vbo0 = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("deco VBO 0", e))?
        };
        self.deco_vbo[0] = Some(vbo0);
        let vbo1 = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("deco VBO 1", e))?
        };
        self.deco_vbo[1] = Some(vbo1);
        let base_fill_vbo = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("base fill VBO", e))?
        };
        self.base_fill_vbo = Some(base_fill_vbo);

        unsafe {
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo0));
            setup_deco_attribs(gl);
            gl.bind_vertex_array(None);
        }

        // Fresh, zero-sized storage: the next upload into either slot must
        // orphan to size it, whatever the payload.
        self.deco_vbo_allocated_bytes = [0, 0];

        Ok(())
    }

    /// Initialise the foreground pass (shader, VAO, double-buffered instance VBOs).
    ///
    /// Reuses the shared unit-quad VBO from the instanced background pass
    /// (must be initialised first via [`init_bg_inst_pass`]).
    fn init_fg_pass(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        let program = compile_program(gl, FG_VERT_SRC, FG_FRAG_SRC, "foreground")?;
        self.fg_program = Some(program);

        self.fg_u_viewport = unsafe { gl.get_uniform_location(program, "u_viewport_size") };
        self.fg_u_atlas = unsafe { gl.get_uniform_location(program, "u_atlas") };

        let vao = unsafe {
            gl.create_vertex_array()
                .map_err(|e| BufferAllocError::new("foreground VAO", e))?
        };
        self.fg_vao = Some(vao);
        let vbo0 = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("foreground instance VBO 0", e))?
        };
        self.fg_vbo[0] = Some(vbo0);
        let vbo1 = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("foreground instance VBO 1", e))?
        };
        self.fg_vbo[1] = Some(vbo1);

        // The unit-quad VBO must already exist (created by init_bg_inst_pass).
        let unit_quad_vbo = self.bg_unit_quad_vbo.ok_or_else(|| {
            BufferAllocError::new(
                "foreground unit-quad VBO reference",
                "FG init: unit-quad VBO not yet created (call init_bg_inst_pass first)",
            )
        })?;

        unsafe {
            gl.bind_vertex_array(Some(vao));
            setup_fg_inst_attribs(gl, unit_quad_vbo, vbo0);
            gl.bind_vertex_array(None);
        }

        Ok(())
    }

    /// Create and configure the glyph-atlas texture.
    fn init_atlas_texture(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        let texture = unsafe {
            gl.create_texture()
                .map_err(|e| TextureUploadError::CreateTexture {
                    label: "atlas",
                    message: e,
                })?
        };
        self.atlas_texture = Some(texture);

        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE.cast_signed(),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        Ok(())
    }

    /// Initialise the image-pass GL resources (shader, VAO, double-buffered VBOs).
    fn init_image_pass(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        let img_program = compile_program(gl, IMG_VERT_SRC, IMG_FRAG_SRC, "image")?;
        self.img_program = Some(img_program);

        let img_u_viewport = unsafe { gl.get_uniform_location(img_program, "u_viewport_size") };
        let img_u_image = unsafe { gl.get_uniform_location(img_program, "u_image") };

        let img_vao = unsafe {
            gl.create_vertex_array()
                .map_err(|e| BufferAllocError::new("image VAO", e))?
        };
        self.img_vao = Some(img_vao);
        let img_vbo0 = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("image VBO 0", e))?
        };
        self.img_vbo[0] = Some(img_vbo0);
        let img_vbo1 = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("image VBO 1", e))?
        };
        self.img_vbo[1] = Some(img_vbo1);

        unsafe {
            gl.bind_vertex_array(Some(img_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(img_vbo0));
            setup_img_attribs(gl);
            gl.bind_vertex_array(None);
        }

        self.img_u_viewport = img_u_viewport;
        self.img_u_image = img_u_image;

        Ok(())
    }

    /// Initialise the background image pass (shader, VAO, VBO).
    ///
    /// No texture is uploaded here — images are loaded on demand via
    /// [`Self::update_background_image`].
    fn init_bg_image_pass(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        let program = compile_program(gl, BG_IMG_VERT_SRC, BG_IMG_FRAG_SRC, "bg_image")?;
        self.bg_img_program = Some(program);

        self.bg_img_u_viewport = unsafe { gl.get_uniform_location(program, "u_viewport_size") };
        self.bg_img_u_image = unsafe { gl.get_uniform_location(program, "u_bg_image") };
        self.bg_img_u_opacity = unsafe { gl.get_uniform_location(program, "u_opacity") };

        let vao = unsafe {
            gl.create_vertex_array()
                .map_err(|e| BufferAllocError::new("bg_image VAO", e))?
        };
        self.bg_img_vao = Some(vao);
        let vbo = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("bg_image VBO", e))?
        };
        self.bg_img_vbo = Some(vbo);

        unsafe {
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            setup_img_attribs(gl);
            gl.bind_vertex_array(None);
        }

        Ok(())
    }

    /// Render a terminal frame from pre-built vertex buffers.
    ///
    /// Used when the vertex buffers were built on the main thread (where
    /// [`super::super::font_manager::FontManager`] is available) before being passed into the
    /// `PaintCallback` closure, which must be `Send + Sync` and therefore
    /// cannot capture a `FontManager`.
    ///
    /// The frame's vertex data, geometry, images and background settings
    /// are carried by [`FrameDrawInputs`].
    ///
    /// # Safety
    ///
    /// This method calls `glow` functions which are marked `unsafe`.  The
    /// caller is responsible for ensuring a valid GL context exists.
    pub fn draw_with_verts(
        &mut self,
        gl: &Gl<'_>,
        atlas: &mut GlyphAtlas,
        inputs: FrameDrawInputs<'_>,
        intermediate_fbo: Option<glow::Framebuffer>,
    ) -> DrawUploadCounts {
        let FrameDrawInputs {
            bg_instances,
            listed_bg_floats,
            deco_verts,
            fg_instances,
            image_verts,
            image_draw_order,
            image_layers,
            images,
            active_screen,
            image_colors,
            viewport_width,
            viewport_height,
            cell_width,
            cell_height,
            background,
            bg_image_opacity,
            bg_image_mode,
        } = inputs;

        if !self.init_state.is_ready() {
            error!("TerminalRenderer::draw_with_verts() called before init()");
            #[cfg(feature = "frame-profiling")]
            return UploadByteCounts::default();
            #[cfg(not(feature = "frame-profiling"))]
            return;
        }

        // Poll last frame's GPU timing samples and issue this
        // frame's upload-phase start timestamp, strictly before the first
        // upload GL command below -- see `PaneGpuTimingProfile`'s doc for
        // the mandated call sequence.
        #[cfg(feature = "gpu-profiling")]
        let gpu_timing_frame = self.gpu_profile.begin_frame(gl);
        #[cfg(feature = "gpu-profiling")]
        self.gpu_profile.begin_upload(gl);

        // 1. Sync atlas texture to the GPU.
        //
        // `sync_atlas` reports exactly the bytes its own
        // `tex_image_2d`/`tex_sub_image_2d` calls transferred, as a
        // `(full_bytes, subrect_bytes)` pair -- never both nonzero for the
        // same call (see `sync_atlas_to_texture`'s doc). Bound to a
        // `let` only under `frame-profiling`; the `not(...)` arm below
        // issues the identical call and discards its (unconditionally
        // computed, but here-unused) return, exactly as before profiling
        // existed.
        #[cfg(feature = "frame-profiling")]
        let (atlas_full_bytes, atlas_subrect_bytes) = self.sync_atlas(gl, atlas);
        #[cfg(not(feature = "frame-profiling"))]
        self.sync_atlas(gl, atlas);

        // 1b. Sync image textures (upload new, evict stale).
        #[cfg(feature = "frame-profiling")]
        let image_texture_bytes = self.sync_image_textures(gl, active_screen, images, image_colors);
        #[cfg(not(feature = "frame-profiling"))]
        self.sync_image_textures(gl, active_screen, images, image_colors);

        // 2. Upload pre-built vertex data using orphan-then-write.
        //
        // `deco_vbo` uses its OWN double-buffer index (`deco_vbo_index`),
        // independent of `vbo_index` (shared by bg/fg/image), so that the
        // cursor-only fast path (which re-uploads only `deco_vbo` every
        // frame the cursor blinks) can always write into the slot that is
        // NOT the one just drawn from — never patching live bytes into a
        // buffer a pending GPU read may still be using (see
        // `draw_with_cursor_only_update`).
        let buf_idx = self.vbo_index;
        let deco_buf_idx = self.deco_vbo_index;
        #[cfg(feature = "frame-profiling")]
        let bg_bytes = self.upload_bg_instances(gl, bg_instances, buf_idx);
        #[cfg(not(feature = "frame-profiling"))]
        self.upload_bg_instances(gl, bg_instances, buf_idx);
        #[cfg(feature = "frame-profiling")]
        let deco_bytes = self.upload_deco_verts(gl, deco_verts, deco_buf_idx);
        #[cfg(not(feature = "frame-profiling"))]
        self.upload_deco_verts(gl, deco_verts, deco_buf_idx);
        #[cfg(feature = "frame-profiling")]
        let fg_bytes = self.upload_fg_instances(gl, fg_instances, buf_idx);
        #[cfg(not(feature = "frame-profiling"))]
        self.upload_fg_instances(gl, fg_instances, buf_idx);
        #[cfg(feature = "frame-profiling")]
        let img_bytes = self.upload_img_verts(gl, image_verts, buf_idx);
        #[cfg(not(feature = "frame-profiling"))]
        self.upload_img_verts(gl, image_verts, buf_idx);

        // The upload phase ends here -- every upload GL command
        // above has been issued and no draw GL command has been issued yet.
        // Issues the upload phase's end timestamp and the draw phase's
        // start timestamp back to back, so "upload excludes draw" and "draw
        // begins after uploads" hold by construction.
        #[cfg(feature = "gpu-profiling")]
        self.gpu_profile.end_upload_begin_draw(gl, gpu_timing_frame);

        // 3. Draw the pane's layers, base fill first, in the order
        //    `draw_pane_layers` documents.
        let backdrop_bytes = self.draw_pane_layers(
            gl,
            LayeredDraw {
                background,
                bg_image_opacity,
                bg_image_mode,
                bg_inst_floats: bg_instances.len(),
                listed_bg_floats,
                deco_floats: deco_verts.len(),
                fg_floats: fg_instances.len(),
                image_floats: image_verts.len(),
                image_draw_order,
                image_layers,
                active_screen,
                viewport_width,
                viewport_height,
                cell_width,
                cell_height,
                buf_idx,
                deco_buf_idx,
            },
        );
        #[cfg(not(feature = "frame-profiling"))]
        let _ = backdrop_bytes;

        // The draw phase ends here -- every terminal draw GL
        // command above has been issued. The framebuffer-restore bind
        // below is bookkeeping, not a terminal draw command, so it is
        // deliberately excluded from the timed span.
        #[cfg(feature = "gpu-profiling")]
        self.gpu_profile.end_draw(gl, gpu_timing_frame);

        // 4. Restore egui's framebuffer binding.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, intermediate_fbo);
        }

        // Advance double-buffer indices.
        self.vbo_index = 1 - self.vbo_index;
        self.deco_vbo_index = 1 - self.deco_vbo_index;

        // Exactly the bytes the upload calls above actually
        // issued -- never inferred from `bg_instances.len()` or any other
        // buffer already sliced for a different purpose. Elided entirely
        // in a default build (see `DrawUploadCounts`'s doc).
        #[cfg(feature = "frame-profiling")]
        UploadByteCounts {
            background_instance_vbo_bytes: bg_bytes,
            foreground_instance_vbo_bytes: fg_bytes,
            decoration_vbo_bytes: deco_bytes,
            image_vertex_vbo_bytes: img_bytes,
            // The two per-draw one-quad uploads.
            background_quad_vbo_bytes: backdrop_bytes,
            image_texture_bytes,
            atlas_full_bytes,
            atlas_subrect_bytes,
        }
    }

    /// Render a cursor-only update.
    ///
    /// When the terminal content has not changed but the cursor blink state
    /// has toggled (or the cursor moved), this method skips the expensive
    /// CPU-side shaping/rebuild of the background-instance and foreground
    /// buffers (they are unchanged and simply redrawn from whichever slot
    /// the last full rebuild wrote), but always fully re-uploads
    /// `deco_verts` — the decoration buffer holding underline, strikethrough,
    /// search, hover, selection, and cursor quads.
    ///
    /// `deco_verts` must be the complete, current decoration vertex data
    /// (the caller has already patched the cursor quad into its cached copy
    /// in place). It is uploaded via the same safe orphan-then-write pattern
    /// [`Self::draw_with_verts`] uses, into `deco_vbo`'s own independent
    /// double-buffer slot (`deco_vbo_index`) — **never** patched live with
    /// `glBufferSubData` into the slot that may still be read by a pending
    /// GPU draw from the previous frame. An earlier version of this method
    /// did exactly that unsynchronized in-place patch and it was the
    /// confirmed root cause of a corruption bug (selection-highlight quads
    /// intermittently corrupted while the cursor blinks, anywhere in the
    /// pane — not only at the cursor's own cell).
    ///
    /// The re-upload cost is negligible: `deco_verts` holds only a handful of
    /// decoration quads (never one per cell or per glyph), unlike the
    /// background-instance and foreground buffers this fast path exists to
    /// avoid rebuilding.
    ///
    /// # Safety
    ///
    /// Caller must ensure a valid GL context exists.
    pub fn draw_with_cursor_only_update(
        &mut self,
        gl: &Gl<'_>,
        atlas: &mut GlyphAtlas,
        inputs: CursorOnlyDrawInputs<'_>,
        intermediate_fbo: Option<glow::Framebuffer>,
    ) -> DrawUploadCounts {
        let CursorOnlyDrawInputs {
            deco_verts,
            bg_inst_total_floats,
            listed_bg_floats,
            fg_total_floats,
            image_total_floats,
            image_draw_order,
            image_layers,
            active_screen,
            viewport_width,
            viewport_height,
            cell_width,
            cell_height,
            background,
            bg_image_opacity,
            bg_image_mode,
        } = inputs;

        if !self.init_state.is_ready() {
            error!("TerminalRenderer::draw_with_cursor_only_update() called before init()");
            #[cfg(feature = "frame-profiling")]
            return UploadByteCounts::default();
            #[cfg(not(feature = "frame-profiling"))]
            return;
        }

        // See `draw_with_verts` for the mandated call sequence
        // and why this call ordering makes the upload/draw phase boundary
        // hold by construction.
        #[cfg(feature = "gpu-profiling")]
        let gpu_timing_frame = self.gpu_profile.begin_frame(gl);
        #[cfg(feature = "gpu-profiling")]
        self.gpu_profile.begin_upload(gl);

        // 1. Sync atlas (may have new glyphs from a previous frame).
        #[cfg(feature = "frame-profiling")]
        let (atlas_full_bytes, atlas_subrect_bytes) = self.sync_atlas(gl, atlas);
        #[cfg(not(feature = "frame-profiling"))]
        self.sync_atlas(gl, atlas);

        // bg/fg/image are unchanged since the last full rebuild: reuse the
        // slot that was last fully written by `draw_with_verts` (which
        // advances `vbo_index` to the *next* slot after writing, so the
        // valid data sits at `1 - vbo_index`). No upload happens for them
        // on this path, so they contribute zero bytes --
        // `UploadByteCounts::default()`'s zero fields for these three
        // categories are the correct value below, not a placeholder.
        let buf_idx = 1 - self.vbo_index;

        // deco_vbo DOES change this frame (the cursor moved/blinked), so it
        // gets a real orphan-then-write upload — but into its own
        // independent slot, never the one a pending draw might still be
        // reading.
        let deco_buf_idx = self.deco_vbo_index;
        #[cfg(feature = "frame-profiling")]
        let deco_bytes = self.upload_deco_verts(gl, deco_verts, deco_buf_idx);
        #[cfg(not(feature = "frame-profiling"))]
        self.upload_deco_verts(gl, deco_verts, deco_buf_idx);

        // Upload phase ends here -- see `draw_with_verts`.
        #[cfg(feature = "gpu-profiling")]
        self.gpu_profile.end_upload_begin_draw(gl, gpu_timing_frame);

        // 2. Draw the pane's layers in the order `draw_pane_layers`
        //    documents. The base fill is redrawn
        //    here exactly as on a full frame: a cursor-only present
        //    repaints the whole scissored region, so skipping the fill
        //    would reveal the theme background beneath it.
        let backdrop_bytes = self.draw_pane_layers(
            gl,
            LayeredDraw {
                background,
                bg_image_opacity,
                bg_image_mode,
                bg_inst_floats: bg_inst_total_floats,
                listed_bg_floats,
                deco_floats: deco_verts.len(),
                fg_floats: fg_total_floats,
                image_floats: image_total_floats,
                image_draw_order,
                image_layers,
                active_screen,
                viewport_width,
                viewport_height,
                cell_width,
                cell_height,
                buf_idx,
                deco_buf_idx,
            },
        );
        #[cfg(not(feature = "frame-profiling"))]
        let _ = backdrop_bytes;

        // Draw phase ends here -- see `draw_with_verts`.
        #[cfg(feature = "gpu-profiling")]
        self.gpu_profile.end_draw(gl, gpu_timing_frame);

        // 3. Restore egui's framebuffer binding.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, intermediate_fbo);
        }

        // Do NOT advance `vbo_index`: bg/fg/image reused the same slot this
        // frame (no upload happened for them). DO advance `deco_vbo_index`:
        // we just orphan-wrote a fresh slot for deco and must not reuse it
        // for the next write without the GPU having had a chance to read it.
        self.deco_vbo_index = 1 - self.deco_vbo_index;

        // bg/fg/image are genuinely zero here -- this path
        // issues no upload for them at all, so `UploadByteCounts::default`'s
        // zero fields for those three categories are correct, not merely
        // unmeasured. The two full-viewport background quads are the
        // exception: they are re-uploaded on every draw,
        // cursor-only included, so they are counted here too.
        #[cfg(feature = "frame-profiling")]
        UploadByteCounts {
            decoration_vbo_bytes: deco_bytes,
            background_quad_vbo_bytes: backdrop_bytes,
            atlas_full_bytes,
            atlas_subrect_bytes,
            ..UploadByteCounts::default()
        }
    }

    /// Synchronise the atlas CPU data to this renderer's GPU texture.
    ///
    /// A thin wrapper supplying `atlas_texture`; all the logic lives in
    /// [`sync_atlas_to_texture`], which the toast text pass shares.
    ///
    /// Returns the exact `(full_bytes, subrect_bytes)` [`sync_atlas_to_texture`]
    /// transferred, unconditionally -- see that function's doc
    /// for why the pair, not a single total, and why this is safe to
    /// compute in every build (the actual [`UploadByteCounts`] attribution
    /// this return feeds stays `frame-profiling`-gated at the call site).
    /// `(0, 0)` when this renderer has no atlas texture at all (never
    /// initialized), matching the early return below: no GL call, no
    /// bytes transferred.
    fn sync_atlas(&self, gl: &Gl<'_>, atlas: &mut GlyphAtlas) -> (u64, u64) {
        let Some(tex) = self.atlas_texture else {
            return (0, 0);
        };
        sync_atlas_to_texture(gl, tex, atlas)
    }

    /// Upload decoration vertex data, orphaning only when the payload is not
    /// small enough to reuse the slot's existing allocation.
    ///
    /// The decoration buffer is the only one gated, and that is deliberate.
    /// It is the one buffer re-uploaded on **every** cursor-only frame, and
    /// its idle floor is the cursor quad alone — `CURSOR_QUAD_FLOATS` = 36
    /// floats = 144 bytes. `bg_inst_vbo`/`fg_vbo`/`img_vbo` are not
    /// re-uploaded at all on such a frame, and when they are uploaded the
    /// payload is bulk (measured at 99,840 bytes for an 80x24 grid), far
    /// above any threshold worth gating.
    ///
    /// **Skipping the orphan cannot corrupt.** `glBufferSubData` is
    /// synchronous with respect to prior GL commands, so the worst case is a
    /// pipeline stall, not a stale or torn read — and the stall is already
    /// mitigated by `deco_vbo`'s independent double-buffer index, which
    /// means the slot being written was last drawn from two frames ago.
    /// That corruption was **CPU-side offset bookkeeping**
    /// (commit `c76ae8d1`: the cursor tail-quad offset was computed from
    /// `show_cursor` alone while the quad was only appended when the blink
    /// phase also said visible); the orphan arrived in that commit as
    /// explicitly secondary hardening, not as the fix.
    ///
    /// A payload *smaller* than the existing allocation leaves stale bytes
    /// in the tail. Nothing reads them: `draw_decorations` is passed
    /// `deco_verts.len()` and derives its vertex count from it, so the draw
    /// never reaches past the bytes just written.
    ///
    /// Returns the exact bytes transferred by whichever upload path ran
    /// -- `0` only when `verts` was empty or this slot's VBO
    /// does not exist, both of which issue no GL call at all. Both the
    /// orphaning and non-orphaning paths perform a real
    /// `buffer_sub_data_u8_slice` transfer of `verts`, so both return the
    /// same value for the same payload; the orphan itself
    /// (`buffer_data_size`, a zero-payload allocation call) is never
    /// folded into this count -- see [`upload_verts`]'s doc.
    fn upload_deco_verts(&mut self, gl: &Gl<'_>, verts: &[f32], buf_idx: usize) -> u64 {
        let Some(vbo) = self.deco_vbo[buf_idx] else {
            return 0;
        };
        let bytes = std::mem::size_of_val(verts);
        if bytes <= SMALL_UPLOAD_ORPHAN_THRESHOLD_BYTES
            && bytes <= self.deco_vbo_allocated_bytes[buf_idx]
        {
            upload_verts_into_existing_allocation(gl, vbo, verts)
        } else {
            let uploaded = upload_verts(gl, vbo, verts);
            self.deco_vbo_allocated_bytes[buf_idx] = bytes;
            uploaded
        }
    }

    /// Upload instanced background instance data via orphan-then-write.
    ///
    /// Returns the exact bytes transferred, `0` if this
    /// slot's VBO does not exist or `instances` was empty.
    fn upload_bg_instances(&self, gl: &Gl<'_>, instances: &[f32], buf_idx: usize) -> u64 {
        let Some(vbo) = self.bg_inst_vbo[buf_idx] else {
            return 0;
        };
        upload_verts(gl, vbo, instances)
    }

    /// Upload foreground instance data via orphan-then-write.
    ///
    /// Returns the exact bytes transferred, `0` if this
    /// slot's VBO does not exist or `instances` was empty.
    fn upload_fg_instances(&self, gl: &Gl<'_>, instances: &[f32], buf_idx: usize) -> u64 {
        let Some(vbo) = self.fg_vbo[buf_idx] else {
            return 0;
        };
        upload_verts(gl, vbo, instances)
    }

    /// Upload image vertex data via orphan-then-write.
    ///
    /// Returns the exact bytes transferred, `0` if this
    /// slot's VBO does not exist or `verts` was empty.
    fn upload_img_verts(&self, gl: &Gl<'_>, verts: &[f32], buf_idx: usize) -> u64 {
        let Some(vbo) = self.img_vbo[buf_idx] else {
            return 0;
        };
        upload_verts(gl, vbo, verts)
    }

    /// Synchronise the set of image GL textures with the current snapshot's
    /// image map.
    ///
    /// `screen` is the snapshot's active screen, which `snap_images` belongs
    /// to; textures are keyed by `(screen, id)`.
    ///
    /// - New images (key not yet in `self.image_textures`) are uploaded.
    /// - Stale images (key in `self.image_textures` but not in `snap_images`
    ///   on `screen`) are deleted. That includes every texture of the other
    ///   screen, so a screen switch frees the old screen's textures, keeps the
    ///   cache bounded, and uploads a same-id image on the new screen afresh
    ///   rather than reusing the old screen's texture.
    /// - Palette-indexed images are resolved to RGBA under `palette` before
    ///   upload, and re-uploaded when the palette's generation changes even
    ///   though their pixels did not (a theme switch, an OSC 4/10/11/12/17/19
    ///   change). Direct-colour images are unaffected by `palette`.
    /// - Animated images whose GUI-selected frame changed are
    ///   detected via `Arc` pointer identity on the selected frame's pixels
    ///   (`selected_pixels`, else the image's own `pixels`) and re-uploaded:
    ///   via `tex_sub_image_2d` when the frame's dimensions are unchanged
    ///   (the common case — animation frames share the root frame's size),
    ///   or by deleting and recreating the texture when dimensions differ.
    ///
    /// Returns the total bytes transferred to image textures this call
    /// -- the sum of every [`Self::reupload_image_texture`]
    /// and [`Self::create_image_texture`] invoked (the RGBA bytes actually
    /// handed to the driver, so a resolved indexed image counts four bytes
    /// per pixel), `0` if every image was already up to date or
    /// `snap_images` was empty. Deleting a stale texture (the `retain`
    /// below) transfers no bytes and is never counted.
    fn sync_image_textures(
        &mut self,
        gl: &Gl<'_>,
        screen: BufferType,
        images: SceneImages<'_>,
        palette: &ImagePalette,
    ) -> u64 {
        let SceneImages {
            snap_images,
            selected_pixels,
        } = images;
        // Delete textures for images no longer in the visible snapshot, and
        // every texture of the screen that is not showing.
        self.image_textures.retain(|key, tex| {
            if key.screen == screen && snap_images.contains_key(&key.id) {
                true
            } else {
                unsafe { gl.delete_texture(tex.texture) };
                false
            }
        });

        let mut bytes: u64 = 0;
        for (id, img) in snap_images {
            let key = ImageKey::new(screen, *id);
            // Pointer identity of the currently-selected frame's pixel
            // buffer. Used only for equality comparison — never
            // dereferenced.
            let pixels = selected_pixels.get(id).unwrap_or(&img.pixels);
            let cur_ptr = Arc::as_ptr(pixels).addr();
            let wanted_colors = TextureColors::wanted(img.pixel_format, palette);

            let up_to_date = self.image_textures.get(&key).is_some_and(|existing| {
                existing.uploaded_pixels_ptr == cur_ptr
                    && existing.uploaded_colors == wanted_colors
                    && existing.width_px == img.width_px
                    && existing.height_px == img.height_px
            });
            if up_to_date {
                continue;
            }

            // A palette-indexed buffer is a quarter or a half of the texture's
            // size, so it can never be handed to the uploader as it is (the
            // driver would read past its end). It is resolved first, and an
            // image whose resolved size is not `width * height * 4` is not
            // uploaded at all.
            let Some(upload) = prepare_image_upload(img, pixels, palette) else {
                debug!(
                    "skipping texture upload for image {id}: {:?} pixels do not match {}x{}",
                    img.pixel_format, img.width_px, img.height_px
                );
                continue;
            };

            let dims_match = self.image_textures.get(&key).is_some_and(|existing| {
                existing.width_px == img.width_px && existing.height_px == img.height_px
            });

            bytes = bytes.saturating_add(if dims_match {
                // Same id, same dimensions, different pixel `Arc` or palette:
                // an animation frame swap or a recolour. Re-upload in place
                // via a sub-image update instead of recreating the texture.
                self.reupload_image_texture(gl, key, img, &upload)
            } else {
                // No existing texture, or dimensions changed: delete any stale
                // texture and create a fresh one.
                self.create_image_texture(gl, key, img, &upload)
            });
        }
        bytes
    }

    /// Re-upload a changed frame's or recoloured image's pixels into an
    /// existing, same-dimensioned texture via `tex_sub_image_2d`.
    ///
    /// Returns the exact bytes transferred: `upload.rgba.len()`,
    /// the slice actually handed to `tex_sub_image_2d`, or `0` if `key` no
    /// longer has an existing texture to re-upload into.
    fn reupload_image_texture(
        &mut self,
        gl: &Gl<'_>,
        key: ImageKey,
        img: &InlineImage,
        upload: &ImageUpload<'_>,
    ) -> u64 {
        let w = gl_i32_u32(img.width_px);
        let h = gl_i32_u32(img.height_px);
        let Some(existing) = self.image_textures.get_mut(&key) else {
            return 0;
        };
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(existing.texture));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                w,
                h,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&upload.rgba)),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }
        existing.uploaded_pixels_ptr = upload.pixels_ptr;
        existing.uploaded_colors = upload.colors;
        upload.rgba.len().value_as::<u64>().unwrap_or(0)
    }

    /// Delete any stale texture for `key`, then create and upload a fresh GL
    /// texture for `img`, recording its pixel-`Arc` identity, colours and
    /// dimensions.
    ///
    /// Returns the exact bytes transferred: `upload.rgba.len()`,
    /// the slice actually handed to `tex_image_2d`, or `0` if texture
    /// creation itself failed (no upload was ever issued).
    fn create_image_texture(
        &mut self,
        gl: &Gl<'_>,
        key: ImageKey,
        img: &InlineImage,
        upload: &ImageUpload<'_>,
    ) -> u64 {
        let w = gl_i32_u32(img.width_px);
        let h = gl_i32_u32(img.height_px);

        if let Some(stale) = self.image_textures.remove(&key) {
            unsafe { gl.delete_texture(stale.texture) };
        }

        let tex = unsafe {
            match gl.create_texture() {
                Ok(t) => t,
                Err(e) => {
                    error!("create image texture {}: {e}", key.id);
                    return 0;
                }
            }
        };

        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE.cast_signed(),
            );
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA.cast_signed(),
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&upload.rgba)),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        self.image_textures.insert(
            key,
            ImageTexture {
                texture: tex,
                uploaded_pixels_ptr: upload.pixels_ptr,
                uploaded_colors: upload.colors,
                width_px: img.width_px,
                height_px: img.height_px,
            },
        );

        upload.rgba.len().value_as::<u64>().unwrap_or(0)
    }

    /// Draw a pane, bottom to top: the OSC 11 base fill, the background
    /// image, images under cell backgrounds, cell backgrounds, images under
    /// text, decorations (selection, cursor, underlines), foreground glyphs,
    /// images over text. An image pass with an empty range draws nothing, and
    /// the base fill is skipped when there is no override.
    ///
    /// Returns the bytes uploaded for the base fill and the background image
    /// quads, the only uploads this makes.
    ///
    /// Precondition: blending is enabled with the premultiplied-alpha
    /// function when the pane callback starts, which is the state `egui_glow`'s
    /// `prepare_painting` leaves for its paint callbacks. The passes that draw
    /// with blending off (the base fill and the listed range, which replace
    /// the pixels) switch it on again afterwards rather than restoring a state
    /// they saved, so a caller that starts with blending off would leave it on.
    fn draw_pane_layers(&self, gl: &Gl<'_>, layers: LayeredDraw<'_>) -> u64 {
        let LayeredDraw {
            background,
            bg_image_opacity,
            bg_image_mode,
            bg_inst_floats,
            listed_bg_floats,
            deco_floats,
            fg_floats,
            image_floats,
            image_draw_order,
            image_layers,
            active_screen,
            viewport_width,
            viewport_height,
            cell_width,
            cell_height,
            buf_idx,
            deco_buf_idx,
        } = layers;
        let vp_w = gl_f32_i32(viewport_width);
        let vp_h = gl_f32_i32(viewport_height);
        let uniforms = BackgroundInstanceUniforms {
            vp_w,
            vp_h,
            cell_width,
            cell_height,
        };
        // The base fill is underneath everything, the background image
        // included.
        let base_fill_bytes = self.draw_base_fill(gl, vp_w, vp_h, background);
        let bg_image_bytes =
            self.draw_background_image(gl, vp_w, vp_h, bg_image_opacity, bg_image_mode);
        let image_pass = |range: &std::ops::Range<usize>| ImagePass {
            vert_floats: image_floats,
            draw_order: image_draw_order,
            screen: active_screen,
            range: range.clone(),
        };

        self.draw_images(
            gl,
            image_pass(&image_layers.below_background),
            vp_w,
            vp_h,
            buf_idx,
        );
        // The choice is per pane, as in kitty, which blends every cell
        // background once any layer is drawn. With a background image or any
        // below-background image in the pane, every listed cell composites
        // over what is beneath it, whether or not an image covers that cell.
        // Otherwise a listed cell replaces what lies under it and shows
        // exactly its listed opacity.
        let listed_blend =
            if self.bg_img_texture.is_some() || !image_layers.below_background.is_empty() {
                RangeBlend::Over
            } else {
                RangeBlend::Replace
            };
        self.draw_background_instanced(
            gl,
            BgInstanceRanges {
                total_floats: bg_inst_floats,
                listed_floats: listed_bg_floats,
                listed_blend,
            },
            uniforms,
            buf_idx,
        );
        self.draw_images(
            gl,
            image_pass(&image_layers.below_text),
            vp_w,
            vp_h,
            buf_idx,
        );
        self.draw_decorations(gl, deco_floats, vp_w, vp_h, deco_buf_idx);
        self.draw_foreground(gl, fg_floats, vp_w, vp_h, buf_idx);
        self.draw_images(
            gl,
            image_pass(&image_layers.above_text),
            vp_w,
            vp_h,
            buf_idx,
        );
        base_fill_bytes.saturating_add(bg_image_bytes)
    }

    /// Execute one image pass.
    ///
    /// Draws one textured quad per entry of `pass.range`, a range of
    /// `pass.draw_order` — the authoritative `(z, image id, instance)` order
    /// computed by [`super::image_geometry::build_image_verts`] — so that
    /// higher z-index images render on top of lower ones, and so the draw
    /// order is guaranteed to match the vertex slab order. Program, vertex
    /// array, buffer and texture-unit state are bound once per pass; an empty
    /// range binds and draws nothing.
    fn draw_images(&self, gl: &Gl<'_>, pass: ImagePass<'_>, vp_w: f32, vp_h: f32, buf_idx: usize) {
        let ImagePass {
            vert_floats,
            draw_order,
            screen,
            range,
        } = pass;
        let (Some(prog), Some(vao), Some(vbo)) =
            (self.img_program, self.img_vao, self.img_vbo[buf_idx])
        else {
            return;
        };

        if vert_floats == 0 {
            return;
        }
        let Some(entries) = draw_order.get(range.clone()).filter(|e| !e.is_empty()) else {
            return;
        };

        // How many quads do we have in the buffer?
        let total_quads = vert_floats / (VERTS_PER_QUAD * IMG_VERTEX_FLOATS);
        if total_quads == 0 {
            return;
        }

        unsafe {
            gl.use_program(Some(prog));
            if let Some(loc) = &self.img_u_viewport {
                gl.uniform_2_f32(Some(loc), vp_w, vp_h);
            }
            if let Some(loc) = &self.img_u_image {
                gl.uniform_1_i32(Some(loc), 1); // TEXTURE1
            }
            gl.active_texture(glow::TEXTURE1);
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            setup_img_attribs(gl);
        }

        // Draw one quad (6 vertices) per PLACEMENT, in draw order.
        // `build_image_verts` emits quads in this exact same order, so vertex
        // slab N corresponds to `draw_order[N]`; the pass starts at slab
        // `range.start`. The texture lookup
        // key is `entry.image_id` (the underlying pixel data), not
        // `entry.instance_id` — several placements may share
        // one uploaded texture.
        let mut quad_idx = gl_i32(range.start);
        for entry in entries {
            let Some(tex) = self
                .image_textures
                .get(&ImageKey::new(screen, entry.image_id))
            else {
                // Texture not uploaded yet (race) — skip.
                quad_idx += 1;
                continue;
            };
            if quad_idx >= gl_i32(total_quads) {
                break;
            }
            let first_vertex = quad_idx * gl_i32(VERTS_PER_QUAD);
            unsafe {
                gl.bind_texture(glow::TEXTURE_2D, Some(tex.texture));
                gl.draw_arrays(glow::TRIANGLES, first_vertex, gl_i32(VERTS_PER_QUAD));
            }
            quad_idx += 1;
        }

        unsafe {
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.use_program(None);
        }
    }

    /// Execute the instanced background draw call.
    ///
    /// Each instance is one cell-sized quad; the instance buffer provides the
    /// grid position and resolved RGBA color.  The alpha is final: only cells
    /// whose background differs from the pane's default have an instance (see
    /// `BG_INSTANCE_FLOATS`), and each is opaque unless a program listed its
    /// colour as transparent, in which case it carries the listed opacity.
    /// The default background's own opacity is the base fill's.
    ///
    /// The buffer holds the opaque cells first and the listed-opacity cells
    /// after them (see [`BgInstanceRanges`]). The opaque cells are one draw
    /// with the state the pane already has. The listed cells are a second draw
    /// from the same buffer, started by moving the instance attribute pointer
    /// to the range, and blended as `ranges.listed_blend` says.
    fn draw_background_instanced(
        &self,
        gl: &Gl<'_>,
        ranges: BgInstanceRanges,
        uniforms: BackgroundInstanceUniforms,
        buf_idx: usize,
    ) {
        let BackgroundInstanceUniforms {
            vp_w,
            vp_h,
            cell_width,
            cell_height,
        } = uniforms;
        let (Some(prog), Some(vao), Some(unit_vbo), Some(inst_vbo)) = (
            self.bg_inst_program,
            self.bg_inst_vao,
            self.bg_unit_quad_vbo,
            self.bg_inst_vbo[buf_idx],
        ) else {
            return;
        };

        let total_count = ranges.total_floats / BG_INSTANCE_FLOATS;
        if total_count == 0 {
            return;
        }
        let listed_count = (ranges.listed_floats / BG_INSTANCE_FLOATS).min(total_count);
        let opaque_count = total_count - listed_count;

        unsafe {
            gl.use_program(Some(prog));
            if let Some(loc) = &self.bg_inst_u_viewport {
                gl.uniform_2_f32(Some(loc), vp_w, vp_h);
            }
            if let Some(loc) = &self.bg_inst_u_cell_width {
                gl.uniform_1_f32(Some(loc), cell_width);
            }
            if let Some(loc) = &self.bg_inst_u_cell_height {
                gl.uniform_1_f32(Some(loc), cell_height);
            }
            gl.bind_vertex_array(Some(vao));
            if opaque_count > 0 {
                // Re-bind both buffers into the VAO for this draw call.
                setup_bg_inst_attribs(gl, unit_vbo, inst_vbo, 0);
                gl.draw_arrays_instanced(glow::TRIANGLES, 0, 6, gl_i32(opaque_count));
            }
            if listed_count > 0 {
                // Start the instance attributes at the listed range: the
                // portable way to draw part of an instance buffer (there is no
                // base-instance parameter in GL ES 3 or GL 3.3).
                setup_bg_inst_attribs(gl, unit_vbo, inst_vbo, opaque_count);
                match ranges.listed_blend {
                    RangeBlend::Replace => {
                        gl.disable(glow::BLEND);
                        gl.draw_arrays_instanced(glow::TRIANGLES, 0, 6, gl_i32(listed_count));
                        gl.enable(glow::BLEND);
                    }
                    RangeBlend::Over => {
                        gl.draw_arrays_instanced(glow::TRIANGLES, 0, 6, gl_i32(listed_count));
                    }
                }
            }
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }

    /// Execute the decoration draw call (underlines, strikethrough, cursor,
    /// selection highlights).
    fn draw_decorations(
        &self,
        gl: &Gl<'_>,
        vert_floats: usize,
        vp_w: f32,
        vp_h: f32,
        buf_idx: usize,
    ) {
        let (Some(prog), Some(vao), Some(vbo)) =
            (self.deco_program, self.deco_vao, self.deco_vbo[buf_idx])
        else {
            return;
        };

        if vert_floats == 0 {
            return;
        }

        let vertex_count = gl_i32(vert_floats / DECO_VERTEX_FLOATS);

        unsafe {
            gl.use_program(Some(prog));
            if let Some(loc) = &self.deco_u_viewport {
                gl.uniform_2_f32(Some(loc), vp_w, vp_h);
            }
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            setup_deco_attribs(gl);
            gl.draw_arrays(glow::TRIANGLES, 0, vertex_count);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }

    /// Execute the instanced foreground draw call.
    fn draw_foreground(
        &self,
        gl: &Gl<'_>,
        instance_floats: usize,
        vp_w: f32,
        vp_h: f32,
        buf_idx: usize,
    ) {
        let (Some(prog), Some(vao), Some(unit_vbo), Some(inst_vbo), Some(tex)) = (
            self.fg_program,
            self.fg_vao,
            self.bg_unit_quad_vbo,
            self.fg_vbo[buf_idx],
            self.atlas_texture,
        ) else {
            return;
        };

        let instance_count = instance_floats / FG_INSTANCE_FLOATS;
        if instance_count == 0 {
            return;
        }

        unsafe {
            gl.use_program(Some(prog));
            if let Some(loc) = &self.fg_u_viewport {
                gl.uniform_2_f32(Some(loc), vp_w, vp_h);
            }
            if let Some(loc) = &self.fg_u_atlas {
                gl.uniform_1_i32(Some(loc), 0); // TEXTURE0
            }
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.bind_vertex_array(Some(vao));
            // Re-bind both buffers into the VAO for this draw call.
            setup_fg_inst_attribs(gl, unit_vbo, inst_vbo);
            gl.draw_arrays_instanced(glow::TRIANGLES, 0, 6, gl_i32(instance_count));
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(None);
        }
    }

    /// Load (or replace) the background image texture from a file path.
    ///
    /// Decodes the image with the `image` crate (supports PNG, JPEG, WebP,
    /// and GIF), converts to RGBA8, and uploads to a GL texture.
    /// Any previously loaded texture is deleted first.
    ///
    /// # Errors
    ///
    /// Returns [`GpuInitError`] if the file cannot be read or decoded, or if
    /// a GL texture object cannot be created.
    pub fn update_background_image(
        &mut self,
        gl: &Gl<'_>,
        path: &std::path::Path,
    ) -> Result<(), GpuInitError> {
        // Delete any previously-loaded texture.
        self.clear_background_image(gl);

        // Decode the image file.
        let img = image::open(path)
            .map_err(|e| TextureUploadError::ImageDecode {
                path: path.to_path_buf(),
                source: e,
            })?
            .into_rgba8();
        let (w, h) = (img.width(), img.height());
        let pixels = img.into_raw();

        // Upload to GL.
        let tex = unsafe {
            gl.create_texture()
                .map_err(|e| TextureUploadError::CreateTexture {
                    label: "bg_img",
                    message: e,
                })?
        };

        let wi = gl_i32_u32(w);
        let hi = gl_i32_u32(h);

        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR.cast_signed(),
            );
            // REPEAT so tile mode works; clamped modes stay in [0,1] UV anyway.
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::REPEAT.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::REPEAT.cast_signed(),
            );
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA.cast_signed(),
                wi,
                hi,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&pixels)),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        self.bg_img_texture = Some(tex);
        self.bg_img_size = Some((w, h));
        Ok(())
    }

    /// Delete the current background image texture.
    ///
    /// After this call, `draw_background_image`
    /// is a no-op until a new image is loaded.
    pub fn clear_background_image(&mut self, gl: &Gl<'_>) {
        if let Some(tex) = self.bg_img_texture.take() {
            unsafe { gl.delete_texture(tex) };
        }
        self.bg_img_size = None;
    }

    /// Draw the pane base fill: one quad covering the whole GL viewport in
    /// the pane's effective default-background colour (an OSC 11 override, or
    /// the foreground under DECSCNM).
    ///
    /// Issues **no GL call** when `background.base_fill` is `None`, so the
    /// no-override frame is byte-for-byte what it was before this pass
    /// existed.
    ///
    /// Reuses the decoration program and VAO, whose fragment stage emits
    /// `vec4(rgb * a, a)`, with `a` set to the pane's background opacity.
    /// This is where the pane's default-background opacity is applied: cells
    /// with the pane's default background emit no instance, and every other
    /// cell background is drawn over the fill (opaque, or with the opacity a
    /// program listed for its colour). The fill itself is drawn with blending
    /// off, so it shows its colour at exactly its opacity. The quad is uploaded to its own
    /// [`Self::base_fill_vbo`], never to `deco_vbo`, so the decoration
    /// buffer's double-buffer and orphan bookkeeping is untouched.
    ///
    /// The quad spans `(0, 0)..(vp_w, vp_h)`, the full viewport of the
    /// pane's paint callback, which includes the sub-cell remainder to the
    /// right of and below the cell grid.
    ///
    /// Returns the exact bytes uploaded to [`Self::base_fill_vbo`], `0` when no GL call was made.
    fn draw_base_fill(&self, gl: &Gl<'_>, vp_w: f32, vp_h: f32, background: PaneBackground) -> u64 {
        let Some([r, g, b]) = background.base_fill else {
            return 0;
        };
        let (Some(prog), Some(vao), Some(vbo)) =
            (self.deco_program, self.deco_vao, self.base_fill_vbo)
        else {
            return 0;
        };

        // A stack array, not a `Vec`: this runs on every draw that has an
        // override, and the quad is a fixed 6 vertices.
        let quad = quad_vertices(0.0, 0.0, vp_w, vp_h, [r, g, b, background.opacity]);
        let bytes = verts_as_bytes(&quad);

        unsafe {
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);

            gl.use_program(Some(prog));
            if let Some(loc) = &self.deco_u_viewport {
                gl.uniform_2_f32(Some(loc), vp_w, vp_h);
            }
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            setup_deco_attribs(gl);
            // Replace, never blend: the fill shows its own colour at its own
            // opacity. Blended over the panel fill beneath it (the window
            // theme's background at the window opacity) that colour would
            // bleed through in proportion to the fill's transparency.
            gl.disable(glow::BLEND);
            gl.draw_arrays(glow::TRIANGLES, 0, gl_i32(VERTS_PER_QUAD));
            gl.enable(glow::BLEND);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }

        bytes.len().value_as::<u64>().unwrap_or(0)
    }

    /// Draw the background image quad.
    ///
    /// UV coordinates are computed from the fit mode:
    /// - **Fill**: stretch to fill the viewport (UV [0,1]² — may distort).
    /// - **Fit**: letterbox/pillarbox to preserve aspect ratio.
    /// - **Cover**: crop to fill viewport without distortion (center-crop).
    /// - **Tile**: repeat at native pixel scale.
    ///
    /// Skips if no texture is loaded (`bg_img_texture` is `None`).
    ///
    /// Returns the exact bytes uploaded to [`Self::bg_img_vbo`], `0` when no texture is loaded and nothing was uploaded.
    fn draw_background_image(
        &self,
        gl: &Gl<'_>,
        vp_w: f32,
        vp_h: f32,
        opacity: f32,
        mode: freminal_common::config::BackgroundImageMode,
    ) -> u64 {
        let (Some(prog), Some(vao), Some(vbo), Some(tex), Some((img_w, img_h))) = (
            self.bg_img_program,
            self.bg_img_vao,
            self.bg_img_vbo,
            self.bg_img_texture,
            self.bg_img_size,
        ) else {
            return 0;
        };

        // Compute quad position and UV rectangle based on fit mode.
        let geom = compute_bg_uvs(vp_w, vp_h, img_w, img_h, mode);
        let (x0, y0, x1, y1) = geom.pos;
        let (u0, v0, u1, v1) = geom.uv;

        // Background image quad (pixel coords for position, texture coords for UV).
        // Layout: vec2 pos (pixels), vec2 uv — 6 vertices (2 triangles).
        #[rustfmt::skip]
        let quad: [f32; 24] = [
            // pos (pixels)      uv
            x0,  y0,             u0, v0,
            x1,  y0,             u1, v0,
            x0,  y1,             u0, v1,
            x1,  y0,             u1, v0,
            x1,  y1,             u1, v1,
            x0,  y1,             u0, v1,
        ];

        let bytes = unsafe {
            std::slice::from_raw_parts(quad.as_ptr().cast::<u8>(), std::mem::size_of_val(&quad))
        };

        unsafe {
            // Upload quad vertices.
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);

            gl.use_program(Some(prog));
            if let Some(loc) = &self.bg_img_u_viewport {
                gl.uniform_2_f32(Some(loc), vp_w, vp_h);
            }
            if let Some(loc) = &self.bg_img_u_opacity {
                gl.uniform_1_f32(Some(loc), opacity);
            }
            if let Some(loc) = &self.bg_img_u_image {
                gl.uniform_1_i32(Some(loc), 2); // TEXTURE2
            }

            gl.active_texture(glow::TEXTURE2);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            setup_img_attribs(gl);
            gl.draw_arrays(glow::TRIANGLES, 0, 6);

            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.use_program(None);
        }

        bytes.len().value_as::<u64>().unwrap_or(0)
    }

    /// Free all GPU resources.
    ///
    /// Requires the owning window's GL context to be current. Production code
    /// does not call this directly: a pane's `RenderState` retires its
    /// renderer into the window's [`GlRetireQueue`] when dropped, and the
    /// queue's `drain` (top of `App::update`, or window teardown) calls this
    /// with the context current. See [`super::retire`]. Idempotent, and
    /// resets the renderer to [`GlInitState::Uninitialized`] (clearing a
    /// latched failure).
    pub fn destroy(&mut self, gl: &Gl<'_>) {
        self.release_gl_objects(gl);
        self.init_state = GlInitState::Uninitialized;
    }

    /// Delete every GL object this renderer owns, whatever its init state.
    ///
    /// Deliberately **not** guarded by the init state: a renderer whose
    /// `init` failed partway owns the objects its passes had already created,
    /// and those must be deleted too. Idempotent -- every
    /// handle is `take()`n -- so it is safe to run on a clean renderer, where
    /// it issues no GL call. Needs the owning context current.
    pub fn release_gl_objects(&mut self, gl: &Gl<'_>) {
        unsafe {
            // Instanced background resources.
            if let Some(p) = self.bg_inst_program.take() {
                gl.delete_program(p);
            }
            if let Some(v) = self.bg_inst_vao.take() {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.bg_unit_quad_vbo.take() {
                gl.delete_buffer(b);
            }
            for slot in &mut self.bg_inst_vbo {
                if let Some(b) = slot.take() {
                    gl.delete_buffer(b);
                }
            }
            // Decoration resources.
            if let Some(p) = self.deco_program.take() {
                gl.delete_program(p);
            }
            if let Some(v) = self.deco_vao.take() {
                gl.delete_vertex_array(v);
            }
            for slot in &mut self.deco_vbo {
                if let Some(b) = slot.take() {
                    gl.delete_buffer(b);
                }
            }
            if let Some(b) = self.base_fill_vbo.take() {
                gl.delete_buffer(b);
            }
            self.deco_vbo_allocated_bytes = [0, 0];
            // Foreground resources.
            if let Some(p) = self.fg_program.take() {
                gl.delete_program(p);
            }
            if let Some(v) = self.fg_vao.take() {
                gl.delete_vertex_array(v);
            }
            for slot in &mut self.fg_vbo {
                if let Some(b) = slot.take() {
                    gl.delete_buffer(b);
                }
            }
            if let Some(t) = self.atlas_texture.take() {
                gl.delete_texture(t);
            }
            // Image resources.
            if let Some(p) = self.img_program.take() {
                gl.delete_program(p);
            }
            if let Some(v) = self.img_vao.take() {
                gl.delete_vertex_array(v);
            }
            for slot in &mut self.img_vbo {
                if let Some(b) = slot.take() {
                    gl.delete_buffer(b);
                }
            }
            for tex in self.image_textures.drain() {
                gl.delete_texture(tex.1.texture);
            }
            // Background image resources.
            if let Some(p) = self.bg_img_program.take() {
                gl.delete_program(p);
            }
            if let Some(v) = self.bg_img_vao.take() {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.bg_img_vbo.take() {
                gl.delete_buffer(b);
            }
            if let Some(t) = self.bg_img_texture.take() {
                gl.delete_texture(t);
            }
        }
        // The texture is gone; a stale size would make the next background
        // image load believe it can reuse it.
        self.bg_img_size = None;

        // Destroy every still-pending GPU timing query handle
        // (including a half-issued in-flight pair) before this pane's GL
        // resources are torn down. Idempotent: `shutdown` takes the handles.
        #[cfg(feature = "gpu-profiling")]
        self.gpu_profile.shutdown(gl);
    }

    /// Take this pane's GPU timing flush report, if one is due.
    ///
    /// Callers (`gui::terminal::widget`) call this right after invoking
    /// [`Self::draw_with_verts`] or [`Self::draw_with_cursor_only_update`],
    /// exactly mirroring how `LiveRenderProfile::take_flush_signal` is
    /// consumed right after that draw call finishes. `None` means no flush
    /// is due this call (the common case); `Some` hands back a snapshot
    /// the caller logs with its own pane id, since `TerminalRenderer` has
    /// no pane id of its own to attach.
    #[cfg(feature = "gpu-profiling")]
    #[must_use]
    pub fn take_gpu_timing_flush(&mut self) -> Option<GpuTimingReport> {
        self.gpu_profile
            .take_flush_signal()
            .then(|| self.gpu_profile.report())
    }
}

// ---------------------------------------------------------------------------
//  Vertex attribute setup helpers
// ---------------------------------------------------------------------------

/// Configure vertex attributes for the instanced background shader.
///
/// Binds the static unit-quad VBO to location 0 (per-vertex, divisor 0)
/// and the instance VBO to locations 1–2 (per-instance, divisor 1).
///
/// - Location 0: `vec2 a_pos`       (unit quad)      — divisor 0
/// - Location 1: `vec2 a_cell_pos`  (col, row)       — divisor 1
/// - Location 2: `vec4 a_bg_color`  (r, g, b, a)     — divisor 1
///
/// The instance attributes start at instance `first_instance` of the buffer, so
/// a draw of `n` instances covers `first_instance..first_instance + n`.
unsafe fn setup_bg_inst_attribs(
    gl: &Gl<'_>,
    unit_quad_vbo: glow::Buffer,
    instance_vbo: glow::Buffer,
    first_instance: usize,
) {
    let f = gl_i32(size_of::<f32>());
    let inst_stride = gl_i32(BG_INSTANCE_FLOATS * size_of::<f32>());
    let start = gl_i32(first_instance * BG_INSTANCE_FLOATS * size_of::<f32>());

    unsafe {
        // Location 0: unit-quad vertex position (per-vertex).
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(unit_quad_vbo));
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 2 * f, 0);
        gl.vertex_attrib_divisor(0, 0);

        // Locations 1–2: instance data (per-instance).
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(instance_vbo));
        // Location 1: vec2 a_cell_pos (col, row).
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, inst_stride, start);
        gl.vertex_attrib_divisor(1, 1);
        // Location 2: vec4 a_bg_color (r, g, b, a).
        gl.enable_vertex_attrib_array(2);
        gl.vertex_attrib_pointer_f32(2, 4, glow::FLOAT, false, inst_stride, start + 2 * f);
        gl.vertex_attrib_divisor(2, 1);
    }
}

/// Configure vertex attributes for the decoration shader.
///
/// Layout: `location 0 = vec2 pos, location 1 = vec4 color`.
/// Stride = `DECO_VERTEX_FLOATS * 4` bytes.
///
/// Used for underlines, strikethrough, cursor, and selection highlight quads.
unsafe fn setup_deco_attribs(gl: &Gl<'_>) {
    let stride = gl_i32(DECO_VERTEX_FLOATS * size_of::<f32>());
    let offset_c2 = gl_i32(2 * size_of::<f32>());
    unsafe {
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, stride, offset_c2);
    }
}

/// Configure vertex attributes for the instanced foreground shader.
///
/// Binds the static unit-quad VBO to location 0 (per-vertex, divisor 0)
/// and the instance VBO to locations 1–5 (per-instance, divisor 1).
///
/// - Location 0: `vec2  a_pos`          (unit quad)       — divisor 0
/// - Location 1: `vec2  a_glyph_origin` (pixel position)  — divisor 1
/// - Location 2: `vec2  a_glyph_size`   (pixel size)      — divisor 1
/// - Location 3: `vec4  a_uv_rect`      (u0, v0, u1, v1)  — divisor 1
/// - Location 4: `vec4  a_fg_color`     (r, g, b, a)      — divisor 1
/// - Location 5: `float a_is_color`     (1.0 or 0.0)      — divisor 1
///
/// `pub(super)` so sibling passes under `renderer/` (e.g.
/// [`super::toast_text_pass`], which draws toast label/icon text through
/// this same instanced foreground shader) can reuse this attribute binder
/// instead of duplicating it.
pub(super) unsafe fn setup_fg_inst_attribs(
    gl: &Gl<'_>,
    unit_quad_vbo: glow::Buffer,
    instance_vbo: glow::Buffer,
) {
    let f = gl_i32(size_of::<f32>());
    let inst_stride = gl_i32(FG_INSTANCE_FLOATS * size_of::<f32>());

    unsafe {
        // Location 0: unit-quad vertex position (per-vertex).
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(unit_quad_vbo));
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 2 * f, 0);
        gl.vertex_attrib_divisor(0, 0);

        // Locations 1–5: instance data (per-instance).
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(instance_vbo));
        // Location 1: vec2 a_glyph_origin (glyph_x, glyph_y).
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, inst_stride, 0);
        gl.vertex_attrib_divisor(1, 1);
        // Location 2: vec2 a_glyph_size (glyph_w, glyph_h).
        gl.enable_vertex_attrib_array(2);
        gl.vertex_attrib_pointer_f32(2, 2, glow::FLOAT, false, inst_stride, 2 * f);
        gl.vertex_attrib_divisor(2, 1);
        // Location 3: vec4 a_uv_rect (u0, v0, u1, v1).
        gl.enable_vertex_attrib_array(3);
        gl.vertex_attrib_pointer_f32(3, 4, glow::FLOAT, false, inst_stride, 4 * f);
        gl.vertex_attrib_divisor(3, 1);
        // Location 4: vec4 a_fg_color (r, g, b, a).
        gl.enable_vertex_attrib_array(4);
        gl.vertex_attrib_pointer_f32(4, 4, glow::FLOAT, false, inst_stride, 8 * f);
        gl.vertex_attrib_divisor(4, 1);
        // Location 5: float a_is_color.
        gl.enable_vertex_attrib_array(5);
        gl.vertex_attrib_pointer_f32(5, 1, glow::FLOAT, false, inst_stride, 12 * f);
        gl.vertex_attrib_divisor(5, 1);
    }
}

/// Configure vertex attributes for the image shader.
///
/// Layout: `location 0 = vec2 pos, location 1 = vec2 uv`.
/// Stride = `IMG_VERTEX_FLOATS * 4` bytes.
unsafe fn setup_img_attribs(gl: &Gl<'_>) {
    let stride = gl_i32(IMG_VERTEX_FLOATS * size_of::<f32>());
    let f = gl_i32(size_of::<f32>());
    unsafe {
        gl.enable_vertex_attrib_array(0);
        gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, stride, 0);
        gl.enable_vertex_attrib_array(1);
        gl.vertex_attrib_pointer_f32(1, 2, glow::FLOAT, false, stride, 2 * f);
    }
}

// ---------------------------------------------------------------------------
//  Shader compilation helper
// ---------------------------------------------------------------------------

/// Compile and link a GLSL program from vertex and fragment source strings.
///
/// `pub(super)` so sibling passes under `renderer/` (e.g. [`super::toast_pass`])
/// can reuse the same compile/link error handling instead of duplicating it.
pub(super) fn compile_program(
    gl: &Gl<'_>,
    vert_src: &str,
    frag_src: &str,
    label: &'static str,
) -> Result<glow::Program, ShaderCompileError> {
    unsafe {
        let vert = compile_shader(gl, glow::VERTEX_SHADER, vert_src, label)?;
        let frag = match compile_shader(gl, glow::FRAGMENT_SHADER, frag_src, label) {
            Ok(frag) => frag,
            Err(e) => {
                // The vertex shader exists; nothing else will delete it.
                gl.delete_shader(vert);
                return Err(e);
            }
        };

        let program = match gl.create_program() {
            Ok(program) => program,
            Err(message) => {
                gl.delete_shader(vert);
                gl.delete_shader(frag);
                return Err(ShaderCompileError::CreateProgram { label, message });
            }
        };
        gl.attach_shader(program, vert);
        gl.attach_shader(program, frag);
        gl.link_program(program);

        if !gl.get_program_link_status(program) {
            let info = gl.get_program_info_log(program);
            gl.delete_program(program);
            gl.delete_shader(vert);
            gl.delete_shader(frag);
            return Err(ShaderCompileError::Link { label, info });
        }

        gl.delete_shader(vert);
        gl.delete_shader(frag);
        Ok(program)
    }
}

/// Compile a single GLSL shader stage.
unsafe fn compile_shader(
    gl: &Gl<'_>,
    shader_type: u32,
    src: &str,
    label: &'static str,
) -> Result<glow::Shader, ShaderCompileError> {
    unsafe {
        let shader = gl
            .create_shader(shader_type)
            .map_err(|e| ShaderCompileError::CreateShader { label, message: e })?;
        gl.shader_source(shader, src);
        gl.compile_shader(shader);

        if !gl.get_shader_compile_status(shader) {
            let info = gl.get_shader_info_log(shader);
            gl.delete_shader(shader);
            return Err(ShaderCompileError::Compile { label, info });
        }
        Ok(shader)
    }
}

// ---------------------------------------------------------------------------
//  GPU upload helpers
// ---------------------------------------------------------------------------

/// Synchronise `atlas`'s CPU-side pixel data to `texture` on the GPU.
///
/// The single implementation shared by every glyph atlas: the terminal
/// renderer's via [`TerminalRenderer::sync_atlas`], and the toast text
/// pass's, which owns a separate texture and atlas entirely.
///
/// Those two copies were collapsed into this one function. There used to be a
/// hand-maintained copy in `toast_text_pass`, whose own doc comment
/// explained that it was "reproduced here (rather than reused) because that
/// method is private to `TerminalRenderer` and bound to its own
/// `atlas_texture` field". Parameterising on the texture removes that reason
/// — and the copy had already drifted: the stale-dirty-rect defect was
/// fixed in one copy and not the other. Fixing that bug twice would have
/// left in place the thing that caused it.
///
/// Two upload modes:
///
/// - **Full** (`needs_full_reupload`), one `tex_image_2d` over the whole
///   atlas. Because that covers every pixel, any rects queued beforehand are
///   redundant by construction and are dropped here — omitting that was a
///   past defect, which made the *next* frame re-upload each of those
///   glyphs individually.
/// - **Delta**, one `tex_sub_image_2d` per queued dirty rect.
///
/// Returns `(full_bytes, subrect_bytes)`: the exact size of
/// the slice handed to `tex_image_2d` in the full-upload arm, or the sum
/// of every `extract_atlas_rect` slice handed to `tex_sub_image_2d` in the
/// delta arm. Exactly one of the pair is nonzero for any given call --
/// the two arms are mutually exclusive -- except when `atlas.pixels()` or
/// every queued rect happens to be empty, in which case both are `0`.
/// Computed unconditionally (not `frame-profiling`-gated): both counts are
/// already-materialized slice lengths this function needs no extra work
/// to observe, and this is also the single implementation the toast text
/// pass shares (see this function's own doc above) -- that caller simply
/// discards the return, exactly as it discarded `()` before the byte count was added.
pub(super) fn sync_atlas_to_texture(
    gl: &Gl<'_>,
    texture: glow::Texture,
    atlas: &mut GlyphAtlas,
) -> (u64, u64) {
    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
    }

    let size = gl_i32_u32(atlas.size());

    let (full_bytes, subrect_bytes) = if atlas.needs_full_reupload() {
        let pixels = atlas.pixels();
        let full_bytes = pixels.len().value_as::<u64>().unwrap_or(0);
        unsafe {
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA.cast_signed(),
                size,
                size,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(pixels)),
            );
        }

        // Redundant by construction: see this function's doc comment.
        drop(atlas.take_dirty_rects());
        (full_bytes, 0)
    } else {
        let mut subrect_bytes: u64 = 0;
        for rect in atlas.take_dirty_rects() {
            let rx = gl_i32_u32(rect.x);
            let ry = gl_i32_u32(rect.y);
            let rw = gl_i32_u32(rect.width);
            let rh = gl_i32_u32(rect.height);

            let sub_pixels = extract_atlas_rect(atlas.pixels(), atlas.size(), &rect);
            subrect_bytes =
                subrect_bytes.saturating_add(sub_pixels.len().value_as::<u64>().unwrap_or(0));

            unsafe {
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    rx,
                    ry,
                    rw,
                    rh,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&sub_pixels)),
                );
            }
        }
        (0, subrect_bytes)
    };

    unsafe {
        gl.bind_texture(glow::TEXTURE_2D, None);
    }

    (full_bytes, subrect_bytes)
}

/// The payload size at or below which
/// [`TerminalRenderer::upload_deco_verts`] reuses the slot's existing
/// allocation instead of orphaning it.
///
/// An orphan exists to avoid a sync stall on a buffer the GPU may still be
/// reading, at the price of making the driver retire the old store and
/// allocate a new one. At the decoration buffer's idle floor — the 144-byte
/// cursor quad — that trade is the wrong way round, and the double-buffer
/// index has already removed the stall it was insuring against.
///
/// 4 KiB is chosen as a bound comfortably above the decoration buffer's
/// realistic idle and light-decoration sizes while remaining far below the
/// bulk uploads (measured at 99,840 bytes for an 80x24 grid) where orphaning
/// is unambiguously right. It is **not** a measured optimum: see this
/// "GPU buffer orphaning" section of `Documents/DESIGN_DECISIONS.md`
/// ("Damage Model"), which records that the prize is one zero-byte GL call per gated upload plus an
/// unmeasured amount of driver allocator churn.
pub(super) const SMALL_UPLOAD_ORPHAN_THRESHOLD_BYTES: usize = 4096;

/// Upload a `&[f32]` to a VBO using the orphan-then-write pattern.
///
/// `pub(super)` so sibling passes under `renderer/` (e.g. [`super::toast_pass`])
/// can reuse the same orphan-then-write upload instead of duplicating it.
///
/// Returns the exact bytes handed to `buffer_sub_data_u8_slice` --
/// `verts`'s own byte length, `0` if `verts` was empty (no GL
/// call at all). The preceding `buffer_data_size` orphan call transfers no
/// payload of its own (it only sizes the store) and is deliberately never
/// added to this return -- doing so would double-count one real transfer
/// as two. Computed unconditionally, not `frame-profiling`-gated: this is
/// the shared upload primitive every VBO category funnels through
/// (including the toast passes, which discard the return exactly as they
/// discarded `()` before the byte count was added), so gating it would require two
/// diverging copies of this function's body instead of one.
pub(super) fn upload_verts(gl: &Gl<'_>, vbo: glow::Buffer, verts: &[f32]) -> u64 {
    if verts.is_empty() {
        return 0;
    }

    let bytes = verts_as_bytes(verts);

    unsafe {
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        // Orphan the buffer first to avoid sync stalls.
        gl.buffer_data_size(glow::ARRAY_BUFFER, gl_i32(bytes.len()), glow::STREAM_DRAW);
        gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
    }

    bytes.len().value_as::<u64>().unwrap_or(0)
}

/// Write `verts` into a VBO **without** orphaning it first.
///
/// The caller is responsible for knowing that the buffer's existing
/// allocation is at least `size_of_val(verts)` bytes; writing past it is a
/// GL error. Today the only caller is
/// [`TerminalRenderer::upload_deco_verts`], whose doc comment carries the
/// full safety argument for why dropping the orphan is sound here.
///
/// Returns the exact bytes handed to `buffer_sub_data_u8_slice`, `0` if `verts` was empty. There is no orphan call on this path
/// to worry about double-counting -- see [`upload_verts`]'s doc for the
/// general rule.
fn upload_verts_into_existing_allocation(gl: &Gl<'_>, vbo: glow::Buffer, verts: &[f32]) -> u64 {
    if verts.is_empty() {
        return 0;
    }

    let bytes = verts_as_bytes(verts);

    unsafe {
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
        gl.buffer_sub_data_u8_slice(glow::ARRAY_BUFFER, 0, bytes);
        gl.bind_buffer(glow::ARRAY_BUFFER, None);
    }

    bytes.len().value_as::<u64>().unwrap_or(0)
}

/// Reinterpret a `&[f32]` vertex slice as the `&[u8]` the GL calls take.
const fn verts_as_bytes(verts: &[f32]) -> &[u8] {
    // SAFETY: `f32` has no padding and no invalid bit patterns, so any
    // `&[f32]` is a valid `&[u8]` of `size_of_val` bytes over the same
    // lifetime. The returned slice borrows `verts`, so it cannot outlive it.
    unsafe { std::slice::from_raw_parts(verts.as_ptr().cast::<u8>(), std::mem::size_of_val(verts)) }
}

// ---------------------------------------------------------------------------
//  Background image UV computation
// ---------------------------------------------------------------------------

/// Geometry for the background-image fullscreen quad.
struct BgQuadGeometry {
    /// Pixel-space position: (x0, y0, x1, y1).
    pos: (f32, f32, f32, f32),
    /// Texture coordinates: (u0, v0, u1, v1).
    uv: (f32, f32, f32, f32),
}

/// Compute UV rectangle `(u0, v0, u1, v1)` for the background image quad.
///
/// The UV range describes what portion of the image is displayed and how it
/// maps to the viewport. The renderer uses a top-left image-space convention
/// for this path: the origin is the top-left corner and V increases
/// downward, matching images uploaded top-row-first via
/// `image::DynamicImage::into_rgba8`.
///
/// # Return value
///
/// Returns a [`BgQuadGeometry`] containing the pixel-space quad rectangle
/// and the UV rectangle.  For most modes the quad covers the full viewport;
/// for `Fit` mode the quad is shrunk to maintain the image's aspect ratio
/// (letterbox / pillarbox).
///
/// # Modes
///
/// | Mode   | Description                                                   |
/// |--------|---------------------------------------------------------------|
/// | Fill   | Stretch to fill the viewport; may distort the image.         |
/// | Fit    | Letterbox / pillarbox: show the full image without distortion.|
/// | Cover  | Crop to fill the viewport; center-crop; no distortion.       |
/// | Tile   | Repeat at native image resolution.                           |
fn compute_bg_uvs(
    vp_w: f32,
    vp_h: f32,
    img_w: u32,
    img_h: u32,
    mode: freminal_common::config::BackgroundImageMode,
) -> BgQuadGeometry {
    use freminal_common::config::BackgroundImageMode;

    match mode {
        BackgroundImageMode::Fill => {
            // UV covers the entire image regardless of aspect ratio.
            BgQuadGeometry {
                pos: (0.0, 0.0, vp_w, vp_h),
                uv: (0.0, 0.0, 1.0, 1.0),
            }
        }
        BackgroundImageMode::Fit => {
            // Scale uniformly to fit the smaller dimension.
            // The quad is shrunk to maintain the image aspect ratio,
            // producing letterbox (top/bottom bars) or pillarbox
            // (left/right bars).  UVs always span the full image (0..1).
            let img_aspect = img_w.approx_as::<f32>().unwrap_or(0.0)
                / img_h.max(1).approx_as::<f32>().unwrap_or(1.0);
            let vp_aspect = vp_w / vp_h.max(1.0);
            if img_aspect > vp_aspect {
                // Image is wider than viewport: letterbox (top/bottom bars).
                // Width fills viewport; height is scaled down.
                let drawn_h = vp_w / img_aspect;
                let margin = (vp_h - drawn_h) / 2.0;
                BgQuadGeometry {
                    pos: (0.0, margin, vp_w, vp_h - margin),
                    uv: (0.0, 0.0, 1.0, 1.0),
                }
            } else {
                // Image is taller than viewport: pillarbox (left/right bars).
                // Height fills viewport; width is scaled down.
                let drawn_w = vp_h * img_aspect;
                let margin = (vp_w - drawn_w) / 2.0;
                BgQuadGeometry {
                    pos: (margin, 0.0, vp_w - margin, vp_h),
                    uv: (0.0, 0.0, 1.0, 1.0),
                }
            }
        }
        BackgroundImageMode::Cover => {
            // Scale uniformly to fill the larger dimension; center-crop.
            let img_aspect = img_w.approx_as::<f32>().unwrap_or(0.0)
                / img_h.max(1).approx_as::<f32>().unwrap_or(1.0);
            let vp_aspect = vp_w / vp_h.max(1.0);
            if img_aspect > vp_aspect {
                // Image is wider: crop left/right.
                let scale = vp_aspect / img_aspect;
                let margin = (1.0 - scale) / 2.0;
                BgQuadGeometry {
                    pos: (0.0, 0.0, vp_w, vp_h),
                    uv: (margin, 0.0, 1.0 - margin, 1.0),
                }
            } else {
                // Image is taller: crop top/bottom.
                let scale = img_aspect / vp_aspect;
                let margin = (1.0 - scale) / 2.0;
                BgQuadGeometry {
                    pos: (0.0, 0.0, vp_w, vp_h),
                    uv: (0.0, margin, 1.0, 1.0 - margin),
                }
            }
        }
        BackgroundImageMode::Tile => {
            // Repeat at native pixel density.
            let u_repeat = vp_w / img_w.max(1).approx_as::<f32>().unwrap_or(1.0);
            let v_repeat = vp_h / img_h.max(1).approx_as::<f32>().unwrap_or(1.0);
            BgQuadGeometry {
                pos: (0.0, 0.0, vp_w, vp_h),
                uv: (0.0, 0.0, u_repeat, v_repeat),
            }
        }
    }
}

// ---------------------------------------------------------------------------
//  WindowPostRenderer — window-level post-processing pass
// ---------------------------------------------------------------------------

/// Which fragment shader the window post-processing program currently runs.
///
/// The window FBO is only worth having while a user shader is installed: with
/// the passthrough program it adds a full-window copy and a continuous repaint
/// for no visible effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PostProgram {
    /// The built-in passthrough shader.
    Passthrough,
    /// A user fragment shader that compiled successfully.
    User,
}

/// Manages a single window-level post-processing FBO and shader program.
///
/// All panes share one `WindowPostRenderer` (via `Arc<Mutex<…>>`).  When a
/// user GLSL shader is active, each pane's `PaintCallback` renders terminal
/// content into the shared window FBO.  A single window-level `PaintCallback`
/// (registered after the pane loop) then draws the FBO texture through the
/// user shader to egui's framebuffer.
///
/// The FBO is the size of the window, not of the area the panes occupy: the
/// panes draw into it with the viewport and scissor egui set for the screen,
/// which count from the window's corner.
///
/// When no shader is configured the window FBO is `None` and panes render
/// directly to egui's framebuffer (unchanged behaviour).
pub struct WindowPostRenderer {
    /// Where `init` stands: not run, succeeded, or failed (latched).
    init_state: GlInitState,

    // ---- post-processing shader + fullscreen quad ----
    /// Passthrough-or-user post-processing program.
    program: Option<glow::Program>,
    /// Which of the two `program` currently is.
    program_kind: PostProgram,
    /// VAO for the fullscreen NDC quad.
    vao: Option<glow::VertexArray>,
    /// VBO for the fullscreen NDC quad.
    vbo: Option<glow::Buffer>,
    // Uniform locations.
    u_terminal: Option<glow::UniformLocation>,
    u_resolution: Option<glow::UniformLocation>,
    u_time: Option<glow::UniformLocation>,

    // ---- window FBO (created on demand; None = no active shader) ----
    /// Offscreen framebuffer the size of the window; `None` when inactive.
    fbo: Option<glow::Framebuffer>,
    /// Color attachment texture for the FBO.
    fbo_texture: Option<glow::Texture>,
    /// Cached FBO dimensions to detect resizes.
    fbo_size: Option<(i32, i32)>,

    /// Elapsed time accumulator for the `u_time` uniform (seconds).
    time: f32,

    /// Pending shader source to compile on the next `PaintCallback`.
    ///
    /// `Some(Some(src))` → compile `src` as the user fragment shader.
    /// `Some(None)` → revert to passthrough and destroy the FBO; applied
    /// before the panes draw (see [`Self::prepare_for_pane_draws`]).
    /// `None` → no change pending.
    pub pending_shader: Option<Option<String>>,

    /// Most recent shader compile / renderer init error, to be drained by
    /// the main thread and surfaced as a toast.
    ///
    /// Written inside `PaintCallback` closures (which cannot access
    /// `FreminalGui` directly) and read once per frame on the main thread.
    /// Cleared by the reader after consumption.
    pub last_error: Option<String>,

    /// Retired pane renderers awaiting GL destruction.
    ///
    /// Every pane of this window holds a clone of this queue (via its
    /// `RenderState`) and pushes its [`TerminalRenderer`] here when it is
    /// dropped. `WindowPostRenderer` is the carrier because it is the one
    /// per-window, GL-context-scoped object every pane already shares; the
    /// queue itself is its own leaf-locked handle ([`GlRetireQueue`]), so a
    /// push from `Drop` never touches this struct's own mutex. See
    /// [`super::retire`] for the full design.
    retired: GlRetireQueue,
}

impl Default for WindowPostRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowPostRenderer {
    /// Create a new, uninitialized `WindowPostRenderer`.
    ///
    /// GPU resources are created lazily on the first call to [`Self::init`].
    #[must_use]
    pub fn new() -> Self {
        Self {
            init_state: GlInitState::Uninitialized,
            program: None,
            program_kind: PostProgram::Passthrough,
            vao: None,
            vbo: None,
            u_terminal: None,
            u_resolution: None,
            u_time: None,
            fbo: None,
            fbo_texture: None,
            fbo_size: None,
            time: 0.0,
            pending_shader: None,
            last_error: None,
            retired: GlRetireQueue::new(),
        }
    }

    /// A handle to this window's retired-renderer queue.
    ///
    /// Panes clone this at construction so their `RenderState` can retire its
    /// [`TerminalRenderer`] on drop without needing this renderer's lock.
    #[must_use]
    pub fn retire_queue(&self) -> GlRetireQueue {
        self.retired.clone()
    }

    /// Wake this window's event loop whenever one of its panes retires a
    /// renderer, so a frame runs to drain the queue even if the retirement
    /// happens after `App::update` returned (see [`super::retire`], "Waking
    /// the window"). `handle` is the window's repaint handle; it may still be
    /// unpopulated here and is read lazily at wake time.
    pub fn wake_window_on_retire(
        &self,
        handle: std::sync::Arc<
            std::sync::OnceLock<(
                freminal_windowing::RepaintProxy,
                freminal_windowing::WindowId,
            )>,
        >,
    ) {
        self.retired.wake_window_on_retire(handle);
    }

    /// Destroy every pane renderer retired into this window's queue.
    ///
    /// Call with this window's GL context current (e.g. at the top of
    /// `App::update`). Returns how many renderers were destroyed; `0` (and no
    /// GL calls) when nothing was retired, which is the steady state.
    #[must_use]
    pub fn drain_retired(&self, gl: &Gl<'_>) -> usize {
        self.retired.drain(gl)
    }

    /// Whether any pane renderer is waiting in the retire queue for a frame to
    /// destroy it.
    #[must_use]
    pub fn has_pending_retirees(&self) -> bool {
        !self.retired.is_empty()
    }

    /// Return `true` if `init` succeeded.
    #[must_use]
    pub const fn initialized(&self) -> bool {
        self.init_state.is_ready()
    }

    /// Whether a lazy caller should attempt [`Self::init`] now: `false` after
    /// a failed `init`, which is latched rather than retried every frame.
    #[must_use]
    pub const fn should_attempt_init(&self) -> bool {
        self.init_state.should_attempt_init()
    }

    /// Whether this renderer currently owns any GL object (program, VAO, VBO,
    /// or the window FBO and its texture). Excludes the pane-renderer retire
    /// queue, which owns other renderers' objects, not this one's.
    #[must_use]
    pub const fn holds_gl_objects(&self) -> bool {
        self.program.is_some()
            || self.vao.is_some()
            || self.vbo.is_some()
            || self.fbo.is_some()
            || self.fbo_texture.is_some()
    }

    /// Return `true` if a user shader is active (the window FBO is in use).
    ///
    /// When this returns `true`, each pane's `PaintCallback` should render
    /// into the window FBO rather than egui's framebuffer.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.fbo.is_some()
    }

    /// Return the window FBO handle, if active.
    #[must_use]
    pub const fn fbo(&self) -> Option<glow::Framebuffer> {
        self.fbo
    }

    /// Initialise the GPU resources (passthrough shader program + fullscreen quad).
    ///
    /// # Errors
    ///
    /// Returns [`GpuInitError`] if shader compilation or any GL object creation fails.
    /// A failure releases everything this attempt created and is latched
    /// ([`GlInitState::Failed`]); see [`Self::should_attempt_init`].
    pub fn init(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        self.release_gl_objects(gl);
        match self.init_objects(gl) {
            Ok(()) => {
                self.init_state = GlInitState::Ready;
                Ok(())
            }
            Err(e) => {
                self.release_gl_objects(gl);
                self.init_state = GlInitState::Failed;
                Err(e)
            }
        }
    }

    /// Create the passthrough program and fullscreen quad, storing each
    /// handle as it is created so a failure can be cleaned up.
    fn init_objects(&mut self, gl: &Gl<'_>) -> Result<(), GpuInitError> {
        let program = compile_program(
            gl,
            POST_VERT_SRC,
            POST_PASSTHROUGH_FRAG_SRC,
            "wpr_passthrough",
        )?;
        self.program = Some(program);
        self.program_kind = PostProgram::Passthrough;

        self.u_terminal = unsafe { gl.get_uniform_location(program, "u_terminal") };
        self.u_resolution = unsafe { gl.get_uniform_location(program, "u_resolution") };
        self.u_time = unsafe { gl.get_uniform_location(program, "u_time") };

        let vao = unsafe {
            gl.create_vertex_array()
                .map_err(|e| BufferAllocError::new("wpr VAO", e))?
        };
        self.vao = Some(vao);
        let vbo = unsafe {
            gl.create_buffer()
                .map_err(|e| BufferAllocError::new("wpr VBO", e))?
        };
        self.vbo = Some(vbo);

        // Fullscreen NDC quad: two triangles covering [-1,1]².
        // Vertex layout: vec2 pos (NDC), vec2 uv.
        #[rustfmt::skip]
        let quad: [f32; 24] = [
            // pos (NDC)    uv
            -1.0, -1.0,    0.0, 0.0,
             1.0, -1.0,    1.0, 0.0,
            -1.0,  1.0,    0.0, 1.0,
             1.0, -1.0,    1.0, 0.0,
             1.0,  1.0,    1.0, 1.0,
            -1.0,  1.0,    0.0, 1.0,
        ];
        let bytes = unsafe {
            std::slice::from_raw_parts(quad.as_ptr().cast::<u8>(), std::mem::size_of_val(&quad))
        };
        unsafe {
            gl.bind_vertex_array(Some(vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STATIC_DRAW);
            setup_img_attribs(gl); // same layout: vec2 pos, vec2 uv
            gl.bind_vertex_array(None);
        }

        Ok(())
    }

    /// Ensure the window FBO exists and matches `(w, h)` in physical pixels.
    ///
    /// Creates or recreates the FBO when missing or resized.  No-op when the
    /// size has not changed.
    pub fn ensure_fbo(&mut self, gl: &Gl<'_>, w: i32, h: i32) {
        if self.fbo_size == Some((w, h)) {
            return;
        }

        // Delete stale FBO + texture.
        unsafe {
            if let Some(fbo) = self.fbo.take() {
                gl.delete_framebuffer(fbo);
            }
            if let Some(tex) = self.fbo_texture.take() {
                gl.delete_texture(tex);
            }
        }

        // Create the color texture.
        let tex = unsafe {
            match gl.create_texture() {
                Ok(t) => t,
                Err(e) => {
                    error!("WindowPostRenderer::ensure_fbo: create texture: {e}");
                    return;
                }
            }
        };
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MIN_FILTER,
                glow::LINEAR.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_MAG_FILTER,
                glow::LINEAR.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE.cast_signed(),
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE.cast_signed(),
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA.cast_signed(),
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);
        }

        // Create the FBO and attach the texture.
        let fbo = unsafe {
            match gl.create_framebuffer() {
                Ok(f) => f,
                Err(e) => {
                    error!("WindowPostRenderer::ensure_fbo: create framebuffer: {e}");
                    gl.delete_texture(tex);
                    return;
                }
            }
        };
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            if status != glow::FRAMEBUFFER_COMPLETE {
                error!("WindowPostRenderer::ensure_fbo: FBO incomplete (status {status:#x})");
                gl.delete_framebuffer(fbo);
                gl.delete_texture(tex);
                return;
            }
        }

        self.fbo = Some(fbo);
        self.fbo_texture = Some(tex);
        self.fbo_size = Some((w, h));
    }

    /// Queue the removal of the user shader, if there is one to remove.
    ///
    /// With a shader active this queues a clear ([`Self::pending_shader`] =
    /// `Some(None)`). With none active there is nothing to clear and no
    /// passthrough recompile is needed, so any compile that has not yet been
    /// consumed is cancelled instead (`None`).
    pub fn request_shader_clear(&mut self) {
        self.pending_shader = self.is_active().then_some(None);
    }

    /// Initialise the GPU resources if that has not been tried yet.
    ///
    /// A failed `init` is latched: it is reported once (logged and stored in
    /// [`Self::last_error`] for the main thread to surface) and never retried
    /// or re-reported on later frames. Harmless to call every frame.
    fn init_if_needed(&mut self, gl: &Gl<'_>) {
        if self.should_attempt_init()
            && let Err(e) = self.init(gl)
        {
            error!("WindowPostRenderer init failed: {e}");
            self.last_error = Some(format!("Renderer init failed: {e}"));
        }
    }

    /// Get the window FBO ready for the panes that draw next, in the pre-pane
    /// callback of a frame.
    ///
    /// A pending clear is consumed here rather than in the post pass: the
    /// panes choose their render target by [`Self::is_active`] when they
    /// draw, so clearing afterwards would destroy an FBO they had just drawn
    /// into and lose the frame. A clear never creates the FBO; it destroys it
    /// if it exists, and the panes then draw to egui's framebuffer.
    ///
    /// With nothing pending and no active shader there is nothing to prepare:
    /// the callback was registered earlier in the frame, and a deferred action
    /// may have cancelled the change since, so creating the FBO here would
    /// leave the window rendering through it with no shader.
    ///
    /// Otherwise (a pending compile or an active shader) the GPU resources are
    /// initialised first, so that `init` cannot delete an FBO the panes have
    /// already drawn into. If they cannot be initialised the pending compile is
    /// dropped and no FBO is created: the post pass would not composite it. The
    /// FBO is then created or resized to `(w, h)`, the window's size in
    /// physical pixels, cleared to transparent as a whole, and `restore_fbo`
    /// (egui's framebuffer) is bound again for the panes. The scissor test is
    /// left enabled, as egui has it during a paint callback.
    pub fn prepare_for_pane_draws(
        &mut self,
        gl: &Gl<'_>,
        w: i32,
        h: i32,
        restore_fbo: Option<glow::Framebuffer>,
    ) {
        if matches!(self.pending_shader, Some(None)) {
            self.pending_shader = None;
            if self.is_active() {
                self.clear_shader(gl);
            }
            return;
        }
        if self.pending_shader.is_none() && !self.is_active() {
            return;
        }

        self.init_if_needed(gl);
        if !self.initialized() {
            self.pending_shader = None;
            return;
        }

        self.ensure_fbo(gl, w, h);
        if let Some(fbo) = self.fbo {
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
                // `glClear` obeys the scissor, which egui leaves at this
                // callback's clip rectangle.
                gl.disable(glow::SCISSOR_TEST);
                gl.clear_color(0.0, 0.0, 0.0, 0.0);
                gl.clear(glow::COLOR_BUFFER_BIT);
                gl.enable(glow::SCISSOR_TEST);
                // Restore egui's FBO.
                gl.bind_framebuffer(glow::FRAMEBUFFER, restore_fbo);
            }
        }
    }

    /// The window-level post pass, run after the panes have drawn: apply any
    /// pending shader change, then composite the window FBO to egui's
    /// framebuffer (`restore_fbo`) through the program.
    ///
    /// `(w, h)` is the window's size in physical pixels. The quad covers all
    /// of it, so the caller's scissor decides which part changes.
    ///
    /// The lazy init here is a no-op in the normal frame, where
    /// [`Self::prepare_for_pane_draws`] already ran it. It stays because this
    /// callback is registered separately, and a shader change queued between
    /// the two registrations reaches this pass without a pre-pane step.
    ///
    /// A compile failure with no user shader installed before leaves the FBO
    /// created for the attempt behind; it still composites this frame, so the
    /// grid is not lost, and is released right after so the window does not
    /// keep rendering and repainting through a passthrough copy.
    pub fn post_pass(
        &mut self,
        gl: &Gl<'_>,
        w: i32,
        h: i32,
        delta_seconds: f32,
        restore_fbo: Option<glow::Framebuffer>,
    ) {
        self.init_if_needed(gl);
        if !self.initialized() {
            return;
        }

        self.apply_pending_shader(gl, w, h);

        if self.is_active() {
            self.ensure_fbo(gl, w, h);
            // Bind egui's framebuffer as the render target. egui's viewport
            // for this callback is the callback's rectangle; the quad must
            // map the whole FBO onto the whole window.
            unsafe {
                gl.bind_framebuffer(glow::FRAMEBUFFER, restore_fbo);
                gl.viewport(0, 0, w, h);
            }
            let vp_w = w.approx_as::<f32>().unwrap_or(0.0);
            let vp_h = h.approx_as::<f32>().unwrap_or(0.0);
            self.draw_post_pass(gl, vp_w, vp_h, delta_seconds);

            if self.program_kind == PostProgram::Passthrough {
                self.release_window_fbo(gl);
            }
        }
    }

    /// Consume `pending_shader`: compile and install a user shader, or revert
    /// to passthrough. A compile failure is stored in [`Self::last_error`].
    fn apply_pending_shader(&mut self, gl: &Gl<'_>, w: i32, h: i32) {
        match self.pending_shader.take() {
            Some(Some(src)) => {
                if let Err(e) = self.update_shader(gl, &src, w, h) {
                    error!("Shader compilation failed: {e}");
                    self.last_error = Some(format!("Shader compile failed: {e}"));
                }
            }
            Some(None) => self.clear_shader(gl),
            None => {}
        }
    }

    /// Delete the window FBO and its texture, and forget its size.
    fn release_window_fbo(&mut self, gl: &Gl<'_>) {
        if let Some(fbo) = self.fbo.take() {
            unsafe { gl.delete_framebuffer(fbo) };
        }
        if let Some(tex) = self.fbo_texture.take() {
            unsafe { gl.delete_texture(tex) };
        }
        self.fbo_size = None;
        self.time = 0.0;
    }

    /// Compile and install a user fragment shader.
    ///
    /// On success, replaces the current program and ensures the FBO is created
    /// for a window of `vp_w` by `vp_h` pixels.  On failure, keeps the existing
    /// program and returns an error.
    ///
    /// # Errors
    ///
    /// Returns [`GpuInitError`] if shader compilation or linking fails.
    pub fn update_shader(
        &mut self,
        gl: &Gl<'_>,
        frag_src: &str,
        vp_w: i32,
        vp_h: i32,
    ) -> Result<(), GpuInitError> {
        let new_prog = compile_program(gl, POST_VERT_SRC, frag_src, "wpr_user")?;

        let u_terminal = unsafe { gl.get_uniform_location(new_prog, "u_terminal") };
        let u_resolution = unsafe { gl.get_uniform_location(new_prog, "u_resolution") };
        let u_time = unsafe { gl.get_uniform_location(new_prog, "u_time") };

        if let Some(old) = self.program.take() {
            unsafe { gl.delete_program(old) };
        }
        self.program = Some(new_prog);
        self.program_kind = PostProgram::User;
        self.u_terminal = u_terminal;
        self.u_resolution = u_resolution;
        self.u_time = u_time;

        self.ensure_fbo(gl, vp_w, vp_h);
        Ok(())
    }

    /// Revert to passthrough shader and destroy the window FBO.
    ///
    /// After this call [`is_active`](Self::is_active) returns `false` and panes
    /// render directly to egui's framebuffer.
    pub fn clear_shader(&mut self, gl: &Gl<'_>) {
        self.release_window_fbo(gl);

        // Recompile the passthrough shader.
        match compile_program(
            gl,
            POST_VERT_SRC,
            POST_PASSTHROUGH_FRAG_SRC,
            "wpr_passthrough",
        ) {
            Ok(new_prog) => {
                let u_terminal = unsafe { gl.get_uniform_location(new_prog, "u_terminal") };
                let u_resolution = unsafe { gl.get_uniform_location(new_prog, "u_resolution") };
                let u_time = unsafe { gl.get_uniform_location(new_prog, "u_time") };
                if let Some(old) = self.program.take() {
                    unsafe { gl.delete_program(old) };
                }
                self.program = Some(new_prog);
                self.program_kind = PostProgram::Passthrough;
                self.u_terminal = u_terminal;
                self.u_resolution = u_resolution;
                self.u_time = u_time;
            }
            Err(e) => {
                error!("WindowPostRenderer::clear_shader: recompile passthrough failed: {e}");
            }
        }
    }

    /// Apply the post-processing pass to the currently bound framebuffer.
    ///
    /// Samples the window FBO texture (`self.fbo_texture`) through the user
    /// shader.  The caller is responsible for binding egui's framebuffer
    /// before this call and restoring state afterwards.
    ///
    /// Advances `self.time` by `delta_seconds`.
    pub fn draw_post_pass(&mut self, gl: &Gl<'_>, vp_w: f32, vp_h: f32, delta_seconds: f32) {
        let (Some(prog), Some(vao), Some(tex)) = (self.program, self.vao, self.fbo_texture) else {
            return;
        };

        self.time += delta_seconds;

        unsafe {
            gl.use_program(Some(prog));
            if let Some(loc) = &self.u_terminal {
                gl.uniform_1_i32(Some(loc), 3); // TEXTURE3
            }
            if let Some(loc) = &self.u_resolution {
                gl.uniform_2_f32(Some(loc), vp_w, vp_h);
            }
            if let Some(loc) = &self.u_time {
                gl.uniform_1_f32(Some(loc), self.time);
            }

            gl.active_texture(glow::TEXTURE3);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.bind_vertex_array(Some(vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 6);
            gl.bind_vertex_array(None);
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.active_texture(glow::TEXTURE0);
            gl.use_program(None);
        }
    }

    /// Free all GPU resources, including every pane renderer still waiting in
    /// this window's retire queue.
    ///
    /// Called from the window-close path (`WindowGlTeardown::run`), with the
    /// window's GL context current.
    pub fn destroy(&mut self, gl: &Gl<'_>) {
        self.retired.drain(gl);
        self.release_gl_objects(gl);
        self.init_state = GlInitState::Uninitialized;
    }

    /// Delete this renderer's own GL objects (not the retire queue's),
    /// whatever its init state, so a partially failed `init` is cleaned up
    /// too. Idempotent: every handle is `take()`n. Also
    /// forgets the cached FBO size, so a later `ensure_fbo` for the same
    /// dimensions recreates the FBO this deleted rather than trusting the
    /// stale cache.
    pub fn release_gl_objects(&mut self, gl: &Gl<'_>) {
        unsafe {
            if let Some(p) = self.program.take() {
                gl.delete_program(p);
            }
            if let Some(v) = self.vao.take() {
                gl.delete_vertex_array(v);
            }
            if let Some(b) = self.vbo.take() {
                gl.delete_buffer(b);
            }
            if let Some(fbo) = self.fbo.take() {
                gl.delete_framebuffer(fbo);
            }
            if let Some(t) = self.fbo_texture.take() {
                gl.delete_texture(t);
            }
        }
        self.fbo_size = None;
        self.program_kind = PostProgram::Passthrough;
    }
}

#[cfg(all(test, target_os = "linux", feature = "gl-pixel"))]
mod destroy_gl_tests;

#[cfg(test)]
mod tests {
    use super::{ListedBackgrounds, PaneBackground, compute_bg_uvs};
    use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
    use freminal_common::colors::{
        ColorPalette, ColorSetting, DynamicColorOverrides, DynamicColorSlot, ResolvedColors,
    };
    use freminal_common::config::BackgroundImageMode;
    use freminal_common::themes::{CATPPUCCIN_LATTE, CATPPUCCIN_MOCHA};

    // Helper: assert two f32 values are approximately equal.
    fn approx_eq(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-5
    }

    /// Resolved colours with the given default foreground and background
    /// (as OSC 10 / OSC 11 overrides over the Mocha theme).
    fn colors_with(fg: (u8, u8, u8), bg: (u8, u8, u8)) -> ResolvedColors {
        let mut dynamic = DynamicColorOverrides::default();
        dynamic.set(DynamicColorSlot::Foreground, ColorSetting::Fixed(fg));
        dynamic.set(DynamicColorSlot::Background, ColorSetting::Fixed(bg));
        ResolvedColors::resolve(&CATPPUCCIN_MOCHA, &ColorPalette::default(), &dynamic)
    }

    // ── PaneBackground::resolve ─────────────────

    /// A list with `rgb` listed at `opacity`.
    fn listed_at(
        rgb: (u8, u8, u8),
        opacity: freminal_common::colors::TransparentOpacity,
    ) -> freminal_common::colors::TransparentBackgroundColors {
        use freminal_common::colors::{
            TransparentBackgroundColor, TransparentBackgroundColors, TransparentColorIndex,
        };
        TransparentBackgroundColors::empty().with(
            TransparentColorIndex::new(1).unwrap(),
            Some(TransparentBackgroundColor { rgb, opacity }),
        )
    }

    fn fixed_opacity(value: f32) -> freminal_common::colors::TransparentOpacity {
        freminal_common::colors::TransparentOpacity::Fixed(
            freminal_common::colors::UnitOpacity::new(value).unwrap(),
        )
    }

    #[test]
    fn a_listed_default_background_is_filled_at_its_listed_opacity() {
        let colors = colors_with((1, 2, 3), (30, 30, 46));
        let list = listed_at((30, 30, 46), fixed_opacity(0.3));

        let background = PaneBackground::resolve(
            (30, 30, 46),
            &colors,
            ScreenInversion::Normal,
            0.8,
            ListedBackgrounds::gate(&list, 0.8),
        );

        assert!(
            approx_eq(background.opacity, 0.3),
            "the listed opacity replaces the window's, got {}",
            background.opacity
        );
        assert_eq!(
            background.base_fill,
            Some(PaneBackground::fill_channels([30, 30, 46])),
            "the theme's own colour is drawn when its opacity differs from the panel's"
        );
    }

    #[test]
    fn a_listed_default_background_following_the_window_needs_no_fill() {
        let colors = colors_with((1, 2, 3), (30, 30, 46));
        let list = listed_at(
            (30, 30, 46),
            freminal_common::colors::TransparentOpacity::Window,
        );

        let background = PaneBackground::resolve(
            (30, 30, 46),
            &colors,
            ScreenInversion::Normal,
            0.8,
            ListedBackgrounds::gate(&list, 0.8),
        );

        assert_eq!(background.opacity.to_bits(), 0.8_f32.to_bits());
        assert_eq!(background.base_fill, None);
    }

    #[test]
    fn a_listed_overridden_default_background_uses_the_listed_opacity() {
        let colors = colors_with((1, 2, 3), (255, 0, 51));
        let list = listed_at((255, 0, 51), fixed_opacity(0.25));

        let background = PaneBackground::resolve(
            (30, 30, 46),
            &colors,
            ScreenInversion::Normal,
            0.8,
            ListedBackgrounds::gate(&list, 0.8),
        );

        assert!(approx_eq(background.opacity, 0.25));
        assert_eq!(
            background.base_fill,
            Some(PaneBackground::fill_channels([255, 0, 51]))
        );
    }

    #[test]
    fn the_gate_off_resolves_exactly_as_the_window_opacity_fill_does() {
        let colors = colors_with((1, 2, 3), (255, 0, 51));
        let list = listed_at((30, 30, 46), fixed_opacity(0.3));

        // An opaque window ignores the list.
        let opaque = PaneBackground::resolve(
            (30, 30, 46),
            &colors,
            ScreenInversion::Normal,
            1.0,
            ListedBackgrounds::gate(&list, 1.0),
        );
        // An unlisted default background in a translucent window.
        let unlisted = PaneBackground::resolve(
            (30, 30, 46),
            &colors,
            ScreenInversion::Normal,
            0.8,
            ListedBackgrounds::gate(&list, 0.8),
        );

        for (what, background, window) in [("opaque", opaque, 1.0_f32), ("unlisted", unlisted, 0.8)]
        {
            assert_eq!(background.opacity.to_bits(), window.to_bits(), "{what}");
            assert_eq!(
                background.base_fill,
                PaneBackground::base_fill_for((30, 30, 46), &colors, ScreenInversion::Normal),
                "{what}"
            );
        }
    }

    #[test]
    fn a_pane_whose_theme_differs_from_the_window_paints_its_own_background() {
        // The pane is Mocha; the window behind it is Latte.
        let colors = ResolvedColors::resolve(
            &CATPPUCCIN_MOCHA,
            &ColorPalette::default(),
            &DynamicColorOverrides::default(),
        );
        let list = freminal_common::colors::TransparentBackgroundColors::empty();

        for opacity in [1.0_f32, 0.5] {
            let background = PaneBackground::resolve(
                CATPPUCCIN_LATTE.background,
                &colors,
                ScreenInversion::Normal,
                opacity,
                ListedBackgrounds::gate(&list, opacity),
            );

            assert_eq!(
                background.base_fill,
                Some(PaneBackground::fill_channels(
                    CATPPUCCIN_MOCHA.background.into()
                )),
                "at {opacity}"
            );
            assert_eq!(background.opacity.to_bits(), opacity.to_bits());
        }
    }

    // ── PaneBackground::base_fill_for ───────────

    #[test]
    fn base_fill_is_none_when_the_resolved_background_is_the_themes() {
        let colors = colors_with((1, 2, 3), (30, 30, 46));
        assert_eq!(
            PaneBackground::base_fill_for((30, 30, 46), &colors, ScreenInversion::Normal),
            None,
            "no override means nothing is drawn underneath the cells"
        );
    }

    #[test]
    fn base_fill_is_some_when_the_resolved_background_differs() {
        let colors = colors_with((1, 2, 3), (255, 0, 51));
        let fill = PaneBackground::base_fill_for((30, 30, 46), &colors, ScreenInversion::Normal)
            .expect("a differing background needs a fill");
        assert!(approx_eq(fill[0], 1.0), "red channel, got {}", fill[0]);
        assert!(approx_eq(fill[1], 0.0), "green channel, got {}", fill[1]);
        assert!(approx_eq(fill[2], 0.2), "blue channel, got {}", fill[2]);
    }

    #[test]
    fn base_fill_uses_the_resolved_colour_not_the_themes() {
        // Swapping the colours must swap the answer: the fill is the
        // *resolved* background, not the theme's.
        let a = PaneBackground::base_fill_for(
            (0, 0, 0),
            &colors_with((0, 0, 0), (255, 255, 255)),
            ScreenInversion::Normal,
        )
        .unwrap();
        let b = PaneBackground::base_fill_for(
            (255, 255, 255),
            &colors_with((255, 255, 255), (0, 0, 0)),
            ScreenInversion::Normal,
        )
        .unwrap();
        assert!(approx_eq(a[0], 1.0));
        assert!(approx_eq(b[0], 0.0));
    }

    #[test]
    fn base_fill_under_decscnm_is_the_resolved_foreground() {
        // Reversed, the pane's default background is the
        // foreground, so the fill (and thus the sub-cell remainder) is it.
        let colors = colors_with((255, 0, 51), (30, 30, 46));
        let fill = PaneBackground::base_fill_for((30, 30, 46), &colors, ScreenInversion::Reversed)
            .expect("a reversed screen needs a fill of the foreground");
        assert!(approx_eq(fill[0], 1.0), "red channel, got {}", fill[0]);
        assert!(approx_eq(fill[1], 0.0), "green channel, got {}", fill[1]);
        assert!(approx_eq(fill[2], 0.2), "blue channel, got {}", fill[2]);
    }

    #[test]
    fn base_fill_under_decscnm_ignores_the_background_override() {
        // The override is the *background*; reversed, it is the foreground
        // that lies beneath. A background that differs from the theme must
        // not leak into the fill.
        let colors = colors_with((30, 30, 46), (255, 0, 51));
        assert_eq!(
            PaneBackground::base_fill_for((30, 30, 46), &colors, ScreenInversion::Reversed),
            None,
            "reversed fill equals the theme background, so nothing is drawn"
        );
    }

    // ── BackgroundImageMode::Fill ─────────────────────────────────────

    #[test]
    fn compute_bg_uvs_fill_returns_full_0_to_1() {
        // Fill always maps UV (0,0)–(1,1) and the quad covers the full viewport.
        let geom = compute_bg_uvs(1920.0, 1080.0, 800, 600, BackgroundImageMode::Fill);
        let (px0, py0, px1, py1) = geom.pos;
        let (u0, v0, u1, v1) = geom.uv;
        assert!(approx_eq(px0, 0.0) && approx_eq(py0, 0.0));
        assert!(approx_eq(px1, 1920.0) && approx_eq(py1, 1080.0));
        assert!(approx_eq(u0, 0.0) && approx_eq(v0, 0.0));
        assert!(approx_eq(u1, 1.0) && approx_eq(v1, 1.0));
    }

    // ── BackgroundImageMode::Tile ─────────────────────────────────────

    #[test]
    fn compute_bg_uvs_tile_exact_repeat_count() {
        // Viewport exactly 3× the image in both dimensions → repeats = 3.
        let img_w = 100_u32;
        let img_h = 50_u32;
        let vp_w = 300.0_f32;
        let vp_h = 150.0_f32;
        let geom = compute_bg_uvs(vp_w, vp_h, img_w, img_h, BackgroundImageMode::Tile);
        let (u0, v0, u1, v1) = geom.uv;
        assert!(approx_eq(u0, 0.0) && approx_eq(v0, 0.0));
        assert!(approx_eq(u1, 3.0), "u repeat should be 3.0, got {u1}");
        assert!(approx_eq(v1, 3.0), "v repeat should be 3.0, got {v1}");
        // Quad covers the full viewport.
        let (px0, py0, px1, py1) = geom.pos;
        assert!(approx_eq(px0, 0.0) && approx_eq(py0, 0.0));
        assert!(approx_eq(px1, vp_w) && approx_eq(py1, vp_h));
    }

    #[test]
    fn compute_bg_uvs_tile_fractional_repeat() {
        // Viewport is 1.5× the image.
        let img_w = 200_u32;
        let img_h = 200_u32;
        let vp_w = 300.0_f32;
        let vp_h = 300.0_f32;
        let geom = compute_bg_uvs(vp_w, vp_h, img_w, img_h, BackgroundImageMode::Tile);
        let (_, _, u1, v1) = geom.uv;
        assert!(approx_eq(u1, 1.5), "u repeat should be 1.5, got {u1}");
        assert!(approx_eq(v1, 1.5), "v repeat should be 1.5, got {v1}");
    }

    // ── BackgroundImageMode::Fit ──────────────────────────────────────

    #[test]
    fn compute_bg_uvs_fit_square_image_square_viewport() {
        // Same aspect ratio → no letterbox/pillarbox; quad fills viewport.
        let geom = compute_bg_uvs(400.0, 400.0, 400, 400, BackgroundImageMode::Fit);
        let (px0, py0, px1, py1) = geom.pos;
        let (u0, v0, u1, v1) = geom.uv;
        assert!(approx_eq(px0, 0.0) && approx_eq(py0, 0.0));
        assert!(approx_eq(px1, 400.0) && approx_eq(py1, 400.0));
        assert!(approx_eq(u0, 0.0) && approx_eq(v0, 0.0));
        assert!(approx_eq(u1, 1.0) && approx_eq(v1, 1.0));
    }

    #[test]
    fn compute_bg_uvs_fit_wide_image_narrow_viewport_letterboxes() {
        // Image is 2:1; viewport is 1:1.  Image is wider than viewport →
        // letterbox: quad is inset vertically (top/bottom pixel-space margins).
        // UVs span the full image.
        let geom = compute_bg_uvs(400.0, 400.0, 800, 400, BackgroundImageMode::Fit);
        let (px0, py0, px1, py1) = geom.pos;
        let (u0, v0, u1, v1) = geom.uv;
        // img_aspect = 2.0; vp_aspect = 1.0 → img_aspect > vp_aspect branch.
        // drawn_h = 400 / 2.0 = 200; margin = (400 - 200) / 2 = 100.
        assert!(approx_eq(px0, 0.0), "x0 should be 0, got {px0}");
        assert!(approx_eq(px1, 400.0), "x1 should be 400, got {px1}");
        assert!(
            approx_eq(py0, 100.0),
            "top margin should be 100px, got {py0}"
        );
        assert!(
            approx_eq(py1, 300.0),
            "bottom edge should be 300px, got {py1}"
        );
        // UVs always span full image for Fit mode.
        assert!(approx_eq(u0, 0.0) && approx_eq(v0, 0.0));
        assert!(approx_eq(u1, 1.0) && approx_eq(v1, 1.0));
    }

    #[test]
    fn compute_bg_uvs_fit_tall_image_wide_viewport_pillarboxes() {
        // Image is 1:2 (tall); viewport is 2:1 (wide) → pillarbox:
        // quad is inset horizontally (left/right pixel-space margins).
        let geom = compute_bg_uvs(800.0, 400.0, 400, 800, BackgroundImageMode::Fit);
        let (px0, py0, px1, py1) = geom.pos;
        let (u0, v0, u1, v1) = geom.uv;
        // img_aspect = 0.5; vp_aspect = 2.0 → else branch (pillarbox).
        // drawn_w = 400 * 0.5 = 200; margin = (800 - 200) / 2 = 300.
        assert!(approx_eq(py0, 0.0), "y0 should be 0, got {py0}");
        assert!(approx_eq(py1, 400.0), "y1 should be 400, got {py1}");
        assert!(
            approx_eq(px0, 300.0),
            "left margin should be 300px, got {px0}"
        );
        assert!(
            approx_eq(px1, 500.0),
            "right edge should be 500px, got {px1}"
        );
        // UVs always span full image for Fit mode.
        assert!(approx_eq(u0, 0.0) && approx_eq(v0, 0.0));
        assert!(approx_eq(u1, 1.0) && approx_eq(v1, 1.0));
    }

    // ── BackgroundImageMode::Cover ────────────────────────────────────

    #[test]
    fn compute_bg_uvs_cover_square_image_square_viewport() {
        // Same aspect → no crop; quad fills viewport, UVs span full image.
        let geom = compute_bg_uvs(400.0, 400.0, 400, 400, BackgroundImageMode::Cover);
        let (px0, py0, px1, py1) = geom.pos;
        let (u0, v0, u1, v1) = geom.uv;
        assert!(approx_eq(px0, 0.0) && approx_eq(py0, 0.0));
        assert!(approx_eq(px1, 400.0) && approx_eq(py1, 400.0));
        assert!(approx_eq(u0, 0.0) && approx_eq(v0, 0.0));
        assert!(approx_eq(u1, 1.0) && approx_eq(v1, 1.0));
    }

    #[test]
    fn compute_bg_uvs_cover_wide_image_narrow_viewport_crops_sides() {
        // Image is 2:1; viewport is 1:1.  Cover fills height → crop left/right.
        // Quad covers full viewport; UVs are inset horizontally.
        let geom = compute_bg_uvs(400.0, 400.0, 800, 400, BackgroundImageMode::Cover);
        let (px0, py0, px1, py1) = geom.pos;
        let (u0, v0, u1, v1) = geom.uv;
        // img_aspect=2.0, vp_aspect=1.0 → img wider → crop u (left/right).
        // scale = 1.0/2.0 = 0.5; margin = 0.25.
        assert!(approx_eq(px0, 0.0) && approx_eq(py0, 0.0));
        assert!(approx_eq(px1, 400.0) && approx_eq(py1, 400.0));
        assert!(
            approx_eq(v0, 0.0) && approx_eq(v1, 1.0),
            "v should span 0–1"
        );
        assert!(approx_eq(u0, 0.25), "left crop should be 0.25, got {u0}");
        assert!(approx_eq(u1, 0.75), "right crop should be 0.75, got {u1}");
    }

    #[test]
    fn compute_bg_uvs_cover_tall_image_wide_viewport_crops_top_bottom() {
        // Image is 1:2 (tall); viewport is 2:1 (wide) → crop top/bottom.
        // Quad covers full viewport; UVs are inset vertically.
        let geom = compute_bg_uvs(800.0, 400.0, 400, 800, BackgroundImageMode::Cover);
        let (px0, py0, px1, py1) = geom.pos;
        let (u0, v0, u1, v1) = geom.uv;
        // img_aspect=0.5; vp_aspect=2.0 → tall → crop v.
        // scale = 0.5/2.0 = 0.25; margin = 0.375.
        assert!(approx_eq(px0, 0.0) && approx_eq(py0, 0.0));
        assert!(approx_eq(px1, 800.0) && approx_eq(py1, 400.0));
        assert!(
            approx_eq(u0, 0.0) && approx_eq(u1, 1.0),
            "u should span 0–1"
        );
        assert!(approx_eq(v0, 0.375), "top crop should be 0.375, got {v0}");
        assert!(
            approx_eq(v1, 0.625),
            "bottom crop should be 0.625, got {v1}"
        );
    }

    // ── Edge cases ────────────────────────────────────────────────────

    #[test]
    fn compute_bg_uvs_fill_zero_image_does_not_panic() {
        // img_w = img_h = 0 → max(1) guard prevents divide-by-zero.
        let result = std::panic::catch_unwind(|| {
            compute_bg_uvs(800.0, 600.0, 0, 0, BackgroundImageMode::Fill);
        });
        assert!(result.is_ok(), "should not panic with zero-size image");
    }

    #[test]
    fn compute_bg_uvs_tile_zero_image_does_not_panic() {
        let result = std::panic::catch_unwind(|| {
            compute_bg_uvs(800.0, 600.0, 0, 0, BackgroundImageMode::Tile);
        });
        assert!(
            result.is_ok(),
            "should not panic with zero-size image in tile mode"
        );
    }
}

/// Real per-buffer upload-byte attribution, exercised end to
/// end against the recording GL facade so every assertion below
/// is driven by [`TerminalRenderer::draw_with_verts`] actually issuing
/// (fabricated, but call-for-call faithful) GL calls -- never a hand
/// computation that merely mirrors the production formula.
///
/// Requires both `frame-profiling` (the [`UploadByteCounts`] this module
/// attributes into) and `gl-recording` (the [`Gl::recording`] facade these
/// tests drive `TerminalRenderer` through) -- both are on together under
/// `--all-features`, and neither exists in a default build.
#[cfg(all(test, feature = "frame-profiling", feature = "gl-recording"))]
mod upload_byte_attribution_tests {
    // Clippy's allow-*-in-tests only recognises a bare `#[cfg(test)]`, not this `cfg(all(test, ...))` gate.
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::{
        BufferType, CursorOnlyDrawInputs, FrameDrawInputs, GlyphAtlas, ImageDrawEntry, ImageKey,
        ImageLayerRanges, ImagePalette, InlineImage, PaneBackground, SceneImages, TerminalRenderer,
    };
    use crate::gui::renderer::gl_facade::Gl;
    use crate::gui::renderer::gl_facade::recording::GlCallPayload;
    use crate::gui::renderer::image_palette::{CursorImageColors, ImagePaletteColors};
    use conv2::ConvUtil;
    use freminal_common::config::BackgroundImageMode;
    use freminal_terminal_emulator::{AnimationControl, ImageLayer, ImageUsageHint};
    use std::collections::HashMap;
    use std::sync::Arc;

    /// No animated image: every image draws its own pixels.
    static NO_SELECTED_PIXELS: std::sync::LazyLock<HashMap<u64, Arc<[u8]>>> =
        std::sync::LazyLock::new(HashMap::new);

    /// A fully opaque pane background with no OSC 11 override.
    const fn opaque_without_base_fill() -> PaneBackground {
        PaneBackground {
            opacity: 1.0,
            base_fill: None,
        }
    }

    /// Construct an initialized [`TerminalRenderer`] against a fresh
    /// [`Gl::recording`] facade, with `init()`'s own call log drained so
    /// each test's assertions start from a clean slate.
    fn init_renderer() -> (Gl<'static>, TerminalRenderer) {
        let gl = Gl::recording();
        let mut renderer = TerminalRenderer::new();
        renderer
            .init(&gl)
            .expect("headless init succeeds against the recording facade");
        if let Some(state) = gl.recorded() {
            state.clear();
        }
        (gl, renderer)
    }

    /// A still `InlineImage` whose pixel buffer is exactly
    /// `width_px * height_px * 4` bytes (real RGBA payload size), not an
    /// arbitrary stand-in length -- so `image_texture_bytes` assertions
    /// below are checking a byte count that would be wrong if the
    /// attribution used anything other than `img.pixels.len()`.
    fn make_test_image(id: u64, width_px: u32, height_px: u32) -> InlineImage {
        let byte_len = usize::try_from(width_px)
            .unwrap_or(0)
            .saturating_mul(usize::try_from(height_px).unwrap_or(0))
            .saturating_mul(4);
        InlineImage {
            id,
            pixels: Arc::from(vec![0u8; byte_len]),
            pixel_format: freminal_terminal_emulator::ImagePixelFormat::Rgba8,
            width_px,
            height_px,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    /// Add `img` to `images` under `id`, behind the `Arc` the snapshot's image
    /// map holds.
    fn put_image(images: &mut HashMap<u64, Arc<InlineImage>>, id: u64, img: InlineImage) {
        images.insert(id, Arc::new(img));
    }

    /// A [`FrameDrawInputs`] holding no vertex data, no draw order and a
    /// fixed 800x600 viewport of 10x20 cells over an opaque background with
    /// no base fill, drawing `snap_images` through `image_colors`. Each test
    /// overrides only the fields it varies, with struct-update syntax.
    fn base_inputs<'a>(
        snap_images: &'a HashMap<u64, Arc<InlineImage>>,
        image_colors: &'a ImagePalette,
    ) -> FrameDrawInputs<'a> {
        FrameDrawInputs {
            bg_instances: &[],
            listed_bg_floats: 0,
            deco_verts: &[],
            fg_instances: &[],
            image_verts: &[],
            image_draw_order: &[],
            image_layers: &ImageLayerRanges::EMPTY,
            images: SceneImages {
                snap_images,
                selected_pixels: &NO_SELECTED_PIXELS,
            },
            active_screen: BufferType::Primary,
            image_colors,
            viewport_width: 800,
            viewport_height: 600,
            cell_width: 10.0,
            cell_height: 20.0,
            background: opaque_without_base_fill(),
            bg_image_opacity: 1.0,
            bg_image_mode: BackgroundImageMode::default(),
        }
    }

    /// Run one full draw of `inputs` with no framebuffer to restore.
    fn draw(
        renderer: &mut TerminalRenderer,
        gl: &Gl<'_>,
        atlas: &mut GlyphAtlas,
        inputs: FrameDrawInputs<'_>,
    ) -> super::UploadByteCounts {
        renderer.draw_with_verts(gl, atlas, inputs, None)
    }

    /// A [`CursorOnlyDrawInputs`] holding no decoration vertices, zero
    /// retained buffer floats and the same fixed viewport and cell geometry
    /// as [`base_inputs`], over `background`.
    fn base_cursor_only_inputs(background: PaneBackground) -> CursorOnlyDrawInputs<'static> {
        CursorOnlyDrawInputs {
            deco_verts: &[],
            bg_inst_total_floats: 0,
            listed_bg_floats: 0,
            fg_total_floats: 0,
            image_total_floats: 0,
            image_draw_order: &[],
            image_layers: &ImageLayerRanges::EMPTY,
            active_screen: BufferType::Primary,
            viewport_width: 800,
            viewport_height: 600,
            cell_width: 10.0,
            cell_height: 20.0,
            background,
            bg_image_opacity: 1.0,
            bg_image_mode: BackgroundImageMode::default(),
        }
    }

    #[test]
    fn every_terminal_upload_category_is_counted_exactly_once_on_first_full_atlas_reupload() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(32, 128);
        // `GlyphAtlas::new` leaves `full_reupload = true`, so this first
        // call's atlas sync takes the full-upload arm.
        let expected_atlas_bytes = u64::from(atlas.size())
            .saturating_mul(u64::from(atlas.size()))
            .saturating_mul(4);

        let bg_instances = vec![1.0_f32; 8]; // 32 bytes
        let deco_verts = vec![2.0_f32; 6]; // 24 bytes
        let fg_instances = vec![3.0_f32; 4]; // 16 bytes
        let snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        let colors = ImagePalette::default();

        let uploads = draw(
            &mut renderer,
            &gl,
            &mut atlas,
            FrameDrawInputs {
                bg_instances: &bg_instances,
                listed_bg_floats: 0,
                deco_verts: &deco_verts,
                fg_instances: &fg_instances,
                ..base_inputs(&snap_images, &colors)
            },
        );

        assert_eq!(uploads.background_instance_vbo_bytes, 32);
        assert_eq!(uploads.foreground_instance_vbo_bytes, 16);
        assert_eq!(uploads.decoration_vbo_bytes, 24);
        assert_eq!(uploads.image_vertex_vbo_bytes, 0);
        assert_eq!(
            uploads.background_quad_vbo_bytes, 0,
            "no base fill and no background image: no quad upload"
        );
        assert_eq!(uploads.image_texture_bytes, 0);
        assert_eq!(uploads.atlas_full_bytes, expected_atlas_bytes);
        assert_eq!(uploads.atlas_subrect_bytes, 0);
        assert_eq!(
            uploads.total(),
            32 + 16 + 24 + expected_atlas_bytes,
            "every category must sum to the total exactly once -- no \
             category double-counted, none silently dropped"
        );
    }

    #[test]
    fn image_vertex_and_texture_bytes_are_attributed_from_their_own_exact_payloads() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(32, 128);
        let image_verts = vec![9.0_f32; 24]; // 96 bytes -- one textured quad
        let image_draw_order = vec![ImageDrawEntry {
            instance_id: 0,
            image_id: 7,
            layer: ImageLayer::AboveText,
        }];
        let image_layers = ImageLayerRanges::of_sorted(&image_draw_order);
        let mut snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        let img = make_test_image(7, 4, 4); // 4*4*4 = 64 bytes
        let expected_image_texture_bytes = img.pixels.len().value_as::<u64>().unwrap_or(0);
        put_image(&mut snap_images, 7, img);

        let colors = ImagePalette::default();

        let uploads = draw(
            &mut renderer,
            &gl,
            &mut atlas,
            FrameDrawInputs {
                image_verts: &image_verts,
                image_draw_order: &image_draw_order,
                image_layers: &image_layers,
                ..base_inputs(&snap_images, &colors)
            },
        );

        assert_eq!(uploads.image_vertex_vbo_bytes, 96);
        assert_eq!(uploads.image_texture_bytes, expected_image_texture_bytes);
        assert_eq!(uploads.image_texture_bytes, 64);
        // Background/foreground/decoration were never uploaded this call.
        assert_eq!(uploads.background_instance_vbo_bytes, 0);
        assert_eq!(uploads.foreground_instance_vbo_bytes, 0);
        assert_eq!(uploads.decoration_vbo_bytes, 0);
    }

    /// A still image of `width_px` x `height_px` whose buffer holds palette
    /// indices in `format`, sized exactly as the protocol sends them.
    fn make_indexed_test_image(
        id: u64,
        width_px: u32,
        height_px: u32,
        format: freminal_terminal_emulator::ImagePixelFormat,
    ) -> InlineImage {
        let pixel_count = usize::try_from(width_px)
            .unwrap_or(0)
            .saturating_mul(usize::try_from(height_px).unwrap_or(0));
        InlineImage {
            pixels: Arc::from(vec![
                0u8;
                pixel_count.saturating_mul(format.bytes_per_pixel())
            ]),
            pixel_format: format,
            ..make_test_image(id, width_px, height_px)
        }
    }

    /// Draw `snap_images` once with an image quad for each, under `colors`,
    /// after a priming draw that consumes the atlas upload and an emptied
    /// call log, so that the returned counts and the recorded calls are the
    /// images' alone.
    fn draw_images_after_priming(
        gl: &Gl<'_>,
        renderer: &mut TerminalRenderer,
        atlas: &mut GlyphAtlas,
        snap_images: &HashMap<u64, Arc<InlineImage>>,
        colors: &ImagePalette,
    ) -> super::UploadByteCounts {
        draw(
            renderer,
            gl,
            atlas,
            base_inputs(&HashMap::new(), &ImagePalette::default()),
        );
        if let Some(state) = gl.recorded() {
            state.clear();
        }
        draw_images_again(gl, renderer, atlas, snap_images, colors)
    }

    /// Draw `snap_images` once more under `colors`, without priming: the
    /// renderer keeps its textures from the previous call. The images are the
    /// primary screen's.
    fn draw_images_again(
        gl: &Gl<'_>,
        renderer: &mut TerminalRenderer,
        atlas: &mut GlyphAtlas,
        snap_images: &HashMap<u64, Arc<InlineImage>>,
        colors: &ImagePalette,
    ) -> super::UploadByteCounts {
        draw_images_on_screen(
            gl,
            renderer,
            atlas,
            BufferType::Primary,
            snap_images,
            colors,
        )
    }

    /// [`draw_images_again`] for the images of `screen`.
    fn draw_images_on_screen(
        gl: &Gl<'_>,
        renderer: &mut TerminalRenderer,
        atlas: &mut GlyphAtlas,
        screen: BufferType,
        snap_images: &HashMap<u64, Arc<InlineImage>>,
        colors: &ImagePalette,
    ) -> super::UploadByteCounts {
        let mut ids: Vec<u64> = snap_images.keys().copied().collect();
        ids.sort_unstable();
        let image_verts = vec![9.0_f32; 24 * ids.len()];
        let image_draw_order: Vec<ImageDrawEntry> = ids
            .iter()
            .enumerate()
            .map(|(instance_id, &image_id)| ImageDrawEntry {
                instance_id: u64::try_from(instance_id).unwrap_or(0),
                image_id,
                layer: ImageLayer::AboveText,
            })
            .collect();
        let image_layers = ImageLayerRanges::of_sorted(&image_draw_order);
        draw(
            renderer,
            gl,
            atlas,
            FrameDrawInputs {
                image_verts: &image_verts,
                image_draw_order: &image_draw_order,
                image_layers: &image_layers,
                active_screen: screen,
                ..base_inputs(snap_images, colors)
            },
        )
    }

    /// Colours whose indices resolve to recognisable values: palette entry
    /// `i` is `(i, 0, 0)` (so `(4, 0, 0)` for index 254), the default
    /// background is `(200, 0, 0)`, and the cursor is `cursor`.
    fn marker_colors(cursor: (u8, u8, u8)) -> ImagePaletteColors {
        let mut palette = [(0, 0, 0); 256];
        for (index, entry) in (0..=u8::MAX).zip(palette.iter_mut()) {
            *entry = (index, 0, 0);
        }
        ImagePaletteColors::new(
            &freminal_common::colors::ResolvedColors {
                palette,
                foreground: (201, 0, 0),
                background: (200, 0, 0),
                selection_background: freminal_common::colors::CellRelativeColor::Fixed((
                    202, 0, 0,
                )),
                selection_foreground: freminal_common::colors::CellRelativeColor::Fixed((
                    203, 0, 0,
                )),
            },
            CursorImageColors {
                cursor,
                cursor_text: (204, 0, 0),
            },
        )
    }

    /// A pane palette holding [`marker_colors`] for `cursor`, as the
    /// renderer's first rebuild would make it.
    fn marker_palette(cursor: (u8, u8, u8)) -> ImagePalette {
        let mut palette = ImagePalette::default();
        palette.replace_if_changed(marker_colors(cursor));
        palette
    }

    /// The bytes of the most recent `tex_image_2d` / `tex_sub_image_2d`
    /// upload recorded by `gl`, as the facade logged them (a length only).
    fn recorded_texture_upload_bytes(gl: &Gl<'_>, method: &str) -> Vec<u64> {
        gl.recorded()
            .expect("recording facade")
            .calls()
            .iter()
            .filter(|call| call.method == method)
            .filter_map(|call| match call.payload {
                GlCallPayload::Upload { bytes } => Some(bytes),
                GlCallPayload::None | GlCallPayload::Draw { .. } => None,
            })
            .collect()
    }

    #[test]
    fn an_indexed_image_uploads_its_resolved_rgba_alongside_a_direct_rgba_image() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (gl, mut renderer) = init_renderer();
        let palette = marker_palette((9, 9, 9));
        let mut snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(
            &mut snap_images,
            1,
            make_indexed_test_image(1, 4, 4, ImagePixelFormat::Indexed8),
        );
        put_image(
            &mut snap_images,
            2,
            make_indexed_test_image(2, 4, 4, ImagePixelFormat::IndexedAlpha16),
        );
        put_image(&mut snap_images, 3, make_test_image(3, 4, 4));

        let mut atlas = GlyphAtlas::new(32, 128);
        let uploads =
            draw_images_after_priming(&gl, &mut renderer, &mut atlas, &snap_images, &palette);

        // Three 4x4 images, each uploaded as 4*4*4 = 64 RGBA bytes, whatever
        // their stored format: the byte accounting reports what reached the
        // driver, not the size of the stored indices.
        assert_eq!(uploads.image_texture_bytes, 3 * 64);
        let state = gl.recorded().expect("recording facade");
        assert_eq!(state.count_of("create_texture"), 3);
        assert_eq!(state.count_of("tex_image_2d"), 3);
        assert_eq!(
            recorded_texture_upload_bytes(&gl, "tex_image_2d"),
            vec![64, 64, 64],
            "every texture upload is exactly width x height x 4 bytes"
        );
    }

    #[test]
    fn a_large_indexed_image_uploads_four_bytes_per_pixel_not_its_stored_size() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (gl, mut renderer) = init_renderer();
        let palette = marker_palette((9, 9, 9));
        let mut snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(
            &mut snap_images,
            1,
            make_indexed_test_image(1, 8, 6, ImagePixelFormat::Indexed8),
        );
        assert_eq!(snap_images[&1].pixels.len(), 8 * 6, "stored as 1 byte/px");

        let mut atlas = GlyphAtlas::new(32, 128);
        let uploads =
            draw_images_after_priming(&gl, &mut renderer, &mut atlas, &snap_images, &palette);

        assert_eq!(uploads.image_texture_bytes, 8 * 6 * 4);
        assert_eq!(
            recorded_texture_upload_bytes(&gl, "tex_image_2d"),
            vec![8 * 6 * 4]
        );
    }

    #[test]
    fn an_indexed_image_whose_size_does_not_match_its_pixels_is_not_uploaded() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (gl, mut renderer) = init_renderer();
        let palette = marker_palette((9, 9, 9));
        let mut malformed = make_indexed_test_image(1, 8, 8, ImagePixelFormat::Indexed8);
        // 8x8 declared, but only 10 index bytes: resolving would give 40
        // bytes where the texture upload reads 256.
        malformed.pixels = Arc::from(vec![0u8; 10]);
        let mut snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(&mut snap_images, 1, malformed);

        let mut atlas = GlyphAtlas::new(32, 128);
        let uploads =
            draw_images_after_priming(&gl, &mut renderer, &mut atlas, &snap_images, &palette);

        assert_eq!(uploads.image_texture_bytes, 0);
        let state = gl.recorded().expect("recording facade");
        assert_eq!(state.count_of("create_texture"), 0);
        assert_eq!(state.count_of("tex_image_2d"), 0);
    }

    #[test]
    fn a_palette_change_reuploads_an_indexed_image_in_place_with_unchanged_pixels() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (gl, mut renderer) = init_renderer();
        let mut snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(
            &mut snap_images,
            1,
            make_indexed_test_image(1, 4, 4, ImagePixelFormat::Indexed8),
        );
        let mut atlas = GlyphAtlas::new(32, 128);

        let mut palette = marker_palette((9, 9, 9));
        let first =
            draw_images_after_priming(&gl, &mut renderer, &mut atlas, &snap_images, &palette);
        assert_eq!(first.image_texture_bytes, 64);

        // A rebuild that leaves every colour alone does not bump the
        // generation: same colours, same pixel `Arc`, nothing to upload.
        if let Some(state) = gl.recorded() {
            state.clear();
        }
        let before = palette.generation();
        palette.replace_if_changed(marker_colors((9, 9, 9)));
        assert_eq!(palette.generation(), before);
        let steady = draw_images_again(&gl, &mut renderer, &mut atlas, &snap_images, &palette);
        assert_eq!(steady.image_texture_bytes, 0);
        assert_eq!(
            gl.recorded()
                .expect("recording facade")
                .count_of("tex_sub_image_2d"),
            0
        );

        // A different cursor colour bumps the generation: the same pixel
        // `Arc` and the same size must be re-uploaded, in place.
        palette.replace_if_changed(marker_colors((10, 10, 10)));
        assert_ne!(palette.generation(), before);
        let recoloured = draw_images_again(&gl, &mut renderer, &mut atlas, &snap_images, &palette);
        assert_eq!(recoloured.image_texture_bytes, 64);
        let state = gl.recorded().expect("recording facade");
        assert_eq!(state.count_of("tex_sub_image_2d"), 1);
        assert_eq!(state.count_of("create_texture"), 0);
        assert_eq!(state.count_of("delete_texture"), 0);
        assert_eq!(
            recorded_texture_upload_bytes(&gl, "tex_sub_image_2d"),
            vec![64]
        );

        // The same generation again is current.
        if let Some(state) = gl.recorded() {
            state.clear();
        }
        let settled = draw_images_again(&gl, &mut renderer, &mut atlas, &snap_images, &palette);
        assert_eq!(settled.image_texture_bytes, 0);
    }

    #[test]
    fn a_direct_rgba_image_is_not_reuploaded_when_the_palette_changes() {
        let (gl, mut renderer) = init_renderer();
        let mut snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(&mut snap_images, 1, make_test_image(1, 4, 4));
        let mut atlas = GlyphAtlas::new(32, 128);

        let mut palette = marker_palette((9, 9, 9));
        let first =
            draw_images_after_priming(&gl, &mut renderer, &mut atlas, &snap_images, &palette);
        assert_eq!(first.image_texture_bytes, 64);

        if let Some(state) = gl.recorded() {
            state.clear();
        }
        palette.replace_if_changed(marker_colors((10, 10, 10)));
        let after = draw_images_again(&gl, &mut renderer, &mut atlas, &snap_images, &palette);
        assert_eq!(after.image_texture_bytes, 0);
        let state = gl.recorded().expect("recording facade");
        assert_eq!(state.count_of("tex_image_2d"), 0);
        assert_eq!(state.count_of("tex_sub_image_2d"), 0);
    }

    #[test]
    fn replacing_an_rgba_image_with_an_indexed_one_reuploads_in_place() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (gl, mut renderer) = init_renderer();
        let palette = marker_palette((9, 9, 9));
        let mut snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(&mut snap_images, 1, make_test_image(1, 4, 4));
        let mut atlas = GlyphAtlas::new(32, 128);
        let first =
            draw_images_after_priming(&gl, &mut renderer, &mut atlas, &snap_images, &palette);
        assert_eq!(first.image_texture_bytes, 64);

        // Same id, same size, now indexed (a re-transmit): a new pixel `Arc`
        // and a resolved colour source, so the texture is refreshed in place.
        if let Some(state) = gl.recorded() {
            state.clear();
        }
        put_image(
            &mut snap_images,
            1,
            make_indexed_test_image(1, 4, 4, ImagePixelFormat::Indexed8),
        );
        let second = draw_images_again(&gl, &mut renderer, &mut atlas, &snap_images, &palette);

        assert_eq!(second.image_texture_bytes, 64);
        let state = gl.recorded().expect("recording facade");
        assert_eq!(state.count_of("tex_sub_image_2d"), 1);
        assert_eq!(state.count_of("delete_texture"), 0);
    }

    /// A 4x4 image `id` whose every byte is `fill`, with its own pixel buffer.
    fn filled_test_image(id: u64, fill: u8) -> InlineImage {
        InlineImage {
            pixels: Arc::from(vec![fill; 64]),
            ..make_test_image(id, 4, 4)
        }
    }

    #[test]
    fn a_same_id_image_on_the_other_screen_is_uploaded_afresh() {
        let (gl, mut renderer) = init_renderer();
        let palette = ImagePalette::default();
        let mut atlas = GlyphAtlas::new(32, 128);

        let mut primary: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(&mut primary, 1, filled_test_image(1, 1));
        let first = draw_images_on_screen(
            &gl,
            &mut renderer,
            &mut atlas,
            BufferType::Primary,
            &primary,
            &palette,
        );
        assert_eq!(first.image_texture_bytes, 64);

        // The alternate screen's image 1: same id, same size, other pixels.
        // Reusing the primary's texture in place would be a `tex_sub_image_2d`;
        // the cache instead drops the primary's texture and creates one.
        if let Some(state) = gl.recorded() {
            state.clear();
        }
        let mut alternate: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(&mut alternate, 1, filled_test_image(1, 2));
        let second = draw_images_on_screen(
            &gl,
            &mut renderer,
            &mut atlas,
            BufferType::Alternate,
            &alternate,
            &palette,
        );

        assert_eq!(second.image_texture_bytes, 64);
        let state = gl.recorded().expect("recording facade");
        assert_eq!(state.count_of("create_texture"), 1);
        assert_eq!(state.count_of("tex_image_2d"), 1);
        assert_eq!(state.count_of("tex_sub_image_2d"), 0);
        assert_eq!(state.count_of("delete_texture"), 1, "the primary's texture");
        let keys: Vec<ImageKey> = renderer.image_textures.keys().copied().collect();
        assert_eq!(keys, vec![ImageKey::new(BufferType::Alternate, 1)]);
    }

    #[test]
    fn a_screen_switch_uploads_even_when_both_screens_share_one_pixel_buffer() {
        // Pixel-pointer identity alone cannot tell the screens' images apart
        // (a reused allocation looks the same), so the key has to.
        let (gl, mut renderer) = init_renderer();
        let palette = ImagePalette::default();
        let mut atlas = GlyphAtlas::new(32, 128);

        let mut images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(&mut images, 1, filled_test_image(1, 3));
        draw_images_on_screen(
            &gl,
            &mut renderer,
            &mut atlas,
            BufferType::Primary,
            &images,
            &palette,
        );

        if let Some(state) = gl.recorded() {
            state.clear();
        }
        let switched = draw_images_on_screen(
            &gl,
            &mut renderer,
            &mut atlas,
            BufferType::Alternate,
            &images,
            &palette,
        );

        assert_eq!(switched.image_texture_bytes, 64, "uploaded, not reused");
        assert_eq!(
            gl.recorded()
                .expect("recording facade")
                .count_of("create_texture"),
            1
        );
    }

    #[test]
    fn switching_screens_back_and_forth_keeps_one_screens_textures() {
        let (gl, mut renderer) = init_renderer();
        let palette = ImagePalette::default();
        let mut atlas = GlyphAtlas::new(32, 128);
        let mut images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(&mut images, 1, filled_test_image(1, 4));
        put_image(&mut images, 2, filled_test_image(2, 5));

        for screen in [
            BufferType::Primary,
            BufferType::Alternate,
            BufferType::Primary,
        ] {
            draw_images_on_screen(&gl, &mut renderer, &mut atlas, screen, &images, &palette);
            assert_eq!(renderer.image_textures.len(), 2, "bounded to one screen");
            assert!(renderer.image_textures.keys().all(|k| k.screen == screen));
        }

        // A screen with no images frees everything.
        draw_images_on_screen(
            &gl,
            &mut renderer,
            &mut atlas,
            BufferType::Alternate,
            &HashMap::new(),
            &palette,
        );
        assert!(renderer.image_textures.is_empty());
    }

    #[test]
    fn an_indexed_image_that_leaves_the_snapshot_has_its_texture_deleted() {
        use freminal_terminal_emulator::ImagePixelFormat;

        let (gl, mut renderer) = init_renderer();
        let palette = marker_palette((9, 9, 9));
        let mut snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        put_image(
            &mut snap_images,
            1,
            make_indexed_test_image(1, 4, 4, ImagePixelFormat::Indexed8),
        );
        let mut atlas = GlyphAtlas::new(32, 128);
        draw_images_after_priming(&gl, &mut renderer, &mut atlas, &snap_images, &palette);

        if let Some(state) = gl.recorded() {
            state.clear();
        }
        draw_images_again(&gl, &mut renderer, &mut atlas, &HashMap::new(), &palette);
        assert_eq!(
            gl.recorded()
                .expect("recording facade")
                .count_of("delete_texture"),
            1
        );
    }

    #[test]
    fn a_second_call_reuses_the_atlas_and_a_dirty_procedural_glyph_takes_the_exact_subrect_path() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(64, 256);
        let snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        let colors = ImagePalette::default();

        // First call consumes the atlas's initial `full_reupload` flag.
        let first = draw(
            &mut renderer,
            &gl,
            &mut atlas,
            base_inputs(&snap_images, &colors),
        );
        assert!(
            first.atlas_full_bytes > 0,
            "the first sync against a fresh atlas must be a full reupload"
        );
        assert_eq!(first.atlas_subrect_bytes, 0);

        // A procedural box-drawing glyph needs no `FontManager` and pushes
        // exactly one dirty rect covering its own declared width/height.
        atlas
            .get_or_insert_procedural('\u{2500}', 8, 16, 0)
            .expect("a box-drawing glyph packs into a fresh 64x64 atlas");

        let second = draw(
            &mut renderer,
            &gl,
            &mut atlas,
            base_inputs(&snap_images, &colors),
        );

        assert_eq!(
            second.atlas_full_bytes, 0,
            "a steady-state sync with no growth must not re-flag a full reupload"
        );
        assert_eq!(
            second.atlas_subrect_bytes,
            8 * 16 * 4,
            "the subrect byte count must equal the exact glyph rect's RGBA payload"
        );

        // A third call with no new glyphs uploads nothing at all -- the
        // zero-byte reuse case that must also be represented correctly.
        let third = draw(
            &mut renderer,
            &gl,
            &mut atlas,
            base_inputs(&snap_images, &colors),
        );
        assert_eq!(third.total(), 0);
    }

    #[test]
    fn the_orphan_allocation_call_is_never_folded_into_the_reported_transfer() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(32, 128);
        let snap_images: HashMap<u64, Arc<InlineImage>> = HashMap::new();
        let colors = ImagePalette::default();

        // Consume the atlas's full-reupload flag first so this test's own
        // recorded calls are exclusively the background VBO's.
        draw(
            &mut renderer,
            &gl,
            &mut atlas,
            base_inputs(&snap_images, &colors),
        );
        if let Some(state) = gl.recorded() {
            state.clear();
        }

        let bg_instances = vec![1.0_f32; 16]; // 64 bytes -- well above the
        // deco-only small-upload-orphan threshold, so this is unambiguously
        // the bulk orphan-then-write path in `upload_verts`.
        let uploads = draw(
            &mut renderer,
            &gl,
            &mut atlas,
            FrameDrawInputs {
                bg_instances: &bg_instances,
                listed_bg_floats: 0,
                ..base_inputs(&snap_images, &colors)
            },
        );
        assert_eq!(uploads.background_instance_vbo_bytes, 64);

        let calls = gl.recorded().expect("recording facade").calls();
        let bytes_of = |method: &str| -> u64 {
            calls
                .iter()
                .filter(|call| call.method == method)
                .filter_map(|call| match call.payload {
                    GlCallPayload::Upload { bytes } => Some(bytes),
                    GlCallPayload::None | GlCallPayload::Draw { .. } => None,
                })
                .sum()
        };
        let orphan_bytes = bytes_of("buffer_data_size");
        let transfer_bytes = bytes_of("buffer_sub_data_u8_slice");

        // Sanity: the orphan really happened, and (being a same-size
        // allocation) reports the same size as the real transfer -- this
        // is exactly the trap: the raw GL log's own "uploads" total counts
        // this one logical transfer twice.
        assert_eq!(orphan_bytes, 64);
        assert_eq!(transfer_bytes, 64);
        let raw_log_upload_total: u64 = calls
            .iter()
            .filter_map(|call| match call.payload {
                GlCallPayload::Upload { bytes } => Some(bytes),
                GlCallPayload::None | GlCallPayload::Draw { .. } => None,
            })
            .sum();
        assert_eq!(
            raw_log_upload_total, 128,
            "sanity: the raw recording log double-counts orphan + transfer"
        );

        // Our attribution reports only the one real transfer, not the sum.
        assert_eq!(uploads.background_instance_vbo_bytes, transfer_bytes);
        assert_ne!(uploads.background_instance_vbo_bytes, raw_log_upload_total);
    }

    #[test]
    fn draw_with_cursor_only_update_uploads_only_decorations_and_atlas() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(32, 128);

        // A full draw must run first: the cursor-only path reuses buffers
        // a prior full rebuild uploaded.
        draw(
            &mut renderer,
            &gl,
            &mut atlas,
            FrameDrawInputs {
                bg_instances: &[1.0_f32; 8],
                listed_bg_floats: 0,
                fg_instances: &[1.0_f32; 4],
                ..base_inputs(&HashMap::new(), &ImagePalette::default())
            },
        );

        let deco_verts = vec![4.0_f32; 6]; // 24 bytes
        let uploads = renderer.draw_with_cursor_only_update(
            &gl,
            &mut atlas,
            CursorOnlyDrawInputs {
                deco_verts: &deco_verts,
                bg_inst_total_floats: 8,
                listed_bg_floats: 0,
                fg_total_floats: 4,
                ..base_cursor_only_inputs(opaque_without_base_fill())
            },
            None,
        );

        assert_eq!(uploads.decoration_vbo_bytes, 24);
        assert_eq!(
            uploads.background_instance_vbo_bytes, 0,
            "the cursor-only path reuses bg/fg/image buffers -- it must \
             never report an upload for them"
        );
        assert_eq!(uploads.foreground_instance_vbo_bytes, 0);
        assert_eq!(uploads.image_vertex_vbo_bytes, 0);
        assert_eq!(uploads.background_quad_vbo_bytes, 0);
        assert_eq!(uploads.image_texture_bytes, 0);
        // The atlas had already fully synced during the priming full
        // draw and nothing new was inserted, so this call's atlas sync
        // must be the zero-byte reuse case too.
        assert_eq!(uploads.atlas_full_bytes, 0);
        assert_eq!(uploads.atlas_subrect_bytes, 0);
    }

    // ── Per-draw full-viewport background quads ─────────

    /// A pane background with an OSC 11 base fill active.
    const fn base_filled() -> PaneBackground {
        PaneBackground {
            opacity: 1.0,
            base_fill: Some([0.25, 0.5, 0.75]),
        }
    }

    /// Run a full draw with `background` and no vertex data at all.
    fn draw_empty_with_background(
        renderer: &mut TerminalRenderer,
        gl: &Gl<'_>,
        atlas: &mut GlyphAtlas,
        background: PaneBackground,
    ) -> super::UploadByteCounts {
        draw(
            renderer,
            gl,
            atlas,
            FrameDrawInputs {
                background,
                ..base_inputs(&HashMap::new(), &ImagePalette::default())
            },
        )
    }

    /// Run a cursor-only draw with `background` and no decoration data.
    fn cursor_only_with_background(
        renderer: &mut TerminalRenderer,
        gl: &Gl<'_>,
        atlas: &mut GlyphAtlas,
        background: PaneBackground,
    ) -> super::UploadByteCounts {
        renderer.draw_with_cursor_only_update(gl, atlas, base_cursor_only_inputs(background), None)
    }

    /// Write a tiny PNG into `dir` and load it as the renderer's
    /// background image.
    fn load_test_background_image(
        renderer: &mut TerminalRenderer,
        gl: &Gl<'_>,
        dir: &std::path::Path,
    ) {
        let path = dir.join("bg.png");
        image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]))
            .save(&path)
            .expect("write test png");
        renderer
            .update_background_image(gl, &path)
            .expect("background image loads against the recording facade");
    }

    #[test]
    fn a_frame_with_a_base_fill_reports_exactly_one_quad_of_background_quad_bytes() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(32, 128);

        let uploads = draw_empty_with_background(&mut renderer, &gl, &mut atlas, base_filled());

        // 6 vertices x 6 f32 x 4 bytes.
        assert_eq!(uploads.background_quad_vbo_bytes, 144);
        assert_eq!(uploads.background_instance_vbo_bytes, 0);
        assert_eq!(uploads.foreground_instance_vbo_bytes, 0);
        assert_eq!(uploads.decoration_vbo_bytes, 0);
        assert_eq!(uploads.image_vertex_vbo_bytes, 0);
        assert_eq!(uploads.image_texture_bytes, 0);
        assert_eq!(uploads.atlas_subrect_bytes, 0);
        assert_eq!(
            uploads.total(),
            144 + uploads.atlas_full_bytes,
            "the new category is part of the total exactly once"
        );
    }

    #[test]
    fn a_frame_with_neither_base_fill_nor_background_image_reports_zero_quad_bytes() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(32, 128);

        let uploads =
            draw_empty_with_background(&mut renderer, &gl, &mut atlas, opaque_without_base_fill());
        assert_eq!(uploads.background_quad_vbo_bytes, 0);
        assert_eq!(uploads.total(), uploads.atlas_full_bytes);
    }

    #[test]
    fn a_cursor_only_frame_counts_the_base_fill_quad_it_redraws() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(32, 128);
        draw_empty_with_background(&mut renderer, &gl, &mut atlas, base_filled());

        let with_fill = cursor_only_with_background(&mut renderer, &gl, &mut atlas, base_filled());
        assert_eq!(with_fill.background_quad_vbo_bytes, 144);
        assert_eq!(with_fill.total(), 144);

        let without =
            cursor_only_with_background(&mut renderer, &gl, &mut atlas, opaque_without_base_fill());
        assert_eq!(without.background_quad_vbo_bytes, 0);
        assert_eq!(without.total(), 0);
    }

    #[test]
    fn the_background_image_quad_is_counted_on_full_and_cursor_only_frames() {
        let (gl, mut renderer) = init_renderer();
        let mut atlas = GlyphAtlas::new(32, 128);
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        load_test_background_image(&mut renderer, &gl, dir.path());

        // 6 vertices x (vec2 pos + vec2 uv) x 4 bytes.
        let full =
            draw_empty_with_background(&mut renderer, &gl, &mut atlas, opaque_without_base_fill());
        assert_eq!(full.background_quad_vbo_bytes, 96);

        let cursor_only =
            cursor_only_with_background(&mut renderer, &gl, &mut atlas, opaque_without_base_fill());
        assert_eq!(cursor_only.background_quad_vbo_bytes, 96);

        // Both quads on the same frame sum.
        let both = cursor_only_with_background(&mut renderer, &gl, &mut atlas, base_filled());
        assert_eq!(both.background_quad_vbo_bytes, 96 + 144);
    }
}

/// What bytes an image's texture is uploaded with, and when that upload is
/// current, with no GL context involved.
#[cfg(test)]
mod image_upload_tests {
    use super::{
        Cow, ImagePalette, ImagePixelFormat, InlineImage, TextureColors, prepare_image_upload,
    };
    use crate::gui::renderer::image_palette::{CursorImageColors, ImagePaletteColors};
    use freminal_common::colors::ResolvedColors;
    use freminal_terminal_emulator::{AnimationControl, ImageUsageHint};
    use std::sync::Arc;

    /// Palette entry `i` is `(i, 1, 2)`; background `(200, 1, 2)`; cursor
    /// `cursor`.
    fn colors(cursor: (u8, u8, u8)) -> ImagePaletteColors {
        let mut table = [(0, 0, 0); 256];
        for (index, entry) in (0..=u8::MAX).zip(table.iter_mut()) {
            *entry = (index, 1, 2);
        }
        ImagePaletteColors::new(
            &ResolvedColors {
                palette: table,
                foreground: (201, 1, 2),
                background: (200, 1, 2),
                selection_background: freminal_common::colors::CellRelativeColor::Fixed((
                    202, 1, 2,
                )),
                selection_foreground: freminal_common::colors::CellRelativeColor::Fixed((
                    203, 1, 2,
                )),
            },
            CursorImageColors {
                cursor,
                cursor_text: (204, 1, 2),
            },
        )
    }

    /// A pane palette holding [`colors`] for `cursor`.
    fn palette(cursor: (u8, u8, u8)) -> ImagePalette {
        let mut palette = ImagePalette::default();
        palette.replace_if_changed(colors(cursor));
        palette
    }

    fn image(
        width_px: u32,
        height_px: u32,
        format: ImagePixelFormat,
        pixels: Vec<u8>,
    ) -> InlineImage {
        InlineImage {
            id: 1,
            pixels: Arc::from(pixels),
            pixel_format: format,
            width_px,
            height_px,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    #[test]
    fn an_indexed8_image_resolves_each_index_through_the_palette() {
        let img = image(2, 2, ImagePixelFormat::Indexed8, vec![0, 248, 252, 254]);
        let upload = prepare_image_upload(&img, &img.pixels, &palette((9, 8, 7))).unwrap();
        assert_eq!(
            upload.rgba.as_ref(),
            [
                0, 1, 2, 255, // palette[0]
                200, 1, 2, 255, // default background
                9, 8, 7, 255, // cursor
                4, 1, 2, 255, // ANSI blue
            ]
        );
        assert!(matches!(upload.rgba, Cow::Owned(_)));
    }

    #[test]
    fn an_indexed_alpha16_image_keeps_the_stored_alpha() {
        let img = image(2, 1, ImagePixelFormat::IndexedAlpha16, vec![5, 10, 248, 0]);
        let upload = prepare_image_upload(&img, &img.pixels, &palette((9, 8, 7))).unwrap();
        assert_eq!(upload.rgba.as_ref(), [5, 1, 2, 10, 200, 1, 2, 0]);
    }

    #[test]
    fn a_direct_image_borrows_its_pixels_without_copying() {
        let img = image(1, 1, ImagePixelFormat::Rgba8, vec![1, 2, 3, 4]);
        let upload = prepare_image_upload(&img, &img.pixels, &palette((9, 8, 7))).unwrap();
        assert!(matches!(upload.rgba, Cow::Borrowed(_)));
        assert!(std::ptr::eq(upload.rgba.as_ptr(), img.pixels.as_ptr()));
        assert_eq!(upload.colors, TextureColors::Direct);
    }

    #[test]
    fn an_indexed_image_with_the_wrong_pixel_count_has_no_upload() {
        let short = image(4, 4, ImagePixelFormat::Indexed8, vec![0; 15]);
        assert!(prepare_image_upload(&short, &short.pixels, &palette((9, 8, 7))).is_none());
        let long = image(4, 4, ImagePixelFormat::IndexedAlpha16, vec![0; 34]);
        assert!(prepare_image_upload(&long, &long.pixels, &palette((9, 8, 7))).is_none());
    }

    #[test]
    fn indexed_textures_are_current_until_the_palette_generation_moves() {
        let indexed = ImagePixelFormat::Indexed8;
        let mut pane = palette((9, 8, 7));
        let uploaded_under = TextureColors::wanted(indexed, &pane);

        // Equal colours replacing equal colours: the texture stays current.
        pane.replace_if_changed(colors((9, 8, 7)));
        assert_eq!(TextureColors::wanted(indexed, &pane), uploaded_under);

        // Any colour change makes it stale, even if the colours later
        // return to what the texture was resolved under.
        pane.replace_if_changed(colors((1, 2, 3)));
        assert_ne!(TextureColors::wanted(indexed, &pane), uploaded_under);
        pane.replace_if_changed(colors((9, 8, 7)));
        assert_ne!(TextureColors::wanted(indexed, &pane), uploaded_under);
    }

    #[test]
    fn a_direct_texture_never_depends_on_the_palette_generation() {
        let mut pane = palette((9, 8, 7));
        let before = TextureColors::wanted(ImagePixelFormat::Rgba8, &pane);
        pane.replace_if_changed(colors((1, 2, 3)));
        assert_eq!(
            TextureColors::wanted(ImagePixelFormat::Rgba8, &pane),
            before
        );
        assert_eq!(before, TextureColors::Direct);
    }
}

/// How [`WindowPostRenderer`] hands the render target to the panes, driven
/// against the recording GL facade. The panes pick their target with
/// `is_active()` when they draw, so `is_active()` right after the pre-pane
/// step is what decides whether a frame's grid lands in egui's framebuffer or
/// in the window FBO.
#[cfg(all(test, feature = "gl-recording"))]
mod window_post_prepare_tests {
    // Clippy's allow-*-in-tests only recognises a bare `#[cfg(test)]`, not this `cfg(all(test, ...))` gate.
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::WindowPostRenderer;
    use crate::gui::renderer::gl_facade::Gl;

    const SHADER_SRC: &str = "void main() {}";

    fn framebuffers_created(gl: &Gl<'_>) -> usize {
        gl.recorded()
            .expect("a recording Gl always has state")
            .succeeded_count_of("create_framebuffer")
    }

    fn calls_of(gl: &Gl<'_>, method: &str) -> usize {
        gl.recorded()
            .expect("a recording Gl always has state")
            .count_of(method)
    }

    /// A renderer with an active window FBO, as after a shader was installed.
    fn active_renderer(gl: &Gl<'_>) -> WindowPostRenderer {
        let mut wpr = WindowPostRenderer::new();
        wpr.init(gl).expect("recording init succeeds");
        wpr.ensure_fbo(gl, 64, 32);
        assert!(wpr.is_active(), "setup: the FBO exists");
        wpr
    }

    #[test]
    fn a_pending_clear_without_an_fbo_creates_none_and_stays_inactive() {
        let gl = Gl::recording();
        let mut wpr = WindowPostRenderer::new();
        wpr.pending_shader = Some(None);

        wpr.prepare_for_pane_draws(&gl, 64, 32, None);

        assert!(
            !wpr.is_active(),
            "the panes must draw to egui's framebuffer, not an FBO nothing composites"
        );
        assert_eq!(wpr.pending_shader, None, "the clear is consumed");
        assert_eq!(
            framebuffers_created(&gl),
            0,
            "a clear never creates the FBO"
        );
        assert_eq!(calls_of(&gl, "clear"), 0, "nothing is cleared either");
    }

    #[test]
    fn a_pending_clear_with_an_active_fbo_deactivates_before_the_panes_draw() {
        let gl = Gl::recording();
        let mut wpr = active_renderer(&gl);
        wpr.pending_shader = Some(None);

        wpr.prepare_for_pane_draws(&gl, 64, 32, None);

        assert!(!wpr.is_active(), "the panes draw to egui's framebuffer");
        assert_eq!(wpr.pending_shader, None, "the clear is consumed");
        assert_eq!(
            calls_of(&gl, "delete_framebuffer"),
            1,
            "the FBO is destroyed"
        );
        assert_eq!(framebuffers_created(&gl), 1, "and none is created again");
    }

    #[test]
    fn a_pending_compile_creates_and_clears_the_fbo() {
        let gl = Gl::recording();
        let mut wpr = WindowPostRenderer::new();
        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));

        wpr.prepare_for_pane_draws(&gl, 64, 32, None);

        assert!(wpr.is_active(), "the panes draw into the FBO this frame");
        assert_eq!(framebuffers_created(&gl), 1);
        assert_eq!(calls_of(&gl, "clear"), 1, "cleared to transparent once");
        assert_eq!(
            wpr.pending_shader,
            Some(Some(SHADER_SRC.to_owned())),
            "the compile is left for the post pass"
        );
    }

    #[test]
    fn an_active_shader_with_nothing_pending_clears_the_fbo_each_frame() {
        let gl = Gl::recording();
        let mut wpr = active_renderer(&gl);

        wpr.prepare_for_pane_draws(&gl, 64, 32, None);

        assert!(wpr.is_active());
        assert_eq!(framebuffers_created(&gl), 1, "same size: the FBO is reused");
        assert_eq!(calls_of(&gl, "clear"), 1);
    }

    fn methods(gl: &Gl<'_>) -> Vec<&'static str> {
        gl.recorded()
            .expect("a recording Gl always has state")
            .calls()
            .iter()
            .map(|call| call.method)
            .collect()
    }

    #[test]
    fn the_whole_fbo_is_cleared_with_the_scissor_test_off() {
        let gl = Gl::recording();
        let mut wpr = active_renderer(&gl);
        let before = methods(&gl).len();

        wpr.prepare_for_pane_draws(&gl, 64, 32, None);

        assert_eq!(
            methods(&gl)[before..],
            [
                "bind_framebuffer",
                "disable",
                "clear_color",
                "clear",
                "enable",
                "bind_framebuffer",
            ],
            "egui's scissor would clip the clear, and must be back for the panes"
        );
    }

    #[test]
    fn a_window_of_another_size_gets_a_buffer_of_that_size() {
        let gl = Gl::recording();
        let mut wpr = active_renderer(&gl);

        wpr.prepare_for_pane_draws(&gl, 128, 96, None);

        assert_eq!(framebuffers_created(&gl), 2);
        assert_eq!(calls_of(&gl, "delete_framebuffer"), 1, "the old one goes");
    }

    #[test]
    fn the_post_pass_sets_its_own_viewport_before_it_draws() {
        let gl = Gl::recording();
        let mut wpr = active_renderer(&gl);
        let before = methods(&gl).len();

        wpr.post_pass(&gl, 64, 32, 0.016, None);

        let calls = methods(&gl).split_off(before);
        let viewport = calls.iter().position(|&m| m == "viewport");
        let draw = calls.iter().position(|&m| m == "draw_arrays");
        assert!(
            viewport.is_some() && viewport < draw,
            "the callback's viewport is not the window: {calls:?}"
        );
    }

    /// Fail the next compile-status query, as a driver rejecting the shader.
    fn arm_compile_failure(gl: &Gl<'_>) {
        gl.recorded()
            .expect("a recording Gl always has state")
            .fail_nth_call("get_shader_compile_status", 0);
    }

    /// One frame's window-post work for a pending compile: the pre-pane step,
    /// then the post pass (the panes' own draws are not modelled).
    fn frame(wpr: &mut WindowPostRenderer, gl: &Gl<'_>) {
        wpr.prepare_for_pane_draws(gl, 64, 32, None);
        wpr.post_pass(gl, 64, 32, 0.016, None);
    }

    #[test]
    fn nothing_pending_and_no_shader_active_creates_no_fbo() {
        let gl = Gl::recording();
        let mut wpr = WindowPostRenderer::new();
        wpr.init(&gl).expect("recording init succeeds");

        wpr.prepare_for_pane_draws(&gl, 64, 32, None);

        assert!(
            !wpr.is_active(),
            "a change cancelled after the callback was registered must not activate the window"
        );
        assert_eq!(framebuffers_created(&gl), 0);
        assert_eq!(calls_of(&gl, "clear"), 0);
    }

    #[test]
    fn the_first_compile_keeps_the_fbo_the_panes_drew_into() {
        let gl = Gl::recording();
        let mut wpr = WindowPostRenderer::new();
        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));

        wpr.prepare_for_pane_draws(&gl, 64, 32, None);
        let drawn_into = wpr.fbo();
        assert!(drawn_into.is_some(), "the panes have an FBO to draw into");

        wpr.post_pass(&gl, 64, 32, 0.016, None);

        assert_eq!(
            wpr.fbo(),
            drawn_into,
            "the post pass must composite the FBO the panes drew into"
        );
        assert_eq!(
            calls_of(&gl, "delete_framebuffer"),
            0,
            "init deleting the FBO would lose the panes' frame"
        );
        assert_eq!(framebuffers_created(&gl), 1);
        assert_eq!(wpr.pending_shader, None);
        assert_eq!(calls_of(&gl, "draw_arrays"), 1, "composited once");
    }

    #[test]
    fn a_compile_with_init_latched_failed_creates_no_fbo_and_is_dropped() {
        let gl = Gl::recording();
        gl.recorded()
            .expect("a recording Gl always has state")
            .fail_nth_call("create_buffer", 0);
        let mut wpr = WindowPostRenderer::new();
        assert!(wpr.init(&gl).is_err(), "setup: init fails and latches");
        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));

        wpr.prepare_for_pane_draws(&gl, 64, 32, None);

        assert!(
            !wpr.is_active(),
            "the post pass cannot composite an FBO without a renderer"
        );
        assert_eq!(framebuffers_created(&gl), 0);
        assert_eq!(wpr.pending_shader, None, "dropped, so nothing keeps asking");
    }

    #[test]
    fn an_init_failure_found_before_the_panes_draw_is_reported_once() {
        let gl = Gl::recording();
        gl.recorded()
            .expect("a recording Gl always has state")
            .fail_nth_call("create_buffer", 0);
        let mut wpr = WindowPostRenderer::new();
        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));

        frame(&mut wpr, &gl);

        let error = wpr.last_error.take().expect("the failure is reported");
        assert!(error.starts_with("Renderer init failed"), "{error}");
        assert_eq!(framebuffers_created(&gl), 0);

        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));
        frame(&mut wpr, &gl);

        assert_eq!(
            wpr.last_error, None,
            "the latched failure is not re-reported"
        );
        assert!(!wpr.is_active());
    }

    #[test]
    fn a_failed_first_compile_shows_this_frame_then_releases_the_fbo() {
        let gl = Gl::recording();
        let mut wpr = WindowPostRenderer::new();
        wpr.init(&gl).expect("recording init succeeds");
        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));
        wpr.prepare_for_pane_draws(&gl, 64, 32, None);
        arm_compile_failure(&gl);

        wpr.post_pass(&gl, 64, 32, 0.016, None);

        let error = wpr.last_error.take().expect("the failure is reported");
        assert!(error.starts_with("Shader compile failed"), "{error}");
        assert_eq!(
            calls_of(&gl, "draw_arrays"),
            1,
            "this frame's grid is still composited through the passthrough"
        );
        assert!(
            !wpr.is_active(),
            "no user shader: the window must not keep rendering through an FBO"
        );
        assert_eq!(calls_of(&gl, "delete_framebuffer"), 1);
    }

    #[test]
    fn a_failed_recompile_keeps_the_user_shader_and_its_fbo() {
        let gl = Gl::recording();
        let mut wpr = WindowPostRenderer::new();
        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));
        frame(&mut wpr, &gl);
        assert!(wpr.is_active(), "setup: a user shader is installed");

        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));
        wpr.prepare_for_pane_draws(&gl, 64, 32, None);
        arm_compile_failure(&gl);
        wpr.post_pass(&gl, 64, 32, 0.016, None);

        assert!(wpr.last_error.is_some(), "the failure is reported");
        assert!(
            wpr.is_active(),
            "the previous user shader keeps running after a bad edit"
        );
        assert_eq!(calls_of(&gl, "delete_framebuffer"), 0);
    }

    #[test]
    fn requesting_a_clear_with_no_shader_active_queues_nothing() {
        let mut wpr = WindowPostRenderer::new();

        wpr.request_shader_clear();

        assert_eq!(wpr.pending_shader, None);
    }

    #[test]
    fn requesting_a_clear_with_no_shader_active_cancels_a_pending_compile() {
        let mut wpr = WindowPostRenderer::new();
        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));

        wpr.request_shader_clear();

        assert_eq!(
            wpr.pending_shader, None,
            "the removed shader must not compile"
        );
    }

    #[test]
    fn requesting_a_clear_with_a_shader_active_queues_a_clear() {
        let gl = Gl::recording();
        let mut wpr = active_renderer(&gl);

        wpr.request_shader_clear();

        assert_eq!(wpr.pending_shader, Some(None));
    }

    #[test]
    fn requesting_a_clear_with_a_shader_active_replaces_a_pending_compile() {
        let gl = Gl::recording();
        let mut wpr = active_renderer(&gl);
        wpr.pending_shader = Some(Some(SHADER_SRC.to_owned()));

        wpr.request_shader_clear();

        assert_eq!(wpr.pending_shader, Some(None));
    }
}

/// How the cell-background pass and the base fill choose their blend state,
/// observed through the call-recording GL facade.
///
/// The recorder logs each call's method but not its arguments, so a blend
/// toggle is read as an `enable` or `disable` call: nothing else in a pane
/// draw issues either.
#[cfg(all(test, feature = "gl-recording"))]
mod listed_background_draw_tests {
    use super::{
        BufferType, CursorOnlyDrawInputs, FrameDrawInputs, GlyphAtlas, ImageDrawEntry,
        ImageLayerRanges, ImagePalette, PaneBackground, SceneImages, TerminalRenderer,
    };
    use crate::gui::renderer::gl_facade::Gl;
    use crate::gui::renderer::gl_facade::recording::{GlCallPayload, RecordingState};
    use freminal_common::config::BackgroundImageMode;
    use freminal_terminal_emulator::ImageLayer;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// Floats of one cell-background instance.
    const CELL: usize = super::BG_INSTANCE_FLOATS;

    static NO_IMAGES: std::sync::LazyLock<
        HashMap<u64, Arc<freminal_terminal_emulator::InlineImage>>,
    > = std::sync::LazyLock::new(HashMap::new);
    static NO_SELECTED_PIXELS: std::sync::LazyLock<HashMap<u64, Arc<[u8]>>> =
        std::sync::LazyLock::new(HashMap::new);

    /// What sits under the cells of the frame being recorded.
    #[derive(Clone, Copy)]
    enum Under {
        Nothing,
        BackgroundImage,
        BelowBackgroundImage,
    }

    /// The recorded calls of one frame, as `(method, payload)`.
    type Calls = Vec<(&'static str, GlCallPayload)>;

    fn recorded(gl: &Gl<'_>) -> Calls {
        gl.recorded()
            .map(RecordingState::calls)
            .unwrap_or_default()
            .into_iter()
            .map(|call| (call.method, call.payload))
            .collect()
    }

    fn methods(calls: &Calls, wanted: &[&str]) -> Vec<&'static str> {
        calls
            .iter()
            .map(|(method, _)| *method)
            .filter(|method| wanted.contains(method))
            .collect()
    }

    fn renderer(gl: &Gl<'_>) -> TerminalRenderer {
        let mut renderer = TerminalRenderer::new();
        assert!(renderer.init(gl).is_ok(), "recording init succeeds");
        renderer
    }

    /// Give `renderer` a background image (a tiny PNG).
    fn load_background_image(renderer: &mut TerminalRenderer, gl: &Gl<'_>) {
        let loaded = freminal_common::test_temp::tempdir().is_ok_and(|dir| {
            let path = dir.path().join("bg.png");
            image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]))
                .save(&path)
                .is_ok()
                && renderer.update_background_image(gl, &path).is_ok()
        });
        assert!(loaded, "the background image loads against the recorder");
    }

    /// Record one full frame of `instances`, the last `listed_floats` of
    /// which are listed cells.
    fn full_frame(
        instances: &[f32],
        listed_floats: usize,
        background: PaneBackground,
        under: Under,
    ) -> Calls {
        let gl = Gl::recording();
        let mut renderer = renderer(&gl);
        if matches!(under, Under::BackgroundImage) {
            load_background_image(&mut renderer, &gl);
        }
        let mut atlas = GlyphAtlas::new(32, 128);
        let layers = ImageLayerRanges {
            below_background: 0..1,
            below_text: 1..1,
            above_text: 1..1,
        };
        let order = [ImageDrawEntry {
            instance_id: 1,
            image_id: 1,
            layer: ImageLayer::BelowBackground,
        }];
        let below = matches!(under, Under::BelowBackgroundImage);
        if let Some(state) = gl.recorded() {
            state.clear();
        }
        renderer.draw_with_verts(
            &gl,
            &mut atlas,
            FrameDrawInputs {
                bg_instances: instances,
                listed_bg_floats: listed_floats,
                deco_verts: &[],
                fg_instances: &[],
                image_verts: &[],
                image_draw_order: if below { &order } else { &[] },
                image_layers: if below {
                    &layers
                } else {
                    &ImageLayerRanges::EMPTY
                },
                images: SceneImages {
                    snap_images: &NO_IMAGES,
                    selected_pixels: &NO_SELECTED_PIXELS,
                },
                active_screen: BufferType::Primary,
                image_colors: &ImagePalette::default(),
                viewport_width: 800,
                viewport_height: 600,
                cell_width: 10.0,
                cell_height: 20.0,
                background,
                bg_image_opacity: 1.0,
                bg_image_mode: BackgroundImageMode::default(),
            },
            None,
        );
        recorded(&gl)
    }

    const fn translucent_no_fill() -> PaneBackground {
        PaneBackground {
            opacity: 0.6,
            base_fill: None,
        }
    }

    const fn translucent_fill() -> PaneBackground {
        PaneBackground {
            opacity: 0.6,
            base_fill: Some([0.25, 0.5, 0.75]),
        }
    }

    const BLEND_AND_INSTANCED: &[&str] = &["enable", "disable", "draw_arrays_instanced"];

    #[test]
    fn an_unchanged_translucent_pane_makes_no_blend_call_and_no_base_fill_draw() {
        for under in [Under::Nothing, Under::BackgroundImage] {
            let calls = full_frame(&[], 0, translucent_no_fill(), under);

            assert!(
                methods(&calls, &["enable", "disable"]).is_empty(),
                "no blend toggle without a base fill or a listed range"
            );
            let plain_draws = methods(&calls, &["draw_arrays"]).len();
            let expected = usize::from(matches!(under, Under::BackgroundImage));
            assert_eq!(
                plain_draws, expected,
                "the only quad is the background image itself, never a base fill"
            );
        }
    }

    #[test]
    fn the_base_fill_is_drawn_with_blending_off_and_blending_restored() {
        let calls = full_frame(&[], 0, translucent_fill(), Under::Nothing);

        assert_eq!(
            methods(&calls, &["disable", "draw_arrays", "enable"]),
            ["disable", "draw_arrays", "enable"]
        );
        let fill = calls.iter().find(|(method, _)| *method == "draw_arrays");
        assert_eq!(
            fill.map(|(_, payload)| *payload),
            Some(GlCallPayload::Draw {
                vertices: 6,
                instances: 1
            })
        );
    }

    #[test]
    fn the_base_fill_replaces_over_a_background_image_too() {
        let calls = full_frame(&[], 0, translucent_fill(), Under::BackgroundImage);

        // The fill is the first quad: drawn replacing, before the image.
        assert_eq!(
            methods(&calls, &["disable", "draw_arrays", "enable"]),
            ["disable", "draw_arrays", "enable", "draw_arrays"]
        );
    }

    #[test]
    fn a_listed_range_replaces_when_nothing_is_drawn_under_the_cells() {
        let instances = vec![0.5_f32; 2 * CELL];
        let calls = full_frame(&instances, CELL, translucent_no_fill(), Under::Nothing);

        assert_eq!(
            methods(&calls, BLEND_AND_INSTANCED),
            [
                "draw_arrays_instanced",
                "disable",
                "draw_arrays_instanced",
                "enable"
            ]
        );
        let counts: Vec<u32> = calls
            .iter()
            .filter_map(|(method, payload)| match (*method, payload) {
                ("draw_arrays_instanced", GlCallPayload::Draw { instances, .. }) => {
                    Some(*instances)
                }
                _ => None,
            })
            .collect();
        assert_eq!(counts, [1, 1], "one opaque cell, then one listed cell");
    }

    #[test]
    fn a_listed_range_blends_over_a_background_image() {
        let instances = vec![0.5_f32; 2 * CELL];
        let calls = full_frame(
            &instances,
            CELL,
            translucent_no_fill(),
            Under::BackgroundImage,
        );

        assert_eq!(
            methods(&calls, BLEND_AND_INSTANCED),
            ["draw_arrays_instanced", "draw_arrays_instanced"]
        );
    }

    #[test]
    fn a_listed_range_blends_over_an_image_below_the_backgrounds() {
        let instances = vec![0.5_f32; 2 * CELL];
        let calls = full_frame(
            &instances,
            CELL,
            translucent_no_fill(),
            Under::BelowBackgroundImage,
        );

        assert_eq!(
            methods(&calls, BLEND_AND_INSTANCED),
            ["draw_arrays_instanced", "draw_arrays_instanced"]
        );
    }

    #[test]
    fn an_empty_listed_range_is_one_draw_with_no_blend_call() {
        let instances = vec![0.5_f32; 2 * CELL];
        let calls = full_frame(&instances, 0, translucent_no_fill(), Under::Nothing);

        assert_eq!(
            methods(&calls, BLEND_AND_INSTANCED),
            ["draw_arrays_instanced"]
        );
    }

    #[test]
    fn a_frame_of_only_listed_cells_draws_just_the_replacing_range() {
        let instances = vec![0.5_f32; 2 * CELL];
        let calls = full_frame(&instances, 2 * CELL, translucent_no_fill(), Under::Nothing);

        assert_eq!(
            methods(&calls, BLEND_AND_INSTANCED),
            ["disable", "draw_arrays_instanced", "enable"]
        );
    }

    #[test]
    fn the_listed_range_starts_its_own_attribute_setup() {
        let instances = vec![0.5_f32; 2 * CELL];
        let without = full_frame(&instances, 0, translucent_no_fill(), Under::Nothing);
        let with = full_frame(&instances, CELL, translucent_no_fill(), Under::Nothing);

        let pointers = |calls: &Calls| methods(calls, &["vertex_attrib_pointer_f32"]).len();
        assert_eq!(
            pointers(&with),
            2 * pointers(&without),
            "the second range re-points the vertex and both instance attributes"
        );
    }

    #[test]
    fn a_cursor_only_frame_redraws_the_listed_range_replacing() {
        let gl = Gl::recording();
        let mut renderer = renderer(&gl);
        let mut atlas = GlyphAtlas::new(32, 128);
        let instances = vec![0.5_f32; 2 * CELL];
        renderer.draw_with_verts(
            &gl,
            &mut atlas,
            FrameDrawInputs {
                bg_instances: &instances,
                listed_bg_floats: CELL,
                deco_verts: &[],
                fg_instances: &[],
                image_verts: &[],
                image_draw_order: &[],
                image_layers: &ImageLayerRanges::EMPTY,
                images: SceneImages {
                    snap_images: &NO_IMAGES,
                    selected_pixels: &NO_SELECTED_PIXELS,
                },
                active_screen: BufferType::Primary,
                image_colors: &ImagePalette::default(),
                viewport_width: 800,
                viewport_height: 600,
                cell_width: 10.0,
                cell_height: 20.0,
                background: translucent_no_fill(),
                bg_image_opacity: 1.0,
                bg_image_mode: BackgroundImageMode::default(),
            },
            None,
        );
        if let Some(state) = gl.recorded() {
            state.clear();
        }

        renderer.draw_with_cursor_only_update(
            &gl,
            &mut atlas,
            CursorOnlyDrawInputs {
                deco_verts: &[],
                bg_inst_total_floats: instances.len(),
                listed_bg_floats: CELL,
                fg_total_floats: 0,
                image_total_floats: 0,
                image_draw_order: &[],
                image_layers: &ImageLayerRanges::EMPTY,
                active_screen: BufferType::Primary,
                viewport_width: 800,
                viewport_height: 600,
                cell_width: 10.0,
                cell_height: 20.0,
                background: translucent_no_fill(),
                bg_image_opacity: 1.0,
                bg_image_mode: BackgroundImageMode::default(),
            },
            None,
        );

        assert_eq!(
            methods(&recorded(&gl), BLEND_AND_INSTANCED),
            [
                "draw_arrays_instanced",
                "disable",
                "draw_arrays_instanced",
                "enable"
            ]
        );
    }
}
