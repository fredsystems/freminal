// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use super::util::parse_saturating_param;
use crate::ansi::{ParserOutcome, parse_param_as};
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::TerminalOutput;

/// Request Device Attributes (DA1 / DA2)
///
/// Supported formats:
/// - ESC [ c          → Primary Device Attributes (DA1)
/// - ESC [ > c        → Secondary Device Attributes (DA2, implicit param 0)
/// - ESC [ > Ps c     → Secondary Device Attributes (DA2, explicit param)
///
/// ## Disambiguation logic
///
/// `>` and `=` are private-marker *parameter* bytes (`0x3C..=0x3F`), never
/// intermediates: they arrive as the first byte of `params`
/// (`params = [b'>', ...]`). The router (`csi_dispatch.rs`) calls this handler
/// only for keys with no intermediate (`CsiIntermediate::None`), so this handler
/// takes no intermediates.
///
/// A leading `>` is stripped before the three sub-cases are evaluated:
/// - **Case 1** — `>` alone, no numeric params → DA2 with `param = 0`.
/// - **Case 2** — `>` followed by a first numeric value (or none, as in
///   `> ; 5`) → DA2 with that param, 0 when omitted. Only `0` is answered by the
///   handler, and parameters after the first are ignored.
/// - **Case 3** — `>` whose first parameter is not a number → error
///   (malformed).
///
/// A leading `=` is DA3 (`ESC [ = c`).
///
/// Without a `>` or `=` prefix the only valid form is a bare `ESC [ c` or
/// `ESC [ 0 c` (DA1 with `param = 0`).  Any non-zero param is rejected.
///
/// Note: the XTVERSION query (`ESC [ > q`) uses terminator `q` and is
/// dispatched through `report_xt_version.rs`, not this function.
///
/// # Errors
/// Returns `InvalidParserFailure` if parameters are malformed.
pub fn ansi_parser_inner_csi_finished_da(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    // DA3: CSI = c — Tertiary Device Attributes
    if params.first() == Some(&b'=') {
        output.push(TerminalOutput::RequestTertiaryDeviceAttributes);
        return ParserOutcome::Finished;
    }

    if let Some(clean_params) = params.strip_prefix(b">") {
        // case 1: pure '>' only (ESC[>c) → DA2 with implicit param 0
        if clean_params.is_empty() {
            output.push(TerminalOutput::RequestSecondaryDeviceAttributes { param: 0 });
            return ParserOutcome::Finished;
        }

        // case 2: the first parameter decides, as in xterm's `CASE_DA2`; an
        // omitted one is 0 and any parameters after it are ignored.
        let first = clean_params
            .split(|b| *b == b';')
            .next()
            .unwrap_or_default();
        if let Ok(value) = parse_saturating_param(first) {
            output.push(TerminalOutput::RequestSecondaryDeviceAttributes {
                param: usize::from(value.unwrap_or(0)),
            });
            return ParserOutcome::Finished;
        }

        // case 3: a first parameter that is not a number → invalid
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDACommand(
            String::from_utf8_lossy(params).to_string(),
        ));
    }

    // Primary DA (ESC[c)
    let Ok(param) = parse_param_as::<usize>(params) else {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDACommand(
            String::from_utf8_lossy(params).to_string(),
        ));
    };
    let param = param.unwrap_or(0);
    if param != 0 {
        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDACommand(format!(
            "Invalid parameters for Send DA: {params:?}"
        )));
    }
    output.push(TerminalOutput::RequestDeviceAttributes);
    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    #[test]
    fn da_primary_empty_params_emits_request_device_attributes() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_da(b"", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, vec![TerminalOutput::RequestDeviceAttributes]);
    }

    #[test]
    fn da_primary_zero_param_emits_request_device_attributes() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_da(b"0", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, vec![TerminalOutput::RequestDeviceAttributes]);
    }

    #[test]
    fn da_primary_non_zero_param_is_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_da(b"1", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, []);
    }

    #[test]
    fn da_secondary_gt_param_byte_emits_secondary_param0() {
        // `>` as first param byte, nothing else → DA2 with param=0
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_da(b">", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::RequestSecondaryDeviceAttributes { param: 0 }]
        );
    }

    #[test]
    fn da_secondary_gt0_emits_secondary_param0() {
        // `>0` → DA2 with param=0
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_da(b">0", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::RequestSecondaryDeviceAttributes { param: 0 }]
        );
    }

    #[test]
    fn da_secondary_reads_only_the_first_parameter() {
        // xterm's `CASE_DA2` tests the first parameter alone: `>0;1`, `>;5`
        // and `>1;0` carry first parameters 0, omitted (0) and 1.
        for (params, first) in [
            (&b">0;1"[..], 0),
            (b">;5", 0),
            (b">;", 0),
            (b">1;0", 1),
            (b">1;2", 1),
            (b">99999999999999999999;0", 65535),
        ] {
            let mut output = Vec::new();
            let result = ansi_parser_inner_csi_finished_da(params, &mut output);
            assert_eq!(result, ParserOutcome::Finished, "{params:?}");
            assert_eq!(
                output,
                vec![TerminalOutput::RequestSecondaryDeviceAttributes { param: first }],
                "{params:?}"
            );
        }
    }

    #[test]
    fn da_secondary_non_numeric_first_parameter_is_invalid() {
        for params in [&b">a"[..], b">a;0", b">1a;0"] {
            let mut output = Vec::new();
            let result = ansi_parser_inner_csi_finished_da(params, &mut output);
            assert!(
                matches!(result, ParserOutcome::InvalidParserFailure(_)),
                "{params:?}"
            );
            assert_eq!(output, []);
        }
    }

    #[test]
    fn da_tertiary_eq_param_byte_emits_tertiary() {
        // `=` as first param byte → Tertiary DA
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_da(b"=", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::RequestTertiaryDeviceAttributes]
        );
    }
}
