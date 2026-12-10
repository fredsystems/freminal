// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A plain-data record of every keyboard event forwarded to `egui-winit`.
//!
//! # Why this exists
//!
//! `egui-winit` translates a winit `KeyboardInput` into zero, one or two of
//! `Event::Key` / `Event::Text`, or into a clipboard event, and discards what
//! identifies the winit event: the physical key, the key location, the key
//! without modifiers, the text with all modifiers, the per-side modifier
//! state. A [`KeyRecord`] carries that identity, plus *which* of egui's events
//! the winit event produced ([`EmittedEvents`]), so the application can pair
//! the two without predicting egui-winit's private translation rules.
//!
//! This crate makes no input-policy decision: a record reports what winit
//! said and what egui-winit did, nothing more.
//!
//! A key the windowing layer intercepts before egui-winit sees it gets a record
//! from the same recorder (so it applies the same per-side modifier tracker),
//! with [`EmittedEvents`] empty. That record is delivered on its own, not
//! through a frame's [`KeyRecordBatch`], because it indexes no egui event.
//!
//! # How the pairing stays exact
//!
//! A record's [`EmittedEvents`] holds indices into the `RawInput::events` of
//! the frame that will consume them. That is sound because, while a
//! `KeyboardInput` is being forwarded, egui-winit appends only `Key`, `Text`,
//! `Cut`, `Copy`, `Paste` or `PasteImage` to that list (never reorders or
//! removes), and nothing else touches the list between the forward and the
//! take except appends. [`classify_emitted`] reads the appended tail and
//! ignores any other event kind rather than guessing.
//!
//! Records are buffered in a [`KeyRecorder`] and handed over as a
//! [`KeyRecordBatch`] at the same moment the events are taken, so a batch and
//! the `RawInput` it indexes can never be separated: a batch that is dropped
//! without being delivered takes its records with it, and a later frame
//! starts with a fresh list in both.

use winit::event::{ElementState, WindowEvent};
use winit::keyboard::{Key, KeyLocation, PhysicalKey, SmolStr};
use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;

use crate::modifier_tracker::{
    SideModifierTracker, SideModifiers, SideTrackerEvent, side_event_from_window_event,
};

/// Whether a key went down or up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyTransition {
    /// The key was pressed (a first press or an auto-repeat).
    Press,
    /// The key was released.
    Release,
}

/// Whether a press is the first one or an auto-repeat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyRepeat {
    /// The first press of this key, or a release.
    First,
    /// An auto-repeat of a held key.
    Repeat,
}

/// Where a key event came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOrigin {
    /// The user pressed or released a key.
    Physical,
    /// winit generated the event when focus changed, to describe keys already
    /// held. egui-winit ignores synthetic presses and forwards synthetic
    /// releases.
    FocusSynthesized,
}

/// A position in the `RawInput::events` of the frame that consumes a record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventIndex(usize);

impl EventIndex {
    /// Wrap an absolute index into `RawInput::events`.
    #[must_use]
    pub const fn new(index: usize) -> Self {
        Self(index)
    }

    /// The absolute index into `RawInput::events`.
    #[must_use]
    pub const fn get(self) -> usize {
        self.0
    }
}

/// The clipboard event egui-winit produced instead of a `Key` event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardEvent {
    /// `Event::Cut`.
    Cut,
    /// `Event::Copy`.
    Copy,
    /// `Event::Paste`.
    Paste,
    /// `Event::PasteImage`.
    PasteImage,
}

/// Which egui events one forwarded `KeyboardInput` produced.
///
/// Every field is empty for an event egui-winit ignored: a synthetic press, an
/// IME-processed key, a paste with an empty clipboard, or a key with neither a
/// mapping nor printable text. A clipboard shortcut produces a clipboard event
/// and never a `Key` or `Text`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EmittedEvents {
    /// The `Event::Key`, if any.
    pub key: Option<EventIndex>,
    /// The `Event::Text`, if any.
    pub text: Option<EventIndex>,
    /// The Cut / Copy / Paste / `PasteImage` event, if any.
    pub clipboard: Option<(ClipboardEvent, EventIndex)>,
}

/// The identity of one `KeyboardInput` forwarded to `egui-winit`, as plain
/// data. See the module documentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRecord {
    /// The physical key, independent of layout.
    pub physical_key: PhysicalKey,
    /// Where on the keyboard the key is (left or right modifier, keypad).
    pub location: KeyLocation,
    /// The key as the active layout and modifiers interpret it.
    pub logical_key: Key,
    /// The key as the layout interprets it ignoring every modifier,
    /// including Shift and Caps Lock (winit's
    /// `KeyEventExtModifierSupplement::key_without_modifiers`).
    pub key_without_modifiers: Key,
    /// The text the key produced (winit's `KeyEvent::text`).
    pub text: Option<SmolStr>,
    /// The text the key would produce with all modifiers applied, including
    /// Ctrl (`KeyEventExtModifierSupplement::text_with_all_modifiers`).
    pub text_with_all_modifiers: Option<SmolStr>,
    /// Press or release.
    pub transition: KeyTransition,
    /// First press or auto-repeat.
    pub repeat: KeyRepeat,
    /// Physical, or generated by winit at a focus change.
    pub origin: KeyOrigin,
    /// Per-side modifier state after this event, so a modifier press shows
    /// itself held.
    pub sides: SideModifiers,
    /// Which egui events this event produced.
    pub emitted: EmittedEvents,
    /// The length of the frame's `RawInput::events` when this event was
    /// forwarded: the position it occupies in the stream even when it
    /// produced no event of its own (a synthetic press, an IME-processed
    /// key). Events at or after this index arrived later than the record.
    pub queued_at: EventIndex,
}

impl KeyRecord {
    /// Build the winit-derived part of a record from a `KeyboardInput`,
    /// leaving [`Self::sides`], [`Self::emitted`] and [`Self::queued_at`] empty for
    /// [`KeyRecorder::record_key`] to fill. `None` for any other event.
    ///
    /// This is the only code that reads a winit `KeyEvent`, which cannot be
    /// constructed outside winit; it copies fields and converts the two
    /// winit booleans and the element state into enums, nothing else.
    pub(crate) fn from_window_event(event: &WindowEvent) -> Option<Self> {
        let WindowEvent::KeyboardInput {
            event: key,
            is_synthetic,
            ..
        } = event
        else {
            return None;
        };
        Some(Self {
            physical_key: key.physical_key,
            location: key.location,
            logical_key: key.logical_key.clone(),
            key_without_modifiers: key.key_without_modifiers(),
            text: key.text.clone(),
            text_with_all_modifiers: key.text_with_all_modifiers().map(SmolStr::new),
            transition: match key.state {
                ElementState::Pressed => KeyTransition::Press,
                ElementState::Released => KeyTransition::Release,
            },
            repeat: if key.repeat {
                KeyRepeat::Repeat
            } else {
                KeyRepeat::First
            },
            origin: if *is_synthetic {
                KeyOrigin::FocusSynthesized
            } else {
                KeyOrigin::Physical
            },
            sides: SideModifiers::default(),
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        })
    }
}

/// Work out which egui events a forwarded `KeyboardInput` produced, from the
/// events appended while it was forwarded.
///
/// `tail` is exactly the events appended during the forward; `offset` is the
/// absolute index of its first element in the frame's `RawInput::events`, so
/// the returned indices are absolute. Only `Key`, `Text` and the four
/// clipboard events are classified; any other event kind in the tail is
/// ignored (with a debug log naming only its kind), and a repeated kind keeps
/// its first occurrence.
#[must_use]
pub fn classify_emitted(tail: &[egui::Event], offset: usize) -> EmittedEvents {
    let mut emitted = EmittedEvents::default();
    for (position, event) in tail.iter().enumerate() {
        let index = EventIndex::new(offset.saturating_add(position));
        match event {
            egui::Event::Key { .. } => {
                emitted.key.get_or_insert(index);
            }
            egui::Event::Text(_) => {
                emitted.text.get_or_insert(index);
            }
            egui::Event::Cut => {
                emitted
                    .clipboard
                    .get_or_insert((ClipboardEvent::Cut, index));
            }
            egui::Event::Copy => {
                emitted
                    .clipboard
                    .get_or_insert((ClipboardEvent::Copy, index));
            }
            egui::Event::Paste(_) => {
                emitted
                    .clipboard
                    .get_or_insert((ClipboardEvent::Paste, index));
            }
            egui::Event::PasteImage(_) => {
                emitted
                    .clipboard
                    .get_or_insert((ClipboardEvent::PasteImage, index));
            }
            other => {
                tracing::debug!(
                    kind = event_kind_name(other),
                    "unexpected egui event while forwarding a key event"
                );
            }
        }
    }
    emitted
}

/// The variant name of an egui event, without any of its payload, for logs.
const fn event_kind_name(event: &egui::Event) -> &'static str {
    match event {
        egui::Event::Copy => "Copy",
        egui::Event::Cut => "Cut",
        egui::Event::Paste(_) => "Paste",
        egui::Event::PasteImage(_) => "PasteImage",
        egui::Event::MiddleClickPaste { .. } => "MiddleClickPaste",
        egui::Event::Text(_) => "Text",
        egui::Event::Key { .. } => "Key",
        egui::Event::ModifiersChanged(_) => "ModifiersChanged",
        egui::Event::PointerMoved(_) => "PointerMoved",
        egui::Event::MouseMoved(_) => "MouseMoved",
        egui::Event::PointerButton { .. } => "PointerButton",
        egui::Event::PointerGone => "PointerGone",
        egui::Event::Zoom(_) => "Zoom",
        egui::Event::Rotate(_) => "Rotate",
        egui::Event::Ime(_) => "Ime",
        egui::Event::Touch { .. } => "Touch",
        egui::Event::MouseWheel { .. } => "MouseWheel",
        egui::Event::WindowFocused(_) => "WindowFocused",
        egui::Event::AccessKitActionRequest(_) => "AccessKitActionRequest",
    }
}

/// The records buffered for one window's frame, taken together with the
/// events they index.
#[derive(Debug, Default)]
pub struct KeyRecordBatch {
    records: Vec<KeyRecord>,
}

impl KeyRecordBatch {
    /// Hand every record, in order, to `sink` on the first call; do nothing on
    /// every later call.
    ///
    /// egui runs the application's update once per pass and gives only the
    /// first pass the taken events (later passes see an empty list), so only
    /// the first pass may receive the records.
    pub(crate) fn deliver_once(&mut self, sink: impl FnMut(KeyRecord)) {
        std::mem::take(&mut self.records).into_iter().for_each(sink);
    }
}

/// Builds and buffers a window's [`KeyRecord`]s and owns its per-side
/// modifier state.
#[derive(Debug, Default)]
pub struct KeyRecorder {
    tracker: SideModifierTracker,
    pending: Vec<KeyRecord>,
}

impl KeyRecorder {
    /// Feed a non-key window event (`ModifiersChanged`, focus loss) to the
    /// per-side tracker. Every other event is ignored.
    pub(crate) fn observe_window_event(&mut self, event: &WindowEvent) {
        if let Some(side_event) = side_event_from_window_event(event) {
            self.tracker.apply(&side_event);
        }
    }

    /// Record one forwarded key event.
    ///
    /// `draft` is the winit-derived record; `tail` and `offset` are as for
    /// [`classify_emitted`]. The per-side state is updated by this event
    /// first, so the record shows the state after it.
    pub(crate) fn record_key(&mut self, draft: KeyRecord, tail: &[egui::Event], offset: usize) {
        let record = self.complete(draft, classify_emitted(tail, offset), offset);
        self.pending.push(record);
    }

    /// Build the record of a key event the windowing layer intercepts before
    /// egui-winit sees it, and hand it back instead of buffering it.
    ///
    /// The per-side state is updated exactly as for [`Self::record_key`], so
    /// the record shows the state after the event and the next record starts
    /// from it. `emitted` is empty, because egui-winit never saw the event,
    /// and `queued_at` is `offset`, the length of the frame's event list now.
    pub(crate) fn record_intercepted_key(&mut self, draft: KeyRecord, offset: usize) -> KeyRecord {
        self.complete(draft, EmittedEvents::default(), offset)
    }

    /// Fill the parts of `draft` that the recorder owns: the per-side state
    /// after the event, the egui events it produced and its position.
    fn complete(
        &mut self,
        mut draft: KeyRecord,
        emitted: EmittedEvents,
        offset: usize,
    ) -> KeyRecord {
        draft.sides = self.tracker.apply(&SideTrackerEvent::Key {
            logical_key: &draft.logical_key,
            physical_key: draft.physical_key,
            location: draft.location,
            transition: draft.transition,
            repeat: draft.repeat,
        });
        draft.emitted = emitted;
        draft.queued_at = EventIndex::new(offset);
        draft
    }

    /// Take every buffered record. Called at the moment the frame's events are
    /// taken; see the module documentation for why the two must coincide.
    pub(crate) fn take(&mut self) -> KeyRecordBatch {
        KeyRecordBatch {
            records: std::mem::take(&mut self.pending),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        ClipboardEvent, EmittedEvents, EventIndex, KeyOrigin, KeyRecord, KeyRecorder, KeyRepeat,
        KeyTransition, classify_emitted,
    };
    use crate::modifier_tracker::{ModifierSide, SideModifiers};
    use winit::event::{Modifiers, WindowEvent};
    use winit::keyboard::{
        Key, KeyCode, KeyLocation, ModifiersState, NamedKey, PhysicalKey, SmolStr,
    };

    fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn text_event(text: &str) -> egui::Event {
        egui::Event::Text(text.to_owned())
    }

    /// An unrelated event standing in for whatever precedes a key event in
    /// the frame's list.
    fn filler() -> egui::Event {
        egui::Event::PointerGone
    }

    fn index(i: usize) -> EventIndex {
        EventIndex::new(i)
    }

    fn draft(logical_key: Key, physical: KeyCode, text: Option<&str>) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(physical),
            location: KeyLocation::Standard,
            key_without_modifiers: logical_key.clone(),
            logical_key,
            text: text.map(SmolStr::new),
            text_with_all_modifiers: text.map(SmolStr::new),
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides: SideModifiers::default(),
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        }
    }

    fn letter(c: &str, code: KeyCode) -> KeyRecord {
        draft(Key::Character(SmolStr::new(c)), code, Some(c))
    }

    /// Classify `tail` appended after `before` unrelated events, the way the
    /// integration layer does: the tail is the suffix of the frame's list.
    fn classify_after(before: usize, tail: &[egui::Event]) -> EmittedEvents {
        let mut events: Vec<egui::Event> = (0..before).map(|_| filler()).collect();
        events.extend_from_slice(tail);
        classify_emitted(&events[before..], before)
    }

    #[test]
    fn plain_key_emits_only_a_key_at_its_absolute_index() {
        let emitted = classify_after(3, &[key_event(egui::Key::ArrowUp, true)]);
        assert_eq!(emitted.key, Some(index(3)));
        assert_eq!(emitted.text, None);
        assert_eq!(emitted.clipboard, None);
    }

    #[test]
    fn key_with_text_emits_key_then_text() {
        let emitted = classify_after(5, &[key_event(egui::Key::A, true), text_event("a")]);
        assert_eq!(emitted.key, Some(index(5)));
        assert_eq!(emitted.text, Some(index(6)));
        assert_eq!(emitted.clipboard, None);
    }

    #[test]
    fn clipboard_shortcut_emits_only_the_clipboard_event() {
        let copy = classify_after(2, &[egui::Event::Copy]);
        assert_eq!(
            copy.clipboard,
            Some((ClipboardEvent::Copy, EventIndex::new(2)))
        );
        assert_eq!(copy.key, None);
        assert_eq!(copy.text, None);

        let cut = classify_after(2, &[egui::Event::Cut]);
        assert_eq!(
            cut.clipboard,
            Some((ClipboardEvent::Cut, EventIndex::new(2)))
        );

        let paste = classify_after(2, &[egui::Event::Paste("x".to_owned())]);
        assert_eq!(
            paste.clipboard,
            Some((ClipboardEvent::Paste, EventIndex::new(2)))
        );
    }

    #[test]
    fn key_then_appended_paste_emits_both() {
        // A lone Ctrl+V: the key reaches egui as a key and the windowing layer
        // appends the clipboard text after it. One record claims both.
        let emitted = classify_after(
            2,
            &[
                key_event(egui::Key::V, true),
                egui::Event::Paste("x".to_owned()),
            ],
        );
        assert_eq!(emitted.key, Some(index(2)));
        assert_eq!(emitted.text, None);
        assert_eq!(
            emitted.clipboard,
            Some((ClipboardEvent::Paste, EventIndex::new(3)))
        );
    }

    #[test]
    fn unmapped_key_with_printable_text_emits_only_text() {
        let emitted = classify_after(4, &[text_event("é")]);
        assert_eq!(emitted.key, None);
        assert_eq!(emitted.text, Some(index(4)));
        assert_eq!(emitted.clipboard, None);
    }

    #[test]
    fn ime_processed_key_emits_nothing() {
        let emitted = classify_after(7, &[]);
        assert_eq!(emitted, EmittedEvents::default());
    }

    #[test]
    fn unrelated_events_in_the_tail_are_ignored_and_do_not_shift_indices() {
        // Not something egui-winit does for a key event; the classifier must
        // still never mis-attribute one.
        let emitted = classify_after(
            1,
            &[
                filler(),
                key_event(egui::Key::A, true),
                filler(),
                text_event("a"),
            ],
        );
        assert_eq!(emitted.key, Some(index(2)));
        assert_eq!(emitted.text, Some(index(4)));
    }

    #[test]
    fn recorder_stamps_absolute_indices_and_sides_on_each_record() {
        let mut recorder = KeyRecorder::default();
        recorder.record_key(
            letter("a", KeyCode::KeyA),
            &[key_event(egui::Key::A, true), text_event("a")],
            3,
        );
        recorder.record_key(letter("b", KeyCode::KeyB), &[], 5);

        let mut seen = Vec::new();
        recorder.take().deliver_once(|r| seen.push(r));
        assert_eq!(
            seen.len(),
            2,
            "one record per forwarded key, even with no emission"
        );
        assert_eq!(seen[0].emitted.key, Some(index(3)));
        assert_eq!(seen[0].emitted.text, Some(index(4)));
        assert_eq!(seen[1].emitted, EmittedEvents::default());
    }

    #[test]
    fn recorder_stamps_the_forward_offset_as_queued_at() {
        let mut recorder = KeyRecorder::default();
        // A record with an emission, one without, and one at offset zero.
        recorder.record_key(
            letter("a", KeyCode::KeyA),
            &[key_event(egui::Key::A, true)],
            3,
        );
        recorder.record_key(letter("b", KeyCode::KeyB), &[], 4);
        recorder.record_key(letter("c", KeyCode::KeyC), &[], 0);

        let mut seen = Vec::new();
        recorder.take().deliver_once(|r| seen.push(r));
        assert_eq!(seen[0].queued_at, index(3));
        assert_eq!(
            seen[1].queued_at,
            index(4),
            "a record with no emission still has a position"
        );
        assert_eq!(seen[2].queued_at, index(0));
    }

    #[test]
    fn a_modifier_press_record_shows_its_own_modifier_held() {
        let mut recorder = KeyRecorder::default();
        let mut shift = draft(Key::Named(NamedKey::Shift), KeyCode::ShiftLeft, None);
        shift.location = KeyLocation::Left;
        // egui-winit has no logical mapping for Shift, so it falls back to the
        // physical key: one `Event::Key` and no text.
        recorder.record_key(shift, &[key_event(egui::Key::ShiftLeft, true)], 0);

        let mut seen = Vec::new();
        recorder.take().deliver_once(|r| seen.push(r));
        assert_eq!(seen[0].sides.shift, ModifierSide::Left);
        assert_eq!(seen[0].sides.control, ModifierSide::None);
    }

    #[test]
    fn a_synthetic_press_is_recorded_with_no_emission_and_still_seeds_the_sides() {
        // X11 and Windows send synthetic presses at focus-in for keys already
        // held; egui-winit ignores them, but the side state must learn them.
        let mut recorder = KeyRecorder::default();
        let mut sup = draft(Key::Named(NamedKey::Super), KeyCode::SuperRight, None);
        sup.location = KeyLocation::Right;
        sup.origin = KeyOrigin::FocusSynthesized;
        recorder.record_key(sup, &[], 0);

        let mut seen = Vec::new();
        recorder.take().deliver_once(|r| seen.push(r));
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].origin, KeyOrigin::FocusSynthesized);
        assert_eq!(seen[0].emitted, EmittedEvents::default());
        assert_eq!(seen[0].sides.super_key, ModifierSide::Right);
    }

    #[test]
    fn an_intercepted_key_has_no_emission_a_position_and_is_not_buffered() {
        let mut recorder = KeyRecorder::default();
        let record = recorder.record_intercepted_key(
            draft(
                Key::Character(SmolStr::new("5")),
                KeyCode::Numpad5,
                Some("5"),
            ),
            7,
        );
        assert_eq!(record.emitted, EmittedEvents::default());
        assert_eq!(record.queued_at, index(7));
        assert_eq!(record.physical_key, PhysicalKey::Code(KeyCode::Numpad5));
        assert_eq!(record.logical_key, Key::Character(SmolStr::new("5")));

        // The record travels to the caller; the frame's batch holds none.
        let mut seen = Vec::new();
        recorder.take().deliver_once(|r| seen.push(r));
        assert_eq!(seen, Vec::<KeyRecord>::new());
    }

    #[test]
    fn an_intercepted_key_shows_the_sides_held_when_it_arrives() {
        let mut recorder = KeyRecorder::default();
        let mut ctrl = draft(Key::Named(NamedKey::Control), KeyCode::ControlLeft, None);
        ctrl.location = KeyLocation::Left;
        recorder.record_key(ctrl, &[], 0);

        let intercepted = recorder.record_intercepted_key(
            draft(
                Key::Named(NamedKey::ContextMenu),
                KeyCode::ContextMenu,
                None,
            ),
            0,
        );
        assert_eq!(intercepted.sides.control, ModifierSide::Left);
    }

    #[test]
    fn an_intercepted_modifier_press_advances_the_shared_side_state() {
        // The same tracker serves both paths: a modifier applied through the
        // intercept is held for the next forwarded record.
        let mut recorder = KeyRecorder::default();
        let mut alt = draft(Key::Named(NamedKey::Alt), KeyCode::AltRight, None);
        alt.location = KeyLocation::Right;
        let intercepted = recorder.record_intercepted_key(alt, 0);
        assert_eq!(intercepted.sides.alt, ModifierSide::Right);

        recorder.record_key(letter("a", KeyCode::KeyA), &[], 0);
        let mut seen = Vec::new();
        recorder.take().deliver_once(|r| seen.push(r));
        assert_eq!(seen[0].sides.alt, ModifierSide::Right);
    }

    #[test]
    fn modifiers_changed_and_focus_loss_reach_the_side_tracker() {
        let mut recorder = KeyRecorder::default();
        let mut ctrl = draft(Key::Named(NamedKey::Control), KeyCode::ControlLeft, None);
        ctrl.location = KeyLocation::Left;
        recorder.record_key(ctrl, &[], 0);

        // The aggregate says Control was released outside the window.
        recorder.observe_window_event(&WindowEvent::ModifiersChanged(Modifiers::from(
            ModifiersState::empty(),
        )));
        recorder.record_key(letter("a", KeyCode::KeyA), &[], 0);

        // Focus loss clears whatever remains.
        let mut alt = draft(Key::Named(NamedKey::Alt), KeyCode::AltRight, None);
        alt.location = KeyLocation::Right;
        recorder.record_key(alt, &[], 0);
        recorder.observe_window_event(&WindowEvent::Focused(false));
        recorder.record_key(letter("b", KeyCode::KeyB), &[], 0);

        let mut seen = Vec::new();
        recorder.take().deliver_once(|r| seen.push(r));
        assert_eq!(seen[0].sides.control, ModifierSide::Left);
        assert_eq!(seen[1].sides.control, ModifierSide::None);
        assert_eq!(seen[2].sides.alt, ModifierSide::Right);
        assert_eq!(seen[3].sides.alt, ModifierSide::None);
    }

    /// What a window delivers around one `App::update` call per egui pass.
    #[derive(Debug, PartialEq, Eq)]
    enum Delivered {
        Record(String),
        Update,
    }

    fn named(c: &str) -> KeyRecord {
        letter(c, KeyCode::KeyA)
    }

    fn record_name(record: &KeyRecord) -> String {
        record
            .text
            .as_ref()
            .map_or_else(String::new, ToString::to_string)
    }

    #[test]
    fn records_precede_the_first_pass_in_order_and_later_passes_get_none() {
        let mut recorder = KeyRecorder::default();
        recorder.record_key(named("1"), &[], 0);
        recorder.record_key(named("2"), &[], 0);
        recorder.record_key(named("3"), &[], 0);

        let mut batch = recorder.take();
        let mut log = Vec::new();
        // Three passes: egui may discard and re-run the update.
        for _ in 0..3 {
            batch.deliver_once(|r| log.push(Delivered::Record(record_name(&r))));
            log.push(Delivered::Update);
        }

        assert_eq!(
            log,
            vec![
                Delivered::Record("1".to_owned()),
                Delivered::Record("2".to_owned()),
                Delivered::Record("3".to_owned()),
                Delivered::Update,
                Delivered::Update,
                Delivered::Update,
            ]
        );
    }

    #[test]
    fn records_taken_without_an_update_are_dropped_with_their_events() {
        let mut recorder = KeyRecorder::default();
        recorder.record_key(named("1"), &[], 0);

        // The events were taken but no update ran: the batch is discarded.
        drop(recorder.take());

        recorder.record_key(named("2"), &[], 0);
        let mut seen = Vec::new();
        recorder.take().deliver_once(|r| seen.push(record_name(&r)));
        assert_eq!(
            seen,
            vec!["2".to_owned()],
            "a record must never be delivered against a later frame's events"
        );
    }

    #[test]
    fn taking_twice_in_a_row_yields_an_empty_second_batch() {
        let mut recorder = KeyRecorder::default();
        recorder.record_key(named("1"), &[], 0);
        let mut first = Vec::new();
        recorder.take().deliver_once(|r| first.push(r));
        let mut second = Vec::new();
        recorder.take().deliver_once(|r| second.push(r));
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 0);
    }
}
