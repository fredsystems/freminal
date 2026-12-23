// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use crate::ansi::{ParserOutcome, parse_param_as};
use crate::ansi_components::tracer::escape_sequence_for_log;
use crate::error::ParserFailures;
use freminal_common::buffer_states::terminal_output::TerminalOutput;

/// Unscroll (`CSI Ps + T`, kitty)
///
/// Scroll the scroll region down by Ps lines (default = 1), filling the new
/// top lines from the scrollback instead of with blanks. The parameter rules
/// are those of SD (`CSI Ps T`): a missing or zero Ps means 1.
pub fn ansi_parser_inner_csi_finished_unscroll(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    let Ok(param) = parse_param_as::<usize>(params) else {
        warn!(
            "Invalid unscroll command (CSI + T); raw params: \"{}\"",
            escape_sequence_for_log(params)
        );
        output.push(TerminalOutput::Invalid);

        return ParserOutcome::InvalidParserFailure(ParserFailures::UnhandledUnscrollCommand(
            format!("{params:?}"),
        ));
    };

    let param = match param {
        Some(0 | 1) | None => 1,
        Some(n) => n,
    };

    output.push(TerminalOutput::Unscroll(param));

    ParserOutcome::Finished
}
