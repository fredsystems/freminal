// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! DECSTBM defaults, end to end: a missing, zero or too-large bottom is the
//! last line, and a region whose bottom is not below its top is ignored.

mod vttest_common;
use vttest_common::VtTestHelper;

/// Fill rows 1..=24 with `R01`..`R24`, then set the region and park the cursor
/// on the last row, so a line feed scrolls the region.
fn scroll_once_after(setup: &[u8]) -> Vec<String> {
    let mut h = VtTestHelper::new_default();
    for row in 1..=24_u32 {
        h.feed(format!("\x1b[{row};1HR{row:02}").as_bytes());
    }
    h.feed(setup);
    h.feed(b"\x1b[24;1H\n");
    h.screen_text()
}

#[test]
fn a_region_with_no_bottom_keeps_the_rows_above_it_fixed() {
    for setup in [&b"\x1b[5r"[..], b"\x1b[5;0r", b"\x1b[5;999r"] {
        let text = scroll_once_after(setup);
        assert_eq!(text[3], "R04", "{setup:?}");
        assert_eq!(text[4], "R06", "{setup:?}: row 5 scrolled up");
        assert_eq!(text[22], "R24", "{setup:?}");
        assert_eq!(text[23], "", "{setup:?}: bottom row blanked");
    }
}

#[test]
fn an_inverted_region_leaves_the_previous_region_in_force() {
    // Region 3..=8 is set, then `CSI 10;5 r` must change nothing: scrolling
    // at the bottom of the screen (below the region) does not touch it.
    let mut h = VtTestHelper::new_default();
    h.feed(b"\x1b[3;8r\x1b[6;4H\x1b[10;5r");
    h.assert_cursor_pos(3, 5);
    h.feed(b"\x1b[8;1H\n");
    // The linefeed at row 8 scrolls the 3..=8 region, so the cursor stays on 8.
    h.assert_cursor_pos(0, 7);
}

#[test]
fn csi_r_with_no_parameters_resets_the_region_and_homes() {
    let mut h = VtTestHelper::new_default();
    h.feed(b"\x1b[3;8r\x1b[6;4H\x1b[r");
    h.assert_cursor_pos(0, 0);
    h.feed(b"\x1b[8;1H\n");
    h.assert_cursor_pos(0, 8);
}
