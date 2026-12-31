// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The keys that are down and that the program in the terminal must not hear
//! about again.
//!
//! A press the program never saw must not be followed by its repeats or its
//! release: the `Enter` or `Escape` that closes a list would otherwise repeat
//! into the shell (and run a command), and a program reporting key event
//! types would be sent a release with no press before it. Two things take a
//! press away from the program:
//!
//! - the binding map consumed it;
//! - the terminal was held back when the key went down, because a dialog, a
//!   list or another surface had the keyboard.
//!
//! The record is the window's, not a pane's: what takes a press can change
//! which pane is active, and the rest of the keystroke then reaches a pane
//! that never saw the press.
//!
//! One record covers both ways a key arrives: the keys egui sees, and those
//! the windowing layer intercepts before it (keypad, media, print, pause and
//! menu), which wait in a queue of their own ([`RawKeyQueue`]).
//!
//! A shortcut that hands the keyboard on takes the presses of the rest of its
//! frame from the program as well: see [`super::keyboard_handoff`].
//!
//! Only presses that arrived while the terminal was held back are remembered.
//! Ignoring any repeat whose press the terminal never saw would also drop a
//! key that is already held when the window gains focus.

use egui::Event;
use freminal_windowing::{KeyOrigin, KeyRecord, KeyRepeat, KeyTransition, RawKeyEvent};
use winit::keyboard::PhysicalKey;

use super::key_identity::KeyIdentityTable;
use super::keyboard_handoff::HandedOn;

/// Whether the program may be told about a key record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::gui) enum KeyAdmission {
    /// The record goes on to the binding map and the encoder.
    Admitted,
    /// The program never saw the press this record belongs to.
    Dropped,
}

/// What becomes of a press that follows a shortcut which handed the keyboard
/// on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HandedOnPress {
    /// It is noted for its text.
    Noted,
    /// The repeat of a key held back since before the shortcut: it types
    /// nothing and ends nothing.
    Ignored,
}

/// The keys of one window whose press did not reach the program and whose
/// release has not arrived.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub(in crate::gui) struct HeldKeys {
    /// Keys whose press the binding map consumed. Their repeats are still put
    /// to the binding map; their release is dropped.
    bound: Vec<PhysicalKey>,
    /// Keys that went down while the terminal was held back. Their repeats
    /// and their release are dropped.
    withheld: Vec<PhysicalKey>,
    /// Where, among the events of the frame being taken, the window last lost
    /// focus. The queue past egui is taken after the terminal's frame, so it
    /// is kept until then. See [`Self::note_focus_loss`].
    focus_lost_at: Option<usize>,
    /// Set in a frame a shortcut handed the keyboard on in, until the next
    /// frame takes the text typed after it.
    handed_on: Option<HandedOn>,
}

/// Where among `events` the window last lost focus.
fn last_focus_loss(events: &[Event]) -> Option<usize> {
    events
        .iter()
        .rposition(|event| matches!(event, Event::WindowFocused(false)))
}

impl HeldKeys {
    /// Take one record while the terminal is free, before the binding map is
    /// asked about it.
    ///
    /// A first press starts a new keystroke, so whatever was remembered of an
    /// earlier one (its release may have gone elsewhere) is forgotten.
    pub(in crate::gui) fn admit(&mut self, record: &KeyRecord) -> KeyAdmission {
        let key = record.physical_key;
        match (record.transition, record.repeat) {
            (KeyTransition::Release, _) => {
                if self.forget(key) {
                    KeyAdmission::Dropped
                } else {
                    KeyAdmission::Admitted
                }
            }
            (KeyTransition::Press, KeyRepeat::First) => {
                self.forget(key);
                KeyAdmission::Admitted
            }
            (KeyTransition::Press, KeyRepeat::Repeat) => {
                if self.withheld.contains(&key) {
                    KeyAdmission::Dropped
                } else {
                    KeyAdmission::Admitted
                }
            }
        }
    }

    /// Take one record while the terminal is held back.
    ///
    /// A first press is remembered whatever its origin: one winit synthesises
    /// at a focus gain describes a key that is down, which now answers the
    /// surface that has the keyboard. A repeat changes nothing, so a key the
    /// program saw pressed keeps repeating once the terminal is free again.
    pub(in crate::gui) fn withhold(&mut self, record: &KeyRecord) {
        let key = record.physical_key;
        match (record.transition, record.repeat) {
            (KeyTransition::Release, _) => {
                self.forget(key);
            }
            (KeyTransition::Press, KeyRepeat::First) => {
                self.bound.retain(|held| *held != key);
                if !self.withheld.contains(&key) {
                    self.withheld.push(key);
                }
            }
            (KeyTransition::Press, KeyRepeat::Repeat) => {}
        }
    }

    /// Take the whole of a frame in which the terminal is held back: every
    /// record of `identities`, the table resolved against `events`, in the
    /// order it arrived.
    ///
    /// A focus loss forgets every key, as the releases go to another window,
    /// so only the records queued after the frame's last one are withheld.
    pub(in crate::gui) fn withhold_frame(
        &mut self,
        events: &[Event],
        identities: &KeyIdentityTable,
    ) {
        let focus_lost_at = last_focus_loss(events);
        if focus_lost_at.is_some() {
            self.forget_all();
        }
        for record in identities.records() {
            self.withhold_queued(record, focus_lost_at);
        }
    }

    /// Note where the frame of `events` last lost focus, for the queue past
    /// egui ([`RawKeyQueue::withhold`]). Call it in every frame that queue may
    /// be taken in, whether the terminal is free or held back: a surface that
    /// opens in a free frame holds that queue back.
    pub(in crate::gui) fn note_focus_loss(&mut self, events: &[Event]) {
        self.focus_lost_at = last_focus_loss(events);
    }

    /// [`Self::withhold`] a record of a frame that last lost focus at
    /// `focus_lost_at`. One queued before that is not remembered: its release
    /// goes to another window.
    fn withhold_queued(&mut self, record: &KeyRecord, focus_lost_at: Option<usize>) {
        if focus_lost_at.is_none_or(|lost_at| record.queued_at.get() > lost_at) {
            self.withhold(record);
        }
    }

    /// [`Self::withhold_queued`] a press that follows a shortcut which handed
    /// the keyboard on, and say whether it is to be noted for its text. Every
    /// way such a press arrives asks here.
    ///
    /// The shortcut's frame withholds the keys first pressed after it, so
    /// being withheld does not tell their repeats from those of a key held
    /// back before. A press winit made up at a focus gain describes a key
    /// that was already down, so it is not a first press here.
    pub(super) fn withhold_handed_on(
        &mut self,
        record: &KeyRecord,
        focus_lost_at: Option<usize>,
    ) -> HandedOnPress {
        let key = record.physical_key;
        let withheld = self.withheld.contains(&key);
        let mut answer = HandedOnPress::Noted;
        if let Some(handed_on) = self.handed_on.as_mut() {
            match record.repeat {
                KeyRepeat::First if record.origin != KeyOrigin::FocusSynthesized => {
                    handed_on.note_first_press(key);
                }
                KeyRepeat::Repeat if withheld && !handed_on.pressed_since(key) => {
                    answer = HandedOnPress::Ignored;
                }
                KeyRepeat::First | KeyRepeat::Repeat => {}
            }
        }
        self.withhold_queued(record, focus_lost_at);
        answer
    }

    /// Note that a shortcut handed the keyboard on in this frame.
    pub(super) fn hand_on(&mut self, handed_on: HandedOn) {
        self.handed_on = Some(handed_on);
    }

    /// The rest of a frame in which the keyboard was handed on, if it was.
    pub(super) const fn handed_on_mut(&mut self) -> Option<&mut HandedOn> {
        self.handed_on.as_mut()
    }

    /// Whether a shortcut handed the keyboard on, and its text has not been
    /// taken yet.
    pub(in crate::gui) const fn has_handed_on(&self) -> bool {
        self.handed_on.is_some()
    }

    /// The text typed after a shortcut handed the keyboard on, for the next
    /// frame to type. It is given out once.
    pub(in crate::gui) fn take_carried_text(&mut self) -> Vec<String> {
        self.handed_on
            .take()
            .map(HandedOn::into_text)
            .unwrap_or_default()
    }

    /// Remember that the binding map consumed the press of `key`.
    pub(in crate::gui) fn bind(&mut self, key: PhysicalKey) {
        if !self.bound.contains(&key) {
            self.bound.push(key);
        }
    }

    /// Forget every key: the window lost focus, so their releases go to
    /// another window.
    pub(in crate::gui) fn forget_all(&mut self) {
        self.bound.clear();
        self.withheld.clear();
    }

    /// Forget `key`, and say whether it was remembered.
    fn forget(&mut self, key: PhysicalKey) -> bool {
        let before = self.bound.len() + self.withheld.len();
        self.bound.retain(|held| *held != key);
        self.withheld.retain(|held| *held != key);
        self.bound.len() + self.withheld.len() != before
    }

    /// A record in which the binding map consumed the presses of `keys`.
    #[cfg(test)]
    pub(in crate::gui) const fn with_bound(keys: Vec<PhysicalKey>) -> Self {
        Self {
            bound: keys,
            withheld: Vec::new(),
            focus_lost_at: None,
            handed_on: None,
        }
    }

    /// The keys whose press the binding map consumed.
    #[cfg(test)]
    pub(in crate::gui) fn bound_keys(&self) -> &[PhysicalKey] {
        &self.bound
    }
}

/// The keys a window has queued past egui, with the record that decides which
/// of them the program may be told about.
pub(in crate::gui) struct RawKeyQueue<'a> {
    pending: &'a mut Vec<RawKeyEvent>,
    held_keys: &'a mut HeldKeys,
}

impl<'a> RawKeyQueue<'a> {
    pub(in crate::gui) const fn new(
        pending: &'a mut Vec<RawKeyEvent>,
        held_keys: &'a mut HeldKeys,
    ) -> Self {
        Self { pending, held_keys }
    }

    /// Empty the queue while the terminal is held back, remembering every key
    /// that went down in it since the frame last lost focus.
    pub(in crate::gui) fn withhold(self) {
        let focus_lost_at = self.held_keys.focus_lost_at;
        for event in self.pending.drain(..) {
            self.held_keys.withhold_queued(&event.record, focus_lost_at);
        }
    }

    /// Take the queue in a frame a shortcut handed the keyboard on. What is
    /// left for the program is the keys that arrived before the shortcut, and
    /// the releases of keys it saw go down. The presses after it are
    /// withheld, their text kept. Gives the queue back when no shortcut did.
    ///
    /// # Errors
    ///
    /// The queue itself, untouched, when the keyboard was not handed on.
    pub(in crate::gui) fn admit_before_handoff(self) -> Result<&'a mut Vec<RawKeyEvent>, Self> {
        if !self.held_keys.has_handed_on() {
            return Err(self);
        }
        let Self { pending, held_keys } = self;
        let focus_lost_at = held_keys.focus_lost_at;
        pending.retain(|event| {
            let record = &event.record;
            let queued_at = record.queued_at.get();
            // A key queued when `n` events were in the frame arrived before
            // `events[n]`.
            let later = held_keys
                .handed_on
                .as_ref()
                .is_some_and(|handed_on| queued_at > handed_on.shortcut_at());
            if later && record.transition == KeyTransition::Press {
                if held_keys.withhold_handed_on(record, focus_lost_at) == HandedOnPress::Noted
                    && let Some(handed_on) = held_keys.handed_on.as_mut()
                {
                    handed_on.note_eventless(record, queued_at);
                }
                return false;
            }
            held_keys.admit(record) == KeyAdmission::Admitted
        });
        Ok(pending)
    }

    /// Take the queue while the terminal is free: what is left in it is what
    /// the program may be told about, in the order it arrived.
    pub(in crate::gui) fn admit(self) -> &'a mut Vec<RawKeyEvent> {
        let Self { pending, held_keys } = self;
        pending.retain(|event| held_keys.admit(&event.record) == KeyAdmission::Admitted);
        pending
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::config::MacosOptionAsAlt;
    use freminal_windowing::{EmittedEvents, EventIndex, SideModifiers};
    use winit::keyboard::{Key, KeyCode, KeyLocation, NamedKey};

    use super::super::alt_text::HostPlatform;
    use super::super::keyboard_handoff::KeyReading;
    use super::*;

    const A: PhysicalKey = PhysicalKey::Code(KeyCode::KeyA);

    /// Which way a key is going.
    #[derive(Debug, Clone, Copy)]
    enum Stroke {
        Press,
        Repeat,
        Release,
    }

    fn record(code: KeyCode, stroke: Stroke) -> KeyRecord {
        let (transition, repeat) = match stroke {
            Stroke::Press => (KeyTransition::Press, KeyRepeat::First),
            Stroke::Repeat => (KeyTransition::Press, KeyRepeat::Repeat),
            Stroke::Release => (KeyTransition::Release, KeyRepeat::First),
        };
        KeyRecord {
            physical_key: PhysicalKey::Code(code),
            location: KeyLocation::Standard,
            logical_key: Key::Named(NamedKey::Enter),
            key_without_modifiers: Key::Named(NamedKey::Enter),
            text: None,
            text_with_all_modifiers: None,
            transition,
            repeat,
            origin: KeyOrigin::Physical,
            sides: SideModifiers::default(),
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        }
    }

    fn a(stroke: Stroke) -> KeyRecord {
        record(KeyCode::KeyA, stroke)
    }

    fn withholding_a() -> HeldKeys {
        let mut held = HeldKeys::default();
        held.withhold(&a(Stroke::Press));
        held
    }

    #[test]
    fn a_withheld_key_drops_its_repeats_and_its_release_only() {
        let mut held = withholding_a();
        assert_eq!(held.admit(&a(Stroke::Repeat)), KeyAdmission::Dropped);
        assert_eq!(held.admit(&a(Stroke::Repeat)), KeyAdmission::Dropped);
        assert_eq!(held.admit(&a(Stroke::Release)), KeyAdmission::Dropped);
        assert_eq!(held, HeldKeys::default());
        assert_eq!(held.admit(&a(Stroke::Release)), KeyAdmission::Admitted);
    }

    #[test]
    fn another_key_is_not_affected() {
        let mut held = withholding_a();
        for stroke in [Stroke::Repeat, Stroke::Release] {
            assert_eq!(
                held.admit(&record(KeyCode::KeyB, stroke)),
                KeyAdmission::Admitted,
                "{stroke:?}"
            );
        }
    }

    #[test]
    fn a_first_press_clears_both_lists() {
        for mut held in [withholding_a(), HeldKeys::with_bound(vec![A])] {
            assert_eq!(held.admit(&a(Stroke::Press)), KeyAdmission::Admitted);
            assert_eq!(held, HeldKeys::default());
        }
    }

    #[test]
    fn a_bound_key_repeats_but_its_release_is_dropped() {
        let mut held = HeldKeys::default();
        held.bind(A);
        held.bind(A);
        assert_eq!(held.bound_keys(), [A]);
        assert_eq!(held.admit(&a(Stroke::Repeat)), KeyAdmission::Admitted);
        assert_eq!(held.admit(&a(Stroke::Release)), KeyAdmission::Dropped);
        assert_eq!(held, HeldKeys::default());
    }

    fn handed_on() -> HandedOn {
        let reading = KeyReading {
            platform: HostPlatform::Other,
            option_policy: MacosOptionAsAlt::None,
        };
        HandedOn::new(0, None, reading)
    }

    #[test]
    fn after_a_handoff_only_a_key_held_back_from_before_has_its_repeat_ignored() {
        use HandedOnPress::{Ignored, Noted};

        let mut held = withholding_a();
        held.hand_on(handed_on());
        let mut press = |record| held.withhold_handed_on(&record, None);
        assert_eq!(press(a(Stroke::Repeat)), Ignored);
        assert_eq!(press(a(Stroke::Repeat)), Ignored);
        assert_eq!(press(a(Stroke::Press)), Noted);
        assert_eq!(press(a(Stroke::Repeat)), Noted);
        // A key the program saw pressed.
        assert_eq!(press(record(KeyCode::KeyB, Stroke::Repeat)), Noted);
    }

    // It describes a key that was down already.
    #[test]
    fn a_synthesised_press_after_a_handoff_is_not_a_first_press() {
        let mut held = HeldKeys::default();
        held.hand_on(handed_on());
        let mut synthesised = a(Stroke::Press);
        synthesised.origin = KeyOrigin::FocusSynthesized;
        held.withhold_handed_on(&synthesised, None);
        assert_eq!(
            held.withhold_handed_on(&a(Stroke::Repeat), None),
            HandedOnPress::Ignored
        );
    }

    #[test]
    fn a_press_while_held_back_is_remembered_once_and_replaces_a_binding() {
        let mut held = HeldKeys::with_bound(vec![A]);
        held.withhold(&a(Stroke::Press));
        held.withhold(&a(Stroke::Press));
        assert_eq!(held, withholding_a());
    }

    #[test]
    fn a_synthesised_press_while_held_back_is_withheld() {
        let mut synthesised = a(Stroke::Press);
        synthesised.origin = KeyOrigin::FocusSynthesized;
        let mut held = HeldKeys::default();
        held.withhold(&synthesised);
        assert_eq!(held, withholding_a());
    }

    #[test]
    fn a_repeat_while_held_back_changes_nothing() {
        let mut held = HeldKeys::default();
        held.withhold(&a(Stroke::Repeat));
        assert_eq!(held, HeldKeys::default());
        assert_eq!(held.admit(&a(Stroke::Repeat)), KeyAdmission::Admitted);
    }

    #[test]
    fn a_release_while_held_back_clears_both_lists() {
        for mut held in [withholding_a(), HeldKeys::with_bound(vec![A])] {
            held.withhold(&a(Stroke::Release));
            assert_eq!(held, HeldKeys::default());
        }
    }

    #[test]
    fn forgetting_all_clears_both_lists() {
        let mut held = withholding_a();
        held.bind(PhysicalKey::Code(KeyCode::KeyB));
        held.forget_all();
        assert_eq!(held, HeldKeys::default());
    }

    #[test]
    fn a_focus_loss_forgets_what_was_queued_before_it() {
        let events = [
            Event::WindowFocused(false),
            Event::WindowFocused(true),
            Event::WindowFocused(false),
            Event::WindowFocused(true),
        ];
        // Queued before the last loss, and after it.
        let queued = |code, queued_at| {
            let mut queued = record(code, Stroke::Press);
            queued.queued_at = EventIndex::new(queued_at);
            queued
        };
        let identities = KeyIdentityTable::build(
            &events,
            SideModifiers::default(),
            vec![queued(KeyCode::KeyB, 2), queued(KeyCode::KeyA, 3)],
        );
        let mut held = HeldKeys::with_bound(vec![PhysicalKey::Code(KeyCode::KeyC)]);
        held.withhold(&record(KeyCode::KeyD, Stroke::Press));
        held.withhold_frame(&events, &identities);
        assert_eq!(held, withholding_a());
    }

    #[test]
    fn a_frame_withholds_every_record_in_order() {
        let identities = KeyIdentityTable::build(
            &[],
            SideModifiers::default(),
            vec![
                a(Stroke::Press),
                record(KeyCode::KeyB, Stroke::Press),
                record(KeyCode::KeyB, Stroke::Release),
            ],
        );
        let mut held = HeldKeys::default();
        held.withhold_frame(&[], &identities);
        assert_eq!(held, withholding_a());
    }
}
