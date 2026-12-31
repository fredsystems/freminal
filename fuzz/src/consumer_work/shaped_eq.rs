//! Field-by-field comparison of shaped lines.
//!
//! The shaped types have no `PartialEq`. Every struct is destructured here
//! without `..`, so that a field added to one of them stops this compiling
//! until it is compared too. Floats are compared by their bits.

use std::fmt;
use std::sync::Arc;

use freminal::gui::shaping::{BlockPlacement, ShapedBlock, ShapedGlyph, ShapedLine, ShapedRun};

/// The first place two sets of shaped lines differ. It names positions and the
/// field only: what a line holds is a program's output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Difference {
    pub line: usize,
    pub run: Option<usize>,
    pub glyph: Option<usize>,
    pub field: &'static str,
}

impl fmt::Display for Difference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}", self.line)?;
        if let Some(run) = self.run {
            write!(f, ", run {run}")?;
        }
        if let Some(glyph) = self.glyph {
            write!(f, ", glyph {glyph}")?;
        }
        write!(f, ": {} differs", self.field)
    }
}

/// The name of the first field that is not the same.
fn first_false(fields: &[(&'static str, bool)]) -> Result<(), &'static str> {
    fields
        .iter()
        .find(|(_, same)| !same)
        .map_or(Ok(()), |&(name, _)| Err(name))
}

fn glyph(a: &ShapedGlyph, b: &ShapedGlyph) -> Result<(), &'static str> {
    let ShapedGlyph {
        glyph_id,
        x_px,
        y_offset,
        face_id,
        is_color,
        cell_width,
        source_char,
        characters,
    } = a;
    first_false(&[
        ("glyph_id", *glyph_id == b.glyph_id),
        ("x_px", x_px.to_bits() == b.x_px.to_bits()),
        ("y_offset", y_offset.to_bits() == b.y_offset.to_bits()),
        ("face_id", *face_id == b.face_id),
        ("is_color", *is_color == b.is_color),
        ("cell_width", *cell_width == b.cell_width),
        ("source_char", *source_char == b.source_char),
        ("characters", *characters == b.characters),
    ])
}

fn block(a: Option<ShapedBlock>, b: Option<ShapedBlock>) -> Result<(), &'static str> {
    let (Some(a), Some(b)) = (a, b) else {
        return first_false(&[("block", a.is_none() == b.is_none())]);
    };
    let ShapedBlock {
        placement,
        size_px,
        natural_columns,
    } = a;
    let BlockPlacement {
        sizing,
        columns,
        dy,
        offset_columns,
        trailing_columns,
    } = placement;
    first_false(&[
        ("block.sizing", sizing == b.placement.sizing),
        ("block.columns", columns == b.placement.columns),
        ("block.dy", dy == b.placement.dy),
        (
            "block.offset_columns",
            offset_columns == b.placement.offset_columns,
        ),
        (
            "block.trailing_columns",
            trailing_columns == b.placement.trailing_columns,
        ),
        ("block.size_px", size_px == b.size_px),
        (
            "block.natural_columns",
            natural_columns == b.natural_columns,
        ),
    ])
}

fn run(a: &ShapedRun, b: &ShapedRun) -> Result<(), (Option<usize>, &'static str)> {
    let ShapedRun {
        glyphs,
        col_start,
        style,
        font_weight,
        font_decorations,
        colors,
        url,
        blink,
        concealment,
        block: sizing,
    } = a;
    let same_url = match (url, &b.url) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a == b,
        (None, None) => true,
        _ => false,
    };
    first_false(&[
        ("col_start", *col_start == b.col_start),
        ("style", *style == b.style),
        ("font_weight", *font_weight == b.font_weight),
        ("font_decorations", *font_decorations == b.font_decorations),
        ("colors", *colors == b.colors),
        ("url", same_url),
        ("blink", *blink == b.blink),
        ("concealment", *concealment == b.concealment),
        ("glyph count", glyphs.len() == b.glyphs.len()),
    ])
    .and_then(|()| block(*sizing, b.block))
    .map_err(|field| (None, field))?;
    for (index, (a, b)) in glyphs.iter().zip(&b.glyphs).enumerate() {
        glyph(a, b).map_err(|field| (Some(index), field))?;
    }
    Ok(())
}

/// Whether `a` and `b` draw the same thing.
///
/// # Errors
///
/// The first [`Difference`] between them.
pub fn same_lines(a: &[Arc<ShapedLine>], b: &[Arc<ShapedLine>]) -> Result<(), Difference> {
    let difference = |line, run, glyph, field| Difference {
        line,
        run,
        glyph,
        field,
    };
    if a.len() != b.len() {
        return Err(difference(a.len().min(b.len()), None, None, "line count"));
    }
    for (line, (a, b)) in a.iter().zip(b).enumerate() {
        let ShapedLine { runs, line_width } = a.as_ref();
        if *line_width != b.line_width {
            return Err(difference(line, None, None, "line_width"));
        }
        if runs.len() != b.runs.len() {
            return Err(difference(line, None, None, "run count"));
        }
        for (index, (a, b)) in runs.iter().zip(&b.runs).enumerate() {
            run(a, b).map_err(|(glyph, field)| difference(line, Some(index), glyph, field))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use freminal::gui::font_manager::{FaceId, GlyphStyle};
    use freminal::gui::shaping::GlyphCharacters;
    use freminal_buffer::row::LineWidth;
    use freminal_common::buffer_states::cursor::StateColors;
    use freminal_common::buffer_states::fonts::{
        BlinkState, Concealment, FontDecorationFlags, FontDecorations, FontWeight,
    };
    use freminal_common::buffer_states::text_sizing::{TextScale, TextSizing};
    use freminal_common::buffer_states::url::Url;
    use freminal_common::colors::TerminalColor;

    use super::*;

    fn placement() -> BlockPlacement {
        BlockPlacement {
            sizing: TextSizing::default(),
            columns: 2,
            dy: 0,
            offset_columns: 0,
            trailing_columns: 0,
        }
    }

    fn base() -> ShapedLine {
        ShapedLine {
            runs: vec![ShapedRun {
                glyphs: vec![ShapedGlyph {
                    glyph_id: 1,
                    x_px: 0.0,
                    y_offset: 0.0,
                    face_id: FaceId::PrimaryRegular,
                    is_color: false,
                    cell_width: 1,
                    source_char: 'a',
                    characters: GlyphCharacters::One,
                }],
                col_start: 0,
                style: GlyphStyle {
                    bold: false,
                    italic: false,
                },
                font_weight: FontWeight::Normal,
                font_decorations: FontDecorationFlags::empty(),
                colors: StateColors::default(),
                url: Some(Arc::new(Url::new(None, "http://a.b/".to_owned()))),
                blink: BlinkState::None,
                concealment: Concealment::Visible,
                block: Some(ShapedBlock {
                    placement: placement(),
                    size_px: 10,
                    natural_columns: 1,
                }),
            }],
            line_width: LineWidth::Normal,
        }
    }

    fn compare(change: impl FnOnce(&mut ShapedLine)) -> Result<(), Difference> {
        let mut changed = base();
        change(&mut changed);
        same_lines(&[Arc::new(base())], &[Arc::new(changed)])
    }

    #[test]
    fn equal_lines_in_separate_allocations_are_the_same() {
        assert_eq!(compare(|_| ()), Ok(()));
    }

    /// A change to one field, and the name the comparison gives it.
    type Change = (&'static str, fn(&mut ShapedLine));

    fn run_of(line: &mut ShapedLine) -> &mut ShapedRun {
        &mut line.runs[0]
    }

    fn glyph_of(line: &mut ShapedLine) -> &mut ShapedGlyph {
        &mut line.runs[0].glyphs[0]
    }

    fn block_of(line: &mut ShapedLine) -> &mut ShapedBlock {
        line.runs[0].block.as_mut().unwrap()
    }

    #[test]
    fn a_difference_in_any_field_is_seen() {
        let changes: &[Change] = &[
            ("line_width", |l| l.line_width = LineWidth::DoubleWidth),
            ("run count", |l| l.runs.clear()),
            ("col_start", |l| run_of(l).col_start = 1),
            ("style", |l| run_of(l).style.bold = true),
            ("font_weight", |l| run_of(l).font_weight = FontWeight::Bold),
            ("font_decorations", |l| {
                run_of(l)
                    .font_decorations
                    .insert(FontDecorations::Strikethrough);
            }),
            ("colors", |l| {
                run_of(l).colors.set_color(TerminalColor::Custom(1, 2, 3));
            }),
            ("url", |l| run_of(l).url = None),
            ("url", |l| {
                run_of(l).url = Some(Arc::new(Url::new(None, "http://a.c/".to_owned())));
            }),
            ("blink", |l| run_of(l).blink = BlinkState::Slow),
            ("concealment", |l| {
                run_of(l).concealment = Concealment::Concealed;
            }),
            ("glyph count", |l| run_of(l).glyphs.clear()),
            ("block", |l| run_of(l).block = None),
            ("block.sizing", |l| {
                block_of(l).placement.sizing.scale = TextScale::new(2).unwrap();
            }),
            ("block.columns", |l| block_of(l).placement.columns = 3),
            ("block.dy", |l| block_of(l).placement.dy = 1),
            ("block.offset_columns", |l| {
                block_of(l).placement.offset_columns = 1;
            }),
            ("block.trailing_columns", |l| {
                block_of(l).placement.trailing_columns = 1;
            }),
            ("block.size_px", |l| block_of(l).size_px = 11),
            ("block.natural_columns", |l| {
                block_of(l).natural_columns = 2;
            }),
            ("glyph_id", |l| glyph_of(l).glyph_id = 2),
            ("x_px", |l| glyph_of(l).x_px = -0.0),
            ("y_offset", |l| glyph_of(l).y_offset = 1.0),
            ("face_id", |l| glyph_of(l).face_id = FaceId::Emoji),
            ("is_color", |l| glyph_of(l).is_color = true),
            ("cell_width", |l| glyph_of(l).cell_width = 2),
            ("source_char", |l| glyph_of(l).source_char = 'b'),
            ("characters", |l| {
                glyph_of(l).characters = GlyphCharacters::of_cells(&[1, 1]);
            }),
        ];
        for &(field, change) in changes {
            let difference = compare(change).expect_err(field);
            assert_eq!(difference.field, field);
            assert_eq!(difference.line, 0, "{field}");
        }
    }

    #[test]
    fn a_missing_line_is_seen_and_the_message_names_the_place() {
        let line = Arc::new(base());
        let difference = same_lines(&[Arc::clone(&line)], &[]).unwrap_err();
        assert_eq!(difference.to_string(), "line 0: line count differs");
        let difference = compare(|l| glyph_of(l).glyph_id = 2).unwrap_err();
        assert_eq!(
            difference.to_string(),
            "line 0, run 0, glyph 0: glyph_id differs"
        );
    }
}
