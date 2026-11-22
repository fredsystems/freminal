// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! How a chunk of terminal output becomes cells when it is not clean text:
//! invalid UTF-8, graphemes too long for inline storage, C0 controls with no
//! meaning, and code points that must never reach a cell.
//!
//! Each test builds its own headless `TerminalState`, feeds raw bytes through
//! `handle_incoming_data` (parser and handler both run) and reads the first
//! row back.

use crossbeam_channel::unbounded;
use freminal_common::buffer_states::cluster_table::MAX_CLUSTER_BYTES;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const REPLACEMENT: &str = "\u{FFFD}";

/// A headless state with the write receiver kept alive for the test.
fn make_state() -> (TerminalState, crossbeam_channel::Receiver<PtyWrite>) {
    let (tx, rx) = unbounded::<PtyWrite>();
    (TerminalState::new(tx, None), rx)
}

/// The text of the first row, one entry per cell up to the last non-blank one.
fn first_row_cells(state: &TerminalState) -> Vec<String> {
    let clusters = state.handler.buffer().clusters();
    let Some(row) = state.handler.buffer().rows().first() else {
        return Vec::new();
    };
    let mut cells: Vec<String> = row
        .cells()
        .iter()
        .map(|cell| cell.into_utf8(clusters))
        .collect();
    while cells.last().is_some_and(|c| c.trim().is_empty()) {
        cells.pop();
    }
    cells
}

/// The first row's cells joined into one string.
fn first_row_text(state: &TerminalState) -> String {
    first_row_cells(state).concat()
}

/// Feed `bytes` to a fresh state in one call and return it.
fn fed(bytes: &[u8]) -> (TerminalState, crossbeam_channel::Receiver<PtyWrite>) {
    let (mut state, rx) = make_state();
    state.handle_incoming_data(bytes);
    (state, rx)
}

/// One grapheme of exactly `len` bytes: `e` (odd `len`) or `é` (even `len`)
/// followed by combining acute accents of two bytes each.
fn grapheme_of_len(len: usize) -> String {
    let mut s = String::from(if len % 2 == 1 { "e" } else { "\u{E9}" });
    while s.len() < len {
        s.push('\u{0301}');
    }
    assert_eq!(s.len(), len);
    s
}

// ─── invalid UTF-8 ──────────────────────────────────────────────────────────

#[test]
fn invalid_utf8_inside_a_chunk_keeps_the_text_around_it() {
    let (state, _rx) = fed(b"abc\xFFdef");
    assert_eq!(first_row_text(&state), format!("abc{REPLACEMENT}def"));
}

#[test]
fn invalid_utf8_substitutes_one_replacement_per_maximal_subpart() {
    // Unicode Table 3-8.
    let (state, _rx) = fed(&[
        0x61, 0xF1, 0x80, 0x80, 0xE1, 0x80, 0xC2, 0x62, 0x80, 0x63, 0x80, 0xBF, 0x64,
    ]);
    assert_eq!(
        first_row_text(&state),
        "a\u{FFFD}\u{FFFD}\u{FFFD}b\u{FFFD}c\u{FFFD}\u{FFFD}d"
    );
}

#[test]
fn invalid_utf8_as_the_whole_chunk_still_writes_replacements() {
    let (state, _rx) = fed(&[0xC0, 0xAF]);
    assert_eq!(first_row_text(&state), REPLACEMENT.repeat(2));
}

#[test]
fn a_partial_sequence_at_a_read_boundary_still_reassembles() {
    let (mut state, _rx) = make_state();
    let e_acute = "\u{E9}".as_bytes();
    let mut first = b"ab".to_vec();
    first.push(e_acute[0]);
    state.handle_incoming_data(&first);
    let mut second = vec![e_acute[1]];
    second.extend_from_slice(b"c");
    state.handle_incoming_data(&second);
    assert_eq!(first_row_text(&state), "ab\u{E9}c");
}

// ─── graphemes longer than the inline capacity ──────────────────────────────

#[test]
fn a_long_grapheme_does_not_drop_the_chunk() {
    let g = grapheme_of_len(41);
    let (state, _rx) = fed(format!("x{g}y").as_bytes());
    assert_eq!(
        first_row_cells(&state),
        vec!["x".to_string(), g, "y".into()]
    );
}

#[test]
fn a_grapheme_of_exactly_the_cell_cap_is_one_cluster_cell() {
    let g = grapheme_of_len(MAX_CLUSTER_BYTES);
    let (state, _rx) = fed(format!("x{g}y").as_bytes());
    let row = state.handler.buffer().rows().first().cloned();
    let row = row.unwrap_or_else(|| panic!("no first row"));
    assert!(
        row.cells()
            .iter()
            .any(|c| matches!(c.tchar(), TChar::Cluster(_))),
        "an over-inline grapheme is stored as a Cluster"
    );
    assert_eq!(first_row_text(&state), format!("x{g}y"));
}

#[test]
fn a_grapheme_over_the_cell_cap_keeps_the_marks_that_fit_and_the_rest() {
    let g = grapheme_of_len(MAX_CLUSTER_BYTES + 1);
    assert!(g.len() > MAX_CLUSTER_BYTES);
    let (state, _rx) = fed(format!("x{g}y").as_bytes());
    let cells = first_row_cells(&state);
    assert_eq!(cells.len(), 3, "x, one capped cell and y: {cells:?}");
    let capped = &cells[1];
    assert!(g.starts_with(capped.as_str()), "the cell is a prefix of g");
    assert!(
        capped.len() <= MAX_CLUSTER_BYTES && capped.len() + 2 > MAX_CLUSTER_BYTES,
        "every mark that fits is kept and none past the cap: {} bytes",
        capped.len()
    );
    assert_eq!(cells[0], "x");
    assert_eq!(cells[2], "y");
}

// ─── C0 controls and discarded code points ──────────────────────────────────

/// The C0 bytes that have no meaning in the ground state: `01..04`, `06`,
/// `10..17`, CAN, `19`, SUB and `1C..1F`.
const IGNORED_C0: [u8; 20] = [
    0x01, 0x02, 0x03, 0x04, 0x06, 0x10, 0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1A,
    0x1C, 0x1D, 0x1E, 0x1F,
];

#[test]
fn unassigned_c0_bytes_in_ground_state_produce_no_cell() {
    for byte in IGNORED_C0 {
        let (state, _rx) = fed(&[b'a', byte, b'b']);
        assert_eq!(
            first_row_text(&state),
            "ab",
            "C0 byte {byte:#04x} must be ignored"
        );
    }
}

#[test]
fn nul_and_del_are_still_ignored() {
    let (state, _rx) = fed(b"a\x00b\x7Fc");
    assert_eq!(first_row_text(&state), "abc");
}

#[test]
fn utf8_encoded_c1_controls_are_discarded() {
    // U+0085 (NEL) is C2 85 in UTF-8; as text it is a control, not a cell.
    let (state, _rx) = fed("a\u{85}b\u{9F}c".as_bytes());
    assert_eq!(first_row_text(&state), "abc");
}

#[test]
fn noncharacters_are_discarded() {
    let (state, _rx) = fed("a\u{FDD0}b\u{FFFE}c\u{10FFFF}d".as_bytes());
    assert_eq!(first_row_text(&state), "abcd");
}

#[test]
fn a_raw_c1_byte_that_reaches_the_handler_as_data_is_one_replacement() {
    // Under the default S7C1T the parser treats 0x9B as text, so it reaches
    // the handler inside a Data chunk, where it is an ill-formed byte.
    let (state, _rx) = fed(b"a\x9Bb");
    assert_eq!(
        first_row_cells(&state),
        vec!["a".to_string(), REPLACEMENT.into(), "b".into()]
    );
}
