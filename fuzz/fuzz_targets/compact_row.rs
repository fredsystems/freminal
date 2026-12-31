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
//! Hyperlinks are not in the bytes: a run names one by number in a list held
//! beside them. The input is decoded against a list of two.
//!
//! The byte-level round trip is asserted only from a decoded row, not that
//! `to_bytes` reproduces the fuzz input: the decoder accepts non-canonical
//! encodings, which the module does not promise to preserve.
//!
//! A second round trip builds a row of text sizing block cells with arbitrary
//! geometry (every scale, width, fraction, alignment and offset the geometry
//! accepts, with text in the cell or in the table) and asserts the same
//! survival through `from_row`, `to_bytes`, `from_bytes` and `to_row`. The
//! first four bytes of every input are also read as a geometry word:
//! `from_bits` must either refuse them or accept exactly the word
//! `to_bits` gives back.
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

use std::sync::Arc;

use freminal_buffer::{
    cell::{Cell, natural_cluster},
    compact_row::{CompactRow, LinkTable},
    row::{Row, RowJoin, RowOrigin},
};
use freminal_common::buffer_states::{
    cell_width::WidthSource,
    cluster_table::ClusterTable,
    format_tag::FormatTag,
    tchar::TChar,
    text_sizing::{FractionalScale, HorizontalAlign, MulticellGeometry, TextScale, VerticalAlign},
    url::Url,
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
    let compact = CompactRow::from_row(&row);
    let mut links = LinkTable::default();
    let encoded = compact.to_bytes(&mut links);
    let Some((decoded, consumed)) = CompactRow::from_bytes(&encoded, links.links()) else {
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

/// Build a row of text sizing block cells with arbitrary geometry from `data`.
///
/// Every eight bytes make one cell: a scale, a width, a fraction, the two
/// alignments, a column and a row offset, the text, and the cell's width
/// source and whether an ordinary cell follows it. Out-of-range values are
/// folded into range, so nearly every chunk gives a geometry; a chunk whose
/// fraction is improper is dropped.
fn row_of_multicells(data: &[u8], table: &mut ClusterTable) -> Row {
    let mut cells = Vec::new();
    let (chunks, _) = data.as_chunks::<8>();
    for chunk in chunks {
        let scale = TextScale::clamped(u32::from(chunk[0]));
        let width = chunk[1] % 7 + 1;
        let fractional = FractionalScale::new(chunk[2] & 0x0F, chunk[2] >> 4);
        let vertical = VerticalAlign::from_clamped(u32::from(chunk[3] & 0x03));
        let horizontal = HorizontalAlign::from_clamped(u32::from((chunk[3] >> 2) & 0x03));
        let columns = scale.get() * width;
        let dx = chunk[4] % columns;
        let dy = chunk[5] % scale.get();
        let text = match chunk[6] % 4 {
            0 => TChar::Ascii(chunk[6]),
            1 => TChar::Space,
            2 => TChar::from('中'),
            _ => TChar::from_multicell_text(&"m".repeat(15 + usize::from(chunk[6])), table)
                .unwrap_or(TChar::Space),
        };
        let source = if chunk[7] & 1 == 0 {
            WidthSource::Natural
        } else {
            WidthSource::Explicit
        };
        let Some(geometry) =
            MulticellGeometry::new(scale, width, fractional, vertical, horizontal, dx, dy)
        else {
            continue;
        };
        assert_eq!(
            MulticellGeometry::from_bits(geometry.to_bits()),
            Some(geometry),
            "a geometry changed across its own bits"
        );
        cells.push(Cell::new_multicell(
            text,
            FormatTag::default(),
            geometry,
            source,
        ));
        if chunk[7] & 2 != 0 {
            cells.push(Cell::blank_with_tag(FormatTag::default()));
        }
    }
    Row::from_cells(
        cells.len().max(1),
        RowOrigin::HardBreak,
        RowJoin::NewLogicalLine,
        cells,
    )
}

fn assert_multicell_row_round_trips(data: &[u8]) {
    let mut table = ClusterTable::new();
    let row = row_of_multicells(data, &mut table);
    let compact = CompactRow::from_row(&row);
    assert_eq!(
        compact.to_row().cells(),
        row.cells(),
        "multicell cells changed across the in-memory round trip"
    );
    let mut links = LinkTable::default();
    let encoded = compact.to_bytes(&mut links);
    let Some((decoded, consumed)) = CompactRow::from_bytes(&encoded, links.links()) else {
        panic!("a row with multicell cells failed to decode");
    };
    assert_eq!(
        consumed,
        encoded.len(),
        "from_bytes must consume every byte"
    );
    assert_eq!(
        decoded.to_row().cells(),
        row.cells(),
        "multicell cells changed across the byte round trip"
    );
    assert_eq!(
        decoded.cells().count(),
        row.cells().len(),
        "the in-place reader lost cells"
    );
}

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        assert_cluster_row_round_trips(text);
    }
    assert_multicell_row_round_trips(data);

    if let Some(word) = data.first_chunk::<4>() {
        let bits = u32::from_le_bytes(*word);
        if let Some(geometry) = MulticellGeometry::from_bits(bits) {
            assert_eq!(geometry.to_bits(), bits, "from_bits accepted a spelling");
        }
    }

    // Two links for the runs of the input to name; any other number is malformed.
    let links = ["https://example.com/x", "https://example.com/y"]
        .map(|url| Arc::new(Url::new(None, url.to_string())));
    let Some((row, consumed)) = CompactRow::from_bytes(data, &links) else {
        return;
    };
    assert!(
        consumed <= data.len(),
        "from_bytes consumed {consumed} bytes of a {}-byte input",
        data.len()
    );

    let _ = row.to_row();

    let mut written = LinkTable::default();
    let encoded = row.to_bytes(&mut written);
    let Some((decoded, decoded_consumed)) = CompactRow::from_bytes(&encoded, written.links())
    else {
        panic!("a row produced by from_bytes failed to decode after to_bytes");
    };
    assert_eq!(
        decoded_consumed,
        encoded.len(),
        "from_bytes must consume every byte to_bytes wrote"
    );
    assert_eq!(
        decoded.to_bytes(&mut LinkTable::default()),
        encoded,
        "re-encoding a decoded row changed its bytes"
    );
});
