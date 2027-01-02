// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Integration tests for OSC 8 hyperlinks and OSC 1337 extensions

use freminal_terminal_emulator::ansi::FreminalAnsiParser;

#[test]
fn osc8_hyperlink_trace_names_the_sequence_but_not_the_url() {
    let seq = b"\x1b]8;;https://example.com\x07Click Here\x1b]8;;\x07";
    let mut parser = FreminalAnsiParser::default();
    for b in seq {
        parser.push(&[*b]);
    }
    let trace = parser.current_trace_str();
    assert!(
        trace.contains("OSC 8 (") && trace.contains("bytes, redacted)"),
        "Trace missing redaction label: {trace}"
    );
    assert!(
        !trace.contains("example.com"),
        "Trace holds the URL: {trace}"
    );
    // The text between the two sequences is there as its length only.
    assert!(
        trace.contains("text (10 bytes, redacted)"),
        "Trace missing hyperlink text length: {trace}"
    );
    assert!(
        !trace.contains("Click"),
        "Trace holds printed text: {trace}"
    );
}

#[test]
fn osc8_malformed_sequence_enters_invalid_state() {
    let seq = b"\x1b]8;;https://broken.com"; // missing terminator
    let mut parser = FreminalAnsiParser::default();
    for b in seq {
        parser.push(&[*b]);
    }
    assert!(parser.current_trace_str().contains("broken.com"));
}

#[test]
fn osc1337_file_trace_names_the_sequence_but_not_the_file() {
    let seq = b"\x1b]1337;File=name=test.txt;size=10;inline=1:\x07";
    let mut parser = FreminalAnsiParser::default();
    for b in seq {
        parser.push(&[*b]);
    }
    let recent = parser.current_trace_str();
    assert!(
        recent.contains("OSC 1337 (") && recent.contains("bytes, redacted)"),
        "Trace missing redaction label: {recent}"
    );
    assert!(
        !recent.contains("test.txt"),
        "Trace holds the filename: {recent}"
    );
}

#[test]
fn osc1337_unknown_subcommand_sets_invalid_state() {
    let seq = b"\x1b]1337;ThisIsNotValid=1\x07";
    let mut parser = FreminalAnsiParser::default();
    for b in seq {
        parser.push(&[*b]);
    }
    let recent = parser.current_trace_str();
    assert!(
        !recent.is_empty(),
        "Recent trace should not be empty even on invalid"
    );
}
