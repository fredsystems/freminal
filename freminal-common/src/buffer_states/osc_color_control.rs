// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Types for kitty's colour-control sequence, `OSC 21`: one sequence sets,
//! queries or resets any number of named colours and palette entries.
//!
//! See <https://sw.kovidgoyal.net/kitty/color-stack/>, "Setting and querying
//! colors".

use crate::colors::DynamicColorSlot;

/// The colour an `OSC 21` item names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorControlKey {
    /// A named dynamic colour: `foreground`, `background`, `cursor`,
    /// `cursor_text`, `selection_background`, `selection_foreground` or
    /// `visual_bell`.
    Slot(DynamicColorSlot),
    /// An entry of the 256-colour palette, named by its decimal index.
    Palette(u8),
}

/// What an `OSC 21` item asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorControlOp {
    /// `key=?`: report the current colour.
    Query,
    /// `key=<colour>`: set the colour. Any `@alpha` suffix has been discarded.
    Set((u8, u8, u8)),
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
            key: ColorControlKey::Palette(3),
            op: ColorControlOp::Set((1, 2, 3)),
        };
        assert_eq!(a, a.clone());
        assert_ne!(
            a,
            ColorControlItem::Known {
                key: ColorControlKey::Palette(3),
                op: ColorControlOp::Reset,
            }
        );
        assert_eq!(
            ColorControlItem::Unknown(Box::from(&b"abc"[..])),
            ColorControlItem::Unknown(Box::from(&b"abc"[..]))
        );
    }
}
