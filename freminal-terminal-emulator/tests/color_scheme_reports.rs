// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The colour-scheme query (`CSI ? 996 n`) and the `?2031` unsolicited
//! colour-scheme report, end to end through `TerminalState`.
//!
//! Contour's "Dark and Light Mode detection" extension defines both: the
//! report is `CSI ? 997 ; Ps n` with `Ps = 1` for dark and `Ps = 2` for
//! light, sent in answer to `CSI ? 996 n` and, while `?2031` is set, each
//! time the terminal's colour scheme changes.

use crossbeam_channel::Receiver;
use freminal_common::buffer_states::modes::theme::ColorScheme;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

fn make_state() -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    (TerminalState::new(tx, None), rx)
}

/// Every `PtyWrite::Write` waiting on `rx`, one entry per message.
fn writes(rx: &Receiver<PtyWrite>) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    while let Ok(msg) = rx.try_recv() {
        if let PtyWrite::Write(bytes) = msg {
            out.push(bytes);
        }
    }
    out
}

fn feed(state: &mut TerminalState, rx: &Receiver<PtyWrite>, input: &[u8]) -> Vec<u8> {
    let _ = writes(rx);
    state.handle_incoming_data(input);
    writes(rx).concat()
}

#[test]
fn query_answers_dark_by_default() {
    let (mut state, rx) = make_state();
    assert_eq!(feed(&mut state, &rx, b"\x1b[?996n"), b"\x1b[?997;1n");
}

#[test]
fn query_answers_the_pushed_scheme() {
    let (mut state, rx) = make_state();
    state.set_color_scheme(ColorScheme::Light);
    assert_eq!(feed(&mut state, &rx, b"\x1b[?996n"), b"\x1b[?997;2n");
    state.set_color_scheme(ColorScheme::Dark);
    assert_eq!(feed(&mut state, &rx, b"\x1b[?996n"), b"\x1b[?997;1n");
}

#[test]
fn query_reply_is_eight_bit_under_s8c1t() {
    let (mut state, rx) = make_state();
    state.set_color_scheme(ColorScheme::Light);
    assert_eq!(feed(&mut state, &rx, b"\x1b G\x1b[?996n"), b"\x9b?997;2n");
}

#[test]
fn query_reply_precedes_a_following_da1_in_the_same_read() {
    let (mut state, rx) = make_state();
    state.set_color_scheme(ColorScheme::Light);
    let reply = feed(&mut state, &rx, b"\x1b[?996n\x1b[c");
    assert!(
        reply.starts_with(b"\x1b[?997;2n\x1b[?65;"),
        "the ?996 reply must precede DA1, got {reply:?}"
    );
}

#[test]
fn a_change_with_2031_set_sends_exactly_one_report() {
    let (mut state, rx) = make_state();
    let _ = feed(&mut state, &rx, b"\x1b[?2031h");

    state.set_color_scheme(ColorScheme::Light);
    assert_eq!(writes(&rx), vec![b"\x1b[?997;2n".to_vec()]);

    state.set_color_scheme(ColorScheme::Dark);
    assert_eq!(writes(&rx), vec![b"\x1b[?997;1n".to_vec()]);
}

#[test]
fn the_unsolicited_report_is_eight_bit_under_s8c1t() {
    let (mut state, rx) = make_state();
    let _ = feed(&mut state, &rx, b"\x1b G\x1b[?2031h");
    state.set_color_scheme(ColorScheme::Light);
    assert_eq!(writes(&rx), vec![b"\x9b?997;2n".to_vec()]);
}

#[test]
fn a_change_with_2031_reset_sends_nothing() {
    let (mut state, rx) = make_state();
    state.set_color_scheme(ColorScheme::Light);
    assert_eq!(
        writes(&rx),
        Vec::<Vec<u8>>::new(),
        "?2031 is reset by default"
    );

    let _ = feed(&mut state, &rx, b"\x1b[?2031h\x1b[?2031l");
    state.set_color_scheme(ColorScheme::Dark);
    assert_eq!(writes(&rx), Vec::<Vec<u8>>::new(), "?2031 was reset again");
}

#[test]
fn a_push_of_the_unchanged_scheme_sends_nothing() {
    let (mut state, rx) = make_state();
    let _ = feed(&mut state, &rx, b"\x1b[?2031h");

    state.set_color_scheme(ColorScheme::Dark);
    assert_eq!(
        writes(&rx),
        Vec::<Vec<u8>>::new(),
        "dark is already the scheme"
    );

    state.set_color_scheme(ColorScheme::Light);
    let _ = writes(&rx);
    state.set_color_scheme(ColorScheme::Light);
    assert_eq!(
        writes(&rx),
        Vec::<Vec<u8>>::new(),
        "light is already the scheme"
    );
}

#[test]
fn enabling_2031_does_not_itself_send_a_report() {
    let (mut state, rx) = make_state();
    state.set_color_scheme(ColorScheme::Light);
    assert_eq!(feed(&mut state, &rx, b"\x1b[?2031h"), Vec::<u8>::new());
}
