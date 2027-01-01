// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The text of a finished command, read between its OSC 133 B and C markers.

use freminal_terminal_emulator::interface::TerminalEmulator;

const PROMPT: &str = "\x1b]133;A\x07";
const COMMAND: &str = "\x1b]133;B\x07";
const OUTPUT: &str = "\x1b]133;C\x07";
const END: &str = "\x1b]133;D;0\x07";

fn emulator(cols: usize, rows: usize) -> TerminalEmulator {
    let (mut emulator, replies) = TerminalEmulator::new_headless(None);
    drop(replies);
    emulator.handle_resize_event(cols, rows, 8, 16);
    emulator
}

/// The text of the one command `emulator` has finished.
fn text(emulator: &mut TerminalEmulator) -> Option<String> {
    let blocks = emulator.internal.handler.drain_command_events();
    assert_eq!(blocks.len(), 1, "setup");
    emulator.command_text(&blocks[0], usize::MAX)
}

fn text_of(cols: usize, rows: usize, output: &[&str]) -> Option<String> {
    let mut emulator = emulator(cols, rows);
    emulator.handle_incoming_data(output.concat().as_bytes());
    text(&mut emulator)
}

#[test]
fn a_command_is_read_trimmed() {
    let got = text_of(
        40,
        6,
        &[PROMPT, COMMAND, "ls -la   \r\n", OUTPUT, "file\r\n", END],
    );
    assert_eq!(got.as_deref(), Some("ls -la"));
}

#[test]
fn the_lines_of_a_command_are_joined_with_a_space() {
    let got = text_of(
        40,
        6,
        &[PROMPT, COMMAND, "echo foo \\\r\n  bar\r\n", OUTPUT, END],
    );
    assert_eq!(got.as_deref(), Some("echo foo \\ bar"));
}

#[test]
fn a_soft_wrap_adds_no_space() {
    let command = "c".repeat(30);
    let got = text_of(20, 6, &[PROMPT, COMMAND, &command, "\r\n", OUTPUT, END]);
    assert_eq!(got, Some(command));
}

#[test]
fn a_command_without_its_markers_or_its_text_is_not_read() {
    assert_eq!(text_of(40, 6, &[PROMPT, "ls\r\n", OUTPUT, END]), None);
    assert_eq!(text_of(40, 6, &[PROMPT, COMMAND, "ls\r\n", END]), None);
    assert_eq!(text_of(40, 6, &[PROMPT, COMMAND, OUTPUT, END]), None);
    assert_eq!(
        text_of(40, 6, &[PROMPT, COMMAND, "\r\n", OUTPUT, END]),
        None
    );
    // The output marker above the command marker.
    assert_eq!(
        text_of(40, 6, &[PROMPT, "x\r\n", COMMAND, "y\x1b[A", OUTPUT, END]),
        None
    );
}

#[test]
fn a_command_that_has_scrolled_into_the_history_is_read() {
    let after = "\r\n".repeat(60);
    let got = text_of(40, 6, &[PROMPT, COMMAND, "make\r\n", OUTPUT, &after, END]);
    assert_eq!(got.as_deref(), Some("make"));
}

#[test]
fn a_command_on_history_rows_wider_than_the_screen_is_read_whole() {
    let command = "c".repeat(95);
    let after = "\r\n".repeat(60);
    let got = text_of(
        132,
        6,
        &[
            PROMPT,
            COMMAND,
            &command,
            "\r\n",
            OUTPUT,
            &after,
            "\x1b[?40h\x1b[?3l",
            END,
        ],
    );
    assert_eq!(got, Some(command));
}

/// The markers can be any distance apart, so only a screenful is ever read.
#[test]
fn a_command_of_more_rows_than_the_screen_is_not_read() {
    let lines = |count: usize| "line\r\n".repeat(count);
    let read = |count| {
        text_of(
            40,
            6,
            &[PROMPT, "\r\n", COMMAND, &lines(count), OUTPUT, END],
        )
        .is_some()
    };
    assert!(read(6));
    assert!(!read(7));
}

/// A program can end any number of commands, so none may cost decompressing a
/// block.
#[test]
fn a_command_in_compressed_scrollback_is_not_read() {
    let mut emulator = emulator(40, 6);
    let head = [PROMPT, COMMAND, "make\r\n", OUTPUT].concat();
    emulator.handle_incoming_data(head.as_bytes());
    emulator.handle_incoming_data("\r\n".repeat(600).as_bytes());
    let buffer = emulator.internal.handler.buffer_mut();
    let _ = buffer.compact_idle_scrollback(usize::MAX);
    let _ = buffer.compress_idle_scrollback(usize::MAX);
    assert!(buffer.rows()[0].is_evicted(), "setup");

    emulator.handle_incoming_data(END.as_bytes());

    assert_eq!(text(&mut emulator), None);
    assert!(emulator.internal.handler.buffer().rows()[0].is_evicted());
}

/// A sized block is copied from its top row, which can be further into the
/// history than the command.
#[test]
fn a_command_under_a_block_that_starts_in_compressed_scrollback_is_not_read() {
    let mut emulator = emulator(40, 6);
    emulator.handle_incoming_data(b"\x1b]66;s=2;Z\x07\x1b[6;1H\n");
    let buffer = emulator.internal.handler.buffer_mut();
    let _ = buffer.compact_idle_scrollback(usize::MAX);
    let _ = buffer.compress_idle_scrollback(usize::MAX);
    assert!(buffer.rows()[0].is_evicted(), "setup");

    let command = ["\x1b[H", PROMPT, COMMAND, "\r\n", OUTPUT, END].concat();
    emulator.handle_incoming_data(command.as_bytes());

    assert_eq!(text(&mut emulator), None);
    assert!(emulator.internal.handler.buffer().rows()[0].is_evicted());
}

#[test]
fn a_command_longer_than_the_byte_limit_is_not_read() {
    let mut emulator = emulator(40, 6);
    let command = "c".repeat(95);
    let output = [PROMPT, COMMAND, &command, "\r\n", OUTPUT, END].concat();
    emulator.handle_incoming_data(output.as_bytes());
    let blocks = emulator.internal.handler.drain_command_events();

    assert_eq!(emulator.command_text(&blocks[0], 94), None);
    assert_eq!(emulator.command_text(&blocks[0], 96), Some(command));
}

#[test]
fn a_command_on_a_row_wider_than_the_screen_is_read_whole() {
    let command = "c".repeat(90);
    // Enough output that the command is in the history before the switch.
    let output = "o\r\n".repeat(10);
    let mut emulator = emulator(100, 6);
    let bytes = [
        "\x1b[?40h",
        PROMPT,
        COMMAND,
        &command,
        "\r\n",
        OUTPUT,
        &output,
        "\x1b[?3l",
        END,
    ]
    .concat();
    emulator.handle_incoming_data(bytes.as_bytes());
    assert_eq!(text(&mut emulator), Some(command));
}

#[test]
fn a_command_wrapped_on_rows_the_screen_outgrew_is_read_whole() {
    let command = "c".repeat(90);
    // Enough output that the command is in the history before the switch.
    let output = "o\r\n".repeat(10);
    let mut emulator = emulator(40, 6);
    let bytes = [
        "\x1b[?40h",
        PROMPT,
        COMMAND,
        &command,
        "\r\n",
        OUTPUT,
        &output,
        "\x1b[?3h",
        END,
    ]
    .concat();
    emulator.handle_incoming_data(bytes.as_bytes());
    assert_eq!(text(&mut emulator), Some(command));
}

/// `count` cells, each of a text sizing block holding 4,096 bytes.
fn long_cells(count: usize) -> String {
    format!("\x1b]66;w=1;{}\x07", "x".repeat(4096)).repeat(count)
}

#[test]
fn reading_stops_inside_a_row_that_holds_more_than_the_limit() {
    let mut emulator = emulator(40, 6);
    emulator.handle_incoming_data(long_cells(40).as_bytes());
    let buffer = emulator.internal.handler.buffer();
    let row = buffer.row_number_at(0);

    let (text, built) = buffer.extract_text_unpacked(row, 0, row, 39, 10_000);

    assert_eq!(text, None);
    assert!(built <= 10_000 + 4096, "{built} bytes built");
}

/// A program decides how many commands there are and how long their cells are,
/// so the bytes of a text that is thrown away count against its batch.
#[test]
fn a_text_too_long_to_keep_is_charged_to_its_batch() {
    let mut emulator = emulator(40, 12);
    let older = [PROMPT, COMMAND, "make\r\n", OUTPUT, END].concat();
    let newer = [PROMPT, COMMAND, &long_cells(3), "\r\n", OUTPUT, END].concat();
    emulator.handle_incoming_data([older, newer].concat().as_bytes());
    let blocks = emulator.internal.handler.drain_command_events();
    assert_eq!(blocks.len(), 2, "setup");

    assert_eq!(emulator.command_texts(&blocks, 64, 10_000), [None, None]);
}
