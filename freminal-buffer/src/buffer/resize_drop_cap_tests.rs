// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A primary-screen resize drops only as many blank rows below the cursor as
//! it needs to keep the first row of the cursor's logical line on the screen.
//!
//! The rows are counted from that first row, so after `clear` a narrowing that
//! wraps the prompt keeps the prompt's first row on top.
//!
//! A width-only grow, a height grow, or any resize that leaves that row in
//! the window drops none; a height grow whose taller window still leaves the
//! line's first row above it drops the blank rows below the cursor that bring
//! it into view. After `clear` a width-only grow keeps the prompt on the top
//! row; a height grow reveals scrollback above it, since the window is
//! anchored to the bottom. Which rows are eligible is unchanged: blank by
//! content, never a row an image placement touches, never the cursor's row.

use freminal_common::{
    buffer_states::{
        cursor::StateColors, format_tag::FormatTag, ftcs::MarkerKey, row_number::RowNumber,
        tchar::TChar,
    },
    colors::TerminalColor,
};

use crate::buffer::{Buffer, MappedCell};

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(|c| TChar::Ascii(c as u8)).collect()
}

/// Write `s` on the cursor row and move to the start of the next row.
fn line(buf: &mut Buffer, s: &str) {
    buf.insert_text(&text(s));
    buf.handle_lf();
    buf.handle_cr();
}

fn row_text(buf: &Buffer, index: usize) -> String {
    let text: String = buf.rows()[index]
        .cells()
        .iter()
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect();
    text.trim_end().to_owned()
}

/// Rows holding history: `out0` to `out10`, then the cleared screen.
const HISTORY_ROWS: usize = 11;

/// A 12x10 screen after 20 lines of output, `clear` (ED 2 and the cursor
/// homed) and a prompt on the top screen row. The buffer holds 21 rows: 11 of
/// history, the prompt row at index 11, and nine blank rows under it.
fn cleared_screen_with_history() -> Buffer {
    let mut buf = Buffer::new(12, 10).with_scrollback_limit(100);
    for i in 0..20 {
        line(&mut buf, &format!("out{i}"));
    }
    buf.erase_display();
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&text("prompt"));
    assert_eq!(buf.rows().len(), 21, "setup");
    assert_eq!(buf.visible_window_start(0), HISTORY_ROWS, "setup");
    assert_eq!(buf.cursor().pos.y, HISTORY_ROWS, "setup: the prompt row");
    buf
}

/// The prompt is the first row of the window and no history is in view.
fn assert_prompt_on_the_top_row(buf: &Buffer) {
    let start = buf.visible_window_start(0);
    assert_eq!(row_text(buf, start), "prompt");
    assert_eq!(buf.cursor().pos.y, start, "the cursor is on the prompt");
}

// ── nothing is needed, nothing is dropped ────────────────────────────────

#[test]
fn clear_then_a_width_only_grow_drops_nothing_and_keeps_the_prompt_on_top() {
    let mut buf = cleared_screen_with_history();

    let _ = buf.set_size(16, 10, 0);

    assert_eq!(buf.rows().len(), 21, "no row is dropped");
    assert_prompt_on_the_top_row(&buf);
    let remap = buf.take_reflow_remap().expect("the width changed");
    let blank = RowNumber::new(buf.row_base().get() + 15);
    assert!(
        matches!(remap.follow_cell(blank, 0), MappedCell::At(..)),
        "no cut was recorded: a blank row is still there"
    );
}

#[test]
fn a_height_grow_drops_nothing_and_records_nothing() {
    let mut buf = cleared_screen_with_history();

    let _ = buf.set_size(12, 14, 0);

    assert_eq!(buf.rows().len(), 21);
    assert!(buf.take_reflow_remap().is_none(), "no cut was recorded");
}

// ── exactly the rows that are needed ─────────────────────────────────────

#[test]
fn clear_then_a_height_shrink_drops_exactly_the_rows_it_needs() {
    let mut buf = cleared_screen_with_history();

    let _ = buf.set_size(12, 6, 0);

    // Four rows too many for the window to start on the prompt.
    assert_eq!(buf.rows().len(), 17, "four of the nine blank rows go");
    assert_prompt_on_the_top_row(&buf);
    assert_eq!(
        buf.visible_window_start(0),
        HISTORY_ROWS,
        "no history shown"
    );
}

#[test]
fn a_shrink_by_more_than_the_eligible_rows_drops_them_all_and_pulls_the_cursor_up() {
    let mut buf = cleared_screen_with_history();
    // A row of text two below the prompt: only the rows under it are eligible.
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text("tail"));
    buf.set_cursor_pos(Some(6), Some(0));
    assert_eq!(buf.cursor().pos.y, HISTORY_ROWS);

    let _ = buf.set_size(12, 2, 0);

    // Rows 14..=20 are blank under "tail" (row 13): seven eligible rows.
    assert_eq!(buf.rows().len(), 14, "every eligible row went, no more");
    assert_eq!(row_text(&buf, 13), "tail");
    let start = buf.visible_window_start(0);
    assert_eq!(start, 12, "the window still starts below the prompt");
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y),
        (6, start),
        "the cursor is pulled to the top row, keeping its column"
    );
}

#[test]
fn a_cursor_below_the_top_row_needs_fewer_rows() {
    let mut buf = cleared_screen_with_history();
    buf.set_cursor_pos(Some(0), Some(3));
    assert_eq!(buf.cursor().pos.y, HISTORY_ROWS + 3);

    let _ = buf.set_size(12, 5, 0);

    // Window start would be 16 for 21 rows; the cursor is on row 14.
    assert_eq!(
        buf.rows().len(),
        19,
        "two rows go, not the five the shrink cut"
    );
    assert_eq!(buf.visible_window_start(0), buf.cursor().pos.y);
}

/// The screen with a line of text two rows below the prompt that wraps in two at
/// six columns, and `lines` more of them below it.
fn prompt_over_long_lines(lines: usize) -> Buffer {
    let mut buf = cleared_screen_with_history();
    for i in 0..lines {
        buf.set_cursor_pos(Some(0), Some(2 + i));
        buf.insert_text(&text("AAAAAAAAAAAA"));
    }
    buf.set_cursor_pos(Some(6), Some(0));
    buf
}

#[test]
fn a_narrowing_that_pushes_the_cursor_up_drops_exactly_that_many_rows() {
    let mut buf = prompt_over_long_lines(2);
    assert_eq!(buf.rows().len(), 21);

    let _ = buf.set_size(6, 10, 0);

    // Each long line became two rows: two rows were added below the cursor and
    // two blank rows go.
    assert_eq!(buf.rows().len(), 21, "21 + 2 added - 2 dropped");
    assert_eq!(buf.visible_window_start(0), HISTORY_ROWS);
    assert_eq!(buf.cursor().pos.y, HISTORY_ROWS, "the prompt stays on top");
}

#[test]
fn a_narrowing_that_adds_no_row_below_the_cursor_drops_nothing() {
    let mut buf = cleared_screen_with_history();

    let _ = buf.set_size(8, 10, 0);

    assert_eq!(buf.rows().len(), 21);
    assert_prompt_on_the_top_row(&buf);
}

// ── the rows needed are counted from the first row of the cursor's line ──

/// No row above the window is a piece of the cursor's line: history holds only
/// `outN` lines, and none of them contains a `p`.
fn assert_no_piece_of_the_prompt_in_history(buf: &Buffer) {
    for index in 0..buf.visible_window_start(0) {
        let row = row_text(buf, index);
        assert!(
            !row.contains('p') && !row.contains('s'),
            "row {index} ({row:?}) is a piece of the prompt line in scrollback"
        );
    }
}

#[test]
fn clear_then_a_narrowing_that_wraps_the_prompt_keeps_its_first_row_on_top() {
    let mut buf = cleared_screen_with_history();

    let _ = buf.set_size(4, 10, 0);

    let start = buf.visible_window_start(0);
    assert_eq!(
        row_text(&buf, start),
        "prom",
        "the prompt starts the window"
    );
    assert_eq!(row_text(&buf, start + 1), "pt");
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y),
        (2, start + 1),
        "the cursor is on the wrapped piece, still on the screen"
    );
    assert_no_piece_of_the_prompt_in_history(&buf);
}

#[test]
fn clear_then_a_narrowing_that_wraps_a_long_typed_command_keeps_the_prompt_on_top() {
    let mut buf = cleared_screen_with_history();
    buf.insert_text(&text(" ls"));

    let _ = buf.set_size(4, 10, 0);

    // "prompt ls" is three rows of four columns.
    let start = buf.visible_window_start(0);
    assert_eq!(row_text(&buf, start), "prom");
    assert_eq!(row_text(&buf, start + 1), "pt l");
    assert_eq!(row_text(&buf, start + 2), "s");
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y),
        (1, start + 2),
        "the cursor is on the last piece"
    );
    assert_no_piece_of_the_prompt_in_history(&buf);
}

#[test]
fn a_line_taller_than_the_screen_drops_every_blank_row_it_can_and_keeps_the_cursor_in_view() {
    let mut buf = cleared_screen_with_history();
    buf.insert_text(&text("xxxxxxxxxxxxxxxx"));
    assert_eq!(buf.rows().len(), 21, "setup: the line wraps in two rows");

    // 22 characters over four columns are six rows; the screen is three high.
    let _ = buf.set_size(4, 3, 0);

    let cursor_row = buf.cursor().pos.y;
    assert_eq!(
        buf.rows().len(),
        cursor_row + 1,
        "every blank row below the line went"
    );
    let start = buf.visible_window_start(0);
    assert!(
        (start..start + 3).contains(&cursor_row),
        "the cursor is inside the window"
    );
    assert_eq!(row_text(&buf, cursor_row - 1), "xxxx");
}

#[test]
fn dropping_rows_below_the_cursor_never_moves_it_out_of_the_window() {
    // The cursor sits on the last piece of a wrapped line with blank rows below
    // it: dropping those rows only moves the window up, over the cursor.
    for height in [2, 3, 4, 6, 10] {
        let mut buf = cleared_screen_with_history();
        buf.insert_text(&text(" ls"));

        let _ = buf.set_size(4, height, 0);

        let start = buf.visible_window_start(0);
        let cursor_row = buf.cursor().pos.y;
        assert!(
            (start..start + height).contains(&cursor_row),
            "height {height}: the cursor (row {cursor_row}) is outside the window at {start}"
        );
    }
}

#[test]
fn a_width_only_grow_that_unwraps_the_prompt_line_drops_nothing() {
    let mut buf = cleared_screen_with_history();
    // "prompt" and 7 more characters: 13 wrap in two rows at 12 columns.
    buf.insert_text(&text(" ls -la"));
    assert_eq!(buf.rows().len(), 21, "setup: the wrap used a blank row");

    let _ = buf.set_size(20, 10, 0);

    assert_eq!(
        buf.rows().len(),
        20,
        "the two pieces became one row, and no blank row was dropped"
    );
    assert_eq!(row_text(&buf, HISTORY_ROWS), "prompt ls -la");
    assert_eq!(buf.cursor().pos.y, HISTORY_ROWS);
}

// ── a height grow whose window still leaves the line's first row above it ──

/// First row of the wrapped line in [`wrapped_line_over_blank_rows`].
const LINE_ROW: usize = 8;

/// A 12x4 screen with eight rows of history, a 48-character line wrapped over
/// four rows (`LINE_ROW` to `LINE_ROW + 3`), two blank rows under it, and the
/// cursor moved back onto the line's last piece. The window starts two rows
/// below the line's first row.
fn wrapped_line_over_blank_rows() -> Buffer {
    let mut buf = Buffer::new(12, 4).with_scrollback_limit(100);
    for i in 0..LINE_ROW {
        line(&mut buf, &format!("out{i}"));
    }
    buf.insert_text(&text(&"x".repeat(48)));
    buf.handle_lf();
    buf.handle_cr();
    buf.handle_lf();
    buf.handle_cr();
    // Screen row 1 of the window is the line's last piece.
    buf.set_cursor_pos(Some(5), Some(1));
    assert_eq!(buf.rows().len(), LINE_ROW + 6, "setup");
    assert_eq!(buf.visible_window_start(0), LINE_ROW + 2, "setup");
    assert_eq!(buf.cursor().pos.y, LINE_ROW + 3, "setup: the last piece");
    buf
}

#[test]
fn a_height_grow_drops_the_blank_rows_that_bring_the_lines_first_row_back_into_view() {
    let mut buf = wrapped_line_over_blank_rows();

    let _ = buf.set_size(12, 5, 0);

    // The taller window starts one row below the line's first row; one of the
    // two blank rows goes, not both.
    assert_eq!(buf.rows().len(), LINE_ROW + 5, "exactly one row dropped");
    assert_eq!(
        buf.visible_window_start(0),
        LINE_ROW,
        "the line's first row is the top of the window"
    );
    assert_eq!(buf.cursor().pos.y, LINE_ROW + 3, "the cursor did not move");
    assert_eq!(row_text(&buf, LINE_ROW), "xxxxxxxxxxxx");
}

#[test]
fn the_line_start_walk_reads_compressed_rows_without_changing_the_count() {
    let mut buf = wrapped_line_over_blank_rows();
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let window_start = buf.visible_window_start(0);
    assert!(buf.compress_scrollback_block(0, window_start), "setup");
    assert!(
        buf.rows()[LINE_ROW].is_evicted() && buf.rows()[LINE_ROW + 1].is_evicted(),
        "setup: the line's first two rows are compressed"
    );

    // The walk crosses the compressed rows on its way to the line's first row.
    let _ = buf.set_size(12, 5, 0);

    assert_eq!(
        buf.rows().len(),
        LINE_ROW + 5,
        "the same single row dropped"
    );
    assert_eq!(buf.visible_window_start(0), LINE_ROW);
    assert_eq!(row_text(&buf, LINE_ROW), "xxxxxxxxxxxx", "content intact");
}

// ── order of the translation ─────────────────────────────────────────────

#[test]
fn a_narrowing_with_a_drop_records_the_reflow_then_the_cut() {
    let mut buf = prompt_over_long_lines(2);
    let old = |index: u64| RowNumber::new(buf.row_base().get() + index);
    let (first_long_row, kept_blank, dropped_a, dropped_b) = (old(13), old(18), old(19), old(20));

    let _ = buf.set_size(6, 10, 0);
    let remap = buf.take_reflow_remap().expect("a reflow and a cut");

    // The first long line (old row 13) is two rows after the reflow, which
    // renumbers: its first piece survives the cut.
    let moved = remap.map_start(first_long_row).expect("a kept row");
    assert!(buf.row_index_of(moved).is_some());
    // Two blank rows went, the last two of the old rows. The cut counts rows
    // as the reflow left them, so it only works when it comes after.
    assert_eq!(remap.follow_cell(dropped_a, 0), MappedCell::Gone);
    assert_eq!(remap.follow_cell(dropped_b, 0), MappedCell::Gone);
    let MappedCell::At(blank, _) = remap.follow_cell(kept_blank, 0) else {
        panic!("a blank row the resize did not need to drop is still there");
    };
    assert!(buf.row_index_of(blank).is_some());
}

// ── the saved cursor and the parked screen ───────────────────────────────

#[test]
fn a_saved_cursor_on_a_dropped_row_restores_onto_a_blank_row_below_the_prompt() {
    let mut buf = cleared_screen_with_history();
    buf.set_cursor_pos(Some(0), Some(4));
    buf.save_cursor();
    buf.set_cursor_pos(Some(6), Some(0));

    // Four rows high: six rows go, the saved one (screen row 4) among them.
    let _ = buf.set_size(12, 4, 0);
    assert_eq!(
        buf.visible_window_start(0),
        HISTORY_ROWS,
        "no history shown"
    );
    buf.restore_cursor();
    buf.insert_text(&text("Z"));

    let y = buf.cursor().pos.y;
    assert!(
        y > HISTORY_ROWS,
        "below the prompt, not on it or on history"
    );
    assert_eq!(row_text(&buf, y), "Z");
    assert_eq!(row_text(&buf, HISTORY_ROWS), "prompt");
    for index in 0..HISTORY_ROWS {
        assert!(row_text(&buf, index).starts_with("out"), "history intact");
    }
}

#[test]
fn a_saved_cursor_on_a_dropped_row_has_a_slot_inside_the_new_height() {
    let mut buf = cleared_screen_with_history();
    buf.set_cursor_pos(Some(0), Some(4));
    buf.save_cursor();
    buf.set_cursor_pos(Some(6), Some(0));

    let _ = buf.set_size(12, 4, 0);

    let slot = buf
        .saved_cursor
        .as_ref()
        .expect("a saved cursor")
        .cursor
        .pos;
    assert!(
        slot.y < 4,
        "the saved row ({}) is inside the screen",
        slot.y
    );
    buf.restore_cursor();
    assert!(
        buf.cursor().pos.y > buf.visible_window_start(0),
        "DECRC lands below the prompt, not on it or on history"
    );
}

#[test]
fn a_saved_cursor_on_a_row_the_parked_primary_screen_drops_has_a_slot_inside_the_height() {
    let mut buf = cleared_screen_with_history();
    buf.set_cursor_pos(Some(0), Some(4));
    buf.save_cursor();
    buf.set_cursor_pos(Some(6), Some(0));

    buf.switch_to_alternate_cleared();
    let _ = buf.set_size(12, 4, 0);
    buf.switch_to_primary();

    let slot = buf
        .saved_cursor
        .as_ref()
        .expect("a saved cursor")
        .cursor
        .pos;
    assert!(
        slot.y < 4,
        "the saved row ({}) is inside the screen",
        slot.y
    );
    buf.restore_cursor();
    buf.insert_text(&text("Z"));
    let y = buf.cursor().pos.y;
    assert!(
        y > HISTORY_ROWS,
        "below the prompt, not on it or on history"
    );
    assert_eq!(row_text(&buf, y), "Z");
    assert_eq!(row_text(&buf, HISTORY_ROWS), "prompt");
}

#[test]
fn a_finished_block_ending_on_a_row_the_parked_screen_drops_is_clamped_not_cleared() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    buf.mark_prompt_row();
    let _ = buf.start_command_block(None, MarkerKey::freminal("blk"));
    let top = buf.cursor_row_number();
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(4));
    let _ = buf.finish_command_block(Some(0), &MarkerKey::freminal("blk"));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows().len(), 6, "setup");

    buf.switch_to_alternate();
    let _ = buf.set_size(10, 3, 0);

    let block = &buf.command_blocks()[0];
    assert_eq!(block.prompt_start_row, top);
    assert_eq!(
        block.end_row,
        Some(top.saturating_add(2)),
        "clamped to the last row the parked screen kept"
    );
}

#[test]
fn a_width_change_with_a_drop_on_the_parked_screen_clamps_a_blocks_end_too() {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    buf.mark_prompt_row();
    let _ = buf.start_command_block(None, MarkerKey::freminal("blk"));
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(4));
    let _ = buf.finish_command_block(Some(0), &MarkerKey::freminal("blk"));
    buf.set_cursor_pos(Some(0), Some(0));

    // The reflow renumbers the parked rows and the drop removes rows 3 to 5.
    buf.switch_to_alternate();
    let _ = buf.set_size(8, 3, 0);
    buf.switch_to_primary();

    assert_eq!(buf.rows().len(), 3, "setup: three rows dropped");
    let end = buf.command_blocks()[0].end_row;
    assert_eq!(
        end.and_then(|row| buf.row_index_of(row)),
        Some(2),
        "clamped to the last row that survived, not cleared"
    );
}

/// A 10x6 primary screen with one finished block whose command start, output
/// start and end lie on rows 3, 4 and 5, below the cursor on row 0.
fn block_with_boundaries_below_the_cursor() -> Buffer {
    let mut buf = Buffer::new(10, 6).with_scrollback_limit(50);
    buf.mark_prompt_row();
    let _ = buf.start_command_block(None, MarkerKey::freminal("blk"));
    buf.set_cursor_pos(Some(0), Some(5));
    buf.set_cursor_pos(Some(0), Some(3));
    buf.mark_command_start_row(&MarkerKey::freminal("blk"));
    buf.set_cursor_pos(Some(0), Some(4));
    buf.mark_output_start_row(&MarkerKey::freminal("blk"));
    buf.set_cursor_pos(Some(0), Some(5));
    let _ = buf.finish_command_block(Some(0), &MarkerKey::freminal("blk"));
    buf.set_cursor_pos(Some(0), Some(0));
    buf
}

/// Resize the parked primary screen of `buf` to `width` x 3, which drops rows
/// 3 to 5, and check every later boundary of the block ended up on row 2.
fn assert_parked_block_boundaries_clamped(width: usize) {
    let mut buf = block_with_boundaries_below_the_cursor();

    buf.switch_to_alternate();
    let _ = buf.set_size(width, 3, 0);
    buf.switch_to_primary();

    assert_eq!(buf.rows().len(), 3, "setup: three rows dropped");
    let block = &buf.command_blocks()[0];
    let index = |row: Option<RowNumber>| row.and_then(|row| buf.row_index_of(row));
    assert_eq!(index(block.command_start_row), Some(2), "command start");
    assert_eq!(index(block.output_start_row), Some(2), "output start");
    assert_eq!(index(block.end_row), Some(2), "end");
}

#[test]
fn a_parked_blocks_later_starts_on_dropped_rows_are_clamped_like_the_live_screen() {
    assert_parked_block_boundaries_clamped(10);
}

#[test]
fn a_parked_blocks_later_starts_are_clamped_through_a_width_change_too() {
    assert_parked_block_boundaries_clamped(8);
}

// ── what stays eligible ──────────────────────────────────────────────────

#[test]
fn a_coloured_row_at_the_bottom_stops_the_drop_even_when_rows_are_needed() {
    let mut buf = cleared_screen_with_history();
    buf.set_format(FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Red),
        ..FormatTag::default()
    });
    buf.set_cursor_pos(Some(0), Some(9));
    buf.erase_line();
    buf.set_format(FormatTag::default());
    buf.set_cursor_pos(Some(6), Some(0));

    let _ = buf.set_size(12, 6, 0);

    assert_eq!(
        buf.rows().len(),
        21,
        "nothing below the coloured row is blank"
    );
    assert_eq!(
        buf.cursor().pos.y,
        buf.visible_window_start(0),
        "the cursor is pulled onto the screen instead"
    );
}
