// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The key-event encoder, driven by the golden vectors.
//!
//! This module hands every key vector straight to
//! [`KeyEvent::encode`](freminal_terminal_emulator::input::KeyEvent::encode): the
//! mapping from the model to a `KeyEvent` is pure data, with none of the GUI's
//! call-site rules. The GUI crate runs the same vectors through its real key path.
//! The encoder has its own lists, governed by the same ratchet, so that moving a
//! vector from a wrong answer to the right one is a visible change to them.
//!
//! Vectors that call `to_payload` directly are not key events; they run through
//! [`run_direct`] against [`DIRECT_DEVIATIONS`].

use freminal_common::buffer_states::modes::decanm::Decanm;
use freminal_terminal_emulator::input::{
    EncodeModes, FunctionKeyNumber, FunctionalKey, KeyEvent as EncoderEvent, KeyEventType, KeyId,
    KeyModifiers, KeySide, KeypadKey, MediaKey, ModifierKey as EncoderModifier,
    TerminalInputPayload, TextKey as EncoderTextKey,
};

use freminal_terminal_emulator::test_support::kitty_key_vectors::model::{
    EventKind, Key, KeyEvent, Keypad, Media, Modes, ModifierKey, Mods, Named, Outcome, Side,
    Subject, Vector, Vt52Mode,
};
use freminal_terminal_emulator::test_support::kitty_key_vectors::ratchet::{
    AcceptedDivergence, KnownDeviation, OpenQuestion, UnrepresentableKey, known, open,
};

/// Key vectors the encoder gets wrong, each pinned to the bytes it produces.
pub const ENCODER_DEVIATIONS: &[KnownDeviation] = &[
    known("A11/f4|8", "B5", b"\x1b[97:65:97;2u"),
    known("A12/f4|8|16", "B5", b"\x1b[97:65:97;2;65u"),
    known("A28/f1|4", "B6", b"\x1b[97;5u"),
    known("A28/f4", "B6", b"\x01"),
    known("A36/f1|4", "B1", b"A"),
    known("A47/f8|16", "B4", b"\x1b[97;2;65u"),
    known("A52/f8|16", "B4", b"\x1b[33;1;33u"),
    known("A53/f4|8", "B4", b"\x1b[33u"),
    known("A56/f1|4", "B7", b""),
    known("A57/f1|4", "B7", b"\x1b[93;5u"),
    known("U05/f4|8", "B4", b"\x1b[233;2u"),
    known("U06/f4|8", "B5", b"\x1b[233u"),
    known("U07/f1|4", "B4", b"\x1b[99;5u"),
    known("U08/f4|8/f4|8", "B5", b"\x1b[1089u"),
    known("U12/f8|16", "B4", b"\x1b[20320;1;20320u"),
    known("U14/f8|16", "B4", b"\x1b[128512;1;128512u"),
    known(
        "U15/f8|16",
        "TEXT-MULTICHAR",
        b"\x1b[97;1;97:98u\x1b[98;1;97:98u",
    ),
    known("X01/f1|2|4|8|16", "B5", b"\x1b[97:65:97;2;65u"),
    known("X04/f1|2|4|8|16", "B4", b"\x1b[33;1;33u"),
    known("X08/f1|2|4|8|16", "B1", b"\x1b[97;1;97u"),
];

/// Key vectors whose right answer is an open question, pinned to the encoder's bytes.
pub const ENCODER_OPEN: &[OpenQuestion] = &[
    open(
        "C01.v/f0",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"\x16",
    ),
    open(
        "C01.v/f1",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"\x1b[118;5u",
    ),
    open(
        "C01.v/f8",
        "Q15",
        "the paste shortcut consumes Ctrl+V (today) or the key reaches the application as Ctrl+V under the active encoding",
        b"\x1b[118;5u",
    ),
    open(
        "L01/CapsLock/f8",
        "Q12",
        "`CSI 57358;65 u` (the lock bit set) or `CSI 57358 u`",
        b"\x1b[57358;65u",
    ),
    open(
        "U13/f8",
        "Q7",
        "`CSI 20320 u` (today), a key-number-0 form, or the text bytes",
        b"\x1b[20320u",
    ),
];

/// The policies the specification permits, pinned to the bytes the encoder
/// produces for them.
pub const ENCODER_ACCEPTED: &[AcceptedDivergence] = &[];

/// Key vectors the encoder cannot be given at all.
pub const ENCODER_UNREPRESENTABLE: &[UnrepresentableKey] = &[];

/// Direct-call vectors the encoder gets wrong, each pinned to the bytes it
/// produces.
pub const DIRECT_DEVIATIONS: &[KnownDeviation] = &[
    known("A19/enc/f8", "N2", b"\x1b[97u"),
    known("A19/enc/f1", "N2", b"\x1b[97u"),
    known("E04/enc/f1", "B9", b"\x1b[13u"),
    known("E04/enc/f8", "B9", b"\x1b[13u"),
    known("E07.Tab.E04/enc/f1", "B9", b"\x1b[9u"),
    known("E07.Tab.E04/enc/f8", "B9", b"\x1b[9u"),
    known("E07.Backspace.E04/enc/f1", "B9", b"\x1b[127u"),
    known("E07.Backspace.E04/enc/f8", "B9", b"\x1b[127u"),
    known("L02/enc.CapsLock/f1", "N3", b"\x1b[57358u"),
    known("L02/enc.ScrollLock/f1", "N3", b"\x1b[57359u"),
    known("L02/enc.NumLock/f1", "N3", b"\x1b[57360u"),
    known("L02/enc.LeftShift/f1", "N3", b"\x1b[57441u"),
];

/// The vectors that call the encoder directly: the ones [`run_direct`] runs.
pub fn direct_vectors(vectors: Vec<Vector>) -> Vec<Vector> {
    vectors
        .into_iter()
        .filter(|vector| matches!(vector.subject, Subject::Encoder(..)))
        .collect()
}

/// The vectors that are key events: the ones the encoder runs.
pub fn key_vectors(vectors: Vec<Vector>) -> Vec<Vector> {
    vectors
        .into_iter()
        .filter(|vector| matches!(vector.subject, Subject::Key(_)))
        .collect()
}

const fn key_modifiers(mods: Mods) -> KeyModifiers {
    KeyModifiers {
        shift: mods.has(Mods::SHIFT),
        ctrl: mods.has(Mods::CTRL),
        alt: mods.has(Mods::ALT),
        super_key: mods.has(Mods::SUPER),
        hyper: mods.has(Mods::HYPER),
        meta: mods.has(Mods::META),
        caps_lock: mods.has(Mods::CAPS),
        num_lock: mods.has(Mods::NUM),
    }
}

const fn event_type(kind: EventKind) -> KeyEventType {
    match kind {
        EventKind::Press => KeyEventType::Press,
        EventKind::Repeat => KeyEventType::Repeat,
        EventKind::Release => KeyEventType::Release,
    }
}

const fn named_key(named: Named) -> FunctionalKey {
    match named {
        Named::Enter => FunctionalKey::Enter,
        Named::Tab => FunctionalKey::Tab,
        Named::Backspace => FunctionalKey::Backspace,
        Named::Escape => FunctionalKey::Escape,
        Named::Up => FunctionalKey::Up,
        Named::Down => FunctionalKey::Down,
        Named::Left => FunctionalKey::Left,
        Named::Right => FunctionalKey::Right,
        Named::Home => FunctionalKey::Home,
        Named::End => FunctionalKey::End,
        Named::Insert => FunctionalKey::Insert,
        Named::Delete => FunctionalKey::Delete,
        Named::PageUp => FunctionalKey::PageUp,
        Named::PageDown => FunctionalKey::PageDown,
        Named::Menu => FunctionalKey::Menu,
        Named::PrintScreen => FunctionalKey::PrintScreen,
        Named::Pause => FunctionalKey::Pause,
        Named::CapsLock => FunctionalKey::CapsLock,
        Named::NumLock => FunctionalKey::NumLock,
        Named::ScrollLock => FunctionalKey::ScrollLock,
    }
}

/// The keypad key, or `None` for a digit past 9.
const fn keypad_key(keypad: Keypad) -> Option<KeypadKey> {
    Some(match keypad {
        Keypad::Digit(0) => KeypadKey::Digit0,
        Keypad::Digit(1) => KeypadKey::Digit1,
        Keypad::Digit(2) => KeypadKey::Digit2,
        Keypad::Digit(3) => KeypadKey::Digit3,
        Keypad::Digit(4) => KeypadKey::Digit4,
        Keypad::Digit(5) => KeypadKey::Digit5,
        Keypad::Digit(6) => KeypadKey::Digit6,
        Keypad::Digit(7) => KeypadKey::Digit7,
        Keypad::Digit(8) => KeypadKey::Digit8,
        Keypad::Digit(9) => KeypadKey::Digit9,
        Keypad::Digit(_) => return None,
        Keypad::Decimal => KeypadKey::Decimal,
        Keypad::Divide => KeypadKey::Divide,
        Keypad::Multiply => KeypadKey::Multiply,
        Keypad::Subtract => KeypadKey::Subtract,
        Keypad::Add => KeypadKey::Add,
        Keypad::Enter => KeypadKey::Enter,
        Keypad::Equal => KeypadKey::Equal,
        Keypad::Separator => KeypadKey::Separator,
        Keypad::Up => KeypadKey::Up,
        Keypad::PageUp => KeypadKey::PageUp,
        Keypad::PageDown => KeypadKey::PageDown,
        Keypad::Home => KeypadKey::Home,
        Keypad::End => KeypadKey::End,
        Keypad::Insert => KeypadKey::Insert,
        Keypad::Delete => KeypadKey::Delete,
        Keypad::Begin => KeypadKey::Begin,
    })
}

const fn media_key(media: Media) -> MediaKey {
    match media {
        Media::Play => MediaKey::Play,
        Media::Pause => MediaKey::Pause,
        Media::PlayPause => MediaKey::PlayPause,
        Media::Reverse => MediaKey::Reverse,
        Media::FastForward => MediaKey::FastForward,
        Media::Rewind => MediaKey::Rewind,
        Media::Stop => MediaKey::Stop,
        Media::TrackNext => MediaKey::TrackNext,
        Media::TrackPrevious => MediaKey::TrackPrevious,
        Media::Record => MediaKey::Record,
        Media::VolumeDown => MediaKey::LowerVolume,
        Media::VolumeUp => MediaKey::RaiseVolume,
        Media::Mute => MediaKey::MuteVolume,
    }
}

const fn modifier_key(modifier: ModifierKey, side: Side) -> EncoderModifier {
    let side = match side {
        Side::Left => KeySide::Left,
        Side::Right => KeySide::Right,
    };
    match modifier {
        ModifierKey::Shift => EncoderModifier::Shift(side),
        ModifierKey::Control => EncoderModifier::Control(side),
        ModifierKey::Alt => EncoderModifier::Alt(side),
        ModifierKey::Super => EncoderModifier::Super(side),
        ModifierKey::Hyper => EncoderModifier::Hyper(side),
        ModifierKey::Meta => EncoderModifier::Meta(side),
        ModifierKey::IsoLevel3 => EncoderModifier::IsoLevel3Shift,
        ModifierKey::IsoLevel5 => EncoderModifier::IsoLevel5Shift,
    }
}

/// The key identity for `key`, or why the encoder cannot be given it.
fn key_id(key: Key, mods: Mods) -> Result<KeyId, &'static str> {
    Ok(match key {
        Key::Text(text) => KeyId::Text(EncoderTextKey {
            unshifted: text.unshifted,
            shifted: (mods.has(Mods::SHIFT) && text.shifted != text.unshifted)
                .then_some(text.shifted),
            base_layout: (text.physical != text.unshifted).then_some(text.physical),
        }),
        Key::Named(named) => KeyId::Functional(named_key(named)),
        Key::Function(n) => KeyId::Functional(FunctionalKey::F(
            FunctionKeyNumber::new(n).ok_or("the function key number is outside 1 to 35")?,
        )),
        Key::Keypad(keypad) => KeyId::Functional(FunctionalKey::Keypad(
            keypad_key(keypad).ok_or("the keypad digit is outside 0 to 9")?,
        )),
        Key::Modifier(modifier, side) => {
            KeyId::Functional(FunctionalKey::Modifier(modifier_key(modifier, side)))
        }
        Key::Media(media) => KeyId::Functional(FunctionalKey::Media(media_key(media))),
        Key::PureText => KeyId::PureText,
    })
}

/// The encoder's view of a model event, or why it has none.
pub fn encoder_event(event: &KeyEvent) -> Result<EncoderEvent, &'static str> {
    Ok(EncoderEvent {
        key: key_id(event.key, event.mods)?,
        mods: key_modifiers(event.mods),
        event: event_type(event.event),
        text: (!event.text.is_empty()).then(|| event.text.into()),
    })
}

/// The encoder's view of a model's modes.
pub const fn encode_modes(modes: &Modes) -> EncodeModes {
    EncodeModes {
        cursor_key_app_mode: modes.decckm,
        keypad_app_mode: modes.keypad,
        modify_other_keys: modes.modify_other_keys,
        application_escape_key: modes.application_escape_key,
        backarrow_sends_bs: modes.decbkm,
        line_feed_mode: modes.lnm,
        s8c1t: modes.s8c1t,
        kitty_keyboard_flags: modes.kitty_flags,
        meta_sends_escape: modes.meta_sends_escape,
        vt52: match modes.vt52 {
            Vt52Mode::Off => Decanm::Ansi,
            Vt52Mode::On => Decanm::Vt52,
        },
    }
}

/// What `vector` produces through [`EncoderEvent::encode`].
///
/// A vector that is not a key event has no encoder outcome and is reported as
/// unrepresentable.
pub fn run(vector: &Vector) -> Outcome {
    let Subject::Key(event) = &vector.subject else {
        return Outcome::Unrepresentable("the vector calls the encoder directly");
    };
    match encoder_event(event) {
        Ok(event) => Outcome::Bytes(match event.encode(&encode_modes(&vector.modes)) {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        }),
        Err(reason) => Outcome::Unrepresentable(reason),
    }
}

/// What a vector that calls the encoder directly produces.
///
/// A key event has no direct call and is reported as unrepresentable.
pub fn run_direct(vector: &Vector) -> Outcome {
    let Subject::Encoder(input, meta) = &vector.subject else {
        return Outcome::Unrepresentable("the vector is a key event, not a direct encoder call");
    };
    let modes = &vector.modes;
    Outcome::Bytes(
        match input.to_payload(
            modes.decckm,
            modes.modify_other_keys,
            modes.application_escape_key,
            modes.decbkm,
            modes.lnm,
            modes.kitty_flags,
            modes.s8c1t,
            meta,
        ) {
            TerminalInputPayload::Single(byte) => vec![byte],
            TerminalInputPayload::Many(bytes) => bytes.to_vec(),
            TerminalInputPayload::Owned(bytes) => bytes,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use freminal_terminal_emulator::test_support::kitty_key_vectors::model::{
        Expect, Source, TextKey,
    };

    const A_KEY: TextKey = TextKey {
        unshifted: 'a',
        shifted: 'A',
        physical: 'a',
    };

    fn mapped(key: Key, mods: Mods, text: &'static str) -> EncoderEvent {
        encoder_event(&KeyEvent::press(key, mods).text(text)).expect("representable")
    }

    #[test]
    fn the_shifted_key_is_given_only_while_shift_is_held() {
        let with_shift = mapped(Key::Text(A_KEY), Mods::SHIFT, "A");
        let without = mapped(Key::Text(A_KEY), Mods::NONE, "a");
        assert_eq!(
            with_shift.key,
            KeyId::Text(EncoderTextKey {
                unshifted: 'a',
                shifted: Some('A'),
                base_layout: None,
            })
        );
        assert_eq!(
            without.key,
            KeyId::Text(EncoderTextKey {
                unshifted: 'a',
                shifted: None,
                base_layout: None,
            })
        );
    }

    #[test]
    fn the_shifted_key_is_omitted_when_it_equals_the_key() {
        let key = TextKey {
            unshifted: ' ',
            shifted: ' ',
            physical: ' ',
        };
        let event = mapped(Key::Text(key), Mods::SHIFT, " ");
        assert!(matches!(
            event.key,
            KeyId::Text(EncoderTextKey { shifted: None, .. })
        ));
    }

    #[test]
    fn the_base_layout_key_is_given_only_when_it_differs() {
        let cyrillic = TextKey {
            unshifted: 'с',
            shifted: 'С',
            physical: 'c',
        };
        let event = mapped(Key::Text(cyrillic), Mods::NONE, "с");
        assert!(matches!(
            event.key,
            KeyId::Text(EncoderTextKey {
                base_layout: Some('c'),
                ..
            })
        ));
        let event = mapped(Key::Text(A_KEY), Mods::NONE, "a");
        assert!(matches!(
            event.key,
            KeyId::Text(EncoderTextKey {
                base_layout: None,
                ..
            })
        ));
    }

    #[test]
    fn empty_text_is_no_text_and_every_modifier_bit_is_kept() {
        let all = Mods::SHIFT
            .with(Mods::ALT)
            .with(Mods::CTRL)
            .with(Mods::SUPER)
            .with(Mods::HYPER)
            .with(Mods::META)
            .with(Mods::CAPS)
            .with(Mods::NUM);
        let event = mapped(Key::Text(A_KEY), all, "");
        assert_eq!(event.text, None);
        assert_eq!(
            event.mods,
            KeyModifiers {
                shift: true,
                ctrl: true,
                alt: true,
                super_key: true,
                hyper: true,
                meta: true,
                caps_lock: true,
                num_lock: true,
            }
        );
    }

    #[test]
    fn a_function_key_outside_the_protocol_range_is_unrepresentable() {
        assert!(encoder_event(&KeyEvent::press(Key::Function(36), Mods::NONE)).is_err());
        assert!(encoder_event(&KeyEvent::press(Key::Function(35), Mods::NONE)).is_ok());
    }

    #[test]
    fn the_modes_carry_over_field_for_field() {
        let modes = Modes::DEFAULT
            .flags(9)
            .decckm_set()
            .keypad_application()
            .decbkm_set()
            .lnm_set()
            .modify_other_keys(2)
            .application_escape_key()
            .vt52();
        let mapped = encode_modes(&modes);
        assert_eq!(mapped.kitty_keyboard_flags, 9);
        assert_eq!(mapped.modify_other_keys, 2);
        assert_eq!(mapped.vt52, Decanm::Vt52);
        assert_eq!(mapped.cursor_key_app_mode, modes.decckm);
        assert_eq!(mapped.keypad_app_mode, modes.keypad);
        assert_eq!(mapped.backarrow_sends_bs, modes.decbkm);
        assert_eq!(mapped.line_feed_mode, modes.lnm);
        assert_eq!(mapped.application_escape_key, modes.application_escape_key);
        assert_eq!(mapped.meta_sends_escape, modes.meta_sends_escape);
        assert_eq!(mapped.s8c1t, modes.s8c1t);
    }

    #[test]
    fn a_vector_that_calls_the_encoder_directly_is_not_a_key_event() {
        use freminal_terminal_emulator::input::{KeyEventMeta, TerminalInput};
        let direct = Vector::encoder(
            "T1",
            TerminalInput::Ascii(b'a'),
            KeyEventMeta::PRESS,
            Modes::DEFAULT,
            Expect::Bytes(b"a".to_vec()),
            Source::Spec,
        );
        assert!(matches!(run(&direct), Outcome::Unrepresentable(_)));
        assert!(key_vectors(vec![direct.clone()]).is_empty());
        assert_eq!(direct_vectors(vec![direct.clone()]).len(), 1);
        assert_eq!(run_direct(&direct), Outcome::Bytes(b"a".to_vec()));
    }

    #[test]
    fn a_key_event_has_no_direct_call() {
        let key = Vector::key(
            "T1",
            KeyEvent::press(Key::PureText, Mods::NONE).text("a"),
            Modes::DEFAULT,
            Expect::Undecided,
            Source::Spec,
        );
        assert!(matches!(run_direct(&key), Outcome::Unrepresentable(_)));
        assert!(direct_vectors(vec![key]).is_empty());
    }
}
