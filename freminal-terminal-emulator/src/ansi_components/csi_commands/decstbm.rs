// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, split_params_into_semicolon_delimited_usize};
use crate::ansi_components::csi_commands::util::param_or;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::TerminalOutput;

/// DECSTBM — Set Top and Bottom Margins (`CSI Ps ; Ps r`)
///
/// Set the scrolling region:
/// - Ps1 = top margin row (1-based, default = 1)
/// - Ps2 = bottom margin row (1-based, default = last row)
///
/// A value of 0 or omission uses the default. `usize::MAX` is the "no bottom
/// given" sentinel the buffer reads as "the last line"; the buffer also clamps
/// a bottom past the screen and ignores a region whose bottom is not below its
/// top. An explicit bottom that is not below the top is rejected here, since
/// no screen size can make it valid.
pub fn ansi_parser_inner_csi_finished_decstbm(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    if params.is_empty() {
        output.push(TerminalOutput::SetTopAndBottomMargins {
            top_margin: 1,
            bottom_margin: usize::MAX,
        });

        return ParserOutcome::Finished;
    }

    let params = split_params_into_semicolon_delimited_usize(params);

    let Ok(params) = params else {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDECSTBMCommand(
            format!("Failed to parse in to {params:?}"),
        ));
    };

    if params.is_empty() || params.len() > 2 {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDECSTBMCommand(
            format!("{params:?}"),
        ));
    }

    let pt = match params.first() {
        Some(Some(0 | 1) | None) | None => 1,
        Some(Some(n)) => *n,
    };

    let pb = match param_or(&params, 1, usize::MAX) {
        0 => usize::MAX,
        n => n,
    };

    if pb != usize::MAX && pt >= pb {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDECSTBMCommand(
            format!("{params:?}"),
        ));
    }

    output.push(TerminalOutput::SetTopAndBottomMargins {
        top_margin: pt,
        bottom_margin: pb,
    });

    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    #[test]
    fn decstbm_non_numeric_is_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decstbm(b"abc", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }

    #[test]
    fn decstbm_too_many_params_is_invalid() {
        // More than 2 params → invalid
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decstbm(b"1;10;20", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }

    #[test]
    fn decstbm_empty_is_full_screen() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decstbm(b"", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::SetTopAndBottomMargins {
                top_margin: 1,
                bottom_margin: usize::MAX,
            }]
        );
    }

    #[test]
    fn decstbm_missing_or_zero_bottom_is_the_sentinel_and_zero_top_is_one() {
        for (params, top) in [
            (&b"5"[..], 5),
            (b"5;0", 5),
            (b"5;", 5),
            (b"0;0", 1),
            (b";", 1),
        ] {
            let mut output = Vec::new();
            let result = ansi_parser_inner_csi_finished_decstbm(params, &mut output);
            assert_eq!(result, ParserOutcome::Finished, "{params:?}");
            assert_eq!(
                output,
                vec![TerminalOutput::SetTopAndBottomMargins {
                    top_margin: top,
                    bottom_margin: usize::MAX,
                }],
                "{params:?}"
            );
        }
    }

    #[test]
    fn decstbm_oversized_bottom_is_passed_for_the_buffer_to_clamp() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decstbm(b"5;999", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::SetTopAndBottomMargins {
                top_margin: 5,
                bottom_margin: 999,
            }]
        );
    }

    #[test]
    fn decstbm_explicit_bottom_not_below_top_is_invalid() {
        for params in [&b"5;3"[..], b"5;5"] {
            let mut output = Vec::new();
            let result = ansi_parser_inner_csi_finished_decstbm(params, &mut output);
            assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
            assert_eq!(output, []);
        }
    }

    #[test]
    fn decstbm_valid_margins() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_decstbm(b"2;24", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::SetTopAndBottomMargins {
                top_margin: 2,
                bottom_margin: 24,
            }]
        );
    }
}
