// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: a placement relative to a virtual placement protects the rows it
//! covers when a primary-screen resize drops blank rows from the bottom.
//!
//! Such a child has no position of its own; it is positioned from the
//! placeholder cells that show its parent on the live screen. A child can sit
//! below its parent on rows that hold no cells, so the rows it covers are the
//! only thing keeping them from being dropped as blank padding. A child whose
//! parent no placeholder shows protects nothing, as a delete does not see it
//! either.
//!
//! The placeholders are read from the live window and from the rows above it
//! that the drop could bring on screen, as many as the drop may remove. The
//! cursor is kept above the live window the resize computes, so the resize
//! needs to drop blank rows.

use freminal_common::buffer_states::{
    cell_width::CellWidth,
    format_tag::FormatTag,
    row_number::RowNumber,
    tchar::{TCHAR_MAX_UTF8_LEN, TChar},
    unicode_cells::Cluster,
};
use freminal_common::colors::TerminalColor;

use crate::{
    buffer::Buffer,
    image_store::{ImageProtocol, ImageSizeMode},
    placement_store::{
        Placement, PlacementAnchor, PlacementInstance, PlacementKey, PlacementSize,
        PlacementsGeneration, RowClip,
    },
};

/// The foreground colour naming the parent's image, 50.
const PARENT_FG: TerminalColor = TerminalColor::PaletteIndex(50);
/// The underline colour naming the parent's placement id, 2.
const PARENT_PID: TerminalColor = TerminalColor::PaletteIndex(2);
/// The mark for table index 0 (the first row of the virtual placement).
const ROW_MARK: char = '\u{0305}';

const WIDTH: usize = 12;
const HEIGHT: usize = 6;

const fn one_cell() -> PlacementSize {
    PlacementSize {
        cols: 1,
        rows: 1,
        mode: ImageSizeMode::ExplicitCells,
    }
}

/// A primary screen whose `HEIGHT` rows all exist, the cursor on row 0.
fn screen() -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(50);
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.rows().len(), HEIGHT, "setup: every screen row exists");
    buf
}

/// Write the placeholder of the virtual placement `(50, 2)` at `(row, col)`.
fn put_placeholder(buf: &mut Buffer, (row, col): (usize, usize)) {
    buf.set_cursor_pos(Some(col), Some(row));
    let mut tag = FormatTag::default();
    tag.colors.color = PARENT_FG;
    tag.colors.underline_color = PARENT_PID;
    buf.set_format(tag);
    let text = TChar::from_cluster(&format!("\u{10EEEE}{ROW_MARK}"), buf.clusters_mut());
    buf.insert_clusters(&[Cluster {
        text,
        width: CellWidth::Single,
    }]);
    buf.set_format(FormatTag::default());
}

/// Write the placeholder of the virtual placement `(50, 2)` at `(row, col)`
/// with trailing marks the resolver ignores, so its text is too long to store
/// inline in the cell and the cell holds an id into the cluster table.
///
/// The three marks that carry a value are all table index 0 (row 0, column 0,
/// no image id byte), so it names the same tile as [`put_placeholder`]; the two
/// 4-byte marks after them are beyond the slots the resolver reads.
fn put_cluster_backed_placeholder(buf: &mut Buffer, (row, col): (usize, usize)) {
    buf.set_cursor_pos(Some(col), Some(row));
    let mut tag = FormatTag::default();
    tag.colors.color = PARENT_FG;
    tag.colors.underline_color = PARENT_PID;
    buf.set_format(tag);
    let long = format!("\u{10EEEE}{ROW_MARK}{ROW_MARK}{ROW_MARK}\u{1D185}\u{1D186}");
    assert!(
        long.len() > TCHAR_MAX_UTF8_LEN,
        "setup: the text is too long to store inline"
    );
    let text = TChar::from_cluster(&long, buf.clusters_mut());
    assert!(
        matches!(text, TChar::Cluster(_)),
        "setup: the placeholder cell is cluster-backed"
    );
    buf.insert_clusters(&[Cluster {
        text,
        width: CellWidth::Single,
    }]);
    buf.set_format(FormatTag::default());
}

/// Register the virtual placement `(50, 2)`.
fn register_parent(buf: &mut Buffer) -> PlacementInstance {
    buf.register_virtual_placement(
        PlacementKey {
            image_id: 50,
            placement_id: 2,
        },
        one_cell(),
        0,
    )
    .instance
}

fn relative(image_id: u64, anchor: PlacementAnchor) -> Placement {
    Placement {
        key: PlacementKey {
            image_id,
            placement_id: 0,
        },
        instance: PlacementInstance::new(),
        protocol: ImageProtocol::Kitty,
        image_number: None,
        anchor,
        size: one_cell(),
        z_index: 0,
        source_crop: None,
        subcell_offset: None,
        clip: RowClip::default(),
        revision: PlacementsGeneration::default(),
    }
}

/// Store a one-cell child of the virtual placement `parent`, `v` rows down.
fn child_of_virtual(buf: &mut Buffer, parent: PlacementInstance, v: i32) -> PlacementInstance {
    buf.place_relative_image(relative(
        9,
        PlacementAnchor::RelativeToVirtual { parent, h: 0, v },
    ))
    .expect("a relative-to-virtual anchor is always accepted")
    .instance
}

/// Store a one-cell child of the stored placement `parent`, `v` rows down.
fn child_of_child(buf: &mut Buffer, parent: PlacementInstance, v: i32) -> PlacementInstance {
    buf.place_relative_image(relative(
        10,
        PlacementAnchor::RelativeToPlacement { parent, h: 0, v },
    ))
    .expect("a relative anchor to a stored parent is accepted")
    .instance
}

/// The index of the row `instance` resolves to, `None` when it resolves
/// nowhere or its row is no longer stored.
fn resolved_index(buf: &Buffer, instance: PlacementInstance) -> Option<usize> {
    let row: RowNumber = buf
        .resolved_placements()
        .iter()
        .find(|p| p.instance == instance)?
        .origin_row;
    buf.row_index_of(row)
}

fn text(s: &str) -> Vec<TChar> {
    s.chars().map(|c| TChar::Ascii(c as u8)).collect()
}

/// A screen with `A` on row 0, the placeholder at row 3 and the cursor back on
/// row 0: a shrink to three rows needs three rows gone and finds the
/// placeholder in the window it keeps.
fn placeholder_below_cursor() -> Buffer {
    let mut buf = screen();
    buf.insert_text(&text("A"));
    put_placeholder(&mut buf, (3, 0));
    buf.set_cursor_pos(Some(0), Some(0));
    buf
}

/// A screen whose first line is twelve characters wide, with the placeholder at
/// row 3 and the cursor in that line: narrowing to six columns wraps the line
/// onto a second row, which needs one blank row below to go.
fn wide_line_over_placeholder() -> Buffer {
    let mut buf = screen();
    buf.insert_text(&text("0123456789AB"));
    put_placeholder(&mut buf, (3, 0));
    buf.set_cursor_pos(Some(2), Some(0));
    buf
}

#[test]
fn a_child_below_the_placeholder_survives_a_height_shrink() {
    let mut buf = placeholder_below_cursor();
    let parent = register_parent(&mut buf);
    // Two rows below the placeholder: the last row, which holds no cells.
    let child = child_of_virtual(&mut buf, parent, 2);
    assert_eq!(
        resolved_index(&buf, child),
        Some(HEIGHT - 1),
        "setup: the child is on the last row"
    );

    let _ = buf.set_size(WIDTH, 3, 0);

    assert_eq!(
        buf.rows().len(),
        HEIGHT,
        "no row the child covers is dropped"
    );
    assert_eq!(resolved_index(&buf, child), Some(HEIGHT - 1));
}

/// The parked primary's resize reads the placeholder cells to find the rows a
/// child of a virtual placement covers, and a cluster-backed placeholder can
/// only be read through the buffer's cluster table: the resize must be handed
/// that table, not an empty one.
#[test]
fn a_child_of_a_cluster_backed_placeholder_survives_a_height_shrink_while_the_primary_is_parked() {
    let mut buf = screen();
    buf.insert_text(&text("A"));
    put_cluster_backed_placeholder(&mut buf, (3, 0));
    buf.set_cursor_pos(Some(0), Some(0));
    let parent = register_parent(&mut buf);
    // Two rows below the placeholder: the last row, which holds no cells.
    let child = child_of_virtual(&mut buf, parent, 2);
    assert_eq!(
        resolved_index(&buf, child),
        Some(HEIGHT - 1),
        "setup: the child is on the last row"
    );

    // Park the primary, then shrink while the alternate screen is up: the
    // primary's blank-row drop runs on the parked screen.
    buf.switch_to_alternate();
    let _ = buf.set_size(WIDTH, 3, 0);
    buf.switch_to_primary();

    assert_eq!(
        buf.rows().len(),
        HEIGHT,
        "no row the child covers is dropped from the parked primary"
    );
    assert_eq!(resolved_index(&buf, child), Some(HEIGHT - 1));
    buf.debug_assert_invariants();
}

#[test]
fn a_child_below_the_placeholder_survives_a_narrowing() {
    let mut buf = wide_line_over_placeholder();
    let parent = register_parent(&mut buf);
    let child = child_of_virtual(&mut buf, parent, 2);

    let _ = buf.set_size(6, HEIGHT, 0);

    // The first line wraps onto a second row, so the buffer is one row longer
    // and the child, two rows below the placeholder, is on its last row.
    assert_eq!(buf.rows().len(), HEIGHT + 1, "the child's row is kept");
    assert_eq!(resolved_index(&buf, child), Some(HEIGHT));
}

#[test]
fn a_chained_child_survives_a_height_shrink() {
    let mut buf = placeholder_below_cursor();
    let parent = register_parent(&mut buf);
    let child = child_of_virtual(&mut buf, parent, 1);
    // One more row down: the last row.
    let grandchild = child_of_child(&mut buf, child, 1);

    let _ = buf.set_size(WIDTH, 3, 0);

    assert_eq!(buf.rows().len(), HEIGHT, "the chained child's row is kept");
    assert_eq!(resolved_index(&buf, grandchild), Some(HEIGHT - 1));
}

#[test]
fn a_chained_child_survives_a_narrowing() {
    let mut buf = wide_line_over_placeholder();
    let parent = register_parent(&mut buf);
    let child = child_of_virtual(&mut buf, parent, 1);
    let grandchild = child_of_child(&mut buf, child, 1);

    let _ = buf.set_size(6, HEIGHT, 0);

    assert_eq!(buf.rows().len(), HEIGHT + 1);
    assert_eq!(resolved_index(&buf, grandchild), Some(HEIGHT));
}

#[test]
fn a_child_whose_parent_has_no_placeholder_protects_no_row() {
    let mut buf = screen();
    buf.insert_text(&text("A"));
    buf.set_cursor_pos(Some(0), Some(0));
    let parent = register_parent(&mut buf);
    // The virtual placement exists, but no placeholder shows it.
    let child = child_of_virtual(&mut buf, parent, 4);

    let _ = buf.set_size(WIDTH, 3, 0);

    assert_eq!(buf.rows().len(), 3, "the shrink drops its three rows");
    assert_eq!(resolved_index(&buf, child), None);
}

#[test]
fn a_chained_child_of_a_parent_with_no_placeholder_protects_no_row() {
    let mut buf = screen();
    buf.insert_text(&text("A"));
    buf.set_cursor_pos(Some(0), Some(0));
    let parent = register_parent(&mut buf);
    let child = child_of_virtual(&mut buf, parent, 2);
    let grandchild = child_of_child(&mut buf, child, 2);

    let _ = buf.set_size(WIDTH, 3, 0);

    assert_eq!(buf.rows().len(), 3);
    assert_eq!(resolved_index(&buf, grandchild), None);
}

#[test]
fn rows_below_the_rows_of_a_virtual_child_are_still_dropped() {
    let mut buf = placeholder_below_cursor();
    let parent = register_parent(&mut buf);
    // One row below the placeholder: the row after it is blank padding.
    let child = child_of_virtual(&mut buf, parent, 1);

    let _ = buf.set_size(WIDTH, 3, 0);

    assert_eq!(buf.rows().len(), HEIGHT - 1, "only the last row goes");
    assert_eq!(resolved_index(&buf, child), Some(HEIGHT - 2));
}

/// A screen with the placeholder on row 1 and the cursor right after it, so
/// the cursor's line starts on row 1. A shrink to three rows puts the window
/// at rows 3..6 and may drop two rows (those the window start sits above the
/// line), reaching up to row 1.
fn placeholder_on_the_cursor_row() -> Buffer {
    let mut buf = screen();
    put_placeholder(&mut buf, (1, 0));
    buf
}

#[test]
fn a_child_of_a_placeholder_above_the_window_but_within_the_drop_limit_is_protected() {
    let mut buf = placeholder_on_the_cursor_row();
    let parent = register_parent(&mut buf);
    // Three rows below the placeholder: row 4, which holds no cells.
    let child = child_of_virtual(&mut buf, parent, 3);

    let _ = buf.set_size(WIDTH, 3, 0);

    assert_eq!(buf.rows().len(), HEIGHT - 1, "row 4 stays, only row 5 goes");
    assert_eq!(resolved_index(&buf, child), Some(HEIGHT - 2));
}

#[test]
fn a_child_of_a_placeholder_further_above_than_the_drop_limit_protects_no_row() {
    let mut buf = screen();
    put_placeholder(&mut buf, (0, 0));
    buf.set_cursor_pos(Some(0), Some(1));
    let parent = register_parent(&mut buf);
    // Four rows below the placeholder: row 4. The drop may remove two rows,
    // so the placeholder on row 0 is above every row that could be on screen.
    let child = child_of_virtual(&mut buf, parent, 4);

    let _ = buf.set_size(WIDTH, 3, 0);

    assert_eq!(buf.rows().len(), HEIGHT - 2, "rows 4 and 5 both go");
    assert_eq!(resolved_index(&buf, child), None);
}

#[test]
fn a_child_of_a_placeholder_on_a_wrapped_line_above_the_window_is_protected() {
    let mut buf = screen();
    // A twelve-cell line starting with the placeholder: narrowing wraps it onto
    // a second row, so the window starts one row below the placeholder's row.
    put_placeholder(&mut buf, (0, 0));
    buf.set_cursor_pos(Some(1), Some(0));
    buf.insert_text(&text("123456789AB"));
    buf.set_cursor_pos(Some(2), Some(0));
    let parent = register_parent(&mut buf);
    // Six rows below the placeholder: the last row once the line has wrapped.
    let child = child_of_virtual(&mut buf, parent, 6);

    let _ = buf.set_size(6, HEIGHT, 0);

    assert_eq!(buf.rows().len(), HEIGHT + 1, "the child's row is kept");
    assert_eq!(resolved_index(&buf, child), Some(HEIGHT));
}

/// A twelve-cell line that starts with the placeholder and wraps onto a second
/// row, pushed so its first row is scrollback and the cursor sits on the
/// continuation row at the top of the window. The idle tick then compresses the
/// scrollback row.
///
/// The cursor's line starts on that compressed row, so a shrink may drop as
/// many blank rows as the window start lies below it, reading the placeholder
/// from the compressed row.
fn placeholder_on_a_compressed_scrollback_row() -> Buffer {
    let mut buf = screen();
    put_placeholder(&mut buf, (0, 0));
    buf.set_cursor_pos(Some(1), Some(0));
    buf.insert_text(&text("123456789AB"));
    buf.insert_text(&text("CD"));
    assert_eq!(buf.cursor_screen_pos().y, 1, "setup: the line wrapped");
    // One line feed at the bottom pushes a row: the line's first row becomes
    // scrollback and its continuation the window's top row.
    buf.set_cursor_pos(Some(0), Some(HEIGHT - 1));
    buf.handle_lf();
    buf.set_cursor_pos(Some(2), Some(0));
    assert_eq!(buf.visible_window_start(0), 1, "setup: one scrollback row");
    assert!(buf.compact_idle_scrollback(usize::MAX) > 0, "setup");
    assert_eq!(buf.compress_idle_scrollback(usize::MAX), 1, "setup");
    assert!(
        buf.rows()[0].is_evicted(),
        "setup: the placeholder's row is compressed"
    );
    buf
}

#[test]
fn a_child_of_a_placeholder_on_a_compressed_scrollback_row_survives_a_height_shrink() {
    let mut buf = placeholder_on_a_compressed_scrollback_row();
    let parent = register_parent(&mut buf);
    // Four rows below the placeholder on row 0: row 4, which holds no cells.
    let child = child_of_virtual(&mut buf, parent, 4);

    let _ = buf.set_size(WIDTH, 3, 0);

    assert_eq!(
        resolved_index(&buf, child),
        Some(4),
        "the child's row is kept"
    );
    assert_eq!(buf.rows().len(), 5, "only the rows below it go");
    buf.debug_assert_invariants();
}
