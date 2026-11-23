// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the GUI sends for a key event today, reproduced here so the harness needs
//! nothing from the GUI crate.
//!
//! [`lower_today`] mirrors the GUI's key path in `freminal/src/gui/terminal/input.rs`
//! (`write_input_to_terminal`, `control_key`, `egui_key_to_terminal_input`,
//! `drain_pending_raw_keys`) together with the event rules of egui-winit 0.37, which
//! decides which egui events a physical key produces. It is replaced when the
//! key-identity encoder lands.
//!
//! Three simplifications are deliberate and apply to every vector:
//!
//! - The binding map is assumed to consume nothing. A combination the default map
//!   binds (Ctrl+Tab, Ctrl+Minus, Shift+PageUp) is lowered as if it were unbound, so
//!   that the vector tests the key encoding rather than the user's configuration.
//! - The host is Linux, so egui's `command` modifier is `ctrl` and Super never
//!   suppresses text.
//! - A modifier key's own event carries the modifier state after the event, which is
//!   the aggregate egui is handed once the platform has delivered `ModifiersChanged`.
//!   The platform ordering that makes that state stale cannot be expressed in plain
//!   data.

use freminal_common::buffer_states::modes::{
    keypad::KeypadMode, meta_sends_escape::MetaSendsEscape,
};
use freminal_terminal_emulator::input::{
    Introducer, KKP_KP_0_CODEPOINT, KKP_KP_1_CODEPOINT, KKP_KP_2_CODEPOINT, KKP_KP_3_CODEPOINT,
    KKP_KP_4_CODEPOINT, KKP_KP_5_CODEPOINT, KKP_KP_6_CODEPOINT, KKP_KP_7_CODEPOINT,
    KKP_KP_8_CODEPOINT, KKP_KP_9_CODEPOINT, KKP_KP_ADD_CODEPOINT, KKP_KP_DECIMAL_CODEPOINT,
    KKP_KP_DIVIDE_CODEPOINT, KKP_KP_ENTER_CODEPOINT, KKP_KP_EQUAL_CODEPOINT,
    KKP_KP_MULTIPLY_CODEPOINT, KKP_KP_SEPARATOR_CODEPOINT, KKP_KP_SUBTRACT_CODEPOINT,
    KKP_LOWER_VOLUME_CODEPOINT, KKP_MEDIA_PLAY_PAUSE_CODEPOINT, KKP_MEDIA_STOP_CODEPOINT,
    KKP_MEDIA_TRACK_NEXT_CODEPOINT, KKP_MEDIA_TRACK_PREVIOUS_CODEPOINT, KKP_MENU_CODEPOINT,
    KKP_MUTE_VOLUME_CODEPOINT, KKP_PAUSE_CODEPOINT, KKP_PRINT_SCREEN_CODEPOINT,
    KKP_RAISE_VOLUME_CODEPOINT, KeyEventMeta, KeyEventType, KeyModifiers, TerminalInput,
    TerminalInputPayload, collect_alt_text, collect_text,
};

use crate::model::{
    EventKind, Key, KeyEvent, Keypad, Lowered, Media, Modes, ModifierKey, Mods, Named, Outcome,
    Side, Subject, TextKey, Vector,
};

/// The `KKP_KP_n_CODEPOINT` constants, indexed by digit.
const KEYPAD_DIGIT_CODEPOINTS: [u32; 10] = [
    KKP_KP_0_CODEPOINT,
    KKP_KP_1_CODEPOINT,
    KKP_KP_2_CODEPOINT,
    KKP_KP_3_CODEPOINT,
    KKP_KP_4_CODEPOINT,
    KKP_KP_5_CODEPOINT,
    KKP_KP_6_CODEPOINT,
    KKP_KP_7_CODEPOINT,
    KKP_KP_8_CODEPOINT,
    KKP_KP_9_CODEPOINT,
];

/// The F-key number past which the GUI has no key arm.
const LAST_GUI_FUNCTION_KEY: u8 = 12;

/// The bytes `inputs` encode to under `modes`, the way the GUI's
/// `encode_terminal_inputs` produces them.
pub fn encode(inputs: &[TerminalInput], meta: &KeyEventMeta, modes: &Modes) -> Vec<u8> {
    inputs
        .iter()
        .flat_map(|input| {
            match input.to_payload(
                modes.decckm,
                modes.modify_other_keys,
                modes.application_escape_key,
                modes.decbkm,
                modes.lnm,
                modes.kitty_flags,
                modes.s8c1t,
                meta,
            ) {
                TerminalInputPayload::Single(byte) => vec![byte],
                TerminalInputPayload::Many(bytes) => bytes.to_vec(),
                TerminalInputPayload::Owned(bytes) => bytes,
            }
        })
        .collect()
}

/// What `vector` produces today.
pub fn run(vector: &Vector) -> Outcome {
    match &vector.subject {
        Subject::Encoder(input, meta) => {
            Outcome::Bytes(encode(std::slice::from_ref(input), meta, &vector.modes))
        }
        Subject::Key(event) => match lower_today(event, &vector.modes) {
            Lowered::Inputs(inputs, meta) => Outcome::Bytes(encode(&inputs, &meta, &vector.modes)),
            Lowered::Bytes(bytes) => Outcome::Bytes(bytes),
            Lowered::Dropped(reason) => Outcome::Dropped(reason),
            Lowered::Unrepresentable(reason) => Outcome::Unrepresentable(reason),
        },
    }
}

/// The key egui reports for a key, as far as this harness needs to tell them apart.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EguiKey {
    /// A letter, as its upper-case ASCII byte.
    Letter(u8),
    /// A digit, as its ASCII byte.
    Digit(u8),
    Space,
    /// A punctuation key egui names.
    Symbol(char),
}

/// `egui::Key::from_name` for a one-character name.
fn egui_key_from_char(c: char) -> Option<EguiKey> {
    let byte = u8::try_from(c).ok()?;
    match byte {
        b'a'..=b'z' | b'A'..=b'Z' => Some(EguiKey::Letter(byte.to_ascii_uppercase())),
        b'0'..=b'9' => Some(EguiKey::Digit(byte)),
        b' ' => Some(EguiKey::Space),
        b':' | b',' | b'-' | b'.' | b'+' | b'=' | b';' | b'\\' | b'/' | b'|' | b'?' | b'!'
        | b'[' | b']' | b'{' | b'}' | b'`' | b'\'' => Some(EguiKey::Symbol(c)),
        _ => None,
    }
}

/// The key egui-winit reports for a text key: the logical key, falling back to the
/// physical key when the logical key has no egui name.
fn egui_key_of(key: TextKey, mods: Mods) -> Option<EguiKey> {
    let logical = if mods.has(Mods::SHIFT) {
        key.shifted
    } else {
        key.unshifted
    };
    egui_key_from_char(logical).or_else(|| egui_key_from_char(key.physical))
}

/// `egui_mods_to_key_modifiers`: the lock bits and Hyper/Meta have no source.
const fn key_modifiers(mods: Mods) -> KeyModifiers {
    KeyModifiers {
        shift: mods.has(Mods::SHIFT),
        ctrl: mods.has(Mods::CTRL),
        alt: mods.has(Mods::ALT),
        super_key: mods.has(Mods::SUPER),
        hyper: false,
        meta: false,
        caps_lock: false,
        num_lock: false,
    }
}

/// The metadata the GUI attaches to a key event of `kind`.
const fn meta_for(kind: EventKind) -> KeyEventMeta {
    KeyEventMeta {
        event_type: match kind {
            EventKind::Press => KeyEventType::Press,
            EventKind::Repeat => KeyEventType::Repeat,
            EventKind::Release => KeyEventType::Release,
        },
        associated_text: None,
    }
}

/// Whether the GUI forwards key releases: event types plus a flag that reports
/// keys as escape codes.
const fn releases_forwarded(modes: &Modes) -> bool {
    modes.kitty_flags & 2 != 0 && modes.kitty_flags & (1 | 8) != 0
}

const NO_RELEASE: &str =
    "the GUI forwards a release only under event types with disambiguate or report-all";

/// What the GUI does with `event` today.
///
/// This mirrors the GUI's key path in `freminal/src/gui/terminal/input.rs`, call-site
/// guards included, and is replaced when the key-identity encoder lands.
pub fn lower_today(event: &KeyEvent, modes: &Modes) -> Lowered {
    if event.mods.has(Mods::HYPER) || event.mods.has(Mods::META) {
        return Lowered::Unrepresentable("egui reports no Hyper or Meta modifier");
    }
    match event.key {
        Key::Text(key) => lower_text(key, event, modes),
        Key::Named(named) => lower_named(named, event, modes),
        Key::Function(n) => lower_function(n, event, modes),
        Key::Keypad(keypad) => raw_path(&keypad_raw_key(keypad), event, modes),
        Key::Modifier(modifier, side) => lower_modifier(modifier, side, event, modes),
        Key::Media(media) => lower_media(media, event, modes),
        Key::PureText => lower_typed_text(event.text, Mods::NONE, modes),
    }
}

/// A text key: egui-winit emits `Event::Key` and then `Event::Text`, except that
/// Ctrl suppresses the text and a lone Ctrl+X, C or V is a clipboard event.
fn lower_text(key: TextKey, event: &KeyEvent, modes: &Modes) -> Lowered {
    let egui_key = egui_key_of(key, event.mods);
    match event.event {
        EventKind::Release => lower_text_release(egui_key, event, modes),
        EventKind::Press | EventKind::Repeat if event.mods.has(Mods::CTRL) => {
            lower_ctrl_text(egui_key, event)
        }
        EventKind::Press | EventKind::Repeat => lower_typed_text(event.text, event.mods, modes),
    }
}

/// The text event: every character becomes an input, behind an Alt prefix when Alt
/// applies. A repeat arrives as a press, because the `Event::Key` repeat is dropped.
fn lower_typed_text(text: &'static str, held: Mods, modes: &Modes) -> Lowered {
    if text.is_empty() {
        return Lowered::Dropped("the key produces no text");
    }
    let alt_prefix = held.has(Mods::ALT)
        && !held.has(Mods::CTRL)
        && modes.meta_sends_escape == MetaSendsEscape::Set;
    let inputs = if alt_prefix {
        collect_alt_text(text).into_owned()
    } else {
        collect_text(text).into_owned()
    };
    let meta = KeyEventMeta {
        event_type: KeyEventType::Press,
        associated_text: Some(text.to_owned()),
    };
    Lowered::Inputs(inputs, meta)
}

/// A text key pressed with Ctrl held.
fn lower_ctrl_text(egui_key: Option<EguiKey>, event: &KeyEvent) -> Lowered {
    let ctrl_only = !event.mods.has(Mods::ALT) && !event.mods.has(Mods::SHIFT);
    if ctrl_only {
        match egui_key {
            Some(EguiKey::Letter(b'C')) => {
                return Lowered::Inputs(
                    vec![TerminalInput::Ctrl(b'c')],
                    meta_for(EventKind::Press),
                );
            }
            Some(EguiKey::Letter(b'X')) => {
                return Lowered::Inputs(
                    vec![TerminalInput::Ctrl(b'x')],
                    meta_for(EventKind::Press),
                );
            }
            Some(EguiKey::Letter(b'V')) => {
                return Lowered::Dropped("a lone Ctrl+V is the paste shortcut, not a key");
            }
            _ => {}
        }
    }
    if egui_key == Some(EguiKey::Letter(b'J')) {
        return Lowered::Inputs(vec![TerminalInput::LineFeed], meta_for(event.event));
    }
    egui_key.and_then(control_key).map_or(
        Lowered::Dropped("no control mapping for this key"),
        |input| Lowered::Inputs(vec![input], meta_for(event.event)),
    )
}

/// `control_key`: the C0 table for Ctrl plus a key.
fn control_key(key: EguiKey) -> Option<TerminalInput> {
    match key {
        EguiKey::Letter(byte) => Some(TerminalInput::Ctrl(byte)),
        EguiKey::Symbol(c @ ('[' | ']' | '\\')) => u8::try_from(c).ok().map(TerminalInput::Ctrl),
        EguiKey::Space => Some(TerminalInput::Ctrl(b' ')),
        EguiKey::Symbol('-' | '/') | EguiKey::Digit(b'7') => Some(TerminalInput::Ascii(0x1F)),
        EguiKey::Digit(b'2') => Some(TerminalInput::Ascii(0x00)),
        EguiKey::Digit(b'3') => Some(TerminalInput::Ascii(0x1B)),
        EguiKey::Digit(b'4') => Some(TerminalInput::Ascii(0x1C)),
        EguiKey::Digit(b'5') => Some(TerminalInput::Ascii(0x1D)),
        EguiKey::Digit(b'6') => Some(TerminalInput::Ascii(0x1E)),
        EguiKey::Digit(b'8') => Some(TerminalInput::Ascii(0x7F)),
        _ => None,
    }
}

/// The release of a text key, rebuilt by `egui_key_to_terminal_input` from the key
/// alone: only letters, digits and Space have a one-character egui name.
fn lower_text_release(egui_key: Option<EguiKey>, event: &KeyEvent, modes: &Modes) -> Lowered {
    if !releases_forwarded(modes) {
        return Lowered::Dropped(NO_RELEASE);
    }
    let input = match egui_key {
        Some(EguiKey::Letter(byte)) if event.mods.has(Mods::CTRL) => TerminalInput::Ctrl(byte),
        Some(EguiKey::Letter(byte)) if event.mods.has(Mods::SHIFT) => TerminalInput::Ascii(byte),
        Some(EguiKey::Letter(byte)) => TerminalInput::Ascii(byte.to_ascii_lowercase()),
        Some(EguiKey::Space) => TerminalInput::Ascii(b' '),
        Some(EguiKey::Digit(byte)) => TerminalInput::Ascii(byte),
        _ => return Lowered::Dropped("egui names this key with several characters"),
    };
    Lowered::Inputs(vec![input], meta_for(EventKind::Release))
}

/// The input `egui_key_to_terminal_input` builds for a named key.
const fn named_input(named: Named, mods: KeyModifiers) -> Option<TerminalInput> {
    Some(match named {
        Named::Enter => TerminalInput::Enter,
        Named::Tab => TerminalInput::Tab,
        Named::Backspace => TerminalInput::Backspace,
        Named::Escape => TerminalInput::Escape,
        Named::Up => TerminalInput::ArrowUp(mods),
        Named::Down => TerminalInput::ArrowDown(mods),
        Named::Left => TerminalInput::ArrowLeft(mods),
        Named::Right => TerminalInput::ArrowRight(mods),
        Named::Home => TerminalInput::Home(mods),
        Named::End => TerminalInput::End(mods),
        Named::Insert => TerminalInput::Insert(mods),
        Named::Delete => TerminalInput::Delete(mods),
        Named::PageUp => TerminalInput::PageUp(mods),
        Named::PageDown => TerminalInput::PageDown(mods),
        Named::Menu
        | Named::PrintScreen
        | Named::Pause
        | Named::CapsLock
        | Named::NumLock
        | Named::ScrollLock => return None,
    })
}

fn lower_named(named: Named, event: &KeyEvent, modes: &Modes) -> Lowered {
    match named {
        Named::Menu => raw_path(&system_raw_key(KKP_MENU_CODEPOINT), event, modes),
        Named::PrintScreen => raw_path(&system_raw_key(KKP_PRINT_SCREEN_CODEPOINT), event, modes),
        Named::Pause => raw_path(&system_raw_key(KKP_PAUSE_CODEPOINT), event, modes),
        Named::CapsLock | Named::NumLock | Named::ScrollLock => {
            Lowered::Dropped("egui emits no key event for a lock key")
        }
        _ => lower_egui_named(named, event, modes),
    }
}

/// A named key egui delivers. Enter with any modifier and Ctrl+Escape have no arm in
/// the GUI; every other press builds its input with the held modifiers.
fn lower_egui_named(named: Named, event: &KeyEvent, modes: &Modes) -> Lowered {
    let held = key_modifiers(event.mods);
    let input = match event.event {
        EventKind::Release => {
            if !releases_forwarded(modes) {
                return Lowered::Dropped(NO_RELEASE);
            }
            named_input(named, held)
        }
        EventKind::Press | EventKind::Repeat => {
            if named == Named::Enter && event.mods.any_egui() {
                return Lowered::Dropped("modified Enter has no arm in the GUI");
            }
            if named == Named::Escape && event.mods.has(Mods::CTRL) {
                return Lowered::Dropped("Ctrl+Escape has no control mapping");
            }
            named_input(named, held)
        }
    };
    input.map_or(Lowered::Dropped("no input for this key"), |input| {
        Lowered::Inputs(vec![input], meta_for(event.event))
    })
}

/// F1 to F12 have an arm; nothing past F12 does.
fn lower_function(n: u8, event: &KeyEvent, modes: &Modes) -> Lowered {
    if n > LAST_GUI_FUNCTION_KEY {
        return Lowered::Dropped("the GUI has no arm for F13 and above");
    }
    if event.event == EventKind::Release && !releases_forwarded(modes) {
        return Lowered::Dropped(NO_RELEASE);
    }
    let input = TerminalInput::FunctionKey(n, key_modifiers(event.mods));
    Lowered::Inputs(vec![input], meta_for(event.event))
}

/// A modifier key pressed or released on its own.
fn lower_modifier(modifier: ModifierKey, side: Side, event: &KeyEvent, modes: &Modes) -> Lowered {
    let held = key_modifiers(event.mods);
    let input = match (modifier, side) {
        (ModifierKey::Shift, Side::Left) => TerminalInput::ShiftLeft(held),
        (ModifierKey::Shift, Side::Right) => TerminalInput::ShiftRight(held),
        (ModifierKey::Control, Side::Left) => TerminalInput::ControlLeft(held),
        (ModifierKey::Control, Side::Right) => TerminalInput::ControlRight(held),
        (ModifierKey::Alt, Side::Left) => TerminalInput::AltLeft(held),
        (ModifierKey::Alt, Side::Right) => TerminalInput::AltRight(held),
        (ModifierKey::Super, Side::Left) => TerminalInput::SuperLeft(held),
        (ModifierKey::Super, Side::Right) => TerminalInput::SuperRight(held),
        (
            ModifierKey::Hyper
            | ModifierKey::Meta
            | ModifierKey::IsoLevel3
            | ModifierKey::IsoLevel5,
            _,
        ) => return Lowered::Unrepresentable("the GUI has no source for this modifier key"),
    };
    if event.event == EventKind::Release && !releases_forwarded(modes) {
        return Lowered::Dropped(NO_RELEASE);
    }
    Lowered::Inputs(vec![input], meta_for(event.event))
}

/// A key the windowing layer intercepts before egui and the GUI encodes from its
/// physical identity.
struct RawKey {
    codepoint: u32,
    /// The byte sent in numeric keypad mode when the kitty encoding is empty.
    numeric: Option<u8>,
    /// The `SS3` final byte sent in application keypad mode in the same case.
    application: Option<u8>,
}

const fn system_raw_key(codepoint: u32) -> RawKey {
    RawKey {
        codepoint,
        numeric: None,
        application: None,
    }
}

const fn keypad_entry(codepoint: u32, numeric: u8, application: u8) -> RawKey {
    RawKey {
        codepoint,
        numeric: Some(numeric),
        application: Some(application),
    }
}

/// A keypad digit by its value.
fn keypad_digit(n: u8) -> RawKey {
    let index = usize::from(n);
    keypad_entry(KEYPAD_DIGIT_CODEPOINTS[index], b'0' + n, b'p' + n)
}

/// The raw key for a keypad key. With `NumLock` off the physical key is unchanged, so
/// the navigation meanings share the digit keys' identity.
fn keypad_raw_key(keypad: Keypad) -> RawKey {
    match keypad {
        Keypad::Digit(n) => keypad_digit(n),
        Keypad::Insert => keypad_digit(0),
        Keypad::End => keypad_digit(1),
        Keypad::PageDown => keypad_digit(3),
        Keypad::Begin => keypad_digit(5),
        Keypad::Home => keypad_digit(7),
        Keypad::Up => keypad_digit(8),
        Keypad::PageUp => keypad_digit(9),
        Keypad::Decimal | Keypad::Delete => keypad_entry(KKP_KP_DECIMAL_CODEPOINT, b'.', b'n'),
        Keypad::Divide => keypad_entry(KKP_KP_DIVIDE_CODEPOINT, b'/', b'o'),
        Keypad::Multiply => keypad_entry(KKP_KP_MULTIPLY_CODEPOINT, b'*', b'j'),
        Keypad::Subtract => keypad_entry(KKP_KP_SUBTRACT_CODEPOINT, b'-', b'm'),
        Keypad::Add => keypad_entry(KKP_KP_ADD_CODEPOINT, b'+', b'k'),
        Keypad::Enter => keypad_entry(KKP_KP_ENTER_CODEPOINT, b'\r', b'M'),
        Keypad::Equal => keypad_entry(KKP_KP_EQUAL_CODEPOINT, b'=', b'X'),
        Keypad::Separator => keypad_entry(KKP_KP_SEPARATOR_CODEPOINT, b',', b'l'),
    }
}

/// A media key. Six of the thirteen have no physical key code in the intercepted set.
fn lower_media(media: Media, event: &KeyEvent, modes: &Modes) -> Lowered {
    let codepoint = match media {
        Media::PlayPause => KKP_MEDIA_PLAY_PAUSE_CODEPOINT,
        Media::Stop => KKP_MEDIA_STOP_CODEPOINT,
        Media::TrackNext => KKP_MEDIA_TRACK_NEXT_CODEPOINT,
        Media::TrackPrevious => KKP_MEDIA_TRACK_PREVIOUS_CODEPOINT,
        Media::VolumeUp => KKP_RAISE_VOLUME_CODEPOINT,
        Media::VolumeDown => KKP_LOWER_VOLUME_CODEPOINT,
        Media::Mute => KKP_MUTE_VOLUME_CODEPOINT,
        Media::Play
        | Media::Pause
        | Media::Reverse
        | Media::FastForward
        | Media::Rewind
        | Media::Record => {
            return Lowered::Unrepresentable("the GUI has no source for this media key");
        }
    };
    raw_path(&system_raw_key(codepoint), event, modes)
}

/// `drain_pending_raw_keys`: encode the key as a kitty functional key; when that is
/// empty (no kitty flag reports it), fall back to the plain keypad bytes on a press.
fn raw_path(raw: &RawKey, event: &KeyEvent, modes: &Modes) -> Lowered {
    if event.event == EventKind::Release && modes.kitty_flags & 2 == 0 {
        return Lowered::Dropped("a raw-path release is forwarded only under event types");
    }
    let input = TerminalInput::KittyFunctional {
        codepoint: raw.codepoint,
        mods: key_modifiers(event.mods),
    };
    let meta = meta_for(event.event);
    if !encode(std::slice::from_ref(&input), &meta, modes).is_empty() {
        return Lowered::Inputs(vec![input], meta);
    }
    if event.event == EventKind::Release {
        return Lowered::Dropped("a release has no legacy keypad encoding");
    }
    let legacy = match modes.keypad {
        KeypadMode::Numeric => raw.numeric.map(|byte| vec![byte]),
        KeypadMode::Application => raw
            .application
            .map(|last| Introducer::Ss3.frame(modes.s8c1t, &[last])),
    };
    legacy.map_or(
        Lowered::Dropped("the key has no legacy encoding"),
        Lowered::Bytes,
    )
}
