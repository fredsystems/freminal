// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The xterm colour-stack sequences: `XTPUSHCOLORS` (`CSI Pm # P`),
//! `XTPOPCOLORS` (`CSI Pm # Q`) and `XTREPORTCOLORS` (`CSI # R`).
//!
//! The parser only classifies the request. The stack itself, and the reply to
//! the report, belong to the handler.

use crate::ansi::ParserOutcome;
use freminal_common::buffer_states::{
    color_stack::{ColorStackIndex, ColorStackSlot},
    terminal_output::TerminalOutput,
};

/// The most parameters of one push or pop that are examined.
///
/// More than the ten slots plus the default form is never meaningful, and the
/// cap bounds the work one sequence can cause. Parameters beyond it are
/// ignored.
const MAX_COLOR_STACK_PARAMS: usize = 16;

/// The longest digit run (after leading zeros) that can name a slot or the
/// default. A longer run is above every slot and is dropped without parsing.
const MAX_SLOT_DIGITS: usize = 5;

/// What one parameter of a push or pop asks for.
enum ParamTarget {
    /// The default, or an explicit slot.
    Index(ColorStackIndex),
    /// A number above the last slot: xterm ignores it.
    OutOfRange,
}

/// XTPUSHCOLORS: emit one [`TerminalOutput::PushColors`] per parameter.
pub fn ansi_parser_inner_csi_finished_xtpushcolors(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    push_indices(params, TerminalOutput::PushColors, output)
}

/// XTPOPCOLORS: emit one [`TerminalOutput::PopColors`] per parameter.
pub fn ansi_parser_inner_csi_finished_xtpopcolors(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    push_indices(params, TerminalOutput::PopColors, output)
}

/// XTREPORTCOLORS: emit [`TerminalOutput::ReportColorStack`]. Parameters are
/// ignored.
pub fn ansi_parser_inner_csi_finished_xtreportcolors(
    _params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    output.push(TerminalOutput::ReportColorStack);
    ParserOutcome::Finished
}

/// Parse `params` and emit `make(index)` for each addressed position, in
/// order. A malformed parameter makes the whole sequence
/// [`TerminalOutput::Invalid`] and emits nothing else.
fn push_indices(
    params: &[u8],
    make: fn(ColorStackIndex) -> TerminalOutput,
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    if params.is_empty() {
        output.push(make(ColorStackIndex::Top));
        return ParserOutcome::Finished;
    }

    let mut indices = Vec::new();
    for field in params.split(|&b| b == b';').take(MAX_COLOR_STACK_PARAMS) {
        match parse_param(field) {
            Some(ParamTarget::Index(index)) => indices.push(index),
            Some(ParamTarget::OutOfRange) => {}
            None => {
                output.push(TerminalOutput::Invalid);
                return ParserOutcome::Finished;
            }
        }
    }

    output.extend(indices.into_iter().map(make));
    ParserOutcome::Finished
}

/// Classify one parameter. `None` means it is not a plain decimal number.
fn parse_param(field: &[u8]) -> Option<ParamTarget> {
    if !field.iter().all(u8::is_ascii_digit) {
        return None;
    }

    let start = field.iter().position(|&b| b != b'0').unwrap_or(field.len());
    let digits = field.get(start..).unwrap_or_default();
    if digits.is_empty() {
        return Some(ParamTarget::Index(ColorStackIndex::Top));
    }
    if digits.len() > MAX_SLOT_DIGITS {
        return Some(ParamTarget::OutOfRange);
    }

    let value = digits
        .iter()
        .fold(0_u32, |acc, &b| acc * 10 + u32::from(b - b'0'));
    let slot = u16::try_from(value).ok().and_then(ColorStackSlot::new);
    Some(slot.map_or(ParamTarget::OutOfRange, |slot| {
        ParamTarget::Index(ColorStackIndex::Slot(slot))
    }))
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

    fn slot(n: u16) -> ColorStackIndex {
        ColorStackIndex::Slot(ColorStackSlot::new(n).expect("slot in range"))
    }

    fn push(index: ColorStackIndex) -> TerminalOutput {
        TerminalOutput::PushColors(index)
    }

    fn pop(index: ColorStackIndex) -> TerminalOutput {
        TerminalOutput::PopColors(index)
    }

    #[test]
    fn bare_push_is_top() {
        assert_eq!(parse(b"#P"), [push(ColorStackIndex::Top)]);
    }

    #[test]
    fn zero_push_is_top() {
        assert_eq!(parse(b"0#P"), [push(ColorStackIndex::Top)]);
    }

    #[test]
    fn slot_push() {
        assert_eq!(parse(b"3#P"), [push(slot(3))]);
    }

    #[test]
    fn several_parameters_apply_in_order() {
        assert_eq!(
            parse(b"1;0;10#P"),
            [push(slot(1)), push(ColorStackIndex::Top), push(slot(10))]
        );
    }

    #[test]
    fn empty_parameter_is_top() {
        assert_eq!(parse(b";2#P"), [push(ColorStackIndex::Top), push(slot(2))]);
    }

    #[test]
    fn slot_above_ten_is_dropped() {
        assert_eq!(parse(b"11#P"), []);
    }

    #[test]
    fn pop_drops_out_of_range_and_keeps_the_rest() {
        assert_eq!(parse(b"3;11;4#Q"), [pop(slot(3)), pop(slot(4))]);
    }

    #[test]
    fn bare_pop_is_top() {
        assert_eq!(parse(b"#Q"), [pop(ColorStackIndex::Top)]);
    }

    #[test]
    fn sub_parameters_are_invalid() {
        assert_eq!(parse(b"1:2#P"), [TerminalOutput::Invalid]);
    }

    #[test]
    fn invalid_parameter_discards_the_valid_ones() {
        assert_eq!(parse(b"1;2;1:2#Q"), [TerminalOutput::Invalid]);
    }

    #[test]
    fn at_most_sixteen_parameters_are_examined() {
        let params = vec!["1"; 20].join(";");
        let mut bytes = params.into_bytes();
        bytes.extend_from_slice(b"#P");
        assert_eq!(parse(&bytes), vec![push(slot(1)); MAX_COLOR_STACK_PARAMS]);
    }

    #[test]
    fn a_bad_parameter_past_the_cap_is_ignored() {
        let mut bytes = vec![b'1'; 1];
        for _ in 1..MAX_COLOR_STACK_PARAMS {
            bytes.extend_from_slice(b";1");
        }
        bytes.extend_from_slice(b";1:2#P");
        assert_eq!(parse(&bytes).len(), MAX_COLOR_STACK_PARAMS);
    }

    #[test]
    fn leading_zeros_do_not_change_the_slot() {
        assert_eq!(parse(b"00000000003#P"), [push(slot(3))]);
    }

    #[test]
    fn huge_numbers_are_dropped_without_overflow() {
        assert_eq!(parse(b"99999999999#P"), []);
        assert_eq!(parse(b"65536#P"), []);
        assert_eq!(parse(b"99999#Q"), []);
    }

    #[test]
    fn report_ignores_parameters() {
        assert_eq!(parse(b"#R"), [TerminalOutput::ReportColorStack]);
        assert_eq!(parse(b"5#R"), [TerminalOutput::ReportColorStack]);
    }

    #[test]
    fn prefixed_forms_stay_unhandled() {
        assert_eq!(parse(b"?#P"), []);
        assert_eq!(parse(b">#P"), []);
    }

    #[test]
    fn other_hash_finals_stay_unhandled() {
        assert_eq!(parse(b"#S"), []);
    }

    #[test]
    fn plain_p_is_still_dch() {
        let output = parse(b"2P");
        assert!(
            matches!(output.as_slice(), [TerminalOutput::Delete(_)]),
            "got: {output:?}"
        );
    }
}
