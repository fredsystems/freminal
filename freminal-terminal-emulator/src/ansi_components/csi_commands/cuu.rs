// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use super::util::parse_saturating_param;
use crate::ansi::ParserOutcome;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::TerminalOutput;

/// CUU — Cursor Up (`CSI Ps A`)
///
/// Move the cursor up by Ps rows without changing the column (default = 1).
pub fn ansi_parser_inner_csi_finished_cuu(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    let Ok(param) = parse_saturating_param(params) else {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledCUUCommand(
            String::from_utf8_lossy(params).to_string(),
        ));
    };

    // A count above 65535 is 65535, as in xterm.
    let param = match param {
        Some(0 | 1) | None => 1,
        Some(n) => i32::from(n),
    };

    output.push(TerminalOutput::SetCursorPosRel {
        x: None,
        y: Some(-param),
    });

    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    #[test]
    fn cuu_non_numeric_is_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cuu(b"abc", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }

    #[test]
    fn cuu_empty_defaults_to_1() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cuu(b"", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::SetCursorPosRel {
                x: None,
                y: Some(-1)
            }]
        );
    }

    #[test]
    fn cuu_oversized_count_saturates_at_65535() {
        for params in ["65535", "65536", "99999999999", &"9".repeat(25)] {
            let mut output = Vec::new();
            let result = ansi_parser_inner_csi_finished_cuu(params.as_bytes(), &mut output);
            assert_eq!(result, ParserOutcome::Finished, "{params}");
            assert_eq!(
                output,
                vec![TerminalOutput::SetCursorPosRel {
                    x: None,
                    y: Some(-65535)
                }],
                "{params}"
            );
        }
    }
}
