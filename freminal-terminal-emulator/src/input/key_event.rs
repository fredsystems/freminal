// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The mode-free description of a key event, and the modes that encode it.
//!
//! A [`KeyEvent`] says what happened on the keyboard: which key, which
//! modifiers, press / repeat / release, and the text the event produced. It
//! carries no terminal mode. [`EncodeModes`] carries the modes, and
//! [`KeyEvent::encode`] turns the two into the bytes for the PTY.
//!
//! The key identities and their code points follow the functional key
//! definitions of the kitty keyboard protocol:
//! <https://sw.kovidgoyal.net/kitty/keyboard-protocol/#functional-key-definitions>.
//!
//! [`KeyEvent::encode`] encodes the functional keys itself (see the
//! `functional` module): the arrows, Home, End, Insert, Delete, Page Up,
//! Page Down, `F1` to `F35`, Print Screen, Pause, Menu and the media keys,
//! Enter, Tab, Backspace and Escape, the modifier keys and the lock keys, and
//! the keypad keys, in ANSI and in VT52 mode. The keys that produce text are
//! encoded by the `text` module, from the kitty keyboard protocol's legacy text
//! key algorithm and its `CSI u` forms. Every other event, and a text key whose
//! `CSI u` form would carry a field of the alternate-keys or associated-text
//! flags, is an adapter: it is lowered to the [`TerminalInput`] variant that
//! expresses it most closely and encoded by [`TerminalInput::to_payload`], so
//! its output equals that encoder's wherever the encoder can express the event.

mod functional;
mod sequence;
mod text;

use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey, decanm::Decanm, decbkm::Decbkm, decckm::Decckm,
    keypad::KeypadMode, lnm::Lnm, meta_sends_escape::MetaSendsEscape, s8c1t::S8c1t,
};

use super::{
    KKP_CAPS_LOCK_CODEPOINT, KKP_F13_CODEPOINT, KKP_ISO_LEVEL3_SHIFT_CODEPOINT,
    KKP_ISO_LEVEL5_SHIFT_CODEPOINT, KKP_KP_0_CODEPOINT, KKP_KP_1_CODEPOINT, KKP_KP_2_CODEPOINT,
    KKP_KP_3_CODEPOINT, KKP_KP_4_CODEPOINT, KKP_KP_5_CODEPOINT, KKP_KP_6_CODEPOINT,
    KKP_KP_7_CODEPOINT, KKP_KP_8_CODEPOINT, KKP_KP_9_CODEPOINT, KKP_KP_ADD_CODEPOINT,
    KKP_KP_BEGIN_CODEPOINT, KKP_KP_DECIMAL_CODEPOINT, KKP_KP_DELETE_CODEPOINT,
    KKP_KP_DIVIDE_CODEPOINT, KKP_KP_DOWN_CODEPOINT, KKP_KP_END_CODEPOINT, KKP_KP_ENTER_CODEPOINT,
    KKP_KP_EQUAL_CODEPOINT, KKP_KP_HOME_CODEPOINT, KKP_KP_INSERT_CODEPOINT, KKP_KP_LEFT_CODEPOINT,
    KKP_KP_MULTIPLY_CODEPOINT, KKP_KP_PAGE_DOWN_CODEPOINT, KKP_KP_PAGE_UP_CODEPOINT,
    KKP_KP_RIGHT_CODEPOINT, KKP_KP_SEPARATOR_CODEPOINT, KKP_KP_SUBTRACT_CODEPOINT,
    KKP_KP_UP_CODEPOINT, KKP_LEFT_ALT_CODEPOINT, KKP_LEFT_CONTROL_CODEPOINT,
    KKP_LEFT_SHIFT_CODEPOINT, KKP_LEFT_SUPER_CODEPOINT, KKP_LOWER_VOLUME_CODEPOINT,
    KKP_MEDIA_FAST_FORWARD_CODEPOINT, KKP_MEDIA_PAUSE_CODEPOINT, KKP_MEDIA_PLAY_CODEPOINT,
    KKP_MEDIA_PLAY_PAUSE_CODEPOINT, KKP_MEDIA_RECORD_CODEPOINT, KKP_MEDIA_REVERSE_CODEPOINT,
    KKP_MEDIA_REWIND_CODEPOINT, KKP_MEDIA_STOP_CODEPOINT, KKP_MEDIA_TRACK_NEXT_CODEPOINT,
    KKP_MEDIA_TRACK_PREVIOUS_CODEPOINT, KKP_MENU_CODEPOINT, KKP_MUTE_VOLUME_CODEPOINT,
    KKP_NUM_LOCK_CODEPOINT, KKP_PAUSE_CODEPOINT, KKP_PRINT_SCREEN_CODEPOINT,
    KKP_RAISE_VOLUME_CODEPOINT, KKP_RIGHT_ALT_CODEPOINT, KKP_RIGHT_CONTROL_CODEPOINT,
    KKP_RIGHT_SHIFT_CODEPOINT, KKP_RIGHT_SUPER_CODEPOINT, KKP_SCROLL_LOCK_CODEPOINT, KeyEventMeta,
    KeyEventType, KeyModifiers, TerminalInput, TerminalInputPayload,
};

/// The code point of the left Hyper key, `CSI 57445 u`.
const KKP_LEFT_HYPER_CODEPOINT: u32 = 57445;
/// The code point of the left Meta key, `CSI 57446 u`.
const KKP_LEFT_META_CODEPOINT: u32 = 57446;
/// The code point of the right Hyper key, `CSI 57451 u`.
const KKP_RIGHT_HYPER_CODEPOINT: u32 = 57451;
/// The code point of the right Meta key, `CSI 57452 u`.
const KKP_RIGHT_META_CODEPOINT: u32 = 57452;

/// The first function key number the protocol numbers `F1`.
const FIRST_FUNCTION_KEY: u8 = 1;
/// The last function key number the protocol defines, `F35`.
const LAST_FUNCTION_KEY: u8 = 35;
/// The first function key that has only the `CSI u` form.
const FIRST_UNIVERSAL_FUNCTION_KEY: u8 = 13;

/// A function key number, `1` to `35` (`F1` to `F35`).
///
/// The kitty keyboard protocol defines exactly these; a number outside the
/// range is not constructible.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FunctionKeyNumber(u8);

impl FunctionKeyNumber {
    /// The function key number `number`, or `None` when it is not in `1..=35`.
    #[must_use]
    pub const fn new(number: u8) -> Option<Self> {
        if number >= FIRST_FUNCTION_KEY && number <= LAST_FUNCTION_KEY {
            Some(Self(number))
        } else {
            None
        }
    }

    /// The number, in `1..=35`.
    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }

    /// The `CSI <code point> u` code point of the key, or `None` for `F1` to
    /// `F12`, whose table entries are the legacy `SS3` and `CSI ~` forms.
    #[must_use]
    pub fn codepoint(self) -> Option<u32> {
        if self.0 < FIRST_UNIVERSAL_FUNCTION_KEY {
            return None;
        }
        Some(KKP_F13_CODEPOINT + u32::from(self.0 - FIRST_UNIVERSAL_FUNCTION_KEY))
    }
}

/// Which physical side a modifier key is on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeySide {
    /// The left key.
    Left,
    /// The right key.
    Right,
}

/// A keypad key, named by the meaning it has with the lock state in effect.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeypadKey {
    /// Keypad `0`.
    Digit0,
    /// Keypad `1`.
    Digit1,
    /// Keypad `2`.
    Digit2,
    /// Keypad `3`.
    Digit3,
    /// Keypad `4`.
    Digit4,
    /// Keypad `5`.
    Digit5,
    /// Keypad `6`.
    Digit6,
    /// Keypad `7`.
    Digit7,
    /// Keypad `8`.
    Digit8,
    /// Keypad `9`.
    Digit9,
    /// Keypad decimal point.
    Decimal,
    /// Keypad `/`.
    Divide,
    /// Keypad `*`.
    Multiply,
    /// Keypad `-`.
    Subtract,
    /// Keypad `+`.
    Add,
    /// Keypad Enter.
    Enter,
    /// Keypad `=`.
    Equal,
    /// Keypad separator (`,`).
    Separator,
    /// Keypad Left.
    Left,
    /// Keypad Right.
    Right,
    /// Keypad Up.
    Up,
    /// Keypad Down.
    Down,
    /// Keypad Page Up.
    PageUp,
    /// Keypad Page Down.
    PageDown,
    /// Keypad Home.
    Home,
    /// Keypad End.
    End,
    /// Keypad Insert.
    Insert,
    /// Keypad Delete.
    Delete,
    /// Keypad Begin (the centre key).
    Begin,
}

impl KeypadKey {
    /// The `CSI <code point> u` code point of the key.
    #[must_use]
    pub const fn codepoint(self) -> u32 {
        match self {
            Self::Digit0 => KKP_KP_0_CODEPOINT,
            Self::Digit1 => KKP_KP_1_CODEPOINT,
            Self::Digit2 => KKP_KP_2_CODEPOINT,
            Self::Digit3 => KKP_KP_3_CODEPOINT,
            Self::Digit4 => KKP_KP_4_CODEPOINT,
            Self::Digit5 => KKP_KP_5_CODEPOINT,
            Self::Digit6 => KKP_KP_6_CODEPOINT,
            Self::Digit7 => KKP_KP_7_CODEPOINT,
            Self::Digit8 => KKP_KP_8_CODEPOINT,
            Self::Digit9 => KKP_KP_9_CODEPOINT,
            Self::Decimal => KKP_KP_DECIMAL_CODEPOINT,
            Self::Divide => KKP_KP_DIVIDE_CODEPOINT,
            Self::Multiply => KKP_KP_MULTIPLY_CODEPOINT,
            Self::Subtract => KKP_KP_SUBTRACT_CODEPOINT,
            Self::Add => KKP_KP_ADD_CODEPOINT,
            Self::Enter => KKP_KP_ENTER_CODEPOINT,
            Self::Equal => KKP_KP_EQUAL_CODEPOINT,
            Self::Separator => KKP_KP_SEPARATOR_CODEPOINT,
            Self::Left => KKP_KP_LEFT_CODEPOINT,
            Self::Right => KKP_KP_RIGHT_CODEPOINT,
            Self::Up => KKP_KP_UP_CODEPOINT,
            Self::Down => KKP_KP_DOWN_CODEPOINT,
            Self::PageUp => KKP_KP_PAGE_UP_CODEPOINT,
            Self::PageDown => KKP_KP_PAGE_DOWN_CODEPOINT,
            Self::Home => KKP_KP_HOME_CODEPOINT,
            Self::End => KKP_KP_END_CODEPOINT,
            Self::Insert => KKP_KP_INSERT_CODEPOINT,
            Self::Delete => KKP_KP_DELETE_CODEPOINT,
            Self::Begin => KKP_KP_BEGIN_CODEPOINT,
        }
    }
}

/// A media key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MediaKey {
    /// Play.
    Play,
    /// Pause.
    Pause,
    /// Play / pause toggle.
    PlayPause,
    /// Reverse.
    Reverse,
    /// Stop.
    Stop,
    /// Fast forward.
    FastForward,
    /// Rewind.
    Rewind,
    /// Next track.
    TrackNext,
    /// Previous track.
    TrackPrevious,
    /// Record.
    Record,
    /// Volume down.
    LowerVolume,
    /// Volume up.
    RaiseVolume,
    /// Mute.
    MuteVolume,
}

impl MediaKey {
    /// The `CSI <code point> u` code point of the key.
    #[must_use]
    pub const fn codepoint(self) -> u32 {
        match self {
            Self::Play => KKP_MEDIA_PLAY_CODEPOINT,
            Self::Pause => KKP_MEDIA_PAUSE_CODEPOINT,
            Self::PlayPause => KKP_MEDIA_PLAY_PAUSE_CODEPOINT,
            Self::Reverse => KKP_MEDIA_REVERSE_CODEPOINT,
            Self::Stop => KKP_MEDIA_STOP_CODEPOINT,
            Self::FastForward => KKP_MEDIA_FAST_FORWARD_CODEPOINT,
            Self::Rewind => KKP_MEDIA_REWIND_CODEPOINT,
            Self::TrackNext => KKP_MEDIA_TRACK_NEXT_CODEPOINT,
            Self::TrackPrevious => KKP_MEDIA_TRACK_PREVIOUS_CODEPOINT,
            Self::Record => KKP_MEDIA_RECORD_CODEPOINT,
            Self::LowerVolume => KKP_LOWER_VOLUME_CODEPOINT,
            Self::RaiseVolume => KKP_RAISE_VOLUME_CODEPOINT,
            Self::MuteVolume => KKP_MUTE_VOLUME_CODEPOINT,
        }
    }
}

/// A modifier key pressed or released on its own.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModifierKey {
    /// A Shift key.
    Shift(KeySide),
    /// A Control key.
    Control(KeySide),
    /// An Alt key.
    Alt(KeySide),
    /// A Super key.
    Super(KeySide),
    /// A Hyper key.
    Hyper(KeySide),
    /// A Meta key.
    Meta(KeySide),
    /// The ISO level 3 shift key (`AltGr`).
    IsoLevel3Shift,
    /// The ISO level 5 shift key.
    IsoLevel5Shift,
}

impl ModifierKey {
    /// The `CSI <code point> u` code point of the key.
    #[must_use]
    pub const fn codepoint(self) -> u32 {
        match self {
            Self::Shift(KeySide::Left) => KKP_LEFT_SHIFT_CODEPOINT,
            Self::Control(KeySide::Left) => KKP_LEFT_CONTROL_CODEPOINT,
            Self::Alt(KeySide::Left) => KKP_LEFT_ALT_CODEPOINT,
            Self::Super(KeySide::Left) => KKP_LEFT_SUPER_CODEPOINT,
            Self::Hyper(KeySide::Left) => KKP_LEFT_HYPER_CODEPOINT,
            Self::Meta(KeySide::Left) => KKP_LEFT_META_CODEPOINT,
            Self::Shift(KeySide::Right) => KKP_RIGHT_SHIFT_CODEPOINT,
            Self::Control(KeySide::Right) => KKP_RIGHT_CONTROL_CODEPOINT,
            Self::Alt(KeySide::Right) => KKP_RIGHT_ALT_CODEPOINT,
            Self::Super(KeySide::Right) => KKP_RIGHT_SUPER_CODEPOINT,
            Self::Hyper(KeySide::Right) => KKP_RIGHT_HYPER_CODEPOINT,
            Self::Meta(KeySide::Right) => KKP_RIGHT_META_CODEPOINT,
            Self::IsoLevel3Shift => KKP_ISO_LEVEL3_SHIFT_CODEPOINT,
            Self::IsoLevel5Shift => KKP_ISO_LEVEL5_SHIFT_CODEPOINT,
        }
    }
}

/// A key that has no text of its own: the protocol's functional keys.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FunctionalKey {
    /// Escape.
    Escape,
    /// Enter.
    Enter,
    /// Tab.
    Tab,
    /// Backspace.
    Backspace,
    /// Insert.
    Insert,
    /// Delete.
    Delete,
    /// Cursor left.
    Left,
    /// Cursor right.
    Right,
    /// Cursor up.
    Up,
    /// Cursor down.
    Down,
    /// Page Up.
    PageUp,
    /// Page Down.
    PageDown,
    /// Home.
    Home,
    /// End.
    End,
    /// Caps Lock.
    CapsLock,
    /// Scroll Lock.
    ScrollLock,
    /// Num Lock.
    NumLock,
    /// Print Screen.
    PrintScreen,
    /// Pause.
    Pause,
    /// Menu.
    Menu,
    /// `F1` to `F35`.
    F(FunctionKeyNumber),
    /// A keypad key.
    Keypad(KeypadKey),
    /// A media key.
    Media(MediaKey),
    /// A modifier key on its own.
    Modifier(ModifierKey),
}

impl FunctionalKey {
    /// The `CSI <code point> u` code point of the key, or `None` for a key
    /// whose table entry is a legacy form (`CSI ~`, `CSI <letter>` or `SS3`):
    /// Insert, Delete, the cursor keys, Page Up/Down, Home, End and `F1` to
    /// `F12`.
    #[must_use]
    pub fn codepoint(self) -> Option<u32> {
        match self {
            Self::Escape => Some(27),
            Self::Enter => Some(13),
            Self::Tab => Some(9),
            Self::Backspace => Some(127),
            Self::Insert
            | Self::Delete
            | Self::Left
            | Self::Right
            | Self::Up
            | Self::Down
            | Self::PageUp
            | Self::PageDown
            | Self::Home
            | Self::End => None,
            Self::CapsLock => Some(KKP_CAPS_LOCK_CODEPOINT),
            Self::ScrollLock => Some(KKP_SCROLL_LOCK_CODEPOINT),
            Self::NumLock => Some(KKP_NUM_LOCK_CODEPOINT),
            Self::PrintScreen => Some(KKP_PRINT_SCREEN_CODEPOINT),
            Self::Pause => Some(KKP_PAUSE_CODEPOINT),
            Self::Menu => Some(KKP_MENU_CODEPOINT),
            Self::F(number) => number.codepoint(),
            Self::Keypad(key) => Some(key.codepoint()),
            Self::Media(key) => Some(key.codepoint()),
            Self::Modifier(key) => Some(key.codepoint()),
        }
    }
}

/// A key that produces text on a keyboard layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextKey {
    /// The character the key produces without Shift.
    pub unshifted: char,
    /// The character it produces with Shift, when Shift is held and it differs.
    pub shifted: Option<char>,
    /// The character at the same physical position on a US QWERTY layout, when
    /// it differs from `unshifted`.
    pub base_layout: Option<char>,
}

/// The identity of the key an event is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyId {
    /// A key that produces text.
    Text(TextKey),
    /// A functional key.
    Functional(FunctionalKey),
    /// Text delivered with no key at all: an input-method commit.
    PureText,
}

/// One key event: what happened on the keyboard, with no terminal mode.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeyEvent {
    /// The key.
    pub key: KeyId,
    /// The modifiers held once the event has taken effect.
    pub mods: KeyModifiers,
    /// Press, repeat or release.
    pub event: KeyEventType,
    /// The text the event produces, if any.
    pub text: Option<Box<str>>,
}

/// The terminal modes that decide how a key event is encoded.
///
/// The first eight fields are the modes the GUI passes to the encoder today.
/// `meta_sends_escape` is read by the native text-key encoder: Alt text gets the
/// legacy `ESC` prefix only while `?1036` is set; the adapter in
/// [`KeyEvent::encode`] does not read it, and gives Alt text the prefix whatever
/// `?1036` says. `vt52` is read by the native encoders: in VT52 mode the cursor
/// keys, `F1` to `F4` and the keypad send the VT52 sequences, and a text key is
/// encoded as in the legacy family.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EncodeModes {
    /// DECCKM: application or ANSI cursor keys.
    pub cursor_key_app_mode: Decckm,
    /// DECKPAM / DECKPNM: application or numeric keypad.
    pub keypad_app_mode: KeypadMode,
    /// xterm `modifyOtherKeys` level.
    pub modify_other_keys: u8,
    /// `?7727`: application escape key.
    pub application_escape_key: ApplicationEscapeKey,
    /// DECBKM: whether Backspace sends BS or DEL.
    pub backarrow_sends_bs: Decbkm,
    /// LNM: whether Enter sends CR or CR LF.
    pub line_feed_mode: Lnm,
    /// S8C1T: 7-bit or 8-bit C1 controls.
    pub s8c1t: S8c1t,
    /// The active kitty keyboard flags.
    pub kitty_keyboard_flags: u32,
    /// `?1036`: whether Alt text is prefixed with `ESC`.
    pub meta_sends_escape: MetaSendsEscape,
    /// DECANM: ANSI or VT52 mode.
    pub vt52: Decanm,
}

/// The input a Ctrl-modified character lowers to, as the GUI lowers it, or
/// `None` when the character has no control code.
///
/// Only the adapter's text keys reach it: the ones whose `CSI u` form would
/// carry a field the native encoder does not write yet.
///
/// Letters, `[`, `\`, `]` and space go through [`TerminalInput::Ctrl`], which
/// the encoder masks to a C0 byte or reports as a key; the digits and `-` / `/`
/// that have a C0 byte of their own map to it directly.
fn ctrl_input(c: char) -> Option<TerminalInput> {
    let byte = u8::try_from(c).ok().filter(u8::is_ascii)?;
    match byte {
        b'a'..=b'z' | b'A'..=b'Z' => Some(TerminalInput::Ctrl(byte.to_ascii_uppercase())),
        b'[' | b']' | b'\\' | b' ' => Some(TerminalInput::Ctrl(byte)),
        b'-' | b'/' | b'7' => Some(TerminalInput::Ascii(0x1F)),
        b'2' => Some(TerminalInput::Ascii(0x00)),
        b'3' => Some(TerminalInput::Ascii(0x1B)),
        b'4' => Some(TerminalInput::Ascii(0x1C)),
        b'5' => Some(TerminalInput::Ascii(0x1D)),
        b'6' => Some(TerminalInput::Ascii(0x1E)),
        b'8' => Some(TerminalInput::Ascii(0x7F)),
        _ => None,
    }
}

impl KeyEvent {
    /// The bytes to write to the PTY for this event under `modes`.
    ///
    /// The functional keys (navigation, function and system keys, Enter, Tab,
    /// Backspace and Escape, the modifier and lock keys, and the keypad) and the
    /// keys that produce text are encoded natively, from the kitty keyboard
    /// protocol's legacy and non-legacy forms, or from the VT52 key table in
    /// VT52 mode.
    ///
    /// Every other event is an adapter: it is lowered to the nearest
    /// [`TerminalInput`] values and encoded by [`TerminalInput::to_payload`]
    /// with the event type and text as its [`KeyEventMeta`]. Several inputs (a
    /// multi-character text event) are concatenated into one
    /// [`TerminalInputPayload::Owned`]; none gives an empty payload.
    #[must_use]
    pub fn encode(&self, modes: &EncodeModes) -> TerminalInputPayload {
        if let KeyId::Functional(key) = self.key
            && let Some(payload) = functional::encode(self, key, modes)
        {
            return payload;
        }
        if let KeyId::Text(key) = self.key
            && let Some(payload) = text::encode(self, key, modes)
        {
            return payload;
        }
        let inputs = self.lower();
        let meta = KeyEventMeta {
            event_type: self.event,
            associated_text: self.text.as_deref().map(str::to_owned),
        };
        let encode_one = |input: &TerminalInput| {
            input.to_payload(
                modes.cursor_key_app_mode,
                modes.modify_other_keys,
                modes.application_escape_key,
                modes.backarrow_sends_bs,
                modes.line_feed_mode,
                modes.kitty_keyboard_flags,
                modes.s8c1t,
                &meta,
            )
        };
        match inputs.as_slice() {
            [] => TerminalInputPayload::Many(b""),
            [only] => encode_one(only),
            several => {
                let mut bytes = Vec::new();
                for input in several {
                    match encode_one(input) {
                        TerminalInputPayload::Single(byte) => bytes.push(byte),
                        TerminalInputPayload::Many(part) => bytes.extend_from_slice(part),
                        TerminalInputPayload::Owned(part) => bytes.extend_from_slice(&part),
                    }
                }
                TerminalInputPayload::Owned(bytes)
            }
        }
    }

    /// The inputs this event lowers to.
    fn lower(&self) -> Vec<TerminalInput> {
        match self.key {
            KeyId::Text(key) => self.lower_text_key(key),
            KeyId::PureText => self.text.as_deref().map_or_else(Vec::new, lower_chars),
            KeyId::Functional(key) => self.lower_functional(key).into_iter().collect(),
        }
    }

    /// A text key: Ctrl gives its control code, Alt prefixes the text, anything
    /// else is the typed text.
    fn lower_text_key(&self, key: TextKey) -> Vec<TerminalInput> {
        if self.mods.ctrl {
            return ctrl_input(key.unshifted)
                .or_else(|| key.base_layout.and_then(ctrl_input))
                .into_iter()
                .collect();
        }
        let text = self.text.as_deref().filter(|text| !text.is_empty());
        if self.mods.alt
            && let Some(text) = text
        {
            return vec![TerminalInput::AltText(text.into())];
        }
        text.map_or_else(
            || {
                let mut buffer = [0_u8; 4];
                lower_chars(key.unshifted.encode_utf8(&mut buffer))
            },
            lower_chars,
        )
    }

    /// A functional key as the nearest [`TerminalInput`], or `None` when it has
    /// no input at all.
    fn lower_functional(&self, key: FunctionalKey) -> Option<TerminalInput> {
        let mods = self.mods;
        Some(match key {
            FunctionalKey::Escape => TerminalInput::Escape,
            FunctionalKey::Enter => TerminalInput::Enter,
            FunctionalKey::Tab => TerminalInput::Tab,
            FunctionalKey::Backspace => TerminalInput::Backspace,
            FunctionalKey::Insert => TerminalInput::Insert(mods),
            FunctionalKey::Delete => TerminalInput::Delete(mods),
            FunctionalKey::Left => TerminalInput::ArrowLeft(mods),
            FunctionalKey::Right => TerminalInput::ArrowRight(mods),
            FunctionalKey::Up => TerminalInput::ArrowUp(mods),
            FunctionalKey::Down => TerminalInput::ArrowDown(mods),
            FunctionalKey::PageUp => TerminalInput::PageUp(mods),
            FunctionalKey::PageDown => TerminalInput::PageDown(mods),
            FunctionalKey::Home => TerminalInput::Home(mods),
            FunctionalKey::End => TerminalInput::End(mods),
            FunctionalKey::F(number) => TerminalInput::FunctionKey(number.get(), mods),
            FunctionalKey::Modifier(ModifierKey::Shift(KeySide::Left)) => {
                TerminalInput::ShiftLeft(mods)
            }
            FunctionalKey::Modifier(ModifierKey::Shift(KeySide::Right)) => {
                TerminalInput::ShiftRight(mods)
            }
            FunctionalKey::Modifier(ModifierKey::Control(KeySide::Left)) => {
                TerminalInput::ControlLeft(mods)
            }
            FunctionalKey::Modifier(ModifierKey::Control(KeySide::Right)) => {
                TerminalInput::ControlRight(mods)
            }
            FunctionalKey::Modifier(ModifierKey::Alt(KeySide::Left)) => {
                TerminalInput::AltLeft(mods)
            }
            FunctionalKey::Modifier(ModifierKey::Alt(KeySide::Right)) => {
                TerminalInput::AltRight(mods)
            }
            FunctionalKey::Modifier(ModifierKey::Super(KeySide::Left)) => {
                TerminalInput::SuperLeft(mods)
            }
            FunctionalKey::Modifier(ModifierKey::Super(KeySide::Right)) => {
                TerminalInput::SuperRight(mods)
            }
            FunctionalKey::CapsLock
            | FunctionalKey::ScrollLock
            | FunctionalKey::NumLock
            | FunctionalKey::PrintScreen
            | FunctionalKey::Pause
            | FunctionalKey::Menu
            | FunctionalKey::Keypad(_)
            | FunctionalKey::Media(_)
            | FunctionalKey::Modifier(
                ModifierKey::Hyper(_)
                | ModifierKey::Meta(_)
                | ModifierKey::IsoLevel3Shift
                | ModifierKey::IsoLevel5Shift,
            ) => TerminalInput::KittyFunctional {
                codepoint: key.codepoint()?,
                mods,
            },
        })
    }
}

/// `text` as one input per character.
fn lower_chars(text: &str) -> Vec<TerminalInput> {
    text.chars().map(TerminalInput::from_char).collect()
}

#[cfg(test)]
mod tests {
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

    fn event(key: KeyId, mods: KeyModifiers) -> KeyEvent {
        KeyEvent {
            key,
            mods,
            event: KeyEventType::Press,
            text: None,
        }
    }

    fn text_key(c: char) -> KeyId {
        KeyId::Text(TextKey {
            unshifted: c,
            shifted: None,
            base_layout: None,
        })
    }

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

    #[test]
    fn function_key_number_accepts_one_and_thirty_five() {
        assert_eq!(
            FunctionKeyNumber::new(1).map(FunctionKeyNumber::get),
            Some(1)
        );
        assert_eq!(
            FunctionKeyNumber::new(35).map(FunctionKeyNumber::get),
            Some(35)
        );
    }

    #[test]
    fn function_key_number_rejects_zero_and_thirty_six() {
        assert_eq!(FunctionKeyNumber::new(0), None);
        assert_eq!(FunctionKeyNumber::new(36), None);
        assert_eq!(FunctionKeyNumber::new(u8::MAX), None);
    }

    fn function_key(n: u8) -> FunctionalKey {
        FunctionalKey::F(FunctionKeyNumber::new(n).expect("in range"))
    }

    /// The functional key table of the kitty keyboard protocol, as literal rows:
    /// the key and the code point of its `CSI <code point> u` form, or `None`
    /// where the table lists only a legacy form.
    #[test]
    fn code_points_match_the_functional_key_table() {
        let rows: [(FunctionalKey, Option<u32>); 53] = [
            (FunctionalKey::Escape, Some(27)),
            (FunctionalKey::Enter, Some(13)),
            (FunctionalKey::Tab, Some(9)),
            (FunctionalKey::Backspace, Some(127)),
            (FunctionalKey::Insert, None),
            (FunctionalKey::Delete, None),
            (FunctionalKey::Left, None),
            (FunctionalKey::Right, None),
            (FunctionalKey::Up, None),
            (FunctionalKey::Down, None),
            (FunctionalKey::PageUp, None),
            (FunctionalKey::PageDown, None),
            (FunctionalKey::Home, None),
            (FunctionalKey::End, None),
            (FunctionalKey::CapsLock, Some(57358)),
            (FunctionalKey::ScrollLock, Some(57359)),
            (FunctionalKey::NumLock, Some(57360)),
            (FunctionalKey::PrintScreen, Some(57361)),
            (FunctionalKey::Pause, Some(57362)),
            (FunctionalKey::Menu, Some(57363)),
            (FunctionalKey::Keypad(KeypadKey::Digit0), Some(57399)),
            (FunctionalKey::Keypad(KeypadKey::Digit1), Some(57400)),
            (FunctionalKey::Keypad(KeypadKey::Digit2), Some(57401)),
            (FunctionalKey::Keypad(KeypadKey::Digit3), Some(57402)),
            (FunctionalKey::Keypad(KeypadKey::Digit4), Some(57403)),
            (FunctionalKey::Keypad(KeypadKey::Digit5), Some(57404)),
            (FunctionalKey::Keypad(KeypadKey::Digit6), Some(57405)),
            (FunctionalKey::Keypad(KeypadKey::Digit7), Some(57406)),
            (FunctionalKey::Keypad(KeypadKey::Digit8), Some(57407)),
            (FunctionalKey::Keypad(KeypadKey::Digit9), Some(57408)),
            (FunctionalKey::Keypad(KeypadKey::Decimal), Some(57409)),
            (FunctionalKey::Keypad(KeypadKey::Divide), Some(57410)),
            (FunctionalKey::Keypad(KeypadKey::Multiply), Some(57411)),
            (FunctionalKey::Keypad(KeypadKey::Subtract), Some(57412)),
            (FunctionalKey::Keypad(KeypadKey::Add), Some(57413)),
            (FunctionalKey::Keypad(KeypadKey::Enter), Some(57414)),
            (FunctionalKey::Keypad(KeypadKey::Equal), Some(57415)),
            (FunctionalKey::Keypad(KeypadKey::Separator), Some(57416)),
            (FunctionalKey::Keypad(KeypadKey::Left), Some(57417)),
            (FunctionalKey::Keypad(KeypadKey::Right), Some(57418)),
            (FunctionalKey::Keypad(KeypadKey::Up), Some(57419)),
            (FunctionalKey::Keypad(KeypadKey::Down), Some(57420)),
            (FunctionalKey::Keypad(KeypadKey::PageUp), Some(57421)),
            (FunctionalKey::Keypad(KeypadKey::PageDown), Some(57422)),
            (FunctionalKey::Keypad(KeypadKey::Home), Some(57423)),
            (FunctionalKey::Keypad(KeypadKey::End), Some(57424)),
            (FunctionalKey::Keypad(KeypadKey::Insert), Some(57425)),
            (FunctionalKey::Keypad(KeypadKey::Delete), Some(57426)),
            (FunctionalKey::Keypad(KeypadKey::Begin), Some(57427)),
            (function_key(1), None),
            (function_key(12), None),
            (function_key(13), Some(57376)),
            (function_key(35), Some(57398)),
        ];
        for (key, expected) in rows {
            assert_eq!(key.codepoint(), expected, "{key:?}");
        }
    }

    #[test]
    fn function_key_code_points_run_consecutively_from_f13() {
        for n in 13..=35_u8 {
            let key = FunctionKeyNumber::new(n).expect("in range");
            assert_eq!(key.codepoint(), Some(57376 + u32::from(n) - 13), "F{n}");
        }
        for n in 1..=12_u8 {
            let key = FunctionKeyNumber::new(n).expect("in range");
            assert_eq!(key.codepoint(), None, "F{n}");
        }
    }

    #[test]
    fn media_key_code_points_match_the_functional_key_table() {
        let rows = [
            (MediaKey::Play, 57428),
            (MediaKey::Pause, 57429),
            (MediaKey::PlayPause, 57430),
            (MediaKey::Reverse, 57431),
            (MediaKey::Stop, 57432),
            (MediaKey::FastForward, 57433),
            (MediaKey::Rewind, 57434),
            (MediaKey::TrackNext, 57435),
            (MediaKey::TrackPrevious, 57436),
            (MediaKey::Record, 57437),
            (MediaKey::LowerVolume, 57438),
            (MediaKey::RaiseVolume, 57439),
            (MediaKey::MuteVolume, 57440),
        ];
        for (key, expected) in rows {
            assert_eq!(key.codepoint(), expected, "{key:?}");
        }
    }

    #[test]
    fn modifier_key_code_points_match_the_functional_key_table() {
        let rows = [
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
        for (key, expected) in rows {
            assert_eq!(key.codepoint(), expected, "{key:?}");
        }
    }

    /// The event mix `to_payload` is benchmarked on, as the inputs and the key
    /// events that lower to them. The focus reports are not key events.
    fn bench_mix() -> Vec<(TerminalInput, KeyEvent, Decckm)> {
        let none = KeyModifiers::NONE;
        let f = |n: u8| KeyId::Functional(function_key(n));
        let k = KeyId::Functional;
        let mut keyed = vec![
            (
                TerminalInput::Ascii(b'a'),
                KeyEvent {
                    text: Some("a".into()),
                    ..event(text_key('a'), none)
                },
                Decckm::Ansi,
            ),
            (
                TerminalInput::Ctrl(b'c'),
                event(text_key('c'), CTRL),
                Decckm::Ansi,
            ),
            (
                TerminalInput::Enter,
                event(k(FunctionalKey::Enter), none),
                Decckm::Ansi,
            ),
            (
                TerminalInput::Backspace,
                event(k(FunctionalKey::Backspace), none),
                Decckm::Ansi,
            ),
            (
                TerminalInput::ArrowUp(none),
                event(k(FunctionalKey::Up), none),
                Decckm::Ansi,
            ),
            (
                TerminalInput::ArrowDown(none),
                event(k(FunctionalKey::Down), none),
                Decckm::Application,
            ),
            (
                TerminalInput::ArrowLeft(SHIFT),
                event(k(FunctionalKey::Left), SHIFT),
                Decckm::Ansi,
            ),
            (
                TerminalInput::Home(none),
                event(k(FunctionalKey::Home), none),
                Decckm::Application,
            ),
            (
                TerminalInput::End(none),
                event(k(FunctionalKey::End), none),
                Decckm::Ansi,
            ),
            (
                TerminalInput::Delete(none),
                event(k(FunctionalKey::Delete), none),
                Decckm::Ansi,
            ),
            (
                TerminalInput::PageUp(SHIFT),
                event(k(FunctionalKey::PageUp), SHIFT),
                Decckm::Ansi,
            ),
        ];
        for (n, mods) in [(1, none), (5, none), (9, SHIFT)] {
            keyed.push((
                TerminalInput::FunctionKey(n, mods),
                event(f(n), mods),
                Decckm::Ansi,
            ));
        }
        keyed
    }

    /// The keys the native encoder owns match `to_payload` on this mix. The
    /// functional keys match it only without a kitty flag; under flag 1 the
    /// native encoder deliberately differs (no `SS3`), so those are compared at
    /// flag 0 only. The text keys of the mix match it at both flags. The bytes
    /// are compared, not the payload variant.
    #[test]
    fn the_adapter_is_byte_identical_to_to_payload_on_the_benchmark_mix() {
        for flags in [0_u32, 1] {
            for (input, key_event, decckm) in bench_mix() {
                let mut encode_modes = modes(flags);
                encode_modes.cursor_key_app_mode = decckm;
                if flags != 0
                    && let KeyId::Functional(key) = key_event.key
                    && functional::encode(&key_event, key, &encode_modes).is_some()
                {
                    continue;
                }
                let expected = input.to_payload(
                    decckm,
                    0,
                    ApplicationEscapeKey::Reset,
                    Decbkm::BackarrowSendsDel,
                    Lnm::LineFeed,
                    flags,
                    S8c1t::SevenBit,
                    &KeyEventMeta {
                        event_type: KeyEventType::Press,
                        associated_text: key_event.text.as_deref().map(str::to_owned),
                    },
                );
                assert_eq!(
                    payload_bytes(key_event.encode(&encode_modes)),
                    payload_bytes(expected),
                    "{key_event:?} at flags {flags}"
                );
            }
        }
    }

    /// The bytes of a payload, whichever variant carries them.
    fn payload_bytes(payload: TerminalInputPayload) -> Vec<u8> {
        match payload {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        }
    }

    #[test]
    fn alt_text_gets_the_escape_prefix_only_without_a_kitty_flag() {
        let key = KeyEvent {
            text: Some("a".into()),
            ..event(text_key('a'), ALT)
        };
        assert_eq!(
            key.encode(&modes(0)),
            TerminalInputPayload::Owned(b"\x1ba".to_vec())
        );
        // Under a kitty flag Alt is a modifier of the `CSI u` form, not a prefix.
        assert_eq!(
            key.encode(&modes(1)),
            TerminalInputPayload::Owned(b"\x1b[97;3u".to_vec())
        );
    }

    #[test]
    fn a_multi_character_commit_is_concatenated_into_one_payload() {
        let commit = KeyEvent {
            text: Some("ab".into()),
            ..event(KeyId::PureText, KeyModifiers::NONE)
        };
        assert_eq!(
            commit.encode(&modes(0)),
            TerminalInputPayload::Owned(b"ab".to_vec())
        );
    }

    #[test]
    fn a_ctrl_key_the_spec_table_does_not_list_is_sent_unchanged() {
        let key = event(text_key(';'), CTRL);
        assert_eq!(key.encode(&modes(0)), TerminalInputPayload::Single(b';'));
    }

    #[test]
    fn legacy_ctrl_minus_is_minus() {
        let key = event(text_key('-'), CTRL);
        assert_eq!(key.encode(&modes(0)), TerminalInputPayload::Single(b'-'));
        assert_eq!(
            key.encode(&modes(1)),
            TerminalInputPayload::Owned(b"\x1b[45;5u".to_vec())
        );
    }

    /// The rest of the legacy table, in one place: each row is the modifiers, the
    /// key and the bytes the spec's "Legacy text keys" algorithm gives.
    #[test]
    fn the_legacy_table_for_a_listed_key() {
        let shifted = KeyId::Text(TextKey {
            unshifted: 'a',
            shifted: Some('A'),
            base_layout: None,
        });
        let ctrl_alt = KeyModifiers {
            ctrl: true,
            alt: true,
            ..KeyModifiers::NONE
        };
        let ctrl_shift = KeyModifiers {
            ctrl: true,
            shift: true,
            ..KeyModifiers::NONE
        };
        let rows: [(KeyId, KeyModifiers, &[u8]); 6] = [
            (shifted, KeyModifiers::NONE, b"a"),
            (shifted, SHIFT, b"A"),
            (shifted, ALT, b"\x1ba"),
            (shifted, CTRL, b"\x01"),
            (shifted, ctrl_alt, b"\x1b\x01"),
            (shifted, ctrl_shift, b"\x1b[97;6u"),
        ];
        for (key, mods, expected) in rows {
            assert_eq!(
                payload_bytes(event(key, mods).encode(&modes(0))),
                expected,
                "{mods:?}"
            );
        }
    }

    #[test]
    fn ctrl_space_is_nul() {
        let key = event(text_key(' '), CTRL);
        assert_eq!(key.encode(&modes(0)), TerminalInputPayload::Single(0));
    }

    #[test]
    fn ctrl_uses_the_base_layout_key_when_the_typed_key_has_no_control_code() {
        let key = event(
            KeyId::Text(TextKey {
                unshifted: 'с',
                shifted: Some('С'),
                base_layout: Some('c'),
            }),
            CTRL,
        );
        assert_eq!(key.encode(&modes(0)), TerminalInputPayload::Single(0x03));
    }

    #[test]
    fn a_keypad_key_in_vt52_mode_is_encoded_natively_from_the_vt52_table() {
        let key = event(
            KeyId::Functional(FunctionalKey::Keypad(KeypadKey::Add)),
            KeyModifiers::NONE,
        );
        let vt52 = EncodeModes {
            keypad_app_mode: KeypadMode::Application,
            vt52: Decanm::Vt52,
            ..modes(1)
        };
        assert_eq!(key.encode(&vt52), TerminalInputPayload::Many(b"\x1b?k"));
    }

    #[test]
    fn a_cursor_key_in_vt52_mode_is_esc_and_a_letter() {
        let key = event(KeyId::Functional(FunctionalKey::Up), KeyModifiers::NONE);
        let vt52 = EncodeModes {
            vt52: Decanm::Vt52,
            ..modes(0)
        };
        assert_eq!(key.encode(&vt52), TerminalInputPayload::Many(b"\x1bA"));
    }

    #[test]
    fn the_event_type_reaches_the_encoder() {
        let release = KeyEvent {
            event: KeyEventType::Release,
            ..event(KeyId::Functional(FunctionalKey::Up), KeyModifiers::NONE)
        };
        assert_eq!(
            release.encode(&modes(1 | 2)),
            TerminalInputPayload::Owned(b"\x1b[1;1:3A".to_vec())
        );
    }
}
