// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A filterable list with one highlighted row: which entries a query keeps,
//! which keys the list takes, what each key does, and how it is drawn.
//!
//! The rows may change while a list is open, so the highlight and a pointer
//! click follow the item itself (its [`RowKey`]), never its position: Enter or
//! a click must not run an entry the user was not looking at.
//!
//! [`show_list_content`] draws the filter field, the rows and the footer into
//! whatever holds the list: the command-history palette puts it in its own
//! overlay, and the layout picker and the preset list in the centred window of
//! [`show_list_window`]. Each supplies what a row holds. The decisions under
//! it draw nothing, so they are testable without a frame.
//!
//! A frame goes in this order: take the keys with [`take_list_keys`] before
//! adding the filter field, so Enter and the arrows do not also act on it;
//! filter after the field has taken the frame's typed text; then play the keys
//! with [`resolve_keys`], so they act on the list the user sees.

use std::ffi::OsString;

use egui::{Align2, Color32, Frame, Key};

use super::hover_cursor::HoverAffordance;
use super::window_overlay::window_layer;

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

/// What tells one row from another while the rows change under an open list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum RowKey {
    /// A row the list has of its own, not made from a named item.
    Fixed,
    /// The row of the item known by this.
    Named(OsString),
}

/// An entry a list can show.
pub(super) trait ListItem {
    /// The text the filter matches.
    fn label(&self) -> &str;
    /// The entry's identity, unique among the entries of one list.
    fn key(&self) -> RowKey;
}

/// What the highlight holds on to from one frame to the next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Anchor {
    /// The position `selected` in the filtered list: no row has been shown
    /// there yet, or the filter text just changed.
    #[default]
    Position,
    /// The row of this entry, wherever it is now.
    Row(RowKey),
    /// The highlighted entry was removed. Nothing is highlighted until the
    /// user moves or types, so that Enter cannot run a neighbour of it.
    Removed,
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
/// both ends. With nothing selected, Down goes to the first row and Up to the
/// last. An empty list selects row 0.
const fn step_selection(selected: Option<usize>, len: usize, step: Step) -> usize {
    if len == 0 {
        return 0;
    }
    match (step, selected) {
        (Step::Up, Some(row)) if row > 0 && row < len => row - 1,
        (Step::Up, _) => len - 1,
        (Step::Down, Some(row)) => (row + 1) % len,
        (Step::Down, None) => 0,
    }
}

/// `selected` pulled back inside a list of `len` rows, for when a narrower
/// filter shrinks the list under the highlight.
pub(super) fn clamp_selection(selected: usize, len: usize) -> usize {
    selected.min(len.saturating_sub(1))
}

/// What `key` does with `selected` highlighted in a filtered list of `len`.
const fn key_effect(key: ListKey, selected: Option<usize>, len: usize) -> ListEffect {
    match key {
        ListKey::Escape => ListEffect::Close,
        ListKey::Up | ListKey::Down if len == 0 => ListEffect::None,
        ListKey::Up => ListEffect::Select(step_selection(selected, len, Step::Up)),
        ListKey::Down => ListEffect::Select(step_selection(selected, len, Step::Down)),
        ListKey::Enter => match selected {
            Some(row) if row < len => ListEffect::Choose(row),
            Some(_) | None => ListEffect::None,
        },
    }
}

/// Play `keys`, in press order, against a list of `len` rows with `selected`
/// highlighted, if any row is. Returns the resulting selection and the decision
/// that ended the sequence (a choice or a close), or [`ListEffect::None`] if
/// none did. Keys after the deciding one are dropped.
pub(super) fn resolve_keys(
    keys: &[ListKey],
    mut selected: Option<usize>,
    len: usize,
) -> (Option<usize>, ListEffect) {
    for &key in keys {
        match key_effect(key, selected, len) {
            ListEffect::None => {}
            ListEffect::Select(row) => selected = Some(row),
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
///
/// The auto-repeat of a held `Enter` is removed too, but chooses nothing: the
/// `Enter` that opened a list, held a moment too long, would otherwise run an
/// entry nobody had looked at. A held arrow keeps moving the highlight.
pub(super) fn take_list_keys(input: &mut egui::InputState) -> Vec<ListKey> {
    let mut taken = Vec::new();
    input.events.retain(|event| {
        if let egui::Event::Key {
            key,
            pressed: true,
            repeat,
            modifiers,
            ..
        } = event
            && modifiers.is_none()
            && let Some(list_key) = list_key(*key)
        {
            match (list_key, *repeat) {
                (ListKey::Enter, true) => {}
                (ListKey::Up | ListKey::Down | ListKey::Escape, _) | (ListKey::Enter, false) => {
                    taken.push(list_key);
                }
            }
            return false;
        }
        true
    });
    taken
}

/// Whether the highlighted row is still to be scrolled into view without a key
/// having moved it, as when a list opens.
///
/// A list starts out [`Self::Pending`]: egui remembers where a list of the same
/// id was scrolled to, so one that opens again would otherwise highlight a row
/// that is out of view, and `Enter` would choose it unseen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Reveal {
    /// Scroll to the highlighted row once the window has its size.
    #[default]
    Pending,
    /// Leave the scroll position to the keys and the user.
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
    /// What the highlight holds on to.
    pub(super) anchor: Anchor,
}

impl ListState {
    /// The highlighted position among `filtered`, the rows of this frame. An
    /// anchored entry that is no longer among them has been removed.
    fn highlighted<T: ListItem>(&self, items: &[T], filtered: &[usize]) -> Option<usize> {
        match &self.anchor {
            Anchor::Position => Some(clamp_selection(self.selected, filtered.len())),
            Anchor::Row(key) => filtered
                .iter()
                .position(|&index| items.get(index).is_some_and(|item| item.key() == *key)),
            Anchor::Removed => None,
        }
    }

    /// Highlight `selected` of `filtered`, holding on to the entry there.
    fn highlight<T: ListItem>(&mut self, selected: Option<usize>, items: &[T], filtered: &[usize]) {
        let Some(position) = selected else {
            self.anchor = Anchor::Removed;
            return;
        };
        self.selected = position;
        self.anchor = filtered
            .get(position)
            .and_then(|&index| items.get(index))
            .map_or(Anchor::Position, |item| Anchor::Row(item.key()));
    }
}

/// How many of the matching rows a list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RowLimit {
    /// Every match.
    Unlimited,
    /// The first this many matches. The entries after them are not in the
    /// list: none can be highlighted, and a highlighted one that is pushed
    /// past the limit counts as removed.
    Capped(usize),
}

/// Whether a list or a search bar is the one the keyboard is for this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListInput {
    /// Its keys are taken from the frame's input, and its filter field pulls
    /// the focus.
    Takes,
    /// It is only drawn and clicked; the keyboard belongs to something else.
    /// Its filter field gives the focus up if it has it.
    Leaves,
}

/// What tells one list from another.
#[derive(Debug, Clone, Copy)]
pub(super) struct ListWindow {
    /// The title; for a [`show_list_window`] window, also its identity in egui.
    pub(super) title: &'static str,
    /// The identity of the scrolling list.
    pub(super) list_id: &'static str,
    /// The line of key hints under the list.
    pub(super) footer: &'static str,
    /// Lines saying what the list is for, shown above the rows.
    pub(super) notes: &'static [&'static str],
    /// How many matching rows are shown.
    pub(super) row_limit: RowLimit,
}

impl ListWindow {
    /// The egui layer [`show_list_window`] draws this window in (see
    /// [`window_layer`]).
    pub(super) fn layer(self) -> egui::LayerId {
        window_layer(self.title)
    }
}

/// What the user decided in a list this frame.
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

/// Draw a centred window holding [`show_list_content`] for one frame. The list
/// takes the keyboard. The caller closes it on any outcome but
/// [`ListOutcome::Idle`].
pub(super) fn show_list_window<T: ListItem>(
    ctx: &egui::Context,
    window: ListWindow,
    state: &mut ListState,
    items: &[T],
    empty_hint: impl FnOnce() -> String,
    row: impl Fn(&mut egui::Ui, &T),
) -> ListOutcome {
    let mut outcome = ListOutcome::Idle;

    let layer = window.layer();
    egui::Window::new(window.title)
        .id(layer.id)
        .order(layer.order)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            ui.set_min_width(360.0);
            ui.set_max_width(560.0);
            outcome =
                show_list_content(ui, window, ListInput::Takes, state, items, empty_hint, row);
        });

    outcome
}

/// Settle the focus of a surface's text field, `id`, before the field is added
/// to `ui`.
///
/// A field reads the frame's typed text while it is added, if it has the focus
/// then. So the focus moves with the keyboard before that: a field whose surface
/// does not have it takes none of the text of the frame it loses it in, and one
/// whose surface does takes the text of the first such frame.
pub(super) fn focus_before_field(ui: &egui::Ui, id: egui::Id, input: ListInput) {
    ui.memory_mut(|memory| match input {
        ListInput::Takes if !memory.has_focus(id) => memory.request_focus(id),
        ListInput::Takes => {}
        ListInput::Leaves => memory.surrender_focus(id),
    });
}

/// Draw a filter field over `items`, the matching rows and the footer into
/// `ui` for one frame.
///
/// `row` draws one item, and `empty_hint` is shown when there are no items at
/// all. With [`ListInput::Takes`], Up/Down/Enter/Escape are consumed so they
/// reach neither the filter field nor the terminal.
pub(super) fn show_list_content<T: ListItem>(
    ui: &mut egui::Ui,
    window: ListWindow,
    input: ListInput,
    state: &mut ListState,
    items: &[T],
    empty_hint: impl FnOnce() -> String,
    row: impl Fn(&mut egui::Ui, &T),
) -> ListOutcome {
    let mut outcome = ListOutcome::Idle;

    // Take the keys before the filter field is added so Enter and the arrows
    // do not also act on the TextEdit. They are applied after the field has
    // taken this frame's typed text, so they act on the list the user is
    // looking at.
    let keys = match input {
        ListInput::Takes => ui.input_mut(take_list_keys),
        ListInput::Leaves => Vec::new(),
    };

    // Its own identity, known before the field is added. `ui` is the surface's
    // own, so no two panes share it.
    let id = ui.make_persistent_id("filter_query");
    focus_before_field(ui, id, input);
    let response = ui.add(
        egui::TextEdit::singleline(&mut state.query)
            .id(id)
            .hint_text("Filter…")
            .desired_width(f32::INFINITY)
            // Hold focus so Tab and clicks inside the dialog do not
            // bounce focus back to the terminal.
            .lock_focus(true),
    );
    // Pull focus every frame the field lacks it; requesting once on
    // open is not enough.
    match input {
        ListInput::Takes if !response.has_focus() => response.request_focus(),
        // A click on the field asks for the focus as it is added, and text
        // goes to whatever has it.
        ListInput::Leaves if response.has_focus() => response.surrender_focus(),
        ListInput::Takes | ListInput::Leaves => {}
    }
    if response.changed() {
        // New text is the user asking for a different list, so the
        // highlight goes by position again.
        state.anchor = Anchor::Position;
        if state.on_filter == FilterHighlight::ReturnsToFirst {
            state.selected = 0;
            state.reveal = Reveal::Pending;
        }
    }
    // Derive the rows from the text as it stands now, so the keys and
    // the list drawn below agree with the field above.
    let mut filtered = filter_by_label(items, &state.query, ListItem::label);
    if let RowLimit::Capped(limit) = window.row_limit {
        filtered.truncate(limit);
    }
    let before = state.highlighted(items, &filtered);
    // The highlighted entry may have moved because the rows did.
    let shifted = matches!(state.anchor, Anchor::Row(_)) && before != Some(state.selected);
    let (selected, decision) = resolve_keys(&keys, before, filtered.len());
    state.highlight(selected, items, &filtered);
    let selection_move = if selected == before && !shifted && state.reveal == Reveal::NotNeeded {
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
            selected,
            selection_move,
            &row,
        );
        if let Some(index) = clicked {
            outcome = ListOutcome::Chosen(index);
        }
    }

    ui.separator();
    ui.small(window.footer);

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
pub(super) fn show_rows<T: ListItem>(
    ui: &mut egui::Ui,
    list_id: &str,
    items: &[T],
    filtered: &[usize],
    selected: Option<usize>,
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
                let selection = if Some(position) == selected {
                    RowSelection::Selected
                } else {
                    RowSelection::Unselected
                };
                // Named after the entry, so that a press or a release is
                // credited to the entry the user saw, wherever it is now.
                let id = ui.unique_id().with(("list_row", item.key()));
                let response = list_row(ui, id, selection, |ui| row(ui, item));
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
/// chooses the row. `id` is what egui knows the row by.
fn list_row(
    ui: &mut egui::Ui,
    id: egui::Id,
    selection: RowSelection,
    content: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let fill = match selection {
        RowSelection::Selected => ui.visuals().selection.bg_fill,
        RowSelection::Unselected => Color32::TRANSPARENT,
    };
    let rect = Frame::NONE
        .fill(fill)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            // Span the list so the whole row, not just its text, is the
            // click target and the selection highlight.
            ui.set_min_width(ui.available_width());
            content(ui);
        })
        .response
        .rect;
    ui.interact(rect, id, egui::Sense::click()).clickable()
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
        assert_eq!(step_selection(Some(0), 3, Step::Down), 1);
        assert_eq!(step_selection(Some(2), 3, Step::Down), 0);
        assert_eq!(step_selection(Some(1), 3, Step::Up), 0);
        assert_eq!(step_selection(Some(0), 3, Step::Up), 2);
        assert_eq!(step_selection(Some(0), 0, Step::Down), 0);
    }

    #[test]
    fn up_from_past_the_end_selects_the_last_row() {
        assert_eq!(step_selection(Some(7), 3, Step::Up), 2);
    }

    #[test]
    fn with_nothing_highlighted_enter_does_nothing_and_the_arrows_start_at_an_end() {
        assert_eq!(key_effect(ListKey::Enter, None, 3), ListEffect::None);
        assert_eq!(key_effect(ListKey::Down, None, 3), ListEffect::Select(0));
        assert_eq!(key_effect(ListKey::Up, None, 3), ListEffect::Select(2));
    }

    #[test]
    fn selection_is_clamped_when_the_list_shrinks() {
        assert_eq!(clamp_selection(5, 2), 1);
        assert_eq!(clamp_selection(1, 2), 1);
        assert_eq!(clamp_selection(3, 0), 0);
    }

    #[test]
    fn keys_map_to_effects() {
        assert_eq!(key_effect(ListKey::Escape, Some(0), 0), ListEffect::Close);
        assert_eq!(key_effect(ListKey::Down, Some(0), 3), ListEffect::Select(1));
        assert_eq!(key_effect(ListKey::Up, Some(0), 3), ListEffect::Select(2));
        assert_eq!(
            key_effect(ListKey::Enter, Some(1), 3),
            ListEffect::Choose(1)
        );
    }

    #[test]
    fn navigation_and_enter_do_nothing_on_an_empty_list() {
        assert_eq!(key_effect(ListKey::Up, Some(0), 0), ListEffect::None);
        assert_eq!(key_effect(ListKey::Down, Some(0), 0), ListEffect::None);
        assert_eq!(key_effect(ListKey::Enter, Some(0), 0), ListEffect::None);
    }

    #[test]
    fn keys_after_the_deciding_one_are_dropped() {
        assert_eq!(
            resolve_keys(&[ListKey::Down, ListKey::Enter, ListKey::Down], Some(0), 3),
            (Some(1), ListEffect::Choose(1))
        );
        assert_eq!(
            resolve_keys(&[ListKey::Escape, ListKey::Enter], Some(2), 3),
            (Some(2), ListEffect::Close)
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

    /// The keys taken, and the events left, in each of two frames with `key`
    /// going down in the first and still down in the second, so that egui
    /// marks the second press a repeat.
    fn held_over_two_frames(key: Key) -> Vec<(Vec<ListKey>, Vec<egui::Event>)> {
        let ctx = egui::Context::default();
        (0..2)
            .map(|_| {
                let raw = egui::RawInput {
                    events: vec![key_event(key, true, Modifiers::NONE)],
                    ..egui::RawInput::default()
                };
                let mut seen = (Vec::new(), Vec::new());
                let output = ctx.run_ui(raw, |ui| {
                    seen = ui.input_mut(|input| {
                        let taken = take_list_keys(input);
                        (taken, input.events.clone())
                    });
                });
                output.drop_without_applying_deltas();
                seen
            })
            .collect()
    }

    #[test]
    fn the_repeat_of_a_held_enter_is_removed_and_chooses_nothing() {
        assert_eq!(
            held_over_two_frames(Key::Enter),
            vec![(vec![ListKey::Enter], Vec::new()), (Vec::new(), Vec::new())]
        );
    }

    #[test]
    fn a_held_arrow_keeps_repeating() {
        for (key, list_key) in [(Key::ArrowUp, ListKey::Up), (Key::ArrowDown, ListKey::Down)] {
            assert_eq!(
                held_over_two_frames(key),
                vec![(vec![list_key], Vec::new()), (vec![list_key], Vec::new())],
                "{key:?}"
            );
        }
    }
}
