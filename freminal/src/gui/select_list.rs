// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The decisions behind a filterable list with one highlighted row: which
//! entries a query keeps, which keys the list takes, and what each key does.
//!
//! An overlay that shows such a list (the layout picker) feeds these input and
//! draws the result. Nothing here draws, so everything is testable without a
//! frame.
//!
//! A frame uses them in this order: take the keys with [`take_list_keys`]
//! before adding the filter field, so Enter and the arrows do not also act on
//! it; filter again after the field has taken the frame's typed text; then
//! play the keys with [`resolve_keys`], so they act on the list the user sees.

use egui::Key;

/// Whether the keyboard moved the selection this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SelectionMove {
    /// Up or Down changed the highlighted row; scroll it into view.
    Moved,
    /// The highlight did not move by key; leave the scroll position alone.
    Unchanged,
}

/// A key a list reacts to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListKey {
    /// Move the selection to the previous row.
    Up,
    /// Move the selection to the next row.
    Down,
    /// Choose the selected row.
    Enter,
    /// Close the list.
    Escape,
}

/// What a [`ListKey`] does to the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListEffect {
    /// The key changes nothing (an empty list ignores Up, Down and Enter).
    None,
    /// The selection moves to this row.
    Select(usize),
    /// Choose the row at this index of the filtered list.
    Choose(usize),
    /// Close the list.
    Close,
}

/// Indices into `items` of the entries whose label contains `query`, ignoring
/// ASCII case. An empty query keeps every entry. Order is preserved.
pub(super) fn filter_by_label<T>(
    items: &[T],
    query: &str,
    label: impl Fn(&T) -> &str,
) -> Vec<usize> {
    let needle = query.to_ascii_lowercase();
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| label(item).to_ascii_lowercase().contains(&needle))
        .map(|(index, _)| index)
        .collect()
}

/// A one-row move of the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Up,
    Down,
}

/// The selection after moving one row in a list of `len` rows, wrapping at
/// both ends. An empty list selects row 0.
const fn step_selection(selected: usize, len: usize, step: Step) -> usize {
    if len == 0 {
        return 0;
    }
    match step {
        Step::Up => {
            if selected == 0 || selected >= len {
                len - 1
            } else {
                selected - 1
            }
        }
        Step::Down => (selected + 1) % len,
    }
}

/// `selected` pulled back inside a list of `len` rows, for when a narrower
/// filter shrinks the list under the highlight.
pub(super) fn clamp_selection(selected: usize, len: usize) -> usize {
    selected.min(len.saturating_sub(1))
}

/// What `key` does with `selected` highlighted in a filtered list of `len`.
const fn key_effect(key: ListKey, selected: usize, len: usize) -> ListEffect {
    match key {
        ListKey::Escape => ListEffect::Close,
        ListKey::Up | ListKey::Down if len == 0 => ListEffect::None,
        ListKey::Up => ListEffect::Select(step_selection(selected, len, Step::Up)),
        ListKey::Down => ListEffect::Select(step_selection(selected, len, Step::Down)),
        ListKey::Enter => {
            if selected < len {
                ListEffect::Choose(selected)
            } else {
                ListEffect::None
            }
        }
    }
}

/// Play `keys`, in press order, against a list of `len` rows with `selected`
/// highlighted. Returns the resulting selection and the decision that ended
/// the sequence (a choice or a close), or [`ListEffect::None`] if none did.
/// Keys after the deciding one are dropped.
pub(super) fn resolve_keys(
    keys: &[ListKey],
    mut selected: usize,
    len: usize,
) -> (usize, ListEffect) {
    for &key in keys {
        match key_effect(key, selected, len) {
            ListEffect::None => {}
            ListEffect::Select(row) => selected = row,
            decisive @ (ListEffect::Choose(_) | ListEffect::Close) => return (selected, decisive),
        }
    }
    (selected, ListEffect::None)
}

/// The list key `key` stands for, if any.
const fn list_key(key: Key) -> Option<ListKey> {
    match key {
        Key::ArrowUp => Some(ListKey::Up),
        Key::ArrowDown => Some(ListKey::Down),
        Key::Enter => Some(ListKey::Enter),
        Key::Escape => Some(ListKey::Escape),
        _ => None,
    }
}

/// Remove the list's key presses from this frame's input and return them in
/// press order. Only presses with no modifiers at all are taken, so
/// Shift+Enter and the like stay with whoever else wants them.
pub(super) fn take_list_keys(input: &mut egui::InputState) -> Vec<ListKey> {
    let mut taken = Vec::new();
    input.events.retain(|event| {
        if let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
            && modifiers.is_none()
            && let Some(list_key) = list_key(*key)
        {
            taken.push(list_key);
            return false;
        }
        true
    });
    taken
}

#[cfg(test)]
mod tests {
    use egui::Modifiers;

    use super::*;

    #[test]
    fn filtering_ignores_ascii_case_and_keeps_order() {
        let items = ["Dev", "Ops", "devops"];
        assert_eq!(filter_by_label(&items, "", |item| item), vec![0, 1, 2]);
        assert_eq!(filter_by_label(&items, "DEV", |item| item), vec![0, 2]);
        assert_eq!(
            filter_by_label(&items, "zzz", |item| item),
            Vec::<usize>::new()
        );
    }

    #[test]
    fn selection_wraps_at_both_ends() {
        assert_eq!(step_selection(0, 3, Step::Down), 1);
        assert_eq!(step_selection(2, 3, Step::Down), 0);
        assert_eq!(step_selection(1, 3, Step::Up), 0);
        assert_eq!(step_selection(0, 3, Step::Up), 2);
        assert_eq!(step_selection(0, 0, Step::Down), 0);
    }

    #[test]
    fn up_from_past_the_end_selects_the_last_row() {
        assert_eq!(step_selection(7, 3, Step::Up), 2);
    }

    #[test]
    fn selection_is_clamped_when_the_list_shrinks() {
        assert_eq!(clamp_selection(5, 2), 1);
        assert_eq!(clamp_selection(1, 2), 1);
        assert_eq!(clamp_selection(3, 0), 0);
    }

    #[test]
    fn keys_map_to_effects() {
        assert_eq!(key_effect(ListKey::Escape, 0, 0), ListEffect::Close);
        assert_eq!(key_effect(ListKey::Down, 0, 3), ListEffect::Select(1));
        assert_eq!(key_effect(ListKey::Up, 0, 3), ListEffect::Select(2));
        assert_eq!(key_effect(ListKey::Enter, 1, 3), ListEffect::Choose(1));
    }

    #[test]
    fn navigation_and_enter_do_nothing_on_an_empty_list() {
        assert_eq!(key_effect(ListKey::Up, 0, 0), ListEffect::None);
        assert_eq!(key_effect(ListKey::Down, 0, 0), ListEffect::None);
        assert_eq!(key_effect(ListKey::Enter, 0, 0), ListEffect::None);
    }

    #[test]
    fn keys_after_the_deciding_one_are_dropped() {
        assert_eq!(
            resolve_keys(&[ListKey::Down, ListKey::Enter, ListKey::Down], 0, 3),
            (1, ListEffect::Choose(1))
        );
        assert_eq!(
            resolve_keys(&[ListKey::Escape, ListKey::Enter], 2, 3),
            (2, ListEffect::Close)
        );
    }

    fn key_event(key: Key, pressed: bool, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        }
    }

    #[test]
    fn only_unmodified_presses_of_list_keys_leave_the_event_list() {
        let left = vec![
            key_event(Key::Enter, true, Modifiers::SHIFT),
            key_event(Key::ArrowUp, false, Modifiers::NONE),
            key_event(Key::A, true, Modifiers::NONE),
            egui::Event::Text("a".to_owned()),
        ];
        let mut input = egui::InputState::default();
        input.events.clone_from(&left);
        input
            .events
            .insert(1, key_event(Key::ArrowDown, true, Modifiers::NONE));
        input
            .events
            .push(key_event(Key::Escape, true, Modifiers::NONE));

        assert_eq!(
            take_list_keys(&mut input),
            vec![ListKey::Down, ListKey::Escape]
        );
        assert_eq!(input.events, left);
    }
}
