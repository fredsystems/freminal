// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The colours of an extra cursor's cells.
//!
//! One concept: turning the protocol's shared colour pair (`30` text, `40`
//! cursor) and the shape a cursor is drawn in into the colour of its quad and
//! what it does to the text under it. The frame builder and the pixel harness
//! both go through `extra_cursor_cell_look`, so what the harness reads back
//! is what a real frame draws.

use freminal_common::buffer_states::multi_cursor::{ExtraCursors, ResolvedExtraCursorColor};
use freminal_common::cursor::CursorVisualStyle;

use super::vertex::ExtraCursorTextColor;
use crate::gui::terminal::cursor_appearance::CursorAppearance;

/// Whether an extra cursor sits over the glyph of its cell, which decides
/// whether the protocol's text colour can apply to it.
///
/// A text colour only makes sense where the cursor covers the glyph; the
/// protocol says nothing per shape, so only a solid block recolours text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ExtraCursorCover {
    /// A solid block: the glyph is drawn over the cursor's colour.
    SolidBlock,
    /// A beam, an underline or a hollow box: the glyph shows on the cell's own
    /// background and is left alone.
    Thin,
}

impl ExtraCursorCover {
    /// The cover of a cursor drawn with `appearance`.
    #[must_use]
    pub(crate) const fn of(appearance: &CursorAppearance) -> Self {
        match appearance {
            CursorAppearance::Solid(
                CursorVisualStyle::BlockCursorBlink | CursorVisualStyle::BlockCursorSteady,
            ) => Self::SolidBlock,
            CursorAppearance::Solid(_)
            | CursorAppearance::Hollow
            | CursorAppearance::Hidden
            | CursorAppearance::Locked => Self::Thin,
        }
    }
}

/// What one cell of an extra cursor looks like: the colour of its quad and what
/// it does to the text under it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct ExtraCursorCellLook {
    /// RGBA colour of the cursor's quad.
    pub(crate) quad: [f32; 4],
    /// The colour the text under the cursor is drawn in, or `None` to leave it.
    pub(crate) text: Option<ExtraCursorTextColor>,
}

/// An 8-bit colour as the opaque RGBA the vertex builders take.
fn rgb_f32(r: u8, g: u8, b: u8) -> [f32; 4] {
    [
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        1.0,
    ]
}

/// How one cell of an extra cursor is drawn, from the shared colour pair.
///
/// The one place the protocol's colours (`30` text, `40` cursor) are decided:
///
/// - Cursor colour special: the cursor is reverse video. Its quad is the cell's
///   effective foreground (`cell_fg`, dimmed on faint text). A solid block
///   draws the text in the cell's background and ignores the text colour; any
///   other shape leaves the text alone.
/// - Cursor colour an ordinary colour: the quad is that colour. Unset: exactly
///   the main cursor's colour. The text colour then applies under a solid block
///   only: an ordinary colour is used as is, special is the cell's background,
///   and unset leaves the text, as the main cursor does.
///
/// `cell_fg` is called only for a special cursor colour, so a caller can make
/// it a cell lookup without paying for it otherwise. Special is decided by the
/// colour space alone: an RGB or indexed `40` that happens to equal the special
/// code arrives here as `Rgb` and is an ordinary colour.
#[must_use]
pub(crate) fn extra_cursor_cell_look(
    extras: &ExtraCursors,
    cover: ExtraCursorCover,
    main_color: [f32; 4],
    cell_fg: impl FnOnce() -> [f32; 4],
) -> ExtraCursorCellLook {
    let reverse_video = matches!(extras.cursor, ResolvedExtraCursorColor::Special);
    let quad = match extras.cursor {
        ResolvedExtraCursorColor::Special => cell_fg(),
        ResolvedExtraCursorColor::Rgb(r, g, b) => rgb_f32(r, g, b),
        ResolvedExtraCursorColor::Unset => main_color,
    };
    let text = match cover {
        ExtraCursorCover::Thin => None,
        ExtraCursorCover::SolidBlock if reverse_video => Some(ExtraCursorTextColor::CellBackground),
        ExtraCursorCover::SolidBlock => match extras.text {
            ResolvedExtraCursorColor::Rgb(r, g, b) => {
                Some(ExtraCursorTextColor::Color(rgb_f32(r, g, b)))
            }
            ResolvedExtraCursorColor::Special => Some(ExtraCursorTextColor::CellBackground),
            ResolvedExtraCursorColor::Unset => None,
        },
    };
    ExtraCursorCellLook { quad, text }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN_COLOR: [f32; 4] = [0.25, 0.5, 0.75, 1.0];

    // --- the colour table ---

    const CELL_FG: [f32; 4] = [0.5, 0.25, 0.125, 0.5];

    fn pair(text: ResolvedExtraCursorColor, cursor: ResolvedExtraCursorColor) -> ExtraCursors {
        ExtraCursors {
            runs: Box::new([]),
            text,
            cursor,
        }
    }

    fn look(
        text: ResolvedExtraCursorColor,
        cursor: ResolvedExtraCursorColor,
        cover: ExtraCursorCover,
    ) -> ExtraCursorCellLook {
        extra_cursor_cell_look(&pair(text, cursor), cover, MAIN_COLOR, || CELL_FG)
    }

    const UNSET: ResolvedExtraCursorColor = ResolvedExtraCursorColor::Unset;
    const SPECIAL: ResolvedExtraCursorColor = ResolvedExtraCursorColor::Special;
    const TEXT_RGB: ResolvedExtraCursorColor = ResolvedExtraCursorColor::Rgb(255, 0, 51);
    const TEXT_RGB_F: [f32; 4] = [1.0, 0.0, 51.0 / 255.0, 1.0];

    /// Spec case: `40` special draws a block in reverse video and ignores `30`.
    #[test]
    fn a_special_cursor_colour_is_reverse_video_on_a_block_and_ignores_the_text_colour() {
        for text in [UNSET, SPECIAL, TEXT_RGB] {
            let got = look(text, SPECIAL, ExtraCursorCover::SolidBlock);
            assert_eq!(got.quad, CELL_FG, "the cell's own foreground");
            assert_eq!(
                got.text,
                Some(ExtraCursorTextColor::CellBackground),
                "text in the cell's background whatever `30` says"
            );
        }
    }

    /// A beam, underline or hollow takes the cell's foreground and leaves the
    /// text alone, `30` included.
    #[test]
    fn a_special_cursor_colour_on_a_thin_cursor_takes_the_foreground_and_leaves_the_text() {
        for text in [UNSET, SPECIAL, TEXT_RGB] {
            let got = look(text, SPECIAL, ExtraCursorCover::Thin);
            assert_eq!(got.quad, CELL_FG);
            assert_eq!(got.text, None);
        }
    }

    /// Spec case: `30` special with an ordinary `40` puts the cell's background
    /// on its text.
    #[test]
    fn a_special_text_colour_over_an_ordinary_cursor_colour_is_the_cell_background() {
        for cursor in [UNSET, TEXT_RGB] {
            let got = look(SPECIAL, cursor, ExtraCursorCover::SolidBlock);
            assert_eq!(got.text, Some(ExtraCursorTextColor::CellBackground));
        }
    }

    /// Spec case: `30` as an ordinary colour recolours the text under a block.
    #[test]
    fn an_ordinary_text_colour_recolours_the_text_under_a_block_only() {
        let block = look(TEXT_RGB, UNSET, ExtraCursorCover::SolidBlock);
        assert_eq!(block.text, Some(ExtraCursorTextColor::Color(TEXT_RGB_F)));
        let thin = look(TEXT_RGB, UNSET, ExtraCursorCover::Thin);
        assert_eq!(thin.text, None, "a beam leaves the glyph alone");
    }

    /// Spec case: unset is exactly the main cursor's colours, which do not
    /// recolour text.
    #[test]
    fn an_unset_pair_is_exactly_the_main_cursors_colours() {
        for cover in [ExtraCursorCover::SolidBlock, ExtraCursorCover::Thin] {
            let got = look(UNSET, UNSET, cover);
            assert_eq!(got.quad, MAIN_COLOR);
            assert_eq!(got.text, None);
        }
    }

    #[test]
    fn an_ordinary_cursor_colour_is_used_as_is() {
        let got = look(
            UNSET,
            ResolvedExtraCursorColor::Rgb(255, 0, 51),
            ExtraCursorCover::Thin,
        );
        assert_eq!(got.quad, TEXT_RGB_F);
    }

    /// `40` sent as `2:0:0:1` or `5:1` reaches the draw as an ordinary
    /// colour (`Rgb`), whatever its value: only the colour space makes
    /// special. The cell's own foreground is not consulted for it.
    #[test]
    fn a_colour_whose_value_equals_the_special_code_is_ordinary() {
        let palette_one = ResolvedExtraCursorColor::Rgb(0xcd, 0, 0);
        for cursor in [ResolvedExtraCursorColor::Rgb(0, 0, 1), palette_one] {
            let got = extra_cursor_cell_look(
                &pair(UNSET, cursor),
                ExtraCursorCover::SolidBlock,
                MAIN_COLOR,
                unreachable_fg,
            );
            assert_ne!(got.quad, unreachable_fg(), "the cell is not consulted");
            assert_eq!(got.text, None, "`30` unset leaves the text under it");
            let with_text = extra_cursor_cell_look(
                &pair(TEXT_RGB, cursor),
                ExtraCursorCover::SolidBlock,
                MAIN_COLOR,
                unreachable_fg,
            );
            assert_eq!(
                with_text.text,
                Some(ExtraCursorTextColor::Color(TEXT_RGB_F)),
                "`30` still applies: the cursor is not reverse video"
            );
        }
    }

    /// Stands for the cell lookup an ordinary colour must never trigger.
    fn unreachable_fg() -> [f32; 4] {
        [9.0; 4]
    }

    #[test]
    fn the_cover_of_an_appearance_is_a_solid_block_only_for_block_styles() {
        for (appearance, cover) in [
            (
                CursorAppearance::Solid(CursorVisualStyle::BlockCursorBlink),
                ExtraCursorCover::SolidBlock,
            ),
            (
                CursorAppearance::Solid(CursorVisualStyle::BlockCursorSteady),
                ExtraCursorCover::SolidBlock,
            ),
            (
                CursorAppearance::Solid(CursorVisualStyle::VerticalLineCursorSteady),
                ExtraCursorCover::Thin,
            ),
            (
                CursorAppearance::Solid(CursorVisualStyle::UnderlineCursorBlink),
                ExtraCursorCover::Thin,
            ),
            (CursorAppearance::Hollow, ExtraCursorCover::Thin),
        ] {
            assert_eq!(ExtraCursorCover::of(&appearance), cover, "{appearance:?}");
        }
    }
}
