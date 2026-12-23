// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The dynamic-colour slots ([`DynamicColorSlot`]), the state of one slot
//! ([`ColorSetting`]) and the per-slot runtime overrides
//! ([`DynamicColorOverrides`]) set by OSC 10/11/12/17/19 and kitty's OSC 21.

/// Number of dynamic-colour slots.
const SLOT_COUNT: usize = 7;

/// What one dynamic-colour slot is currently set to.
///
/// See <https://sw.kovidgoyal.net/kitty/color-stack/#setting-and-querying-colors>.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ColorSetting {
    /// The value the slot has when never set: the theme's colour or the
    /// built-in behaviour for that slot.
    #[default]
    Default,
    /// An explicit colour.
    Fixed((u8, u8, u8)),
    /// Kitty OSC 21's empty value: a colour chosen per cell at draw time.
    Dynamic,
}

/// The dynamic-colour slots freminal supports: the xterm slots (OSC 10, 11,
/// 12, 17, 19) and the two that only kitty's OSC 21 can set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DynamicColorSlot {
    /// Default foreground colour (OSC 10).
    Foreground,
    /// Default background colour (OSC 11).
    Background,
    /// Text cursor colour (OSC 12).
    Cursor,
    /// Selection (highlight) background colour (OSC 17).
    SelectionBackground,
    /// Selection (highlight) foreground colour (OSC 19).
    SelectionForeground,
    /// Colour of the text under the cursor; settable only by OSC 21
    /// `cursor_text`.
    CursorText,
    /// Colour of the visual bell flash; settable only by OSC 21
    /// `visual_bell`.
    VisualBell,
}

impl DynamicColorSlot {
    /// Every slot, xterm slots first in OSC-code order.
    pub const ALL: [Self; SLOT_COUNT] = [
        Self::Foreground,
        Self::Background,
        Self::Cursor,
        Self::SelectionBackground,
        Self::SelectionForeground,
        Self::CursorText,
        Self::VisualBell,
    ];

    /// The OSC number that *sets* this slot (10, 11, 12, 17 or 19), or
    /// `None` for the slots only OSC 21 can set.
    ///
    /// The matching reset codes (110, 111, 112, 117, 119) are not
    /// represented here.
    #[must_use]
    pub const fn osc_code(self) -> Option<u16> {
        match self {
            Self::Foreground => Some(10),
            Self::Background => Some(11),
            Self::Cursor => Some(12),
            Self::SelectionBackground => Some(17),
            Self::SelectionForeground => Some(19),
            Self::CursorText | Self::VisualBell => None,
        }
    }

    /// The slot set by OSC `code`, or `None` if `code` is not one of the
    /// set codes 10, 11, 12, 17, 19.
    ///
    /// The reset codes (110, 111, 112, 117, 119) are deliberately rejected.
    #[must_use]
    pub const fn from_osc_code(code: u16) -> Option<Self> {
        match code {
            10 => Some(Self::Foreground),
            11 => Some(Self::Background),
            12 => Some(Self::Cursor),
            17 => Some(Self::SelectionBackground),
            19 => Some(Self::SelectionForeground),
            _ => None,
        }
    }

    /// Position of this slot in [`DynamicColorOverrides`]'s storage.
    const fn index(self) -> usize {
        match self {
            Self::Foreground => 0,
            Self::Background => 1,
            Self::Cursor => 2,
            Self::SelectionBackground => 3,
            Self::SelectionForeground => 4,
            Self::CursorText => 5,
            Self::VisualBell => 6,
        }
    }
}

/// Per-slot runtime settings.
///
/// A slot that was never set is [`ColorSetting::Default`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DynamicColorOverrides {
    slots: [ColorSetting; SLOT_COUNT],
}

impl DynamicColorOverrides {
    /// The current setting of `slot`.
    #[must_use]
    pub const fn get(&self, slot: DynamicColorSlot) -> ColorSetting {
        self.slots[slot.index()]
    }

    /// The explicit colour of `slot`, or `None` if it is not
    /// [`ColorSetting::Fixed`].
    #[must_use]
    pub const fn fixed(&self, slot: DynamicColorSlot) -> Option<(u8, u8, u8)> {
        match self.slots[slot.index()] {
            ColorSetting::Fixed(rgb) => Some(rgb),
            ColorSetting::Default | ColorSetting::Dynamic => None,
        }
    }

    /// Set `slot` to `setting`.
    pub const fn set(&mut self, slot: DynamicColorSlot, setting: ColorSetting) {
        self.slots[slot.index()] = setting;
    }

    /// Return `slot` to [`ColorSetting::Default`].
    pub const fn reset(&mut self, slot: DynamicColorSlot) {
        self.slots[slot.index()] = ColorSetting::Default;
    }

    /// Return every slot to [`ColorSetting::Default`].
    pub const fn reset_all(&mut self) {
        self.slots = [ColorSetting::Default; SLOT_COUNT];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const XTERM_SLOTS: [DynamicColorSlot; 5] = [
        DynamicColorSlot::Foreground,
        DynamicColorSlot::Background,
        DynamicColorSlot::Cursor,
        DynamicColorSlot::SelectionBackground,
        DynamicColorSlot::SelectionForeground,
    ];

    #[test]
    fn default_has_no_overrides() {
        let o = DynamicColorOverrides::default();
        for slot in DynamicColorSlot::ALL {
            assert_eq!(o.get(slot), ColorSetting::Default, "{slot:?}");
            assert_eq!(o.fixed(slot), None, "{slot:?}");
        }
    }

    #[test]
    fn all_lists_seven_distinct_slots() {
        let mut seen = std::collections::HashSet::new();
        for slot in DynamicColorSlot::ALL {
            assert!(seen.insert(slot.index()), "{slot:?} index reused");
        }
        assert_eq!(seen.len(), 7);
    }

    #[test]
    fn set_and_get_are_independent_per_slot() {
        let mut o = DynamicColorOverrides::default();
        for (i, slot) in DynamicColorSlot::ALL.into_iter().enumerate() {
            let v = u8::try_from(i).unwrap_or(0) + 1;
            o.set(slot, ColorSetting::Fixed((v, v, v)));
        }
        for (i, slot) in DynamicColorSlot::ALL.into_iter().enumerate() {
            let v = u8::try_from(i).unwrap_or(0) + 1;
            assert_eq!(o.get(slot), ColorSetting::Fixed((v, v, v)));
            assert_eq!(o.fixed(slot), Some((v, v, v)));
        }
    }

    #[test]
    fn every_slot_holds_each_of_the_three_states() {
        for slot in DynamicColorSlot::ALL {
            let mut o = DynamicColorOverrides::default();
            o.set(slot, ColorSetting::Fixed((1, 2, 3)));
            assert_eq!(o.get(slot), ColorSetting::Fixed((1, 2, 3)));
            assert_eq!(o.fixed(slot), Some((1, 2, 3)));
            o.set(slot, ColorSetting::Dynamic);
            assert_eq!(o.get(slot), ColorSetting::Dynamic);
            assert_eq!(o.fixed(slot), None, "Dynamic is not a fixed colour");
            o.set(slot, ColorSetting::Default);
            assert_eq!(o.get(slot), ColorSetting::Default);
            assert_eq!(o.fixed(slot), None);
        }
    }

    #[test]
    fn set_overwrites_previous_value() {
        let mut o = DynamicColorOverrides::default();
        o.set(DynamicColorSlot::Cursor, ColorSetting::Fixed((1, 2, 3)));
        o.set(DynamicColorSlot::Cursor, ColorSetting::Fixed((4, 5, 6)));
        assert_eq!(o.fixed(DynamicColorSlot::Cursor), Some((4, 5, 6)));
    }

    #[test]
    fn reset_clears_only_one_slot() {
        let mut o = DynamicColorOverrides::default();
        for slot in DynamicColorSlot::ALL {
            o.set(slot, ColorSetting::Fixed((9, 9, 9)));
        }
        o.reset(DynamicColorSlot::Background);
        for slot in DynamicColorSlot::ALL {
            if slot == DynamicColorSlot::Background {
                assert_eq!(o.get(slot), ColorSetting::Default);
            } else {
                assert_eq!(
                    o.get(slot),
                    ColorSetting::Fixed((9, 9, 9)),
                    "{slot:?} must be untouched"
                );
            }
        }
    }

    #[test]
    fn reset_all_clears_every_slot() {
        let mut o = DynamicColorOverrides::default();
        for (i, slot) in DynamicColorSlot::ALL.into_iter().enumerate() {
            o.set(
                slot,
                if i % 2 == 0 {
                    ColorSetting::Fixed((7, 7, 7))
                } else {
                    ColorSetting::Dynamic
                },
            );
        }
        o.reset_all();
        assert_eq!(o, DynamicColorOverrides::default());
    }

    #[test]
    fn osc_codes_are_the_documented_set_codes() {
        let codes: Vec<Option<u16>> = DynamicColorSlot::ALL
            .into_iter()
            .map(DynamicColorSlot::osc_code)
            .collect();
        assert_eq!(
            codes,
            vec![Some(10), Some(11), Some(12), Some(17), Some(19), None, None]
        );
    }

    #[test]
    fn osc_code_round_trips_for_xterm_slots() {
        for slot in XTERM_SLOTS {
            let code = slot.osc_code().expect("xterm slot has an OSC code");
            assert_eq!(DynamicColorSlot::from_osc_code(code), Some(slot));
        }
    }

    #[test]
    fn osc_21_only_slots_have_no_osc_code() {
        assert_eq!(DynamicColorSlot::CursorText.osc_code(), None);
        assert_eq!(DynamicColorSlot::VisualBell.osc_code(), None);
    }

    #[test]
    fn from_osc_code_rejects_other_codes() {
        for code in [0, 13, 18, 20, 21, 110, 111, 112, 117, 119] {
            assert_eq!(DynamicColorSlot::from_osc_code(code), None, "code {code}");
        }
    }

    #[test]
    fn color_setting_defaults_to_default() {
        assert_eq!(ColorSetting::default(), ColorSetting::Default);
    }
}
