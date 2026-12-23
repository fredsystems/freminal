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
//! What a mode that was never saved restores to depends on the form. The list
//! form (`CSI ? Pm r`) applies the reset value, as xterm does: its slot starts
//! zeroed and nothing else writes it. The reset value is the mode as
//! `CSI ? Pm l` (or `CSI Pm l`) sets it, built from the same parser table, so
//! the two cannot drift. The bare form applies freminal's power-on default,
//! because kitty's saved set starts at its defaults (`empty_modes` in
//! `screen.c`: DECAWM, DECTCEM and DECARM on, the rest off) and the bare
//! restore copies the whole set back. The power-on default is read from a
//! freshly built handler and `TerminalModes`, not written out again here.
//!
//! RIS and DECSTR clear the entries for the bare-form modes
//! ([`SavedModeKey::SIDE_EFFECT_FREE`]), which puts the bare set back at its
//! defaults as kitty's `do_screen_reset` does (both hard and soft reset run
//! it). Entries for every other key survive both resets, as xterm's
//! `ReallyReset` never touches `save_modes[]`. kitty shares one saved set
//! between the forms, so a list-form save of a key in the bare set is cleared
//! by RIS and DECSTR too.

use std::collections::HashMap;
use std::sync::LazyLock;

use freminal_common::buffer_states::{
    mode::{Mode, SetMode, TerminalModes},
    modes::{
        allow_column_mode_switch::AllowColumnModeSwitch, deccolm::Deccolm, decnkm::Decnkm,
        keypad::KeypadMode, xtcblink::XtCBlink, xtextscrn::AltScreen47,
    },
    xtsave::{SavedModeKey, XtModeSelection},
};
use freminal_common::cursor::CursorVisualStyle;

use freminal_buffer::buffer::ColumnRestore;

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

    /// The mode a restore of `key` applies: the saved value, or when nothing
    /// was saved the power-on default (bare form) or the reset value (list
    /// form).
    fn mode_to_restore(&self, key: SavedModeKey, selection: &XtModeSelection) -> Mode {
        self.values.get(&key).cloned().unwrap_or_else(|| {
            match selection {
                XtModeSelection::SideEffectFree => power_on_mode(key),
                XtModeSelection::Listed(_) => None,
            }
            .unwrap_or_else(|| reset_mode(key))
        })
    }

    /// Forget the entries for the bare-form modes, which returns that set to
    /// its defaults, as kitty's `do_screen_reset` does for hard and soft reset
    /// alike. Entries for other keys stay, as xterm's `ReallyReset` never
    /// touches `save_modes[]`. kitty shares one saved set between the forms,
    /// so a list-form save of a bare-form mode is cleared too.
    pub(crate) fn clear_side_effect_free(&mut self) {
        for key in SavedModeKey::SIDE_EFFECT_FREE {
            self.values.remove(&key);
        }
    }
}

/// The bare-form modes as a freshly built terminal holds them, each as the
/// [`Mode`] that sets it.
static POWER_ON_MODES: LazyLock<HashMap<SavedModeKey, Mode>> = LazyLock::new(|| {
    let handler = TerminalHandler::new(
        usize::from(freminal_common::terminal_size::DEFAULT_WIDTH),
        usize::from(freminal_common::terminal_size::DEFAULT_HEIGHT),
    );
    let modes = TerminalModes::default();
    SavedModeKey::SIDE_EFFECT_FREE
        .into_iter()
        .filter_map(|key| handler.mode_to_save(key, &modes).map(|mode| (key, mode)))
        .collect()
});

/// The power-on default of a bare-form `key`; `None` for any other key.
fn power_on_mode(key: SavedModeKey) -> Option<Mode> {
    POWER_ON_MODES.get(&key).cloned()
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
        SavedModeKey::PasteEvents => b"?5522",
        SavedModeKey::InBandResize => b"?2048",
        SavedModeKey::LineFeed => b"20",
        SavedModeKey::Insert => b"4",
        SavedModeKey::AutoRepeat => b"?8",
    };
    Mode::terminal_mode_from_params(code, SetMode::DecRst)
}

impl TerminalHandler {
    /// Remember `mode` as the saved value of `key`.
    pub(crate) fn store_saved_mode(&mut self, key: SavedModeKey, mode: Mode) {
        self.saved_modes.store(key, mode);
    }

    /// The mode a restore of `key` under `selection` applies.
    pub(crate) fn mode_to_restore(&self, key: SavedModeKey, selection: &XtModeSelection) -> Mode {
        self.saved_modes.mode_to_restore(key, selection)
    }

    /// Apply a restored `?3` (XTRESTORE) the way xterm's `restoremodes` does,
    /// which is not a DECCOLM: with `?40` set it clears the screen, homes the
    /// cursor and resizes only when the saved width differs from the current
    /// one. The margins, line sizes, DECLRMM and DECOM are left alone unless
    /// the width changes, and then the margins and DECOM are reset. A width
    /// change rebuilds the rows in the reflow, which loses the line sizes. See
    /// [`freminal_buffer::buffer::Buffer::restore_column_mode`].
    ///
    /// `pre_deccolm_width` follows the DECCOLM arms: a restored 132 records the
    /// current width if none is recorded yet, and a restored 80 takes the
    /// recorded width (80 when there is none), so a later `?3l` or a reset
    /// returns to the same place as after a typed `?3h` / `?3l`.
    pub(crate) fn restore_column_mode(&mut self, mode: &Deccolm) {
        if self.allow_column_mode_switch != AllowColumnModeSwitch::AllowColumnModeSwitch {
            return;
        }
        let width = match mode {
            Deccolm::Column132 => {
                if self.pre_deccolm_width.is_none() {
                    self.pre_deccolm_width = Some(self.buffer.terminal_width());
                }
                132
            }
            Deccolm::Column80 => self.pre_deccolm_width.take().unwrap_or(80),
            Deccolm::Query => return,
        };
        if self.buffer.restore_column_mode(width) == ColumnRestore::Resized {
            self.refit_multi_cursor();
            self.record_reflow_remap();
            self.send_pty_resize(width);
        }
    }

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
            SavedModeKey::PasteEvents => Mode::PasteEvents(self.paste_events),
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
    fn unsaved_key_restores_to_reset_value_in_the_list_form() {
        let slot = SavedModes::default();
        let list = XtModeSelection::Listed(vec![SavedModeKey::AutoWrap]);
        assert_eq!(
            slot.mode_to_restore(SavedModeKey::AutoWrap, &list),
            reset_mode(SavedModeKey::AutoWrap)
        );
    }

    #[test]
    fn unsaved_key_restores_to_the_power_on_default_in_the_bare_form() {
        let slot = SavedModes::default();
        assert_eq!(
            slot.mode_to_restore(SavedModeKey::AutoWrap, &XtModeSelection::SideEffectFree),
            Mode::Decawm(Decawm::AutoWrap)
        );
    }

    #[test]
    fn stored_value_wins_and_is_replaced_by_a_later_save() {
        let mut slot = SavedModes::default();
        let bare = XtModeSelection::SideEffectFree;
        slot.store(SavedModeKey::CursorVisible, Mode::Dectem(Dectcem::Hide));
        assert_eq!(
            slot.mode_to_restore(SavedModeKey::CursorVisible, &bare),
            Mode::Dectem(Dectcem::Hide)
        );
        slot.store(SavedModeKey::CursorVisible, Mode::Dectem(Dectcem::Show));
        assert_eq!(
            slot.mode_to_restore(SavedModeKey::CursorVisible, &bare),
            Mode::Dectem(Dectcem::Show)
        );
    }

    /// The bare set's power-on defaults match kitty's `empty_modes`: DECAWM,
    /// DECTCEM and DECARM on, the other ten off or at their default.
    #[test]
    fn power_on_defaults_match_kittys_empty_modes() {
        let on = [
            SavedModeKey::AutoWrap,
            SavedModeKey::CursorVisible,
            SavedModeKey::AutoRepeat,
        ];
        for key in SavedModeKey::SIDE_EFFECT_FREE {
            let default = power_on_mode(key).expect("every bare-set key has a default");
            let expected = if on.contains(&key) {
                // The mode as its set form (`CSI ? Pm h`) builds it.
                set_mode(key)
            } else {
                reset_mode(key)
            };
            assert_eq!(default, expected, "{key:?}");
        }
        assert_eq!(power_on_mode(SavedModeKey::Origin), None);
    }

    /// `key` as `CSI ? Pm h` (or `CSI Pm h`) sets it.
    fn set_mode(key: SavedModeKey) -> Mode {
        let code: &[u8] = match key {
            SavedModeKey::AutoWrap => b"?7",
            SavedModeKey::CursorVisible => b"?25",
            SavedModeKey::AutoRepeat => b"?8",
            other => panic!("{other:?} is not on by default"),
        };
        Mode::terminal_mode_from_params(code, SetMode::DecSet)
    }

    #[test]
    fn clearing_the_bare_set_leaves_other_keys() {
        let mut slot = SavedModes::default();
        slot.store(SavedModeKey::CursorVisible, Mode::Dectem(Dectcem::Hide));
        let origin_on = Mode::terminal_mode_from_params(b"?6", SetMode::DecSet);
        slot.store(SavedModeKey::Origin, origin_on.clone());
        slot.clear_side_effect_free();
        assert_eq!(
            slot.mode_to_restore(
                SavedModeKey::CursorVisible,
                &XtModeSelection::SideEffectFree
            ),
            Mode::Dectem(Dectcem::Show)
        );
        assert_eq!(
            slot.mode_to_restore(
                SavedModeKey::Origin,
                &XtModeSelection::Listed(vec![SavedModeKey::Origin])
            ),
            origin_on
        );
    }
}
