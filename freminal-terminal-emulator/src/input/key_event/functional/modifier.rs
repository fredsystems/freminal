// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Native encoding of the modifier keys and the lock keys.
//!
//! Shift, Control, Alt, Super, Hyper and Meta (each with its side), the ISO
//! level 3 and level 5 shifts, Caps Lock, Num Lock and Scroll Lock are reported
//! only under the kitty keyboard protocol's flag *report all keys as escape
//! codes* (8): <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>. Under any
//! other flags, including none, a press, repeat or release of one of these keys
//! sends nothing, because the legacy encoding has no form for them.
//!
//! Under flag 8 the sequence is `CSI <code point> [; <modifiers> [: <event>]] u`.
//! The modifier parameter carries every bit the event holds, the lock bits
//! included, and the event field appears under flag 2 only; without flag 2 a
//! release sends nothing.

use super::{FLAG_REPORT_ALL, Shape, encode_shape, nothing};
use crate::input::{EncodeModes, FunctionalKey, KeyEvent, TerminalInputPayload};

/// The bytes for `event` when `key` is a modifier key or a lock key, or `None`
/// when it is another key.
pub(super) fn encode(
    event: &KeyEvent,
    key: FunctionalKey,
    modes: &EncodeModes,
) -> Option<TerminalInputPayload> {
    let codepoint = match key {
        FunctionalKey::Modifier(_)
        | FunctionalKey::CapsLock
        | FunctionalKey::NumLock
        | FunctionalKey::ScrollLock => key.codepoint()?,
        _ => return None,
    };
    if modes.kitty_keyboard_flags & FLAG_REPORT_ALL == 0 {
        return Some(nothing());
    }
    Some(encode_shape(event, Shape::CodePoint(codepoint), modes))
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decanm::Decanm, decbkm::Decbkm,
        decckm::Decckm, keypad::KeypadMode, lnm::Lnm, meta_sends_escape::MetaSendsEscape,
        s8c1t::S8c1t,
    };

    use super::*;
    use crate::input::{KeyEventType, KeyId, KeyModifiers, KeySide, ModifierKey};

    fn modes(flags: u32) -> EncodeModes {
        EncodeModes {
            cursor_key_app_mode: Decckm::Ansi,
            keypad_app_mode: KeypadMode::Numeric,
            modify_other_keys: 0,
            application_escape_key: ApplicationEscapeKey::Reset,
            backarrow_sends_bs: Decbkm::BackarrowSendsDel,
            line_feed_mode: Lnm::LineFeed,
            s8c1t: S8c1t::SevenBit,
            kitty_keyboard_flags: flags,
            meta_sends_escape: MetaSendsEscape::Set,
            vt52: Decanm::Ansi,
        }
    }

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const SHIFT: KeyModifiers = KeyModifiers {
        shift: true,
        ..KeyModifiers::NONE
    };
    const CAPS: KeyModifiers = KeyModifiers {
        caps_lock: true,
        ..KeyModifiers::NONE
    };
    const CTRL_NUM: KeyModifiers = KeyModifiers {
        ctrl: true,
        num_lock: true,
        ..KeyModifiers::NONE
    };

    const MODIFIER_KEYS: [(ModifierKey, u32); 14] = [
        (ModifierKey::Shift(KeySide::Left), 57441),
        (ModifierKey::Control(KeySide::Left), 57442),
        (ModifierKey::Alt(KeySide::Left), 57443),
        (ModifierKey::Super(KeySide::Left), 57444),
        (ModifierKey::Hyper(KeySide::Left), 57445),
        (ModifierKey::Meta(KeySide::Left), 57446),
        (ModifierKey::Shift(KeySide::Right), 57447),
        (ModifierKey::Control(KeySide::Right), 57448),
        (ModifierKey::Alt(KeySide::Right), 57449),
        (ModifierKey::Super(KeySide::Right), 57450),
        (ModifierKey::Hyper(KeySide::Right), 57451),
        (ModifierKey::Meta(KeySide::Right), 57452),
        (ModifierKey::IsoLevel3Shift, 57453),
        (ModifierKey::IsoLevel5Shift, 57454),
    ];

    const LOCK_KEYS: [(FunctionalKey, u32); 3] = [
        (FunctionalKey::CapsLock, 57358),
        (FunctionalKey::ScrollLock, 57359),
        (FunctionalKey::NumLock, 57360),
    ];

    /// Every modifier key and lock key with its code point.
    fn all_keys() -> Vec<(FunctionalKey, u32)> {
        MODIFIER_KEYS
            .iter()
            .map(|&(key, code)| (FunctionalKey::Modifier(key), code))
            .chain(LOCK_KEYS)
            .collect()
    }

    fn bytes(payload: TerminalInputPayload) -> Vec<u8> {
        match payload {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        }
    }

    fn event(key: FunctionalKey, mods: KeyModifiers, kind: KeyEventType) -> KeyEvent {
        KeyEvent {
            key: KeyId::Functional(key),
            mods,
            event: kind,
            text: None,
        }
    }

    fn sent(
        key: FunctionalKey,
        mods: KeyModifiers,
        kind: KeyEventType,
        encode_modes: &EncodeModes,
    ) -> Vec<u8> {
        bytes(event(key, mods, kind).encode(encode_modes))
    }

    #[test]
    fn without_flag_eight_these_keys_send_nothing_for_every_event_type() {
        for flags in [0, 1, 2, 4, 16, 1 | 2, 1 | 2 | 4 | 16] {
            for (key, _) in all_keys() {
                for kind in [
                    KeyEventType::Press,
                    KeyEventType::Repeat,
                    KeyEventType::Release,
                ] {
                    assert_eq!(
                        sent(key, SHIFT, kind, &modes(flags)),
                        Vec::<u8>::new(),
                        "{key:?} {kind:?} at flags {flags}"
                    );
                }
            }
        }
    }

    #[test]
    fn flag_eight_reports_every_modifier_and_lock_key_by_code_point() {
        for (key, code) in all_keys() {
            assert_eq!(
                sent(key, NONE, KeyEventType::Press, &modes(8)),
                format!("\x1b[{code}u").into_bytes(),
                "{key:?}"
            );
            assert_eq!(
                sent(key, NONE, KeyEventType::Press, &modes(1 | 8)),
                format!("\x1b[{code}u").into_bytes(),
                "{key:?} with flag 1"
            );
        }
    }

    #[test]
    fn the_modifier_parameter_carries_every_bit_the_event_holds() {
        let left_shift = FunctionalKey::Modifier(ModifierKey::Shift(KeySide::Left));
        assert_eq!(
            sent(left_shift, SHIFT, KeyEventType::Press, &modes(8)),
            b"\x1b[57441;2u".to_vec()
        );
        assert_eq!(
            sent(left_shift, CTRL_NUM, KeyEventType::Press, &modes(8)),
            b"\x1b[57441;133u".to_vec()
        );
        assert_eq!(
            sent(
                FunctionalKey::CapsLock,
                CAPS,
                KeyEventType::Press,
                &modes(8)
            ),
            b"\x1b[57358;65u".to_vec()
        );
    }

    #[test]
    fn a_lock_key_event_without_lock_bits_has_no_modifier_parameter() {
        for (key, code) in LOCK_KEYS {
            assert_eq!(
                sent(key, NONE, KeyEventType::Press, &modes(8)),
                format!("\x1b[{code}u").into_bytes(),
                "{key:?}"
            );
        }
    }

    #[test]
    fn flag_two_adds_the_event_field_to_a_repeat_and_a_release() {
        for (key, code) in all_keys() {
            assert_eq!(
                sent(key, NONE, KeyEventType::Press, &modes(2 | 8)),
                format!("\x1b[{code}u").into_bytes(),
                "press of {key:?}"
            );
            assert_eq!(
                sent(key, NONE, KeyEventType::Repeat, &modes(2 | 8)),
                format!("\x1b[{code};1:2u").into_bytes(),
                "repeat of {key:?}"
            );
            assert_eq!(
                sent(key, NONE, KeyEventType::Release, &modes(2 | 8)),
                format!("\x1b[{code};1:3u").into_bytes(),
                "release of {key:?}"
            );
        }
        assert_eq!(
            sent(
                FunctionalKey::CapsLock,
                CAPS,
                KeyEventType::Release,
                &modes(2 | 8)
            ),
            b"\x1b[57358;65:3u".to_vec()
        );
    }

    #[test]
    fn without_flag_two_a_release_sends_nothing_and_a_repeat_is_a_press() {
        for (key, _) in all_keys() {
            assert_eq!(
                sent(key, NONE, KeyEventType::Release, &modes(8)),
                Vec::<u8>::new(),
                "release of {key:?}"
            );
            assert_eq!(
                sent(key, NONE, KeyEventType::Repeat, &modes(8)),
                sent(key, NONE, KeyEventType::Press, &modes(8)),
                "repeat of {key:?}"
            );
        }
    }

    #[test]
    fn eight_bit_controls_replace_the_introducer() {
        let eight = EncodeModes {
            s8c1t: S8c1t::EightBit,
            ..modes(8)
        };
        assert_eq!(
            sent(
                FunctionalKey::Modifier(ModifierKey::Shift(KeySide::Left)),
                SHIFT,
                KeyEventType::Press,
                &eight
            ),
            b"\x9b57441;2u".to_vec()
        );
    }

    #[test]
    fn vt52_mode_sends_nothing_for_these_keys_whatever_the_flags_were() {
        // The `CSI u` form is not parsed in VT52 mode and the legacy family has
        // no encoding for these keys, so a flag left over from ANSI mode does
        // not report them.
        let vt52 = EncodeModes {
            vt52: Decanm::Vt52,
            ..modes(8)
        };
        for (key, _) in all_keys() {
            assert_eq!(
                sent(key, SHIFT, KeyEventType::Press, &vt52),
                Vec::<u8>::new(),
                "{key:?}"
            );
            assert_eq!(
                sent(key, SHIFT, KeyEventType::Press, &modes(0)),
                Vec::<u8>::new(),
                "{key:?}"
            );
        }
    }

    #[test]
    fn a_sequence_under_flag_eight_is_one_owned_vec() {
        for (key, _) in all_keys() {
            assert!(matches!(
                event(key, NONE, KeyEventType::Press).encode(&modes(8)),
                TerminalInputPayload::Owned(_)
            ));
        }
    }

    #[test]
    fn other_keys_are_left_to_the_caller() {
        for key in [
            FunctionalKey::Up,
            FunctionalKey::Escape,
            FunctionalKey::Menu,
            FunctionalKey::Keypad(crate::input::KeypadKey::Add),
        ] {
            let key_event = event(key, NONE, KeyEventType::Press);
            assert_eq!(encode(&key_event, key, &modes(8)), None, "{key:?}");
        }
    }
}
