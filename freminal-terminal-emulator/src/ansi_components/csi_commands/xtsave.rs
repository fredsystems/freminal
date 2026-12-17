// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! XTSAVE (`CSI ? Pm s`) and XTRESTORE (`CSI ? Pm r`).
//!
//! With modes listed, each is looked up as DECSET would look it up and mapped
//! to the save-slot value it names (xterm's `savemodes()` / `restoremodes()` in
//! `charproc.c`). Codes the list form ignores are dropped, and a code naming a
//! value already listed is dropped too, so the list holds each value once and
//! is never longer than the number of save-slot values. With no modes listed,
//! the sequence acts on kitty's side-effect-free set (kitty's misc-protocol
//! page, "Simple save/restore of all terminal modes").

use freminal_common::buffer_states::{
    mode::SetMode,
    terminal_output::TerminalOutput,
    xtsave::{SavedModeKey, XtModeSelection},
};

use super::dec_modes::push_split_mode_params;
use crate::ansi::ParserOutcome;

/// XTSAVE: emit [`TerminalOutput::SaveModes`].
pub fn ansi_parser_inner_csi_finished_xtsave(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    output.push(TerminalOutput::SaveModes(parse_selection(params)));
    ParserOutcome::Finished
}

/// XTRESTORE: emit [`TerminalOutput::RestoreModes`].
pub fn ansi_parser_inner_csi_finished_xtrestore(
    params: &[u8],
    output: &mut Vec<TerminalOutput>,
) -> ParserOutcome {
    output.push(TerminalOutput::RestoreModes(parse_selection(params)));
    ParserOutcome::Finished
}

/// Parse the parameter string (with its `?` prefix) into the modes selected.
fn parse_selection(params: &[u8]) -> XtModeSelection {
    let body = params.strip_prefix(b"?").unwrap_or(params);
    if body.is_empty() {
        return XtModeSelection::SideEffectFree;
    }

    let mut modes = Vec::new();
    push_split_mode_params(params, SetMode::DecSet, &mut modes);

    let mut keys: Vec<SavedModeKey> = Vec::new();
    for output in &modes {
        let TerminalOutput::Mode(mode) = output else {
            continue;
        };
        if let Some(key) = SavedModeKey::from_listed_mode(mode)
            && !keys.contains(&key)
        {
            keys.push(key);
        }
    }
    XtModeSelection::Listed(keys)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save(params: &[u8]) -> Vec<TerminalOutput> {
        let mut output = Vec::new();
        let outcome = ansi_parser_inner_csi_finished_xtsave(params, &mut output);
        assert_eq!(outcome, ParserOutcome::Finished);
        output
    }

    fn restore(params: &[u8]) -> Vec<TerminalOutput> {
        let mut output = Vec::new();
        let outcome = ansi_parser_inner_csi_finished_xtrestore(params, &mut output);
        assert_eq!(outcome, ParserOutcome::Finished);
        output
    }

    fn listed(keys: &[SavedModeKey]) -> XtModeSelection {
        XtModeSelection::Listed(keys.to_vec())
    }

    #[test]
    fn bare_form_selects_the_side_effect_free_set() {
        assert_eq!(
            save(b"?"),
            [TerminalOutput::SaveModes(XtModeSelection::SideEffectFree)]
        );
        assert_eq!(
            restore(b"?"),
            [TerminalOutput::RestoreModes(
                XtModeSelection::SideEffectFree
            )]
        );
    }

    #[test]
    fn single_mode() {
        assert_eq!(
            save(b"?25"),
            [TerminalOutput::SaveModes(listed(&[
                SavedModeKey::CursorVisible
            ]))]
        );
        assert_eq!(
            restore(b"?6"),
            [TerminalOutput::RestoreModes(listed(&[
                SavedModeKey::Origin
            ]))]
        );
    }

    #[test]
    fn multiple_modes_keep_their_order() {
        assert_eq!(
            save(b"?1049;2004;1"),
            [TerminalOutput::SaveModes(listed(&[
                SavedModeKey::AlternateScreen,
                SavedModeKey::BracketedPaste,
                SavedModeKey::CursorKeys,
            ]))]
        );
    }

    #[test]
    fn unknown_and_ignored_modes_are_dropped() {
        assert_eq!(
            save(b"?9999;8;25;2"),
            [TerminalOutput::SaveModes(listed(&[
                SavedModeKey::CursorVisible
            ]))]
        );
        // A list of nothing but ignored codes acts on nothing, as in xterm.
        assert_eq!(save(b"?9999"), [TerminalOutput::SaveModes(listed(&[]))]);
        assert_eq!(save(b"?;"), [TerminalOutput::SaveModes(listed(&[]))]);
    }

    #[test]
    fn duplicates_and_codes_sharing_a_value_appear_once() {
        assert_eq!(
            restore(b"?25;1000;25;1003;1002"),
            [TerminalOutput::RestoreModes(listed(&[
                SavedModeKey::CursorVisible,
                SavedModeKey::MouseTracking,
            ]))]
        );
    }
}
