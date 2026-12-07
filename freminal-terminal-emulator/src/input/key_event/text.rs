// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Native encoding of the keys that produce text.
//!
//! The encodings follow the kitty keyboard protocol
//! (<https://sw.kovidgoyal.net/kitty/keyboard-protocol/>, sections "Legacy text
//! keys", "Legacy ctrl mapping of ASCII keys", "Disambiguate escape codes" and
//! "Report all keys as escape codes") and xterm's `modifyOtherKeys`
//! (<https://invisible-island.net/xterm/ctlseqs/ctlseqs.html>).
//!
//! The text a key sends is the event's text when it has some, else the shifted
//! character when Shift is held and the key has one, else the key itself. The
//! code point of every `CSI u` form is the key's un-shifted character.
//!
//! - **Legacy**, when none of the flags *disambiguate escape codes* (1),
//!   *report event types* (2) or *report all keys as escape codes* (8) is set,
//!   and always in VT52 mode. A release sends nothing and a repeat is a press.
//!   - While `?1036` is reset Alt is ignored by every rule below, as if it were
//!     not held (Alt+`ä` is `ä`, and Ctrl+Alt+Super+`a` is `CSI 97;13u`).
//!   - The listed keys are `a` to `z`, `0` to `9`, `` ` - = [ ] \ ; ' , . / `` and
//!     Space. With no modifier or with Shift only they send their text. Alt adds
//!     an `ESC` prefix. Ctrl sends the byte of the spec's Ctrl table, and a key
//!     the table does not list, such as `-`, is sent unchanged. Ctrl+Alt is the
//!     Ctrl byte with the `ESC` prefix. Every other combination (Ctrl+Shift, and
//!     anything with Super, Hyper or Meta) is `CSI <code> ; <modifiers> u`.
//!   - A key that is not listed, such as a non-ASCII letter, sends its text with
//!     no modifier or Shift only. With exactly Ctrl, Alt or Ctrl+Alt held and a
//!     listed key at the same physical position (its base-layout key) it is
//!     encoded as that listed key, so Ctrl+C on a Cyrillic layout is still
//!     `0x03`, and Alt sends the listed key's character after `ESC`. Every other
//!     combination is `CSI <code> ; <modifiers> u`.
//!   - `modifyOtherKeys` level 2 turns a key held with Ctrl or Alt into
//!     `CSI 27 ; <modifiers> ; <code> ~`, where the code is the shifted
//!     character when Shift is held, or the key itself. It reports Alt whatever
//!     `?1036` says, and it takes the typed key's code, not the base-layout key's.
//!     Level 1 keeps the table above.
//!   - Caps Lock and Num Lock never count as a modifier.
//! - **Kitty**, when any of flags 1, 2 or 8 is set. `modifyOtherKeys` and `?1036`
//!   do not apply. Under flag 8 every key is `CSI <code> [; <modifiers> [:
//!   <event>]] u`. Without it, a key held with no modifier but Shift and the
//!   locks sends its text, and a key held with Alt, Ctrl, Super, Hyper or Meta
//!   sends the `CSI u` form. The lock bits are part of the modifier parameter of
//!   every `CSI u` form. A release is reported only under flag 2.
//!
//! In VT52 mode no `CSI` form is parsed, so a key that would be one is encoded as
//! the adapter does.
//!
//! A plain one-byte press is a single byte; every other sequence is written into
//! one `Vec`.

use freminal_common::buffer_states::modes::{
    decanm::Decanm, meta_sends_escape::MetaSendsEscape, s8c1t::S8c1t,
};

use super::sequence::{
    FLAG_REPORT_ALL, FLAG_REPORT_EVENTS, Family, Params, SEQUENCE_CAPACITY, legacy_modifier,
    nothing, write_numbered,
};
use super::{EncodeModes, KeyEvent, TextKey};
use crate::input::{Introducer, KeyEventType, KeyModifiers, TerminalInputPayload};

/// The flag that reports alternate keys.
const FLAG_ALTERNATE_KEYS: u32 = 4;
/// The flag that reports associated text.
const FLAG_ASSOCIATED_TEXT: u32 = 16;

/// The `modifyOtherKeys` level from which a key held with Ctrl or Alt is
/// `CSI 27 ; m ; code ~`.
const MODIFY_OTHER_KEYS_FULL: u8 = 2;

/// The escape byte that prefixes Alt text.
const ESC: u8 = 0x1b;

/// The modifier combinations the spec's legacy text-key algorithm describes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Held {
    /// No modifier.
    Plain,
    /// Shift.
    Shift,
    /// Alt.
    Alt,
    /// Shift and Alt.
    AltShift,
    /// Ctrl.
    Ctrl,
    /// Ctrl and Alt.
    CtrlAlt,
}

impl Held {
    /// The combination `mods` is, ignoring the lock bits, or `None` for one the
    /// legacy algorithm does not describe: Ctrl with Shift, and anything with
    /// Super, Hyper or Meta.
    const fn of(mods: KeyModifiers) -> Option<Self> {
        if mods.super_key || mods.hyper || mods.meta {
            return None;
        }
        Some(match (mods.shift, mods.ctrl, mods.alt) {
            (false, false, false) => Self::Plain,
            (true, false, false) => Self::Shift,
            (false, false, true) => Self::Alt,
            (true, false, true) => Self::AltShift,
            (false, true, false) => Self::Ctrl,
            (false, true, true) => Self::CtrlAlt,
            (_, true, _) => return None,
        })
    }
}

/// Whether a text is preceded by `ESC`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Prefix {
    Absent,
    Present,
}

/// What the legacy family sends for a key.
enum Legacy {
    /// Plain bytes.
    Bytes(TerminalInputPayload),
    /// `CSI <code> ; <modifiers> u`.
    CsiU {
        /// The key's un-shifted code point.
        code: u32,
        /// The legacy modifier parameter.
        modifier: Option<u16>,
    },
    /// `CSI 27 ; <modifiers> ; <code> ~`.
    ModifyOtherKeys {
        /// The code of the character the key typed.
        code: u32,
        /// The legacy modifier parameter.
        modifier: u16,
    },
}

/// Whether `key` is one of the keys the legacy text-key algorithm lists.
const fn is_listed(key: char) -> bool {
    matches!(
        key,
        'a'..='z'
            | '0'..='9'
            | '`'
            | '-'
            | '='
            | '['
            | ']'
            | '\\'
            | ';'
            | '\''
            | ','
            | '.'
            | '/'
            | ' '
    )
}

/// The byte the spec's Ctrl table gives a listed key, or `None` for a key that
/// is not ASCII.
///
/// A key the table does not list, such as `-` or `=`, is left untouched. The
/// table's rows for the shifted characters (`?`, `@`, `^`, `_`, `~`) are not
/// reachable here: Ctrl with Shift is never a table lookup.
fn ctrl_byte(key: char) -> Option<u8> {
    let byte = u8::try_from(key).ok().filter(u8::is_ascii)?;
    Some(match byte {
        b' ' | b'2' => 0,
        b'3' | b'[' => 27,
        b'4' | b'\\' => 28,
        b'5' | b']' => 29,
        b'6' => 30,
        b'/' | b'7' => 31,
        b'8' => 127,
        b'a'..=b'z' => byte & 0x1f,
        unchanged => unchanged,
    })
}

/// The character a key types when the event has no text: the shifted character
/// when Shift is held and the key has one, else the key.
fn typed_char(event: &KeyEvent, key: TextKey) -> char {
    if event.mods.shift {
        key.shifted.unwrap_or(key.unshifted)
    } else {
        key.unshifted
    }
}

/// Call `send` with the text `event` types: its text, else the shifted character
/// when Shift is held and the key has one, else the key.
fn with_typed<R>(event: &KeyEvent, key: TextKey, send: impl FnOnce(&str) -> R) -> R {
    if let Some(text) = event.text.as_deref().filter(|text| !text.is_empty()) {
        return send(text);
    }
    let mut buffer = [0_u8; 4];
    send(typed_char(event, key).encode_utf8(&mut buffer))
}

/// `text` after `prefix`: a single byte when it is one byte with no prefix.
fn text_payload(prefix: Prefix, text: &str) -> TerminalInputPayload {
    match (prefix, text.as_bytes()) {
        (Prefix::Absent, [byte]) => TerminalInputPayload::Single(*byte),
        (Prefix::Absent, bytes) => TerminalInputPayload::Owned(bytes.to_vec()),
        (Prefix::Present, bytes) => {
            let mut sent = Vec::with_capacity(bytes.len() + 1);
            sent.push(ESC);
            sent.extend_from_slice(bytes);
            TerminalInputPayload::Owned(sent)
        }
    }
}

/// The Ctrl byte of `key` after `prefix`, or nothing for a key with none.
fn ctrl_payload(prefix: Prefix, key: char) -> TerminalInputPayload {
    ctrl_byte(key).map_or_else(nothing, |byte| match prefix {
        Prefix::Absent => TerminalInputPayload::Single(byte),
        Prefix::Present => TerminalInputPayload::Owned(vec![ESC, byte]),
    })
}

/// The bytes of a listed key held with `held`: its text, with the Alt prefix, or
/// its Ctrl byte.
fn listed(event: &KeyEvent, key: TextKey, held: Held) -> TerminalInputPayload {
    match held {
        Held::Plain | Held::Shift => {
            with_typed(event, key, |text| text_payload(Prefix::Absent, text))
        }
        Held::Alt | Held::AltShift => {
            with_typed(event, key, |text| text_payload(Prefix::Present, text))
        }
        Held::Ctrl => ctrl_payload(Prefix::Absent, key.unshifted),
        Held::CtrlAlt => ctrl_payload(Prefix::Present, key.unshifted),
    }
}

/// The modifiers the legacy family acts on: `held` with Alt dropped while `?1036`
/// is reset, because Alt is then not a prefix and is ignored altogether.
const fn legacy_held(held: KeyModifiers, meta_sends_escape: MetaSendsEscape) -> KeyModifiers {
    match meta_sends_escape {
        MetaSendsEscape::Set => held,
        MetaSendsEscape::Reset | MetaSendsEscape::Query => KeyModifiers { alt: false, ..held },
    }
}

/// What the legacy family sends for a press or repeat.
fn legacy(event: &KeyEvent, key: TextKey, modes: &EncodeModes) -> Legacy {
    // `modifyOtherKeys` level 2 reports Alt whatever `?1036` says.
    if modes.modify_other_keys >= MODIFY_OTHER_KEYS_FULL
        && (event.mods.ctrl || event.mods.alt)
        && let Some(modifier) = legacy_modifier(event.mods)
    {
        return Legacy::ModifyOtherKeys {
            code: u32::from(typed_char(event, key)),
            modifier,
        };
    }
    let pressed = legacy_held(event.mods, modes.meta_sends_escape);
    let csi_u = Legacy::CsiU {
        code: u32::from(key.unshifted),
        modifier: legacy_modifier(pressed),
    };
    let Some(held) = Held::of(pressed) else {
        return csi_u;
    };
    if is_listed(key.unshifted) {
        return Legacy::Bytes(listed(event, key, held));
    }
    match (held, key.base_layout.filter(|base| is_listed(*base))) {
        (Held::Plain | Held::Shift, _) => Legacy::Bytes(with_typed(event, key, |text| {
            text_payload(Prefix::Absent, text)
        })),
        // A key that is not listed, with a listed key at its physical position, is
        // that listed key: Alt sends its character after `ESC`.
        (Held::Alt, Some(base)) => {
            let mut buffer = [0_u8; 4];
            Legacy::Bytes(text_payload(Prefix::Present, base.encode_utf8(&mut buffer)))
        }
        (Held::Ctrl, Some(base)) => Legacy::Bytes(ctrl_payload(Prefix::Absent, base)),
        (Held::CtrlAlt, Some(base)) => Legacy::Bytes(ctrl_payload(Prefix::Present, base)),
        (Held::Alt | Held::AltShift | Held::Ctrl | Held::CtrlAlt, None) | (Held::AltShift, _) => {
            csi_u
        }
    }
}

/// `CSI <code> ; <modifiers> u` with the event field.
fn csi_u(code: u32, params: Params, s8c1t: S8c1t) -> TerminalInputPayload {
    let mut bytes = Vec::with_capacity(SEQUENCE_CAPACITY);
    bytes.extend_from_slice(Introducer::Csi.bytes(s8c1t));
    write_numbered(&mut bytes, code, params, b'u');
    TerminalInputPayload::Owned(bytes)
}

/// `CSI 27 ; <modifier> ; <code> ~`, xterm's `modifyOtherKeys` form.
fn modify_other_keys(code: u32, modifier: u16, s8c1t: S8c1t) -> TerminalInputPayload {
    use std::io::Write as _;

    let mut bytes = Vec::with_capacity(SEQUENCE_CAPACITY);
    bytes.extend_from_slice(Introducer::Csi.bytes(s8c1t));
    // Writing to a `Vec<u8>` cannot fail.
    let _ = write!(bytes, "27;{modifier};{code}~");
    TerminalInputPayload::Owned(bytes)
}

/// The bytes of a press or repeat in the legacy family, or `None` for a `CSI`
/// form in VT52 mode, which the caller encodes.
fn encode_legacy(
    event: &KeyEvent,
    key: TextKey,
    modes: &EncodeModes,
) -> Option<TerminalInputPayload> {
    if event.event == KeyEventType::Release {
        return Some(nothing());
    }
    let in_vt52 = matches!(modes.vt52, Decanm::Vt52);
    match legacy(event, key, modes) {
        Legacy::Bytes(payload) => Some(payload),
        Legacy::CsiU { .. } | Legacy::ModifyOtherKeys { .. } if in_vt52 => None,
        // TODO(137.15): see `encode_kitty`; the same fields apply to the legacy
        // `CSI u` form.
        Legacy::CsiU { .. }
            if carries_alternate_or_text_field(event, key, modes.kitty_keyboard_flags) =>
        {
            None
        }
        Legacy::CsiU { code, modifier } => Some(csi_u(
            code,
            Params {
                modifier,
                event: None,
            },
            modes.s8c1t,
        )),
        Legacy::ModifyOtherKeys { code, modifier } => {
            Some(modify_other_keys(code, modifier, modes.s8c1t))
        }
    }
}

/// Whether the `CSI u` form of `event` would carry a field of flag 4 (the
/// shifted key while Shift is held, and the base-layout key) or flag 16 (the
/// associated text).
fn carries_alternate_or_text_field(event: &KeyEvent, key: TextKey, flags: u32) -> bool {
    let alternate = flags & FLAG_ALTERNATE_KEYS != 0
        && (key.base_layout.is_some() || (event.mods.shift && key.shifted.is_some()));
    let text = flags & FLAG_ASSOCIATED_TEXT != 0
        && event.text.as_deref().is_some_and(|text| !text.is_empty());
    alternate || text
}

/// The bytes of an event in the kitty family, or `None` for a `CSI u` form that
/// carries a field of flag 4 or 16.
fn encode_kitty(
    event: &KeyEvent,
    key: TextKey,
    modes: &EncodeModes,
) -> Option<TerminalInputPayload> {
    let flags = modes.kitty_keyboard_flags;
    let reports_events = flags & FLAG_REPORT_EVENTS != 0;
    // A release is reported only under flag 2; without it the application would
    // otherwise see the key a second time. A repeat is a press.
    if event.event == KeyEventType::Release && !reports_events {
        return Some(nothing());
    }
    let pressed = event.mods;
    let sends_text = flags & FLAG_REPORT_ALL == 0
        && !(pressed.alt || pressed.ctrl || pressed.super_key || pressed.hyper || pressed.meta)
        && event.event != KeyEventType::Release;
    if sends_text {
        return Some(with_typed(event, key, |text| {
            text_payload(Prefix::Absent, text)
        }));
    }
    // TODO(137.15): flags 4 and 16 add fields to the `CSI u` form; until they are
    // encoded here the adapter produces those events.
    if carries_alternate_or_text_field(event, key, flags) {
        return None;
    }
    let params = Params {
        modifier: pressed.modifier_param(),
        event: if reports_events {
            event.event.kkp_code()
        } else {
            None
        },
    };
    Some(csi_u(u32::from(key.unshifted), params, modes.s8c1t))
}

/// The bytes for `event` of a key that produces text, or `None` when the caller
/// must encode it.
pub(super) fn encode(
    event: &KeyEvent,
    key: TextKey,
    modes: &EncodeModes,
) -> Option<TerminalInputPayload> {
    // The kitty forms are not parsed in VT52 mode, so the legacy family applies.
    let family = if matches!(modes.vt52, Decanm::Vt52) {
        Family::Legacy
    } else {
        Family::of(modes.kitty_keyboard_flags)
    };
    match family {
        Family::Legacy => encode_legacy(event, key, modes),
        Family::Kitty => encode_kitty(event, key, modes),
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decbkm::Decbkm, decckm::Decckm,
        keypad::KeypadMode, lnm::Lnm,
    };

    use super::super::KeyId;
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

    fn without_meta(flags: u32) -> EncodeModes {
        EncodeModes {
            meta_sends_escape: MetaSendsEscape::Reset,
            ..modes(flags)
        }
    }

    fn with_mok(flags: u32, level: u8) -> EncodeModes {
        EncodeModes {
            modify_other_keys: level,
            ..modes(flags)
        }
    }

    fn eight_bit(flags: u32) -> EncodeModes {
        EncodeModes {
            s8c1t: S8c1t::EightBit,
            ..modes(flags)
        }
    }

    fn vt52(flags: u32) -> EncodeModes {
        EncodeModes {
            vt52: Decanm::Vt52,
            ..modes(flags)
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
    const CTRL_SHIFT: KeyModifiers = KeyModifiers {
        ctrl: true,
        shift: true,
        ..KeyModifiers::NONE
    };
    const ALT_SHIFT: KeyModifiers = KeyModifiers {
        alt: true,
        shift: true,
        ..KeyModifiers::NONE
    };
    const CTRL_ALT: KeyModifiers = KeyModifiers {
        ctrl: true,
        alt: true,
        ..KeyModifiers::NONE
    };
    const CTRL_ALT_SHIFT: KeyModifiers = KeyModifiers {
        ctrl: true,
        alt: true,
        shift: true,
        ..KeyModifiers::NONE
    };
    const SUPER: KeyModifiers = KeyModifiers {
        super_key: true,
        ..KeyModifiers::NONE
    };
    const HYPER: KeyModifiers = KeyModifiers {
        hyper: true,
        ..KeyModifiers::NONE
    };
    const META: KeyModifiers = KeyModifiers {
        meta: true,
        ..KeyModifiers::NONE
    };
    const CAPS: KeyModifiers = KeyModifiers {
        caps_lock: true,
        ..KeyModifiers::NONE
    };
    const CTRL_CAPS: KeyModifiers = KeyModifiers {
        ctrl: true,
        caps_lock: true,
        ..KeyModifiers::NONE
    };
    const CTRL_SHIFT_NUM: KeyModifiers = KeyModifiers {
        ctrl: true,
        shift: true,
        num_lock: true,
        ..KeyModifiers::NONE
    };
    const SHIFT_CAPS: KeyModifiers = KeyModifiers {
        shift: true,
        caps_lock: true,
        ..KeyModifiers::NONE
    };

    /// Every key the legacy algorithm lists.
    const LISTED: &str = "abcdefghijklmnopqrstuvwxyz0123456789`-=[]\\;',./ ";

    fn key(unshifted: char) -> TextKey {
        TextKey {
            unshifted,
            shifted: None,
            base_layout: None,
        }
    }

    fn shifted_key(unshifted: char, shifted: char) -> TextKey {
        TextKey {
            shifted: Some(shifted),
            ..key(unshifted)
        }
    }

    /// The Cyrillic `с`, which sits where the Latin `c` does.
    const CYRILLIC_ES: TextKey = TextKey {
        unshifted: 'с',
        shifted: Some('С'),
        base_layout: Some('c'),
    };

    fn event(key: TextKey, mods: KeyModifiers, text: &str) -> KeyEvent {
        KeyEvent {
            key: KeyId::Text(key),
            mods,
            event: KeyEventType::Press,
            text: (!text.is_empty()).then(|| text.into()),
        }
    }

    fn bytes(payload: TerminalInputPayload) -> Vec<u8> {
        match payload {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        }
    }

    /// The bytes `event` encodes to under `modes`, through the public encoder.
    fn sent(event: &KeyEvent, modes: &EncodeModes) -> Vec<u8> {
        bytes(event.encode(modes))
    }

    fn letter(mods: KeyModifiers) -> KeyEvent {
        event(key('a'), mods, "")
    }

    fn typed_letter(mods: KeyModifiers) -> KeyEvent {
        event(key('a'), mods, "a")
    }

    // ---- Legacy: the listed keys ----

    #[test]
    fn a_listed_key_with_no_modifier_sends_its_text_as_a_single_byte() {
        for unshifted in LISTED.chars() {
            let mut text = [0_u8; 4];
            let text = unshifted.encode_utf8(&mut text);
            let press = event(key(unshifted), NONE, text);
            assert_eq!(
                press.encode(&modes(0)),
                TerminalInputPayload::Single(text.as_bytes()[0]),
                "{unshifted:?}"
            );
        }
    }

    #[test]
    fn a_listed_key_with_no_event_text_sends_the_key() {
        assert_eq!(
            letter(NONE).encode(&modes(0)),
            TerminalInputPayload::Single(b'a')
        );
    }

    #[test]
    fn shift_sends_the_shifted_text() {
        let press = event(shifted_key('a', 'A'), SHIFT, "A");
        assert_eq!(press.encode(&modes(0)), TerminalInputPayload::Single(b'A'));
        let press = event(shifted_key('1', '!'), SHIFT, "!");
        assert_eq!(press.encode(&modes(0)), TerminalInputPayload::Single(b'!'));
    }

    #[test]
    fn shift_without_event_text_sends_the_shifted_key() {
        let press = event(shifted_key('a', 'A'), SHIFT, "");
        assert_eq!(press.encode(&modes(0)), TerminalInputPayload::Single(b'A'));
    }

    #[test]
    fn shift_with_no_shifted_key_sends_the_key() {
        let press = event(key(' '), SHIFT, "");
        assert_eq!(press.encode(&modes(0)), TerminalInputPayload::Single(b' '));
    }

    #[test]
    fn alt_prefixes_escape_while_meta_sends_escape_is_set() {
        for unshifted in LISTED.chars() {
            let press = event(key(unshifted), ALT, "");
            let mut expected = vec![0x1b];
            expected.extend_from_slice(unshifted.to_string().as_bytes());
            assert_eq!(
                press.encode(&modes(0)),
                TerminalInputPayload::Owned(expected),
                "{unshifted:?}"
            );
        }
    }

    #[test]
    fn alt_is_ignored_while_meta_sends_escape_is_reset() {
        assert_eq!(
            typed_letter(ALT).encode(&without_meta(0)),
            TerminalInputPayload::Single(b'a')
        );
        let shifted = event(shifted_key('a', 'A'), ALT_SHIFT, "A");
        assert_eq!(
            shifted.encode(&without_meta(0)),
            TerminalInputPayload::Single(b'A')
        );
    }

    #[test]
    fn shift_alt_prefixes_the_shifted_text() {
        let press = event(shifted_key('a', 'A'), ALT_SHIFT, "A");
        assert_eq!(sent(&press, &modes(0)), b"\x1bA");
    }

    #[test]
    fn alt_prefixes_one_escape_however_long_the_text() {
        let press = event(key('a'), ALT, "ab");
        assert_eq!(sent(&press, &modes(0)), b"\x1bab");
    }

    /// The rows of the spec's "Legacy ctrl mapping of ASCII keys" that a listed
    /// key reaches, as the key and the byte.
    const CTRL_TABLE: [(char, u8); 20] = [
        (' ', 0),
        ('/', 31),
        ('0', 48),
        ('1', 49),
        ('2', 0),
        ('3', 27),
        ('4', 28),
        ('5', 29),
        ('6', 30),
        ('7', 31),
        ('8', 127),
        ('9', 57),
        ('[', 27),
        ('\\', 28),
        (']', 29),
        ('a', 1),
        ('j', 10),
        ('m', 13),
        ('v', 22),
        ('z', 26),
    ];

    #[test]
    fn ctrl_sends_the_byte_of_the_specs_table() {
        for (unshifted, byte) in CTRL_TABLE {
            assert_eq!(
                event(key(unshifted), CTRL, "").encode(&modes(0)),
                TerminalInputPayload::Single(byte),
                "{unshifted:?}"
            );
        }
    }

    #[test]
    fn ctrl_maps_every_letter_to_its_position() {
        for (offset, unshifted) in ('a'..='z').enumerate() {
            let expected = u8::try_from(offset + 1).expect("26 fits");
            assert_eq!(
                event(key(unshifted), CTRL, "").encode(&modes(0)),
                TerminalInputPayload::Single(expected),
                "{unshifted:?}"
            );
        }
    }

    #[test]
    fn ctrl_leaves_a_key_the_table_does_not_list_unchanged() {
        for unshifted in ['-', '=', ';', '\'', ',', '.', '`'] {
            let mut text = [0_u8; 4];
            let literal = unshifted.encode_utf8(&mut text).as_bytes()[0];
            assert_eq!(
                event(key(unshifted), CTRL, "").encode(&modes(0)),
                TerminalInputPayload::Single(literal),
                "{unshifted:?}"
            );
        }
    }

    #[test]
    fn ctrl_minus_is_minus_and_not_the_xterm_byte() {
        assert_eq!(
            event(key('-'), CTRL, "").encode(&modes(0)),
            TerminalInputPayload::Single(b'-')
        );
    }

    #[test]
    fn ctrl_space_is_nul() {
        assert_eq!(
            event(key(' '), CTRL, "").encode(&modes(0)),
            TerminalInputPayload::Single(0)
        );
    }

    #[test]
    fn ctrl_alt_is_the_ctrl_byte_after_escape() {
        assert_eq!(
            event(key('a'), CTRL_ALT, "").encode(&modes(0)),
            TerminalInputPayload::Owned(vec![0x1b, 0x01])
        );
        assert_eq!(sent(&event(key('['), CTRL_ALT, ""), &modes(0)), b"\x1b\x1b");
        assert_eq!(sent(&event(key(' '), CTRL_ALT, ""), &modes(0)), b"\x1b\x00");
    }

    #[test]
    fn ctrl_alt_drops_the_escape_while_meta_sends_escape_is_reset() {
        assert_eq!(
            event(key('a'), CTRL_ALT, "").encode(&without_meta(0)),
            TerminalInputPayload::Single(0x01)
        );
    }

    #[test]
    fn ctrl_ignores_the_event_text() {
        assert_eq!(
            event(key('a'), CTRL, "a").encode(&modes(0)),
            TerminalInputPayload::Single(0x01)
        );
    }

    #[test]
    fn every_other_modifier_combination_is_csi_u_with_the_unshifted_code() {
        let rows = [
            (CTRL_SHIFT, "\x1b[97;6u"),
            (CTRL_ALT_SHIFT, "\x1b[97;8u"),
            (SUPER, "\x1b[97;9u"),
            (HYPER, "\x1b[97;17u"),
            (META, "\x1b[97;33u"),
            (
                KeyModifiers {
                    super_key: true,
                    ctrl: true,
                    ..NONE
                },
                "\x1b[97;13u",
            ),
            (
                KeyModifiers {
                    super_key: true,
                    alt: true,
                    ..NONE
                },
                "\x1b[97;11u",
            ),
            (
                KeyModifiers {
                    super_key: true,
                    shift: true,
                    ..NONE
                },
                "\x1b[97;10u",
            ),
        ];
        for (mods, expected) in rows {
            assert_eq!(
                sent(&event(shifted_key('a', 'A'), mods, ""), &modes(0)),
                expected.as_bytes(),
                "{mods:?}"
            );
        }
    }

    #[test]
    fn ctrl_shift_uses_the_unshifted_code_for_a_symbol_key() {
        let press = event(shifted_key('2', '@'), CTRL_SHIFT, "");
        assert_eq!(sent(&press, &modes(0)), b"\x1b[50;6u");
        let press = event(shifted_key('-', '_'), CTRL_SHIFT, "");
        assert_eq!(sent(&press, &modes(0)), b"\x1b[45;6u");
    }

    #[test]
    fn legacy_lock_bits_never_select_a_row_or_appear_in_a_parameter() {
        assert_eq!(
            typed_letter(CAPS).encode(&modes(0)),
            TerminalInputPayload::Single(b'a')
        );
        assert_eq!(
            letter(CTRL_CAPS).encode(&modes(0)),
            TerminalInputPayload::Single(0x01)
        );
        let press = event(shifted_key('a', 'A'), CTRL_SHIFT_NUM, "");
        assert_eq!(sent(&press, &modes(0)), b"\x1b[97;6u");
        let press = event(shifted_key('a', 'A'), SHIFT_CAPS, "A");
        assert_eq!(press.encode(&modes(0)), TerminalInputPayload::Single(b'A'));
    }

    #[test]
    fn a_legacy_release_sends_nothing_and_a_repeat_is_a_press() {
        let release = KeyEvent {
            event: KeyEventType::Release,
            ..typed_letter(NONE)
        };
        assert_eq!(release.encode(&modes(0)), TerminalInputPayload::Many(b""));
        let ctrl_release = KeyEvent {
            event: KeyEventType::Release,
            ..letter(CTRL)
        };
        assert_eq!(
            ctrl_release.encode(&modes(0)),
            TerminalInputPayload::Many(b"")
        );
        let repeat = KeyEvent {
            event: KeyEventType::Repeat,
            ..letter(CTRL)
        };
        assert_eq!(repeat.encode(&modes(0)), TerminalInputPayload::Single(0x01));
    }

    #[test]
    fn a_csi_form_uses_the_eight_bit_introducer_under_s8c1t() {
        let press = event(key('a'), SUPER, "");
        assert_eq!(sent(&press, &eight_bit(0)), b"\x9b97;9u");
        let press = event(key('a'), CTRL, "");
        assert_eq!(sent(&press, &eight_bit(1)), b"\x9b97;5u");
        assert_eq!(sent(&press, &with_eight_bit_mok()), b"\x9b27;5;97~");
    }

    fn with_eight_bit_mok() -> EncodeModes {
        EncodeModes {
            modify_other_keys: 2,
            ..eight_bit(0)
        }
    }

    // ---- Legacy: keys that are not listed ----

    #[test]
    fn a_key_that_is_not_listed_sends_its_text() {
        let press = event(key('ä'), NONE, "ä");
        assert_eq!(
            press.encode(&modes(0)),
            TerminalInputPayload::Owned("ä".as_bytes().to_vec())
        );
        let press = event(shifted_key('ä', 'Ä'), SHIFT, "Ä");
        assert_eq!(sent(&press, &modes(0)), "Ä".as_bytes());
        let press = event(shifted_key('ä', 'Ä'), SHIFT, "");
        assert_eq!(sent(&press, &modes(0)), "Ä".as_bytes());
    }

    #[test]
    fn ctrl_on_a_key_with_a_listed_base_layout_key_is_the_ctrl_byte_of_that_key() {
        let press = event(CYRILLIC_ES, CTRL, "");
        assert_eq!(press.encode(&modes(0)), TerminalInputPayload::Single(0x03));
    }

    #[test]
    fn ctrl_alt_on_a_key_with_a_listed_base_layout_key_is_escape_and_its_ctrl_byte() {
        let press = event(CYRILLIC_ES, CTRL_ALT, "");
        assert_eq!(sent(&press, &modes(0)), b"\x1b\x03");
        assert_eq!(sent(&press, &without_meta(0)), b"\x03");
    }

    #[test]
    fn alt_on_a_key_with_a_listed_base_layout_key_sends_the_base_character() {
        let press = event(CYRILLIC_ES, ALT, "с");
        assert_eq!(sent(&press, &modes(0)), b"\x1bc");
    }

    #[test]
    fn alt_on_such_a_key_sends_its_own_text_while_meta_sends_escape_is_reset() {
        let press = event(CYRILLIC_ES, ALT, "с");
        assert_eq!(sent(&press, &without_meta(0)), "с".as_bytes());
    }

    #[test]
    fn a_key_with_a_listed_base_layout_key_and_shift_or_super_is_csi_u() {
        let cases = [
            (CTRL_SHIFT, "\x1b[1089;6u"),
            (ALT_SHIFT, "\x1b[1089;4u"),
            (SUPER, "\x1b[1089;9u"),
            (HYPER, "\x1b[1089;17u"),
            (CTRL_ALT_SHIFT, "\x1b[1089;8u"),
        ];
        for (mods, expected) in cases {
            assert_eq!(
                sent(&event(CYRILLIC_ES, mods, ""), &modes(0)),
                expected.as_bytes(),
                "{mods:?}"
            );
        }
    }

    #[test]
    fn super_ctrl_on_a_key_with_a_listed_base_layout_key_is_csi_u() {
        let mods = KeyModifiers {
            super_key: true,
            ctrl: true,
            ..NONE
        };
        assert_eq!(
            sent(&event(CYRILLIC_ES, mods, ""), &modes(0)),
            b"\x1b[1089;13u"
        );
    }

    #[test]
    fn ctrl_or_alt_on_a_key_without_a_listed_base_layout_key_is_csi_u() {
        let a_umlaut = key('ä');
        assert_eq!(sent(&event(a_umlaut, CTRL, ""), &modes(0)), b"\x1b[228;5u");
        assert_eq!(sent(&event(a_umlaut, ALT, "ä"), &modes(0)), b"\x1b[228;3u");
        assert_eq!(
            sent(&event(a_umlaut, CTRL_ALT, ""), &modes(0)),
            b"\x1b[228;7u"
        );
        assert_eq!(
            sent(&event(a_umlaut, ALT_SHIFT, "Ä"), &modes(0)),
            b"\x1b[228;4u"
        );
    }

    #[test]
    fn a_reset_meta_sends_escape_ignores_alt_in_every_legacy_rule() {
        let reset = without_meta(0);
        let a_umlaut = TextKey {
            shifted: Some('Ä'),
            ..key('ä')
        };
        // Alt alone, and with Shift, on a key that is not listed: its text.
        assert_eq!(sent(&event(a_umlaut, ALT, "ä"), &reset), "ä".as_bytes());
        assert_eq!(
            sent(&event(a_umlaut, ALT_SHIFT, "Ä"), &reset),
            "Ä".as_bytes()
        );
        assert_eq!(
            sent(&event(a_umlaut, ALT_SHIFT, ""), &reset),
            "Ä".as_bytes()
        );
        // Ctrl with Alt: the parameter carries Ctrl only.
        assert_eq!(sent(&event(a_umlaut, CTRL_ALT, ""), &reset), b"\x1b[228;5u");
        assert_eq!(sent(&event(CYRILLIC_ES, CTRL_ALT, ""), &reset), b"\x03");
        assert_eq!(
            sent(&event(CYRILLIC_ES, CTRL_ALT_SHIFT, ""), &reset),
            b"\x1b[1089;6u"
        );
        // Super with Alt: Super only.
        let super_alt = KeyModifiers {
            super_key: true,
            alt: true,
            ..NONE
        };
        assert_eq!(sent(&event(key('a'), super_alt, ""), &reset), b"\x1b[97;9u");
        assert_eq!(
            sent(&event(a_umlaut, super_alt, ""), &reset),
            b"\x1b[228;9u"
        );
        // A listed key.
        assert_eq!(sent(&typed_letter(ALT), &reset), b"a");
        assert_eq!(sent(&letter(CTRL_ALT), &reset), b"\x01");
        assert_eq!(sent(&letter(CTRL_ALT_SHIFT), &reset), b"\x1b[97;6u");
        // A set `?1036` keeps Alt.
        assert_eq!(sent(&event(a_umlaut, ALT, "ä"), &modes(0)), b"\x1b[228;3u");
        assert_eq!(sent(&letter(super_alt), &modes(0)), b"\x1b[97;11u");
    }

    #[test]
    fn a_reset_meta_sends_escape_does_not_touch_modify_other_keys_level_two() {
        // xterm's `modifyOtherKeys` reports Alt whatever `metaSendsEscape` says.
        let level2_reset = EncodeModes {
            modify_other_keys: 2,
            ..without_meta(0)
        };
        assert_eq!(sent(&typed_letter(ALT), &level2_reset), b"\x1b[27;3;97~");
        assert_eq!(sent(&letter(CTRL_ALT), &level2_reset), b"\x1b[27;7;97~");
        assert_eq!(
            sent(&event(CYRILLIC_ES, CTRL_ALT, ""), &level2_reset),
            b"\x1b[27;7;1089~"
        );
    }

    #[test]
    fn a_base_layout_key_that_is_not_listed_does_not_help() {
        let key = TextKey {
            base_layout: Some('ß'),
            ..key('ä')
        };
        assert_eq!(sent(&event(key, CTRL, ""), &modes(0)), b"\x1b[228;5u");
    }

    // ---- modifyOtherKeys ----

    #[test]
    fn modify_other_keys_level_one_keeps_the_legacy_table() {
        assert_eq!(sent(&typed_letter(ALT), &with_mok(0, 1)), b"\x1ba");
        assert_eq!(sent(&letter(CTRL), &with_mok(0, 1)), b"\x01");
        assert_eq!(sent(&letter(CTRL_SHIFT), &with_mok(0, 1)), b"\x1b[97;6u");
    }

    #[test]
    fn modify_other_keys_level_two_reports_ctrl_and_alt_as_csi_27() {
        let level2 = with_mok(0, 2);
        assert_eq!(sent(&letter(CTRL), &level2), b"\x1b[27;5;97~");
        assert_eq!(sent(&typed_letter(ALT), &level2), b"\x1b[27;3;97~");
        assert_eq!(sent(&event(key('['), CTRL, ""), &level2), b"\x1b[27;5;91~");
        assert_eq!(sent(&letter(CTRL_ALT), &level2), b"\x1b[27;7;97~");
        assert_eq!(sent(&event(key('-'), CTRL, ""), &level2), b"\x1b[27;5;45~");
    }

    #[test]
    fn modify_other_keys_level_two_uses_the_shifted_character_for_the_code() {
        let level2 = with_mok(0, 2);
        let ctrl_shift = event(shifted_key('a', 'A'), CTRL_SHIFT, "");
        assert_eq!(sent(&ctrl_shift, &level2), b"\x1b[27;6;65~");
        let alt_shift = event(shifted_key('a', 'A'), ALT_SHIFT, "A");
        assert_eq!(sent(&alt_shift, &level2), b"\x1b[27;4;65~");
        let no_shifted_key = event(key(' '), CTRL_SHIFT, "");
        assert_eq!(sent(&no_shifted_key, &level2), b"\x1b[27;6;32~");
    }

    #[test]
    fn modify_other_keys_level_two_leaves_text_and_shift_alone() {
        let level2 = with_mok(0, 2);
        assert_eq!(
            typed_letter(NONE).encode(&level2),
            TerminalInputPayload::Single(b'a')
        );
        let shifted = event(shifted_key('a', 'A'), SHIFT, "A");
        assert_eq!(shifted.encode(&level2), TerminalInputPayload::Single(b'A'));
        assert_eq!(sent(&letter(SUPER), &level2), b"\x1b[97;9u");
    }

    #[test]
    fn modify_other_keys_level_two_carries_every_held_modifier_and_no_lock() {
        let level2 = with_mok(0, 2);
        let ctrl_super = KeyModifiers {
            ctrl: true,
            super_key: true,
            ..NONE
        };
        assert_eq!(sent(&letter(ctrl_super), &level2), b"\x1b[27;13;97~");
        assert_eq!(sent(&letter(CTRL_CAPS), &level2), b"\x1b[27;5;97~");
    }

    /// xterm reports the code of the key that was typed at level 2, not the key at
    /// the same position on a US layout, so the base-layout key plays no part.
    #[test]
    fn modify_other_keys_level_two_reports_the_typed_key_not_the_base_layout_key() {
        let level2 = with_mok(0, 2);
        assert_eq!(
            sent(&event(CYRILLIC_ES, CTRL, ""), &level2),
            b"\x1b[27;5;1089~"
        );
        assert_eq!(
            sent(&event(CYRILLIC_ES, CTRL_SHIFT, ""), &level2),
            b"\x1b[27;6;1057~"
        );
        assert_eq!(
            sent(&event(CYRILLIC_ES, CTRL_ALT, ""), &level2),
            b"\x1b[27;7;1089~"
        );
    }

    #[test]
    fn modify_other_keys_level_two_applies_to_a_key_that_is_not_listed() {
        let level2 = with_mok(0, 2);
        assert_eq!(
            sent(&event(CYRILLIC_ES, CTRL, ""), &level2),
            b"\x1b[27;5;1089~"
        );
        assert_eq!(sent(&event(key('ä'), ALT, "ä"), &level2), b"\x1b[27;3;228~");
    }

    #[test]
    fn modify_other_keys_level_two_does_not_apply_to_a_release() {
        let release = KeyEvent {
            event: KeyEventType::Release,
            ..letter(CTRL)
        };
        assert_eq!(
            release.encode(&with_mok(0, 2)),
            TerminalInputPayload::Many(b"")
        );
    }

    // ---- Kitty family ----

    #[test]
    fn flag_one_sends_text_for_a_key_with_no_modifier_or_shift_only() {
        let flag1 = modes(1);
        assert_eq!(
            typed_letter(NONE).encode(&flag1),
            TerminalInputPayload::Single(b'a')
        );
        let shifted = event(shifted_key('a', 'A'), SHIFT, "A");
        assert_eq!(shifted.encode(&flag1), TerminalInputPayload::Single(b'A'));
        assert_eq!(
            typed_letter(CAPS).encode(&flag1),
            TerminalInputPayload::Single(b'a')
        );
        assert_eq!(
            event(key('ä'), NONE, "ä").encode(&flag1),
            TerminalInputPayload::Owned("ä".as_bytes().to_vec())
        );
    }

    #[test]
    fn flag_one_sends_csi_u_with_the_full_modifiers() {
        let flag1 = modes(1);
        let rows = [
            (ALT, "\x1b[97;3u"),
            (CTRL, "\x1b[97;5u"),
            (CTRL_ALT, "\x1b[97;7u"),
            (ALT_SHIFT, "\x1b[97;4u"),
            (CTRL_SHIFT, "\x1b[97;6u"),
            (SUPER, "\x1b[97;9u"),
            (HYPER, "\x1b[97;17u"),
            (META, "\x1b[97;33u"),
        ];
        for (mods, expected) in rows {
            assert_eq!(
                sent(&event(shifted_key('a', 'A'), mods, ""), &flag1),
                expected.as_bytes(),
                "{mods:?}"
            );
        }
    }

    #[test]
    fn flag_one_ctrl_j_is_csi_106() {
        assert_eq!(sent(&event(key('j'), CTRL, ""), &modes(1)), b"\x1b[106;5u");
    }

    #[test]
    fn flag_one_ctrl_punctuation_and_digits_are_csi_u_not_c0_bytes() {
        assert_eq!(sent(&event(key('-'), CTRL, ""), &modes(1)), b"\x1b[45;5u");
        assert_eq!(sent(&event(key('2'), CTRL, ""), &modes(1)), b"\x1b[50;5u");
        assert_eq!(sent(&event(key(' '), CTRL, ""), &modes(1)), b"\x1b[32;5u");
    }

    #[test]
    fn the_kitty_family_puts_the_lock_bits_in_the_modifier_parameter() {
        let ctrl_caps_num = KeyModifiers {
            ctrl: true,
            caps_lock: true,
            num_lock: true,
            ..NONE
        };
        assert_eq!(
            sent(&event(key('a'), ctrl_caps_num, ""), &modes(1)),
            b"\x1b[97;197u"
        );
        assert_eq!(
            sent(&event(key('a'), CTRL_CAPS, ""), &modes(1)),
            b"\x1b[97;69u"
        );
    }

    #[test]
    fn the_kitty_family_ignores_modify_other_keys_and_meta_sends_escape() {
        let flag1_mok2_reset = EncodeModes {
            modify_other_keys: 2,
            meta_sends_escape: MetaSendsEscape::Reset,
            ..modes(1)
        };
        assert_eq!(sent(&typed_letter(ALT), &flag1_mok2_reset), b"\x1b[97;3u");
        assert_eq!(sent(&letter(CTRL), &flag1_mok2_reset), b"\x1b[97;5u");
    }

    #[test]
    fn a_kitty_release_is_reported_only_under_flag_two() {
        let release = KeyEvent {
            event: KeyEventType::Release,
            ..typed_letter(NONE)
        };
        assert_eq!(release.encode(&modes(1)), TerminalInputPayload::Many(b""));
        assert_eq!(release.encode(&modes(8)), TerminalInputPayload::Many(b""));
        assert_eq!(sent(&release, &modes(1 | 2)), b"\x1b[97;1:3u");
        assert_eq!(sent(&release, &modes(2)), b"\x1b[97;1:3u");
        assert_eq!(sent(&release, &modes(2 | 8)), b"\x1b[97;1:3u");
        let shifted = KeyEvent {
            event: KeyEventType::Release,
            ..event(shifted_key('a', 'A'), SHIFT, "A")
        };
        assert_eq!(sent(&shifted, &modes(1 | 2)), b"\x1b[97;2:3u");
        let caps = KeyEvent {
            event: KeyEventType::Release,
            ..typed_letter(CAPS)
        };
        assert_eq!(sent(&caps, &modes(1 | 2)), b"\x1b[97;65:3u");
        let ctrl = KeyEvent {
            event: KeyEventType::Release,
            ..letter(CTRL)
        };
        assert_eq!(sent(&ctrl, &modes(1)), b"");
        assert_eq!(sent(&ctrl, &modes(1 | 2)), b"\x1b[97;5:3u");
    }

    #[test]
    fn a_kitty_repeat_of_text_is_text_and_of_a_modified_key_has_an_event_field_under_flag_two() {
        let repeat = KeyEvent {
            event: KeyEventType::Repeat,
            ..typed_letter(NONE)
        };
        assert_eq!(
            repeat.encode(&modes(1 | 2)),
            TerminalInputPayload::Single(b'a')
        );
        let ctrl_repeat = KeyEvent {
            event: KeyEventType::Repeat,
            ..letter(CTRL)
        };
        assert_eq!(sent(&ctrl_repeat, &modes(1)), b"\x1b[97;5u");
        assert_eq!(sent(&ctrl_repeat, &modes(1 | 2)), b"\x1b[97;5:2u");
    }

    #[test]
    fn flag_eight_reports_every_key_as_csi_u() {
        let flag8 = modes(8);
        assert_eq!(sent(&typed_letter(NONE), &flag8), b"\x1b[97u");
        assert_eq!(sent(&event(key('ä'), NONE, "ä"), &flag8), b"\x1b[228u");
        assert_eq!(sent(&typed_letter(ALT), &flag8), b"\x1b[97;3u");
        assert_eq!(sent(&typed_letter(CAPS), &flag8), b"\x1b[97;65u");
        assert_eq!(sent(&typed_letter(SUPER), &flag8), b"\x1b[97;9u");
    }

    #[test]
    fn flag_eight_uses_the_unshifted_code_with_the_shift_modifier() {
        let press = event(shifted_key('a', 'A'), SHIFT, "A");
        assert_eq!(sent(&press, &modes(8)), b"\x1b[97;2u");
        let press = event(shifted_key('1', '!'), SHIFT, "!");
        assert_eq!(sent(&press, &modes(8)), b"\x1b[49;2u");
    }

    #[test]
    fn flag_eight_adds_an_event_field_only_under_flag_two() {
        let repeat = KeyEvent {
            event: KeyEventType::Repeat,
            ..typed_letter(NONE)
        };
        assert_eq!(sent(&repeat, &modes(8)), b"\x1b[97u");
        assert_eq!(sent(&repeat, &modes(2 | 8)), b"\x1b[97;1:2u");
        let release = KeyEvent {
            event: KeyEventType::Release,
            ..typed_letter(SHIFT)
        };
        assert_eq!(sent(&release, &modes(2 | 8)), b"\x1b[97;2:3u");
        assert_eq!(sent(&release, &modes(8)), b"");
    }

    #[test]
    fn a_kitty_csi_form_uses_the_eight_bit_introducer_under_s8c1t() {
        assert_eq!(sent(&typed_letter(ALT), &eight_bit(1)), b"\x9b97;3u");
        assert_eq!(sent(&typed_letter(NONE), &eight_bit(8)), b"\x9b97u");
    }

    // ---- Flags 4 and 16 are the adapter's for now ----

    #[test]
    fn a_csi_u_that_would_carry_the_shifted_key_is_the_adapters() {
        let press = event(shifted_key('a', 'A'), SHIFT, "A");
        assert_eq!(sent(&press, &modes(4 | 8)), b"\x1b[97:65:97;2u");
        let ctrl_shift = event(shifted_key('a', 'A'), CTRL_SHIFT, "");
        // The adapter reports Ctrl+key with the modifier parameter fixed at 5.
        assert_eq!(sent(&ctrl_shift, &modes(1 | 4)), b"\x1b[97;5u");
    }

    #[test]
    fn a_csi_u_that_would_carry_the_base_layout_key_is_the_adapters() {
        assert_eq!(
            sent(&event(CYRILLIC_ES, CTRL, ""), &modes(1 | 4)),
            b"\x1b[99;5u"
        );
    }

    #[test]
    fn a_csi_u_that_would_carry_associated_text_is_the_adapters() {
        let press = event(shifted_key('a', 'A'), SHIFT, "A");
        assert_eq!(sent(&press, &modes(8 | 16)), b"\x1b[97;2;65u");
    }

    #[test]
    fn flags_four_and_sixteen_leave_forms_with_no_extra_field_native() {
        assert_eq!(sent(&typed_letter(ALT), &modes(1 | 4)), b"\x1b[97;3u");
        assert_eq!(sent(&letter(CTRL), &modes(1 | 4 | 16)), b"\x1b[97;5u");
        assert_eq!(
            typed_letter(NONE).encode(&modes(1 | 4 | 16)),
            TerminalInputPayload::Single(b'a')
        );
    }

    // ---- VT52 ----

    #[test]
    fn vt52_encodes_the_listed_keys_as_the_legacy_family_whatever_the_flags() {
        for flags in [0, 1, 8] {
            let vt52 = vt52(flags);
            assert_eq!(
                typed_letter(NONE).encode(&vt52),
                TerminalInputPayload::Single(b'a'),
                "flags {flags}"
            );
            assert_eq!(sent(&typed_letter(ALT), &vt52), b"\x1ba", "flags {flags}");
            assert_eq!(
                letter(CTRL).encode(&vt52),
                TerminalInputPayload::Single(0x01),
                "flags {flags}"
            );
            assert_eq!(sent(&letter(CTRL_ALT), &vt52), b"\x1b\x01", "flags {flags}");
        }
    }

    #[test]
    fn vt52_leaves_a_csi_form_to_the_adapter() {
        // The adapter masks Ctrl+Shift+a to the Ctrl byte, with no kitty flag.
        assert_eq!(sent(&letter(CTRL_SHIFT), &vt52(0)), b"\x01");
        // Level two is a `CSI` form too; the adapter sends the Ctrl byte as `CSI 27`.
        let level2 = EncodeModes {
            modify_other_keys: 2,
            ..vt52(0)
        };
        assert_eq!(sent(&letter(CTRL), &level2), b"\x1b[27;5;97~");
    }

    // ---- Payload shapes ----

    #[test]
    fn payload_shapes_follow_the_one_vec_rule() {
        assert!(matches!(
            typed_letter(NONE).encode(&modes(0)),
            TerminalInputPayload::Single(b'a')
        ));
        assert!(matches!(
            letter(CTRL).encode(&modes(0)),
            TerminalInputPayload::Single(0x01)
        ));
        assert!(matches!(
            letter(CTRL_ALT).encode(&modes(0)),
            TerminalInputPayload::Owned(_)
        ));
        assert!(matches!(
            event(key('ä'), NONE, "ä").encode(&modes(0)),
            TerminalInputPayload::Owned(_)
        ));
        assert!(matches!(
            letter(SUPER).encode(&modes(0)),
            TerminalInputPayload::Owned(_)
        ));
        assert!(matches!(
            typed_letter(ALT).encode(&modes(8)),
            TerminalInputPayload::Owned(_)
        ));
        let release = KeyEvent {
            event: KeyEventType::Release,
            ..typed_letter(NONE)
        };
        assert!(matches!(
            release.encode(&modes(0)),
            TerminalInputPayload::Many(b"")
        ));
    }
}
