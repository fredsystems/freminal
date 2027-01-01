// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What the footer of hints mode says, in words.

use super::{
    HintRefusal, HintStage, HintsState, LeftOutNote, OpenedOn, Question, QuestionView,
    address::MAX_CONFIRM_TARGET_BYTES,
};
use freminal_terminal_emulator::hints::HintSearch;

const HOW_TO: &str = "Type a tag to copy it. Shift on its second letter shows where a link goes, to open it. Esc leaves.";
// Both stay true for as long as they are shown: no tag is ever added.
const NOTHING_FOUND: &str = "Nothing to pick was found. Esc leaves.";
const NOTHING_LEFT: &str = "Nothing is left to pick. Esc leaves.";
const PARTLY_SEARCHED: &str = "The screen holds more than was searched.";
const QUESTION: &str = "Open this address?";
const ANSWERS: &str = "Enter opens it. Esc leaves.";
/// Said in place of a question that the pane has no room for.
const TOO_SMALL: &str = "The pane is too small to show the address. Esc leaves.";
/// Said in place of a question that something is over.
const COVERED: &str = "Something covers the address, so it will not be opened. Esc leaves.";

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
        HintStage::Confirming(question) => match question.view {
            QuestionView::NotDrawn | QuestionView::Asked(_) => asking(question),
            QuestionView::TooSmall => TOO_SMALL.to_owned(),
            QuestionView::Covered => COVERED.to_owned(),
        },
        HintStage::Choosing => choosing(state),
    }
}

/// The question in full, with the address and the answers to it.
pub(super) fn asking(question: &Question) -> String {
    let shown = &question.shown;
    let cut = if shown.cut == 0 {
        String::new()
    } else {
        format!("\n(and {} more characters)", shown.cut)
    };
    format!("{QUESTION}\n{}{cut}\n{ANSWERS}", shown.text)
}

fn choosing(state: &HintsState) -> String {
    let refused = state
        .refusal()
        .map(|refusal| format!("Not opened: {}.", reason(refusal)));
    if state.tagged().is_empty() {
        // With no tags there is no letter to take back and nothing to count.
        let nothing = match state.opened_on {
            OpenedOn::Nothing => NOTHING_FOUND,
            OpenedOn::Targets => NOTHING_LEFT,
        };
        return std::iter::once(nothing.to_owned())
            .chain(refused)
            .collect::<Vec<_>>()
            .join("\n");
    }
    let mut lines = vec![HOW_TO.to_owned()];
    if let Some(letter) = state.typed() {
        lines.push(format!("First letter: {letter}. Backspace takes it back."));
    }
    lines.extend(refused);
    if state.left_out == LeftOutNote::Current {
        match state.search() {
            HintSearch::Complete if state.untagged() > 0 => {
                lines.push(format!("{} more have no tag.", state.untagged()));
            }
            HintSearch::Complete => {}
            HintSearch::Incomplete => lines.push(PARTLY_SEARCHED.to_owned()),
        }
    }
    lines.join("\n")
}

fn reason(refusal: HintRefusal) -> String {
    match refusal {
        HintRefusal::TooLongToShow => {
            format!("where it goes is over {MAX_CONFIRM_TARGET_BYTES} bytes, too long to show")
        }
        HintRefusal::Link(link) => link.words().to_owned(),
    }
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
        let mut state = HintsState::open(find_hints(&snapshot), &snapshot, |_| true);
        state.tags_drawn();
        state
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
    fn it_says_that_nothing_was_found() {
        let mut state = opened(40, 4, "hello");
        state.search = HintSearch::Incomplete;
        assert_eq!(footer_text(&state), NOTHING_FOUND);
    }

    #[test]
    fn once_the_tags_have_gone_it_says_only_that_and_a_refusal() {
        let mut state = opened(40, 4, "1234");
        typed(&mut state, HintKey::Letter('a', HintShift::Up));
        state.tagged.clear();
        state.untagged = 7;
        for search in [HintSearch::Complete, HintSearch::Incomplete] {
            state.search = search;
            assert_eq!(footer_text(&state), NOTHING_LEFT, "{search:?}");
        }
        state.refusal = Some(HintRefusal::TooLongToShow);
        assert_eq!(
            footer_text(&state),
            format!(
                "{NOTHING_LEFT}\nNot opened: {}.",
                reason(HintRefusal::TooLongToShow)
            )
        );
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
    fn what_was_left_out_is_not_said_of_a_screen_that_has_changed() {
        let numbers: Vec<String> = (1000..1680).map(|n| n.to_string()).collect();
        for search in [HintSearch::Complete, HintSearch::Incomplete] {
            for change in ["\x1b[1;1Hgone", "\x1b[?1049h", "reflow"] {
                let context = format!("{search:?}, {change:?}");
                let (mut emu, _rx) = TerminalEmulator::new_headless(None);
                let _ = emu.set_win_size(160, 30, 8, 16);
                emu.handle_incoming_data(numbers.join(" ").as_bytes());
                let snapshot = emu.build_snapshot();
                let mut found = find_hints(&snapshot);
                found.search = search;
                let mut state = HintsState::open(found, &snapshot, |_| true);
                let note = match search {
                    HintSearch::Complete => "4 more have no tag.",
                    HintSearch::Incomplete => PARTLY_SEARCHED,
                };
                state.follow(&snapshot);
                assert_eq!(
                    footer_text(&state),
                    format!("{HOW_TO}\n{note}"),
                    "{context}"
                );

                if change == "reflow" {
                    let _ = emu.set_win_size(100, 30, 8, 16);
                } else {
                    emu.handle_incoming_data(change.as_bytes());
                }
                state.follow(&emu.build_snapshot());
                let said = footer_text(&state);
                assert!(!said.contains(note), "{context}: {said}");
                assert_ne!(said, format!("{HOW_TO}\n{note}"), "{context}");
            }
        }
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
