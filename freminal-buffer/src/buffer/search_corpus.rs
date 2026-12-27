// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The text that scrollback search matches against.
//!
//! One read-only walk over the retained rows gives each entry's text and
//! column span, by the same entry rule the selection walks use (see
//! `selection_unit`), which is the row flatten's rule. A flatten would also
//! build format tags and URL matches that a search discards, and would restore
//! every compressed block in the buffer to read them.

use std::ops::ControlFlow;

use conv2::ValueFrom;
use freminal_common::buffer_states::{buffer_type::BufferType, tchar::TChar};

use crate::buffer::{Buffer, compression::RowReader, selection_unit::try_for_each_entry};

impl Buffer {
    /// The searchable text of the buffer and the column span of each entry,
    /// as two parallel vectors.
    ///
    /// The rows run from the oldest retained row to the last row of the live
    /// window; the alternate screen has no scrollback, so there they are the
    /// window's rows only. Rows are separated by one [`TChar::NewLine`] of
    /// span `0`, with none after the last, so a blank row is an empty stretch
    /// between separators. Every other entry spans the columns it covers on
    /// its row.
    ///
    /// Nothing in the buffer changes: compacted rows are read in place, and a
    /// compressed block is decoded into a temporary that is dropped when the
    /// walk moves on to the next one.
    #[must_use]
    pub fn search_text_corpus(&self) -> (Vec<TChar>, Vec<u8>) {
        let (window_start, end) = self.visible_window_bounds(0, 0);
        let start = match self.kind {
            BufferType::Primary => 0,
            BufferType::Alternate => window_start,
        };

        let mut chars = Vec::new();
        let mut widths = Vec::new();
        let mut reader = RowReader::new(self);
        for idx in start..end {
            if idx > start {
                chars.push(TChar::NewLine);
                widths.push(0);
            }
            let _ = try_for_each_entry(reader.row(idx), |entry| {
                chars.push(entry.text);
                // At most the 49 columns of the largest text sizing block, so
                // the saturation is not reachable.
                let span = entry.last_col - entry.first_col + 1;
                widths.push(u8::value_from(span).unwrap_or(u8::MAX));
                ControlFlow::<()>::Continue(())
            });
        }
        (chars, widths)
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::buffer_states::{
        cell_width::WidthSource,
        modes::irm::Irm,
        text_sizing::{TextScale, TextSizing},
    };
    use proptest::prelude::*;

    use super::*;
    use crate::{buffer::MulticellBlock, row::Row};

    /// A family emoji: too long to be held inline, so it is interned.
    const CLUSTER: &str = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}";

    fn print(buf: &mut Buffer, s: &str) {
        let text: Vec<TChar> = s.chars().map(TChar::from).collect();
        buf.insert_text(&text);
    }

    fn print_cluster(buf: &mut Buffer) {
        let cluster = TChar::new_from_many_chars(CLUSTER.as_bytes(), buf.clusters_mut())
            .expect("a valid cluster");
        assert!(matches!(cluster, TChar::Cluster(_)), "setup: interned");
        buf.insert_text(&[cluster]);
    }

    fn print_block(buf: &mut Buffer, scale: u8, width: u8) {
        buf.insert_multicells(
            TextSizing {
                scale: TextScale::new(scale).expect("a valid scale"),
                ..TextSizing::default()
            },
            &[MulticellBlock {
                text: TChar::Ascii(b'B'),
                width,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
    }

    fn new_line(buf: &mut Buffer) {
        buf.handle_lf();
        buf.handle_cr();
    }

    /// What the two full flattens give: the scrollback, a separator when it
    /// holds any row, then the visible window. It decompresses the rows it
    /// reads, so it must run after the walk under test.
    fn flattened(buf: &mut Buffer) -> (Vec<TChar>, Vec<u8>) {
        let (visible_chars, _, _, _, visible_widths) =
            buf.visible_as_tchars_tags_widths_full_merge(0);
        let (mut chars, _, row_offsets, _, mut widths) = buf.scrollback_as_tchars_tags_widths(0);
        if !row_offsets.is_empty() {
            chars.push(TChar::NewLine);
            widths.push(0);
        }
        chars.extend(visible_chars);
        widths.extend(visible_widths);
        (chars, widths)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Storage {
        Live,
        Compacted,
        /// Compacted, then the scrollback moved into blocks of this many rows.
        Compressed(usize),
    }

    fn store(buf: &mut Buffer, storage: Storage) {
        if storage == Storage::Live {
            return;
        }
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let Storage::Compressed(block_rows) = storage else {
            return;
        };
        if buf.kind == BufferType::Alternate {
            return;
        }
        let scrollback = buf.visible_window_start(0);
        let mut from = 0;
        while from < scrollback {
            let count = block_rows.min(scrollback - from);
            assert!(buf.compress_scrollback_block(from, count), "setup");
            from += count;
        }
    }

    /// What each row holds: whether it is compacted or evicted, and its heap.
    fn storage_of(buf: &Buffer) -> Vec<(bool, bool, usize)> {
        buf.rows()
            .iter()
            .map(|row: &Row| (row.is_compact(), row.is_evicted(), row.storage_heap_bytes()))
            .collect()
    }

    /// The walk over `buf` in `storage` equals the flatten, and leaves every
    /// row as it was. Returns the corpus.
    fn assert_matches_flatten(mut buf: Buffer, storage: Storage) -> (Vec<TChar>, Vec<u8>) {
        store(&mut buf, storage);
        let before = storage_of(&buf);
        let blocks = buf.blocks.len();

        let corpus = buf.search_text_corpus();

        assert_eq!(storage_of(&buf), before, "{storage:?}: a row changed");
        assert_eq!(buf.blocks.len(), blocks, "{storage:?}: a block was dropped");
        let expected = flattened(&mut buf);
        assert_eq!(corpus.0, expected.0, "{storage:?}: characters");
        assert_eq!(corpus.1, expected.1, "{storage:?}: widths");
        corpus
    }

    const STORAGES: [Storage; 4] = [
        Storage::Live,
        Storage::Compacted,
        Storage::Compressed(3),
        Storage::Compressed(usize::MAX),
    ];

    fn assert_all_storages(build: impl Fn() -> Buffer) -> (Vec<TChar>, Vec<u8>) {
        let [live, rest @ ..] = STORAGES;
        let corpus = assert_matches_flatten(build(), live);
        for storage in rest {
            assert_eq!(assert_matches_flatten(build(), storage), corpus);
        }
        corpus
    }

    /// Wide cells, clusters, blocks, blank rows and soft wraps, most of them
    /// in scrollback.
    fn mixed() -> Buffer {
        let mut buf = Buffer::new(10, 4).with_scrollback_limit(200);
        for _ in 0..4 {
            print(&mut buf, "ab \u{4e2d}\u{6587} cd");
            print_cluster(&mut buf);
            new_line(&mut buf);
            new_line(&mut buf);
            print(&mut buf, "a soft wrapped line of text   ");
            new_line(&mut buf);
            // Nine columns are used, so the wide cell moves to the next row.
            print(&mut buf, "abcdefghi\u{4e2d}");
            new_line(&mut buf);
            print_block(&mut buf, 2, 2);
            print(&mut buf, "tail");
            new_line(&mut buf);
            new_line(&mut buf);
        }
        buf
    }

    #[test]
    fn corpus_matches_the_flatten_over_mixed_rows_in_every_storage() {
        let (chars, widths) = assert_all_storages(mixed);

        assert!(chars.iter().any(|c| matches!(c, TChar::Cluster(_))));
        assert!(widths.contains(&2), "a wide cell");
        assert!(widths.contains(&4), "a block two cells of scale two wide");
        let buf = mixed();
        assert!(buf.visible_window_start(0) > 6, "setup: several blocks");
    }

    #[test]
    fn corpus_matches_the_flatten_for_a_block_across_the_scrollback_seam() {
        let build = || {
            let mut buf = Buffer::new(10, 3).with_scrollback_limit(100);
            for _ in 0..5 {
                print(&mut buf, "p");
                new_line(&mut buf);
            }
            print_block(&mut buf, 3, 1);
            // The block scrolls up to take the whole three-row screen, with the
            // cursor on its top row: two line feeds reach the bottom and two
            // more leave the block's top two rows in the scrollback.
            for _ in 0..4 {
                new_line(&mut buf);
            }
            let top = buf
                .rows()
                .iter()
                .position(|row| row.cells().iter().any(|c| c.multicell().is_some()))
                .expect("setup: a block");
            assert_eq!(buf.visible_window_start(0), top + 2, "setup: straddling");
            buf
        };
        let (chars, widths) = assert_all_storages(build);
        let entries = chars.iter().zip(&widths).filter(|(_, w)| **w == 3);
        assert_eq!(
            entries.map(|(c, _)| *c).collect::<Vec<_>>(),
            [TChar::Ascii(b'B'), TChar::Space, TChar::Space],
            "text on the top row, a space on each lower row"
        );
    }

    #[test]
    fn corpus_of_a_buffer_shorter_than_the_screen_holds_only_its_rows() {
        let build = || {
            let mut buf = Buffer::new(10, 8);
            print(&mut buf, "a");
            new_line(&mut buf);
            print(&mut buf, "b");
            buf
        };
        let (chars, widths) = assert_all_storages(build);
        assert_eq!(
            chars,
            [TChar::Ascii(b'a'), TChar::NewLine, TChar::Ascii(b'b')]
        );
        assert_eq!(widths, [1, 0, 1]);
    }

    #[test]
    fn corpus_of_an_untouched_buffer_matches_the_flatten() {
        assert_all_storages(|| Buffer::new(10, 4));
    }

    #[test]
    fn corpus_keeps_one_separator_for_each_blank_row() {
        let build = || {
            let mut buf = Buffer::new(5, 2).with_scrollback_limit(100);
            for _ in 0..6 {
                new_line(&mut buf);
            }
            buf
        };
        let (chars, _) = assert_all_storages(build);
        assert_eq!(chars.len(), build().rows().len() - 1);
        assert!(chars.iter().all(|c| *c == TChar::NewLine));
    }

    #[test]
    fn corpus_of_the_alternate_screen_holds_its_rows_alone() {
        let build = || {
            let mut buf = mixed();
            buf.switch_to_alternate_cleared();
            buf.set_cursor_pos(Some(0), Some(0));
            print(&mut buf, "only here \u{4e2d}");
            buf
        };
        let (chars, _) = assert_all_storages(build);
        let rows = chars.split(|c| *c == TChar::NewLine).count();
        assert_eq!(rows, 4);
    }

    #[derive(Debug, Clone)]
    enum Op {
        Text(String),
        Cluster,
        Block { scale: u8, width: u8 },
        NewLine,
        Move { x: usize, y: usize },
        EraseToEnd,
        Alternate,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            6 => "[a-z \u{e9}\u{4e2d}]{1,30}".prop_map(Op::Text),
            1 => Just(Op::Cluster),
            2 => (1u8..4, 1u8..4).prop_map(|(scale, width)| Op::Block { scale, width }),
            4 => Just(Op::NewLine),
            1 => (0usize..20, 0usize..6).prop_map(|(x, y)| Op::Move { x, y }),
            1 => Just(Op::EraseToEnd),
            1 => Just(Op::Alternate),
        ]
    }

    fn storage() -> impl Strategy<Value = Storage> {
        prop_oneof![
            Just(Storage::Live),
            Just(Storage::Compacted),
            (1usize..8).prop_map(Storage::Compressed),
        ]
    }

    proptest! {
        #[test]
        fn corpus_matches_the_flatten_over_random_output(
            width in 2usize..20,
            height in 1usize..6,
            limit in 0usize..30,
            before in proptest::collection::vec(op(), 0..40),
            after in proptest::collection::vec(op(), 0..10),
            storage in storage(),
        ) {
            let mut buf = Buffer::new(width, height).with_scrollback_limit(limit);
            let apply = |buf: &mut Buffer, ops: &[Op]| {
                for op in ops {
                    match op {
                        Op::Text(s) => print(buf, s),
                        Op::Cluster => print_cluster(buf),
                        Op::Block { scale, width } => print_block(buf, *scale, *width),
                        Op::NewLine => new_line(buf),
                        Op::Move { x, y } => buf.set_cursor_pos(Some(*x), Some(*y)),
                        Op::EraseToEnd => buf.erase_line_to_end(),
                        Op::Alternate => {
                            if buf.is_alternate_screen() {
                                buf.switch_to_primary();
                            } else {
                                buf.switch_to_alternate();
                            }
                        }
                    }
                }
            };
            apply(&mut buf, &before);
            // Output after the rows were stored leaves a mix of forms.
            store(&mut buf, storage);
            apply(&mut buf, &after);
            let corpus = buf.search_text_corpus();
            let expected = flattened(&mut buf);
            prop_assert_eq!(corpus, expected);
        }
    }
}
