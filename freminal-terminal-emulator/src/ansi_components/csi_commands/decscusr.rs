// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, parse_param_as};
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::TerminalOutput;
use freminal_common::cursor::CursorVisualStyle;

/// DECSCUSR — Set Cursor Style (`CSI Ps SP q`)
///
/// Select the cursor style:
/// - Ps = 0 (or omitted) → The configured cursor style
/// - Ps = 1 → Blinking block
/// - Ps = 2 → Steady block
/// - Ps = 3 → Blinking underline
/// - Ps = 4 → Steady underline
/// - Ps = 5 → Blinking bar
/// - Ps = 6 → Steady bar
/// - Ps > 6 → ignored: the style is left as it was, as in xterm
pub fn ansi_parser_inner_csi_finished_decscusr(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    let Ok(param) = parse_param_as::<usize>(params) else {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDECSCUSRCommand(
            format!("{params:?}"),
        ));
    };

    match param.unwrap_or_default() {
        // `0` restores the configured style (kitty, Ghostty and WezTerm); it is
        // not an alias for `1`, which is an explicit blinking block.
        0 => output.push(TerminalOutput::CursorVisualStyleDefault),
        ps => {
            if let Some(style) = CursorVisualStyle::from_decscusr(ps) {
                output.push(TerminalOutput::CursorVisualStyle(style));
            } else {
                // xterm's `CASE_DECSCUSR` has no arm for these, so shape and
                // blink stay as they were.
                debug!("DECSCUSR parameter above 6 ignored");
            }
        }
    }

    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(params: &[u8]) -> Vec<TerminalOutput> {
        let mut output = Vec::new();
        assert_eq!(
            ansi_parser_inner_csi_finished_decscusr(params, &mut output),
            ParserOutcome::Finished
        );
        output
    }

    #[test]
    fn zero_and_omitted_select_the_configured_style() {
        assert_eq!(parse(b"0"), [TerminalOutput::CursorVisualStyleDefault]);
        assert_eq!(parse(b""), [TerminalOutput::CursorVisualStyleDefault]);
    }

    #[test]
    fn one_is_an_explicit_blinking_block() {
        assert_eq!(
            parse(b"1"),
            [TerminalOutput::CursorVisualStyle(
                CursorVisualStyle::BlockCursorBlink
            )]
        );
    }

    #[test]
    fn shapes_two_through_six_map_to_their_styles() {
        for (ps, style) in [
            (b"2", CursorVisualStyle::BlockCursorSteady),
            (b"3", CursorVisualStyle::UnderlineCursorBlink),
            (b"4", CursorVisualStyle::UnderlineCursorSteady),
            (b"5", CursorVisualStyle::VerticalLineCursorBlink),
            (b"6", CursorVisualStyle::VerticalLineCursorSteady),
        ] {
            assert_eq!(parse(ps), [TerminalOutput::CursorVisualStyle(style)]);
        }
    }

    #[test]
    fn a_parameter_above_six_emits_nothing() {
        for ps in [&b"7"[..], b"8", b"255", b"99999999999"] {
            assert_eq!(parse(ps), [], "{ps:?}");
        }
    }

    #[test]
    fn a_malformed_parameter_is_rejected() {
        let mut output = Vec::new();
        assert!(matches!(
            ansi_parser_inner_csi_finished_decscusr(b"x", &mut output),
            ParserOutcome::InvalidParserFailure(_)
        ));
        assert_eq!(output, []);
    }
}
