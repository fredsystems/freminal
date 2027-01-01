// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Readers of a history that a program's column switch left at another width,
//! driven by the bytes a program sends.

use freminal_buffer::row::{LineWidth, RowJoin};
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::buffer_states::tchar::TChar;
use freminal_terminal_emulator::interface::TerminalEmulator;
use freminal_terminal_emulator::io::SelectionShape;
use freminal_terminal_emulator::snapshot::WindowRows;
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
        // 100 columns fill a row, whose last holds a `w`, and it continues
        // onto the next.
        emulator.handle_incoming_data(format!("{}w{}", "x".repeat(99), "x".repeat(30)).as_bytes());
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
            attached.contains("w\u{301}"),
            "packing {packing}: {attached:?}"
        );
        assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
        let wrapped = text(&emulator);
        assert!(
            wrapped.contains("w\u{301}"),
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

/// A 16 x 12 pixel sixel: two columns by one row of 8 x 16 cells.
const SIXEL: &str = "\x1bPq\"1;1;16;12#0;2;100;0;0#0!16~-!16~\x1b\\";

/// An iTerm2 inline image of a 2 x 2 PNG, two columns by one row.
fn iterm2_image() -> String {
    use image::ImageEncoder;
    let mut png = Vec::new();
    let written = image::codecs::png::PngEncoder::new(&mut png).write_image(
        &[255; 16],
        2,
        2,
        image::ExtendedColorType::Rgba8,
    );
    assert!(written.is_ok(), "{written:?}");
    format!(
        "\x1b]1337;File=inline=1;width=2;height=1;preserveAspectRatio=0:{}\x07",
        freminal_common::base64::encode(&png)
    )
}

/// A 132 column terminal with `image` at column 101, sixty lines up the
/// history.
fn with_image_far_up_the_history(image: &str) -> TerminalEmulator {
    let mut emulator = emulator();
    emulator.handle_incoming_data(WIDE);
    emulator.handle_incoming_data(b"\x1b[1;101H");
    emulator.handle_incoming_data(image.as_bytes());
    emulator.handle_incoming_data(b"\x1b[6;1H");
    emulator.handle_incoming_data("line\r\n".repeat(60).as_bytes());
    assert_eq!(placement_count(&emulator), 1, "setup");
    emulator
}

fn placement_count(emulator: &TerminalEmulator) -> usize {
    emulator
        .internal
        .handler
        .buffer()
        .placements()
        .iter()
        .count()
}

#[test]
fn an_unscroll_keeps_an_image_on_a_history_row_it_does_not_cut() {
    for image in [SIXEL.to_owned(), iterm2_image()] {
        let mut emulator = with_image_far_up_the_history(&image);
        emulator.handle_incoming_data(NARROW);
        emulator.handle_incoming_data(b"\x1b[+T");
        assert_eq!(placement_count(&emulator), 1, "{image:.8?}");
        emulator.handle_incoming_data(WIDE);
        assert_eq!(placement_count(&emulator), 1, "{image:.8?}");
    }
}

#[test]
fn a_return_to_a_narrower_primary_screen_keeps_images_in_its_history() {
    for image in [SIXEL.to_owned(), iterm2_image()] {
        let mut emulator = with_image_far_up_the_history(&image);
        emulator.handle_incoming_data(b"\x1b[?1049h");
        emulator.handle_incoming_data(NARROW);
        emulator.handle_incoming_data(b"\x1b[?1049l");
        assert_eq!(placement_count(&emulator), 1, "{image:.8?}");
        emulator.handle_incoming_data(WIDE);
        assert_eq!(placement_count(&emulator), 1, "{image:.8?}");
    }
}

#[test]
fn an_unscroll_that_cuts_an_images_row_deletes_it_as_a_resize_does() {
    for image in [SIXEL.to_owned(), iterm2_image()] {
        let mut emulator = with_image_far_up_the_history(&image);
        emulator.handle_incoming_data(NARROW);
        // Enough to bring every history row back onto the screen.
        emulator.handle_incoming_data("\x1b[6+T".repeat(12).as_bytes());
        assert_eq!(placement_count(&emulator), 0, "{image:.8?}");
    }
}

/// The stored width and text of every retained row.
fn stored_rows(emulator: &mut TerminalEmulator) -> Vec<(usize, String)> {
    let snapshot = emulator.build_snapshot();
    let buffer = emulator.internal.handler.buffer();
    let widths: Vec<usize> = buffer
        .rows()
        .iter()
        .map(freminal_buffer::row::Row::max_width)
        .collect();
    (0..snapshot.total_rows)
        .map(|index| {
            let row = snapshot.row_number_at(index);
            let text =
                emulator.extract_selection_text(row, 0, row, usize::MAX, SelectionShape::Linear);
            (widths[index], text)
        })
        .collect()
}

#[test]
fn a_line_split_short_on_the_screen_is_still_wrapped_after_erasing_the_history() {
    let mut emulator = emulator();
    emulator.handle_incoming_data("a".repeat(150).as_bytes());
    // Widens the screen's rows when the primary screen returns, wrapping none.
    emulator.handle_incoming_data(b"\x1b[?1049h");
    emulator.handle_incoming_data(WIDE);
    emulator.handle_incoming_data(b"\x1b[?1049l");
    emulator.handle_incoming_data(b"\x1b[3J");

    assert!(emulator.internal.handler.history_wrap_due());
    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
    let first = &stored_rows(&mut emulator)[0];
    assert_eq!(first.1.len(), 132, "{first:?}");
}

#[test]
fn a_pause_on_the_alternate_screen_wraps_the_parked_primary_screen() {
    let mut emulator = emulator();
    emulator.handle_incoming_data(WIDE);
    for letter in 'A'..='T' {
        let line = format!("{}\r\n", letter.to_string().repeat(120));
        emulator.handle_incoming_data(line.as_bytes());
    }
    emulator.handle_incoming_data(b"\x1b[?1049h");
    emulator.handle_incoming_data(NARROW);
    emulator.handle_incoming_data(b"full screen\x1b[3;7H");
    let before = emulator.build_snapshot();
    let since = before.reflow_latest;

    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);
    assert!(!emulator.internal.handler.history_wrap_due());
    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::NotNeeded);
    let after = emulator.build_snapshot();
    assert_eq!(after.visible_chars, before.visible_chars);
    assert_eq!(after.cursor_pos, before.cursor_pos);
    assert_eq!(after.row_epochs, before.row_epochs);
    assert!(matches!(
        emulator.internal.handler.reflow_log().since(since),
        ReflowSince::Stages(_)
    ));

    emulator.handle_incoming_data(b"\x1b[?1049l");
    // Brings history rows down onto the screen, which cuts any still wide.
    emulator.handle_incoming_data(b"\x1b[6+T");
    let text = text(&emulator);
    // The letters whose rows stayed in the history keep every character.
    for letter in 'A'..='N' {
        assert_eq!(text.matches(letter).count(), 120, "{letter}");
    }
}

#[test]
fn a_copy_to_the_end_of_a_row_is_carried_through_a_later_wrap() {
    use freminal_terminal_emulator::io::END_OF_ROW;

    let mut emulator = emulator();
    emulator.handle_incoming_data("a".repeat(150).as_bytes());
    emulator.handle_incoming_data("\r\n".repeat(20).as_bytes());
    let snapshot = emulator.build_snapshot();
    let (first, second) = (snapshot.row_number_at(0), snapshot.row_number_at(1));
    let reflow = snapshot.reflow_latest;
    emulator.handle_resize_event(60, 6, 8, 16);

    let copy = emulator.extract_selection_text_since(
        reflow,
        first,
        0,
        second,
        END_OF_ROW,
        SelectionShape::Linear,
    );
    assert_eq!(copy, "a".repeat(150));
}

/// A margin scroll leaves a wrapped row with nothing to continue from. Widening
/// that row, on the way back from the alternate screen, adds no blanks to its
/// line.
#[test]
fn widening_a_row_cut_from_its_continuation_adds_no_blanks_to_a_copy() {
    use freminal_terminal_emulator::io::END_OF_ROW;

    let copy = |switch: &[u8], packing: usize, wrap: bool| {
        let mut emulator = emulator();
        emulator.handle_resize_event(20, 6, 8, 16);
        emulator.handle_incoming_data(&[b'A'; 40]);
        emulator.handle_incoming_data(b"\x1b[?69h\x1b[11;20s\x1b[1S\x1b[?69l");
        emulator.handle_incoming_data(b"\x1b[?1049h");
        emulator.handle_incoming_data(switch);
        emulator.handle_incoming_data(b"\x1b[?1049l\x1b[6;1H");
        emulator.handle_incoming_data(&b"\n".repeat(10));
        let buffer = emulator.internal.handler.buffer_mut();
        if packing > 0 {
            let _ = buffer.compact_idle_scrollback(usize::MAX);
        }
        if packing > 1 {
            let _ = buffer.compress_idle_scrollback(usize::MAX);
        }
        if wrap {
            let _ = emulator.wrap_pending_history();
        }
        emulator.set_requested_scroll_offset(usize::MAX);
        let snapshot = emulator.build_snapshot();
        let (first, last) = (snapshot.row_number_at(0), snapshot.row_number_at(5));
        // The wrap joins rows, so the six rows can reach further blank ones.
        emulator
            .extract_selection_text(first, 0, last, END_OF_ROW, SelectionShape::Linear)
            .trim_end_matches('\n')
            .to_owned()
    };
    for packing in 0..3 {
        let untouched = copy(b"", packing, false);
        for wrap in [false, true] {
            assert_eq!(
                copy(NARROW, packing, wrap),
                untouched,
                "packing {packing}, wrapped {wrap}"
            );
        }
    }
}

/// A prompt whose rows were widened, on the way back from the alternate
/// screen, is kept across a reset with its line as it was.
#[test]
fn a_prompt_on_widened_rows_is_kept_across_a_reset_without_blanks() {
    use freminal_terminal_emulator::io::END_OF_ROW;

    for (name, before, prompt) in [
        ("soft wrapped", b"".as_slice(), "c".repeat(50)),
        // A margin scroll leaves the first row nothing to continue from.
        (
            "cut from its continuation",
            b"\x1b[?69h\x1b[31;40s\x1b[1S\x1b[?69l".as_slice(),
            format!("{}{1:10}{2}", "c".repeat(30), "", "c".repeat(10)),
        ),
    ] {
        let mut emulator = emulator();
        emulator.handle_resize_event(40, 6, 8, 16);
        emulator.handle_incoming_data(b"\x1b]133;A\x07\x1b]133;B\x07");
        emulator.handle_incoming_data(&[b'c'; 50]);
        emulator.handle_incoming_data(before);
        emulator.handle_incoming_data(b"\x1b[2;11H\x1b[?1049h\x1b[?3l\x1b[?1049l");
        let line = |emulator: &mut TerminalEmulator| {
            let snapshot = emulator.build_snapshot();
            let (first, last) = (snapshot.row_number_at(0), snapshot.row_number_at(1));
            emulator.extract_selection_text(first, 0, last, END_OF_ROW, SelectionShape::Linear)
        };
        let kept = line(&mut emulator);
        assert!(kept.starts_with(&prompt), "{name}: {kept:?}");

        let restore = emulator.capture_prompt_for_reset();
        assert!(restore.is_some(), "{name}: setup");
        emulator.handle_incoming_data(b"\x1bc");
        if let Some(restore) = restore {
            emulator.restore_prompt_after_reset(restore);
        }

        assert_eq!(emulator.build_snapshot().term_width, 80, "{name}: setup");
        assert_eq!(line(&mut emulator), kept, "{name}");
    }
}

/// The copy of the first `rows` rows of an 80-column screen after `written` at
/// `columns` and `edit`. With `columns` 40 the rows are widened in between, by
/// a return from the alternate screen.
fn copy_after_edit(columns: usize, written: &str, edit: &str, rows: usize) -> String {
    use freminal_terminal_emulator::io::END_OF_ROW;

    let mut emulator = emulator();
    emulator.handle_resize_event(columns, 6, 8, 16);
    emulator.handle_incoming_data(written.as_bytes());
    emulator.handle_incoming_data(b"\x1b[?1049h");
    if columns == 40 {
        emulator.handle_incoming_data(NARROW);
    }
    emulator.handle_incoming_data(b"\x1b[?1049l");
    emulator.handle_incoming_data(edit.as_bytes());
    let snapshot = emulator.build_snapshot();
    assert_eq!(
        snapshot.term_width,
        columns.max(40) * if columns == 40 { 2 } else { 1 }
    );
    let (first, last) = (snapshot.row_number_at(0), snapshot.row_number_at(rows - 1));
    emulator.extract_selection_text(first, 0, last, END_OF_ROW, SelectionShape::Linear)
}

/// A scroll of the columns holding the wrap column moves the wrapped text up a
/// widened row, which still ends where it did.
#[test]
fn a_margin_scroll_on_widened_rows_moves_the_wrap_without_adding_blanks() {
    let written = "c".repeat(100);
    let scroll = "\x1b[?69h\x1b[31;40s\x1b[1S\x1b[?69l";

    let copy = copy_after_edit(40, &written, scroll, 3);

    assert_eq!(
        copy,
        format!("{}{1:10}{2}", "c".repeat(70), "", "c".repeat(20))
    );
}

/// A variation selector widens the cell a widened row wrapped after, which
/// moves to the row below.
#[test]
fn widening_the_cell_a_widened_row_wrapped_after_adds_no_blanks() {
    let written = format!("{}\u{2601}b", "a".repeat(39));
    // A right margin at the old edge leaves the wide cell no room there.
    let selector = "\x1b[?69h\x1b[1;40s\x1b[2;1H\u{FE0F}";

    let copy = copy_after_edit(40, &written, selector, 2);

    // The blanked column is copied as the space it holds, as on a screen
    // that never switched.
    assert_eq!(copy, format!("{} \u{2601}\u{FE0F}", "a".repeat(39)));
}

/// The rows of the view at `offset`, each as its text.
fn view_rows(emulator: &mut TerminalEmulator, offset: usize) -> Vec<String> {
    emulator.set_requested_scroll_offset(offset);
    let snapshot = emulator.build_snapshot();
    snapshot
        .visible_chars
        .split(|c| *c == TChar::NewLine)
        .map(|row| {
            row.iter()
                .map(|c| String::from_utf8_lossy(c.as_bytes_with(&snapshot.clusters)).into_owned())
                .collect()
        })
        .collect()
}

/// Every URL of the view at the top of the history.
fn top_links(emulator: &mut TerminalEmulator) -> Vec<(String, usize)> {
    top_view(emulator).1
}

#[test]
fn a_mixed_width_view_holds_nothing_past_the_screen_edge() {
    for packed in [false, true] {
        let mut emulator = emulator();
        // A wide character, and then a scaled one, across column 80.
        emulator.handle_incoming_data(format!("{}中bb\r\n", "a".repeat(79)).as_bytes());
        emulator.handle_incoming_data(b"\x1b[80G\x1b]66;s=2;Z\x07\r\n\n");
        // A line soft wrapped at 100 columns.
        emulator.handle_incoming_data(format!("{}\r\n", "d".repeat(150)).as_bytes());
        // A double-width line, which shows half the columns.
        emulator.handle_incoming_data(format!("\x1b#6{}\r\n", "e".repeat(48)).as_bytes());
        emulator.handle_incoming_data(&b"f\r\n".repeat(10));
        if packed {
            let buffer = emulator.internal.handler.buffer_mut();
            let _ = buffer.compact_idle_scrollback(usize::MAX);
            let _ = buffer.compress_idle_scrollback(usize::MAX);
        }

        emulator.handle_incoming_data(NARROW);

        let rows = view_rows(&mut emulator, usize::MAX);
        let expected = [
            format!("{} ", "a".repeat(79)),
            " ".repeat(80),
            // The scaled character's lower row.
            " ".repeat(80),
            "d".repeat(80),
            "d".repeat(50),
            "e".repeat(40),
        ];
        assert_eq!(rows[..expected.len()], expected, "packed {packed}");

        let snapshot = emulator.build_snapshot();
        assert_eq!(snapshot.multicells().len(), 0, "the block is cut whole");
        assert_eq!(
            snapshot.visible_line_widths[5],
            LineWidth::DoubleWidth,
            "packed {packed}"
        );
        assert_eq!(
            snapshot.row_joins[3..6],
            [
                RowJoin::NewLogicalLine,
                RowJoin::ContinueLogicalLine,
                RowJoin::NewLogicalLine
            ],
            "packed {packed}"
        );
    }
}

#[test]
fn the_row_below_a_cut_view_still_continues_its_line() {
    let mut emulator = emulator();
    emulator.handle_incoming_data(&b"f\r\n".repeat(5));
    emulator.handle_incoming_data(format!("{}\r\n", "d".repeat(150)).as_bytes());
    emulator.handle_incoming_data(&b"f\r\n".repeat(10));
    emulator.handle_incoming_data(NARROW);

    // The view ends on the first row of the soft wrapped line.
    let max = emulator.internal.handler.buffer().max_scroll_offset();
    let rows = view_rows(&mut emulator, max);
    assert_eq!(rows.last(), Some(&"d".repeat(80)), "setup");

    let snapshot = emulator.build_snapshot();
    assert_eq!(snapshot.join_below_window, RowJoin::ContinueLogicalLine);
}

#[test]
fn a_url_wrapped_on_a_wider_row_is_found_whole_and_cut_with_it() {
    // The URL starts before the new edge, across it, and with its scheme
    // split by the wrap.
    for start in [70_usize, 90, 97] {
        let mut emulator = emulator();
        let url = format!("http://example.com/{}", "u".repeat(41));
        emulator.handle_incoming_data(format!("{}{url}\r\n", " ".repeat(start)).as_bytes());
        emulator.handle_incoming_data(&b"f\r\n".repeat(10));

        emulator.handle_incoming_data(NARROW);

        let shown = 80_usize.saturating_sub(start) + (start + url.len() - 100);
        let links = top_links(&mut emulator);
        assert!(
            links.iter().all(|(link, _)| *link == url),
            "{start}: {links:?}"
        );
        let covered: usize = links.iter().map(|(_, covered)| covered).sum();
        assert_eq!(covered, shown, "{start}: {links:?}");
    }
}

#[test]
fn a_url_wrapped_on_a_widened_row_is_found_whole() {
    // The URL across the wrap, and with its scheme split by it.
    for start in [30_usize, 37] {
        let mut emulator = emulator();
        emulator.handle_resize_event(40, 6, 8, 16);
        let url = format!("http://example.com/{}", "u".repeat(11));
        emulator.handle_incoming_data(format!("{}{url}\r\n", " ".repeat(start)).as_bytes());
        emulator.handle_incoming_data(&b"f\r\n".repeat(10));

        emulator.handle_incoming_data(WIDE);

        let links = top_links(&mut emulator);
        assert!(
            links.iter().all(|(link, _)| *link == url),
            "{start}: {links:?}"
        );
        let covered: usize = links.iter().map(|(_, covered)| covered).sum();
        assert_eq!(covered, url.len(), "{start}: {links:?}");
    }
}

#[test]
fn block_spans_are_the_same_with_and_without_a_flatten_of_the_window() {
    let mut emulator = emulator();
    // Scaled characters inside the new width, across its edge, past it, and
    // on a double-width line.
    for column in [11, 80, 91] {
        let block = format!("\x1b[{column}G\x1b]66;s=2;Z\x07\r\n\n");
        emulator.handle_incoming_data(block.as_bytes());
    }
    emulator.handle_incoming_data(b"\x1b#6\x1b[40G\x1b]66;s=2;Z\x07\r\n\n");
    emulator.handle_incoming_data(&b"f\r\n".repeat(10));
    emulator.handle_incoming_data(NARROW);

    emulator.set_requested_scroll_offset(usize::MAX);
    let flattened = emulator.build_snapshot().multicells().to_vec();
    let columns: Vec<usize> = flattened.iter().map(|span| span.col).collect();
    assert!(columns.iter().all(|col| col + 2 <= 80), "{columns:?}");
    assert_eq!(columns.first(), Some(&10), "{columns:?}");

    // A flatten of another window leaves the spans to be read from the rows.
    emulator.set_requested_scroll_offset(0);
    let _ = emulator.build_snapshot();
    let buffer = emulator.internal.handler.buffer_mut();
    let read = buffer.visible_multicell_spans(usize::MAX, 0);

    assert_eq!(read.to_vec(), flattened);
}

#[test]
fn a_view_already_shown_gets_new_epochs_for_the_rows_a_switch_changes() {
    let mut emulator = emulator();
    emulator.handle_incoming_data(&[&[b'o'; 95][..], b"\r\n"].concat().repeat(20));
    emulator.set_requested_scroll_offset(usize::MAX);
    let before = emulator.build_snapshot();

    emulator.handle_incoming_data(NARROW);
    let narrow = emulator.build_snapshot();
    emulator.handle_incoming_data(WIDE);
    let wide = emulator.build_snapshot();

    assert_eq!(before.visible_chars.len(), 6 * 95 + 5, "setup");
    assert_eq!(narrow.visible_chars.len(), 6 * 80 + 5, "cut");
    assert_eq!(wide.visible_chars.len(), 6 * 95 + 5, "whole again");
    for row in 0..6 {
        assert_ne!(before.row_epochs[row], narrow.row_epochs[row], "row {row}");
        assert_ne!(narrow.row_epochs[row], wide.row_epochs[row], "row {row}");
    }
}

#[test]
fn a_copy_to_a_column_past_either_width_reads_the_row() {
    let copy = |emulator: &mut TerminalEmulator| {
        let oldest = emulator.internal.handler.buffer().row_base();
        emulator.extract_selection_text(oldest, 0, oldest, 120, SelectionShape::Linear)
    };
    // A history row wider than the screen.
    let mut wider = emulator();
    wider.handle_incoming_data(format!("{}\r\n", "w".repeat(95)).as_bytes());
    wider.handle_incoming_data(&b"f\r\n".repeat(10));
    wider.handle_incoming_data(NARROW);
    assert_eq!(copy(&mut wider), "w".repeat(95));

    // One narrower than the screen.
    let mut narrower = emulator();
    narrower.handle_resize_event(40, 6, 8, 16);
    narrower.handle_incoming_data(b"short\r\n");
    narrower.handle_incoming_data(&b"f\r\n".repeat(10));
    narrower.handle_incoming_data(WIDE);
    assert_eq!(copy(&mut narrower), "short");
}

#[test]
fn reclaiming_clusters_keeps_the_marks_of_rows_of_every_width() {
    // Long enough to be held in the cluster table, not in the cell.
    let cluster = |base: char| format!("{base}{}", "\u{301}".repeat(9));
    let mut emulator = emulator();
    // A mark past column 80, and enough rows below to pack the first ones.
    emulator.handle_incoming_data(format!("{}{}\r\n", " ".repeat(90), cluster('x')).as_bytes());
    emulator.handle_incoming_data(&b"f\r\n".repeat(10));
    let buffer = emulator.internal.handler.buffer_mut();
    let _ = buffer.compact_idle_scrollback(usize::MAX);
    let _ = buffer.compress_idle_scrollback(usize::MAX);
    emulator.handle_incoming_data(format!("{}{}\r\n", " ".repeat(95), cluster('y')).as_bytes());
    emulator.handle_incoming_data(&b"f\r\n".repeat(10));
    // The history is now 100 columns wide and the screen 80.
    emulator.handle_incoming_data(NARROW);
    emulator.handle_incoming_data(cluster('z').as_bytes());
    let _ = emulator.internal.handler.reclaim_clusters();

    // And again with that primary screen parked.
    emulator.handle_incoming_data(b"\x1b[?1049h");
    let _ = emulator.internal.handler.reclaim_clusters();
    emulator.handle_incoming_data(b"\x1b[?1049l");
    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);

    let after = text(&emulator);
    for base in ['x', 'y', 'z'] {
        assert!(after.contains(&cluster(base)), "{base}: {after:?}");
    }
}

#[test]
fn the_wrap_erases_a_block_too_wide_for_it_and_keeps_one_that_fits() {
    let mut emulator = emulator();
    // A scaled block 42 columns wide and one 2 wide, each on its own rows of
    // a 100 column history.
    emulator.handle_incoming_data(b"\x1b]66;s=6:w=7;WIDE\x07");
    emulator.handle_incoming_data(&b"\r\n".repeat(6));
    emulator.handle_incoming_data(b"\x1b]66;s=2;N\x07\r\n\n");
    emulator.handle_incoming_data(&b"f\r\n".repeat(10));
    emulator.handle_incoming_data(NARROW);
    assert!(text(&emulator).contains("WIDE"), "setup");

    // A real resize to less than the wide block takes wraps the history.
    emulator.handle_resize_event(40, 6, 8, 16);

    let after = text(&emulator);
    assert!(!after.contains("WIDE"), "{after:?}");
    assert!(after.contains('N'), "{after:?}");
    // A view ten rows up, which holds both rows of the narrow block.
    let max = emulator.internal.handler.buffer().max_scroll_offset();
    emulator.set_requested_scroll_offset(max.saturating_sub(10));
    let columns: Vec<u8> = emulator
        .build_snapshot()
        .multicells()
        .iter()
        .map(|span| span.columns)
        .collect();
    assert_eq!(columns, vec![2, 2], "the narrow block, on both its rows");
}

#[test]
fn an_image_past_the_edge_follows_its_text_through_the_wrap() {
    let mut emulator = emulator();
    emulator.handle_incoming_data(&b"old\r\n".repeat(10));
    // 95 characters, and an image over the one at column 92.
    emulator.handle_incoming_data(&[b't'; 95]);
    emulator.handle_incoming_data(b"\x1b[93G\x1b_Ga=T,f=24,s=1,v=1,c=2,r=1,q=2,C=1;AAAA\x1b\\");
    emulator.handle_incoming_data(b"\r\n");
    emulator.handle_incoming_data(&b"f\r\n".repeat(10));
    let anchor = |emulator: &mut TerminalEmulator| {
        let oldest = emulator.internal.handler.buffer().row_base();
        let buffer = emulator.internal.handler.buffer();
        let found: Vec<(u64, i64)> = buffer
            .resolved_placements()
            .iter()
            .map(|placement| {
                (
                    placement.origin_row.get() - oldest.get(),
                    placement.origin_col,
                )
            })
            .collect();
        found
    };

    emulator.handle_incoming_data(NARROW);
    let before = anchor(&mut emulator);
    assert_eq!(before.iter().map(|(_, col)| *col).collect::<Vec<_>>(), [92]);

    assert_eq!(emulator.wrap_pending_history(), HistoryWrap::Wrapped);

    // The character at column 92 is now at column 12 of the next row.
    assert_eq!(anchor(&mut emulator), vec![(before[0].0 + 1, 12)]);
}

/// A snapshot that reuses the last one's rows reads nothing of them, so the
/// bottom row can be in compressed scrollback by then.
#[test]
fn a_reused_snapshot_of_packed_rows_still_says_where_the_last_row_ends() {
    let mut emulator = emulator();
    emulator.handle_incoming_data(WIDE);
    let line = format!("{}\r\n", "n".repeat(95));
    emulator.handle_incoming_data(line.repeat(600).as_bytes());
    emulator.set_requested_scroll_offset(usize::MAX);
    emulator.handle_incoming_data(NARROW);
    let first = emulator.build_snapshot();
    assert_eq!(
        first.window_rows,
        WindowRows::MayBeCut { last_row_end: 94 },
        "setup"
    );
    let buffer = emulator.internal.handler.buffer_mut();
    let _ = buffer.compact_idle_scrollback(usize::MAX);
    let _ = buffer.compress_idle_scrollback(usize::MAX);
    assert!(buffer.rows()[5].is_evicted(), "setup");

    let second = emulator.build_snapshot();

    assert_eq!(second.window_rows, first.window_rows);
    assert!(emulator.internal.handler.buffer().rows()[5].is_evicted());
}

/// The end of a row's text, copied after the row was joined with the one below
/// it, is still the end of that row's text and not of the joined row.
#[test]
fn a_copy_to_the_end_of_a_row_stops_there_after_the_rows_below_join_it() {
    use freminal_terminal_emulator::io::END_OF_ROW;

    let mut emulator = emulator();
    emulator.handle_resize_event(20, 6, 8, 16);
    emulator.handle_incoming_data(format!("{}{}", "a".repeat(20), "b".repeat(10)).as_bytes());
    let snapshot = emulator.build_snapshot();
    let first = snapshot.row_number_at(0);
    let reflow = snapshot.reflow_latest;
    let copy = |emulator: &TerminalEmulator| {
        emulator.extract_selection_text_since(
            reflow,
            first,
            0,
            first,
            END_OF_ROW,
            SelectionShape::Linear,
        )
    };
    assert_eq!(copy(&emulator), "a".repeat(20), "setup");

    emulator.handle_resize_event(60, 6, 8, 16);

    assert_eq!(copy(&emulator), "a".repeat(20));
}

/// A copy down to a blank row survives the resize that drops that row.
#[test]
fn a_copy_to_the_end_of_a_blank_row_survives_the_resize_that_drops_it() {
    use freminal_terminal_emulator::io::END_OF_ROW;

    let mut emulator = emulator();
    emulator.handle_resize_event(20, 6, 8, 16);
    emulator.handle_incoming_data(b"abc\r\n\r\n\r\n\r\n\r\n\x1b[H");
    let snapshot = emulator.build_snapshot();
    let first = snapshot.row_number_at(0);
    let last = snapshot.row_number_at(5);
    let reflow = snapshot.reflow_latest;

    emulator.handle_resize_event(40, 3, 8, 16);

    let copy = emulator.extract_selection_text_since(
        reflow,
        first,
        0,
        last,
        END_OF_ROW,
        SelectionShape::Linear,
    );
    assert_eq!(copy.trim_end(), "abc");
}

/// The same with the re-wrap and the drop in two resizes.
#[test]
fn a_copy_to_the_end_of_a_blank_row_survives_a_later_resize_that_drops_it() {
    use freminal_terminal_emulator::io::END_OF_ROW;

    let mut emulator = emulator();
    emulator.handle_resize_event(20, 6, 8, 16);
    emulator.handle_incoming_data(b"abc\r\n\r\n\r\n\r\n\r\n\x1b[H");
    let snapshot = emulator.build_snapshot();
    let first = snapshot.row_number_at(0);
    let last = snapshot.row_number_at(5);
    let reflow = snapshot.reflow_latest;

    emulator.handle_resize_event(40, 6, 8, 16);
    emulator.handle_resize_event(40, 3, 8, 16);

    let copy = emulator.extract_selection_text_since(
        reflow,
        first,
        0,
        last,
        END_OF_ROW,
        SelectionShape::Linear,
    );
    assert_eq!(copy.trim_end(), "abc");
}
