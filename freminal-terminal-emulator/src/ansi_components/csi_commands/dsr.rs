// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, parse_param_as};
use crate::ansi_components::tracer::escape_sequence_for_log;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::{CursorReportForm, TerminalOutput};

/// DSR — Device Status Report (`CSI Ps n` / `CSI ? Ps n`)
///
/// Request status information from the terminal:
/// - Ps = 5 → Device status: respond with `CSI 0 n` (OK)
/// - Ps = 6 → Cursor position report (CPR): respond with `CSI row ; col R`
///
/// DEC private variants (`CSI ? Ps n`):
/// - Ps = 5 → DEC device status: respond with `CSI 0 n` (OK)
/// - Ps = 6 → DEC cursor position report (DECXCPR): respond with
///   `CSI ? row ; col ; 1 R`
/// - Ps = 996 → Color theme query: respond with `CSI ? 997 ; Ps n`
///   where Ps = 1 (light) or 2 (dark)
pub fn ansi_parser_inner_csi_finished_dsr(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    // DEC private DSR: params start with '?' (e.g. "?6" for ESC[?6n)
    let is_private = params.first() == Some(&b'?');
    let actual_params = if is_private { &params[1..] } else { params };

    let Ok(param) = parse_param_as::<usize>(actual_params) else {
        warn!(
            "Invalid DSR command (CSI n); raw params: \"{}\"",
            escape_sequence_for_log(params)
        );
        output.push(TerminalOutput::Invalid);

        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDSRCommand(format!(
            "{params:?}"
        )));
    };

    match param.unwrap_or(5) {
        5 => {
            output.push(TerminalOutput::DeviceStatusReport);
        }
        6 => {
            let form = if is_private {
                CursorReportForm::Decxcpr
            } else {
                CursorReportForm::Cpr
            };
            output.push(TerminalOutput::CursorReport(form));
        }
        996 if is_private => {
            output.push(TerminalOutput::ColorThemeReport);
        }
        _ => {
            warn!(
                "Unhandled DSR Ps value: {param:?} (CSI n); raw params: \"{}\"",
                escape_sequence_for_log(params)
            );
            output.push(TerminalOutput::Invalid);
        }
    }

    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::terminal_output::TerminalOutput;

    #[test]
    fn dsr_non_numeric_is_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_dsr(b"abc", &mut output);
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        // DSR pushes Invalid to output before returning the error outcome
        assert!(output.contains(&TerminalOutput::Invalid));
    }

    #[test]
    fn dsr_5_device_status_report() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_dsr(b"5", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, vec![TerminalOutput::DeviceStatusReport]);
    }

    #[test]
    fn dsr_6_cursor_report() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_dsr(b"6", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::CursorReport(CursorReportForm::Cpr)]
        );
    }

    #[test]
    fn dsr_private_6_decxcpr_cursor_report() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_dsr(b"?6", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::CursorReport(CursorReportForm::Decxcpr)]
        );
    }

    #[test]
    fn dsr_private_996_color_theme_report() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_dsr(b"?996", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, vec![TerminalOutput::ColorThemeReport]);
    }

    #[test]
    fn dsr_unknown_value_emits_invalid() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_dsr(b"99", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, vec![TerminalOutput::Invalid]);
    }
}
