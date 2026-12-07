// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The keyboard half of a pane's input pass: one [`KeyEvent`] per key record.
//!
//! A keystroke reaches egui as up to three events (`Event::Key`,
//! `Event::Text`, or a clipboard event for Ctrl+C and Ctrl+X). The window's
//! [`KeyIdentityTable`] says which events came from one winit event. This
//! module reads each record once, at the first event the record produced, and
//! consumes the rest:
//!
//! 1. the binding map is asked first, over every event of the record; a bound
//!    record is never sent, whatever modifier it carries, and the key is
//!    remembered so that its release is not forwarded either;
//! 2. otherwise [`build_key_event`] describes the record and
//!    [`KeyEvent::encode`] turns that into bytes under the pane's
//!    [`EncodeModes`];
//! 3. the bytes go to the pane's PTY and to the broadcast targets, and the
//!    key is recorded.
//!
//! A record whose key has no identity in the protocol but which produced
//! printable text sends that text as a key event with no key.
//!
//! An event with no record (production has none for keys, only tests and
//! fixtures do) takes the same steps through [`build_key_event_from_egui`].
//! Every other kind of event is left to the caller.
//!
//! A repeat is dropped while DECARM is not set, whatever key it is.

use crossbeam_channel::Sender;
use egui::{Event, Modifiers};
use freminal_common::buffer_states::modes::decarm::Decarm;
use freminal_common::config::MacosOptionAsAlt;
use freminal_common::keybindings::{BindingKey, BindingMap, BindingModifiers, KeyAction, KeyCombo};
use freminal_common::send_or_log;
use freminal_terminal_emulator::input::{EncodeModes, KeyEvent, KeyEventType};
use freminal_terminal_emulator::io::InputEvent;
use freminal_terminal_emulator::recording::{EventPayload, RecordingContext};
use freminal_windowing::KeyTransition;
use winit::keyboard::PhysicalKey;

use super::alt_text::HostPlatform;
use super::input::{
    broadcast_key_bytes, egui_key_to_binding_key, egui_mods_to_binding_mods, payload_bytes,
};
use super::key_event_builder::{build_key_event, build_key_event_from_egui, build_pure_text_event};
use super::key_identity::KeyIdentityTable;

/// What the keyboard path did with one event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum KeyOutcome {
    /// Not a keyboard event: the caller routes it.
    NotKeyboard,
    /// The event's record is bound to `KeyAction`; the caller carries it out.
    /// Nothing was sent.
    Bound(KeyAction),
    /// Bytes were sent to the PTY.
    Sent,
    /// The event produced no bytes: it was consumed with its record's first
    /// event, a bound key's release, a dropped repeat, or a key the encoder
    /// has nothing to say about.
    Dropped,
}

/// What the keyboard path reads for one frame, and the bound keys it carries
/// from frame to frame.
pub(super) struct KeyInput<'a> {
    /// The frame's egui events.
    pub(super) events: &'a [Event],
    /// The window's key identities for those events.
    pub(super) identities: &'a KeyIdentityTable,
    /// The pane's modes, as the encoder reads them.
    pub(super) modes: EncodeModes,
    pub(super) binding_map: &'a BindingMap,
    pub(super) input_tx: &'a Sender<InputEvent>,
    /// The other panes of the tab while broadcast input is on, otherwise empty.
    pub(super) broadcast_targets: &'a [Sender<InputEvent>],
    pub(super) recording_ctx: Option<&'a RecordingContext<'a>>,
    /// egui's modifiers at the end of the frame.
    pub(super) frame_modifiers: Modifiers,
    /// DECARM: whether a key that is held repeats.
    pub(super) repeat_characters: Decarm,
    pub(super) platform: HostPlatform,
    pub(super) option_policy: MacosOptionAsAlt,
    /// The keys whose press was a binding and whose release has not arrived.
    pub(super) bound_keys: Vec<PhysicalKey>,
}

impl KeyInput<'_> {
    /// Route `events[index]`.
    pub(super) fn handle(&mut self, index: usize) -> KeyOutcome {
        let Some(event) = self.events.get(index) else {
            return KeyOutcome::NotKeyboard;
        };
        if !matches!(
            event,
            Event::Key { .. } | Event::Text(_) | Event::Copy | Event::Cut
        ) {
            return KeyOutcome::NotKeyboard;
        }
        match self.identities.record_index_at(index) {
            Some(record_index) => self.handle_recorded(index, record_index, event),
            None => self.handle_unrecorded(index, event),
        }
    }

    /// Forget the keys whose press was bound: the release of a key held while
    /// the window lost focus goes to another window.
    pub(super) fn forget_bound_keys(&mut self) {
        self.bound_keys.clear();
    }

    /// The bound keys still awaiting their release.
    pub(super) fn into_bound_keys(self) -> Vec<PhysicalKey> {
        self.bound_keys
    }

    /// An event that belongs to a record: acted on at the record's first
    /// event, consumed at every other.
    fn handle_recorded(&mut self, index: usize, record_index: usize, event: &Event) -> KeyOutcome {
        let identities = self.identities;
        if identities.events_of_record(record_index).next() != Some(index) {
            return KeyOutcome::Dropped;
        }
        let Some(identity) = identities.identity_at(index) else {
            return KeyOutcome::Dropped;
        };
        let record = identity.record();
        match record.transition {
            KeyTransition::Release => {
                if let Some(held) = self
                    .bound_keys
                    .iter()
                    .position(|key| *key == record.physical_key)
                {
                    self.bound_keys.swap_remove(held);
                    return KeyOutcome::Dropped;
                }
            }
            KeyTransition::Press => {
                let bound = identities
                    .events_of_record(record_index)
                    .find_map(|i| self.events.get(i).and_then(|e| self.bound_action(e)));
                if let Some(action) = bound {
                    if !self.bound_keys.contains(&record.physical_key) {
                        self.bound_keys.push(record.physical_key);
                    }
                    return KeyOutcome::Bound(action);
                }
            }
        }
        let sides = identities.sides_at(index);
        build_key_event(record, sides, self.platform, self.option_policy)
            .or_else(|| build_pure_text_event(record))
            .map_or(KeyOutcome::Dropped, |key_event| {
                self.send(&key_event, event)
            })
    }

    /// An event with no record: bound, or described from egui's own data.
    fn handle_unrecorded(&self, index: usize, event: &Event) -> KeyOutcome {
        if let Some(action) = self.bound_action(event) {
            return KeyOutcome::Bound(action);
        }
        build_key_event_from_egui(event, self.identities.sides_at(index))
            .map_or(KeyOutcome::Dropped, |key_event| {
                self.send(&key_event, event)
            })
    }

    /// The action the binding map has for a key press, or for the copy
    /// event egui-winit makes of Ctrl+C and Ctrl+Shift+C.
    fn bound_action(&self, event: &Event) -> Option<KeyAction> {
        let combo = match event {
            Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } => KeyCombo::new(
                egui_key_to_binding_key(*key)?,
                egui_mods_to_binding_mods(*modifiers),
            ),
            Event::Copy => KeyCombo::new(
                BindingKey::C,
                BindingModifiers {
                    ctrl: true,
                    shift: self.frame_modifiers.shift,
                    alt: false,
                },
            ),
            _ => return None,
        };
        let action = self.binding_map.lookup(&combo)?;
        tracing::debug!("binding map: {combo:?} -> {action:?}");
        Some(action)
    }

    /// Encode `key_event` under the pane's modes and send the bytes.
    fn send(&self, key_event: &KeyEvent, source: &Event) -> KeyOutcome {
        KeySender {
            modes: self.modes,
            input_tx: self.input_tx,
            broadcast_targets: self.broadcast_targets,
            recording_ctx: self.recording_ctx,
            repeat_characters: self.repeat_characters,
        }
        .send(key_event, Some(source))
    }
}

/// Where one key event goes, and under which modes: the pane's PTY, the
/// broadcast targets and the recording.
///
/// The egui path and the raw-key path both send through this, so a key is
/// gated by DECARM, encoded, recorded, sent and broadcast the same way
/// whichever way it reached the GUI.
pub(super) struct KeySender<'a> {
    /// The pane's modes, as the encoder reads them.
    pub(super) modes: EncodeModes,
    pub(super) input_tx: &'a Sender<InputEvent>,
    /// The other panes of the tab while broadcast input is on, otherwise empty.
    pub(super) broadcast_targets: &'a [Sender<InputEvent>],
    pub(super) recording_ctx: Option<&'a RecordingContext<'a>>,
    /// DECARM: whether a key that is held repeats.
    pub(super) repeat_characters: Decarm,
}

impl KeySender<'_> {
    /// Encode `key_event` under the pane's modes and send the bytes.
    ///
    /// `source` is the egui event the key came from, which names it in the
    /// recording. A key with no egui event (a raw key) is not recorded.
    pub(super) fn send(&self, key_event: &KeyEvent, source: Option<&Event>) -> KeyOutcome {
        if key_event.event == KeyEventType::Repeat && self.repeat_characters != Decarm::RepeatKey {
            return KeyOutcome::Dropped;
        }
        let bytes = payload_bytes(key_event.encode(&self.modes));
        // A press or repeat is recorded whatever its encoding is, even an
        // empty one (a modifier key under no kitty flag): the recording says
        // what was typed. A release never was.
        if let (Some(ctx), Some(source)) = (self.recording_ctx, source)
            && key_event.event != KeyEventType::Release
        {
            record_key_input(ctx, source, bytes.clone());
        }
        if bytes.is_empty() {
            return KeyOutcome::Dropped;
        }
        send_or_log!(
            self.input_tx,
            InputEvent::Key(bytes.clone()),
            "Failed to send key input to PTY consumer"
        );
        // The bytes the active pane encoded are replayed to every target as
        // they are, not encoded again under each target's modes.
        broadcast_key_bytes(self.broadcast_targets, &bytes);
        KeyOutcome::Sent
    }
}

/// Emit the keyboard-input recording event for `encoded`, named after the
/// egui event it came from.
fn record_key_input(ctx: &RecordingContext<'_>, source: &Event, encoded: Vec<u8>) {
    let (key_name, modifiers) = match source {
        Event::Text(text) => (text.clone(), 0),
        Event::Key { key, modifiers, .. } => (
            key.name().to_string(),
            modifiers_to_recording_u8(*modifiers),
        ),
        Event::Copy => ("Ctrl+C".to_string(), 2),
        Event::Cut => ("Ctrl+X".to_string(), 2),
        _ => (String::new(), 0),
    };
    ctx.emit_input(EventPayload::KeyboardInput {
        window_id: ctx.window_id,
        pane_id: ctx.pane_id,
        key_name,
        modifiers,
        encoded,
    });
}

/// Encode egui [`Modifiers`] as a packed `u8` for FREC v2 recording.
///
/// Bit layout: 0=shift, 1=ctrl, 2=alt, 3=super/command.
const fn modifiers_to_recording_u8(m: Modifiers) -> u8 {
    let mut bits = 0u8;
    if m.shift {
        bits |= 1;
    }
    if m.ctrl {
        bits |= 2;
    }
    if m.alt {
        bits |= 4;
    }
    if m.command {
        bits |= 8;
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_common::buffer_states::modes::meta_sends_escape::MetaSendsEscape;
    use freminal_terminal_emulator::recording;
    use freminal_terminal_emulator::snapshot::TerminalSnapshot;
    use freminal_windowing::{
        ClipboardEvent, EmittedEvents, EventIndex, KeyRecord, KeyRepeat, ModifierSide,
        SideModifiers,
    };
    use winit::keyboard::{Key as WinitKey, KeyCode, KeyLocation, NamedKey, SmolStr};

    const ALT: Modifiers = Modifiers {
        alt: true,
        ..Modifiers::NONE
    };

    const ALT_SIDES: SideModifiers = SideModifiers {
        alt: ModifierSide::Left,
        shift: ModifierSide::None,
        control: ModifierSide::None,
        super_key: ModifierSide::None,
    };

    fn index(i: usize) -> EventIndex {
        EventIndex::new(i)
    }

    fn key_event(key: egui::Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }
    }

    /// A record for the physical key `code` that types `typed` (and is the
    /// key `base` without modifiers), produced by `emitted`.
    fn record(
        code: KeyCode,
        base: &str,
        typed: Option<&str>,
        sides: SideModifiers,
        emitted: EmittedEvents,
    ) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(code),
            location: KeyLocation::Standard,
            logical_key: WinitKey::Character(SmolStr::new(typed.unwrap_or(base))),
            key_without_modifiers: WinitKey::Character(SmolStr::new(base)),
            text: typed.map(SmolStr::new),
            text_with_all_modifiers: typed.map(SmolStr::new),
            transition: KeyTransition::Press,
            repeat: KeyRepeat::First,
            origin: freminal_windowing::KeyOrigin::Physical,
            sides,
            emitted,
            queued_at: index(0),
        }
    }

    /// A record for the `a` key pressed with `sides` held, that produced the
    /// events at `key` and `text`.
    fn a_record(sides: SideModifiers, key: usize, text: usize) -> KeyRecord {
        record(
            KeyCode::KeyA,
            "a",
            Some("a"),
            sides,
            EmittedEvents {
                key: Some(index(key)),
                text: Some(index(text)),
                ..EmittedEvents::default()
            },
        )
    }

    /// The pane's state for one frame of `events` under `records`.
    struct Harness {
        events: Vec<Event>,
        table: KeyIdentityTable,
        binding_map: BindingMap,
        modes: EncodeModes,
        repeat_characters: Decarm,
        frame_modifiers: Modifiers,
        bound_keys: Vec<PhysicalKey>,
    }

    impl Harness {
        fn new(events: Vec<Event>, records: Vec<KeyRecord>) -> Self {
            let table = KeyIdentityTable::build(&events, SideModifiers::default(), records);
            Self {
                events,
                table,
                binding_map: BindingMap::empty(),
                modes: EncodeModes::from_snapshot(&TerminalSnapshot::empty()),
                repeat_characters: Decarm::RepeatKey,
                frame_modifiers: Modifiers::NONE,
                bound_keys: Vec::new(),
            }
        }

        fn flags(mut self, flags: u32) -> Self {
            self.modes.kitty_keyboard_flags = flags;
            self
        }

        fn bound(mut self, map: BindingMap) -> Self {
            self.binding_map = map;
            self
        }

        /// The outcome of every event and the bytes sent, in order, with the
        /// bound keys left at the end of the frame.
        fn run(&mut self) -> (Vec<KeyOutcome>, Vec<Vec<u8>>) {
            let (tx, rx) = crossbeam_channel::unbounded();
            let mut input = KeyInput {
                events: &self.events,
                identities: &self.table,
                modes: self.modes,
                binding_map: &self.binding_map,
                input_tx: &tx,
                broadcast_targets: &[],
                recording_ctx: None,
                frame_modifiers: self.frame_modifiers,
                repeat_characters: self.repeat_characters,
                platform: HostPlatform::Other,
                option_policy: MacosOptionAsAlt::None,
                bound_keys: std::mem::take(&mut self.bound_keys),
            };
            let outcomes = (0..self.events.len()).map(|i| input.handle(i)).collect();
            self.bound_keys = input.into_bound_keys();
            let sent = rx
                .try_iter()
                .filter_map(|event| match event {
                    InputEvent::Key(bytes) => Some(bytes),
                    _ => None,
                })
                .collect();
            (outcomes, sent)
        }
    }

    fn bind(combo: KeyCombo, action: KeyAction) -> BindingMap {
        let mut map = BindingMap::empty();
        let _ = map.bind(combo, action);
        map
    }

    fn alt_a() -> KeyCombo {
        KeyCombo::new(
            BindingKey::A,
            BindingModifiers {
                alt: true,
                ..BindingModifiers::NONE
            },
        )
    }

    #[test]
    fn a_non_keyboard_event_is_left_to_the_caller() {
        let mut harness = Harness::new(vec![Event::PointerGone, Event::Paste("x".into())], vec![]);
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::NotKeyboard; 2]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_record_with_a_key_and_text_event_is_sent_once() {
        let events = vec![
            key_event(egui::Key::A, true, Modifiers::NONE),
            Event::Text("a".into()),
        ];
        let mut harness = Harness::new(events, vec![a_record(SideModifiers::default(), 0, 1)]);
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Sent, KeyOutcome::Dropped]);
        assert_eq!(sent, vec![b"a".to_vec()]);
    }

    #[test]
    fn a_record_is_read_at_its_first_event_whatever_the_kind() {
        // The text event comes first: the record is read there, and the
        // key event is the consumed one.
        let events = vec![
            Event::Text("a".into()),
            key_event(egui::Key::A, true, Modifiers::NONE),
        ];
        let mut harness = Harness::new(events, vec![a_record(SideModifiers::default(), 1, 0)]);
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Sent, KeyOutcome::Dropped]);
        assert_eq!(sent, vec![b"a".to_vec()]);
    }

    #[test]
    fn the_record_decides_the_modifiers_not_egui() {
        // egui's key event says Alt; the record says no modifier is held.
        let events = vec![key_event(egui::Key::A, true, ALT), Event::Text("a".into())];
        let mut harness = Harness::new(events, vec![a_record(SideModifiers::default(), 0, 1)]);
        assert_eq!(harness.run().1, vec![b"a".to_vec()]);
    }

    #[test]
    fn alt_text_under_a_kitty_flag_is_a_csi_u_key() {
        let events = vec![key_event(egui::Key::A, true, ALT), Event::Text("a".into())];
        let mut harness = Harness::new(events, vec![a_record(ALT_SIDES, 0, 1)]).flags(1);
        assert_eq!(harness.run().1, vec![b"\x1b[97;3u".to_vec()]);
    }

    #[test]
    fn a_record_less_key_is_described_from_egui() {
        let mut harness = Harness::new(
            vec![key_event(egui::Key::ArrowUp, true, Modifiers::NONE)],
            vec![],
        );
        assert_eq!(harness.run().1, vec![b"\x1b[A".to_vec()]);
    }

    #[test]
    fn a_record_less_text_event_is_typed_as_it_is() {
        let mut harness = Harness::new(vec![Event::Text("é".into())], vec![]);
        assert_eq!(harness.run().1, vec!["é".as_bytes().to_vec()]);
    }

    #[test]
    fn a_bound_record_is_not_sent_and_consumes_its_text_for_any_modifier() {
        // Alt+A is bound; the record's text must not reach the PTY.
        let events = vec![key_event(egui::Key::A, true, ALT), Event::Text("a".into())];
        let mut harness = Harness::new(events, vec![a_record(ALT_SIDES, 0, 1)])
            .bound(bind(alt_a(), KeyAction::NextTab));
        let (outcomes, sent) = harness.run();
        assert_eq!(
            outcomes,
            vec![KeyOutcome::Bound(KeyAction::NextTab), KeyOutcome::Dropped]
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_bound_shifted_letter_does_not_leak_its_text() {
        // The text of a bound Shift+A is as much the record's as Alt's is.
        let shift = Modifiers {
            shift: true,
            ..Modifiers::NONE
        };
        let shift_sides = SideModifiers {
            shift: ModifierSide::Left,
            ..SideModifiers::default()
        };
        let combo = KeyCombo::new(
            BindingKey::A,
            BindingModifiers {
                shift: true,
                ..BindingModifiers::NONE
            },
        );
        let events = vec![
            key_event(egui::Key::A, true, shift),
            Event::Text("A".into()),
        ];
        let mut harness = Harness::new(events, vec![a_record(shift_sides, 0, 1)])
            .bound(bind(combo, KeyAction::NextTab));
        let (outcomes, sent) = harness.run();
        assert_eq!(
            outcomes,
            vec![KeyOutcome::Bound(KeyAction::NextTab), KeyOutcome::Dropped]
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_record_less_bound_key_is_bound() {
        let mut harness = Harness::new(vec![key_event(egui::Key::A, true, ALT)], vec![])
            .bound(bind(alt_a(), KeyAction::NextTab));
        assert_eq!(harness.run().0, vec![KeyOutcome::Bound(KeyAction::NextTab)]);
    }

    #[test]
    fn the_copy_event_is_bound_by_ctrl_shift_c_with_the_frames_shift() {
        let copy_record = record(
            KeyCode::KeyC,
            "c",
            None,
            SideModifiers::default(),
            EmittedEvents {
                clipboard: Some((ClipboardEvent::Copy, index(0))),
                ..EmittedEvents::default()
            },
        );
        let mut harness = Harness::new(vec![Event::Copy], vec![copy_record]);
        harness.binding_map = BindingMap::default();
        harness.frame_modifiers = Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::NONE
        };
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Bound(KeyAction::Copy)]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn an_unbound_copy_and_cut_are_ctrl_c_and_ctrl_x() {
        let ctrl = SideModifiers {
            control: ModifierSide::Left,
            ..SideModifiers::default()
        };
        for (event, code, base, clipboard, expected) in [
            (
                Event::Copy,
                KeyCode::KeyC,
                "c",
                ClipboardEvent::Copy,
                &b"\x03"[..],
            ),
            (
                Event::Cut,
                KeyCode::KeyX,
                "x",
                ClipboardEvent::Cut,
                &b"\x18"[..],
            ),
        ] {
            let r = record(
                code,
                base,
                None,
                ctrl,
                EmittedEvents {
                    clipboard: Some((clipboard, index(0))),
                    ..EmittedEvents::default()
                },
            );
            let mut harness = Harness::new(vec![event], vec![r]);
            assert_eq!(harness.run().1, vec![expected.to_vec()], "{base}");
        }
    }

    /// Alt+A pressed, its record, and the release of the same key.
    fn press_then_release(mods: Modifiers) -> Harness {
        let events = vec![
            key_event(egui::Key::A, true, mods),
            Event::Text("a".into()),
            key_event(egui::Key::A, false, mods),
        ];
        let press = a_record(ALT_SIDES, 0, 1);
        let mut release = record(
            KeyCode::KeyA,
            "a",
            None,
            ALT_SIDES,
            EmittedEvents {
                key: Some(index(2)),
                ..EmittedEvents::default()
            },
        );
        release.transition = KeyTransition::Release;
        Harness::new(events, vec![press, release])
    }

    #[test]
    fn the_release_of_a_bound_key_is_not_forwarded() {
        let mut harness = press_then_release(ALT)
            .flags(2 | 8)
            .bound(bind(alt_a(), KeyAction::NextTab));
        let (outcomes, sent) = harness.run();
        assert_eq!(
            outcomes,
            vec![
                KeyOutcome::Bound(KeyAction::NextTab),
                KeyOutcome::Dropped,
                KeyOutcome::Dropped
            ]
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(
            harness.bound_keys,
            Vec::<PhysicalKey>::new(),
            "the release forgets the key"
        );
    }

    #[test]
    fn the_release_of_an_unbound_key_is_forwarded_when_events_are_reported() {
        let mut harness = press_then_release(ALT).flags(2 | 8);
        let (_, sent) = harness.run();
        assert_eq!(sent, vec![b"\x1b[97;3u".to_vec(), b"\x1b[97;3:3u".to_vec()]);
    }

    #[test]
    fn a_bound_key_stays_remembered_until_its_release() {
        let events = vec![key_event(egui::Key::A, true, ALT), Event::Text("a".into())];
        let mut harness = Harness::new(events, vec![a_record(ALT_SIDES, 0, 1)])
            .bound(bind(alt_a(), KeyAction::NextTab));
        let _ = harness.run();
        assert_eq!(harness.bound_keys, vec![PhysicalKey::Code(KeyCode::KeyA)]);
        // The same key pressed again (a repeat) is not remembered twice.
        let _ = harness.run();
        assert_eq!(harness.bound_keys, vec![PhysicalKey::Code(KeyCode::KeyA)]);
    }

    #[test]
    fn forgetting_the_bound_keys_lets_a_release_through() {
        let mut harness = press_then_release(ALT)
            .flags(2 | 8)
            .bound(bind(alt_a(), KeyAction::NextTab));
        harness.bound_keys = vec![PhysicalKey::Code(KeyCode::KeyA)];
        let tx = crossbeam_channel::unbounded().0;
        let mut input = KeyInput {
            events: &harness.events,
            identities: &harness.table,
            modes: harness.modes,
            binding_map: &harness.binding_map,
            input_tx: &tx,
            broadcast_targets: &[],
            recording_ctx: None,
            frame_modifiers: Modifiers::NONE,
            repeat_characters: Decarm::RepeatKey,
            platform: HostPlatform::Other,
            option_policy: MacosOptionAsAlt::None,
            bound_keys: std::mem::take(&mut harness.bound_keys),
        };
        input.forget_bound_keys();
        assert_eq!(input.into_bound_keys(), Vec::<PhysicalKey>::new());
    }

    /// A press of `a` that is a repeat, as the windowing layer records it.
    fn repeating_a() -> Harness {
        let events = vec![
            Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: true,
                modifiers: Modifiers::NONE,
            },
            Event::Text("a".into()),
        ];
        let mut repeat = a_record(SideModifiers::default(), 0, 1);
        repeat.repeat = KeyRepeat::Repeat;
        Harness::new(events, vec![repeat])
    }

    #[test]
    fn a_repeat_is_dropped_while_decarm_is_reset() {
        let mut harness = repeating_a();
        harness.repeat_characters = Decarm::NoRepeatKey;
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Dropped, KeyOutcome::Dropped]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_repeat_is_sent_while_decarm_is_set() {
        let mut harness = repeating_a();
        assert_eq!(harness.run().1, vec![b"a".to_vec()]);
    }

    #[test]
    fn a_first_press_is_sent_while_decarm_is_reset() {
        let events = vec![
            key_event(egui::Key::A, true, Modifiers::NONE),
            Event::Text("a".into()),
        ];
        let mut harness = Harness::new(events, vec![a_record(SideModifiers::default(), 0, 1)]);
        harness.repeat_characters = Decarm::NoRepeatKey;
        assert_eq!(harness.run().1, vec![b"a".to_vec()]);
    }

    #[test]
    fn a_repeating_cursor_key_is_dropped_while_decarm_is_reset() {
        let mut up = record(
            KeyCode::ArrowUp,
            "",
            None,
            SideModifiers::default(),
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        up.logical_key = WinitKey::Named(NamedKey::ArrowUp);
        up.key_without_modifiers = WinitKey::Named(NamedKey::ArrowUp);
        up.repeat = KeyRepeat::Repeat;
        let events = vec![Event::Key {
            key: egui::Key::ArrowUp,
            physical_key: None,
            pressed: true,
            repeat: true,
            modifiers: Modifiers::NONE,
        }];
        let mut harness = Harness::new(events, vec![up]);
        harness.repeat_characters = Decarm::NoRepeatKey;
        assert_eq!(harness.run().1, Vec::<Vec<u8>>::new());
        harness.repeat_characters = Decarm::RepeatKey;
        assert_eq!(harness.run().1, vec![b"\x1b[A".to_vec()]);
    }

    #[test]
    fn alt_text_follows_1036_through_the_encoder() {
        let events = vec![key_event(egui::Key::A, true, ALT), Event::Text("a".into())];
        let mut harness = Harness::new(events, vec![a_record(ALT_SIDES, 0, 1)]);
        assert_eq!(harness.run().1, vec![b"\x1ba".to_vec()]);
        harness.modes.meta_sends_escape = MetaSendsEscape::Reset;
        assert_eq!(harness.run().1, vec![b"a".to_vec()]);
    }

    #[test]
    fn the_sent_bytes_are_broadcast_to_the_other_panes() {
        let events = vec![
            key_event(egui::Key::A, true, Modifiers::NONE),
            Event::Text("a".into()),
        ];
        let harness = Harness::new(events, vec![a_record(SideModifiers::default(), 0, 1)]);
        let (tx, _rx) = crossbeam_channel::unbounded();
        let (other_tx, other_rx) = crossbeam_channel::unbounded();
        let targets = [other_tx];
        let mut input = KeyInput {
            events: &harness.events,
            identities: &harness.table,
            modes: harness.modes,
            binding_map: &harness.binding_map,
            input_tx: &tx,
            broadcast_targets: &targets,
            recording_ctx: None,
            frame_modifiers: Modifiers::NONE,
            repeat_characters: Decarm::RepeatKey,
            platform: HostPlatform::Other,
            option_policy: MacosOptionAsAlt::None,
            bound_keys: Vec::new(),
        };
        let _ = input.handle(0);
        let _ = input.handle(1);
        let received: Vec<_> = other_rx.try_iter().collect();
        assert_eq!(received.len(), 1, "one keystroke, one broadcast");
        assert!(matches!(&received[0], InputEvent::Key(bytes) if bytes == b"a"));
    }

    /// A press that has no identity in the protocol: neither logical nor
    /// physical key is known, only the `typed` text.
    fn unidentified(typed: Option<&str>) -> KeyRecord {
        let key = WinitKey::Unidentified(winit::keyboard::NativeKey::Unidentified);
        let mut record = a_record(SideModifiers::default(), 0, 1);
        record.physical_key =
            PhysicalKey::Unidentified(winit::keyboard::NativeKeyCode::Unidentified);
        record.logical_key = key.clone();
        record.key_without_modifiers = key;
        record.text = typed.map(SmolStr::new);
        record.text_with_all_modifiers = typed.map(SmolStr::new);
        record
    }

    fn unidentified_events() -> Vec<Event> {
        vec![
            key_event(egui::Key::A, true, Modifiers::NONE),
            Event::Text("é".into()),
        ]
    }

    #[test]
    fn a_record_with_no_key_identity_still_sends_its_printable_text() {
        let mut harness = Harness::new(unidentified_events(), vec![unidentified(Some("é"))]);
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Sent, KeyOutcome::Dropped]);
        assert_eq!(sent, vec!["é".as_bytes().to_vec()]);
    }

    #[test]
    fn a_record_with_neither_identity_nor_printable_text_sends_nothing() {
        for typed in [None, Some(""), Some("\u{3}")] {
            let mut harness = Harness::new(unidentified_events(), vec![unidentified(typed)]);
            let (outcomes, sent) = harness.run();
            assert_eq!(outcomes, vec![KeyOutcome::Dropped; 2], "{typed:?}");
            assert_eq!(sent, Vec::<Vec<u8>>::new(), "{typed:?}");
        }
    }

    #[test]
    fn decarm_is_set_by_default_so_a_pane_keeps_every_repeat() {
        assert_eq!(Decarm::default(), Decarm::RepeatKey);
        assert_eq!(TerminalSnapshot::empty().repeat_keys, Decarm::RepeatKey);
    }

    /// The keyboard-input events recorded while `harness` ran one frame, as
    /// `(key name, modifier bits, encoded bytes)`.
    fn recorded(harness: &Harness) -> Vec<(String, u8, Vec<u8>)> {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("keys.frec");
        let metadata = recording::RecordingMetadata {
            freminal_version: "test".to_string(),
            created_at: 0,
            term: "xterm-freminal".to_string(),
            initial_topology: recording::TopologySnapshot { windows: vec![] },
            scrollback_limit: 100,
        };
        let (handle, mut join) = recording::start_recording(&path, metadata, 64).expect("start");
        let echo_off = std::sync::atomic::AtomicBool::new(false);
        let ctx = RecordingContext {
            handle: &handle,
            window_id: 0,
            pane_id: 0,
            echo_off: &echo_off,
        };
        let (tx, _rx) = crossbeam_channel::unbounded();
        let mut input = KeyInput {
            events: &harness.events,
            identities: &harness.table,
            modes: harness.modes,
            binding_map: &harness.binding_map,
            input_tx: &tx,
            broadcast_targets: &[],
            recording_ctx: Some(&ctx),
            frame_modifiers: Modifiers::NONE,
            repeat_characters: harness.repeat_characters,
            platform: HostPlatform::Other,
            option_policy: MacosOptionAsAlt::None,
            bound_keys: Vec::new(),
        };
        for i in 0..harness.events.len() {
            let _ = input.handle(i);
        }
        drop(input);
        drop(handle);
        join.join();
        recording::parse_recording(&path)
            .expect("parse")
            .events
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::KeyboardInput {
                    key_name,
                    modifiers,
                    encoded,
                    ..
                } => Some((key_name, modifiers, encoded)),
                _ => None,
            })
            .collect()
    }

    /// A press of the left Shift key.
    fn shift_press() -> (Vec<Event>, Vec<KeyRecord>) {
        let mut record = record(
            KeyCode::ShiftLeft,
            "",
            None,
            SideModifiers {
                shift: ModifierSide::Left,
                ..SideModifiers::default()
            },
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        record.logical_key = WinitKey::Named(NamedKey::Shift);
        record.key_without_modifiers = WinitKey::Named(NamedKey::Shift);
        (
            vec![key_event(
                egui::Key::ShiftLeft,
                true,
                Modifiers {
                    shift: true,
                    ..Modifiers::NONE
                },
            )],
            vec![record],
        )
    }

    #[test]
    fn a_key_with_an_empty_encoding_is_still_recorded() {
        // A bare modifier press sends nothing without a kitty flag, and is
        // recorded all the same.
        let (events, records) = shift_press();
        let harness = Harness::new(events, records);
        assert_eq!(
            recorded(&harness),
            vec![(egui::Key::ShiftLeft.name().to_string(), 1, Vec::new())]
        );
    }

    #[test]
    fn a_sent_key_is_recorded_once_with_its_bytes() {
        let events = vec![
            key_event(egui::Key::A, true, Modifiers::NONE),
            Event::Text("a".into()),
        ];
        let harness = Harness::new(events, vec![a_record(SideModifiers::default(), 0, 1)]);
        assert_eq!(
            recorded(&harness),
            vec![(egui::Key::A.name().to_string(), 0, b"a".to_vec())]
        );
    }

    #[test]
    fn a_release_is_not_recorded() {
        let harness = press_then_release(ALT).flags(2 | 8);
        let keys = recorded(&harness);
        assert_eq!(keys.len(), 1, "only the press: {keys:?}");
    }

    #[test]
    fn a_repeat_dropped_by_decarm_is_not_recorded() {
        let mut harness = repeating_a();
        harness.repeat_characters = Decarm::NoRepeatKey;
        assert_eq!(recorded(&harness), Vec::<(String, u8, Vec<u8>)>::new());
    }
}
