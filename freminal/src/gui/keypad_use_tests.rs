// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Who a keypad key is for in a live window, as its menus and lists open and
//! close, and that the program hears nothing of one meant for them.

use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use freminal_windowing::{
    EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, KeypadKeyUse,
    SideModifiers,
};
use winit::keyboard::{Key as WinitKey, KeyCode, KeyLocation, NamedKey, PhysicalKey, SmolStr};

use super::icons::ChromeIcon;
use super::live_window::{KeyStroke, Live, Ran, button};
use super::test_support::tap;
use super::window_overlay::PaneSurface;

/// A menu, by how it is opened.
#[derive(Debug, Clone, Copy)]
enum Menu {
    /// A dropdown of the menu bar.
    Bar,
    /// The right-click menu of a tab.
    Tab,
    /// The list of every tab, behind the tab bar's overflow button.
    Overflow,
    /// The right-click menu of the terminal.
    Pane,
}

/// A program that asked for nothing, and one that asked for every key with its
/// releases, so that a release which leaks is seen.
const PROGRAMS: [&[u8]; 2] = [b"", b"\x1b[=10;1u"];

const MENUS: [Menu; 4] = [Menu::Bar, Menu::Tab, Menu::Overflow, Menu::Pane];

impl Menu {
    /// A window this menu can be opened in, and its last frame.
    fn window(self) -> (Live, Ran) {
        let mut live = Live::new(match self {
            Self::Overflow => 40,
            Self::Bar | Self::Tab | Self::Pane => 2,
        });
        let shown = live.settle();
        live.keys_sent();
        (live, shown)
    }

    /// Where the pointer opens it.
    fn at(self, shown: &Ran) -> Pos2 {
        match self {
            Self::Bar => shown.at("Pane"),
            Self::Tab => shown.at("tab-a"),
            Self::Overflow => shown.at(ChromeIcon::ChevronDown.rich_text().text()),
            Self::Pane => egui::pos2(400.0, 400.0),
        }
    }

    /// What opens it: a click, but for the terminal's menu, which opens on
    /// the press.
    fn opening_click(self, at: Pos2) -> Vec<Event> {
        match self {
            Self::Bar | Self::Overflow => vec![button(at, true), button(at, false)],
            Self::Tab => vec![secondary(at, true), secondary(at, false)],
            Self::Pane => vec![secondary(at, true)],
        }
    }

    /// What is left of that click once it has opened the menu.
    fn rest_of_click(self, at: Pos2) -> Vec<Event> {
        match self {
            Self::Bar | Self::Tab | Self::Overflow => vec![],
            Self::Pane => vec![secondary(at, false)],
        }
    }
}

fn secondary(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// What a keypad key pressed now, before the next frame, would be for.
fn key_use(live: &Live) -> KeypadKeyUse {
    live.gui.keypad_key_use_in(&live.win, &live.ctx)
}

/// Draw a frame with keypad `Enter` going `stroke`, as it comes through egui.
fn keypad_enter_through_egui(live: &mut Live, stroke: KeyStroke) {
    let (transition, text) = match stroke {
        KeyStroke::Release => (KeyTransition::Release, None),
        KeyStroke::Press | KeyStroke::Repeat => (KeyTransition::Press, Some(SmolStr::new("\r"))),
    };
    let repeat = if stroke == KeyStroke::Repeat {
        KeyRepeat::Repeat
    } else {
        KeyRepeat::First
    };
    live.win.pending_key_records.push(KeyRecord {
        physical_key: PhysicalKey::Code(KeyCode::NumpadEnter),
        location: KeyLocation::Numpad,
        logical_key: WinitKey::Named(NamedKey::Enter),
        key_without_modifiers: WinitKey::Named(NamedKey::Enter),
        text_with_all_modifiers: text.clone(),
        text,
        transition,
        repeat,
        origin: KeyOrigin::Physical,
        sides: SideModifiers::default(),
        emitted: EmittedEvents {
            key: Some(EventIndex::new(0)),
            ..EmittedEvents::default()
        },
        queued_at: EventIndex::new(0),
    });
    live.frame(vec![Event::Key {
        key: Key::Enter,
        physical_key: Some(Key::Enter),
        pressed: transition == KeyTransition::Press,
        repeat: repeat == KeyRepeat::Repeat,
        modifiers: Modifiers::NONE,
    }]);
}

// Not one frame late either way: the key pressed straight after the frame that
// opens a menu is the menu's, and the one after the frame that closes it is raw
// again.
#[test]
fn the_keypad_changes_hands_with_the_frame_that_opens_or_closes_a_menu() {
    for menu in MENUS {
        let (mut live, shown) = menu.window();
        let at = menu.at(&shown);
        live.frame(vec![Event::PointerMoved(at)]);
        assert_eq!(key_use(&live), KeypadKeyUse::Raw, "{menu:?}: closed");

        live.frame(menu.opening_click(at));
        assert_eq!(key_use(&live), KeypadKeyUse::Interface, "{menu:?}: opened");
        live.frame(menu.rest_of_click(at));
        live.settle();
        assert_eq!(key_use(&live), KeypadKeyUse::Interface, "{menu:?}: open");

        let outside = egui::pos2(900.0, 700.0);
        live.frame(vec![Event::PointerMoved(outside)]);
        live.frame(vec![button(outside, true)]);
        live.frame(vec![button(outside, false)]);
        assert_eq!(key_use(&live), KeypadKeyUse::Raw, "{menu:?}: closed again");
    }
}

// The click has not been drawn when the key is asked about, so the key is
// raw. The frame that opens the menu must drop it.
#[test]
fn a_keypad_key_queued_raw_behind_the_click_that_opens_a_menu_is_not_sent() {
    for (menu, program) in MENUS
        .into_iter()
        .flat_map(|menu| PROGRAMS.map(|program| (menu, program)))
    {
        let (mut live, shown) = menu.window();
        live.program_prints(program);
        // It hears of a key that no menu is in the way of.
        live.queue_keypad_enter(KeyStroke::Press);
        live.queue_keypad_enter(KeyStroke::Release);
        live.settle();
        assert_eq!(
            live.keys_sent().len(),
            if program.is_empty() { 1 } else { 2 },
            "setup: {menu:?}"
        );
        let at = menu.at(&shown);
        live.frame(vec![Event::PointerMoved(at)]);
        assert_eq!(key_use(&live), KeypadKeyUse::Raw, "setup: {menu:?}");

        let click = menu.opening_click(at);
        live.queue_keypad_enter_at(KeyStroke::Press, click.len());
        live.frame(click);
        assert_eq!(key_use(&live), KeypadKeyUse::Interface, "setup: {menu:?}");
        live.queue_keypad_enter(KeyStroke::Repeat);
        live.frame(menu.rest_of_click(at));
        live.settle();
        live.queue_keypad_enter(KeyStroke::Release);
        live.settle();
        assert_eq!(live.keys_sent(), [], "{menu:?}");
    }
}

#[test]
fn keypad_enter_runs_the_focused_menu_entry_and_nothing_else() {
    let (mut live, shown) = Menu::Bar.window();
    live.click(shown.at("Tab"));
    let entry = live.settle().at("Next Tab");
    let on_entry = |live: &Live| {
        live.ctx
            .memory(egui::Memory::focused)
            .and_then(|id| live.ctx.read_response(id))
            .is_some_and(|response| response.rect.contains(entry))
    };
    for _ in 0..120 {
        if on_entry(&live) {
            break;
        }
        live.frame(tap(Key::Tab));
    }
    assert!(on_entry(&live), "setup: the entry has the focus");
    live.keys_sent();
    assert_eq!(key_use(&live), KeypadKeyUse::Interface, "setup");

    keypad_enter_through_egui(&mut live, KeyStroke::Press);
    assert_eq!(
        key_use(&live),
        KeypadKeyUse::Raw,
        "the entry closed the menu"
    );
    // Still held: the menu has gone and the terminal has the keyboard.
    for _ in 0..4 {
        keypad_enter_through_egui(&mut live, KeyStroke::Repeat);
    }
    keypad_enter_through_egui(&mut live, KeyStroke::Release);
    live.settle();

    // There are two tabs, so a repeat that ran the entry again would be back
    // on the first.
    assert_eq!(live.win.tabs.active_index(), 1);
    assert_eq!(live.keys_sent(), [], "the program heard of the key");
}

#[test]
fn the_focused_panes_own_surfaces_take_the_keypad() {
    for surface in [
        PaneSurface::SearchBar,
        PaneSurface::CommandHistory,
        PaneSurface::Hints,
    ] {
        let mut live = Live::split();
        let focused = live.focused();
        assert_eq!(key_use(&live), KeypadKeyUse::Raw, "{surface:?}");
        surface.open(&mut live.pane_mut(focused).view_state);
        assert_eq!(key_use(&live), KeypadKeyUse::Interface, "{surface:?}");
    }
}

// The keys typed then are the focused terminal's.
#[test]
fn what_is_open_in_another_pane_leaves_the_keypad_to_the_terminal() {
    let mut live = Live::split();
    let focused = live.focused();
    let other = live
        .win
        .tabs
        .active_tab()
        .pane_tree
        .iter_panes()
        .expect("the panes are listed")
        .iter()
        .map(|pane| pane.id)
        .find(|id| *id != focused)
        .expect("there is another pane");
    let view = &mut live.pane_mut(other).view_state;
    PaneSurface::SearchBar.open(view);
    view.context_menu_pos = Some(egui::pos2(300.0, 300.0));
    assert_eq!(key_use(&live), KeypadKeyUse::Raw);
}
