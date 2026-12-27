// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The oracles: the rules the buffer is held to, checked after operations.
//!
//! Two kinds run. The **structure** oracles read the rows after every
//! operation: the cursor, the row block marks, that every text sizing block
//! is whole, and that every wide glyph is whole (a filler directly after every
//! head and a head directly before every filler, with no exemption).
//!
//! A block whose top row the scrollback limit has dropped is partial and stays
//! so, however its rows move afterwards. That is seen directly while the rows
//! left of it can be read. When they are packed at the time, it is known from
//! the number of the block's top row, remembered from when the row could be
//! read.
//!
//! Each screen's memory of partial blocks follows that screen's rows, not the
//! operation that changed them or which screen is showing: once every row that
//! held a block at the last check of a screen has left its numbering (a reflow,
//! which the parked primary also gets, a full reset, a cleared alternate
//! screen), the memory is forgotten.
//!
//! What the block rules cannot judge:
//!
//! - a block cell in a packed row, and a cell whose top-left cell is in one,
//!   until the history is unpacked and judged at the end of the input;
//! - a block with the size, sizing, text and column of a partial one that is
//!   still remembered on that screen;
//! - while any row of a screen is packed, such a block even after the partial
//!   one is gone;
//! - a block whose top row left the buffer while a row it should still cover
//!   was packed: it is taken to be partial without being looked at.
//!
//! The check at the end of an input keeps what it remembers. A remembered
//! block excuses only a cell of a block that is not whole, and such a cell
//! cannot be told from what is left of the remembered one, so neither running
//! the check twice nor dropping blocks with nothing left would judge more.
//!
//! The **snapshot** oracles run the flatten the way a frame does and read what
//! it produced: the extracted spans, the row epochs, and that the incremental
//! flatten agrees with a full merge.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::{refused_block::RefusedBlockChange, row_holders::BlockBoundary};
use freminal_buffer::{
    buffer::{Buffer, MappedCell, ReflowRemap},
    cell::Cell,
    row::{LineWidth, Row, RowBlocks},
};
use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cluster_table::ClusterTable,
    format_tag::FormatTag,
    multicell_span::MulticellSpan,
    row_number::RowNumber,
    tchar::TChar,
    text_sizing::{ExplicitWidth, MulticellGeometry, TextSizing},
};

/// Which of the flatten's vectors differed from the full merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlattenVector {
    /// The characters.
    Chars,
    /// The format tags.
    Tags,
    /// The row offsets.
    RowOffsets,
    /// The URL tag indices.
    UrlTagIndices,
    /// The column widths.
    Widths,
}

/// What an oracle found wrong. Rows are indices into `Buffer::rows`, except
/// where a variant says it is a window row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OracleFailure {
    /// The cursor is below the last row.
    CursorBelowRows { y: usize, rows: usize },
    /// The cursor is past the last column: a pending wrap keeps it on the last
    /// column, so nothing leaves it beyond.
    CursorPastWidth { x: usize, width: usize },
    /// A row's block mark is lower than its cells need.
    RowMarkBelowCells {
        row: usize,
        mark: RowBlocks,
        needed: RowBlocks,
    },
    /// A wide glyph's filler cell is not right after a head.
    OrphanFiller { row: usize, col: usize },
    /// A wide glyph's head has no filler directly after it.
    HeadWithoutFiller { row: usize, col: usize },
    /// A block cell's column offset reaches left of the row.
    OffsetLeftOfRow { row: usize, col: usize },
    /// A non-origin block cell has no origin cell that agrees with it.
    OrphanCell { row: usize, col: usize },
    /// A block reaches past the right edge of its row.
    BlockPastRightEdge {
        row: usize,
        col: usize,
        right_edge: usize,
        width: usize,
    },
    /// A block reaches below the last retained row.
    BlockPastBottom { row: usize, rows: usize },
    /// A cell the block covers does not exist.
    BlockCellMissing { row: usize, col: usize },
    /// A cell the block covers is not that block's cell at that offset.
    BlockCellDiffers { row: usize, col: usize },
    /// A row of the block holds different text from the block's top row.
    BlockTextDiffers { row: usize, col: usize },
    /// A block's text names a cluster the table does not hold.
    ClusterUnresolved { row: usize, col: usize },
    /// The snapshot's block spans differ from the ones the rows' cells make.
    SpansDiffer {
        expected: usize,
        actual: usize,
        first_difference: Option<usize>,
    },
    /// The snapshot has a different number of row epochs than visible rows.
    EpochCountDiffers { visible_rows: usize, epochs: usize },
    /// A window row renders differently from the last snapshot but kept its
    /// epoch, which would leave stale pixels on screen.
    EpochUnderReported { window_row: usize },
    /// The incremental flatten and the full merge disagree.
    FlattenDiffers(FlattenVector),
    /// Compaction changed what a row holds.
    CompactionChangedRow { row: usize },
    /// A cell holds a cluster id that now names other text than it did when
    /// it was first seen: a freed slot's id was handed out again while a
    /// holder could still name it.
    ClusterIdReissued { raw: u32 },
    /// A cell holds a cluster id that names no text: the entry was freed
    /// while the cell still held it.
    ClusterIdDangling { raw: u32 },
    /// A sweep of the cluster table changed the text of a cell: the text of a
    /// screen read just before the sweep differs from the text read just
    /// after it, first at this character of the flattened screen.
    ReclaimChangedText {
        screen: BufferType,
        first_difference: usize,
    },
    /// The replay of the operations so far does not match the buffer the run
    /// has, so the reclaim oracle cannot be trusted. A fault in the harness
    /// or a non-deterministic buffer operation, not a finding about the
    /// cluster table.
    ReplayDiverged,
    /// An erase blanked the last column of a wrapping row and the row below
    /// still continues it.
    WrapOutlivedBlankedColumn { row_number: u64, column: usize },
    /// ECH, DCH, EL 0 or EL 2 left the cursor row wrapping.
    CursorRowStillWraps { row_number: u64 },
    /// A full clear left the first screen row continuing the scrollback.
    FullClearLeftContinuation { row_number: u64 },
    /// A text write that caused no scroll, or an EL 1 short of the last
    /// column, ended a wrap.
    WrapEndedWrongly { row_number: u64 },
    /// The visible window is not the last `height` retained rows (all of them
    /// while the store holds fewer than that).
    VisibleWindowWrongSize { visible: usize, expected: usize },
    /// Two neighbouring retained rows do not have consecutive logical numbers.
    RowNumbersNotConsecutive { index: usize },
    /// A retained row's number does not map back to its index.
    RowIndexRoundTrip { index: usize },
    /// The next row number is not the first number plus the retained rows.
    NextRowNumberWrong,
    /// A row that an operation moved without editing holds other content at
    /// the number the remap sends it to (or has no row there).
    MovedRowContentChanged { old_number: u64 },
    /// A scrollback row an operation leaves alone changed, or went missing
    /// without having been evicted.
    ScrollbackRowChanged { old_number: u64 },
    /// The prompt marks after an operation are not the old marks translated
    /// by the remap the operation recorded, or a surviving mark's row holds
    /// other content than its old row did.
    PromptMarksDiffer,
    /// A command block the translation keeps is gone from the buffer.
    CommandBlockDropped,
    /// A row a command block names, which the translation keeps, does not
    /// hold what the row it named before held (or the block lost the row).
    CommandBlockBoundaryMoved { boundary: BlockBoundary },
    /// A command block whose prompt row the translation removes is still there.
    CommandBlockSurvivedLoss,
    /// A placement that still covers a row the translation keeps is gone,
    /// after a splice that leaves placements on their text.
    PlacementDropped,
    /// A placement that keeps a row on the screen (it straddles the scroll
    /// region's edge, lies below it, or is inside it with rows left after the
    /// clip) is gone after a splice that follows the screen.
    PlacementDroppedWhileVisible,
    /// A placement that straddles the scroll region's edge or lies below it
    /// is not on the screen rows it was on before a splice that follows the
    /// screen.
    PlacementLeftScreenRows,
    /// A placement wholly inside the scroll region does not show exactly the
    /// rows left after the rows leaving through the region's edge are cut
    /// away, or is there when no row is left.
    PlacementClipWrong,
    /// A placement's first row does not hold what its first row held before.
    PlacementRowMoved,
    /// A placement's column changed across a translation that renumbers rows
    /// and leaves columns alone.
    PlacementColumnChanged,
    /// An attribute change made a different number of rows than the extent
    /// names: a stream makes none, a rectangle only the screen rows down to its
    /// bottom that did not exist.
    AttributeChangeRowCount,
    /// An attribute change left a row storing a different number of cells than
    /// the extent gives it: a rectangle pads each row of its band to its right
    /// column, and nothing else stores or drops a cell.
    AttributeChangeStoredExtent {
        row: usize,
        stored: usize,
        expected: usize,
    },
    /// An attribute change altered the text, role, width or block geometry of
    /// a cell, a line width, or stored something other than a default blank.
    AttributeChangeText { row: usize },
    /// An attribute change changed the tag of a cell outside its extent.
    AttributeChangeOutsideExtent { row: usize, column: usize },
    /// An attribute change altered a wide glyph's continuation although its
    /// head's column lay outside the extent.
    AttributeChangeSplitGlyph { row: usize, column: usize },
    /// An attribute change left a cell whose deciding column lay in the extent
    /// without the tag the choice gives it.
    AttributeChangeNotApplied { row: usize, column: usize },
    /// The scrollback extent disagrees with the retained rows: it must start
    /// at the first row's number and end at the first visible row's number,
    /// and the alternate screen has none.
    ScrollbackExtentWrong,
    /// A tall block that drew nothing changed the screen it was refused on:
    /// a refusal must come before any wrap, scroll or cursor motion.
    RefusedBlockChangedScreen { what: RefusedBlockChange },
    /// A line move tore a block whose top-left cell was in the scrollback and
    /// left some of its lower rows behind: the block is gone from its top row
    /// but a lower-row cell of it is still stored.
    TornBlockRemnant { old_origin_number: u64 },
    /// A block whose top-left cell was in the scrollback and whole before a
    /// line move still has that cell afterwards, but is no longer whole.
    TrackedBlockNotWhole { old_origin_number: u64 },
}

/// Why a block is not held to being whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Exemption {
    /// The block's top rows have left the retained rows: scrollback eviction
    /// drops the oldest rows, and the alternate screen drops top rows when it
    /// shrinks, so the rows that remain are the lower part of the block.
    TopRowsEvicted,
    /// A block of the same size and text was found with its top rows evicted
    /// earlier. Rows have no identity the oracle can read, and what is left of
    /// such a block moves with the rows (a scroll down carries the lower rows
    /// of a block whose top is gone away from the top of the buffer), so the
    /// block is followed by what it is.
    AlreadyPartial,
}

/// Whether a check was over rows some of which are packed into compressed
/// blocks and so were not read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PackedRows {
    /// At least one retained row is packed.
    Present,
    /// Every retained row was read.
    Absent,
}

/// Whether a block is held to being whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// Every cell of the block must exist.
    Whole,
    /// The block is not checked, for the stated reason.
    Exempt(Exemption),
}

/// What a block is, for following a partial one as its rows move: its size
/// and sizing (the geometry of its top-left cell), its text, and the column of
/// its left edge.
///
/// Rows have no identity the oracle can read, so a remnant is followed by what
/// it is. Scrolling moves rows vertically and never changes a column, so the
/// column tells a remnant from a fresh block of the same size and text
/// somewhere else. An exemption ends when no remnant with its signature is
/// left; two blocks that agree in all four while a remnant exists stay
/// indistinguishable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct BlockSignature {
    pub(super) geometry_bits: u32,
    pub(super) text: TChar,
    pub(super) column: usize,
}

impl BlockSignature {
    /// The signature of the block that the cell at `col` of a row holding
    /// `cells` belongs to, `None` when the cell is not a block's, reaches left
    /// of the row, or its row holds no cell at the block's left edge.
    pub(super) fn of_cell(cells: &[Cell], col: usize) -> Option<Self> {
        let geometry = cells.get(col)?.multicell()?;
        let column = col.checked_sub(usize::from(geometry.dx()))?;
        Some(Self {
            geometry_bits: geometry
                .with_offset(0, 0)
                .map_or(0, MulticellGeometry::to_bits),
            text: *cells.get(column)?.tchar(),
            column,
        })
    }
}

/// What a retained row holds, as far as a whole-row move must preserve: its
/// cells and its line width. `None` for an evicted row, which has no content.
type RowContent = Option<(Vec<Cell>, LineWidth)>;

/// Every retained row with its logical number and content, taken before an
/// operation that moves rows without rewriting them.
pub struct NumberedRows {
    /// Index of the first screen row among the retained rows.
    screen_start: usize,
    rows: Vec<NumberedRow>,
    /// The prompt marks of the active screen.
    marks: Vec<RowNumber>,
}

/// A retained row as captured: its logical number, content and block mark.
type NumberedRow = (RowNumber, RowContent, RowBlocks);

impl NumberedRows {
    /// The number of the oldest row that was retained when the rows were
    /// captured, `None` when none was.
    pub(super) fn first_number(&self) -> Option<RowNumber> {
        self.rows.first().map(|row| row.0)
    }

    /// How many rows were retained when the rows were captured.
    pub(super) const fn retained_rows(&self) -> usize {
        self.rows.len()
    }

    /// How many retained rows were scrollback when the rows were captured.
    #[must_use]
    pub const fn scrollback_rows(&self) -> usize {
        self.screen_start
    }

    /// The row numbered `number` and its index, `None` when it was not
    /// captured.
    pub(super) fn row_numbered(&self, number: RowNumber) -> Option<(usize, &NumberedRow)> {
        let first = self.rows.first()?.0;
        let index = number.rows_after(first)?;
        self.rows.get(index).map(|row| (index, row))
    }
}

/// The prompt marks in the namespace of the active screen.
fn active_marks(buffer: &Buffer) -> Vec<RowNumber> {
    buffer
        .prompt_rows()
        .iter()
        .copied()
        .filter(|mark| mark.is_alternate() == buffer.is_alternate_screen())
        .collect()
}

pub(super) fn content_of(row: &Row) -> RowContent {
    (!row.is_evicted()).then(|| (row.cells().to_vec(), row.line_width))
}

/// What a window row held at the last snapshot.
struct RowRender {
    line_width: LineWidth,
    cells: Vec<Cell>,
}

/// The visible window as the last snapshot saw it.
struct WindowRender {
    rows: Vec<RowRender>,
    epochs: Arc<[u64]>,
}

/// The rows of the block whose top-left cell is at (`row`, `col`): each holds
/// the block's cells with its own offsets and the block's text.
pub(super) fn check_block_rows(
    (row, col): (usize, usize),
    geometry: MulticellGeometry,
    text: Option<TChar>,
    rows: &[Row],
) -> Result<(), OracleFailure> {
    for block_row in 0..geometry.rows() {
        let at = row + block_row;
        // A packed row cannot be read without decompressing it.
        if rows[at].is_evicted() {
            continue;
        }
        let cells = rows[at].cells();
        for block_col in 0..geometry.columns() {
            let (Ok(offset_x), Ok(offset_y)) = (u8::try_from(block_col), u8::try_from(block_row))
            else {
                continue;
            };
            let Some(cell) = cells.get(col + block_col) else {
                return Err(OracleFailure::BlockCellMissing {
                    row: at,
                    col: col + block_col,
                });
            };
            if cell.multicell() != geometry.with_offset(offset_x, offset_y) {
                return Err(OracleFailure::BlockCellDiffers {
                    row: at,
                    col: col + block_col,
                });
            }
        }
        if cells.get(col).map(|cell| *cell.tchar()) != text {
            return Err(OracleFailure::BlockTextDiffers { row: at, col });
        }
    }
    Ok(())
}

/// A block more than one row tall whose top row has been read, by where that
/// row is.
#[derive(Debug, Clone, Copy)]
struct TopRow {
    number: RowNumber,
    block_rows: usize,
    signature: BlockSignature,
}

/// Whether a row of the block of `top`, whose top row is below `first`, is
/// still where its number puts it, or is packed and cannot be looked at.
fn remnant_remains(rows: &[Row], first: RowNumber, top: &TopRow) -> bool {
    let Some(gone) = first.rows_after(top.number) else {
        return false;
    };
    (gone..top.block_rows).any(|dy| {
        rows.get(dy - gone).is_some_and(|row| {
            row.is_evicted() || {
                let column = top.signature.column;
                BlockSignature::of_cell(row.cells(), column) == Some(top.signature)
                    && row
                        .cells()
                        .get(column)
                        .and_then(Cell::multicell)
                        .is_some_and(|cell| usize::from(cell.dy()) == dy)
            }
        })
    })
}

/// The oracles' memory between operations.
#[derive(Default)]
pub struct Oracles {
    /// Every tall block seen in a state the buffer is documented to leave partial
    /// ([`Exemption`]), by what it is.
    /// Each screen keeps its own, since the rows of the one not showing are
    /// not scanned and their remnants are still there.
    partial: HashMap<BufferType, HashSet<BlockSignature>>,
    /// The screen the check in progress is over.
    screen: BufferType,
    /// The partial blocks the check in progress has met; they replace
    /// `partial` when it ends, so an exemption lasts only as long as a
    /// remnant it excuses is still there.
    observed: HashSet<BlockSignature>,
    /// The top rows of each screen's tall blocks, as last read. One whose row
    /// has been packed since is kept, so that the scrollback limit dropping it
    /// is noticed while the rows below it cannot be read either.
    tops: HashMap<BufferType, Vec<TopRow>>,
    /// The top-left cells the check in progress has read, by row index.
    seen_tops: Vec<(usize, usize, BlockSignature)>,
    /// One past the newest row of each screen that held a block, or was packed
    /// and so may have, at its last check.
    held_end: HashMap<BufferType, RowNumber>,
    /// The window at the last snapshot, for the epoch rule.
    previous: Option<WindowRender>,
}

/// Whether two cells render the same: role and text, and every format
/// attribute a renderer draws. The tag's own position in a flat vector and a
/// cell's width source are not drawn.
fn cells_render_alike(a: &Cell, b: &Cell) -> bool {
    a.role() == b.role() && a.tchar() == b.tchar() && tags_alike(a.tag(), b.tag())
}

fn tags_alike(a: &FormatTag, b: &FormatTag) -> bool {
    a.colors == b.colors && a.attributes == b.attributes && a.url == b.url
}

/// The cells of `row` the flatten draws: all but the fillers.
fn drawn_cells(row: &RowRender) -> Vec<&Cell> {
    row.cells
        .iter()
        .filter(|cell| !cell.is_continuation())
        .collect()
}

/// Whether two rows of stored cells render the same.
///
/// The flatten a frame draws from leaves out every filler cell that follows a
/// wide glyph's head, so what is compared is the cells left once those are
/// gone, a missing cell at the end standing for a blank: trailing blanks are
/// trimmed from storage, and a row that lost its filler draws the same.
fn rows_render_alike(a: &RowRender, b: &RowRender) -> bool {
    if a.line_width != b.line_width {
        return false;
    }
    let blank = Cell::blank_with_tag(FormatTag::default());
    let (left, right) = (drawn_cells(a), drawn_cells(b));
    let len = left.len().max(right.len());
    (0..len).all(|col| {
        cells_render_alike(
            left.get(col).copied().unwrap_or(&blank),
            right.get(col).copied().unwrap_or(&blank),
        )
    })
}

fn render_of(row: &Row) -> RowRender {
    RowRender {
        line_width: row.line_width,
        cells: row.cells().to_vec(),
    }
}

impl Oracles {
    /// A fresh set of oracles, with no history.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The structure oracles, after one operation.
    ///
    /// # Errors
    /// Returns the first rule the buffer breaks.
    pub fn check_structure(&mut self, buffer: &Buffer) -> Result<(), OracleFailure> {
        let rows = buffer.rows();
        let width = buffer.terminal_width();
        let cursor = buffer.cursor().pos;
        if cursor.y >= rows.len() {
            return Err(OracleFailure::CursorBelowRows {
                y: cursor.y,
                rows: rows.len(),
            });
        }
        if width > 0 && cursor.x >= width {
            return Err(OracleFailure::CursorPastWidth { x: cursor.x, width });
        }
        check_row_numbering(buffer)?;
        self.screen = buffer.kind();
        self.check_numbered_rows(rows, buffer.clusters(), buffer.row_number_at(0))
    }

    /// [`Self::check_rows`] over rows numbered from `first`, following the top
    /// rows of the blocks from one check to the next.
    fn check_numbered_rows(
        &mut self,
        rows: &[Row],
        clusters: &ClusterTable,
        first: RowNumber,
    ) -> Result<(), OracleFailure> {
        self.forget_replaced_rows(first);
        self.excuse_evicted_tops(rows, first);
        self.check_rows(rows, clusters)?;
        self.remember_tops(rows, first);
        self.remember_held_end(rows, first);
        Ok(())
    }

    /// Forget this screen's partial blocks once none of the rows that held
    /// one is retained. A reflow and a fresh store number their rows past all
    /// earlier ones, and leave no block partial: whatever is found partial
    /// afterwards must be so on its own.
    fn forget_replaced_rows(&mut self, first: RowNumber) {
        if self
            .held_end
            .get(&self.screen)
            .is_some_and(|end| first >= *end)
        {
            self.partial.remove(&self.screen);
            self.tops.remove(&self.screen);
        }
    }

    /// Record how far down this screen's rows a block may be.
    fn remember_held_end(&mut self, rows: &[Row], first: RowNumber) {
        let last = rows
            .iter()
            .rposition(|row| row.is_evicted() || row.blocks() != RowBlocks::Absent);
        self.held_end.remove(&self.screen);
        if let Some(index) = last {
            self.held_end
                .insert(self.screen, first.saturating_add(index + 1));
        }
    }

    /// Record as partial every block whose top row was numbered below `first`,
    /// the oldest row now retained, while rows of the block still are there.
    /// An operation can erase a block and drop its top row at once, so the
    /// rows are looked at: one must still hold its part of the block, or be
    /// packed.
    ///
    /// Only a top row that has left the buffer is excused. A block torn while
    /// its top row is retained, packed or not, is still reported.
    fn excuse_evicted_tops(&mut self, rows: &[Row], first: RowNumber) {
        let Some(tops) = self.tops.get_mut(&self.screen) else {
            return;
        };
        let partial = self.partial.entry(self.screen).or_default();
        tops.retain(|top| {
            if top.number >= first {
                return true;
            }
            if remnant_remains(rows, first, top) {
                partial.insert(top.signature);
            }
            false
        });
    }

    /// Replace the remembered top rows with the ones this check read, keeping
    /// those whose row is packed and so could not be read.
    fn remember_tops(&mut self, rows: &[Row], first: RowNumber) {
        let tops = self.tops.entry(self.screen).or_default();
        tops.retain(|top| {
            top.number
                .rows_after(first)
                .and_then(|index| rows.get(index))
                .is_some_and(Row::is_evicted)
        });
        tops.extend(
            self.seen_tops
                .drain(..)
                .map(|(index, block_rows, signature)| TopRow {
                    number: first.saturating_add(index),
                    block_rows,
                    signature,
                }),
        );
    }

    /// The block and row mark rules over `rows`.
    ///
    /// # Errors
    /// Returns the first rule the rows break.
    pub fn check_rows(
        &mut self,
        rows: &[Row],
        clusters: &ClusterTable,
    ) -> Result<(), OracleFailure> {
        self.observed.clear();
        self.seen_tops.clear();
        for (index, row) in rows.iter().enumerate() {
            if row.is_evicted() {
                continue;
            }
            let cells = row.cells();
            let needed = RowBlocks::of_cells(cells);
            if row.blocks() < needed {
                return Err(OracleFailure::RowMarkBelowCells {
                    row: index,
                    mark: row.blocks(),
                    needed,
                });
            }
            check_wide_glyphs(index, row)?;
            for (col, cell) in cells.iter().enumerate() {
                if let Some(geometry) = cell.multicell() {
                    self.check_block_cell(rows, clusters, (index, col), geometry)?;
                }
            }
        }
        let packed = if rows.iter().any(Row::is_evicted) {
            PackedRows::Present
        } else {
            PackedRows::Absent
        };
        self.remember_partials(packed);
        Ok(())
    }

    /// Replace the memory of partial blocks with the ones this check met.
    ///
    /// With no packed row, every check scans every row a remnant can be on, so
    /// a signature not met has no remnant left, and a fresh block like it is
    /// held to being whole again.
    ///
    /// A packed row cannot be read without decompressing it, so a block whose
    /// top row is packed is invisible to the scan. An edit can tear such a
    /// block (its lower rows, on the screen, are erased while the top row sits
    /// in history), and an unscroll can later restore the top row on its own.
    /// While any row is packed, the signatures remembered from earlier checks
    /// are therefore kept alongside the ones just met: this adds no signature
    /// to them, and the memory is dropped again as soon as no row is packed,
    /// when the scan is authoritative once more.
    fn remember_partials(&mut self, packed: PackedRows) {
        let mut kept = std::mem::take(&mut self.observed);
        if packed == PackedRows::Present
            && let Some(earlier) = self.partial.get(&self.screen)
        {
            kept.extend(earlier.iter().copied());
        }
        self.partial.insert(self.screen, kept);
    }

    /// Whether the block `signature` of which a cell at index `row` is the
    /// `dy`th row, and which is `block_rows` tall, is held to being whole.
    fn standing(
        &mut self,
        row: usize,
        dy: usize,
        block_rows: usize,
        signature: BlockSignature,
    ) -> Standing {
        let exemption = match row.checked_sub(dy) {
            None => Some(Exemption::TopRowsEvicted),
            Some(_)
                if self
                    .partial
                    .get(&self.screen)
                    .is_some_and(|set| set.contains(&signature)) =>
            {
                Some(Exemption::AlreadyPartial)
            }
            Some(_) => None,
        };
        match exemption {
            Some(reason) => {
                if block_rows > 1 {
                    self.observed.insert(signature);
                }
                Standing::Exempt(reason)
            }
            None => Standing::Whole,
        }
    }

    /// The rules for one block cell at `row`, `col`.
    ///
    /// The top-left cell checks the whole block (every cell exists, with the
    /// block's fields and its own offset, inside the row width, and the same
    /// text on every row); every other cell checks that its own top-left cell
    /// agrees. Together they say that every block cell belongs to a block
    /// whose cells all exist.
    fn check_block_cell(
        &mut self,
        rows: &[Row],
        clusters: &ClusterTable,
        (row, col): (usize, usize),
        geometry: MulticellGeometry,
    ) -> Result<(), OracleFailure> {
        let (dx, dy) = (usize::from(geometry.dx()), usize::from(geometry.dy()));
        let Some(origin_col) = col.checked_sub(dx) else {
            return Err(OracleFailure::OffsetLeftOfRow { row, col });
        };
        // Every row of a block holds the block's text at its left edge.
        let Some(text) = rows[row].cells().get(origin_col).map(|cell| *cell.tchar()) else {
            return Err(OracleFailure::BlockCellMissing {
                row,
                col: origin_col,
            });
        };
        let signature = BlockSignature {
            geometry_bits: geometry
                .with_offset(0, 0)
                .map_or(0, MulticellGeometry::to_bits),
            text,
            column: origin_col,
        };
        if dx == 0 && dy == 0 && geometry.rows() > 1 {
            self.seen_tops.push((row, geometry.rows(), signature));
        }
        if let Standing::Exempt(_) = self.standing(row, dy, geometry.rows(), signature) {
            return Ok(());
        }
        let origin_row = row - dy;
        let Some(origin_cells) = rows
            .get(origin_row)
            .filter(|row| !row.is_evicted())
            .map(Row::cells)
        else {
            return Ok(());
        };

        if dx != 0 || dy != 0 {
            let agrees = origin_cells
                .get(origin_col)
                .and_then(Cell::multicell)
                .is_some_and(|origin| Some(origin) == geometry.with_offset(0, 0));
            return if agrees {
                Ok(())
            } else {
                Err(OracleFailure::OrphanCell { row, col })
            };
        }

        let width = rows[row].max_width();
        let right_edge = col + geometry.columns();
        if right_edge > width {
            return Err(OracleFailure::BlockPastRightEdge {
                row,
                col,
                right_edge,
                width,
            });
        }
        if row + geometry.rows() > rows.len() {
            return Err(OracleFailure::BlockPastBottom {
                row,
                rows: rows.len(),
            });
        }
        let text = Some(text);
        check_block_rows((row, col), geometry, text, rows)?;
        if let Some(TChar::Cluster(id)) = text
            && clusters.get(id).is_none()
        {
            return Err(OracleFailure::ClusterUnresolved { row, col });
        }
        Ok(())
    }

    /// Everything the retained rows hold, for [`Self::check_rows_unchanged`].
    #[must_use]
    pub fn capture_rows(buffer: &Buffer) -> Vec<(Vec<Cell>, LineWidth)> {
        buffer
            .rows()
            .iter()
            .filter(|row| !row.is_evicted())
            .map(|row| (row.cells().to_vec(), row.line_width))
            .collect()
    }

    /// Record every retained row under its logical number, before an operation
    /// that moves rows.
    #[must_use]
    pub fn capture_numbered(buffer: &Buffer) -> NumberedRows {
        let rows = buffer.rows();
        NumberedRows {
            screen_start: rows.len().saturating_sub(buffer.terminal_height()),
            rows: rows
                .iter()
                .enumerate()
                .map(|(index, row)| (buffer.row_number_at(index), content_of(row), row.blocks()))
                .collect(),
            marks: active_marks(buffer),
        }
    }

    /// The differential oracle for row numbering: after an operation that
    /// moves rows (scrolling, line insertion and deletion, unscroll, line
    /// feeds and reverse index) the rows must be where the translation the
    /// buffer recorded says they are, holding what they held.
    ///
    /// `before` was captured after the pending translation was drained, and
    /// `remap` is what the operation recorded, `None` when it recorded none.
    ///
    /// With a translation, every row that has one maps to a row holding the
    /// same content; a row the translation has no start for is exempt, since
    /// the operation took it out (a line pushed off the bottom of the region
    /// by an unscroll), and so is a row of a tall block, which the splice
    /// erases whole when it cuts it. No other row is exempt as "edited",
    /// because a splice moves rows by renumbering and leaves every old row's
    /// content alone; the rows it adds are new and have no old number.
    ///
    /// Without one, rows are renumbered by nothing, so a scrollback row (the
    /// operation edits only the screen, by rotating rows in place, which
    /// changes what a screen row's number holds) must still hold its content
    /// at its number unless eviction took it.
    ///
    /// # Errors
    /// Returns the first old row whose content did not follow.
    pub fn check_moved_rows(
        before: &NumberedRows,
        remap: Option<&ReflowRemap>,
        buffer: &Buffer,
    ) -> Result<(), OracleFailure> {
        let rows = buffer.rows();
        let first = buffer.row_number_at(0);
        for (index, (number, content, blocks)) in before.rows.iter().enumerate() {
            let Some(content) = content else { continue };
            // A splice erases every tall block it cuts or removes rows of,
            // all the block's rows included, and those are edited rows: a row
            // that held part of a tall block is not expected to keep its
            // content.
            if *blocks == RowBlocks::Tall {
                continue;
            }
            let in_scrollback = index < before.screen_start;
            let target = match remap {
                // A row the translation has no start for was taken out (a line
                // an unscroll pushes off the bottom of the region, or one a
                // scroll removes), so no row holds it any more.
                Some(remap) if remap.map_start(*number).is_none() => continue,
                Some(remap) => match remap.follow_cell(*number, 0) {
                    MappedCell::At(new, _) => Some(new),
                    MappedCell::Gone => continue,
                },
                None if in_scrollback => Some(*number),
                None => continue,
            };
            let found = target
                .and_then(|new| buffer.row_index_of(new))
                .and_then(|at| content_of(&rows[at]));
            if found.as_ref() == Some(content) {
                continue;
            }
            // A row at the top of the store may have been evicted by the
            // scrollback limit, which renumbers nothing.
            if target.is_some_and(|new| new < first) {
                continue;
            }
            return Err(if remap.is_some() {
                OracleFailure::MovedRowContentChanged {
                    old_number: number.get(),
                }
            } else {
                OracleFailure::ScrollbackRowChanged {
                    old_number: number.get(),
                }
            });
        }
        Self::check_moved_marks(before, remap, buffer, first)
    }

    /// The prompt marks follow the same translation as the rows: the marks
    /// after the operation are exactly the old ones the translation keeps (at
    /// their translated numbers, those below the new first row having been
    /// evicted), and each sits on a row holding what its old row held, where
    /// rows are expected to keep their content.
    fn check_moved_marks(
        before: &NumberedRows,
        remap: Option<&ReflowRemap>,
        buffer: &Buffer,
        first: RowNumber,
    ) -> Result<(), OracleFailure> {
        let rows = buffer.rows();
        let mut expected = Vec::new();
        for old in &before.marks {
            let new = match remap {
                Some(remap) => match remap.map_start(*old) {
                    Some(new) => new,
                    None => continue,
                },
                None => *old,
            };
            if new < first {
                continue;
            }
            expected.push(new);
            let Some((index, (_, Some(content), blocks))) = before.row_numbered(*old) else {
                continue;
            };
            let in_scrollback = index < before.screen_start;
            if *blocks == RowBlocks::Tall || (remap.is_none() && !in_scrollback) {
                continue;
            }
            let found = buffer
                .row_index_of(new)
                .and_then(|at| content_of(&rows[at]));
            if found.as_ref() != Some(content) {
                return Err(OracleFailure::PromptMarksDiffer);
            }
        }
        // A mark below the first row is stale: the buffer's own contract is
        // that such a number is no longer a row, so a consumer filters it with
        // `row_index_of`, and the alternate screen shrinking leaves some.
        let kept: Vec<RowNumber> = active_marks(buffer)
            .into_iter()
            .filter(|mark| *mark >= first)
            .collect();
        if expected == kept {
            Ok(())
        } else {
            Err(OracleFailure::PromptMarksDiffer)
        }
    }

    /// Compaction only changes how rows are stored: every row holds exactly
    /// what it held before.
    ///
    /// # Errors
    /// Returns the first row that changed.
    pub fn check_rows_unchanged(
        before: &[(Vec<Cell>, LineWidth)],
        buffer: &Buffer,
    ) -> Result<(), OracleFailure> {
        first_changed_row(before, &Self::capture_rows(buffer)).map_or(Ok(()), |row| {
            Err(OracleFailure::CompactionChangedRow { row })
        })
    }

    /// The snapshot oracles: flatten the visible window the way a frame does
    /// and check what comes out.
    ///
    /// # Errors
    /// Returns the first rule the flatten breaks.
    pub fn check_snapshot(&mut self, buffer: &mut Buffer) -> Result<(), OracleFailure> {
        let (chars, tags, offsets, urls, widths) =
            buffer.visible_as_tchars_and_tags_extended_arc(0, 0);
        let epochs = buffer.visible_row_epochs(0, 0);
        let spans = buffer.visible_multicell_spans(0, 0);

        let (full_chars, full_tags, full_offsets, full_urls, full_widths) =
            buffer.visible_as_tchars_tags_widths_full_merge(0);
        let incremental = FlattenParts {
            chars: &chars,
            tags: &tags,
            offsets: &offsets,
            urls: &urls,
            widths: &widths,
        };
        let full = FlattenParts {
            chars: &full_chars,
            tags: &full_tags,
            offsets: &full_offsets,
            urls: &full_urls,
            widths: &full_widths,
        };
        if let Some(vector) = first_flatten_difference(&incremental, &full) {
            return Err(OracleFailure::FlattenDiffers(vector));
        }

        let visible = buffer.visible_rows(0);
        if epochs.len() != visible.len() {
            return Err(OracleFailure::EpochCountDiffers {
                visible_rows: visible.len(),
                epochs: epochs.len(),
            });
        }

        let first = buffer.rows().len().saturating_sub(visible.len());
        let expected = spans_of_rows(visible, buffer.row_number_at(first));
        if *spans != *expected {
            return Err(OracleFailure::SpansDiffer {
                expected: expected.len(),
                actual: spans.len(),
                first_difference: spans
                    .iter()
                    .zip(&expected)
                    .position(|(actual, wanted)| actual != wanted),
            });
        }

        let now: Vec<RowRender> = visible.iter().map(render_of).collect();
        if let Some(previous) = &self.previous
            && let Some(window_row) = first_under_reported(previous, &now, &epochs)
        {
            return Err(OracleFailure::EpochUnderReported { window_row });
        }
        self.previous = Some(WindowRender { rows: now, epochs });
        Ok(())
    }
}

/// The retained rows are numbered consecutively and the screen is the last
/// `height` of them (or all of them, while there are fewer), which a splice of
/// rows into the middle of the store (the scrollback save of a region at the
/// top of the screen) must preserve by renumbering the rows below it.
fn check_row_numbering(buffer: &Buffer) -> Result<(), OracleFailure> {
    let rows = buffer.rows();
    let height = buffer.terminal_height();
    // A fresh buffer holds only the rows that have been written to, so the
    // screen is the last `height` rows only once the store has that many.
    let expected = height.min(rows.len());
    let visible = buffer.visible_rows(0).len();
    if visible != expected {
        return Err(OracleFailure::VisibleWindowWrongSize { visible, expected });
    }
    let first = buffer.row_number_at(0);
    for index in 0..rows.len() {
        let number = buffer.row_number_at(index);
        if number.rows_after(first) != Some(index) {
            return Err(OracleFailure::RowNumbersNotConsecutive { index });
        }
        if buffer.row_index_of(number) != Some(index) {
            return Err(OracleFailure::RowIndexRoundTrip { index });
        }
    }
    if buffer.next_row_number() != first.saturating_add(rows.len()) {
        return Err(OracleFailure::NextRowNumberWrong);
    }
    let extent_ok = match buffer.scrollback_extent() {
        None => buffer.is_alternate_screen(),
        Some((base, visible_start)) => {
            !buffer.is_alternate_screen()
                && base == first
                && visible_start == buffer.row_number_at(rows.len() - expected)
        }
    };
    if extent_ok {
        Ok(())
    } else {
        Err(OracleFailure::ScrollbackExtentWrong)
    }
}

/// The wide glyph rule for one row: every filler cell directly follows a head,
/// and every head is directly followed by its filler, with no exception: a
/// head that is the last stored cell fails too. What is drawn must match what
/// is stored, so a head never stands without the filler that gives it its
/// second column.
fn check_wide_glyphs(index: usize, row: &Row) -> Result<(), OracleFailure> {
    let cells = row.cells();
    for (col, cell) in cells.iter().enumerate() {
        if cell.is_continuation() && !col.checked_sub(1).is_some_and(|prev| cells[prev].is_head()) {
            return Err(OracleFailure::OrphanFiller { row: index, col });
        }
        if cell.is_head() {
            let has_filler = cells.get(col + 1).is_some_and(Cell::is_continuation);
            if !has_filler {
                return Err(OracleFailure::HeadWithoutFiller { row: index, col });
            }
        }
    }
    Ok(())
}

/// The first window row that renders differently from the last snapshot and
/// kept its epoch. Only windows of the same height are compared: a window
/// that grew or shrank has no row-for-row correspondence.
fn first_under_reported(
    previous: &WindowRender,
    now: &[RowRender],
    epochs: &[u64],
) -> Option<usize> {
    if previous.rows.len() != now.len() {
        return None;
    }
    previous
        .rows
        .iter()
        .zip(now)
        .enumerate()
        .find(|(window_row, (before, after))| {
            !rows_render_alike(before, after)
                && previous.epochs.get(*window_row) == epochs.get(*window_row)
        })
        .map(|(window_row, _)| window_row)
}

/// The first row whose cells or line width differ between two captures, or
/// the length of the shorter capture when their lengths differ.
fn first_changed_row(
    before: &[(Vec<Cell>, LineWidth)],
    after: &[(Vec<Cell>, LineWidth)],
) -> Option<usize> {
    if before.len() != after.len() {
        return Some(before.len().min(after.len()));
    }
    before.iter().zip(after).position(|(a, b)| a != b)
}

/// The vectors a flatten produces.
struct FlattenParts<'a> {
    chars: &'a [TChar],
    tags: &'a [FormatTag],
    offsets: &'a [usize],
    urls: &'a [usize],
    widths: &'a [u8],
}

/// The first vector in which two flattens differ.
fn first_flatten_difference(a: &FlattenParts<'_>, b: &FlattenParts<'_>) -> Option<FlattenVector> {
    if a.chars != b.chars {
        Some(FlattenVector::Chars)
    } else if a.tags != b.tags {
        Some(FlattenVector::Tags)
    } else if a.offsets != b.offsets {
        Some(FlattenVector::RowOffsets)
    } else if a.urls != b.urls {
        Some(FlattenVector::UrlTagIndices)
    } else if a.widths != b.widths {
        Some(FlattenVector::Widths)
    } else {
        None
    }
}

/// The spans the visible rows' cells make, the first row being numbered
/// `first`: one for the top-left column of a block on every row it covers, in
/// row then column order.
fn spans_of_rows(visible: &[Row], first: RowNumber) -> Vec<MulticellSpan> {
    let mut spans = Vec::new();
    for (offset, row) in visible.iter().enumerate() {
        let number = first.saturating_add(offset);
        for (col, cell) in row.cells().iter().enumerate() {
            let Some(geometry) = cell.multicell().filter(|g| g.dx() == 0) else {
                continue;
            };
            spans.push(MulticellSpan {
                row: number,
                col,
                columns: u8::try_from(geometry.columns()).unwrap_or(u8::MAX),
                dy: geometry.dy(),
                sizing: TextSizing {
                    scale: geometry.scale(),
                    width: ExplicitWidth::new(geometry.width()).unwrap_or_default(),
                    fractional: geometry.fractional(),
                    vertical: geometry.vertical(),
                    horizontal: geometry.horizontal(),
                },
                text: *cell.tchar(),
            });
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use freminal_buffer::row::{RowJoin, RowOrigin};
    use freminal_common::buffer_states::{
        cell_width::WidthSource,
        text_sizing::{TextScale, TextSizing},
    };

    use super::super::{
        driver::Session,
        ops::{Header, Op},
    };
    use super::*;

    static ONE: [TChar; 1] = [TChar::Ascii(b'a')];
    static TWO: [TChar; 1] = [TChar::Ascii(b'b')];

    fn sizing(scale: u32, width: u32) -> TextSizing {
        TextSizing {
            scale: TextScale::clamped(scale),
            width: ExplicitWidth::clamped(width),
            ..TextSizing::default()
        }
    }

    /// The block cell at (`dx`, `dy`) of a block with `sizing` and natural or
    /// explicit `width`, holding `text` when it is a left-edge cell.
    fn block_cell(sizing: TextSizing, width: u8, dx: u8, dy: u8, text: TChar) -> Cell {
        let geometry = MulticellGeometry::origin(sizing, width)
            .and_then(|origin| origin.with_offset(dx, dy))
            .expect("a valid offset");
        Cell::new_multicell(
            if dx == 0 { text } else { TChar::Space },
            FormatTag::default(),
            geometry,
            WidthSource::Natural,
        )
    }

    /// One row of a block: its `columns` cells at `col`.
    fn block_row(sizing: TextSizing, width: u8, dy: u8, text: TChar, col: usize) -> Vec<Cell> {
        let columns = u8::try_from(usize::from(sizing.scale.get()) * usize::from(width))
            .expect("a small block");
        let mut cells: Vec<Cell> = (0..col)
            .map(|_| Cell::blank_with_tag(FormatTag::default()))
            .collect();
        cells.extend((0..columns).map(|dx| block_cell(sizing, width, dx, dy, text)));
        cells
    }

    fn row_of(cells: Vec<Cell>) -> Row {
        Row::from_cells(20, RowOrigin::HardBreak, RowJoin::NewLogicalLine, cells)
    }

    /// A whole 2-row block (2 columns by 2 rows) at column 3 of rows 1 and 2.
    fn whole_block_rows() -> Vec<Row> {
        let block = sizing(2, 0);
        let text = TChar::Ascii(b'a');
        vec![
            row_of(Vec::new()),
            row_of(block_row(block, 1, 0, text, 3)),
            row_of(block_row(block, 1, 1, text, 3)),
            row_of(Vec::new()),
        ]
    }

    fn check(rows: &[Row]) -> Result<(), OracleFailure> {
        Oracles::new().check_rows(rows, &ClusterTable::new())
    }

    fn wide_cells(shape: &str) -> Vec<Cell> {
        shape
            .chars()
            .map(|c| match c {
                'W' => Cell::new(
                    TChar::from('\u{4e2d}'),
                    FormatTag::default(),
                    freminal_common::buffer_states::cell_width::CellWidth::Double,
                    WidthSource::Natural,
                ),
                '~' => Cell::wide_continuation(),
                _ => Cell::new(
                    TChar::Ascii(b'x'),
                    FormatTag::default(),
                    freminal_common::buffer_states::cell_width::CellWidth::Single,
                    WidthSource::Natural,
                ),
            })
            .collect()
    }

    fn wide_check(shape: &str) -> Result<(), OracleFailure> {
        check_wide_glyphs(0, &row_of(wide_cells(shape)))
    }

    #[test]
    fn a_filler_after_its_head_passes_and_a_head_as_the_last_stored_cell_fails() {
        assert_eq!(wide_check("xW~x"), Ok(()));
        assert_eq!(wide_check("xW~"), Ok(()));
        assert_eq!(
            wide_check("xW"),
            Err(OracleFailure::HeadWithoutFiller { row: 0, col: 1 })
        );
    }

    #[test]
    fn a_filler_with_no_head_before_it_is_an_orphan() {
        assert_eq!(
            wide_check("~Wx"),
            Err(OracleFailure::OrphanFiller { row: 0, col: 0 })
        );
        assert_eq!(
            wide_check("x~"),
            Err(OracleFailure::OrphanFiller { row: 0, col: 1 })
        );
    }

    #[test]
    fn a_head_followed_by_another_cell_is_missing_its_filler() {
        assert_eq!(
            wide_check("Wx"),
            Err(OracleFailure::HeadWithoutFiller { row: 0, col: 0 })
        );
    }

    #[test]
    fn every_row_check_holds_to_the_wide_glyph_rule() {
        let rows = vec![row_of(wide_cells("~Wx"))];
        assert_eq!(
            check(&rows),
            Err(OracleFailure::OrphanFiller { row: 0, col: 0 })
        );
    }

    #[test]
    fn a_head_in_the_last_column_has_no_room_for_a_filler() {
        // The test rows are 20 columns wide.
        let shape = format!("{}W", "x".repeat(19));
        assert_eq!(
            wide_check(&shape),
            Err(OracleFailure::HeadWithoutFiller { row: 0, col: 19 })
        );
    }

    #[test]
    fn a_whole_block_passes() {
        assert_eq!(check(&whole_block_rows()), Ok(()));
    }

    /// A whole 3-row block (3 columns by 3 rows) at column 3 of rows 1 to 3,
    /// with the rows listed in `lost` replaced by blank rows.
    fn three_row_block_rows(lost: &[usize]) -> Vec<Row> {
        let block = sizing(3, 0);
        let text = TChar::Ascii(b'a');
        let mut rows = vec![row_of(Vec::new())];
        for dy in 0..3u8 {
            let at = 1 + usize::from(dy);
            rows.push(if lost.contains(&at) {
                row_of(Vec::new())
            } else {
                row_of(block_row(block, 1, dy, text, 3))
            });
        }
        rows.push(row_of(Vec::new()));
        rows
    }

    #[test]
    fn a_block_in_history_cannot_lose_its_lower_rows() {
        // The block lies wholly above the screen; losing a lower row is a tear
        // there as anywhere else.
        assert_eq!(
            check(&three_row_block_rows(&[3])),
            Err(OracleFailure::BlockCellMissing { row: 3, col: 3 })
        );
        assert_eq!(
            check(&three_row_block_rows(&[2, 3])),
            Err(OracleFailure::BlockCellMissing { row: 2, col: 3 })
        );
    }

    #[test]
    fn a_block_in_history_cannot_have_a_row_back_below_a_lost_one() {
        assert_eq!(
            check(&three_row_block_rows(&[2])),
            Err(OracleFailure::BlockCellMissing { row: 2, col: 3 })
        );
    }

    #[test]
    fn a_block_wholly_on_the_screen_cannot_lose_a_lower_row() {
        assert_eq!(
            check(&three_row_block_rows(&[3])),
            Err(OracleFailure::BlockCellMissing { row: 3, col: 3 })
        );
    }

    #[test]
    fn a_missing_cell_of_a_block_is_reported() {
        let mut rows = whole_block_rows();
        // The right half of the top row is gone.
        let mut cells = rows[1].cells().to_vec();
        cells.truncate(4);
        rows[1] = row_of(cells);
        assert_eq!(
            check(&rows),
            Err(OracleFailure::BlockCellMissing { row: 1, col: 4 })
        );
    }

    #[test]
    fn a_cell_with_another_blocks_fields_is_reported() {
        let mut rows = whole_block_rows();
        let other = sizing(3, 0);
        let mut cells = rows[2].cells().to_vec();
        cells[4] = block_cell(other, 1, 1, 1, TChar::Ascii(b'a'));
        rows[2] = row_of(cells);
        assert_eq!(
            check(&rows),
            Err(OracleFailure::BlockCellDiffers { row: 2, col: 4 })
        );
    }

    #[test]
    fn a_lower_row_holding_other_text_is_reported() {
        let mut rows = whole_block_rows();
        rows[2] = row_of(block_row(sizing(2, 0), 1, 1, TChar::Ascii(b'b'), 3));
        assert_eq!(
            check(&rows),
            Err(OracleFailure::BlockTextDiffers { row: 2, col: 3 })
        );
    }

    #[test]
    fn a_lower_row_without_its_top_row_is_an_orphan() {
        let mut rows = whole_block_rows();
        rows[1] = row_of(Vec::new());
        assert_eq!(
            check(&rows),
            Err(OracleFailure::OrphanCell { row: 2, col: 3 })
        );
    }

    #[test]
    fn a_block_past_the_right_edge_or_the_bottom_is_reported() {
        let block = sizing(2, 0);
        let text = TChar::Ascii(b'a');
        let mut at_the_edge = Row::from_cells(
            4,
            RowOrigin::HardBreak,
            RowJoin::NewLogicalLine,
            block_row(block, 1, 0, text, 3),
        );
        at_the_edge.set_max_width(4);
        let rows = vec![at_the_edge, row_of(block_row(block, 1, 1, text, 3))];
        assert_eq!(
            check(&rows),
            Err(OracleFailure::BlockPastRightEdge {
                row: 0,
                col: 3,
                right_edge: 5,
                width: 4
            })
        );

        let rows = vec![row_of(block_row(block, 1, 0, text, 3))];
        assert_eq!(
            check(&rows),
            Err(OracleFailure::BlockPastBottom { row: 0, rows: 1 })
        );
    }

    #[test]
    fn a_row_mark_below_what_its_cells_need_is_reported() {
        let mut rows = whole_block_rows();
        rows[1] = Row::from_cells_marked(
            20,
            RowOrigin::HardBreak,
            RowJoin::NewLogicalLine,
            block_row(sizing(2, 0), 1, 0, TChar::Ascii(b'a'), 3),
            RowBlocks::Absent,
        );
        assert_eq!(
            check(&rows),
            Err(OracleFailure::RowMarkBelowCells {
                row: 1,
                mark: RowBlocks::Absent,
                needed: RowBlocks::Tall
            })
        );
    }

    #[test]
    fn a_block_text_naming_a_cluster_the_table_lacks_is_reported() {
        // An id the table never issued.
        let unissued = TChar::Cluster(freminal_common::buffer_states::tchar::ClusterId::from_raw(
            7,
        ));
        let block = sizing(1, 3);
        let rows = vec![row_of(block_row(block, 3, 0, unissued, 0))];
        assert_eq!(
            check(&rows),
            Err(OracleFailure::ClusterUnresolved { row: 0, col: 0 })
        );
    }

    #[test]
    fn the_lower_rows_of_a_block_whose_top_rows_are_gone_are_not_checked() {
        // Scrollback eviction took the rows up to the block's top; what is left starts at the block's
        // second row.
        let mut rows = whole_block_rows();
        rows.drain(..2);
        assert_eq!(check(&rows), Ok(()));
    }

    #[test]
    fn a_block_cut_across_the_history_boundary_is_reported_wherever_the_screen_starts() {
        // The block's top row is the last row of history and its lower row is
        // on the screen, where an erase once blanked it. The rows alone say
        // nothing of where the screen starts, so a block torn this way is
        // reported the first time it is seen, straddling or wholly in history.
        let mut rows = whole_block_rows();
        rows[2] = row_of(Vec::new());
        let mut oracles = Oracles::new();
        let clusters = ClusterTable::new();
        let torn = Err(OracleFailure::BlockCellMissing { row: 2, col: 3 });
        assert_eq!(oracles.check_rows(&rows, &clusters), torn);
        // The failed check left no excuse behind for a later one.
        assert_eq!(oracles.check_rows(&rows, &clusters), torn);
        assert_eq!(Oracles::new().check_rows(&rows, &clusters), torn);
    }

    #[test]
    fn a_partial_block_is_followed_by_what_it_is_not_where_it_is() {
        let mut oracles = Oracles::new();
        let clusters = ClusterTable::new();
        let mut rows = whole_block_rows();
        rows.drain(..2);
        assert_eq!(oracles.check_rows(&rows, &clusters), Ok(()));
        // A scroll down carries the remnant away from the top.
        rows.insert(0, row_of(Vec::new()));
        assert_eq!(oracles.check_rows(&rows, &clusters), Ok(()));
        // Another block of a different size is not excused by it.
        let other = sizing(3, 0);
        let text = TChar::Ascii(b'a');
        let torn = vec![
            row_of(Vec::new()),
            row_of(block_row(other, 1, 1, text, 3)),
            row_of(block_row(other, 1, 2, text, 3)),
        ];
        assert_eq!(
            oracles.check_rows(&torn, &clusters),
            Err(OracleFailure::OrphanCell { row: 1, col: 3 })
        );
    }

    #[test]
    fn a_block_of_the_same_size_and_text_elsewhere_is_still_held_to_being_whole() {
        let mut oracles = Oracles::new();
        let clusters = ClusterTable::new();
        // The remnant: the lower row of a block at column 3 whose top is gone.
        let mut rows = whole_block_rows();
        rows.drain(..2);
        assert_eq!(oracles.check_rows(&rows, &clusters), Ok(()));
        // A fresh block of the same size and text at column 8, wholly on the
        // screen, with its lower row erased.
        let block = sizing(2, 0);
        let text = TChar::Ascii(b'a');
        let torn = vec![row_of(block_row(block, 1, 0, text, 8)), row_of(Vec::new())];
        assert_eq!(
            oracles.check_rows(&torn, &clusters),
            Err(OracleFailure::BlockCellMissing { row: 1, col: 8 })
        );
    }

    #[test]
    fn a_remnant_on_the_primary_screen_stays_excused_across_the_alternate_screen() {
        let mut oracles = Oracles::new();
        let clusters = ClusterTable::new();
        let mut rows = whole_block_rows();
        rows.drain(..2);
        assert_eq!(oracles.check_rows(&rows, &clusters), Ok(()));
        // The alternate screen is up: the primary rows are not scanned.
        oracles.screen = BufferType::Alternate;
        assert_eq!(oracles.check_rows(&[row_of(Vec::new())], &clusters), Ok(()));
        // Back on the primary screen the remnant has scrolled down a row, so
        // only the memory of it excuses it: its top row is no longer gone.
        oracles.screen = BufferType::Primary;
        let mut scrolled = vec![row_of(Vec::new())];
        scrolled.extend(rows);
        assert_eq!(oracles.check_rows(&scrolled, &clusters), Ok(()));
    }

    #[test]
    fn an_exemption_ends_once_its_remnant_is_gone() {
        let mut oracles = Oracles::new();
        let clusters = ClusterTable::new();
        let mut rows = whole_block_rows();
        rows.drain(..2);
        assert_eq!(oracles.check_rows(&rows, &clusters), Ok(()));
        // The remnant still exists on a later check and is still excused.
        assert_eq!(oracles.check_rows(&rows, &clusters), Ok(()));
        // The remnant is gone.
        assert_eq!(oracles.check_rows(&[row_of(Vec::new())], &clusters), Ok(()));
        // A fresh block with the same signature, its lower row missing.
        let block = sizing(2, 0);
        let text = TChar::Ascii(b'a');
        let torn = vec![row_of(block_row(block, 1, 0, text, 3)), row_of(Vec::new())];
        assert_eq!(
            oracles.check_rows(&torn, &clusters),
            Err(OracleFailure::BlockCellMissing { row: 1, col: 3 })
        );
    }

    #[test]
    fn spans_follow_the_left_edge_cell_of_every_row_of_a_block() {
        let rows = whole_block_rows();
        let spans = spans_of_rows(&rows, RowNumber::new(10));
        let seen: Vec<(u64, usize, u8, u8)> = spans
            .iter()
            .map(|span| (span.row.get(), span.col, span.columns, span.dy))
            .collect();
        assert_eq!(seen, vec![(11, 3, 2, 0), (12, 3, 2, 1)]);
        assert!(spans.iter().all(|span| span.text == TChar::Ascii(b'a')));
    }

    #[test]
    fn a_row_that_changed_but_kept_its_epoch_is_under_reported() {
        let blank = || RowRender {
            line_width: LineWidth::Normal,
            cells: Vec::new(),
        };
        let drawn = || RowRender {
            line_width: LineWidth::Normal,
            cells: vec![Cell::new(
                TChar::Ascii(b'x'),
                FormatTag::default(),
                freminal_common::buffer_states::cell_width::CellWidth::Single,
                WidthSource::Natural,
            )],
        };
        let previous = WindowRender {
            rows: vec![blank(), blank()],
            epochs: Arc::from([1, 2]),
        };
        let now = vec![blank(), drawn()];
        assert_eq!(first_under_reported(&previous, &now, &[1, 2]), Some(1));
        assert_eq!(first_under_reported(&previous, &now, &[1, 9]), None);
        // A window of another height has no row to compare.
        assert_eq!(first_under_reported(&previous, &now[..1], &[1]), None);
        // An unchanged row may keep its epoch.
        assert_eq!(
            first_under_reported(&previous, &[blank(), blank()], &[1, 2]),
            None
        );
    }

    #[test]
    fn a_filler_without_its_head_is_not_drawn() {
        // The flatten drops a filler cell wherever it is, so a row that has
        // one in front of its text draws the same as one without.
        let text = Cell::new(
            TChar::Ascii(b'x'),
            FormatTag::default(),
            freminal_common::buffer_states::cell_width::CellWidth::Single,
            WidthSource::Natural,
        );
        let orphan = RowRender {
            line_width: LineWidth::Normal,
            cells: vec![Cell::wide_continuation(), text.clone()],
        };
        let plain = RowRender {
            line_width: LineWidth::Normal,
            cells: vec![text],
        };
        assert!(rows_render_alike(&orphan, &plain));
    }

    #[test]
    fn a_lost_wide_glyph_filler_draws_the_same() {
        let head = Cell::new(
            TChar::from('\u{4e2d}'),
            FormatTag::default(),
            freminal_common::buffer_states::cell_width::CellWidth::Double,
            WidthSource::Natural,
        );
        let with_filler = RowRender {
            line_width: LineWidth::Normal,
            cells: vec![head.clone(), Cell::wide_continuation()],
        };
        let without = RowRender {
            line_width: LineWidth::Normal,
            cells: vec![head],
        };
        assert!(rows_render_alike(&with_filler, &without));
        let other_line = RowRender {
            line_width: LineWidth::DoubleWidth,
            cells: vec![without.cells[0].clone()],
        };
        assert!(!rows_render_alike(&with_filler, &other_line));
    }

    #[test]
    fn flatten_differences_name_the_vector() {
        let parts = |chars: &'static [TChar], widths: &'static [u8]| FlattenParts {
            chars,
            tags: &[],
            offsets: &[0],
            urls: &[],
            widths,
        };
        assert_eq!(
            first_flatten_difference(&parts(&ONE, &[1]), &parts(&ONE, &[1])),
            None
        );
        assert_eq!(
            first_flatten_difference(&parts(&ONE, &[1]), &parts(&TWO, &[1])),
            Some(FlattenVector::Chars)
        );
        assert_eq!(
            first_flatten_difference(&parts(&ONE, &[1]), &parts(&ONE, &[2])),
            Some(FlattenVector::Widths)
        );
    }

    #[test]
    fn a_compaction_that_changed_a_row_names_it() {
        let cells = |c: u8| {
            vec![Cell::new(
                TChar::Ascii(c),
                FormatTag::default(),
                freminal_common::buffer_states::cell_width::CellWidth::Single,
                WidthSource::Natural,
            )]
        };
        let before = vec![
            (cells(b'a'), LineWidth::Normal),
            (cells(b'b'), LineWidth::Normal),
        ];
        assert_eq!(first_changed_row(&before, &before.clone()), None);
        let mut after = before.clone();
        after[1] = (cells(b'c'), LineWidth::Normal);
        assert_eq!(first_changed_row(&before, &after), Some(1));
        assert_eq!(first_changed_row(&before, &after[..1]), Some(1));
    }

    fn signature() -> BlockSignature {
        BlockSignature {
            geometry_bits: 3,
            text: TChar::Ascii(b'a'),
            column: 0,
        }
    }

    fn remembers(oracles: &Oracles) -> bool {
        oracles
            .partial
            .get(&oracles.screen)
            .is_some_and(|set| set.contains(&signature()))
    }

    #[test]
    fn a_remembered_partial_block_is_dropped_when_no_row_is_packed() {
        let mut oracles = Oracles::new();
        oracles
            .partial
            .insert(oracles.screen, HashSet::from([signature()]));
        oracles.remember_partials(PackedRows::Absent);
        assert!(!remembers(&oracles));
    }

    #[test]
    fn a_remembered_partial_block_outlives_checks_while_a_row_is_packed() {
        let mut oracles = Oracles::new();
        oracles
            .partial
            .insert(oracles.screen, HashSet::from([signature()]));
        // Its lower rows were erased, so this check met nothing of it, but a
        // packed row may hold its top row.
        oracles.remember_partials(PackedRows::Present);
        assert!(remembers(&oracles));
        oracles.remember_partials(PackedRows::Present);
        assert!(remembers(&oracles));
        // Once nothing is packed the scan is authoritative again.
        oracles.remember_partials(PackedRows::Absent);
        assert!(!remembers(&oracles));
    }

    #[test]
    fn packed_rows_excuse_no_signature_that_was_never_remembered() {
        let mut oracles = Oracles::new();
        oracles.remember_partials(PackedRows::Present);
        assert!(!remembers(&oracles));
    }

    /// A buffer whose 2-row block has been scrolled into the history, with the
    /// oracles having read it there and then seen its rows packed.
    fn packed_block() -> (Session, Oracles) {
        let mut session = Session::new(Header {
            columns: 10,
            rows: 3,
            scrollback_limit: 8,
            snapshot_spacing: 1,
        });
        let mut oracles = Oracles::new();
        session.apply(&Op::Block {
            sizing: sizing(2, 0),
            text: "a".to_owned(),
        });
        for _ in 0..4 {
            session.apply(&Op::LineFeed);
        }
        assert_eq!(oracles.check_structure(session.buffer()), Ok(()));
        session.apply(&Op::CompactIdle(300));
        session.apply(&Op::CompressIdle(300));
        let rows = session.buffer().rows();
        assert!(rows[0].is_evicted() && rows[1].is_evicted());
        assert_eq!(oracles.check_structure(session.buffer()), Ok(()));
        (session, oracles)
    }

    /// The lower row of the block of [`packed_block`] below a blank row.
    fn lower_row_alone() -> Vec<Row> {
        let lower = block_row(sizing(2, 0), 1, 1, TChar::Ascii(b'a'), 0);
        vec![row_of(Vec::new()), row_of(lower)]
    }

    #[test]
    fn a_block_whose_packed_top_row_is_retained_is_still_held_to_being_whole() {
        let (session, mut oracles) = packed_block();
        let first = session.buffer().row_number_at(0);
        assert_eq!(
            oracles.check_numbered_rows(&lower_row_alone(), session.buffer().clusters(), first),
            Err(OracleFailure::OrphanCell { row: 1, col: 0 })
        );
    }

    /// A readable top row of a block above its packed second row.
    ///
    /// A guard against a layout not yet observed from real operations. It is
    /// made by hand, from the block's two rows copied before and after the
    /// history is compressed, and is not taken from a failure: it tests that
    /// the oracle does not read a packed row, not anything the buffer does.
    #[test]
    fn a_block_reaching_into_a_packed_row_is_checked_without_reading_it() {
        let mut session = Session::new(Header {
            columns: 10,
            rows: 3,
            scrollback_limit: 8,
            snapshot_spacing: 1,
        });
        session.apply(&Op::Block {
            sizing: sizing(2, 0),
            text: "a".to_owned(),
        });
        for _ in 0..4 {
            session.apply(&Op::LineFeed);
        }
        session.apply(&Op::CompactIdle(300));
        let top = session.buffer().rows()[0].clone();
        session.apply(&Op::CompressIdle(300));
        let lower = session.buffer().rows()[1].clone();
        assert!(!top.is_evicted() && lower.is_evicted(), "setup");
        assert!(top.cells()[0].multicell().is_some(), "setup");

        assert_eq!(
            Oracles::new().check_rows(&[top, lower], session.buffer().clusters()),
            Ok(())
        );
    }

    #[test]
    fn a_block_whose_packed_top_row_was_evicted_is_known_to_be_partial() {
        let (session, mut oracles) = packed_block();
        // The oldest retained row is now the block's lower one, still packed;
        // then a row is put in above it.
        let first = session.buffer().row_number_at(1);
        assert_eq!(
            oracles.check_numbered_rows(
                &session.buffer().rows()[1..],
                session.buffer().clusters(),
                first
            ),
            Ok(())
        );
        assert_eq!(
            oracles.check_numbered_rows(&lower_row_alone(), session.buffer().clusters(), first),
            Ok(())
        );
    }
}
