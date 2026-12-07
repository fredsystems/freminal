// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Native encoding of the navigation, function and system keys.
//!
//! The arrows, Home, End, Insert, Delete, Page Up, Page Down, `F1` to `F35`,
//! Print Screen, Pause, Menu and the media keys are encoded here from a
//! [`KeyEvent`] and the [`EncodeModes`], following the kitty keyboard protocol:
//! <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>.
//!
//! Two families of encoding exist, chosen by the active flags:
//!
//! - **Legacy**, when none of the flags *disambiguate escape codes* (1),
//!   *report event types* (2) or *report all keys as escape codes* (8) is set.
//!   This is the spec's "Legacy functional encoding": `SS3` for the unmodified
//!   `F1`, `F2`, `F4` and `F3`, and for the cursor keys under DECCKM; `CSI`
//!   forms when a modifier is held; keys the legacy table does not describe are
//!   sent as `CSI <code point> u`. Caps Lock and Num Lock bits are never part of
//!   a legacy modifier parameter, a release sends nothing, and a repeat is sent
//!   as a press. The flags *report alternate keys* (4) and *report associated
//!   text* (16) do not leave the legacy family.
//! - **Kitty**, when any of flags 1, 2 or 8 is set. The unmodified cursor keys
//!   and `F1`, `F2`, `F4` use `CSI <letter>` (never `SS3`), `F3` is `CSI 13 ~`,
//!   and the lock bits are part of the modifier parameter. Under flag 2 a repeat
//!   or release carries an event field; without flag 2 a release sends nothing.
//!
//! The modified letter set of the spec has no `R`, so a modified `F3` is
//! `CSI 13 ; <modifiers> ~` in both families.
//!
//! VT52 mode changes the bytes of the cursor keys, `F1` to `F4` and the keypad:
//! the `vt52` module encodes them, ahead of everything here. Every other key is
//! encoded as the legacy family encodes it, whatever the kitty flags,
//! `modifyOtherKeys` level and application escape key mode (`?7727`) were left over
//! from ANSI mode, and with 7-bit controls. The `CSI` forms are not parsed there and
//! xterm sends no modifier parameter below VT100 level, so such a key is encoded as
//! if unmodified (Shift+Home is Home, Ctrl+Delete is `CSI 3~`), and a key whose
//! only legacy form is `CSI <code point> u` (`F13` to `F35`, Print Screen, Pause,
//! the media keys) sends nothing. The Enter, Tab, Backspace and Escape keys keep
//! the `ESC` prefix and the C0 bytes of the spec's table, which carry no
//! parameter (see the `control` module).
//!
//! An unmodified press of a key with a fixed form is a borrowed static slice in
//! 7-bit mode, so the common keystroke does not allocate. Every other sequence
//! is written into a single `Vec`.
//!
//! Enter, Tab, Backspace and Escape have a C0 byte of their own and a table of
//! legacy forms per modifier; the `control` module encodes them, on the same
//! family, flag and sequence-building rules.
//!
//! The modifier keys and the lock keys are reported only under *report all keys
//! as escape codes* (8); the `modifier` module encodes them. The keypad keys
//! have a legacy form that depends on the keypad mode and a kitty form that
//! depends on whether the key produces text; the `keypad` module encodes them.
//! The keys that have a VT52 form are encoded by the `vt52` module while the
//! terminal is in VT52 mode.

mod control;
mod keypad;
mod modifier;
mod vt52;

use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey, decanm::Decanm, decckm::Decckm, s8c1t::S8c1t,
};

use super::sequence::{
    FLAG_REPORT_ALL, FLAG_REPORT_EVENTS, Family, Params, SEQUENCE_CAPACITY, legacy_modifier,
    nothing, write_numbered,
};
use super::{EncodeModes, FunctionalKey, KeyEvent};
use crate::input::{Introducer, KKP_MENU_CODEPOINT, KeyEventType, TerminalInputPayload};

/// The shape of a key's sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Shape {
    /// An arrow, Home, End or the keypad Begin key: `CSI <letter>`, `SS3 <letter>`
    /// under DECCKM in the legacy family.
    Cursor(u8),
    /// `F1`, `F2` or `F4`: `CSI <letter>`, `SS3 <letter>` unmodified in the
    /// legacy family. The legacy unmodified `F3`, `SS3 R`, takes this shape too.
    Pf(u8),
    /// `F3`, before the family and the parameters settle which of its two forms
    /// applies: `SS3 R` unmodified in the legacy family, `CSI 13 ~` otherwise.
    F3,
    /// `CSI <code> ~`.
    Tilde(u8),
    /// `CSI <code point> u`.
    CodePoint(u32),
}

/// The code of the `CSI <code> ~` form of `F3`.
const F3_TILDE_CODE: u8 = 13;
/// The code of the legacy `CSI <code> ~` form of Menu.
const MENU_TILDE_CODE: u8 = 29;

/// The tilde code of function key `number` in `5..=12`.
const fn function_tilde_code(number: u8) -> Option<u8> {
    Some(match number {
        5 => 15,
        6 => 17,
        7 => 18,
        8 => 19,
        9 => 20,
        10 => 21,
        11 => 23,
        12 => 24,
        _ => return None,
    })
}

/// The sequence shape of `key` in `family`, or `None` for a key this module
/// does not encode.
fn shape_of(key: FunctionalKey, family: Family) -> Option<Shape> {
    Some(match key {
        FunctionalKey::Up => Shape::Cursor(b'A'),
        FunctionalKey::Down => Shape::Cursor(b'B'),
        FunctionalKey::Right => Shape::Cursor(b'C'),
        FunctionalKey::Left => Shape::Cursor(b'D'),
        FunctionalKey::Home => Shape::Cursor(b'H'),
        FunctionalKey::End => Shape::Cursor(b'F'),
        FunctionalKey::Insert => Shape::Tilde(2),
        FunctionalKey::Delete => Shape::Tilde(3),
        FunctionalKey::PageUp => Shape::Tilde(5),
        FunctionalKey::PageDown => Shape::Tilde(6),
        FunctionalKey::F(number) => match number.get() {
            1 => Shape::Pf(b'P'),
            2 => Shape::Pf(b'Q'),
            3 => Shape::F3,
            4 => Shape::Pf(b'S'),
            other => match function_tilde_code(other) {
                Some(code) => Shape::Tilde(code),
                None => Shape::CodePoint(number.codepoint()?),
            },
        },
        FunctionalKey::Menu => match family {
            Family::Legacy => Shape::Tilde(MENU_TILDE_CODE),
            Family::Kitty => Shape::CodePoint(KKP_MENU_CODEPOINT),
        },
        FunctionalKey::PrintScreen | FunctionalKey::Pause | FunctionalKey::Media(_) => {
            Shape::CodePoint(key.codepoint()?)
        }
        FunctionalKey::Escape
        | FunctionalKey::Enter
        | FunctionalKey::Tab
        | FunctionalKey::Backspace
        | FunctionalKey::CapsLock
        | FunctionalKey::ScrollLock
        | FunctionalKey::NumLock
        | FunctionalKey::Keypad(_)
        | FunctionalKey::Modifier(_) => return None,
    })
}

/// The shape with `F3` settled: `SS3 R` when it is unmodified in the legacy
/// family, `CSI 13 ~` otherwise.
const fn settle(shape: Shape, family: Family, params: Params) -> Shape {
    match (shape, family) {
        (Shape::F3, Family::Legacy) if params.is_empty() => Shape::Pf(b'R'),
        (Shape::F3, _) => Shape::Tilde(F3_TILDE_CODE),
        (other, _) => other,
    }
}

/// The introducer of the sequence for `shape`.
const fn introducer_of(shape: Shape, family: Family, params: Params, decckm: Decckm) -> Introducer {
    if !matches!(family, Family::Legacy) || !params.is_empty() {
        return Introducer::Csi;
    }
    match shape {
        Shape::Cursor(_) if matches!(decckm, Decckm::Application) => Introducer::Ss3,
        Shape::Pf(_) => Introducer::Ss3,
        Shape::Cursor(_) | Shape::F3 | Shape::Tilde(_) | Shape::CodePoint(_) => Introducer::Csi,
    }
}

/// The 7-bit sequence of a key of fixed form, with no parameters.
///
/// `None` for the code point keys, which are built.
const fn fixed_sequence(introducer: Introducer, shape: Shape) -> Option<&'static [u8]> {
    Some(match (introducer, shape) {
        (Introducer::Csi, Shape::Cursor(b'A')) => b"\x1b[A",
        (Introducer::Csi, Shape::Cursor(b'B')) => b"\x1b[B",
        (Introducer::Csi, Shape::Cursor(b'C')) => b"\x1b[C",
        (Introducer::Csi, Shape::Cursor(b'D')) => b"\x1b[D",
        (Introducer::Csi, Shape::Cursor(b'H')) => b"\x1b[H",
        (Introducer::Csi, Shape::Cursor(b'F')) => b"\x1b[F",
        (Introducer::Csi, Shape::Cursor(b'E')) => b"\x1b[E",
        (Introducer::Ss3, Shape::Cursor(b'A')) => b"\x1bOA",
        (Introducer::Ss3, Shape::Cursor(b'B')) => b"\x1bOB",
        (Introducer::Ss3, Shape::Cursor(b'C')) => b"\x1bOC",
        (Introducer::Ss3, Shape::Cursor(b'D')) => b"\x1bOD",
        (Introducer::Ss3, Shape::Cursor(b'H')) => b"\x1bOH",
        (Introducer::Ss3, Shape::Cursor(b'F')) => b"\x1bOF",
        (Introducer::Ss3, Shape::Cursor(b'E')) => b"\x1bOE",
        (Introducer::Csi, Shape::Pf(b'P')) => b"\x1b[P",
        (Introducer::Csi, Shape::Pf(b'Q')) => b"\x1b[Q",
        (Introducer::Csi, Shape::Pf(b'S')) => b"\x1b[S",
        (Introducer::Ss3, Shape::Pf(b'P')) => b"\x1bOP",
        (Introducer::Ss3, Shape::Pf(b'Q')) => b"\x1bOQ",
        (Introducer::Ss3, Shape::Pf(b'R')) => b"\x1bOR",
        (Introducer::Ss3, Shape::Pf(b'S')) => b"\x1bOS",
        (Introducer::Csi, Shape::Tilde(2)) => b"\x1b[2~",
        (Introducer::Csi, Shape::Tilde(3)) => b"\x1b[3~",
        (Introducer::Csi, Shape::Tilde(5)) => b"\x1b[5~",
        (Introducer::Csi, Shape::Tilde(6)) => b"\x1b[6~",
        (Introducer::Csi, Shape::Tilde(13)) => b"\x1b[13~",
        (Introducer::Csi, Shape::Tilde(15)) => b"\x1b[15~",
        (Introducer::Csi, Shape::Tilde(17)) => b"\x1b[17~",
        (Introducer::Csi, Shape::Tilde(18)) => b"\x1b[18~",
        (Introducer::Csi, Shape::Tilde(19)) => b"\x1b[19~",
        (Introducer::Csi, Shape::Tilde(20)) => b"\x1b[20~",
        (Introducer::Csi, Shape::Tilde(21)) => b"\x1b[21~",
        (Introducer::Csi, Shape::Tilde(23)) => b"\x1b[23~",
        (Introducer::Csi, Shape::Tilde(24)) => b"\x1b[24~",
        (Introducer::Csi, Shape::Tilde(29)) => b"\x1b[29~",
        _ => return None,
    })
}

/// The sequence for `shape`, written into one `Vec`: the introducer, the
/// shape's number or letter, the parameters and the final byte.
fn build_sequence(introducer: Introducer, s8c1t: S8c1t, shape: Shape, params: Params) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(SEQUENCE_CAPACITY);
    bytes.extend_from_slice(introducer.bytes(s8c1t));
    match shape {
        Shape::Cursor(letter) | Shape::Pf(letter) => {
            if !params.is_empty() {
                bytes.push(b'1');
                params.write(&mut bytes);
            }
            bytes.push(letter);
        }
        Shape::Tilde(code) => write_numbered(&mut bytes, u32::from(code), params, b'~'),
        Shape::F3 => write_numbered(&mut bytes, u32::from(F3_TILDE_CODE), params, b'~'),
        Shape::CodePoint(codepoint) => write_numbered(&mut bytes, codepoint, params, b'u'),
    }
    bytes
}

/// The bytes for `event` as a key of `shape`, under `modes`.
///
/// The family follows the flags. A release is reported only under flag 2, and
/// a repeat is a press without it.
fn encode_shape(event: &KeyEvent, shape: Shape, modes: &EncodeModes) -> TerminalInputPayload {
    let flags = modes.kitty_keyboard_flags;
    let family = Family::of(flags);
    let reports_events = flags & FLAG_REPORT_EVENTS != 0;
    // A release is reported only under flag 2; without it the application
    // would otherwise see the key a second time. A repeat is a press.
    if event.event == KeyEventType::Release && !reports_events {
        return nothing();
    }
    let in_vt52 = matches!(modes.vt52, Decanm::Vt52);
    // The `CSI u` form is not parsed in VT52 mode, and the legacy family has no
    // other form for a key whose shape is a code point.
    if in_vt52 && matches!(shape, Shape::CodePoint(_)) {
        return nothing();
    }
    let params = match family {
        // VT52 mode has no modifier parameter anywhere (xterm's
        // `allowModifierParm` is false at that level), so the key is encoded as
        // if unmodified.
        Family::Legacy if in_vt52 => Params {
            modifier: None,
            event: None,
        },
        Family::Legacy => Params {
            modifier: legacy_modifier(event.mods),
            event: None,
        },
        Family::Kitty => Params {
            modifier: event.mods.modifier_param(),
            event: if reports_events {
                event.event.kkp_code()
            } else {
                None
            },
        },
    };
    let shape = settle(shape, family, params);
    let introducer = introducer_of(shape, family, params, modes.cursor_key_app_mode);
    if params.is_empty()
        && matches!(modes.s8c1t, S8c1t::SevenBit)
        && let Some(fixed) = fixed_sequence(introducer, shape)
    {
        return TerminalInputPayload::Many(fixed);
    }
    TerminalInputPayload::Owned(build_sequence(introducer, modes.s8c1t, shape, params))
}

/// The modes a functional key is encoded under in VT52 mode.
///
/// The `CSI` forms are not parsed in VT52 mode, so an application cannot set the
/// kitty flags, `modifyOtherKeys` or the application escape key (`?7727`) there,
/// and a value left over from before the switch must not change the bytes: the
/// key is encoded as the legacy family encodes it, and Escape is a plain `ESC`.
/// S8C1T does not apply either, so a legacy `CSI` fallback form is opened by the
/// 7-bit introducer.
const fn vt52_view(modes: &EncodeModes) -> EncodeModes {
    EncodeModes {
        kitty_keyboard_flags: 0,
        modify_other_keys: 0,
        application_escape_key: ApplicationEscapeKey::Reset,
        s8c1t: S8c1t::SevenBit,
        ..*modes
    }
}

/// The bytes for `event` when `key` is one this module encodes, or `None` when
/// it is not and the caller must encode it.
pub(super) fn encode(
    event: &KeyEvent,
    key: FunctionalKey,
    modes: &EncodeModes,
) -> Option<TerminalInputPayload> {
    let vt52_modes;
    let modes = if matches!(modes.vt52, Decanm::Vt52) {
        vt52_modes = vt52_view(modes);
        &vt52_modes
    } else {
        modes
    };
    if let Some(payload) = vt52::encode(event, key, modes) {
        return Some(payload);
    }
    if let Some(payload) = control::encode(event, key, modes) {
        return Some(payload);
    }
    if let Some(payload) = modifier::encode(event, key, modes) {
        return Some(payload);
    }
    if let FunctionalKey::Keypad(keypad_key) = key {
        return Some(keypad::encode(event, keypad_key, modes));
    }
    let shape = shape_of(key, Family::of(modes.kitty_keyboard_flags))?;
    Some(encode_shape(event, shape, modes))
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decanm::Decanm, decbkm::Decbkm,
        keypad::KeypadMode, lnm::Lnm, meta_sends_escape::MetaSendsEscape, s8c1t::S8c1t,
    };

    use super::super::{FunctionKeyNumber, KeyId, MediaKey};
    use super::*;
    use crate::input::KeyModifiers;

    fn modes(flags: u32) -> EncodeModes {
        with_modify_other_keys(flags, 0)
    }

    fn with_modify_other_keys(flags: u32, level: u8) -> EncodeModes {
        EncodeModes {
            cursor_key_app_mode: Decckm::Ansi,
            keypad_app_mode: KeypadMode::Numeric,
            modify_other_keys: level,
            application_escape_key: ApplicationEscapeKey::Reset,
            backarrow_sends_bs: Decbkm::BackarrowSendsDel,
            line_feed_mode: Lnm::LineFeed,
            s8c1t: S8c1t::SevenBit,
            kitty_keyboard_flags: flags,
            meta_sends_escape: MetaSendsEscape::Set,
            vt52: Decanm::Ansi,
        }
    }

    fn application(flags: u32) -> EncodeModes {
        EncodeModes {
            cursor_key_app_mode: Decckm::Application,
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
    const CAPS: KeyModifiers = KeyModifiers {
        caps_lock: true,
        ..KeyModifiers::NONE
    };
    const SHIFT_NUM: KeyModifiers = KeyModifiers {
        shift: true,
        num_lock: true,
        ..KeyModifiers::NONE
    };

    fn f(number: u8) -> FunctionalKey {
        FunctionalKey::F(FunctionKeyNumber::new(number).expect("in range"))
    }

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

    /// The bytes of a press of `key` with `mods` under `modes`.
    fn press(key: FunctionalKey, held: KeyModifiers, encode_modes: &EncodeModes) -> Vec<u8> {
        bytes(event(key, held, KeyEventType::Press).encode(encode_modes))
    }

    fn of(kind: KeyEventType, key: FunctionalKey, modes: &EncodeModes) -> Vec<u8> {
        bytes(event(key, NONE, kind).encode(modes))
    }

    // -- legacy ---------------------------------------------------------

    #[test]
    fn legacy_cursor_keys_are_csi_and_ss3_under_decckm() {
        for (key, last) in [
            (FunctionalKey::Up, 'A'),
            (FunctionalKey::Down, 'B'),
            (FunctionalKey::Right, 'C'),
            (FunctionalKey::Left, 'D'),
            (FunctionalKey::Home, 'H'),
            (FunctionalKey::End, 'F'),
        ] {
            assert_eq!(
                press(key, NONE, &modes(0)),
                format!("\x1b[{last}").into_bytes(),
                "{key:?}"
            );
            assert_eq!(
                press(key, NONE, &application(0)),
                format!("\x1bO{last}").into_bytes(),
                "{key:?} under DECCKM"
            );
        }
    }

    #[test]
    fn legacy_modified_cursor_keys_are_csi_even_under_decckm() {
        for decckm in [modes(0), application(0)] {
            assert_eq!(
                press(FunctionalKey::Up, CTRL, &decckm),
                b"\x1b[1;5A".to_vec()
            );
            assert_eq!(
                press(FunctionalKey::Home, SHIFT, &decckm),
                b"\x1b[1;2H".to_vec()
            );
        }
    }

    #[test]
    fn modify_other_keys_leaves_the_cursor_and_function_keys_alone() {
        for level in [1, 2] {
            let modes = with_modify_other_keys(0, level);
            assert_eq!(
                press(FunctionalKey::Up, CTRL, &modes),
                b"\x1b[1;5A".to_vec(),
                "level {level}"
            );
            assert_eq!(
                press(f(5), SHIFT, &modes),
                b"\x1b[15;2~".to_vec(),
                "level {level}"
            );
            assert_eq!(
                press(FunctionalKey::Delete, CTRL, &modes),
                b"\x1b[3;5~".to_vec(),
                "level {level}"
            );
        }
    }

    #[test]
    fn legacy_f1_to_f4_are_ss3_whatever_decckm_says() {
        for decckm in [modes(0), application(0)] {
            assert_eq!(press(f(1), NONE, &decckm), b"\x1bOP".to_vec());
            assert_eq!(press(f(2), NONE, &decckm), b"\x1bOQ".to_vec());
            assert_eq!(press(f(3), NONE, &decckm), b"\x1bOR".to_vec());
            assert_eq!(press(f(4), NONE, &decckm), b"\x1bOS".to_vec());
        }
    }

    #[test]
    fn legacy_modified_f1_f2_f4_are_csi_with_the_modifier() {
        assert_eq!(press(f(1), SHIFT, &modes(0)), b"\x1b[1;2P".to_vec());
        assert_eq!(press(f(2), CTRL, &modes(0)), b"\x1b[1;5Q".to_vec());
        assert_eq!(press(f(4), SHIFT, &modes(0)), b"\x1b[1;2S".to_vec());
    }

    #[test]
    fn legacy_modified_f3_is_the_tilde_form_not_csi_r() {
        assert_eq!(press(f(3), SHIFT, &modes(0)), b"\x1b[13;2~".to_vec());
        assert_eq!(press(f(3), CTRL, &modes(0)), b"\x1b[13;5~".to_vec());
    }

    #[test]
    fn legacy_f5_to_f12_use_the_tilde_codes() {
        for (number, code) in [
            (5, 15),
            (6, 17),
            (7, 18),
            (8, 19),
            (9, 20),
            (10, 21),
            (11, 23),
            (12, 24),
        ] {
            assert_eq!(
                press(f(number), NONE, &modes(0)),
                format!("\x1b[{code}~").into_bytes(),
                "F{number}"
            );
            assert_eq!(
                press(f(number), SHIFT, &modes(0)),
                format!("\x1b[{code};2~").into_bytes(),
                "shifted F{number}"
            );
        }
    }

    #[test]
    fn legacy_editing_keys_use_the_tilde_codes() {
        for (key, code) in [
            (FunctionalKey::Insert, 2),
            (FunctionalKey::Delete, 3),
            (FunctionalKey::PageUp, 5),
            (FunctionalKey::PageDown, 6),
        ] {
            assert_eq!(
                press(key, NONE, &modes(0)),
                format!("\x1b[{code}~").into_bytes(),
                "{key:?}"
            );
            assert_eq!(
                press(key, CTRL, &application(0)),
                format!("\x1b[{code};5~").into_bytes(),
                "{key:?} with Ctrl under DECCKM"
            );
        }
    }

    #[test]
    fn legacy_menu_is_the_tilde_form() {
        assert_eq!(
            press(FunctionalKey::Menu, NONE, &modes(0)),
            b"\x1b[29~".to_vec()
        );
        assert_eq!(
            press(FunctionalKey::Menu, SHIFT, &modes(0)),
            b"\x1b[29;2~".to_vec()
        );
    }

    #[test]
    fn legacy_f13_and_above_are_csi_u() {
        assert_eq!(press(f(13), NONE, &modes(0)), b"\x1b[57376u".to_vec());
        assert_eq!(press(f(20), NONE, &modes(0)), b"\x1b[57383u".to_vec());
        assert_eq!(press(f(35), NONE, &modes(0)), b"\x1b[57398u".to_vec());
        assert_eq!(press(f(13), SHIFT, &modes(0)), b"\x1b[57376;2u".to_vec());
    }

    #[test]
    fn legacy_media_print_screen_and_pause_are_csi_u() {
        for (key, code) in [
            (FunctionalKey::Media(MediaKey::PlayPause), 57430),
            (FunctionalKey::Media(MediaKey::Stop), 57432),
            (FunctionalKey::Media(MediaKey::TrackNext), 57435),
            (FunctionalKey::Media(MediaKey::TrackPrevious), 57436),
            (FunctionalKey::Media(MediaKey::LowerVolume), 57438),
            (FunctionalKey::Media(MediaKey::RaiseVolume), 57439),
            (FunctionalKey::Media(MediaKey::MuteVolume), 57440),
            (FunctionalKey::PrintScreen, 57361),
            (FunctionalKey::Pause, 57362),
        ] {
            assert_eq!(
                press(key, NONE, &modes(0)),
                format!("\x1b[{code}u").into_bytes(),
                "{key:?}"
            );
            assert_eq!(
                press(key, CTRL, &modes(0)),
                format!("\x1b[{code};5u").into_bytes(),
                "{key:?} with Ctrl"
            );
        }
    }

    #[test]
    fn legacy_never_encodes_the_lock_bits() {
        assert_eq!(
            press(FunctionalKey::Up, CAPS, &modes(0)),
            b"\x1b[A".to_vec()
        );
        assert_eq!(
            press(FunctionalKey::Up, CAPS, &application(0)),
            b"\x1bOA".to_vec()
        );
        assert_eq!(press(f(1), SHIFT_NUM, &modes(0)), b"\x1b[1;2P".to_vec());
        assert_eq!(press(f(13), CAPS, &modes(0)), b"\x1b[57376u".to_vec());
        assert_eq!(
            press(FunctionalKey::Delete, SHIFT_NUM, &modes(0)),
            b"\x1b[3;2~".to_vec()
        );
    }

    #[test]
    fn flags_four_and_sixteen_alone_keep_the_legacy_forms() {
        for flags in [4, 16, 4 | 16] {
            assert_eq!(
                press(FunctionalKey::Up, NONE, &application(flags)),
                b"\x1bOA".to_vec(),
                "flags {flags}"
            );
            assert_eq!(press(f(1), NONE, &modes(flags)), b"\x1bOP".to_vec());
            assert_eq!(press(f(13), NONE, &modes(flags)), b"\x1b[57376u".to_vec());
        }
    }

    #[test]
    fn a_legacy_release_sends_nothing_and_a_repeat_is_a_press() {
        for flags in [0, 4, 16] {
            for key in [
                FunctionalKey::Up,
                FunctionalKey::Delete,
                f(1),
                f(5),
                f(13),
                FunctionalKey::Menu,
                FunctionalKey::Media(MediaKey::Stop),
            ] {
                assert_eq!(
                    of(KeyEventType::Release, key, &modes(flags)),
                    Vec::<u8>::new(),
                    "release of {key:?} at flags {flags}"
                );
                assert_eq!(
                    of(KeyEventType::Repeat, key, &modes(flags)),
                    of(KeyEventType::Press, key, &modes(flags)),
                    "repeat of {key:?} at flags {flags}"
                );
            }
        }
    }

    // -- non-legacy ------------------------------------------------------

    #[test]
    fn non_legacy_unmodified_keys_never_use_ss3() {
        for flags in [1, 2, 8, 1 | 8, 1 | 2 | 4 | 8 | 16] {
            for (key, expected) in [
                (FunctionalKey::Up, "\x1b[A"),
                (FunctionalKey::Down, "\x1b[B"),
                (FunctionalKey::Right, "\x1b[C"),
                (FunctionalKey::Left, "\x1b[D"),
                (FunctionalKey::Home, "\x1b[H"),
                (FunctionalKey::End, "\x1b[F"),
                (f(1), "\x1b[P"),
                (f(2), "\x1b[Q"),
                (f(3), "\x1b[13~"),
                (f(4), "\x1b[S"),
            ] {
                assert_eq!(
                    press(key, NONE, &application(flags)),
                    expected.as_bytes().to_vec(),
                    "{key:?} at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn non_legacy_tilde_keys() {
        for flags in [1, 2, 8] {
            for (key, expected) in [
                (FunctionalKey::Insert, "\x1b[2~"),
                (FunctionalKey::Delete, "\x1b[3~"),
                (FunctionalKey::PageUp, "\x1b[5~"),
                (FunctionalKey::PageDown, "\x1b[6~"),
                (f(5), "\x1b[15~"),
                (f(6), "\x1b[17~"),
                (f(7), "\x1b[18~"),
                (f(8), "\x1b[19~"),
                (f(9), "\x1b[20~"),
                (f(10), "\x1b[21~"),
                (f(11), "\x1b[23~"),
                (f(12), "\x1b[24~"),
            ] {
                assert_eq!(
                    press(key, NONE, &modes(flags)),
                    expected.as_bytes().to_vec(),
                    "{key:?} at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn non_legacy_menu_print_screen_pause_media_and_f13_are_csi_u() {
        for (key, expected) in [
            (FunctionalKey::Menu, "\x1b[57363u"),
            (FunctionalKey::PrintScreen, "\x1b[57361u"),
            (FunctionalKey::Pause, "\x1b[57362u"),
            (FunctionalKey::Media(MediaKey::Play), "\x1b[57428u"),
            (f(13), "\x1b[57376u"),
            (f(35), "\x1b[57398u"),
        ] {
            assert_eq!(
                press(key, NONE, &modes(1)),
                expected.as_bytes().to_vec(),
                "{key:?}"
            );
        }
    }

    #[test]
    fn non_legacy_modified_keys_carry_the_modifier_parameter() {
        assert_eq!(
            press(FunctionalKey::Up, CTRL, &application(1)),
            b"\x1b[1;5A".to_vec()
        );
        assert_eq!(press(f(1), SHIFT, &modes(8)), b"\x1b[1;2P".to_vec());
        assert_eq!(press(f(3), SHIFT, &modes(1)), b"\x1b[13;2~".to_vec());
        assert_eq!(
            press(FunctionalKey::Delete, CTRL, &modes(1)),
            b"\x1b[3;5~".to_vec()
        );
        assert_eq!(press(f(13), SHIFT, &modes(1)), b"\x1b[57376;2u".to_vec());
        assert_eq!(
            press(FunctionalKey::Menu, SHIFT, &modes(8)),
            b"\x1b[57363;2u".to_vec()
        );
    }

    #[test]
    fn non_legacy_modifier_parameters_include_the_lock_bits() {
        assert_eq!(
            press(FunctionalKey::Up, CAPS, &modes(1)),
            b"\x1b[1;65A".to_vec()
        );
        assert_eq!(press(f(1), SHIFT_NUM, &modes(1)), b"\x1b[1;130P".to_vec());
        assert_eq!(
            press(FunctionalKey::Insert, CAPS, &modes(8)),
            b"\x1b[2;65~".to_vec()
        );
        assert_eq!(press(f(13), CAPS, &modes(1)), b"\x1b[57376;65u".to_vec());
    }

    #[test]
    fn flag_two_alone_takes_the_non_legacy_forms() {
        assert_eq!(
            press(FunctionalKey::Up, NONE, &application(2)),
            b"\x1b[A".to_vec()
        );
        assert_eq!(press(f(1), NONE, &modes(2)), b"\x1b[P".to_vec());
        assert_eq!(press(f(3), NONE, &modes(2)), b"\x1b[13~".to_vec());
        assert_eq!(press(f(13), NONE, &modes(2)), b"\x1b[57376u".to_vec());
        assert_eq!(
            of(KeyEventType::Release, f(1), &modes(2)),
            b"\x1b[1;1:3P".to_vec()
        );
    }

    // -- event types -----------------------------------------------------

    #[test]
    fn flag_two_reports_repeat_and_release_with_the_event_field() {
        for flags in [2, 1 | 2, 2 | 8] {
            for (key, repeat, release) in [
                (FunctionalKey::Up, "\x1b[1;1:2A", "\x1b[1;1:3A"),
                (FunctionalKey::End, "\x1b[1;1:2F", "\x1b[1;1:3F"),
                (f(1), "\x1b[1;1:2P", "\x1b[1;1:3P"),
                (f(3), "\x1b[13;1:2~", "\x1b[13;1:3~"),
                (f(5), "\x1b[15;1:2~", "\x1b[15;1:3~"),
                (FunctionalKey::Delete, "\x1b[3;1:2~", "\x1b[3;1:3~"),
                (f(13), "\x1b[57376;1:2u", "\x1b[57376;1:3u"),
                (FunctionalKey::Menu, "\x1b[57363;1:2u", "\x1b[57363;1:3u"),
                (
                    FunctionalKey::Media(MediaKey::Stop),
                    "\x1b[57432;1:2u",
                    "\x1b[57432;1:3u",
                ),
            ] {
                assert_eq!(
                    of(KeyEventType::Repeat, key, &modes(flags)),
                    repeat.as_bytes().to_vec(),
                    "repeat of {key:?} at flags {flags}"
                );
                assert_eq!(
                    of(KeyEventType::Release, key, &modes(flags)),
                    release.as_bytes().to_vec(),
                    "release of {key:?} at flags {flags}"
                );
            }
        }
    }

    #[test]
    fn a_press_under_flag_two_has_no_event_field() {
        assert_eq!(
            press(FunctionalKey::Up, NONE, &modes(1 | 2)),
            b"\x1b[A".to_vec()
        );
        assert_eq!(press(f(5), NONE, &modes(2)), b"\x1b[15~".to_vec());
    }

    #[test]
    fn the_event_field_follows_the_modifier_parameter() {
        let release = event(FunctionalKey::Up, CTRL, KeyEventType::Release);
        assert_eq!(bytes(release.encode(&modes(2))), b"\x1b[1;5:3A".to_vec());
        let repeat = event(f(5), SHIFT, KeyEventType::Repeat);
        assert_eq!(
            bytes(repeat.encode(&modes(1 | 2))),
            b"\x1b[15;2:2~".to_vec()
        );
        let caps_release = event(f(13), CAPS, KeyEventType::Release);
        assert_eq!(
            bytes(caps_release.encode(&modes(2))),
            b"\x1b[57376;65:3u".to_vec()
        );
    }

    #[test]
    fn without_flag_two_a_non_legacy_release_sends_nothing_and_a_repeat_is_a_press() {
        for flags in [1, 8, 1 | 8, 1 | 4 | 16] {
            for key in [
                FunctionalKey::Up,
                FunctionalKey::PageDown,
                f(1),
                f(8),
                f(13),
                FunctionalKey::Pause,
            ] {
                assert_eq!(
                    of(KeyEventType::Release, key, &modes(flags)),
                    Vec::<u8>::new(),
                    "release of {key:?} at flags {flags}"
                );
                assert_eq!(
                    of(KeyEventType::Repeat, key, &modes(flags)),
                    of(KeyEventType::Press, key, &modes(flags)),
                    "repeat of {key:?} at flags {flags}"
                );
            }
        }
    }

    // -- introducers and VT52 ---------------------------------------------

    #[test]
    fn eight_bit_controls_replace_every_introducer() {
        let eight = |flags: u32, decckm: Decckm| EncodeModes {
            s8c1t: S8c1t::EightBit,
            cursor_key_app_mode: decckm,
            ..modes(flags)
        };
        assert_eq!(
            press(FunctionalKey::Up, NONE, &eight(0, Decckm::Ansi)),
            b"\x9bA".to_vec()
        );
        assert_eq!(
            press(FunctionalKey::Up, NONE, &eight(0, Decckm::Application)),
            b"\x8fA".to_vec()
        );
        assert_eq!(
            press(f(1), NONE, &eight(0, Decckm::Ansi)),
            b"\x8fP".to_vec()
        );
        assert_eq!(
            press(f(3), NONE, &eight(0, Decckm::Ansi)),
            b"\x8fR".to_vec()
        );
        assert_eq!(
            press(f(3), SHIFT, &eight(0, Decckm::Ansi)),
            b"\x9b13;2~".to_vec()
        );
        assert_eq!(
            press(f(13), NONE, &eight(0, Decckm::Ansi)),
            b"\x9b57376u".to_vec()
        );
        assert_eq!(
            press(f(5), NONE, &eight(1, Decckm::Ansi)),
            b"\x9b15~".to_vec()
        );
        assert_eq!(
            of(
                KeyEventType::Release,
                FunctionalKey::Up,
                &eight(2, Decckm::Ansi)
            ),
            b"\x9b1;1:3A".to_vec()
        );
    }

    #[test]
    fn vt52_mode_keeps_the_legacy_bytes_of_the_keys_without_a_vt52_form() {
        let vt52 = |flags: u32| EncodeModes {
            vt52: Decanm::Vt52,
            ..modes(flags)
        };
        for flags in [0, 1, 2] {
            for key in [f(5), FunctionalKey::Delete, FunctionalKey::Home] {
                assert_eq!(
                    press(key, NONE, &vt52(flags)),
                    press(key, NONE, &modes(0)),
                    "{key:?} at flags {flags}"
                );
            }
            // `F13` has only the `CSI u` form, which VT52 mode does not parse.
            assert_eq!(
                press(f(13), NONE, &vt52(flags)),
                Vec::<u8>::new(),
                "F13 at flags {flags}"
            );
        }
    }

    // -- allocation --------------------------------------------------------

    #[test]
    fn an_unmodified_seven_bit_press_of_a_fixed_key_is_a_static_slice() {
        let cases: [(FunctionalKey, EncodeModes, &'static [u8]); 12] = [
            (FunctionalKey::Up, modes(0), b"\x1b[A"),
            (FunctionalKey::Up, application(0), b"\x1bOA"),
            (FunctionalKey::Home, application(0), b"\x1bOH"),
            (f(1), modes(0), b"\x1bOP"),
            (f(3), modes(0), b"\x1bOR"),
            (f(5), modes(0), b"\x1b[15~"),
            (FunctionalKey::Insert, modes(0), b"\x1b[2~"),
            (FunctionalKey::Menu, modes(0), b"\x1b[29~"),
            (FunctionalKey::Up, application(1), b"\x1b[A"),
            (f(1), modes(8), b"\x1b[P"),
            (f(3), modes(1), b"\x1b[13~"),
            (FunctionalKey::PageDown, modes(2), b"\x1b[6~"),
        ];
        for (key, encode_modes, expected) in cases {
            assert_eq!(
                event(key, NONE, KeyEventType::Press).encode(&encode_modes),
                TerminalInputPayload::Many(expected),
                "{key:?} at flags {}",
                encode_modes.kitty_keyboard_flags
            );
        }
    }

    #[test]
    fn every_fixed_key_has_a_static_form_in_both_families() {
        let keys = [
            FunctionalKey::Up,
            FunctionalKey::Down,
            FunctionalKey::Left,
            FunctionalKey::Right,
            FunctionalKey::Home,
            FunctionalKey::End,
            FunctionalKey::Insert,
            FunctionalKey::Delete,
            FunctionalKey::PageUp,
            FunctionalKey::PageDown,
        ];
        for number in 1..=12 {
            for flags in [0, 1] {
                for encode_modes in [modes(flags), application(flags)] {
                    let payload = event(f(number), NONE, KeyEventType::Press).encode(&encode_modes);
                    assert!(
                        matches!(payload, TerminalInputPayload::Many(_)),
                        "F{number} at flags {flags}"
                    );
                }
            }
        }
        for key in keys {
            for flags in [0, 1] {
                for encode_modes in [modes(flags), application(flags)] {
                    let payload = event(key, NONE, KeyEventType::Press).encode(&encode_modes);
                    let is_static = matches!(payload, TerminalInputPayload::Many(_));
                    assert!(is_static, "{key:?} at flags {flags}");
                }
            }
        }
    }

    #[test]
    fn a_parameterised_or_eight_bit_sequence_is_one_owned_vec() {
        let eight = EncodeModes {
            s8c1t: S8c1t::EightBit,
            ..modes(0)
        };
        let owned = [
            event(FunctionalKey::Up, CTRL, KeyEventType::Press).encode(&modes(0)),
            event(FunctionalKey::Up, NONE, KeyEventType::Press).encode(&eight),
            event(f(13), NONE, KeyEventType::Press).encode(&modes(0)),
            event(f(1), NONE, KeyEventType::Release).encode(&modes(2)),
        ];
        for payload in owned {
            assert!(matches!(payload, TerminalInputPayload::Owned(_)));
        }
    }

    // -- scope -------------------------------------------------------------

    #[test]
    fn every_functional_key_is_native_in_ansi_and_vt52_mode() {
        use super::super::{KeySide, KeypadKey, ModifierKey};
        let vt52 = EncodeModes {
            vt52: Decanm::Vt52,
            ..modes(0)
        };
        for key in [
            FunctionalKey::CapsLock,
            FunctionalKey::NumLock,
            FunctionalKey::ScrollLock,
            FunctionalKey::Modifier(ModifierKey::Shift(KeySide::Left)),
            FunctionalKey::Keypad(KeypadKey::Add),
            FunctionalKey::Up,
            FunctionalKey::Enter,
        ] {
            let key_event = event(key, NONE, KeyEventType::Press);
            assert!(encode(&key_event, key, &modes(0)).is_some(), "{key:?}");
            assert!(encode(&key_event, key, &modes(8)).is_some(), "{key:?}");
        }
        let keypad = FunctionalKey::Keypad(KeypadKey::Add);
        let key_event = event(keypad, NONE, KeyEventType::Press);
        assert!(encode(&key_event, keypad, &vt52).is_some());
    }
}
