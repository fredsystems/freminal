//! Which cells each glyph of a shaped run belongs to.
//!
//! A run's glyphs are not always in column order.  A run whose first strong
//! character is right to left is shaped right to left, so its glyphs come in
//! visual order: the first glyph is over the run's last column.  Placement
//! puts each glyph's `x_px` at its own source cell, so a pass that draws
//! something per glyph over that glyph's cells (the half-size glyphs of
//! superscript and subscript, the ellipses and dots around characters) must
//! find the cells from the glyph, not from the number of columns the glyphs
//! before it advanced.

use crate::gui::shaping::{ShapedGlyph, ShapedRun};
use conv2::{ApproxFrom, RoundToNearest};

/// The order a run's glyphs come in, along the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui::renderer) enum ColumnOrder {
    /// Glyphs come in increasing column order.
    LeftToRight,
    /// Glyphs come in visual order of a run shaped right to left: the first
    /// glyph is over the run's last column.
    RightToLeft,
}

/// A glyph of a [`ShapedRun`] with the cells it belongs to.
#[derive(Debug, Clone, Copy)]
pub(in crate::gui::renderer) struct GlyphCells<'a> {
    /// The glyph.
    pub glyph: &'a ShapedGlyph,
    /// The first column of the glyph's cells.  A glyph that advances nothing
    /// (a mark) has the cells of the glyph that does, in its cell.
    pub col: usize,
    /// How many columns those cells are.
    pub columns: usize,
    /// The order of the run's glyphs.
    pub order: ColumnOrder,
}

impl GlyphCells<'_> {
    /// The `(column, width)` of each character the glyph shows, in order along
    /// the row, left to right.  A right-to-left run lists the characters of a
    /// glyph from its right edge, so they are walked from there.  A mark shows
    /// none, and no character reaches past the glyph's cells.
    pub fn characters(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let GlyphCells {
            glyph,
            col,
            columns,
            order,
        } = *self;
        let leading = glyph.cell_width > 0;
        let mut left = col;
        let mut right = col + columns;
        glyph.character_widths().scan(0, move |covered, width| {
            if !leading || *covered >= columns {
                return None;
            }
            let width = width.min(columns - *covered);
            *covered += width;
            Some(match order {
                ColumnOrder::LeftToRight => {
                    let at = left;
                    left += width;
                    (at, width)
                }
                ColumnOrder::RightToLeft => {
                    right -= width;
                    (right, width)
                }
            })
        })
    }
}

/// The order of `run`'s glyphs: right to left when the cell the first glyph
/// that advances was shaped from lies to the right of the last one's.  Read
/// from `x_px`, the cell origins placement set, which two glyphs of a run
/// differ by whole cells in.
pub(in crate::gui::renderer) fn column_order(run: &ShapedRun) -> ColumnOrder {
    let mut leading = run.glyphs.iter().filter(|glyph| glyph.cell_width > 0);
    match (leading.next(), leading.next_back()) {
        (Some(first), Some(last)) if last.x_px < first.x_px => ColumnOrder::RightToLeft,
        _ => ColumnOrder::LeftToRight,
    }
}

/// Each glyph of `run` with the cells it belongs to, in glyph order.
/// `cell_width` is the width of a cell in the pixels of `x_px`.
///
/// Left to right, the glyphs that advance tile the run from its first column,
/// each starting where the one before ended.  Right to left they tile it from
/// the right, but a glyph's own `cell_width` cannot be trusted for the last
/// one (the leftmost cell): it is measured to the end of the run's text, not
/// to the next glyph in visual order.  So the right edge is read once, from
/// the first glyph's cell (the one rounding made here: a glyph alone in its
/// cell sits exactly on the grid), every other glyph but the last takes its
/// own `cell_width` leftwards from there, and the last takes whatever is left
/// up to the run's first column.  A glyph that advances nothing shares the
/// cells of the glyph before it, which a cell's further glyphs follow.
pub(in crate::gui::renderer) fn glyph_cells(
    run: &ShapedRun,
    cell_width: f32,
) -> impl Iterator<Item = GlyphCells<'_>> {
    let order = column_order(run);
    let leading_count = run.glyphs.iter().filter(|g| g.cell_width > 0).count();
    let mut next = match order {
        ColumnOrder::LeftToRight => run.col_start,
        ColumnOrder::RightToLeft => right_edge(run, cell_width),
    };
    let mut seen = 0;
    let mut current = (run.col_start, 1);
    run.glyphs.iter().map(move |glyph| {
        if glyph.cell_width > 0 {
            seen += 1;
            current = match order {
                ColumnOrder::LeftToRight => {
                    let col = next;
                    next += glyph.cell_width;
                    (col, glyph.cell_width)
                }
                ColumnOrder::RightToLeft if seen == leading_count => {
                    (run.col_start, next.saturating_sub(run.col_start).max(1))
                }
                ColumnOrder::RightToLeft => {
                    let col = next.saturating_sub(glyph.cell_width).max(run.col_start);
                    let columns = next - col;
                    next = col;
                    (col, columns)
                }
            };
        }
        GlyphCells {
            glyph,
            col: current.0,
            columns: current.1,
            order,
        }
    })
}

/// Call `f(column, width)` for each character `run` shows, in glyph order and
/// left to right within a glyph.  Out of line, so the passes that draw per
/// character stay as small as they were.
#[inline(never)]
pub(in crate::gui::renderer) fn for_each_character(
    run: &ShapedRun,
    cell_width: f32,
    mut f: impl FnMut(usize, usize),
) {
    for (col, width) in glyph_cells(run, cell_width).flat_map(|cells| cells.characters()) {
        f(col, width);
    }
}

/// The column just past the first glyph's cells, for a right-to-left run.
fn right_edge(run: &ShapedRun, cell_width: f32) -> usize {
    let Some(first) = run.glyphs.iter().find(|glyph| glyph.cell_width > 0) else {
        return run.col_start;
    };
    let col = <usize as ApproxFrom<f32, RoundToNearest>>::approx_from(
        (first.x_px / cell_width.max(f32::EPSILON)).max(0.0),
    )
    .unwrap_or(run.col_start)
    .max(run.col_start);
    col + first.cell_width
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::font_manager::{FaceId, GlyphStyle};
    use crate::gui::ligature_shaping::LigatureShaping;
    use crate::gui::shaping::{
        GlyphCharacters, ShapedLine, ShapingCache, VisibleContent, VisibleRowKeys,
    };
    use crate::gui::test_support::test_font_manager;
    use freminal_common::buffer_states::cluster_table::ClusterTable;
    use freminal_common::buffer_states::format_tag::FormatTag;
    use freminal_common::buffer_states::tchar::TChar;
    use std::sync::Arc;

    const HEBREW_LETTERS: [char; 4] = ['\u{05E9}'; 4];

    /// Shape `text` (one cell per character) in a font manager that has the
    /// Hebrew test face, as one line.
    fn shape_line(text: &[char]) -> (Arc<ShapedLine>, f32) {
        let cells: Vec<String> = text.iter().map(char::to_string).collect();
        shape_cells(&cells.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// [`shape_line`] for cells that may hold several code points.
    fn shape_cells(text: &[&str]) -> (Arc<ShapedLine>, f32) {
        let mut fm = test_font_manager();
        fm.register_test_face(
            include_bytes!("../../../../tests/data/fonts/NotoSansHebrew/NotoSansHebrew-Subset.ttf"),
            &['\u{05E9}', '\u{05BC}'],
            GlyphStyle::new(false, false),
        )
        .expect("the fixture font parses");
        let cell_w = f32::from(u16::try_from(fm.cell_width()).unwrap());
        let mut table = ClusterTable::new();
        let chars: Vec<TChar> = text
            .iter()
            .map(|cell| TChar::from_cluster(cell, &mut table))
            .collect();
        let widths = vec![1; chars.len()];
        let view = table.view();
        let tags = vec![FormatTag {
            start: 0,
            end: chars.len(),
            ..FormatTag::default()
        }];
        let lines = ShapingCache::new().shape_visible(
            &VisibleContent {
                chars: &chars,
                widths: &widths,
                tags: &tags,
                clusters: &view,
                term_width: 80,
                line_widths: &[],
                row_keys: VisibleRowKeys::none(),
            },
            &mut fm,
            cell_w,
            LigatureShaping::Disabled,
        );
        (lines[0].clone(), cell_w)
    }

    fn spans(run: &ShapedRun, cell_w: f32) -> Vec<(usize, usize)> {
        glyph_cells(run, cell_w)
            .map(|c| (c.col, c.columns))
            .collect()
    }

    /// A run shaped right to left lists its glyphs in visual order, and each
    /// glyph still gets the cells of the character it was shaped from.
    #[test]
    fn glyph_cells_follow_a_right_to_left_run() {
        let (line, cell_w) = shape_line(&HEBREW_LETTERS);
        let run = &line.runs[0];
        assert_eq!(column_order(run), ColumnOrder::RightToLeft);
        // The shaper measures the last glyph's cells to the end of the text;
        // the walk does not depend on it.
        assert_eq!(spans(run, cell_w), [(3, 1), (2, 1), (1, 1), (0, 1)]);
        for cells in glyph_cells(run, cell_w) {
            let expected = f32::from(u16::try_from(cells.col).unwrap()) * cell_w;
            assert!((cells.glyph.x_px - expected).abs() < 1e-3);
        }
    }

    #[test]
    fn glyph_cells_of_a_left_to_right_run_are_in_increasing_columns() {
        let (line, cell_w) = shape_line(&['a', 'b', 'c']);
        let run = &line.runs[0];
        assert_eq!(column_order(run), ColumnOrder::LeftToRight);
        assert_eq!(spans(run, cell_w), [(0, 1), (1, 1), (2, 1)]);
    }

    /// A run that starts past column 0, and one glyph alone.
    #[test]
    fn glyph_cells_respect_the_runs_first_column() {
        let (line, cell_w) = shape_line(&HEBREW_LETTERS);
        let mut run = line.runs[0].clone();
        run.col_start = 5;
        for glyph in &mut run.glyphs {
            glyph.x_px = 5.0_f32.mul_add(cell_w, glyph.x_px);
        }
        assert_eq!(spans(&run, cell_w), [(8, 1), (7, 1), (6, 1), (5, 1)]);
        run.glyphs.truncate(1);
        assert_eq!(spans(&run, cell_w).len(), 1);
    }

    #[test]
    fn a_mark_takes_the_cells_of_the_glyph_it_follows_in_either_order() {
        let (line, cell_w) = shape_line(&HEBREW_LETTERS);
        let mut run = line.runs[0].clone();
        let mark = ShapedGlyph {
            cell_width: 0,
            ..run.glyphs[3].clone()
        };
        // Visual order: the cell's leading glyph, then its further glyph.
        run.glyphs.insert(4, mark);
        assert_eq!(
            spans(&run, cell_w),
            [(3, 1), (2, 1), (1, 1), (0, 1), (0, 1)]
        );
        // Left to right, the same.
        let (line, cell_w) = shape_line(&['a', 'b', 'c']);
        let mut run = line.runs[0].clone();
        let mark = ShapedGlyph {
            cell_width: 0,
            ..run.glyphs[0].clone()
        };
        run.glyphs.insert(1, mark);
        assert_eq!(spans(&run, cell_w), [(0, 1), (0, 1), (1, 1), (2, 1)]);
    }

    /// The characters of a glyph, left to right along the row: in a right to
    /// left run a ligature lists them from its right edge.
    #[test]
    fn a_glyphs_characters_are_walked_along_the_row_in_either_order() {
        let ligature = ShapedGlyph {
            glyph_id: 1,
            x_px: 0.0,
            y_offset: 0.0,
            face_id: FaceId::PrimaryRegular,
            is_color: false,
            cell_width: 3,
            source_char: '\0',
            characters: GlyphCharacters::of_cells(&[1, 2]),
        };
        let at = |order| {
            GlyphCells {
                glyph: &ligature,
                col: 4,
                columns: 3,
                order,
            }
            .characters()
            .collect::<Vec<_>>()
        };
        assert_eq!(at(ColumnOrder::LeftToRight), [(4, 1), (5, 2)]);
        assert_eq!(at(ColumnOrder::RightToLeft), [(6, 1), (4, 2)]);
        // The cells the walk gives bound the characters, whatever the glyph's
        // own width says.
        let clipped = GlyphCells {
            glyph: &ligature,
            col: 4,
            columns: 2,
            order: ColumnOrder::LeftToRight,
        };
        assert_eq!(clipped.characters().collect::<Vec<_>>(), [(4, 1), (5, 1)]);
    }

    /// A real right-to-left cell of a base and a mark: the shaper lists the
    /// mark and the base in the cell's order, and the walk gives both the
    /// cell's columns, then the next cell on.
    #[test]
    fn a_shaped_mark_in_a_right_to_left_run_shares_its_bases_cells() {
        let (line, cell_w) = shape_cells(&["\u{05E9}\u{05BC}", "\u{05E9}"]);
        let run = &line.runs[0];
        assert_eq!(column_order(run), ColumnOrder::RightToLeft);
        let widths: Vec<_> = run.glyphs.iter().map(|g| g.cell_width).collect();
        let cells = spans(run, cell_w);
        assert_eq!(cells.len(), widths.len());
        // The second cell's glyph first, over column 1; every glyph of the
        // first cell after it is over column 0 and none is over column 1.
        assert_eq!(cells[0], (1, 1));
        assert!(cells.iter().skip(1).all(|&(col, _)| col == 0), "{cells:?}");
        assert!(
            cells.len() >= 3,
            "the mark is a glyph of its own: {widths:?}"
        );
    }
}
