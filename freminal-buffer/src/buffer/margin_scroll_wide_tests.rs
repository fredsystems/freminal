// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: a line move confined by left and right margins (SU, SD, IL, DL and
//! RI at the top margin) blanks a wide glyph that straddles a margin, whole
//! and with the erase tag, as xterm's `scrollInMargins` does.
//!
//! The grid is ten columns by five rows with the margins on columns 3 to 6.
//! A straddling row reads `ab中cd中`: the first glyph has its head on column 2
//! and its continuation on the left margin, the second has its head on the
//! right margin and its continuation on column 7. Every other row reads
//! `abcdefgh`.

use std::sync::Arc;

use freminal_common::{
    buffer_states::{
        cursor::StateColors, format_tag::FormatTag, kitty_graphics::ImageUsageHint,
        modes::declrmm::Declrmm, tchar::TChar,
    },
    colors::TerminalColor,
};

use crate::{
    buffer::{Buffer, images::native_size},
    cell::{Cell, CellRole},
    image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id,
        next_placement_instance_id,
    },
    row::RowBlocks,
};

const ROWS: usize = 5;
const LEFT: usize = 3;
const RIGHT: usize = 6;

/// A line move under test.
#[derive(Clone, Copy, Debug)]
enum Move {
    Su,
    Sd,
    Il,
    Dl,
    Ri,
}

const ALL_MOVES: [Move; 5] = [Move::Su, Move::Sd, Move::Il, Move::Dl, Move::Ri];

fn write_row(buf: &mut Buffer, row: usize, text: &str) {
    buf.set_cursor_pos(Some(0), Some(row));
    let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
    buf.insert_text(&cells);
}

/// The grid, with the straddling text on row `straddling` when it is given,
/// and the margins set. The cursor is on the top row at the left margin.
fn grid(straddling: Option<usize>) -> Buffer {
    let mut buf = Buffer::new(10, ROWS);
    for row in 0..ROWS {
        let text = if straddling == Some(row) {
            "ab中cd中"
        } else {
            "abcdefgh"
        };
        write_row(&mut buf, row, text);
    }
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(LEFT + 1, RIGHT + 1);
    buf.set_cursor_pos(Some(LEFT), Some(0));
    buf
}

fn run(buf: &mut Buffer, mv: Move) {
    match mv {
        Move::Su => buf.scroll_region_up_n(1),
        Move::Sd => buf.scroll_region_down_n(1),
        Move::Il => buf.insert_lines(1),
        Move::Dl => buf.delete_lines(1),
        Move::Ri => buf.handle_ri(),
    }
}

fn roles(buf: &Buffer, row: usize) -> Vec<CellRole> {
    buf.rows()[row].cells().iter().map(Cell::role).collect()
}

/// No row holds a head without its continuation or a continuation without a
/// head before it.
#[track_caller]
fn assert_no_orphans(buf: &Buffer) {
    for row in 0..ROWS {
        let roles = roles(buf, row);
        for (col, role) in roles.iter().enumerate() {
            match role {
                CellRole::WideHead => assert_eq!(
                    roles.get(col + 1),
                    Some(&CellRole::WideContinuation),
                    "head without a continuation on row {row} column {col}"
                ),
                CellRole::WideContinuation => assert!(
                    col > 0 && roles[col - 1] != CellRole::Narrow,
                    "continuation without a head on row {row} column {col}"
                ),
                CellRole::Narrow | CellRole::Multicell(_) => {}
            }
        }
    }
}

/// The cells on columns 2 and 7 of `row`, the halves outside the margins.
fn outside_halves(buf: &Buffer, row: usize) -> [Cell; 2] {
    [2, 7].map(|col| buf.rows()[row].resolve_cell(col))
}

#[test]
fn every_line_move_blanks_the_straddlers_of_a_row_that_is_a_source() {
    for mv in ALL_MOVES {
        // Row 2 is a source and a destination for each move.
        let mut buf = grid(Some(2));
        run(&mut buf, mv);
        assert_no_orphans(&buf);
        for cell in outside_halves(&buf, 2) {
            assert_eq!(cell.role(), CellRole::Narrow, "{mv:?}");
            assert_eq!(cell.tchar(), &TChar::Space, "{mv:?}");
        }
    }
}

#[test]
fn every_line_move_blanks_the_straddlers_of_a_row_that_only_receives() {
    for mv in ALL_MOVES {
        // Scrolling up, the bottom row only receives; scrolling down, the top
        // row does. A move that starts at the cursor row has the same two ends.
        for row in [0, ROWS - 1] {
            let mut buf = grid(Some(row));
            run(&mut buf, mv);
            assert_no_orphans(&buf);
            for cell in outside_halves(&buf, row) {
                assert_eq!(cell.role(), CellRole::Narrow, "{mv:?} row {row}");
                assert_eq!(cell.tchar(), &TChar::Space, "{mv:?} row {row}");
            }
        }
    }
}

#[test]
fn a_left_straddler_alone_is_blanked_whole() {
    let mut buf = Buffer::new(10, ROWS);
    for row in 0..ROWS {
        write_row(
            &mut buf,
            row,
            if row == 1 { "ab中cdefg" } else { "abcdefgh" },
        );
    }
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(LEFT + 1, RIGHT + 1);
    buf.scroll_region_up_n(1);
    assert_no_orphans(&buf);
    let [head, _] = outside_halves(&buf, 1);
    assert_eq!(head.tchar(), &TChar::Space);
}

#[test]
fn a_right_straddler_alone_is_blanked_whole() {
    let mut buf = Buffer::new(10, ROWS);
    for row in 0..ROWS {
        write_row(
            &mut buf,
            row,
            if row == 1 { "abcdef中" } else { "abcdefgh" },
        );
    }
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(LEFT + 1, RIGHT + 1);
    buf.scroll_region_down_n(1);
    assert_no_orphans(&buf);
    let [_, tail] = outside_halves(&buf, 1);
    assert_eq!(tail.tchar(), &TChar::Space);
}

#[test]
fn the_blanked_halves_carry_the_background_of_the_erase_tag() {
    for mv in ALL_MOVES {
        let mut buf = grid(Some(2));
        buf.current_tag.colors = StateColors::default().with_background_color(TerminalColor::Red);
        run(&mut buf, mv);
        for cell in outside_halves(&buf, 2) {
            assert_eq!(
                cell.tag().colors.background_color,
                TerminalColor::Red,
                "{mv:?}"
            );
        }
    }
}

fn image_of_one_cell() -> InlineImage {
    InlineImage {
        id: next_image_id(),
        pixels: Arc::from(vec![0u8; 4]),
        pixel_format: ImagePixelFormat::Rgba8,
        width_px: 8,
        height_px: 16,
        frames: Vec::new(),
        root_gap_ms: 0,
        animation: AnimationControl::default(),
        usage_hint: ImageUsageHint::Persistent,
    }
}

/// Place a one-cell sixel image on `(row, col)` and return its id.
fn place_at(buf: &mut Buffer, (row, col): (usize, usize)) -> u64 {
    let image = image_of_one_cell();
    let id = image.id;
    buf.image_store_mut().insert(image);
    buf.place_image_at(
        id,
        row,
        col,
        native_size(1, 1),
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

fn is_placed(buf: &Buffer, id: u64) -> bool {
    buf.placements().iter().any(|p| p.key.image_id == id)
}

#[test]
fn a_placement_over_the_outside_half_of_a_straddler_is_deleted() {
    for col in [2, 7] {
        let mut buf = grid(Some(2));
        let id = place_at(&mut buf, (2, col));
        // Placing an image blanks the cells it covers, so put the text back
        // under it, below the level of the overwrite rules.
        let text: Vec<TChar> = "ab中cd中".chars().map(TChar::from).collect();
        buf.rows[2].insert_text(0, &text, &FormatTag::default());
        assert!(is_placed(&buf, id));
        buf.scroll_region_up_n(1);
        assert!(!is_placed(&buf, id), "column {col}");
    }
}

#[test]
fn a_placement_beside_a_row_with_no_straddler_survives_a_move_that_blanks_another() {
    // Row 1 has the straddlers; the placement is on column 2 of row 3, which
    // has none and whose cells the move does not change.
    for mv in [Move::Su, Move::Sd] {
        let mut buf = grid(Some(1));
        let id = place_at(&mut buf, (3, 2));
        run(&mut buf, mv);
        assert!(is_placed(&buf, id), "{mv:?}");
    }
}

#[test]
fn a_placement_outside_the_margins_beside_no_straddler_is_kept() {
    let mut buf = grid(None);
    let id = place_at(&mut buf, (2, 0));
    buf.scroll_region_up_n(1);
    assert!(is_placed(&buf, id));
}

#[test]
fn blanking_a_straddler_leaves_the_block_marks_alone() {
    for mv in ALL_MOVES {
        let mut buf = grid(Some(2));
        buf.rows[2].raise_blocks(RowBlocks::Tall);
        let before: Vec<RowBlocks> = buf.rows().iter().map(crate::row::Row::blocks).collect();
        run(&mut buf, mv);
        let after: Vec<RowBlocks> = buf.rows().iter().map(crate::row::Row::blocks).collect();
        assert_eq!(before, after, "{mv:?}");
    }
}

#[test]
fn a_margin_scroll_with_no_straddler_changes_no_cell_it_did_not_have_to() {
    // A glyph wholly inside the margins, on columns 4 and 5.
    let mut buf = Buffer::new(10, ROWS);
    for row in 0..ROWS {
        write_row(&mut buf, row, "abcd中fgh");
    }
    buf.set_declrmm(Declrmm::Enabled);
    buf.set_left_right_margins(LEFT + 1, RIGHT + 1);
    let before: Vec<Vec<Cell>> = buf.rows().iter().map(|r| r.cells().to_vec()).collect();
    buf.scroll_region_up_n(1);
    for (row, expected) in before.iter().enumerate().take(ROWS - 1) {
        assert_eq!(buf.rows()[row].cells(), expected.as_slice(), "row {row}");
    }
    // The last row lost its margin columns and kept the rest.
    let last = &buf.rows()[ROWS - 1];
    for col in [0, 1, 2, 7, 8] {
        assert_eq!(last.cells()[col], before[ROWS - 1][col], "column {col}");
    }
    assert_no_orphans(&buf);
}
