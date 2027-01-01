// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The frame's events, read as keys of hints mode.
//!
//! A letter comes from a text event, so that the keyboard layout and a
//! composed character are honoured. The key press just before it says whether
//! Shift was down and whether this is a repeat. Text with no press before it
//! was carried over from an earlier frame: it is a first press without Shift.

use egui::{Event, Key, Modifiers};

use super::{HintInput, HintKey, HintPress, HintShift};

/// A key press that the next text event belongs to.
#[derive(Debug, Clone, Copy)]
struct Press {
    shift: HintShift,
    kind: HintPress,
    physical: Option<Key>,
    typing: Typing,
}

/// Whether a press can type a letter.
#[derive(Debug, Clone, Copy)]
enum Typing {
    Text,
    /// A modifier other than Shift was down, so it is a command and not a
    /// letter.
    Chord,
}

const fn typing_of(modifiers: Modifiers) -> Typing {
    if modifiers.alt || modifiers.ctrl || modifiers.mac_cmd || modifiers.command {
        Typing::Chord
    } else {
        Typing::Text
    }
}

/// Take every keyboard event out of this frame and answer with the keys of
/// hints mode among them. Left in, they would reach whatever reads them later
/// in the frame.
pub(super) fn take_inputs(input: &mut egui::InputState) -> Vec<HintInput> {
    let inputs = read_inputs(&input.events);
    input.events.retain(|event| !is_keyboard_event(event));
    inputs
}

const fn is_keyboard_event(event: &Event) -> bool {
    matches!(
        event,
        Event::Key { .. }
            | Event::Text(_)
            | Event::Paste(_)
            | Event::Copy
            | Event::Cut
            | Event::Ime(_)
    )
}

fn read_inputs(events: &[Event]) -> Vec<HintInput> {
    let mut inputs = Vec::new();
    let mut last: Option<Press> = None;
    for event in events {
        match event {
            Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat,
                modifiers,
            } => {
                let press = Press {
                    shift: if modifiers.shift {
                        HintShift::Down
                    } else {
                        HintShift::Up
                    },
                    kind: if *repeat {
                        HintPress::Repeat
                    } else {
                        HintPress::First
                    },
                    physical: *physical_key,
                    typing: typing_of(*modifiers),
                };
                last = Some(press);
                let named = match key {
                    Key::Escape => Some(HintKey::Escape),
                    Key::Enter => Some(HintKey::Enter),
                    Key::Backspace => Some(HintKey::Backspace),
                    _ => None,
                };
                if let (Some(key), Typing::Text) = (named, press.typing) {
                    inputs.push(HintInput {
                        key,
                        press: press.kind,
                    });
                }
            }
            Event::Key { pressed: false, .. } => last = None,
            Event::Text(text) => {
                let press = last.take();
                inputs.extend(text.chars().filter_map(|typed| letter(typed, press)));
            }
            _ => {}
        }
    }
    inputs
}

/// The letter that `typed` is, if any. A letter that is not ASCII is replaced
/// by the one at the key's physical position, so that tags can be typed on a
/// layout without Latin letters.
fn letter(typed: char, press: Option<Press>) -> Option<HintInput> {
    if matches!(
        press,
        Some(Press {
            typing: Typing::Chord,
            ..
        })
    ) {
        return None;
    }
    let letter = if typed.is_ascii_alphabetic() {
        typed
    } else if !typed.is_ascii() && typed.is_alphabetic() {
        latin_letter(press?.physical?)?
    } else {
        return None;
    };
    let shift = press.map_or(HintShift::Up, |press| press.shift);
    Some(HintInput {
        key: HintKey::Letter(letter, shift),
        press: press.map_or(HintPress::First, |press| press.kind),
    })
}

/// The Latin letter `key` is named after, if it is a letter key.
fn latin_letter(key: Key) -> Option<char> {
    let mut name = key.name().chars();
    let first = name.next().filter(char::is_ascii_alphabetic)?;
    name.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: Key, modifiers: Modifiers, repeat: bool) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat,
            modifiers,
        }
    }

    fn release(key: Key) -> Event {
        Event::Key {
            key,
            physical_key: Some(key),
            pressed: false,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn text(typed: &str) -> Event {
        Event::Text(typed.to_owned())
    }

    fn letters(events: &[Event]) -> Vec<(char, HintShift, HintPress)> {
        read_inputs(events)
            .into_iter()
            .map(|input| match input.key {
                HintKey::Letter(letter, shift) => (letter, shift, input.press),
                other => panic!("not a letter: {other:?}"),
            })
            .collect()
    }

    const UP: HintShift = HintShift::Up;
    const DOWN: HintShift = HintShift::Down;
    const FIRST: HintPress = HintPress::First;

    #[test]
    fn shift_is_read_from_the_press_and_not_from_the_case() {
        // Caps Lock types a capital with Shift up.
        let caps = [press(Key::A, Modifiers::NONE, false), text("A")];
        assert_eq!(letters(&caps), [('A', UP, FIRST)]);
        // Caps Lock and Shift type a small letter with Shift down.
        let shifted = [press(Key::A, Modifiers::SHIFT, false), text("a")];
        assert_eq!(letters(&shifted), [('a', DOWN, FIRST)]);
    }

    #[test]
    fn a_letter_that_is_not_ascii_is_the_one_at_the_keys_position() {
        let cyrillic = [press(Key::F, Modifiers::SHIFT, false), text("\u{430}")];
        assert_eq!(letters(&cyrillic), [('F', DOWN, FIRST)]);
        // A key that is not a letter position has no Latin letter.
        let semicolon = [
            press(Key::Semicolon, Modifiers::NONE, false),
            text("\u{436}"),
        ];
        assert_eq!(letters(&semicolon), []);
        // Nor does a letter that no key press came with.
        assert_eq!(letters(&[text("\u{430}")]), []);
        // ASCII is taken as typed, wherever its key is.
        let azerty = [press(Key::Q, Modifiers::NONE, false), text("a")];
        assert_eq!(letters(&azerty), [('a', UP, FIRST)]);
        let digit = [press(Key::Num1, Modifiers::NONE, false), text("1")];
        assert_eq!(letters(&digit), []);
    }

    #[test]
    fn carried_text_is_a_first_press_without_shift() {
        let events = [
            text("a"),
            text("S"),
            press(Key::D, Modifiers::SHIFT, false),
            text("D"),
        ];
        assert_eq!(
            letters(&events),
            [('a', UP, FIRST), ('S', UP, FIRST), ('D', DOWN, FIRST)]
        );
        // A release ends the press's claim on later text.
        let after = [
            press(Key::D, Modifiers::SHIFT, false),
            release(Key::D),
            text("f"),
        ];
        assert_eq!(letters(&after), [('f', UP, FIRST)]);
    }

    #[test]
    fn a_held_key_repeats() {
        let held = [press(Key::A, Modifiers::NONE, true), text("a")];
        assert_eq!(letters(&held), [('a', UP, HintPress::Repeat)]);
    }

    #[test]
    fn a_chord_types_nothing() {
        for modifiers in [Modifiers::ALT, Modifiers::CTRL, Modifiers::MAC_CMD] {
            let letter = [press(Key::A, modifiers, false), text("a")];
            assert_eq!(read_inputs(&letter), [], "{modifiers:?}");
            for key in [Key::Escape, Key::Enter, Key::Backspace] {
                assert_eq!(read_inputs(&[press(key, modifiers, false)]), []);
            }
        }
    }

    #[test]
    fn the_named_keys_are_read() {
        let events = [
            press(Key::Escape, Modifiers::NONE, false),
            press(Key::Enter, Modifiers::NONE, true),
            press(Key::Backspace, Modifiers::SHIFT, false),
            press(Key::Tab, Modifiers::NONE, false),
        ];
        let read: Vec<_> = read_inputs(&events)
            .into_iter()
            .map(|input| (input.key, input.press))
            .collect();
        assert_eq!(
            read,
            [
                (HintKey::Escape, FIRST),
                (HintKey::Enter, HintPress::Repeat),
                (HintKey::Backspace, FIRST),
            ]
        );
    }
}
