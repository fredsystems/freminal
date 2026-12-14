// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, parse_param_as, split_params_into_semicolon_delimited_usize};
use crate::ansi_components::tracer::escape_sequence_for_log;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::{
    CursorReportForm, DecStatusQuery, DeviceStatusForm, TerminalOutput,
};

/// DSR — Device Status Report (`CSI Ps n` / `CSI ? Ps n`)
///
/// Request status information from the terminal:
/// - Ps = 5 → Device status: respond with `CSI 0 n` (OK)
/// - Ps = 6 → Cursor position report (CPR): respond with `CSI row ; col R`
///
/// DEC private variants (`CSI ? Ps n`, DECDSR) follow xterm's `charproc.c`
/// (`CASE_DSR`); any other Ps is not answered:
/// - Ps = 5 → DEC device status: respond with `CSI ? 0 n`
/// - Ps = 6 → DEC cursor position report (DECXCPR): respond with
///   `CSI ? row ; col ; 1 R`
/// - Ps = 15, 26, 55, 56, 62, 75, 85 → fixed status reports
///   ([`DecStatusQuery`])
/// - Ps = 63 ; Pid → memory checksum (DECCKSR); an omitted Pid is `0`
/// - Ps = 996 → Color theme query: respond with `CSI ? 997 ; Ps n`
///   where Ps = 1 (light) or 2 (dark)
pub fn ansi_parser_inner_csi_finished_dsr(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    // DEC private DSR: params start with '?' (e.g. "?6" for ESC[?6n)
    let is_private = params.first() == Some(&b'?');
    let actual_params = if is_private { &params[1..] } else { params };

    // Only the private form carries more than one parameter (DECCKSR's Pid).
    let parsed = if is_private {
        split_params_into_semicolon_delimited_usize(actual_params)
    } else {
        parse_param_as::<usize>(actual_params).map(|param| vec![param])
    };
    let Ok(parsed) = parsed else {
        warn!(
            "Invalid DSR command (CSI n); raw params: \"{}\"",
            escape_sequence_for_log(params)
        );
        output.push(TerminalOutput::Invalid);

        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledDSRCommand(format!(
            "{params:?}"
        )));
    };
    let param = parsed.first().copied().flatten();

    let report = match (is_private, param.unwrap_or(5)) {
        (true, 5) => TerminalOutput::DeviceStatusReport(DeviceStatusForm::DecPrivate),
        (false, 5) => TerminalOutput::DeviceStatusReport(DeviceStatusForm::Ansi),
        (true, 6) => TerminalOutput::CursorReport(CursorReportForm::Decxcpr),
        (false, 6) => TerminalOutput::CursorReport(CursorReportForm::Cpr),
        (true, 15) => TerminalOutput::DecStatusReport(DecStatusQuery::Printer),
        (true, 26) => TerminalOutput::DecStatusReport(DecStatusQuery::Keyboard),
        (true, 55) => TerminalOutput::DecStatusReport(DecStatusQuery::LocatorStatus),
        (true, 56) => TerminalOutput::DecStatusReport(DecStatusQuery::LocatorType),
        (true, 62) => TerminalOutput::DecStatusReport(DecStatusQuery::MacroSpace),
        (true, 63) => {
            // An omitted Pid is ECMA-48's default numeric parameter, 0. A Pid
            // too large for `usize` is rejected above like any other
            // oversized parameter, so the echoed value is always bounded.
            let pid = parsed.get(1).copied().flatten().unwrap_or(0);
            TerminalOutput::DecStatusReport(DecStatusQuery::MemoryChecksum { pid })
        }
        (true, 75) => TerminalOutput::DecStatusReport(DecStatusQuery::DataIntegrity),
        (true, 85) => TerminalOutput::DecStatusReport(DecStatusQuery::MultiSession),
        (true, 996) => TerminalOutput::ColorThemeReport,
        _ => {
            warn!(
                "Unhandled DSR Ps value: {param:?} (CSI n); raw params: \"{}\"",
                escape_sequence_for_log(params)
            );
            TerminalOutput::Invalid
        }
    };
    output.push(report);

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
        assert_eq!(
            output,
            vec![TerminalOutput::DeviceStatusReport(DeviceStatusForm::Ansi)]
        );
    }

    #[test]
    fn dsr_private_5_device_status_report() {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_dsr(b"?5", &mut output);
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::DeviceStatusReport(
                DeviceStatusForm::DecPrivate
            )]
        );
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

    fn parse(params: &[u8]) -> (ParserOutcome, Vec<TerminalOutput>) {
        let mut output = Vec::new();
        let result = ansi_parser_inner_csi_finished_dsr(params, &mut output);
        (result, output)
    }

    #[test]
    fn dsr_private_status_queries() {
        let cases: [(&[u8], DecStatusQuery); 8] = [
            (b"?15", DecStatusQuery::Printer),
            (b"?26", DecStatusQuery::Keyboard),
            (b"?55", DecStatusQuery::LocatorStatus),
            (b"?56", DecStatusQuery::LocatorType),
            (b"?62", DecStatusQuery::MacroSpace),
            (b"?63", DecStatusQuery::MemoryChecksum { pid: 0 }),
            (b"?75", DecStatusQuery::DataIntegrity),
            (b"?85", DecStatusQuery::MultiSession),
        ];
        for (params, query) in cases {
            let (result, output) = parse(params);
            assert_eq!(result, ParserOutcome::Finished, "{params:?}");
            assert_eq!(
                output,
                vec![TerminalOutput::DecStatusReport(query)],
                "{params:?}"
            );
        }
    }

    #[test]
    fn dsr_private_63_carries_the_pid() {
        let (result, output) = parse(b"?63;42");
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::DecStatusReport(
                DecStatusQuery::MemoryChecksum { pid: 42 }
            )]
        );
    }

    #[test]
    fn dsr_private_63_empty_pid_defaults_to_zero() {
        let (_, output) = parse(b"?63;");
        assert_eq!(
            output,
            vec![TerminalOutput::DecStatusReport(
                DecStatusQuery::MemoryChecksum { pid: 0 }
            )]
        );
    }

    #[test]
    fn dsr_private_63_oversized_pid_is_rejected() {
        let params = format!("?63;{}", "9".repeat(64));
        let (result, output) = parse(params.as_bytes());
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert_eq!(output, vec![TerminalOutput::Invalid]);
    }

    #[test]
    fn dsr_dec_only_queries_without_the_marker_are_invalid() {
        for params in [&b"15"[..], b"26", b"55", b"56", b"62", b"63", b"75", b"85"] {
            let (result, output) = parse(params);
            assert_eq!(result, ParserOutcome::Finished, "{params:?}");
            assert_eq!(output, vec![TerminalOutput::Invalid], "{params:?}");
        }
    }

    #[test]
    fn dsr_private_unanswered_queries_are_invalid() {
        // 25 (UDK status) awaits a ruling; 53 has no case in xterm.
        for params in [&b"?25"[..], b"?53", b"?99"] {
            let (_, output) = parse(params);
            assert_eq!(output, vec![TerminalOutput::Invalid], "{params:?}");
        }
    }
}
