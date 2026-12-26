// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! `set_cursor_screen_pos_absolute`: the placement a restore of saved cursor
//! state uses.
//!
//! The placement must land on the screen row asked for whatever the history
//! above it holds, ignore origin mode and margins, and settle a pending wrap.

use freminal_buffer::buffer::{Buffer, WrapState};
use freminal_common::buffer_states::modes::decom::Decom;
use freminal_common::buffer_states::tchar::TChar;

const WIDTH: usize = 10;
const HEIGHT: usize = 3;

fn text(len: usize) -> Vec<TChar> {
    vec![TChar::Ascii(b'x'); len]
}

fn at(buf: &Buffer) -> (usize, usize) {
    let pos = buf.cursor_screen_pos();
    (pos.x, pos.y)
}

#[test]
fn placement_lands_on_the_requested_screen_row_with_scrollback_above() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    for _ in 0..8 {
        buf.handle_lf();
    }
    let bottom = buf.cursor().pos.y;
    assert_eq!(at(&buf).1, HEIGHT - 1);

    buf.set_cursor_screen_pos_absolute(2, 1);

    assert_eq!(at(&buf), (2, 1));
    assert_eq!(buf.cursor().pos.y, bottom - 1, "the retained row above");
    buf.set_cursor_screen_pos_absolute(0, 0);
    assert_eq!(at(&buf), (0, 0));
    assert_eq!(buf.cursor().pos.y, bottom - (HEIGHT - 1));
}

#[test]
fn placement_clamps_both_axes_to_the_screen() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.set_cursor_screen_pos_absolute(999, 999);
    assert_eq!(at(&buf), (WIDTH - 1, HEIGHT - 1));
    buf.set_cursor_screen_pos_absolute(0, 0);
    assert_eq!(at(&buf), (0, 0));
}

#[test]
fn placement_below_the_rows_the_primary_screen_holds_pushes_rows() {
    let mut buf = Buffer::new(WIDTH, 5);
    buf.set_cursor_screen_pos_absolute(3, 4);
    assert_eq!(at(&buf), (3, 4));
    // The row exists: text can be written there.
    buf.insert_text(&text(2));
    assert_eq!(at(&buf), (5, 4));
}

#[test]
fn placement_works_on_the_alternate_screen() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.switch_to_alternate();
    buf.set_cursor_screen_pos_absolute(4, 2);
    assert_eq!(at(&buf), (4, 2));
    buf.set_cursor_screen_pos_absolute(500, 500);
    assert_eq!(at(&buf), (WIDTH - 1, HEIGHT - 1));
}

#[test]
fn placement_ignores_origin_mode_and_the_scroll_region() {
    let mut buf = Buffer::new(WIDTH, 6);
    buf.set_scroll_region(3, 5);
    buf.set_decom(Decom::OriginMode);
    buf.set_cursor_screen_pos_absolute(1, 0);
    assert_eq!(at(&buf), (1, 0));
}

#[test]
fn placement_settles_a_pending_wrap() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.insert_text(&text(WIDTH));
    assert_eq!(buf.wrap_state(), WrapState::Pending);
    buf.set_cursor_screen_pos_absolute(WIDTH - 1, 0);
    assert_eq!(buf.wrap_state(), WrapState::Settled);
}
