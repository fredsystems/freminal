// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The width stored with a cell decides its columns.
//!
//! Text reaches the buffer as clusters that carry their own width. Whatever
//! the text would measure on its own, the buffer places, wraps, erases,
//! deletes and reflows by the stored width. These tests use glyphs whose
//! natural width disagrees with the width given to them, so a recomputation
//! from the text would give a different answer.

use freminal_buffer::buffer::Buffer;
use freminal_buffer::cell::CellRole;
use freminal_buffer::row::Row;
use freminal_common::buffer_states::cell_width::CellWidth;
use freminal_common::buffer_states::format_tag::FormatTag;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::unicode_cells::Cluster;

fn cluster(c: char, width: CellWidth) -> Cluster {
    Cluster {
        text: TChar::from(c),
        width,
    }
}

/// A natural width of one column, stored as two.
fn widened(c: char) -> Cluster {
    cluster(c, CellWidth::Double)
}

/// A natural width of two columns, stored as one.
fn narrowed() -> Cluster {
    cluster('\u{4e2d}', CellWidth::Single)
}

fn roles(row: &Row) -> Vec<CellRole> {
    row.cells()
        .iter()
        .map(freminal_buffer::cell::Cell::role)
        .collect()
}

// ── Insertion ────────────────────────────────────────────────────────────

#[test]
fn a_narrow_glyph_stored_double_takes_a_head_and_a_continuation() {
    let mut buf = Buffer::new(10, 3);
    buf.insert_clusters(&[widened('a'), cluster('b', CellWidth::Single)]);

    let row = &buf.rows()[0];
    assert_eq!(
        &roles(row)[..3],
        &[
            CellRole::WideHead,
            CellRole::WideContinuation,
            CellRole::Narrow
        ]
    );
    assert_eq!(row.cells()[0].tchar(), &TChar::from('a'));
    assert_eq!(row.cells()[2].tchar(), &TChar::from('b'));
    assert_eq!(buf.cursor().pos.x, 3);
}

#[test]
fn a_wide_glyph_stored_single_takes_one_column() {
    let mut buf = Buffer::new(10, 3);
    buf.insert_clusters(&[narrowed(), cluster('b', CellWidth::Single)]);

    let row = &buf.rows()[0];
    assert_eq!(
        &roles(row)[..2],
        &[CellRole::Narrow, CellRole::Narrow],
        "the glyph's natural width must not add a continuation"
    );
    assert_eq!(row.cells()[1].tchar(), &TChar::from('b'));
    assert_eq!(buf.cursor().pos.x, 2);
}

#[test]
fn wrapping_uses_the_stored_width() {
    // Width 3: `x`, `y`, then a glyph stored Double does not fit in the one
    // column left, so it wraps even though it is ASCII.
    let mut buf = Buffer::new(3, 3);
    buf.insert_clusters(&[
        cluster('x', CellWidth::Single),
        cluster('y', CellWidth::Single),
        widened('z'),
    ]);
    assert_eq!(buf.rows()[0].cells().len(), 2);
    assert_eq!(buf.rows()[1].cells()[0].tchar(), &TChar::from('z'));
    assert!(buf.rows()[1].cells()[0].is_head());

    // The converse: a wide glyph stored Single fits in that last column.
    let mut buf = Buffer::new(3, 3);
    buf.insert_clusters(&[
        cluster('x', CellWidth::Single),
        cluster('y', CellWidth::Single),
        narrowed(),
    ]);
    assert_eq!(buf.rows()[0].cells().len(), 3);
    assert_eq!(buf.rows()[0].cells()[2].tchar(), &TChar::from('\u{4e2d}'));
    assert_eq!(buf.cursor().pos.y, 0);
}

#[test]
fn a_glyph_stored_double_is_unplaceable_on_a_one_column_row() {
    let mut buf = Buffer::new(1, 3);
    buf.insert_clusters(&[widened('a'), cluster('b', CellWidth::Single)]);

    assert_eq!(buf.rows()[0].cells()[0].tchar(), &TChar::from('b'));
    assert_eq!(buf.rows()[0].cells()[0].role(), CellRole::Narrow);
}

#[test]
fn the_text_wrapper_takes_two_columns_for_a_glyph_rated_three() {
    // KHMER SIGN BEYYAL is three columns to `unicode-width`. A cell never
    // spans more than two columns, so it gets a head and one continuation.
    let mut buf = Buffer::new(10, 3);
    buf.insert_text(&[TChar::from('\u{17D8}'), TChar::from('x')]);

    let row = &buf.rows()[0];
    assert_eq!(
        &roles(row)[..3],
        &[
            CellRole::WideHead,
            CellRole::WideContinuation,
            CellRole::Narrow
        ]
    );
    assert_eq!(row.cells()[2].tchar(), &TChar::from('x'));
    assert_eq!(buf.cursor().pos.x, 3);
    assert_eq!(row.row_width(), 2);
}

// ── Erase and delete ─────────────────────────────────────────────────────

#[test]
fn erasing_a_head_stored_double_takes_its_continuation() {
    let mut row = Row::new(10);
    let tag = FormatTag::default();
    row.insert_clusters(0, &[widened('a'), cluster('b', CellWidth::Single)], &tag);

    row.erase_cells_at(0, 1, &tag);

    assert!(
        row.cells().iter().all(|c| !c.is_continuation()),
        "no continuation may be left behind"
    );
    assert_eq!(row.cells()[2].tchar(), &TChar::from('b'));
}

#[test]
fn deleting_a_head_stored_double_removes_both_of_its_columns() {
    let mut row = Row::new(10);
    let tag = FormatTag::default();
    row.insert_clusters(
        0,
        &[
            widened('a'),
            cluster('b', CellWidth::Single),
            cluster('c', CellWidth::Single),
        ],
        &tag,
    );

    row.delete_cells_at(0, 1, &tag);

    assert_eq!(row.cells()[0].tchar(), &TChar::from('b'));
    assert_eq!(row.cells()[1].tchar(), &TChar::from('c'));
    assert!(row.cells().iter().all(|c| !c.is_continuation()));
}

#[test]
fn erasing_a_wide_glyph_stored_single_touches_one_column() {
    let mut row = Row::new(10);
    let tag = FormatTag::default();
    row.insert_clusters(0, &[narrowed(), cluster('b', CellWidth::Single)], &tag);

    row.erase_cells_at(0, 1, &tag);

    assert_eq!(row.cells()[0].tchar(), &TChar::Space);
    assert_eq!(row.cells()[1].tchar(), &TChar::from('b'));
}

#[test]
fn row_width_counts_the_stored_width_of_a_head() {
    let mut row = Row::new(10);
    row.insert_clusters(0, &[widened('a')], &FormatTag::default());
    assert_eq!(row.row_width(), 2);
}

// ── Reflow ───────────────────────────────────────────────────────────────

#[test]
fn reflow_keeps_stored_double_glyphs_as_two_columns() {
    // Three glyphs of two columns fill a 6-column row. Narrowing to four
    // columns fits two per row; a recomputation from the ASCII text would
    // pack four per row.
    let mut buf = Buffer::new(6, 4);
    buf.insert_clusters(&[widened('a'), widened('b'), widened('c')]);

    buf.set_size(4, 4, 0);

    let first = &buf.rows()[0];
    assert_eq!(
        roles(first),
        vec![
            CellRole::WideHead,
            CellRole::WideContinuation,
            CellRole::WideHead,
            CellRole::WideContinuation
        ]
    );
    let second = &buf.rows()[1];
    assert_eq!(second.cells()[0].tchar(), &TChar::from('c'));
    assert!(second.cells()[0].is_head());
}

#[test]
fn reflow_keeps_wide_glyphs_stored_single_as_one_column() {
    // Four glyphs of one column in a 4-column row; narrowing to two columns
    // fits two per row. A recomputation from the CJK text would see width two.
    let mut buf = Buffer::new(4, 4);
    buf.insert_clusters(&[narrowed(), narrowed(), narrowed(), narrowed()]);

    buf.set_size(2, 4, 0);

    assert_eq!(
        roles(&buf.rows()[0]),
        vec![CellRole::Narrow, CellRole::Narrow]
    );
    assert_eq!(
        roles(&buf.rows()[1]),
        vec![CellRole::Narrow, CellRole::Narrow]
    );
}
