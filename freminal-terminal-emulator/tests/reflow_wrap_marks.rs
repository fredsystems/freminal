// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! What a resize joins and keeps apart: rows that really autowrapped join,
//! rows ended by a newline do not, and a row whose wrap an erase ended does
//! not.

use std::fmt::Write as _;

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
        ("EL 0 from mid-row", "\x1b[6G\x1b[K", CONT),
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

/// What fish 4 wrote at 20 columns, recorded from the shell: the first prompt,
/// typing `echo a` and fourteen U+4E2D, moving the cursor to the start of the
/// command and then right inside its first row, and typing `Z` there.
///
/// Fish redraws the first row from the cursor and sends EL 0 over the one
/// column the next wide character did not fit in.
///
/// The directory name in the prompt and title has been changed, to another of
/// the same width.
const FISH_INSERT: [&[u8]; 5] = [
    b"\x1b[?u\x1b[>0q\x1b]11;?\x1b\\\x1b[?1049h\x1bP+q696e646e\x1b\\\x1bP+q71756572792d6f732d6e616d65\x1b\\\x1b[?1049l\x1b[0c\r\x1b]0;/t/o/my-folders\x1b\\\x1b[m\x1b]11;?\x1b\\\x1b[6n\x1b[0c\x1b[?2004h\x1b[?2031h\x1b[>4;1m\x1b=\x1b]133;A;click_events=1\x1b\\\xe2\x80\xa6\x1b[mo\x1b[m /t/o/my-folders\x1b[m\x1b[m> \x1b]133;B\x1b\\\r\n\x1b[K",
    b"\x1b[A\xe2\x80\xa6\x1b[mo\x1b[m /t/o/my-folders\x1b[m\x1b[m> \x1b]133;B\x1b\\echo \r\x1b[5Ca\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\r\x1b[14C\x1b[A\x1b[A\r\xe2\x80\xa6\x1b[mo\x1b[m /t/o/my-folders\x1b[m\x1b[m> \x1b]133;B\x1b\\echo a\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\r\x1b[14C",
    b"\r\x1b[A",
    b"\x1b[C\r\x1b[2C\r\x1b[3C\r\x1b[4C\r\x1b[5C\r\x1b[6C\r\x1b[8C",
    b"Z\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\xe4\xb8\xad\x1b[K\r\n\x1b[14C\xe4\xb8\xad\r\x1b[A\x1b[9C",
];

#[test]
fn fish_inserting_before_a_wide_character_keeps_the_line_wrapped() {
    let (mut emu, _rx) = emulator(20, 8);
    for output in FISH_INSERT {
        emu.handle_incoming_data(output);
    }
    // `Z` went in after the first of the wide characters.
    let edited = format!("echo a\u{4e2d}Z{}", "\u{4e2d}".repeat(13));
    let line = rows(&emu)
        .iter()
        .position(|(_, text)| text.starts_with("echo a"))
        .expect("the edited line is on the screen");
    assert_eq!(emu.internal.handler.buffer().rows()[line + 1].join, CONT);
    assert_eq!(copied(&emu, line, line + 1), edited);

    resize(&mut emu, 60, 8);

    let line = rows(&emu)
        .iter()
        .position(|(_, text)| text.contains("echo a"))
        .expect("the edited line is on the screen");
    let widened = copied(&emu, line, line);
    assert!(widened.ends_with(&edited), "{widened:?}");
}

/// The text a copy of the rows `first` to `last` gives.
fn copied(emu: &TerminalEmulator, first: usize, last: usize) -> String {
    let buffer = emu.internal.handler.buffer();
    buffer.extract_text(
        buffer.row_number_at(first),
        0,
        buffer.row_number_at(last),
        buffer.terminal_width() - 1,
    )
}

/// An old line of wide characters wrapped over the first two rows, `bytes`
/// written from the top left.
fn over_an_old_wrap(bytes: &str) -> TerminalEmulator {
    let (mut emu, rx) = emulator(20, 8);
    // The channel only has to stay open for resizes.
    std::mem::forget(rx);
    emu.handle_incoming_data("\u{4e2d}".repeat(15).as_bytes());
    assert_eq!(emu.internal.handler.buffer().rows()[1].join, CONT, "setup");
    emu.handle_incoming_data(b"\x1b[H");
    emu.handle_incoming_data(bytes.as_bytes());
    emu
}

#[test]
fn lines_each_cleared_as_they_are_printed_over_an_old_wrap_stay_apart() {
    let cases = [
        ("EL 2", "\x1b[2Kone\r\n\x1b[2Ktwo"),
        ("EL 0 before the text", "\x1b[Kone\r\n\x1b[Ktwo"),
    ];
    for (case, bytes) in cases {
        let mut emu = over_an_old_wrap(bytes);

        resize(&mut emu, 60, 8);

        assert_eq!(
            rows(&emu),
            expected(&[(NEW, "one"), (NEW, "two")]),
            "{case}"
        );
    }
}

/// `bytes` on a `cols` by `height` screen, then the margins turned off and the
/// screen widened to 30 columns: every row holding text.
fn widened(cols: usize, height: usize, bytes: &str) -> Vec<(RowJoin, String)> {
    let (mut emu, _rx) = emulator(cols, height);
    emu.handle_incoming_data(bytes.as_bytes());
    emu.handle_incoming_data(b"\x1b[?69l");
    resize(&mut emu, 30, height);
    rows(&emu)
}

/// EL 0 past column 0 over columns that hold nothing leaves the line whole.
#[test]
fn el_0_over_an_empty_gap_keeps_the_line_whole() {
    let cases = [
        (
            "under a left margin",
            (12, 5),
            "\x1b[?69h\x1b[3;10s\x1b[1;3Habcdefg\u{4e2d}kl\x1b[1;10H\x1b[K",
            "  abcdefg  \u{4e2d} kl",
        ),
        (
            "with the margins off again",
            (12, 5),
            "\x1b[?69h\x1b[3;10s\x1b[1;3Habcdefg\u{4e2d}kl\x1b[?69l\x1b[1;10H\x1b[K",
            "  abcdefg  \u{4e2d} kl",
        ),
        (
            "after a scroll inside margins",
            (10, 2),
            "\x1b[?69h\x1b[1;4s\x1b[1;1Habcdef\x1b[1;6s\x1b[2;1HABCDE\u{4e2d}G\x1b[?69l\x1b[1;6H\x1b[K",
            "ABCDE\u{4e2d} G",
        ),
        (
            "at a right margin with the margins off again",
            (12, 5),
            "\x1b[?69h\x1b[1;8s\x1b[1;1Habcdefg\u{4e2d}kl\x1b[?69l\x1b[1;9H\x1b[K",
            "abcdefg\u{4e2d} kl",
        ),
        (
            "with text left of the margin and the margins off again",
            (12, 5),
            "\x1b[2;1HP\x1b[?69h\x1b[3;10s\x1b[1;3Habcdefg\u{4e2d}kl\x1b[?69l\x1b[1;10H\x1b[K",
            "  abcdefgP \u{4e2d} kl",
        ),
    ];
    for (case, (cols, height), bytes, line) in cases {
        assert_eq!(
            widened(cols, height, bytes),
            expected(&[(NEW, line)]),
            "{case}"
        );
    }
}

#[test]
fn a_combining_mark_after_el_2_is_dropped_as_after_a_newline() {
    let erased = widened(
        10,
        5,
        "abcdefghijklm\x1b[1;1H\x1b[2Kabcdefghij\x1b[2;1H\u{301}",
    );
    let newline = widened(10, 5, "abcdefghij\r\nklm\x1b[2;1H\u{301}");

    assert_eq!(erased, newline);
    assert_eq!(erased, expected(&[(NEW, "abcdefghij"), (NEW, "klm")]));
}

#[test]
fn words_cleared_over_an_erased_narrow_wrap_stay_apart() {
    let cases = [
        ("EL 2", "\x1b[2Kone\r\n\x1b[2Ktwo"),
        ("EL 0 before the text", "\x1b[Kone\r\n\x1b[Ktwo"),
    ];
    for (case, bytes) in cases {
        let rows = widened(10, 4, &format!("abcdefghijklm\x1b[H{bytes}"));
        assert_eq!(rows, expected(&[(NEW, "one"), (NEW, "two")]), "{case}");
    }
}

/// A known limit: an EL 0 after a word starts past column 0, so it leaves the
/// old wrap, and the next word joins the first.
#[test]
fn words_each_cleared_after_they_are_printed_over_an_old_wrap_join() {
    let rows = widened(10, 4, "abcdefghijklm\x1b[Hone\x1b[K\r\ntwo\x1b[K");

    assert_eq!(rows, expected(&[(NEW, "onetwo")]));
}

/// With reverse wraparound on, a backspace from the second row of a line that
/// EL 0 cleared part of the first row of still steps back up, so the letter
/// written there overwrites none of the second row.
#[test]
fn a_reverse_wrap_after_el_0_on_the_row_above_loses_no_character() {
    let rows = widened(10, 5, "\x1b[?45habcdefghijkl\x1b[1;5H\x1b[K\x1b[2;1H\x08X");

    assert_eq!(rows, expected(&[(NEW, "abcd     Xkl")]));
}

/// A wide character did not fit at the end of a row, with left and right margins
/// set before or after it was written. EL 0 over the gap it left leaves the line
/// whole, whether the gap is empty or holds old text.
#[test]
fn el_0_over_a_wide_glyphs_gap_with_margins_keeps_the_line_whole() {
    let cases = [
        (
            "under the margins",
            (12, 5),
            "\x1b[?69h\x1b[3;10s\x1b[1;3Hzzzzzzzz\x1b[1;3Habcdefg\u{4e2d}kl\x1b[1;10H\x1b[K",
            "  abcdefg  \u{4e2d} kl",
        ),
        (
            "with the margins off again",
            (12, 5),
            "\x1b[?69h\x1b[3;10s\x1b[1;3Hzzzzzzzz\x1b[1;3Habcdefg\u{4e2d}kl\x1b[?69l\x1b[1;10H\x1b[K",
            "  abcdefg  \u{4e2d} kl",
        ),
        (
            "with text left of the margin",
            (12, 5),
            "\x1b[?69h\x1b[3;10s\x1b[2;1HP\x1b[1;3Hzzzzzzzz\x1b[1;3Habcdefg\u{4e2d}kl\x1b[1;10H\x1b[K",
            "  abcdefgP \u{4e2d} kl",
        ),
        (
            "with text left of the margin and the margins off again",
            (12, 5),
            "\x1b[2;1HP\x1b[?69h\x1b[3;10s\x1b[1;3Hzzzzzzzz\x1b[1;3Habcdefg\u{4e2d}kl\x1b[?69l\x1b[1;10H\x1b[K",
            "  abcdefgP \u{4e2d} kl",
        ),
        (
            "with text left of the margin and the margins reset",
            (12, 5),
            "\x1b[2;1HP\x1b[?69h\x1b[3;10s\x1b[1;3Hzzzzzzzz\x1b[1;3Habcdefg\u{4e2d}kl\x1b[s\x1b[1;10H\x1b[K",
            "  abcdefgP \u{4e2d} kl",
        ),
        (
            "with text left of the margin and the margins changed",
            (12, 5),
            "\x1b[2;1HP\x1b[?69h\x1b[3;10s\x1b[1;3Hzzzzzzzz\x1b[1;3Habcdefg\u{4e2d}kl\x1b[2;10s\x1b[1;10H\x1b[K",
            "  abcdefgP \u{4e2d} kl",
        ),
        (
            "with margins set after the wrap",
            (10, 5),
            "zzzzzzzzzz\x1b[1;1Habcdefghi\u{4e2d}kl\x1b[?69h\x1b[3;10s\x1b[1;10H\x1b[K",
            "abcdefghi\u{4e2d} kl",
        ),
        (
            "with an empty gap and text right of the margins",
            (14, 4),
            "\x1b[1;12HXYZ\x1b[?69h\x1b[3;10s\x1b[1;3Habcdefg\u{4e2d}kl\x1b[1;10H\x1b[K",
            "  abcdefg  \u{4e2d} kl",
        ),
    ];
    for (case, (cols, height), bytes, line) in cases {
        assert_eq!(
            widened(cols, height, bytes),
            expected(&[(NEW, line)]),
            "{case}"
        );
    }
}

/// A scroll inside margins leaves the row's record of the column it wrapped
/// at behind, here left of where its text now ends. EL 0 does not go by it.
#[test]
fn el_0_over_text_after_a_scroll_inside_margins_keeps_the_line_whole() {
    let rows = widened(
        10,
        2,
        "\x1b[?69h\x1b[1;4s\x1b[1;1Habcdef\x1b[1;6s\x1b[2;1Hzzzzzz\x1b[2;1HABCDE\u{4e2d}G\x1b[?69l\x1b[1;6H\x1b[K",
    );

    assert_eq!(rows, expected(&[(NEW, "ABCDE\u{4e2d} G")]));
}

/// EL 0 past column 0 leaves the line whole whatever it blanks: older text
/// right of where the row wrapped, a lower row of a text sizing block, or
/// text of the line itself.
#[test]
fn el_0_past_column_0_over_stored_text_keeps_the_line_whole() {
    let cases = [
        (
            "older text right of a double-width row",
            (10, 4),
            "0123456789\x1b[1;1H\x1b#6abcdefgh\x1b[1;6H\x1b[K",
            &["abcdefgh"][..],
        ),
        (
            "text written on the row after it was widened",
            (10, 5),
            "\x1b#6abcdefgh\x1b[1;1H\x1b#5\x1b[1;8HXY\x1b[1;8H\x1b[K",
            &["abcdefgh"][..],
        ),
        (
            "text right of the margin",
            (14, 5),
            "\x1b[1;12HXYZ\x1b[?69h\x1b[1;8s\x1b[1;1Habcdefghkl\x1b[1;12H\x1b[K",
            &["abcdefghkl"][..],
        ),
        (
            "text right of where the margin was",
            (14, 5),
            "\x1b[1;12HXYZ\x1b[?69h\x1b[1;8s\x1b[1;1Habcdefghkl\x1b[?69l\x1b[1;12H\x1b[K",
            &["abcdefghkl"][..],
        ),
        (
            "text right of a margin a wide glyph wrapped at",
            (14, 5),
            "\x1b[1;12HXYZ\x1b[?69h\x1b[1;8s\x1b[1;1Habcdefg\u{4e2d}kl\x1b[1;12H\x1b[K",
            &["abcdefg\u{4e2d} kl"][..],
        ),
        (
            "a lower row left of the glyph that did not fit",
            (10, 5),
            "\x1b]66;s=2;X\x07zzzzzzzz\x1b[1;3Hcdefghi\u{4e2d}kl\x1b[1;10H\x1b[K",
            &["  cdefghi  \u{4e2d} kl"][..],
        ),
        (
            "a lower row left of the block that did not fit",
            (10, 5),
            "\x1b]66;s=2;X\x07zzzzzzzz\x1b[1;3Hcdefgh\x1b]66;w=3;Q\x07kl\x1b[1;9H\x1b[K",
            &["  cdefgh     kl"][..],
        ),
        (
            "a lower row at the end of the row",
            (10, 5),
            "\x1b[1;9H\x1b]66;s=2;X\x07\x1b[2;1Habcdefghij\x1b[2;9H\x1b[K",
            &["", "abcdefghij"][..],
        ),
        (
            "a lower row at the end of the row, before a wide glyph",
            (10, 5),
            "\x1b[1;9H\x1b]66;s=2;X\x07\x1b[2;1Habcdefg\u{4e2d}k\x1b[2;8H\x1b[K",
            &["", "abcdefg\u{4e2d} k"][..],
        ),
        (
            "a lower row at the end of a row that held older text",
            (10, 5),
            "\x1b[1;9H\x1b]66;s=2;X\x07\x1b[2;1Hzzzzzzzz\x1b[2;1Habcdefg\u{4e2d}kl\x1b[2;8H\x1b[K",
            &["", "abcdefg\u{4e2d} kl"][..],
        ),
        (
            "over the last letter, before a wide glyph since overwritten",
            (10, 5),
            "zzzzzzzzzz\x1b[Habcdefghi\u{4e2d}kl\x1b[2;1Hxy\x1b[1;10H\x1b[K",
            &["abcdefghixykl"][..],
        ),
        (
            "text on a row written under margins",
            (10, 2),
            "0123456789pq\x1b[?69h\x1b[1;4s\x1b[2;1Habcdef\x1b[1;5H\x1b[K",
            &["abcdef"][..],
        ),
    ];
    for (case, (cols, height), bytes, lines) in cases {
        let lines: Vec<_> = lines.iter().map(|&line| (NEW, line)).collect();
        assert_eq!(widened(cols, height, bytes), expected(&lines), "{case}");
    }
}

#[test]
fn ed_22_on_the_alternate_screen_ends_the_wraps_as_ed_2_does() {
    let (mut emu, _rx) = emulator(5, 6);
    emu.handle_incoming_data("\x1b[?47hab\u{4e2d}cda\x1b[22J".as_bytes());
    emu.handle_incoming_data(b"\x1b[1;1Hone\x1b[2;1Htwo");

    resize(&mut emu, 30, 6);

    assert_eq!(rows(&emu), expected(&[(NEW, "one"), (NEW, "two")]));
}

#[test]
fn ed_22_on_the_primary_screen_keeps_the_wraps_of_the_rows_it_pushes() {
    let (mut emu, _rx) = emulator(5, 6);
    emu.handle_incoming_data("ab\u{4e2d}cda\x1b[22J".as_bytes());

    resize(&mut emu, 30, 6);

    assert_eq!(rows(&emu), expected(&[(NEW, "ab\u{4e2d} cda")]));
}

// ── a combining mark after a scroll inside left/right margins ────────────

/// Every cell carrying U+0301, as `(row, column, text)` over all retained rows.
fn marked(emu: &TerminalEmulator) -> Vec<(usize, usize, String)> {
    let buffer = emu.internal.handler.buffer();
    buffer
        .rows()
        .iter()
        .enumerate()
        .flat_map(|(y, row)| {
            row.characters()
                .iter()
                .enumerate()
                .map(move |(x, cell)| (y, x, cell.into_utf8(buffer.clusters())))
        })
        .filter(|(_, _, text)| text.contains('\u{301}'))
        .collect()
}

fn fed(cols: usize, height: usize, bytes: &str) -> Vec<(usize, usize, String)> {
    let (mut emu, _rx) = emulator(cols, height);
    emu.internal.handle_incoming_data(bytes.as_bytes());
    marked(&emu)
}

/// Margins on columns 1 to 4 wrap `abcdef` after `d`, which the first row
/// records as its column 3. Then the margins widen to columns 1 to 6, and
/// `text`, written from the start of the second row, scrolls those columns up
/// when it wraps.
fn scrolled_inside_margins(text: &str) -> String {
    format!("\x1b[?69h\x1b[1;4s\x1b[1;1Habcdef\x1b[1;6s\x1b[2;1H{text}")
}

#[test]
fn a_mark_after_a_wide_glyph_wrapped_by_a_margin_scroll_is_dropped() {
    let mark = "\x1b[2;1H\u{301}";
    assert_eq!(fed(6, 2, &format!("ABCDE\u{4e2d}G{mark}")), []);

    let margins = format!("{}{mark}", scrolled_inside_margins("ABCDE\u{4e2d}G"));
    assert_eq!(fed(10, 2, &margins), []);
}

#[test]
fn a_mark_after_narrow_text_wrapped_by_a_margin_scroll_lands_before_the_wrap() {
    let mark = "\x1b[2;1H\u{301}";
    let landed = [(0, 5, "F\u{301}".to_string())];
    assert_eq!(fed(6, 2, &format!("ABCDEFG{mark}")), landed);

    let margins = format!("{}{mark}", scrolled_inside_margins("ABCDEFG"));
    assert_eq!(fed(10, 2, &margins), landed);
}

#[test]
fn a_margin_scroll_wrap_is_still_known_after_the_margins_change() {
    let bytes = format!(
        "{}\x1b[1;9s\x1b[2;1H\u{301}",
        scrolled_inside_margins("ABCDEFG")
    );
    assert_eq!(fed(10, 2, &bytes), [(0, 5, "F\u{301}".to_string())]);
}

#[test]
fn a_mark_after_a_margin_scroll_wrap_on_the_alternate_screen() {
    let mark = "\x1b[2;1H\u{301}";
    let wide = format!(
        "\x1b[?1049h{}{mark}",
        scrolled_inside_margins("ABCDE\u{4e2d}G")
    );
    assert_eq!(fed(10, 2, &wide), []);

    let narrow = format!(
        "\x1b[?1049h{}\x1b[1;9s{mark}",
        scrolled_inside_margins("ABCDEFG")
    );
    assert_eq!(fed(10, 2, &narrow), [(0, 5, "F\u{301}".to_string())]);
}

/// The same scroll in a region on screen rows 2 and 3, below a row of text.
#[test]
fn a_mark_after_a_margin_scroll_wrap_in_a_region_below_the_first_row() {
    let scrolled = |text: &str| {
        format!(
            "top\x1b[2;3r\x1b[?69h\x1b[1;4s\x1b[2;1Habcdef\x1b[1;6s\x1b[3;1H{text}\
             \x1b[1;9s\x1b[3;1H\u{301}"
        )
    };
    assert_eq!(fed(10, 3, &scrolled("ABCDE\u{4e2d}G")), []);
    assert_eq!(
        fed(10, 3, &scrolled("ABCDEFG")),
        [(1, 5, "F\u{301}".to_string())]
    );
}

/// Margins on columns 1 to 4 wrap `abcdef` onto the second row, `edit` then
/// moves those columns of the first row, and a mark arrives at the start of
/// the second row. `ordinary` is the same on a screen 4 columns wide, which
/// has no margins and so wraps in the same place.
fn mark_after_an_edit(edit: &str) -> [Vec<(usize, usize, String)>; 3] {
    let mark = "\x1b[2;1H\u{301}";
    let margins = format!("\x1b[?69h\x1b[1;4s\x1b[1;1Habcdef{edit}");
    [
        fed(4, 2, &format!("abcdef{edit}{mark}")),
        fed(10, 2, &format!("{margins}{mark}")),
        fed(10, 2, &format!("{margins}\x1b[1;9s{mark}")),
    ]
}

#[test]
fn a_mark_is_dropped_once_a_margin_scroll_moved_the_text_it_would_follow() {
    for (case, edit) in [
        ("SU", "\x1b[S"),
        ("SD", "\x1b[T"),
        ("IL", "\x1b[1;1H\x1b[L"),
        ("DL", "\x1b[1;1H\x1b[M"),
    ] {
        let [ordinary, margins, changed] = mark_after_an_edit(edit);
        assert_eq!(ordinary, [], "{case}: ordinary screen");
        assert_eq!(margins, [], "{case}: margins");
        assert_eq!(changed, [], "{case}: margins changed before the mark");
    }
}

/// An edit of the second row alone leaves the first row's text, so the mark
/// still has it to join.
#[test]
fn a_margin_edit_below_the_wrapped_row_keeps_the_cell_the_mark_joins() {
    for (case, edit) in [("IL", "\x1b[2;1H\x1b[L"), ("DL", "\x1b[2;1H\x1b[M")] {
        let [ordinary, margins, changed] = mark_after_an_edit(edit);
        let landed = [(0, 3, "d\u{301}".to_string())];
        assert_eq!(ordinary, landed, "{case}: ordinary screen");
        assert_eq!(margins, landed, "{case}: margins");
        assert_eq!(changed, landed, "{case}: margins changed before the mark");
    }
}

#[test]
fn a_wrap_after_a_margin_scroll_gives_a_mark_its_cell_again() {
    let [ordinary, margins, changed] = mark_after_an_edit("\x1b[S\x1b[1;1Hghijk");
    let landed = [(0, 3, "j\u{301}".to_string())];
    // The ordinary screen's SU took a row into its scrollback.
    assert_eq!(ordinary, [(1, 3, "j\u{301}".to_string())]);
    assert_eq!(margins, landed);
    assert_eq!(changed, landed);
}

/// Margins on columns 6 to 10 scroll the right half of a full row that had
/// wrapped, leaving its left half, and `pq` stays on the row below. Narrowed to 5 columns, the line wraps again
/// exactly where the old second row began.
#[test]
fn a_reflow_that_wraps_where_the_scrolled_text_was_still_drops_the_mark() {
    let (mut emu, _rx) = emulator(10, 4);
    emu.internal.handle_incoming_data(
        b"\x1b[1;2r\x1b[?69h\x1b[6;10s\x1b[1;1Habcdefghijklmno\x1b[2;1Hpq\x1b[S\x1b[?69l\x1b[r",
    );
    resize(&mut emu, 5, 4);
    assert_eq!(
        rows(&emu),
        expected(&[(NEW, "abcde"), (CONT, "klmno"), (CONT, "pq")]),
        "setup: the third row still continues the second"
    );
    emu.internal
        .handle_incoming_data("\x1b[3;1H\u{301}".as_bytes());
    assert_eq!(marked(&emu), []);
}

// ── a wrapped line moved whole inside margins ───────────────────────────

/// The row and base character of every cell carrying U+0301 after `bytes`
/// and a mark at the start of screen row `row` (from 1).
fn joined(cols: usize, height: usize, bytes: &str, row: usize) -> Vec<(usize, String)> {
    let mark = format!("\x1b[{row};1H\u{301}");
    fed(cols, height, &format!("{bytes}{mark}"))
        .into_iter()
        .map(|(y, _, text)| (y, text.replace('\u{301}', "")))
        .collect()
}

/// Margins on columns 1 to 4 wrap a line over three rows, `edit` moves it,
/// and a mark at the start of each row in turn joins what `expected` names
/// for that row, as `(row, letter)`.
fn assert_moved_line(case: &str, line: &str, edit: &str, expected: [Option<(usize, &str)>; 5]) {
    let bytes = format!("\x1b[?69h\x1b[1;4s{line}{edit}");
    for (row, want) in (1..).zip(expected) {
        let want: Vec<(usize, String)> = want
            .into_iter()
            .map(|(y, letter)| (y, letter.to_string()))
            .collect();
        assert_eq!(
            joined(10, 5, &bytes, row),
            want,
            "{case}: mark on row {row}"
        );
    }
}

#[test]
fn a_wrapped_line_moved_up_inside_margins_keeps_what_a_mark_joins() {
    // The wrap marks stay on rows 3 and 4: only row 3 both continues and has
    // text above it that moved there with its continuation.
    let expected = [None, None, Some((1, "h")), None, None];
    for (case, edit) in [("SU", "\x1b[S"), ("DL", "\x1b[1;1H\x1b[M")] {
        assert_moved_line(case, "\x1b[2;1Habcdefghij", edit, expected);
    }
}

#[test]
fn a_wrapped_line_moved_down_inside_margins_keeps_what_a_mark_joins() {
    let expected = [None, None, None, Some((2, "d")), None];
    for (case, edit) in [
        ("SD", "\x1b[T"),
        ("IL above the line", "\x1b[1;1H\x1b[L"),
        ("IL at the line", "\x1b[2;1H\x1b[L"),
    ] {
        assert_moved_line(case, "\x1b[2;1Habcdefghij", edit, expected);
    }
}

#[test]
fn a_wrapped_line_moved_by_an_autowrap_inside_margins_keeps_what_a_mark_joins() {
    // `m` wraps on the last row and scrolls the margin columns up.
    assert_moved_line(
        "autowrap",
        "\x1b[3;1Habcdefghij",
        "klm",
        [None, None, None, Some((2, "h")), Some((3, "l"))],
    );
}

#[test]
fn a_margin_scroll_that_separates_two_rows_drops_the_mark() {
    // The region is rows 1 and 2, the line rows 2 and 3.
    let bytes = "\x1b[?69h\x1b[1;4s\x1b[2;1Habcdefg\x1b[1;2r\x1b[S\x1b[r";
    assert_eq!(joined(10, 5, bytes, 3), []);
}

// ── a wrap that leaves the last column unused ───────────────────────────

#[test]
fn a_mark_after_a_wide_glyph_that_left_a_blank_column_is_dropped() {
    let mark_row = 2;
    let wide = "ABCDE\u{4e2d}";
    assert_eq!(joined(6, 2, wide, mark_row), [], "a column never written");
    assert_eq!(
        joined(6, 2, &format!("      \x1b[1;1H{wide}"), mark_row),
        [],
        "a column that stored a blank"
    );
}

#[test]
fn a_mark_after_a_full_line_of_typed_spaces_joins_the_last_of_them() {
    assert_eq!(joined(6, 2, "abc   \u{4e2d}", 2), [(0, " ".to_string())]);
}

/// What a mark on row 2 joins after `bytes` on 6 columns, on an ordinary
/// screen and inside margins on columns 1 to 6 of a 10-column one.
fn joined_both_ways(bytes: &str) -> [Vec<(usize, String)>; 2] {
    [
        joined(6, 2, bytes, 2),
        joined(10, 2, &format!("\x1b[?69h\x1b[1;6s{bytes}"), 2),
    ]
}

#[test]
fn a_mark_after_a_wide_wrap_joins_older_text_in_the_last_column() {
    let older = [(0, "f".to_string())];
    assert_eq!(
        joined_both_ways("abcdef\x1b[1;1HABCDE\u{4e2d}"),
        [older.clone(), older.clone()]
    );
    // The same wrap from the bottom row, which scrolls the margin columns. The
    // second row already continues the first, as a scroll of columns leaves it.
    let bytes = scrolled_inside_margins("abcdef\x1b[2;1HABCDE\u{4e2d}");
    assert_eq!(joined(10, 2, &bytes, 2), older);
}

#[test]
fn a_mark_after_a_wide_wrap_joins_a_wide_glyph_or_block_in_the_last_column() {
    let glyph = [(0, "\u{4e2d}".to_string())];
    assert_eq!(
        joined_both_ways("abcd\u{4e2d}\x1b[1;6H\u{4e2d}"),
        [glyph.clone(), glyph]
    );
    let block = [(0, "x".to_string())];
    assert_eq!(
        joined_both_ways("\x1b[1;5H\x1b]66;w=2;x\x07\x1b[1;6H\u{4e2d}"),
        [block.clone(), block]
    );
}

#[test]
fn a_column_blank_at_the_wrap_and_written_later_is_joined() {
    let later = [(0, "z".to_string())];
    assert_eq!(
        joined_both_ways("ABCDE\u{4e2d}\x1b[1;6Hz"),
        [later.clone(), later]
    );
}

/// What a mark on row 2 joins after `bytes` on 6 columns and a resize to 5.
fn joined_after_narrowing(bytes: &str) -> Vec<(usize, String)> {
    let (mut emu, _rx) = emulator(6, 4);
    emu.internal.handle_incoming_data(bytes.as_bytes());
    resize(&mut emu, 5, 4);
    emu.internal
        .handle_incoming_data("\x1b[2;1H\u{301}".as_bytes());
    marked(&emu)
        .into_iter()
        .map(|(y, _, text)| (y, text.replace('\u{301}', "")))
        .collect()
}

#[test]
fn a_reflow_filling_a_row_that_left_a_blank_column_joins_its_last_cell() {
    let letter = [(0, "c".to_string())];
    assert_eq!(joined_after_narrowing("dtgwc\u{4e2d}"), letter);
    let glyph = [(0, "\u{4e2d}".to_string())];
    assert_eq!(joined_after_narrowing("uiy\u{4e2d}\u{4e2d}"), glyph);
    // A two-row block, so both of its cells in the column carry the mark.
    let block = [(0, "v".to_string()), (1, "v".to_string())];
    assert_eq!(
        joined_after_narrowing("wjo\x1b]66;s=2:w=1;v\x07\u{4e2d}"),
        block
    );
}

// ── inside margins against an ordinary screen ───────────────────────────

/// A deterministic stream of numbers (`SplitMix64`).
struct Rng(u64);

impl Rng {
    const fn below(&mut self, bound: u64) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        (z ^ (z >> 31)) % bound
    }
}

const SESSION_ROWS: usize = 4;

/// Text, cursor moves, and line scrolls and edits. Letters run in order, so a
/// letter names where it was written. Much of the text goes over older rows:
/// from any column, often the last one or two, and nearly or fully the width of
/// the line from column 1.
fn session(seed: u64) -> String {
    let mut rng = Rng(seed);
    let mut letters = ('a'..='z').chain('A'..='Z').cycle();
    let mut bytes = String::new();
    for _ in 0..4 + rng.below(16) {
        let mut text = |bytes: &mut String, count: u64| {
            bytes.extend(letters.by_ref().take(usize::try_from(count).unwrap_or(0)));
        };
        match rng.below(14) {
            0..=2 => text(&mut bytes, 1 + rng.below(14)),
            3 => {
                text(&mut bytes, rng.below(6));
                bytes.push('\u{4e2d}');
            }
            4 => {
                let _ = write!(bytes, "\x1b[{};1H", 1 + rng.below(4));
            }
            5 => {
                let _ = write!(bytes, "\x1b[{};{}H", 1 + rng.below(4), 1 + rng.below(6));
                text(&mut bytes, 1 + rng.below(4));
            }
            6 => {
                let _ = write!(bytes, "\x1b[{};{}H", 1 + rng.below(4), 5 + rng.below(2));
                if rng.below(2) == 0 {
                    bytes.push('\u{4e2d}');
                }
                text(&mut bytes, rng.below(3));
            }
            7 | 8 => {
                let _ = write!(bytes, "\x1b[{};1H", 1 + rng.below(4));
                text(&mut bytes, 4 + rng.below(4));
                if rng.below(3) == 0 {
                    bytes.push('\u{4e2d}');
                }
            }
            9 => bytes.push_str("\x1b[S"),
            10 => bytes.push_str("\x1b[T"),
            11 => bytes.push_str("\x1b[L"),
            12 => bytes.push_str("\x1b[M"),
            _ => bytes.push('\u{4e2d}'),
        }
    }
    bytes
}

/// The screen row, column and base character of the cell a mark joined, if it
/// is on the screen.
fn on_screen(cols: usize, bytes: &str, row: usize) -> Option<(usize, usize, String)> {
    let (mut emu, _rx) = emulator(cols, SESSION_ROWS);
    emu.internal
        .handle_incoming_data(format!("{bytes}\x1b[{row};1H\u{301}").as_bytes());
    let top = emu
        .internal
        .handler
        .buffer()
        .rows()
        .len()
        .saturating_sub(SESSION_ROWS);
    marked(&emu)
        .into_iter()
        .find(|&(y, _, _)| y >= top)
        .map(|(y, x, text)| (y - top, x, text.replace('\u{301}', "")))
}

#[test]
fn inside_margins_a_mark_never_joins_text_an_ordinary_screen_would_not() {
    let (mut agreed, mut dropped, mut on_blank) = (0, 0, 0);
    let mut wrong = Vec::new();
    for seed in 0..3_000 {
        let bytes = session(seed);
        let margins = format!("\x1b[?69h\x1b[1;6s{bytes}");
        for row in 1..=SESSION_ROWS {
            let ordinary = on_screen(6, &bytes, row);
            let inside = on_screen(10, &margins, row);
            match inside {
                // A blank, erased or never written, is not text to get wrong.
                Some((_, _, ref text)) if text != " " => {
                    if inside == ordinary {
                        agreed += 1;
                    } else {
                        wrong.push((seed, row, ordinary, inside));
                    }
                }
                Some(_) => on_blank += 1,
                None if ordinary.is_some() => dropped += 1,
                None => {}
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "{} marks on wrong text ({agreed} agreed, {dropped} dropped, {on_blank} on a \
         blank); first: {:?}",
        wrong.len(),
        wrong.first()
    );
    assert!(
        agreed > 500,
        "only {agreed} marks on text: the sessions are too weak"
    );
    eprintln!("agreed {agreed}, dropped {dropped}, on a blank {on_blank}");
}

// ── a cell that widens after the wrap ───────────────────────────────────

/// What widens the narrow cell in the last column: the text written there,
/// and what then arrives to widen it.
const WIDENINGS: [(&str, &str, &str); 4] = [
    ("SARA AM", "\u{e01}", "\u{e33}"),
    ("VS16", "\u{2764}", "\u{fe0f}"),
    (
        "VS16 on a one-column block",
        "\x1b]66;n=1:d=2;\u{2764}\x07",
        "\u{fe0f}",
    ),
    (
        "SARA AM on a one-column block",
        "\x1b]66;n=1:d=2;\u{e01}\x07",
        "\u{e33}",
    ),
];

/// Screens whose lines end on their sixth column: their width, what sets them
/// up and the text before the widened cell.
const SIX_COLUMN_LINES: [(&str, usize, &str, &str); 3] = [
    ("the screen edge", 6, "", "abcde"),
    ("a right margin", 10, "\x1b[?69h\x1b[1;6s", "abcde"),
    (
        "a double-width row",
        12,
        "\x1b#6\x1b[2;1H\x1b#6\x1b[H",
        "abcde",
    ),
];

/// A line wraps after `cell` in its last column, and the cursor goes back to
/// the start of the second row, where `widen` arrives: the cell moves down.
fn widened_after_the_wrap(setup: &str, before: &str, cell: &str, widen: &str) -> String {
    format!("{setup}{before}{cell}g\x1b[2;1H{widen}")
}

#[test]
fn a_mark_after_a_cell_widened_and_left_the_row_is_dropped() {
    let mut landed = Vec::new();
    for (what, cell, widen) in WIDENINGS {
        for (screen, cols, setup, before) in SIX_COLUMN_LINES {
            let bytes = widened_after_the_wrap(setup, before, cell, widen);
            assert_eq!(
                joined(cols, 3, &format!("{setup}{before}{cell}g"), 2).len(),
                1,
                "{what} on {screen}: setup"
            );
            let (mut emu, _rx) = emulator(cols, 3);
            emu.internal.handle_incoming_data(bytes.as_bytes());
            assert!(rows(&emu)[0].1.ends_with('e'), "{what} on {screen}: moved");
            let found = joined(cols, 3, &bytes, 2);
            if !found.is_empty() {
                landed.push((what, screen, found));
            }
        }
    }
    assert_eq!(landed, []);
}

#[test]
fn text_written_where_a_widened_cell_was_takes_a_mark_again() {
    for (what, cell, widen) in WIDENINGS {
        for (screen, cols, setup, before) in SIX_COLUMN_LINES {
            let bytes = widened_after_the_wrap(setup, before, cell, widen);
            let bytes = format!("{bytes}\x1b[1;6Hz");
            assert_eq!(
                joined(cols, 3, &bytes, 2),
                [(0, "z".to_string())],
                "{what} on {screen}"
            );
        }
    }
}

// ── a narrowed alternate screen ─────────────────────────────────────────

/// What a mark at the start of the second row joins after `bytes` on a 10 by 3
/// screen, each of `widths` in turn, and then `more`.
fn joined_after_resizing(bytes: &str, widths: &[usize], more: &str) -> Vec<(usize, String)> {
    let (mut emu, _rx) = emulator(10, 3);
    emu.internal.handle_incoming_data(bytes.as_bytes());
    for &cols in widths {
        resize(&mut emu, cols, 3);
    }
    emu.internal
        .handle_incoming_data(format!("{more}\x1b[2;1H\u{301}").as_bytes());
    marked(&emu)
        .into_iter()
        .map(|(y, _, text)| (y, text.replace('\u{301}', "")))
        .collect()
}

/// Lines that wrap after the tenth column: one filled, one whose wide glyph
/// left that column unused.
const WRAPPED_AT_TEN: [&str; 2] = ["\x1b[?1049habcdefghijk", "\x1b[?1049habcdefghi\u{4e2d}"];

#[test]
fn a_mark_is_dropped_once_a_narrowing_cut_off_what_it_would_follow() {
    for bytes in WRAPPED_AT_TEN {
        assert_eq!(joined_after_resizing(bytes, &[8], ""), [], "{bytes:?}");
    }
}

#[test]
fn a_mark_stays_dropped_when_the_cut_screen_is_widened_again() {
    for bytes in WRAPPED_AT_TEN {
        assert_eq!(joined_after_resizing(bytes, &[8, 10], ""), [], "{bytes:?}");
    }
}

/// The line wraps at a right margin on the sixth column, which a screen of
/// eight columns still has.
#[test]
fn a_narrowing_keeps_the_record_of_a_column_it_still_has() {
    let bytes = "\x1b[?1049h\x1b[?69h\x1b[1;6sabcdefg\x1b[?69l";
    assert_eq!(
        joined_after_resizing(bytes, &[8], ""),
        [(0, "f".to_string())]
    );
}

#[test]
fn a_wrap_after_the_narrowing_gives_a_mark_its_cell_again() {
    for bytes in WRAPPED_AT_TEN {
        assert_eq!(
            joined_after_resizing(bytes, &[8], "\x1b[Hstuvwxyzab"),
            [(0, "z".to_string())],
            "{bytes:?}"
        );
    }
}

/// The primary screen reflows: the line wraps again and the mark follows it.
#[test]
fn a_mark_follows_a_primary_screen_line_through_a_narrowing() {
    assert_eq!(
        joined_after_resizing("abcdefghijk", &[8], ""),
        [(0, "h".to_string())]
    );
    assert_eq!(
        joined_after_resizing("abcdefghi\u{4e2d}", &[8], ""),
        [(0, "h".to_string())]
    );
}

// ── a wrap after text moved past a tall block ───────────────────────────

/// A two-row block on the eighth and ninth columns, `last` stored in the
/// tenth column of the second row, and `write` from the seventh column of that
/// row, which the block leaves too little room for: it wraps. What a mark at
/// the start of the third row joins.
fn joined_past_a_block(cols: usize, setup: &str, last: char, write: &str) -> Vec<(usize, String)> {
    let (mut emu, _rx) = emulator(cols, 4);
    emu.internal.handle_incoming_data(
        format!("{setup}\x1b[1;8H\x1b]66;s=2:w=1;B\x07\x1b[2;10H{last}\x1b[2;7H{write}\r\u{301}")
            .as_bytes(),
    );
    marked(&emu)
        .into_iter()
        .map(|(y, _, text)| (y, text.replace('\u{301}', "")))
        .collect()
}

/// What is moved on to the third row, and the screen it is written on.
const PAST_A_BLOCK: [(&str, usize, &str, &str); 4] = [
    ("text", 10, "", "x\u{4e2d}"),
    ("a one-row block", 10, "", "\x1b]66;w=2;q\x07"),
    ("a tall block", 10, "", "\x1b]66;s=2:w=1;q\x07"),
    (
        "text inside margins",
        14,
        "\x1b[?69h\x1b[1;10s",
        "x\u{4e2d}",
    ),
];

#[test]
fn a_mark_after_a_wrap_past_a_tall_block_skips_the_blank_left_behind() {
    let mut landed = Vec::new();
    for (case, cols, setup, write) in PAST_A_BLOCK {
        let found = joined_past_a_block(cols, setup, ' ', write);
        if !found.is_empty() {
            landed.push((case, found));
        }
    }
    assert_eq!(landed, []);
}

/// Older text in the column the wrap left unwritten is still what the next row
/// continues from.
#[test]
fn a_mark_after_a_wrap_past_a_tall_block_joins_a_letter_in_the_last_column() {
    for (case, cols, setup, write) in PAST_A_BLOCK {
        assert_eq!(
            joined_past_a_block(cols, setup, 'z', write),
            [(1, "z".to_string())],
            "{case}"
        );
    }
}

// ── tall blocks in the way of one wrapping write ────────────────────────

/// Tall enough that the measured write never scrolls, so a wrap always leaves
/// the cursor on a later row: it starts no lower than the fourth row, wraps at
/// most twice and writes blocks no taller than three rows.
const BLOCK_ROWS: usize = 9;

/// The three writes that can be moved past a block, by the number
/// [`past_blocks_session`] draws.
const PAST_BLOCK_KINDS: [&str; 3] = ["text", "a one-row block", "a tall block"];

/// What one session writes: the screen width and what precedes the write, the
/// write, and its kind (an index into [`PAST_BLOCK_KINDS`]).
struct PastBlocks {
    cols: usize,
    setup: String,
    write: String,
    kind: usize,
}

/// Tall blocks, a blank stored in some last columns, and one write, with
/// insert mode on or off, on an ordinary screen or inside margins on a screen
/// four columns wider.
fn past_blocks_session(seed: u64) -> PastBlocks {
    let mut rng = Rng(seed);
    let mut below = |bound: u64| usize::try_from(rng.below(bound)).unwrap_or(0);
    let line = 5 + below(6);
    let mut setup = String::new();
    let mut cols = line;
    if below(2) == 0 {
        cols += 4;
        let _ = write!(setup, "\x1b[?69h\x1b[1;{line}s");
    }
    for _ in 0..=below(3) {
        let (row, col) = (1 + below(3), 1 + below(line as u64));
        let (scale, width) = (2 + below(2), 1 + below(2));
        let _ = write!(setup, "\x1b[{row};{col}H\x1b]66;s={scale}:w={width};B\x07");
    }
    for row in 1..=BLOCK_ROWS {
        if below(2) == 0 {
            let _ = write!(setup, "\x1b[{row};{line}H ");
        }
    }
    let mut write = format!("\x1b[{};{}H", 1 + below(4), 1 + below(line as u64));
    if below(3) == 0 {
        write.push_str("\x1b[4h");
    }
    let kind = below(3);
    if kind == 0 {
        for _ in 0..=below(6) {
            write.push(if below(2) == 0 { '\u{4e2d}' } else { 'x' });
        }
    } else {
        write.push_str(&"x".repeat(below(3)));
        let _ = if kind == 1 {
            write!(write, "\x1b]66;w={};q\x07", 1 + below(4))
        } else {
            write!(write, "\x1b]66;s={}:w={};q\x07", 2 + below(2), 1 + below(2))
        };
    }
    PastBlocks {
        cols,
        setup,
        write,
        kind,
    }
}

/// Whether the cell at `col` of retained row `y` shows nothing: none is
/// stored, or a space that is no part of a wide character or a block.
fn blank_at(emu: &TerminalEmulator, y: usize, col: usize) -> bool {
    let buffer = emu.internal.handler.buffer();
    buffer.rows()[y].characters().get(col).is_none_or(|cell| {
        !cell.is_head()
            && !cell.is_continuation()
            && cell.multicell().is_none()
            && cell.into_utf8(buffer.clusters()) == " "
    })
}

/// A mark at the start of the row a wrapping write ended on must not land on
/// a column that write left unused: one blank before it and blank still.
///
/// A write that did not wrap made none of the lines on the screen, so it is not
/// judged: its row may continue a line whose last column the setup blanked
/// after that line wrapped.
#[test]
fn a_mark_after_one_write_past_tall_blocks_never_lands_on_a_column_left_blank() {
    let mut wrong: [Vec<(u64, usize, usize)>; 3] = Default::default();
    let mut past = [0_usize; 3];
    let mut not_judged = 0_usize;
    for seed in 0..6_000 {
        let session = past_blocks_session(seed);
        let (mut emu, _rx) = emulator(session.cols, BLOCK_ROWS);
        emu.internal.handle_incoming_data(session.setup.as_bytes());
        // The write's own cursor move and mode, then what it writes.
        let start = session.write.find('H').map_or(0, |at| at + 1);
        let (place, text) = session.write.split_at(start);
        emu.internal.handle_incoming_data(place.as_bytes());

        let buffer = emu.internal.handler.buffer();
        let (from, col) = (buffer.cursor().pos.y, buffer.cursor().pos.x);
        let block_in_the_way = buffer.rows().get(from).is_some_and(|row| {
            row.characters()
                .iter()
                .skip(col)
                .any(|cell| cell.multicell().is_some_and(|block| block.dy() > 0))
        });
        let from = buffer.row_number_at(from);
        let blank: Vec<_> = (0..buffer.rows().len())
            .map(|y| {
                let blank: Vec<bool> = (0..session.cols).map(|x| blank_at(&emu, y, x)).collect();
                (buffer.row_number_at(y), blank)
            })
            .collect();

        emu.internal.handle_incoming_data(text.as_bytes());
        let buffer = emu.internal.handler.buffer();
        let wrapped = buffer.row_number_at(buffer.cursor().pos.y) > from;
        past[session.kind] += usize::from(block_in_the_way && wrapped);
        emu.internal.handle_incoming_data("\r\u{301}".as_bytes());

        let buffer = emu.internal.handler.buffer();
        for (y, x, text) in marked(&emu) {
            let number = buffer.row_number_at(y);
            let was_blank = blank
                .iter()
                .find(|(row, _)| *row == number)
                .is_none_or(|(_, cells)| cells.get(x).copied().unwrap_or(true));
            if was_blank && text == " \u{301}" {
                if wrapped {
                    wrong[session.kind].push((seed, y, x));
                } else {
                    not_judged += 1;
                }
            }
        }
    }
    let counts = wrong.each_ref().map(Vec::len);
    assert_eq!(
        counts,
        [0; 3],
        "marks on a column left blank, for {PAST_BLOCK_KINDS:?} (past a block {past:?}); \
         first of each: {:?}",
        wrong.each_ref().map(|found| found.first())
    );
    for (kind, count) in PAST_BLOCK_KINDS.iter().zip(past) {
        assert!(count > 100, "{kind} went past a block only {count} times");
    }
    eprintln!("past a block {past:?}; on a blank after a write that did not wrap: {not_judged}");
}
