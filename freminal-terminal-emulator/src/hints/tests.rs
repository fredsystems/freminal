// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::fmt::Write as _;

use freminal_common::buffer_states::buffer_type::BufferType;

use super::*;
use crate::interface::TerminalEmulator;

use HintKind::{Ipv4, Ipv6, Number};
use HintPresence::{Gone, Shown};
use HintSearch::{Complete, Incomplete};

fn emulator(width: usize, height: usize, output: &str) -> TerminalEmulator {
    let (mut emu, _rx) = TerminalEmulator::new_headless(None);
    let _ = emu.set_win_size(width, height, 8, 16);
    emu.handle_incoming_data(output.as_bytes());
    emu
}

fn screen(width: usize, height: usize, output: &str) -> TerminalSnapshot {
    emulator(width, height, output).build_snapshot()
}

/// Text linked to `address` with OSC 8.
fn link(address: &str, text: &str) -> String {
    format!("\x1b]8;;{address}\x1b\\{text}\x1b]8;;\x1b\\")
}

/// A text sizing block of `metadata` holding `text`.
fn block(metadata: &str, text: &str) -> String {
    format!("\x1b]66;{metadata};{text}\x1b\\")
}

fn shown(found: &HintTargets) -> Vec<&str> {
    found.targets.iter().map(|t| t.shown.as_str()).collect()
}

fn kinds(found: &HintTargets) -> Vec<HintTargetKind> {
    found.targets.iter().map(|t| t.kind).collect()
}

/// `(row, columns)` of a target, with the row as a retained index.
fn place(snapshot: &TerminalSnapshot, target: &HintTarget) -> Vec<(usize, Range<usize>)> {
    target
        .cells
        .iter()
        .map(|cells| {
            let row = snapshot
                .retained_index_of(cells.row)
                .expect("a target's row is retained");
            (row, cells.columns.clone())
        })
        .collect()
}

fn places(snapshot: &TerminalSnapshot, found: &HintTargets) -> Vec<Vec<(usize, Range<usize>)>> {
    found.targets.iter().map(|t| place(snapshot, t)).collect()
}

fn still_shown(found: &HintTargets, snapshot: &TerminalSnapshot) -> Vec<HintPresence> {
    presences(&found.targets, snapshot)
}

/// What `call` found, and the work it took.
fn measured<T>(call: impl FnOnce() -> T) -> (T, HintWork) {
    HINT_WORK.take();
    let result = call();
    (result, HINT_WORK.take())
}

/// The text of the cells of a target, read from the snapshot without the code
/// under test.
fn text_of_cells(snapshot: &TerminalSnapshot, target: &HintTarget) -> String {
    let window_top = snapshot.total_rows - snapshot.scroll_offset - snapshot.row_offsets.len();
    let mut text = String::new();
    for cells in &target.cells {
        let row = snapshot.retained_index_of(cells.row).unwrap() - window_top;
        let mut column = 0;
        let mut at = snapshot.row_offsets[row];
        while at < snapshot.visible_chars.len() && snapshot.visible_chars[at] != TChar::NewLine {
            if cells.columns.contains(&column) {
                write!(
                    text,
                    "{}",
                    snapshot.visible_chars[at].display_with(&snapshot.clusters)
                )
                .unwrap();
            }
            column += usize::from(snapshot.visible_widths[at]);
            at += 1;
        }
    }
    text
}

// ── What is found ───────────────────────────────────────────────────────

#[test]
fn links_and_detected_text_of_a_mixed_screen_are_found_from_the_top_down() {
    let output = format!(
        "pid 12345 at 10.0.0.1\r\n{} or https://example.com/a\r\n{} abc1234 fe80::1",
        link("https://docs.example", "the docs"),
        "中中",
    );
    let snap = screen(40, 5, &output);
    let found = find_hints(&snap);
    assert_eq!(
        shown(&found),
        [
            "12345",
            "10.0.0.1",
            "the docs",
            "https://example.com/a",
            "abc1234",
            "fe80::1"
        ]
    );
    assert_eq!(
        kinds(&found),
        [
            HintTargetKind::Detected(Number),
            HintTargetKind::Detected(Ipv4),
            HintTargetKind::Link,
            HintTargetKind::Link,
            HintTargetKind::Detected(HintKind::Hash),
            HintTargetKind::Detected(Ipv6),
        ]
    );
    assert_eq!(found.search, Complete);
    assert_eq!(found.targets[0].content, HintContent::Text("12345".into()));
    let HintContent::Address(address) = &found.targets[2].content else {
        panic!("a link gives its address");
    };
    assert_eq!(address.url, "https://docs.example");
    for target in &found.targets {
        assert_eq!(text_of_cells(&snap, target), target.shown);
    }
    assert_eq!(still_shown(&found, &snap), [Shown; 6]);
}

#[test]
fn a_screen_without_targets_and_an_empty_snapshot_have_none() {
    let plain = screen(20, 3, "nothing to see here\r\nat all 123");
    let found = find_hints(&plain);
    assert_eq!(found.targets, []);
    assert_eq!(found.search, Complete);

    let empty = find_hints(&TerminalSnapshot::empty());
    assert_eq!(empty.targets, []);
    assert_eq!(empty.search, Complete);
}

#[test]
fn a_target_of_another_screen_is_gone_from_an_empty_snapshot() {
    let found = find_hints(&screen(20, 3, "1234"));
    assert_eq!(still_shown(&found, &TerminalSnapshot::empty()), [Gone]);
}

#[test]
fn links_and_detected_text_of_one_line_come_out_from_the_left() {
    let link = link("https://e.example", "here");
    let snap = screen(40, 3, &format!("{link} 1234 {link}"));
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["here", "1234", "here"]);
}

// ── Where it is ─────────────────────────────────────────────────────────

#[test]
fn a_wide_character_takes_two_columns() {
    let snap = screen(20, 3, "中 1234");
    assert_eq!(snap.visible_widths[0], 2, "setup: a wide glyph");
    assert_eq!(places(&snap, &find_hints(&snap)), [vec![(0, 3..7)]]);
}

#[test]
fn a_cluster_is_one_column_of_many_bytes() {
    let cluster = format!("a{}", "\u{301}".repeat(8));
    let snap = screen(20, 3, &format!("{cluster} 1234"));
    assert!(
        matches!(snap.visible_chars[0], TChar::Cluster(_)),
        "setup: a cluster"
    );
    let found = find_hints(&snap);
    assert_eq!(places(&snap, &found), [vec![(0, 2..6)]]);
    assert_eq!(still_shown(&found, &snap), [Shown]);
}

#[test]
fn a_target_inside_a_block_is_on_the_blocks_cell() {
    let snap = screen(20, 3, &block("w=7", "x 1234 y"));
    assert_eq!(snap.multicells().len(), 1, "setup: a block");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["1234"]);
    assert_eq!(places(&snap, &found), [vec![(0, 0..7)]]);
    assert_eq!(text_of_cells(&snap, &found.targets[0]), "x 1234 y");
    assert_eq!(still_shown(&found, &snap), [Shown]);
    assert_eq!(found.search, Complete);
}

#[test]
fn only_the_first_of_two_matches_in_one_block_is_kept() {
    let snap = screen(20, 3, &block("w=7", "1111 2222"));
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["1111"]);
    assert_eq!(found.search, Incomplete);
}

#[test]
fn a_match_that_shares_one_of_its_cells_is_left_out() {
    // The block ends one number and starts another, which runs on into the
    // cells after it.
    let snap = screen(20, 3, &format!("12{}78", block("w=5", "34 56")));
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["1234"]);
    assert_eq!(found.search, Incomplete);
}

#[test]
fn a_tall_blocks_lower_rows_are_blank() {
    let snap = screen(20, 4, &format!("{} 5678", block("s=2:w=4", "1234")));
    assert!(
        snap.multicells().iter().any(|span| span.dy == 1),
        "setup: a block over two rows"
    );
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["1234", "5678"]);
    assert_eq!(places(&snap, &found), [vec![(0, 0..8)], vec![(0, 9..13)]]);
}

#[test]
fn a_target_runs_over_a_wrap() {
    let snap = screen(10, 3, "abcdef 12345678");
    assert_eq!(snap.row_joins[1], RowJoin::ContinueLogicalLine, "setup");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["12345678"]);
    assert_eq!(places(&snap, &found), [vec![(0, 7..10), (1, 0..5)]]);
    assert_eq!(still_shown(&found, &snap), [Shown]);
}

#[test]
fn an_erased_tail_before_a_wrap_separates_the_rows() {
    // The second row continues the first, whose last six cells were then
    // erased.
    let snap = screen(10, 3, "12345678904321\x1b[1;5H\x1b[K");
    assert_eq!(snap.row_joins[1], RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(snap.row_offsets[1], 5, "setup: four cells and a separator");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["1234", "4321"]);
}

#[test]
fn a_wide_glyph_that_moved_to_the_next_row_leaves_nothing_between() {
    let snap = screen(10, 3, &link("https://e.example", "123456789中"));
    assert_eq!(snap.row_joins[1], RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(snap.row_offsets[1], 10, "setup: nine cells and a separator");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["123456789中"]);
    assert_eq!(places(&snap, &found), [vec![(0, 0..9), (1, 0..2)]]);
}

#[test]
fn a_block_that_moved_to_the_next_row_leaves_nothing_between() {
    let snap = screen(10, 3, &format!("ab 777777{}", block("w=4", "88")));
    assert_eq!(snap.row_joins[1], RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(snap.multicells()[0].col, 0, "setup: the block moved");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["77777788"]);
    assert_eq!(places(&snap, &found), [vec![(0, 3..9), (1, 0..4)]]);
}

#[test]
fn a_double_width_row_wraps_at_half_the_width() {
    let snap = screen(20, 3, "\x1b#6123456789012");
    assert!(snap.visible_line_widths[0].is_double_width(), "setup");
    assert_eq!(snap.row_joins[1], RowJoin::ContinueLogicalLine, "setup");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["123456789012"]);
    assert_eq!(places(&snap, &found), [vec![(0, 0..10), (1, 0..2)]]);
}

#[test]
fn rows_are_numbered_from_the_top_of_a_scrolled_back_window() {
    let mut emu = emulator(20, 3, "1000\r\n2000\r\n3000\r\n4000\r\n5000\r\n6000");
    emu.set_requested_scroll_offset(2);
    let snap = emu.build_snapshot();
    assert_eq!(snap.scroll_offset, 2, "setup: scrolled back");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["2000", "3000", "4000"]);
    assert_eq!(
        places(&snap, &found),
        [vec![(1, 0..4)], vec![(2, 0..4)], vec![(3, 0..4)]]
    );
}

#[test]
fn extra_fold_rows_are_part_of_the_window() {
    let mut emu = emulator(20, 3, "1000\r\n2000\r\n3000\r\n4000\r\n5000");
    emu.set_requested_scroll_window(0, 2);
    let snap = emu.build_snapshot();
    assert_eq!(snap.window_extra_rows, 2, "setup");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["1000", "2000", "3000", "4000", "5000"]);
    assert_eq!(place(&snap, &found.targets[0]), [(0, 0..4)]);
    assert_eq!(place(&snap, &found.targets[4]), [(4, 0..4)]);
    assert_eq!(still_shown(&found, &snap), [Shown; 5]);
}

#[test]
fn a_buffer_with_fewer_rows_than_the_window_is_numbered_from_its_first() {
    let snap = screen(20, 10, "1234");
    assert!(snap.total_rows < snap.term_height, "setup: a short buffer");
    let found = find_hints(&snap);
    assert_eq!(places(&snap, &found), [vec![(0, 0..4)]]);
    assert_eq!(found.targets[0].cells[0].row, snap.row_base);
}

#[test]
fn the_alternate_screen_has_its_own_rows() {
    let mut emu = emulator(20, 3, "1111");
    let primary = find_hints(&emu.build_snapshot());
    emu.handle_incoming_data(b"\x1b[?1049h\x1b[H2222");
    let snap = emu.build_snapshot();
    assert_eq!(snap.active_screen, BufferType::Alternate, "setup");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["2222"]);
    assert!(found.targets[0].cells[0].row >= RowNumber::ALTERNATE_BASE);
    assert_eq!(still_shown(&found, &snap), [Shown]);
    assert_eq!(still_shown(&primary, &snap), [Gone]);
}

// ── Links ───────────────────────────────────────────────────────────────

#[test]
fn a_link_is_one_target_whatever_its_colours() {
    // Sent again for the second half, so the two halves are separate runs
    // with separate copies of the address.
    let address = "https://e.example";
    let output = format!(
        "{}\x1b[31m{}\x1b[0m",
        link(address, "ab"),
        link(address, "cd")
    );
    let snap = screen(20, 3, &output);
    let urls: Vec<_> = snap
        .visible_tags
        .iter()
        .filter_map(|tag| tag.url.as_ref())
        .collect();
    assert_eq!(urls.len(), 2, "setup: two runs");
    assert!(!Arc::ptr_eq(urls[0], urls[1]), "setup: two copies");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["abcd"]);
    assert_eq!(places(&snap, &found), [vec![(0, 0..4)]]);
    assert_eq!(still_shown(&found, &snap), [Shown]);
}

#[test]
fn neighbouring_links_with_different_addresses_are_two_targets() {
    let output = format!(
        "{}{}",
        link("https://a.example", "ab"),
        link("https://b.example", "cd")
    );
    let snap = screen(20, 3, &output);
    assert_eq!(shown(&find_hints(&snap)), ["ab", "cd"]);
}

#[test]
fn a_match_that_shares_a_cell_with_a_link_is_part_of_the_link() {
    let output = format!(
        "{} 56{}",
        link("https://e.example", "a 1234 b"),
        link("https://f.example", "78")
    );
    let snap = screen(30, 3, &output);
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["a 1234 b", "78"]);
    // Nothing is lost by it, so the search is still complete.
    assert_eq!(found.search, Complete);
}

// ── The edges of the window ─────────────────────────────────────────────

/// A window of ten columns whose first row continues a line above it and reads
/// `rest`.
fn below_a_cut(rest: &str) -> TerminalSnapshot {
    let snap = screen(10, 2, &format!("aaaaaaaaaa{rest}\r\nz"));
    assert_eq!(snap.row_joins[0], RowJoin::ContinueLogicalLine, "setup");
    snap
}

/// A window of ten columns whose last row reads `row` and continues below it
/// with `more`.
fn above_a_cut(row: &str, more: &str) -> TerminalSnapshot {
    assert_eq!(row.len(), 10, "setup: a full row");
    let mut emu = emulator(10, 2, &format!("z\r\n{row}{more}"));
    emu.set_requested_scroll_offset(1);
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.join_below_window,
        RowJoin::ContinueLogicalLine,
        "setup"
    );
    snap
}

#[test]
fn a_target_with_no_blank_between_it_and_the_top_is_left_out() {
    // The dot is trimmed from the match, which therefore does not touch the
    // edge, but `aaa.1234` is what is really there.
    let found = find_hints(&below_a_cut(".1234 5678"));
    assert_eq!(shown(&found), ["5678"]);
    assert_eq!(found.search, Complete);

    assert_eq!(shown(&find_hints(&below_a_cut(" 1234"))), ["1234"]);
    assert_eq!(shown(&find_hints(&below_a_cut("1234"))), [""; 0]);
}

#[test]
fn a_target_with_no_blank_between_it_and_the_bottom_is_left_out() {
    let found = find_hints(&above_a_cut(" fe80::1::", "2"));
    assert_eq!(shown(&found), [""; 0]);
    let found = find_hints(&above_a_cut("x fe80::1:", "2"));
    assert_eq!(shown(&found), [""; 0]);
    assert_eq!(found.search, Complete);

    let found = find_hints(&above_a_cut("1111 2222.", "3"));
    assert_eq!(shown(&found), ["1111"]);
    assert_eq!(shown(&find_hints(&above_a_cut("abcde 1234", "5"))), [""; 0]);
    assert_eq!(
        shown(&find_hints(&above_a_cut("abcd 1234 ", "5"))),
        ["1234"]
    );
}

#[test]
fn a_links_text_is_compared_with_its_address_exactly() {
    // Ten columns of text, cut off below. It is the address, or one byte short
    // of it.
    for (address, kept) in [("http://a.b", 0), ("http://a.b/", 1)] {
        let output = format!("{}cd", link(address, "http://a.b"));
        let mut emu = emulator(10, 2, &format!("z\r\n{output}"));
        emu.set_requested_scroll_offset(1);
        let snap = emu.build_snapshot();
        assert_eq!(
            snap.join_below_window,
            RowJoin::ContinueLogicalLine,
            "setup"
        );
        assert_eq!(find_hints(&snap).targets.len(), kept, "{address}");
    }
}

#[test]
fn a_link_is_cut_off_only_when_its_text_is_its_address() {
    // A detected URL has its text as its address, and only part of it is in
    // the window.
    let found = find_hints(&above_a_cut("http://a.b", "cd"));
    assert_eq!(shown(&found), [""; 0]);

    let output = format!("{}more", link("https://e.example", "abcdefghij"));
    let mut emu = emulator(10, 2, &format!("z\r\n{output}"));
    emu.set_requested_scroll_offset(1);
    let snap = emu.build_snapshot();
    assert_eq!(
        snap.join_below_window,
        RowJoin::ContinueLogicalLine,
        "setup"
    );
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["abcdefghij"]);
    assert_eq!(kinds(&found), [HintTargetKind::Link]);

    let text = link("https://e.example", "abcdefghij");
    let snap = screen(10, 2, &format!("aaaaaaaaaa{text}\r\nz"));
    assert_eq!(snap.row_joins[0], RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(shown(&find_hints(&snap)), ["abcdefghij"]);
}

#[test]
fn a_blank_left_by_an_erased_tail_is_a_blank_between_a_target_and_the_edge() {
    // A line of three rows, the first with its tail erased, in a window that
    // holds two of them.
    let mut emu = emulator(10, 2, "12345678904321\x1b[1;5H\x1b[K\x1b[2;5H5678901");
    emu.set_requested_scroll_offset(1);
    let snap = emu.build_snapshot();
    assert_eq!(snap.row_offsets[1], 5, "setup: four cells and a separator");
    assert_eq!(
        snap.join_below_window,
        RowJoin::ContinueLogicalLine,
        "setup"
    );
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["1234"]);
}

#[test]
fn only_the_line_at_an_edge_is_cut_off_by_it() {
    let below = screen(10, 3, "aaaaaaaaaabbbb\r\n1234\r\nz");
    assert_eq!(below.row_joins[0], RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(shown(&find_hints(&below)), ["1234"]);

    let mut emu = emulator(10, 2, "z\r\n1234\r\nabcdefghijklm");
    emu.set_requested_scroll_offset(1);
    let above = emu.build_snapshot();
    assert_eq!(
        above.join_below_window,
        RowJoin::ContinueLogicalLine,
        "setup"
    );
    assert_eq!(shown(&find_hints(&above)), ["1234"]);
}

#[test]
fn a_blank_left_by_an_erased_tail_ends_a_link() {
    let output = format!(
        "{}\x1b[1;5H\x1b[K",
        link("https://e.example", "12345678904321")
    );
    let snap = screen(10, 3, &output);
    assert_eq!(snap.row_joins[1], RowJoin::ContinueLogicalLine, "setup");
    assert_eq!(snap.row_offsets[1], 5, "setup: four cells and a separator");
    assert_eq!(shown(&find_hints(&snap)), ["1234", "4321"]);
}

// ── Limits ──────────────────────────────────────────────────────────────

/// `1234 ` followed by letters, `bytes` in all.
fn line_of(bytes: usize) -> String {
    format!("1234 {}", "x".repeat(bytes - 5))
}

#[test]
fn a_row_over_the_row_limit_has_no_targets() {
    let at = screen(10_000, 3, &line_of(MAX_ROW_SCAN_BYTES));
    assert_eq!(at.row_offsets.len(), 1, "setup: one row");
    let found = find_hints(&at);
    assert_eq!(shown(&found), ["1234"]);
    assert_eq!(found.search, Complete);

    let over = screen(10_000, 3, &line_of(MAX_ROW_SCAN_BYTES + 1));
    let found = find_hints(&over);
    assert_eq!(shown(&found), [""; 0]);
    assert_eq!(found.search, Incomplete);
}

#[test]
fn a_line_over_the_line_limit_has_no_targets_and_the_search_goes_on() {
    let at = screen(8192, 12, &line_of(MAX_WRAPPED_LINE_SCAN_BYTES));
    assert_eq!(at.row_joins[7], RowJoin::ContinueLogicalLine, "setup");
    let found = find_hints(&at);
    assert_eq!(shown(&found), ["1234"]);
    assert_eq!(found.search, Complete);

    let output = format!("7777\r\n{}", line_of(MAX_WRAPPED_LINE_SCAN_BYTES + 1));
    let over = screen(8192, 12, &output);
    assert_eq!(over.row_joins[9], RowJoin::ContinueLogicalLine, "setup");
    let found = find_hints(&over);
    assert_eq!(shown(&found), ["7777"]);
    assert_eq!(found.search, Incomplete);
}

/// `above`, then three lines at the line limit and one of `last` bytes.
fn window_of(above: &str, last: usize) -> TerminalSnapshot {
    let big = line_of(MAX_WRAPPED_LINE_SCAN_BYTES);
    let output = format!("{above}{big}\r\n{big}\r\n{big}\r\n{}", line_of(last));
    let snap = screen(8192, 40, &output);
    assert_eq!(snap.scroll_offset, 0);
    assert_eq!(snap.max_scroll_offset, 0, "setup: all of it is shown");
    snap
}

#[test]
fn a_window_over_the_window_limit_is_searched_from_the_bottom() {
    let found = find_hints(&window_of("", MAX_WRAPPED_LINE_SCAN_BYTES));
    assert_eq!(found.targets.len(), 4);
    assert_eq!(found.search, Complete);

    // Exactly at the limit, with the top line in it.
    let last = MAX_WRAPPED_LINE_SCAN_BYTES - 4;
    let found = find_hints(&window_of("7777\r\n", last));
    assert_eq!(shown(&found), ["7777", "1234", "1234", "1234", "1234"]);
    assert_eq!(found.search, Complete);

    // One byte over it.
    let found = find_hints(&window_of("7777x\r\n", last));
    assert_eq!(shown(&found), ["1234"; 4]);
    assert_eq!(found.search, Incomplete);
}

#[test]
fn the_first_line_that_does_not_fit_ends_the_search() {
    // A hundred bytes are left when a line of 101 is met. The line above it
    // would fit, and is not searched.
    let above = format!("7777\r\n{}\r\n", line_of(101));
    let found = find_hints(&window_of(&above, MAX_WRAPPED_LINE_SCAN_BYTES - 100));
    assert_eq!(shown(&found), ["1234"; 4]);
    assert_eq!(found.search, Incomplete);
}

/// `count` numbers, forty to a row, the first row holding what is left over.
fn numbers(count: usize) -> TerminalSnapshot {
    let mut output = String::new();
    let mut in_row = count % 40;
    for number in 0..count {
        write!(output, "{} ", 1000 + number).unwrap();
        in_row = if in_row == 0 { 39 } else { in_row - 1 };
        if in_row == 0 && number + 1 < count {
            output.push_str("\r\n");
        }
    }
    let snap = screen(200, 120, &output);
    assert_eq!(snap.max_scroll_offset, 0, "setup: all of it is shown");
    snap
}

#[test]
fn the_targets_nearest_the_bottom_are_kept() {
    let found = find_hints(&numbers(MAX_HINT_TARGETS));
    assert_eq!(found.targets.len(), MAX_HINT_TARGETS);
    assert_eq!(found.targets[0].shown, "1000");
    assert_eq!(found.search, Complete);

    let snap = numbers(MAX_HINT_TARGETS + 1);
    assert_eq!(snap.row_offsets[1], 86, "setup: seventeen numbers on top");
    let found = find_hints(&snap);
    assert_eq!(found.targets.len(), MAX_HINT_TARGETS);
    // The one left out is the first of the top row.
    assert_eq!(found.targets[0].shown, "1001");
    assert_eq!(place(&snap, &found.targets[0]), [(0, 5..9)]);
    assert_eq!(found.targets.last().unwrap().shown, "5096");
    assert_eq!(found.search, Incomplete);
}

#[test]
fn links_count_toward_the_limit_on_targets() {
    let mut output = String::new();
    for row in 0..42 {
        for column in 0..100 {
            let address = if column % 2 == 0 { "a:b" } else { "a:c" };
            output.push_str(&link(address, "x"));
        }
        if row < 41 {
            output.push_str("\r\n");
        }
    }
    let found = find_hints(&screen(100, 50, &output));
    assert_eq!(found.targets.len(), MAX_HINT_TARGETS);
    assert_eq!(found.search, Incomplete);
}

#[test]
fn a_link_over_blanks_is_no_target() {
    let block = block("s=2:w=4", "word");
    let snap = screen(20, 4, &link("https://e.example", &block));
    assert!(
        snap.multicells().iter().any(|span| span.dy == 1),
        "setup: a block over two rows"
    );
    assert_eq!(snap.url_tag_indices.len(), 2, "setup: both rows linked");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["word"]);
    assert_eq!(found.search, Complete);

    let snap = screen(20, 3, &link("https://e.example", "   "));
    assert!(!snap.url_tag_indices.is_empty(), "setup: linked");
    let found = find_hints(&snap);
    assert_eq!(found.targets, []);
    assert_eq!(found.search, Complete);
}

// ── Blanks at the ends of a link ────────────────────────────────────────

#[test]
fn a_link_padded_with_blanks_is_a_target_on_its_text_alone() {
    let snap = screen(20, 3, &link("https://e.example", "  docs  "));
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["docs"]);
    assert_eq!(places(&snap, &found), [vec![(0, 2..6)]]);
    let HintContent::Address(address) = &found.targets[0].content else {
        panic!("a link gives its address");
    };
    assert_eq!(address.url, "https://e.example");
    assert_eq!(found.search, Complete);
    assert_eq!(still_shown(&found, &snap), [Shown]);
}

#[test]
fn blanks_inside_a_link_stay() {
    let snap = screen(30, 3, &link("https://e.example", " the   docs "));
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["the   docs"]);
    assert_eq!(places(&snap, &found), [vec![(0, 1..11)]]);
    assert_eq!(still_shown(&found, &snap), [Shown]);
}

#[test]
fn the_blank_lower_rows_of_wrapped_scaled_text_are_no_part_of_a_link() {
    // Two blocks fit on a row of eight columns, three rows tall, and the third
    // moves to the next row of blocks.
    let snap = screen(8, 6, &link("https://e.example", &block("s=3", "abc")));
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["ab", "c"]);
    assert_eq!(places(&snap, &found), [vec![(0, 0..6)], vec![(3, 0..3)]]);
    assert_eq!(still_shown(&found, &snap), [Shown; 2]);
}

#[test]
fn a_wrapped_link_keeps_the_blanks_inside_it_at_the_end_of_a_row() {
    let snap = screen(10, 3, &link("https://e.example", "docs      more  "));
    assert_eq!(snap.row_joins[1], RowJoin::ContinueLogicalLine, "setup");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["docs      more"]);
    assert_eq!(places(&snap, &found), [vec![(0, 0..10), (1, 0..4)]]);
    assert_eq!(still_shown(&found, &snap), [Shown]);
}

#[test]
fn a_wrapped_link_that_ends_in_blanks_is_on_the_row_of_its_text() {
    let snap = screen(10, 3, &link("https://e.example", "abc docs      "));
    assert_eq!(snap.row_joins[1], RowJoin::ContinueLogicalLine, "setup");
    let found = find_hints(&snap);
    assert_eq!(shown(&found), ["abc docs"]);
    assert_eq!(places(&snap, &found), [vec![(0, 0..8)]]);
    assert_eq!(still_shown(&found, &snap), [Shown]);
}

/// Whether the text is the address is judged with the blanks: padded, it is
/// not, so the link is kept at an edge as before.
#[test]
fn a_padded_address_that_reaches_the_edge_is_still_kept() {
    let address = "http://a.b/pppp";
    let output = format!("{}\r\nx\r\ny", link(address, &format!("     {address}")));
    let snap = screen(10, 3, &output);
    assert_eq!(
        snap.row_joins[0],
        RowJoin::ContinueLogicalLine,
        "setup: cut"
    );
    assert_eq!(shown(&find_hints(&snap)), [&address[5..]]);
}

// ── The work of comparing addresses ─────────────────────────────────────

/// The bytes of one long address and its id, as many as go into the limit
/// exactly 1,024 times.
const COPY: usize = MAX_HINT_ADDRESS_BYTES / 1024;

/// `cells` cells of one link, the address sent again for each.
fn resent(cells: usize) -> String {
    let id = "i".repeat(100);
    let address = format!("http://e/{}", "a".repeat(COPY - id.len() - 9));
    let mut out = String::new();
    for cell in 0..cells {
        let colour = 31 + cell % 2;
        write!(out, "\x1b[{colour}m\x1b]8;id={id};{address}\x1b\\x").unwrap();
    }
    out.push_str("\x1b]8;;\x1b\\\x1b[0m");
    out
}

/// The same cells of the same link, the address sent once.
fn sent_once(cells: usize) -> String {
    let id = "i".repeat(100);
    let address = format!("http://e/{}", "a".repeat(COPY - id.len() - 9));
    format!(
        "\x1b]8;id={id};{address}\x1b\\{}\x1b]8;;\x1b\\",
        "x".repeat(cells)
    )
}

#[test]
fn equal_copies_of_an_address_are_read_up_to_the_limit() {
    // 1,025 cells are 1,024 comparisons.
    let output = format!("5678\r\n{}\r\n1234", resent(1025));
    let snap = screen(2000, 4, &output);
    let (found, work) = measured(|| find_hints(&snap));
    assert_eq!(work.address_bytes_read, MAX_HINT_ADDRESS_BYTES);
    assert_eq!(found.targets.len(), 3);
    assert_eq!(found.search, Complete);
}

#[test]
fn one_comparison_over_the_address_limit_ends_the_search() {
    let output = format!("5678\r\n{}\r\n1234", resent(1100));
    let snap = screen(2000, 4, &output);
    let (found, work) = measured(|| find_hints(&snap));
    // The one that passed the limit, and no more.
    assert_eq!(work.address_bytes_read, MAX_HINT_ADDRESS_BYTES + COPY);
    assert_eq!(shown(&found), ["1234"]);
    assert_eq!(found.search, Incomplete);

    let found = find_hints(&screen(2000, 3, &resent(1026)));
    assert_eq!(found.targets, []);
    assert_eq!(found.search, Incomplete);
}

#[test]
fn the_address_limit_covers_all_lines_of_a_call() {
    let output = format!("{}\r\n{}", resent(513), resent(513));
    let found = find_hints(&screen(2000, 3, &output));
    assert_eq!(found.targets.len(), 2);
    assert_eq!(found.search, Complete);

    let output = format!("{}\r\n{}", resent(514), resent(513));
    let found = find_hints(&screen(2000, 3, &output));
    assert_eq!(found.targets.len(), 1);
    assert_eq!(found.search, Incomplete);
}

#[test]
fn cells_that_share_a_copy_of_an_address_cost_nothing() {
    let snap = screen(2000, 3, &sent_once(1500));
    let (found, work) = measured(|| find_hints(&snap));
    assert_eq!(work.address_bytes_read, 0);
    assert_eq!(found.targets.len(), 1);
    assert_eq!(found.search, Complete);
    let (there, work) = measured(|| still_shown(&found, &snap));
    assert_eq!(work.address_bytes_read, 0);
    assert_eq!(there, [Shown]);
}

/// The answers for the targets of `before` once every cell of its links has
/// been sent again, and the address bytes it took.
fn after_resending(before: &str, after: &str) -> (Vec<HintPresence>, usize) {
    let mut emu = emulator(2000, 4, before);
    let found = find_hints(&emu.build_snapshot());
    assert!(!found.targets.is_empty(), "setup: something to follow");
    emu.handle_incoming_data(after.as_bytes());
    let snap = emu.build_snapshot();
    let (there, work) = measured(|| still_shown(&found, &snap));
    (there, work.address_bytes_read)
}

#[test]
fn a_target_is_shown_up_to_the_address_limit() {
    let (there, read) = after_resending(&sent_once(1024), &format!("\r{}", resent(1024)));
    assert_eq!(there, [Shown]);
    assert_eq!(read, MAX_HINT_ADDRESS_BYTES);

    let (there, read) = after_resending(&sent_once(1025), &format!("\r{}", resent(1025)));
    assert_eq!(there, [Gone]);
    assert_eq!(read, MAX_HINT_ADDRESS_BYTES + COPY);
}

#[test]
fn the_targets_of_one_call_share_the_address_limit() {
    let before = format!(
        "{}\r\n{}\r\n{}\r\n1234",
        sent_once(600),
        sent_once(600),
        sent_once(600)
    );
    let after = format!(
        "\x1b[H{}\r\n{}\r\n{}",
        resent(600),
        resent(600),
        resent(600)
    );
    let (there, read) = after_resending(&before, &after);
    // The second runs out, so the third is not read at all, and the number
    // needs no address.
    assert_eq!(there, [Shown, Gone, Gone, Shown]);
    assert_eq!(read, MAX_HINT_ADDRESS_BYTES + COPY);
}

#[test]
fn addresses_that_differ_cost_nothing() {
    let links: String = ["a:b", "a:c", "a:b"]
        .iter()
        .map(|address| link(address, "x"))
        .collect();
    let snap = screen(20, 3, &links);
    let (found, work) = measured(|| find_hints(&snap));
    assert_eq!(found.targets.len(), 3, "setup: three links side by side");
    assert_eq!(work.address_bytes_read, 0);

    let (there, read) = after_resending(&link("a:b", "x"), &format!("\r{}", link("a:c", "x")));
    assert_eq!(there, [Gone]);
    assert_eq!(read, 0);
}

#[test]
fn a_target_whose_cells_grew_is_not_read_to_the_end() {
    let mut emu = emulator(20, 3, "1234");
    let found = find_hints(&emu.build_snapshot());
    let (there, work) = measured(|| still_shown(&found, &emu.build_snapshot()));
    assert_eq!(there, [Shown]);
    assert_eq!(work.cell_bytes_read, 4);

    let big = block("w=1", &"a".repeat(4096));
    emu.handle_incoming_data(format!("\r{big}{big}{big}{big}").as_bytes());
    let snap = emu.build_snapshot();
    assert_eq!(snap.multicells().len(), 4, "setup: a block in every cell");
    let (there, work) = measured(|| still_shown(&found, &snap));
    assert_eq!(there, [Gone]);
    assert_eq!(work.cell_bytes_read, 0);
}

#[test]
fn only_the_targets_that_can_be_kept_are_built() {
    // One wrapped line of 5,000 links, above a line of ten.
    let links = |count: usize| -> String {
        (0..count)
            .map(|at| link(if at % 2 == 0 { "a:b" } else { "a:c" }, "x"))
            .collect()
    };
    let snap = screen(200, 30, &links(5000));
    let (found, work) = measured(|| find_hints(&snap));
    assert_eq!(work.targets_built, MAX_HINT_TARGETS + 1);
    assert_eq!(found.targets.len(), MAX_HINT_TARGETS);
    assert_eq!(place(&snap, &found.targets[0]), [(4, 104..105)]);
    assert_eq!(found.search, Incomplete);

    let snap = screen(200, 30, &format!("{}\r\n{}", links(5000), links(10)));
    let (found, work) = measured(|| find_hints(&snap));
    assert_eq!(work.targets_built, MAX_HINT_TARGETS + 1);
    assert_eq!(found.targets.len(), MAX_HINT_TARGETS);
    assert_eq!(place(&snap, &found.targets[0]), [(4, 114..115)]);
    assert_eq!(found.search, Incomplete);
}

// ── Plain URLs while output arrives ─────────────────────────────────────

/// A plain URL of `length` characters, different for each `tag`.
fn plain_url(length: usize, tag: usize) -> String {
    let start = format!("https://e.example/{tag}/");
    format!("{start}{}", "a".repeat(length - start.len()))
}

/// The answers for the targets of `before` once `more` has arrived.
fn after_output(width: usize, height: usize, before: &str, more: &str) -> Vec<HintPresence> {
    let mut emu = emulator(width, height, before);
    let found = find_hints(&emu.build_snapshot());
    assert!(!found.targets.is_empty(), "setup: something to follow");
    emu.handle_incoming_data(more.as_bytes());
    still_shown(&found, &emu.build_snapshot())
}

#[test]
fn a_long_plain_url_stays_shown_while_output_arrives() {
    // Its length squared is past the limit on address bytes, so comparing the
    // new copy once for each cell would lose it.
    const LENGTH: usize = 3_019;
    const { assert!(LENGTH * LENGTH > MAX_HINT_ADDRESS_BYTES) };
    let url = plain_url(LENGTH, 0);
    for (width, height) in [(4_000, 4), (80, 50)] {
        // Output on the URL's own line, and on another row.
        for more in [" z", "\r\nz"] {
            assert_eq!(
                after_output(width, height, &url, more),
                [Shown],
                "{width} columns, {more:?}"
            );
        }
    }
}

#[test]
fn nine_plain_urls_stay_shown_while_output_arrives_on_another_row() {
    let urls: Vec<String> = (0..9).map(|tag| plain_url(1_019, tag)).collect();
    // Wrapped, so that their lines are searched again with each output.
    let there = after_output(80, 150, &urls.join("\r\n"), "\r\nz");
    assert_eq!(there, [Shown; 9]);
}

#[test]
fn three_plain_urls_of_two_thousand_characters_stay_shown() {
    let urls: Vec<String> = (0..3).map(|tag| plain_url(2_019, tag)).collect();
    let there = after_output(80, 100, &urls.join("\r\n"), "\r\nz");
    assert_eq!(there, [Shown; 3]);
}

#[test]
fn two_copies_of_an_address_that_take_turns_are_read_once() {
    // The same link sent twice, the second time over every other cell.
    let id = "i".repeat(100);
    let address = format!("http://e/{}", "a".repeat(COPY - id.len() - 9));
    let open = format!("\x1b]8;id={id};{address}\x1b\\");
    let mut output = format!(
        "\x1b[31m{open}{}\x1b]8;;\x1b\\\x1b[32m{open}",
        "x".repeat(1_900)
    );
    for column in (1..1_900).step_by(2) {
        write!(output, "\x1b[1;{}Hx", column + 1).unwrap();
    }
    let snap = screen(2_000, 3, &output);
    let (found, work) = measured(|| find_hints(&snap));
    assert_eq!(work.address_bytes_read, COPY);
    assert_eq!(found.targets.len(), 1);
    assert_eq!(found.search, Complete);
    let (there, work) = measured(|| still_shown(&found, &snap));
    // The copy the target holds against the other one.
    assert_eq!(work.address_bytes_read, COPY);
    assert_eq!(there, [Shown]);
}

/// `count` copies of one link, held apart.
fn copies(count: usize) -> Vec<Arc<Url>> {
    (0..count)
        .map(|_| Arc::new(Url::new(Some("i".to_owned()), "http://a.b/".to_owned())))
        .collect()
}

/// The length of the address and id of [`copies`].
const COPY_READ: usize = 12;

#[test]
fn an_equal_pair_is_not_charged_again_straight_after() {
    let held = copies(2);
    let mut budget = AddressBudget::new();
    let (all, work) = measured(|| {
        budget.same_link(&held[0], &held[1])
            && budget.same_link(&held[0], &held[1])
            && budget.same_link(&held[1], &held[0])
    });
    assert!(all);
    assert_eq!(work.address_bytes_read, COPY_READ);
}

#[test]
fn three_copies_in_turn_are_charged_each_time() {
    let held = copies(3);
    let mut budget = AddressBudget::new();
    let turns = [(0, 1), (1, 2), (2, 0), (0, 1)];
    let (all, work) = measured(|| {
        turns
            .iter()
            .all(|&(a, b)| budget.same_link(&held[a], &held[b]))
    });
    assert!(all);
    assert_eq!(work.address_bytes_read, turns.len() * COPY_READ);
}

// ── Following a target ──────────────────────────────────────────────────

#[test]
fn a_target_is_shown_while_its_row_is_in_the_window() {
    let mut emu = emulator(20, 3, "1234\r\nb\r\nc");
    let found = find_hints(&emu.build_snapshot());
    assert_eq!(shown(&found), ["1234"]);

    emu.handle_incoming_data(b"\r\nd");
    let scrolled = emu.build_snapshot();
    assert_eq!(scrolled.total_rows, 4, "setup: one row scrolled off");
    assert_eq!(still_shown(&found, &scrolled), [Gone]);

    emu.set_requested_scroll_offset(1);
    let back = emu.build_snapshot();
    assert_eq!(back.scroll_offset, 1, "setup");
    assert_eq!(still_shown(&found, &back), [Shown]);
}

#[test]
fn a_target_that_moved_up_the_screen_is_still_shown() {
    let mut emu = emulator(20, 3, "a\r\nb\r\n1234");
    let found = find_hints(&emu.build_snapshot());
    emu.handle_incoming_data(b"\r\n1234");
    let snap = emu.build_snapshot();
    assert_eq!(still_shown(&found, &snap), [Shown]);
    assert_eq!(place(&snap, &found.targets[0]), [(2, 0..4)]);
}

#[test]
fn a_target_on_an_evicted_row_is_gone() {
    let (mut emu, _rx) = TerminalEmulator::new_headless(Some(2));
    let _ = emu.set_win_size(20, 3, 8, 16);
    emu.handle_incoming_data(b"1234\r\nb\r\nc");
    let found = find_hints(&emu.build_snapshot());
    emu.handle_incoming_data(b"\r\n1234\r\n1234\r\n1234");
    let snap = emu.build_snapshot();
    assert!(
        found.targets[0].cells[0].row < snap.row_base,
        "setup: evicted"
    );
    assert_eq!(still_shown(&found, &snap), [Gone]);
}

/// The targets of `before`, and whether each is still there once `after` has
/// been written too.
fn followed(before: &str, after: &str) -> Vec<HintPresence> {
    let mut emu = emulator(20, 3, before);
    let found = find_hints(&emu.build_snapshot());
    assert!(!found.targets.is_empty(), "setup: something to follow");
    emu.handle_incoming_data(after.as_bytes());
    still_shown(&found, &emu.build_snapshot())
}

#[test]
fn overwritten_text_is_gone_and_text_beside_it_does_not_matter() {
    assert_eq!(followed("1234 5678", "\x1b[1;1H9"), [Gone, Shown]);
    assert_eq!(followed("1234 5678", "\x1b[1;5Hz"), [Shown, Shown]);
    assert_eq!(followed("1234", "\x1b[1;3H\x1b[K"), [Gone]);
    // The same text a column further on is not the same cells.
    assert_eq!(followed("1234", "\x1b[1;1H 1234"), [Gone]);
    // A wide glyph now starts before the target's cells and covers the first.
    assert_eq!(followed("a 1234", "\x1b[1;2H中"), [Gone]);
    // A mark added to the last cell leaves the old text at the front of it.
    assert_eq!(followed("1234", "\x1b[1;5H\u{301}"), [Gone]);
}

#[test]
fn the_same_text_in_other_columns_is_gone() {
    // A block now starts on the target's cells and ends a column past them.
    let wider = format!("\r{}", block("w=5", "1234"));
    assert_eq!(followed("1234", &wider), [Gone]);
    // A wide glyph covers the first cell, and the same text of the same total
    // width follows it, a column late.
    let late = format!("\x1b[1;2H中{}{}", block("w=2", "12"), block("w=2", "34"));
    assert_eq!(followed("a 1234", &late), [Gone]);
}

#[test]
fn a_change_of_link_under_the_same_text_is_seen() {
    let a = link("https://a.example", "word");
    let b = link("https://b.example", "word");
    assert_eq!(followed(&a, &format!("\r{b}")), [Gone]);
    assert_eq!(followed(&a, "\rword"), [Gone]);
    assert_eq!(followed(&a, &format!("\r\x1b[31m{a}")), [Shown]);
    let number = link("https://a.example", "1234");
    assert_eq!(followed("1234", &format!("\r{number}")), [Gone]);
}

#[test]
fn text_that_moved_within_its_block_is_gone() {
    let before = block("w=7", "x 1234 y");
    let same = format!("\r{}", block("w=7", "z 1234 y"));
    assert_eq!(followed(&before, &same), [Shown]);
    let moved = format!("\r{}", block("w=7", "xx 1234 "));
    assert_eq!(followed(&before, &moved), [Gone]);
    // Still where it was, with less after it.
    let shorter = format!("\r{}", block("w=7", "x 1234 "));
    assert_eq!(followed(&before, &shorter), [Gone]);
}

/// Which of the two widths a column switch gives the history was printed at.
/// The screen is then at the other one.
#[derive(Clone, Copy)]
enum PrintedAt {
    Columns80,
    Columns132,
}

/// A screen scrolled to the top of a history printed at one column count and
/// now shown, not yet wrapped again, at the other.
fn history_at_another_width(printed: PrintedAt, history: &str) -> TerminalEmulator {
    let (there, back) = match printed {
        PrintedAt::Columns80 => ("\x1b[?3l", "\x1b[?3h"),
        PrintedAt::Columns132 => ("\x1b[?3h", "\x1b[?3l"),
    };
    let mut emu = emulator(80, 4, "\x1b[?40h");
    emu.handle_incoming_data(there.as_bytes());
    emu.handle_incoming_data(history.as_bytes());
    emu.handle_incoming_data("\r\n".repeat(4).as_bytes());
    emu.handle_incoming_data(back.as_bytes());
    emu.set_requested_scroll_offset(usize::MAX);
    emu
}

fn found_in_history(printed: PrintedAt, history: &str) -> Vec<String> {
    let snapshot = history_at_another_width(printed, history).build_snapshot();
    shown(&find_hints(&snapshot))
        .into_iter()
        .map(str::to_owned)
        .collect()
}

/// `text` starting at column `column`.
fn at_column(column: usize, text: &str) -> String {
    format!("{}{text}", " ".repeat(column))
}

#[test]
fn a_target_that_the_edge_of_the_screen_cuts_is_not_tagged() {
    // Cut at the edge it reads 10.0.0.12, another address.
    let line = at_column(71, "10.0.0.123");

    let found = found_in_history(PrintedAt::Columns132, &format!("10.0.0.1\r\n{line}"));

    assert_eq!(found, ["10.0.0.1"]);
}

/// The row below continues at column 132, not at the edge of the screen.
#[test]
fn a_cut_row_is_not_joined_to_the_row_that_continues_it() {
    let line = format!("{}{}", at_column(70, "1234567890"), "x".repeat(52));

    let found = found_in_history(PrintedAt::Columns132, &format!("{line}99999 10.0.0.1"));

    assert_eq!(found, ["10.0.0.1"]);
}

#[test]
fn a_target_split_over_rows_narrower_than_the_screen_is_not_tagged() {
    let line = format!("{} 10.0.0.1", at_column(75, "1234567890"));

    let found = found_in_history(PrintedAt::Columns80, &line);

    assert_eq!(found, ["10.0.0.1"]);
}

/// Only what reaches a break is left out.
#[test]
fn targets_clear_of_the_breaks_of_another_width_are_tagged() {
    let line = "10.0.0.1 and 10.0.0.2";

    assert_eq!(
        found_in_history(PrintedAt::Columns132, line),
        ["10.0.0.1", "10.0.0.2"]
    );
    assert_eq!(
        found_in_history(PrintedAt::Columns80, line),
        ["10.0.0.1", "10.0.0.2"]
    );
}

/// The address of a link is whole however much of its text the screen shows.
#[test]
fn a_link_cut_by_the_edge_of_the_screen_keeps_its_whole_address() {
    let address = "http://example.com/a/long/way/down";
    let snapshot =
        history_at_another_width(PrintedAt::Columns132, &at_column(60, address)).build_snapshot();

    let found = find_hints(&snapshot);

    let [target] = &found.targets[..] else {
        panic!("one link: {:?}", shown(&found));
    };
    let HintContent::Address(url) = &target.content else {
        panic!("a link");
    };
    assert_eq!(url.url, address);
}

/// The same for a link whose rows are narrower than the screen.
#[test]
fn a_link_split_over_narrower_rows_keeps_its_whole_address() {
    let address = "http://example.com/a/long/way/down";
    let snapshot =
        history_at_another_width(PrintedAt::Columns80, &at_column(60, address)).build_snapshot();

    let found = find_hints(&snapshot);

    assert_ne!(shown(&found), Vec::<&str>::new());
    for target in &found.targets {
        let HintContent::Address(url) = &target.content else {
            panic!("only the link: {:?}", shown(&found));
        };
        assert_eq!(url.url, address);
    }
}
