// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The attach lookup when the row above the wrap seam is a scrollback row in a
//! compressed block: it restores the row once and answers as it does over a row
//! that was never packed.

use std::sync::Arc;

#[cfg(debug_assertions)]
use conv2::ValueFrom;
use freminal_common::buffer_states::{
    cell_width::{CellWidth, WidthSource},
    modes::irm::Irm,
    tchar::TChar,
    text_sizing::TextSizing,
    unicode_cells::Cluster,
};

use crate::row::{RowJoin, WrapRecord};

use super::{Buffer, MulticellBlock, PrevCellRef};

const WIDTH: usize = 4;
const HEIGHT: usize = 2;

/// How the two scrollback rows are held when the lookup runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Held {
    Live,
    Compacted,
    Packed,
}

const HOLDINGS: [Held; 3] = [Held::Live, Held::Compacted, Held::Packed];

fn single(c: char) -> Cluster {
    Cluster {
        text: TChar::from(c),
        width: CellWidth::Single,
    }
}

fn write(buf: &mut Buffer, text: &str) {
    let clusters: Vec<Cluster> = text.chars().map(single).collect();
    buf.insert_clusters(&clusters);
}

/// Rows 0 and 1 in scrollback and rows 2 and 3 on the screen, one logical line.
/// `row_1` writes the last scrollback row, starting at its column 0. The cursor
/// is left at column 0 of the top screen row.
fn wrapped_into_the_screen(held: Held, row_1: impl FnOnce(&mut Buffer)) -> Buffer {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(100);
    write(&mut buf, "wxyz");
    row_1(&mut buf);
    // Fill up to the end of the fourth row, however far `row_1` got.
    while buf.rows.len() < 4 {
        write(&mut buf, "v");
    }
    assert_eq!(buf.visible_window_start(0), 2, "setup");
    assert_eq!(buf.rows[2].join, RowJoin::ContinueLogicalLine, "setup");

    if held != Held::Live {
        let _ = buf.compact_idle_scrollback(usize::MAX);
        assert!(buf.rows[1].is_compact(), "setup");
    }
    if held == Held::Packed {
        assert!(buf.compress_scrollback_block(0, 2), "setup");
    }
    buf.set_cursor_pos(Some(0), Some(0));
    assert_eq!(buf.cursor().pos.y, 2, "setup");
    buf
}

/// Look up over each holding and require one answer. A packed block is restored
/// by the first lookup, so the second has nothing to unpack.
fn same_however_held(row_1: impl Fn(&mut Buffer)) -> Option<PrevCellRef> {
    let answers: Vec<Option<PrevCellRef>> = HOLDINGS
        .iter()
        .map(|&held| {
            let mut buf = wrapped_into_the_screen(held, &row_1);
            let first = buf.previous_cell_for_attach();
            assert!(buf.blocks.is_empty(), "{held:?}: still packed");
            assert!(!buf.rows[1].is_evicted(), "{held:?}: still packed");
            assert_eq!(buf.previous_cell_for_attach(), first, "{held:?}");
            assert!(buf.blocks.is_empty(), "{held:?}: packed again");
            first
        })
        .collect();
    assert_eq!(answers[0], answers[1], "compacted against live");
    assert_eq!(answers[0], answers[2], "packed against live");
    answers[0]
}

#[test]
fn a_narrow_cell_is_found_however_the_row_is_held() {
    let prev = same_however_held(|buf| write(buf, "abcd")).expect("a previous cell");
    assert_eq!((prev.row, prev.col), (1, 3));
    assert_eq!(prev.text, TChar::from('d'));
    assert_eq!(prev.width, CellWidth::Single);
}

#[test]
fn a_wide_character_is_found_by_its_head() {
    let prev = same_however_held(|buf| {
        write(buf, "ab");
        buf.insert_clusters(&[Cluster {
            text: TChar::from('世'),
            width: CellWidth::Double,
        }]);
    })
    .expect("a previous cell");
    assert_eq!((prev.row, prev.col), (1, 2));
    assert_eq!(prev.width, CellWidth::Double);
}

#[test]
fn a_cluster_is_found_however_the_row_is_held() {
    let prev = same_however_held(|buf| {
        write(buf, "abc");
        let text = TChar::from_cluster(
            "e\u{301}\u{302}\u{303}\u{304}\u{305}\u{306}\u{307}\u{308}",
            buf.clusters_mut(),
        );
        buf.insert_clusters(&[Cluster {
            text,
            width: CellWidth::Single,
        }]);
    })
    .expect("a previous cell");
    assert_eq!((prev.row, prev.col), (1, 3));
    assert!(matches!(prev.text, TChar::Cluster(_)));
}

#[test]
fn sized_text_is_found_however_the_row_is_held() {
    let prev = same_however_held(|buf| {
        write(buf, "ab");
        buf.insert_multicells(
            TextSizing::default(),
            &[MulticellBlock {
                text: TChar::Ascii(b'e'),
                width: 2,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
    })
    .expect("a previous cell");
    assert_eq!((prev.row, prev.col), (1, 3));
    assert_eq!(prev.text, TChar::from('e'));
    assert!(prev.multicell.is_some());
}

#[test]
fn a_blank_column_the_wrap_left_unused_is_no_previous_cell() {
    let row_1 = |buf: &mut Buffer| {
        write(buf, "abc");
        // Too wide for the last column, so the line wraps early.
        buf.insert_clusters(&[Cluster {
            text: TChar::from('世'),
            width: CellWidth::Double,
        }]);
    };
    let buf = wrapped_into_the_screen(Held::Live, row_1);
    assert_eq!(buf.rows[1].wrap_record(), WrapRecord::Unused(3), "setup");
    assert_eq!(same_however_held(row_1), None);
}

#[test]
fn a_row_with_no_cell_to_attach_to_is_left_packed() {
    for held in HOLDINGS {
        let mut buf = wrapped_into_the_screen(held, |buf| write(buf, "abcd"));
        buf.rows[1].set_wrap_record(WrapRecord::NoCell);
        assert_eq!(buf.previous_cell_for_attach(), None, "{held:?}");
        assert_eq!(buf.rows[1].is_evicted(), held == Held::Packed, "{held:?}");
    }
}

#[test]
fn the_alternate_screen_looks_up_its_own_rows_and_leaves_packed_rows_alone() {
    let mut buf = wrapped_into_the_screen(Held::Packed, |buf| write(buf, "abcd"));
    let primary_blocks = |buf: &Buffer| buf.parked_primary.as_ref().unwrap().blocks.len();
    buf.switch_to_alternate_cleared();
    buf.set_cursor_pos(Some(0), Some(0));
    write(&mut buf, "mnopq");
    buf.set_cursor_pos(Some(0), Some(1));

    let prev = buf.previous_cell_for_attach().expect("row 1 continues");

    assert_eq!(prev.text, TChar::from('p'));
    assert!(buf.blocks.is_empty(), "no alternate row is ever packed");
    assert_eq!(
        primary_blocks(&buf),
        1,
        "the primary screen's block is untouched"
    );
    buf.switch_to_primary();
    buf.set_cursor_pos(Some(0), Some(0));
    let prev = buf.previous_cell_for_attach().expect("row 2 continues");
    assert_eq!(prev.text, TChar::from('d'));
}

#[test]
fn restoring_a_row_for_the_lookup_changes_no_row_that_is_drawn() {
    let mut buf = wrapped_into_the_screen(Held::Packed, |buf| write(buf, "abcd"));
    let (chars, ..) = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
    let epochs = buf.visible_row_epochs(0, 0);
    let dirty: Vec<bool> = buf.rows.iter().map(|row| row.dirty).collect();

    assert!(buf.previous_cell_for_attach().is_some());
    assert!(buf.blocks.is_empty(), "setup: the row was restored");

    assert_eq!(
        dirty,
        buf.rows.iter().map(|row| row.dirty).collect::<Vec<_>>()
    );
    let (chars_after, ..) = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
    assert!(
        Arc::ptr_eq(&chars, &chars_after),
        "nothing was merged again"
    );
    assert_eq!(epochs, buf.visible_row_epochs(0, 0));

    // Only the row written to afterwards changes.
    write(&mut buf, "Q");
    let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
    let written = buf.visible_row_epochs(0, 0);
    assert_ne!(written[0], epochs[0]);
    assert_eq!(written[1..], epochs[1..]);
}

#[test]
fn a_view_scrolled_onto_the_restored_row_draws_the_same() {
    let scrolled = |look_up: bool| {
        let mut buf = wrapped_into_the_screen(Held::Packed, |buf| write(buf, "abcd"));
        if look_up {
            assert!(buf.previous_cell_for_attach().is_some());
        }
        let (chars, tags, ..) = buf.visible_as_tchars_and_tags_extended_arc(1, 0);
        (chars, tags)
    };
    assert_eq!(scrolled(true), scrolled(false));
}

#[test]
fn the_lookup_over_a_row_whose_block_is_missing_finds_no_cell() {
    let mut buf = wrapped_into_the_screen(Held::Packed, |buf| write(buf, "abcd"));
    let id = buf.rows.block_map()[1].expect("row 1 is packed").block_id();
    let slot = buf.blocks.remove(&id).expect("its block");
    #[cfg(debug_assertions)]
    buf.rows
        .block_tally_mut()
        .sub_live(usize::value_from(slot.live_rows).unwrap());
    #[cfg(not(debug_assertions))]
    let _ = slot;

    assert_eq!(buf.previous_cell_for_attach(), None);

    assert!((0..2).all(|i| !buf.rows[i].is_evicted()));
    assert!(buf.rows.block_map().iter().all(Option::is_none));
    assert_eq!(buf.previous_cell_for_attach(), None);
}
