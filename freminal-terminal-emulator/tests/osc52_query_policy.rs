// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End-to-end tests for the OSC 52 clipboard query policy, which the PTY
//! thread applies from its host capabilities.
//!
//! A denied query is answered on the PTY thread, in stream order, with an
//! empty payload; the GUI is told only so it can show a toast. A permitted
//! query is forwarded to the GUI, which alone can read the clipboard.
//!
//! The expected reply bytes are literal on purpose: a helper that assembled
//! them would repeat the production serialiser and could not catch a
//! regression in it.

use crossbeam_channel::Receiver;
use freminal_common::buffer_states::osc::AnsiOscType;
use freminal_common::buffer_states::window_manipulation::WindowManipulation;
use freminal_common::host_capabilities::{ClipboardRead, HostCapabilities};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

/// A state whose host answers clipboard queries per `clipboard_read`, and the
/// receiver of everything it writes to the PTY.
fn make_state(clipboard_read: ClipboardRead) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.handler.set_host_capabilities(HostCapabilities {
        clipboard_read,
        ..HostCapabilities::default()
    });
    (state, rx)
}

/// Drain every `PtyWrite::Write` currently queued and concatenate the bytes.
fn drain(rx: &Receiver<PtyWrite>) -> Vec<u8> {
    let mut buf = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if let PtyWrite::Write(bytes) = msg {
            buf.extend_from_slice(&bytes);
        }
    }
    buf
}

#[test]
fn the_default_capabilities_deny_a_query() {
    assert_eq!(
        HostCapabilities::default().clipboard_read,
        ClipboardRead::Denied
    );
}

#[test]
fn a_denied_query_is_answered_with_an_empty_payload_in_seven_bit_mode() {
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;c;?\x1b\\");
    assert_eq!(drain(&rx), b"\x1b]52;c;\x1b\\".to_vec());
}

#[test]
fn a_denied_query_is_answered_with_an_empty_payload_in_eight_bit_mode() {
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    // S8C1T: the terminal now sends C1 controls as single bytes.
    state.handle_incoming_data(b"\x1b G");
    assert_eq!(drain(&rx), Vec::<u8>::new());
    state.handle_incoming_data(b"\x1b]52;c;?\x1b\\");
    assert_eq!(drain(&rx), b"\x9d52;c;\x9c".to_vec());
}

#[test]
fn a_denied_query_tells_the_gui_so_it_can_show_the_toast() {
    let (mut state, _rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;c;?\x1b\\");
    assert_eq!(
        state.window_commands,
        vec![WindowManipulation::ClipboardReadDenied]
    );
}

#[test]
fn a_denied_query_reply_precedes_the_reply_to_a_following_da1_in_the_same_read() {
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;c;?\x1b\\\x1b[c");
    let written = drain(&rx);

    let clipboard_reply = b"\x1b]52;c;\x1b\\";
    assert!(
        written.starts_with(clipboard_reply),
        "the clipboard reply must come first: {written:?}"
    );
    let rest = &written[clipboard_reply.len()..];
    assert!(
        rest.starts_with(b"\x1b[?") && rest.ends_with(b"c"),
        "the DA1 reply must follow it: {rest:?}"
    );
}

#[test]
fn a_permitted_query_is_forwarded_to_the_gui_and_not_answered_here() {
    let (mut state, rx) = make_state(ClipboardRead::Allowed);
    state.handle_incoming_data(b"\x1b]52;c;?\x1b\\");
    assert_eq!(drain(&rx), Vec::<u8>::new());
    assert_eq!(
        state.window_commands,
        vec![WindowManipulation::QueryClipboard("c".to_owned())]
    );
}

#[test]
fn a_policy_change_applies_to_the_next_query() {
    let (mut state, rx) = make_state(ClipboardRead::Allowed);
    state.handle_incoming_data(b"\x1b]52;c;?\x1b\\");
    assert_eq!(drain(&rx), Vec::<u8>::new());

    state.handler.set_host_capabilities(HostCapabilities {
        clipboard_read: ClipboardRead::Denied,
        ..HostCapabilities::default()
    });
    state.window_commands.clear();
    state.handle_incoming_data(b"\x1b]52;c;?\x1b\\");
    assert_eq!(drain(&rx), b"\x1b]52;c;\x1b\\".to_vec());
    assert_eq!(
        state.window_commands,
        vec![WindowManipulation::ClipboardReadDenied]
    );
}

/// A selection with ESC, BEL, C1 (U+0085, U+009B), DEL and valid `Pc`
/// characters around them.
const HOSTILE_SELECTION: &str = "c\u{1b}\u{7}\u{85}p\u{7f}\u{9b}s";

#[test]
fn a_denied_reply_carries_no_control_byte_from_the_selection() {
    for (eight_bit, expected) in [
        (false, b"\x1b]52;cps;\x1b\\".to_vec()),
        (true, b"\x9d52;cps;\x9c".to_vec()),
    ] {
        let (mut state, rx) = make_state(ClipboardRead::Denied);
        if eight_bit {
            state.handle_incoming_data(b"\x1b G");
        }
        state
            .handler
            .handle_osc(&AnsiOscType::QueryClipboard(HOSTILE_SELECTION.to_owned()));
        assert_eq!(drain(&rx), expected, "eight_bit: {eight_bit}");
    }
}
