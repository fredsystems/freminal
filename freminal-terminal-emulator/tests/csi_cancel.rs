// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! CAN (`0x18`) and SUB (`0x1A`) cancel a control sequence in progress, so a
//! cancelled CSI changes nothing on screen.

mod vttest_common;
use vttest_common::VtTestHelper;

fn first_row_after(input: &[u8]) -> String {
    let mut h = VtTestHelper::new_default();
    h.feed(input);
    h.screen_text().first().cloned().unwrap_or_default()
}

#[test]
fn a_csi_cancelled_by_can_or_sub_does_not_move_the_cursor() {
    // An applied `CSI 5 C` would put the X in column 6.
    assert_eq!(first_row_after(b"\x1b[5\x18CX"), "CX");
    assert_eq!(first_row_after(b"\x1b[5\x1aCX"), "CX");
}

#[test]
fn a_private_csi_cancelled_by_can_does_not_change_the_mode() {
    let mut h = VtTestHelper::new_default();
    // Hide the cursor, then try to show it with a cancelled `CSI ? 25 h`.
    h.feed(b"\x1b[?25l\x1b[?25\x18h");
    assert_eq!(h.screen_text().first().cloned().unwrap_or_default(), "h");
    // The mode itself is still reset: DECRQM answers `2` (reset), not `1` (set).
    let _ = h.drain_pty_writes();
    h.feed(b"\x1b[?25$p");
    let reply = h.drain_pty_writes_concatenated();
    assert_eq!(reply, b"\x1b[?25;2$y");
}

#[test]
fn a_c0_that_is_not_a_cancel_does_not_stop_the_csi() {
    // The backspace executes and `CSI 5 C` still moves right by five.
    assert_eq!(first_row_after(b"\x1b[5\x08CX"), "     X");
}
