// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Typed commands of the kitty multiple-cursors protocol
//! (`CSI > SHAPE ; TYPE:COORDS ... SP q`).
//!
//! The protocol lets an application draw extra cursors on cells of the screen,
//! recolour them with one shared colour pair, and query what is set. This
//! module holds only the parsed shape of a request; the parser lives in the
//! terminal-emulator crate and the state and replies in the terminal handler.
//!
//! Coordinates are carried exactly as written on the wire: 1-based screen
//! coordinates, with a missing or empty number stored as `0`. Nothing here
//! expands a rectangle or the full screen into cells, because the screen size
//! is not known to the parser. Clipping to the screen is the handler's job.
//!
//! Reference: the kitty multiple-cursors protocol specification
//! (<https://sw.kovidgoyal.net/kitty/multiple-cursors-protocol/>).

/// The shape an extra cursor is drawn with.
///
/// The wire values are the `SHAPE` parameter of the protocol: `1` block, `2`
/// beam, `3` underline and `29` follow the main cursor's shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtraCursorShape {
    /// Wire value `1`: a filled block.
    Block,
    /// Wire value `2`: a vertical bar.
    Beam,
    /// Wire value `3`: an underline.
    Underline,
    /// Wire value `29`: the shape of the main cursor, tracked live.
    FollowMain,
}

impl ExtraCursorShape {
    /// The shape for a `SHAPE` wire value, or `None` if it is not one of
    /// `1`, `2`, `3` and `29`.
    #[must_use]
    pub const fn from_wire(value: usize) -> Option<Self> {
        match value {
            1 => Some(Self::Block),
            2 => Some(Self::Beam),
            3 => Some(Self::Underline),
            29 => Some(Self::FollowMain),
            _ => None,
        }
    }

    /// The `SHAPE` wire value of this shape.
    #[must_use]
    pub const fn wire_value(self) -> usize {
        match self {
            Self::Block => 1,
            Self::Beam => 2,
            Self::Underline => 3,
            Self::FollowMain => 29,
        }
    }
}

/// What a shape request does to the cells it names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiCursorAction {
    /// Wire value `0`: remove the extra cursors on the named cells.
    Clear,
    /// Wire values `1`, `2`, `3` and `29`: put an extra cursor of this shape on
    /// each named cell.
    Set(ExtraCursorShape),
}

/// One coordinate group of a shape request: which cells it names.
///
/// Numbers are the raw 1-based wire values; a missing or empty number is `0`,
/// which lies outside the screen. A rectangle is stored unclipped: the handler
/// clips it to its intersection with the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorTarget {
    /// Coordinate type `0`: the position of the main cursor. The handler reads
    /// the position when the request is applied.
    MainCursor,
    /// Coordinate type `2`: one cell, as `y:x`.
    Point {
        /// 1-based row.
        row: usize,
        /// 1-based column.
        col: usize,
    },
    /// Coordinate type `4` with four numbers: the inclusive rectangle
    /// `top:left:bottom:right`.
    Rect {
        /// 1-based top row.
        top: usize,
        /// 1-based left column.
        left: usize,
        /// 1-based bottom row.
        bottom: usize,
        /// 1-based right column.
        right: usize,
    },
    /// Coordinate type `4` with no numbers (or fewer than four): every cell of
    /// the screen.
    FullScreen,
}

/// A colour of the shared extra-cursor colour pair.
///
/// The wire form is a colour space followed by its values: `0` unset, `1`
/// special, `2` sRGB (`2:R:G:B`) and `5` indexed (`5:N`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtraCursorColor {
    /// Colour space `0`: use the main cursor's colours.
    Unset,
    /// Colour space `1`: the special colour. For the cursor colour it draws the
    /// cell in reverse video; for the text colour it takes the cell background.
    Special,
    /// Colour space `2`: an sRGB colour, each component masked to 8 bits.
    Rgb(u8, u8, u8),
    /// Colour space `5`: a palette index, masked to 8 bits.
    Indexed(u8),
}

/// One horizontal run of extra cursors of one shape.
///
/// Rows and columns are 0-based screen coordinates, the same system as the
/// main cursor's position; both ends of the run are inclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtraCursorRun {
    /// Screen row.
    pub row: usize,
    /// First column of the run.
    pub left: usize,
    /// Last column of the run.
    pub right: usize,
    /// The shape every cell of the run has.
    pub shape: ExtraCursorShape,
}

/// A colour of the shared pair after the palette has been applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedExtraCursorColor {
    /// Use the main cursor's colours.
    Unset,
    /// The protocol's special colour space: reverse video for the cursor, the
    /// cell background for the text.
    Special,
    /// A concrete colour: an sRGB value, or a palette entry already looked up.
    Rgb(u8, u8, u8),
}

/// The extra cursors of a snapshot with their colour pair resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtraCursors {
    /// The runs, row by row and left to right.
    pub runs: Box<[ExtraCursorRun]>,
    /// Colour of the text under an extra cursor.
    pub text: ResolvedExtraCursorColor,
    /// Colour of the extra cursor itself.
    pub cursor: ResolvedExtraCursorColor,
}

impl ExtraCursors {
    /// No extra cursors and both colours unset.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            runs: Box::new([]),
            text: ResolvedExtraCursorColor::Unset,
            cursor: ResolvedExtraCursorColor::Unset,
        }
    }

    /// Whether there is no extra cursor to draw.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }
}

/// Which colour of the shared pair a colour request sets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtraCursorColorTarget {
    /// Wire value `30`: the colour of the text under an extra cursor.
    Text,
    /// Wire value `40`: the colour of the extra cursor itself.
    Cursor,
}

impl ExtraCursorColorTarget {
    /// The `WHICH` wire value of this colour.
    #[must_use]
    pub const fn wire_value(self) -> usize {
        match self {
            Self::Text => 30,
            Self::Cursor => 40,
        }
    }
}

/// A query of the protocol. The reply is written to the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MultiCursorQuery {
    /// `CSI > SP q`: which shapes and queries the terminal supports.
    Support,
    /// `CSI > 100 SP q`: the extra cursors currently set.
    Cursors,
    /// `CSI > 101 SP q`: the shared colour pair.
    Colors,
}

/// A parsed multiple-cursors request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MultiCursorCommand {
    /// Set or clear extra cursors on the cells the targets name, in order.
    SetShape {
        /// What to do to the named cells.
        action: MultiCursorAction,
        /// The coordinate groups, in wire order. Never empty.
        targets: Vec<CursorTarget>,
    },
    /// Set one colour of the shared pair.
    SetColor {
        /// Which colour of the pair.
        which: ExtraCursorColorTarget,
        /// The colour to store.
        color: ExtraCursorColor,
    },
    /// Ask the terminal a question.
    Query(MultiCursorQuery),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shape_wire_values_round_trip() {
        for (value, shape) in [
            (1, ExtraCursorShape::Block),
            (2, ExtraCursorShape::Beam),
            (3, ExtraCursorShape::Underline),
            (29, ExtraCursorShape::FollowMain),
        ] {
            assert_eq!(ExtraCursorShape::from_wire(value), Some(shape));
            assert_eq!(shape.wire_value(), value);
        }
    }

    #[test]
    fn shape_rejects_every_other_wire_value() {
        for value in [0, 4, 28, 30, 40, 100, 101, usize::MAX] {
            assert_eq!(ExtraCursorShape::from_wire(value), None, "value {value}");
        }
    }

    #[test]
    fn color_target_wire_values() {
        assert_eq!(ExtraCursorColorTarget::Text.wire_value(), 30);
        assert_eq!(ExtraCursorColorTarget::Cursor.wire_value(), 40);
    }
}
