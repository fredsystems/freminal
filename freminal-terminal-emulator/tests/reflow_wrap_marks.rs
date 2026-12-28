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
