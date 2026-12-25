// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The input-reporting reset: the modes a program that died without cleaning
//! up leaves on, and the one description of them every consumer shares.
//!
//! When a program that turned on mouse tracking, focus reporting or an
//! extended keyboard protocol is killed (an `ssh` drop under a TUI, a crash, a
//! `cat` of a file that contains the sequences), the next reader of the PTY,
//! usually the shell, receives mouse, focus, resize and keyboard reports as
//! garbage at its prompt.  The set that produces that garbage is:
//!
//! - mouse tracking and mouse encoding,
//! - focus reporting (`?1004`),
//! - both kitty keyboard stacks, the primary screen's and the alternate
//!   screen's,
//! - xterm `modifyOtherKeys`,
//! - in-band resize reports (`?2048`),
//! - the application escape key (`?7727`).
//!
//! Bracketed paste, DECCKM, the keypad mode, DECBKM and alternate scroll are
//! deliberately **not** in the set.  A shell sets bracketed paste and DECCKM
//! itself and its line editor expects them on (zsh emits `smkx` after its
//! prompt hook), so resetting them at a prompt breaks the editor; none of the
//! five produces unsolicited input, so a stale one costs a mis-encoded key at
//! worst; and the other terminals that reset anything at all leave them alone
//! short of a full reset.
//!
//! The reset is **one operation with two halves that always run together**.
//! The state it covers lives in two owners: the handler holds
//! modifyOtherKeys, `?7727`, `?2048` and the kitty stacks
//! ([`TerminalHandler::reset_input_reporting`]), and `TerminalState` holds
//! the mouse and focus-reporting fields of `TerminalModes`
//! ([`InputReportingReset::reset_modes`]).  Callers reach both through
//! `TerminalState::reset_input_reporting`, so a half cannot be run alone and
//! the two cannot drift apart.
//!
//! A pane whose child has ended is gated by the same description:
//! [`InputReportingReset::neutralise_encode_modes`] and the `MOUSE_TRACKING`
//! constant give the values the GUI encodes with for a held pane, so what the
//! reset turns off and what a held pane ignores are one list.

use std::convert::Infallible;

use freminal_common::buffer_states::{
    mode::TerminalModes,
    modes::{
        application_escape_key::ApplicationEscapeKey,
        in_band_resize_mode::InBandResizeMode,
        mouse::{MouseEncoding, MouseTrack},
        xtmsewin::XtMseWin,
    },
};

use super::TerminalHandler;
use crate::input::EncodeModes;

/// The input-reporting reset set.  See the module documentation.
///
/// A namespace, not a value: it wraps [`Infallible`], so none can be built. It
/// carries the public description of the set (the off values and the encoder
/// gate) and the `TerminalModes` half of the reset.
///
/// This is the uninhabited-type wrapper `clippy::empty_enums` asks for in
/// place of a variantless enum, which the lint rejects until `!` is stable.
pub struct InputReportingReset(Infallible);

impl InputReportingReset {
    /// Mouse tracking with the set reset: no tracking, so nothing is reported.
    pub const MOUSE_TRACKING: MouseTrack = MouseTrack::NoTracking;

    /// Mouse encoding with the set reset: the legacy X11 encoding, which is
    /// also what a terminal starts with.
    pub const MOUSE_ENCODING: MouseEncoding = MouseEncoding::X11;

    /// Focus reporting (`?1004`) with the set reset.
    pub const FOCUS_REPORTING: XtMseWin = XtMseWin::Disabled;

    /// `modes` as a keyboard encoder reads them once the set is reset:
    /// modifyOtherKeys 0, `?7727` off and no kitty keyboard flags.  Every other
    /// field is returned unchanged.
    #[must_use]
    pub const fn neutralise_encode_modes(modes: EncodeModes) -> EncodeModes {
        EncodeModes {
            modify_other_keys: 0,
            application_escape_key: ApplicationEscapeKey::Reset,
            kitty_keyboard_flags: 0,
            ..modes
        }
    }

    /// The `TerminalModes` half of the reset: mouse tracking, mouse encoding
    /// and focus reporting return to their defaults.  Nothing else in `modes`
    /// changes.
    pub(crate) const fn reset_modes(modes: &mut TerminalModes) {
        modes.mouse_tracking = Self::MOUSE_TRACKING;
        modes.mouse_encoding = Self::MOUSE_ENCODING;
        modes.focus_reporting = Self::FOCUS_REPORTING;
    }
}

impl TerminalHandler {
    /// The handler half of the input-reporting reset: modifyOtherKeys, `?7727`,
    /// `?2048` and both screens' kitty keyboard stacks.  Nothing else in the
    /// handler changes, and nothing is written to the application.
    ///
    /// Only `TerminalState::reset_input_reporting` calls this, together with
    /// [`InputReportingReset::reset_modes`].
    pub(crate) fn reset_input_reporting(&mut self) {
        self.modify_other_keys_level = 0;
        self.application_escape_key = ApplicationEscapeKey::Reset;
        self.in_band_resize_enabled = InBandResizeMode::Reset;
        for stack in self.kitty_keyboard_stack.both_mut() {
            stack.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::InputReportingReset;
    use crate::input::EncodeModes;
    use crate::terminal_handler::TerminalHandler;
    use freminal_common::buffer_states::{
        charset::{CharacterSet, CharsetSlot, CharsetState},
        cursor::CursorPos,
        mode::TerminalModes,
        modes::{
            alt_sends_escape::AltSendsEscape,
            alternate_scroll::AlternateScroll,
            application_escape_key::ApplicationEscapeKey,
            decanm::Decanm,
            decarm::Decarm,
            decbkm::Decbkm,
            decckm::Decckm,
            decscnm::Decscnm,
            in_band_resize_mode::InBandResizeMode,
            keypad::KeypadMode,
            lnm::Lnm,
            meta_sends_escape::MetaSendsEscape,
            mouse::{MouseEncoding, MouseTrack},
            rl_bracket::RlBracket,
            s8c1t::S8c1t,
            sync_updates::SynchronizedUpdates,
            theme::{ColorScheme, ColorSchemeReporting},
            xtmsewin::XtMseWin,
        },
    };

    /// `TerminalModes` with every field away from its default, the
    /// input-reporting fields included.
    fn non_default_modes() -> TerminalModes {
        TerminalModes {
            cursor_key: Decckm::Application,
            bracketed_paste: RlBracket::Enabled,
            focus_reporting: XtMseWin::Enabled,
            mouse_tracking: MouseTrack::XtMseAny,
            mouse_encoding: MouseEncoding::SgrPixels,
            synchronized_updates: SynchronizedUpdates::Draw,
            invert_screen: Decscnm::ReverseDisplay,
            repeat_keys: Decarm::NoRepeatKey,
            line_feed_mode: Lnm::NewLine,
            keypad_mode: KeypadMode::Application,
            backarrow_key_mode: Decbkm::BackarrowSendsBs,
            meta_sends_escape: MetaSendsEscape::Reset,
            alt_sends_escape: AltSendsEscape::Set,
            alternate_scroll: AlternateScroll::Disabled,
            color_scheme_reporting: ColorSchemeReporting::Enabled,
            color_scheme: ColorScheme::Light,
        }
    }

    #[test]
    fn the_modes_half_resets_exactly_mouse_tracking_encoding_and_focus_reporting() {
        let mut modes = non_default_modes();

        InputReportingReset::reset_modes(&mut modes);

        let defaults = TerminalModes::default();
        assert_eq!(modes.mouse_tracking, defaults.mouse_tracking);
        assert_eq!(modes.mouse_encoding, defaults.mouse_encoding);
        assert_eq!(modes.focus_reporting, defaults.focus_reporting);
        // Everything else, compared as one value: the expected state is the
        // original with only the three fields changed.
        let expected = TerminalModes {
            mouse_tracking: defaults.mouse_tracking,
            mouse_encoding: defaults.mouse_encoding,
            focus_reporting: defaults.focus_reporting,
            ..non_default_modes()
        };
        assert_eq!(modes, expected);
        // The fixture really is non-default outside the set, so "survives"
        // cannot hold trivially.
        assert_ne!(modes.bracketed_paste, defaults.bracketed_paste);
        assert_ne!(modes.cursor_key, defaults.cursor_key);
        assert_ne!(modes.keypad_mode, defaults.keypad_mode);
        assert_ne!(modes.backarrow_key_mode, defaults.backarrow_key_mode);
        assert_ne!(modes.alternate_scroll, defaults.alternate_scroll);
    }

    #[test]
    fn the_description_names_the_default_values() {
        let defaults = TerminalModes::default();
        assert_eq!(InputReportingReset::MOUSE_TRACKING, defaults.mouse_tracking);
        assert_eq!(InputReportingReset::MOUSE_ENCODING, defaults.mouse_encoding);
        assert_eq!(
            InputReportingReset::FOCUS_REPORTING,
            defaults.focus_reporting
        );
    }

    /// A handler with every field of the handler half away from its default,
    /// and a few outside it as well.
    fn handler_with_modes_set() -> TerminalHandler {
        let mut handler = TerminalHandler::new(80, 24);
        handler.modify_other_keys_level = 2;
        handler.application_escape_key = ApplicationEscapeKey::Set;
        handler.in_band_resize_enabled = InBandResizeMode::Set;
        for (index, stack) in handler
            .kitty_keyboard_stack
            .both_mut()
            .into_iter()
            .enumerate()
        {
            stack.push(1);
            stack.push(u32::try_from(index).unwrap_or(0) + 4);
        }
        handler
    }

    #[test]
    fn the_handler_half_resets_modify_other_keys_escape_key_in_band_resize_and_both_stacks() {
        let mut handler = handler_with_modes_set();
        assert_eq!(handler.kitty_keyboard_flags(), 4);

        handler.reset_input_reporting();

        assert_eq!(handler.modify_other_keys_level(), 0);
        assert_eq!(
            handler.application_escape_key(),
            ApplicationEscapeKey::Reset
        );
        assert_eq!(handler.in_band_resize_enabled, InBandResizeMode::Reset);
        for stack in handler.kitty_keyboard_stack.both_mut() {
            assert_eq!(stack.current(), 0, "each screen's stack is cleared");
            stack.push(9);
            stack.pop(1);
            assert_eq!(stack.current(), 0, "no entry is left below the top");
        }
    }

    #[test]
    fn the_handler_half_leaves_other_handler_state_alone() {
        use freminal_common::buffer_states::modes::dectcem::Dectcem;
        let mut handler = handler_with_modes_set();
        handler.show_cursor = Dectcem::Hide;
        handler.vt52_mode = Decanm::Vt52;
        handler.s8c1t_mode = S8c1t::EightBit;
        handler
            .charset
            .designate(CharsetSlot::G0, CharacterSet::DecSpecialGraphics);
        handler.buffer.set_cursor_pos(Some(5), Some(3));
        let charset = handler.charset;
        let pointer_shapes = handler.pointer_shape_stack.clone();

        handler.reset_input_reporting();

        assert_eq!(handler.show_cursor, Dectcem::Hide);
        assert_eq!(handler.vt52_mode, Decanm::Vt52);
        assert_eq!(handler.s8c1t_mode, S8c1t::EightBit);
        assert_eq!(handler.charset, charset);
        assert_ne!(handler.charset, CharsetState::default());
        assert_eq!(handler.pointer_shape_stack, pointer_shapes);
        assert_eq!(
            handler.buffer.cursor_screen_pos(),
            CursorPos { x: 5, y: 3 },
            "the cursor stays where it was"
        );
    }

    /// Encoder modes with every field away from its default.
    fn encode_modes() -> EncodeModes {
        EncodeModes {
            cursor_key_app_mode: Decckm::Application,
            keypad_app_mode: KeypadMode::Application,
            modify_other_keys: 2,
            application_escape_key: ApplicationEscapeKey::Set,
            backarrow_sends_bs: Decbkm::BackarrowSendsBs,
            line_feed_mode: Lnm::NewLine,
            s8c1t: S8c1t::EightBit,
            kitty_keyboard_flags: 0b1011,
            meta_sends_escape: MetaSendsEscape::Reset,
            vt52: Decanm::Vt52,
        }
    }

    #[test]
    fn neutralised_encode_modes_zero_exactly_the_set() {
        let modes = encode_modes();

        let neutral = InputReportingReset::neutralise_encode_modes(modes);

        assert_eq!(
            neutral,
            EncodeModes {
                modify_other_keys: 0,
                application_escape_key: ApplicationEscapeKey::Reset,
                kitty_keyboard_flags: 0,
                ..modes
            }
        );
        assert_ne!(neutral, modes);
    }
}
