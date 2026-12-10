// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Native encoding of Enter, Tab, Backspace and Escape.
//!
//! These four keys have a C0 byte of their own, so each has a legacy form and a
//! kitty form, following the kitty keyboard protocol:
//! <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>.
//!
//! - **Legacy**, when none of the flags *disambiguate escape codes* (1),
//!   *report event types* (2) or *report all keys as escape codes* (8) is set.
//!   The spec's "C0 controls" table gives the bytes for no modifier, Ctrl, Alt,
//!   Shift, Ctrl+Shift, Alt+Shift and Ctrl+Alt: Alt adds an `ESC` prefix,
//!   Shift+Tab is `CSI Z`, and Ctrl+Backspace is `0x08`. Any other modifier
//!   combination is sent as `CSI <code> ; <modifiers> u`, the spec's rule for
//!   keys it does not describe. A release sends nothing and a repeat is a press.
//!   DECBKM swaps the two Backspace columns, LNM makes Enter `CR LF`, and xterm's
//!   `modifyOtherKeys` level 2 turns every modified key into
//!   `CSI 27 ; <modifiers> ; <code> ~`. Caps Lock and Num Lock never count as a
//!   modifier. The application escape key mode (`?7727`) sends an unmodified
//!   Escape as `CSI 27 ; 1 ; 27 ~`.
//! - **Kitty**, when any of flags 1, 2 or 8 is set. Under flag 8 every key is
//!   `CSI <code> u`. Without it, Enter, Tab and Backspace keep their legacy
//!   bytes for a press or repeat when no modifier is held, so a terminal reset
//!   can still be typed. Enter, Tab and Backspace have no release events unless
//!   flag 8 is set, so a release of one sends nothing, modified or not, even
//!   under flag 2. A modified Enter, Tab or Backspace, and Escape always, is
//!   `CSI <code> ; <modifiers> u`, with the lock bits in the modifier parameter
//!   and, under flag 2, an event field.
//!   `modifyOtherKeys` and DECBKM do not apply to the `CSI u` forms.
//!
//! VT52 mode changes them only by taking the legacy family whatever the kitty
//! flags, `modifyOtherKeys` level and application escape key mode were: the
//! `CSI` forms are not parsed there, so Escape is a plain `ESC`. Every column of
//! the table carries no parameter, so the table stays as it is, with Alt's `ESC`
//! prefix. A combination with no column (Super, Hyper or Meta held, or Shift
//! with Ctrl and Alt) is encoded with the modifiers no column can carry dropped.
//!
//! An unmodified press with a fixed form is a single byte or a borrowed static
//! slice in 7-bit mode, so the common keystroke does not allocate. Every other
//! sequence is written into a single `Vec`.

use std::io::Write as _;

use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey, decanm::Decanm, decbkm::Decbkm, lnm::Lnm,
    s8c1t::S8c1t,
};

use super::{
    FLAG_REPORT_ALL, FLAG_REPORT_EVENTS, Family, Params, SEQUENCE_CAPACITY, legacy_modifier,
    nothing, write_numbered,
};
use crate::input::{
    EncodeModes, FunctionalKey, Introducer, KeyEvent, KeyEventType, KeyModifiers,
    TerminalInputPayload,
};

/// The `modifyOtherKeys` level from which a modified key is `CSI 27 ; m ; code ~`.
const MODIFY_OTHER_KEYS_FULL: u8 = 2;

/// The four keys this module encodes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ControlKey {
    Enter,
    Tab,
    Backspace,
    Escape,
}

impl ControlKey {
    /// The control key `key` is, or `None` for any other key.
    const fn of(key: FunctionalKey) -> Option<Self> {
        match key {
            FunctionalKey::Enter => Some(Self::Enter),
            FunctionalKey::Tab => Some(Self::Tab),
            FunctionalKey::Backspace => Some(Self::Backspace),
            FunctionalKey::Escape => Some(Self::Escape),
            _ => None,
        }
    }

    /// The key number of the `CSI u` form and of `modifyOtherKeys`.
    const fn code(self) -> u32 {
        match self {
            Self::Enter => 13,
            Self::Tab => 9,
            Self::Backspace => 127,
            Self::Escape => 27,
        }
    }

    /// The `CSI <code> u` sequence of the key with no parameters, in 7-bit mode.
    const fn plain_csi_u(self) -> &'static [u8] {
        match self {
            Self::Enter => b"\x1b[13u",
            Self::Tab => b"\x1b[9u",
            Self::Backspace => b"\x1b[127u",
            Self::Escape => b"\x1b[27u",
        }
    }
}

/// The modifier columns of the spec's C0 controls table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Column {
    Plain,
    Ctrl,
    Alt,
    Shift,
    CtrlShift,
    AltShift,
    CtrlAlt,
}

impl Column {
    /// The column for the held modifiers, ignoring the lock bits, or `None`
    /// for a combination the table does not list.
    const fn of(mods: KeyModifiers) -> Option<Self> {
        if mods.super_key || mods.hyper || mods.meta {
            return None;
        }
        Some(match (mods.shift, mods.ctrl, mods.alt) {
            (false, false, false) => Self::Plain,
            (false, true, false) => Self::Ctrl,
            (false, false, true) => Self::Alt,
            (true, false, false) => Self::Shift,
            (true, true, false) => Self::CtrlShift,
            (true, false, true) => Self::AltShift,
            (false, true, true) => Self::CtrlAlt,
            (true, true, true) => return None,
        })
    }

    /// Whether the table sends `ESC` before this column's bytes.
    const fn prefix(self) -> EscPrefix {
        match self {
            Self::Alt | Self::AltShift | Self::CtrlAlt => EscPrefix::Present,
            Self::Plain | Self::Ctrl | Self::Shift | Self::CtrlShift => EscPrefix::Absent,
        }
    }

    /// Whether the column is one of the three that hold Ctrl.
    const fn holds_ctrl(self) -> bool {
        matches!(self, Self::Ctrl | Self::CtrlShift | Self::CtrlAlt)
    }

    /// Whether the column is one of the three that hold Shift.
    const fn holds_shift(self) -> bool {
        matches!(self, Self::Shift | Self::CtrlShift | Self::AltShift)
    }
}

/// Whether Alt puts an `ESC` before the bytes of a column.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EscPrefix {
    Absent,
    Present,
}

/// The bytes a column of the table sends, without the `ESC` prefix.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Body {
    /// Carriage return.
    Cr,
    /// Carriage return and line feed, Enter under LNM.
    CrLf,
    /// Horizontal tab.
    Tab,
    /// `CSI Z`, Shift+Tab.
    BackTab,
    /// Escape.
    Esc,
    /// Backspace as BS, `0x08`.
    Bs,
    /// Backspace as DEL, `0x7f`.
    Del,
}

impl Body {
    /// The body of `key` in `column`: Enter honours LNM, Backspace honours
    /// DECBKM, which swaps the plain and Ctrl columns.
    const fn of(key: ControlKey, column: Column, modes: &EncodeModes) -> Self {
        match key {
            ControlKey::Enter => match modes.line_feed_mode {
                Lnm::NewLine => Self::CrLf,
                Lnm::LineFeed | Lnm::Query => Self::Cr,
            },
            ControlKey::Escape => Self::Esc,
            ControlKey::Tab => {
                if column.holds_shift() {
                    Self::BackTab
                } else {
                    Self::Tab
                }
            }
            ControlKey::Backspace => {
                let swapped = matches!(modes.backarrow_sends_bs, Decbkm::BackarrowSendsBs);
                if column.holds_ctrl() == swapped {
                    Self::Del
                } else {
                    Self::Bs
                }
            }
        }
    }
}

/// The bytes of `body` after `prefix`: a single byte, a static slice, or, for
/// `CSI Z` under 8-bit controls, one `Vec`.
fn table_payload(prefix: EscPrefix, body: Body, s8c1t: S8c1t) -> TerminalInputPayload {
    let fixed: &'static [u8] = match (prefix, body) {
        (EscPrefix::Absent, Body::Cr) => return TerminalInputPayload::Single(0x0d),
        (EscPrefix::Absent, Body::Tab) => return TerminalInputPayload::Single(0x09),
        (EscPrefix::Absent, Body::Esc) => return TerminalInputPayload::Single(0x1b),
        (EscPrefix::Absent, Body::Bs) => return TerminalInputPayload::Single(0x08),
        (EscPrefix::Absent, Body::Del) => return TerminalInputPayload::Single(0x7f),
        (EscPrefix::Absent, Body::CrLf) => b"\r\n",
        (EscPrefix::Present, Body::Cr) => b"\x1b\r",
        (EscPrefix::Present, Body::CrLf) => b"\x1b\r\n",
        (EscPrefix::Present, Body::Tab) => b"\x1b\t",
        (EscPrefix::Present, Body::Esc) => b"\x1b\x1b",
        (EscPrefix::Present, Body::Bs) => b"\x1b\x08",
        (EscPrefix::Present, Body::Del) => b"\x1b\x7f",
        (EscPrefix::Absent, Body::BackTab) if matches!(s8c1t, S8c1t::SevenBit) => b"\x1b[Z",
        (EscPrefix::Present, Body::BackTab) if matches!(s8c1t, S8c1t::SevenBit) => b"\x1b\x1b[Z",
        (_, Body::BackTab) => {
            let mut bytes = Vec::with_capacity(SEQUENCE_CAPACITY);
            if matches!(prefix, EscPrefix::Present) {
                bytes.push(0x1b);
            }
            bytes.extend_from_slice(Introducer::Csi.bytes(s8c1t));
            bytes.push(b'Z');
            return TerminalInputPayload::Owned(bytes);
        }
    };
    TerminalInputPayload::Many(fixed)
}

/// The legacy bytes of `key` in `column`.
fn table(key: ControlKey, column: Column, modes: &EncodeModes) -> TerminalInputPayload {
    table_payload(column.prefix(), Body::of(key, column, modes), modes.s8c1t)
}

/// `CSI <code> ; <modifiers> u` with the event field, or the borrowed form
/// when there are no parameters in 7-bit mode.
fn csi_u(key: ControlKey, params: Params, s8c1t: S8c1t) -> TerminalInputPayload {
    if params.is_empty() && matches!(s8c1t, S8c1t::SevenBit) {
        return TerminalInputPayload::Many(key.plain_csi_u());
    }
    let mut bytes = Vec::with_capacity(SEQUENCE_CAPACITY);
    bytes.extend_from_slice(Introducer::Csi.bytes(s8c1t));
    write_numbered(&mut bytes, key.code(), params, b'u');
    TerminalInputPayload::Owned(bytes)
}

/// `CSI 27 ; <modifier> ; <code> ~`, xterm's `modifyOtherKeys` form.
fn modify_other_keys(key: ControlKey, modifier: u16, s8c1t: S8c1t) -> TerminalInputPayload {
    let mut bytes = Vec::with_capacity(SEQUENCE_CAPACITY);
    bytes.extend_from_slice(Introducer::Csi.bytes(s8c1t));
    // Writing to a `Vec<u8>` cannot fail.
    let _ = write!(bytes, "27;{modifier};{}~", key.code());
    TerminalInputPayload::Owned(bytes)
}

/// An unmodified Escape in the application escape key mode: `CSI 27 ; 1 ; 27 ~`.
fn application_escape(s8c1t: S8c1t) -> TerminalInputPayload {
    match s8c1t {
        S8c1t::SevenBit => TerminalInputPayload::Many(b"\x1b[27;1;27~"),
        S8c1t::EightBit => {
            let mut bytes = Vec::with_capacity(SEQUENCE_CAPACITY);
            bytes.extend_from_slice(Introducer::Csi.bytes(s8c1t));
            bytes.extend_from_slice(b"27;1;27~");
            TerminalInputPayload::Owned(bytes)
        }
    }
}

/// A press or repeat in the legacy family, with `held` the modifiers.
fn legacy(key: ControlKey, held: KeyModifiers, modes: &EncodeModes) -> TerminalInputPayload {
    let modifier = legacy_modifier(held);
    if let Some(modifier) = modifier
        && modes.modify_other_keys >= MODIFY_OTHER_KEYS_FULL
    {
        return modify_other_keys(key, modifier, modes.s8c1t);
    }
    if key == ControlKey::Escape
        && modifier.is_none()
        && matches!(modes.application_escape_key, ApplicationEscapeKey::Set)
    {
        return application_escape(modes.s8c1t);
    }
    let held = if matches!(modes.vt52, Decanm::Vt52) {
        vt52_held(held)
    } else {
        held
    };
    Column::of(held).map_or_else(
        || {
            let params = Params {
                modifier,
                event: None,
            };
            csi_u(key, params, modes.s8c1t)
        },
        |column| table(key, column, modes),
    )
}

/// The modifiers VT52 mode acts on: `held` without those no column of the table
/// can carry.
///
/// The `CSI u` form is not parsed in VT52 mode and xterm sends no modifier
/// parameter there, so a combination with no column is encoded with the
/// modifiers it cannot carry dropped, as a text key is: Super, Hyper and Meta,
/// and Shift when Ctrl and Alt are held with it (Ctrl+Alt has a column,
/// Ctrl+Shift+Alt has none). Every column of the table carries no parameter, so
/// Alt keeps its `ESC` prefix.
const fn vt52_held(held: KeyModifiers) -> KeyModifiers {
    KeyModifiers {
        shift: held.shift && !(held.ctrl && held.alt),
        super_key: false,
        hyper: false,
        meta: false,
        ..held
    }
}

/// An event in the kitty family.
fn kitty(key: ControlKey, event: &KeyEvent, modes: &EncodeModes) -> TerminalInputPayload {
    let flags = modes.kitty_keyboard_flags;
    let reports_all = flags & FLAG_REPORT_ALL != 0;
    if !reports_all && key != ControlKey::Escape {
        // Enter, Tab and Backspace have no release events unless every key is
        // reported as an escape code (flag 8), whatever modifiers are held and
        // even under flag 2, so the application sees the key once.
        if event.event == KeyEventType::Release {
            return nothing();
        }
        // Flag 1 keeps the legacy bytes of the unmodified key so a reset can be
        // typed.
        if legacy_modifier(event.mods).is_none() {
            return table(key, Column::Plain, modes);
        }
    }
    let params = Params {
        modifier: event.mods.modifier_param(),
        event: if flags & FLAG_REPORT_EVENTS != 0 {
            event.event.kkp_code()
        } else {
            None
        },
    };
    csi_u(key, params, modes.s8c1t)
}

/// The bytes for `event` when `key` is Enter, Tab, Backspace or Escape, or
/// `None` when it is another key.
pub(super) fn encode(
    event: &KeyEvent,
    key: FunctionalKey,
    modes: &EncodeModes,
) -> Option<TerminalInputPayload> {
    let key = ControlKey::of(key)?;
    let flags = modes.kitty_keyboard_flags;
    // A release is reported only under flag 2; without it the application would
    // see the key a second time. A repeat is a press.
    if event.event == KeyEventType::Release && flags & FLAG_REPORT_EVENTS == 0 {
        return Some(nothing());
    }
    Some(match Family::of(flags) {
        Family::Legacy => legacy(key, event.mods, modes),
        Family::Kitty => kitty(key, event, modes),
    })
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::modes::{
        decanm::Decanm, decckm::Decckm, keypad::KeypadMode, meta_sends_escape::MetaSendsEscape,
    };

    use super::*;
    use crate::input::KeyId;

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

    fn with_mok(flags: u32, level: u8) -> EncodeModes {
        EncodeModes {
            modify_other_keys: level,
            ..modes(flags)
        }
    }

    fn with_decbkm(flags: u32) -> EncodeModes {
        EncodeModes {
            backarrow_sends_bs: Decbkm::BackarrowSendsBs,
            ..modes(flags)
        }
    }

    fn with_lnm(flags: u32) -> EncodeModes {
        EncodeModes {
            line_feed_mode: Lnm::NewLine,
            ..modes(flags)
        }
    }

    fn with_application_escape(flags: u32) -> EncodeModes {
        EncodeModes {
            application_escape_key: ApplicationEscapeKey::Set,
            ..modes(flags)
        }
    }

    fn eight_bit(flags: u32) -> EncodeModes {
        EncodeModes {
            s8c1t: S8c1t::EightBit,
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
    const SHIFT_NUM: KeyModifiers = KeyModifiers {
        shift: true,
        num_lock: true,
        ..KeyModifiers::NONE
    };
    const CTRL_CAPS: KeyModifiers = KeyModifiers {
        ctrl: true,
        caps_lock: true,
        ..KeyModifiers::NONE
    };

    const ENTER: FunctionalKey = FunctionalKey::Enter;
    const TAB: FunctionalKey = FunctionalKey::Tab;
    const BACKSPACE: FunctionalKey = FunctionalKey::Backspace;
    const ESCAPE: FunctionalKey = FunctionalKey::Escape;

    /// The seven columns of the spec's table, in table order.
    const COLUMNS: [KeyModifiers; 7] = [NONE, CTRL, ALT, SHIFT, CTRL_SHIFT, ALT_SHIFT, CTRL_ALT];

    fn event(key: FunctionalKey, mods: KeyModifiers, kind: KeyEventType) -> KeyEvent {
        KeyEvent {
            key: KeyId::Functional(key),
            mods,
            event: kind,
            text: None,
        }
    }

    fn bytes(payload: TerminalInputPayload) -> Vec<u8> {
        match payload {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        }
    }

    fn press(key: FunctionalKey, held: KeyModifiers, encode_modes: &EncodeModes) -> Vec<u8> {
        bytes(event(key, held, KeyEventType::Press).encode(encode_modes))
    }

    fn of(
        kind: KeyEventType,
        key: FunctionalKey,
        held: KeyModifiers,
        encode_modes: &EncodeModes,
    ) -> Vec<u8> {
        bytes(event(key, held, kind).encode(encode_modes))
    }

    fn payload(
        key: FunctionalKey,
        held: KeyModifiers,
        encode_modes: &EncodeModes,
    ) -> TerminalInputPayload {
        event(key, held, KeyEventType::Press).encode(encode_modes)
    }

    // -- legacy table ------------------------------------------------------

    #[test]
    fn legacy_enter_follows_the_c0_table() {
        let expected: [&[u8]; 7] = [b"\r", b"\r", b"\x1b\r", b"\r", b"\r", b"\x1b\r", b"\x1b\r"];
        for (held, expected) in COLUMNS.into_iter().zip(expected) {
            assert_eq!(press(ENTER, held, &modes(0)), expected, "{held:?}");
        }
    }

    #[test]
    fn legacy_escape_follows_the_c0_table() {
        let expected: [&[u8]; 7] = [
            b"\x1b",
            b"\x1b",
            b"\x1b\x1b",
            b"\x1b",
            b"\x1b",
            b"\x1b\x1b",
            b"\x1b\x1b",
        ];
        for (held, expected) in COLUMNS.into_iter().zip(expected) {
            assert_eq!(press(ESCAPE, held, &modes(0)), expected, "{held:?}");
        }
    }

    #[test]
    fn legacy_backspace_follows_the_c0_table() {
        let expected: [&[u8]; 7] = [
            b"\x7f",
            b"\x08",
            b"\x1b\x7f",
            b"\x7f",
            b"\x08",
            b"\x1b\x7f",
            b"\x1b\x08",
        ];
        for (held, expected) in COLUMNS.into_iter().zip(expected) {
            assert_eq!(press(BACKSPACE, held, &modes(0)), expected, "{held:?}");
        }
    }

    #[test]
    fn legacy_tab_follows_the_c0_table_with_shift_tab_as_csi_z() {
        let expected: [&[u8]; 7] = [
            b"\t",
            b"\t",
            b"\x1b\t",
            b"\x1b[Z",
            b"\x1b[Z",
            b"\x1b\x1b[Z",
            b"\x1b\t",
        ];
        for (held, expected) in COLUMNS.into_iter().zip(expected) {
            assert_eq!(press(TAB, held, &modes(0)), expected, "{held:?}");
        }
    }

    #[test]
    fn flags_four_and_sixteen_alone_keep_the_legacy_table() {
        for flags in [4, 16, 4 | 16] {
            for held in COLUMNS {
                for key in [ENTER, TAB, BACKSPACE, ESCAPE] {
                    assert_eq!(
                        press(key, held, &modes(flags)),
                        press(key, held, &modes(0)),
                        "{key:?} with {held:?} at flags {flags}"
                    );
                }
            }
        }
    }

    #[test]
    fn legacy_ignores_the_lock_bits_when_choosing_the_column() {
        assert_eq!(press(ENTER, CAPS, &modes(0)), b"\r".to_vec());
        assert_eq!(press(TAB, SHIFT_NUM, &modes(0)), b"\x1b[Z".to_vec());
        assert_eq!(press(BACKSPACE, CTRL_CAPS, &modes(0)), b"\x08".to_vec());
        assert_eq!(press(ESCAPE, CAPS, &modes(0)), b"\x1b".to_vec());
    }

    #[test]
    fn legacy_combinations_outside_the_table_are_csi_u_without_lock_bits() {
        for (key, code) in [(ENTER, 13), (TAB, 9), (BACKSPACE, 127), (ESCAPE, 27)] {
            for (held, parameter) in [
                (CTRL_ALT_SHIFT, 8),
                (SUPER, 9),
                (HYPER, 17),
                (META, 33),
                (
                    KeyModifiers {
                        super_key: true,
                        caps_lock: true,
                        num_lock: true,
                        ..KeyModifiers::NONE
                    },
                    9,
                ),
                (
                    KeyModifiers {
                        shift: true,
                        super_key: true,
                        ..KeyModifiers::NONE
                    },
                    10,
                ),
            ] {
                assert_eq!(
                    press(key, held, &modes(0)),
                    format!("\x1b[{code};{parameter}u").into_bytes(),
                    "{key:?} with {held:?}"
                );
            }
        }
    }

    #[test]
    fn a_legacy_release_sends_nothing_and_a_repeat_is_a_press() {
        for flags in [0, 4, 16] {
            for held in COLUMNS {
                for key in [ENTER, TAB, BACKSPACE, ESCAPE] {
                    assert_eq!(
                        of(KeyEventType::Release, key, held, &modes(flags)),
                        Vec::<u8>::new(),
                        "release of {key:?} with {held:?} at flags {flags}"
                    );
                    assert_eq!(
                        of(KeyEventType::Repeat, key, held, &modes(flags)),
                        of(KeyEventType::Press, key, held, &modes(flags)),
                        "repeat of {key:?} with {held:?} at flags {flags}"
                    );
                }
            }
        }
    }

    // -- DECBKM, LNM and the application escape key -------------------------

    #[test]
    fn decbkm_swaps_the_plain_and_ctrl_backspace_columns() {
        let expected: [&[u8]; 7] = [
            b"\x08",
            b"\x7f",
            b"\x1b\x08",
            b"\x08",
            b"\x7f",
            b"\x1b\x08",
            b"\x1b\x7f",
        ];
        for (held, expected) in COLUMNS.into_iter().zip(expected) {
            assert_eq!(
                press(BACKSPACE, held, &with_decbkm(0)),
                expected,
                "{held:?}"
            );
        }
    }

    #[test]
    fn decbkm_does_not_change_the_other_keys() {
        for key in [ENTER, TAB, ESCAPE] {
            for held in COLUMNS {
                assert_eq!(
                    press(key, held, &with_decbkm(0)),
                    press(key, held, &modes(0)),
                    "{key:?} with {held:?}"
                );
            }
        }
    }

    #[test]
    fn lnm_makes_every_cr_in_the_enter_row_cr_lf() {
        let expected: [&[u8]; 7] = [
            b"\r\n",
            b"\r\n",
            b"\x1b\r\n",
            b"\r\n",
            b"\r\n",
            b"\x1b\r\n",
            b"\x1b\r\n",
        ];
        for (held, expected) in COLUMNS.into_iter().zip(expected) {
            assert_eq!(press(ENTER, held, &with_lnm(0)), expected, "{held:?}");
        }
    }

    #[test]
    fn lnm_does_not_change_the_other_keys() {
        for key in [TAB, BACKSPACE, ESCAPE] {
            for held in COLUMNS {
                assert_eq!(
                    press(key, held, &with_lnm(0)),
                    press(key, held, &modes(0)),
                    "{key:?} with {held:?}"
                );
            }
        }
    }

    #[test]
    fn the_application_escape_key_sends_an_unmodified_escape_as_csi_27() {
        assert_eq!(
            press(ESCAPE, NONE, &with_application_escape(0)),
            b"\x1b[27;1;27~".to_vec()
        );
        assert_eq!(
            press(ESCAPE, CAPS, &with_application_escape(4)),
            b"\x1b[27;1;27~".to_vec()
        );
        assert_eq!(
            of(
                KeyEventType::Repeat,
                ESCAPE,
                NONE,
                &with_application_escape(0)
            ),
            b"\x1b[27;1;27~".to_vec()
        );
        assert_eq!(
            of(
                KeyEventType::Release,
                ESCAPE,
                NONE,
                &with_application_escape(0)
            ),
            Vec::<u8>::new()
        );
    }

    #[test]
    fn the_application_escape_key_leaves_a_modified_escape_and_other_keys_alone() {
        let application = with_application_escape(0);
        assert_eq!(press(ESCAPE, ALT, &application), b"\x1b\x1b".to_vec());
        assert_eq!(press(ESCAPE, CTRL, &application), b"\x1b".to_vec());
        assert_eq!(press(ENTER, NONE, &application), b"\r".to_vec());
    }

    #[test]
    fn the_application_escape_key_does_not_apply_in_the_kitty_family() {
        assert_eq!(
            press(ESCAPE, NONE, &with_application_escape(1)),
            b"\x1b[27u".to_vec()
        );
        assert_eq!(
            press(ESCAPE, NONE, &with_application_escape(8)),
            b"\x1b[27u".to_vec()
        );
        assert_eq!(
            press(ESCAPE, NONE, &with_application_escape(2)),
            b"\x1b[27u".to_vec(),
            "flag 2 alone is the non-legacy family"
        );
    }

    // -- modifyOtherKeys ---------------------------------------------------

    #[test]
    fn modify_other_keys_two_makes_every_modified_key_csi_27() {
        for (key, code) in [(ENTER, 13), (TAB, 9), (BACKSPACE, 127), (ESCAPE, 27)] {
            for (held, parameter) in [
                (SHIFT, 2),
                (ALT, 3),
                (CTRL, 5),
                (CTRL_SHIFT, 6),
                (ALT_SHIFT, 4),
                (CTRL_ALT, 7),
                (CTRL_ALT_SHIFT, 8),
                (SUPER, 9),
            ] {
                assert_eq!(
                    press(key, held, &with_mok(0, 2)),
                    format!("\x1b[27;{parameter};{code}~").into_bytes(),
                    "{key:?} with {held:?}"
                );
            }
        }
    }

    #[test]
    fn modify_other_keys_two_leaves_unmodified_and_lock_only_keys_alone() {
        for key in [ENTER, TAB, BACKSPACE, ESCAPE] {
            assert_eq!(
                press(key, NONE, &with_mok(0, 2)),
                press(key, NONE, &modes(0)),
                "{key:?}"
            );
            assert_eq!(
                press(key, CAPS, &with_mok(0, 2)),
                press(key, NONE, &modes(0)),
                "{key:?} with Caps Lock"
            );
        }
    }

    #[test]
    fn modify_other_keys_one_keeps_the_legacy_table() {
        for key in [ENTER, TAB, BACKSPACE, ESCAPE] {
            for held in COLUMNS {
                assert_eq!(
                    press(key, held, &with_mok(0, 1)),
                    press(key, held, &modes(0)),
                    "{key:?} with {held:?}"
                );
            }
        }
        assert_eq!(press(TAB, ALT, &with_mok(0, 1)), b"\x1b\t".to_vec());
    }

    #[test]
    fn modify_other_keys_is_ignored_in_the_kitty_family() {
        for flags in [1, 2, 8] {
            for key in [ENTER, TAB, BACKSPACE, ESCAPE] {
                assert_eq!(
                    press(key, CTRL, &with_mok(flags, 2)),
                    press(key, CTRL, &modes(flags)),
                    "{key:?} at flags {flags}"
                );
            }
        }
        assert_eq!(press(TAB, SHIFT, &with_mok(1, 2)), b"\x1b[9;2u".to_vec());
    }

    // -- kitty family: flags 1 and 2 ----------------------------------------

    #[test]
    fn flag_one_keeps_the_legacy_bytes_of_unmodified_enter_tab_and_backspace() {
        for flags in [1, 2, 1 | 2, 1 | 4 | 16] {
            assert_eq!(press(ENTER, NONE, &modes(flags)), b"\r".to_vec());
            assert_eq!(press(TAB, NONE, &modes(flags)), b"\t".to_vec());
            assert_eq!(press(BACKSPACE, NONE, &modes(flags)), b"\x7f".to_vec());
            assert_eq!(press(ENTER, NONE, &with_lnm(flags)), b"\r\n".to_vec());
            assert_eq!(
                press(BACKSPACE, NONE, &with_decbkm(flags)),
                b"\x08".to_vec()
            );
        }
    }

    #[test]
    fn flag_one_sends_a_modified_enter_tab_and_backspace_as_csi_u() {
        for (key, code) in [(ENTER, 13), (TAB, 9), (BACKSPACE, 127)] {
            for (held, parameter) in [
                (SHIFT, 2),
                (ALT, 3),
                (CTRL, 5),
                (CTRL_SHIFT, 6),
                (ALT_SHIFT, 4),
                (CTRL_ALT, 7),
                (SUPER, 9),
            ] {
                for flags in [1, 2, 1 | 2] {
                    assert_eq!(
                        press(key, held, &modes(flags)),
                        format!("\x1b[{code};{parameter}u").into_bytes(),
                        "{key:?} with {held:?} at flags {flags}"
                    );
                }
            }
        }
    }

    #[test]
    fn flag_one_sends_escape_as_csi_u_whatever_the_modifiers() {
        for flags in [1, 2, 1 | 2] {
            assert_eq!(press(ESCAPE, NONE, &modes(flags)), b"\x1b[27u".to_vec());
            assert_eq!(press(ESCAPE, ALT, &modes(flags)), b"\x1b[27;3u".to_vec());
            assert_eq!(press(ESCAPE, CTRL, &modes(flags)), b"\x1b[27;5u".to_vec());
            assert_eq!(
                press(ESCAPE, CTRL_SHIFT, &modes(flags)),
                b"\x1b[27;6u".to_vec()
            );
        }
    }

    #[test]
    fn a_modified_kitty_form_keeps_the_lock_bits_in_the_modifier_parameter() {
        assert_eq!(press(ENTER, SHIFT_NUM, &modes(1)), b"\x1b[13;130u".to_vec());
        assert_eq!(press(TAB, CTRL_CAPS, &modes(1)), b"\x1b[9;69u".to_vec());
        assert_eq!(press(ESCAPE, CAPS, &modes(1)), b"\x1b[27;65u".to_vec());
    }

    #[test]
    fn a_lock_bit_alone_keeps_the_legacy_bytes_and_rides_along_in_a_modified_form() {
        for flags in [1, 2, 1 | 2] {
            assert_eq!(press(ENTER, CAPS, &modes(flags)), b"\r".to_vec());
            assert_eq!(
                press(TAB, SHIFT_NUM, &modes(flags)),
                b"\x1b[9;130u".to_vec()
            );
        }
        assert_eq!(press(BACKSPACE, CAPS, &modes(1)), b"\x7f".to_vec());
    }

    #[test]
    fn without_flag_eight_an_unmodified_repeat_is_legacy_and_a_release_sends_nothing() {
        for flags in [1, 2, 1 | 2, 1 | 4 | 16] {
            for key in [ENTER, TAB, BACKSPACE] {
                assert_eq!(
                    of(KeyEventType::Repeat, key, NONE, &modes(flags)),
                    of(KeyEventType::Press, key, NONE, &modes(flags)),
                    "repeat of {key:?} at flags {flags}"
                );
                assert_eq!(
                    of(KeyEventType::Release, key, NONE, &modes(flags)),
                    Vec::<u8>::new(),
                    "release of {key:?} at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn flag_two_without_flag_eight_reports_a_modified_repeat_but_no_release() {
        for flags in [2, 1 | 2] {
            for (key, held) in [(ENTER, SHIFT), (TAB, CTRL), (BACKSPACE, ALT)] {
                assert_eq!(
                    of(KeyEventType::Release, key, held, &modes(flags)),
                    Vec::<u8>::new(),
                    "{key:?} release, flags {flags}"
                );
            }
            assert_eq!(
                of(KeyEventType::Repeat, TAB, CTRL, &modes(flags)),
                b"\x1b[9;5:2u".to_vec()
            );
            assert_eq!(
                of(KeyEventType::Press, ENTER, SHIFT, &modes(flags)),
                b"\x1b[13;2u".to_vec()
            );
            assert_eq!(
                of(KeyEventType::Release, ENTER, CAPS, &modes(flags)),
                Vec::<u8>::new(),
                "a lock bit alone is not a modifier"
            );
        }
    }

    #[test]
    fn flag_two_reports_the_event_of_escape() {
        for flags in [2, 1 | 2] {
            assert_eq!(
                of(KeyEventType::Press, ESCAPE, NONE, &modes(flags)),
                b"\x1b[27u".to_vec()
            );
            assert_eq!(
                of(KeyEventType::Repeat, ESCAPE, NONE, &modes(flags)),
                b"\x1b[27;1:2u".to_vec()
            );
            assert_eq!(
                of(KeyEventType::Release, ESCAPE, NONE, &modes(flags)),
                b"\x1b[27;1:3u".to_vec()
            );
            assert_eq!(
                of(KeyEventType::Release, ESCAPE, ALT, &modes(flags)),
                b"\x1b[27;3:3u".to_vec()
            );
        }
    }

    #[test]
    fn without_flag_two_an_escape_release_sends_nothing_and_a_repeat_is_a_press() {
        for flags in [1, 8, 1 | 8] {
            assert_eq!(
                of(KeyEventType::Release, ESCAPE, NONE, &modes(flags)),
                Vec::<u8>::new(),
                "flags {flags}"
            );
            assert_eq!(
                of(KeyEventType::Repeat, ESCAPE, ALT, &modes(flags)),
                press(ESCAPE, ALT, &modes(flags)),
                "flags {flags}"
            );
        }
    }

    // -- flag 8 --------------------------------------------------------------

    #[test]
    fn flag_eight_sends_every_key_as_csi_u() {
        for (key, code) in [(ENTER, 13), (TAB, 9), (BACKSPACE, 127), (ESCAPE, 27)] {
            for flags in [8, 1 | 8, 4 | 8, 8 | 16] {
                assert_eq!(
                    press(key, NONE, &modes(flags)),
                    format!("\x1b[{code}u").into_bytes(),
                    "{key:?} at flags {flags}"
                );
                assert_eq!(
                    press(key, SHIFT, &modes(flags)),
                    format!("\x1b[{code};2u").into_bytes(),
                    "{key:?} with Shift at flags {flags}"
                );
                assert_eq!(
                    press(key, CTRL_CAPS, &modes(flags)),
                    format!("\x1b[{code};69u").into_bytes(),
                    "{key:?} with Ctrl and Caps Lock at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn flag_eight_ignores_lnm_and_decbkm() {
        assert_eq!(press(ENTER, NONE, &with_lnm(8)), b"\x1b[13u".to_vec());
        assert_eq!(
            press(BACKSPACE, NONE, &with_decbkm(8)),
            b"\x1b[127u".to_vec()
        );
        assert_eq!(
            press(BACKSPACE, CTRL, &with_decbkm(8)),
            b"\x1b[127;5u".to_vec()
        );
    }

    #[test]
    fn flag_eight_with_flag_two_reports_every_event_type() {
        for flags in [2 | 8, 1 | 2 | 8] {
            for (key, code) in [(ENTER, 13), (TAB, 9), (BACKSPACE, 127), (ESCAPE, 27)] {
                assert_eq!(
                    of(KeyEventType::Press, key, NONE, &modes(flags)),
                    format!("\x1b[{code}u").into_bytes()
                );
                assert_eq!(
                    of(KeyEventType::Repeat, key, NONE, &modes(flags)),
                    format!("\x1b[{code};1:2u").into_bytes()
                );
                assert_eq!(
                    of(KeyEventType::Release, key, NONE, &modes(flags)),
                    format!("\x1b[{code};1:3u").into_bytes()
                );
            }
            assert_eq!(
                of(KeyEventType::Release, ENTER, SHIFT, &modes(flags)),
                b"\x1b[13;2:3u".to_vec()
            );
            assert_eq!(
                of(KeyEventType::Repeat, TAB, CTRL_CAPS, &modes(flags)),
                b"\x1b[9;69:2u".to_vec()
            );
        }
    }

    #[test]
    fn flag_eight_without_flag_two_sends_a_repeat_as_a_press_and_a_release_as_nothing() {
        for key in [ENTER, TAB, BACKSPACE, ESCAPE] {
            assert_eq!(
                of(KeyEventType::Repeat, key, SHIFT, &modes(8)),
                press(key, SHIFT, &modes(8))
            );
            assert_eq!(
                of(KeyEventType::Release, key, SHIFT, &modes(8)),
                Vec::<u8>::new()
            );
        }
    }

    // -- introducers and VT52 ---------------------------------------------------

    #[test]
    fn eight_bit_controls_replace_the_csi_introducers() {
        assert_eq!(press(TAB, SHIFT, &eight_bit(0)), b"\x9bZ".to_vec());
        assert_eq!(press(TAB, ALT_SHIFT, &eight_bit(0)), b"\x1b\x9bZ".to_vec());
        assert_eq!(press(ENTER, SUPER, &eight_bit(0)), b"\x9b13;9u".to_vec());
        assert_eq!(press(ESCAPE, NONE, &eight_bit(1)), b"\x9b27u".to_vec());
        assert_eq!(press(TAB, SHIFT, &eight_bit(1)), b"\x9b9;2u".to_vec());
        assert_eq!(press(ENTER, NONE, &eight_bit(8)), b"\x9b13u".to_vec());
        assert_eq!(
            of(KeyEventType::Release, ESCAPE, NONE, &eight_bit(2)),
            b"\x9b27;1:3u".to_vec()
        );
        assert_eq!(
            press(
                TAB,
                SHIFT,
                &EncodeModes {
                    modify_other_keys: 2,
                    ..eight_bit(0)
                }
            ),
            b"\x9b27;2;9~".to_vec()
        );
        assert_eq!(
            press(
                ESCAPE,
                NONE,
                &EncodeModes {
                    application_escape_key: ApplicationEscapeKey::Set,
                    ..eight_bit(0)
                }
            ),
            b"\x9b27;1;27~".to_vec()
        );
    }

    #[test]
    fn eight_bit_controls_leave_the_c0_bytes_alone() {
        assert_eq!(press(ENTER, ALT, &eight_bit(0)), b"\x1b\r".to_vec());
        assert_eq!(press(BACKSPACE, CTRL, &eight_bit(0)), b"\x08".to_vec());
        assert_eq!(press(TAB, ALT, &eight_bit(0)), b"\x1b\t".to_vec());
    }

    #[test]
    fn vt52_mode_takes_the_legacy_family_whatever_the_flags_and_level() {
        let vt52 = |flags: u32, level: u8| EncodeModes {
            vt52: Decanm::Vt52,
            ..with_mok(flags, level)
        };
        for flags in [0, 1, 2, 8] {
            for level in [0, 2] {
                for key in [ENTER, TAB, BACKSPACE, ESCAPE] {
                    for held in COLUMNS {
                        assert_eq!(
                            press(key, held, &vt52(flags, level)),
                            press(key, held, &modes(0)),
                            "{key:?} with {held:?} at flags {flags}, level {level}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn the_application_escape_key_does_not_apply_in_vt52_mode() {
        let set = |vt52: Decanm| EncodeModes {
            vt52,
            ..with_application_escape(0)
        };
        assert_eq!(
            press(ESCAPE, NONE, &set(Decanm::Vt52)),
            b"\x1b".to_vec(),
            "VT52 cannot parse CSI 27;1;27~"
        );
        assert_eq!(
            press(ESCAPE, NONE, &set(Decanm::Ansi)),
            b"\x1b[27;1;27~".to_vec(),
            "ANSI mode keeps the application escape form"
        );
        // A modified Escape is unchanged by the mode either way.
        assert_eq!(
            press(ESCAPE, ALT, &set(Decanm::Vt52)),
            press(ESCAPE, ALT, &modes(0))
        );
    }

    #[test]
    fn vt52_mode_sends_the_legacy_bytes_and_no_release_after_a_kitty_push() {
        let vt52 = EncodeModes {
            vt52: Decanm::Vt52,
            ..modes(1 | 2)
        };
        assert_eq!(press(ESCAPE, NONE, &vt52), b"\x1b".to_vec());
        assert_eq!(press(ESCAPE, ALT, &vt52), b"\x1b\x1b".to_vec());
        assert_eq!(
            of(KeyEventType::Release, ESCAPE, NONE, &vt52),
            Vec::<u8>::new()
        );
        assert_eq!(press(ESCAPE, NONE, &modes(1 | 2)), b"\x1b[27u".to_vec());
    }

    // -- allocation --------------------------------------------------------------

    #[test]
    fn an_unmodified_seven_bit_press_is_a_single_byte_or_a_static_slice() {
        assert_eq!(
            payload(ENTER, NONE, &modes(0)),
            TerminalInputPayload::Single(b'\r')
        );
        assert_eq!(
            payload(TAB, NONE, &modes(0)),
            TerminalInputPayload::Single(b'\t')
        );
        assert_eq!(
            payload(BACKSPACE, NONE, &modes(0)),
            TerminalInputPayload::Single(0x7f)
        );
        assert_eq!(
            payload(BACKSPACE, NONE, &with_decbkm(0)),
            TerminalInputPayload::Single(0x08)
        );
        assert_eq!(
            payload(ESCAPE, NONE, &modes(0)),
            TerminalInputPayload::Single(0x1b)
        );
        assert_eq!(
            payload(ENTER, NONE, &with_lnm(0)),
            TerminalInputPayload::Many(b"\r\n")
        );
        assert_eq!(
            payload(ENTER, NONE, &modes(1)),
            TerminalInputPayload::Single(b'\r')
        );
        assert_eq!(
            payload(ENTER, NONE, &modes(8)),
            TerminalInputPayload::Many(b"\x1b[13u")
        );
        assert_eq!(
            payload(TAB, NONE, &modes(8)),
            TerminalInputPayload::Many(b"\x1b[9u")
        );
        assert_eq!(
            payload(BACKSPACE, NONE, &modes(1 | 8)),
            TerminalInputPayload::Many(b"\x1b[127u")
        );
        assert_eq!(
            payload(ESCAPE, NONE, &modes(1)),
            TerminalInputPayload::Many(b"\x1b[27u")
        );
        assert_eq!(
            payload(ESCAPE, NONE, &with_application_escape(0)),
            TerminalInputPayload::Many(b"\x1b[27;1;27~")
        );
    }

    #[test]
    fn the_modified_legacy_table_rows_are_static_slices_in_seven_bit_mode() {
        assert_eq!(
            payload(ENTER, ALT, &modes(0)),
            TerminalInputPayload::Many(b"\x1b\r")
        );
        assert_eq!(
            payload(TAB, SHIFT, &modes(0)),
            TerminalInputPayload::Many(b"\x1b[Z")
        );
        assert_eq!(
            payload(TAB, ALT_SHIFT, &modes(0)),
            TerminalInputPayload::Many(b"\x1b\x1b[Z")
        );
        assert_eq!(
            payload(BACKSPACE, CTRL, &modes(0)),
            TerminalInputPayload::Single(0x08)
        );
        assert_eq!(
            payload(BACKSPACE, ALT, &modes(0)),
            TerminalInputPayload::Many(b"\x1b\x7f")
        );
        assert_eq!(
            payload(ESCAPE, ALT, &modes(0)),
            TerminalInputPayload::Many(b"\x1b\x1b")
        );
        assert_eq!(
            of(KeyEventType::Release, ENTER, NONE, &modes(1)),
            Vec::<u8>::new()
        );
        assert_eq!(
            event(ENTER, NONE, KeyEventType::Release).encode(&modes(1)),
            TerminalInputPayload::Many(b"")
        );
    }

    #[test]
    fn a_parameterised_or_eight_bit_sequence_is_one_owned_vec() {
        let owned = [
            payload(ENTER, SHIFT, &modes(1)),
            payload(ESCAPE, ALT, &modes(1)),
            payload(ENTER, SUPER, &modes(0)),
            payload(TAB, SHIFT, &with_mok(0, 2)),
            payload(TAB, SHIFT, &eight_bit(0)),
            payload(ENTER, NONE, &eight_bit(8)),
            event(ESCAPE, NONE, KeyEventType::Release).encode(&modes(2)),
            payload(
                ESCAPE,
                NONE,
                &EncodeModes {
                    application_escape_key: ApplicationEscapeKey::Set,
                    ..eight_bit(0)
                },
            ),
        ];
        for payload in owned {
            assert!(matches!(payload, TerminalInputPayload::Owned(_)));
        }
    }

    // -- scope --------------------------------------------------------------------

    #[test]
    fn other_keys_are_left_to_the_caller() {
        for key in [
            FunctionalKey::Up,
            FunctionalKey::Delete,
            FunctionalKey::CapsLock,
            FunctionalKey::Menu,
        ] {
            let key_event = event(key, NONE, KeyEventType::Press);
            assert_eq!(encode(&key_event, key, &modes(0)), None, "{key:?}");
        }
    }
}
