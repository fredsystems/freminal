// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The modes VT52 mode takes away, and giving them back.
//!
//! A VT52 has no autowrap, no reverse wrap, no margins and no origin mode.
//! xterm's `srm_DECANM` (`charproc.c`) copies its mode flags aside when DECANM
//! is reset from ANSI mode and clears them; `CASE_VT52_FINISH` (`ESC <`) puts
//! them back. [`Vt52SavedModes`] is that copy, for the five of those flags
//! freminal models: autowrap (`?7`), reverse wrap (`?45`), extended reverse
//! wrap (`?1045`), left/right margin mode (`?69`) and origin mode (`?6`).
//!
//! xterm's `srm_DECANM` clears *all* of `xw->flags` on entry, which also
//! includes IRM, LNM, DECSCNM and the current SGR attributes. freminal saves
//! and clears only the five modes above and leaves everything else alone.
//!
//! Neither direction moves the cursor. The left/right margin values survive
//! the round trip when DECLRMM was on at entry: xterm ignores them while the
//! flag is clear and they apply again once it is restored. With DECLRMM off at
//! entry the margins were already full width, so those are what come back. The
//! charset save lives alongside, in `TerminalHandler::vt52_saved_charset`.

use freminal_common::buffer_states::modes::{
    decawm::Decawm, declrmm::Declrmm, decom::Decom, reverse_wrap_around::ReverseWrapAround,
    xt_rev_wrap2::XtRevWrap2,
};

use super::TerminalHandler;

/// The ANSI-mode values of the modes VT52 mode clears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Vt52SavedModes {
    autowrap: Decawm,
    reverse_wrap: ReverseWrapAround,
    extended_reverse_wrap: XtRevWrap2,
    declrmm: Declrmm,
    /// The 0-based inclusive left margin at entry. With DECLRMM off at entry
    /// this is column 0, because turning DECLRMM off resets the margins.
    left_margin: usize,
    /// The 0-based inclusive right margin at entry. With DECLRMM off at entry
    /// this is the last column, because turning DECLRMM off resets the margins.
    right_margin: usize,
    origin: Decom,
}

impl TerminalHandler {
    /// Save the modes VT52 mode clears into `vt52_saved_modes`, then clear
    /// them, leaving the cursor where it is.
    ///
    /// The caller enters only from ANSI mode, so a held save is never
    /// overwritten with the cleared values.
    pub(super) fn save_and_clear_modes_for_vt52(&mut self) {
        let (left_margin, right_margin) = self.buffer.left_right_margins();
        self.vt52_saved_modes = Some(Vt52SavedModes {
            autowrap: self.buffer.is_wrap_enabled(),
            reverse_wrap: self.reverse_wrap,
            extended_reverse_wrap: self.xt_rev_wrap2,
            declrmm: self.buffer.is_declrmm_enabled(),
            left_margin,
            right_margin,
            origin: self.buffer.is_decom_enabled(),
        });

        self.buffer.set_wrap(Decawm::NoAutoWrap);
        self.reverse_wrap = ReverseWrapAround::DontWrap;
        self.xt_rev_wrap2 = XtRevWrap2::Disabled;
        // Disabling DECLRMM resets the margins to full width, so no reader of
        // the margin columns sees stale values while VT52 mode is on.
        self.buffer.set_declrmm(Declrmm::Disabled);
        self.buffer.set_decom_without_homing(Decom::NormalCursor);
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
        self.buffer
            .restore_left_right_margins(saved.left_margin, saved.right_margin);
        self.buffer.set_decom_without_homing(saved.origin);
    }
}
