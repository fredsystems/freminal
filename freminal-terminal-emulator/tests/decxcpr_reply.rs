// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The cursor position report is framed for the request that asked for it,
//! driven end to end through the escape-sequence parser.
//!
//! xterm's DSR handling (`charproc.c`, the `6` case) answers `CSI 6 n` as a
//! plain CPR, `CSI row ; col R`, and answers the private `CSI ? 6 n` as DECXCPR,
//! `CSI ? row ; col ; page R`, with the page parameter present at VT420 level
//! and above (DEC STD 070). The row and column are the same in both forms.

use crossbeam_channel::Receiver;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 8;

fn make_state() -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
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
fn cpr_reply_has_no_private_introducer_or_page() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[3;5H");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[6n"), b"\x1b[3;5R");
}

#[test]
fn decxcpr_reply_carries_the_introducer_and_page() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[3;5H");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?6n"), b"\x1b[?3;5;1R");
}

#[test]
fn both_forms_are_margin_relative_under_decom() {
    let (mut state, rx) = make_state();
    // Region rows 3..=6, margins columns 3..=6, then origin mode; CUP is
    // relative to the region, so 2;2 lands on screen row 4, column 4.
    state.handle_incoming_data(b"\x1b[3;6r\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[2;2H");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[6n"), b"\x1b[2;2R");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?6n"), b"\x1b[?2;2;1R");
}

#[test]
fn both_forms_are_screen_relative_without_decom() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[3;6r\x1b[?69h\x1b[3;6s\x1b[4;4H");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[6n"), b"\x1b[4;4R");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?6n"), b"\x1b[?4;4;1R");
}

#[test]
fn both_forms_report_the_last_column_at_a_pending_wrap() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"abcdefghij");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[6n"), b"\x1b[1;10R");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?6n"), b"\x1b[?1;10;1R");
}

#[test]
fn both_forms_report_the_margin_column_at_a_pending_wrap_under_decom() {
    let (mut state, rx) = make_state();
    // Region rows 3..=6, margins columns 3..=6, origin mode: four characters
    // fill the margin span, leaving a pending wrap on its last column, which
    // is column 4 of the span.
    state.handle_incoming_data(b"\x1b[3;6r\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[1;1Habcd");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[6n"), b"\x1b[1;4R");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?6n"), b"\x1b[?1;4;1R");
}

#[test]
fn replies_use_the_8bit_introducer_under_s8c1t() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b G\x1b[3;5H");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[6n"), b"\x9b3;5R");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[?6n"), b"\x9b?3;5;1R");
}

#[test]
fn decxcpr_reply_precedes_a_following_da1_in_the_same_read() {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(b"\x1b[2;2H");
    let reply = reply_to(&mut state, &rx, b"\x1b[?6n\x1b[c");
    assert!(
        reply.starts_with(b"\x1b[?2;2;1R\x1b[?"),
        "DECXCPR must be answered before DA1, got {reply:?}"
    );
}
