// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Text sizing blocks in the shaping pipeline.
//!
//! A block is cells the terminal drew at a multiple of the base font size.
//! Its text is shaped as one run of its own (never merged with the text
//! around it), the run carries the block's sizing, and the glyphs are placed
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
use super::{ShapedRun, TagCursor, TextRun, segment_line};
use crate::gui::font_manager::{FontManager, GlyphStyle};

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
    /// The width of the block's text at the block's own scale, in unscaled
    /// columns: the sum of the widths of the cells the segmenter splits it
    /// into (see [`natural_columns`]). Text wider than
    /// the block's `columns / scale` does not fit and is shrunk by the
    /// renderer.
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
        runs.push(block_run(block, tag, cells.clusters, font_manager));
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

/// The run for one row's slice of a block: the block's text, formatted by the
/// tag of the cell that holds it, resolved to the face of its first code
/// point.
fn block_run(
    block: &MulticellSpan,
    tag: &FormatTag,
    clusters: &impl ClusterLookup,
    font_manager: &mut FontManager,
) -> TextRun {
    let text = std::str::from_utf8(block.text.as_bytes_with(clusters))
        .ok()
        .filter(|text| !text.is_empty())
        .unwrap_or("\u{FFFD}");
    let char_widths = cell_char_widths(text, block.sizing);
    let style = GlyphStyle::from_format(&tag.font_weight, tag.font_decorations);
    let first = text.chars().next().unwrap_or('\u{FFFD}');
    let (face_id, _) = font_manager.resolve_glyph(first, style);
    TextRun {
        col_start: block.col,
        col_count: usize::from(block.columns),
        face_id,
        style,
        font_weight: tag.font_weight,
        font_decorations: tag.font_decorations,
        colors: tag.colors,
        url: tag.url.clone(),
        text: text.to_owned(),
        char_widths,
        blink: tag.blink,
        block: Some(BlockPlacement {
            sizing: block.sizing,
            columns: block.columns,
            dy: block.dy,
        }),
    }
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
    let origin_shift = f32::approx_from(run.col_start).unwrap_or(0.0) * cell_width * (1.0 - factor);
    for glyph in &mut shaped.glyphs {
        glyph.x_px += origin_shift;
    }
    shaped.block = Some(ShapedBlock {
        placement: block,
        size_px: scaled_size_px(base_ppem, block.sizing),
        natural_columns: natural_columns(&run.text, block.sizing),
    });
    shaped
}

/// The width of a block's text in unscaled columns: the sum of the widths of
/// the cells the terminal's own segmenter splits it into, as the buffer
/// measures text that has no explicit width. A flag, a ZWJ sequence or a
/// text-presentation emoji is one cell, not one per code point. Text with no
/// cell (only zero-width code points) still takes the one column its origin
/// needs.
fn natural_columns(text: &str, sizing: TextSizing) -> usize {
    let mut scratch = ClusterTable::new();
    let segmented = Segmenter::segment_scaled(None, sizing.scale, text, &mut scratch);
    let columns: usize = segmented
        .clusters
        .iter()
        .map(|cluster| cluster.width.columns())
        .sum();
    if text.is_empty() { 0 } else { columns.max(1) }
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
    use freminal_common::buffer_states::text_sizing::{FractionalScale, TextScale};

    fn sizing(scale: u8, fraction: Option<(u8, u8)>) -> TextSizing {
        TextSizing {
            scale: TextScale::clamped(u32::from(scale)),
            fractional: fraction.and_then(|(n, d)| FractionalScale::new(n, d)),
            ..TextSizing::default()
        }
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
        // The run's per-code-point widths add up to four columns for a flag;
        // the block's natural width is the one two-column cell it forms.
        let run = crate::gui::test_support::text_run("\u{1F1FA}\u{1F1F8}", &[2, 2]);
        let placement = BlockPlacement {
            sizing: sizing(1, None),
            columns: 2,
            dy: 0,
        };
        let shaped = shaped_block_run(&run, placement, &[], 10.0, 16.0);
        assert_eq!(shaped.block.map(|b| b.natural_columns), Some(2));
    }

    #[test]
    fn a_block_glyph_advances_by_its_cells_for_every_kind_of_emoji() {
        use crate::gui::ligature_shaping::LigatureShaping;
        use crate::gui::shaping::ShapingCache;
        use freminal_common::buffer_states::cluster_table::ClusterTable;
        let fm = crate::gui::test_support::test_font_manager();
        let mut fm2 = crate::gui::test_support::test_font_manager();
        let cw = f32::from(u16::try_from(fm.cell_width()).unwrap());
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
                let run = block_run(&span, &FormatTag::default(), &table, &mut fm2);
                let mut cache = ShapingCache::new();
                let shaped =
                    cache.shape_run_via_run_cache(&run, &fm, cw, LigatureShaping::Disabled);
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
