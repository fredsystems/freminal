// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Tests: the buffer-owned cluster table.
//!
//! One table serves both screens and is never parked, swapped or reset, so a
//! `TChar::Cluster` cell resolves wherever it is, and every text-resolution
//! path (flatten, extraction) reads through it.

use freminal_common::buffer_states::{cell_width::CellWidth, row_number::RowNumber, tchar::TChar};

use crate::buffer::Buffer;

/// A single grapheme of exactly `len` bytes: `a` (or `é` for even lengths)
/// followed by U+0301 combining accents.
fn cluster_of_len(len: usize) -> String {
    let mut s = String::from(if len % 2 == 1 { "a" } else { "\u{00E9}" });
    while s.len() < len {
        s.push('\u{0301}');
    }
    assert_eq!(s.len(), len);
    s
}

/// Intern `text` in `buf`'s table and return the cell value for it.
fn cluster(buf: &mut Buffer, text: &str) -> TChar {
    let value = TChar::from_cluster(text, buf.clusters_mut());
    assert!(
        matches!(value, TChar::Cluster(_)),
        "setup: must be a Cluster"
    );
    value
}

/// The text of the cell at `(row, col)` of the active screen's retained rows.
fn cell_text(buf: &Buffer, row: usize, col: usize) -> String {
    buf.rows()[row].resolve_cell(col).into_utf8(buf.clusters())
}

#[test]
fn a_cluster_written_to_a_row_resolves_through_the_buffers_table() {
    let mut buf = Buffer::new(20, 4);
    let text = cluster_of_len(17);
    let value = cluster(&mut buf, &text);
    buf.insert_text(&[TChar::Ascii(b'x'), value, TChar::Ascii(b'y')]);

    assert_eq!(cell_text(&buf, 0, 1), text);
    assert_eq!(buf.clusters().len(), 1);
}

#[test]
fn the_alternate_screen_shares_the_table_with_the_primary() {
    let mut buf = Buffer::new(20, 4);
    let on_primary = cluster_of_len(15);
    let on_alternate = cluster_of_len(40);

    let primary_value = cluster(&mut buf, &on_primary);
    buf.insert_text(&[primary_value]);

    buf.switch_to_alternate();
    // A cluster interned on the primary screen resolves while the alternate
    // screen is active: re-interning it finds the same entry.
    assert_eq!(buf.clusters().len(), 1);
    assert_eq!(
        TChar::from_cluster(&on_primary, buf.clusters_mut()),
        primary_value
    );
    assert_eq!(buf.clusters().len(), 1, "nothing was added");
    assert_eq!(
        primary_value.as_bytes_with(buf.clusters()),
        on_primary.as_bytes()
    );

    let alternate_value = cluster(&mut buf, &on_alternate);
    // A switch keeps the cursor's screen position; write at the origin.
    buf.set_cursor_pos(Some(0), Some(0));
    buf.insert_text(&[alternate_value]);
    assert_eq!(cell_text(&buf, 0, 0), on_alternate);

    buf.switch_to_primary();
    // And the other way: the cluster interned on the alternate screen resolves
    // on the primary, and the primary's own cell is intact.
    assert_eq!(
        alternate_value.as_bytes_with(buf.clusters()),
        on_alternate.as_bytes()
    );
    assert_eq!(cell_text(&buf, 0, 0), on_primary);
    assert_eq!(buf.clusters().len(), 2);
}

/// RIS discards every row of both screens, but does not reset the table: ids
/// are also held outside the rows (the snapshot-level flatten caches and
/// published snapshots), which a reset cannot reach, and a reused index would
/// resolve a stale id to the wrong text. The table is capped, so keeping it is
/// bounded.
#[test]
fn full_reset_keeps_the_cluster_table() {
    let mut buf = Buffer::new(20, 4);
    let before = cluster_of_len(17);
    let value = cluster(&mut buf, &before);
    buf.insert_text(&[value]);
    buf.switch_to_alternate();
    let on_alternate = cluster(&mut buf, &cluster_of_len(33));
    buf.insert_text(&[on_alternate]);
    assert_eq!(buf.clusters().len(), 2);
    let view_before_reset = buf.clusters().view();

    buf.full_reset();

    // Every row of both screens is gone ...
    assert!(!buf.is_alternate_screen());
    assert_eq!(cell_text(&buf, 0, 0), " ");
    // ... but the table, and so every id issued before the reset, is intact.
    assert_eq!(buf.clusters().len(), 2);
    assert_eq!(value.as_bytes_with(buf.clusters()), before.as_bytes());
    assert_eq!(
        value.as_bytes_with(&view_before_reset),
        before.as_bytes(),
        "a view taken before the reset still resolves"
    );
    // A new cluster after the reset gets a fresh index; it cannot alias an
    // old id.
    let after = cluster_of_len(19);
    let after_value = cluster(&mut buf, &after);
    assert_ne!(after_value, value);
    assert_ne!(after_value, on_alternate);
    buf.insert_text(&[after_value]);
    assert_eq!(cell_text(&buf, 0, 0), after);
}

#[test]
fn extract_text_resolves_clusters_through_the_table() {
    let mut buf = Buffer::new(20, 4);
    let text = cluster_of_len(21);
    let value = cluster(&mut buf, &text);
    buf.insert_text(&[TChar::Ascii(b'a'), value, TChar::Ascii(b'b')]);

    let extracted = buf.extract_text(RowNumber::ZERO, 0, RowNumber::ZERO, 2);
    assert_eq!(extracted, format!("a{text}b"));
    let block = buf.extract_block_text(RowNumber::ZERO, 0, RowNumber::ZERO, 2);
    assert_eq!(block, format!("a{text}b"));
}

#[test]
fn the_flattened_row_keeps_the_cluster_id_and_its_width() {
    let mut buf = Buffer::new(20, 4);
    let text = cluster_of_len(17);
    let value = cluster(&mut buf, &text);
    buf.insert_text(&[value]);

    let (chars, _tags, _offsets, _urls) = buf.visible_as_tchars_and_tags(0);
    let flattened = chars
        .iter()
        .find(|c| matches!(c, TChar::Cluster(_)))
        .expect("the flattened window holds the cluster cell");
    assert_eq!(*flattened, value);
    assert_eq!(flattened.as_bytes_with(buf.clusters()), text.as_bytes());
    assert_eq!(flattened.natural_width(), CellWidth::Single);
}
