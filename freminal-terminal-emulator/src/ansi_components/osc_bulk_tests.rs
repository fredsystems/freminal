// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Differential tests for string scanning: the bulk scan must produce the
//! same output and leave the parser in the same state as the byte-at-a-time
//! scan, for every way of splitting the input across reads.

use crate::ansi::{FreminalAnsiParser, StringScan};
use crate::ansi_components::osc::{
    MAX_OSC_BYTES, MAX_OSC_CLIPBOARD_BYTES, MAX_OSC_FILE_TRANSFER_BYTES,
    MAX_OSC_KITTY_CLIPBOARD_BYTES, MAX_OSC_PROGRAM_STATUS_BYTES, MAX_OSC_TEXT_SIZING_BYTES,
};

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

#[test]
fn osc_directly_after_plain_text_in_one_read() {
    let input = b"plain\x1b]0;title\x07".to_vec();
    assert_matches_per_byte(&input, CHUNKINGS);
}
