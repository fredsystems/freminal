// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: which erases end a row's soft wrap, and what every reader of the
//! wrap then sees.
//!
//! A wrap of row R is recorded on row R + 1 (`RowJoin::ContinueLogicalLine`),
//! so ending it gives row R + 1 `RowJoin::NewLogicalLine`.

use freminal_common::{
    buffer_states::{
        cell_width::WidthSource,
        cursor::StateColors,
        format_tag::FormatTag,
        modes::{
            declrmm::Declrmm, irm::Irm, reverse_wrap_around::ReverseWrapAround,
            xt_rev_wrap2::XtRevWrap2,
        },
        tchar::TChar,
        text_sizing::{MulticellGeometry, TextScale, TextSizing},
    },
    colors::TerminalColor,
};

use crate::{
    buffer::{Buffer, MulticellBlock, RestoreOutcome},
    row::{LineWidth, RowJoin, RowOrigin},
};

const WIDTH: usize = 10;

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(TChar::from).collect()
}

/// A 10x4 buffer holding `s` written from the top left.
fn written(s: &str) -> Buffer {
    let mut buf = Buffer::new(WIDTH, 4).with_scrollback_limit(100);
    buf.insert_text(&text(s));
    buf
}

/// `abcdefghij` on row 0, wrapped onto `klm` on row 1.
fn wrapped() -> Buffer {
    let buf = written("abcdefghijklm");
    assert_eq!(
        buf.rows()[1].join,
        RowJoin::ContinueLogicalLine,
        "setup: row 0 wraps"
    );
    assert!(buf.rows()[0].wrap_column().is_some(), "setup");
    buf
}

fn cursor(buf: &mut Buffer, x: usize, y: usize) {
    buf.set_cursor_pos(Some(x), Some(y));
}

fn assert_wrap_ended(buf: &Buffer, row: usize, case: &str) {
    let below = &buf.rows()[row + 1];
    assert_eq!(below.join, RowJoin::NewLogicalLine, "{case}: join");
    assert_eq!(below.origin, RowOrigin::HardBreak, "{case}: origin");
    assert_eq!(buf.rows()[row].wrap_column(), None, "{case}: wrap column");
}

fn assert_wrap_kept(buf: &Buffer, row: usize, case: &str) {
    let below = &buf.rows()[row + 1];
    assert_eq!(below.join, RowJoin::ContinueLogicalLine, "{case}: join");
    assert_eq!(below.origin, RowOrigin::SoftWrap, "{case}: origin");
}

type Erase = fn(&mut Buffer);

type Setup = fn() -> Buffer;

#[test]
fn ech_el_and_dch_end_the_wrap_of_the_cursor_row() {
    let cases: [(&str, usize, Erase); 7] = [
        ("ECH 1 mid-row", 4, |b| b.erase_chars(1)),
        ("EL 0 mid-row", 4, Buffer::erase_line_to_end),
        ("EL 0 from column 0", 0, Buffer::erase_line_to_end),
        ("EL 2", 4, Buffer::erase_line),
        (
            "EL 1 on the last column",
            9,
            Buffer::erase_line_to_beginning,
        ),
        ("DCH 1 mid-row", 4, |b| b.delete_chars(1)),
        ("DCH past the end of the row", 9, |b| b.delete_chars(99)),
    ];
    for (case, column, erase) in cases {
        let mut buf = wrapped();
        cursor(&mut buf, column, 0);
        erase(&mut buf);
        assert_wrap_ended(&buf, 0, case);
    }
}

#[test]
fn dch_inside_the_margins_ends_the_wrap() {
    let mut buf = wrapped();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 6);
    cursor(&mut buf, 3, 0);
    buf.delete_chars(1);
    assert_wrap_ended(&buf, 0, "DCH inside the margins");
}

#[test]
fn el_1_leaving_the_last_letter_keeps_the_wrap() {
    let mut buf = wrapped();
    cursor(&mut buf, 8, 0);
    buf.erase_line_to_beginning();
    assert_wrap_kept(&buf, 0, "EL 1 at column 8");
}

#[test]
fn el_1_ending_on_a_wide_head_blanks_its_filler_and_ends_the_wrap() {
    // The glyph's head is on column 8 and its filler on column 9, so erasing
    // up to the head blanks both and leaves no text.
    let mut buf = written("abcdefgh\u{4e2d}klm");
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
    cursor(&mut buf, 8, 0);
    buf.erase_line_to_beginning();
    assert_wrap_ended(&buf, 0, "EL 1 on the head");
}

/// `prefix`, one text sizing block of `scale` and `width`, then `after`, which
/// fills the first row and wraps `klm` onto the second.
fn wrapped_with_block(prefix: &str, scale: u8, width: u8, after: &str) -> Buffer {
    let mut buf = written(prefix);
    buf.insert_multicells(
        TextSizing {
            scale: TextScale::new(scale).expect("a valid scale"),
            ..TextSizing::default()
        },
        &[MulticellBlock {
            text: TChar::Ascii(b'x'),
            width,
            source: WidthSource::Explicit,
        }],
        Irm::Replace,
    );
    buf.insert_text(&text(after));
    buf.insert_text(&text("klm"));
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
    buf
}

#[test]
fn el_1_on_a_block_counts_the_whole_block_it_blanks() {
    // (case, prefix, scale, width, after, cursor column, ends the wrap)
    let cases = [
        ("block on columns 8-9", "abcdefgh", 1, 2, "", 8, true),
        ("tall block on columns 8-9", "abcdefgh", 2, 1, "", 8, true),
        ("block on columns 7-8", "abcdefg", 1, 2, "j", 7, false),
        ("tall block on columns 7-8", "abcdefg", 2, 1, "j", 7, false),
    ];
    for (case, prefix, scale, width, after, column, ends) in cases {
        let mut buf = wrapped_with_block(prefix, scale, width, after);
        cursor(&mut buf, column, 0);
        assert!(
            buf.rows()[0].resolve_cell(column).multicell().is_some(),
            "setup {case}: the cursor is on the block"
        );
        buf.erase_line_to_beginning();
        if ends {
            assert_wrap_ended(&buf, 0, case);
        } else {
            assert_wrap_kept(&buf, 0, case);
        }
    }
}

#[test]
fn erasing_a_tall_block_from_its_lower_row_keeps_the_wrap_of_the_row_above() {
    // The block fills columns 8 and 9 of rows 0 and 1, and row 0 wraps onto
    // row 1.
    let mut buf = wrapped_with_block("abcdefgh", 2, 1, "");
    assert!(buf.rows()[0].resolve_cell(9).multicell().is_some(), "setup");
    assert!(buf.rows()[1].resolve_cell(9).multicell().is_some(), "setup");

    cursor(&mut buf, 0, 1);
    buf.erase_line();

    assert_eq!(buf.rows()[0].resolve_cell(8).multicell(), None);
    assert_eq!(buf.rows()[0].resolve_cell(9).multicell(), None);
    assert_wrap_kept(&buf, 0, "the block's upper row");
}

#[test]
fn erasing_a_tall_block_short_of_the_edge_keeps_the_wrap_of_the_row_above() {
    // The block fills columns 7 and 8; `j` on column 9 fills the row.
    let mut buf = wrapped_with_block("abcdefg", 2, 1, "j");
    cursor(&mut buf, 7, 1);
    buf.erase_chars(1);

    assert_eq!(buf.rows()[0].resolve_cell(7).multicell(), None);
    assert_wrap_kept(&buf, 0, "a block one column short of the edge");
}

#[test]
fn erasing_a_block_from_the_screen_keeps_the_wrap_of_its_row_in_the_scrollback() {
    let mut buf = wrapped_with_block("abcdefgh", 2, 1, "");
    // Scroll row 0 into the scrollback of the four-row screen.
    cursor(&mut buf, 0, 3);
    buf.handle_lf();
    assert_eq!(buf.visible_window_start(0), 1, "setup");

    cursor(&mut buf, 8, 0);
    buf.erase_chars(1);

    assert_eq!(buf.rows()[0].resolve_cell(9).multicell(), None);
    assert_wrap_kept(&buf, 0, "the scrollback row");
}

#[test]
fn ich_tearing_a_tall_block_from_its_lower_row_keeps_the_wrap_of_the_row_above() {
    let mut buf = wrapped_with_block("abcdefgh", 2, 1, "");
    cursor(&mut buf, 0, 1);
    buf.insert_spaces(1);

    assert_eq!(buf.rows()[0].resolve_cell(9).multicell(), None);
    assert_wrap_kept(&buf, 0, "the block's upper row");
}

#[test]
fn writing_over_a_tall_block_keeps_the_wrap_of_its_upper_row() {
    // The block's top-left cell is erased with it by a write; any other cell of
    // its top row turns it into spaces. Both take apart the lower row too.
    for column in [8, 9] {
        let mut buf = wrapped_with_block("abcdefgh", 2, 1, "");
        cursor(&mut buf, column, 0);
        buf.insert_text(&text("z"));

        assert_eq!(buf.rows()[1].resolve_cell(9).multicell(), None, "torn");
        assert_wrap_kept(&buf, 0, "a text write");
    }
}

#[test]
fn printing_on_a_blocks_lower_row_skips_it_and_keeps_the_wrap() {
    let mut buf = wrapped_with_block("abcdefgh", 2, 1, "");
    cursor(&mut buf, 8, 1);
    buf.insert_text(&text("z"));

    assert!(buf.rows()[0].resolve_cell(9).multicell().is_some(), "whole");
    assert_wrap_kept(&buf, 0, "a text write");
}

#[test]
fn drawing_a_block_in_insert_mode_over_a_tall_one_keeps_the_wrap() {
    let mut buf = wrapped_with_block("abcdefgh", 2, 1, "");
    cursor(&mut buf, 3, 1);
    buf.insert_multicells(
        TextSizing::default(),
        &[MulticellBlock {
            text: TChar::Ascii(b'y'),
            width: 2,
            source: WidthSource::Explicit,
        }],
        Irm::Insert,
    );

    assert_eq!(buf.rows()[0].resolve_cell(9).multicell(), None, "torn");
    assert_wrap_kept(&buf, 0, "a block written in insert mode");
}

#[test]
fn a_line_delete_tearing_a_block_at_the_region_edge_keeps_the_wrap_above() {
    // Rows 1 and 2 hold the block; row 1 wraps onto row 2.
    let mut buf = Buffer::new(WIDTH, 4);
    cursor(&mut buf, 0, 1);
    buf.insert_text(&text("abcdefgh"));
    buf.insert_multicells(
        TextSizing {
            scale: TextScale::new(2).expect("a valid scale"),
            ..TextSizing::default()
        },
        &[MulticellBlock {
            text: TChar::Ascii(b'x'),
            width: 1,
            source: WidthSource::Explicit,
        }],
        Irm::Replace,
    );
    buf.insert_text(&text("klm"));
    assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine, "setup");

    // Delete the block's lower row: the block is torn at the region's edge.
    cursor(&mut buf, 0, 2);
    buf.delete_lines(1);

    assert_eq!(buf.rows()[1].resolve_cell(9).multicell(), None);
    // The slot below the region's top keeps its join, as for any line delete.
    assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);
}

#[test]
fn an_unscroll_dropping_a_block_row_keeps_the_wrap_above() {
    // The block covers screen rows 1 and 2, inside a region that ends on
    // row 2, with one row below the region.
    let mut buf = Buffer::new(WIDTH, 4).with_scrollback_limit(100);
    for _ in 0..4 {
        buf.handle_lf();
    }
    cursor(&mut buf, 0, 1);
    buf.insert_text(&text("abcdefgh"));
    buf.insert_multicells(
        TextSizing {
            scale: TextScale::new(2).expect("a valid scale"),
            ..TextSizing::default()
        },
        &[MulticellBlock {
            text: TChar::Ascii(b'x'),
            width: 1,
            source: WidthSource::Explicit,
        }],
        Irm::Replace,
    );
    buf.insert_text(&text("klm"));
    let top = buf.visible_window_start(0);
    assert!(top > 0, "setup: scrollback to restore from");
    assert_eq!(
        buf.rows()[top + 2].join,
        RowJoin::ContinueLogicalLine,
        "setup"
    );

    // The block's lower row is removed to make room for the restored one.
    buf.set_scroll_region(1, 3);
    buf.unscroll_n(1);

    let upper = buf.visible_window_start(0) + 2;
    assert_eq!(buf.rows()[upper].resolve_cell(9).multicell(), None, "torn");
    assert_wrap_kept(&buf, upper, "the block's upper row");
}

#[test]
fn el_1_on_a_double_width_row_reaches_the_end_at_half_the_width() {
    for (column, ends) in [(3, false), (4, true)] {
        let mut buf = Buffer::new(WIDTH, 4);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        buf.insert_text(&text("abcdefgh"));
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
        cursor(&mut buf, column, 0);
        buf.erase_line_to_beginning();
        if ends {
            assert_wrap_ended(&buf, 0, "EL 1 at the halved width");
        } else {
            assert_wrap_kept(&buf, 0, "EL 1 short of the halved width");
        }
    }
}

#[test]
fn inserting_and_the_alignment_test_keep_the_wrap() {
    let cases: [(&str, Erase); 2] = [
        ("ICH", |b| b.insert_spaces(3)),
        ("DECALN", Buffer::screen_alignment_test),
    ];
    for (case, operation) in cases {
        let mut buf = wrapped();
        cursor(&mut buf, 4, 0);
        operation(&mut buf);
        assert_wrap_kept(&buf, 0, case);
    }
}

#[test]
fn an_ech_of_no_cells_keeps_the_wrap() {
    let mut buf = wrapped();
    cursor(&mut buf, 4, 0);
    buf.erase_chars(0);
    assert_wrap_kept(&buf, 0, "ECH 0");
}

#[test]
fn dch_outside_the_left_and_right_margins_keeps_the_wrap() {
    let mut buf = wrapped();
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 6);
    cursor(&mut buf, 8, 0);
    buf.delete_chars(1);
    assert_wrap_kept(&buf, 0, "DCH outside the margins");
}

#[test]
fn erasing_the_middle_row_keeps_it_joined_above_and_ends_it_below() {
    let mut buf = written("abcdefghijklmnopqrstuvwxy");
    cursor(&mut buf, 0, 1);
    buf.erase_line();
    assert_wrap_kept(&buf, 0, "the row above the erased one");
    assert_wrap_ended(&buf, 1, "the erased row");
}

#[test]
fn erasing_the_last_retained_row_adds_no_row() {
    let erases: [Erase; 5] = [
        |b| b.erase_chars(2),
        Buffer::erase_line_to_end,
        Buffer::erase_line_to_beginning,
        Buffer::erase_line,
        |b| b.delete_chars(2),
    ];
    for erase in erases {
        let mut buf = written("abc");
        let rows = buf.rows().len();
        cursor(&mut buf, 9, rows - 1);
        erase(&mut buf);
        assert_eq!(buf.rows().len(), rows);
    }
}

#[test]
fn a_print_after_el_2_with_a_pending_wrap_wraps_and_marks_the_next_row_again() {
    let mut buf = written("abcdefghijklm");
    cursor(&mut buf, 0, 0);
    buf.insert_text(&text("ABCDEFGHIJ"));
    buf.erase_line();
    assert_wrap_ended(&buf, 0, "EL 2 with a pending wrap");

    buf.insert_text(&text("z"));

    assert_wrap_kept(&buf, 0, "the pending wrap still wrapped");
    assert_eq!(buf.rows()[0].wrap_column(), Some(WIDTH - 1));
    assert_eq!(buf.cursor().pos.y, 1);
}

#[test]
fn reverse_wrap_steps_back_onto_an_erased_row_only_while_it_still_wraps() {
    let cases: [(&str, usize, Erase, (usize, usize)); 2] = [
        ("EL 2", 0, Buffer::erase_line, (0, 1)),
        (
            "EL 1 leaving text",
            4,
            Buffer::erase_line_to_beginning,
            (WIDTH - 1, 0),
        ),
    ];
    for (case, column, erase, expected) in cases {
        let mut buf = wrapped();
        cursor(&mut buf, column, 0);
        erase(&mut buf);
        cursor(&mut buf, 0, 1);
        buf.handle_backspace(ReverseWrapAround::WrapAround, XtRevWrap2::Disabled);
        let position = buf.cursor_screen_pos();
        assert_eq!((position.x, position.y), expected, "{case}");
    }
}

#[test]
fn a_line_selection_and_a_copy_stop_at_an_erased_tail() {
    let mut buf = wrapped();
    cursor(&mut buf, 6, 0);
    buf.erase_line_to_end();

    let line = buf
        .resolve_line_around(buf.row_number_at(0))
        .expect("row 0 is retained");
    assert_eq!(line.start.row, buf.row_number_at(0));
    assert_eq!((line.end.row, line.end.col), (buf.row_number_at(0), 5));
    assert_eq!(
        buf.extract_text(buf.row_number_at(0), 0, buf.row_number_at(1), WIDTH - 1),
        "abcdef\nklm"
    );
}

/// A text sizing block of `scale` and `width`, written at the cursor.
fn insert_block(buf: &mut Buffer, scale: u8, width: u8) {
    buf.insert_multicells(
        TextSizing {
            scale: TextScale::new(scale).expect("a valid scale"),
            ..TextSizing::default()
        },
        &[MulticellBlock {
            text: TChar::Ascii(b'x'),
            width,
            source: WidthSource::Explicit,
        }],
        Irm::Replace,
    );
}

/// EL 0 at `column` of row 0, which must have wrapped, and whether it then
/// still does.
fn el_0_keeps(mut buf: Buffer, column: usize) -> bool {
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
    cursor(&mut buf, column, 0);
    buf.erase_line_to_end();
    buf.rows()[1].join == RowJoin::ContinueLogicalLine
}

#[test]
fn el_0_keeps_the_wrap_only_over_a_gap_the_next_wide_glyph_left() {
    // (case, text, cursor column, kept)
    let cases = [
        (
            "one column before a wide glyph",
            "abcdefghi\u{4e2d}",
            9,
            true,
        ),
        (
            "over text before a wide glyph",
            "abcdefghij\u{4e2d}",
            9,
            true,
        ),
        (
            "two columns before a wide glyph",
            "abcdefghi\u{4e2d}",
            8,
            false,
        ),
        ("one column before a narrow one", "abcdefghijk", 9, false),
        ("from column 0", "abcdefghi\u{4e2d}", 0, false),
    ];
    for (case, line, column, kept) in cases {
        assert_eq!(el_0_keeps(written(line), column), kept, "{case}");
    }
}

#[test]
fn el_0_counts_the_columns_a_block_starting_the_next_row_needs() {
    // (scale, cursor column, kept): a block of `scale` columns does not fit in
    // the one column left and moves to the next row.
    let cases = [(2, 9, true), (2, 8, false), (3, 8, true), (3, 7, false)];
    for (scale, column, kept) in cases {
        let mut buf = written("abcdefghi");
        insert_block(&mut buf, scale, 1);
        assert_eq!(
            el_0_keeps(buf, column),
            kept,
            "scale {scale} from column {column}"
        );
    }
}

#[test]
fn el_0_on_the_second_column_of_a_block_blanks_both() {
    // A block on columns 8 and 9, and a wide glyph wrapped after it.
    let mut buf = written("abcdefgh");
    insert_block(&mut buf, 1, 2);
    buf.insert_text(&text("\u{4e2d}"));
    assert!(buf.rows()[0].resolve_cell(9).multicell().is_some(), "setup");

    assert!(!el_0_keeps(buf, 9));
}

#[test]
fn el_0_over_a_gap_keeps_the_wrap_even_where_it_erases_a_tall_block() {
    // A two-column block ends row 0 and a three-column one starts row 1, so
    // the two columns EL 0 names are a gap the second block could have left.
    let mut buf = written("abcdefgh");
    insert_block(&mut buf, 2, 1);
    insert_block(&mut buf, 3, 1);
    assert!(buf.rows()[0].resolve_cell(9).multicell().is_some(), "setup");

    assert!(el_0_keeps(buf, 8));
}

#[test]
fn el_0_over_blank_columns_keeps_the_wrap() {
    // A row wrapped at a right margin, so nothing is stored right of it.
    let at_a_margin = || {
        let mut buf = Buffer::new(WIDTH, 4);
        set_narrow_margins(&mut buf);
        buf.insert_text(&text("abcdefg"));
        buf.set_declrmm(Declrmm::Disabled);
        assert_eq!(buf.rows()[0].cells().len(), 6, "setup");
        buf
    };
    for column in [6, 9] {
        assert!(el_0_keeps(at_a_margin(), column), "nothing at {column}");
    }

    // Spaces written in a background colour.
    let mut buf = written("abcdef");
    let blue = FormatTag {
        colors: StateColors::default().with_background_color(TerminalColor::Blue),
        ..FormatTag::default()
    };
    buf.set_format(blue);
    buf.insert_text(&text("    "));
    buf.set_format(FormatTag::default());
    buf.insert_text(&text("klm"));
    assert_eq!(buf.rows()[0].cells().len(), WIDTH, "setup");
    assert!(el_0_keeps(buf, 6), "coloured blanks");
}

#[test]
fn el_0_from_column_0_ends_the_wrap_of_a_row_left_blank() {
    assert!(!el_0_keeps(written("          klm"), 0));
}

#[test]
fn el_0_over_one_letter_ends_the_wrap() {
    assert!(!el_0_keeps(written("      g   klm"), 6));
}

#[test]
fn el_0_on_the_second_half_of_a_wide_glyph_at_column_0_ends_the_wrap() {
    let buf = written("\u{4e2d}        klm");
    assert!(buf.rows()[0].resolve_cell(1).is_continuation(), "setup");

    assert!(!el_0_keeps(buf, 1));
}

/// Under margins from column 3, `abcdef` over old text and then a block three
/// columns wide, which does not fit in the two columns left and starts the
/// next row at the margin.
fn wrapped_before_a_block_at_a_left_margin(left_of_the_margin: &str) -> Buffer {
    let mut buf = Buffer::new(WIDTH, 5);
    set_margins(&mut buf, 3, WIDTH);
    cursor(&mut buf, 0, 1);
    buf.insert_text(&text(left_of_the_margin));
    cursor(&mut buf, 2, 0);
    buf.insert_text(&text("zzzzzzzz"));
    cursor(&mut buf, 2, 0);
    buf.insert_text(&text("abcdef"));
    insert_block(&mut buf, 3, 1);
    assert!(buf.rows()[1].resolve_cell(2).multicell().is_some(), "setup");
    buf
}

#[test]
fn el_0_finds_a_block_that_did_not_fit_at_a_left_margin() {
    for left_of_the_margin in ["", "P"] {
        let buf = wrapped_before_a_block_at_a_left_margin(left_of_the_margin);
        assert!(el_0_keeps(buf, 8), "{left_of_the_margin:?} left of it");
    }
    // Three columns are what the block needs, so they were no gap for it.
    assert!(!el_0_keeps(wrapped_before_a_block_at_a_left_margin(""), 7));
}

/// `abcdef` wrapped at a right margin on column 5, the margins off again and
/// `x` written on column 6.
fn wrapped_at_a_margin_with_text_right_of_it() -> Buffer {
    let mut buf = Buffer::new(WIDTH, 4);
    set_narrow_margins(&mut buf);
    buf.insert_text(&text("abcdefg"));
    buf.set_declrmm(Declrmm::Disabled);
    cursor(&mut buf, 6, 0);
    buf.insert_text(&text("x"));
    assert_eq!(buf.rows()[0].wrap_column(), Some(5), "setup");
    buf
}

#[test]
fn el_0_counts_text_only_up_to_the_column_the_row_wrapped_at() {
    assert!(!el_0_keeps(wrapped_at_a_margin_with_text_right_of_it(), 5));
    assert!(el_0_keeps(wrapped_at_a_margin_with_text_right_of_it(), 6));
}

#[test]
fn el_0_over_a_blocks_top_row_at_the_end_of_a_row_ends_the_wrap() {
    let mut buf = written("abcdefgh");
    insert_block(&mut buf, 2, 1);
    buf.insert_text(&text("klm"));

    assert!(!el_0_keeps(buf, 8));
}

/// A block on columns 8 and 9 of rows 0 and 1, and `abcdefghij` written from
/// the start of row 1, which wraps before the block's lower row.
fn wrapped_before_a_blocks_lower_row() -> Buffer {
    let mut buf = Buffer::new(WIDTH, 4);
    cursor(&mut buf, 8, 0);
    insert_block(&mut buf, 2, 1);
    cursor(&mut buf, 0, 1);
    buf.insert_text(&text("abcdefghij"));
    assert_joined(&buf, 1, "setup");
    buf
}

#[test]
fn el_0_over_a_blocks_lower_row_at_the_end_of_a_row_keeps_the_wrap() {
    let mut buf = wrapped_before_a_blocks_lower_row();
    cursor(&mut buf, 8, 1);
    buf.erase_line_to_end();

    assert_eq!(buf.rows()[1].resolve_cell(8).multicell(), None, "erased");
    assert_wrap_kept(&buf, 1, "EL 0 over the lower row");
}

#[test]
fn el_1_leaving_only_a_blocks_lower_row_keeps_the_wrap() {
    let mut buf = wrapped_before_a_blocks_lower_row();
    cursor(&mut buf, 7, 1);
    buf.erase_line_to_beginning();

    assert!(buf.rows()[1].resolve_cell(8).multicell().is_some(), "left");
    assert_wrap_kept(&buf, 1, "EL 1 short of the block");
}

#[test]
fn el_0_on_a_double_width_row_measures_the_gap_from_half_the_width() {
    for (column, kept) in [(4, true), (3, false)] {
        let mut buf = Buffer::new(WIDTH, 4);
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        buf.insert_text(&text("abcd\u{4e2d}"));
        assert_eq!(el_0_keeps(buf, column), kept, "column {column}");
    }
}

#[test]
fn el_0_past_the_end_of_a_double_width_row_keeps_the_wrap() {
    // A double-width row wraps after column 4, so these erases blank none of
    // the line, whether or not older text is stored right of it.
    for older in ["", "0123456789"] {
        for column in [5, 6, 7] {
            let mut buf = written(older);
            cursor(&mut buf, 0, 0);
            buf.set_cursor_line_width(LineWidth::DoubleWidth);
            buf.insert_text(&text("abcdefg"));
            assert!(el_0_keeps(buf, column), "{older:?} at column {column}");
        }
    }
}

#[test]
fn el_0_on_the_second_half_of_a_wide_glyph_at_the_edge_ends_the_wrap() {
    // The erase takes the whole glyph, two columns, which is what the next
    // one needs.
    let buf = written("abcdefgh\u{4e2d}\u{4e2d}");
    assert_eq!(
        buf.rows()[0].resolve_cell(8).tchar(),
        &TChar::from('\u{4e2d}')
    );

    assert!(!el_0_keeps(buf, 9));
}

#[test]
fn el_0_from_column_0_ends_the_wrap_even_before_a_block_wider_than_the_row() {
    // A double-width row wraps at column 5, and the block after it is six
    // columns wide.
    let mut buf = Buffer::new(WIDTH, 8);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    buf.insert_text(&text("abcdef"));
    cursor(&mut buf, 0, 1);
    insert_block(&mut buf, 6, 1);

    assert!(!el_0_keeps(buf, 0));
}

/// The URL strings of the visible window's tags.
fn urls(tags: &[FormatTag], url_indices: &[usize]) -> Vec<String> {
    url_indices
        .iter()
        .filter_map(|&index| tags[index].url.as_ref().map(|url| url.url.clone()))
        .collect()
}

#[test]
fn a_wrapped_url_is_not_grouped_after_an_erase_of_its_first_row() {
    let url = "https://example.com/a/long/path";
    let mut buf = Buffer::new(20, 4);
    buf.insert_text(&text(&format!("see {url}")));
    let (_, tags, _, url_indices) = buf.visible_as_tchars_and_tags(0);
    assert!(
        urls(&tags, &url_indices)
            .iter()
            .all(|found| found.as_str() == url),
        "setup: one URL over both rows"
    );
    assert!(!url_indices.is_empty(), "setup");

    // Blank the `s` of `see`: the URL's first part is untouched.
    cursor(&mut buf, 0, 0);
    buf.erase_chars(1);
    let incremental = buf.visible_as_tchars_and_tags(0);
    let full = buf.visible_as_tchars_and_tags_full_merge(0);

    assert_eq!(incremental, full);
    assert_eq!(
        urls(&incremental.1, &incremental.3),
        vec!["https://example".to_string()]
    );
}

#[test]
fn ending_a_wrap_without_changing_a_cell_still_updates_the_window() {
    // The wide glyph wrapped whole, leaving column 9 unwritten, and a narrow
    // character has since replaced it: deleting column 9 changes no cell,
    // but the URL running over the wrap ends there.
    let mut buf = written("http://ab\u{4e2d}");
    cursor(&mut buf, 0, 1);
    buf.insert_text(&text("c"));
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine, "setup");
    let (_, tags, _, url_indices) = buf.visible_as_tchars_and_tags(0);
    assert!(!url_indices.is_empty(), "setup");
    assert!(
        urls(&tags, &url_indices)
            .iter()
            .all(|found| found == "http://abc"),
        "setup: one URL over both rows"
    );
    assert!(!buf.any_visible_dirty(0), "setup: flattened");

    cursor(&mut buf, 9, 0);
    buf.delete_chars(1);

    assert_wrap_ended(&buf, 0, "DCH over an unwritten column");
    assert!(buf.any_visible_dirty(0));
    let incremental = buf.visible_as_tchars_and_tags(0);
    let full = buf.visible_as_tchars_and_tags_full_merge(0);
    assert_eq!(incremental, full);
    assert_eq!(
        urls(&incremental.1, &incremental.3),
        vec!["http://ab".to_string()]
    );
}

/// Which screen a case runs on.
#[derive(Clone, Copy, Debug)]
enum Screen {
    Primary,
    Alternate,
}

const SCREENS: [Screen; 2] = [Screen::Primary, Screen::Alternate];

/// A 10x4 `screen` holding one line that wraps over its first three rows.
fn three_rows(screen: Screen) -> Buffer {
    let mut buf = Buffer::new(WIDTH, 4).with_scrollback_limit(100);
    if matches!(screen, Screen::Alternate) {
        buf.enter_fresh_alternate();
    }
    cursor(&mut buf, 0, 0);
    buf.insert_text(&text("abcdefghijklmnopqrstuvwxy"));
    assert_eq!(joins(&buf)[..3], [NEW, CONT, CONT], "setup");
    buf
}

const NEW: RowJoin = RowJoin::NewLogicalLine;
const CONT: RowJoin = RowJoin::ContinueLogicalLine;

/// The join of every retained row.
fn joins(buf: &Buffer) -> Vec<RowJoin> {
    (0..buf.rows().len()).map(|i| buf.rows()[i].join).collect()
}

#[test]
fn ed_ends_the_wrap_of_each_row_it_clears() {
    // (case, column, screen row, erase, joins of the first three rows)
    let cases: [(&str, usize, usize, Erase, [RowJoin; 3]); 8] = [
        (
            "ED 0 from the middle row",
            4,
            1,
            Buffer::erase_to_end_of_display,
            [NEW, CONT, NEW],
        ),
        (
            "ED 0 from column 0 of the middle row",
            0,
            1,
            Buffer::erase_to_end_of_display,
            [NEW, CONT, NEW],
        ),
        (
            "ED 0 from mid first row",
            4,
            0,
            Buffer::erase_to_end_of_display,
            [NEW, NEW, NEW],
        ),
        (
            "ED 0 from home",
            0,
            0,
            Buffer::erase_to_end_of_display,
            [NEW, NEW, NEW],
        ),
        (
            "ED 1 short of the last column",
            4,
            1,
            Buffer::erase_to_beginning_of_display,
            [NEW, NEW, CONT],
        ),
        (
            "ED 1 on the column before the last",
            8,
            1,
            Buffer::erase_to_beginning_of_display,
            [NEW, NEW, CONT],
        ),
        (
            "ED 1 on the last column",
            9,
            1,
            Buffer::erase_to_beginning_of_display,
            [NEW, NEW, NEW],
        ),
        ("ED 2", 4, 1, Buffer::erase_display, [NEW, NEW, NEW]),
    ];
    for screen in SCREENS {
        for (case, column, row, erase, expected) in cases {
            let mut buf = three_rows(screen);
            cursor(&mut buf, column, row);
            erase(&mut buf);
            assert_eq!(joins(&buf)[..3], expected, "{screen:?}: {case}");
        }
    }
}

/// What holds the scrollback row above the screen.
#[derive(Clone, Copy, Debug)]
enum Storage {
    Live,
    Compact,
    Compressed,
}

/// A primary buffer whose first screen row continues the last scrollback row,
/// which is stored as `storage` says.
fn continuing_from_scrollback(storage: Storage) -> Buffer {
    let mut buf = Buffer::new(WIDTH, 4).with_scrollback_limit(100);
    buf.insert_text(&text("abcdefghijklm"));
    cursor(&mut buf, 0, 3);
    buf.handle_lf();
    assert_eq!(buf.visible_window_start(0), 1, "setup");
    assert_eq!(buf.rows()[1].join, CONT, "setup");
    assert!(buf.rows()[0].wrap_column().is_some(), "setup");
    match storage {
        Storage::Live => {}
        Storage::Compact => {
            assert_eq!(buf.compact_idle_scrollback(10), 1, "setup");
        }
        Storage::Compressed => {
            assert_eq!(buf.compact_idle_scrollback(10), 1, "setup");
            assert_eq!(buf.compress_idle_scrollback(10), 1, "setup");
            assert!(buf.rows()[0].is_evicted(), "setup");
        }
    }
    buf
}

#[test]
fn ed_0_mid_row_forgets_where_the_cursor_row_wrapped() {
    let mut buf = wrapped();
    cursor(&mut buf, 4, 0);
    buf.erase_to_end_of_display();
    assert_wrap_ended(&buf, 0, "ED 0 mid-row");
}

#[test]
fn ed_1_ends_the_wraps_between_the_rows_it_clears() {
    // One line wrapped over all four rows.
    let mut buf = written("abcdefghijklmnopqrstuvwxyz0123456");
    assert!(
        (1..4).all(|row| buf.rows()[row].join == RowJoin::ContinueLogicalLine),
        "setup"
    );
    cursor(&mut buf, 1, 3);
    buf.erase_to_beginning_of_display();
    for row in 0..3 {
        assert_wrap_ended(&buf, row, &format!("row {row}"));
    }
}

#[test]
fn a_full_clear_ends_the_wrap_of_the_last_scrollback_row() {
    let cases: [(&str, usize, usize, Erase); 3] = [
        ("ED 2", 4, 1, Buffer::erase_display),
        ("ED 0 from home", 0, 0, Buffer::erase_to_end_of_display),
        (
            "ED 1 on the last cell",
            9,
            3,
            Buffer::erase_to_beginning_of_display,
        ),
    ];
    for storage in [Storage::Live, Storage::Compact, Storage::Compressed] {
        for (case, column, row, erase) in cases {
            let case = format!("{case}, {storage:?}");
            let mut buf = continuing_from_scrollback(storage);
            cursor(&mut buf, column, row);
            erase(&mut buf);
            assert_wrap_ended(&buf, 0, &case);

            // The scrollback row is intact once read back.
            assert_eq!(
                buf.extract_text(buf.row_number_at(0), 0, buf.row_number_at(0), WIDTH - 1),
                "abcdefghij",
                "{case}"
            );
            assert_eq!(buf.rows()[0].wrap_column(), None, "{case}");
        }
    }
}

#[test]
fn a_partial_ed_keeps_the_first_screen_rows_mark() {
    let cases: [(&str, usize, usize, Erase); 4] = [
        (
            "ED 0 from column 1 of the first row",
            1,
            0,
            Buffer::erase_to_end_of_display,
        ),
        (
            "ED 0 from the second row",
            0,
            1,
            Buffer::erase_to_end_of_display,
        ),
        (
            "ED 1 from the second row",
            9,
            1,
            Buffer::erase_to_beginning_of_display,
        ),
        (
            "ED 1 short of the last cell",
            8,
            3,
            Buffer::erase_to_beginning_of_display,
        ),
    ];
    for (case, column, row, erase) in cases {
        let mut buf = continuing_from_scrollback(Storage::Live);
        cursor(&mut buf, column, row);
        erase(&mut buf);
        assert_wrap_kept(&buf, 0, case);
    }
}

#[test]
fn a_full_clear_starts_a_new_line_on_a_first_row_with_nothing_above() {
    // ED 3 takes the row that wrapped, and leaves the mark on the row below.
    let mut buf = continuing_from_scrollback(Storage::Live);
    buf.erase_scrollback();
    assert_eq!(buf.visible_window_start(0), 0, "setup");
    assert_eq!(buf.rows()[0].join, CONT, "setup");

    cursor(&mut buf, 4, 1);
    buf.erase_display();

    assert_eq!(buf.rows()[0].join, NEW);
    assert_eq!(buf.rows()[0].origin, RowOrigin::HardBreak);
}

#[test]
fn pushing_the_screen_to_the_scrollback_leaves_no_stale_mark() {
    let mut buf = three_rows(Screen::Primary);
    buf.erase_display_to_scrollback();

    let start = buf.visible_window_start(0);
    assert_eq!(joins(&buf)[start..], [NEW; 4]);
    // The old line moved whole, so it is still one line.
    assert_eq!(joins(&buf)[..3], [NEW, CONT, CONT]);
}

#[test]
fn clearing_the_alternate_screen_leaves_no_stale_mark() {
    let mut buf = three_rows(Screen::Alternate);
    buf.clear_alternate_screen();
    assert_eq!(joins(&buf), [NEW; 4]);
}

#[test]
fn making_a_row_double_width_keeps_the_wrap_of_a_torn_blocks_other_row() {
    // The block fills columns 8 and 9 of rows 0 and 1; a double-width row 1
    // has no room for it, and row 0 loses it too.
    let mut buf = wrapped_with_block("abcdefgh", 2, 1, "");
    cursor(&mut buf, 0, 1);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);

    assert_eq!(buf.rows()[0].resolve_cell(9).multicell(), None, "torn");
    assert_wrap_kept(&buf, 0, "DECDWL under a tall block");
}

#[test]
fn a_url_over_the_scrollback_edge_is_not_grouped_after_a_full_clear() {
    let url = "https://example.com/a/long/path";
    let mut buf = Buffer::new(20, 4).with_scrollback_limit(100);
    buf.insert_text(&text(&format!("see {url}")));
    cursor(&mut buf, 0, 3);
    buf.handle_lf();
    assert_eq!(
        buf.visible_window_start(0),
        1,
        "setup: the URL crosses the edge"
    );
    // Flatten the scrolled-back window, so the clear has a cache to update.
    let (_, tags, _, url_indices) = buf.visible_as_tchars_and_tags(1);
    assert!(!url_indices.is_empty(), "setup");
    assert!(
        urls(&tags, &url_indices)
            .iter()
            .all(|found| found.as_str() == url),
        "setup: one URL over both rows"
    );

    buf.erase_display();
    // Text that would run on from the URL if the two rows were still one line.
    cursor(&mut buf, 0, 0);
    buf.insert_text(&text("tail"));

    let incremental = buf.visible_as_tchars_and_tags(1);
    let full = buf.visible_as_tchars_and_tags_full_merge(1);
    assert_eq!(incremental, full);
    assert_eq!(
        urls(&incremental.1, &incremental.3),
        vec!["https://example".to_string()]
    );
}

/// The lower half of a block, on the last two columns of screen row 1, whose
/// top half was evicted, below a row that is not part of the block and wraps
/// onto it.
fn wrapped_onto_a_blocks_lower_half() -> Buffer {
    let mut buf = Buffer::new(WIDTH, 3).with_scrollback_limit(2);
    cursor(&mut buf, WIDTH - 2, 0);
    insert_block(&mut buf, 2, 1);
    for _ in 0..5 {
        buf.handle_lf();
    }
    buf.unscroll_n(2);
    cursor(&mut buf, 0, 0);
    buf.insert_lines(1);
    cursor(&mut buf, 0, 0);
    buf.insert_text(&text("abcdefghijk"));

    assert_eq!(buf.rows().len(), 3, "setup: no scrollback");
    for col in [WIDTH - 2, WIDTH - 1] {
        let below = buf.rows()[1].resolve_cell(col).multicell();
        assert_eq!(
            below.map(MulticellGeometry::dy),
            Some(1),
            "setup: lower half"
        );
        assert_eq!(buf.rows()[0].resolve_cell(col).multicell(), None, "setup");
    }
    assert_wrap_kept(&buf, 0, "setup");
    buf
}

#[test]
fn erasing_a_blocks_lower_half_keeps_the_wrap_of_an_unrelated_row_above() {
    let mut buf = wrapped_onto_a_blocks_lower_half();
    cursor(&mut buf, WIDTH - 2, 1);
    buf.erase_chars(1);
    assert_eq!(buf.rows()[1].resolve_cell(WIDTH - 1).multicell(), None);
    assert_wrap_kept(&buf, 0, "ECH on the lower half");
}

/// Run `erase` with the cursor at `column` of the lower half's row, which
/// must take the lower half away and leave the unrelated row above wrapping.
fn assert_lower_half_erase_keeps_the_wrap_above(column: usize, erase: Erase) {
    let mut buf = wrapped_onto_a_blocks_lower_half();
    cursor(&mut buf, column, 1);
    erase(&mut buf);
    assert_eq!(
        buf.rows()[1].resolve_cell(WIDTH - 1).multicell(),
        None,
        "the lower half is erased"
    );
    assert_wrap_kept(&buf, 0, "the unrelated row above");
}

#[test]
fn el_0_on_a_blocks_lower_half_keeps_the_wrap_of_an_unrelated_row_above() {
    assert_lower_half_erase_keeps_the_wrap_above(WIDTH - 2, Buffer::erase_line_to_end);
}

#[test]
fn el_2_on_a_blocks_lower_half_keeps_the_wrap_of_an_unrelated_row_above() {
    assert_lower_half_erase_keeps_the_wrap_above(0, Buffer::erase_line);
}

#[test]
fn dch_on_a_blocks_lower_half_keeps_the_wrap_of_an_unrelated_row_above() {
    assert_lower_half_erase_keeps_the_wrap_above(WIDTH - 2, |buf| buf.delete_chars(1));
}

#[test]
fn ich_on_a_blocks_lower_half_keeps_the_wrap_of_an_unrelated_row_above() {
    assert_lower_half_erase_keeps_the_wrap_above(WIDTH - 1, |buf| buf.insert_spaces(1));
}

#[test]
fn ed_0_on_a_blocks_lower_half_keeps_the_wrap_of_an_unrelated_row_above() {
    assert_lower_half_erase_keeps_the_wrap_above(WIDTH - 2, Buffer::erase_to_end_of_display);
}

#[test]
fn ich_on_a_blocks_lower_half_keeps_the_wrap_of_its_own_row() {
    // The lower half ends screen row 1, and text wraps from there onto row 2.
    let mut buf = wrapped_onto_a_blocks_lower_half();
    cursor(&mut buf, 1, 1);
    buf.insert_text(&text("lmnopqrsXY"));
    assert!(
        buf.rows()[1].resolve_cell(WIDTH - 1).multicell().is_some(),
        "setup"
    );
    assert_wrap_kept(&buf, 1, "setup");

    // ICH ends no wrap, and nor does the block it tears.
    cursor(&mut buf, WIDTH - 1, 1);
    buf.insert_spaces(1);

    assert_wrap_kept(&buf, 1, "the row the lower half is on");
    assert_wrap_kept(&buf, 0, "the unrelated row above");
}

/// Turn the left and right margins on at columns 0 to 5.
fn set_narrow_margins(buf: &mut Buffer) {
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 6);
    cursor(buf, 0, 0);
}

#[test]
fn an_erase_below_a_row_wrapped_at_the_right_margin_keeps_its_wrap() {
    let mut buf = Buffer::new(WIDTH, 4).with_scrollback_limit(10);
    cursor(&mut buf, WIDTH - 2, 0);
    insert_block(&mut buf, 2, 1);
    set_narrow_margins(&mut buf);
    buf.insert_text(&text("abcdefghi"));
    buf.set_declrmm(Declrmm::Disabled);
    assert_eq!(buf.rows()[0].wrap_column(), Some(5), "setup");
    assert_wrap_kept(&buf, 0, "setup");

    cursor(&mut buf, WIDTH - 2, 1);
    buf.erase_chars(1);

    assert_eq!(buf.rows()[0].resolve_cell(WIDTH - 1).multicell(), None);
    assert_wrap_kept(&buf, 0, "a row the erase does not name");
}

/// `before`, a two-row block and `after` written from home, wrapping row 0.
fn wrapped_around_a_block(before: &str, after: &str) -> Buffer {
    let mut buf = Buffer::new(WIDTH, 4).with_scrollback_limit(10);
    buf.insert_text(&text(before));
    insert_block(&mut buf, 2, 1);
    buf.insert_text(&text(after));
    assert_eq!(buf.rows()[0].wrap_column(), Some(WIDTH - 1), "setup");
    assert_wrap_kept(&buf, 0, "setup");
    buf
}

fn make_row_0_double_width(buf: &mut Buffer) {
    cursor(buf, 0, 0);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
}

#[test]
fn double_width_erasing_a_block_short_of_the_edge_keeps_the_wrap() {
    let mut buf = wrapped_around_a_block("abcd", "ghijk");
    make_row_0_double_width(&mut buf);
    assert_eq!(buf.rows()[0].resolve_cell(4).multicell(), None, "setup");
    assert_wrap_kept(&buf, 0, "DECDWL ends no wrap");
}

#[test]
fn double_width_erasing_a_block_at_the_edge_keeps_the_wrap() {
    let mut buf = wrapped_around_a_block("abcdefgh", "k");
    make_row_0_double_width(&mut buf);
    assert_eq!(buf.rows()[0].resolve_cell(9).multicell(), None, "setup");
    assert_wrap_kept(&buf, 0, "DECDWL ends no wrap");
}

/// An alternate screen holding `write`, then widened to twice the columns.
fn widened_alternate(write: impl FnOnce(&mut Buffer)) -> Buffer {
    let mut buf = Buffer::new(WIDTH, 4).with_scrollback_limit(10);
    buf.switch_to_alternate();
    write(&mut buf);
    let _ = buf.set_size(WIDTH * 2, 4, 0);
    assert_eq!(buf.rows()[0].wrap_column(), Some(WIDTH - 1), "setup");
    assert_wrap_kept(&buf, 0, "setup");
    buf
}

#[test]
fn erasing_a_block_below_a_widened_row_keeps_its_wrap() {
    let mut buf = widened_alternate(|buf| {
        buf.insert_text(&text("abcdefgh"));
        insert_block(buf, 2, 1);
        buf.insert_text(&text("k"));
    });
    cursor(&mut buf, WIDTH - 2, 1);
    buf.erase_chars(1);
    assert_eq!(buf.rows()[0].resolve_cell(WIDTH - 1).multicell(), None);
    assert_wrap_kept(&buf, 0, "a row the erase does not name");
}

#[test]
fn el_1_leaving_a_widened_row_blank_ends_its_wrap() {
    let mut buf = widened_alternate(|buf| buf.insert_text(&text("abcdefghijk")));
    cursor(&mut buf, WIDTH - 1, 0);
    buf.erase_line_to_beginning();
    assert_wrap_ended(&buf, 0, "EL 1 over all the row's text");
}

#[test]
fn el_0_keeps_the_wrap_over_a_wide_glyph_gap_at_the_right_margin() {
    let mut buf = Buffer::new(WIDTH, 4);
    set_narrow_margins(&mut buf);
    buf.insert_text(&text("abcde\u{4e2d}"));
    buf.set_declrmm(Declrmm::Disabled);
    assert_eq!(buf.rows()[0].wrap_column(), Some(5), "setup");
    assert!(buf.rows()[1].resolve_cell(0).is_head(), "setup");

    assert!(el_0_keeps(buf, 5));
}

/// The bottom row of a block of `scale` on the last columns of screen row 0,
/// its other rows evicted, on a screen of `height` rows.
fn leftover_bottom_row(scale: u8, height: usize) -> Buffer {
    let mut buf = Buffer::new(WIDTH, height).with_scrollback_limit(1);
    cursor(&mut buf, WIDTH - usize::from(scale), 0);
    insert_block(&mut buf, scale, 1);
    for _ in 1..height + usize::from(scale) {
        buf.handle_lf();
    }
    buf.unscroll_n(1);
    cursor(&mut buf, 0, 0);
    buf
}

/// The `dy` of the block cell on the last column of screen row `row`.
fn block_row_on(buf: &Buffer, row: usize) -> Option<u8> {
    let index = buf.screen_row_index(row)?;
    let cell = buf.rows().get(index)?.resolve_cell(WIDTH - 1);
    cell.multicell().map(MulticellGeometry::dy)
}

/// The leftover half on screen row 1, its line wrapping onto row 2.
fn wrapping_leftover_half() -> Buffer {
    let mut buf = leftover_bottom_row(2, 5);
    buf.insert_lines(1);
    cursor(&mut buf, 0, 0);
    buf.insert_text(&text("abcdefghijk"));
    cursor(&mut buf, 1, 1);
    buf.insert_text(&text("lmnopqrsXY"));
    assert_eq!(block_row_on(&buf, 1), Some(1), "setup");
    assert_wrap_kept(&buf, 1, "setup");
    buf
}

/// The half is on screen row `row` after `operation` moved it, still wrapping.
fn assert_half_moves_with_its_wrap(mut buf: Buffer, row: usize, operation: Erase) {
    cursor(&mut buf, 0, 1);
    operation(&mut buf);
    assert_eq!(block_row_on(&buf, row), Some(1), "the half is kept");
    assert_wrap_kept(&buf, buf.screen_row_index(row).unwrap(), "its line");
}

#[test]
fn inserting_a_line_at_a_leftover_half_moves_it_whole() {
    assert_half_moves_with_its_wrap(wrapping_leftover_half(), 2, |buf| buf.insert_lines(1));
}

#[test]
fn a_reverse_index_at_a_leftover_half_moves_it_whole() {
    assert_half_moves_with_its_wrap(wrapping_leftover_half(), 2, |buf| {
        buf.set_scroll_region(2, 5);
        cursor(buf, 0, 1);
        buf.handle_ri();
    });
}

#[test]
fn a_scroll_down_at_a_leftover_half_moves_it_whole() {
    assert_half_moves_with_its_wrap(wrapping_leftover_half(), 2, |buf| {
        buf.set_scroll_region(2, 5);
        buf.scroll_region_down_n(1);
    });
}

#[test]
fn a_region_scroll_seam_at_a_leftover_half_leaves_it() {
    let mut buf = leftover_bottom_row(2, 5);
    buf.insert_lines(2);
    cursor(&mut buf, 0, 0);
    insert_block(&mut buf, 2, 1);
    cursor(&mut buf, 0, 2);
    buf.insert_text(&text("abcdefghXY"));
    assert_eq!(block_row_on(&buf, 2), Some(1), "setup");
    assert_wrap_kept(&buf, buf.screen_row_index(2).unwrap(), "setup");

    buf.set_scroll_region(1, 2);
    buf.scroll_region_up_n(1);

    assert_eq!(block_row_on(&buf, 2), Some(1), "the half is kept");
    assert_wrap_kept(&buf, buf.screen_row_index(2).unwrap(), "its line");
}

#[test]
fn deleting_a_line_above_a_leftover_bottom_row_moves_it() {
    // Two rows of a three-row block are gone, so what is left is nearer the
    // top of the buffer than the block is tall.
    let mut buf = leftover_bottom_row(3, 5);
    buf.insert_lines(1);
    assert_eq!(block_row_on(&buf, 1), Some(2), "setup");

    buf.set_scroll_region(1, 2);
    cursor(&mut buf, 0, 0);
    buf.delete_lines(1);

    assert_eq!(block_row_on(&buf, 0), Some(2));
}

#[test]
fn a_leftover_half_below_a_compressed_row_moves_and_leaves_it_packed() {
    let mut buf = leftover_bottom_row(2, 4);
    buf.insert_lines(1);
    cursor(&mut buf, 0, 3);
    buf.handle_lf();
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
    assert_eq!(buf.visible_window_start(0), 1, "setup");
    assert!(buf.rows()[0].is_evicted(), "setup: packed");
    assert_eq!(block_row_on(&buf, 0), Some(1), "setup");

    buf.scroll_region_down_n(1);

    assert_eq!(block_row_on(&buf, 1), Some(1));
    assert!(buf.rows()[0].is_evicted(), "still packed");
}

#[test]
fn a_whole_block_cut_by_a_line_insert_or_a_seam_is_erased() {
    let cases: [(&str, Erase); 2] = [
        ("IL through the block", |buf| {
            cursor(buf, 0, 2);
            buf.insert_lines(1);
        }),
        ("a region scroll through the block", |buf| {
            buf.set_scroll_region(1, 2);
            buf.scroll_region_up_n(1);
        }),
    ];
    for (case, operation) in cases {
        // Rows 1 and 2.
        let mut buf = Buffer::new(WIDTH, 5).with_scrollback_limit(10);
        cursor(&mut buf, 0, 4);
        cursor(&mut buf, WIDTH - 2, 1);
        insert_block(&mut buf, 2, 1);
        assert_eq!(block_row_on(&buf, 2), Some(1), "{case}: setup");

        operation(&mut buf);

        let cells = buf.rows().iter().flat_map(|row| row.cells().to_vec());
        assert_eq!(
            cells.filter_map(|cell| cell.multicell()).count(),
            0,
            "{case}"
        );
    }
}

#[test]
fn a_block_reaching_into_compressed_scrollback_is_still_erased_whole() {
    let cases: [(&str, u8, Erase); 2] = [
        ("IL below its top", 2, |buf| {
            cursor(buf, 0, 0);
            buf.insert_lines(1);
        }),
        ("a region scroll through it", 4, |buf| {
            buf.set_scroll_region(1, 2);
            buf.scroll_region_up_n(1);
        }),
    ];
    for (case, scale, operation) in cases {
        let height = usize::from(scale) + 1;
        let mut buf = Buffer::new(WIDTH, height).with_scrollback_limit(10);
        insert_block(&mut buf, scale, 1);
        cursor(&mut buf, 0, height - 1);
        buf.handle_lf();
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let _ = buf.compress_idle_scrollback(usize::MAX);
        assert!(buf.rows()[0].is_evicted(), "{case}: setup");

        operation(&mut buf);

        let cells = (0..buf.rows().len()).flat_map(|row| buf.row_cells_for_read(row).into_owned());
        assert_eq!(
            cells.filter_map(|cell| cell.multicell()).count(),
            0,
            "{case}"
        );
    }
}

/// The line that wrapped off row `row` is still whole.
fn assert_joined(buf: &Buffer, row: usize, case: &str) {
    assert_eq!(buf.rows()[row + 1].join, CONT, "{case}");
}

/// Turn the margins on at the one-based columns `left` and `right`.
fn set_margins(buf: &mut Buffer, left: usize, right: usize) {
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(left, right);
}

/// A 10x2 buffer whose row 0 wraps onto row 1, the line written under margins
/// that are off again.
fn wrapped_under_changing_margins() -> Buffer {
    let mut buf = Buffer::new(WIDTH, 2).with_scrollback_limit(10);
    set_margins(&mut buf, 1, 4);
    cursor(&mut buf, 0, 0);
    buf.insert_text(&text("abcdef"));
    set_margins(&mut buf, 1, 6);
    cursor(&mut buf, 0, 1);
    buf.insert_text(&text("ABCDEFGH"));
    buf.set_declrmm(Declrmm::Disabled);
    assert_joined(&buf, 0, "setup");
    buf
}

#[test]
fn an_erase_after_margins_changed_under_a_line_keeps_it_whole() {
    let mut buf = wrapped_under_changing_margins();
    cursor(&mut buf, 2, 0);
    insert_block(&mut buf, 2, 1);
    cursor(&mut buf, 2, 1);
    buf.erase_chars(1);
    assert_eq!(buf.rows()[0].resolve_cell(2).multicell(), None, "erased");
    assert_joined(&buf, 0, "ECH under a block");

    let mut buf = wrapped_under_changing_margins();
    cursor(&mut buf, 3, 0);
    buf.erase_line_to_beginning();
    assert_eq!(buf.rows()[0].resolve_cell(4).tchar(), &TChar::from('E'));
    assert_joined(&buf, 0, "EL 1 leaving EF");
}

/// A known limit, not a wish: a scroll inside margins moves the text and leaves
/// each row's record of where it wrapped, so EL 0 measures the gap of the wide
/// glyph on row 1 from the wrong column.
#[test]
fn el_0_over_text_goes_by_a_stale_record_after_a_scroll_inside_margins() {
    let lines = || {
        let mut buf = Buffer::new(WIDTH, 2).with_scrollback_limit(10);
        set_margins(&mut buf, 1, 4);
        cursor(&mut buf, 0, 0);
        buf.insert_text(&text("abcdef"));
        set_margins(&mut buf, 1, 6);
        cursor(&mut buf, 0, 1);
        buf.insert_text(&text("ABCDE\u{4e2d}G"));
        buf.set_declrmm(Declrmm::Disabled);
        assert_joined(&buf, 0, "setup");
        assert_eq!(buf.rows()[0].wrap_column(), Some(3), "it wrapped at 5");
        buf
    };
    assert!(
        el_0_keeps(lines(), 5),
        "the gap itself, which holds nothing"
    );
    assert!(el_0_keeps(lines(), 3), "two letters of text");
}

/// `from` captured, rows 0 and 1, and restored after a reset.
fn restored(from: &mut Buffer) {
    let rows = from.capture_visible_rows(0, 1).expect("rows 0 and 1");
    from.full_reset();
    assert_eq!(from.restore_rows_at_top(&rows), RestoreOutcome::Restored);
}

/// A 10x4 buffer holding `s`, written with margins at columns 1 to 6, then
/// captured and restored.
fn restored_margin_line(s: &str) -> Buffer {
    let mut buf = Buffer::new(WIDTH, 4);
    set_narrow_margins(&mut buf);
    buf.insert_text(&text(s));
    buf.set_declrmm(Declrmm::Disabled);
    restored(&mut buf);
    assert_joined(&buf, 0, "setup");
    buf
}

#[test]
fn an_erase_after_a_restore_of_a_margin_line_keeps_it_whole() {
    let mut buf = restored_margin_line("abcdefghi");
    cursor(&mut buf, 8, 0);
    insert_block(&mut buf, 2, 1);
    cursor(&mut buf, 8, 1);
    buf.erase_chars(1);
    assert_eq!(buf.rows()[0].resolve_cell(8).multicell(), None, "erased");
    assert_joined(&buf, 0, "ECH under a block");
}

#[test]
fn el_0_after_a_restore_still_knows_where_the_row_wrapped() {
    let buf = restored_margin_line("abcde\u{4e2d}f");
    assert_eq!(buf.rows()[0].wrap_column(), Some(5));
    assert!(el_0_keeps(buf, 5));
}

#[test]
fn a_restore_records_no_wrap_column_without_the_row_below() {
    let mut buf = written("abcdefghijklm");
    let rows = buf.capture_visible_rows(0, 0).expect("row 0");
    buf.full_reset();
    assert_eq!(buf.restore_rows_at_top(&rows), RestoreOutcome::Restored);
    assert_eq!(buf.rows()[0].wrap_column(), None);
}

#[test]
fn a_line_written_under_margins_over_blocks_stays_whole() {
    let mut buf = Buffer::new(8, 3).with_scrollback_limit(10);
    set_margins(&mut buf, 2, 5);
    cursor(&mut buf, 1, 1);
    insert_block(&mut buf, 2, 1);
    insert_block(&mut buf, 2, 1);
    buf.insert_text(&text("abcdefghij"));
    assert_eq!(joins(&buf), [NEW, NEW, CONT]);
}

#[test]
fn a_scroll_up_tearing_a_block_in_a_margin_line_keeps_it_whole() {
    let mut buf = Buffer::new(8, 4).with_scrollback_limit(10);
    set_margins(&mut buf, 1, 4);
    cursor(&mut buf, 0, 0);
    buf.insert_text(&text("abcdefghijklmn"));
    cursor(&mut buf, 2, 0);
    insert_block(&mut buf, 2, 1);
    buf.scroll_region_up_n(1);
    assert_eq!(joins(&buf), [NEW, CONT, CONT, CONT]);
}

/// An alternate screen of `columns` columns holding `write`, then narrowed by
/// two.
fn narrowed_alternate(columns: usize, write: impl FnOnce(&mut Buffer)) -> Buffer {
    let mut buf = Buffer::new(columns, 4).with_scrollback_limit(10);
    buf.switch_to_alternate();
    write(&mut buf);
    let _ = buf.set_size(columns - 2, 4, 0);
    buf
}

#[test]
fn an_erase_after_an_alternate_screen_was_resized_keeps_the_line_whole() {
    let mut buf = narrowed_alternate(WIDTH, |buf| buf.insert_text(&text("abcdefghijk")));
    let _ = buf.set_size(WIDTH * 2, 4, 0);
    cursor(&mut buf, 18, 0);
    insert_block(&mut buf, 2, 1);
    cursor(&mut buf, 18, 1);
    buf.erase_chars(1);
    assert_eq!(buf.rows()[0].resolve_cell(18).multicell(), None, "erased");
    assert_joined(&buf, 0, "ECH after narrowing and widening");

    let mut buf = narrowed_alternate(WIDTH, |buf| {
        buf.insert_text(&text("abc"));
        insert_block(buf, 2, 1);
        buf.insert_text(&text("fghijk"));
    });
    make_row_0_double_width(&mut buf);
    assert_eq!(buf.rows()[0].resolve_cell(3).multicell(), None, "erased");
    assert_joined(&buf, 0, "DECDWL after narrowing");
}

#[test]
fn el_1_on_a_narrowed_double_width_row_with_text_left_keeps_the_line_whole() {
    let mut buf = narrowed_alternate(12, |buf| buf.insert_text(&text("abcdefghijklm")));
    make_row_0_double_width(&mut buf);
    cursor(&mut buf, 4, 0);
    buf.erase_line_to_beginning();
    assert_eq!(buf.rows()[0].resolve_cell(5).tchar(), &TChar::from('f'));
    assert_joined(&buf, 0, "EL 1 short of the text");
}

#[test]
fn el_1_and_ed_1_end_the_wrap_only_of_a_row_left_blank() {
    let erases: [(&str, Erase); 2] = [
        ("EL 1", Buffer::erase_line_to_beginning),
        ("ED 1", Buffer::erase_to_beginning_of_display),
    ];
    // A wrapping 10-column row, made double-width or widened as named, and
    // the column of its last letter.
    let rows: [(&str, Setup, usize); 3] = [
        ("a normal row", wrapped, WIDTH - 1),
        (
            "a double-width row",
            || {
                let mut buf = Buffer::new(WIDTH, 4);
                buf.set_cursor_line_width(LineWidth::DoubleWidth);
                buf.insert_text(&text("abcdefgh"));
                buf
            },
            WIDTH / 2 - 1,
        ),
        (
            "a widened alternate screen",
            || widened_alternate(|buf| buf.insert_text(&text("abcdefghijk"))),
            WIDTH - 1,
        ),
    ];
    for (erase_name, erase) in erases {
        for (row_name, row, last) in rows {
            let case = format!("{erase_name} on {row_name}");
            let mut buf = row();
            cursor(&mut buf, last - 1, 0);
            erase(&mut buf);
            assert_wrap_kept(&buf, 0, &format!("{case}, one letter left"));

            let mut buf = row();
            cursor(&mut buf, last, 0);
            erase(&mut buf);
            assert_wrap_ended(&buf, 0, &format!("{case}, nothing left"));
        }
    }
}

#[test]
fn erasing_a_tall_block_from_its_upper_row_keeps_the_wrap_of_its_lower_row() {
    // The block fills columns 8 and 9 of rows 0 and 1, and row 1 wraps onto
    // row 2 under it.
    let mut buf = wrapped_with_block("abcdefgh", 2, 1, "");
    cursor(&mut buf, 3, 1);
    buf.insert_text(&text("nopqrXY"));
    assert!(buf.rows()[1].resolve_cell(9).multicell().is_some(), "setup");
    assert_joined(&buf, 1, "setup");

    cursor(&mut buf, 8, 0);
    buf.erase_chars(1);

    assert_eq!(buf.rows()[1].resolve_cell(9).multicell(), None, "erased");
    assert_wrap_ended(&buf, 0, "the cursor row");
    assert_wrap_kept(&buf, 1, "the block's lower row");
}
