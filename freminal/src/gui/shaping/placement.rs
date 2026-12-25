// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Glyph placement: turning one run's `harfrust` output into template glyphs
//! on the terminal's cell grid, and rebasing those templates to pixels.
//!
//! The shaper reports glyphs and cluster values; the grid decides which cell
//! each glyph belongs to, how many columns it owns, and where a further glyph
//! of a cell (a mark over its base) sits. A template is position-independent
//! (canonical column, canonical cell width, offsets in ems) so the run cache
//! can hold it across frames; rebasing applies the real column, cell width and
//! font size, and drops the further glyphs that would start outside their cell.

use std::sync::Arc;

use conv2::{ConvUtil, ValueFrom};

use super::{GlyphCharacters, ShapedGlyph, ShapedRun, TextRun};
use crate::gui::font_manager::FaceId;

/// Position-independent shaped-glyph template for one run, cached at the
/// canonical position `col_start = 0` and canonical pixel cell width `1.0`.
///
/// At those canonical values `build_shaped_glyphs`/`build_tofu_glyphs`
/// compute `x_px` as exactly the glyph's column offset *within the run*
/// (`0.0`, `1.0`, `2.0`, ...), independent of where the run actually sits on
/// the line or how wide a cell is in pixels. Rebasing to a concrete
/// `col_start`/`cell_width` is then just
/// `(template_x_px + col_start) * cell_width` — see
/// [`build_shaped_run_from_template`].
///
/// `Arc<[TemplateGlyph]>`, not `Vec<TemplateGlyph>`: a cache hit (current or
/// promoted-from-previous) then costs one refcount bump, never a deep clone
/// of the glyph vector. Only a genuine miss builds the `Vec` (once, in
/// [`super::shape_run_canonical`]) and converts it into the `Arc` that gets stored.
pub(super) type GlyphTemplate = Arc<[TemplateGlyph]>;

/// One glyph of a [`GlyphTemplate`]: the canonical [`ShapedGlyph`] plus, for a
/// glyph that shares its cell with another, the font-given placement.
///
/// Nearly every glyph is alone in its cell (every glyph of a line of
/// single-code-point cells), so the placement lives behind a pointer that is
/// `None` for them: the template then costs the glyph's own size plus one
/// pointer per glyph, instead of carrying the offsets and the cell width in
/// every glyph. Rebasing reads the whole template, so its size is a cost on
/// every run-cache hit.
#[derive(Debug, Clone)]
pub(super) struct TemplateGlyph {
    /// The glyph at canonical position and cell width.
    glyph: ShapedGlyph,
    /// Set for a glyph of a cell of several glyphs; `None` for a glyph alone
    /// in its cell, which sits on the grid with no offset.
    placement: Option<Box<CellPlacement>>,
}

/// The font-given placement of a glyph in a cell of several glyphs.
///
/// The offsets are fractions of an em, not pixels, so the template stays
/// independent of the font size just as `x_px` stays independent of the cell
/// width: rebasing multiplies them by the pixels-per-em it is given.
#[derive(Debug, Clone, Copy)]
struct CellPlacement {
    /// Horizontal shift from `glyph.x_px`, in ems.
    x_offset_em: f32,
    /// Upward shift, in ems.
    y_offset_em: f32,
    /// For a further glyph of a cell: the cell's width in columns. Rebasing
    /// drops the glyph when its pen position (`x_offset_em`, measured from
    /// the cell origin) is at or beyond that width in pixels, because the
    /// cell's pixel width is unknown until then. `None` for a cell's first
    /// glyph, which is never dropped.
    confined_to_columns: Option<usize>,
}

impl TemplateGlyph {
    /// A glyph alone in its cell: on the grid, no offset, never dropped.
    const fn alone(glyph: ShapedGlyph) -> Self {
        Self {
            glyph,
            placement: None,
        }
    }

    /// A glyph of a cell of several glyphs, with its offsets and (for a
    /// further glyph) the cell's width in columns.
    ///
    /// All-zero offsets with no confinement are the same as being alone, and
    /// are stored that way.
    fn placed(
        glyph: ShapedGlyph,
        x_offset_em: f32,
        y_offset_em: f32,
        confined_to_columns: Option<usize>,
    ) -> Self {
        let is_default = x_offset_em.to_bits() == 0
            && y_offset_em.to_bits() == 0
            && confined_to_columns.is_none();
        Self {
            glyph,
            placement: (!is_default).then(|| {
                Box::new(CellPlacement {
                    x_offset_em,
                    y_offset_em,
                    confined_to_columns,
                })
            }),
        }
    }

    /// Horizontal shift from the grid position, in ems; `0.0` when alone.
    fn x_offset_em(&self) -> f32 {
        self.placement.as_ref().map_or(0.0, |p| p.x_offset_em)
    }

    /// Upward shift, in ems; `0.0` when alone.
    fn y_offset_em(&self) -> f32 {
        self.placement.as_ref().map_or(0.0, |p| p.y_offset_em)
    }

    /// The width in columns of the cell this further glyph is confined to;
    /// `None` for a glyph that is never dropped.
    fn confined_to_columns(&self) -> Option<usize> {
        self.placement.as_ref().and_then(|p| p.confined_to_columns)
    }

    /// Give a cell's first glyph the offsets the font put on it, once a
    /// second glyph shows the cell holds several.
    fn set_offsets(&mut self, x_offset_em: f32, y_offset_em: f32) {
        let confined_to_columns = self.confined_to_columns();
        *self = Self::placed(
            self.glyph.clone(),
            x_offset_em,
            y_offset_em,
            confined_to_columns,
        );
    }
}

/// Rebase a canonical [`GlyphTemplate`] (`col_start = 0`, pixel
/// `cell_width = 1.0`) onto `run`'s real column position and pixel cell
/// width, and attach `run`'s current metadata (style, colors, URL, blink,
/// `col_start`).
///
/// `pixels_per_em` turns the template's em-fraction offsets (a mark's
/// font-given position over its base) into pixels. A further glyph of a cell
/// whose pen position then lies at or beyond the cell's right edge is
/// dropped (see [`build_shaped_glyphs`] for the rule).
///
/// The metadata always comes from `run` — the caller — never from whatever
/// run originally produced the template. That is what makes a run-cache hit
/// safe: `RunCacheKey` covers only `(face_id, ligatures, text, char_widths)`,
/// so a hit can legitimately reuse glyph *shapes* from a differently-styled
/// or differently-positioned prior run, but must never leak that prior run's
/// style/color/URL/blink/position.
pub(super) fn build_shaped_run_from_template(
    run: &TextRun,
    template: &[TemplateGlyph],
    cell_width: f32,
    pixels_per_em: f32,
) -> ShapedRun {
    // Every glyph but a dropped one is kept, so the vector is sized for the
    // whole template up front; a filtered iterator would report no lower
    // bound and the vector would grow by reallocation.
    let mut glyphs = Vec::with_capacity(template.len());
    rebase_into(
        &mut glyphs,
        template,
        run.col_start,
        cell_width,
        pixels_per_em,
    );

    ShapedRun {
        glyphs,
        col_start: run.col_start,
        style: run.style,
        font_weight: run.font_weight,
        font_decorations: run.font_decorations,
        colors: run.colors,
        url: run.url.clone(),
        blink: run.blink,
        concealment: run.concealment,
        block: None,
    }
}

/// Append the glyphs of `template` rebased to `col_start`, `cell_width` and
/// `pixels_per_em` to `glyphs`, leaving out the further glyphs of a cell whose
/// pen position is not strictly inside the cell's span.
///
/// It reserves nothing itself: a caller that sizes `glyphs` for the template
/// is never reallocated.
fn rebase_into(
    glyphs: &mut Vec<ShapedGlyph>,
    template: &[TemplateGlyph],
    col_start: usize,
    cell_width: f32,
    pixels_per_em: f32,
) {
    let col_start_f: f32 = col_start.approx_as::<f32>().unwrap_or(0.0);
    for g in template {
        // Dropped unless the pen position is strictly inside the span; an
        // unordered comparison (a NaN offset) drops the glyph too.
        let confined_out = g.confined_to_columns().is_some_and(|columns| {
            let span_px = columns.approx_as::<f32>().unwrap_or(0.0) * cell_width;
            (g.x_offset_em() * pixels_per_em).partial_cmp(&span_px)
                != Some(std::cmp::Ordering::Less)
        });
        if confined_out {
            continue;
        }
        glyphs.push(ShapedGlyph {
            x_px: rebased_x(g, col_start_f, cell_width, pixels_per_em),
            y_offset: g.y_offset_em() * pixels_per_em,
            ..g.glyph.clone()
        });
    }
}

/// The pixel x of a template glyph rebased to `col_start` and `cell_width`:
/// the cell-grid position plus the font's own offset.
///
/// Almost every glyph has no offset (it is alone in its cell), and adding
/// `0.0 * pixels_per_em` changes nothing, so that case skips the fused
/// multiply-add, which is a library call on targets without a hardware one.
/// The results are the same bits either way (see the tests).
fn rebased_x(g: &TemplateGlyph, col_start: f32, cell_width: f32, pixels_per_em: f32) -> f32 {
    let on_grid = (g.glyph.x_px + col_start) * cell_width;
    let x_offset_em = g.x_offset_em();
    if x_offset_em == 0.0 {
        on_grid
    } else {
        x_offset_em.mul_add(pixels_per_em, on_grid)
    }
}

/// What `harfrust` produced for one run, as glyph placement needs it.
pub(super) struct ShaperOutput<'a> {
    /// Glyph identities and cluster values, in output order.
    pub(super) infos: &'a [harfrust::GlyphInfo],
    /// Advances and offsets in font units, parallel to `infos`. A missing
    /// entry reads as zero.
    pub(super) positions: &'a [harfrust::GlyphPosition],
    /// The face's font units per em, which converts `positions` to ems.
    pub(super) units_per_em: f32,
}

/// The glyphs shaped from one cell so far, while [`build_shaped_glyphs`]
/// walks the shaper output.
struct CellGlyphs {
    /// Char index where the cell starts.
    cell: usize,
    /// Index in the output vector of the cell's first glyph.
    first_glyph: usize,
    /// The cell's width in columns: the columns of its first glyph.
    columns: usize,
    /// Glyphs of the cell seen so far.
    glyph_count: usize,
    /// The first glyph's `(x_offset, y_offset)` in font units.
    first_offset: (i32, i32),
    /// Sum of the advances of the cell's glyphs seen so far, in font units.
    pen: i32,
}

/// Buffers [`build_shaped_glyphs`] fills for one run and clears for the next,
/// so placing a run does not allocate them again.
///
/// Holding one in the [`super::ShapingCache`] keeps the capacity across the runs of a
/// frame; each run overwrites the contents, so nothing carries over.
#[derive(Debug, Default)]
pub(super) struct GlyphScratch {
    /// `(byte offset, char index)` for every char of the run text.
    /// `harfrust` cluster values are byte offsets into the UTF-8 input; the
    /// widths are indexed by char.
    byte_to_char: Vec<(usize, usize)>,
    /// `cum_cols[i]` is the sum of the run's `char_widths[0..i]`, so the
    /// column of any char index is an O(1) lookup.
    cum_cols: Vec<usize>,
    /// The run text as chars, for routing box-drawing code points to the
    /// procedural renderer.
    run_chars: Vec<char>,
}

impl GlyphScratch {
    /// Overwrite the buffers with the lookups for `run_text` and its widths.
    pub(super) fn fill(&mut self, run_text: &str, char_widths: &[usize]) {
        self.byte_to_char.clear();
        self.byte_to_char.extend(
            run_text
                .char_indices()
                .enumerate()
                .map(|(ci, (bi, _))| (bi, ci)),
        );
        self.run_chars.clear();
        self.run_chars.extend(run_text.chars());
        self.cum_cols.clear();
        self.cum_cols.reserve(char_widths.len() + 1);
        self.cum_cols.push(0);
        for &w in char_widths {
            self.cum_cols
                .push(self.cum_cols.last().copied().unwrap_or(0) + w);
        }
    }
}

/// The char index of the glyph at `glyph_idx` with cluster value `cluster`,
/// or `fallback` when the cluster is not a char boundary.
fn char_of_cluster(byte_to_char: &[(usize, usize)], cluster: u32, fallback: usize) -> usize {
    // `u32 -> usize` for byte-offset indexing; lossless on all 64-bit
    // targets. On hypothetical 32-bit hosts, falls back to 0, which is a
    // safe sentinel that the binary search handles.
    let cluster_byte = usize::value_from(cluster).unwrap_or(0);
    byte_to_char
        .binary_search_by_key(&cluster_byte, |&(b, _)| b)
        .map_or(fallback, |pos| byte_to_char[pos].1)
}

/// Maps the cluster values `harfrust` reports for one run back to the run's
/// cells and columns, over the lookups in a filled [`GlyphScratch`].
struct RunCells<'a> {
    /// Per-code-point column widths (the cell's width on its first code
    /// point, 0 on the rest).
    char_widths: &'a [usize],
    /// See [`GlyphScratch::byte_to_char`].
    byte_to_char: &'a [(usize, usize)],
    /// See [`GlyphScratch::cum_cols`].
    cum_cols: &'a [usize],
}

impl<'a> RunCells<'a> {
    const fn new(char_widths: &'a [usize], scratch: &'a GlyphScratch) -> Self {
        Self {
            char_widths,
            byte_to_char: scratch.byte_to_char.as_slice(),
            cum_cols: scratch.cum_cols.as_slice(),
        }
    }

    /// Number of chars in the run.
    const fn char_count(&self) -> usize {
        self.char_widths.len()
    }

    /// The char index of the glyph at `glyph_idx` with cluster value
    /// `cluster`, or `fallback` when the cluster is not a char boundary.
    fn char_of_cluster(&self, cluster: u32, fallback: usize) -> usize {
        char_of_cluster(self.byte_to_char, cluster, fallback)
    }

    /// The char index where the cell holding `char_idx` starts: a width-0 code
    /// point belongs to the cell of the code point before it.
    fn cell_start(&self, char_idx: usize) -> usize {
        let mut idx = char_idx;
        while idx > 0 && self.char_widths.get(idx).copied() == Some(0) {
            idx -= 1;
        }
        idx
    }

    /// The cell the glyph at `glyph_idx` belongs to, as its starting char
    /// index. A glyph whose cluster is not a char boundary (malformed shaper
    /// output) is assigned by position, clamped to the run.
    fn cell_of_glyph(&self, glyph_idx: usize, info: &harfrust::GlyphInfo) -> usize {
        let char_idx = self.char_of_cluster(
            info.cluster,
            glyph_idx.min(self.char_count().saturating_sub(1)),
        );
        self.cell_start(char_idx)
    }

    /// Column of the start of the cell at char index `cell`.
    fn column_of(&self, cell: usize) -> usize {
        self.cum_cols.get(cell).copied().unwrap_or(0)
    }

    /// The char index where the glyphs after `glyph_idx` first leave
    /// `cell`, or the end of the run when none does. For left-to-right text a
    /// glyph owns the chars from its cell up to this index.
    fn next_cell_after(
        &self,
        infos: &[harfrust::GlyphInfo],
        glyph_idx: usize,
        cell: usize,
    ) -> usize {
        infos
            .iter()
            .enumerate()
            .skip(glyph_idx + 1)
            .map(|(next_idx, next)| {
                self.cell_start(self.char_of_cluster(next.cluster, next_idx.min(self.char_count())))
            })
            .find(|&next_cell| next_cell != cell)
            .unwrap_or_else(|| self.char_count())
    }
}

/// Build template glyphs from `harfrust` output, snapping to the cell grid.
///
/// The cell grid is authoritative: glyph positions are snapped to column
/// boundaries.  When ligatures are active, a single glyph may cover multiple
/// input characters.  Its `cell_width` is the sum of those characters'
/// individual widths so it spans the correct number of terminal cells.
///
/// A cell can hold several code points (a base and its marks): the run's
/// `char_widths` carry the cell's width on its first code point and 0 on the
/// rest.  The glyphs shaped from one cell are consecutive and map to the same
/// cell, whether `harfrust` merged their clusters (the default: every glyph of
/// a grapheme carries the base's cluster) or kept one per code point.  The
/// cell's first glyph in output order owns the cell's columns; each further
/// glyph advances 0 columns and sits at the cell origin plus the advances of
/// the cell's earlier glyphs plus its own font-unit offset, which is where the
/// font puts a mark over its base.  In a cell of several glyphs every glyph
/// carries its offsets (right-to-left output lists a mark before its base);
/// a glyph alone in its cell sits on the grid with no offset.
///
/// Every glyph of a cell stays inside the cell's column span, because glyphs
/// drawn into the neighbouring cells would cover their content. The rule
/// (terminal specifications are silent on it; this keeps the grid intact):
/// the cell's first glyph is always drawn; a further colour (emoji) glyph is
/// never drawn, since a colour glyph is fitted to a cell width and cannot be
/// shifted or clipped to a mark's position, so an unfused ZWJ sequence shows
/// its first component in the cell; any other further glyph is drawn only
/// when its pen position (cell origin plus the advances before it plus its
/// own x offset) lies inside the span, a test made when the template is
/// rebased to pixels (see `confined_to_columns`).  A mark positioned over
/// its base starts inside the span and is unaffected.
///
/// A run in which every cell is one code point (no width-0 entry) has no cell
/// to track across glyphs, so it takes [`place_single_code_point_cells`]
/// unless the shaper gave one code point several glyphs; every other run takes
/// [`place_glyphs_by_cell`]. The two produce the same glyphs wherever both
/// apply.
///
/// `scratch` must have been filled for the run (see [`GlyphScratch::fill`]);
/// it is read, not changed.
pub(super) fn build_shaped_glyphs(
    shaped: &ShaperOutput<'_>,
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    is_color: bool,
    cell_width: f32,
    scratch: &GlyphScratch,
) -> Vec<TemplateGlyph> {
    if !char_widths.contains(&0)
        && let Some(glyphs) = place_single_code_point_cells(
            shaped,
            char_widths,
            col_start,
            face_id,
            is_color,
            cell_width,
            scratch,
        )
    {
        return glyphs;
    }
    place_glyphs_by_cell(
        shaped,
        char_widths,
        col_start,
        face_id,
        is_color,
        cell_width,
        scratch,
    )
}

/// [`build_shaped_glyphs`] for a run whose cells are each one code point:
/// every glyph owns the chars from its own to the next glyph's, with no cell
/// of several glyphs to follow.
///
/// Returns `None` when two consecutive glyphs come from the same code point
/// (the shaper split one character in two), which only
/// [`place_glyphs_by_cell`] places.
fn place_single_code_point_cells(
    shaped: &ShaperOutput<'_>,
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    is_color: bool,
    cell_width: f32,
    scratch: &GlyphScratch,
) -> Option<Vec<TemplateGlyph>> {
    let infos = shaped.infos;
    let num_chars = char_widths.len();
    let cum_cols = scratch.cum_cols.as_slice();
    let mut glyphs: Vec<TemplateGlyph> = Vec::with_capacity(infos.len());
    let mut previous_char: Option<usize> = None;

    for (glyph_idx, info) in infos.iter().enumerate() {
        // Map byte offset to char index. Fallback: glyph index clamped to
        // range (should only trigger on malformed shaper output).
        let char_idx = char_of_cluster(
            &scratch.byte_to_char,
            info.cluster,
            glyph_idx.min(num_chars.saturating_sub(1)),
        );
        if previous_char == Some(char_idx) {
            return None;
        }
        previous_char = Some(char_idx);

        // A glyph owns the chars from its own up to the next glyph's; the last
        // glyph owns through the end of the run.
        let next_char_idx = infos.get(glyph_idx + 1).map_or(num_chars, |next| {
            char_of_cluster(
                &scratch.byte_to_char,
                next.cluster,
                (glyph_idx + 1).min(num_chars),
            )
        });

        let cw = if next_char_idx > char_idx {
            cum_cols
                .get(next_char_idx)
                .copied()
                .unwrap_or_else(|| cum_cols.last().copied().unwrap_or(0))
                - cum_cols.get(char_idx).copied().unwrap_or(0)
        } else {
            // Defensive: glyph covers zero characters (shouldn't happen).
            char_widths.get(char_idx).copied().unwrap_or(1)
        };

        let col_for_glyph = col_start + cum_cols.get(char_idx).copied().unwrap_or(0);
        let x_px = col_for_glyph.approx_as::<f32>().unwrap_or(0.0) * cell_width;

        // Source char, but only for a single-char glyph: a ligature spanning
        // several chars has no single source char and must not be treated as
        // procedural.
        let source_char = if next_char_idx == char_idx + 1 {
            scratch.run_chars.get(char_idx).copied().unwrap_or('\0')
        } else {
            '\0'
        };

        glyphs.push(TemplateGlyph::alone(ShapedGlyph {
            glyph_id: u16::value_from(info.glyph_id).unwrap_or(0),
            x_px,
            y_offset: 0.0,
            face_id,
            is_color,
            cell_width: cw,
            source_char,
            characters: glyph_characters(char_widths, char_idx, next_char_idx),
        }));
    }

    Some(glyphs)
}

/// [`build_shaped_glyphs`] for any run: follows the cell each glyph belongs
/// to, so a cell of several code points is placed as one.
fn place_glyphs_by_cell(
    shaped: &ShaperOutput<'_>,
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    is_color: bool,
    cell_width: f32,
    scratch: &GlyphScratch,
) -> Vec<TemplateGlyph> {
    let infos = shaped.infos;
    let mut glyphs: Vec<TemplateGlyph> = Vec::with_capacity(infos.len());
    let cells = RunCells::new(char_widths, scratch);

    // Char-index → source char, for routing box-drawing codepoints to the
    // procedural renderer.
    let run_chars = scratch.run_chars.as_slice();

    let to_em = |font_units: i32| -> f32 {
        font_units.approx_as::<f32>().unwrap_or(0.0) / shaped.units_per_em
    };

    let mut current_cell: Option<CellGlyphs> = None;

    for (glyph_idx, info) in infos.iter().enumerate() {
        let cell_idx = cells.cell_of_glyph(glyph_idx, info);
        let position = shaped.positions.get(glyph_idx).copied().unwrap_or_default();

        // Cell-grid x position from the cumulative column offset.
        let col_for_glyph = col_start + cells.column_of(cell_idx);
        let x_px = col_for_glyph.approx_as::<f32>().unwrap_or(0.0) * cell_width;

        let gid = u16::value_from(info.glyph_id).unwrap_or(0);

        // A further glyph of the cell the previous glyph belongs to: it
        // advances no columns and is placed by the font.
        if let Some(cell) = current_cell.as_mut().filter(|c| c.cell == cell_idx) {
            let pen_before = cell.pen;
            cell.pen = cell.pen.saturating_add(position.x_advance);
            cell.glyph_count += 1;
            if is_color {
                // A colour glyph is fitted to a cell width: a further one
                // cannot be placed inside the cell, so it is not drawn.
                continue;
            }
            if cell.glyph_count == 2
                && let Some(first) = glyphs.get_mut(cell.first_glyph)
            {
                first.set_offsets(to_em(cell.first_offset.0), to_em(cell.first_offset.1));
            }
            glyphs.push(TemplateGlyph::placed(
                ShapedGlyph {
                    glyph_id: gid,
                    x_px,
                    y_offset: 0.0,
                    face_id,
                    is_color,
                    cell_width: 0,
                    source_char: '\0',
                    characters: GlyphCharacters::One,
                },
                to_em(pen_before.saturating_add(position.x_offset)),
                to_em(position.y_offset),
                Some(cell.columns),
            ));
            continue;
        }

        // Determine how many input characters this glyph covers: from its
        // cell up to the cell of the next glyph that starts a different cell,
        // or through the end of the run for the last such glyph.
        let next_cell_idx = cells.next_cell_after(infos, glyph_idx, cell_idx);

        // Total cell width = sum of char_widths for all characters in the cluster.
        let cw = if next_cell_idx > cell_idx {
            cells
                .cum_cols
                .get(next_cell_idx)
                .copied()
                .unwrap_or_else(|| cells.cum_cols.last().copied().unwrap_or(0))
                - cells.column_of(cell_idx)
        } else {
            // Defensive: glyph covers zero characters (shouldn't happen).
            char_widths.get(cell_idx).copied().unwrap_or(1)
        };

        current_cell = Some(CellGlyphs {
            cell: cell_idx,
            first_glyph: glyphs.len(),
            columns: cw,
            glyph_count: 1,
            first_offset: (position.x_offset, position.y_offset),
            pen: position.x_advance,
        });

        // Source char, but only for single-char clusters — a ligature spanning
        // multiple chars, or a cell with combining marks, has no single source
        // char and must not be treated as procedural.
        let source_char = if next_cell_idx == cell_idx + 1 {
            run_chars.get(cell_idx).copied().unwrap_or('\0')
        } else {
            '\0'
        };

        glyphs.push(TemplateGlyph::alone(ShapedGlyph {
            glyph_id: gid,
            x_px,
            y_offset: 0.0, // Set from the font only when the cell has several glyphs.
            face_id,
            is_color,
            cell_width: cw,
            source_char,
            characters: glyph_characters(char_widths, cell_idx, next_cell_idx),
        }));
    }

    glyphs
}

/// The characters of a glyph covering `char_widths[first..end]`.
///
/// A glyph over a single character (the common case) answers without looking
/// at widths.
fn glyph_characters(char_widths: &[usize], first: usize, end: usize) -> GlyphCharacters {
    if end <= first + 1 {
        return GlyphCharacters::One;
    }
    char_widths
        .get(first..end)
        .map_or(GlyphCharacters::One, GlyphCharacters::of_cells)
}

/// Produce tofu (glyph 0) glyphs when no face is available: one per cell,
/// since the code points after a cell's first have no column of their own.
pub(super) fn build_tofu_glyphs(
    char_widths: &[usize],
    col_start: usize,
    face_id: FaceId,
    cell_width: f32,
) -> Vec<TemplateGlyph> {
    let mut glyphs = Vec::with_capacity(char_widths.len());
    let mut col = col_start;

    for &cw in char_widths.iter().filter(|&&cw| cw != 0) {
        let x_px = col.approx_as::<f32>().unwrap_or(0.0) * cell_width;

        glyphs.push(TemplateGlyph::alone(ShapedGlyph {
            glyph_id: 0,
            x_px,
            y_offset: 0.0,
            face_id,
            is_color: false,
            cell_width: cw,
            source_char: '\0',
            characters: GlyphCharacters::One,
        }));

        col += cw;
    }

    glyphs
}

/// Placement of the glyphs of one cell, from synthetic shaper output: cluster
/// mapping, ligatures, marks and the confinement of a cell's glyphs to its
/// columns.
#[cfg(test)]
mod cell_placement_tests {
    use super::*;
    use crate::gui::font_manager::FaceId;
    use crate::gui::test_support::text_run;

    fn glyph(glyph_id: u16, cell_width: usize, x_px: f32) -> ShapedGlyph {
        ShapedGlyph {
            glyph_id,
            x_px,
            y_offset: 0.0,
            face_id: FaceId::PrimaryRegular,
            is_color: false,
            cell_width,
            source_char: '\0',
            characters: GlyphCharacters::One,
        }
    }

    fn info(glyph_id: u32, cluster: u32) -> harfrust::GlyphInfo {
        let mut info = harfrust::GlyphInfo::default();
        info.glyph_id = glyph_id;
        info.cluster = cluster;
        info
    }

    fn position(x_advance: i32, x_offset: i32, y_offset: i32) -> harfrust::GlyphPosition {
        let mut position = harfrust::GlyphPosition::default();
        position.x_advance = x_advance;
        position.x_offset = x_offset;
        position.y_offset = y_offset;
        position
    }

    /// Place `infos`/`positions` for `text` at 1000 font units per em.
    fn place(
        infos: &[harfrust::GlyphInfo],
        positions: &[harfrust::GlyphPosition],
        text: &str,
        widths: &[usize],
        cell_width: f32,
    ) -> Vec<TemplateGlyph> {
        place_in_face(
            infos,
            positions,
            text,
            widths,
            cell_width,
            FaceId::PrimaryRegular,
        )
    }

    /// [`place`] for glyphs of `face_id` (the emoji face makes them colour).
    fn place_in_face(
        infos: &[harfrust::GlyphInfo],
        positions: &[harfrust::GlyphPosition],
        text: &str,
        widths: &[usize],
        cell_width: f32,
        face_id: FaceId,
    ) -> Vec<TemplateGlyph> {
        let mut scratch = GlyphScratch::default();
        scratch.fill(text, widths);
        build_shaped_glyphs(
            &ShaperOutput {
                infos,
                positions,
                units_per_em: 1000.0,
            },
            widths,
            0,
            face_id,
            face_id == FaceId::Emoji,
            cell_width,
            &scratch,
        )
    }

    /// Place and then rebase onto a run at `col_start` with 10px columns and
    /// 20px per em: the glyphs the renderer would be given.
    fn drawn(
        infos: &[harfrust::GlyphInfo],
        positions: &[harfrust::GlyphPosition],
        text: &str,
        widths: &[usize],
        face_id: FaceId,
    ) -> Vec<ShapedGlyph> {
        let template = place_in_face(infos, positions, text, widths, 1.0, face_id);
        let run = TextRun {
            col_start: 0,
            text: text.to_string(),
            char_widths: widths.to_vec(),
            face_id,
            ..text_run("e\u{0301}", &[1, 0])
        };
        build_shaped_run_from_template(&run, &template, 10.0, 20.0).glyphs
    }

    // -- build_shaped_glyphs: ligature-aware cluster mapping --

    /// Grid placement of `infos` with no font-unit positions: the glyphs as
    /// the shaper's cluster values alone place them.
    fn grid_glyphs(
        infos: &[harfrust::GlyphInfo],
        run_text: &str,
        char_widths: &[usize],
        col_start: usize,
        face_id: FaceId,
        is_color: bool,
        cell_width: f32,
    ) -> Vec<ShapedGlyph> {
        let shaped = ShaperOutput {
            infos,
            positions: &[],
            units_per_em: 1000.0,
        };
        let mut scratch = GlyphScratch::default();
        scratch.fill(run_text, char_widths);
        build_shaped_glyphs(
            &shaped,
            char_widths,
            col_start,
            face_id,
            is_color,
            cell_width,
            &scratch,
        )
        .into_iter()
        .map(|g| g.glyph)
        .collect()
    }

    #[test]
    fn build_glyphs_no_ligature_ascii() {
        // 3 ASCII chars "ABC", each 1 byte, no ligatures.
        // Shaper output: 3 glyphs, clusters [0, 1, 2].
        let infos = [info(65, 0), info(66, 1), info(67, 2)];
        let text = "ABC";
        let char_widths = [1, 1, 1];
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 3);
        for (i, g) in glyphs.iter().enumerate() {
            #[allow(clippy::cast_precision_loss)]
            let expected_x = i as f32 * cell_width;
            assert!(
                (g.x_px - expected_x).abs() < f32::EPSILON,
                "glyph {i}: expected x={expected_x}, got x={}",
                g.x_px
            );
            assert_eq!(g.cell_width, 1, "glyph {i} should be 1 cell wide");
        }
    }

    #[test]
    fn build_glyphs_two_char_ligature() {
        // "->" (2 ASCII bytes) → shaper produces 1 ligature glyph.
        // Cluster value = 0 (byte offset of '-').
        let infos = [info(999, 0)]; // single ligature glyph
        let text = "->";
        let char_widths = [1, 1]; // each source char is 1 cell
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 1);
        assert_eq!(
            glyphs[0].cell_width, 2,
            "ligature glyph should span 2 cells"
        );
        assert!(
            glyphs[0].x_px.abs() < f32::EPSILON,
            "ligature should start at column 0"
        );
    }

    #[test]
    fn build_glyphs_three_char_ligature() {
        // "===" (3 ASCII bytes) → shaper produces 1 ligature glyph.
        let infos = [info(888, 0)];
        let text = "===";
        let char_widths = [1, 1, 1];
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 1);
        assert_eq!(
            glyphs[0].cell_width, 3,
            "3-char ligature should span 3 cells"
        );
    }

    #[test]
    fn build_glyphs_ligature_with_col_start_offset() {
        // "->" ligature starting at column 5 (e.g., second run in a line).
        let infos = [info(999, 0)];
        let text = "->";
        let char_widths = [1, 1];
        let cell_width = 10.0;
        let col_start = 5;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            col_start,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 1);
        assert_eq!(glyphs[0].cell_width, 2);
        #[allow(clippy::cast_precision_loss)]
        let expected_x = col_start as f32 * cell_width;
        assert!(
            (glyphs[0].x_px - expected_x).abs() < f32::EPSILON,
            "expected x={expected_x}, got x={}",
            glyphs[0].x_px
        );
    }

    #[test]
    fn build_glyphs_mixed_ligature_and_normal() {
        // "a->b" — 'a' is normal, "->" forms a ligature, 'b' is normal.
        // Shaper produces 3 glyphs: glyph_a(cluster=0), glyph_lig(cluster=1),
        // glyph_b(cluster=3).
        let infos = [
            info(97, 0),  // 'a' at byte 0
            info(999, 1), // '->' ligature at byte 1
            info(98, 3),  // 'b' at byte 3
        ];
        let text = "a->b";
        let char_widths = [1, 1, 1, 1]; // a, -, >, b
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 3);

        // 'a' at column 0, width 1
        assert!(glyphs[0].x_px.abs() < f32::EPSILON);
        assert_eq!(glyphs[0].cell_width, 1);

        // '->' ligature at column 1, width 2
        assert!((glyphs[1].x_px - 10.0).abs() < f32::EPSILON);
        assert_eq!(glyphs[1].cell_width, 2, "ligature should span 2 cells");

        // 'b' at column 3, width 1
        assert!((glyphs[2].x_px - 30.0).abs() < f32::EPSILON);
        assert_eq!(glyphs[2].cell_width, 1);
    }

    #[test]
    fn build_glyphs_ligature_with_multibyte_chars() {
        // Mix of ASCII and multi-byte: "é->" where é is 2 bytes (U+00E9).
        // byte offsets: é=0(2 bytes), '-'=2, '>'=3
        // Shaper: glyph_e(cluster=0), glyph_lig(cluster=2)
        let infos = [
            info(200, 0), // 'é' at byte 0
            info(999, 2), // '->' ligature at byte 2
        ];
        let text = "é->";
        let char_widths = [1, 1, 1]; // é, -, >
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 2);

        // 'é' at column 0, width 1
        assert!(glyphs[0].x_px.abs() < f32::EPSILON);
        assert_eq!(glyphs[0].cell_width, 1);

        // '->' ligature at column 1, width 2
        assert!((glyphs[1].x_px - 10.0).abs() < f32::EPSILON);
        assert_eq!(glyphs[1].cell_width, 2);
    }

    #[test]
    fn build_glyphs_wide_char_not_confused_with_ligature() {
        // A single wide CJK character — 1 glyph, 1 char, width 2.
        // This is NOT a ligature; the single char just has two columns.
        let infos = [info(500, 0)];
        let text = "中"; // U+4E2D, 3 bytes in UTF-8
        let char_widths = [2]; // wide char
        let cell_width = 10.0;

        let glyphs = grid_glyphs(
            &infos,
            text,
            &char_widths,
            0,
            FaceId::PrimaryRegular,
            false,
            cell_width,
        );

        assert_eq!(glyphs.len(), 1);
        assert_eq!(
            glyphs[0].cell_width, 2,
            "wide char should span 2 cells (not a ligature)"
        );
        assert!(glyphs[0].x_px.abs() < f32::EPSILON);
    }

    /// The shaper's own offsets for a glyph that is alone in its cell are not
    /// applied: such a glyph stays on the grid.
    #[test]
    fn a_glyph_alone_in_its_cell_ignores_the_shapers_offsets() {
        let glyphs = place(&[info(65, 0)], &[position(600, 123, 456)], "A", &[1], 10.0);
        assert_eq!(glyphs.len(), 1);
        assert!(glyphs[0].x_offset_em().abs() < f32::EPSILON);
        assert!(glyphs[0].y_offset_em().abs() < f32::EPSILON);
        assert_eq!(glyphs[0].glyph.source_char, 'A');
    }

    /// What a glyph records of the characters it shows, which the columns
    /// alone cannot tell: a ligature of two characters and a wide character
    /// are both two columns.
    #[test]
    fn a_ligature_glyph_records_the_widths_of_its_characters() {
        let one_glyph = |text: &str, widths: &[usize]| {
            let glyphs = place(&[info(9, 0)], &[position(1200, 0, 0)], text, widths, 10.0);
            assert_eq!(glyphs.len(), 1, "{text:?}");
            glyphs[0].glyph.clone()
        };
        let widths = |glyph: &ShapedGlyph| glyph.character_widths().collect::<Vec<_>>();

        let arrow = one_glyph("->", &[1, 1]);
        assert_eq!(arrow.cell_width, 2);
        assert_ne!(arrow.characters, GlyphCharacters::One);
        assert_eq!(widths(&arrow), [1, 1]);

        let mixed = one_glyph("a\u{4e2d}b", &[1, 2, 1]);
        assert_eq!(mixed.cell_width, 4);
        assert_eq!(widths(&mixed), [1, 2, 1]);

        // A mark inside a ligature belongs to its cell: still two characters.
        let marked = one_glyph("-\u{0301}>", &[1, 0, 1]);
        assert_eq!(marked.cell_width, 2);
        assert_eq!(widths(&marked), [1, 1]);

        // One wide character, with and without a mark, is one character.
        let wide = one_glyph("\u{4e2d}", &[2]);
        assert_eq!(
            (wide.cell_width, wide.characters),
            (2, GlyphCharacters::One)
        );
        assert_eq!(widths(&wide), [2]);
        let wide_marked = one_glyph("\u{4e2d}\u{0301}", &[2, 0]);
        assert_eq!(
            (wide_marked.cell_width, wide_marked.characters),
            (2, GlyphCharacters::One)
        );
        assert_eq!(widths(&wide_marked), [2]);
    }

    /// A glyph that advances nothing shows no character, and the record costs
    /// the glyph no room (the glyph is copied for every glyph of every run).
    #[test]
    fn a_mark_shows_no_character_and_the_record_is_one_byte() {
        let mark = ShapedGlyph {
            cell_width: 0,
            ..glyph(1, 0, 0.0)
        };
        assert_eq!(mark.character_widths().count(), 0);
        assert_eq!(core::mem::size_of::<GlyphCharacters>(), 1);
        assert_eq!(core::mem::size_of::<ShapedGlyph>(), 40);
    }

    /// More characters than the record tracks: the rest count one column each
    /// and the widths still add up to the glyph's columns.
    #[test]
    fn a_ligature_longer_than_the_record_still_adds_up() {
        let text = "=".repeat(12);
        let widths = vec![1; 12];
        let glyphs = place(&[info(9, 0)], &[position(1200, 0, 0)], &text, &widths, 10.0);
        let all: Vec<_> = glyphs[0].glyph.character_widths().collect();
        assert_eq!(all, vec![1; 12]);
    }

    // -- placement of the glyphs of one cell --

    /// `e` + U+0301 then `a`, with the shaper's default merged clusters (the
    /// mark carries the base's cluster): the mark advances no columns, sits at
    /// the cell origin plus the base's advance plus its own offset, and the
    /// next cell keeps its own column.
    #[test]
    fn a_mark_with_the_bases_cluster_is_placed_by_the_font_over_its_cell() {
        let glyphs = place(
            &[info(1, 0), info(2, 0), info(3, 3)],
            &[
                position(600, 0, 0),
                position(0, -300, 200),
                position(600, 0, 0),
            ],
            "e\u{0301}a",
            &[1, 0, 1],
            10.0,
        );
        assert_eq!(glyphs.len(), 3);
        assert_eq!(glyphs[0].glyph.cell_width, 1);
        assert_eq!(glyphs[0].glyph.source_char, '\0', "a cell with a mark");
        assert!(glyphs[0].glyph.x_px.abs() < f32::EPSILON);
        assert_eq!(glyphs[1].glyph.cell_width, 0, "a mark advances no columns");
        assert!(glyphs[1].glyph.x_px.abs() < f32::EPSILON, "cell origin");
        assert!(
            (glyphs[1].x_offset_em() - 0.3).abs() < 1e-6,
            "(600 - 300)/1000"
        );
        assert!((glyphs[1].y_offset_em() - 0.2).abs() < 1e-6);
        assert_eq!(glyphs[2].glyph.cell_width, 1);
        assert_eq!(glyphs[2].glyph.source_char, 'a');
        assert!(
            (glyphs[2].glyph.x_px - 10.0).abs() < f32::EPSILON,
            "column 1"
        );
        assert!(glyphs[2].x_offset_em().abs() < f32::EPSILON);
    }

    /// The same cell shaped with one cluster per code point places the same.
    #[test]
    fn a_mark_with_its_own_cluster_is_placed_the_same_way() {
        let glyphs = place(
            &[info(1, 0), info(2, 1), info(3, 3)],
            &[
                position(600, 0, 0),
                position(0, -300, 200),
                position(600, 0, 0),
            ],
            "e\u{0301}a",
            &[1, 0, 1],
            10.0,
        );
        assert_eq!(glyphs.len(), 3);
        assert_eq!(glyphs[1].glyph.cell_width, 0);
        assert!((glyphs[1].x_offset_em() - 0.3).abs() < 1e-6);
        assert!((glyphs[1].y_offset_em() - 0.2).abs() < 1e-6);
        assert!((glyphs[2].glyph.x_px - 10.0).abs() < f32::EPSILON);
    }

    /// Right-to-left output lists the mark before its base: the first glyph of
    /// the cell owns the columns whichever it is, and every glyph of the cell
    /// carries the font's offsets.
    #[test]
    fn a_mark_listed_before_its_base_still_shares_the_cell() {
        let glyphs = place(
            &[info(2, 0), info(1, 0)],
            &[position(0, 50, 120), position(600, 0, 0)],
            "\u{05E9}\u{05BC}",
            &[1, 0],
            10.0,
        );
        assert_eq!(glyphs.len(), 2);
        assert_eq!(glyphs[0].glyph.cell_width, 1, "first glyph owns the cell");
        assert!((glyphs[0].x_offset_em() - 0.05).abs() < 1e-6);
        assert!((glyphs[0].y_offset_em() - 0.12).abs() < 1e-6);
        assert_eq!(glyphs[1].glyph.cell_width, 0);
        assert!(
            glyphs[1].x_offset_em().abs() < 1e-6,
            "pen after the mark's zero advance is 0"
        );
        assert!(glyphs[1].y_offset_em().abs() < 1e-6);
    }

    /// A wide cell with a mark spans two columns once; the mark adds none, and
    /// the cell after it starts at column 2.
    #[test]
    fn a_wide_cell_with_a_mark_spans_two_columns() {
        let glyphs = place(
            &[info(1, 0), info(2, 0), info(3, 4)],
            &[
                position(1000, 0, 0),
                position(0, 10, 0),
                position(600, 0, 0),
            ],
            "中\u{0301}b",
            &[2, 0, 1],
            10.0,
        );
        assert_eq!(glyphs[0].glyph.cell_width, 2);
        assert_eq!(glyphs[1].glyph.cell_width, 0);
        assert!((glyphs[2].glyph.x_px - 20.0).abs() < f32::EPSILON);
    }

    /// A ligature across plain cells still covers all of them.
    #[test]
    fn a_ligature_across_cells_still_covers_their_columns() {
        let glyphs = place(
            &[info(9, 0), info(3, 2)],
            &[position(1200, 0, 0), position(600, 0, 0)],
            "->a",
            &[1, 1, 1],
            10.0,
        );
        assert_eq!(glyphs[0].glyph.cell_width, 2);
        assert_eq!(glyphs[1].glyph.cell_width, 1);
        assert!((glyphs[1].glyph.x_px - 20.0).abs() < f32::EPSILON);
    }

    /// Rebasing converts the em offsets to pixels with the font size, keeps the
    /// cell grid position of the cell, and leaves a template glyph without
    /// offsets exactly where it was.
    #[test]
    fn rebasing_converts_em_offsets_to_pixels() {
        let run = TextRun {
            col_start: 3,
            ..text_run("e\u{0301}", &[1, 0])
        };
        let template = [
            TemplateGlyph::placed(glyph(1, 1, 0.0), 0.0, 0.0, None),
            TemplateGlyph::placed(glyph(2, 0, 0.0), 0.25, 0.5, Some(1)),
        ];
        let shaped = build_shaped_run_from_template(&run, &template, 10.0, 20.0);
        assert!((shaped.glyphs[0].x_px - 30.0).abs() < f32::EPSILON);
        assert!(shaped.glyphs[0].y_offset.abs() < f32::EPSILON);
        assert!(
            (shaped.glyphs[1].x_px - 35.0).abs() < f32::EPSILON,
            "30 + 0.25 * 20"
        );
        assert!(
            (shaped.glyphs[1].y_offset - 10.0).abs() < f32::EPSILON,
            "0.5 * 20"
        );
    }

    // -- confinement to the cell's columns --

    /// A ZWJ sequence the font does not fuse is three colour glyphs, each
    /// with a full-em advance: only the first is drawn, in the cell's two
    /// columns, and the cell after it keeps its own column.
    #[test]
    fn an_unfused_colour_sequence_draws_only_its_first_glyph_inside_the_cell() {
        let text = "a\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}b";
        let widths = [1, 2, 0, 0, 0, 0, 1];
        // Byte offsets: a=0, man=1, woman and girl share the man's cluster
        // when merged; b follows the 4+3+4+3+4 bytes of the sequence.
        let infos = [info(1, 0), info(2, 1), info(3, 1), info(4, 1), info(5, 19)];
        let positions = [
            position(600, 0, 0),
            position(1000, 0, 0),
            position(1000, 0, 0),
            position(1000, 0, 0),
            position(600, 0, 0),
        ];
        let glyphs = drawn(&infos, &positions, text, &widths, FaceId::Emoji);
        assert_eq!(glyphs.len(), 3, "a, the first emoji, b");
        assert_eq!(glyphs[1].glyph_id, 2);
        assert_eq!(glyphs[1].cell_width, 2);
        assert!((glyphs[1].x_px - 10.0).abs() < f32::EPSILON, "column 1");
        assert_eq!(glyphs[2].glyph_id, 5);
        assert!((glyphs[2].x_px - 30.0).abs() < f32::EPSILON, "column 3");
        // Nothing starts between the emoji and the next cell's column.
        let cell_end = glyphs[1].x_px + 20.0;
        assert!(glyphs[1..2].iter().all(|g| g.x_px < cell_end));
    }

    /// A further colour glyph is not drawn even when its pen position is
    /// inside the span: a colour glyph is fitted to a cell width and cannot
    /// be placed inside a cell.
    #[test]
    fn a_further_colour_glyph_is_dropped_even_when_it_starts_inside_the_cell() {
        let glyphs = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(100, 0, 0), position(100, 0, 0)],
            "\u{1F468}\u{200D}",
            &[2, 0],
            FaceId::Emoji,
        );
        assert_eq!(glyphs.len(), 1);
        assert_eq!(glyphs[0].cell_width, 2);
    }

    /// A ZWJ sequence the font fuses is one glyph and is unchanged.
    #[test]
    fn a_fused_colour_sequence_is_one_glyph_in_its_columns() {
        let glyphs = drawn(
            &[info(7, 0)],
            &[position(1000, 0, 0)],
            "\u{1F468}\u{200D}\u{1F4BB}",
            &[2, 0, 0],
            FaceId::Emoji,
        );
        assert_eq!(glyphs.len(), 1);
        assert_eq!(glyphs[0].cell_width, 2);
        assert!(glyphs[0].x_px.abs() < f32::EPSILON);
    }

    /// A mark whose pen position is inside the cell is drawn with its base:
    /// base advance 12px, mark offset -6px puts it at 6px of a 10px cell.
    #[test]
    fn a_mark_starting_inside_the_cell_is_drawn_with_its_base() {
        let glyphs = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(600, 0, 0), position(0, -300, 200)],
            "e\u{0301}",
            &[1, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(glyphs.len(), 2);
        assert!(
            (glyphs[1].x_px - 6.0).abs() < 1e-4,
            "(600 - 300)/1000 em at 20px"
        );
        assert!((glyphs[1].y_offset - 4.0).abs() < 1e-4);
    }

    /// A further glyph whose pen position is at or beyond the cell's right
    /// edge is not drawn: base advance 10px of a 10px cell leaves the next
    /// pen exactly on the edge.
    #[test]
    fn a_further_glyph_starting_at_or_past_the_right_edge_is_dropped() {
        let at_edge = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(500, 0, 0), position(500, 0, 0)],
            "a\u{0301}",
            &[1, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(at_edge.len(), 1, "pen 10px is the edge of a 10px cell");
        let past_edge = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(1000, 0, 0), position(500, 0, 0)],
            "a\u{0301}",
            &[1, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(past_edge.len(), 1);
        let inside = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(499, 0, 0), position(500, 0, 0)],
            "a\u{0301}",
            &[1, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(inside.len(), 2, "pen just inside the edge is drawn");
    }

    /// The span is the cell's columns: a wide cell admits a glyph starting
    /// in its second column.
    #[test]
    fn a_wide_cell_admits_a_further_glyph_in_its_second_column() {
        let glyphs = drawn(
            &[info(1, 0), info(2, 0)],
            &[position(750, 0, 0), position(0, 0, 0)],
            "\u{4E2D}\u{0301}",
            &[2, 0],
            FaceId::PrimaryRegular,
        );
        assert_eq!(glyphs.len(), 2, "pen 15px of a 20px cell");
    }
}

/// The paths glyph placement and rebasing take, and the buffers they share:
/// each shortcut must give exactly what the general computation gives.
#[cfg(test)]
mod placement_paths_tests {
    use super::super::{ShapingCache, run_units_per_em, segment_line, shape_run_canonical};
    use super::*;
    use crate::gui::font_manager::{FontManager, GlyphStyle};
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::shaping::{VisibleContent, VisibleRowKeys};
    use crate::gui::test_support::{natural_widths, test_font_manager, text_run};

    fn bold_attributes() -> freminal_common::buffer_states::text_attributes::TextAttributes {
        let mut attributes =
            freminal_common::buffer_states::text_attributes::TextAttributes::default();
        attributes.set_font_weight(freminal_common::buffer_states::fonts::FontWeight::Bold);
        attributes
    }
    use freminal_common::buffer_states::{
        cluster_table::ClusterTable,
        fonts::{FontDecorationFlags, FontWeight},
        format_tag::FormatTag,
        tchar::TChar,
    };

    /// Every field of two placed glyphs, bit for bit where they are floats.
    fn assert_same_template(actual: &[TemplateGlyph], expected: &[TemplateGlyph], ctx: &str) {
        assert_eq!(actual.len(), expected.len(), "{ctx}: glyph count");
        for (i, (a, e)) in actual.iter().zip(expected).enumerate() {
            let ctx = format!("{ctx}: glyph {i}");
            assert_eq!(a.glyph.glyph_id, e.glyph.glyph_id, "{ctx}: glyph id");
            assert_eq!(
                a.glyph.x_px.to_bits(),
                e.glyph.x_px.to_bits(),
                "{ctx}: x_px"
            );
            assert_eq!(
                a.glyph.y_offset.to_bits(),
                e.glyph.y_offset.to_bits(),
                "{ctx}: y_offset"
            );
            assert_eq!(a.glyph.face_id, e.glyph.face_id, "{ctx}: face");
            assert_eq!(a.glyph.is_color, e.glyph.is_color, "{ctx}: colour");
            assert_eq!(a.glyph.cell_width, e.glyph.cell_width, "{ctx}: cell width");
            assert_eq!(a.glyph.source_char, e.glyph.source_char, "{ctx}: source");
            assert_eq!(
                a.x_offset_em().to_bits(),
                e.x_offset_em().to_bits(),
                "{ctx}: x em"
            );
            assert_eq!(
                a.y_offset_em().to_bits(),
                e.y_offset_em().to_bits(),
                "{ctx}: y em"
            );
            assert_eq!(
                a.confined_to_columns(),
                e.confined_to_columns(),
                "{ctx}: confinement"
            );
        }
    }

    /// One column per code point, two for the wide ones in `wide`.
    fn widths_for(text: &str, wide: &str) -> Vec<usize> {
        text.chars()
            .map(|c| if wide.contains(c) { 2 } else { 1 })
            .collect()
    }

    /// A run placed by the dispatcher, by cell, and (when it applies)
    /// cell-per-code-point.
    type PlacedThreeWays = (
        Vec<TemplateGlyph>,
        Vec<TemplateGlyph>,
        Option<Vec<TemplateGlyph>>,
    );

    /// Shape `run` with the real font and place it three ways: through the
    /// dispatcher, by cell, and (when every cell is one code point) the
    /// single-code-point way. Returns `(dispatched, by_cell, single)`.
    fn placed_three_ways(
        fm: &FontManager,
        run: &TextRun,
        ligatures: LigatureShaping,
    ) -> PlacedThreeWays {
        let output = fm
            .shape_cached(run.face_id, ligatures, &run.text)
            .expect("the primary face shapes");
        let shaped = ShaperOutput {
            infos: output.glyph_infos(),
            positions: output.glyph_positions(),
            units_per_em: run_units_per_em(run, fm),
        };
        let mut scratch = GlyphScratch::default();
        scratch.fill(&run.text, &run.char_widths);
        let dispatched = build_shaped_glyphs(
            &shaped,
            &run.char_widths,
            0,
            run.face_id,
            false,
            1.0,
            &scratch,
        );
        let by_cell = place_glyphs_by_cell(
            &shaped,
            &run.char_widths,
            0,
            run.face_id,
            false,
            1.0,
            &scratch,
        );
        let single = place_single_code_point_cells(
            &shaped,
            &run.char_widths,
            0,
            run.face_id,
            false,
            1.0,
            &scratch,
        );
        (dispatched, by_cell, single)
    }

    /// Lines of one code point per cell: the single-code-point placement
    /// gives exactly the by-cell glyphs, with ligatures on and off, for
    /// narrow, wide and box-drawing cells.
    #[test]
    fn single_code_point_placement_matches_the_general_placement() {
        let fm = test_font_manager();
        let cases = [
            ("plain ASCII", "hello world 0123", ""),
            ("operators", "a -> b == c != d => e <= f :: g // h", ""),
            (
                "box drawing",
                "\u{250C}\u{2500}\u{2500}\u{2510} \u{2502}x\u{2502} \u{2514}\u{2500}\u{2518}",
                "",
            ),
            ("blocks", "\u{2588}\u{2593}\u{2592}\u{2591} ok", ""),
            (
                "wide cells",
                "ab \u{65E5}\u{672C}\u{8A9E} cd",
                "\u{65E5}\u{672C}\u{8A9E}",
            ),
        ];
        let mut saw_box_source = false;
        let mut operator_ids: Vec<Vec<u16>> = Vec::new();
        for (name, text, wide) in cases {
            let widths = widths_for(text, wide);
            for ligatures in [LigatureShaping::Disabled, LigatureShaping::Enabled] {
                let ctx = format!("{name}, {ligatures:?}");
                let run = text_run(text, &widths);
                let (dispatched, by_cell, single) = placed_three_ways(&fm, &run, ligatures);
                let single =
                    single.unwrap_or_else(|| panic!("{ctx}: single-code-point placement declined"));
                assert_same_template(&single, &by_cell, &ctx);
                assert_same_template(&dispatched, &by_cell, &ctx);
                saw_box_source |= single
                    .iter()
                    .any(|g| matches!(g.glyph.source_char, '\u{2500}'..='\u{259F}'));
                if name == "operators" {
                    operator_ids.push(single.iter().map(|g| g.glyph.glyph_id).collect());
                }
            }
        }
        assert!(saw_box_source, "the box-drawing source char must survive");
        // The bundled font forms its ligatures by substituting glyph ids (not
        // by merging glyphs), so the two modes must differ in ids for the
        // ligature mode to have been exercised at all.
        assert_eq!(operator_ids.len(), 2);
        assert_ne!(
            operator_ids[0], operator_ids[1],
            "ligatures changed nothing"
        );
    }

    /// The Thai fixture face: it is not installed on every host, so the line
    /// below reaches a multi-glyph cell through it on all of them.
    const NOTO_SANS_THAI: &[u8] =
        include_bytes!("../../../tests/data/fonts/NotoSansThai/NotoSansThai-Subset.ttf");

    /// Every run of `runs` placed by [`place_glyphs_by_cell`], whichever
    /// placement the dispatcher would pick for it, and rebased: the reference
    /// a line shaped through the dispatcher must equal glyph for glyph.
    fn runs_placed_by_cell(
        fm: &FontManager,
        runs: &[TextRun],
        ligatures: LigatureShaping,
        cell_width: f32,
    ) -> Vec<ShapedRun> {
        runs.iter()
            .map(|run| {
                let output = fm
                    .shape_cached(run.face_id, ligatures, &run.text)
                    .expect("the face shapes");
                let shaped = ShaperOutput {
                    infos: output.glyph_infos(),
                    positions: output.glyph_positions(),
                    units_per_em: run_units_per_em(run, fm),
                };
                let mut scratch = GlyphScratch::default();
                scratch.fill(&run.text, &run.char_widths);
                let template = place_glyphs_by_cell(
                    &shaped,
                    &run.char_widths,
                    0,
                    run.face_id,
                    run.face_id == FaceId::Emoji,
                    1.0,
                    &scratch,
                );
                build_shaped_run_from_template(run, &template, cell_width, fm.rasterization_ppem())
            })
            .collect()
    }

    /// Whether the dispatcher places `run` cell-per-code-point.
    fn takes_the_single_code_point_path(
        fm: &FontManager,
        run: &TextRun,
        ligatures: LigatureShaping,
    ) -> bool {
        let output = fm
            .shape_cached(run.face_id, ligatures, &run.text)
            .expect("the face shapes");
        let shaped = ShaperOutput {
            infos: output.glyph_infos(),
            positions: output.glyph_positions(),
            units_per_em: 1.0,
        };
        let mut scratch = GlyphScratch::default();
        scratch.fill(&run.text, &run.char_widths);
        !run.char_widths.contains(&0)
            && place_single_code_point_cells(
                &shaped,
                &run.char_widths,
                0,
                run.face_id,
                false,
                1.0,
                &scratch,
            )
            .is_some()
    }

    /// Assert `actual` places every glyph of every run exactly as `expected`
    /// does, bit for bit.
    fn assert_runs_match(actual: &[ShapedRun], expected: &[ShapedRun], ligatures: LigatureShaping) {
        assert_eq!(actual.len(), expected.len(), "{ligatures:?}: runs");
        for (r, (a, e)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(a.col_start, e.col_start, "{ligatures:?}: run {r} column");
            assert_eq!(a.glyphs.len(), e.glyphs.len(), "{ligatures:?}: run {r}");
            for (i, (ag, eg)) in a.glyphs.iter().zip(&e.glyphs).enumerate() {
                let ctx = format!("{ligatures:?}: run {r} glyph {i}");
                assert_eq!(ag.glyph_id, eg.glyph_id, "{ctx}: id");
                assert_eq!(ag.x_px.to_bits(), eg.x_px.to_bits(), "{ctx}: x");
                assert_eq!(
                    ag.y_offset.to_bits(),
                    eg.y_offset.to_bits(),
                    "{ctx}: y offset"
                );
                assert_eq!(ag.face_id, eg.face_id, "{ctx}: face");
                assert_eq!(ag.is_color, eg.is_color, "{ctx}: colour");
                assert_eq!(ag.cell_width, eg.cell_width, "{ctx}: columns");
                assert_eq!(ag.source_char, eg.source_char, "{ctx}: source");
            }
        }
    }

    /// One line through `ShapingCache::shape_visible` in which some runs take
    /// the single-code-point placement (ASCII and box drawing in the primary
    /// face) and others the general one (a Thai cell in the fixture face, an
    /// acute on a Latin base): the result is glyph for glyph what placing
    /// every run by cell gives.
    #[test]
    fn a_line_mixing_both_placements_matches_placing_every_run_by_cell() {
        let mut fm = test_font_manager();
        let style = GlyphStyle::from_format(&FontWeight::Normal, FontDecorationFlags::empty());
        fm.register_test_face(NOTO_SANS_THAI, &['\u{0E01}'], style)
            .expect("the fixture font parses");
        let cell_w = fm.cell_width().approx_as::<f32>().unwrap();

        let mut table = ClusterTable::new();
        let cells = [
            "a",
            " ",
            "-",
            ">",
            " ",
            "b",
            " ",
            "\u{0E01}\u{0E34}",
            " ",
            "c",
            " ",
            "=",
            "=",
            " ",
            "d",
            " ",
            "e\u{0301}",
            " ",
            "x", // the format changes after this cell
            "\u{2500}",
            "\u{2502}",
            " ",
            "e",
            "n",
            "d",
        ];
        let chars: Vec<TChar> = cells
            .iter()
            .map(|cell| TChar::from_cluster(cell, &mut table))
            .collect();
        let widths = natural_widths(&chars);
        let split = cells.iter().position(|c| *c == "\u{2500}").unwrap();
        let tags = vec![
            FormatTag {
                start: 0,
                end: split,
                ..FormatTag::default()
            },
            FormatTag {
                start: split,
                end: chars.len(),
                attributes: bold_attributes(),
                ..FormatTag::default()
            },
        ];

        for ligatures in [LigatureShaping::Disabled, LigatureShaping::Enabled] {
            let runs = segment_line(&chars, &widths, &tags, &table, 0, 80, &mut fm);
            let fast = runs
                .iter()
                .filter(|run| takes_the_single_code_point_path(&fm, run, ligatures))
                .count();
            let general = runs.len() - fast;
            assert!(fast >= 2, "{ligatures:?}: {fast} runs on the fast path");
            assert!(
                general >= 2,
                "{ligatures:?}: {general} runs on the general path"
            );

            let actual = ShapingCache::new()
                .shape_visible(
                    &VisibleContent {
                        chars: &chars,
                        widths: &widths,
                        tags: &tags,
                        clusters: &table,
                        term_width: 80,
                        line_widths: &[],
                        row_keys: VisibleRowKeys::none(),
                    },
                    &mut fm,
                    cell_w,
                    ligatures,
                )
                .remove(0);
            let expected = runs_placed_by_cell(&fm, &runs, ligatures, cell_w);

            assert_runs_match(&actual.runs, &expected, ligatures);
        }
    }

    /// A run with a width-0 entry is never placed cell-per-code-point, even
    /// when the shaper gives the mark its own cluster: the mark joins its
    /// base's cell (origin at the base, no columns of its own).
    #[test]
    fn a_run_with_a_zero_width_entry_is_placed_by_cell() {
        let info = |glyph_id: u32, cluster: u32| {
            let mut info = harfrust::GlyphInfo::default();
            info.glyph_id = glyph_id;
            info.cluster = cluster;
            info
        };
        // `e` (byte 0) then U+0301 (byte 1), as two glyphs with their own
        // clusters.
        let infos = [info(10, 0), info(11, 1)];
        let shaped = ShaperOutput {
            infos: &infos,
            positions: &[],
            units_per_em: 1000.0,
        };
        let widths = [1, 0];
        let mut scratch = GlyphScratch::default();
        scratch.fill("e\u{0301}", &widths);
        let dispatched = build_shaped_glyphs(
            &shaped,
            &widths,
            0,
            FaceId::PrimaryRegular,
            false,
            1.0,
            &scratch,
        );
        assert_eq!(dispatched.len(), 2);
        assert!(
            dispatched[1].glyph.x_px.abs() < f32::EPSILON,
            "at the base's origin"
        );
        assert_eq!(dispatched[1].glyph.cell_width, 0, "no columns of its own");
        assert_eq!(dispatched[1].confined_to_columns(), Some(1));
    }

    /// One code point that the shaper turned into two glyphs is not a
    /// single-code-point run: the fast placement declines and the dispatcher
    /// returns the by-cell glyphs (the second glyph shares the first's cell).
    #[test]
    fn a_code_point_split_into_two_glyphs_is_left_to_the_general_placement() {
        let info = |glyph_id: u32, cluster: u32| {
            let mut info = harfrust::GlyphInfo::default();
            info.glyph_id = glyph_id;
            info.cluster = cluster;
            info
        };
        let infos = [info(10, 0), info(11, 0), info(12, 1)];
        let shaped = ShaperOutput {
            infos: &infos,
            positions: &[],
            units_per_em: 1000.0,
        };
        let widths = [1, 1];
        let mut scratch = GlyphScratch::default();
        scratch.fill("ab", &widths);
        assert!(
            place_single_code_point_cells(
                &shaped,
                &widths,
                0,
                FaceId::PrimaryRegular,
                false,
                1.0,
                &scratch
            )
            .is_none()
        );
        let dispatched = build_shaped_glyphs(
            &shaped,
            &widths,
            0,
            FaceId::PrimaryRegular,
            false,
            1.0,
            &scratch,
        );
        let by_cell = place_glyphs_by_cell(
            &shaped,
            &widths,
            0,
            FaceId::PrimaryRegular,
            false,
            1.0,
            &scratch,
        );
        assert_same_template(&dispatched, &by_cell, "split code point");
        assert_eq!(dispatched.len(), 3);
        assert_eq!(
            dispatched[1].glyph.cell_width, 0,
            "the second glyph is a further glyph"
        );
    }

    /// The scratch holds one run's lookups at a time: filling it for a short
    /// run after a long one leaves exactly the short run's, with the capacity
    /// of the long one kept.
    #[test]
    fn the_scratch_is_overwritten_per_run_and_keeps_its_capacity() {
        let mut reused = GlyphScratch::default();
        reused.fill("long run of text \u{65E5}\u{672C} with width", &[1; 31]);
        let grown = reused.byte_to_char.capacity();
        reused.fill("hi", &[1, 1]);

        let mut fresh = GlyphScratch::default();
        fresh.fill("hi", &[1, 1]);
        assert_eq!(reused.byte_to_char, fresh.byte_to_char);
        assert_eq!(reused.cum_cols, fresh.cum_cols);
        assert_eq!(reused.run_chars, fresh.run_chars);
        assert!(reused.byte_to_char.capacity() >= grown, "capacity is kept");
    }

    /// Shaping through a `ShapingCache` (one scratch across runs) gives the
    /// same glyphs as shaping each run with a scratch of its own.
    #[test]
    fn runs_through_one_scratch_match_runs_through_fresh_ones() {
        let fm = test_font_manager();
        let runs = [
            text_run("a -> b == c", &[1; 11]),
            text_run("e\u{0301}x", &[1, 0, 1]),
            text_run("hi", &[1, 1]),
            text_run("\u{250C}\u{2500}\u{2510}", &[1, 1, 1]),
        ];
        let mut shared = GlyphScratch::default();
        for run in &runs {
            let with_shared = shape_run_canonical(run, &fm, LigatureShaping::Enabled, &mut shared);
            let with_fresh = shape_run_canonical(
                run,
                &fm,
                LigatureShaping::Enabled,
                &mut GlyphScratch::default(),
            );
            assert_same_template(&with_shared, &with_fresh, &run.text);
        }
    }

    /// A template glyph is the glyph and one pointer: the offsets and the
    /// confinement of a glyph that shares its cell are behind it, so a glyph
    /// alone in its cell (nearly all of them) does not carry them. Rebasing
    /// reads the whole template on every run-cache hit.
    #[test]
    fn template_glyph_is_the_glyph_plus_one_pointer() {
        assert_eq!(
            core::mem::size_of::<TemplateGlyph>(),
            core::mem::size_of::<ShapedGlyph>() + core::mem::size_of::<usize>(),
            "the glyph and a thin optional pointer"
        );
        assert!(
            core::mem::size_of::<TemplateGlyph>() <= 48,
            "TemplateGlyph is {} bytes",
            core::mem::size_of::<TemplateGlyph>()
        );
        // The empty slot costs nothing, and a glyph alone in its cell has none.
        assert_eq!(
            core::mem::size_of::<Option<Box<CellPlacement>>>(),
            core::mem::size_of::<usize>()
        );
        let alone = TemplateGlyph::placed(
            ShapedGlyph {
                glyph_id: 1,
                x_px: 0.0,
                y_offset: 0.0,
                face_id: FaceId::PrimaryRegular,
                is_color: false,
                cell_width: 1,
                source_char: 'a',
                characters: GlyphCharacters::One,
            },
            0.0,
            0.0,
            None,
        );
        assert!(
            alone.placement.is_none(),
            "all-default placement is not stored"
        );
    }

    // -- rebasing --

    /// The reference rebase: the filtered-iterator form the vector-sized one
    /// replaced.
    fn rebase_with_filter(
        template: &[TemplateGlyph],
        col_start: usize,
        cell_width: f32,
        pixels_per_em: f32,
    ) -> Vec<ShapedGlyph> {
        let col_start_f: f32 = col_start.approx_as::<f32>().unwrap_or(0.0);
        template
            .iter()
            .filter(|g| {
                g.confined_to_columns().is_none_or(|columns| {
                    let span_px = columns.approx_as::<f32>().unwrap_or(0.0) * cell_width;
                    g.x_offset_em() * pixels_per_em < span_px
                })
            })
            .map(|g| ShapedGlyph {
                x_px: g
                    .x_offset_em()
                    .mul_add(pixels_per_em, (g.glyph.x_px + col_start_f) * cell_width),
                y_offset: g.y_offset_em() * pixels_per_em,
                ..g.glyph.clone()
            })
            .collect()
    }

    fn template_glyph(x_px: f32, x_em: f32, y_em: f32, confined: Option<usize>) -> TemplateGlyph {
        TemplateGlyph::placed(
            ShapedGlyph {
                glyph_id: 5,
                x_px,
                y_offset: 0.0,
                face_id: FaceId::PrimaryRegular,
                is_color: false,
                cell_width: usize::from(confined.is_none()),
                source_char: '\0',
                characters: GlyphCharacters::One,
            },
            x_em,
            y_em,
            confined,
        )
    }

    /// Skipping the fused multiply-add for a zero offset gives the same
    /// float bits as doing it, for every grid position and font size tried;
    /// a nonzero offset still takes it.
    #[test]
    fn rebased_x_skips_the_fused_multiply_add_only_when_the_offset_is_zero() {
        let ppems = [1.0_f32, 8.0, 13.0, 16.5, 20.0, 31.25, 96.0, 1000.5];
        let widths = [0.5_f32, 1.0, 7.0, 8.4, 9.0, 10.0, 12.375, 33.0];
        let cols = [0.0_f32, 1.0, 2.0, 7.0, 40.0, 79.0, 199.0];
        let xs = [0.0_f32, 1.0, 2.0, 3.0, 17.0, 120.0];
        for ppem in ppems {
            for cell_width in widths {
                for col_start in cols {
                    for x_px in xs {
                        for zero in [0.0_f32, -0.0] {
                            let g = template_glyph(x_px, zero, 0.0, None);
                            let on_grid = (x_px + col_start) * cell_width;
                            assert_eq!(
                                rebased_x(&g, col_start, cell_width, ppem).to_bits(),
                                zero.mul_add(ppem, on_grid).to_bits(),
                                "zero offset {zero:?}, ppem {ppem}, width {cell_width}, col {col_start}, x {x_px}"
                            );
                        }
                        let g = template_glyph(x_px, 0.125, 0.0, Some(2));
                        let on_grid = (x_px + col_start) * cell_width;
                        assert_eq!(
                            rebased_x(&g, col_start, cell_width, ppem).to_bits(),
                            0.125_f32.mul_add(ppem, on_grid).to_bits(),
                            "nonzero offset keeps the fused result"
                        );
                    }
                }
            }
        }
    }

    /// The vector-sized rebase gives exactly the glyphs the filtered form
    /// gave, for a template with kept and dropped confined glyphs and
    /// offsets of both kinds.
    #[test]
    fn rebase_matches_the_filtered_form() {
        let template = vec![
            template_glyph(0.0, 0.0, 0.0, None),
            template_glyph(0.0, 0.2, 0.1, Some(1)),
            template_glyph(0.0, 1.4, 0.0, Some(1)),
            template_glyph(1.0, 0.0, 0.0, None),
            template_glyph(1.0, f32::NAN, 0.0, Some(2)),
            template_glyph(2.0, 0.0, 0.3, Some(2)),
        ];
        let mut run = text_run("abcdef", &[1; 6]);
        run.col_start = 7;
        for (cell_width, ppem) in [(10.0_f32, 20.0_f32), (8.4, 16.0), (1.0, 1.0)] {
            let actual = build_shaped_run_from_template(&run, &template, cell_width, ppem).glyphs;
            let expected = rebase_with_filter(&template, 7, cell_width, ppem);
            assert_eq!(actual.len(), expected.len(), "kept glyph count");
            for (a, e) in actual.iter().zip(&expected) {
                assert_eq!(a.glyph_id, e.glyph_id);
                assert_eq!(a.x_px.to_bits(), e.x_px.to_bits());
                assert_eq!(a.y_offset.to_bits(), e.y_offset.to_bits());
                assert_eq!(a.cell_width, e.cell_width);
            }
        }
    }

    /// Rebasing a template with nothing dropped never reallocates: into a
    /// vector sized for the whole template the glyphs go without moving the
    /// buffer (a `Vec` only reallocates when it must grow), and the entry
    /// point sizes its vector for the whole template.
    #[test]
    fn rebase_does_not_reallocate_a_vector_sized_for_the_template() {
        let template: Vec<TemplateGlyph> = (0..9_u8)
            .map(|i| template_glyph(f32::from(i), 0.0, 0.0, None))
            .collect();

        let mut glyphs = Vec::with_capacity(template.len());
        let buffer = glyphs.as_ptr();
        let capacity = glyphs.capacity();
        rebase_into(&mut glyphs, &template, 0, 10.0, 20.0);
        assert_eq!(glyphs.len(), 9);
        assert_eq!(glyphs.as_ptr(), buffer, "the buffer did not move");
        assert_eq!(glyphs.capacity(), capacity, "the capacity did not change");

        let run = text_run("abcdefghi", &[1; 9]);
        let built = build_shaped_run_from_template(&run, &template, 10.0, 20.0).glyphs;
        assert_eq!(built.len(), 9);
        assert!(built.capacity() >= 9, "sized for the whole template");
    }
}
