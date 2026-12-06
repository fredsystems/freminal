//! Fuzz the `CompactRow` scrollback-row byte format.
//!
//! `CompactRow::from_bytes` decodes the format that scrollback compression
//! (`CompressedBlock`) stores, and its docs promise it "never panics or indexes
//! out of bounds on malformed input". When it decodes a row, this target also
//! rebuilds a `Row` with `to_row` and re-encodes the row.
//!
//! Invariants asserted (all stated by the module documentation):
//!
//! 1. The consumed length reported by `from_bytes` never exceeds the input.
//! 2. `from_bytes(&row.to_bytes())` succeeds and consumes every byte
//!    `to_bytes` wrote ("`from_bytes` must consume every byte `to_bytes`
//!    wrote", the module's byte round-trip contract).
//! 3. Re-encoding is stable: the row decoded from `row.to_bytes()` encodes to
//!    the same bytes. `CompactRow` does not derive `PartialEq`, so equality is
//!    checked on the encoding.
//!
//! The byte-level round trip is asserted only from a decoded row, not that
//! `to_bytes` reproduces the fuzz input: the decoder accepts non-canonical
//! encodings, which the module does not promise to preserve.
//!
//! The decoder also yields `TChar::Cluster` cells whenever the input carries
//! the cluster tag, with any id; such a cell resolves to U+FFFD against a table
//! that does not hold it. Because random bytes reach that tag only rarely, the
//! target additionally builds a row from the input read as text, with grapheme
//! clusters of every length (inline `Utf8` and table-held `Cluster`) interned
//! in a local `ClusterTable`, and asserts that the row survives `from_row` /
//! `to_bytes` / `from_bytes` / `to_row` cell for cell and that every decoded
//! cell resolves to the same text through that table.

#![no_main]

use freminal_buffer::{
    cell::{Cell, natural_cluster},
    compact_row::CompactRow,
    row::{Row, RowJoin, RowOrigin},
};
use freminal_common::buffer_states::{
    cell_width::WidthSource, cluster_table::ClusterTable, format_tag::FormatTag, tchar::TChar,
};
use libfuzzer_sys::fuzz_target;

/// Build a row whose cells are clusters of varying byte length cut from `text`.
///
/// The cut points are derived from the cell index, so the same input always
/// gives the same row, and cluster sizes sweep across the inline capacity.
fn row_of_clusters(text: &str, table: &mut ClusterTable) -> Row {
    let mut cells = Vec::new();
    let mut cluster = String::new();
    for (index, ch) in text.chars().enumerate() {
        cluster.push(ch);
        if cluster.len() > index % 48 {
            let natural = natural_cluster(TChar::from_cluster(&cluster, table));
            cells.push(Cell::new(
                natural.text,
                FormatTag::default(),
                natural.width,
                WidthSource::Natural,
            ));
            cluster.clear();
        }
    }
    if !cluster.is_empty() {
        let natural = natural_cluster(TChar::from_cluster(&cluster, table));
        cells.push(Cell::new(
            natural.text,
            FormatTag::default(),
            natural.width,
            WidthSource::Natural,
        ));
    }
    Row::from_cells(
        cells.len().max(1),
        RowOrigin::HardBreak,
        RowJoin::NewLogicalLine,
        cells,
    )
}

fn assert_cluster_row_round_trips(text: &str) {
    let mut table = ClusterTable::new();
    let row = row_of_clusters(text, &mut table);
    let Some(compact) = CompactRow::from_row(&row) else {
        panic!("a row without images must be compactable");
    };
    let encoded = compact.to_bytes();
    let Some((decoded, consumed)) = CompactRow::from_bytes(&encoded) else {
        panic!("a row produced by to_bytes failed to decode");
    };
    assert_eq!(
        consumed,
        encoded.len(),
        "from_bytes must consume every byte"
    );
    let decoded_row = decoded.to_row();
    assert_eq!(
        decoded_row.cells(),
        row.cells(),
        "cluster cells changed across the byte round trip"
    );
    for (original, rebuilt) in row.cells().iter().zip(decoded_row.cells()) {
        assert_eq!(
            rebuilt.tchar().as_bytes_with(&table),
            original.tchar().as_bytes_with(&table),
            "a decoded cell resolved to different text"
        );
    }
}

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        assert_cluster_row_round_trips(text);
    }

    let Some((row, consumed)) = CompactRow::from_bytes(data) else {
        return;
    };
    assert!(
        consumed <= data.len(),
        "from_bytes consumed {consumed} bytes of a {}-byte input",
        data.len()
    );

    let _ = row.to_row();

    let encoded = row.to_bytes();
    let Some((decoded, decoded_consumed)) = CompactRow::from_bytes(&encoded) else {
        panic!("a row produced by from_bytes failed to decode after to_bytes");
    };
    assert_eq!(
        decoded_consumed,
        encoded.len(),
        "from_bytes must consume every byte to_bytes wrote"
    );
    assert_eq!(
        decoded.to_bytes(),
        encoded,
        "re-encoding a decoded row changed its bytes"
    );
});
