// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! One window drawn frame by frame, headless, for tests of what the window
//! does with input: which surface takes it and what reaches the programs.
//!
//! [`Live`] repeats the order of `App::update` by hand rather than running it,
//! so a wiring mistake there passes these tests. It has no pane-border sensors
//! and does not act on the consent prompts' answers.

use std::path::Path;
use std::sync::Arc;

use egui::{Event, Key, Modifiers, Pos2, Rect};
use freminal_common::config::Config;
use freminal_common::keybindings::KeyAction;
use freminal_terminal_emulator::io::InputEvent;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_windowing::{
    EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, RawKeyEvent,
    SideModifiers, WindowId,
};
use winit::keyboard::{Key as WinitKey, KeyCode, KeyLocation, NamedKey, PhysicalKey, SmolStr};

use super::FreminalGui;
use super::app_impl::TabBarVisibility;
use super::chrome_damage::{MenuDropdown, TabBarDragState, TabBarPopup};
use super::command_history::{
    HistorySources, PaletteAction, show_command_history_palette, submit_command_text,
};
use super::consent::ConsentOutcome;
use super::frame_drain::WindowFocus;
use super::geometry_interop;
use super::menu_bar_visibility::MenuBarVisibility;
use super::pane_grid::tab_pane_layout;
use super::panes::{PaneId, PaneIdGenerator, SplitDirection};
use super::preset_picker::PresetPickerOutcome;
use super::program_status_watch::{ProgramStatusLook, refresh_program_status};
use super::renderer::gpu::WindowFill;
use super::terminal::SplitBorderHover;
use super::terminal::input::deliver_pending_raw_keys;
use super::test_support::{
    ShowHarness, WindowPanes, gui_with_layout_library, pane_with_input_rx, tap,
};
use super::toast::ToastFrameResources;
use super::window::PerWindowState;
use super::window_overlay::{
    KeyboardOwner, KeyboardSamples, PaneSurface, TabDrag, TerminalHold, focus_pressed_surface,
};

/// Which way a physical key is going.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyStroke {
    Press,
    Repeat,
    Release,
}

/// What a [`TestKey`] means in the layout.
#[derive(Debug, Clone, Copy)]
enum Meaning {
    /// A named key, and the control character the windowing layer gives as
    /// its text while it is down. egui sends no text event for it.
    Named(NamedKey, &'static str),
    /// An unshifted letter, which egui also sends as typed text.
    Letter(char),
}

/// A physical key, described as far as its egui events and its key record
/// need.
#[derive(Debug, Clone, Copy)]
pub(super) struct TestKey {
    code: KeyCode,
    key: Key,
    meaning: Meaning,
}

impl TestKey {
    pub(super) const ENTER: Self = Self {
        code: KeyCode::Enter,
        key: Key::Enter,
        meaning: Meaning::Named(NamedKey::Enter, "\r"),
    };

    pub(super) const ESCAPE: Self = Self {
        code: KeyCode::Escape,
        key: Key::Escape,
        meaning: Meaning::Named(NamedKey::Escape, "\u{1b}"),
    };

    /// The key that types the lowercase letter `letter`.
    #[track_caller]
    pub(super) fn letter(letter: char) -> Self {
        const CODES: [KeyCode; 26] = [
            KeyCode::KeyA,
            KeyCode::KeyB,
            KeyCode::KeyC,
            KeyCode::KeyD,
            KeyCode::KeyE,
            KeyCode::KeyF,
            KeyCode::KeyG,
            KeyCode::KeyH,
            KeyCode::KeyI,
            KeyCode::KeyJ,
            KeyCode::KeyK,
            KeyCode::KeyL,
            KeyCode::KeyM,
            KeyCode::KeyN,
            KeyCode::KeyO,
            KeyCode::KeyP,
            KeyCode::KeyQ,
            KeyCode::KeyR,
            KeyCode::KeyS,
            KeyCode::KeyT,
            KeyCode::KeyU,
            KeyCode::KeyV,
            KeyCode::KeyW,
            KeyCode::KeyX,
            KeyCode::KeyY,
            KeyCode::KeyZ,
        ];
        let code = ('a'..='z')
            .zip(CODES)
            .find_map(|(c, code)| (c == letter).then_some(code))
            .expect("a lowercase letter");
        let key = Key::from_name(&letter.to_ascii_uppercase().to_string())
            .expect("egui names every letter");
        Self {
            code,
            key,
            meaning: Meaning::Letter(letter),
        }
    }

    /// The record of this key going `stroke`, queued when `queued_at` events
    /// were in the frame, with no event of its own yet.
    fn record(self, stroke: KeyStroke, queued_at: EventIndex) -> KeyRecord {
        let (logical_key, typed) = match self.meaning {
            Meaning::Named(named, typed) => (WinitKey::Named(named), SmolStr::new(typed)),
            Meaning::Letter(letter) => {
                let typed = SmolStr::new(letter.to_string());
                (WinitKey::Character(typed.clone()), typed)
            }
        };
        let (transition, repeat, text) = match stroke {
            KeyStroke::Press => (KeyTransition::Press, KeyRepeat::First, Some(typed)),
            KeyStroke::Repeat => (KeyTransition::Press, KeyRepeat::Repeat, Some(typed)),
            // A release types nothing.
            KeyStroke::Release => (KeyTransition::Release, KeyRepeat::First, None),
        };
        KeyRecord {
            physical_key: PhysicalKey::Code(self.code),
            location: KeyLocation::Standard,
            key_without_modifiers: logical_key.clone(),
            logical_key,
            text_with_all_modifiers: text.clone(),
            text,
            transition,
            repeat,
            origin: KeyOrigin::Physical,
            sides: SideModifiers::default(),
            emitted: EmittedEvents::default(),
            queued_at,
        }
    }

    /// Append the egui events of this key going `stroke`, and return the
    /// record that names them.
    fn push_events(self, stroke: KeyStroke, events: &mut Vec<Event>) -> KeyRecord {
        let first = events.len();
        let mut record = self.record(stroke, EventIndex::new(first));
        events.push(Event::Key {
            key: self.key,
            physical_key: Some(self.key),
            pressed: stroke != KeyStroke::Release,
            repeat: stroke == KeyStroke::Repeat,
            modifiers: Modifiers::NONE,
        });
        record.emitted.key = Some(EventIndex::new(first));
        if let Meaning::Letter(letter) = self.meaning
            && stroke != KeyStroke::Release
        {
            record.emitted.text = Some(EventIndex::new(events.len()));
            events.push(Event::Text(letter.to_string()));
        }
        record
    }
}

/// One send of key input to a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Sent {
    /// Bytes sent as typing.
    Typed(Vec<u8>),
    /// Bytes sent as a report of a key that types nothing, such as a release.
    Report(Vec<u8>),
}

const SCREEN: Rect = Rect::from_min_max(Pos2::ZERO, egui::pos2(1200.0, 800.0));

pub(super) fn window_id() -> WindowId {
    WindowId::for_test(1)
}

/// Whether the actions a frame queues are carried out. Many of them must
/// not be in a test: they start programs, quit or write files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Queued {
    Applied,
    Recorded,
}

/// What one frame did.
pub(super) struct Ran {
    /// The actions queued as menu actions.
    pub(super) queued: Vec<KeyAction>,
    /// What the preset list asked for.
    pub(super) preset: PresetPickerOutcome,
    /// What the consent prompts answered.
    pub(super) consent: ConsentOutcome,
    /// Every text painted, and where its middle is.
    pub(super) texts: Vec<(String, Pos2)>,
}

impl Ran {
    #[track_caller]
    pub(super) fn at(&self, label: &str) -> Pos2 {
        self.texts
            .iter()
            .find(|(text, _)| text == label)
            .map_or_else(
                || panic!("{label} is not painted: {:?}", self.texts),
                |&(_, at)| at,
            )
    }

    pub(super) fn shows(&self, label: &str) -> bool {
        self.texts.iter().any(|(text, _)| text == label)
    }
}

/// One window drawn frame by frame, in the order `App::update` does it.
pub(super) struct Live {
    pub(super) ctx: egui::Context,
    pub(super) gui: FreminalGui,
    pub(super) win: PerWindowState,
    pub(super) panes: WindowPanes,
    pub(super) queued: Queued,
    /// Samples to report over what the menu bar and tab bar drew.
    pub(super) menu: MenuDropdown,
    pub(super) tab_popup: TabBarPopup,
    time: f64,
    /// The app's layout library, so that saving a layout writes nowhere else.
    layout_library: tempfile::TempDir,
}

impl Live {
    pub(super) fn new(tabs: u64) -> Self {
        let (mut gui, mut panes, layout_library) =
            gui_with_layout_library(&Config::default(), &[tabs]);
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
            layout_library,
        };
        live.settle();
        live
    }

    /// A window of one tab split into two panes, the first focused.
    pub(super) fn split() -> Self {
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

    pub(super) fn frame(&mut self, events: Vec<Event>) -> Ran {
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
            win.resolve_key_pass(ui.ctx());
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
            let mut confirmed_layout_name = None;
            egui::CentralPanel::default().show(ui, |ui| {
                confirmed_layout_name = gui.show_save_layout_prompt(ui.ctx(), win);
                preset = gui.show_preset_picker(
                    ui.ctx(),
                    win,
                    preset_cover.with_drag(drag),
                    menu,
                    popup,
                );
                gui.show_layout_picker(ui.ctx(), win, layout_cover.with_drag(drag), menu, popup);
                gui.show_command_palette(ui.ctx(), win, palette_cover.with_drag(drag), menu, popup);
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
            if let Some(name) = confirmed_layout_name {
                gui.save_layout_to_library(&name, win);
            }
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
    pub(super) fn settle(&mut self) -> Ran {
        for _ in 0..3 {
            self.frame(Vec::new());
        }
        self.frame(Vec::new())
    }

    pub(super) fn click(&mut self, at: Pos2) -> Ran {
        self.frame(vec![Event::PointerMoved(at)]);
        self.frame(vec![button(at, true)]);
        self.frame(vec![button(at, false)])
    }

    /// What every pane's program has been sent as typing since the last
    /// call.
    pub(super) fn typed_to_panes(&self) -> Vec<u8> {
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

    /// Where [`Self::new`] put the app's layout library.
    pub(super) fn layout_library(&self) -> &Path {
        self.layout_library.path()
    }

    /// Send one physical key in a frame of its own.
    pub(super) fn stroke(&mut self, key: TestKey, stroke: KeyStroke) -> Ran {
        self.strokes(&[(key, stroke)])
    }

    /// Send several physical keys in one frame, in order, each as the egui
    /// events it produces and the record the windowing layer queues with them.
    pub(super) fn strokes(&mut self, strokes: &[(TestKey, KeyStroke)]) -> Ran {
        let mut events = Vec::new();
        for &(key, stroke) in strokes {
            let record = key.push_events(stroke, &mut events);
            self.win.pending_key_records.push(record);
        }
        self.frame(events)
    }

    /// Queue keypad `Enter`, which egui never sees, for the next frame to
    /// deliver.
    pub(super) fn queue_keypad_enter(&mut self, stroke: KeyStroke) {
        self.queue_keypad_enter_at(stroke, 0);
    }

    /// [`Self::queue_keypad_enter`], as queued when `events_before` events
    /// were in that frame.
    pub(super) fn queue_keypad_enter_at(&mut self, stroke: KeyStroke, events_before: usize) {
        let mut record = TestKey::ENTER.record(stroke, EventIndex::new(events_before));
        record.physical_key = PhysicalKey::Code(KeyCode::NumpadEnter);
        record.location = KeyLocation::Numpad;
        self.win.pending_raw_keys.push(RawKeyEvent { record });
    }

    /// Make the focused pane's program the one that printed `output`, so that
    /// its keys are encoded under the modes it asked for.
    pub(super) fn program_prints(&mut self, output: &[u8]) {
        let snapshot = ShowHarness::new().feed(output);
        self.win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("the tab has an active pane")
            .arc_swap
            .store(Arc::new(snapshot));
        self.settle();
    }

    /// Every key every pane's program has been sent since the last call, one
    /// entry per send, pane by pane.
    pub(super) fn keys_sent(&self) -> Vec<Sent> {
        self.panes
            .iter()
            .flat_map(|(_, rx)| rx.try_iter())
            .filter_map(|event| match event {
                InputEvent::Key(bytes) => Some(Sent::Typed(bytes)),
                InputEvent::KeyReport(bytes) => Some(Sent::Report(bytes)),
                _ => None,
            })
            .collect()
    }

    pub(super) fn focused(&self) -> PaneId {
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
            .show(ui, |ui| gui.show_menu_bar(ui, win, window_id()))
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
            .show(ui, |ui| gui.show_tab_bar(win, ui, status_look))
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
    keyboard: KeyboardOwner,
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
                WindowFocus::Focused,
                id,
                None,
                &[],
                &present,
                SplitBorderHover::Clear,
                &mut pane.life,
                keyboard.input_of(id, PaneSurface::SearchBar),
            )
        });
        deferred.extend(shown.inner.deferred_actions);
        if id == active && !win.pending_raw_keys.is_empty() {
            let _ = deliver_pending_raw_keys(
                win.terminal_widget.raw_key_queue(&mut win.pending_raw_keys),
                pane.render_cache.raw_key_suppression(&pane.view_state),
                &pane.input_tx,
                &snap,
                &[],
                gui.config.keyboard.macos_option_as_alt,
                &mut pane.life,
            );
        }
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

pub(super) fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

pub(super) fn key(key: Key, pressed: bool) -> Event {
    Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

pub(super) fn text(typed: &str) -> Event {
    Event::Text(typed.to_owned())
}

/// `typed` and a press of `Enter`, in one frame.
pub(super) fn text_and_enter(typed: &str) -> Vec<Event> {
    let mut events = vec![text(typed)];
    events.extend(tap(Key::Enter));
    events
}

/// Open a list as its action does, with no frame drawn since.
pub(super) fn open_unsettled(live: &mut Live, action: KeyAction) {
    live.typed_to_panes();
    live.gui
        .apply_deferred_action(action, &mut live.win, window_id());
}

/// Everything every pane's program has been sent since the last call.
pub(super) fn sent_to_panes(live: &Live) -> Vec<u8> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::keybindings::{BindingKey, BindingModifiers, KeyCombo};

    /// A window with nothing open whose program printed `output`.
    fn running(output: &[u8]) -> Live {
        let mut live = Live::new(1);
        live.program_prints(output);
        assert_eq!(live.keys_sent(), [], "setup: nothing has been typed");
        live
    }

    /// Hold `Enter` for one repeat and let it go.
    fn press_repeat_release(live: &mut Live) {
        for stroke in [KeyStroke::Press, KeyStroke::Repeat, KeyStroke::Release] {
            live.stroke(TestKey::ENTER, stroke);
        }
    }

    fn typed(bytes: &[u8]) -> Sent {
        Sent::Typed(bytes.to_vec())
    }

    fn report(bytes: &[u8]) -> Sent {
        Sent::Report(bytes.to_vec())
    }

    #[test]
    fn a_legacy_program_is_sent_a_held_enter_and_not_its_release() {
        let mut live = running(b"");
        press_repeat_release(&mut live);
        assert_eq!(live.keys_sent(), [typed(b"\r"), typed(b"\r")]);
    }

    #[test]
    fn a_program_asking_for_event_types_is_sent_press_repeat_and_release() {
        // All keys as escape codes, with event types.
        let mut live = running(b"\x1b[=10;1u");
        press_repeat_release(&mut live);
        assert_eq!(
            live.keys_sent(),
            [
                typed(b"\x1b[13u"),
                typed(b"\x1b[13;1:2u"),
                report(b"\x1b[13;1:3u"),
            ]
        );
    }

    #[test]
    fn a_letter_press_is_sent_once() {
        let mut live = running(b"");
        live.stroke(TestKey::letter('a'), KeyStroke::Press);
        assert_eq!(live.keys_sent(), [typed(b"a")]);
    }

    #[test]
    fn keys_sent_in_one_frame_are_each_matched_to_their_own_events() {
        let mut live = running(b"\x1b[=10;1u");
        live.strokes(&[
            (TestKey::letter('a'), KeyStroke::Press),
            (TestKey::ESCAPE, KeyStroke::Press),
            (TestKey::letter('a'), KeyStroke::Release),
        ]);
        assert_eq!(
            live.keys_sent(),
            [
                typed(b"\x1b[97u"),
                typed(b"\x1b[27u"),
                report(b"\x1b[97;1:3u"),
            ]
        );
    }

    #[test]
    fn a_queued_keypad_enter_is_delivered_by_the_next_frame() {
        let mut live = running(b"");
        live.queue_keypad_enter(KeyStroke::Press);
        live.frame(Vec::new());
        assert_eq!(live.keys_sent(), [typed(b"\r")]);
    }

    /// The names of the files in the window's layout library.
    fn saved_layouts(live: &Live) -> Vec<std::ffi::OsString> {
        std::fs::read_dir(live.layout_library())
            .expect("the library is there")
            .map(|entry| entry.expect("a readable entry").file_name())
            .collect()
    }

    // The prompt is an egui widget, so this goes by the events of each stroke
    // and not by the key records.
    #[test]
    fn a_confirmed_layout_name_is_saved_in_the_tests_own_library() {
        let mut live = Live::new(1);
        open_unsettled(&mut live, KeyAction::SaveLayout);
        live.settle();
        for letter in ['d', 'e', 'v'] {
            live.stroke(TestKey::letter(letter), KeyStroke::Press);
            live.stroke(TestKey::letter(letter), KeyStroke::Release);
        }
        live.stroke(TestKey::ENTER, KeyStroke::Release);
        assert_eq!(saved_layouts(&live), Vec::<std::ffi::OsString>::new());
        live.stroke(TestKey::ENTER, KeyStroke::Press);
        assert_eq!(saved_layouts(&live), ["dev.toml"]);
    }

    /// A record of the left Super key, which egui has no event for.
    fn super_press() -> KeyRecord {
        let mut record = TestKey::ENTER.record(KeyStroke::Press, EventIndex::new(0));
        record.physical_key = PhysicalKey::Code(KeyCode::SuperLeft);
        record.logical_key = WinitKey::Named(NamedKey::Super);
        record.key_without_modifiers = record.logical_key.clone();
        record.text = None;
        record.text_with_all_modifiers = None;
        record.sides.super_key = freminal_windowing::ModifierSide::Left;
        record
    }

    fn ctrl_wheel_up() -> Event {
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Line,
            delta: egui::vec2(0.0, 1.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::CTRL,
        }
    }

    // Ctrl+Super+wheel is not the zoom gesture, under the search bar as in a
    // plain terminal.
    #[test]
    fn a_wheel_with_super_held_does_not_zoom() {
        for surface in [None, Some(PaneSurface::SearchBar)] {
            let mut live = Live::new(1);
            if let Some(surface) = surface {
                let tab = live.win.tabs.active_tab_mut();
                let pane = tab.active_pane_mut().expect("the tab has an active pane");
                surface.open(&mut pane.view_state);
                live.settle();
            }
            let zoom = |live: &Live| {
                let pane = live.win.tabs.active_tab().active_pane();
                pane.expect("the tab has an active pane")
                    .view_state
                    .zoom_delta
            };
            live.frame(vec![ctrl_wheel_up()]);
            assert!(zoom(&live) > 0.0, "setup: Ctrl+wheel zooms: {surface:?}");
            let before = zoom(&live);
            live.win.pending_key_records.push(super_press());
            live.frame(vec![ctrl_wheel_up()]);
            assert!(
                (zoom(&live) - before).abs() < f32::EPSILON,
                "Super is held: {surface:?}"
            );
        }
    }

    /// What can hold the terminals back and then close.
    #[derive(Debug, Clone, Copy)]
    enum Surface {
        /// A list or a dialog, opened as its action opens it.
        Action(KeyAction),
        /// A surface of the focused pane.
        Pane(PaneSurface),
    }

    const PALETTE: Surface = Surface::Action(KeyAction::OpenCommandPalette);
    const PRESETS: Surface = Surface::Action(KeyAction::NewTabWithPreset);
    const LAYOUTS: Surface = Surface::Action(KeyAction::LoadLayout);
    const SAVE_LAYOUT: Surface = Surface::Action(KeyAction::SaveLayout);
    const RENAME: Surface = Surface::Action(KeyAction::RenameTab);
    const GROUP: Surface = Surface::Action(KeyAction::AddTabToNewGroup);
    const SEARCH: Surface = Surface::Pane(PaneSurface::SearchBar);
    const HISTORY: Surface = Surface::Pane(PaneSurface::CommandHistory);

    /// Every surface `Escape` closes.
    const ESCAPE_CLOSES: [Surface; 8] = [
        PALETTE,
        PRESETS,
        LAYOUTS,
        SAVE_LAYOUT,
        RENAME,
        GROUP,
        SEARCH,
        HISTORY,
    ];

    /// Every surface `Enter` closes.
    const ENTER_CLOSES: [Surface; 5] = [PALETTE, PRESETS, RENAME, GROUP, HISTORY];

    /// No event types, and every key as an escape code with event types.
    const PROGRAMS: [&[u8]; 2] = [b"", b"\x1b[=10;1u"];

    fn is_open(live: &Live) -> bool {
        let tab = live.win.tabs.active_tab();
        let view = &tab.active_pane().expect("an active pane").view_state;
        live.gui.modal_open(&live.win) || view.search_state.is_open || view.command_history.is_open
    }

    /// A window whose program printed `output`, with `surface` open.
    fn under(surface: Surface, output: &[u8]) -> Live {
        // Two tabs, so that the tab bar is there to rename in.
        let mut live = Live::new(2);
        live.program_prints(output);
        // A list's answer must not start a program or write a file.
        live.queued = Queued::Recorded;
        live.gui
            .config
            .presets
            .by_name
            .insert("dim".to_owned(), freminal_common::preset::Preset::default());
        match surface {
            Surface::Action(action) => open_unsettled(&mut live, action),
            Surface::Pane(pane_surface) => {
                let tab = live.win.tabs.active_tab_mut();
                let pane = tab.active_pane_mut().expect("an active pane");
                pane_surface.open(&mut pane.view_state);
            }
        }
        live.settle();
        assert!(is_open(&live), "setup: {surface:?} is open");
        assert_eq!(live.keys_sent(), [], "setup: {surface:?}");
        live
    }

    /// Hold `key` down until past the frame it closes `surface` in, let it go,
    /// and press it again. The program is sent `answer` and then only the
    /// second press, as `again`.
    fn held_key_closes(
        surface: Surface,
        program: &[u8],
        key: TestKey,
        answer: &[Sent],
        again: &[u8],
    ) {
        let context = format!("{surface:?}, program printed {program:?}");
        let mut live = under(surface, program);
        live.stroke(key, KeyStroke::Press);
        assert!(!is_open(&live), "setup: the key closes it: {context}");
        for _ in 0..4 {
            live.stroke(key, KeyStroke::Repeat);
        }
        live.stroke(key, KeyStroke::Release);
        assert_eq!(live.keys_sent(), answer, "held: {context}");
        live.stroke(key, KeyStroke::Press);
        assert_eq!(live.keys_sent(), [typed(again)], "again: {context}");
    }

    #[test]
    fn the_escape_that_closes_a_surface_is_never_the_programs() {
        let [legacy, events] = PROGRAMS;
        for surface in ESCAPE_CLOSES {
            held_key_closes(surface, legacy, TestKey::ESCAPE, &[], b"\x1b");
            held_key_closes(surface, events, TestKey::ESCAPE, &[], b"\x1b[27u");
        }
    }

    // A repeated `Enter` after the history list would run the command it
    // inserted.
    #[test]
    fn the_enter_that_closes_a_surface_is_never_the_programs() {
        let [legacy, events] = PROGRAMS;
        for surface in ENTER_CLOSES {
            let answer = match surface {
                Surface::Pane(PaneSurface::CommandHistory) => vec![typed(b"ls")],
                _ => Vec::new(),
            };
            held_key_closes(surface, legacy, TestKey::ENTER, &answer, b"\r");
            held_key_closes(surface, events, TestKey::ENTER, &answer, b"\x1b[13u");
        }
    }

    #[test]
    fn a_press_after_a_lost_release_is_sent_with_its_repeats() {
        for surface in ESCAPE_CLOSES {
            let mut live = under(surface, b"");
            live.stroke(TestKey::ESCAPE, KeyStroke::Press);
            live.settle();
            assert_eq!(live.keys_sent(), [], "{surface:?}");
            live.stroke(TestKey::ESCAPE, KeyStroke::Press);
            live.stroke(TestKey::ESCAPE, KeyStroke::Repeat);
            assert_eq!(
                live.keys_sent(),
                [typed(b"\x1b"), typed(b"\x1b")],
                "{surface:?}"
            );
        }
    }

    // A key the program saw pressed stays the program's while a surface comes
    // and goes above it.
    #[test]
    fn a_key_held_through_a_surface_keeps_repeating_after_it() {
        for surface in ["about window", "command palette"] {
            let mut live = running(b"\x1b[=10;1u");
            let a = TestKey::letter('a');
            live.stroke(a, KeyStroke::Press);
            assert_eq!(live.keys_sent(), [typed(b"\x1b[97u")], "{surface}");

            if surface == "about window" {
                live.gui.about_window_open = true;
            } else {
                open_unsettled(&mut live, KeyAction::OpenCommandPalette);
            }
            live.settle();
            live.stroke(a, KeyStroke::Repeat);
            assert_eq!(live.keys_sent(), [], "under the {surface}");

            if surface == "about window" {
                live.gui.about_window_open = false;
            } else {
                live.stroke(TestKey::ESCAPE, KeyStroke::Press);
                live.stroke(TestKey::ESCAPE, KeyStroke::Release);
            }
            live.settle();
            assert!(!is_open(&live), "setup: the {surface} closed");
            live.stroke(a, KeyStroke::Repeat);
            live.stroke(a, KeyStroke::Release);
            assert_eq!(
                live.keys_sent(),
                [typed(b"\x1b[97;1:2u"), report(b"\x1b[97;1:3u")],
                "after the {surface}"
            );
        }
    }

    /// When the window loses focus and gets it back.
    #[derive(Debug, Clone, Copy)]
    enum FocusLoss {
        Never,
        UnderTheSurface,
        AfterItCloses,
    }

    // The release of a key held while the window lost focus goes to another
    // window, so what was remembered of it is forgotten.
    #[test]
    fn losing_focus_forgets_a_withheld_key() {
        for (loss, expected) in [
            (FocusLoss::Never, Vec::new()),
            (FocusLoss::UnderTheSurface, vec![typed(b"a")]),
            (FocusLoss::AfterItCloses, vec![typed(b"a")]),
        ] {
            let mut live = running(b"");
            let a = TestKey::letter('a');
            let lose_focus = |live: &mut Live| {
                live.frame(vec![Event::WindowFocused(false)]);
                live.frame(vec![Event::WindowFocused(true)]);
            };
            live.gui.about_window_open = true;
            live.settle();
            live.stroke(a, KeyStroke::Press);
            if matches!(loss, FocusLoss::UnderTheSurface) {
                lose_focus(&mut live);
            }
            live.gui.about_window_open = false;
            live.settle();
            if matches!(loss, FocusLoss::AfterItCloses) {
                lose_focus(&mut live);
            }
            assert_eq!(live.keys_sent(), [], "setup: {loss:?}");
            live.stroke(a, KeyStroke::Repeat);
            assert_eq!(live.keys_sent(), expected, "{loss:?}");
        }
    }

    // A key already down when the window gains focus has no press to see.
    #[test]
    fn a_key_first_seen_repeating_is_sent() {
        let mut live = running(b"\x1b[=10;1u");
        let a = TestKey::letter('a');
        live.stroke(a, KeyStroke::Repeat);
        live.stroke(a, KeyStroke::Release);
        assert_eq!(
            live.keys_sent(),
            [typed(b"\x1b[97;1:2u"), report(b"\x1b[97;1:3u")]
        );
    }

    /// A window where the `a` key alone zooms in.
    fn with_a_bound(output: &[u8]) -> Live {
        let mut live = running(output);
        let combo = KeyCombo::new(BindingKey::A, BindingModifiers::NONE);
        let _ = live.gui.binding_map.bind(combo, KeyAction::ZoomIn);
        live
    }

    fn zoom(live: &Live) -> f32 {
        let pane = live.win.tabs.active_tab().active_pane();
        pane.expect("an active pane").view_state.zoom_delta
    }

    #[test]
    fn a_bound_keys_release_is_dropped_after_a_surface_came_and_went() {
        let mut live = with_a_bound(b"\x1b[=10;1u");
        let a = TestKey::letter('a');
        live.stroke(a, KeyStroke::Press);
        assert!(zoom(&live) > 0.0, "setup: the key is bound");
        live.gui.about_window_open = true;
        live.settle();
        live.gui.about_window_open = false;
        live.settle();
        live.stroke(a, KeyStroke::Release);
        assert_eq!(live.keys_sent(), []);
    }

    #[test]
    fn a_shortcut_pressed_under_a_surface_does_not_run_when_it_repeats_after() {
        let mut live = with_a_bound(b"");
        let a = TestKey::letter('a');
        live.gui.about_window_open = true;
        live.settle();
        live.stroke(a, KeyStroke::Press);
        live.gui.about_window_open = false;
        live.settle();
        live.stroke(a, KeyStroke::Repeat);
        assert!(zoom(&live).abs() < f32::EPSILON, "the action did not run");
        assert_eq!(live.keys_sent(), []);
        live.stroke(a, KeyStroke::Release);
        live.stroke(a, KeyStroke::Press);
        assert!(zoom(&live) > 0.0, "a fresh press runs it");
    }

    #[test]
    fn a_keypad_enter_in_the_frame_escape_closes_the_search_bar_is_not_sent() {
        let mut live = under(SEARCH, b"");
        live.queue_keypad_enter(KeyStroke::Press);
        live.stroke(TestKey::ESCAPE, KeyStroke::Press);
        assert!(!is_open(&live), "setup: Escape closes the search bar");
        assert_eq!(live.keys_sent(), []);
    }

    // The history list is left open by the terminal's frame and closes when it
    // is drawn, and the other surfaces hold every terminal back.
    #[test]
    fn a_keypad_enter_in_the_frame_escape_closes_a_list_or_dialog_is_not_sent() {
        for surface in ESCAPE_CLOSES {
            if matches!(surface, Surface::Pane(PaneSurface::SearchBar)) {
                continue;
            }
            let mut live = under(surface, b"");
            live.queue_keypad_enter(KeyStroke::Press);
            live.stroke(TestKey::ESCAPE, KeyStroke::Press);
            assert!(!is_open(&live), "setup: Escape closes {surface:?}");
            assert_eq!(live.keys_sent(), [], "{surface:?}");
        }
    }

    #[test]
    fn a_keypad_enter_in_the_frame_enter_closes_the_history_list_is_not_sent() {
        let mut live = under(HISTORY, b"");
        live.queue_keypad_enter(KeyStroke::Press);
        live.stroke(TestKey::ENTER, KeyStroke::Press);
        assert!(!is_open(&live), "setup: Enter closes the history list");
        assert_eq!(live.keys_sent(), [typed(b"ls")]);
    }

    fn context_menu_open(live: &Live) -> bool {
        let pane = live.win.tabs.active_tab().active_pane();
        pane.expect("an active pane")
            .view_state
            .context_menu_pos
            .is_some()
    }

    /// How the right-click menu is closed.
    #[derive(Debug, Clone, Copy)]
    enum MenuClose {
        ClickOutside,
        ClickEntry,
    }

    /// A window whose right-click menu has been closed by a click, with keypad
    /// `Enter` queued in the frame that closes it.
    fn keypad_enter_as_the_menu_closes(close: MenuClose) -> Live {
        let mut live = running(b"");
        live.win
            .tabs
            .active_tab_mut()
            .active_pane_mut()
            .expect("an active pane")
            .view_state
            .context_menu_pos = Some(egui::pos2(300.0, 300.0));
        let shown = live.settle();
        let at = match close {
            MenuClose::ClickOutside => egui::pos2(900.0, 700.0),
            MenuClose::ClickEntry => shown.at("Select All"),
        };
        live.frame(vec![Event::PointerMoved(at)]);
        live.frame(vec![button(at, true)]);
        assert!(context_menu_open(&live), "setup: open until the release");
        assert_eq!(live.keys_sent(), [], "setup: {close:?}");
        live.queue_keypad_enter(KeyStroke::Press);
        live.frame(vec![button(at, false)]);
        assert!(!context_menu_open(&live), "setup: {close:?} closes it");
        live
    }

    #[test]
    fn a_keypad_enter_in_the_frame_a_click_closes_the_right_click_menu_is_not_sent() {
        for close in [MenuClose::ClickOutside, MenuClose::ClickEntry] {
            let live = keypad_enter_as_the_menu_closes(close);
            assert_eq!(live.keys_sent(), [], "{close:?}");
        }
    }

    #[test]
    fn a_keypad_enter_in_the_frame_a_right_click_opens_the_menu_is_not_sent() {
        let mut live = running(b"");
        let at = egui::pos2(300.0, 300.0);
        live.frame(vec![Event::PointerMoved(at)]);
        assert!(!context_menu_open(&live), "setup: no menu yet");
        live.queue_keypad_enter(KeyStroke::Press);
        live.frame(vec![Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed: true,
            modifiers: Modifiers::NONE,
        }]);
        assert!(context_menu_open(&live), "setup: the right-click opens it");
        assert_eq!(live.keys_sent(), []);
    }

    #[test]
    fn a_keypad_enter_after_the_search_bar_has_closed_is_sent() {
        let mut live = under(SEARCH, b"");
        live.stroke(TestKey::ESCAPE, KeyStroke::Press);
        assert!(!is_open(&live), "setup: Escape closes the search bar");
        live.queue_keypad_enter(KeyStroke::Press);
        live.frame(Vec::new());
        assert_eq!(live.keys_sent(), [typed(b"\r")]);
    }

    #[test]
    fn a_keypad_enter_after_the_right_click_menu_has_closed_is_sent() {
        for close in [MenuClose::ClickOutside, MenuClose::ClickEntry] {
            let mut live = keypad_enter_as_the_menu_closes(close);
            live.keys_sent();
            live.queue_keypad_enter(KeyStroke::Press);
            live.frame(Vec::new());
            assert_eq!(live.keys_sent(), [typed(b"\r")], "{close:?}");
        }
    }

    /// Queue keypad `Enter` going `stroke` and draw the frame that takes it.
    fn keypad(live: &mut Live, stroke: KeyStroke) {
        live.queue_keypad_enter(stroke);
        live.frame(Vec::new());
    }

    /// Whether keypad `Enter` goes down before the frame that closes the
    /// surface, or in that frame.
    #[derive(Debug, Clone, Copy)]
    enum KeypadDown {
        WhileOpen,
        AsItCloses,
    }

    #[test]
    fn a_keypad_enter_held_as_a_surface_closes_is_never_the_programs() {
        let [legacy, events] = PROGRAMS;
        let mut failures = Vec::new();
        for surface in ESCAPE_CLOSES {
            for down in [KeypadDown::WhileOpen, KeypadDown::AsItCloses] {
                for (program, again) in [(legacy, &b"\r"[..]), (events, &b"\x1b[57414u"[..])] {
                    let context = format!("{surface:?}, {down:?}, program printed {program:?}");
                    let mut live = under(surface, program);
                    match down {
                        KeypadDown::WhileOpen => keypad(&mut live, KeyStroke::Press),
                        KeypadDown::AsItCloses => live.queue_keypad_enter(KeyStroke::Press),
                    }
                    live.stroke(TestKey::ESCAPE, KeyStroke::Press);
                    assert!(!is_open(&live), "setup: Escape closes it: {context}");
                    live.stroke(TestKey::ESCAPE, KeyStroke::Release);
                    for _ in 0..4 {
                        keypad(&mut live, KeyStroke::Repeat);
                    }
                    keypad(&mut live, KeyStroke::Release);
                    let held = live.keys_sent();
                    if !held.is_empty() {
                        failures.push(format!("held: {context}: {held:?}"));
                    }
                    keypad(&mut live, KeyStroke::Press);
                    assert_eq!(live.keys_sent(), [typed(again)], "again: {context}");
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn a_keypad_enter_held_as_enter_closes_the_history_list_is_never_the_programs() {
        for down in [KeypadDown::WhileOpen, KeypadDown::AsItCloses] {
            let mut live = under(HISTORY, b"");
            match down {
                KeypadDown::WhileOpen => keypad(&mut live, KeyStroke::Press),
                KeypadDown::AsItCloses => live.queue_keypad_enter(KeyStroke::Press),
            }
            live.stroke(TestKey::ENTER, KeyStroke::Press);
            assert!(!is_open(&live), "setup: Enter closes the history list");
            live.stroke(TestKey::ENTER, KeyStroke::Release);
            for _ in 0..4 {
                keypad(&mut live, KeyStroke::Repeat);
            }
            keypad(&mut live, KeyStroke::Release);
            assert_eq!(live.keys_sent(), [typed(b"ls")], "{down:?}");
        }
    }

    #[test]
    fn a_keypad_press_after_a_lost_release_is_sent_with_its_repeats() {
        for surface in ESCAPE_CLOSES {
            let mut live = under(surface, b"");
            keypad(&mut live, KeyStroke::Press);
            live.stroke(TestKey::ESCAPE, KeyStroke::Press);
            live.stroke(TestKey::ESCAPE, KeyStroke::Release);
            live.settle();
            assert_eq!(live.keys_sent(), [], "{surface:?}");
            keypad(&mut live, KeyStroke::Press);
            keypad(&mut live, KeyStroke::Repeat);
            assert_eq!(
                live.keys_sent(),
                [typed(b"\r"), typed(b"\r")],
                "{surface:?}"
            );
        }
    }

    #[test]
    fn a_keypad_key_held_through_a_surface_keeps_repeating_after_it() {
        for surface in ["about window", "command palette"] {
            let mut live = running(b"\x1b[=10;1u");
            keypad(&mut live, KeyStroke::Press);
            assert_eq!(live.keys_sent(), [typed(b"\x1b[57414u")], "{surface}");

            if surface == "about window" {
                live.gui.about_window_open = true;
            } else {
                open_unsettled(&mut live, KeyAction::OpenCommandPalette);
            }
            live.settle();
            keypad(&mut live, KeyStroke::Repeat);
            assert_eq!(live.keys_sent(), [], "under the {surface}");

            if surface == "about window" {
                live.gui.about_window_open = false;
            } else {
                live.stroke(TestKey::ESCAPE, KeyStroke::Press);
                live.stroke(TestKey::ESCAPE, KeyStroke::Release);
            }
            live.settle();
            assert!(!is_open(&live), "setup: the {surface} closed");
            keypad(&mut live, KeyStroke::Repeat);
            keypad(&mut live, KeyStroke::Release);
            assert_eq!(
                live.keys_sent(),
                [typed(b"\x1b[57414;1:2u"), report(b"\x1b[57414;1:3u")],
                "after the {surface}"
            );
        }
    }

    // A key already down when the window gains focus has no press to see.
    #[test]
    fn a_keypad_key_first_seen_repeating_is_sent() {
        let mut live = running(b"\x1b[=10;1u");
        keypad(&mut live, KeyStroke::Repeat);
        keypad(&mut live, KeyStroke::Release);
        assert_eq!(
            live.keys_sent(),
            [typed(b"\x1b[57414;1:2u"), report(b"\x1b[57414;1:3u")]
        );
    }

    #[test]
    fn losing_focus_forgets_a_withheld_keypad_key() {
        for (loss, expected) in [
            (FocusLoss::Never, Vec::new()),
            (FocusLoss::UnderTheSurface, vec![typed(b"\r")]),
            (FocusLoss::AfterItCloses, vec![typed(b"\r")]),
        ] {
            let mut live = running(b"");
            let lose_focus = |live: &mut Live| {
                live.frame(vec![Event::WindowFocused(false)]);
                live.frame(vec![Event::WindowFocused(true)]);
            };
            live.gui.about_window_open = true;
            live.settle();
            keypad(&mut live, KeyStroke::Press);
            if matches!(loss, FocusLoss::UnderTheSurface) {
                lose_focus(&mut live);
            }
            live.gui.about_window_open = false;
            live.settle();
            if matches!(loss, FocusLoss::AfterItCloses) {
                lose_focus(&mut live);
            }
            assert_eq!(live.keys_sent(), [], "setup: {loss:?}");
            keypad(&mut live, KeyStroke::Repeat);
            assert_eq!(live.keys_sent(), expected, "{loss:?}");
        }
    }

    /// How the keys come to reach another program than before.
    #[derive(Debug, Clone, Copy)]
    enum MovedTo {
        AnotherPane,
        AnotherTab,
    }

    #[test]
    fn a_withheld_keypad_key_stays_withheld_in_another_pane_or_tab() {
        for moved in [MovedTo::AnotherPane, MovedTo::AnotherTab] {
            let mut live = match moved {
                MovedTo::AnotherPane => Live::split(),
                MovedTo::AnotherTab => Live::new(2),
            };
            live.gui.about_window_open = true;
            live.settle();
            keypad(&mut live, KeyStroke::Press);
            live.gui.about_window_open = false;
            live.settle();
            let before = live.focused();
            match moved {
                MovedTo::AnotherPane => {
                    let other = live.panes[1].0;
                    live.win.tabs.active_tab_mut().active_pane = other;
                }
                MovedTo::AnotherTab => live.win.tabs.switch_to(1).expect("a second tab"),
            }
            live.settle();
            assert_ne!(live.focused(), before, "setup: {moved:?}");
            keypad(&mut live, KeyStroke::Repeat);
            keypad(&mut live, KeyStroke::Release);
            assert_eq!(live.keys_sent(), [], "{moved:?}");
            keypad(&mut live, KeyStroke::Press);
            assert_eq!(live.keys_sent(), [typed(b"\r")], "{moved:?}");
        }
    }

    // Each letter is a frame of its own, from the very next one on.
    #[test]
    fn what_is_typed_from_the_frame_after_a_surface_closes_arrives_whole() {
        let mut failures = Vec::new();
        for (key, name, surfaces) in [
            (TestKey::ESCAPE, "Escape", &ESCAPE_CLOSES[..]),
            (TestKey::ENTER, "Enter", &ENTER_CLOSES[..]),
        ] {
            for &surface in surfaces {
                let context = format!("{surface:?} closed by {name}");
                let mut live = under(surface, b"");
                live.stroke(key, KeyStroke::Press);
                assert!(!is_open(&live), "setup: {context}");
                for letter in ['a', 'b', 'c'] {
                    live.stroke(TestKey::letter(letter), KeyStroke::Press);
                }
                let mut expected = vec![typed(b"a"), typed(b"b"), typed(b"c")];
                if matches!(surface, Surface::Pane(PaneSurface::CommandHistory)) && name == "Enter"
                {
                    expected.insert(0, typed(b"ls"));
                }
                let sent = live.keys_sent();
                if sent != expected {
                    failures.push(format!("{context}: {sent:?}"));
                }
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    // The very next frame is the first one the terminal is free in.
    #[test]
    fn a_key_released_in_the_frame_after_it_closes_a_surface_is_never_the_programs() {
        let [legacy, events] = PROGRAMS;
        for (key, surfaces, programs) in [
            (
                TestKey::ESCAPE,
                &ESCAPE_CLOSES[..],
                [(legacy, &b"\x1b"[..]), (events, &b"\x1b[27u"[..])],
            ),
            (
                TestKey::ENTER,
                &ENTER_CLOSES[..],
                [(legacy, &b"\r"[..]), (events, &b"\x1b[13u"[..])],
            ),
        ] {
            for &surface in surfaces {
                for (program, again) in programs {
                    let context = format!("{surface:?}, program printed {program:?}");
                    let mut live = under(surface, program);
                    live.stroke(key, KeyStroke::Press);
                    assert!(!is_open(&live), "setup: the key closes it: {context}");
                    live.stroke(key, KeyStroke::Release);
                    let answer = match (surface, key.key) {
                        (Surface::Pane(PaneSurface::CommandHistory), Key::Enter) => {
                            vec![typed(b"ls")]
                        }
                        _ => Vec::new(),
                    };
                    assert_eq!(live.keys_sent(), answer, "released: {context}");
                    live.stroke(key, KeyStroke::Press);
                    assert_eq!(live.keys_sent(), [typed(again)], "again: {context}");
                }
            }
        }
    }

    #[test]
    fn a_keypad_key_released_in_the_frame_after_a_surface_closes_is_never_the_programs() {
        let [_, events] = PROGRAMS;
        for surface in ESCAPE_CLOSES {
            let mut live = under(surface, events);
            live.queue_keypad_enter(KeyStroke::Press);
            live.stroke(TestKey::ESCAPE, KeyStroke::Press);
            assert!(!is_open(&live), "setup: Escape closes {surface:?}");
            keypad(&mut live, KeyStroke::Release);
            assert_eq!(live.keys_sent(), [], "{surface:?}");
        }
    }

    /// The program asks for every mouse event, in the SGR encoding.
    const MOUSE_REPORTS: &[u8] = b"\x1b[?1003h\x1b[?1006h";

    /// A window of two tabs, in a program that reports the mouse, with the
    /// tab group editor open. Returns what it painted.
    fn group_editor_over_mouse_reports() -> (Live, Ran) {
        let mut live = Live::new(2);
        live.program_prints(MOUSE_REPORTS);
        sent_to_panes(&live);
        live.click(egui::pos2(100.0, 700.0));
        live.settle();
        assert_eq!(
            String::from_utf8_lossy(&sent_to_panes(&live))
                .matches('<')
                .count(),
            2,
            "setup: a press and a release are reported"
        );
        open_unsettled(&mut live, KeyAction::AddTabToNewGroup);
        let shown = live.settle();
        assert!(live.win.group_editor.is_some(), "setup: it is open");
        sent_to_panes(&live);
        (live, shown)
    }

    #[test]
    fn the_click_outside_that_closes_the_group_editor_reaches_no_program() {
        let (mut live, _) = group_editor_over_mouse_reports();
        let outside = egui::pos2(900.0, 700.0);
        live.frame(vec![Event::PointerMoved(outside)]);
        live.frame(vec![button(outside, true)]);
        assert!(
            live.win.group_editor.is_none(),
            "setup: the press closes it"
        );
        live.frame(vec![button(outside, false)]);
        assert_eq!(String::from_utf8_lossy(&sent_to_panes(&live)), "");
        for letter in ['a', 'b', 'c'] {
            live.stroke(TestKey::letter(letter), KeyStroke::Press);
        }
        assert_eq!(String::from_utf8_lossy(&sent_to_panes(&live)), "abc");
    }

    fn secondary(at: Pos2, pressed: bool) -> Event {
        Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: Modifiers::NONE,
        }
    }

    // The right-click closes the editor and opens a tab's menu, in one frame
    // or in two.
    #[test]
    fn a_menu_opened_by_the_click_that_closes_the_group_editor_holds_the_terminal() {
        for frames in [1, 2] {
            let (mut live, shown) = group_editor_over_mouse_reports();
            let tab = shown.at("tab-b");
            live.frame(vec![Event::PointerMoved(tab)]);
            if frames == 1 {
                live.frame(vec![secondary(tab, true), secondary(tab, false)]);
            } else {
                live.frame(vec![secondary(tab, true)]);
                live.frame(vec![secondary(tab, false)]);
            }
            assert!(
                live.win.group_editor.is_none(),
                "setup: it closes: {frames}"
            );
            // The very next frame, and a later one.
            live.stroke(TestKey::letter('a'), KeyStroke::Press);
            let menu = live.settle();
            assert!(menu.shows("Rename Tab\u{2026}"), "setup: open: {frames}");
            live.stroke(TestKey::letter('b'), KeyStroke::Press);
            assert_eq!(
                String::from_utf8_lossy(&sent_to_panes(&live)),
                "",
                "{frames}"
            );

            live.stroke(TestKey::ESCAPE, KeyStroke::Press);
            live.stroke(TestKey::ESCAPE, KeyStroke::Release);
            let closed = live.settle();
            assert!(
                !closed.shows("Rename Tab\u{2026}"),
                "setup: closed: {frames}"
            );
            live.stroke(TestKey::letter('c'), KeyStroke::Press);
            assert_eq!(
                String::from_utf8_lossy(&sent_to_panes(&live)),
                "c",
                "{frames}"
            );
        }
    }

    /// Whether a key went down before or after the focus loss of its frame.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum PressedAt {
        BeforeFocusLoss,
        AfterFocusLoss,
    }

    fn focus_lost_and_regained() -> Vec<Event> {
        vec![Event::WindowFocused(false), Event::WindowFocused(true)]
    }

    // A key pressed before the window lost focus is released in another
    // window, so it is not remembered. One pressed after it is.
    #[test]
    fn a_key_and_a_focus_loss_in_one_held_frame_are_taken_in_order() {
        for (pressed, expected) in [
            (PressedAt::BeforeFocusLoss, vec![typed(b"a")]),
            (PressedAt::AfterFocusLoss, Vec::new()),
        ] {
            let mut live = running(b"");
            live.gui.about_window_open = true;
            live.settle();
            let a = TestKey::letter('a');
            let mut events = match pressed {
                PressedAt::BeforeFocusLoss => Vec::new(),
                PressedAt::AfterFocusLoss => focus_lost_and_regained(),
            };
            let record = a.push_events(KeyStroke::Press, &mut events);
            if pressed == PressedAt::BeforeFocusLoss {
                events.extend(focus_lost_and_regained());
            }
            live.win.pending_key_records.push(record);
            live.frame(events);
            live.gui.about_window_open = false;
            live.settle();
            assert_eq!(live.keys_sent(), [], "setup: {pressed:?}");
            live.stroke(a, KeyStroke::Repeat);
            assert_eq!(live.keys_sent(), expected, "{pressed:?}");
        }
    }

    /// Queue keypad `Enter` as pressed at `pressed` in a frame of
    /// [`focus_lost_and_regained`].
    fn queue_keypad_enter_around_focus_loss(live: &mut Live, pressed: PressedAt) {
        let events_before = match pressed {
            PressedAt::BeforeFocusLoss => 0,
            PressedAt::AfterFocusLoss => focus_lost_and_regained().len(),
        };
        live.queue_keypad_enter_at(KeyStroke::Press, events_before);
    }

    const BOTH_ORDERS: [PressedAt; 2] = [PressedAt::BeforeFocusLoss, PressedAt::AfterFocusLoss];

    fn repeat_after(pressed: PressedAt) -> Vec<Sent> {
        match pressed {
            PressedAt::BeforeFocusLoss => vec![typed(b"\r")],
            PressedAt::AfterFocusLoss => Vec::new(),
        }
    }

    #[test]
    fn a_keypad_key_and_a_focus_loss_in_one_held_frame_are_taken_in_order() {
        for pressed in BOTH_ORDERS {
            let mut live = running(b"");
            live.gui.about_window_open = true;
            live.settle();
            queue_keypad_enter_around_focus_loss(&mut live, pressed);
            live.frame(focus_lost_and_regained());
            live.gui.about_window_open = false;
            live.settle();
            assert_eq!(live.keys_sent(), [], "setup: {pressed:?}");
            keypad(&mut live, KeyStroke::Repeat);
            assert_eq!(live.keys_sent(), repeat_after(pressed), "{pressed:?}");
        }
    }

    // The terminal is free as this frame begins: only the queue past egui is
    // held back, by the menu that opens in it.
    #[test]
    fn a_keypad_key_and_a_focus_loss_as_a_menu_opens_are_taken_in_order() {
        for pressed in BOTH_ORDERS {
            let mut live = running(b"");
            let at = egui::pos2(300.0, 300.0);
            live.frame(vec![Event::PointerMoved(at)]);
            queue_keypad_enter_around_focus_loss(&mut live, pressed);
            let mut events = focus_lost_and_regained();
            events.push(secondary(at, true));
            live.frame(events);
            assert!(context_menu_open(&live), "setup: {pressed:?}");
            live.frame(vec![secondary(at, false)]);
            live.stroke(TestKey::ESCAPE, KeyStroke::Press);
            live.stroke(TestKey::ESCAPE, KeyStroke::Release);
            live.settle();
            live.win
                .tabs
                .active_tab_mut()
                .active_pane_mut()
                .expect("an active pane")
                .view_state
                .context_menu_pos = None;
            live.settle();
            assert_eq!(live.keys_sent(), [], "setup: {pressed:?}");
            keypad(&mut live, KeyStroke::Repeat);
            assert_eq!(live.keys_sent(), repeat_after(pressed), "{pressed:?}");
        }
    }

    // Where an earlier frame lost focus says nothing about a key of a later
    // one, whether that one begins held back or free.
    #[test]
    fn an_earlier_focus_loss_does_not_count_against_a_later_keypad_key() {
        for held_by in ["about window", "right-click menu"] {
            let mut live = running(b"");
            // Lost while held back, so that both ways of taking a frame have
            // had a loss to remember.
            live.gui.about_window_open = true;
            live.settle();
            live.frame(focus_lost_and_regained());
            if held_by == "right-click menu" {
                // The last frame held back loses focus too, and the next
                // ones are free.
                live.gui.about_window_open = false;
                live.frame(focus_lost_and_regained());
                assert_eq!(live.keys_sent(), [], "setup: {held_by}");
                let at = egui::pos2(300.0, 300.0);
                live.frame(vec![Event::PointerMoved(at)]);
                live.queue_keypad_enter(KeyStroke::Press);
                live.frame(vec![secondary(at, true)]);
                assert!(context_menu_open(&live), "setup: {held_by}");
                live.frame(vec![secondary(at, false)]);
                live.win
                    .tabs
                    .active_tab_mut()
                    .active_pane_mut()
                    .expect("an active pane")
                    .view_state
                    .context_menu_pos = None;
            } else {
                keypad(&mut live, KeyStroke::Press);
                live.gui.about_window_open = false;
            }
            live.settle();
            assert_eq!(live.keys_sent(), [], "setup: {held_by}");
            keypad(&mut live, KeyStroke::Repeat);
            assert_eq!(live.keys_sent(), [], "{held_by}");
        }
    }
}
