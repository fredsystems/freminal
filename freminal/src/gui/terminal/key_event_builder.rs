// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Building the mode-free [`KeyEvent`] from the identity of a key event.
//!
//! [`build_key_event`] reads a windowing-layer [`KeyRecord`] (the physical key,
//! the key location, the logical key, the key without modifiers, the text and
//! the per-side modifier state) and describes the event the way the terminal
//! encoder wants it. [`build_key_event_from_egui`] is the lossy fallback for an
//! egui event that has no record. Both are pure: no egui context, no channel.
//!
//! # The key
//!
//! * A key whose layout meaning without modifiers is a single character is a
//!   [`KeyId::Text`]: `unshifted` is that character, `shifted` is the logical
//!   key's character when Shift is held and it differs, and `base_layout` is the
//!   character at the same physical position on a US PC-101 keyboard when it
//!   differs. The US table is literal, in this module; it is a property of the
//!   protocol's "base layout key", not of the running platform.
//! * A keypad key is a [`KeypadKey`], named by the meaning it has with the lock
//!   state in effect: digit 5 with Num Lock on, `Begin` with it off.
//! * Every other key is a [`FunctionalKey`] taken from the logical key, or from
//!   the physical key when the logical key is unidentified.
//!
//! # The modifiers
//!
//! The modifiers come from the per-side state of the event itself, with a held
//! modifier whose side is unknown counting as held. A modifier key's own press
//! therefore shows that modifier held, and a release shows it gone, whatever
//! egui's aggregate modifiers still say. Hyper and Meta come from the same
//! per-side state, which the windowing layer follows from the Hyper and Meta
//! keys themselves because the aggregate never reports them. The lock bits are
//! not reported.
//!
//! When the held modifiers composed the text, the composing modifiers are not
//! reported as held:
//!
//! * on Windows, Ctrl and Alt held together with printable text that differs
//!   from the key without modifiers (ignoring case) is the `AltGr` aggregate,
//!   and both are dropped. Text that is the key itself is a real chord and
//!   keeps both. On Linux and the BSDs `AltGr` is its own key and Ctrl and Alt
//!   never compose text, so nothing is dropped: winit's text there is free of
//!   Ctrl;
//! * on macOS, Option held with printable text while the Option-as-Alt policy
//!   does not treat it as Alt (see the `alt_text` module) is dropped as Alt.
//!   When the policy does treat it as Alt, the windowing layer has already
//!   rewritten the text to the base character and Alt stays. With Control or
//!   Command held winit applies no policy and builds the text from the key
//!   without Option (`charactersIgnoringModifiers`), so Option is not Alt and is
//!   dropped, and Ctrl+Option+`a` is Ctrl+`a`.
//!
//! Text with a control character in it is never treated as composed text, so a
//! Ctrl+Alt chord whose record carries one keeps both modifiers. winit's `text`
//! is free of Ctrl on every platform, so real input does not reach this guard;
//! it is defensive, for a record whose text holds a control character.

use egui::Key as EguiKey;
use freminal_common::config::MacosOptionAsAlt;
use freminal_terminal_emulator::input::{
    FunctionKeyNumber, FunctionalKey, KeyEvent, KeyEventType, KeyId, KeyModifiers, KeySide,
    KeypadKey, MediaKey, ModifierKey, TextKey,
};
use freminal_windowing::{KeyRecord, KeyRepeat, KeyTransition, SideModifiers};
use winit::keyboard::{Key, KeyCode, KeyLocation, NamedKey, PhysicalKey};

use super::alt_text::{HostPlatform, TextModifier, text_modifier};

/// Declares the function key table: for each of `F1` to `F35`, the winit named
/// key, the winit physical code and the egui key, in that order. The position
/// in the table is the function key number minus one.
macro_rules! function_key_table {
    ($($name:ident),+ $(,)?) => {
        const FUNCTION_KEYS: &[(NamedKey, KeyCode, EguiKey)] =
            &[$((NamedKey::$name, KeyCode::$name, EguiKey::$name)),+];
    };
}

function_key_table!(
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21,
    F22, F23, F24, F25, F26, F27, F28, F29, F30, F31, F32, F33, F34, F35,
);

/// The character a US PC-101 keyboard types at each physical position, without
/// Shift. `IntlBackslash` has no US key and is absent.
const US_PC101: &[(KeyCode, char)] = &[
    (KeyCode::KeyA, 'a'),
    (KeyCode::KeyB, 'b'),
    (KeyCode::KeyC, 'c'),
    (KeyCode::KeyD, 'd'),
    (KeyCode::KeyE, 'e'),
    (KeyCode::KeyF, 'f'),
    (KeyCode::KeyG, 'g'),
    (KeyCode::KeyH, 'h'),
    (KeyCode::KeyI, 'i'),
    (KeyCode::KeyJ, 'j'),
    (KeyCode::KeyK, 'k'),
    (KeyCode::KeyL, 'l'),
    (KeyCode::KeyM, 'm'),
    (KeyCode::KeyN, 'n'),
    (KeyCode::KeyO, 'o'),
    (KeyCode::KeyP, 'p'),
    (KeyCode::KeyQ, 'q'),
    (KeyCode::KeyR, 'r'),
    (KeyCode::KeyS, 's'),
    (KeyCode::KeyT, 't'),
    (KeyCode::KeyU, 'u'),
    (KeyCode::KeyV, 'v'),
    (KeyCode::KeyW, 'w'),
    (KeyCode::KeyX, 'x'),
    (KeyCode::KeyY, 'y'),
    (KeyCode::KeyZ, 'z'),
    (KeyCode::Digit0, '0'),
    (KeyCode::Digit1, '1'),
    (KeyCode::Digit2, '2'),
    (KeyCode::Digit3, '3'),
    (KeyCode::Digit4, '4'),
    (KeyCode::Digit5, '5'),
    (KeyCode::Digit6, '6'),
    (KeyCode::Digit7, '7'),
    (KeyCode::Digit8, '8'),
    (KeyCode::Digit9, '9'),
    (KeyCode::Backquote, '`'),
    (KeyCode::Minus, '-'),
    (KeyCode::Equal, '='),
    (KeyCode::BracketLeft, '['),
    (KeyCode::BracketRight, ']'),
    (KeyCode::Backslash, '\\'),
    (KeyCode::Semicolon, ';'),
    (KeyCode::Quote, '\''),
    (KeyCode::Comma, ','),
    (KeyCode::Period, '.'),
    (KeyCode::Slash, '/'),
    (KeyCode::Space, ' '),
];

/// The egui keys that stand for one US character, and that character.
const EGUI_TEXT_KEYS: &[(EguiKey, char)] = &[
    (EguiKey::A, 'a'),
    (EguiKey::B, 'b'),
    (EguiKey::C, 'c'),
    (EguiKey::D, 'd'),
    (EguiKey::E, 'e'),
    (EguiKey::F, 'f'),
    (EguiKey::G, 'g'),
    (EguiKey::H, 'h'),
    (EguiKey::I, 'i'),
    (EguiKey::J, 'j'),
    (EguiKey::K, 'k'),
    (EguiKey::L, 'l'),
    (EguiKey::M, 'm'),
    (EguiKey::N, 'n'),
    (EguiKey::O, 'o'),
    (EguiKey::P, 'p'),
    (EguiKey::Q, 'q'),
    (EguiKey::R, 'r'),
    (EguiKey::S, 's'),
    (EguiKey::T, 't'),
    (EguiKey::U, 'u'),
    (EguiKey::V, 'v'),
    (EguiKey::W, 'w'),
    (EguiKey::X, 'x'),
    (EguiKey::Y, 'y'),
    (EguiKey::Z, 'z'),
    (EguiKey::Num0, '0'),
    (EguiKey::Num1, '1'),
    (EguiKey::Num2, '2'),
    (EguiKey::Num3, '3'),
    (EguiKey::Num4, '4'),
    (EguiKey::Num5, '5'),
    (EguiKey::Num6, '6'),
    (EguiKey::Num7, '7'),
    (EguiKey::Num8, '8'),
    (EguiKey::Num9, '9'),
    (EguiKey::Backtick, '`'),
    (EguiKey::Minus, '-'),
    (EguiKey::Equals, '='),
    (EguiKey::Plus, '+'),
    (EguiKey::OpenBracket, '['),
    (EguiKey::CloseBracket, ']'),
    (EguiKey::Backslash, '\\'),
    (EguiKey::Semicolon, ';'),
    (EguiKey::Quote, '\''),
    (EguiKey::Comma, ','),
    (EguiKey::Period, '.'),
    (EguiKey::Slash, '/'),
    (EguiKey::Space, ' '),
];

/// The keypad digit keys, indexed by the digit.
const KEYPAD_DIGITS: [KeypadKey; 10] = [
    KeypadKey::Digit0,
    KeypadKey::Digit1,
    KeypadKey::Digit2,
    KeypadKey::Digit3,
    KeypadKey::Digit4,
    KeypadKey::Digit5,
    KeypadKey::Digit6,
    KeypadKey::Digit7,
    KeypadKey::Digit8,
    KeypadKey::Digit9,
];

/// Describe the key event `record` recorded.
///
/// `sides` is the per-side modifier state the event is read under, `platform`
/// and `option_policy` decide whether Alt or Option composed the text (see the
/// module documentation). `None` for a key that has no identity in the
/// protocol: an unmapped logical key with no usable physical key, or a keypad
/// key the protocol does not name.
#[must_use]
pub(super) fn build_key_event(
    record: &KeyRecord,
    sides: SideModifiers,
    platform: HostPlatform,
    option_policy: MacosOptionAsAlt,
) -> Option<KeyEvent> {
    let key = key_id(record, sides)?;
    Some(KeyEvent {
        key,
        mods: modifiers(record, sides, platform, option_policy),
        event: event_type(record),
        text: record
            .text
            .as_deref()
            .filter(|text| !text.is_empty())
            .map(Box::from),
    })
}

/// Describe the printable text of a record whose key has no identity in the
/// protocol, as text with no key and no modifiers.
///
/// This is the fallback for a record [`build_key_event`] gives up on: the text
/// the key produced still reaches the application. `None` when the record has
/// no text or its text holds a control character (that is what Ctrl made of
/// the key, not typed text).
#[must_use]
pub(super) fn build_pure_text_event(record: &KeyRecord) -> Option<KeyEvent> {
    if !has_composed_text(record) {
        return None;
    }
    let text = record.text.as_deref()?;
    Some(KeyEvent {
        key: KeyId::PureText,
        mods: KeyModifiers::NONE,
        event: event_type(record),
        text: Some(Box::from(text)),
    })
}

/// Describe an egui event that has no [`KeyRecord`], from egui's own data.
///
/// This is lossy: egui carries no key without modifiers, no location and no
/// text on a key event, so a key is a [`TextKey`] with only an `unshifted`
/// character (never a shifted or base-layout alternate) and the text arrives as
/// a separate [`KeyId::PureText`] event. Ctrl, Alt and Shift come from egui's
/// modifiers and Super from `sides`. Only tests and fixtures produce
/// record-less events in production; every real key event has a record.
/// `None` for an event that is not a key or text, or a key with no protocol
/// identity.
#[must_use]
pub(super) fn build_key_event_from_egui(
    event: &egui::Event,
    sides: SideModifiers,
) -> Option<KeyEvent> {
    match event {
        egui::Event::Key {
            key,
            modifiers,
            pressed,
            repeat,
            ..
        } => Some(KeyEvent {
            key: egui_key_id(*key)?,
            mods: KeyModifiers {
                shift: modifiers.shift,
                ctrl: modifiers.ctrl,
                alt: modifiers.alt,
                super_key: sides.super_key.is_held(),
                ..KeyModifiers::NONE
            },
            event: match (*pressed, *repeat) {
                (false, _) => KeyEventType::Release,
                (true, true) => KeyEventType::Repeat,
                (true, false) => KeyEventType::Press,
            },
            text: None,
        }),
        egui::Event::Text(text) if !text.is_empty() => Some(KeyEvent {
            key: KeyId::PureText,
            mods: KeyModifiers::NONE,
            event: KeyEventType::Press,
            text: Some(Box::from(text.as_str())),
        }),
        _ => None,
    }
}

/// The press, repeat or release `record` describes.
const fn event_type(record: &KeyRecord) -> KeyEventType {
    match (record.transition, record.repeat) {
        (KeyTransition::Release, _) => KeyEventType::Release,
        (KeyTransition::Press, KeyRepeat::Repeat) => KeyEventType::Repeat,
        (KeyTransition::Press, KeyRepeat::First) => KeyEventType::Press,
    }
}

/// The modifiers held once the event took effect, less the ones that composed
/// its text.
fn modifiers(
    record: &KeyRecord,
    sides: SideModifiers,
    platform: HostPlatform,
    option_policy: MacosOptionAsAlt,
) -> KeyModifiers {
    let mut mods = KeyModifiers {
        shift: sides.shift.is_held(),
        ctrl: sides.control.is_held(),
        alt: sides.alt.is_held(),
        super_key: sides.super_key.is_held(),
        hyper: sides.hyper.is_held(),
        meta: sides.meta.is_held(),
        ..KeyModifiers::NONE
    };
    if !has_composed_text(record) {
        return mods;
    }
    match platform {
        HostPlatform::Windows => {
            // Windows reports AltGr as Ctrl+Alt, so a text that differs from
            // its key is the AltGr level of the layout. Text that is the key
            // itself is a real Ctrl+Alt chord.
            if mods.ctrl && mods.alt && !text_is_the_key(record) {
                mods.ctrl = false;
                mods.alt = false;
            }
        }
        HostPlatform::MacOs => {
            // On macOS the decision reads only the per-side state and the
            // policy, so egui's aggregate modifiers are not consulted. winit
            // applies Option-as-Alt only with neither Control nor Command held,
            // so with one held Option is not Alt whatever the policy says, and
            // `text_modifier` is `Plain`. The text of such an event is the key
            // without Option, which is still printable, so Option is dropped.
            if mods.alt && text_modifier(option_policy, sides) == TextModifier::Plain {
                mods.alt = false;
            }
        }
        // AltGr is a key of its own on Linux and the BSDs: Ctrl and Alt never
        // compose text there, and winit's text is free of Ctrl.
        HostPlatform::Other => {}
    }
    mods
}

/// Whether the record's text is the key it was typed on, case aside.
///
/// Shift alone changes the case of a letter, so a case difference is not a
/// composed character; any other difference (`@` on the `q` key) is one.
fn text_is_the_key(record: &KeyRecord) -> bool {
    let Some(key) = key_char(&record.key_without_modifiers) else {
        return false;
    };
    record
        .text
        .as_deref()
        .and_then(single_char)
        .is_some_and(|typed| typed.to_lowercase().eq(key.to_lowercase()))
}

/// Whether the record's text is printable: present, and with no control
/// character. Text with a control character in it is not composed text (a
/// defensive guard: winit's `text` is free of Ctrl).
fn has_composed_text(record: &KeyRecord) -> bool {
    record
        .text
        .as_deref()
        .is_some_and(|text| !text.is_empty() && !text.chars().any(char::is_control))
}

/// The identity of the key.
fn key_id(record: &KeyRecord, sides: SideModifiers) -> Option<KeyId> {
    if is_keypad(record) {
        return keypad_key(record).map(|key| KeyId::Functional(FunctionalKey::Keypad(key)));
    }
    if let Some(unshifted) = key_char(&record.key_without_modifiers) {
        return Some(KeyId::Text(text_key(record, sides, unshifted)));
    }
    functional_key(record).map(KeyId::Functional)
}

/// The one character a key stands for: a single-character `Character` key, or
/// Space.
fn key_char(key: &Key) -> Option<char> {
    match key {
        Key::Character(text) => single_char(text),
        Key::Named(NamedKey::Space) => Some(' '),
        _ => None,
    }
}

/// The character of `text` when it is exactly one.
fn single_char(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let first = chars.next()?;
    chars.next().is_none().then_some(first)
}

/// The text key for a record whose key without modifiers is `unshifted`.
fn text_key(record: &KeyRecord, sides: SideModifiers, unshifted: char) -> TextKey {
    let shifted = if sides.shift.is_held() {
        key_char(&record.logical_key).filter(|shifted| *shifted != unshifted)
    } else {
        None
    };
    let base_layout = match record.physical_key {
        PhysicalKey::Code(code) => us_char(code).filter(|base| *base != unshifted),
        PhysicalKey::Unidentified(_) => None,
    };
    TextKey {
        unshifted,
        shifted,
        base_layout,
    }
}

/// The character a US PC-101 keyboard types at `code`.
fn us_char(code: KeyCode) -> Option<char> {
    US_PC101
        .iter()
        .find_map(|(candidate, c)| (*candidate == code).then_some(*c))
}

/// Whether the record is a keypad key, by location or by physical code.
fn is_keypad(record: &KeyRecord) -> bool {
    record.location == KeyLocation::Numpad
        || matches!(record.physical_key, PhysicalKey::Code(code) if is_numpad_code(code))
}

/// Whether `code` is a keypad key.
const fn is_numpad_code(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::Numpad0
            | KeyCode::Numpad1
            | KeyCode::Numpad2
            | KeyCode::Numpad3
            | KeyCode::Numpad4
            | KeyCode::Numpad5
            | KeyCode::Numpad6
            | KeyCode::Numpad7
            | KeyCode::Numpad8
            | KeyCode::Numpad9
            | KeyCode::NumpadAdd
            | KeyCode::NumpadBackspace
            | KeyCode::NumpadClear
            | KeyCode::NumpadClearEntry
            | KeyCode::NumpadComma
            | KeyCode::NumpadDecimal
            | KeyCode::NumpadDivide
            | KeyCode::NumpadEnter
            | KeyCode::NumpadEqual
            | KeyCode::NumpadHash
            | KeyCode::NumpadMultiply
            | KeyCode::NumpadParenLeft
            | KeyCode::NumpadParenRight
            | KeyCode::NumpadStar
            | KeyCode::NumpadSubtract
    )
}

/// The keypad key a keypad record is, from its logical key.
///
/// With Num Lock on the logical key is the digit or operator; with it off it
/// is the navigation key. Which variant comes back therefore carries the lock
/// state.
fn keypad_key(record: &KeyRecord) -> Option<KeypadKey> {
    let code = match record.physical_key {
        PhysicalKey::Code(code) => Some(code),
        PhysicalKey::Unidentified(_) => None,
    };
    match &record.logical_key {
        Key::Character(text) => {
            if code == Some(KeyCode::NumpadComma) {
                return Some(KeypadKey::Separator);
            }
            keypad_char(single_char(text)?, code)
        }
        Key::Named(named) => keypad_named(*named),
        Key::Unidentified(_) if code == Some(KeyCode::Numpad5) => Some(KeypadKey::Begin),
        _ => None,
    }
}

/// The keypad key for the character `c` on the physical key `code`.
fn keypad_char(c: char, code: Option<KeyCode>) -> Option<KeypadKey> {
    match c {
        '0'..='9' => {
            let digit = usize::try_from(c.to_digit(10)?).ok()?;
            KEYPAD_DIGITS.get(digit).copied()
        }
        '.' => Some(KeypadKey::Decimal),
        ',' if code == Some(KeyCode::NumpadDecimal) => Some(KeypadKey::Decimal),
        ',' => Some(KeypadKey::Separator),
        '/' => Some(KeypadKey::Divide),
        '*' => Some(KeypadKey::Multiply),
        '-' => Some(KeypadKey::Subtract),
        '+' => Some(KeypadKey::Add),
        '=' => Some(KeypadKey::Equal),
        _ => None,
    }
}

/// The keypad key for a named logical key.
const fn keypad_named(named: NamedKey) -> Option<KeypadKey> {
    match named {
        NamedKey::Enter => Some(KeypadKey::Enter),
        NamedKey::ArrowUp => Some(KeypadKey::Up),
        NamedKey::ArrowDown => Some(KeypadKey::Down),
        NamedKey::ArrowLeft => Some(KeypadKey::Left),
        NamedKey::ArrowRight => Some(KeypadKey::Right),
        NamedKey::Home => Some(KeypadKey::Home),
        NamedKey::End => Some(KeypadKey::End),
        NamedKey::PageUp => Some(KeypadKey::PageUp),
        NamedKey::PageDown => Some(KeypadKey::PageDown),
        NamedKey::Insert => Some(KeypadKey::Insert),
        NamedKey::Delete => Some(KeypadKey::Delete),
        NamedKey::Clear => Some(KeypadKey::Begin),
        _ => None,
    }
}

/// The functional key of a non-keypad record: from the logical key, or from
/// the physical key when the logical key is unidentified.
fn functional_key(record: &KeyRecord) -> Option<FunctionalKey> {
    let named = match &record.logical_key {
        Key::Named(named) => *named,
        Key::Unidentified(_) => match record.physical_key {
            PhysicalKey::Code(code) => named_for_code(code)?,
            PhysicalKey::Unidentified(_) => return None,
        },
        Key::Character(_) | Key::Dead(_) => return None,
    };
    functional_for_named(named, modifier_side(record))
}

/// The side of a modifier key record: from the physical code when it names a
/// side, otherwise from the location, and left when neither does.
const fn modifier_side(record: &KeyRecord) -> KeySide {
    match record.physical_key {
        PhysicalKey::Code(
            KeyCode::ShiftRight | KeyCode::ControlRight | KeyCode::AltRight | KeyCode::SuperRight,
        ) => KeySide::Right,
        PhysicalKey::Code(
            KeyCode::ShiftLeft | KeyCode::ControlLeft | KeyCode::AltLeft | KeyCode::SuperLeft,
        ) => KeySide::Left,
        _ => match record.location {
            KeyLocation::Right => KeySide::Right,
            _ => KeySide::Left,
        },
    }
}

/// The named key a physical code stands for, for a record whose logical key is
/// unidentified. A modifier code maps to the modifier; its side is read
/// separately.
fn named_for_code(code: KeyCode) -> Option<NamedKey> {
    if let Some((named, _, _)) = FUNCTION_KEYS.iter().find(|(_, c, _)| *c == code) {
        return Some(*named);
    }
    match code {
        KeyCode::Escape => Some(NamedKey::Escape),
        KeyCode::Enter => Some(NamedKey::Enter),
        KeyCode::Tab => Some(NamedKey::Tab),
        KeyCode::Backspace => Some(NamedKey::Backspace),
        KeyCode::Insert => Some(NamedKey::Insert),
        KeyCode::Delete => Some(NamedKey::Delete),
        KeyCode::ArrowLeft => Some(NamedKey::ArrowLeft),
        KeyCode::ArrowRight => Some(NamedKey::ArrowRight),
        KeyCode::ArrowUp => Some(NamedKey::ArrowUp),
        KeyCode::ArrowDown => Some(NamedKey::ArrowDown),
        KeyCode::PageUp => Some(NamedKey::PageUp),
        KeyCode::PageDown => Some(NamedKey::PageDown),
        KeyCode::Home => Some(NamedKey::Home),
        KeyCode::End => Some(NamedKey::End),
        KeyCode::CapsLock => Some(NamedKey::CapsLock),
        KeyCode::ScrollLock => Some(NamedKey::ScrollLock),
        KeyCode::NumLock => Some(NamedKey::NumLock),
        KeyCode::PrintScreen => Some(NamedKey::PrintScreen),
        KeyCode::Pause => Some(NamedKey::Pause),
        KeyCode::ContextMenu => Some(NamedKey::ContextMenu),
        KeyCode::ShiftLeft | KeyCode::ShiftRight => Some(NamedKey::Shift),
        KeyCode::ControlLeft | KeyCode::ControlRight => Some(NamedKey::Control),
        KeyCode::AltLeft | KeyCode::AltRight => Some(NamedKey::Alt),
        KeyCode::SuperLeft | KeyCode::SuperRight => Some(NamedKey::Super),
        KeyCode::Hyper => Some(NamedKey::Hyper),
        KeyCode::Meta => Some(NamedKey::Meta),
        KeyCode::MediaPlayPause => Some(NamedKey::MediaPlayPause),
        KeyCode::MediaStop => Some(NamedKey::MediaStop),
        KeyCode::MediaTrackNext => Some(NamedKey::MediaTrackNext),
        KeyCode::MediaTrackPrevious => Some(NamedKey::MediaTrackPrevious),
        KeyCode::AudioVolumeDown => Some(NamedKey::AudioVolumeDown),
        KeyCode::AudioVolumeUp => Some(NamedKey::AudioVolumeUp),
        KeyCode::AudioVolumeMute => Some(NamedKey::AudioVolumeMute),
        _ => None,
    }
}

/// The functional key a named key is. `side` is the side of a modifier key.
fn functional_for_named(named: NamedKey, side: KeySide) -> Option<FunctionalKey> {
    if let Some(number) = function_key_number(named) {
        return Some(FunctionalKey::F(number));
    }
    match named {
        NamedKey::Escape => Some(FunctionalKey::Escape),
        NamedKey::Enter => Some(FunctionalKey::Enter),
        NamedKey::Tab => Some(FunctionalKey::Tab),
        NamedKey::Backspace => Some(FunctionalKey::Backspace),
        NamedKey::Insert => Some(FunctionalKey::Insert),
        NamedKey::Delete => Some(FunctionalKey::Delete),
        NamedKey::ArrowLeft => Some(FunctionalKey::Left),
        NamedKey::ArrowRight => Some(FunctionalKey::Right),
        NamedKey::ArrowUp => Some(FunctionalKey::Up),
        NamedKey::ArrowDown => Some(FunctionalKey::Down),
        NamedKey::PageUp => Some(FunctionalKey::PageUp),
        NamedKey::PageDown => Some(FunctionalKey::PageDown),
        NamedKey::Home => Some(FunctionalKey::Home),
        NamedKey::End => Some(FunctionalKey::End),
        NamedKey::CapsLock => Some(FunctionalKey::CapsLock),
        NamedKey::ScrollLock => Some(FunctionalKey::ScrollLock),
        NamedKey::NumLock => Some(FunctionalKey::NumLock),
        NamedKey::PrintScreen => Some(FunctionalKey::PrintScreen),
        NamedKey::Pause => Some(FunctionalKey::Pause),
        NamedKey::ContextMenu => Some(FunctionalKey::Menu),
        _ => media_key(named)
            .map(FunctionalKey::Media)
            .or_else(|| modifier_key(named, side).map(FunctionalKey::Modifier)),
    }
}

/// The function key number of `named`, for `F1` to `F35`.
fn function_key_number(named: NamedKey) -> Option<FunctionKeyNumber> {
    let index = FUNCTION_KEYS.iter().position(|(n, _, _)| *n == named)?;
    FunctionKeyNumber::new(u8::try_from(index.checked_add(1)?).ok()?)
}

/// The media key `named` is. There is no reverse key on a keyboard winit names.
const fn media_key(named: NamedKey) -> Option<MediaKey> {
    match named {
        NamedKey::MediaPlay => Some(MediaKey::Play),
        NamedKey::MediaPause => Some(MediaKey::Pause),
        NamedKey::MediaPlayPause => Some(MediaKey::PlayPause),
        NamedKey::MediaStop => Some(MediaKey::Stop),
        NamedKey::MediaFastForward => Some(MediaKey::FastForward),
        NamedKey::MediaRewind => Some(MediaKey::Rewind),
        NamedKey::MediaTrackNext => Some(MediaKey::TrackNext),
        NamedKey::MediaTrackPrevious => Some(MediaKey::TrackPrevious),
        NamedKey::MediaRecord => Some(MediaKey::Record),
        NamedKey::AudioVolumeDown => Some(MediaKey::LowerVolume),
        NamedKey::AudioVolumeUp => Some(MediaKey::RaiseVolume),
        NamedKey::AudioVolumeMute => Some(MediaKey::MuteVolume),
        _ => None,
    }
}

/// The modifier key `named` is, on `side`. `AltGraph` is the ISO level 3 shift.
const fn modifier_key(named: NamedKey, side: KeySide) -> Option<ModifierKey> {
    match named {
        NamedKey::Shift => Some(ModifierKey::Shift(side)),
        NamedKey::Control => Some(ModifierKey::Control(side)),
        NamedKey::Alt => Some(ModifierKey::Alt(side)),
        NamedKey::Super => Some(ModifierKey::Super(side)),
        NamedKey::Hyper => Some(ModifierKey::Hyper(side)),
        NamedKey::Meta => Some(ModifierKey::Meta(side)),
        NamedKey::AltGraph => Some(ModifierKey::IsoLevel3Shift),
        _ => None,
    }
}

/// The key identity of an egui key, or `None` for a key the protocol has no
/// identity for.
fn egui_key_id(key: EguiKey) -> Option<KeyId> {
    if let Some((_, c)) = EGUI_TEXT_KEYS
        .iter()
        .find(|(candidate, _)| *candidate == key)
    {
        return Some(KeyId::Text(TextKey {
            unshifted: *c,
            shifted: None,
            base_layout: None,
        }));
    }
    if let Some(index) = FUNCTION_KEYS.iter().position(|(_, _, k)| *k == key) {
        let number = FunctionKeyNumber::new(u8::try_from(index.checked_add(1)?).ok()?)?;
        return Some(KeyId::Functional(FunctionalKey::F(number)));
    }
    let functional = match key {
        EguiKey::Escape => FunctionalKey::Escape,
        EguiKey::Enter => FunctionalKey::Enter,
        EguiKey::Tab => FunctionalKey::Tab,
        EguiKey::Backspace => FunctionalKey::Backspace,
        EguiKey::Insert => FunctionalKey::Insert,
        EguiKey::Delete => FunctionalKey::Delete,
        EguiKey::ArrowLeft => FunctionalKey::Left,
        EguiKey::ArrowRight => FunctionalKey::Right,
        EguiKey::ArrowUp => FunctionalKey::Up,
        EguiKey::ArrowDown => FunctionalKey::Down,
        EguiKey::PageUp => FunctionalKey::PageUp,
        EguiKey::PageDown => FunctionalKey::PageDown,
        EguiKey::Home => FunctionalKey::Home,
        EguiKey::End => FunctionalKey::End,
        _ => return None,
    };
    Some(KeyId::Functional(functional))
}

#[cfg(test)]
mod tests {
    use egui::Modifiers;
    use freminal_windowing::{EmittedEvents, EventIndex, KeyOrigin, ModifierSide};
    use winit::keyboard::SmolStr;

    use super::*;

    const NONE: SideModifiers = sides(
        ModifierSide::None,
        ModifierSide::None,
        ModifierSide::None,
        ModifierSide::None,
    );

    const fn sides(
        shift: ModifierSide,
        control: ModifierSide,
        alt: ModifierSide,
        super_key: ModifierSide,
    ) -> SideModifiers {
        SideModifiers {
            shift,
            control,
            alt,
            super_key,
            hyper: ModifierSide::None,
            meta: ModifierSide::None,
        }
    }

    const fn shift(side: ModifierSide) -> SideModifiers {
        sides(
            side,
            ModifierSide::None,
            ModifierSide::None,
            ModifierSide::None,
        )
    }

    const fn ctrl_alt() -> SideModifiers {
        sides(
            ModifierSide::None,
            ModifierSide::Left,
            ModifierSide::Right,
            ModifierSide::None,
        )
    }

    const fn alt(side: ModifierSide) -> SideModifiers {
        sides(
            ModifierSide::None,
            ModifierSide::None,
            side,
            ModifierSide::None,
        )
    }

    const SHIFT_HELD: KeyModifiers = KeyModifiers {
        shift: true,
        ..KeyModifiers::NONE
    };
    const CTRL_HELD: KeyModifiers = KeyModifiers {
        ctrl: true,
        ..KeyModifiers::NONE
    };
    const ALT_HELD: KeyModifiers = KeyModifiers {
        alt: true,
        ..KeyModifiers::NONE
    };
    const CTRL_ALT_HELD: KeyModifiers = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::NONE
    };

    fn character(text: &str) -> Key {
        Key::Character(SmolStr::new(text))
    }

    /// A press of `code` whose logical key and key without modifiers are given.
    fn record(code: KeyCode, logical: Key, without: Key, text: Option<&str>) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(code),
            location: KeyLocation::Standard,
            logical_key: logical,
            key_without_modifiers: without,
            text: text.map(SmolStr::new),
            text_with_all_modifiers: text.map(SmolStr::new),
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides: NONE,
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        }
    }

    /// A press of a character key: the logical key is `logical`, the key
    /// without modifiers is `without`, and the text is `text`.
    fn typed(code: KeyCode, logical: &str, without: &str, text: &str) -> KeyRecord {
        record(code, character(logical), character(without), Some(text))
    }

    /// A press of a named key with no text.
    fn named(code: KeyCode, key: NamedKey) -> KeyRecord {
        record(code, Key::Named(key), Key::Named(key), None)
    }

    /// A press of a keypad key.
    fn keypad(code: KeyCode, logical: Key, text: Option<&str>) -> KeyRecord {
        KeyRecord {
            location: KeyLocation::Numpad,
            ..record(code, logical.clone(), logical, text)
        }
    }

    fn build(record: &KeyRecord, sides: SideModifiers) -> Option<KeyEvent> {
        build_key_event(record, sides, HostPlatform::Other, MacosOptionAsAlt::None)
    }

    fn build_windows(record: &KeyRecord, sides: SideModifiers) -> Option<KeyEvent> {
        build_key_event(record, sides, HostPlatform::Windows, MacosOptionAsAlt::None)
    }

    fn build_mac(
        record: &KeyRecord,
        sides: SideModifiers,
        policy: MacosOptionAsAlt,
    ) -> Option<KeyEvent> {
        build_key_event(record, sides, HostPlatform::MacOs, policy)
    }

    fn text_key_id(unshifted: char, shifted: Option<char>, base_layout: Option<char>) -> KeyId {
        KeyId::Text(TextKey {
            unshifted,
            shifted,
            base_layout,
        })
    }

    fn event(key: KeyId, mods: KeyModifiers, event: KeyEventType, text: Option<&str>) -> KeyEvent {
        KeyEvent {
            key,
            mods,
            event,
            text: text.map(Box::from),
        }
    }

    fn press(key: KeyId, mods: KeyModifiers, text: Option<&str>) -> KeyEvent {
        event(key, mods, KeyEventType::Press, text)
    }

    fn function(number: u8) -> FunctionalKey {
        FunctionalKey::F(FunctionKeyNumber::new(number).expect("in range"))
    }

    // ── layouts ──────────────────────────────────────────────────────────

    #[test]
    fn us_a_is_an_unshifted_text_key_with_no_alternates() {
        assert_eq!(
            build(&typed(KeyCode::KeyA, "a", "a", "a"), NONE),
            Some(press(
                text_key_id('a', None, None),
                KeyModifiers::NONE,
                Some("a")
            ))
        );
    }

    #[test]
    fn us_shift_a_carries_the_shifted_character() {
        assert_eq!(
            build(
                &typed(KeyCode::KeyA, "A", "a", "A"),
                shift(ModifierSide::Left)
            ),
            Some(press(
                text_key_id('a', Some('A'), None),
                SHIFT_HELD,
                Some("A")
            ))
        );
    }

    #[test]
    fn us_shift_digit_one_carries_the_shifted_symbol() {
        assert_eq!(
            build(
                &typed(KeyCode::Digit1, "!", "1", "!"),
                shift(ModifierSide::Right)
            ),
            Some(press(
                text_key_id('1', Some('!'), None),
                SHIFT_HELD,
                Some("!")
            ))
        );
    }

    #[test]
    fn caps_lock_text_has_no_shifted_character_and_no_shift_modifier() {
        // Caps Lock makes the logical key "A" but is not Shift: the key is
        // still 'a', unshifted, and Shift is not held.
        assert_eq!(
            build(&typed(KeyCode::KeyA, "A", "a", "A"), NONE),
            Some(press(
                text_key_id('a', None, None),
                KeyModifiers::NONE,
                Some("A")
            ))
        );
    }

    #[test]
    fn shift_with_caps_lock_cancelling_it_has_no_shifted_character() {
        // Logical key "a" equals the unshifted character: nothing to report.
        assert_eq!(
            build(
                &typed(KeyCode::KeyA, "a", "a", "a"),
                shift(ModifierSide::Left)
            ),
            Some(press(text_key_id('a', None, None), SHIFT_HELD, Some("a")))
        );
    }

    #[test]
    fn azerty_e_acute_on_the_digit_two_key_has_a_base_layout_digit() {
        assert_eq!(
            build(&typed(KeyCode::Digit2, "é", "é", "é"), NONE),
            Some(press(
                text_key_id('é', None, Some('2')),
                KeyModifiers::NONE,
                Some("é")
            ))
        );
    }

    #[test]
    fn azerty_shift_two_reports_the_digit_as_shifted() {
        assert_eq!(
            build(
                &typed(KeyCode::Digit2, "2", "é", "2"),
                shift(ModifierSide::Left)
            ),
            Some(press(
                text_key_id('é', Some('2'), Some('2')),
                SHIFT_HELD,
                Some("2")
            ))
        );
    }

    #[test]
    fn azerty_a_sits_on_the_us_q_key() {
        assert_eq!(
            build(&typed(KeyCode::KeyQ, "a", "a", "a"), NONE),
            Some(press(
                text_key_id('a', None, Some('q')),
                KeyModifiers::NONE,
                Some("a")
            ))
        );
    }

    #[test]
    fn cyrillic_es_on_the_c_key_has_a_latin_base_layout() {
        assert_eq!(
            build(&typed(KeyCode::KeyC, "с", "с", "с"), NONE),
            Some(press(
                text_key_id('с', None, Some('c')),
                KeyModifiers::NONE,
                Some("с")
            ))
        );
    }

    #[test]
    fn ctrl_cyrillic_es_keeps_ctrl_and_the_control_text() {
        let record = typed(KeyCode::KeyC, "с", "с", "\u{3}");
        assert_eq!(
            build(
                &record,
                sides(
                    ModifierSide::None,
                    ModifierSide::Left,
                    ModifierSide::None,
                    ModifierSide::None,
                )
            ),
            Some(press(
                text_key_id('с', None, Some('c')),
                CTRL_HELD,
                Some("\u{3}")
            ))
        );
    }

    #[test]
    fn a_physical_key_with_no_us_position_has_no_base_layout() {
        let record = typed(KeyCode::IntlBackslash, "<", "<", "<");
        assert_eq!(
            build(&record, NONE),
            Some(press(
                text_key_id('<', None, None),
                KeyModifiers::NONE,
                Some("<")
            ))
        );
    }

    #[test]
    fn us_punctuation_positions_are_their_own_base_layout() {
        let rows = [
            (KeyCode::Backquote, '`'),
            (KeyCode::Minus, '-'),
            (KeyCode::Equal, '='),
            (KeyCode::BracketLeft, '['),
            (KeyCode::BracketRight, ']'),
            (KeyCode::Backslash, '\\'),
            (KeyCode::Semicolon, ';'),
            (KeyCode::Quote, '\''),
            (KeyCode::Comma, ','),
            (KeyCode::Period, '.'),
            (KeyCode::Slash, '/'),
        ];
        for (code, c) in rows {
            let text = c.to_string();
            assert_eq!(
                build(&typed(code, &text, &text, &text), NONE),
                Some(press(
                    text_key_id(c, None, None),
                    KeyModifiers::NONE,
                    Some(&text)
                )),
                "{code:?}"
            );
        }
    }

    #[test]
    fn dvorak_comma_on_the_w_key_has_a_base_layout() {
        assert_eq!(
            build(&typed(KeyCode::KeyW, ",", ",", ","), NONE),
            Some(press(
                text_key_id(',', None, Some('w')),
                KeyModifiers::NONE,
                Some(",")
            ))
        );
    }

    #[test]
    fn space_as_a_named_key_is_a_text_key() {
        let record = record(
            KeyCode::Space,
            Key::Named(NamedKey::Space),
            Key::Named(NamedKey::Space),
            Some(" "),
        );
        assert_eq!(
            build(&record, NONE),
            Some(press(
                text_key_id(' ', None, None),
                KeyModifiers::NONE,
                Some(" ")
            ))
        );
    }

    // ── Windows AltGr and Ctrl+Alt ───────────────────────────────────────

    #[test]
    fn windows_altgr_text_drops_the_ctrl_alt_aggregate() {
        // German layout: AltGr+Q types '@'; Windows reports AltGr as Ctrl+Alt.
        let record = typed(KeyCode::KeyQ, "@", "q", "@");
        assert_eq!(
            build_windows(&record, ctrl_alt()),
            Some(press(
                text_key_id('q', None, None),
                KeyModifiers::NONE,
                Some("@")
            ))
        );
    }

    #[test]
    fn windows_altgr_with_shift_keeps_shift() {
        let record = typed(KeyCode::KeyQ, "Ω", "q", "Ω");
        let held = sides(
            ModifierSide::Left,
            ModifierSide::Left,
            ModifierSide::Right,
            ModifierSide::None,
        );
        assert_eq!(
            build_windows(&record, held),
            Some(press(
                text_key_id('q', Some('Ω'), None),
                SHIFT_HELD,
                Some("Ω")
            ))
        );
    }

    #[test]
    fn windows_ctrl_alt_chord_whose_text_is_the_key_keeps_both_modifiers() {
        // No AltGr level made this text: it is the key itself, so Ctrl+Alt+A
        // is a chord and not the AltGr aggregate.
        let record = typed(KeyCode::KeyA, "a", "a", "a");
        assert_eq!(
            build_windows(&record, ctrl_alt()),
            Some(press(
                text_key_id('a', None, None),
                CTRL_ALT_HELD,
                Some("a")
            ))
        );
    }

    #[test]
    fn windows_ctrl_alt_shift_chord_with_a_case_change_keeps_all_three() {
        let record = typed(KeyCode::KeyA, "A", "a", "A");
        let held = sides(
            ModifierSide::Left,
            ModifierSide::Left,
            ModifierSide::Right,
            ModifierSide::None,
        );
        let ctrl_alt_shift = KeyModifiers {
            shift: true,
            ctrl: true,
            alt: true,
            ..KeyModifiers::NONE
        };
        assert_eq!(
            build_windows(&record, held),
            Some(press(
                text_key_id('a', Some('A'), None),
                ctrl_alt_shift,
                Some("A")
            ))
        );
    }

    #[test]
    fn windows_ctrl_alt_space_keeps_both_modifiers() {
        let record = record(
            KeyCode::Space,
            Key::Named(NamedKey::Space),
            Key::Named(NamedKey::Space),
            Some(" "),
        );
        assert_eq!(
            build_windows(&record, ctrl_alt()),
            Some(press(
                text_key_id(' ', None, None),
                CTRL_ALT_HELD,
                Some(" ")
            ))
        );
    }

    #[test]
    fn linux_ctrl_alt_chord_with_keysym_text_keeps_both_modifiers() {
        // winit's Linux `text` is the keysym's text, free of Ctrl, while the
        // Ctrl-applied text is the control character. Ctrl and Alt never
        // compose text there, so the chord keeps both modifiers.
        let record = KeyRecord {
            text_with_all_modifiers: Some(SmolStr::new("\u{1}")),
            ..typed(KeyCode::KeyA, "a", "a", "a")
        };
        assert_eq!(
            build(&record, ctrl_alt()),
            Some(press(
                text_key_id('a', None, None),
                CTRL_ALT_HELD,
                Some("a")
            ))
        );
    }

    #[test]
    fn linux_ctrl_alt_space_and_digit_keep_both_modifiers() {
        let space = KeyRecord {
            text_with_all_modifiers: Some(SmolStr::new("\0")),
            ..record(
                KeyCode::Space,
                Key::Named(NamedKey::Space),
                Key::Named(NamedKey::Space),
                Some(" "),
            )
        };
        assert_eq!(
            build(&space, ctrl_alt()).map(|e| e.mods),
            Some(CTRL_ALT_HELD)
        );
        let digit = typed(KeyCode::Digit1, "1", "1", "1");
        assert_eq!(
            build(&digit, ctrl_alt()).map(|e| e.mods),
            Some(CTRL_ALT_HELD)
        );
    }

    #[test]
    fn a_real_ctrl_alt_chord_with_control_text_keeps_both_modifiers() {
        let record = typed(KeyCode::KeyA, "a", "a", "\u{1}");
        assert_eq!(
            build(&record, ctrl_alt()),
            Some(press(
                text_key_id('a', None, None),
                CTRL_ALT_HELD,
                Some("\u{1}")
            ))
        );
        assert_eq!(
            build_windows(&record, ctrl_alt()).map(|e| e.mods),
            Some(CTRL_ALT_HELD)
        );
    }

    #[test]
    fn a_ctrl_alt_chord_with_no_text_keeps_both_modifiers() {
        let record = record(KeyCode::KeyA, character("a"), character("a"), None);
        assert_eq!(
            build(&record, ctrl_alt()),
            Some(press(text_key_id('a', None, None), CTRL_ALT_HELD, None))
        );
    }

    #[test]
    fn alt_without_ctrl_off_macos_keeps_alt() {
        assert_eq!(
            build(
                &typed(KeyCode::KeyB, "b", "b", "b"),
                alt(ModifierSide::Left)
            ),
            Some(press(text_key_id('b', None, None), ALT_HELD, Some("b")))
        );
    }

    #[test]
    fn alt_with_super_off_macos_keeps_both() {
        // Off macOS only Ctrl cancels the Alt of typed text; Super does not.
        let held = sides(
            ModifierSide::None,
            ModifierSide::None,
            ModifierSide::Left,
            ModifierSide::Left,
        );
        let alt_super = KeyModifiers {
            alt: true,
            super_key: true,
            ..KeyModifiers::NONE
        };
        assert_eq!(
            build(&typed(KeyCode::KeyB, "b", "b", "b"), held),
            Some(press(text_key_id('b', None, None), alt_super, Some("b")))
        );
    }

    #[test]
    fn an_unknown_side_modifier_counts_as_held() {
        assert_eq!(
            build(
                &typed(KeyCode::KeyA, "A", "a", "A"),
                shift(ModifierSide::Unknown)
            ),
            Some(press(
                text_key_id('a', Some('A'), None),
                SHIFT_HELD,
                Some("A")
            ))
        );
    }

    // ── macOS Option ─────────────────────────────────────────────────────

    #[test]
    fn macos_option_b_follows_the_policy_and_the_held_side() {
        use ModifierSide::{Both, Left, Right, Unknown};
        // (policy, held side, whether Option acts as Alt).
        let rows = [
            (MacosOptionAsAlt::None, Left, false),
            (MacosOptionAsAlt::None, Right, false),
            (MacosOptionAsAlt::None, Both, false),
            (MacosOptionAsAlt::None, Unknown, false),
            (MacosOptionAsAlt::Left, Left, true),
            (MacosOptionAsAlt::Left, Right, false),
            (MacosOptionAsAlt::Left, Both, true),
            (MacosOptionAsAlt::Left, Unknown, false),
            (MacosOptionAsAlt::Right, Left, false),
            (MacosOptionAsAlt::Right, Right, true),
            (MacosOptionAsAlt::Right, Both, true),
            (MacosOptionAsAlt::Right, Unknown, false),
            (MacosOptionAsAlt::Both, Left, true),
            (MacosOptionAsAlt::Both, Right, true),
            (MacosOptionAsAlt::Both, Both, true),
            (MacosOptionAsAlt::Both, Unknown, true),
        ];
        for (policy, side, acts_as_alt) in rows {
            // When Option acts as Alt the windowing layer rewrote the text to
            // the base character; otherwise Option composed it.
            let text = if acts_as_alt { "b" } else { "∫" };
            let logical = if acts_as_alt { "b" } else { "∫" };
            let record = typed(KeyCode::KeyB, logical, "b", text);
            let mods = if acts_as_alt {
                ALT_HELD
            } else {
                KeyModifiers::NONE
            };
            assert_eq!(
                build_mac(&record, alt(side), policy),
                Some(press(text_key_id('b', None, None), mods, Some(text))),
                "{policy:?} {side:?}"
            );
        }
    }

    #[test]
    fn macos_option_with_command_composes_no_alt_when_text_is_printable() {
        let held = sides(
            ModifierSide::None,
            ModifierSide::None,
            ModifierSide::Left,
            ModifierSide::Left,
        );
        // winit's text with Command held is the key without Option.
        let record = typed(KeyCode::KeyB, "b", "b", "b");
        let built = build_mac(&record, held, MacosOptionAsAlt::Both);
        assert_eq!(
            built.map(|e| (e.mods.alt, e.mods.super_key)),
            Some((false, true))
        );
    }

    #[test]
    fn macos_control_option_with_winit_text_is_control_alone_whatever_the_policy() {
        // Ctrl+Option+A: winit applies no Option-as-Alt rewrite with Control
        // held, and its text is the key without Option ("a"), not control text.
        // Option is not Alt there, so only Ctrl is held.
        let held = sides(
            ModifierSide::None,
            ModifierSide::Left,
            ModifierSide::Left,
            ModifierSide::None,
        );
        let record = KeyRecord {
            text_with_all_modifiers: Some(SmolStr::new("\u{1}")),
            ..typed(KeyCode::KeyA, "a", "a", "a")
        };
        for policy in [
            MacosOptionAsAlt::None,
            MacosOptionAsAlt::Left,
            MacosOptionAsAlt::Both,
        ] {
            assert_eq!(
                build_mac(&record, held, policy),
                Some(press(text_key_id('a', None, None), CTRL_HELD, Some("a"))),
                "{policy:?}"
            );
        }
    }

    #[test]
    fn macos_option_on_a_key_with_no_text_keeps_alt() {
        // Option+Left Arrow is a word-jump, not composed text, whatever the
        // policy says.
        let record = named(KeyCode::ArrowLeft, NamedKey::ArrowLeft);
        assert_eq!(
            build_mac(&record, alt(ModifierSide::Left), MacosOptionAsAlt::None),
            Some(press(
                KeyId::Functional(FunctionalKey::Left),
                ALT_HELD,
                None
            ))
        );
    }

    #[test]
    fn macos_option_with_control_text_keeps_alt() {
        let held = sides(
            ModifierSide::None,
            ModifierSide::Left,
            ModifierSide::Left,
            ModifierSide::None,
        );
        let record = typed(KeyCode::KeyB, "b", "b", "\u{2}");
        let built = build_mac(&record, held, MacosOptionAsAlt::None);
        assert_eq!(built.map(|e| e.mods), Some(CTRL_ALT_HELD));
    }

    // ── keypad ───────────────────────────────────────────────────────────

    #[test]
    fn keypad_digit_five_with_num_lock_on() {
        let record = keypad(KeyCode::Numpad5, character("5"), Some("5"));
        assert_eq!(
            build(&record, NONE),
            Some(press(
                KeyId::Functional(FunctionalKey::Keypad(KeypadKey::Digit5)),
                KeyModifiers::NONE,
                Some("5")
            ))
        );
    }

    #[test]
    fn keypad_eight_with_num_lock_off_is_keypad_up() {
        let record = keypad(KeyCode::Numpad8, Key::Named(NamedKey::ArrowUp), None);
        assert_eq!(
            build(&record, NONE),
            Some(press(
                KeyId::Functional(FunctionalKey::Keypad(KeypadKey::Up)),
                KeyModifiers::NONE,
                None
            ))
        );
    }

    fn assert_keypad(code: KeyCode, logical: &Key, text: Option<&str>, expected: KeypadKey) {
        let record = keypad(code, logical.clone(), text);
        assert_eq!(
            build(&record, NONE),
            Some(press(
                KeyId::Functional(FunctionalKey::Keypad(expected)),
                KeyModifiers::NONE,
                text
            )),
            "{code:?} {logical:?}"
        );
    }

    #[test]
    fn keypad_characters_map_to_digits_and_operators() {
        let rows = [
            (KeyCode::Numpad0, "0", KeypadKey::Digit0),
            (KeyCode::Numpad9, "9", KeypadKey::Digit9),
            (KeyCode::NumpadDecimal, ".", KeypadKey::Decimal),
            (KeyCode::NumpadDecimal, ",", KeypadKey::Decimal),
            (KeyCode::NumpadComma, ",", KeypadKey::Separator),
            (KeyCode::NumpadDivide, "/", KeypadKey::Divide),
            (KeyCode::NumpadMultiply, "*", KeypadKey::Multiply),
            (KeyCode::NumpadSubtract, "-", KeypadKey::Subtract),
            (KeyCode::NumpadAdd, "+", KeypadKey::Add),
            (KeyCode::NumpadEqual, "=", KeypadKey::Equal),
        ];
        for (code, text, expected) in rows {
            assert_keypad(code, &character(text), Some(text), expected);
        }
    }

    #[test]
    fn keypad_named_keys_map_to_enter_and_navigation() {
        let rows = [
            (KeyCode::NumpadEnter, NamedKey::Enter, KeypadKey::Enter),
            (KeyCode::Numpad5, NamedKey::Clear, KeypadKey::Begin),
            (KeyCode::Numpad8, NamedKey::ArrowUp, KeypadKey::Up),
            (KeyCode::Numpad2, NamedKey::ArrowDown, KeypadKey::Down),
            (KeyCode::Numpad4, NamedKey::ArrowLeft, KeypadKey::Left),
            (KeyCode::Numpad6, NamedKey::ArrowRight, KeypadKey::Right),
            (KeyCode::Numpad7, NamedKey::Home, KeypadKey::Home),
            (KeyCode::Numpad1, NamedKey::End, KeypadKey::End),
            (KeyCode::Numpad9, NamedKey::PageUp, KeypadKey::PageUp),
            (KeyCode::Numpad3, NamedKey::PageDown, KeypadKey::PageDown),
            (KeyCode::Numpad0, NamedKey::Insert, KeypadKey::Insert),
            (KeyCode::NumpadDecimal, NamedKey::Delete, KeypadKey::Delete),
        ];
        for (code, key, expected) in rows {
            assert_keypad(code, &Key::Named(key), None, expected);
        }
    }

    #[test]
    fn an_unidentified_keypad_five_is_begin() {
        assert_keypad(
            KeyCode::Numpad5,
            &Key::Unidentified(winit::keyboard::NativeKey::Unidentified),
            None,
            KeypadKey::Begin,
        );
    }

    #[test]
    fn a_keypad_key_the_protocol_does_not_name_is_none() {
        let record = keypad(KeyCode::NumpadParenLeft, character("("), Some("("));
        assert_eq!(build(&record, NONE), None);
    }

    #[test]
    fn a_numpad_physical_code_is_a_keypad_key_without_the_location() {
        let record = record(KeyCode::Numpad1, character("1"), character("1"), Some("1"));
        assert_eq!(
            build(&record, NONE).map(|e| e.key),
            Some(KeyId::Functional(FunctionalKey::Keypad(KeypadKey::Digit1)))
        );
    }

    // ── functional keys ──────────────────────────────────────────────────

    #[test]
    fn f13_is_function_key_thirteen() {
        assert_eq!(
            build(&named(KeyCode::F13, NamedKey::F13), NONE),
            Some(press(
                KeyId::Functional(function(13)),
                KeyModifiers::NONE,
                None
            ))
        );
    }

    #[test]
    fn f1_and_f35_bound_the_function_keys() {
        assert_eq!(
            build(&named(KeyCode::F1, NamedKey::F1), NONE).map(|e| e.key),
            Some(KeyId::Functional(function(1)))
        );
        assert_eq!(
            build(&named(KeyCode::F35, NamedKey::F35), NONE).map(|e| e.key),
            Some(KeyId::Functional(function(35)))
        );
    }

    #[test]
    fn named_keys_map_to_functional_keys() {
        let rows = [
            (KeyCode::Escape, NamedKey::Escape, FunctionalKey::Escape),
            (KeyCode::Enter, NamedKey::Enter, FunctionalKey::Enter),
            (KeyCode::Tab, NamedKey::Tab, FunctionalKey::Tab),
            (
                KeyCode::Backspace,
                NamedKey::Backspace,
                FunctionalKey::Backspace,
            ),
            (KeyCode::Insert, NamedKey::Insert, FunctionalKey::Insert),
            (KeyCode::Delete, NamedKey::Delete, FunctionalKey::Delete),
            (KeyCode::ArrowUp, NamedKey::ArrowUp, FunctionalKey::Up),
            (KeyCode::ArrowDown, NamedKey::ArrowDown, FunctionalKey::Down),
            (KeyCode::ArrowLeft, NamedKey::ArrowLeft, FunctionalKey::Left),
            (
                KeyCode::ArrowRight,
                NamedKey::ArrowRight,
                FunctionalKey::Right,
            ),
            (KeyCode::PageUp, NamedKey::PageUp, FunctionalKey::PageUp),
            (
                KeyCode::PageDown,
                NamedKey::PageDown,
                FunctionalKey::PageDown,
            ),
            (KeyCode::Home, NamedKey::Home, FunctionalKey::Home),
            (KeyCode::End, NamedKey::End, FunctionalKey::End),
            (
                KeyCode::CapsLock,
                NamedKey::CapsLock,
                FunctionalKey::CapsLock,
            ),
            (
                KeyCode::ScrollLock,
                NamedKey::ScrollLock,
                FunctionalKey::ScrollLock,
            ),
            (KeyCode::NumLock, NamedKey::NumLock, FunctionalKey::NumLock),
            (
                KeyCode::PrintScreen,
                NamedKey::PrintScreen,
                FunctionalKey::PrintScreen,
            ),
            (KeyCode::Pause, NamedKey::Pause, FunctionalKey::Pause),
            (
                KeyCode::ContextMenu,
                NamedKey::ContextMenu,
                FunctionalKey::Menu,
            ),
        ];
        for (code, key, expected) in rows {
            assert_eq!(
                build(&named(code, key), NONE),
                Some(press(KeyId::Functional(expected), KeyModifiers::NONE, None)),
                "{key:?}"
            );
        }
    }

    #[test]
    fn media_keys_map_to_media_functional_keys() {
        let rows = [
            (NamedKey::MediaPlay, MediaKey::Play),
            (NamedKey::MediaPause, MediaKey::Pause),
            (NamedKey::MediaPlayPause, MediaKey::PlayPause),
            (NamedKey::MediaStop, MediaKey::Stop),
            (NamedKey::MediaFastForward, MediaKey::FastForward),
            (NamedKey::MediaRewind, MediaKey::Rewind),
            (NamedKey::MediaTrackNext, MediaKey::TrackNext),
            (NamedKey::MediaTrackPrevious, MediaKey::TrackPrevious),
            (NamedKey::MediaRecord, MediaKey::Record),
            (NamedKey::AudioVolumeDown, MediaKey::LowerVolume),
            (NamedKey::AudioVolumeUp, MediaKey::RaiseVolume),
            (NamedKey::AudioVolumeMute, MediaKey::MuteVolume),
        ];
        for (key, expected) in rows {
            assert_eq!(
                build(&named(KeyCode::MediaPlayPause, key), NONE).map(|e| e.key),
                Some(KeyId::Functional(FunctionalKey::Media(expected))),
                "{key:?}"
            );
        }
    }

    #[test]
    fn an_unidentified_logical_key_falls_back_to_the_physical_key() {
        let unidentified = Key::Unidentified(winit::keyboard::NativeKey::Unidentified);
        let record = record(KeyCode::ArrowLeft, unidentified.clone(), unidentified, None);
        assert_eq!(
            build(&record, NONE),
            Some(press(
                KeyId::Functional(FunctionalKey::Left),
                KeyModifiers::NONE,
                None
            ))
        );
    }

    // ── modifier keys ────────────────────────────────────────────────────

    #[test]
    fn a_modifier_press_shows_its_own_modifier_held_despite_stale_egui_state() {
        // The record's sides are taken after the key's own transition, so the
        // Shift press itself reads Shift held.
        let record = named(KeyCode::ShiftLeft, NamedKey::Shift);
        assert_eq!(
            build(&record, shift(ModifierSide::Left)),
            Some(press(
                KeyId::Functional(FunctionalKey::Modifier(ModifierKey::Shift(KeySide::Left))),
                SHIFT_HELD,
                None
            ))
        );
    }

    #[test]
    fn a_modifier_release_shows_it_gone() {
        let record = KeyRecord {
            transition: KeyTransition::Release,
            ..named(KeyCode::ShiftLeft, NamedKey::Shift)
        };
        assert_eq!(
            build(&record, NONE),
            Some(event(
                KeyId::Functional(FunctionalKey::Modifier(ModifierKey::Shift(KeySide::Left))),
                KeyModifiers::NONE,
                KeyEventType::Release,
                None
            ))
        );
    }

    #[test]
    fn modifier_keys_take_their_side_from_the_physical_code() {
        let rows = [
            (
                KeyCode::ShiftRight,
                NamedKey::Shift,
                ModifierKey::Shift(KeySide::Right),
            ),
            (
                KeyCode::ControlLeft,
                NamedKey::Control,
                ModifierKey::Control(KeySide::Left),
            ),
            (
                KeyCode::ControlRight,
                NamedKey::Control,
                ModifierKey::Control(KeySide::Right),
            ),
            (
                KeyCode::AltLeft,
                NamedKey::Alt,
                ModifierKey::Alt(KeySide::Left),
            ),
            (
                KeyCode::AltRight,
                NamedKey::Alt,
                ModifierKey::Alt(KeySide::Right),
            ),
            (
                KeyCode::SuperLeft,
                NamedKey::Super,
                ModifierKey::Super(KeySide::Left),
            ),
            (
                KeyCode::SuperRight,
                NamedKey::Super,
                ModifierKey::Super(KeySide::Right),
            ),
        ];
        for (code, key, expected) in rows {
            assert_eq!(
                build(&named(code, key), NONE).map(|e| e.key),
                Some(KeyId::Functional(FunctionalKey::Modifier(expected))),
                "{code:?}"
            );
        }
    }

    #[test]
    fn a_modifier_with_no_side_in_its_code_takes_the_location() {
        let right = KeyRecord {
            location: KeyLocation::Right,
            ..named(KeyCode::Hyper, NamedKey::Hyper)
        };
        assert_eq!(
            build(&right, NONE).map(|e| e.key),
            Some(KeyId::Functional(FunctionalKey::Modifier(
                ModifierKey::Hyper(KeySide::Right)
            )))
        );
        let unplaced = named(KeyCode::Meta, NamedKey::Meta);
        assert_eq!(
            build(&unplaced, NONE).map(|e| e.key),
            Some(KeyId::Functional(FunctionalKey::Modifier(
                ModifierKey::Meta(KeySide::Left)
            )))
        );
    }

    #[test]
    fn alt_graph_is_the_iso_level_three_shift() {
        assert_eq!(
            build(&named(KeyCode::AltRight, NamedKey::AltGraph), NONE).map(|e| e.key),
            Some(KeyId::Functional(FunctionalKey::Modifier(
                ModifierKey::IsoLevel3Shift
            )))
        );
    }

    // ── Hyper and Meta ───────────────────────────────────────────────────

    const HYPER_HELD: KeyModifiers = KeyModifiers {
        hyper: true,
        ..KeyModifiers::NONE
    };
    const META_HELD: KeyModifiers = KeyModifiers {
        meta: true,
        ..KeyModifiers::NONE
    };

    fn hyper_and_meta(hyper: ModifierSide, meta: ModifierSide) -> SideModifiers {
        SideModifiers {
            hyper,
            meta,
            ..SideModifiers::default()
        }
    }

    #[test]
    fn a_held_hyper_or_meta_is_a_modifier_of_a_text_key() {
        let a = typed(KeyCode::KeyA, "a", "a", "a");
        assert_eq!(
            build(&a, hyper_and_meta(ModifierSide::Left, ModifierSide::None)),
            Some(press(text_key_id('a', None, None), HYPER_HELD, Some("a")))
        );
        assert_eq!(
            build(&a, hyper_and_meta(ModifierSide::None, ModifierSide::Right)),
            Some(press(text_key_id('a', None, None), META_HELD, Some("a")))
        );
        // A modifier whose side is unknown still counts as held.
        assert_eq!(
            build(
                &a,
                hyper_and_meta(ModifierSide::Unknown, ModifierSide::None)
            ),
            Some(press(text_key_id('a', None, None), HYPER_HELD, Some("a")))
        );
    }

    #[test]
    fn a_hyper_press_shows_its_own_modifier_held() {
        let record = KeyRecord {
            location: KeyLocation::Left,
            ..named(KeyCode::Hyper, NamedKey::Hyper)
        };
        assert_eq!(
            build(
                &record,
                hyper_and_meta(ModifierSide::Left, ModifierSide::None)
            ),
            Some(press(
                KeyId::Functional(FunctionalKey::Modifier(ModifierKey::Hyper(KeySide::Left))),
                HYPER_HELD,
                None
            ))
        );
    }

    #[test]
    fn hyper_and_meta_held_together_set_both_bits() {
        let both = hyper_and_meta(ModifierSide::Left, ModifierSide::Left);
        let mods = build(&typed(KeyCode::KeyA, "a", "a", "a"), both).map(|e| e.mods);
        assert_eq!(
            mods,
            Some(KeyModifiers {
                hyper: true,
                meta: true,
                ..KeyModifiers::NONE
            })
        );
    }

    #[test]
    fn no_hyper_or_meta_held_leaves_both_bits_clear() {
        let mods = build(&typed(KeyCode::KeyA, "a", "a", "a"), NONE).map(|e| e.mods);
        assert_eq!(mods, Some(KeyModifiers::NONE));
    }

    // ── keys with no egui event ──────────────────────────────────────────

    #[test]
    fn the_media_keys_with_no_physical_code_are_described_from_the_logical_key() {
        let unidentified = PhysicalKey::Unidentified(winit::keyboard::NativeKeyCode::Unidentified);
        let rows = [
            (NamedKey::MediaPlay, MediaKey::Play),
            (NamedKey::MediaPause, MediaKey::Pause),
            (NamedKey::MediaFastForward, MediaKey::FastForward),
            (NamedKey::MediaRewind, MediaKey::Rewind),
            (NamedKey::MediaRecord, MediaKey::Record),
        ];
        for (key, expected) in rows {
            let record = KeyRecord {
                physical_key: unidentified,
                ..named(KeyCode::MediaPlayPause, key)
            };
            assert_eq!(
                build(&record, NONE),
                Some(press(
                    KeyId::Functional(FunctionalKey::Media(expected)),
                    KeyModifiers::NONE,
                    None
                )),
                "{key:?}"
            );
        }
    }

    // ── event type ───────────────────────────────────────────────────────

    #[test]
    fn press_repeat_and_release_are_told_apart() {
        let first = typed(KeyCode::KeyA, "a", "a", "a");
        let repeat = KeyRecord {
            repeat: KeyRepeat::Repeat,
            ..first.clone()
        };
        let release = KeyRecord {
            transition: KeyTransition::Release,
            text: None,
            ..first.clone()
        };
        let types = [&first, &repeat, &release].map(|r| build(r, NONE).map(|e| e.event));
        assert_eq!(
            types,
            [
                Some(KeyEventType::Press),
                Some(KeyEventType::Repeat),
                Some(KeyEventType::Release)
            ]
        );
    }

    #[test]
    fn a_release_is_a_release_even_with_the_repeat_flag_set() {
        let record = KeyRecord {
            transition: KeyTransition::Release,
            repeat: KeyRepeat::Repeat,
            ..typed(KeyCode::KeyA, "a", "a", "a")
        };
        assert_eq!(
            build(&record, NONE).map(|e| e.event),
            Some(KeyEventType::Release)
        );
    }

    #[test]
    fn empty_text_is_no_text() {
        let record = KeyRecord {
            text: Some(SmolStr::new("")),
            ..typed(KeyCode::KeyA, "a", "a", "a")
        };
        assert_eq!(build(&record, NONE).map(|e| e.text), Some(None));
    }

    // ── no identity ──────────────────────────────────────────────────────

    #[test]
    fn an_unmapped_logical_key_is_none() {
        assert_eq!(build(&named(KeyCode::Fn, NamedKey::Fn), NONE), None);
    }

    #[test]
    fn a_dead_key_with_no_base_character_is_none() {
        let record = record(
            KeyCode::Quote,
            Key::Dead(Some('´')),
            Key::Dead(Some('´')),
            None,
        );
        assert_eq!(build(&record, NONE), None);
    }

    #[test]
    fn a_multi_character_key_without_modifiers_is_none() {
        let record = record(KeyCode::KeyA, character("ab"), character("ab"), Some("ab"));
        assert_eq!(build(&record, NONE), None);
    }

    // ── egui fallback ────────────────────────────────────────────────────

    fn egui_key(key: EguiKey, modifiers: Modifiers, pressed: bool, repeat: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers,
        }
    }

    #[test]
    fn egui_letter_is_a_lowercase_text_key() {
        assert_eq!(
            build_key_event_from_egui(&egui_key(EguiKey::A, Modifiers::NONE, true, false), NONE),
            Some(press(
                text_key_id('a', None, None),
                KeyModifiers::NONE,
                None
            ))
        );
    }

    #[test]
    fn egui_ctrl_letter_release_carries_ctrl() {
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::NONE
        };
        assert_eq!(
            build_key_event_from_egui(&egui_key(EguiKey::C, ctrl, false, false), NONE),
            Some(event(
                text_key_id('c', None, None),
                CTRL_HELD,
                KeyEventType::Release,
                None
            ))
        );
    }

    #[test]
    fn egui_repeat_is_a_repeat_only_while_pressed() {
        let key = |pressed, repeat| {
            build_key_event_from_egui(
                &egui_key(EguiKey::Z, Modifiers::NONE, pressed, repeat),
                NONE,
            )
            .map(|e| e.event)
        };
        assert_eq!(key(true, true), Some(KeyEventType::Repeat));
        assert_eq!(key(true, false), Some(KeyEventType::Press));
        assert_eq!(key(false, true), Some(KeyEventType::Release));
    }

    #[test]
    fn egui_digits_punctuation_and_space_are_text_keys() {
        let rows = [
            (EguiKey::Num7, '7'),
            (EguiKey::Minus, '-'),
            (EguiKey::Equals, '='),
            (EguiKey::Plus, '+'),
            (EguiKey::OpenBracket, '['),
            (EguiKey::CloseBracket, ']'),
            (EguiKey::Backslash, '\\'),
            (EguiKey::Semicolon, ';'),
            (EguiKey::Quote, '\''),
            (EguiKey::Comma, ','),
            (EguiKey::Period, '.'),
            (EguiKey::Slash, '/'),
            (EguiKey::Backtick, '`'),
            (EguiKey::Space, ' '),
        ];
        for (key, c) in rows {
            assert_eq!(
                build_key_event_from_egui(&egui_key(key, Modifiers::NONE, true, false), NONE)
                    .map(|e| e.key),
                Some(text_key_id(c, None, None)),
                "{key:?}"
            );
        }
    }

    #[test]
    fn egui_named_keys_are_functional_keys() {
        let rows = [
            (EguiKey::ArrowUp, FunctionalKey::Up),
            (EguiKey::Escape, FunctionalKey::Escape),
            (EguiKey::Enter, FunctionalKey::Enter),
            (EguiKey::PageDown, FunctionalKey::PageDown),
            (EguiKey::F1, function(1)),
            (EguiKey::F13, function(13)),
            (EguiKey::F35, function(35)),
        ];
        for (key, expected) in rows {
            assert_eq!(
                build_key_event_from_egui(&egui_key(key, Modifiers::NONE, true, false), NONE)
                    .map(|e| e.key),
                Some(KeyId::Functional(expected)),
                "{key:?}"
            );
        }
    }

    #[test]
    fn egui_super_comes_from_the_sides_not_egui() {
        let held = sides(
            ModifierSide::None,
            ModifierSide::None,
            ModifierSide::None,
            ModifierSide::Unknown,
        );
        assert_eq!(
            build_key_event_from_egui(&egui_key(EguiKey::A, Modifiers::NONE, true, false), held)
                .map(|e| e.mods),
            Some(KeyModifiers {
                super_key: true,
                ..KeyModifiers::NONE
            })
        );
    }

    #[test]
    fn egui_text_is_pure_text() {
        assert_eq!(
            build_key_event_from_egui(&egui::Event::Text("é".to_owned()), NONE),
            Some(press(KeyId::PureText, KeyModifiers::NONE, Some("é")))
        );
    }

    #[test]
    fn egui_empty_text_other_events_and_unmapped_keys_are_none() {
        assert_eq!(
            build_key_event_from_egui(&egui::Event::Text(String::new()), NONE),
            None
        );
        assert_eq!(build_key_event_from_egui(&egui::Event::Copy, NONE), None);
        assert_eq!(
            build_key_event_from_egui(
                &egui_key(EguiKey::BrowserBack, Modifiers::NONE, true, false),
                NONE
            ),
            None
        );
    }

    /// A press with no identity in the protocol: the platform reports neither
    /// a logical key nor a physical one, only `text`.
    fn unidentified(text: Option<&str>) -> KeyRecord {
        let key = Key::Unidentified(winit::keyboard::NativeKey::Unidentified);
        KeyRecord {
            physical_key: PhysicalKey::Unidentified(winit::keyboard::NativeKeyCode::Unidentified),
            ..record(KeyCode::KeyA, key.clone(), key, text)
        }
    }

    #[test]
    fn a_record_with_no_key_identity_has_no_key_event_but_its_text_is_pure_text() {
        let record = unidentified(Some("é"));
        assert_eq!(build(&record, NONE), None);
        assert_eq!(
            build_pure_text_event(&record),
            Some(press(KeyId::PureText, KeyModifiers::NONE, Some("é")))
        );
    }

    #[test]
    fn pure_text_drops_the_modifiers_and_keeps_the_event_type() {
        let mut record = unidentified(Some("é"));
        record.repeat = KeyRepeat::Repeat;
        assert_eq!(
            build_pure_text_event(&record),
            Some(event(
                KeyId::PureText,
                KeyModifiers::NONE,
                KeyEventType::Repeat,
                Some("é")
            ))
        );
    }

    #[test]
    fn no_text_or_control_text_has_no_pure_text_event() {
        assert_eq!(build_pure_text_event(&unidentified(None)), None);
        assert_eq!(build_pure_text_event(&unidentified(Some(""))), None);
        assert_eq!(build_pure_text_event(&unidentified(Some("\u{3}"))), None);
    }
}
