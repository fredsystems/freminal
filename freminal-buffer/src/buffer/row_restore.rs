// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Copying visible rows out of a buffer and writing them back.
//!
//! A [`CapturedRows`] holds the cells of some rows of the live screen together
//! with the row metadata that decides how the rows join into logical lines
//! ([`RowOrigin`], [`RowJoin`], [`LineWidth`]). It carries no row numbers and
//! no cursor, so it stays meaningful when the buffer it came from is reset
//! and the rows are written back at the top of the cleared screen.
//!
//! The text of a cell may live outside the cell: a grapheme cluster longer
//! than a cell holds inline, and the text of a text sizing block, are named by
//! an id into the buffer's [`ClusterTable`]. A capture takes the text itself
//! and a restore interns it again, so the restored cells name valid entries
//! whatever happened to the table in between. Nothing else a cell holds
//! refers to a table: a hyperlink is an `Arc<Url>` and travels with the
//! cell's format tag.

use freminal_common::buffer_states::{
    cluster_table::ClusterTable, tchar::TChar, text_sizing::MulticellGeometry,
};

use crate::{
    cell::{Cell, CellRole},
    row::{LineWidth, RowJoin, RowOrigin, StoredWrap, WrapRecord},
};

use super::Buffer;

/// One cell of a captured row.
///
/// `cell` is the cell as it was, except that a cell whose character was a
/// `TChar::Cluster` holds a space in its place and `cluster_text` holds the
/// text that id named.
#[derive(Debug, Clone)]
struct CapturedCell {
    cell: Cell,
    cluster_text: Option<Box<str>>,
}

/// One captured row: its cells and how it relates to the logical line.
#[derive(Debug, Clone)]
struct CapturedRow {
    cells: Vec<CapturedCell>,
    origin: RowOrigin,
    join: RowJoin,
    line_width: LineWidth,
    /// What the row knew about where a write wrapped off it.
    wrap: StoredWrap,
    /// `wrap`, decoded.
    record: WrapRecord,
}

/// Rows of the live screen copied out of a [`Buffer`], owned and free of row
/// numbers. See [`Buffer::capture_visible_rows`] and
/// [`Buffer::restore_rows_at_top`].
#[derive(Debug, Clone)]
pub struct CapturedRows {
    rows: Vec<CapturedRow>,
    width: usize,
}

impl CapturedRows {
    /// Number of rows captured.
    #[must_use]
    pub const fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// The buffer width, in columns, at the time of the capture.
    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }
}

/// What [`Buffer::restore_rows_at_top`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreOutcome {
    /// The rows were written (clipped to the screen height).
    Restored,
    /// The buffer is not the width the rows were captured at. Nothing was
    /// written.
    WidthChanged,
}

/// Blank every cell of a text sizing block that `rows` does not hold every row
/// of, from the top to the last, keeping each blanked cell's format tag.
///
/// A block is stored whole or not at all, and a cut at the top or bottom of a
/// captured range would leave part of one. So would copying the part of a block
/// that is left on the screen after its top rows have gone, however much room
/// there is above it.
fn blank_cut_blocks(rows: &mut [Vec<Cell>]) {
    // Decided from the rows as copied, before any cell is blanked.
    let cut: Vec<(usize, usize)> = rows
        .iter()
        .enumerate()
        .flat_map(|(row, cells)| {
            let rows = &*rows;
            cells.iter().enumerate().filter_map(move |(col, cell)| {
                let geometry = cell.multicell()?;
                (!holds_whole_block(rows, row, col, geometry)).then_some((row, col))
            })
        })
        .collect();
    for (row, col) in cut {
        let cell = &mut rows[row][col];
        *cell = Cell::blank_with_tag(cell.tag().clone());
    }
}

/// Whether `rows` holds the whole height of the block the cell at `row`,
/// `col` belongs to: each row of the block, from its top to its last, is among
/// `rows` and holds at the block's left column the cell the block has there.
///
/// The shape is enough to know the block, and its text need not match. Every
/// row is looked at because any of them can be gone: history eviction and the
/// alternate screen take a block's top rows, and DECALN can overwrite its
/// lower rows and leave the top ones in the scrollback.
fn holds_whole_block(
    rows: &[Vec<Cell>],
    row: usize,
    col: usize,
    geometry: MulticellGeometry,
) -> bool {
    let (Some(top), Some(left)) = (
        row.checked_sub(usize::from(geometry.dy())),
        col.checked_sub(usize::from(geometry.dx())),
    ) else {
        return false;
    };
    (0..geometry.rows()).all(|offset| {
        let Some(expected) = u8::try_from(offset)
            .ok()
            .and_then(|dy| geometry.with_offset(0, dy))
        else {
            return false;
        };
        rows.get(top + offset)
            .and_then(|cells| cells.get(left))
            .and_then(Cell::multicell)
            == Some(expected)
    })
}

/// The cell for `captured`, with its text interned in `table`.
///
/// When `table` refuses the text, a cell of ordinary text gets U+FFFD, as any
/// write of a cluster the table refuses does. A cell of a text sizing block
/// has no such substitute (a block whose text cannot be kept is not drawn), so
/// it becomes a space that keeps the block's geometry.
fn rebuilt_cell(captured: &CapturedCell, table: &mut ClusterTable) -> Cell {
    let Some(text) = captured.cluster_text.as_deref() else {
        return captured.cell.clone();
    };
    let cell = &captured.cell;
    let value = if cell.multicell().is_some() {
        TChar::from_multicell_text(text, table).unwrap_or(TChar::Space)
    } else {
        TChar::from_cluster(text, table)
    };
    Cell::from_parts(value, cell.tag().clone(), cell.role(), cell.width_source())
}

/// Whether `cell` shows nothing: a space in a plain one-column cell whose
/// format is visually default. The format's `start` and `end` positions are
/// not part of what is drawn, so they do not count.
fn is_default_blank(cell: &Cell) -> bool {
    matches!(cell.tchar(), TChar::Space | TChar::Ascii(b' '))
        && cell.role() == CellRole::Narrow
        && cell.tag().is_visually_default()
}

impl Buffer {
    /// The lowest screen row at or below `first` that holds a cell other than
    /// a default blank (a space with the default format), or `None` when every
    /// row from `first` down is blank or not yet created.
    ///
    /// A blank that carries a colour or attribute counts as content, since it
    /// shows on screen.
    #[must_use]
    pub fn last_non_blank_screen_row(&self, first: usize) -> Option<usize> {
        (first..self.height).rev().find(|&screen_row| {
            self.screen_row_index(screen_row)
                .and_then(|index| self.rows.get(index))
                .is_some_and(|row| row.cells().iter().any(|cell| !is_default_blank(cell)))
        })
    }

    /// Copy screen rows `first..=last` of the active screen.
    ///
    /// Rows are numbered from the top of the screen, as by
    /// [`Buffer::screen_row_index`]. Returns `None` when the range is empty
    /// (`first > last`), or when a row of it is past the screen height or has
    /// not been created yet.
    ///
    /// A text sizing block is copied only when the range holds every one of
    /// its rows. The cells of any other, such as one the range cuts or what is
    /// left of one that has lost rows, are blanked in the copy.
    #[must_use]
    pub fn capture_visible_rows(&self, first: usize, last: usize) -> Option<CapturedRows> {
        if first > last || last >= self.height {
            return None;
        }
        let mut cell_rows = Vec::with_capacity(last - first + 1);
        let mut rows = Vec::with_capacity(last - first + 1);
        for screen_row in first..=last {
            let row = &self.rows[self.screen_row_index(screen_row)?];
            cell_rows.push(row.cells().to_vec());
            rows.push((
                row.origin,
                row.join,
                row.line_width,
                (row.stored_wrap(), row.wrap_record()),
            ));
        }
        blank_cut_blocks(&mut cell_rows);

        let rows = cell_rows
            .into_iter()
            .zip(rows)
            .map(
                |(cells, (origin, join, line_width, (wrap, record)))| CapturedRow {
                    cells: cells
                        .into_iter()
                        .map(|cell| self.captured_cell(cell))
                        .collect(),
                    origin,
                    join,
                    line_width,
                    wrap,
                    record,
                },
            )
            .collect();
        Some(CapturedRows {
            rows,
            width: self.width,
        })
    }

    /// Detach `cell`'s text from the cluster table.
    fn captured_cell(&self, cell: Cell) -> CapturedCell {
        if !matches!(cell.tchar(), TChar::Cluster(_)) {
            return CapturedCell {
                cell,
                cluster_text: None,
            };
        }
        let text = String::from_utf8_lossy(cell.tchar().as_bytes_with(&self.clusters))
            .into_owned()
            .into_boxed_str();
        let placeholder = Cell::from_parts(
            TChar::Space,
            cell.tag().clone(),
            cell.role(),
            cell.width_source(),
        );
        CapturedCell {
            cell: placeholder,
            cluster_text: Some(text),
        }
    }

    /// Write `rows` at screen rows `0..n` of the active screen, clipped to the
    /// screen height, replacing what those rows held.
    ///
    /// Each row gets its captured cells, origin, join and line width, and the
    /// column it wrapped at when the next row written continues it. A row
    /// that had nothing to attach to stays so, also when the row that continues
    /// it is one that was not written. Rows
    /// below the written ones are left as they were, and rows the screen has
    /// not grown yet are created. The written rows are marked dirty and their
    /// flatten cache entries dropped, as every other write does, so they are
    /// redrawn.
    ///
    /// Cluster text is interned again in this buffer's table. The cursor,
    /// images and placements are not touched. Returns
    /// [`RestoreOutcome::WidthChanged`], writing nothing, when the buffer is
    /// not the width the rows were captured at.
    pub fn restore_rows_at_top(&mut self, rows: &CapturedRows) -> RestoreOutcome {
        if rows.width != self.width {
            return RestoreOutcome::WidthChanged;
        }
        let count = rows.rows.len().min(self.height);
        let mut cell_rows: Vec<Vec<Cell>> = rows.rows[..count]
            .iter()
            .map(|row| {
                row.cells
                    .iter()
                    .map(|captured| rebuilt_cell(captured, &mut self.clusters))
                    .collect()
            })
            .collect();
        blank_cut_blocks(&mut cell_rows);

        // A block already on the screen that reaches into the rows about to be
        // replaced would be left torn: its other rows would keep cells whose
        // origin is gone. Erase such blocks whole, as a clear of those rows
        // does. Blocks wholly inside the replaced rows go with the rewrite
        // itself, and blocks wholly below are not touched.
        let visible_start = self.visible_window_start(0);
        self.erase_blocks_in_screen_rows(visible_start..visible_start + count);

        for (screen_row, (cells, captured)) in cell_rows.into_iter().zip(&rows.rows).enumerate() {
            let index = self.buffer_row_for_screen_row(screen_row);
            let row = &mut self.rows[index];
            row.clear();
            // Nothing sits above the first restored row for it to continue.
            if screen_row == 0 {
                row.origin = RowOrigin::HardBreak;
                row.join = RowJoin::NewLogicalLine;
            } else {
                row.origin = captured.origin;
                row.join = captured.join;
            }
            row.line_width = captured.line_width;
            for cell in cells {
                row.cells_mut_push(cell);
            }
            match captured.record {
                // The column is a statement about the row below, so it goes
                // back only with a continuation restored under this row.
                WrapRecord::Column(_) | WrapRecord::Unused(_)
                    if rows.rows[..count]
                        .get(screen_row + 1)
                        .is_some_and(|below| below.join == RowJoin::ContinueLogicalLine) =>
                {
                    row.set_stored_wrap(captured.wrap);
                }
                // Forgetting this one would let a row below attach to
                // whatever now stands at the margin.
                WrapRecord::NoCell => row.set_stored_wrap(captured.wrap),
                WrapRecord::Column(_) | WrapRecord::Unused(_) | WrapRecord::Unrecorded => {}
            }
            row.mark_dirty();
            self.rows.invalidate(index);
        }
        self.debug_assert_invariants();
        RestoreOutcome::Restored
    }
}
