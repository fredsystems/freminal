// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Start of String (`ESC X`, C1 `0x98`) and Privacy Message (`ESC ^`, C1
//! `0x9E`) are consumed up to ST and never reach the screen.

mod vttest_common;
use vttest_common::VtTestHelper;

fn first_row_after(input: &[u8]) -> String {
    let mut h = VtTestHelper::new_default();
    h.feed(input);
    h.screen_text().first().cloned().unwrap_or_default()
}

#[test]
fn seven_bit_sos_body_is_not_printed() {
    assert_eq!(first_row_after(b"A\x1bXsecret body\x1b\\B"), "AB");
}

#[test]
fn seven_bit_pm_body_is_not_printed() {
    assert_eq!(first_row_after(b"A\x1b^secret body\x1b\\B"), "AB");
}

#[test]
fn eight_bit_sos_and_pm_bodies_are_not_printed_under_s8c1t() {
    assert_eq!(first_row_after(b"\x1b GA\x98hidden\x9CB"), "AB");
    assert_eq!(first_row_after(b"\x1b GA\x9Ehidden\x9CB"), "AB");
}

#[test]
fn bare_esc_ends_the_string_and_starts_an_escape() {
    // The CSI after the bare ESC runs (cursor to column 5), so `X` lands there.
    assert_eq!(first_row_after(b"\x1b^abc\x1b[5GX"), "    X");
}

#[test]
fn can_and_sub_cancel_the_string() {
    assert_eq!(first_row_after(b"\x1b^abc\x18text"), "text");
    assert_eq!(first_row_after(b"\x1bXabc\x1atext"), "text");
}

#[test]
fn bel_inside_the_string_does_not_end_it() {
    assert_eq!(first_row_after(b"\x1b^abc\x07def\x1b\\ok"), "ok");
}

#[test]
fn a_four_mebibyte_body_is_consumed_and_ends_at_st() {
    let mut input = b"\x1bX".to_vec();
    input.resize(input.len() + 4 * 1024 * 1024, b'z');
    input.extend_from_slice(b"\x1b\\after");
    assert_eq!(first_row_after(&input), "after");
}
