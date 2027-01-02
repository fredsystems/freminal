// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Loading a layout replaces every tab of a window, so it must ask first when
//! that would end a running command. Both routes, the Layouts menu and the
//! layout picker, are driven here as the user drives them.
//!
//! Applying a layout starts real shells, so Unix only.

#![cfg(unix)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use freminal_common::buffer_states::command_block::CommandBlock;
use freminal_common::buffer_states::ftcs::MarkerKey;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::config::Config;
use freminal_common::layout::LayoutSummary;
use freminal_windowing::WindowId;

use super::FreminalGui;
use super::chrome_damage::{MenuDropdown, TabBarPopup};
use super::close_guard::CloseScope;
use super::consent::{ClosePrompt, ConsentOutcome, ConsentRequest, headless_frame};
use super::layout_ops::{PendingLayoutWindow, RequestedLayout};
use super::pane_exit::{ChildInput, PaneDeath};
use super::panes::PaneId;
use super::test_support::{RecordingSink, gui_with_layout_library, pane_mut, tap};
use super::toast::ToastKind;
use super::window::PerWindowState;
use super::window_overlay::OverlayCover;

fn window_id() -> WindowId {
    WindowId::for_test(1)
}

/// A layout of one tab titled `title`, over a plain shell.
fn layout_text(title: &str) -> String {
    format!(
        "[layout]\nname = \"Dev\"\n\n[[tabs]]\ntitle = \"{title}\"\n\n  \
         [[tabs.panes]]\n  id = \"main\"\n  directory = \"/\"\n  shell = \"/bin/sh\"\n"
    )
}

/// A route by which the user loads a layout.
#[derive(Debug, Clone, Copy)]
enum Route {
    Menu,
    Picker,
}

const ROUTES: [Route; 2] = [Route::Menu, Route::Picker];

/// What the window's pane is doing.
#[derive(Debug, Clone, Copy)]
enum Shell {
    /// A command is executing.
    Running,
    /// It has never sent a prompt marker.
    Unmarked,
    /// It waits at a prompt.
    Idle,
}

fn set_shell(win: &PerWindowState, tab: usize, shell: Shell) {
    let pane = win
        .tabs
        .iter()
        .nth(tab)
        .and_then(super::tabs::Tab::active_pane)
        .expect("the tab has a pane");
    let mut block = CommandBlock::new_running(RowNumber::ZERO, None, MarkerKey::freminal("f"));
    block.output_start_row = match shell {
        Shell::Running => Some(RowNumber::new(1)),
        Shell::Idle => None,
        Shell::Unmarked => return,
    };
    let mut snapshot = (**pane.arc_swap.load()).clone();
    snapshot.command_blocks = vec![block].into();
    pane.arc_swap.store(Arc::new(snapshot));
}

/// An app with one window of `tabs` tabs, taken out of the app as it is for
/// the length of a frame, and a layout library holding one layout.
struct Fixture {
    gui: FreminalGui,
    win: PerWindowState,
    ctx: egui::Context,
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new(config: &Config, tabs: u64) -> Self {
        Self::with_windows(config, &[tabs])
    }

    /// [`Self::new`] over one window per entry of `tab_counts`, of which the
    /// first is the one being drawn.
    fn with_windows(config: &Config, tab_counts: &[u64]) -> Self {
        let (mut gui, _, dir) = gui_with_layout_library(config, tab_counts);
        let _ = gui.welcome.dismiss();
        let path = dir.path().join("dev.toml");
        std::fs::write(&path, layout_text("loaded")).expect("write layout");
        gui.discovered_layouts = vec![LayoutSummary {
            name: "Dev".to_owned(),
            description: None,
            path,
        }];
        let win = gui.windows.remove(&window_id()).expect("window 1 exists");
        Self {
            gui,
            win,
            ctx: egui::Context::default(),
            dir,
        }
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join("dev.toml")
    }

    fn load_by(&mut self, route: Route) {
        match route {
            Route::Menu => self.load_by_menu(),
            Route::Picker => self.load_by_picker(),
        }
    }

    fn menu_frame(&mut self, events: Vec<egui::Event>) -> Option<egui::Pos2> {
        let raw = egui::RawInput {
            events,
            ..Default::default()
        };
        let output = self.ctx.run_ui(raw, |ui| {
            self.gui.show_layouts_menu(ui, &mut self.win, window_id());
        });
        let entry = output.shapes.iter().find_map(|clipped| {
            let egui::Shape::Text(text) = &clipped.shape else {
                return None;
            };
            (text.galley.text() == "Dev")
                .then(|| text.galley.rect.translate(text.pos.to_vec2()).center())
        });
        output.drop_without_applying_deltas();
        entry
    }

    /// Click the layout's entry in the Layouts menu.
    fn load_by_menu(&mut self) {
        let pos = self.menu_frame(Vec::new()).expect("the layout's entry");
        let button = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.menu_frame(vec![egui::Event::PointerMoved(pos)]);
        self.menu_frame(vec![button(true)]);
        self.menu_frame(vec![button(false)]);
    }

    /// Press Enter in the layout picker.
    fn load_by_picker(&mut self) {
        self.win.layout_picker.open();
        for events in [Vec::new(), tap(egui::Key::Enter)] {
            let raw = egui::RawInput {
                events,
                ..Default::default()
            };
            let output = self.ctx.run_ui(raw, |ui| {
                self.gui.show_layout_picker(
                    ui.ctx(),
                    &mut self.win,
                    OverlayCover::Clear,
                    MenuDropdown::Closed,
                    TabBarPopup::Closed,
                );
            });
            output.drop_without_applying_deltas();
        }
        assert!(!self.win.layout_picker.is_open(), "Enter chose the layout");
    }

    /// The close prompt on screen, which `answer` answers with a key press.
    fn answer(&mut self, key: egui::Key, modifiers: egui::Modifiers) -> ConsentOutcome {
        let ctx = egui::Context::default();
        // A prompt cannot be answered on the frame it first appears.
        headless_frame(&mut self.win.consent, &ctx, Vec::new());
        let press = egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers,
        };
        let outcome = headless_frame(&mut self.win.consent, &ctx, vec![press]);
        let output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = self
                .gui
                .apply_consent_outcome(&outcome, &mut self.win, ui, window_id());
        });
        output.drop_without_applying_deltas();
        outcome
    }

    /// The close prompt on screen, which stays open.
    fn prompt(&mut self) -> ClosePrompt {
        let ctx = egui::Context::default();
        headless_frame(&mut self.win.consent, &ctx, Vec::new());
        let Some(ConsentRequest::Close(prompt)) = self.win.consent.take_shown_close() else {
            panic!("a close prompt is on screen");
        };
        self.win.consent.open_close(prompt.clone());
        prompt
    }

    /// Choose the library file `name` to load.
    fn choose(&mut self, name: &str, path: PathBuf) {
        self.gui.queue_layout_load(
            &mut self.win,
            &LayoutSummary {
                name: name.to_owned(),
                description: None,
                path,
            },
        );
    }

    /// Do what the start of a frame does about the session file, when a save
    /// has come due: the window being drawn is still in the app then.
    fn poll_saves(mut self) -> Self {
        self.gui.windows.insert(window_id(), self.win);
        self.gui.poll_session_autosave();
        self.gui.poll_session_copy();
        self.win = self.gui.windows.remove(&window_id()).expect("window 1");
        self
    }

    fn active_pane(&self, tab: usize) -> PaneId {
        self.win.tabs.iter().nth(tab).expect("the tab").active_pane
    }

    /// Do what the end of a frame does: put the window back and apply a
    /// pending layout to it.
    fn end_frame(mut self) -> (FreminalGui, tempfile::TempDir) {
        self.gui.windows.insert(window_id(), self.win);
        if let Some(queued) = self.gui.pending_load_layout.take() {
            let commands = self.gui.apply_layout_to_window(
                &queued.layout.windows[0],
                queued.source,
                queued.opening,
                window_id(),
            );
            self.gui.inject_layout_commands(&commands);
        }
        (self.gui, self.dir)
    }
}

/// The panes of a window, tab by tab: what must not change while the user is
/// being asked. A layout's tabs count from the first tab id again, so a tab
/// that replaced another may have its id; the panes' ids and snapshot cells
/// tell them apart.
struct Panes {
    active: usize,
    tabs: Vec<(super::tabs::TabId, Vec<(PaneId, LiveSnapshot)>)>,
}

type LiveSnapshot = Arc<arc_swap::ArcSwap<freminal_terminal_emulator::snapshot::TerminalSnapshot>>;

impl Panes {
    fn of(win: &PerWindowState) -> Self {
        Self {
            active: win.tabs.active_index(),
            tabs: win
                .tabs
                .iter()
                .map(|tab| {
                    let panes = tab.pane_tree.iter_panes().expect("panes");
                    let panes = panes
                        .into_iter()
                        .map(|pane| (pane.id, Arc::clone(&pane.arc_swap)))
                        .collect();
                    (tab.id, panes)
                })
                .collect(),
        }
    }

    fn are_still_in(&self, win: &PerWindowState) -> bool {
        let now = Self::of(win);
        self.active == now.active
            && self.tabs.len() == now.tabs.len()
            && self.tabs.iter().zip(&now.tabs).all(|(a, b)| {
                a.0 == b.0
                    && a.1.len() == b.1.len()
                    && a.1
                        .iter()
                        .zip(&b.1)
                        .all(|(a, b)| a.0 == b.0 && Arc::ptr_eq(&a.1, &b.1))
            })
    }
}

/// Whether `win` now holds the one tab of the layout titled `title`.
fn holds_layout(win: &PerWindowState, title: &str) -> bool {
    win.tabs.tab_count() == 1
        && win
            .tabs
            .active_tab()
            .active_pane()
            .is_some_and(|pane| pane.title == title)
}

fn guard(configure: impl FnOnce(&mut Config)) -> Config {
    let mut config = Config::default();
    configure(&mut config);
    config
}

#[test]
fn loading_over_a_running_command_asks_and_keeps_the_tabs() {
    for route in ROUTES {
        let mut fixture = Fixture::new(&Config::default(), 1);
        set_shell(&fixture.win, 0, Shell::Running);
        let pane = fixture.active_pane(0);
        let before = Panes::of(&fixture.win);

        fixture.load_by(route);

        assert!(fixture.win.consent.is_open(), "{route:?}: it asks");
        assert!(fixture.gui.pending_load_layout.is_none(), "{route:?}");
        assert!(fixture.gui.toasts.borrow().is_empty(), "{route:?}");
        let prompt = fixture.prompt();
        let scope = prompt.scope;
        let listed: Vec<PaneId> = prompt.running.iter().map(|info| info.pane_id).collect();
        assert!(
            matches!(&scope, CloseScope::LoadLayout(request) if request.name == "Dev"),
            "{route:?}: {scope:?}"
        );
        assert_eq!(listed, [pane], "{route:?}");
        let (gui, _dir) = fixture.end_frame();
        assert!(before.are_still_in(&gui.windows[&window_id()]), "{route:?}");
    }
}

#[test]
fn loading_over_idle_panes_does_not_ask() {
    for route in ROUTES {
        // A pane that never sent a marker is not asked about by default.
        for shell in [Shell::Idle, Shell::Unmarked] {
            let mut fixture = Fixture::new(&Config::default(), 1);
            set_shell(&fixture.win, 0, shell);

            fixture.load_by(route);

            assert!(!fixture.win.consent.is_open(), "{route:?} {shell:?}");
            assert!(fixture.gui.pending_load_layout.is_some(), "{route:?}");
            assert_eq!(
                fixture.gui.toasts.borrow().last_kind(),
                Some(ToastKind::Info),
                "{route:?}"
            );
            let (gui, _dir) = fixture.end_frame();
            assert!(holds_layout(&gui.windows[&window_id()], "loaded"));
        }
    }
}

#[test]
fn a_disabled_guard_loads_over_a_running_command() {
    for route in ROUTES {
        let config = guard(|config| config.close_guard.enabled = false);
        let mut fixture = Fixture::new(&config, 1);
        set_shell(&fixture.win, 0, Shell::Running);

        fixture.load_by(route);

        assert!(!fixture.win.consent.is_open(), "{route:?}");
        let (gui, _dir) = fixture.end_frame();
        assert!(holds_layout(&gui.windows[&window_id()], "loaded"));
    }
}

#[test]
fn a_pane_without_markers_is_asked_about_when_configured() {
    for route in ROUTES {
        let config = guard(|config| config.close_guard.unknown_blocks = true);
        let mut fixture = Fixture::new(&config, 1);
        set_shell(&fixture.win, 0, Shell::Unmarked);

        fixture.load_by(route);

        assert!(fixture.win.consent.is_open(), "{route:?}");
        assert!(fixture.gui.pending_load_layout.is_none(), "{route:?}");
    }
}

#[test]
fn declining_keeps_every_tab_as_it_was() {
    for route in ROUTES {
        let mut fixture = Fixture::new(&Config::default(), 3);
        fixture.win.tabs.switch_to(0).expect("switch");
        // The command runs in a tab that is not shown.
        set_shell(&fixture.win, 2, Shell::Running);
        let before = Panes::of(&fixture.win);

        fixture.load_by(route);
        assert!(fixture.win.consent.is_open(), "{route:?}");
        let outcome = fixture.answer(egui::Key::Escape, egui::Modifiers::NONE);

        assert!(matches!(outcome, ConsentOutcome::Cancelled(_)));
        assert!(!fixture.win.consent.is_open(), "{route:?}");
        assert!(fixture.gui.pending_load_layout.is_none(), "{route:?}");
        assert!(fixture.gui.toasts.borrow().is_empty(), "{route:?}");
        let (gui, _dir) = fixture.end_frame();
        assert!(before.are_still_in(&gui.windows[&window_id()]), "{route:?}");
    }
}

/// What becomes of the layout's file while the prompt waits changes nothing:
/// the layout the user was asked about is the one loaded.
#[test]
fn confirming_loads_the_layout_as_it_was_when_asked() {
    for route in ROUTES {
        for later in [layout_text("rewritten"), "not = = toml".to_owned()] {
            let mut fixture = Fixture::new(&Config::default(), 3);
            set_shell(&fixture.win, 1, Shell::Running);
            fixture.load_by(route);
            std::fs::write(fixture.file(), &later).expect("rewrite the layout");

            let outcome = fixture.answer(egui::Key::Enter, egui::Modifiers::CTRL);

            assert!(matches!(outcome, ConsentOutcome::Confirmed(_)));
            assert!(!fixture.win.consent.is_open(), "{route:?}: asked once");
            assert_eq!(
                fixture.win.follow_up,
                super::follow_up_frame::FollowUpFrame::Needed
            );
            assert_eq!(fixture.gui.toasts.borrow().len(), 1, "{route:?}");
            assert_eq!(
                fixture.gui.toasts.borrow().last_kind(),
                Some(ToastKind::Info),
                "{route:?}"
            );
            let (gui, _dir) = fixture.end_frame();
            assert!(
                holds_layout(&gui.windows[&window_id()], "loaded"),
                "{route:?}: {later}"
            );
        }
    }
}

#[test]
fn a_layout_that_replaces_no_tab_does_not_ask() {
    let mut fixture = Fixture::new(&Config::default(), 1);
    set_shell(&fixture.win, 0, Shell::Running);

    fixture
        .gui
        .guarded_load_layout(&mut fixture.win, RequestedLayout::for_test("Empty"));

    assert!(!fixture.win.consent.is_open());
    assert!(fixture.gui.pending_load_layout.is_some());
}

/// Two reads of one file are two layouts, so a prompt for one is not a prompt
/// for the other.
#[test]
fn a_request_equals_only_itself() {
    let request = RequestedLayout::for_test("Dev");

    assert_eq!(request, request.clone());
    assert_ne!(request, RequestedLayout::for_test("Dev"));
    let mut renamed = request.clone();
    renamed.name = "Ops".to_owned();
    assert_ne!(request, renamed);
}

/// A window built at startup replaces nothing the user has open, so neither a
/// startup layout nor a restored session asks, however strict the guard.
#[test]
fn building_a_startup_window_never_asks() {
    for startup in ["dev", "last_session"] {
        let config = guard(|config| config.close_guard.unknown_blocks = true);
        let (mut gui, _, dir) = gui_with_layout_library(&config, &[1]);
        std::fs::write(
            dir.path().join(format!("{startup}.toml")),
            layout_text("loaded"),
        )
        .expect("write layout");
        if startup == "dev" {
            gui.args.layout = Some(startup.to_owned());
        }
        set_shell(&gui.windows[&window_id()], 0, Shell::Running);
        let open = Panes::of(&gui.windows[&window_id()]);

        let resolved = gui
            .resolve_startup_layout_or_session()
            .expect("the layout resolves");
        for window in &resolved.layout.windows {
            gui.pending_layout_windows
                .push_back(PendingLayoutWindow::new(
                    window.clone(),
                    resolved.source,
                    resolved.opening,
                ));
        }
        let built = WindowId::for_test(2);
        gui.build_window_from_pending_layout(
            built,
            &egui::Context::default(),
            None,
            (800, 600),
            freminal_common::buffer_states::modes::theme::ColorScheme::Dark,
            Some((
                Arc::new(std::sync::OnceLock::new()),
                Arc::new(std::sync::Mutex::new(
                    super::renderer::WindowPostRenderer::new(),
                )),
            )),
        )
        .expect("the window was built");

        assert!(holds_layout(&gui.windows[&built], "loaded"), "{startup}");
        assert!(!gui.windows[&built].consent.is_open(), "{startup}");
        assert!(!gui.windows[&window_id()].consent.is_open(), "{startup}");
        assert!(gui.pending_load_layout.is_none(), "{startup}");
        assert!(open.are_still_in(&gui.windows[&window_id()]), "{startup}");
    }
}

/// A saved session a save would not write back as it is.
const SESSION: &str = "# as the user left it\n[[windows]]\n[[windows.tabs]]\n\
                       [[windows.tabs.panes]]\nid = \"a\"\ndirectory = \"/\"\n\
                       shell = \"/nonexistent/freminal-test-shell\"\n";

/// A window running a command, asked about the library file `file`, with a
/// save due.
fn asked_with_a_save_due(file: &str) -> Fixture {
    let mut fixture = Fixture::new(&Config::default(), 1);
    set_shell(&fixture.win, 0, Shell::Running);
    let session = fixture.dir.path().join("last_session.toml");
    std::fs::write(session, SESSION).expect("write the session");
    let path = fixture.dir.path().join(file);
    fixture.choose("Chosen", path);
    assert!(fixture.win.consent.is_open(), "setup: asked");
    fixture.gui.session_save_due.store(true, Ordering::Relaxed);
    fixture
}

fn session_text(dir: &tempfile::TempDir) -> String {
    std::fs::read_to_string(dir.path().join("last_session.toml")).expect("the session")
}

fn session_copies(dir: &tempfile::TempDir) -> Vec<String> {
    std::fs::read_dir(dir.path())
        .expect("the library")
        .map(|entry| entry.expect("an entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "bak"))
        .map(|path| std::fs::read_to_string(path).expect("the copy"))
        .collect()
}

#[test]
fn a_due_save_waits_while_the_prompt_holds_the_session() {
    let fixture = asked_with_a_save_due("last_session.toml");

    let mut fixture = fixture.poll_saves().poll_saves();

    assert_eq!(session_text(&fixture.dir), SESSION);
    assert!(fixture.gui.session_save_due.load(Ordering::Relaxed));
    fixture.answer(egui::Key::Escape, egui::Modifiers::NONE);
    let fixture = fixture.poll_saves();
    assert_ne!(session_text(&fixture.dir), SESSION, "the save ran");
    assert!(!fixture.gui.session_save_due.load(Ordering::Relaxed));
}

/// A pane of the session cannot start, so the file is kept before a save
/// replaces it. What is kept must be what the user chose to load.
#[test]
fn the_session_kept_after_a_failed_pane_is_the_one_that_was_asked_about() {
    let mut fixture = asked_with_a_save_due("last_session.toml").poll_saves();

    fixture.answer(egui::Key::Enter, egui::Modifiers::CTRL);
    let (gui, dir) = fixture.end_frame();
    let mut gui = gui;
    gui.poll_session_autosave();
    gui.poll_session_copy();

    assert_eq!(session_copies(&dir), [SESSION]);
}

#[test]
fn a_prompt_for_a_library_layout_does_not_hold_the_save() {
    let fixture = asked_with_a_save_due("dev.toml").poll_saves();

    assert!(fixture.win.consent.is_open(), "still waiting");
    assert_ne!(session_text(&fixture.dir), SESSION, "the save ran");
    assert!(!fixture.gui.session_save_due.load(Ordering::Relaxed));
}

#[test]
fn loading_in_one_window_leaves_another_alone() {
    let other = WindowId::for_test(2);
    let mut fixture = Fixture::with_windows(&Config::default(), &[1, 2]);
    set_shell(&fixture.win, 0, Shell::Running);
    set_shell(&fixture.gui.windows[&other], 0, Shell::Running);
    let before = Panes::of(&fixture.gui.windows[&other]);

    fixture.load_by(Route::Menu);

    assert!(fixture.win.consent.is_open());
    assert!(!fixture.gui.windows[&other].consent.is_open());
    assert_eq!(fixture.prompt().running.len(), 1, "only this window's");
    fixture.answer(egui::Key::Enter, egui::Modifiers::CTRL);
    let (gui, _dir) = fixture.end_frame();
    assert!(holds_layout(&gui.windows[&window_id()], "loaded"));
    assert!(before.are_still_in(&gui.windows[&other]));
    assert!(!gui.windows[&other].consent.is_open());
}

#[test]
fn a_second_choice_replaces_the_prompt_for_the_first() {
    let mut fixture = Fixture::new(&Config::default(), 1);
    set_shell(&fixture.win, 0, Shell::Running);
    let second = fixture.dir.path().join("ops.toml");
    std::fs::write(&second, layout_text("second")).expect("write layout");

    fixture.choose("Dev", fixture.file());
    fixture.choose("Ops", second);
    fixture.answer(egui::Key::Enter, egui::Modifiers::CTRL);

    assert!(!fixture.win.consent.is_open(), "there was one prompt");
    let (gui, _dir) = fixture.end_frame();
    assert!(holds_layout(&gui.windows[&window_id()], "second"));
}

#[test]
fn a_program_ending_shortens_the_list_and_keeps_the_held_layout() {
    let mut fixture = Fixture::new(&Config::default(), 2);
    set_shell(&fixture.win, 0, Shell::Running);
    set_shell(&fixture.win, 1, Shell::Running);
    let (ending, staying) = (fixture.active_pane(0), fixture.active_pane(1));
    fixture.load_by(Route::Picker);
    let CloseScope::LoadLayout(held) = fixture.prompt().scope else {
        panic!("a layout load is asked about");
    };

    // The program ends and the window's next pass finds out.
    let (death_tx, death_rx) = crossbeam_channel::bounded(1);
    fixture.gui.windows.insert(window_id(), fixture.win);
    pane_mut(&mut fixture.gui, window_id(), ending).pty_dead_rx = death_rx;
    death_tx
        .send(PaneDeath::Closed(ChildInput::Received))
        .expect("the pane listens");
    fixture.gui.withheld_frame_pass(
        window_id(),
        None,
        &RecordingSink::default(),
        std::time::Instant::now(),
        |_| freminal_notify::PlainSink::nowhere(),
    );
    fixture.win = fixture.gui.windows.remove(&window_id()).expect("window 1");

    let prompt = fixture.prompt();
    let listed: Vec<PaneId> = prompt.running.iter().map(|info| info.pane_id).collect();
    assert_eq!(listed, [staying]);
    assert_eq!(prompt.scope, CloseScope::LoadLayout(held.clone()));

    fixture.answer(egui::Key::Enter, egui::Modifiers::CTRL);
    assert!(
        fixture
            .gui
            .pending_load_layout
            .as_ref()
            .is_some_and(|queued| Arc::ptr_eq(queued, &held.layout))
    );
    let (gui, _dir) = fixture.end_frame();
    assert!(holds_layout(&gui.windows[&window_id()], "loaded"));
}
