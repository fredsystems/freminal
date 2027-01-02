// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The preset list: a filterable, centred list of the configured presets. A
//! new tab is opened with the one chosen, or the focused pane takes it.
//!
//! It is opened by `KeyAction::NewTabWithPreset` or
//! `KeyAction::SwitchPreset` and works as the layout picker does (see
//! [`super::select_list`]). One list serves both purposes, so opening it for
//! one replaces it if it is open for the other. The rows are read from the
//! live config every frame, so a reload while the list is open is shown.
//!
//! A preset's environment values may be secrets: only the number of variables
//! is ever shown.

use freminal_common::config::BellMode;
use freminal_common::preset::{Preset, PresetsConfig};

use super::FreminalGui;
use super::chrome_damage::{MenuDropdown, TabBarPopup};
use super::chrome_paint::surface::ChromeShape;
use super::pane_preset::PresetForPane;
use super::panes::PaneId;
use super::select_list::{
    Anchor, BesideShare, FilterHighlight, ItemRows, ListItem, ListOutcome, ListState, ListWindow,
    RowKey, RowLimit, show_list_window, text_beside_label,
};
use super::window::PerWindowState;
use super::window_overlay::{OverlayCover, WindowOverlay};

/// Shown when the config has no presets.
const NO_PRESETS_HINT: &str = "No presets. Add one in Settings, on the Presets tab.";

/// The row that takes a pane's preset away.
const NO_PRESET_LABEL: &str = "No preset";

/// What switching a pane's preset does and leaves alone.
const SWITCH_NOTE: &str = "Theme, bell and ligatures change now; the running program keeps its shell, environment and \
     command.";

/// The list's window when it opens a tab.
const NEW_TAB_WINDOW: ListWindow = ListWindow {
    title: "New Tab with Preset",
    list_id: "preset_picker_list",
    footer: "Enter: open   Esc: close   ↑/↓: navigate",
    notes: &[],
    row_limit: RowLimit::Unlimited,
};

/// The list's window when it changes a pane's preset.
const SWITCH_WINDOW: ListWindow = ListWindow {
    title: "Switch Preset",
    list_id: "preset_switch_list",
    footer: "Enter: switch   Esc: close   ↑/↓: navigate",
    notes: &[SWITCH_NOTE],
    row_limit: RowLimit::Unlimited,
};

/// [`SWITCH_WINDOW`] with no presets configured, for a pane that still has a
/// preset's name: the rows are not empty, so the hint is one of the notes.
const SWITCH_WITHOUT_PRESETS_WINDOW: ListWindow = ListWindow {
    notes: &[SWITCH_NOTE, NO_PRESETS_HINT],
    ..SWITCH_WINDOW
};

/// What the list was opened to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PickerPurpose {
    /// Open a new tab with the preset chosen.
    NewTab,
    /// Give the choice to this pane, the one that had focus when the list
    /// opened, wherever focus has gone since.
    Switch(PaneId),
}

/// What a pane is to be switched to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PresetSelection {
    /// The global theme, bell and ligatures.
    NoPreset,
    /// The preset of this name.
    Named(String),
}

/// What the list asks of its owner after a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PresetPickerOutcome {
    /// Nothing was decided this frame (the list is closed, or still open).
    Idle,
    /// Open a tab with the preset of this name. The list has closed itself.
    Open(String),
    /// Give `pane` this preset. The list has closed itself.
    Switch { pane: PaneId, to: PresetSelection },
    /// The user dismissed the list without choosing. It has closed itself.
    Closed,
}

/// What a row stands for. The type, not the text, tells the row that takes a
/// preset away from a preset of the same name.
#[derive(Debug, Clone, Copy)]
enum RowChoice<'a> {
    NoPreset,
    Configured(&'a str, &'a Preset),
    /// The pane's preset, which the config no longer has.
    Unconfigured(&'a str),
}

/// Whether a row is what the pane being switched has now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowMark {
    Current,
    Other,
}

#[derive(Debug, Clone, Copy)]
struct Row<'a> {
    choice: RowChoice<'a>,
    mark: RowMark,
}

impl<'a> Row<'a> {
    /// The row's label, which the filter matches.
    const fn name(&self) -> &'a str {
        match self.choice {
            RowChoice::NoPreset => NO_PRESET_LABEL,
            RowChoice::Configured(name, _) | RowChoice::Unconfigured(name) => name,
        }
    }
}

impl ListItem for Row<'_> {
    fn label(&self) -> &str {
        self.name()
    }

    /// A preset is the same row whether or not the config still has it.
    fn key(&self) -> RowKey {
        match self.choice {
            RowChoice::NoPreset => RowKey::Fixed,
            RowChoice::Configured(name, _) | RowChoice::Unconfigured(name) => {
                RowKey::Named(name.into())
            }
        }
    }
}

/// The rows that open a tab: the configured presets, none of them marked.
fn new_tab_rows(presets: &PresetsConfig) -> Vec<Row<'_>> {
    presets
        .iter()
        .map(|(name, preset)| Row {
            choice: RowChoice::Configured(name, preset),
            mark: RowMark::Other,
        })
        .collect()
}

/// The rows that switch a pane whose preset is `current`: "No preset" first,
/// then `current` if the config no longer has it, then the configured
/// presets. There are none for a pane without a preset when none is
/// configured.
fn switch_rows<'a>(presets: &'a PresetsConfig, current: Option<&'a str>) -> Vec<Row<'a>> {
    let configured = new_tab_rows(presets);
    if configured.is_empty() && current.is_none() {
        return configured;
    }
    let mark = |is_current| {
        if is_current {
            RowMark::Current
        } else {
            RowMark::Other
        }
    };
    let mut rows = vec![Row {
        choice: RowChoice::NoPreset,
        mark: mark(current.is_none()),
    }];
    if let Some(name) = current.filter(|name| presets.get(name).is_none()) {
        rows.push(Row {
            choice: RowChoice::Unconfigured(name),
            mark: RowMark::Current,
        });
    }
    rows.extend(configured.into_iter().map(|row| Row {
        mark: mark(current == Some(row.name())),
        ..row
    }));
    rows
}

/// An open list.
#[derive(Debug)]
struct OpenList {
    purpose: PickerPurpose,
    list: ListState,
}

/// The preset list of one window. Closed until [`Self::open`] or
/// [`Self::open_switch`] is called.
#[derive(Debug, Default)]
pub(super) struct PresetPicker {
    state: Option<OpenList>,
}

impl PresetPicker {
    /// Open the list to open a tab, with an empty filter and the first row
    /// highlighted. Opening an open list resets it the same way.
    pub(super) fn open(&mut self) {
        self.state = Some(OpenList {
            purpose: PickerPurpose::NewTab,
            list: ListState::default(),
        });
    }

    /// Open the list to switch the preset of `pane`, which is `current`, with
    /// the row of that preset highlighted. For a pane without one the first
    /// preset is, as when opening a tab: `Enter` on "No preset" would change
    /// nothing, and look as if switching did not work.
    pub(super) fn open_switch(
        &mut self,
        pane: PaneId,
        presets: &PresetsConfig,
        current: Option<&str>,
    ) {
        let rows = switch_rows(presets, current);
        let marked = rows
            .iter()
            .enumerate()
            .find(|(_, row)| row.mark == RowMark::Current && row.key() != RowKey::Fixed);
        // Without one of its own to open on, the list opens on the first preset
        // there is when it is drawn.
        let (selected, anchor) = marked.map_or((0, Anchor::Position), |(position, row)| {
            (position, Anchor::Row(row.key()))
        });
        self.state = Some(OpenList {
            purpose: PickerPurpose::Switch(pane),
            list: ListState {
                selected,
                anchor,
                on_filter: FilterHighlight::ReturnsToFirst,
                ..ListState::default()
            },
        });
    }

    /// Close the list.
    pub(super) fn close(&mut self) {
        self.state = None;
    }

    /// Whether the list is open.
    pub(super) const fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// The egui layer the open list is drawn in.
    pub(super) fn layer(&self) -> Option<egui::LayerId> {
        self.state.as_ref().map(|open| match open.purpose {
            PickerPurpose::NewTab => NEW_TAB_WINDOW.layer(),
            PickerPurpose::Switch(_) => SWITCH_WINDOW.layer(),
        })
    }

    /// The pane the open list is to switch, if that is what it is open for.
    fn switch_target(&self) -> Option<PaneId> {
        match self.state.as_ref()?.purpose {
            PickerPurpose::Switch(pane) => Some(pane),
            PickerPurpose::NewTab => None,
        }
    }

    /// Draw the list for one frame over `presets` and return what the user
    /// decided. `current` is the preset of the pane being switched, if the
    /// list is open for that and the pane has one. On any outcome but
    /// [`PresetPickerOutcome::Idle`] it has already closed itself.
    fn show(
        &mut self,
        ctx: &egui::Context,
        shape: ChromeShape,
        presets: &PresetsConfig,
        current: Option<&str>,
    ) -> PresetPickerOutcome {
        let Some(open) = self.state.as_mut() else {
            return PresetPickerOutcome::Idle;
        };
        let (window, rows) = match open.purpose {
            PickerPurpose::NewTab => (NEW_TAB_WINDOW, new_tab_rows(presets)),
            PickerPurpose::Switch(_) => {
                let rows = switch_rows(presets, current);
                let window = if presets.iter().next().is_none() && !rows.is_empty() {
                    SWITCH_WITHOUT_PRESETS_WINDOW
                } else {
                    SWITCH_WINDOW
                };
                (window, rows)
            }
        };
        let decision = show_list_window(
            ctx,
            window,
            &mut open.list,
            &rows,
            || NO_PRESETS_HINT.to_owned(),
            &ItemRows {
                shape,
                beside: settings_of,
            },
        );
        let outcome = match decision {
            ListOutcome::Idle => PresetPickerOutcome::Idle,
            ListOutcome::Chosen(index) => rows
                .get(index)
                .map_or(PresetPickerOutcome::Idle, |row| chosen(open.purpose, *row)),
            ListOutcome::Closed => PresetPickerOutcome::Closed,
        };

        if outcome != PresetPickerOutcome::Idle {
            self.close();
        }
        outcome
    }
}

/// What choosing `row` in a list open for `purpose` asks for.
fn chosen(purpose: PickerPurpose, row: Row<'_>) -> PresetPickerOutcome {
    let to = match row.choice {
        RowChoice::NoPreset => PresetSelection::NoPreset,
        RowChoice::Configured(name, _) | RowChoice::Unconfigured(name) => {
            PresetSelection::Named(name.to_owned())
        }
    };
    match (purpose, to) {
        (PickerPurpose::Switch(pane), to) => PresetPickerOutcome::Switch { pane, to },
        (PickerPurpose::NewTab, PresetSelection::Named(name)) => PresetPickerOutcome::Open(name),
        // A list that opens tabs has no "No preset" row.
        (PickerPurpose::NewTab, PresetSelection::NoPreset) => PresetPickerOutcome::Idle,
    }
}

impl FreminalGui {
    /// [`Self::overlay_cover`] for the preset list. Pass the result to
    /// [`Self::show_preset_picker`].
    pub(super) fn preset_picker_cover(&self, win: &PerWindowState) -> OverlayCover {
        self.overlay_cover(win, WindowOverlay::PresetPicker)
    }

    /// Draw `win`'s preset list for this frame and return what was chosen, for
    /// [`Self::apply_preset_choice`].
    ///
    /// The list yields as the layout picker does (see
    /// [`Self::yielding_overlay_cover`]); the layout picker in turn yields to
    /// it. A list open to switch a pane that has since closed closes too.
    pub(super) fn show_preset_picker(
        &self,
        ctx: &egui::Context,
        win: &mut PerWindowState,
        cover: OverlayCover,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
    ) -> PresetPickerOutcome {
        let current = match win.preset_picker.switch_target() {
            Some(target) => {
                let Some(pane) = win.tabs.iter().find_map(|tab| tab.pane_tree.find(target)) else {
                    win.preset_picker.close();
                    return PresetPickerOutcome::Closed;
                };
                pane.preset.name().map(str::to_owned)
            }
            None => None,
        };
        let cover =
            self.yielding_overlay_cover(win, WindowOverlay::PresetPicker, cover, menu, tab_popup);
        if cover == OverlayCover::Covered {
            return PresetPickerOutcome::Idle;
        }
        let shape = ChromeShape::of(self.gui_theme.profile);
        win.preset_picker
            .show(ctx, shape, &self.config.presets, current.as_deref())
    }

    /// Do what the preset list asked for: open a tab, or switch a pane.
    pub(super) fn apply_preset_choice(
        &self,
        win: &mut PerWindowState,
        choice: PresetPickerOutcome,
    ) {
        match choice {
            PresetPickerOutcome::Open(name) => self.open_preset_tab(win, &name),
            PresetPickerOutcome::Switch { pane, to } => self.switch_pane_preset(win, pane, &to),
            PresetPickerOutcome::Idle | PresetPickerOutcome::Closed => {}
        }
    }

    /// Give the pane `pane_id` of `win` the preset `to`: its theme, bell and
    /// ligatures, and what a split of it starts with. The program in it is
    /// left alone. A pane that has closed is ignored.
    fn switch_pane_preset(&self, win: &mut PerWindowState, pane_id: PaneId, to: &PresetSelection) {
        let Some(pane) = win.tabs.iter().find_map(|tab| tab.pane_tree.find(pane_id)) else {
            return;
        };
        let name = match to {
            PresetSelection::NoPreset => None,
            PresetSelection::Named(name) => Some(name.as_str()),
        };
        // Choosing the name the pane already has is not news, configured or
        // not: the list says which it is.
        let renamed = pane.preset.name() != name;
        let PresetForPane {
            preset,
            unconfigured,
            ..
        } = PresetForPane::look_up(name, &self.config, None);
        let theme = win.effective_theme(&self.config);
        win.set_pane_preset(pane_id, preset, theme, self.preview_theme.as_ref());
        if let Some(name) = unconfigured.filter(|_| renamed) {
            self.push_missing_preset_toast("Pane switched without its preset", name);
        }
        // The pane was drawn before its cached colours were dropped.
        win.follow_up.request();
    }
}

/// Draw what a row holds besides its name: what it sets, after the word
/// "current" when it is what the pane has.
fn settings_of(ui: &mut egui::Ui, row: &Row<'_>) {
    let current = (row.mark == RowMark::Current).then(|| "current".to_owned());
    let sets = match row.choice {
        RowChoice::NoPreset => Some("the global theme, bell and ligatures".to_owned()),
        RowChoice::Configured(_, preset) => preset_summary(preset),
        RowChoice::Unconfigured(_) => Some("no longer configured".to_owned()),
    };
    let parts: Vec<String> = [current, sets].into_iter().flatten().collect();
    if !parts.is_empty() {
        text_beside_label(ui, row.label(), &parts.join(" · "), BesideShare::AThird);
    }
}

/// One line saying what `preset` sets, or `None` when it sets nothing. It
/// never holds an environment variable's value.
fn preset_summary(preset: &Preset) -> Option<String> {
    // An empty shell or command is the same as none, as when a pane is spawned.
    let set = |value: &Option<String>| value.clone().filter(|value| !value.is_empty());
    let variables = preset.env.vars().len();
    let parts: Vec<String> = [
        set(&preset.shell).map(|shell| format!("shell {shell}")),
        set(&preset.command).map(|command| format!("command {command}")),
        preset
            .dark_theme
            .as_ref()
            .map(|theme| format!("dark theme {theme}")),
        preset
            .light_theme
            .as_ref()
            .map(|theme| format!("light theme {theme}")),
        preset.bell.map(|bell| format!("bell {}", bell_name(bell))),
        preset
            .ligatures
            .map(|on| format!("ligatures {}", if on { "on" } else { "off" })),
        match variables {
            0 => None,
            1 => Some("1 variable".to_owned()),
            many => Some(format!("{many} variables")),
        },
    ]
    .into_iter()
    .flatten()
    .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The name `bell` has in the config file.
const fn bell_name(bell: BellMode) -> &'static str {
    match bell {
        BellMode::Visual => "visual",
        BellMode::None => "none",
        BellMode::Audio => "audio",
        BellMode::Both => "both",
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use egui::{Key, Modifiers};
    use freminal_common::config::Config;
    use freminal_common::keybindings::KeyAction;
    use freminal_common::preset::PresetEnv;
    use freminal_windowing::WindowId;

    use super::*;
    use crate::gui::pane_preset::PanePreset;
    use crate::gui::pane_preset::test_support::{looks, with_presets};
    use crate::gui::test_support::{gui_with_windows, tap};

    fn three() -> Config {
        with_presets(
            Config::default(),
            &[
                ("Dev", looks(None, None, None)),
                ("devops", looks(None, None, None)),
                ("Ops", looks(None, None, None)),
            ],
        )
    }

    fn window_id() -> WindowId {
        WindowId::for_test(1)
    }

    /// An app and its only window, with the preset list open.
    fn open_list(config: &Config) -> (FreminalGui, PerWindowState) {
        let (mut gui, _panes) = gui_with_windows(config, &[1]);
        // A first run opens the welcome overlay.
        let _ = gui.welcome.dismiss();
        let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
        win.preset_picker.open();
        (gui, win)
    }

    fn key(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn raw(events: Vec<egui::Event>) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        }
    }

    /// What one frame decided, what it painted, and the keys it left.
    struct Frame {
        outcome: PresetPickerOutcome,
        /// The name of the preset a tab was asked to be opened with.
        chosen: Option<String>,
        texts: Vec<String>,
        /// Where each text was drawn.
        places: Vec<(String, egui::Rect)>,
        enter_left: bool,
        escape_left: bool,
    }

    /// One frame as `update()` runs it: sample the cover, then draw the list.
    fn frame(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
    ) -> Frame {
        frame_under(
            ctx,
            gui,
            win,
            events,
            MenuDropdown::Closed,
            TabBarPopup::Closed,
        )
    }

    fn frame_under(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        events: Vec<egui::Event>,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
    ) -> Frame {
        let mut outcome = PresetPickerOutcome::Idle;
        let mut enter_left = false;
        let mut escape_left = false;
        let output = ctx.run_ui(raw(events), |ui| {
            let cover = gui.preset_picker_cover(win);
            outcome = gui.show_preset_picker(ui.ctx(), win, cover, menu, tab_popup);
            enter_left = ui.ctx().input(|i| i.key_pressed(Key::Enter));
            escape_left = ui.ctx().input(|i| i.key_pressed(Key::Escape));
        });
        let places: Vec<(String, egui::Rect)> = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    Some((text.galley.text().to_owned(), text.visual_bounding_rect()))
                }
                _ => None,
            })
            .collect();
        let texts = places.iter().map(|(text, _)| text.clone()).collect();
        output.drop_without_applying_deltas();
        let chosen = match &outcome {
            PresetPickerOutcome::Open(name) => Some(name.clone()),
            _ => None,
        };
        Frame {
            outcome,
            chosen,
            texts,
            places,
            enter_left,
            escape_left,
        }
    }

    /// Frames until the window has its size and the filter has focus, and the
    /// text the last one painted.
    fn settle(ctx: &egui::Context, gui: &FreminalGui, win: &mut PerWindowState) -> Vec<String> {
        frame(ctx, gui, win, Vec::new());
        frame(ctx, gui, win, Vec::new());
        frame(ctx, gui, win, Vec::new()).texts
    }

    #[test]
    fn typed_text_narrows_the_list_before_enter_in_the_same_frame_picks() {
        let (gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);

        let got = frame(
            &ctx,
            &gui,
            &mut win,
            vec![egui::Event::Text("ops".to_owned()), key(Key::Enter)],
        );

        // Name order is Dev, Ops, devops: "ops" keeps the last two.
        assert_eq!(got.chosen.as_deref(), Some("Ops"));
        assert!(!win.preset_picker.is_open());
    }

    #[test]
    fn down_then_enter_chooses_the_second_preset() {
        let (gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();

        let got = frame(
            &ctx,
            &gui,
            &mut win,
            vec![key(Key::ArrowDown), key(Key::Enter)],
        );

        assert_eq!(got.chosen.as_deref(), Some("Ops"));
    }

    /// Hold Enter from before the list that `action` opens is open: it chooses
    /// nothing, and a fresh press then does.
    #[track_caller]
    fn assert_held_enter_chooses_nothing(action: KeyAction) {
        let (mut gui, mut win) = open_list(&three());
        win.preset_picker.close();
        let ctx = egui::Context::default();
        // The key goes down while the list is closed and stays down.
        frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);
        gui.apply_deferred_action(action, &mut win, window_id());

        for _ in 0..3 {
            let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);
            assert_eq!(got.outcome, PresetPickerOutcome::Idle);
            assert!(win.preset_picker.is_open());
        }

        let got = frame(&ctx, &gui, &mut win, tap(Key::Enter));
        assert_ne!(got.outcome, PresetPickerOutcome::Idle);
        assert!(!win.preset_picker.is_open());
    }

    // One test for each list, so that each is seen to fail by itself.

    #[test]
    fn an_enter_held_since_before_the_new_tab_list_opened_chooses_nothing() {
        assert_held_enter_chooses_nothing(KeyAction::NewTabWithPreset);
    }

    #[test]
    fn an_enter_held_since_before_the_switch_list_opened_chooses_nothing() {
        assert_held_enter_chooses_nothing(KeyAction::SwitchPreset);
    }

    #[test]
    fn escape_closes_the_list_and_chooses_nothing() {
        let (gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();

        let got = frame(&ctx, &gui, &mut win, vec![key(Key::Escape)]);

        assert_eq!(got.chosen, None);
        assert!(!got.escape_left, "the list took it");
        assert!(!win.preset_picker.is_open());
        assert_eq!(win.tabs.tab_count(), 1);
    }

    #[test]
    fn without_presets_the_list_says_how_to_add_one_and_escape_closes_it() {
        let (gui, mut win) = open_list(&Config::default());
        let ctx = egui::Context::default();
        let texts = settle(&ctx, &gui, &mut win);
        assert!(texts.iter().any(|t| t == NO_PRESETS_HINT), "{texts:?}");
        assert!(NO_PRESETS_HINT.contains("in Settings, on the Presets tab"));

        let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);
        assert_eq!(got.chosen, None);
        assert!(win.preset_picker.is_open());

        frame(&ctx, &gui, &mut win, vec![key(Key::Escape)]);
        assert!(!win.preset_picker.is_open());
    }

    #[test]
    fn a_filter_matching_nothing_says_so_and_enter_does_nothing() {
        let (gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);

        let got = frame(
            &ctx,
            &gui,
            &mut win,
            vec![egui::Event::Text("zzz".to_owned()), key(Key::Enter)],
        );

        assert_eq!(got.chosen, None);
        assert!(
            got.texts.iter().any(|t| t == "No matches."),
            "{:?}",
            got.texts
        );
        assert!(!got.texts.iter().any(|t| t == "Dev"), "{:?}", got.texts);
        assert!(win.preset_picker.is_open());
    }

    /// Click at `pos`: move, press and release on separate frames.
    fn click_at(
        ctx: &egui::Context,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        pos: egui::Pos2,
    ) -> Option<String> {
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(ctx, gui, win, vec![egui::Event::PointerMoved(pos)]);
        frame(ctx, gui, win, vec![button(true)]);
        frame(ctx, gui, win, vec![button(false)]).chosen
    }

    #[test]
    fn a_click_on_a_row_chooses_it() {
        let (gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);
        // `egui::Window::new` keys its area on `Id::unique(title.text())`, and
        // `text()` is an `Option`, hence the `Some`.
        let rect = ctx
            .memory(|m| m.area_rect(egui::Id::unique(Some(NEW_TAB_WINDOW.title))))
            .expect("the window was drawn");

        // The rows' rectangles are not exposed, so sweep up from the bottom.
        let chosen = (1u8..80)
            .map(|i| f32::from(i).mul_add(-4.0, rect.bottom()))
            .take_while(|y| *y > rect.top())
            .find_map(|y| click_at(&ctx, &gui, &mut win, egui::pos2(rect.left() + 40.0, y)));

        assert_eq!(chosen.as_deref(), Some("devops"));
        assert!(!win.preset_picker.is_open());
    }

    fn full() -> Preset {
        Preset {
            dark_theme: Some("dracula".to_owned()),
            light_theme: Some("catppuccin-latte".to_owned()),
            bell: Some(BellMode::Audio),
            ligatures: Some(true),
            shell: Some("/bin/zsh".to_owned()),
            command: Some("ssh build-host".to_owned()),
            env: PresetEnv::new(BTreeMap::from([
                ("API_TOKEN".to_owned(), "SECRET-ENV".to_owned()),
                ("OTHER".to_owned(), "SECRET-OTHER".to_owned()),
            ])),
        }
    }

    #[test]
    fn a_row_says_what_the_preset_sets_and_shows_no_env_value() {
        let config = with_presets(Config::default(), &[("work", full())]);
        let (gui, mut win) = open_list(&config);
        let ctx = egui::Context::default();

        let texts = settle(&ctx, &gui, &mut win);

        let summary = "shell /bin/zsh · command ssh build-host · dark theme dracula · \
                       light theme catppuccin-latte · bell audio · ligatures on · 2 variables";
        assert_eq!(preset_summary(&full()).as_deref(), Some(summary));
        let off = Preset {
            ligatures: Some(false),
            ..Preset::default()
        };
        assert_eq!(preset_summary(&off).as_deref(), Some("ligatures off"));
        assert!(texts.iter().any(|t| t == "work"), "{texts:?}");
        assert!(texts.iter().any(|t| t == summary), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("SECRET")), "{texts:?}");
        assert!(!texts.iter().any(|t| t.contains("API_TOKEN")), "{texts:?}");
    }

    #[test]
    fn a_row_leaves_out_what_is_unset() {
        assert_eq!(preset_summary(&Preset::default()), None);
        let empty = Preset {
            shell: Some(String::new()),
            command: Some(String::new()),
            ..Preset::default()
        };
        assert_eq!(preset_summary(&empty), None);
        let one = Preset {
            bell: Some(BellMode::None),
            env: PresetEnv::new(BTreeMap::from([("A".to_owned(), "b".to_owned())])),
            ..Preset::default()
        };
        assert_eq!(
            preset_summary(&one).as_deref(),
            Some("bell none · 1 variable")
        );
    }

    #[test]
    fn a_reload_while_the_list_is_open_is_shown() {
        let (mut gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();
        assert!(settle(&ctx, &gui, &mut win).iter().any(|t| t == "Dev"));

        gui.config = with_presets(gui.config.clone(), &[("Ops", looks(None, None, None))]);
        let texts = settle(&ctx, &gui, &mut win);

        assert!(!texts.iter().any(|t| t == "Dev"), "{texts:?}");
        assert!(texts.iter().any(|t| t == "Ops"), "{texts:?}");
        // "Dev" was highlighted and is gone, so the user picks again.
        let got = frame(
            &ctx,
            &gui,
            &mut win,
            vec![key(Key::ArrowDown), key(Key::Enter)],
        );
        assert_eq!(got.chosen.as_deref(), Some("Ops"));
    }

    /// Exactly the presets `names`, none of which sets anything.
    fn only(config: &Config, names: &[&str]) -> Config {
        let presets: Vec<(&str, Preset)> = names
            .iter()
            .map(|name| (*name, looks(None, None, None)))
            .collect();
        with_presets(config.clone(), &presets)
    }

    #[test]
    fn a_preset_added_above_the_highlight_does_not_move_it_to_another() {
        let (mut gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);
        frame(&ctx, &gui, &mut win, vec![key(Key::ArrowDown)]);

        // "Ops" is highlighted; "Aaa" sorts above it.
        gui.config = only(&gui.config, &["Aaa", "Dev", "Ops", "devops"]);
        let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);

        assert_eq!(got.chosen.as_deref(), Some("Ops"));
    }

    #[test]
    fn the_first_highlighted_preset_stays_highlighted_when_one_sorts_before_it() {
        let (mut gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);

        gui.config = only(&gui.config, &["Aaa", "Dev", "Ops", "devops"]);
        settle(&ctx, &gui, &mut win);
        let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);

        assert_eq!(got.chosen.as_deref(), Some("Dev"));
    }

    #[test]
    fn removing_the_highlighted_preset_leaves_nothing_highlighted() {
        for (moves, expected) in [(Key::ArrowDown, "Dev"), (Key::ArrowUp, "devops")] {
            let (mut gui, mut win) = open_list(&three());
            let ctx = egui::Context::default();
            settle(&ctx, &gui, &mut win);
            frame(&ctx, &gui, &mut win, vec![key(Key::ArrowDown)]);

            gui.config = only(&gui.config, &["Dev", "devops"]);
            for _ in 0..2 {
                let got = frame(&ctx, &gui, &mut win, tap(Key::Enter));
                assert_eq!(got.outcome, PresetPickerOutcome::Idle);
                assert!(win.preset_picker.is_open());
            }

            // It stays so when the preset comes back.
            gui.config = three();
            let got = frame(&ctx, &gui, &mut win, tap(Key::Enter));
            assert_eq!(got.outcome, PresetPickerOutcome::Idle);

            gui.config = only(&gui.config, &["Dev", "devops"]);
            let mut events = vec![key(moves)];
            events.extend(tap(Key::Enter));
            let got = frame(&ctx, &gui, &mut win, events);
            assert_eq!(got.chosen.as_deref(), Some(expected), "{moves:?}");
        }
    }

    #[test]
    fn typing_after_the_highlighted_preset_is_removed_highlights_a_match() {
        let (mut gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);
        gui.config = only(&gui.config, &["Ops", "devops"]);
        frame(&ctx, &gui, &mut win, Vec::new());

        let got = frame(
            &ctx,
            &gui,
            &mut win,
            vec![egui::Event::Text("dev".to_owned()), key(Key::Enter)],
        );

        assert_eq!(got.chosen.as_deref(), Some("devops"));
    }

    #[test]
    fn emptying_the_filter_keeps_the_highlight_position() {
        let (gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);
        frame(
            &ctx,
            &gui,
            &mut win,
            vec![egui::Event::Text("zzz".to_owned())],
        );

        let backspaces = vec![key(Key::Backspace); 3];
        frame(&ctx, &gui, &mut win, backspaces);
        let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);

        assert_eq!(got.chosen.as_deref(), Some("Dev"));
    }

    /// The middle of the row showing `name` in a list over `config`.
    fn row_position(config: &Config, name: &str) -> egui::Pos2 {
        let (gui, mut win) = open_list(config);
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);
        frame(&ctx, &gui, &mut win, Vec::new())
            .places
            .into_iter()
            .find_map(|(text, place)| (text == name).then(|| place.center()))
            .expect("the row was drawn")
    }

    /// Both configs have three rows, so the window does not move.
    #[test]
    fn a_click_acts_on_the_row_that_was_on_screen() {
        let before = only(&Config::default(), &["Dev", "Ops", "devops"]);
        let after = only(&Config::default(), &["Aaa", "Dev", "Ops"]);
        let pos = row_position(&before, "Ops");
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };

        // The rows change between the press and the release.
        let (mut gui, mut win) = open_list(&before);
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);
        frame(&ctx, &gui, &mut win, vec![egui::Event::PointerMoved(pos)]);
        frame(&ctx, &gui, &mut win, vec![button(true)]);
        gui.config = after.clone();
        let got = frame(&ctx, &gui, &mut win, vec![button(false)]);
        assert!(
            matches!(got.chosen.as_deref(), None | Some("Ops")),
            "between: {:?}",
            got.chosen
        );

        // The rows change before the click reaches the list.
        let (mut gui, mut win) = open_list(&before);
        let ctx = egui::Context::default();
        settle(&ctx, &gui, &mut win);
        frame(&ctx, &gui, &mut win, vec![egui::Event::PointerMoved(pos)]);
        gui.config = after;
        let got = frame(&ctx, &gui, &mut win, vec![button(true), button(false)]);
        assert!(
            matches!(got.chosen.as_deref(), None | Some("Ops")),
            "same frame: {:?}",
            got.chosen
        );
    }

    #[test]
    fn the_list_yields_to_a_menu_or_the_tab_bar_popup() {
        let (gui, mut win) = open_list(&three());
        let ctx = egui::Context::default();

        for (menu, tab_popup) in [
            (MenuDropdown::Open, TabBarPopup::Closed),
            (MenuDropdown::Closed, TabBarPopup::Open),
        ] {
            let got = frame_under(
                &ctx,
                &gui,
                &mut win,
                vec![key(Key::Escape)],
                menu,
                tab_popup,
            );
            assert!(got.escape_left, "{menu:?} {tab_popup:?}");
            assert!(win.preset_picker.is_open());
        }
    }

    fn view_state(win: &mut PerWindowState) -> &mut crate::gui::view_state::ViewState {
        &mut win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the active tab has an active pane")
            .view_state
    }

    #[test]
    fn the_list_yields_to_the_search_bar_and_the_command_history_palette() {
        type Set = fn(&mut PerWindowState, bool);
        let search: Set = |win, open| view_state(win).search_state.is_open = open;
        let palette: Set = |win, open| {
            if open {
                view_state(win).command_history.open();
            } else {
                view_state(win).command_history.close();
            }
        };
        for set in [search, palette] {
            let (gui, mut win) = open_list(&three());
            let ctx = egui::Context::default();
            set(&mut win, true);

            let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);
            assert!(got.enter_left, "Enter was taken");
            assert_eq!(got.chosen, None);
            assert!(win.preset_picker.is_open());

            set(&mut win, false);
            let got = frame(&ctx, &gui, &mut win, tap(Key::Enter));
            assert_eq!(got.chosen.as_deref(), Some("Dev"));
        }
    }

    /// The dialog closes itself on this Escape while it draws; the list, which
    /// was covered when the frame began, must not take the same press.
    #[test]
    fn escape_that_dismisses_the_save_prompt_does_not_also_close_the_list() {
        let (mut gui, mut win) = open_list(&three());
        gui.pending_save_layout = Some(String::new());
        let ctx = egui::Context::default();
        let run = |gui: &mut FreminalGui, win: &mut PerWindowState, events| {
            let output = ctx.run_ui(raw(events), |ui| {
                let cover = gui.preset_picker_cover(win);
                gui.show_save_layout_prompt(ui.ctx(), win);
                gui.show_preset_picker(
                    ui.ctx(),
                    win,
                    cover,
                    MenuDropdown::Closed,
                    TabBarPopup::Closed,
                );
            });
            output.drop_without_applying_deltas();
        };

        run(&mut gui, &mut win, Vec::new());
        run(&mut gui, &mut win, vec![key(Key::Escape)]);

        assert!(
            gui.pending_save_layout.is_none(),
            "Escape closed the prompt"
        );
        assert!(win.preset_picker.is_open(), "the list is still waiting");
    }

    #[test]
    fn a_dialog_opened_mid_frame_hides_the_list_that_frame() {
        let (mut gui, mut win) = open_list(&three());
        assert_eq!(gui.preset_picker_cover(&win), OverlayCover::Clear);
        gui.about_window_open = true;

        let ctx = egui::Context::default();
        let mut chosen = PresetPickerOutcome::Closed;
        let output = ctx.run_ui(raw(vec![key(Key::Enter)]), |ui| {
            chosen = gui.show_preset_picker(
                ui.ctx(),
                &mut win,
                OverlayCover::Clear,
                MenuDropdown::Closed,
                TabBarPopup::Closed,
            );
        });
        output.drop_without_applying_deltas();

        assert_eq!(chosen, PresetPickerOutcome::Idle);
        assert!(win.preset_picker.is_open());
    }

    /// With both lists open one key press acts on one of them only, in the
    /// frame it is pressed and even though the first closes during it.
    #[test]
    fn one_key_press_never_reaches_both_lists() {
        for pressed in [Key::Escape, Key::Enter] {
            let (mut gui, mut win) = open_list(&three());
            win.layout_picker.open();
            let ctx = egui::Context::default();

            let output = ctx.run_ui(raw(vec![key(pressed)]), |ui| {
                let layout_cover = gui.picker_cover(&win);
                let preset_cover = gui.preset_picker_cover(&win);
                gui.show_preset_picker(
                    ui.ctx(),
                    &mut win,
                    preset_cover,
                    MenuDropdown::Closed,
                    TabBarPopup::Closed,
                );
                gui.show_layout_picker(
                    ui.ctx(),
                    &mut win,
                    layout_cover,
                    MenuDropdown::Closed,
                    TabBarPopup::Closed,
                );
            });
            output.drop_without_applying_deltas();

            assert!(!win.preset_picker.is_open(), "{pressed:?}");
            assert!(win.layout_picker.is_open(), "{pressed:?}");
        }
    }

    #[test]
    fn the_open_list_holds_terminal_input_back() {
        let (mut gui, mut win) = open_list(&three());
        assert!(gui.modal_open(&win));

        let ctx = egui::Context::default();
        frame(&ctx, &gui, &mut win, vec![key(Key::Escape)]);
        assert!(!gui.modal_open(&win));

        gui.apply_deferred_action(KeyAction::NewTabWithPreset, &mut win, window_id());
        assert!(gui.modal_open(&win));
    }

    mod switching {
        use crossbeam_channel::Receiver;
        use freminal_common::themes::{DRACULA, NORD};
        use freminal_terminal_emulator::io::InputEvent;
        use freminal_terminal_emulator::snapshot::TerminalSnapshot;

        use super::*;
        use crate::gui::follow_up_frame::FollowUpFrame;
        use crate::gui::pane_preset::test_support::{give_preset, theme_events};
        use crate::gui::panes::{Pane, PaneIdGenerator, PaneLife, SplitDirection};
        use crate::gui::test_support::pane_with_input_rx;
        use crate::gui::window::ThemeResend;

        /// "amber" and "plain" set no theme; "dim" sets both and the bell.
        fn config() -> Config {
            with_presets(
                Config::default(),
                &[
                    ("amber", looks(None, None, None)),
                    (
                        "dim",
                        looks(Some("dracula"), Some("dracula"), Some(BellMode::None)),
                    ),
                    ("plain", looks(None, None, None)),
                ],
            )
        }

        /// One window with a tab split in two and a second tab. The first
        /// pane has focus.
        struct Fixture {
            gui: FreminalGui,
            win: PerWindowState,
            focused: PaneId,
            beside: PaneId,
            focused_rx: Receiver<InputEvent>,
            beside_rx: Receiver<InputEvent>,
            other_tab_rx: Receiver<InputEvent>,
        }

        fn fixture(config: &Config) -> Fixture {
            let (mut gui, panes) = gui_with_windows(config, &[2]);
            let _ = gui.welcome.dismiss();
            let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
            let mut panes = panes.into_iter().next().expect("one window").into_iter();
            let (focused, focused_rx) = panes.next().expect("the first tab's pane");
            let (_, other_tab_rx) = panes.next().expect("the second tab's pane");
            let beside = PaneIdGenerator::new(100).next_id();
            let (pane, beside_rx) = pane_with_input_rx(beside, TerminalSnapshot::empty());
            win.tabs.switch_to(0).expect("the first tab exists");
            let tab = win.tabs.active_tab_mut();
            tab.pane_tree
                .split_with_id(focused, SplitDirection::Horizontal, pane)
                .expect("the split succeeds");
            tab.active_pane = focused;
            Fixture {
                gui,
                win,
                focused,
                beside,
                focused_rx,
                beside_rx,
                other_tab_rx,
            }
        }

        fn pane(win: &PerWindowState, id: PaneId) -> &Pane {
            win.tabs
                .iter()
                .find_map(|tab| tab.pane_tree.find(id))
                .expect("the pane exists")
        }

        /// Give the focused pane the preset `name` without sending anything.
        fn have(fx: &mut Fixture, name: &str) {
            let preset = PanePreset::named(name, &fx.gui.config);
            fx.win
                .tabs
                .active_tab_mut()
                .pane_tree
                .find_mut(fx.focused)
                .expect("the focused pane")
                .preset = preset;
        }

        fn open_switch(fx: &mut Fixture) {
            fx.gui
                .apply_deferred_action(KeyAction::SwitchPreset, &mut fx.win, window_id());
        }

        /// Type `filter` into the open list, press Enter and do what was
        /// chosen, as `update()` does.
        fn choose(fx: &mut Fixture, filter: &str) {
            let ctx = egui::Context::default();
            settle(&ctx, &fx.gui, &mut fx.win);
            let mut events = Vec::new();
            if !filter.is_empty() {
                events.push(egui::Event::Text(filter.to_owned()));
            }
            events.push(key(Key::Enter));
            let got = frame(&ctx, &fx.gui, &mut fx.win, events);
            assert!(!fx.win.preset_picker.is_open(), "Enter chose a row");
            fx.gui.apply_preset_choice(&mut fx.win, got.outcome);
        }

        fn global(fx: &Fixture) -> std::borrow::Cow<'static, str> {
            fx.win.effective_theme(&fx.gui.config).palette.name.clone()
        }

        fn open_texts(fx: &mut Fixture) -> Vec<String> {
            settle(&egui::Context::default(), &fx.gui, &mut fx.win)
        }

        fn has(texts: &[String], wanted: &str) -> bool {
            texts.iter().any(|text| text == wanted)
        }

        #[test]
        fn the_list_opens_in_the_dispatching_window_with_the_panes_row_highlighted() {
            let config = config();
            let (mut gui, panes) = gui_with_windows(&config, &[1, 1]);
            let _ = gui.welcome.dismiss();
            give_preset(&mut gui, window_id(), panes[0][0].0, "dim");
            let mut win = gui.windows.remove(&window_id()).expect("window 1");

            gui.apply_deferred_action(KeyAction::SwitchPreset, &mut win, window_id());

            assert_eq!(win.follow_up.take(), FollowUpFrame::Needed);
            assert!(!gui.windows[&WindowId::for_test(2)].preset_picker.is_open());
            let ctx = egui::Context::default();
            settle(&ctx, &gui, &mut win);
            let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);
            assert_eq!(
                got.outcome,
                PresetPickerOutcome::Switch {
                    pane: panes[0][0].0,
                    to: PresetSelection::Named("dim".to_owned()),
                }
            );
        }

        #[test]
        fn a_pane_without_a_preset_is_marked_so_and_the_first_preset_is_highlighted() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);

            let texts = open_texts(&mut fx);
            assert!(
                has(&texts, "current · the global theme, bell and ligatures"),
                "{texts:?}"
            );
            let got = frame(
                &egui::Context::default(),
                &fx.gui,
                &mut fx.win,
                vec![key(Key::Enter)],
            );
            assert_eq!(
                got.outcome,
                PresetPickerOutcome::Switch {
                    pane: fx.focused,
                    to: PresetSelection::Named("amber".to_owned()),
                }
            );
        }

        /// Give the open list the events of each of `frames` in turn, and
        /// return what the last of them decided.
        fn decided_by(fx: &mut Fixture, frames: Vec<Vec<egui::Event>>) -> PresetPickerOutcome {
            let ctx = egui::Context::default();
            settle(&ctx, &fx.gui, &mut fx.win);
            let mut outcome = PresetPickerOutcome::Idle;
            for events in frames {
                outcome = frame(&ctx, &fx.gui, &mut fx.win, events).outcome;
            }
            outcome
        }

        fn to_named(fx: &Fixture, name: &str) -> PresetPickerOutcome {
            PresetPickerOutcome::Switch {
                pane: fx.focused,
                to: PresetSelection::Named(name.to_owned()),
            }
        }

        #[test]
        fn no_preset_is_one_up_from_where_the_switch_list_opens() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);

            let got = decided_by(&mut fx, vec![vec![key(Key::ArrowUp), key(Key::Enter)]]);

            assert_eq!(
                got,
                PresetPickerOutcome::Switch {
                    pane: fx.focused,
                    to: PresetSelection::NoPreset,
                }
            );
        }

        /// Settings calls a new preset "preset", which "No preset" contains.
        #[test]
        fn a_filter_both_match_lands_on_the_preset_and_not_on_no_preset() {
            let presets = [
                ("preset", looks(None, None, None)),
                ("work", looks(None, None, None)),
            ];
            let mut fx = fixture(&with_presets(Config::default(), &presets));
            open_switch(&mut fx);

            choose(&mut fx, "pre");

            assert_eq!(pane(&fx.win, fx.focused).preset.name(), Some("preset"));
        }

        #[test]
        fn clearing_the_filter_lands_on_the_first_preset() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);

            let got = decided_by(
                &mut fx,
                vec![
                    vec![egui::Event::Text("p".to_owned())],
                    vec![key(Key::Backspace)],
                    vec![key(Key::Enter)],
                ],
            );

            assert_eq!(got, to_named(&fx, "amber"));
        }

        #[test]
        fn a_preset_added_before_the_list_is_drawn_can_be_the_first() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);
            fx.gui.config = only(&fx.gui.config, &["aaa", "amber"]);

            let got = decided_by(&mut fx, vec![vec![key(Key::Enter)]]);

            assert_eq!(got, to_named(&fx, "aaa"));
        }

        /// A reload can bring several, and the filter may leave "No preset" out.
        #[test]
        fn the_first_of_several_presets_that_arrive_is_highlighted() {
            for (typed, arriving, first) in [
                ("", ["a", "b"], "a"),
                ("dim", ["dim a", "dim b"], "dim a"),
                ("pre", ["my preset", "preset"], "my preset"),
            ] {
                let mut fx = fixture(&Config::default());
                open_switch(&mut fx);
                decided_by(&mut fx, vec![vec![egui::Event::Text(typed.to_owned())]]);
                fx.gui.config = only(&fx.gui.config, &arriving);

                let got = decided_by(&mut fx, vec![vec![key(Key::Enter)]]);

                assert_eq!(got, to_named(&fx, first), "{typed:?}");
            }
        }

        /// The list says there are none and how to add one, and stays open
        /// while the user does.
        #[test]
        fn the_first_preset_ever_added_is_highlighted_when_it_arrives() {
            for typed in ["", "pre"] {
                let mut fx = fixture(&Config::default());
                open_switch(&mut fx);
                decided_by(&mut fx, vec![vec![egui::Event::Text(typed.to_owned())]]);
                fx.gui.config = only(&fx.gui.config, &["preset"]);

                let got = decided_by(&mut fx, vec![vec![key(Key::Enter)]]);

                assert_eq!(got, to_named(&fx, "preset"), "{typed:?}");
            }
        }

        #[test]
        fn the_panes_preset_is_marked_in_words_and_scrolled_into_view() {
            let presets: Vec<(String, Preset)> = (0..40)
                .map(|i| (format!("p{i:02}"), looks(None, None, None)))
                .collect();
            let presets: Vec<(&str, Preset)> = presets
                .iter()
                .map(|(name, preset)| (name.as_str(), preset.clone()))
                .collect();
            let mut fx = fixture(&with_presets(Config::default(), &presets));
            have(&mut fx, "p35");
            open_switch(&mut fx);

            // The scroll is animated, so it takes a number of frames.
            let ctx = egui::Context::default();
            let mut texts = Vec::new();
            for _ in 0..40 {
                texts = frame(&ctx, &fx.gui, &mut fx.win, Vec::new()).texts;
            }

            assert!(has(&texts, "p35"), "{texts:?}");
            assert!(has(&texts, "current"), "{texts:?}");
        }

        #[test]
        fn typing_a_filter_highlights_its_first_match() {
            let config = with_presets(
                Config::default(),
                &[
                    ("a1", looks(None, None, None)),
                    ("a2", looks(None, None, None)),
                    ("a3", looks(None, None, None)),
                ],
            );
            let mut fx = fixture(&config);
            have(&mut fx, "a3");
            open_switch(&mut fx);

            choose(&mut fx, "a");

            assert_eq!(pane(&fx.win, fx.focused).preset.name(), Some("a1"));
        }

        #[test]
        fn switching_changes_the_focused_panes_theme_and_bell_and_nothing_else() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);
            // Opening asked for a frame of its own.
            let _ = fx.win.follow_up.take();

            choose(&mut fx, "dim");

            let chosen = pane(&fx.win, fx.focused);
            assert_eq!(chosen.preset.name(), Some("dim"));
            assert_eq!(chosen.preset.bell_mode(BellMode::Both), BellMode::None);
            let neighbour = pane(&fx.win, fx.beside);
            assert_eq!(neighbour.preset.name(), None);
            assert_eq!(neighbour.preset.bell_mode(BellMode::Both), BellMode::Both);
            // No key, no resize, no colour-scheme report: only the theme.
            let sent: Vec<InputEvent> = fx.focused_rx.try_iter().collect();
            assert!(
                matches!(sent.as_slice(), [InputEvent::ThemeChange(p)] if p.name == DRACULA.name),
                "{} events",
                sent.len()
            );
            assert_eq!(fx.beside_rx.try_iter().count(), 0);
            assert_eq!(fx.other_tab_rx.try_iter().count(), 0);
            assert_eq!(fx.win.tabs.tab_count(), 2);
            assert_eq!(
                fx.win.tabs.active_tab().pane_tree.pane_count().ok(),
                Some(2)
            );
            assert_eq!(fx.win.follow_up.take(), FollowUpFrame::Needed);
        }

        #[test]
        fn the_no_preset_row_gives_back_the_global_theme_and_bell() {
            let mut fx = fixture(&config());
            have(&mut fx, "dim");
            open_switch(&mut fx);

            choose(&mut fx, "no preset");

            let pane = pane(&fx.win, fx.focused);
            assert_eq!(pane.preset.name(), None);
            assert_eq!(pane.preset.bell_mode(BellMode::Both), BellMode::Both);
            assert_eq!(
                theme_events(&fx.focused_rx),
                [format!("theme {}", global(&fx))]
            );
        }

        #[test]
        fn a_preset_called_no_preset_is_not_the_row_that_takes_one_away() {
            let config = with_presets(
                Config::default(),
                &[(
                    NO_PRESET_LABEL,
                    looks(Some("dracula"), Some("dracula"), None),
                )],
            );
            for (ups, name, theme) in [(1, None, None), (0, Some(NO_PRESET_LABEL), Some(()))] {
                let mut fx = fixture(&config);
                open_switch(&mut fx);
                let ctx = egui::Context::default();
                settle(&ctx, &fx.gui, &mut fx.win);
                let mut events = vec![key(Key::ArrowUp); ups];
                events.push(key(Key::Enter));

                let got = frame(&ctx, &fx.gui, &mut fx.win, events);
                fx.gui.apply_preset_choice(&mut fx.win, got.outcome);

                assert_eq!(pane(&fx.win, fx.focused).preset.name(), name);
                let expected = theme.map_or_else(|| global(&fx), |()| DRACULA.name.clone());
                assert_eq!(theme_events(&fx.focused_rx), [format!("theme {expected}")]);
            }
        }

        #[test]
        fn a_preset_with_only_the_other_schemes_theme_shows_the_global_one() {
            let mut fx = fixture(&config());
            let scheme = fx.win.effective_theme(&fx.gui.config).color_scheme;
            let other = match scheme {
                freminal_common::buffer_states::modes::theme::ColorScheme::Dark => {
                    looks(None, Some("dracula"), None)
                }
                freminal_common::buffer_states::modes::theme::ColorScheme::Light => {
                    looks(Some("dracula"), None, None)
                }
            };
            fx.gui.config = with_presets(fx.gui.config.clone(), &[("other", other)]);
            open_switch(&mut fx);

            choose(&mut fx, "other");

            assert_eq!(
                theme_events(&fx.focused_rx),
                [format!("theme {}", global(&fx))]
            );
        }

        #[test]
        fn a_preset_that_is_no_longer_configured_is_shown_and_kept() {
            let mut fx = fixture(&config());
            have(&mut fx, "gone");
            open_switch(&mut fx);

            let texts = open_texts(&mut fx);
            assert!(has(&texts, "gone"), "{texts:?}");
            assert!(has(&texts, "current · no longer configured"), "{texts:?}");
            assert!(
                has(&texts, "the global theme, bell and ligatures"),
                "not marked: {texts:?}"
            );

            // It is the row highlighted, so Enter keeps the name.
            choose(&mut fx, "");
            assert_eq!(pane(&fx.win, fx.focused).preset.name(), Some("gone"));
        }

        #[test]
        fn a_preset_added_while_switching_does_not_move_the_highlight() {
            let mut fx = fixture(&config());
            have(&mut fx, "dim");
            open_switch(&mut fx);
            // Added before the list was ever drawn.
            fx.gui.config = only(&fx.gui.config, &["aaa", "amber", "dim", "plain"]);
            let ctx = egui::Context::default();
            settle(&ctx, &fx.gui, &mut fx.win);

            let got = frame(&ctx, &fx.gui, &mut fx.win, vec![key(Key::Enter)]);

            assert_eq!(
                got.outcome,
                PresetPickerOutcome::Switch {
                    pane: fx.focused,
                    to: PresetSelection::Named("dim".to_owned()),
                }
            );
        }

        #[test]
        fn removing_the_highlighted_preset_does_not_switch_to_a_neighbour() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);
            let ctx = egui::Context::default();
            settle(&ctx, &fx.gui, &mut fx.win);

            // "amber" is highlighted.
            fx.gui.config = only(&fx.gui.config, &["dim", "plain"]);
            let got = frame(&ctx, &fx.gui, &mut fx.win, vec![key(Key::Enter)]);

            assert_eq!(got.outcome, PresetPickerOutcome::Idle);
            assert!(fx.win.preset_picker.is_open());
        }

        /// A preset removed between the list reporting it and the report being
        /// acted on.
        #[test]
        fn switching_to_a_preset_that_is_gone_says_so() {
            let mut fx = fixture(&config());
            let choice = PresetPickerOutcome::Switch {
                pane: fx.focused,
                to: PresetSelection::Named("gone".to_owned()),
            };

            fx.gui.apply_preset_choice(&mut fx.win, choice.clone());

            assert_eq!(pane(&fx.win, fx.focused).preset.name(), Some("gone"));
            {
                let toasts = fx.gui.toasts.borrow();
                assert_eq!(
                    toasts.last_text(),
                    Some((
                        "Pane switched without its preset",
                        Some("Preset 'gone' is not configured.")
                    ))
                );
            }

            // Choosing the name the pane already has changes nothing.
            fx.gui.apply_preset_choice(&mut fx.win, choice);
            assert_eq!(fx.gui.toasts.borrow().len(), 1);
        }

        #[test]
        fn a_previewed_theme_stays_on_a_pane_whose_preset_sets_none() {
            for (filter, from, expected) in [
                ("plain", "dim", NORD.name),
                ("no preset", "dim", NORD.name),
                ("dim", "plain", DRACULA.name),
            ] {
                let mut fx = fixture(&config());
                have(&mut fx, from);
                fx.gui.preview_theme = Some((&NORD).into());
                open_switch(&mut fx);

                choose(&mut fx, filter);

                assert_eq!(
                    theme_events(&fx.focused_rx),
                    [format!("theme {expected}")],
                    "{filter}"
                );
            }
        }

        #[test]
        fn the_list_closes_when_its_pane_does_and_a_late_choice_does_nothing() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);
            let ctx = egui::Context::default();
            settle(&ctx, &fx.gui, &mut fx.win);
            let tab = fx.win.tabs.active_tab_mut();
            tab.pane_tree.close(fx.focused).expect("the pane closes");
            tab.active_pane = fx.beside;

            let got = frame(&ctx, &fx.gui, &mut fx.win, vec![key(Key::Enter)]);

            assert_eq!(got.outcome, PresetPickerOutcome::Closed);
            assert!(!fx.win.preset_picker.is_open());
            fx.gui.apply_preset_choice(
                &mut fx.win,
                PresetPickerOutcome::Switch {
                    pane: fx.focused,
                    to: PresetSelection::Named("dim".to_owned()),
                },
            );
            assert_eq!(pane(&fx.win, fx.beside).preset.name(), None);
            assert_eq!(fx.beside_rx.try_iter().count(), 0);
        }

        #[test]
        fn the_pane_that_had_focus_when_the_list_opened_is_the_one_switched() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);
            fx.win.tabs.active_tab_mut().active_pane = fx.beside;

            choose(&mut fx, "dim");

            assert_eq!(pane(&fx.win, fx.focused).preset.name(), Some("dim"));
            assert_eq!(pane(&fx.win, fx.beside).preset.name(), None);
            assert_eq!(fx.beside_rx.try_iter().count(), 0);
        }

        #[test]
        fn a_reload_after_the_switch_keeps_the_preset() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);
            choose(&mut fx, "dim");
            let edited = with_presets(
                Config::default(),
                &[("dim", looks(None, None, Some(BellMode::Audio)))],
            );

            // What a reload does for the panes of a window.
            fx.win
                .commit_presets_and_theme(&edited, &fx.gui.config, ThemeResend::ChangedPanes);

            let pane = pane(&fx.win, fx.focused);
            assert_eq!(pane.preset.name(), Some("dim"));
            assert_eq!(pane.preset.bell_mode(BellMode::Both), BellMode::Audio);
        }

        #[test]
        fn a_held_pane_is_switched_and_stays_open() {
            let mut fx = fixture(&config());
            pane_mut_of(&mut fx.win, fx.focused).life = PaneLife::Held;
            open_switch(&mut fx);

            choose(&mut fx, "dim");

            let held = pane(&fx.win, fx.focused);
            assert_eq!(held.life, PaneLife::Held);
            assert_eq!(held.preset.name(), Some("dim"));
            assert_eq!(
                theme_events(&fx.focused_rx),
                [format!("theme {}", DRACULA.name)]
            );
            assert_eq!(fx.focused_rx.try_iter().count(), 0, "no input");
        }

        fn pane_mut_of(win: &mut PerWindowState, id: PaneId) -> &mut Pane {
            win.tabs
                .iter_mut()
                .find_map(|tab| tab.pane_tree.find_mut(id))
                .expect("the pane exists")
        }

        #[test]
        fn opening_one_purpose_replaces_the_other() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);
            fx.gui
                .apply_deferred_action(KeyAction::NewTabWithPreset, &mut fx.win, window_id());
            let texts = open_texts(&mut fx);
            assert!(has(&texts, "New Tab with Preset"), "{texts:?}");
            assert!(!has(&texts, "Switch Preset"), "{texts:?}");
            assert!(!has(&texts, NO_PRESET_LABEL), "{texts:?}");

            open_switch(&mut fx);
            let texts = open_texts(&mut fx);
            assert!(has(&texts, "Switch Preset"), "{texts:?}");
            assert!(!has(&texts, "New Tab with Preset"), "{texts:?}");
        }

        #[test]
        fn escape_changes_nothing() {
            let mut fx = fixture(&config());
            have(&mut fx, "dim");
            open_switch(&mut fx);

            let got = frame(
                &egui::Context::default(),
                &fx.gui,
                &mut fx.win,
                vec![key(Key::Escape)],
            );
            fx.gui.apply_preset_choice(&mut fx.win, got.outcome);

            assert!(!fx.win.preset_picker.is_open());
            assert_eq!(pane(&fx.win, fx.focused).preset.name(), Some("dim"));
            assert_eq!(fx.focused_rx.try_iter().count(), 0);
        }

        #[test]
        fn only_the_switch_list_says_what_changes() {
            let mut fx = fixture(&config());
            open_switch(&mut fx);
            let texts = open_texts(&mut fx);
            assert!(has(&texts, SWITCH_NOTE), "{texts:?}");
            assert!(
                texts
                    .iter()
                    .any(|text| text.starts_with("Theme, bell and ligatures change now")),
                "{texts:?}"
            );
            assert!(!has(&texts, NO_PRESETS_HINT), "{texts:?}");

            fx.gui
                .apply_deferred_action(KeyAction::NewTabWithPreset, &mut fx.win, window_id());
            let texts = open_texts(&mut fx);
            assert!(!has(&texts, SWITCH_NOTE), "{texts:?}");
        }

        #[test]
        fn without_presets_a_pane_that_has_a_name_can_still_drop_it() {
            let mut fx = fixture(&Config::default());
            open_switch(&mut fx);
            let texts = open_texts(&mut fx);
            assert!(has(&texts, NO_PRESETS_HINT), "{texts:?}");
            assert!(!has(&texts, NO_PRESET_LABEL), "{texts:?}");

            have(&mut fx, "gone");
            open_switch(&mut fx);
            let texts = open_texts(&mut fx);
            assert!(has(&texts, NO_PRESETS_HINT), "{texts:?}");
            assert!(has(&texts, NO_PRESET_LABEL), "{texts:?}");

            choose(&mut fx, "no preset");
            assert_eq!(pane(&fx.win, fx.focused).preset.name(), None);
        }

        #[cfg(unix)]
        #[test]
        fn a_split_made_afterwards_takes_the_new_preset() {
            use clap::Parser as _;
            use freminal_common::args::Args;

            let (_shell_dir, shell) = crate::gui::pane_preset::test_support::private_shell();
            let config = with_presets(
                Config::default(),
                &[(
                    "work",
                    Preset {
                        shell: Some(shell.clone()),
                        dark_theme: Some("dracula".to_owned()),
                        light_theme: Some("dracula".to_owned()),
                        ..Preset::default()
                    },
                )],
            );
            let mut fx = fixture(&config);
            fx.gui.args = Args::parse_from(["freminal", "--shell", "/bin/sh"]);
            open_switch(&mut fx);
            choose(&mut fx, "work");

            fx.gui
                .spawn_split_pane(&mut fx.win, SplitDirection::Vertical);

            let new = fx.win.tabs.active_tab().active_pane;
            assert_ne!(new, fx.focused);
            let new = pane(&fx.win, new);
            assert_eq!(new.preset.name(), Some("work"));
            assert_eq!(
                new.shell_program.as_deref(),
                Some(std::path::Path::new(&shell))
            );
        }
    }

    #[cfg(unix)]
    mod spawning {
        use std::sync::Arc;

        use clap::Parser as _;
        use freminal_common::args::Args;

        use super::*;
        use crate::gui::follow_up_frame::FollowUpFrame;
        use crate::gui::pane_preset::test_support::{ask_shell, private_shell};
        use crate::gui::panes::Pane;

        /// An app whose focused pane is in `cwd`, with one preset "work" that
        /// starts `shell`, types `command` and sets variables and `TERM`.
        fn app(shell: &str, command: &str, cwd: &str) -> (FreminalGui, PerWindowState) {
            let config = with_presets(
                Config::default(),
                &[(
                    "work",
                    Preset {
                        dark_theme: Some("dracula".to_owned()),
                        light_theme: Some("solarized-light".to_owned()),
                        shell: Some(shell.to_owned()),
                        command: Some(command.to_owned()),
                        env: PresetEnv::new(BTreeMap::from([
                            ("PRESET_VAR".to_owned(), "from-the-preset".to_owned()),
                            ("TERM".to_owned(), "xterm-preset".to_owned()),
                        ])),
                        ..Preset::default()
                    },
                )],
            );
            let (mut gui, win) = open_list(&config);
            gui.args = Args::parse_from(["freminal", "--shell", "/bin/sh"]);
            let pane = win.tabs.active_tab().active_pane().expect("an active pane");
            let mut snapshot = (**pane.arc_swap.load()).clone();
            snapshot.cwd = Some(cwd.to_owned());
            pane.arc_swap.store(Arc::new(snapshot));
            (gui, win)
        }

        fn focused(win: &PerWindowState) -> &Pane {
            win.tabs
                .active_tab()
                .active_pane()
                .expect("the new pane has focus")
        }

        #[test]
        fn the_chosen_tab_is_the_presets_and_its_command_is_typed_once() {
            let (_shell_dir, shell) = private_shell();
            let work = tempfile::tempdir().expect("tempdir");
            let log = work.path().join("ran");
            let cwd = work.path().to_str().expect("a UTF-8 path");
            let command = format!("pwd -P >> '{}'", log.display());
            let (gui, mut win) = app(&shell, &command, cwd);
            let ctx = egui::Context::default();

            let chosen = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)])
                .chosen
                .expect("the preset was chosen");
            gui.open_preset_tab(&mut win, &chosen);

            assert_eq!(win.tabs.tab_count(), 2);
            assert_eq!(win.tabs.active_index(), 1, "after the last tab, in view");
            assert_eq!(win.follow_up.take(), FollowUpFrame::Needed);
            let pane = focused(&win);
            assert_eq!(pane.preset.name(), Some("work"));
            assert_eq!(
                pane.shell_program.as_deref(),
                Some(std::path::Path::new(&shell)),
                "the preset's shell beats --shell"
            );
            assert_eq!(
                ask_shell(&pane.input_tx, &["PRESET_VAR"]),
                "TERM=xterm-preset|PRESET_VAR=from-the-preset"
            );
            // Everything typed before the question has run by now.
            let ran = std::fs::read_to_string(&log).expect("the command ran");
            let expected = std::fs::canonicalize(work.path()).expect("canonical");
            assert_eq!(
                ran,
                format!("{}\n", expected.display()),
                "once, in the focused pane's directory"
            );

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let snap = pane.arc_swap.load();
                if snap.term_width > 0 {
                    assert_eq!(snap.theme.name, "Dracula");
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "no snapshot");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        #[test]
        fn a_plain_new_tab_has_no_preset() {
            let (_shell_dir, shell) = private_shell();
            let work = tempfile::tempdir().expect("tempdir");
            let marker = work.path().join("ran");
            let command = format!("touch '{}'", marker.display());
            let (gui, mut win) = app(&shell, &command, "/");

            gui.spawn_new_tab(&mut win);

            let pane = focused(&win);
            assert_eq!(pane.preset.name(), None);
            assert_eq!(
                pane.shell_program.as_deref(),
                Some(std::path::Path::new("/bin/sh"))
            );
            assert_eq!(
                ask_shell(&pane.input_tx, &["PRESET_VAR"])
                    .split_once('|')
                    .map(|p| p.1),
                Some("PRESET_VAR=")
            );
            assert!(!marker.exists(), "no preset command");
        }

        #[test]
        fn a_preset_that_is_gone_when_its_tab_opens_is_reported() {
            let (_shell_dir, shell) = private_shell();
            let (gui, mut win) = app(&shell, "true", "/");

            gui.open_preset_tab(&mut win, "gone");

            assert_eq!(win.tabs.tab_count(), 2, "the tab opens, without it");
            assert_eq!(focused(&win).preset.name(), Some("gone"));
            assert_eq!(
                gui.toasts.borrow().last_text(),
                Some((
                    "New tab opened without its preset",
                    Some("Preset 'gone' is not configured.")
                ))
            );
        }

        #[test]
        fn a_preset_whose_shell_cannot_start_reports_it_and_opens_nothing() {
            let (gui, mut win) = app("/nonexistent/freminal-test-shell", "true", "/");

            gui.open_preset_tab(&mut win, "work");

            assert_eq!(win.tabs.tab_count(), 1);
            assert_eq!(gui.toasts.borrow().len(), 1, "one error toast");
        }
    }

    /// The texts a frame of the list painted where they can be seen.
    fn texts_in_view(
        ctx: &egui::Context,
        picker: &mut PresetPicker,
        presets: &PresetsConfig,
        events: Vec<egui::Event>,
    ) -> Vec<String> {
        let output = ctx.run_ui(raw(events), |ui| {
            picker.show(ui.ctx(), ChromeShape::Soft, presets, None);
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

    /// Open a long list with `open`, go to its last row with `ups` presses of
    /// Up, close it and open it again. The first preset, highlighted both
    /// times, must be in view, and Enter must then decide `chosen`. Returns the
    /// texts in view each time.
    fn assert_reopens_at_its_highlight(
        ups: usize,
        chosen: &PresetPickerOutcome,
        open: impl Fn(&mut PresetPicker, &PresetsConfig),
    ) -> (Vec<String>, Vec<String>) {
        let names: Vec<String> = (0..60).map(|i| format!("preset-{i:03}")).collect();
        let entries: Vec<_> = names
            .iter()
            .map(|name| (name.as_str(), looks(None, None, None)))
            .collect();
        let presets = with_presets(Config::default(), &entries).presets;
        let ctx = egui::Context::default();
        let mut picker = PresetPicker::default();
        let settled = |picker: &mut PresetPicker| {
            for _ in 0..30 {
                texts_in_view(&ctx, picker, &presets, Vec::new());
            }
            texts_in_view(&ctx, picker, &presets, Vec::new())
        };

        open(&mut picker, &presets);
        let first = settled(&mut picker);
        texts_in_view(&ctx, &mut picker, &presets, vec![key(Key::ArrowUp); ups]);
        let scrolled = settled(&mut picker);
        assert!(
            scrolled.contains(&"preset-059".to_owned())
                && !scrolled.contains(&"preset-000".to_owned()),
            "setup: the list is scrolled to its end: {scrolled:?}"
        );

        picker.close();
        open(&mut picker, &presets);
        let again = settled(&mut picker);

        assert!(first.contains(&"preset-000".to_owned()), "{first:?}");
        assert!(again.contains(&"preset-000".to_owned()), "{again:?}");
        let mut decided = PresetPickerOutcome::Idle;
        ctx.run_ui(raw(vec![key(Key::Enter)]), |ui| {
            decided = picker.show(ui.ctx(), ChromeShape::Soft, &presets, None);
        })
        .drop_without_applying_deltas();
        assert_eq!(&decided, chosen, "the row in view is the one highlighted");
        (first, again)
    }

    /// One thing that happens to an open list.
    #[derive(Debug, Clone, Copy)]
    enum Change {
        /// The filter text is replaced by this.
        Filter(&'static str),
        /// A reload leaves these presets.
        Presets(&'static [&'static str]),
    }

    /// Which row the switch list should highlight.
    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Highlight {
        /// The first preset that matches, or "No preset" if only that does.
        First,
        /// This preset, wherever it is.
        On(String),
        /// Nothing, since the preset it was on is gone.
        Lost,
    }

    /// The names the switch list shows for `filter`, without "No preset", for a
    /// pane whose preset is `current`.
    fn names_shown(presets: &[&str], current: Option<&str>, filter: &str) -> Vec<String> {
        let gone = current.filter(|name| !presets.contains(name));
        gone.iter()
            .chain(presets)
            .filter(|name| name.contains(filter))
            .map(|name| (*name).to_owned())
            .collect()
    }

    /// Every way up to three changes can follow each other, with a frame drawn
    /// after each, then Enter.
    #[test]
    fn whatever_changes_while_it_is_open_enter_in_the_switch_list_takes_the_expected_row() {
        const CHANGES: [Change; 8] = [
            Change::Filter(""),
            Change::Filter("pre"),
            Change::Filter("dim"),
            Change::Presets(&[]),
            Change::Presets(&["work"]),
            Change::Presets(&["preset", "work"]),
            Change::Presets(&["dim a", "dim b"]),
            Change::Presets(&["a preset", "dim a", "preset"]),
        ];
        let (_gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let pane = panes[0][0].0;
        let ctx = egui::Context::default();
        let draw = |picker: &mut PresetPicker, names: &[&str], current, events| {
            let presets = only(&Config::default(), names).presets;
            let mut decided = PresetPickerOutcome::Idle;
            ctx.run_ui(raw(events), |ui| {
                decided = picker.show(ui.ctx(), ChromeShape::Soft, &presets, current);
            })
            .drop_without_applying_deltas();
            decided
        };

        let mut sequences: Vec<Vec<Change>> = vec![Vec::new()];
        let mut longest = sequences.clone();
        for _ in 0..3 {
            longest = longest
                .iter()
                .flat_map(|sequence| CHANGES.map(|change| [&sequence[..], &[change]].concat()))
                .collect();
            sequences.extend(longest.iter().cloned());
        }

        for current in [None, Some("work")] {
            for sequence in &sequences {
                let mut picker = PresetPicker::default();
                let (mut presets, mut filter): (&[&str], &str) = (&[], "");
                picker.open_switch(pane, &only(&Config::default(), presets).presets, current);
                for _ in 0..2 {
                    draw(&mut picker, presets, current, Vec::new());
                }
                let mut expected =
                    current.map_or(Highlight::First, |name| Highlight::On(name.to_owned()));

                for change in sequence {
                    let mut events = Vec::new();
                    match *change {
                        Change::Filter(text) if text == filter => {}
                        Change::Filter(text) => {
                            filter = text;
                            expected = Highlight::First;
                            events = vec![egui::Event::Key {
                                key: Key::A,
                                physical_key: None,
                                pressed: true,
                                repeat: false,
                                modifiers: Modifiers::COMMAND,
                            }];
                            events.push(if text.is_empty() {
                                key(Key::Backspace)
                            } else {
                                egui::Event::Text(text.to_owned())
                            });
                        }
                        Change::Presets(names) => presets = names,
                    }
                    draw(&mut picker, presets, current, events);

                    let shown = names_shown(presets, current, filter);
                    expected = match expected {
                        Highlight::First => shown
                            .first()
                            .cloned()
                            .map_or(Highlight::First, Highlight::On),
                        Highlight::On(name) if !shown.contains(&name) => Highlight::Lost,
                        held => held,
                    };
                }

                // With no presets at all, the list for a pane without one has
                // no rows.
                let no_preset_shown = (!presets.is_empty() || current.is_some())
                    && NO_PRESET_LABEL.to_lowercase().contains(filter);
                let to = match &expected {
                    Highlight::On(name) => Some(PresetSelection::Named(name.clone())),
                    Highlight::First if no_preset_shown => Some(PresetSelection::NoPreset),
                    Highlight::First | Highlight::Lost => None,
                };
                let wanted = to.map_or(PresetPickerOutcome::Idle, |to| {
                    PresetPickerOutcome::Switch { pane, to }
                });
                let got = draw(&mut picker, presets, current, tap(Key::Enter));
                assert_eq!(got, wanted, "pane's preset {current:?}, {sequence:?}");
            }
        }
    }

    /// The user can have gone to "No preset", and a preset that arrives must
    /// not take the highlight from them.
    #[test]
    fn a_highlight_moved_to_no_preset_by_key_stays_there_when_a_preset_arrives() {
        let (_gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let pane = panes[0][0].0;
        let ctx = egui::Context::default();
        let config = |names: &[&str]| only(&Config::default(), names).presets;
        let typed = egui::Event::Text("pre".to_owned());
        for moved in [
            vec![vec![key(Key::ArrowUp)]],
            vec![vec![typed.clone()], vec![key(Key::ArrowUp)]],
            // Before any row has been highlighted for this filter.
            vec![vec![typed, key(Key::ArrowUp)]],
        ] {
            let mut picker = PresetPicker::default();
            picker.open_switch(pane, &config(&["preset"]), None);
            for events in [vec![vec![], vec![]], moved.clone()].concat() {
                texts_in_view(&ctx, &mut picker, &config(&["preset"]), events);
            }

            let mut decided = PresetPickerOutcome::Idle;
            for events in [vec![], tap(Key::Enter)] {
                ctx.run_ui(raw(events), |ui| {
                    decided = picker.show(
                        ui.ctx(),
                        ChromeShape::Soft,
                        &config(&["a preset", "preset"]),
                        None,
                    );
                })
                .drop_without_applying_deltas();
            }

            let to = PresetSelection::NoPreset;
            let wanted = PresetPickerOutcome::Switch { pane, to };
            assert_eq!(decided, wanted, "{moved:?}");
        }
    }

    /// egui keeps the place a list was scrolled to while it has no rows.
    #[test]
    fn the_row_highlighted_when_presets_arrive_is_in_view() {
        let (_gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let pane = panes[0][0].0;
        let config = |prefix: &str| {
            let names: Vec<String> = (0..60).map(|i| format!("{prefix}-{i:03}")).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            only(&Config::default(), &names).presets
        };
        let (before, after) = (config("old"), config("x"));
        for purpose in [PickerPurpose::NewTab, PickerPurpose::Switch(pane)] {
            let ctx = egui::Context::default();
            let mut picker = PresetPicker::default();
            let ups = match purpose {
                PickerPurpose::NewTab => {
                    picker.open();
                    1
                }
                PickerPurpose::Switch(pane) => {
                    picker.open_switch(pane, &before, None);
                    2
                }
            };
            let mut settled = |presets: &PresetsConfig, events| {
                texts_in_view(&ctx, &mut picker, presets, events);
                for _ in 0..30 {
                    texts_in_view(&ctx, &mut picker, presets, Vec::new());
                }
                texts_in_view(&ctx, &mut picker, presets, Vec::new())
            };
            settled(&before, Vec::new());
            let scrolled = settled(&before, vec![key(Key::ArrowUp); ups]);
            assert!(scrolled.contains(&"old-059".to_owned()), "{scrolled:?}");
            let none = settled(&before, vec![egui::Event::Text("x".to_owned())]);
            assert!(none.contains(&"No matches.".to_owned()), "{none:?}");

            let arrived = settled(&after, Vec::new());

            assert!(
                arrived.contains(&"x-000".to_owned()),
                "{purpose:?}: {arrived:?}"
            );
        }
    }

    #[test]
    fn a_reopened_new_tab_list_shows_its_highlighted_row() {
        let chosen = PresetPickerOutcome::Open("preset-000".to_owned());
        let (first, again) = assert_reopens_at_its_highlight(1, &chosen, |picker, _| picker.open());
        assert_eq!(again, first);
    }

    #[test]
    fn a_reopened_switch_list_shows_its_highlighted_row() {
        let (_gui, panes) = gui_with_windows(&Config::default(), &[1]);
        let pane = panes[0][0].0;
        // "No preset" is above the first preset, and may be just out of view
        // when the list opens again.
        let chosen = PresetPickerOutcome::Switch {
            pane,
            to: PresetSelection::Named("preset-000".to_owned()),
        };
        let (first, _) = assert_reopens_at_its_highlight(2, &chosen, |picker, presets| {
            picker.open_switch(pane, presets, None);
        });
        assert!(first.contains(&NO_PRESET_LABEL.to_owned()), "{first:?}");
    }
}
