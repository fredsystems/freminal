// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a resize joins and keeps apart: rows that really autowrapped join,
//! rows ended by a newline do not, and a row whose wrap an erase ended does
//! not.

use crossbeam_channel::Receiver;
use freminal_buffer::row::RowJoin;
use freminal_common::buffer_states::cluster_table::ClusterTable;
use freminal_terminal_emulator::{interface::TerminalEmulator, io::PtyWrite};

const NEW: RowJoin = RowJoin::NewLogicalLine;
const CONT: RowJoin = RowJoin::ContinueLogicalLine;

/// An emulator and the receiving end of its PTY channel, which a resize sends
/// on and so has to stay open.
fn emulator(cols: usize, height: usize) -> (TerminalEmulator, Receiver<PtyWrite>) {
    let (mut emu, rx) = TerminalEmulator::new_headless(Some(4000));
    resize(&mut emu, cols, height);
    (emu, rx)
}

fn resize(emu: &mut TerminalEmulator, cols: usize, height: usize) {
    assert!(emu.set_win_size(cols, height, 8, 16).is_ok());
}

/// Every row up to the last one holding text, with its join and its text
/// without trailing blanks.
fn rows(emu: &TerminalEmulator) -> Vec<(RowJoin, String)> {
    let clusters = ClusterTable::new();
    let mut rows: Vec<(RowJoin, String)> = emu
        .internal
        .handler
        .buffer()
        .rows()
        .iter()
        .map(|row| {
            let text: String = row
                .characters()
                .iter()
                .map(|cell| cell.into_utf8(&clusters))
                .collect();
            (row.join, text.trim_end().to_string())
        })
        .collect();
    while rows.last().is_some_and(|(_, text)| text.is_empty()) {
        rows.pop();
    }
    rows
}

fn expected(rows: &[(RowJoin, &str)]) -> Vec<(RowJoin, String)> {
    rows.iter()
        .map(|&(join, text)| (join, text.to_string()))
        .collect()
}

/// Three words padded to the 20 columns of the screen, `separator` between
/// them, and a prompt.
fn padded(separator: &str) -> String {
    ["alpha", "bravo", "charlie"]
        .map(|word| format!("{word:<20}"))
        .join(separator)
        + "\r\n$ "
}

#[test]
fn autowrapped_padded_rows_join_when_widened() {
    let (mut emu, _rx) = emulator(20, 8);
    emu.handle_incoming_data(padded("").as_bytes());

    resize(&mut emu, 50, 8);

    let rows = rows(&emu);
    assert_eq!(
        rows[0],
        (
            NEW,
            "alpha               bravo               charlie".to_string()
        )
    );
}

#[test]
fn newline_terminated_full_width_rows_never_join() {
    let (mut emu, _rx) = emulator(20, 12);
    emu.handle_incoming_data(padded("\r\n").as_bytes());

    for cols in [50, 15, 12, 20] {
        resize(&mut emu, cols, 12);

        let found = rows(&emu);
        for word in ["alpha", "bravo", "charlie"] {
            assert!(
                found.contains(&(NEW, word.to_string())),
                "{word} at {cols}: {found:?}"
            );
        }
    }
}

#[test]
fn autowrapped_rows_narrow_and_come_back() {
    let (mut emu, _rx) = emulator(20, 12);
    emu.handle_incoming_data(padded("").as_bytes());

    resize(&mut emu, 15, 12);
    assert_eq!(
        rows(&emu),
        expected(&[
            (NEW, "alpha"),
            (CONT, "     bravo"),
            (CONT, "          charl"),
            (CONT, "ie"),
            (NEW, "$"),
        ])
    );

    resize(&mut emu, 20, 12);
    assert_eq!(
        rows(&emu),
        expected(&[
            (NEW, "alpha"),
            (CONT, "bravo"),
            (CONT, "charlie"),
            (NEW, "$"),
        ])
    );
}

/// A wrapped line erased row by row, then two newline-terminated lines
/// printed in its place.
#[test]
fn lines_printed_over_an_erased_wrap_stay_apart_when_widened() {
    let (mut emu, _rx) = emulator(20, 8);
    emu.handle_incoming_data(&[b'x'; 30]);
    emu.handle_incoming_data(b"\x1b[A\r\x1b[2K\x1b[B\r\x1b[2K\x1b[Aone\r\ntwo\r\n$ ");

    resize(&mut emu, 50, 8);

    assert_eq!(
        rows(&emu),
        expected(&[(NEW, "one"), (NEW, "two"), (NEW, "$")])
    );
}

#[test]
fn an_erase_of_a_wrapped_row_decides_the_join_of_the_next() {
    let cases: [(&str, &str, RowJoin); 13] = [
        ("EL 0 from column 0", "\r\x1b[K", NEW),
        ("EL 0 from mid-row", "\x1b[6G\x1b[K", NEW),
        ("EL 1 on the last column", "\x1b[20G\x1b[1K", NEW),
        ("EL 2", "\x1b[2K", NEW),
        ("ECH", "\x1b[6G\x1b[3X", NEW),
        ("DCH", "\x1b[6G\x1b[3P", NEW),
        ("EL 1 mid-row", "\x1b[6G\x1b[1K", CONT),
        ("ICH", "\x1b[6G\x1b[3@", CONT),
        ("ED 0 from home", "\x1b[J", NEW),
        ("ED 0 mid-row", "\x1b[6G\x1b[J", NEW),
        ("ED 1 from the row below", "\x1b[2;1H\x1b[1J", NEW),
        ("ED 2", "\x1b[2J", NEW),
        ("DECALN", "\x1b#8", CONT),
    ];
    for (case, erase, join) in cases {
        let (mut emu, _rx) = emulator(20, 8);
        emu.handle_incoming_data(&[b'x'; 30]);
        emu.handle_incoming_data(b"\x1b[1;1H");

        emu.handle_incoming_data(erase.as_bytes());

        // Not `rows`, which leaves out the blank rows an erase can leave.
        assert_eq!(emu.internal.handler.buffer().rows()[1].join, join, "{case}");
    }
}

/// A wrapped line whose first row is the last scrollback row, then a full
/// clear and a prompt.
#[test]
fn output_after_a_full_clear_does_not_join_the_scrollback() {
    for (case, clear) in [("ED 2", "\x1b[H\x1b[2J"), ("ED 0", "\x1b[H\x1b[J")] {
        let (mut emu, _rx) = emulator(20, 4);
        emu.handle_incoming_data(&[b'x'; 30]);
        emu.handle_incoming_data(b"\r\n\r\n\r\n");
        assert_eq!(
            rows(&emu),
            expected(&[(NEW, &"x".repeat(20)), (CONT, &"x".repeat(10))]),
            "{case}: setup"
        );

        emu.handle_incoming_data(clear.as_bytes());
        emu.handle_incoming_data(b"$ new");
        resize(&mut emu, 50, 4);

        assert_eq!(
            rows(&emu),
            expected(&[(NEW, &"x".repeat(20)), (NEW, "$ new")]),
            "{case}"
        );
    }
}
