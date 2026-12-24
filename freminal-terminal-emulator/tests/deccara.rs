// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! End to end: DECCARA (`CSI Pt;Pl;Pb;Pr;Ps $ r`) and DECSACE (`CSI Ps * x`).
//!
//! The bytes go through `TerminalState::handle_incoming_data`, as the PTY
//! thread feeds them, so the parser, the router, the handler and the buffer
//! are exercised together.

use crossbeam_channel::Receiver;
use freminal_buffer::buffer::Buffer;
use freminal_common::buffer_states::fonts::{
    FontWeight, Framing, IdeogramStress, Overline, Superscript, UnderlineStyle,
};
use freminal_common::buffer_states::text_attributes::TextAttributes;
use freminal_common::colors::TerminalColor;
use freminal_common::pty_write::PtyWrite;
use freminal_terminal_emulator::state::internal::TerminalState;

const COLS: usize = 20;
const ROWS: usize = 5;

/// Ten characters on every screen row, the cursor left at the origin.
fn filled_state() -> (TerminalState, Receiver<PtyWrite>) {
    let (tx, rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    for row in 1..=ROWS {
        state.handle_incoming_data(format!("\x1b[{row};1HABCDEFGHIJ").as_bytes());
    }
    state.handle_incoming_data(b"\x1b[1;1H");
    (state, rx)
}

const fn buffer(state: &TerminalState) -> &Buffer {
    state.handler.buffer()
}

fn is_blue(state: &TerminalState, row: usize, col: usize) -> bool {
    buffer(state).rows()[row]
        .resolve_cell(col)
        .tag()
        .colors
        .background_color
        == TerminalColor::Blue
}

/// One string per screen row: `B` for a blue cell, `.` for any other.
fn shapes(state: &TerminalState) -> Vec<String> {
    (0..ROWS)
        .map(|row| {
            (0..COLS)
                .map(|col| if is_blue(state, row, col) { 'B' } else { '.' })
                .collect()
        })
        .collect()
}

/// Everything the child receives after the call, as text.
fn reply(state: &mut TerminalState, rx: &Receiver<PtyWrite>, request: &[u8]) -> String {
    while rx.try_recv().is_ok() {}
    state.handle_incoming_data(request);
    let mut bytes = Vec::new();
    while let Ok(PtyWrite::Write(chunk)) = rx.try_recv() {
        bytes.extend_from_slice(&chunk);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[test]
fn a_background_over_a_rectangle_changes_only_its_cells() {
    let (mut state, _rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[2;2;3;4;44$r");

    assert_eq!(
        shapes(&state),
        [
            "....................",
            ".BBB................",
            ".BBB................",
            "....................",
            "....................",
        ]
    );
}

#[test]
fn a_rectangle_value_too_large_for_usize_is_the_screen_edge() {
    let (mut state, _rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[1;1;2;99999999999999999999;44$r");

    // The right edge is the last column; the rectangle stores blanks up to it.
    assert_eq!(
        shapes(&state),
        [
            "BBBBBBBBBBBBBBBBBBBB",
            "BBBBBBBBBBBBBBBBBBBB",
            "....................",
            "....................",
            "....................",
        ]
    );
}

#[test]
fn a_colon_in_a_rectangle_value_changes_nothing() {
    let (mut state, _rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[1;1;2;5:5;44$r");
    assert_eq!(shapes(&state), ["...................."; ROWS]);
}

#[test]
fn a_deccara_whose_attributes_are_all_rejected_changes_no_tag() {
    let (mut state, _rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[2;2;3;4;44;1$r");
    let before = shapes(&state);
    let tags_before: Vec<_> = (0..ROWS)
        .flat_map(|row| (0..COLS).map(move |col| (row, col)))
        .map(|(row, col)| buffer(&state).rows()[row].resolve_cell(col).tag().clone())
        .collect();
    assert!(before.iter().any(|row| row.contains('B')));

    // Every Pm value is too large for the SGR parser: no SGR, not SGR 0.
    state.handle_incoming_data(b"\x1b[1;1;5;20;99999999999999999999$r");

    let tags_after: Vec<_> = (0..ROWS)
        .flat_map(|row| (0..COLS).map(move |col| (row, col)))
        .map(|(row, col)| buffer(&state).rows()[row].resolve_cell(col).tag().clone())
        .collect();
    assert_eq!(tags_after, tags_before);
    assert_eq!(shapes(&state), before);
}

#[test]
fn an_unknown_colour_type_in_deccara_keeps_the_attributes_around_it() {
    let (mut state, _rx) = filled_state();
    // `38;9` is dropped; bold and underline both still apply.
    state.handle_incoming_data(b"\x1b[2*x\x1b[1;1;2;2;1;38;9;4$r");

    for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let tag = buffer(&state).rows()[row].resolve_cell(col).tag().clone();
        assert_eq!(
            tag.attributes.font_weight(),
            FontWeight::Bold,
            "({row},{col}) bold"
        );
        assert_eq!(
            tag.attributes.decorations().underline_style(),
            UnderlineStyle::Single,
            "({row},{col}) underline"
        );
    }
    let outside = buffer(&state).rows()[0].resolve_cell(2).tag().clone();
    assert_eq!(outside.attributes.font_weight(), FontWeight::Normal);
}

#[test]
fn a_background_over_a_stream_runs_across_the_rows() {
    let (mut state, _rx) = filled_state();
    // DECSACE was never sent: the default is the stream.
    state.handle_incoming_data(b"\x1b[2;3;4;5;44$r");

    // Row 2 from column 3 to the last drawn cell, row 3 whole, row 4 up to
    // column 5. Columns past the ten drawn characters stay as they were.
    assert_eq!(
        shapes(&state),
        [
            "....................",
            "..BBBBBBBB..........",
            "BBBBBBBBBB..........",
            "BBBBB...............",
            "....................",
        ]
    );
}

#[test]
fn selecting_the_stream_again_undoes_the_rectangle() {
    let (mut state, _rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[0*x\x1b[2;3;3;5;44$r");

    assert_eq!(
        shapes(&state),
        [
            "....................",
            "..BBBBBBBB..........",
            "BBBBB...............",
            "....................",
            "....................",
        ]
    );
}

#[test]
fn sgr_zero_keeps_the_hyperlink_and_clears_the_rendition() {
    let (tx, _rx) = crossbeam_channel::unbounded::<PtyWrite>();
    let mut state = TerminalState::new(tx, None);
    state.set_win_size(COLS, ROWS, 8, 16);
    state
        .handle_incoming_data(b"\x1b]8;;https://example.com\x1b\\\x1b[1;31;44mHELLO\x1b]8;;\x1b\\");
    state.handle_incoming_data(b"\x1b[0m");

    for col in 0..5 {
        let tag = buffer(&state).rows()[0].resolve_cell(col).tag().clone();
        assert!(tag.url.is_some(), "col {col} starts with a hyperlink");
        assert_eq!(
            tag.attributes.font_weight(),
            FontWeight::Bold,
            "col {col} starts bold"
        );
    }

    // No attribute values: SGR 0 over the rectangle.
    state.handle_incoming_data(b"\x1b[2*x\x1b[1;1;1;5$r");

    for col in 0..5 {
        let tag = buffer(&state).rows()[0].resolve_cell(col).tag().clone();
        assert!(tag.url.is_some(), "col {col} keeps its hyperlink");
        assert_eq!(
            tag.attributes.font_weight(),
            FontWeight::Normal,
            "col {col} is not bold"
        );
        assert_eq!(tag.colors.color, TerminalColor::Default, "col {col} fg");
        assert_eq!(
            tag.colors.background_color,
            TerminalColor::DefaultBackground,
            "col {col} bg"
        );
    }
}

#[test]
fn overline_framing_stress_and_superscript_change_and_sgr_zero_clears_them() {
    let (mut state, _rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[1;1;1;3;53;52;64;73$r");

    for col in 0..3 {
        let decorations = buffer(&state).rows()[0]
            .resolve_cell(col)
            .tag()
            .attributes
            .decorations();
        assert_eq!(decorations.overline(), Overline::On, "col {col} overline");
        assert_eq!(
            decorations.framing(),
            Framing::Encircled,
            "col {col} circle"
        );
        assert_eq!(
            decorations.ideogram_stress(),
            IdeogramStress::Marked,
            "col {col} stress"
        );
        assert_eq!(decorations.superscript(), Superscript::On, "col {col} sup");
    }
    let outside = buffer(&state).rows()[0].resolve_cell(3).tag().clone();
    assert_eq!(outside.attributes, TextAttributes::DEFAULT);

    // SGR 0 over the same cells clears every one of them.
    state.handle_incoming_data(b"\x1b[1;1;1;3;0$r");
    for col in 0..3 {
        let tag = buffer(&state).rows()[0].resolve_cell(col).tag().clone();
        assert_eq!(tag.attributes, TextAttributes::DEFAULT, "col {col} cleared");
    }
}

#[test]
fn parameterless_deccara_resets_every_drawn_cell() {
    let (mut state, _rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[1;1;5;5;44$r");

    assert!(shapes(&state).iter().all(|row| row.contains('B')));

    state.handle_incoming_data(b"\x1b[$r");

    assert!(shapes(&state).iter().all(|row| !row.contains('B')));
}

#[test]
fn deccara_leaves_the_current_rendition_and_the_cursor_alone() {
    let (mut state, rx) = filled_state();
    state.handle_incoming_data(b"\x1b[1;32m\x1b[3;4H");
    let before = buffer(&state).cursor_screen_pos();

    state.handle_incoming_data(b"\x1b[2*x\x1b[1;1;5;5;44;4$r");

    let after = buffer(&state).cursor_screen_pos();
    assert_eq!((after.x, after.y), (before.x, before.y));
    assert_eq!(
        reply(&mut state, &rx, b"\x1bP$qm\x1b\\"),
        "\x1bP1$r0;1;32m\x1b\\"
    );
    assert!(is_blue(&state, 0, 0), "the change itself did land");
}

#[test]
fn decrqss_reports_the_selected_extent() {
    let (mut state, rx) = filled_state();
    assert_eq!(
        reply(&mut state, &rx, b"\x1bP$q*x\x1b\\"),
        "\x1bP1$r0*x\x1b\\"
    );
    state.handle_incoming_data(b"\x1b[2*x");
    assert_eq!(
        reply(&mut state, &rx, b"\x1bP$q*x\x1b\\"),
        "\x1bP1$r2*x\x1b\\"
    );
}

#[test]
fn an_overflowing_decsace_value_replaces_the_rectangle_with_the_stream() {
    let (mut state, rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x");
    assert_eq!(
        reply(&mut state, &rx, b"\x1bP$q*x\x1b\\"),
        "\x1bP1$r2*x\x1b\\"
    );

    state.handle_incoming_data(b"\x1b[99999999999999999999999*x");
    assert_eq!(
        reply(&mut state, &rx, b"\x1bP$q*x\x1b\\"),
        "\x1bP1$r0*x\x1b\\"
    );
}

#[test]
fn a_rejected_decsace_value_keeps_the_selection() {
    let (mut state, rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[2:1*x");
    assert_eq!(
        reply(&mut state, &rx, b"\x1bP$q*x\x1b\\"),
        "\x1bP1$r2*x\x1b\\"
    );
}

#[test]
fn ris_returns_the_extent_to_the_stream_and_decstr_keeps_it() {
    let (mut state, rx) = filled_state();
    state.handle_incoming_data(b"\x1b[2*x\x1b[!p");
    assert_eq!(
        reply(&mut state, &rx, b"\x1bP$q*x\x1b\\"),
        "\x1bP1$r2*x\x1b\\",
        "DECSTR keeps the rectangle"
    );

    state.handle_incoming_data(b"\x1bc");
    assert_eq!(
        reply(&mut state, &rx, b"\x1bP$q*x\x1b\\"),
        "\x1bP1$r0*x\x1b\\",
        "RIS returns to the stream"
    );
}

#[test]
fn device_attributes_do_not_claim_rectangular_editing() {
    let (mut state, rx) = filled_state();
    assert_eq!(
        reply(&mut state, &rx, b"\x1b[c"),
        "\x1b[?65;1;2;4;6;17;18;22c"
    );
}
