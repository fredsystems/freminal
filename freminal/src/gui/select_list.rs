// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A filterable list with one highlighted row: which entries a query keeps,
//! which keys the list takes, what each key does, and the window that shows it.
//!
//! The layout picker and the preset list both show one through
//! [`show_list_window`] and supply what a row holds. The decisions under it
//! draw nothing, so they are testable without a frame.
//!
//! A frame uses them in this order: take the keys with [`take_list_keys`]
//! before adding the filter field, so Enter and the arrows do not also act on
//! it; filter after the field has taken the frame's typed text; then play the
//! keys with [`resolve_keys`], so they act on the list the user sees.

use egui::{Align2, Color32, Frame, Key};

use super::hover_cursor::HoverAffordance;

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

/// Whether the highlighted row is still to be scrolled into view without a key
/// having moved it, as when a list opens on a row other than its first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Reveal {
    /// Scroll to the highlighted row once the window has its size.
    Pending,
    /// Leave the scroll position to the keys and the user.
    #[default]
    NotNeeded,
}

/// What a change of the filter text does to the highlight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum FilterHighlight {
    /// It stays at the same position in the list.
    #[default]
    Keeps,
    /// It goes to the first row that matches, for a list whose highlight does
    /// not start there.
    ReturnsToFirst,
}

/// The editable state of an open list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct ListState {
    /// The filter text.
    pub(super) query: String,
    /// Index into the filtered list of the highlighted row.
    pub(super) selected: usize,
    /// Whether the highlighted row is still to be scrolled into view.
    pub(super) reveal: Reveal,
    /// What typing in the filter does to the highlight.
    pub(super) on_filter: FilterHighlight,
}

/// What tells one list window from another.
#[derive(Debug, Clone, Copy)]
pub(super) struct ListWindow {
    /// The window's title, which is also its identity in egui.
    pub(super) title: &'static str,
    /// The identity of the scrolling list.
    pub(super) list_id: &'static str,
    /// The line of key hints under the list.
    pub(super) footer: &'static str,
    /// Lines saying what the list is for, shown above the rows.
    pub(super) notes: &'static [&'static str],
}

/// What the user decided in a list window this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ListOutcome {
    /// Nothing was decided.
    Idle,
    /// The item at this index of the unfiltered items was chosen.
    Chosen(usize),
    /// The list was dismissed.
    Closed,
}

/// Whether a row is the highlighted one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowSelection {
    Selected,
    Unselected,
}

/// Draw a centred window holding a filter field over `items` for one frame.
///
/// `label` is what the filter matches, `row` draws one item, and `empty_hint`
/// is shown when there are no items at all. Up/Down/Enter/Escape are consumed
/// so they reach neither the filter field nor the terminal. The caller closes
/// the list on any outcome but [`ListOutcome::Idle`].
pub(super) fn show_list_window<T>(
    ctx: &egui::Context,
    window: ListWindow,
    state: &mut ListState,
    items: &[T],
    label: impl Fn(&T) -> &str,
    empty_hint: impl FnOnce() -> String,
    row: impl Fn(&mut egui::Ui, &T),
) -> ListOutcome {
    let mut outcome = ListOutcome::Idle;

    // Take the keys before the filter field is added so Enter and the arrows
    // do not also act on the TextEdit. They are applied after the field has
    // taken this frame's typed text, so they act on the list the user is
    // looking at.
    let keys = ctx.input_mut(take_list_keys);

    egui::Window::new(window.title)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_min_width(360.0);
            ui.set_max_width(560.0);

            let response = ui.add(
                egui::TextEdit::singleline(&mut state.query)
                    .hint_text("Filter…")
                    .desired_width(f32::INFINITY)
                    // Hold focus so Tab and clicks inside the dialog do not
                    // bounce focus back to the terminal.
                    .lock_focus(true),
            );
            // Pull focus every frame the field lacks it; requesting once on
            // open is not enough.
            if !response.has_focus() {
                response.request_focus();
            }
            if response.changed() && state.on_filter == FilterHighlight::ReturnsToFirst {
                state.selected = 0;
                state.reveal = Reveal::Pending;
            }
            // Derive the rows from the text as it stands now, so the keys and
            // the list drawn below agree with the field above.
            let filtered = filter_by_label(items, &state.query, label);
            let before = clamp_selection(state.selected, filtered.len());
            let (selected, decision) = resolve_keys(&keys, before, filtered.len());
            state.selected = selected;
            let selection_move = if selected == before && state.reveal == Reveal::NotNeeded {
                SelectionMove::Unchanged
            } else {
                SelectionMove::Moved
            };
            // A window is measured before it is first shown, when there is
            // nothing to scroll yet.
            if !ui.is_sizing_pass() {
                state.reveal = Reveal::NotNeeded;
            }
            match decision {
                ListEffect::Choose(position) => {
                    if let Some(&index) = filtered.get(position) {
                        outcome = ListOutcome::Chosen(index);
                    }
                }
                ListEffect::Close => outcome = ListOutcome::Closed,
                ListEffect::None | ListEffect::Select(_) => {}
            }

            ui.separator();

            for &note in window.notes {
                ui.add(egui::Label::new(note).wrap());
            }

            if items.is_empty() {
                ui.label(empty_hint());
            } else if filtered.is_empty() {
                ui.label("No matches.");
            } else {
                let (_, clicked) = show_rows(
                    ui,
                    window.list_id,
                    items,
                    &filtered,
                    state.selected,
                    selection_move,
                    &row,
                );
                if let Some(index) = clicked {
                    outcome = ListOutcome::Chosen(index);
                }
            }

            ui.separator();
            ui.small(window.footer);
        });

    outcome
}

/// Draw the scrolling list of `filtered` rows with `selected` highlighted, and
/// return the scroll area with the highlighted row's rectangle, and the index
/// of the item clicked.
///
/// When the keyboard just moved the selection (`selection_move`) the
/// highlighted row is scrolled into view by the least amount that shows it,
/// so stepping through a long list keeps the highlight visible without the
/// list jumping. A mouse wheel or click never triggers it, so the list stays
/// where the user scrolled it.
pub(super) fn show_rows<T>(
    ui: &mut egui::Ui,
    list_id: &str,
    items: &[T],
    filtered: &[usize],
    selected: usize,
    selection_move: SelectionMove,
    row: &impl Fn(&mut egui::Ui, &T),
) -> (
    egui::scroll_area::ScrollAreaOutput<Option<egui::Rect>>,
    Option<usize>,
) {
    let mut clicked = None;
    let scroll = egui::ScrollArea::vertical()
        .id_salt(list_id)
        .max_height(360.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut selected_rect = None;
            for (position, &index) in filtered.iter().enumerate() {
                let Some(item) = items.get(index) else {
                    continue;
                };
                let selection = if position == selected {
                    RowSelection::Selected
                } else {
                    RowSelection::Unselected
                };
                let response = list_row(ui, selection, |ui| row(ui, item));
                if selection == RowSelection::Selected {
                    selected_rect = Some(response.rect);
                    if selection_move == SelectionMove::Moved {
                        response.scroll_to_me(None);
                    }
                }
                if response.clicked() {
                    clicked = Some(index);
                }
            }
            selected_rect
        });
    (scroll, clicked)
}

/// Draw one row around `content` and return its response; a click on it
/// chooses the row.
fn list_row(
    ui: &mut egui::Ui,
    selection: RowSelection,
    content: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let fill = match selection {
        RowSelection::Selected => ui.visuals().selection.bg_fill,
        RowSelection::Unselected => Color32::TRANSPARENT,
    };
    Frame::NONE
        .fill(fill)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            // Span the list so the whole row, not just its text, is the
            // click target and the selection highlight.
            ui.set_min_width(ui.available_width());
            content(ui);
        })
        .response
        .interact(egui::Sense::click())
        .clickable()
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
