// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The command palette: a filterable, centred list of the actions, each with
//! the shortcut bound to it. The one chosen is invoked as a menu entry is.
//!
//! It is opened by `KeyAction::OpenCommandPalette` and is a
//! [`super::select_list`] list. Which rows can be chosen is asked of
//! [`FreminalGui::action_applicability`] every frame.
//!
//! The rows mean the pane that had focus when the palette opened, so it closes
//! when another pane has it. It also closes, rather than hiding and coming
//! back as the other filterable lists do, when something takes the keyboard
//! from it: a palette that is shown but does not react looks available and
//! does nothing.

use freminal_common::keybindings::{BindingMap, KeyAction};

use super::FreminalGui;
use super::action_applicability::ActionApplicability;
use super::chrome_damage::{MenuDropdown, TabBarPopup};
use super::chrome_paint::surface::ChromeShape;
use super::panes::PaneId;
use super::select_list::{
    Availability, FilterHighlight, ListItem, ListOutcome, ListState, ListWindow, Matching,
    RowDrawing, RowKey, RowLimit, show_list_window,
};
use super::window::PerWindowState;
use super::window_overlay::{OverlayCover, WindowOverlay};

/// The palette's window.
const WINDOW: ListWindow = ListWindow {
    title: "Command Palette",
    list_id: "command_palette_list",
    footer: "Enter: run   Esc: close   ↑/↓: navigate",
    notes: &[],
    row_limit: RowLimit::Unlimited,
};

/// The actions the palette does not list, because none of them can apply
/// while the palette has the keyboard.
///
/// This is deliberately not an exhaustive match: an action added elsewhere
/// should appear in the palette without an edit here and must not break this
/// build. [`FreminalGui::action_applicability`] is exhaustive on purpose,
/// since every action must say when it applies.
const NOT_LISTED: [KeyAction; 4] = [
    KeyAction::OpenCommandPalette,
    KeyAction::ForceClose,
    KeyAction::SearchNext,
    KeyAction::SearchPrev,
];

/// The actions the palette lists, in the order of [`KeyAction::ALL`].
fn listed_actions() -> impl Iterator<Item = KeyAction> {
    KeyAction::ALL
        .iter()
        .copied()
        .filter(|action| !NOT_LISTED.contains(action))
}

/// One action of the list.
#[derive(Debug, Clone)]
struct Row {
    action: KeyAction,
    /// The bound shortcut, written as the menus write it.
    shortcut: Option<String>,
    availability: Availability,
}

impl ListItem for Row {
    fn label(&self) -> &str {
        self.action.display_label()
    }

    fn key(&self) -> RowKey {
        RowKey::Named(self.action.name().into())
    }

    fn availability(&self) -> Availability {
        self.availability
    }
}

/// Draw what a row holds besides its label: the shortcut.
fn shortcut_of(ui: &mut egui::Ui, row: &Row) {
    if let Some(shortcut) = &row.shortcut {
        ui.label(shortcut);
    }
}

/// An open palette.
#[derive(Debug)]
struct OpenPalette {
    list: ListState,
    /// The pane that had focus when it opened.
    pane: PaneId,
}

/// The command palette of one window. Closed until [`Self::open`] is called.
#[derive(Debug, Default)]
pub(super) struct CommandPalette {
    state: Option<OpenPalette>,
}

impl CommandPalette {
    /// Open the palette over `pane`, the focused one, with an empty filter and
    /// the first row highlighted. Opening an open palette resets it the same
    /// way.
    pub(super) fn open(&mut self, pane: PaneId) {
        self.state = Some(OpenPalette {
            list: ListState {
                matching: Matching::Ranked,
                on_filter: FilterHighlight::ReturnsToFirst,
                ..ListState::default()
            },
            pane,
        });
    }

    /// Close the palette.
    pub(super) fn close(&mut self) {
        self.state = None;
    }

    /// Whether the palette is open.
    pub(super) const fn is_open(&self) -> bool {
        self.state.is_some()
    }

    /// The egui layer the open palette is drawn in.
    pub(super) fn layer(&self) -> Option<egui::LayerId> {
        self.state.as_ref().map(|_| WINDOW.layer())
    }

    /// The pane the open palette was opened over.
    fn pane(&self) -> Option<PaneId> {
        self.state.as_ref().map(|open| open.pane)
    }

    /// Draw the palette for one frame over `rows` and return the action
    /// chosen. It closes itself on a choice or a dismissal.
    fn show(&mut self, ctx: &egui::Context, shape: ChromeShape, rows: &[Row]) -> Option<KeyAction> {
        let open = self.state.as_mut()?;
        open.list.drawing = RowDrawing::Item(shape);
        let outcome = show_list_window(
            ctx,
            WINDOW,
            &mut open.list,
            rows,
            || "No actions.".to_owned(),
            shortcut_of,
        );
        match outcome {
            ListOutcome::Idle => None,
            ListOutcome::Chosen(index) => {
                self.close();
                rows.get(index).map(|row| row.action)
            }
            ListOutcome::Closed => {
                self.close();
                None
            }
        }
    }
}

impl FreminalGui {
    /// [`Self::overlay_cover`] for the command palette. Pass the result to
    /// [`Self::show_command_palette`].
    pub(super) fn command_palette_cover(&self, win: &PerWindowState) -> OverlayCover {
        self.overlay_cover(win, WindowOverlay::CommandPalette)
    }

    /// Draw `win`'s command palette for this frame. A chosen action is queued
    /// with the menu actions, which are applied later in the same frame.
    ///
    /// The palette closes, without being drawn, when another pane has focus
    /// than the one it opened over, or when it does not have the keyboard
    /// (see [`Self::yielding_overlay_cover`]). Not being drawn, it takes none
    /// of that frame's text or keys.
    pub(super) fn show_command_palette(
        &self,
        ctx: &egui::Context,
        win: &mut PerWindowState,
        cover: OverlayCover,
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
    ) {
        let Some(pane) = win.command_palette.pane() else {
            return;
        };
        // The target is never resolved again: the rows mean the pane the user
        // was looking at, and Close Pane would otherwise close one they did
        // not choose.
        if win.tabs.active_tab().active_pane != pane
            || self.yielding_overlay_cover(
                win,
                WindowOverlay::CommandPalette,
                cover,
                menu,
                tab_popup,
            ) == OverlayCover::Covered
        {
            win.command_palette.close();
            return;
        }
        let rows = self.command_palette_rows(win, &self.binding_map);
        let shape = ChromeShape::of(self.gui_theme.profile);
        if let Some(action) = win.command_palette.show(ctx, shape, &rows) {
            win.pending_menu_actions.push(action);
        }
    }

    /// The rows as things stand in `win`.
    fn command_palette_rows(&self, win: &PerWindowState, bindings: &BindingMap) -> Vec<Row> {
        listed_actions()
            .map(|action| Row {
                action,
                shortcut: bindings
                    .combo_for(action)
                    .map(|combo| combo.display_platform()),
                availability: match self.action_applicability(action, win) {
                    ActionApplicability::Applies | ActionApplicability::OnlyExplains => {
                        Availability::Available
                    }
                    ActionApplicability::DoesNothing => Availability::Unavailable,
                },
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use egui::{Event, Key, Modifiers, Pos2, Rect};
    use freminal_common::config::{Config, FreminalToastRouting};
    use freminal_common::keybindings::{BindingKey, BindingModifiers, KeyCombo};
    use freminal_terminal_emulator::io::InputEvent;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::WindowId;

    use crate::gui::chrome_damage::{PasswordIndicator, TabBarSample};
    use crate::gui::tab_bar_bench::sample_tab_bar;

    use super::*;
    use crate::gui::app_impl::TabBarVisibility;
    use crate::gui::chrome_damage::TabBarDragState;
    use crate::gui::command_history::{
        HistorySources, PaletteAction, show_command_history_palette, submit_command_text,
    };
    use crate::gui::consent::{ConsentOutcome, ConsentRequest, PastePrompt};
    use crate::gui::follow_up_frame::FollowUpFrame;
    use crate::gui::geometry_interop;
    use crate::gui::menu_bar_visibility::MenuBarVisibility;
    use crate::gui::pane_grid::tab_pane_layout;
    use crate::gui::panes::{PaneIdGenerator, SplitDirection};
    use crate::gui::paste_guard::{PasteAnalysis, PasteTarget};
    use crate::gui::preset_picker::PresetPickerOutcome;
    use crate::gui::program_status_watch::{ProgramStatusLook, refresh_program_status};
    use crate::gui::renderer::gpu::WindowFill;
    use crate::gui::test_support::{
        ShowHarness, WindowPanes, gui_with_windows, pane_with_input_rx, tap,
    };
    use crate::gui::toast::ToastFrameResources;
    use crate::gui::window_overlay::{
        KeyboardSamples, PaneSurface, TabDrag, TerminalHold, focus_pressed_surface,
    };

    const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, egui::pos2(1200.0, 800.0));

    fn window_id() -> WindowId {
        WindowId::for_test(1)
    }

    /// Whether the actions a frame queues are carried out. Many of them must
    /// not be in a test: they start programs, quit or write files.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Queued {
        Applied,
        Recorded,
    }

    /// What one frame did.
    struct Ran {
        /// The actions queued as menu actions.
        queued: Vec<KeyAction>,
        /// What the preset list asked for.
        preset: PresetPickerOutcome,
        /// What the consent prompts answered.
        consent: ConsentOutcome,
        /// Every text painted, and where its middle is.
        texts: Vec<(String, Pos2)>,
    }

    impl Ran {
        #[track_caller]
        fn at(&self, label: &str) -> Pos2 {
            self.texts
                .iter()
                .find(|(text, _)| text == label)
                .map_or_else(
                    || panic!("{label} is not painted: {:?}", self.texts),
                    |&(_, at)| at,
                )
        }

        fn shows(&self, label: &str) -> bool {
            self.texts.iter().any(|(text, _)| text == label)
        }
    }

    /// One window drawn frame by frame, in the order `App::update` does it.
    ///
    /// It repeats that order by hand rather than running `App::update`, so a
    /// wiring mistake there passes these tests. It has no pane-border sensors
    /// and no raw (keypad and media) keys, and does not act on the answers of
    /// the Save Layout and consent prompts.
    struct Live {
        ctx: egui::Context,
        gui: FreminalGui,
        win: PerWindowState,
        panes: WindowPanes,
        queued: Queued,
        /// Samples to report over what the menu bar and tab bar drew.
        menu: MenuDropdown,
        tab_popup: TabBarPopup,
        time: f64,
    }

    impl Live {
        fn new(tabs: u64) -> Self {
            let (mut gui, mut panes) = gui_with_windows(&Config::default(), &[tabs]);
            let _ = gui.welcome.dismiss();
            let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
            for (tab, title) in win.tabs.iter_mut().zip(["tab-a", "tab-b", "tab-c"]) {
                let pane = tab.active_pane_mut().expect("the tab has an active pane");
                title.clone_into(&mut pane.title);
            }
            // The fixture leaves the last tab added active.
            win.tabs.switch_to(0).expect("there is a first tab");
            let mut live = Self {
                ctx: egui::Context::default(),
                gui,
                win,
                panes: panes.remove(0),
                queued: Queued::Applied,
                menu: MenuDropdown::Closed,
                tab_popup: TabBarPopup::Closed,
                time: 0.0,
            };
            live.settle();
            live
        }

        /// A window of one tab split into two panes, the first focused.
        fn split() -> Self {
            let mut live = Self::new(1);
            let id = PaneIdGenerator::new(100).next_id();
            let (pane, rx) = pane_with_input_rx(id, TerminalSnapshot::empty());
            let tab = live.win.tabs.active_tab_mut();
            tab.pane_tree
                .split_with_id(tab.active_pane, SplitDirection::Horizontal, pane)
                .expect("the split succeeds");
            live.panes.push((id, rx));
            live.settle();
            live
        }

        fn frame(&mut self, events: Vec<Event>) -> Ran {
            // Scrolling to a row is animated, so frames advance time.
            self.time += 0.1;
            let raw = egui::RawInput {
                screen_rect: Some(SCREEN),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let Self {
                ctx,
                gui,
                win,
                queued: apply,
                menu: forced_menu,
                tab_popup: forced_popup,
                ..
            } = self;
            let mut queued = Vec::new();
            let mut deferred = Vec::new();
            let mut preset = PresetPickerOutcome::Idle;
            let mut consent = ConsentOutcome::Idle;
            let mut output = ctx.run_ui(raw, |ui| {
                let layout_cover = gui.picker_cover(win);
                let preset_cover = gui.preset_picker_cover(win);
                let palette_cover = gui.command_palette_cover(win);
                let held = gui.overlay_ahead_of_panes(win);
                let at_start = gui.overlays_as_frame_begins(win);
                let status_look = refresh_program_status(&mut win.tabs);

                let (menu, popup, drag) =
                    draw_bars(ui, gui, win, &status_look, (*forced_menu, *forced_popup));

                // The app draws the rest, dialogs included, in one central
                // panel.
                egui::CentralPanel::default().show(ui, |ui| {
                    let _ = gui.show_save_layout_prompt(ui.ctx(), win);
                    preset = gui.show_preset_picker(
                        ui.ctx(),
                        win,
                        preset_cover.with_drag(drag),
                        menu,
                        popup,
                    );
                    gui.show_layout_picker(
                        ui.ctx(),
                        win,
                        layout_cover.with_drag(drag),
                        menu,
                        popup,
                    );
                    gui.show_command_palette(
                        ui.ctx(),
                        win,
                        palette_cover.with_drag(drag),
                        menu,
                        popup,
                    );
                    consent = win.consent.show(ui.ctx());
                    gui.show_about_window(ui.ctx());
                    gui.show_welcome_overlay(ui.ctx());

                    queued.clone_from(&win.pending_menu_actions);
                    for action in std::mem::take(&mut win.pending_menu_actions) {
                        if *apply == Queued::Applied {
                            FreminalGui::dispatch_menu_action(win, action, &mut deferred);
                        }
                    }

                    let keyboard = gui.keyboard_owner(
                        win,
                        KeyboardSamples {
                            held,
                            menu,
                            tab_popup: popup,
                            drag,
                        },
                    );
                    let terminal_hold = gui.hold_terminals(win, keyboard, at_start);
                    deferred.extend(draw_panes(ui, gui, win, keyboard, terminal_hold));
                });
                for action in std::mem::take(&mut deferred) {
                    gui.apply_deferred_action(action, win, window_id());
                }
                draw_toasts(ui.ctx(), gui, win);
                gui.raise_keyboard_owner(ui.ctx(), win, menu, popup, drag.drawn);
            });
            let texts = painted_texts(&mut output);
            output.drop_without_applying_deltas();
            Ran {
                queued,
                preset,
                consent,
                texts,
            }
        }

        /// Frames enough for new areas to size themselves and take focus.
        fn settle(&mut self) -> Ran {
            for _ in 0..3 {
                self.frame(Vec::new());
            }
            self.frame(Vec::new())
        }

        /// Open the palette as its action does.
        fn open(&mut self) -> Ran {
            self.gui.apply_deferred_action(
                KeyAction::OpenCommandPalette,
                &mut self.win,
                window_id(),
            );
            self.settle()
        }

        fn click(&mut self, at: Pos2) -> Ran {
            self.frame(vec![Event::PointerMoved(at)]);
            self.frame(vec![button(at, true)]);
            self.frame(vec![button(at, false)])
        }

        /// What every pane's program has been sent as typing since the last
        /// call.
        fn typed_to_panes(&self) -> Vec<u8> {
            self.panes
                .iter()
                .flat_map(|(_, rx)| rx.try_iter())
                .filter_map(|event| match event {
                    InputEvent::Key(bytes) => Some(bytes),
                    _ => None,
                })
                .flatten()
                .collect()
        }

        fn focused(&self) -> PaneId {
            self.win.tabs.active_tab().active_pane
        }
    }

    /// The menu bar and the tab bar, as the app draws them: what each left
    /// open, over what the test forces.
    fn draw_bars(
        ui: &mut egui::Ui,
        gui: &mut FreminalGui,
        win: &mut PerWindowState,
        status_look: &ProgramStatusLook,
        forced: (MenuDropdown, TabBarPopup),
    ) -> (MenuDropdown, TabBarPopup, TabDrag) {
        let (mut menu, mut popup) = forced;
        if gui.menu_bar_visibility() != MenuBarVisibility::Hidden {
            let (action, menu_open) = egui::Panel::top("menu_bar")
                .show(ui, |ui| {
                    let indicator =
                        PasswordIndicator::from_config(gui.config.security.password_indicator);
                    let lock = TabBarSample::lock_of(win.tabs.active_tab(), indicator);
                    gui.show_menu_bar(ui, win, window_id(), lock)
                })
                .inner;
            gui.dispatch_tab_bar_action(action, win);
            if menu_open {
                menu = MenuDropdown::Open;
            }
        }
        let mut drag = TabDrag {
            before_bar: TabBarDragState::Idle,
            drawn: TabBarDragState::Idle,
        };
        if gui.tab_bar_visibility(win) == TabBarVisibility::Shown {
            drag.before_bar = TabDrag::before_bar(win);
            let frame = gui.tab_geometry().panel_frame(&ui.ctx().global_style());
            let bar = egui::Panel::top("tab_bar")
                .frame(frame)
                .show(ui, |ui| {
                    let sampled = sample_tab_bar(gui, win, status_look);
                    gui.show_tab_bar(win, ui, status_look, sampled)
                })
                .inner;
            if bar.popup == TabBarPopup::Open {
                popup = TabBarPopup::Open;
            }
            drag.drawn = bar.drag;
            gui.dispatch_tab_bar_action(bar.action, win);
        } else {
            FreminalGui::close_editors_of_hidden_tab_bar(win);
        }

        (menu, popup, drag)
    }

    /// Every text a frame painted where it can be seen, and its middle.
    fn painted_texts(output: &mut egui::FullOutput) -> Vec<(String, Pos2)> {
        std::mem::take(&mut output.shapes)
            .into_iter()
            .filter_map(|clipped| match clipped.shape {
                egui::Shape::Text(text) => {
                    let middle = text.galley.rect.translate(text.pos.to_vec2()).center();
                    clipped
                        .clip_rect
                        .contains(middle)
                        .then(|| (text.galley.text().to_owned(), middle))
                }
                _ => None,
            })
            .collect()
    }

    /// The panes of the active tab, laid out as the app lays them out: each
    /// one's terminal, which draws its search bar, then its history list.
    /// Returns what the terminals deferred.
    fn draw_panes(
        ui: &mut egui::Ui,
        gui: &FreminalGui,
        win: &mut PerWindowState,
        keyboard: crate::gui::window_overlay::KeyboardOwner,
        hold: TerminalHold,
    ) -> Vec<KeyAction> {
        let active = win.tabs.active_tab().active_pane;
        let area = ui.available_rect_before_wrap();
        let layout = tab_pane_layout(
            win.tabs.active_tab(),
            geometry_interop::rect_from_egui(area),
        );
        let seed = vec!["ls".to_owned()];
        let (recent, texts) = (
            std::collections::VecDeque::new(),
            std::collections::HashMap::new(),
        );
        let present = std::sync::Arc::default();
        let mut deferred = Vec::new();
        for (id, rect) in layout.panes {
            let rect = geometry_interop::rect_to_egui(rect);
            let pane = win
                .tabs
                .active_tab_mut()
                .pane_tree
                .find_mut(id)
                .expect("the pane is in the tree");
            let snap = pane.arc_swap.load_full();
            let shown = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                win.terminal_widget.show(
                    ui,
                    &snap,
                    &mut pane.view_state,
                    &pane.render_state,
                    &mut pane.render_cache,
                    &pane.input_tx,
                    &pane.search_buffer_rx,
                    hold,
                    false,
                    WindowFill {
                        color: (0, 0, 0),
                        opacity: 1.0,
                    },
                    0.5,
                    freminal_common::config::BackgroundImageMode::Cover,
                    &gui.config.command_blocks,
                    0.0,
                    &gui.binding_map,
                    false,
                    id == active,
                    crate::gui::frame_drain::WindowFocus::Focused,
                    id,
                    None,
                    &[],
                    &present,
                    crate::gui::terminal::SplitBorderHover::Clear,
                    &mut pane.life,
                    keyboard.input_of(id, PaneSurface::SearchBar),
                )
            });
            deferred.extend(shown.inner.deferred_actions);
            if pane.view_state.command_history.is_open {
                let action = show_command_history_palette(
                    ui,
                    &mut pane.view_state.command_history,
                    rect,
                    id,
                    keyboard.input_of(id, PaneSurface::CommandHistory),
                    HistorySources {
                        seed: Some(&seed),
                        recent: &recent,
                        texts: &texts,
                    },
                );
                match action {
                    PaletteAction::None => {}
                    PaletteAction::Close => pane.view_state.command_history.close(),
                    PaletteAction::Submit(text) => {
                        let _ = submit_command_text(pane, &text);
                        pane.view_state.command_history.close();
                    }
                }
            }
            focus_pressed_surface(ui.ctx(), win, id);
        }
        deferred
    }

    /// The toast stack, as `App::update` draws it after the panes.
    fn draw_toasts(ctx: &egui::Context, gui: &FreminalGui, win: &mut PerWindowState) {
        win.published.clear_chrome_toast_rects();
        let mut stack = gui.toasts.borrow_mut();
        if stack.is_empty() {
            return;
        }
        let resources = ToastFrameResources {
            render_state: &win.toast_render_state,
            font_manager: win.terminal_widget.font_manager_mut(),
        };
        let outcome = stack.show(ctx, SCREEN, window_id(), |_| None, resources, 1.0);
        win.published.publish_chrome_toast_rects(outcome.rects);
    }

    fn button(pos: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    fn key(key: Key, pressed: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn text(typed: &str) -> Event {
        Event::Text(typed.to_owned())
    }

    /// `typed` and a press of `Enter`, in one frame.
    fn text_and_enter(typed: &str) -> Vec<Event> {
        let mut events = vec![text(typed)];
        events.extend(tap(Key::Enter));
        events
    }

    // ── opening ─────────────────────────────────────────────────────

    #[test]
    fn the_shortcut_opens_the_palette_from_the_terminal() {
        let mut live = Live::new(1);
        let shortcut = Event::Key {
            key: Key::P,
            physical_key: Some(Key::P),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::CTRL | Modifiers::SHIFT,
        };
        live.frame(vec![shortcut]);
        assert!(live.win.command_palette.is_open());
        let shown = live.settle();
        assert!(shown.shows("Command Palette"));
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn the_window_menu_entry_opens_the_palette_and_it_takes_typing() {
        let mut live = Live::new(1);
        let bar = live.settle();
        live.click(bar.at("Window"));
        let dropdown = live.settle();
        let clicked = live.click(dropdown.at("Command Palette..."));
        assert_eq!(clicked.queued, [KeyAction::OpenCommandPalette]);
        assert!(live.win.command_palette.is_open());
        let shown = live.settle();
        assert!(live.win.command_palette.is_open());
        assert!(!shown.shows("Command Palette..."), "the menu closed");

        let ran = live.frame(text_and_enter("toggle menu"));
        assert_eq!(ran.queued, [KeyAction::ToggleMenuBar]);
    }

    #[test]
    fn the_menu_entry_is_greyed_under_the_search_bar() {
        let mut live = Live::new(1);
        live.queued = Queued::Recorded;
        let pane = live
            .win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("a pane");
        PaneSurface::SearchBar.open(&mut pane.view_state);
        let bar = live.settle();
        live.click(bar.at("Window"));
        let dropdown = live.settle();
        let clicked = live.click(dropdown.at("Command Palette..."));
        assert_eq!(clicked.queued, []);
        assert!(!live.win.command_palette.is_open());
    }

    #[test]
    fn opening_an_open_palette_resets_it() {
        let mut live = Live::new(1);
        live.open();
        live.frame(vec![text("zoom")]);
        live.open();
        let shown = live.settle();
        assert!(!shown.shows("zoom"));
        assert!(shown.shows("New Tab"));
    }

    #[test]
    fn the_palette_is_not_opened_under_the_search_bar() {
        let mut live = Live::new(1);
        let pane = live
            .win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("a pane");
        PaneSurface::SearchBar.open(&mut pane.view_state);
        live.open();
        assert!(!live.win.command_palette.is_open());
    }

    // ── choosing ────────────────────────────────────────────────────

    #[test]
    fn text_and_enter_in_one_frame_run_the_best_match() {
        let mut live = Live::new(1);
        live.queued = Queued::Recorded;
        live.open();
        // "New Window" holds the letters too, but the words of "New Tab" start
        // with them.
        let ran = live.frame(text_and_enter("nt"));
        assert_eq!(ran.queued, [KeyAction::NewTab]);
        assert!(!live.win.command_palette.is_open());
    }

    #[test]
    fn escape_closes_the_palette_and_runs_nothing() {
        let mut live = Live::new(1);
        live.open();
        let ran = live.frame(tap(Key::Escape));
        assert_eq!(ran.queued, []);
        assert!(!live.win.command_palette.is_open());
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn a_click_on_a_row_runs_it() {
        let mut live = Live::new(1);
        live.queued = Queued::Recorded;
        let shown = live.open();
        let ran = live.click(shown.at("New Tab"));
        assert_eq!(ran.queued, [KeyAction::NewTab]);
        assert!(!live.win.command_palette.is_open());
    }

    #[test]
    fn a_row_shows_the_bound_shortcut_and_follows_a_reload() {
        let mut live = Live::new(1);
        let shown = live.open();
        let bound = live
            .gui
            .binding_map
            .combo_for(KeyAction::NewTab)
            .expect("bound by default")
            .display_platform();
        assert!(shown.shows(&bound), "{bound}");

        let rebound = KeyCombo::new(BindingKey::F9, BindingModifiers::CTRL);
        live.gui.binding_map = BindingMap::empty();
        live.gui.binding_map.bind(rebound, KeyAction::NewTab);
        let shown = live.settle();
        assert!(!shown.shows(&bound), "{bound}");
        assert!(shown.shows(&rebound.display_platform()));
    }

    #[test]
    fn every_listed_action_reaches_the_queue_when_chosen_unless_unavailable() {
        let mut live = Live::split();
        live.queued = Queued::Recorded;
        let mut unreached = Vec::new();
        for action in listed_actions() {
            live.open();
            let ran = live.frame(text_and_enter(action.display_label()));
            if live.gui.action_applicability(action, &live.win) == ActionApplicability::DoesNothing
            {
                assert_eq!(ran.queued, [], "{action:?}");
                unreached.push(action);
            } else {
                assert_eq!(ran.queued, [action], "{action:?}");
            }
        }
        assert!(
            unreached.contains(&KeyAction::EnterHintsMode),
            "{unreached:?}"
        );
        assert!(
            listed_actions().count() > unreached.len() * 2,
            "{unreached:?}"
        );
    }

    #[test]
    fn the_actions_that_cannot_apply_in_the_palette_are_not_listed() {
        let listed: Vec<KeyAction> = listed_actions().collect();
        for action in [
            KeyAction::OpenCommandPalette,
            KeyAction::ForceClose,
            KeyAction::SearchNext,
            KeyAction::SearchPrev,
        ] {
            assert!(!listed.contains(&action), "{action:?}");
        }
        assert_eq!(listed.len(), KeyAction::ALL.len() - 4);
    }

    #[test]
    fn a_greyed_best_match_runs_nothing() {
        let mut live = Live::new(1);
        live.open();
        // "Close Tab" matches first and is greyed; "Close Pane" matches too and
        // is not, and must not be run in its place.
        let ran = live.frame(text_and_enter("close"));
        assert_eq!(ran.queued, []);
        assert!(live.win.command_palette.is_open());
        assert_eq!(live.frame(tap(Key::Enter)).queued, []);
    }

    #[test]
    fn a_row_that_only_explains_can_be_chosen() {
        let mut live = Live::new(1);
        live.queued = Queued::Recorded;
        live.gui.config_layers.clear();
        live.gui.config.notifications.routing_held_pane_reset = FreminalToastRouting::Toast;
        live.open();
        let ran = live.frame(text_and_enter("reload config"));
        assert_eq!(ran.queued, [KeyAction::ReloadConfig]);
    }

    #[test]
    fn the_highlight_stays_with_its_action_across_a_keybinding_reload() {
        let mut live = Live::new(1);
        live.queued = Queued::Recorded;
        live.open();
        live.frame(tap(Key::ArrowDown));
        live.gui.binding_map = BindingMap::empty();
        live.settle();
        let ran = live.frame(tap(Key::Enter));
        assert_eq!(ran.queued, [KeyAction::NewTabWithPreset]);
    }

    #[test]
    fn the_highlight_stays_with_its_action_across_an_availability_change() {
        let mut live = Live::new(1);
        live.queued = Queued::Recorded;
        live.open();
        live.frame(vec![text("tab")]);
        live.frame(tap(Key::ArrowDown));
        live.settle();
        // A second tab makes rows available that were not, above and below.
        let id = PaneIdGenerator::new(200).next_id();
        let (tab, _rx) =
            crate::gui::test_support::tab_with_input_rx(crate::gui::tabs::TabId::offset(1), id);
        live.win.tabs.add_tab(tab);
        live.win.tabs.switch_to(0).expect("the first tab is there");
        live.settle();
        let before = live.frame(tap(Key::Enter));
        let mut again = Live::new(1);
        again.queued = Queued::Recorded;
        again.open();
        again.frame(vec![text("tab")]);
        again.frame(tap(Key::ArrowDown));
        again.settle();
        assert_eq!(before.queued, again.frame(tap(Key::Enter)).queued);
        assert_eq!(before.queued.len(), 1);
    }

    #[test]
    fn the_highlighted_row_that_becomes_unavailable_runs_nothing() {
        let mut live = Live::new(2);
        live.open();
        live.frame(vec![text("close tab")]);
        live.settle();
        let pane = live.focused();
        let removed = live.win.tabs.close_tab(1);
        assert!(removed.is_ok(), "setup: the second tab closes");
        assert_eq!(live.focused(), pane, "setup: the focused pane stays");
        assert_eq!(live.frame(tap(Key::Enter)).queued, []);
        assert!(live.win.command_palette.is_open());
    }

    #[test]
    fn a_toast_does_not_close_the_palette() {
        let mut live = Live::new(1);
        live.open();
        live.gui.push_info_toast("News", None);
        live.settle();
        assert!(live.win.command_palette.is_open());
    }

    // ── one Enter does one thing ────────────────────────────────────

    /// Choose `typed` with an `Enter` that stays down for some frames.
    fn choose_and_hold(live: &mut Live, typed: &str) {
        live.open();
        live.typed_to_panes();
        live.frame(vec![text(typed), key(Key::Enter, true)]);
        assert!(!live.win.command_palette.is_open());
        for _ in 0..4 {
            live.frame(vec![key(Key::Enter, true)]);
        }
    }

    #[test]
    fn the_terminal_is_sent_what_is_typed_while_nothing_has_the_keyboard() {
        let mut live = Live::new(1);
        live.typed_to_panes();
        live.frame(vec![text("x")]);
        live.frame(tap(Key::Enter));
        assert_eq!(live.typed_to_panes(), b"x\r");
    }

    #[test]
    fn a_held_enter_does_not_load_a_layout() {
        let mut live = Live::new(1);
        live.gui.discovered_layouts = vec![freminal_common::layout::LayoutSummary {
            name: "Dev".to_owned(),
            description: None,
            path: std::path::PathBuf::from("/nonexistent/Dev.toml"),
        }];
        choose_and_hold(&mut live, "load layout");
        assert!(live.win.layout_picker.is_open());
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn a_held_enter_does_not_switch_a_preset() {
        let mut live = Live::new(1);
        live.gui
            .config
            .presets
            .by_name
            .insert("dim".to_owned(), freminal_common::preset::Preset::default());
        choose_and_hold(&mut live, "switch preset");
        assert!(live.win.preset_picker.is_open());
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    // An empty name is never saved, so no `Enter` could answer this prompt.
    #[test]
    fn save_layout_run_with_a_held_enter_leaves_the_prompt_unanswered_and_unnamed() {
        let mut live = Live::new(1);
        choose_and_hold(&mut live, "save layout");
        assert_eq!(live.gui.pending_save_layout.as_deref(), Some(""));
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn a_held_enter_does_not_confirm_broadcast() {
        let mut live = Live::new(1);
        live.gui.config.tabs.confirm_broadcast = true;
        choose_and_hold(&mut live, "toggle broadcast");
        assert!(live.win.consent.is_open());
        assert!(!live.win.tabs.active_tab().broadcast_input);
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn a_prompt_answered_with_enter_runs_no_palette_entry() {
        let mut live = Live::new(1);
        live.queued = Queued::Recorded;
        live.open();
        live.win
            .consent
            .open_broadcast(crate::gui::consent::BroadcastPrompt {
                tab_id: live.win.tabs.active_tab().id,
                pane_count: 1,
            });
        assert_eq!(live.frame(tap(Key::Enter)).queued, []);
        assert!(!live.win.command_palette.is_open());
        for _ in 0..3 {
            assert_eq!(live.frame(tap(Key::Enter)).queued, []);
        }
    }

    // ── the frame that closes a list ────────────────────────────────

    /// Open a list as its action does, with no frame drawn since.
    fn open_unsettled(live: &mut Live, action: KeyAction) {
        live.typed_to_panes();
        live.gui
            .apply_deferred_action(action, &mut live.win, window_id());
    }

    #[test]
    fn a_palette_answered_in_its_first_frame_sends_the_terminal_nothing() {
        let mut live = Live::new(1);
        live.queued = Queued::Recorded;
        open_unsettled(&mut live, KeyAction::OpenCommandPalette);
        let ran = live.frame(text_and_enter("toggle menu"));
        assert_eq!(ran.queued, [KeyAction::ToggleMenuBar], "setup");
        assert!(!live.win.command_palette.is_open(), "setup");
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn a_preset_list_answered_in_its_first_frame_sends_the_terminal_nothing() {
        let mut live = Live::new(1);
        live.gui
            .config
            .presets
            .by_name
            .insert("dim".to_owned(), freminal_common::preset::Preset::default());
        open_unsettled(&mut live, KeyAction::NewTabWithPreset);
        let ran = live.frame(text_and_enter("dim"));
        assert!(
            !matches!(
                ran.preset,
                PresetPickerOutcome::Idle | PresetPickerOutcome::Closed
            ),
            "setup: {:?}",
            ran.preset
        );
        assert!(!live.win.preset_picker.is_open(), "setup");
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn a_layout_list_answered_in_its_first_frame_sends_the_terminal_nothing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("dev.toml");
        std::fs::write(
            &path,
            "[layout]\nname = \"Dev\"\n\n[[tabs]]\n\n  [[tabs.panes]]\n  id = \"main\"\n",
        )
        .expect("the layout is written");
        let mut live = Live::new(1);
        live.gui.discovered_layouts = vec![freminal_common::layout::LayoutSummary {
            name: "Dev".to_owned(),
            description: None,
            path,
        }];
        open_unsettled(&mut live, KeyAction::LoadLayout);
        let ran = live.frame(text_and_enter("dev"));
        assert_eq!(ran.queued, [], "setup");
        assert!(live.gui.pending_load_layout.is_some(), "setup");
        assert!(!live.win.layout_picker.is_open(), "setup");
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn escape_in_the_first_frame_sends_the_terminal_nothing() {
        let mut live = Live::new(1);
        open_unsettled(&mut live, KeyAction::OpenCommandPalette);
        live.frame(tap(Key::Escape));
        assert!(!live.win.command_palette.is_open(), "setup");
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn a_dialog_dismissed_in_its_first_frame_sends_the_terminal_nothing() {
        let mut live = Live::new(1);
        open_unsettled(&mut live, KeyAction::SaveLayout);
        assert!(live.gui.pending_save_layout.is_some(), "setup: it opens");
        let mut events = vec![text("x")];
        events.extend(tap(Key::Escape));
        live.frame(events);
        assert!(live.gui.pending_save_layout.is_none(), "setup: it closes");
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
        // As after a list, typing is let through in the next frame.
        live.frame(vec![text("a")]);
        live.frame(vec![text("b")]);
        assert_eq!(live.typed_to_panes(), b"ab");
    }

    /// Type `a` and `b` in successive frames, and return what the panes were
    /// sent of them.
    fn type_two_letters(live: &mut Live) -> Vec<u8> {
        live.frame(vec![text("a")]);
        live.frame(vec![text("b")]);
        live.typed_to_panes()
    }

    /// Open what `action` opens, let it settle, and close it with `Escape`.
    fn open_and_escape(live: &mut Live, action: KeyAction) {
        open_unsettled(live, action);
        live.settle();
        let _ = live.win.follow_up.take();
        live.frame(tap(Key::Escape));
    }

    #[test]
    fn typing_reaches_the_terminal_in_the_first_frame_after_a_list_closes() {
        let mut live = Live::new(1);
        open_and_escape(&mut live, KeyAction::OpenCommandPalette);
        assert!(!live.win.command_palette.is_open(), "setup");
        assert_eq!(live.win.follow_up.take(), FollowUpFrame::NotNeeded);
        assert_eq!(type_two_letters(&mut live), b"ab");
    }

    #[test]
    fn typing_reaches_the_terminal_in_the_first_frame_after_a_dialog_closes() {
        let mut live = Live::new(1);
        open_and_escape(&mut live, KeyAction::SaveLayout);
        assert!(live.gui.pending_save_layout.is_none(), "setup");
        assert_eq!(type_two_letters(&mut live), b"ab");
    }

    #[test]
    fn typing_reaches_the_terminal_in_the_first_frame_after_the_preset_list_closes() {
        let mut live = Live::new(1);
        live.gui
            .config
            .presets
            .by_name
            .insert("dim".to_owned(), freminal_common::preset::Preset::default());
        open_and_escape(&mut live, KeyAction::NewTabWithPreset);
        assert!(!live.win.preset_picker.is_open(), "setup");
        assert_eq!(type_two_letters(&mut live), b"ab");
    }

    #[test]
    fn typing_reaches_the_terminal_in_the_first_frame_after_a_choice_with_enter() {
        let mut live = Live::new(1);
        live.open();
        live.typed_to_panes();
        live.frame(text_and_enter("toggle menu"));
        assert!(!live.win.command_palette.is_open(), "setup");
        assert_eq!(type_two_letters(&mut live), b"ab");
    }

    #[test]
    fn a_menu_closed_with_escape_still_holds_the_frame_after_it() {
        let mut live = Live::new(1);
        let bar = live.settle();
        live.click(bar.at("Window"));
        assert!(live.settle().shows("Command Palette..."), "setup: open");
        live.typed_to_panes();
        live.frame(tap(Key::Escape));
        assert_eq!(type_two_letters(&mut live), b"b");
    }

    // ── the click that dismisses ────────────────────────────────────
    //
    // These show that what is open takes the press. They pass with the hold
    // of the closing frame removed: a pane reports a release only for a press
    // it reported, so the release is not what that hold keeps back.

    /// Everything every pane's program has been sent since the last call.
    fn sent_to_panes(live: &Live) -> Vec<u8> {
        live.panes
            .iter()
            .flat_map(|(_, rx)| rx.try_iter())
            .filter_map(|event| match event {
                InputEvent::Key(bytes)
                | InputEvent::KeyReport(bytes)
                | InputEvent::PointerInput(bytes) => Some(bytes),
                _ => None,
            })
            .flatten()
            .collect()
    }

    /// A window whose program asks for every pointer event, with what `action`
    /// opens on screen.
    fn reporting_the_mouse(action: KeyAction) -> (Live, Ran) {
        let mut live = Live::new(1);
        let mut program = ShowHarness::new();
        let snap = program.feed(b"\x1b[?1003h\x1b[?1006h");
        let pane = live
            .win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("a pane");
        pane.arc_swap.store(std::sync::Arc::new(snap));
        live.gui
            .config
            .presets
            .by_name
            .insert("dim".to_owned(), freminal_common::preset::Preset::default());
        live.settle();
        sent_to_panes(&live);
        let on_terminal = egui::pos2(100.0, 700.0);
        live.click(on_terminal);
        live.settle();
        assert_eq!(
            String::from_utf8_lossy(&sent_to_panes(&live))
                .matches('<')
                .count(),
            2,
            "setup: a press and a release are reported"
        );
        open_unsettled(&mut live, action);
        let shown = live.settle();
        (live, shown)
    }

    /// Click `label`, and return what was sent in the frames of the press, the
    /// release and the two after it.
    fn click_to_dismiss(live: &mut Live, at: Pos2) -> Vec<u8> {
        live.frame(vec![Event::PointerMoved(at)]);
        live.frame(vec![button(at, true)]);
        live.frame(vec![button(at, false)]);
        live.settle();
        sent_to_panes(live)
    }

    #[test]
    fn the_click_that_cancels_a_dialog_reaches_no_program() {
        let (mut live, shown) = reporting_the_mouse(KeyAction::SaveLayout);
        let sent = click_to_dismiss(&mut live, shown.at("Cancel"));
        assert!(live.gui.pending_save_layout.is_none(), "setup: it closed");
        assert_eq!(String::from_utf8_lossy(&sent), "");
    }

    #[test]
    fn the_click_that_chooses_from_the_palette_reaches_no_program() {
        let (mut live, shown) = reporting_the_mouse(KeyAction::OpenCommandPalette);
        live.queued = Queued::Recorded;
        let sent = click_to_dismiss(&mut live, shown.at("New Tab"));
        assert!(!live.win.command_palette.is_open(), "setup: it closed");
        assert_eq!(String::from_utf8_lossy(&sent), "");
    }

    #[test]
    fn the_click_that_chooses_a_preset_reaches_no_program() {
        let (mut live, shown) = reporting_the_mouse(KeyAction::NewTabWithPreset);
        let sent = click_to_dismiss(&mut live, shown.at("dim"));
        assert!(!live.win.preset_picker.is_open(), "setup: it closed");
        assert_eq!(String::from_utf8_lossy(&sent), "");
    }

    /// Two tabs, so that there is a bar, and the editor `action` opens,
    /// answered with `answer` in its first frame.
    fn answer_tab_editor(action: KeyAction, answer: Vec<Event>) -> Live {
        let mut live = Live::new(2);
        open_unsettled(&mut live, action);
        assert!(
            live.win.renaming_tab.is_some() || live.win.group_editor.is_some(),
            "setup: it opens"
        );
        live.frame(answer);
        live
    }

    fn text_and_escape() -> Vec<Event> {
        let mut events = vec![text("x")];
        events.extend(tap(Key::Escape));
        events
    }

    #[test]
    fn a_tab_rename_editor_dismissed_in_its_first_frame_sends_the_terminal_nothing() {
        let live = answer_tab_editor(KeyAction::RenameTab, text_and_escape());
        assert!(live.win.renaming_tab.is_none(), "setup: it closes");
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    // This editor also reports the tab bar's popup as open in the frame it
    // closes, which holds the terminals by itself.
    #[test]
    fn a_tab_group_editor_dismissed_in_its_first_frame_sends_the_terminal_nothing() {
        let live = answer_tab_editor(KeyAction::AddTabToNewGroup, text_and_escape());
        assert!(live.win.group_editor.is_none(), "setup: it closes");
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    // ── editors with no tab bar to show them ────────────────────────

    /// Run `action` in a window of one tab, whose bar is hidden, then type
    /// three letters in successive frames.
    fn typing_after(action: KeyAction) -> Live {
        let mut live = Live::new(1);
        assert_eq!(
            live.gui.tab_bar_visibility(&live.win),
            TabBarVisibility::Hidden,
            "setup"
        );
        open_unsettled(&mut live, action);
        for letter in ["a", "b", "c"] {
            live.frame(vec![text(letter)]);
        }
        live
    }

    #[test]
    fn renaming_a_tab_with_no_tab_bar_costs_no_typing() {
        let live = typing_after(KeyAction::RenameTab);
        assert!(live.win.renaming_tab.is_none());
        assert_eq!(live.typed_to_panes(), b"abc");
    }

    #[test]
    fn a_new_group_made_with_no_tab_bar_costs_no_typing() {
        let live = typing_after(KeyAction::AddTabToNewGroup);
        assert!(live.win.group_editor.is_none());
        let group = live
            .win
            .tabs
            .active_tab()
            .group()
            .expect("the group is made");
        let group = live.win.tabs.group(group).expect("the group is there");
        assert_eq!(group.name, None);
        assert_eq!(live.typed_to_panes(), b"abc");
    }

    #[test]
    fn both_tab_editors_open_when_the_bar_is_shown() {
        let mut live = Live::new(2);
        open_unsettled(&mut live, KeyAction::RenameTab);
        live.settle();
        assert!(live.win.renaming_tab.is_some());

        let mut live = Live::new(2);
        open_unsettled(&mut live, KeyAction::AddTabToNewGroup);
        live.settle();
        assert!(live.win.group_editor.is_some());
    }

    // ── the Save Layout prompt keeps the keyboard ───────────────────

    fn with_save_prompt() -> Live {
        let mut live = Live::new(1);
        open_unsettled(&mut live, KeyAction::SaveLayout);
        live.settle();
        live
    }

    /// Type `dev` in successive frames and expect it, alone, to be the name.
    #[track_caller]
    fn types_the_name(live: &mut Live) {
        for letter in ["d", "e", "v"] {
            live.frame(vec![text(letter)]);
        }
        assert_eq!(live.gui.pending_save_layout.as_deref(), Some("dev"));
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn the_name_can_be_typed_after_enter_with_no_name() {
        let mut live = with_save_prompt();
        live.frame(tap(Key::Enter));
        types_the_name(&mut live);
    }

    #[test]
    fn the_name_can_be_typed_after_tab() {
        let mut live = with_save_prompt();
        live.frame(tap(Key::Tab));
        types_the_name(&mut live);
    }

    #[test]
    fn the_name_can_be_typed_after_a_click_elsewhere() {
        let mut live = with_save_prompt();
        live.click(egui::pos2(40.0, 780.0));
        types_the_name(&mut live);
    }

    #[test]
    fn a_paste_prompt_over_the_save_layout_prompt_has_the_keyboard() {
        let mut live = with_save_prompt();
        let analysis = PasteAnalysis::Multiline {
            line_count: 2,
            byte_count: 7,
        };
        let target = PasteTarget {
            tab_id: live.win.tabs.active_tab().id,
            pane_id: live.focused(),
        };
        live.win
            .consent
            .open_paste(PastePrompt::new("one\ntwo".to_owned(), analysis, target));
        let shown = live.settle();
        live.click(shown.at("Edit and Paste"));
        live.settle();

        for letter in ["d", "e", "v"] {
            live.frame(vec![text(letter)]);
            assert_eq!(live.gui.pending_save_layout.as_deref(), Some(""));
        }

        let confirm = Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        let answered = live.frame(vec![confirm]).consent;
        let ConsentOutcome::Confirmed(ConsentRequest::Paste(prompt)) = answered else {
            panic!("the paste is confirmed: {answered:?}");
        };
        let pasted = prompt.confirmed_payload();
        assert!(pasted.contains("dev"), "{pasted:?}");
        live.settle();
        types_the_name(&mut live);
    }

    #[test]
    fn the_name_can_be_typed_from_the_first_frame_of_the_save_layout_prompt() {
        let mut live = Live::new(1);
        open_unsettled(&mut live, KeyAction::SaveLayout);
        types_the_name(&mut live);
    }

    #[test]
    fn the_name_can_be_typed_from_the_frame_after_a_paste_prompt_on_top_is_confirmed() {
        let mut live = with_save_prompt();
        let analysis = PasteAnalysis::Multiline {
            line_count: 2,
            byte_count: 7,
        };
        let target = PasteTarget {
            tab_id: live.win.tabs.active_tab().id,
            pane_id: live.focused(),
        };
        live.win
            .consent
            .open_paste(PastePrompt::new("one\ntwo".to_owned(), analysis, target));
        let shown = live.settle();
        live.click(shown.at("Edit and Paste"));
        live.settle();

        let confirm = Event::Key {
            key: Key::Enter,
            physical_key: Some(Key::Enter),
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        let answered = live.frame(vec![confirm]).consent;
        assert!(
            matches!(
                answered,
                ConsentOutcome::Confirmed(ConsentRequest::Paste(_))
            ),
            "setup: {answered:?}"
        );
        types_the_name(&mut live);
    }

    #[test]
    fn the_name_can_be_typed_from_the_frame_after_enter_with_no_name_and_tab() {
        let mut live = with_save_prompt();
        live.frame(tap(Key::Enter));
        live.frame(tap(Key::Tab));
        types_the_name(&mut live);
    }

    // ── losing the keyboard ─────────────────────────────────────────

    /// What takes the keyboard from the palette.
    #[derive(Debug, Clone, Copy)]
    enum Taker {
        Overlay(WindowOverlay),
        Menu,
        TabBarPopup,
        Surface(PaneSurface),
    }

    fn take(live: &mut Live, taker: Taker) {
        match taker {
            Taker::Menu => live.menu = MenuDropdown::Open,
            Taker::TabBarPopup => live.tab_popup = TabBarPopup::Open,
            Taker::Surface(surface) => {
                let pane = live
                    .win
                    .tabs
                    .active_tab_mut()
                    .active_pane_mut()
                    .expect("a pane");
                surface.open(&mut pane.view_state);
            }
            Taker::Overlay(overlay) => match overlay {
                WindowOverlay::ConsentPrompt => {
                    live.win
                        .consent
                        .open_close(crate::gui::consent::ClosePrompt {
                            scope: crate::gui::close_guard::CloseScope::Pane(live.focused()),
                            running: Vec::new(),
                        });
                }
                WindowOverlay::TabRenameEditor => {
                    live.win.renaming_tab = Some(live.win.tabs.active_tab().id);
                }
                WindowOverlay::TabGroupEditor => live.gui.apply_deferred_action(
                    KeyAction::AddTabToNewGroup,
                    &mut live.win,
                    window_id(),
                ),
                WindowOverlay::SaveLayoutPrompt => {
                    live.gui.pending_save_layout = Some(String::new());
                }
                WindowOverlay::About => live.gui.about_window_open = true,
                WindowOverlay::Welcome => live.gui.welcome.open(),
                WindowOverlay::PresetPicker => live.win.preset_picker.open(),
                WindowOverlay::LayoutPicker => live.win.layout_picker.open(),
                WindowOverlay::CommandPalette => unreachable!("the palette itself"),
            },
        }
    }

    #[test]
    fn whatever_takes_the_keyboard_closes_the_palette_before_it_reads_the_frame() {
        let takers = WindowOverlay::ALL
            .into_iter()
            .filter(|overlay| *overlay != WindowOverlay::CommandPalette)
            .map(Taker::Overlay)
            .chain([Taker::Menu, Taker::TabBarPopup])
            .chain(PaneSurface::ALL.into_iter().map(Taker::Surface));
        let mut failures = Vec::new();
        for taker in takers {
            // Two tabs, so that there is a tab bar to hold the editors.
            let mut live = Live::new(2);
            live.queued = Queued::Recorded;
            live.open();
            take(&mut live, taker);
            let ran = live.frame(text_and_enter("new tab"));
            if !ran.queued.is_empty() {
                failures.push(format!("{taker:?} ran {:?}", ran.queued));
            }
            if ran.shows("Command Palette") {
                failures.push(format!("{taker:?} drew the palette"));
            }
            if live.win.command_palette.is_open() {
                failures.push(format!("{taker:?} left the palette open"));
            }
        }
        assert_eq!(failures, Vec::<String>::new());
    }

    /// The palette open in a window of three tabs, and a press on the focused
    /// tab that has not moved yet. Returns where the pointer is to go.
    fn pressed_on_a_tab() -> (Live, Pos2) {
        let mut live = Live::new(3);
        live.queued = Queued::Recorded;
        let shown = live.open();
        let press = shown.at("tab-a");
        live.frame(vec![Event::PointerMoved(press)]);
        live.frame(vec![button(press, true)]);
        assert!(live.win.command_palette.is_open(), "setup");
        (live, press + egui::vec2(20.0, 0.0))
    }

    #[test]
    fn a_tab_drag_closes_the_palette_before_it_reads_the_frame() {
        let (mut live, to) = pressed_on_a_tab();
        let mut events = vec![Event::PointerMoved(to)];
        events.extend(text_and_enter("new tab"));
        let ran = live.frame(events);
        assert!(live.win.dragging_tab.is_some(), "setup: a tab is picked up");
        assert_eq!(ran.queued, []);
        assert!(!ran.shows("Command Palette"));
        assert!(!live.win.command_palette.is_open());
    }

    // ── gaining the keyboard ────────────────────────────────────────

    #[test]
    fn the_terminal_is_sent_nothing_while_the_palette_is_open() {
        let mut live = Live::split();
        live.open();
        live.typed_to_panes();
        live.frame(vec![text("x")]);
        live.frame(tap(Key::A));
        live.frame(tap(Key::ArrowDown));
        assert!(live.win.command_palette.is_open());
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
    }

    #[test]
    fn nothing_typed_reaches_an_unfocused_panes_surface() {
        let mut live = Live::split();
        let other = live.panes[1].0;
        let tab = live.win.tabs.active_tab_mut();
        let pane = tab.pane_tree.find_mut(other).expect("the second pane");
        PaneSurface::SearchBar.open(&mut pane.view_state);
        live.settle();
        live.open();
        live.frame(vec![text("zoom")]);
        assert!(live.win.command_palette.is_open());
        let tab = live.win.tabs.active_tab_mut();
        let pane = tab.pane_tree.find_mut(other).expect("the second pane");
        assert_eq!(pane.view_state.search_state.query, "");
    }

    // ── the pane it was opened over ─────────────────────────────────

    #[derive(Debug, Clone, Copy)]
    enum Moved {
        Focus,
        Tab,
        Closed,
    }

    fn move_away(how: Moved) {
        let mut live = match how {
            Moved::Tab => Live::new(2),
            Moved::Focus | Moved::Closed => Live::split(),
        };
        live.queued = Queued::Recorded;
        live.open();
        let first = live.focused();
        match how {
            Moved::Tab => live.win.tabs.switch_to(1).expect("a second tab"),
            Moved::Focus => live.win.tabs.active_tab_mut().active_pane = live.panes[1].0,
            Moved::Closed => {
                let tab = live.win.tabs.active_tab_mut();
                tab.active_pane = live.panes[1].0;
                tab.pane_tree.close(first).expect("the pane closes");
            }
        }
        assert_ne!(live.focused(), first, "setup: {how:?}");
        let ran = live.frame(tap(Key::Enter));
        assert_eq!(ran.queued, [], "{how:?}");
        assert!(!ran.shows("Command Palette"), "{how:?}");
        assert!(!live.win.command_palette.is_open(), "{how:?}");
    }

    #[test]
    fn the_palette_closes_when_another_pane_takes_the_focus() {
        move_away(Moved::Focus);
    }

    #[test]
    fn the_palette_closes_when_the_tab_is_switched() {
        move_away(Moved::Tab);
    }

    #[test]
    fn the_palette_closes_when_its_pane_does() {
        move_away(Moved::Closed);
    }
}
