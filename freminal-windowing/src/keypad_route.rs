// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Who is given a keypad key: the application as a raw key, or egui.
//!
//! egui cannot tell a keypad key from its main-row twin, and a program in a
//! terminal must be able to, so the windowing layer keeps keypad keys from
//! egui and hands them to [`App::on_raw_key_event`]. A text field or a list
//! needs the opposite: the digit's text and an ordinary Enter.
//!
//! The press decides, and the rest of the keystroke follows it
//! ([`KeypadKeystrokes`]). Deciding each event on its own would split a
//! keystroke whose surface opens or closes while the key is down:
//!
//! - egui would keep a key it saw pressed and never saw released as held, and
//!   take the next real press of it for a repeat;
//! - a key the program was sent would start repeating into a field.
//!
//! [`App::on_raw_key_event`]: crate::App::on_raw_key_event

use winit::keyboard::{KeyCode, PhysicalKey};

use crate::key_record::{KeyRecord, KeyRepeat, KeyTransition};
use crate::paste::FocusedWidget;

/// What the application wants done with a keypad key pressed while no text
/// field has focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum KeypadKeyUse {
    /// Deliver it to [`App::on_raw_key_event`](crate::App::on_raw_key_event).
    #[default]
    Raw,
    /// The application's own interface has the keyboard: hand it to egui as an
    /// ordinary key.
    Interface,
}

/// Where a key event the windowing layer can intercept goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyDelivery {
    /// To the application, past egui.
    Raw,
    /// To egui, as every other key.
    Egui,
}

/// The keypad keystrokes of one window that egui was given the press of and
/// has not been given the release of.
#[derive(Debug, Default)]
pub struct KeypadKeystrokes {
    with_egui: Vec<KeyCode>,
}

impl KeypadKeystrokes {
    /// Decide where `record`, a key event about to be intercepted, goes.
    ///
    /// Only a keypad key ever goes to egui. Its first press does when a text
    /// field has focus or the application claims it for its interface
    /// (`key_use`, asked only when no field settles it). Its repeats and its
    /// release go where its press went; those of a press this window never
    /// saw are raw.
    ///
    /// Nothing is forgotten on a focus loss: a release winit makes up for it
    /// still has to reach egui, and the next press of the key decides afresh.
    pub(crate) fn deliver(
        &mut self,
        record: &KeyRecord,
        focus: FocusedWidget,
        key_use: impl FnOnce() -> KeypadKeyUse,
    ) -> KeyDelivery {
        let PhysicalKey::Code(key) = record.physical_key else {
            return KeyDelivery::Raw;
        };
        if !is_keypad_key(key) {
            return KeyDelivery::Raw;
        }
        match (record.transition, record.repeat) {
            (KeyTransition::Press, KeyRepeat::First) => {
                self.forget(key);
                if focus == FocusedWidget::TextField || key_use() == KeypadKeyUse::Interface {
                    self.with_egui.push(key);
                    KeyDelivery::Egui
                } else {
                    KeyDelivery::Raw
                }
            }
            (KeyTransition::Press, KeyRepeat::Repeat) => {
                if self.with_egui.contains(&key) {
                    KeyDelivery::Egui
                } else {
                    KeyDelivery::Raw
                }
            }
            (KeyTransition::Release, _) => self.forget(key),
        }
    }

    /// Note a press that was handed to egui without asking [`Self::deliver`],
    /// so that the rest of its keystroke follows it there.
    pub(crate) fn note_given_to_egui(&mut self, record: &KeyRecord) {
        if let PhysicalKey::Code(key) = record.physical_key
            && is_keypad_key(key)
            && record.transition == KeyTransition::Press
            && !self.with_egui.contains(&key)
        {
            self.with_egui.push(key);
        }
    }

    /// Forget the keystroke of `key`, and say where it was going.
    fn forget(&mut self, key: KeyCode) -> KeyDelivery {
        let before = self.with_egui.len();
        self.with_egui.retain(|held| *held != key);
        if self.with_egui.len() == before {
            KeyDelivery::Raw
        } else {
            KeyDelivery::Egui
        }
    }
}

/// Whether `key` is a keypad digit, operator or Enter.
pub const fn is_keypad_key(key: KeyCode) -> bool {
    matches!(
        key,
        KeyCode::NumpadDivide
            | KeyCode::NumpadMultiply
            | KeyCode::NumpadSubtract
            | KeyCode::NumpadAdd
            | KeyCode::NumpadEnter
            | KeyCode::NumpadEqual
            | KeyCode::NumpadComma
            | KeyCode::NumpadDecimal
            | KeyCode::NumpadStar
            | KeyCode::Numpad0
            | KeyCode::Numpad1
            | KeyCode::Numpad2
            | KeyCode::Numpad3
            | KeyCode::Numpad4
            | KeyCode::Numpad5
            | KeyCode::Numpad6
            | KeyCode::Numpad7
            | KeyCode::Numpad8
            | KeyCode::Numpad9
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key_record::{EmittedEvents, EventIndex, KeyOrigin};
    use crate::modifier_tracker::SideModifiers;
    use winit::keyboard::{Key, KeyLocation};

    const PRESS: (KeyTransition, KeyRepeat) = (KeyTransition::Press, KeyRepeat::First);
    const REPEAT: (KeyTransition, KeyRepeat) = (KeyTransition::Press, KeyRepeat::Repeat);
    const RELEASE: (KeyTransition, KeyRepeat) = (KeyTransition::Release, KeyRepeat::First);

    fn record(key: KeyCode, (transition, repeat): (KeyTransition, KeyRepeat)) -> KeyRecord {
        KeyRecord {
            physical_key: PhysicalKey::Code(key),
            location: KeyLocation::Numpad,
            logical_key: Key::Character("5".into()),
            key_without_modifiers: Key::Character("5".into()),
            text: Some("5".into()),
            text_with_all_modifiers: Some("5".into()),
            transition,
            repeat,
            origin: KeyOrigin::Physical,
            sides: SideModifiers::default(),
            emitted: EmittedEvents::default(),
            queued_at: EventIndex::new(0),
        }
    }

    /// Where `stroke` of `key` goes with `focus` and an application that
    /// answers `key_use`.
    fn deliver(
        keystrokes: &mut KeypadKeystrokes,
        key: KeyCode,
        stroke: (KeyTransition, KeyRepeat),
        focus: FocusedWidget,
        key_use: KeypadKeyUse,
    ) -> KeyDelivery {
        keystrokes.deliver(&record(key, stroke), focus, || key_use)
    }

    #[test]
    fn a_keypad_press_goes_to_whatever_has_the_keyboard() {
        use FocusedWidget::{Other, TextField};
        use KeypadKeyUse::{Interface, Raw};
        for key in [
            KeyCode::Numpad5,
            KeyCode::NumpadEnter,
            KeyCode::NumpadAdd,
            KeyCode::NumpadDecimal,
        ] {
            for (focus, key_use, expected) in [
                (Other, Raw, KeyDelivery::Raw),
                (Other, Interface, KeyDelivery::Egui),
                (TextField, Raw, KeyDelivery::Egui),
                (TextField, Interface, KeyDelivery::Egui),
            ] {
                let mut keystrokes = KeypadKeystrokes::default();
                assert_eq!(
                    deliver(&mut keystrokes, key, PRESS, focus, key_use),
                    expected,
                    "{key:?} {focus:?} {key_use:?}"
                );
            }
        }
    }

    #[test]
    fn other_intercepted_keys_are_raw_whoever_has_the_keyboard() {
        for key in [
            KeyCode::PrintScreen,
            KeyCode::Pause,
            KeyCode::ContextMenu,
            KeyCode::MediaPlayPause,
            KeyCode::AudioVolumeUp,
        ] {
            for stroke in [PRESS, REPEAT, RELEASE] {
                assert_eq!(
                    deliver(
                        &mut KeypadKeystrokes::default(),
                        key,
                        stroke,
                        FocusedWidget::TextField,
                        KeypadKeyUse::Interface,
                    ),
                    KeyDelivery::Raw,
                    "{key:?} {stroke:?}"
                );
            }
        }
    }

    /// The field closes with the key down: egui still gets the release, or it
    /// would hold the key as pressed.
    #[test]
    fn a_key_pressed_in_a_field_stays_with_egui_after_the_field_closes() {
        let mut keystrokes = KeypadKeystrokes::default();
        let mut enter = |stroke, focus| {
            deliver(
                &mut keystrokes,
                KeyCode::NumpadEnter,
                stroke,
                focus,
                KeypadKeyUse::Raw,
            )
        };
        assert_eq!(enter(PRESS, FocusedWidget::TextField), KeyDelivery::Egui);
        assert_eq!(enter(REPEAT, FocusedWidget::Other), KeyDelivery::Egui);
        assert_eq!(enter(RELEASE, FocusedWidget::Other), KeyDelivery::Egui);
        // The keystroke is over: the next one is the terminal's.
        for stroke in [PRESS, REPEAT, RELEASE] {
            assert_eq!(enter(stroke, FocusedWidget::Other), KeyDelivery::Raw);
        }
    }

    /// The field opens with the key down: nothing of the keystroke is typed
    /// into it.
    #[test]
    fn a_key_pressed_in_the_terminal_stays_raw_after_a_field_opens() {
        let mut keystrokes = KeypadKeystrokes::default();
        let mut five = |stroke, focus| {
            deliver(
                &mut keystrokes,
                KeyCode::Numpad5,
                stroke,
                focus,
                KeypadKeyUse::Raw,
            )
        };
        assert_eq!(five(PRESS, FocusedWidget::Other), KeyDelivery::Raw);
        assert_eq!(five(REPEAT, FocusedWidget::TextField), KeyDelivery::Raw);
        assert_eq!(five(RELEASE, FocusedWidget::TextField), KeyDelivery::Raw);
        assert_eq!(five(PRESS, FocusedWidget::TextField), KeyDelivery::Egui);
    }

    /// A release can be lost to another window, so a press never inherits
    /// where the last one went.
    #[test]
    fn a_press_decides_afresh_after_a_lost_release() {
        let mut keystrokes = KeypadKeystrokes::default();
        let mut five = |stroke, focus| {
            deliver(
                &mut keystrokes,
                KeyCode::Numpad5,
                stroke,
                focus,
                KeypadKeyUse::Raw,
            )
        };
        assert_eq!(five(PRESS, FocusedWidget::TextField), KeyDelivery::Egui);
        assert_eq!(five(PRESS, FocusedWidget::Other), KeyDelivery::Raw);
        assert_eq!(five(RELEASE, FocusedWidget::Other), KeyDelivery::Raw);
    }

    /// Keypad 0 is Insert with Num Lock off, and a Shift + Insert the
    /// application has a binding for reaches egui by the paste path.
    #[test]
    fn a_press_egui_was_given_another_way_is_released_to_egui() {
        let mut keystrokes = KeypadKeystrokes::default();
        keystrokes.note_given_to_egui(&record(KeyCode::Numpad0, PRESS));
        keystrokes.note_given_to_egui(&record(KeyCode::Insert, PRESS));
        let mut released = |key| {
            deliver(
                &mut keystrokes,
                key,
                RELEASE,
                FocusedWidget::Other,
                KeypadKeyUse::Raw,
            )
        };
        assert_eq!(released(KeyCode::Numpad0), KeyDelivery::Egui);
        assert_eq!(released(KeyCode::Numpad0), KeyDelivery::Raw);
        assert_eq!(released(KeyCode::Insert), KeyDelivery::Raw);
    }

    #[test]
    fn two_keys_held_at_once_keep_their_own_destinations() {
        use FocusedWidget::{Other, TextField};
        let mut keystrokes = KeypadKeystrokes::default();
        let mut raw_app =
            |key, stroke, focus| deliver(&mut keystrokes, key, stroke, focus, KeypadKeyUse::Raw);
        raw_app(KeyCode::Numpad1, PRESS, Other);
        raw_app(KeyCode::Numpad2, PRESS, TextField);
        assert_eq!(
            raw_app(KeyCode::Numpad1, RELEASE, TextField),
            KeyDelivery::Raw
        );
        assert_eq!(raw_app(KeyCode::Numpad2, RELEASE, Other), KeyDelivery::Egui);
    }

    /// The application is asked about a press that no text field settles, and
    /// about nothing else.
    #[test]
    fn the_application_is_asked_only_about_a_press_outside_a_field() {
        use FocusedWidget::{Other, TextField};
        for (key, stroke, focus, expected) in [
            (KeyCode::Numpad5, PRESS, Other, 1),
            (KeyCode::Numpad5, PRESS, TextField, 0),
            (KeyCode::Numpad5, REPEAT, Other, 0),
            (KeyCode::Numpad5, RELEASE, Other, 0),
            (KeyCode::PrintScreen, PRESS, Other, 0),
        ] {
            let mut asked = 0;
            KeypadKeystrokes::default().deliver(&record(key, stroke), focus, || {
                asked += 1;
                KeypadKeyUse::Raw
            });
            assert_eq!(asked, expected, "{key:?} {stroke:?} {focus:?}");
        }
    }
}
