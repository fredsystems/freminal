// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A filterable list with one highlighted row: which entries a query keeps,
//! which keys the list takes, what each key does, and how it is drawn.
//!
//! An entry may be listed but [`Availability::Unavailable`]: it stays in its
//! place, greyed, and is never the highlight, so neither Enter nor a click can
//! choose it. When the entry that would be highlighted by position is such a
//! one, nothing is highlighted: moving on to another would let Enter act on an
//! entry other than the one the query or the position points at.
//!
//! The rows may change while a list is open, so the highlight and a pointer
//! click follow the item itself (its [`RowKey`]), never its position: Enter or
//! a click must not run an entry the user was not looking at.
//!
//! [`show_list_content`] draws the filter field, the rows and the footer into
//! whatever holds the list: the command-history palette puts it in its own
//! overlay, and the layout picker, the preset list and the command palette in
//! the centred window of [`show_list_window`]. Each supplies what a row holds.
//! The decisions under it draw nothing, so they are testable without a frame.
//!
//! A frame goes in this order: take the keys with [`take_list_keys`] before
//! adding the filter field, so Enter and the arrows do not also act on it;
//! filter after the field has taken the frame's typed text; then play the keys
//! with [`resolve_keys`], so they act on the list the user sees.

use std::ffi::OsString;
use std::ops::RangeInclusive;

use egui::{Align2, Color32, Frame, Key};

use super::chrome_paint::row::{RowState, item_row};
use super::chrome_paint::surface::ChromeShape;
use super::hover_cursor::HoverAffordance;
use super::match_rank::rank_by_label;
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

/// Whether an entry can be chosen as things stand.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Availability {
    /// It can be highlighted and chosen.
    Available,
    /// It is listed, greyed, and can be neither highlighted nor chosen.
    Unavailable,
}

/// An entry a list can show.
pub(super) trait ListItem {
    /// The text the filter matches.
    fn label(&self) -> &str;
    /// The entry's identity, unique among the entries of one list.
    fn key(&self) -> RowKey;
    /// Whether the entry can be chosen now. It may differ from frame to frame.
    fn availability(&self) -> Availability {
        Availability::Available
    }
}

/// Which entries the filter text keeps, and in what order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Matching {
    /// Those whose label contains the text, in the order of the entries.
    #[default]
    Substring,
    /// Those whose label matches the text in any of the ways of
    /// [`super::match_rank`], the best match first.
    Ranked,
}

/// What a row looks like.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum RowDrawing {
    /// A plain strip holding whatever the list's `row` closure draws.
    #[default]
    Plain,
    /// An item of the chrome in this shape: the entry's label, and at the
    /// right whatever the list's `row` closure draws.
    Item(ChromeShape),
}

/// Which scrolling list [`show_rows`] draws, and how its rows look. An
/// identity alone stands for a list of [`RowDrawing::Plain`] rows.
#[derive(Debug, Clone, Copy)]
pub(super) struct RowList<'a> {
    /// The identity of the scrolling list.
    pub(super) id: &'a str,
    /// What its rows look like.
    pub(super) drawing: RowDrawing,
    /// The position of a row to scroll into view although it is not
    /// highlighted: the one the filter text points at, when it cannot be
    /// chosen, so that the user sees why `Enter` does nothing.
    pub(super) show: Option<usize>,
}

impl<'a> From<&'a str> for RowList<'a> {
    fn from(id: &'a str) -> Self {
        Self {
            id,
            drawing: RowDrawing::Plain,
            show: None,
        }
    }
}

/// What the highlight holds on to from one frame to the next.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Anchor {
    /// The position `selected` in the filtered list: no row has been shown
    /// there yet, the filter text just changed, or the row there is one of the
    /// list's own, highlighted only because no entry matches
    /// ([`FilterHighlight::ReturnsToFirst`]).
    #[default]
    Position,
    /// The row of this entry, wherever it is now.
    Row(RowKey),
    /// The highlighted entry was removed or became unavailable, or the entry
    /// at the position to highlight is unavailable. Nothing is highlighted
    /// until the user moves or types, so that Enter cannot run a neighbour of
    /// it.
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

/// Indices into `items` of the entries `query` keeps, matched as `matching`
/// says, in the order the list shows them.
fn matching_rows<T: ListItem>(items: &[T], query: &str, matching: Matching) -> Vec<usize> {
    match matching {
        Matching::Substring => filter_by_label(items, query, ListItem::label),
        Matching::Ranked => rank_by_label(items, query, ListItem::label),
    }
}

/// Whether each row of `filtered` can be chosen, in the order shown.
fn availability_of<T: ListItem>(items: &[T], filtered: &[usize]) -> Vec<Availability> {
    filtered
        .iter()
        .map(|&index| {
            items
                .get(index)
                .map_or(Availability::Unavailable, ListItem::availability)
        })
        .collect()
}

/// The position in `filtered` of the first row made from a named item, or of
/// the first row when the list's own are all there is.
fn first_entry<T: ListItem>(items: &[T], filtered: &[usize]) -> usize {
    filtered
        .iter()
        .position(|&index| {
            items
                .get(index)
                .is_some_and(|item| item.key() != RowKey::Fixed)
        })
        .unwrap_or(0)
}

/// A one-row move of the selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Up,
    Down,
}

/// The selection after moving from `selected` to the nearest available row in
/// the direction of `step`, wrapping at both ends. With nothing selected, Down
/// goes to the first available row and Up to the last. `None` when no row is
/// available.
fn step_selection(selected: Option<usize>, rows: &[Availability], step: Step) -> Option<usize> {
    let len = rows.len();
    let mut row = selected;
    for _ in 0..len {
        let next = match (step, row) {
            (Step::Up, Some(row)) if row > 0 && row < len => row - 1,
            (Step::Up, _) => len - 1,
            (Step::Down, Some(row)) => (row + 1) % len,
            (Step::Down, None) => 0,
        };
        if rows.get(next) == Some(&Availability::Available) {
            return Some(next);
        }
        row = Some(next);
    }
    None
}

/// `selected` pulled back inside a list of `len` rows, for when a narrower
/// filter shrinks the list under the highlight.
pub(super) fn clamp_selection(selected: usize, len: usize) -> usize {
    selected.min(len.saturating_sub(1))
}

/// What `key` does with `selected` highlighted in a filtered list of `rows`.
fn key_effect(key: ListKey, selected: Option<usize>, rows: &[Availability]) -> ListEffect {
    let step =
        |step| step_selection(selected, rows, step).map_or(ListEffect::None, ListEffect::Select);
    match key {
        ListKey::Escape => ListEffect::Close,
        ListKey::Up => step(Step::Up),
        ListKey::Down => step(Step::Down),
        ListKey::Enter => match selected {
            Some(row) if rows.get(row) == Some(&Availability::Available) => ListEffect::Choose(row),
            Some(_) | None => ListEffect::None,
        },
    }
}

/// Play `keys`, in press order, against a list of `rows` with `selected`
/// highlighted, if any row is. Returns the resulting selection and the decision
/// that ended the sequence (a choice or a close), or [`ListEffect::None`] if
/// none did. Keys after the deciding one are dropped.
pub(super) fn resolve_keys(
    keys: &[ListKey],
    mut selected: Option<usize>,
    rows: &[Availability],
) -> (Option<usize>, ListEffect) {
    for &key in keys {
        match key_effect(key, selected, rows) {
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
    /// Scroll to the highlighted row once the window has its size and the list
    /// has a row.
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
    /// It goes to the first entry that matches, passing over the rows the list
    /// has of its own ([`RowKey::Fixed`]) unless nothing else matches. The
    /// list also opens there, unless it is given a row to open on. While no
    /// entry matches, the first that arrives is highlighted, unless the user
    /// has moved the highlight to a row of the list's own or the highlighted
    /// entry was removed ([`Anchor::Removed`]).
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
    /// Which entries the filter text keeps, and in what order.
    pub(super) matching: Matching,
    /// What the rows look like.
    pub(super) drawing: RowDrawing,
    /// What the highlight holds on to.
    pub(super) anchor: Anchor,
}

impl ListState {
    /// The highlighted position among `filtered`, the rows of this frame. An
    /// anchored entry that is no longer among them has been removed. An
    /// unavailable row is never the highlight.
    fn highlighted<T: ListItem>(&self, items: &[T], filtered: &[usize]) -> Option<usize> {
        let position = match &self.anchor {
            Anchor::Position => Some(clamp_selection(self.selected, filtered.len())),
            Anchor::Row(key) => filtered
                .iter()
                .position(|&index| items.get(index).is_some_and(|item| item.key() == *key)),
            Anchor::Removed => None,
        };
        // A list with no rows keeps its position: the rows may not have
        // arrived yet.
        position.filter(|&position| {
            filtered
                .get(position)
                .and_then(|&index| items.get(index))
                .is_none_or(|item| item.availability() == Availability::Available)
        })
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
    let before = area_size(ctx, layer.id);
    let frame = Frame::window(&ctx.global_style());
    let widest = LIST_WINDOW_WIDTHS.end().min(room_for(ctx, &frame));
    // egui centres the window by the width it had in the last frame, which
    // would leave it partly outside a terminal window being made narrower.
    let centring = before.map_or(0.0, |before| {
        (before.x - widest - frame.total_margin().sum().x) / 2.0
    });
    egui::Window::new(window.title)
        .id(layer.id)
        .order(layer.order)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, [centring, 0.0])
        .show(ctx, |ui| {
            set_list_width(ui, &frame, LIST_WINDOW_WIDTHS);
            outcome =
                show_list_content(ui, window, ListInput::Takes, state, items, empty_hint, row);
        });
    redraw_if_resized(ctx, layer.id, before);

    outcome
}

/// The least and the greatest width of a list's window, without its frame.
const LIST_WINDOW_WIDTHS: RangeInclusive<f32> = 360.0..=560.0;

/// How wide the content of `frame` can be in the terminal window.
fn room_for(ctx: &egui::Context, frame: &Frame) -> f32 {
    (ctx.content_rect().width() - frame.total_margin().sum().x).max(0.0)
}

/// Where the left edge of a list in `frame` is, if the list is at most `widest`
/// wide and is centred on `middle` as far as the terminal window allows.
pub(super) fn list_left(ctx: &egui::Context, frame: &Frame, widest: f32, middle: f32) -> f32 {
    let window = ctx.content_rect();
    let width = widest.min(room_for(ctx, frame)) + frame.total_margin().sum().x;
    (middle - width / 2.0)
        .min(window.right() - width)
        .max(window.left())
}

/// Make `ui`, which is inside `frame`, as wide as `widths` allows, or only as
/// wide as the terminal window has room for if that is less.
///
/// A list wider than the window would be cut off at both sides, with nothing
/// to show that anything is missing.
pub(super) fn set_list_width(ui: &mut egui::Ui, frame: &Frame, widths: RangeInclusive<f32>) {
    let room = room_for(ui.ctx(), frame);
    ui.set_min_width(widths.start().min(room));
    ui.set_max_width(widths.end().min(room));
}

/// Add `text` as a label at most `room` wide, cut with an ellipsis where it is
/// longer, or nothing where not even the ellipsis fits.
///
/// A truncated [`egui::Label`] always draws the ellipsis, and so widens a list
/// that has no room left for it. Its tooltip also keeps the colour of a
/// selected row's text, which cannot be read on the tooltip's background.
pub(super) fn label_within(
    ui: &mut egui::Ui,
    text: impl Into<egui::WidgetText>,
    room: f32,
) -> Option<egui::Response> {
    let galley = text.into().into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        room.max(0.0),
        egui::TextStyle::Body,
    );
    if galley.size().x > room {
        return None;
    }
    let whole = galley.elided.then(|| galley.text().to_owned());
    let response = ui.add(egui::Label::new(galley).show_tooltip_when_elided(false));
    Some(match whole {
        Some(whole) => response.on_hover_text(whole),
        None => response,
    })
}

/// The size egui has for the area `id`, if it has been drawn.
pub(super) fn area_size(ctx: &egui::Context, id: egui::Id) -> Option<egui::Vec2> {
    ctx.memory(|memory| memory.area_rect(id))
        .map(|rect| rect.size())
}

/// Ask for another frame if the area `id`, just drawn, is not the size it was
/// `before`.
///
/// egui places an area by the size it had in the last frame, and asks for no
/// frame to put that right, so a list whose text wraps differently after a
/// resize would be left off centre.
pub(super) fn redraw_if_resized(ctx: &egui::Context, id: egui::Id, before: Option<egui::Vec2>) {
    let (Some(before), Some(after)) = (before, area_size(ctx, id)) else {
        return;
    };
    // Rounding can change the size back and forth by half a point for ever.
    if (after - before).abs().max_elem() > 1.0 {
        ctx.request_repaint();
    }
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
    let typed = response.changed();
    if typed {
        // New text is the user asking for a different list, so the
        // highlight goes by position again.
        state.anchor = Anchor::Position;
    }
    // Derive the rows from the text as it stands now, so the keys and
    // the list drawn below agree with the field above.
    let mut filtered = matching_rows(items, &state.query, state.matching);
    if let RowLimit::Capped(limit) = window.row_limit {
        filtered.truncate(limit);
    }
    let lands_on_first = state.on_filter == FilterHighlight::ReturnsToFirst
        && matches!(state.anchor, Anchor::Position);
    if lands_on_first {
        state.selected = first_entry(items, &filtered);
        if typed {
            state.reveal = Reveal::Pending;
        }
    }
    let before = state.highlighted(items, &filtered);
    // The highlighted entry may have moved because the rows did.
    let shifted = matches!(state.anchor, Anchor::Row(_)) && before != Some(state.selected);
    let rows = availability_of(items, &filtered);
    let (selected, decision) = resolve_keys(&keys, before, &rows);
    state.highlight(selected, items, &filtered);
    if lands_on_first && selected == before && matches!(state.anchor, Anchor::Row(RowKey::Fixed)) {
        // Highlighted for want of an entry, which may still arrive.
        state.anchor = Anchor::Position;
    }
    let selection_move = if selected == before && !shifted && state.reveal == Reveal::NotNeeded {
        SelectionMove::Unchanged
    } else {
        SelectionMove::Moved
    };
    // A window is measured before it is first shown, when there is
    // nothing to scroll yet.
    if !ui.is_sizing_pass() {
        // egui keeps the place a list was scrolled to while it has no rows, so
        // the highlight of those that arrive may be out of view.
        state.reveal = if filtered.is_empty() {
            Reveal::Pending
        } else {
            Reveal::NotNeeded
        };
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
        // With nothing highlighted after typing, the row at the position to
        // highlight is one that cannot be chosen.
        let show =
            (typed && selected.is_none()).then(|| clamp_selection(state.selected, filtered.len()));
        let (_, clicked) = show_rows(
            ui,
            RowList {
                id: window.list_id,
                drawing: state.drawing,
                show,
            },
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

/// Draw the scrolling `list` of `filtered` rows with `selected` highlighted,
/// and return the scroll area with the highlighted row's rectangle, and the
/// index of the item clicked. An unavailable row is greyed and reports no
/// click.
///
/// When the keyboard just moved the selection (`selection_move`) the
/// highlighted row is scrolled into view by the least amount that shows it,
/// so stepping through a long list keeps the highlight visible without the
/// list jumping. A mouse wheel or click never triggers it, so the list stays
/// where the user scrolled it.
pub(super) fn show_rows<'a, T: ListItem>(
    ui: &mut egui::Ui,
    list: impl Into<RowList<'a>>,
    items: &[T],
    filtered: &[usize],
    selected: Option<usize>,
    selection_move: SelectionMove,
    row: &impl Fn(&mut egui::Ui, &T),
) -> (
    egui::scroll_area::ScrollAreaOutput<Option<egui::Rect>>,
    Option<usize>,
) {
    let list = list.into();
    let mut clicked = None;
    let scroll = egui::ScrollArea::vertical()
        .id_salt(list.id)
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
                let response = match list.drawing {
                    RowDrawing::Plain => plain_row(ui, id, selection, item, row),
                    RowDrawing::Item(shape) => chrome_row(ui, id, shape, selection, item, row),
                };
                if selection == RowSelection::Selected {
                    selected_rect = Some(response.rect);
                    if selection_move == SelectionMove::Moved {
                        response.scroll_to_me(None);
                    }
                }
                if list.show == Some(position) {
                    response.scroll_to_me(None);
                }
                if response.clicked() && item.availability() == Availability::Available {
                    clicked = Some(index);
                }
            }
            selected_rect
        });
    (scroll, clicked)
}

/// Draw `item` as a [`RowDrawing::Plain`] row, greyed if it is unavailable.
fn plain_row<T: ListItem>(
    ui: &mut egui::Ui,
    id: egui::Id,
    selection: RowSelection,
    item: &T,
    row: &impl Fn(&mut egui::Ui, &T),
) -> egui::Response {
    let content = |ui: &mut egui::Ui| row(ui, item);
    match item.availability() {
        Availability::Available => list_row(ui, id, selection, content),
        Availability::Unavailable => {
            ui.add_enabled_ui(false, |ui| list_row(ui, id, selection, content))
                .inner
        }
    }
}

/// Draw `item` as a [`RowDrawing::Item`] row of `shape`.
fn chrome_row<T: ListItem>(
    ui: &mut egui::Ui,
    id: egui::Id,
    shape: ChromeShape,
    selection: RowSelection,
    item: &T,
    row: &impl Fn(&mut egui::Ui, &T),
) -> egui::Response {
    let state = match (item.availability(), selection) {
        (Availability::Unavailable, _) => RowState::Disabled,
        (Availability::Available, RowSelection::Selected) => RowState::Selected,
        (Availability::Available, RowSelection::Unselected) => RowState::Idle,
    };
    // The row takes its identity from the `Ui` it is allocated in, which
    // egui would otherwise number by position.
    let scope = egui::UiBuilder::new().scope_id(id);
    ui.scope_builder(scope, |ui| {
        item_row(ui, shape, state, item.label(), |ui| row(ui, item))
    })
    .inner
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
    let enabled = ui.is_enabled();
    ui.interact(rect, id, egui::Sense::click())
        .clickable_when(enabled)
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

    /// `len` rows that can all be chosen.
    fn all(len: usize) -> Vec<Availability> {
        vec![Availability::Available; len]
    }

    #[test]
    fn selection_wraps_at_both_ends() {
        assert_eq!(step_selection(Some(0), &all(3), Step::Down), Some(1));
        assert_eq!(step_selection(Some(2), &all(3), Step::Down), Some(0));
        assert_eq!(step_selection(Some(1), &all(3), Step::Up), Some(0));
        assert_eq!(step_selection(Some(0), &all(3), Step::Up), Some(2));
        assert_eq!(step_selection(Some(0), &all(0), Step::Down), None);
    }

    #[test]
    fn up_from_past_the_end_selects_the_last_row() {
        assert_eq!(step_selection(Some(7), &all(3), Step::Up), Some(2));
    }

    #[test]
    fn with_nothing_highlighted_enter_does_nothing_and_the_arrows_start_at_an_end() {
        assert_eq!(key_effect(ListKey::Enter, None, &all(3)), ListEffect::None);
        assert_eq!(
            key_effect(ListKey::Down, None, &all(3)),
            ListEffect::Select(0)
        );
        assert_eq!(
            key_effect(ListKey::Up, None, &all(3)),
            ListEffect::Select(2)
        );
    }

    #[test]
    fn selection_is_clamped_when_the_list_shrinks() {
        assert_eq!(clamp_selection(5, 2), 1);
        assert_eq!(clamp_selection(1, 2), 1);
        assert_eq!(clamp_selection(3, 0), 0);
    }

    #[test]
    fn keys_map_to_effects() {
        assert_eq!(
            key_effect(ListKey::Escape, Some(0), &all(0)),
            ListEffect::Close
        );
        assert_eq!(
            key_effect(ListKey::Down, Some(0), &all(3)),
            ListEffect::Select(1)
        );
        assert_eq!(
            key_effect(ListKey::Up, Some(0), &all(3)),
            ListEffect::Select(2)
        );
        assert_eq!(
            key_effect(ListKey::Enter, Some(1), &all(3)),
            ListEffect::Choose(1)
        );
    }

    #[test]
    fn navigation_and_enter_do_nothing_on_an_empty_list() {
        assert_eq!(key_effect(ListKey::Up, Some(0), &all(0)), ListEffect::None);
        assert_eq!(
            key_effect(ListKey::Down, Some(0), &all(0)),
            ListEffect::None
        );
        assert_eq!(
            key_effect(ListKey::Enter, Some(0), &all(0)),
            ListEffect::None
        );
    }

    #[test]
    fn keys_after_the_deciding_one_are_dropped() {
        assert_eq!(
            resolve_keys(
                &[ListKey::Down, ListKey::Enter, ListKey::Down],
                Some(0),
                &all(3)
            ),
            (Some(1), ListEffect::Choose(1))
        );
        assert_eq!(
            resolve_keys(&[ListKey::Escape, ListKey::Enter], Some(2), &all(3)),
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

    /// An entry whose availability a test sets.
    #[derive(Debug, Clone, Copy)]
    struct Entry(&'static str, Availability);

    impl ListItem for Entry {
        fn label(&self) -> &str {
            self.0
        }

        fn key(&self) -> RowKey {
            RowKey::Named(self.0.into())
        }

        fn availability(&self) -> Availability {
            self.1
        }
    }

    const fn on(name: &'static str) -> Entry {
        Entry(name, Availability::Available)
    }

    const fn off(name: &'static str) -> Entry {
        Entry(name, Availability::Unavailable)
    }

    const DRAWINGS: [RowDrawing; 3] = [
        RowDrawing::Plain,
        RowDrawing::Item(ChromeShape::Soft),
        RowDrawing::Item(ChromeShape::Hard),
    ];

    const WINDOW: ListWindow = ListWindow {
        title: "Test list",
        list_id: "test_list",
        footer: "footer",
        notes: &[],
        row_limit: RowLimit::Unlimited,
    };

    /// What one frame of a list gave.
    struct Seen {
        outcome: ListOutcome,
        /// Each text painted where it can be seen, where its middle is and
        /// its colour.
        texts: Vec<(String, egui::Pos2, egui::Color32)>,
    }

    impl Seen {
        fn at(&self, wanted: &str) -> egui::Pos2 {
            self.find(wanted)
                .unwrap_or_else(|| panic!("{wanted} is not in view: {:?}", self.texts))
        }

        fn find(&self, wanted: &str) -> Option<egui::Pos2> {
            self.texts
                .iter()
                .find(|(text, ..)| text == wanted)
                .map(|&(_, pos, _)| pos)
        }

        fn colour(&self, wanted: &str) -> egui::Color32 {
            self.texts
                .iter()
                .find(|(text, ..)| text == wanted)
                .map_or_else(
                    || panic!("{wanted} is not in view: {:?}", self.texts),
                    |&(.., colour)| colour,
                )
        }
    }

    /// A list kept open in one context from frame to frame.
    struct Open {
        ctx: egui::Context,
        state: ListState,
        time: f64,
    }

    impl Open {
        /// Opened, and drawn until its field has the focus.
        fn new(state: ListState, items: &[Entry]) -> Self {
            let mut open = Self {
                ctx: egui::Context::default(),
                state,
                time: 0.0,
            };
            open.settle(items);
            open
        }

        fn frame(&mut self, items: &[Entry], events: Vec<egui::Event>) -> Seen {
            // Scrolling to a row is animated, so frames advance time.
            self.time += 0.1;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                time: Some(self.time),
                events,
                ..egui::RawInput::default()
            };
            let mut outcome = ListOutcome::Idle;
            let state = &mut self.state;
            // An item row draws the label itself, and a plain row holds only
            // what the closure draws.
            let drawing = state.drawing;
            let mut output = self.ctx.run_ui(raw, |ui| {
                outcome = show_list_window(
                    ui.ctx(),
                    WINDOW,
                    state,
                    items,
                    || "none".to_owned(),
                    |ui, item: &Entry| {
                        if drawing == RowDrawing::Plain {
                            ui.label(item.0);
                        }
                    },
                );
            });
            let texts = std::mem::take(&mut output.shapes)
                .into_iter()
                .filter_map(|clipped| match clipped.shape {
                    egui::Shape::Text(text) => {
                        let middle = text.galley.rect.translate(text.pos.to_vec2()).center();
                        // A glyph has the colour it was laid out in, which
                        // fading rewrites, or else the shape's.
                        let shape_colour = text.override_text_color.unwrap_or(text.fallback_color);
                        let colour = text
                            .galley
                            .rows
                            .first()
                            .and_then(|row| row.row.visuals.mesh.vertices.first())
                            .map(|vertex| vertex.color)
                            .filter(|&own| own != egui::Color32::PLACEHOLDER)
                            .unwrap_or(shape_colour);
                        clipped.clip_rect.contains(middle).then(|| {
                            let colour = colour.gamma_multiply(text.opacity_factor);
                            (text.galley.text().to_owned(), middle, colour)
                        })
                    }
                    _ => None,
                })
                .collect();
            output.drop_without_applying_deltas();
            Seen { outcome, texts }
        }

        /// Frames enough for the window to size itself and a scroll to finish.
        fn settle(&mut self, items: &[Entry]) -> Seen {
            for _ in 0..30 {
                self.frame(items, Vec::new());
            }
            self.frame(items, Vec::new())
        }

        fn press(&mut self, items: &[Entry], key: Key) -> ListOutcome {
            let events = vec![key_event(key, true, Modifiers::NONE)];
            let outcome = self.frame(items, events).outcome;
            // Released, so that the next press is not taken for a repeat.
            let release = vec![key_event(key, false, Modifiers::NONE)];
            self.frame(items, release);
            outcome
        }

        /// `text` typed and `Enter` pressed in the same frame.
        fn type_and_enter(&mut self, items: &[Entry], text: &str) -> ListOutcome {
            let events = vec![
                egui::Event::Text(text.to_owned()),
                key_event(Key::Enter, true, Modifiers::NONE),
            ];
            self.frame(items, events).outcome
        }

        /// The label of the entry `Enter` chooses, if it chooses one.
        fn enter(&mut self, items: &[Entry]) -> Option<&'static str> {
            match self.press(items, Key::Enter) {
                ListOutcome::Chosen(index) => Some(items[index].0),
                ListOutcome::Idle => None,
                ListOutcome::Closed => panic!("Enter closed the list"),
            }
        }
    }

    fn ranked(drawing: RowDrawing) -> ListState {
        ListState {
            matching: Matching::Ranked,
            on_filter: FilterHighlight::ReturnsToFirst,
            drawing,
            ..ListState::default()
        }
    }

    fn drawn(drawing: RowDrawing) -> ListState {
        ListState {
            drawing,
            ..ListState::default()
        }
    }

    fn button(pos: egui::Pos2, pressed: bool) -> egui::Event {
        egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    #[test]
    fn ranking_changes_which_entry_enter_chooses_in_the_frame_the_text_arrives() {
        let items = [on("Reset Tab"), on("Tab New")];
        for (matching, chosen) in [(Matching::Substring, 0), (Matching::Ranked, 1)] {
            let state = ListState {
                matching,
                ..ListState::default()
            };
            let mut open = Open::new(state, &items);
            assert_eq!(
                open.type_and_enter(&items, "tab"),
                ListOutcome::Chosen(chosen),
                "{matching:?}"
            );
        }
    }

    #[test]
    fn an_unavailable_best_match_never_falls_through_to_the_next_match() {
        let items = [on("Reset Tab"), off("Tab New")];
        for drawing in DRAWINGS {
            let mut open = Open::new(ranked(drawing), &items);
            assert_eq!(open.type_and_enter(&items, "tab"), ListOutcome::Idle);
            assert_eq!(open.state.anchor, Anchor::Removed, "{drawing:?}");
            open.frame(&items, vec![key_event(Key::Enter, false, Modifiers::NONE)]);
            assert_eq!(open.enter(&items), None, "{drawing:?}");
        }
    }

    #[test]
    fn an_unavailable_best_match_is_scrolled_into_view_and_not_highlighted() {
        let names: Vec<&'static str> = (0..60).map(|i| &*format!("row-{i:02}").leak()).collect();
        let mut items = vec![off("row")];
        items.extend(names.iter().map(|name| on(name)));
        for drawing in DRAWINGS {
            let mut open = Open::new(ranked(drawing), &items);
            open.settle(&items);
            open.press(&items, Key::ArrowUp);
            let seen = open.settle(&items);
            assert!(seen.find("row").is_none(), "setup: {drawing:?}");

            // Not the whole label, which the filter field would then show too.
            open.frame(&items, vec![egui::Event::Text("ro".to_owned())]);
            let seen = open.settle(&items);
            assert!(seen.find("row").is_some(), "{drawing:?}");
            assert_eq!(open.state.anchor, Anchor::Removed, "{drawing:?}");
            assert_eq!(open.enter(&items), None, "{drawing:?}");
        }
    }

    #[test]
    fn a_list_opened_on_an_unavailable_first_row_highlights_nothing() {
        let items = [off("a"), on("b"), on("c")];
        let mut open = Open::new(ListState::default(), &items);
        assert_eq!(open.enter(&items), None);
        open.press(&items, Key::ArrowDown);
        assert_eq!(open.enter(&items), Some("b"), "Down goes to the first");

        let mut open = Open::new(ListState::default(), &items);
        open.press(&items, Key::ArrowUp);
        assert_eq!(open.enter(&items), Some("c"), "Up goes to the last");
    }

    #[test]
    fn typing_highlights_by_position_again_and_never_the_row_after() {
        // With the highlight kept at its position, the second row of the
        // narrowed list cannot be chosen, and the third must not be instead.
        let items = [on("xa"), off("xb"), on("xc"), on("y")];
        let mut open = Open::new(ListState::default(), &items);
        open.press(&items, Key::ArrowUp);
        open.press(&items, Key::ArrowUp);
        assert_eq!(open.state.selected, 2, "setup");
        open.state.selected = 1;
        assert_eq!(open.type_and_enter(&items, "x"), ListOutcome::Idle);
    }

    #[test]
    fn the_arrows_skip_unavailable_rows_and_wrap() {
        let items = [on("a"), off("b"), on("c"), off("d")];
        let mut open = Open::new(ListState::default(), &items);
        for (key, chosen) in [
            (Key::ArrowDown, "c"),
            (Key::ArrowDown, "a"),
            (Key::ArrowUp, "c"),
            (Key::ArrowUp, "a"),
        ] {
            open.press(&items, key);
            assert_eq!(open.enter(&items), Some(chosen), "{key:?}");
        }
    }

    #[test]
    fn a_highlighted_row_that_becomes_unavailable_loses_the_highlight_until_a_move_or_text() {
        let before = [on("a"), on("b"), on("c")];
        let after = [on("a"), off("b"), on("c")];
        let lost = || {
            let mut open = Open::new(ListState::default(), &before);
            open.press(&before, Key::ArrowDown);
            assert_eq!(open.enter(&after), None);
            // Becoming available again does not bring the highlight back.
            assert_eq!(open.enter(&before), None);
            open
        };

        let mut open = lost();
        open.press(&after, Key::ArrowDown);
        assert_eq!(open.enter(&after), Some("a"));

        let mut open = lost();
        assert_eq!(open.type_and_enter(&after, "c"), ListOutcome::Chosen(2));
    }

    #[test]
    fn with_no_row_available_the_arrows_and_enter_do_nothing() {
        let items = [off("a"), off("b")];
        let mut open = Open::new(ListState::default(), &items);
        for key in [Key::ArrowDown, Key::ArrowUp, Key::Enter] {
            assert_eq!(open.press(&items, key), ListOutcome::Idle, "{key:?}");
            assert_eq!(open.state.anchor, Anchor::Removed, "{key:?}");
        }
        assert_eq!(open.press(&items, Key::Escape), ListOutcome::Closed);
    }

    #[test]
    fn a_list_with_no_rows_yet_highlights_the_first_that_arrives() {
        let mut open = Open::new(ListState::default(), &[]);
        assert_eq!(open.enter(&[on("a")]), Some("a"));
    }

    /// Where the rows of the entries "a" and "b" are, in that order.
    fn row_places(drawing: RowDrawing) -> (egui::Pos2, egui::Pos2) {
        let items = [on("a"), on("b")];
        let seen = Open::new(drawn(drawing), &items).settle(&items);
        (seen.at("a"), seen.at("b"))
    }

    #[test]
    fn a_click_on_a_row_chooses_it_unless_it_is_unavailable() {
        for drawing in DRAWINGS {
            let items = [on("a"), off("b")];
            let (first, second) = row_places(drawing);
            for (at, outcome) in [(first, ListOutcome::Chosen(0)), (second, ListOutcome::Idle)] {
                let mut open = Open::new(drawn(drawing), &items);
                open.frame(&items, vec![egui::Event::PointerMoved(at)]);
                open.frame(&items, vec![button(at, true)]);
                let seen = open.frame(&items, vec![button(at, false)]);
                assert_eq!(seen.outcome, outcome, "{drawing:?}");
            }
        }
    }

    #[test]
    fn a_press_on_a_row_is_credited_to_its_entry_not_to_what_moved_into_its_place() {
        let before = [on("a"), on("b")];
        let reordered = [on("b"), on("a")];
        for drawing in DRAWINGS {
            let (first, _) = row_places(drawing);
            let mut open = Open::new(drawn(drawing), &before);
            open.frame(&before, vec![egui::Event::PointerMoved(first)]);
            open.frame(&before, vec![button(first, true)]);
            open.frame(&reordered, Vec::new());
            // Released where the press was, which is now over "b".
            let seen = open.frame(&reordered, vec![button(first, false)]);
            assert_eq!(seen.outcome, ListOutcome::Chosen(1), "{drawing:?}");
        }
    }

    #[test]
    fn an_unavailable_row_is_greyed() {
        let items = [on("a"), on("b"), off("c")];
        for drawing in DRAWINGS {
            let seen = Open::new(drawn(drawing), &items).settle(&items);
            assert_ne!(seen.colour("b"), seen.colour("c"), "{drawing:?}");
        }
    }

    #[test]
    fn the_highlighted_item_row_is_scrolled_into_view() {
        let names: Vec<&'static str> = (0..60).map(|i| &*format!("row-{i:02}").leak()).collect();
        let items: Vec<Entry> = names.iter().map(|name| on(name)).collect();
        for drawing in &DRAWINGS[1..] {
            let mut open = Open::new(drawn(*drawing), &items);
            let seen = open.settle(&items);
            assert!(seen.find("row-59").is_none(), "setup: {drawing:?}");
            open.press(&items, Key::ArrowUp);
            let seen = open.settle(&items);
            assert!(seen.find("row-59").is_some(), "{drawing:?}");
        }
    }

    /// Rounding can change a size back and forth by half a point for ever, so
    /// a change that small must not ask for a frame.
    #[test]
    fn only_a_change_of_size_beyond_rounding_asks_for_another_frame() {
        let id = egui::Id::unique("resized area");
        let size = egui::vec2(100.0, 50.0);
        for scale in [1.0, 2.6, 4.0] {
            let asks = |change: egui::Vec2| {
                let ctx = egui::Context::default();
                ctx.set_pixels_per_point(scale);
                let mut asked = false;
                // Enough for the area to have faded in, which asks for frames.
                for _ in 0..30 {
                    let output = ctx.run_ui(egui::RawInput::default(), |ui| {
                        egui::Area::new(id).show(ui.ctx(), |ui| ui.allocate_space(size));
                        let drawn = area_size(ui.ctx(), id).expect("the area is drawn");
                        redraw_if_resized(ui.ctx(), id, Some(drawn + change));
                    });
                    asked = output
                        .viewport_output
                        .values()
                        .any(|viewport| viewport.repaint_delay.is_zero());
                    output.drop_without_applying_deltas();
                }
                asked
            };
            assert!(!asks(egui::Vec2::ZERO), "at rest at {scale}");
            assert!(!asks(egui::vec2(0.6, 0.0)), "wider by rounding at {scale}");
            assert!(!asks(egui::vec2(0.0, -0.6)), "lower by rounding at {scale}");
            assert!(asks(egui::vec2(2.0, 0.0)), "wider at {scale}");
            assert!(asks(egui::vec2(0.0, -2.0)), "lower at {scale}");
        }
    }
}
