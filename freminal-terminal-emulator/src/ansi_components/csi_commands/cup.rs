// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use super::util::parse_saturating_param;
use crate::ansi::ParserOutcome;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::TerminalOutput;

/// CUP — Cursor Position (`CSI Ps ; Ps H`)
///
/// Move the cursor to row Ps1, column Ps2 (both 1-based, default = 1).
/// Also handles HVP (`CSI Ps ; Ps f`) which is functionally identical.
pub fn ansi_parser_inner_csi_finished_cup(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    // Every field must be digits, as before; the first two are row and column
    // and a count above 65535 is 65535, as in xterm.
    let mut row = None;
    let mut col = None;
    for (idx, field) in params.split(|b| *b == b';').enumerate() {
        let Ok(value) = parse_saturating_param(field) else {
            return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledCUPCommand(
                params.to_vec(),
            ));
        };
        match idx {
            0 => row = value,
            1 => col = value,
            _ => {}
        }
    }

    let x = match col {
        Some(0 | 1) | None => 1,
        Some(n) => usize::from(n),
    };

    let y = match row {
        Some(0 | 1) | None => 1,
        Some(n) => usize::from(n),
    };

    output.push(TerminalOutput::SetCursorPos {
        x: Some(x),
        y: Some(y),
    });

    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    #[test]
    fn cup_non_numeric_is_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cup(b"abc", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }

    #[test]
    fn cup_empty_defaults_to_row1_col1() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cup(b"", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::SetCursorPos {
                x: Some(1),
                y: Some(1)
            }]
        );
    }

    #[test]
    fn cup_explicit_row_and_col() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cup(b"5;10", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::SetCursorPos {
                x: Some(10),
                y: Some(5)
            }]
        );
    }

    #[test]
    fn cup_oversized_row_and_column_saturate_at_65535() {
        for big in ["65536", "99999999999", &"9".repeat(25)] {
            let params = format!("{big};{big}");
            let mut output = Vec::new();
            let result = ansi_parser_inner_csi_finished_cup(params.as_bytes(), &mut output);
            assert_eq!(result, ParserOutcome::Finished, "{params}");
            assert_eq!(
                output,
                vec![TerminalOutput::SetCursorPos {
                    x: Some(65535),
                    y: Some(65535)
                }],
                "{params}"
            );
        }
    }

    #[test]
    fn cup_non_digit_in_an_extra_field_is_still_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cup(b"1;2;x", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }
}
