// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Text sizing blocks in the shaping pipeline.
//!
//! A block is cells the terminal drew at a multiple of the base font size.
//! Its text is shaped as runs of its own (never merged with the text
//! around it; one per font face the text needs, which share the block's one
//! frame), the runs carry the block's sizing, and the glyphs are placed
//! and sized for that sizing: positions follow the exact factor
//! `s × n / d`, and the rasterisation size is that factor times the base size
//! rounded to a whole pixel size (see [`scaled_size_px`]).
//!
//! Every row a block covers gets a run for its slice, built from the span's
//! text: a lower row's own cell holds only a space, but the span carries the
//! block text. The runs of one block's rows differ only in `dy`, which is not
//! part of the run cache key, so the first row shapes the text and the rest
//! are cache hits that clone the template. A renderer draws a row's slice by
//! shifting the glyphs up by `dy` cell heights and clipping to that row.

use conv2::{ApproxFrom, RoundToNearest};

use freminal_common::buffer_states::{
    cluster_table::{ClusterLookup, ClusterTable},
    format_tag::FormatTag,
    multicell_span::MulticellSpan,
    tchar::TChar,
    text_sizing::TextSizing,
    unicode_cells::{CodepointWidth, Segmenter, codepoint_width},
};

use super::placement::{TemplateGlyph, build_shaped_run_from_template};
use super::{ShapedGlyph, ShapedRun, TagCursor, TextRun, segment_line};
use crate::gui::font_manager::{FaceId, FontManager, GlyphStyle};

/// Where one row's slice of a block sits, and how the block is sized.
///
/// Carried by the [`TextRun`] a block row's text becomes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockPlacement {
    /// The block's sizing.
    pub sizing: TextSizing,
    /// The columns the block covers on this row: the scale times the width.
    pub columns: u8,
    /// Which row of the block this is, counted from the block's top row.
    pub dy: u8,
    /// The width, in unscaled columns, of the block's text before this run's:
    /// a block's text is one run per font face it needs, and each run's
    /// glyphs start where the text before it ends.
    pub offset_columns: usize,
    /// The width, in unscaled columns, of the block's text after this run's.
    /// `0` for the run that ends the text, which is the run that owns the
    /// block's cells for backgrounds and decorations.
    pub trailing_columns: usize,
}

/// The sizing a shaped block run carries for the renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShapedBlock {
    /// Where the row sits in the block, and how the block is sized.
    pub placement: BlockPlacement,
    /// The size to rasterise the run's glyphs at, in whole pixels: the base
    /// size scaled by the block's sizing ([`scaled_size_px`]). Pass it as
    /// `GlyphKey::size_px`.
    pub size_px: u16,
    /// The width of the whole block's text at the block's own scale, in
    /// unscaled columns: the sum of the widths of the cells the segmenter
    /// splits it into (see `cell_char_widths`), across every run the text
    /// is split into. Text whose width at the block's fraction exceeds the
    /// block's `columns / scale` does not fit and is shrunk by the renderer.
    pub natural_columns: usize,
}

/// The factor a block's glyph positions and size follow: `s × n / d`, with
/// the fraction only when it is a proper one (`n < d`).
///
/// Evaluated left to right in `f32`, the order [`scaled_size_px`] uses.
#[must_use]
pub fn scale_factor(sizing: TextSizing) -> f32 {
    let (numerator, denominator) = fraction_terms(sizing);
    f32::from(sizing.scale.get()) * numerator / denominator
}

/// The numerator and denominator of the sizing's fraction as `f32`, or
/// `(1, 1)` when it has none or it is not a proper fraction (`n < d` fails).
fn fraction_terms(sizing: TextSizing) -> (f32, f32) {
    match sizing.fractional {
        Some(fraction) if fraction.numerator() < fraction.denominator() => (
            f32::from(fraction.numerator()),
            f32::from(fraction.denominator()),
        ),
        _ => (1.0, 1.0),
    }
}

/// The pixel size to rasterise a block's glyphs at.
///
/// `max(1, round(base_ppem × s × n / d))`, where `s` is the integer scale and
/// `n / d` applies only when it is a proper fraction (`n < d`, as the
/// protocol says). The product is evaluated left to right in `f32` and
/// rounded to the nearest whole pixel, halves up (the value is positive), the
/// rounding the unscaled path uses for the base size, so a block at `s = 1`
/// with no fraction rasterises at exactly the size ordinary text does.
/// A value past `u16::MAX` saturates; a non-finite or tiny one becomes 1.
#[must_use]
pub fn scaled_size_px(base_ppem: f32, sizing: TextSizing) -> u16 {
    let (numerator, denominator) = fraction_terms(sizing);
    let scaled = base_ppem * f32::from(sizing.scale.get()) * numerator / denominator;
    // `f32::max` returns the other operand for NaN, so a NaN also becomes 1.
    <u16 as ApproxFrom<f32, RoundToNearest>>::approx_from(scaled.max(1.0)).unwrap_or(u16::MAX)
}

/// One line of a visible window, as the segmenter reads it.
pub(super) struct LineCells<'a, C: ClusterLookup> {
    /// The line's characters.
    pub chars: &'a [TChar],
    /// The column span of each entry of `chars`.
    pub widths: &'a [u8],
    /// The window's format tags.
    pub tags: &'a [FormatTag],
    /// Resolves the cluster ids `chars` refers to.
    pub clusters: &'a C,
    /// The position of the line's first character in the window's flat
    /// arrays, which is how a tag is found for it.
    pub global_offset: usize,
}

/// The runs of a line that holds text sizing blocks: ordinary runs between
/// the blocks, and one run per block slice.
///
/// `blocks` are the line's slices in column order. Each slice's `col` names
/// the cell holding the block (a block row is one entry of `cells.chars`,
/// with the block's column count as its width). A slice that does not start
/// at a cell boundary of this line is skipped: the line and the spans then
/// describe different windows, and the cell stays ordinary text.
///
/// Marked cold: a window with blocks is the exception, and the hint keeps the
/// optimiser from weighing this call against the ordinary per-cell loop it
/// sits beside in `shape_visible` (without it that loop stops inlining its
/// per-cell helpers).
#[cold]
#[inline(never)]
pub(super) fn segment_line_with_blocks<C: ClusterLookup>(
    cells: &LineCells<'_, C>,
    term_width: usize,
    font_manager: &mut FontManager,
    blocks: &[MulticellSpan],
) -> Vec<TextRun> {
    let span_at = |i: usize| cells.widths.get(i).copied().map_or(1, usize::from);
    let mut runs = Vec::new();
    let mut piece_start = 0;
    let mut piece_col = 0;
    let mut index = 0;
    let mut col = 0;

    for block in blocks {
        while index < cells.chars.len() && col < block.col {
            col += span_at(index);
            index += 1;
        }
        if index >= cells.chars.len() || col != block.col {
            continue;
        }
        push_piece(
            &mut runs,
            cells,
            piece_start..index,
            piece_col,
            term_width,
            font_manager,
        );
        let position = cells.global_offset + index;
        let tag = TagCursor::seek(cells.tags, position).tag_at(position);
        runs.extend(block_runs(block, tag, cells.clusters, font_manager));
        col += span_at(index);
        index += 1;
        piece_start = index;
        piece_col = col;
    }
    push_piece(
        &mut runs,
        cells,
        piece_start..cells.chars.len(),
        piece_col,
        term_width,
        font_manager,
    );
    runs
}

/// Segment the ordinary cells `range` of a line into runs and append them,
/// moved to the column `start_col` the range starts at.
fn push_piece<C: ClusterLookup>(
    runs: &mut Vec<TextRun>,
    cells: &LineCells<'_, C>,
    range: std::ops::Range<usize>,
    start_col: usize,
    term_width: usize,
    font_manager: &mut FontManager,
) {
    let (Some(chars), Some(widths)) = (
        cells.chars.get(range.clone()),
        cells.widths.get(range.clone()),
    ) else {
        return;
    };
    if chars.is_empty() {
        return;
    }
    let piece = segment_line(
        chars,
        widths,
        cells.tags,
        cells.clusters,
        cells.global_offset + range.start,
        term_width,
        font_manager,
    );
    runs.extend(piece.into_iter().map(|mut run| {
        run.col_start += start_col;
        run
    }));
}

/// The runs for one row's slice of a block: the block's text, formatted by the
/// tag of the cell that holds it, one run for each stretch of cells that
/// resolve to the same font face (the face of a cell's first code point), as
/// ordinary rows split theirs. Together they are the block's one frame: every
/// run names its place in the text's width in its [`BlockPlacement`].
fn block_runs(
    block: &MulticellSpan,
    tag: &FormatTag,
    clusters: &impl ClusterLookup,
    font_manager: &mut FontManager,
) -> Vec<TextRun> {
    let text = std::str::from_utf8(block.text.as_bytes_with(clusters))
        .ok()
        .filter(|text| !text.is_empty())
        .unwrap_or("\u{FFFD}");
    let widths = cell_char_widths(text, block.sizing);
    let style =
        GlyphStyle::from_format(&tag.attributes.font_weight(), tag.attributes.decorations());
    let total: usize = widths.iter().sum();

    // The cells (a width then the zero widths after it) as char ranges, with
    // the face of each, joined while the face stays the same.
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut stretches: Vec<(FaceId, usize, usize)> = Vec::new();
    let mut cell_start = 0;
    while cell_start < chars.len() {
        let mut cell_end = cell_start + 1;
        while widths.get(cell_end) == Some(&0) {
            cell_end += 1;
        }
        let face = font_manager.resolve_glyph(chars[cell_start].1, style).0;
        match stretches.last_mut() {
            Some((last, _, end)) if *last == face => *end = cell_end,
            _ => stretches.push((face, cell_start, cell_end)),
        }
        cell_start = cell_end;
    }

    let mut offset = 0;
    stretches
        .into_iter()
        .map(|(face_id, start, end)| {
            let begin_byte = chars[start].0;
            let end_byte = chars.get(end).map_or(text.len(), |(byte, _)| *byte);
            let char_widths = widths[start..end].to_vec();
            let width: usize = char_widths.iter().sum();
            let run = TextRun {
                col_start: block.col,
                col_count: usize::from(block.columns),
                face_id,
                style,
                font_weight: tag.attributes.font_weight(),
                font_decorations: tag.attributes.decorations(),
                colors: tag.colors,
                url: tag.url.clone(),
                text: text[begin_byte..end_byte].to_owned(),
                char_widths,
                blink: tag.attributes.blink(),
                concealment: tag.attributes.concealment(),
                block: Some(BlockPlacement {
                    sizing: block.sizing,
                    columns: block.columns,
                    dy: block.dy,
                    offset_columns: offset,
                    trailing_columns: total - offset - width,
                }),
            };
            offset += width;
            run
        })
        .collect()
}

/// Rebase a block run's template to the block's size and position.
///
/// Glyph offsets from the block's origin follow the exact factor
/// `s × n / d`; the origin itself stays at the block's own column on the
/// unscaled grid. The font's em-relative offsets (a mark over its base) use
/// the scaled size. The result carries a [`ShapedBlock`] so the renderer can
/// rasterise at [`ShapedBlock::size_px`].
pub(super) fn shaped_block_run(
    run: &TextRun,
    block: BlockPlacement,
    template: &[TemplateGlyph],
    cell_width: f32,
    base_ppem: f32,
) -> ShapedRun {
    let factor = scale_factor(block.sizing);
    let mut shaped =
        build_shaped_run_from_template(run, template, cell_width * factor, base_ppem * factor);
    // The rebase multiplied the run's start column by the scaled cell width
    // too; the block's origin is on the unscaled grid.
    // A run that follows others in the block starts where their text ends.
    let origin_shift = (f32::approx_from(block.offset_columns).unwrap_or(0.0) * cell_width)
        .mul_add(
            factor,
            f32::approx_from(run.col_start).unwrap_or(0.0) * cell_width * (1.0 - factor),
        );
    for glyph in &mut shaped.glyphs {
        glyph.x_px += origin_shift;
    }
    let natural =
        block.offset_columns + run.char_widths.iter().sum::<usize>() + block.trailing_columns;
    // Only the glyphs that reach a pixel are kept, so a long text is not
    // carried into every frame's drawing, nor rasterised, glyph by glyph.
    let pixels_per_cell = cell_width * factor * fit_shrink(natural, block.columns, block.sizing);
    retain_visible_glyphs(&mut shaped.glyphs, pixels_per_cell);
    shaped.block = Some(ShapedBlock {
        placement: block,
        size_px: scaled_size_px(base_ppem, block.sizing),
        natural_columns: natural,
    });
    shaped
}

/// The most glyphs that attach to one drawn glyph (marks over a base) a block
/// slice keeps. Text from the stream can stack any number of marks on one
/// base; beyond this they are invisible detail that only costs instances.
const MAX_ATTACHED_GLYPHS: usize = 8;

/// The uniform scale that makes a block's text fit its `w` cells.
///
/// `1` when the text, at the block's fraction, is no wider than the block's
/// columns divided by its scale, and the ratio of the two otherwise.
/// `natural_columns` is the text's width in unscaled columns and `columns` the
/// block's width in columns.
#[must_use]
pub fn fit_shrink(natural_columns: usize, columns: u8, sizing: TextSizing) -> f32 {
    let (numerator, denominator) = fraction_terms(sizing);
    let rendered = f32::approx_from(natural_columns).unwrap_or(f32::MAX) * numerator / denominator;
    let wanted = f32::from(columns) / f32::from(sizing.scale.get());
    if rendered > wanted && rendered > 0.0 {
        wanted / rendered
    } else {
        1.0
    }
}

/// Drop the glyphs of a block slice that cannot be seen: one whose advance is
/// under a pixel (`pixels_per_cell` is a cell's drawn width), and any mark
/// past [`MAX_ATTACHED_GLYPHS`] on one base or on a base that was dropped.
///
/// The drawn advances of a slice add up to at most its width, so what is kept
/// is bounded by the block's width in pixels, however long its text is.
fn retain_visible_glyphs(glyphs: &mut Vec<ShapedGlyph>, pixels_per_cell: f32) {
    let mut base_kept = false;
    let mut attached = 0usize;
    glyphs.retain(|glyph| {
        if glyph.cell_width == 0 {
            attached += 1;
            return base_kept && attached <= MAX_ATTACHED_GLYPHS;
        }
        attached = 0;
        base_kept = f32::approx_from(glyph.cell_width).unwrap_or(f32::MAX) * pixels_per_cell >= 1.0;
        base_kept
    });
}

/// The per-code-point column widths of a block's text, as every run carries
/// them: a cell's width on its first code point and zero on the rest, with the
/// cells the terminal's segmenter splits the text into (so a flag, a ZWJ
/// sequence or an emoji with a variation selector is one cell of its own
/// width, which is what shaping and the colour-glyph fit measure a glyph by).
///
/// When the segmenter's cells do not add back up to `text` (it dropped a
/// code point), or the text starts with a zero-width code point that has no
/// cell, each code point counts alone and the first takes at least one column,
/// so the text still has an origin.
fn cell_char_widths(text: &str, sizing: TextSizing) -> Vec<usize> {
    let mut scratch = ClusterTable::new();
    let segmented = Segmenter::segment_scaled(None, sizing.scale, text, &mut scratch);
    let mut widths = Vec::with_capacity(text.len());
    let mut rebuilt = String::with_capacity(text.len());
    for cluster in &segmented.clusters {
        let Ok(cell) = std::str::from_utf8(cluster.text.as_bytes_with(&scratch)) else {
            break;
        };
        rebuilt.push_str(cell);
        let mut chars = cell.chars();
        if chars.next().is_some() {
            widths.push(cluster.width.columns());
            widths.extend(chars.map(|_| 0));
        }
    }
    if rebuilt == text {
        return widths;
    }
    text.chars()
        .enumerate()
        .map(|(i, ch)| {
            let width = match codepoint_width(ch) {
                CodepointWidth::Zero => 0,
                CodepointWidth::One => 1,
                CodepointWidth::Two => 2,
            };
            if i == 0 { width.max(1) } else { width }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::shaping::GlyphCharacters;
    use freminal_common::buffer_states::text_sizing::{FractionalScale, TextScale};

    fn sizing(scale: u8, fraction: Option<(u8, u8)>) -> TextSizing {
        TextSizing {
            scale: TextScale::clamped(u32::from(scale)),
            fractional: fraction.and_then(|(n, d)| FractionalScale::new(n, d)),
            ..TextSizing::default()
        }
    }

    /// The width of `text` as a block's cells: the sum of its run widths.
    fn natural_columns(text: &str, sizing: TextSizing) -> usize {
        cell_char_widths(text, sizing).iter().sum()
    }

    /// The runs `text` becomes as a block of `scale` and `width` at column 0,
    /// and each run shaped, in the test font at its cell width.
    fn shaped_block(text: &str, scale: u8, width: u8) -> (Vec<TextRun>, Vec<ShapedRun>, f32) {
        use crate::gui::ligature_shaping::LigatureShaping;
        use crate::gui::shaping::ShapingCache;
        let mut table = ClusterTable::new();
        let span = MulticellSpan {
            row: freminal_common::buffer_states::row_number::RowNumber::ZERO,
            col: 0,
            columns: scale * width,
            dy: 0,
            sizing: TextSizing {
                scale: TextScale::clamped(u32::from(scale)),
                width: freminal_common::buffer_states::text_sizing::ExplicitWidth::clamped(
                    u32::from(width),
                ),
                ..TextSizing::default()
            },
            text: TChar::from_multicell_text(text, &mut table).unwrap(),
        };
        let mut fm = crate::gui::test_support::test_font_manager();
        let cw = f32::from(u16::try_from(fm.cell_width()).unwrap());
        let runs = block_runs(&span, &FormatTag::default(), &table, &mut fm);
        let mut cache = ShapingCache::new();
        let shaped = runs
            .iter()
            .map(|run| cache.shape_run_via_run_cache(run, &fm, cw, LigatureShaping::Disabled))
            .collect();
        (runs, shaped, cw)
    }

    #[test]
    fn unscaled_text_rasterises_at_the_base_size() {
        for base in [8.0_f32, 12.0, 13.4, 13.5, 16.5, 31.9] {
            assert_eq!(
                scaled_size_px(base, sizing(1, None)),
                <u16 as ApproxFrom<f32, RoundToNearest>>::approx_from(base).unwrap_or(0),
                "base {base}"
            );
        }
    }

    #[test]
    fn integer_scale_multiplies_the_base_size() {
        assert_eq!(scaled_size_px(16.0, sizing(2, None)), 32);
        assert_eq!(scaled_size_px(16.0, sizing(7, None)), 112);
        assert_eq!(scaled_size_px(13.4, sizing(3, None)), 40);
    }

    #[test]
    fn a_proper_fraction_scales_the_size() {
        assert_eq!(scaled_size_px(16.0, sizing(1, Some((1, 2)))), 8);
        assert_eq!(scaled_size_px(16.0, sizing(3, Some((2, 3)))), 32);
        assert_eq!(scaled_size_px(15.0, sizing(1, Some((1, 2)))), 8, "7.5 up");
    }

    #[test]
    fn halves_round_up_and_the_size_is_at_least_one_pixel() {
        assert_eq!(scaled_size_px(2.5, sizing(1, None)), 3);
        assert_eq!(scaled_size_px(4.0, sizing(1, Some((1, 15)))), 1);
        assert_eq!(scaled_size_px(0.0, sizing(1, None)), 1);
        assert_eq!(scaled_size_px(f32::NAN, sizing(1, None)), 1);
    }

    #[test]
    fn a_huge_size_saturates() {
        assert_eq!(scaled_size_px(1.0e9, sizing(7, None)), u16::MAX);
    }

    #[test]
    fn plain_text_counts_one_column_per_ascii_character_and_two_per_cjk() {
        let one = sizing(1, None);
        assert_eq!(natural_columns("", one), 0);
        assert_eq!(natural_columns("a", one), 1);
        assert_eq!(natural_columns("abc", one), 3);
        assert_eq!(natural_columns("\u{4E2D}\u{6587}", one), 4);
        assert_eq!(natural_columns("a\u{4E2D}", one), 3);
    }

    #[test]
    fn an_emoji_sequence_is_one_cell_not_one_per_code_point() {
        let one = sizing(1, None);
        assert_eq!(natural_columns("\u{1F1FA}\u{1F1F8}", one), 2, "a flag");
        assert_eq!(
            natural_columns(
                "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
                one
            ),
            2,
            "a ZWJ family"
        );
        assert_eq!(natural_columns("\u{1F680}", one), 2);
    }

    #[test]
    fn variation_selectors_set_the_width_as_the_buffer_does() {
        let one = sizing(1, None);
        assert_eq!(natural_columns("\u{1F600}\u{FE0E}", one), 1, "VS15 narrows");
        assert_eq!(natural_columns("\u{2764}\u{FE0F}", one), 2, "VS16 widens");
        assert_eq!(natural_columns("\u{2764}", one), 1);
        assert_eq!(
            natural_columns("\u{2764}\u{FE0F}", sizing(2, None)),
            1,
            "a scaled block's VS16 leaves the width alone"
        );
    }

    #[test]
    fn a_shaped_block_carries_the_segmented_width_of_its_text() {
        // The run's per-code-point widths of a flag are one two-column cell.
        let (_, shaped, _) = shaped_block("\u{1F1FA}\u{1F1F8}", 1, 2);
        assert_eq!(shaped[0].block.map(|b| b.natural_columns), Some(2));
    }

    #[test]
    fn a_block_glyph_advances_by_its_cells_for_every_kind_of_emoji() {
        for (name, text) in [
            ("rocket", "\u{1F680}"),
            ("flag", "\u{1F1FA}\u{1F1F8}"),
            ("technologist", "\u{1F469}\u{200D}\u{1F4BB}"),
            (
                "family",
                "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}",
            ),
            ("vs15", "\u{1F600}\u{FE0E}"),
            ("vs16", "\u{2764}\u{FE0F}"),
        ] {
            for (scale, width) in [(2u8, 1u8), (1, 2), (2, 2)] {
                let (runs, shaped, _) = shaped_block(text, scale, width);
                assert_eq!(runs.len(), 1, "{name}: one face");
                let (run, shaped) = (&runs[0], &shaped[0]);
                let natural = shaped.block.map(|b| b.natural_columns);
                assert_eq!(
                    run.char_widths.iter().sum::<usize>(),
                    natural.unwrap_or(0),
                    "{name} s={scale} w={width}: the run's widths are its cells'"
                );
                assert_eq!(
                    shaped
                        .glyphs
                        .iter()
                        .map(|g| (g.cell_width, g.x_px))
                        .collect::<Vec<_>>(),
                    vec![(natural.unwrap_or(0), 0.0)],
                    "{name} s={scale} w={width}: one glyph, as wide as its cells, at the origin"
                );
            }
        }
    }

    #[test]
    fn a_block_draws_a_heart_with_vs16_from_the_face_an_ordinary_cell_of_it_uses() {
        // Ordinary rows choose a cell's face from its first code point; a block
        // does the same, so the heart is the same glyph in both.
        for (scale, width) in [(2u8, 1u8), (2, 2), (1, 1)] {
            let (runs, _, _) = shaped_block("\u{2764}\u{FE0F}", scale, width);
            assert_eq!(runs.len(), 1, "s={scale} w={width}: one face");
            let mut fm = crate::gui::test_support::test_font_manager();
            let ordinary = fm.resolve_glyph('\u{2764}', runs[0].style).0;
            assert_eq!(runs[0].face_id, ordinary, "s={scale} w={width}");
        }
    }

    fn glyph(cell_width: usize) -> ShapedGlyph {
        ShapedGlyph {
            glyph_id: 1,
            x_px: 0.0,
            y_offset: 0.0,
            face_id: crate::gui::font_manager::FaceId::PrimaryRegular,
            is_color: false,
            cell_width,
            source_char: 'a',
            characters: GlyphCharacters::One,
        }
    }

    #[test]
    fn glyphs_under_a_pixel_are_dropped_with_their_marks() {
        // A cell is 0.5 px: a one-cell glyph is dropped, a two-cell one kept.
        let mut glyphs = vec![glyph(1), glyph(0), glyph(2), glyph(0), glyph(1)];
        retain_visible_glyphs(&mut glyphs, 0.5);
        let widths: Vec<usize> = glyphs.iter().map(|g| g.cell_width).collect();
        assert_eq!(widths, [2, 0], "the mark of a dropped base goes with it");
    }

    #[test]
    fn marks_on_one_base_are_capped() {
        let mut glyphs = vec![glyph(1)];
        glyphs.extend((0..100).map(|_| glyph(0)));
        glyphs.push(glyph(1));
        glyphs.extend((0..3).map(|_| glyph(0)));
        retain_visible_glyphs(&mut glyphs, 10.0);
        assert_eq!(glyphs.len(), (1 + MAX_ATTACHED_GLYPHS) + (1 + 3));
    }

    #[test]
    fn a_long_texts_glyphs_are_bounded_by_the_blocks_width_in_pixels() {
        // 4096 bytes in a block one cell wide at 10 px a cell: nothing is a
        // pixel wide. In an eight-cell block, 40 letters are (1.6 px each).
        let drawn = |text: &str, scale: u8, width: u8| {
            let (_, shaped, cw) = shaped_block(text, scale, width);
            (shaped.iter().map(|run| run.glyphs.len()).sum::<usize>(), cw)
        };
        let (kept, cw) = drawn(&"a".repeat(4096), 2, 1);
        assert_eq!(kept, 0, "cell {cw} px");
        let (kept, cw) = drawn(&"a".repeat(4096), 7, 7);
        assert!(f32::approx_from(kept).unwrap() <= 49.0 * cw, "{kept}");
        let (kept, _) = drawn(&"a".repeat(40), 2, 4);
        assert_eq!(kept, 40);
        let (kept, _) = drawn(&format!("a{}", "\u{0301}".repeat(200)), 2, 1);
        assert!(kept <= 1 + MAX_ATTACHED_GLYPHS, "{kept}");
    }

    #[test]
    fn the_shrink_is_one_while_the_text_fits_at_its_fraction() {
        assert!((fit_shrink(2, 1, sizing(1, Some((1, 2)))) - 1.0).abs() < 1e-6);
        assert!((fit_shrink(3, 1, sizing(1, Some((1, 2)))) - 2.0 / 3.0).abs() < 1e-6);
        assert!((fit_shrink(3, 2, sizing(2, None)) - 1.0 / 3.0).abs() < 1e-6);
        assert!((fit_shrink(0, 2, sizing(2, None)) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_block_of_mixed_scripts_is_one_run_per_face_in_one_frame() {
        use crate::gui::font_manager::FaceId;
        let (runs, shaped, cw) = shaped_block("Hi \u{1F600}!", 2, 4);
        let faces: Vec<FaceId> = runs.iter().map(|r| r.face_id).collect();
        assert_eq!(
            faces,
            [
                FaceId::PrimaryRegular,
                FaceId::Emoji,
                FaceId::PrimaryRegular
            ],
            "each stretch is in the face that has its characters"
        );
        let texts: Vec<&str> = runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(texts, ["Hi ", "\u{1F600}", "!"]);
        // One frame: the same block origin, the whole text's width in every
        // run, and each run starting where the one before it ends.
        let places: Vec<(usize, usize)> = shaped
            .iter()
            .map(|run| {
                let block = run.block.unwrap();
                (
                    block.placement.offset_columns,
                    block.placement.trailing_columns,
                )
            })
            .collect();
        assert_eq!(places, [(0, 3), (3, 1), (5, 0)]);
        for run in &shaped {
            assert_eq!(run.block.unwrap().natural_columns, 6);
            assert_eq!(run.col_start, 0);
        }
        // The emoji run's glyph sits three text columns in, at the block's
        // scale (`s = 2`); the last run's two text columns further.
        let x = |i: usize| shaped[i].glyphs[0].x_px;
        assert!(x(0).abs() < 1e-3, "{}", x(0));
        assert!(6.0_f32.mul_add(-cw, x(1)).abs() < 1e-3, "{}", x(1));
        assert!(10.0_f32.mul_add(-cw, x(2)).abs() < 1e-3, "{}", x(2));
        assert!(shaped[1].glyphs[0].is_color);
        assert!(!shaped[0].glyphs[0].is_color);
    }

    #[test]
    fn a_shaped_block_takes_its_width_from_the_run_and_not_from_the_text_again() {
        // The widths say five columns for a text the segmenter would call two:
        // shaping a run uses what the run was built with, so the text is
        // segmented once, when the run is made.
        let run = crate::gui::test_support::text_run("\u{1F1FA}\u{1F1F8}", &[5, 0]);
        let placement = BlockPlacement {
            sizing: sizing(1, None),
            columns: 9,
            dy: 0,
            offset_columns: 1,
            trailing_columns: 2,
        };
        let shaped = shaped_block_run(&run, placement, &[], 10.0, 16.0);
        assert_eq!(shaped.block.map(|b| b.natural_columns), Some(8));
    }

    #[test]
    fn only_the_run_that_ends_the_text_owns_the_blocks_cells() {
        let (_, shaped, _) = shaped_block("a\u{1F600}", 2, 2);
        let owned: Vec<bool> = shaped
            .iter()
            .map(|run| run.block.unwrap().placement.trailing_columns == 0)
            .collect();
        assert_eq!(owned, [false, true]);
    }

    #[test]
    fn a_block_of_one_face_is_one_run() {
        let (runs, shaped, _) = shaped_block("plain text", 2, 5);
        assert_eq!(runs.len(), 1);
        let placement = shaped[0].block.unwrap().placement;
        assert_eq!(
            (placement.offset_columns, placement.trailing_columns),
            (0, 0)
        );
    }

    #[test]
    fn run_widths_put_a_cells_width_on_its_first_code_point() {
        let one = sizing(1, None);
        assert_eq!(cell_char_widths("abc", one), [1, 1, 1]);
        assert_eq!(cell_char_widths("\u{4E2D}\u{6587}", one), [2, 2]);
        assert_eq!(cell_char_widths("a\u{0301}b", one), [1, 0, 1], "a mark");
        assert_eq!(
            cell_char_widths("\u{1F1FA}\u{1F1F8}", one),
            [2, 0],
            "a flag"
        );
        assert_eq!(cell_char_widths("\u{1F600}\u{FE0E}", one), [1, 0], "VS15");
        assert_eq!(cell_char_widths("\u{2764}\u{FE0F}", one), [2, 0], "VS16");
    }

    #[test]
    fn run_widths_of_text_the_segmenter_drops_count_each_code_point() {
        // A leading zero-width code point has no cell of its own; the block's
        // text still needs an origin.
        assert_eq!(cell_char_widths("\u{0301}", sizing(1, None)), [1]);
        assert_eq!(cell_char_widths("\u{0301}a", sizing(1, None)), [1, 1]);
    }

    #[test]
    fn text_of_only_zero_width_code_points_still_takes_a_column() {
        assert_eq!(natural_columns("\u{0301}", sizing(1, None)), 1);
    }

    #[test]
    fn the_factor_is_scale_times_fraction() {
        assert!((scale_factor(sizing(1, None)) - 1.0).abs() < f32::EPSILON);
        assert!((scale_factor(sizing(3, None)) - 3.0).abs() < f32::EPSILON);
        assert!((scale_factor(sizing(2, Some((1, 4)))) - 0.5).abs() < f32::EPSILON);
    }
}
