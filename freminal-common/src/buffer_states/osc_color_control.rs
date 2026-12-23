// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Types for kitty's colour-control sequence, `OSC 21`: one sequence sets,
//! queries or resets any number of named colours and palette entries.
//!
//! See <https://sw.kovidgoyal.net/kitty/color-stack/>, "Setting and querying
//! colors".

use crate::colors::{DynamicColorSlot, TransparentBackgroundColor, TransparentColorIndex};

/// A palette entry as an `OSC 21` item named it.
///
/// The decimal key may carry leading zeros (`007` names entry 7). The reply
/// echoes a key exactly as it was received, so the zeros are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteKey {
    /// The palette entry.
    pub index: u8,
    /// How many `0` characters came before the significant digits. An all-zero
    /// key counts its last digit as the significant one: `0` has none, `000`
    /// has two. The key text is [`Self::leading_zeros`] zeros, then the
    /// decimal `index`.
    pub leading_zeros: usize,
}

impl PaletteKey {
    /// A key written without leading zeros.
    #[must_use]
    pub const fn plain(index: u8) -> Self {
        Self {
            index,
            leading_zeros: 0,
        }
    }

    /// The key as the sender wrote it.
    #[must_use]
    pub fn text(self) -> String {
        format!("{}{}", "0".repeat(self.leading_zeros), self.index)
    }
}

/// A transparent background colour slot as an `OSC 21` item named it.
///
/// Like a palette key, the digit may carry leading zeros
/// (`transparent_background_color007` names slot 7), and the reply echoes the
/// key exactly as it was received.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TransparentKey {
    /// The slot.
    pub index: TransparentColorIndex,
    /// How many `0` characters came between the key name and the slot digit.
    pub leading_zeros: usize,
}

impl TransparentKey {
    /// The key name every transparent background key starts with.
    pub const PREFIX: &'static str = "transparent_background_color";

    /// A key written without leading zeros.
    #[must_use]
    pub const fn plain(index: TransparentColorIndex) -> Self {
        Self {
            index,
            leading_zeros: 0,
        }
    }

    /// The key as the sender wrote it.
    #[must_use]
    pub fn text(self) -> String {
        format!(
            "{}{}{}",
            Self::PREFIX,
            "0".repeat(self.leading_zeros),
            self.index.get()
        )
    }
}

/// The colour an `OSC 21` item names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorControlKey {
    /// A named dynamic colour: `foreground`, `background`, `cursor`,
    /// `cursor_text`, `selection_background`, `selection_foreground` or
    /// `visual_bell`.
    Slot(DynamicColorSlot),
    /// An entry of the 256-colour palette, named by its decimal index.
    Palette(PaletteKey),
    /// A transparent background colour slot: `transparent_background_color1`
    /// to `transparent_background_color7`, with optional leading zeros on the
    /// digit.
    TransparentBackground(TransparentKey),
}

/// What an `OSC 21` item asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorControlOp {
    /// `key=?`: report the current colour.
    Query,
    /// `key=<colour>`: set the colour. Any `@alpha` suffix has been discarded.
    Set((u8, u8, u8)),
    /// `key=<colour>[@alpha]` on a transparent background key: the colour with
    /// its opacity. Unlike [`Self::Set`], the `@alpha` suffix is kept.
    SetTransparent(TransparentBackgroundColor),
    /// `key=` with an empty value: use the dynamic colour (the colour the
    /// terminal derives itself, such as the foreground for the cursor).
    Dynamic,
    /// `key` with no `=`: restore the colour to the value it had at startup.
    Reset,
}

/// One `key[=value]` item of an `OSC 21` sequence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ColorControlItem {
    /// A key freminal supports, with what is asked of it.
    Known {
        /// The colour named.
        key: ColorControlKey,
        /// What to do with it.
        op: ColorControlOp,
    },
    /// A key freminal does not recognise. Holds the raw key bytes, which the
    /// reply echoes back as `unknown=<unpadded base64>`. The value that
    /// followed the key is irrelevant: an unknown key is always reported.
    Unknown(Box<[u8]>),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_compare_by_content() {
        let a = ColorControlItem::Known {
            key: ColorControlKey::Palette(PaletteKey::plain(3)),
            op: ColorControlOp::Set((1, 2, 3)),
        };
        assert_eq!(a, a.clone());
        assert_ne!(
            a,
            ColorControlItem::Known {
                key: ColorControlKey::Palette(PaletteKey::plain(3)),
                op: ColorControlOp::Reset,
            }
        );
        assert_eq!(
            ColorControlItem::Unknown(Box::from(&b"abc"[..])),
            ColorControlItem::Unknown(Box::from(&b"abc"[..]))
        );
    }

    #[test]
    fn a_palette_key_with_different_leading_zeros_is_a_different_key() {
        let plain = PaletteKey::plain(7);
        let padded = PaletteKey {
            index: 7,
            leading_zeros: 2,
        };
        assert_ne!(plain, padded);
        assert_eq!(plain.index, padded.index);
    }

    #[test]
    fn the_key_text_is_the_leading_zeros_then_the_decimal_index() {
        let key = |index, leading_zeros| PaletteKey {
            index,
            leading_zeros,
        };
        assert_eq!(key(0, 0).text(), "0");
        assert_eq!(key(0, 2).text(), "000");
        assert_eq!(key(7, 2).text(), "007");
        assert_eq!(key(255, 2).text(), "00255");
        assert_eq!(PaletteKey::plain(42).text(), "42");
    }

    #[test]
    fn a_transparent_key_text_is_the_name_the_leading_zeros_and_the_digit() {
        let index = TransparentColorIndex::new(7).expect("7 is a slot");
        assert_eq!(
            TransparentKey::plain(index).text(),
            "transparent_background_color7"
        );
        assert_eq!(
            TransparentKey {
                index,
                leading_zeros: 2
            }
            .text(),
            "transparent_background_color007"
        );
    }
}
