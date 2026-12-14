// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The DEC private status queries (`CSI ? Ps n`), driven end to end through the
//! escape-sequence parser.
//!
//! xterm's DSR handling (`charproc.c`, `CASE_DSR`) puts the `?` introducer on
//! the answer to every private status query and answers, at VT420 level and
//! above, the printer (15), keyboard (26), locator (55, 56), macro space (62),
//! memory checksum (63), data integrity (75) and multi-session (85) queries.
//! freminal answers as a VT525, so every level gate is met; the values are the
//! truthful ones for a terminal with no printer, no locator, no macro storage
//! and no second session (DEC STD 070, VT510 Programmer Reference, DECDSR).

use crossbeam_channel::Receiver;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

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

fn assert_reply(request: &[u8], expected: &[u8]) {
    let (mut state, rx) = make_state();
    assert_eq!(
        reply_to(&mut state, &rx, request),
        expected,
        "wrong reply to {request:?}"
    );
}

#[test]
fn plain_status_keeps_the_ansi_form() {
    assert_reply(b"\x1b[5n", b"\x1b[0n");
}

#[test]
fn a_plain_query_with_no_ps_gets_no_reply() {
    for request in [&b"\x1b[n"[..], b"\x1b[;n", b"\x1b[;5n"] {
        let (mut state, rx) = make_state();
        assert_eq!(reply_to(&mut state, &rx, request), b"", "{request:?}");
    }
}

#[test]
fn a_plain_query_reads_only_the_first_two_parameters() {
    assert_reply(b"\x1b[5;9n", b"\x1b[0n");
    assert_reply(b"\x1b[5;1;2n", b"\x1b[0n");

    // A huge later parameter never refuses the query: the first still answers.
    let (mut state, rx) = make_state();
    let request = format!("\x1b[5;{}n", "9".repeat(70));
    assert_eq!(reply_to(&mut state, &rx, request.as_bytes()), b"\x1b[0n");

    let (mut state, rx) = make_state();
    let request = format!("\x1b[6;{}n", "9".repeat(70));
    assert_eq!(reply_to(&mut state, &rx, request.as_bytes()), b"\x1b[1;1R");
}

#[test]
fn a_plain_ps_over_65535_is_capped_and_gets_no_reply() {
    for ps in ["65536", "99999", &"9".repeat(70)] {
        let (mut state, rx) = make_state();
        let request = format!("\x1b[{ps}n");
        assert_eq!(
            reply_to(&mut state, &rx, request.as_bytes()),
            b"",
            "CSI {ps} n"
        );
    }
}

#[test]
fn private_status_answers_with_the_private_introducer() {
    assert_reply(b"\x1b[?5n", b"\x1b[?0n");
}

#[test]
fn printer_status_is_no_printer() {
    assert_reply(b"\x1b[?15n", b"\x1b[?13n");
}

#[test]
fn keyboard_status_is_north_american_ready_lk201() {
    assert_reply(b"\x1b[?26n", b"\x1b[?27;1;0;0n");
}

#[test]
fn udk_status_is_locked() {
    // freminal does not implement DECUDK, so the user-defined keys are
    // reported locked (`?21`). xterm answers `?20` (unlocked) because it does
    // implement them; the difference is deliberate.
    assert_reply(b"\x1b[?25n", b"\x1b[?21n");
}

#[test]
fn locator_status_is_no_locator() {
    assert_reply(b"\x1b[?55n", b"\x1b[?53n");
}

#[test]
fn locator_type_is_unknown() {
    assert_reply(b"\x1b[?56n", b"\x1b[?57;0n");
}

#[test]
fn macro_space_reply_has_no_private_introducer() {
    assert_reply(b"\x1b[?62n", b"\x1b[0000*{");
}

#[test]
fn data_integrity_is_no_error() {
    assert_reply(b"\x1b[?75n", b"\x1b[?70n");
}

#[test]
fn multi_session_is_not_configured() {
    assert_reply(b"\x1b[?85n", b"\x1b[?83n");
}

#[test]
fn memory_checksum_reply_is_a_dcs_that_echoes_the_pid() {
    assert_reply(b"\x1b[?63;7n", b"\x1bP7!~0000\x1b\\");
}

#[test]
fn memory_checksum_without_a_pid_echoes_zero() {
    assert_reply(b"\x1b[?63n", b"\x1bP0!~0000\x1b\\");
}

#[test]
fn memory_checksum_with_an_explicit_empty_pid_echoes_65535() {
    // xterm stores an explicit empty parameter as DEFAULT (-1), and its
    // unsigned 16-bit reply conversion prints that as 65535.
    assert_reply(b"\x1b[?63;n", b"\x1bP65535!~0000\x1b\\");
    assert_reply(b"\x1b[?63;;n", b"\x1bP65535!~0000\x1b\\");
}

#[test]
fn memory_checksum_pid_is_capped_at_65535() {
    assert_reply(b"\x1b[?63;65535n", b"\x1bP65535!~0000\x1b\\");
    assert_reply(b"\x1b[?63;70000n", b"\x1bP65535!~0000\x1b\\");
    assert_reply(b"\x1b[?63;4294967295n", b"\x1bP65535!~0000\x1b\\");

    let (mut state, rx) = make_state();
    let request = format!("\x1b[?63;{}n", "9".repeat(64));
    assert_eq!(
        reply_to(&mut state, &rx, request.as_bytes()),
        b"\x1bP65535!~0000\x1b\\"
    );
}

#[test]
fn parameters_after_the_second_are_ignored() {
    assert_reply(b"\x1b[?63;5;7;9n", b"\x1bP5!~0000\x1b\\");
    assert_reply(b"\x1b[?5;1;2n", b"\x1b[?0n");

    let (mut state, rx) = make_state();
    let request = format!("\x1b[?5;1;{}n", "9".repeat(64));
    assert_eq!(reply_to(&mut state, &rx, request.as_bytes()), b"\x1b[?0n");
}

#[test]
fn a_private_query_with_no_ps_gets_no_reply() {
    for request in [&b"\x1b[?n"[..], b"\x1b[?;n", b"\x1b[?;5n", b"\x1b[?;63;1n"] {
        let (mut state, rx) = make_state();
        assert_eq!(reply_to(&mut state, &rx, request), b"", "{request:?}");
    }
}

#[test]
fn a_private_ps_over_65535_is_capped_and_gets_no_reply() {
    for ps in ["65536", "99999", &"9".repeat(64)] {
        let (mut state, rx) = make_state();
        let request = format!("\x1b[?{ps}n");
        assert_eq!(
            reply_to(&mut state, &rx, request.as_bytes()),
            b"",
            "CSI ? {ps} n"
        );
    }
}

#[test]
fn s8c1t_frames_the_csi_replies_and_the_dcs_reply() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?5n"), b"\x9b?0n");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?26n"), b"\x9b?27;1;0;0n");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?25n"), b"\x9b?21n");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?62n"), b"\x9b0000*{");
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[?63;3n"),
        b"\x903!~0000\x9c"
    );
}

#[test]
fn plain_forms_of_the_private_only_queries_get_no_reply() {
    for ps in [15, 25, 26, 55, 56, 62, 63, 75, 85] {
        let (mut state, rx) = make_state();
        let request = format!("\x1b[{ps}n");
        assert_eq!(
            reply_to(&mut state, &rx, request.as_bytes()),
            b"",
            "CSI {ps} n must not be answered"
        );
    }
}

#[test]
fn queries_xterm_does_not_answer_get_no_reply() {
    // 53 has no case in xterm, and the rest are not DECDSR queries at all.
    for ps in [53, 54, 57, 99, 1000] {
        let (mut state, rx) = make_state();
        let request = format!("\x1b[?{ps}n");
        assert_eq!(
            reply_to(&mut state, &rx, request.as_bytes()),
            b"",
            "CSI ? {ps} n must not be answered"
        );
    }
}

#[test]
fn other_private_reports_are_unchanged() {
    assert_reply(b"\x1b[?6n", b"\x1b[?1;1;1R");
    // A fresh terminal's colour scheme is dark (contour: Ps = 1).
    assert_reply(b"\x1b[?996n", b"\x1b[?997;1n");
}

#[test]
fn every_reply_precedes_a_following_da1_in_the_same_read() {
    let da1: &[u8] = b"\x1b[?65;";
    let cases: [(&[u8], &[u8]); 10] = [
        (b"\x1b[?5n\x1b[c", b"\x1b[?0n"),
        (b"\x1b[?15n\x1b[c", b"\x1b[?13n"),
        (b"\x1b[?25n\x1b[c", b"\x1b[?21n"),
        (b"\x1b[?26n\x1b[c", b"\x1b[?27;1;0;0n"),
        (b"\x1b[?55n\x1b[c", b"\x1b[?53n"),
        (b"\x1b[?56n\x1b[c", b"\x1b[?57;0n"),
        (b"\x1b[?62n\x1b[c", b"\x1b[0000*{"),
        (b"\x1b[?63;1n\x1b[c", b"\x1bP1!~0000\x1b\\"),
        (b"\x1b[?75n\x1b[c", b"\x1b[?70n"),
        (b"\x1b[?85n\x1b[c", b"\x1b[?83n"),
    ];
    for (request, expected) in cases {
        let (mut state, rx) = make_state();
        let reply = reply_to(&mut state, &rx, request);
        let mut want = expected.to_vec();
        want.extend_from_slice(da1);
        assert!(
            reply.starts_with(&want),
            "reply to {request:?} must precede DA1, got {reply:?}"
        );
    }
}
