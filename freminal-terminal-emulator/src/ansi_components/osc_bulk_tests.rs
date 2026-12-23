// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Differential tests for string scanning: the bulk scan must produce the
//! same output and leave the parser in the same state as the byte-at-a-time
//! scan, for every way of splitting the input across reads.

use crate::ansi::{FreminalAnsiParser, StringScan};
use crate::ansi_components::osc::{
    AnsiOscParser, AnsiOscParserState, MAX_OSC_BYTES, MAX_OSC_CLIPBOARD_BYTES,
    MAX_OSC_COLOR_CONTROL_BYTES, MAX_OSC_FILE_TRANSFER_BYTES, MAX_OSC_KITTY_CLIPBOARD_BYTES,
    MAX_OSC_PROGRAM_STATUS_BYTES, MAX_OSC_TEXT_SIZING_BYTES,
};
use freminal_common::buffer_states::modes::s8c1t::S8c1t;
use freminal_common::buffer_states::osc::AnsiOscType;
use freminal_common::buffer_states::terminal_output::TerminalOutput;

const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const ST8: u8 = 0x9c;
const OSC8: u8 = 0x9d;

const CHUNKINGS: &[usize] = &[1, 2, 3, 7, 64, 4093, 4096];
const FEW_CHUNKINGS: &[usize] = &[1, 4093];

/// Feed `input` to a bulk and a per-byte parser, in pieces of every size in
/// `chunkings` plus the whole input and single bytes, and require equal
/// output for every push and equal state at the end.
fn assert_matches_per_byte(input: &[u8], chunkings: &[usize]) {
    let mut sizes: Vec<usize> = chunkings.to_vec();
    sizes.push(input.len().max(1));
    sizes.push(1);
    sizes.sort_unstable();
    sizes.dedup();
    for size in sizes {
        let mut bulk = FreminalAnsiParser::with_string_scan(StringScan::Bulk);
        let mut per_byte = FreminalAnsiParser::with_string_scan(StringScan::PerByte);
        for (index, chunk) in input.chunks(size).enumerate() {
            let from_bulk = bulk.push(chunk);
            let from_per_byte = per_byte.push(chunk);
            assert_eq!(
                from_bulk, from_per_byte,
                "output differs at chunk size {size}, push {index}"
            );
        }
        assert!(
            bulk.same_state_as(&per_byte),
            "end state differs at chunk size {size}: bulk {bulk:?} vs per-byte {per_byte:?}"
        );
    }
}

fn osc(number: &str, payload_len: usize, fill: u8) -> Vec<u8> {
    let mut v = vec![ESC, b']'];
    v.extend_from_slice(number.as_bytes());
    v.push(b';');
    v.extend(std::iter::repeat_n(fill, payload_len));
    v
}

/// An OSC whose body (number, `;`, payload) is exactly `body_len` bytes.
fn osc_with_body_len(number: &str, body_len: usize) -> Vec<u8> {
    let payload = body_len - number.len() - 1;
    osc(number, payload, b'a')
}

fn terminated(mut v: Vec<u8>, terminator: &[u8]) -> Vec<u8> {
    v.extend_from_slice(terminator);
    v
}

fn s8c1t_on() -> Vec<u8> {
    vec![ESC, b' ', b'G']
}

fn base64ish(n: usize) -> Vec<u8> {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    (0..n).map(|i| ALPHABET[i % ALPHABET.len()]).collect()
}

#[test]
fn bulk_scan_is_the_default_and_matches_fresh_state() {
    assert!(
        FreminalAnsiParser::new()
            .same_state_as(&FreminalAnsiParser::with_string_scan(StringScan::PerByte))
    );
    assert_eq!(
        FreminalAnsiParser::new(),
        FreminalAnsiParser::with_string_scan(StringScan::Bulk)
    );
}

#[test]
fn long_clipboard_body_ended_by_bel() {
    let mut input = b"\x1b]52;c;".to_vec();
    input.extend(base64ish(10_000));
    input.push(BEL);
    input.extend_from_slice(b"after");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn long_clipboard_body_ended_by_esc_backslash() {
    let mut input = b"\x1b]52;c;".to_vec();
    input.extend(base64ish(10_000));
    input.extend_from_slice(b"\x1b\\after");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn long_clipboard_body_ended_by_bare_esc_then_csi() {
    let mut input = b"\x1b]52;c;".to_vec();
    input.extend(base64ish(10_000));
    input.extend_from_slice(b"\x1b[Bnext");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn long_clipboard_body_ended_by_eight_bit_st() {
    let mut input = s8c1t_on();
    input.push(OSC8);
    input.extend_from_slice(b"52;c;");
    input.extend(base64ish(10_000));
    input.push(ST8);
    input.extend_from_slice(b"after");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn clipboard_body_cancelled_by_can_and_sub() {
    for cancel in [CAN, SUB] {
        let mut input = b"\x1b]52;c;".to_vec();
        input.extend(base64ish(5_000));
        input.push(cancel);
        input.extend_from_slice(b"plain text");
        assert_matches_per_byte(&input, CHUNKINGS);
    }
}

#[test]
fn title_cancelled_by_can_and_sub() {
    for cancel in [CAN, SUB] {
        let mut input = b"\x1b]2;some title".to_vec();
        input.push(cancel);
        input.extend_from_slice(b"plain text\x1b]2;next\x07");
        assert_matches_per_byte(&input, CHUNKINGS);
    }
}

#[test]
fn file_transfer_packet_cancelled_by_can_and_sub() {
    for cancel in [CAN, SUB] {
        let mut input = b"\x1b]5113;a=t,i=1;".to_vec();
        input.extend(base64ish(3_000));
        input.push(cancel);
        input.extend_from_slice(b"plain text");
        assert_matches_per_byte(&input, CHUNKINGS);
    }
}

#[test]
fn ignored_c0_and_del_in_the_middle_of_a_body() {
    for ignored in [0x01u8, 0x0a, 0x0d, 0x1f, 0x7f] {
        for number in ["2", "52", "5113", "7501", "66"] {
            let mut input = osc(number, 0, b'a');
            input.extend(base64ish(100));
            input.push(ignored);
            input.extend(base64ish(100));
            input.push(ignored);
            input.push(ignored);
            input.extend(base64ish(5_000));
            input.push(BEL);
            assert_matches_per_byte(&input, CHUNKINGS);
        }
    }
}

#[test]
fn esc_then_backslash_split_across_reads_ends_the_string() {
    let input = terminated(osc("2", 20, b'x'), b"\x1b\\tail");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn esc_lf_backslash_still_ends_the_string() {
    let input = terminated(osc("2", 20, b'x'), b"\x1b\n\\tail");
    assert_matches_per_byte(&input, CHUNKINGS);
}

fn at_cap_and_one_over(number: &str, cap: usize, chunkings: &[usize]) {
    for body_len in [cap - 1, cap, cap + 1] {
        for terminator in [&[BEL][..], b"\x1b\\", b"\x1b[A"] {
            let input = terminated(osc_with_body_len(number, body_len), terminator);
            assert_matches_per_byte(&input, chunkings);
        }
    }
}

#[test]
fn unclassified_number_at_and_over_the_cap() {
    at_cap_and_one_over("2", MAX_OSC_BYTES, FEW_CHUNKINGS);
}

#[test]
fn file_transfer_at_and_over_the_cap() {
    at_cap_and_one_over("5113", MAX_OSC_FILE_TRANSFER_BYTES, CHUNKINGS);
}

#[test]
fn kitty_clipboard_at_and_over_the_cap() {
    at_cap_and_one_over("5522", MAX_OSC_KITTY_CLIPBOARD_BYTES, FEW_CHUNKINGS);
}

#[test]
fn program_status_at_and_over_the_cap() {
    at_cap_and_one_over("7501", MAX_OSC_PROGRAM_STATUS_BYTES, CHUNKINGS);
}

#[test]
fn color_control_at_and_over_the_cap() {
    at_cap_and_one_over("21", MAX_OSC_COLOR_CONTROL_BYTES, CHUNKINGS);
}

#[test]
fn text_sizing_at_and_over_the_cap() {
    at_cap_and_one_over("66", MAX_OSC_TEXT_SIZING_BYTES, FEW_CHUNKINGS);
}

#[test]
fn clipboard_at_and_over_the_cap() {
    at_cap_and_one_over("52", MAX_OSC_CLIPBOARD_BYTES, FEW_CHUNKINGS);
}

#[test]
fn clipboard_body_crossing_the_classification_point() {
    let point = MAX_OSC_PROGRAM_STATUS_BYTES;
    for body_len in [point - 1, point, point + 1, point + 2] {
        for terminator in [&[BEL][..], b"\x1b\\"] {
            let input = terminated(osc_with_body_len("52", body_len), terminator);
            assert_matches_per_byte(&input, CHUNKINGS);
        }
    }
}

#[test]
fn long_unfinished_number_that_becomes_clipboard() {
    let mut input = vec![ESC, b']'];
    input.extend(std::iter::repeat_n(b'0', 5_000));
    input.extend_from_slice(b"52;c;");
    input.extend(base64ish(6_000));
    input.push(BEL);
    input.extend_from_slice(b"after");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn long_number_that_never_gets_a_separator() {
    let mut input = vec![ESC, b']'];
    input.extend(std::iter::repeat_n(b'7', 5_000));
    input.push(BEL);
    input.extend_from_slice(b"after");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn eight_bit_body_with_utf8_letter_before_real_st() {
    let mut input = s8c1t_on();
    input.push(OSC8);
    input.extend_from_slice(b"2;title ");
    input.extend_from_slice(&[0xc5, 0x9c]);
    input.extend_from_slice(b" more");
    input.push(ST8);
    input.extend_from_slice(b"after");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn eight_bit_body_with_ill_formed_lead_makes_9c_the_terminator() {
    let mut input = s8c1t_on();
    input.push(OSC8);
    input.extend_from_slice(b"2;title ");
    input.extend_from_slice(&[0xe0, 0x9c]);
    input.extend_from_slice(b"after");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn eight_bit_bare_st_after_ascii() {
    let mut input = s8c1t_on();
    input.push(OSC8);
    input.extend_from_slice(b"2;plain");
    input.push(ST8);
    input.extend_from_slice(b"after");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn overflowed_body_ended_by_each_terminator() {
    let cases: [(&str, usize); 2] = [("2", MAX_OSC_BYTES), ("5113", MAX_OSC_FILE_TRANSFER_BYTES)];
    for (number, cap) in cases {
        let chunkings = if cap > 100_000 {
            FEW_CHUNKINGS
        } else {
            CHUNKINGS
        };
        let body = osc_with_body_len(number, cap + 500);
        for terminator in [&[BEL][..], b"\x1b\\", b"\x1b[A", &[CAN][..]] {
            let mut input = terminated(body.clone(), terminator);
            input.extend_from_slice(b"after");
            assert_matches_per_byte(&input, chunkings);
        }
        let mut input = s8c1t_on();
        input.push(OSC8);
        input.extend_from_slice(number.as_bytes());
        input.push(b';');
        input.extend(std::iter::repeat_n(b'a', cap + 500));
        input.push(ST8);
        input.extend_from_slice(b"after");
        assert_matches_per_byte(&input, chunkings);
    }
}

#[test]
fn utf8_title_under_seven_bit_controls() {
    let mut input = b"\x1b]2;".to_vec();
    input.extend_from_slice("héllo wörld ✓ 日本語 🎉".as_bytes());
    input.push(BEL);
    input.extend_from_slice(b"\x1b]0;");
    input.extend_from_slice("ünï".as_bytes());
    input.extend_from_slice(b"\x1b\\");
    assert_matches_per_byte(&input, CHUNKINGS);
}

#[test]
fn two_sequences_back_to_back_with_text_between() {
    let mut input = b"text before\x1b]2;one\x07middle\x1b]52;c;".to_vec();
    input.extend(base64ish(300));
    input.extend_from_slice(b"\x1b\\\x1b]2;two\x07tail");
    assert_matches_per_byte(&input, CHUNKINGS);
}

/// Feed `input` through `push_through_tmux_passthrough` to a bulk and a
/// per-byte parser, continuing on the unconsumed rest as the terminal state
/// does, and require equal `(outputs, consumed)` for every call and equal state
/// at the end. Returns the first call's `consumed`.
fn assert_tmux_consumed_matches_per_byte(input: &[u8]) -> usize {
    let mut bulk = FreminalAnsiParser::with_string_scan(StringScan::Bulk);
    let mut per_byte = FreminalAnsiParser::with_string_scan(StringScan::PerByte);
    let mut rest = input;
    let mut first = None;
    while !rest.is_empty() {
        let from_bulk = bulk.push_through_tmux_passthrough(rest);
        let from_per_byte = per_byte.push_through_tmux_passthrough(rest);
        assert_eq!(
            from_bulk,
            from_per_byte,
            "calls differ on {} bytes",
            rest.len()
        );
        let consumed = from_bulk.1;
        assert!(consumed > 0, "no progress on {} bytes", rest.len());
        first.get_or_insert(consumed);
        rest = rest.get(consumed..).unwrap_or_default();
    }
    assert!(bulk.same_state_as(&per_byte), "end state differs");
    first.unwrap_or(0)
}

const TMUX_WRAPPER_BODY: &[u8] = b"\x1bPtmux;\x1b\x1b]52;c;SECRET\x07";

#[test]
fn tmux_wrapper_after_a_bulk_scanned_title_stops_at_the_string_terminator() {
    let mut input = osc("2", 300, b't');
    input.push(BEL);
    input.extend_from_slice(TMUX_WRAPPER_BODY);
    input.extend_from_slice(b"\x1b\\");
    let expected = input.len();
    input.extend_from_slice(b"rest of the stream");
    assert_eq!(assert_tmux_consumed_matches_per_byte(&input), expected);
}

#[test]
fn tmux_wrapper_ended_by_a_bare_esc_leaves_that_esc_pending() {
    let mut input = osc("2", 300, b't');
    input.push(BEL);
    input.extend_from_slice(TMUX_WRAPPER_BODY);
    // The ESC ends the wrapper; the byte after it is left for the next call.
    input.push(ESC);
    let expected = input.len();
    input.extend_from_slice(b"[Arest");
    assert_eq!(assert_tmux_consumed_matches_per_byte(&input), expected);
}

#[test]
fn tmux_wrapper_after_a_long_clipboard_body_in_one_push() {
    let mut input = b"\x1b]52;c;".to_vec();
    input.extend(base64ish(10_000));
    input.push(BEL);
    input.extend_from_slice(TMUX_WRAPPER_BODY);
    input.extend_from_slice(b"\x1b\\");
    let expected = input.len();
    input.extend_from_slice(b"after");
    assert_eq!(assert_tmux_consumed_matches_per_byte(&input), expected);
}

fn utf8_titles_under_eight_bit_controls(titles: usize) -> Vec<u8> {
    let mut input = s8c1t_on();
    for _ in 0..titles {
        input.extend_from_slice(&[OSC8, b'2', b';']);
        input.extend_from_slice("日本語のタイトル café déjà vu naïve ascii title ".as_bytes());
        input.extend_from_slice("本本本 ✓ 🎉 ".as_bytes());
        input.push(ST8);
    }
    input
}

#[test]
fn utf8_titles_under_eight_bit_controls_match_per_byte() {
    // 本 is E6 9C AC: its middle byte is 0x9C, which must stay text.
    assert_matches_per_byte(&utf8_titles_under_eight_bit_controls(3), CHUNKINGS);
    assert_matches_per_byte(&utf8_titles_under_eight_bit_controls(200), FEW_CHUNKINGS);
}

fn parser_after(bytes: &[u8]) -> AnsiOscParser {
    let mut parser = AnsiOscParser::new();
    for &b in bytes {
        let _ = parser.push(b);
    }
    parser
}

fn bulk_parser() -> FreminalAnsiParser {
    FreminalAnsiParser::with_string_scan(StringScan::Bulk)
}

fn push_in_reads(
    parser: &mut FreminalAnsiParser,
    input: &[u8],
    size: usize,
) -> Vec<TerminalOutput> {
    input
        .chunks(size.max(1))
        .flat_map(|chunk| parser.push(chunk))
        .collect()
}

#[test]
fn run_stops_before_each_control_byte() {
    let parser = parser_after(b"2;");
    for stop in [BEL, ESC, CAN, SUB, 0x00, 0x0a, 0x7f] {
        for s8c1t in [S8c1t::SevenBit, S8c1t::EightBit] {
            let bytes = [b'a', b'b', b'c', stop, b'd', b'e'];
            assert_eq!(parser.body_run_len(&bytes, s8c1t), 3, "stop {stop:#04x}");
        }
    }
}

#[test]
fn run_takes_the_whole_slice_when_nothing_ends_it() {
    let parser = parser_after(b"2;");
    assert_eq!(parser.body_run_len(b"plain text", S8c1t::SevenBit), 10);
    assert_eq!(parser.body_run_len(b"", S8c1t::SevenBit), 0);
}

#[test]
fn run_includes_high_bytes_only_under_seven_bit_controls() {
    let parser = parser_after(b"2;");
    let bytes = [b'a', 0x80, 0xc5, 0x9c, 0xff, b'z'];
    assert_eq!(parser.body_run_len(&bytes, S8c1t::SevenBit), 6);
    assert_eq!(parser.body_run_len(&bytes, S8c1t::EightBit), 1);
    assert_eq!(parser.body_run_len(&[0x9c, b'a'], S8c1t::EightBit), 0);
    assert_eq!(parser.body_run_len(&[0x80, b'a'], S8c1t::EightBit), 0);
}

#[test]
fn no_run_after_a_stored_esc() {
    let parser = parser_after(b"2;title\x1b");
    assert_eq!(parser.body_run_len(b"more", S8c1t::SevenBit), 0);
}

#[test]
fn no_run_while_the_number_is_unfinished_past_the_smallest_cap() {
    let parser = AnsiOscParser::with_unfinished_number(MAX_OSC_PROGRAM_STATUS_BYTES + 10);
    assert_eq!(parser.body_run_len(b"0000", S8c1t::SevenBit), 0);
}

#[test]
fn no_run_once_the_sequence_has_ended() {
    let finished = parser_after(b"2;t\x07");
    assert_eq!(finished.body_run_len(b"abc", S8c1t::SevenBit), 0);
    let cancelled = parser_after(b"2;t\x18");
    assert_eq!(cancelled.body_run_len(b"abc", S8c1t::SevenBit), 0);
}

#[test]
fn overflow_runs_only_when_the_previous_byte_is_not_esc() {
    let mut body = b"5113;".to_vec();
    body.extend(std::iter::repeat_n(b'a', MAX_OSC_FILE_TRANSFER_BYTES));
    let parser = parser_after(&body);
    assert!(matches!(parser.state, AnsiOscParserState::Overflow { .. }));
    assert_eq!(parser.body_run_len(b"abc\x07", S8c1t::SevenBit), 3);

    body.push(ESC);
    let after_esc = parser_after(&body);
    assert!(matches!(
        after_esc.state,
        AnsiOscParserState::Overflow { .. }
    ));
    assert_eq!(after_esc.body_run_len(b"abc", S8c1t::SevenBit), 0);
}

#[test]
fn run_is_cut_at_the_room_left_under_the_cap() {
    let mut body = b"2;".to_vec();
    body.extend(std::iter::repeat_n(
        b'a',
        MAX_OSC_PROGRAM_STATUS_BYTES - 3 - body.len(),
    ));
    let parser = parser_after(&body);
    assert_eq!(parser.params.len(), MAX_OSC_PROGRAM_STATUS_BYTES - 3);
    assert_eq!(parser.body_run_len(&[b'a'; 10], S8c1t::SevenBit), 3);
    assert_eq!(parser.body_run_len(b"ab", S8c1t::SevenBit), 2);

    let full = parser_after(&{
        let mut b = body.clone();
        b.extend_from_slice(b"aaa");
        b
    });
    assert_eq!(full.body_run_len(b"a", S8c1t::SevenBit), 0);
}

#[test]
fn push_body_run_matches_pushing_each_byte() {
    let mut by_run = parser_after(b"2;ab");
    by_run.push_body_run(b"cdef");
    assert_eq!(by_run, parser_after(b"2;abcdef"));

    let mut overflowed = b"5113;".to_vec();
    overflowed.extend(std::iter::repeat_n(b'a', MAX_OSC_FILE_TRANSFER_BYTES));
    let mut by_run = parser_after(&overflowed);
    by_run.push_body_run(b"cdef");
    overflowed.extend_from_slice(b"cdef");
    assert_eq!(by_run, parser_after(&overflowed));
}

#[test]
fn run_never_crosses_a_terminator_through_the_parser() {
    for terminator in [&[BEL][..], b"\x1b\\", b"\x1b[A", &[CAN][..], &[SUB][..]] {
        for number in ["2", "52", "5113"] {
            let input = terminated(osc(number, 5_000, b'x'), terminator);
            assert_matches_per_byte(&input, CHUNKINGS);
            let mut input = s8c1t_on();
            input.push(OSC8);
            input.extend_from_slice(number.as_bytes());
            input.push(b';');
            input.extend(std::iter::repeat_n(b'x', 5_000));
            input.push(ST8);
            input.extend_from_slice(b"tail");
            assert_matches_per_byte(&input, CHUNKINGS);
        }
    }
}

fn has_oversize(output: &[TerminalOutput]) -> bool {
    output.iter().any(|o| {
        matches!(
            o,
            TerminalOutput::OscResponse(
                AnsiOscType::KittyFileTransferOversize | AnsiOscType::KittyClipboardOversize
            )
        )
    })
}

#[test]
fn kitty_packets_at_the_cap_dispatch_and_one_over_is_dropped() {
    let cases = [
        ("5113", MAX_OSC_FILE_TRANSFER_BYTES),
        ("5522", MAX_OSC_KITTY_CLIPBOARD_BYTES),
    ];
    for (number, cap) in cases {
        for size in [4096, usize::MAX] {
            let mut at_cap = bulk_parser();
            let output = push_in_reads(
                &mut at_cap,
                &terminated(osc_with_body_len(number, cap), &[BEL]),
                size,
            );
            assert!(!has_oversize(&output), "{number} at the cap, reads {size}");

            let mut over = bulk_parser();
            let output = push_in_reads(
                &mut over,
                &terminated(osc_with_body_len(number, cap + 1), &[BEL]),
                size,
            );
            assert!(has_oversize(&output), "{number} one over, reads {size}");
        }
    }
}

#[test]
fn title_at_the_default_cap_dispatches_and_one_over_is_dropped() {
    for size in [4096, usize::MAX] {
        let mut at_cap = bulk_parser();
        let output = push_in_reads(
            &mut at_cap,
            &terminated(osc_with_body_len("2", MAX_OSC_BYTES), &[BEL]),
            size,
        );
        assert!(!output.is_empty(), "reads {size}");

        let mut over = bulk_parser();
        let output = push_in_reads(
            &mut over,
            &terminated(osc_with_body_len("2", MAX_OSC_BYTES + 1), &[BEL]),
            size,
        );
        assert!(output.is_empty(), "reads {size}: {output:?}");
    }
}

#[test]
fn trace_redaction_counts_the_true_length_of_a_bulk_scanned_body() {
    let mut input = b"\x1b]52;c;".to_vec();
    input.extend(base64ish(10_000));
    input.push(BEL);

    let mut bulk = bulk_parser();
    let mut per_byte = FreminalAnsiParser::with_string_scan(StringScan::PerByte);
    let _ = bulk.push(&input);
    let _ = per_byte.push(&input);

    let trace = bulk.current_trace_str();
    assert_eq!(trace, per_byte.current_trace_str());
    assert!(trace.contains("OSC 52 ("), "{trace}");
    assert!(trace.contains(" bytes, redacted)"), "{trace}");
    assert!(!trace.contains("ABCDEFGH"), "{trace}");
    // The count is the whole sequence: `ESC ]`, the body and the BEL.
    let expected = format!("OSC 52 ({} bytes, redacted)", input.len());
    assert!(trace.contains(&expected), "{trace} vs {expected}");
}

#[test]
fn osc_directly_after_plain_text_in_one_read() {
    let input = b"plain\x1b]0;title\x07".to_vec();
    assert_matches_per_byte(&input, CHUNKINGS);
}
