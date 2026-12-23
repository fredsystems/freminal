// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! [`CellRelativeColor`]: a colour that may be taken from the cell it is
//! drawn on.

/// A colour that may be taken from the cell it is drawn on.
///
/// These are kitty's "dynamic" colours: reverse-video selection, or a cursor
/// drawn in its cell's colours. The cell is only known at draw time, so the
/// choice is kept until then.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CellRelativeColor {
    /// An explicit colour, independent of the cell.
    Fixed((u8, u8, u8)),
    /// The foreground colour of the cell.
    CellForeground,
    /// The background colour of the cell.
    CellBackground,
}

impl CellRelativeColor {
    /// The concrete colour for a cell drawn with `cell_foreground` on
    /// `cell_background`.
    #[must_use]
    pub const fn resolve(
        self,
        cell_foreground: (u8, u8, u8),
        cell_background: (u8, u8, u8),
    ) -> (u8, u8, u8) {
        match self {
            Self::Fixed(rgb) => rgb,
            Self::CellForeground => cell_foreground,
            Self::CellBackground => cell_background,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FG: (u8, u8, u8) = (1, 2, 3);
    const BG: (u8, u8, u8) = (4, 5, 6);

    #[test]
    fn fixed_ignores_the_cell() {
        assert_eq!(
            CellRelativeColor::Fixed((9, 9, 9)).resolve(FG, BG),
            (9, 9, 9)
        );
    }

    #[test]
    fn cell_foreground_takes_the_cell_foreground() {
        assert_eq!(CellRelativeColor::CellForeground.resolve(FG, BG), FG);
    }

    #[test]
    fn cell_background_takes_the_cell_background() {
        assert_eq!(CellRelativeColor::CellBackground.resolve(FG, BG), BG);
    }
}
