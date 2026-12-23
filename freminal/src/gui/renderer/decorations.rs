// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Underline, strikethrough, overline, ideogram line, frame and ellipse
//! decoration geometry.
//!
//! Pure CPU builders that turn a shaped run's underline style,
//! strikethrough, overline, ideogram-line and framing attributes into
//! solid-colour quads in the decoration vertex stream. Called from
//! [`super::vertex::build_background_instances`].

use conv2::ConvUtil;
use freminal_common::buffer_states::fonts::{
    FontDecorationFlags, FontDecorations, Framing, IdeogramOverline, IdeogramUnderline, Overline,
    UnderlineStyle,
};
use freminal_terminal_emulator::LineWidth;

use super::super::{
    colors::internal_color_to_gl,
    shaping::{ShapedLine, ShapedRun},
};
use super::vertex::{
    BackgroundFrame, QUAD_FLOATS, QuadBounds, effective_fg, gl_f32, gl_f32_u32, push_quad,
    quad_bounds, quad_vertices, run_col_count, x_scale,
};

/// Vertical layout of a row's decorations.
///
/// On DECDHL rows the glyphs are scaled to twice the cell height from the
/// pair's top, and the bottom half shows the lower half of that doubled box.
/// Decorations are laid out in the same doubled box and then clipped to the
/// row's own cell, so the two halves of a pair show one continuous pattern.
struct RowLayout {
    /// Top edge of the box the decoration is laid out in: the row's top, or
    /// one cell above it for the bottom half of a DECDHL pair.
    box_top: f32,
    /// Vertical scale applied to the box height, ascent, offsets and stroke.
    y_scale: f32,
    /// The row's own cell `[top, bottom]` that quads are clipped to, set only
    /// for DECDHL rows (every other layout already fits inside the cell).
    clip: Option<[f32; 2]>,
}

impl RowLayout {
    fn new(line_width: LineWidth, y_top: f32, cell_height: f32) -> Self {
        let clip = Some([y_top, y_top + cell_height]);
        match line_width {
            LineWidth::Normal | LineWidth::DoubleWidth => Self {
                box_top: y_top,
                y_scale: 1.0,
                clip: None,
            },
            LineWidth::DoubleHeightTop => Self {
                box_top: y_top,
                y_scale: 2.0,
                clip,
            },
            LineWidth::DoubleHeightBottom => Self {
                box_top: y_top - cell_height,
                y_scale: 2.0,
                clip,
            },
        }
    }
}

/// Push the underline, strikethrough, overline and ideogram-line quads for one
/// run of the row whose top edge is `y_top` and whose line width is
/// `line_width`.
///
/// `line` is the row `run` belongs to; framing needs its other runs to find the
/// neighbouring cells.
///
/// The caller has checked (`FontDecorationFlags::has_line_decorations`) that
/// the run has an underline, strikethrough, overline, ideogram line or
/// framing.  Kept out of line so the common no-decoration path through
/// [`super::vertex::build_background_instances`] stays a tight loop.
#[inline(never)]
pub(super) fn push_run_decorations(
    deco: &mut Vec<f32>,
    frame: &BackgroundFrame<'_>,
    run: &ShapedRun,
    line: &ShapedLine,
    y_top: f32,
    line_width: LineWidth,
) {
    let cell_width = frame.cell_width;
    let cell_height = gl_f32_u32(frame.cell_height);
    let colors = frame.colors;
    let screen_inversion = frame.screen_inversion;
    let is_faint = run.font_decorations.contains(FontDecorations::Faint);
    let underline_style = run.font_decorations.underline_style();
    let has_strike = run
        .font_decorations
        .contains(FontDecorations::Strikethrough);

    let scale = x_scale(line_width);
    let layout = RowLayout::new(line_width, y_top, cell_height);
    let box_height = cell_height * layout.y_scale;
    let ascent = frame.ascent * layout.y_scale;
    let stroke = frame.stroke_size * layout.y_scale;

    let col_end = run.col_start + run_col_count(run);
    // A run that owns no columns (a block's text split across font faces gives
    // every run but the last none) has nothing to draw: the run that ends the
    // text draws the decoration across the block.
    if run.block.is_some() && col_end == run.col_start {
        return;
    }
    let x0 = gl_f32(run.col_start) * gl_f32_u32(cell_width) * scale;
    let x1 = gl_f32(col_end) * gl_f32_u32(cell_width) * scale;

    // The effective (DECSCNM × SGR-7 composed) foreground: strikethrough,
    // overline and every ideogram line use it so they stay visible under
    // whole-screen reverse video.  Resolved only by the lines that need it.
    let fg_color = || {
        internal_color_to_gl(
            effective_fg(&run.colors, screen_inversion),
            is_faint,
            colors,
        )
    };

    let has_extra_lines = run.font_decorations.has_overline_or_ideogram_lines();
    if has_extra_lines || underline_style.is_active() {
        // underline_offset from swash is negative (below baseline in font
        // coords).  In top-down pixel coords the baseline is at
        // box_top + ascent, so subtracting the (negative) offset places the
        // line below the baseline.  The raw position is clamped to the
        // cell box by `push_underline_quads`.
        let mut params = UnderlineParams {
            x0,
            x1,
            top: layout.box_top,
            cell_height: box_height,
            cell_width: gl_f32_u32(cell_width) * scale,
            raw_y: frame
                .underline_offset
                .mul_add(-layout.y_scale, layout.box_top + ascent),
            stroke,
            color: [0.0; 4],
        };

        let start = deco.len();
        // Overline and the ideogram lines first, in the foreground colour, so
        // an SGR 4 underline (in its own colour) is drawn on top of them.
        if has_extra_lines {
            params.color = fg_color();
            push_overline_and_ideogram_lines(deco, run.font_decorations, &params);
        }

        if underline_style.is_active() {
            // Use underline color if set, otherwise fall back to
            // foreground. The underline color ITSELF is independent of
            // fg/bg inversion and is deliberately NOT routed through
            // `effective_fg` — only the fallback-to-foreground path is,
            // so the underline stays visible against a DECSCNM-swapped
            // background.
            let ul_color_raw = run.colors.underline_color();
            params.color = if matches!(
                ul_color_raw,
                freminal_common::colors::TerminalColor::DefaultUnderlineColor
            ) {
                fg_color()
            } else {
                internal_color_to_gl(ul_color_raw, is_faint, colors)
            };
            push_underline_quads(deco, underline_style, &params);
        }
        if let Some([row_top, row_bottom]) = layout.clip {
            clip_quads_to_rows(deco, start, row_top, row_bottom);
        }
    }

    if has_strike && box_height > 0.0 {
        // strikeout_offset from OS/2 is positive (above baseline in font
        // coords).  In top-down pixel coords, subtracting it from the
        // baseline places the line above the baseline (middle of cell).
        let (st_top, thick) = clamp_to_cell(
            layout.box_top,
            box_height,
            frame
                .strikeout_offset
                .mul_add(-layout.y_scale, layout.box_top + ascent),
            stroke,
        );
        let start = deco.len();
        push_quad(deco, x0, st_top, x1, st_top + thick, fg_color());
        if let Some([row_top, row_bottom]) = layout.clip {
            clip_quads_to_rows(deco, start, row_top, row_bottom);
        }
    }

    if run.font_decorations.has_framing() {
        push_run_framing(deco, frame, run, line, y_top, line_width);
    }
}

/// Geometry shared by the frame and the ellipse of one row.
struct FrameMetrics {
    /// Top of the box the lines are laid out in (see [`RowLayout`]).
    box_top: f32,
    /// Box height; positive.
    box_height: f32,
    /// Vertical stroke thickness, at most half the box.
    ty: f32,
    /// Horizontal stroke thickness; the vertical stroke scaled like the glyphs.
    tx: f32,
}

/// Push the frame (SGR 51) or the ellipses (SGR 52) of `run`, one of the runs
/// of `line`.
///
/// Framing is decided per cell, not per shaped run: a run's frame is closed on
/// its left (right) only where the cell to its left (right) is not framed, so
/// a framed region split into several runs draws the same frame as the
/// unsplit region.  The neighbouring cells belong to the adjacent runs of the
/// row; a run that owns no columns is skipped.  Lines are in the run's
/// effective foreground colour.
///
/// The caller has checked that the run has a framing.  Kept out of line so
/// runs without framing never reach it.
#[inline(never)]
pub(super) fn push_run_framing(
    deco: &mut Vec<f32>,
    frame: &BackgroundFrame<'_>,
    run: &ShapedRun,
    line: &ShapedLine,
    y_top: f32,
    line_width: LineWidth,
) {
    let runs = &line.runs;
    let Some(index) = runs.iter().position(|r| std::ptr::eq(r, run)) else {
        return;
    };
    let cols = run_col_count(run);
    let framing = run.font_decorations.framing();
    let scale = x_scale(line_width);
    let cell_height = gl_f32_u32(frame.cell_height);
    let layout = RowLayout::new(line_width, y_top, cell_height);
    let box_height = cell_height * layout.y_scale;
    let cell_px = gl_f32_u32(frame.cell_width);
    if cols == 0 || framing == Framing::None || box_height <= 0.0 || cell_px <= 0.0 {
        return;
    }
    let (_, thick) = clamp_to_cell(
        layout.box_top,
        box_height,
        layout.box_top,
        frame.stroke_size * layout.y_scale,
    );
    let metrics = FrameMetrics {
        box_top: layout.box_top,
        box_height,
        ty: thick.min(box_height / 2.0),
        tx: (frame.stroke_size * scale).max(1.0),
    };
    let col_end = run.col_start + cols;
    let color = internal_color_to_gl(
        effective_fg(&run.colors, frame.screen_inversion),
        run.font_decorations.contains(FontDecorations::Faint),
        frame.colors,
    );
    let x_of = |col: usize| gl_f32(col) * cell_px * scale;

    let start = deco.len();
    match framing {
        Framing::None => {}
        Framing::Framed => {
            let before = runs
                .iter()
                .take(index)
                .rev()
                .find(|prev| run_col_count(prev) > 0);
            let after = runs
                .iter()
                .skip(index + 1)
                .find(|next| run_col_count(next) > 0);
            let is_framed = |r: &ShapedRun| r.font_decorations.framing() == Framing::Framed;
            let edges = FrameEdges {
                left_open: !before.is_some_and(|prev| {
                    is_framed(prev) && prev.col_start + run_col_count(prev) == run.col_start
                }),
                right_open: !after.is_some_and(|next| is_framed(next) && next.col_start == col_end),
            };
            push_frame(
                deco,
                &metrics,
                (x_of(run.col_start), x_of(col_end)),
                edges,
                color,
            );
        }
        Framing::Encircled => {
            if run.block.is_some() {
                push_ellipse(deco, &metrics, (x_of(run.col_start), x_of(col_end)), color);
            } else {
                let mut col = run.col_start;
                for glyph in run.glyphs.iter().filter(|glyph| glyph.cell_width > 0) {
                    let end = col + glyph.cell_width;
                    push_ellipse(deco, &metrics, (x_of(col), x_of(end)), color);
                    col = end;
                }
            }
        }
    }
    if let Some([row_top, row_bottom]) = layout.clip {
        clip_quads_to_rows(deco, start, row_top, row_bottom);
    }
}

/// Which vertical sides of a framed run are drawn.
#[derive(Clone, Copy)]
struct FrameEdges {
    /// The cell to the left of the run is not framed (or the run starts the row).
    left_open: bool,
    /// The cell to the right of the run is not framed (or the run ends the row).
    right_open: bool,
}

/// Push the rectangle outline of one framed run spanning `x = (x0, x1)`:
/// top and bottom along the run, a side only where `edges` asks for it.
fn push_frame(
    deco: &mut Vec<f32>,
    m: &FrameMetrics,
    (x0, x1): (f32, f32),
    edges: FrameEdges,
    color: [f32; 4],
) {
    if x1 <= x0 {
        return;
    }
    let bottom = m.box_top + m.box_height;
    push_quad(deco, x0, m.box_top, x1, m.box_top + m.ty, color);
    push_quad(deco, x0, bottom - m.ty, x1, bottom, color);
    // The sides fill what the top and bottom lines leave.
    if m.ty * 2.0 >= m.box_height {
        return;
    }
    let (inner_top, inner_bottom) = (m.box_top + m.ty, bottom - m.ty);
    let side = m.tx.min((x1 - x0) / 2.0);
    if edges.left_open {
        push_quad(deco, x0, inner_top, x0 + side, inner_bottom, color);
    }
    if edges.right_open {
        push_quad(deco, x1 - side, inner_top, x1, inner_bottom, color);
    }
}

/// The pixel-row span of an ellipse ring, as offsets from the left edge: the
/// outer edge, and the inner edge when the row has a hole.
#[derive(Clone, Copy, PartialEq)]
struct RingRow {
    outer: f32,
    inner: Option<f32>,
}

/// Push the outline of the ellipse inscribed in `x = (x0, x1)` and the box:
/// one or two spans per pixel row, rows with equal spans merged into one quad.
///
/// The ring is `tx` thick horizontally and `ty` vertically.  Offsets are
/// whole pixels measured from each side, so the ring is symmetric and every
/// span is at least one pixel wide and inside the box.
fn push_ellipse(deco: &mut Vec<f32>, m: &FrameMetrics, (x0, x1): (f32, f32), color: [f32; 4]) {
    let width = x1 - x0;
    let rows = m.box_height.round().approx_as::<usize>().unwrap_or(0);
    if width < 1.0 || rows == 0 {
        return;
    }
    let (a, b) = (width / 2.0, m.box_height / 2.0);
    let (inner_a, inner_b) = (a - m.tx, b - m.ty);
    let widest_offset = ((width - 1.0) / 2.0).floor().max(0.0);

    let mut pending: Option<(RingRow, usize)> = None;
    for row in 0..=rows {
        let ring = (row < rows).then(|| {
            let dy = gl_f32(row) + 0.5 - b;
            let outer = (a - half_chord(a, b, dy)).round().min(widest_offset);
            let inner = (inner_a > 0.0 && inner_b > 0.0 && dy.abs() < inner_b)
                .then(|| {
                    let half = half_chord(inner_a, inner_b, dy);
                    (a - half).round().max(outer + 1.0)
                })
                .filter(|inner| inner * 2.0 < width);
            RingRow { outer, inner }
        });
        match (pending, ring) {
            (Some((open, first)), Some(next)) if open == next => {
                pending = Some((open, first));
            }
            (Some((open, first)), next) => {
                push_ring_rows(deco, m, (x0, x1), color, open, (first, row));
                pending = next.map(|ring| (ring, row));
            }
            (None, next) => pending = next.map(|ring| (ring, row)),
        }
    }
}

/// Half the width of the ellipse with semi-axes `(a, b)` at height `dy` from
/// its centre; zero at and beyond the top and bottom.
fn half_chord(a: f32, b: f32, dy: f32) -> f32 {
    let t = dy / b;
    a * t.mul_add(-t, 1.0).max(0.0).sqrt()
}

/// Push the quads of ring rows `first..end` that share one span.
fn push_ring_rows(
    deco: &mut Vec<f32>,
    m: &FrameMetrics,
    (x0, x1): (f32, f32),
    color: [f32; 4],
    ring: RingRow,
    (first, end): (usize, usize),
) {
    let (y0, y1) = (m.box_top + gl_f32(first), m.box_top + gl_f32(end));
    match ring.inner {
        None => push_quad(deco, x0 + ring.outer, y0, x1 - ring.outer, y1, color),
        Some(inner) => {
            push_quad(deco, x0 + ring.outer, y0, x0 + inner, y1, color);
            push_quad(deco, x1 - inner, y0, x1 - ring.outer, y1, color);
        }
    }
}

/// Clip the quads appended to `deco` from index `start` onwards to the
/// vertical range `[row_top, row_bottom)`, dropping any that end up empty.
fn clip_quads_to_rows(deco: &mut Vec<f32>, start: usize, row_top: f32, row_bottom: f32) {
    let mut read = start;
    let mut write = start;
    while let Some(Ok(quad)) = deco
        .get(read..read + QUAD_FLOATS)
        .map(<[f32; QUAD_FLOATS]>::try_from)
    {
        read += QUAD_FLOATS;
        let QuadBounds {
            x0,
            y0,
            x1,
            y1,
            color,
        } = quad_bounds(&quad);
        let y0 = y0.max(row_top);
        let y1 = y1.min(row_bottom);
        if y1 <= y0 {
            continue;
        }
        if let Some(dst) = deco.get_mut(write..write + QUAD_FLOATS) {
            dst.copy_from_slice(&quad_vertices(x0, y0, x1, y1, color));
        }
        write += QUAD_FLOATS;
    }
    deco.truncate(write);
}

// ---------------------------------------------------------------------------
//  Underline style geometry
// ---------------------------------------------------------------------------

/// Number of vertical-strip quads used to approximate one curly-underline
/// period (one period spans exactly one cell).
const CURLY_SEGMENTS: usize = 8;

/// Number of per-cell dot offsets of a dotted underline held on the stack
/// instead of being recomputed in every cell.
const DOT_OFFSET_CACHE: usize = 16;

/// Inputs for decoration geometry, bundled to stay within the 7-argument
/// lint limit.
///
/// Every decoration is laid out inside the cell box
/// `[top, top + cell_height) x [x0, x1)`; patterns are anchored to the
/// absolute cell grid (`x0` is a whole number of drawn cells from the row
/// origin), so the output does not depend on where text runs split.
struct UnderlineParams {
    x0: f32,
    x1: f32,
    /// Top edge of the row.
    top: f32,
    cell_height: f32,
    /// Drawn cell width: the font cell width times the row's horizontal scale
    /// (2 on DECDWL/DECDHL rows).
    cell_width: f32,
    /// Unclamped top edge of the font's underline position.
    raw_y: f32,
    /// Font stroke thickness before clamping.
    stroke: f32,
    color: [f32; 4],
}

/// Clamp a horizontal line to the cell box.
///
/// Returns `(y, thickness)`: the thickness is `stroke.max(1)` limited to the
/// cell height, and `y` (the line's top edge) is `raw_y` limited so the whole
/// line lies in `[top, top + cell_height)`.  `cell_height` must be positive.
fn clamp_to_cell(top: f32, cell_height: f32, raw_y: f32, stroke: f32) -> (f32, f32) {
    let thick = stroke.max(1.0).min(cell_height);
    let y = raw_y.max(top).min(top + cell_height - thick);
    (y, thick)
}

/// Number of whole cells a run covers.
fn run_cell_count(p: &UnderlineParams) -> usize {
    ((p.x1 - p.x0) / p.cell_width)
        .round()
        .approx_as::<usize>()
        .unwrap_or(0)
}

/// Push decoration quads for the given underline style.
///
/// All styles are clamped to the cell box (see [`clamp_to_cell`]).  Single and
/// double lines are one quad per line across the run; curly, dotted and
/// dashed are laid out per cell.
fn push_underline_quads(deco: &mut Vec<f32>, style: UnderlineStyle, p: &UnderlineParams) {
    if !style.is_active() || p.cell_height <= 0.0 || p.cell_width <= 0.0 || p.x1 <= p.x0 {
        return;
    }
    let (y, thick) = clamp_to_cell(p.top, p.cell_height, p.raw_y, p.stroke);
    match style {
        UnderlineStyle::None => {}
        UnderlineStyle::Single => {
            push_quad(deco, p.x0, y, p.x1, y + thick, p.color);
        }
        UnderlineStyle::Double => push_double_underline(deco, p, y, thick),
        UnderlineStyle::Curly => push_curly_underline(deco, p, y, thick),
        UnderlineStyle::Dotted => push_dotted_underline(deco, p, y, thick),
        UnderlineStyle::Dashed => push_dashed_underline(deco, p, y, thick),
    }
}

/// Push the overline and the ideogram underline / overline lines.
///
/// SGR 60 and 61 draw like a single and a double underline, SGR 62 and 63 like
/// an overline and a double overline, and SGR 53 is the overline; all use the
/// colour in `p.color` (the foreground).  The overline is a line of the font's
/// stroke thickness at the top of the cell box, the double overline mirrors the
/// double underline measured down from the top.  SGR 53 and 62 together are one
/// overline, and a double overline already contains the single one, so each
/// overline is drawn at most once.
fn push_overline_and_ideogram_lines(
    deco: &mut Vec<f32>,
    flags: FontDecorationFlags,
    p: &UnderlineParams,
) {
    if p.cell_height <= 0.0 || p.cell_width <= 0.0 || p.x1 <= p.x0 {
        return;
    }
    let (y, thick) = clamp_to_cell(p.top, p.cell_height, p.raw_y, p.stroke);
    match flags.ideogram_underline() {
        IdeogramUnderline::None => {}
        IdeogramUnderline::Single => push_quad(deco, p.x0, y, p.x1, y + thick, p.color),
        IdeogramUnderline::Double => push_double_underline(deco, p, y, thick),
    }

    let (_, thick) = clamp_to_cell(p.top, p.cell_height, p.top, p.stroke);
    match (flags.ideogram_overline(), flags.overline()) {
        (IdeogramOverline::Double, _) => push_double_underline(deco, p, p.top, thick),
        (IdeogramOverline::Single, _) | (IdeogramOverline::None, Overline::On) => {
            push_quad(deco, p.x0, p.top, p.x1, p.top + thick, p.color);
        }
        (IdeogramOverline::None, Overline::Off) => {}
    }
}

// The four per-style helpers below are `#[inline(never)]` on purpose.  Inlined
// into `push_run_decorations` they merge into one very large function whose
// code generation shifts with unrelated inlining decisions in the crate (the
// per-cell loops call the software fused multiply-add on targets without a
// baseline FMA instruction).  Out of line, each loop is compiled on its own and
// the extra call per run is negligible.

/// Push two lines of height `thick` separated by a gap of `thick + 1`.
///
/// If the lower line would pass the bottom of the cell it moves up to sit on
/// the bottom edge and the upper line follows it, never going above the top.
#[inline(never)]
fn push_double_underline(deco: &mut Vec<f32>, p: &UnderlineParams, y: f32, thick: f32) {
    let bot = p.top + p.cell_height;
    let mut upper = y;
    let mut lower = y + thick.mul_add(2.0, 1.0);
    if lower + thick > bot {
        lower = bot - thick;
        upper = lower - (thick + 1.0) - thick;
    }
    let upper = upper.max(p.top);
    push_quad(deco, p.x0, upper, p.x1, upper + thick, p.color);
    push_quad(deco, p.x0, lower, p.x1, lower + thick, p.color);
}

/// Push quads approximating a curly underline.
///
/// One period of `y = centre - amp * cos(2π (x - cx) / cell_width)` spans each
/// cell, so every cell starts and ends at the same height and adjacent cells
/// join.  The amplitude is `2 * thick`, reduced so the stroke stays inside the
/// cell, and `centre` is the clamped underline position moved only as far as
/// needed to fit.  Each cell is [`CURLY_SEGMENTS`] vertical strips.
#[inline(never)]
fn push_curly_underline(deco: &mut Vec<f32>, p: &UnderlineParams, y: f32, thick: f32) {
    let bot = p.top + p.cell_height;
    let amp = (2.0 * thick).min((p.cell_height - thick) / 2.0).max(0.0);
    let centre = y.max(p.top + amp).min(bot - thick - amp);

    let segs = gl_f32(CURLY_SEGMENTS);
    // The last vertex wraps to the first, so adjacent cells join exactly.
    let edge_y: [f32; CURLY_SEGMENTS + 1] = std::array::from_fn(|k| {
        let phase = gl_f32(k % CURLY_SEGMENTS) / segs * std::f32::consts::TAU;
        amp.mul_add(-phase.cos(), centre)
    });
    let bands: [(f32, f32); CURLY_SEGMENTS] = std::array::from_fn(|k| {
        let (a, b) = (edge_y[k], edge_y[k + 1]);
        (a.min(b).max(p.top), (a.max(b) + thick).min(bot))
    });

    for cell in 0..run_cell_count(p) {
        let cx = p.cell_width.mul_add(gl_f32(cell), p.x0);
        // Strip `k` spans edges `k` and `k + 1`, so each edge is computed
        // once and shared with the next strip.  Edge 0 is `cx` exactly.
        let mut sx = cx;
        for (k, &(y_min, y_max)) in bands.iter().enumerate() {
            // The last strip ends at `k + 1 == CURLY_SEGMENTS`, where the
            // fraction is exactly 1.0 (`segs` is the exactly representable
            // 8.0) and `fma(w, 1.0, cx)` rounds `w + cx` once, so a plain add
            // gives the same bits.  Naming it lets the unrolled loop drop one
            // fused multiply-add (a library call on targets without a
            // baseline FMA instruction) per cell.
            let ex = if k + 1 == CURLY_SEGMENTS {
                p.cell_width + cx
            } else {
                p.cell_width.mul_add(gl_f32(k + 1) / segs, cx)
            };
            push_quad(deco, sx, y_min, ex, y_max, p.color);
            sx = ex;
        }
    }
}

/// Push quads for a dotted underline.
///
/// Per cell there are `n = max(1, floor(cw / 2t))` dots in slots of `s = cw / n`;
/// each dot is `d = max(1, min(t, floor(s / 2)))` wide and centred in its slot
/// (rounded to a whole pixel).
#[inline(never)]
fn push_dotted_underline(deco: &mut Vec<f32>, p: &UnderlineParams, y: f32, thick: f32) {
    let cw = p.cell_width;
    let n = (cw / (2.0 * thick))
        .floor()
        .approx_as::<usize>()
        .unwrap_or(1)
        .max(1);
    let n_f = gl_f32(n);
    let slot = cw / n_f;
    let dot = (slot / 2.0).floor().min(thick).max(1.0);

    // The offset of dot `i` within its cell is the same in every cell, so the
    // first `DOT_OFFSET_CACHE` are computed once per run; any beyond that
    // (very wide cells) are computed in place.
    let dot_offset = |i: usize| ((gl_f32(i) + 0.5).mul_add(slot, -dot / 2.0)).round();
    let cached: [f32; DOT_OFFSET_CACHE] =
        std::array::from_fn(|i| if i < n { dot_offset(i) } else { 0.0 });

    for cell in 0..run_cell_count(p) {
        let cx = cw.mul_add(gl_f32(cell), p.x0);
        let cell_end = cx + cw;
        for i in 0..n {
            let offset = cached.get(i).copied().unwrap_or_else(|| dot_offset(i));
            let x = cx + offset;
            push_quad(deco, x, y, (x + dot).min(cell_end), y + thick, p.color);
        }
    }
}

/// Push quads for a dashed underline.
///
/// Per cell, with `q = floor(cw / 4)` and `w = cw - 3q`, dashes cover
/// `[cx, cx + w)` and `[cx + 3q, cx + cw)`: the right dash of one cell and the
/// left dash of the next join into one longer dash.  When the two dashes would
/// touch or overlap (a cell under four pixels wide, or `w >= 3q`) the cell is
/// one solid dash instead.
#[inline(never)]
fn push_dashed_underline(deco: &mut Vec<f32>, p: &UnderlineParams, y: f32, thick: f32) {
    let cw = p.cell_width;
    let q = (cw / 4.0).floor();
    let w = 3.0f32.mul_add(-q, cw);

    for cell in 0..run_cell_count(p) {
        let cx = cw.mul_add(gl_f32(cell), p.x0);
        if q < 1.0 || w >= 3.0 * q {
            push_quad(deco, cx, y, cx + cw, y + thick, p.color);
            continue;
        }
        push_quad(deco, cx, y, cx + w, y + thick, p.color);
        push_quad(deco, 3.0f32.mul_add(q, cx), y, cx + cw, y + thick, p.color);
    }
}

// ---------------------------------------------------------------------------
//  Underline / strikethrough geometry tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod decoration_geometry {
    use std::sync::Arc;

    use freminal_common::buffer_states::cursor::StateColors;
    use freminal_common::buffer_states::fonts::{BlinkState, FontDecorationFlags, FontWeight};
    use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
    use freminal_common::colors::{
        ColorPalette, DynamicColorOverrides, ResolvedColors, TerminalColor,
    };
    use freminal_common::themes;
    use freminal_terminal_emulator::LineWidth;
    use freminal_terminal_emulator::io::SelectionShape;

    use super::super::super::{
        colors::cursor_f,
        shaping::{ShapedGlyph, ShapedLine},
        terminal::cursor_appearance::CursorAppearance,
    };
    use super::super::vertex::{
        BackgroundFrame, CursorBlinkPhase, CursorDrawParams, build_background_instances,
    };
    use super::*;

    fn mocha_colors() -> ResolvedColors {
        ResolvedColors::resolve(
            &themes::CATPPUCCIN_MOCHA,
            &ColorPalette::default(),
            &DynamicColorOverrides::default(),
        )
    }

    fn default_colors() -> StateColors {
        StateColors::default()
    }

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

    const EPS: f32 = 1e-3;

    const PATTERNED: [UnderlineStyle; 3] = [
        UnderlineStyle::Curly,
        UnderlineStyle::Dotted,
        UnderlineStyle::Dashed,
    ];

    const ALL_STYLES: [UnderlineStyle; 5] = [
        UnderlineStyle::Single,
        UnderlineStyle::Double,
        UnderlineStyle::Curly,
        UnderlineStyle::Dotted,
        UnderlineStyle::Dashed,
    ];

    /// One decoded decoration quad.
    #[derive(Clone, Copy, Debug)]
    struct Quad {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        color: [f32; 4],
    }

    /// Font metrics fed to `build_background_instances`.
    #[derive(Clone, Copy)]
    struct Metrics {
        cell_width: u32,
        cell_height: u32,
        ascent: f32,
        underline_offset: f32,
        strikeout_offset: f32,
        stroke_size: f32,
    }

    const NORMAL: Metrics = Metrics {
        cell_width: 8,
        cell_height: 16,
        ascent: 14.0,
        underline_offset: 13.0,
        strikeout_offset: 8.0,
        stroke_size: 1.0,
    };

    fn decode_quads(deco: &[f32]) -> Vec<Quad> {
        deco.as_chunks::<QUAD_FLOATS>()
            .0
            .iter()
            .map(|q| {
                let b = quad_bounds(q);
                Quad {
                    x0: b.x0,
                    y0: b.y0,
                    x1: b.x1,
                    y1: b.y1,
                    color: b.color,
                }
            })
            .collect()
    }

    fn decorations(style: UnderlineStyle) -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.set_underline_style(style);
        flags
    }

    /// A line of `runs.len()` runs; run `i` has `runs[i].0` cells drawn
    /// with `runs[i].1` as its colours.
    fn make_run_line(
        runs: &[(usize, StateColors)],
        flags: FontDecorationFlags,
        lw: LineWidth,
    ) -> Arc<ShapedLine> {
        use crate::gui::font_manager::FaceId;
        let mut col_start = 0;
        let mut out = Vec::new();
        for &(cells, colors) in runs {
            let glyphs = (0..cells)
                .map(|i| ShapedGlyph {
                    glyph_id: 36,
                    x_px: gl_f32(i) * 8.0,
                    y_offset: 0.0,
                    face_id: FaceId::PrimaryRegular,
                    is_color: false,
                    cell_width: 1,
                    source_char: '\0',
                })
                .collect();
            out.push(ShapedRun {
                glyphs,
                col_start,
                style: crate::gui::font_manager::GlyphStyle::new(false, false),
                font_weight: FontWeight::Normal,
                font_decorations: flags,
                colors,
                url: None,
                blink: BlinkState::None,
                block: None,
            });
            col_start += cells;
        }
        Arc::new(ShapedLine {
            runs: out,
            line_width: lw,
        })
    }

    fn deco_for(lines: &[Arc<ShapedLine>], m: Metrics) -> Vec<Quad> {
        deco_for_inversion(lines, m, ScreenInversion::Normal)
    }

    fn deco_for_inversion(
        lines: &[Arc<ShapedLine>],
        m: Metrics,
        screen_inversion: ScreenInversion,
    ) -> Vec<Quad> {
        let mut instances = Vec::new();
        let mut deco = Vec::new();
        let _cursor_range = build_background_instances(
            &BackgroundFrame {
                shaped_lines: lines,
                cell_width: m.cell_width,
                cell_height: m.cell_height,
                ascent: m.ascent,
                underline_offset: m.underline_offset,
                strikeout_offset: m.strikeout_offset,
                stroke_size: m.stroke_size,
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
        decode_quads(&deco)
    }

    /// Quads of a single decorated line placed on row 1 (so `top` is
    /// non-zero) below an undecorated row 0.
    fn row_one_quads(line: Arc<ShapedLine>, m: Metrics) -> Vec<Quad> {
        let plain = make_run_line(
            &[(1, default_colors())],
            FontDecorationFlags::empty(),
            LineWidth::Normal,
        );
        deco_for(&[plain, line], m)
    }

    fn underline_quads(style: UnderlineStyle, cells: usize, m: Metrics) -> Vec<Quad> {
        let line = make_run_line(
            &[(cells, default_colors())],
            decorations(style),
            LineWidth::Normal,
        );
        row_one_quads(line, m)
    }

    fn assert_inside(quads: &[Quad], x0: f32, x1: f32, top: f32, bot: f32, what: &str) {
        assert!(!quads.is_empty(), "{what}: no quads");
        for q in quads {
            assert!(
                q.x0 >= x0 - EPS && q.x1 <= x1 + EPS && q.y0 >= top - EPS && q.y1 <= bot + EPS,
                "{what}: quad {q:?} outside [{x0},{x1}) x [{top},{bot})"
            );
            assert!(
                q.x1 > q.x0 && q.y1 > q.y0,
                "{what}: quad {q:?} is degenerate"
            );
        }
    }

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < EPS
    }

    #[test]
    fn every_style_stays_inside_the_cell_box() {
        let cases: [(&str, Metrics); 7] = [
            ("normal", NORMAL),
            (
                "offset just below the cell",
                Metrics {
                    underline_offset: -2.0,
                    ..NORMAL
                },
            ),
            (
                "offset far below the cell",
                Metrics {
                    underline_offset: -40.0,
                    ..NORMAL
                },
            ),
            (
                "offset above the cell",
                Metrics {
                    underline_offset: 60.0,
                    ..NORMAL
                },
            ),
            (
                "stroke thicker than the cell",
                Metrics {
                    stroke_size: 40.0,
                    ..NORMAL
                },
            ),
            (
                "stroke a third of the cell",
                Metrics {
                    stroke_size: 6.0,
                    underline_offset: -3.0,
                    ..NORMAL
                },
            ),
            (
                "small odd cell",
                Metrics {
                    cell_width: 7,
                    cell_height: 12,
                    ascent: 10.0,
                    underline_offset: -1.0,
                    ..NORMAL
                },
            ),
        ];
        for (label, m) in cases {
            let ch = gl_f32_u32(m.cell_height);
            let x1 = 6.0 * gl_f32_u32(m.cell_width);
            for style in ALL_STYLES {
                let quads = underline_quads(style, 6, m);
                assert_inside(
                    &quads,
                    0.0,
                    x1,
                    ch,
                    2.0 * ch,
                    &format!("{style:?} / {label}"),
                );
            }
        }
    }

    #[test]
    fn strikethrough_stays_inside_the_cell_box() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Strikethrough);
        let cases = [
            NORMAL,
            Metrics {
                strikeout_offset: -40.0,
                ..NORMAL
            },
            Metrics {
                strikeout_offset: 90.0,
                ..NORMAL
            },
            Metrics {
                stroke_size: 40.0,
                ..NORMAL
            },
        ];
        for m in cases {
            let line = make_run_line(&[(4, default_colors())], flags, LineWidth::Normal);
            let quads = row_one_quads(line, m);
            assert_eq!(quads.len(), 1);
            let ch = gl_f32_u32(m.cell_height);
            assert_inside(&quads, 0.0, 32.0, ch, 2.0 * ch, "strikethrough");
        }
    }

    #[test]
    fn single_underline_is_one_clamped_quad() {
        let quads = underline_quads(UnderlineStyle::Single, 6, NORMAL);
        assert_eq!(quads.len(), 1);
        let q = quads[0];
        // top (16) + ascent (14) - offset (13) = 17, thickness 1.
        assert!(approx(q.x0, 0.0) && approx(q.x1, 48.0), "{q:?}");
        assert!(approx(q.y0, 17.0) && approx(q.y1, 18.0), "{q:?}");

        let thick = underline_quads(
            UnderlineStyle::Single,
            2,
            Metrics {
                stroke_size: 40.0,
                ..NORMAL
            },
        );
        assert!(approx(thick[0].y0, 16.0) && approx(thick[0].y1, 32.0));
    }

    /// Quad positions only, in emission order.
    fn positions(quads: &[Quad]) -> Vec<[f32; 4]> {
        quads.iter().map(|q| [q.x0, q.y0, q.x1, q.y1]).collect()
    }

    /// Metrics whose old dotted pitch (`2 * stroke` = 6) does not divide the
    /// 8 px cell, so a pattern anchored at the run start (the previous
    /// behaviour) drifts relative to the cell grid when a run splits.
    const STROKE_3: Metrics = Metrics {
        underline_offset: -1.0,
        stroke_size: 3.0,
        ..NORMAL
    };

    #[test]
    fn patterned_styles_ignore_run_boundaries() {
        let red = default_colors().with_color(TerminalColor::Red);
        let green = default_colors().with_color(TerminalColor::Green);
        for (label, m) in [("normal", NORMAL), ("stroke 3", STROKE_3)] {
            for style in PATTERNED {
                let whole = row_one_quads(
                    make_run_line(&[(6, red)], decorations(style), LineWidth::Normal),
                    m,
                );
                let split = row_one_quads(
                    make_run_line(
                        &[(2, red), (4, green)],
                        decorations(style),
                        LineWidth::Normal,
                    ),
                    m,
                );
                assert_eq!(
                    positions(&whole),
                    positions(&split),
                    "{style:?} / {label}: run boundaries changed the pattern"
                );
            }
        }
    }

    #[test]
    fn solid_styles_cover_the_same_area_across_run_boundaries() {
        let red = default_colors().with_color(TerminalColor::Red);
        let green = default_colors().with_color(TerminalColor::Green);
        for style in [UnderlineStyle::Single, UnderlineStyle::Double] {
            let whole = row_one_quads(
                make_run_line(&[(6, red)], decorations(style), LineWidth::Normal),
                NORMAL,
            );
            let split = row_one_quads(
                make_run_line(
                    &[(2, red), (4, green)],
                    decorations(style),
                    LineWidth::Normal,
                ),
                NORMAL,
            );
            let lines_per_run = whole.len();
            assert_eq!(split.len(), 2 * lines_per_run, "{style:?}");
            for (i, w) in whole.iter().enumerate() {
                let first = split[i];
                let second = split[lines_per_run + i];
                assert!(
                    approx(first.y0, w.y0) && approx(first.y1, w.y1),
                    "{style:?}"
                );
                assert!(
                    approx(second.y0, w.y0) && approx(second.y1, w.y1),
                    "{style:?}"
                );
                assert!(approx(first.x0, w.x0) && approx(first.x1, second.x0));
                assert!(approx(second.x1, w.x1), "{style:?}");
            }
        }
    }

    #[test]
    fn double_width_row_scales_the_pattern_with_the_drawn_cell() {
        let normal = |style| {
            row_one_quads(
                make_run_line(
                    &[(3, default_colors())],
                    decorations(style),
                    LineWidth::Normal,
                ),
                NORMAL,
            )
        };
        let wide = |style| {
            row_one_quads(
                make_run_line(
                    &[(3, default_colors())],
                    decorations(style),
                    LineWidth::DoubleWidth,
                ),
                NORMAL,
            )
        };

        // Dashed: the drawn cell is 16 px, so q = 4 and the dashes are
        // [0, 4) and [12, 16) in every cell.
        let dashes = wide(UnderlineStyle::Dashed);
        assert_eq!(dashes.len(), 6);
        for (cell, pair) in dashes.as_chunks::<2>().0.iter().enumerate() {
            let cx = 16.0 * gl_f32(cell);
            assert!(
                approx(pair[0].x0, cx) && approx(pair[0].x1, cx + 4.0),
                "{pair:?}"
            );
            assert!(
                approx(pair[1].x0, cx + 12.0) && approx(pair[1].x1, cx + 16.0),
                "{pair:?}"
            );
        }

        // Dotted: twice the dots per cell on a double-width row.
        assert_eq!(normal(UnderlineStyle::Dotted).len(), 3 * 4);
        assert_eq!(wide(UnderlineStyle::Dotted).len(), 3 * 8);

        // Curly: strip width is cw / CURLY_SEGMENTS, and the wave spans
        // the whole drawn width.
        let curly = wide(UnderlineStyle::Curly);
        assert_eq!(curly.len(), 3 * CURLY_SEGMENTS);
        assert!(approx(curly[0].x1 - curly[0].x0, 2.0));
        assert!(approx(curly[curly.len() - 1].x1, 48.0));
        let curly_normal = normal(UnderlineStyle::Curly);
        assert!(approx(curly_normal[0].x1 - curly_normal[0].x0, 1.0));
    }

    #[test]
    fn double_lines_do_not_overlap_when_they_fit() {
        let quads = underline_quads(UnderlineStyle::Double, 3, NORMAL);
        assert_eq!(quads.len(), 2);
        let (upper, lower) = (quads[0], quads[1]);
        assert!(upper.y1 <= lower.y0, "{upper:?} overlaps {lower:?}");
        // Thickness 1, so the gap is thickness + 1.
        assert!(approx(lower.y0 - upper.y1, 2.0), "{upper:?} {lower:?}");
        assert!(approx(upper.x0, 0.0) && approx(upper.x1, 24.0));
        assert!(approx(lower.x0, 0.0) && approx(lower.x1, 24.0));
    }

    #[test]
    fn double_lower_line_moves_up_to_sit_on_the_cell_bottom() {
        // Raw position 24 (offset -10): the lower line cannot fit below it.
        let m = Metrics {
            underline_offset: -10.0,
            ..NORMAL
        };
        let quads = underline_quads(UnderlineStyle::Double, 3, m);
        let (upper, lower) = (quads[0], quads[1]);
        assert!(
            approx(lower.y1, 32.0),
            "lower line ends at the bottom: {lower:?}"
        );
        assert!(approx(lower.y0 - upper.y1, 2.0), "{upper:?} {lower:?}");
        assert!(upper.y1 <= lower.y0);
    }

    #[test]
    fn curly_is_continuous_across_cell_boundaries() {
        let quads = underline_quads(UnderlineStyle::Curly, 4, NORMAL);
        assert_eq!(quads.len(), 4 * CURLY_SEGMENTS);
        for cell in 0..3 {
            let last = quads[(cell + 1) * CURLY_SEGMENTS - 1];
            let next = quads[(cell + 1) * CURLY_SEGMENTS];
            assert!(
                approx(last.x1, next.x0),
                "gap between cells {cell} and {}",
                cell + 1
            );
            assert!(
                approx(last.y0, next.y0) && approx(last.y1, next.y1),
                "cell {cell} ends at {last:?} but the next starts at {next:?}"
            );
        }
        // Every cell is the same wave, and the wave moves.
        for cell in 1..4 {
            for k in 0..CURLY_SEGMENTS {
                let (a, b) = (quads[k], quads[cell * CURLY_SEGMENTS + k]);
                assert!(approx(a.y0, b.y0) && approx(a.y1, b.y1));
            }
        }
        let lowest = quads.iter().map(|q| q.y0).fold(f32::MAX, f32::min);
        let highest = quads.iter().map(|q| q.y0).fold(f32::MIN, f32::max);
        assert!(highest - lowest > 1.0, "wave is flat: {lowest}..{highest}");
    }

    #[test]
    fn dashed_dashes_join_across_cell_boundaries() {
        let quads = underline_quads(UnderlineStyle::Dashed, 3, NORMAL);
        assert_eq!(quads.len(), 6);
        for (cell, pair) in quads.as_chunks::<2>().0.iter().enumerate() {
            let left = 8.0 * gl_f32(cell);
            assert!(
                approx(pair[0].x0, left),
                "first dash starts at the cell's left edge"
            );
            assert!(
                approx(pair[1].x1, left + 8.0),
                "last dash ends at the cell's right edge"
            );
        }
        for cell in 0..2 {
            assert!(approx(quads[cell * 2 + 1].x1, quads[(cell + 1) * 2].x0));
        }
    }

    #[test]
    fn dotted_dots_are_evenly_spaced_per_cell() {
        let quads = underline_quads(UnderlineStyle::Dotted, 2, NORMAL);
        // cw = 8, t = 1: four 1px dots in 2px slots, at offsets 1, 3, 5, 7.
        assert_eq!(quads.len(), 8);
        for (i, q) in quads.iter().enumerate() {
            let expected = 2.0f32.mul_add(gl_f32(i % 4), 8.0f32.mul_add(gl_f32(i / 4), 1.0));
            assert!(
                approx(q.x0, expected) && approx(q.x1, expected + 1.0),
                "{q:?}"
            );
        }
    }

    /// A line with a single run whose glyphs have the given cell widths.
    fn make_wide_line(
        widths: &[usize],
        flags: FontDecorationFlags,
        lw: LineWidth,
    ) -> Arc<ShapedLine> {
        use crate::gui::font_manager::FaceId;
        let mut col = 0;
        let glyphs = widths
            .iter()
            .map(|&cell_width| {
                let glyph = ShapedGlyph {
                    glyph_id: 36,
                    x_px: gl_f32(col) * 8.0,
                    y_offset: 0.0,
                    face_id: FaceId::PrimaryRegular,
                    is_color: false,
                    cell_width,
                    source_char: '\0',
                };
                col += cell_width;
                glyph
            })
            .collect();
        Arc::new(ShapedLine {
            runs: vec![ShapedRun {
                glyphs,
                col_start: 0,
                style: crate::gui::font_manager::GlyphStyle::new(false, false),
                font_weight: FontWeight::Normal,
                font_decorations: flags,
                colors: default_colors(),
                url: None,
                blink: BlinkState::None,
                block: None,
            }],
            line_width: lw,
        })
    }

    fn strikethrough() -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Strikethrough);
        flags
    }

    #[test]
    fn zero_cell_height_emits_no_decoration_quads() {
        let m = Metrics {
            cell_height: 0,
            ..NORMAL
        };
        for lw in [
            LineWidth::Normal,
            LineWidth::DoubleWidth,
            LineWidth::DoubleHeightTop,
            LineWidth::DoubleHeightBottom,
        ] {
            for style in ALL_STYLES {
                let line = make_run_line(&[(4, default_colors())], decorations(style), lw);
                assert!(
                    row_one_quads(line, m).is_empty(),
                    "{style:?} on {lw:?} drew with a zero-height cell"
                );
            }
            let line = make_run_line(&[(4, default_colors())], strikethrough(), lw);
            assert!(
                row_one_quads(line, m).is_empty(),
                "strikethrough on {lw:?} drew with a zero-height cell"
            );
        }
    }

    /// Realistic metrics for a 16 px cell: the underline sits two pixels
    /// below the baseline (row y 14) and the strikethrough above the middle.
    const REALISTIC: Metrics = Metrics {
        cell_width: 8,
        cell_height: 16,
        ascent: 12.0,
        underline_offset: -2.0,
        strikeout_offset: 5.0,
        stroke_size: 1.0,
    };

    /// The same font with every vertical metric doubled, as the glyphs are on
    /// a DECDHL pair.
    const REALISTIC_DOUBLED: Metrics = Metrics {
        cell_width: 8,
        cell_height: 32,
        ascent: 24.0,
        underline_offset: -4.0,
        strikeout_offset: 10.0,
        stroke_size: 2.0,
    };

    /// The doubled-box layout clipped to `[lo, hi)`, as expected positions.
    fn clipped(quads: &[Quad], lo: f32, hi: f32) -> Vec<[f32; 4]> {
        quads
            .iter()
            .filter_map(|q| {
                let (y0, y1) = (q.y0.max(lo), q.y1.min(hi));
                (y1 > y0).then_some([q.x0, y0, q.x1, y1])
            })
            .collect()
    }

    fn assert_positions_eq(actual: &[Quad], expected: &[[f32; 4]], what: &str) {
        assert_eq!(actual.len(), expected.len(), "{what}: quad count");
        for (a, e) in actual.iter().zip(expected) {
            assert!(
                approx(a.x0, e[0])
                    && approx(a.y0, e[1])
                    && approx(a.x1, e[2])
                    && approx(a.y1, e[3]),
                "{what}: {a:?} != {e:?}"
            );
        }
    }

    /// Decorations of a DECDHL pair on rows 0 (top half) and 1 (bottom half),
    /// returned as `(top_half, bottom_half)`.
    fn dhl_halves(flags: FontDecorationFlags, m: Metrics) -> (Vec<Quad>, Vec<Quad>) {
        let half = |lw| make_run_line(&[(5, default_colors())], flags, lw);
        let quads = deco_for(
            &[
                half(LineWidth::DoubleHeightTop),
                half(LineWidth::DoubleHeightBottom),
            ],
            m,
        );
        let ch = gl_f32_u32(m.cell_height);
        let (top, bottom): (Vec<Quad>, Vec<Quad>) = quads.into_iter().partition(|q| q.y0 < ch);
        (top, bottom)
    }

    /// The doubled-box reference for `flags`: a double-width row (same
    /// horizontal scale as DECDHL) laid out with doubled vertical metrics.
    fn doubled_box_reference(flags: FontDecorationFlags) -> Vec<Quad> {
        deco_for(
            &[make_run_line(
                &[(5, default_colors())],
                flags,
                LineWidth::DoubleWidth,
            )],
            REALISTIC_DOUBLED,
        )
    }

    #[test]
    fn double_height_halves_are_the_doubled_box_clipped_to_each_half() {
        let ch = 16.0;
        let mut cases: Vec<(String, FontDecorationFlags)> = ALL_STYLES
            .iter()
            .map(|&style| (format!("{style:?}"), decorations(style)))
            .collect();
        cases.push(("strikethrough".to_owned(), strikethrough()));

        for (label, flags) in cases {
            let reference = doubled_box_reference(flags);
            assert!(!reference.is_empty(), "{label}: empty reference");
            let (top, bottom) = dhl_halves(flags, REALISTIC);

            assert_positions_eq(&top, &clipped(&reference, 0.0, ch), &format!("{label} top"));
            assert_positions_eq(
                &bottom,
                &clipped(&reference, ch, 2.0 * ch),
                &format!("{label} bottom"),
            );
            // Nothing leaves its own half, and nothing is degenerate.
            for q in &top {
                assert!(
                    q.y0 >= -EPS && q.y1 <= ch + EPS && q.y1 > q.y0,
                    "{label}: {q:?}"
                );
            }
            for q in &bottom {
                assert!(
                    q.y0 >= ch - EPS && q.y1 <= 2.0f32.mul_add(ch, EPS) && q.y1 > q.y0,
                    "{label}: {q:?}"
                );
            }
        }
    }

    #[test]
    fn double_height_underline_lands_on_the_half_where_the_glyph_underline_falls() {
        // Doubled: baseline at 24, underline 4 px below it, 2 px thick: y 28..30
        // of the pair, which is the bottom half's row y 12..14.
        let (top, bottom) = dhl_halves(decorations(UnderlineStyle::Single), REALISTIC);
        assert!(top.is_empty(), "underline drew on the top half: {top:?}");
        assert_eq!(bottom.len(), 1);
        let q = bottom[0];
        assert!(
            approx(q.y0, 16.0 + 12.0) && approx(q.y1, 16.0 + 14.0),
            "{q:?}"
        );
        assert!(approx(q.x0, 0.0) && approx(q.x1, 5.0 * 16.0), "{q:?}");

        // Doubled strikethrough: y 14..16, entirely in the top half.
        let (top, bottom) = dhl_halves(strikethrough(), REALISTIC);
        assert!(
            bottom.is_empty(),
            "strikethrough drew on the bottom half: {bottom:?}"
        );
        assert_eq!(top.len(), 1);
        assert!(
            approx(top[0].y0, 14.0) && approx(top[0].y1, 16.0),
            "{:?}",
            top[0]
        );
    }

    #[test]
    fn double_height_quad_on_the_boundary_is_split_across_the_halves() {
        // Raw underline y = 24 - 2 * 4.5 = 15, doubled stroke 2: [15, 17).
        let m = Metrics {
            underline_offset: 4.5,
            ..REALISTIC
        };
        let (top, bottom) = dhl_halves(decorations(UnderlineStyle::Single), m);
        assert_eq!(top.len(), 1, "{top:?}");
        assert_eq!(bottom.len(), 1, "{bottom:?}");
        assert!(
            approx(top[0].y0, 15.0) && approx(top[0].y1, 16.0),
            "{:?}",
            top[0]
        );
        assert!(
            approx(bottom[0].y0, 16.0) && approx(bottom[0].y1, 17.0),
            "{:?}",
            bottom[0]
        );
        assert!(approx(top[0].x0, bottom[0].x0) && approx(top[0].x1, bottom[0].x1));
    }

    #[test]
    fn double_height_patterns_are_identical_between_the_halves_except_for_the_clip() {
        // Curly straddles the boundary, so each half carries only the strips
        // of the wave that reach it; together they are the whole wave.
        let m = Metrics {
            underline_offset: 4.5,
            ..REALISTIC
        };
        let flags = decorations(UnderlineStyle::Curly);
        let reference = deco_for(
            &[make_run_line(
                &[(5, default_colors())],
                flags,
                LineWidth::DoubleWidth,
            )],
            Metrics {
                underline_offset: 9.0,
                ..REALISTIC_DOUBLED
            },
        );
        let (top, bottom) = dhl_halves(flags, m);
        assert!(!top.is_empty() && !bottom.is_empty());
        assert_eq!(reference.len(), 5 * CURLY_SEGMENTS);
        for strip in &reference {
            let in_top = top
                .iter()
                .any(|q| approx(q.x0, strip.x0) && approx(q.x1, strip.x1));
            let in_bottom = bottom
                .iter()
                .any(|q| approx(q.x0, strip.x0) && approx(q.x1, strip.x1));
            assert!(in_top || in_bottom, "strip {strip:?} is in neither half");
        }
        let covered = |quads: &[Quad], lo: f32, hi: f32| {
            let want = clipped(&reference, lo, hi);
            assert_positions_eq(quads, &want, "half");
        };
        covered(&top, 0.0, 16.0);
        covered(&bottom, 16.0, 32.0);
    }

    #[test]
    fn two_column_glyphs_get_patterns_anchored_like_single_width_cells() {
        for style in ALL_STYLES {
            let flags = decorations(style);
            for (widths, cells) in [(&[2][..], 2), (&[1, 2][..], 3), (&[2, 1, 2][..], 5)] {
                let wide = row_one_quads(make_wide_line(widths, flags, LineWidth::Normal), NORMAL);
                let narrow = underline_quads(style, cells, NORMAL);
                assert_eq!(
                    positions(&wide),
                    positions(&narrow),
                    "{style:?} {widths:?}: a two-column glyph changed the pattern"
                );
                let right = wide.iter().map(|q| q.x1).fold(f32::MIN, f32::max);
                assert!(
                    approx(right, 8.0 * gl_f32(cells)),
                    "{style:?} {widths:?}: pattern ends at {right}"
                );
            }
        }
    }

    #[test]
    fn curly_strips_tile_each_cell_without_rounding_gaps() {
        // Adjacent strips must share an x edge bit-for-bit and the first strip
        // of a cell must start exactly on the cell origin, for cell widths
        // that do not divide evenly into the strip count.
        for cell_width in [3_u32, 7, 11, 100] {
            let m = Metrics {
                cell_width,
                ..NORMAL
            };
            let cw = gl_f32_u32(cell_width);
            let quads = underline_quads(UnderlineStyle::Curly, 4, m);
            assert_eq!(quads.len(), 4 * CURLY_SEGMENTS, "cell width {cell_width}");
            for (cell, strips) in quads.as_chunks::<CURLY_SEGMENTS>().0.iter().enumerate() {
                assert_eq!(
                    strips[0].x0.to_bits(),
                    cw.mul_add(gl_f32(cell), 0.0).to_bits(),
                    "cell {cell} does not start on its origin at width {cell_width}"
                );
                for pair in strips.windows(2) {
                    assert_eq!(
                        pair[0].x1.to_bits(),
                        pair[1].x0.to_bits(),
                        "strip gap in cell {cell} at width {cell_width}"
                    );
                }
            }
        }
    }

    /// The strip edges of a curly underline are `cx + cw * (k + 1) / 8` as one
    /// fused multiply-add, where `cx` is the cell origin.  The final edge of a
    /// cell is computed as a plain add; it must still be bit-identical to the
    /// fused form for fractional cell widths and offsets.
    #[test]
    fn curly_strip_edges_are_bit_identical_to_the_fused_formula() {
        for cell_width in [7.3_f32, 9.75, 13.0] {
            for x0 in [0.0_f32, 5.5, 123.25] {
                let cells = 3;
                let params = UnderlineParams {
                    x0,
                    x1: cell_width.mul_add(gl_f32(cells), x0),
                    top: 0.0,
                    cell_height: 16.0,
                    cell_width,
                    raw_y: 13.0,
                    stroke: 1.0,
                    color: [1.0, 0.0, 0.0, 1.0],
                };
                let mut deco = Vec::new();
                push_curly_underline(&mut deco, &params, 13.0, 1.0);
                let quads = decode_quads(&deco);
                assert_eq!(quads.len(), cells * CURLY_SEGMENTS);

                for cell in 0..cells {
                    let cx = cell_width.mul_add(gl_f32(cell), x0);
                    let mut start = cx;
                    for k in 0..CURLY_SEGMENTS {
                        let end = cell_width.mul_add(gl_f32(k + 1) / 8.0, cx);
                        let q = quads[cell * CURLY_SEGMENTS + k];
                        assert_eq!(
                            (q.x0.to_bits(), q.x1.to_bits()),
                            (start.to_bits(), end.to_bits()),
                            "cell {cell} strip {k} at width {cell_width}, x0 {x0}"
                        );
                        start = end;
                    }
                }
            }
        }
    }

    #[test]
    fn dotted_offsets_beyond_the_stack_cache_match_those_within_it() {
        // Cell width 100 with a 1 px stroke gives 50 dots of 1 px in 2 px
        // slots, more than the per-run offset cache holds, so dots on both
        // sides of the cache boundary must land where the formula puts them.
        let m = Metrics {
            cell_width: 100,
            ..NORMAL
        };
        let quads = underline_quads(UnderlineStyle::Dotted, 2, m);
        assert_eq!(quads.len(), 2 * 50);
        for (idx, q) in quads.iter().enumerate() {
            let (cell, dot) = (idx / 50, idx % 50);
            let expected = 100.0f32.mul_add(gl_f32(cell), 2.0f32.mul_add(gl_f32(dot), 1.0));
            assert!(
                approx(q.x0, expected) && approx(q.x1, expected + 1.0),
                "cell {cell} dot {dot}: {q:?}, expected x0 {expected}"
            );
        }
    }

    #[test]
    fn tiny_cells_keep_every_style_inside_the_box_without_degenerate_quads() {
        for height in [2_u32, 3, 4] {
            for stroke in [1.0, 3.0, 40.0] {
                let m = Metrics {
                    cell_height: height,
                    ascent: gl_f32_u32(height) - 1.0,
                    underline_offset: -1.0,
                    strikeout_offset: 1.0,
                    stroke_size: stroke,
                    ..NORMAL
                };
                let ch = gl_f32_u32(height);
                for style in ALL_STYLES {
                    let quads = underline_quads(style, 4, m);
                    assert_inside(
                        &quads,
                        0.0,
                        32.0,
                        ch,
                        2.0 * ch,
                        &format!("{style:?} / height {height} / stroke {stroke}"),
                    );
                }
                let line =
                    make_run_line(&[(4, default_colors())], strikethrough(), LineWidth::Normal);
                assert_inside(
                    &row_one_quads(line, m),
                    0.0,
                    32.0,
                    ch,
                    2.0 * ch,
                    &format!("strikethrough / height {height} / stroke {stroke}"),
                );
                for (label, flags) in line_attribute_cases() {
                    let line = make_run_line(&[(4, default_colors())], flags, LineWidth::Normal);
                    assert_inside(
                        &row_one_quads(line, m),
                        0.0,
                        32.0,
                        ch,
                        2.0 * ch,
                        &format!("{label} / height {height} / stroke {stroke}"),
                    );
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    //  Overline and ideogram lines
    // -----------------------------------------------------------------------

    fn overline() -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.set_overline(Overline::On);
        flags
    }

    fn ideogram_underline(value: IdeogramUnderline) -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.set_ideogram_underline(value);
        flags
    }

    fn ideogram_overline(value: IdeogramOverline) -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.set_ideogram_overline(value);
        flags
    }

    /// Every attribute this module draws besides the SGR 4 underline styles.
    fn line_attribute_cases() -> [(&'static str, FontDecorationFlags); 5] {
        [
            ("overline", overline()),
            (
                "ideogram underline",
                ideogram_underline(IdeogramUnderline::Single),
            ),
            (
                "ideogram double underline",
                ideogram_underline(IdeogramUnderline::Double),
            ),
            (
                "ideogram overline",
                ideogram_overline(IdeogramOverline::Single),
            ),
            (
                "ideogram double overline",
                ideogram_overline(IdeogramOverline::Double),
            ),
        ]
    }

    fn quads_for(flags: FontDecorationFlags, m: Metrics) -> Vec<Quad> {
        row_one_quads(
            make_run_line(&[(6, default_colors())], flags, LineWidth::Normal),
            m,
        )
    }

    #[test]
    fn overline_is_one_stroke_thick_at_the_top_of_the_box() {
        let quads = quads_for(overline(), NORMAL);
        assert_eq!(quads.len(), 1);
        let q = quads[0];
        assert!(approx(q.x0, 0.0) && approx(q.x1, 48.0), "{q:?}");
        assert!(approx(q.y0, 16.0) && approx(q.y1, 17.0), "{q:?}");

        let thick = quads_for(
            overline(),
            Metrics {
                stroke_size: 3.0,
                ..NORMAL
            },
        );
        assert!(approx(thick[0].y0, 16.0) && approx(thick[0].y1, 19.0));
    }

    #[test]
    fn overline_ignores_the_underline_and_strikeout_positions() {
        for underline_offset in [-40.0, 13.0, 60.0] {
            let m = Metrics {
                underline_offset,
                strikeout_offset: underline_offset,
                ..NORMAL
            };
            let q = quads_for(overline(), m)[0];
            assert!(approx(q.y0, 16.0), "{q:?}");
        }
    }

    #[test]
    fn double_overline_mirrors_the_double_underline_from_the_top() {
        let quads = quads_for(
            ideogram_overline(IdeogramOverline::Double),
            Metrics {
                stroke_size: 2.0,
                ..NORMAL
            },
        );
        assert_eq!(quads.len(), 2);
        let (upper, lower) = (quads[0], quads[1]);
        // Stroke 2: lines of 2 px with a gap of stroke + 1 = 3 px.
        assert!(
            approx(upper.y0, 16.0) && approx(upper.y1, 18.0),
            "{upper:?}"
        );
        assert!(approx(lower.y0 - upper.y1, 3.0), "{upper:?} {lower:?}");
        assert!(approx(lower.y1 - lower.y0, 2.0), "{lower:?}");
        assert!(approx(upper.x0, 0.0) && approx(upper.x1, 48.0));
        assert!(approx(lower.x0, 0.0) && approx(lower.x1, 48.0));
    }

    #[test]
    fn ideogram_underline_lines_draw_like_underline_styles() {
        for (ideogram, style) in [
            (IdeogramUnderline::Single, UnderlineStyle::Single),
            (IdeogramUnderline::Double, UnderlineStyle::Double),
        ] {
            for m in [NORMAL, REALISTIC, STROKE_3] {
                assert_positions_eq(
                    &quads_for(ideogram_underline(ideogram), m),
                    &positions(&underline_quads(style, 6, m)),
                    &format!("{ideogram:?}"),
                );
            }
        }
    }

    #[test]
    fn ideogram_overlines_draw_like_overlines() {
        let single = positions(&quads_for(overline(), NORMAL));
        let double = positions(&quads_for(
            ideogram_overline(IdeogramOverline::Double),
            NORMAL,
        ));
        assert_eq!(double.len(), 2);
        assert_positions_eq(
            &quads_for(ideogram_overline(IdeogramOverline::Single), NORMAL),
            &single,
            "SGR 62",
        );
        // Together with SGR 53 the single overline is drawn once.
        let mut both = overline();
        both.set_ideogram_overline(IdeogramOverline::Single);
        assert_positions_eq(&quads_for(both, NORMAL), &single, "SGR 53 + 62");
        // A double overline already contains the single one.
        let mut both = overline();
        both.set_ideogram_overline(IdeogramOverline::Double);
        assert_positions_eq(&quads_for(both, NORMAL), &double, "SGR 53 + 63");
    }

    #[test]
    fn overline_and_ideogram_lines_use_the_foreground_not_sgr_58() {
        let fg = internal_color_to_gl(TerminalColor::Red, false, &mocha_colors());
        let sgr58 = internal_color_to_gl(TerminalColor::Green, false, &mocha_colors());
        assert_ne!(fg, sgr58);
        let colors = default_colors()
            .with_color(TerminalColor::Red)
            .with_underline_color(TerminalColor::Green);

        for (label, flags) in line_attribute_cases() {
            let quads = row_one_quads(
                make_run_line(&[(3, colors)], flags, LineWidth::Normal),
                NORMAL,
            );
            assert!(!quads.is_empty(), "{label}");
            for q in quads {
                assert_eq!(q.color, fg, "{label}");
            }
        }

        // SGR 58 still colours the SGR 4 underline.
        let underline = row_one_quads(
            make_run_line(
                &[(3, colors)],
                decorations(UnderlineStyle::Single),
                LineWidth::Normal,
            ),
            NORMAL,
        );
        assert_eq!(underline[0].color, sgr58);
    }

    #[test]
    fn underline_and_ideogram_underline_together_draw_both() {
        let green = default_colors()
            .with_color(TerminalColor::Red)
            .with_underline_color(TerminalColor::Green);
        let mut flags = decorations(UnderlineStyle::Single);
        flags.set_ideogram_underline(IdeogramUnderline::Single);
        flags.set_overline(Overline::On);
        let quads = row_one_quads(
            make_run_line(&[(3, green)], flags, LineWidth::Normal),
            NORMAL,
        );
        // Ideogram underline and overline (foreground), then the SGR 4
        // underline (its own colour) last so it is on top.
        assert_eq!(quads.len(), 3, "{quads:?}");
        let fg = internal_color_to_gl(TerminalColor::Red, false, &mocha_colors());
        let sgr58 = internal_color_to_gl(TerminalColor::Green, false, &mocha_colors());
        assert!(approx(quads[1].y0, 16.0), "{quads:?}");
        assert_eq!(quads[0].color, fg);
        assert_eq!(quads[1].color, fg);
        assert_eq!(quads[2].color, sgr58);
        assert!(approx(quads[0].y0, quads[2].y0) && approx(quads[0].y1, quads[2].y1));
    }

    #[test]
    fn overline_follows_decscnm_like_the_strikethrough() {
        let colour = |flags, inversion| {
            let line = make_run_line(&[(2, default_colors())], flags, LineWidth::Normal);
            deco_for_inversion(&[line], NORMAL, inversion)[0].color
        };
        let inverted = ScreenInversion::Reversed;
        assert_eq!(
            colour(overline(), inverted),
            colour(strikethrough(), inverted)
        );
        assert_ne!(
            colour(overline(), inverted),
            colour(overline(), ScreenInversion::Normal)
        );
    }

    #[test]
    fn overline_and_ideogram_lines_stay_inside_the_box_on_every_layout() {
        let cases: [(&str, Metrics); 4] = [
            ("normal", NORMAL),
            (
                "offset far above",
                Metrics {
                    underline_offset: 60.0,
                    ..NORMAL
                },
            ),
            (
                "stroke thicker than the cell",
                Metrics {
                    stroke_size: 40.0,
                    ..NORMAL
                },
            ),
            ("realistic", REALISTIC),
        ];
        for (label, m) in cases {
            let ch = gl_f32_u32(m.cell_height);
            for (name, flags) in line_attribute_cases() {
                assert_inside(
                    &quads_for(flags, m),
                    0.0,
                    48.0,
                    ch,
                    2.0 * ch,
                    &format!("{name} / {label}"),
                );
            }
        }
    }

    #[test]
    fn double_height_overline_halves_are_the_doubled_box_clipped() {
        let ch = 16.0;
        for (label, flags) in line_attribute_cases() {
            let reference = doubled_box_reference(flags);
            assert!(!reference.is_empty(), "{label}");
            let (top, bottom) = dhl_halves(flags, REALISTIC);
            assert_positions_eq(&top, &clipped(&reference, 0.0, ch), &format!("{label} top"));
            assert_positions_eq(
                &bottom,
                &clipped(&reference, ch, 2.0 * ch),
                &format!("{label} bottom"),
            );
        }
        // The overline sits at the top of the pair: only the top half draws.
        let (top, bottom) = dhl_halves(overline(), REALISTIC);
        assert_eq!(top.len(), 1);
        assert!(bottom.is_empty(), "{bottom:?}");
        assert!(
            approx(top[0].y0, 0.0) && approx(top[0].y1, 2.0),
            "{:?}",
            top[0]
        );
    }

    #[test]
    fn zero_cell_height_emits_no_overline_or_ideogram_quads() {
        let m = Metrics {
            cell_height: 0,
            ..NORMAL
        };
        for (label, flags) in line_attribute_cases() {
            let line = make_run_line(&[(4, default_colors())], flags, LineWidth::Normal);
            assert!(row_one_quads(line, m).is_empty(), "{label}");
        }
    }

    // -----------------------------------------------------------------------
    //  Frames and ellipses
    // -----------------------------------------------------------------------

    type Pixels = std::collections::BTreeSet<(i32, i32)>;

    fn whole(v: f32) -> i32 {
        v.round().approx_as::<i32>().unwrap_or(0)
    }

    fn pixels(quads: &[Quad]) -> Pixels {
        let mut out = Pixels::new();
        for q in quads {
            for y in whole(q.y0)..whole(q.y1) {
                for x in whole(q.x0)..whole(q.x1) {
                    out.insert((x, y));
                }
            }
        }
        out
    }

    fn framing(value: Framing) -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.set_framing(value);
        flags
    }

    /// The pixels of a frame over `[x0, x1) x [y0, y1)` with the given
    /// stroke, sides only where asked.
    fn frame_pixels(
        (x0, x1): (i32, i32),
        (y0, y1): (i32, i32),
        (tx, ty): (i32, i32),
        (left, right): (bool, bool),
    ) -> Pixels {
        let mut out = Pixels::new();
        for y in y0..y1 {
            for x in x0..x1 {
                let edge_y = y < y0 + ty || y >= y1 - ty;
                let edge_x = (left && x < x0 + tx) || (right && x >= x1 - tx);
                if edge_y || edge_x {
                    out.insert((x, y));
                }
            }
        }
        out
    }

    /// A line of runs `(cells, flags, colours)`.
    fn make_flagged_line(
        specs: &[(usize, FontDecorationFlags, StateColors)],
        lw: LineWidth,
    ) -> Arc<ShapedLine> {
        let mut col = 0;
        let mut runs = Vec::new();
        for &(cells, flags, colors) in specs {
            let mut run = make_run_line(&[(cells, colors)], flags, lw).runs[0].clone();
            run.col_start = col;
            col += cells;
            runs.push(run);
        }
        Arc::new(ShapedLine {
            runs,
            line_width: lw,
        })
    }

    fn framed_pixels(specs: &[(usize, FontDecorationFlags, StateColors)], m: Metrics) -> Pixels {
        pixels(&row_one_quads(
            make_flagged_line(specs, LineWidth::Normal),
            m,
        ))
    }

    fn framed() -> FontDecorationFlags {
        framing(Framing::Framed)
    }

    fn plain() -> FontDecorationFlags {
        FontDecorationFlags::empty()
    }

    #[test]
    fn a_single_framed_cell_is_a_closed_rectangle_on_the_cell_box() {
        let got = framed_pixels(&[(1, framed(), default_colors())], NORMAL);
        assert_eq!(got, frame_pixels((0, 8), (16, 32), (1, 1), (true, true)));
    }

    #[test]
    fn a_framed_region_has_sides_only_at_its_ends() {
        let got = framed_pixels(&[(4, framed(), default_colors())], NORMAL);
        assert_eq!(got, frame_pixels((0, 32), (16, 32), (1, 1), (true, true)));
    }

    #[test]
    fn a_framed_region_at_the_row_start_and_end_is_closed_there() {
        let start = framed_pixels(
            &[
                (2, framed(), default_colors()),
                (2, plain(), default_colors()),
            ],
            NORMAL,
        );
        assert_eq!(start, frame_pixels((0, 16), (16, 32), (1, 1), (true, true)));
        let end = framed_pixels(
            &[
                (2, plain(), default_colors()),
                (2, framed(), default_colors()),
            ],
            NORMAL,
        );
        assert_eq!(end, frame_pixels((16, 32), (16, 32), (1, 1), (true, true)));
    }

    #[test]
    fn two_framed_regions_are_two_separate_frames() {
        let got = framed_pixels(
            &[
                (2, framed(), default_colors()),
                (1, plain(), default_colors()),
                (2, framed(), default_colors()),
            ],
            NORMAL,
        );
        let mut want = frame_pixels((0, 16), (16, 32), (1, 1), (true, true));
        want.extend(frame_pixels((24, 40), (16, 32), (1, 1), (true, true)));
        assert_eq!(got, want);
    }

    #[test]
    fn a_framed_run_next_to_an_encircled_or_decorated_run_is_closed_on_that_side() {
        let mut underlined = decorations(UnderlineStyle::Single);
        underlined.set_framing(Framing::None);
        for neighbour in [framing(Framing::Encircled), underlined, plain()] {
            let got = pixels(&row_one_quads(
                make_flagged_line(
                    &[
                        (2, framed(), default_colors()),
                        (2, neighbour, default_colors()),
                    ],
                    LineWidth::Normal,
                ),
                NORMAL,
            ));
            for y in 17..31 {
                assert!(got.contains(&(15, y)), "right edge missing at y {y}");
            }
        }
    }

    #[test]
    fn splitting_a_framed_region_into_runs_does_not_change_the_frame() {
        let red = default_colors().with_color(TerminalColor::Red);
        let green = default_colors().with_color(TerminalColor::Green);
        let mut italic = framed();
        italic.insert(FontDecorations::Italic);
        let one = framed_pixels(&[(6, framed(), default_colors())], NORMAL);
        let colours = framed_pixels(
            &[(2, framed(), red), (1, framed(), green), (3, framed(), red)],
            NORMAL,
        );
        let attributes = framed_pixels(
            &[
                (1, framed(), default_colors()),
                (4, italic, default_colors()),
                (1, framed(), default_colors()),
            ],
            NORMAL,
        );
        let every_cell = framed_pixels(
            &(0..6)
                .map(|_| (1, framed(), default_colors()))
                .collect::<Vec<_>>(),
            NORMAL,
        );
        assert_eq!(one, frame_pixels((0, 48), (16, 32), (1, 1), (true, true)));
        assert_eq!(colours, one, "colour split");
        assert_eq!(attributes, one, "attribute split");
        assert_eq!(every_cell, one, "one run per cell");
    }

    #[test]
    fn a_frame_takes_the_foreground_not_sgr_58() {
        let colors = default_colors()
            .with_color(TerminalColor::Red)
            .with_underline_color(TerminalColor::Green);
        let fg = internal_color_to_gl(TerminalColor::Red, false, &mocha_colors());
        for flags in [framed(), framing(Framing::Encircled)] {
            let quads = row_one_quads(
                make_run_line(&[(3, colors)], flags, LineWidth::Normal),
                NORMAL,
            );
            assert!(!quads.is_empty());
            for q in &quads {
                assert_eq!(q.color, fg, "{flags:?}");
            }
        }
    }

    #[test]
    fn a_framed_double_width_row_has_sides_scaled_with_the_cells() {
        let got = pixels(&row_one_quads(
            make_run_line(&[(3, default_colors())], framed(), LineWidth::DoubleWidth),
            NORMAL,
        ));
        assert_eq!(got, frame_pixels((0, 48), (16, 32), (2, 1), (true, true)));
    }

    #[test]
    fn a_framed_double_height_pair_is_one_frame_split_across_the_halves() {
        let (top, bottom) = dhl_halves(framed(), REALISTIC);
        // Five cells of 16 px, vertical stroke doubled to 2 px.
        let whole_frame = frame_pixels((0, 80), (0, 32), (2, 2), (true, true));
        assert_eq!(
            pixels(&top),
            whole_frame.iter().copied().filter(|p| p.1 < 16).collect()
        );
        assert_eq!(
            pixels(&bottom),
            whole_frame.iter().copied().filter(|p| p.1 >= 16).collect()
        );
    }

    #[test]
    fn frames_and_ellipses_stay_inside_the_box_on_tiny_cells() {
        for height in [2_u32, 3, 4, 5] {
            for stroke in [1.0, 3.0, 40.0] {
                let m = Metrics {
                    cell_height: height,
                    ascent: gl_f32_u32(height) - 1.0,
                    stroke_size: stroke,
                    ..NORMAL
                };
                let ch = gl_f32_u32(height);
                for lw in [LineWidth::Normal, LineWidth::DoubleWidth] {
                    let right = if lw == LineWidth::Normal { 32.0 } else { 64.0 };
                    for (label, flags) in [
                        ("framed", framed()),
                        ("encircled", framing(Framing::Encircled)),
                    ] {
                        let line = make_run_line(&[(4, default_colors())], flags, lw);
                        assert_inside(
                            &row_one_quads(line, m),
                            0.0,
                            right,
                            ch,
                            2.0 * ch,
                            &format!("{label} / {lw:?} / height {height} / stroke {stroke}"),
                        );
                    }
                }
            }
        }
    }

    /// The quads of one encircled line whose characters are `widths` cells.
    fn ellipse_quads(widths: &[usize], m: Metrics) -> Vec<Quad> {
        row_one_quads(
            make_wide_line(widths, framing(Framing::Encircled), LineWidth::Normal),
            m,
        )
    }

    #[test]
    fn an_ellipse_is_a_closed_symmetric_ring_inside_its_box() {
        let m = REALISTIC;
        for (label, widths) in [("narrow", &[1][..]), ("wide", &[2][..])] {
            let cells = widths[0];
            let (w, h) = (8 * i32::try_from(cells).unwrap_or(1), 16);
            let quads = ellipse_quads(widths, m);
            assert_inside(&quads, 0.0, gl_f32(cells) * 8.0, 16.0, 32.0, label);
            let got: Pixels = pixels(&quads)
                .into_iter()
                .map(|(x, y)| (x, y - 16))
                .collect();

            for &(x, y) in &got {
                assert!(
                    got.contains(&(w - 1 - x, y)) && got.contains(&(x, h - 1 - y)),
                    "{label}: ({x}, {y}) has no mirror"
                );
            }
            // Between the top and bottom stroke every row has ring on both
            // sides of the centre.
            for y in 1..h - 1 {
                assert!(
                    got.iter().any(|&(x, yy)| yy == y && x < w / 2)
                        && got.iter().any(|&(x, yy)| yy == y && x >= w / 2),
                    "{label}: row {y} is open"
                );
            }
            // The top and bottom rows are covered, and the middle is hollow.
            assert!(got.iter().any(|&(_, y)| y == 0) && got.iter().any(|&(_, y)| y == h - 1));
            assert!(!got.contains(&(w / 2, h / 2)), "{label}: centre is filled");
        }
    }

    #[test]
    fn every_character_gets_its_own_ellipse() {
        // Characters of one, two and one cells: [0, 8), [8, 24), [24, 32).
        let quads = ellipse_quads(&[1, 2, 1], NORMAL);
        let bounds = [(0.0, 8.0), (8.0, 24.0), (24.0, 32.0)];
        for q in &quads {
            assert!(
                bounds
                    .iter()
                    .any(|&(l, r)| q.x0 >= l - EPS && q.x1 <= r + EPS),
                "{q:?} crosses a character boundary"
            );
        }
        for (l, r) in bounds {
            let own: Vec<Quad> = quads
                .iter()
                .copied()
                .filter(|q| q.x0 >= l - EPS && q.x1 <= r + EPS)
                .collect();
            assert!(!own.is_empty(), "no ellipse in [{l}, {r})");
            let got = pixels(&own);
            let alone = pixels(&ellipse_quads(
                &[usize::try_from(whole(r - l) / 8).unwrap_or(1)],
                NORMAL,
            ));
            let shifted: Pixels = alone.into_iter().map(|(x, y)| (x + whole(l), y)).collect();
            assert_eq!(
                got, shifted,
                "ellipse in [{l}, {r}) differs from a lone one"
            );
        }
    }

    #[test]
    fn an_ellipse_does_not_depend_on_how_its_characters_split_into_runs() {
        let red = default_colors().with_color(TerminalColor::Red);
        let encircled = framing(Framing::Encircled);
        let one = pixels(&row_one_quads(
            make_run_line(&[(3, default_colors())], encircled, LineWidth::Normal),
            NORMAL,
        ));
        let split = pixels(&row_one_quads(
            make_flagged_line(
                &[(1, encircled, default_colors()), (2, encircled, red)],
                LineWidth::Normal,
            ),
            NORMAL,
        ));
        assert_eq!(one, split);
    }

    #[test]
    fn an_encircled_double_height_pair_is_one_ellipse_split_across_the_halves() {
        let (top, bottom) = dhl_halves(framing(Framing::Encircled), REALISTIC);
        assert!(top.iter().all(|q| q.y0 >= -EPS && q.y1 <= 16.0 + EPS));
        assert!(
            bottom
                .iter()
                .all(|q| q.y0 >= 16.0 - EPS && q.y1 <= 32.0 + EPS)
        );
        let mut reference = Vec::new();
        let m = FrameMetrics {
            box_top: 0.0,
            box_height: 32.0,
            ty: 2.0,
            tx: 2.0,
        };
        for cell in 0..5 {
            let x0 = 16.0 * gl_f32(cell);
            push_ellipse(&mut reference, &m, (x0, x0 + 16.0), [0.0; 4]);
        }
        let mut both = pixels(&top);
        both.extend(pixels(&bottom));
        assert_eq!(both, pixels(&decode_quads(&reference)));
    }

    #[test]
    fn zero_cell_height_emits_no_frame_or_ellipse() {
        let m = Metrics {
            cell_height: 0,
            ..NORMAL
        };
        for flags in [framed(), framing(Framing::Encircled)] {
            for lw in [
                LineWidth::Normal,
                LineWidth::DoubleWidth,
                LineWidth::DoubleHeightTop,
                LineWidth::DoubleHeightBottom,
            ] {
                let line = make_run_line(&[(3, default_colors())], flags, lw);
                assert!(row_one_quads(line, m).is_empty(), "{flags:?} on {lw:?}");
            }
        }
    }
}
