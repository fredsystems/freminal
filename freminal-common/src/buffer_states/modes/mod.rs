// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Typed enums for every DEC private mode supported by Freminal.
//!
//! Each submodule defines a two-variant enum (`Enabled`/`Disabled` or similar)
//! that replaces a raw `bool` flag. Using typed enums prevents accidental
//! inversion at call sites and makes mode state self-documenting in function
//! signatures and struct fields.

use super::mode::SetMode;

pub mod allow_alt_screen;
pub mod allow_column_mode_switch;
pub mod alt_sends_escape;
pub mod alternate_scroll;
pub mod application_escape_key;
pub mod decanm;
pub mod decarm;
pub mod decawm;
pub mod decbkm;
pub mod decckm;
pub mod deccolm;
pub mod declrmm;
pub mod decnkm;
pub mod decnrcm;
pub mod decom;
pub mod decsclm;
pub mod decscnm;
pub mod decsdm;
pub mod dectcem;
pub mod grapheme;
pub mod hilite_mouse_tracking;
pub mod in_band_resize_mode;
pub mod irm;
pub mod kam;
pub mod keypad;
pub mod kitty_keyboard;
pub mod lnm;
pub mod meta_sends_eighth_bit;
pub mod meta_sends_escape;
pub mod mouse;
pub mod numlock_overrides_keypad;
pub mod paste_events;
pub mod private_color_registers;
pub mod reverse_wrap_around;
pub mod rl_bracket;
pub mod s8c1t;
pub mod srm;
pub mod sync_updates;
pub mod theme;
pub mod unknown;
pub mod urxvt_mouse;
pub mod xt_rev_wrap2;
pub mod xtcblink;
pub mod xtextscrn;
pub mod xtmsewin;

/// Implemented by all DEC private mode enums to produce a `DECRPM` response
/// body for `CSI ? Ps $ p` queries.
pub trait ReportMode {
    /// Format the body of a `CSI ? Ps ; Pm $ y` response for this mode.
    ///
    /// The returned string is the body only -- it does **not** include the
    /// `CSI` introducer (`ESC [` or `0x9B`). For example `?2004;1$y` or
    /// `4;2$y`. The caller frames it with the correct C1 encoding for the
    /// current S8C1T mode (`TerminalHandler::write_csi_response`).
    ///
    /// `override_mode` allows the caller to substitute a specific `SetMode`
    /// value instead of the current mode state (used by the emulator when
    /// reporting modes that are not directly stored as this type).
    fn report(&self, override_mode: Option<SetMode>) -> String;
}

/// Implemented by mouse-mode enums that need to expose their ANSI mode number
/// for mode-reporting and X11 encoding.
pub trait MouseModeNumber {
    /// Return the DEC private mode number for this mouse mode variant.
    fn mouse_mode_number(&self) -> usize;
}
