// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The state behind hints mode: which target has which two-letter tag, what a
//! typed key does, and which tags go as the screen changes.
//!
//! Nothing here reads input, draws or copies: [`HintsState::handle`] answers
//! with a [`HintEffect`] for [`surface`] to carry out.
//!
//! Output never closes the mode: the letter typed next would reach the
//! program. A tag keeps its meaning for as long as it exists: tags are given
//! out once, and are only ever taken away.

use std::sync::Arc;

use egui::Rect;

use freminal_common::buffer_states::{
    buffer_type::BufferType, format_tag::FormatTag, row_number::RowNumber, tchar::TChar, url::Url,
};
use freminal_terminal_emulator::{
    ReflowGeneration,
    hints::{
        HintContent, HintPresence, HintSearch, HintTarget, HintTargetKind, HintTargets, LinkText,
        presences,
    },
    snapshot::TerminalSnapshot,
};

use self::{address::ShownAddress, footer::FooterSide};
use super::link_open::{LinkOpenDecision, LinkRefusal, classify_link};
use super::terminal::coords::visible_window_start_for;

mod address;
mod footer;
mod input;
mod labels;
#[cfg(test)]
mod live_tests;
mod mode;
mod surface;
#[cfg(test)]
mod tests;

pub(in crate::gui) use mode::HintsMode;
pub(in crate::gui) use surface::{HintsGeometry, PointerClaim, PointerDismissal, advance, draw};

/// The letters that tags are made of: the home row, then the row above it,
/// then the row below, so that few targets need only the easiest keys.
pub const TAG_LETTERS: [char; 26] = [
    'a', 's', 'd', 'f', 'g', 'h', 'j', 'k', 'l', // home row
    'q', 'w', 'e', 'r', 't', 'y', 'u', 'i', 'o', 'p', // above
    'z', 'x', 'c', 'v', 'b', 'n', 'm', // below
];

/// The most targets that can have a tag: every pair of [`TAG_LETTERS`].
pub const MAX_HINT_TAGS: usize = TAG_LETTERS.len() * TAG_LETTERS.len();

/// The two letters that pick a target, in lower case.
///
/// All tags have two letters, so that no tag is the start of another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HintTag {
    first: char,
    second: char,
}

impl HintTag {
    /// The letter typed first.
    #[must_use]
    pub const fn first(self) -> char {
        self.first
    }

    /// The letter typed second.
    #[must_use]
    pub const fn second(self) -> char {
        self.second
    }

    /// `count` different tags, or all [`MAX_HINT_TAGS`] if `count` is more.
    ///
    /// Only as many letters are used as `count` needs, the first of
    /// [`TAG_LETTERS`], so that the second key is also an easy one.
    fn first_of(count: usize) -> impl Iterator<Item = Self> {
        let count = count.min(MAX_HINT_TAGS);
        let root = count.isqrt();
        let letters = if root * root < count { root + 1 } else { root };
        let used = move || TAG_LETTERS.into_iter().take(letters);
        used()
            .flat_map(move |first| used().map(move |second| Self { first, second }))
            .take(count)
    }
}

/// A target and the tag that picks it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedTarget {
    /// What is typed to pick it.
    pub tag: HintTag,
    /// What is picked.
    pub target: HintTarget,
}

/// Why a key did not open its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintRefusal {
    /// The address is one that is never opened.
    Link(LinkRefusal),
    /// The part of the address that says where it goes is too long to be shown
    /// in full, so it cannot be confirmed.
    TooLongToShow,
}

/// What the mode is waiting for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HintStage {
    /// For a tag.
    Choosing,
    /// For the user to confirm that an address is to be opened.
    ///
    /// The question is about the address, which is held here, and no longer
    /// about the screen, so the screen is not followed.
    Confirming(Question),
}

/// The question of whether to open an address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    address: Arc<Url>,
    /// The address as the user is shown it.
    shown: ShownAddress,
    view: QuestionView,
}

/// What the last drawn frame showed of a question. It decides both what the
/// footer says and whether Enter opens.
///
/// Only a question that was seen can be answered. One frame can hold both the
/// letter that asks and an Enter typed for something else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuestionView {
    /// It has not been drawn.
    NotDrawn,
    /// The pane has no room for all of it.
    TooSmall,
    /// Something is over it, on both sides of the pane.
    Covered,
    /// All of it was drawn, offering Enter, with its text here. It was seen
    /// unless something is drawn over that.
    Asked(Rect),
}

/// Whether Shift was down with a letter.
///
/// Only the Shift key says so: a capital letter from Caps Lock does not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintShift {
    /// It was not.
    Up,
    /// It was.
    Down,
}

/// Whether a key was pressed, or is being held.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintPress {
    /// The key went down.
    First,
    /// The key is held and sends itself again.
    Repeat,
}

/// A key that means something in hints mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintKey {
    /// A character, of either case.
    Letter(char, HintShift),
    /// Takes back the first letter of a tag.
    Backspace,
    /// Confirms opening an address.
    Enter,
    /// Leaves the mode.
    Escape,
}

/// One key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HintInput {
    /// The key.
    pub key: HintKey,
    /// Whether it is a first press.
    pub press: HintPress,
}

/// What the caller has to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HintEffect {
    /// Nothing; the mode stays open.
    Stay,
    /// Leave the mode.
    Close,
    /// Copy this text and leave the mode.
    Copy(String),
    /// Open this address and leave the mode.
    Open(String),
}

/// What picking a target is to do with it.
#[derive(Debug, Clone, Copy)]
enum Pick {
    Copy,
    Open,
}

/// Copying is what a tag does by itself, so that a mistyped one launches
/// nothing.
const fn pick_for(shift: HintShift) -> Pick {
    match shift {
        HintShift::Up => Pick::Copy,
        HintShift::Down => Pick::Open,
    }
}

/// Whether there was anything to pick when the mode opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpenedOn {
    Targets,
    Nothing,
}

/// Whether the user has had the tags in front of them.
///
/// Until then Shift copies: letters typed ahead of the tags pick by chance,
/// and must not open anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TagsSeen {
    NotYet,
    Seen,
}

/// Whether what was said, as the mode opened, to have no tag is still true.
/// Those targets are not followed, so it is not said of a changed screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LeftOutNote {
    Current,
    Stale,
}

/// The parts of a snapshot that decide whether a target is still shown.
///
/// The text and the tags are held, not only their addresses, so that a new
/// allocation cannot come back where an old one was and pass for it. The text
/// alone would not do: a link can change under the same text, and the window
/// can move over rows that read the same.
#[derive(Debug)]
struct Seen {
    chars: Arc<Vec<TChar>>,
    tags: Arc<Vec<FormatTag>>,
    top: RowNumber,
    rows: usize,
}

impl Seen {
    fn of(snapshot: &TerminalSnapshot) -> Self {
        let top = visible_window_start_for(snapshot, snapshot.scroll_offset)
            .saturating_sub(snapshot.window_extra_rows);
        Self {
            chars: Arc::clone(&snapshot.visible_chars),
            tags: Arc::clone(&snapshot.visible_tags),
            top: snapshot.row_number_at(top),
            rows: snapshot.row_offsets.len(),
        }
    }

    fn is_same_as(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.chars, &other.chars)
            && Arc::ptr_eq(&self.tags, &other.tags)
            && self.top == other.top
            && self.rows == other.rows
    }
}

/// Hints mode, for as long as it is open in one pane.
#[derive(Debug)]
pub struct HintsState {
    /// The targets that have a tag and are still shown, from the top down.
    tagged: Vec<TaggedTarget>,
    untagged: usize,
    search: HintSearch,
    typed: Option<char>,
    stage: HintStage,
    /// Where the footer is, once it has been drawn.
    footer_side: Option<FooterSide>,
    refusal: Option<HintRefusal>,
    opened_on: OpenedOn,
    tags_seen: TagsSeen,
    left_out: LeftOutNote,
    screen: BufferType,
    reflow: ReflowGeneration,
    seen: Seen,
    /// How many times [`Self::follow`] has asked where the targets are.
    #[cfg(test)]
    looks: usize,
}

impl HintsState {
    /// Open the mode on `found`, the targets of `snapshot`.
    ///
    /// `may_label` answers for each target whether it can be given a tag. One
    /// that cannot is left out altogether; it is not among those counted by
    /// [`Self::untagged`]. The tags go to the targets nearest the bottom
    /// first. The mode opens even when there is nothing to tag, so that the
    /// letters typed next do not reach the program.
    #[must_use]
    pub fn open(
        found: HintTargets,
        snapshot: &TerminalSnapshot,
        mut may_label: impl FnMut(&HintTarget) -> bool,
    ) -> Self {
        let mut targets = found.targets;
        targets.retain(|target| may_label(target));
        let count = targets.len();
        let mut tagged: Vec<TaggedTarget> = targets
            .into_iter()
            .rev()
            .zip(HintTag::first_of(count))
            .map(|(target, tag)| TaggedTarget { tag, target })
            .collect();
        tagged.reverse();
        Self {
            untagged: count.saturating_sub(tagged.len()),
            opened_on: if tagged.is_empty() {
                OpenedOn::Nothing
            } else {
                OpenedOn::Targets
            },
            tagged,
            search: found.search,
            tags_seen: TagsSeen::NotYet,
            left_out: LeftOutNote::Current,
            typed: None,
            stage: HintStage::Choosing,
            footer_side: None,
            refusal: None,
            screen: snapshot.active_screen,
            reflow: snapshot.reflow_latest,
            seen: Seen::of(snapshot),
            #[cfg(test)]
            looks: 0,
        }
    }

    /// The targets with a tag, from the top of the window down.
    ///
    /// They are not followed while [`HintStage::Confirming`].
    #[must_use]
    pub fn tagged(&self) -> &[TaggedTarget] {
        &self.tagged
    }

    /// How many targets got no tag because there were not enough.
    #[must_use]
    pub const fn untagged(&self) -> usize {
        self.untagged
    }

    /// Whether everything in the window was searched.
    #[must_use]
    pub const fn search(&self) -> HintSearch {
        self.search
    }

    /// The first letter of a tag, once it has been typed.
    #[must_use]
    pub const fn typed(&self) -> Option<char> {
        self.typed
    }

    /// What the mode is waiting for.
    #[must_use]
    pub const fn stage(&self) -> &HintStage {
        &self.stage
    }

    /// Why the last key did not open its target, until the next key.
    #[must_use]
    pub const fn refusal(&self) -> Option<HintRefusal> {
        self.refusal
    }

    /// Record that a frame has drawn the tags.
    pub(super) const fn tags_drawn(&mut self) {
        self.tags_seen = TagsSeen::Seen;
    }

    /// Record what a frame has drawn of the question, if one is being asked.
    pub(super) const fn question_drawn(&mut self, view: QuestionView) {
        if let HintStage::Confirming(question) = &mut self.stage {
            question.view = view;
        }
    }

    /// The side of the pane the footer is on: `choose` picks it the first
    /// time, and it then stays there, so that it does not jump about.
    fn footer_side(&mut self, choose: impl FnOnce(&[TaggedTarget]) -> FooterSide) -> FooterSide {
        *self.footer_side.get_or_insert_with(|| choose(&self.tagged))
    }

    /// Act on a key.
    ///
    /// A repeat does nothing, so that holding a letter does not type both
    /// letters of a tag.
    pub fn handle(&mut self, input: HintInput) -> HintEffect {
        if input.press == HintPress::Repeat {
            return HintEffect::Stay;
        }
        self.refusal = None;
        match (input.key, &self.stage) {
            (HintKey::Escape, _) => HintEffect::Close,
            (HintKey::Enter, HintStage::Confirming(question))
                if matches!(question.view, QuestionView::Asked(_)) =>
            {
                HintEffect::Open(question.address.url.clone())
            }
            (_, HintStage::Confirming(_)) | (HintKey::Enter, HintStage::Choosing) => {
                HintEffect::Stay
            }
            (HintKey::Backspace, HintStage::Choosing) => {
                self.typed = None;
                HintEffect::Stay
            }
            (HintKey::Letter(letter, shift), HintStage::Choosing) => {
                self.letter(letter.to_ascii_lowercase(), shift)
            }
        }
    }

    /// Drop the targets that `snapshot` no longer shows, and all of them on a
    /// change of screen or any reflow (some only move rows, and are not told
    /// apart). The mode stays open, with no tags if none are left.
    ///
    /// The targets are not followed while [`HintStage::Confirming`].
    ///
    /// The first letter typed is kept even when no tag starts with it any
    /// more: the letter typed next was meant as a second letter.
    pub fn follow(&mut self, snapshot: &TerminalSnapshot) {
        if matches!(self.stage, HintStage::Confirming(_)) {
            return;
        }
        if snapshot.active_screen != self.screen || snapshot.reflow_latest > self.reflow {
            // With no tags, the footer says nothing of what was left out.
            self.tagged.clear();
            return;
        }
        let seen = Seen::of(snapshot);
        if seen.is_same_as(&self.seen) {
            return;
        }
        self.seen = seen;
        self.left_out = LeftOutNote::Stale;
        #[cfg(test)]
        {
            self.looks += 1;
        }

        // One call for all of them: they share a limit on what is read.
        let shown = presences(self.tagged.iter().map(|t| &t.target), snapshot);
        let mut shown = shown.into_iter();
        self.tagged
            .retain(|_| shown.next() == Some(HintPresence::Shown));
    }

    /// Act on a letter, in lower case, while choosing.
    fn letter(&mut self, letter: char, shift: HintShift) -> HintEffect {
        let Some(first) = self.typed else {
            if self.tagged.iter().any(|t| t.tag.first == letter) {
                self.typed = Some(letter);
            }
            return HintEffect::Stay;
        };
        let wanted = HintTag {
            first,
            second: letter,
        };
        let Some(tagged) = self.tagged.iter().find(|t| t.tag == wanted) else {
            return HintEffect::Stay;
        };
        let address = match &tagged.target.content {
            HintContent::Address(address) => address,
            // Not a link, so there is nothing to open: Shift copies too.
            HintContent::Text(text) => return HintEffect::Copy(text.clone()),
        };
        let shift = match self.tags_seen {
            TagsSeen::Seen => shift,
            TagsSeen::NotYet => HintShift::Up,
        };
        match pick_for(shift) {
            Pick::Copy => HintEffect::Copy(address.url.clone()),
            Pick::Open => match classify_link(&address.url) {
                LinkOpenDecision::Refused(reason) => {
                    self.typed = None;
                    self.refusal = Some(HintRefusal::Link(reason));
                    HintEffect::Stay
                }
                LinkOpenDecision::Open
                    if tagged.target.kind == HintTargetKind::Link(LinkText::SameAsAddress) =>
                {
                    HintEffect::Open(address.url.clone())
                }
                // The text on screen does not say where this goes.
                LinkOpenDecision::Open => {
                    self.typed = None;
                    let Some(shown) = address::show_address(&address.url) else {
                        self.refusal = Some(HintRefusal::TooLongToShow);
                        return HintEffect::Stay;
                    };
                    let address = Arc::clone(address);
                    self.stage = HintStage::Confirming(Question {
                        address,
                        shown,
                        view: QuestionView::NotDrawn,
                    });
                    HintEffect::Stay
                }
            },
        }
    }
}
