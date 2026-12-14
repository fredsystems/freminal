// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Cursor positioning and visual style operations for [`TerminalHandler`].
//!
//! Contains all cursor movement, save/restore, position reporting, and
//! cursor visual style (blink/shape) handler methods.

use conv2::ValueFrom;
use freminal_common::{
    buffer_states::{
        charset::CharsetState,
        format_tag::FormatTag,
        modes::{
            decanm::Decanm, declrmm::Declrmm, decom::Decom, dectcem::Dectcem, xtcblink::XtCBlink,
        },
        terminal_output::CursorReportForm,
    },
    cursor::CursorVisualStyle,
};

use super::TerminalHandler;

/// The handler-owned half of a DECSC save: the state xterm's `CursorSave2`
/// records that the buffer does not own.
///
/// The buffer's own `SavedCursor` holds the position and DECOM. The charset
/// state covers the G0-G3 designators, GL, GR and a pending single shift,
/// which the VT420 and VT520 manuals have DECSC save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SavedDecscState {
    /// The character-set state at the time of the save.
    pub(super) charset: CharsetState,
    /// The SGR rendition (colours, weight, decorations, blink) at the time of
    /// the save. Its `url` (an open OSC 8 hyperlink) is ignored on restore.
    pub(super) format: FormatTag,
}

impl TerminalHandler {
    /// Handle cursor position (CUP, HVP).
    ///
    /// `x` and `y` are 1-indexed (from the parser).  `None` means "leave this
    /// axis unchanged" (e.g. CHA supplies only `x`).
    ///
    /// **VT52 out-of-bounds row rule** — When the terminal is in VT52
    /// compatibility mode (`Decanm::Vt52`) and the supplied row index exceeds
    /// the screen height, the row coordinate is silently ignored and only the
    /// column is updated.  This matches the behaviour documented in the vttest
    /// source (`vt52.c`, lines 94-107): `vt52cup(max_lines+3, i-1)` is used
    /// deliberately to update only the column.
    pub fn handle_cursor_pos(&mut self, x: Option<usize>, y: Option<usize>) {
        // In VT52 mode, out-of-bounds coordinates are ignored (the axis is
        // left unchanged) rather than clamped.  This matches VT100-emulating-
        // VT52 behaviour and is relied upon by vttest's box-drawing test.
        let (x_zero, y_zero) = if self.vt52_mode == Decanm::Vt52 {
            let x_z = x.and_then(|col_1indexed| {
                if col_1indexed > self.buffer.terminal_width() {
                    None // out-of-bounds — ignore column, keep current position
                } else {
                    Some(col_1indexed.saturating_sub(1))
                }
            });
            let y_z = y.and_then(|row_1indexed| {
                if row_1indexed > self.buffer.terminal_height() {
                    None // out-of-bounds — ignore row, keep current position
                } else {
                    Some(row_1indexed.saturating_sub(1))
                }
            });
            (x_z, y_z)
        } else {
            (
                x.map(|v| v.saturating_sub(1)),
                y.map(|v| v.saturating_sub(1)),
            )
        };

        self.buffer.set_cursor_pos(x_zero, y_zero);
    }

    /// Move the cursor by `(dx, dy)` cells relative to its current position.
    pub fn handle_cursor_relative(&mut self, dx: i32, dy: i32) {
        self.buffer.move_cursor_relative(dx, dy);
    }

    /// Handle CUU (Cursor Up) — move cursor up `n` rows.
    pub fn handle_cursor_up(&mut self, n: usize) {
        let dy = i32::value_from(n).unwrap_or(i32::MAX);
        self.buffer.move_cursor_relative(0, -dy);
    }

    /// Handle CUD (Cursor Down) — move cursor down `n` rows.
    pub fn handle_cursor_down(&mut self, n: usize) {
        let dy = i32::value_from(n).unwrap_or(i32::MAX);
        self.buffer.move_cursor_relative(0, dy);
    }

    /// Handle CUF (Cursor Forward) — move cursor forward `n` columns.
    pub fn handle_cursor_forward(&mut self, n: usize) {
        let dx = i32::value_from(n).unwrap_or(i32::MAX);
        self.buffer.move_cursor_relative(dx, 0);
    }

    /// Handle CUB (Cursor Backward) — move cursor backward `n` columns.
    ///
    /// The move is `Buffer::cursor_back` with the handler's `?45` and
    /// `?1045` state, the same routine backspace uses: it wraps to the row
    /// above when a reverse-wrap mode allows, and a cursor in the pending-wrap
    /// state moves from the last column. Without a reverse-wrap mode it stops
    /// at the left margin.
    pub fn handle_cursor_backward(&mut self, n: usize) {
        self.buffer
            .cursor_back(n, self.reverse_wrap, self.xt_rev_wrap2);
    }

    /// Handle DECSC — save the current cursor position, DECOM, SGR state, and character set.
    ///
    /// The save goes into the *active* screen's slot: the buffer keeps the
    /// position and DECOM, the handler keeps the character set and SGR
    /// rendition.
    pub fn handle_save_cursor(&mut self) {
        self.buffer.save_cursor();
        *self.saved_decsc.get_mut(self.buffer.kind()) = Some(SavedDecscState {
            charset: self.charset,
            format: self.current_format.clone(),
        });
    }

    /// Handle DECRC — restore the cursor position, DECOM, SGR state, and character set saved by the most recent DECSC.
    ///
    /// Reads the *active* screen's slot. With nothing saved on this screen the
    /// cursor goes home and the SGR rendition and character set reset to their
    /// defaults, as xterm and Ghostty do.
    pub fn handle_restore_cursor(&mut self) {
        self.buffer.restore_cursor();
        let (charset, format) = self
            .saved_decsc
            .get(self.buffer.kind())
            .as_ref()
            .map_or_else(
                || (CharsetState::default(), FormatTag::default()),
                |saved| (saved.charset, saved.format.clone()),
            );
        // An open OSC 8 hyperlink is not part of the DECSC state: xterm saves
        // no hyperlink, kitty keeps the active hyperlink on the screen rather
        // than the cursor, and Ghostty's saved cursor has none. DECRC
        // therefore keeps whatever hyperlink is live now.
        let format = FormatTag {
            url: self.current_format.url.clone(),
            ..format
        };
        self.charset = charset;
        self.current_format = format.clone();
        self.buffer.set_format(format);
    }

    /// Handle CPR and DECXCPR — Cursor Position Report.
    /// Responds with `CSI <row> ; <col> R` (1-indexed) for CPR, and with
    /// `CSI ? <row> ; <col> ; 1 R` for DECXCPR: the private introducer, then the
    /// page number, which is always 1 because freminal has one page. xterm sends
    /// the page parameter at VT420 level and above (`charproc.c`, the `6` case
    /// of the DSR handling); freminal answers as a VT525.
    ///
    /// Per DEC VT510: when DECOM is enabled, the reported row is relative to the
    /// scroll region top margin, and, with DECLRMM (`?69`) also on, the reported
    /// column is relative to the left margin (xterm `charproc.c`, the `6` case of
    /// the DSR handling).  When DECOM is disabled, both are relative to the
    /// screen origin.
    pub fn handle_cursor_report(&mut self, form: CursorReportForm) {
        let screen_pos = self.buffer.cursor_screen_pos();
        let origin = self.buffer.is_decom_enabled() == Decom::OriginMode;
        let x = if origin && self.buffer.is_declrmm_enabled() == Declrmm::Enabled {
            let (left_margin, _) = self.buffer.left_right_margins();
            screen_pos.x.saturating_sub(left_margin) + 1
        } else {
            screen_pos.x + 1
        };
        let y = if origin {
            let (region_top, _) = self.buffer.scroll_region();
            screen_pos.y.saturating_sub(region_top) + 1
        } else {
            screen_pos.y + 1
        };
        let body = match form {
            CursorReportForm::Cpr => format!("{y};{x}R"),
            CursorReportForm::Decxcpr => format!("?{y};{x};1R"),
        };
        self.write_csi_response(&body);
    }

    /// Return `true` when the cursor should be painted.
    #[must_use]
    pub const fn show_cursor(&self) -> bool {
        matches!(self.show_cursor, Dectcem::Show)
    }

    /// Return the current cursor shape / blink style.
    #[must_use]
    pub fn cursor_visual_style(&self) -> CursorVisualStyle {
        self.cursor_visual_style.clone()
    }

    /// Apply an `XtCBlink` blink-mode change to the current `cursor_visual_style`.
    ///
    /// Flips between the blinking and steady variants of whichever shape is active,
    /// matching the behaviour of the old buffer's `set_mode` handler.
    pub(super) fn apply_xtcblink(&mut self, blink: &XtCBlink) {
        match blink {
            XtCBlink::Blinking => {
                self.cursor_visual_style = match self.cursor_visual_style {
                    CursorVisualStyle::BlockCursorSteady => CursorVisualStyle::BlockCursorBlink,
                    CursorVisualStyle::UnderlineCursorSteady => {
                        CursorVisualStyle::UnderlineCursorBlink
                    }
                    CursorVisualStyle::VerticalLineCursorSteady => {
                        CursorVisualStyle::VerticalLineCursorBlink
                    }
                    // Already blinking — leave unchanged.
                    ref other => other.clone(),
                };
            }
            XtCBlink::Steady => {
                self.cursor_visual_style = match self.cursor_visual_style {
                    CursorVisualStyle::BlockCursorBlink => CursorVisualStyle::BlockCursorSteady,
                    CursorVisualStyle::UnderlineCursorBlink => {
                        CursorVisualStyle::UnderlineCursorSteady
                    }
                    CursorVisualStyle::VerticalLineCursorBlink => {
                        CursorVisualStyle::VerticalLineCursorSteady
                    }
                    // Already steady — leave unchanged.
                    ref other => other.clone(),
                };
            }
            // Query is handled at the Mode dispatch level, not here.
            XtCBlink::Query => {}
        }
    }
}
