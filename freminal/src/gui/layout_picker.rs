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

use egui::{Align2, Color32, Frame, Key, Modifiers};
use freminal_common::layout::LayoutSummary;

use super::FreminalGui;
use super::hover_cursor::HoverAffordance;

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

/// The selection after `key` moves it one row up or down in a list of `len`
/// rows, wrapping at both ends. Other keys keep it. An empty list selects
/// row 0.
fn step_selection(selected: usize, len: usize, key: PickerKey) -> usize {
    if len == 0 {
        return 0;
    }
    match key {
        PickerKey::Up => {
            if selected == 0 || selected >= len {
                len - 1
            } else {
                selected - 1
            }
        }
        PickerKey::Down => (selected + 1) % len,
        PickerKey::Enter | PickerKey::Escape => selected.min(len - 1),
    }
}

/// `selected` pulled back inside a list of `len` rows, for when a narrower
/// filter shrinks the list under the highlight.
fn clamp_selection(selected: usize, len: usize) -> usize {
    selected.min(len.saturating_sub(1))
}

/// What `key` does with `selected` highlighted in a filtered list of `len`.
pub(super) fn key_effect(key: PickerKey, selected: usize, len: usize) -> KeyEffect {
    match key {
        PickerKey::Escape => KeyEffect::Close,
        PickerKey::Up | PickerKey::Down => {
            if len == 0 {
                KeyEffect::None
            } else {
                KeyEffect::Select(step_selection(selected, len, key))
            }
        }
        PickerKey::Enter => {
            if selected < len {
                KeyEffect::Load(selected)
            } else {
                KeyEffect::None
            }
        }
    }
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

        // Consume before the filter field is added so Enter and the arrows do
        // not also act on the TextEdit.
        for (egui_key, key) in [
            (Key::ArrowUp, PickerKey::Up),
            (Key::ArrowDown, PickerKey::Down),
            (Key::Enter, PickerKey::Enter),
            (Key::Escape, PickerKey::Escape),
        ] {
            if !ctx.input_mut(|i| i.consume_key(Modifiers::NONE, egui_key)) {
                continue;
            }
            match key_effect(key, state.selected, filtered.len()) {
                KeyEffect::None => {}
                KeyEffect::Select(row) => state.selected = row,
                KeyEffect::Load(row) => {
                    if let Some(layout) = filtered.get(row).and_then(|&i| layouts.get(i)) {
                        outcome = LayoutPickerOutcome::Load(layout.clone());
                    }
                }
                KeyEffect::Close => outcome = LayoutPickerOutcome::Closed,
            }
        }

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
                if response.changed() {
                    // The filter just changed: re-derive the rows so the
                    // list drawn below matches the text above it.
                    filtered = filter_layouts(layouts, &state.query);
                    state.selected = clamp_selection(state.selected, filtered.len());
                }

                ui.separator();

                if layouts.is_empty() {
                    ui.label(empty_library_hint(layouts_dir));
                } else if filtered.is_empty() {
                    ui.label("No matches.");
                } else {
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            for (row, &index) in filtered.iter().enumerate() {
                                let Some(layout) = layouts.get(index) else {
                                    continue;
                                };
                                if layout_row(ui, layout, row == state.selected).clicked() {
                                    outcome = LayoutPickerOutcome::Load(layout.clone());
                                }
                            }
                        });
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

/// Draw one row (the layout's name, and its description when it has one) and
/// return its response; a click on it loads the layout.
fn layout_row(ui: &mut egui::Ui, layout: &LayoutSummary, selected: bool) -> egui::Response {
    let fill = if selected {
        ui.visuals().selection.bg_fill
    } else {
        Color32::TRANSPARENT
    };
    Frame::NONE
        .fill(fill)
        .inner_margin(egui::Margin::symmetric(4, 2))
        .show(ui, |ui| {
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
        assert_eq!(step_selection(0, 3, PickerKey::Down), 1);
        assert_eq!(step_selection(2, 3, PickerKey::Down), 0);
        assert_eq!(step_selection(1, 3, PickerKey::Up), 0);
        assert_eq!(step_selection(0, 3, PickerKey::Up), 2);
        assert_eq!(step_selection(0, 0, PickerKey::Down), 0);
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

    /// Run one headless frame with `key` pressed and return the outcome.
    fn frame_with_key(
        picker: &mut LayoutPicker,
        layouts: &[LayoutSummary],
        key: Option<Key>,
    ) -> LayoutPickerOutcome {
        let ctx = egui::Context::default();
        let events = key
            .map(|key| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            })
            .into_iter()
            .collect();
        let raw = egui::RawInput {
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
