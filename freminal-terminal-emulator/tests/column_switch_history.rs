// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Readers of a history that a program's column switch left at another width,
//! driven by the bytes a program sends.

use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::buffer_states::tchar::TChar;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::SelectionShape;
use freminal_terminal_emulator::{HistoryWrap, ReflowSince};

/// Allow column switches (`?40`).
const ALLOW: &[u8] = b"\x1b[?40h";
const WIDE: &[u8] = b"\x1b[?3h";
const NARROW: &[u8] = b"\x1b[?3l";

fn emulator() -> TerminalEmulator {
    let (mut emulator, replies) = TerminalEmulator::new_headless(None);
    drop(replies);
    emulator.handle_resize_event(100, 6, 8, 16);
    emulator.handle_incoming_data(ALLOW);
    emulator
}

/// The text of every retained row, packed ones included.
fn text(emulator: &TerminalEmulator) -> String {
    let buffer = emulator.internal.handler.buffer();
    let (corpus, _) = buffer.search_text_corpus();
    corpus
        .iter()
        .map(|c| String::from_utf8_lossy(c.as_bytes_with(buffer.clusters())).into_owned())
        .collect()
}

/// The row numbers of every command block.
fn block_rows(emulator: &TerminalEmulator) -> Vec<[Option<RowNumber>; 4]> {
    emulator
        .internal
        .handler
        .buffer()
        .command_blocks()
        .iter()
        .map(|block| {
            [
                Some(block.prompt_start_row),
                block.command_start_row,
                block.output_start_row,
                block.end_row,
            ]
        })
        .collect()
}

/// The view at the top of the history: the characters of its first row, and
/// how many characters, line breaks aside, each link covers.
fn top_view(emulator: &mut TerminalEmulator) -> (usize, Vec<(String, usize)>) {
    emulator.set_requested_scroll_offset(usize::MAX);
    let snapshot = emulator.build_snapshot();
    let first_row = snapshot
        .visible_chars
        .iter()
        .position(|c| *c == TChar::NewLine)
        .unwrap_or(snapshot.visible_chars.len());
    let links = snapshot
        .url_tag_indices
        .iter()
        .map(|&index| {
            let tag = &snapshot.visible_tags[index];
            let covered = snapshot.visible_chars[tag.start..tag.end]
                .iter()
                .filter(|c| **c != TChar::NewLine)
                .count();
            let Some(url) = tag.url.as_ref() else {
                panic!("a link tag without a link");
            };
            (url.url.clone(), covered)
        })
        .collect();
    (first_row, links)
}

#[test]
fn a_hyperlink_on_a_wider_history_row_is_cut_with_the_row() {
    let mut emulator = emulator();
    let mut line = b"\x1b]8;;http://example.com/target\x07".to_vec();
    line.extend(vec![b'l'; 95]);
    line.extend_from_slice(b"\x1b]8;;\x07\r\n");
    emulator.handle_incoming_data(&line);
    emulator.handle_incoming_data(&b"filler\r\n".repeat(10));

    emulator.handle_incoming_data(NARROW);
    let (first_row, links) = top_view(&mut emulator);
    assert_eq!(first_row, 80);
    assert_eq!(links, vec![("http://example.com/target".to_owned(), 80)]);

    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
    let (_, links) = top_view(&mut emulator);
    let linked: usize = links.iter().map(|(_, covered)| covered).sum();
    assert_eq!(linked, 95, "the whole link is back");
}

#[test]
fn a_combining_mark_attaches_across_the_seam_to_a_wider_packed_row() {
    for packing in 0..3 {
        let mut emulator = emulator();
        emulator.handle_incoming_data(&b"old\r\n".repeat(10));
        // 100 columns fill a row, which continues onto the next.
        emulator.handle_incoming_data(&[b'x'; 130]);
        emulator.handle_incoming_data(&b"\r\n".repeat(5));
        let buffer = emulator.internal.handler.buffer_mut();
        if packing > 0 {
            let _ = buffer.compact_idle_scrollback(usize::MAX);
        }
        if packing > 1 {
            let _ = buffer.compress_idle_scrollback(usize::MAX);
        }
        // The primary screen returns narrower from the alternate one, and
        // keeps the join with the wider history row above it.
        emulator.handle_incoming_data(b"\x1b[?1049h");
        emulator.handle_incoming_data(NARROW);
        emulator.handle_incoming_data(b"\x1b[?1049l");
        emulator.handle_incoming_data("\x1b[H\u{301}".as_bytes());

        let attached = text(&emulator);
        assert!(
            attached.contains("x\u{301}"),
            "packing {packing}: {attached:?}"
        );
        assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
        let wrapped = text(&emulator);
        assert!(
            wrapped.contains("x\u{301}"),
            "packing {packing}: {wrapped:?}"
        );
    }
}

#[test]
fn a_soft_reset_leaves_the_history_pending() {
    let mut emulator = emulator();
    emulator.handle_incoming_data(&[&[b'a'; 130][..], b"\r\n"].concat().repeat(8));
    emulator.handle_incoming_data(NARROW);
    let before = text(&emulator);

    emulator.handle_incoming_data(b"\x1b[!p");

    assert_eq!(text(&emulator), before);
    assert!(emulator.internal.handler.history_wrap_due());
    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
}

#[test]
fn double_height_history_rows_are_cut_and_wrapped() {
    let mut emulator = emulator();
    for &half in b"34" {
        emulator.handle_incoming_data(b"\x1b#");
        emulator.handle_incoming_data(&[half]);
        emulator.handle_incoming_data(&[&[b'd'; 48][..], b"\r\n"].concat());
    }
    emulator.handle_incoming_data(&b"filler\r\n".repeat(10));

    emulator.handle_incoming_data(NARROW);

    let (first_row, _) = top_view(&mut emulator);
    assert_eq!(first_row, 40, "half the pane's columns");
    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
    let (first_row, _) = top_view(&mut emulator);
    assert!(first_row <= 80);
}

#[test]
fn command_blocks_keep_their_rows_across_a_switch_and_follow_the_wrap() {
    let mut emulator = emulator();
    let output = "o".repeat(95);
    for _ in 0..4 {
        emulator.handle_incoming_data(
            format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07cmd\r\n\x1b]133;C\x07{output}\r\n\x1b]133;D;0\x07"
            )
            .as_bytes(),
        );
    }
    emulator.handle_incoming_data(&b"\r\n".repeat(6));
    let blocks = block_rows(&emulator);
    let epoch = emulator.internal.handler.buffer().history_epoch();

    emulator.handle_incoming_data(NARROW);

    assert_eq!(block_rows(&emulator), blocks);
    assert_eq!(emulator.internal.handler.buffer().history_epoch(), epoch);

    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
    let buffer = emulator.internal.handler.buffer();
    assert_eq!(buffer.command_blocks().len(), blocks.len());
    for block in buffer.command_blocks() {
        let start = block.output_start_row.expect("output");
        let end = block.end_row.expect("finished");
        let text = buffer.extract_text(start, 0, end, 79);
        assert!(text.starts_with(&output), "{text:?}");
    }
}

/// The column and size in columns of every placement a scrolled-back view
/// lists, in column order.
fn listed_images(emulator: &mut TerminalEmulator) -> Vec<(i64, u32)> {
    emulator.set_requested_scroll_offset(usize::MAX);
    let snapshot = emulator.build_snapshot();
    let mut listed: Vec<(i64, u32)> = snapshot
        .image_placements()
        .iter()
        .map(|placement| (placement.origin_col, placement.size.cols))
        .collect();
    listed.sort_unstable();
    listed
}

#[test]
fn images_past_the_edge_of_the_history_are_kept_by_a_switch_and_the_wrap() {
    let mut emulator = emulator();
    emulator.handle_incoming_data(&b"old\r\n".repeat(10));
    // 1x1 images: one 90 columns wide, one starting at column 92. Both are 2
    // rows tall and then scrolled into the history.
    emulator.handle_incoming_data(b"\x1b[1;1H\x1b_Ga=T,f=24,s=1,v=1,c=90,r=2,q=2,C=1;AAAA\x1b\\");
    emulator.handle_incoming_data(b"\x1b[1;93H\x1b_Ga=T,f=24,s=1,v=1,c=4,r=2,q=2,C=1;AAAA\x1b\\");
    emulator.handle_incoming_data(b"\x1b[6;1H");
    emulator.handle_incoming_data(&b"\r\n".repeat(8));
    let both = vec![(0, 90), (92, 4)];
    assert_eq!(listed_images(&mut emulator), both, "setup");

    emulator.handle_incoming_data(NARROW);
    // Listed with their columns, for the pane to clip.
    assert_eq!(listed_images(&mut emulator), both);

    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
    assert_eq!(listed_images(&mut emulator), both);

    emulator.handle_incoming_data(WIDE);
    let _ = emulator.wrap_pending_history();
    assert_eq!(listed_images(&mut emulator), both);

    // An erase of the scrollback deletes them.
    emulator.handle_incoming_data(b"\x1b[3J");
    assert_eq!(listed_images(&mut emulator), Vec::new());
}

#[test]
fn reading_the_history_leaves_the_wrap_due_and_renumbers_nothing() {
    let mut emulator = emulator();
    emulator.handle_incoming_data(&[&[b'a'; 130][..], b"\r\n"].concat().repeat(8));
    emulator.handle_incoming_data(NARROW);
    let generation = emulator.internal.handler.reflow_log().latest();
    let last = emulator.internal.handler.buffer().rows().len() - 1;
    let last = RowNumber::new(u64::try_from(last).unwrap_or_default());

    let unchanged = |emulator: &TerminalEmulator, reader: &str| {
        assert!(emulator.internal.handler.history_wrap_due(), "{reader}");
        assert_eq!(
            emulator.internal.handler.reflow_log().latest(),
            generation,
            "{reader}"
        );
    };
    let buffer = emulator.internal.handler.buffer();
    let _ = buffer.search_text_corpus();
    unchanged(&emulator, "search corpus");
    for shape in [SelectionShape::Linear, SelectionShape::Block] {
        let _ = emulator.extract_selection_text(RowNumber::ZERO, 0, last, 79, shape);
        unchanged(&emulator, "copy");
    }
    let _ = emulator.build_snapshot();
    unchanged(&emulator, "live snapshot");
    let _ = top_view(&mut emulator);
    unchanged(&emulator, "scrolled-back snapshot");
    let buffer = emulator.internal.handler.buffer();
    let _ = buffer.resolve_word_around(RowNumber::ZERO, 3);
    let _ = buffer.resolve_line_around(RowNumber::ZERO);
    unchanged(&emulator, "word and line selection");
    // An unscroll moves rows, and records that and nothing else.
    emulator.handle_incoming_data(b"\x1b[+T");
    assert!(emulator.internal.handler.history_wrap_due(), "unscroll");
    match emulator.internal.handler.reflow_log().since(generation) {
        ReflowSince::Stages(stages) => {
            assert!(stages.iter().all(|stage| stage.is_splice_only()));
        }
        ReflowSince::Current => {}
        ReflowSince::Gap => panic!("unscroll lost the log"),
    }
}
