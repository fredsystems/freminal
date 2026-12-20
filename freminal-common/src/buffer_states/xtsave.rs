// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The modes XTSAVE (`CSI ? Pm s`) and XTRESTORE (`CSI ? Pm r`) act on.
//!
//! xterm keeps one saved value per mode (`savemodes()` / `restoremodes()` in
//! `charproc.c`, "a one-level cache" in `ctlseqs`). Several DEC private codes
//! share one value there: `?1000`, `?1002` and `?1003` store the whole mouse
//! tracking level, `?1005`, `?1006` and `?1016` the mouse encoding, and `?47`,
//! `?1047` and `?1049` which screen is shown. [`SavedModeKey`](crate::buffer_states::xtsave::SavedModeKey) names one such
//! value, so two codes that share a value map to the same key.
//!
//! kitty's misc-protocol page extends the sequence: with no modes listed it
//! saves or restores every mode without side effects
//! ([`XtModeSelection::SideEffectFree`](crate::buffer_states::xtsave::XtModeSelection::SideEffectFree), the set in
//! [`SavedModeKey::SIDE_EFFECT_FREE`](crate::buffer_states::xtsave::SavedModeKey::SIDE_EFFECT_FREE)).

use std::fmt;

use super::mode::Mode;
use super::modes::mouse::MouseTrack;

/// One value the XTSAVE slot holds.
///
/// The variants are the DEC private modes freminal implements that xterm's
/// `savemodes()` saves, plus `?2031`, `?2048` and `?5522` (in kitty's set,
/// unknown to xterm), plus three modes only the bare form reaches: LNM and IRM, which are
/// ANSI modes with no DEC private number, and DECARM, which xterm deliberately
/// ignores in a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SavedModeKey {
    /// DECCKM (`?1`).
    CursorKeys,
    /// DECCOLM (`?3`).
    ColumnMode,
    /// DECSCNM (`?5`).
    ReverseVideo,
    /// DECOM (`?6`).
    Origin,
    /// DECAWM (`?7`).
    AutoWrap,
    /// X10 mouse (`?9`). xterm keeps a separate value for it, which holds the
    /// whole tracking level like the [`Self::MouseTracking`] one.
    X10Mouse,
    /// Cursor blinking (`?12`).
    CursorBlink,
    /// DECTCEM (`?25`).
    CursorVisible,
    /// Allow 80/132 column switching (`?40`).
    AllowColumnMode,
    /// DECNRCM (`?42`).
    NationalCharset,
    /// Reverse wraparound (`?45`).
    ReverseWrap,
    /// The screen shown (`?47`, `?1047`, `?1049`).
    AlternateScreen,
    /// DECNKM (`?66`).
    NumericKeypad,
    /// DECBKM (`?67`).
    BackarrowKey,
    /// DECLRMM (`?69`).
    LeftRightMargins,
    /// DECSDM (`?80`).
    SixelDisplay,
    /// The mouse tracking level (`?1000`, `?1002`, `?1003`).
    MouseTracking,
    /// Focus reporting (`?1004`).
    FocusReporting,
    /// The mouse encoding (`?1005`, `?1006`, `?1016`).
    MouseEncoding,
    /// Alternate scroll (`?1007`).
    AlternateScroll,
    /// Meta sends escape (`?1036`).
    MetaSendsEscape,
    /// Alt sends escape (`?1039`).
    AltSendsEscape,
    /// Extended reverse wraparound (`?1045`).
    ExtendedReverseWrap,
    /// Allow the alternate screen (`?1046`).
    AllowAlternateScreen,
    /// The saved cursor (`?1048`): XTSAVE saves the cursor as DECSC does and
    /// XTRESTORE restores it as DECRC does, as xterm does.
    SavedCursor,
    /// Private sixel colour registers (`?1070`).
    PrivateColorRegisters,
    /// Bracketed paste (`?2004`).
    BracketedPaste,
    /// Colour-scheme change reports (`?2031`).
    ColorSchemeReporting,
    /// Paste events (`?5522`).
    PasteEvents,
    /// In-band resize reports (`?2048`).
    InBandResize,
    /// LNM (ANSI mode 20); reached only by the bare form.
    LineFeed,
    /// IRM (ANSI mode 4); reached only by the bare form.
    Insert,
    /// DECARM (`?8`); reached only by the bare form.
    AutoRepeat,
}

impl SavedModeKey {
    /// The modes the bare form saves and restores: kitty's side-effect-free
    /// set, less the ones freminal does not implement.
    pub const SIDE_EFFECT_FREE: [Self; 14] = [
        Self::LineFeed,
        Self::Insert,
        Self::AutoRepeat,
        Self::BracketedPaste,
        Self::FocusReporting,
        Self::ColorSchemeReporting,
        Self::PasteEvents,
        Self::InBandResize,
        Self::CursorKeys,
        Self::CursorVisible,
        Self::AutoWrap,
        Self::MouseTracking,
        Self::MouseEncoding,
        Self::ReverseVideo,
    ];

    /// The key a DEC private mode in a list names, or `None` when the list
    /// form ignores it.
    ///
    /// `mode` is the mode as parsed for DECSET (`SetMode::DecSet`), which is
    /// how the list is parsed, so `?9` arrives as the X10 tracking level and
    /// is told apart from the other tracking codes. ANSI modes never reach
    /// here: the list is in the DEC private namespace.
    #[must_use]
    pub const fn from_listed_mode(mode: &Mode) -> Option<Self> {
        let key = match mode {
            Mode::Decckm(_) => Self::CursorKeys,
            Mode::Deccolm(_) => Self::ColumnMode,
            Mode::Decscnm(_) => Self::ReverseVideo,
            Mode::Decom(_) => Self::Origin,
            Mode::Decawm(_) => Self::AutoWrap,
            Mode::MouseMode(MouseTrack::XtMsex10) => Self::X10Mouse,
            Mode::MouseMode(_) => Self::MouseTracking,
            Mode::XtCBlink(_) => Self::CursorBlink,
            Mode::Dectem(_) => Self::CursorVisible,
            Mode::AllowColumnModeSwitch(_) => Self::AllowColumnMode,
            Mode::Decnrcm(_) => Self::NationalCharset,
            Mode::ReverseWrapAround(_) => Self::ReverseWrap,
            Mode::XtExtscrn(_) | Mode::AltScreen47(_) | Mode::AltScreen1047(_) => {
                Self::AlternateScreen
            }
            Mode::Decnkm(_) => Self::NumericKeypad,
            Mode::Decbkm(_) => Self::BackarrowKey,
            Mode::Declrmm(_) => Self::LeftRightMargins,
            Mode::Decsdm(_) => Self::SixelDisplay,
            Mode::XtMseWin(_) => Self::FocusReporting,
            Mode::MouseEncodingMode(_) => Self::MouseEncoding,
            Mode::AlternateScroll(_) => Self::AlternateScroll,
            Mode::MetaSendsEscape(_) => Self::MetaSendsEscape,
            Mode::AltSendsEscape(_) => Self::AltSendsEscape,
            Mode::XtRevWrap2(_) => Self::ExtendedReverseWrap,
            Mode::AllowAltScreen(_) => Self::AllowAlternateScreen,
            Mode::SaveCursor1048(_) => Self::SavedCursor,
            Mode::PrivateColorRegisters(_) => Self::PrivateColorRegisters,
            Mode::BracketedPaste(_) => Self::BracketedPaste,
            Mode::ColorSchemeReporting(_) => Self::ColorSchemeReporting,
            Mode::PasteEvents(_) => Self::PasteEvents,
            Mode::InBandResizeMode(_) => Self::InBandResize,
            // xterm ignores DECANM and DECARM in a list; the rest are modes
            // freminal does not implement, modes xterm does not save and that
            // are outside kitty's set, or not DEC private modes at all.
            Mode::NoOp
            | Mode::Decanm(_)
            | Mode::Decarm(_)
            | Mode::Decsclm(_)
            | Mode::LineFeedMode(_)
            | Mode::Irm(_)
            | Mode::SynchronizedUpdates(_)
            | Mode::GraphemeClustering(_)
            | Mode::ApplicationEscapeKey(_)
            | Mode::Kam(_)
            | Mode::Srm(_)
            | Mode::HiliteMouseTracking(_)
            | Mode::MetaSendsEighthBit(_)
            | Mode::NumLockOverridesKeypad(_)
            | Mode::UnknownQuery { .. }
            | Mode::Unknown(_) => return None,
        };
        Some(key)
    }
}

/// Which modes one XTSAVE or XTRESTORE acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum XtModeSelection {
    /// No modes listed (`CSI ? s` / `CSI ? r`): kitty's side-effect-free set,
    /// [`SavedModeKey::SIDE_EFFECT_FREE`].
    SideEffectFree,
    /// The modes listed, in order, each once. Codes the list form ignores are
    /// already dropped, so this can be empty.
    Listed(Vec<SavedModeKey>),
}

impl XtModeSelection {
    /// The modes selected, in the order they are acted on.
    #[must_use]
    pub fn keys(&self) -> &[SavedModeKey] {
        match self {
            Self::SideEffectFree => &SavedModeKey::SIDE_EFFECT_FREE,
            Self::Listed(keys) => keys,
        }
    }
}

impl fmt::Display for XtModeSelection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SideEffectFree => write!(f, "SideEffectFree"),
            Self::Listed(keys) => write!(f, "{keys:?}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::mode::SetMode;

    fn key_of(params: &[u8]) -> Option<SavedModeKey> {
        SavedModeKey::from_listed_mode(&Mode::terminal_mode_from_params(params, SetMode::DecSet))
    }

    #[test]
    fn shared_codes_map_to_one_key() {
        for code in [&b"?1000"[..], b"?1002", b"?1003"] {
            assert_eq!(key_of(code), Some(SavedModeKey::MouseTracking));
        }
        for code in [&b"?1005"[..], b"?1006", b"?1016"] {
            assert_eq!(key_of(code), Some(SavedModeKey::MouseEncoding));
        }
        for code in [&b"?47"[..], b"?1047", b"?1049"] {
            assert_eq!(key_of(code), Some(SavedModeKey::AlternateScreen));
        }
    }

    #[test]
    fn paste_events_is_in_the_list_form_and_the_bare_set() {
        assert_eq!(key_of(b"?5522"), Some(SavedModeKey::PasteEvents));
        assert!(SavedModeKey::SIDE_EFFECT_FREE.contains(&SavedModeKey::PasteEvents));
    }

    #[test]
    fn x10_mouse_has_its_own_key() {
        assert_eq!(key_of(b"?9"), Some(SavedModeKey::X10Mouse));
    }

    #[test]
    fn ignored_codes_have_no_key() {
        // DECANM and DECARM are ignored by xterm; ?4 and ?1001 are not
        // implemented; ?2026 and ?7727 are outside both xterm's and kitty's
        // sets; ?20 is not a DEC private mode.
        for code in [
            &b"?2"[..],
            b"?8",
            b"?4",
            b"?1001",
            b"?2026",
            b"?7727",
            b"?20",
            b"?0",
        ] {
            assert_eq!(key_of(code), None, "{code:?}");
        }
    }

    #[test]
    fn side_effect_free_set_excludes_origin_and_column_mode() {
        let set = SavedModeKey::SIDE_EFFECT_FREE;
        assert!(!set.contains(&SavedModeKey::Origin));
        assert!(!set.contains(&SavedModeKey::ColumnMode));
        assert!(set.contains(&SavedModeKey::LineFeed));
        assert!(set.contains(&SavedModeKey::Insert));
    }

    #[test]
    fn selection_keys() {
        assert_eq!(
            XtModeSelection::SideEffectFree.keys(),
            &SavedModeKey::SIDE_EFFECT_FREE
        );
        let listed = XtModeSelection::Listed(vec![SavedModeKey::Origin]);
        assert_eq!(listed.keys(), &[SavedModeKey::Origin]);
        assert_eq!(listed.to_string(), "[Origin]");
        assert_eq!(
            XtModeSelection::SideEffectFree.to_string(),
            "SideEffectFree"
        );
    }
}
