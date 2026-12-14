// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A scrolled-back view keeps its place across a resize.
//!
//! The view is measured in rows above the live bottom, and a resize changes
//! both how many rows the text occupies and how tall the window is. If that
//! offset were left alone the view would show different text afterwards, so
//! the emulator translates it when it applies the resize. Every test drives a
//! headless [`TerminalEmulator`] the way the PTY thread does and asserts on
//! the text at the top of the published snapshot, not on internal indices.

use freminal_common::buffer_states::tchar::TChar;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

const FONT_W: usize = 8;
const FONT_H: usize = 16;

/// The text of the top visible row of a snapshot, trailing blanks trimmed.
fn top_row(snap: &TerminalSnapshot) -> String {
    let mut out = String::new();
    for c in snap.visible_chars.iter() {
        match c {
            TChar::NewLine => break,
            TChar::Space => out.push(' '),
            TChar::Ascii(b) => out.push(char::from(*b)),
            TChar::Utf8(buf, len) => {
                out.push_str(&String::from_utf8_lossy(&buf[..usize::from(*len)]));
            }
            TChar::Cluster(_) => out.push('?'),
        }
    }
    out.trim_end().to_owned()
}

/// A headless emulator of the given size.
fn emulator(width: usize, height: usize, limit: Option<usize>) -> TerminalEmulator {
    let (mut emu, _rx) = TerminalEmulator::new_headless(limit);
    emu.handle_resize_event(width, height, FONT_W, FONT_H);
    emu
}

/// Write `count` numbered lines. Every fourth one is long enough to wrap at
/// widths under 40 columns, so a width change re-wraps some of them and not
/// others.
fn fill(emu: &mut TerminalEmulator, count: usize) {
    for i in 0..count {
        let line = if i % 4 == 0 {
            format!("LINE{i:03}-{}", "abcdefghij".repeat(3))
        } else {
            format!("LINE{i:03}")
        };
        emu.handle_incoming_data(format!("{line}\r\n").as_bytes());
    }
}

/// Scroll so the top visible row starts with `prefix`, and return the offset.
fn scroll_to(emu: &mut TerminalEmulator, prefix: &str) -> usize {
    let max = emu.build_snapshot().max_scroll_offset;
    for offset in 0..=max {
        emu.set_requested_scroll_offset(offset);
        let snap = emu.build_snapshot();
        if top_row(&snap).starts_with(prefix) {
            return offset;
        }
    }
    panic!("no scroll offset up to {max} puts {prefix} at the top");
}

fn assert_top(emu: &mut TerminalEmulator, prefix: &str, context: &str) {
    let snap = emu.build_snapshot();
    assert!(
        top_row(&snap).starts_with(prefix),
        "{context}: expected the top row to start with {prefix}, got {:?} \
         (scroll_offset {}, max {})",
        top_row(&snap),
        snap.scroll_offset,
        snap.max_scroll_offset,
    );
    assert!(
        snap.scroll_offset > 0,
        "{context}: the view is scrolled back"
    );
}

#[test]
fn narrowing_and_widening_keep_the_same_line_at_the_top() {
    let mut emu = emulator(20, 6, None);
    fill(&mut emu, 60);
    let offset = scroll_to(&mut emu, "LINE030");
    assert!(offset > 0);

    emu.handle_resize_event(12, 6, FONT_W, FONT_H);
    assert_top(&mut emu, "LINE030", "after narrowing");

    emu.handle_resize_event(40, 6, FONT_W, FONT_H);
    assert_top(&mut emu, "LINE030", "after widening");
}

#[test]
fn a_long_wrapped_line_at_the_top_stays_at_the_top() {
    let mut emu = emulator(20, 6, None);
    fill(&mut emu, 60);
    scroll_to(&mut emu, "LINE028");

    emu.handle_resize_event(9, 6, FONT_W, FONT_H);
    assert_top(&mut emu, "LINE028", "after narrowing");

    emu.handle_resize_event(30, 6, FONT_W, FONT_H);
    assert_top(&mut emu, "LINE028", "after widening");
}

#[test]
fn a_height_change_keeps_the_same_line_at_the_top() {
    let mut emu = emulator(20, 8, None);
    fill(&mut emu, 60);
    scroll_to(&mut emu, "LINE020");

    emu.handle_resize_event(20, 5, FONT_W, FONT_H);
    assert_top(&mut emu, "LINE020", "after shrinking the height");

    emu.handle_resize_event(20, 12, FONT_W, FONT_H);
    assert_top(&mut emu, "LINE020", "after growing the height");
}

#[test]
fn a_resize_that_only_drops_blank_rows_keeps_the_line_at_the_top() {
    let mut emu = emulator(20, 8, None);
    fill(&mut emu, 40);
    // Home the cursor and erase the screen below it: the visible window is
    // blank under the cursor, so a shorter window drops rows from the bottom
    // instead of pushing text into scrollback.
    emu.handle_incoming_data(b"\x1b[H\x1b[J");
    scroll_to(&mut emu, "LINE020");
    let generation = emu.build_snapshot().reflow_latest;

    emu.handle_resize_event(20, 4, FONT_W, FONT_H);
    assert_ne!(
        emu.build_snapshot().reflow_latest,
        generation,
        "the shorter window dropped rows, which the reflow log records"
    );
    assert_top(&mut emu, "LINE020", "after dropping blank rows");
}

#[test]
fn an_evicted_top_row_clamps_to_the_oldest_retained_row() {
    let mut emu = emulator(20, 6, Some(40));
    fill(&mut emu, 120);
    let max = emu.build_snapshot().max_scroll_offset;
    assert!(max > 3, "the scrollback is deep enough to scroll into");
    // Two rows below the oldest retained one.
    emu.set_requested_scroll_offset(max - 2);
    let before = top_row(&emu.build_snapshot());

    // Narrowing re-wraps the text into many more rows, so the scrollback limit
    // evicts rows from the front, and the row that was at the top goes.
    emu.handle_resize_event(8, 6, FONT_W, FONT_H);
    let snap = emu.build_snapshot();
    assert!(snap.max_scroll_offset > 0);
    assert_eq!(
        snap.scroll_offset, snap.max_scroll_offset,
        "an evicted top row leaves the view at the oldest retained row"
    );
    assert!(
        !top_row(&snap).starts_with(&before[..7]),
        "the evicted line {before:?} is gone, not shown again: {:?}",
        top_row(&snap)
    );
}

#[test]
fn a_view_at_the_live_bottom_stays_there() {
    let mut emu = emulator(20, 6, None);
    fill(&mut emu, 60);
    assert_eq!(emu.build_snapshot().scroll_offset, 0);

    emu.handle_resize_event(12, 6, FONT_W, FONT_H);
    let snap = emu.build_snapshot();
    assert_eq!(snap.scroll_offset, 0, "narrowing leaves the bottom view");

    emu.handle_resize_event(40, 8, FONT_W, FONT_H);
    let snap = emu.build_snapshot();
    assert_eq!(snap.scroll_offset, 0, "widening leaves the bottom view");
}

#[test]
fn a_resize_to_the_same_size_leaves_the_view_alone() {
    let mut emu = emulator(20, 6, None);
    fill(&mut emu, 60);
    let offset = scroll_to(&mut emu, "LINE030");

    emu.handle_resize_event(20, 6, FONT_W, FONT_H);
    assert_eq!(emu.build_snapshot().scroll_offset, offset);
    assert_top(&mut emu, "LINE030", "after a no-op resize");
}

#[test]
fn a_resize_on_the_alternate_screen_leaves_no_view_behind() {
    let mut emu = emulator(20, 6, None);
    fill(&mut emu, 60);
    emu.handle_incoming_data(b"\x1b[?1049h");
    emu.set_requested_scroll_offset(9);

    emu.handle_resize_event(12, 6, FONT_W, FONT_H);
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.scroll_offset, 0,
        "the alternate screen has no scrollback"
    );
    assert_eq!(snap.max_scroll_offset, 0);
}
