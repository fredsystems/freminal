// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! DECID (`ESC Z`, 8-bit `0x9A`), driven end to end through the
//! escape-sequence parser.
//!
//! xterm's control sequences list `ESC Z` as "Return Terminal ID (DECID is
//! 0x9a). Obsolete form of CSI c (DA)", so in ANSI mode it is answered with the
//! Primary Device Attributes reply. In VT52 mode `ESC Z` is the VT52 Identify
//! and is answered `ESC / Z`.

use crossbeam_channel::Receiver;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const DA1_7BIT: &[u8] = b"\x1b[?65;1;4;17;18;22c";
const DA1_8BIT: &[u8] = b"\x9b?65;1;4;17;18;22c";

fn make_state() -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(10, 8, 8, 16);
    (state, rx)
}

/// Feed `request` and return every byte written back to the application.
fn reply_to(state: &mut TerminalState, rx: &Receiver<PtyWrite>, request: &[u8]) -> Vec<u8> {
    while rx.try_recv().is_ok() {}
    state.handle_incoming_data(request);
    let mut reply = Vec::new();
    while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
        reply.extend_from_slice(&bytes);
    }
    reply
}

#[test]
fn esc_z_in_ansi_mode_is_answered_like_da1() {
    let (mut state, rx) = make_state();
    assert_eq!(reply_to(&mut state, &rx, b"\x1bZ"), DA1_7BIT);
}

#[test]
fn esc_z_reply_matches_the_csi_c_reply() {
    let (mut state, rx) = make_state();
    let decid = reply_to(&mut state, &rx, b"\x1bZ");
    let da1 = reply_to(&mut state, &rx, b"\x1b[c");
    assert_eq!(decid, da1);
}

#[test]
fn esc_z_reply_uses_8bit_framing_under_s8c1t() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G");
    assert_eq!(reply_to(&mut state, &rx, b"\x1bZ"), DA1_8BIT);
}

#[test]
fn c1_0x9a_under_s8c1t_is_answered_like_da1() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G");
    assert_eq!(reply_to(&mut state, &rx, b"\x9a"), DA1_8BIT);
}

#[test]
fn c1_0x9a_without_s8c1t_is_not_answered() {
    let (mut state, rx) = make_state();
    assert_eq!(reply_to(&mut state, &rx, b"\x9a"), b"");
}

#[test]
fn utf8_continuation_0x9a_under_s8c1t_is_text_not_decid() {
    // `Ě` is `C4 9A`: the `9A` continues a well-formed character.
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G");
    assert_eq!(reply_to(&mut state, &rx, b"\xc4\x9a"), b"");
}

#[test]
fn esc_z_in_vt52_mode_is_still_answered_esc_slash_z() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[?2l");
    assert_eq!(reply_to(&mut state, &rx, b"\x1bZ"), b"\x1b/Z");
}

#[test]
fn c1_0x9a_in_vt52_mode_is_not_answered() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G\x1b[?2l");
    assert_eq!(reply_to(&mut state, &rx, b"\x9a"), b"");
}

#[test]
fn decid_reply_precedes_a_following_da1_in_the_same_read() {
    let (mut state, rx) = make_state();
    let mut want = DA1_7BIT.to_vec();
    want.extend_from_slice(DA1_7BIT);
    assert_eq!(reply_to(&mut state, &rx, b"\x1bZ\x1b[c"), want);
}

// ── DA2 answers only Ps 0 ───────────────────────────────────────────────────

const DA2: &[u8] = b"\x1b[>65;0;0c";

#[test]
fn da2_without_a_parameter_and_with_zero_are_answered() {
    let (mut state, rx) = make_state();
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[>c"), DA2);
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[>0c"), DA2);
}

#[test]
fn da2_with_a_non_zero_parameter_is_not_answered() {
    let (mut state, rx) = make_state();
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[>1c"), b"");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[>5c"), b"");
}

#[test]
fn an_ignored_da2_leaves_the_following_da1_as_the_only_reply() {
    let (mut state, rx) = make_state();
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[>1c\x1b[c"), DA1_7BIT);
}
