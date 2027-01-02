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
//! The filtering, key and selection decisions are the shared ones in
//! [`super::select_list`]; [`LayoutPicker::show`] only feeds them input and
//! draws the result.

use std::path::Path;

use freminal_common::layout::LayoutSummary;

use super::FreminalGui;
use super::chrome_damage::{MenuDropdown, TabBarPopup};
use super::chrome_paint::surface::ChromeShape;
use super::select_list::{
    BesideShare, ItemRows, ListItem, ListOutcome, ListState, ListWindow, RowKey, RowLimit,
    show_list_window, text_beside_label,
};
use super::window::PerWindowState;
use super::window_overlay::{OverlayCover, WindowOverlay};

/// The picker's window.
const WINDOW: ListWindow = ListWindow {
    notes: &[],
    title: "Load Layout",
    list_id: "layout_picker_list",
    footer: "Enter: load   Esc: close   ↑/↓: navigate",
    row_limit: RowLimit::Unlimited,
};

impl ListItem for LayoutSummary {
    fn label(&self) -> &str {
        &self.name
    }

    /// The file, since two layouts may give themselves the same name.
    fn key(&self) -> RowKey {
        RowKey::Named(self.path.as_os_str().to_owned())
    }
}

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

/// The layout picker of one window. Closed until [`Self::open`] is called.
#[derive(Debug, Default)]
pub(super) struct LayoutPicker {
    state: Option<ListState>,
}

impl LayoutPicker {
    /// Open the picker with an empty filter and the first row highlighted.
    /// Opening an open picker resets it the same way.
    pub(super) fn open(&mut self) {
        self.state = Some(ListState::default());
    }

    /// Close the picker.
    pub(super) fn close(&mut self) {
        self.state = None;
    }

    /// Whether the picker is open.
    pub(super) const fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// The egui layer the open picker is drawn in.
    pub(super) fn layer(&self) -> Option<egui::LayerId> {
        self.is_open().then(|| WINDOW.layer())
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
        shape: ChromeShape,
        layouts: &[LayoutSummary],
        layouts_dir: Option<&Path>,
    ) -> LayoutPickerOutcome {
        let Some(state) = self.state.as_mut() else {
            return LayoutPickerOutcome::Idle;
        };
        let decision = show_list_window(
            ctx,
            WINDOW,
            state,
            layouts,
            || empty_library_hint(layouts_dir),
            &ItemRows {
                shape,
                beside: description_of,
            },
        );
        let outcome = match decision {
            ListOutcome::Idle => LayoutPickerOutcome::Idle,
            ListOutcome::Chosen(index) => layouts
                .get(index)
                .map_or(LayoutPickerOutcome::Idle, |layout| {
                    LayoutPickerOutcome::Load(layout.clone())
                }),
            ListOutcome::Closed => LayoutPickerOutcome::Closed,
        };

        if !matches!(outcome, LayoutPickerOutcome::Idle) {
            self.close();
        }
        outcome
    }
}

impl FreminalGui {
    /// [`Self::overlay_cover`] for the layout picker. Pass the result to
    /// [`Self::show_layout_picker`].
    pub(super) fn picker_cover(&self, win: &PerWindowState) -> OverlayCover {
        self.overlay_cover(win, WindowOverlay::LayoutPicker)
    }

    /// Draw `win`'s layout picker for this frame and act on its outcome.
    ///
    /// The picker yields to everything else that takes the keyboard or
    /// focus (see [`Self::yielding_overlay_cover`]). While hidden it stays
    /// open, returning once they are gone.
    pub(super) fn show_layout_picker(
        &mut self,
        ctx: &egui::Context,
        win: &mut PerWindowState,
        cover: OverlayCover,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
    ) {
        let cover =
            self.yielding_overlay_cover(win, WindowOverlay::LayoutPicker, cover, menu, tab_popup);
        if cover == OverlayCover::Covered {
            return;
        }
        let outcome = win.layout_picker.show(
            ctx,
            ChromeShape::of(self.gui_theme.profile),
            &self.discovered_layouts,
            self.layout_library_dir.as_deref(),
        );
        self.handle_layout_picker_outcome(win, outcome);
    }

    /// Act on what the layout picker of `win` decided this frame: a chosen
    /// layout is loaded to replace the window's tabs, exactly as the Layouts
    /// menu does it. The picker has already closed itself for a choice or a
    /// dismissal, so nothing else is left to do.
    pub(super) fn handle_layout_picker_outcome(
        &mut self,
        win: &mut PerWindowState,
        outcome: LayoutPickerOutcome,
    ) {
        match outcome {
            LayoutPickerOutcome::Load(summary) => self.queue_layout_load(win, &summary),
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

/// Draw what a row holds besides the layout's name: its description, if it has
/// one.
fn description_of(ui: &mut egui::Ui, layout: &LayoutSummary) {
    if let Some(description) = &layout.description {
        text_beside_label(ui, &layout.name, description, BesideShare::AThird);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use egui::{Key, Modifiers};

    use super::*;
    use crate::gui::chrome_damage::TabBarDragState;
    use crate::gui::select_list::{ListInput, RowList, SelectionMove, filter_by_label, show_rows};
    use crate::gui::test_support::{gui_with_layout_library, tap};
    use crate::gui::window_overlay::{KeyboardSamples, PaneSurface, TabDrag};
    use freminal_common::config::Config;

    fn filter_layouts(layouts: &[LayoutSummary], query: &str) -> Vec<usize> {
        filter_by_label(layouts, query, |layout| &layout.name)
    }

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
        assert_eq!(picker.state, Some(ListState::default()));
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
            outcome = picker.show(ui.ctx(), ChromeShape::Soft, layouts, None);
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
    fn an_enter_held_since_before_the_list_opened_chooses_nothing() {
        let mut picker = LayoutPicker::default();
        let layouts = library();
        let ctx = egui::Context::default();
        let enter = || vec![key_event(Key::Enter, Modifiers::NONE)];
        // The key goes down while the list is closed and stays down.
        frame_with_events(&ctx, &mut picker, &layouts, enter());
        picker.open();

        for _ in 0..3 {
            let outcome = frame_with_events(&ctx, &mut picker, &layouts, enter());
            assert!(matches!(outcome, LayoutPickerOutcome::Idle), "{outcome:?}");
            assert!(picker.is_open());
        }

        let outcome = frame_with_events(&ctx, &mut picker, &layouts, tap(Key::Enter));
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

    /// The window a picker belongs to, out of the app as during its frame.
    fn take_window(gui: &mut FreminalGui) -> PerWindowState {
        gui.windows
            .remove(&freminal_windowing::WindowId::for_test(1))
            .expect("window 1 exists")
    }

    #[test]
    fn a_chosen_layout_goes_through_the_menu_load_path() {
        let (mut gui, _panes, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let summary = library_file(dir.path());
        let mut win = take_window(&mut gui);

        gui.handle_layout_picker_outcome(&mut win, LayoutPickerOutcome::Load(summary));

        let queued = gui
            .pending_load_layout
            .as_ref()
            .expect("the chosen layout is queued");
        assert_eq!(queued.layout.name, "Dev");
    }

    #[test]
    fn a_dismissed_or_idle_picker_queues_nothing() {
        let (mut gui, _panes, _dir) = gui_with_layout_library(&Config::default(), &[1]);

        let mut win = take_window(&mut gui);
        gui.handle_layout_picker_outcome(&mut win, LayoutPickerOutcome::Closed);
        gui.handle_layout_picker_outcome(&mut win, LayoutPickerOutcome::Idle);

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
        let mut win = take_window(&mut gui);
        gui.handle_layout_picker_outcome(&mut win, outcome);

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
                OverlayCover::Clear,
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
            events: tap(Key::Enter),
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            gui.show_layout_picker(
                ui.ctx(),
                &mut win,
                OverlayCover::Clear,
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
                gui.show_save_layout_prompt(ui.ctx(), win);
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
            let (scroll, _) = show_rows(
                ui,
                RowList {
                    id: WINDOW.list_id,
                    show: None,
                },
                layouts,
                &filtered,
                Some(selected),
                selection_move,
                &ItemRows {
                    shape: ChromeShape::Soft,
                    beside: description_of,
                },
            );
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

    /// A one-layout app with the picker open in its window.
    fn picker_open_window() -> (FreminalGui, PerWindowState, tempfile::TempDir) {
        let (mut gui, _panes, dir) = gui_with_layout_library(&Config::default(), &[1]);
        let _ = gui.welcome.dismiss();
        gui.discovered_layouts = vec![library_file(dir.path())];
        let mut win = gui
            .windows
            .remove(&freminal_windowing::WindowId::for_test(1))
            .expect("window 1 exists");
        win.layout_picker.open();
        (gui, win, dir)
    }

    fn active_view_state(win: &mut PerWindowState) -> &mut crate::gui::view_state::ViewState {
        &mut win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane")
            .view_state
    }

    /// One frame with `Enter` pressed afresh, as `update()` runs it: sample
    /// the cover, then draw the picker. Returns whether the Enter was left for
    /// whoever else wanted it.
    fn enter_frame(ctx: &egui::Context, gui: &mut FreminalGui, win: &mut PerWindowState) -> bool {
        let raw = egui::RawInput {
            events: tap(Key::Enter),
            ..Default::default()
        };
        let mut left_for_others = false;
        let output = ctx.run_ui(raw, |ui| {
            let cover = gui.picker_cover(win);
            gui.show_layout_picker(
                ui.ctx(),
                win,
                cover,
                MenuDropdown::Closed,
                TabBarPopup::Closed,
            );
            left_for_others = ui.ctx().input(|i| i.key_pressed(Key::Enter));
        });
        output.drop_without_applying_deltas();
        left_for_others
    }

    #[test]
    fn the_picker_yields_to_an_open_search_bar() {
        let (mut gui, mut win, _dir) = picker_open_window();
        active_view_state(&mut win).search_state.is_open = true;
        assert_eq!(gui.picker_cover(&win), OverlayCover::Covered);

        let ctx = egui::Context::default();
        assert!(enter_frame(&ctx, &mut gui, &mut win), "Enter was taken");
        assert!(win.layout_picker.is_open());
        assert!(gui.pending_load_layout.is_none());

        // Once the search bar closes the picker is drawn again.
        active_view_state(&mut win).search_state.is_open = false;
        assert!(!enter_frame(&ctx, &mut gui, &mut win));
        assert!(gui.pending_load_layout.is_some());
    }

    /// A window of two tabs whose active tab (the second) is split into two
    /// panes. Returns the app, the window, the id of the pane that is not
    /// active, and the temporary library.
    fn split_window() -> (
        FreminalGui,
        PerWindowState,
        crate::gui::panes::PaneId,
        tempfile::TempDir,
    ) {
        let (mut gui, _panes, dir) = gui_with_layout_library(&Config::default(), &[2]);
        let _ = gui.welcome.dismiss();
        gui.discovered_layouts = vec![library_file(dir.path())];
        let mut win = gui
            .windows
            .remove(&freminal_windowing::WindowId::for_test(1))
            .expect("window 1 exists");
        let other_id = crate::gui::panes::PaneIdGenerator::new(100).next_id();
        let (other_pane, _rx) = crate::gui::test_support::pane_with_input_rx(
            other_id,
            freminal_terminal_emulator::snapshot::TerminalSnapshot::empty(),
        );
        let active = win.tabs.active_tab_mut();
        let target = active.active_pane;
        active
            .pane_tree
            .split_with_id(
                target,
                crate::gui::panes::SplitDirection::Horizontal,
                other_pane,
            )
            .expect("the split succeeds");
        assert_ne!(active.active_pane, other_id, "the new pane is not active");
        win.layout_picker.open();
        (gui, win, other_id, dir)
    }

    #[test]
    fn a_search_bar_on_a_pane_that_is_not_active_leaves_the_picker_the_keyboard() {
        let (mut gui, mut win, other_id, _dir) = split_window();
        win.tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(other_id)
            .expect("the other pane exists")
            .view_state
            .search_state
            .is_open = true;
        assert_eq!(gui.picker_cover(&win), OverlayCover::Clear);
        let samples = KeyboardSamples {
            held: None,
            menu: MenuDropdown::Closed,
            tab_popup: TabBarPopup::Closed,
            drag: TabDrag {
                before_bar: TabBarDragState::Idle,
                drawn: TabBarDragState::Idle,
            },
        };
        let owner = gui.keyboard_owner(&win, samples);
        assert_eq!(
            owner.input_of(other_id, PaneSurface::SearchBar),
            ListInput::Leaves
        );

        let ctx = egui::Context::default();
        assert!(
            !enter_frame(&ctx, &mut gui, &mut win),
            "the picker takes Enter"
        );
        assert!(!win.layout_picker.is_open());
        assert!(gui.pending_load_layout.is_some());
    }

    #[test]
    fn a_search_bar_in_a_tab_that_is_not_active_does_not_cover_the_picker() {
        let (mut gui, mut win, _other_id, _dir) = split_window();
        let hidden = win
            .tabs
            .iter_mut()
            .next()
            .expect("the first tab exists")
            .active_pane_mut()
            .expect("the first tab has an active pane");
        hidden.view_state.search_state.is_open = true;
        assert_eq!(gui.picker_cover(&win), OverlayCover::Clear);

        let ctx = egui::Context::default();
        assert!(!enter_frame(&ctx, &mut gui, &mut win), "the picker took it");
        assert!(gui.pending_load_layout.is_some());
    }

    #[test]
    fn the_picker_yields_to_an_open_command_history_palette() {
        let (mut gui, mut win, _dir) = picker_open_window();
        active_view_state(&mut win).command_history.open();
        assert_eq!(gui.picker_cover(&win), OverlayCover::Covered);

        let ctx = egui::Context::default();
        assert!(enter_frame(&ctx, &mut gui, &mut win), "Enter was taken");
        assert!(win.layout_picker.is_open());
        assert!(gui.pending_load_layout.is_none());

        active_view_state(&mut win).command_history.close();
        assert!(!enter_frame(&ctx, &mut gui, &mut win));
        assert!(gui.pending_load_layout.is_some());
    }

    #[test]
    fn a_search_bar_opened_mid_frame_hides_the_picker_that_frame() {
        let (mut gui, mut win, _dir) = picker_open_window();
        // The cover was sampled before the search bar opened (a menu click
        // later in the frame), so only the live check can hide the picker.
        assert_eq!(gui.picker_cover(&win), OverlayCover::Clear);
        active_view_state(&mut win).search_state.is_open = true;

        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            events: vec![key_event(Key::Enter, Modifiers::NONE)],
            ..Default::default()
        };
        let mut left_for_others = false;
        let output = ctx.run_ui(raw, |ui| {
            gui.show_layout_picker(
                ui.ctx(),
                &mut win,
                OverlayCover::Clear,
                MenuDropdown::Closed,
                TabBarPopup::Closed,
            );
            left_for_others = ui.ctx().input(|i| i.key_pressed(Key::Enter));
        });
        output.drop_without_applying_deltas();
        assert!(left_for_others);
        assert!(win.layout_picker.is_open());
    }

    #[test]
    fn a_picker_opened_while_search_is_open_stays_hidden_until_search_closes() {
        let (mut gui, mut win, _dir) = picker_open_window();
        win.layout_picker.close();
        active_view_state(&mut win).search_state.is_open = true;

        gui.apply_deferred_action(
            freminal_common::keybindings::KeyAction::LoadLayout,
            &mut win,
            freminal_windowing::WindowId::for_test(1),
        );
        assert!(win.layout_picker.is_open());

        let ctx = egui::Context::default();
        assert!(enter_frame(&ctx, &mut gui, &mut win), "hidden while open");
        assert!(win.layout_picker.is_open());
        assert!(gui.pending_load_layout.is_none());

        active_view_state(&mut win).search_state.is_open = false;
        assert!(!enter_frame(&ctx, &mut gui, &mut win), "drawn again");
        assert!(gui.pending_load_layout.is_some());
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
                gui.show_layout_picker(ui.ctx(), &mut win, OverlayCover::Clear, menu, tab_popup);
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
    fn a_layout_added_above_the_highlight_does_not_move_it_to_another() {
        let mut picker = LayoutPicker::default();
        picker.open();
        let ctx = egui::Context::default();
        let down = vec![key_event(Key::ArrowDown, Modifiers::NONE)];
        frame_with_events(&ctx, &mut picker, &library(), down);

        let mut grown = vec![layout("Aaa")];
        grown.extend(library());
        let enter = vec![key_event(Key::Enter, Modifiers::NONE)];
        let outcome = frame_with_events(&ctx, &mut picker, &grown, enter);

        assert!(matches!(outcome, LayoutPickerOutcome::Load(l) if l.name == "Ops"));
    }

    #[test]
    fn removing_the_highlighted_layout_does_not_load_a_neighbour() {
        let mut picker = LayoutPicker::default();
        picker.open();
        let ctx = egui::Context::default();
        let enter = || vec![key_event(Key::Enter, Modifiers::NONE)];
        let down = vec![key_event(Key::ArrowDown, Modifiers::NONE)];
        frame_with_events(&ctx, &mut picker, &library(), down);

        let shrunk = vec![layout("Dev"), layout("devops")];
        let outcome = frame_with_events(&ctx, &mut picker, &shrunk, enter());

        assert!(matches!(outcome, LayoutPickerOutcome::Idle), "{outcome:?}");
        assert!(picker.is_open());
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

    /// The texts a frame of the picker painted where they can be seen.
    fn texts_in_view(
        ctx: &egui::Context,
        picker: &mut LayoutPicker,
        layouts: &[LayoutSummary],
        events: Vec<egui::Event>,
    ) -> Vec<String> {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let output = ctx.run_ui(raw, |ui| {
            picker.show(ui.ctx(), ChromeShape::Soft, layouts, None);
        });
        let texts = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    let rect = text.galley.rect.translate(text.pos.to_vec2());
                    clipped
                        .clip_rect
                        .contains(rect.center())
                        .then(|| text.galley.text().to_owned())
                }
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        texts
    }

    /// Frames enough for the window to size itself and a scroll to finish.
    fn settled_texts(
        ctx: &egui::Context,
        picker: &mut LayoutPicker,
        layouts: &[LayoutSummary],
    ) -> Vec<String> {
        for _ in 0..30 {
            texts_in_view(ctx, picker, layouts, Vec::new());
        }
        texts_in_view(ctx, picker, layouts, Vec::new())
    }

    #[test]
    fn a_reopened_picker_shows_its_highlighted_row() {
        let layouts = long_library(60);
        let ctx = egui::Context::default();
        let mut picker = LayoutPicker::default();
        picker.open();
        settled_texts(&ctx, &mut picker, &layouts);
        // Up from the first row wraps to the last, far below the viewport.
        let up = vec![key_event(Key::ArrowUp, Modifiers::NONE)];
        texts_in_view(&ctx, &mut picker, &layouts, up);
        let texts = settled_texts(&ctx, &mut picker, &layouts);
        assert!(
            !texts.contains(&"layout-000".to_owned()),
            "setup: the list is scrolled away from its first row: {texts:?}"
        );

        picker.close();
        picker.open();
        let texts = settled_texts(&ctx, &mut picker, &layouts);

        assert!(texts.contains(&"layout-000".to_owned()), "{texts:?}");
    }
}
