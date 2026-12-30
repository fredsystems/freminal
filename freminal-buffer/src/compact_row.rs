// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! A compact, format-run-sharing representation of a scrollback [`Row`].
//!
//! [`Row`] stores one [`Cell`] per occupied column, and every `Cell` carries
//! its own owned [`FormatTag`] (40 bytes). For scrollback rows — which are
//! rarely mutated once pushed out of the visible viewport — that per-cell
//! `FormatTag` duplication is wasteful: long runs of cells sharing identical
//! formatting (the common case) each pay the full `FormatTag` cost.
//!
//! [`CompactRow`] stores the same information with formatting and wide-glyph
//! bookkeeping run-length-encoded instead of duplicated per cell. Conversion
//! is lossless in both directions: [`CompactRow::from_row`] /
//! [`CompactRow::to_row`] round-trip a row exactly (see the
//! module's test suite).
//!
//! This module is a pure data transform with no knowledge of `Buffer`. It is
//! wired into the scrollback storage path via [`crate::row::Row`]'s
//! `RowStorage::Compact` representation and `Buffer::compact_idle_scrollback`.

use std::sync::Arc;

use conv2::ValueFrom;
use freminal_common::{
    buffer_states::{
        cell_width::WidthSource,
        cursor::{ReverseVideo, StateColors},
        fonts::{
            BlinkState, Concealment, FontDecorationFlags, FontDecorations, FontWeight, Framing,
            IdeogramOverline, IdeogramStress, IdeogramUnderline, Overline, Subscript, Superscript,
            UnderlineStyle,
        },
        format_tag::FormatTag,
        tchar::{ClusterId, TCHAR_MAX_UTF8_LEN, TChar},
        text_attributes::TextAttributes,
        text_sizing::MulticellGeometry,
        url::Url,
    },
    colors::TerminalColor,
};
use rustc_hash::FxHashMap;

use crate::{
    cell::{Cell, CellRole},
    row::{LineWidth, Row, RowBlocks, RowJoin, RowOrigin},
};

/// The role of a cell whose serialised class byte is `class`: a multicell
/// takes the next geometry of `geometries`; any other role is as the byte says. A row that decoded
/// has exactly one geometry for each multicell cell, so the narrow fallback
/// for an exhausted iterator is not reachable.
#[inline]
fn cell_role(
    class: ClassByte,
    geometries: &mut std::slice::Iter<'_, MulticellGeometry>,
) -> (CellRole, WidthSource) {
    let source = if class & CLASS_SOURCE_EXPLICIT == 0 {
        WidthSource::Natural
    } else {
        WidthSource::Explicit
    };
    let role = match class & CLASS_ROLE_MASK {
        CLASS_ROLE_NARROW => CellRole::Narrow,
        CLASS_ROLE_WIDE_HEAD => CellRole::WideHead,
        CLASS_ROLE_WIDE_CONTINUATION => CellRole::WideContinuation,
        _ => geometries
            .next()
            .map_or(CellRole::Narrow, |geometry| CellRole::Multicell(*geometry)),
    };
    (role, source)
}

/// A cell's column role together with where its width came from: the unit
/// that is run-length encoded alongside the characters.
type CellClass = (CellRole, WidthSource);

/// A [`CellClass`] packed as [`encode_cell_class`] writes it. The class runs
/// hold this byte, never the role itself, so that a multicell cell's geometry
/// stays out of the runs (cells of one block differ in it) and decoding a row
/// builds no role value for an ordinary cell.
type ClassByte = u8;

/// A compact, format-run-sharing representation of a scrollback [`Row`].
///
/// See the module documentation for the motivation. Construct via
/// [`CompactRow::from_row`] and rebuild an equivalent `Row` via
/// [`CompactRow::to_row`].
#[derive(Debug, Clone)]
pub struct CompactRow {
    /// One [`TChar`] per stored cell, in column order. Unlike `Row`, there is
    /// no wide-continuation special-casing here: continuation cells store
    /// whatever `TChar` they actually carried (almost always `TChar::Space`),
    /// and their wide-glyph role is recovered from `class_runs`.
    chars: Vec<TChar>,
    /// Run-length-encoded formatting: `(tag, run_length)`. Adjacent cells
    /// carrying `==` tags are coalesced into a single run. The sum of all
    /// `run_length`s equals `chars.len()`.
    tag_runs: Vec<(FormatTag, u32)>,
    /// Run-length-encoded column bookkeeping: `((role, width_source),
    /// run_length)`. The sum of all `run_length`s equals `chars.len()`.
    class_runs: Vec<(ClassByte, u32)>,
    /// The geometry of every cell whose class role is [`CellRole::Multicell`], one
    /// entry per such cell, in cell order. Empty for a row with no text sizing
    /// block, which is nearly every row, so an ordinary row pays nothing for it
    /// in memory or in its serialised form.
    ///
    /// Boxed, so that the many rows without one pay a single pointer: a
    /// `CompactRow` sits inside every `Row`, and `Row`s are what scrolling moves.
    multicell: Option<Box<GeometryTable>>,
    width: u32,
    origin: RowOrigin,
    join: RowJoin,
    line_width: LineWidth,
}

/// The geometry words of a [`CompactRow`]'s text sizing cells; see
/// [`CompactRow::multicell`].
#[derive(Debug, Clone, PartialEq, Eq)]
struct GeometryTable(Vec<MulticellGeometry>);

/// One cell of a [`CompactRow`], borrowed from it: what [`Cell`] holds, without
/// owning a copy of the format.
///
/// Equal, field for field, to the [`Cell`] at the same column of the row's
/// decompaction (see [`CompactRow::cells`]).
#[derive(Debug, Clone, Copy)]
pub struct CompactCell<'a> {
    /// The cell's column in its row (the index of the stored cell).
    pub col: usize,
    /// The cell's text.
    pub text: &'a TChar,
    /// The cell's format.
    pub tag: &'a FormatTag,
    /// The part the cell plays in the column layout.
    pub role: CellRole,
    /// Where the cell's width came from.
    pub width_source: WidthSource,
}

impl<'a> CompactCell<'a> {
    /// The columns the cell contributes to its row: 1 for a narrow cell, 2 for
    /// a wide head, 0 for a continuation filler (as [`Cell::columns`]).
    #[must_use]
    pub const fn columns(&self) -> usize {
        self.role.columns()
    }

    /// Whether the cell is a wide-glyph continuation filler.
    #[must_use]
    pub const fn is_continuation(&self) -> bool {
        matches!(self.role, CellRole::WideContinuation)
    }

    /// The cell's foreground colour.
    #[must_use]
    pub const fn foreground(&self) -> &'a TerminalColor {
        &self.tag.colors.color
    }

    /// The cell's underline colour.
    #[must_use]
    pub const fn underline(&self) -> &'a TerminalColor {
        &self.tag.colors.underline_color
    }
}

/// The roles of the cells of one [`TextRun`].
#[derive(Debug, Clone, Copy)]
pub enum RunRoles<'a> {
    /// Every cell of the run has this role (never a text sizing block's).
    Uniform(CellRole),
    /// The cells are text sizing block cells: the geometry of each, in cell
    /// order. A cell the table has no geometry for is a narrow cell.
    Blocks(&'a [MulticellGeometry]),
}

/// Consecutive stored cells of a [`CompactRow`] that share a column class,
/// borrowed: see [`CompactRow::text_runs`].
#[derive(Debug, Clone, Copy)]
pub struct TextRun<'a> {
    /// The column of the run's first cell.
    pub col: usize,
    /// The roles of the run's cells.
    pub roles: RunRoles<'a>,
    /// The cells' text, one entry per cell.
    pub texts: &'a [TChar],
}

/// Byte layout of a serialised [`CellClass`].
///
/// The low two bits hold the [`CellRole`] and bit 2 holds the
/// [`WidthSource`]. Every other bit is reserved and must be zero, so a decoder
/// can reject a byte no encoder produced. Role value 3 is a multicell cell,
/// whose geometry is not in the class but in the row's geometry list.
const CLASS_ROLE_MASK: u8 = 0b011;
const CLASS_ROLE_NARROW: u8 = 0;
const CLASS_ROLE_WIDE_HEAD: u8 = 1;
const CLASS_ROLE_WIDE_CONTINUATION: u8 = 2;
const CLASS_ROLE_MULTICELL: u8 = 3;
const CLASS_SOURCE_EXPLICIT: u8 = 0b100;

/// Pack a cell's role and width source into a single byte.
const fn encode_cell_class((role, source): CellClass) -> u8 {
    let role_bits = match role {
        CellRole::Narrow => CLASS_ROLE_NARROW,
        CellRole::WideHead => CLASS_ROLE_WIDE_HEAD,
        CellRole::WideContinuation => CLASS_ROLE_WIDE_CONTINUATION,
        CellRole::Multicell(_) => CLASS_ROLE_MULTICELL,
    };
    let source_bits = match source {
        WidthSource::Natural => 0,
        WidthSource::Explicit => CLASS_SOURCE_EXPLICIT,
    };
    role_bits | source_bits
}

/// Unpack a byte written by [`encode_cell_class`]. `None` for any reserved
/// bit.
#[cfg(test)]
const fn decode_cell_class(byte: u8) -> Option<CellClass> {
    if byte & !(CLASS_ROLE_MASK | CLASS_SOURCE_EXPLICIT) != 0 {
        return None;
    }
    let role = match byte & CLASS_ROLE_MASK {
        CLASS_ROLE_NARROW => CellRole::Narrow,
        CLASS_ROLE_WIDE_HEAD => CellRole::WideHead,
        CLASS_ROLE_WIDE_CONTINUATION => CellRole::WideContinuation,
        CLASS_ROLE_MULTICELL => CellRole::Multicell(MulticellGeometry::UNIT_BLOCK),
        _ => return None,
    };
    let source = if byte & CLASS_SOURCE_EXPLICIT == 0 {
        WidthSource::Natural
    } else {
        WidthSource::Explicit
    };
    Some((role, source))
}

/// Append `value` to a run-length-encoded vec, coalescing with the last run
/// if `value` matches it, or starting a new run of length 1 otherwise.
///
/// Run lengths grow one cell at a time (via `saturating_add(1)`), so no
/// `usize -> u32` conversion is ever needed on this path: a run's length can
/// only ever be one more than the previous count, never an arbitrary `usize`
/// total. If a single run somehow exceeded `u32::MAX` cells (not physically
/// possible for a terminal row width), the run length simply saturates at
/// `u32::MAX` rather than panicking or wrapping.
fn push_run<T: PartialEq + Clone>(runs: &mut Vec<(T, u32)>, value: T) {
    if let Some(last) = runs.last_mut()
        && last.0 == value
    {
        last.1 = last.1.saturating_add(1);
        return;
    }
    runs.push((value, 1));
}

/// Expand a run-length-encoded vec back into a flat per-cell iterator.
///
/// `u32 -> usize` is lossless on every platform this crate targets (desktop
/// platforms, where `usize` is at least 32 bits), so the conversion cannot
/// fail in practice. The `unwrap_or(0)` fallback is unreachable there; it
/// degrades a hypothetical failure to "contribute zero cells from this run"
/// rather than panicking or under/over-allocating.
fn expand_runs<T>(runs: &[(T, u32)]) -> impl Iterator<Item = &T> {
    runs.iter().flat_map(|(value, len)| {
        let count = usize::value_from(*len).unwrap_or(0);
        std::iter::repeat_n(value, count)
    })
}

/// How many of the first `cells` cells the class runs make multicell cells.
///
/// Walks the runs, not the cells, so a run length taken from untrusted bytes
/// costs one step however large it is. A run longer than the cells left is cut
/// there, as the zip that builds the cells cuts it.
fn multicell_cell_count(class_runs: &[(ClassByte, u32)], cells: usize) -> usize {
    let mut remaining = cells;
    let mut count = 0usize;
    for (class, len) in class_runs {
        let len = usize::value_from(*len).unwrap_or(usize::MAX).min(remaining);
        if class & CLASS_ROLE_MASK == CLASS_ROLE_MULTICELL {
            count += len;
        }
        remaining -= len;
        if remaining == 0 {
            break;
        }
    }
    count
}

/// Read the geometry words of a row whose class runs hold multicell cells.
///
/// The count comes from the runs, never from a field of its own, and it cannot
/// exceed the cell count, which the input already paid for byte by byte; the
/// reads fail on a short input before anything of that size is held. Out of
/// line so that decoding an ordinary row does not carry it.
#[inline(never)]
fn decode_geometries(
    bytes: &[u8],
    pos: &mut usize,
    class_runs: &[(ClassByte, u32)],
    cells: usize,
) -> Option<Box<GeometryTable>> {
    let count = multicell_cell_count(class_runs, cells);
    let mut geometries = Vec::with_capacity(count.min(bytes.len() / 4));
    for _ in 0..count {
        geometries.push(MulticellGeometry::from_bits(read_u32(bytes, pos)?)?);
    }
    Some(Box::new(GeometryTable(geometries)))
}

/// The widest row, in columns, that a [`CompactRow`] holds.
///
/// It is `u16::MAX`, the largest column count the kernel's window size
/// (`TIOCSWINSZ`) carries, which is also the largest the PTY layer accepts for
/// a terminal (a larger size is refused there). [`Row::compact`] leaves a
/// wider row as it is, and decoding refuses a width above it, so no width is
/// ever clamped to fit.
pub const MAX_COMPACT_ROW_WIDTH: usize = 65_535;

impl CompactRow {
    /// Build a `CompactRow` from `row`. Every row no wider than
    /// [`MAX_COMPACT_ROW_WIDTH`] is representable; [`Row::compact`] never
    /// passes a wider one.
    #[must_use]
    pub fn from_row(row: &Row) -> Self {
        debug_assert!(
            row.max_width() <= MAX_COMPACT_ROW_WIDTH,
            "a row wider than the widest terminal cannot be compacted"
        );
        let cells = row.cells();

        let mut chars = Vec::with_capacity(cells.len());
        let mut tag_runs: Vec<(FormatTag, u32)> = Vec::new();
        let mut class_runs: Vec<(ClassByte, u32)> = Vec::new();

        // One loop for every row, as for a row without blocks: the cells are
        // not asked whether they are block cells here.
        for cell in cells {
            chars.push(*cell.tchar());
            push_run(&mut tag_runs, cell.tag().clone());
            push_run(
                &mut class_runs,
                encode_cell_class((cell.role(), cell.width_source())),
            );
        }

        // The geometry of the block cells, in cell order. A row marked as
        // holding none has none, so its cells are not scanned for them.
        let multicell: Vec<MulticellGeometry> = if row.blocks() == RowBlocks::Absent {
            debug_assert!(
                cells.iter().all(|cell| cell.multicell().is_none()),
                "a row marked as holding no block holds a block cell"
            );
            Vec::new()
        } else {
            cells.iter().filter_map(Cell::multicell).collect()
        };

        Self {
            chars,
            tag_runs,
            class_runs,
            multicell: (!multicell.is_empty()).then(|| Box::new(GeometryTable(multicell))),
            width: u32::value_from(row.max_width()).unwrap_or(u32::MAX),
            origin: row.origin,
            join: row.join,
            line_width: row.line_width,
        }
    }

    /// Rebuild an equivalent [`Row`] from this compact representation.
    ///
    /// The rebuilt row's cell contents (value, format, role, width source),
    /// width, origin, join, and line-width are exactly equal to the source
    /// row's. The rebuilt row's `dirty` flag is *not* part of this identity:
    /// `dirty` is a cache-staleness marker, not row content, and
    /// [`Row::from_cells`] always constructs with `dirty: true`.
    // Out of line and cold: `Row`'s decompaction seam calls this, and the seam
    // is itself inlined into every cell-mutating method, twice per cell for
    // text insertion. With this body inlined into the seam the seam is too
    // large to inline in turn, and each write to a live row pays a call; as a
    // call to a cold function the seam stays small. Decompacting is the rare
    // path (a write into scrollback).
    #[cold]
    #[inline(never)]
    #[must_use]
    pub fn to_row(&self) -> Row {
        let tags = expand_runs(&self.tag_runs);
        let classes = expand_runs(&self.class_runs);
        let mut geometries = self.geometries().iter();

        let cells: Vec<Cell> = self
            .chars
            .iter()
            .zip(tags)
            .zip(classes)
            .map(|((value, tag), class)| {
                let (role, source) = cell_role(*class, &mut geometries);
                Cell::from_parts(*value, tag.clone(), role, source)
            })
            .collect();

        // Only a row that holds blocks has geometry, so an ordinary row is
        // marked without a look at its cells.
        let blocks = self
            .geometries()
            .iter()
            .fold(RowBlocks::Absent, |mark, geometry| {
                mark.max(RowBlocks::for_block_rows(geometry.rows()))
            });
        let mut row = Row::from_cells_marked(
            usize::value_from(self.width).unwrap_or(usize::MAX),
            self.origin,
            self.join,
            cells,
            blocks,
        );
        row.line_width = self.line_width;
        row
    }

    /// Heap bytes retained by this `CompactRow`'s backing allocations,
    /// computed from allocation *capacity* (the real resident cost), not
    /// `len()`. Mirrors the accounting style of `Buffer::heap_bytes`.
    #[must_use]
    pub const fn heap_bytes(&self) -> usize {
        self.chars.capacity() * core::mem::size_of::<TChar>()
            + self.tag_runs.capacity() * core::mem::size_of::<(FormatTag, u32)>()
            + self.class_runs.capacity() * core::mem::size_of::<(ClassByte, u32)>()
            + match &self.multicell {
                Some(table) => {
                    core::mem::size_of::<GeometryTable>()
                        + table.0.capacity() * core::mem::size_of::<MulticellGeometry>()
                }
                None => 0,
            }
    }

    /// The geometry of every multicell cell, in cell order; empty for a row
    /// without one.
    const fn geometries(&self) -> &[MulticellGeometry] {
        match &self.multicell {
            Some(table) => table.0.as_slice(),
            None => &[],
        }
    }

    /// Number of distinct format runs. Exposed for tests/diagnostics that
    /// want to verify run-coalescing behavior directly.
    #[must_use]
    pub const fn tag_run_count(&self) -> usize {
        self.tag_runs.len()
    }

    /// Number of stored cells (one `TChar` per stored cell), without
    /// decompacting. Equals the source row's `cells().len()`.
    #[must_use]
    pub const fn stored_cell_count(&self) -> usize {
        self.chars.len()
    }

    /// The stored characters, one `TChar` per stored cell, in column order.
    #[must_use]
    pub const fn chars(&self) -> &[TChar] {
        self.chars.as_slice()
    }

    /// The stored cells in column order, read in place.
    ///
    /// Yields exactly what `to_row().cells()` would hold, cell for cell, but
    /// borrows the text and format from this row instead of building a
    /// [`Cell`] (and a [`Row`]) for each. For a reader that wants to look at
    /// a cold row without paying for, or keeping, a decompaction.
    ///
    /// Allocates nothing: the format and column-class runs are walked in step
    /// with the characters, one borrowed entry per cell.
    pub fn cells(&self) -> impl Iterator<Item = CompactCell<'_>> {
        let mut geometries = self.geometries().iter();
        self.chars
            .iter()
            .zip(expand_runs(&self.tag_runs))
            .zip(expand_runs(&self.class_runs))
            .enumerate()
            .map(move |(col, ((text, tag), &class))| {
                let (role, width_source) = cell_role(class, &mut geometries);
                CompactCell {
                    col,
                    text,
                    tag,
                    role,
                    width_source,
                }
            })
    }

    /// The stored cells' text and role in column order, read in place, one
    /// run of cells of the same column class at a time.
    ///
    /// The same columns, text and roles as [`CompactRow::cells`], without the
    /// format: the format runs are not walked at all, which is most of what
    /// reading a row's cells costs, and a run's text is one slice a reader can
    /// loop over. Allocates nothing.
    pub fn text_runs(&self) -> impl Iterator<Item = TextRun<'_>> {
        let geometries = self.geometries();
        let mut col = 0usize;
        let mut next_geometry = 0usize;
        self.class_runs.iter().filter_map(move |(class, len)| {
            let count = usize::value_from(*len).unwrap_or(0);
            let end = col.saturating_add(count).min(self.chars.len());
            let texts = self.chars.get(col..end)?;
            let first = col;
            col = end;
            let roles = match class & CLASS_ROLE_MASK {
                CLASS_ROLE_NARROW => RunRoles::Uniform(CellRole::Narrow),
                CLASS_ROLE_WIDE_HEAD => RunRoles::Uniform(CellRole::WideHead),
                CLASS_ROLE_WIDE_CONTINUATION => RunRoles::Uniform(CellRole::WideContinuation),
                _ => {
                    let from = next_geometry.min(geometries.len());
                    next_geometry = next_geometry.saturating_add(texts.len());
                    RunRoles::Blocks(geometries.get(from..next_geometry).unwrap_or(&[]))
                }
            };
            Some(TextRun {
                col: first,
                roles,
                texts,
            })
        })
    }

    /// Serialize this row to bytes for LZ4 block compression
    /// ([`crate::compressed_block::CompressedBlock`]).
    ///
    /// Manual little-endian encoding (matching the convention already used
    /// in `freminal-terminal-emulator/src/recording.rs`) rather than
    /// pulling in a serde/bincode dependency. See [`CompactRow::from_bytes`]
    /// for the inverse and the module's test suite for the round-trip
    /// coverage matrix.
    ///
    /// `FormatTag::start`/`FormatTag::end` are deliberately **not**
    /// serialized. Those fields are flatten-time positional bookkeeping
    /// (see `FormatTag`'s doc comment: they index into the flat `Vec<TChar>`
    /// produced by `Buffer::visible_as_tchars_and_tags`) — every `Cell`
    /// actually stored in a `Row`/`CompactRow` carries a tag derived from
    /// `TerminalHandler::current_format`, which starts as
    /// `FormatTag::default()` and is only ever mutated on its visual fields
    /// (colors, weight, decorations, url, blink) by SGR handling; `start`/
    /// `end` are never touched there and remain `(0, usize::MAX)` for the
    /// lifetime of every stored cell. `start`/`end` are populated only in
    /// the separate, ephemeral `FormatTag`s built by `buffer/flatten.rs`
    /// from the flat character vector — a different `FormatTag` value that
    /// never reaches `Cell`/`CompactRow` storage. Confirmed by this
    /// module's own `assert_round_trip_exact` (used by every round-trip
    /// test below): it compares full `Cell` equality — which includes the
    /// full `FormatTag`, `start`/`end` included, via `Cell`'s derived
    /// `PartialEq` — and passes for every stored tag despite `start`/`end`
    /// never being serialized, because they are always the defaults on the
    /// stored side already.
    ///
    /// Hyperlinks are not in the bytes: they are added to `links`, and the bytes
    /// name them by number (see [`LinkTable`]).
    #[must_use]
    pub fn to_bytes(&self, links: &mut LinkTable) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len_hint());
        self.write_bytes(links, &mut out);
        out
    }

    /// A close upper-bound guess of the encoded size, used only to reserve
    /// space so serialising a row does not grow its buffer step by step. An
    /// ASCII cell encodes as two bytes, a row's fixed fields take well under
    /// 64, and each tag run takes at most a few dozen; the guess never has to
    /// be exact because a buffer that outgrows it just grows.
    pub(crate) const fn encoded_len_hint(&self) -> usize {
        64 + 2 * self.chars.len()
            + 48 * self.tag_runs.len()
            + 5 * self.class_runs.len()
            + 4 * self.geometries().len()
    }

    /// Append this row's serialised form (exactly what [`CompactRow::to_bytes`]
    /// returns) to `out`.
    ///
    /// Lets a caller serialising many rows into one buffer
    /// ([`crate::compressed_block::CompressedBlock`]) skip the per-row
    /// allocation and the copy out of it.
    pub fn write_bytes(&self, links: &mut LinkTable, out: &mut Vec<u8>) {
        // Every count below (`chars.len()`, `tag_runs.len()`,
        // `class_runs.len()`) is bounded by a single row's column width —
        // nowhere near `u32::MAX` in practice. Degrade to `u32::MAX` rather
        // than panicking if it somehow were not, mirroring the
        // `unwrap_or(0)` convention `expand_runs` already established.
        let char_count = u32::value_from(self.chars.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&char_count.to_le_bytes());
        encode_tchars(&self.chars, out);

        let tag_run_count = u32::value_from(self.tag_runs.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&tag_run_count.to_le_bytes());
        for (tag, len) in &self.tag_runs {
            encode_format_tag(tag, links, out);
            out.extend_from_slice(&len.to_le_bytes());
        }

        let class_run_count = u32::value_from(self.class_runs.len()).unwrap_or(u32::MAX);
        out.extend_from_slice(&class_run_count.to_le_bytes());
        for (class, len) in &self.class_runs {
            out.push(*class);
            out.extend_from_slice(&len.to_le_bytes());
        }

        let width = u64::from(self.width);
        out.extend_from_slice(&width.to_le_bytes());
        out.push(encode_row_origin(self.origin));
        out.push(encode_row_join(self.join));
        out.push(encode_line_width(self.line_width));

        // One geometry word for each multicell cell, after every other field,
        // and nothing at all for a row without one: the count is not written
        // because the class runs already fix it, so an ordinary row serialises
        // to the same bytes it always did.
        for geometry in self.geometries() {
            out.extend_from_slice(&geometry.to_bits().to_le_bytes());
        }
    }

    /// Decode a single `CompactRow` from the start of `bytes`.
    ///
    /// Returns the decoded row and the number of bytes consumed from the
    /// front of `bytes` (so callers decoding several concatenated rows —
    /// e.g. [`crate::compressed_block::CompressedBlock`] — can slice past
    /// it and decode the next one), or `None` if `bytes` is
    /// malformed/truncated. Every field read is bounds-checked; this never
    /// panics or indexes out of bounds on malformed input.
    ///
    /// `links` are the hyperlinks of the [`LinkTable`] the row was written with.
    /// A number outside them is malformed input.
    #[must_use]
    pub fn from_bytes(bytes: &[u8], links: &[Arc<Url>]) -> Option<(Self, usize)> {
        let mut pos = 0usize;
        let row = Self::read_bytes(bytes, &mut pos, links)?;
        Some((row, pos))
    }

    /// Decode what [`CompactRow::write_bytes`] wrote at the cursor, advancing
    /// it past the row; `links` is as for [`CompactRow::from_bytes`].
    pub(crate) fn read_bytes(bytes: &[u8], pos: &mut usize, links: &[Arc<Url>]) -> Option<Self> {
        let char_count = usize::value_from(read_u32(bytes, pos)?).unwrap_or(0);
        let mut chars = Vec::with_capacity(char_count.min(bytes.len()));
        for _ in 0..char_count {
            decode_tchar_into(bytes, pos, &mut chars)?;
        }

        let tag_run_count = usize::value_from(read_u32(bytes, pos)?).unwrap_or(0);
        let mut tag_runs = Vec::with_capacity(tag_run_count.min(bytes.len()));
        for _ in 0..tag_run_count {
            let tag = decode_format_tag(bytes, pos, links)?;
            let len = read_u32(bytes, pos)?;
            tag_runs.push((tag, len));
        }

        let class_run_count = usize::value_from(read_u32(bytes, pos)?).unwrap_or(0);
        let mut class_runs = Vec::with_capacity(class_run_count.min(bytes.len()));
        let mut multicell_runs = 0usize;
        for _ in 0..class_run_count {
            let class = read_u8(bytes, pos)?;
            if class & !(CLASS_ROLE_MASK | CLASS_SOURCE_EXPLICIT) != 0 {
                return None;
            }
            let len = read_u32(bytes, pos)?;
            if class & CLASS_ROLE_MASK == CLASS_ROLE_MULTICELL {
                multicell_runs += 1;
            }
            class_runs.push((class, len));
        }

        // A width past the widest terminal is malformed input, not a width to
        // clamp.
        let width = u32::value_from(read_u64(bytes, pos)?).ok()?;
        if usize::value_from(width).map_or(true, |w| w > MAX_COMPACT_ROW_WIDTH) {
            return None;
        }
        let origin = decode_row_origin(read_u8(bytes, pos)?)?;
        let join = decode_row_join(read_u8(bytes, pos)?)?;
        let line_width = decode_line_width(read_u8(bytes, pos)?)?;

        // The geometry words follow, one for each multicell cell the class
        // runs describe, and nothing for a row without one (nearly every row,
        // which skips the call).
        let multicell = if multicell_runs > 0 {
            Some(decode_geometries(bytes, pos, &class_runs, chars.len())?)
        } else {
            None
        };

        Some(Self {
            chars,
            tag_runs,
            class_runs,
            multicell,
            width,
            origin,
            join,
            line_width,
        })
    }
}

// ===========================================================================
// Byte-cursor primitives shared by every field encoder/decoder below.
// ===========================================================================

/// Read a single byte at the cursor, advancing it by one. `None` if `pos` is
/// at or past the end of `bytes`.
fn read_u8(bytes: &[u8], pos: &mut usize) -> Option<u8> {
    let b = *bytes.get(*pos)?;
    *pos += 1;
    Some(b)
}

/// Read `len` bytes at the cursor, advancing it by `len`. `None` if fewer
/// than `len` bytes remain, or if `pos + len` would overflow `usize`
/// (guards against a malformed/malicious length field causing an overflow
/// panic in range indexing).
fn read_bytes<'a>(bytes: &'a [u8], pos: &mut usize, len: usize) -> Option<&'a [u8]> {
    let end = pos.checked_add(len)?;
    let slice = bytes.get(*pos..end)?;
    *pos = end;
    Some(slice)
}

/// Read a little-endian `u16` at the cursor, advancing it by 2.
fn read_u16(bytes: &[u8], pos: &mut usize) -> Option<u16> {
    let slice = read_bytes(bytes, pos, 2)?;
    let arr: [u8; 2] = slice.try_into().ok()?;
    Some(u16::from_le_bytes(arr))
}

/// Read a little-endian `u32` at the cursor, advancing it by 4.
fn read_u32(bytes: &[u8], pos: &mut usize) -> Option<u32> {
    let slice = read_bytes(bytes, pos, 4)?;
    let arr: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_le_bytes(arr))
}

/// Read a little-endian `u64` at the cursor, advancing it by 8.
fn read_u64(bytes: &[u8], pos: &mut usize) -> Option<u64> {
    let slice = read_bytes(bytes, pos, 8)?;
    let arr: [u8; 8] = slice.try_into().ok()?;
    Some(u64::from_le_bytes(arr))
}

// ===========================================================================
// `TChar` encoding
// ===========================================================================

/// Byte tags identifying which `TChar` variant follows.
///
/// `TChar::Ascii(b' ')` and `TChar::Space` (likewise `Ascii(b'\n')` and
/// `TChar::NewLine`) are byte-identical via `as_bytes()`, so the variant
/// must be explicitly tagged rather than inferred from the payload byte —
/// otherwise decoding would silently normalize an `Ascii` space/newline
/// into the dedicated `Space`/`NewLine` variant.
const TCHAR_TAG_ASCII: u8 = 0;
const TCHAR_TAG_UTF8: u8 = 1;
const TCHAR_TAG_SPACE: u8 = 2;
const TCHAR_TAG_NEWLINE: u8 = 3;
/// A grapheme cluster held in the pane's cluster table: the tag, then the
/// packed [`ClusterId`] as a little-endian `u32`. The text itself is not in the
/// row; it is resolved through the table that issued the id.
const TCHAR_TAG_CLUSTER: u8 = 4;

/// Append every `TChar` of `chars` to `out`, as [`encode_tchar`] encodes each.
///
/// A row of nothing but ASCII cells, which is most rows, is written in one pass
/// over space made for it up front, rather than as two pushes per cell: each
/// push checks the vector's capacity and stores its length back to memory, and
/// a loop of them is as fast or as slow as the alignment of its code happens to
/// make it. Any other row is encoded cell by cell, since a row of short ASCII
/// runs between other cells costs more to split than it saves.
fn encode_tchars(chars: &[TChar], out: &mut Vec<u8>) {
    if chars.iter().all(|c| matches!(c, TChar::Ascii(_))) {
        encode_ascii_run(chars, out);
    } else {
        for c in chars {
            encode_tchar(c, out);
        }
    }
}

/// Append a run of `TChar::Ascii` cells: a tag byte and the byte, for each.
fn encode_ascii_run(run: &[TChar], out: &mut Vec<u8>) {
    let start = out.len();
    out.resize(start.saturating_add(2 * run.len()), TCHAR_TAG_ASCII);
    let Some(written) = out.get_mut(start..) else {
        return;
    };
    for (slot, cell) in written.as_chunks_mut::<2>().0.iter_mut().zip(run) {
        if let ([_, byte], TChar::Ascii(value)) = (slot, cell) {
            *byte = *value;
        }
    }
}

fn encode_tchar(value: &TChar, out: &mut Vec<u8>) {
    match value {
        TChar::Ascii(b) => {
            out.push(TCHAR_TAG_ASCII);
            out.push(*b);
        }
        TChar::Utf8(buf, len) => {
            let bytes = &buf[..usize::from(*len)];
            out.push(TCHAR_TAG_UTF8);
            // `bytes.len()` is bounded by `TCHAR_MAX_UTF8_LEN` (14), so
            // `u8::value_from` cannot fail in practice; degrade to an
            // (unreachable) empty-payload length rather than panicking.
            let len = u8::value_from(bytes.len()).unwrap_or(0);
            out.push(len);
            out.extend_from_slice(bytes);
        }
        TChar::Cluster(id) => {
            out.push(TCHAR_TAG_CLUSTER);
            out.extend_from_slice(&id.raw().to_le_bytes());
        }
        TChar::Space => out.push(TCHAR_TAG_SPACE),
        TChar::NewLine => out.push(TCHAR_TAG_NEWLINE),
    }
}

/// Decode one `TChar` at the cursor and append it to `out`.
///
/// Each variant is pushed from its own arm so the value is written straight
/// into the vector's storage. Returning the `TChar` instead would assemble it
/// in a stack temporary that the caller then reads back as one 16-byte value
/// right after narrow stores wrote only its tag and payload, a store-forwarding
/// stall on every character of every decoded row.
fn decode_tchar_into(bytes: &[u8], pos: &mut usize, out: &mut Vec<TChar>) -> Option<()> {
    match read_u8(bytes, pos)? {
        TCHAR_TAG_ASCII => out.push(TChar::Ascii(read_u8(bytes, pos)?)),
        TCHAR_TAG_UTF8 => {
            let len = usize::from(read_u8(bytes, pos)?);
            // The `Utf8` variant never holds more than `TCHAR_MAX_UTF8_LEN`
            // bytes; a longer payload under this tag is malformed.
            if len > TCHAR_MAX_UTF8_LEN {
                return None;
            }
            let payload = read_bytes(bytes, pos, len)?;
            // Reconstruct explicitly as `Utf8`, never via
            // `new_from_single_char`/`From<char>` — those would alias a
            // single-byte space/newline payload back to `Space`/`NewLine`
            // instead of the `Utf8` variant the tag byte says was stored.
            TChar::push_inline_bytes(out, payload).ok()?;
        }
        // Any `u32` is accepted: an id that names no entry of the table it is
        // resolved against yields U+FFFD, it does not fail the decode.
        TCHAR_TAG_CLUSTER => out.push(TChar::Cluster(ClusterId::from_raw(read_u32(bytes, pos)?))),
        TCHAR_TAG_SPACE => out.push(TChar::Space),
        TCHAR_TAG_NEWLINE => out.push(TChar::NewLine),
        _ => return None,
    }
    Some(())
}

// ===========================================================================
// `TerminalColor` encoding
// ===========================================================================

const COLOR_TAG_DEFAULT: u8 = 0;
const COLOR_TAG_DEFAULT_BACKGROUND: u8 = 1;
const COLOR_TAG_DEFAULT_UNDERLINE: u8 = 2;
const COLOR_TAG_DEFAULT_CURSOR: u8 = 3;
const COLOR_TAG_BLACK: u8 = 4;
const COLOR_TAG_RED: u8 = 5;
const COLOR_TAG_GREEN: u8 = 6;
const COLOR_TAG_YELLOW: u8 = 7;
const COLOR_TAG_BLUE: u8 = 8;
const COLOR_TAG_MAGENTA: u8 = 9;
const COLOR_TAG_CYAN: u8 = 10;
const COLOR_TAG_WHITE: u8 = 11;
const COLOR_TAG_BRIGHT_YELLOW: u8 = 12;
const COLOR_TAG_BRIGHT_BLACK: u8 = 13;
const COLOR_TAG_BRIGHT_RED: u8 = 14;
const COLOR_TAG_BRIGHT_GREEN: u8 = 15;
const COLOR_TAG_BRIGHT_BLUE: u8 = 16;
const COLOR_TAG_BRIGHT_MAGENTA: u8 = 17;
const COLOR_TAG_BRIGHT_CYAN: u8 = 18;
const COLOR_TAG_BRIGHT_WHITE: u8 = 19;
const COLOR_TAG_CUSTOM: u8 = 20;
const COLOR_TAG_PALETTE_INDEX: u8 = 21;

fn encode_terminal_color(color: TerminalColor, out: &mut Vec<u8>) {
    match color {
        TerminalColor::Default => out.push(COLOR_TAG_DEFAULT),
        TerminalColor::DefaultBackground => out.push(COLOR_TAG_DEFAULT_BACKGROUND),
        TerminalColor::DefaultUnderlineColor => out.push(COLOR_TAG_DEFAULT_UNDERLINE),
        TerminalColor::DefaultCursorColor => out.push(COLOR_TAG_DEFAULT_CURSOR),
        TerminalColor::Black => out.push(COLOR_TAG_BLACK),
        TerminalColor::Red => out.push(COLOR_TAG_RED),
        TerminalColor::Green => out.push(COLOR_TAG_GREEN),
        TerminalColor::Yellow => out.push(COLOR_TAG_YELLOW),
        TerminalColor::Blue => out.push(COLOR_TAG_BLUE),
        TerminalColor::Magenta => out.push(COLOR_TAG_MAGENTA),
        TerminalColor::Cyan => out.push(COLOR_TAG_CYAN),
        TerminalColor::White => out.push(COLOR_TAG_WHITE),
        TerminalColor::BrightYellow => out.push(COLOR_TAG_BRIGHT_YELLOW),
        TerminalColor::BrightBlack => out.push(COLOR_TAG_BRIGHT_BLACK),
        TerminalColor::BrightRed => out.push(COLOR_TAG_BRIGHT_RED),
        TerminalColor::BrightGreen => out.push(COLOR_TAG_BRIGHT_GREEN),
        TerminalColor::BrightBlue => out.push(COLOR_TAG_BRIGHT_BLUE),
        TerminalColor::BrightMagenta => out.push(COLOR_TAG_BRIGHT_MAGENTA),
        TerminalColor::BrightCyan => out.push(COLOR_TAG_BRIGHT_CYAN),
        TerminalColor::BrightWhite => out.push(COLOR_TAG_BRIGHT_WHITE),
        TerminalColor::Custom(r, g, b) => {
            out.push(COLOR_TAG_CUSTOM);
            out.push(r);
            out.push(g);
            out.push(b);
        }
        TerminalColor::PaletteIndex(idx) => {
            out.push(COLOR_TAG_PALETTE_INDEX);
            out.push(idx);
        }
    }
}

fn decode_terminal_color(bytes: &[u8], pos: &mut usize) -> Option<TerminalColor> {
    match read_u8(bytes, pos)? {
        COLOR_TAG_DEFAULT => Some(TerminalColor::Default),
        COLOR_TAG_DEFAULT_BACKGROUND => Some(TerminalColor::DefaultBackground),
        COLOR_TAG_DEFAULT_UNDERLINE => Some(TerminalColor::DefaultUnderlineColor),
        COLOR_TAG_DEFAULT_CURSOR => Some(TerminalColor::DefaultCursorColor),
        COLOR_TAG_BLACK => Some(TerminalColor::Black),
        COLOR_TAG_RED => Some(TerminalColor::Red),
        COLOR_TAG_GREEN => Some(TerminalColor::Green),
        COLOR_TAG_YELLOW => Some(TerminalColor::Yellow),
        COLOR_TAG_BLUE => Some(TerminalColor::Blue),
        COLOR_TAG_MAGENTA => Some(TerminalColor::Magenta),
        COLOR_TAG_CYAN => Some(TerminalColor::Cyan),
        COLOR_TAG_WHITE => Some(TerminalColor::White),
        COLOR_TAG_BRIGHT_YELLOW => Some(TerminalColor::BrightYellow),
        COLOR_TAG_BRIGHT_BLACK => Some(TerminalColor::BrightBlack),
        COLOR_TAG_BRIGHT_RED => Some(TerminalColor::BrightRed),
        COLOR_TAG_BRIGHT_GREEN => Some(TerminalColor::BrightGreen),
        COLOR_TAG_BRIGHT_BLUE => Some(TerminalColor::BrightBlue),
        COLOR_TAG_BRIGHT_MAGENTA => Some(TerminalColor::BrightMagenta),
        COLOR_TAG_BRIGHT_CYAN => Some(TerminalColor::BrightCyan),
        COLOR_TAG_BRIGHT_WHITE => Some(TerminalColor::BrightWhite),
        COLOR_TAG_CUSTOM => {
            let r = read_u8(bytes, pos)?;
            let g = read_u8(bytes, pos)?;
            let b = read_u8(bytes, pos)?;
            Some(TerminalColor::Custom(r, g, b))
        }
        COLOR_TAG_PALETTE_INDEX => Some(TerminalColor::PaletteIndex(read_u8(bytes, pos)?)),
        _ => None,
    }
}

// ===========================================================================
// `FontDecorationFlags` / `FontWeight` / `ReverseVideo` / `BlinkState` encoding
// ===========================================================================

const FONT_DECO_ITALIC_BIT: u8 = 0b0000_0001;
const FONT_DECO_FAINT_BIT: u8 = 0b0000_0010;
const FONT_DECO_STRIKETHROUGH_BIT: u8 = 0b0000_0100;
const FONT_DECO_UNDERLINE_SHIFT: u8 = 3;
/// The underline field is three bits wide (bits 3-5 of the low byte).
const FONT_DECO_UNDERLINE_MASK: u8 = 0b111;
const FONT_DECO_OVERLINE_BIT: u8 = 0b0100_0000;
const FONT_DECO_IDEOGRAM_STRESS_BIT: u8 = 0b1000_0000;
/// High byte: framing in bits 0-1 (no shift), then two further two-bit
/// fields and the two script flags.
const FONT_DECO_TWO_BIT_MASK: u8 = 0b11;
const FONT_DECO_IDEOGRAM_UNDERLINE_SHIFT: u8 = 2;
const FONT_DECO_IDEOGRAM_OVERLINE_SHIFT: u8 = 4;
const FONT_DECO_SUPERSCRIPT_BIT: u8 = 0b0100_0000;
const FONT_DECO_SUBSCRIPT_BIT: u8 = 0b1000_0000;

/// Encode via `FontDecorationFlags`'s public API (`contains`/
/// `underline_style`) rather than reaching into its private inner bits —
/// that bitfield is a `freminal-common` implementation detail, not a
/// stable wire format, and the two happen to already look similar only by
/// coincidence.
///
/// The result is a 16-bit word written little-endian, with its own layout
/// (independent of the in-memory bit layout):
///
/// ```text
/// low byte:  bit 0 italic, bit 1 faint, bit 2 strikethrough,
///            bits 3-5 underline style, bit 6 overline, bit 7 ideogram stress
/// high byte: bits 0-1 framing, bits 2-3 ideogram underline,
///            bits 4-5 ideogram overline, bit 6 superscript, bit 7 subscript
/// ```
const fn encode_font_decorations(flags: FontDecorationFlags) -> u16 {
    let mut byte = 0u8;
    if flags.contains(FontDecorations::Italic) {
        byte |= FONT_DECO_ITALIC_BIT;
    }
    if flags.contains(FontDecorations::Faint) {
        byte |= FONT_DECO_FAINT_BIT;
    }
    if flags.contains(FontDecorations::Strikethrough) {
        byte |= FONT_DECO_STRIKETHROUGH_BIT;
    }
    let underline_bits: u8 = match flags.underline_style() {
        UnderlineStyle::None => 0,
        UnderlineStyle::Single => 1,
        UnderlineStyle::Double => 2,
        UnderlineStyle::Curly => 3,
        UnderlineStyle::Dotted => 4,
        UnderlineStyle::Dashed => 5,
    };
    if matches!(flags.overline(), Overline::On) {
        byte |= FONT_DECO_OVERLINE_BIT;
    }
    if matches!(flags.ideogram_stress(), IdeogramStress::Marked) {
        byte |= FONT_DECO_IDEOGRAM_STRESS_BIT;
    }

    let framing_bits: u8 = match flags.framing() {
        Framing::None => 0,
        Framing::Framed => 1,
        Framing::Encircled => 2,
    };
    let ideogram_underline_bits: u8 = match flags.ideogram_underline() {
        IdeogramUnderline::None => 0,
        IdeogramUnderline::Single => 1,
        IdeogramUnderline::Double => 2,
    };
    let ideogram_overline_bits: u8 = match flags.ideogram_overline() {
        IdeogramOverline::None => 0,
        IdeogramOverline::Single => 1,
        IdeogramOverline::Double => 2,
    };
    let mut high = framing_bits
        | (ideogram_underline_bits << FONT_DECO_IDEOGRAM_UNDERLINE_SHIFT)
        | (ideogram_overline_bits << FONT_DECO_IDEOGRAM_OVERLINE_SHIFT);
    if matches!(flags.superscript(), Superscript::On) {
        high |= FONT_DECO_SUPERSCRIPT_BIT;
    }
    if matches!(flags.subscript(), Subscript::On) {
        high |= FONT_DECO_SUBSCRIPT_BIT;
    }

    // Widening a `u8` is lossless; `u16::from` is not const, so build the
    // word from its two bytes.
    u16::from_le_bytes([byte | (underline_bits << FONT_DECO_UNDERLINE_SHIFT), high])
}

/// Total: any 16-bit value decodes to *some* `FontDecorationFlags` (unknown
/// underline and two-bit field patterns fall back to their "none" value), so
/// this never fails.
const fn decode_font_decorations(word: u16) -> FontDecorationFlags {
    let [byte, high] = word.to_le_bytes();
    let mut flags = FontDecorationFlags::empty();
    if byte & FONT_DECO_ITALIC_BIT != 0 {
        flags.insert(FontDecorations::Italic);
    }
    if byte & FONT_DECO_FAINT_BIT != 0 {
        flags.insert(FontDecorations::Faint);
    }
    if byte & FONT_DECO_STRIKETHROUGH_BIT != 0 {
        flags.insert(FontDecorations::Strikethrough);
    }
    if byte & FONT_DECO_OVERLINE_BIT != 0 {
        flags.set_overline(Overline::On);
    }
    if byte & FONT_DECO_IDEOGRAM_STRESS_BIT != 0 {
        flags.set_ideogram_stress(IdeogramStress::Marked);
    }
    flags.set_framing(match high & FONT_DECO_TWO_BIT_MASK {
        1 => Framing::Framed,
        2 => Framing::Encircled,
        _ => Framing::None,
    });
    flags.set_ideogram_underline(
        match (high >> FONT_DECO_IDEOGRAM_UNDERLINE_SHIFT) & FONT_DECO_TWO_BIT_MASK {
            1 => IdeogramUnderline::Single,
            2 => IdeogramUnderline::Double,
            _ => IdeogramUnderline::None,
        },
    );
    flags.set_ideogram_overline(
        match (high >> FONT_DECO_IDEOGRAM_OVERLINE_SHIFT) & FONT_DECO_TWO_BIT_MASK {
            1 => IdeogramOverline::Single,
            2 => IdeogramOverline::Double,
            _ => IdeogramOverline::None,
        },
    );
    if high & FONT_DECO_SUPERSCRIPT_BIT != 0 {
        flags.set_superscript(Superscript::On);
    }
    if high & FONT_DECO_SUBSCRIPT_BIT != 0 {
        flags.set_subscript(Subscript::On);
    }
    // The underline field is the top bits of the low byte's lower six.
    let underline_bits = (byte >> FONT_DECO_UNDERLINE_SHIFT) & FONT_DECO_UNDERLINE_MASK;
    let style = match underline_bits {
        1 => UnderlineStyle::Single,
        2 => UnderlineStyle::Double,
        3 => UnderlineStyle::Curly,
        4 => UnderlineStyle::Dotted,
        5 => UnderlineStyle::Dashed,
        _ => UnderlineStyle::None,
    };
    flags.set_underline_style(style);
    flags
}

const fn encode_font_weight(weight: FontWeight) -> u8 {
    match weight {
        FontWeight::Normal => 0,
        FontWeight::Bold => 1,
    }
}

const fn decode_font_weight(byte: u8) -> Option<FontWeight> {
    match byte {
        0 => Some(FontWeight::Normal),
        1 => Some(FontWeight::Bold),
        _ => None,
    }
}

const fn encode_reverse_video(reverse_video: ReverseVideo) -> u8 {
    match reverse_video {
        ReverseVideo::Off => 0,
        ReverseVideo::On => 1,
    }
}

const fn decode_reverse_video(byte: u8) -> Option<ReverseVideo> {
    match byte {
        0 => Some(ReverseVideo::Off),
        1 => Some(ReverseVideo::On),
        _ => None,
    }
}

const fn encode_blink(state: BlinkState) -> u8 {
    match state {
        BlinkState::None => 0,
        BlinkState::Slow => 1,
        BlinkState::Fast => 2,
    }
}

const fn decode_blink(byte: u8) -> Option<BlinkState> {
    match byte {
        0 => Some(BlinkState::None),
        1 => Some(BlinkState::Slow),
        2 => Some(BlinkState::Fast),
        _ => None,
    }
}

/// Bit of the blink byte that holds concealment; bits 0 and 1 hold the blink
/// state. A format run with visible text writes the byte it always did.
const CONCEALED_BIT: u8 = 0b100;

const fn encode_blink_and_concealment(blink: BlinkState, concealment: Concealment) -> u8 {
    let concealed = match concealment {
        Concealment::Visible => 0,
        Concealment::Concealed => CONCEALED_BIT,
    };
    encode_blink(blink) | concealed
}

const fn decode_blink_and_concealment(byte: u8) -> Option<(BlinkState, Concealment)> {
    let concealment = match byte & CONCEALED_BIT {
        0 => Concealment::Visible,
        _ => Concealment::Concealed,
    };
    match decode_blink(byte & !CONCEALED_BIT) {
        Some(blink) => Some((blink, concealment)),
        None => None,
    }
}

// ===========================================================================
// Hyperlink encoding
// ===========================================================================

/// A run without a hyperlink.
const LINK_NONE: u8 = 0;
/// A run with a hyperlink: its number in the [`LinkTable`] follows.
const LINK_NUMBERED: u8 = 1;

/// The hyperlinks of the rows serialised together, held beside the bytes.
///
/// A row has a format run for every change of style, and every run of a link
/// carries the link. Writing the text with each run would cost the number of
/// runs times the length of the link, both chosen by the program that printed
/// it: a few hundred kilobytes of output could need gigabytes. Writing it once
/// for each compressed block would not be enough either, because a program that
/// pauses after every line gets a block for every line.
///
/// So the text is not in the rows' bytes. The runs hold a number, and this
/// holds the link itself, which is the one allocation made when its OSC 8
/// sequence arrived. However the rows are cut into blocks, a link's text exists
/// once; see [`crate::compressed_block::CompressedBlock::pack_links`].
#[derive(Debug, Default)]
pub struct LinkTable {
    links: Vec<Arc<Url>>,
    /// The number of each link, by allocation: no text is compared. `links`
    /// keeps every allocation alive, so an address is never used again.
    numbers: FxHashMap<*const Url, u32>,
    /// The link of the last run that had one: neighbouring runs mostly share it.
    last: Option<(*const Url, u32)>,
}

impl LinkTable {
    /// The links, in the order of their numbers.
    #[must_use]
    pub fn links(&self) -> &[Arc<Url>] {
        &self.links
    }

    /// The links alone, for when no more rows will be written.
    #[must_use]
    pub fn into_links(self) -> Box<[Arc<Url>]> {
        self.links.into_boxed_slice()
    }

    fn number(&mut self, url: &Arc<Url>) -> u32 {
        let address = Arc::as_ptr(url);
        if let Some((last, number)) = self.last
            && last == address
        {
            return number;
        }
        let links = &mut self.links;
        let number = *self.numbers.entry(address).or_insert_with(|| {
            // One table serves a few hundred rows, so the count is nowhere near
            // `u32::MAX`.
            let next = u32::value_from(links.len()).unwrap_or(u32::MAX);
            links.push(Arc::clone(url));
            next
        });
        self.last = Some((address, number));
        number
    }
}

fn encode_string(s: &str, out: &mut Vec<u8>) {
    // Declared links are capped at a few kilobytes and detected ones are never
    // stored, so the length is nowhere near `u32::MAX`.
    let len = u32::value_from(s.len()).unwrap_or(u32::MAX);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn decode_string(bytes: &[u8], pos: &mut usize) -> Option<String> {
    let len = usize::value_from(read_u32(bytes, pos)?).unwrap_or(usize::MAX);
    let payload = read_bytes(bytes, pos, len)?;
    String::from_utf8(payload.to_vec()).ok()
}

/// Append the text of a link: its id, if any, and its URI.
pub(crate) fn encode_link_text(link: &Url, out: &mut Vec<u8>) {
    match &link.id {
        None => out.push(0),
        Some(id) => {
            out.push(1);
            encode_string(id, out);
        }
    }
    encode_string(&link.url, out);
}

/// Decode what [`encode_link_text`] wrote at the cursor.
pub(crate) fn decode_link_text(bytes: &[u8], pos: &mut usize) -> Option<Url> {
    let id = match read_u8(bytes, pos)? {
        0 => None,
        1 => Some(decode_string(bytes, pos)?),
        _ => return None,
    };
    Some(Url::new(id, decode_string(bytes, pos)?))
}

fn encode_link(url: Option<&Arc<Url>>, links: &mut LinkTable, out: &mut Vec<u8>) {
    match url {
        None => out.push(LINK_NONE),
        Some(url) => {
            out.push(LINK_NUMBERED);
            out.extend_from_slice(&links.number(url).to_le_bytes());
        }
    }
}

// ===========================================================================
// `FormatTag` encoding
// ===========================================================================

fn encode_format_tag(tag: &FormatTag, links: &mut LinkTable, out: &mut Vec<u8>) {
    // `start`/`end` are deliberately not serialized — see the doc comment
    // on `CompactRow::to_bytes` for the full evidence trail. That safety
    // rests on the invariant that every `Cell`-resident `FormatTag` carries
    // the default `(0, usize::MAX)` range. Assert it in debug builds so a
    // future change that ever puts a non-default range on a stored cell's
    // tag fails loudly here rather than silently normalizing it away.
    debug_assert!(
        tag.start == 0 && tag.end == usize::MAX,
        "CompactRow serialization drops FormatTag::start/end; a stored cell \
         tag with a non-default range ({}, {}) would be silently normalized",
        tag.start,
        tag.end,
    );
    encode_terminal_color(tag.colors.color, out);
    encode_terminal_color(tag.colors.background_color, out);
    encode_terminal_color(tag.colors.underline_color, out);
    out.push(encode_reverse_video(tag.colors.reverse_video));
    out.push(encode_font_weight(tag.attributes.font_weight()));
    out.extend_from_slice(&encode_font_decorations(tag.attributes.decorations()).to_le_bytes());
    encode_link(tag.url.as_ref(), links, out);
    out.push(encode_blink_and_concealment(
        tag.attributes.blink(),
        tag.attributes.concealment(),
    ));
}

/// Decode the `url: Option<Arc<Url>>` field written by [`encode_link`].
///
/// Inlined directly into [`decode_format_tag`] rather than factored into a
/// standalone `decode_url` helper: the field's own type is already
/// `Option<Arc<Url>>`, so a helper mirroring the rest of this module's
/// "`Option<T>`, `None` means malformed" convention would need to return
/// `Option<Option<Arc<Url>>>` — clippy's `option_option` lint (correctly)
/// flags that shape. Keeping the presence-byte match inline here means the
/// single `Option<Arc<Url>>` produced is unambiguous: it *is* the decoded
/// field value, and a malformed/truncated input instead short-circuits the
/// enclosing `decode_format_tag` via `return None` before reaching the
/// point where it would need to be wrapped again.
fn decode_format_tag(bytes: &[u8], pos: &mut usize, links: &[Arc<Url>]) -> Option<FormatTag> {
    let color = decode_terminal_color(bytes, pos)?;
    let background_color = decode_terminal_color(bytes, pos)?;
    let underline_color = decode_terminal_color(bytes, pos)?;
    let reverse_video = decode_reverse_video(read_u8(bytes, pos)?)?;
    let font_weight = decode_font_weight(read_u8(bytes, pos)?)?;
    let font_decorations = decode_font_decorations(read_u16(bytes, pos)?);

    let url = match read_u8(bytes, pos)? {
        LINK_NONE => None,
        LINK_NUMBERED => {
            let number = usize::value_from(read_u32(bytes, pos)?).ok()?;
            Some(Arc::clone(links.get(number)?))
        }
        _ => return None,
    };

    let (blink, concealment) = decode_blink_and_concealment(read_u8(bytes, pos)?)?;
    let mut attributes = TextAttributes::new(font_weight, font_decorations, blink);
    attributes.set_concealment(concealment);

    Some(FormatTag {
        // Reconstructed with the default positional range — see the
        // doc comment on `CompactRow::to_bytes`.
        start: 0,
        end: usize::MAX,
        colors: StateColors {
            color,
            background_color,
            underline_color,
            reverse_video,
        },
        attributes,
        url,
    })
}

// ===========================================================================
// `RowOrigin` / `RowJoin` / `LineWidth` encoding
// ===========================================================================

const fn encode_row_origin(origin: RowOrigin) -> u8 {
    match origin {
        RowOrigin::HardBreak => 0,
        RowOrigin::SoftWrap => 1,
        RowOrigin::ScrollFill => 2,
    }
}

const fn decode_row_origin(byte: u8) -> Option<RowOrigin> {
    match byte {
        0 => Some(RowOrigin::HardBreak),
        1 => Some(RowOrigin::SoftWrap),
        2 => Some(RowOrigin::ScrollFill),
        _ => None,
    }
}

const fn encode_row_join(join: RowJoin) -> u8 {
    match join {
        RowJoin::NewLogicalLine => 0,
        RowJoin::ContinueLogicalLine => 1,
    }
}

const fn decode_row_join(byte: u8) -> Option<RowJoin> {
    match byte {
        0 => Some(RowJoin::NewLogicalLine),
        1 => Some(RowJoin::ContinueLogicalLine),
        _ => None,
    }
}

const fn encode_line_width(width: LineWidth) -> u8 {
    match width {
        LineWidth::Normal => 0,
        LineWidth::DoubleWidth => 1,
        LineWidth::DoubleHeightTop => 2,
        LineWidth::DoubleHeightBottom => 3,
    }
}

const fn decode_line_width(byte: u8) -> Option<LineWidth> {
    match byte {
        0 => Some(LineWidth::Normal),
        1 => Some(LineWidth::DoubleWidth),
        2 => Some(LineWidth::DoubleHeightTop),
        3 => Some(LineWidth::DoubleHeightBottom),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use freminal_common::{
        buffer_states::{cluster_table::ClusterTable, fonts::FontWeight, url::Url},
        colors::TerminalColor,
    };

    use freminal_common::buffer_states::cell_width::CellWidth;

    use super::*;

    /// Guard the measured sizes of the types this module's space accounting
    /// depends on. If either changes, the heap-savings claims documented at
    /// the top of this module (and measured in the round-trip tests) must be
    /// re-verified. Kept as a targeted `#[test]` rather than a crate-level
    /// `const` assertion so an unrelated field addition (or a different
    /// pointer width) surfaces as a single failing test in CI rather than a
    /// crate-wide `cargo build` failure.
    #[test]
    fn cell_and_format_tag_sizes_match_documented_space_savings() {
        // `CellRole` is 4 bytes, not 1: the multicell variant holds a 4-byte
        // geometry whose first byte takes only seven values, and the three
        // unit variants live in the other byte values of that byte. A payload
        // with a single niche (a `NonZeroU32`) would not fit the three unit
        // variants and would make the role 8 bytes and `Cell` 72. A role of
        // 4 bytes still leaves `Cell` at 64: its fields add up to 61 bytes
        // (16 + 40 + 4 + 1) and the size rounds up to a multiple of 8.
        assert_eq!(
            core::mem::size_of::<CellRole>(),
            4,
            "CellRole size changed — the multicell geometry must supply its niche"
        );
        assert_eq!(
            core::mem::size_of::<Cell>(),
            64,
            "Cell size changed — re-measure CompactRow's space savings"
        );
        assert_eq!(
            core::mem::size_of::<FormatTag>(),
            40,
            "FormatTag size changed — re-measure CompactRow's space savings"
        );
        assert_eq!(
            core::mem::size_of::<TextAttributes>(),
            3,
            "TextAttributes size changed — FormatTag and Cell would grow"
        );
        assert_eq!(
            core::mem::size_of::<TChar>(),
            16,
            "TChar size changed — re-measure Cell and CompactRow's space savings"
        );
    }

    fn bold_tag() -> FormatTag {
        let mut tag = FormatTag::default();
        tag.attributes.set_font_weight(FontWeight::Bold);
        tag
    }

    fn tag_with_decorations(flags: FontDecorationFlags) -> FormatTag {
        let mut tag = FormatTag::default();
        tag.attributes.set_decorations(flags);
        tag
    }

    /// Decode one `TChar` at the cursor, as [`decode_tchar_into`] does into a
    /// vector, returning it by value.
    fn decode_tchar(bytes: &[u8], pos: &mut usize) -> Option<TChar> {
        let mut out = Vec::with_capacity(1);
        decode_tchar_into(bytes, pos, &mut out)?;
        out.pop()
    }

    /// A single grapheme cluster of exactly `len` bytes: a base character
    /// (1-byte `a` for odd lengths, 2-byte `é` for even) followed by U+0301
    /// combining acute accents (2 bytes each).
    fn cluster_of_len(len: usize) -> String {
        let mut s = String::from(if len % 2 == 1 { "a" } else { "\u{00E9}" });
        while s.len() < len {
            s.push('\u{0301}');
        }
        assert_eq!(s.len(), len);
        s
    }

    fn ascii_row(width: usize, text: &str, tag: &FormatTag) -> Row {
        let mut row = Row::new(width);
        let chars: Vec<TChar> = text.bytes().map(TChar::Ascii).collect();
        row.insert_text(0, &chars, tag);
        row
    }

    fn assert_round_trip_exact(row: &Row) {
        let compact = CompactRow::from_row(row);
        let rebuilt = compact.to_row();

        assert_eq!(
            rebuilt.cells(),
            row.cells(),
            "cell contents must match exactly"
        );
        assert_eq!(rebuilt.max_width(), row.max_width());
        assert_eq!(rebuilt.origin, row.origin);
        assert_eq!(rebuilt.join, row.join);
        assert_eq!(rebuilt.line_width, row.line_width);
        // `dirty` is explicitly exempt from the round-trip identity.
    }

    // -----------------------------------------------------------------------
    // Plain ASCII row, default format
    // -----------------------------------------------------------------------

    #[test]
    fn round_trip_plain_ascii_row() {
        let row = ascii_row(20, "hello world", &FormatTag::default());
        assert_round_trip_exact(&row);

        let compact = CompactRow::from_row(&row);
        // Uniform default formatting across the whole row -> a single run.
        assert_eq!(compact.tag_run_count(), 1);
    }

    // -----------------------------------------------------------------------
    // Colored runs: multiple FormatTag runs, coalescing verified
    // -----------------------------------------------------------------------

    #[test]
    fn round_trip_colored_runs_and_coalescing() {
        let mut row = Row::new(10);
        let default_tag = FormatTag::default();
        let mut red_tag = FormatTag::default();
        red_tag.colors.set_color(TerminalColor::Red);
        let bold_tag = bold_tag();

        // "AA" default, "BB" red, "CC" bold, "DD" red again (not adjacent to
        // the first red run, so it must NOT be coalesced with it).
        row.insert_text(0, &[TChar::Ascii(b'A'), TChar::Ascii(b'A')], &default_tag);
        row.insert_text(2, &[TChar::Ascii(b'B'), TChar::Ascii(b'B')], &red_tag);
        row.insert_text(4, &[TChar::Ascii(b'C'), TChar::Ascii(b'C')], &bold_tag);
        row.insert_text(6, &[TChar::Ascii(b'D'), TChar::Ascii(b'D')], &red_tag);

        assert_round_trip_exact(&row);

        let compact = CompactRow::from_row(&row);
        // 4 distinct runs: default(2), red(2), bold(2), red(2) — the two red
        // runs are NOT adjacent, so they are not coalesced into one.
        assert_eq!(compact.tag_run_count(), 4);
    }

    #[test]
    fn uniform_row_has_far_fewer_runs_than_varied_row() {
        let uniform = ascii_row(40, &"x".repeat(40), &FormatTag::default());
        let varied_tag_a = bold_tag();

        let mut varied = Row::new(40);
        for i in 0..40 {
            let tag = if i % 2 == 0 {
                FormatTag::default()
            } else {
                varied_tag_a.clone()
            };
            varied.insert_text(i, &[TChar::Ascii(b'x')], &tag);
        }

        let uniform_compact = CompactRow::from_row(&uniform);
        let varied_compact = CompactRow::from_row(&varied);

        assert_eq!(uniform_compact.tag_run_count(), 1);
        assert_eq!(varied_compact.tag_run_count(), 40);
        assert!(uniform_compact.tag_run_count() < varied_compact.tag_run_count());
    }

    // -----------------------------------------------------------------------
    // Mixed tags with a URL (Arc<Url>): preserved and shared, not deep-copied
    // -----------------------------------------------------------------------

    #[test]
    fn round_trip_preserves_and_shares_url_arc() {
        let mut row = Row::new(10);
        let default_tag = FormatTag::default();
        let url = Arc::new(Url::new(None, "https://example.com".to_string()));
        let url_tag = FormatTag {
            url: Some(Arc::clone(&url)),
            ..FormatTag::default()
        };

        row.insert_text(0, &[TChar::Ascii(b'a')], &default_tag);
        row.insert_text(1, &[TChar::Ascii(b'b'), TChar::Ascii(b'c')], &url_tag);

        assert_round_trip_exact(&row);

        let compact = CompactRow::from_row(&row);
        // The url-tagged run should be a single coalesced run (both cells
        // carry `==` tags).
        assert_eq!(compact.tag_run_count(), 2);

        // The Arc for the shared run is the very same allocation (refcount
        // bump only, not a deep copy of the URL string).
        let url_run_tag = &compact.tag_runs[1].0;
        let stored_url = url_run_tag.url.as_ref().expect("expected a url");
        assert!(Arc::ptr_eq(stored_url, &url));
        assert_eq!(stored_url.url, "https://example.com");

        let rebuilt = compact.to_row();
        let rebuilt_url = rebuilt.cells()[1].tag().url.as_ref().expect("url");
        assert_eq!(rebuilt_url.url, "https://example.com");
        assert_eq!(rebuilt_url, &url);
    }

    // -----------------------------------------------------------------------
    // Wide char (head + continuation)
    // -----------------------------------------------------------------------

    #[test]
    fn round_trip_wide_char_head_and_continuation() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.insert_text(0, &[TChar::from('中')], &tag);

        assert!(row.cells()[0].is_head());
        assert!(row.cells()[1].is_continuation());

        assert_round_trip_exact(&row);
    }

    // -----------------------------------------------------------------------
    // Orphan continuation cell (continuation with no head)
    // -----------------------------------------------------------------------

    #[test]
    fn round_trip_orphan_continuation_cell() {
        let mut row = Row::new(5);
        row.cells_mut_push(Cell::new(
            TChar::Ascii(b'a'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        ));
        // An orphan continuation: no preceding head cell.
        row.cells_mut_push(Cell::wide_continuation());
        row.cells_mut_push(Cell::new(
            TChar::Ascii(b'b'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        ));

        assert!(!row.cells()[0].is_continuation());
        assert!(row.cells()[1].is_continuation());
        assert!(!row.cells()[1].is_head());

        assert_round_trip_exact(&row);
    }

    // -----------------------------------------------------------------------
    // Blank/sparse row (empty cells vec)
    // -----------------------------------------------------------------------

    #[test]
    fn round_trip_blank_sparse_row() {
        let row = Row::new(80);
        assert_eq!(row.cells(), []);
        assert_round_trip_exact(&row);

        let compact = CompactRow::from_row(&row);
        assert_eq!(compact.tag_runs, []);
        assert_eq!(compact.class_runs, []);
        assert_eq!(compact.chars, [] as [TChar; 0]);
    }

    // -----------------------------------------------------------------------
    // Non-default origin/join/line_width
    // -----------------------------------------------------------------------

    #[test]
    fn round_trip_nondefault_origin_join_line_width() {
        let tag = FormatTag::default();
        let chars: Vec<TChar> = b"soft-wrapped".iter().map(|&b| TChar::Ascii(b)).collect();
        let mut cells = Vec::new();
        for c in &chars {
            cells.push(Cell::new(
                *c,
                tag.clone(),
                CellWidth::Single,
                WidthSource::Natural,
            ));
        }
        let mut row = Row::from_cells(40, RowOrigin::SoftWrap, RowJoin::ContinueLogicalLine, cells);
        row.line_width = LineWidth::DoubleWidth;

        assert_round_trip_exact(&row);
    }

    // -----------------------------------------------------------------------
    // Size / heap-savings assertion
    // -----------------------------------------------------------------------

    #[test]
    fn compact_row_heap_bytes_smaller_than_per_cell_row_for_uniform_formatting() {
        // A representative 200-column row with uniform (non-default, so it's
        // not trivially sparse) formatting: every cell in `Row` pays the full
        // `size_of::<Cell>()` cost, but `CompactRow` collapses the formatting
        // into a single run.
        let width = 200;
        let mut tag = FormatTag::default();
        tag.colors.set_color(TerminalColor::Green);

        let text = "x".repeat(width);
        let row = ascii_row(width, &text, &tag);

        let compact = CompactRow::from_row(&row);
        assert_eq!(compact.tag_run_count(), 1);

        let row_per_cell_cost = core::mem::size_of_val(row.cells());
        let compact_cost = compact.heap_bytes();

        assert!(
            compact_cost < row_per_cell_cost,
            "compact heap cost ({compact_cost}) should be materially smaller than \
             the equivalent Row's per-cell cost ({row_per_cell_cost})"
        );
        // Sanity: the saving should not be trivial for a 200-cell uniform row.
        assert!(row_per_cell_cost / compact_cost.max(1) >= 2);
    }

    // -----------------------------------------------------------------------
    // Run-length invariants
    // -----------------------------------------------------------------------

    #[test]
    fn run_lengths_sum_to_chars_len() {
        let row = ascii_row(30, "some text here to test runs!!", &FormatTag::default());
        let compact = CompactRow::from_row(&row);

        let tag_total: u32 = compact.tag_runs.iter().map(|(_, len)| *len).sum();
        let wide_total: u32 = compact.class_runs.iter().map(|(_, len)| *len).sum();

        assert_eq!(usize::try_from(tag_total).unwrap(), compact.chars.len());
        assert_eq!(usize::try_from(wide_total).unwrap(), compact.chars.len());
    }

    // -----------------------------------------------------------------------
    // Byte serialization round-trip (`to_bytes`/`from_bytes`)
    // -----------------------------------------------------------------------

    /// Round-trip `row` through `CompactRow::to_bytes`/`from_bytes` and
    /// assert the decoded row is cell-for-cell, metadata-for-metadata
    /// identical to the original (mirrors `assert_round_trip_exact`, but
    /// through the byte format rather than the in-memory `CompactRow`).
    fn assert_byte_round_trip_exact(row: &Row) {
        let compact = CompactRow::from_row(row);
        let mut table = LinkTable::default();
        let bytes = compact.to_bytes(&mut table);
        let (decoded, consumed) =
            CompactRow::from_bytes(&bytes, table.links()).expect("bytes should decode");
        assert_eq!(
            consumed,
            bytes.len(),
            "from_bytes must consume every byte to_bytes wrote"
        );

        let rebuilt = decoded.to_row();
        assert_eq!(
            rebuilt.cells(),
            row.cells(),
            "cell contents must match exactly"
        );
        assert_eq!(rebuilt.max_width(), row.max_width());
        assert_eq!(rebuilt.origin, row.origin);
        assert_eq!(rebuilt.join, row.join);
        assert_eq!(rebuilt.line_width, row.line_width);
    }

    #[test]
    fn byte_round_trip_plain_ascii_row() {
        let row = ascii_row(20, "hello world", &FormatTag::default());
        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_colored_runs() {
        let mut row = Row::new(10);
        let default_tag = FormatTag::default();
        let mut red_tag = FormatTag::default();
        red_tag.colors.set_color(TerminalColor::Red);
        let mut custom_tag = FormatTag::default();
        custom_tag
            .colors
            .set_background_color(TerminalColor::Custom(10, 20, 30));
        let mut palette_tag = FormatTag::default();
        palette_tag
            .colors
            .set_underline_color(TerminalColor::PaletteIndex(200));

        row.insert_text(0, &[TChar::Ascii(b'A'), TChar::Ascii(b'A')], &default_tag);
        row.insert_text(2, &[TChar::Ascii(b'B'), TChar::Ascii(b'B')], &red_tag);
        row.insert_text(4, &[TChar::Ascii(b'C'), TChar::Ascii(b'C')], &custom_tag);
        row.insert_text(6, &[TChar::Ascii(b'D'), TChar::Ascii(b'D')], &palette_tag);

        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_all_named_colors() {
        // Every named `TerminalColor` variant, to exercise every encode/decode tag byte.
        let colors = [
            TerminalColor::Default,
            TerminalColor::DefaultBackground,
            TerminalColor::DefaultUnderlineColor,
            TerminalColor::DefaultCursorColor,
            TerminalColor::Black,
            TerminalColor::Red,
            TerminalColor::Green,
            TerminalColor::Yellow,
            TerminalColor::Blue,
            TerminalColor::Magenta,
            TerminalColor::Cyan,
            TerminalColor::White,
            TerminalColor::BrightYellow,
            TerminalColor::BrightBlack,
            TerminalColor::BrightRed,
            TerminalColor::BrightGreen,
            TerminalColor::BrightBlue,
            TerminalColor::BrightMagenta,
            TerminalColor::BrightCyan,
            TerminalColor::BrightWhite,
            TerminalColor::Custom(1, 2, 3),
            TerminalColor::PaletteIndex(42),
        ];

        let mut row = Row::new(colors.len());
        for (i, color) in colors.iter().enumerate() {
            let mut tag = FormatTag::default();
            tag.colors.set_color(*color);
            row.insert_text(i, &[TChar::Ascii(b'x')], &tag);
        }

        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_bold_and_each_decoration() {
        let mut row = Row::new(10);

        let bold_tag = bold_tag();
        row.insert_text(0, &[TChar::Ascii(b'a')], &bold_tag);

        let mut italic_flags = FontDecorationFlags::empty();
        italic_flags.insert(FontDecorations::Italic);
        let italic_tag = tag_with_decorations(italic_flags);
        row.insert_text(1, &[TChar::Ascii(b'b')], &italic_tag);

        let mut faint_flags = FontDecorationFlags::empty();
        faint_flags.insert(FontDecorations::Faint);
        let faint_tag = tag_with_decorations(faint_flags);
        row.insert_text(2, &[TChar::Ascii(b'c')], &faint_tag);

        let mut strike_flags = FontDecorationFlags::empty();
        strike_flags.insert(FontDecorations::Strikethrough);
        let strike_tag = tag_with_decorations(strike_flags);
        row.insert_text(3, &[TChar::Ascii(b'd')], &strike_tag);

        let mut combined_flags = FontDecorationFlags::empty();
        combined_flags.insert(FontDecorations::Italic);
        combined_flags.insert(FontDecorations::Faint);
        combined_flags.insert(FontDecorations::Strikethrough);
        let combined_tag = FormatTag {
            attributes: TextAttributes::new(FontWeight::Bold, combined_flags, BlinkState::Slow),
            ..FormatTag::default()
        };
        row.insert_text(4, &[TChar::Ascii(b'e')], &combined_tag);

        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_every_underline_style() {
        let styles = [
            UnderlineStyle::None,
            UnderlineStyle::Single,
            UnderlineStyle::Double,
            UnderlineStyle::Curly,
            UnderlineStyle::Dotted,
            UnderlineStyle::Dashed,
        ];

        let mut row = Row::new(styles.len());
        for (i, style) in styles.iter().enumerate() {
            let mut flags = FontDecorationFlags::empty();
            flags.set_underline_style(*style);
            let tag = tag_with_decorations(flags);
            row.insert_text(i, &[TChar::Ascii(b'u')], &tag);
        }

        assert_byte_round_trip_exact(&row);
    }

    /// Every value of each SGR 51-75 field on its own.
    fn single_field_decorations() -> Vec<FontDecorationFlags> {
        let mut all = Vec::new();
        for v in [Framing::None, Framing::Framed, Framing::Encircled] {
            let mut f = FontDecorationFlags::empty();
            f.set_framing(v);
            all.push(f);
        }
        for v in [Overline::Off, Overline::On] {
            let mut f = FontDecorationFlags::empty();
            f.set_overline(v);
            all.push(f);
        }
        for v in [
            IdeogramUnderline::None,
            IdeogramUnderline::Single,
            IdeogramUnderline::Double,
        ] {
            let mut f = FontDecorationFlags::empty();
            f.set_ideogram_underline(v);
            all.push(f);
        }
        for v in [
            IdeogramOverline::None,
            IdeogramOverline::Single,
            IdeogramOverline::Double,
        ] {
            let mut f = FontDecorationFlags::empty();
            f.set_ideogram_overline(v);
            all.push(f);
        }
        for v in [IdeogramStress::Off, IdeogramStress::Marked] {
            let mut f = FontDecorationFlags::empty();
            f.set_ideogram_stress(v);
            all.push(f);
        }
        for v in [Superscript::Off, Superscript::On] {
            let mut f = FontDecorationFlags::empty();
            f.set_superscript(v);
            all.push(f);
        }
        for v in [Subscript::Off, Subscript::On] {
            let mut f = FontDecorationFlags::empty();
            f.set_subscript(v);
            all.push(f);
        }
        all
    }

    /// The full product of every value of every new field (432 sets).
    fn every_new_field_combination() -> Vec<FontDecorationFlags> {
        let mut all = Vec::new();
        for framing in [Framing::None, Framing::Framed, Framing::Encircled] {
            for overline in [Overline::Off, Overline::On] {
                for iu in [
                    IdeogramUnderline::None,
                    IdeogramUnderline::Single,
                    IdeogramUnderline::Double,
                ] {
                    for io in [
                        IdeogramOverline::None,
                        IdeogramOverline::Single,
                        IdeogramOverline::Double,
                    ] {
                        for stress in [IdeogramStress::Off, IdeogramStress::Marked] {
                            for sup in [Superscript::Off, Superscript::On] {
                                for sub in [Subscript::Off, Subscript::On] {
                                    let mut f = FontDecorationFlags::empty();
                                    f.set_framing(framing);
                                    f.set_overline(overline);
                                    f.set_ideogram_underline(iu);
                                    f.set_ideogram_overline(io);
                                    f.set_ideogram_stress(stress);
                                    f.set_superscript(sup);
                                    f.set_subscript(sub);
                                    all.push(f);
                                }
                            }
                        }
                    }
                }
            }
        }
        all
    }

    #[test]
    fn byte_round_trip_every_value_of_every_new_field_alone() {
        let all = single_field_decorations();
        let mut row = Row::new(all.len());
        for (i, flags) in all.iter().enumerate() {
            row.insert_text(i, &[TChar::Ascii(b'f')], &tag_with_decorations(*flags));
        }
        assert_byte_round_trip_exact(&row);
        for flags in all {
            let mut bytes = Vec::new();
            encode_format_tag(
                &tag_with_decorations(flags),
                &mut LinkTable::default(),
                &mut bytes,
            );
            let mut pos = 0;
            let decoded = decode_format_tag(&bytes, &mut pos, &[]).expect("a tag decodes");
            assert_eq!(decoded.attributes.decorations(), flags);
        }
    }

    #[test]
    fn byte_round_trip_every_combination_of_new_fields_with_existing_ones() {
        let combos = every_new_field_combination();
        assert_eq!(combos.len(), 432);
        let mut plain = Row::new(combos.len());
        let mut loaded = Row::new(combos.len());
        for (i, flags) in combos.iter().enumerate() {
            plain.insert_text(i, &[TChar::Ascii(b'c')], &tag_with_decorations(*flags));

            let mut with_existing = *flags;
            with_existing.insert(FontDecorations::Italic);
            with_existing.insert(FontDecorations::Faint);
            with_existing.insert(FontDecorations::Strikethrough);
            with_existing.set_underline_style(UnderlineStyle::Dashed);
            let tag = FormatTag {
                attributes: TextAttributes::new(FontWeight::Bold, with_existing, BlinkState::Fast),
                ..FormatTag::default()
            };
            loaded.insert_text(i, &[TChar::Ascii(b'c')], &tag);
        }
        assert_byte_round_trip_exact(&plain);
        assert_byte_round_trip_exact(&loaded);
    }

    #[test]
    fn decoration_word_layout_is_explicit_and_decoding_is_total() {
        let mut flags = FontDecorationFlags::empty();
        flags.insert(FontDecorations::Italic);
        flags.set_underline_style(UnderlineStyle::Curly);
        let word = encode_font_decorations(flags);
        assert_eq!(word.to_le_bytes()[1], 0, "no new field set: high byte zero");
        assert_eq!(decode_font_decorations(word), flags);

        // Each new field sits at its documented compact position.
        let single = |edit: fn(&mut FontDecorationFlags)| {
            let mut f = FontDecorationFlags::empty();
            edit(&mut f);
            encode_font_decorations(f)
        };
        assert_eq!(single(|f| f.set_overline(Overline::On)), 0x0040);
        assert_eq!(
            single(|f| f.set_ideogram_stress(IdeogramStress::Marked)),
            0x0080
        );
        assert_eq!(single(|f| f.set_framing(Framing::Framed)), 0x0100);
        assert_eq!(single(|f| f.set_framing(Framing::Encircled)), 0x0200);
        assert_eq!(
            single(|f| f.set_ideogram_underline(IdeogramUnderline::Single)),
            0x0400
        );
        assert_eq!(
            single(|f| f.set_ideogram_underline(IdeogramUnderline::Double)),
            0x0800
        );
        assert_eq!(
            single(|f| f.set_ideogram_overline(IdeogramOverline::Single)),
            0x1000
        );
        assert_eq!(
            single(|f| f.set_ideogram_overline(IdeogramOverline::Double)),
            0x2000
        );
        assert_eq!(single(|f| f.set_superscript(Superscript::On)), 0x4000);
        assert_eq!(single(|f| f.set_subscript(Subscript::On)), 0x8000);

        // Every 16-bit word decodes, and re-encoding the result is stable
        // (unused two-bit patterns collapse to "none").
        for raw in 0..=u16::MAX {
            let decoded = decode_font_decorations(raw);
            let again = decode_font_decorations(encode_font_decorations(decoded));
            assert_eq!(again, decoded, "word {raw:#06x}");
        }

        let mut bytes = Vec::new();
        encode_format_tag(
            &tag_with_decorations(flags),
            &mut LinkTable::default(),
            &mut bytes,
        );
        let mut pos = 0;
        let decoded = decode_format_tag(&bytes, &mut pos, &[]).expect("a tag decodes");
        assert_eq!(pos, bytes.len(), "the whole encoding is consumed");
        assert_eq!(decoded.attributes.decorations(), flags);
    }

    #[test]
    fn byte_round_trip_reverse_video() {
        let mut row = Row::new(5);
        let mut tag = FormatTag::default();
        tag.colors.set_reverse_video(ReverseVideo::On);
        row.insert_text(0, &[TChar::Ascii(b'r')], &tag);
        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_every_blink_state() {
        let states = [BlinkState::None, BlinkState::Slow, BlinkState::Fast];
        let mut row = Row::new(states.len());
        for (i, state) in states.iter().enumerate() {
            let mut tag = FormatTag::default();
            tag.attributes.set_blink(*state);
            row.insert_text(i, &[TChar::Ascii(b'b')], &tag);
        }
        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn concealment_shares_the_blink_byte_and_leaves_visible_text_unchanged() {
        assert_eq!(
            encode_blink_and_concealment(BlinkState::None, Concealment::Visible),
            0
        );
        assert_eq!(
            encode_blink_and_concealment(BlinkState::Fast, Concealment::Visible),
            2
        );
        assert_eq!(
            encode_blink_and_concealment(BlinkState::Slow, Concealment::Concealed),
            0b101
        );
        for blink in [BlinkState::None, BlinkState::Slow, BlinkState::Fast] {
            for concealment in [Concealment::Visible, Concealment::Concealed] {
                let byte = encode_blink_and_concealment(blink, concealment);
                assert_eq!(
                    decode_blink_and_concealment(byte),
                    Some((blink, concealment))
                );
            }
        }
        // Blink value 3 and any bit above the concealment bit are malformed.
        assert_eq!(decode_blink_and_concealment(3), None);
        assert_eq!(decode_blink_and_concealment(0b1000), None);
    }

    #[test]
    fn byte_round_trip_concealed_text() {
        let mut row = Row::new(2);
        let mut tag = FormatTag::default();
        tag.attributes.set_concealment(Concealment::Concealed);
        row.insert_text(0, &[TChar::Ascii(b'c')], &tag);
        row.insert_text(1, &[TChar::Ascii(b'v')], &FormatTag::default());
        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_wide_char_head_and_continuation() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        row.insert_text(0, &[TChar::from('中')], &tag);
        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_orphan_continuation_cell() {
        let mut row = Row::new(5);
        row.cells_mut_push(Cell::new(
            TChar::Ascii(b'a'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        ));
        row.cells_mut_push(Cell::wide_continuation());
        row.cells_mut_push(Cell::new(
            TChar::Ascii(b'b'),
            FormatTag::default(),
            CellWidth::Single,
            WidthSource::Natural,
        ));
        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_utf8_multibyte_chars() {
        let mut row = Row::new(10);
        let tag = FormatTag::default();
        // Multi-byte non-wide UTF-8 char (accented Latin, 2 bytes).
        row.insert_text(0, &[TChar::from('é')], &tag);
        // 3-byte UTF-8, single-width.
        row.insert_text(1, &[TChar::from('★')], &tag);
        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_blank_sparse_row() {
        let row = Row::new(80);
        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_url_tag() {
        let mut row = Row::new(10);
        let default_tag = FormatTag::default();
        let url_no_id = Arc::new(Url::new(None, "https://example.com".to_string()));
        let url_with_id_tag = FormatTag {
            url: Some(Arc::new(Url::new(
                Some("link1".to_string()),
                "https://example.org".to_string(),
            ))),
            ..FormatTag::default()
        };
        let url_no_id_tag = FormatTag {
            url: Some(Arc::clone(&url_no_id)),
            ..FormatTag::default()
        };

        row.insert_text(0, &[TChar::Ascii(b'a')], &default_tag);
        row.insert_text(
            1,
            &[TChar::Ascii(b'b'), TChar::Ascii(b'c')],
            &url_with_id_tag,
        );
        row.insert_text(3, &[TChar::Ascii(b'd')], &url_no_id_tag);

        assert_byte_round_trip_exact(&row);
    }

    #[test]
    fn byte_round_trip_every_row_origin_join_line_width() {
        let origins = [
            RowOrigin::HardBreak,
            RowOrigin::SoftWrap,
            RowOrigin::ScrollFill,
        ];
        let joins = [RowJoin::NewLogicalLine, RowJoin::ContinueLogicalLine];
        let line_widths = [
            LineWidth::Normal,
            LineWidth::DoubleWidth,
            LineWidth::DoubleHeightTop,
            LineWidth::DoubleHeightBottom,
        ];

        for &origin in &origins {
            for &join in &joins {
                for &line_width in &line_widths {
                    let tag = FormatTag::default();
                    let cells = vec![Cell::new(
                        TChar::Ascii(b'x'),
                        tag,
                        CellWidth::Single,
                        WidthSource::Natural,
                    )];
                    let mut row = Row::from_cells(10, origin, join, cells);
                    row.line_width = line_width;
                    assert_byte_round_trip_exact(&row);
                }
            }
        }
    }

    #[test]
    fn from_bytes_truncated_input_never_panics() {
        let row = ascii_row(10, "hello", &FormatTag::default());
        let compact = CompactRow::from_row(&row);
        let bytes = compact.to_bytes(&mut LinkTable::default());

        // Truncate at every possible prefix length: decoding must either
        // fail gracefully (`None`) or, if a shorter prefix happens to
        // still parse, never panic or index out of bounds.
        for len in 0..bytes.len() {
            let _ = CompactRow::from_bytes(&bytes[..len], &[]);
        }
    }

    #[test]
    fn from_bytes_empty_input_returns_none() {
        assert!(CompactRow::from_bytes(&[], &[]).is_none());
    }

    #[test]
    fn from_bytes_garbage_input_returns_none_not_panic() {
        // A huge (bogus) declared char count in the first 4 little-endian
        // bytes must not panic or attempt an absurd allocation.
        let garbage = vec![0xFF, 0xFF, 0xFF, 0xFF, 0xAB, 0xCD, 0xEF, 0x01];
        assert!(CompactRow::from_bytes(&garbage, &[]).is_none());
    }

    #[test]
    fn write_bytes_appends_exactly_what_to_bytes_returns() {
        let tag = FormatTag::default();
        let mut table = ClusterTable::new();
        let mut row = Row::new(40);
        row.insert_text(
            0,
            &[
                TChar::Ascii(b'x'),
                TChar::from_cluster(&cluster_of_len(20), &mut table),
                TChar::from('あ'),
                TChar::Space,
            ],
            &tag,
        );
        let compact = CompactRow::from_row(&row);

        let mut out = vec![0xAA, 0xBB];
        compact.write_bytes(&mut LinkTable::default(), &mut out);
        assert_eq!(&out[..2], &[0xAA, 0xBB], "existing bytes are kept");
        assert_eq!(
            &out[2..],
            compact.to_bytes(&mut LinkTable::default()).as_slice()
        );
        assert!(
            compact.encoded_len_hint() >= compact.to_bytes(&mut LinkTable::default()).len(),
            "the reservation hint covers a typical row"
        );
    }

    #[test]
    fn rows_name_links_by_number_and_an_unknown_number_is_malformed() {
        let row_with = |link: &Arc<Url>| {
            let tag = FormatTag {
                url: Some(Arc::clone(link)),
                ..FormatTag::default()
            };
            let mut row = Row::new(4);
            row.insert_text(0, &[TChar::Ascii(b'a')], &tag);
            CompactRow::from_row(&row)
        };
        let a = Arc::new(Url::new(Some("id".to_string()), "https://a".to_string()));
        let b = Arc::new(Url::new(None, "https://b".to_string()));
        let rows = [&a, &b, &b, &a, &b, &b].map(row_with);

        let mut bytes = Vec::new();
        let mut table = LinkTable::default();
        for row in &rows {
            row.write_bytes(&mut table, &mut bytes);
        }
        assert_eq!(table.links(), [Arc::clone(&a), Arc::clone(&b)]);

        let mut pos = 0;
        for row in &rows {
            let decoded = CompactRow::read_bytes(&bytes, &mut pos, table.links());
            let decoded = decoded.expect("the row decodes");
            assert_eq!(decoded.to_row().cells(), row.to_row().cells());
            let link = |row: &CompactRow| row.tag_runs[0].0.url.clone().unwrap();
            assert!(Arc::ptr_eq(&link(&decoded), &link(row)), "the same link");
        }
        assert_eq!(pos, bytes.len());

        // The second row names the second link; without it there is none.
        let second = rows[1].to_bytes(&mut table);
        assert!(CompactRow::from_bytes(&second, table.links()).is_some());
        assert!(CompactRow::from_bytes(&second, &table.links()[..1]).is_none());
    }

    #[test]
    fn byte_round_trip_clusters_of_every_size() {
        let tag = FormatTag::default();
        let mut table = ClusterTable::new();
        for len in [15usize, 17, 64, 256] {
            let text = cluster_of_len(len);
            let cluster = TChar::from_cluster(&text, &mut table);
            assert!(matches!(cluster, TChar::Cluster(_)), "len {len}");
            let mut row = Row::new(20);
            row.insert_text(
                0,
                &[TChar::Ascii(b'x'), cluster, TChar::from('é'), TChar::Space],
                &tag,
            );
            assert_byte_round_trip_exact(&row);
            assert_round_trip_exact(&row);

            // The decoded row resolves to the same text through the table.
            let (decoded, _) = CompactRow::from_bytes(
                &CompactRow::from_row(&row).to_bytes(&mut LinkTable::default()),
                &[],
            )
            .unwrap();
            let decoded = decoded.to_row();
            assert_eq!(
                decoded.cells()[1].tchar().as_bytes_with(&table),
                text.as_bytes(),
                "len {len}"
            );
        }
    }

    #[test]
    fn cluster_cells_survive_compaction_with_variant_intact() {
        let tag = FormatTag::default();
        let mut table = ClusterTable::new();
        let text = cluster_of_len(40);
        let mut row = Row::new(10);
        row.insert_text(0, &[TChar::from_cluster(&text, &mut table)], &tag);
        let rebuilt = CompactRow::from_row(&row).to_row();
        assert!(matches!(rebuilt.cells()[0].tchar(), TChar::Cluster(_)));
        assert_eq!(
            rebuilt.cells()[0].tchar().as_bytes_with(&table),
            text.as_bytes()
        );
    }

    #[test]
    fn decode_tchar_cluster_round_trips_the_id() {
        let mut table = ClusterTable::new();
        // 14 bytes is the longest `Utf8`; 15 is the shortest `Cluster`.
        for (len, expect_cluster) in [(14usize, false), (15, true)] {
            let value = TChar::from_cluster(&cluster_of_len(len), &mut table);
            assert_eq!(matches!(value, TChar::Cluster(_)), expect_cluster);
            let mut out = Vec::new();
            encode_tchar(&value, &mut out);
            let mut pos = 0;
            assert_eq!(decode_tchar(&out, &mut pos), Some(value));
            assert_eq!(pos, out.len());
        }
    }

    #[test]
    fn cluster_encodes_as_tag_and_little_endian_id() {
        let mut table = ClusterTable::new();
        let value = TChar::from_cluster(&cluster_of_len(20), &mut table);
        let TChar::Cluster(id) = value else {
            panic!("a 20-byte cluster must be a Cluster");
        };
        let mut out = Vec::new();
        encode_tchar(&value, &mut out);
        let mut expected = vec![TCHAR_TAG_CLUSTER];
        expected.extend_from_slice(&id.raw().to_le_bytes());
        assert_eq!(out, expected);
    }

    #[test]
    fn decode_tchar_cluster_accepts_any_id_and_unknown_ids_resolve_to_replacement() {
        for raw in [0u32, 1, 123_456, u32::MAX] {
            let mut bytes = vec![TCHAR_TAG_CLUSTER];
            bytes.extend_from_slice(&raw.to_le_bytes());
            let mut pos = 0;
            let value = decode_tchar(&bytes, &mut pos).expect("any u32 id decodes");
            assert_eq!(value, TChar::Cluster(ClusterId::from_raw(raw)));
            assert_eq!(pos, bytes.len());
            // The table is empty, so every id is out of range.
            assert_eq!(
                value.as_bytes_with(&ClusterTable::new()),
                "\u{FFFD}".as_bytes(),
                "id {raw}"
            );
        }
    }

    #[test]
    fn decode_tchar_cluster_rejects_truncated_id() {
        for cut in 1..5 {
            let mut full = vec![TCHAR_TAG_CLUSTER];
            full.extend_from_slice(&7u32.to_le_bytes());
            let mut pos = 0;
            assert!(
                decode_tchar(&full[..cut], &mut pos).is_none(),
                "prefix of {cut} bytes must not decode"
            );
        }
    }

    #[test]
    fn out_of_range_cluster_id_survives_a_row_byte_round_trip() {
        let tag = FormatTag::default();
        let mut row = Row::new(5);
        row.insert_text(0, &[TChar::Cluster(ClusterId::from_raw(999))], &tag);
        let (decoded, _) = CompactRow::from_bytes(
            &CompactRow::from_row(&row).to_bytes(&mut LinkTable::default()),
            &[],
        )
        .unwrap();
        let decoded = decoded.to_row();
        assert_eq!(
            decoded.cells()[0]
                .tchar()
                .as_bytes_with(&ClusterTable::new()),
            "\u{FFFD}".as_bytes()
        );
    }

    #[test]
    fn decode_tchar_utf8_rejects_length_above_inline_capacity() {
        let mut bytes = vec![TCHAR_TAG_UTF8, 15];
        bytes.extend_from_slice(&[b'a'; 15]);
        let mut pos = 0;
        assert!(decode_tchar(&bytes, &mut pos).is_none());
    }

    #[test]
    fn decode_tchar_utf8_rejects_zero_length() {
        let bytes = vec![TCHAR_TAG_UTF8, 0];
        let mut pos = 0;
        assert!(decode_tchar(&bytes, &mut pos).is_none());
    }

    #[test]
    fn from_bytes_invalid_tchar_tag_returns_none() {
        // char_count = 1, then an invalid TChar tag byte (99).
        let bytes: Vec<u8> = vec![1, 0, 0, 0, 99];
        assert!(CompactRow::from_bytes(&bytes, &[]).is_none());
    }

    #[test]
    fn from_bytes_invalid_color_tag_returns_none() {
        // char_count = 1, one Ascii 'x', tag_run_count = 1, then an
        // invalid `TerminalColor` tag byte (255) for `colors.color`.
        let mut bytes: Vec<u8> = Vec::new();
        bytes.extend_from_slice(&1u32.to_le_bytes()); // char_count
        bytes.push(0); // TCHAR_TAG_ASCII
        bytes.push(b'x');
        bytes.extend_from_slice(&1u32.to_le_bytes()); // tag_run_count
        bytes.push(255); // invalid color tag
        assert!(CompactRow::from_bytes(&bytes, &[]).is_none());
    }

    // -----------------------------------------------------------------------
    // Cell role / width source encoding
    // -----------------------------------------------------------------------

    const ALL_ROLES: [CellRole; 3] = [
        CellRole::Narrow,
        CellRole::WideHead,
        CellRole::WideContinuation,
    ];
    const ALL_SOURCES: [WidthSource; 2] = [WidthSource::Natural, WidthSource::Explicit];

    /// A one-cell row whose cell carries `role` and `source` exactly.
    fn one_cell_row(role: CellRole, source: WidthSource) -> Row {
        Row::from_cells(
            4,
            RowOrigin::HardBreak,
            RowJoin::NewLogicalLine,
            vec![Cell::from_parts(
                TChar::Ascii(b'x'),
                FormatTag::default(),
                role,
                source,
            )],
        )
    }

    /// Index of the class byte in the serialisation of a one-cell row: it is
    /// followed by a 4-byte run length, an 8-byte width and three single-byte
    /// row fields.
    fn class_byte_index(bytes: &[u8]) -> usize {
        bytes.len() - (1 + 4 + 8 + 3)
    }

    #[test]
    fn every_role_and_width_source_round_trips_through_the_row_and_the_bytes() {
        for role in ALL_ROLES {
            for source in ALL_SOURCES {
                let row = one_cell_row(role, source);
                assert_round_trip_exact(&row);

                let compact = CompactRow::from_row(&row);
                let bytes = compact.to_bytes(&mut LinkTable::default());
                let (decoded, consumed) = CompactRow::from_bytes(&bytes, &[]).unwrap();
                assert_eq!(consumed, bytes.len());

                let rebuilt = decoded.to_row();
                let cell = &rebuilt.cells()[0];
                assert_eq!(cell.role(), role);
                assert_eq!(cell.width_source(), source);
            }
        }
    }

    #[test]
    fn cell_class_bytes_are_distinct_and_decode_to_their_source() {
        let roles = [
            CellRole::Narrow,
            CellRole::WideHead,
            CellRole::WideContinuation,
            CellRole::Multicell(MulticellGeometry::UNIT_BLOCK),
        ];
        let mut seen = Vec::new();
        for role in roles {
            for source in ALL_SOURCES {
                let byte = encode_cell_class((role, source));
                assert!(!seen.contains(&byte), "byte {byte} is used twice");
                seen.push(byte);
                assert_eq!(decode_cell_class(byte), Some((role, source)));
            }
        }
    }

    /// The ASCII-run fast path must write exactly what encoding each cell on its
    /// own writes, for runs of every length and at every position in a row.
    #[test]
    fn encoding_a_row_of_cells_equals_encoding_each_cell_alone() {
        let ascii = |b: u8| TChar::Ascii(b);
        let rows: Vec<Vec<TChar>> = vec![
            vec![],
            vec![ascii(b'a')],
            vec![TChar::Space, ascii(b'a'), ascii(b'b'), TChar::Space],
            vec![
                ascii(b'x'),
                TChar::from('あ'),
                ascii(b'y'),
                ascii(b'z'),
                TChar::NewLine,
                ascii(b'w'),
            ],
            (0..200u8).map(|i| ascii(b'a' + i % 26)).collect(),
        ];
        for cells in rows {
            let mut together = Vec::new();
            encode_tchars(&cells, &mut together);
            let mut alone = Vec::new();
            for cell in &cells {
                encode_tchar(cell, &mut alone);
            }
            assert_eq!(together, alone, "{cells:?}");
        }
    }

    /// Every `Row` holds a `CompactRow` inline, and scrolling moves `Row`s, so
    /// a field added to `CompactRow` makes every scroll dearer: the geometry
    /// list is boxed and the width is a `u32` to keep a `Row` at 128 bytes.
    #[test]
    fn a_row_stays_128_bytes() {
        assert_eq!(size_of::<Row>(), 128, "Row is {} bytes", size_of::<Row>());
        assert!(size_of::<CompactRow>() <= 88, "CompactRow grew");
    }

    /// The offset of the 8-byte width in the bytes of a row with no block: it
    /// is followed by the origin, join and line-width bytes alone.
    fn width_offset(bytes: &[u8]) -> usize {
        bytes.len() - (8 + 3)
    }

    #[test]
    fn from_bytes_rejects_a_width_past_the_widest_terminal() {
        let row = ascii_row(10, "abc", &FormatTag::default());
        let bytes = CompactRow::from_row(&row).to_bytes(&mut LinkTable::default());
        let at = width_offset(&bytes);
        let cap = u64::try_from(MAX_COMPACT_ROW_WIDTH).unwrap();
        for width in [
            cap + 1,
            u64::from(u32::MAX),
            u64::from(u32::MAX) + 1,
            u64::MAX,
        ] {
            let mut broken = bytes.clone();
            broken[at..at + 8].copy_from_slice(&width.to_le_bytes());
            assert!(
                CompactRow::from_bytes(&broken, &[]).is_none(),
                "width {width} is malformed"
            );
        }
        let mut widest = bytes;
        widest[at..at + 8].copy_from_slice(&cap.to_le_bytes());
        let (decoded, _) = CompactRow::from_bytes(&widest, &[]).unwrap();
        assert_eq!(decoded.to_row().max_width(), MAX_COMPACT_ROW_WIDTH);
    }

    #[test]
    fn ordinary_widths_round_trip_with_the_same_bytes() {
        for width in [10, 80, 200, 4096, MAX_COMPACT_ROW_WIDTH] {
            let row = ascii_row(width, "abc", &FormatTag::default());
            let bytes = CompactRow::from_row(&row).to_bytes(&mut LinkTable::default());
            let at = width_offset(&bytes);
            assert_eq!(
                bytes[at..at + 8],
                u64::try_from(width).unwrap().to_le_bytes(),
                "width {width} is written as it is"
            );
            let (decoded, used) = CompactRow::from_bytes(&bytes, &[]).unwrap();
            assert_eq!(used, bytes.len());
            assert_eq!(
                decoded.to_bytes(&mut LinkTable::default()),
                bytes,
                "width {width}"
            );
            assert_eq!(decoded.to_row().max_width(), width);
        }
    }

    #[test]
    fn the_widest_compactable_row_is_the_widest_pty_size() {
        assert_eq!(MAX_COMPACT_ROW_WIDTH, usize::from(u16::MAX));
    }

    #[test]
    fn a_row_wider_than_the_widest_terminal_stays_live() {
        let mut row = Row::new(MAX_COMPACT_ROW_WIDTH + 1);
        assert!(!row.compact());
        assert!(!row.is_compact());
        assert_eq!(row.max_width(), MAX_COMPACT_ROW_WIDTH + 1);

        let mut widest = Row::new(MAX_COMPACT_ROW_WIDTH);
        assert!(widest.compact());
    }

    #[test]
    fn multicell_is_class_role_value_three() {
        assert_eq!(
            encode_cell_class((
                CellRole::Multicell(MulticellGeometry::UNIT_BLOCK),
                WidthSource::Natural
            )),
            0b011
        );
        assert_eq!(
            encode_cell_class((
                CellRole::Multicell(MulticellGeometry::UNIT_BLOCK),
                WidthSource::Explicit
            )),
            0b111
        );
    }

    #[test]
    fn from_bytes_rejects_a_multicell_class_with_no_geometry() {
        // The class byte of an ordinary row, turned into role 3: the row now
        // claims a multicell cell and carries no geometry for it.
        let mut bytes = CompactRow::from_row(&one_cell_row(CellRole::Narrow, WidthSource::Natural))
            .to_bytes(&mut LinkTable::default());
        assert!(CompactRow::from_bytes(&bytes, &[]).is_some());

        let at = class_byte_index(&bytes);
        bytes[at] = 0b011;
        assert!(CompactRow::from_bytes(&bytes, &[]).is_none());
        bytes[at] = 0b111;
        assert!(CompactRow::from_bytes(&bytes, &[]).is_none());
    }

    #[test]
    fn from_bytes_rejects_reserved_class_bits() {
        let mut bytes = CompactRow::from_row(&one_cell_row(CellRole::Narrow, WidthSource::Natural))
            .to_bytes(&mut LinkTable::default());
        let at = class_byte_index(&bytes);
        for bit in 3..8 {
            bytes[at] = 1 << bit;
            assert!(
                CompactRow::from_bytes(&bytes, &[]).is_none(),
                "reserved bit {bit} was accepted"
            );
        }
        assert_eq!(decode_cell_class(0xFF), None);
    }

    /// The serialised form of a row with no multicell is a stored format:
    /// compressed scrollback blocks hold it, so it must not grow a field for
    /// a feature the row does not use. This is the exact byte string of a
    /// one-cell ASCII row with the default format.
    #[test]
    fn ordinary_row_serialises_to_the_same_bytes_as_before_multicells() {
        let row = one_cell_row(CellRole::Narrow, WidthSource::Natural);
        let expected: Vec<u8> = vec![
            1, 0, 0, 0, // one stored character
            0, b'x', // ASCII 'x'
            1, 0, 0, 0, // one format run
            0, 1, 2, // default colour, background, underline colour
            0, 0, 0, 0, // reverse video, weight, decorations (two bytes)
            0, // no URL
            0, // no blink
            1, 0, 0, 0, // the run covers one cell
            1, 0, 0, 0, // one class run
            0, // narrow, natural width
            1, 0, 0, 0, // the run covers one cell
            4, 0, 0, 0, 0, 0, 0, 0, // row width 4
            0, 0, 0, // hard break, new logical line, normal line width
        ];
        let row = CompactRow::from_row(&row);
        assert_eq!(row.to_bytes(&mut LinkTable::default()), expected);
    }

    // -----------------------------------------------------------------------
    // Multicell cells and their geometry
    // -----------------------------------------------------------------------

    /// The geometry of the cell at (`dx`, `dy`) of a block 2 times `width`
    /// columns wide and 2 rows tall, with a fraction and alignments so that
    /// every packed field is exercised.
    fn block_geometry(width: u8, dx: u8, dy: u8) -> MulticellGeometry {
        use freminal_common::buffer_states::text_sizing::{
            FractionalScale, HorizontalAlign, TextScale, VerticalAlign,
        };
        MulticellGeometry::new(
            TextScale::new(2).unwrap(),
            width,
            FractionalScale::new(3, 7),
            VerticalAlign::Bottom,
            HorizontalAlign::Centre,
            dx,
            dy,
        )
        .unwrap()
    }

    fn multicell_cell(text: TChar, geometry: MulticellGeometry, tag: &FormatTag) -> Cell {
        Cell::new_multicell(text, tag.clone(), geometry, WidthSource::Explicit)
    }

    /// A row of ordinary text, then the top row of one 4 by 2 block (the text
    /// at its left edge, a filler in the other three cells), then a wide
    /// character and a last narrow cell.
    fn row_with_a_block(text: TChar) -> Row {
        let plain = FormatTag::default();
        let mut red = FormatTag::default();
        red.colors.set_color(TerminalColor::Red);
        let cells = vec![
            Cell::new(
                TChar::Ascii(b'a'),
                plain.clone(),
                CellWidth::Single,
                WidthSource::Natural,
            ),
            multicell_cell(text, block_geometry(2, 0, 0), &red),
            multicell_cell(TChar::Space, block_geometry(2, 1, 0), &red),
            multicell_cell(TChar::Space, block_geometry(2, 2, 0), &red),
            multicell_cell(TChar::Space, block_geometry(2, 3, 0), &red),
            Cell::new(
                TChar::from('中'),
                plain.clone(),
                CellWidth::Double,
                WidthSource::Natural,
            ),
            Cell::wide_continuation(),
            Cell::new(
                TChar::Ascii(b'z'),
                plain,
                CellWidth::Single,
                WidthSource::Natural,
            ),
        ];
        Row::from_cells(20, RowOrigin::HardBreak, RowJoin::NewLogicalLine, cells)
    }

    #[test]
    fn row_with_a_block_round_trips_in_memory_and_through_the_bytes() {
        let row = row_with_a_block(TChar::Ascii(b'W'));
        assert_round_trip_exact(&row);
        assert_byte_round_trip_exact(&row);
        assert_cells_agree(&row, &CompactRow::from_row(&row));

        let rebuilt = CompactRow::from_row(&row).to_row();
        assert_eq!(
            rebuilt.cells()[1].multicell(),
            Some(block_geometry(2, 0, 0))
        );
        assert_eq!(
            rebuilt.cells()[4].multicell(),
            Some(block_geometry(2, 3, 0))
        );
        assert_eq!(rebuilt.cells()[5].multicell(), None);
        assert_eq!(rebuilt.cells()[1].width_source(), WidthSource::Explicit);
    }

    #[test]
    fn geometry_of_every_block_cell_is_kept_in_cell_order() {
        let row = row_with_a_block(TChar::Ascii(b'W'));
        let compact = CompactRow::from_row(&row);
        let expected: Vec<MulticellGeometry> = (0..4).map(|dx| block_geometry(2, dx, 0)).collect();
        assert_eq!(compact.geometries(), expected.as_slice());
    }

    #[test]
    fn block_cells_with_different_offsets_share_one_class_run() {
        let row = row_with_a_block(TChar::Ascii(b'W'));
        let compact = CompactRow::from_row(&row);
        // narrow, four multicell, wide head, continuation, narrow: the four
        // block cells have four geometries but one class.
        let multicell_runs: Vec<u32> = compact
            .class_runs
            .iter()
            .filter(|(class, _)| class & CLASS_ROLE_MASK == CLASS_ROLE_MULTICELL)
            .map(|(_, len)| *len)
            .collect();
        assert_eq!(multicell_runs, [4]);
    }

    #[test]
    fn row_with_two_blocks_keeps_each_geometry_with_its_own_cells() {
        let plain = FormatTag::default();
        let cells = vec![
            multicell_cell(TChar::Ascii(b'A'), block_geometry(1, 0, 0), &plain),
            multicell_cell(TChar::Space, block_geometry(1, 1, 0), &plain),
            Cell::blank_with_tag(plain.clone()),
            multicell_cell(TChar::Ascii(b'B'), block_geometry(3, 0, 1), &plain),
            multicell_cell(TChar::Space, block_geometry(3, 5, 1), &plain),
        ];
        let row = Row::from_cells(10, RowOrigin::SoftWrap, RowJoin::ContinueLogicalLine, cells);
        assert_round_trip_exact(&row);
        assert_byte_round_trip_exact(&row);
        let rebuilt = CompactRow::from_row(&row).to_row();
        assert_eq!(
            rebuilt.cells()[3].multicell(),
            Some(block_geometry(3, 0, 1))
        );
        assert_eq!(
            rebuilt.cells()[4].multicell(),
            Some(block_geometry(3, 5, 1))
        );
    }

    #[test]
    fn block_text_held_in_the_cluster_table_survives_the_byte_round_trip() {
        use freminal_common::buffer_states::cluster_table::MAX_MULTICELL_TEXT_BYTES;
        let mut table = ClusterTable::new();
        let text = "q".repeat(MAX_MULTICELL_TEXT_BYTES);
        let tchar = TChar::from_multicell_text(&text, &mut table).unwrap();
        assert!(matches!(tchar, TChar::Cluster(_)));

        let row = row_with_a_block(tchar);
        assert_byte_round_trip_exact(&row);
        let (decoded, _) = CompactRow::from_bytes(
            &CompactRow::from_row(&row).to_bytes(&mut LinkTable::default()),
            &[],
        )
        .unwrap();
        let decoded = decoded.to_row();
        assert_eq!(
            decoded.cells()[1].tchar().as_bytes_with(&table),
            text.as_bytes()
        );
    }

    #[test]
    fn a_row_without_a_block_holds_no_geometry() {
        let compact = CompactRow::from_row(&ascii_row(20, "hello", &FormatTag::default()));
        assert!(compact.multicell.is_none(), "no allocation for it");
    }

    #[test]
    fn a_decoded_row_with_blocks_re_encodes_to_the_same_bytes() {
        let bytes = CompactRow::from_row(&row_with_a_block(TChar::Ascii(b'W')))
            .to_bytes(&mut LinkTable::default());
        let (decoded, consumed) = CompactRow::from_bytes(&bytes, &[]).unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(decoded.to_bytes(&mut LinkTable::default()), bytes);
    }

    #[test]
    fn heap_bytes_counts_the_geometry_list() {
        // Built the same way twice, so every other vector has the same
        // capacity in both.
        let row = row_with_a_block(TChar::Ascii(b'W'));
        let with_block = CompactRow::from_row(&row);
        let mut without = CompactRow::from_row(&row);
        without.multicell = None;
        assert_eq!(
            with_block.heap_bytes() - without.heap_bytes(),
            size_of::<GeometryTable>() + size_of_val(with_block.geometries())
        );
    }

    /// The serialisation of the one-cell row used by the decode-rejection
    /// tests below, with the position of its geometry word.
    fn one_block_cell_bytes() -> Vec<u8> {
        let row = Row::from_cells(
            4,
            RowOrigin::HardBreak,
            RowJoin::NewLogicalLine,
            vec![multicell_cell(
                TChar::Ascii(b'x'),
                block_geometry(1, 1, 1),
                &FormatTag::default(),
            )],
        );
        CompactRow::from_row(&row).to_bytes(&mut LinkTable::default())
    }

    #[test]
    fn from_bytes_rejects_a_missing_or_short_geometry() {
        let bytes = one_block_cell_bytes();
        assert!(CompactRow::from_bytes(&bytes, &[]).is_some());
        for cut in 1..=4 {
            assert!(
                CompactRow::from_bytes(&bytes[..bytes.len() - cut], &[]).is_none(),
                "{cut} bytes of the geometry word missing"
            );
        }
    }

    #[test]
    fn from_bytes_rejects_an_invalid_geometry_word() {
        let bytes = one_block_cell_bytes();
        let at = bytes.len() - 4;
        // Scale byte 0 and 8, and a width of 0 (bits 8 to 10).
        for bad in [0u8, 8] {
            let mut broken = bytes.clone();
            broken[at] = bad;
            assert!(
                CompactRow::from_bytes(&broken, &[]).is_none(),
                "scale {bad}"
            );
        }
        let mut broken = bytes.clone();
        broken[at + 1] &= !0b111;
        assert!(CompactRow::from_bytes(&broken, &[]).is_none(), "width 0");
        // The block is 2 columns by 2 rows. Setting the high bits of the
        // column offset (the last byte holds its upper five bits) and then of
        // the row offset (the top three bits of the same byte) puts the cell
        // outside it.
        let mut broken = bytes.clone();
        broken[at + 3] |= 0b0001_1111;
        assert!(
            CompactRow::from_bytes(&broken, &[]).is_none(),
            "column outside"
        );
        let mut broken = bytes;
        broken[at + 3] |= 0b1110_0000;
        assert!(
            CompactRow::from_bytes(&broken, &[]).is_none(),
            "row outside"
        );
    }

    #[test]
    fn from_bytes_cuts_an_oversized_class_run_at_the_cell_count() {
        let mut bytes = one_block_cell_bytes();
        // 1 class byte, a 4-byte run length, 8-byte width, 3 row bytes and the
        // 4-byte geometry word follow the class byte.
        let class_at = bytes.len() - (1 + 4 + 8 + 3 + 4);
        assert_eq!(
            bytes[class_at] & 0b11,
            0b11,
            "found the multicell class byte"
        );
        bytes[class_at + 1..class_at + 5].copy_from_slice(&u32::MAX.to_le_bytes());

        // The run claims four billion multicell cells; the row has one cell,
        // so one geometry word is expected, which is what is there.
        let (decoded, consumed) = CompactRow::from_bytes(&bytes, &[]).unwrap();
        assert_eq!(consumed, bytes.len());
        assert_eq!(decoded.stored_cell_count(), 1);
        assert_eq!(decoded.geometries().len(), 1);

        // And with the word removed it fails without reading beyond the input.
        assert!(CompactRow::from_bytes(&bytes[..bytes.len() - 4], &[]).is_none());
    }

    #[test]
    fn from_bytes_leaves_the_bytes_after_the_geometry_unread() {
        let mut bytes = one_block_cell_bytes();
        let own_len = bytes.len();
        bytes.extend_from_slice(&[0xAB; 9]);
        let (_, consumed) = CompactRow::from_bytes(&bytes, &[]).unwrap();
        assert_eq!(
            consumed, own_len,
            "a following row's bytes are not consumed"
        );
    }

    // -----------------------------------------------------------------------
    // The in-place cell reader agrees with the decompaction
    // -----------------------------------------------------------------------

    /// Assert that `compact.cells()` yields, cell for cell, what the
    /// decompacted row holds, and that reading it builds no decompaction.
    fn assert_cells_agree(row: &Row, compact: &CompactRow) {
        let rebuilt = compact.to_row();
        let expected = rebuilt.cells();
        let seen: Vec<CompactCell<'_>> = compact.cells().collect();
        assert_eq!(seen.len(), expected.len(), "one entry per stored cell");
        assert_eq!(seen.len(), row.cells().len());
        for (col, (view, cell)) in seen.iter().zip(expected).enumerate() {
            assert_eq!(view.col, col);
            assert_eq!(view.text, cell.tchar(), "text at {col}");
            assert_eq!(view.tag, cell.tag(), "format at {col}");
            assert_eq!(view.role, cell.role(), "role at {col}");
            assert_eq!(view.width_source, cell.width_source(), "source at {col}");
            assert_eq!(view.columns(), cell.columns(), "columns at {col}");
            assert_eq!(view.is_continuation(), cell.is_continuation());
            assert_eq!(view.foreground(), &cell.tag().colors.color);
            assert_eq!(view.underline(), &cell.tag().colors.underline_color);
        }
    }

    /// A small deterministic generator, so the varied rows are the same on
    /// every run.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self, below: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            usize::try_from(self.0 >> 33).unwrap() % below
        }
    }

    #[test]
    fn cells_agree_with_the_decompaction_on_varied_rows() {
        let mut table = ClusterTable::new();
        let texts = [
            TChar::Ascii(b'a'),
            TChar::Space,
            TChar::from('é'),
            TChar::from('中'),
            TChar::from_cluster(&cluster_of_len(40), &mut table),
            TChar::from_cluster("\u{10EEEE}\u{0305}", &mut table),
        ];
        let mut tags = vec![FormatTag::default()];
        for (fg, underline) in [
            (TerminalColor::Red, TerminalColor::DefaultUnderlineColor),
            (
                TerminalColor::PaletteIndex(42),
                TerminalColor::PaletteIndex(7),
            ),
            (
                TerminalColor::Custom(1, 2, 3),
                TerminalColor::Custom(4, 5, 6),
            ),
        ] {
            let mut tag = FormatTag::default();
            tag.colors.color = fg;
            tag.colors.underline_color = underline;
            tags.push(tag);
        }
        let roles = ALL_ROLES;
        let sources = ALL_SOURCES;

        let mut rng = Lcg(0x5EED);
        for _ in 0..300 {
            let len = rng.next(24);
            let cells: Vec<Cell> = (0..len)
                .map(|_| {
                    Cell::from_parts(
                        texts[rng.next(texts.len())],
                        tags[rng.next(tags.len())].clone(),
                        roles[rng.next(roles.len())],
                        sources[rng.next(sources.len())],
                    )
                })
                .collect();
            let row = Row::from_cells(24, RowOrigin::HardBreak, RowJoin::NewLogicalLine, cells);
            assert_cells_agree(&row, &CompactRow::from_row(&row));
        }
    }

    #[test]
    fn text_runs_agree_with_the_cells_on_varied_rows() {
        let mut table = ClusterTable::new();
        let texts = [
            TChar::Ascii(b'a'),
            TChar::Space,
            TChar::from('中'),
            TChar::from_cluster(&cluster_of_len(40), &mut table),
        ];
        let mut rng = Lcg(0xFEED);
        for _ in 0..300 {
            let len = rng.next(24);
            let cells: Vec<Cell> = (0..len)
                .map(|_| {
                    Cell::from_parts(
                        texts[rng.next(texts.len())],
                        FormatTag::default(),
                        ALL_ROLES[rng.next(ALL_ROLES.len())],
                        ALL_SOURCES[rng.next(ALL_SOURCES.len())],
                    )
                })
                .collect();
            let row = Row::from_cells(24, RowOrigin::HardBreak, RowJoin::NewLogicalLine, cells);
            let compact = CompactRow::from_row(&row);
            let expected: Vec<(usize, CellRole, TChar)> = compact
                .cells()
                .map(|cell| (cell.col, cell.role, *cell.text))
                .collect();
            let mut seen: Vec<(usize, CellRole, TChar)> = Vec::new();
            for run in compact.text_runs() {
                for (i, text) in run.texts.iter().enumerate() {
                    let role = match run.roles {
                        RunRoles::Uniform(role) => role,
                        RunRoles::Blocks(geometries) => geometries
                            .get(i)
                            .map_or(CellRole::Narrow, |geometry| CellRole::Multicell(*geometry)),
                    };
                    seen.push((run.col + i, role, *text));
                }
            }
            assert_eq!(seen, expected);
        }
    }

    #[test]
    fn cells_agree_with_the_decompaction_on_wide_clustered_and_empty_rows() {
        let mut table = ClusterTable::new();
        let mut red = FormatTag::default();
        red.colors.set_color(TerminalColor::Red);
        let mut row = Row::new(20);
        row.insert_text(0, &[TChar::from('中'), TChar::Ascii(b'x')], &red);
        row.insert_text(
            3,
            &[TChar::from_cluster(&cluster_of_len(30), &mut table)],
            &FormatTag::default(),
        );
        assert!(row.cells().iter().any(Cell::is_continuation));
        assert_cells_agree(&row, &CompactRow::from_row(&row));

        let empty = Row::new(20);
        assert_cells_agree(&empty, &CompactRow::from_row(&empty));
    }

    #[test]
    fn reading_cells_in_place_leaves_a_compact_row_undecompacted() {
        let mut row = ascii_row(10, "hello", &FormatTag::default());
        assert!(row.compact());
        let before = row.storage_heap_bytes();

        let compact = row.as_compact().expect("the row is compact");
        assert_eq!(compact.cells().count(), 5);

        assert!(row.is_compact());
        assert_eq!(row.storage_heap_bytes(), before, "no decompaction memo");
    }
}
