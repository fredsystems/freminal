// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The width of a terminal cell and where that width came from.

/// How many columns a cell's text occupies.
///
/// A cell never spans more than two columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CellWidth {
    /// One column.
    Single,
    /// Two columns.
    Double,
}

impl CellWidth {
    /// The number of columns this width covers.
    #[must_use]
    pub const fn columns(self) -> usize {
        match self {
            Self::Single => 1,
            Self::Double => 2,
        }
    }
}

/// Where a cell's width came from.
///
/// A cell whose width was chosen explicitly by the application is never
/// adjusted by the variation-selector and spacing-mark rules; those only apply
/// to a width the terminal derived from the text itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WidthSource {
    /// The width follows from the cell's text.
    #[default]
    Natural,
    /// The application set the width.
    Explicit,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_matches_the_variant() {
        assert_eq!(CellWidth::Single.columns(), 1);
        assert_eq!(CellWidth::Double.columns(), 2);
    }

    #[test]
    fn width_source_defaults_to_natural() {
        assert_eq!(WidthSource::default(), WidthSource::Natural);
    }
}
