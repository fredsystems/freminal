// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A resize to fewer than two columns is a resize to two.
//!
//! No text can be laid out in 0 columns and no wide character in one, and a
//! pane squeezed that far comes back: what it held must still be there.

#![allow(clippy::unwrap_used)]

use freminal_buffer::buffer::Buffer;
use freminal_buffer::row::Row;
use freminal_common::buffer_states::tchar::TChar;

const WIDTH: usize = 80;
const HEIGHT: usize = 5;
const LINES: usize = 100;

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(TChar::from).collect()
}

/// A screen and its scrollback, one numbered line per row.
fn filled() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    for i in 0..LINES {
        buf.insert_text(&text(&format!("line {i} 世界")));
        buf.handle_lf();
        buf.handle_cr();
    }
    buf
}

/// The rows that hold text, scrollback included.
fn lines(buf: &Buffer) -> Vec<String> {
    buf.rows()
        .iter()
        .map(|row| {
            let text: String = row
                .cells()
                .iter()
                .map(|cell| cell.into_utf8(buf.clusters()))
                .collect();
            text.trim_end().to_owned()
        })
        .filter(|line| !line.is_empty())
        .collect()
}

fn through(mut buf: Buffer, width: usize) -> Buffer {
    let _ = buf.set_size(width, HEIGHT, 0);
    assert_eq!((buf.terminal_width(), buf.terminal_height()), (2, HEIGHT));
    let _ = buf.set_size(WIDTH, HEIGHT, 0);
    buf
}

#[test]
fn text_survives_a_width_below_two() {
    assert_eq!(lines(&filled()).len(), LINES, "fixture");
    for width in [0, 1] {
        assert_eq!(
            lines(&through(filled(), width)),
            lines(&filled()),
            "width {width}"
        );
    }
}

#[test]
fn compressed_scrollback_survives_a_width_below_two() {
    for width in [0, 1] {
        let mut buf = filled();
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let _ = buf.compress_idle_scrollback(usize::MAX);
        assert!(buf.rows().iter().any(Row::is_evicted), "fixture");

        assert_eq!(
            lines(&through(buf, width)),
            lines(&filled()),
            "width {width}"
        );
    }
}

/// The alternate screen is clipped and not wrapped again, and the primary
/// screen parked behind it is resized with it.
#[test]
fn the_parked_primary_screen_survives_a_width_below_two() {
    for width in [0, 1] {
        let mut buf = filled();
        buf.switch_to_alternate();
        buf.insert_text(&text("full screen"));
        let mut buf = through(buf, width);
        buf.switch_to_primary();
        assert_eq!(lines(&buf), lines(&filled()), "width {width}");
    }
}
