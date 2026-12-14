// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, split_params_into_semicolon_delimited_usize};
use crate::ansi_components::tracer::escape_sequence_for_log;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::buffer_states::window_manipulation::WindowManipulation;

/// DECSLPP — Window Manipulation
///
/// Ps1 1    De-iconify window.
///     2    Minimize window.
///     3    Move window to [Ps2, Ps3].
///     4    Resize window to height Ps2 pixels and width Ps3 pixels.
///     5    Raise the window to the top of the stacking order.
///     6    Lower the window to the bottom of the stacking order.
///     7    Refresh window.
///     8    Resize window to Ps2 lines and Ps3 columns.
///     9    Change maximize state of window.
///             Ps2 0    Restore maximized window.
///                 1    Maximize window.
///     10    Change full-screen state of window. Currently use the window maximizing instead.
///             Ps2 0    Undo full-screen mode.
///                 1    Change to full-screen.
///                 2    Toggle full-screen.
///     11    Reports window state.
///             Response: CSI s t
///               s 1    Normal. (non-iconified)
///                 2    Iconified.
///     13    Reports window position.
///             Ps2 Omitted, 0, 1
///                        Reports whole window position.
///                 2    Reports text area position.
///             Response: CSI 3 ; x ; y t
///               x    X position of window.
///               y    Y position of window.
///     14    Reports window size in pixels.
///             Ps2 Omitted, 0, 1
///                        Reports text area size.
///                 2    Reports whole window size.
///             Response: CSI 4 ; y ; x t
///               y    Window height in pixels.
///               x    Window width in pixels.
///     15    Reports root window size in pixels.
///             Response: CSI 5 ; y ; x t
///               y    Root window height in pixels.
///               x    Root window width in pixels.
///     16    Reports character size in pixels.
///             Response: CSI 6 ; y ; x t
///               y    character height in pixels.
///               x    character width in pixels.
///     18    Reports terminal size in characters.
///             Response: CSI 8 ; y ; x t
///               y    Terminal height in characters. (Lines)
///               x    Terminal width in characters. (Columns)
///     19    Reports root window size in characters.
///             Response: CSI 9 ; y ; x t
///               y    Root window height in characters.
///               x    Root window width in characters.
///     20    Reports icon label.
///             Response: OSC L title ST
///               title    icon label. (window title)
///     21    Reports window title.
///             Response: OSC l title ST
///               title    Window title.
///     22    Save window title on stack.
///             Ps2 0, 1, 2    Save window title.
///     23    Restore window title from stack.
///            Ps2 0, 1, 2    Restore window title.
///
/// ESC [ Ps1 ; Ps2 ; Ps3 t
/// DECSLPP — Window Manipulation (`CSI Ps ; Ps ; Ps t`)
///
/// Handles xterm window manipulation operations. See the full operation
/// table in the source for all supported Ps values.
pub fn ansi_parser_inner_csi_finished_decslpp(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    // Preserve the original raw parameter bytes for diagnostics before the
    // binding is shadowed by the parsed form below.
    let raw_params = params;
    let params = split_params_into_semicolon_delimited_usize(params);

    let Ok(params) = params else {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDECSLPPCommand(
            format!("{params:?}"),
        ));
    };

    let parsed = match WindowManipulation::from_params(&params) {
        Ok(parsed) => parsed,
        Err(e) => {
            warn!(
                "Invalid DECSLPP sequence: {e} (CSI t); raw params: \"{}\"",
                escape_sequence_for_log(raw_params)
            );
            output.push(TerminalOutput::Invalid);

            return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDECSLPPCommand(
                format!("{params:?}"),
            ));
        }
    };

    output.push(TerminalOutput::WindowManipulation(parsed));
    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;
    use freminal_common::buffer_states::window_manipulation::ResizeExtent;
    use std::num::NonZeroUsize;

    #[test]
    fn decslpp_non_numeric_params_is_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decslpp(b"abc", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
    }

    #[test]
    fn decslpp_unknown_code_is_invalid() {
        // 17 is not an XTWINOPS operation (and is below DECSLPP's 24).
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decslpp(b"17", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
    }

    #[test]
    fn decslpp_no_params_is_invalid() {
        // An omitted first parameter reads as 0, which is no operation.
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decslpp(b"", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
    }

    fn exact(value: usize) -> ResizeExtent {
        ResizeExtent::Exact(NonZeroUsize::new(value).unwrap())
    }

    /// xterm `optional_param`: an omitted or empty size of `CSI 8 t` / `CSI 4 t`
    /// keeps the current size, and an explicit 0 is the display's size.
    #[test]
    fn omitted_resize_sizes_keep_the_current_size() {
        let keep = ResizeExtent::KeepCurrent;
        let display = ResizeExtent::Display;
        let lines = |rows, columns| {
            TerminalOutput::WindowManipulation(WindowManipulation::ResizeWindowToLinesAndColumns {
                rows,
                columns,
            })
        };
        let pixels = |height, width| {
            TerminalOutput::WindowManipulation(WindowManipulation::ResizeWindow { height, width })
        };
        let cases: [(&[u8], TerminalOutput); 10] = [
            (b"8;;80", lines(keep, exact(80))),
            (b"8;24", lines(exact(24), keep)),
            (b"8", lines(keep, keep)),
            (b"8;;", lines(keep, keep)),
            (b"8;0;0", lines(display, display)),
            (b"4;;800", pixels(keep, exact(800))),
            (b"4;600", pixels(exact(600), keep)),
            (b"4", pixels(keep, keep)),
            (b"4;0;800", pixels(display, exact(800))),
            (b"24", lines(exact(24), keep)),
        ];
        for (params, expected) in cases {
            let mut output = Vec::new();
            let result = ansi_parser_inner_csi_finished_decslpp(params, &mut output);
            assert_eq!(result, ParserOutcome::Finished, "{params:?}");
            assert_eq!(output, vec![expected], "{params:?}");
        }
    }

    #[test]
    fn decslpp_known_command_1_param() {
        // ps1=1 (de-iconify) → valid with 1 param
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decslpp(b"1", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output.len(), 1);
        assert!(matches!(output[0], TerminalOutput::WindowManipulation(_)));
    }

    #[test]
    fn decslpp_known_command_2_params() {
        // ps1=3, ps2=100, ps3=200 (move window) → 3 params
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decslpp(b"3;100;200", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output.len(), 1);
        assert!(matches!(output[0], TerminalOutput::WindowManipulation(_)));
    }
}
