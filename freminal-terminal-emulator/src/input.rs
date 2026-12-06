// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Terminal input encoding.
//!
//! This module converts high-level key events (represented as [`TerminalInput`])
//! into the byte sequences that a PTY expects to receive.  It is the sole
//! source of truth for xterm/VT key encoding in this codebase.

use std::borrow::Cow;
use std::io::Write as _;

use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey, decbkm::Decbkm, decckm::Decckm, lnm::Lnm,
    s8c1t::S8c1t,
};

mod key_event;

pub use key_event::{
    EncodeModes, FunctionKeyNumber, FunctionalKey, KeyEvent, KeyId, KeySide, KeypadKey, MediaKey,
    ModifierKey, TextKey,
};

/// Key event type for KKP flag 2 (report event types).
///
/// Maps to the `:event-type` field in CSI u sequences:
/// - `1` = key press (default, omitted when flag 2 is not active)
/// - `2` = key repeat
/// - `3` = key release
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum KeyEventType {
    #[default]
    Press,
    Repeat,
    Release,
}

impl KeyEventType {
    /// The KKP numeric event type code, or `None` for press (the default
    /// that can be elided from the sequence).
    const fn kkp_code(self) -> Option<u8> {
        match self {
            Self::Press => None,
            Self::Repeat => Some(2),
            Self::Release => Some(3),
        }
    }
}

/// Optional metadata attached to a key event for KKP flags 2/4/16.
///
/// When the Kitty Keyboard Protocol is active with flags beyond the basic
/// disambiguation (flag 1) and report-all (flag 8), this struct carries
/// the additional fields that get appended to CSI u sequences.
///
/// For callers that don't have this metadata (e.g. internal replay), use
/// [`KeyEventMeta::PRESS`].
#[derive(Clone, Debug, Default)]
pub struct KeyEventMeta {
    /// Press / repeat / release state (flag 2).
    pub event_type: KeyEventType,
    /// The Unicode text that this key produces, if any (flag 16).
    /// For printable keys this is the character itself; for function
    /// keys and modifiers this is empty/`None`.
    pub associated_text: Option<String>,
}

impl KeyEventMeta {
    /// A default key-press with no extra metadata.
    pub const PRESS: Self = Self {
        event_type: KeyEventType::Press,
        associated_text: None,
    };
}

const fn char_to_ctrl_code(c: u8) -> u8 {
    // https://catern.com/posts/terminal_quirks.html
    // man ascii
    c & 0b0001_1111
}

/// The C1 control that opens a generated key, focus, mouse or paste sequence.
///
/// Every CSI or SS3 introducer the terminal generates is emitted through this
/// type, so that S8C1T (`ESC SP G`) is honoured in one place: `ESC [` /
/// `ESC O` in 7-bit mode, the single bytes `0x9B` / `0x8F` in 8-bit mode.
///
/// The introducer is chosen where a sequence is *built*. Rewriting the encoded
/// bytes afterwards would be wrong: Alt+`[` and Alt+`O` legitimately send
/// `ESC [` and `ESC O` as an Alt prefix plus a character, in either mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Introducer {
    /// Control Sequence Introducer.
    Csi,
    /// Single Shift Three, which introduces the application-mode key forms.
    Ss3,
}

impl Introducer {
    /// The bytes that introduce a sequence under `mode`.
    #[must_use]
    pub const fn bytes(self, mode: S8c1t) -> &'static [u8] {
        match (self, mode) {
            (Self::Csi, S8c1t::SevenBit) => b"\x1b[",
            (Self::Csi, S8c1t::EightBit) => b"\x9b",
            (Self::Ss3, S8c1t::SevenBit) => b"\x1bO",
            (Self::Ss3, S8c1t::EightBit) => b"\x8f",
        }
    }

    /// `body` preceded by this introducer under `mode`.
    #[must_use]
    pub fn frame(self, mode: S8c1t, body: &[u8]) -> Vec<u8> {
        let intro = self.bytes(mode);
        let mut bytes = Vec::with_capacity(intro.len() + body.len());
        bytes.extend_from_slice(intro);
        bytes.extend_from_slice(body);
        bytes
    }
}

/// An owned sequence: `intro` under `mode`, then the formatted `body`.
fn owned_sequence(
    intro: Introducer,
    mode: S8c1t,
    body: std::fmt::Arguments<'_>,
) -> TerminalInputPayload {
    let mut bytes = Vec::with_capacity(16);
    bytes.extend_from_slice(intro.bytes(mode));
    // Writing to a `Vec<u8>` cannot fail.
    let _ = bytes.write_fmt(body);
    TerminalInputPayload::Owned(bytes)
}

/// A fixed sequence, `$body` after a CSI (`csi`) or SS3 (`ss3`) introducer.
///
/// 7-bit mode stays a borrowed static slice, so the common path does not
/// allocate; 8-bit mode builds the owned form through [`owned_sequence`].
macro_rules! static_sequence {
    (csi, $mode:expr, $body:literal) => {
        match $mode {
            S8c1t::SevenBit => TerminalInputPayload::Many(concat!("\x1b[", $body).as_bytes()),
            S8c1t::EightBit => {
                owned_sequence(Introducer::Csi, S8c1t::EightBit, format_args!("{}", $body))
            }
        }
    };
    (ss3, $mode:expr, $body:literal) => {
        match $mode {
            S8c1t::SevenBit => TerminalInputPayload::Many(concat!("\x1bO", $body).as_bytes()),
            S8c1t::EightBit => {
                owned_sequence(Introducer::Ss3, S8c1t::EightBit, format_args!("{}", $body))
            }
        }
    };
}

/// Build an xterm-style modified key sequence: `CSI 1 ; <mod> <final>`.
///
/// Used for arrow keys and Home/End when a modifier is held.
fn modified_csi_final(s8c1t: S8c1t, modifier: u16, final_byte: u8) -> TerminalInputPayload {
    owned_sequence(
        Introducer::Csi,
        s8c1t,
        format_args!("1;{modifier}{}", final_byte as char),
    )
}

/// Build an xterm-style modified tilde key sequence: `CSI <code> ; <mod> ~`.
///
/// Used for Insert/Delete/PageUp/PageDown and F5–F12 when a modifier is held.
fn modified_csi_tilde(s8c1t: S8c1t, code: u8, modifier: u16) -> TerminalInputPayload {
    owned_sequence(Introducer::Csi, s8c1t, format_args!("{code};{modifier}~"))
}

/// Build a KKP CSI-final functional-key sequence with an event-type
/// sub-field: `CSI 1 ; <mod>:<event> <final>`.
///
/// Used for arrows, Home/End, and F1–F4 when the Kitty Keyboard Protocol
/// `REPORT_EVENT_TYPES` (flag 2) flag is active and the event is a repeat or
/// release.  Per the Kitty spec, when no modifiers are present the modifier
/// field must still be the literal `1` so the `:<event>` sub-field is
/// unambiguous; callers pass `modifier = 1` in that case.  A bare legacy
/// sequence (e.g. `ESC O B`) carries no event-type information and would be
/// wrongly read by applications as a fresh key *press*, duplicating the
/// key — this builder exists to avoid exactly that bug.
fn kkp_csi_final_event(
    s8c1t: S8c1t,
    modifier: u16,
    event: u8,
    final_byte: u8,
) -> TerminalInputPayload {
    owned_sequence(
        Introducer::Csi,
        s8c1t,
        format_args!("1;{modifier}:{event}{}", final_byte as char),
    )
}

/// Build a KKP CSI-tilde functional-key sequence with an event-type
/// sub-field: `CSI <code> ; <mod>:<event> ~`.
///
/// Used for Insert/Delete/PageUp/PageDown and F5–F12 when the Kitty Keyboard
/// Protocol `REPORT_EVENT_TYPES` (flag 2) flag is active and the event is a
/// repeat or release.  See [`kkp_csi_final_event`] for why a bare legacy
/// tilde sequence is unsafe for non-press events.
fn kkp_csi_tilde_event(s8c1t: S8c1t, code: u8, modifier: u16, event: u8) -> TerminalInputPayload {
    owned_sequence(
        Introducer::Csi,
        s8c1t,
        format_args!("{code};{modifier}:{event}~"),
    )
}

/// Build an xterm `modifyOtherKeys` level 2 sequence: `CSI 27 ; <mod> ; <code> ~`.
///
/// The format uses 27 as a fixed identifier (chosen because decimal 27 was
/// unused in the VT function-key numbering).  The modifier parameter follows
/// the standard formula: `1 + (shift ? 1 : 0) + (alt ? 2 : 0) + (ctrl ? 4 : 0)`.
/// The code is the decimal ASCII/Unicode value of the key.
///
/// Reference: xterm ctlseqs §`modifyOtherKeys`.
fn modify_other_keys_encoding(s8c1t: S8c1t, modifier: u8, code: u32) -> TerminalInputPayload {
    owned_sequence(
        Introducer::Csi,
        s8c1t,
        format_args!("27;{modifier};{code}~"),
    )
}

/// KKP codepoint for F13 (kitty function-key extended range).
///
/// F14–F35 have no legacy (SS3 / CSI-tilde) encoding; they only exist under
/// the Kitty Keyboard Protocol as `CSI <codepoint> u`.  Their codepoints are
/// `KKP_F13_CODEPOINT + (n - 13)`.
///
/// Reference: <https://sw.kovidgoyal.net/kitty/keyboard-protocol/#functional-key-definitions>
const KKP_F13_CODEPOINT: u32 = 57376;

/// KKP "modifier keys as keys" codepoints (flag 8,
/// `REPORT_ALL_KEYS_AS_ESCAPE_CODES` only).  These report a bare press of a
/// modifier key (e.g. tapping Left Shift by itself) as its own `CSI <code> u`
/// event.  Hyper/Meta codepoints (57445/57446/57451/57452) are intentionally
/// omitted — egui has no Hyper/Meta key variants to source them from.
///
/// Reference: <https://sw.kovidgoyal.net/kitty/keyboard-protocol/#functional-key-definitions>
const KKP_LEFT_SHIFT_CODEPOINT: u32 = 57441;
const KKP_LEFT_CONTROL_CODEPOINT: u32 = 57442;
const KKP_LEFT_ALT_CODEPOINT: u32 = 57443;
const KKP_LEFT_SUPER_CODEPOINT: u32 = 57444;
const KKP_RIGHT_SHIFT_CODEPOINT: u32 = 57447;
const KKP_RIGHT_CONTROL_CODEPOINT: u32 = 57448;
const KKP_RIGHT_ALT_CODEPOINT: u32 = 57449;
const KKP_RIGHT_SUPER_CODEPOINT: u32 = 57450;

/// KKP lock / system-key codepoints (`CSI <codepoint> u`, flag 8 only —
/// these are keys egui never delivers today). No legacy
/// encoding exists for any of these.
///
/// These are `pub` so the GUI crate's raw-key delivery wiring
/// (`TerminalInput::KittyFunctional`) can name them as
/// `freminal_terminal_emulator::input::KKP_*_CODEPOINT` rather than using
/// magic numbers.
///
/// Reference: <https://sw.kovidgoyal.net/kitty/keyboard-protocol/#functional-key-definitions>
pub const KKP_CAPS_LOCK_CODEPOINT: u32 = 57358;
pub const KKP_SCROLL_LOCK_CODEPOINT: u32 = 57359;
pub const KKP_NUM_LOCK_CODEPOINT: u32 = 57360;
pub const KKP_PRINT_SCREEN_CODEPOINT: u32 = 57361;
pub const KKP_PAUSE_CODEPOINT: u32 = 57362;
pub const KKP_MENU_CODEPOINT: u32 = 57363;

/// KKP keypad codepoints (`CSI <codepoint> u`).
///
/// Covers the keypad keys that have no legacy encoding: digits, operators,
/// Enter/Equal/Separator, and the keypad navigation cluster
/// (`KP_Left`..`KP_Begin`). `KP_Begin` here is the KKP-only numeric form
/// (`57427 u`); the alternate legacy `1 E` form is out of scope for this
/// variant.
///
/// Reference: <https://sw.kovidgoyal.net/kitty/keyboard-protocol/#functional-key-definitions>
pub const KKP_KP_0_CODEPOINT: u32 = 57399;
pub const KKP_KP_1_CODEPOINT: u32 = 57400;
pub const KKP_KP_2_CODEPOINT: u32 = 57401;
pub const KKP_KP_3_CODEPOINT: u32 = 57402;
pub const KKP_KP_4_CODEPOINT: u32 = 57403;
pub const KKP_KP_5_CODEPOINT: u32 = 57404;
pub const KKP_KP_6_CODEPOINT: u32 = 57405;
pub const KKP_KP_7_CODEPOINT: u32 = 57406;
pub const KKP_KP_8_CODEPOINT: u32 = 57407;
pub const KKP_KP_9_CODEPOINT: u32 = 57408;
pub const KKP_KP_DECIMAL_CODEPOINT: u32 = 57409;
pub const KKP_KP_DIVIDE_CODEPOINT: u32 = 57410;
pub const KKP_KP_MULTIPLY_CODEPOINT: u32 = 57411;
pub const KKP_KP_SUBTRACT_CODEPOINT: u32 = 57412;
pub const KKP_KP_ADD_CODEPOINT: u32 = 57413;
pub const KKP_KP_ENTER_CODEPOINT: u32 = 57414;
pub const KKP_KP_EQUAL_CODEPOINT: u32 = 57415;
pub const KKP_KP_SEPARATOR_CODEPOINT: u32 = 57416;
pub const KKP_KP_LEFT_CODEPOINT: u32 = 57417;
pub const KKP_KP_RIGHT_CODEPOINT: u32 = 57418;
pub const KKP_KP_UP_CODEPOINT: u32 = 57419;
pub const KKP_KP_DOWN_CODEPOINT: u32 = 57420;
pub const KKP_KP_PAGE_UP_CODEPOINT: u32 = 57421;
pub const KKP_KP_PAGE_DOWN_CODEPOINT: u32 = 57422;
pub const KKP_KP_HOME_CODEPOINT: u32 = 57423;
pub const KKP_KP_END_CODEPOINT: u32 = 57424;
pub const KKP_KP_INSERT_CODEPOINT: u32 = 57425;
pub const KKP_KP_DELETE_CODEPOINT: u32 = 57426;
pub const KKP_KP_BEGIN_CODEPOINT: u32 = 57427;

/// KKP media-key codepoints (`CSI <codepoint> u`). Names and values match the
/// upstream kitty functional-key table (`MEDIA_PLAY`..`MUTE_VOLUME`,
/// `57428`-`57440`) verbatim.
///
/// Reference: <https://sw.kovidgoyal.net/kitty/keyboard-protocol/#functional-key-definitions>
pub const KKP_MEDIA_PLAY_CODEPOINT: u32 = 57428;
pub const KKP_MEDIA_PAUSE_CODEPOINT: u32 = 57429;
pub const KKP_MEDIA_PLAY_PAUSE_CODEPOINT: u32 = 57430;
pub const KKP_MEDIA_REVERSE_CODEPOINT: u32 = 57431;
pub const KKP_MEDIA_STOP_CODEPOINT: u32 = 57432;
pub const KKP_MEDIA_FAST_FORWARD_CODEPOINT: u32 = 57433;
pub const KKP_MEDIA_REWIND_CODEPOINT: u32 = 57434;
pub const KKP_MEDIA_TRACK_NEXT_CODEPOINT: u32 = 57435;
pub const KKP_MEDIA_TRACK_PREVIOUS_CODEPOINT: u32 = 57436;
pub const KKP_MEDIA_RECORD_CODEPOINT: u32 = 57437;
pub const KKP_LOWER_VOLUME_CODEPOINT: u32 = 57438;
pub const KKP_RAISE_VOLUME_CODEPOINT: u32 = 57439;
pub const KKP_MUTE_VOLUME_CODEPOINT: u32 = 57440;

/// KKP ISO-level-shift codepoints (`CSI <codepoint> u`) for keyboards with
/// AltGr-style ISO level-3/level-5 shift keys.
///
/// Reference: <https://sw.kovidgoyal.net/kitty/keyboard-protocol/#functional-key-definitions>
pub const KKP_ISO_LEVEL3_SHIFT_CODEPOINT: u32 = 57453;
pub const KKP_ISO_LEVEL5_SHIFT_CODEPOINT: u32 = 57454;

/// US QWERTY shifted-key mapping for KKP flag 4.
///
/// Given a lowercase ASCII byte, returns the Unicode codepoint of the shifted
/// key on a US QWERTY layout. For letters, shifted is the uppercase form.
/// For digits and punctuation, returns the Shift symbol (e.g. `1` → `!`).
/// Returns `None` for bytes outside the printable ASCII range or that have
/// no distinct shifted form.
const fn us_qwerty_shifted(c: u8) -> Option<u32> {
    // `u8 -> u32` is guaranteed lossless by the type system. `u32::from` is
    // not yet const-stable (see rust-lang/rust#143874), so `as` is used here
    // per the workspace policy exception for trivially-lossless casts.
    match c {
        b'a'..=b'z' => Some((c - 32) as u32), // lowercase → uppercase
        b'1' => Some(b'!' as u32),
        b'2' => Some(b'@' as u32),
        b'3' => Some(b'#' as u32),
        b'4' => Some(b'$' as u32),
        b'5' => Some(b'%' as u32),
        b'6' => Some(b'^' as u32),
        b'7' => Some(b'&' as u32),
        b'8' => Some(b'*' as u32),
        b'9' => Some(b'(' as u32),
        b'0' => Some(b')' as u32),
        b'-' => Some(b'_' as u32),
        b'=' => Some(b'+' as u32),
        b'[' => Some(b'{' as u32),
        b']' => Some(b'}' as u32),
        b'\\' => Some(b'|' as u32),
        b';' => Some(b':' as u32),
        b'\'' => Some(b'"' as u32),
        b',' => Some(b'<' as u32),
        b'.' => Some(b'>' as u32),
        b'/' => Some(b'?' as u32),
        b'`' => Some(b'~' as u32),
        _ => None,
    }
}

/// Collect a text string as one input per character: an ASCII character as a
/// [`TerminalInput::Ascii`], any other as a [`TerminalInput::NonAscii`], so a
/// multi-byte character is never split across inputs.
#[must_use]
pub fn collect_text(text: &str) -> Cow<'static, [TerminalInput]> {
    text.chars()
        .map(TerminalInput::from_char)
        .collect::<Vec<_>>()
        .into()
}

/// Collect text typed with Alt held as one [`TerminalInput::AltText`].
///
/// The caller decides whether the Alt prefix applies (`?1036`, the platform's
/// Option setting); text that gets no prefix is collected with
/// [`collect_text`] instead. Empty text yields no input at all, so it can
/// never become a bare `ESC`.
#[must_use]
pub fn collect_alt_text(text: &str) -> Cow<'static, [TerminalInput]> {
    if text.is_empty() {
        return Cow::Borrowed(&[]);
    }
    vec![TerminalInput::AltText(text.into())].into()
}

/// Modifier key state for xterm-style modified key encoding.
///
/// When any modifier is set, special keys (arrows, Home/End, function keys,
/// Insert/Delete/PageUp/PageDown) produce the xterm `CSI 1 ; Nm <final>`
/// form where N encodes the modifier combination:
///
/// | N | Modifiers       |
/// |---|-----------------|
/// | 2 | Shift           |
/// | 3 | Alt             |
/// | 4 | Shift+Alt       |
/// | 5 | Ctrl            |
/// | 6 | Ctrl+Shift      |
/// | 7 | Ctrl+Alt        |
/// | 8 | Ctrl+Alt+Shift  |
///
/// The kitty keyboard protocol extends this to 8 bits (`super`, `hyper`,
/// `meta`, `caps_lock`, `num_lock`), for a maximum parameter value of 256.
// Requires 8 bool fields to model the 8-bit kitty modifier mask exactly;
// collapsing into flags/enum would add conversion boilerplate without benefit.
#[allow(clippy::struct_excessive_bools)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeyModifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    /// Super modifier (bit 8).
    pub super_key: bool,
    /// Hyper modifier (bit 16).
    pub hyper: bool,
    /// Meta modifier (bit 32).
    pub meta: bool,
    /// Caps Lock active (bit 64).
    pub caps_lock: bool,
    /// Num Lock active (bit 128).
    pub num_lock: bool,
}

impl KeyModifiers {
    /// No modifiers held.
    pub const NONE: Self = Self {
        shift: false,
        ctrl: false,
        alt: false,
        super_key: false,
        hyper: false,
        meta: false,
        caps_lock: false,
        num_lock: false,
    };

    /// Returns `true` when no modifier is held.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        !self.shift
            && !self.ctrl
            && !self.alt
            && !self.super_key
            && !self.hyper
            && !self.meta
            && !self.caps_lock
            && !self.num_lock
    }

    /// Compute the xterm / kitty modifier parameter (2–256), or `None` if no
    /// modifier is held.
    ///
    /// Encoding across 8 bits (each bit adds a power of two):
    ///
    /// ```text
    /// 1 + shift*1 + alt*2 + ctrl*4 + super_key*8
    ///   + hyper*16 + meta*32 + caps_lock*64 + num_lock*128
    /// ```
    ///
    /// The result is `u16` because the maximum value (all 8 bits set) is 256,
    /// which overflows `u8`. All arithmetic stays within `u16`.
    #[must_use]
    pub const fn modifier_param(self) -> Option<u16> {
        if self.is_empty() {
            return None;
        }
        let mut n: u16 = 1;
        if self.shift {
            n += 1;
        }
        if self.alt {
            n += 2;
        }
        if self.ctrl {
            n += 4;
        }
        if self.super_key {
            n += 8;
        }
        if self.hyper {
            n += 16;
        }
        if self.meta {
            n += 32;
        }
        if self.caps_lock {
            n += 64;
        }
        if self.num_lock {
            n += 128;
        }
        Some(n)
    }
}

/// The encoded byte payload produced by [`TerminalInput::to_payload`].
#[derive(Eq, PartialEq, Debug)]
pub enum TerminalInputPayload {
    Single(u8),
    Many(&'static [u8]),
    /// Variable-length payload for modified key sequences that cannot be
    /// represented as static byte slices.
    Owned(Vec<u8>),
}

/// A high-level terminal input event.
///
/// Each variant represents a key or key-combination that the user pressed.
/// Call [`TerminalInput::to_payload`] to obtain the byte sequence that should
/// be written to the PTY.
#[derive(Clone, Debug)]
pub enum TerminalInput {
    // Normal keypress
    Ascii(u8),
    /// A character outside ASCII, typed as text.
    ///
    /// Encoded whole: as its UTF-8 bytes in the legacy encoding, and as one
    /// key (`CSI codepoint u`) where the kitty keyboard protocol reports text
    /// as keys. Never as one key per UTF-8 byte.
    NonAscii(char),
    // Normal keypress with ctrl
    Ctrl(u8),
    /// Text typed with Alt held, where Alt acts as the prefix key.
    ///
    /// In the legacy encoding it is sent as `ESC` followed by the text, one
    /// `ESC` however many bytes the text has. While any kitty keyboard flag is
    /// active the prefix is not added: the text encodes exactly as the same
    /// characters typed without Alt, character by character, leaving Alt+text
    /// to the kitty encoding.
    ///
    /// Built where the event is read, from the Alt state and `?1036` at that
    /// point, never by rewriting bytes that were already encoded.
    AltText(Box<str>),
    Enter,
    LineFeed,
    Backspace,
    ArrowRight(KeyModifiers),
    ArrowLeft(KeyModifiers),
    ArrowUp(KeyModifiers),
    ArrowDown(KeyModifiers),
    Home(KeyModifiers),
    End(KeyModifiers),
    Delete(KeyModifiers),
    Insert(KeyModifiers),
    PageUp(KeyModifiers),
    PageDown(KeyModifiers),
    Tab,
    Escape,
    InFocus,
    LostFocus,
    // Function keys F1–F35 (F1–F12 have legacy encodings; F13–F35 are
    // KKP-only, see `to_payload_kkp`'s `FunctionKey` arm).
    FunctionKey(u8, KeyModifiers),
    // KKP "modifier keys as keys" (flag 8 only) — bare presses of a
    // modifier key reported as their own event. No legacy encoding exists.
    ShiftLeft(KeyModifiers),
    ShiftRight(KeyModifiers),
    ControlLeft(KeyModifiers),
    ControlRight(KeyModifiers),
    AltLeft(KeyModifiers),
    AltRight(KeyModifiers),
    SuperLeft(KeyModifiers),
    SuperRight(KeyModifiers),
    /// A kitty-keyboard functional key identified directly by its KKP
    /// codepoint (flag-gated `CSI <codepoint> u` form). Used for keys egui
    /// does not deliver (keypad operators/directional, media, ISO-level
    /// shifts, lock/print/pause/menu keys). The GUI computes the
    /// codepoint from the raw winit key; this variant just carries it to the
    /// encoder. No legacy (non-KKP) encoding exists for these.
    KittyFunctional {
        codepoint: u32,
        mods: KeyModifiers,
    },
}

impl TerminalInput {
    #[must_use]
    // Inherently large: exhaustive match over every `TerminalInput` variant mapping to escape
    // byte sequences. Splitting into sub-functions adds indirection without improving clarity.
    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    pub fn to_payload(
        &self,
        decckm_mode: Decckm,
        modify_other_keys: u8,
        application_escape_key: ApplicationEscapeKey,
        backarrow_sends_bs: Decbkm,
        line_feed_mode: Lnm,
        kitty_keyboard_flags: u32,
        s8c1t: S8c1t,
        meta: &KeyEventMeta,
    ) -> TerminalInputPayload {
        // KKP encoding is only activated when the flags that actually change
        // key encoding are set: DISAMBIGUATE (bit 0 = 1) or REPORT_ALL (bit
        // 3 = 8).  Flags 2/4/16 add metadata fields to sequences that are
        // already being generated but do not change base encoding — so when
        // only those flags are set the legacy path is used.
        if kitty_keyboard_flags & (1 | 8) != 0 {
            return self.to_payload_kkp(
                kitty_keyboard_flags,
                decckm_mode,
                backarrow_sends_bs,
                line_feed_mode,
                s8c1t,
                meta,
            );
        }

        match self {
            Self::Ascii(c) => TerminalInputPayload::Single(*c),
            Self::NonAscii(ch) => TerminalInputPayload::Owned(ch.to_string().into_bytes()),
            Self::AltText(text) => {
                let mut bytes = Vec::with_capacity(text.len() + 1);
                if kitty_keyboard_flags == 0 {
                    bytes.push(0x1b);
                }
                bytes.extend_from_slice(text.as_bytes());
                TerminalInputPayload::Owned(bytes)
            }
            Self::Ctrl(c) => {
                // modifyOtherKeys level 2: encode Ctrl+key as
                // `CSI 27 ; modifier ; code ~` so tmux and programs
                // that request extended keys can distinguish all
                // Ctrl combinations unambiguously.
                //
                // Level 0/1: send legacy C0 control codes (letter & 0x1F).
                //
                // WezTerm sends the CSI 27;5;code~ form at level 2 — we
                // match that behavior.  tmux handles this format correctly
                // for its prefix key and all Ctrl shortcuts.
                if modify_other_keys >= 2 {
                    let code = u32::from(c.to_ascii_lowercase());
                    // Ctrl modifier param = 5 (1 + 4)
                    modify_other_keys_encoding(s8c1t, 5, code)
                } else {
                    TerminalInputPayload::Single(char_to_ctrl_code(*c))
                }
            }
            // When LNM (Line Feed / New Line Mode, CSI 20 h) is set, pressing
            // Enter must send CR+LF (0x0D 0x0A).  When LNM is reset (the
            // default), Enter sends bare CR (0x0D).
            //
            // Reference: VT100 User Guide §3.3.1 — "When the new line mode is
            // set, it causes the RETURN key to transmit both a carriage return
            // and a line feed."  vttest's `tst_NLM` in `reports.c` verifies
            // this: with LNM set, RETURN must produce `\015\012`.
            //
            // Interactive shells handle `\n` fine because the POSIX tty layer
            // translates CR→NL on input (ICRNL), so sending CR is correct for
            // both TUI programs and shells.
            Self::Enter => {
                if line_feed_mode == Lnm::NewLine {
                    TerminalInputPayload::Many(b"\x0d\x0a")
                } else {
                    TerminalInputPayload::Single(char_to_ctrl_code(b'm'))
                }
            }
            Self::LineFeed => TerminalInputPayload::Single(b'\n'),
            // DECBKM (?67): set → BS (0x08), reset → DEL (0x7F).
            Self::Backspace => {
                if backarrow_sends_bs == Decbkm::BackarrowSendsBs {
                    TerminalInputPayload::Single(char_to_ctrl_code(b'H'))
                } else {
                    TerminalInputPayload::Single(0x7F)
                }
            }
            Self::Escape => {
                // Mode 7727 (Application Escape Key): send CSI 27 ; 1 ; 27 ~
                // instead of bare ESC so tmux can instantly distinguish the
                // Escape key from the start of an escape sequence.
                if application_escape_key == ApplicationEscapeKey::Set {
                    owned_sequence(Introducer::Csi, s8c1t, format_args!("27;1;27~"))
                } else {
                    TerminalInputPayload::Single(0x1b)
                }
            }
            // https://vt100.net/docs/vt100-ug/chapter3.html
            // Table 3-6
            //
            // When modifiers are held, always use CSI form (not SS3) even in
            // DECCKM mode — xterm convention.
            Self::ArrowRight(mods) => match mods.modifier_param() {
                Some(m) => modified_csi_final(s8c1t, m, b'C'),
                None if decckm_mode == Decckm::Application => static_sequence!(ss3, s8c1t, "C"),
                None => static_sequence!(csi, s8c1t, "C"),
            },
            Self::ArrowLeft(mods) => match mods.modifier_param() {
                Some(m) => modified_csi_final(s8c1t, m, b'D'),
                None if decckm_mode == Decckm::Application => static_sequence!(ss3, s8c1t, "D"),
                None => static_sequence!(csi, s8c1t, "D"),
            },
            Self::ArrowUp(mods) => match mods.modifier_param() {
                Some(m) => modified_csi_final(s8c1t, m, b'A'),
                None if decckm_mode == Decckm::Application => static_sequence!(ss3, s8c1t, "A"),
                None => static_sequence!(csi, s8c1t, "A"),
            },
            Self::ArrowDown(mods) => match mods.modifier_param() {
                Some(m) => modified_csi_final(s8c1t, m, b'B'),
                None if decckm_mode == Decckm::Application => static_sequence!(ss3, s8c1t, "B"),
                None => static_sequence!(csi, s8c1t, "B"),
            },
            Self::Home(mods) => match mods.modifier_param() {
                Some(m) => modified_csi_final(s8c1t, m, b'H'),
                None if decckm_mode == Decckm::Application => static_sequence!(ss3, s8c1t, "H"),
                None => static_sequence!(csi, s8c1t, "H"),
            },
            Self::End(mods) => match mods.modifier_param() {
                Some(m) => modified_csi_final(s8c1t, m, b'F'),
                None if decckm_mode == Decckm::Application => static_sequence!(ss3, s8c1t, "F"),
                None => static_sequence!(csi, s8c1t, "F"),
            },
            Self::Tab => TerminalInputPayload::Single(char_to_ctrl_code(b'i')),
            // Why \e[3~? It seems like we are emulating the vt510. Other terminals do it, so we
            // can too
            // https://web.archive.org/web/20160304024035/http://www.vt100.net/docs/vt510-rm/chapter8
            // https://en.wikipedia.org/wiki/Delete_character
            Self::Delete(mods) => mods.modifier_param().map_or_else(
                || static_sequence!(csi, s8c1t, "3~"),
                |m| modified_csi_tilde(s8c1t, 3, m),
            ),
            Self::Insert(mods) => mods.modifier_param().map_or_else(
                || static_sequence!(csi, s8c1t, "2~"),
                |m| modified_csi_tilde(s8c1t, 2, m),
            ),
            Self::PageUp(mods) => mods.modifier_param().map_or_else(
                || static_sequence!(csi, s8c1t, "5~"),
                |m| modified_csi_tilde(s8c1t, 5, m),
            ),
            Self::PageDown(mods) => mods.modifier_param().map_or_else(
                || static_sequence!(csi, s8c1t, "6~"),
                |m| modified_csi_tilde(s8c1t, 6, m),
            ),
            Self::LostFocus => static_sequence!(csi, s8c1t, "O"),
            Self::InFocus => static_sequence!(csi, s8c1t, "I"),
            // https://invisible-island.net/xterm/ctlseqs/ctlseqs.html#h2-PC-Style-Function-Keys
            //
            // F1–F4 use SS3 form without modifiers, CSI form with modifiers.
            // F5–F12 use CSI tilde form, with modifier inserted before `~`.
            Self::FunctionKey(n, mods) => {
                let mod_param = mods.modifier_param();
                match (n, mod_param) {
                    // F1–F4 with modifiers: CSI 1;Nm P/Q/R/S
                    (1, Some(m)) => modified_csi_final(s8c1t, m, b'P'),
                    (2, Some(m)) => modified_csi_final(s8c1t, m, b'Q'),
                    (3, Some(m)) => modified_csi_final(s8c1t, m, b'R'),
                    (4, Some(m)) => modified_csi_final(s8c1t, m, b'S'),
                    // F1–F4 without modifiers: SS3 P/Q/R/S
                    (1, None) => static_sequence!(ss3, s8c1t, "P"),
                    (2, None) => static_sequence!(ss3, s8c1t, "Q"),
                    (3, None) => static_sequence!(ss3, s8c1t, "R"),
                    (4, None) => static_sequence!(ss3, s8c1t, "S"),
                    // F5–F12 with modifiers: CSI code;Nm ~
                    (5, Some(m)) => modified_csi_tilde(s8c1t, 15, m),
                    (6, Some(m)) => modified_csi_tilde(s8c1t, 17, m),
                    (7, Some(m)) => modified_csi_tilde(s8c1t, 18, m),
                    (8, Some(m)) => modified_csi_tilde(s8c1t, 19, m),
                    (9, Some(m)) => modified_csi_tilde(s8c1t, 20, m),
                    (10, Some(m)) => modified_csi_tilde(s8c1t, 21, m),
                    (11, Some(m)) => modified_csi_tilde(s8c1t, 23, m),
                    (12, Some(m)) => modified_csi_tilde(s8c1t, 24, m),
                    // F5–F12 without modifiers
                    (5, None) => static_sequence!(csi, s8c1t, "15~"),
                    (6, None) => static_sequence!(csi, s8c1t, "17~"),
                    (7, None) => static_sequence!(csi, s8c1t, "18~"),
                    (8, None) => static_sequence!(csi, s8c1t, "19~"),
                    (9, None) => static_sequence!(csi, s8c1t, "20~"),
                    (10, None) => static_sequence!(csi, s8c1t, "21~"),
                    (11, None) => static_sequence!(csi, s8c1t, "23~"),
                    (12, None) => static_sequence!(csi, s8c1t, "24~"),
                    // F13–F35 and any out-of-range value: no legacy encoding
                    // exists for F13–F35 (KKP-only, see `to_payload_kkp`),
                    // so both fall through to the same empty fallback.
                    _ => {
                        warn!("Unhandled function key: F{n}");
                        TerminalInputPayload::Many(b"")
                    }
                }
            }
            // KKP "modifier keys as keys" (flag 8) have no legacy encoding —
            // a bare press of a modifier key produces no bytes outside KKP.
            // KKP-only functional keys (keypad operators/directional, media,
            // ISO-level shifts, lock/print/pause/menu — `KittyFunctional`)
            // likewise have no legacy encoding — no bytes are produced
            // outside the KKP path.
            Self::ShiftLeft(_)
            | Self::ShiftRight(_)
            | Self::ControlLeft(_)
            | Self::ControlRight(_)
            | Self::AltLeft(_)
            | Self::AltRight(_)
            | Self::SuperLeft(_)
            | Self::SuperRight(_)
            | Self::KittyFunctional { .. } => TerminalInputPayload::Many(b""),
        }
    }

    /// The input for one typed text character: [`Self::Ascii`] for an ASCII
    /// character, [`Self::NonAscii`] for any other.
    fn from_char(ch: char) -> Self {
        match u8::try_from(ch) {
            Ok(byte) if byte.is_ascii() => Self::Ascii(byte),
            _ => Self::NonAscii(ch),
        }
    }

    /// Build a CSI u KKP sequence with optional metadata fields.
    ///
    /// Full KKP CSI u format:
    /// ```text
    /// CSI codepoint[:shifted[:base]] ; modifiers[:event_type] [; text_codepoints] u
    /// ```
    ///
    /// Trailing default fields and sub-fields are omitted.
    fn build_csi_u(
        s8c1t: S8c1t,
        codepoint: u32,
        modifier_param: Option<u16>,
        flags: u32,
        meta: &KeyEventMeta,
    ) -> TerminalInputPayload {
        let report_event = flags & 2 != 0;
        let report_alt = flags & 4 != 0;
        let report_text = flags & 16 != 0;

        let event_code = if report_event {
            meta.event_type.kkp_code()
        } else {
            None
        };

        // Build the codepoint field: `codepoint[:shifted[:base]]`
        let codepoint_field = if report_alt {
            // Only ASCII codepoints have meaningful shifted forms in US QWERTY,
            // and the protocol reports the shifted key only when Shift is among
            // the modifiers (the parameter is `1 + modifier bits`, Shift is
            // bit 0).
            // The `u8::try_from` is guaranteed to succeed under `codepoint <= 127`;
            // the `ok()` + `and_then` pattern avoids any `unwrap`/`expect` in
            // production code per the workspace policy.
            let shift_held = modifier_param.is_some_and(|m| m.saturating_sub(1) & 1 != 0);
            let shifted = if shift_held && codepoint <= 127 {
                u8::try_from(codepoint).ok().and_then(us_qwerty_shifted)
            } else {
                None
            };
            let base = codepoint; // US QWERTY assumption
            match shifted {
                Some(s) if s != codepoint => format!("{codepoint}:{s}:{base}"),
                _ => codepoint.to_string(),
            }
        } else {
            codepoint.to_string()
        };

        // Build the text field (flag 16): colon-separated codepoints
        let text_field = if report_text {
            meta.associated_text.as_ref().and_then(|t| {
                if t.is_empty() {
                    None
                } else {
                    let cps: Vec<String> = t.chars().map(|ch| u32::from(ch).to_string()).collect();
                    Some(cps.join(":"))
                }
            })
        } else {
            None
        };

        // Build the modifier field: `modifiers[:event_type]`
        let has_modifier = modifier_param.is_some();
        let has_event = event_code.is_some();
        let has_text = text_field.is_some();

        // Assemble: need modifier param if we have event_type or text_field
        // (to avoid ambiguous omission of the second param).
        let needs_mod = has_modifier || has_event || has_text;

        let mut seq = codepoint_field;

        if needs_mod {
            let mod_val = modifier_param.unwrap_or(1); // 1 = no modifiers
            seq.push(';');
            seq.push_str(&mod_val.to_string());
            if let Some(et) = event_code {
                seq.push(':');
                seq.push_str(&et.to_string());
            }
        }

        if let Some(ref tf) = text_field {
            // `needs_mod` is always true when `text_field` is present (since
            // `has_text` feeds into `needs_mod`), so the modifier parameter
            // has already been written above.
            seq.push(';');
            seq.push_str(tf);
        }

        seq.push('u');
        TerminalInputPayload::Owned(Introducer::Csi.frame(s8c1t, seq.as_bytes()))
    }

    /// Kitty Keyboard Protocol encoding path.
    ///
    /// Called when `DISAMBIGUATE` (bit 0) or `REPORT_ALL` (bit 3) is set in the
    /// active KKP flags.  Functional keys (arrows, Home/End, F-keys,
    /// Insert/Delete/PageUp/PageDown) retain their legacy encoding — only the
    /// modifier bitmask formula is shared (and it already matches KKP's
    /// `1 + shift + alt*2 + ctrl*4` convention).
    ///
    /// Text keys and certain C0-origin keys (Escape, Enter, Tab, Backspace)
    /// are re-encoded according to the active flag bits.
    ///
    /// Currently implemented flags:
    /// - Flag 1 (`DISAMBIGUATE_ESCAPE_CODES`): Ctrl+letter → `CSI code;5u`,
    ///   Escape → `CSI 27u`.  Enter/Tab/Backspace remain legacy.
    /// - Flag 8 (`REPORT_ALL_KEYS_AS_ESCAPE_CODES`): Every key as CSI u,
    ///   including Enter → `CSI 13u`, Tab → `CSI 9u`, Backspace → `CSI 127u`,
    ///   plain ASCII → `CSI codepoint u`.
    ///
    /// Flags 2, 4, 16 append metadata to CSI u sequences when the base encoding
    /// is already CSI u (i.e. when flag 1 or 8 activates the KKP path):
    ///
    /// - Flag 2 (report event types): appends `:event-type` to the modifier
    ///   parameter.
    /// - Flag 4 (alternate keys): appends `:shifted-key:base-layout-key` to the
    ///   codepoint field, only when Shift is among the modifiers. Best-effort
    ///   US QWERTY only.
    /// - Flag 16 (associated text): appends `;text-as-codepoints` as a third
    ///   parameter.
    // The KKP encoding path is inherently large: it must cover every variant
    // for a complete implementation.
    #[allow(clippy::too_many_lines, clippy::too_many_arguments)]
    fn to_payload_kkp(
        &self,
        flags: u32,
        decckm_mode: Decckm,
        backarrow_sends_bs: Decbkm,
        line_feed_mode: Lnm,
        s8c1t: S8c1t,
        meta: &KeyEventMeta,
    ) -> TerminalInputPayload {
        let report_all = flags & 8 != 0;
        let disambiguate = flags & 1 != 0;
        let report_event = flags & 2 != 0;

        // Functional keys (arrows, Home/End, Insert/Delete, PageUp/PageDown,
        // F-keys) keep their legacy encoding for *press* events, which carry
        // no event-type field.  But when `REPORT_EVENT_TYPES` (flag 2) is
        // active, a *repeat* or *release* must instead use the CSI form with
        // an explicit `:<event-type>` sub-field — a bare legacy sequence
        // (e.g. `ESC O B`) would be read by the application as a fresh press,
        // duplicating the key (the "arrow moves twice in nvim" bug).
        //
        // `Some(event_code)` => emit the event-aware CSI form; `None` =>
        // legacy press encoding.  Per the Kitty spec, when no modifier is
        // present the modifier field is still the literal `1`.
        let functional_event_code: Option<u8> = if report_event {
            meta.event_type.kkp_code()
        } else {
            None
        };

        match self {
            // ── Plain ASCII ─────────────────────────────────────────────
            Self::Ascii(c) => {
                if report_all {
                    // Flag 8: every printable key as CSI u.
                    // Uppercase letters are sent as the lowercase codepoint
                    // with Shift modifier.
                    if c.is_ascii_uppercase() {
                        let lower = u32::from(c.to_ascii_lowercase());
                        Self::build_csi_u(s8c1t, lower, Some(2), flags, meta)
                    } else {
                        let code = u32::from(*c);
                        Self::build_csi_u(s8c1t, code, None, flags, meta)
                    }
                } else if meta.event_type != KeyEventType::Press {
                    // Flag 2 without flag 8: plain ASCII normally uses legacy
                    // encoding, but release/repeat events MUST use CSI u so
                    // the event-type suffix can be included.  Sending a raw
                    // byte for a release would duplicate the key press.
                    if c.is_ascii_uppercase() {
                        let lower = u32::from(c.to_ascii_lowercase());
                        Self::build_csi_u(s8c1t, lower, Some(2), flags, meta)
                    } else {
                        let code = u32::from(*c);
                        Self::build_csi_u(s8c1t, code, None, flags, meta)
                    }
                } else {
                    // Flags 1/2/4/16 alone don't affect plain ASCII presses.
                    TerminalInputPayload::Single(*c)
                }
            }

            // ── Non-ASCII text ──────────────────────────────────────────
            //
            // A key when the protocol reports text as keys (flag 8) or this
            // is a release/repeat, which must not be sent as text (it would
            // be typed twice); otherwise the character as typed.
            Self::NonAscii(ch) => {
                if report_all || meta.event_type != KeyEventType::Press {
                    // A letter with a single-character lowercase form is
                    // reported as that lowercase codepoint with Shift, as for
                    // ASCII uppercase.
                    let mut lower = ch.to_lowercase();
                    let (code, modifier) = match (lower.next(), lower.next()) {
                        (Some(l), None) if l != *ch => (l, Some(2)),
                        _ => (*ch, None),
                    };
                    Self::build_csi_u(s8c1t, u32::from(code), modifier, flags, meta)
                } else {
                    TerminalInputPayload::Owned(ch.to_string().into_bytes())
                }
            }

            // ── Alt+text ────────────────────────────────────────────────
            //
            // No Alt prefix under KKP: the text encodes as the bytes typed
            // without Alt would, which is what it did before `AltText` existed.
            //
            // The text is encoded per character, as the same characters typed
            // without Alt would be (see `NonAscii`), never per UTF-8 byte.
            Self::AltText(text) => {
                let mut bytes = Vec::with_capacity(text.len());
                for ch in text.chars() {
                    let payload = Self::from_char(ch).to_payload_kkp(
                        flags,
                        decckm_mode,
                        backarrow_sends_bs,
                        line_feed_mode,
                        s8c1t,
                        meta,
                    );
                    match payload {
                        TerminalInputPayload::Single(b) => bytes.push(b),
                        TerminalInputPayload::Many(bs) => bytes.extend_from_slice(bs),
                        TerminalInputPayload::Owned(bs) => bytes.extend_from_slice(&bs),
                    }
                }
                TerminalInputPayload::Owned(bytes)
            }

            // ── Ctrl+letter ─────────────────────────────────────────────
            Self::Ctrl(c) => {
                if disambiguate || report_all {
                    // KKP: Ctrl+letter → CSI lowercase_code ; 5 u
                    let code = u32::from(c.to_ascii_lowercase());
                    Self::build_csi_u(s8c1t, code, Some(5), flags, meta)
                } else {
                    // Flags 2/4/16 alone: legacy C0 encoding.
                    TerminalInputPayload::Single(char_to_ctrl_code(*c))
                }
            }

            // ── Enter ───────────────────────────────────────────────────
            Self::Enter => {
                if report_all || meta.event_type != KeyEventType::Press {
                    // Flag 8, or release/repeat: use CSI u so event type is
                    // included and legacy bytes aren't duplicated on release.
                    Self::build_csi_u(s8c1t, 13, None, flags, meta)
                } else {
                    // Flag 1 exception: Enter press still sends legacy bytes.
                    if line_feed_mode == Lnm::NewLine {
                        TerminalInputPayload::Many(b"\x0d\x0a")
                    } else {
                        TerminalInputPayload::Single(char_to_ctrl_code(b'm'))
                    }
                }
            }

            // ── LineFeed ────────────────────────────────────────────────
            Self::LineFeed => TerminalInputPayload::Single(b'\n'),

            // ── Backspace ───────────────────────────────────────────────
            Self::Backspace => {
                if report_all || meta.event_type != KeyEventType::Press {
                    // Flag 8, or release/repeat: use CSI u so event type is
                    // included and legacy bytes aren't duplicated on release.
                    Self::build_csi_u(s8c1t, 127, None, flags, meta)
                } else {
                    // Flag 1 exception: Backspace press still sends legacy bytes.
                    if backarrow_sends_bs == Decbkm::BackarrowSendsBs {
                        TerminalInputPayload::Single(char_to_ctrl_code(b'H'))
                    } else {
                        TerminalInputPayload::Single(0x7F)
                    }
                }
            }

            // ── Tab ─────────────────────────────────────────────────────
            Self::Tab => {
                if report_all || meta.event_type != KeyEventType::Press {
                    // Flag 8, or release/repeat: use CSI u so event type is
                    // included and legacy bytes aren't duplicated on release.
                    Self::build_csi_u(s8c1t, 9, None, flags, meta)
                } else {
                    // Flag 1 exception: Tab press still sends legacy byte.
                    TerminalInputPayload::Single(char_to_ctrl_code(b'i'))
                }
            }

            // ── Escape ──────────────────────────────────────────────────
            Self::Escape => {
                if disambiguate || report_all {
                    // KKP: Escape is disambiguated as CSI 27 u.
                    Self::build_csi_u(s8c1t, 27, None, flags, meta)
                } else {
                    // Flags 2/4/16 alone: legacy bare ESC byte.
                    TerminalInputPayload::Single(b'\x1b')
                }
            }

            // ── Functional keys ─────────────────────────────────────────
            //
            // Arrow keys, Home, End, F-keys, Insert, Delete, PageUp,
            // PageDown keep their legacy xterm encoding for *press* events:
            // the modifier-parameter formula (1 + shift + alt*2 + ctrl*4) is
            // identical between xterm and KKP, so presses need no change.
            //
            // For *repeat* / *release* events under `REPORT_EVENT_TYPES`
            // (flag 2), `functional_event_code` is `Some(ev)` and the key is
            // re-encoded as the CSI form carrying `:<event-type>` — a bare
            // legacy sequence has no way to express the event type and the
            // application would treat it as a fresh press, duplicating the
            // key.
            Self::ArrowRight(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_final_event(s8c1t, m.unwrap_or(1), ev, b'C'),
                (None, Some(m)) => modified_csi_final(s8c1t, m, b'C'),
                (None, None) if decckm_mode == Decckm::Application => {
                    static_sequence!(ss3, s8c1t, "C")
                }
                (None, None) => static_sequence!(csi, s8c1t, "C"),
            },
            Self::ArrowLeft(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_final_event(s8c1t, m.unwrap_or(1), ev, b'D'),
                (None, Some(m)) => modified_csi_final(s8c1t, m, b'D'),
                (None, None) if decckm_mode == Decckm::Application => {
                    static_sequence!(ss3, s8c1t, "D")
                }
                (None, None) => static_sequence!(csi, s8c1t, "D"),
            },
            Self::ArrowUp(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_final_event(s8c1t, m.unwrap_or(1), ev, b'A'),
                (None, Some(m)) => modified_csi_final(s8c1t, m, b'A'),
                (None, None) if decckm_mode == Decckm::Application => {
                    static_sequence!(ss3, s8c1t, "A")
                }
                (None, None) => static_sequence!(csi, s8c1t, "A"),
            },
            Self::ArrowDown(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_final_event(s8c1t, m.unwrap_or(1), ev, b'B'),
                (None, Some(m)) => modified_csi_final(s8c1t, m, b'B'),
                (None, None) if decckm_mode == Decckm::Application => {
                    static_sequence!(ss3, s8c1t, "B")
                }
                (None, None) => static_sequence!(csi, s8c1t, "B"),
            },
            Self::Home(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_final_event(s8c1t, m.unwrap_or(1), ev, b'H'),
                (None, Some(m)) => modified_csi_final(s8c1t, m, b'H'),
                (None, None) if decckm_mode == Decckm::Application => {
                    static_sequence!(ss3, s8c1t, "H")
                }
                (None, None) => static_sequence!(csi, s8c1t, "H"),
            },
            Self::End(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_final_event(s8c1t, m.unwrap_or(1), ev, b'F'),
                (None, Some(m)) => modified_csi_final(s8c1t, m, b'F'),
                (None, None) if decckm_mode == Decckm::Application => {
                    static_sequence!(ss3, s8c1t, "F")
                }
                (None, None) => static_sequence!(csi, s8c1t, "F"),
            },
            Self::Delete(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_tilde_event(s8c1t, 3, m.unwrap_or(1), ev),
                (None, Some(m)) => modified_csi_tilde(s8c1t, 3, m),
                (None, None) => static_sequence!(csi, s8c1t, "3~"),
            },
            Self::Insert(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_tilde_event(s8c1t, 2, m.unwrap_or(1), ev),
                (None, Some(m)) => modified_csi_tilde(s8c1t, 2, m),
                (None, None) => static_sequence!(csi, s8c1t, "2~"),
            },
            Self::PageUp(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_tilde_event(s8c1t, 5, m.unwrap_or(1), ev),
                (None, Some(m)) => modified_csi_tilde(s8c1t, 5, m),
                (None, None) => static_sequence!(csi, s8c1t, "5~"),
            },
            Self::PageDown(mods) => match (functional_event_code, mods.modifier_param()) {
                (Some(ev), m) => kkp_csi_tilde_event(s8c1t, 6, m.unwrap_or(1), ev),
                (None, Some(m)) => modified_csi_tilde(s8c1t, 6, m),
                (None, None) => static_sequence!(csi, s8c1t, "6~"),
            },
            Self::LostFocus => static_sequence!(csi, s8c1t, "O"),
            Self::InFocus => static_sequence!(csi, s8c1t, "I"),
            Self::FunctionKey(n, mods) => {
                let mod_param = mods.modifier_param();
                // F1, F2, F4 use the CSI-final form (P/Q/S); F5–F12 use the
                // CSI-tilde form.  Under `REPORT_EVENT_TYPES`, repeats and
                // releases must carry the `:<event-type>` sub-field instead of
                // the bare legacy sequence (see the arrow-key arms above).
                //
                // F3 is a deliberate exception: under KKP it uses the tilde
                // form (`CSI 13 ~`), NOT the legacy SS3/CSI-R form, because
                // `CSI R` collides with the Cursor Position Report (CPR)
                // response — see `f_tilde(13, ...)` below.
                let f_final = |b: u8| match (functional_event_code, mod_param) {
                    (Some(ev), m) => kkp_csi_final_event(s8c1t, m.unwrap_or(1), ev, b),
                    (None, Some(m)) => modified_csi_final(s8c1t, m, b),
                    (None, None) => match b {
                        b'P' => static_sequence!(ss3, s8c1t, "P"),
                        b'Q' => static_sequence!(ss3, s8c1t, "Q"),
                        _ => static_sequence!(ss3, s8c1t, "S"),
                    },
                };
                let f_tilde = |code: u8, legacy: fn(S8c1t) -> TerminalInputPayload| match (
                    functional_event_code,
                    mod_param,
                ) {
                    (Some(ev), m) => kkp_csi_tilde_event(s8c1t, code, m.unwrap_or(1), ev),
                    (None, Some(m)) => modified_csi_tilde(s8c1t, code, m),
                    (None, None) => legacy(s8c1t),
                };
                match n {
                    1 => f_final(b'P'),
                    2 => f_final(b'Q'),
                    3 => f_tilde(13, |mode| static_sequence!(csi, mode, "13~")),
                    4 => f_final(b'S'),
                    5 => f_tilde(15, |mode| static_sequence!(csi, mode, "15~")),
                    6 => f_tilde(17, |mode| static_sequence!(csi, mode, "17~")),
                    7 => f_tilde(18, |mode| static_sequence!(csi, mode, "18~")),
                    8 => f_tilde(19, |mode| static_sequence!(csi, mode, "19~")),
                    9 => f_tilde(20, |mode| static_sequence!(csi, mode, "20~")),
                    10 => f_tilde(21, |mode| static_sequence!(csi, mode, "21~")),
                    11 => f_tilde(23, |mode| static_sequence!(csi, mode, "23~")),
                    12 => f_tilde(24, |mode| static_sequence!(csi, mode, "24~")),
                    // F13–F35: KKP-only, no legacy/functional-event form —
                    // always plain `CSI <codepoint> u` (event type, if any,
                    // is embedded by `build_csi_u` itself via `flags`/`meta`).
                    13..=35 => {
                        let codepoint = KKP_F13_CODEPOINT + u32::from(*n - 13);
                        Self::build_csi_u(s8c1t, codepoint, mod_param, flags, meta)
                    }
                    _ => {
                        warn!("Unhandled function key: F{n}");
                        TerminalInputPayload::Many(b"")
                    }
                }
            }
            // ── KKP "modifier keys as keys" (flag 8 only) ────────────────
            //
            // Kitty reports a bare press of a modifier key (e.g. tapping
            // Left Shift by itself, with no other key) as its own CSI u
            // event, but ONLY when REPORT_ALL (flag 8) is active — flag 1
            // (disambiguate) alone does not enable this. There is no legacy
            // encoding: outside flag 8 these produce no bytes.
            Self::ShiftLeft(mods) => {
                if report_all {
                    Self::build_csi_u(
                        s8c1t,
                        KKP_LEFT_SHIFT_CODEPOINT,
                        mods.modifier_param(),
                        flags,
                        meta,
                    )
                } else {
                    TerminalInputPayload::Many(b"")
                }
            }
            Self::ShiftRight(mods) => {
                if report_all {
                    Self::build_csi_u(
                        s8c1t,
                        KKP_RIGHT_SHIFT_CODEPOINT,
                        mods.modifier_param(),
                        flags,
                        meta,
                    )
                } else {
                    TerminalInputPayload::Many(b"")
                }
            }
            Self::ControlLeft(mods) => {
                if report_all {
                    Self::build_csi_u(
                        s8c1t,
                        KKP_LEFT_CONTROL_CODEPOINT,
                        mods.modifier_param(),
                        flags,
                        meta,
                    )
                } else {
                    TerminalInputPayload::Many(b"")
                }
            }
            Self::ControlRight(mods) => {
                if report_all {
                    Self::build_csi_u(
                        s8c1t,
                        KKP_RIGHT_CONTROL_CODEPOINT,
                        mods.modifier_param(),
                        flags,
                        meta,
                    )
                } else {
                    TerminalInputPayload::Many(b"")
                }
            }
            Self::AltLeft(mods) => {
                if report_all {
                    Self::build_csi_u(
                        s8c1t,
                        KKP_LEFT_ALT_CODEPOINT,
                        mods.modifier_param(),
                        flags,
                        meta,
                    )
                } else {
                    TerminalInputPayload::Many(b"")
                }
            }
            Self::AltRight(mods) => {
                if report_all {
                    Self::build_csi_u(
                        s8c1t,
                        KKP_RIGHT_ALT_CODEPOINT,
                        mods.modifier_param(),
                        flags,
                        meta,
                    )
                } else {
                    TerminalInputPayload::Many(b"")
                }
            }
            Self::SuperLeft(mods) => {
                if report_all {
                    Self::build_csi_u(
                        s8c1t,
                        KKP_LEFT_SUPER_CODEPOINT,
                        mods.modifier_param(),
                        flags,
                        meta,
                    )
                } else {
                    TerminalInputPayload::Many(b"")
                }
            }
            Self::SuperRight(mods) => {
                if report_all {
                    Self::build_csi_u(
                        s8c1t,
                        KKP_RIGHT_SUPER_CODEPOINT,
                        mods.modifier_param(),
                        flags,
                        meta,
                    )
                } else {
                    TerminalInputPayload::Many(b"")
                }
            }
            // ── KKP-only functional keys ─────────────────────────────────
            //
            // Keypad operators/directional, media, ISO-level shifts, and
            // lock/print/pause/menu keys have no legacy or functional-event
            // encoding — always plain `CSI <codepoint> u` (event type, if
            // any, is embedded by `build_csi_u` itself via `flags`/`meta`),
            // mirroring the F13–F35 arm above.
            Self::KittyFunctional { codepoint, mods } => {
                Self::build_csi_u(s8c1t, *codepoint, mods.modifier_param(), flags, meta)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decbkm::Decbkm, decckm::Decckm, lnm::Lnm,
        s8c1t::S8c1t,
    };

    /// Convenience: call `to_payload` with all-default modes and zero KKP flags.
    fn to_payload_defaults(input: &TerminalInput) -> TerminalInputPayload {
        input.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        )
    }

    /// Convenience: call `to_payload` forcing the KKP path with given flags.
    fn to_payload_kkp(input: &TerminalInput, flags: u32) -> TerminalInputPayload {
        input.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            flags,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        )
    }

    /// Convenience: call `to_payload` forcing the KKP path with given flags
    /// and an explicit key-event type (press / repeat / release).
    fn to_payload_kkp_event(
        input: &TerminalInput,
        flags: u32,
        event_type: KeyEventType,
    ) -> TerminalInputPayload {
        let meta = KeyEventMeta {
            event_type,
            associated_text: None,
        };
        input.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            flags,
            S8c1t::SevenBit,
            &meta,
        )
    }

    // ── AltText ─────────────────────────────────────────────────────────────

    fn alt_text(text: &str) -> TerminalInput {
        TerminalInput::AltText(text.into())
    }

    #[test]
    fn alt_text_legacy_is_one_escape_then_the_text() {
        assert_eq!(
            to_payload_defaults(&alt_text("b")),
            TerminalInputPayload::Owned(b"\x1bb".to_vec())
        );
        assert_eq!(
            to_payload_defaults(&alt_text("\u{e9}\u{1f600}")),
            TerminalInputPayload::Owned("\u{1b}\u{e9}\u{1f600}".as_bytes().to_vec()),
            "multi-byte text gets exactly one prefix"
        );
    }

    #[test]
    fn alt_text_prefix_is_a_plain_escape_in_either_c1_mode() {
        // Alt+`[` and Alt+`O` are an Alt prefix plus a character, never an
        // introducer, so S8C1T must not touch them.
        for mode in [S8c1t::SevenBit, S8c1t::EightBit] {
            for text in ["[", "O"] {
                let payload = alt_text(text).to_payload(
                    Decckm::Ansi,
                    0,
                    ApplicationEscapeKey::Reset,
                    Decbkm::BackarrowSendsDel,
                    Lnm::LineFeed,
                    0,
                    mode,
                    &KeyEventMeta::PRESS,
                );
                assert_eq!(
                    payload,
                    TerminalInputPayload::Owned([b"\x1b", text.as_bytes()].concat()),
                    "{mode:?} Alt+{text}"
                );
            }
        }
    }

    /// Every expectation below is a literal, worked out from the kitty
    /// keyboard protocol (`CSI unicode-key-code[:shifted:base] ; modifiers
    /// [:event-type] u`, the key code being the lowercase codepoint of the
    /// character), never derived by running the code under test.
    fn assert_alt_text_kkp(flags: u32, text: &str, expected: &[u8]) {
        assert_eq!(
            to_payload_kkp(&alt_text(text), flags),
            TerminalInputPayload::Owned(expected.to_vec()),
            "text {text:?}, kitty flags {flags}"
        );
    }

    #[test]
    fn alt_text_without_report_all_is_the_typed_bytes() {
        for flags in [1_u32, 2, 4, 16, 1 | 2, 2 | 4 | 16] {
            assert_alt_text_kkp(flags, "b", b"b");
            assert_alt_text_kkp(flags, "B", b"B");
            assert_alt_text_kkp(flags, "ab", b"ab");
            assert_alt_text_kkp(flags, "\u{e9}", b"\xc3\xa9");
            assert_alt_text_kkp(flags, "\u{1f600}", b"\xf0\x9f\x98\x80");
        }
    }

    #[test]
    fn alt_text_with_report_all_is_one_csi_u_per_character() {
        assert_alt_text_kkp(8, "b", b"\x1b[98u");
        assert_alt_text_kkp(8, "B", b"\x1b[98;2u");
        assert_alt_text_kkp(8, "ab", b"\x1b[97u\x1b[98u");
        // U+00E9 is 233: one key, not the two UTF-8 bytes 195 and 169.
        assert_alt_text_kkp(8, "\u{e9}", b"\x1b[233u");
        // U+00C9 is the shifted form of U+00E9.
        assert_alt_text_kkp(8, "\u{c9}", b"\x1b[233;2u");
        // U+1F600 is 128512, with no case.
        assert_alt_text_kkp(8, "\u{1f600}", b"\x1b[128512u");
        assert_alt_text_kkp(8, "a\u{e9}b", b"\x1b[97u\x1b[233u\x1b[98u");
        assert_alt_text_kkp(1 | 8, "\u{e9}", b"\x1b[233u");
    }

    #[test]
    fn alt_text_with_all_kitty_flags_reports_alternates_for_ascii_only() {
        // Flag 4 adds `:shifted:base` for ASCII (US QWERTY) when Shift is part
        // of the modifiers: not for a plain `b`, which has no shifted form to
        // report. A non-ASCII key has no shifted form here.
        assert_alt_text_kkp(31, "b", b"\x1b[98u");
        assert_alt_text_kkp(31, "B", b"\x1b[98:66:98;2u");
        assert_alt_text_kkp(31, "\u{e9}", b"\x1b[233u");
    }

    #[test]
    fn alt_text_release_event_reports_each_character_as_a_key() {
        let release =
            |flags, text: &str| to_payload_kkp_event(&alt_text(text), flags, KeyEventType::Release);
        // A release must not be sent as text, which would type it twice.
        assert_eq!(
            release(1 | 2, "\u{e9}"),
            TerminalInputPayload::Owned(b"\x1b[233;1:3u".to_vec())
        );
        assert_eq!(
            release(1 | 2, "\u{c9}"),
            TerminalInputPayload::Owned(b"\x1b[233;2:3u".to_vec())
        );
        assert_eq!(
            release(1 | 2, "a\u{e9}"),
            TerminalInputPayload::Owned(b"\x1b[97;1:3u\x1b[233;1:3u".to_vec())
        );
    }

    #[test]
    fn collect_alt_text_is_one_input_and_empty_text_is_none() {
        assert_eq!(collect_alt_text("abc").len(), 1);
        assert!(collect_alt_text("").is_empty());
    }

    // ── us_qwerty_shifted ────────────────────────────────────────────────────

    #[test]
    fn us_qwerty_shifted_digits() {
        assert_eq!(super::us_qwerty_shifted(b'1'), Some(u32::from(b'!')));
        assert_eq!(super::us_qwerty_shifted(b'2'), Some(u32::from(b'@')));
        assert_eq!(super::us_qwerty_shifted(b'3'), Some(u32::from(b'#')));
        assert_eq!(super::us_qwerty_shifted(b'4'), Some(u32::from(b'$')));
        assert_eq!(super::us_qwerty_shifted(b'5'), Some(u32::from(b'%')));
        assert_eq!(super::us_qwerty_shifted(b'6'), Some(u32::from(b'^')));
        assert_eq!(super::us_qwerty_shifted(b'7'), Some(u32::from(b'&')));
        assert_eq!(super::us_qwerty_shifted(b'8'), Some(u32::from(b'*')));
        assert_eq!(super::us_qwerty_shifted(b'9'), Some(u32::from(b'(')));
        assert_eq!(super::us_qwerty_shifted(b'0'), Some(u32::from(b')')));
    }

    #[test]
    fn us_qwerty_shifted_punctuation() {
        assert_eq!(super::us_qwerty_shifted(b'-'), Some(u32::from(b'_')));
        assert_eq!(super::us_qwerty_shifted(b'='), Some(u32::from(b'+')));
        assert_eq!(super::us_qwerty_shifted(b'['), Some(u32::from(b'{')));
        assert_eq!(super::us_qwerty_shifted(b']'), Some(u32::from(b'}')));
        assert_eq!(super::us_qwerty_shifted(b'\\'), Some(u32::from(b'|')));
        assert_eq!(super::us_qwerty_shifted(b';'), Some(u32::from(b':')));
        assert_eq!(super::us_qwerty_shifted(b'\''), Some(u32::from(b'"')));
        assert_eq!(super::us_qwerty_shifted(b','), Some(u32::from(b'<')));
        assert_eq!(super::us_qwerty_shifted(b'.'), Some(u32::from(b'>')));
        assert_eq!(super::us_qwerty_shifted(b'/'), Some(u32::from(b'?')));
        assert_eq!(super::us_qwerty_shifted(b'`'), Some(u32::from(b'~')));
    }

    #[test]
    fn us_qwerty_shifted_lowercase_letters() {
        assert_eq!(super::us_qwerty_shifted(b'a'), Some(u32::from(b'A')));
        assert_eq!(super::us_qwerty_shifted(b'z'), Some(u32::from(b'Z')));
        assert_eq!(super::us_qwerty_shifted(b'm'), Some(u32::from(b'M')));
    }

    #[test]
    fn us_qwerty_shifted_out_of_range() {
        // Uppercase and non-ASCII have no shifted form
        assert_eq!(super::us_qwerty_shifted(b'A'), None);
        assert_eq!(super::us_qwerty_shifted(b'Z'), None);
        assert_eq!(super::us_qwerty_shifted(0x80), None);
        assert_eq!(super::us_qwerty_shifted(0x00), None);
    }

    // ── to_payload: arrow keys ───────────────────────────────────────────────

    #[test]
    fn arrow_right_normal_mode() {
        let p = to_payload_defaults(&TerminalInput::ArrowRight(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[C"));
    }

    #[test]
    fn arrow_right_application_mode() {
        let p = TerminalInput::ArrowRight(KeyModifiers::NONE).to_payload(
            Decckm::Application,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOC"));
    }

    #[test]
    fn arrow_right_with_modifier() {
        let mods = KeyModifiers {
            shift: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::ArrowRight(mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2C".to_vec()));
    }

    #[test]
    fn arrow_right_with_super_modifier() {
        // super_key alone → modifier param 1 + 8 = 9.
        let mods = KeyModifiers {
            super_key: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::ArrowRight(mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;9C".to_vec()));
    }

    #[test]
    fn arrow_right_with_ctrl_super_modifier() {
        // ctrl + super → modifier param 1 + 4 + 8 = 13.
        let mods = KeyModifiers {
            ctrl: true,
            super_key: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::ArrowRight(mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;13C".to_vec()));
    }

    #[test]
    fn arrow_left_normal_mode() {
        let p = to_payload_defaults(&TerminalInput::ArrowLeft(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[D"));
    }

    #[test]
    fn arrow_left_application_mode() {
        let p = TerminalInput::ArrowLeft(KeyModifiers::NONE).to_payload(
            Decckm::Application,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOD"));
    }

    #[test]
    fn arrow_up_normal_mode() {
        let p = to_payload_defaults(&TerminalInput::ArrowUp(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[A"));
    }

    #[test]
    fn arrow_up_application_mode() {
        let p = TerminalInput::ArrowUp(KeyModifiers::NONE).to_payload(
            Decckm::Application,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOA"));
    }

    #[test]
    fn arrow_down_normal_mode() {
        let p = to_payload_defaults(&TerminalInput::ArrowDown(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[B"));
    }

    #[test]
    fn arrow_down_application_mode() {
        let p = TerminalInput::ArrowDown(KeyModifiers::NONE).to_payload(
            Decckm::Application,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOB"));
    }

    // ── to_payload: Home/End ─────────────────────────────────────────────────

    #[test]
    fn home_normal_mode() {
        let p = to_payload_defaults(&TerminalInput::Home(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[H"));
    }

    #[test]
    fn home_application_mode() {
        let p = TerminalInput::Home(KeyModifiers::NONE).to_payload(
            Decckm::Application,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOH"));
    }

    #[test]
    fn home_with_ctrl_modifier() {
        let mods = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::Home(mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;5H".to_vec()));
    }

    #[test]
    fn end_normal_mode() {
        let p = to_payload_defaults(&TerminalInput::End(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[F"));
    }

    #[test]
    fn end_application_mode() {
        let p = TerminalInput::End(KeyModifiers::NONE).to_payload(
            Decckm::Application,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOF"));
    }

    // ── to_payload: Delete/Insert/PageUp/PageDown ────────────────────────────

    #[test]
    fn delete_no_modifier() {
        let p = to_payload_defaults(&TerminalInput::Delete(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[3~"));
    }

    #[test]
    fn delete_with_shift() {
        let mods = KeyModifiers {
            shift: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::Delete(mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[3;2~".to_vec()));
    }

    #[test]
    fn insert_no_modifier() {
        let p = to_payload_defaults(&TerminalInput::Insert(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[2~"));
    }

    #[test]
    fn insert_with_modifier() {
        let mods = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::Insert(mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[2;5~".to_vec()));
    }

    #[test]
    fn pageup_no_modifier() {
        let p = to_payload_defaults(&TerminalInput::PageUp(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[5~"));
    }

    #[test]
    fn pageup_with_modifier() {
        let mods = KeyModifiers {
            shift: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::PageUp(mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[5;2~".to_vec()));
    }

    #[test]
    fn pagedown_no_modifier() {
        let p = to_payload_defaults(&TerminalInput::PageDown(KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[6~"));
    }

    #[test]
    fn pagedown_with_modifier() {
        let mods = KeyModifiers {
            shift: true,
            ctrl: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::PageDown(mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[6;6~".to_vec()));
    }

    // ── to_payload: Focus events ─────────────────────────────────────────────

    #[test]
    fn lost_focus_payload() {
        let p = to_payload_defaults(&TerminalInput::LostFocus);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[O"));
    }

    #[test]
    fn in_focus_payload() {
        let p = to_payload_defaults(&TerminalInput::InFocus);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[I"));
    }

    // ── to_payload: Function keys F1-F12 without modifiers ──────────────────

    #[test]
    fn function_keys_f1_f4_ss3_form() {
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(1, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1bOP")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(2, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1bOQ")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(3, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1bOR")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(4, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1bOS")
        );
    }

    #[test]
    fn function_keys_f5_f12_csi_tilde_form() {
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(5, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1b[15~")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(6, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1b[17~")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(7, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1b[18~")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(8, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1b[19~")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(9, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1b[20~")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(10, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1b[21~")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(11, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1b[23~")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::FunctionKey(12, KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"\x1b[24~")
        );
    }

    #[test]
    fn function_key_f1_with_modifier() {
        let mods = KeyModifiers {
            shift: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::FunctionKey(1, mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2P".to_vec()));
    }

    #[test]
    fn function_key_f5_with_modifier() {
        let mods = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::FunctionKey(5, mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[15;5~".to_vec()));
    }

    #[test]
    fn function_key_f12_with_modifier() {
        let mods = KeyModifiers {
            shift: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_defaults(&TerminalInput::FunctionKey(12, mods));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[24;2~".to_vec()));
    }

    #[test]
    fn function_key_unknown_returns_empty() {
        // F13 is not in the match — hits the fallback `_ =>` arm.
        let p = to_payload_defaults(&TerminalInput::FunctionKey(13, KeyModifiers::NONE));
        assert_eq!(p, TerminalInputPayload::Many(b""));
    }

    // ── to_payload: Enter with LNM ───────────────────────────────────────────

    #[test]
    fn enter_lnm_normal_sends_cr() {
        let p = to_payload_defaults(&TerminalInput::Enter);
        assert_eq!(p, TerminalInputPayload::Single(b'\r'));
    }

    #[test]
    fn enter_lnm_newline_sends_crlf() {
        let p = TerminalInput::Enter.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::NewLine,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x0d\x0a"));
    }

    // ── to_payload: Backspace with DECBKM ────────────────────────────────────

    #[test]
    fn backspace_decbkm_del_sends_del() {
        let p = to_payload_defaults(&TerminalInput::Backspace);
        assert_eq!(p, TerminalInputPayload::Single(0x7F));
    }

    /// Regression test: `Decbkm::default()` must be `BackarrowSendsDel` so that
    /// Backspace produces DEL (0x7F) by default. This matches xterm and every
    /// modern terminal, and is required for readline / zsh ZLE / vi mode /
    /// any TUI keyed off the `xterm-256color` terminfo `kbs=\177` capability.
    /// Inverting this default causes shells to echo `^H` on Backspace.
    #[test]
    fn backspace_default_decbkm_sends_del() {
        assert_eq!(Decbkm::default(), Decbkm::BackarrowSendsDel);
        let p = TerminalInput::Backspace.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::default(),
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Single(0x7F));
    }

    #[test]
    fn backspace_decbkm_bs_sends_bs() {
        let p = TerminalInput::Backspace.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsBs,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Single(0x08));
    }

    // ── to_payload: Escape with ApplicationEscapeKey ─────────────────────────

    #[test]
    fn escape_plain_sends_esc_byte() {
        let p = to_payload_defaults(&TerminalInput::Escape);
        assert_eq!(p, TerminalInputPayload::Single(0x1b));
    }

    #[test]
    fn escape_application_escape_key_sends_csi_sequence() {
        let p = TerminalInput::Escape.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Set,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[27;1;27~".to_vec()));
    }

    // ── to_payload: Tab ──────────────────────────────────────────────────────

    #[test]
    fn tab_sends_ctrl_i() {
        let p = to_payload_defaults(&TerminalInput::Tab);
        assert_eq!(p, TerminalInputPayload::Single(0x09));
    }

    // ── to_payload: Ctrl with modifyOtherKeys ────────────────────────────────

    #[test]
    fn ctrl_c_level0_sends_etx() {
        let p = TerminalInput::Ctrl(b'c').to_payload(
            Decckm::Ansi,
            0, // modifyOtherKeys=0 → legacy
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Single(0x03)); // 'c' & 0x1F
    }

    #[test]
    fn ctrl_c_level2_sends_csi27_sequence() {
        let p = TerminalInput::Ctrl(b'c').to_payload(
            Decckm::Ansi,
            2, // modifyOtherKeys=2
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        // CSI 27 ; 5 ; 99 ~ (ctrl modifier = 5, 'c' = 99)
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[27;5;99~".to_vec()));
    }

    // ── to_payload_kkp: Ctrl ─────────────────────────────────────────────────

    #[test]
    fn kkp_ctrl_disambiguate_sends_csi_u() {
        // Flag 1 (DISAMBIGUATE): Ctrl+c → CSI 99;5u
        let p = to_payload_kkp(&TerminalInput::Ctrl(b'c'), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[99;5u".to_vec()));
    }

    #[test]
    fn kkp_ctrl_report_all_sends_csi_u() {
        // Flag 8 (REPORT_ALL): Ctrl+c → CSI 99;5u
        let p = to_payload_kkp(&TerminalInput::Ctrl(b'c'), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[99;5u".to_vec()));
    }

    #[test]
    fn kkp_ctrl_uppercase_input_lowercased() {
        // Ctrl+C (uppercase) → same as Ctrl+c
        let p = to_payload_kkp(&TerminalInput::Ctrl(b'C'), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[99;5u".to_vec()));
    }

    // ── to_payload_kkp: Enter ────────────────────────────────────────────────

    #[test]
    fn kkp_enter_report_all_sends_csi_13u() {
        let p = to_payload_kkp(&TerminalInput::Enter, 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[13u".to_vec()));
    }

    #[test]
    fn kkp_enter_disambiguate_only_lnm_normal_sends_cr() {
        // Flag 1 only (no report_all): Enter still sends legacy
        let p = to_payload_kkp(&TerminalInput::Enter, 1);
        assert_eq!(p, TerminalInputPayload::Single(b'\r'));
    }

    #[test]
    fn kkp_enter_disambiguate_only_lnm_newline_sends_crlf() {
        let p = TerminalInput::Enter.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::NewLine,
            1,
            S8c1t::SevenBit,
            // flag 1 only
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x0d\x0a"));
    }

    // ── to_payload_kkp: Backspace ────────────────────────────────────────────

    #[test]
    fn kkp_backspace_report_all_sends_csi_127u() {
        let p = to_payload_kkp(&TerminalInput::Backspace, 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[127u".to_vec()));
    }

    #[test]
    fn kkp_backspace_disambiguate_only_decbkm_del() {
        // Flag 1 only: legacy path, DECBKM=Del → 0x7F
        let p = to_payload_kkp(&TerminalInput::Backspace, 1);
        assert_eq!(p, TerminalInputPayload::Single(0x7F));
    }

    #[test]
    fn kkp_backspace_disambiguate_only_decbkm_bs() {
        let p = TerminalInput::Backspace.to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsBs,
            Lnm::LineFeed,
            1,
            S8c1t::SevenBit,
            // flag 1 only
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Single(0x08));
    }

    // ── to_payload_kkp: Tab ──────────────────────────────────────────────────

    #[test]
    fn kkp_tab_report_all_sends_csi_9u() {
        let p = to_payload_kkp(&TerminalInput::Tab, 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[9u".to_vec()));
    }

    #[test]
    fn kkp_tab_disambiguate_only_sends_legacy() {
        // Flag 1 only: Tab still sends 0x09
        let p = to_payload_kkp(&TerminalInput::Tab, 1);
        assert_eq!(p, TerminalInputPayload::Single(0x09));
    }

    // ── to_payload_kkp: Escape ───────────────────────────────────────────────

    #[test]
    fn kkp_escape_disambiguate_sends_csi_27u() {
        let p = to_payload_kkp(&TerminalInput::Escape, 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[27u".to_vec()));
    }

    #[test]
    fn kkp_escape_report_all_sends_csi_27u() {
        let p = to_payload_kkp(&TerminalInput::Escape, 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[27u".to_vec()));
    }

    // ── to_payload_kkp: Arrow keys (retain legacy) ───────────────────────────

    #[test]
    fn kkp_arrow_right_normal_mode() {
        let p = to_payload_kkp(&TerminalInput::ArrowRight(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[C"));
    }

    #[test]
    fn kkp_arrow_right_application_mode() {
        let p = TerminalInput::ArrowRight(KeyModifiers::NONE).to_payload(
            Decckm::Application,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            1,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOC"));
    }

    #[test]
    fn kkp_arrow_left_normal_mode() {
        let p = to_payload_kkp(&TerminalInput::ArrowLeft(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[D"));
    }

    #[test]
    fn kkp_arrow_up_normal_mode() {
        let p = to_payload_kkp(&TerminalInput::ArrowUp(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[A"));
    }

    #[test]
    fn kkp_arrow_down_normal_mode() {
        let p = to_payload_kkp(&TerminalInput::ArrowDown(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[B"));
    }

    // ── to_payload_kkp: Home/End ─────────────────────────────────────────────

    #[test]
    fn kkp_home_normal_mode() {
        let p = to_payload_kkp(&TerminalInput::Home(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[H"));
    }

    #[test]
    fn kkp_end_normal_mode() {
        let p = to_payload_kkp(&TerminalInput::End(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[F"));
    }

    // ── to_payload_kkp: Delete/Insert/PageUp/PageDown ────────────────────────

    #[test]
    fn kkp_delete_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::Delete(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[3~"));
    }

    #[test]
    fn kkp_insert_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::Insert(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[2~"));
    }

    #[test]
    fn kkp_pageup_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::PageUp(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[5~"));
    }

    #[test]
    fn kkp_pagedown_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::PageDown(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[6~"));
    }

    // ── to_payload_kkp: functional-key release/repeat event types ────────────
    //
    // Regression coverage for the "arrow moves twice in nvim" bug: under
    // KKP REPORT_EVENT_TYPES (flag 2), a functional-key *release* or *repeat*
    // must emit the CSI form carrying the `:<event-type>` sub-field, NOT a
    // bare legacy sequence.  A bare `ESC O B` (or `ESC [ B`) on release is
    // read by the application as a fresh key press, duplicating the key.
    //
    // Flag value `3` = DISAMBIGUATE_ESCAPE_CODES (1) | REPORT_EVENT_TYPES (2),
    // exactly what neovim requests via `ESC[>3u`.

    #[test]
    fn kkp_arrow_release_uses_csi_event_type_not_legacy() {
        // Release with no modifiers: modifier field is literal 1, event 3.
        let p = to_payload_kkp_event(
            &TerminalInput::ArrowDown(KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;1:3B".to_vec()));
    }

    #[test]
    fn kkp_arrow_repeat_uses_csi_event_type() {
        let p = to_payload_kkp_event(
            &TerminalInput::ArrowUp(KeyModifiers::NONE),
            3,
            KeyEventType::Repeat,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;1:2A".to_vec()));
    }

    #[test]
    fn kkp_arrow_press_still_legacy_under_report_event_types() {
        // Presses must remain legacy so non-event-aware behavior is unchanged.
        let p = to_payload_kkp_event(
            &TerminalInput::ArrowLeft(KeyModifiers::NONE),
            3,
            KeyEventType::Press,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[D"));
    }

    #[test]
    fn kkp_arrow_release_without_report_event_types_is_legacy() {
        // Flag 1 only (no flag 2): no event type is reported, so even a
        // release falls back to the legacy press encoding.
        let p = to_payload_kkp_event(
            &TerminalInput::ArrowRight(KeyModifiers::NONE),
            1,
            KeyEventType::Release,
        );
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[C"));
    }

    #[test]
    fn kkp_arrow_release_with_modifier_keeps_modifier_param() {
        // Ctrl held: modifier param is 5 (1 + ctrl*4), event 3 appended.
        let ctrl = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_kkp_event(&TerminalInput::ArrowRight(ctrl), 3, KeyEventType::Release);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;5:3C".to_vec()));
    }

    #[test]
    fn kkp_home_end_release_use_csi_event_type() {
        let home = to_payload_kkp_event(
            &TerminalInput::Home(KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(home, TerminalInputPayload::Owned(b"\x1b[1;1:3H".to_vec()));
        let end = to_payload_kkp_event(
            &TerminalInput::End(KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(end, TerminalInputPayload::Owned(b"\x1b[1;1:3F".to_vec()));
    }

    #[test]
    fn kkp_tilde_keys_release_use_csi_event_type() {
        let del = to_payload_kkp_event(
            &TerminalInput::Delete(KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(del, TerminalInputPayload::Owned(b"\x1b[3;1:3~".to_vec()));
        let ins = to_payload_kkp_event(
            &TerminalInput::Insert(KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(ins, TerminalInputPayload::Owned(b"\x1b[2;1:3~".to_vec()));
        let pgup = to_payload_kkp_event(
            &TerminalInput::PageUp(KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(pgup, TerminalInputPayload::Owned(b"\x1b[5;1:3~".to_vec()));
        let pgdn = to_payload_kkp_event(
            &TerminalInput::PageDown(KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(pgdn, TerminalInputPayload::Owned(b"\x1b[6;1:3~".to_vec()));
    }

    #[test]
    fn kkp_function_keys_release_use_csi_event_type() {
        // F1–F4: CSI-final form (P/Q/R/S) with event sub-field.
        let f1 = to_payload_kkp_event(
            &TerminalInput::FunctionKey(1, KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(f1, TerminalInputPayload::Owned(b"\x1b[1;1:3P".to_vec()));
        // F5–F12: CSI-tilde form with event sub-field.
        let f5 = to_payload_kkp_event(
            &TerminalInput::FunctionKey(5, KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(f5, TerminalInputPayload::Owned(b"\x1b[15;1:3~".to_vec()));
        let f12 = to_payload_kkp_event(
            &TerminalInput::FunctionKey(12, KeyModifiers::NONE),
            3,
            KeyEventType::Release,
        );
        assert_eq!(f12, TerminalInputPayload::Owned(b"\x1b[24;1:3~".to_vec()));
    }

    #[test]
    fn kkp_function_key_press_still_legacy() {
        let f1 = to_payload_kkp_event(
            &TerminalInput::FunctionKey(1, KeyModifiers::NONE),
            3,
            KeyEventType::Press,
        );
        assert_eq!(f1, TerminalInputPayload::Many(b"\x1bOP"));
    }

    // ── to_payload_kkp: LostFocus/InFocus ───────────────────────────────────

    #[test]
    fn kkp_lost_focus() {
        let p = to_payload_kkp(&TerminalInput::LostFocus, 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[O"));
    }

    #[test]
    fn kkp_in_focus() {
        let p = to_payload_kkp(&TerminalInput::InFocus, 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[I"));
    }

    // ── to_payload_kkp: Function keys ────────────────────────────────────────

    #[test]
    fn kkp_function_keys_f1_f4_ss3_form() {
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(1, KeyModifiers::NONE), 1),
            TerminalInputPayload::Many(b"\x1bOP")
        );
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(2, KeyModifiers::NONE), 1),
            TerminalInputPayload::Many(b"\x1bOQ")
        );
        // F3 is the deliberate exception: under KKP it uses the tilde form
        // (`CSI 13 ~`), not SS3/CSI-R, because `CSI R` collides with CPR.
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(3, KeyModifiers::NONE), 1),
            TerminalInputPayload::Many(b"\x1b[13~")
        );
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(4, KeyModifiers::NONE), 1),
            TerminalInputPayload::Many(b"\x1bOS")
        );
    }

    #[test]
    fn kkp_function_keys_f5_f12_no_modifier() {
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(5, KeyModifiers::NONE), 1),
            TerminalInputPayload::Many(b"\x1b[15~")
        );
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(12, KeyModifiers::NONE), 1),
            TerminalInputPayload::Many(b"\x1b[24~")
        );
    }

    #[test]
    fn kkp_function_key_with_modifier() {
        let mods = KeyModifiers {
            shift: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_kkp(&TerminalInput::FunctionKey(5, mods), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[15;2~".to_vec()));
    }

    #[test]
    fn kkp_function_key_unknown_returns_empty() {
        // F13 is now a valid KKP-only function key (see
        // `kkp_function_key_f13_f20_f35`); use an actually out-of-range
        // value to exercise the fallback arm.
        let p = to_payload_kkp(&TerminalInput::FunctionKey(36, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b""));
    }

    #[test]
    fn kkp_function_key_f13_f20_f35() {
        // F13 = 57376, a mid-range key F20 = 57376 + 7 = 57383, F35 = 57398.
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(13, KeyModifiers::NONE), 1),
            TerminalInputPayload::Owned(b"\x1b[57376u".to_vec())
        );
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(20, KeyModifiers::NONE), 1),
            TerminalInputPayload::Owned(b"\x1b[57383u".to_vec())
        );
        assert_eq!(
            to_payload_kkp(&TerminalInput::FunctionKey(35, KeyModifiers::NONE), 1),
            TerminalInputPayload::Owned(b"\x1b[57398u".to_vec())
        );
    }

    #[test]
    fn kkp_function_key_f13_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(13, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57376;2u".to_vec()));
    }

    #[test]
    fn kkp_function_key_f36_out_of_range_returns_empty() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(36, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b""));
    }

    // ── to_payload_kkp: ASCII plain (report_all flag) ────────────────────────

    #[test]
    fn kkp_report_all_plain_ascii_sends_csi_u() {
        // Flag 8: plain 'a' → CSI 97u
        let p = to_payload_kkp(&TerminalInput::Ascii(b'a'), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[97u".to_vec()));
    }

    #[test]
    fn kkp_report_all_uppercase_ascii_sends_shifted_csi_u() {
        // Flag 8: 'A' → lowercase codepoint 97 with shift modifier 2
        let p = to_payload_kkp(&TerminalInput::Ascii(b'A'), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[97;2u".to_vec()));
    }

    #[test]
    fn kkp_disambiguate_only_plain_ascii_sends_raw() {
        // Flag 1 only (no report_all): plain ASCII unchanged
        let p = to_payload_kkp(&TerminalInput::Ascii(b'x'), 1);
        assert_eq!(p, TerminalInputPayload::Single(b'x'));
    }

    // ── build_csi_u: flag 2 (report event type) ─────────────────────────────

    #[test]
    fn kkp_flag2_report_event_type_appended() {
        // Flags 1|2: Ctrl+c → CSI 99;5:1u (event type 1=Press is omitted)
        // Actually Press has no code so it is omitted; the modifier is just 5.
        let p = TerminalInput::Ctrl(b'c').to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            1 | 2,
            S8c1t::SevenBit,
            // DISAMBIGUATE + REPORT_EVENT_TYPE
            &KeyEventMeta::PRESS,
        );
        // Press event code is None so modifier field stays "5" without ":1"
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[99;5u".to_vec()));
    }

    #[test]
    fn kkp_flag2_repeat_event_type_appended() {
        let meta = KeyEventMeta {
            event_type: KeyEventType::Repeat,
            associated_text: None,
        };
        let p = TerminalInput::Ctrl(b'c').to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            1 | 2,
            S8c1t::SevenBit,
            &meta,
        );
        // Repeat event code = 2: modifier field is "5:2"
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[99;5:2u".to_vec()));
    }

    // ── build_csi_u: flag 16 (associated text) ───────────────────────────────

    #[test]
    fn kkp_flag16_associated_text_appended() {
        let meta = KeyEventMeta {
            event_type: KeyEventType::Press,
            associated_text: Some("a".to_string()),
        };
        let p = TerminalInput::Ctrl(b'c').to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            1 | 16,
            S8c1t::SevenBit,
            // DISAMBIGUATE + ASSOCIATED_TEXT
            &meta,
        );
        // Third param is "97" (codepoint of 'a')
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[99;5;97u".to_vec()));
    }

    #[test]
    fn kkp_flag16_empty_associated_text_omitted() {
        let meta = KeyEventMeta {
            event_type: KeyEventType::Press,
            associated_text: Some(String::new()),
        };
        let p = TerminalInput::Ctrl(b'c').to_payload(
            Decckm::Ansi,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            1 | 16,
            S8c1t::SevenBit,
            &meta,
        );
        // Empty associated text is omitted
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[99;5u".to_vec()));
    }

    // ── LineFeed ─────────────────────────────────────────────────────────────

    #[test]
    fn line_feed_sends_newline_byte() {
        let p = to_payload_defaults(&TerminalInput::LineFeed);
        assert_eq!(p, TerminalInputPayload::Single(b'\n'));
    }

    #[test]
    fn kkp_line_feed_sends_newline_byte() {
        let p = to_payload_kkp(&TerminalInput::LineFeed, 1);
        assert_eq!(p, TerminalInputPayload::Single(b'\n'));
    }

    // ── KeyEventMeta::PRESS constant ─────────────────────────────────────────

    #[test]
    fn key_event_meta_press_is_default() {
        let m = KeyEventMeta::PRESS;
        assert_eq!(m.event_type, KeyEventType::Press);
        assert!(m.associated_text.is_none());
    }

    // ── KeyModifiers::modifier_param ─────────────────────────────────────────

    #[test]
    fn modifier_param_all_combinations() {
        // No modifier
        assert_eq!(KeyModifiers::NONE.modifier_param(), None);
        // Shift only
        assert_eq!(
            KeyModifiers {
                shift: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(2)
        );
        // Alt only
        assert_eq!(
            KeyModifiers {
                alt: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(3)
        );
        // Shift+Alt
        assert_eq!(
            KeyModifiers {
                shift: true,
                alt: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(4)
        );
        // Ctrl only
        assert_eq!(
            KeyModifiers {
                ctrl: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(5)
        );
        // Ctrl+Shift
        assert_eq!(
            KeyModifiers {
                shift: true,
                ctrl: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(6)
        );
        // Ctrl+Alt
        assert_eq!(
            KeyModifiers {
                ctrl: true,
                alt: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(7)
        );
        // Ctrl+Alt+Shift
        assert_eq!(
            KeyModifiers {
                shift: true,
                ctrl: true,
                alt: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(8)
        );
    }

    #[test]
    fn modifier_param_new_bits() {
        // New bits are inert when false: KeyModifiers::default() → None.
        assert_eq!(KeyModifiers::default().modifier_param(), None);

        // super_key (bit 8): 1 + 8 = 9.
        assert_eq!(
            KeyModifiers {
                super_key: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(9)
        );

        // caps_lock (bit 64): 1 + 64 = 65.
        assert_eq!(
            KeyModifiers {
                caps_lock: true,
                ..KeyModifiers::NONE
            }
            .modifier_param(),
            Some(65)
        );

        // All eight bits set: 1 + 1 + 2 + 4 + 8 + 16 + 32 + 64 + 128 = 256.
        assert_eq!(
            KeyModifiers {
                shift: true,
                ctrl: true,
                alt: true,
                super_key: true,
                hyper: true,
                meta: true,
                caps_lock: true,
                num_lock: true,
            }
            .modifier_param(),
            Some(256)
        );
    }

    // ── Coverage gap tests: legacy to_payload branches ───────────────────────

    const SHIFT: KeyModifiers = KeyModifiers {
        shift: true,
        ctrl: false,
        alt: false,
        super_key: false,
        hyper: false,
        meta: false,
        caps_lock: false,
        num_lock: false,
    };

    #[test]
    fn arrow_down_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::ArrowDown(SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2B".to_vec()));
    }

    #[test]
    fn f2_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(2, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2Q".to_vec()));
    }

    #[test]
    fn f3_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(3, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2R".to_vec()));
    }

    #[test]
    fn f4_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(4, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2S".to_vec()));
    }

    #[test]
    fn f6_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(6, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[17;2~".to_vec()));
    }

    #[test]
    fn f7_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(7, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[18;2~".to_vec()));
    }

    #[test]
    fn f8_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(8, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[19;2~".to_vec()));
    }

    #[test]
    fn f9_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(9, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[20;2~".to_vec()));
    }

    #[test]
    fn f10_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(10, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[21;2~".to_vec()));
    }

    #[test]
    fn f11_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(11, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[23;2~".to_vec()));
    }

    #[test]
    fn f12_with_modifier_legacy() {
        let p = to_payload_defaults(&TerminalInput::FunctionKey(12, SHIFT));
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[24;2~".to_vec()));
    }

    // ── Coverage gap tests: KKP path (to_payload_kkp) ────────────────────────

    /// Helper: call `to_payload` with KKP flags and application cursor mode.
    fn to_payload_kkp_app(input: &TerminalInput, flags: u32) -> TerminalInputPayload {
        input.to_payload(
            Decckm::Application,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            flags,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        )
    }

    #[test]
    fn kkp_ctrl_non_disambiguate_sends_legacy() {
        // Flags 2 alone: not disambiguate, not report_all → legacy C0
        let p = to_payload_kkp(&TerminalInput::Ctrl(b'c'), 2);
        // Legacy C0: Ctrl+C = 0x03
        assert_eq!(p, TerminalInputPayload::Single(0x03));
    }

    #[test]
    fn kkp_escape_non_disambiguate_sends_legacy() {
        // Flags 2 alone: not disambiguate, not report_all → legacy ESC byte
        let p = to_payload_kkp(&TerminalInput::Escape, 2);
        assert_eq!(p, TerminalInputPayload::Single(b'\x1b'));
    }

    #[test]
    fn kkp_arrow_right_no_modifier() {
        // Flag 1 (disambiguate) but arrow keys keep legacy encoding
        let p = to_payload_kkp(&TerminalInput::ArrowRight(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[C"));
    }

    #[test]
    fn kkp_arrow_right_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::ArrowRight(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2C".to_vec()));
    }

    #[test]
    fn kkp_arrow_left_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::ArrowLeft(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[D"));
    }

    #[test]
    fn kkp_arrow_left_application_mode() {
        let p = to_payload_kkp_app(&TerminalInput::ArrowLeft(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOD"));
    }

    #[test]
    fn kkp_arrow_up_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::ArrowUp(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[A"));
    }

    #[test]
    fn kkp_arrow_up_application_mode() {
        let p = to_payload_kkp_app(&TerminalInput::ArrowUp(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOA"));
    }

    #[test]
    fn kkp_arrow_up_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::ArrowUp(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2A".to_vec()));
    }

    #[test]
    fn kkp_arrow_down_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::ArrowDown(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[B"));
    }

    #[test]
    fn kkp_arrow_down_application_mode() {
        let p = to_payload_kkp_app(&TerminalInput::ArrowDown(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOB"));
    }

    #[test]
    fn kkp_arrow_down_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::ArrowDown(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2B".to_vec()));
    }

    #[test]
    fn kkp_home_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::Home(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[H"));
    }

    #[test]
    fn kkp_home_application_mode() {
        let p = to_payload_kkp_app(&TerminalInput::Home(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOH"));
    }

    #[test]
    fn kkp_home_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::Home(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2H".to_vec()));
    }

    #[test]
    fn kkp_end_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::End(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[F"));
    }

    #[test]
    fn kkp_end_application_mode() {
        let p = to_payload_kkp_app(&TerminalInput::End(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOF"));
    }

    #[test]
    fn kkp_end_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::End(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2F".to_vec()));
    }

    #[test]
    fn kkp_delete_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::Delete(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[3;2~".to_vec()));
    }

    #[test]
    fn kkp_insert_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::Insert(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[2;2~".to_vec()));
    }

    #[test]
    fn kkp_pageup_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::PageUp(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[5;2~".to_vec()));
    }

    #[test]
    fn kkp_pagedown_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::PageDown(SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[6;2~".to_vec()));
    }

    // ── KKP: function keys ──────────────────────────────────────────────────

    #[test]
    fn kkp_f1_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(1, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1bOP"));
    }

    #[test]
    fn kkp_f1_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(1, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2P".to_vec()));
    }

    #[test]
    fn kkp_f2_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(2, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2Q".to_vec()));
    }

    #[test]
    fn kkp_f3_with_modifier() {
        // F3 under KKP uses the tilde form (code 13), not CSI-R.
        let p = to_payload_kkp(&TerminalInput::FunctionKey(3, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[13;2~".to_vec()));
    }

    #[test]
    fn kkp_f4_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(4, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[1;2S".to_vec()));
    }

    #[test]
    fn kkp_f5_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(5, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[15~"));
    }

    #[test]
    fn kkp_f5_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(5, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[15;2~".to_vec()));
    }

    #[test]
    fn kkp_f6_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(6, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[17;2~".to_vec()));
    }

    #[test]
    fn kkp_f7_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(7, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[18;2~".to_vec()));
    }

    #[test]
    fn kkp_f8_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(8, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[19;2~".to_vec()));
    }

    #[test]
    fn kkp_f9_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(9, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[20;2~".to_vec()));
    }

    #[test]
    fn kkp_f10_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(10, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[21;2~".to_vec()));
    }

    #[test]
    fn kkp_f11_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(11, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[23;2~".to_vec()));
    }

    #[test]
    fn kkp_f12_with_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(12, SHIFT), 1);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[24;2~".to_vec()));
    }

    #[test]
    fn kkp_f6_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(6, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[17~"));
    }

    #[test]
    fn kkp_f7_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(7, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[18~"));
    }

    #[test]
    fn kkp_f8_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(8, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[19~"));
    }

    #[test]
    fn kkp_f9_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(9, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[20~"));
    }

    #[test]
    fn kkp_f10_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(10, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[21~"));
    }

    #[test]
    fn kkp_f11_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(11, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[23~"));
    }

    #[test]
    fn kkp_f12_no_modifier() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(12, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b"\x1b[24~"));
    }

    #[test]
    fn kkp_f_unknown() {
        let p = to_payload_kkp(&TerminalInput::FunctionKey(99, KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b""));
    }

    // ── KKP "modifier keys as keys" (flag 8 only) ────────────────────────────

    #[test]
    fn kkp_modifier_key_left_shift_report_all() {
        let p = to_payload_kkp(&TerminalInput::ShiftLeft(KeyModifiers::NONE), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57441u".to_vec()));
    }

    #[test]
    fn kkp_modifier_key_left_shift_without_report_all_is_empty() {
        // Flag 1 (disambiguate) only, no flag 8: no encoding for a bare
        // modifier-key press.
        let p = to_payload_kkp(&TerminalInput::ShiftLeft(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b""));
    }

    #[test]
    fn kkp_modifier_key_left_shift_with_extra_modifier() {
        // Left Shift pressed while Ctrl is already held: modifier param
        // reflects ctrl (1 + 4 = 5).
        let mods = KeyModifiers {
            ctrl: true,
            ..KeyModifiers::NONE
        };
        let p = to_payload_kkp(&TerminalInput::ShiftLeft(mods), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57441;5u".to_vec()));
    }

    #[test]
    fn kkp_modifier_key_right_shift_report_all() {
        let p = to_payload_kkp(&TerminalInput::ShiftRight(KeyModifiers::NONE), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57447u".to_vec()));
    }

    #[test]
    fn kkp_modifier_key_left_control_report_all() {
        let p = to_payload_kkp(&TerminalInput::ControlLeft(KeyModifiers::NONE), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57442u".to_vec()));
    }

    #[test]
    fn kkp_modifier_key_left_control_without_report_all_is_empty() {
        let p = to_payload_kkp(&TerminalInput::ControlLeft(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b""));
    }

    #[test]
    fn kkp_modifier_key_right_control_report_all() {
        let p = to_payload_kkp(&TerminalInput::ControlRight(KeyModifiers::NONE), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57448u".to_vec()));
    }

    #[test]
    fn kkp_modifier_key_left_alt_report_all() {
        let p = to_payload_kkp(&TerminalInput::AltLeft(KeyModifiers::NONE), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57443u".to_vec()));
    }

    #[test]
    fn kkp_modifier_key_left_alt_without_report_all_is_empty() {
        let p = to_payload_kkp(&TerminalInput::AltLeft(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b""));
    }

    #[test]
    fn kkp_modifier_key_right_alt_report_all() {
        let p = to_payload_kkp(&TerminalInput::AltRight(KeyModifiers::NONE), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57449u".to_vec()));
    }

    #[test]
    fn kkp_modifier_key_left_super_report_all() {
        let p = to_payload_kkp(&TerminalInput::SuperLeft(KeyModifiers::NONE), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57444u".to_vec()));
    }

    #[test]
    fn kkp_modifier_key_left_super_without_report_all_is_empty() {
        let p = to_payload_kkp(&TerminalInput::SuperLeft(KeyModifiers::NONE), 1);
        assert_eq!(p, TerminalInputPayload::Many(b""));
    }

    #[test]
    fn kkp_modifier_key_right_super_report_all() {
        let p = to_payload_kkp(&TerminalInput::SuperRight(KeyModifiers::NONE), 8);
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57450u".to_vec()));
    }

    #[test]
    fn legacy_modifier_keys_as_keys_are_always_empty() {
        // No legacy encoding exists for any of these, regardless of flags
        // (flags 0 forces the legacy path since neither bit 0 nor bit 3 is set).
        assert_eq!(
            to_payload_defaults(&TerminalInput::ShiftLeft(KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::ShiftRight(KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::ControlLeft(KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::ControlRight(KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::AltLeft(KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::AltRight(KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::SuperLeft(KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::SuperRight(KeyModifiers::NONE)),
            TerminalInputPayload::Many(b"")
        );
    }

    // ── KittyFunctional (keypad/media/ISO/lock/print/pause/menu) ────────────

    #[test]
    fn kkp_functional_lock_key_caps_lock_no_modifier() {
        let p = to_payload_kkp(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_CAPS_LOCK_CODEPOINT,
                mods: KeyModifiers::NONE,
            },
            8,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57358u".to_vec()));
    }

    #[test]
    fn kkp_functional_lock_key_caps_lock_with_shift_modifier() {
        let p = to_payload_kkp(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_CAPS_LOCK_CODEPOINT,
                mods: SHIFT,
            },
            8,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57358;2u".to_vec()));
    }

    #[test]
    fn kkp_functional_lock_key_caps_lock_release_event() {
        // Flags 2|8 (REPORT_EVENT_TYPES + REPORT_ALL), release event, no
        // modifiers: modifier field defaults to the literal 1 so the
        // `:3` event-type sub-field is unambiguous.
        let p = to_payload_kkp_event(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_CAPS_LOCK_CODEPOINT,
                mods: KeyModifiers::NONE,
            },
            2 | 8,
            KeyEventType::Release,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57358;1:3u".to_vec()));
    }

    #[test]
    fn kkp_functional_keypad_kp_enter_no_modifier() {
        let p = to_payload_kkp(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_KP_ENTER_CODEPOINT,
                mods: KeyModifiers::NONE,
            },
            8,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57414u".to_vec()));
    }

    #[test]
    fn kkp_functional_keypad_kp_enter_with_shift_modifier() {
        let p = to_payload_kkp(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_KP_ENTER_CODEPOINT,
                mods: SHIFT,
            },
            8,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57414;2u".to_vec()));
    }

    #[test]
    fn kkp_functional_keypad_kp_enter_release_event() {
        let p = to_payload_kkp_event(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_KP_ENTER_CODEPOINT,
                mods: KeyModifiers::NONE,
            },
            2 | 8,
            KeyEventType::Release,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57414;1:3u".to_vec()));
    }

    #[test]
    fn kkp_functional_media_play_no_modifier() {
        let p = to_payload_kkp(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_MEDIA_PLAY_CODEPOINT,
                mods: KeyModifiers::NONE,
            },
            8,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57428u".to_vec()));
    }

    #[test]
    fn kkp_functional_media_play_with_shift_modifier() {
        let p = to_payload_kkp(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_MEDIA_PLAY_CODEPOINT,
                mods: SHIFT,
            },
            8,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57428;2u".to_vec()));
    }

    #[test]
    fn kkp_functional_media_play_release_event() {
        let p = to_payload_kkp_event(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_MEDIA_PLAY_CODEPOINT,
                mods: KeyModifiers::NONE,
            },
            2 | 8,
            KeyEventType::Release,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57428;1:3u".to_vec()));
    }

    #[test]
    fn kkp_functional_iso_level3_shift_no_modifier() {
        let p = to_payload_kkp(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_ISO_LEVEL3_SHIFT_CODEPOINT,
                mods: KeyModifiers::NONE,
            },
            8,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57453u".to_vec()));
    }

    #[test]
    fn kkp_functional_iso_level3_shift_with_shift_modifier() {
        let p = to_payload_kkp(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_ISO_LEVEL3_SHIFT_CODEPOINT,
                mods: SHIFT,
            },
            8,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57453;2u".to_vec()));
    }

    #[test]
    fn kkp_functional_iso_level3_shift_release_event() {
        let p = to_payload_kkp_event(
            &TerminalInput::KittyFunctional {
                codepoint: KKP_ISO_LEVEL3_SHIFT_CODEPOINT,
                mods: KeyModifiers::NONE,
            },
            2 | 8,
            KeyEventType::Release,
        );
        assert_eq!(p, TerminalInputPayload::Owned(b"\x1b[57453;1:3u".to_vec()));
    }

    #[test]
    fn kkp_functional_non_kkp_path_produces_empty_payload() {
        // Outside the KKP path (flags 0), these keys have no legacy
        // encoding: no bytes are produced.
        assert_eq!(
            to_payload_defaults(&TerminalInput::KittyFunctional {
                codepoint: KKP_CAPS_LOCK_CODEPOINT,
                mods: KeyModifiers::NONE,
            }),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::KittyFunctional {
                codepoint: KKP_KP_ENTER_CODEPOINT,
                mods: KeyModifiers::NONE,
            }),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::KittyFunctional {
                codepoint: KKP_MEDIA_PLAY_CODEPOINT,
                mods: KeyModifiers::NONE,
            }),
            TerminalInputPayload::Many(b"")
        );
        assert_eq!(
            to_payload_defaults(&TerminalInput::KittyFunctional {
                codepoint: KKP_ISO_LEVEL3_SHIFT_CODEPOINT,
                mods: KeyModifiers::NONE,
            }),
            TerminalInputPayload::Many(b"")
        );
    }

    /// Documents (and exercises) the full `KittyFunctional` codepoint table against
    /// the upstream kitty functional-key spec values
    /// (`docs/keyboard-protocol.rst`, `.. functional key table`).
    #[test]
    fn kkp_functional_codepoint_table_matches_spec() {
        // Lock / system keys: 57358-57363
        assert_eq!(KKP_CAPS_LOCK_CODEPOINT, 57358);
        assert_eq!(KKP_SCROLL_LOCK_CODEPOINT, 57359);
        assert_eq!(KKP_NUM_LOCK_CODEPOINT, 57360);
        assert_eq!(KKP_PRINT_SCREEN_CODEPOINT, 57361);
        assert_eq!(KKP_PAUSE_CODEPOINT, 57362);
        assert_eq!(KKP_MENU_CODEPOINT, 57363);

        // Keypad: 57399-57427
        assert_eq!(KKP_KP_0_CODEPOINT, 57399);
        assert_eq!(KKP_KP_1_CODEPOINT, 57400);
        assert_eq!(KKP_KP_2_CODEPOINT, 57401);
        assert_eq!(KKP_KP_3_CODEPOINT, 57402);
        assert_eq!(KKP_KP_4_CODEPOINT, 57403);
        assert_eq!(KKP_KP_5_CODEPOINT, 57404);
        assert_eq!(KKP_KP_6_CODEPOINT, 57405);
        assert_eq!(KKP_KP_7_CODEPOINT, 57406);
        assert_eq!(KKP_KP_8_CODEPOINT, 57407);
        assert_eq!(KKP_KP_9_CODEPOINT, 57408);
        assert_eq!(KKP_KP_DECIMAL_CODEPOINT, 57409);
        assert_eq!(KKP_KP_DIVIDE_CODEPOINT, 57410);
        assert_eq!(KKP_KP_MULTIPLY_CODEPOINT, 57411);
        assert_eq!(KKP_KP_SUBTRACT_CODEPOINT, 57412);
        assert_eq!(KKP_KP_ADD_CODEPOINT, 57413);
        assert_eq!(KKP_KP_ENTER_CODEPOINT, 57414);
        assert_eq!(KKP_KP_EQUAL_CODEPOINT, 57415);
        assert_eq!(KKP_KP_SEPARATOR_CODEPOINT, 57416);
        assert_eq!(KKP_KP_LEFT_CODEPOINT, 57417);
        assert_eq!(KKP_KP_RIGHT_CODEPOINT, 57418);
        assert_eq!(KKP_KP_UP_CODEPOINT, 57419);
        assert_eq!(KKP_KP_DOWN_CODEPOINT, 57420);
        assert_eq!(KKP_KP_PAGE_UP_CODEPOINT, 57421);
        assert_eq!(KKP_KP_PAGE_DOWN_CODEPOINT, 57422);
        assert_eq!(KKP_KP_HOME_CODEPOINT, 57423);
        assert_eq!(KKP_KP_END_CODEPOINT, 57424);
        assert_eq!(KKP_KP_INSERT_CODEPOINT, 57425);
        assert_eq!(KKP_KP_DELETE_CODEPOINT, 57426);
        assert_eq!(KKP_KP_BEGIN_CODEPOINT, 57427);

        // Media keys: 57428-57440
        assert_eq!(KKP_MEDIA_PLAY_CODEPOINT, 57428);
        assert_eq!(KKP_MEDIA_PAUSE_CODEPOINT, 57429);
        assert_eq!(KKP_MEDIA_PLAY_PAUSE_CODEPOINT, 57430);
        assert_eq!(KKP_MEDIA_REVERSE_CODEPOINT, 57431);
        assert_eq!(KKP_MEDIA_STOP_CODEPOINT, 57432);
        assert_eq!(KKP_MEDIA_FAST_FORWARD_CODEPOINT, 57433);
        assert_eq!(KKP_MEDIA_REWIND_CODEPOINT, 57434);
        assert_eq!(KKP_MEDIA_TRACK_NEXT_CODEPOINT, 57435);
        assert_eq!(KKP_MEDIA_TRACK_PREVIOUS_CODEPOINT, 57436);
        assert_eq!(KKP_MEDIA_RECORD_CODEPOINT, 57437);
        assert_eq!(KKP_LOWER_VOLUME_CODEPOINT, 57438);
        assert_eq!(KKP_RAISE_VOLUME_CODEPOINT, 57439);
        assert_eq!(KKP_MUTE_VOLUME_CODEPOINT, 57440);

        // ISO level shifts: 57453-57454
        assert_eq!(KKP_ISO_LEVEL3_SHIFT_CODEPOINT, 57453);
        assert_eq!(KKP_ISO_LEVEL5_SHIFT_CODEPOINT, 57454);
    }

    // ── 70.A.1 regression: non-ASCII character encoding ─────────────────────

    /// `collect_text` must produce the raw UTF-8 byte sequence for non-ASCII
    /// characters, not a truncated single byte.  For example, 'é' (U+00E9) is
    /// encoded as the two-byte sequence [0xC3, 0xA9] in UTF-8.
    #[test]
    fn collect_text_non_ascii_utf8_encoding() {
        let inputs = collect_text("é");
        assert_eq!(inputs.len(), 1, "one input per character");
        assert_eq!(
            to_payload_defaults(&inputs[0]),
            TerminalInputPayload::Owned(vec![0xC3, 0xA9]),
            "é must encode as its UTF-8 bytes"
        );
    }

    /// `collect_text` must handle multi-codepoint strings correctly.
    #[test]
    fn collect_text_mixed_ascii_and_non_ascii() {
        // "aé" = 'a' (0x61) + 'é' (0xC3 0xA9) = 3 bytes total
        let inputs = collect_text("aé");
        assert_eq!(inputs.len(), 2, "one input per character");
        let bytes: Vec<u8> = inputs
            .iter()
            .flat_map(|i| match to_payload_defaults(i) {
                TerminalInputPayload::Single(b) => vec![b],
                TerminalInputPayload::Many(bs) => bs.to_vec(),
                TerminalInputPayload::Owned(bs) => bs,
            })
            .collect();
        assert_eq!(
            bytes,
            "aé".as_bytes(),
            "mixed ASCII+non-ASCII must encode as UTF-8"
        );
    }

    /// Plain typed text under kitty flag 8 is one key per character: `é` is
    /// `CSI 233 u`, not one key per UTF-8 byte (`CSI 195 u CSI 169 u`).
    #[test]
    fn collect_text_non_ascii_under_report_all_is_one_key_per_character() {
        let encode = |text: &str, flags: u32| -> Vec<u8> {
            collect_text(text)
                .iter()
                .flat_map(|i| match to_payload_kkp(i, flags) {
                    TerminalInputPayload::Single(b) => vec![b],
                    TerminalInputPayload::Many(bs) => bs.to_vec(),
                    TerminalInputPayload::Owned(bs) => bs,
                })
                .collect()
        };
        assert_eq!(encode("\u{e9}", 8), b"\x1b[233u");
        assert_eq!(encode("\u{c9}", 8), b"\x1b[233;2u");
        assert_eq!(encode("a\u{1f600}", 8), b"\x1b[97u\x1b[128512u");
        // Without flag 8 the character is typed as it is.
        assert_eq!(encode("\u{e9}", 1), b"\xc3\xa9");
    }

    /// The protocol reports the shifted key only when Shift is among the
    /// modifiers. Each literal below is worked out from the spec, with the
    /// modifier parameter `1 + shift(1) + alt(2) + ctrl(4)`.
    #[test]
    fn build_csi_u_reports_the_shifted_key_only_when_shift_is_held() {
        let csi_u = |codepoint, modifier| {
            let payload = TerminalInput::build_csi_u(
                S8c1t::SevenBit,
                codepoint,
                modifier,
                4,
                &KeyEventMeta::PRESS,
            );
            let TerminalInputPayload::Owned(bytes) = payload else {
                panic!("expected an owned payload, got {payload:?}");
            };
            bytes
        };
        // No modifiers, Alt only and Ctrl only: no Shift, no shifted key.
        assert_eq!(csi_u(98, None), b"\x1b[98u");
        assert_eq!(csi_u(98, Some(3)), b"\x1b[98;3u");
        assert_eq!(csi_u(98, Some(5)), b"\x1b[98;5u");
        assert_eq!(csi_u(49, None), b"\x1b[49u");
        // Shift, alone or with other modifiers: the shifted key is reported.
        assert_eq!(csi_u(98, Some(2)), b"\x1b[98:66:98;2u");
        assert_eq!(csi_u(98, Some(6)), b"\x1b[98:66:98;6u");
        assert_eq!(csi_u(49, Some(2)), b"\x1b[49:33:49;2u");
    }

    /// The `u8::try_from(codepoint)` conversion inside `build_csi_u` is only
    /// reached when `codepoint <= 127`, so it is guaranteed to succeed.  This
    /// test verifies that the `us_qwerty_shifted` helper handles the ASCII
    /// boundary without panicking.
    #[test]
    fn build_csi_u_report_alt_ascii_boundary() {
        let meta = KeyEventMeta::PRESS;
        // codepoint 127 (DEL) is the highest ASCII value — must not panic.
        let p = TerminalInput::build_csi_u(S8c1t::SevenBit, 127, None, 4, &meta);
        // We just verify it produces some Owned payload without panic.
        assert!(matches!(p, TerminalInputPayload::Owned(_)));
    }
}

/// Every generated CSI / SS3 introducer follows S8C1T.
///
/// The 8-bit column is written out in full, not derived from the 7-bit one,
/// so a table row fails if an encoder forgets to route its introducer.
#[cfg(test)]
mod s8c1t_tests {
    use super::*;

    const NONE: KeyModifiers = KeyModifiers::NONE;
    const SHIFT: KeyModifiers = KeyModifiers {
        shift: true,
        ..KeyModifiers::NONE
    };

    /// One encoder case: the key, the mode inputs that select the encoder,
    /// and the exact bytes expected in each framing.
    struct Row {
        name: &'static str,
        key: TerminalInput,
        decckm: Decckm,
        modify_other_keys: u8,
        application_escape_key: ApplicationEscapeKey,
        kitty_flags: u32,
        seven_bit: &'static [u8],
        eight_bit: &'static [u8],
    }

    fn row(
        name: &'static str,
        key: TerminalInput,
        seven_bit: &'static [u8],
        eight_bit: &'static [u8],
    ) -> Row {
        Row {
            name,
            key,
            decckm: Decckm::Ansi,
            modify_other_keys: 0,
            application_escape_key: ApplicationEscapeKey::Reset,
            kitty_flags: 0,
            seven_bit,
            eight_bit,
        }
    }

    fn encode(row: &Row, s8c1t: S8c1t, meta: &KeyEventMeta) -> Vec<u8> {
        match row.key.to_payload(
            row.decckm,
            row.modify_other_keys,
            row.application_escape_key,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            row.kitty_flags,
            s8c1t,
            meta,
        ) {
            TerminalInputPayload::Single(b) => vec![b],
            TerminalInputPayload::Many(bs) => bs.to_vec(),
            TerminalInputPayload::Owned(bs) => bs,
        }
    }

    fn assert_rows(rows: &[Row]) {
        for r in rows {
            assert_eq!(
                encode(r, S8c1t::SevenBit, &KeyEventMeta::PRESS),
                r.seven_bit,
                "{}: 7-bit",
                r.name
            );
            assert_eq!(
                encode(r, S8c1t::EightBit, &KeyEventMeta::PRESS),
                r.eight_bit,
                "{}: 8-bit",
                r.name
            );
        }
    }

    #[test]
    fn introducer_bytes_table() {
        let cases = [
            (Introducer::Csi, S8c1t::SevenBit, &b"\x1b["[..]),
            (Introducer::Csi, S8c1t::EightBit, b"\x9b"),
            (Introducer::Ss3, S8c1t::SevenBit, b"\x1bO"),
            (Introducer::Ss3, S8c1t::EightBit, b"\x8f"),
        ];
        for (intro, mode, expected) in cases {
            assert_eq!(intro.bytes(mode), expected, "{intro:?} {mode:?}");
            assert_eq!(
                intro.frame(mode, b"1;2A"),
                [expected, b"1;2A"].concat(),
                "{intro:?} {mode:?} frame"
            );
        }
    }

    #[test]
    fn legacy_cursor_and_navigation_keys() {
        let app = |mut r: Row| {
            r.decckm = Decckm::Application;
            r
        };
        assert_rows(&[
            row("up", TerminalInput::ArrowUp(NONE), b"\x1b[A", b"\x9bA"),
            row("down", TerminalInput::ArrowDown(NONE), b"\x1b[B", b"\x9bB"),
            row(
                "right",
                TerminalInput::ArrowRight(NONE),
                b"\x1b[C",
                b"\x9bC",
            ),
            row("left", TerminalInput::ArrowLeft(NONE), b"\x1b[D", b"\x9bD"),
            row("home", TerminalInput::Home(NONE), b"\x1b[H", b"\x9bH"),
            row("end", TerminalInput::End(NONE), b"\x1b[F", b"\x9bF"),
            app(row(
                "up, DECCKM",
                TerminalInput::ArrowUp(NONE),
                b"\x1bOA",
                b"\x8fA",
            )),
            app(row(
                "down, DECCKM",
                TerminalInput::ArrowDown(NONE),
                b"\x1bOB",
                b"\x8fB",
            )),
            app(row(
                "right, DECCKM",
                TerminalInput::ArrowRight(NONE),
                b"\x1bOC",
                b"\x8fC",
            )),
            app(row(
                "left, DECCKM",
                TerminalInput::ArrowLeft(NONE),
                b"\x1bOD",
                b"\x8fD",
            )),
            app(row(
                "home, DECCKM",
                TerminalInput::Home(NONE),
                b"\x1bOH",
                b"\x8fH",
            )),
            app(row(
                "end, DECCKM",
                TerminalInput::End(NONE),
                b"\x1bOF",
                b"\x8fF",
            )),
            // A modifier forces the CSI form even under DECCKM.
            app(row(
                "shift+up, DECCKM",
                TerminalInput::ArrowUp(SHIFT),
                b"\x1b[1;2A",
                b"\x9b1;2A",
            )),
            row(
                "shift+home",
                TerminalInput::Home(SHIFT),
                b"\x1b[1;2H",
                b"\x9b1;2H",
            ),
            row("delete", TerminalInput::Delete(NONE), b"\x1b[3~", b"\x9b3~"),
            row("insert", TerminalInput::Insert(NONE), b"\x1b[2~", b"\x9b2~"),
            row(
                "page up",
                TerminalInput::PageUp(NONE),
                b"\x1b[5~",
                b"\x9b5~",
            ),
            row(
                "page down",
                TerminalInput::PageDown(NONE),
                b"\x1b[6~",
                b"\x9b6~",
            ),
            row(
                "shift+delete",
                TerminalInput::Delete(SHIFT),
                b"\x1b[3;2~",
                b"\x9b3;2~",
            ),
            row(
                "shift+page down",
                TerminalInput::PageDown(SHIFT),
                b"\x1b[6;2~",
                b"\x9b6;2~",
            ),
        ]);
    }

    #[test]
    fn legacy_function_keys() {
        assert_rows(&[
            row(
                "F1 (SS3)",
                TerminalInput::FunctionKey(1, NONE),
                b"\x1bOP",
                b"\x8fP",
            ),
            row(
                "F2 (SS3)",
                TerminalInput::FunctionKey(2, NONE),
                b"\x1bOQ",
                b"\x8fQ",
            ),
            row(
                "F3 (SS3)",
                TerminalInput::FunctionKey(3, NONE),
                b"\x1bOR",
                b"\x8fR",
            ),
            row(
                "F4 (SS3)",
                TerminalInput::FunctionKey(4, NONE),
                b"\x1bOS",
                b"\x8fS",
            ),
            row(
                "F5 (CSI ~)",
                TerminalInput::FunctionKey(5, NONE),
                b"\x1b[15~",
                b"\x9b15~",
            ),
            row(
                "F12 (CSI ~)",
                TerminalInput::FunctionKey(12, NONE),
                b"\x1b[24~",
                b"\x9b24~",
            ),
            row(
                "shift+F1 (CSI)",
                TerminalInput::FunctionKey(1, SHIFT),
                b"\x1b[1;2P",
                b"\x9b1;2P",
            ),
            row(
                "shift+F5 (CSI ~)",
                TerminalInput::FunctionKey(5, SHIFT),
                b"\x1b[15;2~",
                b"\x9b15;2~",
            ),
        ]);
    }

    #[test]
    fn legacy_focus_reports() {
        assert_rows(&[
            row("focus in", TerminalInput::InFocus, b"\x1b[I", b"\x9bI"),
            row("focus out", TerminalInput::LostFocus, b"\x1b[O", b"\x9bO"),
        ]);
    }

    #[test]
    fn modify_other_keys_and_application_escape() {
        let mut ctrl = row(
            "modifyOtherKeys 2 ctrl+a",
            TerminalInput::Ctrl(b'a'),
            b"\x1b[27;5;97~",
            b"\x9b27;5;97~",
        );
        ctrl.modify_other_keys = 2;
        let mut esc = row(
            "application escape key",
            TerminalInput::Escape,
            b"\x1b[27;1;27~",
            b"\x9b27;1;27~",
        );
        esc.application_escape_key = ApplicationEscapeKey::Set;
        assert_rows(&[ctrl, esc]);
    }

    #[test]
    fn kitty_csi_u_encodings() {
        let kkp = |mut r: Row, flags: u32| {
            r.kitty_flags = flags;
            r
        };
        assert_rows(&[
            kkp(
                row(
                    "disambiguate ctrl+a",
                    TerminalInput::Ctrl(b'a'),
                    b"\x1b[97;5u",
                    b"\x9b97;5u",
                ),
                1,
            ),
            kkp(
                row(
                    "disambiguate escape",
                    TerminalInput::Escape,
                    b"\x1b[27u",
                    b"\x9b27u",
                ),
                1,
            ),
            kkp(
                row(
                    "report-all enter",
                    TerminalInput::Enter,
                    b"\x1b[13u",
                    b"\x9b13u",
                ),
                8,
            ),
            kkp(
                row(
                    "report-all text key",
                    TerminalInput::Ascii(b'a'),
                    b"\x1b[97u",
                    b"\x9b97u",
                ),
                8,
            ),
            kkp(
                row(
                    "F13",
                    TerminalInput::FunctionKey(13, NONE),
                    b"\x1b[57376u",
                    b"\x9b57376u",
                ),
                1,
            ),
            kkp(
                row(
                    "modifier key as key",
                    TerminalInput::ShiftLeft(NONE),
                    b"\x1b[57441u",
                    b"\x9b57441u",
                ),
                8,
            ),
            kkp(
                row(
                    "kitty functional",
                    TerminalInput::KittyFunctional {
                        codepoint: KKP_KP_0_CODEPOINT,
                        mods: SHIFT,
                    },
                    b"\x1b[57399;2u",
                    b"\x9b57399;2u",
                ),
                1,
            ),
        ]);
    }

    #[test]
    fn kitty_mode_press_of_functional_keys_keeps_legacy_form() {
        let kkp = |mut r: Row| {
            r.kitty_flags = 1;
            r
        };
        assert_rows(&[
            kkp(row(
                "up press",
                TerminalInput::ArrowUp(NONE),
                b"\x1b[A",
                b"\x9bA",
            )),
            kkp({
                let mut r = row(
                    "up press, DECCKM",
                    TerminalInput::ArrowUp(NONE),
                    b"\x1bOA",
                    b"\x8fA",
                );
                r.decckm = Decckm::Application;
                r
            }),
            kkp(row(
                "shift+end press",
                TerminalInput::End(SHIFT),
                b"\x1b[1;2F",
                b"\x9b1;2F",
            )),
            kkp(row(
                "F1 press",
                TerminalInput::FunctionKey(1, NONE),
                b"\x1bOP",
                b"\x8fP",
            )),
            kkp(row(
                "F3 press (tilde form)",
                TerminalInput::FunctionKey(3, NONE),
                b"\x1b[13~",
                b"\x9b13~",
            )),
            kkp(row(
                "F5 press",
                TerminalInput::FunctionKey(5, NONE),
                b"\x1b[15~",
                b"\x9b15~",
            )),
            kkp(row(
                "delete press",
                TerminalInput::Delete(NONE),
                b"\x1b[3~",
                b"\x9b3~",
            )),
            kkp(row("focus in", TerminalInput::InFocus, b"\x1b[I", b"\x9bI")),
            kkp(row(
                "focus out",
                TerminalInput::LostFocus,
                b"\x1b[O",
                b"\x9bO",
            )),
        ]);
    }

    #[test]
    fn kitty_event_type_encodings() {
        // Flags 1 | 2: repeat and release must carry `:<event>`.
        let release = KeyEventMeta {
            event_type: KeyEventType::Release,
            associated_text: None,
        };
        let cases: [(&str, TerminalInput, &[u8], &[u8]); 6] = [
            (
                "up release",
                TerminalInput::ArrowUp(NONE),
                b"\x1b[1;1:3A",
                b"\x9b1;1:3A",
            ),
            (
                "home release",
                TerminalInput::Home(SHIFT),
                b"\x1b[1;2:3H",
                b"\x9b1;2:3H",
            ),
            (
                "F1 release",
                TerminalInput::FunctionKey(1, NONE),
                b"\x1b[1;1:3P",
                b"\x9b1;1:3P",
            ),
            (
                "F5 release",
                TerminalInput::FunctionKey(5, NONE),
                b"\x1b[15;1:3~",
                b"\x9b15;1:3~",
            ),
            (
                "delete release",
                TerminalInput::Delete(NONE),
                b"\x1b[3;1:3~",
                b"\x9b3;1:3~",
            ),
            (
                "text release",
                TerminalInput::Ascii(b'a'),
                b"\x1b[97;1:3u",
                b"\x9b97;1:3u",
            ),
        ];
        for (name, key, seven_bit, eight_bit) in cases {
            let mut r = row(name, key, seven_bit, eight_bit);
            r.kitty_flags = 3;
            assert_eq!(
                encode(&r, S8c1t::SevenBit, &release),
                seven_bit,
                "{name}: 7-bit"
            );
            assert_eq!(
                encode(&r, S8c1t::EightBit, &release),
                eight_bit,
                "{name}: 8-bit"
            );
        }
    }

    #[test]
    fn kitty_associated_text_field_is_framed() {
        let mut r = row(
            "associated text",
            TerminalInput::Ascii(b'a'),
            b"\x1b[97;1;97u",
            b"\x9b97;1;97u",
        );
        r.kitty_flags = 8 | 16;
        let meta = KeyEventMeta {
            event_type: KeyEventType::Press,
            associated_text: Some("a".to_owned()),
        };
        assert_eq!(encode(&r, S8c1t::SevenBit, &meta), r.seven_bit);
        assert_eq!(encode(&r, S8c1t::EightBit, &meta), r.eight_bit);
    }

    /// Keys that never carry an introducer are identical in both modes.
    #[test]
    fn introducer_free_keys_are_mode_independent() {
        assert_rows(&[
            row("text", TerminalInput::Ascii(b'a'), b"a", b"a"),
            row("ctrl+c", TerminalInput::Ctrl(b'c'), b"\x03", b"\x03"),
            row("enter", TerminalInput::Enter, b"\r", b"\r"),
            row("tab", TerminalInput::Tab, b"\t", b"\t"),
            row("backspace", TerminalInput::Backspace, b"\x7f", b"\x7f"),
            row("escape", TerminalInput::Escape, b"\x1b", b"\x1b"),
        ]);
    }

    /// An Alt-prefixed `[` or `O` is `ESC` plus a character, not an
    /// introducer, so S8C1T must leave it alone.
    #[test]
    fn alt_prefixed_bracket_and_o_are_not_rewritten() {
        for text in *b"[O" {
            let inputs = [TerminalInput::Ascii(0x1b), TerminalInput::Ascii(text)];
            for mode in [S8c1t::SevenBit, S8c1t::EightBit] {
                let bytes: Vec<u8> = inputs
                    .iter()
                    .flat_map(|input| {
                        match input.to_payload(
                            Decckm::Ansi,
                            0,
                            ApplicationEscapeKey::Reset,
                            Decbkm::BackarrowSendsDel,
                            Lnm::LineFeed,
                            0,
                            mode,
                            &KeyEventMeta::PRESS,
                        ) {
                            TerminalInputPayload::Single(b) => vec![b],
                            TerminalInputPayload::Many(bs) => bs.to_vec(),
                            TerminalInputPayload::Owned(bs) => bs,
                        }
                    })
                    .collect();
                assert_eq!(bytes, [0x1b, text], "{mode:?}");
            }
        }
    }

    /// 7-bit static keys stay borrowed slices, so the common path does not
    /// allocate.
    #[test]
    fn seven_bit_fixed_sequences_stay_borrowed() {
        let r = row("up", TerminalInput::ArrowUp(NONE), b"", b"");
        let payload = r.key.to_payload(
            r.decckm,
            0,
            ApplicationEscapeKey::Reset,
            Decbkm::BackarrowSendsDel,
            Lnm::LineFeed,
            0,
            S8c1t::SevenBit,
            &KeyEventMeta::PRESS,
        );
        assert_eq!(payload, TerminalInputPayload::Many(b"\x1b[A"));
    }
}
