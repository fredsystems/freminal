// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Terminal report and query response methods for [`TerminalHandler`].
//!
//! Contains DA1/DA2/DA3, DECREQTPARM, DSR, color theme report, and
//! device name/version responses.

use freminal_common::buffer_states::modes::decanm::Decanm;
use freminal_common::buffer_states::sixel::{MAX_PALETTE, MAX_SIXEL_DIMENSION, MAX_SIXEL_PIXELS};
use freminal_common::buffer_states::terminal_output::{DecStatusQuery, DeviceStatusForm};
use freminal_common::buffer_states::xtsmgraphics::{
    GraphicsAttributeAction, GraphicsAttributeItem,
};

use super::TerminalHandler;
use super::scroll_ops::CellSizeKnowledge;

/// XTSMGRAPHICS status: success.
const XTSMGRAPHICS_OK: u8 = 0;
/// XTSMGRAPHICS status: error in `Pi`.
const XTSMGRAPHICS_BAD_ITEM: u8 = 1;
/// XTSMGRAPHICS status: error in `Pa`.
const XTSMGRAPHICS_BAD_ACTION: u8 = 2;
/// XTSMGRAPHICS status: failure.
const XTSMGRAPHICS_FAILURE: u8 = 3;

/// The largest sixel geometry, per axis, that is safe to advertise.
///
/// The decoder caps each axis at [`MAX_SIXEL_DIMENSION`] and the total at
/// [`MAX_SIXEL_PIXELS`], so a client that sizes an image to the reported
/// maximum on both axes must not exceed either. The largest square that
/// satisfies both is the answer.
const MAX_SIXEL_GEOMETRY: usize = {
    let side = MAX_SIXEL_PIXELS.isqrt();
    if side < MAX_SIXEL_DIMENSION {
        side
    } else {
        MAX_SIXEL_DIMENSION
    }
};

impl TerminalHandler {
    /// Handle DA2 — Secondary Device Attributes (`CSI > Ps c`).
    ///
    /// Responds with `ESC [ > 65 ; 0 ; 0 c` (VT525, firmware 0, ROM 0) to
    /// `Ps` 0 (an omitted `Ps` is 0). Any other `Ps` gets no reply, as in
    /// xterm's `CASE_DA2`, which answers only `GetParam(0) <= 0`.
    pub fn handle_secondary_device_attributes(&mut self, param: usize) {
        if param != 0 {
            tracing::debug!("DA2 query with a non-zero parameter ignored");
            return;
        }
        tracing::debug!("DA2 query received");
        self.write_csi_response(">65;0;0c");
    }

    /// Handle DA3 — Tertiary Device Attributes.
    /// Responds with `DCS ! | 00000000 ST`.
    /// This identifies Freminal with a fixed 8-digit hexadecimal unit ID.
    pub fn handle_tertiary_device_attributes(&mut self) {
        self.write_dcs_response("!|00000000");
    }

    /// Handle DECREQTPARM — Request Terminal Parameters.
    ///
    /// Sends `CSI <code> ; 1 ; 1 ; 120 ; 120 ; 1 ; 0 x` where `<code>` is
    /// `2` for Ps=0 and `3` for Ps=1. Values chosen to represent:
    /// - Parity: 1 (NONE)
    /// - Bits: 1 (8-bit)
    /// - Transmit speed: 120 (38400 baud)
    /// - Receive speed: 120 (38400 baud)
    /// - Clock multiplier: 1
    /// - Flags: 0
    pub fn handle_request_terminal_parameters(&mut self, ps: u8) {
        // DECREQTPARM only defines Ps=0 and Ps=1.  The parser should have
        // already validated this, but we defend against unexpected values.
        let code = match ps {
            0 => 2u8,
            1 => 3u8,
            _ => return,
        };
        self.write_csi_response(&format!("{code};1;1;120;120;1;0x"));
    }

    /// Handle `RequestDeviceNameAndVersion` — respond with Freminal's name and version.
    ///
    /// Responds with `DCS >|XTerm(Freminal <version>) ST` (7-bit) or the 8-bit
    /// equivalent when S8C1T is active.
    ///
    /// The `XTerm(` prefix is intentional: tmux's XDA handler
    /// (`tty_keys_extended_device_attributes` in `tty-keys.c`) matches the
    /// payload against a small set of known prefixes to decide which terminal
    /// feature sets to enable.  Without a recognised prefix tmux skips
    /// `extkeys`, which means `modifyOtherKeys` (`\033[>4;2m`) is never sent
    /// to Freminal and extended key sequences are not forwarded to programs
    /// running inside tmux.  Prefixing with `XTerm(` causes tmux to apply the
    /// `XTerm` feature set (which includes `extkeys`), fixing the issue.
    pub fn handle_device_name_and_version(&mut self) {
        let version = env!("CARGO_PKG_VERSION");
        self.write_dcs_response(&format!(">|XTerm(Freminal {version})"));
    }

    /// Handle XTSMGRAPHICS (`CSI ? Pi ; Pa ; Pv S`).
    ///
    /// Replies `CSI ? Pi ; Ps [; Pv ...] S` following xterm built with sixel
    /// but without `ReGIS` (`charproc.c`, `CASE_GRAPHICS_ATTRIBUTES`; xterm
    /// `ctlseqs.txt`). The status `Ps` is 0 (success), 1 (error in `Pi`), 2
    /// (error in `Pa`) or 3 (failure); the value fields are present only on
    /// success.
    ///
    /// - `Pi=1` (colour registers): read, reset and read-maximum answer
    ///   [`MAX_PALETTE`], because the register count is fixed; set answers 3.
    /// - `Pi=2` (sixel geometry): read answers the text-area pixel size
    ///   (grid size times cell pixel size) clamped to the decoder maximum, or
    ///   3 (failure) while the cell size is still unknown; read-maximum
    ///   answers that maximum; reset and set answer 3.
    /// - `Pi=3` (`ReGIS`) answers 1 (error in `Pi`), as xterm does when built
    ///   without `ReGIS`: the item does not exist (`OPT_REGIS_GRAPHICS` compiled
    ///   out falls to the `default:` arm).
    pub fn handle_graphics_attribute_request(
        &mut self,
        item: GraphicsAttributeItem,
        action: GraphicsAttributeAction,
    ) {
        use GraphicsAttributeAction as Action;

        let pi = item.code();
        let reply = match item {
            GraphicsAttributeItem::ColorRegisters => match action {
                Action::Read | Action::Reset | Action::ReadMaximum => {
                    format!("?{pi};{XTSMGRAPHICS_OK};{MAX_PALETTE}S")
                }
                Action::Set => format!("?{pi};{XTSMGRAPHICS_FAILURE}S"),
                Action::Unknown(_) => format!("?{pi};{XTSMGRAPHICS_BAD_ACTION}S"),
            },
            GraphicsAttributeItem::SixelGeometry => match action {
                // Before a resize carries a real cell size there is no pixel
                // size to report, so the read fails rather than advertising a
                // placeholder geometry.
                Action::Read => match self.cell_size_knowledge {
                    CellSizeKnowledge::Unknown => format!("?{pi};{XTSMGRAPHICS_FAILURE}S"),
                    CellSizeKnowledge::Reported => {
                        let (cols, rows) = self.win_size();
                        let (px_w, px_h) = self.grid_pixel_size(cols, rows);
                        let width = px_w.min(MAX_SIXEL_GEOMETRY);
                        let height = px_h.min(MAX_SIXEL_GEOMETRY);
                        format!("?{pi};{XTSMGRAPHICS_OK};{width};{height}S")
                    }
                },
                Action::ReadMaximum => {
                    format!("?{pi};{XTSMGRAPHICS_OK};{MAX_SIXEL_GEOMETRY};{MAX_SIXEL_GEOMETRY}S")
                }
                Action::Reset | Action::Set => format!("?{pi};{XTSMGRAPHICS_FAILURE}S"),
                Action::Unknown(_) => format!("?{pi};{XTSMGRAPHICS_BAD_ACTION}S"),
            },
            GraphicsAttributeItem::ReGisGeometry | GraphicsAttributeItem::Unknown(_) => {
                format!("?{pi};{XTSMGRAPHICS_BAD_ITEM}S")
            }
        };
        self.write_csi_response(&reply);
    }

    /// Handle DSR — Device Status Report (Ps=5).
    ///
    /// Responds with `CSI 0 n` (device OK) to the ANSI request and with
    /// `CSI ? 0 n` to the DEC private one, as xterm does (`charproc.c`,
    /// `CASE_DSR`; DEC STD 070 DECDSR).
    pub fn handle_device_status_report(&mut self, form: DeviceStatusForm) {
        match form {
            DeviceStatusForm::Ansi => self.write_csi_response("0n"),
            DeviceStatusForm::DecPrivate => self.write_csi_response("?0n"),
        }
    }

    /// Handle a DEC private status request (`CSI ? Ps n`, DECDSR).
    ///
    /// The values are xterm's (`charproc.c`, `CASE_DSR`, except where
    /// noted) at VT420 level and above, which freminal's DA1 claims, with the
    /// truthful answer for a terminal that has no printer, no DEC locator, no
    /// macro storage and no second session (VT510 Programmer Reference,
    /// DECDSR):
    ///
    /// - printer: `CSI ? 13 n` (no printer);
    /// - user-defined keys: `CSI ? 21 n` (locked). freminal does not implement
    ///   DECUDK, so the keys cannot be defined. xterm answers `CSI ? 20 n`
    ///   (unlocked) because it implements them; this difference is deliberate;
    /// - keyboard: `CSI ? 27 ; 1 ; 0 ; 0 n` (North American, ready, LK201); this
    ///   is xterm's fixed answer, not something freminal knows about the
    ///   keyboard layout or state;
    /// - locator status: `CSI ? 53 n` (no locator);
    /// - locator type: `CSI ? 57 ; 0 n` (unknown);
    /// - macro space (DECMSR): `CSI 0000 * {`, with no `?` introducer;
    /// - memory checksum (DECCKSR): `DCS Pid ! ~ 0000 ST`, echoing the request
    ///   id; the checksum is zero because no macros are stored;
    /// - data integrity: `CSI ? 70 n` (no errors);
    /// - multiple sessions: `CSI ? 83 n` (not configured).
    pub fn handle_dec_status_report(&mut self, query: DecStatusQuery) {
        // No macro storage, so the macro space and the checksum are both zero.
        const NO_MACRO_STORAGE: u16 = 0;

        match query {
            DecStatusQuery::Printer => self.write_csi_response("?13n"),
            DecStatusQuery::UserDefinedKeys => self.write_csi_response("?21n"),
            DecStatusQuery::Keyboard => self.write_csi_response("?27;1;0;0n"),
            DecStatusQuery::LocatorStatus => self.write_csi_response("?53n"),
            DecStatusQuery::LocatorType => self.write_csi_response("?57;0n"),
            DecStatusQuery::MacroSpace => {
                self.write_csi_response(&format!("{NO_MACRO_STORAGE:04X}*{{"));
            }
            DecStatusQuery::MemoryChecksum { pid } => {
                self.write_dcs_response(&format!("{pid}!~{NO_MACRO_STORAGE:04X}"));
            }
            DecStatusQuery::DataIntegrity => self.write_csi_response("?70n"),
            DecStatusQuery::MultiSession => self.write_csi_response("?83n"),
        }
    }

    /// Handle DA1 — Primary Device Attributes.
    ///
    /// Answers `?65;1;4;17;18;22c`: VT500-level (65) with 132 columns (1),
    /// sixel graphics (4), terminal state interrogation (17), windowing
    /// capability (18) and ANSI color (22). Printer port (2) and selective
    /// erase (6) are not claimed, as freminal implements neither.
    pub fn handle_request_device_attributes(&mut self) {
        tracing::debug!("DA1 query received");
        if self.vt52_mode == Decanm::Vt52 {
            // VT52 identify response: ESC / Z — not affected by S8C1T
            self.write_to_pty("\x1b/Z");
        } else {
            self.write_csi_response("?65;1;4;17;18;22c");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::MAX_SIXEL_GEOMETRY;
    use crate::terminal_handler::TerminalHandler;
    use freminal_common::buffer_states::modes::s8c1t::S8c1t;
    use freminal_common::buffer_states::terminal_output::{DecStatusQuery, DeviceStatusForm};
    use freminal_common::buffer_states::xtsmgraphics::{
        GraphicsAttributeAction, GraphicsAttributeItem,
    };
    use freminal_common::pty_write::PtyWrite;

    fn recv_pty_response(rx: &crossbeam_channel::Receiver<PtyWrite>) -> String {
        let Ok(PtyWrite::Write(bytes)) = rx.try_recv() else {
            panic!("expected PtyWrite::Write response");
        };
        String::from_utf8(bytes).expect("response should be valid UTF-8")
    }

    fn sixel_geometry_reply(
        handler: &mut TerminalHandler,
        rx: &crossbeam_channel::Receiver<PtyWrite>,
        action: GraphicsAttributeAction,
    ) -> String {
        handler.handle_graphics_attribute_request(GraphicsAttributeItem::SixelGeometry, action);
        recv_pty_response(rx)
    }

    #[test]
    fn sixel_geometry_read_fails_before_any_cell_size_is_known() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        assert_eq!(
            sixel_geometry_reply(&mut handler, &rx, GraphicsAttributeAction::Read),
            "\x1b[?2;3S"
        );
    }

    #[test]
    fn sixel_geometry_read_reports_the_text_area_after_a_resize() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.handle_resize(80, 24, 9, 17);

        // 80 columns x 9 px = 720; 24 rows x 17 px = 408.
        assert_eq!(
            sixel_geometry_reply(&mut handler, &rx, GraphicsAttributeAction::Read),
            "\x1b[?2;0;720;408S"
        );
    }

    #[test]
    fn sixel_geometry_read_maximum_is_unaffected_by_cell_size_knowledge() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        let expected = format!("\x1b[?2;0;{MAX_SIXEL_GEOMETRY};{MAX_SIXEL_GEOMETRY}S");

        assert_eq!(
            sixel_geometry_reply(&mut handler, &rx, GraphicsAttributeAction::ReadMaximum),
            expected
        );
        handler.handle_resize(80, 24, 9, 17);
        assert_eq!(
            sixel_geometry_reply(&mut handler, &rx, GraphicsAttributeAction::ReadMaximum),
            expected
        );
    }

    /// Regression guard: the XTVERSION / XTGETTCAP device-name
    /// response must keep the `>|XTerm(Freminal ...)` shape. The `XTerm(`
    /// prefix is load-bearing — tmux only enables `extkeys`
    /// (`modifyOtherKeys`) when it recognises the prefix
    /// (`tty_keys_extended_device_attributes`). Dropping it regresses
    /// extended-key forwarding inside tmux. The `Freminal` token is the
    /// freminal-identifying part of the payload.
    #[test]
    fn device_name_and_version_keeps_xterm_prefix_and_freminal_token() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        handler.handle_device_name_and_version();

        let response = recv_pty_response(&rx);
        let version = env!("CARGO_PKG_VERSION");
        // 7-bit DCS framing: ESC P {body} ESC \
        assert_eq!(
            response,
            format!("\x1bP>|XTerm(Freminal {version})\x1b\\"),
            "XTVERSION response must keep the tmux-compatible XTerm( prefix"
        );
    }

    fn dec_status_reply(handler: &mut TerminalHandler, query: DecStatusQuery) -> String {
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);
        handler.handle_dec_status_report(query);
        recv_pty_response(&rx)
    }

    #[test]
    fn device_status_report_frames_each_form() {
        let mut handler = TerminalHandler::new(80, 24);
        let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
        handler.set_write_tx(tx);

        handler.handle_device_status_report(DeviceStatusForm::Ansi);
        assert_eq!(recv_pty_response(&rx), "\x1b[0n");
        handler.handle_device_status_report(DeviceStatusForm::DecPrivate);
        assert_eq!(recv_pty_response(&rx), "\x1b[?0n");
    }

    #[test]
    fn udk_status_reports_locked_unlike_xterm() {
        // freminal has no DECUDK, so its keys are locked (`?21`); xterm answers
        // `?20` because it implements them.
        let mut handler = TerminalHandler::new(80, 24);
        assert_eq!(
            dec_status_reply(&mut handler, DecStatusQuery::UserDefinedKeys),
            "\x1b[?21n"
        );
    }

    #[test]
    fn dec_status_reports_use_xterms_values() {
        let cases = [
            (DecStatusQuery::Printer, "\x1b[?13n"),
            (DecStatusQuery::Keyboard, "\x1b[?27;1;0;0n"),
            (DecStatusQuery::LocatorStatus, "\x1b[?53n"),
            (DecStatusQuery::LocatorType, "\x1b[?57;0n"),
            (DecStatusQuery::MacroSpace, "\x1b[0000*{"),
            (
                DecStatusQuery::MemoryChecksum { pid: 0 },
                "\x1bP0!~0000\x1b\\",
            ),
            (
                DecStatusQuery::MemoryChecksum { pid: 65535 },
                "\x1bP65535!~0000\x1b\\",
            ),
            (DecStatusQuery::DataIntegrity, "\x1b[?70n"),
            (DecStatusQuery::MultiSession, "\x1b[?83n"),
        ];
        for (query, expected) in cases {
            let mut handler = TerminalHandler::new(80, 24);
            assert_eq!(dec_status_reply(&mut handler, query), expected, "{query:?}");
        }
    }

    #[test]
    fn dec_status_reports_use_8bit_framing_under_s8c1t() {
        let cases = [
            (DecStatusQuery::UserDefinedKeys, "\u{9b}?21n"),
            (DecStatusQuery::Keyboard, "\u{9b}?27;1;0;0n"),
            (DecStatusQuery::MacroSpace, "\u{9b}0000*{"),
            (
                DecStatusQuery::MemoryChecksum { pid: 4 },
                "\u{90}4!~0000\u{9c}",
            ),
        ];
        for (query, expected) in cases {
            let mut handler = TerminalHandler::new(80, 24);
            handler.set_s8c1t_mode(S8c1t::EightBit);
            let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
            handler.set_write_tx(tx);
            handler.handle_dec_status_report(query);
            let Ok(PtyWrite::Write(bytes)) = rx.try_recv() else {
                panic!("expected a reply to {query:?}");
            };
            // C1 bytes are not valid UTF-8 on their own; compare as Latin-1.
            let got: String = bytes.iter().map(|b| char::from(*b)).collect();
            assert_eq!(got, expected, "{query:?}");
        }
    }
}
