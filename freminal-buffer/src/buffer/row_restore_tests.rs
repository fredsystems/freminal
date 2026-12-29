// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: copying screen rows out of a buffer and writing them back.

use freminal_common::{
    buffer_states::{
        cell_width::WidthSource,
        cluster_table::{ClusterTable, MAX_CLUSTER_BYTES, MAX_MULTICELL_TEXT_BYTES},
        cursor::CursorPos,
        format_tag::FormatTag,
        modes::irm::Irm,
        tchar::TChar,
        text_sizing::{MulticellGeometry, TextScale, TextSizing},
    },
    colors::TerminalColor,
};

use crate::{
    buffer::{Buffer, MulticellBlock, RestoreOutcome},
    cell::Cell,
    row::{Row, RowBlocks, RowJoin, RowOrigin},
};

/// Write `text` at the cursor, interning clusters in `buf`'s table.
fn write(buf: &mut Buffer, text: &str) {
    let chars = TChar::from_vec(text.as_bytes(), buf.clusters_mut()).unwrap();
    buf.insert_text(&chars);
}

/// Move to the start of the next line.
fn next_line(buf: &mut Buffer) {
    buf.handle_cr();
    buf.handle_lf();
}

/// The text of `row`, without continuation fillers or trailing blanks.
fn row_text(buf: &Buffer, row: usize) -> String {
    let text: String = buf.rows()[row]
        .cells()
        .iter()
        .filter(|cell| !cell.is_continuation())
        .map(|cell| cell.into_utf8(buf.clusters()))
        .collect();
    text.trim_end().to_string()
}

/// Every filler directly follows a head and every head is directly followed by
/// its filler: the rule the `multicell_ops` fuzz target checks after every
/// operation.
fn assert_wide_glyphs_whole(row: &Row) {
    let cells = row.cells();
    for (col, cell) in cells.iter().enumerate() {
        if cell.is_continuation() {
            assert!(
                col.checked_sub(1).is_some_and(|prev| cells[prev].is_head()),
                "orphan filler at column {col}"
            );
        }
        if cell.is_head() {
            assert!(
                cells.get(col + 1).is_some_and(Cell::is_continuation),
                "head without filler at column {col}"
            );
        }
    }
}

/// A buffer of two lines of text, `first` and `second`, on screen rows 0 and 1.
fn two_lines(width: usize, height: usize, first: &str, second: &str) -> Buffer {
    let mut buf = Buffer::new(width, height);
    write(&mut buf, first);
    next_line(&mut buf);
    write(&mut buf, second);
    buf
}

#[test]
fn plain_text_round_trips_through_a_reset() {
    let mut buf = two_lines(20, 5, "hello", "world");
    let captured = buf.capture_visible_rows(0, 1).unwrap();
    assert_eq!(captured.row_count(), 2);
    assert_eq!(captured.width(), 20);

    buf.full_reset();
    assert_eq!(row_text(&buf, 0), "");

    assert_eq!(buf.restore_rows_at_top(&captured), RestoreOutcome::Restored);
    assert_eq!(row_text(&buf, 0), "hello");
    assert_eq!(row_text(&buf, 1), "world");
}

#[test]
fn rows_below_the_restored_ones_are_left_alone() {
    let mut buf = Buffer::new(20, 5);
    for text in ["a", "b", "c", "d"] {
        write(&mut buf, text);
        next_line(&mut buf);
    }
    let mut source = Buffer::new(20, 5);
    write(&mut source, "z");
    let captured = source.capture_visible_rows(0, 0).unwrap();

    buf.restore_rows_at_top(&captured);
    // Row 0 was replaced; rows 1 to 3 are as they were.
    assert_eq!(row_text(&buf, 0), "z");
    assert_eq!(row_text(&buf, 1), "b");
    assert_eq!(row_text(&buf, 3), "d");
}

#[test]
fn sgr_colours_are_kept() {
    let mut buf = Buffer::new(20, 5);
    let mut tag = FormatTag::default();
    tag.colors.color = TerminalColor::Red;
    tag.colors.background_color = TerminalColor::Custom(1, 2, 3);
    buf.set_format(tag);
    write(&mut buf, "red");
    let captured = buf.capture_visible_rows(0, 0).unwrap();

    buf.full_reset();
    buf.restore_rows_at_top(&captured);

    let cell = &buf.rows()[0].cells()[1];
    assert_eq!(cell.tag().colors.color, TerminalColor::Red);
    assert_eq!(
        cell.tag().colors.background_color,
        TerminalColor::Custom(1, 2, 3)
    );
    assert_eq!(row_text(&buf, 0), "red");
}

#[test]
fn a_wide_glyph_and_its_continuation_are_kept_whole() {
    let mut buf = Buffer::new(20, 5);
    write(&mut buf, "a\u{4E2D}b");
    let before: Vec<_> = buf.rows()[0].cells().to_vec();
    let captured = buf.capture_visible_rows(0, 0).unwrap();

    buf.full_reset();
    buf.restore_rows_at_top(&captured);

    let row = &buf.rows()[0];
    assert_eq!(row.cells(), before.as_slice());
    assert!(row.cells()[1].is_head());
    assert!(row.cells()[2].is_continuation());
    assert_wide_glyphs_whole(row);
    assert_eq!(row_text(&buf, 0), "a\u{4E2D}b");
}

#[test]
fn a_multi_codepoint_grapheme_survives_a_fresh_cluster_table() {
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let mut source = Buffer::new(20, 5);
    write(&mut source, &format!("x{family}y"));
    assert_eq!(source.clusters().len(), 1, "setup: the family is a cluster");
    let captured = source.capture_visible_rows(0, 0).unwrap();

    // A buffer whose table has none of the source's entries.
    let mut target = Buffer::new(20, 5);
    assert!(target.clusters().is_empty());
    assert_eq!(
        target.restore_rows_at_top(&captured),
        RestoreOutcome::Restored
    );

    assert_eq!(row_text(&target, 0), format!("x{family}y"));
    assert_eq!(target.clusters().len(), 1);
    assert_wide_glyphs_whole(&target.rows()[0]);
}

#[test]
fn a_cluster_in_the_table_is_reused_not_duplicated() {
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let mut buf = Buffer::new(20, 5);
    write(&mut buf, family);
    let captured = buf.capture_visible_rows(0, 0).unwrap();

    buf.full_reset();
    buf.restore_rows_at_top(&captured);

    assert_eq!(buf.clusters().len(), 1);
    assert_eq!(row_text(&buf, 0), family);
}

#[test]
fn a_soft_wrapped_line_keeps_its_join() {
    let mut buf = Buffer::new(10, 5);
    write(&mut buf, "abcdefghijklmno");
    assert_eq!(buf.rows()[0].join, RowJoin::NewLogicalLine);
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);
    assert_eq!(buf.rows()[1].origin, RowOrigin::SoftWrap);
    let captured = buf.capture_visible_rows(0, 1).unwrap();

    buf.full_reset();
    buf.restore_rows_at_top(&captured);

    assert_eq!(buf.rows()[0].origin, RowOrigin::HardBreak);
    assert_eq!(buf.rows()[0].join, RowJoin::NewLogicalLine);
    assert_eq!(buf.rows()[1].origin, RowOrigin::SoftWrap);
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);
    assert_eq!(row_text(&buf, 0), "abcdefghij");
    assert_eq!(row_text(&buf, 1), "klmno");
}

#[test]
fn a_capture_taller_than_the_screen_is_clipped() {
    let mut source = Buffer::new(10, 5);
    for text in ["one", "two", "three", "four"] {
        write(&mut source, text);
        next_line(&mut source);
    }
    let captured = source.capture_visible_rows(0, 3).unwrap();
    assert_eq!(captured.row_count(), 4);

    let mut target = Buffer::new(10, 2);
    assert_eq!(
        target.restore_rows_at_top(&captured),
        RestoreOutcome::Restored
    );

    assert_eq!(target.rows().len(), 2, "no row past the screen height");
    assert_eq!(row_text(&target, 0), "one");
    assert_eq!(row_text(&target, 1), "two");
}

#[test]
fn a_width_mismatch_writes_nothing() {
    let source = two_lines(20, 5, "hello", "world");
    let captured = source.capture_visible_rows(0, 1).unwrap();

    let mut target = Buffer::new(12, 5);
    assert_eq!(
        target.restore_rows_at_top(&captured),
        RestoreOutcome::WidthChanged
    );
    assert_eq!(target.rows().len(), 1);
    assert_eq!(target.rows()[0].cells(), []);
}

#[test]
fn an_unusable_range_captures_nothing() {
    let buf = two_lines(20, 5, "hello", "world");

    assert!(buf.capture_visible_rows(1, 0).is_none(), "empty range");
    assert!(buf.capture_visible_rows(0, 5).is_none(), "past the height");
    assert!(buf.capture_visible_rows(7, 9).is_none(), "wholly past");
    assert!(
        buf.capture_visible_rows(0, 3).is_none(),
        "rows the screen has not grown"
    );
    assert!(buf.capture_visible_rows(0, 1).is_some());
}

#[test]
fn capture_addresses_screen_rows_when_scrollback_exists() {
    let mut buf = Buffer::new(10, 3);
    for text in ["a", "b", "c", "d", "e"] {
        write(&mut buf, text);
        next_line(&mut buf);
    }
    // Lines have scrolled into scrollback, so screen row 0 is not buffer row 0.
    let top = buf.screen_row_index(0).unwrap();
    assert!(top > 0, "setup: scrollback exists");
    let expected = row_text(&buf, top);
    let captured = buf.capture_visible_rows(0, 0).unwrap();

    let mut target = Buffer::new(10, 3);
    target.restore_rows_at_top(&captured);
    assert_eq!(row_text(&target, 0), expected);
    assert_ne!(expected, "");
}

#[test]
fn restored_rows_are_marked_for_redraw() {
    let mut buf = two_lines(20, 5, "hello", "world");
    let captured = buf.capture_visible_rows(0, 1).unwrap();
    for row in 0..2 {
        buf.rows[row].mark_clean();
    }

    buf.restore_rows_at_top(&captured);

    assert!(buf.rows[0].dirty);
    assert!(buf.rows[1].dirty);
    assert!(buf.rows.cache()[0].is_none());
    assert!(buf.rows.cache()[1].is_none());
}

#[test]
fn the_cursor_is_not_moved() {
    let mut buf = two_lines(20, 5, "hello", "world");
    let captured = buf.capture_visible_rows(0, 1).unwrap();
    buf.set_cursor_pos(Some(3), Some(2));
    let before = buf.cursor.pos;

    buf.restore_rows_at_top(&captured);

    assert_eq!(buf.cursor.pos, before);
    assert_eq!(before, CursorPos { x: 3, y: 2 });
}

/// The four cells of a block two columns wide and two rows tall, as `[row][col]`.
fn two_by_two_block() -> [[Cell; 2]; 2] {
    let sizing = TextSizing {
        scale: TextScale::new(2).unwrap(),
        ..TextSizing::default()
    };
    let origin = MulticellGeometry::origin(sizing, 1).unwrap();
    assert_eq!((origin.columns(), origin.rows()), (2, 2));
    let cell = |dx, dy| {
        Cell::new_multicell(
            TChar::Space,
            FormatTag::default(),
            origin.with_offset(dx, dy).unwrap(),
            WidthSource::Explicit,
        )
    };
    [[cell(0, 0), cell(1, 0)], [cell(0, 1), cell(1, 1)]]
}

/// A buffer with the two-by-two block at the top left.
fn buffer_with_block() -> Buffer {
    let mut buf = Buffer::new(10, 4);
    write(&mut buf, "ab");
    next_line(&mut buf);
    write(&mut buf, "cd");
    for (row, cells) in two_by_two_block().into_iter().enumerate() {
        buf.rows[row].clear();
        for cell in cells {
            buf.rows[row].cells_mut_push(cell);
        }
    }
    buf
}

fn block_cells_in(buf: &Buffer, row: usize) -> usize {
    buf.rows()[row]
        .cells()
        .iter()
        .filter(|cell| cell.multicell().is_some())
        .count()
}

#[test]
fn a_block_inside_the_capture_is_kept_whole() {
    let buf = buffer_with_block();
    let captured = buf.capture_visible_rows(0, 1).unwrap();

    let mut target = Buffer::new(10, 4);
    target.restore_rows_at_top(&captured);

    assert_eq!(block_cells_in(&target, 0), 2);
    assert_eq!(block_cells_in(&target, 1), 2);
    for row in target.rows() {
        assert!(row.blocks() >= RowBlocks::of_cells(row.cells()));
    }
    assert_eq!(target.rows()[0].blocks(), RowBlocks::Tall);
}

#[test]
fn a_block_the_capture_cuts_is_blanked() {
    let buf = buffer_with_block();
    let captured = buf.capture_visible_rows(0, 0).unwrap();

    let mut target = Buffer::new(10, 4);
    target.restore_rows_at_top(&captured);

    assert_eq!(target.rows()[0].cells().len(), 2, "blanked, not dropped");
    assert_eq!(block_cells_in(&target, 0), 0);
}

#[test]
fn a_block_the_screen_height_cuts_is_blanked() {
    let buf = buffer_with_block();
    let captured = buf.capture_visible_rows(0, 1).unwrap();

    let mut target = Buffer::new(10, 1);
    target.restore_rows_at_top(&captured);

    assert_eq!(target.rows()[0].cells().len(), 2, "blanked, not dropped");
    assert_eq!(block_cells_in(&target, 0), 0);
}

#[test]
fn the_first_restored_row_never_continues_a_line_above_it() {
    let mut buf = Buffer::new(10, 5);
    write(&mut buf, "abcdefghijklmno");
    // Capture only the continuation row, as a prompt that begins on one would.
    let captured = buf.capture_visible_rows(1, 1).unwrap();
    assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);

    buf.full_reset();
    buf.restore_rows_at_top(&captured);

    assert_eq!(row_text(&buf, 0), "klmno");
    assert_eq!(buf.rows()[0].origin, RowOrigin::HardBreak);
    assert_eq!(buf.rows()[0].join, RowJoin::NewLogicalLine);
}

/// Fill `table` with distinct `len`-byte entries until `intern` refuses one.
fn fill_table(table: &mut ClusterTable, len: usize, intern: fn(&mut ClusterTable, &str) -> bool) {
    let mut i = 0usize;
    while intern(table, &format!("{i:0>len$}")) {
        i += 1;
    }
}

#[test]
fn a_cluster_the_full_table_refuses_becomes_the_replacement_character() {
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
    let mut source = Buffer::new(20, 5);
    write(&mut source, &format!("x{family}y"));
    let captured = source.capture_visible_rows(0, 0).unwrap();

    let mut target = Buffer::new(20, 5);
    fill_table(target.clusters_mut(), MAX_CLUSTER_BYTES, |table, text| {
        table.intern(text).is_some()
    });
    let full = target.clusters().len();
    assert!(
        target.clusters_mut().intern(family).is_none(),
        "setup: full"
    );

    assert_eq!(
        target.restore_rows_at_top(&captured),
        RestoreOutcome::Restored
    );

    assert_eq!(row_text(&target, 0), "x\u{FFFD}y");
    assert_eq!(target.clusters().len(), full, "the table did not grow");
}

#[test]
fn a_text_sizing_block_the_full_table_refuses_keeps_its_shape_as_spaces() {
    let long_text = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}".repeat(8);
    let mut source = Buffer::new(10, 4);
    write(&mut source, "ab");
    next_line(&mut source);
    write(&mut source, "cd");
    let id = source.clusters_mut().intern_multicell(&long_text).unwrap();
    for (row, cells) in two_by_two_block().into_iter().enumerate() {
        source.rows[row].clear();
        for cell in cells {
            let geometry = cell.multicell().unwrap();
            source.rows[row].cells_mut_push(Cell::new_multicell(
                TChar::Cluster(id),
                FormatTag::default(),
                geometry,
                WidthSource::Explicit,
            ));
        }
    }
    let captured = source.capture_visible_rows(0, 1).unwrap();

    let mut target = Buffer::new(10, 4);
    fill_table(
        target.clusters_mut(),
        MAX_MULTICELL_TEXT_BYTES,
        |table, text| table.intern_multicell(text).is_some(),
    );
    assert!(
        target.clusters_mut().intern_multicell(&long_text).is_none(),
        "setup: full"
    );
    let full = target.clusters().len();

    assert_eq!(
        target.restore_rows_at_top(&captured),
        RestoreOutcome::Restored
    );

    assert_eq!(block_cells_in(&target, 0), 2, "the block keeps its cells");
    assert_eq!(block_cells_in(&target, 1), 2);
    assert!(
        target.rows()[0]
            .cells()
            .iter()
            .all(|cell| *cell.tchar() == TChar::Space),
        "their text is replaced by a space"
    );
    assert_eq!(target.clusters().len(), full, "the table did not grow");
}

#[test]
fn the_last_non_blank_row_skips_default_blanks() {
    let mut buf = Buffer::new(10, 6);
    write(&mut buf, "a");
    next_line(&mut buf);
    next_line(&mut buf);
    write(&mut buf, "b");
    next_line(&mut buf);
    write(&mut buf, "   ");

    assert_eq!(buf.last_non_blank_screen_row(0), Some(2));
    assert_eq!(buf.last_non_blank_screen_row(2), Some(2));
    assert_eq!(buf.last_non_blank_screen_row(3), None);
}

#[test]
fn a_blank_whose_format_has_other_positions_is_still_blank() {
    let mut buf = Buffer::new(10, 6);
    write(&mut buf, "a");
    next_line(&mut buf);
    next_line(&mut buf);
    write(&mut buf, "x");
    // Row 2 holds only a blank whose tag spans other positions than a fresh
    // blank's, which is not a visual difference.
    let tag = FormatTag {
        start: 3,
        end: 9,
        ..FormatTag::default()
    };
    buf.rows[2].clear();
    buf.rows[2].cells_mut_push(Cell::blank_with_tag(tag));

    assert_eq!(buf.last_non_blank_screen_row(1), None);
    assert_eq!(buf.last_non_blank_screen_row(0), Some(0));
}

#[test]
fn a_blank_with_a_background_colour_is_content() {
    let mut buf = Buffer::new(10, 6);
    write(&mut buf, "a");
    next_line(&mut buf);
    let mut tag = FormatTag::default();
    tag.colors.background_color = TerminalColor::Red;
    buf.rows[1].clear();
    buf.rows[1].cells_mut_push(Cell::blank_with_tag(tag));

    assert_eq!(buf.last_non_blank_screen_row(1), Some(1));
}

#[test]
fn an_oversized_range_captures_nothing_without_allocating() {
    let buf = Buffer::new(10, 4);
    assert!(buf.capture_visible_rows(0, usize::MAX).is_none());
    assert!(buf.capture_visible_rows(0, usize::MAX / 2).is_none());
    assert!(buf.capture_visible_rows(3, 4).is_none());
}

#[test]
fn a_range_ending_on_the_last_screen_row_still_captures() {
    let mut buf = Buffer::new(10, 4);
    for _ in 0..3 {
        write(&mut buf, "x");
        next_line(&mut buf);
    }
    write(&mut buf, "y");

    let captured = buf.capture_visible_rows(0, 3).unwrap();

    assert_eq!(captured.row_count(), 4);
}

/// A buffer with the two-by-two block on rows `top` and `top + 1`.
fn buffer_with_block_at(top: usize) -> Buffer {
    let mut buf = Buffer::new(10, 6);
    for _ in 0..4 {
        write(&mut buf, "ab");
        next_line(&mut buf);
    }
    for (offset, cells) in two_by_two_block().into_iter().enumerate() {
        buf.rows[top + offset].clear();
        for cell in cells {
            buf.rows[top + offset].cells_mut_push(cell);
        }
    }
    buf
}

#[test]
fn restoring_over_the_top_of_a_block_erases_the_rest_of_it() {
    let mut source = Buffer::new(10, 6);
    write(&mut source, "new");
    let captured = source.capture_visible_rows(0, 0).unwrap();
    let mut buf = buffer_with_block_at(0);
    assert_eq!(
        block_cells_in(&buf, 1),
        2,
        "setup: the block spans rows 0-1"
    );

    assert_eq!(buf.restore_rows_at_top(&captured), RestoreOutcome::Restored);

    assert_eq!(row_text(&buf, 0), "new");
    assert_eq!(block_cells_in(&buf, 0), 0);
    assert_eq!(block_cells_in(&buf, 1), 0, "no orphan cells of the block");
}

#[test]
fn a_block_wholly_below_the_restored_rows_is_untouched() {
    let mut source = Buffer::new(10, 6);
    write(&mut source, "new");
    let captured = source.capture_visible_rows(0, 0).unwrap();
    let mut buf = buffer_with_block_at(2);

    assert_eq!(buf.restore_rows_at_top(&captured), RestoreOutcome::Restored);

    assert_eq!(block_cells_in(&buf, 2), 2);
    assert_eq!(block_cells_in(&buf, 3), 2);
}

/// Draw a block two columns wide and two rows tall with its top left cell at
/// column `x` of screen row `y`.
fn draw_block_at(buf: &mut Buffer, x: usize, y: usize) {
    let sizing = TextSizing {
        scale: TextScale::new(2).unwrap(),
        ..TextSizing::default()
    };
    let block = MulticellBlock {
        text: TChar::Ascii(b'a'),
        width: 1,
        source: WidthSource::Explicit,
    };
    buf.set_cursor_pos(Some(x), Some(y));
    buf.insert_multicells(sizing, &[block], Irm::Replace);
}

/// The block cells on screen, as `(screen row, column, row within the block)`.
fn screen_block_cells(buf: &Buffer) -> Vec<(usize, usize, u8)> {
    let mut found = Vec::new();
    for screen_row in 0..6 {
        let Some(index) = buf.screen_row_index(screen_row) else {
            continue;
        };
        for (col, cell) in buf.rows()[index].cells().iter().enumerate() {
            if let Some(geometry) = cell.multicell() {
                found.push((screen_row, col, geometry.dy()));
            }
        }
    }
    found
}

/// A range that starts above the lower half of a block has room for the whole
/// block, but the rows above that half do not hold its top.
#[test]
fn a_block_whose_top_row_is_gone_is_not_copied() {
    let mut buf = Buffer::new(4, 6).with_scrollback_limit(1);
    draw_block_at(&mut buf, 0, 0);
    // Scroll both of its rows into history, which keeps only the lower one,
    // bring that one back and push it down the screen.
    buf.set_cursor_pos(Some(0), Some(5));
    buf.handle_lf();
    buf.handle_lf();
    buf.unscroll_n(1);
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_lines(3);
    draw_block_at(&mut buf, 2, 0);
    let whole = [(0, 2, 0), (0, 3, 0), (1, 2, 1), (1, 3, 1)];
    let mut before = whole.to_vec();
    before.extend([(3, 0, 1), (3, 1, 1)]);
    assert_eq!(
        screen_block_cells(&buf),
        before,
        "setup: a whole block, and the lower half of another below a blank row"
    );

    let captured = buf.capture_visible_rows(0, 5).unwrap();
    buf.erase_display();
    assert_eq!(screen_block_cells(&buf), [], "setup: the screen is clear");
    assert_eq!(buf.restore_rows_at_top(&captured), RestoreOutcome::Restored);

    assert_eq!(screen_block_cells(&buf), whole);
}

/// A block two columns wide and one row tall, as its two cells.
fn one_row_block() -> [Cell; 2] {
    let sizing = TextSizing::default();
    let origin = MulticellGeometry::origin(sizing, 2).unwrap();
    assert_eq!((origin.columns(), origin.rows()), (2, 1));
    [0, 1].map(|dx| {
        Cell::new_multicell(
            TChar::Space,
            FormatTag::default(),
            origin.with_offset(dx, 0).unwrap(),
            WidthSource::Explicit,
        )
    })
}

/// A 10x4 buffer whose screen rows hold exactly `rows` of block cells.
fn buffer_of_block_rows(rows: &[[Cell; 2]]) -> Buffer {
    let mut buf = Buffer::new(10, 4);
    for _ in 1..rows.len() {
        next_line(&mut buf);
    }
    for (row, cells) in rows.iter().enumerate() {
        buf.rows[row].clear();
        for cell in cells {
            buf.rows[row].cells_mut_push(cell.clone());
        }
    }
    buf
}

/// The block cells on screen after copying all of `rows` to a clear screen.
fn block_cells_copied_from(rows: &[[Cell; 2]]) -> Vec<(usize, usize, u8)> {
    let buf = buffer_of_block_rows(rows);
    let captured = buf.capture_visible_rows(0, rows.len() - 1).unwrap();
    let mut target = Buffer::new(10, 4);
    assert_eq!(
        target.restore_rows_at_top(&captured),
        RestoreOutcome::Restored
    );
    screen_block_cells(&target)
}

#[test]
fn a_half_below_the_top_left_cell_of_a_different_block_is_not_copied() {
    let [_, lower] = two_by_two_block();

    assert_eq!(
        block_cells_copied_from(&[one_row_block(), lower]),
        [(0, 0, 0), (0, 1, 0)]
    );
}

#[test]
fn a_leftover_half_right_below_an_identical_whole_block_is_not_copied() {
    let [upper, lower] = two_by_two_block();

    assert_eq!(
        block_cells_copied_from(&[upper, lower.clone(), lower]),
        [(0, 0, 0), (0, 1, 0), (1, 0, 1), (1, 1, 1)]
    );
}

#[test]
fn a_block_wholly_inside_the_restored_rows_is_replaced() {
    let mut source = Buffer::new(10, 6);
    write(&mut source, "one");
    next_line(&mut source);
    write(&mut source, "two");
    let captured = source.capture_visible_rows(0, 1).unwrap();
    let mut buf = buffer_with_block_at(0);

    assert_eq!(buf.restore_rows_at_top(&captured), RestoreOutcome::Restored);

    assert_eq!(row_text(&buf, 0), "one");
    assert_eq!(row_text(&buf, 1), "two");
    assert_eq!(block_cells_in(&buf, 0) + block_cells_in(&buf, 1), 0);
}

/// DECALN overwrites the lower row of a block whose top row is in the
/// scrollback, and an unscroll brings that lone top row back to the screen.
#[test]
fn a_top_row_left_by_decaln_is_not_copied() {
    let mut buf = Buffer::new(10, 5).with_scrollback_limit(10);
    draw_block_at(&mut buf, 0, 3);
    buf.set_cursor_pos(Some(0), Some(4));
    for _ in 0..4 {
        buf.handle_lf();
    }
    buf.screen_alignment_test();
    buf.unscroll_n(1);
    assert_eq!(
        screen_block_cells(&buf),
        [(0, 0, 0), (0, 1, 0)],
        "setup: only the top row of the block is on the screen"
    );

    let captured = buf.capture_visible_rows(0, 4).unwrap();
    let mut target = Buffer::new(10, 5);
    assert_eq!(
        target.restore_rows_at_top(&captured),
        RestoreOutcome::Restored
    );

    assert_eq!(screen_block_cells(&target), []);
    for row in 1..5 {
        assert_eq!(row_text(&target, row), "EEEEEEEEEE", "row {row}");
    }
}

#[test]
fn a_three_row_block_with_its_middle_row_missing_is_not_copied() {
    let sizing = TextSizing {
        scale: TextScale::new(3).unwrap(),
        ..TextSizing::default()
    };
    let origin = MulticellGeometry::origin(sizing, 1).unwrap();
    assert_eq!((origin.columns(), origin.rows()), (3, 3));
    let block_row = |dy| {
        [0, 1, 2].map(|dx| {
            Cell::new_multicell(
                TChar::Space,
                FormatTag::default(),
                origin.with_offset(dx, dy).unwrap(),
                WidthSource::Explicit,
            )
        })
    };
    let mut buf = Buffer::new(10, 4);
    next_line(&mut buf);
    write(&mut buf, "mid");
    next_line(&mut buf);
    for (row, dy) in [(0, 0), (2, 2)] {
        buf.rows[row].clear();
        for cell in block_row(dy) {
            buf.rows[row].cells_mut_push(cell);
        }
    }

    let captured = buf.capture_visible_rows(0, 2).unwrap();
    let mut target = Buffer::new(10, 4);
    assert_eq!(
        target.restore_rows_at_top(&captured),
        RestoreOutcome::Restored
    );

    assert_eq!(screen_block_cells(&target), []);
    assert_eq!(row_text(&target, 1), "mid");
}
