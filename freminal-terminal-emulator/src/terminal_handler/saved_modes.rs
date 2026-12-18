// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The XTSAVE slot, and where each value in it comes from.
//!
//! XTSAVE (`CSI ? Pm s`) stores one value per mode and XTRESTORE
//! (`CSI ? Pm r`) puts it back; there is a single global slot, so nothing
//! about it is per screen. The modes live in three owners (the
//! `TerminalModes` on `TerminalState`, the handler's own fields, and the
//! `Buffer`), so [`TerminalHandler::mode_to_save`] reads a mode from whichever
//! owns it, given the `TerminalModes` the caller holds.
//!
//! A value is stored as the [`Mode`] that sets it back, so a restore is the
//! same operation as the application sending that mode: every side effect of
//! setting the mode runs again. xterm's `restoremodes()` does the same (it
//! runs each mode's update hook), so restoring `?6` homes the cursor and
//! restoring `?2048` sends a size report.
//!
//! A mode that was never saved restores to its reset value: xterm's slot
//! starts zeroed and nothing else writes it. The reset value is the mode as
//! `CSI ? Pm l` (or `CSI Pm l`) sets it, built from the same parser table, so
//! the two cannot drift. The slot is deliberately outside every reset: RIS and
//! DECSTR leave it alone, as they do in xterm.

use std::collections::HashMap;

use freminal_common::buffer_states::{
    mode::{Mode, SetMode, TerminalModes},
    modes::{
        allow_column_mode_switch::AllowColumnModeSwitch, deccolm::Deccolm, decnkm::Decnkm,
        keypad::KeypadMode, xtcblink::XtCBlink, xtextscrn::AltScreen47,
    },
    xtsave::SavedModeKey,
};
use freminal_common::cursor::CursorVisualStyle;

use super::TerminalHandler;

/// The values XTSAVE has stored, one per [`SavedModeKey`], each as the
/// [`Mode`] that sets it back.
///
/// A key that was never saved has no entry. `?1048` never has one: saving the
/// cursor is DECSC itself and restoring it is DECRC, so the cursor lives where
/// DECSC keeps it.
#[derive(Debug, Default)]
pub struct SavedModes {
    values: HashMap<SavedModeKey, Mode>,
}

impl SavedModes {
    /// Remember `mode` as the saved value of `key`, replacing any earlier one.
    pub(crate) fn store(&mut self, key: SavedModeKey, mode: Mode) {
        self.values.insert(key, mode);
    }

    /// The mode a restore of `key` applies: the saved value, or the reset
    /// value when nothing was saved.
    pub(crate) fn mode_to_restore(&self, key: SavedModeKey) -> Mode {
        self.values
            .get(&key)
            .cloned()
            .unwrap_or_else(|| reset_mode(key))
    }
}

/// `key` as `CSI ? Pm l` (or `CSI Pm l` for the ANSI modes) sets it.
fn reset_mode(key: SavedModeKey) -> Mode {
    let code: &[u8] = match key {
        SavedModeKey::CursorKeys => b"?1",
        SavedModeKey::ColumnMode => b"?3",
        SavedModeKey::ReverseVideo => b"?5",
        SavedModeKey::Origin => b"?6",
        SavedModeKey::AutoWrap => b"?7",
        SavedModeKey::X10Mouse => b"?9",
        SavedModeKey::CursorBlink => b"?12",
        SavedModeKey::CursorVisible => b"?25",
        SavedModeKey::AllowColumnMode => b"?40",
        SavedModeKey::NationalCharset => b"?42",
        SavedModeKey::ReverseWrap => b"?45",
        // The alternate-screen codes share one value and restoring it
        // switches screens without clearing, which is `?47`.
        SavedModeKey::AlternateScreen => b"?47",
        SavedModeKey::NumericKeypad => b"?66",
        SavedModeKey::BackarrowKey => b"?67",
        SavedModeKey::LeftRightMargins => b"?69",
        SavedModeKey::SixelDisplay => b"?80",
        SavedModeKey::MouseTracking => b"?1000",
        SavedModeKey::FocusReporting => b"?1004",
        SavedModeKey::MouseEncoding => b"?1006",
        SavedModeKey::AlternateScroll => b"?1007",
        SavedModeKey::MetaSendsEscape => b"?1036",
        SavedModeKey::AltSendsEscape => b"?1039",
        SavedModeKey::ExtendedReverseWrap => b"?1045",
        SavedModeKey::AllowAlternateScreen => b"?1046",
        SavedModeKey::SavedCursor => b"?1048",
        SavedModeKey::PrivateColorRegisters => b"?1070",
        SavedModeKey::BracketedPaste => b"?2004",
        SavedModeKey::ColorSchemeReporting => b"?2031",
        SavedModeKey::InBandResize => b"?2048",
        SavedModeKey::LineFeed => b"20",
        SavedModeKey::Insert => b"4",
        SavedModeKey::AutoRepeat => b"?8",
    };
    Mode::terminal_mode_from_params(code, SetMode::DecRst)
}

impl TerminalHandler {
    /// The mode that sets `key` back to its value right now, read from
    /// whichever owner holds it (`modes` is the caller's `TerminalModes`).
    ///
    /// `None` when XTSAVE leaves the key alone: `?3` is saved only while
    /// column switching is allowed (`?40`), as in xterm, and `?1048` stores no
    /// value because the cursor is saved by DECSC itself.
    pub(crate) fn mode_to_save(&self, key: SavedModeKey, modes: &TerminalModes) -> Option<Mode> {
        let mode = match key {
            SavedModeKey::CursorKeys => Mode::Decckm(modes.cursor_key),
            SavedModeKey::ColumnMode => {
                if self.allow_column_mode_switch != AllowColumnModeSwitch::AllowColumnModeSwitch {
                    return None;
                }
                // Any width but 132 is the 80-column side of the switch.
                Mode::Deccolm(if self.buffer.terminal_width() == 132 {
                    Deccolm::Column132
                } else {
                    Deccolm::Column80
                })
            }
            SavedModeKey::ReverseVideo => Mode::Decscnm(modes.invert_screen.clone()),
            SavedModeKey::Origin => Mode::Decom(self.buffer.is_decom_enabled()),
            SavedModeKey::AutoWrap => Mode::Decawm(self.buffer.is_wrap_enabled()),
            // `?9` keeps its own slot but holds the whole tracking level, as
            // the `?1000` family does.
            SavedModeKey::X10Mouse | SavedModeKey::MouseTracking => {
                Mode::MouseMode(modes.mouse_tracking.clone())
            }
            SavedModeKey::CursorBlink => Mode::XtCBlink(self.cursor_blink()),
            SavedModeKey::CursorVisible => Mode::Dectem(self.show_cursor.clone()),
            SavedModeKey::AllowColumnMode => {
                Mode::AllowColumnModeSwitch(self.allow_column_mode_switch)
            }
            SavedModeKey::NationalCharset => Mode::Decnrcm(self.nrc_mode),
            SavedModeKey::ReverseWrap => Mode::ReverseWrapAround(self.reverse_wrap),
            SavedModeKey::AlternateScreen => Mode::AltScreen47(if self.is_alternate_screen() {
                AltScreen47::Alternate
            } else {
                AltScreen47::Primary
            }),
            SavedModeKey::NumericKeypad => Mode::Decnkm(match modes.keypad_mode {
                KeypadMode::Application => Decnkm::Application,
                KeypadMode::Numeric => Decnkm::Numeric,
            }),
            SavedModeKey::BackarrowKey => Mode::Decbkm(modes.backarrow_key_mode),
            SavedModeKey::LeftRightMargins => Mode::Declrmm(self.buffer.is_declrmm_enabled()),
            SavedModeKey::SixelDisplay => Mode::Decsdm(self.sixel_display_mode),
            SavedModeKey::FocusReporting => Mode::XtMseWin(modes.focus_reporting.clone()),
            SavedModeKey::MouseEncoding => Mode::MouseEncodingMode(modes.mouse_encoding.clone()),
            SavedModeKey::AlternateScroll => Mode::AlternateScroll(modes.alternate_scroll),
            SavedModeKey::MetaSendsEscape => Mode::MetaSendsEscape(modes.meta_sends_escape),
            SavedModeKey::AltSendsEscape => Mode::AltSendsEscape(modes.alt_sends_escape),
            SavedModeKey::ExtendedReverseWrap => Mode::XtRevWrap2(self.xt_rev_wrap2),
            SavedModeKey::AllowAlternateScreen => Mode::AllowAltScreen(self.allow_alt_screen),
            SavedModeKey::SavedCursor => return None,
            SavedModeKey::PrivateColorRegisters => {
                Mode::PrivateColorRegisters(self.private_color_registers)
            }
            SavedModeKey::BracketedPaste => Mode::BracketedPaste(modes.bracketed_paste.clone()),
            SavedModeKey::ColorSchemeReporting => {
                Mode::ColorSchemeReporting(modes.color_scheme_reporting)
            }
            SavedModeKey::InBandResize => Mode::InBandResizeMode(self.in_band_resize_enabled),
            SavedModeKey::LineFeed => Mode::LineFeedMode(self.buffer.is_lnm_enabled()),
            SavedModeKey::Insert => Mode::Irm(self.insert_mode),
            SavedModeKey::AutoRepeat => Mode::Decarm(modes.repeat_keys),
        };
        Some(mode)
    }

    /// Whether the cursor blinks, as the `?12` query reports it.
    const fn cursor_blink(&self) -> XtCBlink {
        if matches!(
            self.cursor_visual_style,
            CursorVisualStyle::BlockCursorBlink
                | CursorVisualStyle::UnderlineCursorBlink
                | CursorVisualStyle::VerticalLineCursorBlink
        ) {
            XtCBlink::Blinking
        } else {
            XtCBlink::Steady
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::modes::{
        decawm::Decawm, dectcem::Dectcem, xtextscrn::SaveCursor1048,
    };

    #[test]
    fn reset_values_match_decrst() {
        assert_eq!(
            reset_mode(SavedModeKey::AutoWrap),
            Mode::Decawm(Decawm::NoAutoWrap)
        );
        assert_eq!(
            reset_mode(SavedModeKey::CursorVisible),
            Mode::Dectem(Dectcem::Hide)
        );
        assert_eq!(
            reset_mode(SavedModeKey::SavedCursor),
            Mode::SaveCursor1048(SaveCursor1048::Restore)
        );
    }

    #[test]
    fn unsaved_key_restores_to_reset_value() {
        let slot = SavedModes::default();
        assert_eq!(
            slot.mode_to_restore(SavedModeKey::AutoWrap),
            reset_mode(SavedModeKey::AutoWrap)
        );
    }

    #[test]
    fn stored_value_wins_and_is_replaced_by_a_later_save() {
        let mut slot = SavedModes::default();
        slot.store(SavedModeKey::CursorVisible, Mode::Dectem(Dectcem::Show));
        assert_eq!(
            slot.mode_to_restore(SavedModeKey::CursorVisible),
            Mode::Dectem(Dectcem::Show)
        );
        slot.store(SavedModeKey::CursorVisible, Mode::Dectem(Dectcem::Hide));
        assert_eq!(
            slot.mode_to_restore(SavedModeKey::CursorVisible),
            Mode::Dectem(Dectcem::Hide)
        );
    }
}
