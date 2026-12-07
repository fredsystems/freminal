// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Native encoding of the keys that have a VT52 form.
//!
//! In VT52 mode (DECANM reset) the cursor keys, `PF1` to `PF4` and the keypad
//! send VT52 escape sequences. The table is xterm's ctlseqs, "VT52-Style
//! Function Keys" (<https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>):
//!
//! | Key                         | Sends                                      |
//! | --------------------------- | ------------------------------------------ |
//! | Up, Down, Right, Left       | `ESC A`, `ESC B`, `ESC C`, `ESC D`         |
//! | `PF1` to `PF4` (`F1`-`F4`)  | `ESC P`, `ESC Q`, `ESC R`, `ESC S`         |
//! | Keypad, numeric mode        | the character (Enter sends `CR`)           |
//! | Keypad, application mode    | `ESC ? <final>`                            |
//!
//! The application keypad finals are `j k l m o X` for `* + , - / =` and `M`
//! for Enter. xterm also has `p` to `y` for the digits and `n` for the decimal
//! point, but those are the keys `NumLock` turns into text: they send their
//! character in both keypad modes, as they do outside VT52 mode (xterm forces
//! the numeric keypad for a one-byte keypad string with `NumLock` set, in every
//! emulation level), so the encoder never sends those finals. The keypad
//! navigation keys that are cursor keys (Up, Down, Right, Left) send the
//! cursor sequence in both keypad modes.
//!
//! Three rules hold for every key in the table:
//!
//! - **No modifier parameter.** xterm's `allowModifierParm` is false below
//!   VT100 level, so a modified key sends the same bytes as an unmodified one.
//!   The exception is the text a keypad key types in numeric mode, which is the
//!   text of that key and keeps the modifier's effect on it.
//! - **The kitty flags do not apply.** CSI is not parsed in VT52 mode, so an
//!   application cannot set them there; a flag value left over from before the
//!   switch must not change these bytes.
//! - **A release sends nothing**, and a repeat is a press.
//!
//! The VT52 introducer is a plain `ESC`: S8C1T does not apply in VT52 mode. It
//! applies to no key there: a key with no VT52 entry is encoded as the legacy
//! family encodes it, and where that form opens with `CSI` the introducer is the
//! 7-bit one.
//!
//! Every other key has no VT52 entry and keeps its legacy ANSI encoding, with no
//! kitty flag and no `modifyOtherKeys` level; this module reports it as not its
//! own with `None`.
//!
//! An unmodified press is a borrowed static slice: the table has no
//! parameterised form.

use freminal_common::buffer_states::modes::{decanm::Decanm, keypad::KeypadMode};

use super::{keypad, nothing};
use crate::input::{
    EncodeModes, FunctionalKey, KeyEvent, KeyEventType, KeyModifiers, KeypadKey,
    TerminalInputPayload,
};

/// `ESC <letter>`: the VT52 cursor key or `PF` key sequence for `final_byte`.
const fn escape_sequence(final_byte: u8) -> Option<&'static [u8]> {
    Some(match final_byte {
        b'A' => b"\x1bA",
        b'B' => b"\x1bB",
        b'C' => b"\x1bC",
        b'D' => b"\x1bD",
        b'P' => b"\x1bP",
        b'Q' => b"\x1bQ",
        b'R' => b"\x1bR",
        b'S' => b"\x1bS",
        _ => return None,
    })
}

/// `ESC ? <final>`: the VT52 application keypad sequence for `final_byte`.
const fn keypad_sequence(final_byte: u8) -> Option<&'static [u8]> {
    Some(match final_byte {
        b'j' => b"\x1b?j",
        b'k' => b"\x1b?k",
        b'l' => b"\x1b?l",
        b'm' => b"\x1b?m",
        b'o' => b"\x1b?o",
        b'X' => b"\x1b?X",
        b'M' => b"\x1b?M",
        _ => return None,
    })
}

/// The VT52 sequence of a cursor key, in either keypad mode.
const fn cursor_final(key: FunctionalKey) -> Option<u8> {
    Some(match key {
        FunctionalKey::Up | FunctionalKey::Keypad(KeypadKey::Up) => b'A',
        FunctionalKey::Down | FunctionalKey::Keypad(KeypadKey::Down) => b'B',
        FunctionalKey::Right | FunctionalKey::Keypad(KeypadKey::Right) => b'C',
        FunctionalKey::Left | FunctionalKey::Keypad(KeypadKey::Left) => b'D',
        _ => return None,
    })
}

/// The final byte of `PF1` to `PF4` for function key `number`.
const fn pf_final(number: u8) -> Option<u8> {
    Some(match number {
        1 => b'P',
        2 => b'Q',
        3 => b'R',
        4 => b'S',
        _ => return None,
    })
}

/// The final byte of the application keypad sequence of `key`, for the keys
/// that have one: the operators and Enter.
const fn application_final(key: KeypadKey) -> Option<u8> {
    Some(match key {
        KeypadKey::Multiply => b'j',
        KeypadKey::Add => b'k',
        KeypadKey::Separator => b'l',
        KeypadKey::Subtract => b'm',
        KeypadKey::Divide => b'o',
        KeypadKey::Equal => b'X',
        KeypadKey::Enter => b'M',
        _ => return None,
    })
}

/// `sequence` for a press or repeat, nothing for a release.
const fn press_only(event: &KeyEvent, sequence: &'static [u8]) -> TerminalInputPayload {
    match event.event {
        KeyEventType::Release => nothing(),
        KeyEventType::Press | KeyEventType::Repeat => TerminalInputPayload::Many(sequence),
    }
}

/// A keypad key with no VT52 sequence: its ANSI encoding, with no modifier
/// parameter and no kitty flag.
///
/// What is left is the character keys, the operators and Enter in numeric
/// mode, and the navigation keys that are not cursor keys. The first three send
/// text or `CR`, so the flags are cleared and Enter loses its modifiers; a
/// navigation key keeps its legacy ANSI encoding as given.
fn keypad_fallback(event: &KeyEvent, key: KeypadKey, modes: &EncodeModes) -> TerminalInputPayload {
    let sends_text_or_cr = matches!(
        key,
        KeypadKey::Digit0
            | KeypadKey::Digit1
            | KeypadKey::Digit2
            | KeypadKey::Digit3
            | KeypadKey::Digit4
            | KeypadKey::Digit5
            | KeypadKey::Digit6
            | KeypadKey::Digit7
            | KeypadKey::Digit8
            | KeypadKey::Digit9
            | KeypadKey::Decimal
    ) || application_final(key).is_some();
    if !sends_text_or_cr {
        return keypad::encode(event, key, modes);
    }
    let plain = EncodeModes {
        kitty_keyboard_flags: 0,
        ..*modes
    };
    if key == KeypadKey::Enter {
        let unmodified = KeyEvent {
            mods: KeyModifiers::NONE,
            ..event.clone()
        };
        return keypad::encode(&unmodified, key, &plain);
    }
    keypad::encode(event, key, &plain)
}

/// The bytes for `event` when `key` is a keypad key in VT52 mode.
fn encode_keypad(event: &KeyEvent, key: KeypadKey, modes: &EncodeModes) -> TerminalInputPayload {
    if let Some(sequence) = cursor_final(FunctionalKey::Keypad(key)).and_then(escape_sequence) {
        return press_only(event, sequence);
    }
    if matches!(modes.keypad_app_mode, KeypadMode::Application)
        && let Some(sequence) = application_final(key).and_then(keypad_sequence)
    {
        return press_only(event, sequence);
    }
    keypad_fallback(event, key, modes)
}

/// The bytes for `event` when `key` has a VT52 form and the terminal is in VT52
/// mode, or `None` when it has none and the caller must encode it.
pub(super) fn encode(
    event: &KeyEvent,
    key: FunctionalKey,
    modes: &EncodeModes,
) -> Option<TerminalInputPayload> {
    if !matches!(modes.vt52, Decanm::Vt52) {
        return None;
    }
    match key {
        FunctionalKey::Keypad(keypad_key) => Some(encode_keypad(event, keypad_key, modes)),
        FunctionalKey::F(number) => pf_final(number.get())
            .and_then(escape_sequence)
            .map(|sequence| press_only(event, sequence)),
        other => cursor_final(other)
            .and_then(escape_sequence)
            .map(|sequence| press_only(event, sequence)),
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decbkm::Decbkm, decckm::Decckm, lnm::Lnm,
        meta_sends_escape::MetaSendsEscape, s8c1t::S8c1t,
    };

    use super::*;
    use crate::input::{FunctionKeyNumber, KeyId, MediaKey};

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const SHIFT: KeyModifiers = KeyModifiers {
        shift: true,
        ..KeyModifiers::NONE
    };
    const CTRL: KeyModifiers = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::NONE
    };
    const CTRL_ALT: KeyModifiers = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::NONE
    };
    const NUM: KeyModifiers = KeyModifiers {
        num_lock: true,
        ..KeyModifiers::NONE
    };
    const ALT: KeyModifiers = KeyModifiers {
        alt: true,
        ..KeyModifiers::NONE
    };
    const SUPER: KeyModifiers = KeyModifiers {
        super_key: true,
        ..KeyModifiers::NONE
    };
    const SUPER_ALT: KeyModifiers = KeyModifiers {
        super_key: true,
        alt: true,
        ..KeyModifiers::NONE
    };
    const CTRL_SHIFT: KeyModifiers = KeyModifiers {
        ctrl: true,
        shift: true,
        ..KeyModifiers::NONE
    };
    const CTRL_ALT_SHIFT: KeyModifiers = KeyModifiers {
        ctrl: true,
        alt: true,
        shift: true,
        ..KeyModifiers::NONE
    };

    /// VT52 mode, numeric keypad, ANSI cursor keys, at kitty flags `flags`.
    fn vt52(flags: u32) -> EncodeModes {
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
            vt52: Decanm::Vt52,
        }
    }

    /// DECKPAM set, in VT52 mode.
    fn vt52_application_keypad(flags: u32) -> EncodeModes {
        EncodeModes {
            keypad_app_mode: KeypadMode::Application,
            ..vt52(flags)
        }
    }

    /// DECCKM set, in VT52 mode.
    fn vt52_application_cursor(flags: u32) -> EncodeModes {
        EncodeModes {
            cursor_key_app_mode: Decckm::Application,
            ..vt52(flags)
        }
    }

    /// `modes` with DECANM set, so the same event gives its ANSI bytes.
    fn ansi(modes: &EncodeModes) -> EncodeModes {
        EncodeModes {
            vt52: Decanm::Ansi,
            ..*modes
        }
    }

    fn function_key(number: u8) -> FunctionalKey {
        FunctionalKey::F(FunctionKeyNumber::new(number).expect("in range"))
    }

    fn event(key: FunctionalKey, held: KeyModifiers, kind: KeyEventType) -> KeyEvent {
        KeyEvent {
            key: KeyId::Functional(key),
            mods: held,
            event: kind,
            text: None,
        }
    }

    fn bytes(payload: TerminalInputPayload) -> Vec<u8> {
        match payload {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(part) => part.to_vec(),
            TerminalInputPayload::Owned(part) => part,
        }
    }

    fn sent(
        key: FunctionalKey,
        held: KeyModifiers,
        kind: KeyEventType,
        encode_modes: &EncodeModes,
    ) -> Vec<u8> {
        bytes(event(key, held, kind).encode(encode_modes))
    }

    fn press(key: FunctionalKey, held: KeyModifiers, encode_modes: &EncodeModes) -> Vec<u8> {
        sent(key, held, KeyEventType::Press, encode_modes)
    }

    fn keypad_press(key: KeypadKey, held: KeyModifiers, encode_modes: &EncodeModes) -> Vec<u8> {
        press(FunctionalKey::Keypad(key), held, encode_modes)
    }

    /// A keypad key that carries `text`, as winit reports a NumLock-on key.
    fn keypad_text_press(key: KeypadKey, text: &str, encode_modes: &EncodeModes) -> Vec<u8> {
        bytes(
            KeyEvent {
                text: Some(text.into()),
                ..event(FunctionalKey::Keypad(key), NUM, KeyEventType::Press)
            }
            .encode(encode_modes),
        )
    }

    // -- cursor keys --------------------------------------------------------

    #[test]
    fn the_cursor_keys_send_esc_and_a_letter_in_both_cursor_key_modes() {
        let rows = [
            (FunctionalKey::Up, b"\x1bA"),
            (FunctionalKey::Down, b"\x1bB"),
            (FunctionalKey::Right, b"\x1bC"),
            (FunctionalKey::Left, b"\x1bD"),
        ];
        for (key, expected) in rows {
            for modes in [vt52(0), vt52_application_cursor(0)] {
                assert_eq!(press(key, NONE, &modes), expected.to_vec(), "{key:?}");
            }
        }
    }

    #[test]
    fn the_cursor_keys_differ_from_their_ansi_bytes() {
        for key in [
            FunctionalKey::Up,
            FunctionalKey::Down,
            FunctionalKey::Right,
            FunctionalKey::Left,
        ] {
            for modes in [vt52(0), vt52_application_cursor(0)] {
                assert_ne!(
                    press(key, NONE, &modes),
                    press(key, NONE, &ansi(&modes)),
                    "{key:?}"
                );
            }
        }
    }

    #[test]
    fn pf1_to_pf4_send_esc_and_p_to_s() {
        for (number, expected) in [(1, b"\x1bP"), (2, b"\x1bQ"), (3, b"\x1bR"), (4, b"\x1bS")] {
            for modes in [vt52(0), vt52_application_cursor(0)] {
                assert_eq!(
                    press(function_key(number), NONE, &modes),
                    expected.to_vec(),
                    "F{number}"
                );
            }
        }
    }

    // -- the three rules ----------------------------------------------------

    #[test]
    fn a_modifier_adds_no_parameter_to_a_vt52_key() {
        let keys = [
            (FunctionalKey::Up, b"\x1bA".to_vec()),
            (FunctionalKey::Left, b"\x1bD".to_vec()),
            (function_key(1), b"\x1bP".to_vec()),
            (function_key(4), b"\x1bS".to_vec()),
            (FunctionalKey::Keypad(KeypadKey::Up), b"\x1bA".to_vec()),
        ];
        for (key, expected) in keys {
            for held in [SHIFT, CTRL_ALT, NUM] {
                assert_eq!(press(key, held, &vt52(0)), expected, "{key:?} {held:?}");
            }
        }
        for (key, expected) in [
            (KeypadKey::Add, b"\x1b?k".to_vec()),
            (KeypadKey::Enter, b"\x1b?M".to_vec()),
        ] {
            for held in [SHIFT, CTRL_ALT] {
                assert_eq!(
                    keypad_press(key, held, &vt52_application_keypad(0)),
                    expected,
                    "{key:?} {held:?}"
                );
            }
        }
    }

    #[test]
    fn the_kitty_flags_do_not_change_a_vt52_key() {
        for flags in [1, 2, 8, 1 | 2 | 8 | 4 | 16] {
            assert_eq!(press(FunctionalKey::Up, NONE, &vt52(flags)), b"\x1bA");
            assert_eq!(press(function_key(2), SHIFT, &vt52(flags)), b"\x1bQ");
            assert_eq!(
                keypad_press(KeypadKey::Multiply, NONE, &vt52_application_keypad(flags)),
                b"\x1b?j"
            );
            assert_eq!(
                keypad_press(KeypadKey::Enter, SHIFT, &vt52_application_keypad(flags)),
                b"\x1b?M"
            );
            assert_eq!(keypad_press(KeypadKey::Enter, SHIFT, &vt52(flags)), b"\r");
            assert_eq!(keypad_press(KeypadKey::Up, NONE, &vt52(flags)), b"\x1bA");
        }
    }

    #[test]
    fn a_release_sends_nothing_and_a_repeat_sends_the_bytes() {
        let keys = [
            (FunctionalKey::Down, vt52(0), b"\x1bB".to_vec()),
            (function_key(3), vt52(0), b"\x1bR".to_vec()),
            (
                FunctionalKey::Keypad(KeypadKey::Right),
                vt52(0),
                b"\x1bC".to_vec(),
            ),
            (
                FunctionalKey::Keypad(KeypadKey::Subtract),
                vt52_application_keypad(0),
                b"\x1b?m".to_vec(),
            ),
            (
                FunctionalKey::Keypad(KeypadKey::Enter),
                vt52(0),
                b"\r".to_vec(),
            ),
        ];
        for (key, modes, expected) in keys {
            for flags in [0, 2] {
                let modes = EncodeModes {
                    kitty_keyboard_flags: flags,
                    ..modes
                };
                assert_eq!(
                    sent(key, NONE, KeyEventType::Release, &modes),
                    Vec::<u8>::new(),
                    "release of {key:?} at flags {flags}"
                );
                assert_eq!(
                    sent(key, NONE, KeyEventType::Repeat, &modes),
                    expected,
                    "repeat of {key:?} at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn eight_bit_controls_do_not_change_a_vt52_key() {
        let eight_bit = |modes: EncodeModes| EncodeModes {
            s8c1t: S8c1t::EightBit,
            ..modes
        };
        assert_eq!(
            press(FunctionalKey::Up, NONE, &eight_bit(vt52(0))),
            b"\x1bA"
        );
        assert_eq!(press(function_key(1), NONE, &eight_bit(vt52(0))), b"\x1bP");
        assert_eq!(
            keypad_press(KeypadKey::Add, NONE, &eight_bit(vt52_application_keypad(0))),
            b"\x1b?k"
        );
    }

    // -- the keypad ---------------------------------------------------------

    /// The application keypad rows: the key and its `ESC ? <final>`.
    const APPLICATION_ROWS: [(KeypadKey, &[u8]); 7] = [
        (KeypadKey::Multiply, b"\x1b?j"),
        (KeypadKey::Add, b"\x1b?k"),
        (KeypadKey::Separator, b"\x1b?l"),
        (KeypadKey::Subtract, b"\x1b?m"),
        (KeypadKey::Divide, b"\x1b?o"),
        (KeypadKey::Equal, b"\x1b?X"),
        (KeypadKey::Enter, b"\x1b?M"),
    ];

    #[test]
    fn the_application_keypad_sends_esc_question_mark_and_a_final() {
        for (key, expected) in APPLICATION_ROWS {
            for decckm in [Decckm::Ansi, Decckm::Application] {
                let modes = EncodeModes {
                    cursor_key_app_mode: decckm,
                    ..vt52_application_keypad(0)
                };
                assert_eq!(
                    keypad_press(key, NONE, &modes),
                    expected.to_vec(),
                    "{key:?}"
                );
            }
        }
    }

    #[test]
    fn the_numeric_keypad_sends_the_character_and_enter_sends_cr() {
        for (key, character) in [
            (KeypadKey::Multiply, "*"),
            (KeypadKey::Add, "+"),
            (KeypadKey::Separator, ","),
            (KeypadKey::Subtract, "-"),
            (KeypadKey::Divide, "/"),
            (KeypadKey::Equal, "="),
        ] {
            assert_eq!(
                keypad_press(key, NONE, &vt52(0)),
                character.as_bytes().to_vec(),
                "{key:?}"
            );
        }
        assert_eq!(keypad_press(KeypadKey::Enter, NONE, &vt52(0)), b"\r");
        let line_feed_new_line = EncodeModes {
            line_feed_mode: Lnm::NewLine,
            ..vt52(0)
        };
        assert_eq!(
            keypad_press(KeypadKey::Enter, NONE, &line_feed_new_line),
            b"\r\n"
        );
    }

    #[test]
    fn a_modified_numeric_keypad_enter_is_a_plain_cr() {
        for held in [SHIFT, CTRL_ALT] {
            assert_eq!(keypad_press(KeypadKey::Enter, held, &vt52(0)), b"\r");
        }
    }

    #[test]
    fn the_numlock_on_digits_and_decimal_send_their_character_in_both_keypad_modes() {
        let digits = [
            (KeypadKey::Digit0, "0"),
            (KeypadKey::Digit1, "1"),
            (KeypadKey::Digit2, "2"),
            (KeypadKey::Digit3, "3"),
            (KeypadKey::Digit4, "4"),
            (KeypadKey::Digit5, "5"),
            (KeypadKey::Digit6, "6"),
            (KeypadKey::Digit7, "7"),
            (KeypadKey::Digit8, "8"),
            (KeypadKey::Digit9, "9"),
            (KeypadKey::Decimal, "."),
        ];
        for (key, character) in digits {
            for modes in [
                vt52(0),
                vt52_application_keypad(0),
                vt52_application_keypad(1),
            ] {
                assert_eq!(
                    keypad_text_press(key, character, &modes),
                    character.as_bytes().to_vec(),
                    "{key:?}"
                );
                assert_eq!(
                    keypad_press(key, NUM, &modes),
                    character.as_bytes().to_vec(),
                    "{key:?} with no text"
                );
            }
        }
    }

    #[test]
    fn the_keypad_cursor_keys_send_the_cursor_sequence_in_both_keypad_modes() {
        for (key, expected) in [
            (KeypadKey::Up, b"\x1bA"),
            (KeypadKey::Down, b"\x1bB"),
            (KeypadKey::Right, b"\x1bC"),
            (KeypadKey::Left, b"\x1bD"),
        ] {
            for modes in [
                vt52(0),
                vt52_application_keypad(0),
                vt52_application_cursor(0),
            ] {
                assert_eq!(
                    keypad_press(key, NONE, &modes),
                    expected.to_vec(),
                    "{key:?}"
                );
            }
        }
    }

    #[test]
    fn the_other_keypad_navigation_keys_keep_their_ansi_bytes() {
        for key in [
            KeypadKey::Home,
            KeypadKey::End,
            KeypadKey::Begin,
            KeypadKey::PageUp,
            KeypadKey::PageDown,
            KeypadKey::Insert,
            KeypadKey::Delete,
        ] {
            for modes in [
                vt52(0),
                vt52_application_keypad(0),
                vt52_application_cursor(0),
            ] {
                assert_eq!(
                    keypad_press(key, NONE, &modes),
                    keypad_press(key, NONE, &ansi(&modes)),
                    "{key:?}"
                );
            }
        }
        assert_eq!(keypad_press(KeypadKey::Home, NONE, &vt52(0)), b"\x1b[H");
        assert_eq!(keypad_press(KeypadKey::Delete, NONE, &vt52(0)), b"\x1b[3~");
    }

    #[test]
    fn the_other_keypad_navigation_keys_ignore_kitty_flags_in_vt52_mode() {
        for flags in [1, 2, 8, 1 | 2 | 8] {
            assert_eq!(
                keypad_press(KeypadKey::Home, NONE, &vt52(flags)),
                b"\x1b[H",
                "flags {flags}"
            );
            assert_eq!(
                keypad_press(KeypadKey::Delete, NONE, &vt52(flags)),
                b"\x1b[3~",
                "flags {flags}"
            );
            assert_eq!(
                bytes(
                    event(
                        FunctionalKey::Keypad(KeypadKey::Delete),
                        NONE,
                        KeyEventType::Release
                    )
                    .encode(&vt52(flags))
                ),
                Vec::<u8>::new(),
                "release, flags {flags}"
            );
        }
    }

    #[test]
    fn every_keypad_key_has_a_vt52_encoding() {
        for key in [
            KeypadKey::Digit5,
            KeypadKey::Decimal,
            KeypadKey::Add,
            KeypadKey::Enter,
            KeypadKey::Up,
            KeypadKey::Home,
            KeypadKey::Begin,
        ] {
            let key_event = event(FunctionalKey::Keypad(key), NONE, KeyEventType::Press);
            for modes in [vt52(0), vt52_application_keypad(0)] {
                assert!(
                    super::super::encode(&key_event, FunctionalKey::Keypad(key), &modes).is_some(),
                    "{key:?}"
                );
            }
        }
    }

    // -- keys with no VT52 entry --------------------------------------------

    /// `modes` with the kitty flags and `modifyOtherKeys` of a terminal that never
    /// set them, in ANSI mode: what VT52 mode must send for a key with no entry.
    fn legacy_ansi(modes: &EncodeModes) -> EncodeModes {
        EncodeModes {
            kitty_keyboard_flags: 0,
            modify_other_keys: 0,
            ..ansi(modes)
        }
    }

    /// Keys that have no VT52 entry.
    fn no_vt52_entry() -> Vec<FunctionalKey> {
        vec![
            FunctionalKey::Home,
            FunctionalKey::End,
            FunctionalKey::Insert,
            FunctionalKey::Delete,
            FunctionalKey::PageUp,
            FunctionalKey::PageDown,
            FunctionalKey::Enter,
            FunctionalKey::Tab,
            FunctionalKey::Backspace,
            FunctionalKey::Escape,
            function_key(5),
            function_key(12),
            FunctionalKey::Menu,
        ]
    }

    /// The modifiers the legacy ANSI encoding of `key` is compared under to
    /// give the VT52 bytes: none for a key whose legacy form carries a
    /// parameter, since VT52 mode has no modifier parameter, and `held` for
    /// Enter, Tab, Backspace and Escape, whose table columns carry none.
    fn comparable_held(key: FunctionalKey, held: KeyModifiers) -> KeyModifiers {
        match key {
            FunctionalKey::Enter
            | FunctionalKey::Tab
            | FunctionalKey::Backspace
            | FunctionalKey::Escape => held,
            _ => NONE,
        }
    }

    #[test]
    fn a_key_with_no_vt52_entry_keeps_its_unmodified_legacy_ansi_bytes() {
        for key in no_vt52_entry() {
            for modes in [vt52(0), vt52_application_cursor(0)] {
                for held in [NONE, SHIFT, CTRL] {
                    assert_eq!(
                        press(key, held, &modes),
                        press(key, comparable_held(key, held), &legacy_ansi(&modes)),
                        "{key:?} {held:?}"
                    );
                }
            }
        }
        assert_eq!(press(FunctionalKey::Home, NONE, &vt52(0)), b"\x1b[H");
        assert_eq!(press(function_key(5), NONE, &vt52(0)), b"\x1b[15~");
    }

    #[test]
    fn kitty_flags_and_modify_other_keys_left_over_from_ansi_mode_do_not_change_such_a_key() {
        for key in no_vt52_entry() {
            for flags in [1, 2, 1 | 2, 8, 1 | 2 | 8, 1 | 2 | 4 | 8 | 16] {
                for level in [0, 1, 2] {
                    for held in [NONE, SHIFT, CTRL] {
                        for kind in [
                            KeyEventType::Press,
                            KeyEventType::Repeat,
                            KeyEventType::Release,
                        ] {
                            let modes = EncodeModes {
                                modify_other_keys: level,
                                ..vt52(flags)
                            };
                            assert_eq!(
                                sent(key, held, kind, &modes),
                                sent(key, comparable_held(key, held), kind, &legacy_ansi(&modes)),
                                "{key:?} {held:?} {kind:?} flags {flags} level {level}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_modifier_adds_no_parameter_to_a_key_with_no_vt52_entry() {
        let vt52 = vt52(0);
        for (key, expected) in [
            (FunctionalKey::Home, &b"\x1b[H"[..]),
            (FunctionalKey::End, b"\x1b[F"),
            (FunctionalKey::Insert, b"\x1b[2~"),
            (FunctionalKey::Delete, b"\x1b[3~"),
            (FunctionalKey::PageUp, b"\x1b[5~"),
            (FunctionalKey::PageDown, b"\x1b[6~"),
            (function_key(5), b"\x1b[15~"),
            (function_key(12), b"\x1b[24~"),
            (FunctionalKey::Menu, b"\x1b[29~"),
        ] {
            for held in [SHIFT, CTRL, CTRL_ALT, ALT, SUPER] {
                assert_eq!(press(key, held, &vt52), expected, "{key:?} {held:?}");
            }
        }
        // In ANSI mode the same keys carry the parameter.
        assert_eq!(
            press(FunctionalKey::Home, SHIFT, &ansi(&vt52)),
            b"\x1b[1;2H"
        );
        assert_eq!(
            press(FunctionalKey::Delete, CTRL, &ansi(&vt52)),
            b"\x1b[3;5~"
        );
    }

    #[test]
    fn shift_home_is_home_and_ctrl_delete_is_csi_three_tilde() {
        assert_eq!(press(FunctionalKey::Home, SHIFT, &vt52(0)), b"\x1b[H");
        assert_eq!(press(FunctionalKey::Delete, CTRL, &vt52(0)), b"\x1b[3~");
        assert_eq!(
            keypad_press(KeypadKey::Home, SHIFT, &vt52(0)),
            b"\x1b[H",
            "the keypad Home is the same key"
        );
    }

    #[test]
    fn a_key_whose_only_legacy_form_is_csi_u_sends_nothing_in_vt52_mode() {
        for key in [
            function_key(13),
            function_key(35),
            FunctionalKey::PrintScreen,
            FunctionalKey::Pause,
            FunctionalKey::Media(MediaKey::PlayPause),
            FunctionalKey::Media(MediaKey::RaiseVolume),
        ] {
            for held in [NONE, SHIFT, CTRL, CTRL_ALT] {
                assert_eq!(press(key, held, &vt52(0)), Vec::<u8>::new(), "{key:?}");
                assert_eq!(
                    press(key, held, &vt52(1 | 8)),
                    Vec::<u8>::new(),
                    "{key:?} after a kitty push"
                );
            }
            assert!(
                !press(key, NONE, &ansi(&vt52(0))).is_empty(),
                "{key:?} is a CSI u in ANSI mode"
            );
        }
    }

    #[test]
    fn a_control_key_keeps_the_alt_prefix_and_the_table_in_vt52_mode() {
        let vt52 = vt52(0);
        assert_eq!(press(FunctionalKey::Enter, ALT, &vt52), b"\x1b\r");
        assert_eq!(press(FunctionalKey::Backspace, ALT, &vt52), b"\x1b\x7f");
        assert_eq!(press(FunctionalKey::Tab, SHIFT, &vt52), b"\x1b[Z");
        assert_eq!(press(FunctionalKey::Backspace, CTRL, &vt52), b"\x08");
        assert_eq!(press(FunctionalKey::Escape, ALT, &vt52), b"\x1b\x1b");
    }

    #[test]
    fn a_control_key_combination_with_no_column_drops_the_modifiers_no_column_carries() {
        let vt52 = vt52(0);
        // Ctrl+Shift has a column of its own: Enter is CR.
        assert_eq!(press(FunctionalKey::Enter, CTRL_SHIFT, &vt52), b"\r");
        // Super, Hyper and Meta have none: the key is sent without them.
        assert_eq!(press(FunctionalKey::Tab, SUPER, &vt52), b"\t");
        assert_eq!(press(FunctionalKey::Enter, SUPER_ALT, &vt52), b"\x1b\r");
        // Ctrl+Shift+Alt has none either: Shift is dropped, as Ctrl+Alt remains.
        assert_eq!(
            press(FunctionalKey::Enter, CTRL_ALT_SHIFT, &vt52),
            b"\x1b\r"
        );
        // ANSI mode sends the `CSI u` form for each.
        assert_eq!(press(FunctionalKey::Tab, SUPER, &ansi(&vt52)), b"\x1b[9;9u");
        assert_eq!(
            press(FunctionalKey::Enter, CTRL_ALT_SHIFT, &ansi(&vt52)),
            b"\x1b[13;8u"
        );
    }

    #[test]
    fn escape_after_a_kitty_push_is_a_plain_escape_in_vt52_mode() {
        assert_eq!(press(FunctionalKey::Escape, NONE, &vt52(1)), b"\x1b");
        assert_eq!(press(FunctionalKey::Escape, NONE, &vt52(8)), b"\x1b");
        assert_eq!(
            press(FunctionalKey::Escape, NONE, &ansi(&vt52(1))),
            b"\x1b[27u"
        );
    }

    #[test]
    fn delete_after_a_kitty_push_is_legacy_with_no_release_in_vt52_mode() {
        let modes = vt52(1 | 2);
        assert_eq!(press(FunctionalKey::Delete, NONE, &modes), b"\x1b[3~");
        assert_eq!(
            sent(FunctionalKey::Delete, NONE, KeyEventType::Release, &modes),
            Vec::<u8>::new()
        );
        assert_eq!(
            sent(FunctionalKey::Delete, NONE, KeyEventType::Repeat, &modes),
            b"\x1b[3~"
        );
        assert_eq!(
            sent(
                FunctionalKey::Delete,
                NONE,
                KeyEventType::Press,
                &ansi(&modes)
            ),
            b"\x1b[3~"
        );
        assert_eq!(
            sent(
                FunctionalKey::Delete,
                NONE,
                KeyEventType::Release,
                &ansi(&modes)
            ),
            b"\x1b[3;1:3~"
        );
    }

    #[test]
    fn eight_bit_controls_do_not_open_the_csi_forms_in_vt52_mode() {
        let eight_bit = EncodeModes {
            s8c1t: S8c1t::EightBit,
            ..vt52(0)
        };
        assert_eq!(press(FunctionalKey::Delete, NONE, &eight_bit), b"\x1b[3~");
        assert_eq!(press(FunctionalKey::Home, SHIFT, &eight_bit), b"\x1b[H");
        assert_eq!(press(FunctionalKey::Delete, CTRL, &eight_bit), b"\x1b[3~");
        assert_eq!(
            press(FunctionalKey::Home, SHIFT, &ansi(&eight_bit)),
            b"\x9b1;2H"
        );
        assert_eq!(press(FunctionalKey::Tab, SHIFT, &eight_bit), b"\x1b[Z");
        assert_eq!(
            keypad_press(KeypadKey::Delete, NONE, &eight_bit),
            b"\x1b[3~"
        );
    }

    #[test]
    fn a_text_key_in_vt52_mode_keeps_its_ansi_bytes() {
        let letter = KeyEvent {
            key: KeyId::Text(crate::input::TextKey {
                unshifted: 'a',
                shifted: None,
                base_layout: None,
            }),
            mods: NONE,
            event: KeyEventType::Press,
            text: Some("a".into()),
        };
        assert_eq!(bytes(letter.encode(&vt52(0))), b"a");
    }

    #[test]
    fn ansi_mode_is_unchanged() {
        let modes = EncodeModes {
            vt52: Decanm::Ansi,
            ..vt52(0)
        };
        assert_eq!(press(FunctionalKey::Up, NONE, &modes), b"\x1b[A");
        assert_eq!(press(function_key(1), NONE, &modes), b"\x1bOP");
        assert_eq!(
            keypad_press(
                KeypadKey::Add,
                NONE,
                &EncodeModes {
                    keypad_app_mode: KeypadMode::Application,
                    ..modes
                }
            ),
            b"\x1bOk"
        );
    }

    // -- allocation ---------------------------------------------------------

    #[test]
    fn an_unmodified_press_is_a_static_slice() {
        let cases: [(FunctionalKey, EncodeModes, &'static [u8]); 5] = [
            (FunctionalKey::Up, vt52(0), b"\x1bA"),
            (function_key(1), vt52(0), b"\x1bP"),
            (
                FunctionalKey::Keypad(KeypadKey::Add),
                vt52_application_keypad(0),
                b"\x1b?k",
            ),
            (FunctionalKey::Keypad(KeypadKey::Left), vt52(0), b"\x1bD"),
            (
                FunctionalKey::Keypad(KeypadKey::Enter),
                vt52_application_keypad(0),
                b"\x1b?M",
            ),
        ];
        for (key, modes, expected) in cases {
            assert_eq!(
                event(key, NONE, KeyEventType::Press).encode(&modes),
                TerminalInputPayload::Many(expected),
                "{key:?}"
            );
        }
    }
}
