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
    Concealment, FontDecorationFlags, FontDecorations, Framing, IdeogramOverline,
    IdeogramUnderline, Overline, UnderlineStyle,
};
use freminal_terminal_emulator::LineWidth;

use super::super::{
    colors::internal_color_to_gl,
    shaping::{ShapedLine, ShapedRun},
};
use super::vertex::{
    BackgroundFrame, BlockDecorationGeometry, QUAD_FLOATS, QuadBounds, effective_fg,
    for_each_character, gl_f32, gl_f32_u32, push_quad, quad_bounds, quad_vertices, run_col_count,
    x_scale,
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
    y_top: f32,
    line_width: LineWidth,
) {
    // Concealed text draws no decoration: not an underline, a strikethrough,
    // a line, a frame or a stress dot. Its background is drawn elsewhere.
    if run.concealment == Concealment::Concealed {
        return;
    }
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
        // Its characters still carry their own ellipses and dots.
        if run.font_decorations.has_framing() || run.font_decorations.has_stress_marking() {
            push_block_row_marks(deco, frame, run, y_top, line_width);
        }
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

    if run.block.is_some() {
        if run.font_decorations.has_framing() || run.font_decorations.has_stress_marking() {
            push_block_row_marks(deco, frame, run, y_top, line_width);
        }
    } else if run.font_decorations.has_stress_marking() {
        push_run_stress(deco, frame, run, y_top, line_width);
    }
}

/// Push the frame or ellipses of every ordinary run of `line` that has them.
///
/// Called once for a row with framing, after its runs' other decorations; a
/// run's neighbours are the entries either side of it, so no run is searched
/// for.  Text sizing blocks are drawn by [`push_block_row_marks`] instead.
#[inline(never)]
pub(super) fn push_row_framing(
    deco: &mut Vec<f32>,
    frame: &BackgroundFrame<'_>,
    line: &ShapedLine,
    y_top: f32,
    line_width: LineWidth,
) {
    for (index, run) in line.runs.iter().enumerate() {
        if run.block.is_none()
            && run.concealment == Concealment::Visible
            && run.font_decorations.has_framing()
        {
            push_run_framing(deco, frame, (line, index), y_top, line_width);
        }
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

/// The row layout and stroke metrics the frame, ellipse and stress dot are
/// drawn with, or `None` when the cell has no area.
fn frame_metrics(
    frame: &BackgroundFrame<'_>,
    y_top: f32,
    line_width: LineWidth,
) -> Option<(RowLayout, FrameMetrics)> {
    let cell_height = gl_f32_u32(frame.cell_height);
    let layout = RowLayout::new(line_width, y_top, cell_height);
    let box_height = cell_height * layout.y_scale;
    if box_height <= 0.0 || gl_f32_u32(frame.cell_width) <= 0.0 {
        return None;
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
        tx: (frame.stroke_size * x_scale(line_width)).max(1.0),
    };
    Some((layout, metrics))
}

/// Push the stress dot (SGR 64) of every character of `run`.
///
/// The dot is a filled disc (a square under three pixels across) of diameter
/// `max(2 * stroke, 2)`, scaled with the row like the glyphs, limited to a
/// quarter of the cell height and to the character's width, and no wider than
/// it is tall (the dot stays round when the height is limited).  It is centred on
/// the character's cells, on whole pixels so it is symmetric.  Its top is one
/// stroke below the top of the cell box, and wherever an overline is drawn
/// (SGR 53, 62 or 63) one pixel below its lowest line; it stays inside the
/// box even where that leaves no room below the overline.  The colour is the
/// effective foreground.  A text sizing block's run is drawn by
/// [`push_block_row_marks`] instead.
///
/// The caller has checked that the run has stress marking.  Kept out of line
/// so runs without it never reach it.
#[inline(never)]
fn push_run_stress(
    deco: &mut Vec<f32>,
    frame: &BackgroundFrame<'_>,
    run: &ShapedRun,
    y_top: f32,
    line_width: LineWidth,
) {
    let scale = x_scale(line_width);
    let cell_px = gl_f32_u32(frame.cell_width);
    let Some((layout, m)) = frame_metrics(frame, y_top, line_width) else {
        return;
    };
    let base = (frame.stroke_size * 2.0).max(2.0);
    let height = stress_dot_height(base * layout.y_scale, &m);
    let bottom = m.box_top + m.box_height;
    let mut top = m.box_top + m.ty;
    if let Some(clear) = overline_clearance(
        run.font_decorations,
        (m.box_top, m.box_height),
        frame.stroke_size * layout.y_scale,
    ) {
        top = top.max(clear);
    }
    let top = top.min(bottom - height).max(m.box_top);
    let color = internal_color_to_gl(
        effective_fg(&run.colors, frame.screen_inversion),
        run.font_decorations.contains(FontDecorations::Faint),
        frame.colors,
    );
    let x_of = |col: usize| gl_f32(col) * cell_px * scale;

    let start = deco.len();
    for_each_character(run, cell_px, |col, width| {
        let dot = StressDot {
            x: (x_of(col), x_of(col + width)),
            top,
            height,
            base_width: base.min(height / layout.y_scale) * scale,
        };
        push_stress_dot(deco, &dot, color);
    });
    if let Some([row_top, row_bottom]) = layout.clip {
        clip_quads_to_rows(deco, start, row_top, row_bottom);
    }
}

/// The top of the lowest pixel row a stress dot may use below the overline the
/// flags draw (SGR 53, 62 or 63): one pixel below its lowest line, in the row
/// box `(top, height)` whose overline is `stroke` thick.  `None` when no
/// overline is drawn.
fn overline_clearance(
    flags: FontDecorationFlags,
    (top, height): (f32, f32),
    stroke: f32,
) -> Option<f32> {
    let ideogram = flags.ideogram_overline();
    if ideogram == IdeogramOverline::None && flags.overline() == Overline::Off {
        return None;
    }
    let (_, thick) = clamp_to_cell(top, height, top, stroke);
    let lowest = if ideogram == IdeogramOverline::Double {
        double_line_tops(top, height, top, thick).1
    } else {
        top
    };
    Some(lowest + thick + 1.0)
}

/// The height of a stress dot of nominal `size` in the box of `m`: at most a
/// quarter of the box and never below one pixel, whole pixels, and inside the
/// box below its top stroke.
fn stress_dot_height(size: f32, m: &FrameMetrics) -> f32 {
    size.min(m.box_height / 4.0)
        .floor()
        .max(1.0)
        .min(m.box_height - m.ty)
}

/// One stress dot: the character's horizontal extent, the dot's top and height,
/// and the width it would like before it is limited to the character's.
struct StressDot {
    x: (f32, f32),
    top: f32,
    height: f32,
    base_width: f32,
}

/// Push one stress dot centred on the character's extent, on whole pixels so
/// it is symmetric: a square when either side is under three pixels, else a
/// filled disc.
fn push_stress_dot(deco: &mut Vec<f32>, dot: &StressDot, color: [f32; 4]) {
    let (x0, x1) = dot.x;
    let width = x1 - x0;
    let mut dot_width = dot.base_width.min(width).round().max(1.0);
    // Centring on whole pixels needs the same parity as the character.
    if ((width - dot_width) / 2.0).fract() != 0.0 {
        dot_width += if dot_width > 1.0 { -1.0 } else { 1.0 };
    }
    // Never wider than the character, whose box can be under a pixel.
    dot_width = dot_width.min(width.max(0.0));
    let left = x0 + (width - dot_width) / 2.0;
    if dot_width < 3.0 || dot.height < 3.0 {
        push_quad(
            deco,
            left,
            dot.top,
            left + dot_width,
            dot.top + dot.height,
            color,
        );
    } else {
        let disc = FrameMetrics {
            box_top: dot.top,
            box_height: dot.height,
            ty: dot.height,
            tx: dot_width,
        };
        push_ellipse(deco, &disc, (left, left + dot_width), color);
    }
}

/// Push what a text sizing block's row slice draws for framing and stress.
///
/// The block is one box `s` rows tall: a frame (SGR 51) is one rectangle round
/// the whole box, drawn by the run that owns the block's columns; an ellipse
/// (SGR 52) is one per character, inscribed in the character's whole box
/// (its natural columns wide, the text's line box tall); a stress dot (SGR 64)
/// is one per character, centred above it at the top of the block's box and
/// scaled with the text.  Each row draws the whole shape and clips it to its
/// own cell, so the rows' slices join and the top and bottom lines (and the
/// dot) land only on the rows that hold them.  Underlines, overlines,
/// strikethrough and the ideogram lines stay per row.
///
/// Every run of a block draws its own characters, so text split across font
/// faces is marked whole.  Kept out of line: blocks are the exception.
#[cold]
#[inline(never)]
fn push_block_row_marks(
    deco: &mut Vec<f32>,
    frame: &BackgroundFrame<'_>,
    run: &ShapedRun,
    y_top: f32,
    line_width: LineWidth,
) {
    let Some(block) = run.block else {
        return;
    };
    let Some((layout, m)) = frame_metrics(frame, y_top, line_width) else {
        return;
    };
    let cell_px = gl_f32_u32(frame.cell_width);
    let cell_height = gl_f32_u32(frame.cell_height);
    let geometry = BlockDecorationGeometry::new(block, run.col_start, cell_px, cell_height);
    let scale = x_scale(line_width);
    let flags = run.font_decorations;
    let color = internal_color_to_gl(
        effective_fg(&run.colors, frame.screen_inversion),
        flags.contains(FontDecorations::Faint),
        frame.colors,
    );
    // The block's own geometry is in unscaled pixels from the row's origin; a
    // double-size row maps it as its glyphs are: the origin is the row's top
    // (one cell higher for the bottom half of a DECDHL pair), lengths scale by
    // the row's factors, and the row's cell clips what is left.
    let origin = layout.box_top;
    let y_scale = layout.y_scale;
    let block_top = y_scale.mul_add(geometry.top, origin);
    let block_height = y_scale * (geometry.bottom - geometry.top);

    let start = deco.len();
    if flags.framing() == Framing::Framed && run_col_count(run) > 0 {
        let rectangle = FrameMetrics {
            box_top: block_top,
            box_height: block_height,
            ty: m.ty,
            tx: m.tx,
        };
        let edges = FrameEdges {
            left_open: true,
            right_open: true,
        };
        push_frame(
            deco,
            &rectangle,
            (geometry.left * scale, geometry.right * scale),
            edges,
            color,
        );
    }
    let characters = || {
        run.glyphs
            .iter()
            .flat_map(|glyph| geometry.character_spans(glyph))
            .map(|(left, right)| (left * scale, right * scale))
    };
    if flags.framing() == Framing::Encircled {
        let ring = FrameMetrics {
            box_top: y_scale.mul_add(geometry.text_top, origin),
            box_height: y_scale * geometry.text_height,
            ty: m.ty,
            tx: m.tx,
        };
        for x in characters() {
            push_ellipse(deco, &ring, x, color);
        }
    }
    if flags.has_stress_marking() {
        let base = (frame.stroke_size * 2.0).max(2.0) * geometry.text_scale;
        let area = FrameMetrics {
            box_top: block_top,
            box_height: block_height,
            ty: m.ty,
            tx: m.tx,
        };
        let height = stress_dot_height(base * y_scale, &area);
        // The overlines are drawn per row at the row's top, so the dot, which
        // only the block's top row shows, clears the ones on that row.
        let mut top = block_top + m.ty;
        if let Some(clear) = overline_clearance(
            flags,
            (block_top, m.box_height),
            frame.stroke_size * y_scale,
        ) {
            top = top.max(clear);
        }
        let top = top.min(block_top + block_height - height).max(block_top);
        for x in characters() {
            let dot = StressDot {
                x,
                top,
                height,
                base_width: base.min(height / y_scale) * scale,
            };
            push_stress_dot(deco, &dot, color);
        }
    }
    clip_quads_to_rows(deco, start, y_top, y_top + cell_height);
}

/// Push the frame (SGR 51) or the ellipses (SGR 52) of the run at `index` of
/// `line`.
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
    (line, index): (&ShapedLine, usize),
    y_top: f32,
    line_width: LineWidth,
) {
    let runs = &line.runs;
    let Some(run) = runs.get(index) else {
        return;
    };
    let cols = run_col_count(run);
    let framing = run.font_decorations.framing();
    let scale = x_scale(line_width);
    let cell_px = gl_f32_u32(frame.cell_width);
    let Some((layout, metrics)) = frame_metrics(frame, y_top, line_width) else {
        return;
    };
    if cols == 0 || framing == Framing::None {
        return;
    }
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
            // A concealed neighbour draws no frame, so it has no edge to share:
            // the visible run keeps its own.
            let is_framed = |r: &ShapedRun| {
                r.font_decorations.framing() == Framing::Framed
                    && r.concealment == Concealment::Visible
            };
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
            for_each_character(run, cell_px, |col, width| {
                push_ellipse(deco, &metrics, (x_of(col), x_of(col + width)), color);
            });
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
    let (upper, lower) = double_line_tops(p.top, p.cell_height, y, thick);
    push_quad(deco, p.x0, upper, p.x1, upper + thick, p.color);
    push_quad(deco, p.x0, lower, p.x1, lower + thick, p.color);
}

/// The top edges `(upper, lower)` of a double line of height `thick` whose
/// upper line wants to sit at `y`, in the box `[top, top + cell_height)`.
///
/// The lower line is `thick + 1` below the upper one's bottom; if it would pass
/// the bottom of the box it moves up to sit on the bottom edge and the upper
/// line follows it, never going above the top.  Double underlines and double
/// overlines both lay out with this, and the stress dot reads the overline's
/// lower line from it.
fn double_line_tops(top: f32, cell_height: f32, y: f32, thick: f32) -> (f32, f32) {
    let bot = top + cell_height;
    let mut upper = y;
    let mut lower = y + thick.mul_add(2.0, 1.0);
    if lower + thick > bot {
        lower = bot - thick;
        upper = lower - (thick + 1.0) - thick;
    }
    (upper.max(top), lower)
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

    use crate::gui::shaping::{BlockPlacement, GlyphCharacters, ShapedBlock};
    use freminal_common::buffer_states::cursor::StateColors;
    use freminal_common::buffer_states::fonts::{
        BlinkState, Concealment, FontDecorationFlags, FontWeight, IdeogramStress,
    };
    use freminal_common::buffer_states::modes::decscnm::ScreenInversion;
    use freminal_common::buffer_states::text_sizing::{
        ExplicitWidth, FractionalScale, TextScale, TextSizing, VerticalAlign,
    };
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
                    characters: GlyphCharacters::One,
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
                concealment: Concealment::Visible,
                block: None,
            });
            col_start += cells;
        }
        Arc::new(ShapedLine {
            runs: out,
            line_width: lw,
        })
    }

    /// Run `f` with the background frame `deco_for` draws from.
    fn with_frame(lines: &[Arc<ShapedLine>], m: Metrics, f: impl FnOnce(&BackgroundFrame<'_>)) {
        f(&BackgroundFrame {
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
            screen_inversion: ScreenInversion::Normal,
        });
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
                    characters: GlyphCharacters::One,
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
                concealment: Concealment::Visible,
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

    /// A row of three framed runs of two cells, the middle one concealed.
    fn framed_with_a_concealed_middle() -> Pixels {
        let mut line = (*make_flagged_line(
            &[
                (2, framed(), default_colors()),
                (2, framed(), default_colors()),
                (2, framed(), default_colors()),
            ],
            LineWidth::Normal,
        ))
        .clone();
        line.runs[1].concealment = Concealment::Concealed;
        pixels(&row_one_quads(Arc::new(line), NORMAL))
    }

    #[test]
    fn a_concealed_framed_neighbour_does_not_take_the_visible_runs_edges() {
        // `CSI 51 m A CSI 8 m B CSI 28 m C`: A and C are closed on the side
        // that faces the hidden B, and B draws nothing.
        let mut want = frame_pixels((0, 16), (16, 32), (1, 1), (true, true));
        want.extend(frame_pixels((32, 48), (16, 32), (1, 1), (true, true)));
        assert_eq!(framed_with_a_concealed_middle(), want);
    }

    #[test]
    fn two_adjacent_visible_framed_runs_still_join() {
        let got = framed_pixels(
            &[
                (2, framed(), default_colors()),
                (2, framed(), default_colors()),
            ],
            NORMAL,
        );
        assert_eq!(got, frame_pixels((0, 32), (16, 32), (1, 1), (true, true)));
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
    fn a_long_row_of_alternating_single_cell_framed_runs_is_one_frame() {
        let red = default_colors().with_color(TerminalColor::Red);
        let green = default_colors().with_color(TerminalColor::Green);
        let cells = 60;
        let specs: Vec<_> = (0..cells)
            .map(|i| (1, framed(), if i % 2 == 0 { red } else { green }))
            .collect();
        assert_eq!(
            framed_pixels(&specs, NORMAL),
            frame_pixels((0, 8 * 60), (16, 32), (1, 1), (true, true))
        );
    }

    #[test]
    fn a_runs_frame_is_drawn_from_its_index_in_the_row() {
        let line = make_flagged_line(
            &[
                (2, framed(), default_colors()),
                (2, framed(), default_colors()),
                (2, framed(), default_colors()),
            ],
            LineWidth::Normal,
        );
        let plain = make_run_line(
            &[(1, default_colors())],
            FontDecorationFlags::empty(),
            LineWidth::Normal,
        );
        let lines = [plain, line];
        let draw_index = |index: usize| {
            let mut deco = Vec::new();
            with_frame(&lines, NORMAL, |frame| {
                push_run_framing(
                    &mut deco,
                    frame,
                    (&lines[1], index),
                    16.0,
                    LineWidth::Normal,
                );
            });
            pixels(&decode_quads(&deco))
        };
        // The middle run has framed neighbours on both sides: no side edges.
        assert_eq!(
            draw_index(1),
            frame_pixels((16, 32), (16, 32), (1, 1), (false, false))
        );
        // The ends are open on the outside only.
        assert_eq!(
            draw_index(0),
            frame_pixels((0, 16), (16, 32), (1, 1), (true, false))
        );
        assert_eq!(
            draw_index(2),
            frame_pixels((32, 48), (16, 32), (1, 1), (false, true))
        );
        assert!(draw_index(3).is_empty(), "no such run, nothing drawn");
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

    // -----------------------------------------------------------------------
    //  Stress marking
    // -----------------------------------------------------------------------

    fn stressed() -> FontDecorationFlags {
        let mut flags = FontDecorationFlags::empty();
        flags.set_ideogram_stress(IdeogramStress::Marked);
        flags
    }

    fn rect_pixels((x0, x1): (i32, i32), (y0, y1): (i32, i32)) -> Pixels {
        (y0..y1)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .collect()
    }

    fn stress_quads(widths: &[usize], m: Metrics) -> Vec<Quad> {
        row_one_quads(make_wide_line(widths, stressed(), LineWidth::Normal), m)
    }

    #[test]
    fn a_stress_dot_is_centred_above_each_character_below_the_top_stroke() {
        // Stroke 1: a 2 x 2 square, one stroke below the top of the box.
        assert_eq!(
            pixels(&stress_quads(&[1], NORMAL)),
            rect_pixels((3, 5), (17, 19))
        );
        // A wide character gets one dot centred across both its cells.
        assert_eq!(
            pixels(&stress_quads(&[2], NORMAL)),
            rect_pixels((7, 9), (17, 19))
        );
    }

    #[test]
    fn every_character_gets_one_dot() {
        let got = pixels(&stress_quads(&[1, 2, 1], NORMAL));
        let mut want = rect_pixels((3, 5), (17, 19));
        want.extend(rect_pixels((15, 17), (17, 19)));
        want.extend(rect_pixels((27, 29), (17, 19)));
        assert_eq!(got, want);
    }

    #[test]
    fn a_thick_stroke_gives_a_symmetric_round_dot_inside_the_box() {
        let m = Metrics {
            stroke_size: 3.0,
            ..NORMAL
        };
        for widths in [&[1][..], &[2][..]] {
            let w = 8 * i32::try_from(widths[0]).unwrap_or(1);
            let quads = stress_quads(widths, m);
            // Top at one stroke (3 px) below the box top; at most a quarter of
            // the 16 px cell tall.
            assert_inside(&quads, 0.0, gl_f32(widths[0]) * 8.0, 19.0, 23.0, "dot");
            let got = pixels(&quads);
            let (min_x, max_x) = (
                got.iter().map(|p| p.0).min().unwrap_or(0),
                got.iter().map(|p| p.0).max().unwrap_or(0),
            );
            assert_eq!(min_x + max_x + 1, w, "dot is not centred");
            let (min_y, max_y) = (
                got.iter().map(|p| p.1).min().unwrap_or(0),
                got.iter().map(|p| p.1).max().unwrap_or(0),
            );
            for &(x, y) in &got {
                assert!(
                    got.contains(&(min_x + max_x - x, y)) && got.contains(&(x, min_y + max_y - y)),
                    "({x}, {y}) has no mirror"
                );
            }
            // Round, not square: the corners are empty.
            assert!(!got.contains(&(min_x, min_y)), "corner is filled");
        }
    }

    #[test]
    fn stress_dots_do_not_depend_on_how_characters_split_into_runs() {
        let red = default_colors().with_color(TerminalColor::Red);
        let one = framed_pixels(&[(3, stressed(), default_colors())], NORMAL);
        let split = framed_pixels(
            &[(1, stressed(), red), (2, stressed(), default_colors())],
            NORMAL,
        );
        assert_eq!(one, split);
        assert_eq!(one.len(), 3 * 4);
    }

    #[test]
    fn a_stress_dot_takes_the_foreground_not_sgr_58() {
        let colors = default_colors()
            .with_color(TerminalColor::Red)
            .with_underline_color(TerminalColor::Green);
        let fg = internal_color_to_gl(TerminalColor::Red, false, &mocha_colors());
        let quads = row_one_quads(
            make_run_line(&[(3, colors)], stressed(), LineWidth::Normal),
            NORMAL,
        );
        assert!(!quads.is_empty());
        for q in &quads {
            assert_eq!(q.color, fg);
        }
    }

    #[test]
    fn a_stress_dot_on_a_double_width_row_scales_with_the_cells() {
        let got = pixels(&row_one_quads(
            make_run_line(&[(1, default_colors())], stressed(), LineWidth::DoubleWidth),
            NORMAL,
        ));
        // 16 px cell, dot 4 x 2, centred.
        assert_eq!(got, rect_pixels((6, 10), (17, 19)));
    }

    #[test]
    fn a_stress_dot_on_a_double_height_pair_is_in_the_top_half_only() {
        let (top, bottom) = dhl_halves(stressed(), REALISTIC);
        assert!(bottom.is_empty(), "{bottom:?}");
        // Doubled: 16 px cells, a round dot 4 x 4 (corners empty), centred,
        // its top one doubled stroke (2 px) below the top of the box.
        let disc = [
            (7, 2),
            (8, 2),
            (6, 3),
            (7, 3),
            (8, 3),
            (9, 3),
            (6, 4),
            (7, 4),
            (8, 4),
            (9, 4),
            (7, 5),
            (8, 5),
        ];
        let mut want = Pixels::new();
        for cell in 0..5 {
            want.extend(disc.iter().map(|&(x, y)| (16 * cell + x, y)));
        }
        assert_eq!(pixels(&top), want);
    }

    #[test]
    fn stress_dots_stay_inside_the_box_below_the_top_stroke_on_tiny_cells() {
        for height in [2_u32, 3, 4, 5, 8] {
            for stroke in [1.0, 3.0, 40.0] {
                let m = Metrics {
                    cell_height: height,
                    ascent: gl_f32_u32(height) - 1.0,
                    stroke_size: stroke,
                    ..NORMAL
                };
                let ch = gl_f32_u32(height);
                let below_stroke = ch + stroke.max(1.0).min(ch).min(ch / 2.0);
                for widths in [&[1, 2, 1][..], &[1][..]] {
                    let quads = stress_quads(widths, m);
                    let right = 8.0 * gl_f32(widths.iter().sum());
                    let what = format!("height {height} / stroke {stroke}");
                    assert_inside(&quads, 0.0, right, ch, 2.0 * ch, &what);
                    for q in &quads {
                        assert!(q.y0 >= below_stroke - EPS, "{what}: {q:?} touches the top");
                    }
                }
            }
        }
    }

    #[test]
    fn a_stress_dot_is_one_pixel_clear_of_a_single_overline() {
        for stroke in [1.0, 2.0, 3.0] {
            let m = Metrics {
                stroke_size: stroke,
                ..NORMAL
            };
            let sgr_53 = overline();
            let sgr_62 = ideogram_overline(IdeogramOverline::Single);
            for (name, over_flags) in [("53", sgr_53), ("62", sgr_62)] {
                let mut both = stressed();
                both.set_overline(over_flags.overline());
                both.set_ideogram_overline(over_flags.ideogram_overline());
                let over = pixels(&row_one_quads(
                    make_wide_line(&[1, 1], over_flags, LineWidth::Normal),
                    m,
                ));
                let dots = pixels(&stress_quads(&[1, 1], m));
                let drawn = pixels(&row_one_quads(
                    make_wide_line(&[1, 1], both, LineWidth::Normal),
                    m,
                ));
                assert!(!over.is_empty() && !dots.is_empty());
                assert!(over.is_disjoint(&dots), "{name} / stroke {stroke}");
                let lowest = over.iter().map(|p| p.1).max().unwrap_or(0);
                let dot_top = drawn
                    .iter()
                    .filter(|p| !over.contains(p))
                    .map(|p| p.1)
                    .min()
                    .unwrap_or(0);
                // Exactly one empty pixel row between the overline and the dot.
                assert_eq!(dot_top, lowest + 2, "{name} / stroke {stroke}");
                assert!(
                    drawn.iter().all(|p| p.1 != lowest + 1),
                    "{name} / stroke {stroke}: the gap row is empty"
                );
                let mut union = over;
                union.extend(drawn.iter().copied().filter(|p| p.1 > lowest));
                assert_eq!(drawn, union, "{name} / stroke {stroke}");
            }
        }
    }

    #[test]
    fn zero_cell_height_emits_no_stress_dot() {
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
            let line = make_run_line(&[(3, default_colors())], stressed(), lw);
            assert!(row_one_quads(line, m).is_empty(), "{lw:?}");
        }
    }

    #[test]
    fn a_stress_dot_clears_a_double_overline() {
        for stroke in [1.0, 2.0, 3.0] {
            let m = Metrics {
                stroke_size: stroke,
                ..NORMAL
            };
            let mut both = stressed();
            both.set_ideogram_overline(IdeogramOverline::Double);
            let over = pixels(&row_one_quads(
                make_wide_line(
                    &[1, 1],
                    ideogram_overline(IdeogramOverline::Double),
                    LineWidth::Normal,
                ),
                m,
            ));
            let dots = pixels(&stress_quads(&[1, 1], m));
            let both_pixels = pixels(&row_one_quads(
                make_wide_line(&[1, 1], both, LineWidth::Normal),
                m,
            ));
            assert!(!over.is_empty() && !dots.is_empty());
            let lowest = over.iter().map(|p| p.1).max().unwrap_or(0);
            let top = both_pixels
                .iter()
                .filter(|p| !over.contains(p))
                .map(|p| p.1)
                .min()
                .unwrap_or(0);
            assert!(
                top > lowest,
                "stroke {stroke}: dot starts at {top}, overline ends at {lowest}"
            );
            // One pixel of clearance below the second line.
            assert_eq!(top, lowest + 2, "stroke {stroke}");
            assert!(
                both_pixels.iter().all(|p| p.1 != lowest + 1),
                "stroke {stroke}: the gap row is empty"
            );
            let mut union = over;
            union.extend(both_pixels.iter().copied().filter(|p| p.1 > lowest));
            assert_eq!(both_pixels, union);
        }
    }

    #[test]
    fn a_stress_dot_stays_inside_the_box_where_a_double_overline_leaves_no_room() {
        for height in [2_u32, 3, 4, 5, 8, 12] {
            for stroke in [1.0, 3.0, 40.0] {
                let m = Metrics {
                    cell_height: height,
                    ascent: gl_f32_u32(height) - 1.0,
                    stroke_size: stroke,
                    ..NORMAL
                };
                let ch = gl_f32_u32(height);
                let mut both = stressed();
                both.set_ideogram_overline(IdeogramOverline::Double);
                let quads = row_one_quads(make_wide_line(&[1, 2], both, LineWidth::Normal), m);
                assert_inside(
                    &quads,
                    0.0,
                    24.0,
                    ch,
                    2.0 * ch,
                    &format!("height {height} / stroke {stroke}"),
                );
            }
        }
    }

    // -----------------------------------------------------------------------
    //  Text sizing blocks
    // -----------------------------------------------------------------------

    fn block_sizing(scale: u32, fraction: Option<(u8, u8)>) -> TextSizing {
        TextSizing {
            scale: TextScale::clamped(scale),
            width: ExplicitWidth::NATURAL,
            fractional: fraction.and_then(|(n, d)| FractionalScale::new(n, d)),
            ..TextSizing::default()
        }
    }

    /// One face's run of a block row: glyphs `(x_px, text cells)`.
    fn block_run(
        flags: FontDecorationFlags,
        sizing: TextSizing,
        (dy, columns): (u8, u8),
        glyphs: &[(f32, usize)],
        (offset_columns, trailing_columns, natural_columns): (usize, usize, usize),
    ) -> ShapedRun {
        let mut run =
            make_run_line(&[(1, default_colors())], flags, LineWidth::Normal).runs[0].clone();
        let template = run.glyphs[0].clone();
        run.glyphs = glyphs
            .iter()
            .map(|&(x_px, cell_width)| ShapedGlyph {
                x_px,
                cell_width,
                ..template.clone()
            })
            .collect();
        run.block = Some(ShapedBlock {
            placement: BlockPlacement {
                sizing,
                columns,
                dy,
                offset_columns,
                trailing_columns,
            },
            size_px: 16,
            natural_columns,
        });
        run
    }

    fn block_rows(runs_per_row: Vec<Vec<ShapedRun>>) -> Vec<Arc<ShapedLine>> {
        runs_per_row
            .into_iter()
            .map(|runs| {
                Arc::new(ShapedLine {
                    runs,
                    line_width: LineWidth::Normal,
                })
            })
            .collect()
    }

    /// The pixels of each of the two rows (16 px cells) of a two-row block of
    /// two characters, `s = 2`, four columns, 16 px per character.
    fn s2_block(flags: FontDecorationFlags) -> (Pixels, Pixels) {
        s2_block_with(flags, NORMAL)
    }

    /// [`s2_block`] drawn with the metrics `m`.
    fn s2_block_with(flags: FontDecorationFlags, m: Metrics) -> (Pixels, Pixels) {
        let sizing = block_sizing(2, None);
        let rows = (0..2)
            .map(|dy| {
                vec![block_run(
                    flags,
                    sizing,
                    (dy, 4),
                    &[(0.0, 1), (16.0, 1)],
                    (0, 0, 2),
                )]
            })
            .collect();
        let quads = deco_for(&block_rows(rows), m);
        let all = pixels(&quads);
        let first = all.iter().copied().filter(|p| p.1 < 16).collect();
        let second = all.iter().copied().filter(|p| p.1 >= 16).collect();
        (first, second)
    }

    #[test]
    fn a_framed_two_row_block_is_one_rectangle_with_no_line_between_its_rows() {
        let (first, second) = s2_block(framed());
        let whole = frame_pixels((0, 32), (0, 32), (1, 1), (true, true));
        assert_eq!(first, whole.iter().copied().filter(|p| p.1 < 16).collect());
        assert_eq!(
            second,
            whole.iter().copied().filter(|p| p.1 >= 16).collect()
        );
        // The top line is only on the top row, the bottom line only on the
        // bottom row, the sides on both.
        assert!(first.contains(&(10, 0)) && !first.contains(&(10, 15)));
        assert!(second.contains(&(10, 31)) && !second.contains(&(10, 16)));
        assert!(first.contains(&(0, 15)) && second.contains(&(31, 16)));
    }

    #[test]
    fn an_encircled_two_row_block_is_one_ellipse_per_character_across_its_rows() {
        let (first, second) = s2_block(framing(Framing::Encircled));
        let ring = FrameMetrics {
            box_top: 0.0,
            box_height: 32.0,
            ty: 1.0,
            tx: 1.0,
        };
        let mut reference = Vec::new();
        push_ellipse(&mut reference, &ring, (0.0, 16.0), [0.0; 4]);
        push_ellipse(&mut reference, &ring, (16.0, 32.0), [0.0; 4]);
        let want = pixels(&decode_quads(&reference));
        let mut got = first.clone();
        got.extend(second.iter().copied());
        assert_eq!(got, want);
        assert!(first.iter().all(|p| p.1 < 16) && second.iter().all(|p| p.1 >= 16));
        // The ellipse is 2 rows tall: its slices meet at the row boundary.
        assert!(first.contains(&(0, 15)) && second.contains(&(0, 16)));
    }

    #[test]
    fn a_stressed_two_row_block_has_one_double_size_dot_per_character_on_its_top_row() {
        let (first, second) = s2_block(stressed());
        assert!(second.is_empty(), "{second:?}");
        // Twice the base 2 px dot, centred over each 16 px character, its top
        // one stroke below the block's top.
        let x_range = |lo: i32, hi: i32| first.iter().filter(move |p| p.0 >= lo && p.0 < hi);
        for (lo, hi) in [(0, 16), (16, 32)] {
            let dot: Vec<_> = x_range(lo, hi).collect();
            let xs = (
                dot.iter().map(|p| p.0).min().unwrap_or(0),
                dot.iter().map(|p| p.0).max().unwrap_or(0),
            );
            let ys = (
                dot.iter().map(|p| p.1).min().unwrap_or(0),
                dot.iter().map(|p| p.1).max().unwrap_or(0),
            );
            assert_eq!((xs.1 - xs.0 + 1, ys.1 - ys.0 + 1), (4, 4), "[{lo}, {hi})");
            assert_eq!(xs.0, lo + 6);
            assert_eq!(ys.0, 1);
        }
    }

    #[test]
    fn a_fractional_block_marks_each_character_at_the_size_of_its_text() {
        // `s = 1`, `n:d = 1:2`: two characters of half size, 4 px each, in a
        // text box 8 px tall at the top of the block.
        let sizing = block_sizing(1, Some((1, 2)));
        let rows = vec![vec![block_run(
            framing(Framing::Encircled),
            sizing,
            (0, 2),
            &[(0.0, 1), (4.0, 1)],
            (0, 0, 2),
        )]];
        let quads = deco_for(&block_rows(rows), NORMAL);
        assert_inside(&quads, 0.0, 8.0, 0.0, 8.0, "fractional ellipses");
        for (lo, hi) in [(0.0, 4.0), (4.0, 8.0)] {
            assert!(
                quads.iter().any(|q| q.x0 >= lo - EPS && q.x1 <= hi + EPS),
                "no ellipse in [{lo}, {hi})"
            );
        }
        assert!(quads.iter().all(|q| q.x1 <= 4.0 + EPS || q.x0 >= 4.0 - EPS));

        let rows = vec![vec![block_run(
            stressed(),
            sizing,
            (0, 2),
            &[(0.0, 1), (4.0, 1)],
            (0, 0, 2),
        )]];
        let dots = deco_for(&block_rows(rows), NORMAL);
        // Half the base dot (one pixel, widened to centre in 4 px).
        assert_eq!(
            pixels(&dots),
            rect_pixels((1, 3), (1, 2))
                .union(&rect_pixels((5, 7), (1, 2)))
                .copied()
                .collect()
        );
    }

    #[test]
    fn a_stress_dot_never_passes_the_box_of_a_character_under_a_pixel_wide() {
        // `n:d = 1:15`: each of the two characters is 8 / 15 of a pixel wide.
        let sizing = block_sizing(1, Some((1, 15)));
        let rows = vec![vec![block_run(
            stressed(),
            sizing,
            (0, 2),
            &[(0.0, 1), (8.0 / 15.0, 1)],
            (0, 0, 2),
        )]];
        let quads = deco_for(&block_rows(rows), NORMAL);
        assert!(!quads.is_empty());
        let edge = 8.0 / 15.0;
        for q in &quads {
            assert!(q.x0 >= -EPS && q.x1 <= 2.0f32.mul_add(edge, EPS), "{q:?}");
            assert!(
                q.x1 <= edge + EPS || q.x0 >= edge - EPS,
                "{q:?} crosses into the next character"
            );
        }
    }

    // -----------------------------------------------------------------------
    //  Ligatures: ellipses and dots are per character
    // -----------------------------------------------------------------------

    /// One row of one glyph that covers characters of the given widths (a
    /// ligature, or one wide character), as the shaper records them.
    fn ligature_line(characters: &[usize], flags: FontDecorationFlags) -> Arc<ShapedLine> {
        let line = make_wide_line(&[characters.iter().sum()], flags, LineWidth::Normal);
        let mut line = (*line).clone();
        line.runs[0].glyphs[0].characters = GlyphCharacters::of_cells(characters);
        Arc::new(line)
    }

    fn ring() -> FontDecorationFlags {
        framing(Framing::Encircled)
    }

    fn row_pixels(line: Arc<ShapedLine>) -> Pixels {
        pixels(&row_one_quads(line, NORMAL))
    }

    #[test]
    fn a_ligature_under_encircle_is_one_ellipse_per_character() {
        let per_character = row_pixels(make_wide_line(&[1, 1], ring(), LineWidth::Normal));
        let ligature = row_pixels(ligature_line(&[1, 1], ring()));
        assert_eq!(ligature, per_character);
        // Neither ellipse crosses into the other's cell.
        assert!(ligature.iter().any(|p| p.0 < 8) && ligature.iter().any(|p| p.0 >= 8));
        let left: Pixels = ligature.iter().copied().filter(|p| p.0 < 8).collect();
        assert_eq!(
            left,
            row_pixels(make_wide_line(&[1], ring(), LineWidth::Normal))
        );
        // A single wide character is not split.
        let wide = row_pixels(make_wide_line(&[2], ring(), LineWidth::Normal));
        assert_ne!(wide, per_character);
        assert_eq!(row_pixels(ligature_line(&[2], ring())), wide);
    }

    #[test]
    fn a_ligature_under_stress_is_one_dot_per_character_centred_on_its_cell() {
        let ligature = row_pixels(ligature_line(&[1, 1], stressed()));
        assert_eq!(
            ligature,
            rect_pixels((3, 5), (17, 19))
                .union(&rect_pixels((11, 13), (17, 19)))
                .copied()
                .collect()
        );
        assert_eq!(
            ligature,
            row_pixels(make_wide_line(&[1, 1], stressed(), LineWidth::Normal))
        );
        // A wide character, with or without a mark after it, is one dot over
        // both its cells.
        let wide = row_pixels(make_wide_line(&[2], stressed(), LineWidth::Normal));
        assert_eq!(wide, rect_pixels((7, 9), (17, 19)));
        for flags in [ring(), stressed()] {
            let plain = row_pixels(make_wide_line(&[2], flags, LineWidth::Normal));
            let marked = row_pixels(make_wide_line(&[2, 0], flags, LineWidth::Normal));
            assert_eq!(marked, plain, "{flags:?}");
        }
    }

    #[test]
    fn a_ligature_with_a_wide_character_marks_each_character_over_its_own_cells() {
        for flags in [ring(), stressed()] {
            assert_eq!(
                row_pixels(ligature_line(&[1, 2], flags)),
                row_pixels(make_wide_line(&[1, 2], flags, LineWidth::Normal)),
                "{flags:?}"
            );
        }
    }

    /// What follows the one glyph of [`s2_block_of_one_glyph`].
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum TrailingMark {
        Nothing,
        ZeroAdvance,
    }

    /// `line` with its glyphs in the visual order of a run shaped right to
    /// left: reversed, each still at the `x_px` of its source cell.  The
    /// shaper measures the last glyph's cells to the end of the text, so that
    /// glyph's `cell_width` is the whole run's when `as_shaped` is set.
    fn right_to_left(line: &Arc<ShapedLine>, as_shaped: bool) -> Arc<ShapedLine> {
        let mut line = (**line).clone();
        for run in &mut line.runs {
            run.glyphs.reverse();
            if as_shaped {
                let total: usize = run.glyphs.iter().map(|g| g.cell_width).sum();
                if let Some(last) = run.glyphs.last_mut() {
                    last.cell_width = total;
                }
            }
        }
        Arc::new(line)
    }

    #[test]
    fn encircle_and_stress_in_a_right_to_left_run_are_over_their_own_cells() {
        for flags in [ring(), stressed()] {
            for widths in [&[1, 2][..], &[2, 1, 1][..], &[1, 1, 2, 1][..]] {
                let forward = make_wide_line(widths, flags, LineWidth::Normal);
                let want = row_pixels(forward.clone());
                assert!(!want.is_empty());
                for as_shaped in [false, true] {
                    assert_eq!(
                        row_pixels(right_to_left(&forward, as_shaped)),
                        want,
                        "{flags:?} {widths:?} as_shaped {as_shaped}"
                    );
                }
            }
        }
    }

    /// Two rows (16 px cells) of an `s = 2` block whose one glyph covers the
    /// given characters, with an optional zero-advance mark after it.
    fn s2_block_of_one_glyph(
        flags: FontDecorationFlags,
        characters: &[usize],
        trailing: TrailingMark,
    ) -> Pixels {
        let sizing = block_sizing(2, None);
        let total: usize = characters.iter().sum();
        let rows = (0..2)
            .map(|dy| {
                let mut glyphs = vec![(0.0, total)];
                if trailing == TrailingMark::ZeroAdvance {
                    glyphs.push((0.0, 0));
                }
                let mut run = block_run(flags, sizing, (dy, 4), &glyphs, (0, 0, total));
                run.glyphs[0].characters = GlyphCharacters::of_cells(characters);
                vec![run]
            })
            .collect();
        pixels(&deco_for(&block_rows(rows), NORMAL))
    }

    #[test]
    fn a_ligature_in_a_block_is_marked_per_character_at_the_blocks_scale() {
        for flags in [ring(), stressed()] {
            let (first, second) = s2_block(flags);
            let want: Pixels = first.union(&second).copied().collect();
            assert_eq!(
                s2_block_of_one_glyph(flags, &[1, 1], TrailingMark::Nothing),
                want,
                "{flags:?}"
            );
            // One wide character is one mark across both its cells, and a
            // mark after it adds none.
            let wide = s2_block_of_one_glyph(flags, &[2], TrailingMark::Nothing);
            assert_ne!(wide, want, "{flags:?}");
            assert_eq!(
                s2_block_of_one_glyph(flags, &[2], TrailingMark::ZeroAdvance),
                wide,
                "{flags:?}"
            );
        }
    }

    #[test]
    fn a_blocks_stress_dot_clears_the_overline_of_its_top_row() {
        let double = ideogram_overline(IdeogramOverline::Double);
        let cases = [
            ("53", overline()),
            ("62", ideogram_overline(IdeogramOverline::Single)),
            ("63", double),
        ];
        for stroke in [1.0, 2.0, 3.0] {
            let m = Metrics {
                stroke_size: stroke,
                ..NORMAL
            };
            for (name, over_flags) in cases {
                let mut both = stressed();
                both.set_overline(over_flags.overline());
                both.set_ideogram_overline(over_flags.ideogram_overline());
                let (over_first, over_second) = s2_block_with(over_flags, m);
                let (first, second) = s2_block_with(both, m);
                let what = format!("{name} / stroke {stroke}");
                let lowest = over_first.iter().map(|p| p.1).max().unwrap_or(0);
                let dot_top = first
                    .iter()
                    .filter(|p| !over_first.contains(p))
                    .map(|p| p.1)
                    .min()
                    .unwrap_or(0);
                assert!(!over_first.is_empty(), "{what}");
                assert_eq!(dot_top, lowest + 2, "{what}: one empty row");
                assert!(first.iter().all(|p| p.1 != lowest + 1), "{what}");
                // The overline is unchanged and the dot is only on the top row.
                assert!(over_first.is_subset(&first), "{what}");
                assert_eq!(second, over_second, "{what}: nothing but the overline");
            }
        }
    }

    /// The bounding box `(width, height)` of the pixels of one dot.
    fn extent(dot: &Pixels) -> (i32, i32) {
        let span = |f: fn(&(i32, i32)) -> i32| {
            dot.iter().map(f).max().unwrap_or(0) - dot.iter().map(f).min().unwrap_or(0) + 1
        };
        (span(|p| p.0), span(|p| p.1))
    }

    #[test]
    fn a_stress_dot_stays_round_when_the_height_is_limited() {
        // A stroke of 40 asks for a dot of 80 px; a 16 px cell limits the
        // height to a quarter, 4 px, and the dot is 4 px wide as well.
        let m = Metrics {
            stroke_size: 40.0,
            ..NORMAL
        };
        let dot = pixels(&stress_quads(&[1], m));
        let (w, h) = extent(&dot);
        assert_eq!((w, h), (4, 4));
        let (x0, y0) = (
            dot.iter().map(|p| p.0).min().unwrap_or(0),
            dot.iter().map(|p| p.1).min().unwrap_or(0),
        );
        assert!(!dot.contains(&(x0, y0)), "a disc, not a square");
        // Over a wide character the dot is still round, and centred.
        let wide = pixels(&stress_quads(&[2], m));
        assert_eq!(extent(&wide), (4, 4));
        assert_eq!(wide.iter().map(|p| p.0).min(), Some(6));

        // In an `s = 2` block the limit is the block's quarter, 8 px.
        let (first, second) = s2_block_with(stressed(), m);
        assert!(second.is_empty());
        let left: Pixels = first.iter().copied().filter(|p| p.0 < 16).collect();
        assert_eq!(extent(&left), (8, 8));
    }

    #[test]
    fn a_blocks_other_lines_are_drawn_per_row_as_for_ordinary_text() {
        let sizing = block_sizing(1, None);
        let mut dashed = decorations(UnderlineStyle::Curly);
        dashed.insert(FontDecorations::Strikethrough);
        let cases = [
            decorations(UnderlineStyle::Single),
            dashed,
            strikethrough(),
            overline(),
            ideogram_underline(IdeogramUnderline::Double),
            ideogram_overline(IdeogramOverline::Double),
        ];
        for flags in cases {
            let block = deco_for(
                &block_rows(vec![vec![block_run(
                    flags,
                    sizing,
                    (0, 4),
                    &[(0.0, 1), (8.0, 1), (16.0, 1), (24.0, 1)],
                    (0, 0, 4),
                )]]),
                NORMAL,
            );
            let ordinary = deco_for(
                &[make_run_line(
                    &[(4, default_colors())],
                    flags,
                    LineWidth::Normal,
                )],
                NORMAL,
            );
            assert!(!block.is_empty());
            assert_eq!(positions(&block), positions(&ordinary), "{flags:?}");
        }
    }

    #[test]
    fn a_block_split_across_font_faces_is_framed_once_and_marked_whole() {
        // Two characters in two runs: the first owns no columns.
        let sizing = block_sizing(1, None);
        let two_runs = |flags| {
            block_rows(vec![vec![
                block_run(flags, sizing, (0, 2), &[(0.0, 1)], (0, 1, 2)),
                block_run(flags, sizing, (0, 2), &[(8.0, 1)], (1, 0, 2)),
            ]])
        };
        let one_run = |flags| {
            block_rows(vec![vec![block_run(
                flags,
                sizing,
                (0, 2),
                &[(0.0, 1), (8.0, 1)],
                (0, 0, 2),
            )]])
        };
        for flags in [framed(), framing(Framing::Encircled), stressed()] {
            assert_eq!(
                pixels(&deco_for(&two_runs(flags), NORMAL)),
                pixels(&deco_for(&one_run(flags), NORMAL)),
                "{flags:?}"
            );
        }
    }

    /// Two characters of half-size text in a one-row block of two columns,
    /// centred vertically, on a row of the given width.
    fn half_size_block_line(flags: FontDecorationFlags, lw: LineWidth) -> Arc<ShapedLine> {
        let sizing = TextSizing {
            vertical: VerticalAlign::Centre,
            ..block_sizing(1, Some((1, 2)))
        };
        Arc::new(ShapedLine {
            runs: vec![block_run(
                flags,
                sizing,
                (0, 2),
                &[(0.0, 1), (4.0, 1)],
                (0, 0, 2),
            )],
            line_width: lw,
        })
    }

    /// The marks of that block on row 1 (16 px cells) of a double-width row.
    fn double_width_block(flags: FontDecorationFlags) -> Pixels {
        let plain_row = make_run_line(&[(1, default_colors())], plain(), LineWidth::Normal);
        let line = half_size_block_line(flags, LineWidth::DoubleWidth);
        pixels(&deco_for(&[plain_row, line], NORMAL))
    }

    /// The marks of that block on the two rows of a DECDHL pair at rows 0 and 1.
    fn double_height_block(flags: FontDecorationFlags) -> (Pixels, Pixels) {
        let quads = deco_for(
            &[
                half_size_block_line(flags, LineWidth::DoubleHeightTop),
                half_size_block_line(flags, LineWidth::DoubleHeightBottom),
            ],
            NORMAL,
        );
        let all = pixels(&quads);
        (
            all.iter().copied().filter(|p| p.1 < 16).collect(),
            all.iter().copied().filter(|p| p.1 >= 16).collect(),
        )
    }

    fn ring_pixels(
        box_top: f32,
        box_height: f32,
        (tx, ty): (f32, f32),
        xs: &[(f32, f32)],
    ) -> Pixels {
        let ring = FrameMetrics {
            box_top,
            box_height,
            ty,
            tx,
        };
        let mut quads = Vec::new();
        for &x in xs {
            push_ellipse(&mut quads, &ring, x, [0.0; 4]);
        }
        pixels(&decode_quads(&quads))
    }

    #[test]
    fn marks_of_a_one_row_block_scale_horizontally_on_a_double_width_row() {
        // The block's characters are 4 px wide, its text box 8 px tall at the
        // top of the row; on a double-width row everything is twice as wide.
        let ring = double_width_block(framing(Framing::Encircled));
        // Row 1 starts at y = 16; the text box is centred: 4..12 -> 20..28.
        assert_eq!(
            ring,
            ring_pixels(20.0, 8.0, (2.0, 1.0), &[(0.0, 8.0), (8.0, 16.0)])
        );

        // The frame spans the block's two columns, 16 px, doubled to 32.
        let frame = double_width_block(framed());
        assert_eq!(frame, frame_pixels((0, 32), (16, 32), (2, 1), (true, true)));

        // The dot is centred over each character at the block's top, 2 px wide.
        let dots = double_width_block(stressed());
        let want: Pixels = rect_pixels((3, 5), (17, 18))
            .union(&rect_pixels((11, 13), (17, 18)))
            .copied()
            .collect();
        assert_eq!(dots, want);
    }

    #[test]
    fn marks_of_a_one_row_block_on_a_double_height_pair_are_the_doubled_box_clipped_to_each_half() {
        // Doubled vertically as well as horizontally: the block's box is 32 px
        // tall over the pair, its text box 16 px tall from y = 8, its
        // characters 8 px wide.
        let (top, bottom) = double_height_block(framing(Framing::Encircled));
        let whole = ring_pixels(8.0, 16.0, (2.0, 2.0), &[(0.0, 8.0), (8.0, 16.0)]);
        assert!(top.iter().all(|p| p.1 < 16) && bottom.iter().all(|p| p.1 >= 16));
        assert!(!top.is_empty() && !bottom.is_empty());
        let mut union = top;
        union.extend(bottom);
        assert_eq!(union, whole);

        let (top, bottom) = double_height_block(framed());
        let whole = frame_pixels((0, 32), (0, 32), (2, 2), (true, true));
        assert_eq!(top, whole.iter().copied().filter(|p| p.1 < 16).collect());
        assert_eq!(
            bottom,
            whole.iter().copied().filter(|p| p.1 >= 16).collect()
        );

        // The dots sit at the top of the pair, so only the top half has them:
        // 2 x 2 squares, centred over each 8 px character.
        let (top, bottom) = double_height_block(stressed());
        assert!(bottom.is_empty(), "{bottom:?}");
        let want: Pixels = rect_pixels((3, 5), (2, 4))
            .union(&rect_pixels((11, 13), (2, 4)))
            .copied()
            .collect();
        assert_eq!(top, want);
    }
}
