// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A shortcut that hands the keyboard on, and what was typed after it in the
//! same frame.
//!
//! A slow frame can hold a shortcut and the keys typed after it, all of which
//! the pane that had the keyboard reads before the shortcut has taken effect.
//! What follows such a shortcut ([`keyboard_after`]) is therefore not typed
//! into that pane's program and runs no action. Its text is kept, up to the
//! first key that is not text, and typed in the next frame at whatever has the
//! keyboard by then ([`prepend_text`]). That key and everything after it are
//! dropped, so an `Enter` meant for a list never runs a command.
//!
//! A key is text when the terminal would encode it as its text, so a chord
//! such as Alt+letter is not, and a composing Option or `AltGr` is. A key that
//! is only part of composing a character (a dead key, the Compose key) is
//! neither text nor an end to it.
//!
//! The release of a key the program saw go down is still sent to it, so that
//! a program told of a press hears the key let go.
//!
//! Keys arrive in two queues, egui's events and the keys the windowing layer
//! intercepts before egui; [`Arrival`] puts the two in order.

use std::fmt;

use egui::Event;
use freminal_common::config::MacosOptionAsAlt;
use freminal_common::keybindings::KeyAction;
use freminal_windowing::{
    EventIndex, KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, RawKeyEvent, SideModifiers,
};
use winit::keyboard::{Key, NamedKey, PhysicalKey};

use super::alt_text::HostPlatform;
use super::key_event_builder::{build_key_event, build_pure_text_event};
use super::key_input::is_modifier_or_lock_key;

/// Who may have the keyboard once an action has run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyboardAfter {
    /// The pane that had it still has it.
    Stays,
    /// A surface, a dialog, another pane or another window may have it.
    MayMove,
}

/// Who may have the keyboard once `action` has run.
pub(super) const fn keyboard_after(action: KeyAction) -> KeyboardAfter {
    match action {
        // Opens a surface or a dialog. `Paste` can open the paste prompt, and
        // `ToggleBroadcastInput` the question before broadcasting.
        KeyAction::OpenSearch
        | KeyAction::ShowCommandHistory
        | KeyAction::OpenCommandPalette
        | KeyAction::NewTabWithPreset
        | KeyAction::SwitchPreset
        | KeyAction::LoadLayout
        | KeyAction::SaveLayout
        | KeyAction::RenameTab
        | KeyAction::AddTabToNewGroup
        | KeyAction::Paste
        | KeyAction::ToggleBroadcastInput
        | KeyAction::EnterHintsMode
        // Creates, closes, switches or focuses a tab or a pane.
        | KeyAction::NewTab
        | KeyAction::CloseTab
        | KeyAction::NextTab
        | KeyAction::PrevTab
        | KeyAction::SwitchToTab1
        | KeyAction::SwitchToTab2
        | KeyAction::SwitchToTab3
        | KeyAction::SwitchToTab4
        | KeyAction::SwitchToTab5
        | KeyAction::SwitchToTab6
        | KeyAction::SwitchToTab7
        | KeyAction::SwitchToTab8
        | KeyAction::SwitchToTab9
        | KeyAction::ToggleTabGroupCollapsed
        | KeyAction::SplitVertical
        | KeyAction::SplitHorizontal
        | KeyAction::ClosePane
        | KeyAction::ForceClose
        | KeyAction::FocusPaneLeft
        | KeyAction::FocusPaneDown
        | KeyAction::FocusPaneUp
        | KeyAction::FocusPaneRight
        // Moves to another window, or closes them all.
        | KeyAction::OpenSettings
        | KeyAction::NewWindow
        | KeyAction::QuitAll => KeyboardAfter::MayMove,
        // Acts on the tab or pane in view, which keeps the keyboard.
        KeyAction::MoveTabLeft
        | KeyAction::MoveTabRight
        | KeyAction::RemoveTabFromGroup
        | KeyAction::Copy
        | KeyAction::PasteUnsafe
        | KeyAction::SelectAll
        | KeyAction::SearchNext
        | KeyAction::SearchPrev
        | KeyAction::PrevCommand
        | KeyAction::NextCommand
        | KeyAction::ZoomIn
        | KeyAction::ZoomOut
        | KeyAction::ZoomReset
        | KeyAction::ToggleMenuBar
        | KeyAction::ScrollPageUp
        | KeyAction::ScrollPageDown
        | KeyAction::ScrollToTop
        | KeyAction::ScrollToBottom
        | KeyAction::ScrollLineUp
        | KeyAction::ScrollLineDown
        | KeyAction::ClearScrollback
        | KeyAction::ResetTerminal
        | KeyAction::FoldPreviousCommand
        | KeyAction::FoldAll
        | KeyAction::UnfoldAll
        | KeyAction::CopyLastCommandOutput
        | KeyAction::CopyCommandOutputAtCursor
        | KeyAction::ToggleRecording
        | KeyAction::ToggleLigatures
        | KeyAction::ResizePaneLeft
        | KeyAction::ResizePaneDown
        | KeyAction::ResizePaneUp
        | KeyAction::ResizePaneRight
        | KeyAction::MovePaneLeft
        | KeyAction::MovePaneDown
        | KeyAction::MovePaneUp
        | KeyAction::MovePaneRight
        | KeyAction::StackPaneWithNeighbor
        | KeyAction::ZoomPane
        | KeyAction::ReloadConfig => KeyboardAfter::Stays,
    }
}

/// Where a key falls in a frame, ordered by arrival. Declared in the order
/// that decides it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Arrival {
    /// The index of the frame's event this is at, or comes before.
    position: usize,
    order: Order,
    /// The order it was noted in. Keys with no event share a position. They
    /// come from two queues, each noted in the order its keys arrived, one
    /// queue after the other, so between the two the true order is not known.
    /// Whichever way it fell, no `Enter` is carried: it is never text.
    noted: usize,
}

/// A key with no event, queued when `position` events were in the frame,
/// arrived before the event at that index. Declared in that order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Order {
    BeforeEvent,
    Event,
}

/// How a pane's keys are read, to tell what they type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct KeyReading {
    pub(super) platform: HostPlatform,
    pub(super) option_policy: MacosOptionAsAlt,
}

/// What one press adds to what is being typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Typing<'a> {
    Text(&'a str),
    /// Part of typing, with no text of its own.
    Nothing,
    /// Not typing: it ends the text that is kept.
    Other,
}

impl KeyReading {
    /// What the press of `record` types under `sides`. `text_event` is the
    /// text egui has for it, if any.
    fn typing<'a>(
        self,
        record: &'a KeyRecord,
        sides: SideModifiers,
        text_event: Option<&'a str>,
    ) -> Typing<'a> {
        if matches!(
            record.logical_key,
            Key::Dead(_) | Key::Named(NamedKey::Compose)
        ) {
            return Typing::Nothing;
        }
        let key_event = build_key_event(record, sides, self.platform, self.option_policy)
            .or_else(|| build_pure_text_event(record));
        if key_event
            .as_ref()
            .is_some_and(|event| is_modifier_or_lock_key(&event.key))
        {
            return Typing::Nothing;
        }
        // The modifiers left on the event are the ones that did not compose
        // the text: with any but Shift, the program would be sent a chord.
        let chord = key_event.is_some_and(|event| {
            let mods = event.mods;
            mods.ctrl || mods.alt || mods.super_key || mods.hyper || mods.meta
        });
        text_event
            .or(record.text.as_deref())
            .filter(|text| !chord && !text.is_empty() && !text.chars().any(char::is_control))
            .map_or(Typing::Other, Typing::Text)
    }
}

/// The rest of a frame after a shortcut that handed the keyboard on.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct HandedOn {
    /// The index of the shortcut's first event.
    shortcut_at: usize,
    shortcut_key: Option<PhysicalKey>,
    reading: KeyReading,
    /// The text typed after the shortcut, from both queues.
    typed: Vec<(Arrival, String)>,
    /// The first key after the shortcut that is not text.
    stopped: Option<Arrival>,
    /// The keys first pressed since the shortcut.
    pressed_since: Vec<PhysicalKey>,
    /// How many arrivals have been noted.
    noted: usize,
}

// Typed text must never reach a log, so it is left out.
impl fmt::Debug for HandedOn {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HandedOn")
            .field("shortcut_at", &self.shortcut_at)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

impl HandedOn {
    /// The shortcut read at the event at `shortcut_at`, from the key
    /// `shortcut_key`.
    pub(super) const fn new(
        shortcut_at: usize,
        shortcut_key: Option<PhysicalKey>,
        reading: KeyReading,
    ) -> Self {
        Self {
            shortcut_at,
            shortcut_key,
            reading,
            typed: Vec::new(),
            stopped: None,
            pressed_since: Vec::new(),
            noted: 0,
        }
    }

    /// The index of the shortcut's first event.
    pub(super) const fn shortcut_at(&self) -> usize {
        self.shortcut_at
    }

    /// Note that `key` went down after the shortcut.
    pub(super) fn note_first_press(&mut self, key: PhysicalKey) {
        self.pressed_since.push(key);
    }

    /// Whether `key` went down after the shortcut.
    pub(super) fn pressed_since(&self, key: PhysicalKey) -> bool {
        self.pressed_since.contains(&key)
    }

    /// Take the press of `record`, whose first event is at `index`: `sides`
    /// is what it is read under, `bound` the action the binding map has for
    /// it, and `text_event` the text egui has for it.
    pub(super) fn note_press(
        &mut self,
        index: usize,
        record: &KeyRecord,
        sides: SideModifiers,
        bound: Option<KeyAction>,
        text_event: Option<&str>,
    ) {
        if self.repeats_the_shortcut(record) {
            return;
        }
        let at = self.arrival(index, Order::Event);
        // A second shortcut is not typing, whatever its key types, and it
        // does not run.
        if bound.is_some() {
            self.stop(at);
            return;
        }
        let typing = self.reading.typing(record, sides, text_event);
        Self::take(&mut self.typed, &mut self.stopped, at, typing);
    }

    /// Take the event at `index` of the frame, which has no record: a paste,
    /// an input method's event, or one of a test's.
    pub(super) fn note_unrecorded(&mut self, index: usize, event: &Event) {
        let at = self.arrival(index, Order::Event);
        match event {
            Event::Text(text) => self.typed.push((at, text.clone())),
            Event::Key { pressed: false, .. } => {}
            _ => self.stop(at),
        }
    }

    /// Take a key egui has no event for, queued when `position` events were in
    /// the frame: one the windowing layer intercepted, or one egui has no name
    /// for.
    pub(super) fn note_eventless(&mut self, record: &KeyRecord, position: usize) {
        // A release types nothing, and neither does the press winit makes up
        // at a focus gain for a key already down.
        if record.transition == KeyTransition::Release
            || record.origin == KeyOrigin::FocusSynthesized
            || self.repeats_the_shortcut(record)
        {
            return;
        }
        let at = self.arrival(position, Order::BeforeEvent);
        let typing = self.reading.typing(record, record.sides, None);
        Self::take(&mut self.typed, &mut self.stopped, at, typing);
    }

    /// The text to carry to the next frame: what was typed, in the order it
    /// arrived, up to the first key that is not text.
    pub(super) fn into_text(mut self) -> Vec<String> {
        self.typed.sort_by_key(|(at, _)| *at);
        let stopped = self.stopped;
        self.typed
            .into_iter()
            .take_while(|(at, _)| stopped.is_none_or(|stopped| *at < stopped))
            .map(|(_, text)| text)
            .collect()
    }

    /// The next arrival, at `position` among the frame's events.
    const fn arrival(&mut self, position: usize, order: Order) -> Arrival {
        self.noted += 1;
        Arrival {
            position,
            order,
            noted: self.noted,
        }
    }

    fn take(
        typed: &mut Vec<(Arrival, String)>,
        stopped: &mut Option<Arrival>,
        at: Arrival,
        typing: Typing<'_>,
    ) {
        match typing {
            Typing::Text(text) => typed.push((at, text.to_owned())),
            Typing::Nothing => {}
            Typing::Other => *stopped = Some(stopped.map_or(at, |first| first.min(at))),
        }
    }

    fn stop(&mut self, at: Arrival) {
        Self::take(&mut self.typed, &mut self.stopped, at, Typing::Other);
    }

    /// The shortcut's key still being down is not typing.
    fn repeats_the_shortcut(&self, record: &KeyRecord) -> bool {
        record.repeat == KeyRepeat::Repeat && self.shortcut_key == Some(record.physical_key)
    }
}

/// Put `text` at the front of the current pass's events, and move the queued
/// keys' positions along to match.
///
/// Both of egui's lists are given it: `events`, which its text fields read,
/// and `raw.events`, which the terminal reads. It has no key record, so the
/// terminal encodes it as text, whatever modifiers are held by now.
pub(in crate::gui) fn prepend_text(
    ctx: &egui::Context,
    text: Vec<String>,
    records: &mut [KeyRecord],
    raw_keys: &mut [RawKeyEvent],
) {
    let added = text.len();
    if added == 0 {
        return;
    }
    ctx.input_mut(|input| {
        let events: Vec<Event> = text.into_iter().map(Event::Text).collect();
        input.raw.events.splice(0..0, events.iter().cloned());
        input.events.splice(0..0, events);
    });
    for record in records {
        move_along(record, added);
    }
    for event in raw_keys {
        move_along(&mut event.record, added);
    }
}

/// Move every event position `record` holds `by` places along.
fn move_along(record: &mut KeyRecord, by: usize) {
    let moved = |index: EventIndex| EventIndex::new(index.get() + by);
    record.queued_at = moved(record.queued_at);
    record.emitted.key = record.emitted.key.map(moved);
    record.emitted.text = record.emitted.text.map(moved);
    record.emitted.clipboard = record
        .emitted
        .clipboard
        .map(|(event, index)| (event, moved(index)));
}

#[cfg(test)]
mod tests {
    use freminal_windowing::{EmittedEvents, ModifierSide};
    use winit::keyboard::{KeyCode, KeyLocation, SmolStr};

    use super::*;

    const HELD: ModifierSide = ModifierSide::Left;

    fn sides(set: fn(&mut SideModifiers)) -> SideModifiers {
        let mut sides = SideModifiers::default();
        set(&mut sides);
        sides
    }

    /// A press of the key that reads `key` alone and types `typed` under
    /// `sides`.
    fn press(key: &str, typed: &str, sides: SideModifiers) -> KeyRecord {
        let character = |of: &str| Key::Character(SmolStr::new(of));
        KeyRecord {
            physical_key: PhysicalKey::Code(KeyCode::KeyB),
            location: KeyLocation::Standard,
            logical_key: character(typed),
            key_without_modifiers: character(key),
            text: Some(SmolStr::new(typed)),
            text_with_all_modifiers: Some(SmolStr::new(typed)),
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides,
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(1),
        }
    }

    // What the terminal would encode as anything but its text is not text,
    // and that depends on the platform. Both queues are read the same way.
    #[test]
    fn a_key_is_text_when_the_terminal_would_send_its_text() {
        use HostPlatform::{MacOs, Other, Windows};
        use MacosOptionAsAlt::{Both, None as Composes};

        let none = SideModifiers::default();
        let shift = sides(|s| s.shift = HELD);
        let alt = sides(|s| s.alt = HELD);
        let ctrl = sides(|s| s.control = HELD);
        let ctrl_alt = sides(|s| {
            s.control = HELD;
            s.alt = HELD;
        });
        let super_key = sides(|s| s.super_key = HELD);

        let rows = [
            (Other, Composes, none, "b", "b", true),
            (Other, Composes, shift, "b", "B", true),
            (Other, Composes, alt, "b", "b", false),
            (Other, Composes, ctrl, "b", "b", false),
            (Other, Composes, ctrl_alt, "q", "@", false),
            (Other, Composes, super_key, "b", "b", false),
            (Windows, Composes, ctrl_alt, "q", "@", true),
            (Windows, Composes, ctrl_alt, "q", "q", false),
            (Windows, Composes, alt, "b", "b", false),
            (MacOs, Composes, alt, "b", "\u{222b}", true),
            (MacOs, Both, alt, "b", "b", false),
            (MacOs, Composes, super_key, "b", "b", false),
        ];
        for (platform, option_policy, sides, key, typed, is_text) in rows {
            let reading = KeyReading {
                platform,
                option_policy,
            };
            let record = press(key, typed, sides);
            let expected: &[&str] = if is_text { &["a", typed] } else { &["a"] };
            let row = format!("{platform:?} {option_policy:?} {sides:?} {typed}");

            let mut recorded = HandedOn::new(0, None, reading);
            recorded.note_unrecorded(1, &Event::Text("a".to_owned()));
            recorded.note_press(2, &record, sides, None, Some(typed));
            assert_eq!(recorded.into_text(), expected, "{row}");

            let mut eventless = HandedOn::new(0, None, reading);
            eventless.note_unrecorded(0, &Event::Text("a".to_owned()));
            eventless.note_eventless(&record, 1);
            assert_eq!(eventless.into_text(), expected, "eventless: {row}");
        }
    }

    #[test]
    fn a_dead_key_and_the_compose_key_neither_type_nor_end_the_typing() {
        let reading = KeyReading {
            platform: HostPlatform::Other,
            option_policy: MacosOptionAsAlt::None,
        };
        for logical in [Key::Dead(Some('\u{b4}')), Key::Named(NamedKey::Compose)] {
            let mut record = press("'", "'", SideModifiers::default());
            record.logical_key = logical;
            record.text = None;
            let mut handed_on = HandedOn::new(0, None, reading);
            handed_on.note_eventless(&record, 1);
            handed_on.note_unrecorded(2, &Event::Text("a".to_owned()));
            assert_eq!(handed_on.into_text(), ["a"], "{:?}", record.logical_key);
        }
    }

    /// Keypad keys in the order they arrived: a digit's text, or `Enter`.
    type Keys<'a> = &'a [Option<&'a str>];

    /// A keypad press of `typed`, or of `Enter`.
    fn keypad(typed: Option<&str>) -> KeyRecord {
        let mut record = press("7", typed.unwrap_or("7"), SideModifiers::default());
        if typed.is_none() {
            record.logical_key = Key::Named(NamedKey::Enter);
            record.key_without_modifiers = Key::Named(NamedKey::Enter);
            record.text = Some(SmolStr::new("\r"));
            record.text_with_all_modifiers = record.text.clone();
        }
        record
    }

    // Keys with no egui event do not advance the position. The two queues they
    // come from are noted one after the other, so between them the true order
    // is not known; an `Enter` is carried in neither.
    #[test]
    fn keys_at_one_position_are_ordered_as_noted() {
        let reading = KeyReading {
            platform: HostPlatform::Other,
            option_policy: MacosOptionAsAlt::None,
        };
        let (seven, eight, enter) = (Some("7"), Some("8"), None);
        let rows: [(&[Option<&str>], &[&str]); 4] = [
            (&[seven, enter, eight], &["7"]),
            (&[seven, eight], &["7", "8"]),
            (&[enter, seven], &[]),
            (&[seven, enter], &["7"]),
        ];
        for (keys, carried) in rows {
            let mut handed_on = HandedOn::new(0, None, reading);
            for &typed in keys {
                handed_on.note_eventless(&keypad(typed), 1);
            }
            assert_eq!(handed_on.into_text(), carried, "{keys:?}");
        }

        // With a letter's event between, at index 1.
        let rows: [(Keys<'_>, Keys<'_>, &[&str]); 3] = [
            (&[seven], &[enter, eight], &["7", "a"]),
            (&[seven], &[eight], &["7", "a", "8"]),
            (&[enter], &[seven], &[]),
        ];
        for (before, after, carried) in rows {
            let mut handed_on = HandedOn::new(0, None, reading);
            for &typed in before {
                handed_on.note_eventless(&keypad(typed), 1);
            }
            handed_on.note_unrecorded(1, &Event::Text("a".to_owned()));
            for &typed in after {
                handed_on.note_eventless(&keypad(typed), 2);
            }
            assert_eq!(handed_on.into_text(), carried, "{before:?} a {after:?}");
        }
    }

    /// The actions that may move the keyboard, spelled out apart from the
    /// match above.
    #[test]
    fn only_actions_that_can_move_the_keyboard_end_a_frames_typing() {
        let may_move = [
            "open_search",
            "show_command_history",
            "open_command_palette",
            "new_tab_with_preset",
            "switch_preset",
            "load_layout",
            "save_layout",
            "rename_tab",
            "add_tab_to_new_group",
            "paste",
            "toggle_broadcast_input",
            "enter_hints_mode",
            "new_tab",
            "close_tab",
            "next_tab",
            "prev_tab",
            "switch_to_tab_1",
            "switch_to_tab_2",
            "switch_to_tab_3",
            "switch_to_tab_4",
            "switch_to_tab_5",
            "switch_to_tab_6",
            "switch_to_tab_7",
            "switch_to_tab_8",
            "switch_to_tab_9",
            "toggle_tab_group_collapsed",
            "split_vertical",
            "split_horizontal",
            "close_pane",
            "force_close",
            "focus_pane_left",
            "focus_pane_down",
            "focus_pane_up",
            "focus_pane_right",
            "open_settings",
            "new_window",
            "quit_all",
        ];
        let mut found: Vec<&str> = KeyAction::ALL
            .iter()
            .filter(|action| keyboard_after(**action) == KeyboardAfter::MayMove)
            .map(|action| action.name())
            .collect();
        found.sort_unstable();
        let mut expected = may_move.to_vec();
        expected.sort_unstable();
        assert_eq!(found, expected);
    }
}
