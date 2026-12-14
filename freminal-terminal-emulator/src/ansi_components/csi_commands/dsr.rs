// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::ParserOutcome;
use crate::ansi_components::tracer::escape_sequence_for_log;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::{
    CursorReportForm, DecStatusQuery, DeviceStatusForm, TerminalOutput,
};

/// What xterm echoes as the DECCKSR Pid when the second parameter is present
/// but empty (`CSI ? 63 ; n`). It stores that parameter as DEFAULT (-1) and
/// prints it as an unsigned 16-bit value.
const EMPTY_PID: u16 = u16::MAX;

/// Parse the first two `;`-separated parameters of a DSR the way xterm does: a
/// run of digits saturates at 65535 (xterm's `MAX_I_PARAM`, which is
/// `u16::MAX`) instead of growing or being refused, an empty field is `None`,
/// and every parameter after the second is ignored whatever it holds.
///
/// The result has one entry per parameter present among the first two, so a
/// missing second parameter is distinguishable from an empty one. `None` is
/// returned when either of those two fields holds anything but digits.
fn parse_params(params: &[u8]) -> Option<Vec<Option<u16>>> {
    params
        .split(|b| *b == b';')
        .take(2)
        .map(|field| {
            if field.is_empty() {
                return Some(None);
            }
            field
                .iter()
                .try_fold(0_u16, |value, byte| {
                    byte.is_ascii_digit().then(|| {
                        value
                            .saturating_mul(10)
                            .saturating_add(u16::from(byte - b'0'))
                    })
                })
                .map(Some)
        })
        .collect()
}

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
/// - Ps = 15, 25, 26, 55, 56, 62, 75, 85 → fixed status reports
///   ([`DecStatusQuery`])
/// - Ps = 63 ; Pid → memory checksum (DECCKSR); an absent Pid is `0`, an
///   empty one (`CSI ? 63 ; n`) is `65535`, as in xterm
/// - Ps = 996 → Color theme query: respond with `CSI ? 997 ; Ps n`
///   where Ps = 1 (light) or 2 (dark)
///
/// A query reads only its first two parameters, each capped at 65535, and
/// ignores the rest; one with no Ps, plain or private, is not answered.
pub fn ansi_parser_inner_csi_finished_dsr(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    // DEC private DSR: params start with '?' (e.g. "?6" for ESC[?6n)
    let is_private = params.first() == Some(&b'?');
    let actual_params = if is_private { &params[1..] } else { params };

    // Only the private form uses the second parameter (DECCKSR's Pid), but both
    // read the same two and ignore the rest, as xterm does.
    let Some(parsed) = parse_params(actual_params) else {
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

    // A query with no Ps is not answered: xterm's Ps is then DEFAULT, which no
    // case matches, so it is not read as 5.
    let report = match (is_private, param) {
        (true, Some(5)) => TerminalOutput::DeviceStatusReport(DeviceStatusForm::DecPrivate),
        (false, Some(5)) => TerminalOutput::DeviceStatusReport(DeviceStatusForm::Ansi),
        (true, Some(6)) => TerminalOutput::CursorReport(CursorReportForm::Decxcpr),
        (false, Some(6)) => TerminalOutput::CursorReport(CursorReportForm::Cpr),
        (true, Some(15)) => TerminalOutput::DecStatusReport(DecStatusQuery::Printer),
        (true, Some(25)) => TerminalOutput::DecStatusReport(DecStatusQuery::UserDefinedKeys),
        (true, Some(26)) => TerminalOutput::DecStatusReport(DecStatusQuery::Keyboard),
        (true, Some(55)) => TerminalOutput::DecStatusReport(DecStatusQuery::LocatorStatus),
        (true, Some(56)) => TerminalOutput::DecStatusReport(DecStatusQuery::LocatorType),
        (true, Some(62)) => TerminalOutput::DecStatusReport(DecStatusQuery::MacroSpace),
        (true, Some(63)) => {
            // Absent reads as 0 (xterm's cleared parameter slot); present but
            // empty reads as 65535 (its DEFAULT, printed unsigned).
            let pid = match parsed.get(1) {
                None => 0,
                Some(None) => EMPTY_PID,
                Some(Some(pid)) => *pid,
            };
            TerminalOutput::DecStatusReport(DecStatusQuery::MemoryChecksum { pid })
        }
        (true, Some(75)) => TerminalOutput::DecStatusReport(DecStatusQuery::DataIntegrity),
        (true, Some(85)) => TerminalOutput::DecStatusReport(DecStatusQuery::MultiSession),
        (true, Some(996)) => TerminalOutput::ColorThemeReport,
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
    fn dsr_plain_without_a_ps_is_not_answered() {
        // xterm's Ps is DEFAULT, which matches no case; it does not read it as 5.
        for params in [&b""[..], b";", b";5", b";6"] {
            let (result, output) = parse(params);
            assert_eq!(result, ParserOutcome::Finished, "{params:?}");
            assert_eq!(output, vec![TerminalOutput::Invalid], "{params:?}");
        }
    }

    #[test]
    fn dsr_plain_reads_only_the_first_two_parameters() {
        let (result, output) = parse(b"5;9");
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::DeviceStatusReport(DeviceStatusForm::Ansi)]
        );

        // A huge parameter after the first is never a reason to refuse.
        let params = format!("6;{}", "9".repeat(70));
        let (result, output) = parse(params.as_bytes());
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::CursorReport(CursorReportForm::Cpr)]
        );

        let params = format!("5;1;{}", "9".repeat(70));
        let (result, output) = parse(params.as_bytes());
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::DeviceStatusReport(DeviceStatusForm::Ansi)]
        );
    }

    #[test]
    fn dsr_plain_ps_is_capped_at_65535_and_then_unknown() {
        for ps in ["65535", "65536", "99999", &"9".repeat(70)] {
            let (result, output) = parse(ps.as_bytes());
            assert_eq!(result, ParserOutcome::Finished, "{ps}");
            assert_eq!(output, vec![TerminalOutput::Invalid], "{ps}");
        }
    }

    #[test]
    fn dsr_plain_non_digit_second_parameter_is_still_a_failure() {
        let (result, output) = parse(b"5;x");
        assert!(matches!(result, ParserOutcome::InvalidParserFailure(_)));
        assert!(output.contains(&TerminalOutput::Invalid));
    }

    #[test]
    fn dsr_private_status_queries() {
        let cases: [(&[u8], DecStatusQuery); 9] = [
            (b"?15", DecStatusQuery::Printer),
            (b"?25", DecStatusQuery::UserDefinedKeys),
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

    fn memory_checksum(pid: u16) -> Vec<TerminalOutput> {
        vec![TerminalOutput::DecStatusReport(
            DecStatusQuery::MemoryChecksum { pid },
        )]
    }

    #[test]
    fn dsr_private_63_without_a_second_parameter_echoes_zero() {
        // xterm clears the parameter slots, so an absent Pid reads as 0.
        let (result, output) = parse(b"?63");
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, memory_checksum(0));
    }

    #[test]
    fn dsr_private_63_explicit_empty_pid_echoes_65535() {
        // xterm marks an explicit but empty parameter DEFAULT (-1), which its
        // unsigned 16-bit reply conversion turns into 65535.
        for params in [&b"?63;"[..], b"?63;;", b"?63;;7"] {
            let (result, output) = parse(params);
            assert_eq!(result, ParserOutcome::Finished, "{params:?}");
            assert_eq!(output, memory_checksum(65535), "{params:?}");
        }
    }

    #[test]
    fn dsr_private_63_pid_is_capped_at_65535() {
        for pid in ["65535", "65536", "70000", "4294967295", &"9".repeat(64)] {
            let params = format!("?63;{pid}");
            let (result, output) = parse(params.as_bytes());
            assert_eq!(result, ParserOutcome::Finished, "{params}");
            assert_eq!(output, memory_checksum(65535), "{params}");
        }
        let (_, output) = parse(b"?63;65534");
        assert_eq!(output, memory_checksum(65534));
    }

    #[test]
    fn dsr_private_ignores_every_parameter_after_the_second() {
        let (result, output) = parse(b"?63;5;7;9");
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(output, memory_checksum(5));

        // A huge parameter after the second is never a reason to refuse.
        let params = format!("?5;1;{}", "9".repeat(64));
        let (result, output) = parse(params.as_bytes());
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::DeviceStatusReport(
                DeviceStatusForm::DecPrivate
            )]
        );

        // Nor is a huge second parameter on a query that does not use it.
        let params = format!("?6;{}", "9".repeat(64));
        let (result, output) = parse(params.as_bytes());
        assert_eq!(result, ParserOutcome::Finished);
        assert_eq!(
            output,
            vec![TerminalOutput::CursorReport(CursorReportForm::Decxcpr)]
        );
    }

    #[test]
    fn dsr_private_without_a_ps_is_not_answered() {
        // xterm's Ps is DEFAULT, which falls into its `default:` arm.
        for params in [&b"?"[..], b"?;", b"?;5", b"?;63;1"] {
            let (result, output) = parse(params);
            assert_eq!(result, ParserOutcome::Finished, "{params:?}");
            assert_eq!(output, vec![TerminalOutput::Invalid], "{params:?}");
        }
    }

    #[test]
    fn dsr_private_ps_is_capped_at_65535_and_then_unknown() {
        for ps in ["65535", "65536", "99999", &"9".repeat(64)] {
            let params = format!("?{ps}");
            let (result, output) = parse(params.as_bytes());
            assert_eq!(result, ParserOutcome::Finished, "{params}");
            assert_eq!(output, vec![TerminalOutput::Invalid], "{params}");
        }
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
        // 53 has no case in xterm.
        for params in [&b"?53"[..], b"?99"] {
            let (_, output) = parse(params);
            assert_eq!(output, vec![TerminalOutput::Invalid], "{params:?}");
        }
    }
}
