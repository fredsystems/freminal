// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pure CPU vertex builders for the terminal rendering pipeline.
//!
//! All functions in this module are fully testable without a GL context.
//! They build flat `Vec<f32>` buffers that are subsequently uploaded to the
//! GPU by the [`super::gpu`] module.

use conv2::{ApproxFrom, ConvUtil, ValueFrom};
use freminal_common::buffer_states::fonts::{
    BlinkState, Concealment, FontDecorationFlags, FontDecorations,
};
use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
use freminal_common::colors::{ResolvedColors, TransparentBackgroundColors};
use freminal_common::cursor::CursorVisualStyle;
use freminal_terminal_emulator::LineWidth;
use freminal_terminal_emulator::io::SelectionShape;
use std::sync::Arc;

use super::super::{
    atlas::{AtlasEntry, GlyphAtlas, GlyphKey},
    colors::{
        command_block_hover_bg_f, internal_color_to_gl, internal_color_to_gl_core,
        search_current_bg_f, search_match_bg_f, selection_bg_cell_f, selection_text_f,
    },
    font_manager::FontManager,
    shaping::{ShapedGlyph, ShapedLine},
    terminal::cursor_appearance::CursorAppearance,
};

mod block_glyphs;
mod cursor_block;
mod glyph_cells;
mod selected_blocks;

pub(super) use block_glyphs::BlockDecorationGeometry;
pub use cursor_block::{CursorBlockExtent, snapshot_cursor_block};
pub(super) use glyph_cells::for_each_character;
use selected_blocks::blocks_cover;
pub use selected_blocks::{SelectedBlockRow, rows_with_blocks, selected_block_rows};

// ---------------------------------------------------------------------------
//  GL numeric conversion helpers (used by vertex builders)
// ---------------------------------------------------------------------------
//
// The vertex builders use f32 for GPU coordinate math and need checked
// conversions from usize/u32.  These mirror the helpers in gpu.rs but are
// reproduced here to keep this module self-contained (no cross-submodule
// dependency on gpu.rs).

use tracing::error;

/// Convert a `usize` to `f32` for GPU coordinate math.
#[inline]
pub(super) fn gl_f32(val: usize) -> f32 {
    val.approx_as::<f32>().unwrap_or_else(|_| {
        error!("gl_f32: usize {val} cannot be approximated as f32");
        0.0
    })
}

/// Convert a `u32` to `f32` for GPU cell-dimension math.
#[inline]
pub(super) fn gl_f32_u32(val: u32) -> f32 {
    f32::approx_from(val).unwrap_or_else(|_| {
        error!("gl_f32_u32: u32 {val} cannot be approximated as f32");
        0.0
    })
}

/// Horizontal scale factor for a given `LineWidth`.
///
/// DECDWL and DECDHL rows render at 2× horizontal width; normal rows are 1×.
#[inline]
pub(super) const fn x_scale(lw: LineWidth) -> f32 {
    match lw {
        LineWidth::Normal => 1.0,
        LineWidth::DoubleWidth | LineWidth::DoubleHeightTop | LineWidth::DoubleHeightBottom => 2.0,
    }
}

// ---------------------------------------------------------------------------
//  DECSCNM (screen reverse video) × SGR-7 compose
// ---------------------------------------------------------------------------
//
// `StateColors::color()` / `StateColors::background_color()` already resolve
// per-cell SGR-7 (reverse video) before vertex.rs ever sees a color:
// `color()` returns the SGR-7-effective foreground, `background_color()`
// returns the SGR-7-effective background. SGR-7 swaps the stored colours
// verbatim, default variants included (`Default` becomes the background,
// `DefaultBackground` the foreground); `ResolvedColors::rgb` then resolves
// them to the pane's current default fg/bg, OSC 10/11 overrides included.
//
// DECSCNM (whole-screen reverse video) must compose with SGR-7 by XOR: a
// cell's fg/bg should appear swapped when *exactly one* of {SGR-7, DECSCNM}
// is active (both active cancels out back to normal).
//
// Rather than re-implement the swap (and duplicate `StateColors`' handling),
// we exploit an accessor-swap identity: when DECSCNM is
// active, calling the OPPOSITE accessor reproduces the XOR exactly:
//
// - DECSCNM off -> use the accessor for the property we want (today's
//   behavior: SGR-7 alone determines the swap).
// - DECSCNM on  -> use the OTHER accessor. If SGR-7 is off, this yields the
//   swapped color (DECSCNM alone flips it). If SGR-7 is also on, the two
//   swaps cancel and we get the un-swapped color back (XOR cancels).
//
// All per-cell color reads in this module MUST route through these two
// helpers rather than calling `StateColors::color()` /
// `StateColors::background_color()` directly, so DECSCNM composes
// consistently everywhere colors are resolved.

/// Effective foreground color for a cell: composes per-cell SGR-7 (already
/// resolved inside `colors.color()`/`colors.background_color()`) with
/// whole-screen DECSCNM by XOR, via the opposite-accessor trick documented
/// above.
#[inline]
pub(super) const fn effective_fg(
    colors: &freminal_common::buffer_states::cursor::StateColors,
    screen_inversion: ScreenInversion,
) -> freminal_common::colors::TerminalColor {
    match screen_inversion {
        ScreenInversion::Reversed => colors.background_color(),
        ScreenInversion::Normal => colors.color(),
    }
}

/// The pane's default background under `screen_inversion`: the colour the
/// base fill paints (and, with no fill needed, the colour the panel beneath the
/// pane already shows). Normal video: the default *background*. DECSCNM: the
/// default *foreground*, because DECSCNM swaps the two and the base fill is
/// the reversed default background. The same at every opacity: the fill
/// carries the opacity, so a cell whose effective background is this colour
/// emits no instance (it would only draw over what already shows), and every
/// other background is drawn over the fill (opaque, unless a program listed its
/// colour as transparent).
#[inline]
pub(super) const fn pane_base_color(
    screen_inversion: ScreenInversion,
) -> freminal_common::colors::TerminalColor {
    match screen_inversion {
        ScreenInversion::Reversed => freminal_common::colors::TerminalColor::Default,
        ScreenInversion::Normal => freminal_common::colors::TerminalColor::DefaultBackground,
    }
}

/// Whether `color` is `base` (the [`pane_base_color`]): the cell-background
/// skip test, written as a pattern match rather than `==` so it stays a
/// discriminant test in the per-run hot loop of [`build_background_instances`].
#[inline]
const fn is_pane_base_color(
    color: freminal_common::colors::TerminalColor,
    base: freminal_common::colors::TerminalColor,
) -> bool {
    use freminal_common::colors::TerminalColor;
    matches!(
        (base, color),
        (
            TerminalColor::DefaultBackground,
            TerminalColor::DefaultBackground
        ) | (TerminalColor::Default, TerminalColor::Default)
    )
}

/// Effective background color for a cell — the mirror of [`effective_fg`].
#[inline]
const fn effective_bg(
    colors: &freminal_common::buffer_states::cursor::StateColors,
    screen_inversion: ScreenInversion,
) -> freminal_common::colors::TerminalColor {
    match screen_inversion {
        ScreenInversion::Reversed => colors.color(),
        ScreenInversion::Normal => colors.background_color(),
    }
}

/// The colour a cell's text is drawn in: the effective foreground (SGR-7 and
/// DECSCNM composed), dimmed when the cell is faint.
///
/// The one definition of a glyph's colour. The foreground pass emits it, and
/// the extra cursors take it as the colour of a reverse-video cursor, so the
/// two cannot disagree about what "the cell's foreground" is.
#[inline]
pub(crate) fn cell_effective_fg(
    cell_colors: &freminal_common::buffer_states::cursor::StateColors,
    decorations: FontDecorationFlags,
    screen_inversion: ScreenInversion,
    colors: &ResolvedColors,
) -> [f32; 4] {
    internal_color_to_gl(
        effective_fg(cell_colors, screen_inversion),
        decorations.contains(FontDecorations::Faint),
        colors,
    )
}

/// A cell's effective background colour, never dimmed: the text colour of a
/// reverse-video cursor, which must stay legible against a dimmed cursor.
#[inline]
pub(crate) fn cell_effective_bg_undimmed(
    cell_colors: &freminal_common::buffer_states::cursor::StateColors,
    screen_inversion: ScreenInversion,
    colors: &ResolvedColors,
) -> [f32; 4] {
    internal_color_to_gl(effective_bg(cell_colors, screen_inversion), false, colors)
}

// ---------------------------------------------------------------------------
//  Vertex stride constants (in f32 components)
// ---------------------------------------------------------------------------

/// Decoration vertex: `x, y, r, g, b, a` — 6 floats per vertex.
///
/// Used for underlines, strikethrough, cursor, and selection highlight quads.
pub(super) const DECO_VERTEX_FLOATS: usize = 6;

/// Foreground instance: `glyph_x, glyph_y, glyph_w, glyph_h, u0, v0, u1, v1,
/// r, g, b, a, is_color` — 13 floats per glyph instance.
pub(crate) const FG_INSTANCE_FLOATS: usize = 13;

/// Image vertex: `x, y, u, v` — 4 floats per vertex.
pub(super) const IMG_VERTEX_FLOATS: usize = 4;

/// Vertices per quad (2 triangles, 6 vertices).
pub(crate) const VERTS_PER_QUAD: usize = 6;

/// Floats for one cursor quad in the decoration VBO.
pub const CURSOR_QUAD_FLOATS: usize = VERTS_PER_QUAD * DECO_VERTEX_FLOATS;

/// Per-instance data: `col, row, r, g, b, a` — 6 floats per cell instance.
///
/// `a` is final: only non-default backgrounds are drawn, and they are opaque
/// at any `background_opacity` (a faint cell keeps its faint alpha) unless a
/// program listed the colour as transparent, in which case `a` is the listed
/// opacity (see [`ListedBackgrounds`]). The instance shader uses it as is and
/// premultiplies the colour.
pub(crate) const BG_INSTANCE_FLOATS: usize = 6;

// ---------------------------------------------------------------------------
//  Transparent background colours
// ---------------------------------------------------------------------------

/// Whether the backgrounds a program listed as transparent are drawn with their
/// own opacity, and the colours and window opacity that decide it.
///
/// The listed colours only matter when the window itself is translucent: at
/// full window opacity they are drawn exactly as every other background. The
/// gate is decided once per frame by [`Self::gate`], so the default path (an
/// opaque window, or no listed colours) never looks at a colour per cell.
#[derive(Clone, Copy, Debug)]
pub enum ListedBackgrounds<'a> {
    /// Every cell background is opaque and the pane base fill follows the
    /// window opacity.
    Opaque,
    /// A cell whose background is listed is drawn with the listed opacity.
    Translucent {
        /// The listed colours.
        colors: &'a TransparentBackgroundColors,
        /// The window background opacity, in `0.0..=1.0`, that a listed colour
        /// following the window resolves to.
        window_opacity: f32,
    },
}

impl<'a> ListedBackgrounds<'a> {
    /// [`Self::Translucent`] when the window opacity is below one and at least
    /// one colour is listed; [`Self::Opaque`] otherwise (a NaN opacity
    /// included).
    #[must_use]
    pub fn gate(colors: &'a TransparentBackgroundColors, window_opacity: f32) -> Self {
        if window_opacity < 1.0 && !colors.is_empty() {
            Self::Translucent {
                colors,
                window_opacity,
            }
        } else {
            Self::Opaque
        }
    }

    /// The listed colours that can change what is drawn: `colors` when the
    /// gate is on, no colours otherwise. Two frames that agree on this and on
    /// everything else draw identical backgrounds, so it is what a pane
    /// compares to decide whether the list changed for it.
    #[must_use]
    pub fn effective_colors(
        colors: &'a TransparentBackgroundColors,
        window_opacity: f32,
    ) -> TransparentBackgroundColors {
        match Self::gate(colors, window_opacity) {
            Self::Translucent { colors, .. } => *colors,
            Self::Opaque => TransparentBackgroundColors::empty(),
        }
    }

    /// The opacity a background of colour `rgb` is drawn with, or `None` when
    /// the gate is off or the colour is not listed.
    #[must_use]
    pub fn alpha_for(self, rgb: (u8, u8, u8)) -> Option<f32> {
        match self {
            Self::Opaque => None,
            Self::Translucent {
                colors,
                window_opacity,
            } => colors.alpha_for(rgb, window_opacity),
        }
    }
}

/// What [`build_background_instances_listed`] produced besides the instance and
/// decoration buffers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackgroundBuild {
    /// Where the cursor quads sit in the decoration buffer.
    pub cursor: CursorVertRange,
    /// How many floats at the **end** of the instance buffer are cells drawn
    /// with a listed opacity. The floats before them are the opaque cells.
    pub listed_floats: usize,
}

// ---------------------------------------------------------------------------
//  Public vertex-builder types
// ---------------------------------------------------------------------------

/// Options controlling per-glyph foreground rendering.
///
/// Bundled to keep `build_foreground_instances` within the 7-argument lint limit.
pub struct FgRenderOptions<'a> {
    /// Normalised selection region `(start_col, start_row, end_col, end_row)`,
    /// or `None` when no selection is active.
    pub selection: Option<(usize, usize, usize, usize)>,
    /// The geometry of the selection.
    ///
    /// [`SelectionShape::Linear`] is a linear span; with
    /// [`SelectionShape::Block`] (Alt+drag) every row in the range uses the
    /// same column boundaries (`start_col`..=`end_col`).
    pub selection_shape: SelectionShape,
    /// The slices of the text sizing blocks the selection covers any cell of,
    /// painted as selected whole; empty when the selection touches no block
    /// (see [`selected_block_rows`]).
    pub selected_blocks: &'a [SelectedBlockRow],
    /// Whether slow-blink (SGR 5) text is currently in its visible phase.
    pub text_blink_slow_visible: bool,
    /// Whether fast-blink (SGR 6) text is currently in its visible phase.
    pub text_blink_fast_visible: bool,
    /// Whether DECSCNM (whole-screen reverse video) is active for this
    /// pane. Composed with per-cell SGR-7 by XOR via `effective_fg` /
    /// `effective_bg`.
    pub screen_inversion: ScreenInversion,
    /// The text colours the extra cursors (kitty multiple-cursors protocol)
    /// impose on the cells under them, or `None` when no extra recolours any
    /// text. `None` leaves every instance exactly as it is without extras.
    pub extra_text: Option<&'a ExtraCursorTextOverrides>,
    /// The pane's width in columns, which bounds what a text sizing block may
    /// draw on a double-width row (its cells are twice as wide there, so a
    /// block in the right half would otherwise reach past the pane). `0` means
    /// the width is not known and nothing is bounded.
    pub term_width_cols: usize,
}

impl FgRenderOptions<'_> {
    /// Convenience constructor for the common case where all text is fully visible
    /// (e.g. internal helper calls and tests that do not exercise blink).
    #[must_use]
    pub const fn all_visible(selection: Option<(usize, usize, usize, usize)>) -> Self {
        Self {
            selection,
            selection_shape: SelectionShape::Linear,
            selected_blocks: &[],
            text_blink_slow_visible: true,
            text_blink_fast_visible: true,
            screen_inversion: ScreenInversion::Normal,
            extra_text: None,
            term_width_cols: 0,
        }
    }
}

/// The colour an extra cursor gives the text of one cell it covers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ExtraCursorTextColor {
    /// A fixed RGBA colour (the protocol's text colour, `30`).
    Color([f32; 4]),
    /// The cell's own effective background, undimmed: the text of a
    /// reverse-video cursor, and of the protocol's special text colour.
    CellBackground,
}

/// One horizontal run of cells whose text an extra cursor recolours.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ExtraCursorTextRun {
    /// Screen row of the run, the row index the foreground pass iterates.
    pub row: usize,
    /// First column of the run.
    pub left: usize,
    /// Last column of the run (inclusive).
    pub right: usize,
    /// What the text in those cells is drawn as.
    pub color: ExtraCursorTextColor,
}

/// Every run of text the extra cursors recolour in one frame, in screen rows.
///
/// The invariant: runs are sorted by `(row, left)` and do not overlap, so the
/// runs of one row are a contiguous slice found by binary search and a column
/// is looked up by binary search within it. Equality is by value, which is how
/// a frame learns that the recoloured text differs from what is baked into the
/// foreground instances already on screen.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ExtraCursorTextOverrides {
    runs: Vec<ExtraCursorTextRun>,
}

impl ExtraCursorTextOverrides {
    /// The overrides for `runs`, sorted into the order the lookups need.
    #[must_use]
    pub fn new(mut runs: Vec<ExtraCursorTextRun>) -> Self {
        runs.sort_by_key(|run| (run.row, run.left));
        Self { runs }
    }

    /// Whether no text is recoloured.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// The runs, sorted by row then first column.
    #[must_use]
    pub fn runs(&self) -> &[ExtraCursorTextRun] {
        &self.runs
    }

    /// These overrides plus `run`, unless a run already on its row covers any
    /// of its columns, in which case the existing run wins: the main cursor's
    /// text colour yields to an extra cursor drawn over the same cell, which
    /// is painted after it.
    #[must_use]
    pub fn with_run_unless_covered(&self, run: ExtraCursorTextRun) -> Self {
        let covered = self
            .row_runs(run.row)
            .iter()
            .any(|other| other.left <= run.right && run.left <= other.right);
        if covered {
            return self.clone();
        }
        let mut runs = self.runs.clone();
        runs.push(run);
        Self::new(runs)
    }

    /// The runs on screen row `row`.
    #[must_use]
    pub fn row_runs(&self, row: usize) -> &[ExtraCursorTextRun] {
        let start = self.runs.partition_point(|run| run.row < row);
        let end = self.runs.partition_point(|run| run.row <= row);
        &self.runs[start..end]
    }
}

/// The override covering any column of `row_runs` (one row's runs, as
/// [`ExtraCursorTextOverrides::row_runs`] returns them) in
/// `col..col + cells`, if there is one.
fn text_override_in(
    row_runs: &[ExtraCursorTextRun],
    col: usize,
    cells: usize,
) -> Option<ExtraCursorTextColor> {
    if row_runs.is_empty() {
        return None;
    }
    let last = col.saturating_add(cells.max(1).saturating_sub(1));
    let first = row_runs.partition_point(|run| run.right < col);
    row_runs
        .get(first)
        .filter(|run| run.left <= last)
        .map(|run| run.color)
}

// ---------------------------------------------------------------------------
//  Build background instances + decoration verts
// ---------------------------------------------------------------------------

/// Which half of its blink cycle the cursor is currently in.
///
/// Only blinking DECSCUSR styles consult it (see `cursor_blink_is_visible`);
/// steady styles and [`CursorAppearance::Hollow`] ignore it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorBlinkPhase {
    /// The visible half of the cycle.
    On,
    /// The hidden half of the cycle.
    Off,
}

impl CursorBlinkPhase {
    /// Convert the blink clock's raw "is it in the on half" answer into a
    /// phase. This is the single bool -> enum boundary for the cursor; the
    /// renderer API itself never carries the bool.
    #[must_use]
    pub const fn from_blink_on(blink_on: bool) -> Self {
        if blink_on { Self::On } else { Self::Off }
    }
}

/// Whether a cursor with `appearance` puts any geometry on screen in `phase`.
///
/// The single gate the quad builder applies, exposed so the code that decides
/// which extra cursors to draw (and which pixels they damage) cannot disagree
/// with the builder: hidden draws nothing, a hollow box ignores the phase, and
/// a solid style is gated by its own blink state.
#[must_use]
pub const fn cursor_appearance_is_drawn(
    appearance: &CursorAppearance,
    phase: CursorBlinkPhase,
) -> bool {
    match appearance {
        // A lock is painted by the pane, not drawn as cursor geometry.
        CursorAppearance::Hidden | CursorAppearance::Locked => false,
        CursorAppearance::Hollow => true,
        CursorAppearance::Solid(style) => cursor_blink_is_visible(style, phase),
    }
}

/// Returns whether the cursor should be visible given its style and blink phase.
const fn cursor_blink_is_visible(style: &CursorVisualStyle, phase: CursorBlinkPhase) -> bool {
    match style {
        CursorVisualStyle::BlockCursorSteady
        | CursorVisualStyle::UnderlineCursorSteady
        | CursorVisualStyle::VerticalLineCursorSteady => true,
        CursorVisualStyle::BlockCursorBlink
        | CursorVisualStyle::UnderlineCursorBlink
        | CursorVisualStyle::VerticalLineCursorBlink => matches!(phase, CursorBlinkPhase::On),
    }
}

/// Everything the vertex builders need to draw one pane's cursor.
///
/// Shared by [`build_background_instances`] (full rebuild, cursor quads
/// appended last in `deco`) and [`build_cursor_verts_only`] (cursor-only
/// patch), so both emit identical geometry for identical params.
#[derive(Debug, Clone, PartialEq)]
pub struct CursorDrawParams {
    /// What to draw: nothing, a solid DECSCUSR-style cursor, or a hollow box.
    pub appearance: CursorAppearance,
    /// Visual column of the cursor, in (possibly fractional, trail-animated)
    /// cells.
    pub col: f32,
    /// Visual row of the cursor, in (possibly fractional, trail-animated)
    /// cells.
    pub row: f32,
    /// RGBA cursor color, resolved by the caller (theme + override).
    pub color: [f32; 4],
    /// Horizontal scale of the cursor's row: `2.0` on DECDWL/DECDHL rows,
    /// `1.0` otherwise.
    pub x_scale: f32,
    /// Current blink phase; only consulted by solid blinking styles.
    pub blink_on: CursorBlinkPhase,
    /// The text sizing block the cursor's cell belongs to, if any. The main
    /// cursor is then drawn large, over the whole block; `None` is an
    /// ordinary cell, drawn as one cell.
    pub block: Option<CursorBlockExtent>,
    /// The extra cursors (kitty multiple-cursors protocol) drawn after the
    /// main one, in run order. Empty when there are none, in which case the
    /// output is exactly the main cursor's. Extras stay on single cells even
    /// inside a block.
    pub extras: Vec<ExtraCursorDraw>,
}

/// One horizontal run of extra cursors that share a shape, colour and row.
///
/// Extras sit on whole cells: unlike the main cursor they do not glide, so the
/// position is an integer column and row held as floats. A run of `cells`
/// cells draws one cursor per cell (a hollow cursor is four quads per cell), so
/// the quad count is a function of the cell count alone.
#[derive(Debug, Clone, PartialEq)]
pub struct ExtraCursorDraw {
    /// What to draw on every cell of the run. Never [`CursorAppearance::Hidden`]
    /// and never a solid style in its blink-off phase: the builder of this
    /// value omits such runs.
    pub appearance: CursorAppearance,
    /// Screen row of the run.
    pub row: f32,
    /// Column of the run's first cell.
    pub col: f32,
    /// Number of cells in the run (at least one).
    pub cells: usize,
    /// RGBA colour of every cursor of the run.
    pub color: [f32; 4],
    /// Horizontal scale of the run's row (`2.0` on DECDWL/DECDHL rows).
    pub x_scale: f32,
    /// Blink phase the run is drawn in.
    pub blink_on: CursorBlinkPhase,
}

impl ExtraCursorDraw {
    /// Pixel position of the run's top-left corner relative to the terminal
    /// viewport, and its width in pixels, for the given cell size.
    ///
    /// The same formula as [`CursorDrawParams::pixel_origin`] (the x position
    /// scaled by the row's x scale), so the pixels drawn and the pixels the
    /// damage rect names cannot drift apart.
    #[must_use]
    pub fn pixel_extent(&self, cell_width: u32, cell_height: u32) -> (f32, f32, f32) {
        let cw = gl_f32_u32(cell_width) * self.x_scale;
        (
            self.col * cw,
            self.row * gl_f32_u32(cell_height),
            gl_f32(self.cells) * cw,
        )
    }
}

impl CursorDrawParams {
    /// Pixel position of the cursor cell's top-left corner, relative to the
    /// terminal viewport's top-left, for the given cell size in physical
    /// pixels.
    ///
    /// This is the single definition of the cursor's origin: the quad
    /// builders anchor their geometry on it and the cursor-only damage rect
    /// is derived from it, so the pixels drawn and the pixels declared dirty
    /// cannot drift apart. The x position is scaled by [`Self::x_scale`] so
    /// it aligns with the magnified glyphs of a DECDWL/DECDHL row.
    #[must_use]
    pub fn pixel_origin(&self, cell_width: u32, cell_height: u32) -> (f32, f32) {
        (
            self.col * gl_f32_u32(cell_width) * self.x_scale,
            self.row * gl_f32_u32(cell_height),
        )
    }

    /// The rectangle the main cursor is drawn in, `(x, y, width, height)` in
    /// pixels: its own cell, or the whole block when it is on a block's cell.
    ///
    /// The single definition of the cursor's extent, shared by the quad
    /// builder and the damage rect, so the pixels drawn and the pixels
    /// declared dirty cannot drift apart. The rectangle may reach past the
    /// pane (a block whose top row has scrolled out): the viewport clips what
    /// is drawn and the damage consumers clamp what is declared.
    #[must_use]
    pub fn drawn_rect(&self, cell_width: u32, cell_height: u32) -> (f32, f32, f32, f32) {
        let cw = gl_f32_u32(cell_width) * self.x_scale;
        let ch = gl_f32_u32(cell_height);
        let (cx, cy) = self.pixel_origin(cell_width, cell_height);
        self.block.map_or((cx, cy, cw, ch), |block| {
            (
                gl_f32(block.cells_left).mul_add(-cw, cx),
                gl_f32(block.rows_above).mul_add(-ch, cy),
                gl_f32(block.columns) * cw,
                gl_f32(block.rows) * ch,
            )
        })
    }
}

/// The exact float range the cursor occupies inside a decoration buffer.
///
/// `len == 0` when nothing was drawn (hidden, or a blinking cursor in its off
/// phase). Otherwise `start` is the buffer length before the cursor quads
/// were pushed and `len` is how many floats they occupy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorVertRange {
    /// Index of the first cursor float in the decoration buffer.
    pub start: usize,
    /// Number of cursor floats (`0` when no cursor was drawn).
    pub len: usize,
}

/// Append the cursor's quads for `params` to `out`.
///
/// - [`CursorAppearance::Hidden`] and [`CursorAppearance::Locked`] append
///   nothing (the lock is painted by the pane).
/// - [`CursorAppearance::Solid`] appends one quad (when the style's blink
///   gate is open): a full cell for block, a bottom bar for underline, a left
///   bar for vertical line.
/// - [`CursorAppearance::Hollow`] appends four non-overlapping border quads
///   (see [`push_hollow_cursor_quads`]) and ignores the blink phase.
///
/// The pixel origin is `(col * cell_width * x_scale, row * cell_height)`.
///
/// The extra cursors follow the main one, in run order and left to right
/// within a run; with none, the output is the main cursor's alone.
fn push_cursor_quads(
    params: &CursorDrawParams,
    cell_width: u32,
    cell_height: u32,
    out: &mut Vec<f32>,
) {
    let ch = gl_f32_u32(cell_height);
    let cw = gl_f32_u32(cell_width) * params.x_scale;
    push_cursor_cell(
        CursorLook {
            appearance: &params.appearance,
            blink_on: params.blink_on,
            color: params.color,
        },
        params.drawn_rect(cell_width, cell_height),
        (cw, ch),
        out,
    );

    for run in &params.extras {
        let (run_x, run_y, _) = run.pixel_extent(cell_width, cell_height);
        let cell_w = gl_f32_u32(cell_width) * run.x_scale;
        let look = CursorLook {
            appearance: &run.appearance,
            blink_on: run.blink_on,
            color: run.color,
        };
        for cell in 0..run.cells {
            push_cursor_cell(
                look,
                (gl_f32(cell).mul_add(cell_w, run_x), run_y, cell_w, ch),
                (cell_w, ch),
                out,
            );
        }
    }
}

/// How one cursor cell looks: what to draw, in which blink phase, in which
/// colour. The position and size are passed beside it.
#[derive(Clone, Copy)]
struct CursorLook<'a> {
    /// The appearance to draw.
    appearance: &'a CursorAppearance,
    /// The blink phase it is drawn in.
    blink_on: CursorBlinkPhase,
    /// RGBA colour.
    color: [f32; 4],
}

/// Append the quads of one cursor at `(cx, cy)` covering `(cw, ch)` pixels.
///
/// `(unit_w, unit_h)` is the size of one cell: the thickness of a bar, an underline or a
/// hollow border comes from it, so a cursor over a whole block keeps the
/// thickness it has on one cell.
fn push_cursor_cell(
    look: CursorLook<'_>,
    (cx, cy, cw, ch): (f32, f32, f32, f32),
    (unit_w, unit_h): (f32, f32),
    out: &mut Vec<f32>,
) {
    let color = look.color;

    match look.appearance {
        CursorAppearance::Hidden | CursorAppearance::Locked => {}
        CursorAppearance::Solid(style) => {
            if !cursor_blink_is_visible(style, look.blink_on) {
                return;
            }
            match style {
                CursorVisualStyle::BlockCursorBlink | CursorVisualStyle::BlockCursorSteady => {
                    push_quad(out, cx, cy, cx + cw, cy + ch, color);
                }
                CursorVisualStyle::UnderlineCursorBlink
                | CursorVisualStyle::UnderlineCursorSteady => {
                    let bar_h = (unit_h * 0.1).max(2.0);
                    push_quad(out, cx, cy + ch - bar_h, cx + cw, cy + ch, color);
                }
                CursorVisualStyle::VerticalLineCursorBlink
                | CursorVisualStyle::VerticalLineCursorSteady => {
                    let bar_w = (unit_w * 0.1).max(1.0);
                    push_quad(out, cx, cy, cx + bar_w, cy + ch, color);
                }
            }
        }
        CursorAppearance::Hollow => {
            push_hollow_cursor_quads(out, (cx, cy, cw, ch), unit_w, color);
        }
    }
}

/// Append a hollow-box cursor: four inset border quads (top, bottom, left,
/// right) that tile the border without overlapping.
///
/// The border thickness is `t = max(unit_w * 0.1, 1.0)` rounded to whole pixels
/// (and at least one pixel), where `unit_w` is one cell's drawn width
/// (`cell_width * x_scale`), so a DECDWL cursor gets a proportionally thicker
/// border. The top and bottom quads span the full width; the left and right
/// quads span only the interior height (`cy + t .. cy + ch - t`), so the
/// corners are blended exactly once. When the cell is too small to have an
/// interior (`2 * t >= cw` or `2 * t >= ch`) the cursor degrades to a single
/// filled quad covering the cell.
fn push_hollow_cursor_quads(
    out: &mut Vec<f32>,
    (cx, cy, cw, ch): (f32, f32, f32, f32),
    unit_w: f32,
    color: [f32; 4],
) {
    let t = (unit_w * 0.1).max(1.0).round().max(1.0);
    let x0 = cx;
    let y0 = cy;
    let x1 = cx + cw;
    let y1 = cy + ch;

    if 2.0 * t >= cw || 2.0 * t >= ch {
        push_quad(out, x0, y0, x1, y1, color);
        return;
    }

    push_quad(out, x0, y0, x1, y0 + t, color);
    push_quad(out, x0, y1 - t, x1, y1, color);
    push_quad(out, x0, y0 + t, x0 + t, y1 - t, color);
    push_quad(out, x1 - t, y0 + t, x1, y1 - t, color);
}

/// A search match span for match-highlight rendering.
///
/// Coordinates are in *visible-window* space matching the shaped-line
/// indices passed to [`build_background_instances`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchHighlight {
    /// Row index within the visible window (0 = top).
    pub row: usize,
    /// First highlighted column (inclusive).
    pub col_start: usize,
    /// Last highlighted column (inclusive).
    pub col_end: usize,
    /// `true` when this is the current (focused) match.
    pub is_current: bool,
}

/// Groups all frame-level rendering state required by [`build_background_instances`].
///
/// Passing a struct instead of 18 positional parameters keeps call sites
/// readable and eliminates the need for `#[allow(clippy::too_many_arguments)]`.
pub struct BackgroundFrame<'a> {
    pub shaped_lines: &'a [Arc<ShapedLine>],
    pub cell_width: u32,
    pub cell_height: u32,
    pub ascent: f32,
    pub underline_offset: f32,
    pub strikeout_offset: f32,
    pub stroke_size: f32,
    /// The cursor to draw (borrowed: the caller builds one
    /// [`CursorDrawParams`] per frame and shares it with the cursor-only
    /// path, avoiding a clone of the appearance).
    pub cursor: &'a CursorDrawParams,
    pub selection: Option<(usize, usize, usize, usize)>,
    pub selection_shape: SelectionShape,
    /// The slices of the text sizing blocks the selection covers any cell of,
    /// highlighted whole (see [`selected_block_rows`]).
    pub selected_blocks: &'a [SelectedBlockRow],
    pub match_highlights: &'a [MatchHighlight],
    /// Inclusive rendered-row range `[start, end]` for the OSC 133
    /// command block currently under the mouse, if any.  Drawn full
    /// width between search highlights and selection so the underlying
    /// text remains readable.
    pub command_block_hover_rows: Option<(usize, usize)>,
    /// Terminal width in columns, used to draw the hover-tint band the
    /// full row width regardless of how short individual shaped lines
    /// are.  Should match `TerminalSnapshot::term_width` at call time.
    pub term_width_cols: usize,
    /// Resolved terminal-content colours (theme, OSC 4 palette and OSC
    /// 10/11/17/19 overrides folded to RGB). Every cell, decoration and
    /// selection colour in this builder resolves through it; the cursor
    /// colour is carried separately in [`CursorDrawParams`].
    pub colors: &'a ResolvedColors,
    /// Whether DECSCNM (whole-screen reverse video) is active for this
    /// pane. Composed with per-cell SGR-7 by XOR via `effective_fg` /
    /// `effective_bg`.
    pub screen_inversion: ScreenInversion,
}

/// Build the two-pass background data: instanced cell BGs + decoration quads.
///
/// Returns `(bg_instances, deco_verts)`:
/// - `bg_instances`: flat `Vec<f32>` with `BG_INSTANCE_FLOATS` (6) floats per
///   cell that has a background the pane does not already show.  Each
///   instance is `(col, row, r, g, b, a)`.  Uploaded to the instance VBO and
///   drawn with `draw_arrays_instanced`.  `a` is final: a cell is drawn
///   only when its background is not the pane's default, and every such
///   background is opaque at any `background_opacity`. This entry point never
///   makes a background translucent; [`build_background_instances_listed`] does
///   for the colours a program listed as transparent.
/// - `deco_verts`: flat `Vec<f32>` with `DECO_VERTEX_FLOATS` (6) floats per
///   vertex.  Contains underline, strikethrough, selection highlight, and
///   cursor quads.  Uploaded to the decoration VBO and drawn with a plain
///   `draw_arrays` call.
///
/// The cursor quad (if visible) is always appended **last** in `deco_verts`
/// so that cursor-only partial updates can patch just the tail.
///
/// Returns the [`CursorVertRange`] the cursor occupies in `deco_verts`
/// (`len == 0` when no cursor geometry was appended). The caller **must** use
/// this return value (not its own guess from whether a cursor is wanted) to
/// compute where the cursor's tail begins for later cursor-only patches: the
/// wanted-cursor decision alone does not account for the blink-visibility
/// gate (`cursor_blink_is_visible`) applied here, and recomputing the append
/// decision independently let the two silently disagree whenever a full
/// rebuild happened to run during the cursor's blink-off phase:
/// the offset bookkeeping would then assume a cursor quad was appended when it
/// was not, causing a later cursor-only frame to blink the cursor back on by
/// overwriting whatever quad actually occupies that tail position — in
/// practice the bottom-most row's selection highlight quad, since selection
/// quads are appended in top-to-bottom row order and the bottom row's is
/// therefore always the last one pushed before the (absent) cursor quad.
#[must_use]
pub fn build_background_instances(
    frame: &BackgroundFrame<'_>,
    instances: &mut Vec<f32>,
    deco: &mut Vec<f32>,
) -> CursorVertRange {
    build_instances(frame, &NoListed, instances, deco).cursor
}

/// How the background builder treats listed transparent colours.
///
/// A policy is chosen once per frame and monomorphised into the builder, so
/// the default policy leaves no trace in the per-run loop.
trait ListedPolicy {
    /// Whether any run can be drawn with a listed opacity. Code gated on it is
    /// removed for a policy that sets it to `false`.
    const ACTIVE: bool;

    /// The opacity the run is drawn with, or `None` when it is drawn opaque.
    fn alpha(
        &self,
        run: &super::super::shaping::ShapedRun,
        background: freminal_common::colors::TerminalColor,
        rgba: [f32; 4],
        colors: &ResolvedColors,
    ) -> Option<f32>;
}

/// No colour is listed: every run is drawn opaque.
struct NoListed;

impl ListedPolicy for NoListed {
    const ACTIVE: bool = false;

    #[inline]
    fn alpha(
        &self,
        _run: &super::super::shaping::ShapedRun,
        _background: freminal_common::colors::TerminalColor,
        _rgba: [f32; 4],
        _colors: &ResolvedColors,
    ) -> Option<f32> {
        None
    }
}

/// Some colours are listed: a run on one of them gets the listed opacity.
struct Listed<'a>(ListedBackgrounds<'a>);

impl ListedPolicy for Listed<'_> {
    const ACTIVE: bool = true;

    #[inline]
    fn alpha(
        &self,
        run: &super::super::shaping::ShapedRun,
        background: freminal_common::colors::TerminalColor,
        rgba: [f32; 4],
        colors: &ResolvedColors,
    ) -> Option<f32> {
        listed_run_alpha(self.0, run, background, rgba, colors)
    }
}

/// The opacity a run's background is drawn with when its colour is listed as
/// transparent, or `None` when it is drawn opaque.
///
/// `rgba` is the run's converted background (its alpha is the faint factor, so
/// a faint cell is drawn at half the listed opacity). A run with SGR 7 stays
/// opaque: the program asked for the colours swapped, not for a see-through
/// cell. Out of line: it runs only when the gate is on.
#[inline(never)]
fn listed_run_alpha(
    listed: ListedBackgrounds<'_>,
    run: &super::super::shaping::ShapedRun,
    background: freminal_common::colors::TerminalColor,
    rgba: [f32; 4],
    colors: &ResolvedColors,
) -> Option<f32> {
    if run.colors.reverse_video == freminal_common::buffer_states::cursor::ReverseVideo::On {
        return None;
    }
    let alpha = listed.alpha_for(colors.rgb(background))?;
    Some(alpha * rgba[3])
}

/// [`build_background_instances`] with the listed transparent colours applied.
///
/// A cell whose background is listed is not drawn into the opaque instances:
/// it goes into a second range appended after them, with the listed opacity as
/// its alpha, and [`BackgroundBuild::listed_floats`] says how long that range
/// is. With [`ListedBackgrounds::Opaque`] the instance buffer is exactly what
/// [`build_background_instances`] has always produced and the range is empty.
#[must_use]
pub fn build_background_instances_listed(
    frame: &BackgroundFrame<'_>,
    listed: ListedBackgrounds<'_>,
    instances: &mut Vec<f32>,
    deco: &mut Vec<f32>,
) -> BackgroundBuild {
    match listed {
        ListedBackgrounds::Opaque => build_instances(frame, &NoListed, instances, deco),
        ListedBackgrounds::Translucent { .. } => {
            build_instances(frame, &Listed(listed), instances, deco)
        }
    }
}

// All parameters are required geometric and style inputs for GPU instance data generation.
// Inherently large: iterates all shaped lines, resolving background color for every cell.
#[allow(clippy::too_many_lines)]
fn build_instances<P: ListedPolicy>(
    frame: &BackgroundFrame<'_>,
    policy: &P,
    instances: &mut Vec<f32>,
    deco: &mut Vec<f32>,
) -> BackgroundBuild {
    let shaped_lines = frame.shaped_lines;
    let cell_width = frame.cell_width;
    let cell_height = frame.cell_height;
    let selection = frame.selection;
    let selection_shape = frame.selection_shape;
    let match_highlights = frame.match_highlights;
    let command_block_hover_rows = frame.command_block_hover_rows;
    let term_width_cols = frame.term_width_cols;
    let colors = frame.colors;
    let screen_inversion = frame.screen_inversion;
    let base_color = pane_base_color(screen_inversion);
    // Reuse existing heap allocations — clear but keep capacity.
    instances.clear();
    deco.clear();
    // The most recent background colour converted for a drawn run: its
    // source colour, whether it was faint, and the converted RGBA.
    let mut last_bg: Option<(freminal_common::colors::TerminalColor, bool, [f32; 4])> = None;
    // The cells drawn with a listed opacity, appended after the opaque
    // instances below. A scratch Vec, allocated only when the gate is on and a
    // cell matches: writing both ranges into `instances` would take a second
    // pass over every run (or a position list, itself an allocation) on the
    // default path's hot loop.
    let mut listed_instances: Vec<f32> = Vec::new();

    for (row_idx, line) in shaped_lines.iter().enumerate() {
        let y_top = gl_f32(row_idx) * gl_f32_u32(cell_height);
        let lw = line.line_width;
        let scale = x_scale(lw);

        // --- Per-cell background instances ---
        for run in &line.runs {
            let is_faint = run.font_decorations.contains(FontDecorations::Faint);
            // Compute the DECSCNM/SGR-7-composed effective
            // background BEFORE the skip check below, so the skip decision
            // operates on the post-swap color.
            let bg_color_raw = effective_bg(&run.colors, screen_inversion);

            // Skip a background equal to what lies beneath: the
            // pane's base fill, or the panel clear when no fill is drawn,
            // already shows it, at the pane's opacity. That is the default
            // background in normal video and the default foreground under
            // DECSCNM; the other one (SGR 7 under DECSCNM) differs from the
            // base and is drawn, opaque.
            if is_pane_base_color(bg_color_raw, base_color) {
                continue;
            }

            // Convert once per colour change, not once per run: runs that
            // differ only in attributes the background ignores (and the
            // coloured cells of a mostly-default screen) share one colour, and
            // the conversion is a call into the palette resolver that is not
            // worth repeating. The skipped default-background runs above do
            // not disturb the memo, so it carries across them.
            let rgba = match last_bg {
                Some((color, faint, rgba)) if color == bg_color_raw && faint == is_faint => rgba,
                _ => {
                    let rgba = internal_color_to_gl_core(bg_color_raw, is_faint, colors);
                    last_bg = Some((bg_color_raw, is_faint, rgba));
                    rgba
                }
            };

            // Emit one instance per cell in this run.
            // For double-width/height rows, each logical column is 2 physical
            // cells wide, so emit 2 adjacent instances per column.
            let col_count = run_col_count(run);
            if P::ACTIVE {
                // A listed colour goes to the scratch range, every other run
                // to the opaque one. Neither uses `emit_bg_cells`: it keeps a
                // single caller, the default path, so it stays inlined there.
                let alpha = policy.alpha(run, bg_color_raw, rgba, colors);
                let [r, g, b, a] = rgba;
                let (dest, color) = alpha.map_or((&mut *instances, [r, g, b, a]), |alpha| {
                    (&mut listed_instances, [r, g, b, alpha])
                });
                emit_listed_bg_cells(dest, (run.col_start, col_count), row_idx, scale, color);
            } else {
                emit_bg_cells(instances, run.col_start, col_count, row_idx, scale, rgba);
            }
        }

        // --- Underline, strikethrough, overline and ideogram line quads ---
        let mut any_framing = false;
        for run in &line.runs {
            if run.font_decorations.has_line_decorations() {
                super::decorations::push_run_decorations(deco, frame, run, y_top, lw);
                any_framing |= run.font_decorations.has_framing();
            }
        }
        if any_framing {
            super::decorations::push_row_framing(deco, frame, line, y_top, lw);
        }
    }

    // The listed cells follow the opaque ones, contiguously.
    let listed_floats = if P::ACTIVE {
        instances.extend_from_slice(&listed_instances);
        listed_instances.len()
    } else {
        0
    };

    // --- Search match highlight quads (rendered first so selection overpaints) ---
    // Render non-current matches first, then current matches, so the focused
    // match is always visible if highlight regions overlap.
    for &is_current_pass in &[false, true] {
        for m in match_highlights
            .iter()
            .filter(|m| m.is_current == is_current_pass)
        {
            if m.row >= shaped_lines.len() || m.col_start > m.col_end {
                continue;
            }
            let cw = gl_f32_u32(cell_width);
            let ch = gl_f32_u32(cell_height);
            let line_width = shaped_lines[m.row].line_width;
            let last = last_column_shown(term_width_cols, line_width);
            if m.col_start > last {
                continue;
            }
            let row_scale = x_scale(line_width);
            let x0 = gl_f32(m.col_start) * cw * row_scale;
            let x1 = gl_f32(m.col_end.min(last) + 1) * cw * row_scale;
            let y0 = gl_f32(m.row) * ch;
            let y1 = y0 + ch;
            let color = if m.is_current {
                search_current_bg_f()
            } else {
                search_match_bg_f()
            };
            push_quad(deco, x0, y0, x1, y1, color);
        }
    }

    // --- Command-block hover tint (full-width rows, drawn between search and selection) ---
    //
    // Rendered after search highlights so it overpaints them, but
    // before selection so an active selection inside the hovered block
    // remains crisply visible.  Uses the resolved selection color at
    // 25% alpha so the indicator is recognisable as "the same family"
    // as selection without looking like a real selection.
    //
    // Span is `term_width_cols * cell_width`, matching the snapshot's
    // configured terminal width.  Deriving the span from the last
    // shaped run on each row would visually truncate the tint at the
    // last non-blank glyph -- typically a much narrower band than the
    // full row, because trailing blank cells contribute no glyphs.
    if let Some((hover_start, hover_end)) = command_block_hover_rows
        && hover_start <= hover_end
        && term_width_cols > 0
    {
        let cw = gl_f32_u32(cell_width);
        let ch = gl_f32_u32(cell_height);
        let last_row = shaped_lines.len().saturating_sub(1);
        let clamped_end = hover_end.min(last_row);
        let color = command_block_hover_bg_f(colors);
        for row in hover_start..=clamped_end {
            if row >= shaped_lines.len() {
                break;
            }
            let row_scale = x_scale(shaped_lines[row].line_width);
            let x0 = 0.0;
            let x1 = gl_f32(term_width_cols) * cw * row_scale;
            let y0 = gl_f32(row) * ch;
            let y1 = y0 + ch;
            push_quad(deco, x0, y0, x1, y1, color);
        }
    }

    // --- Selection highlight quads (rendered after search so selection is topmost) ---
    if let Some((sel_start_col, sel_start_row, sel_end_col, sel_end_row)) = selection {
        // For block selections the same column span applies to every row.
        let block_col_begin = sel_start_col.min(sel_end_col);
        let block_col_end = sel_start_col.max(sel_end_col);

        for (row, line) in shaped_lines
            .iter()
            .enumerate()
            .take(sel_end_row + 1)
            .skip(sel_start_row)
        {
            let (col_begin, col_end) = if selection_shape == SelectionShape::Block {
                // Block selection: same column range on every row.
                (block_col_begin, block_col_end)
            } else {
                // Linear selection: first row starts at anchor col, last row
                // ends at end col, middle rows span the full line width.
                let begin = if row == sel_start_row {
                    sel_start_col
                } else {
                    0
                };
                let end = if row == sel_end_row {
                    sel_end_col
                } else {
                    line.runs
                        .last()
                        .map_or(0, |r| r.col_start + run_col_count(r))
                        .saturating_sub(1)
                };
                (begin, end)
            };

            let col_end = col_end.min(last_column_shown(term_width_cols, line.line_width));
            if col_end < col_begin {
                continue;
            }

            push_selection_span(deco, frame, (line, row), (col_begin, col_end));
        }
    }

    // --- Selected text sizing blocks, whole ---
    // Empty (so nothing is drawn) unless the selection touches a block.
    if !frame.selected_blocks.is_empty() {
        push_selected_block_quads(deco, frame);
    }

    // --- Cursor quads (always last in deco so cursor-only patches work) ---
    let start = deco.len();
    push_cursor_quads(frame.cursor, cell_width, cell_height, deco);
    BackgroundBuild {
        cursor: CursorVertRange {
            start,
            len: deco.len().saturating_sub(start),
        },
        listed_floats,
    }
}

/// The last column a row of a `term_width_cols` wide pane shows. A history row
/// a column switch left wider holds matches and selection anchors past it.
///
/// A width of zero is an unset one, which limits nothing.
const fn last_column_shown(term_width_cols: usize, line_width: LineWidth) -> usize {
    let columns = if line_width.is_double_width() {
        term_width_cols / 2
    } else {
        term_width_cols
    };
    if term_width_cols == 0 {
        usize::MAX
    } else if columns == 0 {
        0
    } else {
        columns - 1
    }
}

// ---------------------------------------------------------------------------
//  Build cursor-only verts
// ---------------------------------------------------------------------------

/// Build just the cursor quads for the background VBO.
///
/// Emits exactly the floats [`build_background_instances`] would append for
/// the same `cursor` params: `CURSOR_QUAD_FLOATS` floats for a visible solid
/// cursor, `4 * CURSOR_QUAD_FLOATS` for a hollow one (one filled quad when the
/// cell is too small for an interior), or an empty `Vec` when nothing should
/// be painted (hidden, or blink-off).
///
/// This is the "cheap path" used for cursor-only frame updates: instead of
/// rebuilding the entire background VBO, the caller patches only the cursor
/// quad region in-place via `upload_verts_sub`.
#[must_use]
pub fn build_cursor_verts_only(
    cell_width: u32,
    cell_height: u32,
    cursor: &CursorDrawParams,
) -> Vec<f32> {
    let mut verts = Vec::new();
    push_cursor_quads(cursor, cell_width, cell_height, &mut verts);
    verts
}

/// Highlight the text sizing blocks the selection covers any cell of, on every
/// row and column they span, not only where the selection's own geometry
/// reaches.
///
/// Out of line: a frame whose selection touches no block never calls it, and
/// the loop over the rows must not grow around it.
#[inline(never)]
fn push_selected_block_quads(deco: &mut Vec<f32>, frame: &BackgroundFrame<'_>) {
    for slice in frame.selected_blocks {
        let Some(line) = frame.shaped_lines.get(slice.row) else {
            continue;
        };
        push_selection_span(
            deco,
            frame,
            (line, slice.row),
            (slice.col_begin, slice.col_end),
        );
    }
}

/// Append the selection highlight of columns `col_begin..=col_end` of `line`
/// on screen row `row`.
///
/// With an explicit selection background (the default) this is one quad over
/// the whole span, exactly as ever. With a cell-relative one (kitty's
/// "dynamic" selection colour) each run of cells takes its own effective
/// foreground or background, SGR 7 and DECSCNM composed, so the highlight is
/// reverse video; columns no run covers are default cells and take the default
/// cell's colours. The cell-relative walk runs only for a selected row of a
/// pane that asked for it, never for an ordinary frame.
fn push_selection_span(
    deco: &mut Vec<f32>,
    frame: &BackgroundFrame<'_>,
    (line, row): (&ShapedLine, usize),
    (col_begin, col_end): (usize, usize),
) {
    let colors = frame.colors;
    let cw = gl_f32_u32(frame.cell_width) * x_scale(line.line_width);
    let ch = gl_f32_u32(frame.cell_height);
    let y0 = gl_f32(row) * ch;
    let mut span = |from: usize, to: usize, color: [f32; 4]| {
        push_quad(
            deco,
            gl_f32(from) * cw,
            y0,
            gl_f32(to + 1) * cw,
            y0 + ch,
            color,
        );
    };

    if let freminal_common::colors::CellRelativeColor::Fixed(rgb) = colors.selection_background {
        span(col_begin, col_end, crate::gui::colors::rgb_to_f32(rgb));
        return;
    }

    let inversion = frame.screen_inversion;
    let cell_rgb = |cell: &freminal_common::buffer_states::cursor::StateColors| {
        selection_bg_cell_f(
            colors,
            colors.rgb(effective_fg(cell, inversion)),
            colors.rgb(effective_bg(cell, inversion)),
        )
    };
    let default_cell = freminal_common::buffer_states::cursor::StateColors::default();
    let mut next = col_begin;
    for run in &line.runs {
        let run_end = run.col_start + run_col_count(run);
        if run_end <= next {
            continue;
        }
        if run.col_start > col_end {
            break;
        }
        let from = run.col_start.max(next);
        let to = (run_end - 1).min(col_end);
        if from > next {
            span(next, from - 1, cell_rgb(&default_cell));
        }
        span(from, to, cell_rgb(&run.colors));
        next = to + 1;
    }
    if next <= col_end {
        span(next, col_end, cell_rgb(&default_cell));
    }
}

// ---------------------------------------------------------------------------
//  Build foreground instances
// ---------------------------------------------------------------------------

/// Build the foreground instance buffer from shaped lines.
///
/// For each shaped glyph: looks up the atlas entry (rasterising on miss) and
/// emits a single instance at the cell-grid position adjusted by the bearing offsets.
///
/// `opts.selection` is `Some((start_col, start_row, end_col, end_row))` in normalised
/// reading order.  Glyphs that fall within the selection use `SELECTION_FG_F`
/// instead of their normal foreground color.
///
/// Writes glyph instances into the caller-supplied `instances` buffer, which
/// is cleared first so that the existing heap allocation is reused across
/// frames (clear+extend pattern).
///
/// Returns the rows that lost a glyph: a working set too large for the atlas
/// can leave the last build unable to place a glyph without moving the others
/// (the last build holds the layout in place and refuses what would move it).
/// The caller owes those rows another build; empty, and unallocated, for
/// nearly every frame.
// All parameters are required: shaped lines, atlas, font manager, cell metrics,
// render options, resolved colours, and the output buffer.
#[allow(clippy::too_many_arguments)]
pub fn build_foreground_instances(
    shaped_lines: &[Arc<ShapedLine>],
    atlas: &mut GlyphAtlas,
    font_manager: &FontManager,
    cell_height: u32,
    ascent: f32,
    opts: &FgRenderOptions<'_>,
    colors: &ResolvedColors,
    instances: &mut Vec<f32>,
) -> Vec<usize> {
    // Making room in the atlas for a glyph can move, overwrite or rescale
    // glyphs that instances already pushed in this build point at. Such a
    // build is repeated against the settled layout, out of line: most builds
    // leave the layout alone.
    let epoch = atlas.layout_epoch();
    let mut left_out = Vec::new();
    build_foreground_pass(
        shaped_lines,
        (&mut *atlas, font_manager),
        (cell_height, ascent),
        (opts, colors),
        (instances, &mut left_out),
    );
    if atlas.layout_epoch() != epoch {
        left_out = settle_foreground_instances(
            shaped_lines,
            (atlas, font_manager),
            (cell_height, ascent),
            (opts, colors),
            instances,
        );
    }
    left_out
}

/// Build the foreground instances again after the atlas layout moved during a
/// build; see [`build_foreground_instances`].
///
/// A working set larger than the atlas can keep moving the layout, so the
/// repeats are bounded. The last build holds every glyph it uses in place,
/// which leaves it with only instances that sample what they were built from:
/// a glyph it cannot place that way is left out of this frame, and the rows
/// that lost one are returned.
#[cold]
#[inline(never)]
fn settle_foreground_instances(
    shaped_lines: &[Arc<ShapedLine>],
    surroundings: (&mut GlyphAtlas, &FontManager),
    (cell_height, ascent): (u32, f32),
    (opts, colors): (&FgRenderOptions<'_>, &ResolvedColors),
    instances: &mut Vec<f32>,
) -> Vec<usize> {
    const REPEATS: usize = 2;
    let (atlas, font_manager) = surroundings;
    let mut left_out = Vec::new();
    for attempt in 1..=REPEATS {
        let epoch = atlas.layout_epoch();
        if attempt == REPEATS {
            atlas.pin_layout();
        }
        build_foreground_pass(
            shaped_lines,
            (&mut *atlas, font_manager),
            (cell_height, ascent),
            (opts, colors),
            (instances, &mut left_out),
        );
        if atlas.layout_epoch() == epoch {
            break;
        }
    }
    atlas.unpin_layout();
    left_out
}

/// One build of the foreground instances; see [`build_foreground_instances`].
fn build_foreground_pass(
    shaped_lines: &[Arc<ShapedLine>],
    surroundings: (&mut GlyphAtlas, &FontManager),
    (cell_height, ascent): (u32, f32),
    (opts, colors): (&FgRenderOptions<'_>, &ResolvedColors),
    (instances, left_out): (&mut Vec<f32>, &mut Vec<usize>),
) {
    let (atlas, font_manager) = surroundings;
    // Reuse existing heap allocation — clear but keep capacity.
    instances.clear();
    left_out.clear();
    atlas.begin_build_pass();

    let mut has_blocks = false;
    for (row_idx, line) in shaped_lines.iter().enumerate() {
        let cell_h_f = gl_f32_u32(cell_height);
        let row_params = RowGlyphParams::new(line.line_width, cell_h_f, row_idx, ascent);
        // The extras' text colours on this row; empty (and never consulted)
        // when no extra recolours text.
        let row_text = opts
            .extra_text
            .map_or(&[][..], |overrides| overrides.row_runs(row_idx));
        let refused_before = atlas.pin_refusals();

        for run in &line.runs {
            if run.block.is_some() {
                has_blocks = true;
                continue;
            }

            // Superscript and subscript runs draw half-size glyphs placed in a
            // half box of the cell, out of line.
            if run.font_decorations.has_vertical_scaling() {
                block_glyphs::emit_scaled_run(
                    instances,
                    run,
                    (&mut *atlas, font_manager, &row_params),
                    (row_idx, row_text),
                    (opts, colors),
                );
                continue;
            }

            // Effective foreground composes per-cell SGR-7
            // (already resolved in `colors.color()`) with whole-screen
            // DECSCNM by XOR via `effective_fg`.
            let normal_fg = cell_effective_fg(
                &run.colors,
                run.font_decorations,
                opts.screen_inversion,
                colors,
            );

            // Track the current column as we iterate glyphs within the run.
            let mut col = run.col_start;

            // Determine whether this run's glyphs should be visible: concealed
            // text never is, and blinking text only half the time.
            // `BlinkState::None` is always visible.
            let run_visible = run.concealment == Concealment::Visible
                && match run.blink {
                    BlinkState::None => true,
                    BlinkState::Slow => opts.text_blink_slow_visible,
                    BlinkState::Fast => opts.text_blink_fast_visible,
                };

            for glyph in &run.glyphs {
                // A block extra covers the cell opaquely (decorations draw
                // over the selection's background), so its text colour wins
                // over the selection's.
                let fg_color = match text_override_in(row_text, col, glyph.cell_width) {
                    Some(ExtraCursorTextColor::Color(rgba)) => rgba,
                    Some(ExtraCursorTextColor::CellBackground) => {
                        cell_effective_bg_undimmed(&run.colors, opts.screen_inversion, colors)
                    }
                    None if opts.selection.is_some()
                        && is_cell_highlighted(
                            row_idx,
                            col,
                            opts.selection,
                            opts.selection_shape,
                            opts.selected_blocks,
                        ) =>
                    {
                        selection_text_f(colors, normal_fg, || {
                            cell_effective_bg_undimmed(&run.colors, opts.screen_inversion, colors)
                        })
                    }
                    None => normal_fg,
                };

                if run_visible {
                    emit_glyph_instance(
                        instances,
                        glyph,
                        atlas,
                        font_manager,
                        fg_color,
                        &row_params,
                    );
                }

                col += glyph.cell_width;
            }
        }
        if atlas.pin_refusals() != refused_before {
            left_out.push(row_idx);
        }
    }

    // Text sizing blocks are drawn after the ordinary text, in a pass of their
    // own that most frames never enter.
    if has_blocks {
        block_glyphs::emit_block_pass(
            instances,
            (&mut *atlas, font_manager),
            shaped_lines,
            (cell_height, ascent),
            (opts, colors),
            left_out,
        );
    }
    atlas.end_build_pass();
}

// ---------------------------------------------------------------------------
//  Internal helpers
// ---------------------------------------------------------------------------

/// Per-row rendering parameters for glyph emission: scaling factors,
/// baseline position, and cell vertical extent.  Bundled to keep
/// [`emit_glyph_instance`] within the 7-argument lint limit.
struct RowGlyphParams {
    /// Horizontal scale factor (1.0 for normal, 2.0 for double-width/height).
    x_scale: f32,
    /// Vertical scale factor (1.0 for normal, 2.0 for DECDHL).
    y_scale: f32,
    /// Vertical offset applied to the baseline before scaling.  For DECDHL
    /// bottom halves this shifts the virtual origin up by one cell height so
    /// the cell-boundary clip keeps the lower half of the 2× glyph.
    y_origin_shift: f32,
    /// Baseline y-coordinate for this row (in pixels).
    baseline_y: f32,
    /// Cell vertical extent `[top, bottom]` for clipping oversized glyphs.
    cell_y_range: [f32; 2],
}

impl RowGlyphParams {
    /// Build row parameters from a `LineWidth`, cell height, and row index.
    fn new(lw: LineWidth, cell_h_f: f32, row_idx: usize, ascent: f32) -> Self {
        let row_f = gl_f32(row_idx);
        let baseline_y = row_f.mul_add(cell_h_f, ascent);
        let cell_top = row_f * cell_h_f;
        let cell_bottom = cell_top + cell_h_f;
        let (y_scale, y_origin_shift) = match lw {
            LineWidth::Normal | LineWidth::DoubleWidth => (1.0, 0.0),
            LineWidth::DoubleHeightTop => (2.0, 0.0),
            LineWidth::DoubleHeightBottom => (2.0, -cell_h_f),
        };
        let x_scale_val = x_scale(lw);

        Self {
            x_scale: x_scale_val,
            y_scale,
            y_origin_shift,
            baseline_y,
            cell_y_range: [cell_top, cell_bottom],
        }
    }
}

/// Fraction of the cell height left as vertical breathing room around a
/// fitted color emoji (split evenly top and bottom).  An emoji is scaled so
/// that its height occupies `1.0 - COLOR_GLYPH_CELL_MARGIN` of the cell,
/// giving the "sized to the line with a small gap" appearance rather than
/// filling the cell edge-to-edge.
const COLOR_GLYPH_CELL_MARGIN: f32 = 0.12;

/// A fitted axis-aligned quad for a color glyph: top-left corner and size in
/// pixels, in the same coordinate space as the row's cell box.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FittedColorRect {
    x0: f32,
    y0: f32,
    width: f32,
    height: f32,
}

/// Scale a color (emoji) glyph to fit the cell box, preserving aspect ratio.
///
/// Color emoji are rasterised at their native bitmap-strike size (swash's
/// `StrikeWith::BestFit` does not downscale to the requested ppem), so the
/// raw glyph dimensions routinely exceed the cell.  Rather than crop the
/// glyph to the cell (which cuts it off and minifies blurrily), we scale it
/// uniformly so its height fits the cell minus [`COLOR_GLYPH_CELL_MARGIN`],
/// then centre it within the glyph's advance box.
///
/// `advance_w` is the glyph's horizontal advance in pixels (the cell box
/// width for a single-width emoji, already scaled for DECDWL).  `cell_top`
/// and `cell_h` describe the cell's vertical extent.  The glyph is centred
/// vertically within the cell.
///
/// Glyphs already small enough are only down-shifted to centre; they are
/// never enlarged (`scale` is clamped to `<= 1.0`), preserving crisp small
/// emoji.
fn fit_color_glyph_rect(
    glyph_w: f32,
    glyph_h: f32,
    x_origin: f32,
    advance_w: f32,
    cell_top: f32,
    cell_h: f32,
) -> FittedColorRect {
    if glyph_w <= 0.0 || glyph_h <= 0.0 || cell_h <= 0.0 {
        return FittedColorRect {
            x0: x_origin,
            y0: cell_top,
            width: glyph_w.max(0.0),
            height: glyph_h.max(0.0),
        };
    }

    let target_h = cell_h * (1.0 - COLOR_GLYPH_CELL_MARGIN);

    // Uniform scale: fit within target height AND the advance width, never
    // enlarging beyond native size.
    let scale_h = target_h / glyph_h;
    let scale_w = if advance_w > 0.0 && glyph_w > advance_w {
        advance_w / glyph_w
    } else {
        1.0
    };
    let scale = scale_h.min(scale_w).min(1.0);

    let width = glyph_w * scale;
    let height = glyph_h * scale;

    // Centre horizontally within the advance box and vertically within the cell.
    let x0 = (advance_w - width).mul_add(0.5, x_origin);
    let y0 = (cell_h - height).mul_add(0.5, cell_top);

    FittedColorRect {
        x0,
        y0,
        width,
        height,
    }
}

/// Emit a procedural box-drawing / block-element glyph.
///
/// The bitmap is generated at the exact cell pixel size and the quad spans the
/// cell rectangle **exactly** — `[cell_left, cell_top]` to
/// `[cell_right, cell_bottom]`, with the row's DECDWL/DECDHL scale applied — so
/// consecutive cells tile with no seam. This deliberately bypasses the
/// baseline/bearing/clip path used for font glyphs.
fn emit_procedural_glyph(
    instances: &mut Vec<f32>,
    glyph: &ShapedGlyph,
    atlas: &mut GlyphAtlas,
    font_manager: &FontManager,
    fg_color: [f32; 4],
    row_params: &RowGlyphParams,
) {
    use conv2::{ApproxFrom, RoundToNearest};

    let cell_top = row_params.cell_y_range[0];
    let cell_bottom = row_params.cell_y_range[1];
    let cell_w = font_manager.cell_width();
    let cell_h = font_manager.cell_height();

    // The generated bitmap fills the whole cell, so `bearing_y` (distance from
    // the baseline up to the glyph top) equals the baseline-to-cell-top
    // distance. It is unused by the exact-cell placement below, but the atlas
    // entry records it for completeness.
    let bearing_y: i16 =
        <i16 as ApproxFrom<f32, RoundToNearest>>::approx_from(row_params.baseline_y - cell_top)
            .unwrap_or(0);

    let entry = match atlas.get_or_insert_procedural(glyph.source_char, cell_w, cell_h, bearing_y) {
        Some(e) => e.clone(),
        None => return,
    };
    if entry.width == 0 || entry.height == 0 {
        return;
    }
    let [u0, v0, u1, v1] = entry.uv_rect;

    // Exact cell rectangle, with DECDWL (x_scale) / DECDHL (y_scale,
    // y_origin_shift) applied so double-width/height rows still fill correctly.
    let x0 = glyph.x_px * row_params.x_scale;
    let width = gl_f32_u32(cell_w) * row_params.x_scale;
    let cell_pixel_h = cell_bottom - cell_top;
    let y0 = cell_top.mul_add(1.0, row_params.y_origin_shift);
    let height = cell_pixel_h * row_params.y_scale;

    instances.extend_from_slice(&[
        x0,
        y0,
        width,
        height,
        u0,
        v0,
        u1,
        v1,
        fg_color[0],
        fg_color[1],
        fg_color[2],
        fg_color[3],
        0.0,
    ]);
}

/// Inputs for [`emit_normalized_fallback_glyph`], bundled to stay within the
/// argument-count lint.
struct NormalizedFallbackGlyph {
    /// Cell-grid x origin of the glyph (pixels, pre-`x_scale`).
    x_px: f32,
    /// Upward shift the font gives the glyph (pixels, positive = up).
    y_offset: f32,
    /// Horizontal bearing of the rasterised glyph.
    bearing_x: i16,
    /// Vertical bearing (baseline to glyph top, positive = up) of the glyph.
    bearing_y: i16,
    /// Rasterised glyph width in pixels.
    glyph_w: u16,
    /// Rasterised glyph height in pixels.
    glyph_h: u16,
    /// The fallback face's own cell height at the current ppem.
    fb_cell_h: f32,
    /// The fallback face's own baseline (cell-top to baseline) at the ppem.
    fb_baseline: f32,
    /// The fallback face's own cell width at the current ppem.
    fb_cell_w: f32,
    /// The primary face's cell width in pixels (pre-`x_scale`).
    primary_cell_w: f32,
    /// Atlas UV rect `[u0, v0, u1, v1]`.
    uv: [f32; 4],
}

/// Normalise and emit a glyph if it was resolved from a **fallback** face;
/// returns `true` if it handled the glyph.
///
/// A glyph from a face other than the user-selected primary (bundled fallback
/// or a system face) was designed against *that* font's cell, not the
/// primary's. Placing it at the primary baseline with the primary metrics
/// mis-sizes and mis-centres it — most visibly, full-cell Nerd Font powerline
/// separators clip at the top. Returns `false` for primary-face glyphs (which
/// drive the grid directly and take the normal placement path).
fn try_emit_fallback_glyph(
    instances: &mut Vec<f32>,
    glyph: &ShapedGlyph,
    entry: &AtlasEntry,
    font_manager: &FontManager,
    fg_color: [f32; 4],
    row_params: &RowGlyphParams,
) -> bool {
    let Some((fb_cell_h, fb_baseline, fb_cell_w)) =
        font_manager.fallback_cell_metrics(glyph.face_id)
    else {
        return false;
    };
    if fb_cell_h <= 0.0 || fb_cell_w <= 0.0 {
        return false;
    }
    emit_normalized_fallback_glyph(
        instances,
        &NormalizedFallbackGlyph {
            x_px: glyph.x_px,
            y_offset: glyph.y_offset,
            bearing_x: entry.bearing_x,
            bearing_y: entry.bearing_y,
            glyph_w: entry.width,
            glyph_h: entry.height,
            fb_cell_h,
            fb_baseline,
            fb_cell_w,
            primary_cell_w: gl_f32_u32(font_manager.cell_width()),
            uv: entry.uv_rect,
        },
        fg_color,
        row_params,
    );
    true
}

/// Emit a glyph resolved from a **fallback** face, normalised into the primary
/// cell.
///
/// The glyph was designed against the fallback font's own cell
/// (`fb_cell_w` × `fb_cell_h`, baseline at `fb_baseline`). We map its natural
/// box within that cell into the primary cell using **independent** per-axis
/// ratios — `sx = primary_cell_w / fb_cell_w` horizontally and
/// `sy = primary_cell_h / fb_cell_h` vertically. Using the height ratio for
/// both axes (as an earlier version did) mis-sizes the width whenever the
/// fallback font's aspect ratio differs from the primary's, re-introducing the
/// hairline-gap / over-fill class of bug for full-cell fallback glyphs
/// (powerline separators). This makes full-cell glyphs fill the primary cell
/// exactly and keeps partial icons proportional to the cell — with the actual
/// pixel scaling done by the GPU (we only emit a resized quad). DECDWL/DECDHL
/// row scaling is applied on top.
fn emit_normalized_fallback_glyph(
    instances: &mut Vec<f32>,
    g: &NormalizedFallbackGlyph,
    fg_color: [f32; 4],
    row_params: &RowGlyphParams,
) {
    let cell_top = row_params.cell_y_range[0];
    let cell_bottom = row_params.cell_y_range[1];
    let primary_cell_h = cell_bottom - cell_top;
    if primary_cell_h <= 0.0 || g.fb_cell_w <= 0.0 || g.glyph_w == 0 || g.glyph_h == 0 {
        return;
    }

    // Independent per-axis ratios: map the fallback face's cell onto the
    // primary cell without distorting the width by the height ratio.
    let sy = primary_cell_h / g.fb_cell_h;
    let sx = g.primary_cell_w / g.fb_cell_w;

    // The glyph's natural box within the fallback face's own cell.
    let natural_top = g.fb_baseline - f32::from(g.bearing_y) - g.y_offset;
    let natural_left = f32::from(g.bearing_x);

    // Scale that box into the primary cell, then apply the row's vertical scale
    // and origin shift (DECDHL) and horizontal scale (DECDWL).
    let scaled_h = f32::from(g.glyph_h) * sy * row_params.y_scale;
    let scaled_w = f32::from(g.glyph_w) * sx * row_params.x_scale;

    let y0 = (natural_top * sy).mul_add(row_params.y_scale, cell_top + row_params.y_origin_shift);
    let x0 = natural_left.mul_add(sx, g.x_px) * row_params.x_scale;

    let [u0, v0, u1, v1] = g.uv;
    instances.extend_from_slice(&[
        x0,
        y0,
        scaled_w,
        scaled_h,
        u0,
        v0,
        u1,
        v1,
        fg_color[0],
        fg_color[1],
        fg_color[2],
        fg_color[3],
        0.0,
    ]);
}

/// Emit a single foreground glyph instance (13 floats).
///
/// Looks up (or rasterises) the atlas entry for the glyph, then pushes one
/// instance into `instances`.  Monochrome glyphs that extend beyond the
/// cell's vertical extent are clipped (Nerd Font powerline/icon glyphs are
/// intended to fill or overflow the cell), with UVs adjusted proportionally.
/// Color emoji are instead scaled to fit the cell (see
/// [`fit_color_glyph_rect`]) so they are not cropped or minified.
///
/// `row_params` carries per-row scaling and baseline data for DECDWL / DECDHL.
fn emit_glyph_instance(
    instances: &mut Vec<f32>,
    glyph: &ShapedGlyph,
    atlas: &mut GlyphAtlas,
    font_manager: &FontManager,
    fg_color: [f32; 4],
    row_params: &RowGlyphParams,
) {
    use conv2::{ApproxFrom, RoundToNearest};

    let cell_top = row_params.cell_y_range[0];
    let cell_bottom = row_params.cell_y_range[1];

    // Procedural box-drawing / block-element glyphs are drawn to
    // fill the cell rectangle EXACTLY, so they tile with their neighbours with
    // no seam. They bypass the font-glyph baseline/bearing/clip math entirely
    // (that math accumulates sub-pixel error that shows up as hairline gaps
    // between rows). Only single-cell-wide glyphs qualify.
    if crate::gui::box_drawing::is_procedural(glyph.source_char) && glyph.cell_width == 1 {
        emit_procedural_glyph(instances, glyph, atlas, font_manager, fg_color, row_params);
        return;
    }

    // Rasterize glyphs at the font's actual pixels-per-em — the SAME size the
    // cell metrics (ascent/descent/baseline/cell width) were computed at — not
    // the cell *height*. The cell height can be larger than the font ppem
    // (e.g. Nerd Fonts inflate it via the OS/2 win-metrics floor), and
    // rasterizing at that inflated size scales every glyph by the wrong factor,
    // making text visibly too large and top-heavy within the cell.
    let size_px: u16 =
        <u16 as ApproxFrom<f32, RoundToNearest>>::approx_from(font_manager.rasterization_ppem())
            .unwrap_or(u16::MAX);

    let key = GlyphKey {
        glyph_id: glyph.glyph_id,
        face_id: glyph.face_id,
        size_px,
    };

    let entry = match atlas.get_or_insert(key, font_manager) {
        Some(e) => e.clone(),
        None => return, // Rasterisation failed — skip glyph.
    };

    // Zero-size glyphs (space) have no geometry.
    if entry.width == 0 || entry.height == 0 {
        return;
    }

    let [u0, v0, u1, v1] = entry.uv_rect;

    // Color emoji take a separate geometry path: rather than crop an
    // oversized bitmap to the cell, scale it to fit (see
    // `fit_color_glyph_rect`).  UVs are passed through unmodified because the
    // whole glyph is shown.
    if glyph.is_color {
        // Advance box width: the glyph's cell span times the cell width, with
        // the row's horizontal scale applied (DECDWL).
        let advance_w = gl_f32_u32(font_manager.cell_width())
            * gl_f32(glyph.cell_width.max(1))
            * row_params.x_scale;
        let x_origin = glyph.x_px * row_params.x_scale;
        let cell_h = cell_bottom - cell_top;
        let fitted = fit_color_glyph_rect(
            f32::from(entry.width) * row_params.x_scale,
            f32::from(entry.height) * row_params.y_scale,
            x_origin,
            advance_w,
            cell_top + row_params.y_origin_shift,
            cell_h,
        );
        if fitted.width <= 0.0 || fitted.height <= 0.0 {
            return;
        }
        instances.extend_from_slice(&[
            fitted.x0,
            fitted.y0,
            fitted.width,
            fitted.height,
            u0,
            v0,
            u1,
            v1,
            fg_color[0],
            fg_color[1],
            fg_color[2],
            fg_color[3],
            1.0,
        ]);
        return;
    }

    // Fallback-face glyphs are normalised into the primary cell —
    // see `try_emit_fallback_glyph`.
    if try_emit_fallback_glyph(instances, glyph, &entry, font_manager, fg_color, row_params) {
        return;
    }

    // Pixel position: cell-grid x + bearing, baseline_y - bearing_y.
    // Apply horizontal and vertical scaling for DECDWL / DECDHL rows.
    let x0 = (glyph.x_px + f32::from(entry.bearing_x)) * row_params.x_scale;
    let x1 = f32::from(entry.width).mul_add(row_params.x_scale, x0);

    // Vertical position: scale the glyph's offset from the cell top, then
    // apply `y_origin_shift` (negative for DECDHL bottom half to show the
    // lower half of the 2× glyph).
    let relative_y = row_params.baseline_y - cell_top - f32::from(entry.bearing_y) - glyph.y_offset;
    let raw_y0 = row_params
        .y_scale
        .mul_add(relative_y, cell_top + row_params.y_origin_shift);
    let raw_y1 = f32::from(entry.height).mul_add(row_params.y_scale, raw_y0);

    // --- Cell-boundary clipping ---
    //
    // Oversized glyphs (e.g. powerline symbols in Nerd Fonts) may extend
    // above or below the cell.  Clamp the quad to the cell's vertical
    // extent and adjust the UV coordinates proportionally so only the
    // visible portion of the atlas texture is sampled.
    let glyph_h = raw_y1 - raw_y0;
    let (y0, v0_adj) = if raw_y0 < cell_top {
        // Glyph extends above the cell — clip the top.
        let frac = (cell_top - raw_y0) / glyph_h;
        (cell_top, frac.mul_add(v1 - v0, v0))
    } else {
        (raw_y0, v0)
    };
    let (y1, v1_adj) = if raw_y1 > cell_bottom {
        // Glyph extends below the cell — clip the bottom.
        let frac = (raw_y1 - cell_bottom) / glyph_h;
        (cell_bottom, frac.mul_add(-(v1 - v0), v1))
    } else {
        (raw_y1, v1)
    };

    // After clipping the quad may have been fully culled.
    if y0 >= y1 {
        return;
    }

    // One instance: glyph_x, glyph_y, glyph_w, glyph_h, u0, v0, u1, v1, r, g, b, a, is_color.
    // Color emoji took the early-return path above; this is always a
    // monochrome glyph, so `is_color` is 0.0.
    instances.extend_from_slice(&[
        x0,
        y0,
        x1 - x0,
        y1 - y0,
        u0,
        v0_adj,
        u1,
        v1_adj,
        fg_color[0],
        fg_color[1],
        fg_color[2],
        fg_color[3],
        0.0,
    ]);
}

// ---------------------------------------------------------------------------
//  Quad geometry helper
// ---------------------------------------------------------------------------

/// The 6 vertices (2 triangles) of a solid-colour axis-aligned quad, as a
/// fixed-size array.
///
/// Vertex layout: `x, y, r, g, b, a`. This is the single definition of the
/// layout: [`push_quad`] appends exactly this array, and callers that must
/// not allocate (the per-draw OSC 11 base fill) use it directly.
pub(super) const fn quad_vertices(
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    color: [f32; 4],
) -> [f32; QUAD_FLOATS] {
    let [r, g, b, a] = color;
    [
        x0, y0, r, g, b, a, x1, y0, r, g, b, a, x0, y1, r, g, b, a, x1, y0, r, g, b, a, x1, y1, r,
        g, b, a, x0, y1, r, g, b, a,
    ]
}

/// Number of floats in one solid-colour quad (see [`quad_vertices`]).
pub(super) const QUAD_FLOATS: usize = VERTS_PER_QUAD * DECO_VERTEX_FLOATS;

/// The rectangle and colour a quad built by [`quad_vertices`] encodes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct QuadBounds {
    pub(super) x0: f32,
    pub(super) y0: f32,
    pub(super) x1: f32,
    pub(super) y1: f32,
    pub(super) color: [f32; 4],
}

/// Decode a quad built by [`quad_vertices`] back into its rectangle and
/// colour, reading the same layout `quad_vertices` writes: vertex 0 is
/// `(x0, y0)`, vertex 1 is `(x1, y0)` and vertex 2 is `(x0, y1)`.
pub(super) const fn quad_bounds(quad: &[f32; QUAD_FLOATS]) -> QuadBounds {
    const V1: usize = DECO_VERTEX_FLOATS;
    const V2: usize = 2 * DECO_VERTEX_FLOATS;
    QuadBounds {
        x0: quad[0],
        y0: quad[1],
        x1: quad[V1],
        y1: quad[V2 + 1],
        color: [quad[2], quad[3], quad[4], quad[5]],
    }
}

/// Push a solid-color axis-aligned quad (2 triangles = 6 vertices) into `verts`.
///
/// Vertex layout: `x, y, r, g, b, a` (see [`quad_vertices`]).
pub(super) fn push_quad(verts: &mut Vec<f32>, x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4]) {
    verts.extend_from_slice(&quad_vertices(x0, y0, x1, y1, color));
}

// ---------------------------------------------------------------------------
//  Small helpers
// ---------------------------------------------------------------------------

/// Return the total column count covered by a `ShapedRun`.
/// Emit background cell instances for a run, applying horizontal scaling.
///
/// For normal rows (`scale == 1.0`), emits one instance per logical column.
/// For double-width rows (`scale == 2.0`), each logical column maps to 2
/// physical cell slots so the background spans the correct width.
fn emit_bg_cells(
    instances: &mut Vec<f32>,
    col_start: usize,
    col_count: usize,
    row_idx: usize,
    scale: f32,
    color: [f32; 4],
) {
    let row_f = gl_f32(row_idx);
    let [r, g, b, a] = color;

    if scale > 1.5 {
        // Double-width: each logical column produces 2 physical instances.
        for c in 0..col_count {
            let base = (col_start + c) * 2;
            for phys in 0..2_usize {
                instances.push(gl_f32(base + phys));
                instances.push(row_f);
                instances.push(r);
                instances.push(g);
                instances.push(b);
                instances.push(a);
            }
        }
    } else {
        for c in 0..col_count {
            instances.push(gl_f32(col_start + c));
            instances.push(row_f);
            instances.push(r);
            instances.push(g);
            instances.push(b);
            instances.push(a);
        }
    }
}

/// [`emit_bg_cells`] for a frame with listed colours.
///
/// A separate function so the opaque emitter keeps a single call site and is
/// inlined into the default path's instance loop.
fn emit_listed_bg_cells(
    instances: &mut Vec<f32>,
    cells: (usize, usize),
    row_idx: usize,
    scale: f32,
    color: [f32; 4],
) {
    let row_f = gl_f32(row_idx);
    let [r, g, b, a] = color;
    for_each_bg_cell(cells.0, cells.1, scale, |col| {
        instances.push(gl_f32(col));
        instances.push(row_f);
        instances.push(r);
        instances.push(g);
        instances.push(b);
        instances.push(a);
    });
}

/// Call `f` with the physical column of every instance a run's background
/// needs: one per logical column, or two per column on a double-width row.
fn for_each_bg_cell(col_start: usize, col_count: usize, scale: f32, mut f: impl FnMut(usize)) {
    if scale > 1.5 {
        // Double-width: each logical column produces 2 physical instances.
        for c in 0..col_count {
            let base = (col_start + c) * 2;
            for phys in 0..2_usize {
                f(base + phys);
            }
        }
    } else {
        for c in 0..col_count {
            f(col_start + c);
        }
    }
}

pub(super) fn run_col_count(run: &super::super::shaping::ShapedRun) -> usize {
    if run.block.is_some() {
        return block_run_col_count(run);
    }
    run.glyphs.iter().map(|g| g.cell_width).sum()
}

/// The columns a text sizing block's run owns. A block's text can be several
/// runs (one per font face); the run that ends the text owns the block's
/// cells. Out of line: ordinary text, which is nearly every run, takes the
/// glyph sum above without this body in its way.
#[cold]
#[inline(never)]
fn block_run_col_count(run: &super::super::shaping::ShapedRun) -> usize {
    run.block.map_or(0, |block| {
        if block.placement.trailing_columns == 0 {
            usize::from(block.placement.columns)
        } else {
            0
        }
    })
}

/// Check whether a cell at `(row, col)` falls within the normalised selection
/// `(start_col, start_row, end_col, end_row)`.
///
/// With [`SelectionShape::Block`] the selection is rectangular: every row in
/// the range is considered selected between `start_col` and `end_col`
/// (inclusive). With [`SelectionShape::Linear`] the standard linear (stream)
/// selection logic applies.
pub(super) fn is_cell_selected(
    row: usize,
    col: usize,
    selection: Option<(usize, usize, usize, usize)>,
    shape: SelectionShape,
) -> bool {
    selected_columns(row, selection, shape).is_some_and(|columns| columns.contains(&col))
}

/// The columns of `row` the normalised `selection` covers, or `None` when the
/// selection does not reach the row. The range is empty when a single-row
/// selection's end is left of its start.
///
/// The single definition of which cells a selection's own geometry covers;
/// [`is_cell_selected`] and the text sizing block expansion
/// ([`selected_block_rows`]) both read it.
pub(super) fn selected_columns(
    row: usize,
    selection: Option<(usize, usize, usize, usize)>,
    shape: SelectionShape,
) -> Option<std::ops::RangeInclusive<usize>> {
    let (sel_start_col, sel_start_row, sel_end_col, sel_end_row) = selection?;

    if row < sel_start_row || row > sel_end_row {
        return None;
    }

    if shape == SelectionShape::Block {
        // Block selection: same column range on every row.
        return Some(sel_start_col.min(sel_end_col)..=sel_start_col.max(sel_end_col));
    }

    if sel_start_row == sel_end_row {
        // Single-row selection.
        return Some(sel_start_col..=sel_end_col);
    }

    if row == sel_start_row {
        Some(sel_start_col..=usize::MAX)
    } else if row == sel_end_row {
        Some(0..=sel_end_col)
    } else {
        // Middle rows are fully selected.
        Some(0..=usize::MAX)
    }
}

/// Whether the cell at `(row, col)` is painted as selected: inside the
/// selection's own geometry, or on a text sizing block the selection covers
/// any cell of (`blocks`, see [`selected_block_rows`]).
///
/// With no selection nothing is selected, and `blocks` is never looked at.
/// Out of line: callers that can see there is no selection skip the call, so
/// the frame without a selection does not carry this body in its glyph loop.
#[inline(never)]
pub(super) fn is_cell_highlighted(
    row: usize,
    col: usize,
    selection: Option<(usize, usize, usize, usize)>,
    shape: SelectionShape,
    blocks: &[SelectedBlockRow],
) -> bool {
    is_cell_selected(row, col, selection, shape)
        || (selection.is_some() && blocks_cover(blocks, row, col))
}

/// Extract a rectangular region from the full atlas pixel buffer into a
/// contiguous `Vec<u8>` suitable for `gl.tex_sub_image_2d()`.
pub(super) fn extract_atlas_rect(
    pixels: &[u8],
    atlas_size: u32,
    rect: &super::super::atlas::DirtyRect,
) -> Vec<u8> {
    // `u32 -> usize` is lossless on all 64-bit targets; `value_from` degrades
    // gracefully on hypothetical 32-bit hosts by returning an empty region
    // rather than panicking.
    let usize_from_u32 = |v: u32| usize::value_from(v).unwrap_or(0);
    let stride = usize_from_u32(atlas_size).saturating_mul(4);
    let row_bytes = usize_from_u32(rect.width).saturating_mul(4);
    let height_usize = usize_from_u32(rect.height);
    let mut out = Vec::with_capacity(height_usize.saturating_mul(row_bytes));

    for row in 0..rect.height {
        let y = usize_from_u32(rect.y.saturating_add(row));
        let x = usize_from_u32(rect.x);
        let offset = y * stride + x * 4;
        let end = offset + row_bytes;
        if end <= pixels.len() {
            out.extend_from_slice(&pixels[offset..end]);
        }
    }

    out
}

// ---------------------------------------------------------------------------
//  Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::shaping::GlyphCharacters;
    use freminal_common::buffer_states::cluster_table::ClusterTableView;
    use freminal_common::buffer_states::cursor::CursorPos;
    use freminal_common::buffer_states::fonts::FontDecorationFlags;
    use freminal_common::config::Config;
    use freminal_common::themes::{self, ThemePalette};

    use crate::gui::colors::{cursor_f, selection_bg_f, selection_fg_f};
    use crate::gui::font_manager::FontManager;
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::shaping::{ShapedGlyph, ShapedLine, ShapedRun, VisibleContent, VisibleRowKeys};
    use freminal_common::buffer_states::cursor::{ReverseVideo, StateColors};
    use freminal_common::buffer_states::fonts::FontWeight;
    use freminal_common::colors::{
        CellRelativeColor, ColorPalette, ColorSetting, DynamicColorOverrides, DynamicColorSlot,
        TerminalColor, TransparentBackgroundColor, TransparentColorIndex, TransparentOpacity,
        UnitOpacity,
    };

    /// Resolved colours for the Catppuccin Mocha theme with no OSC 4 /
    /// dynamic overrides -- the test default.
    fn mocha_colors() -> ResolvedColors {
        ResolvedColors::resolve(
            &themes::CATPPUCCIN_MOCHA,
            &ColorPalette::default(),
            &DynamicColorOverrides::default(),
        )
    }

    /// Default `StateColors` for test runs.
    fn default_colors() -> StateColors {
        StateColors::default()
    }

    /// Build a single `ShapedLine` with one run containing `n_glyphs` identical
    /// ASCII glyphs.  `cell_width_f32` is the cell width for x positions.
    fn make_line(
        n_glyphs: usize,
        cell_w: f32,
        colors: StateColors,
        decorations: FontDecorationFlags,
    ) -> Arc<ShapedLine> {
        use crate::gui::font_manager::FaceId;
        let glyphs: Vec<ShapedGlyph> = (0..n_glyphs)
            .map(|i| ShapedGlyph {
                glyph_id: 36, // 'A' glyph (approximate)
                #[allow(clippy::cast_precision_loss)]
                x_px: i as f32 * cell_w,
                y_offset: 0.0,
                face_id: FaceId::PrimaryRegular,
                is_color: false,
                cell_width: 1,
                source_char: '\0',
                characters: GlyphCharacters::One,
            })
            .collect();
        Arc::new(ShapedLine {
            runs: vec![ShapedRun {
                glyphs,
                col_start: 0,
                style: crate::gui::font_manager::GlyphStyle::new(false, false),
                font_weight: FontWeight::Normal,
                font_decorations: decorations,
                colors,
                url: None,
                blink: BlinkState::None,
                concealment: Concealment::Visible,
                block: None,
            }],
            line_width: LineWidth::Normal,
        })
    }

    // -----------------------------------------------------------------------
    //  TerminalRenderer construction
    // -----------------------------------------------------------------------

    #[test]
    fn renderer_constructs_uninitialized() {
        let r = super::super::gpu::TerminalRenderer::new();
        assert!(!r.initialized());
    }

    #[test]
    fn renderer_default_is_uninitialized() {
        let r = super::super::gpu::TerminalRenderer::default();
        assert!(!r.initialized());
    }

    // -----------------------------------------------------------------------
    //  Background instance + decoration tests
    // -----------------------------------------------------------------------

    /// A `Hidden` cursor at the origin (for tests that exercise unrelated
    /// `BackgroundFrame` behavior).
    fn hidden_cursor() -> CursorDrawParams {
        CursorDrawParams {
            appearance: CursorAppearance::Hidden,
            col: 0.0,
            row: 0.0,
            color: cursor_f(
                &themes::CATPPUCCIN_MOCHA,
                freminal_common::colors::ColorSetting::Default,
            ),
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::Off,
            block: None,
            extras: Vec::new(),
        }
    }

    /// Draw params for a cursor at integer cell `(col, row)`, `x_scale` 1.0,
    /// theme color.
    fn cursor_params(
        appearance: CursorAppearance,
        pos: CursorPos,
        blink_on: CursorBlinkPhase,
    ) -> CursorDrawParams {
        CursorDrawParams {
            appearance,
            col: gl_f32(pos.x),
            row: gl_f32(pos.y),
            color: cursor_f(
                &themes::CATPPUCCIN_MOCHA,
                freminal_common::colors::ColorSetting::Default,
            ),
            x_scale: 1.0,
            blink_on,
            block: None,
            extras: Vec::new(),
        }
    }

    /// Shorthand for calling `build_background_instances` with typical test
    /// defaults (no selection, `CATPPUCCIN_MOCHA`, no cursor color override).
    ///
    /// Accepts a `CursorPos` (integer cell coordinates) and converts to the
    /// pixel `(f32, f32)` the production function expects.
    fn bg_instances_test(
        lines: &[Arc<ShapedLine>],
        cell_width: u32,
        cell_height: u32,
        show_cursor: bool,
        cursor_blink_on: bool,
        cursor_pos: CursorPos,
        cursor_style: &CursorVisualStyle,
    ) -> (Vec<f32>, Vec<f32>) {
        let appearance = if show_cursor {
            CursorAppearance::Solid(cursor_style.clone())
        } else {
            CursorAppearance::Hidden
        };
        let cursor = cursor_params(
            appearance,
            cursor_pos,
            CursorBlinkPhase::from_blink_on(cursor_blink_on),
        );
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let _cursor_range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: lines,
                cell_width,
                cell_height,
                ascent: 14.0, // ascent (approximate for test font)
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &cursor,
                selection: None,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols: 0,
                colors: &mocha_colors(),
                screen_inversion: ScreenInversion::Normal,
            },
            &mut instances,
            &mut deco,
        );
        (instances, deco)
    }

    /// Sibling of [`bg_instances_test`] that additionally accepts a
    /// `screen_inversion`, so DECSCNM composition tests can
    /// exercise `build_background_instances` without duplicating every other
    /// `BackgroundFrame` field. All other fields are hardcoded to match
    /// `bg_instances_test`'s defaults exactly (8x16 cells, no cursor, no
    /// selection), so `screen_inversion: ScreenInversion::Normal` here must reproduce
    /// `bg_instances_test`'s output byte-for-byte.
    fn bg_instances_test_rev(
        lines: &[Arc<ShapedLine>],
        screen_inversion: ScreenInversion,
    ) -> (Vec<f32>, Vec<f32>) {
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let _cursor_range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: lines,
                cell_width: 8,
                cell_height: 16,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden_cursor(),
                selection: None,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols: 0,
                colors: &mocha_colors(),
                screen_inversion,
            },
            &mut instances,
            &mut deco,
        );
        (instances, deco)
    }

    /// The rightmost x of the quads a highlight or selection adds in a pane
    /// ten columns of 8 pixels wide.
    fn right_edge(
        selection: Option<(usize, usize, usize, usize)>,
        matches: &[MatchHighlight],
    ) -> f32 {
        let lines = vec![Arc::new(ShapedLine {
            runs: Vec::new(),
            line_width: LineWidth::Normal,
        })];
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let _ = build_background_instances(
            &BackgroundFrame {
                shaped_lines: &lines,
                cell_width: 8,
                cell_height: 16,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden_cursor(),
                selection,
                selection_shape: SelectionShape::Block,
                selected_blocks: &[],
                match_highlights: matches,
                command_block_hover_rows: None,
                term_width_cols: 10,
                colors: &mocha_colors(),
                screen_inversion: ScreenInversion::Normal,
            },
            &mut instances,
            &mut deco,
        );
        deco.as_chunks::<6>()
            .0
            .iter()
            .map(|vertex| vertex[0])
            .fold(0.0, f32::max)
    }

    #[test]
    fn highlights_and_selection_stop_at_the_pane_edge() {
        let found = |col_start, col_end| MatchHighlight {
            row: 0,
            col_start,
            col_end,
            is_current: true,
        };
        assert!((right_edge(None, &[found(8, 30)]) - 80.0).abs() < f32::EPSILON);
        assert!(right_edge(None, &[found(20, 30)]).abs() < f32::EPSILON);
        assert!((right_edge(Some((4, 0, 30, 0)), &[]) - 80.0).abs() < f32::EPSILON);
        assert!(right_edge(Some((20, 0, 30, 0)), &[]).abs() < f32::EPSILON);
    }

    // -----------------------------------------------------------------------
    //  Transparent background colours: the listed range
    // -----------------------------------------------------------------------

    /// A listed colour no other test cell uses.
    const LISTED_RGB: (u8, u8, u8) = (10, 20, 30);
    /// A colour that is never listed.
    const UNLISTED_RGB: (u8, u8, u8) = (200, 100, 50);

    /// A transparent-colour list with one slot per `(colour, opacity)`.
    fn listed_colors(
        entries: &[((u8, u8, u8), TransparentOpacity)],
    ) -> TransparentBackgroundColors {
        entries.iter().enumerate().fold(
            TransparentBackgroundColors::empty(),
            |list, (n, (rgb, opacity))| {
                let slot = TransparentColorIndex::new(u8::try_from(n + 1).unwrap()).unwrap();
                list.with(
                    slot,
                    Some(TransparentBackgroundColor {
                        rgb: *rgb,
                        opacity: *opacity,
                    }),
                )
            },
        )
    }

    /// A fixed opacity.
    fn fixed(value: f32) -> TransparentOpacity {
        TransparentOpacity::Fixed(UnitOpacity::new(value).unwrap())
    }

    /// One row whose single cell has background `rgb`.
    fn row_with_background(rgb: (u8, u8, u8), decorations: FontDecorationFlags) -> Arc<ShapedLine> {
        let colors =
            default_colors().with_background_color(TerminalColor::Custom(rgb.0, rgb.1, rgb.2));
        make_line(1, 8.0, colors, decorations)
    }

    /// Build `lines` with `listed` and return the instances and the build.
    fn listed_build(
        lines: &[Arc<ShapedLine>],
        listed: ListedBackgrounds<'_>,
        screen_inversion: ScreenInversion,
    ) -> (Vec<f32>, BackgroundBuild) {
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let build = build_background_instances_listed(
            &BackgroundFrame {
                shaped_lines: lines,
                cell_width: 8,
                cell_height: 16,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden_cursor(),
                selection: None,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols: 0,
                colors: &mocha_colors(),
                screen_inversion,
            },
            listed,
            &mut instances,
            &mut deco,
        );
        (instances, build)
    }

    /// The `[r, g, b]` an opaque instance of `rgb` carries.
    fn rgb_floats(rgb: (u8, u8, u8)) -> [f32; 3] {
        let [r, g, b, _] = internal_color_to_gl(
            TerminalColor::Custom(rgb.0, rgb.1, rgb.2),
            false,
            &mocha_colors(),
        );
        [r, g, b]
    }

    #[test]
    fn listed_gate_is_on_only_for_a_translucent_window_with_a_non_empty_list() {
        let list = listed_colors(&[(LISTED_RGB, fixed(0.25))]);
        let empty = TransparentBackgroundColors::empty();

        assert!(matches!(
            ListedBackgrounds::gate(&list, 0.5),
            ListedBackgrounds::Translucent { .. }
        ));
        assert!(matches!(
            ListedBackgrounds::gate(&list, 1.0),
            ListedBackgrounds::Opaque
        ));
        assert!(matches!(
            ListedBackgrounds::gate(&empty, 0.5),
            ListedBackgrounds::Opaque
        ));
        assert!(matches!(
            ListedBackgrounds::gate(&list, f32::NAN),
            ListedBackgrounds::Opaque
        ));
    }

    /// With the gate off, the listed builder produces exactly what the opaque
    /// builder does: the gate resolves to [`ListedBackgrounds::Opaque`] and
    /// nothing is split off into a listed range. The baseline here is
    /// `build_background_instances`, which is itself the listed builder with
    /// the gate off, so this shows the gate's decision, not that the default
    /// build is unchanged; that is guarded by the default-path tests
    /// (`bg_explicit_backgrounds_are_final_opaque_alpha`,
    /// `bg_a_faint_explicit_background_keeps_its_faint_alpha`,
    /// `bg_decscnm_explicit_backgrounds_are_opaque`) and the pixel tests.
    #[test]
    fn listed_gate_off_gives_the_opaque_build() {
        let lines = [
            row_with_background(LISTED_RGB, FontDecorationFlags::empty()),
            row_with_background(UNLISTED_RGB, FontDecorationFlags::empty()),
        ];
        let (baseline, _) = bg_instances_test_rev(&lines, ScreenInversion::Normal);
        let list = listed_colors(&[(LISTED_RGB, fixed(0.25))]);
        let empty = TransparentBackgroundColors::empty();

        // A non-empty list at full window opacity, and an empty list in a
        // translucent window: both draw exactly what no list would.
        for (what, listed) in [
            ("a list at opacity 1", ListedBackgrounds::gate(&list, 1.0)),
            ("an empty list", ListedBackgrounds::gate(&empty, 0.5)),
        ] {
            let (instances, build) = listed_build(&lines, listed, ScreenInversion::Normal);
            let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&instances), bits(&baseline), "{what}");
            assert_eq!(build.listed_floats, 0, "{what}");
        }
    }

    #[test]
    fn a_listed_colour_goes_to_the_second_range_with_its_alpha() {
        // The listed row comes first on screen, so its instance moving behind
        // the opaque one proves the ranges are separated, not just tagged.
        let lines = [
            row_with_background(LISTED_RGB, FontDecorationFlags::empty()),
            row_with_background(UNLISTED_RGB, FontDecorationFlags::empty()),
        ];
        let list = listed_colors(&[(LISTED_RGB, fixed(0.25))]);

        let (instances, build) = listed_build(
            &lines,
            ListedBackgrounds::gate(&list, 0.5),
            ScreenInversion::Normal,
        );

        assert_eq!(instances.len(), 2 * BG_INSTANCE_FLOATS);
        assert_eq!(build.listed_floats, BG_INSTANCE_FLOATS);
        let [r, g, b] = rgb_floats(UNLISTED_RGB);
        assert_eq!(&instances[..BG_INSTANCE_FLOATS], &[0.0, 1.0, r, g, b, 1.0]);
        // The instance carries the straight colour; the shader premultiplies it.
        let [r, g, b] = rgb_floats(LISTED_RGB);
        assert_eq!(&instances[BG_INSTANCE_FLOATS..], &[0.0, 0.0, r, g, b, 0.25]);
    }

    #[test]
    fn a_listed_colour_following_the_window_uses_the_window_opacity() {
        let lines = [row_with_background(
            LISTED_RGB,
            FontDecorationFlags::empty(),
        )];
        let list = listed_colors(&[(LISTED_RGB, TransparentOpacity::Window)]);

        let (instances, build) = listed_build(
            &lines,
            ListedBackgrounds::gate(&list, 0.4),
            ScreenInversion::Normal,
        );

        assert_eq!(build.listed_floats, BG_INSTANCE_FLOATS);
        assert_eq!(instances[5], 0.4);
    }

    #[test]
    fn a_colour_listed_twice_multiplies_its_opacities() {
        let lines = [row_with_background(
            LISTED_RGB,
            FontDecorationFlags::empty(),
        )];
        let list = listed_colors(&[
            (LISTED_RGB, fixed(0.5)),
            (LISTED_RGB, TransparentOpacity::Window),
        ]);

        let (instances, _) = listed_build(
            &lines,
            ListedBackgrounds::gate(&list, 0.4),
            ScreenInversion::Normal,
        );

        assert_eq!(instances[5], 0.5_f32 * 0.4_f32);
    }

    #[test]
    fn an_sgr_7_cell_stays_opaque_even_when_its_colour_is_listed() {
        // SGR 7 swaps the stored colours: the effective background is the
        // stored foreground, which is the listed colour here.
        let colors = default_colors()
            .with_color(TerminalColor::Custom(
                LISTED_RGB.0,
                LISTED_RGB.1,
                LISTED_RGB.2,
            ))
            .with_reverse_video(ReverseVideo::On);
        let lines = [make_line(1, 8.0, colors, FontDecorationFlags::empty())];
        let list = listed_colors(&[(LISTED_RGB, fixed(0.25))]);

        let (instances, build) = listed_build(
            &lines,
            ListedBackgrounds::gate(&list, 0.5),
            ScreenInversion::Normal,
        );

        assert_eq!(build.listed_floats, 0);
        assert_eq!(instances.len(), BG_INSTANCE_FLOATS);
        assert_eq!(instances[5], 1.0);
    }

    #[test]
    fn a_faint_listed_cell_is_drawn_at_half_the_listed_opacity() {
        let mut faint = FontDecorationFlags::empty();
        faint.insert(FontDecorations::Faint);
        let lines = [row_with_background(LISTED_RGB, faint)];
        let list = listed_colors(&[(LISTED_RGB, fixed(0.5))]);

        let (instances, build) = listed_build(
            &lines,
            ListedBackgrounds::gate(&list, 0.5),
            ScreenInversion::Normal,
        );

        assert_eq!(build.listed_floats, BG_INSTANCE_FLOATS);
        assert_eq!(instances[5], 0.25);
    }

    #[test]
    fn an_unlisted_colour_is_unaffected_by_a_non_empty_list() {
        let lines = [row_with_background(
            UNLISTED_RGB,
            FontDecorationFlags::empty(),
        )];
        let (baseline, _) = bg_instances_test_rev(&lines, ScreenInversion::Normal);
        let list = listed_colors(&[(LISTED_RGB, fixed(0.25))]);

        let (instances, build) = listed_build(
            &lines,
            ListedBackgrounds::gate(&list, 0.5),
            ScreenInversion::Normal,
        );

        assert_eq!(instances, baseline);
        assert_eq!(build.listed_floats, 0);
    }

    #[test]
    fn the_range_split_counts_a_mix_of_listed_and_opaque_cells() {
        let lines = [
            row_with_background(LISTED_RGB, FontDecorationFlags::empty()),
            row_with_background(UNLISTED_RGB, FontDecorationFlags::empty()),
            row_with_background(LISTED_RGB, FontDecorationFlags::empty()),
        ];
        let list = listed_colors(&[(LISTED_RGB, fixed(0.25))]);

        let (instances, build) = listed_build(
            &lines,
            ListedBackgrounds::gate(&list, 0.5),
            ScreenInversion::Normal,
        );

        assert_eq!(instances.len(), 3 * BG_INSTANCE_FLOATS);
        assert_eq!(build.listed_floats, 2 * BG_INSTANCE_FLOATS);
        let opaque_floats = instances.len() - build.listed_floats;
        assert!(
            instances[..opaque_floats]
                .chunks(BG_INSTANCE_FLOATS)
                .all(|cell| cell[5].to_bits() == 1.0_f32.to_bits())
        );
        assert!(
            instances[opaque_floats..]
                .chunks(BG_INSTANCE_FLOATS)
                .all(|cell| cell[5].to_bits() == 0.25_f32.to_bits())
        );
    }

    // -----------------------------------------------------------------------
    //  DECSCNM (screen_inversion) / SGR-7 composition tests
    //
    //  Truth table exercised below (fg = cell foreground, bg = cell
    //  background):
    //    screen_inversion=Normal,   SGR-7 Off -> bg instance color = bg (control)
    //    screen_inversion=Reversed, SGR-7 Off -> bg instance color = fg (swapped)
    //    screen_inversion=Reversed, SGR-7 On  -> bg instance color = bg (XOR cancels)
    //    screen_inversion=Normal,   SGR-7 On  -> bg instance color = fg (SGR-7 alone,
    //                                       covered by pre-existing StateColors
    //                                       tests, not repeated here)
    // -----------------------------------------------------------------------

    #[test]
    fn bg_screen_inversion_off_uses_cell_background() {
        // Control case: screen_inversion=Normal,   SGR-7 Off. The emitted bg
        // instance color must be the cell's own background (today's
        // behavior, unchanged).
        let colors = default_colors()
            .with_color(TerminalColor::Red)
            .with_background_color(TerminalColor::Blue);
        let line = make_line(1, 8.0, colors, FontDecorationFlags::empty());
        let (bg, _deco) = bg_instances_test_rev(&[line], ScreenInversion::Normal);
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS, "expected one cell instance");
        let expected = internal_color_to_gl(TerminalColor::Blue, false, &mocha_colors());
        assert_eq!(
            &bg[2..6],
            expected.as_slice(),
            "bg color should be cell background"
        );
    }

    #[test]
    fn bg_screen_inversion_on_uses_cell_foreground() {
        // Defect fix: screen_inversion=Reversed,SGR-7 Off. DECSCNM alone swaps
        // fg/bg, so the emitted bg instance color must be the cell's
        // FOREGROUND color.
        let colors = default_colors()
            .with_color(TerminalColor::Red)
            .with_background_color(TerminalColor::Blue);
        let line = make_line(1, 8.0, colors, FontDecorationFlags::empty());
        let (bg, _deco) = bg_instances_test_rev(&[line], ScreenInversion::Reversed);
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS, "expected one cell instance");
        let expected = internal_color_to_gl(TerminalColor::Red, false, &mocha_colors());
        assert_eq!(
            &bg[2..6],
            expected.as_slice(),
            "screen_inversion alone should swap in the cell foreground"
        );
    }

    #[test]
    fn bg_screen_inversion_on_with_sgr7_on_cancels() {
        // XOR case: screen_inversion=Reversed AND SGR-7 On. The two swaps cancel,
        // so the emitted bg instance color must be the cell's original
        // background again.
        let colors = default_colors()
            .with_color(TerminalColor::Red)
            .with_background_color(TerminalColor::Blue)
            .with_reverse_video(ReverseVideo::On);
        let line = make_line(1, 8.0, colors, FontDecorationFlags::empty());
        let (bg, _deco) = bg_instances_test_rev(&[line], ScreenInversion::Reversed);
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS, "expected one cell instance");
        let expected = internal_color_to_gl(TerminalColor::Blue, false, &mocha_colors());
        assert_eq!(
            &bg[2..6],
            expected.as_slice(),
            "SGR-7 On + screen_inversion=Reversed should cancel back to the original background"
        );
    }

    #[test]
    fn bg_screen_inversion_normal_matches_baseline() {
        // Proves adding `screen_inversion` with value `Normal` changed nothing:
        // the earlier helper (`bg_instances_test`, hardcoded
        // `screen_inversion: ScreenInversion::Normal`) and the new helper called with
        // `screen_inversion: ScreenInversion::Normal` must produce byte-identical output.
        let colors = default_colors()
            .with_color(TerminalColor::Red)
            .with_background_color(TerminalColor::Blue);
        let line_a = make_line(4, 8.0, colors, FontDecorationFlags::empty());
        let line_b = make_line(4, 8.0, colors, FontDecorationFlags::empty());

        let (bg_baseline, deco_baseline) = bg_instances_test(
            &[line_a],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        let (bg_rev_false, deco_rev_false) =
            bg_instances_test_rev(&[line_b], ScreenInversion::Normal);

        assert_eq!(bg_baseline, bg_rev_false, "bg instances must be identical");
        assert_eq!(
            deco_baseline, deco_rev_false,
            "deco verts must be identical"
        );
    }

    #[test]
    fn effective_fg_bg_xor_truth_table() {
        // `build_foreground_instances` requires a real GlyphAtlas/FontManager
        // (GPU-backed) to exercise end-to-end, which is impractical in a
        // hermetic unit test. Instead, this test calls the private
        // `effective_fg`/`effective_bg` helpers directly (reachable via
        // `use super::*` in this module) to prove the full DECSCNM x SGR-7
        // XOR composition truth table that both the background- and
        // foreground-instance builders rely on.
        let colors_off = default_colors()
            .with_color(TerminalColor::Red)
            .with_background_color(TerminalColor::Blue);
        let colors_on = colors_off.with_reverse_video(ReverseVideo::On);

        // SGR-7 Off:
        assert_eq!(
            effective_fg(&colors_off, ScreenInversion::Normal),
            TerminalColor::Red
        );
        assert_eq!(
            effective_bg(&colors_off, ScreenInversion::Normal),
            TerminalColor::Blue
        );
        assert_eq!(
            effective_fg(&colors_off, ScreenInversion::Reversed),
            TerminalColor::Blue
        );
        assert_eq!(
            effective_bg(&colors_off, ScreenInversion::Reversed),
            TerminalColor::Red
        );

        // SGR-7 On:
        assert_eq!(
            effective_fg(&colors_on, ScreenInversion::Normal),
            TerminalColor::Blue
        );
        assert_eq!(
            effective_bg(&colors_on, ScreenInversion::Normal),
            TerminalColor::Red
        );
        assert_eq!(
            effective_fg(&colors_on, ScreenInversion::Reversed),
            TerminalColor::Red
        );
        assert_eq!(
            effective_bg(&colors_on, ScreenInversion::Reversed),
            TerminalColor::Blue
        );
    }

    #[test]
    fn bg_instances_empty_on_default_background() {
        // A line whose cells all have `DefaultBackground` should produce no
        // instances and no decoration verts.
        let line = make_line(5, 8.0, default_colors(), FontDecorationFlags::empty());
        let (bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        assert_eq!(
            bg.len(),
            0,
            "default background should produce no instances"
        );
        assert_eq!(deco.len(), 0, "no decorations expected");
    }

    /// One run of a [`multi_run_line`]: its width in cells, background colour
    /// and decorations.
    struct TestRun {
        cells: usize,
        background: TerminalColor,
        decorations: FontDecorationFlags,
    }

    /// A `ShapedLine` of consecutive runs, each `cells` wide with one glyph per
    /// cell, in the order given.
    fn multi_run_line(runs: &[TestRun]) -> Arc<ShapedLine> {
        use crate::gui::font_manager::FaceId;
        let mut col_start = 0;
        let mut shaped = Vec::new();
        for run in runs {
            shaped.push(ShapedRun {
                glyphs: (0..run.cells)
                    .map(|i| ShapedGlyph {
                        glyph_id: 36,
                        x_px: gl_f32(col_start + i) * 8.0,
                        y_offset: 0.0,
                        face_id: FaceId::PrimaryRegular,
                        is_color: false,
                        cell_width: 1,
                        source_char: '\0',
                        characters: GlyphCharacters::One,
                    })
                    .collect(),
                col_start,
                style: crate::gui::font_manager::GlyphStyle::new(false, false),
                font_weight: FontWeight::Normal,
                font_decorations: run.decorations,
                colors: StateColors::default().with_background_color(run.background),
                url: None,
                blink: BlinkState::None,
                concealment: Concealment::Visible,
                block: None,
            });
            col_start += run.cells;
        }
        Arc::new(ShapedLine {
            runs: shaped,
            line_width: LineWidth::Normal,
        })
    }

    #[test]
    fn bg_instances_match_per_cell_conversion_across_runs_and_rows() {
        // The builder reuses the previous run's converted colour when the
        // colour and faintness are unchanged. Alternating colours, a repeated
        // colour with and without faint, a default-background run between two
        // runs of one colour, and a colour carried across a row boundary must
        // all produce exactly the instances of converting every cell on its own.
        let mut faint = FontDecorationFlags::empty();
        faint.insert(FontDecorations::Faint);
        let plain = FontDecorationFlags::empty();
        let run = |cells, background, decorations| TestRun {
            cells,
            background,
            decorations,
        };
        let rows = [
            vec![
                run(2, TerminalColor::Blue, plain),
                run(1, TerminalColor::DefaultBackground, plain),
                run(1, TerminalColor::Blue, plain),
                run(1, TerminalColor::Blue, faint),
                run(2, TerminalColor::Red, plain),
                run(1, TerminalColor::Red, plain),
                run(1, TerminalColor::Blue, faint),
            ],
            // Starts with the colour and faintness the previous row ended on.
            vec![
                run(2, TerminalColor::Blue, faint),
                run(1, TerminalColor::Blue, plain),
                run(1, TerminalColor::Blue, plain),
            ],
            // A row of one colour in several runs.
            vec![
                run(3, TerminalColor::Green, plain),
                run(2, TerminalColor::Green, plain),
            ],
        ];
        let lines: Vec<Arc<ShapedLine>> = rows.iter().map(|r| multi_run_line(r)).collect();

        let (bg, _deco) = bg_instances_test(
            &lines,
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );

        let resolved = mocha_colors();
        let mut expected = Vec::new();
        for (row_idx, row) in rows.iter().enumerate() {
            let mut col = 0;
            for r in row {
                for _ in 0..r.cells {
                    if r.background != TerminalColor::DefaultBackground {
                        let is_faint = r.decorations.contains(FontDecorations::Faint);
                        expected.push(gl_f32(col));
                        expected.push(gl_f32(row_idx));
                        expected.extend(internal_color_to_gl(r.background, is_faint, &resolved));
                    }
                    col += 1;
                }
            }
        }
        assert_eq!(
            bg.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            "memoised conversion must be bit-identical to per-cell conversion"
        );
    }

    #[test]
    fn bg_instances_match_per_cell_conversion_for_every_palette_index() {
        // Every indexed colour, each as a fresh run, as a repeat the memo
        // reuses, and as a faint run of the same index (same colour, different
        // faintness), must convert exactly as the out-of-line per-cell path.
        let mut faint = FontDecorationFlags::empty();
        faint.insert(FontDecorations::Faint);
        let plain = FontDecorationFlags::empty();
        let rows: Vec<Vec<TestRun>> = (0..=u8::MAX)
            .collect::<Vec<_>>()
            .chunks(16)
            .map(|indices| {
                indices
                    .iter()
                    .flat_map(|&index| {
                        [plain, plain, faint].map(|decorations| TestRun {
                            cells: 1,
                            background: TerminalColor::PaletteIndex(index),
                            decorations,
                        })
                    })
                    .collect()
            })
            .collect();
        let lines: Vec<Arc<ShapedLine>> = rows.iter().map(|r| multi_run_line(r)).collect();

        let (bg, _deco) = bg_instances_test(
            &lines,
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );

        let resolved = mocha_colors();
        let mut expected = Vec::new();
        for (row_idx, row) in rows.iter().enumerate() {
            for (col, r) in row.iter().enumerate() {
                let is_faint = r.decorations.contains(FontDecorations::Faint);
                expected.push(gl_f32(col));
                expected.push(gl_f32(row_idx));
                expected.extend(internal_color_to_gl(r.background, is_faint, &resolved));
            }
        }
        assert_eq!(
            bg.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            expected.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
            "indexed colours must convert bit-identically"
        );
    }

    #[test]
    fn bg_instances_per_cell_for_colored_run() {
        // A single run with 3 non-default-background cells should produce 3
        // instances (one per cell).
        let colors = StateColors::default().with_background_color(TerminalColor::Red);
        let line = make_line(3, 8.0, colors, FontDecorationFlags::empty());
        let (bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        assert_eq!(
            bg.len(),
            3 * BG_INSTANCE_FLOATS,
            "expected 3 cell instances"
        );
        assert_eq!(deco.len(), 0, "no decorations expected");
    }

    #[test]
    fn bg_instances_adjacent_same_color_per_cell() {
        // Two adjacent runs with the same background color produce one instance
        // per cell (instanced rendering does not merge — the GPU handles it).
        use crate::gui::font_manager::FaceId;
        let colors = StateColors::default().with_background_color(TerminalColor::Blue);

        let line = Arc::new(ShapedLine {
            runs: vec![
                ShapedRun {
                    glyphs: vec![ShapedGlyph {
                        glyph_id: 36,
                        x_px: 0.0,
                        y_offset: 0.0,
                        face_id: FaceId::PrimaryRegular,
                        is_color: false,
                        cell_width: 1,
                        source_char: '\0',
                        characters: GlyphCharacters::One,
                    }],
                    col_start: 0,
                    style: crate::gui::font_manager::GlyphStyle::new(false, false),
                    font_weight: FontWeight::Normal,
                    font_decorations: FontDecorationFlags::empty(),
                    colors,
                    url: None,
                    blink: BlinkState::None,
                    concealment: Concealment::Visible,
                    block: None,
                },
                ShapedRun {
                    glyphs: vec![ShapedGlyph {
                        glyph_id: 37,
                        x_px: 8.0,
                        y_offset: 0.0,
                        face_id: FaceId::PrimaryRegular,
                        is_color: false,
                        cell_width: 1,
                        source_char: '\0',
                        characters: GlyphCharacters::One,
                    }],
                    col_start: 1,
                    style: crate::gui::font_manager::GlyphStyle::new(false, false),
                    font_weight: FontWeight::Normal,
                    font_decorations: FontDecorationFlags::empty(),
                    colors,
                    url: None,
                    blink: BlinkState::None,
                    concealment: Concealment::Visible,
                    block: None,
                },
            ],
            line_width: LineWidth::Normal,
        });

        let (bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        // Two cells → two instances.
        assert_eq!(
            bg.len(),
            2 * BG_INSTANCE_FLOATS,
            "adjacent same-color runs should produce one instance per cell"
        );
        assert_eq!(deco.len(), 0, "no decorations expected");
    }

    #[test]
    fn bg_instances_different_colors_per_cell() {
        // Two runs with different non-default background colors produce one
        // instance per cell.
        use crate::gui::font_manager::FaceId;

        let colors_red = StateColors::default().with_background_color(TerminalColor::Red);
        let colors_blue = StateColors::default().with_background_color(TerminalColor::Blue);

        let line = Arc::new(ShapedLine {
            runs: vec![
                ShapedRun {
                    glyphs: vec![ShapedGlyph {
                        glyph_id: 36,
                        x_px: 0.0,
                        y_offset: 0.0,
                        face_id: FaceId::PrimaryRegular,
                        is_color: false,
                        cell_width: 1,
                        source_char: '\0',
                        characters: GlyphCharacters::One,
                    }],
                    col_start: 0,
                    style: crate::gui::font_manager::GlyphStyle::new(false, false),
                    font_weight: FontWeight::Normal,
                    font_decorations: FontDecorationFlags::empty(),
                    colors: colors_red,
                    url: None,
                    blink: BlinkState::None,
                    concealment: Concealment::Visible,
                    block: None,
                },
                ShapedRun {
                    glyphs: vec![ShapedGlyph {
                        glyph_id: 37,
                        x_px: 8.0,
                        y_offset: 0.0,
                        face_id: FaceId::PrimaryRegular,
                        is_color: false,
                        cell_width: 1,
                        source_char: '\0',
                        characters: GlyphCharacters::One,
                    }],
                    col_start: 1,
                    style: crate::gui::font_manager::GlyphStyle::new(false, false),
                    font_weight: FontWeight::Normal,
                    font_decorations: FontDecorationFlags::empty(),
                    colors: colors_blue,
                    url: None,
                    blink: BlinkState::None,
                    concealment: Concealment::Visible,
                    block: None,
                },
            ],
            line_width: LineWidth::Normal,
        });

        let (bg, _deco) = bg_instances_test(
            &[line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        assert_eq!(
            bg.len(),
            2 * BG_INSTANCE_FLOATS,
            "different-color runs should produce one instance per cell"
        );
    }

    #[test]
    fn bg_instances_cursor_block_adds_deco_quad() {
        // With `show_cursor = true` and a steady block cursor, one cursor quad
        // should appear in the decoration verts.
        let line = make_line(3, 8.0, default_colors(), FontDecorationFlags::empty());
        let (bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            true,
            true,
            CursorPos { x: 1, y: 0 },
            &CursorVisualStyle::BlockCursorSteady,
        );
        assert_eq!(bg.len(), 0, "default bg should produce no instances");
        assert_eq!(
            deco.len(),
            VERTS_PER_QUAD * DECO_VERTEX_FLOATS,
            "block cursor should add one deco quad"
        );
    }

    #[test]
    fn bg_instances_cursor_blink_off_no_quad() {
        let line = make_line(3, 8.0, default_colors(), FontDecorationFlags::empty());
        let (bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            true,
            false, // blink_on = false
            CursorPos { x: 0, y: 0 },
            &CursorVisualStyle::BlockCursorBlink,
        );
        assert_eq!(bg.len(), 0);
        assert_eq!(
            deco.len(),
            0,
            "blinking cursor with blink_on=false should produce no quad"
        );
    }

    #[test]
    fn bg_instances_cursor_steady_ignores_blink_flag() {
        let line = make_line(3, 8.0, default_colors(), FontDecorationFlags::empty());
        let (_bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            true,
            false, // blink_on = false — irrelevant for steady cursor
            CursorPos { x: 0, y: 0 },
            &CursorVisualStyle::BlockCursorSteady,
        );
        assert_eq!(
            deco.len(),
            VERTS_PER_QUAD * DECO_VERTEX_FLOATS,
            "steady cursor should render even when blink_on=false"
        );
    }

    #[test]
    fn bg_instances_underline_adds_deco_quad() {
        let mut underline_flags = FontDecorationFlags::empty();
        underline_flags.insert(FontDecorations::Underline);
        let line = make_line(3, 8.0, default_colors(), underline_flags);
        let (bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        assert_eq!(bg.len(), 0, "default bg — no instances");
        assert_eq!(
            deco.len(),
            VERTS_PER_QUAD * DECO_VERTEX_FLOATS,
            "underline run should produce one decoration quad"
        );
    }

    /// `line` with every run concealed.
    fn concealed(line: &ShapedLine) -> Arc<ShapedLine> {
        let mut line = line.clone();
        for run in &mut line.runs {
            run.concealment = Concealment::Concealed;
        }
        Arc::new(line)
    }

    fn underline_and_strike() -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Underline);
        flags.insert(FontDecorations::Strikethrough);
        flags
    }

    fn background_and_decorations(line: Arc<ShapedLine>) -> (Vec<f32>, Vec<f32>) {
        bg_instances_test(
            &[line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        )
    }

    #[test]
    fn a_concealed_run_keeps_its_background_and_draws_no_decoration() {
        let colors = StateColors::default().with_background_color(TerminalColor::Blue);
        let visible = make_line(3, 8.0, colors, underline_and_strike());
        let (visible_bg, visible_deco) = background_and_decorations(visible.clone());
        assert_eq!(visible_bg.len(), 3 * BG_INSTANCE_FLOATS);
        assert!(!visible_deco.is_empty(), "the visible run is decorated");

        let (bg, deco) = background_and_decorations(concealed(&visible));
        assert_eq!(bg, visible_bg, "the background is drawn unchanged");
        assert!(deco.is_empty(), "no underline or strikethrough: {deco:?}");
    }

    #[test]
    fn a_concealed_run_under_reverse_video_draws_the_swapped_background() {
        let colors = StateColors::default()
            .with_background_color(TerminalColor::Blue)
            .with_reverse_video(ReverseVideo::On);
        let visible = make_line(2, 8.0, colors, underline_and_strike());
        let (visible_bg, _) = background_and_decorations(visible.clone());
        assert_eq!(visible_bg.len(), 2 * BG_INSTANCE_FLOATS);

        let (bg, deco) = background_and_decorations(concealed(&visible));
        assert_eq!(bg, visible_bg, "the swapped colours' background is drawn");
        assert_eq!(deco.len(), 0);
    }

    #[test]
    fn a_decoration_next_to_a_concealed_run_is_kept() {
        let colors = StateColors::default();
        let hidden = make_line(2, 8.0, colors, underline_and_strike());
        let shown = make_line(2, 8.0, colors, underline_and_strike());
        let mut runs = vec![concealed(&hidden).runs[0].clone()];
        let mut second = shown.runs[0].clone();
        second.col_start = 2;
        runs.push(second.clone());
        let mixed = Arc::new(ShapedLine {
            runs,
            line_width: LineWidth::Normal,
        });
        let alone = Arc::new(ShapedLine {
            runs: vec![second],
            line_width: LineWidth::Normal,
        });

        let (_, deco) = background_and_decorations(mixed);
        let (_, alone_deco) = background_and_decorations(alone);
        assert_ne!(alone_deco.len(), 0);
        assert_eq!(
            deco, alone_deco,
            "only the unconcealed run's decoration is drawn"
        );
    }

    #[test]
    fn a_block_split_over_runs_draws_its_underline_and_strikethrough_once() {
        use crate::gui::font_manager::FaceId;
        use crate::gui::shaping::{BlockPlacement, ShapedBlock};
        use freminal_common::buffer_states::text_sizing::TextSizing;

        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Underline);
        flags.insert(FontDecorations::Strikethrough);
        let run = |trailing_columns: usize| {
            let block = ShapedBlock {
                placement: BlockPlacement {
                    sizing: TextSizing::default(),
                    columns: 2,
                    dy: 0,
                    offset_columns: 0,
                    trailing_columns,
                },
                size_px: 16,
                natural_columns: 2,
            };
            ShapedRun {
                glyphs: vec![ShapedGlyph {
                    glyph_id: 36,
                    x_px: 0.0,
                    y_offset: 0.0,
                    face_id: FaceId::PrimaryRegular,
                    is_color: false,
                    cell_width: 1,
                    source_char: '\0',
                    characters: GlyphCharacters::One,
                }],
                col_start: 0,
                style: crate::gui::font_manager::GlyphStyle::new(false, false),
                font_weight: FontWeight::Normal,
                font_decorations: flags,
                colors: default_colors(),
                url: None,
                blink: BlinkState::None,
                concealment: Concealment::Visible,
                block: Some(block),
            }
        };
        let line = Arc::new(ShapedLine {
            runs: vec![run(1), run(0)],
            line_width: LineWidth::Normal,
        });
        let (_bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        assert_eq!(
            deco.len(),
            2 * VERTS_PER_QUAD * DECO_VERTEX_FLOATS,
            "one underline and one strikethrough quad, none for the run that owns no columns"
        );
    }

    #[test]
    fn bg_instances_strikethrough_adds_deco_quad() {
        let mut strikethrough_flags = FontDecorationFlags::empty();
        strikethrough_flags.insert(FontDecorations::Strikethrough);
        let line = make_line(3, 8.0, default_colors(), strikethrough_flags);
        let (bg, deco) = bg_instances_test(
            &[line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        assert_eq!(bg.len(), 0, "default bg — no instances");
        assert_eq!(
            deco.len(),
            VERTS_PER_QUAD * DECO_VERTEX_FLOATS,
            "strikethrough run should produce one decoration quad"
        );
    }

    #[test]
    fn bg_instances_cursor_position_maps_to_pixel_coords() {
        // Block cursor at (col=2, row=1) with cell_width=10, cell_height=20.
        // Expected x0 = 2*10 = 20, y0 = 1*20 = 20.
        let lines = [
            make_line(5, 10.0, default_colors(), FontDecorationFlags::empty()),
            make_line(5, 10.0, default_colors(), FontDecorationFlags::empty()),
        ];
        let (_bg, deco) = bg_instances_test(
            &lines,
            10,
            20,
            true,
            true,
            CursorPos { x: 2, y: 1 },
            &CursorVisualStyle::BlockCursorSteady,
        );
        // The cursor quad is the last 36 floats (6 verts x 6 floats) in deco.
        assert!(deco.len() >= VERTS_PER_QUAD * DECO_VERTEX_FLOATS);
        let cursor_start = deco.len() - VERTS_PER_QUAD * DECO_VERTEX_FLOATS;
        let x0 = deco[cursor_start];
        let y0 = deco[cursor_start + 1];
        assert!(
            (x0 - 20.0).abs() < f32::EPSILON,
            "cursor x should be col*cell_w = 20, got {x0}"
        );
        assert!(
            (y0 - 20.0).abs() < f32::EPSILON,
            "cursor y should be row*cell_h = 20, got {y0}"
        );
    }

    // -----------------------------------------------------------------------
    //  Foreground instance tests
    // -----------------------------------------------------------------------

    // -----------------------------------------------------------------------
    //  Color-glyph fit-to-cell sizing
    // -----------------------------------------------------------------------

    #[test]
    fn fit_color_glyph_oversized_scales_to_cell_height_with_margin() {
        // A 64x64 native emoji bitmap in a 20px-tall, 2-cell-wide box.
        let cell_h = 20.0;
        let advance_w = 20.0; // 2 cells of 10px each
        let r = fit_color_glyph_rect(64.0, 64.0, 0.0, advance_w, 0.0, cell_h);
        // Height fits within cell minus margin.
        let max_h = cell_h * (1.0 - COLOR_GLYPH_CELL_MARGIN);
        assert!(
            r.height <= max_h + 0.01,
            "height {} should be <= {max_h}",
            r.height
        );
        // Aspect ratio preserved (square in, square out).
        assert!(
            (r.width - r.height).abs() < 0.01,
            "aspect ratio not preserved"
        );
        // Centered vertically within the cell.
        assert!((cell_h - r.height).mul_add(-0.5, r.y0).abs() < 0.01);
        // Stays within the cell bounds vertically.
        assert!(r.y0 >= 0.0);
        assert!(r.y0 + r.height <= cell_h + 0.01);
    }

    #[test]
    fn fit_color_glyph_centered_within_advance_box() {
        // Emoji narrower than its 2-cell advance box must be centered, never
        // shifted left into the previous cell.
        let r = fit_color_glyph_rect(64.0, 64.0, 100.0, 40.0, 0.0, 20.0);
        // Left edge must be at or past the box origin (never to the left).
        assert!(r.x0 >= 100.0, "glyph shifted left of its cell: x0={}", r.x0);
        // Right edge must stay within the advance box.
        assert!(
            r.x0 + r.width <= 100.0 + 40.0 + 0.01,
            "glyph overflows its advance box: x1={}",
            r.x0 + r.width
        );
        // Symmetric centering.
        let left_gap = r.x0 - 100.0;
        let right_gap = (100.0 + 40.0) - (r.x0 + r.width);
        assert!((left_gap - right_gap).abs() < 0.01, "not centered");
    }

    #[test]
    fn fit_color_glyph_small_not_enlarged() {
        // A glyph already smaller than the cell must not be scaled up.
        let r = fit_color_glyph_rect(8.0, 8.0, 0.0, 20.0, 0.0, 20.0);
        assert!((r.width - 8.0).abs() < 0.01, "small glyph was enlarged");
        assert!((r.height - 8.0).abs() < 0.01, "small glyph was enlarged");
    }

    #[test]
    fn fit_color_glyph_degenerate_inputs() {
        let r = fit_color_glyph_rect(0.0, 0.0, 5.0, 10.0, 2.0, 0.0);
        assert!(r.width.abs() < f32::EPSILON);
        assert!(r.height.abs() < f32::EPSILON);
    }

    #[test]
    fn fit_color_glyph_wide_emoji_uses_full_two_cell_box() {
        // The fitted glyph for a width-2 emoji must span (centered) the full
        // 2-cell box, not a single cell — this is the regression guard for the
        // "emoji squeezed into one cell, blank cell inserted" bug.
        let cell_px = 10.0;
        let two_cells = cell_px * 2.0;
        let r = fit_color_glyph_rect(64.0, 64.0, 50.0, two_cells, 0.0, 20.0);
        // The glyph must be wider than a single cell (it fit to 20px height,
        // square, so ~17.6px wide > 10px cell).
        assert!(
            r.width > cell_px,
            "width-2 emoji collapsed into a single cell: width={}",
            r.width
        );
    }

    #[test]
    fn normalized_fallback_full_cell_glyph_fills_primary_cell() {
        // Reproduces the fallback-glyph case: a full-cell powerline glyph from the
        // bundled CaskaydiaCove fallback (its cell 19px, baseline 15, glyph
        // bearing_y 15 h 19 => fills its own cell) placed into a Courier Prime
        // primary cell (18px). It must fill the primary cell exactly, not clip.
        let primary_cell_h = 18.0_f32;
        // Row 0: cell_top = 0, cell_bottom = primary_cell_h.
        let params = RowGlyphParams::new(LineWidth::Normal, primary_cell_h, 0, 15.0);
        let mut out = Vec::new();
        emit_normalized_fallback_glyph(
            &mut out,
            &NormalizedFallbackGlyph {
                x_px: 0.0,
                y_offset: 0.0,
                bearing_x: 0,
                bearing_y: 15,
                glyph_w: 10,
                glyph_h: 19,
                fb_cell_h: 19.0,
                fb_baseline: 15.0,
                fb_cell_w: 10.0,
                primary_cell_w: 9.0,
                uv: [0.0, 0.0, 1.0, 1.0],
            },
            [1.0, 1.0, 1.0, 1.0],
            &params,
        );
        assert_eq!(out.len(), 13, "one instance of 13 floats");
        let y0 = out[1];
        let width = out[2];
        let height = out[3];
        // natural_top = baseline - bearing_y = 0 -> y0 = cell_top = 0.
        assert!(y0.abs() < 0.01, "expected y0 ~0 (cell top), got {y0}");
        // scaled_h = 19 * (18/19) = 18 -> fills the primary cell, no clip.
        assert!(
            (height - primary_cell_h).abs() < 0.01,
            "expected height ~{primary_cell_h} (fills cell), got {height}"
        );
        // scaled_w = 10 * (primary_cell_w 9 / fb_cell_w 10) = 9 -> fills the
        // primary cell width exactly (independent of the height ratio).
        assert!(
            (width - 9.0).abs() < 0.01,
            "expected width ~9 (fills primary cell width), got {width}"
        );
    }

    #[test]
    fn normalized_fallback_uses_independent_width_scale() {
        // Aspect-ratio guard: a full-cell fallback glyph must be
        // scaled to the primary cell's WIDTH via the width ratio, not the height
        // ratio. Here the primary cell is much taller-and-narrower than the
        // fallback cell, so a height-ratio width would wildly over-fill.
        let primary_cell_h = 30.0_f32;
        let params = RowGlyphParams::new(LineWidth::Normal, primary_cell_h, 0, 24.0);
        let mut out = Vec::new();
        emit_normalized_fallback_glyph(
            &mut out,
            &NormalizedFallbackGlyph {
                x_px: 0.0,
                y_offset: 0.0,
                bearing_x: 0,
                bearing_y: 15,
                glyph_w: 10, // fills the fallback cell width
                glyph_h: 19,
                fb_cell_h: 19.0,
                fb_baseline: 15.0,
                fb_cell_w: 10.0,
                primary_cell_w: 8.0, // narrow primary cell
                uv: [0.0, 0.0, 1.0, 1.0],
            },
            [1.0, 1.0, 1.0, 1.0],
            &params,
        );
        let width = out[2];
        // Correct (width ratio): 10 * (8/10) = 8.0 — fills the narrow cell.
        // Bug (height ratio): 10 * (30/19) ≈ 15.8 — nearly double, overflows.
        assert!(
            (width - 8.0).abs() < 0.01,
            "expected width ~8 via width ratio, got {width} (height-ratio bug would give ~15.8)"
        );
    }

    #[test]
    fn normalized_fallback_icon_stays_proportional() {
        // A partial-height icon (h 13 in a 19px fallback cell) must NOT be
        // ballooned to fill the primary cell — it stays proportionally sized.
        let primary_cell_h = 18.0_f32;
        let params = RowGlyphParams::new(LineWidth::Normal, primary_cell_h, 0, 15.0);
        let mut out = Vec::new();
        emit_normalized_fallback_glyph(
            &mut out,
            &NormalizedFallbackGlyph {
                x_px: 0.0,
                y_offset: 0.0,
                bearing_x: 0,
                bearing_y: 12,
                glyph_w: 13,
                glyph_h: 13,
                fb_cell_h: 19.0,
                fb_baseline: 15.0,
                fb_cell_w: 19.0,
                primary_cell_w: 18.0,
                uv: [0.0, 0.0, 1.0, 1.0],
            },
            [1.0, 1.0, 1.0, 1.0],
            &params,
        );
        let height = out[3];
        // scaled_h = 13 * (18/19) ~= 12.3 — much less than the full cell.
        assert!(
            height < primary_cell_h * 0.8,
            "icon should stay proportional, got height {height} (cell {primary_cell_h})"
        );
    }

    #[test]
    fn fg_instances_empty_on_empty_lines() {
        let mut instances = Vec::new();
        build_foreground_instances(
            &[],
            &mut GlyphAtlas::default(),
            &FontManager::new_for_tests(&Config::default(), 1.0).unwrap(),
            16,
            13.0,
            &FgRenderOptions::all_visible(None),
            &mocha_colors(),
            &mut instances,
        );
        assert_eq!(instances.len(), 0);
    }

    #[test]
    fn fg_instances_produces_data_for_ascii_glyphs() {
        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let mut atlas = GlyphAtlas::new(256, 1024);
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
        let cell_h = fm.cell_height();
        let ascent = fm.ascent();

        // Shape a short ASCII line.
        let mut cache = crate::gui::shaping::ShapingCache::new();
        let chars: Vec<freminal_common::buffer_states::tchar::TChar> = b"ABC"
            .iter()
            .map(|&b| freminal_common::buffer_states::tchar::TChar::Ascii(b))
            .collect();
        let tags = vec![freminal_common::buffer_states::format_tag::FormatTag::default()];
        let lines = cache.shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &crate::gui::test_support::natural_widths(&chars),
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );

        let mut instances = Vec::new();
        build_foreground_instances(
            &lines,
            &mut atlas,
            &fm,
            cell_h,
            ascent,
            &FgRenderOptions::all_visible(None),
            &mocha_colors(),
            &mut instances,
        );

        // Three ASCII glyphs each produce one instance = FG_INSTANCE_FLOATS floats.
        // Some glyphs may be spaces (zero-size) — so at minimum some instances must exist.
        assert!(
            instances.len() >= FG_INSTANCE_FLOATS,
            "at least one foreground instance expected, got {} floats",
            instances.len()
        );
        assert_eq!(
            instances.len() % FG_INSTANCE_FLOATS,
            0,
            "foreground instance count must be a multiple of one instance ({FG_INSTANCE_FLOATS} floats)",
        );
    }

    /// Atlas clears, shelf evictions and growth move glyphs that instances
    /// built earlier in the same pass already point at; the pass is built
    /// again so none is left sampling old pixels.
    #[test]
    fn an_atlas_reset_in_the_middle_of_a_build_leaves_no_instance_pointing_at_old_glyphs() {
        use crate::gui::atlas::GlyphKey;
        use crate::gui::font_manager::GlyphStyle;
        use freminal_common::buffer_states::{format_tag::FormatTag, tchar::TChar};

        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let (cell_h, ascent) = (fm.cell_height(), fm.ascent());
        let chars: Vec<TChar> = b"aWg".iter().map(|&b| TChar::Ascii(b)).collect();
        let tag = FormatTag {
            start: 0,
            end: chars.len(),
            ..FormatTag::default()
        };
        let lines = crate::gui::shaping::ShapingCache::new().shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &crate::gui::test_support::natural_widths(&chars),
                tags: &[tag],
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        // Shelves of every height up to the glyphs' own fill a small atlas,
        // so the taller glyphs of the line find no room and clear it.
        let (face_id, glyph_id) = fm.resolve_glyph('x', GlyphStyle::new(false, false));
        let ppem: u16 = conv2::ConvUtil::approx_as::<u16>(fm.rasterization_ppem()).unwrap_or(16);
        for atlas_size in [32, 48] {
            let mut atlas = GlyphAtlas::new(atlas_size, atlas_size);
            for size_px in [ppem / 4, ppem / 3, ppem / 2, ppem * 2 / 3] {
                let _ = atlas.get_or_insert(
                    GlyphKey {
                        glyph_id,
                        face_id,
                        size_px: size_px.max(2),
                    },
                    &fm,
                );
            }
            let before = atlas.layout_epoch();
            let mut instances = Vec::new();
            build_foreground_instances(
                &lines,
                &mut atlas,
                &fm,
                cell_h,
                ascent,
                &FgRenderOptions::all_visible(None),
                &mocha_colors(),
                &mut instances,
            );
            assert!(
                atlas.layout_epoch() > before,
                "premise: {atlas_size} px resets"
            );
            let held = atlas.entry_uv_rects();
            let (chunks, rest) = instances.as_chunks::<FG_INSTANCE_FLOATS>();
            assert!(
                rest.is_empty() && chunks.len() == 3,
                "{} instances",
                chunks.len()
            );
            for i in chunks {
                assert!(
                    held.iter().any(|h| {
                        let e = 1e-4;
                        i[4] >= h[0] - e && i[5] >= h[1] - e && i[6] <= h[2] + e && i[7] <= h[3] + e
                    }),
                    "an instance samples a glyph the atlas no longer holds ({atlas_size} px): {i:?}"
                );
            }
        }
    }

    /// A row's damage is its own row, padded by one pixel. An ordinary glyph
    /// whose quad reaches further than that into a neighbouring row would be
    /// left behind when only that neighbour is repainted. The tall and deep
    /// glyphs of the primary font, accented capitals included, stay inside it.
    #[test]
    fn ordinary_glyph_quads_stay_inside_their_row_padded_by_one_pixel() {
        use freminal_common::buffer_states::{format_tag::FormatTag, tchar::TChar};

        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let (cell_h, ascent) = (fm.cell_height(), fm.ascent());
        let text = "AgjpqyÅÉÇÑÖÜ|[]{}()/\\_^~Q@$%&ÿ😀🚀";
        let chars: Vec<TChar> = text.chars().map(TChar::from).collect();
        let tag = FormatTag {
            start: 0,
            end: chars.len(),
            ..FormatTag::default()
        };
        let lines = crate::gui::shaping::ShapingCache::new().shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &crate::gui::test_support::natural_widths(&chars),
                tags: &[tag],
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        let mut atlas = GlyphAtlas::new(2048, 2048);
        let mut instances = Vec::new();
        build_foreground_instances(
            &lines,
            &mut atlas,
            &fm,
            cell_h,
            ascent,
            &FgRenderOptions::all_visible(None),
            &mocha_colors(),
            &mut instances,
        );
        let (chunks, _) = instances.as_chunks::<FG_INSTANCE_FLOATS>();
        assert!(!chunks.is_empty(), "premise: the line drew glyphs");
        let row_h = conv2::ConvUtil::approx_as::<f32>(cell_h).unwrap();
        for i in chunks {
            let (top, bottom) = (i[1], i[1] + i[3]);
            assert!(
                top >= -1.0 && bottom <= row_h + 1.0,
                "a glyph quad spans y {top}..{bottom}, outside its row 0..{row_h} padded by 1"
            );
        }
    }

    /// A page of four hundred glyphs built in one go (many snapshots
    /// coalesced into one frame) draws the same glyphs as when it is built a
    /// row at a time, on the atlas a window starts with.
    #[test]
    fn a_page_built_at_once_draws_every_glyph_a_row_by_row_build_does() {
        use freminal_common::buffer_states::{format_tag::FormatTag, tchar::TChar};

        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let (cell_h, ascent) = (fm.cell_height(), fm.ascent());
        let rows: Vec<String> = (0..6)
            .map(|r| {
                ('!'..='~')
                    .skip(r)
                    .chain('!'..='~')
                    .take(70)
                    .filter(|c| *c != ' ')
                    .collect()
            })
            .collect();
        let shape = |fm: &mut FontManager, text: &[&str]| {
            let mut chars: Vec<TChar> = Vec::new();
            for (i, row) in text.iter().enumerate() {
                if i > 0 {
                    chars.push(TChar::NewLine);
                }
                chars.extend(row.chars().map(TChar::from));
            }
            let tag = FormatTag {
                start: 0,
                end: chars.len(),
                ..FormatTag::default()
            };
            crate::gui::shaping::ShapingCache::new().shape_visible(
                &VisibleContent {
                    chars: &chars,
                    widths: &crate::gui::test_support::natural_widths(&chars),
                    tags: &[tag],
                    clusters: &ClusterTableView::default(),
                    term_width: 80,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::none(),
                },
                fm,
                cell_w,
                LigatureShaping::Disabled,
            )
        };
        // The atlas the window really starts with.
        let (first, largest) = (1024, 4096);
        let count_of = |instances: &[f32]| instances.len() / FG_INSTANCE_FLOATS;

        let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
        let page = shape(&mut fm, &refs);
        let mut atlas = GlyphAtlas::new(first, largest);
        let mut at_once = Vec::new();
        build_foreground_instances(
            &page,
            &mut atlas,
            &fm,
            cell_h,
            ascent,
            &FgRenderOptions::all_visible(None),
            &mocha_colors(),
            &mut at_once,
        );

        let mut atlas = GlyphAtlas::new(first, largest);
        let mut by_row = 0;
        for row in &refs {
            let lines = shape(&mut fm, &[row]);
            let mut one = Vec::new();
            build_foreground_instances(
                &lines,
                &mut atlas,
                &fm,
                cell_h,
                ascent,
                &FgRenderOptions::all_visible(None),
                &mocha_colors(),
                &mut one,
            );
            by_row += count_of(&one);
        }
        let expected: usize = refs.iter().map(|r| r.chars().count()).sum();
        assert_eq!(
            count_of(&at_once),
            expected,
            "the page build left glyphs out"
        );
        assert_eq!(by_row, expected, "the row builds left glyphs out");
    }

    /// The glyphs of a page and the rows a build left glyphs out of, for an
    /// atlas of the given sizes.
    fn build_page_on(first: u32, largest: u32) -> (usize, usize, Vec<usize>, u64) {
        use freminal_common::buffer_states::{format_tag::FormatTag, tchar::TChar};

        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let (cell_h, ascent) = (fm.cell_height(), fm.ascent());
        let mut chars: Vec<TChar> = Vec::new();
        let mut expected = 0;
        for r in 0..6 {
            if r > 0 {
                chars.push(TChar::NewLine);
            }
            let row: String = ('!'..='~').skip(r).chain('!'..='~').take(70).collect();
            expected += row.chars().count();
            chars.extend(row.chars().map(TChar::from));
        }
        let tag = FormatTag {
            start: 0,
            end: chars.len(),
            ..FormatTag::default()
        };
        let page = crate::gui::shaping::ShapingCache::new().shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &crate::gui::test_support::natural_widths(&chars),
                tags: &[tag],
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        let mut atlas = GlyphAtlas::new(first, largest);
        let mut instances = Vec::new();
        let left_out = build_foreground_instances(
            &page,
            &mut atlas,
            &fm,
            cell_h,
            ascent,
            &FgRenderOptions::all_visible(None),
            &mocha_colors(),
            &mut instances,
        );
        (
            instances.len() / FG_INSTANCE_FLOATS,
            expected,
            left_out,
            atlas.layout_epoch(),
        )
    }

    /// An atlas that starts far smaller than the page needs grows to hold it
    /// rather than recycling shelves the build is still using: every glyph is
    /// drawn and the layout moves a bounded number of times.
    #[test]
    fn a_small_atlas_grows_for_a_page_instead_of_evicting_its_own_glyphs() {
        let (drawn, expected, left_out, epoch) = build_page_on(64, 1024);
        assert_eq!(left_out, Vec::<usize>::new(), "rows lost glyphs");
        assert_eq!(drawn, expected, "the build left glyphs out");
        assert!(epoch <= 16, "the layout moved {epoch} times");
    }

    /// When the atlas cannot hold the page at all, the build reports the rows
    /// that lost a glyph so the caller can build them again; rows not reported
    /// are complete.
    #[test]
    fn a_build_reports_the_rows_the_atlas_had_no_room_for() {
        let (drawn, expected, left_out, _) = build_page_on(64, 64);
        assert!(drawn < expected, "premise: the page does not fit");
        assert_ne!(left_out, Vec::<usize>::new(), "no row was reported");
        assert!(left_out.iter().all(|row| *row < 6), "{left_out:?}");
    }

    /// A working set that never fits the atlas keeps it evicting through every
    /// repeat of the build. What is returned must still sample the glyphs it
    /// was built from: a glyph that cannot be kept is left out, never drawn
    /// from pixels another glyph has since taken.
    #[test]
    fn a_working_set_larger_than_the_atlas_returns_only_instances_that_sample_their_own_glyph() {
        use freminal_common::buffer_states::{format_tag::FormatTag, tchar::TChar};

        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let (cell_h, ascent) = (fm.cell_height(), fm.ascent());
        let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
        let chars: Vec<TChar> = letters.iter().map(|&b| TChar::Ascii(b)).collect();
        let tag = FormatTag {
            start: 0,
            end: chars.len(),
            ..FormatTag::default()
        };
        let lines = crate::gui::shaping::ShapingCache::new().shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &crate::gui::test_support::natural_widths(&chars),
                tags: &[tag],
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        let ppem: u32 = conv2::ConvUtil::approx_as::<u32>(fm.rasterization_ppem()).unwrap_or(16);
        // Room for a few glyphs, a small fraction of the line's fifty-two.
        let atlas_size = (ppem * 2).next_power_of_two();
        let mut atlas = GlyphAtlas::new(atlas_size, atlas_size);
        let mut instances = Vec::new();
        for frame in 0..3 {
            let before = atlas.layout_epoch();
            build_foreground_instances(
                &lines,
                &mut atlas,
                &fm,
                cell_h,
                ascent,
                &FgRenderOptions::all_visible(None),
                &mocha_colors(),
                &mut instances,
            );
            assert!(
                atlas.layout_epoch() > before,
                "premise: frame {frame} evicts"
            );
            let held = atlas.entry_uv_rects();
            let (chunks, rest) = instances.as_chunks::<FG_INSTANCE_FLOATS>();
            assert_eq!(rest, [] as [f32; 0]);
            // A pass that drew nothing would satisfy every check below.
            assert!(
                !chunks.is_empty(),
                "frame {frame}: the pinned pass drew nothing"
            );
            for (n, i) in chunks.iter().enumerate() {
                let own = &i[4..8];
                assert!(
                    held.iter().any(|h| {
                        let e = 1e-6;
                        (own[0] - h[0]).abs() < e
                            && (own[1] - h[1]).abs() < e
                            && (own[2] - h[2]).abs() < e
                            && (own[3] - h[3]).abs() < e
                    }),
                    "frame {frame}: instance {n} samples a glyph the atlas no longer holds: {i:?}"
                );
                // Two letters sharing one rectangle means one of them shows
                // the other's pixels.
                for later in &chunks[n + 1..] {
                    assert!(
                        own != &later[4..8],
                        "frame {frame}: two instances sample one rectangle: {own:?}"
                    );
                }
            }
            assert!(
                chunks.len() < letters.len(),
                "premise: not every glyph fits ({} drawn)",
                chunks.len()
            );
        }
    }

    /// Foreground instances of the line `"ABC"` drawn with `tag`'s colours and
    /// decorations, under `opts`. One instance per glyph, in column order.
    fn abc_instances(
        tag: freminal_common::buffer_states::format_tag::FormatTag,
        opts: &FgRenderOptions<'_>,
    ) -> Vec<f32> {
        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let mut atlas = GlyphAtlas::new(256, 1024);
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let cell_h = fm.cell_height();
        let ascent = fm.ascent();
        let chars: Vec<freminal_common::buffer_states::tchar::TChar> = b"ABC"
            .iter()
            .map(|&b| freminal_common::buffer_states::tchar::TChar::Ascii(b))
            .collect();
        let mut cache = crate::gui::shaping::ShapingCache::new();
        let lines = cache.shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &crate::gui::test_support::natural_widths(&chars),
                tags: &[tag],
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        let mut instances = Vec::new();
        build_foreground_instances(
            &lines,
            &mut atlas,
            &fm,
            cell_h,
            ascent,
            opts,
            &mocha_colors(),
            &mut instances,
        );
        instances
    }

    /// The RGBA of glyph `index` of an instance buffer.
    fn glyph_color(instances: &[f32], index: usize) -> [f32; 4] {
        let at = index * FG_INSTANCE_FLOATS + 8;
        [
            instances[at],
            instances[at + 1],
            instances[at + 2],
            instances[at + 3],
        ]
    }

    fn colored_tag(
        fg: freminal_common::colors::TerminalColor,
        bg: freminal_common::colors::TerminalColor,
        faint: bool,
    ) -> freminal_common::buffer_states::format_tag::FormatTag {
        let mut decorations = FontDecorationFlags::empty();
        if faint {
            decorations.insert(FontDecorations::Faint);
        }
        freminal_common::buffer_states::format_tag::FormatTag {
            colors: freminal_common::buffer_states::cursor::StateColors::default()
                .with_color(fg)
                .with_background_color(bg),
            attributes: freminal_common::buffer_states::text_attributes::TextAttributes::new(
                freminal_common::buffer_states::fonts::FontWeight::Normal,
                decorations,
                freminal_common::buffer_states::fonts::BlinkState::None,
            ),
            ..freminal_common::buffer_states::format_tag::FormatTag::default()
        }
    }

    fn text_run(
        row: usize,
        left: usize,
        right: usize,
        color: ExtraCursorTextColor,
    ) -> ExtraCursorTextRun {
        ExtraCursorTextRun {
            row,
            left,
            right,
            color,
        }
    }

    /// An override recolours the cells it covers and only those; the cell's
    /// background colour option draws the text in the cell's own background.
    #[test]
    fn extra_cursor_text_overrides_recolour_only_the_covered_cells() {
        use freminal_common::colors::TerminalColor;
        let tag = colored_tag(TerminalColor::Red, TerminalColor::Blue, false);
        let plain = abc_instances(tag.clone(), &FgRenderOptions::all_visible(None));
        let red = glyph_color(&plain, 0);
        let blue = internal_color_to_gl(TerminalColor::Blue, false, &mocha_colors());
        assert_ne!(red, blue);

        let fixed = [0.1, 0.2, 0.3, 1.0];
        let overrides = ExtraCursorTextOverrides::new(vec![
            text_run(0, 0, 0, ExtraCursorTextColor::Color(fixed)),
            text_run(0, 2, 2, ExtraCursorTextColor::CellBackground),
            text_run(1, 1, 1, ExtraCursorTextColor::Color(fixed)),
        ]);
        let got = abc_instances(
            tag,
            &FgRenderOptions {
                extra_text: Some(&overrides),
                ..FgRenderOptions::all_visible(None)
            },
        );

        assert_eq!(got.len(), plain.len(), "colours only: same geometry");
        assert_eq!(glyph_color(&got, 0), fixed, "`30` as a colour");
        assert_eq!(glyph_color(&got, 1), red, "an uncovered cell is untouched");
        assert_eq!(glyph_color(&got, 2), blue, "the cell's own background");
    }

    /// A reverse-video block on faint text: the text takes the cell's
    /// background undimmed (full alpha), while the faint glyph beside it is
    /// still dimmed.
    #[test]
    fn a_cell_background_override_is_not_dimmed_by_faint_text() {
        use freminal_common::colors::TerminalColor;
        let tag = colored_tag(TerminalColor::Red, TerminalColor::Blue, true);
        let overrides = ExtraCursorTextOverrides::new(vec![text_run(
            0,
            1,
            1,
            ExtraCursorTextColor::CellBackground,
        )]);
        let got = abc_instances(
            tag,
            &FgRenderOptions {
                extra_text: Some(&overrides),
                ..FgRenderOptions::all_visible(None)
            },
        );

        let blue = internal_color_to_gl(TerminalColor::Blue, false, &mocha_colors());
        assert!((blue[3] - 1.0).abs() < f32::EPSILON);
        assert_eq!(glyph_color(&got, 1), blue, "undimmed background");
        assert!(
            (glyph_color(&got, 0)[3] - 0.5).abs() < f32::EPSILON,
            "faint text beside it stays dimmed"
        );
    }

    /// The text colour of a block extra wins over the selection's foreground:
    /// the block covers the selection's background, so the selection colour no
    /// longer applies there. An uncovered selected cell keeps it.
    #[test]
    fn an_extra_cursors_text_colour_wins_over_the_selection_colour() {
        use freminal_common::colors::TerminalColor;
        let tag = colored_tag(TerminalColor::Red, TerminalColor::Blue, false);
        let fixed = [0.1, 0.2, 0.3, 1.0];
        let overrides = ExtraCursorTextOverrides::new(vec![text_run(
            0,
            0,
            0,
            ExtraCursorTextColor::Color(fixed),
        )]);
        let got = abc_instances(
            tag,
            &FgRenderOptions {
                extra_text: Some(&overrides),
                ..FgRenderOptions::all_visible(Some((0, 0, 1, 0)))
            },
        );
        assert_eq!(glyph_color(&got, 0), fixed);
        assert_eq!(glyph_color(&got, 1), selection_fg_f(&mocha_colors()));
    }

    /// No overrides, or an empty set, leave every instance byte-identical.
    #[test]
    fn no_text_overrides_leave_the_instances_unchanged() {
        use freminal_common::colors::TerminalColor;
        let tag = colored_tag(TerminalColor::Red, TerminalColor::Blue, true);
        let none = abc_instances(tag.clone(), &FgRenderOptions::all_visible(None));
        let empty = ExtraCursorTextOverrides::default();
        let with_empty = abc_instances(
            tag,
            &FgRenderOptions {
                extra_text: Some(&empty),
                ..FgRenderOptions::all_visible(None)
            },
        );
        assert_eq!(none, with_empty);
    }

    /// The main cursor's text colour is a one-cell override (the cursor's
    /// column, either half of a wide glyph): only that glyph changes colour,
    /// and the overrides built with and without it differ in nothing else.
    #[test]
    fn a_main_cursor_text_run_recolours_only_its_cell() {
        use freminal_common::colors::TerminalColor;
        let tag = colored_tag(TerminalColor::Red, TerminalColor::Blue, false);
        let plain = abc_instances(tag.clone(), &FgRenderOptions::all_visible(None));
        let fixed = [0.4, 0.5, 0.6, 1.0];
        let base = ExtraCursorTextOverrides::default();
        let overrides =
            base.with_run_unless_covered(text_run(0, 1, 1, ExtraCursorTextColor::Color(fixed)));
        let got = abc_instances(
            tag,
            &FgRenderOptions {
                extra_text: Some(&overrides),
                ..FgRenderOptions::all_visible(None)
            },
        );
        assert_eq!(got.len(), plain.len());
        assert_eq!(glyph_color(&got, 0), glyph_color(&plain, 0));
        assert_eq!(glyph_color(&got, 1), fixed);
        assert_eq!(glyph_color(&got, 2), glyph_color(&plain, 2));
    }

    /// The main cursor's text run yields to an extra cursor's on the same
    /// cell, and an uncovered run is added in order.
    #[test]
    fn a_main_cursor_text_run_yields_to_an_extra_on_the_same_cell() {
        let extra = ExtraCursorTextOverrides::new(vec![text_run(
            2,
            3,
            4,
            ExtraCursorTextColor::CellBackground,
        )]);
        let main = text_run(2, 4, 4, ExtraCursorTextColor::Color([0.1, 0.1, 0.1, 1.0]));
        assert_eq!(
            extra.with_run_unless_covered(main),
            extra,
            "covered: unchanged"
        );
        let elsewhere = text_run(2, 6, 6, ExtraCursorTextColor::Color([0.1, 0.1, 0.1, 1.0]));
        let merged = extra.with_run_unless_covered(elsewhere);
        assert_eq!(merged.runs().len(), 2);
        assert_eq!(merged.runs()[1], elsewhere, "kept sorted by column");
    }

    #[test]
    fn override_lookup_finds_runs_by_row_and_column() {
        let overrides = ExtraCursorTextOverrides::new(vec![
            text_run(3, 4, 6, ExtraCursorTextColor::CellBackground),
            text_run(1, 0, 0, ExtraCursorTextColor::CellBackground),
            text_run(3, 0, 1, ExtraCursorTextColor::CellBackground),
        ]);
        assert_eq!(overrides.row_runs(3).len(), 2);
        assert_eq!(overrides.row_runs(3)[0].left, 0, "sorted by column");
        assert_eq!(overrides.row_runs(2), &[]);
        let row = overrides.row_runs(3);
        assert!(text_override_in(row, 2, 1).is_none());
        assert!(text_override_in(row, 6, 1).is_some());
        assert!(text_override_in(row, 7, 1).is_none());
        assert!(
            text_override_in(row, 2, 3).is_some(),
            "a wide glyph reaching into a covered cell"
        );
    }

    /// A glyph's upward `y_offset` (a mark the font raises over its base) moves
    /// its quad up by that many pixels, and changes nothing else.
    #[test]
    fn fg_instance_applies_the_glyphs_y_offset() {
        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let mut atlas = GlyphAtlas::new(256, 1024);
        let cell_w = conv2::ConvUtil::approx_as::<f32>(fm.cell_width()).unwrap();
        let cell_h = fm.cell_height();
        let ascent = fm.ascent();

        let mut cache = crate::gui::shaping::ShapingCache::new();
        let chars = [freminal_common::buffer_states::tchar::TChar::Ascii(b'x')];
        let tags = vec![freminal_common::buffer_states::format_tag::FormatTag::default()];
        let lines = cache.shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &[1],
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );

        let instances_for = |y_offset: f32, atlas: &mut GlyphAtlas| {
            let mut line = (*lines[0]).clone();
            line.runs[0].glyphs[0].y_offset = y_offset;
            let mut instances = Vec::new();
            build_foreground_instances(
                &[Arc::new(line)],
                atlas,
                &fm,
                cell_h,
                ascent,
                &FgRenderOptions::all_visible(None),
                &mocha_colors(),
                &mut instances,
            );
            instances
        };
        let level = instances_for(0.0, &mut atlas);
        let raised = instances_for(2.0, &mut atlas);
        assert_eq!(level.len(), FG_INSTANCE_FLOATS, "one glyph, one instance");
        assert_eq!(raised.len(), FG_INSTANCE_FLOATS);
        assert!(
            ((level[1] - raised[1]) - 2.0).abs() < 1e-3,
            "raised by 2px: y {} -> {}",
            level[1],
            raised[1]
        );
        assert_eq!(level[0], raised[0], "x unchanged");
        assert_eq!(level[3], raised[3], "height unchanged");
    }

    /// A fallback-face glyph is raised by its `y_offset` too: a mark from a
    /// system font is exactly the glyph that takes this path.
    #[test]
    fn normalized_fallback_glyph_applies_the_y_offset() {
        let params = RowGlyphParams::new(LineWidth::Normal, 18.0, 0, 15.0);
        let at = |y_offset: f32| {
            let mut out = Vec::new();
            emit_normalized_fallback_glyph(
                &mut out,
                &NormalizedFallbackGlyph {
                    x_px: 0.0,
                    y_offset,
                    bearing_x: 0,
                    bearing_y: 8,
                    glyph_w: 6,
                    glyph_h: 4,
                    fb_cell_h: 18.0,
                    fb_baseline: 15.0,
                    fb_cell_w: 9.0,
                    primary_cell_w: 9.0,
                    uv: [0.0, 0.0, 1.0, 1.0],
                },
                [1.0, 1.0, 1.0, 1.0],
                &params,
            );
            out
        };
        let level = at(0.0);
        let raised = at(3.0);
        assert!(
            ((level[1] - raised[1]) - 3.0).abs() < 1e-3,
            "y {} -> {}",
            level[1],
            raised[1]
        );
    }

    // -----------------------------------------------------------------------
    //  Resolved-colour routing
    //
    //  Every terminal-content colour must resolve through `ResolvedColors`
    //  (OSC 4 palette, OSC 10/11/17/19 dynamic colours), not the theme.
    // -----------------------------------------------------------------------

    /// `ResolvedColors` for Mocha with the given overrides applied.
    fn overridden_colors(
        palette: &[(u8, (u8, u8, u8))],
        dynamic: &[(DynamicColorSlot, (u8, u8, u8))],
    ) -> ResolvedColors {
        let mut pal = ColorPalette::default();
        for &(idx, (r, g, b)) in palette {
            pal.set(idx, r, g, b);
        }
        let mut dyn_overrides = DynamicColorOverrides::default();
        for &(slot, rgb) in dynamic {
            dyn_overrides.set(slot, ColorSetting::Fixed(rgb));
        }
        ResolvedColors::resolve(&themes::CATPPUCCIN_MOCHA, &pal, &dyn_overrides)
    }

    /// RGBA of an `[f32; 4]` for an 8-bit `(r, g, b)` colour, matching how
    /// the builders convert (alpha 1.0).
    fn rgba(rgb: (u8, u8, u8)) -> [f32; 4] {
        [
            f32::from(rgb.0) / 255.0,
            f32::from(rgb.1) / 255.0,
            f32::from(rgb.2) / 255.0,
            1.0,
        ]
    }

    /// Assert two RGBA colours are the same value, compared bit-for-bit.
    ///
    /// Exact equality is intended: both `got` and `expected` come from the
    /// same `u8 -> f32` arithmetic (`f32::from(c) / 255.0`), so identical
    /// inputs yield identical bits and any difference is a real colour
    /// mismatch, not rounding noise.  Comparing bit patterns states that
    /// intent explicitly instead of relying on float `==`.
    fn assert_same_rgba(got: [f32; 4], expected: [f32; 4], what: &str) {
        assert_eq!(
            got.map(f32::to_bits),
            expected.map(f32::to_bits),
            "{what}: got {got:?}, expected {expected:?}"
        );
    }

    /// Assert two RGBA colours differ; the bitwise counterpart of
    /// [`assert_same_rgba`].
    fn assert_different_rgba(got: [f32; 4], other: [f32; 4], what: &str) {
        assert_ne!(
            got.map(f32::to_bits),
            other.map(f32::to_bits),
            "{what}: both are {got:?}"
        );
    }

    /// Run `build_background_instances` for `lines` with explicit resolved
    /// colours, an optional selection, and `screen_inversion`.
    fn bg_with_colors(
        lines: &[Arc<ShapedLine>],
        colors: &ResolvedColors,
        selection: Option<(usize, usize, usize, usize)>,
        screen_inversion: ScreenInversion,
    ) -> (Vec<f32>, Vec<f32>) {
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let _cursor_range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: lines,
                cell_width: 8,
                cell_height: 16,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden_cursor(),
                selection,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols: 0,
                colors,
                screen_inversion,
            },
            &mut instances,
            &mut deco,
        );
        (instances, deco)
    }

    /// Shape `"A"` with `cell_colors` and build its foreground instances
    /// with explicit resolved colours; returns the colour of the first
    /// glyph instance.
    fn first_fg_instance_color(
        cell_colors: StateColors,
        colors: &ResolvedColors,
        selection: Option<(usize, usize, usize, usize)>,
        screen_inversion: ScreenInversion,
    ) -> [f32; 4] {
        let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
        let mut atlas = GlyphAtlas::new(256, 1024);
        #[allow(clippy::cast_precision_loss)]
        let cell_w = fm.cell_width() as f32;
        let mut cache = crate::gui::shaping::ShapingCache::new();
        let chars = vec![freminal_common::buffer_states::tchar::TChar::Ascii(b'A')];
        let tags = vec![freminal_common::buffer_states::format_tag::FormatTag {
            colors: cell_colors,
            ..Default::default()
        }];
        let lines = cache.shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &crate::gui::test_support::natural_widths(&chars),
                tags: &tags,
                clusters: &ClusterTableView::default(),
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );

        let mut instances = Vec::new();
        build_foreground_instances(
            &lines,
            &mut atlas,
            &fm,
            fm.cell_height(),
            fm.ascent(),
            &FgRenderOptions {
                selection,
                screen_inversion,
                ..FgRenderOptions::all_visible(None)
            },
            colors,
            &mut instances,
        );
        assert!(
            instances.len() >= FG_INSTANCE_FLOATS,
            "expected a glyph instance for 'A'"
        );
        [instances[8], instances[9], instances[10], instances[11]]
    }

    #[test]
    fn bg_palette_override_recolours_named_red_cell() {
        let line = make_line(
            1,
            8.0,
            default_colors().with_background_color(TerminalColor::Red),
            FontDecorationFlags::empty(),
        );
        let colors = overridden_colors(&[(1, (11, 22, 33))], &[]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Normal);
        assert_eq!(&bg[2..6], rgba((11, 22, 33)).as_slice());
    }

    #[test]
    fn bg_palette_index_200_uses_palette_entry() {
        let line = make_line(
            1,
            8.0,
            default_colors().with_background_color(TerminalColor::PaletteIndex(200)),
            FontDecorationFlags::empty(),
        );
        let colors = overridden_colors(&[(200, (40, 50, 60))], &[]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Normal);
        assert_eq!(&bg[2..6], rgba((40, 50, 60)).as_slice());

        // Without the override the cell still resolves through the table.
        let plain = overridden_colors(&[], &[]);
        let line = make_line(
            1,
            8.0,
            default_colors().with_background_color(TerminalColor::PaletteIndex(200)),
            FontDecorationFlags::empty(),
        );
        let (bg, _) = bg_with_colors(&[line], &plain, None, ScreenInversion::Normal);
        assert_eq!(&bg[2..6], rgba(plain.palette[200]).as_slice());
    }

    #[test]
    fn bg_decscnm_default_cell_is_skipped_because_the_base_fill_is_its_colour() {
        // DECSCNM turns a Default-fg cell's effective background into the
        // (resolved) foreground, which is exactly the pane's base fill
        // (`PaneBackground::base_fill_for`), so the cell emits nothing
        // -- with or without a foreground override.
        let line = make_line(1, 8.0, default_colors(), FontDecorationFlags::empty());
        let colors = overridden_colors(&[], &[(DynamicColorSlot::Foreground, (7, 8, 9))]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Reversed);
        assert!(bg.is_empty(), "the base fill already shows this colour");
    }

    #[test]
    fn bg_decscnm_cell_with_an_explicit_background_still_draws() {
        // Under DECSCNM a Red-fg cell's effective background is Red: it
        // differs from the base fill (the default foreground), so it is
        // drawn.
        let line = make_line(
            1,
            8.0,
            default_colors().with_color(TerminalColor::Red),
            FontDecorationFlags::empty(),
        );
        let colors = overridden_colors(&[(1, (11, 22, 33))], &[]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Reversed);
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS);
        assert_eq!(&bg[2..6], rgba((11, 22, 33)).as_slice());
    }

    #[test]
    fn bg_sgr7_default_cell_in_normal_video_draws_the_foreground() {
        // Normal video: the base is the default background, so a reversed
        // default cell (effective background = default foreground) differs
        // from it and is drawn. The DECSCNM base-fill rule must not change this.
        let reversed = default_colors().with_reverse_video(ReverseVideo::On);
        let line = make_line(1, 8.0, reversed, FontDecorationFlags::empty());
        let colors = overridden_colors(&[], &[(DynamicColorSlot::Foreground, (7, 8, 9))]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Normal);
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS);
        assert_eq!(&bg[2..6], rgba((7, 8, 9)).as_slice());
    }

    /// The alpha of the single instance `bg_with_colors` builds for a
    /// one-cell line with `cell_colors`.
    fn only_instance_alpha(
        cell_colors: StateColors,
        decorations: FontDecorationFlags,
        screen_inversion: ScreenInversion,
    ) -> f32 {
        let line = make_line(1, 8.0, cell_colors, decorations);
        let colors = overridden_colors(&[], &[]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, screen_inversion);
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS, "one cell instance");
        bg[5]
    }

    #[test]
    fn bg_explicit_backgrounds_are_final_opaque_alpha() {
        // Every non-default background -- named, palette, truecolour, and the
        // SGR 7 reverse of a default-foreground cell -- stores alpha 1.
        let explicit = [
            default_colors().with_background_color(TerminalColor::Red),
            default_colors().with_background_color(TerminalColor::PaletteIndex(200)),
            default_colors().with_background_color(TerminalColor::Custom(1, 2, 3)),
            default_colors().with_reverse_video(ReverseVideo::On),
        ];
        for colors in explicit {
            let alpha = only_instance_alpha(
                colors,
                FontDecorationFlags::empty(),
                ScreenInversion::Normal,
            );
            assert_eq!(alpha.to_bits(), 1.0_f32.to_bits(), "{colors:?}");
        }
    }

    #[test]
    fn bg_a_faint_explicit_background_keeps_its_faint_alpha() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Faint);
        let alpha = only_instance_alpha(
            default_colors().with_background_color(TerminalColor::Red),
            flags,
            ScreenInversion::Normal,
        );
        assert_eq!(alpha.to_bits(), 0.5_f32.to_bits());
    }

    #[test]
    fn bg_decscnm_explicit_backgrounds_are_opaque() {
        // Under DECSCNM the effective background is the cell's foreground: a
        // Red foreground is an explicit background, drawn opaque.
        let opaque = only_instance_alpha(
            default_colors().with_color(TerminalColor::Red),
            FontDecorationFlags::empty(),
            ScreenInversion::Reversed,
        );
        assert_eq!(opaque.to_bits(), 1.0_f32.to_bits());
    }

    #[test]
    fn bg_decscnm_double_reversed_cell_is_drawn_opaque() {
        // SGR 7 under DECSCNM resolves to the normal-video default
        // background, which is not the pane's default while DECSCNM is set
        // (that is the foreground), so the cell is drawn, opaque.
        let reversed = default_colors().with_reverse_video(ReverseVideo::On);
        let line = make_line(1, 8.0, reversed, FontDecorationFlags::empty());
        let colors = overridden_colors(&[], &[(DynamicColorSlot::Background, (1, 2, 3))]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Reversed);
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS);
        assert_eq!(&bg[2..6], rgba((1, 2, 3)).as_slice());
    }

    #[test]
    fn the_skip_test_matches_exactly_the_pane_base_color() {
        let colors = [
            TerminalColor::Default,
            TerminalColor::DefaultBackground,
            TerminalColor::DefaultUnderlineColor,
            TerminalColor::DefaultCursorColor,
            TerminalColor::Black,
            TerminalColor::Red,
            TerminalColor::BrightWhite,
            TerminalColor::PaletteIndex(0),
            TerminalColor::Custom(0, 0, 0),
        ];
        for inversion in [ScreenInversion::Normal, ScreenInversion::Reversed] {
            let base = pane_base_color(inversion);
            for color in colors {
                assert_eq!(
                    is_pane_base_color(color, base),
                    base == color,
                    "{color:?} under {inversion:?}"
                );
            }
        }
    }

    #[test]
    fn pane_base_color_is_the_swapped_default_under_decscnm() {
        assert_eq!(
            pane_base_color(ScreenInversion::Normal),
            TerminalColor::DefaultBackground
        );
        assert_eq!(
            pane_base_color(ScreenInversion::Reversed),
            TerminalColor::Default
        );
    }

    #[test]
    fn bg_reverse_composition_swaps_resolved_fg_and_bg() {
        // Red fg + Blue bg under DECSCNM: the bg instance is the RESOLVED
        // red (palette[1] override), not the theme's.
        let line = make_line(
            1,
            8.0,
            default_colors()
                .with_color(TerminalColor::Red)
                .with_background_color(TerminalColor::Blue),
            FontDecorationFlags::empty(),
        );
        let colors = overridden_colors(&[(1, (11, 22, 33)), (4, (44, 55, 66))], &[]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Reversed);
        assert_eq!(&bg[2..6], rgba((11, 22, 33)).as_slice());
    }

    #[test]
    fn deco_underline_and_strikethrough_follow_resolved_colors() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Underline);
        flags.insert(FontDecorations::Strikethrough);

        // Underline falls back to the (resolved) foreground; an explicit
        // underline colour resolves through the palette.
        let colors = overridden_colors(
            &[(2, (90, 91, 92))],
            &[(DynamicColorSlot::Foreground, (1, 2, 3))],
        );

        let line = make_line(1, 8.0, default_colors(), flags);
        let (_, deco) = bg_with_colors(&[line], &colors, None, ScreenInversion::Normal);
        // Two quads: underline then strikethrough; both use the foreground.
        assert_eq!(deco.len(), 2 * VERTS_PER_QUAD * DECO_VERTEX_FLOATS);
        assert_eq!(&deco[2..6], rgba((1, 2, 3)).as_slice(), "underline");
        let strike = VERTS_PER_QUAD * DECO_VERTEX_FLOATS;
        assert_eq!(
            &deco[strike + 2..strike + 6],
            rgba((1, 2, 3)).as_slice(),
            "strikethrough"
        );

        let line = make_line(
            1,
            8.0,
            default_colors().with_underline_color(TerminalColor::Green),
            flags,
        );
        let (_, deco) = bg_with_colors(&[line], &colors, None, ScreenInversion::Normal);
        assert_eq!(
            &deco[2..6],
            rgba((90, 91, 92)).as_slice(),
            "explicit underline colour resolves through the palette override"
        );
    }

    #[test]
    fn selection_background_override_changes_selection_quad() {
        let line = make_line(3, 8.0, default_colors(), FontDecorationFlags::empty());
        let colors = overridden_colors(&[], &[(DynamicColorSlot::SelectionBackground, (5, 6, 7))]);
        let (_, deco) = bg_with_colors(
            &[line],
            &colors,
            Some((0, 0, 2, 0)),
            ScreenInversion::Normal,
        );
        assert_eq!(deco.len(), VERTS_PER_QUAD * DECO_VERTEX_FLOATS);
        assert_eq!(&deco[2..6], rgba((5, 6, 7)).as_slice());
    }

    /// `colors` with its selection colours set cell-relative.
    fn cell_relative_selection(
        mut colors: ResolvedColors,
        background: CellRelativeColor,
        foreground: CellRelativeColor,
    ) -> ResolvedColors {
        colors.selection_background = background;
        colors.selection_foreground = foreground;
        colors
    }

    /// A cell-relative selection is reverse video: the highlight takes the
    /// cell's own effective foreground and the glyph its effective background,
    /// with SGR 7 and DECSCNM composed by XOR.
    #[test]
    fn dynamic_selection_is_reverse_video_of_the_cells_effective_colours() {
        let colors = cell_relative_selection(
            overridden_colors(
                &[],
                &[
                    (DynamicColorSlot::Foreground, (10, 20, 30)),
                    (DynamicColorSlot::Background, (200, 210, 220)),
                ],
            ),
            CellRelativeColor::CellForeground,
            CellRelativeColor::CellBackground,
        );
        let reversed = default_colors().with_reverse_video(ReverseVideo::On);
        let cases = [
            (
                default_colors(),
                ScreenInversion::Normal,
                (10, 20, 30),
                (200, 210, 220),
                "plain",
            ),
            (
                reversed,
                ScreenInversion::Normal,
                (200, 210, 220),
                (10, 20, 30),
                "SGR 7",
            ),
            (
                default_colors(),
                ScreenInversion::Reversed,
                (200, 210, 220),
                (10, 20, 30),
                "DECSCNM",
            ),
            (
                reversed,
                ScreenInversion::Reversed,
                (10, 20, 30),
                (200, 210, 220),
                "SGR 7 + DECSCNM",
            ),
        ];
        for (cell, inversion, highlight, glyph, label) in cases {
            let line = make_line(1, 8.0, cell, FontDecorationFlags::empty());
            let (_, deco) = bg_with_colors(&[line], &colors, Some((0, 0, 0, 0)), inversion);
            assert_eq!(deco.len(), VERTS_PER_QUAD * DECO_VERTEX_FLOATS, "{label}");
            assert_eq!(&deco[2..6], rgba(highlight).as_slice(), "{label}: bg");
            let got = first_fg_instance_color(cell, &colors, Some((0, 0, 0, 0)), inversion);
            assert_same_rgba(got, rgba(glyph), label);
        }
    }

    /// A cell-relative selection foreground of "the cell's foreground" leaves
    /// a selected glyph in its own colour.
    #[test]
    fn dynamic_selection_foreground_of_the_cell_keeps_the_glyph_colour() {
        let colors = cell_relative_selection(
            overridden_colors(&[], &[]),
            CellRelativeColor::Fixed((1, 2, 3)),
            CellRelativeColor::CellForeground,
        );
        let cell = default_colors().with_color(TerminalColor::Red);
        let selected =
            first_fg_instance_color(cell, &colors, Some((0, 0, 0, 0)), ScreenInversion::Normal);
        let plain = first_fg_instance_color(cell, &colors, None, ScreenInversion::Normal);
        assert_same_rgba(selected, plain, "selected glyph keeps its own colour");
    }

    /// A cell-relative highlight follows each run, and columns no run covers
    /// take the default cell's colours.
    #[test]
    fn dynamic_selection_highlight_splits_per_run_and_fills_gaps_with_default_cells() {
        let colors = cell_relative_selection(
            overridden_colors(&[], &[]),
            CellRelativeColor::CellForeground,
            CellRelativeColor::CellBackground,
        );
        let red = default_colors().with_color(TerminalColor::Red);
        let line = make_line(1, 8.0, red, FontDecorationFlags::empty());
        let (_, deco) = bg_with_colors(
            &[line],
            &colors,
            Some((0, 0, 2, 0)),
            ScreenInversion::Normal,
        );
        let quad = VERTS_PER_QUAD * DECO_VERTEX_FLOATS;
        assert_eq!(deco.len(), 2 * quad, "the run, then the uncovered columns");
        assert_eq!(
            &deco[2..6],
            rgba(colors.palette[1]).as_slice(),
            "the run's own red"
        );
        assert_eq!(
            &deco[quad + 2..quad + 6],
            rgba(colors.foreground).as_slice(),
            "default cells"
        );
    }

    /// An explicit selection colour is exactly as it was: one quad over the
    /// whole span.
    #[test]
    fn fixed_selection_is_one_quad_whatever_the_cells_are() {
        let colors = overridden_colors(&[], &[(DynamicColorSlot::SelectionBackground, (5, 6, 7))]);
        let red = default_colors().with_color(TerminalColor::Red);
        let line = make_line(1, 8.0, red, FontDecorationFlags::empty());
        let (_, deco) = bg_with_colors(
            &[line],
            &colors,
            Some((0, 0, 2, 0)),
            ScreenInversion::Normal,
        );
        assert_eq!(deco.len(), VERTS_PER_QUAD * DECO_VERTEX_FLOATS);
        assert_eq!(&deco[2..6], rgba((5, 6, 7)).as_slice());
    }

    #[test]
    fn fg_palette_override_recolours_named_red_glyph() {
        let colors = overridden_colors(&[(1, (11, 22, 33))], &[]);
        let got = first_fg_instance_color(
            default_colors().with_color(TerminalColor::Red),
            &colors,
            None,
            ScreenInversion::Normal,
        );
        assert_same_rgba(got, rgba((11, 22, 33)), "named red palette override");
    }

    #[test]
    fn fg_foreground_override_changes_default_glyph() {
        let colors = overridden_colors(&[], &[(DynamicColorSlot::Foreground, (1, 2, 3))]);
        let got = first_fg_instance_color(default_colors(), &colors, None, ScreenInversion::Normal);
        assert_same_rgba(got, rgba((1, 2, 3)), "foreground override");
    }

    #[test]
    fn fg_palette_index_200_uses_palette_entry() {
        let colors = overridden_colors(&[(200, (40, 50, 60))], &[]);
        let got = first_fg_instance_color(
            default_colors().with_color(TerminalColor::PaletteIndex(200)),
            &colors,
            None,
            ScreenInversion::Normal,
        );
        assert_same_rgba(got, rgba((40, 50, 60)), "palette index 200 entry");
    }

    #[test]
    fn fg_selection_foreground_override_changes_selected_glyph() {
        let colors = overridden_colors(&[], &[(DynamicColorSlot::SelectionForeground, (9, 8, 7))]);
        let got = first_fg_instance_color(
            default_colors(),
            &colors,
            Some((0, 0, 0, 0)),
            ScreenInversion::Normal,
        );
        assert_same_rgba(got, rgba((9, 8, 7)), "selection foreground override");
    }

    #[test]
    fn fg_decscnm_swaps_to_resolved_background() {
        // DECSCNM makes a Default-fg glyph use the (resolved) background.
        let colors = overridden_colors(&[], &[(DynamicColorSlot::Background, (3, 2, 1))]);
        let got =
            first_fg_instance_color(default_colors(), &colors, None, ScreenInversion::Reversed);
        assert_same_rgba(got, rgba((3, 2, 1)), "DECSCNM resolved background");
    }

    #[test]
    fn bg_sgr7_default_cell_draws_resolved_foreground() {
        // SGR 7 on default colours: the bg instance is the pane's resolved
        // default FOREGROUND (not ANSI 7), including an OSC 10 override.
        let line = make_line(
            1,
            8.0,
            default_colors().with_reverse_video(ReverseVideo::On),
            FontDecorationFlags::empty(),
        );
        let plain = overridden_colors(&[], &[]);
        let (bg, _) = bg_with_colors(
            std::slice::from_ref(&line),
            &plain,
            None,
            ScreenInversion::Normal,
        );
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS);
        assert_eq!(&bg[2..6], rgba(plain.foreground).as_slice());
        assert_ne!(
            &bg[2..6],
            rgba(plain.palette[7]).as_slice(),
            "must not be ANSI 7"
        );

        let colors = overridden_colors(&[], &[(DynamicColorSlot::Foreground, (7, 8, 9))]);
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Normal);
        assert_eq!(bg.len(), BG_INSTANCE_FLOATS);
        assert_eq!(&bg[2..6], rgba((7, 8, 9)).as_slice());
    }

    #[test]
    fn default_underline_follows_the_effective_foreground_under_sgr7_and_decscnm() {
        // A default underline colour follows the text colour, after SGR 7 and
        // DECSCNM are both applied. Overrides make fg and bg
        // distinct and non-ANSI so the assertion cannot pass by accident.
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Underline);
        let colors = overridden_colors(
            &[],
            &[
                (DynamicColorSlot::Foreground, (10, 20, 30)),
                (DynamicColorSlot::Background, (200, 210, 220)),
            ],
        );
        let reversed = default_colors().with_reverse_video(ReverseVideo::On);
        let cases = [
            (
                default_colors(),
                ScreenInversion::Normal,
                (10, 20, 30),
                "plain",
            ),
            (reversed, ScreenInversion::Normal, (200, 210, 220), "SGR 7"),
            (
                default_colors(),
                ScreenInversion::Reversed,
                (200, 210, 220),
                "DECSCNM",
            ),
            (
                reversed,
                ScreenInversion::Reversed,
                (10, 20, 30),
                "SGR 7 + DECSCNM",
            ),
        ];
        for (cell, inversion, expected, label) in cases {
            let line = make_line(1, 8.0, cell, flags);
            let (_, deco) = bg_with_colors(&[line], &colors, None, inversion);
            assert_eq!(&deco[2..6], rgba(expected).as_slice(), "{label}");
        }
    }

    #[test]
    fn fg_sgr7_default_cell_uses_resolved_background() {
        // SGR 7 on default colours: the glyph is the pane's resolved default
        // BACKGROUND (not ANSI 0), including an OSC 11 override.
        let reversed = default_colors().with_reverse_video(ReverseVideo::On);
        let plain = overridden_colors(&[], &[]);
        let got = first_fg_instance_color(reversed, &plain, None, ScreenInversion::Normal);
        assert_same_rgba(got, rgba(plain.background), "SGR 7 default background");
        assert_different_rgba(got, rgba(plain.palette[0]), "must not be ANSI 0");

        let colors = overridden_colors(&[], &[(DynamicColorSlot::Background, (3, 2, 1))]);
        let got = first_fg_instance_color(reversed, &colors, None, ScreenInversion::Normal);
        assert_same_rgba(got, rgba((3, 2, 1)), "SGR 7 OSC 11 background override");
    }

    #[test]
    fn sgr7_plus_decscnm_on_default_cell_shows_default_colours() {
        // Double reversal cancels: the cell shows the normal default
        // colours. Its effective bg is `DefaultBackground`, which is NOT
        // what lies beneath under DECSCNM (the base fill is the
        // foreground), so it is drawn as one bg instance in the resolved
        // default background; the glyph is the resolved
        // default foreground. Both hold with OSC 10/11 overrides.
        let reversed = default_colors().with_reverse_video(ReverseVideo::On);
        let colors = overridden_colors(
            &[],
            &[
                (DynamicColorSlot::Foreground, (7, 8, 9)),
                (DynamicColorSlot::Background, (3, 2, 1)),
            ],
        );
        let line = make_line(1, 8.0, reversed, FontDecorationFlags::empty());
        let (bg, _) = bg_with_colors(&[line], &colors, None, ScreenInversion::Reversed);
        assert_eq!(
            bg.len(),
            BG_INSTANCE_FLOATS,
            "double reversal must draw the default background over the base fill"
        );
        assert_eq!(&bg[2..6], rgba((3, 2, 1)).as_slice());

        let got = first_fg_instance_color(reversed, &colors, None, ScreenInversion::Reversed);
        assert_same_rgba(got, rgba((7, 8, 9)), "double reversal default foreground");
    }

    #[test]
    fn effective_fg_bg_sgr7_default_colours_truth_table() {
        let off = default_colors();
        let on = off.with_reverse_video(ReverseVideo::On);
        assert_eq!(
            effective_fg(&off, ScreenInversion::Normal),
            TerminalColor::Default
        );
        assert_eq!(
            effective_bg(&off, ScreenInversion::Normal),
            TerminalColor::DefaultBackground
        );
        assert_eq!(
            effective_fg(&off, ScreenInversion::Reversed),
            TerminalColor::DefaultBackground
        );
        assert_eq!(
            effective_bg(&off, ScreenInversion::Reversed),
            TerminalColor::Default
        );
        // SGR 7 alone swaps defaults exactly as DECSCNM alone does.
        assert_eq!(
            effective_fg(&on, ScreenInversion::Normal),
            effective_fg(&off, ScreenInversion::Reversed)
        );
        assert_eq!(
            effective_bg(&on, ScreenInversion::Normal),
            effective_bg(&off, ScreenInversion::Reversed)
        );
        // Both cancel.
        assert_eq!(
            effective_fg(&on, ScreenInversion::Reversed),
            TerminalColor::Default
        );
        assert_eq!(
            effective_bg(&on, ScreenInversion::Reversed),
            TerminalColor::DefaultBackground
        );
    }

    #[test]
    fn command_block_hover_tint_follows_selection_background_override() {
        let line = make_line(1, 8.0, default_colors(), FontDecorationFlags::empty());
        let colors = overridden_colors(&[], &[(DynamicColorSlot::SelectionBackground, (5, 6, 7))]);
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let _ = build_background_instances(
            &BackgroundFrame {
                shaped_lines: &[line],
                cell_width: 8,
                cell_height: 16,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden_cursor(),
                selection: None,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: Some((0, 0)),
                term_width_cols: 4,
                colors: &colors,
                screen_inversion: ScreenInversion::Normal,
            },
            &mut instances,
            &mut deco,
        );
        let base = rgba((5, 6, 7));
        assert_eq!(&deco[2..6], [base[0], base[1], base[2], 0.25].as_slice());
    }

    // -----------------------------------------------------------------------
    //  Push quad helper
    // -----------------------------------------------------------------------

    #[test]
    fn push_quad_produces_six_vertices() {
        let mut verts = Vec::new();
        push_quad(&mut verts, 0.0, 0.0, 10.0, 10.0, [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(verts.len(), VERTS_PER_QUAD * DECO_VERTEX_FLOATS);
    }

    #[test]
    fn quad_vertices_equals_what_push_quad_appends() {
        let color = [0.25, 0.5, 0.75, 0.5];
        let mut pushed = Vec::new();
        push_quad(&mut pushed, 1.0, 2.0, 30.0, 40.0, color);
        assert_eq!(
            quad_vertices(1.0, 2.0, 30.0, 40.0, color).as_slice(),
            pushed.as_slice()
        );
    }

    #[test]
    fn quad_bounds_round_trips_quad_vertices() {
        let color = [0.25, 0.5, 0.75, 0.5];
        let quad = quad_vertices(1.0, 2.0, 30.0, 40.0, color);
        assert_eq!(
            quad_bounds(&quad),
            QuadBounds {
                x0: 1.0,
                y0: 2.0,
                x1: 30.0,
                y1: 40.0,
                color,
            }
        );
    }

    #[test]
    fn push_quad_corner_positions() {
        let mut verts = Vec::new();
        push_quad(&mut verts, 5.0, 3.0, 15.0, 13.0, [0.0, 1.0, 0.0, 1.0]);

        // Vertex 0 (top-left): x=5, y=3
        assert!((verts[0] - 5.0).abs() < f32::EPSILON);
        assert!((verts[1] - 3.0).abs() < f32::EPSILON);

        // Vertex 1 (top-right): x=15, y=3
        assert!((verts[DECO_VERTEX_FLOATS] - 15.0).abs() < f32::EPSILON);
        assert!((verts[DECO_VERTEX_FLOATS + 1] - 3.0).abs() < f32::EPSILON);
    }

    // -----------------------------------------------------------------------
    //  Extract atlas rect
    // -----------------------------------------------------------------------

    #[test]
    fn extract_atlas_rect_correct_bytes() {
        // Build a 4×4 atlas with distinct pixel values per row.
        let size: u32 = 4;
        let mut pixels = vec![0u8; (size * size * 4) as usize];
        // Row 1 (y=1): fill with 0xFF.
        let row_start = (size * 4) as usize;
        pixels[row_start..row_start + (size * 4) as usize].fill(0xFF);

        let rect = super::super::super::atlas::DirtyRect {
            x: 0,
            y: 1,
            width: 4,
            height: 1,
        };
        let out = extract_atlas_rect(&pixels, size, &rect);
        assert_eq!(out.len(), 16);
        assert!(out.iter().all(|&b| b == 0xFF));
    }

    // -----------------------------------------------------------------------
    //  Blink helper
    // -----------------------------------------------------------------------

    #[test]
    fn blink_visible_steady_always_true() {
        for phase in [CursorBlinkPhase::On, CursorBlinkPhase::Off] {
            for style in [
                CursorVisualStyle::BlockCursorSteady,
                CursorVisualStyle::UnderlineCursorSteady,
                CursorVisualStyle::VerticalLineCursorSteady,
            ] {
                assert!(
                    cursor_blink_is_visible(&style, phase),
                    "{style:?} must be visible in {phase:?}"
                );
            }
        }
    }

    #[test]
    fn blink_visible_blinking_follows_phase() {
        for style in [
            CursorVisualStyle::BlockCursorBlink,
            CursorVisualStyle::UnderlineCursorBlink,
            CursorVisualStyle::VerticalLineCursorBlink,
        ] {
            assert!(cursor_blink_is_visible(&style, CursorBlinkPhase::On));
            assert!(!cursor_blink_is_visible(&style, CursorBlinkPhase::Off));
        }
    }

    #[test]
    fn blink_phase_from_blink_on_maps_both_values() {
        assert_eq!(CursorBlinkPhase::from_blink_on(true), CursorBlinkPhase::On);
        assert_eq!(
            CursorBlinkPhase::from_blink_on(false),
            CursorBlinkPhase::Off
        );
    }

    // -----------------------------------------------------------------------
    //  build_cursor_verts_only
    // -----------------------------------------------------------------------

    /// Test helper: wraps `build_cursor_verts_only` for a cursor at integer
    /// cell `cursor_pos` with `x_scale` 1.0. `show_cursor == false` maps to
    /// `CursorAppearance::Hidden`.
    #[allow(clippy::too_many_arguments)]
    fn cursor_verts_test(
        cell_width: u32,
        cell_height: u32,
        show_cursor: bool,
        cursor_blink_on: bool,
        cursor_pos: CursorPos,
        cursor_visual_style: &CursorVisualStyle,
        theme: &ThemePalette,
        cursor_color: freminal_common::colors::ColorSetting,
    ) -> Vec<f32> {
        let appearance = if show_cursor {
            CursorAppearance::Solid(cursor_visual_style.clone())
        } else {
            CursorAppearance::Hidden
        };
        let mut cursor = cursor_params(
            appearance,
            cursor_pos,
            CursorBlinkPhase::from_blink_on(cursor_blink_on),
        );
        cursor.color = cursor_f(theme, cursor_color);
        build_cursor_verts_only(cell_width, cell_height, &cursor)
    }

    /// When the cursor is hidden (`show_cursor = false`), the function must
    /// return an empty vec — no geometry at all.
    #[test]
    fn cursor_verts_only_hidden_returns_empty() {
        let verts = cursor_verts_test(
            8,
            16,
            false,
            true,
            CursorPos { x: 0, y: 0 },
            &CursorVisualStyle::BlockCursorSteady,
            &themes::CATPPUCCIN_MOCHA,
            freminal_common::colors::ColorSetting::Default,
        );
        assert!(verts.is_empty(), "hidden cursor should produce no verts");
    }

    /// A steady block cursor always produces exactly `CURSOR_QUAD_FLOATS` floats,
    /// regardless of the blink flag.
    #[test]
    fn cursor_verts_only_steady_block_always_visible() {
        for blink_on in [false, true] {
            let verts = cursor_verts_test(
                8,
                16,
                true,
                blink_on,
                CursorPos { x: 1, y: 2 },
                &CursorVisualStyle::BlockCursorSteady,
                &themes::CATPPUCCIN_MOCHA,
                freminal_common::colors::ColorSetting::Default,
            );
            assert_eq!(
                verts.len(),
                CURSOR_QUAD_FLOATS,
                "steady cursor must always produce one quad (blink_on={blink_on})"
            );
        }
    }

    /// A blinking cursor with `blink_on = false` must return empty verts.
    #[test]
    fn cursor_verts_only_blink_off_returns_empty() {
        let verts = cursor_verts_test(
            8,
            16,
            true,
            false,
            CursorPos { x: 0, y: 0 },
            &CursorVisualStyle::BlockCursorBlink,
            &themes::CATPPUCCIN_MOCHA,
            freminal_common::colors::ColorSetting::Default,
        );
        assert!(verts.is_empty(), "blink-off cursor should produce no verts");
    }

    /// Partial VBO update: `build_cursor_verts_only` produces exactly
    /// `CURSOR_QUAD_FLOATS` floats and they occupy the correct byte range.
    ///
    /// The test verifies that:
    ///   1. The cursor-only builder produces `CURSOR_QUAD_FLOATS` floats
    ///      (= `VERTS_PER_QUAD * DECO_VERTEX_FLOATS`).
    ///   2. Patching those floats into a pre-built deco VBO at the
    ///      recorded offset produces the expected combined buffer — only the
    ///      cursor region changes, all other floats are untouched.
    #[test]
    fn partial_vbo_update_only_modifies_cursor_region() {
        // Build the full deco VBO for one line + a cursor at (col=0, row=0).
        let line = make_line(3, 8.0, default_colors(), FontDecorationFlags::empty());
        let (_bg, full_deco) = bg_instances_test(
            std::slice::from_ref(&line),
            8,
            16,
            true,
            true, // cursor visible
            CursorPos { x: 0, y: 0 },
            &CursorVisualStyle::BlockCursorSteady,
        );

        // Record where the cursor quad starts (it is appended at the end).
        let cursor_float_offset = full_deco.len() - CURSOR_QUAD_FLOATS;
        let cursor_byte_offset = cursor_float_offset * std::mem::size_of::<f32>();

        // The pre-cursor portion must be unchanged — capture it before mutation.
        let pre_cursor = full_deco[..cursor_float_offset].to_vec();

        // Build cursor-only verts with blink_on=false using a *blinking* style.
        // BlockCursorSteady ignores blink_on (always visible); BlockCursorBlink
        // respects it, so blink_on=false correctly produces an empty vec.
        let cursor_off_verts = cursor_verts_test(
            8,
            16,
            true,
            false, // blink off → empty verts (only true for blinking style)
            CursorPos { x: 0, y: 0 },
            &CursorVisualStyle::BlockCursorBlink,
            &themes::CATPPUCCIN_MOCHA,
            freminal_common::colors::ColorSetting::Default,
        );

        // Simulate the partial-update patch: mutate full_deco in-place to
        // overwrite the cursor region (matches draw_with_cursor_only_update).
        let mut patched = full_deco;
        if cursor_off_verts.is_empty() {
            // Zero-fill the cursor region (matches what draw_with_cursor_only_update does).
            for f in &mut patched[cursor_float_offset..] {
                *f = 0.0;
            }
        } else {
            patched[cursor_float_offset..].copy_from_slice(&cursor_off_verts);
        }

        // Pre-cursor region must be bit-identical.
        assert_eq!(
            patched[..cursor_float_offset],
            pre_cursor[..],
            "partial update must not modify floats before the cursor quad offset              (byte_offset={cursor_byte_offset})"
        );

        // The cursor region must now be all zeros (blink-off patch).
        assert!(
            patched[cursor_float_offset..].iter().all(|&f| f == 0.0),
            "cursor region must be zeroed after blink-off patch"
        );
    }

    /// Regression: a full rebuild that happens to run during
    /// the cursor's blink-*off* phase (a blinking cursor style, not steady)
    /// must report a zero-length cursor range and must NOT reserve
    /// `CURSOR_QUAD_FLOATS` tail floats for a cursor quad that was never
    /// actually pushed.
    ///
    /// Before the fix, callers computed the cursor's tail offset from
    /// `show_cursor` alone (ignoring blink phase), so this exact scenario —
    /// `show_cursor: true`, a blinking style, `cursor_blink_on: false` —
    /// caused the caller to believe a cursor quad occupied the last
    /// `CURSOR_QUAD_FLOATS` floats of `deco_verts` when in fact NO cursor
    /// quad was appended at all, and those floats actually belonged to the
    /// bottom-most (here: only) selection highlight quad. A later cursor-only
    /// frame, when blink flipped back on, would then overwrite that
    /// mis-identified region — clobbering the selection quad with the
    /// cursor's own geometry and color instead of the cursor's absent quad.
    #[test]
    fn full_rebuild_during_blink_off_does_not_append_cursor_quad_over_selection() {
        let line = make_line(3, 8.0, default_colors(), FontDecorationFlags::empty());
        let mut instances = Vec::new();
        let mut deco = Vec::new();

        // The cursor is structurally supposed to show (a solid appearance),
        // but this frame lands on the blink-off half of the cycle, and the
        // style is a *blinking* one, so blink phase matters (a steady style
        // would ignore the phase entirely).
        let cursor = cursor_params(
            CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink),
            CursorPos { x: 0, y: 0 },
            CursorBlinkPhase::Off,
        );
        let cursor_range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: std::slice::from_ref(&line),
                cell_width: 8,
                cell_height: 16,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &cursor,
                // A single-row selection spanning the whole shaped line.
                selection: Some((0, 0, 2, 0)),
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols: 0,
                colors: &mocha_colors(),
                screen_inversion: ScreenInversion::Normal,
            },
            &mut instances,
            &mut deco,
        );

        assert_eq!(
            cursor_range.len, 0,
            "blink-off phase with a blinking cursor style must not append a cursor quad"
        );
        assert_eq!(
            deco.len(),
            CURSOR_QUAD_FLOATS,
            "deco_verts should contain exactly the one selection quad — no reserved \
             cursor tail floats — since no cursor quad was actually appended"
        );
        // The one quad present must be the selection's color, not the
        // cursor's — i.e. every float in deco_verts genuinely belongs to the
        // selection quad, confirming there is no separate reserved cursor
        // region hiding at the tail.
        let expected_color = selection_bg_f(&mocha_colors());
        // Layout: vertex 0 = (x, y, r, g, b, a) — color starts at index 2.
        let actual_color = [deco[2], deco[3], deco[4], deco[5]];
        assert!(
            actual_color
                .iter()
                .zip(expected_color.iter())
                .all(|(a, b)| (a - b).abs() < f32::EPSILON),
            "the sole quad in deco_verts must be the selection highlight, not a cursor quad: \
             got {actual_color:?}, expected {expected_color:?}"
        );
    }

    // -----------------------------------------------------------------------
    //  Cursor appearance geometry
    // -----------------------------------------------------------------------

    /// Fractional-position params used by the pinned-geometry tests: cell
    /// `(2.3, 3.7)` (mid-trail), theme color, caller-chosen scale.
    fn fractional_params(
        appearance: CursorAppearance,
        x_scale: f32,
        blink_on: CursorBlinkPhase,
    ) -> CursorDrawParams {
        CursorDrawParams {
            appearance,
            col: 2.3,
            row: 3.7,
            color: cursor_f(
                &themes::CATPPUCCIN_MOCHA,
                freminal_common::colors::ColorSetting::Default,
            ),
            x_scale,
            blink_on,
            block: None,
            extras: Vec::new(),
        }
    }

    /// Split a vertex buffer into `(x0, y0, x1, y1)` rectangles, one per
    /// quad, using the documented `push_quad` vertex order (vertex 0 is the
    /// top-left corner, vertex 1 the top-right, vertex 2 the bottom-left,
    /// vertex 4 the bottom-right).
    fn quad_rects(verts: &[f32]) -> Vec<(f32, f32, f32, f32)> {
        let (quads, rest) = verts.as_chunks::<CURSOR_QUAD_FLOATS>();
        assert_eq!(rest.len(), 0, "whole quads only");
        quads
            .iter()
            .map(|q| {
                (
                    q[0],
                    q[1],
                    q[DECO_VERTEX_FLOATS],
                    q[4 * DECO_VERTEX_FLOATS + 1],
                )
            })
            .collect()
    }

    fn rects_overlap(a: (f32, f32, f32, f32), b: (f32, f32, f32, f32)) -> bool {
        a.0 < b.2 && b.0 < a.2 && a.1 < b.3 && b.1 < a.3
    }

    /// `Solid` output must be bit-for-bit what the earlier builders produced.
    ///
    /// The expected `[x0, y0, x1, y1]` bit patterns were captured from
    /// `build_cursor_verts_only` BEFORE the refactor (8x16 cells, cursor at
    /// cell `(2.3, 3.7)` computed as `col * cell_w * scale` /
    /// `row * cell_h`, blink on, `CATPPUCCIN_MOCHA`, no color override).
    #[test]
    fn solid_output_is_bit_identical_to_pre_refactor_capture() {
        let cases: [(f32, CursorVisualStyle, [u32; 4]); 12] = [
            (
                1.0,
                CursorVisualStyle::BlockCursorBlink,
                [0x4193_3333, 0x426C_CCCD, 0x41D3_3333, 0x4296_6666],
            ),
            (
                1.0,
                CursorVisualStyle::BlockCursorSteady,
                [0x4193_3333, 0x426C_CCCD, 0x41D3_3333, 0x4296_6666],
            ),
            (
                1.0,
                CursorVisualStyle::UnderlineCursorBlink,
                [0x4193_3333, 0x4292_6666, 0x41D3_3333, 0x4296_6666],
            ),
            (
                1.0,
                CursorVisualStyle::UnderlineCursorSteady,
                [0x4193_3333, 0x4292_6666, 0x41D3_3333, 0x4296_6666],
            ),
            (
                1.0,
                CursorVisualStyle::VerticalLineCursorBlink,
                [0x4193_3333, 0x426C_CCCD, 0x419B_3333, 0x4296_6666],
            ),
            (
                1.0,
                CursorVisualStyle::VerticalLineCursorSteady,
                [0x4193_3333, 0x426C_CCCD, 0x419B_3333, 0x4296_6666],
            ),
            (
                2.0,
                CursorVisualStyle::BlockCursorBlink,
                [0x4213_3333, 0x426C_CCCD, 0x4253_3333, 0x4296_6666],
            ),
            (
                2.0,
                CursorVisualStyle::BlockCursorSteady,
                [0x4213_3333, 0x426C_CCCD, 0x4253_3333, 0x4296_6666],
            ),
            (
                2.0,
                CursorVisualStyle::UnderlineCursorBlink,
                [0x4213_3333, 0x4292_6666, 0x4253_3333, 0x4296_6666],
            ),
            (
                2.0,
                CursorVisualStyle::UnderlineCursorSteady,
                [0x4213_3333, 0x4292_6666, 0x4253_3333, 0x4296_6666],
            ),
            (
                2.0,
                CursorVisualStyle::VerticalLineCursorBlink,
                [0x4213_3333, 0x426C_CCCD, 0x4219_9999, 0x4296_6666],
            ),
            (
                2.0,
                CursorVisualStyle::VerticalLineCursorSteady,
                [0x4213_3333, 0x426C_CCCD, 0x4219_9999, 0x4296_6666],
            ),
        ];
        let color = cursor_f(
            &themes::CATPPUCCIN_MOCHA,
            freminal_common::colors::ColorSetting::Default,
        );

        for (scale, style, bits) in cases {
            let [x0, y0, x1, y1] = bits.map(f32::from_bits);
            let [r, g, b, a] = color;
            // Independently spelled-out vertex layout (two triangles).
            let expected = [
                x0, y0, r, g, b, a, x1, y0, r, g, b, a, x0, y1, r, g, b, a, x1, y0, r, g, b, a, x1,
                y1, r, g, b, a, x0, y1, r, g, b, a,
            ];
            let params = fractional_params(
                CursorAppearance::Solid(style.clone()),
                scale,
                CursorBlinkPhase::On,
            );
            let actual = build_cursor_verts_only(8, 16, &params);
            let actual_bits: Vec<u32> = actual.iter().map(|f| f.to_bits()).collect();
            let expected_bits: Vec<u32> = expected.iter().map(|f| f.to_bits()).collect();
            assert_eq!(
                actual_bits, expected_bits,
                "{style:?} at x_scale {scale} drifted from the pre-refactor output"
            );
        }
    }

    /// `pixel_origin` is `(col * cell_w * x_scale, row * cell_h)`, written out
    /// independently here, and the cursor geometry is anchored on exactly it:
    /// a block cursor's top-left vertex IS the origin. The damage path derives
    /// its rect from the same call, so the two cannot disagree.
    #[test]
    fn pixel_origin_is_the_block_cursors_top_left_and_scales_x_only() {
        for scale in [1.0_f32, 2.0] {
            let params = fractional_params(
                CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
                scale,
                CursorBlinkPhase::On,
            );
            let (ox, oy) = params.pixel_origin(8, 16);
            assert_eq!(ox.to_bits(), (2.3_f32 * 8.0 * scale).to_bits());
            assert_eq!(oy.to_bits(), (3.7_f32 * 16.0).to_bits());

            let verts = build_cursor_verts_only(8, 16, &params);
            let rects = quad_rects(&verts);
            assert_eq!(rects.len(), 1);
            assert_eq!(rects[0].0.to_bits(), ox.to_bits(), "x at scale {scale}");
            assert_eq!(rects[0].1.to_bits(), oy.to_bits(), "y at scale {scale}");
        }
    }

    #[test]
    fn pixel_origin_is_independent_of_appearance_and_blink_phase() {
        let shown = fractional_params(
            CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink),
            1.0,
            CursorBlinkPhase::On,
        );
        let hidden = fractional_params(CursorAppearance::Hidden, 1.0, CursorBlinkPhase::Off);
        assert_eq!(shown.pixel_origin(9, 18), hidden.pixel_origin(9, 18));
    }

    #[test]
    fn hidden_emits_nothing() {
        for phase in [CursorBlinkPhase::On, CursorBlinkPhase::Off] {
            let params = fractional_params(CursorAppearance::Hidden, 1.0, phase);
            assert!(
                build_cursor_verts_only(8, 16, &params).is_empty(),
                "Hidden must emit no verts ({phase:?})"
            );
            let mut out = vec![7.0];
            push_cursor_quads(&params, 8, 16, &mut out);
            assert_eq!(out, vec![7.0], "Hidden must not touch the buffer");
        }
    }

    /// Hollow draws four quads that tile the border exactly: no pair
    /// overlaps and their areas sum to `outer - interior`.
    #[test]
    fn hollow_emits_four_non_overlapping_quads() {
        // (cell_w, cell_h, x_scale, expected thickness)
        for (cell_w, cell_h, scale, t) in [
            (8_u32, 16_u32, 1.0_f32, 1.0_f32), // 0.8 -> max 1.0
            (8, 16, 2.0, 2.0),                 // drawn width 16 -> 1.6 -> 2
            (20, 40, 1.0, 2.0),                // 2.0
            (30, 40, 1.0, 3.0),                // 3.0
        ] {
            // Integer origin so the area sum is exact.
            let params = CursorDrawParams {
                appearance: CursorAppearance::Hollow,
                col: 1.0,
                row: 2.0,
                color: [0.1, 0.2, 0.3, 1.0],
                x_scale: scale,
                blink_on: CursorBlinkPhase::On,
                block: None,
                extras: Vec::new(),
            };
            let verts = build_cursor_verts_only(cell_w, cell_h, &params);
            assert_eq!(verts.len(), 4 * CURSOR_QUAD_FLOATS);

            let rects = quad_rects(&verts);
            assert_eq!(rects.len(), 4);
            for (i, a) in rects.iter().enumerate() {
                for b in &rects[i + 1..] {
                    assert!(
                        !rects_overlap(*a, *b),
                        "hollow quads overlap: {a:?} vs {b:?} (cell {cell_w}x{cell_h} x{scale})"
                    );
                }
            }

            let w = gl_f32_u32(cell_w) * scale;
            let h = gl_f32_u32(cell_h);
            let area: f32 = rects.iter().map(|r| (r.2 - r.0) * (r.3 - r.1)).sum();
            let interior = 2.0_f32.mul_add(-t, w) * 2.0_f32.mul_add(-t, h);
            let expected_area = w.mul_add(h, -interior);
            assert!(
                (area - expected_area).abs() < 1e-3,
                "border area {area} != {expected_area} (thickness {t}, cell {cell_w}x{cell_h} x{scale})"
            );

            // Every quad stays inside the cell.
            // Origin is (col 1.0 * cell_w * scale, row 2.0 * cell_h).
            let (ox, oy) = (w, 2.0 * h);
            for r in &rects {
                assert!(r.0 >= ox && r.2 <= ox + w && r.1 >= oy && r.3 <= oy + h);
            }
            // Top quad is `t` tall and spans the full width.
            assert!(((rects[0].3 - rects[0].1) - t).abs() < 1e-4);
            assert!(((rects[0].2 - rects[0].0) - w).abs() < 1e-4);
        }
    }

    #[test]
    fn hollow_ignores_blink_phase() {
        let on = build_cursor_verts_only(
            8,
            16,
            &fractional_params(CursorAppearance::Hollow, 1.0, CursorBlinkPhase::On),
        );
        let off = build_cursor_verts_only(
            8,
            16,
            &fractional_params(CursorAppearance::Hollow, 1.0, CursorBlinkPhase::Off),
        );
        assert_eq!(on.len(), 4 * CURSOR_QUAD_FLOATS);
        assert_eq!(on, off, "hollow cursor is steady");
    }

    /// A cell too small to have an interior falls back to one filled quad.
    #[test]
    fn hollow_tiny_cell_degrades_to_single_filled_quad() {
        // 2x2: t = 1, 2t >= 2 on both axes. 8x2: width is fine, height is not.
        // 2x16: height is fine, width is not.
        for (cell_w, cell_h) in [(2_u32, 2_u32), (8, 2), (2, 16)] {
            let params = CursorDrawParams {
                appearance: CursorAppearance::Hollow,
                col: 1.0,
                row: 1.0,
                color: [1.0, 0.0, 0.0, 1.0],
                x_scale: 1.0,
                blink_on: CursorBlinkPhase::On,
                block: None,
                extras: Vec::new(),
            };
            let verts = build_cursor_verts_only(cell_w, cell_h, &params);
            assert_eq!(
                verts.len(),
                CURSOR_QUAD_FLOATS,
                "{cell_w}x{cell_h} cell must degrade to one quad"
            );
            let rects = quad_rects(&verts);
            let w = gl_f32_u32(cell_w);
            let h = gl_f32_u32(cell_h);
            assert_eq!(rects[0], (w, h, w + w, h + h), "quad must cover the cell");
        }
    }

    /// The full-rebuild builder and the cursor-only builder emit identical
    /// cursor floats for identical params, for every appearance.
    #[test]
    fn background_and_cursor_only_builders_agree_for_all_appearances() {
        let mut appearances = vec![CursorAppearance::Hidden, CursorAppearance::Hollow];
        for style in [
            CursorVisualStyle::BlockCursorBlink,
            CursorVisualStyle::BlockCursorSteady,
            CursorVisualStyle::UnderlineCursorBlink,
            CursorVisualStyle::UnderlineCursorSteady,
            CursorVisualStyle::VerticalLineCursorBlink,
            CursorVisualStyle::VerticalLineCursorSteady,
        ] {
            appearances.push(CursorAppearance::Solid(style));
        }

        for appearance in appearances {
            for phase in [CursorBlinkPhase::On, CursorBlinkPhase::Off] {
                for scale in [1.0_f32, 2.0] {
                    let params = fractional_params(appearance.clone(), scale, phase);
                    let only = build_cursor_verts_only(8, 16, &params);

                    let mut instances = Vec::new();
                    let mut deco = Vec::new();
                    let range = build_background_instances(
                        &BackgroundFrame {
                            shaped_lines: &[],
                            cell_width: 8,
                            cell_height: 16,
                            ascent: 14.0,
                            underline_offset: 13.0,
                            strikeout_offset: 8.0,
                            stroke_size: 1.0,
                            cursor: &params,
                            selection: None,
                            selection_shape: SelectionShape::Linear,
                            selected_blocks: &[],
                            match_highlights: &[],
                            command_block_hover_rows: None,
                            term_width_cols: 0,
                            colors: &mocha_colors(),
                            screen_inversion: ScreenInversion::Normal,
                        },
                        &mut instances,
                        &mut deco,
                    );

                    let label = format!("{appearance:?} {phase:?} x{scale}");
                    let a: Vec<u32> = deco.iter().map(|f| f.to_bits()).collect();
                    let b: Vec<u32> = only.iter().map(|f| f.to_bits()).collect();
                    assert_eq!(a, b, "builders disagree for {label}");
                    assert_eq!(
                        range,
                        CursorVertRange {
                            start: 0,
                            len: only.len()
                        }
                    );
                }
            }
        }
    }

    /// The colour floats of quad `index` of a cursor buffer (its first
    /// vertex's `r, g, b, a`).
    fn quad_color(verts: &[f32], index: usize) -> [f32; 4] {
        let at = index * CURSOR_QUAD_FLOATS + 2;
        [verts[at], verts[at + 1], verts[at + 2], verts[at + 3]]
    }

    /// An extra run of `cells` cells at the integer cell `(col, row)`.
    fn extra_run(
        appearance: CursorAppearance,
        (col, row): (f32, f32),
        cells: usize,
        color: [f32; 4],
    ) -> ExtraCursorDraw {
        ExtraCursorDraw {
            appearance,
            row,
            col,
            cells,
            color,
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
        }
    }

    const EXTRA_RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

    /// The main cursor, steady block at the cell origin of `(2, 3)`.
    fn main_block() -> CursorDrawParams {
        CursorDrawParams {
            appearance: CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            col: 2.0,
            row: 3.0,
            color: [0.0, 0.0, 1.0, 1.0],
            x_scale: 1.0,
            blink_on: CursorBlinkPhase::On,
            block: None,
            extras: Vec::new(),
        }
    }

    /// Each shape of extra puts its own quad on every cell of its run, after
    /// the main cursor's, in the extra's colour; a hollow one puts four.
    #[test]
    fn extras_draw_their_shape_on_every_cell_after_the_main_cursor() {
        // Cell 8x16: bar_w = max(0.8, 1.0) = 1.0, bar_h = max(1.6, 2.0) = 2.0.
        let cases = [
            (
                CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
                1,
                [
                    (40.0, 16.0, 48.0, 32.0),
                    (48.0, 16.0, 56.0, 32.0),
                    (56.0, 16.0, 64.0, 32.0),
                ],
            ),
            (
                CursorAppearance::Solid(CursorVisualStyle::VerticalLineCursorSteady),
                1,
                [
                    (40.0, 16.0, 41.0, 32.0),
                    (48.0, 16.0, 49.0, 32.0),
                    (56.0, 16.0, 57.0, 32.0),
                ],
            ),
            (
                CursorAppearance::Solid(CursorVisualStyle::UnderlineCursorSteady),
                1,
                [
                    (40.0, 30.0, 48.0, 32.0),
                    (48.0, 30.0, 56.0, 32.0),
                    (56.0, 30.0, 64.0, 32.0),
                ],
            ),
        ];
        for (appearance, quads_per_cell, expected) in cases {
            let mut params = main_block();
            params.extras = vec![extra_run(appearance.clone(), (5.0, 1.0), 3, EXTRA_RED)];
            let verts = build_cursor_verts_only(8, 16, &params);
            let rects = quad_rects(&verts);

            assert_eq!(rects.len(), 1 + 3 * quads_per_cell, "{appearance:?}");
            // The main cursor comes first, in its own colour.
            assert_eq!(rects[0], (16.0, 48.0, 24.0, 64.0), "{appearance:?}");
            assert_eq!(quad_color(&verts, 0), [0.0, 0.0, 1.0, 1.0]);
            for (cell, want) in expected.iter().enumerate() {
                assert_eq!(rects[1 + cell], *want, "{appearance:?} cell {cell}");
                assert_eq!(quad_color(&verts, 1 + cell), EXTRA_RED);
            }
        }

        let mut params = main_block();
        params.extras = vec![extra_run(
            CursorAppearance::Hollow,
            (5.0, 1.0),
            2,
            EXTRA_RED,
        )];
        let verts = build_cursor_verts_only(8, 16, &params);
        assert_eq!(
            verts.len(),
            CURSOR_QUAD_FLOATS + 2 * 4 * CURSOR_QUAD_FLOATS,
            "a hollow extra is four quads per cell"
        );
        let rects = quad_rects(&verts);
        // Every hollow quad stays inside its own cell, cell by cell.
        for (cell, quads) in rects[1..].chunks(4).enumerate() {
            let left = 8.0f32.mul_add(f32::from(u8::try_from(cell).unwrap_or(0)), 40.0);
            for r in quads {
                assert!(r.0 >= left && r.2 <= left + 8.0 && r.1 >= 16.0 && r.3 <= 32.0);
            }
        }
    }

    /// A solid blinking extra is gated by the blink phase its run carries, a
    /// steady or hollow one never is.
    #[test]
    fn a_blink_off_phase_hides_solid_blinking_extras_only() {
        let draws = |appearance: CursorAppearance, phase| {
            let mut params = main_block();
            params.appearance = CursorAppearance::Hidden;
            let mut run = extra_run(appearance, (5.0, 1.0), 2, EXTRA_RED);
            run.blink_on = phase;
            params.extras = vec![run];
            build_cursor_verts_only(8, 16, &params).len()
        };
        let blinking = CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink);
        assert_eq!(
            draws(blinking.clone(), CursorBlinkPhase::On),
            2 * CURSOR_QUAD_FLOATS
        );
        assert_eq!(draws(blinking, CursorBlinkPhase::Off), 0);
        let steady = CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady);
        assert_eq!(draws(steady, CursorBlinkPhase::Off), 2 * CURSOR_QUAD_FLOATS);
        assert_eq!(
            draws(CursorAppearance::Hollow, CursorBlinkPhase::Off),
            2 * 4 * CURSOR_QUAD_FLOATS
        );
        assert_eq!(draws(CursorAppearance::Hidden, CursorBlinkPhase::On), 0);
    }

    /// A hidden main cursor does not hide the extras.
    #[test]
    fn extras_draw_while_the_main_cursor_is_hidden() {
        let mut params = main_block();
        params.appearance = CursorAppearance::Hidden;
        params.extras = vec![extra_run(
            CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            (0.0, 0.0),
            1,
            EXTRA_RED,
        )];
        let verts = build_cursor_verts_only(8, 16, &params);
        assert_eq!(quad_rects(&verts), vec![(0.0, 0.0, 8.0, 16.0)]);
    }

    /// On a double-width row an extra's cells are twice as wide and start at
    /// twice the column offset, as the main cursor's do.
    #[test]
    fn extras_on_a_double_width_row_use_that_rows_x_scale() {
        let mut params = main_block();
        params.appearance = CursorAppearance::Hidden;
        let mut run = extra_run(
            CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
            (3.0, 2.0),
            2,
            EXTRA_RED,
        );
        run.x_scale = 2.0;
        params.extras = vec![run];
        let rects = quad_rects(&build_cursor_verts_only(8, 16, &params));
        assert_eq!(
            rects,
            vec![(48.0, 32.0, 64.0, 48.0), (64.0, 32.0, 80.0, 48.0)]
        );
    }

    /// `pixel_extent` is where the first cell is drawn and how wide the run
    /// is: the damage rect is derived from it.
    #[test]
    fn an_extra_runs_pixel_extent_matches_the_quads_it_draws() {
        for scale in [1.0_f32, 2.0] {
            let mut run = extra_run(
                CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
                (4.0, 6.0),
                3,
                EXTRA_RED,
            );
            run.x_scale = scale;
            let (x, y, width) = run.pixel_extent(8, 16);
            let mut params = main_block();
            params.appearance = CursorAppearance::Hidden;
            params.extras = vec![run];
            let rects = quad_rects(&build_cursor_verts_only(8, 16, &params));
            assert_eq!(rects.len(), 3);
            assert_eq!(rects[0].0.to_bits(), x.to_bits(), "x at scale {scale}");
            assert_eq!(rects[0].1.to_bits(), y.to_bits(), "y at scale {scale}");
            assert_eq!(rects[2].2.to_bits(), (x + width).to_bits(), "right edge");
        }
    }

    /// With no extras the output is the main cursor's alone, byte for byte,
    /// and adding extras only appends.
    #[test]
    fn extras_only_append_to_the_main_cursors_output() {
        let alone = build_cursor_verts_only(8, 16, &main_block());
        let mut params = main_block();
        params.extras = vec![extra_run(
            CursorAppearance::Hollow,
            (9.0, 9.0),
            2,
            EXTRA_RED,
        )];
        let with = build_cursor_verts_only(8, 16, &params);
        assert!(with.len() > alone.len());
        let a: Vec<u32> = alone.iter().map(|f| f.to_bits()).collect();
        let b: Vec<u32> = with[..alone.len()].iter().map(|f| f.to_bits()).collect();
        assert_eq!(a, b, "the main cursor's floats are untouched");
    }

    /// The full-rebuild and cursor-only builders agree with extras present,
    /// and the range they report covers the main cursor and every extra.
    #[test]
    fn builders_agree_and_the_range_covers_the_extras() {
        let line = make_line(3, 8.0, default_colors(), FontDecorationFlags::empty());
        for appearance in [
            CursorAppearance::Hidden,
            CursorAppearance::Hollow,
            CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
        ] {
            let mut params = fractional_params(appearance.clone(), 1.0, CursorBlinkPhase::On);
            params.extras = vec![
                extra_run(
                    CursorAppearance::Solid(CursorVisualStyle::UnderlineCursorSteady),
                    (1.0, 1.0),
                    4,
                    EXTRA_RED,
                ),
                extra_run(
                    CursorAppearance::Hollow,
                    (0.0, 5.0),
                    2,
                    [0.0, 1.0, 0.0, 1.0],
                ),
            ];
            let only = build_cursor_verts_only(8, 16, &params);

            let mut instances = Vec::new();
            let mut deco = Vec::new();
            let range = build_background_instances(
                &BackgroundFrame {
                    shaped_lines: std::slice::from_ref(&line),
                    cell_width: 8,
                    cell_height: 16,
                    ascent: 14.0,
                    underline_offset: 13.0,
                    strikeout_offset: 8.0,
                    stroke_size: 1.0,
                    cursor: &params,
                    selection: Some((0, 0, 2, 0)),
                    selection_shape: SelectionShape::Linear,
                    selected_blocks: &[],
                    match_highlights: &[],
                    command_block_hover_rows: None,
                    term_width_cols: 0,
                    colors: &mocha_colors(),
                    screen_inversion: ScreenInversion::Normal,
                },
                &mut instances,
                &mut deco,
            );

            assert_eq!(range.start, CURSOR_QUAD_FLOATS, "after the selection quad");
            assert_eq!(range.len, only.len(), "{appearance:?}");
            assert_eq!(range.start + range.len, deco.len());
            let a: Vec<u32> = deco[range.start..].iter().map(|f| f.to_bits()).collect();
            let b: Vec<u32> = only.iter().map(|f| f.to_bits()).collect();
            assert_eq!(a, b, "builders disagree for {appearance:?}");
        }
    }

    /// `CursorVertRange` locates the cursor floats exactly, including after
    /// other (selection) quads, for every appearance.
    #[test]
    fn cursor_vert_range_is_exact_for_all_appearances() {
        let line = make_line(3, 8.0, default_colors(), FontDecorationFlags::empty());
        let build = |cursor: &CursorDrawParams| {
            let mut instances = Vec::new();
            let mut deco = Vec::new();
            let range = build_background_instances(
                &BackgroundFrame {
                    shaped_lines: std::slice::from_ref(&line),
                    cell_width: 8,
                    cell_height: 16,
                    ascent: 14.0,
                    underline_offset: 13.0,
                    strikeout_offset: 8.0,
                    stroke_size: 1.0,
                    cursor,
                    selection: Some((0, 0, 2, 0)),
                    selection_shape: SelectionShape::Linear,
                    selected_blocks: &[],
                    match_highlights: &[],
                    command_block_hover_rows: None,
                    term_width_cols: 0,
                    colors: &mocha_colors(),
                    screen_inversion: ScreenInversion::Normal,
                },
                &mut instances,
                &mut deco,
            );
            (range, deco)
        };

        // Baseline: the non-cursor floats (one selection quad).
        let (hidden_range, prefix) = build(&fractional_params(
            CursorAppearance::Hidden,
            1.0,
            CursorBlinkPhase::On,
        ));
        assert_eq!(prefix.len(), CURSOR_QUAD_FLOATS);
        assert_eq!(
            hidden_range,
            CursorVertRange {
                start: prefix.len(),
                len: 0
            }
        );

        let cases = [
            (
                CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
                CursorBlinkPhase::Off,
                CURSOR_QUAD_FLOATS,
            ),
            (
                CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink),
                CursorBlinkPhase::On,
                CURSOR_QUAD_FLOATS,
            ),
            (
                CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink),
                CursorBlinkPhase::Off,
                0,
            ),
            (
                CursorAppearance::Hollow,
                CursorBlinkPhase::Off,
                4 * CURSOR_QUAD_FLOATS,
            ),
        ];
        for (appearance, phase, expected_len) in cases {
            let params = fractional_params(appearance.clone(), 1.0, phase);
            let (range, deco) = build(&params);
            assert_eq!(
                range,
                CursorVertRange {
                    start: prefix.len(),
                    len: expected_len
                },
                "{appearance:?} {phase:?}"
            );
            assert_eq!(deco.len(), range.start + range.len);
            assert_eq!(deco[..range.start], prefix[..], "prefix must be untouched");
            assert_eq!(
                deco[range.start..],
                build_cursor_verts_only(8, 16, &params)[..],
                "range must contain exactly the cursor-only floats"
            );
        }
    }

    // -----------------------------------------------------------------------
    //  is_cell_selected tests
    // -----------------------------------------------------------------------

    #[test]
    fn is_cell_selected_no_selection() {
        // No selection → always false.
        assert!(!is_cell_selected(0, 0, None, SelectionShape::Linear));
        assert!(!is_cell_selected(5, 5, None, SelectionShape::Block));
    }

    #[test]
    fn is_cell_selected_linear_single_row() {
        // Linear selection on row 2, cols 3..=6.
        let sel = Some((3, 2, 6, 2));
        assert!(is_cell_selected(2, 3, sel, SelectionShape::Linear));
        assert!(is_cell_selected(2, 5, sel, SelectionShape::Linear));
        assert!(is_cell_selected(2, 6, sel, SelectionShape::Linear));
        assert!(!is_cell_selected(2, 2, sel, SelectionShape::Linear));
        assert!(!is_cell_selected(2, 7, sel, SelectionShape::Linear));
        assert!(!is_cell_selected(1, 4, sel, SelectionShape::Linear));
        assert!(!is_cell_selected(3, 4, sel, SelectionShape::Linear));
    }

    #[test]
    fn is_cell_selected_linear_multirow() {
        // Linear selection: start row 1 col 3, end row 3 col 5.
        let sel = Some((3, 1, 5, 3));
        // Start row: only cols >= 3 are selected.
        assert!(is_cell_selected(1, 3, sel, SelectionShape::Linear));
        assert!(is_cell_selected(1, 9, sel, SelectionShape::Linear));
        assert!(!is_cell_selected(1, 2, sel, SelectionShape::Linear));
        // Middle row: entire row is selected.
        assert!(is_cell_selected(2, 0, sel, SelectionShape::Linear));
        assert!(is_cell_selected(2, 99, sel, SelectionShape::Linear));
        // End row: only cols <= 5 are selected.
        assert!(is_cell_selected(3, 0, sel, SelectionShape::Linear));
        assert!(is_cell_selected(3, 5, sel, SelectionShape::Linear));
        assert!(!is_cell_selected(3, 6, sel, SelectionShape::Linear));
        // Row outside range.
        assert!(!is_cell_selected(0, 0, sel, SelectionShape::Linear));
        assert!(!is_cell_selected(4, 0, sel, SelectionShape::Linear));
    }

    #[test]
    fn is_cell_selected_block_same_cols_every_row() {
        // Block selection: rows 1..=3, cols 2..=5.
        let sel = Some((2, 1, 5, 3));
        for row in 1..=3_usize {
            assert!(
                is_cell_selected(row, 2, sel, SelectionShape::Block),
                "row {row} col 2"
            );
            assert!(
                is_cell_selected(row, 4, sel, SelectionShape::Block),
                "row {row} col 4"
            );
            assert!(
                is_cell_selected(row, 5, sel, SelectionShape::Block),
                "row {row} col 5"
            );
            assert!(
                !is_cell_selected(row, 1, sel, SelectionShape::Block),
                "row {row} col 1"
            );
            assert!(
                !is_cell_selected(row, 6, sel, SelectionShape::Block),
                "row {row} col 6"
            );
        }
        // Row outside range is never selected.
        assert!(!is_cell_selected(0, 3, sel, SelectionShape::Block));
        assert!(!is_cell_selected(4, 3, sel, SelectionShape::Block));
    }

    #[test]
    fn is_cell_selected_block_reversed_cols() {
        // Block selection dragged right-to-left: start_col > end_col.
        let sel = Some((7, 0, 3, 2)); // cols 7 to 3 → col_min=3, col_max=7
        for row in 0..=2_usize {
            assert!(is_cell_selected(row, 3, sel, SelectionShape::Block));
            assert!(is_cell_selected(row, 5, sel, SelectionShape::Block));
            assert!(is_cell_selected(row, 7, sel, SelectionShape::Block));
            assert!(!is_cell_selected(row, 2, sel, SelectionShape::Block));
            assert!(!is_cell_selected(row, 8, sel, SelectionShape::Block));
        }
    }

    #[test]
    fn is_cell_selected_block_single_row() {
        // Block mode on a single row: column bounds apply like any row.
        let sel = Some((2, 4, 5, 4)); // row 4, cols 2..=5
        assert!(is_cell_selected(4, 2, sel, SelectionShape::Block));
        assert!(is_cell_selected(4, 5, sel, SelectionShape::Block));
        assert!(!is_cell_selected(4, 1, sel, SelectionShape::Block));
        assert!(!is_cell_selected(4, 6, sel, SelectionShape::Block));
        assert!(!is_cell_selected(3, 3, sel, SelectionShape::Block));
    }

    #[test]
    fn is_cell_selected_block_middle_rows_respect_col_bounds() {
        // In LINEAR mode, middle rows (between start and end) are fully selected.
        // In BLOCK mode, middle rows respect the column bounds just like edge rows.
        let sel = Some((3, 0, 5, 2));
        // Linear: middle row 1, col 0 → selected (full row).
        assert!(is_cell_selected(1, 0, sel, SelectionShape::Linear));
        // Block: middle row 1, col 0 → NOT selected (col 0 < col_min=3).
        assert!(!is_cell_selected(1, 0, sel, SelectionShape::Block));
        // Block: middle row 1, col 4 → selected.
        assert!(is_cell_selected(1, 4, sel, SelectionShape::Block));
    }

    // -----------------------------------------------------------------------
    //  Text sizing blocks selected whole
    // -----------------------------------------------------------------------

    /// The slices of a block two rows tall and three columns wide at columns
    /// 2 to 4 of the logical rows 10 and 11.
    fn block_spans() -> Vec<freminal_common::buffer_states::multicell_span::MulticellSpan> {
        use freminal_common::buffer_states::{
            multicell_span::MulticellSpan,
            row_number::RowNumber,
            tchar::TChar,
            text_sizing::{TextScale, TextSizing},
        };
        (0..2_u8)
            .map(|dy| MulticellSpan {
                row: RowNumber::new(10 + u64::from(dy)),
                col: 2,
                columns: 3,
                dy,
                sizing: TextSizing {
                    scale: TextScale::clamped(2),
                    ..TextSizing::default()
                },
                text: TChar::Ascii(b'x'),
            })
            .collect()
    }

    /// The slices a selection covers, with the window starting at row 10.
    fn blocks_for(
        selection: Option<(usize, usize, usize, usize)>,
        shape: SelectionShape,
    ) -> Vec<SelectedBlockRow> {
        selected_block_rows(
            &block_spans(),
            freminal_common::buffer_states::row_number::RowNumber::new(10),
            selection,
            shape,
            Some,
        )
    }

    /// The selection quads `build_background_instances` draws for three empty
    /// rows with `selection`, `shape` and the blocks it covers.
    fn selection_quads(
        selection: Option<(usize, usize, usize, usize)>,
        shape: SelectionShape,
        blocks: &[SelectedBlockRow],
    ) -> Vec<[f32; 4]> {
        selection_quads_in(0, selection, shape, blocks)
    }

    /// [`selection_quads`] in a pane `term_width_cols` wide, 0 for unset.
    fn selection_quads_in(
        term_width_cols: usize,
        selection: Option<(usize, usize, usize, usize)>,
        shape: SelectionShape,
        blocks: &[SelectedBlockRow],
    ) -> Vec<[f32; 4]> {
        let line = Arc::new(ShapedLine {
            runs: Vec::new(),
            line_width: LineWidth::Normal,
        });
        let lines = [Arc::clone(&line), Arc::clone(&line), line];
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let _ = build_background_instances(
            &BackgroundFrame {
                shaped_lines: &lines,
                cell_width: 8,
                cell_height: 16,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden_cursor(),
                selection,
                selection_shape: shape,
                selected_blocks: blocks,
                match_highlights: &[],
                command_block_hover_rows: None,
                term_width_cols,
                colors: &mocha_colors(),
                screen_inversion: ScreenInversion::Normal,
            },
            &mut instances,
            &mut deco,
        );
        quad_rects(&deco)
            .into_iter()
            .map(<[f32; 4]>::from)
            .collect()
    }

    fn assert_same_rects(got: &[[f32; 4]], expected: &[[f32; 4]]) {
        let bits = |rects: &[[f32; 4]]| {
            rects
                .iter()
                .map(|r| r.map(f32::to_bits))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            bits(got),
            bits(expected),
            "got {got:?}, expected {expected:?}"
        );
    }

    /// A history row a column switch left wider holds selection ends past the
    /// screen's edge.
    #[test]
    fn a_selection_with_ends_past_the_panes_edge_is_drawn_inside_it() {
        // From column 2 of the first row to column 90 of the last, ten wide.
        let got = selection_quads_in(10, Some((2, 0, 90, 2)), SelectionShape::Linear, &[]);
        assert_eq!(got.last(), Some(&[0.0, 32.0, 80.0, 48.0]));
        assert!(got.iter().all(|rect| rect[2] <= 80.0), "{got:?}");

        // Starting past the edge, nothing of the first row is drawn.
        let got = selection_quads_in(
            10,
            Some((90, 0, usize::MAX, 0)),
            SelectionShape::Linear,
            &[],
        );
        assert_same_rects(&got, &[]);
    }

    #[test]
    fn a_linear_selection_on_the_lower_row_of_a_block_highlights_every_row_and_column() {
        let selection = Some((3, 1, 4, 1));
        let blocks = blocks_for(selection, SelectionShape::Linear);
        let got = selection_quads(selection, SelectionShape::Linear, &blocks);
        // The selection's own cell, then each row of the block (columns 2-4).
        assert_same_rects(
            &got,
            &[
                [24.0, 16.0, 40.0, 32.0],
                [16.0, 0.0, 40.0, 16.0],
                [16.0, 16.0, 40.0, 32.0],
            ],
        );
    }

    #[test]
    fn a_rectangular_selection_on_the_lower_row_of_a_block_highlights_every_row_and_column() {
        let selection = Some((4, 1, 6, 1));
        let blocks = blocks_for(selection, SelectionShape::Block);
        let got = selection_quads(selection, SelectionShape::Block, &blocks);
        assert_same_rects(
            &got,
            &[
                [32.0, 16.0, 56.0, 32.0],
                [16.0, 0.0, 40.0, 16.0],
                [16.0, 16.0, 40.0, 32.0],
            ],
        );
    }

    #[test]
    fn a_selection_clear_of_every_block_draws_exactly_what_it_did_without_blocks() {
        let selection = Some((10, 1, 12, 1));
        let blocks = blocks_for(selection, SelectionShape::Linear);
        assert_eq!(blocks, []);
        let with = selection_quads(selection, SelectionShape::Linear, &blocks);
        assert_same_rects(&with, &[[80.0, 16.0, 104.0, 32.0]]);
    }

    #[test]
    fn a_press_on_a_block_highlights_its_cell_and_not_the_block() {
        let sel = Some((3, 1, 3, 1));
        let blocks = blocks_for(sel, SelectionShape::Linear);
        assert_eq!(blocks, []);
        assert!(is_cell_highlighted(
            1,
            3,
            sel,
            SelectionShape::Linear,
            &blocks
        ));
        assert!(!is_cell_highlighted(
            0,
            3,
            sel,
            SelectionShape::Linear,
            &blocks
        ));
        assert!(!is_cell_highlighted(
            1,
            2,
            sel,
            SelectionShape::Linear,
            &blocks
        ));
    }

    #[test]
    fn is_cell_highlighted_adds_the_block_slices_to_the_selection() {
        let sel = Some((3, 1, 4, 1));
        let blocks = blocks_for(sel, SelectionShape::Linear);
        for col in 2..=4 {
            for row in 0..=1 {
                assert!(is_cell_highlighted(
                    row,
                    col,
                    sel,
                    SelectionShape::Linear,
                    &blocks
                ));
            }
        }
        assert!(!is_cell_highlighted(
            0,
            1,
            sel,
            SelectionShape::Linear,
            &blocks
        ));
        assert!(!is_cell_highlighted(
            0,
            5,
            sel,
            SelectionShape::Linear,
            &blocks
        ));
        assert!(!is_cell_highlighted(
            2,
            3,
            sel,
            SelectionShape::Linear,
            &blocks
        ));
        // Without the slices only the selection's own cell is selected.
        assert!(!is_cell_highlighted(0, 3, sel, SelectionShape::Linear, &[]));
        assert!(is_cell_highlighted(1, 3, sel, SelectionShape::Linear, &[]));
        // No selection selects nothing, whatever slices are held.
        assert!(!is_cell_highlighted(
            0,
            3,
            None,
            SelectionShape::Linear,
            &blocks
        ));
    }

    // -----------------------------------------------------------------------
    //  DECDWL / DECDHL — RowGlyphParams and emit_bg_cells
    // -----------------------------------------------------------------------

    /// Build a `ShapedLine` with a specific `LineWidth`.
    fn make_line_with_width(
        n_glyphs: usize,
        cell_w: f32,
        colors: StateColors,
        decorations: FontDecorationFlags,
        lw: LineWidth,
    ) -> Arc<ShapedLine> {
        use crate::gui::font_manager::FaceId;
        let glyphs: Vec<ShapedGlyph> = (0..n_glyphs)
            .map(|i| ShapedGlyph {
                glyph_id: 36,
                #[allow(clippy::cast_precision_loss)]
                x_px: i as f32 * cell_w,
                y_offset: 0.0,
                face_id: FaceId::PrimaryRegular,
                is_color: false,
                cell_width: 1,
                source_char: '\0',
                characters: GlyphCharacters::One,
            })
            .collect();
        Arc::new(ShapedLine {
            runs: vec![ShapedRun {
                glyphs,
                col_start: 0,
                style: crate::gui::font_manager::GlyphStyle::new(false, false),
                font_weight: FontWeight::Normal,
                font_decorations: decorations,
                colors,
                url: None,
                blink: BlinkState::None,
                concealment: Concealment::Visible,
                block: None,
            }],
            line_width: lw,
        })
    }

    #[test]
    fn x_scale_normal_is_one() {
        assert!((x_scale(LineWidth::Normal) - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn x_scale_double_variants_are_two() {
        assert!((x_scale(LineWidth::DoubleWidth) - 2.0).abs() < f32::EPSILON);
        assert!((x_scale(LineWidth::DoubleHeightTop) - 2.0).abs() < f32::EPSILON);
        assert!((x_scale(LineWidth::DoubleHeightBottom) - 2.0).abs() < f32::EPSILON);
    }

    #[test]
    fn row_glyph_params_normal_scales_are_one() {
        let p = RowGlyphParams::new(LineWidth::Normal, 16.0, 0, 14.0);
        assert!((p.x_scale - 1.0).abs() < f32::EPSILON);
        assert!((p.y_scale - 1.0).abs() < f32::EPSILON);
        assert!((p.y_origin_shift - 0.0).abs() < f32::EPSILON);
    }

    #[test]
    fn row_glyph_params_double_width_no_y_scale() {
        let p = RowGlyphParams::new(LineWidth::DoubleWidth, 16.0, 0, 14.0);
        assert!((p.x_scale - 2.0).abs() < f32::EPSILON);
        assert!((p.y_scale - 1.0).abs() < f32::EPSILON);
        assert!((p.y_origin_shift - 0.0).abs() < f32::EPSILON);
    }

    #[test]
    fn row_glyph_params_double_height_top_scales() {
        let p = RowGlyphParams::new(LineWidth::DoubleHeightTop, 16.0, 0, 14.0);
        assert!((p.x_scale - 2.0).abs() < f32::EPSILON);
        assert!((p.y_scale - 2.0).abs() < f32::EPSILON);
        assert!((p.y_origin_shift - 0.0).abs() < f32::EPSILON);
    }

    #[test]
    fn row_glyph_params_double_height_bottom_shifts_origin() {
        let cell_h = 16.0_f32;
        let p = RowGlyphParams::new(LineWidth::DoubleHeightBottom, cell_h, 0, 14.0);
        assert!((p.x_scale - 2.0).abs() < f32::EPSILON);
        assert!((p.y_scale - 2.0).abs() < f32::EPSILON);
        assert!((p.y_origin_shift - (-cell_h)).abs() < f32::EPSILON);
    }

    #[test]
    fn row_glyph_params_row_offset_affects_baseline() {
        let cell_h = 16.0_f32;
        let ascent = 14.0_f32;
        let p0 = RowGlyphParams::new(LineWidth::Normal, cell_h, 0, ascent);
        let p1 = RowGlyphParams::new(LineWidth::Normal, cell_h, 1, ascent);
        // Baseline at row 0 = 0 * cell_h + ascent = ascent
        assert!((p0.baseline_y - ascent).abs() < f32::EPSILON);
        // Baseline at row 1 = 1 * cell_h + ascent
        assert!((p1.baseline_y - (cell_h + ascent)).abs() < f32::EPSILON);
    }

    #[test]
    fn emit_bg_cells_normal_produces_n_instances() {
        let mut instances = Vec::new();
        let color = [1.0, 0.0, 0.0, 1.0];
        emit_bg_cells(&mut instances, 0, 5, 0, 1.0, color);
        // Normal scale (1.0): 5 logical cols → 5 instances × 6 floats each.
        assert_eq!(instances.len(), 5 * 6);
    }

    #[test]
    fn emit_bg_cells_double_width_produces_2n_instances() {
        let mut instances = Vec::new();
        let color = [0.0, 1.0, 0.0, 1.0];
        emit_bg_cells(&mut instances, 0, 5, 0, 2.0, color);
        // Double scale (2.0): 5 logical cols → 10 physical instances × 6 floats.
        assert_eq!(instances.len(), 10 * 6);
    }

    #[test]
    fn emit_bg_cells_double_width_physical_col_indices() {
        let mut instances = Vec::new();
        let color = [0.0, 0.0, 1.0, 1.0];
        // 2 logical columns starting at col_start=1 → physical cols 2,3,4,5
        emit_bg_cells(&mut instances, 1, 2, 0, 2.0, color);
        // 4 instances × 6 floats = 24
        assert_eq!(instances.len(), 24);
        // First instance: physical col = (1+0)*2 = 2
        assert!((instances[0] - 2.0).abs() < f32::EPSILON);
        // Second instance: physical col = (1+0)*2 + 1 = 3
        assert!((instances[6] - 3.0).abs() < f32::EPSILON);
        // Third instance: physical col = (1+1)*2 = 4
        assert!((instances[12] - 4.0).abs() < f32::EPSILON);
        // Fourth instance: physical col = (1+1)*2 + 1 = 5
        assert!((instances[18] - 5.0).abs() < f32::EPSILON);
    }

    /// The listed-frame emitter exists only to keep the opaque one inlined;
    /// both must write exactly the same instances, at single and double width.
    #[test]
    fn emit_listed_bg_cells_writes_exactly_what_emit_bg_cells_writes() {
        let color = [0.25, 0.5, 0.75, 0.4];
        for (col_start, col_count, row_idx, scale) in [(0, 5, 0, 1.0), (3, 4, 7, 2.0)] {
            let mut opaque = Vec::new();
            emit_bg_cells(&mut opaque, col_start, col_count, row_idx, scale, color);
            let mut listed = Vec::new();
            emit_listed_bg_cells(&mut listed, (col_start, col_count), row_idx, scale, color);
            let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<_>>();
            assert_eq!(bits(&listed), bits(&opaque), "scale {scale}");
        }
    }

    #[test]
    fn bg_instances_double_width_row_doubles_colored_cells() {
        // A double-width line with colored BG should produce twice as many
        // instances as a normal-width line.
        let colored = StateColors {
            background_color: TerminalColor::Custom(255, 0, 0),
            ..StateColors::default()
        };
        let normal_line = make_line_with_width(
            5,
            8.0,
            colored,
            FontDecorationFlags::empty(),
            LineWidth::Normal,
        );
        let dw_line = make_line_with_width(
            5,
            8.0,
            colored,
            FontDecorationFlags::empty(),
            LineWidth::DoubleWidth,
        );
        let (bg_normal, _) = bg_instances_test(
            &[normal_line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        let (bg_dw, _) = bg_instances_test(
            &[dw_line],
            8,
            16,
            false,
            false,
            CursorPos::default(),
            &CursorVisualStyle::BlockCursorSteady,
        );
        // Each double-width logical column produces 2 physical BG instances,
        // so the total instance count should be double.
        assert_eq!(bg_dw.len(), bg_normal.len() * 2);
    }

    #[test]
    fn hover_tint_spans_full_term_width_not_shaped_run_extent() {
        // Regression: the hover-tint
        // band used to derive its width from the last shaped run on
        // each row, which silently truncated the tint at the last
        // non-blank glyph.  After the fix, the band always spans
        // `term_width_cols * cell_width`, regardless of how short the
        // shaped content on the row is.
        let cell_width_px: u32 = 8;
        let cell_height_px: u32 = 16;
        let cell_width_f32 = gl_f32_u32(cell_width_px);
        // Five glyphs of content on an 80-column terminal.  Pre-fix,
        // the tint would have spanned 5 * cell_width.  Post-fix it
        // must span 80 * cell_width.
        let line = make_line(
            5,
            cell_width_f32,
            default_colors(),
            FontDecorationFlags::empty(),
        );
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let cursor_range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: &[line],
                cell_width: cell_width_px,
                cell_height: cell_height_px,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden_cursor(),
                selection: None,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: Some((0, 0)),
                term_width_cols: 80,
                colors: &mocha_colors(),
                screen_inversion: ScreenInversion::Normal,
            },
            &mut instances,
            &mut deco,
        );
        assert_eq!(cursor_range.len, 0, "cursor was Hidden");

        // The only deco quad produced (no cursor, no underlines, no
        // selection, no search highlights) is the hover-tint quad.
        // push_quad writes 6 vertices × 6 floats = 36 floats per quad.
        assert_eq!(
            deco.len(),
            36,
            "expected exactly one hover-tint quad in deco vec"
        );
        // Layout: vertex 0 = (x0, y0, r, g, b, a), vertex 1 = (x1, y0, ...).
        let x0 = deco[0];
        let x1 = deco[6];
        let span = x1 - x0;
        let expected_span = gl_f32(80usize) * cell_width_f32;
        assert!(
            (span - expected_span).abs() < f32::EPSILON,
            "hover-tint span = {span}, expected {expected_span} \
             (80 cols × {cell_width_f32} px/cell); shaped-line truncation regressed"
        );
    }

    #[test]
    fn hover_tint_skipped_when_term_width_cols_zero() {
        // Defensive: a zero-width terminal (degenerate snapshot, e.g.
        // before first resize) should not produce a hover tint even
        // when hover rows are set.  The fix guards on term_width_cols
        // > 0 so we don't push a zero-width quad.
        let cell_width_px: u32 = 8;
        let cell_height_px: u32 = 16;
        let line = make_line(
            5,
            gl_f32_u32(cell_width_px),
            default_colors(),
            FontDecorationFlags::empty(),
        );
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let cursor_range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: &[line],
                cell_width: cell_width_px,
                cell_height: cell_height_px,
                ascent: 14.0,
                underline_offset: 13.0,
                strikeout_offset: 8.0,
                stroke_size: 1.0,
                cursor: &hidden_cursor(),
                selection: None,
                selection_shape: SelectionShape::Linear,
                selected_blocks: &[],
                match_highlights: &[],
                command_block_hover_rows: Some((0, 0)),
                term_width_cols: 0,
                colors: &mocha_colors(),
                screen_inversion: ScreenInversion::Normal,
            },
            &mut instances,
            &mut deco,
        );
        assert_eq!(cursor_range.len, 0, "cursor was Hidden");
        assert!(
            deco.is_empty(),
            "expected no deco quads when term_width_cols == 0"
        );
    }
}
