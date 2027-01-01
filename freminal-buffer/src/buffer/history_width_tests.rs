// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Every reader of the history while a column switch has left it at another
//! width, and the wrap that ends that state.

use freminal_common::buffer_states::{
    modes::{irm::Irm, reverse_wrap_around::ReverseWrapAround, xt_rev_wrap2::XtRevWrap2},
    row_number::RowNumber,
    tchar::TChar,
    text_sizing::{TextScale, TextSizing},
};

use super::images::native_size;
use super::multicell::MulticellBlock;
use super::test_support::ascii_text;
use super::{
    Buffer, ColumnRestore, HistoryWidth, HistoryWrap, ImagePlacementMode, PlaceImageRequest,
};
use crate::image_store::{AnimationControl, ImageProtocol, InlineImage, next_image_id};
use crate::row::{LineWidth, Row, RowBlocks, RowJoin};
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

const HEIGHT: usize = 4;

/// The whole-buffer consistency check, which only debug builds have.
fn full_scan(buf: &Buffer) {
    #[cfg(debug_assertions)]
    buf.debug_assert_full_scan();
    #[cfg(not(debug_assertions))]
    let _ = buf;
}

/// Write `s` and move to the start of the next row.
fn line(buf: &mut Buffer, s: &str) {
    buf.insert_text(&ascii_text(s));
    buf.handle_cr();
    buf.handle_lf();
}

fn row_text(buf: &Buffer, index: usize) -> String {
    let text: String = buf.rows()[index]
        .characters()
        .iter()
        .filter(|cell| !cell.is_continuation())
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect();
    text.trim_end().to_owned()
}

/// Every retained row as text, a continuation marked with `+`.
fn all_rows(buf: &mut Buffer) -> Vec<String> {
    let len = buf.rows().len();
    buf.ensure_decompressed(0..len);
    (0..len)
        .map(|index| {
            let mark = match buf.rows()[index].join {
                RowJoin::NewLogicalLine => "",
                RowJoin::ContinueLogicalLine => "+",
            };
            format!("{mark}{}", row_text(buf, index))
        })
        .collect()
}

fn widths(buf: &Buffer) -> Vec<usize> {
    buf.rows().iter().map(Row::max_width).collect()
}

fn screen_start(buf: &Buffer) -> usize {
    buf.visible_window_start(0)
}

fn history_numbers(buf: &Buffer) -> Vec<RowNumber> {
    (0..screen_start(buf))
        .map(|index| buf.rows.number_of(index))
        .collect()
}

/// Compact and compress the whole history.
fn pack(buf: &mut Buffer) {
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let start = screen_start(buf);
    assert!(buf.compress_scrollback_block(0, start));
}

/// A buffer `width` columns wide whose history holds a line of `width + 6`
/// characters (so it is wrapped), a short line, and filler.
fn with_history(width: usize) -> Buffer {
    let mut buf = Buffer::new(width, HEIGHT);
    line(&mut buf, &"abcdefghij".repeat(4)[..width + 6]);
    line(&mut buf, "short");
    for i in 0..=HEIGHT {
        line(&mut buf, &format!("fill{i}"));
    }
    buf
}

#[test]
fn a_switch_reads_writes_and_renumbers_no_history_row() {
    let mut buf = with_history(20);
    let start = screen_start(&buf);
    let numbers = history_numbers(&buf);
    let rows = all_rows(&mut buf)[..start].to_vec();
    pack(&mut buf);
    let _ = buf.take_reflow_remap();

    buf.set_column_mode(30);

    assert!(
        (0..start).all(|index| buf.rows()[index].is_evicted()),
        "no block was unpacked"
    );
    assert!(buf.take_reflow_remap().is_none());
    assert_eq!(history_numbers(&buf), numbers);
    assert_eq!(buf.history_width(), HistoryWidth::Mixed);
    assert!(widths(&buf)[start..].iter().all(|&w| w == 30));
    assert!(widths(&buf)[..start].iter().all(|&w| w == 20));
    assert_eq!(all_rows(&mut buf)[..start], rows);
    full_scan(&buf);
}

#[test]
fn a_switch_loses_no_history_row_to_the_screen_it_blanks() {
    // Widening used to rejoin wrapped history lines, which pulled history
    // rows onto the screen and then blanked them.
    let mut buf = with_history(20);
    let start = screen_start(&buf);
    let before = all_rows(&mut buf)[..start].to_vec();

    buf.set_column_mode(60);
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);

    let text: String = all_rows(&mut buf).concat().replace('+', "");
    assert!(text.contains(&before.concat().replace('+', "")), "{text}");
}

#[test]
fn the_wrap_gives_what_a_real_resize_gives_and_happens_once() {
    let mut buf = with_history(20);
    buf.set_column_mode(13);

    assert!(buf.history_wrap_due());
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);
    assert_eq!(buf.history_width(), HistoryWidth::Current);
    assert!(!buf.history_wrap_due());
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::NotNeeded);
    assert!(widths(&buf).iter().all(|&w| w == 13));
    assert!(all_rows(&mut buf)[0].starts_with("abcdefghijabc"));
    full_scan(&buf);
}

#[test]
fn going_back_to_the_history_width_wraps_nothing() {
    let mut buf = with_history(20);
    let before = all_rows(&mut buf);
    let start = screen_start(&buf);
    let _ = buf.take_reflow_remap();

    buf.set_column_mode(30);
    buf.set_column_mode(20);

    assert_eq!(buf.wrap_pending_history(), HistoryWrap::NotNeeded);
    assert!(buf.take_reflow_remap().is_none());
    assert_eq!(buf.history_width(), HistoryWidth::Current);
    assert_eq!(all_rows(&mut buf)[..start], before[..start]);
}

#[test]
fn a_real_resize_wraps_a_pending_history_even_with_the_same_dimensions() {
    for (width, height) in [
        (30, HEIGHT),
        (30, HEIGHT + 2),
        (30, HEIGHT - 1),
        (25, HEIGHT),
    ] {
        let mut buf = with_history(20);
        buf.set_column_mode(30);
        let _ = buf.set_size(width, height, 0);
        assert_eq!(
            buf.history_width(),
            HistoryWidth::Current,
            "{width}x{height}"
        );
        assert!(widths(&buf).iter().all(|&w| w == width), "{width}x{height}");
        full_scan(&buf);
    }
}

#[test]
fn a_scrolled_back_view_is_cut_at_the_edge_and_the_rows_are_not() {
    let mut buf = Buffer::new(30, HEIGHT);
    line(&mut buf, "0123456789 http://example.com/a/long/path");
    for i in 0..=HEIGHT {
        line(&mut buf, &format!("fill{i}"));
    }
    let stored = all_rows(&mut buf);
    buf.set_column_mode(12);
    let offset = buf.max_scroll_offset();

    let (chars, tags, offsets, urls, widths) =
        buf.visible_as_tchars_and_tags_extended_arc(offset, 0);

    let mut columns = 0;
    for (index, &span) in widths.iter().enumerate() {
        if chars[index] == TChar::NewLine {
            columns = 0;
            continue;
        }
        columns += usize::from(span);
        assert!(columns <= 12, "a row is wider than the pane");
    }
    assert_eq!(offsets.len(), HEIGHT);
    assert!(tags.iter().all(|tag| tag.end <= chars.len()));
    // The link was found on the whole row and cut with it.
    let link = &tags[urls[0]];
    assert_eq!(
        link.url.as_ref().unwrap().url,
        "http://example.com/a/long/path"
    );
    assert!(link.end <= chars.len());
    assert_eq!(
        all_rows(&mut buf)[..2],
        stored[..2],
        "nothing stored changed"
    );

    // The same view again, incrementally, and after a live change.
    let again = buf.visible_as_tchars_and_tags_extended_arc(offset, 0);
    assert_eq!(again.0, chars);

    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);
    let text = all_rows(&mut buf).concat().replace('+', "");
    assert!(text.contains("http://example.com/a/long/path"));
}

#[test]
fn the_cut_blanks_a_wide_character_and_a_block_on_the_edge() {
    let mut buf = Buffer::new(20, HEIGHT);
    let mut text = ascii_text("abcd");
    text.push(TChar::from('\u{4e00}'));
    text.extend(ascii_text("zz"));
    buf.insert_text(&text);
    buf.handle_cr();
    buf.handle_lf();
    for i in 0..=HEIGHT {
        line(&mut buf, &format!("fill{i}"));
    }
    buf.set_column_mode(5);
    let offset = buf.max_scroll_offset();
    let (chars, _, offsets, _, widths) = buf.visible_as_tchars_and_tags_extended_arc(offset, 0);
    let first_row = &chars[..offsets[1] - 1];
    let shown: usize = widths[..offsets[1] - 1]
        .iter()
        .map(|&w| usize::from(w))
        .sum();
    assert_eq!(first_row.len(), 5, "four letters and one blank");
    assert_eq!(first_row[4], TChar::Space);
    assert_eq!(shown, 5);
}

#[test]
fn copy_search_and_selection_units_read_the_whole_text_of_wider_rows() {
    let mut buf = with_history(30);
    buf.set_column_mode(10);
    let first = buf.rows.number_of(0);
    let second = buf.rows.number_of(1);
    let long = "abcdefghij".repeat(4)[..36].to_owned();

    assert_eq!(buf.extract_text(first, 0, second, 29), long);
    // A block copy goes by columns.
    assert_eq!(buf.extract_block_text(first, 0, first, 9), "abcdefghij");
    assert_eq!(buf.extract_block_text(first, 20, first, 29), "abcdefghij");
    let (corpus, _) = buf.search_text_corpus();
    let corpus: String = corpus
        .iter()
        .map(|c| String::from_utf8_lossy(c.as_bytes_with(buf.clusters())).into_owned())
        .collect();
    assert!(corpus.contains("short"));
    assert!(corpus.contains(&long[..30]));
    let line = buf.resolve_line_around(second).unwrap();
    assert_eq!(line.start.row, first);
    let word = buf.resolve_word_around(first, 25).unwrap();
    assert_eq!(word.start.row, first);
    assert_eq!(word.end.row, second);
}

#[test]
fn copy_pads_a_wrapping_row_to_where_it_wrapped_not_to_the_pane() {
    let mut buf = with_history(20);
    // Erase the tail of the wrapping first row in place: its stored cells stop
    // short of the column it wrapped at.
    buf.rows.cache_mut()[0] = None;
    buf.rows[0].truncate_cells_to_width(15);
    let (first, second) = (buf.rows.number_of(0), buf.rows.number_of(1));
    let as_was = buf.extract_text(first, 0, second, 19);
    assert!(
        as_was.starts_with("abcdefghijabcde     abcdef"),
        "{as_was:?}"
    );

    for width in [9, 40] {
        buf.set_column_mode(width);
        assert_eq!(buf.extract_text(first, 0, second, 19), as_was, "{width}");
    }
}

#[test]
fn a_wide_character_wrap_gap_is_not_padded() {
    let mut buf = Buffer::new(6, HEIGHT);
    let mut text = ascii_text("abcde");
    text.push(TChar::from('\u{4e00}'));
    buf.insert_text(&text);
    buf.handle_cr();
    buf.handle_lf();
    for i in 0..=HEIGHT {
        line(&mut buf, &format!("f{i}"));
    }
    let (first, second) = (buf.rows.number_of(0), buf.rows.number_of(1));
    let as_was = buf.extract_text(first, 0, second, 5);
    assert_eq!(as_was, "abcde\u{4e00}");
    buf.set_column_mode(20);
    assert_eq!(buf.extract_text(first, 0, second, 5), as_was);
}

#[test]
fn rows_scrolled_back_down_are_fitted_to_the_screen() {
    for width in [9, 40] {
        let mut buf = with_history(20);
        buf.set_column_mode(width);
        let history = screen_start(&buf);

        buf.unscroll_n(HEIGHT);

        let start = screen_start(&buf);
        assert_eq!(start, history.saturating_sub(HEIGHT), "{width}");
        assert!(widths(&buf)[start..].iter().all(|&w| w == width), "{width}");
        assert!(
            buf.rows()[start..]
                .iter()
                .all(|row| row.characters().len() <= width)
        );
        full_scan(&buf);
    }
}

#[test]
fn a_cut_by_unscroll_never_halves_a_wide_character_or_a_block() {
    let mut buf = Buffer::new(20, HEIGHT);
    let mut text = ascii_text("abcd");
    text.push(TChar::from('\u{4e00}'));
    buf.insert_text(&text);
    buf.handle_cr();
    buf.handle_lf();
    let sizing = TextSizing {
        scale: TextScale::new(2).unwrap(),
        ..TextSizing::default()
    };
    buf.insert_multicells(
        sizing,
        &[MulticellBlock {
            text: TChar::Ascii(b'B'),
            width: 4,
            source: freminal_common::buffer_states::cell_width::WidthSource::Explicit,
        }],
        Irm::Replace,
    );
    buf.handle_cr();
    buf.handle_lf();
    buf.handle_lf();
    for i in 0..HEIGHT + 2 {
        line(&mut buf, &format!("fill{i}"));
    }
    buf.set_column_mode(5);
    while screen_start(&buf) > 0 {
        buf.unscroll_n(1);
        full_scan(&buf);
    }
    assert_eq!(row_text(&buf, screen_start(&buf)), "abcd");
    assert!(
        buf.rows().iter().all(|row| row
            .characters()
            .iter()
            .all(|cell| cell.multicell().is_none())),
        "the block crossed the edge, so it went whole"
    );
}

#[test]
fn a_block_across_the_seam_is_erased_once_and_the_next_switch_restores_nothing() {
    let mut buf = Buffer::new(20, HEIGHT);
    for i in 0..10 {
        line(&mut buf, &format!("old{i}"));
    }
    let sizing = TextSizing {
        scale: TextScale::new(3).unwrap(),
        ..TextSizing::default()
    };
    buf.insert_multicells(
        sizing,
        &[MulticellBlock {
            text: TChar::Ascii(b'B'),
            width: 2,
            source: freminal_common::buffer_states::cell_width::WidthSource::Explicit,
        }],
        Irm::Replace,
    );
    buf.handle_cr();
    for _ in 0..=HEIGHT {
        buf.handle_lf();
    }
    let start = screen_start(&buf);
    let block_rows = (0..buf.rows().len())
        .filter(|&i| buf.rows()[i].blocks() != RowBlocks::Absent)
        .collect::<Vec<_>>();
    assert!(
        block_rows.first().is_some_and(|&i| i < start)
            && block_rows.last().is_some_and(|&i| i >= start),
        "setup: the block straddles the seam, {block_rows:?} {start}"
    );
    pack(&mut buf);

    buf.set_column_mode(30);
    assert!(
        buf.rows()
            .iter()
            .take(start)
            .all(|row| row.is_evicted() || row.characters().iter().all(|c| c.multicell().is_none()))
    );
    // Pack the history again: a second switch must find no reason to open it.
    let start = screen_start(&buf);
    if !buf.rows()[0].is_evicted() {
        pack(&mut buf);
    }
    buf.set_column_mode(20);
    assert!((0..start).all(|i| buf.rows()[i].is_evicted()));
}

/// A buffer 100 columns wide with a block four rows tall, its upper rows in
/// the history and its last one on the top row of the screen.
fn with_block_across_the_seam() -> Buffer {
    let mut buf = Buffer::new(100, HEIGHT);
    for i in 0..10 {
        line(&mut buf, &format!("old{i}"));
    }
    let sizing = TextSizing {
        scale: TextScale::new(4).unwrap(),
        ..TextSizing::default()
    };
    buf.insert_multicells(
        sizing,
        &[MulticellBlock {
            text: TChar::Ascii(b'B'),
            width: 1,
            source: freminal_common::buffer_states::cell_width::WidthSource::Explicit,
        }],
        Irm::Replace,
    );
    buf.handle_cr();
    for _ in 0..HEIGHT {
        buf.handle_lf();
    }
    let start = screen_start(&buf);
    assert!(buf.rows()[start - 1].blocks() != RowBlocks::Absent, "setup");
    assert!(buf.rows()[start].blocks() != RowBlocks::Absent, "setup");
    buf
}

fn block_cells(buf: &mut Buffer) -> usize {
    let len = buf.rows().len();
    buf.ensure_decompressed(0..len);
    buf.rows()
        .iter()
        .flat_map(Row::characters)
        .filter(|cell| cell.multicell().is_some())
        .count()
}

#[test]
fn a_narrower_parked_return_erases_a_packed_block_across_the_seam() {
    let round_trip = |buf: &mut Buffer, columns: usize| {
        buf.switch_to_alternate_cleared();
        buf.set_column_mode(columns);
        buf.switch_to_primary();
    };
    let mut live = with_block_across_the_seam();
    let mut packed = with_block_across_the_seam();
    pack(&mut packed);

    round_trip(&mut live, 80);
    round_trip(&mut packed, 80);

    full_scan(&packed);
    assert_eq!(block_cells(&mut packed), 0, "the erase reached packed rows");
    assert_eq!(all_rows(&mut packed), all_rows(&mut live));
}

/// The scrollback limit has taken the block's top rows, and the cut at the
/// seam still erases it from every row it is left on.
#[test]
fn a_block_whose_top_was_evicted_is_erased_on_every_row_left() {
    for limit in [1, 2] {
        let mut buf = Buffer::new(100, 8).with_scrollback_limit(limit);
        let sizing = TextSizing {
            scale: TextScale::new(7).unwrap(),
            ..TextSizing::default()
        };
        buf.insert_multicells(
            sizing,
            &[MulticellBlock {
                text: TChar::Ascii(b'B'),
                width: 1,
                source: freminal_common::buffer_states::cell_width::WidthSource::Explicit,
            }],
            Irm::Replace,
        );
        buf.handle_cr();
        for _ in 0..11 {
            buf.handle_lf();
        }
        let start = screen_start(&buf);
        assert!(buf.rows()[0].blocks() != RowBlocks::Absent, "setup {limit}");
        assert!(
            buf.rows()[start].blocks() != RowBlocks::Absent,
            "setup {limit}"
        );
        pack(&mut buf);

        buf.switch_to_alternate_cleared();
        buf.set_column_mode(80);
        buf.switch_to_primary();

        full_scan(&buf);
        assert_eq!(block_cells(&mut buf), 0, "limit {limit}");
    }
}

#[test]
fn repeated_narrower_returns_open_the_packed_history_once() {
    let mut buf = with_block_across_the_seam();
    pack(&mut buf);
    for (round, columns) in [80, 60, 40].into_iter().enumerate() {
        buf.switch_to_alternate_cleared();
        buf.set_column_mode(columns);
        buf.switch_to_primary();
        let start = screen_start(&buf);
        if round == 0 {
            // The block's rows were restored. Pack them again.
            pack(&mut buf);
        }
        assert!(
            (0..start).all(|i| buf.rows()[i].is_evicted()),
            "round {round} opened the history"
        );
    }
}

/// A buffer 100 columns wide, on the alternate screen after a switch to 80,
/// whose parked primary screen was left with its cursor at column 94.
fn parked_with_the_cursor_past_the_new_width() -> Buffer {
    let mut buf = with_history(20);
    buf.set_column_mode(100);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&ascii_text(&"0123456789".repeat(10)));
    buf.set_cursor_pos(Some(94), Some(0));
    buf.switch_to_alternate_cleared();
    buf.set_column_mode(80);
    full_scan(&buf);
    buf
}

#[test]
fn a_parked_cursor_past_the_width_is_kept_for_the_wrap() {
    let mut buf = parked_with_the_cursor_past_the_new_width();

    buf.switch_to_primary();

    full_scan(&buf);
    let text = all_rows(&mut buf).concat().replace('+', "");
    assert!(text.contains(&"0123456789".repeat(10)), "{text}");
}

#[test]
fn a_window_resize_on_the_alternate_screen_wraps_a_mixed_parked_primary() {
    for columns in [60, 120] {
        let mut buf = parked_with_the_cursor_past_the_new_width();

        let _ = buf.set_size(columns, HEIGHT, 0);
        full_scan(&buf);
        assert_eq!(buf.history_width(), HistoryWidth::Current, "{columns}");
        buf.switch_to_primary();

        full_scan(&buf);
        assert!(widths(&buf).iter().all(|&w| w == columns), "{columns}");
        let text = all_rows(&mut buf).concat().replace('+', "");
        assert!(text.contains(&"0123456789".repeat(10)), "{columns}: {text}");
    }
}

#[test]
fn attaching_across_the_seam_uses_the_history_rows_own_width() {
    for width in [6, 40] {
        let mut buf = Buffer::new(20, HEIGHT);
        for i in 0..8 {
            line(&mut buf, &format!("old{i}"));
        }
        buf.set_column_mode(width);
        buf.set_cursor_pos(Some(0), Some(0));
        // The switch ended the wrap, so there is nothing above to attach to.
        assert!(buf.previous_cell_for_attach().is_none(), "{width}");
    }
}

#[test]
fn saved_cursor_keeps_its_screen_position_with_the_column_clamped() {
    let mut buf = with_history(20);
    buf.set_cursor_pos(Some(15), Some(2));
    buf.save_cursor();

    buf.set_column_mode(10);
    buf.restore_cursor();

    // A resize would follow the saved cell through the reflow. The switch
    // keeps the screen position, clamped to the new width.
    assert_eq!(buf.cursor_screen_pos().x, 9);
    assert_eq!(buf.cursor_screen_pos().y, 2);
}

#[test]
fn restore_column_mode_blanks_and_leaves_the_history() {
    let mut buf = with_history(20);
    let numbers = history_numbers(&buf);
    let _ = buf.take_reflow_remap();
    assert_eq!(buf.restore_column_mode(30), ColumnRestore::Resized);
    assert!(buf.take_reflow_remap().is_none());
    assert_eq!(history_numbers(&buf), numbers);
    assert_eq!(buf.history_width(), HistoryWidth::Mixed);
}

#[test]
fn erasing_the_history_ends_the_pending_state_only_where_none_is_left() {
    let mut buf = with_history(20);
    buf.set_column_mode(30);
    buf.erase_display();
    assert_eq!(buf.history_width(), HistoryWidth::Mixed, "ED 2");
    buf.screen_alignment_test();
    assert_eq!(buf.history_width(), HistoryWidth::Mixed, "DECALN");

    buf.switch_to_alternate();
    buf.erase_scrollback();
    assert_eq!(
        buf.history_width(),
        HistoryWidth::Mixed,
        "ED 3 on the alternate screen"
    );
    buf.switch_to_primary();

    buf.erase_scrollback();
    assert_eq!(buf.history_width(), HistoryWidth::Current, "ED 3");

    let mut buf = with_history(20);
    buf.set_column_mode(30);
    buf.full_reset();
    assert_eq!(buf.history_width(), HistoryWidth::Current, "RIS");
}

#[test]
fn a_switch_on_the_alternate_screen_touches_no_parked_row() {
    for width in [9, 40] {
        let mut buf = with_history(20);
        let before = all_rows(&mut buf);
        buf.switch_to_alternate_cleared();
        let _ = buf.take_reflow_remap();

        buf.set_column_mode(width);

        assert!(buf.take_reflow_remap().is_none());
        full_scan(&buf);
        buf.set_column_mode(20);
        buf.switch_to_primary();
        assert_eq!(all_rows(&mut buf), before, "{width}");
    }
}

#[test]
fn a_pause_wraps_a_parked_primary_and_leaves_the_alternate_screen() {
    for width in [9, 40] {
        let mut buf = with_history(20);
        buf.mark_prompt_row();
        buf.set_cursor_pos(Some(3), Some(1));
        buf.save_cursor();
        let (lines, marked) = logical_lines(&mut buf);
        buf.switch_to_alternate_cleared();
        buf.set_column_mode(width);
        buf.insert_text(&ascii_text("full"));
        let screen = all_rows(&mut buf);
        let cursor = buf.cursor_screen_pos();
        let _ = buf.take_reflow_remap();

        assert!(buf.history_wrap_due());
        assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);

        assert_eq!(all_rows(&mut buf), screen, "{width}");
        assert_eq!(buf.cursor_screen_pos(), cursor, "{width}");
        assert!(buf.take_reflow_remap().is_some());
        assert_eq!(buf.history_width(), HistoryWidth::Current);
        assert!(!buf.history_wrap_due());
        full_scan(&buf);

        buf.switch_to_primary();

        full_scan(&buf);
        assert!(widths(&buf).iter().all(|&w| w == width), "{width}");
        assert_eq!(logical_lines(&mut buf), (lines, marked), "{width}");
        assert!(buf.take_reflow_remap().is_none(), "nothing left to fit");
        buf.restore_cursor();
        full_scan(&buf);
    }
}

/// A switch after the quiet wrap fits the returning screen as usual.
#[test]
fn a_parked_primary_wrapped_at_a_pause_returns_at_another_width() {
    let mut buf = with_history(20);
    let (lines, _) = logical_lines(&mut buf);
    buf.switch_to_alternate_cleared();
    buf.set_column_mode(40);
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);
    buf.set_column_mode(9);
    buf.switch_to_primary();
    full_scan(&buf);
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);
    full_scan(&buf);
    assert_eq!(logical_lines(&mut buf).0, lines);
}

#[test]
fn an_alternate_screen_with_no_column_switch_asks_for_no_wrap() {
    let mut buf = with_history(20);
    buf.switch_to_alternate_cleared();
    for i in 0..3 * HEIGHT {
        line(&mut buf, &format!("paint{i}"));
        assert!(!buf.history_wrap_due());
    }
}

#[test]
fn a_parked_primary_returning_wider_keeps_its_rows_and_pulls_none_down() {
    let mut buf = with_history(20);
    let before = all_rows(&mut buf);
    let numbers: Vec<_> = (0..buf.rows().len())
        .map(|i| buf.rows.number_of(i))
        .collect();
    let start = screen_start(&buf);
    buf.switch_to_alternate_cleared();
    buf.set_column_mode(40);
    let _ = buf.take_reflow_remap();

    buf.switch_to_primary();

    assert!(buf.take_reflow_remap().is_none());
    assert_eq!(screen_start(&buf), start);
    assert_eq!(all_rows(&mut buf), before);
    assert_eq!(
        (0..buf.rows().len())
            .map(|i| buf.rows.number_of(i))
            .collect::<Vec<_>>(),
        numbers
    );
    assert!(widths(&buf)[start..].iter().all(|&w| w == 40));
    assert!(widths(&buf)[..start].iter().all(|&w| w == 20));
    full_scan(&buf);
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);
}

#[test]
fn a_parked_primary_returning_narrower_wraps_only_its_screen() {
    let mut buf = Buffer::new(20, HEIGHT);
    line(&mut buf, "history line");
    // Wraps from the last history row onto the screen.
    line(&mut buf, &"0123456789".repeat(3));
    line(&mut buf, "on screen one");
    line(&mut buf, "two");
    let start = screen_start(&buf);
    let history = all_rows(&mut buf)[..start].to_vec();
    let numbers = history_numbers(&buf);
    assert_eq!(buf.rows()[start].join, RowJoin::ContinueLogicalLine);
    buf.mark_prompt_row();
    let prompt = buf.prompt_rows().to_vec();
    pack(&mut buf);
    buf.switch_to_alternate_cleared();
    buf.set_column_mode(8);
    let _ = buf.take_reflow_remap();

    buf.switch_to_primary();

    assert!(
        (0..start).all(|i| buf.rows()[i].is_evicted()),
        "no history row was read"
    );
    assert_eq!(history_numbers(&buf)[..start], numbers[..]);
    let remap = buf.take_reflow_remap().unwrap();
    for &number in &numbers {
        assert_eq!(remap.map_start(number), Some(number));
        assert_eq!(remap.map_cell(number, 3), Some((number, 3)));
    }
    for prompt in prompt {
        assert!(remap.map_start(prompt).is_some());
    }
    assert!(!remap.is_splice_only());
    let rows = all_rows(&mut buf);
    assert_eq!(rows[..start], history[..]);
    assert!(rows[start].starts_with('+'), "the join is kept: {rows:?}");
    let text = rows.concat().replace('+', "");
    assert!(text.contains("on screen one"), "{rows:?}");
    assert!(widths(&buf)[screen_start(&buf)..].iter().all(|&w| w == 8));
    full_scan(&buf);

    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);
    assert!(
        all_rows(&mut buf)
            .concat()
            .replace('+', "")
            .contains(&"0123456789".repeat(3))
    );
}

#[test]
fn going_to_and_fro_adds_no_rows_and_records_nothing() {
    let mut buf = with_history(20);
    let round = |buf: &mut Buffer| {
        buf.switch_to_alternate_cleared();
        buf.set_column_mode(40);
        buf.switch_to_primary();
        buf.switch_to_alternate_cleared();
        buf.set_column_mode(9);
        buf.switch_to_primary();
    };
    round(&mut buf);
    let _ = buf.take_reflow_remap();
    let rows = all_rows(&mut buf);

    for _ in 0..20 {
        round(&mut buf);
        assert!(buf.take_reflow_remap().is_none());
    }
    assert_eq!(all_rows(&mut buf), rows);
}

#[test]
fn every_order_of_screen_switches_and_column_switches_settles() {
    // Each step is one of: to the alternate, back, narrow, wide.
    for order in 0..4u32.pow(5) {
        let mut buf = with_history(20);
        let mut steps = order;
        for _ in 0..5 {
            match steps % 4 {
                0 => buf.switch_to_alternate_cleared(),
                1 => buf.switch_to_primary(),
                2 => buf.set_column_mode(9),
                _ => buf.set_column_mode(33),
            }
            steps /= 4;
            full_scan(&buf);
        }
        buf.switch_to_primary();
        let _ = buf.wrap_pending_history();
        full_scan(&buf);
        let width = buf.terminal_width();
        assert!(widths(&buf).iter().all(|&w| w == width), "order {order}");
    }
}

#[test]
fn compaction_compression_and_eviction_keep_each_rows_width() {
    let mut buf = with_history(20).with_scrollback_limit(12);
    buf.set_column_mode(30);
    for i in 0..4 {
        line(&mut buf, &format!("new{i}"));
    }
    let widths_before = widths(&buf);
    let rows = all_rows(&mut buf);
    let _ = buf.compact_idle_scrollback(usize::MAX);
    assert_eq!(widths(&buf), widths_before);
    pack(&mut buf);
    assert_eq!(all_rows(&mut buf), rows);
    assert_eq!(widths(&buf), widths_before);
    for i in 0..20 {
        line(&mut buf, &format!("more{i}"));
    }
    assert!(buf.rows().len() <= HEIGHT + 12);
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::NotNeeded);
    assert_eq!(buf.history_width(), HistoryWidth::Current);
}

#[test]
fn reverse_wrap_and_reverse_index_into_the_history_seam() {
    for width in [9, 40] {
        let mut buf = with_history(20);
        buf.set_column_mode(width);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Enabled);
        buf.handle_ri();
        buf.insert_text(&ascii_text("x"));
        full_scan(&buf);
    }
}

#[test]
fn double_width_history_rows_are_cut_at_half_the_pane() {
    let mut buf = Buffer::new(20, HEIGHT);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    line(&mut buf, "0123456789");
    for i in 0..=HEIGHT {
        line(&mut buf, &format!("f{i}"));
    }
    buf.set_column_mode(12);
    let offset = buf.max_scroll_offset();
    let (chars, _, offsets, _, _) = buf.visible_as_tchars_and_tags_extended_arc(offset, 0);
    assert_eq!(chars[..offsets[1] - 1].len(), 6);
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);
}

#[test]
fn a_wrapped_line_on_a_widened_row_copies_without_padding() {
    let long = "abcdefghij".repeat(3);
    let copy = |buf: &mut Buffer| {
        let first = buf.rows.number_of(0);
        let last = buf.rows.number_of(1);
        buf.extract_text(first, 0, last, buf.terminal_width() - 1)
    };

    // A parked primary screen returning wider.
    let mut buf = Buffer::new(20, HEIGHT);
    buf.insert_text(&ascii_text(&long));
    buf.switch_to_alternate_cleared();
    buf.set_column_mode(40);
    buf.switch_to_primary();
    assert_eq!(copy(&mut buf), long);
    let first = buf.rows.number_of(0);
    let word = buf.resolve_word_around(first, 0).unwrap();
    assert_eq!(word.end.row, buf.rows.number_of(1));

    // History rows scrolled back onto a wider screen.
    let mut buf = Buffer::new(20, HEIGHT);
    line(&mut buf, &long);
    for i in 0..=HEIGHT {
        line(&mut buf, &format!("fill{i}"));
    }
    buf.set_column_mode(40);
    while screen_start(&buf) > 0 {
        buf.unscroll_n(1);
    }
    assert_eq!(copy(&mut buf), long);
}

#[test]
fn an_image_past_the_edge_of_the_history_is_kept_and_flattens() {
    let (cols, rows) = (4, 1);
    let mut buf = Buffer::new(40, HEIGHT);
    buf.set_cursor_pos(Some(30), Some(0));
    let image = InlineImage {
        id: next_image_id(),
        pixels: std::sync::Arc::from(vec![0u8; cols * rows * 4]),
        pixel_format: crate::image_store::ImagePixelFormat::Rgba8,
        width_px: 32,
        height_px: 16,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    };
    let _ = buf.place_image(
        image,
        0,
        PlaceImageRequest {
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
            mode: ImagePlacementMode::Inline,
            size: native_size(cols, rows),
        },
    );
    for i in 0..10 {
        buf.handle_cr();
        buf.handle_lf();
        buf.insert_text(&ascii_text(&format!("f{i}")));
    }
    assert_eq!(buf.resolved_placements().len(), 1, "setup");

    buf.set_column_mode(10);
    let offset = buf.max_scroll_offset();
    let (chars, ..) = buf.visible_as_tchars_and_tags_extended_arc(offset, 0);
    assert!(!chars.is_empty());
    assert_eq!(buf.resolved_placements().len(), 1);

    // The wrap treats it as a resize does.
    assert_eq!(buf.wrap_pending_history(), HistoryWrap::Wrapped);
    let _ = buf.visible_as_tchars_and_tags_extended_arc(buf.max_scroll_offset(), 0);
    full_scan(&buf);
}

/// The logical lines of every retained row, trailing empty ones dropped, and
/// for each prompt mark the index of the line it is on.
fn logical_lines(buf: &mut Buffer) -> (Vec<String>, Vec<usize>) {
    let len = buf.rows().len();
    buf.ensure_decompressed(0..len);
    let marks = buf.prompt_rows().to_vec();
    let mut lines: Vec<String> = Vec::new();
    let mut marked = Vec::new();
    for index in 0..len {
        let text = row_text(buf, index);
        match (buf.rows()[index].join, lines.last_mut()) {
            (RowJoin::ContinueLogicalLine, Some(line)) => line.push_str(&text),
            _ => lines.push(text),
        }
        if marks.contains(&buf.rows.number_of(index)) {
            marked.push(lines.len() - 1);
        }
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    marked.retain(|&line| line < lines.len() && !lines[line].is_empty());
    // Marks on rows that a wrap joins become one, as on a resize.
    marked.dedup();
    (lines, marked)
}

/// A repeatable sequence of numbers below `bound`.
fn next(seed: &mut u64, bound: usize) -> usize {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    usize::try_from(*seed % u64::try_from(bound).unwrap()).unwrap()
}

/// The wrap of a history left at several widths gives the rows that writing
/// the same lines at the final width gives. (A real resize at each switch would
/// not: it moves history rows onto the screen, which the switch then blanks.)
#[test]
fn the_wrap_matches_writing_the_same_lines_at_the_final_width() {
    const WIDTHS: [usize; 5] = [5, 9, 20, 33, 80];
    for case in 1..=400u64 {
        let mut seed = case.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut buf = Buffer::new(WIDTHS[next(&mut seed, 5)], HEIGHT);
        for step in 0..60 {
            match next(&mut seed, 10) {
                0 => buf.set_column_mode(WIDTHS[next(&mut seed, 5)]),
                1 => buf.switch_to_alternate_cleared(),
                2 => buf.switch_to_primary(),
                3 => buf.unscroll_n(1 + next(&mut seed, 3)),
                4 => buf.mark_prompt_row(),
                5 if next(&mut seed, 4) == 0 => {
                    let _ = buf.wrap_pending_history();
                }
                _ => {
                    let length = next(&mut seed, 70);
                    line(&mut buf, &format!("{step}{}", "x".repeat(length)));
                }
            }
        }
        buf.switch_to_primary();
        let (lines, marked) = logical_lines(&mut buf);

        let _ = buf.wrap_pending_history();

        full_scan(&buf);
        let (wrapped, wrapped_marked) = logical_lines(&mut buf);
        assert_eq!(wrapped, lines, "case {case}");
        assert_eq!(wrapped_marked, marked, "case {case}");

        let width = buf.terminal_width();
        let mut written = Buffer::new(width, HEIGHT);
        for text in &lines {
            line(&mut written, text);
        }
        let rows = all_rows(&mut buf);
        let expected = all_rows(&mut written);
        let kept = |rows: &[String]| {
            let end = rows.iter().rposition(|row| !row.is_empty());
            rows[..end.map_or(0, |end| end + 1)].to_vec()
        };
        assert_eq!(kept(&rows), kept(&expected), "case {case} width {width}");
    }
}

/// Every retained row, with which of its cells belong to a sized block.
fn rows_and_blocks(buf: &mut Buffer) -> Vec<(String, usize, Vec<bool>)> {
    let text = all_rows(buf);
    text.into_iter()
        .zip(buf.rows().iter())
        .map(|(text, row)| {
            let blocks = row
                .characters()
                .iter()
                .map(|cell| cell.multicell().is_some())
                .collect();
            (text, row.max_width(), blocks)
        })
        .collect()
}

/// One step of a random session. Only `pack` differs between the two buffers
/// of a case.
fn random_step(buf: &mut Buffer, seed: &mut u64, step: usize) {
    const WIDTHS: [usize; 5] = [9, 20, 33, 80, 100];
    match next(seed, 16) {
        0 | 1 => buf.set_column_mode(WIDTHS[next(seed, 5)]),
        2 => buf.switch_to_alternate_cleared(),
        3 | 4 => buf.switch_to_primary(),
        5 => buf.unscroll_n(1 + next(seed, 3)),
        6 => {
            let width = buf.terminal_width();
            let column = width.saturating_sub(1 + next(seed, 6));
            buf.set_cursor_pos(Some(column), Some(next(seed, HEIGHT)));
        }
        7 => {
            let Some(scale) = TextScale::new(2 + u8::try_from(next(seed, 3)).unwrap()) else {
                return;
            };
            buf.insert_multicells(
                TextSizing {
                    scale,
                    ..TextSizing::default()
                },
                &[MulticellBlock {
                    text: TChar::Ascii(b'B'),
                    width: 1,
                    source: freminal_common::buffer_states::cell_width::WidthSource::Explicit,
                }],
                Irm::Replace,
            );
            // Often scrolled up to lie across the top of the screen.
            for _ in 0..next(seed, 2 * HEIGHT) {
                buf.handle_lf();
            }
        }
        8 if next(seed, 3) == 0 => {
            let _ = buf.wrap_pending_history();
        }
        9 if next(seed, 3) == 0 => {
            let _ = buf.set_size(WIDTHS[next(seed, 5)], HEIGHT, 0);
        }
        _ => {
            let length = next(seed, 110);
            line(buf, &format!("{step}{}", "x".repeat(length)));
        }
    }
}

/// A history behaves the same packed or not, through column switches, screen
/// switches, sized blocks and a cursor near the right edge.
#[test]
fn a_packed_history_behaves_as_a_live_one() {
    for case in 1..=600u64 {
        let start = case.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let (mut live_seed, mut packed_seed) = (start, start);
        let mut pack_seed = start.rotate_left(17) | 1;
        let mut live = Buffer::new(100, HEIGHT);
        let mut packed = Buffer::new(100, HEIGHT);
        for step in 0..60 {
            random_step(&mut live, &mut live_seed, step);
            random_step(&mut packed, &mut packed_seed, step);
            if next(&mut pack_seed, 3) == 0 {
                let _ = packed.compact_idle_scrollback(usize::MAX);
                let _ = packed.compress_idle_scrollback(usize::MAX);
            }
            full_scan(&live);
            full_scan(&packed);
        }
        live.switch_to_primary();
        packed.switch_to_primary();
        assert_eq!(
            rows_and_blocks(&mut packed),
            rows_and_blocks(&mut live),
            "case {case}"
        );
        let _ = live.wrap_pending_history();
        let _ = packed.wrap_pending_history();
        full_scan(&packed);
        assert_eq!(
            rows_and_blocks(&mut packed),
            rows_and_blocks(&mut live),
            "case {case}, wrapped"
        );
    }
}

/// The word and line resolvers read stored rows, so a switch does not change
/// their answers, whether it left the history narrower than the screen or
/// wider.
#[test]
fn word_and_line_answers_are_the_same_after_a_switch_either_way() {
    for (written, switched, text) in [
        (80, 132, "a".repeat(100)),
        (132, 80, format!("{} {}", "a".repeat(90), "b".repeat(60))),
    ] {
        let mut buf = Buffer::new(written, HEIGHT);
        line(&mut buf, &text);
        for i in 0..=HEIGHT {
            line(&mut buf, &format!("fill{i}"));
        }
        let rows = [buf.rows.number_of(0), buf.rows.number_of(1)];
        let answers = |buf: &Buffer| {
            rows.map(|row| {
                (
                    buf.resolve_word_around(row, 3),
                    buf.resolve_line_around(row),
                )
            })
        };
        let before = answers(&buf);
        buf.set_column_mode(switched);
        assert_eq!(answers(&buf), before, "{written} to {switched}");
        let (word, whole) = &before[0];
        let word = word.as_ref().unwrap();
        let whole = whole.as_ref().unwrap();
        let copy = |start: freminal_common::buffer_states::row_number::RowNumber,
                    from: usize,
                    end,
                    to| buf.extract_text(start, from, end, to);
        assert_eq!(
            copy(
                whole.start.row,
                whole.start.col,
                whole.end.row,
                whole.end.col
            ),
            text
        );
        assert_eq!(
            copy(word.start.row, word.start.col, word.end.row, word.end.col),
            text.split(' ').next().unwrap()
        );
    }
}
