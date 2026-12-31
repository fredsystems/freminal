// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Pairing of a frame's egui events with the windowing layer's key records.
//!
//! egui-winit turns a winit `KeyboardInput` into `Event::Key` / `Event::Text`
//! (or a clipboard event) and drops what identifies the winit event. The
//! windowing layer reports that identity as a [`KeyRecord`] and says which
//! indices of the frame's `RawInput::events` the event produced. This module
//! resolves those indices into a [`KeyIdentityTable`] parallel to the
//! frame's events, and works out the per-side modifier state each event was
//! delivered under.
//!
//! # Lifetime of a table
//!
//! The table is built once per `App::update` pass, before any early return,
//! from the records queued on the window. egui hands the events only to the
//! first pass of a frame, so a later pass finds no records and no events and
//! builds an empty table. The table owns the pass's records once, and each
//! event refers to its record by index. The active pane takes the table out
//! of the widget when it has read it (see `FreminalTerminalWidget::show`), so
//! a pass that never rebuilt it finds it empty. A record that matched no
//! event keeps its modifier state, which still reaches the window.
//!
//! # Records that produced no event
//!
//! A key egui-winit has no event for (Hyper, Meta, a media key with no
//! physical code) has a record and no egui event. Such a record is kept, with
//! the position in the frame's event list it was queued at, so the pane can
//! act on it in order: [`KeyIdentityTable::unemitted_at`].
//!
//! # Per-event modifier state
//!
//! The state an event is read under is its own record's state (taken after
//! the record's own transition, so a Super press sees Super held). An event
//! without a record sees the state after the latest record that matched an
//! event at a lower index, or the window's carried state at the start of the
//! frame. A record that matched no event (a synthetic focus-in press, an
//! IME-processed key) has no position in the event list; it takes effect from
//! the end of the preceding record's events. A `WindowFocused` event applies
//! `held_keys_after_focus_change`: focus loss clears the held modifiers.

use freminal_windowing::{ClipboardEvent, EmittedEvents, KeyRecord, SideModifiers};
use tracing::debug;

use super::input::held_keys_after_focus_change;

/// The identity of the winit key event behind one egui event.
///
/// A newtype over the windowing layer's [`KeyRecord`]: the record already is
/// the identity (physical key, location, logical key, key without modifiers,
/// text, text with all modifiers, press or release, repeat, origin and the
/// per-side modifier state). The type exists so that consumers name "the
/// identity of an event" rather than "a record that happened to match".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyIdentity(KeyRecord);

impl KeyIdentity {
    /// The winit-derived record this identity was resolved from.
    #[must_use]
    pub const fn record(&self) -> &KeyRecord {
        &self.0
    }
}

/// The kind of egui event a record says it produced, for logging only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmittedKind {
    Key,
    Text,
    Cut,
    Copy,
    Paste,
    PasteImage,
}

impl EmittedKind {
    const fn from_clipboard(event: ClipboardEvent) -> Self {
        match event {
            ClipboardEvent::Cut => Self::Cut,
            ClipboardEvent::Copy => Self::Copy,
            ClipboardEvent::Paste => Self::Paste,
            ClipboardEvent::PasteImage => Self::PasteImage,
        }
    }

    /// Whether `event` is the kind of egui event this record claims.
    const fn matches(self, event: &egui::Event) -> bool {
        matches!(
            (self, event),
            (Self::Key, egui::Event::Key { .. })
                | (Self::Text, egui::Event::Text(_))
                | (Self::Cut, egui::Event::Cut)
                | (Self::Copy, egui::Event::Copy)
                | (Self::Paste, egui::Event::Paste(_))
                | (Self::PasteImage, egui::Event::PasteImage(_))
        )
    }
}

/// Why a recorded index did not resolve to an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mismatch {
    OutOfRange,
    WrongEventType,
}

/// Check that `events[index]` is the kind of event a record claims, logging
/// the event kind (never its payload) when it is not.
fn resolve_index(events: &[egui::Event], kind: EmittedKind, index: usize) -> Option<usize> {
    let mismatch = match events.get(index) {
        None => Mismatch::OutOfRange,
        Some(event) if kind.matches(event) => return Some(index),
        Some(_) => Mismatch::WrongEventType,
    };
    debug!(
        ?kind,
        ?mismatch,
        "key record index does not resolve to an event of that kind"
    );
    None
}

/// The per-event identities and modifier state of one `update` pass.
///
/// `identities` and `sides` are parallel to the pass's `RawInput::events`;
/// `identities` holds, for each event, the index in `records` of the record
/// that produced it. An empty (default) table answers "no identity, no
/// modifiers held" for every index.
#[derive(Debug, Default)]
pub struct KeyIdentityTable {
    records: Vec<KeyIdentity>,
    identities: Vec<Option<usize>>,
    sides: Vec<SideModifiers>,
    final_sides: SideModifiers,
    unemitted: Vec<UnemittedRecord>,
}

/// A record whose winit event produced no egui event, and where in the frame's
/// event list it was queued.
#[derive(Debug, Clone, Copy)]
struct UnemittedRecord {
    /// Index into [`KeyIdentityTable::records`].
    record: usize,
    /// The event it precedes: its `queued_at`, clamped to the event count, so
    /// a record queued after the last event is at `events.len()`.
    position: usize,
}

impl KeyIdentityTable {
    /// Resolve `records` against the pass's `events`.
    ///
    /// `carried` is the window's modifier state at the start of the frame.
    /// Records are consumed in order; those that match no event contribute
    /// their modifier state and nothing else.
    #[must_use]
    pub fn build(events: &[egui::Event], carried: SideModifiers, records: Vec<KeyRecord>) -> Self {
        let event_count = events.len();
        let mut identities: Vec<Option<usize>> = vec![None; event_count];
        // The state a record reports for the events it produced.
        let mut own: Vec<Option<SideModifiers>> = vec![None; event_count];
        // The state a record with no events applies from event `i` onwards;
        // the extra slot is the end of the frame.
        let mut applied_before: Vec<Option<SideModifiers>> = vec![None; event_count + 1];
        let mut unemitted = Vec::new();

        for (record_index, record) in records.iter().enumerate() {
            let emitted = record.emitted;
            if emitted == EmittedEvents::default() {
                unemitted.push(UnemittedRecord {
                    record: record_index,
                    position: record.queued_at.get().min(event_count),
                });
            }
            let claims = [
                emitted.key.map(|i| (EmittedKind::Key, i.get())),
                emitted.text.map(|i| (EmittedKind::Text, i.get())),
                emitted
                    .clipboard
                    .map(|(kind, i)| (EmittedKind::from_clipboard(kind), i.get())),
            ];
            let mut matched_anything = false;
            for (kind, claimed_index) in claims.into_iter().flatten() {
                if let Some(index) = resolve_index(events, kind, claimed_index) {
                    matched_anything = true;
                    identities[index] = Some(record_index);
                    own[index] = Some(record.sides);
                }
            }
            // A record that matched no event has no event of its own; its
            // state applies at the position it was queued at, so an event
            // that arrived before it (a focus change) cannot wipe it and one
            // that arrived after it sees it.
            if !matched_anything {
                applied_before[record.queued_at.get().min(event_count)] = Some(record.sides);
            }
        }

        let mut running = carried;
        let mut sides = Vec::with_capacity(event_count);
        for (index, event) in events.iter().enumerate() {
            if let Some(state) = applied_before[index] {
                running = state;
            }
            if let Some(state) = own[index] {
                running = state;
            } else if let egui::Event::WindowFocused(focused) = event {
                running = held_keys_after_focus_change(*focused, running);
            }
            sides.push(running);
        }
        if let Some(state) = applied_before[event_count] {
            running = state;
        }

        Self {
            records: records.into_iter().map(KeyIdentity).collect(),
            identities,
            sides,
            final_sides: running,
            unemitted,
        }
    }

    /// Take the window's queued `pending` records and resolve them against
    /// this pass's `events`, advancing `window_sides` to the state after the
    /// pass.
    ///
    /// Called once per `update` pass at its top, before any early return, so
    /// the queue is emptied even for a frame in which no pane runs its input
    /// path (a modal is open, an inactive pane, a search overlay): a Super
    /// press or release in such a frame is not lost. A later pass of the same
    /// frame finds the queue empty and no events.
    pub fn resolve_pass(
        events: &[egui::Event],
        pending: &mut Vec<KeyRecord>,
        window_sides: &mut SideModifiers,
    ) -> Self {
        let table = Self::build(events, *window_sides, std::mem::take(pending));
        *window_sides = table.final_sides();
        table
    }

    /// The identity of the winit event behind `events[index]`, if a record
    /// matched it.
    #[must_use]
    pub fn identity_at(&self, index: usize) -> Option<&KeyIdentity> {
        self.record_index_at(index)
            .and_then(|record| self.records.get(record))
    }

    /// The position in this pass's record list of the record behind
    /// `events[index]`, if one matched it. Two events with the same position
    /// came from one winit event.
    #[must_use]
    pub fn record_index_at(&self, index: usize) -> Option<usize> {
        self.identities.get(index).copied().flatten()
    }

    /// The indices of the events the record at `record_index` produced, in
    /// event order.
    pub fn events_of_record(&self, record_index: usize) -> impl Iterator<Item = usize> {
        self.identities
            .iter()
            .enumerate()
            .filter(move |(_, record)| **record == Some(record_index))
            .map(|(event_index, _)| event_index)
    }

    /// Whether any record produced no egui event. A frame with such a record
    /// has keyboard input to act on even when it has no events at all.
    #[must_use]
    pub const fn has_unemitted(&self) -> bool {
        !self.unemitted.is_empty()
    }

    /// The records that produced no egui event and were queued just before
    /// `events[position]`, in the order they arrived. `position` equal to the
    /// number of events is the end of the frame.
    pub fn unemitted_at(&self, position: usize) -> impl Iterator<Item = &KeyRecord> {
        self.unemitted
            .iter()
            .filter(move |unemitted| unemitted.position == position)
            .filter_map(|unemitted| self.records.get(unemitted.record))
            .map(KeyIdentity::record)
    }

    /// Every record of the pass, in the order it arrived, whether or not it
    /// produced an event.
    pub fn records(&self) -> impl Iterator<Item = &KeyRecord> {
        self.records.iter().map(KeyIdentity::record)
    }

    /// The per-side modifier state `events[index]` is read under.
    #[must_use]
    pub fn sides_at(&self, index: usize) -> SideModifiers {
        self.sides.get(index).copied().unwrap_or(self.final_sides)
    }

    /// The window's modifier state after the whole pass.
    #[must_use]
    pub const fn final_sides(&self) -> SideModifiers {
        self.final_sides
    }

    /// Number of events the table covers.
    #[cfg(test)]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.identities.len()
    }

    /// Whether the table covers no events (a pass after the first, or a frame
    /// with no input).
    #[cfg(test)]
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.identities.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_windowing::{
        EmittedEvents, EventIndex, KeyOrigin, KeyRepeat, KeyTransition, ModifierSide,
    };
    use winit::keyboard::{Key, KeyCode, KeyLocation, NamedKey, PhysicalKey, SmolStr};

    fn super_held() -> SideModifiers {
        SideModifiers {
            super_key: ModifierSide::Left,
            ..SideModifiers::default()
        }
    }

    fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    fn record(
        logical: Key,
        code: KeyCode,
        sides: SideModifiers,
        emitted: EmittedEvents,
    ) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(code),
            location: KeyLocation::Standard,
            key_without_modifiers: logical.clone(),
            logical_key: logical,
            text: None,
            text_with_all_modifiers: None,
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: KeyOrigin::Physical,
            sides,
            emitted,
            queued_at: EventIndex::new(0),
        }
    }

    /// `record` as the windowing layer stamps it when `events_before` events
    /// were already in the frame's list.
    fn queued_after(mut record: KeyRecord, events_before: usize) -> KeyRecord {
        record.queued_at = EventIndex::new(events_before);
        record
    }

    fn synthetic_super_press() -> KeyRecord {
        record(
            Key::Named(NamedKey::Super),
            KeyCode::SuperLeft,
            super_held(),
            EmittedEvents::default(),
        )
    }

    fn letter(sides: SideModifiers, emitted: EmittedEvents) -> KeyRecord {
        record(
            Key::Character(SmolStr::new("a")),
            KeyCode::KeyA,
            sides,
            emitted,
        )
    }

    fn key_at(i: usize) -> EmittedEvents {
        EmittedEvents {
            key: Some(EventIndex::new(i)),
            ..EmittedEvents::default()
        }
    }

    fn idx(i: usize) -> EventIndex {
        EventIndex::new(i)
    }

    #[test]
    fn key_and_text_resolve_to_the_same_record() {
        let events = [key_event(egui::Key::A, true), egui::Event::Text("a".into())];
        let emitted = EmittedEvents {
            key: Some(idx(0)),
            text: Some(idx(1)),
            clipboard: None,
        };
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![letter(SideModifiers::default(), emitted)],
        );
        assert_eq!(table.len(), 2);
        let key = table.identity_at(0).expect("key identity");
        let text = table.identity_at(1).expect("text identity");
        assert_eq!(key, text);
        assert_eq!(key.record().physical_key, PhysicalKey::Code(KeyCode::KeyA));
    }

    #[test]
    fn the_events_of_one_record_share_its_record_index() {
        let events = [
            key_event(egui::Key::A, true),
            egui::Event::Text("a".into()),
            key_event(egui::Key::B, true),
            egui::Event::PointerGone,
        ];
        let first = EmittedEvents {
            key: Some(idx(0)),
            text: Some(idx(1)),
            clipboard: None,
        };
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![
                letter(SideModifiers::default(), first),
                letter(SideModifiers::default(), key_at(2)),
            ],
        );
        assert_eq!(table.record_index_at(0), Some(0));
        assert_eq!(table.record_index_at(1), Some(0));
        assert_eq!(table.record_index_at(2), Some(1));
        assert_eq!(table.record_index_at(3), None, "an event no record made");
        assert_eq!(table.record_index_at(9), None, "past the events");
        assert_eq!(table.events_of_record(0).collect::<Vec<_>>(), vec![0, 1]);
        assert_eq!(table.events_of_record(1).collect::<Vec<_>>(), vec![2]);
        assert_eq!(table.events_of_record(2).count(), 0);
    }

    #[test]
    fn an_identity_is_the_record_the_index_names_not_a_copy_per_event() {
        let events = [key_event(egui::Key::A, true), egui::Event::Text("a".into())];
        let emitted = EmittedEvents {
            key: Some(idx(0)),
            text: Some(idx(1)),
            clipboard: None,
        };
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![letter(SideModifiers::default(), emitted)],
        );
        let key = table.identity_at(0).expect("key identity");
        let text = table.identity_at(1).expect("text identity");
        assert!(std::ptr::eq(key, text), "one stored record serves both");
    }

    #[test]
    fn clipboard_events_resolve_by_kind() {
        let events = [
            egui::Event::Copy,
            egui::Event::Cut,
            egui::Event::Paste("x".to_owned()),
        ];
        let records = [
            (ClipboardEvent::Copy, 0),
            (ClipboardEvent::Cut, 1),
            (ClipboardEvent::Paste, 2),
        ]
        .into_iter()
        .map(|(kind, i)| {
            letter(
                SideModifiers::default(),
                EmittedEvents {
                    clipboard: Some((kind, idx(i))),
                    ..EmittedEvents::default()
                },
            )
        })
        .collect();
        let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
        assert!(table.identity_at(0).is_some(), "Copy matched");
        assert!(table.identity_at(1).is_some(), "Cut matched");
        assert!(table.identity_at(2).is_some(), "Paste matched");
    }

    #[test]
    fn out_of_range_index_yields_no_identity() {
        let events = [key_event(egui::Key::A, true)];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![letter(SideModifiers::default(), key_at(7))],
        );
        assert_eq!(table.len(), 1);
        assert!(table.identity_at(0).is_none());
        assert!(table.identity_at(7).is_none());
    }

    #[test]
    fn index_pointing_at_a_different_event_type_yields_no_identity() {
        // The record says Key at 0, but the event there is Text.
        let events = [egui::Event::Text("a".into()), egui::Event::Cut];
        let wrong_clipboard = EmittedEvents {
            clipboard: Some((ClipboardEvent::Copy, idx(1))),
            ..EmittedEvents::default()
        };
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![
                letter(SideModifiers::default(), key_at(0)),
                letter(SideModifiers::default(), wrong_clipboard),
            ],
        );
        assert!(table.identity_at(0).is_none());
        assert!(table.identity_at(1).is_none());
    }

    #[test]
    fn a_pass_with_no_events_builds_an_empty_table() {
        // egui gives only the first pass of a frame its events, so a later
        // pass finds none; and the queue was already taken.
        let table = KeyIdentityTable::build(&[], super_held(), Vec::new());
        assert!(table.is_empty());
        assert_eq!(table.final_sides(), super_held());
        assert_eq!(table.sides_at(0), super_held());
        assert!(table.identity_at(0).is_none());
    }

    #[test]
    fn resolve_pass_takes_the_queue_once_and_advances_the_window_state() {
        let events = [key_event(egui::Key::SuperLeft, true)];
        let mut pending = vec![record(
            Key::Named(NamedKey::Super),
            KeyCode::SuperLeft,
            super_held(),
            key_at(0),
        )];
        let mut window = SideModifiers::default();

        let first = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window);
        assert!(first.identity_at(0).is_some());
        assert!(pending.is_empty(), "the queue is taken, not copied");
        assert_eq!(window, super_held());

        // The second pass of the frame: no records, no events.
        let second = KeyIdentityTable::resolve_pass(&[], &mut pending, &mut window);
        assert!(second.is_empty());
        assert_eq!(window, super_held(), "an empty pass changes nothing");
    }

    #[test]
    fn record_with_an_unresolvable_index_still_reaches_the_window_state() {
        let events = [key_event(egui::Key::A, true)];
        let mut pending = vec![letter(super_held(), key_at(9))];
        let mut window = SideModifiers::default();
        let table = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window);
        assert!(table.identity_at(0).is_none());
        assert_eq!(window, super_held());
    }

    #[test]
    fn default_table_reports_nothing_held() {
        let table = KeyIdentityTable::default();
        assert!(!table.sides_at(3).super_key.is_held());
        assert!(table.identity_at(3).is_none());
    }

    #[test]
    fn an_event_sees_its_own_records_sides() {
        let events = [key_event(egui::Key::SuperLeft, true)];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![record(
                Key::Named(NamedKey::Super),
                KeyCode::SuperLeft,
                super_held(),
                key_at(0),
            )],
        );
        assert!(
            table.sides_at(0).super_key.is_held(),
            "a Super press sees its own bit"
        );
    }

    #[test]
    fn super_press_then_key_in_one_frame_sees_super_held() {
        let events = [
            key_event(egui::Key::SuperLeft, true),
            key_event(egui::Key::A, true),
        ];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![
                record(
                    Key::Named(NamedKey::Super),
                    KeyCode::SuperLeft,
                    super_held(),
                    key_at(0),
                ),
                letter(super_held(), key_at(1)),
            ],
        );
        assert_eq!(table.sides_at(0), super_held());
        assert!(table.sides_at(1).super_key.is_held());
        assert_eq!(table.final_sides(), super_held());
    }

    #[test]
    fn super_release_then_key_in_one_frame_sees_super_released() {
        let events = [
            key_event(egui::Key::SuperLeft, false),
            key_event(egui::Key::A, true),
        ];
        let table = KeyIdentityTable::build(
            &events,
            super_held(),
            vec![
                record(
                    Key::Named(NamedKey::Super),
                    KeyCode::SuperLeft,
                    SideModifiers::default(),
                    key_at(0),
                ),
                letter(SideModifiers::default(), key_at(1)),
            ],
        );
        assert!(!table.sides_at(0).super_key.is_held());
        assert!(!table.sides_at(1).super_key.is_held());
        assert!(!table.final_sides().super_key.is_held());
    }

    #[test]
    fn event_without_a_record_sees_the_preceding_records_state() {
        let events = [
            key_event(egui::Key::SuperLeft, true),
            egui::Event::PointerGone,
        ];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![record(
                Key::Named(NamedKey::Super),
                KeyCode::SuperLeft,
                super_held(),
                key_at(0),
            )],
        );
        assert!(table.sides_at(1).super_key.is_held());
    }

    #[test]
    fn event_before_any_record_sees_the_carried_state() {
        let events = [egui::Event::PointerGone, key_event(egui::Key::A, true)];
        let table =
            KeyIdentityTable::build(&events, super_held(), vec![letter(super_held(), key_at(1))]);
        assert!(table.sides_at(0).super_key.is_held());
    }

    #[test]
    fn focus_loss_clears_the_running_state_and_focus_gain_keeps_it() {
        let lost = [egui::Event::WindowFocused(false), egui::Event::PointerGone];
        let table = KeyIdentityTable::build(&lost, super_held(), Vec::new());
        assert!(!table.sides_at(0).super_key.is_held());
        assert!(!table.sides_at(1).super_key.is_held());
        assert!(!table.final_sides().super_key.is_held());

        let gained = [egui::Event::WindowFocused(true)];
        let table = KeyIdentityTable::build(&gained, super_held(), Vec::new());
        assert!(table.sides_at(0).super_key.is_held());
        assert!(table.final_sides().super_key.is_held());
    }

    #[test]
    fn record_that_emitted_nothing_still_reaches_the_final_state() {
        // A synthetic press at focus-in produces no egui event (egui-winit
        // ignores it), but the window must still see Super held.
        let events = [egui::Event::WindowFocused(true)];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![record(
                Key::Named(NamedKey::Super),
                KeyCode::SuperLeft,
                super_held(),
                EmittedEvents::default(),
            )],
        );
        assert!(table.identity_at(0).is_none());
        assert_eq!(table.final_sides(), super_held());
    }

    #[test]
    fn unknown_side_counts_as_held() {
        let unknown = SideModifiers {
            super_key: ModifierSide::Unknown,
            ..SideModifiers::default()
        };
        let events = [key_event(egui::Key::A, true)];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![letter(unknown, key_at(0))],
        );
        assert!(table.sides_at(0).super_key.is_held());
        assert!(table.final_sides().super_key.is_held());
    }

    #[test]
    fn focus_out_and_in_in_one_frame_then_a_synthetic_press_leaves_super_held() {
        // The window lost and regained focus within the frame; the synthetic
        // press for the Super key still held at focus-in was forwarded after
        // both, so the focus-out must not wipe it.
        let events = [
            egui::Event::WindowFocused(false),
            egui::Event::WindowFocused(true),
        ];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![queued_after(synthetic_super_press(), 2)],
        );
        assert!(table.identity_at(0).is_none());
        assert!(table.final_sides().super_key.is_held());
    }

    #[test]
    fn a_synthetic_press_between_focus_out_and_focus_in_stays_held() {
        let events = [
            egui::Event::WindowFocused(false),
            egui::Event::WindowFocused(true),
        ];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![queued_after(synthetic_super_press(), 1)],
        );
        assert!(!table.sides_at(0).super_key.is_held());
        assert!(table.sides_at(1).super_key.is_held());
        assert!(table.final_sides().super_key.is_held());
    }

    #[test]
    fn a_record_queued_before_a_focus_out_is_cleared_by_it() {
        let events = [egui::Event::WindowFocused(false)];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![queued_after(synthetic_super_press(), 0)],
        );
        assert!(!table.final_sides().super_key.is_held());
    }

    #[test]
    fn a_queued_at_past_the_end_of_the_events_is_clamped_to_the_end() {
        let events = [egui::Event::PointerGone];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![queued_after(synthetic_super_press(), 40)],
        );
        assert!(!table.sides_at(0).super_key.is_held());
        assert!(table.final_sides().super_key.is_held());
    }

    fn hyper_press() -> KeyRecord {
        record(
            Key::Named(NamedKey::Hyper),
            KeyCode::Hyper,
            SideModifiers::default(),
            EmittedEvents::default(),
        )
    }

    fn unemitted_codes(table: &KeyIdentityTable, position: usize) -> Vec<PhysicalKey> {
        table
            .unemitted_at(position)
            .map(|record| record.physical_key)
            .collect()
    }

    #[test]
    fn a_record_with_no_emission_is_found_at_the_position_it_was_queued_at() {
        let events = [
            key_event(egui::Key::A, true),
            egui::Event::PointerGone,
            key_event(egui::Key::B, true),
        ];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![
                letter(SideModifiers::default(), key_at(0)),
                queued_after(hyper_press(), 1),
                letter(SideModifiers::default(), key_at(2)),
            ],
        );
        assert!(table.has_unemitted());
        assert_eq!(unemitted_codes(&table, 0), Vec::<PhysicalKey>::new());
        assert_eq!(
            unemitted_codes(&table, 1),
            vec![PhysicalKey::Code(KeyCode::Hyper)]
        );
        assert_eq!(unemitted_codes(&table, 2), Vec::<PhysicalKey>::new());
        assert_eq!(unemitted_codes(&table, 3), Vec::<PhysicalKey>::new());
    }

    #[test]
    fn a_record_queued_after_the_last_event_is_at_the_end_of_the_frame() {
        let events = [key_event(egui::Key::A, true)];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![
                letter(SideModifiers::default(), key_at(0)),
                queued_after(hyper_press(), 1),
            ],
        );
        assert_eq!(
            unemitted_codes(&table, 1),
            vec![PhysicalKey::Code(KeyCode::Hyper)]
        );
        // A position past the events (a stale queued_at) is clamped to the end.
        let clamped = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![queued_after(hyper_press(), 40)],
        );
        assert_eq!(
            unemitted_codes(&clamped, 1),
            vec![PhysicalKey::Code(KeyCode::Hyper)]
        );
    }

    #[test]
    fn records_with_no_emission_keep_their_arrival_order_at_one_position() {
        let mut meta = hyper_press();
        meta.physical_key = PhysicalKey::Code(KeyCode::Meta);
        let table =
            KeyIdentityTable::build(&[], SideModifiers::default(), vec![hyper_press(), meta]);
        assert_eq!(
            unemitted_codes(&table, 0),
            vec![
                PhysicalKey::Code(KeyCode::Hyper),
                PhysicalKey::Code(KeyCode::Meta)
            ]
        );
    }

    #[test]
    fn a_record_that_produced_an_event_is_not_unemitted() {
        let events = [key_event(egui::Key::A, true)];
        let table = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![letter(SideModifiers::default(), key_at(0))],
        );
        assert!(!table.has_unemitted());
        assert_eq!(unemitted_codes(&table, 0), Vec::<PhysicalKey>::new());
        assert!(!KeyIdentityTable::default().has_unemitted());
    }
}
