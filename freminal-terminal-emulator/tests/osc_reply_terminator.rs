// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End-to-end tests that the reply to an OSC query ends with the terminator
//! the query ended with, as xterm does: it "accepts either BEL or ST for
//! terminating OSC sequences, and when returning information, uses the same
//! terminator used in a query" (xterm's `ctlseqs.txt`).
//!
//! Each test feeds raw bytes through `TerminalState::handle_incoming_data`
//! and inspects the bytes written to the PTY. The expected terminators are
//! literal on purpose: a helper that assembled them would repeat the
//! production framing and could not catch a regression in it.

use crossbeam_channel::Receiver;
use freminal_common::host_capabilities::{
    ClipboardRead, CommandEndModeReset, FileTransferPolicy, HostCapabilities,
    KittyClipboardSupport, KittyFileTransmission, Osc99ActivationReport, Osc99AutoExpiry,
    Osc99BodySupport, Osc99ButtonSupport, Osc99CloseEvents, Osc99Features, Osc99FocusSupport,
    Osc99IconSupport, Osc99SoundNames, Osc99Support, Osc99UrgencySupport,
};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

/// Every OSC query freminal answers, as `(name, body)`: the sequence body
/// between `OSC` and its terminator, and the prefix its reply body starts
/// with.
const QUERIES: [(&str, &str, &str); 11] = [
    ("OSC 4", "4;1;?", "4;1;rgb:"),
    ("OSC 10", "10;?", "10;rgb:"),
    ("OSC 11", "11;?", "11;rgb:"),
    ("OSC 12", "12;?", "12;rgb:"),
    ("OSC 17", "17;?", "17;rgb:"),
    ("OSC 19", "19;?", "19;rgb:"),
    ("OSC 21", "21;foreground=?", "21;foreground=rgb:"),
    ("OSC 22", "22;?__default__", "22;"),
    ("OSC 52 denied", "52;c;?", "52;c;"),
    ("OSC 99 p=?", "99;i=1:p=?;", "99;i=1:p=?;"),
    ("OSC 7501", "7501;?", "7501;?"),
];

/// The features a host with only in-window toasts advertises; the reply to
/// `p=?` is not under test here, only how it ends.
const fn features() -> Osc99Features {
    Osc99Features {
        activation_report: Osc99ActivationReport::Reported,
        close_events: Osc99CloseEvents::Reported,
        activation_focus: Osc99FocusSupport::Supported,
        auto_expiry: Osc99AutoExpiry::Supported,
        urgency: Osc99UrgencySupport::Supported,
        sound_names: Osc99SoundNames::SystemAndSilent,
        body: Osc99BodySupport::Supported,
        buttons: Osc99ButtonSupport::Supported,
        icons: Osc99IconSupport::Unsupported,
    }
}

/// A state that answers OSC 99 queries and denies clipboard reads, and the
/// receiver of everything it writes to the PTY.
fn make_state() -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.handler.set_host_capabilities(HostCapabilities {
        osc99: Osc99Support::Supported(features()),
        kitty_file_transmission: KittyFileTransmission::Refused,
        clipboard_read: ClipboardRead::Denied,
        command_end_mode_reset: CommandEndModeReset::Disabled,
        file_transfer: FileTransferPolicy::Refused,
        kitty_clipboard: KittyClipboardSupport::CONSERVATIVE,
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

/// How the bytes of a query end, and so how its reply must.
#[derive(Clone, Copy, Debug)]
enum Ends {
    Bel,
    EscBackslash,
    C1St,
}

impl Ends {
    const fn query_bytes(self) -> &'static [u8] {
        match self {
            Self::Bel => b"\x07",
            Self::EscBackslash => b"\x1b\\",
            Self::C1St => &[0x9c],
        }
    }
}

/// Feed `OSC {body} {ends}` and return the reply bytes. With `eight_bit` the
/// terminal first switches to S8C1T, and the query then uses the 8-bit `OSC`
/// too.
fn ask(body: &str, ends: Ends, eight_bit: bool) -> Vec<u8> {
    let (mut state, rx) = make_state();
    if eight_bit {
        state.handle_incoming_data(b"\x1b G");
        assert_eq!(drain(&rx), Vec::<u8>::new());
    }
    let mut query = if eight_bit {
        vec![0x9d]
    } else {
        b"\x1b]".to_vec()
    };
    query.extend_from_slice(body.as_bytes());
    query.extend_from_slice(ends.query_bytes());
    state.handle_incoming_data(&query);
    drain(&rx)
}

#[test]
fn a_bel_query_gets_a_bel_reply_for_every_osc_that_replies() {
    for (name, body, reply_prefix) in QUERIES {
        let reply = ask(body, Ends::Bel, false);
        let mut prefix = b"\x1b]".to_vec();
        prefix.extend_from_slice(reply_prefix.as_bytes());
        assert!(reply.starts_with(&prefix), "{name}: {reply:?}");
        assert!(reply.ends_with(b"\x07"), "{name}: {reply:?}");
        assert!(!reply.ends_with(b"\x1b\\"), "{name}: {reply:?}");
        assert_eq!(
            reply.iter().position(|&b| b == 0x07),
            Some(reply.len() - 1),
            "{name}: the only BEL is the terminator: {reply:?}"
        );
    }
}

#[test]
fn an_st_query_gets_an_st_reply_for_every_osc_that_replies() {
    for (name, body, reply_prefix) in QUERIES {
        let reply = ask(body, Ends::EscBackslash, false);
        let mut prefix = b"\x1b]".to_vec();
        prefix.extend_from_slice(reply_prefix.as_bytes());
        assert!(reply.starts_with(&prefix), "{name}: {reply:?}");
        assert!(reply.ends_with(b"\x1b\\"), "{name}: {reply:?}");
        assert!(!reply.contains(&0x07), "{name}: {reply:?}");
    }
}

#[test]
fn a_bel_query_gets_a_bel_reply_under_s8c1t() {
    for (name, body, reply_prefix) in QUERIES {
        let reply = ask(body, Ends::Bel, true);
        let mut prefix = vec![0x9d];
        prefix.extend_from_slice(reply_prefix.as_bytes());
        assert!(reply.starts_with(&prefix), "{name}: {reply:?}");
        assert!(reply.ends_with(b"\x07"), "{name}: {reply:?}");
        assert!(!reply.ends_with(&[0x9c]), "{name}: {reply:?}");
    }
}

#[test]
fn an_st_query_gets_a_c1_st_reply_under_s8c1t() {
    for (name, body, reply_prefix) in QUERIES {
        for ends in [Ends::EscBackslash, Ends::C1St] {
            let reply = ask(body, ends, true);
            let mut prefix = vec![0x9d];
            prefix.extend_from_slice(reply_prefix.as_bytes());
            assert!(reply.starts_with(&prefix), "{name} {ends:?}: {reply:?}");
            assert!(reply.ends_with(&[0x9c]), "{name} {ends:?}: {reply:?}");
            assert!(!reply.contains(&0x07), "{name} {ends:?}: {reply:?}");
        }
    }
}

#[test]
fn a_bel_osc_reply_precedes_the_da1_reply_that_follows_it_in_the_same_read() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b]11;?\x07\x1b[c");
    let bytes = drain(&rx);
    let osc_end = bytes
        .iter()
        .position(|&b| b == 0x07)
        .unwrap_or_else(|| panic!("the OSC reply must end in BEL: {bytes:?}"));
    let (osc, da1) = bytes.split_at(osc_end + 1);
    assert!(osc.starts_with(b"\x1b]11;rgb:"), "{bytes:?}");
    assert!(
        da1.starts_with(b"\x1b[?") && da1.ends_with(b"c"),
        "the DA1 reply must follow the OSC reply: {bytes:?}"
    );
}

#[test]
fn each_reply_in_a_read_ends_with_the_terminator_of_its_own_query() {
    // The terminator is the sequence's own: a BEL query followed by an ST
    // query in one read must not share one.
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b]11;?\x07\x1b]10;?\x1b\\\x1b]12;?\x07");
    let bytes = drain(&rx);
    let replies: Vec<&[u8]> = bytes
        .split_inclusive(|&b| b == 0x07 || b == b'\\')
        .collect();
    assert_eq!(replies.len(), 3, "{bytes:?}");
    assert!(
        replies[0].starts_with(b"\x1b]11;") && replies[0].ends_with(b"\x07"),
        "{bytes:?}"
    );
    assert!(
        replies[1].starts_with(b"\x1b]10;") && replies[1].ends_with(b"\x1b\\"),
        "{bytes:?}"
    );
    assert!(
        replies[2].starts_with(b"\x1b]12;") && replies[2].ends_with(b"\x07"),
        "{bytes:?}"
    );
}

#[test]
fn a_set_followed_by_a_query_of_the_same_osc_replies_with_the_sequences_terminator() {
    // `OSC 4 ; 1 ; red ; 1 ; ? BEL` sets then queries: the reply reports the
    // colour just set and ends with the sequence's BEL.
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b]4;1;rgb:ff/00/00;1;?\x07");
    assert_eq!(drain(&rx), b"\x1b]4;1;rgb:ffff/0000/0000\x07".to_vec());
}

/// Feed `chunks` one after another and return everything written back.
fn replies_to(chunks: &[&[u8]]) -> Vec<u8> {
    let (mut state, rx) = make_state();
    for chunk in chunks {
        state.handle_incoming_data(chunk);
    }
    drain(&rx)
}

/// What a background colour query is answered with, up to the terminator.
const BACKGROUND_PREFIX: &[u8] = b"\x1b]11;rgb:";

#[test]
fn a_bel_query_inside_a_tmux_wrapper_gets_an_unwrapped_bel_reply() {
    // The wrapper doubles every ESC of the wrapped sequence; the wrapped OSC
    // ends with BEL.
    let reply = replies_to(&[b"\x1bPtmux;\x1b\x1b]11;?\x07\x1b\\"]);
    assert!(reply.starts_with(BACKGROUND_PREFIX), "{reply:?}");
    assert!(reply.ends_with(b"\x07"), "ends with BEL: {reply:?}");
    assert!(!reply.windows(5).any(|w| w == b"tmux;"), "{reply:?}");
    // The only ESC is the introducer's: the reply is not wrapped or doubled.
    assert_eq!(reply.iter().position(|b| *b == 0x1b), Some(0));
    assert_eq!(reply.iter().rposition(|b| *b == 0x1b), Some(0));
}

#[test]
fn an_st_query_inside_a_tmux_wrapper_gets_an_st_reply() {
    let reply = replies_to(&[b"\x1bPtmux;\x1b\x1b]11;?\x1b\x1b\\\x1b\\"]);
    assert!(reply.starts_with(BACKGROUND_PREFIX), "{reply:?}");
    assert!(reply.ends_with(b"\x1b\\"), "ends with ST: {reply:?}");
    assert!(!reply.windows(5).any(|w| w == b"tmux;"), "{reply:?}");
}

#[test]
fn a_wrapped_bel_query_split_before_the_wrapper_ends_is_answered_with_bel() {
    // The BEL is wrapper body; the query is answered when the wrapper's `ESC \`
    // arrives in the next read.
    let whole = replies_to(&[b"\x1bPtmux;\x1b\x1b]11;?\x07\x1b\\"]);
    let split = replies_to(&[b"\x1bPtmux;\x1b\x1b]11;?\x07", b"\x1b\\"]);
    assert_eq!(split, whole);
    assert!(split.ends_with(b"\x07"), "{split:?}");
}
