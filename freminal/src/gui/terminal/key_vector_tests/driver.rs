// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Runs a golden vector through the GUI's real key path.
//!
//! The pane's snapshot comes from a headless emulator that was fed the escape
//! sequences which set each of the vector's modes, so the GUI reads exactly what
//! the terminal handler publishes. The platform side is the model in
//! [`emission`](super::emission): the egui events and the key record go through
//! `KeyIdentityTable::resolve_pass` and `write_input_to_terminal`, and a key the
//! windowing layer intercepts goes through `drain_pending_raw_keys`. The bytes are
//! read from the channel the PTY consumer would read.
//!
//! Modelling assumptions, each stated where it is made in [`emission`](super::emission):
//!
//! - ISO level-3 shift (`AltGr`) is delivered as winit's `AltGraph` on the physical
//!   right Alt key, so egui sees `Key::AltRight`;
//! - the media keys with no winit `KeyCode` arrive with an unidentified physical
//!   key and only a logical name, so the windowing layer's blocked-key set does not
//!   catch them;
//! - a pure-text vector (an IME or emoji commit) is a record-less `Event::Text`,
//!   the closest path the GUI has. A real commit arrives as `Event::Ime`, which the
//!   terminal widget never enables or handles, so the real IME path is not
//!   exercised.
//!
//! The binding map is empty, so a combination the default map binds (Ctrl+Tab,
//! Ctrl+Minus, Shift+PageUp) is encoded as if it were unbound: the vectors test
//! the key encoding, not the user's configuration. The host is Linux.

use egui::{InputState, Rect};
use freminal_common::buffer_states::modes::{
    application_escape_key::ApplicationEscapeKey, decarm::Decarm, decbkm::Decbkm, decckm::Decckm,
    keypad::KeypadMode, lnm::Lnm, meta_sends_escape::MetaSendsEscape, s8c1t::S8c1t,
};
use freminal_common::config::MacosOptionAsAlt;
use freminal_common::keybindings::BindingMap;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::InputEvent;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;
use freminal_terminal_emulator::test_support::kitty_key_vectors::model::{
    Modes, Outcome, Vector, Vt52Mode,
};
use freminal_windowing::{KeyRecord, RawKeyEvent, SideModifiers};

use super::emission::{Delivery, KeypadRecipient, deliver, deliver_keypad_to};
use crate::gui::panes::PaneLife;
use crate::gui::terminal::alt_text::HostPlatform;
use crate::gui::terminal::held_keys::HeldKeys;
use crate::gui::terminal::input::{
    InputCarryState, PaneFocus, WriteInputParams, drain_pending_raw_keys, write_input_to_terminal,
};
use crate::gui::terminal::key_identity::KeyIdentityTable;
use crate::gui::terminal::middle_click::MiddleClickPolicy;
use crate::gui::terminal::primary_selection::PrimarySelectionPolicy;
use crate::gui::terminal::prompt_click::PromptClickPolicy;
use crate::gui::view_state::{PendingPastes, ViewState};

/// The escape sequences that put a fresh terminal into `modes`.
///
/// VT52 mode goes last: it replaces the parser, so every other mode has to be set
/// first.
fn mode_sequences(modes: &Modes) -> Vec<u8> {
    let mut out = Vec::new();
    if modes.kitty_flags != 0 {
        out.extend(format!("\x1b[={};1u", modes.kitty_flags).bytes());
    }
    if modes.decckm == Decckm::Application {
        out.extend(b"\x1b[?1h");
    }
    if modes.keypad == KeypadMode::Application {
        out.extend(b"\x1b=");
    }
    if modes.decbkm == Decbkm::BackarrowSendsBs {
        out.extend(b"\x1b[?67h");
    }
    if modes.lnm == Lnm::NewLine {
        out.extend(b"\x1b[20h");
    }
    if modes.modify_other_keys != 0 {
        out.extend(format!("\x1b[>4;{}m", modes.modify_other_keys).bytes());
    }
    if modes.application_escape_key == ApplicationEscapeKey::Set {
        out.extend(b"\x1b[?7727h");
    }
    if modes.meta_sends_escape == MetaSendsEscape::Reset {
        out.extend(b"\x1b[?1036l");
    }
    if modes.s8c1t == S8c1t::EightBit {
        out.extend(b"\x1b G");
    }
    if modes.vt52 == Vt52Mode::On {
        out.extend(b"\x1b[?2l");
    }
    out
}

/// The snapshot a terminal in `modes` publishes.
pub(super) fn snapshot_for(modes: &Modes) -> TerminalSnapshot {
    let (mut emulator, _replies) = TerminalEmulator::new_headless(None);
    emulator.handle_incoming_data(&mode_sequences(modes));
    emulator.build_snapshot()
}

/// Every key message the pane sent, as one byte string.
fn sent_bytes(input_rx: &crossbeam_channel::Receiver<InputEvent>) -> Vec<u8> {
    input_rx
        .try_iter()
        .filter_map(|event| match event {
            InputEvent::Key(bytes) | InputEvent::KeyReport(bytes) => Some(bytes),
            _ => None,
        })
        .flatten()
        .collect()
}

/// Give a frame's events to the active pane the way `update` does: resolve the
/// window's key records into an identity table, then run the pane's input path.
///
/// `modifiers` are the modifiers egui reports for the frame. The bytes sent and
/// the pane's view state afterwards.
fn frame(
    events: Vec<egui::Event>,
    record: Option<KeyRecord>,
    snap: &TerminalSnapshot,
    modifiers: egui::Modifiers,
) -> (Vec<u8>, ViewState) {
    let mut window_sides = SideModifiers::default();
    let mut pending: Vec<KeyRecord> = record.into_iter().collect();
    let table = KeyIdentityTable::resolve_pass(&events, &mut pending, &mut window_sides);

    let (input_tx, input_rx) = crossbeam_channel::unbounded();
    let mut view_state = ViewState::new();
    let mut input_state = InputState::default();
    input_state.raw.events.extend(events);
    input_state.modifiers = modifiers;
    let binding_map = BindingMap::empty();
    let _ = write_input_to_terminal(WriteInputParams {
        pane_life: &mut PaneLife::Running,
        input: &input_state,
        snap,
        input_tx: &input_tx,
        view_state: &mut view_state,
        character_size_x: 8.0,
        character_size_y: 16.0,
        pixels_per_point: 1.0,
        terminal_rect: Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(800.0, 400.0)),
        repeat_characters: Decarm::default(),
        binding_map: &binding_map,
        pane_focus: PaneFocus::Active,
        recording_ctx: None,
        placeholder_rects: &[],
        key_broadcast_targets: &[],
        key_identities: &table,
        macos_option_as_alt: MacosOptionAsAlt::None,
        host_platform: HostPlatform::Other,
        primary_selection: PrimarySelectionPolicy::DISABLED,
        middle_click: MiddleClickPolicy::DISABLED,
        prompt_click: PromptClickPolicy::Disabled,
        now: std::time::Instant::now(),
        carry: InputCarryState {
            last_reported_mouse_pos: None,
            scroll_amount: 0.0,
            held_keys: HeldKeys::default(),
        },
    });
    (sent_bytes(&input_rx), view_state)
}

fn run_frame(
    events: Vec<egui::Event>,
    record: Option<KeyRecord>,
    snap: &TerminalSnapshot,
) -> Vec<u8> {
    frame(events, record, snap, egui::Modifiers::NONE).0
}

/// The key bytes sent and the pastes left for `update` to drain, after one frame
/// of `events` under a default terminal, with `modifiers` held.
pub(super) fn bytes_and_pending_paste(
    events: Vec<egui::Event>,
    record: Option<KeyRecord>,
    modifiers: egui::Modifiers,
) -> (Vec<u8>, PendingPastes) {
    let snap = snapshot_for(&Modes::DEFAULT);
    let (bytes, view_state) = frame(events, record, &snap, modifiers);
    (bytes, view_state.pending_pastes)
}

/// Give a raw key to the active pane the way the frame's raw-key drain does.
fn run_raw(event: RawKeyEvent, snap: &TerminalSnapshot) -> Vec<u8> {
    let (input_tx, input_rx) = crossbeam_channel::unbounded();
    let mut pending = vec![event];
    drain_pending_raw_keys(
        &mut pending,
        &input_tx,
        snap,
        &[],
        MacosOptionAsAlt::None,
        &mut PaneLife::Running,
    );
    sent_bytes(&input_rx)
}

/// What the GUI sends for `vector`.
pub(super) fn run(vector: &Vector) -> Outcome {
    let event = &vector.event;
    let snap = snapshot_for(&vector.modes);
    let bytes = match deliver(event) {
        Delivery::Unrepresentable(reason) => return Outcome::Unrepresentable(reason),
        Delivery::Egui { events, record } => run_frame(events, record, &snap),
        Delivery::Raw(raw) => run_raw(raw, &snap),
    };
    if bytes.is_empty() {
        Outcome::Dropped("the GUI sent no bytes")
    } else {
        Outcome::Bytes(bytes)
    }
}

/// What the GUI sends for the keypad key of `vector` when the key is queued
/// raw, and when it reaches the terminal through egui. `None` for a vector of
/// any other key.
pub(super) fn run_keypad_both_ways(vector: &Vector) -> Option<(Vec<u8>, Vec<u8>)> {
    let Delivery::Raw(raw) = deliver(&vector.event) else {
        return None;
    };
    let Delivery::Egui { events, record } = deliver_keypad_to(&vector.event, KeypadRecipient::Egui)
    else {
        return None;
    };
    let snap = snapshot_for(&vector.modes);
    Some((run_raw(raw, &snap), run_frame(events, record, &snap)))
}
