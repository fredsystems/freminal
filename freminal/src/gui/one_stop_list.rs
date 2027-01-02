// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Lists in the Settings window that are one Tab stop each.
//!
//! Tab enters a list at its chosen row, or the one that has the focus, and
//! leaves it in one press. Inside, the arrow keys, Home and End move from row
//! to row. A tab calls [`list_inputs`] once in a frame, for all its lists
//! together, and then [`one_stop_list`] to draw each.

use egui::accesskit::Action;
use egui::{Event, FocusDirection, Id, Key, Response, Ui};

use super::chrome_paint::row::TabStop;
use super::settings_scroll::keep_in_view;

/// Whether a device was used.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Use {
    #[default]
    Idle,
    Used,
}

impl Use {
    pub(super) const fn or(self, other: Self) -> Self {
        match self {
            Self::Used => Self::Used,
            Self::Idle => other,
        }
    }
}

/// What one frame of a list was used for.
pub(super) struct ListUse<'a, T> {
    /// The item whose row was clicked, by the pointer or by a key left to
    /// egui.
    clicked: Option<&'a T>,
    /// The item whose row had the focus at an Enter or Space handled here.
    pub(super) keyed: Option<&'a T>,
    /// The row that has the keyboard focus, and its item.
    pub(super) focused: Option<(Id, &'a T)>,
    /// The item whose row the pointer is over.
    pub(super) hovered: Option<&'a T>,
    pub(super) focus_move: FocusMove,
}

/// Whether the list itself moved the focus in this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FocusMove {
    None,
    /// The focused item is gone, so the chosen one was given the focus.
    FromGone,
}

impl<'a, T> ListUse<'a, T> {
    /// The item chosen in this frame.
    pub(super) fn picked(&self) -> Option<&'a T> {
        self.clicked.or(self.keyed)
    }
}

/// Whether the lists, and the controls that change or remove something the user
/// made, act on keys and clicks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Listening {
    Choosing,
    /// A prompt is asking: the focus stays where it is, and nothing is chosen,
    /// changed or removed. The prompt's Save would write what was, without the
    /// user having seen it.
    Held,
}

impl Listening {
    /// Whether a click on `response` counts.
    pub(super) fn clicked(self, response: &Response) -> bool {
        self == Self::Choosing && response.clicked()
    }

    /// Whether a change made through `response` counts.
    pub(super) fn changed(self, response: &Response) -> bool {
        self == Self::Choosing && response.changed()
    }
}

/// Where a row was drawn last.
#[derive(Debug, Clone, Copy)]
struct DrawnRow {
    /// The identity of the item's row, which goes where the item goes.
    row: Id,
    /// The widget in it that takes the focus.
    response: Id,
}

/// What the keys of the frame left for one list.
#[derive(Debug, Clone, Copy)]
pub(super) struct ListInput {
    /// Where the rows drawn are kept for the next frame.
    memory: Id,
    /// The row of this list that has the focus.
    focus: Option<Id>,
    /// The row an Enter or Space chose.
    chose: Option<Id>,
    listening: Listening,
    keeps: FocusKeeps,
}

/// Which row keeps the focus when it is in the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusKeeps {
    /// The one that has it, for as long as its item is there.
    ItsRow,
    /// The chosen one.
    ToTheChosen,
}

impl ListInput {
    /// The row that has the focus, as it was called when it was last drawn.
    pub(super) const fn focused_row(self) -> Option<Id> {
        self.focus
    }

    /// Give a focus that is in the list to the chosen row, whichever has it.
    pub(super) const fn focus_follows_chosen(self) -> Self {
        Self {
            keeps: FocusKeeps::ToTheChosen,
            ..self
        }
    }

    /// Whether a row of this list has the focus, or had it until now.
    pub(super) const fn has_focus(self) -> bool {
        self.focus.is_some()
    }
}

/// Draw a list that Tab enters and leaves in one press each way.
///
/// Tab reaches the row that has the focus, or else the one at `chosen`. The
/// keys themselves are acted on by [`list_inputs`].
/// `rows` identifies the row of each item, so that the focus stays with its
/// item when the list changes; if the item is gone, it goes to `chosen`.
/// `row` draws the row of one item, given its position.
pub(super) fn one_stop_list<'a, T>(
    ui: &mut Ui,
    items: &'a [T],
    rows: &[Id],
    chosen: usize,
    input: ListInput,
    mut row: impl FnMut(&mut Ui, usize, &'a T, TabStop) -> Response,
) -> ListUse<'a, T> {
    let at_row = |wanted: Id| rows.iter().position(|&id| id == wanted);
    // The row given the focus must be the stop when it is next drawn, or it
    // gives the focus up.
    let focused_at = input
        .focus
        .and_then(at_row)
        .filter(|&at| input.keeps == FocusKeeps::ItsRow || at == chosen);
    let lost = input.focus.is_some() && focused_at.is_none();
    let stop = focused_at.unwrap_or(chosen);
    let mut keyed = input.chose.and_then(at_row).and_then(|at| items.get(at));

    let mut drawn = Vec::with_capacity(items.len());
    let mut clicked = None;
    let mut hovered = None;
    let mut focus_next = None;
    for ((at, item), &row_id) in items.iter().enumerate().zip(rows) {
        // A disabled list has no stop: egui would offer assistive technology
        // the focus on one.
        let tab_stop = if at == stop && ui.is_enabled() {
            TabStop::Stop
        } else {
            TabStop::Skipped
        };
        let scope = egui::UiBuilder::new().scope_id(row_id);
        let response = ui
            .scope_builder(scope, |ui| keep_in_view(row(ui, at, item, tab_stop)))
            .inner;
        drawn.push(DrawnRow {
            row: row_id,
            response: response.id,
        });
        if response.hovered() {
            hovered = Some(item);
        }
        if response.clicked() {
            clicked = Some((response.id, item));
        }
    }
    // egui leaves the focus on no row after a click: it takes it from the row
    // that had it, and does not give it to the one clicked.
    if let Some((id, _)) = clicked
        && input.focus.is_some()
    {
        focus_next = Some(id);
    }
    if lost && ui.is_enabled() {
        focus_next = drawn.get(chosen).map(|row| row.response);
    }
    if input.listening == Listening::Held {
        if clicked.is_some() && input.focus.is_some() {
            focus_next = drawn.get(stop).map(|row| row.response);
        }
        clicked = None;
        keyed = None;
    }
    if let Some(id) = focus_next {
        ui.memory_mut(|memory| memory.request_focus(id));
    }
    let focused = ui.memory(egui::Memory::focused).and_then(|focused| {
        let at = drawn.iter().position(|row| row.response == focused)?;
        items.get(at).map(|item| (focused, item))
    });
    ui.data_mut(|data| data.insert_temp(input.memory, drawn));
    ListUse {
        focus_move: if lost {
            FocusMove::FromGone
        } else {
            FocusMove::None
        },
        clicked: clicked.map(|(_, item)| item),
        keyed,
        focused,
        hovered,
    }
}

/// Act on the keys of one frame for the lists of `ui` that `salts` name, and
/// return what is left for each, with whether a move in any was asked for.
///
/// Every list of a tab goes in one call: the keys of a frame are acted on once.
pub(super) fn list_inputs<const N: usize>(
    ui: &Ui,
    salts: [&str; N],
    listening: Listening,
) -> ([ListInput; N], Use) {
    // A row's id is known once it is drawn, so the last frame's are kept.
    let memories = salts.map(|salt| ui.scope_id().with(("one_stop_list", salt)));
    let drawn: [Vec<DrawnRow>; N] =
        memories.map(|memory| ui.data(|data| data.get_temp(memory)).unwrap_or_default());
    let keys = keys_in_lists(ui, drawn.each_ref().map(Vec::as_slice), listening);
    let row_id = |list: usize, at: usize| drawn[list].get(at).map(|drawn| drawn.row);
    let inputs = std::array::from_fn(|list| ListInput {
        memory: memories[list],
        focus: keys
            .focus
            .and_then(|(at, row)| (at == list).then(|| row_id(list, row)).flatten()),
        chose: keys.chose[list].and_then(|row| row_id(list, row)),
        listening,
        keeps: FocusKeeps::ItsRow,
    });
    (inputs, keys.moved)
}

/// What the keys of one frame did to the lists, built up one event at a time.
#[derive(Debug)]
struct ListKeys<const N: usize> {
    listening: Listening,
    /// The list, and the row in it, that have the focus afterwards.
    focus: Option<(usize, usize)>,
    /// The row each list had the focus on at an Enter or Space handled here.
    chose: [Option<usize>; N],
    /// Whether the keyboard, or assistive technology, was used to move in a
    /// list: also when the focus was already where it was asked to go.
    moved: Use,
    /// Events acted on here, which egui must not act on as well.
    handled: Vec<usize>,
    /// Presses left to egui so far, each with the way of the Tab it came
    /// after, if any.
    left: Vec<(usize, Option<FocusDirection>)>,
    /// The way egui moves the focus for the last Tab, while it still stands.
    tab: Option<FocusDirection>,
    /// egui acts on the last arrow or Tab of a frame, and on no other. Set
    /// when that is not where the focus should go.
    replace_move: bool,
}

impl<const N: usize> ListKeys<N> {
    const fn new(focus: Option<(usize, usize)>, listening: Listening) -> Self {
        Self {
            listening,
            focus,
            chose: [None; N],
            moved: Use::Idle,
            handled: Vec::new(),
            left: Vec::new(),
            tab: None,
            replace_move: false,
        }
    }

    /// A request to focus `row`, which undoes any Tab before it. A press left
    /// to egui before it would click that row, so egui does not get it.
    fn request(&mut self, index: usize, row: (usize, usize)) {
        self.focus = Some(row);
        if self.listening == Listening::Choosing {
            self.moved = Use::Used;
        }
        self.handled.push(index);
        self.handled
            .extend(self.left.drain(..).map(|(index, _)| index));
        self.tab = None;
        self.replace_move = true;
    }

    /// One key press. `lengths` holds the number of rows of each list.
    fn press(&mut self, index: usize, key: Key, modifiers: egui::Modifiers, lengths: [usize; N]) {
        match key {
            Key::Tab if !modifiers.any() || modifiers.shift_only() => {
                self.tab = Some(if modifiers.shift {
                    FocusDirection::Previous
                } else {
                    FocusDirection::Next
                });
                self.replace_move = false;
            }
            // Whatever the modifiers, as egui's own click from a key.
            Key::Enter | Key::Space => match (self.focus, self.tab) {
                (Some((list, row)), None) => {
                    // A held list drops the choice, and egui never sees it.
                    self.chose[list] = Some(row);
                    self.handled.push(index);
                }
                (_, tab) => self.left.push((index, tab)),
            },
            Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End
                if !modifiers.any() =>
            {
                self.replace_move |= !matches!(key, Key::Home | Key::End);
                if let (Some((list, row)), None, Listening::Choosing) =
                    (&mut self.focus, self.tab, self.listening)
                {
                    self.moved = Use::Used;
                    let last = lengths[*list].saturating_sub(1);
                    *row = match key {
                        Key::ArrowUp => row.saturating_sub(1),
                        Key::ArrowDown => row.saturating_add(1).min(last),
                        Key::Home => 0,
                        Key::End => last,
                        _ => *row,
                    };
                }
            }
            _ => {}
        }
    }

    /// The events egui must not see.
    fn swallowed(&self) -> Vec<usize> {
        // egui moves the focus backwards only on the next frame, so a press
        // left to it would click the row being left.
        let goes_back = |tab| tab == FocusDirection::Previous;
        let at_the_end = self.tab.is_some_and(goes_back);
        let backwards = self
            .left
            .iter()
            .filter(|&&(_, tab)| {
                // Without a list's focus, a Tab is not leaving a list.
                self.focus.is_some() && tab.is_some_and(|tab| at_the_end || goes_back(tab))
            })
            .map(|&(index, _)| index);
        self.handled.iter().copied().chain(backwards).collect()
    }
}

/// Act in order on the keys, and on the requests to focus a row, of one frame.
/// `lists` holds the rows each list drew last.
///
/// Up, Down, Home and End move the focus within its list and stop at the ends,
/// and no arrow takes it out. Enter and Space choose. A request from assistive
/// technology moves the focus to any row of any list. After a Tab the other
/// keys are not for the list being left: movement is ignored, and Enter and
/// Space stay with egui. egui moves the focus once however many Tabs a frame
/// holds, the way the last one went.
fn keys_in_lists<const N: usize>(
    ui: &Ui,
    lists: [&[DrawnRow]; N],
    listening: Listening,
) -> ListKeys<N> {
    if !ui.is_enabled() {
        return ListKeys::new(None, listening);
    }
    let row_of = |wanted: &dyn Fn(Id) -> bool| {
        lists.iter().enumerate().find_map(|(list, rows)| {
            let row = rows.iter().position(|row| wanted(row.response))?;
            Some((list, row))
        })
    };
    let had = ui
        .memory(egui::Memory::focused)
        .and_then(|focused| row_of(&|id| id == focused));
    let lengths = lists.map(<[DrawnRow]>::len);

    let mut keys = ListKeys::new(had, listening);
    ui.input(|input| {
        for (index, event) in input.events.iter().enumerate() {
            match event {
                Event::AccessKitActionRequest(request) if request.action == Action::Focus => {
                    let target = request.target_node;
                    if let Some(row) = row_of(&|id| id.accesskit_id() == target) {
                        keys.request(index, row);
                    }
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => keys.press(index, *key, *modifiers, lengths),
                _ => {}
            }
        }
    });

    let swallowed = keys.swallowed();
    if !swallowed.is_empty() {
        ui.input_mut(|input| {
            let mut index = 0;
            input.events.retain(|_| {
                let keep = !swallowed.contains(&index);
                index += 1;
                keep
            });
        });
    }
    let Some((list, row)) = keys.focus else {
        return keys;
    };
    if keys.focus != had
        && let Some(drawn) = lists[list].get(row)
    {
        ui.memory_mut(|memory| memory.request_focus(drawn.response));
    }
    // egui also moves the focus on an arrow, which would take it out of the
    // list. A widget's event filter cannot prevent that for an arrow pressed
    // in the frame after it gains the focus, because the filter is not in
    // force yet, so the move is replaced instead: by none, or by that of a Tab
    // the arrow came after.
    if keys.replace_move {
        ui.memory_mut(|memory| memory.move_focus(keys.tab.unwrap_or(FocusDirection::None)));
    }
    keys
}
