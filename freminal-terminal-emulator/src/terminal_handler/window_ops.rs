// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Window manipulation dispatch and command queue for [`TerminalHandler`].
//!
//! Handles `XTWINOPS` (CSI Ps t) window manipulation sequences and provides
//! `take_window_commands` for the GUI thread to consume deferred commands.

use freminal_common::buffer_states::window_manipulation::WindowManipulation;

use super::TerminalHandler;
use super::scroll_ops::CellSizeKnowledge;

impl TerminalHandler {
    /// Drain and return all queued `WindowManipulation` commands.
    pub fn take_window_commands(&mut self) -> Vec<WindowManipulation> {
        std::mem::take(&mut self.window_commands)
    }

    /// Handle a `WindowManipulation` command.
    ///
    /// Report variants that can be answered from terminal state are handled
    /// synchronously here via `write_csi_response` so the response reaches
    /// the PTY in the same processing batch as DA1 and other inline
    /// responses.  This is critical for applications (e.g. yazi) that use DA1
    /// as a "fence" to detect when all prior query responses have arrived.
    ///
    /// Variants that require GUI-side data (viewport position, window title,
    /// clipboard, etc.) are deferred to `self.window_commands` for the GUI
    /// thread to handle asynchronously.
    pub(super) fn handle_window_manipulation(&mut self, wm: &WindowManipulation) {
        match wm {
            WindowManipulation::ReportWindowTextAreaSizeInPixels => {
                // The pane's text area: the grid at the cell size, the same
                // size the kernel's window size carries.
                let (cols, rows) = self.win_size();
                let (width, height) = self.grid_pixel_size(cols, rows);
                self.write_csi_response(&format!("4;{height};{width}t"));
            }
            WindowManipulation::ReportCharacterSizeInPixels => {
                // Until a resize carries a real cell size the stored size is a
                // placeholder; the child is told 0 (unknown), as with the
                // text-area report.
                let (w, h) = match self.cell_size_knowledge {
                    CellSizeKnowledge::Unknown => (0, 0),
                    CellSizeKnowledge::Reported => (self.cell_pixel_width, self.cell_pixel_height),
                };
                self.write_csi_response(&format!("6;{h};{w}t"));
            }
            WindowManipulation::ReportTerminalSizeInCharacters => {
                let (width, height) = self.win_size();
                self.write_csi_response(&format!("8;{height};{width}t"));
            }
            WindowManipulation::ReportRootWindowSizeInCharacters => {
                let (width, height) = self.win_size();
                self.write_csi_response(&format!("9;{height};{width}t"));
            }
            WindowManipulation::ResizeWindowToLines(lines) => {
                // DECSLPP keeps the width, which the GUI cannot know per pane;
                // send it on as a lines-and-columns resize with the current
                // column count.
                let (cols, _) = self.win_size();
                self.window_commands
                    .push(WindowManipulation::ResizeWindowToLinesAndColumns(
                        *lines, cols,
                    ));
            }
            other => {
                self.window_commands.push(other.clone());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::state::internal::TerminalState;
    use freminal_common::buffer_states::window_manipulation::{
        TitleStackTarget, WindowManipulation,
    };
    use freminal_common::pty_write::PtyWrite;

    /// A full terminal state and the receiver of everything it writes to the PTY.
    struct Rig {
        state: TerminalState,
        rx: crossbeam_channel::Receiver<PtyWrite>,
    }

    impl Rig {
        fn new() -> Self {
            let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
            Self {
                state: TerminalState::new(tx, None),
                rx,
            }
        }

        /// Feed `bytes` and return everything written to the PTY meanwhile.
        fn feed(&mut self, bytes: &[u8]) -> Vec<u8> {
            self.state.handle_incoming_data(bytes);
            self.rx
                .try_iter()
                .filter_map(|msg| match msg {
                    PtyWrite::Write(bytes) => Some(bytes),
                    PtyWrite::Resize(_) | PtyWrite::ApplyPendingResize => None,
                })
                .flatten()
                .collect()
        }
    }

    /// A rig whose grid is 80x24 and whose cell size is 9x17 pixels.
    fn rig_with_cell_size() -> Rig {
        let mut rig = Rig::new();
        rig.state.set_win_size(80, 24, 9, 17);
        rig
    }

    /// xterm ctlseqs: `CSI Ps t` with Ps >= 24 resizes to Ps lines (DECSLPP),
    /// keeping the width (`window_ops` in xterm's charproc.c calls
    /// `RequestResize(xw, code, -1, True)`). It is a window resize, so it goes
    /// to the GUI as one, and never touches the title.
    #[test]
    fn decslpp_requests_a_lines_resize_keeping_the_columns() {
        let mut rig = rig_with_cell_size();
        for (request, lines) in [
            (&b"\x1b[24t"[..], 24),
            (b"\x1b[25t", 25),
            (b"\x1b[72;5;6t", 72),
        ] {
            assert_eq!(rig.feed(request), Vec::<u8>::new(), "{request:?}");
            assert_eq!(
                std::mem::take(&mut rig.state.window_commands),
                vec![WindowManipulation::ResizeWindowToLinesAndColumns(lines, 80)],
                "{request:?}"
            );
        }
    }

    /// xterm reads an omitted XTWINOPS parameter as 0 (`zero_if_default`), so
    /// `CSI 22 ; t` is `CSI 22 ; 0 t`.
    #[test]
    fn omitted_parameter_reads_as_zero() {
        let mut rig = Rig::new();
        rig.feed(b"\x1b[22;t\x1b[23;t\x1b[22;;t");
        assert_eq!(
            std::mem::take(&mut rig.state.window_commands),
            vec![
                WindowManipulation::SaveWindowTitleToStack(TitleStackTarget::Both),
                WindowManipulation::RestoreWindowTitleFromStack(TitleStackTarget::Both),
                WindowManipulation::SaveWindowTitleToStack(TitleStackTarget::Both),
            ]
        );
    }

    #[test]
    fn text_area_report_is_grid_times_cell_size() {
        let mut rig = rig_with_cell_size();
        // 24 rows x 17 px = 408; 80 columns x 9 px = 720.
        let expected = b"\x1b[4;408;720t".to_vec();
        for request in [&b"\x1b[14t"[..], b"\x1b[14;0t", b"\x1b[14;1t"] {
            assert_eq!(rig.feed(request), expected, "{request:?}");
        }
    }

    #[test]
    fn text_area_report_is_zero_before_any_cell_size_is_known() {
        let mut rig = Rig::new();
        assert_eq!(rig.feed(b"\x1b[14t"), b"\x1b[4;0;0t".to_vec());

        rig.state.set_win_size(80, 24, 9, 17);
        assert_eq!(rig.feed(b"\x1b[14t"), b"\x1b[4;408;720t".to_vec());
    }

    #[test]
    fn character_size_report_is_zero_before_any_cell_size_is_known() {
        let mut rig = Rig::new();
        assert_eq!(rig.feed(b"\x1b[16t"), b"\x1b[6;0;0t".to_vec());

        rig.state.set_win_size(80, 24, 9, 17);
        assert_eq!(rig.feed(b"\x1b[16t"), b"\x1b[6;17;9t".to_vec());
    }

    #[test]
    fn character_size_report_stays_zero_when_a_resize_carries_no_cell_size() {
        let mut rig = Rig::new();
        rig.state.set_win_size(80, 24, 0, 0);
        assert_eq!(rig.feed(b"\x1b[16t"), b"\x1b[6;0;0t".to_vec());
    }

    #[test]
    fn character_size_report_uses_c1_introducer_in_eight_bit_mode() {
        let mut rig = Rig::new();
        assert_eq!(rig.feed(b"\x1b G"), b"");
        assert_eq!(rig.feed(b"\x1b[16t"), b"\x9b6;0;0t".to_vec());

        rig.state.set_win_size(80, 24, 9, 17);
        assert_eq!(rig.feed(b"\x1b[16t"), b"\x9b6;17;9t".to_vec());
    }

    #[test]
    fn text_area_report_follows_a_resized_grid() {
        let mut rig = rig_with_cell_size();
        rig.state.set_win_size(132, 30, 9, 17);
        assert_eq!(rig.feed(b"\x1b[14t"), b"\x1b[4;510;1188t".to_vec());
    }

    #[test]
    fn text_area_report_uses_c1_introducer_in_eight_bit_mode() {
        let mut rig = rig_with_cell_size();
        assert_eq!(rig.feed(b"\x1b G"), b"");
        assert_eq!(rig.feed(b"\x1b[14t"), b"\x9b4;408;720t".to_vec());
    }

    #[test]
    fn text_area_report_precedes_a_following_da1() {
        let mut rig = rig_with_cell_size();
        let out = rig.feed(b"\x1b[14t\x1b[c");
        let expected = b"\x1b[4;408;720t";
        assert!(
            out.starts_with(expected),
            "the text-area reply must come first: {out:?}"
        );
        assert!(
            out[expected.len()..].starts_with(b"\x1b[?"),
            "the DA1 reply must follow it: {out:?}"
        );
    }

    #[test]
    fn text_area_report_is_not_deferred_to_the_gui() {
        let mut rig = rig_with_cell_size();
        rig.feed(b"\x1b[14t");
        assert_eq!(rig.state.window_commands, vec![]);
    }

    #[test]
    fn window_report_is_still_deferred_to_the_gui() {
        let mut rig = rig_with_cell_size();
        assert_eq!(rig.feed(b"\x1b[14;2t"), b"");
        assert_eq!(
            rig.state.window_commands,
            vec![freminal_common::buffer_states::window_manipulation::WindowManipulation::ReportWindowSizeInPixels]
        );
    }
}
