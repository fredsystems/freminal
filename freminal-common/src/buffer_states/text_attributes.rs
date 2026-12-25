// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Packed per-cell text attributes.

use core::fmt;

use crate::buffer_states::fonts::{BlinkState, Concealment, FontDecorationFlags, FontWeight};

/// Font weight, font decorations, blink state and concealment, packed into
/// three bytes.
///
/// The three bytes are a little-endian 24-bit word:
///
/// ```text
/// Bits 0–15:  FontDecorationFlags (see its own layout)
/// Bit  16:    weight (0 = Normal, 1 = Bold)
/// Bits 17–18: blink (0 = None, 1 = Slow, 2 = Fast)
/// Bit  19:    concealment (0 = Visible, 1 = Concealed)
/// Bits 20–23: spare, always zero
/// ```
///
/// The all-zero word is the default: normal weight, no decorations, no
/// blink, visible. Alignment is one byte, so embedding this type never adds padding to
/// the structure that holds it.
#[derive(Clone, Copy, Eq)]
pub struct TextAttributes([u8; 3]);

impl TextAttributes {
    /// The all-zero word: normal weight, no decorations, no blink.
    pub const DEFAULT: Self = Self([0; 3]);

    const WEIGHT_BOLD: u8 = 0b0000_0001;
    const BLINK_SHIFT: u8 = 1;
    const BLINK_MASK: u8 = 0b0000_0110;
    const CONCEALED: u8 = 0b0000_1000;

    #[inline]
    const fn widened(self) -> u32 {
        u32::from_le_bytes([self.0[0], self.0[1], self.0[2], 0])
    }

    /// Build a packed word from its three fields.
    #[inline]
    #[must_use]
    pub const fn new(
        weight: FontWeight,
        decorations: FontDecorationFlags,
        blink: BlinkState,
    ) -> Self {
        let mut attrs = Self([0; 3]);
        attrs.set_decorations(decorations);
        attrs.set_font_weight(weight);
        attrs.set_blink(blink);
        attrs
    }

    /// The font weight.
    #[inline]
    #[must_use]
    pub const fn font_weight(self) -> FontWeight {
        if self.0[2] & Self::WEIGHT_BOLD == 0 {
            FontWeight::Normal
        } else {
            FontWeight::Bold
        }
    }

    /// Replace the font weight, leaving every other field untouched.
    #[inline]
    pub const fn set_font_weight(&mut self, weight: FontWeight) {
        let bit = match weight {
            FontWeight::Normal => 0,
            FontWeight::Bold => Self::WEIGHT_BOLD,
        };
        self.0[2] = (self.0[2] & !Self::WEIGHT_BOLD) | bit;
    }

    /// The blink state.
    #[inline]
    #[must_use]
    pub const fn blink(self) -> BlinkState {
        match (self.0[2] & Self::BLINK_MASK) >> Self::BLINK_SHIFT {
            1 => BlinkState::Slow,
            2 => BlinkState::Fast,
            _ => BlinkState::None,
        }
    }

    /// Replace the blink state, leaving every other field untouched.
    #[inline]
    pub const fn set_blink(&mut self, blink: BlinkState) {
        let value = match blink {
            BlinkState::None => 0,
            BlinkState::Slow => 1,
            BlinkState::Fast => 2,
        };
        self.0[2] = (self.0[2] & !Self::BLINK_MASK) | (value << Self::BLINK_SHIFT);
    }

    /// Whether the text is concealed (SGR 8).
    #[inline]
    #[must_use]
    pub const fn concealment(self) -> Concealment {
        if self.0[2] & Self::CONCEALED == 0 {
            Concealment::Visible
        } else {
            Concealment::Concealed
        }
    }

    /// Replace the concealment, leaving every other field untouched.
    #[inline]
    pub const fn set_concealment(&mut self, concealment: Concealment) {
        let bit = match concealment {
            Concealment::Visible => 0,
            Concealment::Concealed => Self::CONCEALED,
        };
        self.0[2] = (self.0[2] & !Self::CONCEALED) | bit;
    }

    /// The font decorations.
    #[inline]
    #[must_use]
    pub const fn decorations(self) -> FontDecorationFlags {
        FontDecorationFlags::from_raw_bits(u16::from_le_bytes([self.0[0], self.0[1]]))
    }

    /// Replace the font decorations, leaving every other field untouched.
    #[inline]
    pub const fn set_decorations(&mut self, decorations: FontDecorationFlags) {
        let bytes = decorations.bits().to_le_bytes();
        self.0[0] = bytes[0];
        self.0[1] = bytes[1];
    }

    /// Edit the font decorations in place.
    #[inline]
    pub fn modify_decorations(&mut self, edit: impl FnOnce(&mut FontDecorationFlags)) {
        let mut decorations = self.decorations();
        edit(&mut decorations);
        self.set_decorations(decorations);
    }
}

impl Default for TextAttributes {
    #[inline]
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl PartialEq for TextAttributes {
    /// Two loads and two compares: the decorations as one 16-bit word, then
    /// the byte holding weight, blink and concealment.
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        u16::from_le_bytes([self.0[0], self.0[1]]) == u16::from_le_bytes([other.0[0], other.0[1]])
            && self.0[2] == other.0[2]
    }
}

impl core::hash::Hash for TextAttributes {
    #[inline]
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        self.widened().hash(state);
    }
}

impl fmt::Debug for TextAttributes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextAttributes")
            .field("font_weight", &self.font_weight())
            .field("decorations", &self.decorations())
            .field("blink", &self.blink())
            .field("concealment", &self.concealment())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::fonts::{FontDecorations, UnderlineStyle};

    const WEIGHTS: [FontWeight; 2] = [FontWeight::Normal, FontWeight::Bold];
    const BLINKS: [BlinkState; 3] = [BlinkState::None, BlinkState::Slow, BlinkState::Fast];
    const STYLES: [UnderlineStyle; 6] = [
        UnderlineStyle::None,
        UnderlineStyle::Single,
        UnderlineStyle::Double,
        UnderlineStyle::Curly,
        UnderlineStyle::Dotted,
        UnderlineStyle::Dashed,
    ];
    const SIMPLE: [FontDecorations; 3] = [
        FontDecorations::Italic,
        FontDecorations::Faint,
        FontDecorations::Strikethrough,
    ];

    fn every_decoration_set() -> Vec<FontDecorationFlags> {
        let mut sets = Vec::new();
        for style in STYLES {
            for mask in 0..(1u8 << SIMPLE.len()) {
                let mut flags = FontDecorationFlags::empty();
                flags.set_underline_style(style);
                for (i, dec) in SIMPLE.iter().enumerate() {
                    if mask & (1 << i) != 0 {
                        flags.insert(*dec);
                    }
                }
                sets.push(flags);
            }
        }
        sets
    }

    #[test]
    fn size_is_three_bytes_with_byte_alignment() {
        assert_eq!(size_of::<TextAttributes>(), 3);
        assert_eq!(align_of::<TextAttributes>(), 1);
    }

    #[test]
    fn default_is_all_zero_and_decodes_to_defaults() {
        let attrs = TextAttributes::default();
        assert_eq!(attrs.0, [0, 0, 0]);
        assert_eq!(attrs.font_weight(), FontWeight::Normal);
        assert_eq!(attrs.blink(), BlinkState::None);
        assert!(attrs.decorations().is_empty());
        assert_eq!(
            attrs,
            TextAttributes::new(
                FontWeight::default(),
                FontDecorationFlags::default(),
                BlinkState::default()
            )
        );
    }

    #[test]
    fn weight_does_not_bleed_into_other_fields() {
        for decorations in every_decoration_set() {
            for blink in BLINKS {
                let mut attrs = TextAttributes::new(FontWeight::Normal, decorations, blink);
                for weight in WEIGHTS {
                    attrs.set_font_weight(weight);
                    assert_eq!(attrs.font_weight(), weight);
                    assert_eq!(attrs.decorations(), decorations);
                    assert_eq!(attrs.blink(), blink);
                }
            }
        }
    }

    #[test]
    fn blink_does_not_bleed_into_other_fields() {
        for decorations in every_decoration_set() {
            for weight in WEIGHTS {
                let mut attrs = TextAttributes::new(weight, decorations, BlinkState::None);
                for blink in BLINKS {
                    attrs.set_blink(blink);
                    assert_eq!(attrs.blink(), blink);
                    assert_eq!(attrs.decorations(), decorations);
                    assert_eq!(attrs.font_weight(), weight);
                }
            }
        }
    }

    #[test]
    fn decorations_do_not_bleed_into_other_fields() {
        for weight in WEIGHTS {
            for blink in BLINKS {
                let mut attrs = TextAttributes::new(weight, FontDecorationFlags::empty(), blink);
                for decorations in every_decoration_set() {
                    attrs.set_decorations(decorations);
                    assert_eq!(attrs.decorations(), decorations);
                    assert_eq!(attrs.font_weight(), weight);
                    assert_eq!(attrs.blink(), blink);
                }
                attrs.set_decorations(FontDecorationFlags::empty());
                assert_eq!(
                    attrs,
                    TextAttributes::new(weight, FontDecorationFlags::empty(), blink)
                );
            }
        }
    }

    #[test]
    fn modify_decorations_edits_only_decorations() {
        let mut attrs = TextAttributes::new(
            FontWeight::Bold,
            FontDecorationFlags::empty(),
            BlinkState::Fast,
        );
        attrs.modify_decorations(|d| {
            d.insert(FontDecorations::Italic);
            d.set_underline_style(UnderlineStyle::Curly);
        });
        assert!(attrs.decorations().contains(FontDecorations::Italic));
        assert_eq!(attrs.decorations().underline_style(), UnderlineStyle::Curly);
        assert_eq!(attrs.font_weight(), FontWeight::Bold);
        assert_eq!(attrs.blink(), BlinkState::Fast);
    }

    #[test]
    fn all_sixteen_decoration_bits_are_preserved() {
        for raw in [
            0xFFFF_u16, 0x8000, 0x0040, 0xFFC0, 0x5555, 0xAAAA, 0x00FF, 0xFF00,
        ] {
            let flags = FontDecorationFlags::from_raw_bits(raw);
            let mut attrs = TextAttributes::default();
            attrs.set_font_weight(FontWeight::Bold);
            attrs.set_blink(BlinkState::Slow);
            attrs.set_decorations(flags);
            assert_eq!(attrs.decorations().bits(), raw);
            assert_eq!(attrs.font_weight(), FontWeight::Bold);
            assert_eq!(attrs.blink(), BlinkState::Slow);
        }
    }

    #[test]
    fn spare_bits_stay_zero() {
        let attrs = TextAttributes::new(
            FontWeight::Bold,
            FontDecorationFlags::from_raw_bits(0xFFFF),
            BlinkState::Fast,
        );
        assert_eq!(attrs.0[2] & 0b1111_0000, 0);
    }

    #[test]
    fn concealment_defaults_to_visible_and_does_not_bleed_into_other_fields() {
        assert_eq!(TextAttributes::DEFAULT.concealment(), Concealment::Visible);
        for decorations in every_decoration_set() {
            for weight in WEIGHTS {
                for blink in BLINKS {
                    let mut attrs = TextAttributes::new(weight, decorations, blink);
                    let plain = attrs;
                    attrs.set_concealment(Concealment::Concealed);
                    assert_eq!(attrs.concealment(), Concealment::Concealed);
                    assert_eq!(attrs.decorations(), decorations);
                    assert_eq!(attrs.font_weight(), weight);
                    assert_eq!(attrs.blink(), blink);
                    assert_ne!(attrs, plain, "concealment is part of equality");
                    attrs.set_concealment(Concealment::Visible);
                    assert_eq!(attrs, plain);
                }
            }
        }
    }

    #[test]
    fn the_other_setters_leave_concealment_alone() {
        let mut attrs = TextAttributes::DEFAULT;
        attrs.set_concealment(Concealment::Concealed);
        attrs.set_font_weight(FontWeight::Bold);
        attrs.set_blink(BlinkState::Fast);
        attrs.set_decorations(FontDecorationFlags::from_raw_bits(0xFFFF));
        assert_eq!(attrs.concealment(), Concealment::Concealed);
    }

    #[test]
    fn debug_prints_decoded_fields() {
        let attrs = TextAttributes::new(
            FontWeight::Bold,
            FontDecorationFlags::empty(),
            BlinkState::Slow,
        );
        let dbg = format!("{attrs:?}");
        assert!(dbg.contains("Bold"), "{dbg}");
        assert!(dbg.contains("Slow"), "{dbg}");
        assert!(dbg.contains("Visible"), "{dbg}");
    }
}
