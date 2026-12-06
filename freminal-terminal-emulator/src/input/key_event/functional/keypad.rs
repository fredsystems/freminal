// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Native encoding of the keypad keys.
//!
//! A keypad key is named by the meaning it has with the lock state in effect
//! (see [`KeypadKey`]), so the encoder needs no lock field. The digits and the
//! decimal point are the keys `NumLock` turns into text, the navigation keys are
//! the keys it turns into cursor movement, and the operators and Enter mean the
//! same either way. The encodings follow the kitty keyboard protocol
//! (<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>) and xterm's `input.c`.
//!
//! - **Legacy**, when none of the flags *disambiguate escape codes* (1),
//!   *report event types* (2) or *report all keys as escape codes* (8) is set.
//!   A release sends nothing and a repeat is a press.
//!   - The digits and the decimal point type their character whatever the
//!     keypad mode, as the main-row key does: the spec reports a keypad key as
//!     its equivalent non-keypad key, and xterm's `NumLock` override does the same
//!     under DECKPAM.
//!   - The navigation keys are folded into the cursor and editing keys before
//!     the keypad is consulted, so DECKPAM does not affect them: `CSI A`, `CSI B`,
//!     `CSI C`, `CSI D`, `CSI H`, `CSI F` and Begin as `CSI E` (`SS3` under
//!     DECCKM when unmodified), `CSI 5 ~`, `CSI 6 ~`, `CSI 2 ~` and `CSI 3 ~`,
//!     and `CSI 1 ; <modifiers> <letter>` or `CSI <code> ; <modifiers> ~` when a
//!     modifier is held.
//!   - The operators (`/ * - + = ,`) and Enter are `NumLock` off in application
//!     mode: `SS3 <final>`, or `SS3 <modifiers> <final>` when a modifier is held,
//!     where `<modifiers>` is the legacy modifier parameter. In numeric mode they
//!     are the main-row keys: the operator's character, and Enter as Enter.
//! - **Kitty**, when any of flags 1, 2 or 8 is set. Under flag 8 every keypad key
//!   is `CSI <code point> [; <modifiers> [: <event>]] u`. Without flag 8 a keypad
//!   key is a text key when it produces text: the spec sends "all non text
//!   keypad keys" as `CSI u` under flag 1. A digit, the decimal point or an
//!   operator is a text key when the event carries text, and a non-text key when
//!   it does not. A text key sends its text for a press or repeat when no modifier other than
//!   a lock is held; with one, and for a release under flag 2, it uses the
//!   `CSI u` form. Enter and the navigation keys always use the `CSI u` form.
//!   Lock bits are part of the modifier parameter of every `CSI u` form and never
//!   part of text.
//!
//! In VT52 mode the keypad is not encoded here; the caller encodes it.
//!
//! The text the keypad keys type is produced by the encoder of the equivalent
//! main-row key, so a modifier acts on it exactly as it does on that key.

use std::io::Write as _;

use freminal_common::buffer_states::modes::{decanm::Decanm, keypad::KeypadMode, s8c1t::S8c1t};

use super::{
    FLAG_REPORT_ALL, Family, SEQUENCE_CAPACITY, Shape, control, encode_shape, legacy_modifier,
    nothing,
};
use crate::input::{
    EncodeModes, FunctionalKey, Introducer, KeyEvent, KeyEventType, KeyId, KeyModifiers, KeypadKey,
    TerminalInputPayload, TextKey,
};

/// What a keypad key is, which decides how every family encodes it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Role {
    /// A key `NumLock` turns into text: a digit or the decimal point.
    Character(char),
    /// An operator: its character, or `SS3 <final>` in application mode.
    Operator {
        /// The character the main-row key types.
        character: char,
        /// The final byte of the application-mode `SS3` sequence.
        final_byte: u8,
    },
    /// Keypad Enter.
    Enter,
    /// A navigation key, with the sequence shape of the cursor or editing key it
    /// is folded into.
    Navigation(Shape),
}

/// The final byte of the application-mode `SS3` sequence of keypad Enter.
const ENTER_FINAL: u8 = b'M';

impl Role {
    const fn of(key: KeypadKey) -> Self {
        match key {
            KeypadKey::Digit0 => Self::Character('0'),
            KeypadKey::Digit1 => Self::Character('1'),
            KeypadKey::Digit2 => Self::Character('2'),
            KeypadKey::Digit3 => Self::Character('3'),
            KeypadKey::Digit4 => Self::Character('4'),
            KeypadKey::Digit5 => Self::Character('5'),
            KeypadKey::Digit6 => Self::Character('6'),
            KeypadKey::Digit7 => Self::Character('7'),
            KeypadKey::Digit8 => Self::Character('8'),
            KeypadKey::Digit9 => Self::Character('9'),
            KeypadKey::Decimal => Self::Character('.'),
            KeypadKey::Divide => Self::Operator {
                character: '/',
                final_byte: b'o',
            },
            KeypadKey::Multiply => Self::Operator {
                character: '*',
                final_byte: b'j',
            },
            KeypadKey::Subtract => Self::Operator {
                character: '-',
                final_byte: b'm',
            },
            KeypadKey::Add => Self::Operator {
                character: '+',
                final_byte: b'k',
            },
            KeypadKey::Equal => Self::Operator {
                character: '=',
                final_byte: b'X',
            },
            KeypadKey::Separator => Self::Operator {
                character: ',',
                final_byte: b'l',
            },
            KeypadKey::Enter => Self::Enter,
            KeypadKey::Up => Self::Navigation(Shape::Cursor(b'A')),
            KeypadKey::Down => Self::Navigation(Shape::Cursor(b'B')),
            KeypadKey::Right => Self::Navigation(Shape::Cursor(b'C')),
            KeypadKey::Left => Self::Navigation(Shape::Cursor(b'D')),
            KeypadKey::Home => Self::Navigation(Shape::Cursor(b'H')),
            KeypadKey::End => Self::Navigation(Shape::Cursor(b'F')),
            KeypadKey::Begin => Self::Navigation(Shape::Cursor(b'E')),
            KeypadKey::Insert => Self::Navigation(Shape::Tilde(2)),
            KeypadKey::Delete => Self::Navigation(Shape::Tilde(3)),
            KeypadKey::PageUp => Self::Navigation(Shape::Tilde(5)),
            KeypadKey::PageDown => Self::Navigation(Shape::Tilde(6)),
        }
    }

    /// The character the key types when it is a text key for `event`: a digit,
    /// the decimal point or an operator when the event carries text.
    fn text_key(self, event: &KeyEvent) -> Option<char> {
        let carries_text = event.text.as_deref().is_some_and(|text| !text.is_empty());
        match self {
            Self::Character(character) | Self::Operator { character, .. } if carries_text => {
                Some(character)
            }
            Self::Character(_) | Self::Operator { .. } | Self::Enter | Self::Navigation(_) => None,
        }
    }
}

/// `character` as the equivalent non-keypad text key: the event with the key
/// replaced, encoded by the text-key path of the same encoder.
///
/// The caller has already dealt with a release, and a repeat of a text key is a
/// press of it, so the encoded event is always a press.
fn typed(character: char, event: &KeyEvent, modes: &EncodeModes) -> TerminalInputPayload {
    let mut buffer = [0_u8; 4];
    let text = event
        .text
        .clone()
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| Box::from(&*character.encode_utf8(&mut buffer)));
    KeyEvent {
        key: KeyId::Text(TextKey {
            unshifted: character,
            shifted: None,
            base_layout: None,
        }),
        mods: event.mods,
        event: KeyEventType::Press,
        text: Some(text),
    }
    .encode(modes)
}

/// The 7-bit `SS3 <final>` sequence of an unmodified application-mode key.
const fn application_sequence(final_byte: u8) -> Option<&'static [u8]> {
    Some(match final_byte {
        b'o' => b"\x1bOo",
        b'j' => b"\x1bOj",
        b'm' => b"\x1bOm",
        b'k' => b"\x1bOk",
        b'X' => b"\x1bOX",
        b'l' => b"\x1bOl",
        b'M' => b"\x1bOM",
        _ => return None,
    })
}

/// `SS3 <final>`, or `SS3 <modifiers> <final>` when a modifier is held.
///
/// The parameter is the legacy modifier parameter: the lock bits are never part
/// of it.
fn application(final_byte: u8, held: KeyModifiers, s8c1t: S8c1t) -> TerminalInputPayload {
    let modifier = legacy_modifier(held);
    if modifier.is_none()
        && matches!(s8c1t, S8c1t::SevenBit)
        && let Some(fixed) = application_sequence(final_byte)
    {
        return TerminalInputPayload::Many(fixed);
    }
    let mut bytes = Vec::with_capacity(SEQUENCE_CAPACITY);
    bytes.extend_from_slice(Introducer::Ss3.bytes(s8c1t));
    if let Some(modifier) = modifier {
        // Writing to a `Vec<u8>` cannot fail.
        let _ = write!(bytes, "{modifier}");
    }
    bytes.push(final_byte);
    TerminalInputPayload::Owned(bytes)
}

/// A press or repeat in the legacy family.
fn legacy(role: Role, event: &KeyEvent, modes: &EncodeModes) -> TerminalInputPayload {
    if event.event == KeyEventType::Release {
        return nothing();
    }
    let application_mode = matches!(modes.keypad_app_mode, KeypadMode::Application);
    match role {
        Role::Character(character) => typed(character, event, modes),
        Role::Operator {
            character,
            final_byte,
        } => {
            if application_mode {
                application(final_byte, event.mods, modes.s8c1t)
            } else {
                typed(character, event, modes)
            }
        }
        Role::Enter => {
            if application_mode {
                application(ENTER_FINAL, event.mods, modes.s8c1t)
            } else {
                control::encode(event, FunctionalKey::Enter, modes).unwrap_or_else(nothing)
            }
        }
        Role::Navigation(shape) => encode_shape(event, shape, modes),
    }
}

/// An event in the kitty family.
fn kitty(
    key: KeypadKey,
    role: Role,
    event: &KeyEvent,
    modes: &EncodeModes,
) -> TerminalInputPayload {
    let reports_all = modes.kitty_keyboard_flags & FLAG_REPORT_ALL != 0;
    if !reports_all
        && let Some(character) = role.text_key(event)
        && event.event != KeyEventType::Release
        && legacy_modifier(event.mods).is_none()
    {
        // Text the key produces, with no modifier but a lock: the lock bits are
        // never part of it.
        return typed(character, event, modes);
    }
    encode_shape(event, Shape::CodePoint(key.codepoint()), modes)
}

/// The bytes for `event` when `key` is a keypad key, or `None` in VT52 mode,
/// where the caller encodes it.
pub(super) fn encode(
    event: &KeyEvent,
    key: KeypadKey,
    modes: &EncodeModes,
) -> Option<TerminalInputPayload> {
    if matches!(modes.vt52, Decanm::Vt52) {
        return None;
    }
    let role = Role::of(key);
    Some(match Family::of(modes.kitty_keyboard_flags) {
        Family::Legacy => legacy(role, event, modes),
        Family::Kitty => kitty(key, role, event, modes),
    })
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decbkm::Decbkm, decckm::Decckm, lnm::Lnm,
        meta_sends_escape::MetaSendsEscape,
    };

    use super::*;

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

    /// DECKPAM set.
    fn deckpam(flags: u32) -> EncodeModes {
        EncodeModes {
            keypad_app_mode: KeypadMode::Application,
            ..modes(flags)
        }
    }

    /// DECCKM set.
    fn decckm(flags: u32) -> EncodeModes {
        EncodeModes {
            cursor_key_app_mode: Decckm::Application,
            ..modes(flags)
        }
    }

    fn eight_bit(flags: u32) -> EncodeModes {
        EncodeModes {
            s8c1t: S8c1t::EightBit,
            ..deckpam(flags)
        }
    }

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const SHIFT: KeyModifiers = KeyModifiers {
        shift: true,
        ..KeyModifiers::NONE
    };
    const CTRL: KeyModifiers = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::NONE
    };
    const ALT: KeyModifiers = KeyModifiers {
        alt: true,
        ..KeyModifiers::NONE
    };
    const NUM: KeyModifiers = KeyModifiers {
        num_lock: true,
        ..KeyModifiers::NONE
    };
    const CAPS: KeyModifiers = KeyModifiers {
        caps_lock: true,
        ..KeyModifiers::NONE
    };
    const SHIFT_NUM: KeyModifiers = KeyModifiers {
        shift: true,
        num_lock: true,
        ..KeyModifiers::NONE
    };
    const CTRL_NUM: KeyModifiers = KeyModifiers {
        ctrl: true,
        num_lock: true,
        ..KeyModifiers::NONE
    };

    const DIGITS: [(KeypadKey, char, u32); 10] = [
        (KeypadKey::Digit0, '0', 57399),
        (KeypadKey::Digit1, '1', 57400),
        (KeypadKey::Digit2, '2', 57401),
        (KeypadKey::Digit3, '3', 57402),
        (KeypadKey::Digit4, '4', 57403),
        (KeypadKey::Digit5, '5', 57404),
        (KeypadKey::Digit6, '6', 57405),
        (KeypadKey::Digit7, '7', 57406),
        (KeypadKey::Digit8, '8', 57407),
        (KeypadKey::Digit9, '9', 57408),
    ];

    /// The operators with their character, application-mode final and code point.
    const OPERATORS: [(KeypadKey, char, char, u32); 6] = [
        (KeypadKey::Divide, '/', 'o', 57410),
        (KeypadKey::Multiply, '*', 'j', 57411),
        (KeypadKey::Subtract, '-', 'm', 57412),
        (KeypadKey::Add, '+', 'k', 57413),
        (KeypadKey::Equal, '=', 'X', 57415),
        (KeypadKey::Separator, ',', 'l', 57416),
    ];

    /// The navigation keys with their unmodified ANSI sequence, DECCKM sequence
    /// (the same for the editing keys) and code point.
    const NAVIGATION: [(KeypadKey, &str, &str, u32); 11] = [
        (KeypadKey::Up, "\x1b[A", "\x1bOA", 57419),
        (KeypadKey::Down, "\x1b[B", "\x1bOB", 57420),
        (KeypadKey::Right, "\x1b[C", "\x1bOC", 57418),
        (KeypadKey::Left, "\x1b[D", "\x1bOD", 57417),
        (KeypadKey::Home, "\x1b[H", "\x1bOH", 57423),
        (KeypadKey::End, "\x1b[F", "\x1bOF", 57424),
        (KeypadKey::Begin, "\x1b[E", "\x1bOE", 57427),
        (KeypadKey::PageUp, "\x1b[5~", "\x1b[5~", 57421),
        (KeypadKey::PageDown, "\x1b[6~", "\x1b[6~", 57422),
        (KeypadKey::Insert, "\x1b[2~", "\x1b[2~", 57425),
        (KeypadKey::Delete, "\x1b[3~", "\x1b[3~", 57426),
    ];

    fn all_keys() -> Vec<KeypadKey> {
        let mut keys: Vec<KeypadKey> = DIGITS.iter().map(|&(key, ..)| key).collect();
        keys.push(KeypadKey::Decimal);
        keys.push(KeypadKey::Enter);
        keys.extend(OPERATORS.iter().map(|&(key, ..)| key));
        keys.extend(NAVIGATION.iter().map(|&(key, ..)| key));
        keys
    }

    fn bytes(payload: TerminalInputPayload) -> Vec<u8> {
        match payload {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        }
    }

    fn event(key: KeypadKey, mods: KeyModifiers, kind: KeyEventType) -> KeyEvent {
        KeyEvent {
            key: KeyId::Functional(FunctionalKey::Keypad(key)),
            mods,
            event: kind,
            text: None,
        }
    }

    fn press(key: KeypadKey, mods: KeyModifiers, encode_modes: &EncodeModes) -> Vec<u8> {
        bytes(event(key, mods, KeyEventType::Press).encode(encode_modes))
    }

    fn of(kind: KeyEventType, key: KeypadKey, mods: KeyModifiers, m: &EncodeModes) -> Vec<u8> {
        bytes(event(key, mods, kind).encode(m))
    }

    /// The bytes the main-row key `character` sends under `held` and `modes`.
    fn main_row(character: char, held: KeyModifiers, encode_modes: &EncodeModes) -> Vec<u8> {
        let text: Box<str> = character.to_string().into();
        let key_event = KeyEvent {
            key: KeyId::Text(TextKey {
                unshifted: character,
                shifted: None,
                base_layout: None,
            }),
            mods: held,
            event: KeyEventType::Press,
            text: Some(text),
        };
        bytes(key_event.encode(encode_modes))
    }

    // -- legacy: keys that type -------------------------------------------

    #[test]
    fn legacy_digits_and_decimal_type_their_character_in_both_keypad_modes() {
        for encode_modes in [modes(0), deckpam(0), modes(4 | 16), deckpam(4)] {
            for (key, character, _) in DIGITS {
                assert_eq!(
                    press(key, NUM, &encode_modes),
                    character.to_string().into_bytes(),
                    "{key:?}"
                );
            }
            assert_eq!(press(KeypadKey::Decimal, NUM, &encode_modes), b".".to_vec());
        }
    }

    #[test]
    fn legacy_digits_and_decimal_follow_the_main_row_key_under_modifiers() {
        let mut every = vec![('.', KeypadKey::Decimal)];
        every.extend(DIGITS.iter().map(|&(key, character, _)| (character, key)));
        for (character, key) in every {
            for held in [NONE, SHIFT, CTRL, ALT, CTRL_NUM, SHIFT_NUM, CAPS] {
                for encode_modes in [modes(0), deckpam(0)] {
                    assert_eq!(
                        press(key, held, &encode_modes),
                        main_row(character, held, &encode_modes),
                        "{key:?} with {held:?}"
                    );
                }
            }
        }
        assert_eq!(press(KeypadKey::Digit5, CTRL, &deckpam(0)), vec![0x1d]);
        assert_eq!(
            press(KeypadKey::Digit5, ALT, &deckpam(0)),
            b"\x1b5".to_vec()
        );
    }

    #[test]
    fn legacy_operators_type_their_character_in_numeric_mode() {
        for (key, character, ..) in OPERATORS {
            assert_eq!(
                press(key, NONE, &modes(0)),
                character.to_string().into_bytes(),
                "{key:?}"
            );
            assert_eq!(
                press(key, ALT, &modes(0)),
                main_row(character, ALT, &modes(0)),
                "{key:?} with Alt"
            );
        }
    }

    #[test]
    fn legacy_operators_in_application_mode_are_ss3_finals() {
        for (key, _, last, _) in OPERATORS {
            assert_eq!(
                press(key, NONE, &deckpam(0)),
                format!("\x1bO{last}").into_bytes(),
                "{key:?}"
            );
        }
    }

    #[test]
    fn legacy_modified_operators_put_the_modifier_after_the_introducer() {
        for (key, _, last, _) in OPERATORS {
            assert_eq!(
                press(key, SHIFT, &deckpam(0)),
                format!("\x1bO2{last}").into_bytes(),
                "{key:?} with Shift"
            );
            assert_eq!(
                press(key, CTRL, &deckpam(0)),
                format!("\x1bO5{last}").into_bytes(),
                "{key:?} with Ctrl"
            );
        }
        assert_eq!(press(KeypadKey::Add, ALT, &deckpam(0)), b"\x1bO3k".to_vec());
    }

    #[test]
    fn legacy_application_keys_never_carry_the_lock_bits() {
        assert_eq!(press(KeypadKey::Add, NUM, &deckpam(0)), b"\x1bOk".to_vec());
        assert_eq!(press(KeypadKey::Add, CAPS, &deckpam(0)), b"\x1bOk".to_vec());
        assert_eq!(
            press(KeypadKey::Add, SHIFT_NUM, &deckpam(0)),
            b"\x1bO2k".to_vec()
        );
        assert_eq!(
            press(KeypadKey::Enter, CTRL_NUM, &deckpam(0)),
            b"\x1bO5M".to_vec()
        );
    }

    #[test]
    fn legacy_enter_is_the_main_enter_key_in_numeric_mode() {
        assert_eq!(press(KeypadKey::Enter, NONE, &modes(0)), b"\r".to_vec());
        let new_line = EncodeModes {
            line_feed_mode: Lnm::NewLine,
            ..modes(0)
        };
        assert_eq!(press(KeypadKey::Enter, NONE, &new_line), b"\r\n".to_vec());
        assert_eq!(press(KeypadKey::Enter, ALT, &modes(0)), b"\x1b\r".to_vec());
        for held in [NONE, SHIFT, CTRL, ALT, CAPS] {
            let main_enter = KeyEvent {
                key: KeyId::Functional(FunctionalKey::Enter),
                mods: held,
                event: KeyEventType::Press,
                text: None,
            };
            assert_eq!(
                press(KeypadKey::Enter, held, &modes(0)),
                bytes(main_enter.encode(&modes(0))),
                "with {held:?}"
            );
        }
    }

    #[test]
    fn legacy_enter_in_application_mode_is_ss3_m() {
        assert_eq!(
            press(KeypadKey::Enter, NONE, &deckpam(0)),
            b"\x1bOM".to_vec()
        );
        assert_eq!(
            press(KeypadKey::Enter, SHIFT, &deckpam(0)),
            b"\x1bO2M".to_vec()
        );
    }

    // -- legacy: navigation ------------------------------------------------

    #[test]
    fn legacy_navigation_keys_are_the_cursor_and_editing_keys_in_both_keypad_modes() {
        for (key, ansi, application, _) in NAVIGATION {
            for keypad in [modes, deckpam] {
                assert_eq!(
                    press(key, NONE, &keypad(0)),
                    ansi.as_bytes().to_vec(),
                    "{key:?}"
                );
            }
            let under_decckm = EncodeModes {
                keypad_app_mode: KeypadMode::Application,
                ..decckm(0)
            };
            for encode_modes in [decckm(0), under_decckm] {
                assert_eq!(
                    press(key, NONE, &encode_modes),
                    application.as_bytes().to_vec(),
                    "{key:?} under DECCKM"
                );
            }
        }
    }

    #[test]
    fn legacy_navigation_keys_equal_the_main_navigation_keys() {
        for (key, main) in [
            (KeypadKey::Up, FunctionalKey::Up),
            (KeypadKey::Down, FunctionalKey::Down),
            (KeypadKey::Left, FunctionalKey::Left),
            (KeypadKey::Right, FunctionalKey::Right),
            (KeypadKey::Home, FunctionalKey::Home),
            (KeypadKey::End, FunctionalKey::End),
            (KeypadKey::PageUp, FunctionalKey::PageUp),
            (KeypadKey::PageDown, FunctionalKey::PageDown),
            (KeypadKey::Insert, FunctionalKey::Insert),
            (KeypadKey::Delete, FunctionalKey::Delete),
        ] {
            for held in [NONE, SHIFT, CTRL, CAPS, SHIFT_NUM] {
                for encode_modes in [modes(0), decckm(0), deckpam(0)] {
                    let main_event = KeyEvent {
                        key: KeyId::Functional(main),
                        mods: held,
                        event: KeyEventType::Press,
                        text: None,
                    };
                    assert_eq!(
                        press(key, held, &encode_modes),
                        bytes(main_event.encode(&encode_modes)),
                        "{key:?} with {held:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn legacy_modified_navigation_keys_are_csi_even_under_decckm() {
        for encode_modes in [modes(0), decckm(0), deckpam(0)] {
            assert_eq!(
                press(KeypadKey::Up, CTRL, &encode_modes),
                b"\x1b[1;5A".to_vec()
            );
            assert_eq!(
                press(KeypadKey::Begin, SHIFT, &encode_modes),
                b"\x1b[1;2E".to_vec()
            );
            assert_eq!(
                press(KeypadKey::Delete, SHIFT, &encode_modes),
                b"\x1b[3;2~".to_vec()
            );
            assert_eq!(
                press(KeypadKey::PageUp, CTRL, &encode_modes),
                b"\x1b[5;5~".to_vec()
            );
        }
    }

    #[test]
    fn legacy_navigation_keys_never_carry_the_lock_bits() {
        assert_eq!(press(KeypadKey::Up, NUM, &modes(0)), b"\x1b[A".to_vec());
        assert_eq!(press(KeypadKey::Up, CAPS, &decckm(0)), b"\x1bOA".to_vec());
        assert_eq!(
            press(KeypadKey::Home, SHIFT_NUM, &modes(0)),
            b"\x1b[1;2H".to_vec()
        );
    }

    // -- legacy: events ----------------------------------------------------

    #[test]
    fn a_legacy_release_sends_nothing_and_a_repeat_is_a_press() {
        for flags in [0, 4, 16, 4 | 16] {
            for key in all_keys() {
                for encode_modes in [modes(flags), deckpam(flags)] {
                    assert_eq!(
                        of(KeyEventType::Release, key, NUM, &encode_modes),
                        Vec::<u8>::new(),
                        "release of {key:?} at flags {flags}"
                    );
                    assert_eq!(
                        of(KeyEventType::Repeat, key, NUM, &encode_modes),
                        of(KeyEventType::Press, key, NUM, &encode_modes),
                        "repeat of {key:?} at flags {flags}"
                    );
                }
            }
        }
    }

    #[test]
    fn eight_bit_controls_replace_the_introducer() {
        assert_eq!(
            press(KeypadKey::Add, NONE, &eight_bit(0)),
            b"\x8fk".to_vec()
        );
        assert_eq!(
            press(KeypadKey::Enter, SHIFT, &eight_bit(0)),
            b"\x8f2M".to_vec()
        );
        assert_eq!(press(KeypadKey::Up, NONE, &eight_bit(0)), b"\x9bA".to_vec());
        let decckm_eight = EncodeModes {
            cursor_key_app_mode: Decckm::Application,
            ..eight_bit(0)
        };
        assert_eq!(
            press(KeypadKey::Begin, NONE, &decckm_eight),
            b"\x8fE".to_vec()
        );
    }

    // -- kitty -------------------------------------------------------------

    #[test]
    fn flag_eight_reports_every_keypad_key_by_code_point() {
        for flags in [8, 1 | 8, 2 | 8, 8 | 16] {
            for (key, _, code) in DIGITS {
                assert_eq!(
                    press(key, NUM, &modes(flags)),
                    format!("\x1b[{code};129u").into_bytes(),
                    "{key:?} at flags {flags}"
                );
            }
            for key in all_keys() {
                assert_eq!(
                    press(key, NONE, &deckpam(flags)),
                    format!("\x1b[{}u", key.codepoint()).into_bytes(),
                    "{key:?} at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn flag_eight_reports_navigation_keys_by_code_point_not_by_cursor_sequence() {
        for (key, _, _, code) in NAVIGATION {
            assert_eq!(
                press(key, NONE, &decckm(8)),
                format!("\x1b[{code}u").into_bytes(),
                "{key:?}"
            );
        }
    }

    #[test]
    fn flag_eight_with_flag_two_reports_every_event_type() {
        for key in all_keys() {
            let code = key.codepoint();
            assert_eq!(
                of(KeyEventType::Repeat, key, NONE, &modes(2 | 8)),
                format!("\x1b[{code};1:2u").into_bytes(),
                "repeat of {key:?}"
            );
            assert_eq!(
                of(KeyEventType::Release, key, NONE, &modes(2 | 8)),
                format!("\x1b[{code};1:3u").into_bytes(),
                "release of {key:?}"
            );
            assert_eq!(
                of(KeyEventType::Release, key, NONE, &modes(8)),
                Vec::<u8>::new(),
                "release of {key:?} without flag 2"
            );
        }
        assert_eq!(
            of(KeyEventType::Release, KeypadKey::Digit5, NUM, &modes(2 | 8)),
            b"\x1b[57404;129:3u".to_vec()
        );
    }

    #[test]
    fn a_digit_with_text_sends_its_character_without_the_lock_bits() {
        for flags in [1, 2, 1 | 2, 1 | 4, 1 | 16, 1 | 4 | 16] {
            for (key, character, _) in DIGITS {
                for held in [NONE, NUM, CAPS] {
                    assert_eq!(
                        press_with_text(key, held, &character.to_string(), &modes(flags)),
                        character.to_string().into_bytes(),
                        "{key:?} with {held:?} at flags {flags}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_digit_with_no_text_is_a_csi_u_under_every_kitty_flag() {
        for flags in [1, 2, 1 | 2, 1 | 4 | 16] {
            for (key, _, code) in DIGITS {
                assert_eq!(
                    press(key, NONE, &modes(flags)),
                    format!("\x1b[{code}u").into_bytes(),
                    "{key:?} at flags {flags}"
                );
                assert_eq!(
                    press(key, NUM, &modes(flags)),
                    format!("\x1b[{code};129u").into_bytes(),
                    "{key:?} with NumLock at flags {flags}"
                );
            }
        }
    }

    /// `key` pressed with `text` and `held`.
    fn press_with_text(
        key: KeypadKey,
        held: KeyModifiers,
        text: &str,
        encode_modes: &EncodeModes,
    ) -> Vec<u8> {
        let key_event = KeyEvent {
            text: Some(text.into()),
            ..event(key, held, KeyEventType::Press)
        };
        bytes(key_event.encode(encode_modes))
    }

    #[test]
    fn an_operator_or_decimal_event_with_text_sends_its_text_under_flag_one() {
        let mut keys: Vec<(KeypadKey, char)> = OPERATORS
            .iter()
            .map(|&(key, character, ..)| (key, character))
            .collect();
        keys.push((KeypadKey::Decimal, '.'));
        for flags in [1, 2, 1 | 2, 1 | 4, 1 | 16] {
            for &(key, character) in &keys {
                for held in [NONE, NUM, CAPS] {
                    assert_eq!(
                        press_with_text(key, held, &character.to_string(), &deckpam(flags)),
                        character.to_string().into_bytes(),
                        "{key:?} with {held:?} at flags {flags}"
                    );
                }
            }
        }
    }

    #[test]
    fn the_text_of_the_event_is_sent_not_the_default_character() {
        assert_eq!(
            press_with_text(KeypadKey::Decimal, NUM, ",", &modes(1)),
            b",".to_vec()
        );
    }

    #[test]
    fn an_operator_or_decimal_event_without_text_is_a_csi_u_under_every_kitty_flag() {
        let mut keys: Vec<KeypadKey> = OPERATORS.iter().map(|&(key, ..)| key).collect();
        keys.push(KeypadKey::Decimal);
        for flags in [1, 2, 1 | 2, 1 | 4 | 16] {
            for &key in &keys {
                let code = key.codepoint();
                assert_eq!(
                    press(key, NONE, &modes(flags)),
                    format!("\x1b[{code}u").into_bytes(),
                    "{key:?} at flags {flags}"
                );
                assert_eq!(
                    press(key, NUM, &modes(flags)),
                    format!("\x1b[{code};129u").into_bytes(),
                    "{key:?} with NumLock at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn an_empty_text_is_no_text() {
        assert_eq!(
            press_with_text(KeypadKey::Add, NONE, "", &modes(1)),
            b"\x1b[57413u".to_vec()
        );
    }

    #[test]
    fn an_operator_with_text_and_a_modifier_other_than_a_lock_is_a_csi_u() {
        assert_eq!(
            press_with_text(KeypadKey::Add, SHIFT, "+", &modes(1)),
            b"\x1b[57413;2u".to_vec()
        );
        assert_eq!(
            press_with_text(KeypadKey::Add, CTRL_NUM, "+", &modes(1)),
            b"\x1b[57413;133u".to_vec()
        );
    }

    #[test]
    fn flag_eight_sends_a_csi_u_even_when_the_event_has_text() {
        assert_eq!(
            press_with_text(KeypadKey::Add, NONE, "+", &modes(8)),
            b"\x1b[57413u".to_vec()
        );
        assert_eq!(
            press_with_text(KeypadKey::Digit5, NUM, "5", &modes(1 | 8)),
            b"\x1b[57404;129u".to_vec()
        );
    }

    #[test]
    fn a_legacy_keypad_key_uses_the_event_text_or_its_character() {
        assert_eq!(
            press_with_text(KeypadKey::Decimal, NUM, ",", &modes(0)),
            b",".to_vec()
        );
        assert_eq!(
            press_with_text(KeypadKey::Add, NONE, "+", &modes(0)),
            b"+".to_vec()
        );
        assert_eq!(press(KeypadKey::Add, NONE, &modes(0)), b"+".to_vec());
    }

    #[test]
    fn a_kitty_repeat_of_a_text_key_is_its_text() {
        let repeat = KeyEvent {
            text: Some("5".into()),
            ..event(KeypadKey::Digit5, NUM, KeyEventType::Repeat)
        };
        assert_eq!(bytes(repeat.encode(&modes(1))), b"5".to_vec());
    }

    #[test]
    fn a_text_key_with_a_modifier_other_than_a_lock_is_a_csi_u_with_the_lock_bits() {
        assert_eq!(
            press(KeypadKey::Digit5, SHIFT, &modes(1)),
            b"\x1b[57404;2u".to_vec()
        );
        assert_eq!(
            press(KeypadKey::Digit5, CTRL_NUM, &modes(1)),
            b"\x1b[57404;133u".to_vec()
        );
        assert_eq!(
            press(KeypadKey::Add, ALT, &modes(1)),
            b"\x1b[57413;3u".to_vec()
        );
        assert_eq!(
            press(KeypadKey::Decimal, SHIFT_NUM, &modes(1 | 2)),
            b"\x1b[57409;130u".to_vec()
        );
    }

    #[test]
    fn a_text_key_release_is_a_csi_u_under_flag_two_and_nothing_otherwise() {
        for (key, _, code) in DIGITS {
            assert_eq!(
                of(KeyEventType::Release, key, NONE, &modes(1 | 2)),
                format!("\x1b[{code};1:3u").into_bytes(),
                "{key:?}"
            );
            assert_eq!(
                of(KeyEventType::Release, key, NONE, &modes(2)),
                format!("\x1b[{code};1:3u").into_bytes(),
                "{key:?} at flag 2 alone"
            );
            assert_eq!(
                of(KeyEventType::Release, key, NONE, &modes(1)),
                Vec::<u8>::new(),
                "{key:?} without flag 2"
            );
        }
        assert_eq!(
            of(KeyEventType::Release, KeypadKey::Add, NUM, &modes(1 | 2)),
            b"\x1b[57413;129:3u".to_vec()
        );
    }

    #[test]
    fn a_key_with_no_text_is_a_csi_u_under_every_kitty_flag() {
        let mut keys: Vec<KeypadKey> = NAVIGATION.iter().map(|&(key, ..)| key).collect();
        keys.push(KeypadKey::Enter);
        for flags in [1, 2, 1 | 2, 1 | 4 | 16] {
            for &key in &keys {
                let code = key.codepoint();
                assert_eq!(
                    press(key, NONE, &decckm(flags)),
                    format!("\x1b[{code}u").into_bytes(),
                    "{key:?} at flags {flags}"
                );
                assert_eq!(
                    press(key, CTRL, &modes(flags)),
                    format!("\x1b[{code};5u").into_bytes(),
                    "{key:?} with Ctrl at flags {flags}"
                );
                assert_eq!(
                    press(key, NUM, &modes(flags)),
                    format!("\x1b[{code};129u").into_bytes(),
                    "{key:?} with NumLock at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn a_key_with_no_text_reports_a_release_only_under_flag_two() {
        for &key in &[KeypadKey::Enter, KeypadKey::Up, KeypadKey::Begin] {
            let code = key.codepoint();
            assert_eq!(
                of(KeyEventType::Release, key, NONE, &modes(1 | 2)),
                format!("\x1b[{code};1:3u").into_bytes(),
                "{key:?}"
            );
            assert_eq!(
                of(KeyEventType::Release, key, NONE, &modes(1)),
                Vec::<u8>::new(),
                "{key:?} without flag 2"
            );
            assert_eq!(
                of(KeyEventType::Repeat, key, NONE, &modes(1)),
                press(key, NONE, &modes(1)),
                "repeat of {key:?} without flag 2"
            );
            assert_eq!(
                of(KeyEventType::Repeat, key, NONE, &modes(1 | 2)),
                format!("\x1b[{code};1:2u").into_bytes(),
                "repeat of {key:?} under flag 2"
            );
        }
    }

    #[test]
    fn the_keypad_mode_does_not_change_a_kitty_encoding() {
        for flags in [1, 2, 8] {
            for key in all_keys() {
                for held in [NONE, SHIFT, NUM] {
                    assert_eq!(
                        press(key, held, &modes(flags)),
                        press(key, held, &deckpam(flags)),
                        "{key:?} with {held:?} at flags {flags}"
                    );
                }
            }
        }
    }

    // -- VT52 and allocation ------------------------------------------------

    #[test]
    fn vt52_mode_leaves_the_keypad_to_the_caller() {
        let vt52 = EncodeModes {
            vt52: Decanm::Vt52,
            ..deckpam(0)
        };
        for key in all_keys() {
            let key_event = event(key, NONE, KeyEventType::Press);
            assert_eq!(encode(&key_event, key, &vt52), None, "{key:?}");
        }
    }

    #[test]
    fn an_unmodified_seven_bit_fixed_key_is_a_static_slice() {
        let cases: [(KeypadKey, EncodeModes, &'static [u8]); 8] = [
            (KeypadKey::Add, deckpam(0), b"\x1bOk"),
            (KeypadKey::Enter, deckpam(0), b"\x1bOM"),
            (KeypadKey::Equal, deckpam(0), b"\x1bOX"),
            (KeypadKey::Up, modes(0), b"\x1b[A"),
            (KeypadKey::Up, decckm(0), b"\x1bOA"),
            (KeypadKey::Begin, modes(0), b"\x1b[E"),
            (KeypadKey::Begin, decckm(0), b"\x1bOE"),
            (KeypadKey::Delete, modes(0), b"\x1b[3~"),
        ];
        for (key, encode_modes, expected) in cases {
            assert_eq!(
                event(key, NONE, KeyEventType::Press).encode(&encode_modes),
                TerminalInputPayload::Many(expected),
                "{key:?}"
            );
        }
    }

    #[test]
    fn a_parameterised_or_eight_bit_sequence_is_one_owned_vec() {
        let owned = [
            event(KeypadKey::Add, SHIFT, KeyEventType::Press).encode(&deckpam(0)),
            event(KeypadKey::Add, NONE, KeyEventType::Press).encode(&eight_bit(0)),
            event(KeypadKey::Up, CTRL, KeyEventType::Press).encode(&modes(0)),
            event(KeypadKey::Up, NONE, KeyEventType::Press).encode(&modes(8)),
            event(KeypadKey::Enter, NONE, KeyEventType::Press).encode(&modes(1)),
        ];
        for payload in owned {
            assert!(matches!(payload, TerminalInputPayload::Owned(_)));
        }
    }
}
