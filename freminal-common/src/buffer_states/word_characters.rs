// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a double-click counts as a word character: the configured sets and the
//! per-cell rule built on them.
//!
//! What a double-click counts as a word character.
//!
//! The rule follows kitty's:
//!
//! - a cell is a word character when its first code point is a Unicode
//!   letter or number, or is in the configured set;
//! - there are two configured sets. The main set applies to the clicked cell,
//!   the cells before it and the rows above ([`WordScan::Backward`]). The
//!   forward set applies to the cells after it and the rows below
//!   ([`WordScan::Forward`]) when it is not empty, and replaces the main set
//!   for those scans rather than adding to it; an empty forward set means the
//!   main set applies in both directions;
//! - a `:` that is not otherwise a word character counts as one when the two
//!   cells after it in the same row are both `/`, so a URL scheme is not cut
//!   at its colon.
//!
//! [`WordCharacters::is_word_char`] decides one cell without the `://` rule;
//! [`WordCharacters::is_word_at`] and [`WordFlags`] add it, for a row that can
//! be indexed and for a walk that visits a row's cells one at a time.

use std::ops::ControlFlow;

use serde::{Deserialize, Serialize};

use super::cluster_table::ClusterLookup;
use super::tchar::TChar;
use super::unicode_cells::is_letter_or_number;

/// Whether a cell is part of a word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordMembership {
    /// The cell is a word character.
    Word,
    /// The cell ends a word.
    Boundary,
}

impl From<bool> for WordMembership {
    fn from(is_word_character: bool) -> Self {
        if is_word_character {
            Self::Word
        } else {
            Self::Boundary
        }
    }
}

/// Two 64-bit words, one bit per ASCII code point.
type AsciiBits = [u64; 2];

/// The ASCII code points that are word characters whatever is configured:
/// letters and digits.
const fn ascii_letters_and_digits() -> AsciiBits {
    let mut bits = [0_u64; 2];
    let mut b = 0_u8;
    while b < 128 {
        if b.is_ascii_alphanumeric() {
            let bit = 1_u64 << (b & 63);
            if b < 64 {
                bits[0] |= bit;
            } else {
                bits[1] |= bit;
            }
        }
        b += 1;
    }
    bits
}

/// [`ascii_letters_and_digits`], computed once.
const LETTERS_AND_DIGITS: AsciiBits = ascii_letters_and_digits();

/// Whether the ASCII byte `b` is set in `bits`.
#[inline]
fn bit_is_set(bits: &AsciiBits, b: u8) -> bool {
    (bits[usize::from(b >> 6) & 1] >> (b & 63)) & 1 != 0
}

/// Set the bit of the ASCII byte `b` in `bits`.
fn set_bit(bits: &mut AsciiBits, b: u8) {
    bits[usize::from(b >> 6) & 1] |= 1_u64 << (b & 63);
}

/// One configured set of word characters.
///
/// Built through [`WordCharacterSet::new`], which normalises the text: the
/// first occurrence of each character is kept, control characters are
/// dropped (they can never be in a cell), and at most
/// [`WordCharacterSet::MAX_CHARACTERS`] distinct characters are kept. The
/// normalised text is what [`as_str`](Self::as_str) returns and what
/// serialises, so a round trip is stable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
#[cfg_attr(
    feature = "schema",
    derive(schemars::JsonSchema),
    schemars(with = "String")
)]
pub struct WordCharacterSet {
    /// The normalised characters, in their configured order.
    text: Box<str>,
    /// The ASCII members, one bit each.
    ascii: AsciiBits,
    /// The non-ASCII members, sorted for a binary search.
    other: Box<[char]>,
}

impl WordCharacterSet {
    /// The most distinct characters a set keeps; later ones are dropped.
    pub const MAX_CHARACTERS: usize = 256;

    /// The characters kitty treats as word characters besides letters and
    /// numbers.
    const KITTY_DEFAULT: &'static str = "@-./_~?&=%+#";

    /// The most distinct non-ASCII rejected characters
    /// [`Self::new_counting`] remembers in order to count each once. It bounds
    /// the memory a hostile text can make the count take.
    const MAX_TRACKED_REJECTED: usize = 4 * Self::MAX_CHARACTERS;

    /// Build a set from `text`, normalising it (see the type documentation).
    ///
    /// Distinct characters dropped because the set is full are reported in a
    /// single warning per call, as a count only, never as text. Past a bound
    /// on how many rejected characters are remembered the count can include
    /// repeats; it is only ever shown in that warning.
    #[must_use]
    pub fn new(text: &str) -> Self {
        let (set, dropped) = Self::new_counting(text);
        if dropped > 0 {
            tracing::warn!(
                kept = set.text.chars().count(),
                dropped,
                "word character set is over its size limit; the extra characters are ignored"
            );
        }
        set
    }

    /// Build a set from `text` like [`Self::new`], but log nothing and return
    /// how many distinct characters were dropped because the set was full
    /// (0 when none were). For callers that rebuild a set on every edit and
    /// report the truncation themselves.
    ///
    /// Each distinct rejected character counts once. Rejected ASCII is tracked
    /// exactly; rejected non-ASCII is tracked up to `4 * MAX_CHARACTERS`
    /// characters, and past that each further non-ASCII character not already
    /// tracked is counted without being remembered, so the count can
    /// over-count repeats of those. It is used for a warning or a note only.
    #[must_use]
    pub fn new_counting(text: &str) -> (Self, usize) {
        let mut kept = String::new();
        let mut ascii = [0_u64; 2];
        let mut other: Vec<char> = Vec::new();
        let mut count = 0_usize;
        let mut over_cap = 0_usize;
        let mut rejected_ascii = [0_u64; 2];
        let mut rejected_other: Vec<char> = Vec::new();
        for c in text.chars().filter(|c| !c.is_control()) {
            let position = match u8::try_from(c) {
                Ok(b) if b.is_ascii() => {
                    if bit_is_set(&ascii, b) {
                        continue;
                    }
                    None
                }
                _ => match other.binary_search(&c) {
                    Ok(_) => continue,
                    Err(position) => Some(position),
                },
            };
            if count >= Self::MAX_CHARACTERS {
                match u8::try_from(c) {
                    Ok(b) if b.is_ascii() => {
                        if !bit_is_set(&rejected_ascii, b) {
                            set_bit(&mut rejected_ascii, b);
                            over_cap += 1;
                        }
                    }
                    _ => match rejected_other.binary_search(&c) {
                        Ok(_) => {}
                        Err(at) => {
                            over_cap += 1;
                            if rejected_other.len() < Self::MAX_TRACKED_REJECTED {
                                rejected_other.insert(at, c);
                            }
                        }
                    },
                }
                continue;
            }
            match position {
                None => {
                    if let Ok(b) = u8::try_from(c) {
                        set_bit(&mut ascii, b);
                    }
                }
                Some(position) => other.insert(position, c),
            }
            kept.push(c);
            count += 1;
        }
        (
            Self {
                text: kept.into_boxed_str(),
                ascii,
                other: other.into_boxed_slice(),
            },
            over_cap,
        )
    }

    /// The set kitty uses by default: `@-./_~?&=%+#`.
    #[must_use]
    pub fn kitty_default() -> Self {
        Self::new(Self::KITTY_DEFAULT)
    }

    /// The set with no characters.
    #[must_use]
    pub fn empty() -> Self {
        Self::new("")
    }

    /// The normalised characters.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Whether the set has no characters.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Whether `c` is in the set.
    #[must_use]
    pub fn contains(&self, c: char) -> bool {
        match u8::try_from(c) {
            Ok(b) if b.is_ascii() => bit_is_set(&self.ascii, b),
            _ => self.other.binary_search(&c).is_ok(),
        }
    }
}

impl From<String> for WordCharacterSet {
    fn from(text: String) -> Self {
        Self::new(&text)
    }
}

impl From<WordCharacterSet> for String {
    fn from(set: WordCharacterSet) -> Self {
        set.text.into_string()
    }
}

/// Which side of the clicked cell a scan covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WordScan {
    /// The clicked cell itself, the cells before it in its row and the rows
    /// above: decided by the main set.
    Backward,
    /// The cells after the clicked cell in its row and the rows below:
    /// decided by the forward set when it is not empty, otherwise by the main
    /// set.
    Forward,
}

/// The word-character rule: the main and forward sets and the per-direction
/// ASCII tables derived from them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordCharacters {
    /// The set for backward scans, and for forward scans when `forward` is
    /// empty.
    main: WordCharacterSet,
    /// The set that replaces `main` for forward scans when not empty.
    forward: WordCharacterSet,
    /// Letters, digits and the main set's ASCII members.
    backward_ascii: AsciiBits,
    /// Letters, digits and the ASCII members of the set a forward scan uses.
    forward_ascii: AsciiBits,
}

impl Default for WordCharacters {
    fn default() -> Self {
        Self::new(WordCharacterSet::kitty_default(), WordCharacterSet::empty())
    }
}

impl WordCharacters {
    /// The rule for the given main and forward sets.
    #[must_use]
    pub fn new(main: WordCharacterSet, forward: WordCharacterSet) -> Self {
        let forward_effective = if forward.is_empty() { &main } else { &forward };
        let backward_ascii = [
            LETTERS_AND_DIGITS[0] | main.ascii[0],
            LETTERS_AND_DIGITS[1] | main.ascii[1],
        ];
        let forward_ascii = [
            LETTERS_AND_DIGITS[0] | forward_effective.ascii[0],
            LETTERS_AND_DIGITS[1] | forward_effective.ascii[1],
        ];
        Self {
            main,
            forward,
            backward_ascii,
            forward_ascii,
        }
    }

    /// The main set.
    #[must_use]
    pub const fn main(&self) -> &WordCharacterSet {
        &self.main
    }

    /// The forward set.
    #[must_use]
    pub const fn forward(&self) -> &WordCharacterSet {
        &self.forward
    }

    /// The set whose non-ASCII members a scan in direction `scan` consults.
    fn set_for(&self, scan: WordScan) -> &WordCharacterSet {
        match scan {
            WordScan::Backward => &self.main,
            WordScan::Forward => {
                if self.forward.is_empty() {
                    &self.main
                } else {
                    &self.forward
                }
            }
        }
    }

    /// The ASCII table of a scan in direction `scan`.
    const fn ascii_for(&self, scan: WordScan) -> &AsciiBits {
        match scan {
            WordScan::Backward => &self.backward_ascii,
            WordScan::Forward => &self.forward_ascii,
        }
    }

    /// Whether a cell holding `text` is a word character, without the `://`
    /// rule (see [`Self::is_word_at`]).
    #[inline]
    #[must_use]
    pub fn is_word_char(
        &self,
        text: TChar,
        scan: WordScan,
        clusters: &(impl ClusterLookup + ?Sized),
    ) -> bool {
        if let TChar::Ascii(b) = text {
            return bit_is_set(self.ascii_for(scan), b);
        }
        text.first_char_with(clusters)
            .is_some_and(|c| match u8::try_from(c) {
                Ok(b) if b.is_ascii() => bit_is_set(self.ascii_for(scan), b),
                _ => is_letter_or_number(c) || self.set_for(scan).contains(c),
            })
    }

    /// Whether `cells[index]`, a cell of one row, is a word character,
    /// including the `://` rule. An index past the row is not.
    #[must_use]
    pub fn is_word_at<T>(
        &self,
        cells: &[T],
        index: usize,
        text_of: impl Fn(&T) -> TChar,
        scan: WordScan,
        clusters: &(impl ClusterLookup + ?Sized),
    ) -> bool {
        let Some(cell) = cells.get(index) else {
            return false;
        };
        let text = text_of(cell);
        if self.is_word_char(text, scan, clusters) {
            return true;
        }
        is_colon(text)
            && [1, 2].into_iter().all(|ahead| {
                cells
                    .get(index + ahead)
                    .is_some_and(|next| is_slash(text_of(next)))
            })
    }

    /// A streaming decision for a walk that visits one row's cells in order
    /// and cannot look ahead. See [`WordFlags`].
    #[must_use]
    pub const fn flags<'a, T, L: ClusterLookup + ?Sized>(
        &'a self,
        scan: WordScan,
        clusters: &'a L,
    ) -> WordFlags<'a, T, L> {
        WordFlags {
            rule: self,
            scan,
            clusters,
            ascii: self.ascii_for(scan),
            held: [None, None],
            len: 0,
        }
    }
}

/// Whether `text` is a `:` cell.
const fn is_colon(text: TChar) -> bool {
    matches!(text, TChar::Ascii(b':'))
}

/// Whether `text` is a `/` cell.
const fn is_slash(text: TChar) -> bool {
    matches!(text, TChar::Ascii(b'/'))
}

/// The word-character decisions for one row, produced as its cells are
/// pushed one at a time.
///
/// Every pushed item is emitted exactly once, in push order, with the
/// decision [`WordCharacters::is_word_at`] gives for that position in the
/// row. The `://` rule needs two cells of look-ahead, so a candidate `:` and
/// the one `/` that follows it are held back until the colon can be decided;
/// nothing else is held and nothing is allocated.
pub struct WordFlags<'a, T, L: ?Sized> {
    /// The rule being applied.
    rule: &'a WordCharacters,
    /// The direction of the walk.
    scan: WordScan,
    /// Where `Cluster` cells are resolved.
    clusters: &'a L,
    /// The ASCII table of the walk's direction, so an ASCII cell is one bit
    /// test with no choice to make per cell.
    ascii: &'a AsciiBits,
    /// A candidate `:` (slot 0) and the `/` after it (slot 1).
    held: [Option<(T, TChar)>; 2],
    /// How many of `held` are in use.
    len: usize,
}

impl<T, L: ClusterLookup + ?Sized> WordFlags<'_, T, L> {
    /// Decide a cell with nothing held: emit it, or hold it if it is a
    /// candidate `:`.
    fn start<B>(
        &mut self,
        item: T,
        text: TChar,
        emit: &mut impl FnMut(T, WordMembership) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        if self.rule.is_word_char(text, self.scan, self.clusters) {
            return emit(item, WordMembership::Word);
        }
        if is_colon(text) {
            self.held[0] = Some((item, text));
            self.len = 1;
            return ControlFlow::Continue(());
        }
        emit(item, WordMembership::Boundary)
    }

    /// Emit the held `:` as not a word character, then the held `/`, if any.
    #[cold]
    #[inline(never)]
    fn release_undecided<B>(
        &mut self,
        emit: &mut impl FnMut(T, WordMembership) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        self.len = 0;
        let [colon, slash] = std::mem::take(&mut self.held);
        if let Some((item, _)) = colon {
            emit(item, WordMembership::Boundary)?;
        }
        if let Some((item, text)) = slash {
            let word = self.rule.is_word_char(text, self.scan, self.clusters);
            emit(item, WordMembership::from(word))?;
        }
        ControlFlow::Continue(())
    }

    /// Add the next cell of the row. Items ready to be decided are passed to
    /// `emit`; a `Break` from `emit` is returned at once and any held items
    /// are dropped.
    ///
    /// The common case, a cell that needs no look-ahead, is decided here and
    /// inlined into the caller's loop; only a `:` that might begin `://`, and
    /// the cells while one is held, take the out-of-line path.
    #[inline]
    pub fn push<B>(
        &mut self,
        item: T,
        text: TChar,
        emit: &mut impl FnMut(T, WordMembership) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        match self.settled(text) {
            Some(word) => emit(item, word),
            None => self.push_held(item, text, emit),
        }
    }

    /// The decision for `text` when nothing is held and it needs no
    /// look-ahead, or `None` when it must go through [`Self::push_held`].
    ///
    /// [`Self::push`] is `settled` followed by `push_held`; a walk over
    /// hundreds of thousands of cells can make the same two calls itself to
    /// keep its per-cell path free of a call.
    #[inline]
    pub fn settled(&self, text: TChar) -> Option<WordMembership> {
        if self.len != 0 {
            return None;
        }
        let word = match text {
            TChar::Ascii(b) => bit_is_set(self.ascii, b),
            _ => self.rule.is_word_char(text, self.scan, self.clusters),
        };
        (word || !is_colon(text)).then_some(WordMembership::from(word))
    }

    /// [`Self::push`] for a cell that is a candidate `:`, or that arrives
    /// while one is held.
    #[cold]
    #[inline(never)]
    pub fn push_held<B>(
        &mut self,
        item: T,
        text: TChar,
        emit: &mut impl FnMut(T, WordMembership) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        if self.len == 0 {
            // Normally a `:` that is not a word character on its own, which
            // `start` holds until the two cells after it are known; any other
            // cell is decided there as `push` would.
            return self.start(item, text, emit);
        }
        if !is_slash(text) {
            self.release_undecided(emit)?;
            return self.start(item, text, emit);
        }
        if self.len == 1 {
            self.held[1] = Some((item, text));
            self.len = 2;
            return ControlFlow::Continue(());
        }
        // A `:` followed by two `/`: the colon is a word character.
        self.len = 0;
        let [colon, slash] = std::mem::take(&mut self.held);
        if let Some((colon, _)) = colon {
            emit(colon, WordMembership::Word)?;
        }
        if let Some((slash, slash_text)) = slash {
            let word = self.rule.is_word_char(slash_text, self.scan, self.clusters);
            emit(slash, WordMembership::from(word))?;
        }
        let word = self.rule.is_word_char(text, self.scan, self.clusters);
        emit(item, WordMembership::from(word))
    }

    /// The end of the row: decide whatever is still held.
    #[inline]
    pub fn finish<B>(
        mut self,
        emit: &mut impl FnMut(T, WordMembership) -> ControlFlow<B>,
    ) -> ControlFlow<B> {
        if self.len == 0 {
            return ControlFlow::Continue(());
        }
        self.release_undecided(emit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer_states::cluster_table::ClusterTable;

    const DEFAULT_SET: &str = "@-./_~?&=%+#";

    fn rule(main: &str, forward: &str) -> WordCharacters {
        WordCharacters::new(WordCharacterSet::new(main), WordCharacterSet::new(forward))
    }

    fn is_word(rule: &WordCharacters, c: char, scan: WordScan) -> bool {
        rule.is_word_char(TChar::from(c), scan, &ClusterTable::new())
    }

    /// Push `items` through a fresh `WordFlags`, breaking when `break_at` is
    /// emitted; return what was emitted.
    fn emitted(
        flags: &mut WordFlags<'_, usize, ClusterTable>,
        text: &str,
        start: usize,
        break_at: Option<usize>,
    ) -> Vec<(usize, WordMembership)> {
        let mut out = Vec::new();
        for (i, c) in text.chars().enumerate() {
            let item = start + i;
            let flow = flags.push(item, TChar::from(c), &mut |it, w| {
                out.push((it, w));
                if Some(it) == break_at {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
            if flow.is_break() {
                break;
            }
        }
        out
    }

    #[test]
    fn a_break_while_items_are_held_leaves_nothing_stale() {
        let r = rule("", "");
        let table = ClusterTable::new();
        // `:/` held, then `x` releases them; the colon's emit breaks, which
        // used to leave the `/` held for the next row.
        let mut flags = r.flags(WordScan::Backward, &table);
        let first = emitted(&mut flags, ":/x", 0, Some(0));
        assert_eq!(first, vec![(0, WordMembership::Boundary)]);
        // The same walker, pushed again: a lone colon is held, and releasing
        // it at the end must emit only that colon.
        let second = emitted(&mut flags, ":", 10, None);
        assert_eq!(second, Vec::new());
        let mut tail = Vec::new();
        let _ = flags.finish(&mut |it, w| {
            tail.push((it, w));
            ControlFlow::<()>::Continue(())
        });
        assert_eq!(
            tail,
            vec![(10, WordMembership::Boundary)],
            "no stale `/` item"
        );
    }

    #[test]
    fn new_counting_reports_dropped_characters_and_agrees_with_new() {
        let text: String = ('\u{4E00}'..)
            .take(WordCharacterSet::MAX_CHARACTERS + 3)
            .collect();
        let (set, dropped) = WordCharacterSet::new_counting(&text);
        assert_eq!(dropped, 3);
        assert_eq!(set, WordCharacterSet::new(&text));
        let (_, none) = WordCharacterSet::new_counting("ab");
        assert_eq!(none, 0);
    }

    fn distinct_cjk(count: usize) -> String {
        ('\u{4E00}'..).take(count).collect()
    }

    #[test]
    fn a_repeated_rejected_character_counts_once() {
        let text = format!(
            "{}\u{2192}\u{2192}",
            distinct_cjk(WordCharacterSet::MAX_CHARACTERS)
        );
        assert_eq!(WordCharacterSet::new_counting(&text).1, 1);
    }

    #[test]
    fn repeated_retained_characters_report_nothing() {
        let text = format!("aab{}", distinct_cjk(WordCharacterSet::MAX_CHARACTERS - 2));
        let (set, dropped) = WordCharacterSet::new_counting(&text);
        assert_eq!(dropped, 0);
        assert_eq!(
            set.as_str().chars().count(),
            WordCharacterSet::MAX_CHARACTERS
        );
    }

    #[test]
    fn mixed_repeated_ascii_and_non_ascii_rejects_report_the_distinct_count() {
        let text = format!(
            "{}xxyy\u{2192}\u{2192}\u{2190}xy",
            distinct_cjk(WordCharacterSet::MAX_CHARACTERS)
        );
        // x, y, right arrow, left arrow.
        assert_eq!(WordCharacterSet::new_counting(&text).1, 4);
    }

    #[test]
    fn rejects_past_the_tracker_bound_stay_bounded_and_count_at_least_the_distinct_tracked() {
        let tracked = WordCharacterSet::MAX_TRACKED_REJECTED;
        let rejected: String = ('\u{5000}'..).take(tracked + 500).collect();
        let text = format!(
            "{}{rejected}{rejected}",
            distinct_cjk(WordCharacterSet::MAX_CHARACTERS)
        );
        let (set, dropped) = WordCharacterSet::new_counting(&text);
        assert_eq!(
            set.as_str().chars().count(),
            WordCharacterSet::MAX_CHARACTERS
        );
        assert!(dropped >= tracked + 500, "{dropped}");
        // Each of the second copy's characters is counted again at most once.
        assert!(dropped <= 2 * (tracked + 500), "{dropped}");
    }

    const BOTH: [WordScan; 2] = [WordScan::Backward, WordScan::Forward];

    fn cells(text: &str) -> Vec<TChar> {
        text.chars().map(TChar::from).collect()
    }

    fn at(rule: &WordCharacters, row: &[TChar], index: usize, scan: WordScan) -> bool {
        rule.is_word_at(row, index, |t| *t, scan, &ClusterTable::new())
    }

    // ── the default rule ────────────────────────────────────────────

    #[test]
    fn the_default_set_is_kitty_s() {
        let rule = WordCharacters::default();
        assert_eq!(rule.main().as_str(), DEFAULT_SET);
        assert!(rule.forward().is_empty());
    }

    #[test]
    fn every_default_set_character_is_a_word_character_both_ways() {
        let rule = WordCharacters::default();
        for c in DEFAULT_SET.chars() {
            for scan in BOTH {
                assert!(is_word(&rule, c, scan), "{c:?} {scan:?}");
            }
        }
    }

    #[test]
    fn other_punctuation_is_not_a_word_character_by_default() {
        let rule = WordCharacters::default();
        for c in ":,;!()\"'<>|$*\\ `[]{}^".chars() {
            for scan in BOTH {
                assert!(!is_word(&rule, c, scan), "{c:?} {scan:?}");
            }
        }
    }

    #[test]
    fn letters_and_digits_are_word_characters_with_empty_sets() {
        let rule = rule("", "");
        for c in ('a'..='z').chain('A'..='Z').chain('0'..='9') {
            for scan in BOTH {
                assert!(is_word(&rule, c, scan), "{c:?} {scan:?}");
            }
        }
        for c in DEFAULT_SET.chars() {
            for scan in BOTH {
                assert!(!is_word(&rule, c, scan), "{c:?} {scan:?}");
            }
        }
    }

    #[test]
    fn a_custom_main_set_replaces_the_defaults() {
        let rule = rule(":,", "");
        for scan in BOTH {
            assert!(is_word(&rule, ':', scan));
            assert!(is_word(&rule, ',', scan));
            assert!(!is_word(&rule, '.', scan));
            assert!(!is_word(&rule, '-', scan));
        }
    }

    // ── the forward set ─────────────────────────────────────────────

    #[test]
    fn a_non_empty_forward_set_replaces_the_main_set_for_forward_scans() {
        let rule = rule(DEFAULT_SET, "-");
        assert!(is_word(&rule, '-', WordScan::Backward));
        assert!(is_word(&rule, '-', WordScan::Forward));
        assert!(is_word(&rule, '.', WordScan::Backward));
        assert!(!is_word(&rule, '.', WordScan::Forward));
        for scan in BOTH {
            assert!(is_word(&rule, 'x', scan));
            assert!(is_word(&rule, '7', scan));
        }
    }

    #[test]
    fn an_empty_forward_set_uses_the_main_set_forward() {
        let rule = rule(DEFAULT_SET, "");
        assert!(is_word(&rule, '.', WordScan::Forward));
        assert!(is_word(&rule, '.', WordScan::Backward));
    }

    #[test]
    fn the_forward_set_applies_to_non_ascii_characters_too() {
        let rule = rule("→", "│");
        assert!(is_word(&rule, '→', WordScan::Backward));
        assert!(!is_word(&rule, '│', WordScan::Backward));
        assert!(!is_word(&rule, '→', WordScan::Forward));
        assert!(is_word(&rule, '│', WordScan::Forward));
    }

    // ── non-ASCII cells ─────────────────────────────────────────────

    #[test]
    fn non_ascii_letters_and_numbers_are_word_characters() {
        let rule = WordCharacters::default();
        for c in ['é', '中', '٣', 'λ'] {
            for scan in BOTH {
                assert!(is_word(&rule, c, scan), "{c:?}");
            }
        }
    }

    #[test]
    fn non_ascii_symbols_are_not_word_characters_by_default() {
        let rule = WordCharacters::default();
        for c in ['│', '—', '«', '。', '\u{1F600}'] {
            for scan in BOTH {
                assert!(!is_word(&rule, c, scan), "{c:?}");
            }
        }
    }

    #[test]
    fn a_configured_non_ascii_character_is_a_word_character() {
        let rule = rule("→│", "");
        for c in ['→', '│'] {
            for scan in BOTH {
                assert!(is_word(&rule, c, scan), "{c:?}");
            }
        }
        assert!(!is_word(&rule, '—', WordScan::Backward));
    }

    #[test]
    fn a_grapheme_starting_with_ascii_follows_the_ascii_table() {
        let grapheme = TChar::from_cluster("e\u{0301}", &mut ClusterTable::new());
        let table = ClusterTable::new();
        assert!(!matches!(grapheme, TChar::Ascii(_)));
        assert!(WordCharacters::default().is_word_char(grapheme, WordScan::Backward, &table));
        let mark = TChar::from_cluster(".\u{0301}", &mut ClusterTable::new());
        assert!(WordCharacters::default().is_word_char(mark, WordScan::Backward, &table));
        assert!(!rule("", "").is_word_char(mark, WordScan::Backward, &table));
    }

    #[test]
    fn a_cluster_cell_is_decided_by_its_first_code_point() {
        let mut table = ClusterTable::new();
        let letter = TChar::from_cluster(
            "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        let symbol = TChar::from_cluster(
            "─\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        assert!(matches!(letter, TChar::Cluster(_)));
        assert!(matches!(symbol, TChar::Cluster(_)));
        let default = WordCharacters::default();
        assert!(default.is_word_char(letter, WordScan::Backward, &table));
        assert!(!default.is_word_char(symbol, WordScan::Backward, &table));
        let custom = rule("─", "");
        assert!(custom.is_word_char(symbol, WordScan::Forward, &table));
    }

    #[test]
    fn a_cluster_unknown_to_the_table_is_not_a_word_character() {
        let mut table = ClusterTable::new();
        let cluster = TChar::from_cluster(
            "e\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}\u{0301}",
            &mut table,
        );
        let empty = ClusterTable::new();
        assert!(!WordCharacters::default().is_word_char(cluster, WordScan::Backward, &empty));
    }

    #[test]
    fn a_space_follows_membership_of_the_space_character() {
        let table = ClusterTable::new();
        let default = WordCharacters::default();
        assert!(!default.is_word_char(TChar::Space, WordScan::Backward, &table));
        assert!(!default.is_word_char(TChar::Ascii(b' '), WordScan::Backward, &table));
        let spaced = rule(" ", "");
        assert!(spaced.is_word_char(TChar::Space, WordScan::Backward, &table));
        assert!(spaced.is_word_char(TChar::Ascii(b' '), WordScan::Forward, &table));
    }

    #[test]
    fn a_newline_is_never_a_word_character() {
        let table = ClusterTable::new();
        for rule in [WordCharacters::default(), rule("\n \t", "")] {
            for scan in BOTH {
                assert!(!rule.is_word_char(TChar::NewLine, scan, &table));
            }
        }
    }

    // ── the `://` rule ──────────────────────────────────────────────

    #[test]
    fn the_colon_of_a_url_scheme_is_a_word_character() {
        let rule = WordCharacters::default();
        let row = cells("https://x/y");
        for scan in BOTH {
            assert!(at(&rule, &row, 5, scan), "{scan:?}");
        }
    }

    #[test]
    fn a_colon_without_two_slashes_after_it_is_not() {
        let rule = WordCharacters::default();
        for text in ["a:b", "a:/b", "a:", "a:/", ":", "a: //", "a:/ /", "a:\\\\"] {
            let row = cells(text);
            let colon = text.find(':').expect("each row has a colon");
            for scan in BOTH {
                assert!(!at(&rule, &row, colon, scan), "{text:?} {scan:?}");
            }
        }
    }

    #[test]
    fn a_colon_in_the_set_is_always_a_word_character() {
        let rule = rule(":", "");
        for text in ["a:b", "a:", ":"] {
            let row = cells(text);
            let colon = text.find(':').expect("each row has a colon");
            for scan in BOTH {
                assert!(at(&rule, &row, colon, scan), "{text:?} {scan:?}");
            }
        }
    }

    #[test]
    fn only_the_colon_directly_before_two_slashes_qualifies() {
        let rule = WordCharacters::default();
        let row = cells("::/");
        assert!(!at(&rule, &row, 0, WordScan::Backward));
        assert!(!at(&rule, &row, 1, WordScan::Backward));
        let row = cells("://:");
        assert!(at(&rule, &row, 0, WordScan::Forward));
        assert!(!at(&rule, &row, 3, WordScan::Forward));
    }

    #[test]
    fn the_slash_lookahead_needs_plain_ascii_slash_cells() {
        let rule = WordCharacters::default();
        let table = ClusterTable::new();
        let row = [TChar::Ascii(b':'), TChar::from('／'), TChar::Ascii(b'/')];
        assert!(!rule.is_word_at(&row, 0, |t| *t, WordScan::Backward, &table));
    }

    #[test]
    fn an_index_past_the_row_is_not_a_word_character() {
        let rule = WordCharacters::default();
        let row = cells("ab");
        assert!(!at(&rule, &row, 2, WordScan::Backward));
        assert!(!at(&rule, &[], 0, WordScan::Forward));
    }

    // ── the streaming adapter ───────────────────────────────────────

    fn streamed(rule: &WordCharacters, text: &str, scan: WordScan) -> Vec<(usize, WordMembership)> {
        let row = cells(text);
        let table = ClusterTable::new();
        let mut out = Vec::new();
        let mut emit = |item: usize, word: WordMembership| {
            out.push((item, word));
            ControlFlow::<()>::Continue(())
        };
        let mut flags = rule.flags(scan, &table);
        for (index, text) in row.iter().enumerate() {
            let _ = flags.push(index, *text, &mut emit);
        }
        let _ = flags.finish(&mut emit);
        out
    }

    #[test]
    fn the_streaming_adapter_matches_is_word_at_for_every_position() {
        let rows = [
            "",
            ":",
            "a",
            "https://x/y",
            "a:b",
            "a:/b",
            "a:/",
            "a:",
            "::/",
            "://:",
            ":://",
            ":/:/",
            "a://://b",
            "x :// y",
            ":/",
            ":/ :// :",
            "//:/",
            "a:b:c://d:e",
        ];
        let rules = [
            WordCharacters::default(),
            rule("", ""),
            rule(":", ""),
            rule("/", ""),
            rule(DEFAULT_SET, "-"),
            rule("", "/"),
        ];
        for rule in &rules {
            for text in rows {
                let row = cells(text);
                for scan in BOTH {
                    let expected: Vec<(usize, WordMembership)> = (0..row.len())
                        .map(|index| (index, WordMembership::from(at(rule, &row, index, scan))))
                        .collect();
                    assert_eq!(
                        streamed(rule, text, scan),
                        expected,
                        "{text:?} {scan:?} {rule:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_break_from_emit_stops_the_stream() {
        let rule = WordCharacters::default();
        let table = ClusterTable::new();
        let mut seen = Vec::new();
        let mut emit = |item: usize, _word: WordMembership| {
            seen.push(item);
            if item == 2 {
                ControlFlow::Break("stopped")
            } else {
                ControlFlow::Continue(())
            }
        };
        let mut flags = rule.flags(WordScan::Backward, &table);
        let mut result = ControlFlow::Continue(());
        for (index, text) in cells("ab cd").iter().enumerate() {
            result = flags.push(index, *text, &mut emit);
            if result.is_break() {
                break;
            }
        }
        assert_eq!(result, ControlFlow::Break("stopped"));
        assert_eq!(seen, vec![0, 1, 2]);
    }

    #[test]
    fn a_break_while_releasing_a_held_colon_is_returned() {
        let rule = WordCharacters::default();
        let table = ClusterTable::new();
        let mut emit = |_item: usize, _word: WordMembership| ControlFlow::Break(());
        let mut flags = rule.flags(WordScan::Forward, &table);
        assert!(flags.push(0, TChar::Ascii(b':'), &mut emit).is_continue());
        assert!(flags.finish(&mut emit).is_break());
    }

    // ── WordCharacterSet ────────────────────────────────────────────

    #[test]
    fn a_set_keeps_the_first_occurrence_of_each_character() {
        let set = WordCharacterSet::new("aab→b→");
        assert_eq!(set.as_str(), "ab→");
        assert!(set.contains('a'));
        assert!(set.contains('→'));
        assert!(!set.contains('c'));
        assert!(!set.is_empty());
    }

    #[test]
    fn a_set_drops_control_characters() {
        let set = WordCharacterSet::new("a\u{0}\n\t\u{7f}\u{85}b");
        assert_eq!(set.as_str(), "ab");
        assert!(!set.contains('\n'));
    }

    #[test]
    fn an_empty_set_is_empty() {
        assert!(WordCharacterSet::empty().is_empty());
        assert!(WordCharacterSet::new("\n").is_empty());
        assert!(!WordCharacterSet::kitty_default().is_empty());
    }

    #[test]
    fn a_set_holds_exactly_the_maximum_and_truncates_beyond_it() {
        let many: String = ('\u{4E00}'..)
            .take(WordCharacterSet::MAX_CHARACTERS + 1)
            .collect();
        let exact: String = many
            .chars()
            .take(WordCharacterSet::MAX_CHARACTERS)
            .collect();
        let set = WordCharacterSet::new(&exact);
        assert_eq!(
            set.as_str().chars().count(),
            WordCharacterSet::MAX_CHARACTERS
        );
        assert_eq!(set.as_str(), exact);
        let over = WordCharacterSet::new(&many);
        assert_eq!(over.as_str(), exact);
        let extra = many.chars().last().expect("non-empty");
        assert!(!over.contains(extra));
    }

    #[test]
    fn characters_already_in_a_full_set_do_not_count_as_dropped() {
        let full: String = ('\u{4E00}'..)
            .take(WordCharacterSet::MAX_CHARACTERS)
            .collect();
        let repeated = format!("{full}{full}");
        assert_eq!(WordCharacterSet::new(&repeated).as_str(), full);
    }

    // ── serde ───────────────────────────────────────────────────────

    #[derive(Debug, PartialEq, Serialize, Deserialize)]
    struct Holder {
        chars: WordCharacterSet,
    }

    #[test]
    fn a_set_round_trips_through_toml_as_a_plain_string() {
        let holder = Holder {
            chars: WordCharacterSet::new("-./→"),
        };
        let text = toml::to_string(&holder).expect("serialises");
        assert_eq!(text.trim(), "chars = \"-./→\"");
        let back: Holder = toml::from_str(&text).expect("deserialises");
        assert_eq!(back, holder);
    }

    #[test]
    fn deserialising_normalises_the_text() {
        let holder: Holder = toml::from_str("chars = \"aab\"").expect("deserialises");
        assert_eq!(holder.chars.as_str(), "ab");
    }
}
