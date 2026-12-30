// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How well a label matches what was typed, and the order that gives a list.
//!
//! A query matches a label in one of a few ways, from the label beginning with
//! it down to its letters merely appearing in order. Case is ignored for ASCII
//! letters, as are spaces around the query and repeated spaces in it.
//!
//! Items that match equally well stay in the order they were given in, so the
//! same keystrokes always put the same item first, and the choice a user has
//! learned to type does not change.

/// The way a query matches a label. The order of the variants is the order of
/// merit: a lesser value is a better match.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum MatchRank {
    /// The label starts with the query.
    Prefix,
    /// Every word of the query begins a different word of the label, in any
    /// order.
    WordStarts,
    /// The query's letters are the first letters of consecutive words of the
    /// label, starting at its first word.
    Initials,
    /// The query is somewhere in the label.
    Substring,
    /// The query's letters appear in the label in order, with or without gaps.
    LettersInOrder,
}

/// How `query` matches `label`, or `None` if it does not. An empty query, or
/// one of spaces alone, matches every label equally.
pub(super) fn match_rank(label: &str, query: &str) -> Option<MatchRank> {
    let label = label.to_ascii_lowercase();
    let query = query.to_ascii_lowercase();
    let typed: Vec<&str> = query.split_whitespace().collect();
    let spaced = typed.join(" ");
    if label.starts_with(&spaced) {
        return Some(MatchRank::Prefix);
    }
    if each_begins_its_own_word(&typed, &label) {
        return Some(MatchRank::WordStarts);
    }

    let letters = || typed.iter().flat_map(|word| word.chars());
    let mut initials = label
        .split_whitespace()
        .filter_map(|word| word.chars().next());
    if letters().all(|letter| initials.next() == Some(letter)) {
        return Some(MatchRank::Initials);
    }
    if label.contains(&spaced) {
        return Some(MatchRank::Substring);
    }
    let mut rest = label.chars();
    letters()
        .all(|letter| rest.any(|found| found == letter))
        .then_some(MatchRank::LettersInOrder)
}

/// Whether every one of `typed` can be given a word of `label` that it begins,
/// no two of them the same word.
fn each_begins_its_own_word(typed: &[&str], label: &str) -> bool {
    let mut free: Vec<&str> = label.split_whitespace().collect();
    // Longest first: a shorter word of the query begins whatever a longer one
    // with the same start does and more, so this order never takes a word that
    // a later one needed.
    let mut typed = typed.to_vec();
    typed.sort_by_key(|word| std::cmp::Reverse(word.len()));
    typed.into_iter().all(|start| {
        let found = free.iter().position(|word| word.starts_with(start));
        found.map(|index| free.swap_remove(index)).is_some()
    })
}

/// Indices into `items` of the entries whose label matches `query`, the best
/// match first and equal matches in the order of `items`.
pub(super) fn rank_by_label<T>(items: &[T], query: &str, label: impl Fn(&T) -> &str) -> Vec<usize> {
    let mut ranked: Vec<(MatchRank, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| Some((match_rank(label(item), query)?, index)))
        .collect();
    // A stable sort, so that the order of the items breaks every tie.
    ranked.sort_by_key(|&(rank, _)| rank);
    ranked.into_iter().map(|(_, index)| index).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rank(label: &str, query: &str) -> Option<MatchRank> {
        match_rank(label, query)
    }

    fn ranked(labels: &[&str], query: &str) -> Vec<usize> {
        rank_by_label(labels, query, |label| label)
    }

    /// The user documentation gives these three as ways to reach New Tab.
    #[test]
    fn the_documented_queries_put_new_tab_first() {
        use freminal_common::keybindings::KeyAction;
        for query in ["new t", "tab new", "nt"] {
            let best = rank_by_label(KeyAction::ALL, query, |action| action.display_label())
                .first()
                .map(|&index| KeyAction::ALL[index]);
            assert_eq!(best, Some(KeyAction::NewTab), "{query}");
        }
    }

    #[test]
    fn a_label_that_starts_with_the_query_is_a_prefix_match() {
        assert_eq!(rank("Close Tab", "close t"), Some(MatchRank::Prefix));
        assert_eq!(rank("Close Tab", "c"), Some(MatchRank::Prefix));
    }

    #[test]
    fn words_of_the_query_beginning_words_of_the_label_match_in_any_order() {
        assert_eq!(rank("Close Tab", "tab"), Some(MatchRank::WordStarts));
        assert_eq!(rank("Close Tab", "ta cl"), Some(MatchRank::WordStarts));
        assert_eq!(rank("Move Tab Left", "le mo"), Some(MatchRank::WordStarts));
    }

    #[test]
    fn each_word_of_the_query_needs_a_word_of_the_label_to_itself() {
        // Both begin "Tab", and there is only one.
        assert_ne!(rank("Close Tab", "ta tab"), Some(MatchRank::WordStarts));
        // The longer one takes "Panes"; the shorter still has "Pin".
        assert_eq!(rank("Pin Panes", "p pa"), Some(MatchRank::WordStarts));
    }

    #[test]
    fn the_first_letters_of_the_leading_words_are_initials() {
        assert_eq!(rank("Close Tab", "ct"), Some(MatchRank::Initials));
        assert_eq!(rank("Move Tab Left", "mtl"), Some(MatchRank::Initials));
        assert_eq!(rank("Move Tab Left", "m t"), Some(MatchRank::WordStarts));
        // Not starting at the first word, or skipping one.
        assert_eq!(rank("Move Tab Left", "tl"), Some(MatchRank::LettersInOrder));
        assert_eq!(rank("Move Tab Left", "ml"), Some(MatchRank::LettersInOrder));
    }

    #[test]
    fn a_query_inside_the_label_is_a_substring_match() {
        assert_eq!(rank("Close Tab", "ose"), Some(MatchRank::Substring));
        assert_eq!(rank("Close Tab", "se  ta"), Some(MatchRank::Substring));
    }

    #[test]
    fn letters_in_order_match_across_gaps_and_ignore_spaces() {
        assert_eq!(rank("Close Tab", "lsab"), Some(MatchRank::LettersInOrder));
        assert_eq!(rank("Close Tab", "ls ab"), Some(MatchRank::LettersInOrder));
    }

    #[test]
    fn a_query_whose_letters_are_not_all_there_in_order_does_not_match() {
        assert_eq!(rank("Close Tab", "z"), None);
        assert_eq!(rank("Close Tab", "bat"), None);
        assert_eq!(rank("Close Tab", "close tabs"), None);
        assert_eq!(ranked(&["Close Tab", "New Tab"], "zz"), Vec::<usize>::new());
    }

    #[test]
    fn a_better_kind_of_match_comes_first() {
        let labels = [
            "Scatter",     // letters in order only: s..t
            "Best",        // substring
            "Split Three", // initials
            "Open Stats",  // a word starts with it
            "Stop",        // prefix
        ];
        assert_eq!(rank(labels[0], "st"), Some(MatchRank::LettersInOrder));
        assert_eq!(rank(labels[1], "st"), Some(MatchRank::Substring));
        assert_eq!(rank(labels[2], "st"), Some(MatchRank::Initials));
        assert_eq!(rank(labels[3], "st"), Some(MatchRank::WordStarts));
        assert_eq!(rank(labels[4], "st"), Some(MatchRank::Prefix));
        assert_eq!(ranked(&labels, "st"), vec![4, 3, 2, 1, 0]);
    }

    #[test]
    fn equal_matches_keep_the_order_of_the_items() {
        let labels = ["New Window", "Close Tab", "New Tab", "New Pane"];
        assert_eq!(ranked(&labels, "new"), vec![0, 2, 3]);
    }

    #[test]
    fn an_empty_query_keeps_every_item_in_order() {
        let labels = ["b", "a", ""];
        assert_eq!(ranked(&labels, ""), vec![0, 1, 2]);
        assert_eq!(ranked(&labels, "   "), vec![0, 1, 2]);
    }

    #[test]
    fn ascii_case_and_extra_spaces_are_ignored() {
        assert_eq!(rank("Close Tab", "  CLOSE   tAB "), Some(MatchRank::Prefix));
        assert_eq!(rank("close tab", "CT"), Some(MatchRank::Initials));
    }
}
