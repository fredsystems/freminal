// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: backspace under extended reverse-wraparound (`?1045`, XTREVWRAP2).
//!
//! With `?1045` a backspace at the left margin goes to the right margin of the
//! row above, and from the top margin row to the bottom margin row of the
//! scroll region. The cursor never enters scrollback. The mode works without
//! `?45` and needs DECAWM, as xterm's `CursorBack` has it.

use freminal_common::buffer_states::{
    modes::{
        decawm::Decawm, declrmm::Declrmm, reverse_wrap_around::ReverseWrapAround,
        xt_rev_wrap2::XtRevWrap2,
    },
    tchar::TChar,
};

use crate::buffer::Buffer;

const WIDTH: usize = 10;
const HEIGHT: usize = 5;

fn text(s: &str) -> Vec<TChar> {
    s.bytes().map(TChar::Ascii).collect()
}

/// A `WIDTH` x `HEIGHT` primary screen with `lines` numbered lines written, so
/// that scrollback exists above the window, and the cursor on the last row.
fn buffer_with_scrollback(lines: usize) -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(500);
    for i in 0..lines {
        buf.insert_text(&text(&format!("line{i:04}")));
        buf.handle_lf();
        buf.handle_cr();
    }
    assert!(buf.visible_window_start(0) > 0, "setup: scrollback exists");
    buf
}

/// The cursor's screen position `(x, y)`.
fn screen_pos(buf: &Buffer) -> (usize, usize) {
    let pos = buf.cursor_screen_pos();
    (pos.x, pos.y)
}

/// Backspace with `?1045` only (no `?45`).
fn back_ext(buf: &mut Buffer) {
    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Enabled);
}

/// Backspace with `?45` and `?1045` both set.
fn back_both(buf: &mut Buffer) {
    buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Enabled);
}

/// Backspace with `?45` only.
fn back_45(buf: &mut Buffer) {
    buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
}

fn go_to(buf: &mut Buffer, x: usize, screen_y: usize) {
    buf.set_cursor_pos(Some(x), Some(screen_y));
}

/// The cursor is on a retained row of the live window and a write lands there.
#[track_caller]
fn assert_write_lands_on_screen(buf: &mut Buffer) {
    let start = buf.visible_window_start(0);
    let pos = buf.cursor().pos;
    let (x, y) = (pos.x, pos.y);
    assert!(y >= start, "cursor row {y} is in scrollback");
    assert!(!buf.rows[y].is_evicted(), "cursor row {y} is compressed");
    buf.insert_text(&[TChar::Ascii(b'Z')]);
    assert_eq!(
        buf.rows[y].cells().get(x).map(|cell| *cell.tchar()),
        Some(TChar::Ascii(b'Z')),
        "the write landed on the cursor's cell"
    );
}

// ── the top-left of the screen ───────────────────────────────────────────────

#[test]
fn at_the_top_left_of_the_screen_it_wraps_to_the_bottom_right_not_into_scrollback() {
    let mut buf = buffer_with_scrollback(30);
    let len = buf.rows.len();
    let start = buf.visible_window_start(0);
    go_to(&mut buf, 0, 0);

    back_both(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
    assert_eq!(buf.visible_window_start(0), start, "nothing scrolled");
    assert_eq!(buf.rows.len(), len, "no row was added");
    assert_write_lands_on_screen(&mut buf);
}

#[test]
fn extended_reverse_wrap_does_not_need_mode_45() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 0);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
}

#[test]
fn at_the_top_left_over_compressed_scrollback_a_write_lands_on_screen() {
    let mut buf = buffer_with_scrollback(60);
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let scrollback = buf.visible_window_start(0);
    assert!(buf.compress_scrollback_block(0, scrollback), "setup");
    assert!(buf.rows[scrollback - 1].is_evicted(), "setup: compressed");
    go_to(&mut buf, 0, 0);

    back_both(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
    assert_write_lands_on_screen(&mut buf);
}

#[test]
fn repeated_backspaces_walk_up_and_around_the_screen() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 1, 0);

    back_both(&mut buf);
    assert_eq!(screen_pos(&buf), (0, 0));
    back_both(&mut buf);
    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1), "around the top");
    back_both(&mut buf);
    assert_eq!(screen_pos(&buf), (WIDTH - 2, HEIGHT - 1));
}

#[test]
fn mid_screen_it_wraps_to_the_right_margin_of_the_row_above() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 3);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2));
}

#[test]
fn a_young_primary_screen_gets_the_rows_it_wraps_to() {
    // No row below the first exists yet.
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    assert!(buf.rows.len() < HEIGHT, "setup: a young buffer");

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
    assert!(buf.cursor().pos.y < buf.rows.len(), "the row exists");
    assert_write_lands_on_screen(&mut buf);
}

#[test]
fn on_the_alternate_screen_it_wraps_to_the_bottom_right() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.enter_fresh_alternate();
    go_to(&mut buf, 0, 0);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, HEIGHT - 1));
    assert_eq!(buf.rows.len(), HEIGHT);
}

// ── scroll region (DECSTBM) ──────────────────────────────────────────────────

#[test]
fn on_the_region_top_it_wraps_to_the_region_bottom_right() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(2, 4); // screen rows 1..=3
    go_to(&mut buf, 0, 1);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 3));
    assert_write_lands_on_screen(&mut buf);
}

#[test]
fn inside_the_region_it_wraps_to_the_row_above() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(2, 4);
    go_to(&mut buf, 0, 2);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 1));
}

#[test]
fn below_the_region_it_wraps_to_the_row_above_even_inside_the_region() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(2, 3); // screen rows 1..=2
    go_to(&mut buf, 0, 4);

    back_ext(&mut buf);

    assert_eq!(
        screen_pos(&buf),
        (WIDTH - 1, 3),
        "one row up, not the region"
    );
}

#[test]
fn above_the_region_on_the_top_screen_row_it_stays_put() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(3, 5); // screen rows 2..=4
    go_to(&mut buf, 0, 0);
    let before = buf.cursor().pos;

    back_ext(&mut buf);

    assert_eq!(
        buf.cursor().pos,
        before,
        "nowhere to wrap to, never scrollback"
    );
}

#[test]
fn above_the_region_below_the_top_screen_row_it_wraps_one_row_up() {
    let mut buf = buffer_with_scrollback(30);
    buf.set_scroll_region(4, 5); // screen rows 3..=4
    go_to(&mut buf, 0, 2);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 1));
}

// ── left and right margins (DECLRMM) ─────────────────────────────────────────

/// DECLRMM on with margins at columns 2..=7 (0-based).
fn with_margins(buf: &mut Buffer) {
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8);
}

#[test]
fn at_the_left_margin_it_wraps_to_the_right_margin_of_the_row_above() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 2, 3);

    back_ext(&mut buf);

    assert_eq!(
        screen_pos(&buf),
        (7, 2),
        "the right margin, not the last column"
    );
}

#[test]
fn at_the_left_margin_of_the_top_row_it_wraps_to_the_bottom_right_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 2, 0);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (7, HEIGHT - 1));
}

#[test]
fn right_of_the_left_margin_it_moves_one_column_left() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 3, 0);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (2, 0));
}

#[test]
fn left_of_the_left_margin_it_walks_to_column_zero_then_wraps_to_the_right_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 1, 2);

    back_ext(&mut buf);
    assert_eq!(screen_pos(&buf), (0, 2), "the margin does not hold it back");
    back_ext(&mut buf);
    assert_eq!(
        screen_pos(&buf),
        (7, 1),
        "then the right margin of the row above"
    );
}

// ── pending wrap ─────────────────────────────────────────────────────────────

#[test]
fn from_pending_wrap_it_only_clears_the_pending_wrap() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 2);
    buf.insert_text(&text("abcdefghij"));
    assert_eq!(buf.cursor().pos.x, WIDTH, "setup: pending wrap");

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2), "stays on the last column");
}

#[test]
fn from_pending_wrap_at_the_right_margin_it_stays_on_the_margin() {
    let mut buf = buffer_with_scrollback(30);
    with_margins(&mut buf);
    go_to(&mut buf, 2, 2);
    buf.insert_text(&text("abcdef"));
    assert_eq!(buf.cursor().pos.x, 8, "setup: pending wrap past the margin");

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (7, 2));
}

#[test]
fn from_pending_wrap_the_next_backspace_moves_left() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 2);
    buf.insert_text(&text("abcdefghij"));

    back_ext(&mut buf);
    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 2, 2));
}

// ── the modes it depends on, and the ones it leaves alone ────────────────────

#[test]
fn without_autowrap_extended_reverse_wrap_does_nothing() {
    let mut buf = buffer_with_scrollback(30);
    buf.wrap_enabled = Decawm::NoAutoWrap;
    go_to(&mut buf, 0, 0);
    let before = buf.cursor().pos;

    back_ext(&mut buf);

    assert_eq!(buf.cursor().pos, before);
}

#[test]
fn without_autowrap_extended_reverse_wrap_does_not_wrap_mid_screen() {
    let mut buf = buffer_with_scrollback(30);
    buf.wrap_enabled = Decawm::NoAutoWrap;
    go_to(&mut buf, 0, 3);

    back_ext(&mut buf);

    assert_eq!(screen_pos(&buf), (0, 3));
}

#[test]
fn mode_45_alone_stays_put_at_the_top_left_of_the_screen() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 0);
    let before = buf.cursor().pos;

    back_45(&mut buf);

    assert_eq!(buf.cursor().pos, before, "mode 45 never enters scrollback");
}

#[test]
fn mode_45_alone_still_wraps_to_the_row_above_mid_screen() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 3);

    back_45(&mut buf);

    assert_eq!(screen_pos(&buf), (WIDTH - 1, 2));
}

#[test]
fn with_both_modes_off_nothing_wraps() {
    let mut buf = buffer_with_scrollback(30);
    go_to(&mut buf, 0, 3);

    buf.handle_backspace(ReverseWrapAround::DontWrap, XtRevWrap2::Disabled);

    assert_eq!(screen_pos(&buf), (0, 3));
}
