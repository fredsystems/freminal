// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Finding the cell a code point attaches to, and applying the result.
//!
//! These tests drive `Buffer::previous_cell_for_attach` and
//! `Buffer::apply_attach` directly, with attaches built by hand, so every
//! edge rule is checked without the segmenter in the way.

use freminal_buffer::buffer::{AttachOutcome, Buffer, PrevCellRef, WrapState};
use freminal_buffer::cell::CellRole;
use freminal_buffer::image_store::{
    AnimationControl, ImagePixelFormat, ImageProtocol, ImageSizeMode, InlineImage, next_image_id,
    next_placement_instance_id,
};
use freminal_buffer::placement_store::PlacementSize;
use freminal_buffer::row::{LineWidth, Row, RowJoin, RowOrigin};
use freminal_common::buffer_states::cell_width::{CellWidth, WidthSource};
use freminal_common::buffer_states::format_tag::FormatTag;
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;
use freminal_common::buffer_states::modes::{decawm::Decawm, declrmm::Declrmm};
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::unicode_cells::{Attach, Cluster};
use freminal_common::colors::TerminalColor;

/// The cursor holds a pending wrap on column `x` of row `y`.
fn assert_pending_at(buf: &Buffer, x: usize, y: usize) {
    assert_eq!(
        (buf.cursor().pos.x, buf.cursor().pos.y, buf.wrap_state()),
        (x, y, WrapState::Pending),
        "pending wrap"
    );
}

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

fn target(buf: &mut Buffer) -> PrevCellRef {
    buf.previous_cell_for_attach()
        .unwrap_or_else(|| panic!("expected a previous cell"))
}

// ── previous_cell_for_attach ─────────────────────────────────────────────

#[test]
fn an_empty_buffer_has_no_previous_cell() {
    let mut buf = Buffer::new(10, 3);
    assert_eq!(buf.previous_cell_for_attach(), None);
}

#[test]
fn the_previous_cell_is_the_one_left_of_the_cursor() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "abc");
    let prev = target(&mut buf);
    assert_eq!((prev.row, prev.col), (0, 2));
    assert_eq!(prev.text, TChar::from('c'));
    assert_eq!(prev.width, CellWidth::Single);
    assert_eq!(prev.source, WidthSource::Natural);

    // Positional: moving the cursor moves the answer.
    buf.set_cursor_pos(Some(1), None);
    assert_eq!(target(&mut buf).text, TChar::from('a'));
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
    assert_eq!(target(&mut buf).text, TChar::Space);
}

#[test]
fn the_pending_wrap_state_looks_at_the_last_column() {
    let mut buf = Buffer::new(5, 3);
    write(&mut buf, "abcde");
    assert_pending_at(&buf, 4, 0);
    let prev = target(&mut buf);
    assert_eq!((prev.row, prev.col), (0, 4));
    assert_eq!(prev.text, TChar::from('e'));
}

#[test]
fn the_cursor_at_column_zero_of_a_soft_wrapped_row_looks_at_the_row_above() {
    let mut buf = Buffer::new(5, 3);
    write(&mut buf, "abcdef");
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);
    buf.set_cursor_pos(Some(0), None);

    let prev = target(&mut buf);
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
    let prev = target(&mut buf);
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

    let prev = target(&mut buf);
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

    let prev = target(&mut buf);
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

    let prev = target(&mut buf);
    assert_eq!((prev.row, prev.col), (0, 4));
    assert_eq!(prev.text, TChar::from('e'));
}

#[test]
fn a_wide_continuation_resolves_to_its_head() {
    let mut buf = Buffer::new(10, 3);
    buf.insert_clusters(&[single('a'), double('\u{4e2d}')]);
    assert_eq!(buf.cursor().pos.x, 3);

    let prev = target(&mut buf);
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

    let prev = target(&mut buf);
    let attach = attach(&mut buf, "b\u{301}", CellWidth::Single);
    assert_eq!(
        buf.apply_attach(prev, attach),
        AttachOutcome::Applied(CellWidth::Single)
    );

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

    let prev = target(&mut buf);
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

    let prev = target(&mut buf);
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

    let prev = target(&mut buf);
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

/// Record a one-cell sixel placement at retained row `row`, column `col`, and
/// return its image id.
fn put_sixel(buf: &mut Buffer, row: usize, col: usize) -> u64 {
    let id = next_image_id();
    buf.insert_image(InlineImage {
        id,
        pixels: std::sync::Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 1,
        height_px: 1,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    });
    buf.place_image_at(
        id,
        row,
        col,
        PlacementSize {
            cols: 1,
            rows: 1,
            mode: ImageSizeMode::NativePixels,
        },
        ImageProtocol::Sixel,
        None,
        None,
        0,
        None,
        next_placement_instance_id(),
        None,
    );
    id
}

#[test]
fn widening_over_a_sixel_placement_deletes_it() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "ab");
    let id = put_sixel(&mut buf, 0, 1);
    assert!(buf.placements().iter().any(|p| p.key.image_id == id));
    buf.set_cursor_pos(Some(1), None);

    let prev = target(&mut buf);
    let attach = attach(&mut buf, "a\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    assert!(
        buf.placements().iter().all(|p| p.key.image_id != id),
        "the placement the wide cell covers is gone"
    );
    assert!(!buf.image_store().contains(id), "and so is its data");
    assert_eq!(role_at(&buf, 0, 1), CellRole::WideContinuation);
}

// ── apply_attach: widening in the last column ────────────────────────────

#[test]
fn widening_in_the_last_column_moves_the_cell_to_the_next_row() {
    let mut buf = Buffer::new(5, 3);
    buf.set_format(red());
    write(&mut buf, "abcde");
    buf.set_format(FormatTag::default());
    assert_pending_at(&buf, 4, 0);

    let prev = target(&mut buf);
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
    assert_pending_at(&buf, 4, 0);

    let prev = target(&mut buf);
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
    assert_pending_at(&buf, 4, 0);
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

    let prev = target(&mut buf);
    let attach = attach(&mut buf, "e\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach);

    assert_eq!(buf.rows().len(), rows_before);
    assert_pending_at(&buf, 4, y_before);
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

    let prev = target(&mut buf);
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

    let prev = target(&mut buf);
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

    let prev = target(&mut buf);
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
    assert_pending_at(&buf, 4, 0);

    let prev = target(&mut buf);
    let attach = attach(&mut buf, "\u{1F600}\u{FE0E}", CellWidth::Single);
    buf.apply_attach(prev, attach);

    assert_eq!(
        (buf.cursor().pos.x, buf.wrap_state()),
        (4, WrapState::Settled),
        "the cursor is on the blank half the narrowing left"
    );
}

// ── apply_attach: every widening branch ──────────────────────────────────

/// The VS16 attach for the cell `e` writes: `e` + U+FE0F, widened.
fn widen_last_cell(buf: &mut Buffer) -> AttachOutcome {
    let prev = target(buf);
    let attach = attach(buf, "e\u{FE0F}", CellWidth::Double);
    buf.apply_attach(prev, attach)
}

#[test]
fn widening_in_the_last_column_of_the_last_row_of_a_full_primary_screen_pushes_a_row() {
    let mut buf = Buffer::new(5, 3);
    buf.set_cursor_pos(Some(0), Some(2));
    write(&mut buf, "abcde");
    assert_eq!(buf.rows().len(), 3);
    assert_pending_at(&buf, 4, 2);

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Double)
    );

    assert_eq!(buf.rows().len(), 4, "a row was pushed for the wrap");
    assert_eq!(text_at(&buf, 2, 3), "d");
    assert_eq!(buf.rows()[2].cells()[4].tchar(), &TChar::Space, "blanked");
    let pushed = &buf.rows()[3];
    assert_eq!(pushed.join, RowJoin::ContinueLogicalLine);
    assert_eq!(pushed.origin, RowOrigin::SoftWrap);
    assert_eq!(
        &roles(pushed)[..2],
        &[CellRole::WideHead, CellRole::WideContinuation]
    );
    assert_eq!(text_at(&buf, 3, 0), "e\u{FE0F}");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, 3));
}

#[test]
fn widening_at_the_bottom_of_a_partial_scroll_region_scrolls_the_region_up() {
    // Region rows 2..=3 (1-based) of a four-row screen; the rows outside it
    // must not move.
    let mut buf = Buffer::new(5, 4);
    for (y, text) in ["top..", "11111", "xxxxx", "end.."].iter().enumerate() {
        buf.set_cursor_pos(Some(0), Some(y));
        write(&mut buf, text);
    }
    buf.set_scroll_region(2, 3);
    buf.set_cursor_pos(Some(0), Some(2));
    write(&mut buf, "abcde");
    assert_pending_at(&buf, 4, 2);
    let rows_before = buf.rows().len();

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Double)
    );

    assert_eq!(buf.rows().len(), rows_before, "the region scrolls in place");
    assert_eq!(text_at(&buf, 0, 0), "t", "the row above the region is kept");
    assert_eq!(text_at(&buf, 3, 0), "e", "the row below the region is kept");
    assert_eq!(text_at(&buf, 1, 0), "a", "the region's row moved up");
    assert_eq!(text_at(&buf, 1, 3), "d");
    assert_eq!(
        buf.rows()[1].cells()[4].tchar(),
        &TChar::Space,
        "the blanked cell moved up with its row"
    );
    assert_eq!(
        &roles(&buf.rows()[2])[..2],
        &[CellRole::WideHead, CellRole::WideContinuation]
    );
    assert_eq!(text_at(&buf, 2, 0), "e\u{FE0F}");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, 2));
}

#[test]
fn widening_at_the_right_margin_wraps_to_the_left_margin() {
    let mut buf = declrmm_buffer();
    buf.set_cursor_pos(Some(2), Some(0));
    write(&mut buf, "abcdee");
    assert_pending_at(&buf, 7, 0);
    assert_eq!(buf.rows()[0].cells().len(), 8, "columns 8 and 9 are unused");

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Double)
    );

    assert_eq!(text_at(&buf, 0, 6), "e");
    assert_eq!(buf.rows()[0].cells()[7].tchar(), &TChar::Space, "blanked");
    let wrapped = &buf.rows()[1];
    assert_eq!(wrapped.join, RowJoin::ContinueLogicalLine);
    assert_eq!(
        &roles(wrapped)[2..4],
        &[CellRole::WideHead, CellRole::WideContinuation],
        "written from the left margin"
    );
    assert_eq!(text_at(&buf, 1, 2), "e\u{FE0F}");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (4, 1));
}

#[test]
fn widening_on_a_double_width_row_uses_the_halved_limit() {
    let mut buf = Buffer::new(10, 3);
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    write(&mut buf, "abcde");
    assert_eq!(buf.rows()[0].line_width, LineWidth::DoubleWidth);
    assert_pending_at(&buf, 4, 0);

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Double)
    );

    // On a normal ten-column row the cell would widen in place; here column
    // 4 is the last one, so it moves to the next row.
    assert_eq!(buf.rows()[0].cells()[4].tchar(), &TChar::Space, "blanked");
    assert_eq!(
        buf.rows()[0].cells().len(),
        5,
        "nothing written past the halved width"
    );
    assert_eq!(
        &roles(&buf.rows()[1])[..2],
        &[CellRole::WideHead, CellRole::WideContinuation]
    );
    assert_eq!(text_at(&buf, 1, 0), "e\u{FE0F}");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, 1));
}

#[test]
fn a_cell_right_of_the_margins_widens_to_the_screen_edge_like_any_other() {
    // A cell right of the right margin is an ordinary one: its line runs to
    // the screen edge (xterm `dotext`), so a variation selector widens it
    // when there is room before the edge.
    let mut buf = Buffer::new(10, 3);
    buf.set_cursor_pos(Some(7), Some(0));
    write(&mut buf, "e");
    // Margins set afterwards leave the cell right of them.
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 6);
    buf.set_cursor_pos(Some(8), Some(0));
    let rows_before = buf.rows().len();

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Double)
    );

    assert_eq!(text_at(&buf, 0, 7), "e\u{FE0F}");
    assert_eq!(role_at(&buf, 0, 7), CellRole::WideHead);
    assert_eq!(role_at(&buf, 0, 8), CellRole::WideContinuation);
    assert_eq!(buf.rows().len(), rows_before, "nothing wrapped");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (9, 0));
    assert_eq!(buf.wrap_state(), WrapState::Settled);
}

#[test]
fn a_cell_past_the_end_of_a_double_width_row_takes_the_text_and_keeps_its_width() {
    let mut buf = Buffer::new(10, 3);
    buf.set_cursor_pos(Some(8), Some(0));
    write(&mut buf, "e");
    // The row halves its span afterwards, leaving the cell past its end.
    buf.set_cursor_line_width(LineWidth::DoubleWidth);
    // The size change moved the cursor back onto the line; put it after the
    // cell again, as addressing can.
    buf.set_cursor_pos(Some(9), Some(0));
    let before_len = buf.rows()[0].cells().len();
    let rows_before = buf.rows().len();

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Single)
    );

    assert_eq!(text_at(&buf, 0, 8), "e\u{FE0F}", "the text is stored");
    assert_eq!(role_at(&buf, 0, 8), CellRole::Narrow, "the width is not");
    assert_eq!(buf.rows()[0].cells().len(), before_len);
    assert_eq!(buf.rows().len(), rows_before, "nothing wrapped");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (9, 0));
}

#[test]
fn a_line_too_narrow_for_a_wide_cell_takes_the_text_and_keeps_its_width() {
    let mut buf = Buffer::new(1, 3);
    write(&mut buf, "e");
    assert_pending_at(&buf, 0, 0);
    let rows_before = buf.rows().len();

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Single)
    );

    assert_eq!(text_at(&buf, 0, 0), "e\u{FE0F}");
    assert_eq!(role_at(&buf, 0, 0), CellRole::Narrow);
    assert_eq!(buf.rows().len(), rows_before, "nothing wrapped");
    assert_pending_at(&buf, 0, 0);
}

#[test]
fn widening_at_full_scrollback_keeps_the_scrollback_at_its_limit() {
    let mut buf = Buffer::new(5, 3).with_scrollback_limit(2);
    for line in 0..9u8 {
        write(&mut buf, &format!("{line}"));
        buf.handle_cr();
        buf.handle_lf();
    }
    write(&mut buf, "abcde");
    let max_rows = 3 + buf.scrollback_limit();
    assert_eq!(buf.rows().len(), max_rows, "the scrollback is full");
    let last = buf.rows().len() - 1;
    assert_eq!(buf.cursor().pos.y, last);

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Double)
    );

    assert_eq!(buf.rows().len(), max_rows, "the oldest row was evicted");
    let last = buf.rows().len() - 1;
    assert_eq!(text_at(&buf, last - 1, 3), "d");
    assert_eq!(
        buf.rows()[last - 1].cells()[4].tchar(),
        &TChar::Space,
        "blanked"
    );
    assert_eq!(
        &roles(&buf.rows()[last])[..2],
        &[CellRole::WideHead, CellRole::WideContinuation]
    );
    assert_eq!(text_at(&buf, last, 0), "e\u{FE0F}");
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, last));
}

// ── apply_attach: attaches that change nothing ───────────────────────────

/// The cells of every stored row, to compare before and after.
fn snapshot(buf: &Buffer) -> Vec<Vec<(String, CellRole)>> {
    buf.rows()
        .iter()
        .map(|row| {
            row.cells()
                .iter()
                .map(|cell| (cell.into_utf8(buf.clusters()), cell.role()))
                .collect()
        })
        .collect()
}

#[test]
fn an_attach_to_a_row_that_does_not_exist_is_ignored() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "e");
    let mut prev = target(&mut buf);
    prev.row = 99;
    let attach = attach(&mut buf, "e\u{301}", CellWidth::Single);
    let before = snapshot(&buf);

    assert_eq!(buf.apply_attach(prev, attach), AttachOutcome::Ignored);

    assert_eq!(snapshot(&buf), before);
}

#[test]
fn an_attach_past_the_stored_cells_is_ignored() {
    let mut buf = Buffer::new(10, 3);
    write(&mut buf, "e");
    let mut prev = target(&mut buf);
    prev.col = 7;
    let attach = attach(&mut buf, "e\u{301}", CellWidth::Single);
    let before = snapshot(&buf);

    assert_eq!(buf.apply_attach(prev, attach), AttachOutcome::Ignored);

    assert_eq!(snapshot(&buf), before);
}

#[test]
fn an_attach_naming_a_wide_continuation_is_ignored() {
    let mut buf = Buffer::new(10, 3);
    buf.insert_clusters(&[double('\u{4e2d}')]);
    let mut prev = target(&mut buf);
    assert_eq!(prev.col, 0);
    prev.col = 1;
    let attach = attach(&mut buf, "\u{4e2d}\u{301}", CellWidth::Double);
    let before = snapshot(&buf);

    assert_eq!(buf.apply_attach(prev, attach), AttachOutcome::Ignored);

    assert_eq!(snapshot(&buf), before);
}

// ── apply_attach: widening on a one-row screen ───────────────────────────

#[test]
fn widening_in_the_last_column_of_a_one_row_alternate_screen_clears_the_row_and_wraps() {
    let mut buf = Buffer::new(6, 1);
    buf.switch_to_alternate();
    write(&mut buf, "abcdef");
    assert_pending_at(&buf, 5, 0);

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Double)
    );

    assert_eq!(buf.rows().len(), 1);
    assert_eq!(text_at(&buf, 0, 0), "e\u{FE0F}");
    assert_eq!(
        &roles(&buf.rows()[0])[..2],
        &[CellRole::WideHead, CellRole::WideContinuation]
    );
    for col in 2..6 {
        assert_eq!(
            buf.rows()[0].resolve_cell(col).tchar(),
            &TChar::Space,
            "column {col} was cleared by the scroll"
        );
    }
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (2, 0));
}

#[test]
fn widening_at_the_right_margin_of_a_one_row_primary_screen_clears_only_the_margins() {
    let mut buf = Buffer::new(8, 1);
    write(&mut buf, "abcdefgh");
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 6);
    buf.set_cursor_pos(Some(6), Some(0));

    assert_eq!(
        widen_last_cell(&mut buf),
        AttachOutcome::Applied(CellWidth::Double)
    );

    assert_eq!(buf.rows().len(), 1, "nothing was pushed");
    assert_eq!(buf.max_scroll_offset(), 0);
    assert_eq!(text_at(&buf, 0, 0), "a");
    assert_eq!(text_at(&buf, 0, 1), "b");
    assert_eq!(text_at(&buf, 0, 2), "e\u{FE0F}");
    assert_eq!(text_at(&buf, 0, 6), "g");
    assert_eq!(text_at(&buf, 0, 7), "h");
    for col in 4..6 {
        assert_eq!(
            buf.rows()[0].resolve_cell(col).tchar(),
            &TChar::Space,
            "margin column {col} was cleared by the scroll"
        );
    }
    assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (4, 0));
}

// ── apply_attach: widening from outside the margins ──────────────────────

/// A ten by three grid holding `abcdefghij`, `klmnopqrst` and `uvwxyz0123`,
/// with DECLRMM margins on columns 3 to 5 and the cursor at `(x, 2)`.
fn grid_with_margins_cursor_at(x: usize) -> Buffer {
    let mut buf = Buffer::new(10, 3);
    for (row, text) in ["abcdefghij", "klmnopqrst", "uvwxyz012"].iter().enumerate() {
        buf.set_cursor_pos(Some(0), Some(row));
        write(&mut buf, text);
    }
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(3, 5);
    buf.set_cursor_pos(Some(x), Some(2));
    buf
}

fn screen_texts(buf: &Buffer) -> Vec<String> {
    (0..3)
        .map(|row| {
            (0..10)
                .map(|col| {
                    let text = buf.rows()[row].resolve_cell(col).into_utf8(buf.clusters());
                    if text.is_empty() {
                        " ".to_owned()
                    } else {
                        text
                    }
                })
                .collect()
        })
        .collect()
}

#[test]
fn widening_the_last_cell_from_outside_the_margins_wraps_like_text() {
    // Text written right of the right margin runs to the screen edge, and a
    // wide character that does not fit wraps onto the same bottom row at the
    // left margin without scrolling (xterm `WrapLine`: `xtermIndex` is a
    // cursor down that stops at the bottom margin, then the left margin).
    let mut by_text = grid_with_margins_cursor_at(9);
    by_text.insert_clusters(&[double('\u{4e2d}')]);

    let mut by_widening = grid_with_margins_cursor_at(9);
    write(&mut by_widening, "e");
    assert_pending_at(&by_widening, 9, by_widening.cursor().pos.y);
    assert_eq!(
        widen_last_cell(&mut by_widening),
        AttachOutcome::Applied(CellWidth::Double)
    );

    for buf in [&by_text, &by_widening] {
        assert_eq!(buf.rows().len(), 3, "nothing scrolled or was pushed");
        assert_eq!(buf.max_scroll_offset(), 0);
        assert_eq!(screen_texts(buf)[0], "abcdefghij");
        assert_eq!(screen_texts(buf)[1], "klmnopqrst");
        assert_eq!(
            &roles(&buf.rows()[2])[2..4],
            &[CellRole::WideHead, CellRole::WideContinuation]
        );
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (4, 2));
    }
    assert_eq!(text_at(&by_text, 2, 2), "\u{4e2d}");
    assert_eq!(text_at(&by_widening, 2, 2), "e\u{FE0F}");
    assert_eq!(screen_texts(&by_widening)[2].chars().next(), Some('u'));
}

#[test]
fn widening_the_last_cell_of_the_row_above_from_outside_the_margins_matches_text() {
    let mut by_text = grid_with_margins_cursor_at(9);
    by_text.set_cursor_pos(Some(9), Some(1));
    by_text.insert_clusters(&[double('\u{4e2d}')]);

    let mut by_widening = grid_with_margins_cursor_at(9);
    by_widening.set_cursor_pos(Some(9), Some(1));
    write(&mut by_widening, "e");
    assert_eq!(
        widen_last_cell(&mut by_widening),
        AttachOutcome::Applied(CellWidth::Double)
    );

    for buf in [&by_text, &by_widening] {
        assert_eq!(buf.rows().len(), 3);
        assert_eq!(
            &roles(&buf.rows()[2])[2..4],
            &[CellRole::WideHead, CellRole::WideContinuation]
        );
        assert_eq!((buf.cursor().pos.x, buf.cursor().pos.y), (4, 2));
    }
}
