// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A cursor count too large for any integer is capped at 65535 (xterm's
//! `MAX_I_PARAM`) rather than dropping the sequence, so the cursor still
//! travels to the edge of the screen.

mod vttest_common;
use vttest_common::VtTestHelper;

const HUGE: &str = "99999999999";

fn at_center() -> VtTestHelper {
    let mut h = VtTestHelper::new_default();
    h.feed(b"\x1b[10;10H");
    h
}

#[test]
fn an_oversized_cup_goes_to_the_bottom_right_corner() {
    let mut h = VtTestHelper::new_default();
    h.feed(format!("\x1b[{HUGE};{HUGE}H").as_bytes());
    let (cols, rows) = (h.width, h.height);
    h.assert_cursor_pos(cols - 1, rows - 1);
}

#[test]
fn a_twenty_five_digit_count_is_capped_the_same_way() {
    let big = "9".repeat(25);
    let mut h = VtTestHelper::new_default();
    h.feed(format!("\x1b[{big};{big}H").as_bytes());
    let (cols, rows) = (h.width, h.height);
    h.assert_cursor_pos(cols - 1, rows - 1);
}

#[test]
fn an_oversized_cuu_reaches_the_top_row() {
    let mut h = at_center();
    h.feed(format!("\x1b[{HUGE}A").as_bytes());
    h.assert_cursor_pos(9, 0);
}

#[test]
fn an_oversized_cud_reaches_the_bottom_row() {
    let mut h = at_center();
    h.feed(format!("\x1b[{HUGE}B").as_bytes());
    let rows = h.height;
    h.assert_cursor_pos(9, rows - 1);
}

#[test]
fn an_oversized_cuf_reaches_the_last_column() {
    let mut h = at_center();
    h.feed(format!("\x1b[{HUGE}C").as_bytes());
    let cols = h.width;
    h.assert_cursor_pos(cols - 1, 9);
}

#[test]
fn an_oversized_cub_reaches_the_first_column() {
    let mut h = at_center();
    h.feed(format!("\x1b[{HUGE}D").as_bytes());
    h.assert_cursor_pos(0, 9);
}

#[test]
fn oversized_cnl_and_cpl_reach_the_edge_row_in_the_first_column() {
    let mut h = at_center();
    h.feed(format!("\x1b[{HUGE}E").as_bytes());
    let rows = h.height;
    h.assert_cursor_pos(0, rows - 1);
    h.feed(format!("\x1b[{HUGE}F").as_bytes());
    h.assert_cursor_pos(0, 0);
}

#[test]
fn oversized_cha_and_vpa_reach_the_last_column_and_row() {
    let mut h = at_center();
    h.feed(format!("\x1b[{HUGE}G").as_bytes());
    let cols = h.width;
    h.assert_cursor_pos(cols - 1, 9);
    h.feed(format!("\x1b[{HUGE}d").as_bytes());
    let rows = h.height;
    h.assert_cursor_pos(cols - 1, rows - 1);
}
