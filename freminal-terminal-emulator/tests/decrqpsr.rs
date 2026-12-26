// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! DECRQPSR (`CSI Ps $ w`) end to end, through the escape-sequence parser: the
//! cursor information report (DECCIR, `DCS 1 $ u ... ST`) and the tab stop
//! report (DECTABSR, `DCS 2 $ u ... ST`), and DECRQTSR (`CSI Ps $ u`), which is
//! recognised and never answered.
//!
//! The DECCIR byte layout is xterm's (`charproc.c`, `CASE_DECRQPSR`): `Pr ; Pc
//! ; Pp ; Srend ; Satt ; Sflag ; Pgl ; Pgr ; Scss ; Sdesig`, for example
//! `1;1;1;@;@;@;0;2;@;BBBB` in the power-on state (DEC STD 070 §5.13.2, VT510
//! DECCIR and DECTABSR).

use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use crossbeam_channel::{Receiver, bounded, unbounded};
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::{
    interface::{MAX_QUEUED_REPLY_BYTES, REPLY_QUEUE_CAPACITY},
    state::internal::TerminalState,
};

const ROWS: usize = 8;

fn make_state(cols: usize) -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(cols, ROWS, 8, 16);
    (state, rx)
}

fn drain(rx: &Receiver<PtyWrite>) -> Vec<u8> {
    let mut reply = Vec::new();
    while let Ok(PtyWrite::Write(bytes)) = rx.try_recv() {
        reply.extend_from_slice(&bytes);
    }
    reply
}

/// Feed `input` and return every byte written back to the application.
fn reply_to(state: &mut TerminalState, rx: &Receiver<PtyWrite>, input: &[u8]) -> Vec<u8> {
    drain(rx);
    state.handle_incoming_data(input);
    drain(rx)
}

/// The full 7-bit DECCIR reply carrying `fields` (everything after `1$u`).
fn deccir(fields: &str) -> Vec<u8> {
    format!("\x1bP1$u{fields}\x1b\\").into_bytes()
}

/// Wrap `inner` exactly as tmux does: `ESC P tmux; <ESC-doubled inner> ESC \`.
fn tmux_wrap(inner: &[u8]) -> Vec<u8> {
    let mut out = b"\x1bPtmux;".to_vec();
    for &b in inner {
        if b == 0x1b {
            out.push(0x1b);
        }
        out.push(b);
    }
    out.extend_from_slice(b"\x1b\\");
    out
}

const DEFAULT_80_COLUMN_STOPS: &[u8] = b"\x1bP2$u9/17/25/33/41/49/57/65/73\x1b\\";

// ─── DECTABSR ───────────────────────────────────────────────────────────────

#[test]
fn tab_stop_report_lists_the_default_stops() {
    let (mut state, rx) = make_state(80);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[2$w"),
        DEFAULT_80_COLUMN_STOPS
    );
}

#[test]
fn tab_stop_report_with_no_stops_is_just_the_prefix() {
    let (mut state, rx) = make_state(80);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[3g\x1b[2$w"),
        b"\x1bP2$u\x1b\\"
    );
}

#[test]
fn tab_stop_report_follows_custom_stops_including_the_first_and_last_column() {
    let (mut state, rx) = make_state(20);
    // Clear everything, then set stops on columns 1, 5 and 20 (the last).
    let input = b"\x1b[3g\x1b[1G\x1bH\x1b[5G\x1bH\x1b[20G\x1bH\x1b[2$w";
    assert_eq!(reply_to(&mut state, &rx, input), b"\x1bP2$u1/5/20\x1b\\");
}

#[test]
fn tab_stop_report_omits_stops_beyond_a_narrowed_width() {
    let (mut state, rx) = make_state(40);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[2$w"),
        b"\x1bP2$u9/17/25/33\x1b\\"
    );
    state.set_win_size(20, ROWS, 8, 16);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[2$w"),
        b"\x1bP2$u9/17\x1b\\"
    );
}

#[test]
fn tab_stop_report_uses_the_8bit_framing_under_s8c1t() {
    let (mut state, rx) = make_state(20);
    state.handle_incoming_data(b"\x1b G");
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[2$w"), b"\x902$u9/17\x9c");
}

#[test]
fn tab_stop_report_precedes_a_following_da1_in_the_same_read() {
    let (mut state, rx) = make_state(80);
    let reply = reply_to(&mut state, &rx, b"\x1b[2$w\x1b[c");
    assert!(
        reply.starts_with(DEFAULT_80_COLUMN_STOPS),
        "DECTABSR must be answered before DA1, got {reply:?}"
    );
    assert!(reply[DEFAULT_80_COLUMN_STOPS.len()..].starts_with(b"\x1b[?65;"));
}

#[test]
fn tab_stop_report_through_tmux_passthrough_is_not_wrapped() {
    let (mut state, rx) = make_state(80);
    let reply = reply_to(&mut state, &rx, &tmux_wrap(b"\x1b[2$w"));
    assert_eq!(reply, DEFAULT_80_COLUMN_STOPS);
}

/// Every column of a very wide screen holds a stop: the reply lists them all,
/// as one message, through the byte-budgeted reply queue, and its length is
/// bounded by the width.
#[test]
fn tab_stop_report_at_a_large_width_is_complete_and_one_bounded_reply() {
    const WIDTH: usize = 4000;

    let (tx, rx) = bounded::<PtyWrite>(REPLY_QUEUE_CAPACITY);
    let queued = Arc::new(AtomicUsize::new(0));
    let mut state = TerminalState::new(tx, None);
    state.handler.set_reply_budget(Arc::clone(&queued));
    state.set_win_size(WIDTH, ROWS, 8, 16);

    let mut setup = b"\x1b[3g".to_vec();
    for column in 1..=WIDTH {
        setup.extend_from_slice(format!("\x1b[{column}G\x1bH").as_bytes());
    }
    state.handle_incoming_data(&setup);
    assert_eq!(rx.len(), 0, "setting stops must not reply");

    state.handle_incoming_data(b"\x1b[2$w");

    assert_eq!(
        rx.len(),
        1,
        "the whole list is a single reply, not a stream"
    );
    assert_eq!(state.handler.dropped_replies(), 0);
    let Ok(PtyWrite::Write(reply)) = rx.try_recv() else {
        panic!("expected one reply");
    };

    // The reply is every column 1 to WIDTH, so only its ends and its exact
    // length need spelling out: 1/2/.../9/10/ ... /3998/3999/4000.
    assert!(
        reply.starts_with(b"\x1bP2$u1/2/3/4/5/6/7/8/9/10/"),
        "{:?}",
        &reply[..40]
    );
    assert!(reply.ends_with(b"/3998/3999/4000\x1b\\"));
    // Framing (2 + 2), the `2$u` prefix (3), the digits of 9 one-digit, 90
    // two-digit, 900 three-digit and 3001 four-digit columns, and one
    // separator between each pair of the 4000 columns.
    let length = (2 + 2) + 3 + (9 + 90 * 2 + 900 * 3 + 3001 * 4) + 3999;
    assert_eq!(reply.len(), length, "no stop may be dropped");
    assert!(
        reply.len() < MAX_QUEUED_REPLY_BYTES,
        "a full-width report fits the reply byte budget"
    );
    // The reply went through the queue path that counts bytes.
    assert_eq!(queued.load(Ordering::Relaxed), reply.len());
}

// ─── DECCIR ─────────────────────────────────────────────────────────────────

#[test]
fn cursor_information_default_state() {
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[1$w"),
        b"\x1bP1$u1;1;1;@;@;@;0;2;@;BBBB\x1b\\"
    );
}

#[test]
fn cursor_information_reports_the_absolute_one_based_position() {
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[3;5H\x1b[1$w"),
        deccir("3;5;1;@;@;@;0;2;@;BBBB")
    );
}

#[test]
fn cursor_information_rendition_bits() {
    let cases: &[(&str, &str)] = &[
        ("\x1b[1m", "A"),
        ("\x1b[4m", "B"),
        ("\x1b[1;4m", "C"),
        ("\x1b[5m", "D"),
        ("\x1b[6m", "D"),
        ("\x1b[7m", "H"),
        ("\x1b[1;4;5;7m", "O"),
        // Faint is not bold.
        ("\x1b[2m", "@"),
        // Every underline style sets the underline bit.
        ("\x1b[4:2m", "B"),
        ("\x1b[4:3m", "B"),
        ("\x1b[4:4m", "B"),
        ("\x1b[4:5m", "B"),
        ("\x1b[21m", "B"),
        // Reset clears them.
        ("\x1b[1;4;7m\x1b[0m", "@"),
    ];
    for &(sgr, rendition) in cases {
        let (mut state, rx) = make_state(10);
        let input = format!("{sgr}\x1b[1$w");
        assert_eq!(
            reply_to(&mut state, &rx, input.as_bytes()),
            deccir(&format!("1;1;1;{rendition};@;@;0;2;@;BBBB")),
            "{sgr:?}"
        );
    }
}

#[test]
fn cursor_information_flag_bits() {
    let (mut state, rx) = make_state(10);
    // Origin mode alone.
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[?6h\x1b[1$w"),
        deccir("1;1;1;@;@;A;0;2;@;BBBB")
    );

    // A pending wrap alone: ten characters fill the ten columns.
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"abcdefghij\x1b[1$w"),
        deccir("1;10;1;@;@;H;0;2;@;BBBB")
    );

    // SS2 and SS3 pending.
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1bN\x1b[1$w"),
        deccir("1;1;1;@;@;B;0;2;@;BBBB")
    );
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1bO\x1b[1$w"),
        deccir("1;1;1;@;@;D;0;2;@;BBBB")
    );
}

#[test]
fn cursor_information_combines_origin_mode_pending_wrap_and_single_shift() {
    let (mut state, rx) = make_state(10);
    // Region rows 3..=6, margins columns 3..=6, origin mode: four characters
    // fill the margin span, leaving a pending wrap on the margin's last column
    // (screen row 3, column 6). SS3 then goes pending.
    let input = b"\x1b[3;6r\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[1;1Habcd\x1bO\x1b[1$w";
    assert_eq!(
        reply_to(&mut state, &rx, input),
        deccir("3;6;1;@;@;M;0;2;@;BBBB")
    );
}

#[test]
fn cursor_information_position_is_absolute_under_origin_mode() {
    // CUP 2;2 under DECOM is region-relative; DECCIR still reports the screen
    // position, unlike CPR (which answers 2;2 here).
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[3;6r\x1b[?6h\x1b[2;2H\x1b[1$w"),
        deccir("4;2;1;@;@;A;0;2;@;BBBB")
    );
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[6n"), b"\x1b[2;2R");
}

#[test]
fn cursor_information_position_is_absolute_under_origin_mode_with_margins() {
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(
            &mut state,
            &rx,
            b"\x1b[3;6r\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[2;2H\x1b[1$w"
        ),
        deccir("4;4;1;@;@;A;0;2;@;BBBB")
    );
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[6n"), b"\x1b[2;2R");
}

#[test]
fn cursor_information_reports_the_invoked_sets() {
    let cases: &[(&[u8], &str)] = &[
        // SO (G1 into GL), SI back.
        (b"\x0e", "1;2"),
        (b"\x0e\x0f", "0;2"),
        // LS2 and LS3 into GL.
        (b"\x1bn", "2;2"),
        (b"\x1bo", "3;2"),
        // LS1R, LS2R, LS3R into GR.
        (b"\x1b~", "0;1"),
        (b"\x1b}", "0;2"),
        (b"\x1b|", "0;3"),
    ];
    for &(input, pg) in cases {
        let (mut state, rx) = make_state(10);
        let mut request = input.to_vec();
        request.extend_from_slice(b"\x1b[1$w");
        assert_eq!(
            reply_to(&mut state, &rx, &request),
            deccir(&format!("1;1;1;@;@;@;{pg};@;BBBB")),
            "{input:?}"
        );
    }
}

#[test]
fn cursor_information_reports_the_designated_sets() {
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b)0\x1b*A\x1b[1$w"),
        deccir("1;1;1;@;@;@;0;2;@;B0AB")
    );
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b(A\x1b+0\x1b[1$w"),
        deccir("1;1;1;@;@;@;0;2;@;A0A0")
    );
}

#[test]
fn cursor_information_on_the_alternate_screen() {
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[?1049h\x1b[4;7H\x1b[1m\x1b[1$w"),
        deccir("4;7;1;A;@;@;0;2;@;BBBB")
    );
}

#[test]
fn cursor_information_uses_the_8bit_framing_under_s8c1t() {
    let (mut state, rx) = make_state(10);
    state.handle_incoming_data(b"\x1b G");
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[1$w"),
        b"\x901$u1;1;1;@;@;@;0;2;@;BBBB\x9c"
    );
}

#[test]
fn cursor_information_precedes_a_following_da1_in_the_same_read() {
    let (mut state, rx) = make_state(10);
    let reply = reply_to(&mut state, &rx, b"\x1b[1$w\x1b[c");
    let report = deccir("1;1;1;@;@;@;0;2;@;BBBB");
    assert!(
        reply.starts_with(&report),
        "DECCIR must be answered before DA1, got {reply:?}"
    );
    assert!(reply[report.len()..].starts_with(b"\x1b[?65;"));
}

#[test]
fn cursor_information_through_tmux_passthrough_is_not_wrapped() {
    let (mut state, rx) = make_state(10);
    let reply = reply_to(&mut state, &rx, &tmux_wrap(b"\x1b[1$w"));
    assert_eq!(reply, deccir("1;1;1;@;@;@;0;2;@;BBBB"));
}

// ─── Requests that get no report ────────────────────────────────────────────

#[test]
fn requests_that_name_no_report_get_no_reply() {
    for request in [
        &b"\x1b[0$w"[..],
        b"\x1b[$w",
        b"\x1b[3$w",
        b"\x1b[99$w",
        b"\x1b[1:2$w",
        b"\x1b[99999999999999999999999$w",
        b"\x1b[?1$w",
        // DECRQTSR is recognised and never answered, for every Ps.
        b"\x1b[$u",
        b"\x1b[0$u",
        b"\x1b[1$u",
        b"\x1b[2$u",
    ] {
        let (mut state, rx) = make_state(10);
        assert_eq!(
            reply_to(&mut state, &rx, request),
            b"",
            "{}",
            String::from_utf8_lossy(request)
        );
    }
}

#[test]
fn only_the_first_parameter_selects_the_report() {
    let (mut state, rx) = make_state(10);
    assert_eq!(
        reply_to(&mut state, &rx, b"\x1b[1;2$w"),
        deccir("1;1;1;@;@;@;0;2;@;BBBB")
    );
    assert_eq!(reply_to(&mut state, &rx, b"\x1b[0;1$w"), b"");
}

/// A report the byte budget would drop is counted as dropped and never built
/// or sent: the budget stays as it was and nothing reaches the queue.
#[test]
fn a_tab_stop_report_over_the_budget_is_counted_dropped_and_not_sent() {
    let (tx, rx) = unbounded::<PtyWrite>();
    let queued = Arc::new(AtomicUsize::new(MAX_QUEUED_REPLY_BYTES - 1));
    let mut state = TerminalState::new(tx, None);
    state.handler.set_reply_budget(Arc::clone(&queued));
    state.set_win_size(80, ROWS, 8, 16);

    state.handle_incoming_data(b"\x1b[2$w");

    assert_eq!(state.handler.dropped_replies(), 1);
    assert_eq!(rx.len(), 0, "nothing is sent");
    assert_eq!(queued.load(Ordering::Relaxed), MAX_QUEUED_REPLY_BYTES - 1);

    // With room, the same request is answered and not counted as dropped.
    queued.store(0, Ordering::Relaxed);
    state.handle_incoming_data(b"\x1b[2$w");
    assert_eq!(state.handler.dropped_replies(), 1);
    assert_eq!(rx.len(), 1);
}
