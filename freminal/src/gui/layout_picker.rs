// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The layout picker: a filterable, centred list of the layouts in the
//! layout library.
//!
//! It is opened by `KeyAction::LoadLayout` and works whether or not the menu
//! bar is shown. The list is the discovered-layouts cache the Layouts menu
//! shows, so both surfaces name the same layouts the same way.
//!
//! The interaction follows the command-history palette: a single-line filter
//! that holds focus, Up/Down to move the selection (wrapping), Enter to load
//! the selected layout, Escape to close, and a click on a row to load it.
//!
//! The pure pieces ([`filter_layouts`], [`step_selection`], [`key_effect`])
//! carry the decisions; [`LayoutPicker::show`] only feeds them input and
//! draws the result.

use std::path::Path;

use egui::{Align2, Color32, Frame, Key};
use freminal_common::layout::LayoutSummary;

use super::FreminalGui;
use super::chrome_damage::{MenuDropdown, TabBarPopup};
use super::hover_cursor::HoverAffordance;
use super::window::PerWindowState;

/// What the picker asks of its owner after a frame.
#[derive(Debug, Clone)]
pub(super) enum LayoutPickerOutcome {
    /// Nothing was decided this frame (the picker is closed, or still open).
    Idle,
    /// The user chose this layout. The picker has closed itself.
    Load(LayoutSummary),
    /// The user dismissed the picker without choosing. It has closed itself.
    Closed,
}

/// Whether something else covered the picker at the start of the frame.
///
/// Sampled before any dialog or editor is drawn, because those clear their
/// own state while they draw (Escape closes the Save Layout prompt and the
/// tab rename editor in the same frame). Reading the live state after they
/// ran would let the picker take that same Escape and close with them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickerCover {
    /// Another dialog or editor was open when the frame began.
    Covered,
    /// Nothing else was open when the frame began.
    Clear,
}

/// Whether the keyboard moved the selection this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectionMove {
    /// Up or Down changed the highlighted row; scroll it into view.
    Moved,
    /// The highlight did not move by key; leave the scroll position alone.
    Unchanged,
}

/// Whether a row is the highlighted one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutRowSelection {
    Selected,
    Unselected,
}

/// A key the picker reacts to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PickerKey {
    /// Move the selection to the previous row.
    Up,
    /// Move the selection to the next row.
    Down,
    /// Load the selected row.
    Enter,
    /// Close the picker.
    Escape,
}

/// What a [`PickerKey`] does to the picker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyEffect {
    /// The key changes nothing (an empty list ignores Up, Down and Enter).
    None,
    /// The selection moves to this row.
    Select(usize),
    /// Load the row at this index of the filtered list.
    Load(usize),
    /// Close the picker.
    Close,
}

/// The open picker's editable state.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct PickerState {
    /// The filter text.
    query: String,
    /// Index into the filtered list of the highlighted row.
    selected: usize,
}

/// The layout picker of one window. Closed until [`Self::open`] is called.
#[derive(Debug, Default)]
pub(super) struct LayoutPicker {
    state: Option<PickerState>,
}

/// Indices into `layouts` of the entries whose name contains `query`,
/// ignoring ASCII case. An empty query keeps every entry. Order is preserved.
pub(super) fn filter_layouts(layouts: &[LayoutSummary], query: &str) -> Vec<usize> {
    let needle = query.to_ascii_lowercase();
    layouts
        .iter()
        .enumerate()
        .filter(|(_, l)| l.name.to_ascii_lowercase().contains(&needle))
        .map(|(i, _)| i)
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
fn clamp_selection(selected: usize, len: usize) -> usize {
    selected.min(len.saturating_sub(1))
}

/// What `key` does with `selected` highlighted in a filtered list of `len`.
pub(super) const fn key_effect(key: PickerKey, selected: usize, len: usize) -> KeyEffect {
    match key {
        PickerKey::Escape => KeyEffect::Close,
        PickerKey::Up | PickerKey::Down if len == 0 => KeyEffect::None,
        PickerKey::Up => KeyEffect::Select(step_selection(selected, len, Step::Up)),
        PickerKey::Down => KeyEffect::Select(step_selection(selected, len, Step::Down)),
        PickerKey::Enter => {
            if selected < len {
                KeyEffect::Load(selected)
            } else {
                KeyEffect::None
            }
        }
    }
}

/// Play `keys`, in press order, against a list of `len` rows with `selected`
/// highlighted. Returns the resulting selection and the decision that ended
/// the sequence (a load or a close), or [`KeyEffect::None`] if none did. Keys
/// after the deciding one are dropped.
fn resolve_keys(keys: &[PickerKey], mut selected: usize, len: usize) -> (usize, KeyEffect) {
    for &key in keys {
        match key_effect(key, selected, len) {
            KeyEffect::None => {}
            KeyEffect::Select(row) => selected = row,
            decisive @ (KeyEffect::Load(_) | KeyEffect::Close) => return (selected, decisive),
        }
    }
    (selected, KeyEffect::None)
}

/// The picker key `key` stands for, if any.
const fn picker_key(key: Key) -> Option<PickerKey> {
    match key {
        Key::ArrowUp => Some(PickerKey::Up),
        Key::ArrowDown => Some(PickerKey::Down),
        Key::Enter => Some(PickerKey::Enter),
        Key::Escape => Some(PickerKey::Escape),
        _ => None,
    }
}

/// Remove the picker's key presses from this frame's input and return them in
/// press order. Only presses with no modifiers at all are taken, so
/// Shift+Enter and the like stay with whoever else wants them.
fn take_picker_keys(input: &mut egui::InputState) -> Vec<PickerKey> {
    let mut taken = Vec::new();
    input.events.retain(|event| {
        if let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
            && modifiers.is_none()
            && let Some(picker_key) = picker_key(*key)
        {
            taken.push(picker_key);
            return false;
        }
        true
    });
    taken
}

impl LayoutPicker {
    /// Open the picker with an empty filter and the first row highlighted.
    /// Opening an open picker resets it the same way.
    pub(super) fn open(&mut self) {
        self.state = Some(PickerState::default());
    }

    /// Close the picker.
    pub(super) fn close(&mut self) {
        self.state = None;
    }

    /// Whether the picker is open.
    pub(super) const fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// Draw the picker for one frame over `layouts` and return what the user
    /// decided. `layouts_dir` is only named in the empty-library hint.
    ///
    /// Up/Down/Enter/Escape are consumed so they reach neither the filter
    /// field nor the terminal. On `Load` and `Closed` the picker has already
    /// closed itself.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        layouts: &[LayoutSummary],
        layouts_dir: Option<&Path>,
    ) -> LayoutPickerOutcome {
        let Some(state) = self.state.as_mut() else {
            return LayoutPickerOutcome::Idle;
        };

        let mut filtered = filter_layouts(layouts, &state.query);
        state.selected = clamp_selection(state.selected, filtered.len());

        let mut outcome = LayoutPickerOutcome::Idle;

        // Take the keys before the filter field is added so Enter and the
        // arrows do not also act on the TextEdit. They are applied after the
        // field has taken this frame's typed text, so they act on the list the
        // user is looking at.
        let keys = ctx.input_mut(take_picker_keys);

        egui::Window::new("Load Layout")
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
                        // Hold focus so Tab and clicks inside the dialog do
                        // not bounce focus back to the terminal.
                        .lock_focus(true),
                );
                // Pull focus every frame the field lacks it; requesting once
                // on open is not enough.
                if !response.has_focus() {
                    response.request_focus();
                }
                // Re-derive the rows from the text as it stands now, so the
                // keys and the list drawn below agree with the field above.
                filtered = filter_layouts(layouts, &state.query);
                state.selected = clamp_selection(state.selected, filtered.len());
                let before = state.selected;
                let (selected, decision) = resolve_keys(&keys, state.selected, filtered.len());
                state.selected = selected;
                let selection_move = if selected == before {
                    SelectionMove::Unchanged
                } else {
                    SelectionMove::Moved
                };
                match decision {
                    KeyEffect::Load(row) => {
                        if let Some(layout) = filtered.get(row).and_then(|&i| layouts.get(i)) {
                            outcome = LayoutPickerOutcome::Load(layout.clone());
                        }
                    }
                    KeyEffect::Close => outcome = LayoutPickerOutcome::Closed,
                    KeyEffect::None | KeyEffect::Select(_) => {}
                }

                ui.separator();

                if layouts.is_empty() {
                    ui.label(empty_library_hint(layouts_dir));
                } else if filtered.is_empty() {
                    ui.label("No matches.");
                } else {
                    let (_, clicked) =
                        show_rows(ui, layouts, &filtered, state.selected, selection_move);
                    if let Some(index) = clicked
                        && let Some(layout) = layouts.get(index)
                    {
                        outcome = LayoutPickerOutcome::Load(layout.clone());
                    }
                }

                ui.separator();
                ui.small("Enter: load   Esc: close   ↑/↓: navigate");
            });

        if !matches!(outcome, LayoutPickerOutcome::Idle) {
            self.close();
        }
        outcome
    }
}

impl FreminalGui {
    /// Sample whether another dialog or editor covers the picker. Call it
    /// before any of them draws this frame and pass the result to
    /// [`Self::show_layout_picker`].
    pub(super) const fn picker_cover(&self, win: &PerWindowState) -> PickerCover {
        if self.modal_other_than_layout_picker_open(win) {
            PickerCover::Covered
        } else {
            PickerCover::Clear
        }
    }

    /// Draw `win`'s layout picker for this frame and act on its outcome.
    ///
    /// The picker yields to anything else that owns the keyboard: while a
    /// menu dropdown or the tab bar's popup is open (`menu`, `tab_popup`, as
    /// drawn earlier this frame), or any other dialog is open (`cover`, as it
    /// stood before this frame's dialogs drew, and the live state too, for
    /// one that opened since), it is not
    /// drawn. It stays open and returns when that closes, so it neither
    /// takes the other element's Enter, Escape and arrows nor fights it for
    /// focus.
    pub(super) fn show_layout_picker(
        &mut self,
        ctx: &egui::Context,
        win: &mut PerWindowState,
        cover: PickerCover,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
    ) {
        if cover == PickerCover::Covered
            || self.modal_other_than_layout_picker_open(win)
            || menu == MenuDropdown::Open
            || tab_popup == TabBarPopup::Open
        {
            return;
        }
        let outcome = win.layout_picker.show(
            ctx,
            &self.discovered_layouts,
            self.layout_library_dir.as_deref(),
        );
        self.handle_layout_picker_outcome(outcome);
    }

    /// Act on what the layout picker decided this frame: a chosen layout is
    /// queued to replace the updating window's tabs, exactly as the Layouts
    /// menu does it. The picker has already closed itself for a choice or a
    /// dismissal, so nothing else is left to do.
    pub(super) fn handle_layout_picker_outcome(&mut self, outcome: LayoutPickerOutcome) {
        match outcome {
            LayoutPickerOutcome::Load(summary) => self.queue_layout_load(&summary),
            LayoutPickerOutcome::Idle | LayoutPickerOutcome::Closed => {}
        }
    }
}

/// The one-line hint shown when the library has no layouts.
fn empty_library_hint(layouts_dir: Option<&Path>) -> String {
    layouts_dir.map_or_else(
        || "No layouts found.".to_owned(),
        |dir| format!("No layouts found in {}.", dir.display()),
    )
}

/// Draw the scrolling list of `filtered` rows with `selected` highlighted.
///
/// When the keyboard just moved the selection (`selection_move`) the
/// highlighted row is scrolled into view by the least amount that shows it,
/// so stepping through a long library keeps the highlight visible without the
/// list jumping. A mouse wheel or click never triggers it, so the list stays
/// where the user scrolled it.
fn show_rows(
    ui: &mut egui::Ui,
    layouts: &[LayoutSummary],
    filtered: &[usize],
    selected: usize,
    selection_move: SelectionMove,
) -> (
    egui::scroll_area::ScrollAreaOutput<Option<egui::Rect>>,
    Option<usize>,
) {
    let mut clicked = None;
    let scroll = egui::ScrollArea::vertical()
        .id_salt("layout_picker_list")
        .max_height(360.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let mut selected_rect = None;
            for (row, &index) in filtered.iter().enumerate() {
                let Some(layout) = layouts.get(index) else {
                    continue;
                };
                let selection = if row == selected {
                    LayoutRowSelection::Selected
                } else {
                    LayoutRowSelection::Unselected
                };
                let response = layout_row(ui, layout, selection);
                if selection == LayoutRowSelection::Selected {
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

/// Draw one row (the layout's name, and its description when it has one) and
/// return its response; a click on it loads the layout.
fn layout_row(
    ui: &mut egui::Ui,
    layout: &LayoutSummary,
    selection: LayoutRowSelection,
) -> egui::Response {
    let fill = match selection {
        LayoutRowSelection::Selected => ui.visuals().selection.bg_fill,
        LayoutRowSelection::Unselected => Color32::TRANSPARENT,
    };
    Frame::NONE
        .fill(fill)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
            // Span the list so the whole row, not just its text, is the
            // click target and the selection highlight.
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(&layout.name).truncate());
                if let Some(description) = &layout.description {
                    ui.add(egui::Label::new(egui::RichText::new(description).weak()).truncate());
                }
            });
        })
        .response
        .interact(egui::Sense::click())
        .clickable()
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use egui::Modifiers;

    use super::*;
    use crate::gui::test_support::gui_with_layout_library;
    use freminal_common::config::Config;

    fn layout(name: &str) -> LayoutSummary {
        LayoutSummary {
            name: name.to_owned(),
            description: None,
            path: PathBuf::from(format!("/lib/{name}.toml")),
        }
    }

    fn library() -> Vec<LayoutSummary> {
        vec![layout("Dev"), layout("Ops"), layout("devops")]
    }

    #[test]
    fn an_empty_query_keeps_every_layout_in_order() {
        assert_eq!(filter_layouts(&library(), ""), vec![0, 1, 2]);
    }

    #[test]
    fn the_filter_is_a_case_insensitive_substring_match_on_the_name() {
        assert_eq!(filter_layouts(&library(), "DEV"), vec![0, 2]);
        assert_eq!(filter_layouts(&library(), "ps"), vec![1, 2]);
    }

    #[test]
    fn a_query_matching_nothing_filters_to_an_empty_list() {
        assert_eq!(filter_layouts(&library(), "zzz"), Vec::<usize>::new());
        assert_eq!(filter_layouts(&[], "dev"), Vec::<usize>::new());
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
    fn selection_is_clamped_when_the_list_shrinks() {
        assert_eq!(clamp_selection(5, 2), 1);
        assert_eq!(clamp_selection(1, 2), 1);
        assert_eq!(clamp_selection(3, 0), 0);
    }

    #[test]
    fn keys_map_to_effects() {
        assert_eq!(key_effect(PickerKey::Escape, 0, 0), KeyEffect::Close);
        assert_eq!(key_effect(PickerKey::Down, 0, 3), KeyEffect::Select(1));
        assert_eq!(key_effect(PickerKey::Up, 0, 3), KeyEffect::Select(2));
        assert_eq!(key_effect(PickerKey::Enter, 1, 3), KeyEffect::Load(1));
    }

    #[test]
    fn navigation_and_enter_do_nothing_on_an_empty_list() {
        assert_eq!(key_effect(PickerKey::Up, 0, 0), KeyEffect::None);
        assert_eq!(key_effect(PickerKey::Down, 0, 0), KeyEffect::None);
        assert_eq!(key_effect(PickerKey::Enter, 0, 0), KeyEffect::None);
    }

    #[test]
    fn the_empty_library_hint_names_the_directory_when_known() {
        let hint = empty_library_hint(Some(Path::new("/home/u/layouts")));
        assert!(hint.contains("/home/u/layouts"), "{hint}");
        assert!(!empty_library_hint(None).contains('/'));
    }

    #[test]
    fn opening_and_closing_toggle_is_open_and_reopening_resets() {
        let mut picker = LayoutPicker::default();
        assert!(!picker.is_open());
        picker.open();
        assert!(picker.is_open());
        if let Some(state) = picker.state.as_mut() {
            state.query = "dev".to_owned();
            state.selected = 2;
        }
        picker.open();
        assert_eq!(picker.state, Some(PickerState::default()));
        picker.close();
        assert!(!picker.is_open());
    }

    /// Run one headless frame in `ctx` with `events` delivered and return the
    /// outcome.
    fn frame_with_events(
        ctx: &egui::Context,
        picker: &mut LayoutPicker,
        layouts: &[LayoutSummary],
        events: Vec<egui::Event>,
    ) -> LayoutPickerOutcome {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut outcome = LayoutPickerOutcome::Idle;
        let output = ctx.run_ui(raw, |ui| {
            outcome = picker.show(ui.ctx(), layouts, None);
        });
        output.drop_without_applying_deltas();
        outcome
    }

    fn key_event(key: Key, modifiers: Modifiers) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        }
    }

    /// Run one headless frame with `key` pressed and return the outcome.
    fn frame_with_key(
        picker: &mut LayoutPicker,
        layouts: &[LayoutSummary],
        key: Option<Key>,
    ) -> LayoutPickerOutcome {
        let events = key
            .map(|key| key_event(key, Modifiers::NONE))
            .into_iter()
            .collect();
        frame_with_events(&egui::Context::default(), picker, layouts, events)
    }

    #[test]
    fn typed_text_narrows_the_list_before_enter_picks_from_it() {
        let mut picker = LayoutPicker::default();
        picker.open();
        let layouts = library();
        // The filter field takes focus on the first frame, so typing starts on
        // the second.
        let ctx = egui::Context::default();
        frame_with_events(&ctx, &mut picker, &layouts, Vec::new());
        let outcome = frame_with_events(
            &ctx,
            &mut picker,
            &layouts,
            vec![
                egui::Event::Text("ops".to_owned()),
                key_event(Key::Enter, Modifiers::NONE),
            ],
        );
        // "ops" matches Ops (row 1) and devops (row 2); the highlight is the
        // first of the narrowed list, not the first of the full one.
        assert!(matches!(outcome, LayoutPickerOutcome::Load(l) if l.name == "Ops"));
    }

    #[test]
    fn keys_apply_in_press_order() {
        let mut picker = LayoutPicker::default();
        picker.open();
        let layouts = library();
        // Down then Up lands back on the first row; Up then Down would land
        // on the second.
        let outcome = frame_with_events(
            &egui::Context::default(),
            &mut picker,
            &layouts,
            vec![
                key_event(Key::ArrowDown, Modifiers::NONE),
                key_event(Key::ArrowUp, Modifiers::NONE),
                key_event(Key::Enter, Modifiers::NONE),
            ],
        );
        assert!(matches!(outcome, LayoutPickerOutcome::Load(l) if l.name == "Dev"));
    }

    #[test]
    fn a_modified_enter_is_not_taken() {
        let mut picker = LayoutPicker::default();
        picker.open();
        let outcome = frame_with_events(
            &egui::Context::default(),
            &mut picker,
            &library(),
            vec![key_event(Key::Enter, Modifiers::SHIFT)],
        );
        assert!(matches!(outcome, LayoutPickerOutcome::Idle));
        assert!(picker.is_open());
    }

    /// Click at `pos` in `ctx`: move, press and release on separate frames.
    fn click_at(
        ctx: &egui::Context,
        picker: &mut LayoutPicker,
        layouts: &[LayoutSummary],
        pos: egui::Pos2,
    ) -> LayoutPickerOutcome {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame_with_events(ctx, picker, layouts, vec![egui::Event::PointerMoved(pos)]);
        frame_with_events(ctx, picker, layouts, vec![button(true)]);
        frame_with_events(ctx, picker, layouts, vec![button(false)])
    }

    /// Scan down (or up) the picker's window, clicking until a click loads a
    /// layout, and return what it loaded. The rows' rectangles are not
    /// exposed, so the click position is found by sweeping the window.
    fn click_sweep(layouts: &[LayoutSummary], from_bottom: bool) -> Option<String> {
        let ctx = egui::Context::default();
        let mut picker = LayoutPicker::default();
        picker.open();
        for _ in 0..3 {
            frame_with_events(&ctx, &mut picker, layouts, Vec::new());
        }
        // `egui::Window::new` keys its area on `Id::unique(title.text())`, and
        // `text()` is an `Option`, hence the `Some`.
        let rect = ctx.memory(|m| m.area_rect(egui::Id::unique(Some("Load Layout"))))?;
        let mut ys: Vec<f32> = (0u8..60)
            .map(|i| f32::from(i).mul_add(4.0, rect.top() + 4.0))
            .take_while(|y| *y < rect.bottom())
            .collect();
        if from_bottom {
            ys.reverse();
        }
        for y in ys {
            let pos = egui::pos2(rect.left() + 40.0, y);
            if let LayoutPickerOutcome::Load(layout) = click_at(&ctx, &mut picker, layouts, pos) {
                assert!(!picker.is_open());
                return Some(layout.name);
            }
        }
        None
    }

    #[test]
    fn clicking_a_row_loads_that_layout() {
        let layouts = library();
        assert_eq!(click_sweep(&layouts, false).as_deref(), Some("Dev"));
        assert_eq!(click_sweep(&layouts, true).as_deref(), Some("devops"));
    }

    fn library_file(dir: &Path) -> LayoutSummary {
        let path = dir.join("dev.toml");
        std::fs::write(
            &path,
            "[layout]\nname = \"Dev\"\n\n[[tabs]]\n\n  [[tabs.panes]]\n  id = \"main\"\n",
        )
        .expect("write layout");
        LayoutSummary {
            name: "Dev".to_owned(),
            description: None,
            path,
        }
    }

    #[test]
    fn a_chosen_layout_goes_through_the_menu_load_path() {
        let (mut gui, _panes, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let summary = library_file(dir.path());

        gui.handle_layout_picker_outcome(LayoutPickerOutcome::Load(summary));

        let queued = gui
            .pending_load_layout
            .as_ref()
            .expect("the chosen layout is queued");
        assert_eq!(queued.name, "Dev");
    }

    #[test]
    fn a_dismissed_or_idle_picker_queues_nothing() {
        let (mut gui, _panes, _dir) = gui_with_layout_library(&Config::default(), &[1]);

        gui.handle_layout_picker_outcome(LayoutPickerOutcome::Closed);
        gui.handle_layout_picker_outcome(LayoutPickerOutcome::Idle);

        assert!(gui.pending_load_layout.is_none());
        assert!(gui.toasts.borrow().is_empty());
    }

    #[test]
    fn a_picker_choice_made_by_enter_is_queued_and_the_picker_closes() {
        let (mut gui, _panes, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let layouts = vec![library_file(dir.path())];
        let mut picker = LayoutPicker::default();
        picker.open();

        let outcome = frame_with_key(&mut picker, &layouts, Some(Key::Enter));
        gui.handle_layout_picker_outcome(outcome);

        assert!(!picker.is_open());
        assert!(gui.pending_load_layout.is_some());
    }

    #[test]
    fn the_picker_is_not_drawn_and_takes_no_keys_while_another_modal_is_open() {
        let (mut gui, _panes, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let _ = gui.welcome.dismiss();
        gui.discovered_layouts = vec![library_file(dir.path())];
        let mut win = gui
            .windows
            .remove(&freminal_windowing::WindowId::for_test(1))
            .expect("window 1 exists");
        win.layout_picker.open();
        gui.pending_save_layout = Some(String::new());

        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            events: vec![key_event(Key::Enter, Modifiers::NONE)],
            ..Default::default()
        };
        let mut enter_left_for_others = false;
        let output = ctx.run_ui(raw, |ui| {
            gui.show_layout_picker(
                ui.ctx(),
                &mut win,
                PickerCover::Clear,
                MenuDropdown::Closed,
                TabBarPopup::Closed,
            );
            enter_left_for_others = ui.ctx().input(|i| i.key_pressed(Key::Enter));
        });
        output.drop_without_applying_deltas();

        assert!(
            enter_left_for_others,
            "the picker consumed the other modal's Enter"
        );
        assert!(win.layout_picker.is_open());
        assert!(gui.pending_load_layout.is_none());

        // With the other modal gone the same Enter loads.
        gui.pending_save_layout = None;
        let raw = egui::RawInput {
            events: vec![key_event(Key::Enter, Modifiers::NONE)],
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            gui.show_layout_picker(
                ui.ctx(),
                &mut win,
                PickerCover::Clear,
                MenuDropdown::Closed,
                TabBarPopup::Closed,
            );
        });
        output.drop_without_applying_deltas();
        assert!(gui.pending_load_layout.is_some());
        assert!(!win.layout_picker.is_open());
    }

    #[test]
    fn escape_that_dismisses_the_save_prompt_does_not_also_close_the_picker() {
        let (mut gui, _panes, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let _ = gui.welcome.dismiss();
        gui.discovered_layouts = vec![library_file(dir.path())];
        let mut win = gui
            .windows
            .remove(&freminal_windowing::WindowId::for_test(1))
            .expect("window 1 exists");
        win.layout_picker.open();
        gui.pending_save_layout = Some(String::new());
        let ctx = egui::Context::default();

        // One frame as `update()` runs it: sample the cover, draw the prompt,
        // then the picker.
        let frame = |gui: &mut FreminalGui, win: &mut PerWindowState, events| {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let output = ctx.run_ui(raw, |ui| {
                let cover = gui.picker_cover(win);
                gui.show_save_layout_prompt(ui.ctx());
                gui.show_layout_picker(
                    ui.ctx(),
                    win,
                    cover,
                    MenuDropdown::Closed,
                    TabBarPopup::Closed,
                );
            });
            output.drop_without_applying_deltas();
        };

        // Let the prompt's window exist, then dismiss it with Escape.
        frame(&mut gui, &mut win, Vec::new());
        frame(
            &mut gui,
            &mut win,
            vec![key_event(Key::Escape, Modifiers::NONE)],
        );
        assert!(
            gui.pending_save_layout.is_none(),
            "Escape closed the prompt"
        );
        assert!(win.layout_picker.is_open(), "the picker is still waiting");

        // The next frame draws it again: Enter now loads.
        frame(
            &mut gui,
            &mut win,
            vec![key_event(Key::Enter, Modifiers::NONE)],
        );
        assert!(gui.pending_load_layout.is_some());
        assert!(!win.layout_picker.is_open());
    }

    /// `count` layouts, enough to overflow the list's viewport.
    fn long_library(count: u32) -> Vec<LayoutSummary> {
        (0..count)
            .map(|i| layout(&format!("layout-{i:03}")))
            .collect()
    }

    /// Draw the list in `ctx` with `selected` highlighted and report the
    /// scroll viewport and the highlighted row's rectangle.
    fn draw_list(
        ctx: &egui::Context,
        layouts: &[LayoutSummary],
        selected: usize,
        selection_move: SelectionMove,
        time: f64,
    ) -> (egui::Rect, egui::Rect) {
        let filtered: Vec<usize> = (0..layouts.len()).collect();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            // Scrolling to a row is animated, so frames need to advance time.
            time: Some(time),
            ..Default::default()
        };
        let mut seen = None;
        let output = ctx.run_ui(raw, |ui| {
            let (scroll, _) = show_rows(ui, layouts, &filtered, selected, selection_move);
            seen = scroll.inner.map(|row| (scroll.inner_rect, row));
        });
        output.drop_without_applying_deltas();
        seen.expect("the selected row was drawn")
    }

    #[test]
    fn keyboard_navigation_scrolls_the_selected_row_into_view() {
        let layouts = long_library(60);
        let last = layouts.len() - 1;
        let ctx = egui::Context::default();
        draw_list(&ctx, &layouts, 0, SelectionMove::Unchanged, 0.0);
        draw_list(&ctx, &layouts, 0, SelectionMove::Unchanged, 0.1);

        // Up from the first row wraps to the last, far below the viewport.
        draw_list(&ctx, &layouts, last, SelectionMove::Moved, 0.2);
        let mut seen = (egui::Rect::NOTHING, egui::Rect::NOTHING);
        for step in 1..=30_u8 {
            let time = f64::from(step).mul_add(0.1, 0.2);
            seen = draw_list(&ctx, &layouts, last, SelectionMove::Unchanged, time);
        }
        let (viewport, row) = seen;
        assert!(
            viewport.contains_rect(row),
            "row {row:?} not inside viewport {viewport:?}"
        );
    }

    #[test]
    fn a_selection_that_did_not_move_by_key_does_not_scroll() {
        let layouts = long_library(60);
        let last = layouts.len() - 1;
        let ctx = egui::Context::default();
        let mut seen = (egui::Rect::NOTHING, egui::Rect::NOTHING);
        for step in 0..30_u8 {
            let time = f64::from(step) * 0.1;
            seen = draw_list(&ctx, &layouts, last, SelectionMove::Unchanged, time);
        }
        let (viewport, row) = seen;
        assert!(
            !viewport.contains_rect(row),
            "the list stays where the user left it"
        );
    }

    #[test]
    fn the_picker_yields_to_an_open_menu_or_tab_bar_popup() {
        let (mut gui, _panes, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let _ = gui.welcome.dismiss();
        gui.discovered_layouts = vec![library_file(dir.path())];
        let mut win = gui
            .windows
            .remove(&freminal_windowing::WindowId::for_test(1))
            .expect("window 1 exists");
        win.layout_picker.open();
        let ctx = egui::Context::default();

        for (menu, tab_popup) in [
            (MenuDropdown::Open, TabBarPopup::Closed),
            (MenuDropdown::Closed, TabBarPopup::Open),
        ] {
            let raw = egui::RawInput {
                events: vec![key_event(Key::Escape, Modifiers::NONE)],
                ..Default::default()
            };
            let mut escape_left_for_the_menu = false;
            let output = ctx.run_ui(raw, |ui| {
                gui.show_layout_picker(ui.ctx(), &mut win, PickerCover::Clear, menu, tab_popup);
                escape_left_for_the_menu = ui.ctx().input(|i| i.key_pressed(Key::Escape));
            });
            output.drop_without_applying_deltas();
            assert!(escape_left_for_the_menu, "{menu:?} {tab_popup:?}");
            assert!(win.layout_picker.is_open());
        }
    }

    #[test]
    fn a_closed_picker_is_idle() {
        let mut picker = LayoutPicker::default();
        assert!(matches!(
            frame_with_key(&mut picker, &library(), Some(Key::Enter)),
            LayoutPickerOutcome::Idle
        ));
    }

    #[test]
    fn enter_loads_the_highlighted_layout_and_closes() {
        let mut picker = LayoutPicker::default();
        picker.open();
        let layouts = library();
        let outcome = frame_with_key(&mut picker, &layouts, Some(Key::Enter));
        assert!(matches!(outcome, LayoutPickerOutcome::Load(l) if l.name == "Dev"));
        assert!(!picker.is_open());
    }

    #[test]
    fn down_then_enter_loads_the_next_layout() {
        let mut picker = LayoutPicker::default();
        picker.open();
        let layouts = library();
        assert!(matches!(
            frame_with_key(&mut picker, &layouts, Some(Key::ArrowDown)),
            LayoutPickerOutcome::Idle
        ));
        assert!(picker.is_open());
        let outcome = frame_with_key(&mut picker, &layouts, Some(Key::Enter));
        assert!(matches!(outcome, LayoutPickerOutcome::Load(l) if l.name == "Ops"));
    }

    #[test]
    fn escape_closes_without_loading() {
        let mut picker = LayoutPicker::default();
        picker.open();
        assert!(matches!(
            frame_with_key(&mut picker, &library(), Some(Key::Escape)),
            LayoutPickerOutcome::Closed
        ));
        assert!(!picker.is_open());
    }

    #[test]
    fn enter_on_an_empty_library_does_nothing_and_stays_open() {
        let mut picker = LayoutPicker::default();
        picker.open();
        assert!(matches!(
            frame_with_key(&mut picker, &[], Some(Key::Enter)),
            LayoutPickerOutcome::Idle
        ));
        assert!(picker.is_open());
    }

    #[test]
    fn an_idle_frame_leaves_the_picker_open() {
        let mut picker = LayoutPicker::default();
        picker.open();
        assert!(matches!(
            frame_with_key(&mut picker, &library(), None),
            LayoutPickerOutcome::Idle
        ));
        assert!(picker.is_open());
    }
}
