// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::ParserOutcome;
use freminal_common::buffer_states::terminal_output::{PresentationStateReport, TerminalOutput};

/// DECRQPSR — Request Presentation State Report (`CSI Ps $ w`)
///
/// `Ps` 1 asks for the cursor information report (DECCIR) and 2 for the tab
/// stop report (DECTABSR) (DEC STD 070 §5.13.2, VT510). Only the first
/// parameter is read; later `;`-separated values are ignored, as xterm's
/// `CASE_DECRQPSR` reads parameter 0 alone. 0, an omitted value, any other
/// value, a `:` sub-parameter form and a value too large for `usize` are all
/// ignored: [`TerminalOutput::Skipped`] is emitted and no report is sent.
pub fn ansi_parser_inner_csi_finished_decrqpsr(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    let first = params.split(|b| *b == b';').next().unwrap_or_default();

    // Parsed here, not through `parse_param_as`, so a rejected value is not
    // echoed into the log.
    let ps = if !first.is_empty() && first.iter().all(u8::is_ascii_digit) {
        std::str::from_utf8(first)
            .ok()
            .and_then(|digits| digits.parse::<usize>().ok())
    } else {
        None
    };

    match ps {
        Some(1) => output.push(TerminalOutput::RequestPresentationStateReport(
            PresentationStateReport::CursorInformation,
        )),
        Some(2) => output.push(TerminalOutput::RequestPresentationStateReport(
            PresentationStateReport::TabStops,
        )),
        _ => {
            tracing::debug!(
                "DECRQPSR (CSI Ps $ w) ignored: only Ps 1 and Ps 2 name a presentation state report"
            );
            output.push(TerminalOutput::Skipped);
        }
    }

    ParserOutcome::Finished
}

/// DECRQTSR — Request Terminal State Report (`CSI Ps $ u`)
///
/// Recognised and never answered. The report it asks for (DECTSR) is a
/// firmware-defined string that DEC STD 070 §5.13.2 tells software not to
/// parse, and xterm, which also sends DA1 attribute 17, does not answer it
/// either. STD 070 has a terminal ignore a report request it does not
/// recognise, so [`TerminalOutput::Skipped`] is emitted for every `Ps`.
pub fn ansi_parser_inner_csi_finished_decrqtsr(
    _params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    tracing::debug!("DECRQTSR (CSI Ps $ u) intentionally ignored: no terminal state report");
    output.push(TerminalOutput::Skipped);
    ParserOutcome::Finished
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ansi_components::csi::AnsiCsiParser;

    fn parse(bytes: &[u8]) -> Vec<TerminalOutput> {
        let mut parser = AnsiCsiParser::new();
        let mut output = Vec::new();
        for &b in bytes {
            parser.ansiparser_inner_csi(b, &mut output);
        }
        output
    }

    fn request(report: PresentationStateReport) -> Vec<TerminalOutput> {
        vec![TerminalOutput::RequestPresentationStateReport(report)]
    }

    #[test]
    fn one_requests_the_cursor_information_report() {
        assert_eq!(
            parse(b"1$w"),
            request(PresentationStateReport::CursorInformation)
        );
        assert_eq!(
            parse(b"01$w"),
            request(PresentationStateReport::CursorInformation)
        );
    }

    #[test]
    fn two_requests_the_tab_stop_report() {
        assert_eq!(parse(b"2$w"), request(PresentationStateReport::TabStops));
    }

    #[test]
    fn zero_omitted_and_other_values_are_skipped() {
        for bytes in [&b"0$w"[..], b"$w", b"3$w", b"9$w", b"99$w", b";$w"] {
            assert_eq!(
                parse(bytes),
                vec![TerminalOutput::Skipped],
                "{}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn only_the_first_parameter_is_read() {
        assert_eq!(
            parse(b"1;2$w"),
            request(PresentationStateReport::CursorInformation)
        );
        assert_eq!(parse(b"2;1$w"), request(PresentationStateReport::TabStops));
        assert_eq!(parse(b"0;1$w"), vec![TerminalOutput::Skipped]);
        assert_eq!(parse(b";1$w"), vec![TerminalOutput::Skipped]);
    }

    #[test]
    fn a_sub_parameter_form_is_skipped() {
        assert_eq!(parse(b"1:2$w"), vec![TerminalOutput::Skipped]);
        assert_eq!(parse(b":1$w"), vec![TerminalOutput::Skipped]);
    }

    #[test]
    fn a_value_too_large_for_usize_is_skipped() {
        assert_eq!(
            parse(b"99999999999999999999999999$w"),
            vec![TerminalOutput::Skipped]
        );
    }

    #[test]
    fn decrqtsr_is_recognised_and_skipped_for_every_ps() {
        for bytes in [
            &b"$u"[..],
            b"0$u",
            b"1$u",
            b"2$u",
            b"1;2$u",
            b"99999999999999999999$u",
        ] {
            assert_eq!(
                parse(bytes),
                vec![TerminalOutput::Skipped],
                "{}",
                String::from_utf8_lossy(bytes)
            );
        }
    }

    #[test]
    fn the_private_forms_have_no_route() {
        // `CSI ? Ps $ w` and `CSI ? Ps $ u` are recognised but unhandled: no
        // output at all, not even `Skipped`.
        assert_eq!(parse(b"?1$w"), Vec::<TerminalOutput>::new());
        assert_eq!(parse(b"?1$u"), Vec::<TerminalOutput>::new());
    }
}
