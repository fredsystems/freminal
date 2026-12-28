// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The preset list: a filterable, centred list of the configured presets, one
//! of which a new tab is opened with.
//!
//! It is opened by `KeyAction::NewTabWithPreset` and works as the layout
//! picker does (see [`super::select_list`]). The rows are read from the live
//! config every frame, so a reload while the list is open is shown.
//!
//! A preset's environment values may be secrets: only the number of variables
//! is ever shown.

use freminal_common::config::BellMode;
use freminal_common::preset::{Preset, PresetsConfig};

use super::FreminalGui;
use super::chrome_damage::{MenuDropdown, TabBarPopup};
use super::select_list::{ListOutcome, ListState, ListWindow, show_list_window};
use super::window::PerWindowState;
use super::window_overlay::{OverlayCover, WindowOverlay};

/// The list's window.
const WINDOW: ListWindow = ListWindow {
    title: "New Tab with Preset",
    list_id: "preset_picker_list",
    footer: "Enter: open   Esc: close   ↑/↓: navigate",
};

/// Shown when the config has no presets.
const NO_PRESETS_HINT: &str = "No presets. Add one with a [presets.<name>] table in config.toml.";

/// What the list asks of its owner after a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum PresetPickerOutcome {
    /// Nothing was decided this frame (the list is closed, or still open).
    Idle,
    /// The user chose the preset of this name. The list has closed itself.
    Open(String),
    /// The user dismissed the list without choosing. It has closed itself.
    Closed,
}

/// The preset list of one window. Closed until [`Self::open`] is called.
#[derive(Debug, Default)]
pub(super) struct PresetPicker {
    state: Option<ListState>,
}

impl PresetPicker {
    /// Open the list with an empty filter and the first row highlighted.
    /// Opening an open list resets it the same way.
    pub(super) fn open(&mut self) {
        self.state = Some(ListState::default());
    }

    /// Close the list.
    pub(super) fn close(&mut self) {
        self.state = None;
    }

    /// Whether the list is open.
    pub(super) const fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// Draw the list for one frame over `presets` and return what the user
    /// decided. On `Open` and `Closed` it has already closed itself.
    pub(super) fn show(
        &mut self,
        ctx: &egui::Context,
        presets: &PresetsConfig,
    ) -> PresetPickerOutcome {
        let Some(state) = self.state.as_mut() else {
            return PresetPickerOutcome::Idle;
        };
        let rows: Vec<(&str, &Preset)> = presets.iter().collect();
        let decision = show_list_window(
            ctx,
            WINDOW,
            state,
            &rows,
            |row| row.0,
            || NO_PRESETS_HINT.to_owned(),
            preset_row,
        );
        let outcome = match decision {
            ListOutcome::Idle => PresetPickerOutcome::Idle,
            ListOutcome::Chosen(index) => rows
                .get(index)
                .map_or(PresetPickerOutcome::Idle, |(name, _)| {
                    PresetPickerOutcome::Open((*name).to_owned())
                }),
            ListOutcome::Closed => PresetPickerOutcome::Closed,
        };

        if outcome != PresetPickerOutcome::Idle {
            self.close();
        }
        outcome
    }
}

impl FreminalGui {
    /// [`Self::overlay_cover`] for the preset list. Pass the result to
    /// [`Self::show_preset_picker`].
    pub(super) fn preset_picker_cover(&self, win: &PerWindowState) -> OverlayCover {
        self.overlay_cover(win, WindowOverlay::PresetPicker)
    }

    /// Draw `win`'s preset list for this frame and return the name of the
    /// preset chosen, for [`Self::open_preset_tab`].
    ///
    /// The list yields as the layout picker does (see
    /// [`Self::yielding_overlay_cover`]); the layout picker in turn yields to
    /// it.
    pub(super) fn show_preset_picker(
        &self,
        ctx: &egui::Context,
        win: &mut PerWindowState,
        cover: OverlayCover,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
    ) -> Option<String> {
        let cover =
            self.yielding_overlay_cover(win, WindowOverlay::PresetPicker, cover, menu, tab_popup);
        if cover == OverlayCover::Covered {
            return None;
        }
        match win.preset_picker.show(ctx, &self.config.presets) {
            PresetPickerOutcome::Open(name) => Some(name),
            PresetPickerOutcome::Idle | PresetPickerOutcome::Closed => None,
        }
    }
}

/// Draw what one row holds: the preset's name, and under it what it sets.
fn preset_row(ui: &mut egui::Ui, row: &(&str, &Preset)) {
    let (name, preset) = *row;
    ui.add(egui::Label::new(name).truncate());
    if let Some(summary) = preset_summary(preset) {
        ui.add(egui::Label::new(egui::RichText::new(summary).weak().small()).truncate());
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
    use crate::gui::pane_preset::test_support::{looks, with_presets};
    use crate::gui::test_support::gui_with_windows;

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
        chosen: Option<String>,
        texts: Vec<String>,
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
        let mut chosen = None;
        let mut enter_left = false;
        let mut escape_left = false;
        let output = ctx.run_ui(raw(events), |ui| {
            let cover = gui.preset_picker_cover(win);
            chosen = gui.show_preset_picker(ui.ctx(), win, cover, menu, tab_popup);
            enter_left = ui.ctx().input(|i| i.key_pressed(Key::Enter));
            escape_left = ui.ctx().input(|i| i.key_pressed(Key::Escape));
        });
        let texts = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect();
        output.drop_without_applying_deltas();
        Frame {
            chosen,
            texts,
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
        assert!(NO_PRESETS_HINT.contains("[presets.<name>]"));
        assert!(NO_PRESETS_HINT.contains("config.toml"));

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
            .memory(|m| m.area_rect(egui::Id::unique(Some(WINDOW.title))))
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
                       light theme catppuccin-latte · bell audio · 2 variables";
        assert_eq!(preset_summary(&full()).as_deref(), Some(summary));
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
        let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);
        assert_eq!(got.chosen.as_deref(), Some("Ops"));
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
            let got = frame(&ctx, &gui, &mut win, vec![key(Key::Enter)]);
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
                gui.show_save_layout_prompt(ui.ctx());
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
        let mut chosen = None;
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

        assert_eq!(chosen, None);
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

    #[cfg(unix)]
    mod spawning {
        use std::sync::Arc;

        use clap::Parser as _;
        use freminal_common::args::Args;

        use super::*;
        use crate::gui::effective_theme::EffectiveTheme;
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

            let theme = EffectiveTheme::resolve(&gui.config.theme, win.os_color_scheme);
            let theme = pane.preset.palette(theme).name;
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
            loop {
                let snap = pane.arc_swap.load();
                if snap.term_width > 0 {
                    assert_eq!(snap.theme.name, theme);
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
        fn a_preset_whose_shell_cannot_start_reports_it_and_opens_nothing() {
            let (gui, mut win) = app("/nonexistent/freminal-test-shell", "true", "/");

            gui.open_preset_tab(&mut win, "work");

            assert_eq!(win.tabs.tab_count(), 1);
            assert_eq!(gui.toasts.borrow().len(), 1, "one error toast");
        }
    }
}
