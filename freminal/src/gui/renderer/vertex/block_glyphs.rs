// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Foreground instances for text sizing blocks.
//!
//! A block is `s × w` columns by `s` rows of cells. Its text is shaped once, as
//! a run of its own (see `shaping::block_runs`), and every row of the block
//! draws its own slice of that run: the block's glyphs, positioned in the
//! block's box and clipped to the row's cell rectangle. A slice never draws
//! outside its row and its columns, so a row that is redrawn alone (a bounded
//! rebuild, or a block whose top row has scrolled away) draws exactly the pixels
//! that row owns, and damage by row epoch is complete.
//!
//! Superscript and subscript (SGR 73 and 74) draw through the same frame: a
//! glyph of such a run is half-size text in a one-row block of its own cells
//! (see [`emit_scaled_run`]), which is why they live here.
//!
//! # Geometry
//!
//! All lengths here are pixels before the row's own scaling (double width and
//! height lines), which [`push_clipped`] applies last, as the ordinary glyph
//! path does. `y` is measured down from the top of the row being drawn, so the
//! block's top edge sits at `-dy × cell height`.
//!
//! * The block's *box* is `columns × cell width` wide and `s × cell height` tall.
//! * With a fraction `n/d` the text is drawn at `n/d` of the block's size and
//!   placed in the box by `h` (the text's real width within the box's width)
//!   and `v` (its line box within the box's height): left, right or centre; top,
//!   bottom or centre. Without a fraction `h` and `v` do nothing and the text
//!   starts at the box's top left.
//! * Text whose width at the fraction exceeds the block's `w` cells is shrunk
//!   uniformly, on both axes, until it fits; it is never truncated. Text that
//!   already fits at the fraction is not shrunk. The shrunk text is aligned
//!   like any other.
//! * Glyphs are rasterised at the size they are drawn at (the block's size
//!   scaled by the shrink), so text shrunk to fit costs atlas space and
//!   instances in proportion to what is visible. Shaping keeps only the glyphs
//!   a pixel wide or more (see `shaping::block_runs`).
//! * Glyph offsets from the block's origin come from shaping, already at the
//!   block's scale. The only scales applied here are the shrink and the ratio
//!   between the glyph's ideal size and the whole-pixel size it was rasterised
//!   at.
//!
//! # Kinds of glyph
//!
//! * Ordinary glyphs of the primary face are placed on the area's baseline.
//! * Colour glyphs (emoji) are fitted to the glyph's advance and the area's line
//!   box, as in a single cell, never enlarged past their bitmap.
//! * Box-drawing and block-element glyphs are one stretched cell bitmap per
//!   glyph, filling the glyph's advance by the area's line box exactly.
//! * Glyphs of a fallback face are mapped from that face's cell to the area's
//!   line box with independent per-axis ratios, as in a single cell.

use conv2::{ApproxFrom, RoundToNearest, RoundToZero};
use freminal_common::buffer_states::text_sizing::{
    ExplicitWidth, FractionalScale, HorizontalAlign, TextScale, TextSizing, VerticalAlign,
};

use super::glyph_cells::glyph_cells;
use super::{
    ExtraCursorTextColor, ExtraCursorTextRun, FgRenderOptions, RowGlyphParams,
    cell_effective_bg_undimmed, cell_effective_fg, fit_color_glyph_rect, gl_f32, gl_f32_u32,
    is_cell_highlighted, text_override_in,
};
use crate::gui::atlas::{AtlasEntry, GlyphAtlas, GlyphKey};
use crate::gui::colors::selection_text_f;
use crate::gui::font_manager::FontManager;
use crate::gui::shaping::{
    BlockPlacement, ShapedBlock, ShapedGlyph, ShapedLine, ShapedRun, fit_shrink, scale_factor,
    scaled_size_px,
};
use freminal_common::buffer_states::fonts::{BlinkState, Concealment};
use freminal_common::colors::ResolvedColors;
use std::sync::Arc;

/// One glyph's quad before clipping: top-left and size in pixels, texture
/// coordinates, and the shader's colour flag.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Quad {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    uv: [f32; 4],
    is_color: f32,
}

/// Where a block's text goes within one row of the block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct BlockFrame {
    /// Left edge of the block's box; the origin the shaped offsets count from.
    left: f32,
    /// Width of the block's box.
    width: f32,
    /// Left edge of the text area.
    area_left: f32,
    /// Top of the text's line box, measured from the top of this row.
    text_top: f32,
    /// Height of the text's line box.
    line_height: f32,
    /// Distance from the top of the line box to its baseline.
    ascent: f32,
    /// The uniform scale that makes text wider than the block fit it (at most 1).
    shrink: f32,
    /// The whole-pixel size glyphs are rasterised at: the block's size scaled
    /// by the shrink, so shrunk text costs atlas space at the size it is drawn.
    draw_size_px: u16,
    /// How many drawn pixels one pixel of the rasterised glyph stands for.
    raster_ratio: f32,
    /// How many pixels one pixel of the base-size font stands for in the
    /// rasterised glyph: the rasterised size over the base size.
    raster_scale: f32,
    /// How many pixels of the block's unshrunk size one pixel of the
    /// rasterised glyph stands for, times the shrink: `1` when nothing is
    /// shrunk and close to `1` otherwise (the size is a whole pixel count).
    bitmap_shrink: f32,
    /// The base cell's width.
    cell_width: f32,
    /// The base cell's height.
    cell_height: f32,
    /// How many columns the block covers on this row.
    columns: usize,
    /// The right edge of the pane in pixels; nothing is drawn past it.
    viewport_right: f32,
}

/// What [`BlockFrame::new`] needs about the run, the font and the row.
#[derive(Debug, Clone, Copy)]
pub(super) struct BlockInputs {
    /// The block's sizing, size and natural text width.
    pub block: ShapedBlock,
    /// The column of the block's first cell.
    pub col_start: usize,
    /// The base cell width, in pixels.
    pub cell_width: f32,
    /// The base cell height, in pixels.
    pub cell_height: f32,
    /// Distance from the top of a base cell to its baseline.
    pub ascent: f32,
    /// The base font's pixels per em.
    pub base_ppem: f32,
    /// The right edge of the pane in pixels, or `f32::MAX` when it is not known.
    pub viewport_right: f32,
}

/// The share of the area's width or height before the area: `0` for left or
/// top, `1` for right or bottom, one half for the centre.
const fn horizontal_share(align: HorizontalAlign) -> f32 {
    match align {
        HorizontalAlign::Left => 0.0,
        HorizontalAlign::Right => 1.0,
        HorizontalAlign::Centre => 0.5,
    }
}

/// See [`horizontal_share`].
const fn vertical_share(align: VerticalAlign) -> f32 {
    match align {
        VerticalAlign::Top => 0.0,
        VerticalAlign::Bottom => 1.0,
        VerticalAlign::Centre => 0.5,
    }
}

/// The fraction `n/d` of a sizing as a number, or `1` when it has none.
fn fraction(sizing: TextSizing) -> f32 {
    sizing.fractional.map_or(1.0, |f| {
        f32::from(f.numerator()) / f32::from(f.denominator())
    })
}

/// Where a block's row slice puts the block's box and its text: the geometry
/// the glyphs and the decorations around them are both laid out from.
///
/// Small and inlined everywhere, so the decorations can share it without
/// adding a caller to [`BlockFrame::new`], which the per-glyph superscript and
/// subscript path relies on being inlined into it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct BlockLayout {
    /// Left edge of the block's box.
    left: f32,
    /// Width of the block's box.
    width: f32,
    /// Left edge of the text area.
    area_left: f32,
    /// Top of the text's line box, measured from the top of this row.
    text_top: f32,
    /// Height of the text's line box.
    line_height: f32,
    /// The uniform scale that makes text wider than the block fit it (at most 1).
    shrink: f32,
    /// Top of the block's box, measured from the top of this row.
    top: f32,
    /// Height of the block's box.
    height: f32,
}

impl BlockLayout {
    #[inline]
    fn new(inputs: &BlockInputs) -> Self {
        let BlockInputs {
            block,
            col_start,
            cell_width,
            cell_height,
            ..
        } = *inputs;
        let sizing = block.placement.sizing;
        let scale = f32::from(sizing.scale.get());
        let columns = usize::from(block.placement.columns);
        let fraction = fraction(sizing);

        let left = gl_f32(col_start) * cell_width;
        let width = gl_f32(columns) * cell_width;
        let height = scale * cell_height;

        // The text fits when its natural cells, at the fraction, fit the `w`
        // cells the block was given; otherwise every glyph is scaled down by
        // the same ratio.
        let rendered = gl_f32(block.natural_columns) * fraction;
        let shrink = fit_shrink(block.natural_columns, block.placement.columns, sizing);

        // Alignment applies only to a fractional scale; without one the text
        // starts at the block's top left whatever `v` and `h` say.
        let aligned = |share: f32| sizing.fractional.map_or(0.0, |_| share);
        let text_width = rendered * shrink * scale * cell_width;
        let area_left = (width - text_width)
            .max(0.0)
            .mul_add(aligned(horizontal_share(sizing.horizontal)), left);
        let line_height = height * fraction * shrink;
        let top = -f32::from(block.placement.dy) * cell_height;
        // Text shrunk to fit sits in the middle of the block's height rather
        // than at its top (the protocol leaves the placement of text that does
        // not fit to the terminal). A fraction keeps its own `v`.
        let vertical = if shrink < 1.0 && sizing.fractional.is_none() {
            vertical_share(VerticalAlign::Centre)
        } else {
            aligned(vertical_share(sizing.vertical))
        };
        let text_top = (height - line_height).mul_add(vertical, top);
        Self {
            left,
            width,
            area_left,
            text_top,
            line_height,
            shrink,
            top,
            height,
        }
    }
}

impl BlockFrame {
    /// The frame of the row slice `inputs` describes.
    pub(super) fn new(inputs: &BlockInputs) -> Self {
        let BlockInputs {
            block,
            cell_width,
            cell_height,
            ascent,
            base_ppem,
            viewport_right,
            ..
        } = *inputs;
        let BlockLayout {
            left,
            width,
            area_left,
            text_top,
            line_height,
            shrink,
            ..
        } = BlockLayout::new(inputs);
        let factor = scale_factor(block.placement.sizing);
        let columns = usize::from(block.placement.columns);

        let size_px = f32::from(block.size_px.max(1));
        let draw_size_px =
            <u16 as ApproxFrom<f32, RoundToNearest>>::approx_from((size_px * shrink).max(1.0))
                .unwrap_or(u16::MAX);
        let draw_px = f32::from(draw_size_px);
        let ppem = base_ppem.max(f32::EPSILON);
        Self {
            left,
            width,
            area_left,
            text_top,
            line_height,
            ascent: ascent * factor * shrink,
            shrink,
            draw_size_px,
            raster_ratio: factor * ppem * shrink / draw_px,
            raster_scale: draw_px / ppem,
            bitmap_shrink: shrink * size_px / draw_px,
            cell_width,
            cell_height,
            columns,
            viewport_right,
        }
    }

    /// Where a glyph the shaper put at `x_px` has its pen.
    fn pen_x(&self, x_px: f32) -> f32 {
        (x_px - self.left).mul_add(self.shrink, self.area_left)
    }

    /// The block column (counted from the block's first) the pen at `pen` is in.
    fn column_at(&self, pen: f32) -> usize {
        let index = ((pen - self.left) / self.cell_width).floor().max(0.0);
        <usize as ApproxFrom<f32, RoundToZero>>::approx_from(index)
            .unwrap_or(0)
            .min(self.columns.saturating_sub(1))
    }

    /// The pixels a glyph of `cells` cells advances, at the text's scale.
    fn advance(&self, cells: usize) -> f32 {
        gl_f32(cells.max(1)) * self.cell_width * self.line_height / self.cell_height
    }
}

/// Where a block's row slice puts the block's box and its characters, for the
/// decorations drawn around them (frame, ellipse, stress dot).
///
/// Every length is in pixels before the row's own scaling, `y` measured down
/// from the top of the row being drawn, as in [`BlockFrame`]; both lay out
/// from the same [`BlockLayout`].
#[derive(Debug, Clone, Copy)]
pub(in crate::gui::renderer) struct BlockDecorationGeometry {
    layout: BlockLayout,
    cell_width: f32,
    cell_height: f32,
    /// Left edge of the block's box.
    pub left: f32,
    /// Right edge of the block's box.
    pub right: f32,
    /// Top edge of the block's box; negative on every row below the first.
    pub top: f32,
    /// Bottom edge of the block's box.
    pub bottom: f32,
    /// Top of the text's line box, which every character's box shares.
    pub text_top: f32,
    /// Height of the text's line box.
    pub text_height: f32,
    /// How many base cells one cell of the drawn text stands for: the block's
    /// scale times its fraction times the shrink that fits it.
    pub text_scale: f32,
}

impl BlockDecorationGeometry {
    /// The geometry of the row slice of `block` whose run starts at `col_start`.
    pub(in crate::gui::renderer) fn new(
        block: ShapedBlock,
        col_start: usize,
        cell_width: f32,
        cell_height: f32,
    ) -> Self {
        let layout = BlockLayout::new(&BlockInputs {
            block,
            col_start,
            cell_width,
            cell_height,
            ascent: 0.0,
            base_ppem: 1.0,
            viewport_right: f32::MAX,
        });
        Self {
            layout,
            cell_width,
            cell_height,
            left: layout.left,
            right: layout.left + layout.width,
            top: layout.top,
            bottom: layout.top + layout.height,
            text_top: layout.text_top,
            text_height: layout.line_height,
            text_scale: layout.line_height / cell_height.max(f32::EPSILON),
        }
    }

    /// The horizontal extent `(left, right)` of each character `glyph` shows,
    /// in order: one for an ordinary glyph, one per character for a ligature,
    /// none for a mark that advances nothing and shares its base's extent.
    pub(in crate::gui::renderer) fn character_spans(
        &self,
        glyph: &ShapedGlyph,
    ) -> impl Iterator<Item = (f32, f32)> + use<> {
        let layout = &self.layout;
        let mut left = (glyph.x_px - layout.left).mul_add(layout.shrink, layout.area_left);
        let column = self.cell_width * layout.line_height / self.cell_height;
        glyph.character_widths().map(move |width| {
            let right = gl_f32(width).mul_add(column, left);
            let span = (left, right);
            left = right;
            span
        })
    }
}

/// Emit every block run of `shaped_lines`, row by row.
///
/// Kept out of line and cold: the ordinary pass only notes that a window has
/// blocks, and the loop over ordinary runs does not carry the block drawing.
#[cold]
#[inline(never)]
pub(super) fn emit_block_pass(
    instances: &mut Vec<f32>,
    surroundings: (&mut GlyphAtlas, &FontManager),
    shaped_lines: &[Arc<ShapedLine>],
    (cell_height, ascent): (u32, f32),
    (opts, colors): (&FgRenderOptions<'_>, &ResolvedColors),
    left_out: &mut Vec<usize>,
) {
    let (atlas, font_manager) = surroundings;
    let viewport_right = viewport_right(opts, font_manager);
    for (row_idx, line) in shaped_lines.iter().enumerate() {
        let row_params =
            RowGlyphParams::new(line.line_width, gl_f32_u32(cell_height), row_idx, ascent);
        let row_text = opts
            .extra_text
            .map_or(&[][..], |overrides| overrides.row_runs(row_idx));
        let refused_before = atlas.pin_refusals();
        for run in &line.runs {
            let Some(block) = run.block else {
                continue;
            };
            emit_block_row(
                instances,
                run,
                block,
                (&mut *atlas, font_manager, &row_params),
                &BlockStyle {
                    row_idx,
                    row_text,
                    opts,
                    colors,
                    viewport_right,
                },
            );
        }
        if atlas.pin_refusals() != refused_before && !left_out.contains(&row_idx) {
            left_out.push(row_idx);
        }
    }
}

/// The right edge of the pane in pixels, or `f32::MAX` when its width is not known.
fn viewport_right(opts: &FgRenderOptions<'_>, font_manager: &FontManager) -> f32 {
    if opts.term_width_cols == 0 {
        f32::MAX
    } else {
        gl_f32(opts.term_width_cols) * gl_f32_u32(font_manager.cell_width())
    }
}

/// How the text of a block run on one row is coloured.
pub(super) struct BlockStyle<'a> {
    /// The row being drawn.
    pub row_idx: usize,
    /// The extra cursors' text colours on this row.
    pub row_text: &'a [ExtraCursorTextRun],
    /// The frame's foreground options.
    pub opts: &'a FgRenderOptions<'a>,
    /// The resolved palette.
    pub colors: &'a ResolvedColors,
    /// The right edge of the pane in pixels, or `f32::MAX` when not known.
    pub viewport_right: f32,
}

/// Emit one row's slice of a block run, coloured cell by cell as ordinary text
/// is: an extra cursor's text colour first, then the selection, then the run's.
///
/// Kept out of line and cold, with the colour logic, so the loop over ordinary
/// runs does not carry it.
fn emit_block_row(
    instances: &mut Vec<f32>,
    run: &ShapedRun,
    block: ShapedBlock,
    surroundings: (&mut GlyphAtlas, &FontManager, &RowGlyphParams),
    style: &BlockStyle<'_>,
) {
    if !run_is_visible(run, style.opts) {
        return;
    }
    let fg_at = text_colour_at(run, style);
    emit_block_run(
        instances,
        run,
        block,
        surroundings,
        (&fg_at, style.viewport_right),
    );
}

/// Whether the run's text shows at this moment: concealed text never does,
/// and blinking text is hidden half the time.
const fn run_is_visible(run: &ShapedRun, opts: &FgRenderOptions<'_>) -> bool {
    if matches!(run.concealment, Concealment::Concealed) {
        return false;
    }
    match run.blink {
        BlinkState::None => true,
        BlinkState::Slow => opts.text_blink_slow_visible,
        BlinkState::Fast => opts.text_blink_fast_visible,
    }
}

/// The text colour of one column of `run`'s row: an extra cursor's text colour
/// first, then the selection's, then the run's own.
fn text_colour_at<'a>(
    run: &'a ShapedRun,
    style: &'a BlockStyle<'a>,
) -> impl Fn(usize) -> [f32; 4] + 'a {
    let normal_fg = cell_effective_fg(
        &run.colors,
        run.font_decorations,
        style.opts.screen_inversion,
        style.colors,
    );
    move |col| match text_override_in(style.row_text, col, 1) {
        Some(ExtraCursorTextColor::Color(rgba)) => rgba,
        Some(ExtraCursorTextColor::CellBackground) => {
            cell_effective_bg_undimmed(&run.colors, style.opts.screen_inversion, style.colors)
        }
        None if is_cell_highlighted(
            style.row_idx,
            col,
            style.opts.selection,
            style.opts.selection_shape,
            style.opts.selected_blocks,
        ) =>
        {
            selection_text_f(style.colors, normal_fg, || {
                cell_effective_bg_undimmed(&run.colors, style.opts.screen_inversion, style.colors)
            })
        }
        None => normal_fg,
    }
}

/// The sizing of a superscript or subscript glyph: half the cell's size, at the
/// left of its cell, in the top, bottom or middle half of the cell's height.
fn script_sizing(vertical: VerticalAlign) -> TextSizing {
    TextSizing {
        scale: TextScale::clamped(1),
        width: ExplicitWidth::NATURAL,
        fractional: FractionalScale::new(1, 2),
        vertical,
        horizontal: HorizontalAlign::Left,
    }
}

/// Emit one row's text of a run drawn as superscript, subscript or both: each
/// glyph at half size in a half-height box of its own cell, `vertical` of the
/// cell's height down, its pen at the cell's left edge.
///
/// A glyph is placed exactly as a one-row block of half-size text is, so every
/// kind of glyph (ordinary, fallback, colour, procedural) lands in the half box
/// the same way and rasterises at the half size: the glyph key carries it and
/// the atlas never mixes sizes. The row's own scaling (double width and height
/// lines) applies on top, and the clip is the glyph's cells and the row.
///
/// Kept out of line and cold: the ordinary loop only tests the run's flags
/// once and must not grow around this.
#[cold]
#[inline(never)]
pub(super) fn emit_scaled_run(
    instances: &mut Vec<f32>,
    run: &ShapedRun,
    surroundings: (&mut GlyphAtlas, &FontManager, &RowGlyphParams),
    (row_idx, row_text): (usize, &[ExtraCursorTextRun]),
    (opts, colors): (&FgRenderOptions<'_>, &ResolvedColors),
) {
    let Some(vertical) = run.font_decorations.script_alignment() else {
        return;
    };
    if !run_is_visible(run, opts) {
        return;
    }
    let (atlas, font_manager, row_params) = surroundings;
    let style = BlockStyle {
        row_idx,
        row_text,
        opts,
        colors,
        viewport_right: viewport_right(opts, font_manager),
    };
    let fg_at = text_colour_at(run, &style);
    let [cell_top, cell_bottom] = row_params.cell_y_range;
    let sizing = script_sizing(vertical);
    let factor = scale_factor(sizing);
    let base = BlockInputs {
        block: ShapedBlock {
            placement: BlockPlacement {
                sizing,
                columns: 1,
                dy: 0,
                offset_columns: 0,
                trailing_columns: 0,
            },
            size_px: scaled_size_px(font_manager.rasterization_ppem(), sizing),
            natural_columns: 0,
        },
        col_start: run.col_start,
        cell_width: gl_f32_u32(font_manager.cell_width()),
        cell_height: cell_bottom - cell_top,
        ascent: row_params.baseline_y - cell_top,
        base_ppem: font_manager.rasterization_ppem(),
        viewport_right: style.viewport_right,
    };

    for cells in glyph_cells(run, base.cell_width) {
        let glyph = cells.glyph;
        let (col, columns) = (cells.col, cells.columns);
        let mut inputs = base;
        inputs.col_start = col;
        inputs.block.placement.columns = u8::try_from(columns).unwrap_or(u8::MAX);
        let frame = BlockFrame::new(&inputs);

        // The shaper's offsets are at the full size: the glyph's distance from
        // its cell's left edge and its raise both scale with it.
        let cell_left = frame.left;
        let pen = (glyph.x_px - cell_left).mul_add(factor, cell_left);
        let mut scaled = glyph.clone();
        scaled.y_offset *= factor;
        if let Some(quad) = glyph_quad(&frame, &scaled, pen, atlas, font_manager) {
            push_clipped(
                instances,
                &quad,
                &|column| fg_at(col + column),
                &frame,
                row_params,
            );
        }
    }
}

/// Emit one row's slice of a block run: one instance per glyph that reaches
/// the row. `fg_at` gives the text colour for a column of the row.
///
/// Kept out of line and cold: a window with blocks is the exception, and the
/// ordinary per-run loop must not grow around it.
fn emit_block_run(
    instances: &mut Vec<f32>,
    run: &ShapedRun,
    block: ShapedBlock,
    surroundings: (&mut GlyphAtlas, &FontManager, &RowGlyphParams),
    (fg_at, viewport_right): (&dyn Fn(usize) -> [f32; 4], f32),
) {
    let (atlas, font_manager, row_params) = surroundings;
    let [cell_top, cell_bottom] = row_params.cell_y_range;
    let frame = BlockFrame::new(&BlockInputs {
        block,
        col_start: run.col_start,
        cell_width: gl_f32_u32(font_manager.cell_width()),
        cell_height: cell_bottom - cell_top,
        ascent: row_params.baseline_y - cell_top,
        base_ppem: font_manager.rasterization_ppem(),
        viewport_right,
    });
    for glyph in &run.glyphs {
        let pen = frame.pen_x(glyph.x_px);
        let Some(quad) = glyph_quad(&frame, glyph, pen, atlas, font_manager) else {
            continue;
        };
        push_clipped(
            instances,
            &quad,
            &|column| fg_at(run.col_start + column),
            &frame,
            row_params,
        );
    }
}

/// The unclipped quad for `glyph`, whose pen is at `pen`, or `None` when it has
/// nothing to draw.
fn glyph_quad(
    frame: &BlockFrame,
    glyph: &ShapedGlyph,
    pen: f32,
    atlas: &mut GlyphAtlas,
    font_manager: &FontManager,
) -> Option<Quad> {
    if crate::gui::box_drawing::is_procedural(glyph.source_char) && glyph.cell_width == 1 {
        return procedural_quad(frame, glyph, pen, atlas, font_manager);
    }

    let key = GlyphKey {
        glyph_id: glyph.glyph_id,
        face_id: glyph.face_id,
        size_px: frame.draw_size_px,
    };
    let entry = atlas.get_or_insert(key, font_manager)?.clone();
    if entry.width == 0 || entry.height == 0 {
        return None;
    }

    if glyph.is_color {
        return color_quad(frame, glyph, pen, &entry);
    }
    if let Some((fb_cell_h, fb_baseline, fb_cell_w)) =
        font_manager.fallback_cell_metrics(glyph.face_id)
        && fb_cell_h > 0.0
        && fb_cell_w > 0.0
    {
        return Some(fallback_quad(
            frame,
            glyph,
            pen,
            &entry,
            (fb_cell_w, fb_cell_h, fb_baseline),
        ));
    }
    Some(primary_quad(frame, glyph, pen, &entry))
}

/// A glyph of the primary face, on the area's baseline.
fn primary_quad(frame: &BlockFrame, glyph: &ShapedGlyph, pen: f32, entry: &AtlasEntry) -> Quad {
    let unit = frame.raster_ratio;
    let above_baseline = f32::from(entry.bearing_y).mul_add(unit, glyph.y_offset * frame.shrink);
    Quad {
        x: f32::from(entry.bearing_x).mul_add(unit, pen),
        y: frame.text_top + frame.ascent - above_baseline,
        width: f32::from(entry.width) * unit,
        height: f32::from(entry.height) * unit,
        uv: entry.uv_rect,
        is_color: 0.0,
    }
}

/// A colour glyph, fitted to its advance and the area's line box.
fn color_quad(
    frame: &BlockFrame,
    glyph: &ShapedGlyph,
    pen: f32,
    entry: &AtlasEntry,
) -> Option<Quad> {
    let fitted = fit_color_glyph_rect(
        f32::from(entry.width),
        f32::from(entry.height),
        pen,
        frame.advance(glyph.cell_width),
        frame.text_top,
        frame.line_height,
    );
    (fitted.width > 0.0 && fitted.height > 0.0).then_some(Quad {
        x: fitted.x0,
        y: fitted.y0,
        width: fitted.width,
        height: fitted.height,
        uv: entry.uv_rect,
        is_color: 1.0,
    })
}

/// A box-drawing or block-element glyph: the cell-sized bitmap stretched over
/// the glyph's advance and the area's line box.
fn procedural_quad(
    frame: &BlockFrame,
    glyph: &ShapedGlyph,
    pen: f32,
    atlas: &mut GlyphAtlas,
    font_manager: &FontManager,
) -> Option<Quad> {
    use conv2::RoundToNearest;
    let bearing_y =
        <i16 as ApproxFrom<f32, RoundToNearest>>::approx_from(frame.ascent / frame.shrink)
            .unwrap_or(0);
    let entry = atlas
        .get_or_insert_procedural(
            glyph.source_char,
            font_manager.cell_width(),
            font_manager.cell_height(),
            bearing_y,
        )?
        .clone();
    (entry.width != 0 && entry.height != 0).then_some(Quad {
        x: pen,
        y: frame.text_top,
        width: frame.advance(glyph.cell_width),
        height: frame.line_height,
        uv: entry.uv_rect,
        is_color: 0.0,
    })
}

/// A glyph of a fallback face, mapped from that face's cell to the area's line
/// box. `face` is the fallback face's cell `(width, height, baseline)` at the
/// base size.
fn fallback_quad(
    frame: &BlockFrame,
    glyph: &ShapedGlyph,
    pen: f32,
    entry: &AtlasEntry,
    face: (f32, f32, f32),
) -> Quad {
    let (fb_cell_w, fb_cell_h, fb_baseline) = face;
    // Bitmap pixels to box pixels. The bitmap is `raster_scale` times the base
    // size and the line box is that much taller than a base cell, so the ratio
    // is the single-cell one, then the shrink.
    let sx = frame.cell_width / fb_cell_w * frame.bitmap_shrink;
    let sy = frame.cell_height / fb_cell_h * frame.bitmap_shrink;
    let natural_top = fb_baseline.mul_add(frame.raster_scale, -f32::from(entry.bearing_y))
        - glyph.y_offset * frame.shrink / frame.raster_ratio;
    Quad {
        x: f32::from(entry.bearing_x).mul_add(sx, pen),
        y: natural_top.mul_add(sy, frame.text_top),
        width: f32::from(entry.width) * sx,
        height: f32::from(entry.height) * sy,
        uv: entry.uv_rect,
        is_color: 0.0,
    }
}

/// Apply the row's scaling to `quad`, clip it to the row's cell rectangle and
/// the block's columns, and append what is left: one instance, or one per
/// stretch of columns whose text colour differs, so a selection or an extra
/// cursor's text colour on only some of the columns a glyph covers recolours
/// only those. `fg` gives the colour of a column counted from the block's
/// first.
fn push_clipped(
    instances: &mut Vec<f32>,
    quad: &Quad,
    fg: &dyn Fn(usize) -> [f32; 4],
    frame: &BlockFrame,
    row_params: &RowGlyphParams,
) {
    let x = quad.x * row_params.x_scale;
    let width = quad.width * row_params.x_scale;
    let y = row_params.y_scale.mul_add(
        quad.y,
        row_params.cell_y_range[0] + row_params.y_origin_shift,
    );
    let height = quad.height * row_params.y_scale;
    if width <= 0.0 || height <= 0.0 {
        return;
    }

    let min_x = frame.left * row_params.x_scale;
    // A double-width row doubles the block's extent, which can pass the pane's
    // right edge; the pane is the limit, as the row's damage rect is.
    let max_x = ((frame.left + frame.width) * row_params.x_scale).min(frame.viewport_right);
    let [min_y, max_y] = row_params.cell_y_range;
    let x0 = x.max(min_x);
    let x1 = (x + width).min(max_x);
    let y0 = y.max(min_y);
    let y1 = (y + height).min(max_y);
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let [u0, v0, u1, v1] = quad.uv;
    let (du, dv) = (u1 - u0, v1 - v0);
    let (top, bottom) = ((y0 - y) / height, (y1 - y) / height);
    let mut push = |from: f32, to: f32, colour: [f32; 4]| {
        let (left, right) = ((from - x) / width, (to - x) / width);
        instances.extend_from_slice(&[
            from,
            y0,
            to - from,
            y1 - y0,
            left.mul_add(du, u0),
            top.mul_add(dv, v0),
            right.mul_add(du, u0),
            bottom.mul_add(dv, v0),
            colour[0],
            colour[1],
            colour[2],
            colour[3],
            quad.is_color,
        ]);
    };

    // The columns the clipped quad covers: its right edge belongs to the
    // column it ends in, not the one that begins there.
    let column_of = |px: f32| frame.column_at(px / row_params.x_scale);
    let first = column_of(x0);
    let last = column_of((frame.cell_width * 1.0e-3).mul_add(-row_params.x_scale, x1));
    let mut from = x0;
    let mut colour = fg(first);
    for column in first + 1..=last {
        let next = fg(column);
        if next.map(f32::to_bits) != colour.map(f32::to_bits) {
            let edge = gl_f32(column).mul_add(frame.cell_width, frame.left) * row_params.x_scale;
            push(from, edge, colour);
            from = edge;
            colour = next;
        }
    }
    push(from, x1, colour);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::shaping::BlockPlacement;
    use freminal_common::buffer_states::text_sizing::{ExplicitWidth, FractionalScale, TextScale};

    /// A 10 × 20 pixel cell with its baseline 16 pixels down, at 16 pixels per em.
    const CELL: (f32, f32, f32, f32) = (10.0, 20.0, 16.0, 16.0);

    fn sizing(
        scale: u8,
        width: u8,
        fraction: Option<(u8, u8)>,
        vertical: VerticalAlign,
        horizontal: HorizontalAlign,
    ) -> TextSizing {
        TextSizing {
            scale: TextScale::clamped(u32::from(scale)),
            width: ExplicitWidth::clamped(u32::from(width)),
            fractional: fraction.and_then(|(n, d)| FractionalScale::new(n, d)),
            vertical,
            horizontal,
        }
    }

    /// The frame of row `dy` of a block at column `col_start`, whose text is
    /// `natural` columns wide.
    fn frame(sizing: TextSizing, dy: u8, col_start: usize, natural: usize) -> BlockFrame {
        let columns =
            u8::try_from(usize::from(sizing.scale.get()) * usize::from(sizing.width.get().max(1)))
                .unwrap_or(1);
        BlockFrame::new(&BlockInputs {
            block: ShapedBlock {
                placement: BlockPlacement {
                    sizing,
                    columns,
                    dy,
                    offset_columns: 0,
                    trailing_columns: 0,
                },
                size_px: crate::gui::shaping::scaled_size_px(CELL.3, sizing),
                natural_columns: natural,
            },
            col_start,
            cell_width: CELL.0,
            cell_height: CELL.1,
            ascent: CELL.2,
            base_ppem: CELL.3,
            viewport_right: f32::MAX,
        })
    }

    fn plain(scale: u8) -> TextSizing {
        sizing(scale, 1, None, VerticalAlign::Top, HorizontalAlign::Left)
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn a_double_block_is_two_cells_wide_and_two_tall_from_its_origin() {
        let f = frame(plain(2), 0, 3, 1);
        assert!(near(f.left, 30.0) && near(f.width, 20.0));
        assert!(near(f.area_left, 30.0), "the area is the whole box");
        assert!(near(f.text_top, 0.0));
        assert!(near(f.line_height, 40.0), "two cell heights");
        assert!(near(f.ascent, 32.0), "the baseline scales with the size");
        assert!(near(f.shrink, 1.0));
    }

    #[test]
    fn a_triple_block_scales_by_three() {
        let f = frame(plain(3), 0, 0, 1);
        assert!(near(f.width, 30.0) && near(f.line_height, 60.0) && near(f.ascent, 48.0));
    }

    #[test]
    fn a_lower_row_sees_the_block_shifted_up_by_its_row_number() {
        for dy in 0..3u8 {
            let f = frame(plain(3), dy, 0, 1);
            assert!(
                near(f.text_top, -f32::from(dy) * 20.0),
                "row {dy}: {}",
                f.text_top
            );
        }
    }

    #[test]
    fn a_fraction_scales_the_area_and_not_the_cells() {
        let f = frame(
            sizing(
                1,
                1,
                Some((1, 2)),
                VerticalAlign::Top,
                HorizontalAlign::Left,
            ),
            0,
            0,
            1,
        );
        assert!(near(f.width, 10.0), "the block still covers one cell");
        assert!(near(f.line_height, 10.0), "the text is half a cell tall");
        assert!(near(f.ascent, 8.0));
    }

    #[test]
    fn vertical_alignment_places_the_area_in_the_block() {
        let at = |v| {
            frame(
                sizing(2, 1, Some((1, 2)), v, HorizontalAlign::Left),
                0,
                0,
                1,
            )
            .text_top
        };
        // The block is 40 tall, the area 20.
        assert!(near(at(VerticalAlign::Top), 0.0));
        assert!(near(at(VerticalAlign::Bottom), 20.0));
        assert!(near(at(VerticalAlign::Centre), 10.0));
    }

    #[test]
    fn horizontal_alignment_places_the_area_in_the_block() {
        let at = |h| frame(sizing(2, 1, Some((1, 2)), VerticalAlign::Top, h), 0, 4, 1).area_left;
        // The block is 20 wide from x = 40, the area 10.
        assert!(near(at(HorizontalAlign::Left), 40.0));
        assert!(near(at(HorizontalAlign::Right), 50.0));
        assert!(near(at(HorizontalAlign::Centre), 45.0));
    }

    #[test]
    fn text_wider_than_the_block_shrinks_uniformly() {
        // `w = 1` holding three cells of text: a third.
        let f = frame(plain(2), 0, 0, 3);
        assert!(near(f.shrink, 1.0 / 3.0));
        assert!(near(f.line_height, 40.0 / 3.0), "both axes shrink");
        // A pen two cells in lands two thirds of a cell, at the block's scale.
        assert!(near(f.pen_x(2.0 * 20.0), 40.0 / 3.0));
    }

    #[test]
    fn alignment_is_ignored_without_a_fraction_even_when_text_is_shrunk() {
        let f = frame(
            sizing(2, 1, None, VerticalAlign::Bottom, HorizontalAlign::Right),
            0,
            3,
            2,
        );
        assert!(near(f.shrink, 0.5));
        assert!(near(f.area_left, 30.0), "at the block's left");
        // Shrunk text sits in the middle whatever `v` says (the block is 40
        // tall, the line 20).
        assert!(near(f.text_top, 10.0), "{}", f.text_top);
    }

    #[test]
    fn text_shrunk_to_fit_is_centred_in_the_blocks_height_on_every_row() {
        // `s=3:w=1` holding three cells of text: a third of 60 pixels.
        for dy in 0..3u8 {
            let f = frame(plain(3), dy, 0, 3);
            assert!(near(f.shrink, 1.0 / 3.0));
            let top = f32::from(dy).mul_add(20.0, f.text_top);
            let bottom = 60.0 - (top + f.line_height);
            assert!(
                near(top, bottom),
                "row {dy}: gap above {top}, below {bottom}"
            );
            assert!(near(top, 20.0), "row {dy}: {top}");
        }
    }

    #[test]
    fn text_that_fits_stays_at_the_top_and_a_fraction_keeps_its_own_alignment() {
        assert!(near(frame(plain(2), 0, 0, 1).text_top, 0.0));
        let half = |v, natural| {
            frame(
                sizing(2, 1, Some((1, 2)), v, HorizontalAlign::Left),
                0,
                0,
                natural,
            )
            .text_top
        };
        assert!(near(half(VerticalAlign::Top, 1), 0.0));
        assert!(near(half(VerticalAlign::Bottom, 1), 20.0));
        // Five cells at half size are wider than the two columns, so they are
        // shrunk; `v` still places them.
        assert!(near(half(VerticalAlign::Top, 5), 0.0));
    }

    #[test]
    fn half_size_text_that_fills_the_width_is_not_shrunk() {
        // `n=1:d=2:w=1;ab`: two cells at half size are one cell wide.
        let half = |h| sizing(1, 1, Some((1, 2)), VerticalAlign::Top, h);
        let f = frame(half(HorizontalAlign::Right), 0, 2, 2);
        assert!(near(f.shrink, 1.0), "{}", f.shrink);
        assert!(near(f.line_height, 10.0), "half a cell tall");
        assert!(
            near(f.area_left, 20.0),
            "it fills the width: `h` moves nothing"
        );
        assert!(near(f.ascent, 8.0));
        assert!(near(f.pen_x(30.0), 30.0), "a pen is not scaled");
    }

    #[test]
    fn half_size_text_wider_than_its_width_shrinks_to_fit() {
        // `n=1:d=2:w=1;abc`: three cells at half size are 1.5 cells; shrunk
        // by two thirds to fit one.
        let f = frame(
            sizing(
                1,
                1,
                Some((1, 2)),
                VerticalAlign::Top,
                HorizontalAlign::Left,
            ),
            0,
            0,
            3,
        );
        assert!(near(f.shrink, 2.0 / 3.0), "{}", f.shrink);
        assert!(near(f.line_height, 20.0 * 0.5 * 2.0 / 3.0));
    }

    #[test]
    fn a_fractional_block_aligns_the_texts_real_width() {
        // One character at half size is half a cell wide inside a one-cell block.
        let at = |h| frame(sizing(1, 1, Some((1, 2)), VerticalAlign::Top, h), 0, 4, 1).area_left;
        assert!(near(at(HorizontalAlign::Left), 40.0));
        assert!(near(at(HorizontalAlign::Right), 45.0));
        assert!(near(at(HorizontalAlign::Centre), 42.5));
        // A shrunk fractional line box is still placed by `v` in the block.
        let bottom = frame(
            sizing(
                1,
                1,
                Some((1, 2)),
                VerticalAlign::Bottom,
                HorizontalAlign::Left,
            ),
            0,
            0,
            3,
        );
        assert!(near(bottom.text_top + bottom.line_height, 20.0));
    }

    #[test]
    fn text_that_fits_is_not_shrunk() {
        assert!(near(frame(plain(2), 0, 0, 1).shrink, 1.0));
        let wide = sizing(2, 2, None, VerticalAlign::Top, HorizontalAlign::Left);
        assert!(near(frame(wide, 0, 0, 2).shrink, 1.0));
        assert!(near(frame(wide, 0, 0, 0).shrink, 1.0), "empty text");
    }

    #[test]
    fn the_column_of_a_pen_is_clamped_to_the_block() {
        let f = frame(
            sizing(2, 2, None, VerticalAlign::Top, HorizontalAlign::Left),
            0,
            5,
            2,
        );
        assert_eq!(f.column_at(50.0), 0);
        assert_eq!(f.column_at(75.0), 2);
        assert_eq!(f.column_at(1.0e6), 3, "past the block: its last column");
        assert_eq!(f.column_at(-5.0), 0, "before it: its first");
    }

    fn row(dy_rows: f32) -> RowGlyphParams {
        RowGlyphParams {
            x_scale: 1.0,
            y_scale: 1.0,
            y_origin_shift: 0.0,
            baseline_y: dy_rows.mul_add(20.0, 16.0),
            cell_y_range: [dy_rows * 20.0, dy_rows.mul_add(20.0, 20.0)],
        }
    }

    const UV: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

    fn quad(x: f32, y: f32, width: f32, height: f32) -> Quad {
        Quad {
            x,
            y,
            width,
            height,
            uv: UV,
            is_color: 0.0,
        }
    }

    fn pushed(quad: &Quad, row_index: f32, f: &BlockFrame) -> Vec<f32> {
        let mut out = Vec::new();
        push_clipped(&mut out, quad, &|_| [1.0; 4], f, &row(row_index));
        out
    }

    #[test]
    fn a_slice_is_clipped_to_its_row() {
        // A 40 tall glyph at the block's top, over a two-row block at row 5.
        let f = frame(plain(2), 1, 0, 1);
        let q = quad(0.0, f.text_top, 20.0, 40.0);
        let out = pushed(&q, 6.0, &f);
        // Row 6 spans y 120..140; the block began at 100 (`dy` is 1).
        assert_eq!(out.len(), 13);
        assert!(
            near(out[1], 120.0) && near(out[3], 20.0),
            "y {} h {}",
            out[1],
            out[3]
        );
        assert!(
            near(out[5], 0.5) && near(out[7], 1.0),
            "the lower half of the texture"
        );
    }

    #[test]
    fn the_slices_of_a_block_tile_its_glyph_without_overlap_or_gap() {
        let top = frame(plain(2), 0, 0, 1);
        let lower = frame(plain(2), 1, 0, 1);
        let a = pushed(&quad(0.0, top.text_top, 20.0, 40.0), 0.0, &top);
        let b = pushed(&quad(0.0, lower.text_top, 20.0, 40.0), 1.0, &lower);
        assert!(
            near(a[1] + a[3], b[1]),
            "the first ends where the second begins"
        );
        assert!(near(a[7], b[5]), "and so does the texture");
        assert!(near(a[3] + b[3], 40.0));
    }

    #[test]
    fn nothing_is_drawn_outside_the_block_columns() {
        let f = frame(plain(2), 0, 2, 1);
        // A glyph overhanging both sides of the block (x 20..40).
        let out = pushed(&quad(10.0, 0.0, 40.0, 20.0), 0.0, &f);
        assert!(near(out[0], 20.0) && near(out[2], 20.0));
        assert!(near(out[4], 0.25) && near(out[6], 0.75));
    }

    #[test]
    fn a_quad_wholly_in_another_row_draws_nothing() {
        let f = frame(plain(2), 0, 0, 1);
        assert_eq!(
            pushed(&quad(0.0, 25.0, 10.0, 10.0), 0.0, &f),
            Vec::<f32>::new()
        );
        assert_eq!(
            pushed(&quad(0.0, -15.0, 10.0, 10.0), 0.0, &f),
            Vec::<f32>::new()
        );
    }

    #[test]
    fn a_double_width_row_does_not_double_a_block_past_the_pane() {
        // A one-row block over x 20..40, on a row drawn twice as wide: its
        // extent is 40..80, but the pane ends at 60.
        let mut f = frame(plain(1), 0, 2, 1);
        f.viewport_right = 60.0;
        let mut params = row(0.0);
        params.x_scale = 2.0;
        let mut out = Vec::new();
        push_clipped(
            &mut out,
            &quad(20.0, 0.0, 20.0, 20.0),
            &|_| [1.0; 4],
            &f,
            &params,
        );
        assert_eq!(out.len(), 13);
        assert!(near(out[0], 40.0) && near(out[0] + out[2], 60.0), "{out:?}");
        // The texture is cut where the quad is, not squeezed.
        assert!(near(out[4], 0.0) && near(out[6], 0.5), "{out:?}");

        let beyond = frame_with_viewport(plain(1), 2, 30.0);
        let mut none = Vec::new();
        push_clipped(
            &mut none,
            &quad(20.0, 0.0, 20.0, 20.0),
            &|_| [1.0; 4],
            &beyond,
            &params,
        );
        assert_eq!(none, Vec::<f32>::new(), "wholly past the pane");
    }

    fn frame_with_viewport(sizing: TextSizing, col_start: usize, right: f32) -> BlockFrame {
        let mut f = frame(sizing, 0, col_start, 1);
        f.viewport_right = right;
        f
    }

    #[test]
    fn a_double_height_row_scales_the_slice_as_it_scales_text() {
        let f = frame(plain(1), 0, 0, 1);
        let mut params = row(0.0);
        params.x_scale = 2.0;
        params.y_scale = 2.0;
        let mut out = Vec::new();
        push_clipped(
            &mut out,
            &quad(0.0, 0.0, 10.0, 10.0),
            &|_| [1.0; 4],
            &f,
            &params,
        );
        assert!(near(out[2], 20.0) && near(out[3], 20.0));
    }

    mod drawn {
        use super::super::super::{
            FG_INSTANCE_FLOATS, FgRenderOptions, build_foreground_instances,
        };
        use crate::gui::atlas::GlyphAtlas;
        use crate::gui::font_manager::{FaceId, FontManager};
        use crate::gui::ligature_shaping::LigatureShaping;
        use crate::gui::shaping::{ShapingCache, VisibleContent, VisibleRowKeys};
        use freminal_common::buffer_states::{
            cluster_table::ClusterTableView,
            format_tag::FormatTag,
            multicell_span::MulticellSpan,
            row_number::RowNumber,
            tchar::TChar,
            text_sizing::{ExplicitWidth, TextScale, TextSizing},
        };
        use freminal_common::colors::{ColorPalette, DynamicColorOverrides, ResolvedColors};
        use freminal_common::config::Config;
        use freminal_common::themes;

        /// A two-row block of a double-size `X` between `a` and `b`, at
        /// columns 1 and 2, with the rows' instances split by row.
        struct Scene {
            cell_w: f32,
            cell_h: f32,
            rows: [Vec<[f32; 13]>; 2],
            lines: Vec<std::sync::Arc<crate::gui::shaping::ShapedLine>>,
        }

        fn spans(text: TChar, width: u8) -> [MulticellSpan; 2] {
            let sizing = TextSizing {
                scale: TextScale::clamped(2),
                width: ExplicitWidth::clamped(u32::from(width)),
                ..TextSizing::default()
            };
            [0u8, 1].map(|dy| MulticellSpan {
                row: RowNumber::new(u64::from(dy)),
                col: 1,
                columns: 2 * width,
                dy,
                sizing,
                text,
            })
        }

        fn scene(epochs: [u64; 2], cache: &mut ShapingCache) -> Scene {
            scene_of(TChar::Ascii(b'X'), 1, epochs, cache)
        }

        /// The scene of a double-size block of `text`, `width` cells of text
        /// wide, so `2 * width` columns.
        fn scene_of(text: TChar, width: u8, epochs: [u64; 2], cache: &mut ShapingCache) -> Scene {
            scene_with(text, width, None, epochs, cache)
        }

        /// [`scene_of`], with the block's glyphs drawn from `face` instead of
        /// the face they were shaped from, as monochrome glyphs.
        fn scene_with(
            text: TChar,
            width: u8,
            face: Option<FaceId>,
            epochs: [u64; 2],
            cache: &mut ShapingCache,
        ) -> Scene {
            let columns = 2 * width;
            let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
            let mut atlas = GlyphAtlas::new(512, 1024);
            let chars = vec![
                TChar::Ascii(b'a'),
                text,
                TChar::Ascii(b'b'),
                TChar::NewLine,
                TChar::Ascii(b'a'),
                TChar::Space,
                TChar::Ascii(b'b'),
            ];
            let widths = vec![1, columns, 1, 0, 1, columns, 1];
            let tags = [FormatTag {
                start: 0,
                end: chars.len(),
                ..FormatTag::default()
            }];
            let spans = spans(text, width);
            let cell_w: f32 = f32::from(u16::try_from(fm.cell_width()).unwrap());
            let cell_h: f32 = f32::from(u16::try_from(fm.cell_height()).unwrap());
            let lines = cache.shape_visible(
                &VisibleContent {
                    chars: &chars,
                    widths: &widths,
                    tags: &tags,
                    clusters: &ClusterTableView::default(),
                    term_width: 80,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::new(RowNumber::ZERO, &epochs).with_multicells(&spans),
                },
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
            );
            let lines = match face {
                None => lines,
                Some(face) => lines
                    .iter()
                    .map(|line| {
                        let mut line = (**line).clone();
                        for run in line.runs.iter_mut().filter(|run| run.block.is_some()) {
                            for glyph in &mut run.glyphs {
                                glyph.face_id = face;
                                glyph.is_color = false;
                            }
                        }
                        std::sync::Arc::new(line)
                    })
                    .collect(),
            };
            let colors = ResolvedColors::resolve(
                &themes::CATPPUCCIN_MOCHA,
                &ColorPalette::default(),
                &DynamicColorOverrides::default(),
            );
            let mut out = Vec::new();
            build_foreground_instances(
                &lines,
                &mut atlas,
                &fm,
                fm.cell_height(),
                fm.ascent(),
                &FgRenderOptions::all_visible(None),
                &colors,
                &mut out,
            );
            let mut rows = [Vec::new(), Vec::new()];
            for instance in out.as_chunks::<FG_INSTANCE_FLOATS>().0.iter().copied() {
                // The block's cells are columns 1 and 2; `a` and `b` are outside.
                if instance[0] >= cell_w - 0.5 && instance[0] < f32::from(columns + 1) * cell_w {
                    let row = usize::from(instance[1] >= cell_h);
                    rows[row].push(instance);
                }
            }
            Scene {
                cell_w,
                cell_h,
                rows,
                lines,
            }
        }

        /// The instances of both rows of a scene, top row first.
        fn both(s: &Scene) -> (Vec<[f32; 13]>, Vec<[f32; 13]>) {
            (s.rows[0].clone(), s.rows[1].clone())
        }

        #[test]
        fn a_colour_emoji_is_fitted_to_the_block_never_enlarged_and_clipped_per_row() {
            use crate::gui::atlas::GlyphKey;
            let emoji = TChar::from('\u{1F680}');
            let s = scene_of(emoji, 2, [1, 1], &mut ShapingCache::new());
            let (top, lower) = both(&s);
            assert_eq!((top.len(), lower.len()), (1, 1), "one slice per row");
            let (a, b) = (top[0], lower[0]);
            assert!(
                (a[12] - 1.0).abs() < 1e-6 && (b[12] - 1.0).abs() < 1e-6,
                "colour glyph"
            );

            // The rows' slices end and begin at the row boundary and stay
            // inside the block's four columns.
            assert!((a[1] + a[3] - s.cell_h).abs() < 1e-3 && (b[1] - s.cell_h).abs() < 1e-3);
            let right_edge = 5.0 * s.cell_w;
            for i in [a, b] {
                assert!(i[0] >= s.cell_w - 1e-3 && i[0] + i[2] - 1e-3 <= right_edge);
            }
            assert!((a[7] - b[5]).abs() < 1e-4, "the texture is continuous");

            // The glyph is the block text area's height at most (the block is
            // two cells tall less the margin), and no larger than its bitmap.
            let area = 2.0 * s.cell_h;
            let height = a[3] + b[3];
            let target = area * (1.0 - crate::gui::renderer::vertex::COLOR_GLYPH_CELL_MARGIN);
            assert!(height <= target + 1e-2, "{height}");
            let fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
            let run = s.lines[0].runs.iter().find(|r| r.block.is_some()).unwrap();
            let (glyph, block) = (&run.glyphs[0], run.block.unwrap());
            let mut atlas = GlyphAtlas::new(512, 1024);
            let entry = atlas
                .get_or_insert(
                    GlyphKey {
                        glyph_id: glyph.glyph_id,
                        face_id: glyph.face_id,
                        size_px: block.size_px,
                    },
                    &fm,
                )
                .unwrap()
                .clone();
            assert!(
                height <= f32::from(entry.height) + 1e-2,
                "not enlarged: {height} vs {}",
                entry.height
            );
            assert!(a[2].max(b[2]) <= f32::from(entry.width) + 1e-2);
            // It fills the text area: the one scale that fits the bitmap to the
            // area's height (less the margin) and to its advance of two
            // block cells, never above one.
            let advance = 2.0 * s.cell_w * 2.0;
            let fit = (area * (1.0 - crate::gui::renderer::vertex::COLOR_GLYPH_CELL_MARGIN)
                / f32::from(entry.height))
            .min(advance / f32::from(entry.width))
            .min(1.0);
            let (fit_h, fit_w) = (fit * f32::from(entry.height), fit * f32::from(entry.width));
            assert!((height - fit_h).abs() < 0.5, "{height} vs {fit_h}");
            assert!((a[2].max(b[2]) - fit_w).abs() < 0.5);
        }

        /// The instances of a block of `text`, `scale` high and `width` cells
        /// of text wide, drawn into `atlas`; one list per row of the block.
        fn long_scene(
            text: &str,
            scale: u8,
            width: u8,
            atlas: &mut GlyphAtlas,
        ) -> (Vec<Vec<[f32; 13]>>, f32) {
            block_scene(
                text,
                (scale, width),
                1,
                atlas,
                &FgRenderOptions::all_visible(None),
            )
        }

        /// [`long_scene`] with the block `lead` cells in rather than one, drawn
        /// under `opts`.
        fn block_scene(
            text: &str,
            (scale, width): (u8, u8),
            lead: usize,
            atlas: &mut GlyphAtlas,
            opts: &FgRenderOptions<'_>,
        ) -> (Vec<Vec<[f32; 13]>>, f32) {
            use freminal_common::buffer_states::cluster_table::ClusterTable;
            let columns = scale * width;
            let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
            let mut table = ClusterTable::new();
            let block_text = TChar::from_multicell_text(text, &mut table).unwrap();
            let sizing = TextSizing {
                scale: TextScale::clamped(u32::from(scale)),
                width: ExplicitWidth::clamped(u32::from(width)),
                ..TextSizing::default()
            };
            let rows = usize::from(scale);
            let mut chars = Vec::new();
            let mut widths = Vec::new();
            let mut spans = Vec::new();
            for dy in 0..scale {
                if dy > 0 {
                    chars.push(TChar::NewLine);
                    widths.push(0);
                }
                for _ in 0..lead {
                    chars.push(TChar::Ascii(b'a'));
                    widths.push(1);
                }
                chars.extend([
                    if dy == 0 { block_text } else { TChar::Space },
                    TChar::Ascii(b'b'),
                ]);
                widths.extend([columns, 1]);
                spans.push(MulticellSpan {
                    row: RowNumber::new(u64::from(dy)),
                    col: lead,
                    columns,
                    dy,
                    sizing,
                    text: block_text,
                });
            }
            let epochs = vec![1; rows];
            let tags = [FormatTag {
                start: 0,
                end: chars.len(),
                ..FormatTag::default()
            }];
            let cell_w: f32 = f32::from(u16::try_from(fm.cell_width()).unwrap());
            let view = table.view();
            let lines = ShapingCache::new().shape_visible(
                &VisibleContent {
                    chars: &chars,
                    widths: &widths,
                    tags: &tags,
                    clusters: &view,
                    term_width: 80,
                    line_widths: &[],
                    row_keys: VisibleRowKeys::new(RowNumber::ZERO, &epochs).with_multicells(&spans),
                },
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
            );
            let colors = ResolvedColors::resolve(
                &themes::CATPPUCCIN_MOCHA,
                &ColorPalette::default(),
                &DynamicColorOverrides::default(),
            );
            let mut out = Vec::new();
            build_foreground_instances(
                &lines,
                atlas,
                &fm,
                fm.cell_height(),
                fm.ascent(),
                opts,
                &colors,
                &mut out,
            );
            let cell_h: f32 = f32::from(u16::try_from(fm.cell_height()).unwrap());
            let mut per_row = vec![Vec::new(); rows];
            for instance in out.as_chunks::<FG_INSTANCE_FLOATS>().0.iter().copied() {
                let lead_px = f32::from(u16::try_from(lead).unwrap()) * cell_w;
                let in_block = instance[0] >= lead_px - 0.5
                    && instance[0] < f32::from(columns).mul_add(cell_w, lead_px);
                if in_block {
                    let row = (instance[1] / cell_h).floor().max(0.0);
                    if let Ok(row) = usize::try_from(
                        <u32 as conv2::ApproxFrom<f32, conv2::RoundToZero>>::approx_from(row)
                            .unwrap_or(0),
                    ) && let Some(slot) = per_row.get_mut(row)
                    {
                        slot.push(instance);
                    }
                }
            }
            (per_row, cell_w)
        }

        /// An atlas of `size` pixels (at most that) with `prefill` glyph sizes
        /// of `x` already in it, each in a shelf of its own height.
        fn crowded_atlas(size: u32, prefill: &[u16]) -> GlyphAtlas {
            use crate::gui::atlas::GlyphKey;
            use crate::gui::font_manager::GlyphStyle;
            let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
            let mut atlas = GlyphAtlas::new(size, size);
            let (face_id, glyph_id) = fm.resolve_glyph('x', GlyphStyle::new(false, false));
            for &size_px in prefill {
                let key = GlyphKey {
                    glyph_id,
                    face_id,
                    size_px,
                };
                let _ = atlas.get_or_insert(key, &fm);
            }
            atlas
        }

        /// How many instances sample outside every glyph the atlas holds now.
        fn instances_off_the_atlas(atlas: &GlyphAtlas, rows: &[Vec<[f32; 13]>]) -> usize {
            let held = atlas.entry_uv_rects();
            let inside = |u: [f32; 4], h: [f32; 4]| {
                let e = 1e-4;
                u[0] >= h[0] - e && u[1] >= h[1] - e && u[2] <= h[2] + e && u[3] <= h[3] + e
            };
            rows.iter()
                .flatten()
                .filter(|i| !held.iter().any(|h| inside([i[4], i[5], i[6], i[7]], *h)))
                .count()
        }

        #[test]
        fn an_atlas_reset_in_the_middle_of_a_run_leaves_no_instance_pointing_at_old_glyphs() {
            // The atlas is crowded with shelves shorter than the block's glyphs,
            // so a taller glyph late in the run clears it after the earlier
            // glyphs have been given instances.
            for size in [64, 96] {
                let mut atlas = crowded_atlas(size, &[8, 12, 16, 20, 24]);
                let before = atlas.layout_epoch();
                let (rows, _) = long_scene("aWg", 2, 3, &mut atlas);
                assert!(atlas.layout_epoch() > before, "premise: {size} px resets");
                assert_eq!(rows.iter().map(Vec::len).sum::<usize>(), 6);
                assert_eq!(
                    instances_off_the_atlas(&atlas, &rows),
                    0,
                    "an instance samples a glyph the atlas no longer holds ({size} px)"
                );
            }
        }

        /// The two instances of a double-size `█` at columns 4 and 5 under
        /// `opts`, per row.
        fn solid_block(opts: &FgRenderOptions<'_>) -> Vec<Vec<[f32; 13]>> {
            let mut atlas = GlyphAtlas::new(512, 1024);
            block_scene("\u{2588}", (2, 1), 4, &mut atlas, opts).0
        }

        fn solid_colors() -> ResolvedColors {
            ResolvedColors::resolve(
                &themes::CATPPUCCIN_MOCHA,
                &ColorPalette::default(),
                &DynamicColorOverrides::default(),
            )
        }

        /// That the instances tile the whole of `whole`, a glyph drawn in one
        /// piece, from left to right: edges and texture coordinates meet, and
        /// the two meet at the cell boundary `at`.
        fn assert_tiles(parts: &[[f32; 13]], whole: &[f32; 13], at: f32) {
            use super::near;
            let [left, right] = parts else {
                panic!("expected two parts, got {parts:?}");
            };
            assert!(near(left[0], whole[0]), "starts where the whole does");
            assert!(
                near(left[0] + left[2], at) && near(right[0], at),
                "meet at the boundary"
            );
            assert!(
                near(right[0] + right[2], whole[0] + whole[2]),
                "ends where it does"
            );
            assert!(
                near(left[4], whole[4]) && near(right[6], whole[6]),
                "texture ends"
            );
            assert!(near(left[6], right[4]), "texture meets");
            assert!(
                near(left[5], whole[5]) && near(right[7], whole[7]),
                "rows of texture"
            );
        }

        #[test]
        fn a_selection_over_one_column_of_a_two_column_glyph_recolours_only_that_part() {
            use crate::gui::colors::selection_fg_f;
            use freminal_terminal_emulator::io::SelectionShape;
            let colors = solid_colors();
            let uniform = solid_block(&FgRenderOptions::all_visible(None));
            assert!(
                uniform.iter().all(|row| row.len() == 1),
                "one instance a row when the colour is the same all over"
            );
            let selected = solid_block(&FgRenderOptions {
                selection: Some((5, 0, 5, 1)),
                selection_shape: SelectionShape::Block,
                ..FgRenderOptions::all_visible(None)
            });
            let cell_w = f32::from(
                u16::try_from(
                    FontManager::new_for_tests(&Config::default(), 1.0)
                        .unwrap()
                        .cell_width(),
                )
                .unwrap(),
            );
            for (row, parts) in selected.iter().enumerate() {
                assert_tiles(parts, &uniform[row][0], 5.0 * cell_w);
                assert_eq!(
                    parts[0][8..12],
                    uniform[row][0][8..12],
                    "column 4 as before"
                );
                assert_eq!(
                    parts[1][8..12],
                    selection_fg_f(&colors),
                    "column 5 selected"
                );
            }
        }

        #[test]
        fn a_block_is_not_drawn_past_the_right_edge_of_the_pane() {
            let cell_w = f32::from(
                u16::try_from(
                    FontManager::new_for_tests(&Config::default(), 1.0)
                        .unwrap()
                        .cell_width(),
                )
                .unwrap(),
            );
            let right_edges = |cols| -> Vec<f32> {
                solid_block(&FgRenderOptions {
                    term_width_cols: cols,
                    ..FgRenderOptions::all_visible(None)
                })
                .iter()
                .flatten()
                .map(|i| i[0] + i[2])
                .collect()
            };
            // The block covers columns 4 and 5, so it ends at column 6.
            assert!(
                right_edges(0).iter().all(|e| super::near(*e, 6.0 * cell_w)),
                "an unknown width bounds nothing"
            );
            let cut = right_edges(5);
            assert_eq!(cut.len(), 2, "a slice for each row");
            assert!(cut.iter().all(|e| super::near(*e, 5.0 * cell_w)), "{cut:?}");
            assert_eq!(
                right_edges(4),
                Vec::<f32>::new(),
                "a block wholly past the edge draws nothing"
            );
        }

        #[test]
        fn a_selection_touching_only_the_lower_row_of_a_block_recolours_every_row_of_it() {
            use crate::gui::colors::selection_fg_f;
            use crate::gui::renderer::vertex::SelectedBlockRow;
            let colors = solid_colors();
            let slice = |row| SelectedBlockRow {
                row,
                col_begin: 4,
                col_end: 5,
            };
            // The selection is one cell of row 1; the block covers rows 0 and 1.
            let own_cell_only = solid_block(&FgRenderOptions {
                selection: Some((4, 1, 4, 1)),
                ..FgRenderOptions::all_visible(None)
            });
            assert!(
                own_cell_only[0]
                    .iter()
                    .all(|i| i[8..12] != selection_fg_f(&colors)),
                "premise: row 0 is not selected by the region alone"
            );
            let blocks = [slice(0), slice(1)];
            let whole = solid_block(&FgRenderOptions {
                selection: Some((4, 1, 4, 1)),
                selected_blocks: &blocks,
                ..FgRenderOptions::all_visible(None)
            });
            for (row, parts) in whole.iter().enumerate() {
                assert_eq!(parts.len(), 1, "row {row} is one colour");
                assert_eq!(parts[0][8..12], selection_fg_f(&colors), "row {row}");
            }
        }

        #[test]
        fn an_extra_cursors_text_colour_over_one_column_recolours_only_that_part() {
            use crate::gui::renderer::vertex::{
                ExtraCursorTextColor, ExtraCursorTextOverrides, ExtraCursorTextRun,
            };
            let red = [1.0, 0.0, 0.0, 1.0];
            let uniform = solid_block(&FgRenderOptions::all_visible(None));
            let run = |row| ExtraCursorTextRun {
                row,
                left: 5,
                right: 5,
                color: ExtraCursorTextColor::Color(red),
            };
            let overrides = ExtraCursorTextOverrides::new(vec![run(0), run(1)]);
            let recoloured = solid_block(&FgRenderOptions {
                extra_text: Some(&overrides),
                ..FgRenderOptions::all_visible(None)
            });
            let cell_w = f32::from(
                u16::try_from(
                    FontManager::new_for_tests(&Config::default(), 1.0)
                        .unwrap()
                        .cell_width(),
                )
                .unwrap(),
            );
            for (row, parts) in recoloured.iter().enumerate() {
                assert_tiles(parts, &uniform[row][0], 5.0 * cell_w);
                assert_eq!(parts[0][8..12], uniform[row][0][8..12]);
                assert_eq!(parts[1][8..12], red);
            }
        }

        /// `len` bytes of two-byte Latin letters, 400 distinct ones in turn.
        fn latin_text(len: usize) -> String {
            (0..len / 2)
                .map(|i| char::from_u32(0xC0 + u32::try_from(i % 400).unwrap()).unwrap())
                .collect()
        }

        #[test]
        fn a_long_text_draws_no_more_glyphs_than_the_block_has_pixels_across() {
            // A 4096-byte text in a block one cell wide at `s = 2`: each glyph
            // would be a few thousandths of a cell wide.
            let text = latin_text(4096);
            assert_eq!(text.len(), 4096);
            let mut atlas = GlyphAtlas::new(1024, 1024);
            let _ = atlas.needs_full_reupload();
            let (rows, cell_w) = long_scene(&text, 2, 1, &mut atlas);
            let bound = 2.0 * cell_w;
            for (row, instances) in rows.iter().enumerate() {
                assert!(
                    f32::from(u16::try_from(instances.len()).unwrap()) <= bound,
                    "row {row}: {} instances in a block {bound} px wide",
                    instances.len()
                );
            }
            assert!(
                !atlas.needs_full_reupload() && atlas.entry_count() <= 4,
                "the glyphs of a shrunk text are not rasterised: {} entries",
                atlas.entry_count()
            );
        }

        #[test]
        fn a_shrunk_text_of_pixel_wide_glyphs_draws_them_all_and_one_narrower_draws_none() {
            let mut atlas = GlyphAtlas::new(1024, 1024);
            // 12 letters in four cells at `s = 2`: a block of 8 columns, each
            // letter shrunk to a third of a double cell.
            let (rows, cell_w) = long_scene("abcdefghijkl", 2, 4, &mut atlas);
            assert!(cell_w >= 6.0, "premise: the cell is wide enough");
            // The text is a third of a double cell tall and centred in the
            // block, across the boundary between its two rows: every letter
            // is drawn, cut in two there.
            assert_eq!(rows.iter().map(Vec::len).sum::<usize>(), 24);
            // The same count of letters in a block a twentieth as wide draws
            // glyphs under a pixel across: none.
            let narrow = latin_text(2 * 400);
            let (rows, _) = long_scene(&narrow, 2, 1, &mut atlas);
            assert!(rows.iter().all(Vec::is_empty), "{rows:?}");
        }

        #[test]
        fn each_character_of_a_mixed_block_is_drawn_from_a_face_that_has_it() {
            // `Hi ` then an emoji, in one block four cells wide at `s = 2`: the
            // text is five cells, shrunk to four fifths. The emoji must be the
            // colour glyph of the emoji face, in the cells the text gave it.
            let (rows, cell_w) = long_scene("Hi \u{1F600}", 2, 4, &mut GlyphAtlas::new(512, 1024));
            let drawn: Vec<[f32; 13]> = rows.into_iter().flatten().collect();
            // The emoji is one glyph cut into a slice per row.
            let colour: Vec<&[f32; 13]> = drawn.iter().filter(|i| i[12] > 0.5).collect();
            assert!(!colour.is_empty(), "the emoji is drawn: {drawn:?}");
            let (left, shrink) = (cell_w, 0.8_f32);
            // Text columns 3 to 5, two block cells each, at the shrink.
            let (from, to) = (
                (3.0 * 2.0 * shrink).mul_add(cell_w, left),
                (5.0 * 2.0 * shrink).mul_add(cell_w, left),
            );
            for slice in &colour {
                let centre = slice[0] + slice[2] / 2.0;
                assert!(
                    centre > from && centre < to,
                    "emoji centre {centre} not in {from}..{to}"
                );
            }
            // `H` and `i` are drawn from the primary face, and the space is not.
            let mut letters: Vec<i32> = drawn
                .iter()
                .filter(|i| i[12] < 0.5)
                .map(|i| {
                    <i32 as conv2::ApproxFrom<f32, conv2::RoundToNearest>>::approx_from(i[0])
                        .unwrap()
                })
                .collect();
            letters.sort_unstable();
            letters.dedup();
            assert_eq!(letters.len(), 2, "{letters:?}");
        }

        #[test]
        fn a_shrunk_glyph_is_drawn_at_the_size_it_would_have_been_scaled_to() {
            // `H` alone fills its cell at `s = 2`; two of them in the same
            // block are shrunk to half. The first is half as tall, sits on
            // the scaled baseline, and its bitmap was rasterised at the half
            // size too (the atlas holds the size it is drawn at).
            let measure = |text: &str| {
                let mut atlas = GlyphAtlas::new(512, 1024);
                let (rows, _) = long_scene(text, 2, 1, &mut atlas);
                let first =
                    |row: &Vec<[f32; 13]>| row.iter().copied().min_by(|a, b| a[0].total_cmp(&b[0]));
                let slices: Vec<[f32; 13]> = rows.iter().filter_map(first).collect();
                let top = slices.iter().map(|s| s[1]).fold(f32::MAX, f32::min);
                let bottom = slices.iter().map(|s| s[1] + s[3]).fold(0.0, f32::max);
                let bitmap_rows: f32 = slices.iter().map(|s| (s[7] - s[5]).abs()).sum();
                (
                    bottom - top,
                    (top, bottom),
                    bitmap_rows * f32::from(u16::try_from(atlas.size()).unwrap()),
                )
            };
            let (full_h, (full_top, full_bottom), full_bitmap) = measure("H");
            let (half_h, (half_top, half_bottom), half_bitmap) = measure("HH");
            // The shrunk line is centred in the block: a quarter of the
            // block's two cell heights lies above it.
            let cell_h = f32::from(
                u16::try_from(
                    FontManager::new_for_tests(&Config::default(), 1.0)
                        .unwrap()
                        .cell_height(),
                )
                .unwrap(),
            );
            let centring = cell_h / 2.0;
            assert!(
                (half_top - (full_top / 2.0 + centring)).abs() <= 1.5,
                "top {half_top} against {full_top}"
            );
            assert!(
                (half_h - full_h / 2.0).abs() <= 1.5,
                "height {half_h} against {full_h}"
            );
            assert!(
                (half_bottom - (full_bottom / 2.0 + centring)).abs() <= 1.5,
                "bottom {half_bottom} against {full_bottom}"
            );
            assert!(
                (half_bitmap - full_bitmap / 2.0).abs() <= 1.5,
                "bitmap {half_bitmap} px against {full_bitmap} px"
            );
        }

        #[test]
        fn an_emoji_sequence_is_centred_in_its_own_cells_like_a_single_emoji() {
            // (text, the columns the text is `s = 2` blocks of, wide)
            let texts: [(&str, usize); 5] = [
                ("\u{1F680}", 2),
                ("\u{1F1FA}\u{1F1F8}", 2),
                ("\u{1F469}\u{200D}\u{1F4BB}", 2),
                ("\u{1F600}\u{FE0E}", 1),
                ("\u{2764}\u{FE0F}", 1),
            ];
            for (text, cells) in texts {
                let tchar = TChar::Utf8(
                    {
                        let mut buf = [0u8; 14];
                        buf[..text.len()].copy_from_slice(text.as_bytes());
                        buf
                    },
                    u8::try_from(text.len()).unwrap(),
                );
                for width in [1u8, 2] {
                    let s = scene_of(tchar, width, [1, 1], &mut ShapingCache::new());
                    let (top, lower) = both(&s);
                    let rects: Vec<_> = top.iter().chain(&lower).collect();
                    assert!(!rects.is_empty(), "{text:?} w={width}: nothing drawn");
                    let x0 = rects.iter().map(|i| i[0]).fold(f32::MAX, f32::min);
                    let x1 = rects.iter().map(|i| i[0] + i[2]).fold(0.0, f32::max);
                    // The block starts at column 1. Its text is `cells` cells at
                    // scale 2, shrunk to the block's width when wider.
                    let block_columns = f32::from(2 * width);
                    let text_columns =
                        (2.0 * f32::from(u8::try_from(cells).unwrap())).min(block_columns);
                    let expected = s.cell_w.mul_add(text_columns / 2.0, s.cell_w);
                    let drawn = f32::midpoint(x0, x1);
                    assert!(
                        (drawn - expected).abs() < 0.75,
                        "{text:?} w={width}: centre {drawn}, expected {expected}"
                    );
                    assert!(
                        x0 >= s.cell_w - 1e-3 && x1 <= s.cell_w.mul_add(1.0 + block_columns, 1e-3),
                        "{text:?} w={width}: inside the block"
                    );
                }
            }
        }

        #[test]
        fn a_box_drawing_glyph_is_stretched_over_the_block_and_its_slices_tile() {
            for ch in ['\u{2588}', '\u{2500}'] {
                let s = scene_of(TChar::from(ch), 1, [1, 1], &mut ShapingCache::new());
                let (top, lower) = both(&s);
                assert_eq!((top.len(), lower.len()), (1, 1), "{ch:?}");
                let (a, b) = (top[0], lower[0]);
                // The block is two columns by two rows from column 1.
                let two_cells = 2.0 * s.cell_w;
                for i in [a, b] {
                    assert!((i[0] - s.cell_w).abs() < 1e-3, "{ch:?} starts at the block");
                    assert!(
                        (i[2] - two_cells).abs() < 1e-3,
                        "{ch:?} spans its two columns"
                    );
                    assert!((i[3] - s.cell_h).abs() < 1e-3, "{ch:?} fills its row");
                }
                assert!(a[1].abs() < 1e-3 && (b[1] - s.cell_h).abs() < 1e-3);
                assert!(
                    (a[7] - b[5]).abs() < 1e-4,
                    "{ch:?}: the halves meet in the texture"
                );
                assert!(a[12].abs() < 1e-6, "an alpha mask");
            }
        }

        #[test]
        fn a_fallback_face_glyph_is_mapped_to_the_areas_line_box() {
            use crate::gui::atlas::GlyphKey;
            // The emoji face is the one fallback face every machine has; a
            // glyph id from the primary face, drawn from it as a monochrome
            // glyph, takes the fallback path with that face's own cell.
            let fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
            let (fb_h, _, fb_w) = fm
                .fallback_cell_metrics(FaceId::Emoji)
                .expect("premise: the emoji face is mapped as a fallback");
            // A two-cell glyph fits a block two cells wide, and is shrunk to
            // half to fit one cell wide.
            for (shrink, width) in [(1.0_f32, 2u8), (0.5, 1)] {
                let text = TChar::from('\u{1F680}');
                let s = scene_with(
                    text,
                    width,
                    Some(FaceId::Emoji),
                    [1, 1],
                    &mut ShapingCache::new(),
                );
                let run = s.lines[0].runs.iter().find(|r| r.block.is_some()).unwrap();
                let (glyph, block) = (&run.glyphs[0], run.block.unwrap());
                let mut atlas = GlyphAtlas::new(512, 1024);
                // Glyphs are rasterised at the size they are drawn at.
                let draw_px = <u16 as conv2::ApproxFrom<f32, conv2::RoundToNearest>>::approx_from(
                    f32::from(block.size_px) * shrink,
                )
                .unwrap();
                let size = f32::from(draw_px);
                let entry = atlas
                    .get_or_insert(
                        GlyphKey {
                            glyph_id: glyph.glyph_id,
                            face_id: FaceId::Emoji,
                            size_px: draw_px,
                        },
                        &fm,
                    )
                    .expect("the glyph rasterises")
                    .clone();
                let bitmap_shrink = shrink * f32::from(block.size_px) / size;
                let expect_w = f32::from(entry.width) * s.cell_w / fb_w * bitmap_shrink;
                let expect_h = f32::from(entry.height) * s.cell_h / fb_h * bitmap_shrink;
                let (a, b) = (&s.rows[0], &s.rows[1]);
                let drawn_h: f32 = a.iter().chain(b).map(|i| i[3]).sum();
                let drawn_w = a.iter().chain(b).map(|i| i[2]).fold(0.0, f32::max);
                assert!(
                    (drawn_h - expect_h).abs() < 0.5 && (drawn_w - expect_w).abs() < 0.5,
                    "{text:?}: drew {drawn_w}x{drawn_h}, expected {expect_w}x{expect_h}"
                );
                for i in a.iter().chain(b) {
                    assert!(i[12].abs() < 1e-6, "a monochrome glyph");
                }
            }
        }

        #[test]
        fn each_row_draws_its_own_slice_inside_its_cells() {
            let s = scene([1, 1], &mut ShapingCache::new());
            assert!(
                !s.rows[0].is_empty() && !s.rows[1].is_empty(),
                "both rows draw"
            );
            for (row, instances) in s.rows.iter().enumerate() {
                let top = f32::from(u16::try_from(row).unwrap()) * s.cell_h;
                for i in instances {
                    assert!(
                        i[1] >= top - 1e-3 && i[1] + i[3] <= top + s.cell_h + 1e-3,
                        "{i:?}"
                    );
                    assert!(i[0] >= s.cell_w - 1e-3 && i[0] + i[2] - 1e-3 <= 3.0 * s.cell_w);
                }
            }
        }

        #[test]
        fn the_slices_meet_at_the_row_boundary() {
            let s = scene([1, 1], &mut ShapingCache::new());
            let (a, b) = (s.rows[0][0], s.rows[1][0]);
            assert!(
                (a[1] + a[3] - s.cell_h).abs() < 1e-3,
                "the top slice ends at the row's bottom: {a:?}"
            );
            assert!(
                (b[1] - s.cell_h).abs() < 1e-3,
                "the lower slice starts at its row's top: {b:?}"
            );
            assert!((a[7] - b[5]).abs() < 1e-4, "and the texture continues");
        }

        #[test]
        fn backgrounds_and_decorations_see_the_blocks_columns_on_every_row() {
            let s = scene([1, 1], &mut ShapingCache::new());
            for line in &s.lines {
                let block = line.runs.iter().find(|r| r.block.is_some()).unwrap();
                assert_eq!(crate::gui::renderer::vertex::run_col_count(block), 2);
            }
        }

        #[test]
        fn a_bounded_rebuild_of_the_lower_row_redraws_its_slice() {
            let mut cache = ShapingCache::new();
            let before = scene([1, 1], &mut cache);
            // Only the lower row's epoch moved: its line is shaped again; the
            // rest of the window is served from the cache.
            let after = scene([1, 2], &mut cache);
            assert_eq!(before.rows[1], after.rows[1], "the same slice is drawn");
            assert_eq!(before.rows[0], after.rows[0]);
            assert_ne!(after.rows[1], Vec::<[f32; 13]>::new());
        }
    }
    /// Superscript and subscript: half-size glyphs in a half box of their cell.
    mod scripts {
        use super::super::super::{
            FG_INSTANCE_FLOATS, FgRenderOptions, build_foreground_instances,
        };
        use crate::gui::atlas::GlyphAtlas;
        use crate::gui::font_manager::{FaceId, FontManager, GlyphStyle};
        use crate::gui::ligature_shaping::LigatureShaping;
        use crate::gui::shaping::{ShapingCache, VisibleContent, VisibleRowKeys};
        use freminal_common::buffer_states::{
            cluster_table::ClusterTableView,
            fonts::{BlinkState, FontDecorationFlags, FontWeight, Subscript, Superscript},
            format_tag::FormatTag,
            multicell_span::MulticellSpan,
            row_number::RowNumber,
            tchar::TChar,
            text_attributes::TextAttributes,
            text_sizing::{ExplicitWidth, TextScale, TextSizing},
        };
        use freminal_common::colors::{ColorPalette, DynamicColorOverrides, ResolvedColors};
        use freminal_common::config::Config;
        use freminal_common::themes;
        use freminal_terminal_emulator::LineWidth;

        /// One cell of input: its character, columns and decorations.
        type Cell = (TChar, u8, FontDecorationFlags);

        /// The instances of a drawn line, and the metrics they were drawn with.
        struct Drawn {
            cell_w: f32,
            cell_h: f32,
            atlas_size: f32,
            instances: Vec<[f32; 13]>,
        }

        fn flags(sup: Superscript, sub: Subscript) -> FontDecorationFlags {
            let mut f = FontDecorationFlags::empty();
            f.set_superscript(sup);
            f.set_subscript(sub);
            f
        }

        fn sup() -> FontDecorationFlags {
            flags(Superscript::On, Subscript::Off)
        }

        fn sub() -> FontDecorationFlags {
            flags(Superscript::Off, Subscript::On)
        }

        fn both() -> FontDecorationFlags {
            flags(Superscript::On, Subscript::On)
        }

        fn plain() -> FontDecorationFlags {
            FontDecorationFlags::empty()
        }

        fn ch(c: char, width: u8, f: FontDecorationFlags) -> Cell {
            (TChar::from(c), width, f)
        }

        fn draw(cells: &[Cell], line: LineWidth, face: Option<FaceId>) -> Drawn {
            draw_with(cells, line, face, &[])
        }

        fn draw_with(
            cells: &[Cell],
            line: LineWidth,
            face: Option<FaceId>,
            spans: &[MulticellSpan],
        ) -> Drawn {
            draw_edited(
                cells,
                line,
                (face, spans),
                &ClusterTableView::default(),
                (&|_| (), &FgRenderOptions::all_visible(None)),
            )
        }

        /// As [`draw_with`], with the cells' clusters and a change to make to
        /// each shaped line before it is drawn.
        fn draw_edited(
            cells: &[Cell],
            line: LineWidth,
            (face, spans): (Option<FaceId>, &[MulticellSpan]),
            clusters: &ClusterTableView,
            (edit, opts): (
                &dyn Fn(&mut crate::gui::shaping::ShapedLine),
                &FgRenderOptions<'_>,
            ),
        ) -> Drawn {
            let mut fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
            // The Hebrew test face, for the right-to-left runs.
            fm.register_test_face(
                include_bytes!(
                    "../../../../tests/data/fonts/NotoSansHebrew/NotoSansHebrew-Subset.ttf"
                ),
                &['\u{05E9}', '\u{05BC}'],
                GlyphStyle::new(false, false),
            )
            .expect("the fixture font parses");
            let mut atlas = GlyphAtlas::new(512, 1024);
            let chars: Vec<TChar> = cells.iter().map(|c| c.0).collect();
            let widths: Vec<u8> = cells.iter().map(|c| c.1).collect();
            let tags: Vec<FormatTag> = cells
                .iter()
                .enumerate()
                .map(|(i, c)| FormatTag {
                    start: i,
                    end: i + 1,
                    attributes: TextAttributes::new(FontWeight::Normal, c.2, BlinkState::None),
                    ..FormatTag::default()
                })
                .collect();
            let rows = chars.iter().filter(|c| **c == TChar::NewLine).count() + 1;
            let epochs = vec![1; rows];
            let line_widths = vec![line; rows];
            let cell_w: f32 = f32::from(u16::try_from(fm.cell_width()).unwrap());
            let cell_h: f32 = f32::from(u16::try_from(fm.cell_height()).unwrap());
            let lines = ShapingCache::new().shape_visible(
                &VisibleContent {
                    chars: &chars,
                    widths: &widths,
                    tags: &tags,
                    clusters,
                    term_width: 80,
                    line_widths: &line_widths,
                    row_keys: VisibleRowKeys::new(RowNumber::ZERO, &epochs).with_multicells(spans),
                },
                &mut fm,
                cell_w,
                LigatureShaping::Disabled,
            );
            let lines: Vec<_> = lines
                .iter()
                .map(|line| {
                    let mut line = (**line).clone();
                    if let Some(face) = face {
                        for run in &mut line.runs {
                            for glyph in &mut run.glyphs {
                                glyph.face_id = face;
                                glyph.is_color = false;
                            }
                        }
                    }
                    edit(&mut line);
                    std::sync::Arc::new(line)
                })
                .collect();
            let colors = ResolvedColors::resolve(
                &themes::CATPPUCCIN_MOCHA,
                &ColorPalette::default(),
                &DynamicColorOverrides::default(),
            );
            let mut out = Vec::new();
            build_foreground_instances(
                &lines,
                &mut atlas,
                &fm,
                fm.cell_height(),
                fm.ascent(),
                opts,
                &colors,
                &mut out,
            );
            Drawn {
                cell_w,
                cell_h,
                atlas_size: f32::from(u16::try_from(atlas.size()).unwrap()),
                instances: out.as_chunks::<FG_INSTANCE_FLOATS>().0.to_vec(),
            }
        }

        fn one(c: char, f: FontDecorationFlags) -> Drawn {
            draw(&[ch(c, 1, f)], LineWidth::Normal, None)
        }

        fn bottom(i: &[f32; 13]) -> f32 {
            i[1] + i[3]
        }

        fn right(i: &[f32; 13]) -> f32 {
            i[0] + i[2]
        }

        #[test]
        fn a_superscript_glyph_is_in_the_top_half_of_its_cell() {
            let d = draw(
                &[ch('H', 1, sup()), ch('H', 1, sup())],
                LineWidth::Normal,
                None,
            );
            assert_eq!(d.instances.len(), 2);
            for (col, i) in d.instances.iter().enumerate() {
                let left = f32::from(u8::try_from(col).unwrap()) * d.cell_w;
                assert!(i[1] >= -1e-3 && bottom(i) <= d.cell_h / 2.0 + 1.0, "{i:?}");
                assert!(
                    i[0] >= left - 1e-3 && right(i) <= left + d.cell_w / 2.0 + 1.0,
                    "{i:?}"
                );
            }
        }

        #[test]
        fn a_subscript_glyph_is_in_the_bottom_half_of_its_cell() {
            let d = one('H', sub());
            let i = d.instances[0];
            assert!(i[1] >= d.cell_h / 2.0 - 1.0 && bottom(&i) <= d.cell_h + 1e-3);
            assert!(right(&i) <= d.cell_w / 2.0 + 1.0);
        }

        /// Concealed text draws no glyph, on the ordinary path and on the
        /// superscript and subscript path, and the glyph of an unconcealed
        /// neighbour is kept.
        mod concealment {
            use super::*;
            use freminal_common::buffer_states::fonts::{Concealment, FontDecorations};

            fn conceal_runs_starting_at(
                col: usize,
            ) -> impl Fn(&mut crate::gui::shaping::ShapedLine) {
                move |line| {
                    for run in &mut line.runs {
                        if run.col_start == col {
                            run.concealment = Concealment::Concealed;
                        }
                    }
                }
            }

            fn drawn(cells: &[Cell], edit: &dyn Fn(&mut crate::gui::shaping::ShapedLine)) -> Drawn {
                draw_edited(
                    cells,
                    LineWidth::Normal,
                    (None, &[]),
                    &ClusterTableView::default(),
                    (edit, &FgRenderOptions::all_visible(None)),
                )
            }

            fn italic() -> FontDecorationFlags {
                let mut flags = FontDecorationFlags::empty();
                flags.insert(FontDecorations::Italic);
                flags
            }

            #[test]
            fn a_concealed_ordinary_glyph_is_not_drawn() {
                let cells = [ch('H', 1, plain())];
                assert_eq!(drawn(&cells, &|_| ()).instances.len(), 1);
                assert_eq!(
                    drawn(&cells, &conceal_runs_starting_at(0)).instances.len(),
                    0
                );
            }

            #[test]
            fn a_concealed_superscript_glyph_is_not_drawn() {
                let cells = [ch('H', 1, sup())];
                assert_eq!(drawn(&cells, &|_| ()).instances.len(), 1);
                assert_eq!(
                    drawn(&cells, &conceal_runs_starting_at(0)).instances.len(),
                    0
                );
            }

            #[test]
            fn an_unconcealed_neighbour_keeps_its_glyph() {
                // Two runs (the italic flag differs), the first concealed.
                let cells = [ch('H', 1, italic()), ch('i', 1, plain())];
                let both = drawn(&cells, &|_| ());
                assert_eq!(both.instances.len(), 2);
                let one = drawn(&cells, &conceal_runs_starting_at(0));
                assert_eq!(one.instances.len(), 1);
                assert!(
                    one.instances[0][0] >= one.cell_w - 1e-3,
                    "the glyph left is the one in the second cell: {:?}",
                    one.instances[0]
                );
            }
        }

        /// The cell-0 instances: those starting left of the second cell.
        fn first_cell(d: &Drawn) -> Vec<[f32; 13]> {
            d.instances
                .iter()
                .copied()
                .filter(|i| i[0] < d.cell_w)
                .collect()
        }

        #[test]
        fn a_mark_that_advances_nothing_stays_in_its_base_glyphs_half_box() {
            // A zero-advance glyph at the base's own x, then the next character.
            let add_mark = |line: &mut crate::gui::shaping::ShapedLine| {
                for run in &mut line.runs {
                    if let Some(base) = run.glyphs.first().cloned() {
                        let mut mark = base;
                        mark.cell_width = 0;
                        run.glyphs.insert(1, mark);
                    }
                }
            };
            for (name, f) in [("73", sup()), ("74", sub()), ("both", both())] {
                let cells = [ch('H', 1, f), ch('H', 1, f)];
                let marked = draw_edited(
                    &cells,
                    LineWidth::Normal,
                    (None, &[]),
                    &ClusterTableView::default(),
                    (&add_mark, &FgRenderOptions::all_visible(None)),
                );
                let plain_marks = draw(&cells, LineWidth::Normal, None);
                assert_eq!(
                    marked.instances.len(),
                    plain_marks.instances.len() + 1,
                    "{name}: the mark is drawn"
                );
                let first = first_cell(&marked);
                assert_eq!(first.len(), 2, "{name}: base and mark in cell 0");
                for i in &first {
                    assert!(right(i) <= marked.cell_w / 2.0 + 1.0, "{name}: {i:?}");
                    assert!(bottom(i) <= marked.cell_h + 1e-3, "{name}: {i:?}");
                }
                // The mark is drawn where its base is.
                assert_eq!(first[0], first[1], "{name}");
            }
        }

        #[test]
        fn a_combining_sequence_keeps_its_mark_in_the_half_box_under_scripts() {
            let mut table = freminal_common::buffer_states::cluster_table::ClusterTable::new();
            let marked = TChar::from_cluster("x\u{301}", &mut table);
            let view = table.view();
            let cells = |f| [(marked, 1, f), ch('y', 1, f)];
            let draw_cells = |f| {
                draw_edited(
                    &cells(f),
                    LineWidth::Normal,
                    (None, &[]),
                    &view,
                    (&|_| (), &FgRenderOptions::all_visible(None)),
                )
            };
            let plain_count = draw_cells(plain()).instances.len();
            for (name, f) in [("73", sup()), ("74", sub()), ("both", both())] {
                let d = draw_cells(f);
                assert_eq!(d.instances.len(), plain_count, "{name}: nothing dropped");
                let first = first_cell(&d);
                assert_eq!(
                    first.len(),
                    plain_count - 1,
                    "{name}: the base and its mark are in cell 0"
                );
                for i in &first {
                    assert!(right(i) <= d.cell_w / 2.0 + 1.0, "{name}: {i:?}");
                }
            }
        }

        /// The colour of an instance.
        fn colour(i: &[f32; 13]) -> [f32; 4] {
            [i[8], i[9], i[10], i[11]]
        }

        /// Two cells of `f`, drawn with `opts`: the colours of their instances.
        fn colours_with(f: FontDecorationFlags, opts: &FgRenderOptions<'_>) -> Vec<[f32; 4]> {
            draw_edited(
                &[ch('H', 1, f), ch('H', 1, f)],
                LineWidth::Normal,
                (None, &[]),
                &ClusterTableView::default(),
                (&|_| (), opts),
            )
            .instances
            .iter()
            .map(colour)
            .collect()
        }

        #[test]
        fn a_selected_script_cell_takes_the_selection_text_colour() {
            for (name, f) in [("73", sup()), ("74", sub()), ("both", both())] {
                // Column 0 of row 0 is selected.
                let selected = FgRenderOptions::all_visible(Some((0, 0, 0, 0)));
                let unselected = FgRenderOptions::all_visible(None);
                let got = colours_with(f, &selected);
                let normal = colours_with(f, &unselected);
                assert_eq!(got.len(), 2, "{name}");
                assert_ne!(got[0], normal[0], "{name}: the selected cell is recoloured");
                assert_eq!(got[1], normal[1], "{name}: its neighbour is not");
                // As a selected cell of ordinary text is.
                let ordinary = colours_with(plain(), &selected);
                assert_eq!(got[0], ordinary[0], "{name}: the ordinary selection colour");
            }
        }

        #[test]
        fn an_extra_cursor_recolours_the_text_of_a_script_cell() {
            use super::super::super::{
                ExtraCursorTextColor, ExtraCursorTextOverrides, ExtraCursorTextRun,
            };
            let red = [1.0, 0.0, 0.0, 1.0];
            let overrides = ExtraCursorTextOverrides::new(vec![ExtraCursorTextRun {
                row: 0,
                left: 0,
                right: 0,
                color: ExtraCursorTextColor::Color(red),
            }]);
            let mut opts = FgRenderOptions::all_visible(None);
            opts.extra_text = Some(&overrides);
            for (name, f) in [("73", sup()), ("74", sub()), ("both", both())] {
                let got = colours_with(f, &opts);
                let normal = colours_with(f, &FgRenderOptions::all_visible(None));
                assert_eq!(got.len(), 2, "{name}");
                assert_eq!(got[0], red, "{name}");
                assert_eq!(got[1], normal[1], "{name}: the next cell is not recoloured");
            }
        }

        const HEBREW: [char; 4] = ['\u{05E9}'; 4];

        /// Reverse the glyphs of every run: the visual order of a run shaped
        /// right to left, each glyph still at the `x_px` of its source cell.
        fn reverse_glyphs(line: &mut crate::gui::shaping::ShapedLine) {
            for run in &mut line.runs {
                run.glyphs.reverse();
            }
        }

        /// The cell (by left edge) a drawn instance starts in.
        fn cell_of(d: &Drawn, i: &[f32; 13]) -> usize {
            (0..16_u8)
                .rev()
                .find(|&c| i[0] + 1e-3 >= f32::from(c) * d.cell_w)
                .map_or(0, usize::from)
        }

        fn draw_with_opts(
            cells: &[Cell],
            edit: &dyn Fn(&mut crate::gui::shaping::ShapedLine),
            opts: &FgRenderOptions<'_>,
        ) -> Drawn {
            draw_edited(
                cells,
                LineWidth::Normal,
                (None, &[]),
                &ClusterTableView::default(),
                (edit, opts),
            )
        }

        #[test]
        fn a_right_to_left_run_puts_each_half_glyph_in_its_own_cell() {
            for (name, f) in [("73", sup()), ("74", sub()), ("both", both())] {
                let cells = [ch('H', 1, f), ch('I', 1, f), ch('J', 1, f)];
                let ltr = draw_with_opts(&cells, &|_| (), &FgRenderOptions::all_visible(None));
                let rtl =
                    draw_with_opts(&cells, &reverse_glyphs, &FgRenderOptions::all_visible(None));
                assert_eq!(rtl.instances.len(), 3, "{name}");
                // The glyph shaped from cell 2 comes first, and is drawn exactly
                // where the same glyph is in the left-to-right run.
                for (k, i) in rtl.instances.iter().enumerate() {
                    let want = &ltr.instances[2 - k];
                    assert_eq!(
                        (&i[..4], &i[8..]),
                        (&want[..4], &want[8..]),
                        "{name}: glyph {k} in its own cell"
                    );
                    let left = f32::from(u8::try_from(2 - k).unwrap()) * rtl.cell_w;
                    assert!(
                        i[0] >= left - 1e-3 && right(i) <= left + rtl.cell_w / 2.0 + 1.0,
                        "{name}: {i:?} is in the half box of cell {}",
                        2 - k
                    );
                }
            }
        }

        #[test]
        fn a_selected_cell_recolours_exactly_its_glyph_in_a_right_to_left_run() {
            let f = sup();
            let cells = [ch('H', 1, f), ch('I', 1, f), ch('J', 1, f)];
            let plain_opts = FgRenderOptions::all_visible(None);
            // Cell 1 only.
            let selected = FgRenderOptions::all_visible(Some((1, 0, 1, 0)));
            let normal = draw_with_opts(&cells, &reverse_glyphs, &plain_opts);
            let got = draw_with_opts(&cells, &reverse_glyphs, &selected);
            for (k, (g, n)) in got.instances.iter().zip(&normal.instances).enumerate() {
                let cell = 2 - k;
                if cell == 1 {
                    assert_ne!(colour(g), colour(n), "cell 1 is recoloured");
                } else {
                    assert_eq!(colour(g), colour(n), "cell {cell} is not");
                }
            }
        }

        #[test]
        fn a_mark_in_a_right_to_left_run_takes_the_cell_of_its_base() {
            // Visual order: the second cell's glyph, then the first's and a
            // mark that advances nothing after it.
            let add_mark = |line: &mut crate::gui::shaping::ShapedLine| {
                for run in &mut line.runs {
                    run.glyphs.reverse();
                    let mut mark = run.glyphs[1].clone();
                    mark.cell_width = 0;
                    run.glyphs.push(mark);
                }
            };
            for (name, f) in [("73", sup()), ("74", sub()), ("both", both())] {
                let cells = [ch('H', 1, f), ch('I', 1, f)];
                let d = draw_with_opts(&cells, &add_mark, &FgRenderOptions::all_visible(None));
                assert_eq!(d.instances.len(), 3, "{name}");
                assert_eq!(cell_of(&d, &d.instances[0]), 1, "{name}");
                for i in &d.instances[1..] {
                    assert!(right(i) <= d.cell_w / 2.0 + 1.0, "{name}: {i:?} in cell 0");
                }
                assert_eq!(d.instances[1], d.instances[2], "{name}: mark over its base");
            }
        }

        #[test]
        fn shaped_hebrew_gets_one_half_glyph_per_cell_and_its_own_colour() {
            let f = sup();
            let cells: Vec<Cell> = HEBREW.iter().map(|&c| ch(c, 1, f)).collect();
            let plain_opts = FgRenderOptions::all_visible(None);
            let d = draw_with_opts(&cells, &|_| (), &plain_opts);
            assert_eq!(d.instances.len(), 4);
            let mut seen: Vec<usize> = d.instances.iter().map(|i| cell_of(&d, i)).collect();
            // Right to left: the first glyph is over the last cell.
            assert_eq!(seen, [3, 2, 1, 0]);
            seen.sort_unstable();
            for i in &d.instances {
                let left = f32::from(u16::try_from(cell_of(&d, i)).unwrap()) * d.cell_w;
                // Starts in its own cell (the glyph is wider than the half box).
                assert!(i[0] >= left - 1e-3 && i[0] < left + d.cell_w, "{i:?}");
                assert!(bottom(i) <= d.cell_h / 2.0 + 1.0, "{i:?}");
            }
            // Select cell 1: the glyph shaped from it, and only that one.
            let selected = FgRenderOptions::all_visible(Some((1, 0, 1, 0)));
            let got = draw_with_opts(&cells, &|_| (), &selected);
            for (g, n) in got.instances.iter().zip(&d.instances) {
                if cell_of(&d, n) == 1 {
                    assert_ne!(colour(g), colour(n));
                } else {
                    assert_eq!(colour(g), colour(n));
                }
            }
        }

        #[test]
        fn both_flags_centre_the_glyph_in_the_cell() {
            let d = one('H', both());
            let i = d.instances[0];
            assert!(
                i[1] >= d.cell_h / 4.0 - 1.0 && bottom(&i) <= 3.0 * d.cell_h / 4.0 + 1.0,
                "{i:?}"
            );
            let top = one('H', sup()).instances[0];
            let low = one('H', sub()).instances[0];
            assert!(
                (i[1] - top[1] - (low[1] - i[1])).abs() < 1.0,
                "midway between the other two"
            );
        }

        #[test]
        fn the_glyph_is_half_size_and_rasterised_at_half_size() {
            let full = one('H', plain());
            let half = one('H', sup());
            let (f, h) = (full.instances[0], half.instances[0]);
            assert!(((f[3] / 2.0) - h[3]).abs() <= 1.5, "{} vs {}", f[3], h[3]);
            // The bitmap itself is half the size, not a full-size one squeezed.
            let rows = |i: &[f32; 13], atlas: f32| (i[7] - i[5]).abs() * atlas;
            assert!(
                (rows(&f, full.atlas_size) / 2.0 - rows(&h, half.atlas_size)).abs() <= 1.5,
                "bitmap rows"
            );
        }

        #[test]
        fn the_half_size_glyph_starts_where_the_full_size_pen_does() {
            let d = draw(
                &[ch('H', 1, plain()), ch('H', 1, plain()), ch('H', 1, sup())],
                LineWidth::Normal,
                None,
            );
            let (full, half) = (d.instances[1], d.instances[2]);
            // The same column of a plain line: left edge at the cell's, not
            // moved by centring, only by the smaller bearing.
            let col2 = 2.0 * d.cell_w;
            assert!(half[0] >= col2 - 1e-3);
            assert!(half[0] <= full[0] + d.cell_w, "inside its own cell");
            assert!(half[0] - col2 <= full[0] - d.cell_w + 1e-3);
        }

        #[test]
        fn a_colour_glyph_is_fitted_inside_the_half_box() {
            let d = draw(&[ch('\u{1F680}', 2, sup())], LineWidth::Normal, None);
            assert_eq!(d.instances.len(), 1);
            let i = d.instances[0];
            assert!((i[12] - 1.0).abs() < 1e-6, "still a colour glyph");
            assert!(
                i[1] >= -1e-3 && bottom(&i) <= d.cell_h / 2.0 + 1e-2,
                "{i:?}"
            );
            assert!(i[0] >= -1e-3 && right(&i) <= d.cell_w + 1e-2, "{i:?}");
            let low = draw(&[ch('\u{1F680}', 2, sub())], LineWidth::Normal, None).instances[0];
            assert!(low[1] >= d.cell_h / 2.0 - 1e-2 && bottom(&low) <= d.cell_h + 1e-2);
        }

        #[test]
        fn a_fallback_face_glyph_is_inside_the_half_box() {
            let fm = FontManager::new_for_tests(&Config::default(), 1.0).unwrap();
            assert!(
                fm.fallback_cell_metrics(FaceId::Emoji).is_some(),
                "the face is a fallback one"
            );
            let d = draw(&[ch('H', 1, sup())], LineWidth::Normal, Some(FaceId::Emoji));
            assert_eq!(d.instances.len(), 1);
            let i = d.instances[0];
            assert!(i[1] >= -1e-3 && bottom(&i) <= d.cell_h / 2.0 + 1.5, "{i:?}");
            assert!(right(&i) <= d.cell_w / 2.0 + 1.5, "{i:?}");
            let low =
                draw(&[ch('H', 1, sub())], LineWidth::Normal, Some(FaceId::Emoji)).instances[0];
            assert!(low[1] >= d.cell_h / 2.0 - 1.5 && bottom(&low) <= d.cell_h + 1e-3);
        }

        #[test]
        fn a_procedural_glyph_is_drawn_into_the_half_box_at_half_width() {
            let near = super::near;
            let top = one('\u{2588}', sup()).instances[0];
            let d = one('\u{2588}', sub());
            let low = d.instances[0];
            let mid = one('\u{2588}', both()).instances[0];
            for i in [top, low, mid] {
                assert!(near(i[0], 0.0), "left aligned: {i:?}");
                assert!(near(i[2], d.cell_w / 2.0), "half width: {i:?}");
                assert!(near(i[3], d.cell_h / 2.0), "half height: {i:?}");
            }
            assert!(near(top[1], 0.0));
            assert!(near(low[1], d.cell_h / 2.0));
            assert!(near(mid[1], d.cell_h / 4.0));
        }

        #[test]
        fn a_double_width_line_doubles_the_half_size_glyph_horizontally() {
            let normal = one('H', sup());
            let wide = draw(&[ch('H', 1, sup())], LineWidth::DoubleWidth, None);
            let (n, w) = (normal.instances[0], wide.instances[0]);
            assert!(super::near(w[0], 2.0 * n[0]));
            assert!(super::near(w[2], 2.0 * n[2]));
            assert!(super::near(w[1], n[1]) && super::near(w[3], n[3]));
        }

        #[test]
        fn double_height_halves_split_the_half_size_glyph_between_them() {
            let top_row = |c| draw(&[ch('H', 1, c)], LineWidth::DoubleHeightTop, None);
            let bottom_row = |c| draw(&[ch('H', 1, c)], LineWidth::DoubleHeightBottom, None);
            let normal = one('H', sup()).instances[0];

            // The 2x cell is two rows tall: a superscript fills the top row's
            // whole height with its (doubled) half box, a subscript the bottom's.
            let t = top_row(sup());
            assert_eq!(t.instances.len(), 1);
            let i = t.instances[0];
            assert!(i[1] >= -1e-3 && bottom(&i) <= t.cell_h + 1e-3, "{i:?}");
            let doubled = 2.0 * normal[3];
            assert!((i[3] - doubled).abs() < 1e-2, "doubled: {i:?}");
            assert!(top_row(sub()).instances.is_empty(), "lies in the lower row");

            let b = bottom_row(sub());
            assert_eq!(b.instances.len(), 1);
            let j = b.instances[0];
            assert!(j[1] >= -1e-3 && bottom(&j) <= b.cell_h + 1e-3, "{j:?}");
            assert!(
                bottom_row(sup()).instances.is_empty(),
                "lies in the upper row"
            );
        }

        #[test]
        fn neighbouring_runs_without_the_flags_are_drawn_as_ever() {
            let cells = |f| [ch('H', 1, plain()), ch('H', 1, f), ch('H', 1, plain())];
            let before = draw(&cells(plain()), LineWidth::Normal, None).instances;
            let after = draw(&cells(sup()), LineWidth::Normal, None).instances;
            assert_eq!((before.len(), after.len()), (3, 3));
            assert_eq!(before[0], after[0]);
            assert_eq!(before[2], after[2]);
            assert_ne!(before[1], after[1]);
        }

        #[test]
        fn a_text_sizing_block_ignores_the_flags() {
            let sizing = TextSizing {
                scale: TextScale::clamped(2),
                width: ExplicitWidth::clamped(1),
                ..TextSizing::default()
            };
            let text = TChar::from('X');
            let spans: Vec<MulticellSpan> = [0u8, 1]
                .map(|dy| MulticellSpan {
                    row: RowNumber::new(u64::from(dy)),
                    col: 1,
                    columns: 2,
                    dy,
                    sizing,
                    text,
                })
                .to_vec();
            let cells = |f: FontDecorationFlags| {
                vec![
                    ch('a', 1, plain()),
                    (text, 2, f),
                    ch('b', 1, plain()),
                    (TChar::NewLine, 0, plain()),
                    ch('a', 1, plain()),
                    (TChar::Space, 2, f),
                    ch('b', 1, plain()),
                ]
            };
            let draw_block = |f| draw_with(&cells(f), LineWidth::Normal, None, &spans).instances;
            let unflagged = draw_block(plain());
            assert_ne!(unflagged.len(), 0);
            assert_eq!(unflagged, draw_block(sup()));
            assert_eq!(unflagged, draw_block(both()));
        }
    }
}
