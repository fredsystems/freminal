// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `CSI s` against left and right margin mode (DECLRMM, `?69`), end to end
//! through the parser. xterm's `CASE_ANSI_SC` (`charproc.c`): with DECLRMM set
//! every `CSI s`, bare or not, is DECSLRM (left defaults to 1, right to the
//! width when missing, 0 or past the width, and only when right is greater
//! than left are the margins set and the cursor homed); with it reset only a
//! bare `CSI s` saves the cursor (SCOSC), and one with parameters does nothing.
//!
//! `ESC 7` and `CSI s` share one save slot, so a position saved with `ESC 7`
//! first shows whether a later `CSI s` saved over it.

use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 10;
const ROWS: usize = 6;

fn run(stream: &[u8]) -> TerminalState {
    // The receiver is dropped: nothing in these streams needs a reply.
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    state.handle_incoming_data(stream);
    state
}

/// The cursor as `(column, row)` on the screen.
fn cursor(state: &TerminalState) -> (usize, usize) {
    let pos = state.handler.buffer().cursor_screen_pos();
    (pos.x, pos.y)
}

const fn margins(state: &TerminalState) -> (usize, usize) {
    state.handler.buffer().left_right_margins()
}

#[test]
fn a_bare_csi_s_with_declrmm_set_resets_the_margins_homes_the_cursor_and_saves_nothing() {
    // The cursor is saved at column 5, row 2 with `ESC 7`, margins are set, and
    // the cursor moved; the bare `CSI s` then resets the margins and homes.
    let mut state = run(b"\x1b[2;5H\x1b7\x1b[?69h\x1b[3;6s\x1b[4;4H\x1b[s");
    assert_eq!(margins(&state), (0, COLS - 1));
    assert_eq!(cursor(&state), (0, 0));

    // `CSI u` goes back to the `ESC 7` position: the `CSI s` saved nothing.
    state.handle_incoming_data(b"\x1b[u");
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn csi_s_with_parameters_under_declrmm_still_sets_the_margins() {
    let state = run(b"\x1b[?69h\x1b[4;2H\x1b[3;6s");
    assert_eq!(margins(&state), (2, 5));
    assert_eq!(cursor(&state), (0, 0));
}

#[test]
fn csi_s_with_only_a_left_margin_runs_the_right_margin_to_the_width() {
    let state = run(b"\x1b[?69h\x1b[4s");
    assert_eq!(margins(&state), (3, COLS - 1));
}

#[test]
fn an_invalid_decslrm_under_declrmm_changes_nothing_and_does_not_home() {
    let state = run(b"\x1b[?69h\x1b[3;6s\x1b[2;4H\x1b[6;3s");
    assert_eq!(margins(&state), (2, 5));
    assert_eq!(cursor(&state), (3, 1));

    // Equal margins are invalid too.
    let state = run(b"\x1b[?69h\x1b[3;6s\x1b[2;4H\x1b[5;5s");
    assert_eq!(margins(&state), (2, 5));
    assert_eq!(cursor(&state), (3, 1));
}

#[test]
fn a_bare_csi_s_with_declrmm_reset_saves_the_cursor() {
    let state = run(b"\x1b[2;5H\x1b[s\x1b[4;4H\x1b[u");
    assert_eq!(cursor(&state), (4, 1));
}

#[test]
fn csi_s_with_parameters_and_declrmm_reset_saves_nothing() {
    for params in [&b"3;6"[..], b"0", b"3"] {
        let mut stream = b"\x1b[2;5H\x1b7\x1b[4;4H\x1b[".to_vec();
        stream.extend_from_slice(params);
        stream.extend_from_slice(b"s\x1b[u");
        let state = run(&stream);
        assert_eq!(cursor(&state), (4, 1), "CSI {params:?} s");
        assert_eq!(margins(&state), (0, COLS - 1), "CSI {params:?} s");
    }
}
