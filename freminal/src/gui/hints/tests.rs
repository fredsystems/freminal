// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::collections::HashSet;
use std::fmt::Write as _;

use freminal_terminal_emulator::{hints::find_hints, interface::TerminalEmulator};

use super::*;

const HOME_ROW: &str = "asdfghjkl";

fn emulator(width: usize, height: usize, output: &str) -> TerminalEmulator {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(width, height, 8, 16);
    emu.handle_incoming_data(output.as_bytes());
    emu
}

fn feed(emu: &mut TerminalEmulator, output: &str) -> TerminalSnapshot {
    emu.handle_incoming_data(output.as_bytes());
    emu.build_snapshot()
}

/// The mode, with its tags drawn.
fn open(snapshot: &TerminalSnapshot) -> HintsState {
    let mut state = HintsState::open(find_hints(snapshot), snapshot, |_| true);
    state.tags_drawn();
    state
}

/// An emulator showing `output`, and the mode opened on it.
fn opened(output: &str) -> (TerminalEmulator, TerminalSnapshot, HintsState) {
    let mut emu = emulator(60, 6, output);
    let snapshot = emu.build_snapshot();
    let state = open(&snapshot);
    (emu, snapshot, state)
}

/// Text linked to `address` with OSC 8.
fn link(address: &str, text: &str) -> String {
    format!("\x1b]8;;{address}\x1b\\{text}\x1b]8;;\x1b\\")
}

/// A screen of the numbers from 1000 up, `count` of them, and the mode on it.
fn numbers(count: usize) -> HintsState {
    let mut output = String::new();
    for n in 0..count {
        if n > 0 {
            output.push_str(if n % 30 == 0 { "\r\n" } else { " " });
        }
        write!(output, "{}", 1000 + n).unwrap();
    }
    let snapshot = emulator(160, count / 30 + 2, &output).build_snapshot();
    let found = find_hints(&snapshot);
    assert_eq!(found.targets.len(), count, "setup: every number is found");
    HintsState::open(found, &snapshot, |_| true)
}

/// `(tag, shown)` of the targets with a tag, from the top down.
fn tags(state: &HintsState) -> Vec<(String, String)> {
    state
        .tagged()
        .iter()
        .map(|t| {
            (
                format!("{}{}", t.tag.first(), t.tag.second()),
                t.target.shown.clone(),
            )
        })
        .collect()
}

fn pairs(expected: &[(&str, &str)]) -> Vec<(String, String)> {
    expected
        .iter()
        .map(|&(tag, shown)| (tag.to_owned(), shown.to_owned()))
        .collect()
}

fn first_press(state: &mut HintsState, key: HintKey) -> HintEffect {
    state.handle(HintInput {
        key,
        press: HintPress::First,
    })
}

fn repeat(state: &mut HintsState, key: HintKey) -> HintEffect {
    state.handle(HintInput {
        key,
        press: HintPress::Repeat,
    })
}

fn key(letter: char) -> HintKey {
    HintKey::Letter(letter, HintShift::Up)
}

fn shifted(letter: char) -> HintKey {
    HintKey::Letter(letter, HintShift::Down)
}

/// Type the tag `aa`, the second letter with `shift`.
fn pick_aa(state: &mut HintsState, shift: HintShift) -> HintEffect {
    assert_eq!(first_press(state, key('a')), HintEffect::Stay);
    assert_eq!(state.typed(), Some('a'), "setup: the first letter is typed");
    first_press(state, HintKey::Letter('a', shift))
}

/// The mode on one link, waiting for Enter.
fn confirming() -> (TerminalEmulator, TerminalSnapshot, HintsState) {
    let (emu, snapshot, mut state) = opened(&link("https://real.example/x", "harmless text"));
    assert_eq!(pick_aa(&mut state, HintShift::Down), HintEffect::Stay);
    assert_confirming(&state, "https://real.example/x");
    state.question_drawn(QuestionView::Asked(Rect::ZERO));
    (emu, snapshot, state)
}

fn assert_confirming(state: &HintsState, address: &str) {
    let HintStage::Confirming(question) = state.stage() else {
        panic!("not confirming: {:?}", state.stage());
    };
    assert_eq!(question.address.url, address);
}

// ── Tags ────────────────────────────────────────────────────────────────

#[test]
fn the_tag_letters_are_the_alphabet_with_the_home_row_first() {
    let letters: HashSet<char> = TAG_LETTERS.into_iter().collect();
    assert_eq!(letters.len(), 26);
    assert!(letters.iter().all(char::is_ascii_lowercase));
    assert_eq!(String::from_iter(&TAG_LETTERS[..9]), HOME_ROW);
    assert_eq!(MAX_HINT_TAGS, 676);
}

#[test]
fn a_screen_without_targets_has_no_tags_and_stays_open() {
    let (mut emu, _, mut state) = opened("nothing here");
    assert_eq!(tags(&state), pairs(&[]));
    assert_eq!(state.untagged(), 0);
    assert_eq!(first_press(&mut state, key('a')), HintEffect::Stay);
    assert_eq!(state.typed(), None);
    let next = feed(&mut emu, " and 12345 arrives");
    state.follow(&next);
    assert_eq!(state.looks, 1, "setup: the change was looked at");
    assert_eq!(tags(&state), pairs(&[]), "no tag is ever added");
}

#[test]
fn one_target_is_tagged_with_the_first_letter_twice() {
    let state = numbers(1);
    assert_eq!(tags(&state), pairs(&[("aa", "1000")]));
    assert_eq!(state.untagged(), 0);
}

#[test]
fn tags_go_to_the_targets_from_the_last_one_up() {
    let (_, _, state) = opened("1111 2222\r\n3333\r\n4444 5555");
    assert_eq!(
        tags(&state),
        pairs(&[
            ("ss", "1111"),
            ("sa", "2222"),
            ("ad", "3333"),
            ("as", "4444"),
            ("aa", "5555"),
        ])
    );
}

#[test]
fn up_to_81_targets_need_the_home_row_alone_and_82_need_one_more_letter() {
    for (count, letters) in [
        (2, "as"),
        (4, "as"),
        (5, "asd"),
        (81, HOME_ROW),
        (82, "asdfghjklq"),
        (676, "asdfghjklqwertyuiopzxcvbnm"),
    ] {
        let state = numbers(count);
        assert_eq!(state.tagged().len(), count);
        assert_eq!(state.untagged(), 0);
        let unique: HashSet<(char, char)> = state
            .tagged()
            .iter()
            .map(|t| (t.tag.first(), t.tag.second()))
            .collect();
        assert_eq!(unique.len(), count, "tags are unique for {count}");
        let used: HashSet<char> = unique
            .iter()
            .flat_map(|&pair| <[char; 2]>::from(pair))
            .collect();
        assert_eq!(used, letters.chars().collect(), "letters for {count}");
    }
}

#[test]
fn past_676_targets_the_topmost_get_no_tag_and_are_counted() {
    let state = numbers(677);
    assert_eq!(state.tagged().len(), 676);
    assert_eq!(state.untagged(), 1);
    assert_eq!(state.tagged()[0].target.shown, "1001", "1000 has none");
    let last = state.tagged().last().unwrap();
    assert_eq!(last.target.shown, "1676");
    assert_eq!((last.tag.first(), last.tag.second()), ('a', 'a'));
}

#[test]
fn a_target_that_may_not_be_labelled_takes_no_tag_and_is_not_counted() {
    let snapshot = emulator(60, 6, "1111 2222 3333").build_snapshot();
    let state = HintsState::open(find_hints(&snapshot), &snapshot, |t| t.shown != "3333");
    assert_eq!(tags(&state), pairs(&[("as", "1111"), ("aa", "2222")]));
    assert_eq!(state.untagged(), 0);
}

#[test]
fn an_incomplete_search_is_passed_on() {
    let snapshot = emulator(60, 6, "1111").build_snapshot();
    let mut found = find_hints(&snapshot);
    assert_eq!(open(&snapshot).search(), HintSearch::Complete);
    found.search = HintSearch::Incomplete;
    let state = HintsState::open(found, &snapshot, |_| true);
    assert_eq!(state.search(), HintSearch::Incomplete);
}

// ── Keys ────────────────────────────────────────────────────────────────

#[test]
fn two_letters_pick_a_target_in_either_case() {
    for (first, second) in [('a', 's'), ('A', 'S'), ('a', 'S'), ('A', 's')] {
        let (_, _, mut state) = opened("1111 2222");
        assert_eq!(first_press(&mut state, key(first)), HintEffect::Stay);
        assert_eq!(state.typed(), Some('a'));
        assert_eq!(
            first_press(&mut state, key(second)),
            HintEffect::Copy("1111".into())
        );
    }
}

#[test]
fn a_letter_that_fits_no_tag_does_nothing() {
    let (_, _, mut state) = opened("1111 2222");
    for letter in ['s', 'z', '1', 'é'] {
        assert_eq!(first_press(&mut state, key(letter)), HintEffect::Stay);
        assert_eq!(state.typed(), None, "{letter} starts no tag");
    }
    assert_eq!(first_press(&mut state, key('a')), HintEffect::Stay);
    for letter in ['d', 'z', '1'] {
        assert_eq!(first_press(&mut state, key(letter)), HintEffect::Stay);
        assert_eq!(state.typed(), Some('a'), "{letter} ends no tag");
    }
    assert_eq!(
        first_press(&mut state, key('a')),
        HintEffect::Copy("2222".into())
    );
}

#[test]
fn backspace_takes_the_first_letter_back() {
    let (_, _, mut state) = opened("1111 2222");
    assert_eq!(
        first_press(&mut state, HintKey::Backspace),
        HintEffect::Stay
    );
    first_press(&mut state, key('a'));
    assert_eq!(state.typed(), Some('a'), "setup");
    assert_eq!(
        first_press(&mut state, HintKey::Backspace),
        HintEffect::Stay
    );
    assert_eq!(state.typed(), None);
    assert_eq!(first_press(&mut state, key('a')), HintEffect::Stay);
    assert_eq!(state.typed(), Some('a'));
}

#[test]
fn escape_closes_in_both_stages() {
    let (_, _, mut state) = opened("1111");
    assert_eq!(first_press(&mut state, HintKey::Escape), HintEffect::Close);
    first_press(&mut state, key('a'));
    assert_eq!(first_press(&mut state, HintKey::Escape), HintEffect::Close);
    let (_, _, mut state) = confirming();
    assert_eq!(first_press(&mut state, HintKey::Escape), HintEffect::Close);
}

#[test]
fn enter_does_nothing_while_choosing() {
    let (_, _, mut state) = opened("1111");
    first_press(&mut state, key('a'));
    assert_eq!(first_press(&mut state, HintKey::Enter), HintEffect::Stay);
    assert_eq!(state.typed(), Some('a'));
}

#[test]
fn enter_answers_only_a_question_the_last_frame_showed() {
    let (_, _, mut state) = confirming();
    for view in [
        QuestionView::NotDrawn,
        QuestionView::TooSmall,
        QuestionView::Covered,
        QuestionView::Asked(Rect::ZERO),
        QuestionView::Covered,
    ] {
        state.question_drawn(view);
        let effect = first_press(&mut state, HintKey::Enter);
        let opened = matches!(effect, HintEffect::Open(_));
        assert_eq!(opened, matches!(view, QuestionView::Asked(_)), "{view:?}");
        assert_confirming(&state, "https://real.example/x");
    }
}

#[test]
fn a_question_no_frame_has_drawn_is_not_answered() {
    let (_, _, mut state) = opened(&link("https://real.example/x", "harmless text"));
    assert_eq!(pick_aa(&mut state, HintShift::Down), HintEffect::Stay);
    assert_confirming(&state, "https://real.example/x");
    assert_eq!(first_press(&mut state, HintKey::Enter), HintEffect::Stay);
}

#[test]
fn a_repeat_does_nothing_while_choosing() {
    let (_, _, mut state) = opened("1111");
    assert_eq!(repeat(&mut state, key('a')), HintEffect::Stay);
    assert_eq!(state.typed(), None);
    first_press(&mut state, key('a'));
    for held in [
        key('a'),
        shifted('a'),
        HintKey::Backspace,
        HintKey::Enter,
        HintKey::Escape,
    ] {
        assert_eq!(repeat(&mut state, held), HintEffect::Stay, "{held:?}");
        assert_eq!(state.typed(), Some('a'), "{held:?}");
    }
    assert_eq!(
        first_press(&mut state, key('a')),
        HintEffect::Copy("1111".into())
    );
}

#[test]
fn a_repeat_neither_confirms_nor_cancels() {
    let (_, _, mut state) = confirming();
    for held in [HintKey::Enter, HintKey::Escape] {
        assert_eq!(repeat(&mut state, held), HintEffect::Stay, "{held:?}");
    }
    assert_eq!(
        first_press(&mut state, HintKey::Enter),
        HintEffect::Open("https://real.example/x".into())
    );
}

#[test]
fn only_enter_and_escape_act_while_confirming() {
    let (_, _, mut state) = confirming();
    assert_eq!(state.typed(), None);
    for other in [key('a'), shifted('a'), HintKey::Backspace] {
        assert_eq!(first_press(&mut state, other), HintEffect::Stay);
        assert_confirming(&state, "https://real.example/x");
        assert_eq!(state.typed(), None);
    }
}

#[test]
fn shift_on_the_first_letter_does_not_open() {
    let (_, _, mut state) = opened("https://example.com/a");
    assert_eq!(first_press(&mut state, shifted('a')), HintEffect::Stay);
    assert_eq!(
        first_press(&mut state, key('a')),
        HintEffect::Copy("https://example.com/a".into())
    );
}

#[test]
fn a_detected_target_is_copied_with_or_without_shift() {
    for shift in [HintShift::Up, HintShift::Down] {
        let (_, _, mut state) = opened("at 10.0.0.1 now");
        assert_eq!(
            pick_aa(&mut state, shift),
            HintEffect::Copy("10.0.0.1".into())
        );
    }
}

#[test]
fn a_link_that_shows_its_address_is_asked_about_before_it_is_opened() {
    let address = "https://example.com/a";
    for output in [address.to_owned(), link(address, address)] {
        let (_, _, mut state) = opened(&output);
        assert_eq!(
            pick_aa(&mut state, HintShift::Up),
            HintEffect::Copy(address.into())
        );
        let (_, _, mut state) = opened(&output);
        assert_eq!(pick_aa(&mut state, HintShift::Down), HintEffect::Stay);
        assert_confirming(&state, address);
        assert_eq!(first_press(&mut state, HintKey::Enter), HintEffect::Stay);
        state.question_drawn(QuestionView::Asked(Rect::ZERO));
        assert_eq!(
            first_press(&mut state, HintKey::Enter),
            HintEffect::Open(address.into())
        );
    }
}

#[test]
fn a_link_with_other_text_copies_the_address_and_asks_before_opening() {
    let output = link("https://real.example/x", "harmless text");
    let (_, _, mut state) = opened(&output);
    assert_eq!(
        pick_aa(&mut state, HintShift::Up),
        HintEffect::Copy("https://real.example/x".into())
    );

    let (_, _, mut state) = confirming();
    assert_eq!(
        first_press(&mut state, HintKey::Enter),
        HintEffect::Open("https://real.example/x".into())
    );
}

#[test]
fn a_refused_link_stays_open_with_the_reason_until_the_next_key() {
    for text in ["ssh://host/x", "harmless text"] {
        let output = link("ssh://host/x", text);
        let (_, _, mut state) = opened(&output);
        assert_eq!(state.refusal(), None);
        assert_eq!(pick_aa(&mut state, HintShift::Down), HintEffect::Stay);
        assert_eq!(
            state.refusal(),
            Some(HintRefusal::Link(LinkRefusal::SchemeNotAllowed))
        );
        assert_eq!(state.typed(), None);
        assert_eq!(*state.stage(), HintStage::Choosing);
        assert_eq!(repeat(&mut state, shifted('a')), HintEffect::Stay);
        assert_eq!(
            state.refusal(),
            Some(HintRefusal::Link(LinkRefusal::SchemeNotAllowed))
        );
        assert_eq!(first_press(&mut state, key('z')), HintEffect::Stay);
        assert_eq!(state.refusal(), None);
        assert_eq!(
            pick_aa(&mut state, HintShift::Up),
            HintEffect::Copy("ssh://host/x".into()),
            "a refused link can still be copied"
        );
    }
}

// ── Following the screen ────────────────────────────────────────────────

#[test]
fn a_tag_goes_with_its_text_and_the_others_stay_as_they_were() {
    let (mut emu, _, mut state) = opened("1111\r\n2222\r\n3333");
    assert_eq!(
        tags(&state),
        pairs(&[("sa", "1111"), ("as", "2222"), ("aa", "3333")])
    );
    let next = feed(&mut emu, "\x1b[2;1Hgone");
    state.follow(&next);
    assert_eq!(tags(&state), pairs(&[("sa", "1111"), ("aa", "3333")]));
    assert_eq!(state.untagged(), 0);
}

#[test]
fn a_typed_letter_stays_when_every_tag_that_starts_with_it_goes() {
    let (mut emu, _, mut state) = opened("1111\r\n2222\r\n3333");
    first_press(&mut state, key('s'));
    assert_eq!(state.typed(), Some('s'), "setup");
    let next = feed(&mut emu, "\x1b[1;1Hgone");
    state.follow(&next);
    assert_eq!(tags(&state), pairs(&[("as", "2222"), ("aa", "3333")]));
    assert_eq!(state.typed(), Some('s'));
    assert_eq!(first_press(&mut state, key('a')), HintEffect::Stay);
    assert_eq!(state.typed(), Some('s'), "not taken for a first letter");
    first_press(&mut state, HintKey::Backspace);
    first_press(&mut state, key('a'));
    assert_eq!(
        first_press(&mut state, key('a')),
        HintEffect::Copy("3333".into())
    );
}

#[test]
fn the_last_tag_goes_and_the_mode_still_takes_its_keys() {
    let (mut emu, _, mut state) = opened("1111\r\n2222");
    let next = feed(&mut emu, "\x1b[1;1Hgone");
    state.follow(&next);
    assert_eq!(state.tagged().len(), 1, "setup");
    first_press(&mut state, key('a'));
    let next = feed(&mut emu, "\x1b[2;1Hgone");
    state.follow(&next);
    assert_eq!(tags(&state), pairs(&[]));
    for typed in [key('a'), shifted('a'), HintKey::Enter, HintKey::Backspace] {
        assert_eq!(
            first_press(&mut state, typed),
            HintEffect::Stay,
            "{typed:?}"
        );
    }
    assert_eq!(first_press(&mut state, HintKey::Escape), HintEffect::Close);
}

#[test]
fn a_reflow_takes_every_tag() {
    let (mut emu, first, mut state) = opened("1111");
    let _ = emu.set_win_size(30, 6, 8, 16);
    let next = emu.build_snapshot();
    assert!(next.reflow_latest > state.reflow, "setup: it reflowed");
    state.follow(&next);
    assert_eq!(tags(&state), pairs(&[]));

    // A reflow that leaves every target where it was takes them too, and they
    // stay gone.
    let mut state = open(&first);
    let mut unmoved = first.clone();
    unmoved.reflow_latest = next.reflow_latest;
    state.follow(&unmoved);
    assert_eq!(tags(&state), pairs(&[]));
    state.follow(&first);
    assert_eq!(tags(&state), pairs(&[]));
}

#[test]
fn a_change_of_screen_takes_every_tag_for_good() {
    let (mut emu, first, mut state) = opened("1111");
    let next = feed(&mut emu, "\x1b[?1049h1111");
    assert_eq!(next.active_screen, BufferType::Alternate, "setup");
    assert_eq!(next.reflow_latest, state.reflow, "setup: no reflow");
    state.follow(&next);
    assert_eq!(tags(&state), pairs(&[]));
    let back = feed(&mut emu, "\x1b[?1049l");
    assert_eq!(back.active_screen, first.active_screen, "setup");
    state.follow(&back);
    assert_eq!(tags(&state), pairs(&[]));

    // The screen alone is enough.
    let mut state = open(&first);
    let mut other = first.clone();
    other.active_screen = BufferType::Alternate;
    state.follow(&other);
    assert_eq!(tags(&state), pairs(&[]));
    state.follow(&first);
    assert_eq!(tags(&state), pairs(&[]));
}

#[test]
fn a_change_of_screen_with_nothing_tagged_leaves_the_mode_taking_keys() {
    let (mut emu, _, mut state) = opened("plain");
    let next = feed(&mut emu, "\x1b[?1049h");
    state.follow(&next);
    assert_eq!(first_press(&mut state, key('a')), HintEffect::Stay);
}

#[test]
fn unrelated_output_leaves_the_mode_and_its_tags() {
    let (mut emu, _, mut state) = opened("1111 2222\r\n");
    let before = tags(&state);
    for frame in ["\rspin |", "\rspin /", "\rspin -"] {
        let next = feed(&mut emu, frame);
        state.follow(&next);
    }
    assert_eq!(state.looks, 3, "setup: each frame changed the text");
    assert_eq!(tags(&state), before);
}

#[test]
fn nothing_on_screen_ends_a_confirmation() {
    for output in [
        "\x1b[2J\x1b[Hgone",
        "\x1b[?1049h",
        "\x1b[3J\x1b[2J",
        "resize",
    ] {
        let (mut emu, _, mut state) = confirming();
        let next = if output == "resize" {
            let _ = emu.set_win_size(30, 6, 8, 16);
            emu.build_snapshot()
        } else {
            feed(&mut emu, output)
        };
        state.follow(&next);
        assert_eq!(state.tagged().len(), 1, "{output:?}");
        assert_confirming(&state, "https://real.example/x");
        assert_eq!(
            first_press(&mut state, HintKey::Enter),
            HintEffect::Open("https://real.example/x".into())
        );
    }
}

#[test]
fn a_link_changed_under_the_same_text_loses_its_tag() {
    let (mut emu, first, mut state) =
        opened(&format!("{} 5555", link("https://one.example", "same")));
    let next = feed(
        &mut emu,
        &format!("\r{}", link("https://two.example", "same")),
    );
    assert_eq!(next.visible_chars, first.visible_chars, "setup: same text");
    state.follow(&next);
    assert_eq!(tags(&state), pairs(&[("aa", "5555")]));
}

#[test]
fn an_unchanged_screen_is_not_looked_at() {
    let (mut emu, first, mut state) = opened("1111");
    let again = emu.build_snapshot();
    assert!(
        Arc::ptr_eq(&first.visible_chars, &again.visible_chars),
        "setup: the text is shared"
    );
    for snapshot in [&first, &again] {
        state.follow(snapshot);
    }
    assert_eq!(state.looks, 0);
    let moved_cursor = feed(&mut emu, "\r");
    assert_eq!(moved_cursor.cursor_pos.x, 0, "setup: the cursor moved");
    state.follow(&moved_cursor);
    assert_eq!(state.looks, 0, "the cursor is not the text");

    let next = feed(&mut emu, "\r\nx");
    state.follow(&next);
    state.follow(&next);
    assert_eq!(state.looks, 1, "a change is looked at once");
}

#[test]
fn new_text_or_new_tags_alone_are_looked_at() {
    let (_, first, mut state) = opened("1111");
    let mut text = first.clone();
    text.visible_chars = Arc::new(first.visible_chars.to_vec());
    state.follow(&text);
    assert_eq!(state.looks, 1);

    let mut format = text.clone();
    format.visible_tags = Arc::new(first.visible_tags.to_vec());
    state.follow(&format);
    assert_eq!(state.looks, 2);
}

#[test]
fn a_window_that_moves_over_the_same_text_is_looked_at() {
    let (_, first, mut state) = opened("1111");
    let mut moved = first.clone();
    moved.row_base = first.row_base.saturating_add(1);
    state.follow(&moved);
    assert_eq!(tags(&state), pairs(&[]));
    assert_eq!(state.looks, 1);

    // So is one that holds fewer rows from the same first row.
    let mut state = open(&first);
    let mut shorter = first;
    let mut offsets = shorter.row_offsets.to_vec();
    assert!(
        offsets.pop().is_some(),
        "setup: there is a row to take away"
    );
    shorter.row_offsets = Arc::new(offsets);
    state.follow(&shorter);
    assert_eq!(state.looks, 1);
}

#[test]
fn scrolling_over_rows_that_read_the_same_takes_the_tags_of_the_rows_left() {
    let mut emu = emulator(20, 3, "7777\r\n7777\r\n7777\r\n7777\r\n7777");
    let live = emu.build_snapshot();
    let mut state = open(&live);
    assert_eq!(state.tagged().len(), 3, "setup");

    emu.set_requested_scroll_offset(1);
    let scrolled = emu.build_snapshot();
    assert_eq!(
        scrolled.visible_chars, live.visible_chars,
        "setup: same text"
    );
    state.follow(&scrolled);
    assert_eq!(state.looks, 1);
    let left: Vec<String> = tags(&state).into_iter().map(|(tag, _)| tag).collect();
    // The bottom row left the window; the row that came in gets no tag.
    assert_eq!(left, ["sa", "as"]);
}

#[test]
fn extra_rows_flattened_above_the_window_are_looked_at() {
    let mut emu = emulator(20, 3, "1111\r\n2222\r\n3333\r\n4444\r\n5555");
    let plain = emu.build_snapshot();
    let mut state = open(&plain);
    let before = tags(&state);
    emu.set_requested_scroll_window(0, 2);
    let extended = emu.build_snapshot();
    assert_eq!(extended.window_extra_rows, 2, "setup");
    state.follow(&extended);
    assert_eq!(state.looks, 1);
    assert_eq!(tags(&state), before);
}

#[test]
fn a_link_is_asked_about_at_the_limit_and_refused_one_over() {
    for (over, refused) in [(0, None), (1, Some(HintRefusal::TooLongToShow))] {
        let host = "a".repeat(address::MAX_CONFIRM_TARGET_BYTES - "https://".len() + over);
        let mut emu = emulator(60, 6, &link(&format!("https://{host}"), "here"));
        let snapshot = emu.build_snapshot();
        let mut state = open(&snapshot);
        assert_eq!(pick_aa(&mut state, HintShift::Down), HintEffect::Stay);
        assert_eq!(state.refusal(), refused, "{over} over");
        let asked = matches!(state.stage(), HintStage::Confirming(_));
        assert_eq!(asked, refused.is_none(), "{over} over");
        // Showing its own address as its text changes nothing.
        let address = format!("https://{host}");
        let mut emu = emulator(600, 6, &link(&address, &address));
        let mut state = open(&emu.build_snapshot());
        assert_eq!(pick_aa(&mut state, HintShift::Down), HintEffect::Stay);
        assert_eq!(state.refusal(), refused, "{over} over, as its text");
    }
}

/// A history printed at 132 columns with an address at its top, shown again at
/// 80 and scrolled to the top, not yet wrapped.
fn waiting_to_be_wrapped() -> (TerminalEmulator, TerminalSnapshot) {
    let mut emu = emulator(80, 4, "\x1b[?40h\x1b[?3h");
    emu.handle_incoming_data(format!("10.0.0.1{}", "\r\n".repeat(8)).as_bytes());
    emu.handle_incoming_data(b"\x1b[?3l");
    emu.set_requested_scroll_offset(usize::MAX);
    let snapshot = emu.build_snapshot();
    (emu, snapshot)
}

#[test]
fn tags_held_while_the_history_is_wrapped_are_dropped() {
    let (mut emu, snapshot) = waiting_to_be_wrapped();
    let mut state = open(&snapshot);
    assert_eq!(state.tagged().len(), 1, "setup");

    let _ = emu.wrap_pending_history();
    let wrapped = emu.build_snapshot();
    assert!(
        wrapped.reflow_latest > snapshot.reflow_latest,
        "setup: wrapped"
    );
    state.follow(&wrapped);

    assert_eq!(state.tagged(), []);
}

/// A column switch renumbers nothing, so a tag stays for what is still whole
/// and goes for what the narrower screen cuts.
#[test]
fn a_tag_whose_target_a_column_switch_cuts_is_dropped() {
    let mut emu = emulator(80, 4, "\x1b[?40h\x1b[?3h");
    let line = format!("10.0.0.1{}10.0.0.123", " ".repeat(63));
    emu.handle_incoming_data(format!("{line}{}", "\r\n".repeat(8)).as_bytes());
    emu.set_requested_scroll_offset(usize::MAX);
    let mut state = open(&emu.build_snapshot());
    assert_eq!(state.tagged().len(), 2, "setup");

    emu.handle_incoming_data(b"\x1b[?3l");
    emu.set_requested_scroll_offset(usize::MAX);
    state.follow(&emu.build_snapshot());

    let shown: Vec<&str> = state
        .tagged()
        .iter()
        .map(|t| t.target.shown.as_str())
        .collect();
    assert_eq!(shown, ["10.0.0.1"]);
}
