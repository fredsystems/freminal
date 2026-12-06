// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Finding the cell a code point attaches to, and applying the result.
//!
//! These tests drive `Buffer::previous_cell_for_attach` and
//! `Buffer::apply_attach` directly, with attaches built by hand, so every
//! edge rule is checked without the segmenter in the way.

use freminal_buffer::buffer::{AttachOutcome, Buffer, PrevCellRef};
use freminal_buffer::cell::CellRole;
use freminal_buffer::image_store::{ImagePlacement, ImageProtocol};
use freminal_buffer::row::{Row, RowJoin, RowOrigin};
use freminal_common::buffer_states::cell_width::{CellWidth, WidthSource};
use freminal_common::buffer_states::format_tag::FormatTag;
use freminal_common::buffer_states::modes::{decawm::Decawm, declrmm::Declrmm};
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::unicode_cells::{Attach, Cluster};
use freminal_common::colors::TerminalColor;

fn single(c: char) -> Cluster {
    Cluster {
        text: TChar::from(c),
        width: CellWidth::Single,
    }
}

fn double(c: char) -> Cluster {
    Cluster {
        text: TChar::from(c),
        width: CellWidth::Double,
    }
}

/// Write narrow characters at the cursor.
fn write(buf: &mut Buffer, text: &str) {
    let clusters: Vec<Cluster> = text.chars().map(single).collect();
    buf.insert_clusters(&clusters);
}

/// An attach whose new text is `text` (interned if it is long) and width.
fn attach(buf: &mut Buffer, text: &str, width: CellWidth) -> Attach {
    Attach {
        text: TChar::from_cluster(text, buf.clusters_mut()),
        width,
    }
}

fn text_at(buf: &Buffer, row: usize, col: usize) -> String {
    buf.rows()[row].cells()[col].into_utf8(buf.clusters())
}

fn role_at(buf: &Buffer, row: usize, col: usize) -> CellRole {
    buf.rows()[row].cells()[col].role()
}

fn roles(row: &Row) -> Vec<CellRole> {
    row.cells()
        .iter()
        .map(freminal_buffer::cell::Cell::role)
        .collect()
}

fn red() -> FormatTag {
    let mut tag = FormatTag::default();
    tag.colors.color = TerminalColor::Red;
    tag
}

fn target(buf: &Buffer) -> PrevCellRef {
    buf.previous_cell_for_attach()
        .unwrap_or_else(|| panic!("expected a previous cell"))
}

// ── previous_cell_for_attach ─────────────────────────────────────────────

#[test]
fn an_empty_buffer_has_no_previous_cell() {
    let buf = Buffer::new(10, 3);
    assert_eq!(buf.previous_cell_for_attach(), None);
}

#[test]
fn the_previous_cell_is_the_one_left_of_the_cursor() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "abc");
    let prev = target(&buf);
    assert_eq!((prev.row, prev.col), (0, 2));
    assert_eq!(prev.text, TChar::from('c'));
    assert_eq!(prev.width, CellWidth::Single);
    assert_eq!(prev.source, WidthSource::Natural);

    // Positional: moving the cursor moves the answer.
    buf.set_cursor_pos(Some(1), None);
    assert_eq!(target(&buf).text, TChar::from('a'));
}

#[test]
fn a_cell_past_the_stored_cells_is_no_previous_cell() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "ab");
    buf.set_cursor_pos(Some(6), None);
    assert_eq!(buf.previous_cell_for_attach(), None);
}

#[test]
fn a_stored_blank_is_a_previous_cell() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "a b");
    buf.set_cursor_pos(Some(2), None);
    assert_eq!(target(&buf).text, TChar::Space);
}

#[test]
fn the_pending_wrap_state_looks_at_the_last_column() {
    let mut buf = Buffer::new(5, 3);
    write(&mut buf, "abcde");
    assert_eq!(buf.cursor().pos.x, 5, "pending wrap");
    let prev = target(&buf);
    assert_eq!((prev.row, prev.col), (0, 4));
    assert_eq!(prev.text, TChar::from('e'));
}

#[test]
fn the_cursor_at_column_zero_of_a_soft_wrapped_row_looks_at_the_row_above() {
    let mut buf = Buffer::new(5, 3);
    write(&mut buf, "abcdef");
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);
    buf.set_cursor_pos(Some(0), None);

    let prev = target(&buf);
    assert_eq!((prev.row, prev.col), (0, 4));
    assert_eq!(prev.text, TChar::from('e'));
}

#[test]
fn the_cursor_at_column_zero_of_a_hard_broken_row_has_no_previous_cell() {
    let mut buf = Buffer::new(5, 3);
    write(&mut buf, "abc");
    buf.handle_cr();
    buf.handle_lf();
    write(&mut buf, "x");
    buf.set_cursor_pos(Some(0), None);

    assert_eq!(buf.rows()[1].join, RowJoin::NewLogicalLine);
    assert_eq!(buf.previous_cell_for_attach(), None);
}

/// A width-10 buffer with DECLRMM margins at the 0-based columns 2..=7.
fn declrmm_buffer() -> Buffer {
    let mut buf = Buffer::new(10, 3);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 8);
    buf
}

#[test]
fn the_left_margin_of_a_soft_wrapped_row_looks_at_the_last_cell_within_the_margins() {
    let mut buf = declrmm_buffer();
    buf.set_cursor_pos(Some(2), Some(0));
    // Six cells fit in the margins; `g` wraps to the left margin of row 1.
    write(&mut buf, "abcdefg");
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);
    assert_eq!(text_at(&buf, 1, 2), "g");

    // The cursor is back at the left margin, as after a later cursor move.
    buf.set_cursor_pos(Some(2), Some(1));
    let prev = target(&buf);
    assert_eq!(
        (prev.row, prev.col),
        (0, 7),
        "the last in-margin cell above, not the cell left of the margin"
    );
    assert_eq!(prev.text, TChar::from('f'));
}

#[test]
fn a_mark_at_the_left_margin_after_a_margin_wrap_attaches_above() {
    let mut buf = declrmm_buffer();
    buf.set_cursor_pos(Some(2), Some(0));
    write(&mut buf, "abcdefg");
    buf.set_cursor_pos(Some(2), Some(1));

    let prev = target(&buf);
    let mark = attach(&mut buf, "f\u{0301}", CellWidth::Single);
    buf.apply_attach(prev, mark);

    assert_eq!(text_at(&buf, 0, 7), "f\u{0301}");
    assert_eq!(text_at(&buf, 1, 2), "g", "the current row is untouched");
}

#[test]
fn a_wide_character_ending_at_the_right_margin_resolves_to_its_head() {
    let mut buf = declrmm_buffer();
    buf.set_cursor_pos(Some(2), Some(0));
    // Four narrow cells fill columns 2..=5; the wide character takes 6 and 7.
    write(&mut buf, "abcd");
    buf.insert_clusters(&[double('\u{4e2d}'), single('g')]);
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);
    buf.set_cursor_pos(Some(2), Some(1));

    let prev = target(&buf);
    assert_eq!((prev.row, prev.col), (0, 6), "the head, not the filler");
    assert_eq!(prev.width, CellWidth::Double);
}

#[test]
fn the_left_margin_of_a_hard_broken_row_has_no_previous_cell() {
    let mut buf = declrmm_buffer();
    buf.set_cursor_pos(Some(2), Some(0));
    write(&mut buf, "abc");
    // A second row, hard-broken, with stored cells left of the margin.
    buf.set_cursor_pos(Some(0), Some(1));
    write(&mut buf, "zyx");
    assert_eq!(buf.rows()[1].join, RowJoin::NewLogicalLine);
    buf.set_cursor_pos(Some(2), Some(1));

    assert_eq!(
        buf.previous_cell_for_attach(),
        None,
        "the cell left of the margin is not a previous cell"
    );
}

#[test]
fn column_zero_outside_the_margins_has_no_previous_cell() {
    let mut buf = declrmm_buffer();
    buf.set_cursor_pos(Some(2), Some(0));
    write(&mut buf, "abcdefg");
    buf.set_cursor_pos(Some(0), Some(1));

    assert_eq!(buf.previous_cell_for_attach(), None);
}

#[test]
fn full_width_declrmm_margins_keep_column_zero_behaviour() {
    let mut buf = Buffer::new(5, 3);
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(1, 5);
    buf.set_cursor_pos(Some(0), Some(0));
    write(&mut buf, "abcdef");
    buf.set_cursor_pos(Some(0), Some(1));

    let prev = target(&buf);
    assert_eq!((prev.row, prev.col), (0, 4));
    assert_eq!(prev.text, TChar::from('e'));
}

#[test]
fn a_wide_continuation_resolves_to_its_head() {
    let mut buf = Buffer::new(10, 3);
    buf.insert_clusters(&[single('a'), double('\u{4e2d}')]);
    assert_eq!(buf.cursor().pos.x, 3);

    let prev = target(&buf);
    assert_eq!((prev.row, prev.col), (0, 1), "the head, not the filler");
    assert_eq!(prev.width, CellWidth::Double);
    assert_eq!(prev.text, TChar::from('\u{4e2d}'));
}

// ── apply_attach: width unchanged ────────────────────────────────────────

#[test]
fn a_non_widening_attach_rewrites_the_text_and_leaves_the_cursor() {
    let mut buf = Buffer::new(10, 3);
    buf.set_format(red());
    write(&mut buf, "ab");
    buf.set_format(FormatTag::default());

    let prev = target(&buf);
    let attach = attach(&mut buf, "b\u{301}", CellWidth::Single);
    assert_eq!(buf.apply_attach(prev, attach), AttachOutcome::Applied);

    assert_eq!(text_at(&buf, 0, 1), "b\u{301}");
    assert_eq!(role_at(&buf, 0, 1), CellRole::Narrow);
    assert_eq!(
        buf.rows()[0].cells()[1].tag().colors.color,
        TerminalColor::Red,
        "the cell keeps its own format"
    );
    assert_eq!(buf.cursor().pos.x, 2);
}

#[test]
fn an_attach_marks_the_row_dirty() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "ab");
    let _ = buf.visible_as_tchars_and_tags(0);
    assert!(!buf.rows()[0].dirty, "flattening cleans the row");

    let prev = target(&buf);
    let attach = attach(&mut buf, "b\u{301}", CellWidth::Single);
    buf.apply_attach(prev, attach);

    assert!(buf.rows()[0].dirty, "the snapshot must see the change");
}

// ── apply_attach: widening with room ─────────────────────────────────────

#[test]
fn widening_with_room_takes_the_next_column_and_moves_the_cursor() {
    let mut buf = Buffer::new(10, 3);
    buf.set_format(red());
    write(&mut buf, "a");
    buf.set_format(FormatTag::default());
    write(&mut buf, "bc");
    buf.set_cursor_pos(Some(1), None);

    let mut current = FormatTag::default();
    current.colors.color = TerminalColor::Blue;
    buf.set_format(current);

    let prev = target(&buf);
    let attach = attach(&mut buf, "a\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    let row = &buf.rows()[0];
    assert_eq!(
        &roles(row)[..3],
        &[
            CellRole::WideHead,
            CellRole::WideContinuation,
            CellRole::Narrow
        ]
    );
    assert_eq!(text_at(&buf, 0, 0), "a\u{FE0F}");
    assert_eq!(row.cells()[0].tag().colors.color, TerminalColor::Red);
    assert_eq!(
        row.cells()[1].tag().colors.color,
        TerminalColor::Blue,
        "the continuation takes the current format"
    );
    assert_eq!(text_at(&buf, 0, 2), "c", "the next cell is untouched");
    assert_eq!(buf.cursor().pos.x, 2, "the cursor moves one column");
}

#[test]
fn widening_over_a_wide_character_erases_it_whole() {
    let mut buf = Buffer::new(10, 3);
    buf.insert_clusters(&[single('a'), double('\u{4e2d}'), single('z')]);
    buf.set_cursor_pos(Some(1), None);

    let prev = target(&buf);
    assert_eq!(prev.text, TChar::from('a'));
    let attach = attach(&mut buf, "a\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    let row = &buf.rows()[0];
    assert_eq!(
        &roles(row)[..4],
        &[
            CellRole::WideHead,
            CellRole::WideContinuation,
            CellRole::Narrow,
            CellRole::Narrow
        ],
        "the wide character's second half became a blank, not a stray filler"
    );
    assert_eq!(row.cells()[2].tchar(), &TChar::Space);
    assert_eq!(text_at(&buf, 0, 3), "z");
}

#[test]
fn widening_over_an_image_cell_destroys_that_image() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "ab");
    let placement = placement(7);
    buf.set_image_cell_at(0, 1, placement, FormatTag::default());
    buf.set_cursor_pos(Some(1), None);

    let prev = target(&buf);
    let attach = attach(&mut buf, "a\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    assert!(!buf.rows()[0].cells()[1].has_image());
    assert_eq!(role_at(&buf, 0, 1), CellRole::WideContinuation);
}

// ── apply_attach: widening in the last column ────────────────────────────

#[test]
fn widening_in_the_last_column_moves_the_cell_to_the_next_row() {
    let mut buf = Buffer::new(5, 3);
    buf.set_format(red());
    write(&mut buf, "abcde");
    buf.set_format(FormatTag::default());
    assert_eq!(buf.cursor().pos.x, 5);

    let prev = target(&buf);
    let attach = attach(&mut buf, "e\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    let first = &buf.rows()[0];
    assert_eq!(first.cells()[4].tchar(), &TChar::Space, "old cell blanked");
    assert_eq!(first.cells()[4].tag(), &FormatTag::default());
    let second = &buf.rows()[1];
    assert_eq!(second.join, RowJoin::ContinueLogicalLine);
    assert_eq!(second.origin, RowOrigin::SoftWrap);
    assert_eq!(
        &roles(second)[..2],
        &[CellRole::WideHead, CellRole::WideContinuation]
    );
    assert_eq!(text_at(&buf, 1, 0), "e\u{FE0F}");
    assert_eq!(
        second.cells()[0].tag().colors.color,
        TerminalColor::Red,
        "the moved cell keeps its own format"
    );
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, 1));
}

#[test]
fn widening_in_the_last_column_with_autowrap_off_overwrites_the_last_two_columns() {
    let mut buf = Buffer::new(5, 3);
    buf.set_wrap(Decawm::NoAutoWrap);
    write(&mut buf, "abcde");
    assert_eq!(buf.cursor().pos.x, 5, "pending wrap");

    let prev = target(&buf);
    let attach = attach(&mut buf, "e\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    let row = &buf.rows()[0];
    assert_eq!(text_at(&buf, 0, 2), "c");
    assert_eq!(
        text_at(&buf, 0, 3),
        "e\u{FE0F}",
        "the cell at column 3 is lost"
    );
    assert_eq!(
        &roles(row)[2..5],
        &[
            CellRole::Narrow,
            CellRole::WideHead,
            CellRole::WideContinuation
        ]
    );
    assert_eq!(buf.rows().len(), 1, "no row was added");
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y),
        (5, 0),
        "the cursor is left pending wrap"
    );
}

#[test]
fn widening_in_the_last_column_below_the_bottom_margin_does_not_wrap() {
    // Rows 1-2 are the scroll region; the cursor is on row 3, the last screen
    // row, below the margin, where a line feed can neither move nor scroll.
    let mut buf = Buffer::new(5, 3);
    buf.set_scroll_region(1, 2);
    buf.set_cursor_pos(Some(0), Some(2));
    write(&mut buf, "abcde");
    let rows_before = buf.rows().len();
    let y_before = buf.cursor().pos.y;

    let prev = target(&buf);
    let attach = attach(&mut buf, "e\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    assert_eq!(buf.rows().len(), rows_before);
    assert_eq!(buf.cursor().pos.y, y_before);
    assert_eq!(buf.cursor().pos.x, 5, "pending wrap");
    let row = &buf.rows()[y_before];
    assert_eq!(
        &roles(row)[3..5],
        &[CellRole::WideHead, CellRole::WideContinuation]
    );
    assert_eq!(text_at(&buf, y_before, 3), "e\u{FE0F}");
}

#[test]
fn widening_a_soft_wrapped_rows_last_cell_from_the_next_row_moves_it_there() {
    let mut buf = Buffer::new(5, 3);
    write(&mut buf, "abcdef");
    buf.set_cursor_pos(Some(0), None);

    let prev = target(&buf);
    assert_eq!((prev.row, prev.col), (0, 4));
    let attach = attach(&mut buf, "e\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    assert_eq!(buf.rows()[0].cells()[4].tchar(), &TChar::Space);
    assert_eq!(text_at(&buf, 1, 0), "e\u{FE0F}");
    assert_eq!(role_at(&buf, 1, 1), CellRole::WideContinuation);
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, 1));
}

// ── apply_attach: narrowing ──────────────────────────────────────────────

#[test]
fn narrowing_blanks_the_continuation_and_steps_the_cursor_back() {
    let mut buf = Buffer::new(10, 3);
    buf.insert_clusters(&[double('\u{1F600}'), single('x')]);
    buf.set_cursor_pos(Some(2), None);

    let prev = target(&buf);
    assert_eq!(prev.width, CellWidth::Double);
    let attach = attach(&mut buf, "\u{1F600}\u{FE0E}", CellWidth::Single);
    buf.apply_attach(prev, attach);

    let row = &buf.rows()[0];
    assert_eq!(
        &roles(row)[..3],
        &[CellRole::Narrow, CellRole::Narrow, CellRole::Narrow]
    );
    assert_eq!(text_at(&buf, 0, 0), "\u{1F600}\u{FE0E}");
    assert_eq!(row.cells()[1].tchar(), &TChar::Space);
    assert_eq!(text_at(&buf, 0, 2), "x");
    assert_eq!(buf.cursor().pos.x, 1);
}

#[test]
fn narrowing_leaves_the_cursor_alone_when_it_is_not_after_the_character() {
    // The wide character ends row 0; the cursor is on the next row.
    let mut buf = Buffer::new(5, 3);
    buf.insert_clusters(&[single('a'), single('b'), single('c'), double('\u{1F600}')]);
    write(&mut buf, "x");
    buf.set_cursor_pos(Some(0), None);

    let prev = target(&buf);
    assert_eq!((prev.row, prev.col), (0, 3));
    let attach = attach(&mut buf, "\u{1F600}\u{FE0E}", CellWidth::Single);
    buf.apply_attach(prev, attach);

    assert_eq!(role_at(&buf, 0, 3), CellRole::Narrow);
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (0, 1));
}

#[test]
fn narrowing_a_character_at_the_right_edge_ends_the_pending_wrap() {
    let mut buf = Buffer::new(5, 3);
    buf.insert_clusters(&[single('a'), single('b'), single('c'), double('\u{1F600}')]);
    assert_eq!(buf.cursor().pos.x, 5, "pending wrap");

    let prev = target(&buf);
    let attach = attach(&mut buf, "\u{1F600}\u{FE0E}", CellWidth::Single);
    buf.apply_attach(prev, attach);

    assert_eq!(buf.cursor().pos.x, 4);
}

// ── apply_attach: image cells ────────────────────────────────────────────

const fn placement(image_id: u64) -> ImagePlacement {
    ImagePlacement {
        image_id,
        col_in_image: 3,
        row_in_image: 2,
        protocol: ImageProtocol::Kitty,
        image_number: None,
        placement_id: Some(1),
        z_index: 0,
        source_crop: None,
        placement_instance: 9,
        subcell_offset: None,
    }
}

#[test]
fn an_attach_to_an_image_cell_leaves_it_untouched() {
    for width in [CellWidth::Single, CellWidth::Double] {
        let mut buf = Buffer::new(10, 3);
        write(&mut buf, "a");
        buf.set_image_cell_at(0, 0, placement(5), FormatTag::default());
        buf.set_cursor_pos(Some(1), None);
        let before = buf.rows()[0].cells()[0].clone();
        let cells_before = buf.rows()[0].cells().len();

        let prev = target(&buf);
        let attach = attach(&mut buf, " \u{301}", width);
        assert_eq!(
            buf.apply_attach(prev, attach),
            AttachOutcome::Ignored,
            "{width:?}"
        );

        assert_eq!(buf.rows()[0].cells()[0], before, "{width:?}");
        let kept = buf.rows()[0].cells()[0]
            .image_placement()
            .unwrap_or_else(|| panic!("the image survives"));
        assert_eq!((kept.col_in_image, kept.row_in_image), (3, 2));
        assert_eq!(buf.rows()[0].cells().len(), cells_before);
        assert_eq!(buf.cursor().pos.x, 1, "the cursor does not move");
    }
}
