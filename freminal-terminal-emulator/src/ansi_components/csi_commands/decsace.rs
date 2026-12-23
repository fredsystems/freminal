// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, parse_param_as};
use crate::ansi_components::tracer::lossy_sequence_for_log_bounded;
use freminal_common::buffer_states::{
    attribute_change_extent::AttributeChangeExtent, terminal_output::TerminalOutput,
};

/// DECSACE — Select Attribute Change Extent (`CSI Ps * x`)
///
/// Chooses which cells a later DECCARA changes: `Ps` = 2 selects the exact
/// rectangle, and an absent `Ps`, 0, 1 and every other value select the stream
/// of positions (VT510; xterm treats only 2 as the rectangle).
///
/// Only the first value is read; later `;`-separated values are ignored, as
/// xterm reads parameter 0 alone. A run of digits too large for `usize`
/// selects the stream, as xterm clamps it to 65535 and only 2 is the
/// rectangle. A first value that is not a number (a `:` sub-parameter) rejects
/// the sequence: [`TerminalOutput::Invalid`] is emitted and the
/// selection is left as it was.
pub fn ansi_parser_inner_csi_finished_decsace(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    let first = params.split(|b| *b == b';').next().unwrap_or_default();

    let extent = match parse_param_as::<usize>(first) {
        Ok(value) => AttributeChangeExtent::from_param(value),
        // All digits but too large for `usize`: xterm clamps the value to
        // 65535, which is not 2, so it selects the stream.
        Err(_) if first.iter().all(u8::is_ascii_digit) => AttributeChangeExtent::Stream,
        Err(_) => {
            warn!(
                "Invalid DECSACE command (CSI * x); raw params: \"{}\"",
                lossy_sequence_for_log_bounded(params)
            );
            output.push(TerminalOutput::Invalid);
            return ParserOutcome::Finished;
        }
    };

    output.push(TerminalOutput::SelectAttributeChangeExtent(extent));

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

    fn select(extent: AttributeChangeExtent) -> Vec<TerminalOutput> {
        vec![TerminalOutput::SelectAttributeChangeExtent(extent)]
    }

    #[test]
    fn decsace_two_selects_the_rectangle() {
        assert_eq!(parse(b"2*x"), select(AttributeChangeExtent::Rectangle));
    }

    #[test]
    fn decsace_zero_and_one_select_the_stream() {
        assert_eq!(parse(b"0*x"), select(AttributeChangeExtent::Stream));
        assert_eq!(parse(b"1*x"), select(AttributeChangeExtent::Stream));
    }

    #[test]
    fn decsace_other_values_select_the_stream() {
        assert_eq!(parse(b"3*x"), select(AttributeChangeExtent::Stream));
        assert_eq!(parse(b"99*x"), select(AttributeChangeExtent::Stream));
    }

    #[test]
    fn decsace_without_a_value_selects_the_stream() {
        assert_eq!(parse(b"*x"), select(AttributeChangeExtent::Stream));
    }

    #[test]
    fn decsace_ignores_values_after_the_first() {
        assert_eq!(parse(b"2;7;9*x"), select(AttributeChangeExtent::Rectangle));
        assert_eq!(parse(b"1;2*x"), select(AttributeChangeExtent::Stream));
        assert_eq!(parse(b";2*x"), select(AttributeChangeExtent::Stream));
    }

    #[test]
    fn decsace_rejects_a_first_value_that_is_not_a_number() {
        assert_eq!(parse(b"2:1*x"), vec![TerminalOutput::Invalid]);
        assert_eq!(parse(b":*x"), vec![TerminalOutput::Invalid]);
    }

    #[test]
    fn decsace_overflowing_number_selects_the_stream() {
        assert_eq!(
            parse(b"99999999999999999999999*x"),
            select(AttributeChangeExtent::Stream)
        );
    }
}
