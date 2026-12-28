// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A resize to a width of 0 is a resize to one column.
//!
//! No text can be laid out in 0 columns, and a pane squeezed that far comes
//! back: what it held must still be there.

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
    let _ = buf.set_size(WIDTH, HEIGHT, 0);
    buf
}

#[test]
fn narrow_text_survives_a_width_of_zero() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    let expected: Vec<String> = (0..LINES).map(|i| format!("line {i}")).collect();
    for line in &expected {
        buf.insert_text(&text(line));
        buf.handle_lf();
        buf.handle_cr();
    }
    assert_eq!(lines(&buf), expected, "fixture");

    assert_eq!(lines(&through(buf, 0)), expected);
}

#[test]
fn a_width_of_zero_is_one_column() {
    let mut buf = filled();
    let _ = buf.set_size(0, HEIGHT, 0);
    assert_eq!((buf.terminal_width(), buf.terminal_height()), (1, HEIGHT));
}

/// Wide characters do not fit in one column and are lost there. A width of 0
/// does what a width of 1 does, no more and no less.
#[test]
fn a_width_of_zero_leaves_what_one_column_leaves() {
    assert_eq!(lines(&through(filled(), 0)), lines(&through(filled(), 1)));

    let packed = || {
        let mut buf = filled();
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let _ = buf.compress_idle_scrollback(usize::MAX);
        assert!(buf.rows().iter().any(Row::is_evicted), "fixture");
        buf
    };
    assert_eq!(lines(&through(packed(), 0)), lines(&through(packed(), 1)));
}

/// The alternate screen is clipped and not wrapped again, and the primary
/// screen parked behind it is resized with it.
#[test]
fn the_parked_primary_screen_survives_a_width_of_zero() {
    let expected = lines(&through(filled(), 1));
    let mut buf = filled();
    buf.switch_to_alternate();
    buf.insert_text(&text("full screen"));
    let mut buf = through(buf, 0);
    buf.switch_to_primary();
    assert_eq!(lines(&buf), expected);
}
