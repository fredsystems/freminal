// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The modes VT52 mode takes away, and giving them back.
//!
//! A VT52 has no autowrap, no reverse wrap, no margins and no origin mode.
//! xterm's `srm_DECANM` (`charproc.c`) copies its mode flags aside when DECANM
//! is reset from ANSI mode and clears them; `CASE_VT52_FINISH` (`ESC <`) puts
//! them back. [`Vt52SavedModes`] is that copy, for the flags freminal models
//! in the handler: autowrap (`?7`), reverse wrap (`?45`), extended reverse
//! wrap (`?1045`), left/right margin mode (`?69`), origin mode (`?6`), insert
//! mode (IRM), line feed mode (LNM) and the current SGR rendition. The
//! input-encoding copy of LNM lives in `TerminalState`, which saves it
//! alongside this.
//!
//! Reverse video (DECSCNM) is deliberately left alone. xterm clears its
//! reverse-video bit on entry but does not redraw, so what the user sees stays
//! reversed, and the bit comes back on `ESC <`. Freminal leaves reverse video
//! as it is to match what xterm shows.
//!
//! The rendition in force is the default while in VT52 mode and the saved one
//! comes back on exit. The OSC 8 hyperlink is not part of it (xterm keeps it
//! outside the flags), so it is left as it is in both directions.
//!
//! Neither direction moves the cursor. The left/right margin values survive
//! the round trip when DECLRMM was on at entry: xterm ignores them while the
//! flag is clear and they apply again once it is restored. A pair that spanned
//! the whole width at entry is remembered as full width rather than as
//! columns, so a resize made while in VT52 mode leaves it spanning the new
//! width; a narrower pair that still fits comes back as it was, and one that no
//! longer fits falls back to full width. With DECLRMM off at entry the margins
//! were already full width, so those are what come back. The charset save lives
//! alongside, in `TerminalHandler::vt52_saved_charset`.

use freminal_common::buffer_states::{
    format_tag::FormatTag,
    modes::{
        decawm::Decawm, declrmm::Declrmm, decom::Decom, irm::Irm, lnm::Lnm,
        reverse_wrap_around::ReverseWrapAround, xt_rev_wrap2::XtRevWrap2,
    },
};

use super::TerminalHandler;

/// The left/right margins in force when VT52 mode was entered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SavedMargins {
    /// The margins spanned the whole width, which is always so with DECLRMM
    /// off because turning it off resets them. Restored as full width against
    /// the width at restore time, so a resize in between is followed.
    FullWidth,
    /// A narrower pair, as 0-based inclusive columns.
    Region { left: usize, right: usize },
}

/// The ANSI-mode values of the modes VT52 mode clears.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Vt52SavedModes {
    autowrap: Decawm,
    reverse_wrap: ReverseWrapAround,
    extended_reverse_wrap: XtRevWrap2,
    declrmm: Declrmm,
    /// The left/right margins at entry.
    margins: SavedMargins,
    origin: Decom,
    insert_mode: Irm,
    line_feed_mode: Lnm,
    /// The SGR rendition in force at entry.
    format: FormatTag,
}

impl TerminalHandler {
    /// Save the modes VT52 mode clears into `vt52_saved_modes`, then clear
    /// them, leaving the cursor where it is.
    ///
    /// The caller enters only from ANSI mode, so a held save is never
    /// overwritten with the cleared values.
    pub(super) fn save_and_clear_modes_for_vt52(&mut self) {
        let (left, right) = self.buffer.left_right_margins();
        let margins = if left == 0 && right.saturating_add(1) == self.buffer.terminal_width() {
            SavedMargins::FullWidth
        } else {
            SavedMargins::Region { left, right }
        };
        self.vt52_saved_modes = Some(Vt52SavedModes {
            autowrap: self.buffer.is_wrap_enabled(),
            reverse_wrap: self.reverse_wrap,
            extended_reverse_wrap: self.xt_rev_wrap2,
            declrmm: self.buffer.is_declrmm_enabled(),
            margins,
            origin: self.buffer.is_decom_enabled(),
            insert_mode: self.insert_mode,
            line_feed_mode: self.buffer.is_lnm_enabled(),
            format: self.current_format.clone(),
        });

        self.buffer.set_wrap(Decawm::NoAutoWrap);
        self.reverse_wrap = ReverseWrapAround::DontWrap;
        self.xt_rev_wrap2 = XtRevWrap2::Disabled;
        // Disabling DECLRMM resets the margins to full width, so no reader of
        // the margin columns sees stale values while VT52 mode is on.
        self.buffer.set_declrmm(Declrmm::Disabled);
        self.buffer.set_decom_without_homing(Decom::NormalCursor);
        self.insert_mode = Irm::Replace;
        self.buffer.set_lnm(Lnm::LineFeed);
        let mut cleared = FormatTag::default();
        cleared.url.clone_from(&self.current_format.url);
        self.set_format(cleared);
    }

    /// Put back the modes [`Self::save_and_clear_modes_for_vt52`] saved, if
    /// any, leaving the cursor where it is.
    pub(super) fn restore_modes_after_vt52(&mut self) {
        let Some(saved) = self.vt52_saved_modes.take() else {
            return;
        };

        self.buffer.set_wrap(saved.autowrap);
        self.reverse_wrap = saved.reverse_wrap;
        self.xt_rev_wrap2 = saved.extended_reverse_wrap;
        self.buffer.set_declrmm(saved.declrmm);
        match saved.margins {
            SavedMargins::FullWidth => self.buffer.reset_scroll_region_left_right(),
            SavedMargins::Region { left, right } => {
                self.buffer.restore_left_right_margins(left, right);
            }
        }
        self.buffer.set_decom_without_homing(saved.origin);
        self.insert_mode = saved.insert_mode;
        self.buffer.set_lnm(saved.line_feed_mode);
        let mut format = saved.format;
        format.url.clone_from(&self.current_format.url);
        self.set_format(format);
    }
}
