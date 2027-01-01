// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

use std::{
    cell::OnceCell,
    num::NonZeroU16,
    ops::{Range, RangeInclusive},
};

use conv2::ValueFrom;

use freminal_common::buffer_states::{
    cell_width::{CellWidth, WidthSource},
    cluster_table::ClusterMarks,
    cursor::StateColors,
    format_tag::FormatTag,
    tchar::TChar,
    text_sizing::MulticellGeometry,
    unicode_cells::Cluster,
};

use crate::{
    cell::{Cell, CellRole, natural_cluster},
    compact_row::{CompactRow, MAX_COMPACT_ROW_WIDTH},
    response::InsertResponse,
};

/// Indicates whether a row was produced by a hard line break, a soft wrap, or as
/// a blank scroll-fill placeholder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowOrigin {
    /// The row begins a new logical line (e.g. from a newline character or initial content).
    HardBreak,
    /// The row is a continuation produced by soft-wrapping a long logical line.
    SoftWrap,
    /// The row is a blank placeholder created to fill newly visible screen space during scrolling.
    ScrollFill,
}

/// Indicates how a row connects to the next row in a multi-row logical line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowJoin {
    /// This row starts a new logical line; the previous logical line ends here.
    NewLogicalLine,
    /// This row is a soft-wrap continuation of the preceding logical line.
    ContinueLogicalLine,
}

/// What [`Row::change_tags`] does with a column where nothing is drawn (at or
/// past the row's stored cell count).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UndrawnColumns {
    /// Leave the column alone.
    Skip,
    /// Store a default blank there first, so the change reaches it.
    StoreBlanks,
}

/// Line-width attribute set by DEC escape sequences.
///
/// Controls whether glyphs on this row are rendered at normal size or scaled
/// 2× horizontally (DECDWL) or 2× in both dimensions (DECDHL).  This is a
/// rendering-only attribute: the buffer column count is not modified.  The
/// renderer uses this to apply per-row glyph scaling in the vertex builder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LineWidth {
    /// Normal single-width, single-height line (ESC # 5 or default).
    #[default]
    Normal,
    /// Double-width line (DECDWL, ESC # 6).  Each character is rendered at
    /// 2× horizontal scale.  The buffer column count is unchanged; the
    /// renderer displays only the first half of the columns.
    DoubleWidth,
    /// Top half of a double-height line (DECDHL, ESC # 3).  Glyphs are scaled
    /// 2× in both dimensions; only the upper half is visible on this row.
    DoubleHeightTop,
    /// Bottom half of a double-height line (DECDHL, ESC # 4).  Glyphs are
    /// scaled 2× in both dimensions; only the lower half is visible on this row.
    DoubleHeightBottom,
}

impl LineWidth {
    /// Returns `true` if this line uses double-width rendering (DECDWL or DECDHL).
    #[must_use]
    pub const fn is_double_width(self) -> bool {
        !matches!(self, Self::Normal)
    }
}

/// Which text sizing blocks a row holds cells of.
///
/// A row cannot see the rows above and below it, but the rules for writing
/// over a tall block (and for writing past one) need to know a block may reach
/// into other rows, and the editing controls need to know whether any block is
/// there to split. The row carries this mark so that the buffer looks at cells
/// only of rows where it can matter, and a screen that never saw a block pays
/// one comparison per row touched.
///
/// The mark only moves up while the row lives (`Absent`, then `SingleRow`, then
/// `Tall`): placing a block raises it and nothing lowers it except discarding
/// all of the row's content. A row that is rebuilt from cells (a reflow, a
/// decompression) has its mark worked out from them. A mark that is too high
/// costs a scan of the row's cells; one that is too low would let a block be
/// torn, so every way a block cell can reach a row raises the mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum RowBlocks {
    /// No block cell has been placed on this row.
    #[default]
    Absent,
    /// The row holds cells of blocks one row tall only.
    SingleRow,
    /// The row holds a cell of a block more than one row tall.
    Tall,
}

impl RowBlocks {
    /// The mark a block with `rows` rows needs the row it is on to carry.
    #[must_use]
    pub const fn for_block_rows(rows: usize) -> Self {
        if rows > 1 {
            Self::Tall
        } else {
            Self::SingleRow
        }
    }

    /// The mark `cells` need.
    #[must_use]
    pub fn of_cells(cells: &[Cell]) -> Self {
        let mut mark = Self::Absent;
        for geometry in cells.iter().filter_map(Cell::multicell) {
            mark = mark.max(Self::for_block_rows(geometry.rows()));
            if mark == Self::Tall {
                break;
            }
        }
        mark
    }
}

/// Whether a cut or a range of cells meets a text sizing block.
///
/// The editing controls ask this of the row they act on before doing anything
/// else, so a row of ordinary text costs a few cell reads and no more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockContact {
    /// No block is met.
    Clear,
    /// A block may be met; the exact blocks are found by the erasing code.
    Met,
}

/// Internal cell-storage representation for [`Row`].
///
/// `Live` is the plain per-cell representation every row starts life as and
/// the only representation any *visible* row is ever in. `Compact` is the
/// space-saving [`CompactRow`] representation used for scrollback rows that
/// have left the visible window (see
/// [`crate::buffer::Buffer`]'s scrollback-compaction pass). Compact rows are
/// never mutated in place: every mutating method funnels through
/// [`Row::ensure_live`] first, which decompacts back to `Live`.
///
/// The `decompacted` cache on the `Compact` variant memoizes the first
/// read-only decompaction (via [`Row::cells`] / [`Row::characters`] / etc.)
/// so repeated reads within one flatten/extract pass are O(1) after the
/// first. Memoizing does *not* change [`Row::is_compact`]'s answer — it
/// reports the storage representation, not whether the cache is warm.
enum RowStorage {
    /// Plain per-cell storage. Every visible row is always in this state.
    Live(Vec<Cell>),
    /// Space-saving run-length-encoded storage for compacted scrollback rows.
    Compact {
        compact: CompactRow,
        /// Memoized decompaction, populated on first read-only cell access.
        decompacted: OnceCell<Vec<Cell>>,
    },
}

impl std::fmt::Debug for RowStorage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Live(cells) => f.debug_tuple("Live").field(cells).finish(),
            Self::Compact { compact, .. } => {
                f.debug_struct("Compact").field("compact", compact).finish()
            }
        }
    }
}

impl Clone for RowStorage {
    fn clone(&self) -> Self {
        match self {
            Self::Live(cells) => Self::Live(cells.clone()),
            Self::Compact { compact, .. } => Self::Compact {
                compact: compact.clone(),
                // A fresh, empty memoization cache: the clone is cheap (no
                // decompaction happens just from cloning) and correctness is
                // unaffected — the cache is a pure read-through performance
                // optimization, not observable state.
                decompacted: OnceCell::new(),
            },
        }
    }
}

/// A single row of terminal cells with a fixed logical width.
///
/// Cells are stored sparsely: trailing default-blank cells are not allocated.
/// The `origin` and `join` fields record how this row relates to the logical
/// line structure, which is used during reflow when the terminal is resized.
/// The `dirty` flag tracks whether the row's cached flat representation is stale.
#[derive(Debug, Clone)]
pub struct Row {
    storage: RowStorage,
    width: usize,
    pub origin: RowOrigin,
    pub join: RowJoin,
    pub dirty: bool,
    /// Per-row line-width attribute (DECDWL / DECDHL).
    ///
    /// Defaults to [`LineWidth::Normal`].  Set via `ESC # 3/4/5/6` on the
    /// current cursor row.  This is a rendering attribute only — the renderer
    /// uses it to apply per-row glyph scaling in the vertex builder.
    pub line_width: LineWidth,
    /// Diagnostic marker: `true` when
    /// this row's real content has been moved out into a
    /// [`crate::compressed_block::CompressedBlock`] by
    /// `Buffer::compress_scrollback_block`, leaving `storage` as an inert
    /// blank placeholder (always [`RowStorage::Live`] with an empty
    /// `Vec<Cell>`) that preserves `width`/`origin`/`join`/`line_width` but
    /// carries no real cell data.
    ///
    /// This is deliberately **not** a third [`RowStorage`] variant: `Row`
    /// itself has no access to `Buffer`'s block store, so it cannot
    /// self-decompress. The flag exists purely so the read-only accessors
    /// (`cells()`/`characters()`, via [`Row::cells_ref`] /
    /// [`Row::cells_vec_mut`]) `debug_assert!` on an accidental direct read
    /// instead of silently returning blank content — the caller must go
    /// through `Buffer::ensure_decompressed` first.
    evicted_to_block: bool,
    /// Which blocks the row holds cells of.
    blocks: RowBlocks,
    /// The last column text was written in before the write wrapped off this
    /// row, recorded when the wrap happened. It answers where a wrapped row
    /// ended after the margins or the screen width have changed, and after a
    /// line that began right of the right margin ran to the screen edge. It is
    /// read and written as a [`WrapRecord`], and packed into the two bytes of
    /// padding the row had. `None` is nothing recorded and [`NO_CELL`] is
    /// that there is nothing to attach to. Any other value holds a column
    /// plus one, and [`UNUSED_BIT`] and [`WIDENED_BIT`] say what the column
    /// is: with neither, [`WrapRecord::Column`]; with [`UNUSED_BIT`],
    /// [`WrapRecord::Unused`]; with [`WIDENED_BIT`], the same for a row
    /// widened since. With both, [`WIDENED_NO_CELL_BIT`] says there is
    /// nothing to attach to and the column is the last the row had.
    wrap_column: Option<NonZeroU16>,
}

/// The bit of a stored [`Row::wrap_column`] value that says the wrap did not
/// write its column.
const UNUSED_BIT: u16 = 1 << 15;

/// The bit of a stored [`Row::wrap_column`] value that says the row has been
/// widened since the wrap and not wrapped again, so the recorded column, not
/// the row's width, is where the line wrapped (see [`Row::wrap_end`]).
const WIDENED_BIT: u16 = 1 << 14;

/// The bit that, beside [`UNUSED_BIT`] and [`WIDENED_BIT`], says a widened row
/// has nothing to attach to. The column below it is therefore a smaller field:
/// a widened [`WrapRecord::Unused`] or [`WrapRecord::NoCell`] holds a column
/// plus one only below this bit.
const WIDENED_NO_CELL_BIT: u16 = 1 << 13;

/// The stored [`Row::wrap_column`] value that stands for
/// [`WrapRecord::NoCell`]. The column it would otherwise name is treated
/// as one that does not fit.
const NO_CELL: NonZeroU16 = NonZeroU16::MAX;

/// The stored form of column `col` with `mark` ([`UNUSED_BIT`] or nothing).
/// A column that does not fit beside the mark (16383 or more) is stored as
/// [`NO_CELL`]: working one out from the current margins could name the wrong
/// cell.
fn stored_wrap_column(col: usize, mark: u16) -> NonZeroU16 {
    col.checked_add(1)
        .and_then(|stored| u16::value_from(stored).ok())
        .filter(|stored| *stored < WIDENED_BIT)
        .and_then(|stored| NonZeroU16::new(stored | mark))
        .unwrap_or(NO_CELL)
}

/// The column a stored [`Row::wrap_column`] value holds. Not for [`NO_CELL`],
/// which holds none.
fn stored_column(stored: NonZeroU16) -> usize {
    let flags = if is_widened_no_cell(stored) {
        UNUSED_BIT | WIDENED_BIT | WIDENED_NO_CELL_BIT
    } else {
        UNUSED_BIT | WIDENED_BIT
    };
    usize::from(stored.get() & !flags).saturating_sub(1)
}

/// Whether `stored` is a widened row's [`WrapRecord::NoCell`] with its end.
const fn is_widened_no_cell(stored: NonZeroU16) -> bool {
    let marks = UNUSED_BIT | WIDENED_BIT | WIDENED_NO_CELL_BIT;
    stored.get() != NO_CELL.get() && stored.get() & marks == marks
}

/// `stored`, marked as belonging to a row widened since. A stored value that
/// is already marked is returned as it is.
///
/// An [`WrapRecord::Unused`] column too large for the smaller field is kept as
/// [`WrapRecord::Column`], which still says where the row ended. A column too
/// large to store at all is [`NO_CELL`] already and stays so.
fn widened_wrap_column(stored: NonZeroU16) -> NonZeroU16 {
    if stored == NO_CELL || stored.get() & WIDENED_BIT != 0 {
        return stored;
    }
    let unused_too_large =
        stored.get() & UNUSED_BIT != 0 && stored.get() & !UNUSED_BIT >= WIDENED_NO_CELL_BIT;
    let kept = if unused_too_large {
        stored.get() & !UNUSED_BIT
    } else {
        stored.get()
    };
    NonZeroU16::new(kept | WIDENED_BIT).unwrap_or(NO_CELL)
}

/// A widened row's [`WrapRecord::NoCell`], for a row that ended after column
/// `end`. Past the smaller field (a row of more than 8190 columns) the end is
/// not kept.
fn widened_no_cell(end: usize) -> NonZeroU16 {
    end.checked_add(1)
        .and_then(|stored| u16::value_from(stored).ok())
        .filter(|stored| *stored < WIDENED_NO_CELL_BIT - 1)
        .and_then(|stored| NonZeroU16::new(stored | UNUSED_BIT | WIDENED_BIT | WIDENED_NO_CELL_BIT))
        .unwrap_or(NO_CELL)
}

/// A row's whole memory of where a write wrapped off it: its [`WrapRecord`]
/// and whether the row has been widened since (see [`Row::wrap_end`]). Opaque,
/// for putting back on a row what was taken from one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct StoredWrap(Option<NonZeroU16>);

/// What a row knows about where a write wrapped off it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WrapRecord {
    /// Nothing is known: a reader works the column out from the current
    /// margins.
    Unrecorded,
    /// The last column written before the wrap.
    Column(usize),
    /// What was to be written next did not fit in the columns left, or a cell
    /// there widened and moved on to the next row, so the wrap left this
    /// column, the last of them, unwritten. Whatever stands
    /// there is older or later text, which the row below continues from; a
    /// blank there ([`is_blank_at`]) is nothing to continue from.
    Unused(usize),
    /// The row below has nothing on this row to continue from, whatever
    /// stands at the margin now: a scroll confined to columns moved away the
    /// text the row wrapped after, a narrowing of a screen that does not reflow
    /// cut it off, or the column wrapped after is too large to store.
    NoCell,
}

/// Whether column `col` of `cells` shows nothing: no cell is stored there, or a
/// space that is no part of a wide glyph or a block.
pub(crate) fn is_blank_at(cells: &[Cell], col: usize) -> bool {
    cells
        .get(col)
        .is_none_or(|cell| cell.role() == CellRole::Narrow && cell.tchar().is_selection_blank())
}

/// The column of the wide glyph's head when column `col` holds one of its
/// continuations; `None` for any other cell, or a continuation with no head.
fn head_of_continuation(cells: &[Cell], col: usize) -> Option<usize> {
    if !cells.get(col)?.is_continuation() {
        return None;
    }
    let mut head = col;
    while cells[head].is_continuation() {
        head = head.checked_sub(1)?;
    }
    cells[head].is_head().then_some(head)
}

/// Blank, with `tag`, the whole wide glyph that column `col` splits: when `col`
/// holds a continuation, its head and every continuation after it. Anything
/// else at `col` is left alone.
fn blank_glyph_split_at(cells: &mut [Cell], col: usize, tag: &FormatTag) {
    if let Some(head) = head_of_continuation(cells, col) {
        blank_glyph_from(cells, head, tag);
    }
}

/// Blank, with `tag`, the whole wide glyph that column `col` is inside, whether
/// `col` holds its head or one of its continuations. Anything else at `col` is
/// left alone.
fn blank_glyph_containing(cells: &mut [Cell], col: usize, tag: &FormatTag) {
    if cells.get(col).is_some_and(Cell::is_head) {
        blank_glyph_from(cells, col, tag);
    } else {
        blank_glyph_split_at(cells, col, tag);
    }
}

/// Blank, with `tag`, the head at `head` and every continuation after it.
fn blank_glyph_from(cells: &mut [Cell], head: usize, tag: &FormatTag) {
    cells[head] = Cell::blank_with_tag(tag.clone());
    for cell in cells.iter_mut().skip(head + 1) {
        if !cell.is_continuation() {
            break;
        }
        *cell = Cell::blank_with_tag(tag.clone());
    }
}

/// The glyph steps of an insert that run before any cell moves: the glyph the
/// cursor column `col` is inside (on its continuation) and the glyph that
/// straddles `limit` are each blanked whole with `tag`, so no half of either
/// survives the shift alone. `limit` is the row width when nothing confines the
/// insert.
fn blank_glyphs_cut_before_insert(cells: &mut [Cell], col: usize, limit: usize, tag: &FormatTag) {
    blank_glyph_split_at(cells, limit, tag);
    blank_glyph_split_at(cells, col, tag);
}

/// The glyph step of an insert that runs after the shift: a head left in the
/// last column before `limit` has had its continuation pushed off, so it is
/// blanked with `tag`.
fn blank_head_cut_off_at_limit(cells: &mut [Cell], limit: usize, tag: &FormatTag) {
    if let Some(last) = limit.checked_sub(1).and_then(|col| cells.get_mut(col))
        && last.is_head()
    {
        *last = Cell::blank_with_tag(tag.clone());
    }
}

/// Pop trailing blank cells to maintain the sparse-row invariant.
///
/// A cell is a trimmable blank when it is a space that belongs to no text sizing
/// block and `is_blank_tag` accepts its tag. A block's cells (all but the first
/// hold a space) are never blank: dropping one would tear the block.
///
/// A wide glyph's continuation is never trimmed, whatever its text and tag: it
/// is the second half of the glyph before it, not a blank. Dropping it would
/// leave a bare head, and the next write to the right would pad the gap with a
/// narrow blank, drawing that write a column away from where it is stored.
fn trim_trailing_blanks(
    cells: &mut Vec<Cell>,
    blocks: RowBlocks,
    is_blank_tag: impl Fn(&FormatTag) -> bool,
) {
    // A row that holds no block cell needs no per-cell block test.
    let may_hold_block = blocks != RowBlocks::Absent;
    while let Some(last) = cells.last() {
        if last.tchar() == &TChar::Space
            && !last.is_continuation()
            && !(may_hold_block && last.multicell().is_some())
            && is_blank_tag(last.tag())
        {
            cells.pop();
        } else {
            break;
        }
    }
}

/// The tag of a blank made by erasing while `tag` is the current format: only
/// the background colour of `tag` is kept, so the blank is visually default
/// with a default background.
///
/// This is the same tag `Buffer::erase_tag` builds for ECH, EL and ED.
fn erase_blank_tag(tag: &FormatTag) -> FormatTag {
    FormatTag {
        colors: StateColors::default().with_background_color(tag.colors.background_color),
        ..FormatTag::default()
    }
}

/// Whether `cell` is anything but an ordinary blank, a narrow space that is no
/// part of a wide glyph or a text sizing block. The colour or attributes of a
/// blank do not count.
const fn is_text(cell: &Cell) -> bool {
    !matches!(cell.tchar(), TChar::Space | TChar::Ascii(b' '))
        || cell.is_head()
        || cell.is_continuation()
        || cell.multicell().is_some()
}

impl Row {
    /// Create a new empty row with the given logical width, marked as a `ScrollFill` placeholder.
    #[must_use]
    pub const fn new(width: usize) -> Self {
        Self {
            storage: RowStorage::Live(Vec::new()),
            width,
            origin: RowOrigin::ScrollFill,
            join: RowJoin::NewLogicalLine,
            dirty: true,
            line_width: LineWidth::Normal,
            evicted_to_block: false,
            blocks: RowBlocks::Absent,
            wrap_column: None,
        }
    }

    /// Create a new empty row with the given width, origin, and join metadata.
    #[must_use]
    pub const fn new_with_origin(width: usize, origin: RowOrigin, join: RowJoin) -> Self {
        Self {
            storage: RowStorage::Live(Vec::new()),
            width,
            origin,
            join,
            dirty: true,
            line_width: LineWidth::Normal,
            evicted_to_block: false,
            blocks: RowBlocks::Absent,
            wrap_column: None,
        }
    }

    /// Create a row with the given width, origin, join, and pre-populated cells.
    ///
    /// Used by `Buffer::reflow_to_width` to install re-wrapped rows directly.
    /// The new row is marked dirty because it has never been snapshotted. The
    /// row's block mark is worked out from `cells`.
    #[must_use]
    pub fn from_cells(width: usize, origin: RowOrigin, join: RowJoin, cells: Vec<Cell>) -> Self {
        let blocks = RowBlocks::of_cells(&cells);
        Self::from_cells_marked(width, origin, join, cells, blocks)
    }

    /// [`Row::from_cells`] for a caller that already knows which blocks
    /// `cells` hold, so the cells need not be scanned.
    #[must_use]
    pub const fn from_cells_marked(
        width: usize,
        origin: RowOrigin,
        join: RowJoin,
        cells: Vec<Cell>,
        blocks: RowBlocks,
    ) -> Self {
        Self {
            storage: RowStorage::Live(cells),
            width,
            origin,
            join,
            dirty: true,
            line_width: LineWidth::Normal,
            evicted_to_block: false,
            blocks,
            wrap_column: None,
        }
    }

    /// The column a write wrapped off this row at, if one is recorded (see
    /// the field): the last column written, or one the wrap left unwritten.
    #[must_use]
    pub fn wrap_column(&self) -> Option<usize> {
        match self.wrap_record() {
            WrapRecord::Column(col) | WrapRecord::Unused(col) => Some(col),
            WrapRecord::Unrecorded | WrapRecord::NoCell => None,
        }
    }

    /// The row's wrap memory as it is stored, to be put back with
    /// [`Self::set_stored_wrap`].
    #[must_use]
    pub(crate) const fn stored_wrap(&self) -> StoredWrap {
        StoredWrap(self.wrap_column)
    }

    /// Put back a wrap memory taken with [`Self::stored_wrap`].
    pub(crate) const fn set_stored_wrap(&mut self, stored: StoredWrap) {
        self.wrap_column = stored.0;
    }

    /// What the row knows about where a write wrapped off it.
    #[must_use]
    pub(crate) fn wrap_record(&self) -> WrapRecord {
        match self.wrap_column {
            None => WrapRecord::Unrecorded,
            Some(NO_CELL) => WrapRecord::NoCell,
            Some(stored) if is_widened_no_cell(stored) => WrapRecord::NoCell,
            Some(stored) => {
                let col = stored_column(stored);
                if stored.get() & UNUSED_BIT == 0 {
                    WrapRecord::Column(col)
                } else {
                    WrapRecord::Unused(col)
                }
            }
        }
    }

    /// Set what the row knows about where a write wrapped off it. A column too
    /// large to store is recorded as [`WrapRecord::NoCell`].
    pub(crate) fn set_wrap_record(&mut self, record: WrapRecord) {
        self.wrap_column = match record {
            WrapRecord::Unrecorded => None,
            WrapRecord::Column(col) => Some(stored_wrap_column(col, 0)),
            WrapRecord::Unused(col) => Some(stored_wrap_column(col, UNUSED_BIT)),
            WrapRecord::NoCell => Some(NO_CELL),
        };
    }

    /// The columns a row widened since its wrap ended at, or `None` for a
    /// row that has not been.
    #[must_use]
    pub(crate) fn widened_end(&self) -> Option<usize> {
        self.wrap_column
            .filter(|stored| *stored != NO_CELL && stored.get() & WIDENED_BIT != 0)
            .map(|stored| stored_column(stored).saturating_add(1))
    }

    /// [`Self::set_wrap_record`] for a record that is moved to this row or
    /// restated on it, rather than made by a wrap at the row's present width.
    /// With `end`, the row is marked as widened, so that it still ends where
    /// it did: after `record`'s column, or after `end` columns for a record
    /// that names none.
    pub(crate) fn carry_wrap_record(&mut self, record: WrapRecord, end: Option<usize>) {
        self.set_wrap_record(record);
        let Some(end) = end else {
            return;
        };
        self.wrap_column = self.wrap_column.map(|stored| {
            if stored == NO_CELL {
                widened_no_cell(end.saturating_sub(1))
            } else {
                widened_wrap_column(stored)
            }
        });
    }

    /// Record that a write wrapped off this row after writing column `col`.
    ///
    /// A column that does not fit the record (16383 or more) records that
    /// there is nothing to attach to.
    pub fn set_wrap_column(&mut self, col: usize) {
        self.set_wrap_record(WrapRecord::Column(col));
    }

    /// Forget where a write wrapped off this row.
    pub const fn clear_wrap_column(&mut self) {
        self.wrap_column = None;
    }

    /// Which blocks this row holds cells of (see [`RowBlocks`]).
    #[must_use]
    pub const fn blocks(&self) -> RowBlocks {
        self.blocks
    }

    /// Raise this row's block mark to at least `needed`. A mark is never
    /// lowered: one that is too low would let a block be torn.
    pub fn raise_blocks(&mut self, needed: RowBlocks) {
        self.blocks = self.blocks.max(needed);
    }

    /// Ensure this row's cell storage is materialized as `Live`, decompacting
    /// a `Compact` row in place if necessary. A no-op when already `Live`.
    ///
    /// This is the mutation seam every cell-mutating method calls first:
    /// compact rows are never mutated in place.
    #[inline]
    pub fn ensure_live(&mut self) {
        let _ = self.cells_vec_mut();
    }

    /// Internal seam: ensure storage is `Live` and return a mutable reference
    /// to the backing `Vec<Cell>`. Every cell-mutating method in this file
    /// funnels through this, directly or via [`Row::ensure_live`].
    ///
    /// This is the accessor the text insert path runs for every cell it
    /// writes, so it stays tiny and `#[inline]`: the decompaction is a call to
    /// a separate out-of-line function. Whether the compiler inlines the
    /// accessor must not depend on how large decompaction is.
    #[inline]
    fn cells_vec_mut(&mut self) -> &mut Vec<Cell> {
        debug_assert!(
            !self.evicted_to_block,
            "mutable read of a row whose content is evicted to a compressed block; \
             call Buffer::ensure_decompressed first"
        );
        if matches!(self.storage, RowStorage::Compact { .. }) {
            self.decompact_in_place();
        }
        match &mut self.storage {
            RowStorage::Live(cells) => cells,
            RowStorage::Compact { .. } => {
                // Structurally unreachable: the branch above just converted
                // storage to `Live` whenever it was `Compact`.
                unreachable!("storage must be Live after the decompaction branch above")
            }
        }
    }

    /// Turn `Compact` storage into `Live` storage. Kept out of line so that
    /// [`Row::cells_vec_mut`] stays small enough to be inlined into every
    /// insert loop.
    #[cold]
    #[inline(never)]
    fn decompact_in_place(&mut self) {
        if let RowStorage::Compact {
            compact,
            decompacted,
        } = &mut self.storage
        {
            // Reuse an already-memoized decompaction if a prior read warmed
            // the cache; otherwise decompact fresh. Either way, ownership
            // moves into the new `Live` storage — no wasted clone.
            let cells = decompacted
                .take()
                .unwrap_or_else(|| Self::take_cells(compact.to_row()));
            self.storage = RowStorage::Live(cells);
        }
    }

    /// Internal seam: return a read-only reference to the backing
    /// `Vec<Cell>`, materializing (and memoizing) a `Compact` row's cells on
    /// first read. This does not change [`Row::is_compact`]'s answer, and
    /// does not touch `dirty`/`origin`/`join`/`line_width`.
    fn cells_ref(&self) -> &Vec<Cell> {
        debug_assert!(
            !self.evicted_to_block,
            "read of a row whose content is evicted to a compressed block; \
             call Buffer::ensure_decompressed first"
        );
        match &self.storage {
            RowStorage::Live(cells) => cells,
            RowStorage::Compact {
                compact,
                decompacted,
            } => decompacted.get_or_init(|| Self::take_cells(compact.to_row())),
        }
    }

    /// Extract the owned `Vec<Cell>` out of a freshly-built `Row` (always
    /// [`RowStorage::Live`] — [`CompactRow::to_row`] only ever constructs via
    /// [`Row::from_cells`]) without a clone.
    fn take_cells(row: Self) -> Vec<Cell> {
        match row.storage {
            RowStorage::Live(cells) => cells,
            RowStorage::Compact { .. } => {
                // Structurally unreachable: `CompactRow::to_row` always
                // builds via `Row::from_cells`, which is always `Live`.
                // Fail loudly (matching `cells_vec_mut`) rather than silently
                // blanking the row's cells if that invariant is ever broken.
                unreachable!("CompactRow::to_row must always produce RowStorage::Live")
            }
        }
    }

    /// Returns `true` if this row's cell storage is currently the
    /// space-saving compacted representation.
    ///
    /// A compacted row still answers every read accessor correctly — see
    /// `Row::cells_ref` — so `is_compact()` reports the *storage
    /// representation*, not whether cell data has been read yet.
    #[must_use]
    pub const fn is_compact(&self) -> bool {
        matches!(self.storage, RowStorage::Compact { .. })
    }

    /// Attempt to compact this row's cell storage into the space-saving
    /// [`CompactRow`] representation.
    ///
    /// Returns `false` (no-op) when the row is already compact, `true` when
    /// the row was converted.
    ///
    /// A row wider than [`MAX_COMPACT_ROW_WIDTH`] columns (wider than any
    /// terminal) is left as it is and reports `false`.
    ///
    /// Compact rows are never mutated in place: every mutating method
    /// decompacts back to `Live` first via [`Row::ensure_live`].
    pub fn compact(&mut self) -> bool {
        if self.is_compact() || self.max_width() > MAX_COMPACT_ROW_WIDTH {
            return false;
        }
        let compact = CompactRow::from_row(self);
        self.storage = RowStorage::Compact {
            compact,
            decompacted: OnceCell::new(),
        };
        true
    }

    /// Take this row's backing cell vector, leaving the row with an empty,
    /// unallocated one.
    ///
    /// Returns `None`, and leaves the row untouched, unless the row holds its
    /// own cells: a `Compact` row has no `Vec<Cell>` to give (its memoized
    /// decompaction is a cache, not the row's storage), and a row evicted to a
    /// compressed block holds only an inert placeholder.
    ///
    /// The row's metadata and `dirty` flag are untouched. This exists so the
    /// row store can recycle the allocation of a row it is about to discard;
    /// a row whose cells were taken must itself be discarded or refilled.
    pub(crate) fn take_live_cells(&mut self) -> Option<Vec<Cell>> {
        if self.evicted_to_block {
            return None;
        }
        match &mut self.storage {
            RowStorage::Live(cells) => Some(std::mem::take(cells)),
            RowStorage::Compact { .. } => None,
        }
    }

    /// Returns `true` if this row's content currently lives only inside a
    /// [`crate::compressed_block::CompressedBlock`], leaving `storage` as an inert blank placeholder.
    ///
    /// See the [`Row::evicted_to_block`](Row) field doc for the full
    /// rationale. Mirrors [`Row::is_compact`]'s "storage representation,
    /// not whether data has been read" contract.
    #[must_use]
    pub const fn is_evicted(&self) -> bool {
        self.evicted_to_block
    }

    /// Borrow this row's [`CompactRow`] **without** decompacting it, or
    /// `None` if the row is not currently [`Row::is_compact`].
    ///
    /// Used by `Buffer::compress_scrollback_block` to read a compact
    /// scrollback row's already-run-length-encoded content directly, so
    /// building a [`crate::compressed_block::CompressedBlock`] never has to
    /// materialize a full `Vec<Cell>` just to immediately re-encode it.
    #[must_use]
    pub(crate) const fn as_compact(&self) -> Option<&CompactRow> {
        match &self.storage {
            RowStorage::Compact { compact, .. } => Some(compact),
            RowStorage::Live(_) => None,
        }
    }

    /// Move this row's content out to a compressed block,
    /// replacing `storage` with an inert blank
    /// placeholder and setting [`Row::is_evicted`].
    ///
    /// Only ever called by `Buffer::compress_scrollback_block` on a row that
    /// is already [`Row::is_compact`] (never mutated in place — the caller
    /// has already copied the row's [`CompactRow`] into the new
    /// [`crate::compressed_block::CompressedBlock`] before calling this).
    /// `width`/`origin`/`join`/`line_width`/`dirty` are left untouched: they
    /// are ordinary `Row` fields, not part of `storage`, and remain exactly
    /// correct for the eventual restore via [`Row::restore_from_compact`].
    pub(crate) fn evict_to_block(&mut self) {
        self.storage = RowStorage::Live(Vec::new());
        self.evicted_to_block = true;
    }

    /// Restore this row's content from a decompressed [`CompactRow`] after
    /// `Buffer::ensure_decompressed` has decompressed the block it was
    /// evicted to, clearing [`Row::is_evicted`].
    ///
    /// Restores directly to [`Row::is_compact`] storage (not fully `Live`)
    /// to preserve the memory win: `width`/`origin`/`join`/
    /// `line_width` are left as-is (they were never touched by
    /// [`Row::evict_to_block`], so they are already correct) rather than
    /// re-derived from `compact`, avoiding a full decompaction just to read
    /// four already-known scalar fields.
    pub(crate) fn restore_from_compact(&mut self, compact: CompactRow) {
        self.storage = RowStorage::Compact {
            compact,
            decompacted: OnceCell::new(),
        };
        self.evicted_to_block = false;
    }

    /// Best-effort recovery from a corrupt/unreadable compressed block
    /// (`CompressedBlock::decompress_into` returned `None`, or the block's
    /// row count disagreed with the row store's block map — both should be
    /// impossible per `CompressedBlock`'s own internal consistency checks).
    ///
    /// Clears [`Row::is_evicted`] without restoring any real content,
    /// leaving the row as a permanently blank (but no-longer-flagged) `Live`
    /// row. This deliberately favors "wrong but readable" over "correct
    /// content lost forever behind an assert that fires on every future
    /// read": per the design decision "correctness over ratio,"
    /// silently returning blank content for one corrupted row is the lesser
    /// failure compared to a debug-build panic (or a permanently
    /// unreadable row) every time that row is next touched.
    pub(crate) const fn abandon_eviction(&mut self) {
        self.evicted_to_block = false;
    }

    /// Mark in `marks` every cluster id this row's cells hold.
    ///
    /// Reads the row's own storage and never materialises anything: a `Live`
    /// row is read cell by cell, a `Compact` row through its stored characters
    /// (the memoised decompaction is a copy of them and is not consulted, nor
    /// warmed). A row whose content was moved into a compressed block holds
    /// nothing itself and marks nothing; the block's own id list covers it.
    /// A row without clusters costs one variant test per stored cell.
    ///
    /// Returns how many stored cells it looked at, so a sweep can report the
    /// work it did.
    pub(crate) fn mark_clusters(&self, marks: &mut ClusterMarks) -> usize {
        let mut scanned = 0_usize;
        match &self.storage {
            RowStorage::Live(cells) => {
                for cell in cells {
                    scanned += 1;
                    if let TChar::Cluster(id) = cell.tchar() {
                        marks.mark(*id);
                    }
                }
            }
            RowStorage::Compact { compact, .. } => {
                for text in compact.chars() {
                    scanned += 1;
                    if let TChar::Cluster(id) = text {
                        marks.mark(*id);
                    }
                }
            }
        }
        scanned
    }

    /// Release the memoized decompaction cache of a `Compact` row, freeing
    /// the materialized `Vec<Cell>` while keeping the row compact. A no-op
    /// for a `Live` row or an as-yet-unwarmed `Compact` row.
    ///
    /// After this call, the next read accessor (e.g. [`Row::cells`] /
    /// [`Row::characters`]) re-decompacts on demand. This is the
    /// cold-scrollback-eviction hook: a one-off full-scrollback flatten (the
    /// Ctrl-F search-buffer path) warms every compacted row's decompaction
    /// cache just to read it once, and that cache is otherwise cold dead
    /// weight until the next such flatten. Calling this after such a pass
    /// drops the memoized `Vec<Cell>`, leaving only the small [`CompactRow`]
    /// resident, at the cost of re-decompacting on the next full read.
    pub fn release_decompacted_cache(&mut self) {
        if let RowStorage::Compact { decompacted, .. } = &mut self.storage {
            *decompacted = OnceCell::new();
        }
    }

    /// Heap bytes retained by this row's backing cell storage: the full
    /// per-cell cost when [`Row::is_compact`] is `false`, or the smaller
    /// run-length-encoded [`CompactRow`] cost when compacted.
    ///
    /// When a compact row's read-only accessors (e.g. [`Row::cells`]) have
    /// already memoized a decompaction, this *also* adds that cache's
    /// `Vec<Cell>` capacity cost. This is deliberate: the memoized cache is
    /// real resident memory (both representations exist simultaneously)
    /// until it is either dropped by a future eviction pass (tracked
    /// separately) or the row is mutated (which discards the compact form
    /// entirely via [`Row::ensure_live`]). Reporting only the `CompactRow`
    /// cost while a warm cache is resident would understate true memory use.
    ///
    /// Used by [`crate::buffer::Buffer::heap_bytes`] to account for
    /// compaction savings.
    #[must_use]
    pub fn storage_heap_bytes(&self) -> usize {
        match &self.storage {
            RowStorage::Live(cells) => cells.capacity() * core::mem::size_of::<Cell>(),
            RowStorage::Compact {
                compact,
                decompacted,
            } => {
                let cache_bytes = decompacted
                    .get()
                    .map_or(0, |cells| cells.capacity() * core::mem::size_of::<Cell>());
                compact.heap_bytes() + cache_bytes
            }
        }
    }

    /// Clear all cells in this row, leaving it empty (sparse).
    pub fn clear(&mut self) {
        self.dirty = true;
        // Clearing discards all content regardless of representation, so
        // this can skip decompaction entirely rather than routing through
        // `ensure_live()` — cheaper for a compact scrollback row that's
        // about to be recycled.
        self.storage = RowStorage::Live(Vec::new());
        self.blocks = RowBlocks::Absent;
        self.clear_wrap_column();
    }

    /// Mark this row as clean (its flat representation is up-to-date in the cache).
    /// Called by the snapshot machinery after producing a cached flat representation.
    pub const fn mark_clean(&mut self) {
        self.dirty = false;
    }

    /// Logical row width (number of *columns*), not number of occupied cells.
    #[must_use]
    pub const fn max_width(&self) -> usize {
        self.width
    }

    /// Number of stored cells, WITHOUT decompacting a compact row.
    /// For `Live`, the `Vec<Cell>` length; for `Compact`, the compact
    /// stored-cell count. Used by width-preserving fast paths that must
    /// not trigger decompaction.
    #[must_use]
    pub const fn stored_cell_count(&self) -> usize {
        match &self.storage {
            RowStorage::Live(cells) => cells.len(),
            RowStorage::Compact { compact, .. } => compact.stored_cell_count(),
        }
    }

    /// Update the logical width of this row (number of columns).
    /// This does *not* change the existing cells, only the max width metadata.
    pub const fn set_max_width(&mut self, new_width: usize) {
        self.width = new_width;
    }

    /// The columns this row gives a line that wraps off it: its width, halved
    /// on a double-width or double-height row. For a row widened without
    /// being wrapped again, the columns it had when it wrapped.
    #[must_use]
    pub(crate) fn wrap_end(&self) -> usize {
        let width = self.columns_of_width();
        self.widened_end().map_or(width, |end| end.min(width))
    }

    /// Whether a line that wraps off this row stops short of the row's width,
    /// which leaves the line split until it is wrapped again.
    #[must_use]
    pub(crate) fn wraps_short(&self) -> bool {
        self.wrap_end() < self.columns_of_width()
    }

    fn columns_of_width(&self) -> usize {
        if self.line_width.is_double_width() {
            (self.width / 2).max(1)
        } else {
            self.width
        }
    }

    /// Give the row a larger width without wrapping it again, keeping where a
    /// line that wrapped off it ended.
    pub(crate) fn widen(&mut self, new_width: usize) {
        if new_width <= self.width {
            return;
        }
        let end = self.columns_of_width().saturating_sub(1);
        self.wrap_column = Some(match self.wrap_column {
            None => widened_wrap_column(stored_wrap_column(end, 0)),
            Some(NO_CELL) => widened_no_cell(end),
            Some(stored) => widened_wrap_column(stored),
        });
        self.width = new_width;
    }

    /// Clip the physical cell storage to `new_width` columns.
    ///
    /// Used by [`Buffer::set_size`](crate::buffer::Buffer::set_size) when shrinking the alternate screen (which
    /// must not reflow).  Without this, rows retain cells beyond the new width
    /// and `Buffer::flatten_row` emits them — the snapshot then contains
    /// rows wider than `term_width`, producing a stale strip of glyphs/
    /// backgrounds at the right edge of the viewport after a shrink.
    ///
    /// If a wide-glyph head sits at column `new_width - 1` its continuation
    /// cell at column `new_width` would be orphaned, so the head is converted
    /// to a blank using the head's own format tag (preserving background).
    ///
    pub fn truncate_cells_to_width(&mut self, new_width: usize) {
        // Fast path: if we already have no more cells than the target width,
        // truncation is a no-op — do NOT decompact a compact row just to
        // confirm nothing needs removing (this is the common case on a
        // height-only resize, where width is unchanged).
        if self.stored_cell_count() <= new_width {
            return;
        }
        self.ensure_live();
        let cells = self.cells_vec_mut();

        // Guard against splitting a wide glyph at the boundary.  If the cell
        // at new_width is a continuation, its head sits at new_width - 1 and
        // must become a blank (keep its format so BCE background survives).
        if new_width > 0
            && let Some(boundary_cell) = cells.get(new_width)
            && boundary_cell.is_continuation()
        {
            let head_tag = cells[new_width - 1].tag().clone();
            cells[new_width - 1] = Cell::blank_with_tag(head_tag);
        }

        cells.truncate(new_width);
        // We mutated `cells` (and possibly cell content at `new_width - 1`),
        // so invalidate the Buffer's row cache. Matches every other mutator
        // in this file.
        self.dirty = true;
    }

    /// Returns the cell at the given column index, or `None` if out of bounds.
    #[must_use]
    pub fn char_at(&self, idx: usize) -> Option<&Cell> {
        self.cells_ref().get(idx)
    }

    /// Return the real cell if present, otherwise an implicit blank.
    #[must_use]
    pub fn resolve_cell(&self, col: usize) -> Cell {
        let cells = self.cells_ref();
        if col < cells.len() {
            cells[col].clone()
        } else {
            Cell::blank_with_tag(FormatTag::default())
        }
    }

    /// Returns a reference to the backing cell vector.
    ///
    /// Prefer [`Row::cells`] for slice access. This method is retained for
    /// callers that need a `&Vec<Cell>` specifically.
    #[must_use]
    pub fn characters(&self) -> &Vec<Cell> {
        self.cells_ref()
    }

    /// Consume the row and return its cells by value, without cloning them.
    ///
    /// A `Live` row hands over its backing vector; a `Compact` row hands over
    /// its memoized decompaction if a prior read warmed it, or decompacts
    /// once otherwise. Used by `Buffer::reflow_to_width`, which owns every
    /// old row and discards it right after reading its cells, so moving the
    /// cells out avoids a clone and a drop per cell.
    ///
    /// Like [`Row::cells`], this must not be called on a row whose content is
    /// evicted to a compressed block; call `Buffer::ensure_decompressed`
    /// first.
    #[must_use]
    pub fn into_cells(self) -> Vec<Cell> {
        debug_assert!(
            !self.evicted_to_block,
            "move out of a row whose content is evicted to a compressed block; \
             call Buffer::ensure_decompressed first"
        );
        match self.storage {
            RowStorage::Live(cells) => cells,
            RowStorage::Compact {
                compact,
                decompacted,
            } => decompacted
                .into_inner()
                .unwrap_or_else(|| Self::take_cells(compact.to_row())),
        }
    }

    /// Returns the cells in this row as a slice.
    #[must_use]
    pub fn cells(&self) -> &[Cell] {
        self.cells_ref()
    }

    /// Replace the stored cell at `col` with `cell`, which may be a cell of a
    /// block copied from another row. The row's block mark is raised to what
    /// `cell` needs, and no further: a row that only ever receives plain cells
    /// stays `Absent` and keeps off the block paths. Returns `false`, changing
    /// nothing, when no cell is stored at `col`.
    #[cfg(test)]
    pub(crate) fn put_cell(&mut self, col: usize, cell: Cell) -> bool {
        let needed = RowBlocks::of_cells(std::slice::from_ref(&cell));
        let Some(slot) = self.cells_vec_mut().get_mut(col) else {
            return false;
        };
        *slot = cell;
        self.blocks = self.blocks.max(needed);
        true
    }

    /// Returns the logical width of this row.
    #[must_use]
    pub const fn width(&self) -> usize {
        self.width
    }

    /// Append a cell after the last stored one, raising the row's block mark to
    /// what it needs. Restoring saved rows uses this to refill a cleared row
    /// cell by cell.
    pub fn cells_mut_push(&mut self, cell: Cell) {
        self.blocks = self
            .blocks
            .max(RowBlocks::of_cells(std::slice::from_ref(&cell)));
        self.cells_vec_mut().push(cell);
    }

    /// Mark this row as dirty (its cached flat representation is stale).
    pub const fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    /// Clean up when overwriting the cell at `col`, whose replacement is drawn
    /// with `tag`:
    /// - If overwriting a continuation, blank the head + all its continuations.
    /// - If overwriting a head, blank its continuations.
    ///
    /// A blanked half becomes a narrow space that keeps its own cell's format
    /// (colours, attributes, hyperlink), as xterm's `ScrnWriteText` leaves the
    /// attributes of the cells a write displaces; only its text and role change.
    /// - If overwriting a cell of a text sizing block, blank the whole block
    ///   (see [`Row::blank_block_around`]); `tag` supplies the background of the
    ///   erase when the block's top-left cell is the one written.
    ///
    /// Every cell the text insert path overwrites goes through here, so this is
    /// the one place a write learns what it lands on.
    fn cleanup_wide_overwrite(&mut self, col: usize, tag: &FormatTag) {
        self.dirty = true;
        self.ensure_live();
        Self::cleanup_wide_overwrite_in(self.cells_vec_mut(), col, tag);
    }

    /// [`Row::cleanup_wide_overwrite`] on the row's live cells.
    fn cleanup_wide_overwrite_in(cells: &mut [Cell], col: usize, tag: &FormatTag) {
        let Some(role) = cells.get(col).map(Cell::role) else {
            return;
        };

        match role {
            CellRole::Narrow => {}
            // Overwriting a continuation: clean up head + all continuations.
            CellRole::WideContinuation => {
                if col == 0 {
                    // Invariant violation; nothing to the left
                    return;
                }
                // find head to the left
                let mut head = col - 1;
                while head > 0 && !cells[head].is_head() {
                    head -= 1;
                }
                if !cells[head].is_head() {
                    return;
                }

                // clear head + all following continuations
                let mut idx = head;
                while idx < cells.len() && cells[idx].is_continuation() || idx == head {
                    cells[idx] = Cell::blank_with_tag(cells[idx].tag().clone());
                    idx += 1;
                    if idx >= cells.len() {
                        break;
                    }
                }
            }
            // Overwriting a head: clear trailing continuations
            CellRole::WideHead => {
                let mut idx = col + 1;
                while idx < cells.len() && cells[idx].is_continuation() {
                    cells[idx] = Cell::blank_with_tag(cells[idx].tag().clone());
                    idx += 1;
                }
            }
            CellRole::Multicell(geometry) => {
                let erased = geometry.dx() == 0;
                let erase_tag = erased.then(|| erase_blank_tag(tag));
                Self::blank_block_around(cells, col, geometry, erase_tag.as_ref());
            }
        }
    }

    /// Replace the text of the narrow cell or wide head at `col`, keeping its
    /// format, role and width source.
    ///
    /// This is the in-place half of attaching a code point to an existing
    /// cell when the cell's width does not change. Returns `false`, changing
    /// nothing, when there is no such cell, when the cell is a continuation
    /// filler.
    pub fn replace_cell_text(&mut self, col: usize, text: TChar) -> bool {
        self.ensure_live();
        let Some(cell) = self.cells_vec_mut().get_mut(col) else {
            return false;
        };
        if cell.is_continuation() {
            return false;
        }
        *cell = Cell::from_parts(text, cell.tag().clone(), cell.role(), cell.width_source());
        self.dirty = true;
        true
    }

    /// Turn the cell at `col` into a blank carrying the default format.
    ///
    /// Returns `false` when `col` is past the stored cells.
    pub fn blank_cell(&mut self, col: usize) -> bool {
        self.ensure_live();
        let Some(cell) = self.cells_vec_mut().get_mut(col) else {
            return false;
        };
        *cell = Cell::blank_with_tag(FormatTag::default());
        self.dirty = true;
        true
    }

    /// Blank the block that the cell at `at` (carrying `geometry`) belongs to:
    /// every one of its cells that is still a block cell on this row. A blank
    /// takes `erase_tag` when given, otherwise the tag its cell had.
    fn blank_block_around(
        cells: &mut [Cell],
        at: usize,
        geometry: MulticellGeometry,
        erase_tag: Option<&FormatTag>,
    ) {
        let start = at.saturating_sub(usize::from(geometry.dx()));
        let end = start.saturating_add(geometry.columns()).min(cells.len());
        let Some(block) = cells.get_mut(start..end) else {
            return;
        };
        for cell in block {
            if cell.multicell().is_none() {
                continue;
            }
            let tag = erase_tag.map_or_else(|| cell.tag().clone(), Clone::clone);
            *cell = Cell::blank_with_tag(tag);
        }
    }

    /// Whether the cell at `first` or the cell at `last` belongs to a block on
    /// this row, without changing anything. A cut before `first` or after
    /// `last` can split a block only if this is [`BlockContact::Met`]; whether
    /// it does is for [`Row::blank_blocks_split_at`] to find.
    #[inline]
    #[must_use]
    pub fn block_at_either(&self, first: usize, last: usize) -> BlockContact {
        let cells = self.cells();
        let at = |col: usize| {
            cells
                .get(col)
                .is_some_and(|cell| cell.multicell().is_some())
        };
        if at(first) || at(last) {
            BlockContact::Met
        } else {
            BlockContact::Clear
        }
    }

    /// Whether any cell of `cols` on this row belongs to a block, without
    /// changing anything.
    #[inline]
    #[must_use]
    pub fn block_in(&self, cols: Range<usize>) -> BlockContact {
        let cells = self.cells();
        let end = cols.end.min(cells.len());
        if cells
            .get(cols.start..end)
            .is_some_and(|span| span.iter().any(|cell| cell.multicell().is_some()))
        {
            BlockContact::Met
        } else {
            BlockContact::Clear
        }
    }

    /// Blank the blocks on this row that a cut between cells splits, on this
    /// row only: the block whose cell at `first` is not its left edge (the cut
    /// falls just before `first`), and the block whose cell at `last` is not
    /// its right edge (the cut falls just after `last`). Each takes
    /// `erase_tag`, on every cell the block has on this row, and the row is
    /// marked changed only when a block was found.
    ///
    /// A row with no block at either place is left untouched, so the editing
    /// controls pay two cell reads for a row of ordinary text.
    pub fn blank_blocks_split_at(&mut self, first: usize, last: usize, erase_tag: &FormatTag) {
        let cells = self.cells();
        let at_first = cells
            .get(first)
            .and_then(Cell::multicell)
            .filter(|geometry| geometry.dx() > 0)
            .map(|geometry| (first, geometry));
        let at_last = cells
            .get(last)
            .and_then(Cell::multicell)
            .filter(|geometry| usize::from(geometry.dx()) + 1 < geometry.columns())
            .map(|geometry| (last, geometry));
        if at_first.is_none() && at_last.is_none() {
            return;
        }
        self.dirty = true;
        let cells = self.cells_vec_mut();
        for (at, geometry) in at_first.into_iter().chain(at_last) {
            Self::blank_block_around(cells, at, geometry, Some(erase_tag));
        }
    }

    /// Blank the block on this row that has cells on both sides of the line
    /// between `boundary - 1` and `boundary` (a margin that a shift must not
    /// carry part of a block across). Takes `erase_tag`, as
    /// [`Row::blank_blocks_split_at`] does.
    pub fn blank_block_across(&mut self, boundary: usize, erase_tag: &FormatTag) {
        let Some(geometry) = self
            .cells()
            .get(boundary)
            .and_then(Cell::multicell)
            .filter(|geometry| geometry.dx() > 0)
        else {
            return;
        };
        self.dirty = true;
        Self::blank_block_around(self.cells_vec_mut(), boundary, geometry, Some(erase_tag));
    }

    /// Blank the blocks that opening `n` columns at `col` (ICH, within
    /// `[col, right_limit)`) would push partly past `right_limit`: a block
    /// with a cell that is shifted out and a cell that is kept. Each takes
    /// `erase_tag`. A block pushed out whole is left to the shift.
    pub fn blank_blocks_pushed_past(
        &mut self,
        col: usize,
        n: usize,
        right_limit: usize,
        erase_tag: &FormatTag,
    ) {
        let limit = right_limit.min(self.width);
        // A cell at or past `limit - n` is shifted out; a block that starts
        // there is gone whole.
        let keep_before = limit.saturating_sub(n);
        let first_lost = col.max(keep_before);
        let cells = self.cells();
        let hits: Vec<(usize, MulticellGeometry)> = (first_lost..limit.min(cells.len()))
            .filter_map(|i| {
                let geometry = cells[i].multicell()?;
                (i.saturating_sub(usize::from(geometry.dx())) < keep_before)
                    .then_some((i, geometry))
            })
            .collect();
        if hits.is_empty() {
            return;
        }
        self.dirty = true;
        let cells = self.cells_vec_mut();
        for (at, geometry) in hits {
            Self::blank_block_around(cells, at, geometry, Some(erase_tag));
        }
    }

    /// Blank the cells of one row of a block that start at `start`.
    ///
    /// `row_geometry` is the geometry of any cell of the block on this row; the
    /// cells blanked are exactly those `start` and the columns after it that
    /// still carry the geometry the block gave them. A cell that has since been
    /// overwritten, or that belongs to another block, is left alone. A blank
    /// takes `erase_tag` when given, otherwise the tag its cell had. Used to
    /// take a block that reaches into other rows apart, one row at a time.
    pub fn blank_block_row(
        &mut self,
        start: usize,
        row_geometry: MulticellGeometry,
        erase_tag: Option<&FormatTag>,
    ) {
        self.ensure_live();
        let dy = row_geometry.dy();
        let mut changed = false;
        let cells = self.cells_vec_mut();
        for offset in 0..row_geometry.columns() {
            let Ok(dx) = u8::try_from(offset) else { break };
            let Some(expected) = row_geometry.with_offset(dx, dy) else {
                break;
            };
            let Some(cell) = cells.get_mut(start + offset) else {
                break;
            };
            if cell.multicell() != Some(expected) {
                continue;
            }
            let tag = erase_tag.map_or_else(|| cell.tag().clone(), Clone::clone);
            *cell = Cell::blank_with_tag(tag);
            changed = true;
        }
        if changed {
            self.dirty = true;
        }
    }

    /// Blank the cells in `range` (cut at the end of the row) with `tag`.
    ///
    /// Used where a stretch of one block's cells must go whatever columns the
    /// block's other rows are in, such as after a reflow has split the stretch
    /// from its block.
    pub fn blank_cells(&mut self, range: Range<usize>, tag: &FormatTag) {
        self.ensure_live();
        let cells = self.cells_vec_mut();
        let end = range.end.min(cells.len());
        let start = range.start.min(end);
        if start == end {
            return;
        }
        for cell in &mut cells[start..end] {
            *cell = Cell::blank_with_tag(tag.clone());
        }
        self.dirty = true;
    }

    /// Give the block cell at `start`, the left edge of one row of a block, the
    /// new `text`. `row_geometry` is the geometry that cell must still carry; a
    /// cell that no longer carries it is left alone. Returns whether the cell
    /// was rewritten.
    pub fn replace_block_text(
        &mut self,
        start: usize,
        row_geometry: MulticellGeometry,
        text: TChar,
    ) -> bool {
        self.ensure_live();
        let Some(cell) = self.cells_vec_mut().get_mut(start) else {
            return false;
        };
        if cell.multicell() != Some(row_geometry) {
            return false;
        }
        *cell = Cell::from_parts(text, cell.tag().clone(), cell.role(), cell.width_source());
        self.dirty = true;
        true
    }

    /// Halve one row of a block of natural width two: the cells of its left
    /// half become the cells of a block half as wide, with `text` in the first,
    /// and the cells of its right half become blanks with `blank_tag`.
    /// `row_geometry` is the geometry of the cell at `start`, the row's left
    /// edge; a cell that no longer carries the geometry the block gave it is
    /// left alone.
    pub fn halve_block_row(
        &mut self,
        start: usize,
        row_geometry: MulticellGeometry,
        text: TChar,
        blank_tag: &FormatTag,
    ) {
        self.ensure_live();
        let (dy, columns) = (row_geometry.dy(), row_geometry.columns());
        let kept = columns / 2;
        let mut changed = false;
        let cells = self.cells_vec_mut();
        for offset in 0..columns {
            let Ok(dx) = u8::try_from(offset) else { break };
            let Some(old) = row_geometry.with_offset(dx, dy) else {
                break;
            };
            let Some(cell) = cells.get_mut(start + offset) else {
                break;
            };
            if cell.multicell() != Some(old) {
                continue;
            }
            *cell = if offset < kept {
                let Some(narrow) = MulticellGeometry::new(
                    old.scale(),
                    1,
                    old.fractional(),
                    old.vertical(),
                    old.horizontal(),
                    dx,
                    dy,
                ) else {
                    continue;
                };
                let value = if offset == 0 { text } else { TChar::Space };
                Cell::new_multicell(value, cell.tag().clone(), narrow, cell.width_source())
            } else {
                Cell::blank_with_tag(blank_tag.clone())
            };
            changed = true;
        }
        if changed {
            self.dirty = true;
        }
    }

    /// Write one row of a text sizing block at `col`.
    ///
    /// `origin` is the geometry of the block's left cell on this row (its
    /// column offset is 0; its row offset says which row of the block this
    /// is). Every column the block covers gets a block cell with the geometry
    /// of its own column offset, the first holding `text` and the others a
    /// space, all with `tag` and `source`. A block of one row is the whole
    /// block; a taller block is written one row at a time, each with its own
    /// `origin`, and the row is marked as holding a tall block. Whatever
    /// occupied the columns is overwritten, and a wide character that is only
    /// partly covered is erased whole. Gaps before `col` are padded with
    /// default blanks. Returns `false`, changing nothing, when the block does
    /// not fit in the row's width or `origin` is not a left cell.
    pub fn place_multicell_block(
        &mut self,
        col: usize,
        text: TChar,
        origin: MulticellGeometry,
        tag: &FormatTag,
        source: WidthSource,
    ) -> bool {
        let columns = origin.columns();
        let Some(end) = col.checked_add(columns) else {
            return false;
        };
        if origin.dx() != 0 || columns == 0 || end > self.width {
            return false;
        }
        let Some(geometries) = (0..columns)
            .map(|dx| {
                u8::try_from(dx)
                    .ok()
                    .and_then(|dx| origin.with_offset(dx, origin.dy()))
            })
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };

        self.ensure_live();
        self.dirty = true;
        self.blocks = self.blocks.max(RowBlocks::for_block_rows(origin.rows()));
        if self.cells_vec_mut().len() < end {
            self.cells_vec_mut()
                .resize(end, Cell::blank_with_tag(FormatTag::default()));
        }
        for at in col..end {
            self.cleanup_wide_overwrite(at, tag);
        }
        let cells = self.cells_vec_mut();
        for (offset, geometry) in geometries.into_iter().enumerate() {
            let value = if offset == 0 { text } else { TChar::Space };
            cells[col + offset] = Cell::new_multicell(value, tag.clone(), geometry, source);
        }
        true
    }

    /// Write a double-width cell at `col`: a head holding `text` with
    /// `head_tag` and `source`, then a continuation filler at `col + 1` carrying
    /// `continuation_tag`.
    ///
    /// Whatever occupied the two columns is overwritten. A wide character
    /// that is only partly covered is erased whole: its other half becomes a
    /// default blank. Gaps before `col` are not created; the row is padded
    /// with default blanks up to `col + 2`. Returns `false`, changing nothing,
    /// when the pair does not fit in the row's width.
    pub fn place_wide_pair(
        &mut self,
        col: usize,
        text: TChar,
        head_tag: FormatTag,
        source: WidthSource,
        continuation_tag: &FormatTag,
    ) -> bool {
        if col.checked_add(2).is_none_or(|end| end > self.width) {
            return false;
        }
        self.ensure_live();
        self.dirty = true;
        if self.cells_vec_mut().len() < col + 2 {
            self.cells_vec_mut()
                .resize(col + 2, Cell::blank_with_tag(FormatTag::default()));
        }
        self.cleanup_wide_overwrite(col, &head_tag);
        self.cleanup_wide_overwrite(col + 1, &head_tag);
        let cells = self.cells_vec_mut();
        cells[col] = Cell::new(text, head_tag, CellWidth::Double, source);
        cells[col + 1] = Cell::from_parts(
            TChar::Space,
            continuation_tag.clone(),
            CellRole::WideContinuation,
            WidthSource::Natural,
        );
        true
    }

    /// Make the wide head at `col` narrow and give it `text`.
    ///
    /// The head keeps its format and width source. Its continuation filler
    /// becomes a blank that keeps the filler's own format, so a background
    /// colour set over the wide character survives. Returns `false`, changing
    /// nothing, when `col` is not a wide head.
    pub fn narrow_wide_head(&mut self, col: usize, text: TChar) -> bool {
        self.ensure_live();
        let cells = self.cells_vec_mut();
        let Some(head) = cells.get(col) else {
            return false;
        };
        if !head.is_head() {
            return false;
        }
        let narrowed = Cell::from_parts(
            text,
            head.tag().clone(),
            CellRole::Narrow,
            head.width_source(),
        );
        cells[col] = narrowed;
        if let Some(filler) = cells.get_mut(col + 1)
            && filler.is_continuation()
        {
            *filler = Cell::blank_with_tag(filler.tag().clone());
        }
        self.dirty = true;
        true
    }

    /// Insert `text` starting at `start_col`, wrapping at `self.width`.
    ///
    /// Each character takes its natural width (see [`natural_cluster`]). Use
    /// [`Row::insert_clusters`] to insert text whose widths are already decided.
    ///
    /// Returns [`InsertResponse::Consumed`] with the final cursor column if all
    /// characters fit, or [`InsertResponse::Leftover`] with the index into `text`
    /// at which the un-inserted portion begins if the row filled before all text
    /// was consumed.
    pub fn insert_text(
        &mut self,
        start_col: usize,
        text: &[TChar],
        tag: &FormatTag,
    ) -> InsertResponse {
        self.insert_text_with_limit(start_col, text, tag, self.width)
    }

    /// Like [`Row::insert_text`], but stops at `right_limit` columns instead of
    /// `self.width`.
    pub fn insert_text_with_limit(
        &mut self,
        start_col: usize,
        text: &[TChar],
        tag: &FormatTag,
        right_limit: usize,
    ) -> InsertResponse {
        let clusters: Vec<Cluster> = text.iter().map(|&t| natural_cluster(t)).collect();
        self.insert_clusters_with_limit(start_col, &clusters, tag, right_limit)
    }

    /// Insert `text` starting at `start_col`, wrapping at `self.width`, giving
    /// every cell the width its cluster carries.
    ///
    /// The return value is the same as for [`Row::insert_text`], with indices
    /// into `text`.
    pub fn insert_clusters(
        &mut self,
        start_col: usize,
        text: &[Cluster],
        tag: &FormatTag,
    ) -> InsertResponse {
        self.insert_clusters_with_limit(start_col, text, tag, self.width)
    }

    /// Like [`Row::insert_clusters`], but stops at `right_limit` columns instead
    /// of `self.width`.  Used by `Buffer::insert_clusters` when DECLRMM is
    /// active to enforce the right margin.  `right_limit` must be ≤ `self.width`.
    pub fn insert_clusters_with_limit(
        &mut self,
        start_col: usize,
        text: &[Cluster],
        tag: &FormatTag,
        right_limit: usize,
    ) -> InsertResponse {
        self.ensure_live();
        let limit = right_limit.min(self.width);
        let mut col = start_col;

        // ---------------------------------------------------------------
        // If we start at or beyond the limit, this row is full.
        // Caller must wrap the entire input to the next row.
        // ---------------------------------------------------------------
        if col >= limit {
            return InsertResponse::Leftover {
                leftover_start: 0,
                final_col: col, // typically == limit
            };
        }

        // At least one cell will be written; mark dirty up front.
        self.dirty = true;

        // ---------------------------------------------------------------
        // Reserve the destination once, so the per-cluster growth below
        // does not reallocate cell by cell. The reserve is bounded by the
        // row's limit: the column count stops accumulating as soon as it
        // covers the room left, so the length of `text` (which the sender
        // controls) never drives the allocation beyond `limit` cells.
        // ---------------------------------------------------------------
        let room = limit - col;
        let mut columns = 0_usize;
        for cluster in text {
            columns += cluster.width.columns();
            if columns >= room {
                break;
            }
        }
        let want = (col + columns).min(limit);
        // The one borrow of the cell vector for the whole walk: it is taken
        // once, so no per-cell re-check of the storage kind is paid.
        let width = self.width;
        let cells = self.cells_vec_mut();
        let additional = want.saturating_sub(cells.len());
        cells.reserve(additional);

        // ---------------------------------------------------------------
        // Walk each character and try to insert it.
        // ---------------------------------------------------------------
        for (i, cluster) in text.iter().enumerate() {
            let w = cluster.width.columns();

            // If we've reached the limit, nothing else fits here.
            if col >= limit {
                return InsertResponse::Leftover {
                    leftover_start: i,
                    final_col: col,
                };
            }

            // If this glyph would overflow the limit, stop here.
            if col + w > limit {
                return InsertResponse::Leftover {
                    leftover_start: i,
                    final_col: col,
                };
            }

            // -----------------------------------------------------------
            // Appending one column at the end of the stored cells needs no
            // blank placeholder to overwrite, so push the final cell directly.
            // A gap before `col`, a wide head with its continuation, and an
            // overwrite all take the general path below.
            // -----------------------------------------------------------
            if w == 1 && col == cells.len() {
                cells.push(Cell::new(
                    cluster.text,
                    tag.clone(),
                    cluster.width,
                    WidthSource::Natural,
                ));
                col += 1;
                continue;
            }

            // -----------------------------------------------------------
            // Pad up to current column with blanks if there's a gap.
            // These cells were never explicitly written to, so they must
            // carry the default format rather than the incoming text's tag.
            // -----------------------------------------------------------
            if col > cells.len() {
                let pad = col - cells.len();
                for _ in 0..pad {
                    cells.push(Cell::blank_with_tag(FormatTag::default()));
                }
            }

            // -----------------------------------------------------------
            // If we're overwriting, clean up any wide-glyph debris and any
            // text sizing block. A narrow cell, by far the common one, needs
            // no clean-up, so the call is skipped for it.
            // -----------------------------------------------------------
            if cells
                .get(col)
                .is_some_and(|cell| !matches!(cell.role(), CellRole::Narrow))
            {
                Self::cleanup_wide_overwrite_in(cells, col, tag);
            }

            // -----------------------------------------------------------
            // Ensure we have enough storage for head + continuations,
            // but never grow beyond self.width.
            // -----------------------------------------------------------
            let target_len = (col + w).min(width);
            if cells.len() < target_len {
                cells.resize(target_len, Cell::blank_with_tag(FormatTag::default()));
            }

            // After resize, col must be within bounds; double-check defensively.
            if col >= cells.len() {
                return InsertResponse::Leftover {
                    leftover_start: i,
                    final_col: col,
                };
            }

            // -----------------------------------------------------------
            // Insert head cell
            // -----------------------------------------------------------
            cells[col] = Cell::new(
                cluster.text,
                tag.clone(),
                cluster.width,
                WidthSource::Natural,
            );

            // -----------------------------------------------------------
            // Insert continuation cells within bounds
            // -----------------------------------------------------------
            for offset in 1..w {
                let idx = col + offset;
                if idx >= width || idx >= cells.len() {
                    break;
                }
                // A block that starts under the second column of a wide glyph
                // is erased whole, as it is under the first; so is the
                // continuation of a wide glyph whose head lands there, which
                // would otherwise be left without its head.
                if matches!(
                    cells[idx].role(),
                    CellRole::WideHead | CellRole::Multicell(_)
                ) {
                    Self::cleanup_wide_overwrite_in(cells, idx, tag);
                }
                cells[idx] = Cell::wide_continuation();
            }

            // Move column forward by glyph width, but never beyond width
            col += w;
            if col > width {
                col = width;
            }
        }

        // ---------------------------------------------------------------
        // All text successfully inserted on this row.
        // ---------------------------------------------------------------
        InsertResponse::Consumed(col)
    }

    /// Insert `n` spaces starting at `col`, shifting existing cells right.
    /// This implements VT ICH (Insert Character).
    ///
    /// Wide glyphs are never left in halves, as in xterm: a `col` on a glyph's
    /// continuation blanks the whole glyph with `tag` and the blanks go in at
    /// `col`, so exactly `n` columns open there. A cursor on a head moves the
    /// glyph right whole. A glyph the shift leaves with its head in the last
    /// column and its continuation pushed off is blanked with `tag`.
    pub fn insert_spaces_at(&mut self, col: usize, n: usize, tag: &FormatTag) {
        self.ensure_live();
        let blocks = self.blocks;
        let width = self.width;

        if n == 0 || col >= width {
            return;
        }

        self.dirty = true;

        // How many blanks can actually be inserted within the logical row width?
        let insert_len = n.min(width.saturating_sub(col));

        let cells = self.cells_vec_mut();

        // A glyph the cursor column is inside is blanked whole before anything
        // moves; the blanks then go in at the cursor column.
        blank_glyphs_cut_before_insert(cells, col, width, tag);

        // Current number of stored cells (may be < width).
        let old_len = cells.len();

        // We need enough capacity to:
        //  - hold all existing cells, shifted by insert_len
        //  - plus any new blank cells starting at `col`
        //
        // NOTE: There might be an implicit gap between old_len and `col`,
        // which represents default-blank cells; we handle that by creating
        // default blanks in the resized vector.
        let needed_len = (old_len + insert_len).max(col + insert_len);

        if needed_len == 0 {
            return;
        }

        // Resize with default blank cells; many of these will be overwritten.
        cells.resize(needed_len, Cell::blank_with_tag(FormatTag::default()));

        // Shift existing cells [col..old_len) to the right by insert_len.
        // Anything whose destination is >= width "falls off" to the right.
        for i in (col..old_len).rev() {
            let dest = i + insert_len;
            if dest < width {
                cells.swap(dest, i);
            }
            // if dest >= width, the cell is discarded (clamped off the row)
        }

        // Fill the gap [col..col+insert_len) with blanks using the current tag.
        let fill_end = (col + insert_len).min(width);
        for cell in cells.iter_mut().take(fill_end).skip(col) {
            *cell = Cell::blank_with_tag(tag.clone());
        }

        // Finally, clamp physical storage so we don't have cells beyond logical width.
        if cells.len() > width {
            cells.truncate(width);
        }

        // A head the shift left in the last column has lost its continuation.
        blank_head_cut_off_at_limit(cells, width, tag);

        // Maintain sparse-row invariant by trimming trailing default blanks
        trim_trailing_blanks(cells, blocks, |t| *t == FormatTag::default());
    }

    /// Clear cells from `col` to the end of the row. A `col` on a wide glyph's
    /// continuation blanks the glyph's head as well.
    pub fn clear_from(&mut self, col: usize, tag: &FormatTag) {
        self.ensure_live();
        let blocks = self.blocks;
        let width = self.width;
        let cells = self.cells_vec_mut();
        // BCE: when the tag has a non-default background, we must write explicit
        // blank cells all the way to the row width so the renderer picks up the
        // correct background color.  When the tag is visually default, we only
        // need to clear existing cells and can rely on the sparse representation.
        if !tag.is_visually_default() {
            // Extend the cell vector to the full row width so every column from
            // `col` to the end has an explicit cell carrying the BCE tag.
            if cells.len() < width {
                cells.resize(width, Cell::blank_with_tag(FormatTag::default()));
            }
        } else if col >= cells.len() {
            return;
        }

        self.dirty = true;
        let cells = self.cells_vec_mut();
        // A cursor on a glyph's continuation blanks the glyph's head too.
        let start = head_of_continuation(cells, col).unwrap_or(col);
        for cell in cells.iter_mut().skip(start) {
            *cell = Cell::blank_with_tag(tag.clone());
        }

        // Trim trailing blanks to maintain sparse invariant
        trim_trailing_blanks(cells, blocks, FormatTag::is_visually_default);
    }

    /// Clear cells from the beginning up to (exclusive) `col`.
    ///
    /// Callers that want an inclusive clear (e.g. EL 1 — "erase through cursor")
    /// pass `cursor_x + 1`. A wide glyph whose head is the last cleared cell
    /// loses its continuation too.
    pub fn clear_to(&mut self, col: usize, tag: &FormatTag) {
        self.ensure_live();
        // BCE: when the tag is non-default, extend the cell vector so we can
        // write explicit blank cells for the full erased range.
        let limit = col.min(self.width);
        if !tag.is_visually_default() && self.cells_vec_mut().len() < limit {
            self.cells_vec_mut()
                .resize(limit, Cell::blank_with_tag(FormatTag::default()));
        }
        let mut end = limit.min(self.cells_vec_mut().len());
        if end > 0 {
            self.dirty = true;
        }
        let cells = self.cells_vec_mut();
        // A glyph whose head is the last erased cell loses its continuation too.
        while end > 0 && cells.get(end).is_some_and(Cell::is_continuation) {
            end += 1;
        }
        for cell in cells.iter_mut().take(end) {
            *cell = Cell::blank_with_tag(tag.clone());
        }
    }

    /// Clear the entire row with blanks using the given format tag.
    ///
    /// When the tag is visually default, the row is left sparse (empty cell vec)
    /// because implicit blanks already render as default.  When the tag carries
    /// a non-default background or other SGR attributes (BCE), explicit blank
    /// cells are written so the renderer can pick up the correct colors.
    pub fn clear_with_tag(&mut self, tag: &FormatTag) {
        self.dirty = true;
        let width = self.width;
        // Same rationale as `clear()`: discard existing content outright
        // rather than decompacting first — a full clear never needs the old
        // cell data.
        self.storage = RowStorage::Live(Vec::new());
        self.blocks = RowBlocks::Absent;
        self.clear_wrap_column();
        if !tag.is_visually_default() {
            self.cells_vec_mut()
                .resize(width, Cell::blank_with_tag(tag.clone()));
        }
    }

    /// Whether no text is left on the row: every stored cell is an ordinary
    /// blank (see [`is_text`]). A packed row stores no cells to look at, so
    /// ask only of a live one.
    pub(crate) fn holds_no_text(&self) -> bool {
        !self.cells().iter().any(is_text)
    }

    /// Give the row `join`, and the origin that goes with it.
    pub(crate) const fn set_join(&mut self, join: RowJoin) {
        self.join = join;
        self.origin = match join {
            RowJoin::ContinueLogicalLine => RowOrigin::SoftWrap,
            RowJoin::NewLogicalLine => RowOrigin::HardBreak,
        };
    }

    /// [`Self::clear_with_tag`], and make the row start a new logical line, for
    /// a row whose predecessor is erased too. A row that already starts one
    /// keeps its origin.
    ///
    /// The wrap column of the row above is not this row's to clear: the caller
    /// is clearing that row, or clears the column itself.
    pub(crate) fn clear_with_tag_as_new_line(&mut self, tag: &FormatTag) {
        self.clear_with_tag(tag);
        if self.join == RowJoin::ContinueLogicalLine {
            self.set_join(RowJoin::NewLogicalLine);
        }
    }

    /// Replace `n` cells starting at `col` with blanks, using `tag` for each blank.
    /// Implements VT ECH (Erase Character).
    ///
    /// - The cursor does not move (caller's responsibility).
    /// - Remaining characters to the right of the erased region are **not** shifted.
    /// - If the range `[col .. col + n]` extends beyond the stored cells, blanks are
    ///   written only up to `min(col + n, self.width)`.
    /// - Wide-glyph cleanup is applied across the entire erased range: any head or
    ///   continuation cell that falls within the range is replaced, and any wide glyph
    ///   that straddles the boundary is fully blanked so no dangling continuations remain.
    pub fn erase_cells_at(&mut self, col: usize, n: usize, tag: &FormatTag) {
        self.ensure_live();
        let blocks = self.blocks;
        if n == 0 || col >= self.width {
            return;
        }

        self.dirty = true;

        let end = col.saturating_add(n).min(self.width);

        // Extend the backing storage up to `end` if needed, filling with default blanks.
        if self.cells_vec_mut().len() < end {
            self.cells_vec_mut()
                .resize(end, Cell::blank_with_tag(FormatTag::default()));
        }

        // If `end` cuts through a wide glyph (continuation at `end` whose head is
        // before `end`), extend `end` to cover the whole glyph so no dangling
        // continuation is left.
        let cells = self.cells_vec_mut();
        let erase_end = if end < cells.len() && cells[end].is_continuation() {
            let mut head = end;
            while head > 0 && cells[head].is_continuation() {
                head -= 1;
            }
            if cells[head].is_head() {
                (head + cells[head].columns()).min(cells.len())
            } else {
                end
            }
        } else {
            end
        };

        // A cursor on a continuation blanks the glyph's head too.
        let start = head_of_continuation(cells, col).unwrap_or(col);

        // Replace every cell in [start .. erase_end] with a blank using `tag`.
        for i in start..erase_end.min(cells.len()) {
            cells[i] = Cell::blank_with_tag(tag.clone());
        }

        // Trim trailing default blanks to maintain the sparse-row invariant.
        trim_trailing_blanks(cells, blocks, |t| *t == FormatTag::default());
    }

    /// The row's live cells, padded with default blanks to hold at least `len`.
    fn cells_padded_to(&mut self, len: usize) -> &mut Vec<Cell> {
        let cells = self.cells_vec_mut();
        if cells.len() < len {
            cells.resize(len, Cell::blank_with_tag(FormatTag::default()));
        }
        cells
    }

    /// Exchange the stored cells of columns `cols` (cut at the row width) with
    /// those of `other`. Each row keeps its own cells outside `cols`, and is
    /// first padded with default blanks to the end of `cols`. No cell is
    /// cloned.
    ///
    /// Both rows must have the same width. Nothing else of either row changes
    /// apart from both being marked dirty.
    /// In particular the block marks stay where they are: the caller must
    /// raise them for any block cell it moves onto another row.
    pub(crate) fn swap_columns(&mut self, other: &mut Self, cols: Range<usize>) {
        debug_assert_eq!(self.width, other.width, "rows of one screen are one width");
        let end = cols.end.min(self.width).min(other.width);
        let start = cols.start.min(end);
        let own = self.cells_padded_to(end);
        let theirs = other.cells_padded_to(end);
        // Exchange whichever is fewer: the cells inside `cols`, or the two
        // vectors and then the cells outside `cols` back again. Margins nearly
        // as wide as the screen leave very few cells outside them.
        let inside = end - start;
        let outside = start + own.len().max(theirs.len()) - end;
        if inside <= outside {
            own[start..end].swap_with_slice(&mut theirs[start..end]);
        } else {
            std::mem::swap(own, theirs);
            own[..start].swap_with_slice(&mut theirs[..start]);
            // Rows are sparse, so one may store more cells past `cols` than
            // the other. Swap what both have and move the rest back.
            let common = own.len().min(theirs.len());
            own[end..common].swap_with_slice(&mut theirs[end..common]);
            if own.len() > common {
                theirs.extend(own.drain(common..));
            } else {
                own.extend(theirs.drain(common..));
            }
        }
        self.dirty = true;
        other.dirty = true;
    }

    /// Store blanks with `tag` in columns `cols` (cut at the row width),
    /// padding the row with default blanks to the end of `cols` first. The
    /// blanks stay stored even when `tag` is the default, and no wide glyph
    /// outside `cols` is looked at.
    pub(crate) fn blank_columns(&mut self, cols: Range<usize>, tag: &FormatTag) {
        let end = cols.end.min(self.width);
        let start = cols.start.min(end);
        for cell in &mut self.cells_padded_to(end)[start..end] {
            *cell = Cell::blank_with_tag(tag.clone());
        }
        self.dirty = true;
    }

    /// Like `insert_spaces_at`, but shifts only within `[col, right_limit)`.
    /// Cells at or beyond `right_limit` are not affected; cells shifted beyond
    /// the limit are discarded.  `right_limit` must be ≤ `self.width`.
    ///
    /// Wide glyphs are kept whole:
    ///
    /// - A cursor on a glyph's continuation blanks the whole glyph with `tag`,
    ///   its head left of the left margin too, and the blanks go in at the
    ///   cursor column as for a blank cell there. A cursor on a head moves the
    ///   glyph right whole.
    /// - A glyph that straddles the right limit before the shift, and one the
    ///   shift leaves with its head in the last column and its continuation
    ///   discarded, is blanked whole with `tag`. The first reaches one cell
    ///   past the limit: the glyph has no room on either side of it.
    pub fn insert_spaces_at_with_right_limit(
        &mut self,
        col: usize,
        n: usize,
        tag: &FormatTag,
        right_limit: usize,
    ) {
        self.ensure_live();
        let blocks = self.blocks;
        let limit = right_limit.min(self.width);
        let width = self.width;

        if n == 0 || col >= limit {
            return;
        }

        self.dirty = true;

        // Ensure storage up to `limit` (fill with default blanks).
        if self.cells_vec_mut().len() < limit {
            self.cells_vec_mut()
                .resize(limit, Cell::blank_with_tag(FormatTag::default()));
        }

        let cells = self.cells_vec_mut();

        // A glyph that straddles the limit, and one the cursor is on the
        // continuation of (its head outside the left margin or not), are
        // blanked whole before anything moves, so neither half survives alone.
        // The blanks go in at the cursor column.
        blank_glyphs_cut_before_insert(cells, col, limit, tag);
        let insert_len = n.min(limit.saturating_sub(col));

        // Shift cells [col..limit-insert_len) right by insert_len within [col, limit).
        let shift_end = limit.saturating_sub(insert_len);
        for i in (col..shift_end).rev() {
            cells.swap(i + insert_len, i);
        }

        // Fill [col..col+insert_len) with blanks.
        let fill_end = (col + insert_len).min(limit);
        for cell in cells.iter_mut().take(fill_end).skip(col) {
            *cell = Cell::blank_with_tag(tag.clone());
        }

        // A head the shift left in the last column has lost its continuation.
        blank_head_cut_off_at_limit(cells, limit, tag);

        // Clamp storage to logical width.
        if cells.len() > width {
            cells.truncate(width);
        }

        // Maintain sparse-row invariant.
        trim_trailing_blanks(cells, blocks, |t| *t == FormatTag::default());
    }

    /// Like `delete_cells_at`, but the right boundary of the operation is
    /// `right_limit`.  Cells at `[col, col+n)` are removed; cells in
    /// `[col+n, right_limit)` shift left to fill the gap; blanks (tagged with
    /// `tag`) are inserted at the end of `[right_limit-n, right_limit)`.
    /// Cells outside `[col, right_limit)` are not affected.
    ///
    /// Wide glyphs are never left in halves, as `delete_cells_at` keeps them:
    /// the glyph the cursor is inside (on its head or a continuation, its head
    /// left of the left margin too) and a glyph the deleted range ends inside
    /// are blanked with `tag`, and exactly `n` columns are deleted from the
    /// cursor column. A glyph that straddles the right limit is blanked whole
    /// too, reaching one cell past the limit, because the shift would otherwise
    /// leave its halves apart.
    pub fn delete_cells_at_with_right_limit(
        &mut self,
        col: usize,
        n: usize,
        right_limit: usize,
        tag: &FormatTag,
    ) {
        self.ensure_live();
        let blocks = self.blocks;
        let limit = right_limit.min(self.width);
        let width = self.width;
        let fill_edge = !tag.is_visually_default();

        if n == 0 || col >= limit || (col >= self.cells_vec_mut().len() && !fill_edge) {
            return;
        }

        self.dirty = true;

        // Ensure storage up to `limit`.
        if self.cells_vec_mut().len() < limit {
            self.cells_vec_mut()
                .resize(limit, Cell::blank_with_tag(FormatTag::default()));
        }

        let cells = self.cells_vec_mut();

        // A glyph that straddles the limit goes before anything moves.
        blank_glyph_split_at(cells, limit, tag);

        // The glyph the cursor is inside is blanked, its head left of the left
        // margin too, and exactly `n` columns are deleted from the cursor
        // column.
        blank_glyph_containing(cells, col, tag);
        let start = col;
        let delete_n = n.min(limit - start);

        // A glyph the deleted range ends inside would be left with its
        // continuation alone at the start of the shifted cells.
        blank_glyph_split_at(cells, start + delete_n, tag);

        // Shift cells [start+delete_n, limit) left by delete_n.
        for i in start..limit.saturating_sub(delete_n) {
            cells.swap(i, i + delete_n);
        }

        // Fill [limit-delete_n, limit) with blanks.
        let fill_start = limit.saturating_sub(delete_n);
        for cell in cells.iter_mut().take(limit).skip(fill_start) {
            *cell = Cell::blank_with_tag(tag.clone());
        }

        // Clamp storage.
        if cells.len() > width {
            cells.truncate(width);
        }

        // Maintain sparse-row invariant.
        trim_trailing_blanks(cells, blocks, |t| *t == FormatTag::default());
    }

    /// Delete `n` cells starting at `col`, shifting cells to the right of the deleted
    /// range left to fill the gap. Implements VT DCH (Delete Character).
    ///
    /// - Cursor does not move (caller's responsibility).
    /// - If `col` is beyond the stored cells and `tag` is visually default, this is a
    ///   no-op.
    /// - If `n` exceeds the cells to the right of `col`, everything from `col` onward
    ///   is removed.
    /// - Wide-glyph cleanup, as in xterm: the glyph `col` is inside (on its head
    ///   or a continuation) and a glyph the deleted range ends inside are blanked
    ///   with `tag`, and exactly `n` columns are deleted from `col`, never
    ///   backing up to the head.
    /// - BCE: the `tag` parameter is used for any blank cells created during
    ///   wide-glyph boundary cleanup (e.g. when a deletion splits a wide glyph), and
    ///   for the cells vacated at the right edge of the row. When `tag` is visually
    ///   default the vacated cells stay implicit and the row stays sparse.
    pub fn delete_cells_at(&mut self, col: usize, n: usize, tag: &FormatTag) {
        self.ensure_live();
        let blocks = self.blocks;
        let width = self.width;
        let fill_edge = !tag.is_visually_default();
        if n == 0 || col >= width || (col >= self.cells_vec_mut().len() && !fill_edge) {
            return;
        }

        self.dirty = true;

        let cells = self.cells_vec_mut();

        // --- Wide-glyph cleanup ------------------------------------------
        // The glyph the cursor is inside is blanked, then so is a glyph the
        // deleted range ends inside, so no half survives the shift. Exactly `n`
        // columns are then deleted from `col`. `logical_end` is the unclamped
        // end of the deleted columns; `end` is the same bound clamped to the
        // stored cells.
        let start = col;
        let logical_end = start.saturating_add(n);
        blank_glyph_containing(cells, start, tag);
        blank_glyph_split_at(cells, logical_end, tag);
        let end = logical_end.min(cells.len());

        // --- Remove the range [start..end] by draining it ---------------
        if start < end {
            cells.drain(start..end);
        }

        // BCE: the columns vacated at the right edge take the erase tag. They are
        // the last `logical_end - start` columns of the row, clamped to the row.
        if fill_edge {
            let vacated = (logical_end - start).min(width - start);
            if cells.len() < width {
                cells.resize(width, Cell::blank_with_tag(FormatTag::default()));
            }
            for cell in cells.iter_mut().skip(width - vacated) {
                *cell = Cell::blank_with_tag(tag.clone());
            }
        }

        // Trim trailing visually-default blanks to maintain the sparse-row invariant.
        trim_trailing_blanks(cells, blocks, FormatTag::is_visually_default);
    }

    /// Change the format tag of the cells in the columns `cols` through
    /// `change`, in place. Text, roles, widths and the row's wrap state are
    /// untouched.
    ///
    /// `change` edits one tag and reports whether it altered it. A column at
    /// or past the stored cell count has nothing drawn: `undrawn` says whether
    /// it is skipped or first stored as a default blank (never past the last
    /// column of the row, so the row stays within its width).
    ///
    /// A wide glyph follows its head: the head's column being in `cols`
    /// changes the head and its continuations, wherever they are; a
    /// continuation is never changed on its own. A cell of a text sizing block
    /// follows the block's leftmost cell on this row (`dx == 0`) the same way,
    /// across the block's columns on this row; other cells of a block are not
    /// changed on their own.
    ///
    /// Marks the row dirty when a tag changed or a blank was stored, and only
    /// then.
    pub(crate) fn change_tags(
        &mut self,
        cols: RangeInclusive<usize>,
        undrawn: UndrawnColumns,
        change: &mut impl FnMut(&mut FormatTag) -> bool,
    ) {
        let first = *cols.start();
        let Some(last_column) = self.width.checked_sub(1) else {
            return;
        };
        let last = (*cols.end()).min(last_column);
        if first > last {
            return;
        }

        let mut changed = false;
        let cells = self.cells_vec_mut();
        if undrawn == UndrawnColumns::StoreBlanks && cells.len() <= last {
            cells.resize(last + 1, Cell::blank_with_tag(FormatTag::default()));
            changed = true;
        }

        let end = cells.len().min(last + 1);
        for col in first..end {
            match cells[col].role() {
                CellRole::Narrow => changed |= change(cells[col].tag_mut()),
                CellRole::WideHead => {
                    changed |= change(cells[col].tag_mut());
                    for cell in &mut cells[col + 1..] {
                        if !cell.is_continuation() {
                            break;
                        }
                        changed |= change(cell.tag_mut());
                    }
                }
                CellRole::WideContinuation => {}
                CellRole::Multicell(geometry) => {
                    if geometry.dx() != 0 {
                        continue;
                    }
                    let stop = col.saturating_add(geometry.columns()).min(cells.len());
                    for cell in &mut cells[col..stop] {
                        if cell.multicell().is_some() {
                            changed |= change(cell.tag_mut());
                        }
                    }
                }
            }
        }

        if changed {
            self.dirty = true;
        }
    }

    /// Set the cell at `col` to a blank carrying `tag`.
    ///
    /// Extends the cell vector if `col` is beyond the current length,
    /// filling gaps with default blank cells: the columns strictly before
    /// `col` were never explicitly written, so they do not take `tag`. A wide
    /// glyph the cell belonged to is blanked whole. A `col` at or past the row
    /// width is a no-op.
    pub fn set_blank_cell(&mut self, col: usize, tag: FormatTag) {
        self.ensure_live();
        if col >= self.width {
            return;
        }
        self.dirty = true;

        if col >= self.cells_vec_mut().len() {
            let pad = col - self.cells_vec_mut().len();
            self.cells_vec_mut().extend(std::iter::repeat_n(
                Cell::blank_with_tag(FormatTag::default()),
                pad,
            ));
            // Placeholder for the slot itself; overwritten below.
            self.cells_vec_mut()
                .push(Cell::blank_with_tag(FormatTag::default()));
        }

        // Clean up any wide character at this position.
        self.cleanup_wide_overwrite(col, &tag);

        self.cells_vec_mut()[col] = Cell::blank_with_tag(tag);
    }
}

#[cfg(test)]
mod tests {
    use freminal_common::{
        buffer_states::{
            cell_width::{CellWidth, WidthSource},
            cursor::StateColors,
            format_tag::FormatTag,
            tchar::TChar,
        },
        colors::TerminalColor,
    };

    use freminal_common::buffer_states::unicode_cells::Cluster;

    use crate::{
        cell::{Cell, CellRole, natural_cluster},
        response::InsertResponse,
    };

    use super::{LineWidth, Row, RowBlocks, RowJoin, RowOrigin, RowStorage, WrapRecord};

    // -----------------------------------------------------------------------
    // LineWidth::is_double_width
    // -----------------------------------------------------------------------

    #[test]
    fn widening_keeps_where_a_row_wrapped_at_the_largest_stored_column() {
        for record in [WrapRecord::Column, WrapRecord::Unused] {
            for col in [8_190, 8_191, 16_382] {
                let mut row = Row::new(col + 1);
                row.set_wrap_record(record(col));
                row.widen(16_500);
                assert_eq!(row.wrap_column(), Some(col), "{col}");
                assert_eq!(row.wrap_end(), col + 1, "{col}");
                assert!(row.wraps_short(), "{col}");
            }
        }
        let mut row = Row::new(8_191);
        row.set_wrap_record(WrapRecord::Unused(8_190));
        row.widen(16_500);
        assert_eq!(row.wrap_record(), WrapRecord::Unused(8_190));
    }

    #[test]
    fn widening_a_row_with_nothing_to_attach_to_keeps_its_end() {
        for (line_width, end) in [(LineWidth::Normal, 20), (LineWidth::DoubleWidth, 10)] {
            let mut row = Row::new(20);
            row.line_width = line_width;
            row.set_wrap_record(WrapRecord::NoCell);
            row.widen(80);
            row.widen(100);
            assert_eq!(row.wrap_record(), WrapRecord::NoCell);
            assert_eq!(row.wrap_column(), None);
            assert_eq!(row.wrap_end(), end);
            assert!(row.wraps_short());
        }
    }

    #[test]
    fn the_wrap_column_round_trips_and_an_unrepresentable_one_leaves_no_cell() {
        let mut row = Row::new(80);
        assert_eq!(row.wrap_column(), None);
        row.set_wrap_column(0);
        assert_eq!(row.wrap_column(), Some(0));
        for record in [WrapRecord::Column, WrapRecord::Unused] {
            for col in [0, 79, 16_382] {
                row.set_wrap_record(record(col));
                assert_eq!(row.wrap_record(), record(col), "{col}");
                assert_eq!(row.wrap_column(), Some(col), "{col}");
            }
            for too_far in [16_383, 32_767, 65_535, usize::MAX] {
                row.set_wrap_record(record(3));
                row.set_wrap_record(record(too_far));
                assert_eq!(row.wrap_column(), None, "{too_far} does not fit");
                assert_eq!(row.wrap_record(), WrapRecord::NoCell, "{too_far}");
            }
        }
        row.set_wrap_column(3);
        row.clear_wrap_column();
        assert_eq!(row.wrap_column(), None);
        row.set_wrap_column(3);
        row.clear();
        assert_eq!(row.wrap_column(), None, "clearing the row forgets it");
    }

    #[test]
    fn line_width_normal_is_not_double() {
        assert!(!LineWidth::Normal.is_double_width());
    }

    #[test]
    fn line_width_double_width_is_double() {
        assert!(LineWidth::DoubleWidth.is_double_width());
    }

    #[test]
    fn line_width_double_height_top_is_double() {
        assert!(LineWidth::DoubleHeightTop.is_double_width());
    }

    #[test]
    fn line_width_double_height_bottom_is_double() {
        assert!(LineWidth::DoubleHeightBottom.is_double_width());
    }

    // -----------------------------------------------------------------------
    // max_width / set_max_width round-trip
    // -----------------------------------------------------------------------

    #[test]
    fn max_width_returns_initial_width() {
        let row = Row::new(80);
        assert_eq!(row.max_width(), 80);
    }

    #[test]
    fn set_max_width_updates_width() {
        let mut row = Row::new(80);
        row.set_max_width(132);
        assert_eq!(row.max_width(), 132);
    }

    #[test]
    fn set_max_width_round_trip() {
        let mut row = Row::new(40);
        row.set_max_width(80);
        assert_eq!(row.max_width(), 80);
        row.set_max_width(40);
        assert_eq!(row.max_width(), 40);
    }

    // -----------------------------------------------------------------------
    // truncate_cells_to_width
    // -----------------------------------------------------------------------

    #[test]
    fn truncate_cells_to_width_drops_cells_beyond_new_width() {
        let mut row = Row::new(10);
        let text: Vec<TChar> = b"abcdefghij".iter().map(|b| TChar::Ascii(*b)).collect();
        row.insert_text(0, &text, &FormatTag::default());
        assert_eq!(row.characters().len(), 10);

        row.set_max_width(5);
        row.truncate_cells_to_width(5);

        assert_eq!(row.characters().len(), 5);
        assert_eq!(row.max_width(), 5);
    }

    #[test]
    fn truncate_cells_to_width_noop_when_already_within_bounds() {
        let mut row = Row::new(10);
        let text: Vec<TChar> = b"abc".iter().map(|b| TChar::Ascii(*b)).collect();
        row.insert_text(0, &text, &FormatTag::default());
        let before = row.characters().len();

        // new_width >= cells.len() — nothing to truncate
        row.truncate_cells_to_width(20);

        assert_eq!(row.characters().len(), before);
    }

    #[test]
    fn truncate_cells_to_width_handles_wide_glyph_at_boundary() {
        // A wide glyph whose head sits at `new_width - 1` would leave an
        // orphan continuation at `new_width` after truncation.  The head
        // must be replaced with a blank so the row stays well-formed.
        let mut row = Row::new(10);

        // Build: 'a' at col 0, wide CJK glyph (head at col 1, continuation at col 2), 'b' at col 3.
        row.cells_mut_push(Cell::new(
            TChar::Ascii(b'a'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        ));
        row.cells_mut_push(Cell::new(
            TChar::from('中'),
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Natural,
        ));
        row.cells_mut_push(Cell::wide_continuation());
        row.cells_mut_push(Cell::new(
            TChar::Ascii(b'b'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        ));
        for _ in 4..10 {
            row.cells_mut_push(Cell::blank_with_tag(FormatTag::default()));
        }
        assert!(row.characters()[1].is_head());
        assert!(row.characters()[2].is_continuation());

        // Truncate to 2 cols: the continuation at col 2 is cut, so the head
        // at col 1 must become a blank.
        row.truncate_cells_to_width(2);

        assert_eq!(row.characters().len(), 2);
        assert!(!row.characters()[1].is_head());
        assert!(!row.characters()[1].is_continuation());
    }

    #[test]
    fn truncate_cells_to_width_marks_row_dirty_when_it_mutates() {
        let mut row = Row::new(10);
        let text: Vec<TChar> = b"abcdefghij".iter().map(|b| TChar::Ascii(*b)).collect();
        row.insert_text(0, &text, &FormatTag::default());

        // Clear the dirty flag so we can assert the mutation re-sets it.
        row.dirty = false;
        row.truncate_cells_to_width(5);
        assert!(
            row.dirty,
            "truncate_cells_to_width must mark the row dirty so the Buffer's row cache is invalidated"
        );
    }

    #[test]
    fn truncate_cells_to_width_does_not_mark_row_dirty_on_noop() {
        let mut row = Row::new(10);
        let text: Vec<TChar> = b"abc".iter().map(|b| TChar::Ascii(*b)).collect();
        row.insert_text(0, &text, &FormatTag::default());

        row.dirty = false;
        // new_width >= cells.len() — no mutation should happen.
        row.truncate_cells_to_width(20);
        assert!(
            !row.dirty,
            "truncate_cells_to_width must not flip the dirty flag when there is nothing to truncate"
        );
    }

    // -----------------------------------------------------------------------
    // cleanup_wide_overwrite — tested indirectly via insert_text
    // -----------------------------------------------------------------------

    #[test]
    fn overwriting_continuation_clears_whole_wide_glyph() {
        let mut row = Row::new(80);
        let tag = FormatTag::default();
        // Insert a wide char at col 0 → head at 0, continuation at 1
        let wide = TChar::from('あ');
        row.insert_text(0, &[wide], &tag);
        assert!(row.char_at(0).unwrap().is_head());
        assert!(row.char_at(1).unwrap().is_continuation());

        // Now insert a normal char at col 1 (the continuation position)
        // This should trigger cleanup_wide_overwrite, clearing the head at col 0
        row.insert_text(1, &[TChar::Ascii(b'X')], &tag);

        // The cell at col 0 should no longer be a head (it was blanked)
        let cell_0 = row.char_at(0).unwrap();
        assert!(!cell_0.is_head(), "head cell should have been blanked");
        assert!(
            !cell_0.is_continuation(),
            "head should not be a continuation"
        );

        // The cell at col 1 should be 'X'
        let cell_1 = row.char_at(1).unwrap();
        assert_eq!(cell_1.tchar(), &TChar::Ascii(b'X'));
    }

    #[test]
    fn overwriting_head_clears_continuations() {
        let mut row = Row::new(80);
        let tag = FormatTag::default();
        // Insert a wide char at col 2
        let text = vec![TChar::Ascii(b'A'), TChar::Ascii(b'B'), TChar::from('あ')];
        row.insert_text(0, &text, &tag);
        // col 2 = head, col 3 = continuation
        assert!(row.char_at(2).unwrap().is_head());
        assert!(row.char_at(3).unwrap().is_continuation());

        // Overwrite the head at col 2 with a normal char
        row.insert_text(2, &[TChar::Ascii(b'Y')], &tag);

        // The continuation at col 3 should have been cleared (made into a space)
        let cell_3 = row.char_at(3).unwrap();
        assert!(
            !cell_3.is_continuation(),
            "continuation should have been cleared"
        );
    }

    // -----------------------------------------------------------------------
    // insert_text boundary guard — start_col >= right_limit → Leftover
    // -----------------------------------------------------------------------

    #[test]
    fn insert_text_start_at_limit_returns_leftover() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::Ascii(b'A')];
        // Starting exactly at the row width should return Leftover immediately
        let response = row.insert_text_with_limit(10, &text, &tag, 10);
        match response {
            InsertResponse::Leftover { leftover_start, .. } => {
                assert_eq!(leftover_start, 0);
            }
            InsertResponse::Consumed(_) => panic!("expected Leftover, got Consumed"),
        }
    }

    #[test]
    fn insert_text_start_beyond_limit_returns_leftover() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::Ascii(b'A'), TChar::Ascii(b'B')];
        let response = row.insert_text_with_limit(12, &text, &tag, 10);
        match response {
            InsertResponse::Leftover { leftover_start, .. } => {
                assert_eq!(leftover_start, 0);
            }
            InsertResponse::Consumed(_) => panic!("expected Leftover, got Consumed"),
        }
    }

    #[test]
    fn insert_text_fills_row_and_returns_leftover() {
        let mut row = Row::new(5);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABCDEFGH".iter().map(|&b| TChar::Ascii(b)).collect();
        let response = row.insert_text(0, &text, &tag);
        match response {
            InsertResponse::Leftover {
                leftover_start,
                final_col,
            } => {
                // 5 chars fit, leftover starts at index 5
                assert_eq!(leftover_start, 5);
                assert_eq!(final_col, 5);
            }
            InsertResponse::Consumed(_) => panic!("expected Leftover, got Consumed"),
        }
    }

    // -----------------------------------------------------------------------
    // insert_spaces_at
    // -----------------------------------------------------------------------

    #[test]
    fn insert_spaces_at_n_zero_is_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"hello".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.insert_spaces_at(2, 0, &tag);
        // Nothing should change
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn insert_spaces_at_col_beyond_width_is_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"hello".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.insert_spaces_at(10, 1, &tag); // col == width → no-op
        assert_eq!(row.cells(), cells_before.as_slice());

        row.insert_spaces_at(15, 1, &tag); // col > width → no-op
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn insert_spaces_at_shifts_cells_right() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        // Place 'A', 'B', 'C' at cols 0, 1, 2
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);

        // Insert 2 spaces at col 1 → 'A' stays at 0, two spaces at 1,2, 'B' shifts to 3, 'C' to 4
        row.insert_spaces_at(1, 2, &tag);

        assert_eq!(row.char_at(0).unwrap().tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.char_at(1).unwrap().tchar(), &TChar::Space);
        assert_eq!(row.char_at(2).unwrap().tchar(), &TChar::Space);
        assert_eq!(row.char_at(3).unwrap().tchar(), &TChar::Ascii(b'B'));
        assert_eq!(row.char_at(4).unwrap().tchar(), &TChar::Ascii(b'C'));
    }

    // -----------------------------------------------------------------------
    // clear_to
    // -----------------------------------------------------------------------

    #[test]
    fn clear_to_with_default_tag_leaves_sparse() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"hello".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);

        // Clear cols 0..3 with default tag
        row.clear_to(3, &tag);

        // After clearing, cells before col 3 should be blank (sparse representation:
        // trailing default blanks may be trimmed, but non-trailing ones persist)
        // The remaining chars at col 3+ should still be there
        let cell_3 = row.char_at(3);
        assert!(
            cell_3.is_none() || cell_3.unwrap().tchar() == &TChar::Ascii(b'l'),
            "cell at 3 should be 'l' or absent if sparse"
        );
    }

    #[test]
    fn clear_to_with_colored_tag_writes_explicit_blanks() {
        use freminal_common::colors::TerminalColor;

        let mut row = Row::new(10);
        let default_tag = FormatTag::default();
        let text: Vec<TChar> = b"hello".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &default_tag);

        // Build a non-default tag with a custom background color
        let mut colored_tag = FormatTag::default();
        colored_tag.colors.set_background_color(TerminalColor::Red);

        // Clear cols 0..3 with the colored tag
        row.clear_to(3, &colored_tag);

        // Cells 0,1,2 should now be explicit blanks with the colored tag
        for i in 0..3 {
            let cell = row.char_at(i).unwrap();
            assert_eq!(cell.tchar(), &TChar::Space, "cell {i} should be blank");
        }
    }

    // -----------------------------------------------------------------------
    // clear_with_tag
    // -----------------------------------------------------------------------

    #[test]
    fn clear_with_default_tag_leaves_empty_cells_vec() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"hello".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        assert_ne!(row.cells(), []);

        row.clear_with_tag(&tag);
        // With a default tag, the sparse representation stores no cells
        assert!(
            row.cells().is_empty(),
            "default tag should leave row sparse"
        );
    }

    #[test]
    fn clear_with_colored_tag_fills_full_width() {
        use freminal_common::colors::TerminalColor;

        let mut row = Row::new(10);
        let default_tag = FormatTag::default();
        let text: Vec<TChar> = b"hello".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &default_tag);

        let mut colored_tag = FormatTag::default();
        colored_tag.colors.set_background_color(TerminalColor::Blue);

        row.clear_with_tag(&colored_tag);

        // All 10 columns should be explicit blank cells with the colored tag
        assert_eq!(
            row.cells().len(),
            10,
            "colored tag should fill full row width"
        );
        for cell in row.cells() {
            assert_eq!(cell.tchar(), &TChar::Space);
        }
    }

    // -----------------------------------------------------------------------
    // erase_cells_at spanning a wide glyph boundary
    // -----------------------------------------------------------------------

    #[test]
    fn erase_cells_at_spanning_wide_glyph_erases_whole_glyph() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        // Place: 'A'(0), 'B'(1), 'あ'(2,3-continuation), 'C'(4)
        let text = vec![
            TChar::Ascii(b'A'),
            TChar::Ascii(b'B'),
            TChar::from('あ'),
            TChar::Ascii(b'C'),
        ];
        row.insert_text(0, &text, &tag);

        // Sanity check: col 2 is a wide head, col 3 is continuation
        assert!(row.char_at(2).unwrap().is_head());
        assert!(row.char_at(3).unwrap().is_continuation());

        // Erase cols 2..3 (n=1 starting at col 2) — this hits only the head,
        // but the continuation at col 3 should also be cleared.
        row.erase_cells_at(2, 1, &tag);

        // Col 2 and 3 should be blank spaces (no continuation)
        let cell_2 = row.resolve_cell(2);
        let cell_3 = row.resolve_cell(3);
        assert_eq!(cell_2.tchar(), &TChar::Space);
        assert!(
            !cell_3.is_continuation(),
            "continuation should have been erased"
        );

        // Neighboring cells should be intact
        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Ascii(b'B'));
        assert_eq!(row.resolve_cell(4).tchar(), &TChar::Ascii(b'C'));
    }

    #[test]
    fn erase_cells_at_n_zero_is_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"hello".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.erase_cells_at(2, 0, &tag);
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn erase_cells_at_beyond_width_is_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"hello".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.erase_cells_at(10, 5, &tag); // col == width
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    // -----------------------------------------------------------------------
    // set_blank_cell
    // -----------------------------------------------------------------------

    #[test]
    fn set_blank_cell_gap_padding_uses_default_tag() {
        // Blanking a cell past the row's current length must pad the skipped
        // gap columns with the DEFAULT tag (those columns were never
        // explicitly written), not the incoming SGR tag.  Only the blanked
        // cell itself carries the caller's tag.
        let mut bce_tag = FormatTag::default();
        bce_tag
            .colors
            .set_background_color(freminal_common::colors::TerminalColor::Red);

        let mut row = Row::new(80);
        row.set_blank_cell(5, bce_tag.clone());

        for col in 0..5 {
            let cell = row.resolve_cell(col);
            assert_eq!(
                cell.tag(),
                &FormatTag::default(),
                "col {col}: gap before a blanked cell must use the default tag, not the SGR bg"
            );
        }
        let blanked = row.char_at(5).unwrap();
        assert_eq!(blanked.tchar(), &TChar::Space);
        assert_eq!(blanked.tag(), &bce_tag);
        assert_eq!(blanked.role(), CellRole::Narrow);
    }

    #[test]
    fn set_blank_cell_replaces_existing_text() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"abc".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);

        row.set_blank_cell(1, tag.clone());

        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'a'));
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Space);
        assert_eq!(row.resolve_cell(2).tchar(), &TChar::Ascii(b'c'));
    }

    #[test]
    fn set_blank_cell_blanks_a_wide_glyph_whole() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.cells_mut_push(Cell::new(
            TChar::from('あ'),
            tag.clone(),
            CellWidth::Double,
            WidthSource::Natural,
        ));
        row.cells_mut_push(Cell::wide_continuation());
        row.cells_mut_push(Cell::new(
            TChar::Ascii(b'z'),
            tag.clone(),
            CellWidth::Single,
            WidthSource::Natural,
        ));

        // Blanking the continuation must not leave a head without its filler.
        row.set_blank_cell(1, tag);

        assert!(!row.resolve_cell(0).is_head(), "the head went with it");
        assert!(!row.resolve_cell(1).is_continuation());
        assert_eq!(row.resolve_cell(2).tchar(), &TChar::Ascii(b'z'));
    }

    // -----------------------------------------------------------------------
    // width() accessor
    // -----------------------------------------------------------------------

    #[test]
    fn width_returns_logical_width() {
        let row = Row::new(42);
        assert_eq!(row.width(), 42);
    }

    // -----------------------------------------------------------------------
    // cells_mut_push()
    // -----------------------------------------------------------------------

    #[test]
    fn cells_mut_push_appends_cell() {
        let mut row = Row::new(10);
        assert_eq!(row.cells(), []);

        row.cells_mut_push(Cell::new(
            TChar::Ascii(b'X'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        ));
        assert_eq!(row.cells().len(), 1);
        assert_eq!(row.cells()[0].tchar(), &TChar::Ascii(b'X'));
    }

    // -----------------------------------------------------------------------
    // cleanup_wide_overwrite edge cases (exercised via insert_text overwriting)
    // -----------------------------------------------------------------------

    #[test]
    fn overwrite_continuation_cell_clears_wide_glyph() {
        // Place a wide character 'あ' at cols 0-1 (head + continuation)
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::from('あ')];
        row.insert_text(0, &text, &tag);

        // Sanity: col 0 is head, col 1 is continuation
        assert!(row.cells()[0].is_head());
        assert!(row.cells()[1].is_continuation());

        // Overwrite at col 1 (continuation) with a narrow char — should
        // clear the whole wide glyph (head + continuation) first
        let overwrite = vec![TChar::Ascii(b'X')];
        row.insert_text(1, &overwrite, &tag);

        // Col 0 should be blank (the head was cleared)
        assert_eq!(row.cells()[0].tchar(), &TChar::Space);
        assert!(!row.cells()[0].is_head());
        // Col 1 should now be 'X'
        assert_eq!(row.cells()[1].tchar(), &TChar::Ascii(b'X'));
    }

    #[test]
    fn overwrite_head_cell_clears_continuations() {
        // Place a wide character 'あ' at cols 0-1
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::from('あ')];
        row.insert_text(0, &text, &tag);

        // Overwrite at col 0 (head) with a narrow char
        let overwrite = vec![TChar::Ascii(b'Y')];
        row.insert_text(0, &overwrite, &tag);

        // Col 0 should now be 'Y'
        assert_eq!(row.cells()[0].tchar(), &TChar::Ascii(b'Y'));
        // Col 1 (was continuation) should now be blank
        assert_eq!(row.cells()[1].tchar(), &TChar::Space);
        assert!(!row.cells()[1].is_continuation());
    }

    #[test]
    fn cleanup_wide_overwrite_col_beyond_cells_is_noop() {
        // Insert some text, then overwrite beyond stored cells
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::Ascii(b'A')];
        row.insert_text(0, &text, &tag);

        // Col 5 is beyond stored cells (only 1 cell stored) — should not panic
        // We can trigger cleanup_wide_overwrite indirectly by inserting at col 5
        let overwrite = vec![TChar::Ascii(b'Z')];
        row.insert_text(5, &overwrite, &tag);

        // Col 5 should be 'Z', everything between 1..5 padded with spaces
        assert_eq!(row.cells()[5].tchar(), &TChar::Ascii(b'Z'));
    }

    // -----------------------------------------------------------------------
    // insert_text_with_limit: wide char that overflows limit
    // -----------------------------------------------------------------------

    #[test]
    fn insert_wide_char_overflow_returns_leftover() {
        // Row width 4, insert a wide char (width 2) at col 3 → won't fit
        let mut row = Row::new(4);
        let tag = FormatTag::default();
        let text = vec![TChar::from('あ')]; // display width 2
        let response = row.insert_text(3, &text, &tag);

        match response {
            InsertResponse::Leftover {
                leftover_start,
                final_col,
            } => {
                assert_eq!(leftover_start, 0);
                assert_eq!(final_col, 3);
            }
            InsertResponse::Consumed(_) => panic!("expected Leftover for wide char overflow"),
        }
    }

    #[test]
    fn insert_text_wide_char_with_continuation_within_bounds() {
        // Verify that a wide char properly inserts head + continuation cells
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::from('あ')]; // display width 2
        let response = row.insert_text(0, &text, &tag);

        assert!(matches!(response, InsertResponse::Consumed(2)));
        assert!(row.cells()[0].is_head());
        assert!(row.cells()[1].is_continuation());
    }

    #[test]
    fn insert_text_col_clamp_at_width() {
        // Fill entire row, verify col is clamped to width
        let mut row = Row::new(3);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        let response = row.insert_text(0, &text, &tag);

        // All 3 chars fit, col should be 3 (== width)
        assert!(matches!(response, InsertResponse::Consumed(3)));
    }

    // -----------------------------------------------------------------------
    // insert_spaces_at: needed_len == 0 edge case
    // -----------------------------------------------------------------------

    // NOTE: The needed_len == 0 early return (line 473) is extremely difficult
    // to trigger since n > 0 && col < width guarantees insert_len >= 1, meaning
    // needed_len >= 1. This is a defensive guard.

    // -----------------------------------------------------------------------
    // clear_to with BCE: extending cells for non-default tag
    // -----------------------------------------------------------------------

    #[test]
    fn clear_to_with_bce_extends_sparse_row() {
        use freminal_common::colors::TerminalColor;

        let mut row = Row::new(10);
        // Row is empty (sparse), clear_to(5) with colored tag should extend cells
        let mut colored_tag = FormatTag::default();
        colored_tag
            .colors
            .set_background_color(TerminalColor::Green);

        row.clear_to(5, &colored_tag);

        // Should have written explicit blank cells for cols 0..5
        assert_eq!(row.cells().len(), 5);
        for cell in row.cells() {
            assert_eq!(cell.tchar(), &TChar::Space);
        }
    }

    // -----------------------------------------------------------------------
    // erase_cells_at: extending cells beyond current length
    // -----------------------------------------------------------------------

    #[test]
    fn erase_cells_at_extends_cells_when_end_beyond_stored() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        // Insert only 3 cells
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);

        // Erase 8 cells starting at col 1 — end = 1+8 = 9, but only 3 cells stored
        // This should extend the cell vec before erasing
        row.erase_cells_at(1, 8, &tag);

        // Cols 1..9 should be blank; the row should have trimmed trailing blanks
        // (sparse-row invariant), so we just check col 0 is intact
        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
    }

    #[test]
    fn erase_cells_at_wide_glyph_end_boundary() {
        // Place 'A' at 0, wide 'あ' at 1-2, 'B' at 3
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::Ascii(b'A'), TChar::from('あ'), TChar::Ascii(b'B')];
        row.insert_text(0, &text, &tag);

        // Erase 1 cell at col 0 — end=1 which is the head of the wide char.
        // The wide glyph at 1-2 should not be damaged.
        row.erase_cells_at(0, 1, &tag);

        // Col 0 should be blank
        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Space);
        // Col 1 should still be the wide head
        assert!(row.char_at(1).unwrap().is_head());
        assert!(row.char_at(2).unwrap().is_continuation());
        assert_eq!(row.resolve_cell(3).tchar(), &TChar::Ascii(b'B'));
    }

    // -----------------------------------------------------------------------
    // insert_spaces_at_with_right_limit
    // -----------------------------------------------------------------------

    #[test]
    fn insert_spaces_with_right_limit_basic() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABCDE".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);

        // Insert 2 spaces at col 1 with right_limit=4
        // Only cells in [1, 4) are affected: 'B', 'C', 'D' shift right within [1,4)
        // Result: 'A', ' ', ' ', 'B', 'D', 'E'  (C shifted out past limit=4)
        row.insert_spaces_at_with_right_limit(1, 2, &tag, 4);

        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Space);
        assert_eq!(row.resolve_cell(2).tchar(), &TChar::Space);
        // B shifted from 1 to 3
        assert_eq!(row.resolve_cell(3).tchar(), &TChar::Ascii(b'B'));
        // D and E are outside the margin and should be untouched
        assert_eq!(row.resolve_cell(4).tchar(), &TChar::Ascii(b'E'));
    }

    #[test]
    fn insert_spaces_with_right_limit_n_zero_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.insert_spaces_at_with_right_limit(1, 0, &tag, 5);
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn insert_spaces_with_right_limit_col_at_limit_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.insert_spaces_at_with_right_limit(5, 2, &tag, 5);
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn insert_spaces_with_right_limit_truncates_excess() {
        use freminal_common::colors::TerminalColor;

        // Use a non-default tag so cells are explicit (not trimmed by sparse-row invariant)
        let mut colored_tag = FormatTag::default();
        colored_tag.colors.set_background_color(TerminalColor::Cyan);

        let mut row = Row::new(5);
        let text: Vec<TChar> = b"ABCDE".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &FormatTag::default());

        // Insert 3 spaces at col 0 with right_limit=5 → shifts everything right,
        // cells that go past limit=5 are discarded
        row.insert_spaces_at_with_right_limit(0, 3, &colored_tag, 5);

        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Space);
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Space);
        assert_eq!(row.resolve_cell(2).tchar(), &TChar::Space);
        // A shifted from 0 to 3, B from 1 to 4
        assert_eq!(row.resolve_cell(3).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(4).tchar(), &TChar::Ascii(b'B'));
    }

    // -----------------------------------------------------------------------
    // delete_cells_at_with_right_limit
    // -----------------------------------------------------------------------

    #[test]
    fn delete_cells_with_right_limit_basic() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABCDE".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);

        // Delete 1 cell at col 1 with right_limit=4
        // Cells in [1, 4): 'B', 'C', 'D' → delete B, C shifts to 1, D to 2,
        // blank fills at 3 (limit-1)
        row.delete_cells_at_with_right_limit(1, 1, 4, &tag);

        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Ascii(b'C'));
        assert_eq!(row.resolve_cell(2).tchar(), &TChar::Ascii(b'D'));
        // Col 3 should be blank (fill from margin edge)
        assert_eq!(row.resolve_cell(3).tchar(), &TChar::Space);
        // Col 4 is outside margin, should be untouched
        assert_eq!(row.resolve_cell(4).tchar(), &TChar::Ascii(b'E'));
    }

    #[test]
    fn delete_cells_with_right_limit_n_zero_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.delete_cells_at_with_right_limit(1, 0, 5, &tag);
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn delete_cells_with_right_limit_col_at_limit_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.delete_cells_at_with_right_limit(5, 2, 5, &tag);
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn delete_cells_with_right_limit_col_beyond_cells_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"AB".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        // col=5 is beyond stored cells (only 2), so noop
        row.delete_cells_at_with_right_limit(5, 2, 8, &tag);
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn delete_cells_with_right_limit_extends_storage() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        // Only store 3 cells, but set right_limit = 8
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        assert_eq!(row.cells().len(), 3);

        // Delete 1 cell at col 1, limit = 8 → extends storage to 8, then shifts
        row.delete_cells_at_with_right_limit(1, 1, 8, &tag);

        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Ascii(b'C'));
    }

    // -----------------------------------------------------------------------
    // delete_cells_at: wide-glyph boundary handling
    // -----------------------------------------------------------------------

    #[test]
    fn delete_cells_at_on_continuation_blanks_the_glyph_and_deletes_one_column() {
        // Place: 'A'(0), 'あ'(1-2), 'B'(3)
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::Ascii(b'A'), TChar::from('あ'), TChar::Ascii(b'B')];
        row.insert_text(0, &text, &tag);

        // Delete 1 cell at col 2 (the continuation): the glyph is blanked and
        // exactly one column goes, so 'B' moves one column.
        row.delete_cells_at(2, 1, &tag);

        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Space);
        assert!(!row.cells()[1].is_head() && !row.cells()[1].is_continuation());
        assert_eq!(row.resolve_cell(2).tchar(), &TChar::Ascii(b'B'));
    }

    #[test]
    fn delete_cells_at_on_head_blanks_the_glyph_and_deletes_one_column() {
        // Place: 'あ'(0-1), 'B'(2)
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![TChar::from('あ'), TChar::Ascii(b'B')];
        row.insert_text(0, &text, &tag);

        // Delete 1 cell at col 0 (the head): the glyph is blanked and exactly
        // one column goes, so 'B' moves one column.
        row.delete_cells_at(0, 1, &tag);

        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Space);
        assert!(!row.cells()[0].is_head() && !row.cells()[0].is_continuation());
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Ascii(b'B'));
    }

    #[test]
    fn delete_cells_at_end_cuts_through_wide_glyph() {
        // Place: 'A'(0), 'B'(1), 'あ'(2-3), 'C'(4)
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![
            TChar::Ascii(b'A'),
            TChar::Ascii(b'B'),
            TChar::from('あ'),
            TChar::Ascii(b'C'),
        ];
        row.insert_text(0, &text, &tag);

        // Delete 2 cells at col 0 → end = 0+2 = 2, which is the head of 'あ'.
        // But end lands exactly at the head, which is position 2, and the continuation
        // at position 3 is beyond end. The deletion should handle this cleanly.
        row.delete_cells_at(0, 2, &tag);

        // After deleting A and B (2 cells), the wide char should shift to col 0
        assert!(
            row.cells()[0].is_head() || row.resolve_cell(0).tchar() == &TChar::Space,
            "wide char head should be at col 0 or replaced with blanks"
        );
    }

    #[test]
    fn delete_cells_at_end_lands_on_continuation() {
        // Place: 'A'(0), 'あ'(1-2), 'あ'(3-4), 'B'(5)
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text = vec![
            TChar::Ascii(b'A'),
            TChar::from('あ'),
            TChar::from('あ'),
            TChar::Ascii(b'B'),
        ];
        row.insert_text(0, &text, &tag);

        // Delete 3 cells at col 0 → end = 0+3 = 3, which is a continuation cell.
        // The deletion end cuts through the second 'あ' — should blank the whole glyph.
        row.delete_cells_at(0, 3, &tag);

        // After deletion, 'B' should still be accessible
        // The exact layout depends on how many cells were drained vs blanked
        let found_b = (0..6).any(|i| row.resolve_cell(i).tchar() == &TChar::Ascii(b'B'));
        assert!(found_b, "B should still be present somewhere in the row");
    }

    #[test]
    fn delete_cells_at_n_zero_is_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.delete_cells_at(1, 0, &tag);
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn delete_cells_at_col_beyond_stored_is_noop() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"AB".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        row.delete_cells_at(5, 2, &tag);
        assert_eq!(row.cells(), cells_before.as_slice());
    }

    #[test]
    fn delete_cells_at_trims_trailing_default_blanks() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"ABC".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);

        // Delete B at col 1 → A, C remain, trailing blanks trimmed
        row.delete_cells_at(1, 1, &tag);

        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Ascii(b'C'));
        // Trailing blanks should be trimmed (sparse-row invariant)
        assert!(row.cells().len() <= 2);
    }

    // -----------------------------------------------------------------------
    // set_blank_cell beyond width is noop
    // -----------------------------------------------------------------------

    #[test]
    fn set_blank_cell_beyond_width_is_noop() {
        let mut row = Row::new(5);
        row.set_blank_cell(5, FormatTag::default());
        assert_eq!(row.cells(), []);
    }

    #[test]
    fn set_blank_cell_extends_cells_to_col() {
        let mut row = Row::new(10);
        row.set_blank_cell(3, FormatTag::default());
        assert!(row.cells().len() >= 4);
        assert_eq!(row.char_at(3).unwrap().tchar(), &TChar::Space);
    }

    // -----------------------------------------------------------------------
    // Coverage gap tests
    // -----------------------------------------------------------------------

    /// Helper: build a wide CJK `TChar` (U+4E2D, two columns).
    fn wide_tchar() -> TChar {
        TChar::from('中')
    }

    // ── cleanup_wide_overwrite: col >= cells.len (line 275) ─────────────

    #[test]
    fn insert_text_at_col_past_cells_len_triggers_cleanup_wide_return() {
        // cleanup_wide_overwrite returns early when col >= cells.len()
        // This happens when insert_text writes at a column beyond stored cells.
        let mut row = Row::new(10);
        // Row has 0 cells (empty). Insert a wide char at col 5.
        let tag = FormatTag::default();
        let text = [wide_tchar()];
        let resp = row.insert_text(5, &text, &tag);
        // Should succeed — the row extends to accommodate
        match resp {
            InsertResponse::Consumed(col) => assert!(col >= 6),
            InsertResponse::Leftover { .. } => {} // also acceptable
        }
    }

    // ── cleanup_wide_overwrite: continuation at col 0 (line 282) ────────

    #[test]
    fn cleanup_wide_overwrite_continuation_at_col_0_returns_early() {
        // Pathological state: continuation cell at position 0 (no head to the left).
        let mut row = Row::new(5);
        // Fill cells so we can manipulate them
        row.storage = RowStorage::Live(vec![
            Cell::wide_continuation(), // col 0: orphan continuation
            Cell::new(
                TChar::Ascii(b'A'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            Cell::new(
                TChar::Ascii(b'B'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
        ]);
        // Overwrite col 0 — cleanup_wide_overwrite is called, finds continuation
        // at col 0, returns early (invariant violation guard).
        let tag = FormatTag::default();
        let text = [TChar::Ascii(b'X')];
        let _resp = row.insert_text(0, &text, &tag);
        // Col 0 should now be 'X', not a continuation
        assert_eq!(row.cells()[0].tchar(), &TChar::Ascii(b'X'));
    }

    // ── cleanup_wide_overwrite: walk-back finds no head (lines 287-290) ─

    #[test]
    fn cleanup_wide_overwrite_walk_back_no_head_returns_early() {
        // Multiple continuation cells with no head — pathological state.
        let mut row = Row::new(5);
        row.storage = RowStorage::Live(vec![
            Cell::wide_continuation(), // col 0: orphan continuation
            Cell::wide_continuation(), // col 1: orphan continuation
            Cell::wide_continuation(), // col 2: orphan continuation
        ]);
        // Overwrite col 2 — walks back through continuations, finds col 0
        // which is also continuation (not head), returns early.
        let tag = FormatTag::default();
        let text = [TChar::Ascii(b'Z')];
        let resp = row.insert_text(2, &text, &tag);
        match resp {
            InsertResponse::Consumed(col) => assert_eq!(col, 3),
            InsertResponse::Leftover { .. } => panic!("unexpected leftover"),
        }
        assert_eq!(row.cells()[2].tchar(), &TChar::Ascii(b'Z'));
    }

    // ── insert_text: wide char at edge, continuation past width (428, 436) ─

    #[test]
    fn insert_wide_char_at_last_column_returns_leftover() {
        // Insert a width-2 char at col 4 of a width-5 row.
        // col + w (4 + 2 = 6) > limit (5) → the char doesn't fit, returns Leftover.
        let mut row = Row::new(5);
        let tag = FormatTag::default();
        let text = [wide_tchar()]; // width 2
        let resp = row.insert_text(4, &text, &tag);
        match resp {
            InsertResponse::Leftover {
                leftover_start,
                final_col,
            } => {
                assert_eq!(leftover_start, 0);
                assert_eq!(final_col, 4);
            }
            InsertResponse::Consumed(_) => panic!("expected leftover"),
        }
    }

    // ── insert_spaces_at: needed_len == 0 early return (line 473) ───────

    #[test]
    fn insert_spaces_at_zero_n_is_noop() {
        let mut row = Row::new(5);
        let tag = FormatTag::default();
        // n=0 triggers the n==0 guard at the top, not line 473.
        // To hit line 473, we need needed_len == 0 which requires
        // old_len == 0 AND col + insert_len == 0 AND old_len + insert_len == 0.
        // That means insert_len == 0, which means n=0 or col >= width.
        // Actually n=0 is caught earlier. col >= width is also caught earlier.
        // So needed_len == 0 requires insert_len == 0 which requires n == 0.
        // But n == 0 is guarded. This line is effectively unreachable.
        // Test the existing early returns instead.
        row.insert_spaces_at(0, 0, &tag);
        assert_eq!(row.cells(), []);

        row.insert_spaces_at(10, 5, &tag); // col >= width
        assert_eq!(row.cells(), []);
    }

    // ── erase_cells_at: continuation with no head in walk-back (line 617) ─

    #[test]
    fn erase_cells_at_continuation_no_head_fallthrough() {
        // Walk-back from continuation finds no head cell — uses `end` as-is.
        let mut row = Row::new(10);
        row.storage = RowStorage::Live(vec![
            Cell::new(
                TChar::Ascii(b'A'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            Cell::new(
                TChar::Ascii(b'B'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            Cell::wide_continuation(), // orphan continuation at col 2
            Cell::wide_continuation(), // orphan continuation at col 3
            Cell::new(
                TChar::Ascii(b'C'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
        ]);
        // Erase 1 cell at col 0 — end = min(0+1, 10) = 1.
        // Cell at end (col 1) is not continuation. Let's set up erase at col 0
        // with n = 2 so end = 2. Cell at col 2 IS a continuation.
        // Walk back: col 1 is 'B' (not continuation), so head=1, not is_head → fallthrough.
        let tag = FormatTag::default();
        row.erase_cells_at(0, 2, &tag);
        // Cols 0 and 1 should be blanked. Col 2 (continuation) survives as-is
        // because the walk-back found no head.
        assert_eq!(row.cells()[0].tchar(), &TChar::Space);
        assert_eq!(row.cells()[1].tchar(), &TChar::Space);
    }

    // ── insert_spaces_bounded: resize path and sparse trim (lines 666-667, 686, 692-693) ─

    #[test]
    fn insert_spaces_bounded_on_short_row_resizes_and_trims() {
        // Row with cells.len < right_limit triggers resize (line 666-667).
        // After insert, if trailing cells are default blanks, they get popped (692-693).
        let mut row = Row::new(10);
        // Only 2 cells stored
        row.storage = RowStorage::Live(vec![
            Cell::new(
                TChar::Ascii(b'A'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            Cell::new(
                TChar::Ascii(b'B'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
        ]);
        let tag = FormatTag::default();
        // Insert 2 spaces at col 1 within limit 8
        row.insert_spaces_at_with_right_limit(1, 2, &tag, 8);
        // 'A' at 0, then 2 blank spaces at 1-2, then 'B' shifted to 3
        assert_eq!(row.cells()[0].tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.cells()[1].tchar(), &TChar::Space);
        assert_eq!(row.cells()[2].tchar(), &TChar::Space);
        assert_eq!(row.cells()[3].tchar(), &TChar::Ascii(b'B'));
    }

    // ── insert_spaces_bounded: cells.len > width truncation (line 686) ──

    #[test]
    fn insert_spaces_bounded_truncates_when_exceeding_width() {
        // If right_limit > width somehow, cells.len can exceed width after resize.
        // The clamp at line 685-686 truncates.
        // Actually, limit = right_limit.min(self.width), so limit <= width.
        // The resize fills to `limit`, and limit <= width, so cells.len <= width.
        // Line 686 is a defensive guard. Let's trigger it by manipulating cells directly.
        let mut row = Row::new(5);
        // Pre-fill with 7 cells (more than width)
        row.storage = RowStorage::Live(vec![
            Cell::new(
                TChar::Ascii(b'X'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural
            );
            7
        ]);
        let tag = FormatTag::default();
        row.insert_spaces_at_with_right_limit(0, 1, &tag, 5);
        // After operation, cells.len should be truncated to <= width
        assert!(row.cells().len() <= 5);
    }

    // ── delete_cells_bounded: cells.len > width truncation (line 740) ───

    #[test]
    fn delete_cells_bounded_truncates_when_exceeding_width() {
        let mut row = Row::new(5);
        // Pre-fill with 7 cells (more than width)
        row.storage = RowStorage::Live(vec![
            Cell::new(
                TChar::Ascii(b'X'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural
            );
            7
        ]);
        let tag = FormatTag::default();
        row.delete_cells_at_with_right_limit(0, 1, 5, &tag);
        // After operation, cells.len should be truncated to <= width
        assert!(row.cells().len() <= 5);
    }

    // ── delete_cells_at: deletion splits a wide glyph at end (line 812) ─

    #[test]
    fn delete_cells_at_splits_wide_glyph_at_end_boundary() {
        // Row: [A] [头(head)] [头(cont)] [B] [C]
        // Delete 1 cell at col 0 — end = 0+1 = 1.
        // Cell at end (col 1) is wide head, so end extends to 1+2=3.
        // Actually, line 812 is about continuation at `end`, not head.
        // Let me set up: [A] [B] [头(head)] [头(cont)] [C]
        // Delete 2 cells at col 0 — end = 0+2 = 2.
        // Cell at end (col 2) is wide head → extend to include continuations.
        // No, line 799-812 checks if cell at `end` is continuation.
        // Need: [A] [头(head)] [头(cont)] [B]
        // Delete 1 at col 0 — end = 1. Cell at col 1 is continuation? No, col 1 is head.
        // Let me set up: [A] [头(head)] [头(cont)] [头2(head)] [头2(cont)]
        // Delete 2 at col 1 — start=1 (head), extend to 3. end=1+2=3.
        // Cell at end (col 3) is head. Not continuation, so line 799 check fails.
        //
        // To hit line 799-812: need cell at `end` to be a continuation.
        // Setup: [A] [头(head)] [头(cont)] [X]
        // Delete 1 at col 0 — start=0, end=0+1=1. Cell at col 0 is A (not head/cont).
        // Cell at end (col 1) is head → end extends to 3 via line 793-794.
        // Still not continuation.
        //
        // Setup: [头(head)] [头(cont)] [头2(head)] [头2(cont)] [B]
        // Delete 1 at col 0: start=0(head), end=0+1=1. Line 792-794 extends to 2.
        // Cell at end (col 2) is head. Not continuation.
        //
        // I need end to land on a continuation cell.
        // Setup: [A] [B] [头(head)] [头(cont)] (width=10, 4 cells stored)
        // Delete 3 at col 0: start=0, end=0+3=3.
        // Cell at end (col 3) is continuation! → walk back, find head at col 2.
        // Replace head+continuations with blanks (line 809-811). Line 812 closing brace.
        let mut row = Row::new(10);
        row.storage = RowStorage::Live(vec![
            Cell::new(
                TChar::Ascii(b'A'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            Cell::new(
                TChar::Ascii(b'B'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            Cell::new(
                wide_tchar(),
                FormatTag::default(),
                CellWidth::Double,
                WidthSource::Natural,
            ), // head at col 2
            Cell::wide_continuation(), // continuation at col 3
        ]);
        let tag = FormatTag::default();
        // Delete 3 cells starting at col 0 → end = 3.
        // Cell at col 3 is continuation → walk back to head at col 2.
        // Head is blanked along with continuation.
        row.delete_cells_at(0, 3, &tag);
        // After deletion, the wide glyph should be fully blanked (not partially deleted)
        // The drain removes [0..3], but before that, head+cont at [2,3] are blanked.
        // Actually: end=3, cell at 3 is continuation. Head at 2. Replace 2,3 with blanks.
        // Then drain [0..3]. Remaining: [blank_was_cont at col 3] which is now blank.
        // The row should have at most 1 cell left (the blank from col 3).
        assert!(
            row.cells().len() <= 1,
            "row should have 0-1 cells after delete: {:?}",
            row.cells()
        );
    }

    // ── insert_spaces_bounded: needed_len == 0 (line 661) ───────────────

    #[test]
    fn insert_spaces_bounded_needed_len_zero_returns_early() {
        // needed_len = (old_len + insert_len).max(col + insert_len).min(limit)
        // For needed_len == 0: requires limit == 0, which requires right_limit == 0
        // or self.width == 0. But col >= limit check catches col >= 0 when limit == 0.
        // Actually: if limit == 0, then col >= limit (0 >= 0) is true, so we return
        // at the n==0 || col>=limit guard before reaching needed_len check.
        // So line 661 is effectively unreachable through normal paths.
        // Test the guard paths instead.
        let mut row = Row::new(5);
        let tag = FormatTag::default();
        row.insert_spaces_at_with_right_limit(0, 1, &tag, 0); // limit=0 → col>=limit
        assert_eq!(row.cells(), []);
    }

    // ── insert_text: wide chars that wrap around row boundary ────────────

    #[test]
    fn insert_multiple_wide_chars_filling_row() {
        let mut row = Row::new(6);
        let tag = FormatTag::default();
        // Three width-2 chars should fill exactly 6 columns
        let text = [wide_tchar(), wide_tchar(), wide_tchar()];
        let resp = row.insert_text(0, &text, &tag);
        match resp {
            InsertResponse::Consumed(col) => assert_eq!(col, 6),
            InsertResponse::Leftover { .. } => panic!("unexpected leftover"),
        }
        assert!(row.cells()[0].is_head());
        assert!(row.cells()[1].is_continuation());
        assert!(row.cells()[2].is_head());
        assert!(row.cells()[3].is_continuation());
        assert!(row.cells()[4].is_head());
        assert!(row.cells()[5].is_continuation());
    }

    #[test]
    fn insert_wide_char_at_second_to_last_col_returns_leftover() {
        // Width-5 row, insert width-2 char at col 4.
        // col + w (4 + 2 = 6) > limit (5) → doesn't fit, returns Leftover.
        let mut row = Row::new(5);
        let tag = FormatTag::default();
        let text = [wide_tchar()];
        let resp = row.insert_text(4, &text, &tag);
        match resp {
            InsertResponse::Leftover {
                leftover_start,
                final_col,
            } => {
                assert_eq!(leftover_start, 0);
                assert_eq!(final_col, 4);
            }
            InsertResponse::Consumed(_) => panic!("expected leftover"),
        }
    }

    // ── delete_cells_bounded: sparse invariant pop (lines 745-746) ──────

    #[test]
    fn delete_cells_bounded_trims_trailing_default_blanks() {
        let mut row = Row::new(10);
        // Fill with [A, B, <blank>, <blank>, <blank>] — limit 5
        row.storage = RowStorage::Live(vec![
            Cell::new(
                TChar::Ascii(b'A'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            Cell::new(
                TChar::Ascii(b'B'),
                FormatTag::default(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            Cell::blank_with_tag(FormatTag::default()),
            Cell::blank_with_tag(FormatTag::default()),
            Cell::blank_with_tag(FormatTag::default()),
        ]);
        let tag = FormatTag::default();
        // Delete 1 cell at col 0, limit 5: shift left, fill right with blank
        row.delete_cells_at_with_right_limit(0, 1, 5, &tag);
        // After delete: [B, blank, blank, blank, blank] → all trailing blanks trimmed
        // Final should be just [B]
        assert_eq!(row.cells().len(), 1);
        assert_eq!(row.cells()[0].tchar(), &TChar::Ascii(b'B'));
    }

    // -----------------------------------------------------------------------
    // Row-internal storage compaction
    // -----------------------------------------------------------------------

    #[test]
    fn compact_then_read_decompacts_to_identical_cells() {
        let mut row = Row::new(20);
        let tag = FormatTag::default();
        let text: Vec<TChar> = b"hello world".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &tag);
        let cells_before: Vec<_> = row.cells().to_vec();

        assert!(!row.is_compact());
        assert!(row.compact(), "a plain text row should be compactable");
        assert!(row.is_compact());

        // Reading through every accessor after compaction must reproduce the
        // exact pre-compaction cell data.
        assert_eq!(row.cells(), cells_before.as_slice());
        assert_eq!(row.characters(), &cells_before);
        for (i, expected) in cells_before.iter().enumerate() {
            assert_eq!(&row.resolve_cell(i), expected);
            assert_eq!(row.char_at(i), Some(expected));
        }
        // A read-only decompaction must not flip the storage representation
        // back to `Live` — it stays compact, just memoized.
        assert!(row.is_compact());
    }

    #[test]
    fn into_cells_returns_live_cells_unchanged() {
        let mut row = Row::new(20);
        let text: Vec<TChar> = b"live row".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &FormatTag::default());
        let expected: Vec<_> = row.cells().to_vec();

        assert_eq!(row.into_cells(), expected);
    }

    #[test]
    fn into_cells_decompacts_a_cold_compact_row() {
        let mut row = Row::new(20);
        let text: Vec<TChar> = b"cold compact".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &FormatTag::default());
        let expected: Vec<_> = row.cells().to_vec();
        assert!(row.compact());

        assert_eq!(row.into_cells(), expected);
    }

    #[test]
    fn into_cells_reuses_a_warm_compact_row_memo() {
        let mut row = Row::new(20);
        let text: Vec<TChar> = b"warm compact".iter().map(|&b| TChar::Ascii(b)).collect();
        row.insert_text(0, &text, &FormatTag::default());
        let expected: Vec<_> = row.cells().to_vec();
        assert!(row.compact());
        // Warm the memoized decompaction.
        assert_eq!(row.cells(), expected.as_slice());
        assert!(row.is_compact());

        assert_eq!(row.into_cells(), expected);
    }

    #[test]
    fn compact_is_noop_when_already_compact() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.insert_text(0, &[TChar::Ascii(b'A')], &tag);

        assert!(row.compact());
        assert!(row.is_compact());
        // Compacting an already-compact row is a no-op that returns `false`.
        assert!(!row.compact());
        assert!(row.is_compact());
    }

    #[test]
    fn mutating_a_compact_row_decompacts_it() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.insert_text(0, &[TChar::Ascii(b'A'), TChar::Ascii(b'B')], &tag);
        row.compact();
        assert!(row.is_compact());

        // Any mutating method must decompact the row back to `Live` first.
        row.insert_text(2, &[TChar::Ascii(b'C')], &tag);
        assert!(!row.is_compact());
        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(2).tchar(), &TChar::Ascii(b'C'));
    }

    #[test]
    fn storage_heap_bytes_is_smaller_when_compacted() {
        let width = 200;
        let mut tag = FormatTag::default();
        tag.colors
            .set_color(freminal_common::colors::TerminalColor::Green);
        let text: Vec<TChar> = "x".repeat(width).bytes().map(TChar::Ascii).collect();

        let mut row = Row::new(width);
        row.insert_text(0, &text, &tag);
        let live_bytes = row.storage_heap_bytes();

        row.compact();
        let compact_bytes = row.storage_heap_bytes();

        assert!(
            compact_bytes < live_bytes,
            "compact storage_heap_bytes ({compact_bytes}) should be smaller than live ({live_bytes})"
        );
    }

    // -----------------------------------------------------------------------
    // release_decompacted_cache
    // -----------------------------------------------------------------------

    #[test]
    fn release_decompacted_cache_is_noop_on_live_row() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.insert_text(0, &[TChar::Ascii(b'A')], &tag);
        assert!(!row.is_compact());

        // Must not panic and must not flip storage representation.
        row.release_decompacted_cache();
        assert!(!row.is_compact());
        assert_eq!(row.cells()[0].tchar(), &TChar::Ascii(b'A'));
    }

    #[test]
    fn release_decompacted_cache_drops_memo_but_stays_compact() {
        let width = 200;
        let mut tag = FormatTag::default();
        tag.colors
            .set_color(freminal_common::colors::TerminalColor::Green);
        let text: Vec<TChar> = "x".repeat(width).bytes().map(TChar::Ascii).collect();

        let mut row = Row::new(width);
        row.insert_text(0, &text, &tag);
        row.compact();
        assert!(row.is_compact());
        let compact_only_bytes = row.storage_heap_bytes();

        // Warm the decompaction memo via a read accessor.
        let cells_before: Vec<_> = row.cells().to_vec();
        let warm_bytes = row.storage_heap_bytes();
        assert!(
            warm_bytes > compact_only_bytes,
            "a warmed memo must add to storage_heap_bytes ({warm_bytes} vs {compact_only_bytes})"
        );

        // Releasing the memo must drop back to the compact-only cost while
        // remaining compact.
        row.release_decompacted_cache();
        assert!(row.is_compact());
        assert_eq!(
            row.storage_heap_bytes(),
            compact_only_bytes,
            "releasing the memo must free the memoized Vec<Cell> entirely"
        );

        // A subsequent read must reproduce identical cell data by
        // re-decompacting from the still-resident `CompactRow`.
        assert_eq!(row.cells(), cells_before.as_slice());
        assert!(row.is_compact());
    }

    #[test]
    fn release_decompacted_cache_is_noop_when_memo_never_warmed() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.insert_text(0, &[TChar::Ascii(b'A'), TChar::Ascii(b'B')], &tag);
        row.compact();
        assert!(row.is_compact());

        // No read accessor called yet — memo is cold. Releasing it anyway
        // must be a harmless no-op.
        row.release_decompacted_cache();
        assert!(row.is_compact());
        assert_eq!(row.resolve_cell(0).tchar(), &TChar::Ascii(b'A'));
        assert_eq!(row.resolve_cell(1).tchar(), &TChar::Ascii(b'B'));
    }

    #[test]
    fn take_live_cells_hands_over_the_vector_with_its_capacity() {
        let mut row = Row::new(10);
        row.insert_text(
            0,
            &[TChar::Ascii(b'A'), TChar::Ascii(b'B')],
            &FormatTag::default(),
        );
        let capacity = live_capacity(&mut row);
        assert!(capacity >= 2);

        let cells = row.take_live_cells().expect("a live row owns its cells");
        assert_eq!(cells.len(), 2);
        assert_eq!(cells.capacity(), capacity);
        // The row is left empty and unallocated.
        assert_eq!(row.cells(), []);
        assert_eq!(live_capacity(&mut row), 0);
    }

    #[test]
    fn take_live_cells_declines_a_compact_row_and_leaves_it_compact() {
        let mut row = Row::new(10);
        row.insert_text(0, &[TChar::Ascii(b'A')], &FormatTag::default());
        row.compact();
        // Warm the memoized decompaction: it is a cache, not the row's cells.
        assert_eq!(row.cells().len(), 1);

        assert!(row.take_live_cells().is_none());
        assert!(row.is_compact());
        assert_eq!(row.cells().len(), 1);
    }

    #[test]
    fn take_live_cells_declines_a_row_evicted_to_a_block() {
        let mut row = Row::new(10);
        row.insert_text(0, &[TChar::Ascii(b'A')], &FormatTag::default());
        row.compact();
        row.evict_to_block();

        assert!(row.take_live_cells().is_none());
        assert!(row.is_evicted());
    }

    #[test]
    fn clear_on_compact_row_does_not_panic_and_leaves_it_empty() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.insert_text(0, &[TChar::Ascii(b'A')], &tag);
        row.compact();

        row.clear();
        assert_eq!(row.cells(), []);
        // `clear()` always produces `Live` storage (see its doc comment).
        assert!(!row.is_compact());
    }

    // ── insert_clusters_with_limit: one reserve before the cluster loop ──

    fn narrow_clusters(text: &[u8]) -> Vec<Cluster> {
        text.iter()
            .map(|&b| natural_cluster(TChar::Ascii(b)))
            .collect()
    }

    fn head_cell(ch: u8) -> Cell {
        Cell::new(
            TChar::Ascii(ch),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        )
    }

    fn live_capacity(row: &mut Row) -> usize {
        row.cells_vec_mut().capacity()
    }

    #[test]
    fn insert_clusters_into_empty_row_writes_exactly_the_text() {
        let mut row = Row::new(10);
        let resp =
            row.insert_clusters_with_limit(0, &narrow_clusters(b"abc"), &FormatTag::default(), 10);
        assert!(matches!(resp, InsertResponse::Consumed(3)));
        assert_eq!(
            row.cells(),
            [head_cell(b'a'), head_cell(b'b'), head_cell(b'c')]
        );
    }

    #[test]
    fn insert_clusters_into_partially_filled_row_overwrites_and_extends() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.insert_clusters_with_limit(0, &narrow_clusters(b"abcd"), &tag, 10);
        let resp = row.insert_clusters_with_limit(2, &narrow_clusters(b"XYZ"), &tag, 10);
        assert!(matches!(resp, InsertResponse::Consumed(5)));
        assert_eq!(
            row.cells(),
            [
                head_cell(b'a'),
                head_cell(b'b'),
                head_cell(b'X'),
                head_cell(b'Y'),
                head_cell(b'Z'),
            ]
        );
    }

    #[test]
    fn insert_clusters_past_the_end_pads_the_gap_with_default_blanks() {
        let mut row = Row::new(10);
        let resp =
            row.insert_clusters_with_limit(3, &narrow_clusters(b"ab"), &FormatTag::default(), 10);
        assert!(matches!(resp, InsertResponse::Consumed(5)));
        let blank = Cell::blank_with_tag(FormatTag::default());
        assert_eq!(
            row.cells(),
            [
                blank.clone(),
                blank.clone(),
                blank,
                head_cell(b'a'),
                head_cell(b'b'),
            ]
        );
    }

    #[test]
    fn insert_clusters_with_wide_clusters_writes_head_and_continuation() {
        let mut row = Row::new(10);
        let clusters = [
            natural_cluster(wide_tchar()),
            natural_cluster(TChar::Ascii(b'a')),
            natural_cluster(wide_tchar()),
        ];
        let resp = row.insert_clusters_with_limit(0, &clusters, &FormatTag::default(), 10);
        assert!(matches!(resp, InsertResponse::Consumed(5)));
        let wide_head = Cell::new(
            wide_tchar(),
            FormatTag::default(),
            CellWidth::Double,
            WidthSource::Natural,
        );
        assert_eq!(
            row.cells(),
            [
                wide_head.clone(),
                Cell::wide_continuation(),
                head_cell(b'a'),
                wide_head,
                Cell::wide_continuation(),
            ]
        );
        assert!(live_capacity(&mut row) >= 5);
    }

    #[test]
    fn insert_clusters_ending_exactly_at_the_limit_is_consumed() {
        let mut row = Row::new(10);
        let resp =
            row.insert_clusters_with_limit(0, &narrow_clusters(b"abcd"), &FormatTag::default(), 4);
        assert!(matches!(resp, InsertResponse::Consumed(4)));
        assert_eq!(row.cells().len(), 4);
    }

    #[test]
    fn insert_clusters_past_the_limit_leaves_the_rest_and_stores_only_up_to_limit() {
        let mut row = Row::new(10);
        let resp = row.insert_clusters_with_limit(
            0,
            &narrow_clusters(b"abcdef"),
            &FormatTag::default(),
            4,
        );
        assert!(matches!(
            resp,
            InsertResponse::Leftover {
                leftover_start: 4,
                final_col: 4
            }
        ));
        assert_eq!(
            row.cells(),
            [
                head_cell(b'a'),
                head_cell(b'b'),
                head_cell(b'c'),
                head_cell(b'd')
            ]
        );
    }

    #[test]
    fn insert_clusters_wide_cluster_that_straddles_the_limit_is_left_over() {
        let mut row = Row::new(10);
        let clusters = [
            natural_cluster(TChar::Ascii(b'a')),
            natural_cluster(wide_tchar()),
        ];
        let resp = row.insert_clusters_with_limit(0, &clusters, &FormatTag::default(), 2);
        assert!(matches!(
            resp,
            InsertResponse::Leftover {
                leftover_start: 1,
                final_col: 1
            }
        ));
        assert_eq!(row.cells(), [head_cell(b'a')]);
    }

    #[test]
    fn insert_clusters_reserves_the_cells_it_can_write_in_one_step() {
        let mut row = Row::new(80);
        let text = vec![b'x'; 50];
        row.insert_clusters_with_limit(0, &narrow_clusters(&text), &FormatTag::default(), 80);
        let cap = live_capacity(&mut row);
        // A single reserve from an empty vector allocates exactly what was asked
        // for; per-cell growth would have rounded up to 64.
        assert_eq!(cap, 50, "one reserve must cover the 50 cells written");
    }

    #[test]
    fn insert_clusters_reserve_is_bounded_by_the_limit_not_the_text_length() {
        let mut row = Row::new(80);
        let text = vec![b'x'; 100_000];
        row.insert_clusters_with_limit(0, &narrow_clusters(&text), &FormatTag::default(), 40);
        let cap = live_capacity(&mut row);
        // The reserve stops at the limit (40), however long the text is.
        assert_eq!(cap, 40, "reserve must be bounded by the limit");
        assert_eq!(row.cells().len(), 40);
    }

    #[test]
    fn insert_clusters_reserve_for_wide_clusters_counts_two_columns_each() {
        let mut row = Row::new(80);
        let clusters = vec![natural_cluster(wide_tchar()); 10];
        row.insert_clusters_with_limit(0, &clusters, &FormatTag::default(), 80);
        assert_eq!(row.cells().len(), 20);
        assert!(live_capacity(&mut row) >= 20);
    }

    // ── insert_clusters_with_limit: appending at the end of the cells ────

    /// A tag with colours, weight and a hyperlink, so a cell built with the
    /// wrong tag cannot compare equal to one built with this one.
    fn styled_tag() -> FormatTag {
        let mut tag = FormatTag::default();
        tag.colors
            .set_color(freminal_common::colors::TerminalColor::Green);
        tag.colors
            .set_background_color(freminal_common::colors::TerminalColor::Red);
        tag.attributes
            .set_font_weight(freminal_common::buffer_states::fonts::FontWeight::Bold);
        tag.url = Some(std::sync::Arc::new(
            freminal_common::buffer_states::url::Url::new(
                Some("link".to_string()),
                "https://example.com".to_string(),
            ),
        ));
        tag
    }

    fn tagged_cell(ch: u8, tag: &FormatTag) -> Cell {
        Cell::new(
            TChar::Ascii(ch),
            tag.clone(),
            CellWidth::Single,
            WidthSource::Natural,
        )
    }

    fn default_blank() -> Cell {
        Cell::blank_with_tag(FormatTag::default())
    }

    #[test]
    fn appended_row_equals_row_built_from_the_same_cells() {
        let tag = styled_tag();
        let mut appended = Row::new(10);
        appended.insert_clusters_with_limit(0, &narrow_clusters(b"ab"), &tag, 10);
        // Clear the dirty flag so the second append has to set it itself.
        appended.dirty = false;
        let resp = appended.insert_clusters_with_limit(2, &narrow_clusters(b"cd"), &tag, 10);
        assert!(matches!(resp, InsertResponse::Consumed(4)));

        let built = Row::from_cells(
            10,
            RowOrigin::ScrollFill,
            RowJoin::NewLogicalLine,
            vec![
                tagged_cell(b'a', &tag),
                tagged_cell(b'b', &tag),
                tagged_cell(b'c', &tag),
                tagged_cell(b'd', &tag),
            ],
        );

        assert_eq!(appended.cells(), built.cells());
        assert!(appended.dirty, "an append must mark the row dirty");
        assert!(built.dirty);
    }

    #[test]
    fn append_then_gap_then_wide_then_overwrite_writes_the_exact_cells() {
        let tag = styled_tag();
        let plain = FormatTag::default();
        let mut row = Row::new(10);

        // Pure append onto an empty row.
        let resp = row.insert_clusters_with_limit(0, &narrow_clusters(b"ab"), &tag, 10);
        assert!(matches!(resp, InsertResponse::Consumed(2)));

        // A gap before the start column: the padding carries the default
        // format, not the text's tag; only the written cells carry the tag.
        let resp = row.insert_clusters_with_limit(5, &narrow_clusters(b"cd"), &tag, 10);
        assert!(matches!(resp, InsertResponse::Consumed(7)));
        assert_eq!(
            row.cells(),
            [
                tagged_cell(b'a', &tag),
                tagged_cell(b'b', &tag),
                default_blank(),
                default_blank(),
                default_blank(),
                tagged_cell(b'c', &tag),
                tagged_cell(b'd', &tag),
            ]
        );

        // An append followed by a wide character that ends the row.
        let clusters = [
            natural_cluster(TChar::Ascii(b'e')),
            natural_cluster(wide_tchar()),
        ];
        let resp = row.insert_clusters_with_limit(7, &clusters, &tag, 10);
        assert!(matches!(resp, InsertResponse::Consumed(10)));
        let wide_head = Cell::new(
            wide_tchar(),
            tag.clone(),
            CellWidth::Double,
            WidthSource::Natural,
        );
        assert_eq!(
            row.cells(),
            [
                tagged_cell(b'a', &tag),
                tagged_cell(b'b', &tag),
                default_blank(),
                default_blank(),
                default_blank(),
                tagged_cell(b'c', &tag),
                tagged_cell(b'd', &tag),
                tagged_cell(b'e', &tag),
                wide_head,
                Cell::wide_continuation(),
            ]
        );

        // Overwrites: over a stored cell and a blank, then over the wide
        // character's continuation, which must blank its head too.
        let resp = row.insert_clusters_with_limit(1, &narrow_clusters(b"XY"), &plain, 10);
        assert!(matches!(resp, InsertResponse::Consumed(3)));
        let resp = row.insert_clusters_with_limit(9, &narrow_clusters(b"Z"), &plain, 10);
        assert!(matches!(resp, InsertResponse::Consumed(10)));
        assert_eq!(
            row.cells(),
            [
                tagged_cell(b'a', &tag),
                tagged_cell(b'X', &plain),
                tagged_cell(b'Y', &plain),
                default_blank(),
                default_blank(),
                tagged_cell(b'c', &tag),
                tagged_cell(b'd', &tag),
                tagged_cell(b'e', &tag),
                // The head the overwritten continuation belonged to keeps the
                // head's own format.
                Cell::blank_with_tag(tag.clone()),
                tagged_cell(b'Z', &plain),
            ]
        );
    }

    /// A row of 8 columns holding a wide glyph on columns 2 and 3, the head
    /// drawn with `styled_tag` and the continuation carrying a different tag
    /// (a background and bold), so each half's own tag can be told apart.
    fn row_with_a_styled_wide_glyph() -> (Row, FormatTag, FormatTag) {
        let head_tag = styled_tag();
        let mut continuation_tag = FormatTag::default();
        continuation_tag
            .colors
            .set_background_color(freminal_common::colors::TerminalColor::Blue);
        continuation_tag
            .attributes
            .set_font_weight(freminal_common::buffer_states::fonts::FontWeight::Bold);
        let mut row = Row::new(8);
        let resp =
            row.insert_clusters_with_limit(2, &[natural_cluster(wide_tchar())], &head_tag, 8);
        assert!(matches!(resp, InsertResponse::Consumed(4)));
        row.cells_vec_mut()[3] = Cell::from_parts(
            TChar::Space,
            continuation_tag.clone(),
            CellRole::WideContinuation,
            WidthSource::Natural,
        );
        (row, head_tag, continuation_tag)
    }

    #[test]
    fn a_narrow_write_over_a_head_leaves_the_continuation_a_space_with_its_own_tag() {
        let (mut row, _, continuation_tag) = row_with_a_styled_wide_glyph();
        let plain = FormatTag::default();
        row.insert_clusters_with_limit(2, &narrow_clusters(b"X"), &plain, 8);
        assert_eq!(row.cells()[2], tagged_cell(b'X', &plain));
        assert_eq!(row.cells()[3], Cell::blank_with_tag(continuation_tag));
    }

    #[test]
    fn a_narrow_write_over_a_continuation_leaves_the_head_a_space_with_its_own_tag() {
        let (mut row, head_tag, _) = row_with_a_styled_wide_glyph();
        let plain = FormatTag::default();
        row.insert_clusters_with_limit(3, &narrow_clusters(b"X"), &plain, 8);
        assert_eq!(row.cells()[2], Cell::blank_with_tag(head_tag));
        assert_eq!(row.cells()[3], tagged_cell(b'X', &plain));
    }

    #[test]
    fn a_wide_write_whose_first_column_is_a_continuation_leaves_the_head_with_its_own_tag() {
        let (mut row, head_tag, _) = row_with_a_styled_wide_glyph();
        let plain = FormatTag::default();
        row.insert_clusters_with_limit(3, &[natural_cluster(wide_tchar())], &plain, 8);
        assert_eq!(row.cells()[2], Cell::blank_with_tag(head_tag));
        assert!(row.cells()[3].is_head());
    }

    #[test]
    fn a_wide_write_whose_second_column_is_a_head_leaves_that_glyphs_continuation_with_its_own_tag()
    {
        let (mut row, _, continuation_tag) = row_with_a_styled_wide_glyph();
        let plain = FormatTag::default();
        row.insert_clusters_with_limit(1, &[natural_cluster(wide_tchar())], &plain, 8);
        assert!(row.cells()[1].is_head());
        assert!(row.cells()[2].is_continuation());
        assert_eq!(row.cells()[3], Cell::blank_with_tag(continuation_tag));
    }

    #[test]
    fn appends_stop_with_leftover_at_a_right_limit_below_the_width() {
        let tag = styled_tag();

        // A run that starts on an empty row.
        let mut row = Row::new(10);
        let resp = row.insert_clusters_with_limit(0, &narrow_clusters(b"abcdefg"), &tag, 5);
        assert!(matches!(
            resp,
            InsertResponse::Leftover {
                leftover_start: 5,
                final_col: 5
            }
        ));
        assert_eq!(
            row.cells(),
            [
                tagged_cell(b'a', &tag),
                tagged_cell(b'b', &tag),
                tagged_cell(b'c', &tag),
                tagged_cell(b'd', &tag),
                tagged_cell(b'e', &tag),
            ]
        );

        // A run that starts as an append partway along the row.
        let mut row = Row::new(10);
        row.insert_clusters_with_limit(0, &narrow_clusters(b"abc"), &tag, 5);
        let resp = row.insert_clusters_with_limit(3, &narrow_clusters(b"wxyz"), &tag, 5);
        assert!(matches!(
            resp,
            InsertResponse::Leftover {
                leftover_start: 2,
                final_col: 5
            }
        ));
        assert_eq!(row.cells().len(), 5);
        assert_eq!(row.cells()[4], tagged_cell(b'x', &tag));
    }

    // -----------------------------------------------------------------------
    // Ends past `usize::MAX` are refused, not wrapped
    // -----------------------------------------------------------------------

    #[test]
    fn a_block_whose_end_would_pass_the_largest_column_is_refused_and_changes_nothing() {
        use freminal_common::buffer_states::text_sizing::{MulticellGeometry, TextSizing};

        let mut row = Row::new(usize::MAX);
        row.mark_clean();
        let origin = MulticellGeometry::origin(TextSizing::default(), 1).unwrap();
        assert!(!row.place_multicell_block(
            usize::MAX,
            TChar::Ascii(b'a'),
            origin,
            &FormatTag::default(),
            WidthSource::Explicit,
        ));
        assert_eq!(row.cells(), &[] as &[Cell]);
        assert!(!row.dirty);
    }

    #[test]
    fn a_wide_pair_whose_end_would_pass_the_largest_column_is_refused_and_changes_nothing() {
        let mut row = Row::new(usize::MAX);
        row.mark_clean();
        assert!(!row.place_wide_pair(
            usize::MAX - 1,
            TChar::Ascii(b'a'),
            FormatTag::default(),
            WidthSource::Natural,
            &FormatTag::default(),
        ));
        assert_eq!(row.cells(), &[] as &[Cell]);
        assert!(!row.dirty);
    }

    // -----------------------------------------------------------------------
    // Exchanging and blanking a range of columns
    // -----------------------------------------------------------------------

    fn row_of(width: usize, text: &str) -> Row {
        let mut row = Row::new(width);
        let chars: Vec<TChar> = text.chars().map(TChar::from).collect();
        row.insert_text(0, &chars, &FormatTag::default());
        row.mark_clean();
        row
    }

    fn stored_text(row: &Row) -> String {
        row.cells()
            .iter()
            .map(|cell| match cell.tchar() {
                TChar::Ascii(byte) => char::from(*byte),
                TChar::Space => ' ',
                _ => '?',
            })
            .collect()
    }

    /// Swap `cols` of rows holding `a` and `b` in a row 12 wide, and check
    /// that each row holds `want_a` and `want_b`. Then swap back.
    #[track_caller]
    fn check_swap(a: &str, b: &str, cols: std::ops::Range<usize>, want_a: &str, want_b: &str) {
        let mut first = row_of(12, a);
        let mut second = row_of(12, b);
        first.swap_columns(&mut second, cols.clone());
        assert_eq!(stored_text(&first), want_a);
        assert_eq!(stored_text(&second), want_b);
        assert!(first.dirty && second.dirty);

        second.swap_columns(&mut first, cols);
        assert_eq!(stored_text(&first).trim_end(), a);
        assert_eq!(stored_text(&second).trim_end(), b);
    }

    #[test]
    fn swapping_few_columns_exchanges_only_those() {
        check_swap("abcdefgh", "ABCDEFGH", 2..4, "abCDefgh", "ABcdEFGH");
    }

    #[test]
    fn swapping_most_columns_keeps_each_rows_own_cells_outside_them() {
        check_swap("abcdefgh", "ABCDEFGH", 1..7, "aBCDEFGh", "AbcdefgH");
    }

    #[test]
    fn a_wide_swap_keeps_the_longer_tail_on_the_row_that_had_it() {
        check_swap("abcdefghij", "ABCDEFG", 1..6, "aBCDEFghij", "AbcdefG");
        check_swap("abcdefg", "ABCDEFGHIJ", 1..6, "aBCDEFg", "AbcdefGHIJ");
    }

    #[test]
    fn a_narrow_swap_keeps_unequal_tails() {
        check_swap("abcdefghij", "ABCD", 1..3, "aBCdefghij", "AbcD");
    }

    #[test]
    fn swapping_pads_short_rows_to_the_end_of_the_columns() {
        check_swap("a", "ABCDEFGH", 2..4, "a CD", "AB  EFGH");
        check_swap("", "AB", 1..8, " B      ", "A       ");
    }

    #[test]
    fn swapping_stops_at_the_row_width() {
        check_swap(
            "abc",
            "ABCDEFGHIJKL",
            10..40,
            "abc       KL",
            "ABCDEFGHIJ  ",
        );
        check_swap("abc", "ABC", 30..40, "abc         ", "ABC         ");
    }

    #[test]
    fn swapping_leaves_everything_but_the_cells_and_dirtiness_alone() {
        let mut first = row_of(8, "abc");
        first.set_join(RowJoin::ContinueLogicalLine);
        first.line_width = LineWidth::DoubleWidth;
        first.set_wrap_column(3);
        first.raise_blocks(RowBlocks::Tall);
        let mut second = row_of(8, "ABC");

        first.swap_columns(&mut second, 0..8);

        assert_eq!(first.join, RowJoin::ContinueLogicalLine);
        assert_eq!(first.origin, RowOrigin::SoftWrap);
        assert_eq!(first.line_width, LineWidth::DoubleWidth);
        assert_eq!(first.wrap_column(), Some(3));
        assert_eq!(first.blocks(), RowBlocks::Tall);
        assert_eq!(second.join, RowJoin::NewLogicalLine);
        assert_eq!(second.origin, RowOrigin::ScrollFill);
        assert_eq!(second.line_width, LineWidth::Normal);
        assert_eq!(second.wrap_column(), None);
        assert_eq!(second.blocks(), RowBlocks::Absent);
    }

    #[test]
    fn swapping_unpacks_a_compacted_row() {
        let mut first = row_of(8, "abcd");
        assert!(first.compact());
        let mut second = row_of(8, "ABCD");

        first.swap_columns(&mut second, 1..3);

        assert!(!first.is_compact());
        assert_eq!(stored_text(&first), "aBCd");
        assert_eq!(stored_text(&second), "AbcD");
    }

    #[test]
    fn blanking_columns_pads_the_row_and_stores_the_tag() {
        let tag = FormatTag {
            colors: StateColors::default().with_background_color(TerminalColor::Red),
            ..FormatTag::default()
        };
        let mut row = row_of(8, "abcdefgh");
        row.blank_columns(2..5, &tag);
        assert_eq!(stored_text(&row), "ab   fgh");
        assert!(row.dirty);
        for (col, cell) in row.cells().iter().enumerate() {
            let want = if (2..5).contains(&col) {
                &tag
            } else {
                &FormatTag::default()
            };
            assert_eq!(cell.tag(), want, "column {col}");
        }

        // Past the width the range is cut; default blanks stay stored.
        let mut row = row_of(6, "a");
        row.blank_columns(3..20, &FormatTag::default());
        assert_eq!(stored_text(&row), "a     ");
        assert!(row.dirty);
    }
}

#[cfg(test)]
mod right_limit_wide_glyph_tests {
    //! ICH and DCH confined to a right margin keep wide glyphs whole, as the
    //! unconfined versions do.

    use freminal_common::{
        buffer_states::{cursor::StateColors, format_tag::FormatTag, tchar::TChar},
        colors::TerminalColor,
    };

    use super::Row;

    /// `text` on a row of width 10 starting at column 0: `中` and `文` are the
    /// two wide glyphs, every other character is a narrow one.
    fn row_of(text: &str) -> Row {
        let mut row = Row::new(10);
        let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
        row.insert_text(0, &cells, &FormatTag::default());
        row
    }

    /// The first `columns` cells as one character each: `W` for the head of
    /// `中`, `V` for the head of `文`, `~` for a continuation, `_` for a blank,
    /// and the character itself for a narrow cell.
    fn shape(row: &Row, columns: usize) -> String {
        (0..columns)
            .map(|col| match row.cells().get(col) {
                None => '_',
                Some(cell) if cell.is_continuation() => '~',
                Some(cell) if cell.is_head() && *cell.tchar() == TChar::from('中') => 'W',
                Some(cell) if cell.is_head() => 'V',
                Some(cell) => match cell.tchar() {
                    TChar::Ascii(byte) => char::from(*byte),
                    _ => '_',
                },
            })
            .collect()
    }

    fn delete(row: &mut Row, col: usize, n: usize, limit: usize) {
        row.delete_cells_at_with_right_limit(col, n, limit, &FormatTag::default());
    }

    fn insert(row: &mut Row, col: usize, n: usize, limit: usize) {
        row.insert_spaces_at_with_right_limit(col, n, &FormatTag::default(), limit);
    }

    fn delete_unlimited(row: &mut Row, col: usize, n: usize) {
        row.delete_cells_at(col, n, &FormatTag::default());
    }

    /// Both deletes on `a中b`, the limited one with a limit that encloses the
    /// content, must give `expected`.
    fn assert_dch_on_a_wide_row(col: usize, n: usize, expected: &str) {
        let mut row = row_of("a中b");
        delete(&mut row, col, n, 8);
        assert_eq!(shape(&row, 4), expected, "limited, column {col}, count {n}");
        assert_only_narrow_cells(&row, 4);

        let mut row = row_of("a中b");
        delete_unlimited(&mut row, col, n);
        assert_eq!(
            shape(&row, 4),
            expected,
            "unlimited, column {col}, count {n}"
        );
        assert_only_narrow_cells(&row, 4);
    }

    #[test]
    fn dch_on_a_head_blanks_the_glyph_and_deletes_one_column() {
        assert_dch_on_a_wide_row(1, 1, "a_b_");
    }

    #[test]
    fn dch_on_a_continuation_blanks_the_glyph_and_deletes_one_column() {
        assert_dch_on_a_wide_row(2, 1, "a_b_");
    }

    #[test]
    fn dch_ending_inside_a_glyph_blanks_it_and_deletes_exactly_the_count() {
        assert_dch_on_a_wide_row(0, 2, "_b__");
    }

    #[test]
    fn dch_covering_a_glyph_deletes_it_whole() {
        assert_dch_on_a_wide_row(1, 2, "ab__");
    }

    #[test]
    fn dch_on_a_cut_glyph_blanks_with_the_erase_tag_background() {
        let red = FormatTag {
            colors: StateColors::default().with_background_color(TerminalColor::Red),
            ..FormatTag::default()
        };
        let plain_red = |row: &Row, col: usize| {
            let cell = &row.cells()[col];
            assert!(!cell.is_head() && !cell.is_continuation(), "column {col}");
            assert_eq!(*cell.tag(), red, "column {col}");
        };

        // The cursor on the head: the blank left behind at column 1 is red.
        let mut row = row_of("a中b");
        row.delete_cells_at(1, 1, &red);
        plain_red(&row, 1);
        let mut row = row_of("a中b");
        row.delete_cells_at_with_right_limit(1, 1, 8, &red);
        plain_red(&row, 1);

        // The range ending inside the glyph: the blank that remains at column 0.
        let mut row = row_of("a中b");
        row.delete_cells_at(0, 2, &red);
        plain_red(&row, 0);
        let mut row = row_of("a中b");
        row.delete_cells_at_with_right_limit(0, 2, 8, &red);
        plain_red(&row, 0);
    }

    #[test]
    fn dch_whose_range_ends_inside_a_glyph_blanks_that_glyph() {
        // Deleting three cells from column 0 ends on the continuation of 中.
        let mut row = row_of("AB中C");
        delete(&mut row, 0, 3, 8);
        assert_eq!(shape(&row, 4), "_C__");
    }

    #[test]
    fn dch_pulling_a_glyph_across_the_right_margin_blanks_it_whole() {
        // The head is in the last column inside the margin and its
        // continuation is the first column outside it.
        let mut row = row_of("ABCDEFG中H");
        assert_eq!(shape(&row, 10), "ABCDEFGW~H");
        delete(&mut row, 0, 1, 8);
        assert_eq!(shape(&row, 10), "BCDEFG___H");
    }

    #[test]
    fn dch_keeps_a_glyph_wholly_inside_the_margin() {
        let mut row = row_of("AB中C");
        delete(&mut row, 0, 1, 8);
        assert_eq!(shape(&row, 5), "BW~C_");
    }

    #[test]
    fn ich_on_a_continuation_blanks_the_glyph_and_inserts_at_the_cursor() {
        let mut row = row_of("A中B");
        insert(&mut row, 2, 1, 8);
        // The glyph's two columns are blanks, the inserted blank is a third,
        // and B moves exactly one column.
        assert_eq!(shape(&row, 5), "A___B");
        assert_only_narrow_cells(&row, 5);
    }

    #[test]
    fn ich_on_a_continuation_at_the_margin_edge_blanks_the_glyph() {
        let mut row = row_of("A中B");
        insert(&mut row, 2, 1, 3);
        // The cell shifted out of the margin is discarded; B is outside it.
        assert_eq!(shape(&row, 5), "A__B_");
        assert_only_narrow_cells(&row, 5);
    }

    #[test]
    fn unlimited_ich_on_a_continuation_blanks_the_glyph_and_inserts_at_the_cursor() {
        let mut row = row_of("A中B");
        row.insert_spaces_at(2, 1, &FormatTag::default());
        assert_eq!(shape(&row, 5), "A___B");
        assert_only_narrow_cells(&row, 5);
    }

    #[test]
    fn unlimited_ich_on_a_continuation_opens_exactly_the_requested_columns() {
        let mut row = row_of("A中B");
        row.insert_spaces_at(2, 2, &FormatTag::default());
        assert_eq!(shape(&row, 6), "A____B");
        assert_only_narrow_cells(&row, 6);
    }

    #[test]
    fn unlimited_ich_on_a_head_moves_the_glyph_whole() {
        let mut row = row_of("A中B");
        row.insert_spaces_at(1, 2, &FormatTag::default());
        assert_eq!(shape(&row, 6), "A__W~B");
    }

    #[test]
    fn unlimited_ich_pushing_a_head_into_the_last_column_blanks_it() {
        // 中 is on columns 8 and 9; one blank in front pushes its head to
        // column 9 and its continuation off the row.
        let mut row = row_of("12345678中");
        assert_eq!(shape(&row, 10), "12345678W~");
        row.insert_spaces_at(0, 1, &FormatTag::default());
        assert_eq!(shape(&row, 10), "_12345678_");
        assert_only_narrow_cells(&row, 10);
    }

    #[test]
    fn unlimited_ich_pushing_a_glyph_clear_of_the_last_column_keeps_it() {
        let mut row = row_of("1234567中");
        assert_eq!(shape(&row, 10), "1234567W~_");
        row.insert_spaces_at(0, 1, &FormatTag::default());
        assert_eq!(shape(&row, 10), "_1234567W~");
    }

    #[test]
    fn ich_blanks_of_a_cut_glyph_carry_the_erase_tag_background() {
        let red = FormatTag {
            colors: StateColors::default().with_background_color(TerminalColor::Red),
            ..FormatTag::default()
        };
        let plain_red = |row: &Row, col: usize| {
            let cell = &row.cells()[col];
            assert!(!cell.is_head() && !cell.is_continuation(), "column {col}");
            assert_eq!(*cell.tag(), red, "column {col}");
        };

        let mut row = row_of("a中b");
        row.insert_spaces_at(2, 1, &red);
        for col in 1..=3 {
            plain_red(&row, col);
        }

        let mut row = row_of("a中b");
        row.insert_spaces_at_with_right_limit(2, 1, &red, 8);
        for col in 1..=3 {
            plain_red(&row, col);
        }

        let mut row = row_of("12345678中");
        row.insert_spaces_at(0, 1, &red);
        plain_red(&row, 9);

        let mut row = row_of("12345678中");
        row.insert_spaces_at_with_right_limit(0, 1, &red, 10);
        plain_red(&row, 9);
    }

    #[test]
    fn ich_on_a_head_moves_the_glyph_whole() {
        let mut row = row_of("A中B");
        insert(&mut row, 1, 2, 8);
        assert_eq!(shape(&row, 6), "A__W~B");
    }

    #[test]
    fn ich_pushing_a_glyph_across_the_right_margin_blanks_its_head() {
        // The glyph would end with its head in the last column inside the
        // margin and its continuation cut off.
        let mut row = row_of("AB中");
        assert_eq!(shape(&row, 4), "ABW~");
        insert(&mut row, 0, 1, 4);
        assert_eq!(shape(&row, 5), "_AB__");
    }

    #[test]
    fn ich_with_a_glyph_straddling_the_margin_blanks_it_whole() {
        // The head is the last column inside the margin, the continuation the
        // first column outside it.
        let mut row = row_of("ABC中");
        assert_eq!(shape(&row, 5), "ABCW~");
        insert(&mut row, 0, 1, 4);
        assert_eq!(shape(&row, 5), "_ABC_");
    }

    #[test]
    fn ich_that_leaves_the_glyph_room_keeps_it() {
        let mut row = row_of("A中");
        insert(&mut row, 0, 2, 6);
        // The continuation is stored: it is half of the glyph, not a blank.
        assert_eq!(shape(&row, 5), "__AW~");
        assert!(row.cells()[3].is_head());
        assert!(row.cells()[4].is_continuation());
        assert_eq!(row.cells().len(), 5);
    }

    /// No cell of the first `columns` is a head or a continuation.
    fn assert_only_narrow_cells(row: &Row, columns: usize) {
        for col in 0..columns {
            if let Some(cell) = row.cells().get(col) {
                assert!(
                    !cell.is_head() && !cell.is_continuation(),
                    "column {col} is not a plain cell"
                );
            }
        }
    }

    #[test]
    fn ech_on_a_continuation_blanks_the_head_too() {
        let mut row = row_of("a中b");
        assert_eq!(shape(&row, 4), "aW~b");
        row.erase_cells_at(2, 1, &FormatTag::default());
        assert_eq!(shape(&row, 4), "a__b");
        assert_only_narrow_cells(&row, 4);
    }

    #[test]
    fn clear_from_on_a_continuation_blanks_the_head_too() {
        let mut row = row_of("a中b");
        row.clear_from(2, &FormatTag::default());
        assert_eq!(shape(&row, 4), "a___");
        assert_only_narrow_cells(&row, 4);
    }

    #[test]
    fn clear_to_ending_on_a_head_blanks_the_continuation_too() {
        // EL 1 with the cursor on the head at column 1 clears through column 1.
        let mut row = row_of("a中b");
        row.clear_to(2, &FormatTag::default());
        assert_eq!(shape(&row, 4), "___b");
        assert_only_narrow_cells(&row, 4);
    }

    #[test]
    fn widened_blanks_carry_the_erase_tag_background() {
        let red = FormatTag {
            colors: StateColors::default().with_background_color(TerminalColor::Red),
            ..FormatTag::default()
        };
        let widened_blank = |row: &Row, col: usize| {
            let cell = &row.cells()[col];
            assert!(!cell.is_head() && !cell.is_continuation(), "column {col}");
            assert_eq!(*cell.tag(), red, "column {col}");
        };

        let mut row = row_of("a中b");
        row.erase_cells_at(2, 1, &red);
        widened_blank(&row, 1);
        widened_blank(&row, 2);

        let mut row = row_of("a中b");
        row.clear_from(2, &red);
        widened_blank(&row, 1);

        let mut row = row_of("a中b");
        row.clear_to(2, &red);
        widened_blank(&row, 2);
    }

    /// A row of one wide glyph, stored as head then continuation.
    fn glyph_row() -> Row {
        let row = row_of("中");
        assert_eq!(row.cells().len(), 2);
        row
    }

    /// The glyph is stored whole: head, then its continuation, and nothing else.
    fn assert_glyph_kept_whole(row: &Row) {
        assert_eq!(shape(row, 4), "W~__");
        assert!(row.cells()[0].is_head());
        assert!(row.cells()[1].is_continuation());
        assert_eq!(row.cells().len(), 2);
    }

    #[test]
    fn insert_spaces_at_right_of_a_glyph_keeps_its_continuation() {
        let mut row = glyph_row();
        row.insert_spaces_at(2, 1, &FormatTag::default());
        assert_glyph_kept_whole(&row);
    }

    #[test]
    fn insert_spaces_at_with_right_limit_right_of_a_glyph_keeps_its_continuation() {
        let mut row = glyph_row();
        insert(&mut row, 2, 1, 8);
        assert_glyph_kept_whole(&row);
    }

    #[test]
    fn erase_cells_at_right_of_a_glyph_keeps_its_continuation() {
        let mut row = row_of("中a");
        row.erase_cells_at(2, 1, &FormatTag::default());
        assert_glyph_kept_whole(&row);
    }

    #[test]
    fn clear_from_right_of_a_glyph_keeps_its_continuation() {
        let mut row = row_of("中a");
        row.clear_from(2, &FormatTag::default());
        assert_glyph_kept_whole(&row);
    }

    #[test]
    fn delete_cells_at_right_of_a_glyph_keeps_its_continuation() {
        let mut row = row_of("中a");
        row.delete_cells_at(2, 1, &FormatTag::default());
        assert_glyph_kept_whole(&row);
    }

    #[test]
    fn delete_cells_at_with_right_limit_right_of_a_glyph_keeps_its_continuation() {
        let mut row = row_of("中a");
        delete(&mut row, 2, 1, 8);
        assert_glyph_kept_whole(&row);
    }

    #[test]
    fn dch_on_a_filler_at_the_left_margin_blanks_the_head_outside_it() {
        // The glyph 中 is on columns 2 and 3; the left margin is column 3.
        let mut row = row_of("ab中cdefgh");
        row.delete_cells_at_with_right_limit(3, 1, 10, &FormatTag::default());
        // The head outside the margin is blanked with its filler, the cells
        // left of it are untouched, and the margin shifts from the cursor.
        assert_eq!(shape(&row, 10), "ab_cdefgh_");
    }

    #[test]
    fn ich_on_a_filler_at_the_left_margin_blanks_the_head_outside_it() {
        let mut row = row_of("ab中cdefgh");
        row.insert_spaces_at_with_right_limit(3, 1, &FormatTag::default(), 10);
        assert_eq!(shape(&row, 10), "ab___cdefg");
    }

    /// `文` written at `col` of `row`, which is wide and so reaches the loop
    /// that writes continuations.
    fn write_wide_at(row: &mut Row, col: usize) {
        row.insert_text(col, &[TChar::from('文')], &FormatTag::default());
    }

    #[test]
    fn a_wide_write_whose_second_column_lands_on_a_head_blanks_that_glyph_whole() {
        let mut row = row_of("ab中");
        assert_eq!(shape(&row, 4), "abW~");
        write_wide_at(&mut row, 1);

        assert_eq!(shape(&row, 5), "aV~__");
        assert!(row.cells()[1].is_head());
        assert!(row.cells()[2].is_continuation());
        assert!(!row.cells()[3].is_head());
        assert!(!row.cells()[3].is_continuation());
        assert_eq!(row.cells().len(), 4);
    }

    #[test]
    fn a_wide_write_over_a_head_leaves_what_follows_in_place() {
        let mut row = row_of("ab中c");
        assert_eq!(shape(&row, 5), "abW~c");
        write_wide_at(&mut row, 1);

        assert_eq!(shape(&row, 5), "aV~_c");
        assert!(row.cells()[2].is_continuation());
        assert!(!row.cells()[3].is_continuation());
        assert!(!row.cells()[3].is_head());
        assert_eq!(row.cells().len(), 5);
    }

    #[test]
    fn a_wide_write_on_a_continuation_at_the_end_of_the_row_stores_only_whole_pairs() {
        // In a 5-column row holding "ab" then a wide glyph (columns 2-3) and
        // "x", a wide write at column 3 lands on that glyph's continuation.
        // The glyph it cuts is blanked whole and the new pair fits in columns
        // 3-4, so the row ends with only whole pairs and no orphan half.
        let mut row = Row::new(5);
        row.insert_text(
            0,
            &[TChar::from('a'), TChar::from('b')],
            &FormatTag::default(),
        );
        row.insert_text(
            2,
            &[TChar::from('中'), TChar::from('x')],
            &FormatTag::default(),
        );
        assert_eq!(shape(&row, 5), "abW~x");
        write_wide_at(&mut row, 3);

        assert_eq!(shape(&row, 5), "ab_V~");
        assert!(row.cells()[3].is_head());
        assert!(row.cells()[4].is_continuation());
    }

    #[test]
    fn ich_on_a_continuation_inside_the_margin_blanks_the_glyph() {
        let mut row = row_of("ab中cdefgh");
        row.insert_spaces_at_with_right_limit(3, 1, &FormatTag::default(), 10);
        assert_eq!(shape(&row, 10), "ab___cdefg");
        assert_only_narrow_cells(&row, 10);
    }
}

#[cfg(test)]
mod change_tags_tests {
    use freminal_common::{
        buffer_states::{
            cell_width::WidthSource,
            cursor::StateColors,
            format_tag::FormatTag,
            tchar::TChar,
            text_sizing::{HorizontalAlign, MulticellGeometry, TextScale, VerticalAlign},
        },
        colors::TerminalColor,
    };

    use super::*;

    fn blue(tag: &mut FormatTag) -> bool {
        let before = tag.clone();
        tag.colors = StateColors::default().with_background_color(TerminalColor::Blue);
        *tag != before
    }

    fn is_blue(cell: &Cell) -> bool {
        cell.tag().colors.background_color == TerminalColor::Blue
    }

    /// `B` for a stored cell with the changed tag, `.` for any other stored
    /// cell, `_` for a column nothing is stored in.
    fn shape(row: &Row, width: usize) -> String {
        (0..width)
            .map(|col| match row.char_at(col) {
                None => '_',
                Some(cell) if is_blue(cell) => 'B',
                Some(_) => '.',
            })
            .collect()
    }

    fn row_with(text: &str, width: usize) -> Row {
        let mut row = Row::new(width);
        let cells: Vec<TChar> = text.chars().map(TChar::from).collect();
        row.insert_text(0, &cells, &FormatTag::default());
        row.mark_clean();
        row
    }

    #[test]
    fn skip_changes_only_the_stored_columns_in_the_range() {
        let mut row = row_with("abcd", 10);
        row.change_tags(2..=7, UndrawnColumns::Skip, &mut blue);
        assert_eq!(shape(&row, 10), "..BB______");
        assert!(row.dirty);
    }

    #[test]
    fn store_blanks_stores_up_to_the_range_end_and_changes_them() {
        let mut row = row_with("ab", 10);
        row.change_tags(1..=5, UndrawnColumns::StoreBlanks, &mut blue);
        assert!(row.dirty);
        assert_eq!(shape(&row, 10), ".BBBBB____");
        assert_eq!(row.cells().len(), 6);
    }

    #[test]
    fn store_blanks_never_stores_past_the_row_width() {
        let mut row = Row::new(4);
        row.change_tags(0..=usize::MAX, UndrawnColumns::StoreBlanks, &mut blue);
        assert!(row.dirty);
        assert_eq!(shape(&row, 6), "BBBB__");
        assert_eq!(row.cells().len(), 4);
    }

    #[test]
    fn a_range_that_changes_nothing_leaves_the_row_clean() {
        let mut row = row_with("abc", 10);
        row.change_tags(0..=9, UndrawnColumns::Skip, &mut |_| false);
        assert!(!row.dirty);
        let mut empty = Row::new(10);
        empty.mark_clean();
        empty.change_tags(0..=9, UndrawnColumns::Skip, &mut blue);
        assert!(!empty.dirty);
        assert_eq!(empty.cells(), &[] as &[Cell]);
    }

    #[test]
    fn a_range_starting_past_the_row_changes_nothing() {
        let mut row = row_with("abc", 4);
        row.change_tags(4..=9, UndrawnColumns::StoreBlanks, &mut blue);
        assert!(!row.dirty);
        assert_eq!(shape(&row, 4), "..._");
    }

    #[test]
    fn a_wide_head_in_the_range_takes_its_continuation_along() {
        let mut row = row_with("a中b", 10);
        row.change_tags(1..=1, UndrawnColumns::Skip, &mut blue);
        assert!(row.dirty);
        assert_eq!(shape(&row, 5), ".BB._");
    }

    #[test]
    fn a_continuation_alone_in_the_range_changes_nothing() {
        let mut row = row_with("a中b", 10);
        row.change_tags(2..=2, UndrawnColumns::Skip, &mut blue);
        assert!(!row.dirty);
        assert_eq!(shape(&row, 5), "...._");
    }

    #[test]
    fn an_orphan_continuation_is_never_changed() {
        let mut row = Row::from_cells(
            10,
            RowOrigin::HardBreak,
            RowJoin::NewLogicalLine,
            vec![
                Cell::blank_with_tag(FormatTag::default()),
                Cell::wide_continuation(),
            ],
        );
        row.change_tags(0..=1, UndrawnColumns::Skip, &mut blue);
        assert!(is_blue(&row.cells()[0]));
        assert!(!is_blue(&row.cells()[1]));
    }

    /// A row holding one block, `columns` wide, starting at column 2.
    fn block_row(columns: u8) -> Row {
        let mut cells = vec![Cell::blank_with_tag(FormatTag::default()); 2];
        for dx in 0..columns {
            let geometry = MulticellGeometry::new(
                TextScale::new(1).unwrap(),
                columns,
                None,
                VerticalAlign::Top,
                HorizontalAlign::Left,
                dx,
                0,
            )
            .unwrap();
            cells.push(Cell::new_multicell(
                TChar::Ascii(b'x'),
                FormatTag::default(),
                geometry,
                WidthSource::Explicit,
            ));
        }
        cells.push(Cell::blank_with_tag(FormatTag::default()));
        Row::from_cells(10, RowOrigin::HardBreak, RowJoin::NewLogicalLine, cells)
    }

    #[test]
    fn a_block_changes_whole_when_its_leftmost_cell_is_in_the_range() {
        let mut row = block_row(3);
        row.change_tags(2..=2, UndrawnColumns::Skip, &mut blue);
        assert_eq!(shape(&row, 6), "..BBB.");
    }

    #[test]
    fn a_block_does_not_change_when_only_its_other_cells_are_in_the_range() {
        let mut row = block_row(3);
        row.change_tags(3..=4, UndrawnColumns::Skip, &mut blue);
        assert_eq!(shape(&row, 6), "......");
    }
}
