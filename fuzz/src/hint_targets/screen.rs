//! A second, plain reading of a snapshot: its rows of cells, each with its
//! column, width, text and link.
//!
//! It uses the snapshot's flattened arrays and nothing of the code under test.

use std::collections::BTreeMap;
use std::sync::Arc;

use freminal_buffer::row::RowJoin;
use freminal_common::buffer_states::row_number::RowNumber;
use freminal_common::buffer_states::tchar::TChar;
use freminal_common::buffer_states::url::Url;
use freminal_terminal_emulator::snapshot::TerminalSnapshot;

/// One cell.
#[derive(Clone, Copy, Debug)]
pub struct Cell<'a> {
    pub column: usize,
    pub width: usize,
    pub text: &'a [u8],
    pub link: Option<&'a Arc<Url>>,
}

impl Cell<'_> {
    /// The column after it.
    #[must_use]
    pub const fn end(&self) -> usize {
        self.column + self.width
    }
}

/// One row of the window.
#[derive(Clone, Debug)]
pub struct Row<'a> {
    pub number: RowNumber,
    /// Whether it continues the line of the row above.
    pub join: RowJoin,
    /// The columns the row has, halved on a double-width row.
    pub wrap_column: usize,
    pub cells: Vec<Cell<'a>>,
}

impl Row<'_> {
    /// The column after its last cell.
    #[must_use]
    pub fn used(&self) -> usize {
        self.cells.last().map_or(0, Cell::end)
    }
}

/// The rows a snapshot holds, extra fold rows included.
#[derive(Clone, Debug)]
pub struct Screen<'a> {
    pub rows: Vec<Row<'a>>,
    /// Whether the line of the last row goes on below the window.
    pub below: RowJoin,
    numbers: BTreeMap<RowNumber, usize>,
}

impl<'a> Screen<'a> {
    #[must_use]
    pub fn read(snapshot: &'a TerminalSnapshot) -> Self {
        let count = snapshot.row_offsets.len();
        // The window ends `scroll_offset` rows above the newest row.
        let first = snapshot
            .total_rows
            .saturating_sub(snapshot.scroll_offset)
            .saturating_sub(count);
        let mut links: Vec<Option<&Arc<Url>>> = vec![None; snapshot.visible_chars.len()];
        for tag in snapshot.visible_tags.iter() {
            let end = tag.end.min(links.len());
            if let (Some(url), Some(span)) = (tag.url.as_ref(), links.get_mut(tag.start..end)) {
                span.fill(Some(url));
            }
        }
        let mut index = 0;
        let rows: Vec<Row<'a>> = snapshot
            .visible_chars
            .split(|cell| matches!(cell, TChar::NewLine))
            .take(count)
            .enumerate()
            .map(|(at, chars)| {
                let mut column = 0;
                let cells = chars
                    .iter()
                    .map(|text| {
                        let width = snapshot
                            .visible_widths
                            .get(index)
                            .map_or(1, |&width| usize::from(width).max(1));
                        let cell = Cell {
                            column,
                            width,
                            text: text.as_bytes_with(&snapshot.clusters),
                            link: links.get(index).copied().flatten(),
                        };
                        column += width;
                        index += 1;
                        cell
                    })
                    .collect();
                // The separator has an entry of its own.
                index += 1;
                let double = snapshot
                    .visible_line_widths
                    .get(at)
                    .is_some_and(|width| width.is_double_width());
                Row {
                    number: snapshot.row_number_at(first.saturating_add(at)),
                    join: snapshot
                        .row_joins
                        .get(at)
                        .copied()
                        .unwrap_or(RowJoin::NewLogicalLine),
                    wrap_column: if double {
                        snapshot.term_width / 2
                    } else {
                        snapshot.term_width
                    },
                    cells,
                }
            })
            .collect();
        let numbers = rows
            .iter()
            .enumerate()
            .map(|(at, row)| (row.number, at))
            .collect();
        Self {
            rows,
            below: snapshot.join_below_window,
            numbers,
        }
    }

    /// Where in the window the row numbered `number` is.
    #[must_use]
    pub fn row_of(&self, number: RowNumber) -> Option<usize> {
        self.numbers.get(&number).copied()
    }

    /// The rows, and the bytes of every cell, at least one for each: what a
    /// search of the window has to read.
    #[must_use]
    pub fn items(&self) -> u64 {
        let items: usize = self
            .rows
            .iter()
            .map(|row| 1 + row.cells.iter().map(|c| c.text.len().max(1)).sum::<usize>())
            .sum();
        u64::try_from(items).unwrap_or(u64::MAX)
    }
}
