// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the platform delivers for a key event, as plain data the GUI's real key
//! path can be driven with.
//!
//! winit's `KeyEvent` cannot be constructed outside winit, so the chain from the
//! keyboard to the GUI is modelled in three steps, each a port of the code that
//! runs in production:
//!
//! 1. [`identify`] turns a model key into what winit reports for it: the physical
//!    key, the location, the logical key and the text.
//! 2. The windowing layer's intercepts run first. The Paste key (and macOS Cmd+V,
//!    which the Linux model never produces) is read from the clipboard and
//!    injected as `Event::Paste`, with no key record. A lone Ctrl+V is forwarded
//!    as a key alone, with the paste shortcuts off: the terminal's own paste is
//!    the application's key binding. A physical key in the blocked set (keypad, media, print, pause,
//!    menu) goes to the raw-key queue while the terminal has the keyboard; it
//!    then never reaches egui-winit, and its record is built like a forwarded
//!    key's, with no egui event emitted.
//! 3. [`egui_events`] is egui-winit 0.38's `on_keyboard_input`: an `Event::Key`
//!    when the key has an egui name, then an `Event::Text` for printable text,
//!    except that a lone Ctrl+C or Ctrl+X becomes a clipboard event and Ctrl
//!    suppresses text.
//!
//! The model is a Linux host: egui's `command` modifier is `ctrl`, Super is not an
//! egui modifier, and the modifier state a modifier key's own event carries is the
//! state after the event. The model is test-only and is the place to change if
//! egui-winit's rules change.

use egui::{Event, Key as EguiKey, Modifiers};
use freminal_terminal_emulator::test_support::kitty_key_vectors::model::{
    EventKind, Key, KeyEvent, Keypad, Media, ModifierKey, Mods, Named, Side, TextKey,
};
use freminal_windowing::{
    ClipboardEvent, EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition,
    ModifierSide, RawKeyEvent, SideModifiers,
};
use winit::keyboard::{
    Key as WinitKey, KeyCode, KeyLocation, NamedKey, NativeKeyCode, PhysicalKey, SmolStr,
};

/// What the windowing layer is handed for a key event.
#[derive(Debug)]
pub(super) enum Delivery {
    /// The key reaches egui: the events the frame's `RawInput` holds, and the key
    /// record the windowing layer queues for the winit event. A paste the
    /// windowing layer injected itself has events and no record.
    Egui {
        events: Vec<Event>,
        record: Option<KeyRecord>,
    },
    /// The key is intercepted before egui and queued as a raw key. Its record
    /// is the one a forwarded key would have, with no egui event emitted.
    Raw(RawKeyEvent),
    /// winit has no name for the key, so no event can be built for it.
    Unrepresentable(&'static str),
}

/// What winit reports for a key event.
struct WinitKeyEvent {
    physical_key: PhysicalKey,
    location: KeyLocation,
    logical_key: WinitKey,
    key_without_modifiers: WinitKey,
    /// winit's `KeyEvent::text`. On Linux it is the keysym's text with Shift
    /// applied and Ctrl not.
    text: Option<SmolStr>,
    /// `KeyEventExtModifierSupplement::text_with_all_modifiers`: the same text
    /// with Ctrl applied, so Ctrl+A is the control character `\x01`.
    text_with_all_modifiers: Option<SmolStr>,
}

const LETTERS: [KeyCode; 26] = [
    KeyCode::KeyA,
    KeyCode::KeyB,
    KeyCode::KeyC,
    KeyCode::KeyD,
    KeyCode::KeyE,
    KeyCode::KeyF,
    KeyCode::KeyG,
    KeyCode::KeyH,
    KeyCode::KeyI,
    KeyCode::KeyJ,
    KeyCode::KeyK,
    KeyCode::KeyL,
    KeyCode::KeyM,
    KeyCode::KeyN,
    KeyCode::KeyO,
    KeyCode::KeyP,
    KeyCode::KeyQ,
    KeyCode::KeyR,
    KeyCode::KeyS,
    KeyCode::KeyT,
    KeyCode::KeyU,
    KeyCode::KeyV,
    KeyCode::KeyW,
    KeyCode::KeyX,
    KeyCode::KeyY,
    KeyCode::KeyZ,
];

const DIGITS: [KeyCode; 10] = [
    KeyCode::Digit0,
    KeyCode::Digit1,
    KeyCode::Digit2,
    KeyCode::Digit3,
    KeyCode::Digit4,
    KeyCode::Digit5,
    KeyCode::Digit6,
    KeyCode::Digit7,
    KeyCode::Digit8,
    KeyCode::Digit9,
];

const KEYPAD_DIGITS: [KeyCode; 10] = [
    KeyCode::Numpad0,
    KeyCode::Numpad1,
    KeyCode::Numpad2,
    KeyCode::Numpad3,
    KeyCode::Numpad4,
    KeyCode::Numpad5,
    KeyCode::Numpad6,
    KeyCode::Numpad7,
    KeyCode::Numpad8,
    KeyCode::Numpad9,
];

const FUNCTION_CODES: [KeyCode; 35] = [
    KeyCode::F1,
    KeyCode::F2,
    KeyCode::F3,
    KeyCode::F4,
    KeyCode::F5,
    KeyCode::F6,
    KeyCode::F7,
    KeyCode::F8,
    KeyCode::F9,
    KeyCode::F10,
    KeyCode::F11,
    KeyCode::F12,
    KeyCode::F13,
    KeyCode::F14,
    KeyCode::F15,
    KeyCode::F16,
    KeyCode::F17,
    KeyCode::F18,
    KeyCode::F19,
    KeyCode::F20,
    KeyCode::F21,
    KeyCode::F22,
    KeyCode::F23,
    KeyCode::F24,
    KeyCode::F25,
    KeyCode::F26,
    KeyCode::F27,
    KeyCode::F28,
    KeyCode::F29,
    KeyCode::F30,
    KeyCode::F31,
    KeyCode::F32,
    KeyCode::F33,
    KeyCode::F34,
    KeyCode::F35,
];

const FUNCTION_NAMES: [NamedKey; 35] = [
    NamedKey::F1,
    NamedKey::F2,
    NamedKey::F3,
    NamedKey::F4,
    NamedKey::F5,
    NamedKey::F6,
    NamedKey::F7,
    NamedKey::F8,
    NamedKey::F9,
    NamedKey::F10,
    NamedKey::F11,
    NamedKey::F12,
    NamedKey::F13,
    NamedKey::F14,
    NamedKey::F15,
    NamedKey::F16,
    NamedKey::F17,
    NamedKey::F18,
    NamedKey::F19,
    NamedKey::F20,
    NamedKey::F21,
    NamedKey::F22,
    NamedKey::F23,
    NamedKey::F24,
    NamedKey::F25,
    NamedKey::F26,
    NamedKey::F27,
    NamedKey::F28,
    NamedKey::F29,
    NamedKey::F30,
    NamedKey::F31,
    NamedKey::F32,
    NamedKey::F33,
    NamedKey::F34,
    NamedKey::F35,
];

/// The physical key at the position a US QWERTY layout types `c`.
fn us_physical_code(c: char) -> Option<KeyCode> {
    let byte = u8::try_from(c).ok()?;
    match byte {
        b'a'..=b'z' => LETTERS.get(usize::from(byte - b'a')).copied(),
        b'0'..=b'9' => DIGITS.get(usize::from(byte - b'0')).copied(),
        b' ' => Some(KeyCode::Space),
        b'-' => Some(KeyCode::Minus),
        b'=' => Some(KeyCode::Equal),
        b'[' => Some(KeyCode::BracketLeft),
        b']' => Some(KeyCode::BracketRight),
        b'\\' => Some(KeyCode::Backslash),
        b';' => Some(KeyCode::Semicolon),
        b'\'' => Some(KeyCode::Quote),
        b',' => Some(KeyCode::Comma),
        b'.' => Some(KeyCode::Period),
        b'/' => Some(KeyCode::Slash),
        b'`' => Some(KeyCode::Backquote),
        _ => None,
    }
}

/// The logical key winit reports for a character: Space is a named key.
fn character_key(c: char) -> WinitKey {
    if c == ' ' {
        WinitKey::Named(NamedKey::Space)
    } else {
        WinitKey::Character(SmolStr::new(c.to_string()))
    }
}

const fn standard(physical: KeyCode, logical: NamedKey) -> (KeyCode, WinitKey, KeyLocation) {
    (physical, WinitKey::Named(logical), KeyLocation::Standard)
}

const fn named_identity(named: Named) -> (KeyCode, WinitKey, KeyLocation) {
    match named {
        Named::Enter => standard(KeyCode::Enter, NamedKey::Enter),
        Named::Tab => standard(KeyCode::Tab, NamedKey::Tab),
        Named::Backspace => standard(KeyCode::Backspace, NamedKey::Backspace),
        Named::Escape => standard(KeyCode::Escape, NamedKey::Escape),
        Named::Up => standard(KeyCode::ArrowUp, NamedKey::ArrowUp),
        Named::Down => standard(KeyCode::ArrowDown, NamedKey::ArrowDown),
        Named::Left => standard(KeyCode::ArrowLeft, NamedKey::ArrowLeft),
        Named::Right => standard(KeyCode::ArrowRight, NamedKey::ArrowRight),
        Named::Home => standard(KeyCode::Home, NamedKey::Home),
        Named::End => standard(KeyCode::End, NamedKey::End),
        Named::Insert => standard(KeyCode::Insert, NamedKey::Insert),
        Named::Delete => standard(KeyCode::Delete, NamedKey::Delete),
        Named::PageUp => standard(KeyCode::PageUp, NamedKey::PageUp),
        Named::PageDown => standard(KeyCode::PageDown, NamedKey::PageDown),
        Named::Menu => standard(KeyCode::ContextMenu, NamedKey::ContextMenu),
        Named::PrintScreen => standard(KeyCode::PrintScreen, NamedKey::PrintScreen),
        Named::Pause => standard(KeyCode::Pause, NamedKey::Pause),
        Named::CapsLock => standard(KeyCode::CapsLock, NamedKey::CapsLock),
        Named::NumLock => standard(KeyCode::NumLock, NamedKey::NumLock),
        Named::ScrollLock => standard(KeyCode::ScrollLock, NamedKey::ScrollLock),
    }
}

/// A keypad key. With `NumLock` off the physical key is unchanged, so the
/// navigation meanings share the digit keys' physical code.
fn keypad_identity(keypad: Keypad) -> Result<(KeyCode, WinitKey, KeyLocation), &'static str> {
    let digit = |n: u8| {
        KEYPAD_DIGITS
            .get(usize::from(n))
            .copied()
            .ok_or("the keypad digit is outside 0 to 9")
    };
    let (code, logical) = match keypad {
        Keypad::Digit(n) => (digit(n)?, character_key(char::from(b'0' + n.min(9)))),
        Keypad::Insert => (digit(0)?, WinitKey::Named(NamedKey::Insert)),
        Keypad::End => (digit(1)?, WinitKey::Named(NamedKey::End)),
        Keypad::PageDown => (digit(3)?, WinitKey::Named(NamedKey::PageDown)),
        Keypad::Begin => (digit(5)?, WinitKey::Named(NamedKey::Clear)),
        Keypad::Home => (digit(7)?, WinitKey::Named(NamedKey::Home)),
        Keypad::Up => (digit(8)?, WinitKey::Named(NamedKey::ArrowUp)),
        Keypad::PageUp => (digit(9)?, WinitKey::Named(NamedKey::PageUp)),
        Keypad::Decimal => (KeyCode::NumpadDecimal, character_key('.')),
        Keypad::Delete => (KeyCode::NumpadDecimal, WinitKey::Named(NamedKey::Delete)),
        Keypad::Divide => (KeyCode::NumpadDivide, character_key('/')),
        Keypad::Multiply => (KeyCode::NumpadMultiply, character_key('*')),
        Keypad::Subtract => (KeyCode::NumpadSubtract, character_key('-')),
        Keypad::Add => (KeyCode::NumpadAdd, character_key('+')),
        Keypad::Enter => (KeyCode::NumpadEnter, WinitKey::Named(NamedKey::Enter)),
        Keypad::Equal => (KeyCode::NumpadEqual, character_key('=')),
        Keypad::Separator => (KeyCode::NumpadComma, character_key(',')),
    };
    Ok((code, logical, KeyLocation::Numpad))
}

/// A modifier key. winit names Hyper, Meta and `AltGraph`; it has no name for the
/// level-5 shift.
fn modifier_identity(
    modifier: ModifierKey,
    side: Side,
) -> Result<(KeyCode, WinitKey, KeyLocation), &'static str> {
    let (left, right, name) = match modifier {
        ModifierKey::Shift => (KeyCode::ShiftLeft, KeyCode::ShiftRight, NamedKey::Shift),
        ModifierKey::Control => (
            KeyCode::ControlLeft,
            KeyCode::ControlRight,
            NamedKey::Control,
        ),
        ModifierKey::Alt => (KeyCode::AltLeft, KeyCode::AltRight, NamedKey::Alt),
        ModifierKey::Super => (KeyCode::SuperLeft, KeyCode::SuperRight, NamedKey::Super),
        ModifierKey::Hyper => (KeyCode::Hyper, KeyCode::Hyper, NamedKey::Hyper),
        ModifierKey::Meta => (KeyCode::Meta, KeyCode::Meta, NamedKey::Meta),
        // Modelling assumption: ISO_Level3_Shift is what Linux reports for AltGr, which
        // winit names `AltGraph` and sits on the physical right Alt key. The model has
        // no side for this key, so it is always the right one.
        ModifierKey::IsoLevel3 => {
            return Ok((
                KeyCode::AltRight,
                WinitKey::Named(NamedKey::AltGraph),
                KeyLocation::Right,
            ));
        }
        ModifierKey::IsoLevel5 => return Err("winit has no name for the ISO level-5 shift"),
    };
    Ok(match side {
        Side::Left => (left, WinitKey::Named(name), KeyLocation::Left),
        Side::Right => (right, WinitKey::Named(name), KeyLocation::Right),
    })
}

/// A media key. Seven have a physical key winit names (the ones the windowing layer
/// intercepts).
///
/// Modelling assumption: the rest (play, pause, fast forward, rewind, record) have
/// no `KeyCode` in winit 0.30, so a Linux keyboard reports them with an
/// unidentified physical key and only a logical name. That is what the model
/// delivers; no platform was observed.
fn media_identity(media: Media) -> Result<(PhysicalKey, WinitKey), &'static str> {
    let coded =
        |code: KeyCode, name: NamedKey| Ok((PhysicalKey::Code(code), WinitKey::Named(name)));
    let uncoded = |name: NamedKey| {
        Ok((
            PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            WinitKey::Named(name),
        ))
    };
    match media {
        Media::PlayPause => coded(KeyCode::MediaPlayPause, NamedKey::MediaPlayPause),
        Media::Stop => coded(KeyCode::MediaStop, NamedKey::MediaStop),
        Media::TrackNext => coded(KeyCode::MediaTrackNext, NamedKey::MediaTrackNext),
        Media::TrackPrevious => coded(KeyCode::MediaTrackPrevious, NamedKey::MediaTrackPrevious),
        Media::VolumeUp => coded(KeyCode::AudioVolumeUp, NamedKey::AudioVolumeUp),
        Media::VolumeDown => coded(KeyCode::AudioVolumeDown, NamedKey::AudioVolumeDown),
        Media::Mute => coded(KeyCode::AudioVolumeMute, NamedKey::AudioVolumeMute),
        Media::Play => uncoded(NamedKey::MediaPlay),
        Media::Pause => uncoded(NamedKey::MediaPause),
        Media::FastForward => uncoded(NamedKey::MediaFastForward),
        Media::Rewind => uncoded(NamedKey::MediaRewind),
        Media::Record => uncoded(NamedKey::MediaRecord),
        Media::Reverse => Err("winit has no name for the media reverse key"),
    }
}

/// A text key: the logical key is the character the layout gives with the held
/// Shift, and the key without modifiers is the unshifted one.
fn text_identity(key: TextKey, mods: Mods) -> Result<(KeyCode, WinitKey, WinitKey), &'static str> {
    let code = us_physical_code(key.physical).ok_or("no physical key for this character")?;
    let logical = if mods.has(Mods::SHIFT) {
        key.shifted
    } else {
        key.unshifted
    };
    Ok((code, character_key(logical), character_key(key.unshifted)))
}

/// What winit reports for `event`, or why it cannot name the key.
fn identify(event: &KeyEvent) -> Result<WinitKeyEvent, &'static str> {
    let (physical_key, location, logical_key, key_without_modifiers) = match event.key {
        Key::Text(key) => {
            let (code, logical, without) = text_identity(key, event.mods)?;
            (
                PhysicalKey::Code(code),
                KeyLocation::Standard,
                logical,
                without,
            )
        }
        Key::Named(named) => {
            let (code, logical, location) = named_identity(named);
            (PhysicalKey::Code(code), location, logical.clone(), logical)
        }
        Key::Function(n) => {
            let index = usize::from(n).checked_sub(1);
            let code = index.and_then(|i| FUNCTION_CODES.get(i).copied());
            let name = index.and_then(|i| FUNCTION_NAMES.get(i).copied());
            let (Some(code), Some(name)) = (code, name) else {
                return Err("the function key number is outside 1 to 35");
            };
            let logical = WinitKey::Named(name);
            (
                PhysicalKey::Code(code),
                KeyLocation::Standard,
                logical.clone(),
                logical,
            )
        }
        Key::Keypad(keypad) => {
            let (code, logical, location) = keypad_identity(keypad)?;
            (PhysicalKey::Code(code), location, logical.clone(), logical)
        }
        Key::Modifier(modifier, side) => {
            let (code, logical, location) = modifier_identity(modifier, side)?;
            (PhysicalKey::Code(code), location, logical.clone(), logical)
        }
        Key::Media(media) => {
            let (physical, logical) = media_identity(media)?;
            (physical, KeyLocation::Standard, logical.clone(), logical)
        }
        Key::PureText => (
            PhysicalKey::Unidentified(NativeKeyCode::Unidentified),
            KeyLocation::Standard,
            WinitKey::Unidentified(winit::keyboard::NativeKey::Unidentified),
            WinitKey::Unidentified(winit::keyboard::NativeKey::Unidentified),
        ),
    };
    let (text, text_with_all_modifiers) = key_texts(event, &logical_key);
    Ok(WinitKeyEvent {
        physical_key,
        location,
        logical_key,
        key_without_modifiers,
        text,
        text_with_all_modifiers,
    })
}

/// The character xkbcommon makes of `c` with Ctrl held: every character from `@`
/// to `~` keeps its low five bits (`a` is `\x01`, `[` is ESC, `?` is `\x1f`),
/// Space and `2` are NUL, `3` to `7` are ESC to US, `8` is DEL, `/` is US, and
/// any other character is unchanged.
fn ctrl_applied(c: char) -> char {
    match c {
        ' ' | '2' => '\0',
        '3' => '\x1b',
        '4' => '\x1c',
        '5' => '\x1d',
        '6' => '\x1e',
        '7' | '/' => '\x1f',
        '8' => '\x7f',
        '@'..='~' => u8::try_from(c).map_or(c, |byte| char::from(byte & 0x1f)),
        other => other,
    }
}

/// winit's `text` and `text_with_all_modifiers` for `event`.
///
/// A model event's text is the text the key types. On Linux winit reports the
/// keysym's text in `text`, which Ctrl does not change, and the Ctrl-applied
/// text in `text_with_all_modifiers`. So a character key held with Ctrl has
/// the character in `text` even when the model event lists no text, and the
/// control character in `text_with_all_modifiers`. A key that produces no text
/// has neither.
fn key_texts(event: &KeyEvent, logical: &WinitKey) -> (Option<SmolStr>, Option<SmolStr>) {
    let typed = if event.text.is_empty() {
        match event.key {
            Key::Text(_) if event.mods.has(Mods::CTRL) => logical.to_text().map(SmolStr::new),
            _ => None,
        }
    } else {
        Some(SmolStr::new(event.text))
    };
    let with_ctrl = typed.as_ref().map(|text| {
        if event.mods.has(Mods::CTRL) {
            SmolStr::new(text.chars().map(ctrl_applied).collect::<String>())
        } else {
            text.clone()
        }
    });
    (typed, with_ctrl)
}

/// egui's modifiers for a Linux host: `command` is `ctrl`, and Super, Hyper, Meta
/// and the lock keys are not egui modifiers.
const fn egui_modifiers(mods: Mods) -> Modifiers {
    Modifiers {
        alt: mods.has(Mods::ALT),
        ctrl: mods.has(Mods::CTRL),
        shift: mods.has(Mods::SHIFT),
        mac_cmd: false,
        command: mods.has(Mods::CTRL),
    }
}

/// `egui_winit::key_from_named_key`, for the named keys a keyboard produces.
const fn egui_key_from_named(named: NamedKey) -> Option<EguiKey> {
    Some(match named {
        NamedKey::Enter => EguiKey::Enter,
        NamedKey::Tab => EguiKey::Tab,
        NamedKey::ArrowDown => EguiKey::ArrowDown,
        NamedKey::ArrowLeft => EguiKey::ArrowLeft,
        NamedKey::ArrowRight => EguiKey::ArrowRight,
        NamedKey::ArrowUp => EguiKey::ArrowUp,
        NamedKey::End => EguiKey::End,
        NamedKey::Home => EguiKey::Home,
        NamedKey::PageDown => EguiKey::PageDown,
        NamedKey::PageUp => EguiKey::PageUp,
        NamedKey::Backspace => EguiKey::Backspace,
        NamedKey::Delete => EguiKey::Delete,
        NamedKey::Insert => EguiKey::Insert,
        NamedKey::Escape => EguiKey::Escape,
        NamedKey::Cut => EguiKey::Cut,
        NamedKey::Copy => EguiKey::Copy,
        NamedKey::Paste => EguiKey::Paste,
        NamedKey::Space => EguiKey::Space,
        NamedKey::MediaPlayPause => EguiKey::MediaPlayPause,
        NamedKey::MediaTrackNext => EguiKey::MediaTrackNext,
        NamedKey::MediaTrackPrevious => EguiKey::MediaTrackPrevious,
        NamedKey::MediaStop => EguiKey::MediaStop,
        NamedKey::AudioVolumeMute => EguiKey::AudioVolumeMute,
        NamedKey::AudioVolumeDown => EguiKey::AudioVolumeDown,
        NamedKey::AudioVolumeUp => EguiKey::AudioVolumeUp,
        NamedKey::CapsLock => EguiKey::CapsLock,
        NamedKey::NumLock => EguiKey::NumLock,
        NamedKey::ScrollLock => EguiKey::ScrollLock,
        NamedKey::PrintScreen => EguiKey::PrintScreen,
        NamedKey::Pause => EguiKey::Pause,
        NamedKey::ContextMenu => EguiKey::Menu,
        _ => return None,
    })
}

/// `egui_winit::key_from_winit_key`: a named key by its table, a character by
/// egui's own name lookup. The F1 to F35 names are looked up by number.
fn egui_key_from_winit(key: &WinitKey) -> Option<EguiKey> {
    match key {
        WinitKey::Named(named) => egui_key_from_named(*named).or_else(|| {
            FUNCTION_NAMES
                .iter()
                .position(|name| name == named)
                .and_then(|index| EguiKey::from_name(&format!("F{}", index + 1)))
        }),
        WinitKey::Character(text) => EguiKey::from_name(text.as_str()),
        WinitKey::Unidentified(_) | WinitKey::Dead(_) => None,
    }
}

/// `egui_winit::key_from_key_code`, for the physical keys a keyboard produces.
fn egui_key_from_code(code: KeyCode) -> Option<EguiKey> {
    if let Some(index) = LETTERS.iter().position(|letter| *letter == code) {
        return u8::try_from(index)
            .ok()
            .and_then(|n| EguiKey::from_name(&char::from(b'A' + n).to_string()));
    }
    let digit = DIGITS
        .iter()
        .chain(KEYPAD_DIGITS.iter())
        .position(|digit| *digit == code)
        .map(|index| index % 10);
    if let Some(n) = digit {
        return u8::try_from(n)
            .ok()
            .and_then(|n| EguiKey::from_name(&char::from(b'0' + n).to_string()));
    }
    if let Some(index) = FUNCTION_CODES.iter().position(|f| *f == code) {
        return EguiKey::from_name(&format!("F{}", index + 1));
    }
    Some(match code {
        KeyCode::ArrowDown => EguiKey::ArrowDown,
        KeyCode::ArrowLeft => EguiKey::ArrowLeft,
        KeyCode::ArrowRight => EguiKey::ArrowRight,
        KeyCode::ArrowUp => EguiKey::ArrowUp,
        KeyCode::Escape => EguiKey::Escape,
        KeyCode::Tab => EguiKey::Tab,
        KeyCode::Backspace => EguiKey::Backspace,
        KeyCode::Enter | KeyCode::NumpadEnter => EguiKey::Enter,
        KeyCode::Insert => EguiKey::Insert,
        KeyCode::Delete => EguiKey::Delete,
        KeyCode::Home => EguiKey::Home,
        KeyCode::End => EguiKey::End,
        KeyCode::PageUp => EguiKey::PageUp,
        KeyCode::PageDown => EguiKey::PageDown,
        KeyCode::Space => EguiKey::Space,
        KeyCode::Comma => EguiKey::Comma,
        KeyCode::Period => EguiKey::Period,
        KeyCode::Semicolon => EguiKey::Semicolon,
        KeyCode::Backslash => EguiKey::Backslash,
        KeyCode::Slash | KeyCode::NumpadDivide => EguiKey::Slash,
        KeyCode::BracketLeft => EguiKey::OpenBracket,
        KeyCode::BracketRight => EguiKey::CloseBracket,
        KeyCode::Backquote => EguiKey::Backtick,
        KeyCode::Quote => EguiKey::Quote,
        KeyCode::Minus | KeyCode::NumpadSubtract => EguiKey::Minus,
        KeyCode::NumpadAdd => EguiKey::Plus,
        KeyCode::Equal => EguiKey::Equals,
        KeyCode::ShiftLeft => EguiKey::ShiftLeft,
        KeyCode::ShiftRight => EguiKey::ShiftRight,
        KeyCode::ControlLeft => EguiKey::ControlLeft,
        KeyCode::ControlRight => EguiKey::ControlRight,
        KeyCode::AltLeft => EguiKey::AltLeft,
        KeyCode::AltRight => EguiKey::AltRight,
        KeyCode::SuperLeft => EguiKey::SuperLeft,
        KeyCode::SuperRight => EguiKey::SuperRight,
        KeyCode::CapsLock => EguiKey::CapsLock,
        KeyCode::NumLock => EguiKey::NumLock,
        KeyCode::ScrollLock => EguiKey::ScrollLock,
        KeyCode::PrintScreen => EguiKey::PrintScreen,
        KeyCode::Pause => EguiKey::Pause,
        KeyCode::ContextMenu => EguiKey::Menu,
        KeyCode::MediaPlayPause => EguiKey::MediaPlayPause,
        KeyCode::MediaTrackNext => EguiKey::MediaTrackNext,
        KeyCode::MediaTrackPrevious => EguiKey::MediaTrackPrevious,
        KeyCode::MediaStop => EguiKey::MediaStop,
        KeyCode::AudioVolumeMute => EguiKey::AudioVolumeMute,
        KeyCode::AudioVolumeDown => EguiKey::AudioVolumeDown,
        KeyCode::AudioVolumeUp => EguiKey::AudioVolumeUp,
        _ => return None,
    })
}

/// `egui_winit`'s `is_printable_char`: not a control character and not in a
/// private use area.
fn is_printable_char(c: char) -> bool {
    let private_use = ('\u{e000}'..='\u{f8ff}').contains(&c)
        || ('\u{f0000}'..='\u{ffffd}').contains(&c)
        || ('\u{100000}'..='\u{10fffd}').contains(&c);
    !private_use && !c.is_ascii_control()
}

/// What the windowing layer's paste classifier makes of a key press.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PasteShortcut {
    /// Not a paste shortcut.
    None,
    /// The Paste key, or macOS Cmd+V without Shift: injected whole, with no
    /// key record.
    PasteOnly,
}

/// The windowing layer's classifier for the paste shortcuts a terminal never
/// sees as keys, on a press.
///
/// An ASCII character key is V when it is `v`; any other logical key falls back
/// to the physical V position. The clipboard is taken to hold text.
fn paste_shortcut(logical: &WinitKey, physical: PhysicalKey, mods: Modifiers) -> PasteShortcut {
    if matches!(logical, WinitKey::Named(NamedKey::Paste)) {
        return PasteShortcut::PasteOnly;
    }
    let is_v = match logical {
        WinitKey::Character(c) if c.as_str().is_ascii() => c.as_str().eq_ignore_ascii_case("v"),
        _ => physical == PhysicalKey::Code(KeyCode::KeyV),
    };
    if !is_v {
        PasteShortcut::None
    } else if mods.mac_cmd && !mods.shift {
        PasteShortcut::PasteOnly
    } else {
        // A lone Ctrl+V and macOS Cmd+Shift+V are not taken: the terminal
        // gets them as keys.
        PasteShortcut::None
    }
}

/// The windowing layer's blocked set: the physical keys the pinned egui cannot
/// deliver, routed to the raw-key queue instead of egui-winit (the keypad only
/// while the terminal has the keyboard, see [`KeypadRecipient`]).
const fn is_blocked_key(code: KeyCode) -> bool {
    matches!(
        code,
        KeyCode::PrintScreen
            | KeyCode::Pause
            | KeyCode::ContextMenu
            | KeyCode::NumpadDivide
            | KeyCode::NumpadMultiply
            | KeyCode::NumpadSubtract
            | KeyCode::NumpadAdd
            | KeyCode::NumpadEnter
            | KeyCode::NumpadEqual
            | KeyCode::NumpadComma
            | KeyCode::NumpadDecimal
            | KeyCode::NumpadStar
            | KeyCode::Numpad0
            | KeyCode::Numpad1
            | KeyCode::Numpad2
            | KeyCode::Numpad3
            | KeyCode::Numpad4
            | KeyCode::Numpad5
            | KeyCode::Numpad6
            | KeyCode::Numpad7
            | KeyCode::Numpad8
            | KeyCode::Numpad9
            | KeyCode::MediaPlayPause
            | KeyCode::MediaStop
            | KeyCode::MediaTrackNext
            | KeyCode::MediaTrackPrevious
            | KeyCode::AudioVolumeUp
            | KeyCode::AudioVolumeDown
            | KeyCode::AudioVolumeMute
    )
}

/// egui-winit's `on_keyboard_input`.
///
/// A key with an egui name (by its logical key, else by its physical key) is an
/// `Event::Key`, except that a lone Ctrl+C or Ctrl+X on a press is `Event::Copy`
/// or `Event::Cut` and nothing else. Printable text, from the winit text or else
/// the logical key's own text, follows as `Event::Text` on a press with no Ctrl.
/// egui marks a press of a key that is already down as a repeat when the frame
/// begins; `repeat` is that mark.
fn egui_events(
    winit: &WinitKeyEvent,
    transition: KeyTransition,
    repeat: KeyRepeat,
    mods: Modifiers,
) -> Vec<Event> {
    let pressed = transition == KeyTransition::Press;
    let physical = match winit.physical_key {
        PhysicalKey::Code(code) => egui_key_from_code(code),
        PhysicalKey::Unidentified(_) => None,
    };
    let mut events = Vec::new();
    if let Some(key) = egui_key_from_winit(&winit.logical_key).or(physical) {
        if pressed && mods.command_only() && key == EguiKey::X {
            return vec![Event::Cut];
        }
        if pressed && mods.command_only() && key == EguiKey::C {
            return vec![Event::Copy];
        }
        events.push(Event::Key {
            key,
            physical_key: physical,
            pressed,
            repeat: pressed && repeat == KeyRepeat::Repeat,
            modifiers: mods,
        });
    }
    let text = winit
        .text
        .as_ref()
        .map(SmolStr::as_str)
        .or_else(|| winit.logical_key.to_text());
    if let Some(text) = text
        && !text.is_empty()
        && text.chars().all(is_printable_char)
        && pressed
        && !(mods.ctrl || mods.command || mods.mac_cmd)
    {
        events.push(Event::Text(text.to_owned()));
    }
    events
}

/// The per-side modifier state after the event: each held modifier is on its left
/// key, except the one the event is about, which is on the key's own side.
fn sides_after(event: &KeyEvent) -> SideModifiers {
    let held = |modifier: Mods| {
        if event.mods.has(modifier) {
            ModifierSide::Left
        } else {
            ModifierSide::None
        }
    };
    let own = |kind: ModifierKey, modifier: Mods, fallback: ModifierSide| match event.key {
        Key::Modifier(key, side) if key == kind && event.mods.has(modifier) => match side {
            Side::Left => ModifierSide::Left,
            Side::Right => ModifierSide::Right,
        },
        _ => fallback,
    };
    SideModifiers {
        shift: own(ModifierKey::Shift, Mods::SHIFT, held(Mods::SHIFT)),
        control: own(ModifierKey::Control, Mods::CTRL, held(Mods::CTRL)),
        alt: own(ModifierKey::Alt, Mods::ALT, held(Mods::ALT)),
        super_key: own(ModifierKey::Super, Mods::SUPER, held(Mods::SUPER)),
        hyper: own(ModifierKey::Hyper, Mods::HYPER, held(Mods::HYPER)),
        meta: own(ModifierKey::Meta, Mods::META, held(Mods::META)),
    }
}

/// Which of `events` the windowing layer's classifier attributes to the key: the
/// first `Event::Key`, the first `Event::Text` and the clipboard event, if any.
fn emitted(events: &[Event]) -> EmittedEvents {
    let mut emitted = EmittedEvents::default();
    for (position, event) in events.iter().enumerate() {
        let index = EventIndex::new(position);
        match event {
            Event::Key { .. } => {
                emitted.key.get_or_insert(index);
            }
            Event::Text(_) => {
                emitted.text.get_or_insert(index);
            }
            Event::Cut => {
                emitted
                    .clipboard
                    .get_or_insert((ClipboardEvent::Cut, index));
            }
            Event::Copy => {
                emitted
                    .clipboard
                    .get_or_insert((ClipboardEvent::Copy, index));
            }
            Event::Paste(_) => {
                emitted
                    .clipboard
                    .get_or_insert((ClipboardEvent::Paste, index));
            }
            _ => {}
        }
    }
    emitted
}

/// Who the windowing layer gives a keypad key to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeypadRecipient {
    /// The raw-key queue, as while the terminal has the keyboard.
    RawQueue,
    /// egui, as while a text field has focus.
    Egui,
}

/// Everything the windowing layer does with the key event `event` while the
/// terminal has the keyboard.
pub(super) fn deliver(event: &KeyEvent) -> Delivery {
    deliver_keypad_to(event, KeypadRecipient::RawQueue)
}

/// [`deliver`], with the keypad going to `keypad`.
pub(super) fn deliver_keypad_to(event: &KeyEvent, keypad: KeypadRecipient) -> Delivery {
    let winit = match identify(event) {
        Ok(winit) => winit,
        Err(reason) => return Delivery::Unrepresentable(reason),
    };
    let transition = match event.event {
        EventKind::Release => KeyTransition::Release,
        EventKind::Press | EventKind::Repeat => KeyTransition::Press,
    };
    let repeat = if event.event == EventKind::Repeat {
        KeyRepeat::Repeat
    } else {
        KeyRepeat::First
    };
    let mods = egui_modifiers(event.mods);

    // Text delivered with no key at all reaches the frame as a text event, with
    // no key record behind it. This is the closest path the GUI has to an IME or
    // emoji commit, and it is an approximation: a real commit arrives as
    // `Event::Ime`, which the terminal widget neither enables nor handles, so the
    // real IME path is not exercised here.
    if event.key == Key::PureText {
        return Delivery::Egui {
            events: winit
                .text
                .iter()
                .map(|text| Event::Text(text.to_string()))
                .collect(),
            record: None,
        };
    }

    let shortcut = if transition == KeyTransition::Press {
        paste_shortcut(&winit.logical_key, winit.physical_key, mods)
    } else {
        PasteShortcut::None
    };
    if shortcut == PasteShortcut::PasteOnly {
        return Delivery::Egui {
            events: vec![Event::Paste("clipboard text".to_owned())],
            record: None,
        };
    }
    let record = |emitted: EmittedEvents| KeyRecord {
        physical_key: winit.physical_key,
        location: winit.location,
        logical_key: winit.logical_key.clone(),
        key_without_modifiers: winit.key_without_modifiers.clone(),
        text: winit.text.clone(),
        text_with_all_modifiers: winit.text_with_all_modifiers.clone(),
        transition,
        repeat,
        origin: KeyOrigin::Physical,
        sides: sides_after(event),
        emitted,
        queued_at: EventIndex::new(0),
    };
    if let PhysicalKey::Code(code) = winit.physical_key
        && is_blocked_key(code)
        && (keypad == KeypadRecipient::RawQueue || winit.location != KeyLocation::Numpad)
    {
        return Delivery::Raw(RawKeyEvent {
            record: record(EmittedEvents::default()),
        });
    }

    let events = egui_events(&winit, transition, repeat, mods);
    let record = record(emitted(&events));
    Delivery::Egui {
        events,
        record: Some(record),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_terminal_emulator::test_support::kitty_key_vectors::model::TextKey;

    const fn us(c: char, shifted: char) -> Key {
        Key::Text(TextKey {
            unshifted: c,
            shifted,
            physical: c,
        })
    }

    /// The events and record of a delivery that reaches egui.
    fn egui_delivery(event: &KeyEvent) -> (Vec<Event>, Option<KeyRecord>) {
        match deliver(event) {
            Delivery::Egui { events, record } => (events, record),
            other => panic!("expected a delivery to egui, got {other:?}"),
        }
    }

    #[test]
    fn ctrl_applies_the_xkbcommon_transform_to_the_text() {
        for (typed, expected) in [
            ('a', '\x01'),
            ('z', '\x1a'),
            ('@', '\0'),
            ('[', '\x1b'),
            ('\\', '\x1c'),
            (']', '\x1d'),
            ('`', '\0'),
            ('~', '\x1e'),
            (' ', '\0'),
            ('2', '\0'),
            ('3', '\x1b'),
            ('7', '\x1f'),
            ('8', '\x7f'),
            ('/', '\x1f'),
            ('1', '1'),
            ('9', '9'),
            ('-', '-'),
        ] {
            assert_eq!(ctrl_applied(typed), expected, "{typed:?}");
        }
    }

    #[test]
    fn a_ctrl_held_text_key_has_ctrl_free_text_and_ctrl_applied_all_modifiers_text() {
        let (_, record) = egui_delivery(&KeyEvent::press(us('a', 'A'), Mods::CTRL));
        let record = record.expect("a text key has a record");
        assert_eq!(record.text.as_deref(), Some("a"));
        assert_eq!(record.text_with_all_modifiers.as_deref(), Some("\x01"));
    }

    #[test]
    fn a_text_key_emits_a_key_event_then_a_text_event() {
        let (events, record) = egui_delivery(&KeyEvent::press(us('a', 'A'), Mods::NONE).text("a"));
        assert!(matches!(
            events.as_slice(),
            [
                Event::Key {
                    key: EguiKey::A,
                    pressed: true,
                    repeat: false,
                    ..
                },
                Event::Text(text),
            ] if text == "a"
        ));
        let record = record.expect("a text key has a record");
        assert_eq!(record.emitted.key, Some(EventIndex::new(0)));
        assert_eq!(record.emitted.text, Some(EventIndex::new(1)));
    }

    #[test]
    fn ctrl_suppresses_text_and_keeps_the_key_event() {
        let (events, _) = egui_delivery(&KeyEvent::press(us('a', 'A'), Mods::CTRL).text("a"));
        assert!(matches!(
            events.as_slice(),
            [Event::Key {
                key: EguiKey::A,
                modifiers: Modifiers {
                    ctrl: true,
                    command: true,
                    ..
                },
                ..
            }]
        ));
    }

    #[test]
    fn a_lone_ctrl_c_and_ctrl_x_are_clipboard_events_with_no_key_event() {
        let (copy, record) = egui_delivery(&KeyEvent::press(us('c', 'C'), Mods::CTRL));
        assert!(matches!(copy.as_slice(), [Event::Copy]));
        assert_eq!(
            record.expect("a copy has a record").emitted.clipboard,
            Some((ClipboardEvent::Copy, EventIndex::new(0)))
        );
        let (cut, _) = egui_delivery(&KeyEvent::press(us('x', 'X'), Mods::CTRL));
        assert!(matches!(cut.as_slice(), [Event::Cut]));
    }

    #[test]
    fn ctrl_shift_c_is_a_key_event_not_a_copy() {
        let (events, _) =
            egui_delivery(&KeyEvent::press(us('c', 'C'), Mods::CTRL.with(Mods::SHIFT)));
        assert!(matches!(
            events.as_slice(),
            [Event::Key {
                key: EguiKey::C,
                ..
            }]
        ));
    }

    #[test]
    fn a_lone_ctrl_v_is_a_key_alone_with_one_record() {
        let (events, record) = egui_delivery(&KeyEvent::press(us('v', 'V'), Mods::CTRL));
        assert!(matches!(
            events.as_slice(),
            [Event::Key {
                key: EguiKey::V,
                pressed: true,
                ..
            }]
        ));
        let emitted = record.expect("a Ctrl+V key has a record").emitted;
        assert_eq!(emitted.key, Some(EventIndex::new(0)));
        assert_eq!(emitted.clipboard, None);
    }

    #[test]
    fn a_ctrl_v_auto_repeat_is_the_key_alone() {
        let (events, record) = egui_delivery(&KeyEvent::press(us('v', 'V'), Mods::CTRL).repeat());
        assert!(matches!(
            events.as_slice(),
            [Event::Key {
                key: EguiKey::V,
                repeat: true,
                ..
            }]
        ));
        assert_eq!(record.expect("a key has a record").emitted.clipboard, None);
    }

    #[test]
    fn ctrl_shift_v_and_ctrl_alt_v_are_plain_keys() {
        for mods in [
            Mods::CTRL.with(Mods::SHIFT),
            Mods::CTRL.with(Mods::ALT),
            Mods::CTRL.with(Mods::SHIFT).with(Mods::ALT),
        ] {
            let (events, record) = egui_delivery(&KeyEvent::press(us('v', 'V'), mods));
            assert!(
                matches!(
                    events.as_slice(),
                    [Event::Key {
                        key: EguiKey::V,
                        ..
                    }]
                ),
                "{mods:?}"
            );
            assert_eq!(record.expect("a key has a record").emitted.clipboard, None);
        }
    }

    #[test]
    fn the_paste_key_and_cmd_v_are_taken_whole() {
        let v = PhysicalKey::Code(KeyCode::KeyV);
        assert_eq!(
            paste_shortcut(
                &WinitKey::Named(NamedKey::Paste),
                PhysicalKey::Code(KeyCode::KeyP),
                Modifiers::NONE
            ),
            PasteShortcut::PasteOnly
        );
        let cmd_alt = Modifiers {
            mac_cmd: true,
            command: true,
            alt: true,
            ..Modifiers::NONE
        };
        assert_eq!(
            paste_shortcut(&WinitKey::Character(SmolStr::new("v")), v, cmd_alt),
            PasteShortcut::PasteOnly
        );
    }

    #[test]
    fn a_repeat_is_marked_as_one_and_a_release_is_not() {
        let (repeat, _) =
            egui_delivery(&KeyEvent::press(us('a', 'A'), Mods::NONE).text("a").repeat());
        assert!(matches!(
            repeat.first(),
            Some(Event::Key {
                repeat: true,
                pressed: true,
                ..
            })
        ));
        let (release, _) = egui_delivery(
            &KeyEvent::press(us('a', 'A'), Mods::NONE)
                .text("a")
                .release(),
        );
        assert!(matches!(
            release.as_slice(),
            [Event::Key {
                repeat: false,
                pressed: false,
                ..
            }]
        ));
    }

    #[test]
    fn keypad_media_print_and_menu_keys_are_intercepted_before_egui() {
        for key in [
            Key::Keypad(Keypad::Digit(5)),
            Key::Keypad(Keypad::Enter),
            Key::Media(Media::PlayPause),
            Key::Media(Media::Mute),
            Key::Named(Named::Menu),
            Key::Named(Named::PrintScreen),
            Key::Named(Named::Pause),
        ] {
            assert!(
                matches!(deliver(&KeyEvent::press(key, Mods::NONE)), Delivery::Raw(_)),
                "{key:?}"
            );
        }
    }

    #[test]
    fn an_intercepted_key_carries_its_identity_and_emits_no_egui_event() {
        // A keypad digit with NumLock off is the physical digit key with a
        // navigation meaning; the record carries both.
        let Delivery::Raw(raw) = deliver(&KeyEvent::press(Key::Keypad(Keypad::Home), Mods::SHIFT))
        else {
            panic!("the keypad Home key is intercepted");
        };
        let record = raw.record;
        assert_eq!(record.physical_key, PhysicalKey::Code(KeyCode::Numpad7));
        assert_eq!(record.location, KeyLocation::Numpad);
        assert_eq!(record.logical_key, WinitKey::Named(NamedKey::Home));
        assert_eq!(record.transition, KeyTransition::Press);
        assert_eq!(record.emitted, EmittedEvents::default());
        assert!(record.sides.shift.is_held());
    }

    #[test]
    fn a_navigation_key_is_not_intercepted() {
        assert!(matches!(
            deliver(&KeyEvent::press(Key::Named(Named::Up), Mods::NONE)),
            Delivery::Egui { .. }
        ));
    }

    #[test]
    fn hyper_and_meta_keys_have_no_egui_name_and_emit_nothing() {
        for modifier in [ModifierKey::Hyper, ModifierKey::Meta] {
            let (events, record) = egui_delivery(&KeyEvent::press(
                Key::Modifier(modifier, Side::Left),
                Mods::NONE,
            ));
            assert!(events.is_empty(), "{modifier:?}");
            assert_eq!(record.expect("a record").emitted, EmittedEvents::default());
        }
    }

    #[test]
    fn a_key_winit_cannot_name_is_unrepresentable() {
        assert!(matches!(
            deliver(&KeyEvent::press(
                Key::Modifier(ModifierKey::IsoLevel5, Side::Left),
                Mods::NONE
            )),
            Delivery::Unrepresentable(_)
        ));
        assert!(matches!(
            deliver(&KeyEvent::press(Key::Media(Media::Reverse), Mods::NONE)),
            Delivery::Unrepresentable(_)
        ));
    }

    #[test]
    fn a_character_with_no_egui_name_falls_back_to_the_physical_key() {
        // Shift+8 types `*`, which egui does not name; the physical key is the 8.
        let (events, _) = egui_delivery(&KeyEvent::press(us('8', '*'), Mods::SHIFT).text("*"));
        assert!(matches!(
            events.first(),
            Some(Event::Key {
                key: EguiKey::Num8,
                physical_key: Some(EguiKey::Num8),
                ..
            })
        ));
    }

    #[test]
    fn a_modifier_key_event_records_its_own_side_held() {
        let (_, record) = egui_delivery(&KeyEvent::press(
            Key::Modifier(ModifierKey::Super, Side::Right),
            Mods::SUPER,
        ));
        let sides = record.expect("a record").sides;
        assert_eq!(sides.super_key, ModifierSide::Right);
        assert_eq!(sides.shift, ModifierSide::None);
    }

    #[test]
    fn pure_text_is_a_text_event_with_no_key_and_no_record() {
        let (events, record) =
            egui_delivery(&KeyEvent::press(Key::PureText, Mods::NONE).text("你"));
        assert!(matches!(events.as_slice(), [Event::Text(text)] if text == "你"));
        assert!(record.is_none());
    }

    #[test]
    fn every_function_key_has_an_egui_name() {
        for n in 1..=35_u8 {
            let (events, _) = egui_delivery(&KeyEvent::press(Key::Function(n), Mods::NONE));
            assert!(
                matches!(events.as_slice(), [Event::Key { .. }]),
                "F{n}: {events:?}"
            );
        }
    }
}
