// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `CSI 22 J` end to end through `TerminalState`: the primary screen is pushed
//! into the scrollback and left as `CSI 2 J` leaves it; on the alternate screen
//! it is `CSI 2 J`.

use freminal_common::{buffer_states::buffer_type::BufferType, pty_write::PtyWrite};
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 20;
const ROWS: usize = 5;

fn rig() -> TerminalState {
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    state
}

/// The text of every stored row, trailing blanks trimmed.
fn rows_text(state: &TerminalState) -> Vec<String> {
    let buffer = state.handler.buffer();
    buffer
        .rows()
        .iter()
        .map(|row| {
            let text: String = row
                .cells()
                .iter()
                .map(|cell| cell.into_utf8(buffer.clusters()))
                .collect();
            text.trim_end().to_owned()
        })
        .collect()
}

/// The text of the rows the screen shows.
fn screen_text(state: &TerminalState) -> Vec<String> {
    let all = rows_text(state);
    all[all.len() - ROWS..].to_vec()
}

#[test]
fn primary_screen_goes_into_the_scrollback_and_the_screen_is_blank() {
    let mut state = rig();
    state.handle_incoming_data(b"one\r\ntwo\r\nthree\r\nfour\r\nfive\r\nsix");
    let before = rows_text(&state);
    let cursor = state.handler.cursor_pos();

    state.handle_incoming_data(b"\x1b[22J");

    let after = rows_text(&state);
    assert_eq!(after.len(), before.len() + ROWS);
    assert_eq!(
        &after[..before.len()],
        &before[..],
        "old rows kept in order"
    );
    assert!(after.iter().any(|t| t == "six"), "the last line is kept");
    assert!(
        screen_text(&state).iter().all(String::is_empty),
        "the screen is blank"
    );
    let now = state.handler.cursor_pos();
    assert_eq!((now.x, now.y), (cursor.x, cursor.y), "cursor stays put");
}

#[test]
fn alternate_screen_behaves_as_ed2() {
    let mut with_22 = rig();
    let mut with_2 = rig();
    for state in [&mut with_22, &mut with_2] {
        state.handle_incoming_data(b"primary\r\n\x1b[?1049halt one\r\nalt two\r\nalt three");
        assert_eq!(state.handler.buffer().kind(), BufferType::Alternate);
    }

    with_22.handle_incoming_data(b"\x1b[22J");
    with_2.handle_incoming_data(b"\x1b[2J");

    assert_eq!(rows_text(&with_22), rows_text(&with_2));
    assert!(screen_text(&with_22).iter().all(String::is_empty));
    let (a, b) = (with_22.handler.cursor_pos(), with_2.handler.cursor_pos());
    assert_eq!((a.x, a.y), (b.x, b.y));

    // The primary screen is untouched by either.
    with_22.handle_incoming_data(b"\x1b[?1049l");
    assert!(rows_text(&with_22).iter().any(|t| t == "primary"));
}

#[test]
fn neighbouring_parameters_are_still_ignored() {
    for param in ["21", "23"] {
        let mut state = rig();
        state.handle_incoming_data(b"keep");
        state.handle_incoming_data(format!("\x1b[{param}J").as_bytes());
        assert!(
            rows_text(&state).iter().any(|t| t == "keep"),
            "CSI {param} J must not erase anything"
        );
    }
}
