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
use freminal_common::buffer_states::osc_terminator::OscTerminator;
use freminal_common::buffer_states::window_manipulation::{Osc52Selection, WindowManipulation};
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
        vec![WindowManipulation::QueryClipboard(
            Osc52Selection::Clipboard,
            OscTerminator::St
        )]
    );
}

#[test]
fn a_permitted_query_forwards_the_terminator_it_ended_with() {
    for (query, terminator) in [
        (&b"\x1b]52;c;?\x07"[..], OscTerminator::Bel),
        (&b"\x1b]52;c;?\x1b\\"[..], OscTerminator::St),
    ] {
        let (mut state, _rx) = make_state(ClipboardRead::Allowed);
        state.handle_incoming_data(query);
        assert_eq!(
            state.window_commands,
            vec![WindowManipulation::QueryClipboard(
                Osc52Selection::Clipboard,
                terminator
            )],
            "query {query:?}"
        );
    }
}

#[test]
fn a_denied_query_is_answered_with_the_terminator_it_ended_with() {
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;c;?\x07");
    assert_eq!(drain(&rx), b"\x1b]52;c;\x07".to_vec());

    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;c;?\x1b\\");
    assert_eq!(drain(&rx), b"\x1b]52;c;\x1b\\".to_vec());

    // Under S8C1T a BEL query still gets BEL, and an `ESC \` query gets 0x9C.
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b G");
    state.handle_incoming_data(b"\x1b]52;c;?\x07");
    assert_eq!(drain(&rx), b"\x9d52;c;\x07".to_vec());
}

#[test]
fn a_denied_bel_query_reply_precedes_the_following_da1_reply() {
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;c;?\x07\x1b[c");
    let bytes = drain(&rx);
    let rest = bytes
        .strip_prefix(b"\x1b]52;c;\x07")
        .unwrap_or_else(|| panic!("the BEL-ended OSC 52 reply must come first: {bytes:?}"));
    assert!(
        rest.starts_with(b"\x1b[?") && rest.ends_with(b"c"),
        "the DA1 reply must follow it: {rest:?}"
    );
}

#[test]
fn a_permitted_primary_query_is_forwarded_as_primary() {
    let (mut state, rx) = make_state(ClipboardRead::Allowed);
    state.handle_incoming_data(b"\x1b]52;p;?\x1b\\");
    assert_eq!(drain(&rx), Vec::<u8>::new());
    assert_eq!(
        state.window_commands,
        vec![WindowManipulation::QueryClipboard(
            Osc52Selection::Primary,
            OscTerminator::St
        )]
    );
}

#[test]
fn a_denied_primary_query_is_answered_with_p() {
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;p;?\x1b\\");
    assert_eq!(drain(&rx), b"\x1b]52;p;\x1b\\".to_vec());
}

#[test]
fn a_denied_query_naming_two_locations_gets_one_framed_reply_each_in_order() {
    for (eight_bit, expected) in [
        (false, b"\x1b]52;p;\x1b\\\x1b]52;c;\x1b\\".to_vec()),
        (true, b"\x9d52;p;\x9c\x9d52;c;\x9c".to_vec()),
    ] {
        let (mut state, rx) = make_state(ClipboardRead::Denied);
        if eight_bit {
            state.handle_incoming_data(b"\x1b G");
        }
        state.handle_incoming_data(b"\x1b]52;pc;?\x1b\\");
        assert_eq!(drain(&rx), expected, "eight_bit: {eight_bit}");
    }
}

#[test]
fn a_denied_query_for_an_unsupported_selection_is_not_answered() {
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;q0;?\x1b\\");
    assert_eq!(drain(&rx), Vec::<u8>::new());
    assert_eq!(state.window_commands, vec![]);
}

#[test]
fn a_denied_s_query_is_answered_as_the_clipboard() {
    let (mut state, rx) = make_state(ClipboardRead::Denied);
    state.handle_incoming_data(b"\x1b]52;s;?\x1b\\");
    assert_eq!(drain(&rx), b"\x1b]52;c;\x1b\\".to_vec());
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
fn a_denied_reply_carries_no_byte_from_the_selection() {
    // The reply names a location with a fixed `c` or `p`, never with what the
    // program sent, so no control byte can reach the reply.
    for (eight_bit, expected) in [
        (false, b"\x1b]52;c;\x1b\\\x1b]52;p;\x1b\\".to_vec()),
        (true, b"\x9d52;c;\x9c\x9d52;p;\x9c".to_vec()),
    ] {
        let (mut state, rx) = make_state(ClipboardRead::Denied);
        if eight_bit {
            state.handle_incoming_data(b"\x1b G");
        }
        let selection = Osc52Selection::parse(HOSTILE_SELECTION.as_bytes())
            .unwrap_or_else(|| panic!("the hostile selection names supported locations"));
        state
            .handler
            .handle_osc(&AnsiOscType::QueryClipboard(selection, OscTerminator::St));
        assert_eq!(drain(&rx), expected, "eight_bit: {eight_bit}");
    }
}
