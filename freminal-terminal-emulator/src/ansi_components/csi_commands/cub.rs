// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use super::util::parse_saturating_param;
use crate::ansi::ParserOutcome;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::TerminalOutput;

/// CUB — Cursor Backward (`CSI Ps D`)
///
/// Move the cursor left by Ps columns (default = 1). The handler applies the
/// move with the reverse-wrap rules of `Buffer::cursor_back`.
pub fn ansi_parser_inner_csi_finished_cub(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    let Ok(param) = parse_saturating_param(params) else {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledCUBCommand(
            String::from_utf8_lossy(params).to_string(),
        ));
    };

    // A count above 65535 is 65535, as in xterm.
    let count = match param {
        Some(0) | None => 1,
        Some(n) => usize::from(n),
    };

    output.push(TerminalOutput::CursorBackward(count));

    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    #[test]
    fn cub_non_numeric_is_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cub(b"abc", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }

    #[test]
    fn cub_empty_defaults_to_1() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cub(b"", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, vec![TerminalOutput::CursorBackward(1)]);
    }

    #[test]
    fn cub_zero_defaults_to_1() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cub(b"0", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, vec![TerminalOutput::CursorBackward(1)]);
    }

    #[test]
    fn cub_count_is_passed_through() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cub(b"7", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, vec![TerminalOutput::CursorBackward(7)]);
    }

    #[test]
    fn cub_oversized_count_saturates_at_65535() {
        for params in [
            "65535",
            "65536",
            "2147483647",
            "99999999999",
            &"9".repeat(25),
        ] {
            let mut output = Vec::new();
            let result = ansi_parser_inner_csi_finished_cub(params.as_bytes(), &mut output);
            assert_eq!(result, ParserOutcome::Finished, "{params}");
            assert_eq!(
                output,
                vec![TerminalOutput::CursorBackward(65535)],
                "{params}"
            );
        }
    }

    #[test]
    fn cub_minus_sign_is_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_cub(b"-5", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }
}
