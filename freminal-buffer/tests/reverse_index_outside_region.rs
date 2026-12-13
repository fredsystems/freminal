// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Reverse index (RI) on the primary screen with a scroll region set, when the
//! cursor sits outside the region.
//!
//! Outside the region RI never scrolls: it moves the cursor up one row, and
//! stops at the top of the screen. The top of the screen is the top of the
//! visible window, not the top of the stored rows, so with scrollback behind it
//! the cursor must not enter scrollback. These cases go through the public API
//! only, so they run the debug-build consistency checks as every other crate
//! does.

use freminal_buffer::buffer::Buffer;
use freminal_common::buffer_states::tchar::TChar;

const WIDTH: usize = 12;
const HEIGHT: usize = 6;
/// 1-based inclusive bounds of the scroll region: screen rows 3 and 4
/// (0-based 2 and 3), so screen rows 0 and 1 are above it.
const REGION_TOP: usize = 3;
const REGION_BOTTOM: usize = 4;

fn text(s: &str) -> Vec<TChar> {
    s.bytes().map(TChar::Ascii).collect()
}

/// A primary buffer holding more lines than the screen shows, so scrollback
/// sits behind the window, with the scroll region set and the cursor homed.
fn buffer_with_scrollback() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    for n in 0..20 {
        buf.insert_text(&text(&format!("line{n:02}")));
        buf.handle_lf();
        buf.handle_cr();
    }
    buf.set_scroll_region(REGION_TOP, REGION_BOTTOM);
    buf
}

const fn window_start(buf: &Buffer) -> usize {
    buf.rows().len() - HEIGHT
}

#[test]
fn ri_on_the_top_screen_row_above_the_region_stays_on_the_window() {
    let mut buf = buffer_with_scrollback();
    assert!(window_start(&buf) > 0, "the test needs scrollback");
    buf.set_cursor_pos(Some(0), Some(0));
    let before = buf.cursor().pos.y;
    assert_eq!(before, window_start(&buf));

    buf.handle_ri();

    assert_eq!(
        buf.cursor().pos.y,
        before,
        "RI at the top of the screen must not move the cursor into scrollback"
    );
    assert_eq!(buf.cursor_screen_pos().y, 0);
}

#[test]
fn ri_above_the_region_still_moves_up_inside_the_screen() {
    let mut buf = buffer_with_scrollback();
    buf.set_cursor_pos(Some(0), Some(1));
    let before = buf.cursor().pos.y;

    buf.handle_ri();

    assert_eq!(buf.cursor().pos.y, before - 1);
    assert_eq!(buf.cursor_screen_pos().y, 0);
}

#[test]
fn ri_below_the_region_still_moves_up() {
    let mut buf = buffer_with_scrollback();
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    let before = buf.cursor().pos.y;

    buf.handle_ri();

    assert_eq!(buf.cursor().pos.y, before - 1);
    assert_eq!(buf.cursor_screen_pos().y, HEIGHT - 2);
}

#[test]
fn text_after_ri_above_the_region_writes_to_a_compressed_scrollback_buffer() {
    let mut buf = buffer_with_scrollback();
    // The idle tick has compacted and compressed everything below the window.
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
    buf.set_cursor_pos(Some(0), Some(0));

    buf.handle_ri();
    buf.insert_text(&text("X"));

    // `cursor_screen_pos` saturates at 0 for a cursor above the window, so the
    // absolute index is what shows the write stayed on the window.
    assert_eq!(
        buf.cursor().pos.y,
        window_start(&buf),
        "the write belongs to the top screen row, not to scrollback"
    );
    assert_eq!(buf.cursor_screen_pos().y, 0);
}
