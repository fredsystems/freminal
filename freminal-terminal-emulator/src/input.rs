// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Terminal input encoding.
//!
//! Key events ([`KeyEvent`]) are encoded to the byte sequences a PTY expects by
//! [`KeyEvent::encode`], under the modes in [`EncodeModes`]. Focus changes are
//! encoded by [`FocusReport::encode`]. This module holds the types they share:
//! the modifier set, the event type, the introducer that opens a generated
//! sequence, and the encoded payload.

use freminal_common::buffer_states::modes::s8c1t::S8c1t;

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
/// These are `pub` so the GUI crate can name them as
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

/// The encoded byte payload produced by [`KeyEvent::encode`] and
/// [`FocusReport::encode`].
#[derive(Eq, PartialEq, Debug)]
pub enum TerminalInputPayload {
    Single(u8),
    Many(&'static [u8]),
    /// Variable-length payload for modified key sequences that cannot be
    /// represented as static byte slices.
    Owned(Vec<u8>),
}

/// A focus change, reported to the application while focus reporting (`?1004`)
/// is set.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FocusReport {
    /// The window gained focus: `CSI I`.
    Gained,
    /// The window lost focus: `CSI O`.
    Lost,
}

impl FocusReport {
    /// The bytes that report this change, opened by the CSI introducer `s8c1t`
    /// selects.
    #[must_use]
    pub fn encode(self, s8c1t: S8c1t) -> TerminalInputPayload {
        let body: &[u8] = match self {
            Self::Gained => b"I",
            Self::Lost => b"O",
        };
        TerminalInputPayload::Owned(Introducer::Csi.frame(s8c1t, body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn focus_reports_are_csi_i_and_csi_o_in_both_c1_modes() {
        let cases = [
            (FocusReport::Gained, S8c1t::SevenBit, &b"\x1b[I"[..]),
            (FocusReport::Gained, S8c1t::EightBit, b"\x9bI"),
            (FocusReport::Lost, S8c1t::SevenBit, b"\x1b[O"),
            (FocusReport::Lost, S8c1t::EightBit, b"\x9bO"),
        ];
        for (report, mode, expected) in cases {
            assert_eq!(
                report.encode(mode),
                TerminalInputPayload::Owned(expected.to_vec()),
                "{report:?} {mode:?}"
            );
        }
    }

    #[test]
    fn key_event_type_codes_are_the_kitty_event_numbers() {
        assert_eq!(KeyEventType::Press.kkp_code(), None);
        assert_eq!(KeyEventType::Repeat.kkp_code(), Some(2));
        assert_eq!(KeyEventType::Release.kkp_code(), Some(3));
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
}
