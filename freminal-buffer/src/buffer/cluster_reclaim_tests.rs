// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: the sweep of the buffer's cluster table.
//!
//! An id must never be freed while any row of the buffer still holds it, in
//! any storage form, on either screen. Each test puts clusters in one place,
//! sweeps, and checks that they resolve to the text they had; the tests for
//! text that is gone check that the sweep freed it.

use freminal_common::buffer_states::{
    cell_width::WidthSource,
    cluster_table::{MAX_CLUSTER_BYTES, ReclaimDue},
    modes::irm::Irm,
    tchar::{ClusterId, TChar},
    text_sizing::TextSizing,
};

use super::{Buffer, MulticellBlock, test_support::ascii_text};
use crate::row::Row;

const WIDTH: usize = 20;
const HEIGHT: usize = 4;

/// A cluster text too long to be stored inline in a cell, distinct per `tag`.
fn cluster_text(tag: &str) -> String {
    format!("{tag}\u{0301}\u{0302}\u{0303}\u{0304}\u{0305}\u{0306}\u{0307}\u{0308}")
}

/// A cluster a test put in the buffer: its id and the text it must resolve to.
struct Held {
    id: ClusterId,
    text: String,
}

/// Write `<cluster>` at the cursor and return what was written.
fn put_cluster(buf: &mut Buffer, tag: &str) -> Held {
    let text = cluster_text(tag);
    let value = TChar::from_cluster(&text, buf.clusters_mut());
    let TChar::Cluster(id) = value else {
        panic!("setup: {text:?} must be stored as a cluster");
    };
    buf.insert_text(&[TChar::Ascii(b'<'), value, TChar::Ascii(b'>')]);
    Held { id, text }
}

/// Write a text sizing block whose text is a cluster at the cursor.
fn put_block(buf: &mut Buffer, tag: &str) -> Held {
    let text = cluster_text(tag);
    let value = TChar::from_multicell_text(&text, buf.clusters_mut())
        .expect("setup: the block text fits the table");
    let TChar::Cluster(id) = value else {
        panic!("setup: {text:?} must be stored as a cluster");
    };
    buf.insert_multicells(
        TextSizing::default(),
        &[MulticellBlock {
            text: value,
            width: 4,
            source: WidthSource::Explicit,
        }],
        Irm::Replace,
    );
    Held { id, text }
}

fn newline(buf: &mut Buffer) {
    buf.handle_lf();
    buf.handle_cr();
}

/// `count` plain lines, which push everything written before them toward
/// scrollback.
fn plain_lines(buf: &mut Buffer, count: usize) {
    for i in 0..count {
        buf.insert_text(&ascii_text(&format!("plain {i}")));
        newline(buf);
    }
}

/// A buffer with one cluster on each of its first lines, all of them pushed
/// into scrollback as `Live` rows.
fn scrolled_clusters(tags: &[&str]) -> (Buffer, Vec<Held>) {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    let mut held = Vec::new();
    for tag in tags {
        held.push(put_cluster(&mut buf, tag));
        newline(&mut buf);
    }
    plain_lines(&mut buf, HEIGHT * 2);
    (buf, held)
}

/// Compact then compress all the scrollback, as the idle tick does.
fn settle_scrollback(buf: &mut Buffer) {
    let _ = buf.compact_idle_scrollback(usize::MAX);
    let _ = buf.compress_idle_scrollback(usize::MAX);
}

/// The text of every retained row, as a selection of the whole buffer copies
/// it. Reads compressed rows without decompressing them.
fn all_text(buf: &Buffer) -> String {
    let last = buf.rows.number_of(buf.rows.len() - 1);
    buf.extract_text(buf.row_base(), 0, last, buf.width)
}

/// Every cluster id held by a row that stores its own cells.
fn held_ids(buf: &Buffer) -> Vec<ClusterId> {
    let mut ids = Vec::new();
    for row in buf.rows() {
        if row.is_evicted() {
            continue;
        }
        for cell in row.cells() {
            if let TChar::Cluster(id) = cell.tchar() {
                ids.push(*id);
            }
        }
    }
    ids
}

/// The bytes the rows' cell storage holds, which grows when a compact row
/// warms its decompaction memo.
fn resident_bytes(buf: &Buffer) -> usize {
    buf.rows().iter().map(Row::storage_heap_bytes).sum()
}

/// Every cluster in `held` resolves to its text, in the table and in the text
/// the buffer yields.
#[track_caller]
fn assert_held(buf: &Buffer, held: &[Held]) {
    let text = all_text(buf);
    for h in held {
        assert_eq!(
            buf.clusters().get(h.id),
            Some(h.text.as_str()),
            "the table must still resolve {:?}",
            h.text
        );
        assert!(
            text.contains(&h.text),
            "the buffer's text must still contain {:?}",
            h.text
        );
    }
}

/// Every cluster in `held` is gone from the table.
#[track_caller]
fn assert_freed(buf: &Buffer, held: &[Held]) {
    for h in held {
        assert_eq!(
            buf.clusters().get(h.id),
            None,
            "{:?} must have been freed",
            h.text
        );
    }
}

#[test]
fn a_cluster_on_screen_survives_and_an_overwritten_one_is_freed() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    let kept = put_cluster(&mut buf, "kept");
    buf.insert_text(&ascii_text(" "));
    let lost = put_cluster(&mut buf, "lost");

    let outcome = buf.reclaim_clusters(&[]);
    assert_eq!(outcome.freed, 0, "both clusters are on screen");
    assert_eq!(buf.clusters().get(lost.id), Some(lost.text.as_str()));

    // Row 0 reads `<kept> <lost>`: overwrite the second cluster only.
    buf.set_cursor_pos(Some(4), Some(0));
    buf.insert_text(&ascii_text("<.>"));
    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 1);
    assert_freed(&buf, &[lost]);
    assert_held(&buf, &[kept]);
}

#[test]
fn a_cluster_in_live_scrollback_survives() {
    let (mut buf, held) = scrolled_clusters(&["one", "two"]);
    assert!(!buf.rows()[0].is_compact(), "setup: the rows are Live");

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0);
    assert_held(&buf, &held);
}

#[test]
fn a_cluster_in_compacted_scrollback_survives() {
    let (mut buf, held) = scrolled_clusters(&["one", "two"]);
    assert!(buf.compact_idle_scrollback(usize::MAX) > 0);
    assert!(buf.rows()[0].is_compact(), "setup: the rows are Compact");

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0);
    assert_held(&buf, &held);
}

#[test]
fn an_overwritten_cluster_is_freed_while_a_compacted_one_survives() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    let kept = put_cluster(&mut buf, "kept");
    newline(&mut buf);
    let lost = put_cluster(&mut buf, "lost");
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_text(&ascii_text("replaced"));
    newline(&mut buf);
    plain_lines(&mut buf, HEIGHT * 2);
    assert!(buf.compact_idle_scrollback(usize::MAX) > 0);

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 1);
    assert_freed(&buf, &[lost]);
    assert_held(&buf, &[kept]);
}

#[test]
fn a_cluster_in_a_compressed_block_survives_and_can_be_scrolled_back_into_view() {
    let (mut buf, held) = scrolled_clusters(&["one", "two"]);
    settle_scrollback(&mut buf);
    assert!(buf.rows()[0].is_evicted(), "setup: row 0 lives in a block");
    let blocks = buf.blocks.len();

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0, "the block's ids are marked");
    assert_eq!(buf.blocks.len(), blocks, "no block was decompressed");
    assert_held(&buf, &held);

    // Read the rows the way a scroll back into view does.
    buf.ensure_decompressed(0..buf.rows.len());
    assert!(buf.blocks.is_empty());
    assert_held(&buf, &held);
    for h in &held {
        assert!(held_ids(&buf).contains(&h.id), "the restored rows hold it");
    }
}

#[test]
fn a_cluster_whose_compressed_rows_are_erased_is_freed() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    let lost = put_cluster(&mut buf, "lost");
    newline(&mut buf);
    plain_lines(&mut buf, HEIGHT * 2);
    settle_scrollback(&mut buf);
    assert!(buf.rows()[0].is_evicted(), "setup: row 0 lives in a block");

    buf.erase_scrollback();
    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 1, "nothing holds the cluster any more");
    assert_freed(&buf, &[lost]);
}

#[test]
fn text_sizing_block_text_survives_on_screen_and_is_freed_when_superseded() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    let block = put_block(&mut buf, "block");

    let outcome = buf.reclaim_clusters(&[]);
    assert_eq!(outcome.freed, 0, "the block is on screen");
    assert_held(&buf, &[block]);

    // Draw over the whole block.
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&ascii_text("overwritten"));
    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 1, "the superseded block text is freed");
    assert_eq!(
        buf.clusters().multicell_byte_len(),
        0,
        "and its bytes returned to the budget"
    );
}

#[test]
fn text_sizing_block_text_survives_in_compressed_scrollback() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    let block = put_block(&mut buf, "block");
    newline(&mut buf);
    plain_lines(&mut buf, HEIGHT * 2);
    settle_scrollback(&mut buf);
    assert!(
        buf.rows()[0].is_evicted(),
        "setup: the block's row is compressed"
    );

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0);
    assert_held(&buf, &[block]);
}

#[test]
fn primary_scrollback_clusters_survive_while_the_alternate_screen_is_active() {
    let (mut buf, held) = scrolled_clusters(&["one", "two"]);
    buf.switch_to_alternate();

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0, "the parked primary's rows are marked");
    buf.switch_to_primary();
    assert_held(&buf, &held);
}

#[test]
fn primary_compressed_clusters_survive_while_the_alternate_screen_is_active() {
    let (mut buf, held) = scrolled_clusters(&["one", "two"]);
    settle_scrollback(&mut buf);
    buf.switch_to_alternate();
    assert!(buf.blocks.is_empty(), "setup: the blocks are parked");

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0, "the parked primary's blocks are marked");
    buf.switch_to_primary();
    assert!(!buf.blocks.is_empty(), "the blocks are back");
    assert_held(&buf, &held);
}

#[test]
fn alternate_screen_clusters_survive_while_the_primary_screen_is_active() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(0), Some(0));
    let held = put_cluster(&mut buf, "alt");
    buf.switch_to_primary();

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0, "the parked alternate's rows are marked");
    buf.switch_to_alternate();
    assert_held(&buf, &[held]);
}

#[test]
fn an_id_held_only_in_the_extra_roots_survives() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    let text = cluster_text("outside");
    let TChar::Cluster(id) = TChar::from_cluster(&text, buf.clusters_mut()) else {
        panic!("setup: must be a cluster");
    };

    let outcome = buf.reclaim_clusters(&[id]);
    assert_eq!(outcome.freed, 0);
    assert_eq!(buf.clusters().get(id), Some(text.as_str()));

    let outcome = buf.reclaim_clusters(&[]);
    assert_eq!(outcome.freed, 1, "without the root nothing holds it");
    assert_eq!(buf.clusters().get(id), None);
}

#[test]
fn clusters_survive_a_width_changing_reflow() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    let mut held = Vec::new();
    for tag in ["one", "two", "three"] {
        buf.insert_text(&ascii_text("ab"));
        held.push(put_cluster(&mut buf, tag));
        buf.insert_text(&ascii_text("cd"));
        newline(&mut buf);
    }
    plain_lines(&mut buf, HEIGHT * 2);
    settle_scrollback(&mut buf);

    // Narrow, then widen, so lines wrap and then join again.
    for width in [5, 12] {
        let _ = buf.set_size(width, HEIGHT, 0);
        let before = all_text(&buf);

        let outcome = buf.reclaim_clusters(&[]);

        assert_eq!(outcome.freed, 0, "reflowed to {width} columns");
        assert_eq!(all_text(&buf), before);
        assert_held(&buf, &held);
        for h in &held {
            assert!(
                held_ids(&buf).contains(&h.id),
                "the reflowed rows hold {:?}",
                h.text
            );
        }
    }
}

#[test]
fn clusters_survive_unscroll() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    let mut held = Vec::new();
    for tag in ["one", "two", "three"] {
        held.push(put_cluster(&mut buf, tag));
        newline(&mut buf);
    }
    plain_lines(&mut buf, 2);
    settle_scrollback(&mut buf);
    assert!(
        buf.rows()[0].is_evicted(),
        "setup: the first rows are compressed"
    );

    // Pulls the two compressed rows back onto the screen.
    buf.unscroll_n(2);
    assert!(buf.blocks.is_empty(), "setup: the block was restored");
    let before = all_text(&buf);

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0);
    assert_eq!(all_text(&buf), before);
    for h in &held {
        assert!(held_ids(&buf).contains(&h.id), "{:?} is on a row", h.text);
    }
    assert_held(&buf, &held);
}

#[test]
fn full_reset_leaves_the_old_clusters_for_the_next_sweep_and_never_reuses_an_id() {
    let (mut buf, held) = scrolled_clusters(&["one", "two", "three"]);
    buf.switch_to_alternate();
    buf.set_cursor_pos(Some(0), Some(0));
    let on_alternate = put_cluster(&mut buf, "alt");
    let alternate_raw = on_alternate.id.raw();

    buf.full_reset();
    assert_eq!(buf.clusters().len(), 4, "the reset itself frees nothing");
    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 4, "every cluster of both old screens");
    assert_freed(&buf, &held);
    assert_freed(&buf, &[on_alternate]);

    // The same text again lands in a reused slot, under a new raw id.
    let again = cluster_text("one");
    let TChar::Cluster(fresh) = TChar::from_cluster(&again, buf.clusters_mut()) else {
        panic!("setup: must be a cluster");
    };
    assert_ne!(fresh.raw(), alternate_raw, "a raw id is never issued twice");
    for h in &held {
        assert_ne!(fresh.raw(), h.id.raw(), "a raw id is never issued twice");
        assert_eq!(buf.clusters().get(h.id), None, "a stale id stays dead");
    }
    assert_eq!(buf.clusters().get(fresh), Some(again.as_str()));
}

#[test]
fn a_reused_slot_does_not_change_what_any_surviving_cell_resolves_to() {
    let mut buf = Buffer::new(WIDTH, HEIGHT).with_scrollback_limit(1000);
    let first = put_cluster(&mut buf, "first");
    newline(&mut buf);
    let doomed = put_cluster(&mut buf, "doomed");
    newline(&mut buf);
    let last = put_cluster(&mut buf, "last");
    buf.set_cursor_pos(Some(0), Some(1));
    buf.insert_text(&ascii_text("replaced"));
    let before = all_text(&buf);

    let outcome = buf.reclaim_clusters(&[]);
    assert_eq!(outcome.freed, 1);
    let reused = cluster_text("newcomer");
    let TChar::Cluster(newcomer) = TChar::from_cluster(&reused, buf.clusters_mut()) else {
        panic!("setup: must be a cluster");
    };

    assert_ne!(
        newcomer.raw(),
        doomed.id.raw(),
        "the slot's old id is not reissued"
    );
    assert_eq!(buf.clusters().get(doomed.id), None);
    assert_eq!(
        all_text(&buf),
        before,
        "no surviving cell changed what it shows"
    );
    assert_held(&buf, &[first, last]);

    buf.set_cursor_pos(Some(0), Some(3));
    buf.insert_text(&[TChar::Cluster(newcomer)]);
    assert!(all_text(&buf).contains(&reused));
}

#[test]
fn the_sweep_neither_decompacts_nor_decompresses() {
    let (mut buf, held) = scrolled_clusters(&["one", "two", "three"]);
    let _ = buf.compact_idle_scrollback(usize::MAX);
    // Compress the first rows and leave the rest of the scrollback compact.
    assert!(buf.compress_scrollback_block(0, 4));
    let blocks = buf.blocks.len();
    let compact_rows = buf.rows().iter().filter(|row| row.is_compact()).count();
    let resident = resident_bytes(&buf);
    assert!(blocks > 0 && compact_rows > 0, "setup: both forms exist");

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 0);
    assert_eq!(buf.blocks.len(), blocks, "no block was decompressed");
    assert_eq!(
        buf.rows().iter().filter(|row| row.is_compact()).count(),
        compact_rows,
        "no row left the compact form"
    );
    assert_eq!(
        resident_bytes(&buf),
        resident,
        "no row warmed its decompaction memo"
    );
    assert_held(&buf, &held);
}

#[test]
fn the_buffer_reports_when_a_sweep_is_due_and_a_sweep_resets_it() {
    let mut buf = Buffer::new(WIDTH, HEIGHT);
    assert_eq!(buf.cluster_reclaim_due(), ReclaimDue::NotDue);

    // Just over half the cluster budget, in entries nobody holds.
    for i in 0..2100 {
        let text = format!("{i:05}{}", "x".repeat(MAX_CLUSTER_BYTES - 5));
        assert!(buf.clusters_mut().intern(&text).is_some());
    }
    assert_eq!(buf.cluster_reclaim_due(), ReclaimDue::Pressure);

    let outcome = buf.reclaim_clusters(&[]);

    assert_eq!(outcome.freed, 2100);
    assert_eq!(buf.cluster_reclaim_due(), ReclaimDue::NotDue);
}
