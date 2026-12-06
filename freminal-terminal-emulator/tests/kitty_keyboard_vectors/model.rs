// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The vocabulary of the keyboard golden-vector harness.
//!
//! A [`Vector`] describes one key event (or one encoder call) together with the
//! terminal modes it is made under and the bytes the keyboard specification says
//! it must produce. The description is deliberately independent of every
//! freminal key type, so it can say things the GUI cannot yet express: a text key
//! with Super held, a modifier-less pure-text commit, a Hyper key.

use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey, decbkm::Decbkm, decckm::Decckm,
    keypad::KeypadMode, lnm::Lnm, meta_sends_escape::MetaSendsEscape, s8c1t::S8c1t,
};
use freminal_terminal_emulator::input::{KeyEventMeta, TerminalInput};

/// A set of held modifiers, using the kitty bit layout (the protocol's modifier
/// parameter is `1 +` these bits).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Mods(u8);

impl Mods {
    pub const NONE: Self = Self(0);
    pub const SHIFT: Self = Self(1);
    pub const ALT: Self = Self(2);
    pub const CTRL: Self = Self(4);
    pub const SUPER: Self = Self(8);
    pub const HYPER: Self = Self(16);
    pub const META: Self = Self(32);
    pub const CAPS: Self = Self(64);
    pub const NUM: Self = Self(128);

    /// The union of two modifier sets.
    #[must_use]
    pub const fn with(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Whether every modifier in `other` is held.
    #[must_use]
    pub const fn has(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// The protocol's modifier parameter: `1` plus the held bits.
    #[must_use]
    pub fn param(self) -> u16 {
        1 + u16::from(self.0)
    }

    /// Whether any of `Shift`, `Alt` or `Ctrl` is held: the modifiers egui reports.
    #[must_use]
    pub const fn any_egui(self) -> bool {
        self.0 & (Self::SHIFT.0 | Self::ALT.0 | Self::CTRL.0) != 0
    }
}

/// Whether the event is a first press, an auto-repeat, or a release.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EventKind {
    Press,
    Repeat,
    Release,
}

/// A key that produces text on a keyboard layout.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextKey {
    /// The character without Shift.
    pub unshifted: char,
    /// The character with Shift.
    pub shifted: char,
    /// The character at the same physical position on a US QWERTY layout.
    pub physical: char,
}

/// A named, non-text key that the GUI delivers through egui.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Named {
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    Menu,
    PrintScreen,
    Pause,
    CapsLock,
    NumLock,
    ScrollLock,
}

/// A keypad key, by what it means with the lock state the vector describes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Keypad {
    Digit(u8),
    Decimal,
    Divide,
    Multiply,
    Subtract,
    Add,
    Enter,
    Equal,
    Separator,
    Up,
    PageUp,
    PageDown,
    Home,
    End,
    Insert,
    Delete,
    Begin,
}

/// A modifier key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModifierKey {
    Shift,
    Control,
    Alt,
    Super,
    Hyper,
    Meta,
    IsoLevel3,
    IsoLevel5,
}

/// Which physical side a modifier key is on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Left,
    Right,
}

/// A media key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Media {
    Play,
    Pause,
    PlayPause,
    Reverse,
    FastForward,
    Rewind,
    Stop,
    TrackNext,
    TrackPrevious,
    Record,
    VolumeDown,
    VolumeUp,
    Mute,
}

/// The identity of the key an event is about.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Text(TextKey),
    Named(Named),
    /// `F(n)` for `n` in 1..=35.
    Function(u8),
    Keypad(Keypad),
    Modifier(ModifierKey, Side),
    Media(Media),
    /// Text delivered with no key at all: an IME commit or an emoji picker.
    PureText,
}

/// One key event: what happened on the keyboard.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyEvent {
    pub key: Key,
    /// The text the event produces, `""` when it produces none.
    pub text: &'static str,
    /// The modifiers held once the event has taken effect.
    pub mods: Mods,
    pub event: EventKind,
}

impl KeyEvent {
    /// A press of `key` with `mods` held and no text.
    #[must_use]
    pub const fn press(key: Key, mods: Mods) -> Self {
        Self {
            key,
            text: "",
            mods,
            event: EventKind::Press,
        }
    }

    /// The same event, producing `text`.
    #[must_use]
    pub const fn text(self, text: &'static str) -> Self {
        Self { text, ..self }
    }

    /// The same event as an auto-repeat.
    #[must_use]
    pub const fn repeat(self) -> Self {
        Self {
            event: EventKind::Repeat,
            ..self
        }
    }

    /// The same event as a release.
    #[must_use]
    pub const fn release(self) -> Self {
        Self {
            event: EventKind::Release,
            ..self
        }
    }
}

/// Whether the terminal is in VT52 mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Vt52Mode {
    Off,
    On,
}

/// The terminal modes a vector is made under.
#[derive(Clone, Copy, Debug)]
pub struct Modes {
    pub kitty_flags: u32,
    pub decckm: Decckm,
    pub keypad: KeypadMode,
    pub decbkm: Decbkm,
    pub lnm: Lnm,
    pub modify_other_keys: u8,
    pub application_escape_key: ApplicationEscapeKey,
    pub meta_sends_escape: MetaSendsEscape,
    pub s8c1t: S8c1t,
    pub vt52: Vt52Mode,
}

impl Modes {
    /// A fresh terminal: no kitty flags, ANSI mode, numeric keypad, DECBKM reset
    /// (Backspace sends DEL), LNM reset, `?1036` set.
    pub const DEFAULT: Self = Self {
        kitty_flags: 0,
        decckm: Decckm::Ansi,
        keypad: KeypadMode::Numeric,
        decbkm: Decbkm::BackarrowSendsDel,
        lnm: Lnm::LineFeed,
        modify_other_keys: 0,
        application_escape_key: ApplicationEscapeKey::Reset,
        meta_sends_escape: MetaSendsEscape::Set,
        s8c1t: S8c1t::SevenBit,
        vt52: Vt52Mode::Off,
    };

    #[must_use]
    pub const fn flags(self, kitty_flags: u32) -> Self {
        Self {
            kitty_flags,
            ..self
        }
    }

    /// DECCKM set (application cursor keys).
    #[must_use]
    pub const fn decckm_set(self) -> Self {
        Self {
            decckm: Decckm::Application,
            ..self
        }
    }

    /// DECKPAM (application keypad).
    #[must_use]
    pub const fn keypad_application(self) -> Self {
        Self {
            keypad: KeypadMode::Application,
            ..self
        }
    }

    /// DECBKM set (Backspace sends BS).
    #[must_use]
    pub const fn decbkm_set(self) -> Self {
        Self {
            decbkm: Decbkm::BackarrowSendsBs,
            ..self
        }
    }

    /// LNM set (Enter sends CR LF).
    #[must_use]
    pub const fn lnm_set(self) -> Self {
        Self {
            lnm: Lnm::NewLine,
            ..self
        }
    }

    /// xterm `modifyOtherKeys` at `level`.
    #[must_use]
    pub const fn modify_other_keys(self, level: u8) -> Self {
        Self {
            modify_other_keys: level,
            ..self
        }
    }

    /// `?7727` set (application escape key).
    #[must_use]
    pub const fn application_escape_key(self) -> Self {
        Self {
            application_escape_key: ApplicationEscapeKey::Set,
            ..self
        }
    }

    /// A readable list of the modes that differ from a fresh terminal, for failure
    /// messages.
    #[must_use]
    pub fn describe(&self) -> String {
        let mut parts = vec![format!("kitty flags {}", self.kitty_flags)];
        if self.decckm == Decckm::Application {
            parts.push("DECCKM".to_owned());
        }
        if self.keypad == KeypadMode::Application {
            parts.push("DECKPAM".to_owned());
        }
        if self.decbkm == Decbkm::BackarrowSendsBs {
            parts.push("DECBKM".to_owned());
        }
        if self.lnm == Lnm::NewLine {
            parts.push("LNM".to_owned());
        }
        if self.modify_other_keys != 0 {
            parts.push(format!("modifyOtherKeys {}", self.modify_other_keys));
        }
        if self.application_escape_key == ApplicationEscapeKey::Set {
            parts.push("?7727".to_owned());
        }
        if self.meta_sends_escape != MetaSendsEscape::Set {
            parts.push("?1036 reset".to_owned());
        }
        if self.s8c1t != S8c1t::SevenBit {
            parts.push("S8C1T".to_owned());
        }
        if self.vt52 == Vt52Mode::On {
            parts.push("VT52".to_owned());
        }
        parts.join(", ")
    }

    /// VT52 mode.
    #[must_use]
    pub const fn vt52(self) -> Self {
        Self {
            vt52: Vt52Mode::On,
            ..self
        }
    }
}

/// What a vector's bytes must be.
#[derive(Clone, Debug)]
pub enum Expect {
    /// The bytes the specification (or the cited reference) gives.
    Bytes(Vec<u8>),
    /// There is no single expected answer: an open question, or a policy.
    Undecided,
}

/// Where an expected value comes from.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Source {
    /// The kitty keyboard protocol specification.
    Spec,
    /// kitty's behaviour, recorded as data to settle a point the spec leaves open.
    KittyTieBreak,
    /// xterm's `ctlseqs`.
    Xterm,
    SpecAndKitty,
    SpecAndXterm,
    /// The spec and kitty disagree.
    SpecVsKitty,
    /// The spec and xterm disagree.
    SpecVsXterm,
    /// freminal's own mode, with no outside reference.
    Freminal,
}

impl Source {
    /// A short label for failure messages.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Spec => "spec",
            Self::KittyTieBreak => "kitty tie-break",
            Self::Xterm => "xterm",
            Self::SpecAndKitty => "spec and kitty",
            Self::SpecAndXterm => "spec and xterm",
            Self::SpecVsKitty => "spec vs kitty",
            Self::SpecVsXterm => "spec vs xterm",
            Self::Freminal => "freminal",
        }
    }
}

/// What a vector exercises.
#[derive(Clone, Debug)]
pub enum Subject {
    /// A key event, lowered the way the GUI lowers it today.
    Key(KeyEvent),
    /// An encoder call made directly, for findings the GUI's guards hide.
    Encoder(TerminalInput, KeyEventMeta),
}

/// One golden vector.
#[derive(Clone, Debug)]
pub struct Vector {
    pub id: String,
    pub subject: Subject,
    pub modes: Modes,
    pub expected: Expect,
    pub source: Source,
}

impl Vector {
    /// A vector for a key event.
    #[must_use]
    pub fn key(
        id: impl Into<String>,
        event: KeyEvent,
        modes: Modes,
        expected: Expect,
        source: Source,
    ) -> Self {
        Self {
            id: id.into(),
            subject: Subject::Key(event),
            modes,
            expected,
            source,
        }
    }

    /// A vector that calls the encoder directly.
    #[must_use]
    pub fn encoder(
        id: impl Into<String>,
        input: TerminalInput,
        meta: KeyEventMeta,
        modes: Modes,
        expected: Expect,
        source: Source,
    ) -> Self {
        Self {
            id: id.into(),
            subject: Subject::Encoder(input, meta),
            modes,
            expected,
            source,
        }
    }
}

/// What the GUI does with a key event today.
#[derive(Debug)]
pub enum Lowered {
    /// The inputs the GUI hands to `to_payload`, with the metadata they carry.
    Inputs(Vec<TerminalInput>, KeyEventMeta),
    /// Bytes the GUI writes without going through `to_payload`.
    Bytes(Vec<u8>),
    /// The GUI sends nothing, on purpose or because no code path matches.
    Dropped(&'static str),
    /// The event cannot reach the GUI's key path at all.
    Unrepresentable(&'static str),
}

/// What a vector produces today.
#[derive(Debug, Eq, PartialEq)]
pub enum Outcome {
    Bytes(Vec<u8>),
    /// The GUI sends nothing; the reason says why.
    Dropped(&'static str),
    /// The event cannot reach the GUI's key path.
    Unrepresentable(&'static str),
}

impl Outcome {
    /// The bytes sent, or `None` when the event never reaches a key path.
    #[must_use]
    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Bytes(bytes) => Some(bytes),
            Self::Dropped(_) => Some(&[]),
            Self::Unrepresentable(_) => None,
        }
    }

    /// A readable form for failure messages.
    #[must_use]
    pub fn describe(&self) -> String {
        match self {
            Self::Bytes(bytes) => format!("`{}`", bytes.escape_ascii()),
            Self::Dropped(reason) => format!("nothing ({reason})"),
            Self::Unrepresentable(reason) => format!("unrepresentable ({reason})"),
        }
    }
}
