// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: change attributes over an extent (DECCARA).
//!
//! The grid is ten columns by five rows. A shape is one string per screen row:
//! `B` is a stored cell with the changed background, `.` any other stored cell,
//! `_` a column nothing is stored in.

use std::cell::Cell as Counter;

use freminal_common::{
    buffer_states::{
        attribute_change_extent::AttributeChangeExtent,
        cursor::StateColors,
        format_tag::FormatTag,
        modes::{declrmm::Declrmm, decom::Decom, irm::Irm},
        tchar::TChar,
        terminal_output::RectangleParams,
        text_sizing::{TextScale, TextSizing},
    },
    colors::TerminalColor,
};

use super::test_support::ascii_text as text;
use crate::{
    buffer::{Buffer, multicell::MulticellBlock},
    cell::Cell,
    row::Row,
};

use AttributeChangeExtent::{Rectangle, Stream};

const WIDTH: usize = 10;
const HEIGHT: usize = 5;

fn blue(tag: &mut FormatTag) {
    tag.colors = StateColors::default().with_background_color(TerminalColor::Blue);
}

fn is_blue(cell: &Cell) -> bool {
    cell.tag().colors.background_color == TerminalColor::Blue
}

/// Corners, 1-based as a DECCARA sends them.
const fn area(top: usize, left: usize, bottom: usize, right: usize) -> RectangleParams {
    RectangleParams {
        top: Some(top),
        left: Some(left),
        bottom: Some(bottom),
        right: Some(right),
    }
}

fn paint(buf: &mut Buffer, area: RectangleParams, extent: AttributeChangeExtent) {
    buf.change_attributes(area, extent, &blue);
}

/// Write ten characters on every screen row. The cursor is left home.
fn filled() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    fill_screen(&mut buf);
    buf
}

fn fill_screen(buf: &mut Buffer) {
    for y in 0..HEIGHT {
        buf.set_cursor_pos(Some(0), Some(y));
        buf.insert_text(&text("0123456789"));
    }
    buf.set_cursor_pos(Some(0), Some(0));
}

fn shape_of(buf: &Buffer, index: usize) -> String {
    (0..WIDTH)
        .map(
            |col| match buf.rows().get(index).and_then(|row| row.char_at(col)) {
                None => '_',
                Some(cell) if is_blue(cell) => 'B',
                Some(_) => '.',
            },
        )
        .collect()
}

/// The shape of every screen row of the live window.
fn shapes(buf: &Buffer) -> Vec<String> {
    let start = buf.visible_window_start(0);
    (start..start + HEIGHT).map(|i| shape_of(buf, i)).collect()
}

fn expect(buf: &Buffer, rows: [&str; HEIGHT]) {
    assert_eq!(shapes(buf), rows);
}

// ---------------------------------------------------------------------------
// Resolution of the corners
// ---------------------------------------------------------------------------

#[test]
fn default_corners_cover_the_whole_screen_as_a_rectangle() {
    let mut buf = filled();
    paint(&mut buf, RectangleParams::default(), Rectangle);
    expect(&buf, ["BBBBBBBBBB"; HEIGHT]);
}

#[test]
fn default_corners_cover_the_whole_screen_as_a_stream() {
    let mut buf = filled();
    paint(&mut buf, RectangleParams::default(), Stream);
    expect(&buf, ["BBBBBBBBBB"; HEIGHT]);
}

#[test]
fn a_zero_corner_is_the_default() {
    let mut buf = filled();
    paint(&mut buf, area(0, 0, 0, 0), Rectangle);
    expect(&buf, ["BBBBBBBBBB"; HEIGHT]);
}

#[test]
fn corners_past_the_screen_are_clamped_to_it() {
    let mut buf = filled();
    paint(
        &mut buf,
        area(4, usize::MAX, usize::MAX, usize::MAX),
        Rectangle,
    );
    expect(
        &buf,
        [
            "..........",
            "..........",
            "..........",
            ".........B",
            ".........B",
        ],
    );

    let mut buf = filled();
    paint(&mut buf, area(2, 8, 99, 99), Rectangle);
    expect(
        &buf,
        [
            "..........",
            ".......BBB",
            ".......BBB",
            ".......BBB",
            ".......BBB",
        ],
    );
}

fn origin_mode_buffer() -> Buffer {
    let mut buf = filled();
    buf.set_scroll_region(2, 4);
    buf.set_decom(Decom::OriginMode);
    buf
}

#[test]
fn under_origin_mode_defaults_are_the_corners_of_the_scroll_region() {
    let mut buf = origin_mode_buffer();
    paint(&mut buf, RectangleParams::default(), Rectangle);
    expect(
        &buf,
        [
            "..........",
            "BBBBBBBBBB",
            "BBBBBBBBBB",
            "BBBBBBBBBB",
            "..........",
        ],
    );
}

#[test]
fn under_origin_mode_rows_are_relative_to_the_top_margin_and_clamped_to_the_region() {
    let mut buf = origin_mode_buffer();
    // Row 2 of the region is screen row 2; row 99 clamps to the bottom margin.
    paint(&mut buf, area(2, 1, 99, 10), Rectangle);
    expect(
        &buf,
        [
            "..........",
            "..........",
            "BBBBBBBBBB",
            "BBBBBBBBBB",
            "..........",
        ],
    );
}

#[test]
fn under_origin_mode_with_margins_columns_are_relative_to_the_left_margin() {
    let mut buf = origin_mode_buffer();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 7);
    paint(&mut buf, RectangleParams::default(), Rectangle);
    expect(
        &buf,
        [
            "..........",
            "..BBBBB...",
            "..BBBBB...",
            "..BBBBB...",
            "..........",
        ],
    );

    let mut buf = origin_mode_buffer();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 7);
    paint(&mut buf, area(1, 2, 1, 99), Rectangle);
    expect(
        &buf,
        [
            "..........",
            "...BBBB...",
            "..........",
            "..........",
            "..........",
        ],
    );
}

#[test]
fn a_stream_under_origin_mode_wraps_at_the_screen_edges_not_the_margins() {
    let mut buf = origin_mode_buffer();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 7);
    paint(&mut buf, area(1, 2, 3, 2), Stream);
    expect(
        &buf,
        [
            "..........",
            "...BBBBBBB",
            "BBBBBBBBBB",
            "BBBB......",
            "..........",
        ],
    );
}

#[test]
fn margins_without_origin_mode_do_not_limit_the_rectangle() {
    let mut buf = filled();
    buf.set_scroll_region(2, 4);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 7);
    paint(&mut buf, RectangleParams::default(), Rectangle);
    expect(&buf, ["BBBBBBBBBB"; HEIGHT]);
}

#[test]
fn a_rectangle_with_its_top_below_its_bottom_changes_nothing() {
    for extent in [Rectangle, Stream] {
        let mut buf = filled();
        paint(&mut buf, area(4, 1, 2, 10), extent);
        expect(&buf, [".........."; HEIGHT]);
    }
}

#[test]
fn a_rectangle_with_its_left_right_of_its_right_changes_nothing() {
    let mut buf = filled();
    paint(&mut buf, area(1, 8, 5, 3), Rectangle);
    expect(&buf, [".........."; HEIGHT]);
}

#[test]
fn a_one_row_stream_with_its_left_right_of_its_right_changes_nothing() {
    let mut buf = filled();
    paint(&mut buf, area(2, 8, 2, 3), Stream);
    expect(&buf, [".........."; HEIGHT]);
}

// ---------------------------------------------------------------------------
// Shapes
// ---------------------------------------------------------------------------

#[test]
fn a_rectangle_on_one_row_is_the_columns_from_left_to_right() {
    let mut buf = filled();
    paint(&mut buf, area(3, 4, 3, 7), Rectangle);
    expect(
        &buf,
        [
            "..........",
            "..........",
            "...BBBB...",
            "..........",
            "..........",
        ],
    );
}

#[test]
fn a_stream_on_one_row_is_the_columns_from_left_to_right() {
    let mut buf = filled();
    paint(&mut buf, area(3, 4, 3, 7), Stream);
    expect(
        &buf,
        [
            "..........",
            "..........",
            "...BBBB...",
            "..........",
            "..........",
        ],
    );
}

#[test]
fn a_rectangle_is_the_same_columns_on_every_row() {
    let mut buf = filled();
    paint(&mut buf, area(2, 3, 4, 6), Rectangle);
    expect(
        &buf,
        [
            "..........",
            "..BBBB....",
            "..BBBB....",
            "..BBBB....",
            "..........",
        ],
    );
}

#[test]
fn a_stream_over_two_rows_is_the_end_of_the_first_and_the_start_of_the_second() {
    let mut buf = filled();
    paint(&mut buf, area(2, 4, 3, 6), Stream);
    expect(
        &buf,
        [
            "..........",
            "...BBBBBBB",
            "BBBBBB....",
            "..........",
            "..........",
        ],
    );
}

#[test]
fn a_stream_over_several_rows_takes_the_middle_rows_whole() {
    let mut buf = filled();
    paint(&mut buf, area(1, 3, 4, 6), Stream);
    expect(
        &buf,
        [
            "..BBBBBBBB",
            "BBBBBBBBBB",
            "BBBBBBBBBB",
            "BBBBBB....",
            "..........",
        ],
    );
}

/// VT510 DECCARA requires Pl <= Pr, and xterm's `validRect` rejects a
/// rectangle with left > right before the DECSACE extent is looked at.
#[test]
fn a_stream_over_several_rows_with_its_left_right_of_its_right_changes_nothing() {
    let mut buf = filled();
    paint(&mut buf, area(2, 7, 4, 3), Stream);
    expect(&buf, [".........."; HEIGHT]);
}

// ---------------------------------------------------------------------------
// Undrawn cells
// ---------------------------------------------------------------------------

fn sparse() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    buf.insert_text(&text("abc"));
    buf.set_cursor_pos(Some(0), Some(2));
    buf.insert_text(&text("0123456"));
    buf.set_cursor_pos(Some(0), Some(0));
    buf
}

#[test]
fn a_stream_skips_columns_where_nothing_was_drawn() {
    let mut buf = sparse();
    paint(&mut buf, RectangleParams::default(), Stream);
    expect(
        &buf,
        [
            "BBB_______",
            "__________",
            "BBBBBBB___",
            "__________",
            "__________",
        ],
    );
}

#[test]
fn a_rectangle_stores_blanks_where_nothing_was_drawn_and_changes_them() {
    let mut buf = sparse();
    paint(&mut buf, area(1, 2, 3, 6), Rectangle);
    expect(
        &buf,
        [
            ".BBBBB____",
            ".BBBBB____",
            ".BBBBB.___",
            "__________",
            "__________",
        ],
    );
}

#[test]
fn a_full_screen_rectangle_on_an_empty_screen_stores_at_most_the_screen_width_per_row() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    paint(&mut buf, RectangleParams::default(), Rectangle);
    assert_eq!(buf.rows().len(), HEIGHT);
    for row in buf.rows() {
        assert!(row.cells().len() <= WIDTH);
    }
    expect(&buf, ["BBBBBBBBBB"; HEIGHT]);

    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    paint(&mut buf, area(1, 1, usize::MAX, usize::MAX), Rectangle);
    for row in buf.rows() {
        assert!(row.cells().len() <= WIDTH);
    }
}

#[test]
fn a_rectangle_on_a_young_screen_makes_the_rows_it_needs_and_no_more() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    assert_eq!(buf.rows().len(), 1);
    paint(&mut buf, area(1, 1, 3, 4), Rectangle);
    assert_eq!(buf.rows().len(), 3);
    assert_eq!(shape_of(&buf, 2), "BBBB______");
}

#[test]
fn a_stream_on_a_young_screen_makes_no_rows() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    paint(&mut buf, RectangleParams::default(), Stream);
    assert_eq!(buf.rows().len(), 1);
    assert_eq!(buf.rows()[0].cells(), &[] as &[Cell]);
}

// ---------------------------------------------------------------------------
// Scrollback
// ---------------------------------------------------------------------------

fn with_scrollback() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    for i in 0..12 {
        buf.insert_text(&text(&format!("line {i:02}")));
        buf.handle_lf();
        buf.handle_cr();
    }
    buf
}

#[test]
fn only_rows_of_the_window_change_with_scrollback_present() {
    for extent in [Rectangle, Stream] {
        let mut buf = with_scrollback();
        let start = buf.visible_window_start(0);
        assert!(start > 0);
        let before: Vec<Vec<Cell>> = buf.rows()[..start]
            .iter()
            .map(|row| row.cells().to_vec())
            .collect();

        paint(&mut buf, RectangleParams::default(), extent);

        for (i, cells) in before.iter().enumerate() {
            assert_eq!(buf.rows()[i].cells(), cells.as_slice());
        }
        for i in start..start + HEIGHT {
            assert!(
                buf.rows()[i].cells().iter().all(is_blue),
                "{extent:?}: window row {i} changed whole"
            );
        }
    }
}

#[test]
fn coordinates_count_from_the_window_top_not_from_the_first_scrollback_row() {
    let mut buf = with_scrollback();
    paint(&mut buf, area(2, 1, 2, 10), Rectangle);
    let start = buf.visible_window_start(0);
    assert_eq!(shape_of(&buf, start + 1), "BBBBBBBBBB");
    assert!(!shapes(&buf)[0].contains('B'));
    assert!(!shape_of(&buf, 1).contains('B'));
}

// ---------------------------------------------------------------------------
// Wide glyphs
// ---------------------------------------------------------------------------

/// `a`, a wide glyph on columns 1 and 2, `b`, on row 0 of an otherwise empty
/// screen.
fn wide_row() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    let glyphs: Vec<TChar> = "a中b".chars().map(TChar::from).collect();
    buf.insert_text(&glyphs);
    buf.set_cursor_pos(Some(0), Some(0));
    buf
}

#[test]
fn a_wide_glyph_cut_at_the_left_edge_is_unchanged() {
    for extent in [Rectangle, Stream] {
        let mut buf = wide_row();
        // Columns 3.. (the continuation onward): the head is outside.
        paint(&mut buf, area(1, 3, 1, 4), extent);
        assert_eq!(&shape_of(&buf, 0)[..4], "...B", "{extent:?}");
        assert!(!is_blue(&buf.rows()[0].cells()[1]));
        assert!(!is_blue(&buf.rows()[0].cells()[2]));
    }
}

#[test]
fn a_wide_glyph_cut_at_the_right_edge_changes_head_and_continuation() {
    for extent in [Rectangle, Stream] {
        let mut buf = wide_row();
        // Columns 1..=2 would hold both; the range 1..=1 holds only the head.
        paint(&mut buf, area(1, 2, 1, 2), extent);
        assert_eq!(&shape_of(&buf, 0)[..4], ".BB.", "{extent:?}");
    }
}

#[test]
fn a_wide_glyph_inside_the_extent_changes_whole() {
    for extent in [Rectangle, Stream] {
        let mut buf = wide_row();
        paint(&mut buf, area(1, 1, 1, 4), extent);
        assert_eq!(&shape_of(&buf, 0)[..4], "BBBB", "{extent:?}");
    }
}

#[test]
fn a_wide_glyph_cut_by_a_stream_row_boundary_follows_its_head() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    buf.insert_text(&text("12345678"));
    buf.insert_text(&["中".chars().next().map(TChar::from).unwrap()]);
    buf.set_cursor_pos(Some(0), Some(0));
    // The stream's last row ends at column 8, the head's column.
    paint(&mut buf, area(1, 1, 1, 9), Stream);
    assert_eq!(shape_of(&buf, 0), "BBBBBBBBBB");
}

// ---------------------------------------------------------------------------
// Text sizing blocks
// ---------------------------------------------------------------------------

fn scaled2() -> TextSizing {
    TextSizing {
        scale: TextScale::new(2).unwrap(),
        ..TextSizing::default()
    }
}

fn block_x() -> MulticellBlock {
    MulticellBlock {
        text: TChar::Ascii(b'x'),
        width: 1,
        source: freminal_common::buffer_states::cell_width::WidthSource::Explicit,
    }
}

/// A block two columns wide and two rows tall at columns 2 and 3 of screen
/// rows 0 and 1, with ordinary text around it.
fn blocked() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    buf.insert_text(&text("ab"));
    buf.insert_multicells(scaled2(), &[block_x()], Irm::Replace);
    buf.insert_text(&text("cd"));
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_text(&text("ef"));
    buf.set_cursor_pos(Some(0), Some(0));
    buf
}

/// `(dy, changed)` of every block cell on the screen.
fn block_cells(buf: &Buffer) -> Vec<(u8, bool)> {
    buf.rows()
        .iter()
        .flat_map(Row::cells)
        .filter_map(|cell| cell.multicell().map(|g| (g.dy(), is_blue(cell))))
        .collect()
}

/// Whether a row of the block took the attribute change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RowChange {
    Changed,
    Unchanged,
}

/// The expected result for each of the block's two rows.
struct BlockRows {
    top: RowChange,
    bottom: RowChange,
}

impl BlockRows {
    const TOP_ONLY: Self = Self {
        top: RowChange::Changed,
        bottom: RowChange::Unchanged,
    };
    const BOTTOM_ONLY: Self = Self {
        top: RowChange::Unchanged,
        bottom: RowChange::Changed,
    };
    const BOTH: Self = Self {
        top: RowChange::Changed,
        bottom: RowChange::Changed,
    };
    const NEITHER: Self = Self {
        top: RowChange::Unchanged,
        bottom: RowChange::Unchanged,
    };
}

fn assert_block(buf: &Buffer, expected: &BlockRows) {
    let cells = block_cells(buf);
    assert_eq!(cells.len(), 4, "the block has four cells");
    for (dy, changed) in cells {
        let want = if dy == 0 {
            expected.top
        } else {
            expected.bottom
        };
        let got = if changed {
            RowChange::Changed
        } else {
            RowChange::Unchanged
        };
        assert_eq!(got, want, "dy {dy}");
    }
}

#[test]
fn a_block_is_cut_horizontally_by_the_rows_of_the_extent() {
    for extent in [Rectangle, Stream] {
        let mut buf = blocked();
        paint(&mut buf, area(1, 1, 1, 10), extent);
        assert_block(&buf, &BlockRows::TOP_ONLY);

        let mut buf = blocked();
        paint(&mut buf, area(2, 1, 2, 10), extent);
        assert_block(&buf, &BlockRows::BOTTOM_ONLY);
    }
}

#[test]
fn a_block_row_changes_when_its_leftmost_cell_is_in_the_extent() {
    for extent in [Rectangle, Stream] {
        let mut buf = blocked();
        // Column 3 (1-based) is the block's left cell; its right cell is
        // outside the extent and changes with it.
        paint(&mut buf, area(1, 3, 2, 3), extent);
        // A stream's first row runs to the screen edge and its last from
        // column 1 to column 3: both rows hold the block's left cell.
        assert_block(&buf, &BlockRows::BOTH);
    }
}

#[test]
fn a_block_row_is_unchanged_when_only_its_other_cells_are_in_the_extent() {
    for extent in [Rectangle, Stream] {
        let mut buf = blocked();
        paint(&mut buf, area(1, 4, 1, 4), extent);
        assert_block(&buf, &BlockRows::NEITHER);
    }
    // A stream's second row runs from the screen edge to its right corner:
    // columns 1 and 2 hold only text, so the block row below is untouched.
    let mut buf = blocked();
    paint(&mut buf, area(1, 4, 2, 2), Stream);
    assert_block(&buf, &BlockRows::NEITHER);
}

#[test]
fn a_block_keeps_the_per_row_result_through_reflow() {
    let mut buf = blocked();
    // The text on row 0 spans six columns, so every width below stays wide
    // enough that the row does not wrap.
    paint(&mut buf, area(1, 1, 1, 6), Rectangle);
    assert_block(&buf, &BlockRows::TOP_ONLY);

    for width in [12, 6, 8, WIDTH] {
        let _ = buf.set_size(width, HEIGHT, 0);
        assert_block(&buf, &BlockRows::TOP_ONLY);
    }
}

// ---------------------------------------------------------------------------
// What does not change
// ---------------------------------------------------------------------------

#[test]
fn the_cursor_wrap_state_text_and_current_format_do_not_change() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    let red = FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Red),
        ..FormatTag::default()
    };
    buf.set_format(red.clone());
    buf.insert_text(&text("0123456789"));
    let wrap = buf.wrap_state();
    let cursor = buf.cursor().clone();
    let texts: Vec<String> = buf
        .rows()
        .iter()
        .map(|row| {
            row.cells()
                .iter()
                .map(|cell| cell.into_utf8(buf.clusters()))
                .collect()
        })
        .collect();

    for extent in [Rectangle, Stream] {
        paint(&mut buf, RectangleParams::default(), extent);
        assert_eq!(buf.wrap_state(), wrap);
        assert_eq!(*buf.cursor(), cursor);
        assert_eq!(buf.current_tag, red);
        let after: Vec<String> = buf
            .rows()
            .iter()
            .map(|row| {
                row.cells()
                    .iter()
                    .map(|cell| cell.into_utf8(buf.clusters()))
                    .take(WIDTH)
                    .collect()
            })
            .collect();
        for (row, (before, after)) in texts.iter().zip(&after).enumerate() {
            assert!(after.starts_with(before.as_str()), "row {row} text");
        }
    }
}

#[test]
fn the_alternate_screen_changes_when_active_and_the_primary_does_not() {
    let mut buf = filled();
    buf.switch_to_alternate();
    fill_screen(&mut buf);
    paint(&mut buf, RectangleParams::default(), Rectangle);
    expect(&buf, ["BBBBBBBBBB"; HEIGHT]);

    buf.switch_to_primary();
    expect(&buf, [".........."; HEIGHT]);
}

// ---------------------------------------------------------------------------
// Damage
// ---------------------------------------------------------------------------

#[test]
fn only_the_touched_rows_get_a_new_epoch() {
    let mut buf = filled();
    let _ = buf.visible_as_tchars_and_tags(0);
    let before = buf.visible_row_epochs(0, 0).to_vec();

    paint(&mut buf, area(2, 1, 3, 10), Rectangle);
    let _ = buf.visible_as_tchars_and_tags(0);
    let after = buf.visible_row_epochs(0, 0).to_vec();

    assert_eq!(before.len(), HEIGHT);
    assert_eq!(after.len(), HEIGHT);
    for y in [0, 3, 4] {
        assert_eq!(after[y], before[y], "row {y} untouched keeps its epoch");
    }
    for y in [1, 2] {
        assert_ne!(after[y], before[y], "row {y} touched gets a new epoch");
    }
}

#[test]
fn a_change_that_alters_nothing_leaves_every_epoch_alone() {
    let mut buf = filled();
    let _ = buf.visible_as_tchars_and_tags(0);
    let before = buf.visible_row_epochs(0, 0).to_vec();

    buf.change_attributes(RectangleParams::default(), Rectangle, &|_| {});
    let _ = buf.visible_as_tchars_and_tags(0);
    assert_eq!(buf.visible_row_epochs(0, 0).to_vec(), before);
}

// ---------------------------------------------------------------------------
// The memo
// ---------------------------------------------------------------------------

fn bold_underlined(tag: &mut FormatTag) {
    tag.attributes
        .set_font_weight(freminal_common::buffer_states::fonts::FontWeight::Bold);
    blue(tag);
}

#[test]
fn a_run_of_equal_tags_costs_one_call() {
    let mut buf = filled();
    let calls = Counter::new(0usize);
    buf.change_attributes(RectangleParams::default(), Rectangle, &|tag| {
        calls.set(calls.get() + 1);
        blue(tag);
    });
    assert_eq!(calls.get(), 1);
    expect(&buf, ["BBBBBBBBBB"; HEIGHT]);
}

#[test]
fn the_memo_gives_the_same_result_as_calling_the_change_for_every_cell() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    let red = FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Red),
        ..FormatTag::default()
    };
    for y in 0..2 {
        buf.set_cursor_pos(Some(0), Some(y));
        buf.insert_text(&text("01234"));
        buf.set_format(red.clone());
        buf.insert_text(&text("56789"));
        buf.set_format(FormatTag::default());
    }

    let original: Vec<FormatTag> = buf
        .rows()
        .iter()
        .flat_map(|row| row.cells().iter().map(|cell| cell.tag().clone()))
        .collect();
    let expected: Vec<FormatTag> = original
        .iter()
        .map(|tag| {
            let mut tag = tag.clone();
            bold_underlined(&mut tag);
            tag
        })
        .collect();

    let calls = Counter::new(0usize);
    buf.change_attributes(RectangleParams::default(), Stream, &|tag| {
        calls.set(calls.get() + 1);
        bold_underlined(tag);
    });

    let actual: Vec<FormatTag> = buf
        .rows()
        .iter()
        .flat_map(|row| row.cells().iter().map(|cell| cell.tag().clone()))
        .collect();
    assert_eq!(actual, expected);
    // default, red, default, red: one call per run.
    assert_eq!(calls.get(), 4);
}

#[test]
fn a_memo_hit_across_the_two_default_forms_keeps_each_cells_own_span() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    let spanned = FormatTag {
        start: 5,
        end: 7,
        ..FormatTag::default()
    };
    buf.set_format(spanned);
    buf.insert_text(&text("01"));
    buf.set_format(FormatTag::default());
    buf.set_cursor_pos(Some(0), Some(0));

    let calls = Counter::new(0usize);
    buf.change_attributes(area(1, 1, 1, 4), Rectangle, &|tag| {
        calls.set(calls.get() + 1);
        blue(tag);
    });

    // The two written cells carry the span, the two stored blanks the default.
    // Their renditions are equal, so the change ran once.
    assert_eq!(calls.get(), 1);
    let stored = buf.rows()[0].cells();
    assert_eq!(stored.len(), 4);
    for (index, cell) in stored.iter().enumerate() {
        assert!(is_blue(cell), "cell {index}");
        let expected = if index < 2 {
            (5, 7)
        } else {
            (FormatTag::default().start, FormatTag::default().end)
        };
        assert_eq!((cell.tag().start, cell.tag().end), expected, "cell {index}");
    }
}

#[test]
fn a_change_that_alters_nothing_leaves_every_row_clean_across_memo_hits() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    let red = FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Red),
        ..FormatTag::default()
    };
    for y in 0..HEIGHT {
        buf.set_cursor_pos(Some(0), Some(y));
        buf.insert_text(&text("01234"));
        buf.set_format(red.clone());
        buf.insert_text(&text("56789"));
        buf.set_format(FormatTag::default());
    }
    let _ = buf.visible_as_tchars_and_tags(0);
    assert!(buf.rows().iter().all(|row| !row.dirty), "flatten cleans");

    for extent in [Rectangle, Stream] {
        buf.change_attributes(RectangleParams::default(), extent, &|_| {});
        for (index, row) in buf.rows().iter().enumerate() {
            assert!(!row.dirty, "row {index} stays clean ({extent:?})");
        }
    }
}

// ---------------------------------------------------------------------------
// Double-width rows
// ---------------------------------------------------------------------------

#[test]
fn a_rectangle_over_a_double_width_row_stays_well_formed() {
    use crate::row::LineWidth;

    let mut buf = filled();
    buf.set_cursor_pos(Some(0), Some(1));
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.set_cursor_pos(Some(0), Some(0));

    paint(&mut buf, RectangleParams::default(), Rectangle);

    let start = buf.visible_window_start(0);
    let row = &buf.rows()[start + 1];
    assert!(row.cells().len() <= WIDTH, "no more than the width stored");
    // The columns are storage columns: the visible half changes.
    for col in 0..WIDTH / 2 {
        assert!(is_blue(&row.cells()[col]), "visible column {col}");
    }
    assert_eq!(shapes(&buf)[1], "BBBBBBBBBB");

    let (chars, tags, _, _) = buf.visible_as_tchars_and_tags(0);
    assert_ne!(chars.len(), 0);
    assert_ne!(tags.len(), 0);

    for width in [6, 14, WIDTH] {
        let _ = buf.set_size(width, HEIGHT, 0);
        let (chars, tags, _, _) = buf.visible_as_tchars_and_tags(0);
        assert_ne!(chars.len(), 0, "width {width}");
        assert_ne!(tags.len(), 0, "width {width}");
    }
}

#[test]
fn under_origin_mode_a_corner_too_large_for_the_origin_area_is_its_last_row_and_column() {
    let big = Some(usize::MAX);
    for extent in [Rectangle, Stream] {
        // A region of rows 2 to 4 and margins of columns 3 to 8 (1-based):
        // neither starts at the screen's first row or column.
        let mut buf = filled();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8);
        buf.set_scroll_region(2, 4);
        buf.set_decom(Decom::OriginMode);

        // Every corner past the area: a single cell at its bottom right.
        let corners = RectangleParams {
            top: big,
            left: big,
            bottom: big,
            right: big,
        };
        paint(&mut buf, corners, extent);
        expect(
            &buf,
            [
                "..........",
                "..........",
                "..........",
                ".......B..",
                "..........",
            ],
        );

        // Only the bottom and right past the area: the whole area.
        let mut buf = filled();
        buf.set_declrmm(Declrmm::Enabled);
        buf.set_left_right_margins(3, 8);
        buf.set_scroll_region(2, 4);
        buf.set_decom(Decom::OriginMode);
        let corners = RectangleParams {
            top: Some(1),
            left: Some(1),
            bottom: big,
            right: big,
        };
        paint(&mut buf, corners, Rectangle);
        expect(
            &buf,
            [
                "..........",
                "..BBBBBB..",
                "..BBBBBB..",
                "..BBBBBB..",
                "..........",
            ],
        );
    }
}
