// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! LZ4-compressed blocks of [`CompactRow`]s (scrollback compression).
//!
//! [`CompactRow`] is the only thing safe to byte-compress —
//! a raw [`crate::cell::Cell`] holds `Arc`/`Box` pointers that cannot
//! survive a byte-for-byte round trip. [`CompressedBlock`] serializes a run
//! of `CompactRow`s, with each hyperlink they share written once,
//! into one contiguous buffer and LZ4-compresses it using `lz4_flex`'s
//! **block format** (not the frame format — the block API is used because
//! it needs no extra frame header/checksum bookkeeping and the exact
//! decompressed length is already known and cheap to store alongside the
//! block).
//!
//! This module is a pure data transform with no knowledge of `Buffer`, the
//! LRU cache, or the idle-driven compression tick — those are wired in by
//! `Buffer`. A `CompressedBlock` round-trips
//! losslessly to the exact `CompactRow`s it was built from (see the
//! module's test suite), and thence to `Row`/`Cell` via
//! [`CompactRow::to_row`].

use conv2::ValueFrom;
use freminal_common::buffer_states::tchar::{ClusterId, TChar};

use crate::compact_row::{CompactRow, WrittenLinks};

/// A single LZ4-compressed block of serialized [`CompactRow`]s.
///
/// Construct via [`CompressedBlock::from_rows`] and recover the original
/// rows via [`CompressedBlock::decompress`] (allocates a fresh scratch
/// buffer) or [`CompressedBlock::decompress_into`] (reuses a
/// caller-provided scratch buffer — the allocation-churn-avoiding path a
/// `Buffer` uses on the read-on-scroll-into-view path).
#[derive(Debug, Clone)]
pub struct CompressedBlock {
    /// The LZ4 block-format compressed payload.
    compressed: Vec<u8>,
    /// Byte length of the pre-compression buffer (the `u32` row-count
    /// prefix, then every row's serialised form, concatenated). `lz4_flex`'s block-format API needs the exact
    /// decompressed length up front to size its output buffer — unlike
    /// the frame format, the block format does not self-describe its own
    /// uncompressed size.
    decompressed_len: u32,
    /// Number of rows contained in this block. Stored redundantly
    /// alongside the row-count prefix baked into the compressed payload
    /// itself, so callers can read it via [`CompressedBlock::row_count`]
    /// without paying for a decompress.
    row_count: u32,
    /// The distinct [`ClusterId`]s held by every `TChar::Cluster` in this
    /// block's rows (text-sizing block text included), sorted ascending by
    /// [`ClusterId::raw`]. `None` when the rows hold no cluster, which is
    /// nearly every block, so the common case allocates nothing.
    ///
    /// Recorded once in [`CompressedBlock::from_rows`] and exact for the
    /// block's whole life: a block's rows never change while compressed
    /// (touching one decompresses it and removes it). A sweep over the cluster
    /// table reads it to mark this block's ids without decompressing.
    cluster_ids: Option<Box<[ClusterId]>>,
}

impl CompressedBlock {
    /// Build a compressed block from a run of `CompactRow`s.
    ///
    /// Also records the block's cluster-id summary (see
    /// [`CompressedBlock::cluster_ids`]) from the rows' characters. The
    /// summary is not part of the compressed payload, and it stays exact
    /// because the rows are immutable while compressed.
    ///
    /// Serializes `rows` into one contiguous buffer prefixed with a
    /// little-endian `u32` row count, writing each hyperlink of the rows once,
    /// then LZ4-compresses that buffer (`lz4_flex::block::compress`).
    #[must_use]
    pub fn from_rows(rows: &[CompactRow]) -> Self {
        // A block spans a bounded number of logical scrollback rows
        // (design target: ~128–256) — nowhere near `u32::MAX`.
        // Degrade to `u32::MAX` rather than panicking if it somehow were
        // not, mirroring the `unwrap_or` convention already established in
        // `compact_row.rs`.
        let row_count = u32::value_from(rows.len()).unwrap_or(u32::MAX);

        let mut plain =
            Vec::with_capacity(4 + rows.iter().map(CompactRow::encoded_len_hint).sum::<usize>());
        plain.extend_from_slice(&row_count.to_le_bytes());
        let mut links = WrittenLinks::default();
        for row in rows {
            row.write_bytes(&mut links, &mut plain);
        }

        let decompressed_len = u32::value_from(plain.len()).unwrap_or(u32::MAX);
        let compressed = lz4_flex::block::compress(&plain);

        let mut ids: Vec<ClusterId> = rows
            .iter()
            .flat_map(CompactRow::chars)
            .filter_map(|c| match c {
                TChar::Cluster(id) => Some(*id),
                _ => None,
            })
            .collect();
        ids.sort_unstable_by_key(|id| id.raw());
        ids.dedup();
        let cluster_ids = if ids.is_empty() {
            None
        } else {
            Some(ids.into_boxed_slice())
        };

        Self {
            compressed,
            decompressed_len,
            row_count,
            cluster_ids,
        }
    }

    /// The distinct cluster ids held by this block's rows, sorted ascending
    /// by [`ClusterId::raw`]; empty when the rows hold none.
    ///
    /// Read without decompressing: it is recorded when the block is built and
    /// stays exact because the rows never change while compressed.
    #[must_use]
    pub fn cluster_ids(&self) -> &[ClusterId] {
        self.cluster_ids.as_deref().unwrap_or(&[])
    }

    /// Decompress this block back into its original `CompactRow`s,
    /// allocating a fresh scratch buffer for the decompressed bytes.
    ///
    /// Prefer [`CompressedBlock::decompress_into`] when decompressing
    /// repeatedly (e.g. on every scroll-into-view) to reuse one scratch
    /// buffer instead of allocating on every call.
    ///
    /// Returns `None` if the compressed payload is malformed/corrupt —
    /// never panics on bad input.
    #[must_use]
    pub fn decompress(&self) -> Option<Vec<CompactRow>> {
        let mut scratch = Vec::new();
        self.decompress_into(&mut scratch)
    }

    /// Like [`CompressedBlock::decompress`], but decompresses into
    /// `scratch` (cleared and resized as needed) instead of allocating a
    /// fresh buffer on every call. This is the allocation-churn-avoiding
    /// path `Buffer` uses for its decompress-on-scroll
    /// path.
    ///
    /// Returns `None` if the compressed payload is malformed/corrupt —
    /// never panics on bad input.
    #[must_use]
    pub fn decompress_into(&self, scratch: &mut Vec<u8>) -> Option<Vec<CompactRow>> {
        // `decompressed_len` was itself derived from a real `Vec<u8>`'s
        // `len()` in `from_rows`, so this conversion cannot fail in
        // practice; degrade to `usize::MAX` (which will simply fail the
        // subsequent `decompress_into` call against a too-small/garbage
        // buffer) rather than panicking.
        let len = usize::value_from(self.decompressed_len).unwrap_or(usize::MAX);
        scratch.clear();
        scratch.resize(len, 0);

        let written = lz4_flex::block::decompress_into(&self.compressed, scratch).ok()?;
        if written != len {
            // A truncated/corrupt block decompressed to fewer bytes than
            // recorded; the payload cannot be trusted.
            return None;
        }

        let count_bytes = scratch.get(..4)?;
        let count_arr: [u8; 4] = count_bytes.try_into().ok()?;
        let stored_row_count = u32::from_le_bytes(count_arr);
        if stored_row_count != self.row_count {
            // The self-described row count inside the decompressed
            // payload disagrees with the count recorded alongside the
            // compressed bytes — the payload has been corrupted.
            return None;
        }

        let row_count = usize::value_from(self.row_count).unwrap_or(0);
        let mut rows = Vec::with_capacity(row_count.min(scratch.len()));
        let mut offset = 4usize;
        let mut links = Vec::new();
        for _ in 0..row_count {
            rows.push(CompactRow::read_bytes(scratch, &mut offset, &mut links)?);
        }

        Some(rows)
    }

    /// Number of rows contained in this block.
    #[must_use]
    pub fn row_count(&self) -> usize {
        // `u32 -> usize` is lossless on every platform this crate targets
        // (desktop, `usize` is at least 32 bits there); see `expand_runs`
        // in `compact_row.rs` for the same reasoning. Uses the checked
        // `conv2` conversion (rather than `as`) per the workspace's
        // numeric-conversion convention, degrading to `usize::MAX` in the
        // unreachable failure case.
        usize::value_from(self.row_count).unwrap_or(usize::MAX)
    }

    /// Compressed size in bytes — the actual heap allocation size
    /// (`len()`, not `capacity()`) of the LZ4-compressed payload. Useful
    /// for reporting the ratio achieved over the pre-compression
    /// (flat compact) size.
    #[must_use]
    pub const fn compressed_bytes(&self) -> usize {
        self.compressed.len()
    }

    /// Heap bytes retained by this block's backing allocation, computed
    /// from allocation *capacity* (the real resident cost), not `len()`.
    /// Mirrors the accounting style of [`CompactRow::heap_bytes`] and
    /// `Buffer::heap_bytes`. Includes the cluster-id summary when the block
    /// has one (a boxed slice's length is its allocation), so a block of
    /// cluster-heavy rows is not under-reported.
    #[must_use]
    pub const fn heap_bytes(&self) -> usize {
        let summary = match &self.cluster_ids {
            Some(ids) => ids.len().saturating_mul(std::mem::size_of::<ClusterId>()),
            None => 0,
        };
        self.compressed.capacity().saturating_add(summary)
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::{
        buffer_states::{fonts::FontWeight, tchar::TChar},
        colors::TerminalColor,
    };

    use freminal_common::buffer_states::cell_width::{CellWidth, WidthSource};

    use crate::row::{LineWidth, Row, RowJoin, RowOrigin};

    use super::*;

    fn ascii_row(width: usize, text: &str) -> Row {
        let mut row = Row::new(width);
        let chars: Vec<TChar> = text.bytes().map(TChar::Ascii).collect();
        row.insert_text(
            0,
            &chars,
            &freminal_common::buffer_states::format_tag::FormatTag::default(),
        );
        row
    }

    /// Round-trip `rows` through a `CompressedBlock` and assert every row
    /// comes back byte-for-byte identical (compared via the rebuilt `Row`,
    /// mirroring `compact_row.rs`'s `assert_round_trip_exact`).
    fn assert_block_round_trip_exact(rows: &[Row]) {
        let compact_rows: Vec<CompactRow> = rows.iter().map(CompactRow::from_row).collect();

        let block = CompressedBlock::from_rows(&compact_rows);
        assert_eq!(block.row_count(), rows.len());

        let decompressed = block.decompress().expect("block should decompress");
        assert_eq!(decompressed.len(), rows.len());

        for (original, decoded) in rows.iter().zip(decompressed.iter()) {
            let rebuilt = decoded.to_row();
            assert_eq!(rebuilt.cells(), original.cells());
            assert_eq!(rebuilt.max_width(), original.max_width());
            assert_eq!(rebuilt.origin, original.origin);
            assert_eq!(rebuilt.join, original.join);
            assert_eq!(rebuilt.line_width, original.line_width);
        }
    }

    #[test]
    fn round_trip_plain_rows() {
        let rows = vec![
            ascii_row(20, "hello world"),
            ascii_row(20, "the quick brown fox"),
            ascii_row(20, "jumps over the lazy dog"),
        ];
        assert_block_round_trip_exact(&rows);
    }

    #[test]
    fn round_trip_colored_runs() {
        let mut row_a = Row::new(10);
        let mut red_tag = freminal_common::buffer_states::format_tag::FormatTag::default();
        red_tag.colors.set_color(TerminalColor::Red);
        row_a.insert_text(0, &[TChar::Ascii(b'a'), TChar::Ascii(b'b')], &red_tag);

        let mut row_b = Row::new(10);
        let mut bold_tag = freminal_common::buffer_states::format_tag::FormatTag::default();
        bold_tag.attributes.set_font_weight(FontWeight::Bold);
        row_b.insert_text(0, &[TChar::Ascii(b'c'), TChar::Ascii(b'd')], &bold_tag);

        assert_block_round_trip_exact(&[row_a, row_b]);
    }

    #[test]
    fn round_trip_palette_index_colors() {
        let tag = freminal_common::buffer_states::format_tag::FormatTag::default();

        let mut row_a = Row::new(10);
        let mut fg_tag = tag.clone();
        fg_tag.colors.set_color(TerminalColor::PaletteIndex(196));
        row_a.insert_text(0, &[TChar::Ascii(b'a'), TChar::Ascii(b'b')], &fg_tag);

        let mut row_b = Row::new(10);
        let mut bg_tag = tag.clone();
        bg_tag
            .colors
            .set_background_color(TerminalColor::PaletteIndex(82));
        row_b.insert_text(0, &[TChar::Ascii(b'c')], &bg_tag);

        let mut row_c = Row::new(10);
        let mut all_tag = tag;
        all_tag.colors.set_color(TerminalColor::PaletteIndex(1));
        all_tag
            .colors
            .set_background_color(TerminalColor::PaletteIndex(255));
        all_tag
            .colors
            .set_underline_color(TerminalColor::PaletteIndex(7));
        row_c.insert_text(0, &[TChar::Ascii(b'd'), TChar::Ascii(b'e')], &all_tag);

        let rows = [row_a, row_b, row_c];
        assert_block_round_trip_exact(&rows);

        // `cells()` equality already covers the colours; pin the palette
        // indices explicitly so a lossy encoding cannot hide behind it.
        let compact: Vec<CompactRow> = rows.iter().map(CompactRow::from_row).collect();
        let decoded = CompressedBlock::from_rows(&compact)
            .decompress()
            .expect("block should decompress");
        let last = decoded[2].to_row();
        let cell = &last.cells()[0];
        let tag = cell.tag();
        assert_eq!(tag.colors.color, TerminalColor::PaletteIndex(1));
        assert_eq!(
            tag.colors.background_color,
            TerminalColor::PaletteIndex(255)
        );
        assert_eq!(tag.colors.underline_color, TerminalColor::PaletteIndex(7));
    }

    #[test]
    fn round_trip_clusters_of_every_size() {
        use freminal_common::buffer_states::cluster_table::ClusterTable;

        let tag = freminal_common::buffer_states::format_tag::FormatTag::default();
        let mut table = ClusterTable::new();
        let texts: Vec<String> = [15usize, 17, 64, 256]
            .iter()
            .map(|&len| {
                let mut text = String::from(if len % 2 == 1 { "a" } else { "\u{00E9}" });
                while text.len() < len {
                    text.push('\u{0301}');
                }
                assert_eq!(text.len(), len);
                text
            })
            .collect();
        let rows: Vec<Row> = texts
            .iter()
            .map(|text| {
                let cluster = TChar::from_cluster(text, &mut table);
                assert!(matches!(cluster, TChar::Cluster(_)), "len {}", text.len());
                let mut row = Row::new(20);
                row.insert_text(0, &[TChar::Ascii(b'x'), cluster, TChar::from('é')], &tag);
                row
            })
            .collect();
        assert_block_round_trip_exact(&rows);

        // After the block round trip, the decoded cluster cells still resolve
        // through the table to the original text.
        let compact: Vec<CompactRow> = rows.iter().map(CompactRow::from_row).collect();
        let decoded = CompressedBlock::from_rows(&compact)
            .decompress()
            .expect("block should decompress");
        for (text, row) in texts.iter().zip(decoded.iter()) {
            let rebuilt = row.to_row();
            assert_eq!(
                rebuilt.cells()[1].tchar().as_bytes_with(&table),
                text.as_bytes()
            );
        }
    }

    #[test]
    fn round_trip_wide_chars() {
        let mut row = Row::new(10);
        let tag = freminal_common::buffer_states::format_tag::FormatTag::default();
        row.insert_text(0, &[TChar::from('中'), TChar::from('文')], &tag);
        assert_block_round_trip_exact(&[row]);
    }

    #[test]
    fn round_trip_url_tags() {
        use std::sync::Arc;

        let mut row = Row::new(10);
        let url_tag = freminal_common::buffer_states::format_tag::FormatTag {
            url: Some(Arc::new(freminal_common::buffer_states::url::Url::new(
                Some("id1".to_string()),
                "https://example.com".to_string(),
            ))),
            ..freminal_common::buffer_states::format_tag::FormatTag::default()
        };
        row.insert_text(0, &[TChar::Ascii(b'a'), TChar::Ascii(b'b')], &url_tag);
        assert_block_round_trip_exact(&[row]);
    }

    /// A link under many styled runs is written once for the block, and the
    /// runs share one allocation again afterwards. Either one done for each run
    /// lets a little output need gigabytes.
    #[test]
    fn a_link_is_stored_once_however_many_runs_carry_it() {
        use std::sync::Arc;

        use freminal_common::buffer_states::{format_tag::FormatTag, url::Url};

        const COLUMNS: usize = 80;
        const LINK_BYTES: usize = 8192;

        let link = Arc::new(Url::new(None, "a".repeat(LINK_BYTES)));
        let rows: Vec<CompactRow> = (0..256)
            .map(|_| {
                let mut row = Row::new(COLUMNS);
                for column in 0..COLUMNS {
                    let mut tag = FormatTag {
                        url: Some(Arc::clone(&link)),
                        ..FormatTag::default()
                    };
                    let color = u8::try_from(column % 2).unwrap();
                    tag.colors.set_color(TerminalColor::Custom(color, 0, 0));
                    row.insert_text(column, &[TChar::Ascii(b'x')], &tag);
                }
                CompactRow::from_row(&row)
            })
            .collect();
        let runs = 256 * COLUMNS;

        let block = CompressedBlock::from_rows(&rows);
        let plain = usize::value_from(block.decompressed_len).unwrap();
        assert!(
            plain < LINK_BYTES + runs * 64,
            "{plain} bytes for one {LINK_BYTES}-byte link under {runs} runs"
        );

        let decoded: Vec<Row> = block
            .decompress()
            .expect("the block decodes")
            .iter()
            .map(CompactRow::to_row)
            .collect();
        let mut links = decoded
            .iter()
            .flat_map(Row::cells)
            .filter_map(|cell| cell.tag().url.as_ref());
        let first = links.next().expect("the link survives");
        assert_eq!(first, &link);
        assert_eq!(
            links.filter(|url| Arc::ptr_eq(url, first)).count(),
            runs - 1
        );
    }

    #[test]
    fn round_trip_blank_and_sparse_rows() {
        let rows = vec![Row::new(80), Row::new(80), ascii_row(80, "x")];
        assert_block_round_trip_exact(&rows);
    }

    #[test]
    fn round_trip_block_boundary_many_rows() {
        // A representative block-sized run (256 logical scrollback rows,
        // per the design target of ~128–256 rows/block),
        // asserting every row survives the round trip.
        let rows: Vec<Row> = (0..256)
            .map(|i| ascii_row(80, &format!("scrollback line number {i}")))
            .collect();
        assert_block_round_trip_exact(&rows);
    }

    #[test]
    fn round_trip_high_entropy_block() {
        // Pseudo-random-looking content (varied colors, varied text, no
        // shared structure) — the pessimistic "high-entropy colored"
        // bracket from the feasibility spike. Still must
        // round-trip exactly even though the compression ratio is worse.
        let mut rows = Vec::new();
        let mut seed: u32 = 0x1234_5678;
        for i in 0..64 {
            let mut row = Row::new(40);
            for col in 0..40 {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let byte = u8::try_from(32 + (seed >> 24) % 95).unwrap();
                let mut tag = freminal_common::buffer_states::format_tag::FormatTag::default();
                tag.colors.set_color(TerminalColor::Custom(
                    u8::try_from((seed >> 16) & 0xFF).unwrap(),
                    u8::try_from((seed >> 8) & 0xFF).unwrap(),
                    u8::try_from(seed & 0xFF).unwrap(),
                ));
                row.insert_text(col, &[TChar::Ascii(byte)], &tag);
            }
            rows.push(row);
            let _ = i;
        }
        assert_block_round_trip_exact(&rows);
    }

    #[test]
    fn round_trip_every_line_width_and_origin() {
        let mut rows = Vec::new();
        for origin in [
            RowOrigin::HardBreak,
            RowOrigin::SoftWrap,
            RowOrigin::ScrollFill,
        ] {
            for line_width in [
                LineWidth::Normal,
                LineWidth::DoubleWidth,
                LineWidth::DoubleHeightTop,
                LineWidth::DoubleHeightBottom,
            ] {
                let tag = freminal_common::buffer_states::format_tag::FormatTag::default();
                let cells = vec![crate::cell::Cell::new(
                    TChar::Ascii(b'x'),
                    tag,
                    CellWidth::Single,
                    WidthSource::Natural,
                )];
                let mut row = Row::from_cells(10, origin, RowJoin::NewLogicalLine, cells);
                row.line_width = line_width;
                rows.push(row);
            }
        }
        assert_block_round_trip_exact(&rows);
    }

    #[test]
    fn compressed_bytes_smaller_than_sum_of_compact_row_heap_bytes_for_compressible_block() {
        // A representative compressible block: many rows sharing the same
        // uniform (non-default) formatting and repetitive text — the
        // "shell session (typical)" bracket from the feasibility
        // spike, where compression on top of the flat compact form is
        // expected to help substantially.
        let mut tag = freminal_common::buffer_states::format_tag::FormatTag::default();
        tag.colors.set_color(TerminalColor::Green);

        let compact_rows: Vec<CompactRow> = (0..200)
            .map(|_| {
                let mut row = Row::new(120);
                let text = "the quick brown fox jumps over the lazy dog ".repeat(2);
                let chars: Vec<TChar> = text.bytes().map(TChar::Ascii).collect();
                row.insert_text(0, &chars, &tag);
                CompactRow::from_row(&row)
            })
            .collect();

        let sum_compact_heap_bytes: usize = compact_rows.iter().map(CompactRow::heap_bytes).sum();

        let block = CompressedBlock::from_rows(&compact_rows);

        assert!(
            block.compressed_bytes() < sum_compact_heap_bytes,
            "compressed size ({}) should be smaller than the sum of the rows' \
             CompactRow heap bytes ({})",
            block.compressed_bytes(),
            sum_compact_heap_bytes
        );
    }

    #[test]
    fn decompress_into_reuses_scratch_buffer() {
        let rows = [ascii_row(20, "hello world"), ascii_row(20, "goodbye world")];
        let compact_rows: Vec<CompactRow> = rows.iter().map(CompactRow::from_row).collect();
        let block = CompressedBlock::from_rows(&compact_rows);

        let mut scratch = Vec::new();
        let first = block.decompress_into(&mut scratch).unwrap();
        assert_eq!(first.len(), 2);

        // Reuse the same scratch buffer for a second decompress call —
        // must still decode correctly (scratch is cleared/resized inside
        // `decompress_into`, not assumed empty on entry).
        scratch.extend_from_slice(&[0xAA; 64]); // pollute the buffer
        let second = block.decompress_into(&mut scratch).unwrap();
        assert_eq!(second.len(), 2);
        assert_eq!(second[0].to_row().cells(), first[0].to_row().cells());
    }

    #[test]
    fn heap_bytes_reports_compressed_buffer_capacity() {
        let rows = [ascii_row(20, "hello world"), ascii_row(20, "goodbye world")];
        let compact_rows: Vec<CompactRow> = rows.iter().map(CompactRow::from_row).collect();
        let block = CompressedBlock::from_rows(&compact_rows);

        // `heap_bytes` reports the compressed payload's allocation *capacity*
        // (the real resident cost that `Buffer::heap_bytes` sums), so it must
        // be at least the live byte length and never smaller than
        // `compressed_bytes()` (which reports `len()`).
        assert!(block.heap_bytes() >= block.compressed_bytes());
        assert!(block.compressed_bytes() > 0);
    }

    #[test]
    fn heap_bytes_counts_the_cluster_summary() {
        use freminal_common::buffer_states::cluster_table::ClusterTable;

        let mut table = ClusterTable::new();
        let a = long_cluster("e", 15, &mut table);
        let b = long_cluster("o", 17, &mut table);
        let block = CompressedBlock::from_rows(&[row_holding(&[a, b])]);

        let ids = block.cluster_ids().len();
        assert_eq!(ids, 2);
        assert_eq!(
            block.heap_bytes(),
            block.compressed.capacity() + std::mem::size_of_val(block.cluster_ids()),
            "the summary allocation is part of the block's heap cost"
        );
    }

    #[test]
    fn heap_bytes_of_an_ascii_block_is_only_the_compressed_payload() {
        let compact = [CompactRow::from_row(&ascii_row(20, "hello"))];
        let block = CompressedBlock::from_rows(&compact);
        assert!(block.cluster_ids.is_none());
        assert_eq!(block.heap_bytes(), block.compressed.capacity());
    }

    fn row_holding(chars: &[TChar]) -> CompactRow {
        let mut row = Row::new(20);
        row.insert_text(
            0,
            chars,
            &freminal_common::buffer_states::format_tag::FormatTag::default(),
        );
        CompactRow::from_row(&row)
    }

    /// A cluster too long for inline storage, distinct per (`base`, `len`).
    fn long_cluster(
        base: &str,
        len: usize,
        table: &mut freminal_common::buffer_states::cluster_table::ClusterTable,
    ) -> TChar {
        let mut text = String::from(base);
        while text.len() < len {
            text.push('\u{0301}');
        }
        let tchar = TChar::from_cluster(&text, table);
        assert!(matches!(tchar, TChar::Cluster(_)));
        tchar
    }

    fn cluster_ids_of(tchar: TChar) -> ClusterId {
        match tchar {
            TChar::Cluster(id) => id,
            other => panic!("expected a cluster, got {other:?}"),
        }
    }

    /// Every cluster id found by decompressing `block`, sorted and deduplicated.
    fn ids_found_by_decompressing(block: &CompressedBlock) -> Vec<ClusterId> {
        let mut ids: Vec<ClusterId> = block
            .decompress()
            .expect("block should decompress")
            .iter()
            .flat_map(|row| row.chars().to_vec())
            .filter_map(|c| match c {
                TChar::Cluster(id) => Some(id),
                _ => None,
            })
            .collect();
        ids.sort_unstable_by_key(|id| id.raw());
        ids.dedup();
        ids
    }

    #[test]
    fn plain_ascii_block_has_an_empty_cluster_summary() {
        let compact: Vec<CompactRow> = [ascii_row(20, "hello"), ascii_row(20, "world")]
            .iter()
            .map(CompactRow::from_row)
            .collect();
        let block = CompressedBlock::from_rows(&compact);
        assert_eq!(block.cluster_ids().len(), 0);
        assert!(block.cluster_ids.is_none(), "no allocation for no clusters");
    }

    #[test]
    fn cluster_summary_is_the_distinct_ids_sorted() {
        use freminal_common::buffer_states::cluster_table::ClusterTable;

        let mut table = ClusterTable::new();
        let a = long_cluster("e", 15, &mut table);
        let b = long_cluster("o", 17, &mut table);
        let c = long_cluster("u", 19, &mut table);
        let (ida, idb, idc) = (cluster_ids_of(a), cluster_ids_of(b), cluster_ids_of(c));

        // Out of order, and `a` repeated within a row and across rows.
        let rows = [
            row_holding(&[c, a, TChar::Ascii(b'x'), a]),
            row_holding(&[b, TChar::Ascii(b'y')]),
            row_holding(&[a, c]),
        ];
        let block = CompressedBlock::from_rows(&rows);

        let mut expected = vec![ida, idb, idc];
        expected.sort_unstable_by_key(|id| id.raw());
        assert_eq!(expected.len(), 3, "the three clusters are distinct");
        assert_eq!(block.cluster_ids(), expected.as_slice());
    }

    #[test]
    fn cluster_summary_includes_text_sizing_block_text() {
        use freminal_common::buffer_states::cluster_table::ClusterTable;

        let mut table = ClusterTable::new();
        let text = TChar::from_multicell_text("qqqqqqqqqqqqqqqqqqqqqqqq", &mut table).unwrap();
        let id = cluster_ids_of(text);

        let block = CompressedBlock::from_rows(&[row_holding(&[TChar::Ascii(b'a'), text])]);
        assert_eq!(block.cluster_ids(), &[id]);
    }

    #[test]
    fn cluster_summary_agrees_with_decompressing_the_block() {
        use freminal_common::buffer_states::cluster_table::ClusterTable;

        let mut table = ClusterTable::new();
        let a = long_cluster("e", 15, &mut table);
        let b = long_cluster("o", 17, &mut table);
        let block_text = TChar::from_multicell_text("zzzzzzzzzzzzzzzzzzzz", &mut table).unwrap();
        let rows = [
            row_holding(&[a, TChar::Ascii(b'x')]),
            row_holding(&[TChar::Ascii(b'y')]),
            row_holding(&[b, a, block_text]),
        ];
        let block = CompressedBlock::from_rows(&rows);

        let found = ids_found_by_decompressing(&block);
        assert_eq!(found.len(), 3);
        assert_eq!(block.cluster_ids(), found.as_slice());
    }

    #[test]
    fn empty_block_round_trips() {
        let block = CompressedBlock::from_rows(&[]);
        assert_eq!(block.row_count(), 0);
        let decompressed = block.decompress().unwrap();
        assert!(decompressed.is_empty());
    }

    #[test]
    fn malformed_compressed_bytes_returns_none_not_panic() {
        let rows = [ascii_row(20, "hello world")];
        let compact_rows: Vec<CompactRow> = rows.iter().map(CompactRow::from_row).collect();
        let mut block = CompressedBlock::from_rows(&compact_rows);

        // Corrupt the compressed payload in place.
        for byte in &mut block.compressed {
            *byte ^= 0xFF;
        }

        assert!(block.decompress().is_none());
    }

    #[test]
    fn truncated_compressed_bytes_returns_none_not_panic() {
        let rows: Vec<Row> = (0..8).map(|i| ascii_row(40, &format!("row {i}"))).collect();
        let compact_rows: Vec<CompactRow> = rows.iter().map(CompactRow::from_row).collect();
        let mut block = CompressedBlock::from_rows(&compact_rows);

        block.compressed.truncate(block.compressed.len() / 2);

        // Must not panic; either decodes to something wrong-but-safe or
        // returns `None`. We only assert it never panics — the call
        // itself completing is the assertion.
        let _ = block.decompress();
    }

    #[test]
    fn row_count_mismatch_after_corruption_returns_none() {
        // Build a block, then hand-construct a `CompressedBlock` whose
        // recorded `row_count` disagrees with what's actually baked into
        // the compressed payload, to exercise the consistency check.
        let rows = [ascii_row(20, "hello"), ascii_row(20, "world")];
        let compact_rows: Vec<CompactRow> = rows.iter().map(CompactRow::from_row).collect();
        let mut block = CompressedBlock::from_rows(&compact_rows);
        block.row_count = 99; // now disagrees with the baked-in prefix

        assert!(block.decompress().is_none());
    }
}
