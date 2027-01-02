// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The keyboard half of a pane's input pass: one [`KeyEvent`] per key record.
//!
//! A keystroke reaches egui as up to two events (`Event::Key` and
//! `Event::Text`, or a clipboard event for Ctrl+C and Ctrl+X; a lone Ctrl+V is
//! an `Event::Key` alone, as the windowing layer forwards it with its paste
//! shortcuts off: pasting is its own request, not part of the keystroke). The
//! window's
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
//! A record that produced no egui event at all (Hyper, Meta, a media key egui
//! has no name for) has no event to be read at. The caller hands it over at the
//! position in the frame's event list it was queued at
//! ([`KeyInput::handle_unemitted`]), and it takes the same steps from the record
//! alone, except that the binding map is not asked: there is no egui key to look
//! up. A press winit synthesised at a focus change is skipped, as egui-winit
//! skips it.
//!
//! An event with no record (production has none for keys, only tests and
//! fixtures do) takes the same steps through [`build_key_event_from_egui`].
//! Every other kind of event is left to the caller.
//!
//! Before any of that, the record of a key the program never saw pressed is
//! dropped: see [`HeldKeys`].
//!
//! A repeat is dropped while DECARM is not set, whatever key it is.
//!
//! Once a shortcut has handed the keyboard on ([`KeyInput::hand_on`]), the
//! rest of the frame's keys run no action, and only the release of a key the
//! program saw go down is still sent: see [`super::keyboard_handoff`].
//!
//! A pane whose child has ended (a held pane) has nobody to read a key. Every
//! key that would be sent to it, from any of the paths above, goes through
//! [`PaneLife::gate_input`] instead: the pane is marked to close, nothing is
//! sent to it, and nothing is broadcast. A held pane is never a broadcast
//! destination either: [`broadcast_targets`] leaves it out, so a key typed
//! in another pane neither reaches it nor closes it. The pane's modes are
//! those of [`encode_modes_for_pane`], which count its keyboard protocol as
//! legacy, so a release or a modifier press, which a plain terminal would not
//! send either, produces no bytes and does not close the pane.

use std::sync::Arc;

use arc_swap::ArcSwap;
use crossbeam_channel::Sender;
use egui::{Event, Modifiers};
use freminal_common::buffer_states::modes::decarm::Decarm;
use freminal_common::config::MacosOptionAsAlt;
use freminal_common::keybindings::{BindingKey, BindingMap, BindingModifiers, KeyAction, KeyCombo};
use freminal_common::send_or_log;
use freminal_terminal_emulator::input::{
    EncodeModes, FunctionalKey, KeyEvent, KeyEventType, KeyId, KeyModifiers,
};
use freminal_terminal_emulator::io::InputEvent;
use freminal_terminal_emulator::recording::{EventPayload, RecordingContext};
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_terminal_emulator::terminal_handler::InputReportingReset;
use freminal_windowing::{KeyOrigin, KeyRecord, KeyTransition, SideModifiers};
use winit::keyboard::{Key, KeyLocation, NamedKey, PhysicalKey};

use crate::gui::panes::{PaneId, PaneInputGate, PaneLife};
use crate::gui::tabs::Tab;

use super::alt_text::HostPlatform;
use super::held_keys::{HandedOnPress, HeldKeys, KeyAdmission};
use super::input::{egui_key_to_binding_key, egui_mods_to_binding_mods, payload_bytes};
use super::key_event_builder::{build_key_event, build_key_event_from_egui, build_pure_text_event};
use super::key_identity::{KeyIdentity, KeyIdentityTable};
use super::keyboard_handoff::{HandedOn, KeyReading};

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
    /// The pane is held (its child has ended) and the key would have been
    /// typed into it: nothing was sent or broadcast, and the pane is marked to
    /// close.
    ClosesHeldPane,
    /// The event produced no bytes: it was consumed with its record's first
    /// event, the repeat or release of a key the program never saw pressed, a
    /// dropped repeat, or a key the encoder has nothing to say about.
    Dropped,
}

/// What the keyboard path reads for one frame, and the held keys it carries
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
    /// The other running panes of the tab while broadcast input is on,
    /// otherwise empty (see [`broadcast_targets`]: a held pane is not a
    /// destination). Each one encodes the key under its own modes.
    pub(super) broadcast_targets: &'a [BroadcastTarget],
    pub(super) recording_ctx: Option<&'a RecordingContext<'a>>,
    /// egui's modifiers at the end of the frame.
    pub(super) frame_modifiers: Modifiers,
    /// DECARM: whether a key that is held repeats.
    pub(super) repeat_characters: Decarm,
    pub(super) platform: HostPlatform,
    pub(super) option_policy: MacosOptionAsAlt,
    /// The pane's life: a key meant for a held pane's ended child closes the
    /// pane instead of being sent.
    pub(super) pane_life: &'a mut PaneLife,
    /// The keys that are down whose press the program never saw.
    pub(super) held_keys: HeldKeys,
}

impl KeyInput<'_> {
    /// Route `events[index]`.
    pub(super) fn handle(&mut self, index: usize) -> KeyOutcome {
        let Some(event) = self.events.get(index) else {
            return KeyOutcome::NotKeyboard;
        };
        if self.held_keys.has_handed_on() {
            // A paste and an input method's event are keyboard input too,
            // though neither is a key.
            return match event {
                Event::Key { .. }
                | Event::Text(_)
                | Event::Copy
                | Event::Cut
                | Event::Paste(_)
                | Event::PasteImage(_)
                | Event::Ime(_) => self.handle_handed_on(index, event),
                _ => KeyOutcome::NotKeyboard,
            };
        }
        let keyboard = match event {
            Event::Key { .. } | Event::Text(_) | Event::Copy | Event::Cut => true,
            // A paste is never part of a keystroke: the windowing layer
            // injects it as an event of its own, which the caller handles.
            _ => false,
        };
        if !keyboard {
            return KeyOutcome::NotKeyboard;
        }
        match self.identities.record_index_at(index) {
            Some(record_index) => self.handle_recorded(index, record_index, event),
            None => self.handle_unrecorded(index, event),
        }
    }

    /// Forget the held keys: the release of a key held while the window lost
    /// focus goes to another window.
    pub(super) fn forget_held_keys(&mut self) {
        self.held_keys.forget_all();
    }

    /// The shortcut read at `events[index]` handed the keyboard on: see
    /// [`super::keyboard_handoff`] for what becomes of the rest of the frame.
    pub(super) fn hand_on(&mut self, index: usize) {
        let shortcut_key = self
            .identities
            .identity_at(index)
            .map(|identity| identity.record().physical_key);
        self.held_keys.hand_on(HandedOn::new(
            index,
            shortcut_key,
            KeyReading {
                platform: self.platform,
                option_policy: self.option_policy,
            },
        ));
    }

    /// The held keys still awaiting their release.
    pub(super) fn into_held_keys(self) -> HeldKeys {
        self.held_keys
    }

    /// A keyboard event after the keyboard was handed on. The release of a
    /// key the program saw go down is sent; a press is kept from the program
    /// and the binding map, and noted for its text.
    fn handle_handed_on(&mut self, index: usize, event: &Event) -> KeyOutcome {
        let identities = self.identities;
        let Some(record_index) = identities.record_index_at(index) else {
            if let Some(handed_on) = self.held_keys.handed_on_mut() {
                handed_on.note_unrecorded(index, event);
            }
            return KeyOutcome::Dropped;
        };
        if identities.events_of_record(record_index).next() != Some(index) {
            return KeyOutcome::Dropped;
        }
        let Some(identity) = identities.identity_at(index) else {
            return KeyOutcome::Dropped;
        };
        let record = identity.record();
        let sides = identities.sides_at(index);
        if record.transition == KeyTransition::Release {
            return match self.held_keys.admit(record) {
                KeyAdmission::Admitted => {
                    self.encode_and_send(record, sides, KeyName::Event(event))
                }
                KeyAdmission::Dropped => KeyOutcome::Dropped,
            };
        }
        let events = self.events;
        let own = || {
            identities
                .events_of_record(record_index)
                .filter_map(|i| events.get(i))
        };
        let bound = own().find_map(|event| self.bound_action(event, Some(record)));
        let text = own().find_map(|event| match event {
            Event::Text(text) => Some(text.as_str()),
            _ => None,
        });
        if self.held_keys.withhold_handed_on(record, None) == HandedOnPress::Noted
            && let Some(handed_on) = self.held_keys.handed_on_mut()
        {
            handed_on.note_press(index, record, sides, bound, text);
        }
        KeyOutcome::Dropped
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
        if self.held_keys.admit(record) == KeyAdmission::Dropped {
            return KeyOutcome::Dropped;
        }
        if record.transition == KeyTransition::Press {
            let bound = identities.events_of_record(record_index).find_map(|i| {
                self.events
                    .get(i)
                    .and_then(|e| self.bound_action(e, Some(record)))
            });
            if let Some(action) = bound {
                self.held_keys.bind(record.physical_key);
                return KeyOutcome::Bound(action);
            }
        }
        self.encode_and_send(record, identities.sides_at(index), KeyName::Event(event))
    }

    /// The records that produced no egui event and were queued just before
    /// `events[position]` (the end of the frame when `position` is the number
    /// of events), each sent in the order it arrived.
    ///
    /// [`KeyOutcome::Sent`] when any of them sent bytes, otherwise
    /// [`KeyOutcome::ClosesHeldPane`] when any of them was meant for a held
    /// pane's ended child, otherwise [`KeyOutcome::Dropped`].
    pub(super) fn handle_unemitted(&mut self, position: usize) -> KeyOutcome {
        let identities = self.identities;
        let mut outcome = KeyOutcome::Dropped;
        for record in identities.unemitted_at(position) {
            // After a handoff a press is only noted; a release goes on.
            if record.transition == KeyTransition::Press && self.held_keys.has_handed_on() {
                if self.held_keys.withhold_handed_on(record, None) == HandedOnPress::Noted
                    && let Some(handed_on) = self.held_keys.handed_on_mut()
                {
                    handed_on.note_eventless(record, position);
                }
                continue;
            }
            match self.handle_unemitted_record(record) {
                KeyOutcome::Sent => outcome = KeyOutcome::Sent,
                KeyOutcome::ClosesHeldPane if outcome == KeyOutcome::Dropped => {
                    outcome = KeyOutcome::ClosesHeldPane;
                }
                KeyOutcome::NotKeyboard
                | KeyOutcome::Bound(_)
                | KeyOutcome::ClosesHeldPane
                | KeyOutcome::Dropped => {}
            }
        }
        outcome
    }

    /// One record with no egui event, read from the record alone.
    fn handle_unemitted_record(&mut self, record: &KeyRecord) -> KeyOutcome {
        // winit generates a press at focus-in for each key already held, which
        // egui-winit ignores. A synthetic release is forwarded.
        if record.origin == KeyOrigin::FocusSynthesized && record.transition == KeyTransition::Press
        {
            return KeyOutcome::Dropped;
        }
        if self.held_keys.admit(record) == KeyAdmission::Dropped {
            return KeyOutcome::Dropped;
        }
        self.encode_and_send(record, record.sides, KeyName::Record(record))
    }

    /// Describe `record` as a key event under `sides`, falling back to its text
    /// when the key has no identity in the protocol, and send it.
    fn encode_and_send(
        &mut self,
        record: &KeyRecord,
        sides: SideModifiers,
        name: KeyName<'_>,
    ) -> KeyOutcome {
        build_key_event(record, sides, self.platform, self.option_policy)
            .or_else(|| build_pure_text_event(record))
            .map_or(KeyOutcome::Dropped, |key_event| {
                self.sender().send_named(&key_event, Some(name))
            })
    }

    /// An event with no record: bound, or described from egui's own data.
    fn handle_unrecorded(&mut self, index: usize, event: &Event) -> KeyOutcome {
        if let Some(action) = self.bound_action(event, None) {
            return KeyOutcome::Bound(action);
        }
        build_key_event_from_egui(event, self.identities.sides_at(index))
            .map_or(KeyOutcome::Dropped, |key_event| {
                self.send(&key_event, event)
            })
    }

    /// The action the binding map has for a key press, or for the copy or cut
    /// event egui-winit makes of a clipboard shortcut.
    ///
    /// A keypad key is never a binding. Most never get here, but one pressed
    /// as a text field closes does, and egui names it like its main-row twin.
    fn bound_action(&self, event: &Event, record: Option<&KeyRecord>) -> Option<KeyAction> {
        if record.is_some_and(|record| record.location == KeyLocation::Numpad) {
            return None;
        }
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
            Event::Copy => clipboard_combo(BindingKey::C, record, self.frame_modifiers)?,
            Event::Cut => clipboard_combo(BindingKey::X, record, self.frame_modifiers)?,
            _ => return None,
        };
        let action = self.binding_map.lookup(&combo)?;
        tracing::debug!("binding map: {combo:?} -> {action:?}");
        Some(action)
    }

    /// Encode `key_event` under the pane's modes and send the bytes.
    fn send(&mut self, key_event: &KeyEvent, source: &Event) -> KeyOutcome {
        self.sender().send(key_event, Some(source))
    }

    /// The sender for this pane's modes and targets.
    const fn sender(&mut self) -> KeySender<'_> {
        KeySender {
            modes: self.modes,
            input_tx: self.input_tx,
            broadcast_targets: self.broadcast_targets,
            recording_ctx: self.recording_ctx,
            repeat_characters: self.repeat_characters,
            pane_life: &mut *self.pane_life,
        }
    }
}

/// What names a key in the recording.
#[derive(Clone, Copy)]
enum KeyName<'a> {
    /// The egui event the key came from.
    Event(&'a Event),
    /// A key with no egui event: its record.
    Record(&'a KeyRecord),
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
    /// The other running panes of the tab while broadcast input is on,
    /// otherwise empty (see [`broadcast_targets`]: a held pane is not a
    /// destination). Each one encodes the key under its own modes.
    pub(super) broadcast_targets: &'a [BroadcastTarget],
    pub(super) recording_ctx: Option<&'a RecordingContext<'a>>,
    /// DECARM: whether a key that is held repeats.
    pub(super) repeat_characters: Decarm,
    /// The pane's life: a key meant for a held pane's ended child closes the
    /// pane instead of being sent or broadcast.
    pub(super) pane_life: &'a mut PaneLife,
}

/// The modes a pane's keys are encoded under, given its life.
///
/// A held pane's program has ended, so the input-reporting modes it left set
/// have no listener: its keyboard protocol counts as legacy (kitty flags 0,
/// modifyOtherKeys 0, `?7727` off), as its mouse tracking counts as off. The
/// set is [`InputReportingReset`]'s, so this gate and the reset a finished
/// command triggers cannot disagree about it. Key releases and modifier-only
/// presses then produce no bytes, so they cannot close the pane before a
/// shortcut such as Ctrl+Shift+C completes; only a key that would be typed in
/// a plain terminal does.
#[must_use]
pub(super) const fn encode_modes_for_pane(snap: &TerminalSnapshot, life: PaneLife) -> EncodeModes {
    let modes = EncodeModes::from_snapshot(snap);
    if life.accepts_reports() {
        modes
    } else {
        InputReportingReset::neutralise_encode_modes(modes)
    }
}

/// Whether `key` is a modifier key (Shift, Control, Alt and the like) or a lock
/// key (Caps Lock, Scroll Lock, Num Lock).
///
/// Lock keys count with the modifiers because they change state rather than
/// type: pressing one produces no text for the program, as kitty also treats
/// them.
pub(super) const fn is_modifier_or_lock_key(key: &KeyId) -> bool {
    matches!(
        key,
        KeyId::Functional(
            FunctionalKey::Modifier(_)
                | FunctionalKey::CapsLock
                | FunctionalKey::ScrollLock
                | FunctionalKey::NumLock
        )
    )
}

/// The input event that carries `bytes`, the encoding of `key_event`.
///
/// A press or repeat of a key that is not a modifier is typing. A release, and
/// anything a modifier or lock key does on its own, is only a report to the program
/// (the kitty keyboard protocol asks for them), so it must not count as
/// typing: releasing Shift after scrolling back with Shift+PageUp would
/// otherwise return the view to the live bottom.
fn key_input_event(key_event: &KeyEvent, bytes: Vec<u8>) -> InputEvent {
    if is_modifier_or_lock_key(&key_event.key) || key_event.event == KeyEventType::Release {
        InputEvent::KeyReport(bytes)
    } else {
        InputEvent::Key(bytes)
    }
}

impl KeySender<'_> {
    /// Encode `key_event` under the pane's modes and send the bytes.
    ///
    /// `source` is the egui event the key came from, which names it in the
    /// recording. A key with no egui event (a raw key) is not recorded.
    pub(super) fn send(&mut self, key_event: &KeyEvent, source: Option<&Event>) -> KeyOutcome {
        self.send_named(key_event, source.map(KeyName::Event))
    }

    /// [`Self::send`], naming the key in the recording from `name`.
    fn send_named(&mut self, key_event: &KeyEvent, name: Option<KeyName<'_>>) -> KeyOutcome {
        let outcome = self.send_to_pane(key_event, name);
        // A key that closes a held pane is the user's answer to its ended
        // program, not input for the other panes of the tab.
        if outcome == KeyOutcome::ClosesHeldPane {
            return outcome;
        }
        // Every target decides for itself: its DECARM, its modes and its
        // encoding. A key this pane drops (a repeat under DECARM reset, a
        // release under no kitty flag 2) can still be sent to a target
        // whose modes ask for it.
        for target in self.broadcast_targets {
            target.send_key(key_event);
        }
        outcome
    }

    /// Encode `key_event` under this pane's modes, record it and send it to
    /// this pane's PTY, unless the pane is held: then it is marked to close.
    fn send_to_pane(&mut self, key_event: &KeyEvent, name: Option<KeyName<'_>>) -> KeyOutcome {
        if key_event.event == KeyEventType::Repeat && self.repeat_characters != Decarm::RepeatKey {
            return KeyOutcome::Dropped;
        }
        let bytes = payload_bytes(key_event.encode(&self.modes));
        // A press or repeat is recorded whatever its encoding is, even an
        // empty one (a modifier key under no kitty flag): the recording says
        // what was typed. A release never was.
        if let (Some(ctx), Some(name)) = (self.recording_ctx, name)
            && key_event.event != KeyEventType::Release
        {
            record_key_input(ctx, name, key_event.mods, bytes.clone());
        }
        if bytes.is_empty() {
            return KeyOutcome::Dropped;
        }
        // The recording above logs the user's gesture, which for a held pane
        // closed it, not what reached the program.
        if self.pane_life.gate_input() == PaneInputGate::CloseHeldPane {
            return KeyOutcome::ClosesHeldPane;
        }
        send_or_log!(
            self.input_tx,
            key_input_event(key_event, bytes),
            "Failed to send key input to PTY consumer"
        );
        KeyOutcome::Sent
    }
}

/// A pane that receives the keys typed into another pane while broadcast
/// input is on.
///
/// A key is encoded once per destination, under the modes the destination's
/// own snapshot publishes: cursor-key mode, kitty keyboard flags, S8C1T and
/// the rest all differ from pane to pane, so the bytes one pane's modes
/// produce are not the bytes another pane's application expects. The snapshot
/// is read through its [`ArcSwap`], so a target costs one lock-free load per
/// key.
#[derive(Clone)]
pub struct BroadcastTarget {
    /// The target pane's PTY input channel.
    pub input_tx: Sender<InputEvent>,
    /// The target pane's published terminal snapshot.
    pub snapshot: Arc<ArcSwap<TerminalSnapshot>>,
}

impl BroadcastTarget {
    /// Encode `key_event` under this target's modes and send the bytes.
    ///
    /// A repeat is dropped while this target's DECARM is reset, and an event
    /// that encodes to nothing under this target's modes sends nothing. A
    /// failed send is logged and never aborts the fan-out to the remaining
    /// targets.
    pub(super) fn send_key(&self, key_event: &KeyEvent) {
        let snapshot = self.snapshot.load();
        if key_event.event == KeyEventType::Repeat && snapshot.repeat_keys != Decarm::RepeatKey {
            return;
        }
        let bytes = payload_bytes(key_event.encode(&EncodeModes::from_snapshot(&snapshot)));
        if bytes.is_empty() {
            return;
        }
        send_or_log!(
            self.input_tx,
            key_input_event(key_event, bytes),
            "Failed to broadcast key input to a pane"
        );
    }

    /// A target whose snapshot is `snapshot`, with the receiving end of its
    /// input channel.
    #[cfg(test)]
    pub(super) fn with_snapshot(
        snapshot: TerminalSnapshot,
    ) -> (Self, crossbeam_channel::Receiver<InputEvent>) {
        let (input_tx, rx) = crossbeam_channel::unbounded();
        let target = Self {
            input_tx,
            snapshot: Arc::new(ArcSwap::from_pointee(snapshot)),
        };
        (target, rx)
    }
}

/// The broadcast destinations of `tab`: the `(pane id, target)` of every leaf
/// pane that takes broadcast input, in tree order.
///
/// Empty when the tab has broadcast input off (the common case). A pane whose
/// child has ended ([`PaneLife::takes_broadcast_input`]) is left out: it
/// receives nothing and stays open, and only input aimed at it closes it. The
/// pane the key is typed in is still in the list while it runs; the caller
/// skips its own entry.
#[must_use]
pub fn broadcast_targets(tab: &Tab) -> Vec<(PaneId, BroadcastTarget)> {
    if !tab.broadcast_input {
        return Vec::new();
    }
    tab.pane_tree
        .iter_panes()
        .map(|panes| {
            panes
                .into_iter()
                .filter(|pane| pane.life.takes_broadcast_input())
                .map(|pane| {
                    (
                        pane.id,
                        BroadcastTarget {
                            input_tx: pane.input_tx.clone(),
                            snapshot: Arc::clone(&pane.arc_swap),
                        },
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The combo behind a copy or cut event, which names no key. egui-winit makes
/// one of Ctrl+`letter`, and on Windows also of Ctrl+Insert (copy) and
/// Shift+Delete (cut) with anything else held, so the record says which was
/// pressed.
///
/// `None` for the keyboard's own Copy and Cut keys: no shortcut names them.
const fn clipboard_combo(
    letter: BindingKey,
    record: Option<&KeyRecord>,
    held: Modifiers,
) -> Option<KeyCombo> {
    if let Some(record) = record {
        let key = match record.logical_key {
            Key::Named(NamedKey::Copy | NamedKey::Cut) => return None,
            Key::Named(NamedKey::Insert) => Some(BindingKey::Insert),
            Key::Named(NamedKey::Delete) => Some(BindingKey::Delete),
            _ => None,
        };
        if let Some(key) = key {
            return Some(KeyCombo::new(
                key,
                BindingModifiers {
                    ctrl: record.sides.control.is_held(),
                    shift: record.sides.shift.is_held(),
                    alt: record.sides.alt.is_held(),
                },
            ));
        }
    }
    Some(KeyCombo::new(
        letter,
        BindingModifiers {
            ctrl: true,
            shift: held.shift,
            alt: false,
        },
    ))
}

impl KeyIdentity {
    /// The shortcut behind the copy or cut event this key made, by the rule
    /// the terminal looks it up with.
    pub(in crate::gui) const fn clipboard_combo(
        &self,
        letter: BindingKey,
        held: Modifiers,
    ) -> Option<KeyCombo> {
        clipboard_combo(letter, Some(self.record()), held)
    }
}

/// Emit the keyboard-input recording event for `encoded`, named after what the
/// key came from. `held` are the modifiers of the key event, which name the
/// clipboard events whose egui event carries none.
fn record_key_input(
    ctx: &RecordingContext<'_>,
    name: KeyName<'_>,
    held: KeyModifiers,
    encoded: Vec<u8>,
) {
    let (key_name, modifiers) = match name {
        KeyName::Event(source) => event_key_name(source, held),
        KeyName::Record(record) => record_key_name(record),
    };
    ctx.emit_input(EventPayload::KeyboardInput {
        window_id: ctx.window_id,
        pane_id: ctx.pane_id,
        key_name,
        modifiers,
        encoded,
    });
}

/// The recorded name and modifier bits of the egui event a key came from.
///
/// A copy or cut event carries no modifiers of its own: it is the clipboard
/// event egui-winit makes of a clipboard shortcut, so the bits are the
/// ones held with the key, not an assumed Ctrl.
fn event_key_name(source: &Event, held: KeyModifiers) -> (String, u8) {
    match source {
        Event::Text(text) => (text.clone(), 0),
        Event::Key { key, modifiers, .. } => (
            key.name().to_string(),
            modifiers_to_recording_u8(*modifiers),
        ),
        Event::Copy => (
            clipboard_key_name(held, 'C'),
            key_modifiers_to_recording_u8(held),
        ),
        Event::Cut => (
            clipboard_key_name(held, 'X'),
            key_modifiers_to_recording_u8(held),
        ),
        _ => (String::new(), 0),
    }
}

/// The recorded name and modifier bits of a key with no egui event: the
/// layout's name for it, else its physical position, and the modifiers its
/// record says were held.
fn record_key_name(record: &KeyRecord) -> (String, u8) {
    let name = match (&record.logical_key, record.physical_key) {
        (Key::Named(named), _) => format!("{named:?}"),
        (Key::Character(text), _) => text.to_string(),
        (_, PhysicalKey::Code(code)) => format!("{code:?}"),
        (_, PhysicalKey::Unidentified(_)) => String::new(),
    };
    (name, sides_to_recording_u8(record.sides))
}

/// Encode per-side modifier state as a packed `u8` for FREC v2 recording, in
/// the bit layout of [`modifiers_to_recording_u8`].
const fn sides_to_recording_u8(sides: SideModifiers) -> u8 {
    let mut bits = 0u8;
    if sides.shift.is_held() {
        bits |= 1;
    }
    if sides.control.is_held() {
        bits |= 2;
    }
    if sides.alt.is_held() {
        bits |= 4;
    }
    if sides.super_key.is_held() {
        bits |= 8;
    }
    bits
}

/// The recorded name of the clipboard shortcut of `letter` with `held` modifiers:
/// `Ctrl+Shift+C`, `Super+C`. The modifiers come in a fixed order.
fn clipboard_key_name(held: KeyModifiers, letter: char) -> String {
    let mut name = String::new();
    for (is_held, label) in [
        (held.ctrl, "Ctrl+"),
        (held.alt, "Alt+"),
        (held.shift, "Shift+"),
        (held.super_key, "Super+"),
    ] {
        if is_held {
            name.push_str(label);
        }
    }
    name.push(letter);
    name
}

/// Encode the modifiers of a key event as a packed `u8` for FREC v2 recording,
/// in the bit layout of [`modifiers_to_recording_u8`].
const fn key_modifiers_to_recording_u8(held: KeyModifiers) -> u8 {
    let mut bits = 0u8;
    if held.shift {
        bits |= 1;
    }
    if held.ctrl {
        bits |= 2;
    }
    if held.alt {
        bits |= 4;
    }
    if held.super_key {
        bits |= 8;
    }
    bits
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
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decckm::Decckm, s8c1t::S8c1t,
    };
    use freminal_terminal_emulator::recording;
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
        hyper: ModifierSide::None,
        meta: ModifierSide::None,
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
        held_keys: HeldKeys,
        life: PaneLife,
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
                held_keys: HeldKeys::default(),
                life: PaneLife::Running,
            }
        }

        fn flags(mut self, flags: u32) -> Self {
            self.modes.kitty_keyboard_flags = flags;
            self
        }

        /// The pane is held, its ended program having left `flags` set: the
        /// modes are the ones a held pane is encoded under.
        fn held_after(mut self, flags: u32) -> Self {
            let mut snap = TerminalSnapshot::empty();
            snap.kitty_keyboard_flags = flags;
            self.modes = encode_modes_for_pane(&snap, PaneLife::Held);
            self.life = PaneLife::Held;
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
            let mut life = self.life;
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
                pane_life: &mut life,
                held_keys: std::mem::take(&mut self.held_keys),
            };
            let outcomes = run_frame(&mut input, self.events.len());
            self.held_keys = input.into_held_keys();
            self.life = life;
            let sent = rx
                .try_iter()
                .filter_map(|event| match event {
                    InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
                    _ => None,
                })
                .collect();
            (outcomes, sent)
        }
    }

    /// One frame of `event_count` events as the pane's input loop drives it:
    /// the records with no event are read before the event they were queued
    /// at, and the ones queued after the last event at the end. The outcome of
    /// every event, in order.
    fn run_frame(input: &mut KeyInput<'_>, event_count: usize) -> Vec<KeyOutcome> {
        let mut outcomes = Vec::new();
        for index in 0..event_count {
            let _ = input.handle_unemitted(index);
            outcomes.push(input.handle(index));
        }
        let _ = input.handle_unemitted(event_count);
        outcomes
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

    /// The bindings of a config file with `text` in it, built as the app
    /// builds them.
    fn configured(text: &str) -> BindingMap {
        freminal_common::config::Config::from_toml_str(text)
            .expect("config loads")
            .build_binding_map()
            .expect("binding map")
    }

    fn ctrl_shift_sides() -> SideModifiers {
        SideModifiers {
            control: ModifierSide::Left,
            shift: ModifierSide::Left,
            ..SideModifiers::default()
        }
    }

    const CTRL_SHIFT: Modifiers = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::NONE
    };

    #[test]
    fn a_moved_shortcut_gives_its_default_back_to_the_program() {
        let map = configured("[keybindings]\nnew_tab = \"Ctrl+Alt+F12\"\n");

        let t = record(
            KeyCode::KeyT,
            "t",
            None,
            ctrl_shift_sides(),
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        let mut harness = Harness::new(vec![key_event(egui::Key::T, true, CTRL_SHIFT)], vec![t])
            .bound(map.clone());
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Sent]);
        // The legacy form of a Ctrl+Shift letter.
        assert_eq!(sent, vec![b"\x1b[116;6u".to_vec()]);

        let ctrl_alt = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        };
        let mut harness =
            Harness::new(vec![key_event(egui::Key::F12, true, ctrl_alt)], vec![]).bound(map);
        assert_eq!(harness.run().0, vec![KeyOutcome::Bound(KeyAction::NewTab)]);
    }

    /// Ctrl+Shift+C reaches the path as a key event, and a copy event with
    /// Shift held takes its own way to the binding map.
    #[test]
    fn a_moved_copy_shortcut_lets_ctrl_shift_c_reach_the_program() {
        let map = configured("[keybindings]\ncopy = \"Ctrl+Alt+F12\"\n");
        let as_key = (
            key_event(egui::Key::C, true, CTRL_SHIFT),
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        let as_copy = (
            Event::Copy,
            EmittedEvents {
                clipboard: Some((ClipboardEvent::Copy, index(0))),
                ..EmittedEvents::default()
            },
        );
        // With no kitty flags, and with "disambiguate escape codes".
        for flags in [0, 1] {
            for (event, emitted) in [as_key.clone(), as_copy.clone()] {
                let c = record(KeyCode::KeyC, "c", None, ctrl_shift_sides(), emitted);
                let mut harness = Harness::new(vec![event.clone()], vec![c])
                    .flags(flags)
                    .bound(map.clone());
                harness.frame_modifiers = CTRL_SHIFT;
                let (outcomes, sent) = harness.run();
                assert_eq!(outcomes, vec![KeyOutcome::Sent], "flags {flags} {event:?}");
                assert_eq!(
                    sent,
                    vec![b"\x1b[99;6u".to_vec()],
                    "flags {flags} {event:?}"
                );
            }
        }
    }

    /// A copy or cut event at the only event of a record for `key`, the named
    /// key or the letter pressed with `sides`.
    fn clipboard_press(
        clipboard: ClipboardEvent,
        key: WinitKey,
        sides: SideModifiers,
        map: BindingMap,
    ) -> (Vec<KeyOutcome>, Vec<Vec<u8>>) {
        let (event, code) = match clipboard {
            ClipboardEvent::Copy => (Event::Copy, KeyCode::KeyC),
            _ => (Event::Cut, KeyCode::KeyX),
        };
        let code = match key {
            WinitKey::Named(NamedKey::Insert) => KeyCode::Insert,
            WinitKey::Named(NamedKey::Delete) => KeyCode::Delete,
            _ => code,
        };
        let emitted = EmittedEvents {
            clipboard: Some((clipboard, index(0))),
            ..EmittedEvents::default()
        };
        let mut pressed = record(code, "x", None, sides, emitted);
        pressed.logical_key = key.clone();
        pressed.key_without_modifiers = key;
        let mut harness = Harness::new(vec![event], vec![pressed]).bound(map);
        harness.frame_modifiers = Modifiers {
            ctrl: sides.control.is_held(),
            shift: sides.shift.is_held(),
            ..Modifiers::NONE
        };
        harness.run()
    }

    fn letter(c: &str) -> WinitKey {
        WinitKey::Character(SmolStr::new(c))
    }

    fn ctrl_only() -> SideModifiers {
        SideModifiers {
            control: ModifierSide::Left,
            ..SideModifiers::default()
        }
    }

    fn shift_only() -> SideModifiers {
        SideModifiers {
            shift: ModifierSide::Left,
            ..SideModifiers::default()
        }
    }

    /// macOS Cmd+Shift+V, as it arrives once the windowing layer hands it on.
    fn cmd_shift_v(map: BindingMap) -> (Vec<KeyOutcome>, Vec<Vec<u8>>) {
        let held = Modifiers {
            mac_cmd: true,
            command: true,
            shift: true,
            ..Modifiers::NONE
        };
        let sides = SideModifiers {
            super_key: ModifierSide::Left,
            shift: ModifierSide::Left,
            ..SideModifiers::default()
        };
        let emitted = EmittedEvents {
            key: Some(index(0)),
            ..EmittedEvents::default()
        };
        let pressed = record(KeyCode::KeyV, "v", None, sides, emitted);
        let mut harness = Harness::new(vec![key_event(egui::Key::V, true, held)], vec![pressed])
            .flags(1)
            .bound(map);
        harness.frame_modifiers = held;
        harness.run()
    }

    #[test]
    fn cmd_shift_v_is_the_default_paste_binding() {
        let (outcomes, sent) = cmd_shift_v(BindingMap::default());
        assert_eq!(outcomes, vec![KeyOutcome::Bound(KeyAction::Paste)]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn cmd_shift_v_reaches_the_program_once_paste_has_moved() {
        let (outcomes, sent) = cmd_shift_v(configured("[keybindings]\npaste = \"Ctrl+Alt+F12\"\n"));
        assert_eq!(outcomes, vec![KeyOutcome::Sent]);
        // Kitty's encoding of Super+Shift+V.
        assert_eq!(sent, vec![b"\x1b[118;10u".to_vec()]);
    }

    /// Cmd+V and Shift+Insert, handed on as key events.
    #[test]
    fn an_action_on_a_paste_key_runs_when_the_key_is_handed_on() {
        let map = configured("[keybindings]\nnew_tab = \"Ctrl+V\"\nclose_tab = \"Shift+Insert\"\n");
        let cmd = Modifiers {
            mac_cmd: true,
            command: true,
            ..Modifiers::NONE
        };
        for (event, action) in [
            (key_event(egui::Key::V, true, cmd), KeyAction::NewTab),
            (
                key_event(egui::Key::Insert, true, Modifiers::SHIFT),
                KeyAction::CloseTab,
            ),
        ] {
            let mut harness = Harness::new(vec![event], vec![]).bound(map.clone());
            let (outcomes, sent) = harness.run();
            assert_eq!(outcomes, vec![KeyOutcome::Bound(action)]);
            assert_eq!(sent, Vec::<Vec<u8>>::new());
        }
    }

    #[test]
    fn a_bound_ctrl_x_is_the_action_and_sends_nothing() {
        let map = configured("[keybindings]\nnew_tab = \"Ctrl+X\"\n");
        let (outcomes, sent) = clipboard_press(ClipboardEvent::Cut, letter("x"), ctrl_only(), map);
        assert_eq!(outcomes, vec![KeyOutcome::Bound(KeyAction::NewTab)]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn an_unbound_ctrl_x_is_sent_as_before() {
        let (outcomes, sent) = clipboard_press(
            ClipboardEvent::Cut,
            letter("x"),
            ctrl_only(),
            BindingMap::default(),
        );
        assert_eq!(outcomes, vec![KeyOutcome::Sent]);
        assert_eq!(sent, vec![b"\x18".to_vec()]);
    }

    /// Windows makes a cut event of Shift+Delete, whatever else is held.
    #[test]
    fn a_cut_of_ctrl_shift_delete_runs_its_default_action() {
        let (outcomes, sent) = clipboard_press(
            ClipboardEvent::Cut,
            WinitKey::Named(NamedKey::Delete),
            ctrl_shift_sides(),
            BindingMap::default(),
        );
        assert_eq!(outcomes, vec![KeyOutcome::Bound(KeyAction::ResetTerminal)]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    /// Windows makes a copy event of Ctrl+Insert.
    #[test]
    fn a_copy_of_ctrl_insert_is_looked_up_as_ctrl_insert() {
        let map = configured("[keybindings]\nnew_tab = \"Ctrl+Insert\"\nclose_tab = \"Ctrl+C\"\n");
        let (outcomes, sent) = clipboard_press(
            ClipboardEvent::Copy,
            WinitKey::Named(NamedKey::Insert),
            ctrl_only(),
            map,
        );
        assert_eq!(outcomes, vec![KeyOutcome::Bound(KeyAction::NewTab)]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    /// No shortcut names the keyboard's Copy and Cut keys, so they run none,
    /// and they send what they send with nothing bound.
    #[test]
    fn the_copy_and_cut_keys_run_no_ctrl_c_or_ctrl_x_shortcut() {
        let map = configured("[keybindings]\nnew_tab = \"Ctrl+C\"\nclose_tab = \"Ctrl+X\"\n");
        for (clipboard, key) in [
            (ClipboardEvent::Copy, NamedKey::Copy),
            (ClipboardEvent::Cut, NamedKey::Cut),
        ] {
            let press = |map: BindingMap| {
                clipboard_press(
                    clipboard,
                    WinitKey::Named(key),
                    SideModifiers::default(),
                    map,
                )
            };
            let bound = press(map.clone());
            assert!(
                !bound.0.iter().any(|o| matches!(o, KeyOutcome::Bound(_))),
                "{key:?} {bound:?}"
            );
            assert_eq!(bound, press(BindingMap::empty()), "{key:?}");
        }
    }

    #[test]
    fn an_unbound_shift_delete_is_sent_as_the_key_it_is() {
        let (outcomes, sent) = clipboard_press(
            ClipboardEvent::Cut,
            WinitKey::Named(NamedKey::Delete),
            shift_only(),
            BindingMap::default(),
        );
        assert_eq!(outcomes, vec![KeyOutcome::Sent]);
        assert_eq!(sent, vec![b"\x1b[3;2~".to_vec()]);
    }

    #[test]
    fn a_default_listed_beside_another_key_is_kept() {
        let ctrl_alt = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        };
        let both = configured("[keybindings]\nnew_tab = [\"Ctrl+Shift+T\", \"Ctrl+Alt+F12\"]\n");
        let second = configured("[keybindings]\nnew_tab = [\"Ctrl+Alt+F12\"]\n");
        let bound = KeyOutcome::Bound(KeyAction::NewTab);

        for (map, default_outcome) in [(both, bound), (second, KeyOutcome::Sent)] {
            for (key, modifiers, outcome) in [
                (egui::Key::T, CTRL_SHIFT, default_outcome),
                (egui::Key::F12, ctrl_alt, bound),
            ] {
                let mut harness =
                    Harness::new(vec![key_event(key, true, modifiers)], vec![]).bound(map.clone());
                assert_eq!(harness.run().0, vec![outcome], "{key:?}");
            }
        }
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

    #[test]
    fn a_copy_or_cut_with_no_record_sends_nothing() {
        // Production copy and cut events always have a record; with none there is
        // no key to report, so nothing reaches the PTY.
        for event in [Event::Copy, Event::Cut] {
            let mut harness = Harness::new(vec![event.clone()], vec![]);
            let (outcomes, sent) = harness.run();
            assert_eq!(outcomes, vec![KeyOutcome::Dropped], "{event:?}");
            assert_eq!(sent, Vec::<Vec<u8>>::new(), "{event:?}");
        }
    }

    const CTRL: Modifiers = Modifiers {
        ctrl: true,
        command: true,
        ..Modifiers::NONE
    };

    fn ctrl_sides() -> SideModifiers {
        SideModifiers {
            control: ModifierSide::Left,
            ..SideModifiers::default()
        }
    }

    /// A lone Ctrl+V as the windowing layer delivers it to a terminal: the key
    /// alone, forwarded with its paste shortcuts off.
    fn lone_ctrl_v() -> Harness {
        let r = record(
            KeyCode::KeyV,
            "v",
            None,
            ctrl_sides(),
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        Harness::new(vec![key_event(egui::Key::V, true, CTRL)], vec![r])
    }

    fn ctrl_v() -> KeyCombo {
        KeyCombo::new(
            BindingKey::V,
            BindingModifiers {
                ctrl: true,
                ..BindingModifiers::NONE
            },
        )
    }

    #[test]
    fn a_lone_ctrl_v_sends_the_key_once() {
        for (flags, expected) in [
            (0, &b"\x16"[..]),
            (1, &b"\x1b[118;5u"[..]),
            (8, &b"\x1b[118;5u"[..]),
        ] {
            let mut harness = lone_ctrl_v().flags(flags);
            let (outcomes, sent) = harness.run();
            assert_eq!(outcomes, vec![KeyOutcome::Sent], "flags {flags}");
            assert_eq!(sent, vec![expected.to_vec()], "flags {flags}");
        }
    }

    #[test]
    fn a_ctrl_v_record_bound_to_paste_is_bound() {
        let mut harness = lone_ctrl_v().bound(bind(ctrl_v(), KeyAction::Paste));
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Bound(KeyAction::Paste)]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(
            harness.held_keys.bound_keys(),
            vec![PhysicalKey::Code(KeyCode::KeyV)],
            "the key is remembered so its release is not forwarded"
        );
    }

    #[test]
    fn the_release_of_a_ctrl_v_bound_to_paste_is_not_forwarded() {
        let press = record(
            KeyCode::KeyV,
            "v",
            None,
            ctrl_sides(),
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        let mut release = record(
            KeyCode::KeyV,
            "v",
            None,
            ctrl_sides(),
            EmittedEvents {
                key: Some(index(1)),
                ..EmittedEvents::default()
            },
        );
        release.transition = KeyTransition::Release;
        let mut harness = Harness::new(
            vec![
                key_event(egui::Key::V, true, CTRL),
                key_event(egui::Key::V, false, CTRL),
            ],
            vec![press, release],
        )
        .bound(bind(ctrl_v(), KeyAction::Paste));
        let (outcomes, sent) = harness.run();
        assert_eq!(
            outcomes,
            vec![KeyOutcome::Bound(KeyAction::Paste), KeyOutcome::Dropped]
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(harness.held_keys, HeldKeys::default());
    }

    #[test]
    fn a_paste_whose_record_has_no_key_is_left_to_the_caller() {
        // A record that claims only a paste, with no key behind it.
        let r = record(
            KeyCode::KeyV,
            "v",
            None,
            ctrl_sides(),
            EmittedEvents {
                clipboard: Some((ClipboardEvent::Paste, index(0))),
                ..EmittedEvents::default()
            },
        );
        let mut harness = Harness::new(vec![Event::Paste("clip".into())], vec![r]);
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::NotKeyboard]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_paste_with_no_record_is_left_to_the_caller() {
        let mut harness = Harness::new(vec![Event::Paste("clip".into())], vec![]);
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::NotKeyboard]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn ctrl_shift_v_arrives_as_a_key_bound_to_paste() {
        let r = record(
            KeyCode::KeyV,
            "v",
            Some("V"),
            SideModifiers {
                shift: ModifierSide::Left,
                ..ctrl_sides()
            },
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        let mods = Modifiers {
            shift: true,
            ..CTRL
        };
        let mut harness = Harness::new(vec![key_event(egui::Key::V, true, mods)], vec![r])
            .bound(BindingMap::default());
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Bound(KeyAction::Paste)]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn ctrl_shift_alt_v_arrives_as_a_key_bound_to_paste_unsafe() {
        let r = record(
            KeyCode::KeyV,
            "v",
            Some("V"),
            SideModifiers {
                shift: ModifierSide::Left,
                alt: ModifierSide::Left,
                ..ctrl_sides()
            },
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        let mods = Modifiers {
            shift: true,
            alt: true,
            ..CTRL
        };
        let mut harness = Harness::new(vec![key_event(egui::Key::V, true, mods)], vec![r])
            .bound(BindingMap::default());
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Bound(KeyAction::PasteUnsafe)]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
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
            harness.held_keys.bound_keys(),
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
        assert_eq!(
            harness.held_keys.bound_keys(),
            [PhysicalKey::Code(KeyCode::KeyA)]
        );
        // The same key pressed again (a repeat) is not remembered twice.
        let _ = harness.run();
        assert_eq!(
            harness.held_keys.bound_keys(),
            [PhysicalKey::Code(KeyCode::KeyA)]
        );
    }

    #[test]
    fn forgetting_the_bound_keys_lets_a_release_through() {
        let mut harness = press_then_release(ALT)
            .flags(2 | 8)
            .bound(bind(alt_a(), KeyAction::NextTab));
        harness.held_keys = HeldKeys::with_bound(vec![PhysicalKey::Code(KeyCode::KeyA)]);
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
            pane_life: &mut PaneLife::Running,
            held_keys: std::mem::take(&mut harness.held_keys),
        };
        input.forget_held_keys();
        assert_eq!(input.into_held_keys(), HeldKeys::default());
    }

    #[test]
    fn a_withheld_key_with_no_event_is_not_sent_repeating_or_released() {
        let hyper = |transition, repeat| {
            let mut hyper = hyper_press(0);
            hyper.transition = transition;
            hyper.repeat = repeat;
            hyper
        };
        let records = vec![
            hyper(KeyTransition::Press, KeyRepeat::Repeat),
            hyper(KeyTransition::Release, KeyRepeat::First),
        ];
        // All keys as escape codes, with event types: both would be sent.
        let mut sent_normally = Harness::new(Vec::new(), records.clone()).flags(2 | 8);
        assert_eq!(sent_normally.run().1.len(), 2, "setup");

        let mut harness = Harness::new(Vec::new(), records).flags(2 | 8);
        harness
            .held_keys
            .withhold(&hyper(KeyTransition::Press, KeyRepeat::First));
        assert_eq!(harness.run().1, Vec::<Vec<u8>>::new());
        assert_eq!(harness.held_keys, HeldKeys::default());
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
        let (target, other_rx) = BroadcastTarget::with_snapshot(TerminalSnapshot::empty());
        let targets = [target];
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
            pane_life: &mut PaneLife::Running,
            held_keys: HeldKeys::default(),
        };
        let _ = input.handle(0);
        let _ = input.handle(1);
        let received: Vec<_> = other_rx.try_iter().collect();
        assert_eq!(received.len(), 1, "one keystroke, one broadcast");
        assert!(matches!(&received[0], InputEvent::Key(bytes) if bytes == b"a"));
    }

    /// A tab of three panes, each with its input receiver and the life given
    /// in `lives`, in tree order. Broadcast is off.
    fn tab_of_panes(
        lives: [PaneLife; 3],
    ) -> (Tab, Vec<(PaneId, crossbeam_channel::Receiver<InputEvent>)>) {
        use crate::gui::panes::{PaneIdGenerator, SplitDirection};
        use crate::gui::tabs::TabId;
        use crate::gui::test_support::{pane_with_input_rx, tab_with_input_rx};

        let mut ids = PaneIdGenerator::new(0);
        let first_id = ids.next_id();
        let (mut tab, first_rx) = tab_with_input_rx(TabId::first(), first_id);
        let mut panes = vec![(first_id, first_rx)];
        for _ in 1..3 {
            let id = ids.next_id();
            let (pane, rx) = pane_with_input_rx(id, TerminalSnapshot::empty());
            if let Err(e) = tab
                .pane_tree
                .split_with_id(first_id, SplitDirection::Horizontal, pane)
            {
                panic!("split: {e}");
            }
            panes.push((id, rx));
        }
        for ((id, _), life) in panes.iter().zip(lives) {
            if let Some(pane) = tab.pane_tree.find_mut(*id) {
                pane.life = life;
            }
        }
        (tab, panes)
    }

    fn target_ids(targets: &[(PaneId, BroadcastTarget)]) -> Vec<PaneId> {
        targets.iter().map(|(id, _)| *id).collect()
    }

    #[test]
    fn broadcast_targets_are_empty_while_broadcast_is_off() {
        let (tab, _panes) = tab_of_panes([PaneLife::Running; 3]);
        assert!(!tab.broadcast_input);
        assert!(broadcast_targets(&tab).is_empty());
    }

    #[test]
    fn broadcast_targets_are_every_running_pane_including_the_source() {
        let (mut tab, panes) = tab_of_panes([PaneLife::Running; 3]);
        tab.broadcast_input = true;
        let got: std::collections::HashSet<PaneId> =
            target_ids(&broadcast_targets(&tab)).into_iter().collect();
        let want: std::collections::HashSet<PaneId> = panes.iter().map(|(id, _)| *id).collect();
        assert_eq!(got.len(), 3);
        assert_eq!(got, want);
    }

    #[test]
    fn broadcast_targets_leave_out_a_held_pane_and_one_marked_to_close() {
        let (mut tab, panes) =
            tab_of_panes([PaneLife::Running, PaneLife::Held, PaneLife::CloseRequested]);
        tab.broadcast_input = true;
        let running = panes[0].0;
        assert_eq!(target_ids(&broadcast_targets(&tab)), vec![running]);
    }

    #[test]
    fn a_key_typed_in_a_running_pane_skips_a_held_pane_and_leaves_it_held() {
        let (mut tab, panes) = tab_of_panes([PaneLife::Running; 3]);
        tab.broadcast_input = true;
        let (source, running, held) = (panes[0].0, panes[1].0, panes[2].0);
        if let Some(pane) = tab.pane_tree.find_mut(held) {
            pane.life = PaneLife::Held;
        }
        // The caller's own filter: every destination but the pane typed in.
        let targets: Vec<BroadcastTarget> = broadcast_targets(&tab)
            .into_iter()
            .filter(|(id, _)| *id != source)
            .map(|(_, target)| target)
            .collect();

        let harness = Harness::new(
            vec![
                key_event(egui::Key::A, true, Modifiers::NONE),
                Event::Text("a".into()),
            ],
            vec![a_record(SideModifiers::default(), 0, 1)],
        );
        let (tx, _rx) = crossbeam_channel::unbounded();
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
            pane_life: &mut PaneLife::Running,
            held_keys: HeldKeys::default(),
        };
        let _ = input.handle(0);
        let _ = input.handle(1);

        let received_by = |id: PaneId| -> Vec<InputEvent> {
            panes
                .iter()
                .find(|(pane_id, _)| *pane_id == id)
                .map(|(_, rx)| rx.try_iter().collect())
                .unwrap_or_default()
        };
        let running_got = received_by(running);
        assert_eq!(
            running_got.len(),
            1,
            "the running destination is sent the key"
        );
        assert!(matches!(&running_got[0], InputEvent::Key(bytes) if bytes == b"a"));
        assert!(
            received_by(held).is_empty(),
            "the held destination gets nothing"
        );
        assert!(received_by(source).is_empty());
        assert_eq!(
            tab.pane_tree.find(held).map(|pane| pane.life),
            Some(PaneLife::Held),
            "the held destination is not asked to close"
        );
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
        let dir = freminal_common::test_temp::tempdir().expect("temp dir");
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
            pane_life: &mut PaneLife::Running,
            held_keys: HeldKeys::default(),
        };
        let _ = run_frame(&mut input, harness.events.len());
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
    fn a_copy_event_is_recorded_with_the_modifiers_held_with_it() {
        let held = SideModifiers {
            shift: ModifierSide::Left,
            control: ModifierSide::Left,
            ..SideModifiers::default()
        };
        let copy_record = record(
            KeyCode::KeyC,
            "c",
            None,
            held,
            EmittedEvents {
                clipboard: Some((ClipboardEvent::Copy, index(0))),
                ..EmittedEvents::default()
            },
        );
        let mut harness = Harness::new(vec![Event::Copy], vec![copy_record]);
        // Unbound, so the key reaches the application.
        harness.binding_map = BindingMap::empty();
        let keys = recorded(&harness);
        assert_eq!(
            keys.iter()
                .map(|(name, bits, _)| (name.as_str(), *bits))
                .collect::<Vec<_>>(),
            vec![("Ctrl+Shift+C", 1 | 2)]
        );
    }

    #[test]
    fn clipboard_shortcuts_are_named_after_the_modifiers_held() {
        let held = |ctrl: bool, alt: bool, shift: bool, super_key: bool| KeyModifiers {
            ctrl,
            alt,
            shift,
            super_key,
            ..KeyModifiers::NONE
        };
        assert_eq!(
            clipboard_key_name(held(true, false, false, false), 'C'),
            "Ctrl+C"
        );
        assert_eq!(
            clipboard_key_name(held(true, false, true, false), 'X'),
            "Ctrl+Shift+X"
        );
        assert_eq!(
            clipboard_key_name(held(false, false, false, true), 'C'),
            "Super+C"
        );
        assert_eq!(
            clipboard_key_name(held(true, true, true, true), 'C'),
            "Ctrl+Alt+Shift+Super+C"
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

    // ── keys with no egui event ──────────────────────────────────────────

    const HYPER_SIDES: SideModifiers = SideModifiers {
        shift: ModifierSide::None,
        control: ModifierSide::None,
        alt: ModifierSide::None,
        super_key: ModifierSide::None,
        hyper: ModifierSide::Left,
        meta: ModifierSide::None,
    };

    /// A press of the left Hyper key, which egui has no event for, queued just
    /// before the event at `queued_at`.
    fn hyper_press(queued_at: usize) -> KeyRecord {
        let mut hyper = record(
            KeyCode::Hyper,
            "",
            None,
            HYPER_SIDES,
            EmittedEvents::default(),
        );
        hyper.logical_key = WinitKey::Named(NamedKey::Hyper);
        hyper.key_without_modifiers = WinitKey::Named(NamedKey::Hyper);
        hyper.location = KeyLocation::Left;
        hyper.queued_at = index(queued_at);
        hyper
    }

    #[test]
    fn a_key_with_no_egui_event_is_sent_from_its_record() {
        let mut harness = Harness::new(vec![], vec![hyper_press(0)]).flags(8);
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, Vec::<KeyOutcome>::new());
        assert_eq!(sent, vec![b"\x1b[57445;17u".to_vec()]);
    }

    #[test]
    fn a_key_with_no_egui_event_sends_nothing_without_a_kitty_flag() {
        // A bare modifier press has no legacy encoding.
        let mut harness = Harness::new(vec![], vec![hyper_press(0)]);
        assert_eq!(harness.run().1, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_key_with_no_egui_event_is_sent_at_the_position_it_was_queued_at() {
        let events = vec![
            key_event(egui::Key::A, true, Modifiers::NONE),
            key_event(egui::Key::B, true, Modifiers::NONE),
        ];
        let records = vec![
            record(
                KeyCode::KeyA,
                "a",
                None,
                SideModifiers::default(),
                EmittedEvents {
                    key: Some(index(0)),
                    ..EmittedEvents::default()
                },
            ),
            // Queued after the first event and before the second.
            hyper_press(1),
            record(
                KeyCode::KeyB,
                "b",
                None,
                SideModifiers::default(),
                EmittedEvents {
                    key: Some(index(1)),
                    ..EmittedEvents::default()
                },
            ),
        ];
        let mut harness = Harness::new(events, records).flags(8);
        assert_eq!(
            harness.run().1,
            vec![
                b"\x1b[97u".to_vec(),
                b"\x1b[57445;17u".to_vec(),
                b"\x1b[98u".to_vec()
            ]
        );
    }

    #[test]
    fn a_key_with_no_egui_event_queued_after_the_last_event_is_sent_last() {
        let events = vec![key_event(egui::Key::A, true, Modifiers::NONE)];
        let first = record(
            KeyCode::KeyA,
            "a",
            None,
            SideModifiers::default(),
            EmittedEvents {
                key: Some(index(0)),
                ..EmittedEvents::default()
            },
        );
        let mut harness = Harness::new(events, vec![first, hyper_press(1)]).flags(8);
        assert_eq!(
            harness.run().1,
            vec![b"\x1b[97u".to_vec(), b"\x1b[57445;17u".to_vec()]
        );
    }

    #[test]
    fn a_key_with_no_egui_event_is_not_looked_up_in_the_binding_map() {
        // Alt+A is bound, and a record for it that egui made no event of is
        // still the key it is: there is no egui key to look up.
        let mut alt_a_record = record(
            KeyCode::KeyA,
            "a",
            None,
            ALT_SIDES,
            EmittedEvents::default(),
        );
        alt_a_record.queued_at = index(0);
        let mut harness =
            Harness::new(vec![], vec![alt_a_record]).bound(bind(alt_a(), KeyAction::NextTab));
        harness = harness.flags(8);
        let (_, sent) = harness.run();
        assert_eq!(sent, vec![b"\x1b[97;3u".to_vec()]);
        assert_eq!(harness.held_keys, HeldKeys::default());
    }

    #[test]
    fn a_press_winit_synthesised_at_a_focus_change_is_skipped() {
        let mut synthetic = hyper_press(0);
        synthetic.origin = freminal_windowing::KeyOrigin::FocusSynthesized;
        let mut harness = Harness::new(vec![], vec![synthetic.clone()]).flags(8);
        assert_eq!(harness.run().1, Vec::<Vec<u8>>::new());

        // Its release is forwarded.
        synthetic.transition = KeyTransition::Release;
        synthetic.sides = SideModifiers::default();
        let mut harness = Harness::new(vec![], vec![synthetic]).flags(2 | 8);
        assert_eq!(harness.run().1, vec![b"\x1b[57445;1:3u".to_vec()]);
    }

    #[test]
    fn a_repeat_with_no_egui_event_is_dropped_while_decarm_is_reset() {
        let mut repeat = hyper_press(0);
        repeat.repeat = KeyRepeat::Repeat;
        let mut harness = Harness::new(vec![], vec![repeat]).flags(2 | 8);
        harness.repeat_characters = Decarm::NoRepeatKey;
        assert_eq!(harness.run().1, Vec::<Vec<u8>>::new());
        harness.repeat_characters = Decarm::RepeatKey;
        assert_eq!(harness.run().1, vec![b"\x1b[57445;17:2u".to_vec()]);
    }

    #[test]
    fn a_key_with_no_egui_event_and_no_identity_or_text_sends_nothing() {
        // A dead key: neither a protocol key nor printable text.
        let mut dead = unidentified(None);
        dead.emitted = EmittedEvents::default();
        dead.logical_key = WinitKey::Dead(Some('`'));
        let mut harness = Harness::new(vec![], vec![dead]).flags(8);
        assert_eq!(harness.run().1, Vec::<Vec<u8>>::new());
    }

    #[test]
    fn a_key_with_no_egui_event_and_printable_text_sends_the_text() {
        let mut typed = unidentified(Some("é"));
        typed.emitted = EmittedEvents::default();
        let mut harness = Harness::new(vec![], vec![typed]);
        assert_eq!(harness.run().1, vec!["é".as_bytes().to_vec()]);
    }

    #[test]
    fn handling_the_keys_with_no_egui_event_reports_whether_any_was_sent() {
        let table = KeyIdentityTable::build(&[], SideModifiers::default(), vec![hyper_press(0)]);
        let (tx, _rx) = crossbeam_channel::unbounded();
        let map = BindingMap::empty();
        let modes = |flags: u32| {
            let mut modes = EncodeModes::from_snapshot(&TerminalSnapshot::empty());
            modes.kitty_keyboard_flags = flags;
            modes
        };
        for (flags, position, expected) in [
            (8, 0, KeyOutcome::Sent),
            (0, 0, KeyOutcome::Dropped),
            // Nothing was queued at position 1.
            (8, 1, KeyOutcome::Dropped),
        ] {
            let mut input = KeyInput {
                events: &[],
                identities: &table,
                modes: modes(flags),
                binding_map: &map,
                input_tx: &tx,
                broadcast_targets: &[],
                recording_ctx: None,
                frame_modifiers: Modifiers::NONE,
                repeat_characters: Decarm::RepeatKey,
                platform: HostPlatform::Other,
                option_policy: MacosOptionAsAlt::None,
                pane_life: &mut PaneLife::Running,
                held_keys: HeldKeys::default(),
            };
            assert_eq!(
                input.handle_unemitted(position),
                expected,
                "flags {flags} position {position}"
            );
        }
    }

    #[test]
    fn a_key_with_no_egui_event_is_broadcast_to_the_other_panes() {
        // The target is in flag 8 too: a modifier key is only reported there.
        let harness = Harness::new(vec![], vec![hyper_press(0)]).flags(8);
        let (tx, _rx) = crossbeam_channel::unbounded();
        let (target, other_rx) = BroadcastTarget::with_snapshot(snapshot_with_flags(8));
        let targets = [target];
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
            pane_life: &mut PaneLife::Running,
            held_keys: HeldKeys::default(),
        };
        let _ = input.handle_unemitted(0);
        let received: Vec<_> = other_rx.try_iter().collect();
        assert_eq!(received.len(), 1, "one keystroke, one broadcast");
        assert!(matches!(&received[0], InputEvent::KeyReport(bytes) if bytes == b"\x1b[57445;17u"));
    }

    #[test]
    fn a_key_with_no_egui_event_is_recorded_by_the_name_of_its_key() {
        let harness = Harness::new(vec![], vec![hyper_press(0)]).flags(8);
        assert_eq!(
            recorded(&harness),
            vec![("Hyper".to_owned(), 0, b"\x1b[57445;17u".to_vec())]
        );
    }

    #[test]
    fn a_recorded_key_with_no_egui_event_carries_the_modifiers_of_its_record() {
        let mut shift_hyper = hyper_press(0);
        shift_hyper.sides.shift = ModifierSide::Left;
        shift_hyper.sides.super_key = ModifierSide::Right;
        let harness = Harness::new(vec![], vec![shift_hyper]).flags(8);
        let keys = recorded(&harness);
        assert_eq!(keys.len(), 1, "{keys:?}");
        assert_eq!(keys[0].1, 1 | 8);
    }

    #[test]
    fn a_record_key_name_falls_back_to_the_physical_key_then_to_nothing() {
        use winit::keyboard::NativeKeyCode;
        let mut dead = hyper_press(0);
        dead.logical_key = WinitKey::Dead(None);
        assert_eq!(record_key_name(&dead).0, "Hyper");
        dead.physical_key = PhysicalKey::Unidentified(NativeKeyCode::Unidentified);
        assert_eq!(record_key_name(&dead).0, "");
        let typed = a_record(SideModifiers::default(), 0, 1);
        assert_eq!(record_key_name(&typed).0, "a");
    }

    fn snapshot_with_flags(flags: u32) -> TerminalSnapshot {
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.kitty_keyboard_flags = flags;
        snapshot
    }

    fn up(event: KeyEventType) -> KeyEvent {
        KeyEvent {
            key: KeyId::Functional(FunctionalKey::Up),
            mods: KeyModifiers::NONE,
            event,
            text: None,
        }
    }

    /// What `event` sends to the active pane (in `pane`'s modes and with
    /// `repeat_characters`) and to each of `targets`, in the order given.
    fn send_to_all(
        pane: EncodeModes,
        repeat_characters: Decarm,
        targets: Vec<TerminalSnapshot>,
        event: &KeyEvent,
    ) -> (Vec<u8>, Vec<Vec<u8>>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (targets, receivers): (Vec<_>, Vec<_>) = targets
            .into_iter()
            .map(BroadcastTarget::with_snapshot)
            .unzip();
        let mut sender = KeySender {
            modes: pane,
            input_tx: &tx,
            broadcast_targets: &targets,
            recording_ctx: None,
            repeat_characters,
            pane_life: &mut PaneLife::Running,
        };
        let _ = sender.send(event, None);
        let bytes_of = |rx: &crossbeam_channel::Receiver<InputEvent>| {
            rx.try_iter()
                .filter_map(|event| match event {
                    InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
                    _ => None,
                })
                .flatten()
                .collect::<Vec<u8>>()
        };
        (bytes_of(&rx), receivers.iter().map(bytes_of).collect())
    }

    fn ansi_modes() -> EncodeModes {
        EncodeModes::from_snapshot(&TerminalSnapshot::empty())
    }

    fn application_cursor_keys() -> TerminalSnapshot {
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.cursor_key_app_mode = Decckm::Application;
        snapshot
    }

    #[test]
    fn a_key_is_encoded_under_each_targets_own_modes() {
        // One target has DECCKM set, the other is in kitty flags 1: the same
        // Up key is `SS3 A` for the first and `CSI A` for the second, and the
        // active pane's own ANSI encoding is neither replayed nor consulted.
        let (own, sent) = send_to_all(
            ansi_modes(),
            Decarm::RepeatKey,
            vec![application_cursor_keys(), snapshot_with_flags(1)],
            &up(KeyEventType::Press),
        );
        assert_eq!(own, b"\x1b[A");
        assert_eq!(sent, vec![b"\x1bOA".to_vec(), b"\x1b[A".to_vec()]);
    }

    #[test]
    fn the_active_panes_modes_do_not_decide_what_a_target_receives() {
        let mut application = ansi_modes();
        application.cursor_key_app_mode = Decckm::Application;
        let (own, sent) = send_to_all(
            application,
            Decarm::RepeatKey,
            vec![TerminalSnapshot::empty()],
            &up(KeyEventType::Press),
        );
        assert_eq!(own, b"\x1bOA");
        assert_eq!(sent, vec![b"\x1b[A".to_vec()]);
    }

    #[test]
    fn a_target_in_s8c1t_receives_8_bit_controls() {
        let mut eight_bit = TerminalSnapshot::empty();
        eight_bit.s8c1t = S8c1t::EightBit;
        let mut eight_bit_application = application_cursor_keys();
        eight_bit_application.s8c1t = S8c1t::EightBit;
        let (own, sent) = send_to_all(
            ansi_modes(),
            Decarm::RepeatKey,
            vec![TerminalSnapshot::empty(), eight_bit, eight_bit_application],
            &up(KeyEventType::Press),
        );
        assert_eq!(own, b"\x1b[A", "the active pane stays 7-bit");
        assert_eq!(
            sent,
            vec![b"\x1b[A".to_vec(), b"\x9bA".to_vec(), b"\x8fA".to_vec()]
        );
    }

    #[test]
    fn a_release_reaches_only_the_targets_that_report_releases() {
        let (own, sent) = send_to_all(
            ansi_modes(),
            Decarm::RepeatKey,
            vec![snapshot_with_flags(0), snapshot_with_flags(11)],
            &up(KeyEventType::Release),
        );
        assert_eq!(own, Vec::<u8>::new(), "no flag 2: the active pane drops it");
        assert_eq!(sent[0], Vec::<u8>::new());
        assert_eq!(sent[1], b"\x1b[1;1:3A");
    }

    #[test]
    fn a_repeat_is_gated_by_each_targets_own_decarm() {
        let mut reset = TerminalSnapshot::empty();
        reset.repeat_keys = Decarm::NoRepeatKey;
        let repeating = TerminalSnapshot::empty();

        // The active pane repeats; the target with DECARM reset drops it.
        let (own, sent) = send_to_all(
            ansi_modes(),
            Decarm::RepeatKey,
            vec![repeating.clone(), reset.clone()],
            &up(KeyEventType::Repeat),
        );
        assert_eq!(own, b"\x1b[A");
        assert_eq!(sent, vec![b"\x1b[A".to_vec(), Vec::new()]);

        // The active pane's DECARM is reset: it drops the repeat, and the
        // target with DECARM set still receives it.
        let (own, sent) = send_to_all(
            ansi_modes(),
            Decarm::NoRepeatKey,
            vec![repeating, reset],
            &up(KeyEventType::Repeat),
        );
        assert_eq!(own, Vec::<u8>::new());
        assert_eq!(sent, vec![b"\x1b[A".to_vec(), Vec::new()]);
    }

    #[test]
    fn a_target_is_encoded_under_the_snapshot_it_has_when_the_key_arrives() {
        let (target, rx) = BroadcastTarget::with_snapshot(TerminalSnapshot::empty());
        target.send_key(&up(KeyEventType::Press));
        target.snapshot.store(Arc::new(application_cursor_keys()));
        target.send_key(&up(KeyEventType::Press));
        let sent: Vec<_> = rx.try_iter().collect();
        assert!(matches!(&sent[0], InputEvent::Key(bytes) if bytes == b"\x1b[A"));
        assert!(matches!(&sent[1], InputEvent::Key(bytes) if bytes == b"\x1bOA"));
        assert_eq!(sent.len(), 2);
    }

    #[test]
    fn a_closed_target_does_not_stop_the_keys_reaching_the_others() {
        let (dead, dead_rx) = BroadcastTarget::with_snapshot(TerminalSnapshot::empty());
        drop(dead_rx);
        let (live, live_rx) = BroadcastTarget::with_snapshot(TerminalSnapshot::empty());
        let (tx, _rx) = crossbeam_channel::unbounded();
        let targets = [dead, live];
        let mut sender = KeySender {
            modes: ansi_modes(),
            input_tx: &tx,
            broadcast_targets: &targets,
            recording_ctx: None,
            repeat_characters: Decarm::RepeatKey,
            pane_life: &mut PaneLife::Running,
        };
        let _ = sender.send(&up(KeyEventType::Press), None);
        assert!(matches!(live_rx.try_recv(), Ok(InputEvent::Key(bytes)) if bytes == b"\x1b[A"));
    }

    fn letter_a(event: KeyEventType) -> KeyEvent {
        KeyEvent {
            key: KeyId::Text(freminal_terminal_emulator::input::TextKey {
                unshifted: 'a',
                shifted: None,
                base_layout: None,
            }),
            mods: KeyModifiers::NONE,
            event,
            text: Some("a".into()),
        }
    }

    fn shift_alone(event: KeyEventType) -> KeyEvent {
        use freminal_terminal_emulator::input::{KeySide, ModifierKey};
        KeyEvent {
            key: KeyId::Functional(FunctionalKey::Modifier(ModifierKey::Shift(KeySide::Left))),
            mods: KeyModifiers::NONE,
            event,
            text: None,
        }
    }

    /// The events `event` sends to the active pane and to one broadcast
    /// target, both in kitty `flags`.
    fn events_sent(flags: u32, event: &KeyEvent) -> (Vec<InputEvent>, Vec<InputEvent>) {
        let (tx, rx) = crossbeam_channel::unbounded();
        let (target, target_rx) = BroadcastTarget::with_snapshot(snapshot_with_flags(flags));
        let targets = [target];
        let mut modes = ansi_modes();
        modes.kitty_keyboard_flags = flags;
        let mut sender = KeySender {
            modes,
            input_tx: &tx,
            broadcast_targets: &targets,
            recording_ctx: None,
            repeat_characters: Decarm::RepeatKey,
            pane_life: &mut PaneLife::Running,
        };
        let _ = sender.send(event, None);
        (rx.try_iter().collect(), target_rx.try_iter().collect())
    }

    #[test]
    fn only_a_press_or_repeat_of_a_typing_key_is_sent_as_typing() {
        for flags in [0, 2, 8, 11] {
            for kind in [KeyEventType::Press, KeyEventType::Repeat] {
                let (own, broadcast) = events_sent(flags, &letter_a(kind));
                assert!(
                    matches!(own.as_slice(), [InputEvent::Key(_)]),
                    "flags {flags} {kind:?} own: {own:?}"
                );
                assert!(
                    matches!(broadcast.as_slice(), [InputEvent::Key(_)]),
                    "flags {flags} {kind:?} broadcast: {broadcast:?}"
                );
            }
        }
    }

    #[test]
    fn a_release_is_sent_as_a_key_report() {
        for flags in [2, 11] {
            let (own, broadcast) = events_sent(flags, &letter_a(KeyEventType::Release));
            assert!(
                matches!(own.as_slice(), [InputEvent::KeyReport(b)] if !b.is_empty()),
                "flags {flags} own: {own:?}"
            );
            assert!(
                matches!(broadcast.as_slice(), [InputEvent::KeyReport(b)] if !b.is_empty()),
                "flags {flags} broadcast: {broadcast:?}"
            );
        }
    }

    #[test]
    fn a_modifier_key_alone_is_sent_as_a_key_report() {
        for kind in [
            KeyEventType::Press,
            KeyEventType::Repeat,
            KeyEventType::Release,
        ] {
            let (own, broadcast) = events_sent(10, &shift_alone(kind));
            assert!(
                matches!(own.as_slice(), [InputEvent::KeyReport(b)] if !b.is_empty()),
                "{kind:?} own: {own:?}"
            );
            assert!(
                matches!(broadcast.as_slice(), [InputEvent::KeyReport(b)] if !b.is_empty()),
                "{kind:?} broadcast: {broadcast:?}"
            );
        }
    }

    #[test]
    fn a_lock_key_alone_is_sent_as_a_key_report() {
        for lock in [
            FunctionalKey::CapsLock,
            FunctionalKey::ScrollLock,
            FunctionalKey::NumLock,
        ] {
            for kind in [
                KeyEventType::Press,
                KeyEventType::Repeat,
                KeyEventType::Release,
            ] {
                let event = KeyEvent {
                    key: KeyId::Functional(lock),
                    mods: KeyModifiers::NONE,
                    event: kind,
                    text: None,
                };
                let (own, broadcast) = events_sent(10, &event);
                assert!(
                    matches!(own.as_slice(), [InputEvent::KeyReport(b)] if !b.is_empty()),
                    "{lock:?} {kind:?} own: {own:?}"
                );
                assert!(
                    matches!(broadcast.as_slice(), [InputEvent::KeyReport(b)] if !b.is_empty()),
                    "{lock:?} {kind:?} broadcast: {broadcast:?}"
                );
            }
        }
    }

    #[test]
    fn legacy_mode_sends_a_press_as_typing_and_a_release_nothing() {
        let (own, broadcast) = events_sent(0, &letter_a(KeyEventType::Press));
        assert!(matches!(own.as_slice(), [InputEvent::Key(b)] if b == b"a"));
        assert!(matches!(broadcast.as_slice(), [InputEvent::Key(b)] if b == b"a"));
        let (own, broadcast) = events_sent(0, &letter_a(KeyEventType::Release));
        assert!(own.is_empty() && broadcast.is_empty());
    }

    /// Held-pane tests: a pane whose child has ended has nobody to read a key,
    /// so a key that a plain terminal would type closes it instead.
    #[test]
    fn a_text_key_for_a_held_pane_closes_it_and_sends_nothing() {
        let mut harness = Harness::new(
            vec![
                key_event(egui::Key::A, true, Modifiers::NONE),
                Event::Text("a".into()),
            ],
            vec![a_record(SideModifiers::default(), 0, 1)],
        )
        .held_after(0);
        let (outcomes, sent) = harness.run();
        assert_eq!(
            outcomes,
            vec![KeyOutcome::ClosesHeldPane, KeyOutcome::Dropped]
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(harness.life, PaneLife::CloseRequested);
    }

    #[test]
    fn a_running_pane_is_sent_the_same_key() {
        let mut harness = Harness::new(
            vec![
                key_event(egui::Key::A, true, Modifiers::NONE),
                Event::Text("a".into()),
            ],
            vec![a_record(SideModifiers::default(), 0, 1)],
        );
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::Sent, KeyOutcome::Dropped]);
        assert_eq!(sent, vec![b"a".to_vec()]);
        assert_eq!(harness.life, PaneLife::Running);
    }

    #[test]
    fn a_key_with_no_egui_event_closes_a_held_pane_from_its_record() {
        let mut typed = unidentified(Some("é"));
        typed.emitted = EmittedEvents::default();
        let mut harness = Harness::new(vec![], vec![typed]).held_after(0);
        let (_, sent) = harness.run();
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(harness.life, PaneLife::CloseRequested);
    }

    #[test]
    fn handling_the_keys_with_no_egui_event_reports_a_held_pane_closing() {
        let mut typed = unidentified(Some("é"));
        typed.emitted = EmittedEvents::default();
        let table = KeyIdentityTable::build(&[], SideModifiers::default(), vec![typed]);
        let (tx, _rx) = crossbeam_channel::unbounded();
        let map = BindingMap::empty();
        let mut life = PaneLife::Held;
        let mut input = KeyInput {
            events: &[],
            identities: &table,
            modes: encode_modes_for_pane(&TerminalSnapshot::empty(), PaneLife::Held),
            binding_map: &map,
            input_tx: &tx,
            broadcast_targets: &[],
            recording_ctx: None,
            frame_modifiers: Modifiers::NONE,
            repeat_characters: Decarm::RepeatKey,
            platform: HostPlatform::Other,
            option_policy: MacosOptionAsAlt::None,
            pane_life: &mut life,
            held_keys: HeldKeys::default(),
        };
        assert_eq!(input.handle_unemitted(0), KeyOutcome::ClosesHeldPane);
        drop(input);
        assert_eq!(life, PaneLife::CloseRequested);
    }

    /// A snapshot of a program that left every keyboard mode of the
    /// input-reporting set on, and a few outside it.
    fn snapshot_with_keyboard_modes_on() -> TerminalSnapshot {
        let mut snap = TerminalSnapshot::empty();
        snap.modify_other_keys = 2;
        snap.application_escape_key = ApplicationEscapeKey::Set;
        snap.kitty_keyboard_flags = 0b1011;
        snap.cursor_key_app_mode = Decckm::Application;
        snap.s8c1t = S8c1t::EightBit;
        snap
    }

    #[test]
    fn a_held_pane_encodes_with_the_whole_input_reporting_set_off() {
        let snap = snapshot_with_keyboard_modes_on();

        let running = encode_modes_for_pane(&snap, PaneLife::Running);
        assert_eq!(running.modify_other_keys, 2);
        assert_eq!(running.application_escape_key, ApplicationEscapeKey::Set);
        assert_eq!(running.kitty_keyboard_flags, 0b1011);

        for life in [PaneLife::Held, PaneLife::CloseRequested] {
            let held = encode_modes_for_pane(&snap, life);
            assert_eq!(held.modify_other_keys, 0, "{life:?}");
            assert_eq!(
                held.application_escape_key,
                ApplicationEscapeKey::Reset,
                "{life:?}"
            );
            assert_eq!(held.kitty_keyboard_flags, 0, "{life:?}");
            // Modes outside the set keep what the program left.
            assert_eq!(held.cursor_key_app_mode, Decckm::Application, "{life:?}");
            assert_eq!(held.s8c1t, S8c1t::EightBit, "{life:?}");
        }
    }

    #[test]
    fn a_lone_ctrl_v_for_a_held_pane_closes_it() {
        let mut harness = lone_ctrl_v().held_after(0);
        let (outcomes, sent) = harness.run();
        assert_eq!(outcomes, vec![KeyOutcome::ClosesHeldPane]);
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(harness.life, PaneLife::CloseRequested);
    }

    #[test]
    fn a_key_bound_to_an_action_does_not_close_a_held_pane() {
        let mut harness = Harness::new(
            vec![key_event(egui::Key::A, true, ALT), Event::Text("a".into())],
            vec![a_record(ALT_SIDES, 0, 1)],
        )
        .bound(bind(alt_a(), KeyAction::NextTab))
        .held_after(0);
        let (outcomes, sent) = harness.run();
        assert_eq!(
            outcomes,
            vec![KeyOutcome::Bound(KeyAction::NextTab), KeyOutcome::Dropped]
        );
        assert_eq!(sent, Vec::<Vec<u8>>::new());
        assert_eq!(harness.life, PaneLife::Held);
    }

    /// The program that asked for key releases is gone: the release of a key
    /// of a shortcut that ran must not close the pane.
    #[test]
    fn a_release_for_a_held_pane_closes_nothing_whatever_flags_the_program_left() {
        let mut release = a_record(SideModifiers::default(), 0, 1);
        release.transition = KeyTransition::Release;
        release.emitted.text = None;
        for flags in [0b11, 0b1011] {
            let mut running = Harness::new(
                vec![key_event(egui::Key::A, false, Modifiers::NONE)],
                vec![release.clone()],
            )
            .flags(flags);
            assert_eq!(
                running.run().1.len(),
                1,
                "flags {flags}: a running pane is sent the release"
            );

            let mut held = Harness::new(
                vec![key_event(egui::Key::A, false, Modifiers::NONE)],
                vec![release.clone()],
            )
            .held_after(flags);
            assert_eq!(held.run().1, Vec::<Vec<u8>>::new(), "flags {flags}");
            assert_eq!(held.life, PaneLife::Held, "flags {flags}");
        }
    }

    /// With report-all-keys a bare modifier press is a key of its own for a
    /// running program; for a held pane it encodes nothing, so the chord that
    /// follows still runs and the pane stays open.
    #[test]
    fn a_bare_modifier_press_for_a_held_pane_closes_nothing() {
        let mut running = Harness::new(vec![], vec![hyper_press(0)]).flags(8);
        assert_eq!(running.run().1.len(), 1, "a running pane is sent the key");

        let mut held = Harness::new(vec![], vec![hyper_press(0)]).held_after(8);
        assert_eq!(held.run().1, Vec::<Vec<u8>>::new());
        assert_eq!(held.life, PaneLife::Held);
    }

    #[test]
    fn a_key_that_closes_a_held_pane_is_not_broadcast() {
        let (target, other_rx) = BroadcastTarget::with_snapshot(TerminalSnapshot::empty());
        let targets = [target];
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut life = PaneLife::Held;
        let mut sender = KeySender {
            modes: encode_modes_for_pane(&TerminalSnapshot::empty(), PaneLife::Held),
            input_tx: &tx,
            broadcast_targets: &targets,
            recording_ctx: None,
            repeat_characters: Decarm::RepeatKey,
            pane_life: &mut life,
        };
        assert_eq!(
            sender.send(&up(KeyEventType::Press), None),
            KeyOutcome::ClosesHeldPane
        );
        assert!(rx.try_recv().is_err(), "nothing reaches the held pane");
        assert!(other_rx.try_recv().is_err(), "nothing is broadcast");
        assert_eq!(life, PaneLife::CloseRequested);
    }

    #[test]
    fn a_key_a_held_pane_drops_is_still_broadcast_to_a_running_target() {
        // A release the held pane's legacy modes do not report encodes to
        // nothing for it, but a target whose own modes ask for releases still
        // receives it: every target decides for itself.
        let mut snapshot = TerminalSnapshot::empty();
        snapshot.kitty_keyboard_flags = 0b1011;
        let (target, other_rx) = BroadcastTarget::with_snapshot(snapshot);
        let targets = [target];
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut life = PaneLife::Held;
        let mut sender = KeySender {
            modes: encode_modes_for_pane(&TerminalSnapshot::empty(), PaneLife::Held),
            input_tx: &tx,
            broadcast_targets: &targets,
            recording_ctx: None,
            repeat_characters: Decarm::RepeatKey,
            pane_life: &mut life,
        };
        assert_eq!(
            sender.send(&up(KeyEventType::Release), None),
            KeyOutcome::Dropped
        );
        assert!(rx.try_recv().is_err());
        assert!(
            other_rx.try_recv().is_ok(),
            "the target is sent the release"
        );
        assert_eq!(life, PaneLife::Held);
    }

    #[test]
    fn the_modes_of_a_held_pane_count_its_keyboard_protocol_as_legacy() {
        let mut snap = TerminalSnapshot::empty();
        snap.kitty_keyboard_flags = 0b1011;
        assert_eq!(
            encode_modes_for_pane(&snap, PaneLife::Running).kitty_keyboard_flags,
            0b1011
        );
        for life in [PaneLife::Held, PaneLife::CloseRequested] {
            assert_eq!(
                encode_modes_for_pane(&snap, life).kitty_keyboard_flags,
                0,
                "{life:?}"
            );
        }
    }
}
