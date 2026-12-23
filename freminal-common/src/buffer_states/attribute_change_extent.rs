// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! DECSACE: which cells a rectangular attribute change touches.

/// Which cells DECCARA changes, as selected by DECSACE (`CSI Ps * x`).
///
/// VT510 DECSACE: `Ps` 0 (the default) and 1 select a stream of character
/// positions running from the first corner to the second, wrapping at the
/// screen edges; `Ps` 2 selects the exact rectangle. xterm (`ctlseqs`) treats
/// only 2 as the rectangle, and every other value as the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AttributeChangeExtent {
    /// The stream of positions from the first corner to the second, wrapping
    /// at the screen edges (the power-on default).
    #[default]
    Stream,
    /// Exactly the rectangle the two corners span.
    Rectangle,
}

impl AttributeChangeExtent {
    /// Interpret a DECSACE `Ps`: 2 is the rectangle; an absent parameter, 0, 1
    /// and every other value are the stream.
    #[must_use]
    pub const fn from_param(value: Option<usize>) -> Self {
        match value {
            Some(2) => Self::Rectangle,
            _ => Self::Stream,
        }
    }

    /// The `Ps` a DECRQSS reply carries for this selection, in DEC's
    /// numbering: 0 for the stream, 2 for the rectangle.
    #[must_use]
    pub const fn report_param(self) -> u8 {
        match self {
            Self::Stream => 0,
            Self::Rectangle => 2,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_param_two_is_rectangle() {
        assert_eq!(
            AttributeChangeExtent::from_param(Some(2)),
            AttributeChangeExtent::Rectangle
        );
    }

    #[test]
    fn from_param_everything_else_is_stream() {
        for value in [None, Some(0), Some(1), Some(3), Some(usize::MAX)] {
            assert_eq!(
                AttributeChangeExtent::from_param(value),
                AttributeChangeExtent::Stream,
                "param {value:?}"
            );
        }
    }

    #[test]
    fn report_param_uses_dec_numbering() {
        assert_eq!(AttributeChangeExtent::Stream.report_param(), 0);
        assert_eq!(AttributeChangeExtent::Rectangle.report_param(), 2);
    }

    #[test]
    fn default_is_stream() {
        assert_eq!(
            AttributeChangeExtent::default(),
            AttributeChangeExtent::Stream
        );
    }
}
