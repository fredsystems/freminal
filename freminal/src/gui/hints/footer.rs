// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the footer of hints mode says, in words.

use super::{HintRefusal, HintStage, HintsState, address::MAX_CONFIRM_TARGET_BYTES};
use crate::gui::link_open::LinkRefusal;
use freminal_terminal_emulator::hints::HintSearch;

const HOW_TO: &str = "Type a tag to copy it. Shift on its second letter opens a link. Esc leaves.";
const NOTHING: &str = "Nothing on the screen can be picked. Esc leaves.";
const PARTLY_SEARCHED: &str = "The screen holds more than was searched.";
const QUESTION: &str = "Open this address?";
const ANSWERS: &str = "Enter opens it. Esc leaves.";
/// Said in place of a question that the pane has no room for.
pub(super) const TOO_SMALL: &str = "The pane is too small to show the address. Esc leaves.";

/// The side of the pane the footer is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FooterSide {
    /// At the top.
    Top,
    /// At the bottom.
    Bottom,
}

impl FooterSide {
    /// The side across the pane from this one.
    pub(super) const fn other(self) -> Self {
        match self {
            Self::Top => Self::Bottom,
            Self::Bottom => Self::Top,
        }
    }
}

/// The footer's text, a line to each thing said.
pub(super) fn footer_text(state: &HintsState) -> String {
    match state.stage() {
        HintStage::Confirming(question) => {
            let shown = &question.shown;
            let cut = if shown.cut == 0 {
                String::new()
            } else {
                format!("\n(and {} more characters)", shown.cut)
            };
            format!("{QUESTION}\n{}{cut}\n{ANSWERS}", shown.text)
        }
        HintStage::Choosing => choosing(state),
    }
}

fn choosing(state: &HintsState) -> String {
    let mut lines = Vec::new();
    if state.tagged().is_empty() {
        lines.push(NOTHING.to_owned());
    } else {
        lines.push(HOW_TO.to_owned());
    }
    if let Some(letter) = state.typed() {
        lines.push(format!("First letter: {letter}. Backspace takes it back."));
    }
    if let Some(refusal) = state.refusal() {
        lines.push(format!("Not opened: {}.", reason(refusal)));
    }
    match state.search() {
        HintSearch::Complete if state.untagged() > 0 => {
            lines.push(format!("{} more have no tag.", state.untagged()));
        }
        HintSearch::Complete => {}
        HintSearch::Incomplete => lines.push(PARTLY_SEARCHED.to_owned()),
    }
    lines.join("\n")
}

fn reason(refusal: HintRefusal) -> String {
    let link = match refusal {
        HintRefusal::TooLongToShow => {
            return format!(
                "where it goes is over {MAX_CONFIRM_TARGET_BYTES} bytes, too long to show"
            );
        }
        HintRefusal::Link(link) => link,
    };
    match link {
        LinkRefusal::NotAUrl => "it is not a well-formed address",
        LinkRefusal::SchemeNotAllowed => "links of this kind are never opened",
        LinkRefusal::RemoteFileHost => "it names a file on another machine",
        LinkRefusal::UncPath => "it names a network share",
        LinkRefusal::ExecutableTarget => "opening it could run a program",
        LinkRefusal::MailtoAttachment => "it asks the mail program to attach a file",
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use freminal_terminal_emulator::{hints::find_hints, interface::TerminalEmulator};

    use super::super::{HintInput, HintKey, HintPress, HintShift};
    use super::*;

    fn opened(width: usize, height: usize, output: &str) -> HintsState {
        let (mut emu, _rx) = TerminalEmulator::new_headless(None);
        let _ = emu.set_win_size(width, height, 8, 16);
        emu.handle_incoming_data(output.as_bytes());
        let snapshot = emu.build_snapshot();
        HintsState::open(find_hints(&snapshot), &snapshot, |_| true)
    }

    fn typed(state: &mut HintsState, key: HintKey) {
        let _ = state.handle(HintInput {
            key,
            press: HintPress::First,
        });
    }

    fn link(address: &str) -> String {
        format!("\x1b]8;;{address}\x1b\\here\x1b]8;;\x1b\\")
    }

    #[test]
    fn it_says_how_to_copy_open_and_leave() {
        assert_eq!(footer_text(&opened(40, 4, "1234")), HOW_TO);
    }

    #[test]
    fn it_says_that_nothing_can_be_picked() {
        assert_eq!(footer_text(&opened(40, 4, "hello")), NOTHING);
    }

    #[test]
    fn it_names_the_first_letter_once_typed_and_drops_it_on_backspace() {
        let mut state = opened(40, 4, "1234");
        typed(&mut state, HintKey::Letter('a', HintShift::Up));
        assert_eq!(
            footer_text(&state),
            format!("{HOW_TO}\nFirst letter: a. Backspace takes it back.")
        );
        typed(&mut state, HintKey::Backspace);
        assert_eq!(footer_text(&state), HOW_TO);
    }

    #[test]
    fn it_gives_each_refusal_in_words() {
        let too_long = format!("https://{}", "a".repeat(MAX_CONFIRM_TARGET_BYTES));
        for (address, words) in [
            ("gopher://a.example", "links of this kind are never opened"),
            (too_long.as_str(), "too long to show"),
        ] {
            let mut state = opened(40, 4, &link(address));
            typed(&mut state, HintKey::Letter('a', HintShift::Up));
            typed(&mut state, HintKey::Letter('a', HintShift::Down));
            let text = footer_text(&state);
            assert!(text.contains("\nNot opened: "), "{text}");
            assert!(text.contains(words), "{text}");
        }
    }

    #[test]
    fn after_a_complete_search_it_counts_what_has_no_tag() {
        let numbers: Vec<String> = (1000..1680).map(|n| n.to_string()).collect();
        let state = opened(160, 30, &numbers.join(" "));
        assert_eq!(state.search(), HintSearch::Complete, "setup");
        assert_eq!(
            footer_text(&state),
            format!("{HOW_TO}\n4 more have no tag.")
        );
    }

    #[test]
    fn after_an_incomplete_search_it_gives_no_number() {
        let mut state = opened(160, 30, "1234");
        state.search = HintSearch::Incomplete;
        state.untagged = 7;
        assert_eq!(footer_text(&state), format!("{HOW_TO}\n{PARTLY_SEARCHED}"));
    }

    #[test]
    fn while_confirming_it_shows_the_address_and_the_two_answers() {
        let long = format!("https://a.example/{}", "b".repeat(600));
        let (shown, cut) = long.split_at(MAX_CONFIRM_TARGET_BYTES);
        for (address, middle) in [
            (
                "https://a.example/x".to_owned(),
                "https://a.example/x".to_owned(),
            ),
            (
                long.clone(),
                format!("{shown}\n(and {} more characters)", cut.len()),
            ),
        ] {
            let mut state = opened(40, 4, &link(&address));
            typed(&mut state, HintKey::Letter('a', HintShift::Up));
            typed(&mut state, HintKey::Letter('a', HintShift::Down));
            assert_eq!(
                footer_text(&state),
                format!("{QUESTION}\n{middle}\n{ANSWERS}")
            );
        }
    }
}
