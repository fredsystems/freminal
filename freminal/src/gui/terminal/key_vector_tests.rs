// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The keyboard golden vectors, run through the GUI's real key path.
//!
//! Each key vector is delivered the way the platform delivers it (see
//! [`emission`]) and handed to `write_input_to_terminal`, or to the raw-key drain
//! for the keys the windowing layer intercepts (see [`driver`]). The bytes it
//! sends are compared with the vector's expected bytes under the ratchet in
//! `freminal_terminal_emulator::test_support`, against the lists in [`deviations`]:
//!
//! - a vector in no list must match its expected bytes;
//! - a vector in `KNOWN_DEVIATIONS` must still mismatch, in the pinned way;
//! - a vector in `OPEN` or `ACCEPTED_DIVERGENCES` has no single right answer, so
//!   only the bytes it produces are pinned;
//! - a vector in `UNREPRESENTABLE` must still be a key winit cannot name.
//!
//! A change to the GUI's key handling moves entries in these lists; a change to the
//! key encoder moves the entries of the encoder's own lists, in the emulator
//! crate's tests. A change to both moves both.

mod deviations;
mod driver;
mod emission;

use freminal_terminal_emulator::test_support::kitty_key_vectors::ratchet::{
    Lists, OPEN_QUESTIONS, check_with, report,
};
use freminal_terminal_emulator::test_support::kitty_key_vectors::vectors;

/// The lists the GUI ships.
const SHIPPED: Lists<'static> = Lists {
    known: deviations::KNOWN_DEVIATIONS,
    open: deviations::OPEN,
    accepted: deviations::ACCEPTED_DIVERGENCES,
    unrepresentable: deviations::UNREPRESENTABLE,
    questions: &OPEN_QUESTIONS,
};

#[test]
fn every_key_vector_matches_or_is_a_listed_gui_deviation() {
    let failures = check_with(&vectors::all_vectors(), &SHIPPED, driver::run);
    assert!(failures.is_empty(), "{}", report(&failures));
}

/// A keypad key typed into a field that closes at once reaches the terminal
/// through egui. The program must not be able to tell.
#[test]
fn a_keypad_key_is_encoded_alike_through_egui_and_past_it() {
    let mut compared = 0;
    for vector in &vectors::all_vectors() {
        if let Some((raw, through_egui)) = driver::run_keypad_both_ways(vector) {
            assert_eq!(raw, through_egui, "{vector:?}");
            compared += 1;
        }
    }
    assert!(
        compared > 50,
        "only {compared} keypad vectors were compared"
    );
}

mod driver_tests {
    //! The driver and the platform model, on single keys, so a defect in either
    //! cannot hide behind the shipped lists.

    use super::driver::{bytes_and_pending_paste, run, snapshot_for};
    use super::emission::{Delivery, deliver};
    use crate::gui::view_state::{PasteGuardMode, PasteOrigin};
    use freminal_common::buffer_states::modes::{
        application_escape_key::ApplicationEscapeKey, decbkm::Decbkm, decckm::Decckm,
        keypad::KeypadMode, lnm::Lnm, meta_sends_escape::MetaSendsEscape, s8c1t::S8c1t,
    };
    use freminal_terminal_emulator::test_support::kitty_key_vectors::model::{
        Expect, Key, KeyEvent, Modes, Mods, Outcome, Source, TextKey, Vector,
    };
    use freminal_windowing::KeyRecord;

    /// A key on a US layout, by the character it types without Shift.
    const fn us(c: char, shifted: char) -> Key {
        Key::Text(TextKey {
            unshifted: c,
            shifted,
            physical: c,
        })
    }

    fn sent(event: KeyEvent, modes: Modes) -> Outcome {
        run(&Vector::key(
            "probe",
            event,
            modes,
            Expect::Undecided,
            Source::Spec,
        ))
    }

    #[test]
    fn the_snapshot_carries_every_mode_the_model_names() {
        let modes = Modes::DEFAULT
            .flags(9)
            .decckm_set()
            .keypad_application()
            .decbkm_set()
            .lnm_set()
            .modify_other_keys(2)
            .application_escape_key();
        let snap = snapshot_for(&modes);
        assert_eq!(snap.kitty_keyboard_flags, 9);
        assert_eq!(snap.cursor_key_app_mode, Decckm::Application);
        assert_eq!(snap.keypad_app_mode, KeypadMode::Application);
        assert_eq!(snap.backarrow_sends_bs, Decbkm::BackarrowSendsBs);
        assert_eq!(snap.line_feed_mode, Lnm::NewLine);
        assert_eq!(snap.modify_other_keys, 2);
        assert_eq!(snap.application_escape_key, ApplicationEscapeKey::Set);
        assert_eq!(snap.meta_sends_escape, MetaSendsEscape::Set);
        assert_eq!(snap.s8c1t, S8c1t::SevenBit);
    }

    #[test]
    fn a_fresh_terminal_snapshot_is_the_default_modes() {
        let snap = snapshot_for(&Modes::DEFAULT);
        assert_eq!(snap.kitty_keyboard_flags, 0);
        assert_eq!(snap.cursor_key_app_mode, Decckm::Ansi);
        assert_eq!(snap.keypad_app_mode, KeypadMode::Numeric);
        assert_eq!(snap.backarrow_sends_bs, Decbkm::BackarrowSendsDel);
        assert_eq!(snap.line_feed_mode, Lnm::LineFeed);
        assert_eq!(snap.modify_other_keys, 0);
        assert_eq!(snap.application_escape_key, ApplicationEscapeKey::Reset);
        assert_eq!(snap.meta_sends_escape, MetaSendsEscape::Set);
        assert_eq!(snap.s8c1t, S8c1t::SevenBit);
    }

    #[test]
    fn ctrl_j_is_a_line_feed_only_in_the_legacy_encoding() {
        let ctrl_j = KeyEvent::press(us('j', 'J'), Mods::CTRL);
        assert_eq!(sent(ctrl_j, Modes::DEFAULT), Outcome::Bytes(b"\n".to_vec()));
        // Under the kitty flags the key is reported as itself.
        for flags in [1, 8] {
            assert_eq!(
                sent(ctrl_j, Modes::DEFAULT.flags(flags)),
                Outcome::Bytes(b"\x1b[106;5u".to_vec()),
                "flags {flags}"
            );
        }
    }

    #[test]
    fn a_lone_ctrl_v_reaches_the_application_as_ctrl_v() {
        let ctrl_v = KeyEvent::press(us('v', 'V'), Mods::CTRL);
        assert_eq!(
            sent(ctrl_v, Modes::DEFAULT),
            Outcome::Bytes(b"\x16".to_vec())
        );
        // Under the kitty flags the key is reported as itself.
        for flags in [1, 8] {
            assert_eq!(
                sent(ctrl_v, Modes::DEFAULT.flags(flags)),
                Outcome::Bytes(b"\x1b[118;5u".to_vec()),
                "flags {flags}"
            );
        }
    }

    /// The delivery of a key as egui events and a record.
    fn delivered(event: &KeyEvent) -> (Vec<egui::Event>, Option<KeyRecord>) {
        match deliver(event) {
            Delivery::Egui { events, record } => (events, record),
            other => panic!("expected a delivery to egui, got {other:?}"),
        }
    }

    #[test]
    fn a_lone_ctrl_v_leaves_no_paste_for_the_gui_to_drain() {
        let (events, record) = delivered(&KeyEvent::press(us('v', 'V'), Mods::CTRL));
        let (bytes, pending) = bytes_and_pending_paste(events, record, egui::Modifiers::NONE);
        assert_eq!(bytes, b"\x16");
        assert!(pending.is_empty(), "the appended paste is part of the key");
    }

    #[test]
    fn a_paste_with_no_record_is_stashed_under_the_guard() {
        let (bytes, mut pending) = bytes_and_pending_paste(
            vec![egui::Event::Paste("x".to_owned())],
            None,
            egui::Modifiers::NONE,
        );
        assert_eq!(bytes, Vec::<u8>::new());
        let pending = pending.pop_front().expect("a record-less paste is queued");
        assert_eq!(pending.text, "x");
        assert_eq!(pending.guard_mode, PasteGuardMode::Enforced);
        assert_eq!(
            pending.origin,
            PasteOrigin::Injected,
            "the drain still owes a pane with paste events a paste event"
        );
    }

    #[test]
    fn a_record_less_paste_under_cmd_and_alt_bypasses_the_guard() {
        let cmd_alt = egui::Modifiers {
            mac_cmd: true,
            command: true,
            alt: true,
            ..egui::Modifiers::NONE
        };
        let (_, mut pending) =
            bytes_and_pending_paste(vec![egui::Event::Paste("x".to_owned())], None, cmd_alt);
        assert_eq!(
            pending.pop_front().expect("queued").guard_mode,
            PasteGuardMode::Bypassed
        );
    }

    #[test]
    fn a_record_less_paste_under_alt_alone_stays_guarded() {
        let alt = egui::Modifiers {
            alt: true,
            ..egui::Modifiers::NONE
        };
        let (_, mut pending) =
            bytes_and_pending_paste(vec![egui::Event::Paste("x".to_owned())], None, alt);
        assert_eq!(
            pending.pop_front().expect("queued").guard_mode,
            PasteGuardMode::Enforced
        );
    }

    #[test]
    fn two_pastes_in_one_batch_are_both_queued_in_order() {
        // An autorepeating Paste key delivers several `Event::Paste` in one
        // batch, before any frame drains the pane; none may replace another.
        let (bytes, mut pending) = bytes_and_pending_paste(
            vec![
                egui::Event::Paste("first".to_owned()),
                egui::Event::Paste("second".to_owned()),
            ],
            None,
            egui::Modifiers::NONE,
        );
        assert_eq!(bytes, Vec::<u8>::new());
        assert_eq!(pending.len(), 2);
        assert_eq!(pending.pop_front().expect("first").text, "first");
        assert_eq!(pending.pop_front().expect("second").text, "second");
    }

    #[test]
    fn super_with_a_text_key_is_reported_as_a_modified_key() {
        assert_eq!(
            sent(
                KeyEvent::press(us('a', 'A'), Mods::SUPER).text("a"),
                Modes::DEFAULT
            ),
            Outcome::Bytes(b"\x1b[97;9u".to_vec())
        );
    }

    #[test]
    fn alt_text_gets_the_escape_prefix_only_without_a_kitty_flag() {
        let alt_a = KeyEvent::press(us('a', 'A'), Mods::ALT).text("a");
        assert_eq!(
            sent(alt_a, Modes::DEFAULT),
            Outcome::Bytes(b"\x1ba".to_vec())
        );
        assert_eq!(
            sent(alt_a, Modes::DEFAULT.flags(1)),
            Outcome::Bytes(b"\x1b[97;3u".to_vec())
        );
    }
}
