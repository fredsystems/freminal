// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! One window drawn frame by frame, headless, for tests of what the window
//! does with input: which surface takes it and what reaches the programs.
//!
//! [`Live`] repeats the order of `App::update` by hand rather than running it,
//! so a wiring mistake there passes these tests. It has no pane-border sensors
//! and no pane title bars, and does not act on the consent prompts' answers.

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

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
use super::actions::PendingClosePane;
use super::app_impl::TabBarVisibility;
use super::chrome_damage::{
    MenuDropdown, PasswordIndicator, TabBarDragState, TabBarPopup, TabBarSample,
};
use super::command_history::{
    HistorySources, PaletteAction, show_command_history_palette, submit_command_text,
};
use super::consent::ConsentOutcome;
use super::frame_drain::WindowFocus;
use super::geometry_interop;
use super::menu_bar_visibility::MenuBarVisibility;
use super::pane_grid::{PaneGridMetrics, pane_rects, pane_surround, tab_pane_layout};
use super::pane_surround::PaneSurrounds;
use super::panes::{Pane, PaneId, PaneIdGenerator, SplitDirection};
use super::preset_picker::PresetPickerOutcome;
use super::program_status_watch::{ProgramStatusLook, refresh_program_status};
use super::renderer::gpu::WindowFill;
use super::select_list::ListInput;
use super::tab_bar_bench::sample_tab_bar;
use super::terminal::SplitBorderHover;
use super::terminal::input::deliver_pending_raw_keys;
use super::terminal::input::{BroadcastTarget, broadcast_targets};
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

    pub(super) const BACKSPACE: Self = Self {
        code: KeyCode::Backspace,
        key: Key::Backspace,
        meaning: Meaning::Named(NamedKey::Backspace, "\u{8}"),
    };

    pub(super) const ARROW_UP: Self = Self {
        code: KeyCode::ArrowUp,
        key: Key::ArrowUp,
        meaning: Meaning::Named(NamedKey::ArrowUp, ""),
    };

    pub(super) const SHIFT: Self = Self {
        code: KeyCode::ShiftLeft,
        key: Key::ShiftLeft,
        meaning: Meaning::Named(NamedKey::Shift, ""),
    };

    pub(super) const CONTROL: Self = Self {
        code: KeyCode::ControlLeft,
        key: Key::ControlLeft,
        meaning: Meaning::Named(NamedKey::Control, ""),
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
    /// The same texts and those out of view, with what can be seen of each.
    pub(super) painted: Vec<PaintedText>,
    /// Every rectangle painted, but for shadows.
    pub(super) rects: Vec<Rect>,
    /// The same rectangles with their fill and corners.
    pub(super) boxes: Vec<egui::epaint::RectShape>,
    /// The addresses a pane asked to have opened. Nothing opens them here.
    pub(super) opened: Vec<String>,
    /// What was put on the clipboard, which is egui's output only.
    pub(super) copied: Vec<String>,
    /// The pointer's shape.
    pub(super) cursor: egui::CursorIcon,
    /// What assistive technology is told, if the test turned that on.
    pub(super) accessibility: Option<egui::accesskit::TreeUpdate>,
    /// How soon egui wants the next frame.
    pub(super) next_frame_in: Duration,
}

/// A text a frame painted, in view or not.
#[derive(Debug, Clone)]
pub(super) struct PaintedText {
    /// What it says, all of it, even where it is cut with an ellipsis.
    pub(super) text: String,
    /// Where it was put.
    pub(super) rect: Rect,
    /// The part of the screen it can be seen in.
    pub(super) clip: Rect,
    pub(super) elided: bool,
    /// The colour its first letters were laid out in.
    pub(super) color: egui::Color32,
}

impl PaintedText {
    /// Whether all of it can be read.
    pub(super) fn in_full_view(&self) -> bool {
        // Text is placed on whole pixels, which may round it past an edge.
        !self.elided && self.clip.expand(0.5).contains_rect(self.rect)
    }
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
    /// How many times a frame has asked for the clipboard to be pasted.
    paste_requests: usize,
    /// Samples to report over what the menu bar and tab bar drew.
    pub(super) menu: MenuDropdown,
    pub(super) tab_popup: TabBarPopup,
    /// The files a drag holds over the window.
    pub(super) held_files: Vec<egui::HoveredFile>,
    time: f64,
    /// The seconds that pass from one frame to the next.
    pub(super) frame_seconds: f64,
    /// The size of the window, which a test may change between frames.
    pub(super) screen: Rect,
    /// The app's layout library, so that saving a layout writes nowhere else.
    layout_library: tempfile::TempDir,
    /// The addresses the window's opener has been asked to open since the
    /// last frame reported them.
    opened: Rc<RefCell<Vec<String>>>,
}

/// Have `win` open nothing, and record what it is asked to.
fn record_opens(win: &mut PerWindowState) -> Rc<RefCell<Vec<String>>> {
    let opened: Rc<RefCell<Vec<String>>> = Rc::default();
    let record = Rc::clone(&opened);
    win.terminal_widget
        .links
        .set_opener(Box::new(move |address, _| {
            record.borrow_mut().push(address);
            Ok(())
        }));
    opened
}

impl Live {
    pub(super) fn new(tabs: u64) -> Self {
        Self::configured(tabs, &Config::default())
    }

    /// [`Self::new`] with the app started on `config`.
    pub(super) fn configured(tabs: u64, config: &Config) -> Self {
        let (mut gui, mut panes, layout_library) = gui_with_layout_library(config, &[tabs]);
        let _ = gui.welcome.dismiss();
        let mut win = gui.windows.remove(&window_id()).expect("window 1 exists");
        for (tab, title) in win.tabs.iter_mut().zip(["tab-a", "tab-b", "tab-c"]) {
            let pane = tab.active_pane_mut().expect("the tab has an active pane");
            title.clone_into(&mut pane.title);
        }
        // The fixture leaves the last tab added active.
        win.tabs.switch_to(0).expect("there is a first tab");
        let opened = record_opens(&mut win);
        let mut live = Self {
            opened,
            ctx: egui::Context::default(),
            gui,
            win,
            panes: panes.remove(0),
            queued: Queued::Applied,
            paste_requests: 0,
            menu: MenuDropdown::Closed,
            tab_popup: TabBarPopup::Closed,
            held_files: Vec::new(),
            frame_seconds: 0.1,
            time: 0.0,
            screen: SCREEN,
            layout_library,
        };
        live.settle();
        live
    }

    /// A window of one tab split into two panes, the first focused.
    pub(super) fn split() -> Self {
        Self::split_as(SplitDirection::Horizontal)
    }

    /// [`Self::split`] in `direction`.
    pub(super) fn split_as(direction: SplitDirection) -> Self {
        let mut live = Self::new(1);
        live.split_in_two(direction);
        live
    }

    /// Split the focused pane, which stays focused.
    fn split_in_two(&mut self, direction: SplitDirection) {
        let id = PaneIdGenerator::new(100).next_id();
        let (pane, rx) = pane_with_input_rx(id, TerminalSnapshot::empty());
        let tab = self.win.tabs.active_tab_mut();
        tab.pane_tree
            .split_with_id(tab.active_pane, direction, pane)
            .expect("the split succeeds");
        self.panes.push((id, rx));
        self.settle();
    }

    /// The window `win` of an app a test has already set up, drawn from here
    /// on. `win` is out of `gui.windows`, as it is during its own frame.
    pub(super) fn over(mut gui: FreminalGui, mut win: PerWindowState) -> Self {
        let _ = gui.welcome.dismiss();
        let opened = record_opens(&mut win);
        Self {
            opened,
            ctx: egui::Context::default(),
            gui,
            win,
            panes: Vec::new(),
            queued: Queued::Applied,
            paste_requests: 0,
            menu: MenuDropdown::Closed,
            tab_popup: TabBarPopup::Closed,
            held_files: Vec::new(),
            frame_seconds: 0.1,
            time: 0.0,
            screen: SCREEN,
            layout_library: tempfile::tempdir().expect("a temporary layout library"),
        }
    }

    /// The pane `id`, in whichever tab it is.
    #[track_caller]
    pub(super) fn pane(&self, id: PaneId) -> &Pane {
        self.win
            .tabs
            .iter()
            .find_map(|tab| tab.pane_tree.find(id))
            .expect("the pane exists")
    }

    /// [`Self::pane`], to change it.
    #[track_caller]
    pub(super) fn pane_mut(&mut self, id: PaneId) -> &mut Pane {
        self.win
            .tabs
            .iter_mut()
            .find_map(|tab| tab.pane_tree.find_mut(id))
            .expect("the pane exists")
    }

    /// Where the pane's last full rebuild put its glyphs.
    pub(super) fn glyph_quads(&self, id: PaneId) -> Vec<[f32; 4]> {
        self.pane(id)
            .render_state
            .lock()
            .expect("no frame panicked")
            .glyph_quads()
    }

    pub(super) fn frame(&mut self, events: Vec<Event>) -> Ran {
        // Scrolling to a row is animated, so frames advance time.
        self.time += self.frame_seconds;
        let raw = egui::RawInput {
            screen_rect: Some(self.screen),
            time: Some(self.time),
            events,
            hovered_files: self.held_files.clone(),
            ..Default::default()
        };
        let Self {
            ctx,
            gui,
            win,
            queued: apply,
            paste_requests,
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
            let mut area = Rect::NOTHING;
            let panel = ui.available_rect_before_wrap();
            egui::CentralPanel::default().show(ui, |ui| {
                area = ui.available_rect_before_wrap();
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
                let terminal_hold = gui.ready_terminals(win, keyboard, at_start);
                let stage = PaneStage::plain(panel);
                deferred.extend(draw_panes(ui, gui, win, keyboard, terminal_hold, &stage));
            });
            if let Some(name) = confirmed_layout_name {
                gui.save_layout_to_library(&name, win);
            }
            apply_after_panels(ui, gui, win, std::mem::take(&mut deferred), area);
            gui.raise_keyboard_owner(ui.ctx(), win, menu, popup, drag.drawn);
        });
        *paste_requests += output
            .viewport_output
            .values()
            .flat_map(|viewport| &viewport.commands)
            .filter(|command| matches!(command, egui::ViewportCommand::RequestPaste))
            .count();
        let seen = seen_in(&mut output, self.screen);
        output.drop_without_applying_deltas();
        Ran {
            queued,
            preset,
            consent,
            texts: seen.texts,
            painted: seen.painted,
            rects: seen.boxes.iter().map(|shape| shape.rect).collect(),
            boxes: seen.boxes,
            opened: std::mem::take(&mut *self.opened.borrow_mut()),
            copied: seen.copied,
            cursor: seen.cursor,
            accessibility: seen.accessibility,
            next_frame_in: seen.next_frame_in,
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

/// Every rectangle a frame painted but shadows, those inside a group of shapes
/// too.
fn painted_boxes(output: &egui::FullOutput) -> Vec<egui::epaint::RectShape> {
    fn collect(shape: &egui::Shape, boxes: &mut Vec<egui::epaint::RectShape>) {
        match shape {
            egui::Shape::Rect(shape) if shape.blur_width <= 0.0 => boxes.push(shape.clone()),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| collect(shape, boxes)),
            _ => {}
        }
    }
    let mut boxes = Vec::new();
    for clipped in &output.shapes {
        collect(&clipped.shape, &mut boxes);
    }
    boxes
}

/// Every text a frame painted, on a screen of `screen`.
fn painted_texts(output: &mut egui::FullOutput, screen: Rect) -> Vec<PaintedText> {
    std::mem::take(&mut output.shapes)
        .into_iter()
        .filter_map(|clipped| match clipped.shape {
            egui::Shape::Text(text) => Some(PaintedText {
                text: text.galley.text().to_owned(),
                rect: text.galley.rect.translate(text.pos.to_vec2()),
                clip: clipped.clip_rect.intersect(screen),
                elided: text.galley.elided,
                color: text
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|section| section.format.color)
                    .filter(|color| *color != egui::Color32::PLACEHOLDER)
                    .unwrap_or(text.fallback_color),
            }),
            _ => None,
        })
        .collect()
}

/// What `App::update` does with the actions and requests of a frame once its
/// central panel is drawn, and then the toasts.
fn apply_after_panels(
    ui: &egui::Ui,
    gui: &mut FreminalGui,
    win: &mut PerWindowState,
    deferred: Vec<KeyAction>,
    area: Rect,
) {
    for action in deferred {
        gui.apply_deferred_action(action, win, window_id());
    }
    if win.take_pending_close_pane() == PendingClosePane::Pending {
        gui.guarded_close_pane(ui, win);
    }
    if let Some(direction) = win.take_pending_focus_direction() {
        FreminalGui::focus_pane_in_direction(direction, area, win);
    }
    draw_toasts(ui.ctx(), gui, win, area);
}

/// What a frame's output shows of it.
struct Seen {
    texts: Vec<(String, Pos2)>,
    painted: Vec<PaintedText>,
    boxes: Vec<egui::epaint::RectShape>,
    copied: Vec<String>,
    cursor: egui::CursorIcon,
    accessibility: Option<egui::accesskit::TreeUpdate>,
    next_frame_in: Duration,
}

fn seen_in(output: &mut egui::FullOutput, screen: Rect) -> Seen {
    let next_frame_in = output
        .viewport_output
        .values()
        .map(|viewport| viewport.repaint_delay)
        .min()
        .unwrap_or(Duration::MAX);
    let boxes = painted_boxes(output);
    let painted = painted_texts(output, screen);
    Seen {
        copied: copied_texts(output),
        cursor: output.platform_output.cursor_icon,
        accessibility: output.platform_output.accesskit_update.take(),
        next_frame_in,
        texts: painted
            .iter()
            .filter(|text| text.clip.contains(text.rect.center()))
            .map(|text| (text.text.clone(), text.rect.center()))
            .collect(),
        painted,
        boxes,
    }
}

/// What a frame put on the clipboard.
fn copied_texts(output: &egui::FullOutput) -> Vec<String> {
    output
        .platform_output
        .commands
        .iter()
        .filter_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

/// The panes the keys typed in pane `id` are broadcast to.
fn peers(
    broadcast: &[(PaneId, BroadcastTarget)],
    id: PaneId,
    active: PaneId,
) -> Vec<BroadcastTarget> {
    if id != active {
        return Vec::new();
    }
    broadcast
        .iter()
        .filter(|(other, _)| *other != id)
        .map(|(_, target)| target.clone())
        .collect()
}

/// What the window gives its panes to draw on.
pub(super) struct PaneStage {
    /// What the window's panel fills, its margin included.
    pub(super) panel: Rect,
    pub(super) window_fill: WindowFill,
    /// The cell, the command-block gutter, and whether panes give up a row to
    /// a title bar.
    pub(super) metrics: PaneGridMetrics,
    /// The part of the window the frame presents.
    pub(super) present: Arc<std::sync::Mutex<freminal_windowing::PresentRegion>>,
}

impl PaneStage {
    /// An opaque black `panel`, with no gutters and no title bars.
    fn plain(panel: Rect) -> Self {
        Self {
            panel,
            window_fill: WindowFill {
                color: (0, 0, 0),
                opacity: 1.0,
            },
            metrics: PaneGridMetrics {
                logical_char_w: 10.0,
                logical_char_h: 20.0,
                gutter_inset_logical: 0.0,
                pane_title_bar: freminal_common::config::PaneTitleBar::Never,
            },
            present: Arc::default(),
        }
    }
}

/// The panes of the active tab, laid out as the app lays them out: each one's
/// terminal, which draws its search bar, then its history list. The window's
/// own borders and title bars are not drawn, only left room for. Returns what
/// the terminals deferred.
pub(super) fn draw_panes(
    ui: &mut egui::Ui,
    gui: &FreminalGui,
    win: &mut PerWindowState,
    keyboard: KeyboardOwner,
    hold: TerminalHold,
    stage: &PaneStage,
) -> Vec<KeyAction> {
    let active = win.tabs.active_tab().active_pane;
    let area = ui.available_rect_before_wrap();
    let central = geometry_interop::rect_from_egui(area);
    let panel = geometry_interop::rect_from_egui(stage.panel);
    let layout = tab_pane_layout(win.tabs.active_tab(), central);
    let mut deferred = Vec::new();
    let broadcast = broadcast_targets(win.tabs.active_tab());
    win.pane_surrounds.begin();
    for (id, rect) in layout.panes {
        let rect = pane_rects(rect, central, layout.borders, &stage.metrics).content;
        let surround = PaneSurrounds::reserve(
            ui.painter(),
            geometry_interop::rect_to_egui(pane_surround(rect, central, panel)),
        );
        let rect = geometry_interop::rect_to_egui(rect);
        let pane = win
            .tabs
            .active_tab_mut()
            .pane_tree
            .find_mut(id)
            .expect("the pane is in the tree");
        let snap = pane.arc_swap.load_full();
        let ligatures = gui.pane_ligatures(pane);
        let other_panes = peers(&broadcast, id, active);
        let shown = ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
            win.terminal_widget.show(
                ui,
                &snap,
                ligatures,
                &mut pane.view_state,
                &pane.render_state,
                &mut pane.render_cache,
                &pane.input_tx,
                &pane.search_buffer_rx,
                hold,
                false,
                stage.window_fill,
                0.5,
                freminal_common::config::BackgroundImageMode::Cover,
                &gui.config.command_blocks,
                stage.metrics.gutter_inset_logical,
                &gui.binding_map,
                false,
                id == active,
                WindowFocus::Focused,
                id,
                None,
                &other_panes,
                &stage.present,
                SplitBorderHover::Clear,
                &mut pane.life,
                keyboard,
            )
        });
        win.pane_surrounds
            .paint(ui.painter(), &surround, &pane.render_state);
        let mut outcome = shown.inner;
        gui.handle_pane_requests(
            window_id(),
            id,
            &mut outcome,
            &win.terminal_widget.links,
            &win.repaint_handle,
            &mut deferred,
        );
        if id == active && !win.pending_raw_keys.is_empty() {
            let _ = deliver_pending_raw_keys(
                win.terminal_widget.raw_key_queue(&mut win.pending_raw_keys),
                pane.render_cache.raw_key_suppression(&pane.view_state),
                &pane.input_tx,
                &snap,
                &other_panes,
                gui.config.keyboard.macos_option_as_alt,
                &mut pane.life,
            );
        }
        if pane.view_state.command_history.is_open {
            draw_history_list(
                ui,
                pane,
                rect,
                keyboard.input_of(id, PaneSurface::CommandHistory),
            );
        }
        focus_pressed_surface(ui.ctx(), win, id);
    }
    win.pane_surrounds.finish();
    deferred
}

/// The history list of `pane`, and what was chosen from it.
fn draw_history_list(ui: &egui::Ui, pane: &mut Pane, rect: Rect, input: ListInput) {
    let mut seed = vec!["ls".to_owned()];
    seed.extend(pane.history_seed.load().entries.iter().cloned());
    let (recent, texts) = (
        std::collections::VecDeque::new(),
        std::collections::HashMap::new(),
    );
    let action = show_command_history_palette(
        ui,
        &mut pane.view_state.command_history,
        rect,
        pane.id,
        input,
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

/// The toast stack, as `App::update` draws it after the panes: in `area`, which
/// the panes fill, so that no toast covers the menu bar or the tab bar.
fn draw_toasts(ctx: &egui::Context, gui: &FreminalGui, win: &mut PerWindowState, area: Rect) {
    win.published.clear_chrome_toast_rects();
    let mut stack = gui.toasts.borrow_mut();
    if stack.is_empty() {
        return;
    }
    let resources = ToastFrameResources {
        render_state: &win.toast_render_state,
        font_manager: win.terminal_widget.font_manager_mut(),
    };
    let outcome = stack.show(ctx, area, window_id(), |_| None, resources, 1.0);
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
    use freminal_common::config::MacosOptionAsAlt;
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
    fn the_question_over_an_ended_last_pane_is_drawn_and_keeps_the_keys() {
        use crate::gui::close_guard::CloseScope;
        use crate::gui::consent::ClosePrompt;
        use crate::gui::frame_drain::{DeadPaneOutcome, process_dead_panes};
        use crate::gui::pane_exit::ChildInput;
        use crate::gui::panes::PaneLife;
        use crate::gui::restored_session::RestoredSession;

        let mut live = Live::new(1);
        let id = live.focused();
        let pane = live.pane_mut(id);
        pane.ended = Some(ChildInput::Received);
        pane.life = PaneLife::CloseRequested;
        live.win.consent.open_close(ClosePrompt {
            scope: CloseScope::WindowUnsavedSettings,
            running: Vec::new(),
        });
        // A prompt's first frame only measures it.
        live.settle();

        for _ in 0..2 {
            assert_eq!(
                process_dead_panes(&mut live.win, &mut RestoredSession::new()),
                DeadPaneOutcome::Continue
            );
            let ran = live.frame(text_and_enter("x"));
            assert!(ran.shows("Force Close"));
        }

        assert!(
            live.win.consent.has_window_close(),
            "not answered by typing"
        );
        assert_eq!(live.typed_to_panes(), Vec::<u8>::new());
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
                let base = live.gui.config.font.size;
                live.win.tabs.active_tab().font_zoom.effective_size(base) - base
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
    const HINTS: Surface = Surface::Pane(PaneSurface::Hints);

    /// Every surface `Escape` closes.
    const ESCAPE_CLOSES: [Surface; 9] = [
        PALETTE,
        PRESETS,
        LAYOUTS,
        SAVE_LAYOUT,
        RENAME,
        GROUP,
        SEARCH,
        HISTORY,
        HINTS,
    ];

    /// Every surface `Enter` closes as soon as it is open. Hints mode closes on
    /// it only while it asks about an address, which its own tests cover.
    const ENTER_CLOSES: [Surface; 5] = [PALETTE, PRESETS, RENAME, GROUP, HISTORY];

    /// No event types, and every key as an escape code with event types.
    const PROGRAMS: [&[u8]; 2] = [b"", b"\x1b[=10;1u"];

    fn is_open(live: &Live) -> bool {
        let tab = live.win.tabs.active_tab();
        let view = &tab.active_pane().expect("an active pane").view_state;
        live.gui.modal_open(&live.win)
            || view.search_state.is_open
            || view.command_history.is_open
            || view.hints.is_open()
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

    /// The points the active tab's zoom adds to the configured font size.
    fn zoom(live: &Live) -> f32 {
        let base = live.gui.config.font.size;
        live.win.tabs.active_tab().font_zoom.effective_size(base) - base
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

    // A slow frame can hold a shortcut and what was typed after it. The pane
    // that had the keyboard as the frame began must not be given what was
    // meant for whatever the shortcut brought up.

    const CTRL_SHIFT: Modifiers = Modifiers {
        ctrl: true,
        shift: true,
        command: true,
        ..Modifiers::NONE
    };

    /// The keys of one frame, in the order they arrived.
    #[derive(Default)]
    struct OneFrame {
        events: Vec<Event>,
        records: Vec<KeyRecord>,
        raw: Vec<RawKeyEvent>,
    }

    impl OneFrame {
        fn stroke(mut self, key: TestKey, stroke: KeyStroke) -> Self {
            let record = key.push_events(stroke, &mut self.events);
            self.records.push(record);
            self
        }

        fn press(self, key: TestKey) -> Self {
            self.stroke(key, KeyStroke::Press)
        }

        fn release(self, key: TestKey) -> Self {
            self.stroke(key, KeyStroke::Release)
        }

        /// Press each letter of `word`.
        fn word(self, word: &str) -> Self {
            word.chars()
                .fold(self, |frame, c| frame.press(TestKey::letter(c)))
        }

        /// `key` with Control held, and Shift and Alt as `modifiers` has them:
        /// no text.
        fn chord(mut self, key: TestKey, stroke: KeyStroke, modifiers: Modifiers) -> Self {
            let at = EventIndex::new(self.events.len());
            let mut record = key.record(stroke, at);
            record.text = None;
            record.sides.control = freminal_windowing::ModifierSide::Left;
            if modifiers.shift {
                record.sides.shift = freminal_windowing::ModifierSide::Left;
            }
            if modifiers.alt {
                record.sides.alt = freminal_windowing::ModifierSide::Left;
            }
            record.emitted.key = Some(at);
            self.events.push(Event::Key {
                key: key.key,
                physical_key: Some(key.key),
                pressed: stroke != KeyStroke::Release,
                repeat: stroke == KeyStroke::Repeat,
                modifiers,
            });
            self.records.push(record);
            self
        }

        /// A press of `letter` with Shift held, which types it in capitals.
        fn shifted(mut self, letter: char) -> Self {
            let at = self.events.len();
            let mut record =
                TestKey::letter(letter).push_events(KeyStroke::Press, &mut self.events);
            record.sides.shift = freminal_windowing::ModifierSide::Left;
            let typed = letter.to_ascii_uppercase().to_string();
            record.text = Some(SmolStr::new(&typed));
            record.text_with_all_modifiers = record.text.clone();
            record.logical_key = WinitKey::Character(SmolStr::new(&typed));
            if let Some(Event::Key { modifiers, .. }) = self.events.get_mut(at) {
                *modifiers = Modifiers::SHIFT;
            }
            if let Some(Event::Text(text)) = self.events.last_mut() {
                *text = typed;
            }
            self.records.push(record);
            self
        }

        /// The shortcut the test bound.
        fn shortcut(self) -> Self {
            self.chord(TestKey::letter('j'), KeyStroke::Press, CTRL_SHIFT)
        }

        /// A keypad key, which egui never sees.
        fn keypad(mut self, code: KeyCode, key: WinitKey, typed: &str, stroke: KeyStroke) -> Self {
            let mut record = TestKey::ENTER.record(stroke, EventIndex::new(self.events.len()));
            record.physical_key = PhysicalKey::Code(code);
            record.location = KeyLocation::Numpad;
            record.logical_key = key.clone();
            record.key_without_modifiers = key;
            record.text = (stroke != KeyStroke::Release).then(|| SmolStr::new(typed));
            record.text_with_all_modifiers = record.text.clone();
            self.raw.push(RawKeyEvent { record });
            self
        }

        fn keypad_seven(self) -> Self {
            self.keypad(
                KeyCode::Numpad7,
                WinitKey::Character(SmolStr::new("7")),
                "7",
                KeyStroke::Press,
            )
        }

        fn keypad_eight(self) -> Self {
            self.keypad(
                KeyCode::Numpad8,
                WinitKey::Character(SmolStr::new("8")),
                "8",
                KeyStroke::Press,
            )
        }

        fn keypad_enter(self) -> Self {
            self.keypad(
                KeyCode::NumpadEnter,
                WinitKey::Named(NamedKey::Enter),
                "\r",
                KeyStroke::Press,
            )
        }

        /// A key with no egui event at all.
        fn unemitted(self, code: KeyCode, key: NamedKey) -> Self {
            self.unemitted_stroke(code, key, KeyStroke::Press)
        }

        fn unemitted_stroke(mut self, code: KeyCode, key: NamedKey, stroke: KeyStroke) -> Self {
            let mut record = TestKey::ENTER.record(stroke, EventIndex::new(self.events.len()));
            record.physical_key = PhysicalKey::Code(code);
            record.logical_key = WinitKey::Named(key);
            record.key_without_modifiers = record.logical_key.clone();
            record.text = None;
            record.text_with_all_modifiers = None;
            self.records.push(record);
            self
        }

        /// A key with text and no egui event: one egui has no name for, whose
        /// text egui-winit does not hand on because Control is held, as
        /// Windows reports `AltGr`.
        fn unemitted_text(mut self, typed: &str, stroke: KeyStroke) -> Self {
            let mut record = TestKey::ENTER.record(stroke, EventIndex::new(self.events.len()));
            record.physical_key = PhysicalKey::Code(KeyCode::IntlRo);
            record.logical_key = WinitKey::Character(SmolStr::new(typed));
            record.key_without_modifiers = record.logical_key.clone();
            record.text = (stroke != KeyStroke::Release).then(|| SmolStr::new(typed));
            record.text_with_all_modifiers = record.text.clone();
            self.records.push(record);
            self
        }

        /// A press of `key` with Alt (Option on macOS) held, which types
        /// `typed`: egui-winit still makes the text.
        fn alted(mut self, key: TestKey, typed: &str) -> Self {
            let at = self.events.len();
            let mut record = key.push_events(KeyStroke::Press, &mut self.events);
            record.sides.alt = freminal_windowing::ModifierSide::Left;
            record.text = Some(SmolStr::new(typed));
            record.text_with_all_modifiers = record.text.clone();
            record.logical_key = WinitKey::Character(SmolStr::new(typed));
            if let Some(Event::Text(text)) = self.events.last_mut() {
                typed.clone_into(text);
            }
            if let Some(Event::Key { modifiers, .. }) = self.events.get_mut(at) {
                *modifiers = Modifiers::ALT;
            }
            self.records.push(record);
            self
        }

        /// A press that reads as `logical` on the key `physical`, as
        /// egui-winit hands on what a layout composes: a key event named for
        /// the physical key, when egui has no name for what it reads, and the
        /// text, if it types any.
        fn composing(
            mut self,
            code: KeyCode,
            physical: Option<Key>,
            logical: WinitKey,
            typed: Option<&str>,
        ) -> Self {
            let at = EventIndex::new(self.events.len());
            let mut record = TestKey::ENTER.record(KeyStroke::Press, at);
            record.physical_key = PhysicalKey::Code(code);
            record.key_without_modifiers = logical.clone();
            record.logical_key = logical;
            record.text = typed.map(SmolStr::new);
            record.text_with_all_modifiers = record.text.clone();
            if let Some(key) = physical {
                record.emitted.key = Some(at);
                self.events.push(Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers: Modifiers::NONE,
                });
            }
            if let Some(typed) = typed {
                record.emitted.text = Some(EventIndex::new(self.events.len()));
                self.events.push(text(typed));
            }
            self.records.push(record);
            self
        }

        /// The apostrophe key of a layout that makes it a dead key.
        fn dead_key(self) -> Self {
            self.composing(
                KeyCode::Quote,
                Some(Key::Quote),
                WinitKey::Dead(Some('\u{b4}')),
                None,
            )
        }

        /// The `e` after a dead key: one press that types `é`.
        fn composed_e(self) -> Self {
            self.composing(
                KeyCode::KeyE,
                Some(Key::E),
                WinitKey::Character(SmolStr::new("\u{e9}")),
                Some("\u{e9}"),
            )
        }

        fn event(mut self, event: Event) -> Self {
            self.events.push(event);
            self
        }

        fn run(self, live: &mut Live) -> Ran {
            live.win.pending_key_records.extend(self.records);
            live.win.pending_raw_keys.extend(self.raw);
            live.frame(self.events)
        }
    }

    fn frame() -> OneFrame {
        OneFrame::default()
    }

    /// Bind Control+Shift+J to `action`.
    fn bind_shortcut(live: &mut Live, action: KeyAction) {
        let combo = KeyCombo::new(
            BindingKey::J,
            BindingModifiers {
                ctrl: true,
                shift: true,
                alt: false,
            },
        );
        let _ = live.gui.binding_map.bind(combo, action);
    }

    /// A window of `tabs` tabs with `action` on the shortcut. Panes it opens
    /// run `sh` and not the developer's own shell.
    fn with_shortcut(tabs: u64, action: KeyAction) -> Live {
        let mut live = Live::new(tabs);
        #[cfg(unix)]
        {
            live.gui.args.shell = Some("/bin/sh".to_owned());
        }
        bind_shortcut(&mut live, action);
        live.queued = Queued::Recorded;
        live.keys_sent();
        live
    }

    /// Read what the panes opened since the last call are sent, in place of
    /// the programs they were started with.
    fn adopt_new_panes(live: &mut Live) {
        let known: Vec<PaneId> = live.panes.iter().map(|(id, _)| *id).collect();
        for tab in live.win.tabs.iter_mut() {
            for pane in tab.pane_tree.iter_panes_mut().expect("the tree has panes") {
                if !known.contains(&pane.id) {
                    let (tx, rx) = crossbeam_channel::unbounded();
                    pane.input_tx = tx;
                    live.panes.push((pane.id, rx));
                }
            }
        }
    }

    /// What each pane has been sent since the last call, pane by pane: the
    /// bytes of keys and mouse reports, run together.
    fn per_pane(live: &Live) -> Vec<(PaneId, String)> {
        live.panes
            .iter()
            .filter_map(|(id, rx)| {
                let bytes: Vec<u8> = rx
                    .try_iter()
                    .filter_map(|event| match event {
                        InputEvent::Key(bytes)
                        | InputEvent::KeyReport(bytes)
                        | InputEvent::PointerInput(bytes) => Some(bytes),
                        _ => None,
                    })
                    .flatten()
                    .collect();
                (!bytes.is_empty()).then(|| (*id, String::from_utf8_lossy(&bytes).into_owned()))
            })
            .collect()
    }

    fn only(pane: PaneId, sent: &str) -> Vec<(PaneId, String)> {
        vec![(pane, sent.to_owned())]
    }

    fn nothing() -> Vec<(PaneId, String)> {
        Vec::new()
    }

    fn search_query(live: &Live) -> String {
        let pane = live.win.tabs.active_tab().active_pane();
        let view = &pane.expect("an active pane").view_state;
        view.search_state.query.clone()
    }

    /// Every surface with a text field, the action that opens it, and the text
    /// typed at it.
    const FIELDS: [(KeyAction, &str); 9] = [
        (KeyAction::OpenSearch, "dim"),
        (KeyAction::ShowCommandHistory, "dim"),
        (KeyAction::OpenCommandPalette, "dim"),
        // Not the preset's own name, which the list paints.
        (KeyAction::NewTabWithPreset, "di"),
        (KeyAction::SwitchPreset, "di"),
        (KeyAction::LoadLayout, "dim"),
        (KeyAction::SaveLayout, "dim"),
        (KeyAction::RenameTab, "dim"),
        (KeyAction::AddTabToNewGroup, "dim"),
    ];

    /// The shortcut for `action`, `word` and `Enter` in one frame, and the
    /// frames after it.
    fn typed_at_a_new_surface(action: KeyAction, word: &str) -> (Live, Ran) {
        let mut live = with_shortcut(2, action);
        live.gui
            .config
            .presets
            .by_name
            .insert("dim".to_owned(), freminal_common::preset::Preset::default());
        frame()
            .shortcut()
            .word(word)
            .press(TestKey::ENTER)
            // Let go, so that the next press is not a repeat to egui.
            .release(TestKey::ENTER)
            .run(&mut live);
        let shown = live.settle();
        (live, shown)
    }

    #[test]
    fn what_follows_a_shortcut_in_its_frame_is_typed_at_the_surface_it_opens() {
        let mut failures = Vec::new();
        for (action, word) in FIELDS {
            let (live, shown) = typed_at_a_new_surface(action, word);
            let sent = per_pane(&live);
            if !shown.shows(word) || !is_open(&live) || !sent.is_empty() {
                failures.push(format!(
                    "{action:?}: field holds it: {}, open: {}, panes: {sent:?}",
                    shown.shows(word),
                    is_open(&live)
                ));
            }
        }
        assert!(failures.is_empty(), "{}", failures.join("\n"));
    }

    #[test]
    fn a_deliberate_enter_then_acts_on_what_was_carried() {
        let enter = |live: &mut Live| live.stroke(TestKey::ENTER, KeyStroke::Press);

        let (mut live, _) = typed_at_a_new_surface(KeyAction::ShowCommandHistory, "ls");
        assert_eq!(per_pane(&live), nothing(), "history");
        enter(&mut live);
        assert_eq!(per_pane(&live), only(live.focused(), "ls"), "history");

        let (mut live, _) = typed_at_a_new_surface(KeyAction::OpenCommandPalette, "newtab");
        let ran = enter(&mut live);
        assert_eq!(ran.queued, [KeyAction::NewTab], "palette");

        let (mut live, _) = typed_at_a_new_surface(KeyAction::NewTabWithPreset, "dim");
        let ran = enter(&mut live);
        assert!(!matches!(ran.preset, PresetPickerOutcome::Idle), "preset");

        let (mut live, _) = typed_at_a_new_surface(KeyAction::SaveLayout, "dim");
        assert_eq!(saved_layouts(&live), Vec::<std::ffi::OsString>::new());
        enter(&mut live);
        assert_eq!(saved_layouts(&live), ["dim.toml"]);

        let (mut live, _) = typed_at_a_new_surface(KeyAction::RenameTab, "dim");
        assert_eq!(live.win.tabs.active_tab().custom_name, None);
        enter(&mut live);
        assert_eq!(
            live.win.tabs.active_tab().custom_name.as_deref(),
            Some("dim")
        );

        let (mut live, _) = typed_at_a_new_surface(KeyAction::AddTabToNewGroup, "dim");
        enter(&mut live);
        assert!(live.win.group_editor.is_none(), "group editor");
        assert!(live.settle().shows("dim"), "the group is named");
    }

    #[test]
    fn a_keypad_digit_after_the_shortcut_lands_in_the_field_in_order() {
        for action in [KeyAction::OpenSearch, KeyAction::ShowCommandHistory] {
            let mut live = with_shortcut(1, action);
            frame()
                .shortcut()
                .word("a")
                .keypad_seven()
                .word("b")
                .run(&mut live);
            let shown = live.settle();
            assert!(shown.shows("a7b"), "{action:?}: {:?}", shown.texts);
            assert_eq!(per_pane(&live), nothing(), "{action:?}");
        }
    }

    #[test]
    fn a_keypad_enter_after_the_shortcut_ends_what_is_kept() {
        for action in [KeyAction::OpenSearch, KeyAction::ShowCommandHistory] {
            let mut live = with_shortcut(1, action);
            frame()
                .shortcut()
                .word("a")
                .keypad_enter()
                .word("b")
                .keypad_seven()
                .run(&mut live);
            let shown = live.settle();
            assert!(shown.shows("a"), "{action:?}: {:?}", shown.texts);
            assert!(!shown.shows("ab") && !shown.shows("ab7"), "{action:?}");
            assert!(is_open(&live), "{action:?}");
            assert_eq!(per_pane(&live), nothing(), "{action:?}");
        }
    }

    #[test]
    fn a_key_that_is_not_text_stops_a_keypad_digit_after_it() {
        let mut live = with_shortcut(1, KeyAction::OpenSearch);
        frame()
            .shortcut()
            .word("a")
            .press(TestKey::ENTER)
            .keypad_seven()
            .run(&mut live);
        live.settle();
        assert_eq!(search_query(&live), "a");
        assert_eq!(per_pane(&live), nothing());
    }

    #[test]
    fn a_keypad_key_before_the_shortcut_reaches_the_pane_that_was_typed_in() {
        for action in [KeyAction::OpenSearch, KeyAction::ShowCommandHistory] {
            let mut live = with_shortcut(1, action);
            frame().keypad_seven().shortcut().word("a").run(&mut live);
            let shown = live.settle();
            assert!(shown.shows("a"), "{action:?}: {:?}", shown.texts);
            assert_eq!(per_pane(&live), only(live.focused(), "7"), "{action:?}");
        }
    }

    /// The shortcut, `ls` and `Enter` in one frame, then quiet frames. Returns
    /// the window and the pane that was focused when it began.
    fn typed_past(mut live: Live) -> (Live, PaneId) {
        let before = live.focused();
        frame()
            .shortcut()
            .word("ls")
            .press(TestKey::ENTER)
            .run(&mut live);
        adopt_new_panes(&mut live);
        live.settle();
        (live, before)
    }

    fn assert_moved_with_the_text(live: Live, what: &str) {
        let (live, before) = typed_past(live);
        assert_ne!(live.focused(), before, "setup: {what}");
        assert_eq!(per_pane(&live), only(live.focused(), "ls"), "{what}");
    }

    #[test]
    fn what_follows_the_new_tab_shortcut_goes_to_the_new_tab_without_enter() {
        assert_moved_with_the_text(with_shortcut(1, KeyAction::NewTab), "new tab");
    }

    #[test]
    fn what_follows_a_tab_switch_goes_to_the_tab_arrived_at_without_enter() {
        for action in [
            KeyAction::NextTab,
            KeyAction::PrevTab,
            KeyAction::SwitchToTab2,
        ] {
            assert_moved_with_the_text(with_shortcut(2, action), &format!("{action:?}"));
        }
    }

    #[test]
    fn what_follows_a_split_goes_to_the_new_pane_without_enter() {
        for action in [KeyAction::SplitVertical, KeyAction::SplitHorizontal] {
            assert_moved_with_the_text(with_shortcut(1, action), &format!("{action:?}"));
        }
    }

    #[test]
    fn what_follows_a_pane_focus_or_close_goes_to_the_pane_left_focused() {
        for action in [KeyAction::FocusPaneRight, KeyAction::ClosePane] {
            let mut live = Live::split();
            bind_shortcut(&mut live, action);
            live.keys_sent();
            assert_moved_with_the_text(live, &format!("{action:?}"));
        }
    }

    // Nothing moved, or what opened has no text field: the same pane has the
    // keyboard next, or nothing here takes the text.
    #[test]
    fn a_shortcut_that_may_have_moved_the_keyboard_and_did_not_keeps_enter_back() {
        for action in [
            KeyAction::NextTab,
            KeyAction::OpenSettings,
            KeyAction::NewWindow,
            KeyAction::QuitAll,
            KeyAction::ForceClose,
            KeyAction::Paste,
        ] {
            let (live, before) = typed_past(with_shortcut(1, action));
            assert_eq!(live.focused(), before, "setup: {action:?}");
            assert_eq!(per_pane(&live), only(before, "ls"), "{action:?}");
        }
    }

    #[test]
    fn a_dialog_the_shortcut_opens_is_not_answered_by_what_followed_it() {
        let mut live = Live::split();
        bind_shortcut(&mut live, KeyAction::ToggleBroadcastInput);
        live.gui.config.tabs.confirm_broadcast = true;
        live.keys_sent();
        let (live, _) = typed_past(live);
        assert!(is_open(&live), "the question is still up");
        assert!(!live.win.tabs.active_tab().broadcast_input);
        assert_eq!(per_pane(&live), nothing());
    }

    #[test]
    fn releases_and_a_shift_before_a_capital_do_not_end_what_is_kept() {
        let mut live = with_shortcut(1, KeyAction::OpenSearch);
        frame()
            .shortcut()
            .chord(TestKey::letter('j'), KeyStroke::Release, CTRL_SHIFT)
            .release(TestKey::CONTROL)
            .release(TestKey::SHIFT)
            .press(TestKey::SHIFT)
            .press(TestKey::letter('d'))
            .release(TestKey::SHIFT)
            .release(TestKey::letter('d'))
            .unemitted(KeyCode::CapsLock, NamedKey::CapsLock)
            .word("im")
            .run(&mut live);
        live.settle();
        assert_eq!(search_query(&live), "dim");
        assert_eq!(per_pane(&live), nothing());
    }

    // The shortcut's key is still down, and repeats before the next is typed.
    #[test]
    fn repeats_of_the_shortcuts_key_are_neither_kept_nor_end_what_is() {
        let j = TestKey::letter('j');
        for typed_repeat in [false, true] {
            let mut live = with_shortcut(1, KeyAction::OpenSearch);
            let held = frame().shortcut();
            let held = if typed_repeat {
                held.stroke(j, KeyStroke::Repeat)
            } else {
                held.chord(j, KeyStroke::Repeat, CTRL_SHIFT)
            };
            held.word("dim").run(&mut live);
            live.settle();
            assert_eq!(search_query(&live), "dim", "typed: {typed_repeat}");
            assert_eq!(per_pane(&live), nothing(), "typed: {typed_repeat}");
        }
    }

    /// What ends the text that is kept.
    #[derive(Debug, Clone, Copy)]
    enum Stop {
        Backspace,
        Arrow,
        Control,
        Shortcut,
        Paste,
        Ime,
        Unemitted,
    }

    #[test]
    fn a_key_that_is_not_text_ends_what_is_kept_and_does_nothing() {
        for stop in [
            Stop::Backspace,
            Stop::Arrow,
            Stop::Control,
            Stop::Shortcut,
            Stop::Paste,
            Stop::Ime,
            Stop::Unemitted,
        ] {
            let mut live = with_shortcut(1, KeyAction::OpenSearch);
            let zoom_key = KeyCombo::new(
                BindingKey::K,
                BindingModifiers {
                    ctrl: true,
                    shift: true,
                    alt: false,
                },
            );
            let _ = live.gui.binding_map.bind(zoom_key, KeyAction::ZoomIn);
            let typed = frame().shortcut().word("di");
            let typed = match stop {
                Stop::Backspace => typed.press(TestKey::BACKSPACE),
                Stop::Arrow => typed.press(TestKey::ARROW_UP),
                Stop::Control => {
                    typed.chord(TestKey::letter('c'), KeyStroke::Press, Modifiers::CTRL)
                }
                Stop::Shortcut => typed.chord(TestKey::letter('k'), KeyStroke::Press, CTRL_SHIFT),
                Stop::Paste => typed.event(Event::Paste("clip".to_owned())),
                Stop::Ime => typed.event(Event::Ime(egui::ImeEvent::Commit("x".to_owned()))),
                Stop::Unemitted => {
                    typed.unemitted(KeyCode::MediaPlayPause, NamedKey::MediaPlayPause)
                }
            };
            typed.word("m").run(&mut live);
            live.settle();
            assert_eq!(search_query(&live), "di", "{stop:?}");
            assert_eq!(per_pane(&live), nothing(), "{stop:?}");
            assert!(zoom(&live).abs() < f32::EPSILON, "{stop:?}");
            let pane = live.win.tabs.active_tab().active_pane();
            let pastes = &pane.expect("an active pane").view_state.pending_pastes;
            assert!(pastes.is_empty(), "{stop:?}");
        }
    }

    /// Two tabs whose programs both asked for every key with its event type,
    /// with `action` on the shortcut.
    fn two_tabs_reporting_events(action: KeyAction) -> Live {
        let mut live = with_shortcut(2, action);
        live.program_prints(b"\x1b[=10;1u");
        live.win.tabs.switch_to(1).expect("a second tab");
        live.program_prints(b"\x1b[=10;1u");
        live.win.tabs.switch_to(0).expect("a first tab");
        live.settle();
        live.keys_sent();
        live
    }

    #[test]
    fn no_pane_is_told_of_the_repeat_or_release_of_a_key_typed_past_a_shortcut() {
        let mut live = two_tabs_reporting_events(KeyAction::NextTab);
        let l = TestKey::letter('l');
        frame()
            .shortcut()
            .unemitted(KeyCode::SuperLeft, NamedKey::Super)
            .press(l)
            .press(TestKey::ENTER)
            .keypad_seven()
            .run(&mut live);
        let arrived = live.focused();
        live.frame(Vec::new());
        assert_eq!(per_pane(&live), only(arrived, "l"), "the text alone");
        live.stroke(l, KeyStroke::Repeat);
        live.stroke(TestKey::ENTER, KeyStroke::Repeat);
        frame()
            .unemitted_stroke(KeyCode::SuperLeft, NamedKey::Super, KeyStroke::Release)
            .run(&mut live);
        frame()
            .keypad(
                KeyCode::Numpad7,
                WinitKey::Character(SmolStr::new("7")),
                "7",
                KeyStroke::Repeat,
            )
            .run(&mut live);
        live.stroke(l, KeyStroke::Release);
        live.stroke(TestKey::ENTER, KeyStroke::Release);
        frame()
            .keypad(
                KeyCode::Numpad7,
                WinitKey::Character(SmolStr::new("7")),
                "7",
                KeyStroke::Release,
            )
            .run(&mut live);
        assert_eq!(per_pane(&live), nothing());
        live.stroke(l, KeyStroke::Press);
        assert_eq!(per_pane(&live), only(arrived, "\x1b[108u"), "a fresh press");
    }

    #[test]
    fn what_is_typed_in_the_next_frame_follows_the_carried_text_as_itself() {
        let mut live = two_tabs_reporting_events(KeyAction::NextTab);
        frame().shortcut().word("ab").run(&mut live);
        let arrived = live.focused();
        let c = TestKey::letter('c');
        frame()
            .unemitted(KeyCode::SuperLeft, NamedKey::Super)
            .press(c)
            .keypad_seven()
            .release(c)
            .run(&mut live);
        assert_eq!(
            per_pane(&live),
            only(arrived, "ab\x1b[57444u\x1b[99u\x1b[99;1:3u\x1b[57406u")
        );
    }

    #[test]
    fn carried_text_stays_text_when_control_went_down_after_it() {
        let mut live = with_shortcut(2, KeyAction::NextTab);
        frame()
            .shortcut()
            .word("c")
            .chord(TestKey::CONTROL, KeyStroke::Press, Modifiers::CTRL)
            .run(&mut live);
        live.frame(Vec::new());
        assert_eq!(per_pane(&live), only(live.focused(), "c"));
    }

    #[test]
    fn a_click_after_the_shortcut_is_reported_as_before() {
        let at = egui::pos2(100.0, 700.0);
        let mut live = with_shortcut(1, KeyAction::NextTab);
        live.program_prints(MOUSE_REPORTS);
        live.frame(vec![Event::PointerMoved(at)]);
        live.keys_sent();
        frame()
            .shortcut()
            .event(button(at, true))
            .event(button(at, false))
            .run(&mut live);
        let sent = per_pane(&live);
        assert_eq!(sent.len(), 1, "{sent:?}");
        assert_eq!(sent[0].1.matches("\x1b[<0;").count(), 2, "{sent:?}");
    }

    #[test]
    fn a_shortcut_that_leaves_the_keyboard_where_it_is_stops_nothing() {
        for action in [KeyAction::ZoomIn, KeyAction::Copy] {
            let (live, before) = typed_past(with_shortcut(1, action));
            assert_eq!(per_pane(&live), only(before, "ls\r"), "{action:?}");
        }
    }

    #[test]
    fn carried_text_is_delivered_once_in_a_frame_it_asks_for() {
        let mut live = with_shortcut(1, KeyAction::NextTab);
        let repaint = |live: &mut Live| {
            let tab = live.win.tabs.active_tab_mut();
            let pane = tab.active_pane_mut().expect("an active pane");
            pane.render_cache.take_pending_repaint_delay()
        };
        repaint(&mut live);
        live.frame(Vec::new());
        assert_eq!(
            repaint(&mut live),
            None,
            "setup: a quiet frame asks for none"
        );
        frame().shortcut().word("a").run(&mut live);
        assert!(repaint(&mut live).is_some(), "the text is waiting");
        assert_eq!(per_pane(&live), nothing());
        live.frame(Vec::new());
        assert_eq!(per_pane(&live), only(live.focused(), "a"));
        live.settle();
        assert_eq!(per_pane(&live), nothing());
    }

    #[test]
    fn what_was_typed_before_the_shortcut_stays_where_it_was_typed() {
        let mut live = with_shortcut(2, KeyAction::NextTab);
        let before = live.focused();
        frame()
            .word("ab")
            .press(TestKey::ENTER)
            .shortcut()
            .word("c")
            .run(&mut live);
        live.settle();
        assert_eq!(
            per_pane(&live),
            vec![
                (before, "ab\r".to_owned()),
                (live.focused(), "c".to_owned())
            ]
        );
    }

    #[test]
    fn the_releases_of_the_chord_reach_the_program_that_saw_it_pressed() {
        let mut live = two_tabs_reporting_events(KeyAction::NextTab);
        let before = live.focused();
        frame()
            .press(TestKey::CONTROL)
            .press(TestKey::SHIFT)
            .shortcut()
            .chord(TestKey::letter('j'), KeyStroke::Release, CTRL_SHIFT)
            .release(TestKey::SHIFT)
            .release(TestKey::CONTROL)
            .run(&mut live);
        live.settle();
        assert_ne!(live.focused(), before, "setup");
        assert_eq!(
            per_pane(&live),
            only(
                before,
                "\x1b[57442u\x1b[57441u\x1b[57441;1:3u\x1b[57442;1:3u"
            )
        );
    }

    // Both queues past egui, and a key pressed after the shortcut, whose
    // release nobody is owed.
    #[test]
    fn a_release_after_the_shortcut_is_sent_for_a_key_pressed_before_it_only() {
        let mut live = two_tabs_reporting_events(KeyAction::NextTab);
        let before = live.focused();
        let keypad = |frame: OneFrame, stroke| {
            frame.keypad(
                KeyCode::Numpad7,
                WinitKey::Character(SmolStr::new("7")),
                "7",
                stroke,
            )
        };
        let typed = keypad(frame(), KeyStroke::Press)
            .unemitted(KeyCode::SuperLeft, NamedKey::Super)
            .shortcut()
            .unemitted_stroke(KeyCode::SuperLeft, NamedKey::Super, KeyStroke::Release)
            .press(TestKey::letter('l'))
            .release(TestKey::letter('l'));
        keypad(typed, KeyStroke::Release).run(&mut live);
        live.frame(Vec::new());
        let sent = per_pane(&live);
        assert_eq!(sent.len(), 2, "{sent:?}");
        assert_eq!(
            sent[0],
            (
                before,
                "\x1b[57444u\x1b[57444;1:3u\x1b[57406u\x1b[57406;1:3u".to_owned()
            )
        );
        assert_eq!(sent[1], (live.focused(), "l".to_owned()));
    }

    // On macOS Option composes text unless `macos_option_as_alt` makes it Alt:
    // Option+B types `∫`, which the terminal would send as text, so it is kept.
    // Everywhere else the option is ignored and Alt+B is a chord.
    #[test]
    fn a_letter_typed_with_alt_ends_what_is_kept_unless_option_composed_it() {
        let (composed, kept) = if cfg!(target_os = "macos") {
            ("\u{222b}", "a\u{222b}c")
        } else {
            ("b", "a")
        };
        for (policy, typed, expected) in [
            (MacosOptionAsAlt::None, composed, kept),
            (MacosOptionAsAlt::Both, "b", "a"),
        ] {
            let mut live = with_shortcut(1, KeyAction::OpenSearch);
            live.gui.config.keyboard.macos_option_as_alt = policy;
            live.win
                .terminal_widget
                .apply_config_changes_no_ctx(&live.gui.config);
            frame()
                .shortcut()
                .word("a")
                .alted(TestKey::letter('b'), typed)
                .word("c")
                .run(&mut live);
            live.settle();
            assert_eq!(search_query(&live), expected, "{policy:?}");
            assert_eq!(per_pane(&live), nothing(), "{policy:?}");
        }
    }

    #[test]
    fn a_second_shortcut_that_types_text_ends_what_is_kept_and_does_not_run() {
        let mut live = with_shortcut(1, KeyAction::OpenSearch);
        let b = KeyCombo::new(BindingKey::B, BindingModifiers::NONE);
        let _ = live.gui.binding_map.bind(b, KeyAction::ZoomIn);
        frame().shortcut().word("abc").run(&mut live);
        live.settle();
        assert_eq!(search_query(&live), "a");
        assert_eq!(per_pane(&live), nothing());
        assert!(zoom(&live).abs() < f32::EPSILON);
    }

    #[test]
    fn a_dead_key_is_part_of_the_typing_it_composes() {
        let mut live = with_shortcut(1, KeyAction::OpenSearch);
        frame()
            .shortcut()
            .word("a")
            .dead_key()
            .word("bc")
            .dead_key()
            .composed_e()
            .run(&mut live);
        live.settle();
        assert_eq!(search_query(&live), "abc\u{e9}");
        assert_eq!(per_pane(&live), nothing());
    }

    // The Compose key, then a key that only the sequence reads, which winit
    // calls dead, then the one that ends it.
    #[test]
    fn a_compose_sequence_is_part_of_the_typing_it_composes() {
        for (code, physical) in [
            (KeyCode::AltRight, Some(Key::AltRight)),
            (KeyCode::ContextMenu, None),
        ] {
            let mut live = with_shortcut(1, KeyAction::OpenSearch);
            frame()
                .shortcut()
                .word("a")
                .composing(code, physical, WinitKey::Named(NamedKey::Compose), None)
                .dead_key()
                .composed_e()
                .run(&mut live);
            live.settle();
            assert_eq!(search_query(&live), "a\u{e9}", "{code:?}");
        }
    }

    /// The window drawn under the About window, then About closed with no
    /// frame drawn since.
    fn closed_about(live: &mut Live) {
        live.gui.about_window_open = true;
        live.settle();
        live.gui.about_window_open = false;
    }

    #[test]
    fn a_pane_back_on_screen_takes_the_first_key_typed_in_it() {
        let mut live = Live::new(2);
        live.keys_sent();
        let first = live.focused();
        closed_about(&mut live);
        live.win.tabs.switch_to(1).expect("a second tab");
        live.settle();
        live.win.tabs.switch_to(0).expect("a first tab");
        live.frame(vec![text("a")]);
        live.frame(vec![text("b")]);
        assert_eq!(per_pane(&live), only(first, "ab"));
    }

    #[test]
    fn a_pane_back_on_screen_takes_the_carried_text() {
        let mut live = with_shortcut(2, KeyAction::PrevTab);
        let first = live.focused();
        closed_about(&mut live);
        live.win.tabs.switch_to(1).expect("a second tab");
        live.settle();
        frame().shortcut().word("ls").run(&mut live);
        live.settle();
        assert_eq!(per_pane(&live), only(first, "ls"));
    }

    #[test]
    fn a_pane_back_from_behind_a_zoomed_one_takes_the_first_key_typed_in_it() {
        let mut live = Live::split();
        live.keys_sent();
        let zoomed = live.focused();
        closed_about(&mut live);
        live.win.tabs.active_tab_mut().zoomed_pane = Some(zoomed);
        live.settle();
        let hidden = live.panes[1].0;
        let tab = live.win.tabs.active_tab_mut();
        tab.zoomed_pane = None;
        tab.active_pane = hidden;
        live.frame(vec![text("a")]);
        live.frame(vec![text("b")]);
        assert_eq!(per_pane(&live), only(hidden, "ab"));
    }

    // The carried text goes ahead of the next frame's events, and a key past
    // egui queued after that frame's shortcut is still after it.
    #[test]
    fn a_second_handoff_in_the_frame_of_the_carried_text_keeps_its_own_order() {
        let mut live = with_shortcut(2, KeyAction::NextTab);
        let first = live.focused();
        frame().shortcut().word("ab").run(&mut live);
        let second = live.focused();
        frame().shortcut().keypad_seven().run(&mut live);
        assert_eq!(per_pane(&live), only(second, "ab"));
        live.frame(Vec::new());
        assert_eq!(live.focused(), first, "setup");
        assert_eq!(per_pane(&live), only(first, "7"));
    }

    #[test]
    fn a_tab_editor_takes_what_is_typed_in_its_first_frame() {
        for action in [KeyAction::RenameTab, KeyAction::AddTabToNewGroup] {
            let mut live = Live::new(2);
            open_unsettled(&mut live, action);
            live.frame(vec![text("d")]);
            live.frame(vec![text("im")]);
            assert!(live.settle().shows("dim"), "{action:?}");
            assert_eq!(per_pane(&live), nothing(), "{action:?}");
        }
    }

    // Asking for the focus early must not take it back once the user has moved
    // it, which cancels the rename.
    #[test]
    fn a_rename_is_cancelled_when_tab_moves_the_focus_on() {
        let mut live = Live::new(2);
        open_unsettled(&mut live, KeyAction::RenameTab);
        live.frame(vec![text("dim")]);
        live.settle();
        assert!(live.win.renaming_tab.is_some(), "setup: it is open");
        live.frame(tap(Key::Tab));
        live.settle();
        assert_eq!(live.win.renaming_tab, None);
        assert_eq!(live.win.tabs.active_tab().custom_name, None);
    }

    #[test]
    fn a_rename_is_cancelled_when_another_field_takes_the_focus() {
        let mut live = Live::new(2);
        open_unsettled(&mut live, KeyAction::RenameTab);
        live.settle();
        assert!(live.win.renaming_tab.is_some(), "setup: it is open");
        let other = egui::Id::unique("another field");
        live.ctx.memory_mut(|memory| memory.request_focus(other));
        live.frame(Vec::new());
        live.settle();
        assert_eq!(live.win.renaming_tab, None);
    }

    // From the first frame on, and the name typed is dropped.
    #[test]
    fn a_click_elsewhere_still_cancels_a_rename() {
        let elsewhere = egui::pos2(900.0, 700.0);
        for quiet_frames in [1, 4] {
            let mut live = Live::new(2);
            open_unsettled(&mut live, KeyAction::RenameTab);
            live.frame(vec![text("dim")]);
            for _ in 1..quiet_frames {
                live.frame(Vec::new());
            }
            assert!(live.win.renaming_tab.is_some(), "setup: {quiet_frames}");
            live.click(elsewhere);
            live.settle();
            assert_eq!(live.win.renaming_tab, None, "{quiet_frames}");
            assert_eq!(
                live.win.tabs.active_tab().custom_name,
                None,
                "{quiet_frames}"
            );
        }
    }

    /// The three ways a press that follows a shortcut reaches the terminal.
    #[derive(Debug, Clone, Copy)]
    enum Path {
        /// A letter, with its egui events.
        Recorded,
        /// A keypad digit, in the queue past egui.
        RawQueue,
        /// A key with text and no egui event.
        Unemitted,
    }

    const PATHS: [Path; 3] = [Path::Recorded, Path::RawQueue, Path::Unemitted];

    impl Path {
        const fn typed(self) -> &'static str {
            match self {
                Self::Recorded => "a",
                Self::RawQueue => "7",
                Self::Unemitted => "\u{a4}",
            }
        }

        /// The path's key, which types [`Self::typed`], going `stroke`.
        fn text_key(self, frame: OneFrame, stroke: KeyStroke) -> OneFrame {
            match self {
                Self::Recorded => frame.stroke(TestKey::letter('a'), stroke),
                Self::RawQueue => frame.keypad(
                    KeyCode::Numpad7,
                    WinitKey::Character(SmolStr::new("7")),
                    "7",
                    stroke,
                ),
                Self::Unemitted => frame.unemitted_text(self.typed(), stroke),
            }
        }

        /// The path's `Enter` going `stroke`.
        fn enter(self, frame: OneFrame, stroke: KeyStroke) -> OneFrame {
            match self {
                Self::Recorded => frame.stroke(TestKey::ENTER, stroke),
                Self::RawQueue => frame.keypad(
                    KeyCode::NumpadEnter,
                    WinitKey::Named(NamedKey::Enter),
                    "\r",
                    stroke,
                ),
                Self::Unemitted => frame.unemitted_stroke(KeyCode::Enter, NamedKey::Enter, stroke),
            }
        }
    }

    /// A window of two tabs, the next one on the shortcut, after `press` went
    /// down while the About window held the terminal back. About has closed.
    fn held_down_from_before(press: impl FnOnce(OneFrame) -> OneFrame) -> Live {
        let mut live = with_shortcut(2, KeyAction::NextTab);
        live.gui.about_window_open = true;
        live.settle();
        press(frame()).run(&mut live);
        live.settle();
        live.gui.about_window_open = false;
        live.settle();
        assert_eq!(per_pane(&live), nothing(), "setup: the press was held back");
        live
    }

    /// Run `after` in one frame and the quiet frames after it: the pane that
    /// had the keyboard must be sent nothing, and the one the shortcut moved
    /// to exactly `carried`.
    #[track_caller]
    fn assert_carried(mut live: Live, after: OneFrame, carried: &str, context: &str) {
        let before = live.focused();
        after.run(&mut live);
        live.settle();
        assert_ne!(live.focused(), before, "setup: {context}");
        let expected = if carried.is_empty() {
            nothing()
        } else {
            only(live.focused(), carried)
        };
        assert_eq!(per_pane(&live), expected, "{context}");
    }

    #[test]
    fn a_repeat_of_a_key_held_back_before_the_shortcut_is_not_carried() {
        for path in PATHS {
            let live = held_down_from_before(|frame| path.text_key(frame, KeyStroke::Press));
            let after = path.text_key(frame().shortcut(), KeyStroke::Repeat);
            assert_carried(live, after, "", &format!("{path:?}"));

            // Nor does it end what is typed after it.
            let live = held_down_from_before(|frame| path.text_key(frame, KeyStroke::Press));
            let after = path.text_key(frame().shortcut(), KeyStroke::Repeat);
            assert_carried(live, after.word("b"), "b", &format!("{path:?}, b"));
        }
    }

    #[test]
    fn a_repeat_of_an_enter_held_back_before_the_shortcut_ends_nothing() {
        for path in PATHS {
            let live = held_down_from_before(|frame| path.enter(frame, KeyStroke::Press));
            let after = path.enter(frame().shortcut(), KeyStroke::Repeat);
            assert_carried(live, after.word("ab"), "ab", &format!("{path:?}"));
        }
    }

    // The shortcut's frame withholds the press, and its repeat is still typing.
    #[test]
    fn a_key_first_pressed_after_the_shortcut_carries_its_repeat() {
        for path in PATHS {
            let after = path.text_key(frame().shortcut(), KeyStroke::Press);
            let after = path.text_key(after, KeyStroke::Repeat);
            let live = with_shortcut(2, KeyAction::NextTab);
            assert_carried(live, after, &path.typed().repeat(2), &format!("{path:?}"));
        }
    }

    #[test]
    fn a_held_back_key_pressed_again_after_the_shortcut_types() {
        for path in PATHS {
            let live = held_down_from_before(|frame| path.text_key(frame, KeyStroke::Press));
            let after = path.text_key(frame().shortcut(), KeyStroke::Release);
            let after = path.text_key(after, KeyStroke::Press);
            let after = path.text_key(after, KeyStroke::Repeat);
            assert_carried(live, after, &path.typed().repeat(2), &format!("{path:?}"));
        }
    }

    #[test]
    fn a_repeat_of_a_key_the_old_program_saw_pressed_is_carried() {
        for path in PATHS {
            let mut live = with_shortcut(2, KeyAction::NextTab);
            let first = live.focused();
            path.text_key(frame(), KeyStroke::Press).run(&mut live);
            assert_eq!(
                per_pane(&live),
                only(first, path.typed()),
                "setup: {path:?}"
            );
            let after = path.text_key(frame().shortcut(), KeyStroke::Repeat);
            assert_carried(live, after, path.typed(), &format!("{path:?}"));
        }
    }

    // Keys past egui do not move the position in the frame's events along, so
    // several share one.
    #[test]
    fn keys_past_egui_at_one_position_keep_their_order() {
        type Keys = fn(OneFrame) -> OneFrame;
        let rows: [(&str, Keys, &str); 7] = [
            (
                "7 Enter 8",
                |f| f.keypad_seven().keypad_enter().keypad_eight(),
                "7",
            ),
            ("7 8", |f| f.keypad_seven().keypad_eight(), "78"),
            ("Enter 7", |f| f.keypad_enter().keypad_seven(), ""),
            (
                "7 a Enter 8",
                |f| f.keypad_seven().word("a").keypad_enter().keypad_eight(),
                "7a",
            ),
            (
                "7 a 8",
                |f| f.keypad_seven().word("a").keypad_eight(),
                "7a8",
            ),
            (
                "Enter a 7",
                |f| f.keypad_enter().word("a").keypad_seven(),
                "",
            ),
            (
                "7 Enter 8 a",
                |f| f.keypad_seven().keypad_enter().keypad_eight().word("a"),
                "7",
            ),
        ];
        for (context, keys, carried) in rows {
            let live = with_shortcut(2, KeyAction::NextTab);
            assert_carried(live, keys(frame().shortcut()), carried, context);
        }
    }

    // One key from each queue at one position. The queues are two lists, so
    // swapping which key arrived first builds the same frame, and the order
    // between them is not known: the queue of records with events is noted
    // first.
    #[test]
    fn no_enter_is_carried_between_the_two_queues_at_one_position() {
        type Keys = fn(OneFrame) -> OneFrame;
        fn text_record(frame: OneFrame) -> OneFrame {
            Path::Unemitted.text_key(frame, KeyStroke::Press)
        }
        fn enter_record(frame: OneFrame) -> OneFrame {
            Path::Unemitted.enter(frame, KeyStroke::Press)
        }
        let rows: [(&str, Keys, Keys, &str); 4] = [
            (
                "text record, keypad Enter",
                text_record,
                OneFrame::keypad_enter,
                "\u{a4}",
            ),
            // What it does: the text is carried though the Enter came first.
            (
                "keypad Enter, text record",
                OneFrame::keypad_enter,
                text_record,
                "\u{a4}",
            ),
            // What it does: the digit is dropped though it came first.
            (
                "keypad 7, Enter record",
                OneFrame::keypad_seven,
                enter_record,
                "",
            ),
            (
                "Enter record, keypad 7",
                enter_record,
                OneFrame::keypad_seven,
                "",
            ),
        ];
        for (keys, first, second, carried) in rows {
            for letter in ["", "b"] {
                let context = format!("{keys}, then {letter:?}");
                let mut live = with_shortcut(2, KeyAction::NextTab);
                let before = live.focused();
                second(first(frame().shortcut()))
                    .word(letter)
                    .run(&mut live);
                live.settle();
                let after = live.focused();
                assert_ne!(after, before, "setup: {context}");
                let expected = if carried.is_empty() {
                    nothing()
                } else {
                    only(after, carried)
                };
                let sent = per_pane(&live);
                assert!(
                    sent.iter().all(|(_, bytes)| !bytes.contains(['\r', '\n'])),
                    "{context}: {sent:?}"
                );
                assert_eq!(sent, expected, "{context}");
                live.frame(Vec::new());
                live.settle();
                assert_eq!(per_pane(&live), nothing(), "later: {context}");
            }
        }
    }

    /// The dialogs and editors a prompt, or each other, can be over.
    mod covered_dialogs {
        use super::*;
        use crate::gui::close_guard::CloseScope;
        use crate::gui::consent::ConsentQueue;
        use crate::gui::consent::{BroadcastPrompt, ClosePrompt, ConsentRequest, PastePrompt};
        use crate::gui::group_editor::editor_layer;
        use crate::gui::icons::ChromeIcon;
        use crate::gui::menu::{ABOUT_TITLE, SAVE_LAYOUT_TITLE};
        use crate::gui::paste_guard::{PasteAnalysis, PasteTarget};
        use crate::gui::tab_groups::TabGroupId;
        use crate::gui::welcome::WINDOW_TITLE as WELCOME_TITLE;
        use crate::gui::window_overlay::window_layer;

        /// What the file the layout would be saved over holds.
        const THEIRS: &str = "# someone else's layout\n";

        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Dialog {
            SaveLayout,
            Rename,
            Group,
        }

        const DIALOGS: [Dialog; 3] = [Dialog::SaveLayout, Dialog::Rename, Dialog::Group];

        /// The prompt put over a dialog.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Cover {
            /// Confirms on `Ctrl+Enter`.
            Close,
            /// Confirms on the command modifier and `Enter`.
            Paste,
            /// Confirms on a bare `Enter`.
            Broadcast,
        }

        const CTRL: Modifiers = Modifiers {
            ctrl: true,
            command: true,
            ..Modifiers::NONE
        };

        /// What has become of a dialog: the text in it while it is open, and
        /// the name it has applied.
        #[derive(Debug, PartialEq, Eq)]
        struct Seen {
            open: Option<String>,
            applied: Option<String>,
        }

        fn seen_open(typed: &str) -> Seen {
            Seen {
                open: Some(typed.to_owned()),
                applied: None,
            }
        }

        fn seen_applied(name: &str) -> Seen {
            Seen {
                open: None,
                applied: Some(name.to_owned()),
            }
        }

        fn seen_cancelled() -> Seen {
            Seen {
                open: None,
                applied: None,
            }
        }

        struct Under {
            live: Live,
            dialog: Dialog,
            /// The group being edited, for [`Dialog::Group`].
            group: Option<TabGroupId>,
        }

        impl Under {
            /// `dialog` open with `dev` typed in it, over a layout library
            /// that has another `dev`.
            fn typed(dialog: Dialog) -> Self {
                Self::typed_in(Live::new(2), dialog)
            }

            /// [`Self::typed`] in the window `live`.
            fn typed_in(live: Live, dialog: Dialog) -> Self {
                let mut under = Self::opened_in(live, dialog);
                under.live.frame(vec![text("dev")]);
                under.live.settle();
                assert_eq!(under.seen(), seen_open("dev"), "setup: {dialog:?}");
                under
            }

            fn opened(dialog: Dialog) -> Self {
                Self::opened_in(Live::new(2), dialog)
            }

            fn opened_in(live: Live, dialog: Dialog) -> Self {
                std::fs::write(live.layout_library().join("dev.toml"), THEIRS)
                    .expect("the library takes a file");
                live.keys_sent();
                let mut under = Self {
                    live,
                    dialog,
                    group: None,
                };
                under.open(dialog);
                under
            }

            fn open(&mut self, dialog: Dialog) {
                let action = match dialog {
                    Dialog::SaveLayout => KeyAction::SaveLayout,
                    Dialog::Rename => KeyAction::RenameTab,
                    Dialog::Group => KeyAction::AddTabToNewGroup,
                };
                open_unsettled(&mut self.live, action);
                self.live.settle();
                if dialog == Dialog::Group {
                    let editor = self.live.win.group_editor.as_ref();
                    self.group = Some(editor.expect("setup: the editor is open").group);
                }
            }

            fn seen(&self) -> Seen {
                self.seen_of(self.dialog)
            }

            fn seen_of(&self, dialog: Dialog) -> Seen {
                let win = &self.live.win;
                match dialog {
                    Dialog::SaveLayout => {
                        let file = self.live.layout_library().join("dev.toml");
                        let held = std::fs::read_to_string(file).expect("dev.toml");
                        Seen {
                            open: self.live.gui.pending_save_layout.clone(),
                            applied: (held != THEIRS).then(|| "dev".to_owned()),
                        }
                    }
                    Dialog::Rename => Seen {
                        open: win.renaming_tab.map(|_| win.rename_buffer.clone()),
                        applied: win.tabs.active_tab().custom_name.clone(),
                    },
                    Dialog::Group => Seen {
                        open: win.group_editor.as_ref().map(|editor| editor.name.clone()),
                        applied: self
                            .group
                            .and_then(|group| win.tabs.group(group))
                            .and_then(|group| group.name.clone()),
                    },
                }
            }

            fn cover(&mut self, cover: Cover) {
                open_prompt(&mut self.live, cover);
                self.live.settle();
                assert!(self.live.win.consent.is_open(), "setup: {cover:?}");
            }

            /// Answer the prompt by its `Escape`.
            fn dismiss(&mut self) {
                self.live.frame(tap_released(Key::Escape, Modifiers::NONE));
                assert!(!self.live.win.consent.is_open(), "setup: dismissed");
            }

            fn enter(&mut self) {
                self.live.frame(tap_released(Key::Enter, Modifiers::NONE));
                self.live.settle();
            }

            /// Every pane has been sent nothing, and once `dialog` is gone
            /// what is typed arrives whole.
            fn then_types_at_the_shell(&mut self, context: &str) {
                self.live.settle();
                assert_eq!(per_pane(&self.live), nothing(), "{context}");
                assert!(!self.live.gui.modal_open(&self.live.win), "{context}");
                for letter in ['a', 'b', 'c'] {
                    self.live.stroke(TestKey::letter(letter), KeyStroke::Press);
                    self.live
                        .stroke(TestKey::letter(letter), KeyStroke::Release);
                }
                let focused = self.live.focused();
                let sent = per_pane(&self.live);
                assert_eq!(sent, only(focused, "abc"), "{context}");
            }
        }

        fn open_prompt(live: &mut Live, cover: Cover) {
            let tab_id = live.win.tabs.active_tab().id;
            let pane_id = live.focused();
            match cover {
                Cover::Close => live.win.consent.open_close(ClosePrompt {
                    scope: CloseScope::Tab(tab_id),
                    running: Vec::new(),
                }),
                Cover::Paste => live.win.consent.open_paste(PastePrompt::new(
                    "sudo ls".to_owned(),
                    PasteAnalysis::Patterns {
                        matched: vec!["sudo".to_owned()],
                    },
                    PasteTarget { tab_id, pane_id },
                )),
                Cover::Broadcast => live.win.consent.open_broadcast(BroadcastPrompt {
                    tab_id,
                    pane_count: 2,
                }),
            }
        }

        fn press(pressed: Key, modifiers: Modifiers, down: bool) -> Event {
            Event::Key {
                key: pressed,
                physical_key: Some(pressed),
                pressed: down,
                repeat: false,
                modifiers,
            }
        }

        /// A press and its release in one frame, so that the next press is not
        /// a repeat to egui.
        fn tap_released(pressed: Key, modifiers: Modifiers) -> Vec<Event> {
            vec![
                press(pressed, modifiers, true),
                press(pressed, modifiers, false),
            ]
        }

        /// What can be done at the keyboard, and whether it answers `cover`.
        fn keyboard(cover: Cover) -> Vec<(&'static str, Vec<Event>, bool)> {
            // The broadcast prompt takes `Enter` with any modifier.
            let confirms = |key: &str| match cover {
                Cover::Close | Cover::Paste => key == "ctrl",
                Cover::Broadcast => key == "ctrl" || key == "enter",
            };
            vec![
                (
                    "Ctrl+Enter",
                    tap_released(Key::Enter, CTRL),
                    confirms("ctrl"),
                ),
                (
                    "Enter",
                    tap_released(Key::Enter, Modifiers::NONE),
                    confirms("enter"),
                ),
                ("Escape", tap_released(Key::Escape, Modifiers::NONE), true),
                ("typing", vec![text("x")], false),
                ("Tab", tap_released(Key::Tab, Modifiers::NONE), false),
                (
                    "typing and Enter",
                    {
                        let mut events = vec![text("x")];
                        events.extend(tap_released(Key::Enter, Modifiers::NONE));
                        events
                    },
                    confirms("enter"),
                ),
            ]
        }

        fn covered_keys_do_nothing(dialog: Dialog) {
            for cover in [Cover::Close, Cover::Paste, Cover::Broadcast] {
                for (what, events, answers) in keyboard(cover) {
                    let context = format!("{dialog:?} under {cover:?}: {what}");
                    let mut under = Under::typed(dialog);
                    under.cover(cover);
                    let ran = under.live.frame(events);
                    assert_eq!(
                        !matches!(ran.consent, ConsentOutcome::Idle),
                        answers,
                        "{context}"
                    );
                    assert_eq!(under.seen(), seen_open("dev"), "{context}");
                    if !answers {
                        under.live.settle();
                        assert_eq!(under.seen(), seen_open("dev"), "{context}");
                        under.dismiss();
                    }
                    under.live.settle();
                    assert_eq!(under.seen(), seen_open("dev"), "after: {context}");
                    under.enter();
                    assert_eq!(under.seen(), seen_applied("dev"), "Enter: {context}");
                    under.then_types_at_the_shell(&context);
                }
            }
        }

        #[test]
        fn a_covered_save_layout_prompt_reads_no_keys() {
            covered_keys_do_nothing(Dialog::SaveLayout);
        }

        #[test]
        fn a_covered_rename_reads_no_keys() {
            covered_keys_do_nothing(Dialog::Rename);
        }

        #[test]
        fn a_covered_group_editor_reads_no_keys() {
            covered_keys_do_nothing(Dialog::Group);
        }

        /// Where `label` is painted inside the area of `layer`.
        fn within(live: &Live, shown: &Ran, layer: egui::LayerId, label: &str) -> Option<Pos2> {
            let area = live.ctx.memory(|memory| memory.area_rect(layer.id))?;
            // The last painted is the one on top.
            shown
                .texts
                .iter()
                .rfind(|(text, at)| text == label && area.contains(*at))
                .map(|&(_, at)| at)
        }

        #[test]
        fn a_covered_dialog_ignores_clicks_on_the_prompt_and_beside_it() {
            for dialog in DIALOGS {
                // The prompt's own body, then the terminal beside both.
                for at in ["body", "beside"] {
                    let context = format!("{dialog:?}: {at}");
                    let mut under = Under::typed(dialog);
                    under.cover(Cover::Broadcast);
                    let layer = under.live.win.consent.layer().expect("a prompt");
                    let area = under
                        .live
                        .ctx
                        .memory(|memory| memory.area_rect(layer.id))
                        .expect("it is drawn");
                    let at = if at == "body" {
                        area.center_top() + egui::vec2(0.0, 40.0)
                    } else {
                        egui::pos2(900.0, 700.0)
                    };
                    under.live.click(at);
                    under.live.settle();
                    assert!(under.live.win.consent.is_open(), "{context}");
                    assert_eq!(under.seen(), seen_open("dev"), "{context}");
                    under.dismiss();
                    under.enter();
                    assert_eq!(under.seen(), seen_applied("dev"), "{context}");
                }
                // The prompt's buttons.
                for label in ["Cancel", "Enable Broadcast"] {
                    let context = format!("{dialog:?}: the prompt's {label}");
                    let mut under = Under::typed(dialog);
                    under.cover(Cover::Broadcast);
                    let shown = under.live.settle();
                    let layer = under.live.win.consent.layer().expect("a prompt");
                    let at = within(&under.live, &shown, layer, label)
                        .unwrap_or_else(|| panic!("{context}: {:?}", shown.texts));
                    under.live.click(at);
                    under.live.settle();
                    assert!(!under.live.win.consent.is_open(), "{context}");
                    assert_eq!(under.seen(), seen_open("dev"), "{context}");
                }
            }
        }

        /// The middle of the swatch `n` along, in the editor of `group`.
        fn swatch(under: &mut Under, n: u8) -> Pos2 {
            let shown = under.live.settle();
            let layer = editor_layer(under.group.expect("a group"));
            let area = under
                .live
                .ctx
                .memory(|memory| memory.area_rect(layer.id))
                .expect("the editor is drawn");
            let button = shown.at("New Tab in Group");
            let item = under.live.ctx.global_style().spacing.item_spacing.x;
            egui::pos2(
                f32::from(n).mul_add(18.0 + item, area.left() + 6.0 + 9.0),
                button.y - 25.0,
            )
        }

        fn group_colour(under: &Under) -> Option<freminal_common::tab_group::TabGroupColor> {
            let group = under
                .group
                .and_then(|group| under.live.win.tabs.group(group));
            group.map(|group| group.color)
        }

        #[test]
        fn a_covered_group_editor_ignores_clicks_on_its_own_controls() {
            // Uncovered, the same places act.
            let mut open = Under::typed(Dialog::Group);
            let before = group_colour(&open);
            let at = swatch(&mut open, 3);
            open.live.click(at);
            assert_ne!(group_colour(&open), before, "setup: that is a swatch");

            for control in ["swatch", "Ungroup", "Close Group", "New Tab in Group"] {
                let mut under = Under::typed(Dialog::Group);
                under.live.queued = Queued::Recorded;
                let colour = group_colour(&under);
                let at = if control == "swatch" {
                    swatch(&mut under, 3)
                } else {
                    under.live.settle().at(control)
                };
                under.cover(Cover::Broadcast);
                let tabs = under.live.win.tabs.tab_count();
                under.live.click(at);
                under.live.settle();
                assert!(under.live.win.consent.is_open(), "{control}");
                assert_eq!(under.seen(), seen_open("dev"), "{control}");
                assert_eq!(group_colour(&under), colour, "{control}");
                assert_eq!(under.live.win.tabs.tab_count(), tabs, "{control}");
            }
        }

        // An editor in the tab bar leaves the Save Layout prompt's buttons in
        // view.
        #[test]
        fn a_save_layout_prompt_under_an_editor_ignores_clicks_on_its_buttons() {
            for editor in [Dialog::Rename, Dialog::Group] {
                for label in ["Save", "Cancel"] {
                    let context = format!("{label} under {editor:?}");
                    let mut under = Under::typed(Dialog::SaveLayout);
                    under.open(editor);
                    let shown = under.live.settle();
                    let at = within(&under.live, &shown, window_layer(SAVE_LAYOUT_TITLE), label)
                        .unwrap_or_else(|| panic!("{context}: {:?}", shown.texts));
                    under.live.click(at);
                    under.live.settle();
                    assert_eq!(under.seen(), seen_open("dev"), "{context}");
                }
            }
        }

        /// How the prompt leaves.
        #[derive(Debug, Clone, Copy)]
        enum Leaves {
            Escape,
            Click,
            /// Taken away between two frames, as for a pane that has closed.
            Withdrawn,
        }

        fn uncovered(under: &mut Under, cover: Cover, leaves: Leaves) {
            match leaves {
                Leaves::Escape => under.dismiss(),
                Leaves::Click => {
                    let shown = under.live.settle();
                    let layer = under.live.win.consent.layer().expect("a prompt");
                    let at = within(&under.live, &shown, layer, "Cancel").expect("Cancel");
                    under.live.click(at);
                }
                Leaves::Withdrawn => under.live.win.consent = ConsentQueue::default(),
            }
            assert!(!under.live.win.consent.is_open(), "setup: {cover:?} left");
        }

        #[test]
        fn what_is_typed_in_the_first_free_frame_lands_in_the_field() {
            let mut failures = Vec::new();
            for dialog in DIALOGS {
                for cover in [Cover::Close, Cover::Paste] {
                    for leaves in [Leaves::Escape, Leaves::Click, Leaves::Withdrawn] {
                        let mut under = Under::typed(dialog);
                        under.cover(cover);
                        uncovered(&mut under, cover, leaves);
                        under.live.frame(vec![text("x")]);
                        under.live.settle();
                        let seen = under.seen();
                        if seen != seen_open("devx") {
                            failures.push(format!("{dialog:?}, {cover:?}, {leaves:?}: {seen:?}"));
                        }
                        let sent = per_pane(&under.live);
                        if !sent.is_empty() {
                            failures.push(format!("{dialog:?}, {cover:?}, {leaves:?}: {sent:?}"));
                        }
                    }
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        #[test]
        fn a_prompt_that_arrives_or_leaves_with_a_key_is_taken_in_order() {
            let enter = || tap_released(Key::Enter, Modifiers::NONE);
            for dialog in DIALOGS {
                let both = {
                    let mut events = vec![text("x")];
                    events.extend(enter());
                    events
                };
                for (what, events) in [
                    ("typing", vec![text("x")]),
                    ("Enter", enter()),
                    ("typing and Enter", both),
                ] {
                    let context = format!("{dialog:?}: {what} as the prompt arrives");
                    let mut under = Under::typed(dialog);
                    open_prompt(&mut under.live, Cover::Close);
                    under.live.frame(events);
                    under.live.settle();
                    assert_eq!(under.seen(), seen_open("dev"), "{context}");
                    assert_eq!(per_pane(&under.live), nothing(), "{context}");
                }

                let context = format!("{dialog:?}: Enter as the prompt leaves");
                let mut under = Under::typed(dialog);
                under.cover(Cover::Close);
                under.live.win.consent = ConsentQueue::default();
                under.live.frame(enter());
                under.live.settle();
                assert_eq!(under.seen(), seen_applied("dev"), "{context}");
                under.then_types_at_the_shell(&context);
            }
        }

        #[test]
        fn a_prompt_up_for_one_frame_leaves_the_field_as_it_was() {
            let mut failures = Vec::new();
            for dialog in DIALOGS {
                let mut under = Under::typed(dialog);
                open_prompt(&mut under.live, Cover::Close);
                under.live.frame(Vec::new());
                under.live.win.consent = ConsentQueue::default();
                under.live.frame(vec![text("x")]);
                under.live.settle();
                check(
                    &mut failures,
                    &format!("{dialog:?}"),
                    &under.seen(),
                    &seen_open("devx"),
                );
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        // Clicked while covered, a field does not have the focus that typing
        // goes to.
        #[test]
        fn a_click_in_a_covered_field_does_not_give_it_the_typing() {
            for editor in EDITORS {
                let mut under = Under::typed(editor);
                let at = under.live.settle().at("dev");
                under.cover(Cover::Broadcast);
                under.live.click(at);
                under.live.frame(vec![text("x")]);
                under.live.settle();
                assert!(under.live.win.consent.is_open(), "{editor:?}");
                assert_eq!(under.seen(), seen_open("dev"), "{editor:?}");
            }
        }

        // egui's modal blocks the pointer from the frame after it appears, so
        // in the frame it arrives only the field itself can ignore a press.
        #[test]
        fn a_press_in_the_frame_a_prompt_arrives_does_not_move_the_cursor() {
            let mut failures = Vec::new();
            for dialog in DIALOGS {
                let mut under = Under::typed(dialog);
                let at = under.live.settle().at("dev");
                under.live.frame(vec![Event::PointerMoved(at)]);
                open_prompt(&mut under.live, Cover::Broadcast);
                under.live.frame(vec![button(at, true)]);
                under.live.frame(vec![button(at, false)]);
                under.live.settle();
                under.dismiss();
                under.live.settle();
                under.live.frame(vec![text("x")]);
                under.live.settle();
                check(
                    &mut failures,
                    &format!("{dialog:?}"),
                    &under.seen(),
                    &seen_open("devx"),
                );
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        /// Hold `key` through `frames` frames after its press, then let go.
        fn hold(live: &mut Live, key: Key, modifiers: Modifiers, frames: u8) {
            for _ in 0..frames {
                live.frame(vec![press(key, modifiers, true)]);
            }
            live.frame(vec![press(key, modifiers, false)]);
            live.settle();
        }

        #[test]
        fn a_key_held_past_the_prompt_it_answered_does_nothing_underneath() {
            let mut failures = Vec::new();
            for dialog in DIALOGS {
                for (cover, key, modifiers) in [
                    (Cover::Close, Key::Enter, CTRL),
                    (Cover::Broadcast, Key::Enter, Modifiers::NONE),
                    (Cover::Close, Key::Escape, Modifiers::NONE),
                ] {
                    let context = format!("{dialog:?} under {cover:?}: {key:?} {modifiers:?}");
                    let mut under = Under::typed(dialog);
                    under.cover(cover);
                    under.live.frame(vec![press(key, modifiers, true)]);
                    assert!(!under.live.win.consent.is_open(), "setup: {context}");
                    hold(&mut under.live, key, modifiers, 5);
                    let seen = under.seen();
                    if seen != seen_open("dev") {
                        failures.push(format!("held: {context}: {seen:?}"));
                        continue;
                    }
                    // A rename commits on a bare `Enter` only.
                    under.live.frame(tap_released(key, Modifiers::NONE));
                    under.live.settle();
                    let expected = if key == Key::Escape {
                        seen_cancelled()
                    } else {
                        seen_applied("dev")
                    };
                    assert_eq!(under.seen(), expected, "fresh: {context}");
                    under.then_types_at_the_shell(&context);
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        // The prompt does not take a bare `Enter`, so it is still up while the
        // key is held, and then goes.
        #[test]
        fn a_key_pressed_while_covered_does_not_act_by_its_repeat() {
            let mut failures = Vec::new();
            for dialog in DIALOGS {
                let context = format!("{dialog:?}");
                let mut under = Under::typed(dialog);
                under.cover(Cover::Close);
                under
                    .live
                    .frame(vec![press(Key::Enter, Modifiers::NONE, true)]);
                under.live.win.consent = ConsentQueue::default();
                hold(&mut under.live, Key::Enter, Modifiers::NONE, 5);
                let seen = under.seen();
                if seen != seen_open("dev") {
                    failures.push(format!("{context}: {seen:?}"));
                    continue;
                }
                under.enter();
                assert_eq!(under.seen(), seen_applied("dev"), "{context}");
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        /// An editor opened over the Save Layout prompt, `tab` typed in it.
        fn editor_over_save_layout(editor: Dialog) -> Under {
            let mut under = Under::typed(Dialog::SaveLayout);
            under.open(editor);
            under.live.frame(vec![text("tab")]);
            under.live.settle();
            assert_eq!(under.seen_of(editor), seen_open("tab"), "setup");
            assert_eq!(under.seen(), seen_open("dev"), "setup: {editor:?}");
            under
        }

        /// Note in `failures` when a dialog is not as `expected`.
        fn check(failures: &mut Vec<String>, context: &str, seen: &Seen, expected: &Seen) {
            if seen != expected {
                failures.push(format!("{context}: {seen:?}, not {expected:?}"));
            }
        }

        const EDITORS: [Dialog; 2] = [Dialog::Rename, Dialog::Group];

        #[test]
        fn the_enter_that_commits_an_editor_does_not_also_save_the_layout() {
            let mut failures = Vec::new();
            for editor in EDITORS {
                for (what, before, expected) in [("Enter", "", "tab"), ("x, Enter", "x", "tabx")] {
                    let context = format!("{editor:?}: {what}");
                    let mut under = editor_over_save_layout(editor);
                    let mut events = if before.is_empty() {
                        Vec::new()
                    } else {
                        vec![text(before)]
                    };
                    events.extend(tap_released(Key::Enter, Modifiers::NONE));
                    under.live.frame(events);
                    under.live.settle();
                    let editor_seen = under.seen_of(editor);
                    check(
                        &mut failures,
                        &context,
                        &editor_seen,
                        &seen_applied(expected),
                    );
                    let below = under.seen();
                    check(&mut failures, &context, &below, &seen_open("dev"));
                    if below == seen_open("dev") {
                        under.enter();
                        assert_eq!(under.seen(), seen_applied("dev"), "{context}");
                        under.then_types_at_the_shell(&context);
                    }
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        #[test]
        fn the_escape_that_closes_an_editor_does_not_also_cancel_the_save() {
            let mut failures = Vec::new();
            for editor in EDITORS {
                let context = format!("{editor:?}");
                let mut under = editor_over_save_layout(editor);
                under.live.frame(tap_released(Key::Escape, Modifiers::NONE));
                under.live.settle();
                let editor_seen = under.seen_of(editor);
                check(&mut failures, &context, &editor_seen, &seen_cancelled());
                let below = under.seen();
                check(&mut failures, &context, &below, &seen_open("dev"));
                if below == seen_open("dev") {
                    under.live.frame(tap_released(Key::Escape, Modifiers::NONE));
                    under.live.settle();
                    assert_eq!(under.seen(), seen_cancelled(), "{context}");
                    under.then_types_at_the_shell(&context);
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        #[test]
        fn an_enter_or_escape_held_on_an_editor_does_not_reach_the_save_layout_prompt() {
            let mut failures = Vec::new();
            for editor in EDITORS {
                for key in [Key::Enter, Key::Escape] {
                    let context = format!("{editor:?}: {key:?}");
                    let mut under = editor_over_save_layout(editor);
                    under.live.frame(vec![press(key, Modifiers::NONE, true)]);
                    hold(&mut under.live, key, Modifiers::NONE, 5);
                    check(&mut failures, &context, &under.seen(), &seen_open("dev"));
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        // What is typed after the key belongs to what is left.
        #[test]
        fn text_after_the_enter_that_commits_an_editor_goes_to_the_prompt_below() {
            let mut failures = Vec::new();
            for editor in EDITORS {
                let context = format!("{editor:?}");
                let mut under = editor_over_save_layout(editor);
                let mut events = tap_released(Key::Enter, Modifiers::NONE);
                events.push(text("x"));
                under.live.frame(events);
                under.live.settle();
                let editor_seen = under.seen_of(editor);
                check(&mut failures, &context, &editor_seen, &seen_applied("tab"));
                check(&mut failures, &context, &under.seen(), &seen_open("devx"));
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        #[test]
        fn text_typed_in_the_frame_a_press_closes_the_group_editor_is_the_editors_alone() {
            let mut under = editor_over_save_layout(Dialog::Group);
            let outside = egui::pos2(900.0, 700.0);
            under.live.frame(vec![Event::PointerMoved(outside)]);
            under.live.frame(vec![text("x"), button(outside, true)]);
            under.live.frame(vec![button(outside, false)]);
            under.live.settle();
            assert_eq!(under.seen_of(Dialog::Group), seen_applied("tabx"));
            assert_eq!(under.seen(), seen_open("dev"));
        }

        /// A menu that can be open over the Save Layout prompt.
        #[derive(Debug, Clone, Copy)]
        enum Menu {
            Bar,
            Tab,
            Overflow,
        }

        /// More tabs than the tab bar has room for.
        const OVERFLOWING_TABS: u64 = 32;

        /// A window whose bars have the button that opens `menu`.
        ///
        /// The tabs that overflow the bar are the fixture's own, with no
        /// program behind them. Opening them as the new-tab action does would
        /// start a shell for each, and the tests of this process share one
        /// limit on open files: past it a shell does not start, and the window
        /// has an error toast and fewer tabs than the test means it to.
        fn window_for(menu: Menu) -> Live {
            match menu {
                Menu::Bar | Menu::Tab => Live::new(2),
                Menu::Overflow => {
                    let mut live = Live::new(OVERFLOWING_TABS);
                    let last = live.win.tabs.tab_count() - 1;
                    live.win.tabs.switch_to(last).expect("there is a last tab");
                    live.settle();
                    live
                }
            }
        }

        #[test]
        fn a_tab_bar_is_made_to_overflow_without_starting_a_program() {
            let (under, _) = menu_over_save_layout(Menu::Overflow);
            let (live, _) = with_menu(Menu::Overflow);
            for live in [&under.live, &live] {
                let started = live
                    .win
                    .tabs
                    .iter()
                    .flat_map(|tab| tab.pane_tree.iter_panes().expect("the tab has panes"))
                    .filter(|pane| pane.child_pid.is_some())
                    .count();
                assert_eq!(started, 0, "programs started");
            }
        }

        // A toast takes the clicks on what it covers. It slides in by the
        // clock, so where it is compared with the button, and not clicked.
        #[test]
        fn an_error_toast_is_drawn_clear_of_the_overflow_button() {
            let mut live = window_for(Menu::Overflow);
            live.gui
                .push_error_toast("Failed to open new tab", Some("No files left".to_owned()));
            let shown = live.settle();
            let chevron = ChromeIcon::ChevronDown.rich_text().text().to_owned();
            let button = shown
                .painted
                .iter()
                .find(|painted| painted.text == chevron)
                .expect("the overflow button is painted");
            let toasts = live.win.published.chrome_toast_rects();
            assert_eq!(toasts.len(), 1, "setup: the toast is shown");
            assert!(
                toasts[0].top() > button.rect.bottom(),
                "the toast at {:?} reaches the button at {:?}",
                toasts[0],
                button.rect
            );
        }

        /// The Save Layout prompt with `menu` open over it, and an entry the
        /// menu paints.
        fn menu_over_save_layout(menu: Menu) -> (Under, &'static str) {
            let mut under = Under::typed_in(window_for(menu), Dialog::SaveLayout);
            let shown = under.live.settle();
            let entry = match menu {
                Menu::Bar => {
                    let at = shown.at("Tab");
                    under.live.click(at);
                    "New Tab"
                }
                Menu::Tab => {
                    let at = shown.at("tab-b");
                    under.live.frame(vec![Event::PointerMoved(at)]);
                    under
                        .live
                        .frame(vec![secondary(at, true), secondary(at, false)]);
                    "Rename Tab\u{2026}"
                }
                Menu::Overflow => {
                    let at = shown.at(ChromeIcon::ChevronDown.rich_text().text());
                    under.live.click(at);
                    "tab-b"
                }
            };
            under.live.settle();
            assert!(
                egui::Popup::is_any_open(&under.live.ctx),
                "setup: {menu:?} did not open"
            );
            assert_eq!(under.seen(), seen_open("dev"), "setup: {menu:?}");
            (under, entry)
        }

        #[test]
        fn the_escape_that_closes_a_menu_leaves_the_save_layout_prompt() {
            for menu in [Menu::Bar, Menu::Tab, Menu::Overflow] {
                let (mut under, _) = menu_over_save_layout(menu);
                under
                    .live
                    .frame(vec![press(Key::Escape, Modifiers::NONE, true)]);
                hold(&mut under.live, Key::Escape, Modifiers::NONE, 3);
                assert!(!egui::Popup::is_any_open(&under.live.ctx), "{menu:?}");
                assert_eq!(under.seen(), seen_open("dev"), "{menu:?}");
                assert_eq!(per_pane(&under.live), nothing(), "{menu:?}");
                under.live.frame(tap_released(Key::Escape, Modifiers::NONE));
                under.live.settle();
                assert_eq!(under.seen(), seen_cancelled(), "{menu:?}");
            }
        }

        /// Press `Tab` until the menu entry `label` has the focus.
        fn focus_entry(live: &mut Live, label: &str) {
            let at = live.settle().at(label);
            focus_at(live, at, label);
        }

        /// Press `Tab` until what is at `at`, named `what`, has the focus.
        fn focus_at(live: &mut Live, at: Pos2, what: &str) {
            for _ in 0..120 {
                let focused = live.ctx.memory(egui::Memory::focused);
                let on_it = focused
                    .and_then(|id| egui::Context::read_response(&live.ctx, id))
                    .is_some_and(|response| response.rect.contains(at));
                if on_it {
                    return;
                }
                live.frame(tap_released(Key::Tab, Modifiers::NONE));
            }
            panic!("{what} never had the focus");
        }

        // The press opens the editor and its repeats arrive in it.
        #[test]
        fn a_rename_opened_by_enter_on_its_menu_entry_takes_no_repeat_of_it() {
            let mut live = Live::new(2);
            live.keys_sent();
            let at = live.settle().at("tab-a");
            live.frame(vec![Event::PointerMoved(at)]);
            live.frame(vec![secondary(at, true), secondary(at, false)]);
            focus_entry(&mut live, "Rename Tab\u{2026}");
            live.frame(vec![press(Key::Enter, Modifiers::NONE, true)]);
            assert!(live.win.renaming_tab.is_some(), "the press opens it");
            hold(&mut live, Key::Enter, Modifiers::NONE, 5);
            assert!(live.win.renaming_tab.is_some(), "still open");
            assert_eq!(live.win.tabs.active_tab().custom_name, None);
            live.frame(vec![text("dim")]);
            live.frame(tap_released(Key::Enter, Modifiers::NONE));
            live.settle();
            assert_eq!(
                live.win.tabs.active_tab().custom_name.as_deref(),
                Some("dim")
            );
            assert_eq!(per_pane(&live), nothing());
        }

        // This entry opens its editor in the frame of the press.
        #[test]
        fn a_group_editor_opened_by_enter_on_its_menu_entry_stays_open() {
            let mut live = Live::new(2);
            live.keys_sent();
            let shown = live.settle();
            live.click(shown.at("Tab"));
            focus_entry(&mut live, "Add Tab to New Group");
            live.frame(vec![press(Key::Enter, Modifiers::NONE, true)]);
            assert!(live.win.group_editor.is_some(), "the press opens it");
            hold(&mut live, Key::Enter, Modifiers::NONE, 5);
            live.frame(vec![text("dim")]);
            let editor = live.win.group_editor.as_ref().expect("still open");
            assert_eq!(editor.name, "dim");
            assert_eq!(per_pane(&live), nothing());
        }

        // The key is down before the editor is there.
        #[test]
        fn an_editor_opened_under_a_held_key_takes_no_repeat_of_it() {
            let mut failures = Vec::new();
            for dialog in DIALOGS {
                for key in [Key::Enter, Key::Escape] {
                    let context = format!("{dialog:?}: {key:?}");
                    let mut live = Live::new(2);
                    live.keys_sent();
                    live.gui.about_window_open = true;
                    live.settle();
                    live.frame(vec![press(key, Modifiers::NONE, true)]);
                    live.gui.about_window_open = false;
                    let mut under = Under {
                        live,
                        dialog,
                        group: None,
                    };
                    std::fs::write(under.live.layout_library().join("dev.toml"), THEIRS)
                        .expect("the library takes a file");
                    under.open(dialog);
                    for _ in 0..5 {
                        under.live.frame(vec![press(key, Modifiers::NONE, true)]);
                    }
                    // Typed while the key is still down.
                    under
                        .live
                        .frame(vec![text("de"), press(key, Modifiers::NONE, true)]);
                    under.live.frame(vec![press(key, Modifiers::NONE, false)]);
                    under.live.frame(vec![text("v")]);
                    under.live.settle();
                    let seen = under.seen();
                    check(&mut failures, &context, &seen, &seen_open("dev"));
                    assert_eq!(per_pane(&under.live), nothing(), "{context}");
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        /// Pick the first tab up and carry it, the button held. It is the one
        /// the menu bar's "Tab" dropdown does not cover.
        fn drag_a_tab(live: &mut Live) {
            let at = live.settle().at("tab-a");
            live.frame(vec![Event::PointerMoved(at)]);
            live.frame(vec![button(at, true)]);
            for step in [20.0, 60.0] {
                live.frame(vec![Event::PointerMoved(at + egui::vec2(step, 0.0))]);
            }
            assert!(live.win.dragging_tab.is_some(), "setup: it is dragged");
        }

        fn menu_is_open(live: &Live) -> bool {
            egui::Popup::is_any_open(&live.ctx)
        }

        // A prompt ranks above a menu, so the key is the prompt's and the menu
        // stays.
        #[test]
        fn a_key_that_answers_a_prompt_over_a_menu_leaves_the_menu() {
            for menu in [Menu::Bar, Menu::Tab, Menu::Overflow] {
                for key in [Key::Escape, Key::Enter] {
                    let context = format!("{menu:?}: {key:?}");
                    let (mut under, _) = menu_over_save_layout(menu);
                    under.cover(Cover::Broadcast);
                    assert!(menu_is_open(&under.live), "setup: {context}");
                    under.live.frame(tap_released(key, Modifiers::NONE));
                    under.live.settle();
                    assert!(!under.live.win.consent.is_open(), "{context}");
                    assert!(menu_is_open(&under.live), "{context}");
                    assert_eq!(under.seen(), seen_open("dev"), "{context}");
                    assert_eq!(per_pane(&under.live), nothing(), "{context}");
                }
            }
        }

        // With a menu open, `Enter` is the menu's even when no entry has the
        // focus.
        #[test]
        fn an_enter_under_a_menu_does_not_save_the_layout() {
            for menu in [Menu::Bar, Menu::Tab, Menu::Overflow] {
                let (mut under, _) = menu_over_save_layout(menu);
                under.enter();
                assert_eq!(under.seen(), seen_open("dev"), "{menu:?}");
                assert_eq!(per_pane(&under.live), nothing(), "{menu:?}");
            }
        }

        #[test]
        fn the_escape_that_cancels_a_tab_drag_is_its_alone() {
            for menu in [None, Some(Menu::Bar)] {
                let context = format!("{menu:?}");
                let mut under = menu.map_or_else(
                    || Under::typed(Dialog::SaveLayout),
                    |menu| menu_over_save_layout(menu).0,
                );
                drag_a_tab(&mut under.live);
                assert_eq!(
                    menu_is_open(&under.live),
                    menu.is_some(),
                    "setup: {context}"
                );
                under.live.frame(tap_released(Key::Escape, Modifiers::NONE));
                assert!(under.live.win.dragging_tab.is_none(), "{context}");
                assert_eq!(menu_is_open(&under.live), menu.is_some(), "{context}");
                assert_eq!(under.seen(), seen_open("dev"), "{context}");
            }
        }

        #[test]
        fn an_escape_that_answers_a_prompt_does_not_also_cancel_a_tab_drag() {
            let mut under = Under::typed(Dialog::SaveLayout);
            drag_a_tab(&mut under.live);
            open_prompt(&mut under.live, Cover::Close);
            under.live.frame(Vec::new());
            under.live.frame(Vec::new());
            assert!(
                under.live.win.dragging_tab.is_some(),
                "setup: still dragged"
            );
            under.live.frame(tap_released(Key::Escape, Modifiers::NONE));
            assert!(!under.live.win.consent.is_open(), "the prompt's");
            assert!(under.live.win.dragging_tab.is_some(), "not the drag's");
            assert_eq!(under.seen(), seen_open("dev"));
        }

        /// The Save Layout prompt with nothing typed.
        fn unnamed() -> Under {
            let under = Under::opened(Dialog::SaveLayout);
            assert_eq!(under.seen(), seen_open(""), "setup");
            under
        }

        #[test]
        fn an_enter_with_no_name_drops_nothing_typed_with_it() {
            let enter = || tap_released(Key::Enter, Modifiers::NONE);

            let mut under = unnamed();
            let mut events = enter();
            events.push(text("d"));
            under.live.frame(events);
            under.live.settle();
            assert_eq!(under.seen(), seen_open("d"));
            assert_eq!(saved_layouts(&under.live), ["dev.toml"], "nothing saved");

            let mut under = unnamed();
            under.live.frame(enter());
            under.live.settle();
            assert_eq!(under.seen(), seen_open(""), "alone, it does nothing");
            under.live.frame(vec![text("d")]);
            under.live.settle();
            assert_eq!(under.seen(), seen_open("d"));

            for leading in [false, true] {
                let mut under = unnamed();
                let mut events = if leading { enter() } else { Vec::new() };
                events.push(text("dev"));
                events.extend(enter());
                under.live.frame(events);
                under.live.settle();
                assert_eq!(under.seen(), seen_applied("dev"), "leading: {leading}");
                under.then_types_at_the_shell("saved");
            }
        }

        // What has no field of its own, and ranks below, changes nothing.
        #[test]
        fn about_and_welcome_under_a_dialog_behave_as_before() {
            for title in [ABOUT_TITLE, WELCOME_TITLE] {
                let show = |live: &mut Live| {
                    if title == ABOUT_TITLE {
                        live.gui.about_window_open = true;
                    } else {
                        live.gui.welcome.open();
                    }
                    live.settle();
                };
                let open = |live: &Live| {
                    if title == ABOUT_TITLE {
                        live.gui.about_window_open
                    } else {
                        live.gui.welcome.is_open()
                    }
                };

                let mut under = Under::typed(Dialog::SaveLayout);
                show(&mut under.live);
                under.enter();
                assert_eq!(under.seen(), seen_applied("dev"), "{title}");
                assert!(open(&under.live), "{title}");

                let mut under = Under::typed(Dialog::SaveLayout);
                show(&mut under.live);
                under.cover(Cover::Close);
                under.dismiss();
                assert!(open(&under.live), "{title}");
                under.live.frame(tap_released(Key::Escape, Modifiers::NONE));
                under.live.settle();
                assert_eq!(under.seen(), seen_cancelled(), "{title}");
                assert!(open(&under.live), "{title}");
                assert_eq!(per_pane(&under.live), nothing(), "{title}");
            }
        }

        /// An entry of the terminal's right-click menu.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum Entry {
            SelectAll,
            Paste,
        }

        const ENTRIES: [Entry; 2] = [Entry::SelectAll, Entry::Paste];
        const COVERS: [Cover; 3] = [Cover::Close, Cover::Paste, Cover::Broadcast];

        impl Entry {
            const fn label(self) -> &'static str {
                match self {
                    Self::SelectAll => "Select All",
                    Self::Paste => "Paste",
                }
            }
        }

        /// What the entries have done.
        #[derive(Debug, PartialEq, Eq)]
        struct Done {
            selected: bool,
            pastes_asked: usize,
        }

        const NOTHING_DONE: Done = Done {
            selected: false,
            pastes_asked: 0,
        };

        const fn done_by(entry: Entry) -> Done {
            Done {
                selected: matches!(entry, Entry::SelectAll),
                pastes_asked: match entry {
                    Entry::SelectAll => 0,
                    Entry::Paste => 1,
                },
            }
        }

        fn done(live: &Live) -> Done {
            let pane = live.win.tabs.active_tab().active_pane();
            let view = &pane.expect("an active pane").view_state;
            Done {
                selected: view.selection.has_selection(),
                pastes_asked: live.paste_requests,
            }
        }

        /// A window whose terminal shows text, with its right-click menu open
        /// below where a prompt is drawn.
        fn with_context_menu() -> Live {
            let mut live = Live::new(2);
            live.program_prints(b"hello");
            let at = egui::pos2(100.0, 500.0);
            live.frame(vec![Event::PointerMoved(at)]);
            live.frame(vec![secondary(at, true)]);
            live.frame(vec![secondary(at, false)]);
            live.settle();
            assert!(context_menu_open(&live), "setup: the menu is open");
            live
        }

        fn key_events(key: Key, modifiers: Modifiers) -> Vec<Event> {
            let mut events = tap_released(key, modifiers);
            if key == Key::Space {
                events.insert(1, text(" "));
            }
            events
        }

        const KEYS: [(Key, Modifiers); 3] = [
            (Key::Enter, Modifiers::NONE),
            (Key::Space, Modifiers::NONE),
            (Key::Enter, CTRL),
        ];

        /// The key that confirms `cover`.
        fn confirms(cover: Cover) -> Vec<Event> {
            let modifiers = match cover {
                Cover::Close | Cover::Paste => CTRL,
                Cover::Broadcast => Modifiers::NONE,
            };
            tap_released(Key::Enter, modifiers)
        }

        /// When the input reaches the window, against the prompt over the menu.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum When {
            Up,
            Arriving,
            Answered,
        }

        const WHENS: [When; 3] = [When::Up, When::Arriving, When::Answered];

        fn under_prompt(live: &mut Live, cover: Cover, when: When, input: Vec<Event>) {
            open_prompt(live, cover);
            if when != When::Arriving {
                live.settle();
                assert!(live.win.consent.is_open(), "setup: {cover:?}");
            }
            let mut events = if when == When::Answered {
                confirms(cover)
            } else {
                Vec::new()
            };
            events.extend(input);
            live.frame(events);
            live.settle();
            if when == When::Answered {
                assert!(!live.win.consent.is_open(), "setup: {cover:?} answered");
            }
        }

        /// Answer a prompt left open, after which the menu is still there and
        /// `entry` works by `Enter`.
        fn then_the_entry_works(live: &mut Live, entry: Entry, context: &str) {
            if live.win.consent.is_open() {
                live.frame(tap_released(Key::Escape, Modifiers::NONE));
                live.settle();
                assert!(!live.win.consent.is_open(), "setup: {context}");
            }
            assert!(context_menu_open(live), "the menu stays: {context}");
            assert_eq!(done(live), NOTHING_DONE, "{context}");
            focus_entry(live, entry.label());
            live.frame(tap_released(Key::Enter, Modifiers::NONE));
            live.settle();
            assert_eq!(done(live), done_by(entry), "afterwards: {context}");
            assert!(!context_menu_open(live), "afterwards: {context}");
        }

        /// Every time and key for one focused entry under one cover.
        fn a_prompt_leaves_the_focused_entry_alone(entry: Entry, cover: Cover) {
            let mut failures = Vec::new();
            for when in WHENS {
                for (key, modifiers) in KEYS {
                    let context =
                        format!("{entry:?} under {cover:?} {when:?}: {key:?} {modifiers:?}");
                    let mut live = with_context_menu();
                    focus_entry(&mut live, entry.label());
                    live.keys_sent();
                    under_prompt(&mut live, cover, when, key_events(key, modifiers));
                    assert_eq!(per_pane(&live), nothing(), "{context}");
                    if done(&live) == NOTHING_DONE {
                        then_the_entry_works(&mut live, entry, &context);
                    } else {
                        failures.push(format!("{context}: {:?}", done(&live)));
                    }
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        /// One test per entry and cover, so that they run in parallel. The
        /// same list builds a `match` over every pair, so a new entry or cover
        /// does not compile until it has a test here.
        macro_rules! a_test_per_entry_and_cover {
            ($($name:ident: $entry:ident under $cover:ident;)+) => {
                $(
                    #[test]
                    fn $name() {
                        a_prompt_leaves_the_focused_entry_alone(Entry::$entry, Cover::$cover);
                    }
                )+

                const _: fn(Entry, Cover) -> &'static str = |entry, cover| match (entry, cover) {
                    $((Entry::$entry, Cover::$cover) => stringify!($name),)+
                };
            };
        }

        a_test_per_entry_and_cover! {
            a_prompt_over_a_focused_menu_entry_leaves_it_alone_select_all_close:
                SelectAll under Close;
            a_prompt_over_a_focused_menu_entry_leaves_it_alone_select_all_paste:
                SelectAll under Paste;
            a_prompt_over_a_focused_menu_entry_leaves_it_alone_select_all_broadcast:
                SelectAll under Broadcast;
            a_prompt_over_a_focused_menu_entry_leaves_it_alone_paste_close:
                Paste under Close;
            a_prompt_over_a_focused_menu_entry_leaves_it_alone_paste_paste:
                Paste under Paste;
            a_prompt_over_a_focused_menu_entry_leaves_it_alone_paste_broadcast:
                Paste under Broadcast;
        }

        #[test]
        fn a_click_on_a_menu_entry_under_a_prompt_does_nothing() {
            let mut failures = Vec::new();
            for entry in ENTRIES {
                for cover in COVERS {
                    for when in WHENS {
                        let context = format!("{entry:?} under {cover:?} {when:?}");
                        let mut live = with_context_menu();
                        let at = live.settle().at(entry.label());
                        live.frame(vec![Event::PointerMoved(at)]);
                        live.keys_sent();
                        let click = vec![button(at, true), button(at, false)];
                        under_prompt(&mut live, cover, when, click);
                        assert_eq!(per_pane(&live), nothing(), "{context}");
                        if done(&live) != NOTHING_DONE {
                            failures.push(format!("{context}: {:?}", done(&live)));
                        } else if context_menu_open(&live) {
                            then_the_entry_works(&mut live, entry, &context);
                        } else {
                            failures.push(format!("{context}: the menu closed"));
                        }
                    }
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        #[test]
        fn with_no_prompt_a_menu_entry_works_by_key_and_by_click() {
            for entry in ENTRIES {
                for (key, modifiers) in KEYS {
                    let context = format!("{entry:?}: {key:?} {modifiers:?}");
                    let mut live = with_context_menu();
                    focus_entry(&mut live, entry.label());
                    live.frame(key_events(key, modifiers));
                    live.settle();
                    assert_eq!(done(&live), done_by(entry), "{context}");
                    assert!(!context_menu_open(&live), "{context}");
                }
                let mut live = with_context_menu();
                let at = live.settle().at(entry.label());
                live.click(at);
                live.settle();
                assert_eq!(done(&live), done_by(entry), "{entry:?}: click");
                assert!(!context_menu_open(&live), "{entry:?}: click");
            }
        }

        // A list that was open as the frame began and closes in it holds the
        // terminals for that frame alone. A list opens at the end of a frame,
        // so in its first one the menu was still enabled in the frame before.
        #[test]
        fn a_click_on_a_menu_entry_as_a_list_closes_does_nothing() {
            let mut failures = Vec::new();
            for entry in ENTRIES {
                for list in [
                    KeyAction::OpenCommandPalette,
                    KeyAction::NewTabWithPreset,
                    KeyAction::LoadLayout,
                ] {
                    for drawn in [ListDrawn::NotYet, ListDrawn::Before] {
                        let context = format!("{entry:?} as {list:?} closes, drawn {drawn:?}");
                        let mut live = with_context_menu();
                        let at = live.settle().at(entry.label());
                        live.frame(vec![Event::PointerMoved(at)]);
                        open_unsettled(&mut live, list);
                        if drawn == ListDrawn::Before {
                            live.settle();
                        }
                        assert!(live.gui.modal_open(&live.win), "setup: {context}");
                        assert!(context_menu_open(&live), "setup: {context}");
                        let mut events = vec![button(at, true), button(at, false)];
                        events.extend(tap_released(Key::Escape, Modifiers::NONE));
                        live.frame(events);
                        assert!(!live.gui.modal_open(&live.win), "setup: {context}");
                        live.settle();
                        assert_eq!(per_pane(&live), nothing(), "{context}");
                        if done(&live) == NOTHING_DONE {
                            then_the_entry_works(&mut live, entry, &context);
                        } else {
                            failures.push(format!("{context}: {:?}", done(&live)));
                        }
                    }
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        /// Whether a list has had a frame of its own.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum ListDrawn {
            NotYet,
            Before,
        }

        const SPACE_AND_ENTER: [(Key, Modifiers); 3] = [
            (Key::Enter, Modifiers::NONE),
            (Key::Enter, CTRL),
            (Key::Space, Modifiers::NONE),
        ];

        /// What a tab bar or menu entry could change.
        fn tabs_and_editors(live: &Live) -> (usize, usize, bool, bool, bool) {
            (
                live.win.tabs.tab_count(),
                live.win.tabs.active_index(),
                live.win.renaming_tab.is_some(),
                live.win.group_editor.is_some(),
                menu_is_open(live),
            )
        }

        /// A window with `menu` open over the terminal, and an entry of it.
        fn with_menu(menu: Menu) -> (Live, &'static str) {
            let mut live = window_for(menu);
            live.keys_sent();
            let shown = live.settle();
            let entry = match menu {
                Menu::Bar => {
                    live.click(shown.at("Tab"));
                    "New Tab"
                }
                Menu::Tab => {
                    let at = shown.at("tab-a");
                    live.frame(vec![Event::PointerMoved(at)]);
                    live.frame(vec![secondary(at, true), secondary(at, false)]);
                    "Rename Tab\u{2026}"
                }
                Menu::Overflow => {
                    live.click(shown.at(ChromeIcon::ChevronDown.rich_text().text()));
                    "tab-b"
                }
            };
            live.settle();
            assert!(menu_is_open(&live), "setup: {menu:?} did not open");
            (live, entry)
        }

        #[test]
        fn a_key_on_a_focused_menu_entry_under_a_prompt_leaves_it_alone() {
            let mut failures = Vec::new();
            for menu in [Menu::Bar, Menu::Tab, Menu::Overflow] {
                for (key, modifiers) in SPACE_AND_ENTER {
                    let context = format!("{menu:?}: {key:?} {modifiers:?}");
                    let (mut live, entry) = with_menu(menu);
                    focus_entry(&mut live, entry);
                    open_prompt(&mut live, Cover::Broadcast);
                    live.settle();
                    let before = tabs_and_editors(&live);
                    assert!(before.4, "setup: {context}");
                    live.frame(key_events(key, modifiers));
                    live.settle();
                    let after = tabs_and_editors(&live);
                    if after != before {
                        failures.push(format!("{context}: {before:?} to {after:?}"));
                        continue;
                    }
                    // `Enter` answers this prompt, and `Space` does not.
                    assert_eq!(live.win.consent.is_open(), key == Key::Space, "{context}");
                    assert_eq!(per_pane(&live), nothing(), "{context}");
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        /// A button of the menu bar or the tab bar that is not an entry of an
        /// open menu.
        #[derive(Debug, Clone, Copy)]
        enum BarButton {
            Menu,
            Close,
            NewTab,
            Tab,
        }

        /// Where `button` is in a window of two tabs.
        fn bar_button_at(live: &mut Live, button: BarButton) -> Pos2 {
            let shown = live.settle();
            match button {
                BarButton::Menu => shown.at("Edit"),
                // It paints no text: the right end of the active tab.
                BarButton::Close => egui::pos2(233.0, shown.at("tab-a").y),
                BarButton::NewTab => shown.at("+"),
                BarButton::Tab => shown.at("tab-b"),
            }
        }

        #[test]
        fn a_key_on_a_focused_bar_button_under_a_prompt_leaves_it_alone() {
            let mut failures = Vec::new();
            for button in [
                BarButton::Menu,
                BarButton::Close,
                BarButton::NewTab,
                BarButton::Tab,
            ] {
                for (key, modifiers) in SPACE_AND_ENTER {
                    let context = format!("{button:?}: {key:?} {modifiers:?}");
                    // The terminal keeps `Tab` for itself, unless something
                    // holds it: "About" does, and reads none of these keys.
                    let held = || {
                        let mut live = Live::new(2);
                        live.gui.about_window_open = true;
                        live
                    };
                    let mut live = held();
                    let at = bar_button_at(&mut live, button);
                    focus_at(&mut live, at, &context);
                    // With no prompt the key works the button.
                    let before = tabs_and_editors(&live);
                    live.frame(key_events(key, modifiers));
                    live.settle();
                    let worked = tabs_and_editors(&live) != before || live.win.consent.is_open();
                    assert!(worked, "setup: {context}");

                    let mut live = held();
                    focus_at(&mut live, at, &context);
                    live.keys_sent();
                    open_prompt(&mut live, Cover::Broadcast);
                    live.settle();
                    let before = tabs_and_editors(&live);
                    live.frame(key_events(key, modifiers));
                    live.settle();
                    let after = tabs_and_editors(&live);
                    if after != before {
                        let prompt = live.win.consent.is_open();
                        failures.push(format!(
                            "{context}: {before:?} to {after:?}, prompt open {prompt}"
                        ));
                    }
                    assert_eq!(per_pane(&live), nothing(), "{context}");
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        // The key is kept from the menus only: the prompt's own button has it.
        #[test]
        fn space_on_a_prompts_button_works_with_a_menu_open_under_it() {
            for menu in [Menu::Bar, Menu::Tab, Menu::Overflow] {
                let (mut live, _) = with_menu(menu);
                open_prompt(&mut live, Cover::Broadcast);
                focus_entry(&mut live, "Enable Broadcast");
                live.frame(key_events(Key::Space, Modifiers::NONE));
                live.settle();
                assert!(!live.win.consent.is_open(), "{menu:?}");
            }
        }

        #[test]
        fn a_prompts_text_field_gets_its_space_with_a_menu_open_under_it() {
            for menu in [Menu::Bar, Menu::Tab, Menu::Overflow] {
                let (mut live, _) = with_menu(menu);
                open_prompt(&mut live, Cover::Paste);
                focus_entry(&mut live, "Edit and Paste");
                live.frame(key_events(Key::Space, Modifiers::NONE));
                live.settle();
                live.frame(key_events(Key::Space, Modifiers::NONE));
                live.settle();
                let ran = live.frame(tap_released(Key::Enter, CTRL));
                let ConsentOutcome::Confirmed(ConsentRequest::Paste(paste)) = ran.consent else {
                    panic!("{menu:?}: {:?}", ran.consent);
                };
                let pasted = paste.confirmed_payload();
                assert_eq!(pasted.len(), "sudo ls ".len(), "{menu:?}: {pasted:?}");
                assert_eq!(pasted.replacen(' ', "", 2), "sudols", "{menu:?}");
            }
        }

        /// A menu entry that opens an editor.
        #[derive(Debug, Clone, Copy)]
        enum Opener {
            GroupFromBar,
            GroupFromTab,
            RenameFromTab,
            SaveFromLayouts,
        }

        const OPENERS: [Opener; 4] = [
            Opener::GroupFromBar,
            Opener::GroupFromTab,
            Opener::RenameFromTab,
            Opener::SaveFromLayouts,
        ];

        /// A window with `opener`'s entry focused in its open menu.
        fn on_opener(opener: Opener) -> Live {
            let mut live = Live::new(2);
            live.keys_sent();
            let shown = live.settle();
            match opener {
                Opener::GroupFromBar => {
                    live.click(shown.at("Tab"));
                    focus_entry(&mut live, "Add Tab to New Group");
                }
                Opener::GroupFromTab | Opener::RenameFromTab => {
                    let at = shown.at("tab-a");
                    live.frame(vec![Event::PointerMoved(at)]);
                    live.frame(vec![secondary(at, true), secondary(at, false)]);
                    let entry = if matches!(opener, Opener::GroupFromTab) {
                        "Add Tab to New Group"
                    } else {
                        "Rename Tab\u{2026}"
                    };
                    focus_entry(&mut live, entry);
                }
                Opener::SaveFromLayouts => {
                    live.click(shown.at("Layouts"));
                    focus_entry(&mut live, "Save Layout");
                }
            }
            live
        }

        /// The name in the editor `opener` opens, while it is open.
        fn opened_name(live: &Live, opener: Opener) -> Option<String> {
            match opener {
                Opener::GroupFromBar | Opener::GroupFromTab => live
                    .win
                    .group_editor
                    .as_ref()
                    .map(|editor| editor.name.clone()),
                Opener::RenameFromTab => live
                    .win
                    .renaming_tab
                    .map(|_| live.win.rename_buffer.clone()),
                Opener::SaveFromLayouts => live.gui.pending_save_layout.clone(),
            }
        }

        /// The press of `key` with `typed` after it, in one frame.
        fn opening_press(key: Key, typed: &[&str]) -> Vec<Event> {
            let mut events = key_events(key, Modifiers::NONE);
            let at = events.len() - 1;
            for (offset, &more) in typed.iter().enumerate() {
                events.insert(at + offset, text(more));
            }
            events
        }

        /// Whether `opener`'s editor is drawn in the frame its entry is chosen
        /// in, and so reads that frame's text.
        const fn draws_at_once(opener: Opener) -> bool {
            matches!(opener, Opener::GroupFromBar | Opener::SaveFromLayouts)
        }

        #[test]
        fn the_press_that_opens_an_editor_is_not_typed_into_it() {
            let mut failures = Vec::new();
            for opener in OPENERS {
                let mut cases = vec![
                    ("Enter", opening_press(Key::Enter, &[]), ""),
                    ("Space", opening_press(Key::Space, &[]), ""),
                ];
                if draws_at_once(opener) {
                    cases.extend([
                        ("Space, ab", opening_press(Key::Space, &["ab"]), "ab"),
                        // A second space is the user's, and so is one typed
                        // with another key.
                        ("Space, a space", opening_press(Key::Space, &[" "]), " "),
                        ("Enter, a space", opening_press(Key::Enter, &[" "]), " "),
                    ]);
                }
                for (what, events, typed) in cases {
                    let context = format!("{opener:?}: {what}");
                    let mut live = on_opener(opener);
                    live.frame(events);
                    live.settle();
                    let name = opened_name(&live, opener);
                    if name.as_deref() != Some(typed) {
                        failures.push(format!("{context}: {name:?}, not {typed:?}"));
                        continue;
                    }
                    live.frame(vec![text("z")]);
                    live.settle();
                    let name = opened_name(&live, opener);
                    assert_eq!(name, Some(format!("{typed}z")), "{context}");
                    assert_eq!(per_pane(&live), nothing(), "{context}");
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        // A click chooses the entry, so there is no press to leave out.
        #[test]
        fn text_typed_in_the_frame_a_click_opens_an_editor_reaches_it() {
            let mut failures = Vec::new();
            for opener in OPENERS.into_iter().filter(|&opener| draws_at_once(opener)) {
                let mut live = on_opener(opener);
                let entry = match opener {
                    Opener::GroupFromBar | Opener::GroupFromTab => "Add Tab to New Group",
                    Opener::RenameFromTab => "Rename Tab\u{2026}",
                    Opener::SaveFromLayouts => "Save Layout",
                };
                let at = live.settle().at(entry);
                live.frame(vec![Event::PointerMoved(at)]);
                live.frame(vec![button(at, true)]);
                live.frame(vec![button(at, false), text("ab")]);
                live.settle();
                let name = opened_name(&live, opener);
                if name.as_deref() != Some("ab") {
                    failures.push(format!("{opener:?}: {name:?}"));
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }

        /// What takes the focus from a rename after a prompt has been over it.
        #[derive(Debug, Clone, Copy)]
        enum Leaving {
            AnotherField,
            Click,
            Tab,
        }

        #[test]
        fn a_rename_that_was_covered_is_still_cancelled_by_leaving_it() {
            for leaving in [Leaving::AnotherField, Leaving::Click, Leaving::Tab] {
                let mut under = Under::typed(Dialog::Rename);
                under.cover(Cover::Broadcast);
                under.dismiss();
                under.live.settle();
                assert_eq!(under.seen(), seen_open("dev"), "setup: {leaving:?}");
                match leaving {
                    Leaving::AnotherField => {
                        let other = egui::Id::unique("another field");
                        under
                            .live
                            .ctx
                            .memory_mut(|memory| memory.request_focus(other));
                        under.live.frame(Vec::new());
                    }
                    Leaving::Click => {
                        under.live.click(egui::pos2(900.0, 700.0));
                    }
                    Leaving::Tab => {
                        under.live.frame(tap_released(Key::Tab, Modifiers::NONE));
                    }
                }
                under.live.settle();
                assert_eq!(under.seen(), seen_cancelled(), "{leaving:?}");
            }
        }

        // The pane was held by the list and not drawn while another tab was
        // shown, so nothing of that hold is left when it is drawn again.
        #[test]
        fn a_shell_left_under_a_list_takes_the_first_thing_typed_back_in_it() {
            for list in [KeyAction::NewTabWithPreset, KeyAction::LoadLayout] {
                let mut live = Live::new(2);
                live.keys_sent();
                let shell = live.focused();
                open_unsettled(&mut live, list);
                let shown = live.settle();
                live.click(shown.at("tab-b"));
                live.settle();
                assert_eq!(live.win.tabs.active_index(), 1, "setup: {list:?}");
                assert!(live.gui.modal_open(&live.win), "setup: {list:?} stays");
                live.frame(tap_released(Key::Escape, Modifiers::NONE));
                live.settle();
                assert!(!live.gui.modal_open(&live.win), "setup: {list:?} closed");
                let at = live.settle().at("tab-a");
                live.frame(vec![Event::PointerMoved(at)]);
                live.frame(vec![button(at, true)]);
                live.frame(vec![button(at, false), text("abc")]);
                live.settle();
                assert_eq!(live.win.tabs.active_index(), 0, "setup: {list:?}");
                assert_eq!(per_pane(&live), only(shell, "abc"), "{list:?}");
            }
        }
    }

    // ── Hints mode, from key presses to what is copied or opened ────

    use crate::gui::frame_wake::FrameRequest;
    use crate::gui::link_open::{LinkFailure, LinkReport};
    use crate::gui::panes::copy_request::CopyNotice;
    use crate::gui::terminal::input::ResetRefusal;
    use crate::gui::terminal::middle_click::MiddleClickPasteRequest;
    use crate::gui::terminal::widget::PaneShowOutcome;
    use crate::gui::toast::{ToastKind, ToastPlacement};

    const ADDRESS: &str = "https://a.example/";

    /// The app's configuration as the loader reads it from a file whose
    /// `[keybindings]` hold `bindings`.
    fn loaded(bindings: &str) -> Config {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, format!("[keybindings]\n{bindings}\n")).expect("written");
        freminal_common::config::load_config(Some(&path)).expect("the config loads")
    }

    /// Two panes with every key broadcast to both, the focused one running a
    /// program that printed `program` and a link.
    fn showing_a_link(config: &Config, program: &[u8]) -> Live {
        let mut live = Live::configured(1, config);
        live.split_in_two(SplitDirection::Horizontal);
        let link = format!("\x1b]8;;{ADDRESS}\x1b\\{ADDRESS}\x1b]8;;\x1b\\");
        live.program_prints([program, link.as_bytes()].concat().as_slice());
        live.win.tabs.active_tab_mut().broadcast_input = true;
        live.settle();
        live.keys_sent();
        live
    }

    /// What some frames asked to have copied and opened.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Picked {
        copied: Vec<String>,
        opened: Vec<String>,
    }

    impl Picked {
        fn add(&mut self, ran: Ran) {
            self.copied.extend(ran.copied);
            self.opened.extend(ran.opened);
        }

        fn copy() -> Self {
            Self {
                copied: vec![ADDRESS.to_owned()],
                opened: Vec::new(),
            }
        }

        fn open() -> Self {
            Self {
                copied: Vec::new(),
                opened: vec![ADDRESS.to_owned()],
            }
        }
    }

    /// How the second letter of a tag is typed.
    #[derive(Debug, Clone, Copy)]
    enum Second {
        Plain,
        Shifted,
    }

    impl Second {
        fn picks(self) -> Picked {
            match self {
                Self::Plain => Picked::copy(),
                Self::Shifted => Picked::open(),
            }
        }

        fn press(self, keys: OneFrame) -> OneFrame {
            match self {
                Self::Plain => keys.press(TestKey::letter('a')),
                Self::Shifted => keys.shifted('a'),
            }
        }
    }

    /// Press and release Control+Shift and `letter`, each in a frame.
    fn type_chord(live: &mut Live, letter: char) {
        for stroke in [KeyStroke::Press, KeyStroke::Release] {
            frame()
                .chord(TestKey::letter(letter), stroke, CTRL_SHIFT)
                .run(live);
        }
    }

    /// Type the tag `aa`, a letter to a frame, and see the frames out.
    fn type_tag(live: &mut Live, second: Second) -> Picked {
        let a = TestKey::letter('a');
        let mut picked = Picked::default();
        picked.add(frame().press(a).release(a).run(live));
        picked.add(second.press(frame()).run(live));
        picked.add(frame().release(a).run(live));
        picked.add(live.frame(Vec::new()));
        if matches!(second, Second::Shifted) {
            assert_eq!(picked, Picked::default(), "nothing opens before Enter");
            return answer(live);
        }
        picked
    }

    /// See the question about [`ADDRESS`], then press and release Enter.
    #[track_caller]
    fn answer(live: &mut Live) -> Picked {
        let mut picked = Picked::default();
        let ran = live.settle();
        assert!(
            ran.texts
                .iter()
                .any(|(t, _)| t.contains(ADDRESS) && t.contains("Enter opens it.")),
            "setup: asked"
        );
        picked.add(ran);
        assert_eq!(picked, Picked::default(), "nothing opens before Enter");
        for stroke in [KeyStroke::Press, KeyStroke::Release] {
            picked.add(frame().stroke(TestKey::ENTER, stroke).run(live));
        }
        picked
    }

    /// No pane has been sent anything, and a key typed now is.
    fn assert_the_programs_got_only_what_is_typed_now(live: &mut Live, context: &str) {
        assert_eq!(per_pane(live), [], "{context}");
        frame().press(TestKey::letter('q')).run(live);
        assert_eq!(per_pane(live).len(), 2, "a key arrives again: {context}");
    }

    #[test]
    fn a_shortcut_from_a_config_file_picks_a_link() {
        // One shortcut, and a list that keeps the default.
        for (setting, shortcuts) in [
            (r#"enter_hints_mode = "Ctrl+Shift+J""#, &['j'][..]),
            (
                r#"enter_hints_mode = ["Ctrl+Shift+E", "Ctrl+Shift+J"]"#,
                &['j', 'e'],
            ),
        ] {
            let config = loaded(setting);
            for program in PROGRAMS {
                for &shortcut in shortcuts {
                    for second in [Second::Plain, Second::Shifted] {
                        let context = format!("{setting}, {program:?}, {shortcut}, {second:?}");
                        let mut live = showing_a_link(&config, program);
                        type_chord(&mut live, shortcut);
                        assert_eq!(type_tag(&mut live, second), second.picks(), "{context}");
                        assert_the_programs_got_only_what_is_typed_now(&mut live, &context);
                    }
                }
            }
        }
    }

    #[test]
    fn the_default_shortcut_reaches_the_programs_once_another_replaces_it() {
        let config = loaded(r#"enter_hints_mode = "Ctrl+Shift+J""#);
        for program in PROGRAMS {
            let mut live = showing_a_link(&config, program);
            assert_eq!(per_pane(&live), [], "setup: {program:?}");
            type_chord(&mut live, 'e');
            assert_eq!(per_pane(&live).len(), 2, "{program:?}");
            let picked = type_tag(&mut live, Second::Plain);
            assert_eq!(picked, Picked::default(), "{program:?}");
        }
    }

    #[test]
    fn hints_mode_is_picked_from_the_palette_with_nothing_bound_to_it() {
        let config = loaded(r#"enter_hints_mode = "none""#);
        for program in PROGRAMS {
            for second in [Second::Plain, Second::Shifted] {
                let context = format!("{program:?}, {second:?}");
                let mut live = showing_a_link(&config, program);
                assert_eq!(
                    live.gui.binding_map.combo_for(KeyAction::EnterHintsMode),
                    None,
                    "setup"
                );
                type_chord(&mut live, 'p');
                frame().event(text("hints")).run(&mut live);
                for stroke in [KeyStroke::Press, KeyStroke::Release] {
                    frame().stroke(TestKey::ENTER, stroke).run(&mut live);
                }
                assert_eq!(type_tag(&mut live, second), second.picks(), "{context}");
                assert_the_programs_got_only_what_is_typed_now(&mut live, &context);
            }
        }
    }

    // Shift is not carried out of the frame of the shortcut, so a link typed
    // ahead is copied and never opened.
    #[test]
    fn a_tag_typed_in_the_frame_of_the_shortcut_copies_its_target() {
        let a = TestKey::letter('a');
        let e = TestKey::letter('e');
        for program in PROGRAMS {
            for second in [Second::Plain, Second::Shifted] {
                let context = format!("{program:?}, {second:?}");
                let mut live = showing_a_link(&Config::default(), program);
                let keys = frame()
                    .chord(e, KeyStroke::Press, CTRL_SHIFT)
                    .chord(e, KeyStroke::Release, CTRL_SHIFT)
                    .press(a)
                    .release(a);
                let mut picked = Picked::default();
                picked.add(second.press(keys).release(a).run(&mut live));
                picked.add(live.frame(Vec::new()));
                picked.add(live.frame(Vec::new()));
                assert_eq!(picked, Picked::copy(), "{context}");
                assert_the_programs_got_only_what_is_typed_now(&mut live, &context);
            }
        }
    }

    #[test]
    fn a_letter_typed_before_the_shortcut_is_the_programs_and_no_part_of_a_tag() {
        let a = TestKey::letter('a');
        let e = TestKey::letter('e');
        let mut live = showing_a_link(&Config::default(), b"");
        let mut picked = Picked::default();
        let keys = frame()
            .press(a)
            .release(a)
            .chord(e, KeyStroke::Press, CTRL_SHIFT)
            .chord(e, KeyStroke::Release, CTRL_SHIFT)
            .press(a)
            .release(a);
        picked.add(keys.run(&mut live));
        picked.add(live.frame(Vec::new()));
        assert_eq!(picked, Picked::default(), "one letter of the tag");
        let sent: Vec<String> = per_pane(&live).into_iter().map(|(_, sent)| sent).collect();
        assert_eq!(sent, ["a", "a"], "the first, to both panes");
    }

    // ── Shift before the tags have been seen ────────────────────────

    /// Press and release `a` and then Shift and `a`: the tag `aa`, asking for
    /// its link to be opened.
    fn shifted_tag(keys: OneFrame) -> OneFrame {
        let a = TestKey::letter('a');
        keys.press(a).release(a).shifted('a').release(a)
    }

    #[test]
    fn a_link_typed_in_the_first_frame_after_the_shortcut_is_copied() {
        for program in PROGRAMS {
            // Nothing is drawn between the shortcut and the tag.
            let mut live = showing_a_link(&Config::default(), program);
            let e = TestKey::letter('e');
            let ran = frame()
                .chord(e, KeyStroke::Press, CTRL_SHIFT)
                .run(&mut live);
            assert_eq!(
                ran.texts.iter().filter(|(t, _)| t == "aa").count(),
                0,
                "setup"
            );
            let ran = shifted_tag(frame()).run(&mut live);
            let mut picked = Picked::default();
            picked.add(ran);
            picked.add(live.frame(Vec::new()));
            assert_eq!(picked, Picked::copy(), "{program:?}");
            assert_the_programs_got_only_what_is_typed_now(&mut live, "ahead of the tags");
        }
    }

    #[test]
    fn tags_seen_before_a_dialog_hid_them_still_count_as_seen() {
        let mut live = showing_a_link(&Config::default(), b"");
        type_chord(&mut live, 'e');
        live.settle();
        live.gui.about_window_open = true;
        let ran = live.settle();
        assert_eq!(
            ran.texts.iter().filter(|(t, _)| t == "aa").count(),
            0,
            "setup: hidden"
        );
        live.gui.about_window_open = false;
        // The first frame the mode has the keyboard again holds the tag.
        let mut picked = Picked::default();
        picked.add(shifted_tag(frame()).run(&mut live));
        assert_eq!(picked, Picked::default());
        assert_eq!(answer(&mut live), Picked::open());
    }

    // ── A mode asked for in a pane that left the screen ─────────────

    /// Two tabs, the first focused, with keys bound to switch and to hint.
    fn two_tabs() -> Live {
        let mut live = Live::configured(2, &loaded(r#"next_tab = "Ctrl+Shift+J""#));
        live.program_prints(b"1234");
        for tab in [1, 0] {
            live.win.tabs.switch_to(tab).expect("there are two tabs");
            live.settle();
        }
        live.keys_sent();
        live
    }

    /// The panes, of every tab, that are in hints mode.
    fn hinting_panes(live: &Live) -> Vec<PaneId> {
        live.win
            .tabs
            .iter()
            .flat_map(|tab| tab.pane_tree.iter_panes().expect("the tree has panes"))
            .filter(|pane| pane.view_state.hints.is_open())
            .map(|pane| pane.id)
            .collect()
    }

    fn pressed_and_released(keys: OneFrame, letter: char) -> OneFrame {
        let key = TestKey::letter(letter);
        keys.chord(key, KeyStroke::Press, CTRL_SHIFT)
            .chord(key, KeyStroke::Release, CTRL_SHIFT)
    }

    /// Back to the first tab: nothing is in the mode, and a key typed is the
    /// program's.
    #[track_caller]
    fn assert_nothing_waits_in_the_first_tab(live: &mut Live) {
        live.win.tabs.switch_to(0).expect("the first tab");
        live.settle();
        assert_eq!(hinting_panes(live), []);
        live.keys_sent();
        frame().press(TestKey::letter('q')).run(live);
        assert_eq!(live.keys_sent(), [typed(b"q")]);
    }

    #[test]
    fn a_switch_after_the_shortcut_in_its_frame_leaves_no_mode_behind() {
        // Only one shortcut of a frame runs, so the first comes from the menu,
        // which is applied ahead of what the pane reads.
        let mut live = two_tabs();
        live.win
            .pending_menu_actions
            .push(KeyAction::EnterHintsMode);
        pressed_and_released(frame(), 'j').run(&mut live);
        assert_eq!(live.win.tabs.active_index(), 1, "setup: switched");
        live.settle();
        assert_nothing_waits_in_the_first_tab(&mut live);
    }

    #[test]
    fn a_switch_and_then_the_shortcut_in_one_frame_open_the_mode_where_they_land() {
        let mut live = two_tabs();
        live.win.pending_menu_actions.push(KeyAction::NextTab);
        pressed_and_released(frame(), 'e').run(&mut live);
        assert_eq!(live.win.tabs.active_index(), 1, "setup: switched");
        let ran = live.settle();
        assert_eq!(hinting_panes(&live), [live.focused()]);
        assert!(ran.texts.iter().any(|(t, _)| t.contains("Esc leaves")));
    }

    #[test]
    fn the_second_of_two_shortcuts_typed_in_one_frame_does_not_run() {
        // Hints mode first: it opens here, and the tab is not switched.
        let mut live = two_tabs();
        pressed_and_released(pressed_and_released(frame(), 'e'), 'j').run(&mut live);
        live.settle();
        assert_eq!(live.win.tabs.active_index(), 0);
        assert_eq!(hinting_panes(&live), [live.focused()]);

        // The switch first: no mode anywhere.
        let mut live = two_tabs();
        pressed_and_released(pressed_and_released(frame(), 'j'), 'e').run(&mut live);
        live.settle();
        assert_eq!(live.win.tabs.active_index(), 1);
        assert_eq!(hinting_panes(&live), []);
    }

    #[test]
    fn a_tab_switched_before_the_pane_is_drawn_drops_the_request() {
        let mut live = two_tabs();
        let first = live.focused();
        pressed_and_released(frame(), 'e').run(&mut live);
        assert_eq!(hinting_panes(&live), [first], "setup: asked for");
        // As a press on the tab bar does, ahead of the panes.
        live.win.tabs.switch_to(1).expect("a second tab");
        live.settle();
        assert_nothing_waits_in_the_first_tab(&mut live);
    }

    #[test]
    fn a_pane_hidden_behind_a_zoomed_neighbour_drops_the_request() {
        let mut live = Live::split();
        live.program_prints(b"1234");
        let first = live.focused();
        let other = live.panes[1].0;
        live.win.tabs.active_tab_mut().zoomed_pane = Some(first);
        live.settle();
        pressed_and_released(frame(), 'e').run(&mut live);
        assert_eq!(hinting_panes(&live), [first], "setup: asked for");
        let tab = live.win.tabs.active_tab_mut();
        tab.active_pane = other;
        tab.zoomed_pane = Some(other);
        live.settle();
        let tab = live.win.tabs.active_tab_mut();
        tab.active_pane = first;
        tab.zoomed_pane = None;
        live.settle();
        assert_eq!(hinting_panes(&live), []);
    }

    #[test]
    fn a_switch_to_a_zoomed_tab_and_the_shortcut_open_its_focused_pane() {
        let mut live = two_tabs();
        live.win.tabs.switch_to(1).expect("a second tab");
        live.split_in_two(SplitDirection::Horizontal);
        let focused = live.focused();
        live.win.tabs.active_tab_mut().zoomed_pane = Some(focused);
        live.win.tabs.switch_to(0).expect("the first tab");
        live.settle();
        live.win.pending_menu_actions.push(KeyAction::NextTab);
        pressed_and_released(frame(), 'e').run(&mut live);
        live.settle();
        assert_eq!(hinting_panes(&live), [focused]);
    }

    // ── A preset, from its default shortcut to the drawn background ──

    /// Draw frames until the focused pane's background is `wanted`: its theme
    /// comes back from the thread its program runs under. The window behind
    /// the panes is black here, so a pane of any theme fills its own.
    #[cfg(unix)]
    #[track_caller]
    fn draw_until_background_is(live: &mut Live, wanted: [u8; 3]) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let wanted = wanted.map(|channel| f32::from(channel) / 255.0);
        loop {
            live.frame(Vec::new());
            let drawn = live
                .pane(live.focused())
                .render_state
                .lock()
                .expect("no frame panicked")
                .background_fill();
            if drawn == Some(wanted) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "drawn {drawn:?}, not {wanted:?}"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A pane running a real shell in the global theme, in a window with the
    /// default keybindings, where the first preset's theme is Dracula.
    #[cfg(unix)]
    fn a_shell_and_a_dracula_preset() -> Live {
        use crate::gui::pane_preset::test_support::{looks, with_presets};

        let presets = [
            ("one", looks(Some("dracula"), Some("dracula"), None)),
            ("two", looks(Some("nord"), Some("nord"), None)),
        ];
        let mut live = Live::configured(1, &with_presets(Config::default(), &presets));
        live.gui.args.shell = Some("/bin/sh".to_owned());
        live.gui.spawn_new_tab(&mut live.win);
        // Catppuccin Mocha, the default theme.
        draw_until_background_is(&mut live, [30, 30, 46]);
        live
    }

    /// Press Ctrl+Shift+Alt+`letter`, then Enter in the list it opens, and do
    /// what was chosen as the app does.
    #[cfg(unix)]
    fn default_chord_then_enter(live: &mut Live, letter: char) {
        let chord = Modifiers {
            alt: true,
            ..CTRL_SHIFT
        };
        for stroke in [KeyStroke::Press, KeyStroke::Release] {
            frame()
                .chord(TestKey::letter(letter), stroke, chord)
                .run(live);
        }
        live.settle();
        let chosen = live.stroke(TestKey::ENTER, KeyStroke::Press).preset;
        live.gui.apply_preset_choice(&mut live.win, chosen);
        live.stroke(TestKey::ENTER, KeyStroke::Release);
    }

    #[cfg(unix)]
    #[test]
    fn the_default_switch_shortcut_and_enter_redraw_the_pane_in_the_first_presets_theme() {
        let mut live = a_shell_and_a_dracula_preset();
        let (switched, tabs) = (live.focused(), live.win.tabs.tab_count());

        default_chord_then_enter(&mut live, 'p');

        draw_until_background_is(&mut live, [40, 42, 54]);
        assert_eq!(live.focused(), switched, "the same pane");
        assert_eq!(live.win.tabs.tab_count(), tabs);
    }

    #[cfg(unix)]
    #[test]
    fn the_default_new_tab_shortcut_and_enter_draw_a_tab_in_the_first_presets_theme() {
        let mut live = a_shell_and_a_dracula_preset();
        let (before, tabs) = (live.focused(), live.win.tabs.tab_count());

        default_chord_then_enter(&mut live, 't');

        draw_until_background_is(&mut live, [40, 42, 54]);
        assert_ne!(live.focused(), before, "a pane of its own");
        assert_eq!(live.win.tabs.tab_count(), tabs + 1);
    }

    // ── A link that is refused only by the file itself ──────────────

    /// Open a tag's link with the route's real worker and `system` as the
    /// platform opener, and return what the toast then says.
    #[cfg(unix)]
    fn toast_after_opening(
        address: &str,
        system: fn(&str) -> std::io::Result<()>,
    ) -> Option<(String, Option<String>)> {
        use crate::gui::link_open::{LinkReport, open_link_using};

        let mut live = Live::new(1);
        let (finished, done) = std::sync::mpsc::channel();
        live.win
            .terminal_widget
            .links
            .set_opener(Box::new(move |target, report: LinkReport| {
                let finished = finished.clone();
                open_link_using(
                    target,
                    move |failure| {
                        report(failure);
                        let _ = finished.send(());
                    },
                    system,
                )
            }));
        live.program_prints(format!("\x1b]8;;{address}\x1b\\{address}\x1b]8;;\x1b\\").as_bytes());
        type_chord(&mut live, 'e');
        live.settle();
        shifted_tag(frame()).run(&mut live);
        live.settle();
        for stroke in [KeyStroke::Press, KeyStroke::Release] {
            frame().stroke(TestKey::ENTER, stroke).run(&mut live);
        }
        assert!(
            !hinting_panes(&live).contains(&live.focused()),
            "setup: opened"
        );
        done.recv_timeout(std::time::Duration::from_secs(30))
            .expect("the worker reports");
        live.frame(Vec::new());
        live.gui
            .toasts
            .borrow()
            .last_text()
            .map(|(title, detail)| (title.to_owned(), detail.map(str::to_owned)))
    }

    #[cfg(unix)]
    fn not_opened(why: &str) -> (String, Option<String>) {
        (
            "Link not opened".to_owned(),
            Some(format!("Not opened: {why}.")),
        )
    }

    #[cfg(unix)]
    #[test]
    fn a_file_that_would_run_is_said_not_to_have_been_opened() {
        use std::os::unix::fs::PermissionsExt;

        let dir = freminal_common::test_temp::tempdir().expect("a temporary directory");
        let file = dir.path().join("tool");
        std::fs::write(&file, b"#!/bin/sh\n").expect("written");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let address = format!("file://{}", file.display());
        // The system is never asked.
        let told = toast_after_opening(&address, |_| Ok(()));
        assert_eq!(told, Some(not_opened("opening it could run a program")));
    }

    #[cfg(unix)]
    #[test]
    fn an_opener_that_fails_is_said_without_the_address() {
        let told = toast_after_opening("https://a.example/", |_| {
            Err(std::io::Error::other("no opener"))
        });
        assert_eq!(told, Some(not_opened("the system could not open it")));
    }

    // ── A failure found later ───────────────────────────────────────

    /// The windows that have been asked for a frame.
    #[derive(Clone, Default)]
    struct AskedFrames(Arc<std::sync::Mutex<Vec<WindowId>>>);

    impl FrameRequest for AskedFrames {
        fn request_frame(&self, window: WindowId) {
            self.0.lock().expect("not poisoned").push(window);
        }
    }

    impl AskedFrames {
        fn taken(&self) -> Vec<WindowId> {
            std::mem::take(&mut *self.0.lock().expect("not poisoned"))
        }
    }

    #[test]
    fn a_failure_a_worker_finds_wakes_and_is_shown_on_the_window_that_asked() {
        let mut live = Live::split();
        // Where a worker would say why, kept for the test to say it.
        let reports: Rc<RefCell<Vec<LinkReport>>> = Rc::default();
        let kept = Rc::clone(&reports);
        live.win
            .terminal_widget
            .links
            .set_opener(Box::new(move |_, report| {
                kept.borrow_mut().push(report);
                Ok(())
            }));
        let frames = AskedFrames::default();
        let handle = Arc::new(std::sync::OnceLock::new());
        assert!(handle.set((frames.clone(), window_id())).is_ok(), "setup");
        let (pane, other) = (live.panes[1].0, live.panes[0].0);
        let request = |live: &Live, pane, open_address| {
            let mut outcome = PaneShowOutcome {
                left_clicked: false,
                middle_click_paste: MiddleClickPasteRequest::NotRequested,
                copy_notice: CopyNotice::None,
                deferred_actions: Vec::new(),
                reset_refused: ResetRefusal::NotRefused,
                open_address,
            };
            live.gui.handle_pane_requests(
                window_id(),
                pane,
                &mut outcome,
                &live.win.terminal_widget.links,
                &handle,
                &mut Vec::new(),
            );
        };

        request(&live, pane, Some(ADDRESS.to_owned()));
        assert_eq!(frames.taken(), [], "nothing has failed");
        let report = reports.borrow_mut().pop().expect("setup: asked to open");
        std::thread::spawn(move || report(LinkFailure::Opener))
            .join()
            .expect("the worker ends");
        assert_eq!(frames.taken(), [window_id()]);
        assert!(live.gui.toasts.borrow().is_empty(), "not said yet");

        // The frame that was asked for, in which the other pane may be first.
        request(&live, other, None);
        let toasts = live.gui.toasts.borrow();
        assert_eq!(toasts.last_kind(), Some(ToastKind::Error));
        assert_eq!(
            toasts.last_placement(),
            Some(ToastPlacement::pane_centered_in_origin_window(
                window_id(),
                pane
            ))
        );
    }
}
