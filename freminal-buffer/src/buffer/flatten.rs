// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Row flattening and text extraction operations for [`Buffer`].
//!
//! Converts buffer rows into flat `(Vec<TChar>, Vec<FormatTag>)` pairs
//! for the GUI renderer (`visible_as_tchars_and_tags`,
//! `scrollback_as_tchars_and_tags`, `rows_as_tchars_and_tags_cached`),
//! and provides plain-text extraction (`extract_text`, `extract_block_text`).
//!
//! ## Per-row flatten cache
//!
//! Each entry in the row cache (the cache table of `Buffer::rows`, see
//! `RowStore::cache`) is a
//! [`RowCacheEntry`] that bundles:
//!
//! - `chars`: flat per-row `TChar` sequence (wide-continuation cells skipped)
//! - `wide_heads`: the indices in `chars` of the wide cells (two columns);
//!   every other entry spans one column. Produced in the same loop, and empty
//!   (so allocation-free) for a row with no wide cell
//! - `tags`: per-row `FormatTag`s with row-relative offsets
//! - `bytes`: UTF-8 byte buffer mirroring `chars`, used for byte-based URL
//!   regex matching without per-row `String` allocation
//! - `byte_to_char`: parallel map from byte offset in `bytes` to character
//!   index in `chars`
//! - `auto_urls`: ranges (in character indices) where plain-text URLs were
//!   auto-detected, with the canonical URL string ready to be spliced into
//!   `FormatTag.url` at merge time
//!
//! All six fields are produced in a single pass over the row's cells. The
//! merge step in [`Buffer::rows_as_tchars_and_tags_cached`] rebases tag
//! offsets to global indices and splices auto-URL ranges into the merged
//! `FormatTag` vec. When an existing `FormatTag.url` is already `Some(_)`
//! (e.g. an OSC 8 hyperlink), auto-detected URLs are suppressed within that
//! range — OSC 8 always wins.

mod edge_cut;

use edge_cut::{CutWindow, cut_window};
use std::collections::HashSet;
use std::sync::Arc;

use freminal_common::buffer_states::url_detection::UrlDetection;
use freminal_common::buffer_states::{
    buffer_type::BufferType,
    cluster_table::ClusterTable,
    format_tag::FormatTag,
    multicell_span::MulticellSpan,
    row_number::RowNumber,
    tchar::TChar,
    text_sizing::{ExplicitWidth, MulticellGeometry, TextSizing},
    unicode_placeholder::{
        PLACEHOLDER_LEAD_BYTE, PlaceholderCellInput, ResolvedPlaceholder, is_placeholder,
        resolve_placeholder_row,
    },
    url::Url,
    wrap_gap::{WrappedHead, wrap_gap_joins},
};

use crate::cell::Cell;
use crate::placement_store::{
    PlaceholderRun, PlacementInstance, PlacementSize, PlacementsGeneration, ResolvedPlacement,
    RowClip,
};
use crate::row::{LineWidth, Row, RowBlocks, RowJoin};
use crate::url_detect;

use super::compression::RowReader;
use super::images::resolved_touched_rows;
use super::row_store::RowCacheSlot;
use super::selection_unit::wrapped_head_of;
use super::tags_same_format;
use crate::buffer::Buffer;

/// How the search of one row for URLs ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowUrlScan {
    /// Detection was off when the row was flattened.
    Off,
    /// The row was searched.
    Searched,
    /// The row was searched and ends in part of a scheme, which a soft wrap may
    /// have split (see [`url_detect::row_tail_could_be_wrapped_scheme`]).
    SchemeMayWrap,
    /// The row holds more than [`url_detect::MAX_ROW_SCAN_BYTES`], so it was
    /// not searched and has no `bytes`.
    TooLong,
}

/// A single auto-detected URL range within one row's flat character stream.
///
/// Offsets are character indices into the row's `chars` vec (half-open
/// `[char_start, char_end)`), not byte offsets. The `url` field holds the
/// canonical URL string (already stripped of trailing punctuation) behind
/// an `Arc` so that tag splicing at merge time is a cheap refcount bump.
#[derive(Debug, Clone)]
pub struct AutoUrlRange {
    /// Inclusive start character index into the row's `chars`.
    pub char_start: usize,
    /// Exclusive end character index into the row's `chars`.
    pub char_end: usize,
    /// The detected URL, wrapped for cheap splicing into multiple tags.
    pub url: Arc<Url>,
    /// Mirrors [`url_detect::UrlMatch::touches_buffer_end`]: `true` when the
    /// raw (pre-trim) match reached the end of the row's byte buffer, i.e.
    /// this range might be a DECAWM-wrapped URL continuing onto the next
    /// row. Used as the cheap, precise signal for whether a soft-wrapped
    /// group of rows needs the group-level URL redetection in
    /// `Buffer::refresh_row_cache_and_refine_wrapped_urls`.
    pub touches_row_end: bool,
}

/// Per-row flatten cache entry.
///
/// Produced by `Buffer::flatten_row` and consumed by
/// `Buffer::rows_as_tchars_and_tags_cached` at merge time. See the module
/// docs for field semantics.
#[derive(Debug, Clone)]
pub struct RowCacheEntry {
    /// Flat per-row character sequence (wide-continuation cells skipped).
    pub chars: Vec<TChar>,
    /// The indices in `chars` of the entries that are a wide head (two
    /// columns), ascending. Every other entry is a narrow cell (one column), so
    /// the common all-narrow row holds no allocation here, and the merge
    /// expands this into the full per-entry column spans.
    ///
    /// A boxed slice rather than a `Vec`: it never grows after the flatten
    /// that builds it, and it is two words in the entry instead of three.
    pub wide_heads: Box<[usize]>,
    /// Per-row format tags with **row-relative** offsets into `chars`.
    pub tags: Vec<FormatTag>,
    /// UTF-8 byte representation of `chars`, used for byte-based URL regex
    /// matching. Empty when URL detection was disabled at flatten time,
    /// or when the row is too long to search ([`RowUrlScan::TooLong`]).
    pub bytes: Vec<u8>,
    /// Parallel map from byte offset in `bytes` to character index in `chars`.
    /// `byte_to_char[i]` is the character index for the character that starts
    /// at byte `i` (entries for continuation bytes of a multi-byte codepoint
    /// repeat the starting character index). Empty when URL detection
    /// was disabled.
    pub byte_to_char: Vec<u32>,
    /// Auto-detected URL ranges (character indices). Empty when detection
    /// was disabled or no URLs were found.
    ///
    /// A boxed slice for the same reason as `wide_heads`; it is empty (and
    /// allocation-free) for nearly every row.
    pub auto_urls: Box<[AutoUrlRange]>,
    /// What the search of this row for URLs found out beyond `auto_urls`.
    ///
    /// Computed once here (at the same time as `auto_urls`, only when the
    /// row is actually rebuilt) rather than on every merge call, so the
    /// group-signal check in
    /// `Buffer::refresh_row_cache_and_refine_wrapped_urls` stays an O(1)
    /// cached lookup instead of re-scanning every row's byte tail on every
    /// flatten — the tail-scan itself is cheap per call, but paying it again
    /// on every already-cached (non-dirty) row on every single frame is not.
    pub url_scan: RowUrlScan,
    /// The row's DECDWL/DECDHL [`LineWidth`] as of the flatten that built
    /// this entry.
    ///
    /// Unlike every other field here this one contributes
    /// *nothing* to the merged `chars`/`tags` output — it is captured purely
    /// so the per-row content epoch comparison at the merge output can see a
    /// double-width/double-height change, which alters what the row renders
    /// as without altering a single character or tag. Without it the epoch
    /// would under-report an `ESC # 6`, and the GUI would need to keep a
    /// separate whole-pane `visible_line_widths` pointer test to catch it
    /// (a second `Arc::ptr_eq` comparison on the whole-pane line widths).
    ///
    /// `set_cursor_line_width` marks the row dirty, so this is always
    /// refreshed in the same pass that rebuilds the rest of the entry.
    pub line_width: LineWidth,
    /// What the row holds for graphics, or `None` for the nearly-all rows that
    /// hold none. See [`RowGraphics`].
    ///
    /// Behind one pointer so the per-row cost of a row without graphics is a single
    /// word: the cache holds an entry for every retained row, so its size is a
    /// hot-path cost (see the size test).
    graphics: Option<Box<RowGraphics>>,
    /// The text sizing blocks this row's cells belong to, or `None` for the
    /// nearly-all rows that hold none. See [`RowMulticell`].
    ///
    /// Behind one pointer for the same reason as `graphics`.
    multicells: Option<Box<RowMulticells>>,
}

/// One row's slice of a text sizing block, as the row's flatten sees it: the
/// part of a [`MulticellSpan`] that does not depend on which row the entry is
/// for, with the entry's own position of the slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowMulticell {
    /// The index in the entry's `chars` of the slice's one entry.
    pub char_idx: usize,
    /// The column of the slice's first cell.
    pub col: usize,
    /// The columns the block covers on this row.
    pub columns: u8,
    /// Which row of the block this is.
    pub dy: u8,
    /// The block's sizing.
    pub sizing: TextSizing,
    /// The block's text.
    pub text: TChar,
}

impl RowMulticell {
    /// The slice of the block that `geometry` describes at `col`, whose cell
    /// holds `text`, with its entry at `char_idx`.
    fn of(char_idx: usize, col: usize, geometry: MulticellGeometry, text: TChar) -> Self {
        let width = ExplicitWidth::new(geometry.width());
        Self {
            char_idx,
            col,
            // At most 49 (7 x 7), which fits; the saturation is not reachable.
            columns: u8::try_from(geometry.columns()).unwrap_or(u8::MAX),
            dy: geometry.dy(),
            sizing: TextSizing {
                scale: geometry.scale(),
                width: width.unwrap_or_default(),
                fractional: geometry.fractional(),
                vertical: geometry.vertical(),
                horizontal: geometry.horizontal(),
            },
            text,
        }
    }

    /// The span of this slice on `row`.
    #[must_use]
    pub const fn on_row(&self, row: RowNumber) -> MulticellSpan {
        MulticellSpan {
            row,
            col: self.col,
            columns: self.columns,
            dy: self.dy,
            sizing: self.sizing,
            text: self.text,
        }
    }
}

/// The text sizing parts of a [`RowCacheEntry`], present only for a row that
/// holds a block cell with `dx == 0`.
#[derive(Debug, Clone)]
struct RowMulticells {
    /// The row's slices, ascending by column. Never empty.
    slices: Box<[RowMulticell]>,
}

impl RowMulticells {
    /// The block slices of a row, or `None` when it has none.
    #[inline]
    fn of(slices: Vec<RowMulticell>) -> Option<Box<Self>> {
        (!slices.is_empty()).then(|| {
            Box::new(Self {
                slices: slices.into_boxed_slice(),
            })
        })
    }
}

/// The graphics-related parts of a [`RowCacheEntry`], present only for a row
/// that has a Unicode placeholder cell.
#[derive(Debug, Clone)]
pub struct RowGraphics {
    /// The row's Unicode placeholder cells with their omitted values
    /// inherited, as of the flatten that built this entry.
    ///
    /// Resolved from the row's own cells only (the colours, combining marks and
    /// the cell to the left), so it is a function of the row's content and
    /// changes exactly when the row is rewritten, which already refreshes the
    /// entry. Which virtual placement each cell names is *not* part of it: that
    /// depends on the placement store and is looked up when runs are built.
    ///
    /// A boxed slice for the same reason as `wide_heads`; it is never empty
    /// (a row without a placeholder has no `RowGraphics` at all).
    pub placeholders: Box<[ResolvedPlaceholder]>,
}

impl RowCacheEntry {
    /// Create an empty cache entry. Used by `Default` and for test scaffolding.
    #[must_use]
    pub fn empty() -> Self {
        Self {
            chars: Vec::new(),
            wide_heads: Box::default(),
            tags: Vec::new(),
            bytes: Vec::new(),
            byte_to_char: Vec::new(),
            auto_urls: Box::default(),
            url_scan: RowUrlScan::Off,
            line_width: LineWidth::Normal,
            graphics: None,
            multicells: None,
        }
    }

    /// The row's resolved placeholder cells (see
    /// `RowGraphics::placeholders`); empty for a row without any.
    #[must_use]
    pub fn placeholders(&self) -> &[ResolvedPlaceholder] {
        self.graphics.as_ref().map_or(&[], |g| &g.placeholders)
    }

    /// The row's slices of text sizing blocks, ascending by column; empty for
    /// a row that holds none.
    #[must_use]
    pub fn multicells(&self) -> &[RowMulticell] {
        self.multicells.as_ref().map_or(&[], |m| &m.slices)
    }
}

impl Default for RowCacheEntry {
    fn default() -> Self {
        Self::empty()
    }
}

/// One placement's contribution to the render basis of a window row: every
/// field that changes where or how the placement draws on that row.
///
/// `revision` already moves whenever the placement is inserted or updated, so
/// the rest of the fields can only differ when the placement was replaced or
/// moved; they are carried anyway so the comparison does not depend on the
/// store's revision discipline alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlacementMark {
    /// A placement of the store covering the row.
    Placement {
        instance: PlacementInstance,
        revision: PlacementsGeneration,
        origin_row: RowNumber,
        origin_col: i64,
        size: PlacementSize,
        clip: RowClip,
    },
    /// A run of Unicode placeholder cells on the row.
    ///
    /// Carries what the run draws with and nothing about where the row is: the
    /// virtual placement (its instance and size, so re-registering it with
    /// another size, removing it or creating it changes the row's marks), and
    /// the cells it covers with the tiles they show. The image id and the
    /// tiles come from the row's text, which already moves the epoch when it
    /// changes.
    Run {
        virtual_instance: PlacementInstance,
        virtual_size: (u32, u32),
        tile_row: u32,
        tile_col: u32,
        origin_col: u32,
        len: u32,
    },
}

impl PlacementMark {
    const fn of(placement: &ResolvedPlacement) -> Self {
        Self::Placement {
            instance: placement.instance,
            revision: placement.revision,
            origin_row: placement.origin_row,
            origin_col: placement.origin_col,
            size: placement.size,
            clip: placement.clip,
        }
    }

    const fn of_run(run: &PlaceholderRun) -> Self {
        Self::Run {
            virtual_instance: run.virtual_instance,
            virtual_size: run.virtual_size,
            tile_row: run.tile_row,
            tile_col: run.tile_col,
            origin_col: run.origin_col,
            len: run.len,
        }
    }
}

/// The placement marks of each row of a flatten window, one `Vec` per row.
///
/// Empty (no outer allocation at all) when no placement touches the window, so
/// a terminal without images pays nothing for carrying it; an absent row and an
/// empty one compare equal (see [`RowRenderBasis::marks`]).
type RowPlacementMarks = Vec<Vec<PlacementMark>>;

/// What a merge knows about the placements: the store generation the marks were
/// built from, and the marks themselves.
struct PlacementBasis {
    generation: PlacementsGeneration,
    marks: RowPlacementMarks,
}

impl PlacementBasis {
    /// Whether `cached` (the previous merge, if any) was built from the same
    /// placement store contents as this basis.
    fn unchanged_since(&self, cached: Option<&MergeCache>) -> bool {
        cached.is_some_and(|cached| cached.placements_generation == self.generation)
    }
}

/// The window a merge covers and the placement state it was built against.
///
/// Bundles the window fingerprint with the placement basis so the merge entry
/// points take one argument for "what this merge is for".
struct MergeWindow {
    fp: MergeWindowFp,
    placements: PlacementBasis,
}

/// The marks of every row of the window `[window_start, window_start +
/// window_rows)` that `placements` cover.
///
/// A placement marks every row of its extent ([`resolved_touched_rows`]: the rows
/// it still shows after its clip, plus the spill row below for a non-zero
/// sub-cell `y` offset), the same extent the snapshot's placement list uses.
/// Placements are visited in creation order,
/// so the marks of one row are in creation order too, which is what makes two
/// computations of the same state compare equal. The placeholder runs of the
/// window come first within a row, in the order `runs` lists them (left to
/// right): every run marks its own row, so a change to the virtual placement a
/// run names changes exactly the rows holding such runs.
fn placement_marks(
    placements: &[ResolvedPlacement],
    runs: &[PlaceholderRun],
    window_start: RowNumber,
    window_rows: usize,
) -> RowPlacementMarks {
    let mut marks: RowPlacementMarks = Vec::new();
    if window_rows == 0 {
        return marks;
    }
    for run in runs {
        if run.origin_row.is_alternate() != window_start.is_alternate() {
            continue;
        }
        let Some(position) = run.origin_row.rows_after(window_start) else {
            continue;
        };
        if position >= window_rows {
            continue;
        }
        if marks.is_empty() {
            marks.resize_with(window_rows, Vec::new);
        }
        if let Some(row_marks) = marks.get_mut(position) {
            row_marks.push(PlacementMark::of_run(run));
        }
    }
    for placement in placements {
        let Some((first, last)) = resolved_touched_rows(placement) else {
            continue;
        };
        if first.is_alternate() != window_start.is_alternate() {
            continue;
        }
        // `None`: the placement ends above the window.
        let Some(last_position) = last.rows_after(window_start) else {
            continue;
        };
        // `None` for the first row: it is above the window, so start at its top.
        let first_position = first.rows_after(window_start).unwrap_or(0);
        if first_position >= window_rows {
            continue;
        }
        if marks.is_empty() {
            marks.resize_with(window_rows, Vec::new);
        }
        let mark = PlacementMark::of(placement);
        let end = last_position.min(window_rows - 1);
        for row_marks in marks.iter_mut().take(end + 1).skip(first_position) {
            row_marks.push(mark);
        }
    }
    marks
}

impl RowGraphics {
    /// The graphics of a row with these placeholders, or `None` when it has
    /// none.
    fn of(placeholders: Box<[ResolvedPlaceholder]>) -> Option<Box<Self>> {
        (!placeholders.is_empty()).then(|| Box::new(Self { placeholders }))
    }
}

/// A Unicode placeholder cell of a row: its column, its text and its format.
type PlaceholderCell<'a> = (usize, TChar, &'a FormatTag);

/// Split the tag that holds the boundary before character `at` into two, so a
/// tag ends at `at` and the next starts there. Nothing changes when a tag
/// boundary is already there, or `at` is outside every tag. The tags ascend
/// and do not overlap, so the one to split is found by binary search.
fn split_tag_at(tags: &mut Vec<FormatTag>, at: usize) {
    let index = tags.partition_point(|tag| tag.end <= at);
    let Some(head) = tags.get_mut(index).filter(|tag| tag.start < at) else {
        return;
    };
    let mut tail = head.clone();
    head.end = at;
    tail.start = at;
    tags.insert(index + 1, tail);
}

/// Whether the tags of a row may be merged with a neighbour of the same
/// format when a merge lays rows end to end.
#[derive(Clone, Copy, PartialEq, Eq)]
enum TagJoin {
    /// Adjacent tags of the same format are one tag.
    Allowed,
    /// The row holds a text sizing block, or follows a row that does: a block
    /// is a run of its own, so its tag stays apart.
    Apart,
}

/// Append a row's `spliced` tags, rebased onto `global_offset`, to `tags`,
/// joining a tag to the previous one when the format and the range allow it.
///
/// An empty tag joins whatever it touches, as it holds nothing to keep apart.
fn append_row_tags(
    tags: &mut Vec<FormatTag>,
    spliced: &[FormatTag],
    global_offset: usize,
    join: TagJoin,
) {
    for row_tag in spliced {
        let rebased = FormatTag {
            start: global_offset + row_tag.start,
            end: global_offset + row_tag.end,
            colors: row_tag.colors,
            attributes: row_tag.attributes,
            url: row_tag.url.clone(),
        };

        // Merge with the previous tag when format is identical and the ranges
        // are contiguous.
        if let Some(last) = tags.last_mut() {
            if last.end == rebased.start
                && (join == TagJoin::Allowed || rebased.start == rebased.end)
                && tags_same_format(last, &rebased)
            {
                last.end = rebased.end;
            } else {
                tags.push(rebased);
            }
        } else {
            tags.push(rebased);
        }
    }
}

/// What the one entry of a block's row flattens as: the block's text on its
/// top row, where search and URL detection read it once, and a space on every
/// lower row, which keeps the text after the block at the right column without
/// repeating it.
#[inline(never)]
pub(super) fn block_entry_text(geometry: MulticellGeometry, text: TChar) -> TChar {
    if geometry.dy() == 0 {
        text
    } else {
        TChar::Space
    }
}

/// Split `tags` so that each block entry of `slices` is a tag of its own: a
/// format tag never spans a block and its neighbour.
#[inline(never)]
fn split_tags_around(tags: &mut Vec<FormatTag>, slices: &[RowMulticell]) {
    for slice in slices {
        split_tag_at(tags, slice.char_idx);
        split_tag_at(tags, slice.char_idx + 1);
    }
}

/// Whether `text` is a cell whose cluster starts with U+10EEEE.
///
/// U+10EEEE is four UTF-8 bytes, so only an inline `Utf8` cell or a `Cluster`
/// can hold it: every other variant answers without looking at its bytes, and
/// an inline cell whose first byte is not `0xF4` answers without building a
/// slice. This runs once per cell of every re-flattened row.
#[inline]
fn is_placeholder_cell(text: &TChar, clusters: &ClusterTable) -> bool {
    match text {
        TChar::Utf8(buf, len) => {
            buf[0] == PLACEHOLDER_LEAD_BYTE && is_placeholder(&buf[..usize::from(*len)])
        }
        TChar::Cluster(_) => is_placeholder(text.as_bytes_with(clusters)),
        TChar::Ascii(_) | TChar::Space | TChar::NewLine => false,
    }
}

/// Resolve the placeholder cells of one row, left to right.
///
/// Empty (without allocating) when the row has none, which is nearly always.
fn resolve_placeholder_cells(
    cells: &[PlaceholderCell<'_>],
    clusters: &ClusterTable,
) -> Box<[ResolvedPlaceholder]> {
    if cells.is_empty() {
        return Box::default();
    }
    resolve_placeholder_row(cells.iter().map(|(col, text, tag)| {
        let input = std::str::from_utf8(text.as_bytes_with(clusters))
            .ok()
            .map(|text| PlaceholderCellInput {
                text,
                fg: &tag.colors.color,
                underline: &tag.colors.underline_color,
            });
        (*col, input)
    }))
    .into_boxed_slice()
}

/// The resolved placeholder cells of the stored cells `cells`, given as each
/// cell's column, text and format in column order, wide-glyph continuation
/// fillers already left out.
///
/// The one definition of which cells are placeholders ([`is_placeholder_cell`])
/// and of how they resolve ([`resolve_placeholder_cells`]), for a row read from
/// its cells and for a compact row read in place. Generic over the iterator, so
/// each reader is compiled to its own loop, and the only allocation is the
/// list of placeholder cells (none for a row without any).
fn placeholders_of_cells<'a>(
    cells: impl Iterator<Item = (usize, &'a TChar, &'a FormatTag)>,
    clusters: &ClusterTable,
) -> Box<[ResolvedPlaceholder]> {
    let placeholders: Vec<PlaceholderCell<'a>> = cells
        .filter(|(_, text, _)| is_placeholder_cell(text, clusters))
        .map(|(col, text, tag)| (col, *text, tag))
        .collect();
    resolve_placeholder_cells(&placeholders, clusters)
}

/// The resolved placeholder cells of `row`, computed from its cells.
///
/// What `Buffer::flatten_row` stores in `RowCacheEntry::placeholders`, for a
/// reader that has no up-to-date cache entry for the row. A compact row is read
/// in place ([`crate::compact_row::CompactRow::cells`]), so the row stays
/// compact and gains no decompaction: reading every row of a buffer's
/// scrollback this way costs no more memory than the compact rows already use.
pub(in crate::buffer) fn row_placeholders(
    row: &Row,
    clusters: &ClusterTable,
) -> Box<[ResolvedPlaceholder]> {
    if let Some(compact) = row.as_compact() {
        return placeholders_of_cells(
            compact
                .cells()
                .filter(|cell| !cell.is_continuation())
                .map(|cell| (cell.col, cell.text, cell.tag)),
            clusters,
        );
    }
    placeholders_of_cells(
        row.cells()
            .iter()
            .enumerate()
            .filter(|(_, cell)| !cell.is_continuation())
            .map(|(col, cell)| (col, cell.tchar(), cell.tag())),
        clusters,
    )
}

/// The marks of window row `row`; none for a row past the end of `marks`, which
/// is how a window no placement touches is stored.
fn marks_of_row(marks: &RowPlacementMarks, row: usize) -> &[PlacementMark] {
    marks.get(row).map_or(&[], Vec::as_slice)
}

/// The first window row below `limit` whose marks differ between `previous`
/// and `next`, or `limit` when none does.
fn first_changed_marks(
    previous: &RowPlacementMarks,
    next: &RowPlacementMarks,
    limit: usize,
) -> usize {
    if previous.is_empty() && next.is_empty() {
        return limit;
    }
    (0..limit)
        .find(|&row| marks_of_row(previous, row) != marks_of_row(next, row))
        .unwrap_or(limit)
}

/// Identifies which flatten "window" a cached merge was built from.
///
/// Two calls with an identical `MergeWindowFp` cover *the same logical rows
/// at the same detection setting* -- a necessary (but not sufficient; see
/// [`MergeCache`]'s doc comment) precondition for reusing a cached merge's
/// prefix instead of redoing it from scratch.
///
/// The window is keyed by the **logical number** of its first row, not by its physical bounds. A row keeps its [`RowNumber`] for as
/// long as it is retained, so "same start number and same length" means
/// "window position `r` holds the same row as last time" no matter how many
/// rows were evicted from the front in between. Physical bounds could not say
/// that: at scrollback capacity every line feed pushes one row and evicts one,
/// leaving the bounds numerically identical while every row's identity had
/// shifted down by one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::buffer) struct MergeWindowFp {
    /// Logical number of the first row in the flatten window (see
    /// `RowStore::number_of`).
    start: RowNumber,
    /// Number of rows in the flatten window, i.e. the difference of the
    /// bounds returned by `Buffer::visible_window_bounds`.
    len: usize,
    /// `Buffer::url_detection` at the time of the merge. A toggle changes
    /// what `RowCacheEntry::auto_urls`/`bytes` contain for every row, so it
    /// must invalidate a cached merge exactly like a window-bounds change.
    detection: UrlDetection,
}

/// Incremental cache of the last full merge over a
/// flatten window (see [`Buffer::merge_cache`]'s field doc for the full
/// invalidation policy).
///
/// Holds the exact same four vectors [`Buffer::rows_as_tchars_and_tags_cached`]
/// (Step 2) would return, plus the [`MergeWindowFp`] it was computed against.
/// [`Buffer::visible_as_tchars_and_tags_extended`] uses this to reuse the
/// prefix of a previous merge — everything strictly before the first row
/// that changed since that merge — and only re-merges from that row onward,
/// instead of re-walking and re-rebasing every row's tags on every single
/// frame.
///
/// # Why `fp` + the merge floor alone are not sufficient
///
/// `MergeWindowFp` equality only proves the window covers the *same logical
/// rows* (same first row number, same length) at the *same detection
/// setting* -- not that every individual row within it still holds the
/// content it held when this cache was built. The merge floor signal
/// (the first row that was `dirty` or had a `None` cache entry on the current
/// call, pulled back across a wrapped-URL group where needed) catches
/// ordinary edits, but **cannot** catch an in-place *rotation* of
/// already-clean cache entries between row indices without touching their
/// `dirty`/`None` status -- which is exactly what `scroll.rs`'s confined
/// scroll-region primitives (`scroll_slice_up`/`scroll_slice_down`) do. A
/// rotation changes which content sits at a given row number, and the number
/// is the one thing the fingerprint trusts. Those two sites don't rely on
/// `fp`/the merge floor at all: each one sets `self.merge_cache = None`
/// explicitly, at the exact point where it performs the rotation, forcing the
/// next flatten to take the full-merge fallback instead of reusing a
/// now-stale prefix. See `Buffer::merge_cache`'s field doc for the complete
/// accounting of every invalidation mechanism (fingerprint,
/// the merge floor, and the explicit-`None` sites) and which sites rely
/// on which.
///
/// Front eviction (`enforce_scrollback_limit`, `scroll_up`,
/// `erase_scrollback`) is **not** such a site: it removes
/// rows without renumbering the survivors, so it changes the fingerprint
/// exactly when it changes which rows the window holds.
///
/// Every fast-path use of this cache is ALSO cross-checked against the
/// full-merge oracle under `debug_assert_eq!` before being returned (the
/// incremental path's load-bearing safety net) -- release-cost-free.
/// This is not the
/// mechanism the confined-rotation case above relies on (that's the
/// explicit `merge_cache = None` in `scroll.rs`); it is a general backstop
/// that turns any *other*, not-yet-discovered divergence here into an
/// immediate, loud test failure instead of a silently wrong render. See
/// `incremental_merge_tests` below for regression tests that exercise the
/// confined-rotation sites directly against an independent oracle.
///
/// ## Regression fix: `Arc` storage, not a second deep clone
///
/// The four fields are `Arc<Vec<_>>`, not plain `Vec<_>`. Adversarial
/// benchmarking (200x50 window) proved that cloning all four freshly-built
/// `Vec`s a *second* time purely to populate this cache — on top of the
/// clone already implied by handing the caller an owned copy — is a net
/// regression: the extra copy scales with window area and outweighs the
/// tag-rebase work the incremental fast path saves. Wrapping the
/// just-built vectors in `Arc::new` once and storing `Arc::clone`s here
/// turns that population into a refcount bump instead of a memcpy.
///
/// This alone does not make the existing `Vec`-returning public methods
/// (`visible_as_tchars_and_tags[_extended]`) any cheaper: since this cache
/// always retains one strong reference, `Arc::try_unwrap` on the sibling
/// reference handed back to the caller always fails (refcount 2), forcing
/// the same one deep clone those methods paid before this change — just
/// relocated from an explicit `.clone()` into the `unwrap_or_else` fallback
/// of the strong-count check. The win is realised by
/// [`Buffer::visible_as_tchars_and_tags_extended_arc`], which returns these
/// `Arc`s directly with **zero** deep clone. See that method's doc comment
/// for why exploiting it on the current hot path (`interface.rs`) requires
/// a follow-up change outside this crate.
#[derive(Debug)]
pub(in crate::buffer) struct MergeCache {
    /// The window this merge was computed over.
    fp: MergeWindowFp,
    /// The full merged character stream for the window.
    chars: Arc<Vec<TChar>>,
    /// The column span of each entry in `chars`, index for index: the
    /// per-row `widths` merged exactly like `chars`, with `0` for each
    /// `TChar::NewLine` separator.
    widths: Arc<Vec<u8>>,
    /// The full merged, globally-rebased, coalesced format tags.
    tags: Arc<Vec<FormatTag>>,
    /// `row_offsets[r]` is the flat index into `chars` where row `r`
    /// (window-relative) begins. Always has exactly one entry per row in
    /// the window.
    row_offsets: Arc<Vec<usize>>,
    /// Indices into `tags` where `tag.url.is_some()`.
    url_tag_indices: Arc<Vec<usize>>,
    /// The per-row **content epoch** for this merge, one entry
    /// per entry in `row_offsets`.
    ///
    /// `row_epochs[r]` changes exactly when the rendered content at window
    /// position `r` changed relative to the previous merge — see
    /// [`Buffer::row_epochs_for_merge`] for the comparison basis and
    /// [`super::Buffer::row_epoch_counter`] for why the stamps are
    /// monotonic rather than hashed.
    row_epochs: Arc<[u64]>,
    /// The [`LineWidth`] each row in this merge was rendered at, one entry
    /// per entry in `row_offsets`.
    ///
    /// Retained solely as the previous-frame half of the epoch comparison:
    /// `line_width` is part of what a row renders as but contributes nothing
    /// to `chars`/`tags`, so without keeping the old value there is nothing
    /// to compare the new one against. Never handed out, so unlike the four
    /// result vectors it needs no `Arc`.
    row_line_widths: Vec<LineWidth>,
    /// The placement marks each row in this merge was rendered with, one entry
    /// per entry in `row_offsets` (or no entries at all when no placement
    /// touched the window).
    ///
    /// The placement-store counterpart to `row_line_widths`: the previous-frame
    /// half of the epoch comparison, derived per merge from the resolved placement
    /// list and deliberately not part of the per-row cache entries, because a
    /// placement change dirties no row.
    row_placements: RowPlacementMarks,
    /// The text sizing block slices of this merge's rows, ascending by row.
    ///
    /// The previous-frame half of the epoch comparison for blocks (a block can
    /// change what a row draws while its characters and tags stay the same),
    /// and what the snapshot hands out. The shared empty list when no row
    /// holds a block.
    multicells: Arc<[MulticellSpan]>,
    /// The [`PlacementStore`](crate::placement_store::PlacementStore) generation
    /// `row_placements` was built from. A store whose generation differs has
    /// changed since this merge, which makes the window dirty even when no
    /// cell is.
    placements_generation: PlacementsGeneration,
}

impl MergeCache {
    /// This merge's five result vectors as borrowed slices.
    fn as_slices(&self) -> MergedSlices<'_> {
        (
            &self.chars,
            &self.tags,
            &self.row_offsets,
            &self.url_tag_indices,
            &self.widths,
        )
    }
}

/// One merge output's per-row rendered content, as the epoch comparison sees
/// it.
///
/// Bundles the three things needed to ask "what does window row `r` render
/// as": the flat character stream, the globally-rebased tags, and the row
/// boundaries into the former. Exists so the previous merge and the merge
/// being built can be passed to the same comparison without four positional
/// slice arguments each.
#[derive(Clone, Copy)]
struct MergedWindow<'a> {
    chars: &'a [TChar],
    widths: &'a [u8],
    tags: &'a [FormatTag],
    row_offsets: &'a [usize],
}

impl<'a> MergedWindow<'a> {
    /// Borrow a [`MergeCache`]'s merged output as a comparison basis.
    fn from_cache(cached: &'a MergeCache) -> Self {
        Self {
            chars: &cached.chars,
            widths: &cached.widths,
            tags: &cached.tags,
            row_offsets: &cached.row_offsets,
        }
    }

    /// Whether the tag covering the last flat character **before** window
    /// row `row` begins carries a URL.
    ///
    /// `false` for row `0` (nothing precedes it) and for an out-of-range
    /// `row`. A URL tag that reaches a row boundary is the only way a
    /// previous merge can have attributed the end of one row to a URL that
    /// continued into the next — see
    /// [`Buffer::refresh_row_cache_and_refine_wrapped_urls`]'s "merge floor"
    /// section. O(log tags).
    fn url_tag_reaches_row_start(self, row: usize) -> bool {
        let Some(&cut) = self.row_offsets.get(row) else {
            return false;
        };
        if cut == 0 {
            return false;
        }
        let first_after = self.tags.partition_point(|tag| tag.start < cut);
        first_after
            .checked_sub(1)
            .and_then(|idx| self.tags.get(idx))
            .is_some_and(|tag| tag.url.is_some())
    }

    /// Half-open `[start, end)` flat-character range covered by window row
    /// `row`, or `None` when `row` is out of range.
    ///
    /// The range **includes** the `TChar::NewLine` separator appended after
    /// every row but the last, because `row_offsets[row + 1]` is recorded
    /// after that separator is pushed. That is deliberate: the separator is
    /// deterministic given the row set, so including it costs one comparison
    /// and keeps the ranges exactly contiguous.
    fn row_span(self, row: usize) -> Option<(usize, usize)> {
        let start = *self.row_offsets.get(row)?;
        let end = self
            .row_offsets
            .get(row + 1)
            .copied()
            .unwrap_or(self.chars.len());
        Some((start, end.max(start)))
    }

    /// Iterate the tags overlapping `[start, end)`, clamped to that range and
    /// rebased so offsets are **row-relative**.
    ///
    /// Row-relative is the whole point: the same rendered row sitting at a
    /// different flat offset (because an earlier row changed length) must
    /// compare equal. Clamping additionally makes the comparison insensitive
    /// to whether the merge happened to coalesce this row's first or last tag
    /// with a neighbouring row's — a seam that can move without this row's
    /// content moving.
    ///
    /// Tags are sorted and non-overlapping, so the first candidate is found
    /// by binary search and iteration stops at the first tag starting at or
    /// after `end`. Zero-length results are skipped on both sides, so they
    /// cannot make two identical rows compare unequal.
    fn row_tags(
        self,
        start: usize,
        end: usize,
    ) -> impl Iterator<Item = (usize, usize, &'a FormatTag)> {
        let first = self.tags.partition_point(|tag| tag.end <= start);
        self.tags
            .get(first..)
            .unwrap_or(&[])
            .iter()
            .take_while(move |tag| tag.start < end)
            .filter_map(move |tag| {
                let lo = tag.start.max(start);
                let hi = tag.end.min(end);
                (lo < hi).then(|| (lo - start, hi - start, tag))
            })
    }
}

/// The full comparison basis for one window row: its rendered characters,
/// its rendered tags, its [`LineWidth`], and the placements that cover it.
///
/// `line_width` and `placements` are carried separately because they are the
/// parts of "what this row renders as" that never appear in `chars`/`tags`: a
/// placement is held only by the placement store, so a change to it is
/// invisible to the cells.
#[derive(Clone, Copy)]
struct RowRenderBasis<'a> {
    window: MergedWindow<'a>,
    line_widths: &'a [LineWidth],
    placements: &'a [Vec<PlacementMark>],
    /// The block slices of the window's rows, ascending by row number.
    multicells: &'a [MulticellSpan],
    /// The logical number of the window's first row, which `multicells` is
    /// addressed by.
    first_row: RowNumber,
}

/// Whether either window of a row comparison holds a text sizing block.
///
/// Decided once per merge, so the comparison of each row of the nearly-every
/// merge that sees no block does not look for one.
#[derive(Clone, Copy, PartialEq, Eq)]
enum BlockPresence {
    /// Neither window holds a block: there is nothing to compare.
    Neither,
    /// A window holds a block: every row compares its block slices.
    Either,
}

impl BlockPresence {
    const fn of(a: RowRenderBasis<'_>, b: RowRenderBasis<'_>) -> Self {
        if a.multicells.is_empty() && b.multicells.is_empty() {
            Self::Neither
        } else {
            Self::Either
        }
    }
}

impl RowRenderBasis<'_> {
    /// The block slices of window row `row`: empty for nearly every row, and
    /// found without a search when the window holds no block at all.
    fn blocks(&self, row: usize) -> &[MulticellSpan] {
        if self.multicells.is_empty() {
            return &[];
        }
        let number = self.first_row.saturating_add(row);
        let from = self.multicells.partition_point(|span| span.row < number);
        let rest = self.multicells.get(from..).unwrap_or(&[]);
        let len = rest.partition_point(|span| span.row == number);
        rest.get(..len).unwrap_or(&[])
    }

    /// The placement marks of window row `row`; none for a row past the end of
    /// `placements`, which is how a window no placement touches is stored.
    fn marks(&self, row: usize) -> &[PlacementMark] {
        self.placements.get(row).map_or(&[], Vec::as_slice)
    }

    /// Does window row `row` render identically in `self` and `other`?
    ///
    /// Returning `false` when they are in fact identical is harmless (an
    /// over-report costs a repaint). Returning `true` when they differ is
    /// silent visual corruption, so every component of the rendered output
    /// must be covered here.
    fn row_renders_identically(self, other: Self, row: usize, blocks: BlockPresence) -> bool {
        let (Some((a_start, a_end)), Some((b_start, b_end))) =
            (self.window.row_span(row), other.window.row_span(row))
        else {
            return false;
        };

        if self.line_widths.get(row) != other.line_widths.get(row) {
            return false;
        }

        if self.marks(row) != other.marks(row) {
            return false;
        }

        if blocks == BlockPresence::Either {
            let (a_blocks, b_blocks) = (self.blocks(row), other.blocks(row));
            if a_blocks.len() != b_blocks.len()
                || !a_blocks.iter().zip(b_blocks).all(|(a, b)| a.draws_like(b))
            {
                return false;
            }
        }

        let a_chars = self.window.chars.get(a_start..a_end).unwrap_or(&[]);
        let b_chars = other.window.chars.get(b_start..b_end).unwrap_or(&[]);
        if a_chars != b_chars {
            return false;
        }

        let a_widths = self.window.widths.get(a_start..a_end).unwrap_or(&[]);
        let b_widths = other.window.widths.get(b_start..b_end).unwrap_or(&[]);
        if a_widths != b_widths {
            return false;
        }

        let mut a_tags = self.window.row_tags(a_start, a_end);
        let mut b_tags = other.window.row_tags(b_start, b_end);
        let mut urls = SameUrls::default();
        loop {
            match (a_tags.next(), b_tags.next()) {
                (None, None) => return true,
                (Some((a_lo, a_hi, a_tag)), Some((b_lo, b_hi, b_tag))) => {
                    if a_lo != b_lo
                        || a_hi != b_hi
                        || a_tag.colors != b_tag.colors
                        || a_tag.attributes != b_tag.attributes
                        || !urls.same(a_tag.url.as_ref(), b_tag.url.as_ref())
                    {
                        return false;
                    }
                }
                _ => return false,
            }
        }
    }
}

/// Compares the URLs of two windows' tags, reading the text of each pair of
/// URLs once a row however many tags carry it.
///
/// A URL detected again is a new allocation with the old text, so the pointers
/// differ and only the text tells. Terminal output chooses both the length of a
/// URL and how many tags it is cut into, and reading it for each tag multiplies
/// the two.
#[derive(Default)]
struct SameUrls<'a> {
    /// The pair found equal last. The tags of one URL mostly follow each other.
    last: Option<(&'a Arc<Url>, &'a Arc<Url>)>,
    /// Every pair whose text was read and found equal, by address. OSC 8 links
    /// can cut a detected URL into pieces with any number of other pairs in
    /// between, so remembering a fixed number of pairs is not enough. The
    /// windows being compared keep the URLs alive, so an address stays theirs.
    equal: HashSet<(*const Url, *const Url)>,
}

impl<'a> SameUrls<'a> {
    fn same(&mut self, a: Option<&'a Arc<Url>>, b: Option<&'a Arc<Url>>) -> bool {
        let (Some(a), Some(b)) = (a, b) else {
            return a.is_none() && b.is_none();
        };
        if Arc::ptr_eq(a, b)
            || self
                .last
                .is_some_and(|(x, y)| Arc::ptr_eq(a, x) && Arc::ptr_eq(b, y))
        {
            return true;
        }
        let pair = (Arc::as_ptr(a), Arc::as_ptr(b));
        if self.equal.insert(pair) {
            #[cfg(test)]
            record_url_work(|work| work.url_texts_compared += 1);
            if a != b {
                self.equal.remove(&pair);
                return false;
            }
        }
        self.last = Some((a, b));
        true
    }
}

/// Owned `(chars, tags, row_offsets, url_tag_indices, widths)`.
///
/// The shape a merge produces before it is `Arc`-wrapped and installed as a
/// [`MergeCache`]. Named purely to satisfy `clippy::type_complexity` where it
/// appears as a parameter; carries no semantics beyond the five-tuple. `widths`
/// is parallel to `chars`.
type FlattenVectors = (Vec<TChar>, Vec<FormatTag>, Vec<usize>, Vec<usize>, Vec<u8>);

/// Borrowed `(chars, tags, row_offsets, url_tag_indices, widths)`.
///
/// The slice view of a merge that the debug oracle compares against. Named
/// purely to satisfy `clippy::type_complexity`.
type MergedSlices<'a> = (
    &'a [TChar],
    &'a [FormatTag],
    &'a [usize],
    &'a [usize],
    &'a [u8],
);

/// `Arc`-wrapped `(chars, tags, row_offsets, url_tag_indices, widths)`.
///
/// The shape `MergeCache` stores and
/// `Buffer::rows_as_tchars_and_tags_incremental` /
/// [`Buffer::visible_as_tchars_and_tags_extended_arc`] return. Factored into
/// a named alias purely to satisfy `clippy::type_complexity`; carries no
/// additional semantics beyond the five-tuple it names. `widths` holds the
/// column span of each entry of `chars`, index for index (`0` for a
/// `TChar::NewLine` separator). `pub` (not `pub(in crate::buffer)`) because
/// it appears in the return type of the `pub`
/// [`Buffer::visible_as_tchars_and_tags_extended_arc`].
pub type ArcFlattenResult = (
    Arc<Vec<TChar>>,
    Arc<Vec<FormatTag>>,
    Arc<Vec<usize>>,
    Arc<Vec<usize>>,
    Arc<Vec<u8>>,
);

/// How a window of rows is to be read.
#[derive(Debug, Clone, Copy)]
struct WindowRead {
    detection: UrlDetection,
    /// The screen's width, which a history row can be wider than.
    width: usize,
}

impl Buffer {
    /// Convert the currently visible rows into a flat `(Vec<TChar>, Vec<FormatTag>)` pair
    /// Convert visible rows (with the given `scroll_offset`) into flat
    /// `(Vec<TChar>, Vec<FormatTag>)` suitable for the GUI renderer.
    ///
    /// Pass `scroll_offset = 0` when calling from the PTY thread (which always
    /// operates at the live bottom).
    ///
    /// Takes `&mut self` because it updates the per-row cache and clears dirty
    /// flags on rows that are freshly flattened.
    #[must_use]
    pub fn visible_as_tchars_and_tags(
        &mut self,
        scroll_offset: usize,
    ) -> (Vec<TChar>, Vec<FormatTag>, Vec<usize>, Vec<usize>) {
        self.visible_as_tchars_and_tags_extended(scroll_offset, 0)
    }

    /// Like [`Self::visible_as_tchars_and_tags`] but extends the flatten window
    /// upward by `extra_rows` (see
    /// `Buffer::visible_window_bounds`).
    ///
    /// The GUI passes a non-zero `extra_rows` when command-block folds collapse
    /// rows in the visible window: the extra rows above the normal window
    /// provide real content to fill the screen once the folds are collapsed,
    /// so the live bottom stays pinned instead of leaving a blank gap.
    ///
    /// When `extra_rows == 0` this is identical to
    /// [`Self::visible_as_tchars_and_tags`].
    ///
    /// ## Incremental merge
    ///
    /// Unlike [`Self::scrollback_as_tchars_and_tags`] (which always does a
    /// full `Self::merge_row_caches_full`), this is the hot per-frame path,
    /// so it maintains `Buffer::merge_cache` and takes an incremental
    /// shortcut whenever possible: reuse everything in the previous merge
    /// strictly before the first row that changed, and only re-merge from
    /// there onward via `Self::merge_rows_range`, instead of re-walking and
    /// re-rebasing every row's tags on every frame.
    ///
    /// The fast path requires ALL of:
    /// - a previous `MergeCache` exists,
    /// - its `MergeWindowFp` (first-row logical number + window length +
    ///   auto-detect) matches this call's,
    /// - a `boundary` row index exists (`min` of the merge floor — the first
    ///   rebuilt row, pulled back across a wrapped-URL group whose
    ///   refinement the rebuild can invalidate; from Step 1 — and the
    ///   smallest `row_idx` in `refined_auto_urls` — from
    ///   Step 1.5; either can be `None`, in which case the other alone is
    ///   the boundary, and if both are `None` there is no boundary at all,
    ///   meaning nothing in the window needs re-merging),
    /// - `boundary >= 1` (row 0 itself must not have changed, or there is no
    ///   prefix to reuse),
    /// - `boundary` is in range of both the current window and the cached
    ///   `row_offsets`.
    ///
    /// When `boundary` doesn't exist (nothing changed at all since the last
    /// call) the cached tuple is returned verbatim — no re-merge work at
    /// all, not even a partial one.
    ///
    /// See `MergeCache`'s doc comment for why this is not a 100%
    /// airtight optimization in the face of `scroll.rs`'s confined
    /// scroll-region row rotations, and why every fast-path return is
    /// cross-checked against the full-merge oracle under `debug_assert_eq!`
    /// first.
    #[must_use]
    pub fn visible_as_tchars_and_tags_extended(
        &mut self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> (Vec<TChar>, Vec<FormatTag>, Vec<usize>, Vec<usize>) {
        let (chars, tags, row_offsets, url_tag_indices, _widths) =
            self.visible_as_tchars_and_tags_extended_arc(scroll_offset, extra_rows);
        (
            Self::unwrap_or_clone(chars),
            Self::unwrap_or_clone(tags),
            Self::unwrap_or_clone(row_offsets),
            Self::unwrap_or_clone(url_tag_indices),
        )
    }

    /// `Arc`-returning counterpart of [`Self::visible_as_tchars_and_tags_extended`].
    ///
    /// Identical merge behaviour (same `MergeCache` fast path, same
    /// debug-only oracle cross-check) but returns the four result vectors
    /// wrapped in `Arc` instead of by value.
    ///
    /// ## Why this method exists (regression fix)
    ///
    /// `MergeCache` must retain its own strong reference to the merged
    /// `(chars, tags, row_offsets, url_tag_indices)` across calls — that
    /// retained copy is the entire mechanism the incremental fast path
    /// reuses a prefix from. Given that, and given that
    /// [`Self::visible_as_tchars_and_tags_extended`] must keep returning
    /// owned `Vec`s (many callers/tests depend on that exact signature),
    /// **one** deep clone per populating call is mathematically
    /// unavoidable through that method: the cache's `Arc` and the
    /// caller's `Arc` are both alive at the point an owned `Vec` must be
    /// produced, so `Arc::try_unwrap` always finds a strong count of 2 and
    /// falls back to cloning.
    ///
    /// This method sidesteps that wall entirely by handing the `Arc`s back
    /// directly — **zero** deep clone, only the refcount bumps
    /// `MergeCache` population already costs. Any caller that can accept
    /// `Arc<Vec<_>>` (i.e. anything that would otherwise immediately wrap
    /// the returned `Vec`s in `Arc::new`) should call this method instead
    /// of `visible_as_tchars_and_tags_extended` to realise the actual
    /// regression fix on the hot per-frame path. The hot-path consumer,
    /// `freminal_terminal_emulator::interface::TerminalEmulator::flatten_visible`,
    /// already calls this Arc-returning method directly, so the snapshot
    /// path pays no extra deep clone.
    #[must_use]
    pub fn visible_as_tchars_and_tags_extended_arc(
        &mut self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> ArcFlattenResult {
        let (visible_start, visible_end) = self.visible_window_bounds(scroll_offset, extra_rows);
        // When the user scrolls back, this window can reach into
        // compressed scrollback (a nonzero `scroll_offset` lowers
        // `visible_window_start`). Decompress any evicted rows in the window
        // before reading their cells, so `flatten_row` never touches an
        // evicted placeholder. A no-op when nothing in the window is
        // compressed (the common live-view case).
        self.ensure_decompressed(visible_start..visible_end);
        let detection = self.url_detection;
        let window = MergeWindow {
            fp: self.merge_window_fp(visible_start, visible_end),
            placements: self.placement_basis(visible_start, visible_end),
        };

        let width = self.width;
        let (rows, cache, _) = self.rows.split_mut();
        let rows_slice = &mut rows[visible_start..visible_end];
        let cache_slice = &mut cache[visible_start..visible_end];
        let merge_cache = &mut self.merge_cache;
        let epoch_counter = &mut self.row_epoch_counter;

        Self::rows_as_tchars_and_tags_incremental(
            rows_slice,
            cache_slice,
            &self.clusters,
            WindowRead { detection, width },
            window,
            merge_cache,
            epoch_counter,
        )
    }

    /// The placement marks of the flatten window spanning retained row indices
    /// `[start, end)`, with the store generation they come from.
    ///
    /// Resolves the store's placements afresh, through the same
    /// `Buffer::resolve_placements` the snapshot's placement list uses, and
    /// builds the window's placeholder runs through the same
    /// `Buffer::placeholder_runs_for` the snapshot's runs come from, so the
    /// marks and what the snapshot carries cannot disagree. A merge only runs
    /// when something in the window changed, and a store with neither
    /// placements nor virtual placements (the common case) is not consulted at
    /// all.
    fn placement_basis(&self, start: usize, end: usize) -> PlacementBasis {
        let generation = self.placements.generation();
        if self.placements.is_empty() && !self.has_virtual_placements() {
            return PlacementBasis {
                generation,
                marks: Vec::new(),
            };
        }
        let runs = self.placeholder_runs_for(start..end);
        let resolved = self.resolve_placements(&runs);
        PlacementBasis {
            generation,
            marks: placement_marks(
                &resolved,
                &runs,
                self.rows.number_of(start),
                end.saturating_sub(start),
            ),
        }
    }

    /// Whether the placement store has changed since the cached merge was
    /// built, which makes the visible window dirty even when no cell is: a
    /// placement can change what a row renders without touching its cells.
    ///
    /// `false` when there is no cached merge: with none, the next flatten
    /// re-stamps every row regardless.
    pub(in crate::buffer) fn placements_changed_since_merge(&self) -> bool {
        self.merge_cache
            .as_ref()
            .is_some_and(|cached| cached.placements_generation != self.placements.generation())
    }

    /// Flatten the **normal** visible window (`extra_rows ==
    /// 0`, i.e. exactly the bounds `Self::visible_window_bounds` returns
    /// for `extra_rows = 0`) using the same full per-row-cache merge
    /// machinery as
    /// `Self::rows_as_tchars_and_tags_cached`, but WITHOUT reading or
    /// replacing `Buffer::merge_cache` and WITHOUT minting any
    /// `Buffer::row_epoch_counter` stamps. That no-merge-cache,
    /// no-epoch contract is the entire reason this method exists, so it is
    /// load-bearing — do not "optimize" this into a call to
    /// [`Self::visible_as_tchars_and_tags_extended`] or
    /// [`Self::visible_row_epochs`].
    ///
    /// ## Why a caller would want this instead of the cached path
    ///
    /// [`Self::visible_as_tchars_and_tags_extended`] (via
    /// [`Self::visible_as_tchars_and_tags_extended_arc`]) is the hot
    /// per-frame snapshot path, and it is keyed on a `MergeWindowFp` that
    /// includes `extra_rows`: the GUI's `build_snapshot` calls it with a
    /// non-zero `extra_rows` whenever a command-block fold is open, to pull
    /// extra real rows above the normal window. Every call to that method
    /// stores its result into `merge_cache` unconditionally — fast path,
    /// slow path, or no-op path alike. A second, differently-windowed
    /// caller of it — one that always wants the plain `extra_rows == 0`
    /// window regardless of the GUI's current fold state — therefore misses
    /// the cached fingerprint, takes the fallback, and replaces `merge_cache`
    /// with its own window.
    ///
    /// The GUI's per-frame chars/tags path (`interface.rs`'s
    /// `flatten_visible`) tolerates this: it only re-invokes the incremental
    /// merge when a visible row is actually dirty, and otherwise reuses its
    /// own separate snapshot-level cache without ever consulting
    /// `merge_cache`. [`Self::visible_row_epochs`], however, reads
    /// `merge_cache`'s fingerprint on *every* call regardless of dirtiness,
    /// and its fallback for a mismatch is to mint an entirely fresh,
    /// never-repeated epoch stamp for every row in the window — without
    /// writing anything back into `merge_cache`. So a single off-window call
    /// is enough to leave `merge_cache` pointing at the wrong fingerprint
    /// indefinitely: every subsequent idle snapshot's `visible_row_epochs`
    /// call keeps missing that same fingerprint and keeps minting a brand
    /// new set of throwaway epochs, with nothing repairing `merge_cache`
    /// until a genuinely dirty row drives a fresh
    /// `visible_as_tchars_and_tags_extended_arc` call for the correct
    /// window. No second off-window call is required to keep this going.
    /// This method sidesteps the whole failure mode by never touching
    /// `merge_cache` (or the epoch counter) at all.
    ///
    /// Any future caller that needs the plain visible window's content
    /// without being the snapshot path's own incremental-merge consumer
    /// should use this method rather than
    /// [`Self::visible_as_tchars_and_tags_extended`], for the same reason.
    ///
    /// ## Who calls it
    ///
    /// No production code. It is the reference the incremental flatten is
    /// compared with in tests. It is public because integration tests, and
    /// fuzz targets for [`Self::visible_as_tchars_tags_widths_full_merge`],
    /// are separate builds. Text for search comes from
    /// [`Self::search_text_corpus`].
    #[must_use]
    pub fn visible_as_tchars_and_tags_full_merge(
        &mut self,
        scroll_offset: usize,
    ) -> (Vec<TChar>, Vec<FormatTag>, Vec<usize>, Vec<usize>) {
        let (chars, tags, row_offsets, url_tag_indices, _widths) =
            self.visible_as_tchars_tags_widths_full_merge(scroll_offset);
        (chars, tags, row_offsets, url_tag_indices)
    }

    /// Like [`Self::visible_as_tchars_and_tags_full_merge`] but also returns
    /// the per-entry column spans: `widths[i]` is the number of columns
    /// `chars[i]` occupies (1 or 2), and `0` at each `TChar::NewLine`.
    ///
    /// The returned vectors are plain owned copies of a full merge, parallel
    /// to one another exactly as the cached flatten's are.
    ///
    /// Called by the method above, and otherwise only by tests and fuzz
    /// targets: with [`Self::scrollback_as_tchars_tags_widths`] it is the
    /// reference for [`Self::search_text_corpus`].
    #[must_use]
    pub fn visible_as_tchars_tags_widths_full_merge(
        &mut self,
        scroll_offset: usize,
    ) -> FlattenVectors {
        let (visible_start, visible_end) = self.visible_window_bounds(scroll_offset, 0);
        // Mirrors the decompress-before-read step in
        // `visible_as_tchars_and_tags_extended_arc` — a nonzero
        // `scroll_offset` can pull compressed scrollback rows into this
        // window.
        self.ensure_decompressed(visible_start..visible_end);
        let detection = self.url_detection;
        let (rows, cache, _) = self.rows.split_mut();
        let (chars, tags, row_offsets, url_tag_indices, widths) =
            Self::rows_as_tchars_and_tags_cached(
                &mut rows[visible_start..visible_end],
                &mut cache[visible_start..visible_end],
                &self.clusters,
                detection,
            );
        (chars, tags, row_offsets, url_tag_indices, widths)
    }

    /// The per-row content epoch for each row in the visible
    /// window, one entry per row, top-to-bottom.
    ///
    /// `row_epochs[r]` changes exactly when the rendered content at window
    /// position `r` changed since the previous flatten of the same window —
    /// where "rendered content" means the merged characters, the merged
    /// format tags (compared row-relative, so a length change earlier in the
    /// window does not alias), the row's [`LineWidth`], and the row's
    /// placements (a placement can change what a row
    /// renders as without appearing in the merged characters or tags at
    /// all). A row that was *written to* with identical bytes does **not**
    /// change its epoch; that distinction is the entire point, because
    /// full-screen TUIs rewrite
    /// unchanged bytes by idiom.
    ///
    /// # Why this is `&mut self`
    ///
    /// The epochs are a property of the last **merge**, so they live in
    /// `MergeCache`. When no cached merge covers the requested window — no
    /// flatten has happened yet, or an explicit invalidation site cleared the
    /// cache — there is no per-row answer to give, and the only safe answer
    /// is "every row changed". That is expressed by issuing every row a
    /// fresh stamp, which advances the counter. Reporting a stale or
    /// repeated stamp instead would be an under-report, i.e. silent visual
    /// corruption.
    ///
    /// Callers on the snapshot path invoke this immediately after
    /// [`Self::visible_as_tchars_and_tags_extended_arc`] for the same window,
    /// so the fallback is a safety net rather than the common case.
    #[must_use]
    pub fn visible_row_epochs(&mut self, scroll_offset: usize, extra_rows: usize) -> Arc<[u64]> {
        let (visible_start, visible_end) = self.visible_window_bounds(scroll_offset, extra_rows);
        let fp = self.merge_window_fp(visible_start, visible_end);

        if let Some(cached) = self.merge_cache.as_ref()
            && cached.fp == fp
        {
            // The cache already holds the epochs as a shared slice, so the
            // snapshot's copy is a refcount bump, not an allocation.
            return Arc::clone(&cached.row_epochs);
        }

        let counter = &mut self.row_epoch_counter;
        (visible_start..visible_end)
            .map(|_| Self::next_row_epoch(counter))
            .collect()
    }

    /// The text sizing block slices of the visible window, one per row a block
    /// covers, ascending by row. The shared empty list when the window holds no
    /// block.
    ///
    /// Each slice's `row` is a logical [`RowNumber`], the addressing image
    /// placements use, so a scrolled-back window carries the spans of exactly
    /// the rows it shows.
    ///
    /// Callers invoke this right after the flatten of the same window, when
    /// the merge cache already holds the answer and this is a refcount bump
    /// that hands out the same list as long as no row of the window changed. A
    /// call for a window the cache does not hold reads the slices from the
    /// rows' cells instead, which a row that never held a block skips on one
    /// comparison.
    #[must_use]
    pub fn visible_multicell_spans(
        &mut self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> Arc<[MulticellSpan]> {
        let (visible_start, visible_end) = self.visible_window_bounds(scroll_offset, extra_rows);
        let fp = self.merge_window_fp(visible_start, visible_end);

        if let Some(cached) = self.merge_cache.as_ref()
            && cached.fp == fp
        {
            return Arc::clone(&cached.multicells);
        }

        self.ensure_decompressed(visible_start..visible_end);
        let mut spans: Vec<MulticellSpan> = Vec::new();
        for index in visible_start..visible_end {
            let row = &self.rows[index];
            if row.blocks() == RowBlocks::Absent {
                continue;
            }
            let number = self.rows.number_of(index);
            for (col, cell) in row.characters().iter().enumerate() {
                if let Some(geometry) = cell.multicell()
                    && geometry.dx() == 0
                    && col + geometry.columns() <= self.width
                {
                    spans.push(RowMulticell::of(0, col, geometry, *cell.tchar()).on_row(number));
                }
            }
        }
        if spans.is_empty() {
            MulticellSpan::none()
        } else {
            Arc::from(spans)
        }
    }

    /// The [`MergeWindowFp`] of the flatten window spanning retained row
    /// indices `[start, end)` (the bounds from
    /// [`Self::visible_window_bounds`]).
    ///
    /// Keys the window by its first row's logical number and its length, so
    /// front eviction that leaves the same rows in the window leaves the
    /// fingerprint unchanged, and eviction that slides the window onto
    /// different rows changes it.
    fn merge_window_fp(&self, start: usize, end: usize) -> MergeWindowFp {
        MergeWindowFp {
            start: self.rows.number_of(start),
            len: end.saturating_sub(start),
            detection: self.url_detection,
        }
    }

    /// Issue a fresh, never-reused content-epoch stamp.
    ///
    /// `wrapping_add` rather than `+= 1` because an overflow panic is not an
    /// acceptable failure mode for a rendering hint; reaching 2^64 stamps
    /// would require more row changes than a process can perform, and any
    /// stamp from that long ago is long since unreachable.
    const fn next_row_epoch(counter: &mut u64) -> u64 {
        *counter = counter.wrapping_add(1);
        *counter
    }

    /// The [`LineWidth`] of each populated row cache entry, in window order,
    /// and the block slices of the window's rows, ascending by row and
    /// addressed by logical row number from `first_row`.
    ///
    /// The line widths are aligned with `row_offsets`: [`Self::merge_rows_range`]
    /// pushes a `row_offsets` entry only for `Some` cache entries, and this
    /// skips `None` entries for the same reason, so index `r` refers to the same
    /// row in both. The block slices come out of the same pass, so a window that
    /// holds no block pays one test per row for them.
    ///
    /// The slices are the shared empty list when no row holds a block, and
    /// `previous` itself when they are those it already holds, so a snapshot can
    /// tell an unchanged list with `Arc::ptr_eq`.
    fn collect_row_facts(
        cache: &[RowCacheSlot],
        first_row: RowNumber,
        previous: Option<&Arc<[MulticellSpan]>>,
    ) -> (Vec<LineWidth>, Arc<[MulticellSpan]>) {
        let mut line_widths: Vec<LineWidth> = Vec::with_capacity(cache.len());
        let mut spans: Vec<MulticellSpan> = Vec::new();
        for (row, slot) in cache.iter().enumerate() {
            let Some(entry) = slot.as_ref() else {
                continue;
            };
            line_widths.push(entry.line_width);
            if let Some(blocks) = entry.multicells.as_deref() {
                let number = first_row.saturating_add(row);
                spans.extend(blocks.slices.iter().map(|slice| slice.on_row(number)));
            }
        }
        if spans.is_empty() {
            return (line_widths, MulticellSpan::none());
        }
        let multicells = match previous {
            Some(previous) if previous.as_ref() == spans.as_slice() => Arc::clone(previous),
            _ => Arc::from(spans),
        };
        (line_widths, multicells)
    }

    /// Stamp each row of a freshly-built merge with a content
    /// epoch.
    ///
    /// A row keeps the epoch it had in `previous` when either:
    ///
    /// - it is inside `carried_prefix` — the incremental fast path's reused
    ///   prefix, whose merged bytes [`Self::build_reused_prefix`] copies
    ///   verbatim, so the content is *provably* identical rather than merely
    ///   assumed to be; or
    /// - the rendered content at that window position compares equal between
    ///   the two merges.
    ///
    /// Otherwise it takes a fresh stamp from `counter`.
    ///
    /// Note that the comparison is made **regardless of whether the window
    /// fingerprint matched**. On a fingerprint mismatch, window position `r`
    /// holds a different absolute buffer row — but the question being
    /// answered is "do these pixels need repainting", and identical rendered
    /// content at a screen position genuinely does not. That is what makes a
    /// slid or resized window correct without a special case.
    fn row_epochs_for_merge(
        previous: Option<(RowRenderBasis<'_>, &[u64])>,
        next: RowRenderBasis<'_>,
        carried_prefix: usize,
        counter: &mut u64,
    ) -> Vec<u64> {
        let row_count = next.window.row_offsets.len();
        let mut epochs = Vec::with_capacity(row_count);
        let blocks = previous.map_or(BlockPresence::Either, |(prev, _)| {
            BlockPresence::of(prev, next)
        });
        for row in 0..row_count {
            let carried = previous.and_then(|(prev, prev_epochs)| {
                let prev_epoch = prev_epochs.get(row).copied()?;
                (row < carried_prefix || prev.row_renders_identically(next, row, blocks))
                    .then_some(prev_epoch)
            });
            epochs.push(carried.unwrap_or_else(|| Self::next_row_epoch(counter)));
        }
        epochs
    }

    /// Debug-only cross-check that no row **under-reported** its change.
    ///
    /// [`Self::debug_verify_against_oracle`] compares only the four merged
    /// output vectors, so it gives the epochs no coverage at all. This is
    /// their oracle: for every row whose epoch was carried forward, assert
    /// that the row really does render identically to the previous merge.
    ///
    /// The load-bearing case is the incremental fast path's reused prefix,
    /// where the epoch is carried on the *assumption* that
    /// [`Self::build_reused_prefix`] reproduced those rows byte-for-byte and
    /// that nothing outside the merge (notably [`LineWidth`]) changed under
    /// them. The tail rows are consistent by construction — checking them too
    /// costs nothing in a debug build and keeps the assertion uniform.
    ///
    /// Only the carrying direction is checked. Issuing a fresh stamp for a
    /// row that happens to be unchanged is an over-report: it costs a
    /// needless repaint and nothing else.
    #[cfg(debug_assertions)]
    fn debug_verify_epochs(
        previous: Option<(RowRenderBasis<'_>, &[u64])>,
        next: RowRenderBasis<'_>,
        epochs: &[u64],
        context: &str,
    ) {
        let Some((prev, prev_epochs)) = previous else {
            return;
        };
        let blocks = BlockPresence::of(prev, next);
        for (row, epoch) in epochs.iter().enumerate() {
            if prev_epochs.get(row) == Some(epoch) {
                assert!(
                    prev.row_renders_identically(next, row, blocks),
                    "{context} carried row {row}'s content epoch forward, \
                     but that row's rendered content changed — the damage signal \
                     would under-report and the GUI would show stale pixels"
                );
            }
        }
    }

    #[cfg(not(debug_assertions))]
    #[inline]
    const fn debug_verify_epochs(
        _previous: Option<(RowRenderBasis<'_>, &[u64])>,
        _next: RowRenderBasis<'_>,
        _epochs: &[u64],
        _context: &str,
    ) {
    }

    /// Extract an owned `Vec<T>` from an `Arc<Vec<T>>`, avoiding the clone
    /// whenever this happens to be the sole strong reference (`strong_count
    /// == 1`), and falling back to `(*arc).clone()` otherwise.
    ///
    /// For the current [`MergeCache`]-backed callers this fallback always
    /// fires (the cache itself holds the other strong reference) — see
    /// [`Self::visible_as_tchars_and_tags_extended_arc`]'s doc comment for
    /// why that is an inherent limit of returning owned `Vec`s from a
    /// method whose whole point is to retain a persistent cache. Factored
    /// out as a named helper (rather than inlined four times) so the
    /// "cheapest possible extraction" intent is documented once and
    /// automatically benefits from any future call site where the
    /// sole-owner case does hold.
    fn unwrap_or_clone<T: Clone>(arc: Arc<Vec<T>>) -> Vec<T> {
        Arc::try_unwrap(arc).unwrap_or_else(|shared| (*shared).clone())
    }

    /// The incremental-merge counterpart of [`Self::rows_as_tchars_and_tags_cached`]:
    /// runs the same Step 1 (+ 1.5) refresh, then either reuses/extends
    /// `merge_cache` or falls back to a full [`Self::merge_row_caches_full`],
    /// storing the fresh result back into `merge_cache` either way.
    ///
    /// See [`Self::visible_as_tchars_and_tags_extended`]'s doc comment for
    /// the fast-path precondition list and the debug-only safety net.
    ///
    /// Returns `Arc`s rather than owned `Vec`s: every return path stores an
    /// `Arc::clone` (refcount bump) of the exact same allocation into
    /// `merge_cache`, so populating the cache never costs a second deep
    /// copy on top of building the result. See [`MergeCache`]'s doc comment
    /// and [`Self::visible_as_tchars_and_tags_extended_arc`]'s doc comment
    /// for the full accounting of where the remaining unavoidable clone
    /// (converting back to an owned `Vec` for the legacy signature) lives.
    fn rows_as_tchars_and_tags_incremental(
        rows: &mut [Row],
        cache: &mut [RowCacheSlot],
        clusters: &ClusterTable,
        WindowRead { detection, width }: WindowRead,
        window: MergeWindow,
        merge_cache: &mut Option<MergeCache>,
        epoch_counter: &mut u64,
    ) -> ArcFlattenResult {
        let fp = window.fp;
        // `reuse_available` is the promise, checked BEFORE Step 1 runs, that
        // IF a usable incremental boundary comes out of this call, its
        // reused prefix will come from a merge that is still valid for this
        // exact window. Only when this holds is it safe to let Step 1 skip
        // redetecting an unchanged wrapped-URL group — see
        // `refresh_row_cache_and_refine_wrapped_urls`'s doc comment.
        let previous = merge_cache
            .as_ref()
            .filter(|cached| cached.fp == fp)
            .map(MergedWindow::from_cache);
        let reuse_available = previous.is_some();

        let (refined_auto_urls, merge_floor) = Self::refresh_row_cache_and_refine_wrapped_urls(
            rows, cache, clusters, detection, previous,
        );

        let boundary = match (merge_floor, refined_auto_urls.first().map(|(idx, _)| *idx)) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };

        // What the merge reads: the rows' own entries, or copies cut at the
        // screen's edge when a row is wider than the screen. URL detection has
        // run on the whole rows.
        let cut = cut_window(rows, cache, &refined_auto_urls, width);

        // A change to the placements dirties no row, yet it changes the
        // per-row render basis, so the previous merge is not reusable verbatim.
        let placements_unchanged = window.placements.unchanged_since(merge_cache.as_ref());

        // ── No-op fast path: `reuse_available` held, nothing in the
        // window needed rebuilding this call, and the placements did not
        // change — the previous merge is still
        // exactly correct, verbatim. (Every group's redetection was
        // legitimately skipped: with `boundary` absent, every group in the
        // window has zero rebuilt rows, so `reuse_available`'s promise that
        // skipped groups are "entirely before the boundary" holds trivially
        // — there IS no non-reused tail at all.)
        if reuse_available
            && placements_unchanged
            && boundary.is_none()
            && let Some(cached) = merge_cache.as_ref()
        {
            Self::debug_verify_against_oracle(
                rows,
                cache,
                clusters,
                WindowRead { detection, width },
                cached.as_slices(),
                "no-op incremental merge",
            );
            // Nothing in the window was rebuilt and the window
            // itself is unchanged, so every row's rendered content is the
            // content this cache was stamped against. `cached.row_epochs`
            // stays exactly as it is — carrying every stamp forward is the
            // correct answer, not merely a cheap one.
            // Refcount bumps only — `cached` already holds the exact `Arc`s
            // being handed back, nothing here touches the underlying `Vec`
            // data.
            return (
                Arc::clone(&cached.chars),
                Arc::clone(&cached.tags),
                Arc::clone(&cached.row_offsets),
                Arc::clone(&cached.url_tag_indices),
                Arc::clone(&cached.widths),
            );
        }

        // ── Incremental fast path: `reuse_available` held and a usable
        // `boundary` exists — reuse the cached prefix strictly before
        // `boundary`, re-merge only from `boundary` onward. Every group
        // Step 1 skipped either lies wholly in this reused prefix (correct)
        // or had a rebuilt row and so WAS redetected (also correct) — see
        // `refresh_row_cache_and_refine_wrapped_urls`'s doc comment.
        if reuse_available
            && let Some(boundary) = boundary
            && let Some(cached) = merge_cache.as_ref()
            && boundary >= 1
            && boundary <= cached.row_offsets.len()
            && boundary < cache.len()
        {
            let (mut chars, mut widths, mut tags, mut row_offsets) =
                Self::build_reused_prefix(cached, boundary);

            let (merged_from, urls) = match &cut {
                Some(CutWindow { cache, refined }) => (cache.as_slice(), refined.as_slice()),
                None => (&*cache, refined_auto_urls.as_slice()),
            };
            Self::merge_rows_range(
                merged_from,
                urls,
                boundary,
                &mut chars,
                &mut widths,
                &mut tags,
                &mut row_offsets,
            );

            Self::finish_merge(&chars, &mut tags);

            let url_tag_indices = Self::collect_url_tag_indices(&tags);

            // Load-bearing safety net: the incremental fast
            // path is a hand-maintained shortcut around the full-merge
            // oracle. Any divergence here is a real correctness bug that
            // must be caught before it reaches a production release build
            // (where this check compiles out entirely — release-cost-free).
            Self::debug_verify_against_oracle(
                rows,
                cache,
                clusters,
                WindowRead { detection, width },
                (&chars, &tags, &row_offsets, &url_tag_indices, &widths),
                "incremental fast-path merge",
            );

            // Everything strictly before `boundary` came out of
            // `build_reused_prefix` byte-for-byte, so those content epochs
            // carry forward unconditionally.
            return Self::store_merge(
                merge_cache,
                cut.as_ref().map_or(&*cache, |cut| cut.cache.as_slice()),
                window,
                (chars, tags, row_offsets, url_tag_indices, widths),
                boundary,
                epoch_counter,
                "incremental fast-path merge",
            );
        }

        // ── Fallback: fast-path preconditions not met — full merge, then
        // (re)populate `merge_cache` so the *next* call can go fast.
        //
        // If `reuse_available` was `true` but the boundary turned out
        // unusable (e.g. row 0 itself changed, so there is no prefix left to
        // reuse at all), `refined_auto_urls` may be under-detected: Step 1
        // gated some clean group's redetection on the (now falsified)
        // assumption that group would be served from a reused prefix. A
        // full, from-scratch merge must not consume that gated result —
        // recompute Step 1 with gating disabled first. When
        // `reuse_available` was already `false`, `refined_auto_urls` is
        // already fully (ungated) correct and reused as-is. So it is when the
        // merge floor is row 0: only a group that ends at or before the floor
        // is skipped, and none does. That is every edit of the first line, so
        // recomputing there would search each wrapped line twice.
        let full_refined_auto_urls = if reuse_available && merge_floor != Some(0) {
            Self::refresh_row_cache_and_refine_wrapped_urls(rows, cache, clusters, detection, None)
                .0
        } else {
            refined_auto_urls
        };

        let cut = cut_window(rows, cache, &full_refined_auto_urls, width);
        let (cache, urls) = match &cut {
            Some(CutWindow { cache, refined }) => (cache.as_slice(), refined.as_slice()),
            None => (&*cache, full_refined_auto_urls.as_slice()),
        };
        let merged = Self::merge_row_caches_full(cache, urls);

        // No prefix was reused, so no row's epoch carries forward for free —
        // every one is decided by the content comparison.
        Self::store_merge(
            merge_cache,
            cache,
            window,
            merged,
            0,
            epoch_counter,
            "full merge",
        )
    }

    /// Stamp a freshly-built merge with per-row content epochs,
    /// install it as the new [`MergeCache`], and hand the result back as
    /// `Arc`s.
    ///
    /// Shared by both merge-producing paths in
    /// [`Self::rows_as_tchars_and_tags_incremental`]: the incremental fast
    /// path passes `carried_prefix = boundary` (the reused prefix's rows are
    /// byte-identical by construction, so their stamps carry forward without
    /// being compared), and the full-merge fallback passes `0` (every row is
    /// decided by the comparison).
    ///
    /// The comparison is made against whatever merge `merge_cache` currently
    /// holds **regardless of whether its window fingerprint matches**. On a
    /// mismatch, window position `r` holds a different absolute buffer row —
    /// but the question being answered is "do these pixels need repainting",
    /// and identical rendered content at a screen position genuinely does
    /// not. That is what makes a slid or resized window correct without a
    /// special case. With no previous merge at all, every row takes a fresh
    /// stamp: "everything changed" is the correct first answer.
    ///
    /// Each freshly-built `Vec` is wrapped in `Arc` exactly once (a cheap
    /// move of the `Vec` header into a new small allocation, not a data
    /// copy); the cache stores an `Arc::clone` (refcount bump) of the very
    /// same allocation that is returned, so populating it never costs a
    /// second deep copy of `chars`/`tags`.
    fn store_merge(
        merge_cache: &mut Option<MergeCache>,
        cache: &[RowCacheSlot],
        window: MergeWindow,
        merged: FlattenVectors,
        carried_prefix: usize,
        epoch_counter: &mut u64,
        context: &str,
    ) -> ArcFlattenResult {
        let (chars, tags, row_offsets, url_tag_indices, widths) = merged;
        let MergeWindow { fp, placements } = window;

        // The reused prefix is byte-identical in its merged output, but a
        // placement change reaches rows the merge never re-read, so the
        // prefix's epochs may only be carried by comparison in that case.
        let carried_prefix = if placements.unchanged_since(merge_cache.as_ref()) {
            carried_prefix
        } else {
            0
        };
        // A row's marks can also change while its text and the store do not:
        // a placement relative to a virtual placement is positioned from the
        // placeholder text of other rows, so editing one row can move the marks
        // of rows before it. Only rows whose marks are unchanged keep their
        // epoch for free.
        let carried_prefix = merge_cache.as_ref().map_or(carried_prefix, |cached| {
            first_changed_marks(&cached.row_placements, &placements.marks, carried_prefix)
        });

        let (row_line_widths, multicells) = Self::collect_row_facts(
            cache,
            fp.start,
            merge_cache.as_ref().map(|cached| &cached.multicells),
        );
        let next_basis = RowRenderBasis {
            window: MergedWindow {
                chars: &chars,
                widths: &widths,
                tags: &tags,
                row_offsets: &row_offsets,
            },
            line_widths: &row_line_widths,
            placements: &placements.marks,
            multicells: &multicells,
            first_row: fp.start,
        };
        let previous_basis = merge_cache.as_ref().map(|cached| {
            (
                RowRenderBasis {
                    window: MergedWindow::from_cache(cached),
                    line_widths: &cached.row_line_widths,
                    placements: &cached.row_placements,
                    multicells: &cached.multicells,
                    first_row: cached.fp.start,
                },
                &cached.row_epochs[..],
            )
        });
        let row_epochs =
            Self::row_epochs_for_merge(previous_basis, next_basis, carried_prefix, epoch_counter);
        Self::debug_verify_epochs(previous_basis, next_basis, &row_epochs, context);

        let chars = Arc::new(chars);
        let widths = Arc::new(widths);
        let tags = Arc::new(tags);
        let row_offsets = Arc::new(row_offsets);
        let url_tag_indices = Arc::new(url_tag_indices);

        *merge_cache = Some(MergeCache {
            fp,
            chars: Arc::clone(&chars),
            widths: Arc::clone(&widths),
            tags: Arc::clone(&tags),
            row_offsets: Arc::clone(&row_offsets),
            url_tag_indices: Arc::clone(&url_tag_indices),
            row_epochs: Arc::from(row_epochs),
            row_line_widths,
            multicells,
            placements_generation: placements.generation,
            row_placements: placements.marks,
        });
        (chars, tags, row_offsets, url_tag_indices, widths)
    }

    /// Debug-only cross-check: recompute the full-merge oracle from scratch
    /// (Step 1 with gating **disabled**, guaranteeing a trustworthy,
    /// fully-redetected `refined_auto_urls`, then [`Self::merge_row_caches_full`])
    /// and assert it is byte-identical to `actual`.
    ///
    /// This is the load-bearing safety net for both the
    /// no-op and incremental fast paths in
    /// [`Self::rows_as_tchars_and_tags_incremental`]: it re-derives the
    /// *true* oracle rather than reusing whatever (possibly gated)
    /// `refined_auto_urls` the fast path itself computed, so a real
    /// divergence is never masked by comparing two equally-gated results
    /// against each other. `rows`/`cache` are already fully clean at this
    /// point (Step 1 already ran once this call), so this second pass does
    /// no rebuilding — only redetection, which stays a debug-only cost.
    ///
    /// Release builds compile this to nothing: `debug_assert_eq!` inside is
    /// itself a no-op there, but this wrapper is `#[cfg(debug_assertions)]`-gated
    /// too so the oracle recomputation itself never runs in release.
    #[cfg(debug_assertions)]
    fn debug_verify_against_oracle(
        rows: &mut [Row],
        cache: &mut [RowCacheSlot],
        clusters: &ClusterTable,
        read: WindowRead,
        actual: MergedSlices<'_>,
        context: &str,
    ) {
        let WindowRead { detection, width } = read;
        let (oracle_refined, _) =
            Self::refresh_row_cache_and_refine_wrapped_urls(rows, cache, clusters, detection, None);
        let cut = cut_window(rows, cache, &oracle_refined, width);
        let oracle = cut.as_ref().map_or_else(
            || Self::merge_row_caches_full(cache, &oracle_refined),
            |cut| Self::merge_row_caches_full(&cut.cache, &cut.refined),
        );
        assert_eq!(
            actual,
            (
                oracle.0.as_slice(),
                oracle.1.as_slice(),
                oracle.2.as_slice(),
                oracle.3.as_slice(),
                oracle.4.as_slice()
            ),
            "incremental flatten: {context} diverged from the full-merge oracle"
        );
    }

    #[cfg(not(debug_assertions))]
    #[inline]
    const fn debug_verify_against_oracle(
        _rows: &mut [Row],
        _cache: &mut [RowCacheSlot],
        _clusters: &ClusterTable,
        _read: WindowRead,
        _actual: MergedSlices<'_>,
        _context: &str,
    ) {
    }

    /// Flatten all scrollback rows (everything before the visible window) into
    /// a linear `(Vec<TChar>, Vec<FormatTag>, Vec<usize>, Vec<usize>)` tuple
    /// using the same algorithm as [`Self::visible_as_tchars_and_tags`].
    ///
    /// Returns `(vec![], vec![], vec![], vec![])` for the alternate screen
    /// buffer, which never accumulates scrollback.
    ///
    /// No production code calls this. Tests, benchmarks and a fuzz target do,
    /// directly or through the emulator's `data_and_format_data_for_gui`.
    /// Reading text this way restores every compressed row; to read it
    /// without that, use [`Self::search_text_corpus`].
    pub fn scrollback_as_tchars_and_tags(
        &mut self,
        scroll_offset: usize,
    ) -> (Vec<TChar>, Vec<FormatTag>, Vec<usize>, Vec<usize>) {
        let (chars, tags, row_offsets, url_tag_indices, _widths) =
            self.scrollback_as_tchars_tags_widths(scroll_offset);
        (chars, tags, row_offsets, url_tag_indices)
    }

    /// Like [`Self::scrollback_as_tchars_and_tags`] but also returns the
    /// per-entry column spans: `widths[i]` is the number of columns
    /// `chars[i]` occupies (1 or 2), and `0` at each `TChar::NewLine`.
    ///
    /// Returns five empty vectors for the alternate screen buffer and when no
    /// scrollback exists.
    ///
    /// Called by the method above, and otherwise only by tests and fuzz
    /// targets: with [`Self::visible_as_tchars_tags_widths_full_merge`] it is
    /// the reference for [`Self::search_text_corpus`].
    pub fn scrollback_as_tchars_tags_widths(&mut self, scroll_offset: usize) -> FlattenVectors {
        // Alternate buffer has no scrollback.
        if self.kind == BufferType::Alternate {
            return (vec![], vec![], vec![], vec![], vec![]);
        }

        let visible_start = self.visible_window_start(scroll_offset);

        if visible_start == 0 {
            // No scrollback rows exist yet.
            return (vec![], vec![], vec![], vec![], vec![]);
        }

        // Restore any deep-cold compressed rows in this range
        // back to real (`Compact`) content before flattening. This
        // is the decompress-on-read seam — the visible window (never
        // reached here) never needs it.
        self.ensure_decompressed(0..visible_start);

        let detection = self.url_detection;
        let (rows, cache, _) = self.rows.split_mut();
        let (chars, tags, row_offsets, url_tag_indices, widths) =
            Self::rows_as_tchars_and_tags_cached(
                &mut rows[..visible_start],
                &mut cache[..visible_start],
                &self.clusters,
                detection,
            );

        // This reads cold scrollback history in bulk.
        // `rows_as_tchars_and_tags_cached` just built (or reused) a
        // `RowCacheEntry` per row, and reading a compact row's cells along
        // the way (in `flatten_row`) also warmed its `OnceCell` decompaction
        // memo — so every compact row now momentarily holds three
        // representations at once (its `CompactRow`, the memoized
        // `Vec<Cell>`, and the `RowCacheEntry`). Cold scrollback rows are
        // rarely re-read, so we drop the two larger, cheaply-rebuildable
        // copies here and keep only the small `CompactRow`. The next
        // scrollback flatten rebuilds an identical `RowCacheEntry` from the
        // `CompactRow` (`entry.is_none()` forces a rebuild in Step 1 of
        // `rows_as_tchars_and_tags_cached`), so output is unaffected — only
        // resident memory changes.
        //
        // Visible rows are never in this slice (`..visible_start` excludes
        // them), so their cache is untouched: they re-render every frame and
        // must stay warm.
        for (row, entry) in rows[..visible_start]
            .iter_mut()
            .zip(cache[..visible_start].iter_mut())
        {
            if row.is_compact() {
                *entry = None;
                row.release_decompacted_cache();
            }
        }

        (chars, tags, row_offsets, url_tag_indices, widths)
    }

    /// Shared helper: flatten a slice of [`Row`]s into `(Vec<TChar>,
    /// Vec<FormatTag>, Vec<usize>)`, using a per-row cache to skip rows that
    /// have not changed since the last snapshot.
    ///
    /// For each row:
    /// - If `row.dirty` or the cache entry is `None`, flatten the row, populate
    ///   the cache entry, and call `row.mark_clean()`.
    /// - Otherwise reuse the cached per-row `RowCacheEntry` directly.
    ///
    /// Per-row tag offsets are stored relative to each row's own character
    /// slice (starting at 0).  The merge step below re-computes global offsets
    /// each time, so the cache never stores stale absolute positions.
    ///
    /// `detection` controls whether the per-row byte buffer and auto-URL
    /// detection are populated at flatten time. When disabled, `bytes`,
    /// `byte_to_char`, and `auto_urls` on each cache entry are empty.
    ///
    /// At merge time, any `AutoUrlRange` whose covered character range does
    /// not already carry a `FormatTag.url` is spliced into the merged tag
    /// stream: covering tags are split into (pre, overlap-with-url, post)
    /// segments. OSC 8 links always win over auto-detected ones.
    ///
    /// The returned tuple contains:
    /// - `Vec<TChar>` — flat character data
    /// - `Vec<FormatTag>` — merged format tags with global offsets
    /// - `Vec<usize>` — row offsets (`row_offsets[r]` is the flat index where
    ///   row `r` begins)
    /// - `Vec<usize>` — URL tag indices (indices into the tags vec where
    ///   `url.is_some()`)
    fn rows_as_tchars_and_tags_cached(
        rows: &mut [Row],
        cache: &mut [RowCacheSlot],
        clusters: &ClusterTable,
        detection: UrlDetection,
    ) -> FlattenVectors {
        // ── Step 1 (+ 1.5): ensure every row has an up-to-date cache entry,
        // and fix up auto-detected URLs that wrap across rows. See
        // `refresh_row_cache_and_refine_wrapped_urls`'s doc comment. This
        // (full, uncached-merge) path never needs the incremental merge
        // boundary, so the merge floor is discarded. `previous = None`:
        // there is no merge cache here for a skipped group's rows to ever be
        // reused from (see that parameter's doc comment), so
        // redetection gating must stay disabled — every group with URL
        // signal is always redetected, matching the pre-Part-C behavior.
        let (refined_auto_urls, _merge_floor) =
            Self::refresh_row_cache_and_refine_wrapped_urls(rows, cache, clusters, detection, None);

        // ── Step 2: merge per-row results into the global flat vectors. This
        // is a pure function of `(cache, refined_auto_urls)` — see
        // `merge_row_caches_full`'s doc comment.
        Self::merge_row_caches_full(cache, &refined_auto_urls)
    }

    /// Step 2 of [`Self::rows_as_tchars_and_tags_cached`] (the **full**
    /// merge): merge every row's cached flat representation into one global
    /// `(chars, tags, row_offsets, url_tag_indices)` tuple, from scratch.
    ///
    /// This is a **pure function** of `(cache, refined_auto_urls)` — it does
    /// not read `rows` or any other `Buffer` state. Thin wrapper around
    /// [`Self::merge_rows_range`] seeded with empty accumulators starting at
    /// row 0 (i.e. "merge the whole window"), plus the trailing-tag-end
    /// fixup and `url_tag_indices` computation that both the full merge and
    /// the incremental merge need at the end.
    ///
    /// Serves as the correctness oracle a future (and now present, see
    /// [`Buffer::visible_as_tchars_and_tags_extended`]) incremental merge
    /// path is checked against: both take the same cache + refined-URL
    /// inputs and must produce byte-identical output.
    ///
    /// `cache.len()` is the number of rows being merged; every entry is
    /// expected to be `Some` (Step 1 populates every entry unconditionally).
    /// A `None` entry contributes no characters or tags for that row (only
    /// the `NewLine` separator, if any), rather than panicking — this
    /// function never assumes its precondition holds.
    fn merge_row_caches_full(
        cache: &[RowCacheSlot],
        refined_auto_urls: &[(usize, Vec<AutoUrlRange>)],
    ) -> FlattenVectors {
        let mut chars: Vec<TChar> = Vec::new();
        let mut widths: Vec<u8> = Vec::new();
        let mut tags: Vec<FormatTag> = Vec::new();
        let mut row_offsets: Vec<usize> = Vec::with_capacity(cache.len());

        Self::merge_rows_range(
            cache,
            refined_auto_urls,
            0,
            &mut chars,
            &mut widths,
            &mut tags,
            &mut row_offsets,
        );

        Self::finish_merge(&chars, &mut tags);

        let url_tag_indices = Self::collect_url_tag_indices(&tags);
        (chars, tags, row_offsets, url_tag_indices, widths)
    }

    /// Merge rows `[start_row, cache.len())` (window-relative indices) onto
    /// the END of the given `chars`/`widths`/`tags`/`row_offsets` accumulators.
    ///
    /// This is the per-row loop body shared by both [`Self::merge_row_caches_full`]
    /// (called with `start_row = 0` and empty accumulators) and the
    /// incremental fast path in
    /// [`Buffer::visible_as_tchars_and_tags_extended`] (called with
    /// `start_row = boundary` and accumulators pre-seeded with a reused
    /// prefix). Same rebase/coalesce/`NewLine`/splice logic either way —
    /// seeding `tags` with a clamped prefix tail before calling this
    /// reproduces the correct coalescing seam automatically, because the
    /// very first thing this loop does for `start_row` is compare against
    /// `tags.last_mut()` (whatever the caller seeded) exactly like it would
    /// against the previous row's tags in a full merge.
    ///
    /// Does **not** apply the trailing-tag-end fixup or compute
    /// `url_tag_indices` — callers that need those (both current callers do)
    /// call [`Self::finish_merge`] / [`Self::collect_url_tag_indices`]
    /// afterward, since a truly partial (mid-window) call would not want
    /// those applied prematurely.
    ///
    /// `cache` is always the **whole** window slice (not pre-sliced to
    /// `[start_row..]`) so that `row_idx` here matches the window-relative
    /// indices `refined_auto_urls` and `row_offsets` are keyed on.
    fn merge_rows_range(
        cache: &[RowCacheSlot],
        refined_auto_urls: &[(usize, Vec<AutoUrlRange>)],
        start_row: usize,
        chars: &mut Vec<TChar>,
        widths: &mut Vec<u8>,
        tags: &mut Vec<FormatTag>,
        row_offsets: &mut Vec<usize>,
    ) {
        let row_count = cache.len();
        // The rows' characters and one separator per row, so the vectors are
        // sized once instead of doubling as the rows are appended.
        let incoming: usize = cache
            .iter()
            .skip(start_row)
            .flatten()
            .map(|entry| entry.chars.len().saturating_add(1))
            .sum();
        chars.reserve(incoming);
        widths.reserve(incoming);
        row_offsets.reserve(row_count.saturating_sub(start_row));
        // Whether the row merged just before holds a block, which keeps the
        // first tag of the next row from joining the block's.
        let mut after_blocks = start_row
            .checked_sub(1)
            .and_then(|previous| cache.get(previous))
            .and_then(|slot| slot.as_ref())
            .is_some_and(|entry| entry.multicells.is_some());
        let mut refined_cursor = 0usize;
        // Advance the cursor past any refined entries whose row_idx is
        // before `start_row`, so a partial merge (start_row > 0) begins
        // looking at the correct position instead of re-scanning entries
        // that can never apply to the rows this call will actually visit.
        while refined_auto_urls
            .get(refined_cursor)
            .is_some_and(|(idx, _)| *idx < start_row)
        {
            refined_cursor += 1;
        }

        for (row_idx, entry) in cache.iter().enumerate().skip(start_row) {
            // Step 1 populated every entry unconditionally, so `None` cannot
            // occur here.  We use `if let` to satisfy the no-unwrap/expect rule;
            // the `else` branch is unreachable in practice.
            if let Some(row_entry) = entry.as_ref() {
                let global_offset = chars.len();

                // Record the flat index where this row begins.
                row_offsets.push(global_offset);

                // Rebase per-row tags into the global index space, then splice
                // any auto-detected URL ranges on top. Splicing is done in
                // row-local character space first (cheap) and the result is
                // then rebased. Prefer the Step 1.5 group-corrected ranges
                // (whole-URL text, wrap-boundary-safe) when present — `refined_auto_urls`
                // is sorted by `row_idx`, so a single forward cursor finds the
                // match (if any) in amortised O(1).
                while refined_auto_urls
                    .get(refined_cursor)
                    .is_some_and(|(idx, _)| *idx < row_idx)
                {
                    refined_cursor += 1;
                }
                let row_auto_urls = match refined_auto_urls.get(refined_cursor) {
                    Some((idx, ranges)) if *idx == row_idx => ranges.as_slice(),
                    _ => &row_entry.auto_urls[..],
                };
                let spliced = splice_auto_urls(&row_entry.tags, row_auto_urls);
                // A block is its own run, so the tags of a row that holds one
                // (and the first tag of the row after it) are kept apart.
                let blocks = row_entry.multicells.as_deref();
                let join = if blocks.is_some() || after_blocks {
                    TagJoin::Apart
                } else {
                    TagJoin::Allowed
                };
                after_blocks = blocks.is_some();

                // Append this row's characters, adjusting tag offsets.
                append_row_tags(tags, &spliced, global_offset, join);

                chars.extend_from_slice(&row_entry.chars);
                // One column per entry, then the wide heads marked.
                let span_start = widths.len();
                widths.resize(span_start + row_entry.chars.len(), 1);
                for &head in &row_entry.wide_heads {
                    if let Some(span) = widths.get_mut(span_start + head) {
                        *span = 2;
                    }
                }
                // A block's entry spans the columns of the block on this row.
                if let Some(blocks) = blocks {
                    for slice in &blocks.slices {
                        if let Some(span) = widths.get_mut(span_start + slice.char_idx) {
                            *span = slice.columns;
                        }
                    }
                }
            }

            // Append a NewLine separator after every row except the last.
            let is_last_row = row_idx + 1 == row_count;
            if !is_last_row {
                let byte_pos = chars.len();
                chars.push(TChar::NewLine);
                widths.push(0);
                if let Some(last) = tags.last_mut() {
                    if last.end == byte_pos {
                        last.end += 1;
                    } else {
                        tags.push(FormatTag {
                            start: byte_pos,
                            end: byte_pos + 1,
                            ..FormatTag::default()
                        });
                    }
                } else {
                    tags.push(FormatTag {
                        start: byte_pos,
                        end: byte_pos + 1,
                        ..FormatTag::default()
                    });
                }
            }
        }
    }

    /// Shared trailing fixup applied once after all rows have been merged
    /// (by either [`Self::merge_row_caches_full`] or the incremental fast
    /// path): guarantee at least one tag exists, and that the final tag's
    /// `end` reaches exactly `chars.len()`.
    fn finish_merge(chars: &[TChar], tags: &mut Vec<FormatTag>) {
        if tags.is_empty() {
            tags.push(FormatTag {
                start: 0,
                end: if chars.is_empty() {
                    usize::MAX
                } else {
                    chars.len()
                },
                ..FormatTag::default()
            });
        } else if let Some(last) = tags.last_mut() {
            last.end = chars.len();
        }
    }

    /// Build the reused prefix (`chars`, `widths`, `tags`, `row_offsets`) the
    /// incremental fast path in
    /// [`Self::rows_as_tchars_and_tags_incremental`] seeds
    /// [`Self::merge_rows_range`] with: everything from `cached` up to
    /// (window-relative) row `boundary`, exclusive.
    ///
    /// `chars`/`widths`/`row_offsets` are plain prefix slices. `tags` needs care at
    /// the cut point `cached.row_offsets[boundary]`: tags are sorted and
    /// non-overlapping, so this keeps every tag with `end <= cut` verbatim,
    /// clamps the one tag that straddles `cut` (if any) to `end = cut`, and
    /// drops everything from the first tag with `start >= cut` onward.
    fn build_reused_prefix(
        cached: &MergeCache,
        boundary: usize,
    ) -> (Vec<TChar>, Vec<u8>, Vec<FormatTag>, Vec<usize>) {
        let cut = cached.row_offsets[boundary];

        // The merge appends the rebuilt rows after this prefix, and the result
        // is about as long as the merge it replaces, so size for that now
        // rather than growing the vectors again while merging.
        let mut chars: Vec<TChar> = Vec::with_capacity(cached.chars.len());
        chars.extend_from_slice(&cached.chars[..cut]);
        let mut widths: Vec<u8> = Vec::with_capacity(cached.widths.len());
        widths.extend_from_slice(&cached.widths[..cut]);
        let mut row_offsets: Vec<usize> = Vec::with_capacity(cached.row_offsets.len());
        row_offsets.extend_from_slice(&cached.row_offsets[..boundary]);
        let mut tags: Vec<FormatTag> = Vec::with_capacity(cached.tags.len());
        for tag in cached.tags.iter() {
            if tag.start >= cut {
                // Tags are sorted and non-overlapping: once start >= cut,
                // nothing further can start before cut either.
                break;
            }
            if tag.end <= cut {
                tags.push(tag.clone());
            } else {
                // Straddles the cut: clamp the reused copy to the prefix.
                let mut clamped = tag.clone();
                clamped.end = cut;
                tags.push(clamped);
                break;
            }
        }

        (chars, widths, tags, row_offsets)
    }

    /// Step 1 (+ 1.5) of [`Self::rows_as_tchars_and_tags_cached`]: ensure
    /// every row has an up-to-date [`RowCacheEntry`], and fix up
    /// auto-detected URLs that wrap across rows, in one pass over `rows`.
    ///
    /// [`Self::flatten_row`] detects URLs using only that row's own bytes, so
    /// a URL that DECAWM soft-wraps across two or more physical rows is seen
    /// as several independent, truncated matches. This pass finds contiguous
    /// runs of rows joined by `RowJoin::ContinueLogicalLine` (soft-wrap
    /// continuations of one logical line) and, only when the run actually
    /// contains URL-looking content, re-runs URL detection on the rows'
    /// concatenated bytes via [`redetect_urls_for_group`] so wrap boundaries
    /// stop being treated as the end of the URL (both for truncation and for
    /// the trailing sentence-punctuation heuristic in
    /// `url_detect::trim_trailing`, which otherwise misfires when a wrap
    /// boundary lands right before stripped punctuation).
    ///
    /// The grouping scan is fused into the same loop that rebuilds dirty row
    /// caches — rather than a second full pass over `rows` — so the common
    /// case (nothing wraps, or a wrap has no URL content) costs only a few
    /// extra cheap comparisons per row instead of a whole extra traversal.
    ///
    /// Returns a **sparse** list of `(row_idx, ranges)` pairs, sorted by
    /// ascending `row_idx`, covering only rows whose `auto_urls` were
    /// replaced by a group-level redetection. A row not present means "no
    /// change; use the row's own cached `auto_urls`". It stays empty (no heap
    /// allocation) whenever no row needed correction — the overwhelmingly
    /// common case.
    ///
    /// Also returns the **merge floor**: the smallest `row_idx` (window
    /// relative) whose merged output this call may have changed relative to
    /// `previous` — `None` when nothing in the window needed rebuilding at
    /// all. [`Buffer::visible_as_tchars_and_tags_extended`] uses it as the
    /// incremental merge boundary: see its doc comment. It is the first
    /// rebuilt row (`row.dirty` was set, or its cache entry was `None` /
    /// stale), pulled back to the start of that row's logical-line group
    /// when URL refinement could reach across the boundary; see below.
    ///
    /// ## Gating group redetection, and the merge floor
    ///
    /// `previous` is `Some` **only** when the caller is about to reuse rows
    /// from a previous, still-valid, already-merged result (i.e. the
    /// incremental fast path in `visible_as_tchars_and_tags_extended`, and
    /// only once it has confirmed `MergeCache::fp` still matches). Every
    /// other caller — [`Self::rows_as_tchars_and_tags_cached`] (used by the
    /// scrollback path, which has no merge cache at all) and any debug-only
    /// oracle recomputation — must pass `None`, which disables gating
    /// entirely: every group with URL signal is always redetected (the
    /// original Pass A behavior). Without a previous merge to fall back on,
    /// skipping redetection for a clean-but-never-refined group would
    /// permanently bake the group's raw, wrap-truncated per-row `auto_urls`
    /// into the merge output instead of the correct wrap-boundary-safe URL,
    /// since nothing else will ever re-derive it.
    ///
    /// With a `previous` merge, everything strictly before the merge floor
    /// is copied from it verbatim and everything at or after the floor is
    /// re-merged from the rows' cache entries plus this sparse refined list.
    /// That is only correct when the copied prefix is exactly what a from-
    /// scratch merge would produce for those rows, which a URL refinement
    /// (a group's URLs depend on **all** of the group's rows, and on which
    /// rows are in the group at all) can falsify in two ways. Both caused
    /// incremental/oracle divergence:
    ///
    /// 1. **A clean group lying after the first rebuilt row.** It is
    ///    re-merged from its cache entries, which hold only the single-row
    ///    (wrap-truncated) `auto_urls`, so it must be redetected. A group is
    ///    therefore skipped only when it ends at or before the merge floor
    ///    (`merge_floor >= group_end`), i.e. it is wholly in the copied
    ///    prefix. (An earlier formulation only required the group *itself*
    ///    to contain a rebuilt row, which let a clean group below an edited
    ///    line silently lose its wrapped-URL refinement.)
    /// 2. **A rebuilt row changes the refinement of rows before it.** The
    ///    previous merge refined the group *as it was*, including the
    ///    rebuilt row's old content and old `join`. If the rebuilt row is a
    ///    soft-wrap continuation, the rows of its group before it were
    ///    refined together with it, so the floor is pulled back to the
    ///    group's first row (whether or not the group has URL signal now:
    ///    the signal may have lived in the rebuilt row's *old* content).
    ///    If the rebuilt row instead starts a new logical line, the group
    ///    ending just before it may previously have continued into it; that
    ///    group's floor is pulled back to its first row when it spans more
    ///    than one row, or, for a single-row group, when `previous` has a
    ///    URL tag reaching the rebuilt row's start (a URL ran across that
    ///    boundary) or when the row has links of its own (the line may have
    ///    been too long to search, or its URL too long to link, which hid
    ///    them).
    ///    This keeps the common case — the rebuilt row follows an ordinary
    ///    unwrapped line — at a floor of exactly the first rebuilt row.
    ///
    /// Pulling the floor back never costs more than the logical line's
    /// rows, which the tail merge walks anyway once any of them is dirty.
    fn refresh_row_cache_and_refine_wrapped_urls(
        rows: &mut [Row],
        cache: &mut [RowCacheSlot],
        clusters: &ClusterTable,
        detection: UrlDetection,
        previous: Option<MergedWindow<'_>>,
    ) -> (Vec<(usize, Vec<AutoUrlRange>)>, Option<usize>) {
        let row_count = rows.len();
        let mut refined_auto_urls: Vec<(usize, Vec<AutoUrlRange>)> = Vec::new();
        let mut group_start = 0usize;
        let mut group_has_url_signal = false;
        let mut merge_floor: Option<usize> = None;

        // A group `[start, end)` is redetected when it has more than one row
        // and some URL signal, unless the previous merge's copy of it can be
        // trusted: that is, `previous` exists and the group ends at or
        // before the merge floor (or no row has been rebuilt at all).
        let must_redetect = |floor: Option<usize>, group_end: usize| match previous {
            None => true,
            Some(_) => floor.is_some_and(|f| f < group_end),
        };

        for row_idx in 0..row_count {
            // Invalidate cache entries that were built with a different
            // `detection` mode than the one currently in effect. When
            // detection is enabled the row must have been searched; when disabled the
            // cache entry may still have them but that is harmless — we keep
            // the entry in that case.
            let rebuilt_this_row = {
                let row = &mut rows[row_idx];
                let needs_rebuild = row.dirty
                    || cache[row_idx].is_none()
                    || (detection == UrlDetection::Enabled
                        && cache[row_idx]
                            .as_ref()
                            .is_some_and(|e| e.url_scan == RowUrlScan::Off));
                if needs_rebuild {
                    cache[row_idx] = Some(Box::new(Self::flatten_row(row, clusters, detection)));
                    row.mark_clean();
                }
                needs_rebuild
            };

            let continues_group =
                row_idx != 0 && rows[row_idx].join == RowJoin::ContinueLogicalLine;

            if rebuilt_this_row && merge_floor.is_none() {
                // `group_start` still names the group *before* this row when
                // this row starts a new one — it is only advanced below.
                let previous_group_may_have_continued = row_idx > 0
                    && (row_idx - group_start > 1
                        || previous.is_some_and(|prev| prev.url_tag_reaches_row_start(row_idx))
                        || cache[row_idx - 1]
                            .as_ref()
                            .is_some_and(|entry| !entry.auto_urls.is_empty()));
                let floor = if detection == UrlDetection::Enabled
                    && (continues_group || previous_group_may_have_continued)
                {
                    group_start
                } else {
                    row_idx
                };
                merge_floor = Some(floor);
            }

            if detection == UrlDetection::Disabled {
                continue;
            }

            // A new logical-line group starts at row 0, or wherever a row is
            // not a soft-wrap continuation of the previous one. Runs of
            // `RowJoin::ContinueLogicalLine` rows are one DECAWM-wrapped
            // logical line; see `redetect_urls_for_group`'s doc comment.
            if !continues_group {
                if row_idx - group_start > 1
                    && group_has_url_signal
                    && must_redetect(merge_floor, row_idx)
                {
                    redetect_urls_for_group(cache, group_start, row_idx, &mut refined_auto_urls);
                }
                group_start = row_idx;
                group_has_url_signal = false;
            }
            // Two independent signals that this row might be part of a
            // wrapped URL:
            //
            // 1. A match whose raw (pre-trim) end reached this row's raw
            //    byte end — a URL that ends naturally mid-row (the common
            //    case: followed by whitespace or more prose) can never be
            //    split by a wrap. Only the last match in a row can possibly
            //    reach the row's end (matches are found in increasing
            //    order), so checking `.last()` suffices.
            // 2. The row's tail looks like a *partial* scheme prefix (e.g.
            //    "see htt"), meaning the wrap split the scheme itself — in
            //    that case `find_urls_bytes` found no match at all on this
            //    row, so signal 1 alone would miss it entirely (not just
            //    truncate it).
            //
            // A row too long to search is a signal as well: the line then has
            // no links at all, which `redetect_urls_for_group` decides.
            if let Some(entry) = cache[row_idx].as_ref() {
                let touches_end = entry.auto_urls.last().is_some_and(|r| r.touches_row_end);
                if touches_end
                    || matches!(
                        entry.url_scan,
                        RowUrlScan::SchemeMayWrap | RowUrlScan::TooLong
                    )
                {
                    group_has_url_signal = true;
                }
            }
        }
        // Finalize the last group (the loop above only finalizes a group
        // once it sees the *next* group start).
        if detection == UrlDetection::Enabled
            && row_count - group_start > 1
            && group_has_url_signal
            && must_redetect(merge_floor, row_count)
        {
            redetect_urls_for_group(cache, group_start, row_count, &mut refined_auto_urls);
        }

        (refined_auto_urls, merge_floor)
    }

    /// Collect the indices of tags in `tags` that carry a URL.
    ///
    /// This is a cheap post-pass over the already-built tag vector — typically
    /// O(tags) where tags is small.  The result enables the GUI to iterate
    /// only URL-bearing tags instead of scanning all tags during hover
    /// detection.
    fn collect_url_tag_indices(tags: &[FormatTag]) -> Vec<usize> {
        tags.iter()
            .enumerate()
            .filter_map(|(i, tag)| tag.url.as_ref().map(|_| i))
            .collect()
    }

    /// Flatten a single [`Row`] into a [`RowCacheEntry`].
    ///
    /// Tag offsets are **row-relative** (start at 0 for the first character in
    /// this row).  The caller is responsible for re-basing them into global
    /// offsets when merging multiple rows.
    ///
    /// When `detection` is enabled, also builds the UTF-8 byte buffer and
    /// the byte→char map in the same cell loop, and runs
    /// [`url_detect::find_urls_bytes`] to populate `auto_urls`.
    fn flatten_row(row: &Row, clusters: &ClusterTable, detection: UrlDetection) -> RowCacheEntry {
        // At most one entry per stored cell, so `chars` does not reallocate
        // while the row is walked.
        let cell_count = row.characters().len();
        let mut chars: Vec<TChar> = Vec::with_capacity(cell_count);
        let mut wide_heads: Vec<usize> = Vec::new();
        let mut tags: Vec<FormatTag> = Vec::new();
        let mut url_text = RowUrlText::new(detection, cell_count);
        let mut placeholder_cells: Vec<PlaceholderCell<'_>> = Vec::new();

        // The flatten of one cell, in the walk below. Written once and used by
        // both walks so the row that never held a block keeps its loop exactly.
        macro_rules! flatten_cell {
            ($col:ident, $cell:ident, $text:expr) => {{
                let (col, cell) = ($col, $cell);
                let char_idx = chars.len();
                let tc = $text;
                chars.push(tc);
                if is_placeholder_cell(&tc, clusters) {
                    placeholder_cells.push((col, tc, cell.tag()));
                }
                if cell.is_head() {
                    wide_heads.push(char_idx);
                }

                // Build the byte mirror in the same pass when auto-detect is on.
                if url_text.scan == RowUrlScan::Searched {
                    url_text.push(tc.as_bytes_with(clusters), char_idx);
                }

                let cell_tag = cell.tag();
                match tags.last_mut() {
                    Some(last) if last.end == char_idx && tags_same_format(last, cell_tag) => {
                        last.end += 1;
                    }
                    _ => tags.push(FormatTag {
                        start: char_idx,
                        end: char_idx + 1,
                        colors: cell_tag.colors,
                        attributes: cell_tag.attributes,
                        url: cell_tag.url.clone(),
                    }),
                }
            }};
        }

        // The block slices of the row: a row that never held a block has none
        // and does no work for them.
        let multicells = if row.blocks() == RowBlocks::Absent {
            for (col, cell) in row.characters().iter().enumerate() {
                // Skip wide-glyph continuation cells.
                if cell.is_continuation() {
                    continue;
                }
                flatten_cell!(col, cell, *cell.tchar());
            }
            None
        } else {
            let mut multicells: Vec<RowMulticell> = Vec::new();
            for (col, cell) in row.characters().iter().enumerate() {
                // Skip wide-glyph continuation cells.
                if cell.is_continuation() {
                    continue;
                }
                let Some(geometry) = cell.multicell() else {
                    flatten_cell!(col, cell, *cell.tchar());
                    continue;
                };
                // A block is one entry per row, at its `dx == 0` cell: its
                // text on the top row, where search and URL detection read it
                // once, and a space on every lower row, which keeps the text
                // after the block at the right column without repeating it.
                if geometry.dx() != 0 {
                    continue;
                }
                multicells.push(RowMulticell::of(chars.len(), col, geometry, *cell.tchar()));
                flatten_cell!(col, cell, block_entry_text(geometry, *cell.tchar()));
            }
            // A block is its own run: a format tag never spans a block and
            // its neighbour.
            split_tags_around(&mut tags, &multicells);
            RowMulticells::of(multicells)
        };

        // Guarantee at least one tag even for an empty row.
        if tags.is_empty() {
            tags.push(FormatTag {
                start: 0,
                end: 0,
                ..FormatTag::default()
            });
        }

        let auto_urls = url_text.search();
        let RowUrlText {
            bytes,
            byte_to_char,
            scan: url_scan,
        } = url_text;

        RowCacheEntry {
            chars,
            wide_heads: wide_heads.into_boxed_slice(),
            tags,
            bytes,
            byte_to_char,
            auto_urls,
            url_scan,
            line_width: row.line_width,
            graphics: RowGraphics::of(resolve_placeholder_cells(&placeholder_cells, clusters)),
            multicells,
        }
    }

    /// Return `true` when the alternate screen is currently active.
    #[must_use]
    pub const fn is_alternate_screen(&self) -> bool {
        matches!(self.kind, BufferType::Alternate)
    }

    /// Return `true` when a cursor has been saved via DECSC (ESC 7 / `\x1b[?1048h`).
    #[must_use]
    pub const fn has_saved_cursor(&self) -> bool {
        self.saved_cursor.is_some()
    }

    /// The table that resolves this buffer's `TChar::Cluster` cells to text.
    #[must_use]
    pub const fn clusters(&self) -> &ClusterTable {
        &self.clusters
    }

    /// Mutable access to the cluster table, for interning the clusters of
    /// text about to be written.
    pub const fn clusters_mut(&mut self) -> &mut ClusterTable {
        &mut self.clusters
    }

    /// Return the terminal width (columns).
    #[must_use]
    pub const fn terminal_width(&self) -> usize {
        self.width
    }

    /// Return the terminal height (rows).
    #[must_use]
    pub const fn terminal_height(&self) -> usize {
        self.height
    }

    /// Resolve a logical row range to retained indices for text extraction.
    ///
    /// `start_row` / `end_row` are stable [`RowNumber`]s, so a
    /// selection taken before an eviction still names the same text after it.
    ///
    /// - A `start_row` that has been evicted (below [`Self::row_base`]) clamps
    ///   to the oldest retained row and is reported as
    ///   [`ExtractStart::ClampedToOldest`], so the caller can begin that row at
    ///   column `0` rather than at a column that belonged to vanished text.
    /// - An `end_row` past the last retained row clamps to the last row and is
    ///   reported as [`ExtractEnd::ClampedToNewest`], so a linear extraction
    ///   runs to the end of that row rather than stopping at a column that
    ///   belonged to a row that does not exist yet (a young terminal's window
    ///   is taller than its text, so Select All ends past the last row).
    /// - `None` when nothing is extractable: either endpoint lies in the other
    ///   screen's row namespace, `start_row` is past the last retained row, or
    ///   `end_row` has itself been evicted (the whole range is gone).
    fn resolve_extract_range(
        &self,
        start_row: RowNumber,
        end_row: RowNumber,
    ) -> Option<ExtractRange> {
        let base = self.row_base();
        if start_row.is_alternate() != base.is_alternate()
            || end_row.is_alternate() != base.is_alternate()
        {
            return None;
        }
        let len = self.rows.len();
        // Both rows share `base`'s namespace, so plain ordering against `base`
        // is meaningful: a row below it has been evicted.
        let last = len.checked_sub(1)?;
        let end_index = end_row.rows_after(base)?;
        let (end, end_edge) = if end_index > last {
            (last, ExtractEnd::ClampedToNewest)
        } else {
            (end_index, ExtractEnd::Exact)
        };
        let (start, start_edge) = if start_row < base {
            (0, ExtractStart::ClampedToOldest)
        } else {
            (start_row.rows_after(base)?, ExtractStart::Exact)
        };
        if start >= len {
            return None;
        }
        Some(ExtractRange {
            start,
            end,
            start_edge,
            end_edge,
        })
    }

    /// Extract the text content of a selection range from the buffer.
    ///
    /// Rows are stable logical [`RowNumber`]s (the same numbering as
    /// [`Self::row_base`]), so a range stays attached to its text when rows
    /// are evicted from the front. A `start_row` that has been evicted clamps
    /// to the oldest retained row, beginning at column `0`; a range whose
    /// `end_row` has been evicted yields an empty string. Columns are 0-indexed
    /// cell positions. The range is inclusive on both ends:
    /// `[start_row, start_col]` through `[end_row, end_col]`.
    ///
    /// Only a hard line end produces a newline. When a row is a soft-wrap
    /// continuation of the row before it ([`RowJoin::ContinueLogicalLine`]),
    /// nothing is emitted between the two, so a wrapped line copies as one
    /// line, as xterm, kitty and `WezTerm` do. Trailing whitespace is trimmed
    /// only at a hard line end (the last row of a logical line, or the end of
    /// the range): blanks at the end of a row that continues onto the next
    /// are real content and are kept, and a wrapping row whose stored cells stop
    /// short of the wrap column (its tail was erased) is padded with spaces
    /// there, within the selection. A wide glyph that did not fit at the end
    /// of a row and wrapped to the next leaves no padding cell behind (the row
    /// is stored one column short), and no space is added for it.
    ///
    /// The join flag is a plain field of the row, kept when its cells are
    /// compacted or moved into a compressed block, so it is read the same way
    /// for live, compacted and compressed rows.
    ///
    /// A range that covers any cell of a text sizing block copies the whole
    /// block's text, once, where the range first reaches it (at the block's
    /// top-left cell when that cell is in the range); the block's other cells
    /// add nothing. A block copies nothing unless every row from its top down
    /// to the row where the range reaches it is still there, so a block whose
    /// top row was evicted copies nothing.
    #[must_use]
    pub fn extract_text(
        &self,
        start_row: RowNumber,
        start_col: usize,
        end_row: RowNumber,
        end_col: usize,
    ) -> String {
        // Copying only reads: a row in a compressed block is not restored. One
        // reader serves the whole walk, so each block is decompressed once.
        let mut reader = RowReader::new(self);
        self.extract_text_with(
            &mut reader,
            (start_row, start_col),
            (end_row, end_col),
            usize::MAX,
            &mut 0,
        )
        .unwrap_or_default()
    }

    /// [`Self::extract_text`] without decompressing anything: `None` if it
    /// would read a row held in a compressed block, which includes the top row
    /// of a text sizing block that reaches down into the range. `None` too once
    /// the rows hold more than `max_bytes` bytes, counted before a row's
    /// trailing blanks are trimmed. Nothing past the cell that decides either
    /// is read.
    ///
    /// With it, the bytes of text built, which is what the call cost whether or
    /// not there is a text: at most `max_bytes` and one cell's more.
    #[must_use]
    pub fn extract_text_unpacked(
        &self,
        start_row: RowNumber,
        start_col: usize,
        end_row: RowNumber,
        end_col: usize,
        max_bytes: usize,
    ) -> (Option<String>, usize) {
        let mut reader = RowReader::refusing_packed(self);
        let mut built = 0;
        let text = self.extract_text_with(
            &mut reader,
            (start_row, start_col),
            (end_row, end_col),
            max_bytes,
            &mut built,
        );
        (text, built)
    }

    /// The walk behind [`Self::extract_text`] and
    /// [`Self::extract_text_unpacked`], reading rows through `reader`.
    fn extract_text_with(
        &self,
        reader: &mut RowReader<'_>,
        (start_row, start_col): (RowNumber, usize),
        (end_row, end_col): (RowNumber, usize),
        max_bytes: usize,
        built: &mut usize,
    ) -> Option<String> {
        let Some(range) = self.resolve_extract_range(start_row, end_row) else {
            return Some(String::new());
        };
        let (start_row, end_row) = (range.start, range.end);
        let start_col = match range.start_edge {
            ExtractStart::Exact => start_col,
            ExtractStart::ClampedToOldest => 0,
        };

        let mut result = String::new();
        let mut copied_blocks = CopiedBlocks::new();

        for row_idx in start_row..=end_row {
            let cells = reader.cells(row_idx);

            let col_begin = if row_idx == start_row { start_col } else { 0 };
            let col_end = if row_idx == end_row {
                match range.end_edge {
                    ExtractEnd::Exact => end_col,
                    ExtractEnd::ClampedToNewest => cells.len().saturating_sub(1),
                }
            } else {
                cells.len().saturating_sub(1)
            };

            // One cell can hold kilobytes, so the limit is applied cell by
            // cell.
            let selected = SelectedCells {
                row_idx,
                col_begin,
                col_end,
                most_bytes: max_bytes.saturating_sub(result.len()),
            };
            let mut row_text = String::new();
            self.write_selected_cells(reader, &mut row_text, &cells, selected, &mut copied_blocks);
            *built = built.saturating_add(row_text.len());
            if row_text.len() > selected.most_bytes {
                return None;
            }

            // Only a hard line end (the end of the range, or a row followed
            // by the start of a new logical line) trims and breaks the line.
            // A row that wraps onto the next is kept whole, padded out to the
            // wrap column where its stored cells stop short.
            if row_idx < end_row && self.row_continues_on_next(row_idx) {
                let padding = self.wrapped_row_padding(reader, row_idx, &cells, col_begin);
                row_text.extend(std::iter::repeat_n(' ', padding));
                *built = built.saturating_add(padding);
                result.push_str(&row_text);
            } else {
                result.push_str(row_text.trim_end());
                if row_idx < end_row {
                    result.push('\n');
                }
            }
            if result.len() > max_bytes || reader.refused_a_row() {
                return None;
            }
        }

        Some(result)
    }

    /// Whether the row after `row_idx` is a soft-wrap continuation of it.
    ///
    /// Reads [`Row::join`] directly: it is a field of the row itself, so it is
    /// valid even when the row's cells are compacted or live in a compressed
    /// block. A missing next row never continues.
    fn row_continues_on_next(&self, row_idx: usize) -> bool {
        self.rows
            .get(row_idx.saturating_add(1))
            .is_some_and(|next| next.join == RowJoin::ContinueLogicalLine)
    }

    /// How many blank columns to append to the copied text of row `row_idx`,
    /// which soft-wraps onto the next row.
    ///
    /// Text only wraps once the row is full, so a wrapping row fills its wrap
    /// column ([`Row::wrap_end`]). Stored cells stop short of it when trailing
    /// blanks were erased (stored rows are sparse); those columns are real
    /// blanks of the line and are copied as spaces, but only those inside the
    /// selection (`col_begin` onward; a row that wraps is never the last row of
    /// the range, so there is no end column to respect).
    ///
    /// The one other way a wrapping row is short: a wide glyph or a text sizing
    /// block did not fit in the columns left, and moved whole to the next row.
    /// That leaves columns nobody wrote and no padding cell, so the row is
    /// short by fewer columns than the next row's first entry needs and nothing
    /// is added then ([`wrap_gap_joins`]). (Such an entry never wraps while it
    /// fits, so there is no "wrapped although it fit" case.)
    fn wrapped_row_padding(
        &self,
        reader: &mut RowReader<'_>,
        row_idx: usize,
        cells: &[Cell],
        col_begin: usize,
    ) -> usize {
        let Some(row) = self.rows.get(row_idx) else {
            return 0;
        };
        let wrap_width = row.wrap_end();
        let stored = cells.len();
        if stored >= wrap_width {
            return 0;
        }
        let head = reader
            .cells(row_idx.saturating_add(1))
            .first()
            .map_or(WrappedHead::Ordinary, |cell| wrapped_head_of(cell.role()));
        if wrap_gap_joins(wrap_width - stored, head) {
            return 0;
        }
        wrap_width.saturating_sub(stored.max(col_begin))
    }

    /// Extract a rectangular block of text from the buffer.
    ///
    /// Every row from `start_row` to `end_row` (inclusive) is sampled between
    /// the same `col_min`..=`col_max` column range, where
    /// `col_min = start_col.min(end_col)` and `col_max = start_col.max(end_col)`.
    /// Rows are joined with `\n`.  Trailing whitespace is trimmed per row.
    ///
    /// Rows are logical [`RowNumber`]s with the same clamping as
    /// [`Self::extract_text`]; a block keeps its column range when its start
    /// row is clamped, because the columns of a rectangle do not belong to any
    /// one row.
    ///
    /// This is the copy behaviour for Alt+drag (block/rectangular) selections.
    /// A text sizing block that the rectangle touches anywhere is copied once,
    /// as in [`Self::extract_text`].
    #[must_use]
    pub fn extract_block_text(
        &self,
        start_row: RowNumber,
        start_col: usize,
        end_row: RowNumber,
        end_col: usize,
    ) -> String {
        let Some(range) = self.resolve_extract_range(start_row, end_row) else {
            return String::new();
        };
        let (start_row, end_row) = (range.start, range.end);
        let col_min = start_col.min(end_col);
        let col_max = start_col.max(end_col);

        let mut result = String::new();
        let mut copied_blocks = CopiedBlocks::new();
        let mut reader = RowReader::new(self);

        for row_idx in start_row..=end_row {
            let cells = reader.cells(row_idx);

            let mut row_text = String::new();
            let selected = SelectedCells {
                row_idx,
                col_begin: col_min,
                col_end: col_max,
                most_bytes: usize::MAX,
            };
            self.write_selected_cells(
                &mut reader,
                &mut row_text,
                &cells,
                selected,
                &mut copied_blocks,
            );

            let trimmed = row_text.trim_end();
            result.push_str(trimmed);

            if row_idx < end_row {
                result.push('\n');
            }
        }

        result
    }

    /// Append to `out` the text of the selected columns `(first, last)`
    /// (inclusive) of a row, whose cells are `cells`, stopping once `out` holds
    /// more than [`SelectedCells::most_bytes`].
    ///
    /// A cell of a text sizing block copies the block's text, once, where the
    /// selection first reaches the block: at its top-left cell when that cell
    /// is selected, otherwise at the first selected cell in reading order. Every
    /// other cell of the block copies nothing. `copied` names the blocks whose
    /// text an earlier row of the same selection already copied.
    fn write_selected_cells(
        &self,
        reader: &mut RowReader<'_>,
        out: &mut String,
        cells: &[Cell],
        selected: SelectedCells,
        copied: &mut CopiedBlocks,
    ) {
        use std::fmt::Write as _;

        let SelectedCells {
            row_idx,
            col_begin,
            col_end,
            most_bytes,
        } = selected;

        // A row that never held a block is copied cell by cell, as ever.
        if self.rows[row_idx].blocks() != RowBlocks::Absent {
            self.write_selected_cells_with_blocks(reader, out, cells, selected, copied);
            return;
        }
        for col in col_begin..=col_end {
            if col >= cells.len() || out.len() > most_bytes {
                break;
            }
            let cell = &cells[col];
            if cell.is_continuation() {
                continue;
            }
            let tc = cell.tchar();
            if matches!(tc, TChar::NewLine) {
                break;
            }
            write!(out, "{}", tc.display_with(&self.clusters)).unwrap_or_default();
        }
    }

    /// [`Self::write_selected_cells`] for a row that holds cells of a text
    /// sizing block, out of line so the common row does not carry it.
    #[cold]
    fn write_selected_cells_with_blocks(
        &self,
        reader: &mut RowReader<'_>,
        out: &mut String,
        cells: &[Cell],
        selected: SelectedCells,
        copied: &mut CopiedBlocks,
    ) {
        use std::fmt::Write as _;

        let SelectedCells {
            row_idx,
            col_begin,
            col_end,
            most_bytes,
        } = selected;

        for col in col_begin..=col_end {
            if out.len() > most_bytes {
                break;
            }
            let Some(cell) = cells.get(col) else {
                break;
            };
            if cell.is_continuation() {
                continue;
            }
            if let Some(geometry) = cell.multicell() {
                self.write_block_once(reader, out, cells, (row_idx, col), geometry, copied);
                continue;
            }
            let tc = cell.tchar();
            if matches!(tc, TChar::NewLine) {
                break;
            }
            write!(out, "{}", tc.display_with(&self.clusters)).unwrap_or_default();
        }
    }

    /// Append the text of the block that the cell at `at` (`(row index,
    /// column)`, with `geometry`) belongs to, unless `copied` says it was
    /// already copied, and record it there.
    ///
    /// The text lives in the block's top-left cell, and is copied only when
    /// each row from the block's top to the row of `at` holds, at the block's
    /// left column, the cell this block has there. A block that lost one of
    /// those rows copies nothing: the cell above where its top was may belong
    /// to another block. Rows below `at` are not looked at, because a block
    /// that lost only those still has its text.
    ///
    /// `cells` are the cells of the row `at` is on. No other row is read when
    /// that is the block's top row, and none is read more than once.
    fn write_block_once(
        &self,
        reader: &mut RowReader<'_>,
        out: &mut String,
        cells: &[Cell],
        at: (usize, usize),
        geometry: MulticellGeometry,
        copied: &mut CopiedBlocks,
    ) {
        use std::fmt::Write as _;

        let (row_idx, col) = at;
        let (Some(origin_row), Some(origin_col)) = (
            row_idx.checked_sub(usize::from(geometry.dy())),
            col.checked_sub(usize::from(geometry.dx())),
        ) else {
            return;
        };
        if !copied.insert((origin_row, origin_col)) {
            return;
        }
        let top_row;
        let origin_cells = if origin_row == row_idx {
            cells
        } else {
            top_row = reader.cells(origin_row);
            &top_row[..]
        };
        let holds_row = |held: &[Cell], dy: u8| {
            geometry.with_offset(0, dy).is_some_and(|expected| {
                held.get(origin_col).and_then(Cell::multicell) == Some(expected)
            })
        };
        if let Some(top_left) = origin_cells.get(origin_col)
            && holds_row(origin_cells, 0)
            && (1..=geometry.dy()).all(|dy| {
                let row = origin_row + usize::from(dy);
                if row == row_idx {
                    holds_row(cells, dy)
                } else {
                    holds_row(&reader.cells(row), dy)
                }
            })
        {
            write!(out, "{}", top_left.tchar().display_with(&self.clusters)).unwrap_or_default();
        }
    }
}

/// The part of one row that a copy takes.
#[derive(Debug, Clone, Copy)]
struct SelectedCells {
    /// Retained index of the row.
    row_idx: usize,
    /// First column taken.
    col_begin: usize,
    /// Last column taken (inclusive).
    col_end: usize,
    /// No cell is read once the row's text is longer than this.
    most_bytes: usize,
}

/// The top-left cell of a text sizing block, as `(row index, column)` in the
/// retained rows: the name of a block while one selection is copied.
type BlockOrigin = (usize, usize);

/// The blocks one selection has already copied. A set, because terminal output
/// can fill the screen and the scrollback with blocks, and a selection over
/// all of them must stay linear in their number.
type CopiedBlocks = std::collections::HashSet<BlockOrigin>;

/// How the start of an extraction range was resolved.
///
/// A named enum rather than a `bool` so the "start row was evicted" case is
/// visible at each use site.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtractStart {
    /// The start row is retained; its start column applies as given.
    Exact,
    /// The start row was evicted and clamped to the oldest retained row.
    ClampedToOldest,
}

/// How the end of an extraction range was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtractEnd {
    /// The end row is retained; its end column applies as given.
    Exact,
    /// The end row was past the last retained row and clamped to it.
    ClampedToNewest,
}

/// A logical extraction range resolved to retained indices.
#[derive(Debug, Clone, Copy)]
struct ExtractRange {
    /// Retained index of the first row to extract.
    start: usize,
    /// Retained index of the last row to extract (inclusive).
    end: usize,
    /// Whether `start` is the requested row or a clamp to the oldest row.
    start_edge: ExtractStart,
    /// Whether `end` is the requested row or a clamp to the newest row.
    end_edge: ExtractEnd,
}

/// Convert a byte range into a character range using a `byte_to_char` map.
///
/// `byte_to_char[i]` is the character index for the character that starts at
/// byte `i` of the buffer `byte_to_char` was built for (`bytes.len()` bytes
/// long). Returns `None` when the map is malformed (should never happen, but
/// this is production code so we cannot unwrap) or when the resulting range
/// is empty.
fn byte_range_to_char_range(
    byte_start: usize,
    byte_end: usize,
    bytes_len: usize,
    byte_to_char: &[u32],
) -> Option<(usize, usize)> {
    let &start_u32 = byte_to_char.get(byte_start)?;
    // `byte_end` is exclusive; we want the character index *after* the last
    // included character. If `byte_end` reaches the end of the buffer, use
    // one past the last character index (inferred from the last byte's char
    // index).
    let end_char_u32 = if byte_end >= bytes_len {
        byte_to_char
            .last()
            .copied()
            .map_or(0, |c| c.saturating_add(1))
    } else {
        let next = *byte_to_char.get(byte_end)?;
        // A match that stops inside one entry (the text of a block is several
        // bytes in a single entry) takes that entry whole, as a match that
        // starts inside one does. This reads two map entries per match, never
        // per cell.
        let inside_entry = byte_end > byte_start && byte_to_char.get(byte_end - 1) == Some(&next);
        if inside_entry {
            next.saturating_add(1)
        } else {
            next
        }
    };

    let char_start = usize::try_from(start_u32).ok()?;
    let char_end = usize::try_from(end_char_u32).ok()?;

    if char_end <= char_start {
        return None;
    }

    Some((char_start, char_end))
}

/// The text of one row as URL detection reads it, built while the row is
/// flattened.
struct RowUrlText {
    /// See [`RowCacheEntry::bytes`].
    bytes: Vec<u8>,
    /// See [`RowCacheEntry::byte_to_char`].
    byte_to_char: Vec<u32>,
    /// See [`RowCacheEntry::url_scan`].
    scan: RowUrlScan,
}

impl RowUrlText {
    /// The empty text of a row of `cells` cells.
    fn new(detection: UrlDetection, cells: usize) -> Self {
        // An entry is at least one byte, so the cell count is the right
        // starting size when the text is built at all.
        let (scan, capacity) = match detection {
            UrlDetection::Enabled => (RowUrlScan::Searched, cells),
            UrlDetection::Disabled => (RowUrlScan::Off, 0),
        };
        Self {
            bytes: Vec::with_capacity(capacity),
            byte_to_char: Vec::with_capacity(capacity),
            scan,
        }
    }

    /// Append the text of the entry at `char_idx`, or give the row up when it
    /// is too long to search.
    ///
    /// One byte is appended without looking at the limit, because this runs for
    /// every cell of every changed row. [`Self::search`] looks again, and until
    /// then such a row is over the limit by at most a byte a cell.
    #[inline]
    fn push(&mut self, text: &[u8], char_idx: usize) {
        // `char_idx` fits in u32 for any reasonable row width; saturate
        // defensively. Rows never exceed a few thousand cells.
        let char_idx = u32::try_from(char_idx).unwrap_or(u32::MAX);
        if let &[byte] = text {
            self.bytes.push(byte);
            self.byte_to_char.push(char_idx);
        } else if self.bytes.len() + text.len() > url_detect::MAX_ROW_SCAN_BYTES {
            self.give_up();
        } else {
            self.bytes.extend_from_slice(text);
            self.byte_to_char
                .extend(std::iter::repeat_n(char_idx, text.len()));
        }
    }

    /// Drop the text of a row that is too long to search.
    #[cold]
    fn give_up(&mut self) {
        *self = Self {
            bytes: Vec::new(),
            byte_to_char: Vec::new(),
            scan: RowUrlScan::TooLong,
        };
    }

    /// Find the row's URLs, and note a scheme the end of the row may split.
    fn search(&mut self) -> Box<[AutoUrlRange]> {
        if self.bytes.len() > url_detect::MAX_ROW_SCAN_BYTES {
            self.give_up();
        }
        if self.scan != RowUrlScan::Searched || self.bytes.is_empty() {
            return Box::default();
        }
        if url_detect::row_tail_could_be_wrapped_scheme(&self.bytes) {
            self.scan = RowUrlScan::SchemeMayWrap;
        }
        build_auto_urls(&self.bytes, &self.byte_to_char).into_boxed_slice()
    }
}

/// Convert the detected URL byte ranges into row-local character ranges.
///
/// `bytes` is the row's UTF-8 byte buffer; `byte_to_char` maps each byte
/// offset to the starting character index of the character at that byte
/// position. The returned [`AutoUrlRange`]s carry character indices and the
/// URL string as an `Arc<Url>` ready to splice into `FormatTag`s.
fn build_auto_urls(bytes: &[u8], byte_to_char: &[u32]) -> Vec<AutoUrlRange> {
    let matches = url_detect::find_urls_bytes(bytes);
    let mut out = Vec::with_capacity(matches.len());

    for m in matches {
        let Some((char_start, char_end)) =
            byte_range_to_char_range(m.byte_start, m.byte_end, bytes.len(), byte_to_char)
        else {
            continue;
        };

        // Build the URL string from the matched byte range. This is the only
        // per-match string allocation in the pipeline; it is amortised by the
        // row-level cache.
        let url_str = match std::str::from_utf8(&bytes[m.byte_start..m.byte_end]) {
            Ok(s) => s.to_string(),
            Err(_) => continue,
        };

        out.push(AutoUrlRange {
            char_start,
            char_end,
            url: Arc::new(Url::new(None, url_str)),
            touches_row_end: m.touches_buffer_end,
        });
    }

    out
}

/// Whether the rows of a soft-wrapped line can be searched for URLs together.
///
/// Not when one of them was too long to search, because the text around it
/// would join up without it, nor when they come to more than
/// [`url_detect::MAX_WRAPPED_LINE_SCAN_BYTES`].
fn line_can_be_searched(rows: &[RowCacheSlot]) -> bool {
    let mut total = 0_usize;
    for entry in rows.iter().flatten() {
        if entry.url_scan == RowUrlScan::TooLong {
            return false;
        }
        total = total.saturating_add(entry.bytes.len());
    }
    total <= url_detect::MAX_WRAPPED_LINE_SCAN_BYTES
}

/// What placing the detected URLs on their rows cost, for the tests that bound
/// it by the number of URLs, tags and rows.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::buffer) struct UrlWork {
    /// Tags and URL ranges [`splice_auto_urls`] stepped over.
    pub splice_steps: usize,
    /// Rows [`redetect_urls_for_group`] looked at to place its matches.
    pub group_row_visits: usize,
    /// Pairs of URLs whose text [`SameUrls`] read.
    pub url_texts_compared: usize,
    /// Soft-wrapped lines [`redetect_urls_for_group`] searched.
    pub lines_searched: usize,
}

#[cfg(test)]
thread_local! {
    pub(in crate::buffer) static URL_WORK: std::cell::Cell<UrlWork> =
        const { std::cell::Cell::new(UrlWork { splice_steps: 0, group_row_visits: 0, url_texts_compared: 0, lines_searched: 0 }) };
}

#[cfg(test)]
fn record_url_work(record: impl FnOnce(&mut UrlWork)) {
    let mut work = URL_WORK.get();
    record(&mut work);
    URL_WORK.set(work);
}

/// Re-detect auto URLs across a run of rows joined by
/// `RowJoin::ContinueLogicalLine` (`rows[group_start..group_end)`).
///
/// Concatenates the already-cached per-row byte buffers into one buffer and
/// runs [`url_detect::find_urls_bytes`] once on the result, so that a URL
/// wrap boundary is no longer mistaken for the URL's real end — this both
/// stops truncation and avoids `trim_trailing` misfiring on a wrap boundary
/// that happens to land right before stripped punctuation. Each match's byte
/// range is then mapped back across the contributing rows (via each row's own
/// `byte_to_char` map) into per-row [`AutoUrlRange`]s that all share one
/// `Arc<Url>` holding the full, untruncated URL text.
///
/// A line that [`line_can_be_searched`] turns down gets no links at all: the
/// rows' own matches could be the first piece of a longer URL.
///
/// Appends an entry for every row in the group (an empty `Vec` when no match
/// touches that row), replacing whatever the row's own single-row detection
/// found. Caller is expected to have already checked that the group actually
/// contains URL-looking content before calling this (this function does not
/// check `detection` or the join flags itself — it operates purely on the
/// cache), and to call groups in ascending `group_start` order so `refined`
/// stays sorted by `row_idx`.
fn redetect_urls_for_group(
    cache: &[RowCacheSlot],
    group_start: usize,
    group_end: usize,
    refined: &mut Vec<(usize, Vec<AutoUrlRange>)>,
) {
    // Every row in the group gets an authoritative (possibly empty) refined
    // entry, superseding its own single-row `auto_urls` — the group
    // redetection reproduces equivalent matches for URLs fully contained in
    // one row too, so nothing is lost by replacing wholesale.
    let first_new_idx = refined.len();
    refined.extend((group_start..group_end).map(|row_idx| (row_idx, Vec::new())));

    if !line_can_be_searched(&cache[group_start..group_end]) {
        return;
    }

    let mut group_bytes: Vec<u8> = Vec::new();
    let mut row_byte_start: Vec<usize> = Vec::with_capacity(group_end - group_start);
    for entry in &cache[group_start..group_end] {
        row_byte_start.push(group_bytes.len());
        if let Some(entry) = entry.as_ref() {
            group_bytes.extend_from_slice(&entry.bytes);
        }
    }
    let group_total_len = group_bytes.len();

    #[cfg(test)]
    record_url_work(|work| work.lines_searched += 1);
    let matches = url_detect::find_urls_bytes(&group_bytes);

    if matches.is_empty() {
        return;
    }

    // The first row that can hold the next match. Matches ascend, so the rows
    // before it are done with: trying every row for every match would multiply
    // two numbers terminal output chooses.
    let row_count = group_end - group_start;
    let row_end = |offset_idx: usize| {
        row_byte_start
            .get(offset_idx + 1)
            .copied()
            .unwrap_or(group_total_len)
    };
    let mut first_row = 0;

    for m in matches {
        while first_row < row_count && row_end(first_row) <= m.byte_start {
            #[cfg(test)]
            record_url_work(|work| work.group_row_visits += 1);
            first_row += 1;
        }

        let Ok(url_str) = std::str::from_utf8(&group_bytes[m.byte_start..m.byte_end]) else {
            continue;
        };
        let shared_url = Arc::new(Url::new(None, url_str.to_string()));

        for offset_idx in first_row..row_count {
            #[cfg(test)]
            record_url_work(|work| work.group_row_visits += 1);

            let row_idx = group_start + offset_idx;
            let row_byte_lo = row_byte_start[offset_idx];
            let row_byte_hi = row_end(offset_idx);

            if row_byte_lo >= m.byte_end {
                break;
            }

            let Some(entry) = cache[row_idx].as_ref() else {
                continue;
            };
            if entry.bytes.is_empty() {
                continue;
            }

            let local_start = m.byte_start.max(row_byte_lo) - row_byte_lo;
            let local_end = m.byte_end.min(row_byte_hi) - row_byte_lo;

            let Some((char_start, char_end)) = byte_range_to_char_range(
                local_start,
                local_end,
                entry.bytes.len(),
                &entry.byte_to_char,
            ) else {
                continue;
            };

            let (_, row_ranges) = &mut refined[first_new_idx + offset_idx];
            row_ranges.push(AutoUrlRange {
                char_start,
                char_end,
                url: shared_url.clone(),
                touches_row_end: local_end >= entry.bytes.len(),
            });
        }
    }
}

/// Splice auto-detected URL ranges into a row's per-row tag vec.
///
/// For each [`AutoUrlRange`], covering tags (those whose
/// `[start, end)` overlaps `[char_start, char_end)`) are split into up to
/// three pieces: pre-range (unchanged), overlapping (inheriting the base
/// tag's visual attributes but with `url = Some(range.url)`), and post-range
/// (unchanged).
///
/// **OSC 8 precedence**: when a covering tag already has `url.is_some()`,
/// the auto-URL is suppressed within that tag — the OSC 8 link wins. This
/// check happens per-tag, so a range that starts inside an OSC 8 link and
/// extends past it is still partially spliced into the non-OSC 8 segments.
///
/// `ranges` ascends by both its starts and its ends, as detection finds it.
/// Two ranges can share a character, because a text sizing block is one
/// character whatever text it holds; the first range then wins it.
///
/// The returned vec is sorted by `start` and has no overlapping tags, the
/// same invariants the merge step downstream expects.
///
/// Terminal output chooses how many URLs and how many tags a row has, so this
/// walks the two lists side by side, once. Walking the tags again for each URL
/// lets a row of short URLs block the thread that owns the emulator.
pub(in crate::buffer) fn splice_auto_urls(
    tags: &[FormatTag],
    ranges: &[AutoUrlRange],
) -> Vec<FormatTag> {
    if ranges.is_empty() {
        return tags.to_vec();
    }

    let mut spliced: Vec<FormatTag> = Vec::with_capacity(tags.len() + ranges.len());
    let mut ranges = ranges.iter().peekable();

    for tag in tags {
        #[cfg(test)]
        record_url_work(|work| work.splice_steps += 1);

        if tag.url.is_some() {
            spliced.push(tag.clone());
            continue;
        }

        // The part of the tag before `done` is in `spliced`.
        let mut done = tag.start;
        let mut linked = false;
        while let Some(range) = ranges.peek() {
            if range.char_end <= done {
                // Wholly before what is left of this tag, so before every
                // later tag too.
                #[cfg(test)]
                record_url_work(|work| work.splice_steps += 1);
                ranges.next();
                continue;
            }
            if range.char_start >= tag.end {
                break;
            }

            let link_start = range.char_start.max(done);
            let link_end = range.char_end.min(tag.end);
            if done < link_start {
                spliced.push(FormatTag {
                    start: done,
                    end: link_start,
                    ..tag.clone()
                });
            }
            spliced.push(FormatTag {
                start: link_start,
                end: link_end,
                url: Some(Arc::clone(&range.url)),
                ..tag.clone()
            });
            linked = true;
            done = link_end;
            if done >= tag.end {
                // The range may go on into the next tag, so it stays.
                break;
            }
        }

        if done < tag.end || !linked {
            spliced.push(FormatTag {
                start: done,
                end: tag.end,
                ..tag.clone()
            });
        }
    }

    spliced
}

#[cfg(test)]
mod extended_window_tests {
    use crate::buffer::Buffer;
    use freminal_common::buffer_states::tchar::TChar;
    use std::sync::Arc;

    fn t(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// Build a 4-wide, 3-tall buffer containing 6 rows of distinct content
    /// ("r0".."r5"), so rows 0..=2 are scrollback and rows 3..=5 are the live
    /// visible window.
    fn buffer_with_scrollback() -> Buffer {
        let mut buf = Buffer::new(4, 3);
        for i in 0..6 {
            buf.insert_text(&t(&format!("r{i}")));
            if i < 5 {
                buf.handle_lf();
                buf.handle_cr();
            }
        }
        assert_eq!(buf.rows().len(), 6, "expected 6 total rows");
        buf
    }

    #[test]
    fn bounds_no_extra_is_normal_window() {
        let buf = buffer_with_scrollback();
        // height = 3, total = 6, scroll 0 → normal window [3, 6).
        let (start, end) = buf.visible_window_bounds(0, 0);
        assert_eq!((start, end), (3, 6));
    }

    #[test]
    fn bounds_extra_extends_window_upward() {
        let buf = buffer_with_scrollback();
        // Pull in 2 extra rows above the window: [1, 6).
        let (start, end) = buf.visible_window_bounds(0, 2);
        assert_eq!((start, end), (1, 6));
    }

    #[test]
    fn bounds_extra_clamped_at_row_zero() {
        let buf = buffer_with_scrollback();
        // Request more extra rows than exist above the window: clamps to 0.
        let (start, end) = buf.visible_window_bounds(0, 99);
        assert_eq!((start, end), (0, 6));
    }

    #[test]
    fn bounds_extra_with_scroll_offset() {
        let buf = buffer_with_scrollback();
        // Scrolled back 1 row → normal window [2, 5); plus 1 extra → [1, 5).
        let (start, end) = buf.visible_window_bounds(1, 1);
        assert_eq!((start, end), (1, 5));
    }

    #[test]
    fn extended_flatten_has_more_rows() {
        let mut buf = buffer_with_scrollback();
        let (_c0, _t0, ro0, _u0) = buf.visible_as_tchars_and_tags_extended(0, 0);
        let (_c2, _t2, ro2, _u2) = buf.visible_as_tchars_and_tags_extended(0, 2);
        assert_eq!(ro0.len(), 3, "normal window has term_height rows");
        assert_eq!(ro2.len(), 5, "extended window has term_height + extra rows");
    }

    #[test]
    fn extended_flatten_starts_earlier() {
        let mut buf = buffer_with_scrollback();
        // The extended window's first row should be buffer row 1 ("r1").
        let (chars, _tags, row_offsets, _url) = buf.visible_as_tchars_and_tags_extended(0, 2);
        // First row's first char is 'r'.
        assert_eq!(chars[row_offsets[0]], TChar::from('r'));
        // Second char of first row is '1' (buffer row 1).
        assert_eq!(chars[row_offsets[0] + 1], TChar::from('1'));
    }

    #[test]
    fn extended_line_widths_match_extended_window() {
        let buf = buffer_with_scrollback();
        assert_eq!(buf.visible_line_widths_extended(0, 0).len(), 3);
        assert_eq!(buf.visible_line_widths_extended(0, 2).len(), 5);
    }

    #[test]
    fn extended_dirty_check_covers_extra_rows() {
        let mut buf = buffer_with_scrollback();
        // Flatten the extended window to clear dirty flags across all 5 rows.
        let _ = buf.visible_as_tchars_and_tags_extended(0, 2);
        assert!(
            !buf.any_visible_dirty_extended(0, 2),
            "freshly flattened extended window must be clean"
        );
    }

    /// [`Buffer::visible_as_tchars_and_tags_full_merge`] must
    /// (a) produce exactly the same content as the ordinary visible flatten,
    /// and (b) leave a previously-populated **extended-window** `merge_cache`
    /// completely untouched — same fingerprint, same underlying `Arc`
    /// allocations, not merely equal content.
    ///
    /// The buffer used here has an "open fold"-equivalent `merge_cache`:
    /// populated with `extra_rows == 2`, i.e. a different window than the
    /// plain `extra_rows == 0` window `visible_as_tchars_and_tags_full_merge`
    /// always requests. Before the fix, any method that flattened the plain
    /// window through the incremental/cached path would overwrite this
    /// cache with a mismatched fingerprint; this test proves the new method
    /// does not.
    #[test]
    fn full_merge_matches_ordinary_flatten_and_leaves_merge_cache_untouched() {
        let mut buf = buffer_with_scrollback();

        // Warm merge_cache with an EXTENDED window (extra_rows = 2) — this
        // stands in for a GUI-side open command-block fold.
        let _ = buf.visible_as_tchars_and_tags_extended(0, 2);
        let cached = buf
            .merge_cache
            .as_ref()
            .expect("extended flatten must populate merge_cache");
        let fp_before = cached.fp;
        let chars_before = Arc::clone(&cached.chars);
        let tags_before = Arc::clone(&cached.tags);
        let row_offsets_before = Arc::clone(&cached.row_offsets);
        let url_tag_indices_before = Arc::clone(&cached.url_tag_indices);

        // The new method requests the plain (extra_rows == 0) window —
        // deliberately a different window than the cache above holds.
        let full_merge_result = buf.visible_as_tchars_and_tags_full_merge(0);

        // merge_cache must be byte-for-byte, allocation-for-allocation the
        // exact same object as before this call: not read, not replaced.
        let cached_after = buf
            .merge_cache
            .as_ref()
            .expect("visible_as_tchars_and_tags_full_merge must not clear merge_cache");
        assert_eq!(
            fp_before, cached_after.fp,
            "visible_as_tchars_and_tags_full_merge must not change merge_cache's fingerprint"
        );
        assert!(
            Arc::ptr_eq(&chars_before, &cached_after.chars),
            "merge_cache.chars must be the same allocation — full_merge must not replace it"
        );
        assert!(
            Arc::ptr_eq(&tags_before, &cached_after.tags),
            "merge_cache.tags must be the same allocation — full_merge must not replace it"
        );
        assert!(
            Arc::ptr_eq(&row_offsets_before, &cached_after.row_offsets),
            "merge_cache.row_offsets must be the same allocation — full_merge must not replace it"
        );
        assert!(
            Arc::ptr_eq(&url_tag_indices_before, &cached_after.url_tag_indices),
            "merge_cache.url_tag_indices must be the same allocation — full_merge must not replace it"
        );

        // Content must match the ordinary (extra_rows == 0) flatten exactly.
        // This call is made AFTER the stability assertions above since it
        // legitimately overwrites merge_cache with the extra_rows == 0
        // fingerprint.
        let ordinary_result = buf.visible_as_tchars_and_tags(0);
        assert_eq!(
            full_merge_result, ordinary_result,
            "visible_as_tchars_and_tags_full_merge must match the ordinary visible flatten"
        );
    }
}

/// Cold scrollback rows must not retain the second (row-cache)
/// and third (decompaction-memo) copies of their cell data after a
/// full-scrollback flatten, while output stays byte-identical across
/// repeated flattens and visible-row caches stay warm.
#[cfg(test)]
mod scrollback_eviction_tests {
    use crate::buffer::Buffer;
    use crate::row::Row;
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::buffer_states::url_detection::UrlDetection;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// Push `n` numbered lines (LF+CR terminated, matching real PTY output)
    /// into `buf`. Mirrors the helper in
    /// `crate::buffer::scrollback_compaction_tests`. This is a hot-path
    /// fill only: compaction is deferred, so pushing
    /// lines past the visible window does NOT compact anything on its own
    /// — callers that need compacted scrollback must call
    /// `Buffer::compact_idle_scrollback` explicitly afterward.
    fn push_numbered_lines(buf: &mut Buffer, n: usize) {
        for i in 0..n {
            buf.insert_text(&text(&format!("line{i:04}content")));
            buf.handle_lf();
            buf.handle_cr();
        }
    }

    fn buffer_with_compacted_scrollback() -> Buffer {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(50);
        push_numbered_lines(&mut buf, 20);
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let visible_start = buf.visible_window_start(0);
        assert!(visible_start > 0, "test needs scrollback rows to exist");
        assert!(
            buf.rows[..visible_start].iter().any(Row::is_compact),
            "expected scrollback compaction to have engaged"
        );
        buf
    }

    #[test]
    fn two_consecutive_scrollback_flattens_are_byte_identical() {
        let mut buf = buffer_with_compacted_scrollback();

        // First flatten: populates row_cache + decompaction memos, then
        // evicts both for every compact row.
        let (chars1, tags1, offsets1, urls1) = buf.scrollback_as_tchars_and_tags(0);

        // Second flatten: must rebuild from the still-resident `CompactRow`
        // data and produce byte-identical output.
        let (chars2, tags2, offsets2, urls2) = buf.scrollback_as_tchars_and_tags(0);

        assert_eq!(chars1, chars2, "flattened characters must be identical");
        assert_eq!(tags1, tags2, "flattened format tags must be identical");
        assert_eq!(offsets1, offsets2, "row offsets must be identical");
        assert_eq!(urls1, urls2, "url tag indices must be identical");
    }

    #[test]
    fn scrollback_flatten_evicts_compact_row_cache_and_memo() {
        let mut buf = buffer_with_compacted_scrollback();
        let visible_start = buf.visible_window_start(0);

        let _ = buf.scrollback_as_tchars_and_tags(0);

        for (row, entry) in buf.rows[..visible_start]
            .iter()
            .zip(buf.rows.cache()[..visible_start].iter())
        {
            if row.is_compact() {
                assert!(
                    entry.is_none(),
                    "a compact scrollback row's RowCacheEntry must be evicted after a scrollback flatten"
                );
            }
        }

        // Rows must remain compact — eviction drops the cache/memo, not the
        // compact representation itself.
        assert!(
            buf.rows[..visible_start].iter().any(Row::is_compact),
            "rows must remain compact after cache eviction"
        );

        buf.debug_assert_invariants();
    }

    #[test]
    fn scrollback_flatten_does_not_evict_visible_row_cache() {
        let mut buf = buffer_with_compacted_scrollback();
        let visible_start = buf.visible_window_start(0);

        // Warm the visible row cache first.
        let _ = buf.visible_as_tchars_and_tags(0);
        assert!(
            buf.rows.cache()[visible_start..]
                .iter()
                .all(Option::is_some),
            "sanity: visible row cache should be populated before the scrollback flatten"
        );

        let _ = buf.scrollback_as_tchars_and_tags(0);

        assert!(
            buf.rows.cache()[visible_start..]
                .iter()
                .all(Option::is_some),
            "a scrollback flatten must not evict the visible window's row cache"
        );
    }

    #[test]
    fn url_in_compacted_scrollback_row_detected_after_eviction_rebuild() {
        let mut buf = Buffer::new(40, 3).with_scrollback_limit(50);
        assert_eq!(
            buf.url_detection(),
            UrlDetection::Enabled,
            "test relies on default auto-detect"
        );

        buf.insert_text(&text("see http://example.com for info"));
        buf.handle_lf();
        buf.handle_cr();
        push_numbered_lines(&mut buf, 20);
        let _ = buf.compact_idle_scrollback(usize::MAX);

        let visible_start = buf.visible_window_start(0);
        assert!(
            buf.rows[..visible_start].iter().any(Row::is_compact),
            "expected scrollback compaction to have engaged"
        );

        // First flatten: builds the RowCacheEntry (running URL detection),
        // then evicts it (and the decompaction memo).
        let (_chars1, tags1, _offsets1, url_indices1) = buf.scrollback_as_tchars_and_tags(0);
        assert!(
            !url_indices1.is_empty(),
            "URL must be auto-detected on the first (populating) flatten"
        );

        // Second flatten: RowCacheEntry is `None` (evicted), so the row is
        // rebuilt via `flatten_row`, re-running URL detection from scratch.
        let (_chars2, tags2, _offsets2, url_indices2) = buf.scrollback_as_tchars_and_tags(0);
        assert!(
            !url_indices2.is_empty(),
            "URL must still be auto-detected on the second flatten after eviction"
        );
        assert_eq!(
            tags1, tags2,
            "re-detected URL tags must match the original detection exactly"
        );
    }
}

/// Regression coverage: a plain-text URL that
/// DECAWM-wraps across two or more physical rows must be auto-detected as
/// one full, untruncated URL — not as several independent per-row fragments.
#[cfg(test)]
mod wrapped_url_tests {
    use crate::buffer::Buffer;
    use crate::row::RowJoin;
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::buffer_states::url_detection::UrlDetection;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// Collect the distinct URL strings carried by the tags at `url_indices`.
    fn url_strings(
        tags: &[freminal_common::buffer_states::format_tag::FormatTag],
        url_indices: &[usize],
    ) -> Vec<String> {
        url_indices
            .iter()
            .filter_map(|&i| tags[i].url.as_ref().map(|u| u.url.clone()))
            .collect()
    }

    #[test]
    fn url_wrapping_across_two_rows_is_detected_in_full() {
        // Width chosen so the URL itself (not just surrounding prose) spans
        // the row boundary: "see " (4) + first part of the URL fills row 0,
        // the remainder wraps onto row 1.
        let mut buf = Buffer::new(20, 3);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);
        let url = "https://example.com/a/very/long/path";
        buf.insert_text(&text(&format!("see {url} end")));

        assert_eq!(
            buf.rows()[1].join,
            RowJoin::ContinueLogicalLine,
            "test setup: row 1 must be a soft-wrap continuation of row 0"
        );

        let (_chars, tags, _row_offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert!(!url_indices.is_empty(), "URL must be auto-detected");

        let urls = url_strings(&tags, &url_indices);
        assert!(
            urls.iter().all(|u| u == url),
            "every URL-tagged fragment must carry the full, untruncated URL; got {urls:?}"
        );
    }

    #[test]
    fn url_wrapping_across_three_rows_is_detected_in_full() {
        // A long URL that wraps twice (spans three physical rows), to
        // exercise the multi-row chaining (not just a single adjacent pair).
        let mut buf = Buffer::new(15, 5);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);
        let url = "https://example.com/a/very/long/path/that/keeps/going/and/going";
        buf.insert_text(&text(url));

        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);
        assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);

        let (_chars, tags, _row_offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert!(!url_indices.is_empty(), "URL must be auto-detected");

        let urls = url_strings(&tags, &url_indices);
        assert!(
            urls.iter().all(|u| u == url),
            "every URL-tagged fragment must carry the full, untruncated URL; got {urls:?}"
        );
    }

    #[test]
    fn wrap_boundary_on_trailing_punctuation_char_is_not_stripped() {
        // Width chosen so the wrap boundary lands exactly on the '.' in
        // "index.html" — a single-row detector's `trim_trailing` heuristic
        // would misidentify that '.' as sentence punctuation and strip it,
        // even though it is a real path separator continued on the next row.
        let mut buf = Buffer::new(26, 3);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);
        let url = "https://example.com/index.html";
        buf.insert_text(&text(url));

        assert_eq!(
            buf.rows()[0].cells().len(),
            26,
            "row 0 must be exactly full width"
        );
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);

        let (_chars, tags, _row_offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert!(!url_indices.is_empty(), "URL must be auto-detected");

        let urls = url_strings(&tags, &url_indices);
        assert!(
            urls.iter().all(|u| u == url),
            "the '.' before the wrap must be preserved, not stripped; got {urls:?}"
        );
    }

    #[test]
    fn hard_break_after_full_width_url_does_not_merge_with_next_line() {
        // Row 0 is filled exactly by a URL with no trailing content (so its
        // per-row match already reaches the row's raw end), but row 1 is a
        // genuine new logical line (hard break, not a soft wrap) containing
        // an unrelated URL starting at column 0. These must NOT be merged
        // into one URL.
        let url_a = "https://a.example.com/xxxxx"; // 28 chars
        let mut buf = Buffer::new(28, 3);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);
        buf.insert_text(&text(url_a));
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&text("https://b.example.com"));

        assert_eq!(
            buf.rows()[1].join,
            RowJoin::NewLogicalLine,
            "test setup: row 1 must be a hard break, not a soft wrap"
        );

        let (_chars, tags, _row_offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
        let urls = url_strings(&tags, &url_indices);
        assert!(urls.iter().any(|u| u == url_a), "got {urls:?}");
        assert!(
            urls.iter().any(|u| u == "https://b.example.com"),
            "got {urls:?}"
        );
        assert!(
            urls.iter()
                .all(|u| u != &format!("{url_a}https://b.example.com")),
            "unrelated URLs on a hard-broken next line must not be merged; got {urls:?}"
        );
    }

    #[test]
    fn wrapped_line_without_any_url_is_unaffected() {
        // A long wrapped line with no URL content at all must not produce
        // any URL tags (and must not panic in the group-redetect pre-check
        // skip path).
        let mut buf = Buffer::new(10, 5);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);
        buf.insert_text(&text(
            "the quick brown fox jumps over the lazy dog again and again",
        ));
        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);

        let (_chars, _tags, _row_offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert!(
            url_indices.is_empty(),
            "a wrapped line with no URL content must not produce URL tags"
        );
    }

    #[test]
    fn url_wrapping_mid_scheme_is_still_detected() {
        // Width chosen so "see http" fills row 0 exactly, splitting the
        // "https://" scheme prefix itself across the wrap boundary. Neither
        // row's own per-row `find_urls_bytes` call matches anything on its
        // own ("see http" and "s://example.com" are each missing a
        // recognized complete scheme), so `touches_row_end` alone can never
        // fire here — this is what `row_tail_could_be_wrapped_scheme` (the
        // partial-scheme-prefix signal) exists for.
        let mut buf = Buffer::new(8, 4);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);
        let url = "https://example.com";
        buf.insert_text(&text(&format!("see {url}")));

        assert_eq!(buf.rows()[1].join, RowJoin::ContinueLogicalLine);

        let (_chars, tags, _row_offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert!(
            !url_indices.is_empty(),
            "a URL whose scheme is split by a wrap must still be auto-detected"
        );

        let urls = url_strings(&tags, &url_indices);
        assert!(
            urls.iter().all(|u| u == url),
            "the full URL must be reconstructed across the scheme split; got {urls:?}"
        );
    }
}

/// Property-test harness for the "full merge"
/// oracle, [`Buffer::merge_row_caches_full`], extracted from
/// [`Buffer::rows_as_tchars_and_tags_cached`] in this pass.
///
/// There is no incremental merge path yet — these tests currently only ever
/// exercise the full merge — but they pin the harness, the
/// oracle-equivalence check, and the output invariants that a later
/// incremental merge path must also satisfy against this same oracle.
#[cfg(test)]
mod incremental_merge_equivalence_tests {
    use crate::buffer::Buffer;
    use freminal_common::buffer_states::url_detection::UrlDetection;
    use freminal_common::buffer_states::{
        fonts::FontWeight, format_tag::FormatTag, tchar::TChar, url::Url,
    };
    use freminal_common::colors::TerminalColor;
    use std::sync::Arc;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// Build a 20-wide, 6-tall buffer covering a representative mix of
    /// content the merge step must handle:
    ///
    /// - a plain text row
    /// - an SGR color + bold run
    /// - a soft-wrapped multi-row URL (width 20 forces the 46-char URL to
    ///   wrap across several physical rows)
    /// - an OSC-8 hyperlink row
    /// - a blank row
    ///
    /// This produces more rows than the 6-row visible window, so the
    /// resulting buffer also has scrollback — exercising the same window
    /// slicing `visible_as_tchars_and_tags` uses in production.
    fn build_mixed_content_buffer() -> Buffer {
        let mut buf = Buffer::new(20, 6).with_scrollback_limit(50);
        assert_eq!(
            buf.url_detection(),
            UrlDetection::Enabled,
            "test relies on default auto-detect being enabled"
        );

        // Row: plain text.
        buf.insert_text(&text("plain text row"));
        buf.handle_lf();
        buf.handle_cr();

        // Row: SGR color + bold run.
        let mut colored = buf.current_tag.clone();
        colored.colors.color = TerminalColor::Red;
        colored.attributes.set_font_weight(FontWeight::Bold);
        buf.current_tag = colored;
        buf.insert_text(&text("bold red text"));
        buf.current_tag = FormatTag::default();
        buf.handle_lf();
        buf.handle_cr();

        // Rows: soft-wrapped multi-row URL. At width 20 this 46-char URL
        // wraps across three physical rows.
        buf.insert_text(&text("https://example.com/very/long/path/that/wraps"));
        buf.handle_lf();
        buf.handle_cr();

        // Row: OSC-8 hyperlink.
        let hyperlink = Arc::new(Url::new(None, "https://osc8.example/target".to_string()));
        buf.current_tag.url = Some(hyperlink);
        buf.insert_text(&text("click here"));
        buf.current_tag = FormatTag::default();
        buf.handle_lf();
        buf.handle_cr();

        // Row: blank.
        buf.handle_lf();
        buf.handle_cr();

        buf
    }

    /// Mirrors `two_consecutive_scrollback_flattens_are_byte_identical`
    /// (`scrollback_eviction_tests`) but for the VISIBLE window: flattening
    /// twice with no mutation in between must produce byte-identical
    /// output.
    #[test]
    fn full_merge_is_deterministic() {
        let mut buf = build_mixed_content_buffer();

        let first = buf.visible_as_tchars_and_tags(0);
        let second = buf.visible_as_tchars_and_tags(0);

        assert_eq!(
            first, second,
            "flattening the visible window twice with no mutation must be byte-identical"
        );
    }

    /// Pins the full-merge extraction as behavior-preserving: replaying Step 1
    /// (`refresh_row_cache_and_refine_wrapped_urls`) followed by the
    /// extracted Step 2 (`merge_row_caches_full`) directly over the visible
    /// window must produce exactly the same tuple as the public
    /// `visible_as_tchars_and_tags` path.
    #[test]
    fn merge_helper_matches_cached_path() {
        let mut buf = build_mixed_content_buffer();

        // Reference: the real public path. This also warms the cache and
        // clears dirty flags, so the direct replay below hits the same
        // clean cache state (nothing dirtied in between).
        let expected = buf.visible_as_tchars_and_tags(0);

        let (visible_start, visible_end) = buf.visible_window_bounds(0, 0);
        buf.ensure_decompressed(visible_start..visible_end);
        let detection = buf.url_detection;
        // `previous = None`: this test replays Step 1 + Step 2
        // directly (bypassing `merge_cache` entirely), so gating must stay
        // disabled here too — same as the real `merge_row_caches_full`
        // (scrollback/full-merge) callers.
        let (rows, cache, _) = buf.rows.split_mut();
        let (refined, _merge_floor) = Buffer::refresh_row_cache_and_refine_wrapped_urls(
            &mut rows[visible_start..visible_end],
            &mut cache[visible_start..visible_end],
            &buf.clusters,
            detection,
            None,
        );
        let (achars, atags, arow_offsets, aurl_tag_indices, _awidths) =
            Buffer::merge_row_caches_full(&buf.rows.cache()[visible_start..visible_end], &refined);
        let actual = (achars, atags, arow_offsets, aurl_tag_indices);

        assert_eq!(
            expected, actual,
            "merge_row_caches_full must reproduce the cached path's output exactly"
        );
    }

    /// Minimal deterministic linear congruential generator.
    ///
    /// `rand` is not a dev-dependency of `freminal-buffer` (only `criterion`,
    /// `proptest`, and `test-log` are — see `Cargo.toml`), so a hand-rolled
    /// generator avoids adding one for a single test-only PRNG. Constants
    /// are the widely used Knuth MMIX LCG parameters.
    struct Lcg(u64);

    impl Lcg {
        const fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0
        }

        /// Return a value in `[0, bound)`. Returns `0` when `bound == 0`.
        fn next_range(&mut self, bound: usize) -> usize {
            if bound == 0 {
                return 0;
            }
            let bound_u64 = u64::try_from(bound).unwrap_or(u64::MAX);
            let r = self.next_u64() % bound_u64;
            usize::try_from(r).unwrap_or(0)
        }
    }

    /// Assert the structural invariants a flattened `(chars, tags,
    /// row_offsets, url_tag_indices)` tuple must always satisfy. These are
    /// exactly the invariants a future incremental merge path must preserve
    /// relative to the full-merge oracle.
    fn assert_merge_invariants(
        chars: &[TChar],
        tags: &[FormatTag],
        row_offsets: &[usize],
        url_tag_indices: &[usize],
    ) {
        for pair in row_offsets.windows(2) {
            assert!(
                pair[0] <= pair[1],
                "row_offsets must be non-decreasing: {row_offsets:?}"
            );
        }

        for tag in tags {
            assert!(
                tag.start <= chars.len(),
                "tag.start out of bounds: {tag:?}, chars.len()={}",
                chars.len()
            );
            if tag.end == usize::MAX {
                assert!(
                    chars.is_empty(),
                    "an open-ended (usize::MAX) tag end is only valid for an empty flatten: {tag:?}"
                );
            } else {
                assert!(
                    tag.end <= chars.len(),
                    "tag.end out of bounds: {tag:?}, chars.len()={}",
                    chars.len()
                );
                assert!(
                    tag.start <= tag.end,
                    "tag.start must be <= tag.end: {tag:?}"
                );
            }
        }

        for pair in tags.windows(2) {
            assert!(
                pair[0].end <= pair[1].start,
                "tags must be sorted and non-overlapping: {pair:?}"
            );
        }

        for &idx in url_tag_indices {
            assert!(
                tags.get(idx).is_some_and(|t| t.url.is_some()),
                "url_tag_indices[{idx}] must reference a tag with url.is_some()"
            );
        }
    }

    /// Randomized (LCG-seeded, deterministic) stress test: repeatedly mutate
    /// one cell in the visible window (random ASCII char, sometimes with a
    /// random SGR color) and re-flatten, asserting the structural
    /// invariants hold after every mutation.
    ///
    /// This documents the invariants an incremental merge path must
    /// preserve; today it only exercises the full merge (there is no
    /// incremental path yet).
    #[test]
    fn full_merge_stable_under_repeated_flatten() {
        let mut buf = build_mixed_content_buffer();
        let mut rng = Lcg::new(0x0DDB_1A5E_5EED_C0DE);

        let colors = [
            TerminalColor::Red,
            TerminalColor::Green,
            TerminalColor::Blue,
            TerminalColor::Default,
        ];

        let (visible_start, visible_end) = buf.visible_window_bounds(0, 0);
        let row_span = visible_end - visible_start;
        let width = buf.terminal_width();

        for _ in 0..200 {
            let row = visible_start + rng.next_range(row_span);
            let col = rng.next_range(width);

            if rng.next_range(2) == 0 {
                let color_idx = rng.next_range(colors.len());
                let mut tag = FormatTag::default();
                tag.colors.color = colors[color_idx];
                buf.current_tag = tag;
            } else {
                buf.current_tag = FormatTag::default();
            }

            let letter_idx = rng.next_range(26);
            let letter_offset = u8::try_from(letter_idx).unwrap_or(0);
            let ascii_char = char::from(b'a' + letter_offset);

            buf.cursor.pos.y = row;
            buf.cursor.pos.x = col;
            buf.insert_text(&[TChar::from(ascii_char)]);

            let (chars, tags, row_offsets, url_tag_indices) = buf.visible_as_tchars_and_tags(0);
            assert_merge_invariants(&chars, &tags, &row_offsets, &url_tag_indices);
        }
    }
}

/// Tests for the **incremental** merge path
/// (`Buffer::rows_as_tchars_and_tags_incremental`, driven through the public
/// `visible_as_tchars_and_tags[_extended]` entry points).
///
/// Every test compares the incremental path's output against
/// [`independent_oracle`] — a from-scratch, ungated full merge computed
/// independently of `merge_cache` — rather than trusting the incremental
/// path's own internal `debug_assert_eq!` cross-check alone, so a failure
/// here produces a clear test failure (not just a panic message) and the
/// check still exists even if these tests were ever run with
/// `debug_assertions` off.
#[cfg(test)]
mod incremental_merge_tests {
    use crate::buffer::Buffer;
    use crate::row::RowJoin;
    use freminal_common::buffer_states::url_detection::UrlDetection;
    use freminal_common::buffer_states::{
        fonts::FontWeight, format_tag::FormatTag, row_number::RowNumber, tchar::TChar, url::Url,
    };
    use freminal_common::colors::TerminalColor;
    use proptest::prelude::*;
    use std::sync::Arc;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// Build a `height`-row, `width`-column buffer with no scrollback (each
    /// row holds distinct, easily-recognizable plain text), so the visible
    /// window is the entire buffer and window bounds never shift across
    /// calls in these tests.
    fn build_plain_buffer(width: usize, height: usize) -> Buffer {
        let mut buf = Buffer::new(width, height);
        for i in 0..height {
            buf.insert_text(&text(&format!("row{i:02}")));
            if i + 1 < height {
                buf.handle_lf();
                buf.handle_cr();
            }
        }
        assert_eq!(
            buf.rows().len(),
            height,
            "test setup must have no scrollback"
        );
        buf
    }

    /// Independently recompute the full-merge oracle for the buffer's
    /// current visible window: Step 1 with redetection gating **disabled**
    /// (guaranteeing a trustworthy, fully-redetected `refined_auto_urls`),
    /// then [`Buffer::merge_row_caches_full`]. Mirrors exactly what
    /// `Buffer::debug_verify_against_oracle` does internally, but as an
    /// explicit, independent assertion in the test itself rather than
    /// relying solely on the (debug-build-only) internal cross-check.
    ///
    /// Must be called AFTER the real path (`visible_as_tchars_and_tags`) so
    /// every row is already clean — this only re-runs (ungated) redetection,
    /// never a row rebuild.
    fn independent_oracle(
        buf: &mut Buffer,
    ) -> (Vec<TChar>, Vec<FormatTag>, Vec<usize>, Vec<usize>) {
        let (visible_start, visible_end) = buf.visible_window_bounds(0, 0);
        buf.ensure_decompressed(visible_start..visible_end);
        let detection = buf.url_detection;
        let (rows, cache, _) = buf.rows.split_mut();
        let (refined, _merge_floor) = Buffer::refresh_row_cache_and_refine_wrapped_urls(
            &mut rows[visible_start..visible_end],
            &mut cache[visible_start..visible_end],
            &buf.clusters,
            detection,
            None,
        );
        let (chars, tags, row_offsets, url_tag_indices, _widths) =
            Buffer::merge_row_caches_full(&buf.rows.cache()[visible_start..visible_end], &refined);
        (chars, tags, row_offsets, url_tag_indices)
    }

    /// Minimal deterministic linear congruential generator (mirrors the one
    /// in `incremental_merge_equivalence_tests` — duplicated here rather
    /// than shared, so this module stays self-contained; see that module's
    /// copy for the constant-choice rationale).
    struct Lcg(u64);

    impl Lcg {
        const fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            self.0
        }

        fn next_range(&mut self, bound: usize) -> usize {
            if bound == 0 {
                return 0;
            }
            let bound_u64 = u64::try_from(bound).unwrap_or(u64::MAX);
            let r = self.next_u64() % bound_u64;
            usize::try_from(r).unwrap_or(0)
        }
    }

    // ────────────────────────────────────────────────────────────────
    // Unit tests
    // ────────────────────────────────────────────────────────────────

    /// Sweep a single dirty row across every row index in the visible
    /// window (0..height), re-flattening after each and comparing against
    /// the independent oracle every time. Exercises the `boundary == 0`
    /// (full-merge fallback), interior-boundary (incremental fast path),
    /// and (trivially, since content never actually changes) the ordinary
    /// dirty-row rebuild path.
    #[test]
    fn single_dirty_row_swept_matches_full_merge_at_every_position() {
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0); // warm merge_cache

        let (visible_start, visible_end) = buf.visible_window_bounds(0, 0);
        for row_idx in visible_start..visible_end {
            buf.rows[row_idx].mark_dirty();
            let actual = buf.visible_as_tchars_and_tags(0);
            let oracle = independent_oracle(&mut buf);
            assert_eq!(
                actual, oracle,
                "row {row_idx} dirty sweep diverged from the full-merge oracle"
            );
        }
    }

    /// Two non-contiguous dirty rows (3 and 19) in a realistically-sized
    /// (24-row) buffer: the incremental boundary must land at the smaller
    /// index (3), and the fast path's tail re-merge must still correctly
    /// reach and refresh row 19 even though row 19 has no rebuilt
    /// neighbors between it and the boundary.
    #[test]
    fn two_non_contiguous_dirty_rows_match_full_merge() {
        let mut buf = build_plain_buffer(20, 24);
        let _ = buf.visible_as_tchars_and_tags(0);

        buf.rows[3].mark_dirty();
        buf.rows[19].mark_dirty();

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(
            actual, oracle,
            "two non-contiguous dirty rows (3, 19) diverged from the full-merge oracle"
        );
    }

    /// A 3-row soft-wrapped URL group where only the group's LAST row is
    /// marked dirty: the incremental boundary must retreat all the way to
    /// the group's first row (not just the dirty row) so the whole group
    /// gets redetected as one unit, reproducing the exact same
    /// wrap-boundary-safe URL text as the original (pre-dirty) merge.
    #[test]
    fn wrapped_url_group_dirty_last_row_redetects_whole_group() {
        let mut buf = Buffer::new(20, 4);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);

        // Row 0: unrelated content.
        buf.insert_text(&text("unrelated row"));
        buf.handle_lf();
        buf.handle_cr();

        // Rows 1-3: a URL that wraps across all three remaining rows.
        let url = "https://example.com/a/very/long/path/that/keeps/going";
        buf.insert_text(&text(url));

        assert_eq!(buf.rows().len(), 4, "test setup must have no scrollback");
        assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);
        assert_eq!(buf.rows()[3].join, RowJoin::ContinueLogicalLine);

        let expected = buf.visible_as_tchars_and_tags(0);
        let (_c, expected_tags, _ro, expected_urls) = &expected;
        assert!(!expected_urls.is_empty(), "URL must be detected initially");
        assert!(
            expected_urls
                .iter()
                .all(|&i| expected_tags[i].url.as_ref().is_some_and(|u| u.url == url)),
            "initial detection must carry the full, untruncated URL"
        );

        // Mark only row 3 (the group's LAST row, window-relative index 3)
        // dirty — the group's first two rows (1, 2) are untouched.
        buf.rows[3].mark_dirty();

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(
            actual, oracle,
            "dirtying only the group's last row diverged from the full-merge oracle"
        );

        // The whole group must still report the full, untruncated URL —
        // not a truncated per-row fragment from a skipped redetection.
        let (_chars, tags, _row_offsets, url_indices) = actual;
        assert!(!url_indices.is_empty(), "URL must still be detected");
        assert!(
            url_indices
                .iter()
                .all(|&i| tags[i].url.as_ref().is_some_and(|u| u.url == url)),
            "redetection after a partial-group dirty must still carry the full URL"
        );
    }

    /// A static 3-row wrapped-URL group, flattened many times with no
    /// mutation in between, must produce byte-identical output every time
    /// — the no-op fast path must engage (returning the cached merge
    /// verbatim) rather than the (safe, but pointless) gating disabling
    /// itself and silently falling back to stale per-row URL fragments.
    #[test]
    fn static_wrapped_url_group_repeated_flatten_is_stable() {
        let mut buf = Buffer::new(20, 4);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);
        buf.insert_text(&text("unrelated row"));
        buf.handle_lf();
        buf.handle_cr();
        let url = "https://example.com/a/very/long/path/that/keeps/going";
        buf.insert_text(&text(url));

        let first = buf.visible_as_tchars_and_tags(0);
        for i in 0..10 {
            let again = buf.visible_as_tchars_and_tags(0);
            assert_eq!(
                first, again,
                "flatten #{i} diverged from the first, unmutated flatten"
            );
        }

        let (_chars, tags, _row_offsets, url_indices) = &first;
        assert_ne!(url_indices.len(), 0);
        assert!(
            url_indices
                .iter()
                .all(|&i| tags[i].url.as_ref().is_some_and(|u| u.url == url)),
            "the full URL must still be reported after repeated no-mutation flattens"
        );
    }

    /// Seam coalescing, "matches" direction: the reused prefix's last tag
    /// (clamped at the incremental boundary) has the SAME visual format as
    /// the freshly-merged tail's first tag — they must coalesce into one
    /// continuous tag spanning the seam, exactly as a full merge would
    /// produce.
    #[test]
    fn seam_coalesces_when_tail_matches_prefix_format() {
        let mut buf = build_plain_buffer(10, 4);

        let mut red = FormatTag::default();
        red.colors.color = TerminalColor::Red;

        // Rows 1 and 2 both fully red.
        buf.current_tag = red.clone();
        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_text(&text("bbbbbbbbbb"));
        buf.set_cursor_pos(Some(0), Some(2));
        buf.insert_text(&text("cccccccccc"));
        buf.current_tag = FormatTag::default();

        let _ = buf.visible_as_tchars_and_tags(0); // warm merge_cache

        // Re-write row 2 with the SAME red text (dirties it without
        // changing content), forcing boundary = 2 with a red/red seam.
        buf.current_tag = red;
        buf.set_cursor_pos(Some(0), Some(2));
        buf.insert_text(&text("cccccccccc"));
        buf.current_tag = FormatTag::default();

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(
            actual, oracle,
            "matching-format seam diverged from the oracle"
        );

        // The red run must be ONE continuous tag spanning row1+row2 (i.e.
        // strictly fewer tags than if the seam had NOT coalesced).
        let (_chars, tags, row_offsets, _url_indices) = &actual;
        let row1_start = row_offsets[1];
        let row2_end = row_offsets[3];
        let spanning_tag = tags
            .iter()
            .find(|t| t.start <= row1_start && t.end >= row2_end);
        assert!(
            spanning_tag.is_some_and(|t| t.colors.color == TerminalColor::Red),
            "expected one red tag spanning row1..row2, got {tags:?}"
        );
    }

    /// Seam coalescing, "differs" direction: the reused prefix's last tag
    /// (clamped at the incremental boundary) has a DIFFERENT visual format
    /// than the freshly-merged tail's first tag — they must NOT coalesce;
    /// the seam must show two distinct tags.
    #[test]
    fn seam_stays_separate_when_tail_differs_from_prefix_format() {
        let mut buf = build_plain_buffer(10, 4);

        let mut red = FormatTag::default();
        red.colors.color = TerminalColor::Red;
        let mut green = FormatTag::default();
        green.colors.color = TerminalColor::Green;

        buf.current_tag = red;
        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_text(&text("bbbbbbbbbb"));
        buf.set_cursor_pos(Some(0), Some(2));
        buf.insert_text(&text("cccccccccc"));
        buf.current_tag = FormatTag::default();

        let _ = buf.visible_as_tchars_and_tags(0); // warm merge_cache

        // Re-write row 2 with GREEN instead — dirties it AND changes its
        // format relative to row 1's (reused-prefix) trailing red tag.
        buf.current_tag = green;
        buf.set_cursor_pos(Some(0), Some(2));
        buf.insert_text(&text("cccccccccc"));
        buf.current_tag = FormatTag::default();

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(
            actual, oracle,
            "differing-format seam diverged from the oracle"
        );

        let (_chars, tags, row_offsets, _url_indices) = &actual;
        let row1_start = row_offsets[1];
        let row2_start = row_offsets[2];
        let row2_end = row_offsets[3];
        let row1_tag = tags
            .iter()
            .find(|t| t.start <= row1_start && t.end > row1_start);
        let row2_tag = tags
            .iter()
            .find(|t| t.start >= row2_start && t.start < row2_end);
        assert_eq!(
            row1_tag.map(|t| t.colors.color),
            Some(TerminalColor::Red),
            "row1 must remain red: {tags:?}"
        );
        assert_eq!(
            row2_tag.map(|t| t.colors.color),
            Some(TerminalColor::Green),
            "row2 must be green (not coalesced with row1's red): {tags:?}"
        );
        assert_ne!(row1_tag.map(|t| t.end), None, "sanity: row1 tag must exist");
    }

    /// A URL tag (OSC-8 hyperlink) that soft-wraps across two rows, where
    /// the incremental boundary lands exactly at the row that the URL
    /// continues INTO: `build_reused_prefix` must clamp the straddling
    /// URL-carrying tag rather than dropping or duplicating it, and the
    /// re-merged tail must reconstruct `url_tag_indices` correctly (via
    /// re-coalescing with the clamped prefix tag).
    #[test]
    fn url_tag_indices_correct_when_url_tag_straddles_boundary() {
        let mut buf = Buffer::new(10, 4);

        // Row 0: unrelated.
        buf.insert_text(&text("row0text.."));
        buf.handle_lf();
        buf.handle_cr();

        // Rows 1-2: an OSC-8 hyperlink spanning the wrap boundary (15 chars
        // at width 10 -> row1 gets "AAAAABBBBB", row2 starts with "CCCCC"),
        // followed by plain trailing text finishing out row2.
        let link = Arc::new(Url::new(None, "https://osc8.example/target".to_string()));
        buf.current_tag.url = Some(link.clone());
        buf.insert_text(&text("AAAAABBBBBCCCCC"));
        buf.current_tag = FormatTag::default();
        buf.insert_text(&text("DDDDD"));
        buf.handle_lf();
        buf.handle_cr();

        // Row 3: unrelated.
        buf.insert_text(&text("row3text.."));

        assert_eq!(buf.rows().len(), 4, "test setup must have no scrollback");
        assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);

        let expected = buf.visible_as_tchars_and_tags(0);
        let (_c, expected_tags, _ro, expected_urls) = &expected;
        assert!(
            !expected_urls.is_empty(),
            "hyperlink must be detected initially"
        );
        assert!(
            expected_urls
                .iter()
                .any(|&i| expected_tags[i].url.as_ref() == Some(&link)),
            "initial detection must carry the hyperlink"
        );

        // Dirty row 2 (re-write with the SAME content) so the incremental
        // boundary lands exactly where the hyperlink continues into row 2.
        buf.rows[2].mark_dirty();

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(
            actual, oracle,
            "straddling URL tag diverged from the full-merge oracle"
        );

        let (_chars, tags, _row_offsets, url_indices) = &actual;
        assert!(
            !url_indices.is_empty(),
            "hyperlink must still be present after the incremental re-merge"
        );
        for &idx in url_indices {
            assert!(
                tags[idx].url.is_some(),
                "url_tag_indices[{idx}] must reference a url-carrying tag"
            );
        }
        assert!(
            url_indices
                .iter()
                .any(|&i| tags[i].url.as_ref() == Some(&link)),
            "the hyperlink must still be reachable via url_tag_indices"
        );
    }

    // ────────────────────────────────────────────────────────────────
    // Arc-returning variant (regression-fix follow-up): same behaviour as
    // the owned-`Vec` path, but proves the cache-population cost is a
    // refcount bump rather than a second deep clone.
    // ────────────────────────────────────────────────────────────────

    /// [`Buffer::visible_as_tchars_and_tags_extended_arc`] must produce
    /// content identical to [`Buffer::visible_as_tchars_and_tags`] on an
    /// otherwise-identical buffer (covers the fallback / first-populate
    /// path, since no `merge_cache` exists yet on a freshly built buffer).
    #[test]
    fn arc_variant_matches_owned_variant_on_fallback_path() {
        let mut owned_buf = build_plain_buffer(20, 6);
        let mut arc_buf = build_plain_buffer(20, 6);

        let (chars, tags, row_offsets, url_tag_indices) = owned_buf.visible_as_tchars_and_tags(0);
        let (achars, atags, arow_offsets, aurl_tag_indices, _awidths) =
            arc_buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        assert_eq!(
            chars, *achars,
            "chars must match between the two entry points"
        );
        assert_eq!(tags, *atags, "tags must match between the two entry points");
        assert_eq!(
            row_offsets, *arow_offsets,
            "row_offsets must match between the two entry points"
        );
        assert_eq!(
            url_tag_indices, *aurl_tag_indices,
            "url_tag_indices must match between the two entry points"
        );
    }

    /// Same equivalence check, but for the **incremental fast path**: warm
    /// the cache, dirty a single interior row, then compare.
    #[test]
    fn arc_variant_matches_owned_variant_on_incremental_fast_path() {
        let mut owned_buf = build_plain_buffer(20, 6);
        let mut arc_buf = build_plain_buffer(20, 6);

        let _ = owned_buf.visible_as_tchars_and_tags(0);
        let _ = arc_buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        owned_buf.rows[3].mark_dirty();
        arc_buf.rows[3].mark_dirty();

        let (chars, tags, row_offsets, url_tag_indices) = owned_buf.visible_as_tchars_and_tags(0);
        let (achars, atags, arow_offsets, aurl_tag_indices, _awidths) =
            arc_buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        assert_eq!(chars, *achars);
        assert_eq!(tags, *atags);
        assert_eq!(row_offsets, *arow_offsets);
        assert_eq!(url_tag_indices, *aurl_tag_indices);
    }

    /// The regression-fix property itself: after the incremental fast path
    /// (or the fallback full merge) populates `merge_cache`, the `Arc`
    /// handed back to the caller and the `Arc` retained in `merge_cache`
    /// must point at the exact same heap allocation — proving population
    /// cost is a refcount bump (`Arc::clone`), never a `Vec` deep clone.
    #[test]
    fn arc_variant_shares_allocation_with_merge_cache_on_fallback_path() {
        let mut buf = build_plain_buffer(20, 6);

        let (chars, tags, row_offsets, url_tag_indices, widths) =
            buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        assert_eq!(
            Arc::strong_count(&chars),
            2,
            "exactly two owners must exist: the returned Arc and merge_cache's clone"
        );

        let cached = buf
            .merge_cache
            .as_ref()
            .expect("merge_cache must be populated after a flatten call");
        assert!(
            Arc::ptr_eq(&chars, &cached.chars),
            "merge_cache.chars must be the SAME allocation as the returned Arc"
        );
        assert!(Arc::ptr_eq(&tags, &cached.tags));
        assert!(Arc::ptr_eq(&row_offsets, &cached.row_offsets));
        assert!(Arc::ptr_eq(&url_tag_indices, &cached.url_tag_indices));
        assert!(Arc::ptr_eq(&widths, &cached.widths));
    }

    /// Same allocation-sharing property, but reached via the incremental
    /// fast path (rather than the fallback/full-merge path exercised
    /// above).
    #[test]
    fn arc_variant_shares_allocation_with_merge_cache_on_incremental_fast_path() {
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        buf.rows[3].mark_dirty();

        let (chars, tags, row_offsets, url_tag_indices, widths) =
            buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        let cached = buf
            .merge_cache
            .as_ref()
            .expect("merge_cache must still be populated");
        assert!(Arc::ptr_eq(&chars, &cached.chars));
        assert!(Arc::ptr_eq(&tags, &cached.tags));
        assert!(Arc::ptr_eq(&row_offsets, &cached.row_offsets));
        assert!(Arc::ptr_eq(&url_tag_indices, &cached.url_tag_indices));
        assert!(Arc::ptr_eq(&widths, &cached.widths));
    }

    /// The no-op fast path (nothing dirtied since the last call) must hand
    /// back the exact same allocations across repeated calls — not just
    /// equal content, but the identical `Arc` — since nothing was rebuilt
    /// and the previous merge is reused verbatim.
    #[test]
    fn arc_variant_no_op_path_reuses_identical_allocation_across_calls() {
        let mut buf = build_plain_buffer(20, 6);

        let (chars1, tags1, row_offsets1, url_tag_indices1, widths1) =
            buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        let (chars2, tags2, row_offsets2, url_tag_indices2, widths2) =
            buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        assert!(
            Arc::ptr_eq(&chars1, &chars2),
            "no-op fast path must reuse the exact cached chars allocation"
        );
        assert!(Arc::ptr_eq(&tags1, &tags2));
        assert!(Arc::ptr_eq(&row_offsets1, &row_offsets2));
        assert!(Arc::ptr_eq(&url_tag_indices1, &url_tag_indices2));
        assert!(Arc::ptr_eq(&widths1, &widths2));
    }

    /// [`Buffer::unwrap_or_clone`] must return the correct values whether it
    /// takes the zero-copy `try_unwrap` branch (sole owner) or the
    /// `unwrap_or_else` clone branch (shared).
    #[test]
    fn unwrap_or_clone_is_correct_when_sole_owner() {
        let arc = Arc::new(vec![1_usize, 2, 3]);
        assert_eq!(Buffer::unwrap_or_clone(arc), vec![1_usize, 2, 3]);
    }

    #[test]
    fn unwrap_or_clone_is_correct_when_shared() {
        let arc = Arc::new(vec![4_usize, 5, 6]);
        let sibling = Arc::clone(&arc);
        assert_eq!(Buffer::unwrap_or_clone(arc), vec![4_usize, 5, 6]);
        // The sibling reference must be untouched by the other side's
        // (forced-clone) extraction.
        assert_eq!(*sibling, vec![4_usize, 5, 6]);
    }

    // ────────────────────────────────────────────────────────────────
    // Confined scroll-region rotation regression tests
    //
    // These prove the fix named in `Buffer::merge_cache`'s field doc: the
    // explicit `self.merge_cache = None;` in `scroll_slice_up` and
    // `scroll_slice_down` (scroll.rs) forces a full re-merge after a
    // confined in-place row rotation, instead of serving a cached
    // incremental merge whose prefix reuse can't observe that already-clean
    // row_cache entries moved to different indices. The whole-buffer
    // `scroll_up` and scrollback-capacity eviction cases below are instead
    // observed by the logical-row-number fingerprint.
    // ────────────────────────────────────────────────────────────────

    /// `scroll_slice_up(first, last)` rotates rows `[first, last]` up by
    /// one within an 8-row buffer taller than the rotated region (rows 0,
    /// 1, 6, 7 stay untouched), each row holding distinct content so the
    /// rotation is observable. After warming `merge_cache` and performing
    /// the rotation, the next incremental flatten must match a from-scratch
    /// oracle computed over the post-rotation state — this is exactly the
    /// scenario that reproducibly diverged before `scroll_slice_up` nulled
    /// `merge_cache`.
    #[test]
    fn incremental_merge_matches_oracle_after_confined_scroll_slice_up() {
        let mut buf = build_plain_buffer(20, 8);
        let _ = buf.visible_as_tchars_and_tags(0); // warm merge_cache

        buf.scroll_slice_up(2, 5);

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(
            actual, oracle,
            "confined scroll_slice_up(2, 5) diverged from the full-merge oracle"
        );
    }

    /// Mirror of the above for `scroll_slice_down`, the downward confined
    /// rotation (blank row inserted at `first` instead of `last`).
    #[test]
    fn incremental_merge_matches_oracle_after_confined_scroll_slice_down() {
        let mut buf = build_plain_buffer(20, 8);
        let _ = buf.visible_as_tchars_and_tags(0); // warm merge_cache

        buf.scroll_slice_down(2, 5);

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(
            actual, oracle,
            "confined scroll_slice_down(2, 5) diverged from the full-merge oracle"
        );
    }

    /// Whole-buffer `scroll_up` (used e.g. for autowrap-at-bottom-margin and
    /// primary-buffer LF at the live bottom) evicts the top row and pushes a
    /// blank one, netting the same `rows.len()` while every clean cache entry
    /// moves down one index. It no longer nulls `merge_cache`:
    /// the eviction advances the store's base, so the logical-number
    /// fingerprint changes and forces the full merge. This is the regression
    /// guard for that: it fails if the fingerprint stops observing the slide.
    #[test]
    fn incremental_merge_matches_oracle_after_whole_buffer_scroll_up() {
        let mut buf = build_plain_buffer(20, 8);
        let _ = buf.visible_as_tchars_and_tags(0); // warm merge_cache

        buf.scroll_up();

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(
            actual, oracle,
            "whole-buffer scroll_up diverged from the full-merge oracle"
        );
    }

    /// Regression guard (keyed on logical row numbers):
    /// `Buffer::enforce_scrollback_limit` (`resize_and_alt.rs`).
    /// Once scrollback is at capacity, every LF pushes a new row at the
    /// bottom and then evicts `overflow` rows from the front, netting
    /// `rows.len()` unchanged. A fingerprint built from the physical window
    /// bounds is therefore numerically IDENTICAL to the one the previous
    /// call's `merge_cache` was built against, even though every surviving
    /// row's index just shifted down by `overflow`; that is why this site
    /// used to null `merge_cache` explicitly. `MergeWindowFp` now holds the
    /// window's first logical row number, which the eviction advances, so the
    /// fingerprint changes and the explicit null is gone.
    ///
    /// This test warms `merge_cache`, then drives many LFs past the
    /// scrollback cap, re-flattening after every single one (so the
    /// fingerprint never gets a chance to visibly change between
    /// rotations) and checks each result against the independent oracle. If
    /// the fingerprint ever stops observing the slide, this test fails.
    #[test]
    fn incremental_merge_matches_oracle_after_scrollback_capacity_rotation() {
        let width = 20;
        let height = 5;
        let scrollback_limit = 5;
        let mut buf = Buffer::new(width, height).with_scrollback_limit(scrollback_limit);

        let total_lines = 60;
        for i in 0..total_lines {
            buf.insert_text(&text(&format!("line{i:04}")));
            buf.handle_lf();
            buf.handle_cr();

            // Warm + immediately re-read the merge cache after every single
            // line feed, so the fingerprint check in
            // `rows_as_tchars_and_tags_incremental` is exercised on every
            // rotation, not just after several have accumulated.
            let actual = buf.visible_as_tchars_and_tags(0);
            let oracle = independent_oracle(&mut buf);
            assert_eq!(
                actual, oracle,
                "iteration {i}: flatten diverged from the full-merge oracle \
                 after a scrollback-capacity push+drain rotation"
            );
        }

        // Belt-and-suspenders: independently verify the visible window's
        // content directly via `Buffer::extract_text`, which reads
        // `self.rows` / a `RowReader` directly and goes through
        // NEITHER `row_cache` NOR `merge_cache` — a completely separate
        // code path from the one exercised (and cross-checked against the
        // oracle) above.
        //
        // The loop above calls `handle_lf()` after EVERY line, including the
        // last (`i == total_lines - 1`). That final LF advances the cursor
        // onto a fresh blank row — exactly as a real terminal does — so the
        // buffer's tail is `line{total_lines-1}` followed by ONE trailing
        // blank row. The visible window's bottom row is therefore that blank
        // row, and each content row `k` above it holds
        // `line{total_lines - (height - 1) + k}`. Deriving the expectation
        // from that geometry (rather than a `total_lines - height + k`
        // formula that ignores the trailing blank) keeps this check an
        // independent oracle over `extract_text` without baking in an
        // off-by-one.
        let (visible_start, visible_end) = buf.visible_window_bounds(0, 0);
        assert_eq!(
            visible_end - visible_start,
            height,
            "sanity: window must be exactly `height` rows"
        );
        let content_rows = height - 1;
        for (k, absolute_row) in (visible_start..visible_end).enumerate() {
            let number = buf.row_number_at(absolute_row);
            let actual_row_text = buf.extract_text(number, 0, number, width - 1);
            let expected = if k < content_rows {
                // Bottom-most content line is `line{total_lines-1}`, sitting
                // one row above the trailing blank; walk upward from there.
                let expected_line_index = total_lines - 1 - (content_rows - 1 - k);
                format!("line{expected_line_index:04}")
            } else {
                // Final visible row is the blank row created by the loop's
                // last `handle_lf()`.
                String::new()
            };
            assert_eq!(
                actual_row_text, expected,
                "row {absolute_row} (window position {k}): expected {expected:?} via extract_text"
            );
        }
    }

    /// Text of every row in the visible window, read through
    /// `Buffer::extract_text`, which touches neither the row cache nor the
    /// merge cache.
    fn window_texts(buf: &Buffer, width: usize) -> Vec<String> {
        let (start, end) = buf.visible_window_bounds(0, 0);
        (start..end)
            .map(|row| {
                let number = buf.row_number_at(row);
                buf.extract_text(number, 0, number, width - 1)
            })
            .collect()
    }

    /// Front eviction at scrollback capacity with **identical
    /// row content**. Identical rows are the hard case for a logical-number
    /// fingerprint: a window that slid onto different rows with the same
    /// text is indistinguishable from the old one by content, so a result
    /// that matches the oracle proves nothing about whether the cache was
    /// consulted correctly. What is checked instead, on every line feed:
    ///
    /// - the merge matches the independent oracle;
    /// - the cached fingerprint names the window's actual first row number,
    ///   and advances by exactly one per push+evict;
    /// - a window position's content epoch changes exactly when the text at
    ///   that position changed -- never under-reported when a distinctive
    ///   row travels through the window, and carried forward (no repaint)
    ///   while identical rows slide past.
    #[test]
    fn incremental_merge_matches_oracle_at_capacity_with_identical_rows() {
        let width = 20;
        let height = 5;
        let mut buf = Buffer::new(width, height).with_scrollback_limit(5);
        let capacity = buf.height + buf.scrollback_limit;

        let mut previous: Option<(Vec<String>, Vec<u64>)> = None;
        let mut previous_start: Option<RowNumber> = None;
        for i in 0..80 {
            // Mostly one repeated line, with a distinctive one every 17th so
            // content both stays identical and changes while rows evict.
            let line = if i % 17 == 8 { "MARKER" } else { "same" };
            buf.insert_text(&text(line));
            buf.handle_lf();
            buf.handle_cr();

            let actual = buf.visible_as_tchars_and_tags(0);
            let oracle = independent_oracle(&mut buf);
            assert_eq!(actual, oracle, "line {i}: diverged from the oracle");

            let (visible_start, visible_end) = buf.visible_window_bounds(0, 0);
            let epochs = buf.visible_row_epochs(0, 0).to_vec();
            let texts = window_texts(&buf, width);

            let cached_fp = buf
                .merge_cache
                .as_ref()
                .expect("a flatten populates the merge cache")
                .fp;
            let start = buf.rows.number_of(visible_start);
            assert_eq!(cached_fp.start, start, "line {i}: fingerprint start");
            assert_eq!(cached_fp.len, visible_end - visible_start);

            if buf.rows.len() >= capacity
                && let Some(prev) = previous_start
            {
                assert_eq!(
                    start,
                    prev.saturating_add(1),
                    "line {i}: at capacity each push+evict slides the window by one row"
                );
            }

            // While the buffer is still filling, the window grows; positions
            // only correspond between two frames once its length is stable.
            if let Some((prev_texts, prev_epochs)) = &previous
                && prev_epochs.len() == epochs.len()
            {
                for r in 0..epochs.len() {
                    let text_changed = texts[r] != prev_texts[r];
                    let epoch_changed = epochs[r] != prev_epochs[r];
                    assert_eq!(
                        epoch_changed, text_changed,
                        "line {i}, window row {r}: text {:?} -> {:?}, epoch {} -> {}",
                        prev_texts[r], texts[r], prev_epochs[r], epochs[r]
                    );
                }
            }
            previous = Some((texts, epochs));
            previous_start = Some(start);
        }
    }

    /// Eviction that leaves the window on exactly the same rows
    /// (`erase_scrollback` drops only rows above the window) must keep the
    /// fingerprint, so the cached merge is correctly *reused* rather than
    /// rebuilt. The physical window bounds change here (the window collapses
    /// to index 0), which is precisely what the old bounds-keyed fingerprint
    /// keyed on.
    #[test]
    fn erase_scrollback_keeps_the_merge_cache_when_the_window_rows_are_unchanged() {
        let width = 20;
        let mut buf = Buffer::new(width, 5).with_scrollback_limit(50);
        for i in 0..20 {
            buf.insert_text(&text(&format!("line{i:04}")));
            buf.handle_lf();
            buf.handle_cr();
        }
        let (before_chars, ..) = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        let before_fp = buf.merge_cache.as_ref().expect("populated").fp;
        let before_texts = window_texts(&buf, width);
        assert!(buf.visible_window_start(0) > 0, "test needs scrollback");

        buf.erase_scrollback();
        assert_eq!(buf.visible_window_start(0), 0, "scrollback is gone");

        let (after_chars, ..) = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        let after_fp = buf.merge_cache.as_ref().expect("populated").fp;
        assert_eq!(after_fp, before_fp, "same rows, same logical window");
        assert!(
            Arc::ptr_eq(&before_chars, &after_chars),
            "an unchanged window must be served from the cached merge"
        );
        assert_eq!(window_texts(&buf, width), before_texts);

        let actual = buf.visible_as_tchars_and_tags(0);
        let oracle = independent_oracle(&mut buf);
        assert_eq!(actual, oracle);
    }

    // ────────────────────────────────────────────────────────────────
    // Property test
    // ────────────────────────────────────────────────────────────────

    proptest! {
        /// Random buffer size + random per-cell mutation sequence: after
        /// EVERY mutation, the incremental public path
        /// (`visible_as_tchars_and_tags`) must match the independently
        /// recomputed full-merge oracle exactly.
        #[test]
        fn incremental_merge_matches_full_merge(
            width in 5usize..15,
            height in 3usize..8,
            actions in proptest::collection::vec(0u8..=255, 5..80),
        ) {
            let mut buf = Buffer::new(width, height);
            let width_u64 = u64::try_from(width).unwrap_or(0);
            let height_u64 = u64::try_from(height).unwrap_or(0);
            let mut rng = Lcg::new(width_u64 ^ (height_u64 << 32));

            for a in actions {
                let row = rng.next_range(height);
                let col = rng.next_range(width);

                match a % 4 {
                    0 => buf.current_tag = FormatTag::default(),
                    1 => {
                        let mut tag = FormatTag::default();
                        tag.colors.color = TerminalColor::Red;
                        tag.attributes.set_font_weight(FontWeight::Bold);
                        buf.current_tag = tag;
                    }
                    2 => {
                        let mut tag = FormatTag::default();
                        tag.colors.color = TerminalColor::Green;
                        buf.current_tag = tag;
                    }
                    _ => {}
                }

                buf.set_cursor_pos(Some(col), Some(row));
                let ch = char::from(b'a' + (a % 26));
                buf.insert_text(&[TChar::from(ch)]);

                let actual = buf.visible_as_tchars_and_tags(0);
                let oracle = independent_oracle(&mut buf);
                prop_assert_eq!(actual, oracle);
            }
        }
    }
}

/// Tests for [`Buffer::visible_row_epochs`], the per-row
/// content epoch.
///
/// The correctness contract here is asymmetric: an **over-report** (a row's
/// epoch bumps even though nothing visible changed) merely costs a spurious
/// repaint, but an **under-report** (a row's epoch is carried forward while
/// its rendered content changed) is silent visual corruption — the GUI would
/// skip repainting a row that actually needs it. A test suite that only
/// exercises "unchanged content keeps its epoch" can be satisfied by a stamp
/// that never advances at all, which would pass every positive test while
/// failing the property that actually matters. Every negative ("does not
/// bump") case below is therefore paired with a positive ("does bump")
/// control that would fail if the stamp were frozen or otherwise
/// degenerate.
#[cfg(test)]
mod row_epoch_tests {
    use crate::buffer::{Buffer, ImagePlacementMode, PlaceImageRequest, images::native_size};
    use crate::image_store::{
        AnimationControl, ImagePixelFormat, ImageProtocol, InlineImage, next_image_id,
        next_placement_instance_id,
    };
    use crate::row::{LineWidth, RowJoin};
    use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;
    use freminal_common::buffer_states::url_detection::UrlDetection;
    use freminal_common::buffer_states::{fonts::FontWeight, format_tag::FormatTag, tchar::TChar};
    use std::collections::HashSet;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// Build a `height`-row, `width`-column buffer with no scrollback (each
    /// row holds distinct, easily-recognizable plain text), so the visible
    /// window is the entire buffer and window bounds never shift across
    /// calls in these tests. Duplicated from `incremental_merge_tests`
    /// rather than shared, matching this file's convention of keeping each
    /// test module self-contained.
    fn build_plain_buffer(width: usize, height: usize) -> Buffer {
        let mut buf = Buffer::new(width, height);
        for i in 0..height {
            buf.insert_text(&text(&format!("row{i:02}")));
            if i + 1 < height {
                buf.handle_lf();
                buf.handle_cr();
            }
        }
        assert_eq!(
            buf.rows().len(),
            height,
            "test setup must have no scrollback"
        );
        buf
    }

    /// The half-open `[start, end)` character range window row `row` occupies
    /// in a merge's flat `chars`, given that merge's `row_offsets`.
    fn row_char_span(row_offsets: &[usize], total_chars: usize, row: usize) -> (usize, usize) {
        let start = row_offsets[row];
        let end = row_offsets.get(row + 1).copied().unwrap_or(total_chars);
        (start, end)
    }

    /// The URL text (if any) carried by each tag overlapping `[start, end)`,
    /// in tag order. Used to compare "what does this row's URL tagging look
    /// like" between two merges without reaching into `flatten.rs`'s private
    /// comparison machinery.
    fn row_url_texts(tags: &[FormatTag], start: usize, end: usize) -> Vec<Option<String>> {
        tags.iter()
            .filter(|t| t.start < end && t.end > start)
            .map(|t| t.url.as_ref().map(|u| u.url.clone()))
            .collect()
    }

    // ────────────────────────────────────────────────────────────────
    // 1 / 2 — identical rewrite vs. different rewrite (paired)
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn a_row_rewritten_with_identical_bytes_does_not_bump_its_epoch() {
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        // Force a rebuild of row 2 with byte-for-byte identical content —
        // the idiom full-screen TUIs use every frame.
        buf.rows[2].mark_dirty();
        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();

        assert_eq!(
            before, after,
            "rewriting a row with identical bytes must not bump any row's epoch"
        );
    }

    #[test]
    fn a_row_rewritten_with_different_bytes_bumps_its_epoch() {
        // Paired control for the identical-rewrite test above: a stamp that
        // never advances would pass that test but must fail this one.
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        buf.set_cursor_pos(Some(0), Some(2));
        buf.insert_text(&text("CHANGED"));

        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();

        let mut expected = before.clone();
        expected[2] = after[2];
        assert_eq!(
            after, expected,
            "only row 2's epoch may differ when only row 2's text changes"
        );
        assert_ne!(
            before[2], after[2],
            "row 2's epoch must bump when its rendered text changes"
        );
    }

    // ────────────────────────────────────────────────────────────────
    // 3 — SGR-only change (chars identical, tag differs)
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn an_sgr_only_change_bumps_the_row_epoch() {
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        // Rewrite row 3 with the exact same characters it already has, but
        // under a different `current_tag` — the `chars` vector this
        // produces is byte-identical to before, so this is the case a
        // chars-only comparison would miss entirely.
        buf.set_cursor_pos(Some(0), Some(3));
        buf.current_tag.attributes.set_font_weight(FontWeight::Bold);
        buf.insert_text(&text("row03"));

        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();

        let mut expected = before.clone();
        expected[3] = after[3];
        assert_eq!(
            after, expected,
            "only row 3's epoch may differ when only row 3's SGR changes"
        );
        assert_ne!(
            before[3], after[3],
            "an SGR-only change (identical chars, different tag) must bump the row's epoch"
        );
    }

    // ────────────────────────────────────────────────────────────────
    // 4 — LineWidth change (neither chars nor tags change) + paired no-op
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn resetting_line_sizes_bumps_exactly_the_rows_that_changed() {
        let mut buf = build_plain_buffer(20, 6);
        for row in [1, 2, 4] {
            buf.set_cursor_pos(Some(0), Some(row));
            buf.set_cursor_line_width(LineWidth::DoubleWidth);
        }
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        buf.reset_line_sizes();

        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();
        for row in 0..6 {
            if [1, 2, 4].contains(&row) {
                assert_ne!(before[row], after[row], "row {row} changed size");
            } else {
                assert_eq!(before[row], after[row], "row {row} did not change size");
            }
        }
    }

    #[test]
    fn a_line_width_change_bumps_the_row_epoch() {
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        // DECDWL on row 2. This touches neither `chars` nor `tags` — it is
        // exactly the case `RowCacheEntry::line_width` exists to catch.
        buf.set_cursor_pos(Some(0), Some(2));
        buf.set_cursor_line_width(LineWidth::DoubleWidth);

        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();

        let mut expected = before.clone();
        expected[2] = after[2];
        assert_eq!(
            after, expected,
            "only row 2's epoch may differ when only row 2's LineWidth changes"
        );
        assert_ne!(
            before[2], after[2],
            "a LineWidth change with unchanged chars/tags must still bump the row's epoch"
        );

        // Paired control: `set_cursor_line_width` is a no-op when the row
        // already holds that LineWidth (see its doc comment), so re-setting
        // the same value must not bump anything.
        let settled = buf.visible_row_epochs(0, 0).to_vec();
        buf.set_cursor_line_width(LineWidth::DoubleWidth);
        let _ = buf.visible_as_tchars_and_tags(0);
        let unchanged = buf.visible_row_epochs(0, 0).to_vec();
        assert_eq!(
            settled, unchanged,
            "re-setting the same LineWidth must not bump any row's epoch"
        );
    }

    // ────────────────────────────────────────────────────────────────
    // 5 — a changed row's clean neighbours keep their exact stamps
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn a_clean_neighbour_keeps_its_epoch_when_one_row_changes() {
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        buf.set_cursor_pos(Some(0), Some(3));
        buf.insert_text(&text("DIFFERENT"));

        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();

        let mut expected = before.clone();
        expected[3] = after[3];
        assert_eq!(
            after, expected,
            "rows 0, 1, 2, 4 and 5 must keep their exact stamps when only row 3 changes"
        );
        assert_ne!(before[3], after[3], "row 3's epoch must bump");
    }

    // ────────────────────────────────────────────────────────────────
    // 6 — wrapped-URL group redetection bumps a row that was never
    //     itself written to (the case a `RowCacheEntry`-keyed design
    //     would have missed; see Documents/DESIGN_DECISIONS.md, "Damage
    //     Model" / "Per-row content epoch")
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn wrapped_url_refinement_bumps_a_clean_rows_epoch() {
        // Row 0: unrelated content, its own logical line/group.
        // Rows 1-3: a URL that DECAWM soft-wraps across all three rows,
        // forming one wrapped-URL group.
        let mut buf = Buffer::new(20, 4);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);

        buf.insert_text(&text("unrelated row"));
        buf.handle_lf();
        buf.handle_cr();

        let url = "https://example.com/a/very/long/path/that/keeps/going";
        buf.insert_text(&text(url));

        assert_eq!(buf.rows().len(), 4, "test setup must have no scrollback");
        assert_eq!(
            buf.rows()[2].join,
            RowJoin::ContinueLogicalLine,
            "test setup: row 2 must be a soft-wrap continuation"
        );
        assert_eq!(
            buf.rows()[3].join,
            RowJoin::ContinueLogicalLine,
            "test setup: row 3 must be a soft-wrap continuation"
        );

        let (chars_before, tags_before, row_offsets_before, url_indices_before) =
            buf.visible_as_tchars_and_tags(0);
        assert!(
            !url_indices_before.is_empty(),
            "test setup: the wrapped URL must be detected initially"
        );
        let before_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let (r1_start, r1_end) = row_char_span(&row_offsets_before, chars_before.len(), 1);
        let row1_urls_before = row_url_texts(&tags_before, r1_start, r1_end);
        assert!(
            row1_urls_before.iter().any(Option::is_some),
            "test setup: row 1 must initially carry a URL tag"
        );

        // Row 1 (window index 1) is never touched again below. Only row 3
        // (the group's last row) is rewritten — with the SAME character
        // count (13), so row_offsets do not shift — replacing its URL-path
        // continuation with plain spaces. `\S+` termination in the URL
        // regex means the group's re-detected match now stops at the
        // row2/row3 boundary instead of running through row 3, so the URL
        // string spliced into row 1's tag shrinks from the full 53-byte URL
        // to the 40-byte prefix covering only rows 1-2. Row 1's own
        // `RowCacheEntry` (its `chars`) is completely untouched; only its
        // *rendered* tag, produced by the group-level redetection, changes.
        buf.set_cursor_pos(Some(0), Some(3));
        buf.insert_text(&text(&" ".repeat(13)));

        let (chars_after, tags_after, row_offsets_after, url_indices_after) =
            buf.visible_as_tchars_and_tags(0);
        let after_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let (r1_start_after, r1_end_after) =
            row_char_span(&row_offsets_after, chars_after.len(), 1);
        let row1_urls_after = row_url_texts(&tags_after, r1_start_after, r1_end_after);

        // Evidence the setup actually altered row 1's rendered output: its
        // URL tagging differs even though row 1's own text was never
        // rewritten.
        assert_ne!(
            row1_urls_before, row1_urls_after,
            "test setup did not actually change row 1's rendered URL tags; \
             this test would prove nothing. before={row1_urls_before:?} \
             after={row1_urls_after:?}"
        );
        assert!(
            !url_indices_after.is_empty(),
            "the shortened URL must still be detected across rows 1-2"
        );

        // Row 0 is a separate group entirely (not soft-wrapped, no URL
        // content) and must be completely unaffected.
        assert_eq!(
            before_epochs[0], after_epochs[0],
            "row 0 is outside the wrapped-URL group and must keep its epoch"
        );
        // The load-bearing assertion: row 1's epoch must bump even though
        // row 1 itself was never dirtied or rewritten.
        assert_ne!(
            before_epochs[1], after_epochs[1],
            "row 1's epoch must bump when group-level URL redetection changes \
             its rendered tags, even though row 1 was never written to"
        );
    }

    // ────────────────────────────────────────────────────────────────
    // 7 / 8 — no-op repeat vs. whole-window rewrite (paired)
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn a_repeated_flatten_with_no_changes_keeps_every_epoch() {
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        // Flatten again with nothing in between: the `reuse_available &&
        // boundary.is_none()` no-op path.
        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();

        assert_eq!(
            before, after,
            "a repeated flatten with no mutation must keep every row's epoch"
        );
    }

    #[test]
    fn rewriting_the_whole_window_with_different_content_bumps_every_epoch() {
        // The adversarial control a never-changing stamp cannot pass: every
        // row is rewritten with genuinely different content.
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        for i in 0..6 {
            buf.set_cursor_pos(Some(0), Some(i));
            buf.insert_text(&text(&format!("NEW{i:02}")));
        }

        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();

        for i in 0..6 {
            assert_ne!(
                before[i], after[i],
                "row {i}'s epoch must bump when every row's content changes"
            );
        }

        let after_set: HashSet<_> = after.iter().copied().collect();
        assert_eq!(
            after_set.len(),
            after.len(),
            "every freshly-stamped row must get a distinct epoch: {after:?}"
        );

        let before_set: HashSet<_> = before.iter().copied().collect();
        assert!(
            before_set.is_disjoint(&after_set),
            "a fresh stamp must never reuse any previous stamp value: \
             before={before:?} after={after:?}"
        );
    }

    // ────────────────────────────────────────────────────────────────
    // 9 — a slid window: positional content change, not row identity
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn a_slid_window_reports_the_rows_that_moved_as_changed() {
        // Finding (d): a per-row (positional or hashed) counter can alias
        // across a window slide. A globally-monotonic stamp cannot, because
        // it never repeats a value it has already issued.
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let before = buf.visible_row_epochs(0, 0).to_vec();

        // Push two new lines from the bottom row so the (scroll_offset = 0)
        // visible window slides down by two: old rows 2-5 become window
        // positions 0-3, and two brand-new rows fill positions 4-5. Every
        // window position now renders different content than it did before.
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&text("newA"));
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&text("newB"));

        let _ = buf.visible_as_tchars_and_tags(0);
        let after = buf.visible_row_epochs(0, 0).to_vec();

        let before_set: HashSet<_> = before.iter().copied().collect();
        let after_set: HashSet<_> = after.iter().copied().collect();
        assert!(
            before_set.is_disjoint(&after_set),
            "no stamp value from the old frame may reappear after every window \
             position's content changed due to the slide: before={before:?} after={after:?}"
        );
    }

    // ────────────────────────────────────────────────────────────────
    // 10 — first flatten, and the no-cached-merge fallback
    // ────────────────────────────────────────────────────────────────

    #[test]
    fn the_first_flatten_stamps_every_row() {
        let mut buf = build_plain_buffer(20, 6);
        let _ = buf.visible_as_tchars_and_tags(0);
        let epochs = buf.visible_row_epochs(0, 0).to_vec();

        assert_eq!(epochs.len(), 6);
        let distinct: HashSet<_> = epochs.iter().copied().collect();
        assert_eq!(
            distinct.len(),
            epochs.len(),
            "the first flatten must give every row a distinct stamp: {epochs:?}"
        );
    }

    #[test]
    fn epochs_are_fresh_when_no_cached_merge_covers_the_window() {
        // No `visible_as_tchars_and_tags` call ever happens here, so
        // `merge_cache` stays `None` throughout: every call takes the
        // conservative "everything changed" fallback, and — because that
        // fallback always issues brand-new stamps rather than returning a
        // cached answer — two successive calls over the identical window
        // must not share a single stamp value.
        let mut buf = build_plain_buffer(20, 6);

        let first = buf.visible_row_epochs(0, 0).to_vec();
        let second = buf.visible_row_epochs(0, 0).to_vec();

        assert_eq!(first.len(), 6);
        assert_eq!(second.len(), 6);
        let first_set: HashSet<_> = first.iter().copied().collect();
        let second_set: HashSet<_> = second.iter().copied().collect();
        assert!(
            first_set.is_disjoint(&second_set),
            "the no-cached-merge fallback must issue fresh stamps on every call, \
             never repeating a previous fallback's values: first={first:?} second={second:?}"
        );
    }

    // ────────────────────────────────────────────────────────────────
    // 11 – 16 — placements are part of a row's render basis. A placement
    //     is held only by the placement store, so a change to it leaves
    //     `chars`/`tags` byte-identical and must be covered by a
    //     dedicated comparison term. Every "does bump" case below is
    //     paired with a "does not bump" degenerate-guard control,
    //     matching this module's stated convention.
    // ────────────────────────────────────────────────────────────────

    /// Store a 1x1 image `image_id` for the tests below.
    fn store_one_cell_image(buf: &mut Buffer, image_id: u64) {
        buf.insert_image(InlineImage {
            id: image_id,
            pixels: std::sync::Arc::from(vec![0u8; 4]),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: 8,
            height_px: 16,
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        });
    }

    /// Record a one-cell kitty placement of the stored image `image_id` at
    /// retained row `row`, column `col`. A named `placement_id` is replaced in
    /// place by a later put under the same name.
    fn put_one_cell_placement(
        buf: &mut Buffer,
        image_id: u64,
        (row, col): (usize, usize),
        (placement_id, z_index): (Option<u32>, i32),
    ) {
        buf.place_image_at(
            image_id,
            row,
            col,
            native_size(1, 1),
            ImageProtocol::Kitty,
            None,
            placement_id,
            z_index,
            None,
            next_placement_instance_id(),
            None,
        );
    }

    /// A kitty placement owns no cell: the rows' text is unchanged by it, text
    /// written over it changes only the text component, and the placement
    /// itself is unchanged.
    #[test]
    fn text_over_a_kitty_placement_leaves_the_placement_alone() {
        let mut buf = build_plain_buffer(20, 6);
        buf.set_cursor_pos(Some(5), Some(2));
        let _ = buf.place_image(
            InlineImage {
                id: next_image_id(),
                pixels: std::sync::Arc::from(vec![0u8; 3 * 4]),
                pixel_format: ImagePixelFormat::Rgba8,
                width_px: 24,
                height_px: 16,
                frames: Vec::new(),
                root_gap_ms: 0,
                animation: AnimationControl::default(),
                usage_hint: ImageUsageHint::Persistent,
            },
            0,
            PlaceImageRequest {
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
                mode: ImagePlacementMode::Inline,
                size: native_size(3, 1),
            },
        );
        let _ = buf.visible_as_tchars_and_tags(0);
        let placements = buf.resolved_placements();
        assert_eq!(placements.len(), 1);

        buf.set_cursor_pos(Some(5), Some(2));
        buf.insert_text(&text("xyz"));
        let (chars, _, offsets, _) = buf.visible_as_tchars_and_tags(0);

        let (start, end) = row_char_span(&offsets, chars.len(), 2);
        assert_eq!(chars[start + 5], TChar::Ascii(b'x'), "the text is drawn");
        assert!(end > start);
        assert_eq!(buf.resolved_placements(), placements, "the placement stays");
    }

    /// Build the same 20x6 plain buffer as [`build_plain_buffer`], then
    /// explicitly materialize columns `5..=target_col` of `target_row` as
    /// literal, already-written space cells under the buffer's current
    /// (default) tag, so the row holds the cell a placement or a text write
    /// is then aimed at.
    fn buffer_with_materialized_gap(target_row: usize, target_col: usize) -> Buffer {
        let mut buf = build_plain_buffer(20, 6);
        buf.set_cursor_pos(Some(5), Some(target_row));
        buf.insert_text(&text(&" ".repeat(target_col - 5 + 1)));
        buf
    }

    /// Spec: placing an image over cells that already render as identical
    /// spaces under an identical tag must still bump the affected row's
    /// content epoch.
    ///
    /// The row's merged `chars` and `tags` are byte-identical before and
    /// after the placement: a placement changes what a row renders as without
    /// appearing in either of those two vectors at all, which is why the
    /// render basis carries the placement marks of each row.
    #[test]
    fn placing_an_image_over_identical_spaces_bumps_the_row_epoch() {
        const TARGET_ROW: usize = 2;
        const TARGET_COL: usize = 10;

        let mut buf = buffer_with_materialized_gap(TARGET_ROW, TARGET_COL);
        let image_id = next_image_id();
        store_one_cell_image(&mut buf, image_id);

        let (chars_before, _tags_before, row_offsets_before, _) = buf.visible_as_tchars_and_tags(0);
        let before_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let (r_start, r_end) = row_char_span(&row_offsets_before, chars_before.len(), TARGET_ROW);
        let row_chars_before = chars_before[r_start..r_end].to_vec();
        assert_eq!(
            row_chars_before.get(TARGET_COL),
            Some(&TChar::Space),
            "test setup: the target cell must already be a literal space \
             before the image is placed over it"
        );

        put_one_cell_placement(&mut buf, image_id, (TARGET_ROW, TARGET_COL), (None, 0));
        assert_eq!(
            buf.placements().len(),
            1,
            "test setup did not actually place the image; this test would prove nothing"
        );

        let (chars_after, _tags_after, row_offsets_after, _) = buf.visible_as_tchars_and_tags(0);
        let after_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let (r_start_after, r_end_after) =
            row_char_span(&row_offsets_after, chars_after.len(), TARGET_ROW);
        let row_chars_after = chars_after[r_start_after..r_end_after].to_vec();

        // Evidence the merged `chars` really are byte-identical: without
        // this, the test could pass for the wrong reason — an unrelated
        // change (e.g. a length shift) bumping the epoch instead of the
        // placement itself.
        assert_eq!(
            row_chars_before, row_chars_after,
            "test setup: row {TARGET_ROW}'s merged chars must be byte-identical \
             before and after placing the image, isolating the placement-only signal"
        );

        let mut expected = before_epochs.clone();
        expected[TARGET_ROW] = after_epochs[TARGET_ROW];
        assert_eq!(
            after_epochs, expected,
            "only row {TARGET_ROW}'s epoch may differ when only a placement over it changes"
        );
        assert_ne!(
            before_epochs[TARGET_ROW], after_epochs[TARGET_ROW],
            "placing an image over cells that already render as identical \
             spaces under an identical tag must bump the row's epoch"
        );
    }

    #[test]
    fn writing_text_over_those_same_cells_does_bump_the_row_epoch() {
        // Paired control for the test above: identical setup, but writing
        // ordinary text over the same already-materialized cell does bump the
        // row's epoch. This proves the placement test pins a placement-specific
        // signal, not a frozen/degenerate stamp or a broken fixture that
        // happens to leave everything unchanged.
        const TARGET_ROW: usize = 2;
        const TARGET_COL: usize = 10;

        let mut buf = buffer_with_materialized_gap(TARGET_ROW, TARGET_COL);

        let _ = buf.visible_as_tchars_and_tags(0);
        let before_epochs = buf.visible_row_epochs(0, 0).to_vec();

        buf.set_cursor_pos(Some(TARGET_COL), Some(TARGET_ROW));
        buf.insert_text(&text("Z"));

        let _ = buf.visible_as_tchars_and_tags(0);
        let after_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let mut expected = before_epochs.clone();
        expected[TARGET_ROW] = after_epochs[TARGET_ROW];
        assert_eq!(
            after_epochs, expected,
            "only row {TARGET_ROW}'s epoch may differ when only its target \
             cell's text changes"
        );
        assert_ne!(
            before_epochs[TARGET_ROW], after_epochs[TARGET_ROW],
            "writing ordinary text over the same already-materialized cell \
             must bump the row's epoch"
        );
    }

    /// Degenerate-guard control for the placement test above: a row
    /// covered by a placement, rebuilt with nothing actually changed, must
    /// NOT bump its epoch. Without this, a comparison that always reports
    /// "different" would pass every other test in this section.
    #[test]
    fn a_row_holding_an_unchanged_image_keeps_its_epoch() {
        const TARGET_ROW: usize = 2;
        const TARGET_COL: usize = 10;

        let mut buf = buffer_with_materialized_gap(TARGET_ROW, TARGET_COL);
        let image_id = next_image_id();
        store_one_cell_image(&mut buf, image_id);
        put_one_cell_placement(&mut buf, image_id, (TARGET_ROW, TARGET_COL), (None, 0));

        let _ = buf.visible_as_tchars_and_tags(0);
        let before_epochs = buf.visible_row_epochs(0, 0).to_vec();

        // Force a rebuild of the row with nothing actually changed — the
        // idiom full-screen TUIs use every frame, matching
        // `a_row_rewritten_with_identical_bytes_does_not_bump_its_epoch`.
        buf.rows[TARGET_ROW].mark_dirty();
        let _ = buf.visible_as_tchars_and_tags(0);
        let after_epochs = buf.visible_row_epochs(0, 0).to_vec();

        assert_eq!(
            before_epochs, after_epochs,
            "rebuilding a row covered by an unchanged placement must \
             not bump any row's epoch"
        );
    }

    /// Mirror of the placement case: removing a placement from otherwise
    /// identical cells is a genuinely distinct code path and must
    /// independently bump the row's epoch.
    #[test]
    fn clearing_an_image_from_otherwise_identical_cells_bumps_the_row_epoch() {
        const TARGET_ROW: usize = 2;
        const TARGET_COL: usize = 10;

        let mut buf = buffer_with_materialized_gap(TARGET_ROW, TARGET_COL);
        let image_id = next_image_id();
        store_one_cell_image(&mut buf, image_id);
        put_one_cell_placement(&mut buf, image_id, (TARGET_ROW, TARGET_COL), (None, 0));

        let _ = buf.visible_as_tchars_and_tags(0);
        let before_epochs = buf.visible_row_epochs(0, 0).to_vec();

        buf.remove_placements_of_image(image_id);

        // Evidence the removal really landed: without this, the test could
        // pass by accident if the placement was silently never removed.
        assert!(
            buf.placements().is_empty(),
            "test setup did not actually remove the placement; this test would \
             prove nothing"
        );

        let _ = buf.visible_as_tchars_and_tags(0);
        let after_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let mut expected = before_epochs.clone();
        expected[TARGET_ROW] = after_epochs[TARGET_ROW];
        assert_eq!(
            after_epochs, expected,
            "only row {TARGET_ROW}'s epoch may differ when only its \
             placement is removed"
        );
        assert_ne!(
            before_epochs[TARGET_ROW], after_epochs[TARGET_ROW],
            "removing a placement from otherwise-identical cells \
             must bump the row's epoch"
        );
    }

    /// The sub-case not caught by any other signal: an image whose
    /// `image_id` is already known (placed elsewhere first, so a hypothetical
    /// comparison keyed on "did the set of known image ids change" would see
    /// no difference) placed onto a different, content-identical row. The
    /// per-row comparison must still bump the target row's epoch because it
    /// compares each row's own placement marks directly, not a global id set.
    #[test]
    fn moving_a_known_image_onto_content_identical_cells_bumps_the_row_epoch() {
        const SOURCE_ROW: usize = 2;
        const TARGET_ROW: usize = 3;
        const TARGET_COL: usize = 10;

        let mut buf = build_plain_buffer(20, 6);
        for row in [SOURCE_ROW, TARGET_ROW] {
            buf.set_cursor_pos(Some(5), Some(row));
            buf.insert_text(&text(&" ".repeat(TARGET_COL - 5 + 1)));
        }
        let image_id = next_image_id();
        store_one_cell_image(&mut buf, image_id);

        // Place the image on the source row first, so it is already "known"
        // (present somewhere in the buffer) by the time it is placed on the
        // target row.
        put_one_cell_placement(&mut buf, image_id, (SOURCE_ROW, TARGET_COL), (None, 0));

        let (chars_before, _tags_before, row_offsets_before, _) = buf.visible_as_tchars_and_tags(0);
        let before_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let (r_start, r_end) = row_char_span(&row_offsets_before, chars_before.len(), TARGET_ROW);
        assert_eq!(
            chars_before[r_start..r_end].get(TARGET_COL),
            Some(&TChar::Space),
            "test setup: the target row's target cell must be a literal \
             space before the already-known image is placed onto it"
        );

        put_one_cell_placement(&mut buf, image_id, (TARGET_ROW, TARGET_COL), (None, 0));
        assert_eq!(
            buf.placements().len(),
            2,
            "test setup did not actually place the image onto the target row"
        );

        let _ = buf.visible_as_tchars_and_tags(0);
        let after_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let mut expected = before_epochs.clone();
        expected[TARGET_ROW] = after_epochs[TARGET_ROW];
        assert_eq!(
            after_epochs, expected,
            "only row {TARGET_ROW}'s epoch may differ when only a placement \
             over it is added"
        );
        assert_ne!(
            before_epochs[TARGET_ROW], after_epochs[TARGET_ROW],
            "placing an already-known image id onto a different, \
             content-identical row must bump that row's epoch"
        );
    }

    /// Pins that the *whole* placement is compared, not just `image_id`: two
    /// placements identical in every field except `z_index` must still bump
    /// the row's epoch. Over-reporting on a field that might not affect
    /// rendering is the safe direction and is deliberate.
    #[test]
    fn a_z_index_only_placement_change_bumps_the_row_epoch() {
        const TARGET_ROW: usize = 2;
        const TARGET_COL: usize = 10;

        let mut buf = buffer_with_materialized_gap(TARGET_ROW, TARGET_COL);
        let image_id = next_image_id();
        store_one_cell_image(&mut buf, image_id);
        put_one_cell_placement(&mut buf, image_id, (TARGET_ROW, TARGET_COL), (Some(1), 0));

        let _ = buf.visible_as_tchars_and_tags(0);
        let before_epochs = buf.visible_row_epochs(0, 0).to_vec();

        // The same named placement again, in the same place, at another z.
        put_one_cell_placement(&mut buf, image_id, (TARGET_ROW, TARGET_COL), (Some(1), 5));
        assert_eq!(buf.placements().len(), 1, "replaced in place");

        let _ = buf.visible_as_tchars_and_tags(0);
        let after_epochs = buf.visible_row_epochs(0, 0).to_vec();

        let mut expected = before_epochs.clone();
        expected[TARGET_ROW] = after_epochs[TARGET_ROW];
        assert_eq!(
            after_epochs, expected,
            "only row {TARGET_ROW}'s epoch may differ when only its \
             placement's z_index changes"
        );
        assert_ne!(
            before_epochs[TARGET_ROW], after_epochs[TARGET_ROW],
            "a z_index-only placement change must bump the row's epoch — \
             the whole placement is compared, not just image_id"
        );
    }
}

/// Regression tests: the incremental flatten fast path must
/// reproduce the full-merge oracle when a wrapped-URL group's refinement is
/// invalidated, or depends on, a row that was rebuilt.
///
/// Every test flattens once (priming the merge cache), changes the buffer,
/// flattens again through the incremental path, and compares the result with
/// [`Buffer::visible_as_tchars_and_tags_full_merge`] called directly — so the
/// assertion holds in release test builds, where the internal
/// `debug_assert!` oracle is compiled out.
#[cfg(test)]
mod incremental_url_refinement_tests {
    use super::*;
    use crate::buffer::Buffer;
    use freminal_common::buffer_states::tchar::TChar;
    use freminal_common::buffer_states::url_detection::UrlDetection;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// The URL strings carried by a merge's URL tags, in order.
    fn url_strings(tags: &[FormatTag], url_indices: &[usize]) -> Vec<String> {
        url_indices
            .iter()
            .filter_map(|&i| tags.get(i).and_then(|t| t.url.as_ref()))
            .map(|u| u.url.clone())
            .collect()
    }

    fn assert_incremental_matches_full_merge(buf: &mut Buffer, context: &str) {
        let incremental = buf.visible_as_tchars_and_tags(0);
        let full = buf.visible_as_tchars_and_tags_full_merge(0);
        assert_eq!(incremental, full, "{context}: incremental != full merge");
    }

    /// A clean wrapped-URL group *below* an edited row must keep its
    /// wrap-boundary-safe URL. Before the fix the group was skipped because
    /// it held no rebuilt row itself, and the tail re-merge (which starts at
    /// the edited row above it) fell back to the truncated per-row
    /// detection.
    #[test]
    fn clean_wrapped_url_group_below_a_rebuilt_row_keeps_its_full_url() {
        let mut buf = Buffer::new(20, 4);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);

        buf.insert_text(&text("head"));
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&text("plain"));
        buf.handle_lf();
        buf.handle_cr();
        // 28 characters: wraps from row 2 onto row 3.
        let url = "https://example.com/abcdefgh";
        buf.insert_text(&text(url));
        assert_eq!(buf.rows()[3].join, RowJoin::ContinueLogicalLine);

        let _ = buf.visible_as_tchars_and_tags(0);
        // Touch only row 1, which sits above the wrapped group.
        buf.rows[1].mark_dirty();

        assert_incremental_matches_full_merge(&mut buf, "dirty row above a wrapped URL");
        let (_chars, tags, _offsets, url_indices) = buf.visible_as_tchars_and_tags(0);
        let urls = url_strings(&tags, &url_indices);
        assert!(!urls.is_empty(), "the wrapped URL must still be detected");
        assert!(
            urls.iter().all(|u| u == url),
            "every URL tag must carry the full URL, got {urls:?}"
        );
    }

    /// Editing the last row of a group so the group no longer has URL signal
    /// must also drop the URL tag on the group's *earlier*, clean rows: the
    /// previous merge refined them together with the old content of the row.
    #[test]
    fn rebuilt_continuation_row_invalidates_stale_url_on_earlier_group_rows() {
        let mut buf = Buffer::new(20, 3);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);

        buf.insert_text(&text("head"));
        buf.handle_lf();
        buf.handle_cr();
        // Row 1 ends in `m`; row 2 starts `ailto:http:/`. The partial scheme
        // `http:/` at the end of row 2 is the group's only URL signal, and
        // together the rows read as the URL `mailto:http:/`.
        buf.insert_text(&text("abcdefghijklmnopqrsm"));
        buf.insert_text(&text("ailto:http:/"));
        assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);

        let (_c, tags, _o, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert_eq!(
            url_strings(&tags, &url_indices),
            vec!["mailto:http:/".to_owned()],
            "setup: the wrapped URL must be detected across both rows"
        );

        // Appending `?` removes the partial-scheme signal from row 2.
        buf.insert_text(&text("?"));

        assert_incremental_matches_full_merge(&mut buf, "signal lost from a continuation row");
        let (_c, tags, _o, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert!(
            url_strings(&tags, &url_indices).is_empty(),
            "no URL may survive on the earlier, clean row of the group"
        );
    }

    /// A rebuilt row that stops being a continuation (here by clearing its
    /// join) ends the group before it, so the group's earlier rows must not
    /// keep a URL refined together with the row's old content.
    #[test]
    fn rebuilt_row_that_stops_continuing_invalidates_url_on_the_row_before() {
        let mut buf = Buffer::new(20, 3);
        assert_eq!(buf.url_detection(), UrlDetection::Enabled);

        buf.insert_text(&text("head"));
        buf.handle_lf();
        buf.handle_cr();
        buf.insert_text(&text("abcdefghijklmnopqrsm"));
        buf.insert_text(&text("ailto:http:/"));
        assert_eq!(buf.rows()[2].join, RowJoin::ContinueLogicalLine);

        let (_c, tags, _o, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert_eq!(url_strings(&tags, &url_indices).len(), 1, "setup");

        buf.rows[2].join = RowJoin::NewLogicalLine;
        buf.rows[2].mark_dirty();

        assert_incremental_matches_full_merge(&mut buf, "group split by a rebuilt row");
        let (_c, tags, _o, url_indices) = buf.visible_as_tchars_and_tags(0);
        assert!(
            url_strings(&tags, &url_indices).is_empty(),
            "the row before a now-separate row must lose the cross-row URL"
        );
    }

    /// The merge floor must stay at the first rebuilt row when URL refinement
    /// cannot reach across the boundary: the incremental path is only worth
    /// having if an ordinary edit does not drag extra rows into the
    /// re-merge.
    #[test]
    fn merge_floor_is_the_first_rebuilt_row_when_no_wrapped_group_is_involved() {
        let mut buf = Buffer::new(20, 8);
        for i in 0..8 {
            buf.insert_text(&text(&format!("line {i}")));
            if i < 7 {
                buf.handle_lf();
                buf.handle_cr();
            }
        }
        let _ = buf.visible_as_tchars_and_tags(0);

        buf.rows[5].mark_dirty();
        let detection = buf.url_detection;
        let previous = buf.merge_cache.as_ref().map(MergedWindow::from_cache);
        let (rows, cache, _) = buf.rows.split_mut();
        let (refined, floor) = Buffer::refresh_row_cache_and_refine_wrapped_urls(
            &mut rows[..8],
            &mut cache[..8],
            &buf.clusters,
            detection,
            previous,
        );
        assert!(refined.is_empty(), "no wrapped group, nothing to refine");
        assert_eq!(floor, Some(5), "floor must be the first rebuilt row");
    }

    /// With nothing rebuilt there is no floor at all, so the no-op fast path
    /// still applies.
    #[test]
    fn merge_floor_is_none_when_nothing_was_rebuilt() {
        let mut buf = Buffer::new(20, 4);
        buf.insert_text(&text("one"));
        let _ = buf.visible_as_tchars_and_tags(0);

        let detection = buf.url_detection;
        let previous = buf.merge_cache.as_ref().map(MergedWindow::from_cache);
        let (rows, cache, _) = buf.rows.split_mut();
        let (_refined, floor) = Buffer::refresh_row_cache_and_refine_wrapped_urls(
            rows,
            cache,
            &buf.clusters,
            detection,
            previous,
        );
        assert_eq!(floor, None);
    }
}

/// `RowCacheEntry::widths` and its merged counterpart: one column span per
/// flattened entry, produced and cached exactly like `chars`.
#[cfg(test)]
mod widths_tests {
    use super::*;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    /// Entry-for-entry column spans: `NewLine` is 0, everything else 1 or 2.
    fn assert_parallel(chars: &[TChar], widths: &[u8]) {
        assert_eq!(widths.len(), chars.len(), "widths must parallel chars");
        for (tc, width) in chars.iter().zip(widths) {
            if matches!(tc, TChar::NewLine) {
                assert_eq!(*width, 0, "NewLine must span 0 columns");
            } else {
                assert!(
                    (1..=2).contains(width),
                    "cell must span 1 or 2, got {width}"
                );
            }
        }
    }

    /// A cache entry itself is large (several `Vec`s, two boxed slices and two
    /// small fields), and a slot is dropped on every line feed at capacity,
    /// and moved by compaction. The cache table therefore holds the entry
    /// behind a `Box`, so a slot is one pointer and the common empty slot
    /// (scrollback rows) costs eight bytes, not the entry's full size. The
    /// entry still has to stay small: a field that grows it past 152 bytes
    /// needs a reason.
    #[test]
    fn row_cache_entry_stays_within_152_bytes() {
        assert!(
            core::mem::size_of::<RowCacheEntry>() <= 152,
            "RowCacheEntry is {} bytes",
            core::mem::size_of::<RowCacheEntry>()
        );
    }

    /// The table slot must stay one word: the null-pointer niche makes
    /// `Option<Box<_>>` the size of the pointer, so the empty slot costs
    /// nothing beyond it.
    #[test]
    fn row_cache_slot_is_one_word() {
        assert_eq!(
            core::mem::size_of::<Option<Box<RowCacheEntry>>>(),
            core::mem::size_of::<usize>(),
            "a cache table slot must be a single pointer"
        );
    }

    #[test]
    fn flatten_row_widths_skip_continuations_and_record_head_spans() {
        let mut buf = Buffer::new(20, 3);
        buf.insert_text(&text("a中b😀c"));

        let (rows, _cache, _) = buf.rows.split_mut();
        let entry = Buffer::flatten_row(&rows[0], &buf.clusters, UrlDetection::Disabled);

        assert_eq!(entry.chars.len(), 5, "continuation cells are skipped");
        assert_eq!(&entry.wide_heads[..], &[1, 3]);
    }

    #[test]
    fn merged_widths_use_zero_for_newline_separators() {
        let mut buf = Buffer::new(20, 3);
        buf.insert_text(&text("a中"));
        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_text(&text("😀b"));

        let (chars, _tags, row_offsets, _urls, widths) =
            buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        assert_parallel(&chars, &widths);
        let first_nl = row_offsets[1] - 1;
        assert!(matches!(chars[first_nl], TChar::NewLine));
        assert_eq!(widths[first_nl], 0);
        assert_eq!(&widths[..first_nl], &[1, 2]);
        assert_eq!(&widths[row_offsets[1]..row_offsets[1] + 2], &[2, 1]);
    }

    #[test]
    fn widths_parallel_chars_over_scrollback_windows() {
        let mut buf = Buffer::new(20, 4);
        for i in 0..30 {
            buf.insert_text(&text(&format!("{i}中😀x")));
            buf.handle_lf();
            buf.handle_cr();
        }
        let max = buf.max_scroll_offset();
        assert!(max > 0, "test needs scrollback");

        for offset in [0, 1, max / 2, max] {
            let (chars, _tags, _offsets, _urls, widths) =
                buf.visible_as_tchars_and_tags_extended_arc(offset, 0);
            assert_parallel(&chars, &widths);
        }

        // The full scrollback flatten shares the merge path.
        let visible_start = buf.visible_window_start(0);
        buf.ensure_decompressed(0..visible_start);
        let detection = buf.url_detection;
        let (rows, cache, _) = buf.rows.split_mut();
        let (chars, _tags, _offsets, _urls, widths) = Buffer::rows_as_tchars_and_tags_cached(
            &mut rows[..visible_start],
            &mut cache[..visible_start],
            &buf.clusters,
            detection,
        );
        assert!(chars.iter().any(|tc| matches!(tc, TChar::NewLine)));
        assert_parallel(&chars, &widths);
    }

    #[test]
    fn incremental_merge_rebuilds_widths_for_the_changed_suffix_only() {
        let mut buf = Buffer::new(10, 4);
        buf.insert_text(&text("aaa"));
        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_text(&text("bbb"));
        buf.set_cursor_pos(Some(0), Some(2));
        buf.insert_text(&text("ccc"));
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        // Dirty row 2 only: rows 0 and 1 come from the reused prefix.
        buf.set_cursor_pos(Some(0), Some(2));
        buf.insert_text(&text("中中"));
        let (chars, _tags, row_offsets, _urls, widths) =
            buf.visible_as_tchars_and_tags_extended_arc(0, 0);

        assert_parallel(&chars, &widths);
        let third = row_offsets[2];
        assert_eq!(&widths[third..third + 2], &[2, 2]);
        assert_eq!(&widths[..3], &[1, 1, 1], "reused prefix keeps its widths");
    }

    #[test]
    fn widths_are_reused_with_chars_on_the_clean_path() {
        let mut buf = Buffer::new(10, 3);
        buf.insert_text(&text("中a"));
        let first = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        let second = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        assert!(Arc::ptr_eq(&first.0, &second.0));
        assert!(Arc::ptr_eq(&first.4, &second.4));
    }
}

/// The per-cell U+10EEEE test `flatten_row` runs on every cell it flattens.
#[cfg(test)]
mod placeholder_cell_tests {
    use super::*;

    /// The cell for `s`, interned in `table` when it is too long to be inline.
    fn cell(s: &str, table: &mut ClusterTable) -> TChar {
        TChar::from_cluster(s, table)
    }

    /// U+10EEEE followed by `marks` U+0305 combining marks.
    fn placeholder_with_marks(marks: usize) -> String {
        let mut s = String::from('\u{10EEEE}');
        s.extend(std::iter::repeat_n('\u{0305}', marks));
        s
    }

    #[test]
    fn variants_that_cannot_hold_the_placeholder_are_not_placeholders() {
        let table = ClusterTable::new();
        assert!(!is_placeholder_cell(&TChar::Ascii(b'a'), &table));
        assert!(!is_placeholder_cell(&TChar::Space, &table));
        assert!(!is_placeholder_cell(&TChar::NewLine, &table));
    }

    #[test]
    fn short_and_non_placeholder_utf8_cells_are_not_placeholders() {
        let mut table = ClusterTable::new();
        for s in ["é", "中", "😀", "\u{10FFFF}"] {
            let tc = cell(s, &mut table);
            assert!(matches!(tc, TChar::Utf8(..)), "{s:?} is stored inline");
            assert!(!is_placeholder_cell(&tc, &table), "{s:?}");
        }
        // Only the lead byte of U+10EEEE, as a cell that is four bytes long.
        let lead_only = TChar::Utf8([0xF4, 0x8F, 0xBF, 0xBF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0], 4);
        assert!(!is_placeholder_cell(&lead_only, &table));
        let empty = TChar::Utf8([0; 14], 0);
        assert!(!is_placeholder_cell(&empty, &table));
    }

    #[test]
    fn the_placeholder_alone_or_with_inline_marks_is_a_placeholder() {
        let mut table = ClusterTable::new();
        for marks in 0..=5 {
            let tc = cell(&placeholder_with_marks(marks), &mut table);
            assert!(matches!(tc, TChar::Utf8(..)), "{marks} marks fit inline");
            assert!(is_placeholder_cell(&tc, &table), "{marks} marks");
        }
    }

    #[test]
    fn the_placeholder_with_marks_in_the_cluster_table_is_a_placeholder() {
        let mut table = ClusterTable::new();
        let tc = cell(&placeholder_with_marks(6), &mut table);
        assert!(matches!(tc, TChar::Cluster(_)), "six marks overflow inline");
        assert!(is_placeholder_cell(&tc, &table));
    }

    #[test]
    fn a_long_cluster_that_does_not_start_with_the_placeholder_is_not_one() {
        let mut table = ClusterTable::new();
        // A placeholder in the middle of a cluster is not a placeholder cell.
        let s = format!("a{}", placeholder_with_marks(6));
        let tc = cell(&s, &mut table);
        assert!(matches!(tc, TChar::Cluster(_)));
        assert!(!is_placeholder_cell(&tc, &table));
    }
}

/// How `extract_text` treats a logical line that soft-wrapped over several rows.
#[cfg(test)]
mod extract_wrapped_line_tests {
    use super::*;

    const WIDTH: usize = 10;

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    fn row(n: u64) -> RowNumber {
        RowNumber::new(n)
    }

    /// End the current logical line the way a shell does: LF then CR.
    fn hard_break(buf: &mut Buffer) {
        buf.handle_lf();
        buf.handle_cr();
    }

    /// A buffer holding `s` as one logical line, wrapped at `WIDTH`.
    fn buffer_with(s: &str) -> Buffer {
        let mut buf = Buffer::new(WIDTH, 3).with_scrollback_limit(200);
        buf.insert_text(&text(s));
        buf
    }

    const LONG: &str = "abcdefghijklmnopqrstuvwxy";

    #[test]
    fn a_wrapped_line_copied_whole_is_one_line() {
        let buf = buffer_with(LONG);
        assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine);
        assert_eq!(buf.rows[2].join, RowJoin::ContinueLogicalLine);

        assert_eq!(buf.extract_text(row(0), 0, row(2), WIDTH - 1), LONG);
    }

    #[test]
    fn a_wrapped_line_copied_from_mid_first_row_to_mid_third_row_is_one_line() {
        let buf = buffer_with(LONG);

        assert_eq!(
            buf.extract_text(row(0), 3, row(2), 2),
            "defghijklmnopqrstuvw"
        );
    }

    #[test]
    fn only_the_hard_break_between_two_wrapped_lines_is_a_newline() {
        let mut buf = Buffer::new(WIDTH, 3).with_scrollback_limit(200);
        buf.insert_text(&text("aaaaaaaaaaaaaaa"));
        hard_break(&mut buf);
        buf.insert_text(&text("bbbbbbbbbbbbbbb"));

        assert_eq!(
            buf.extract_text(row(0), 0, row(3), WIDTH - 1),
            "aaaaaaaaaaaaaaa\nbbbbbbbbbbbbbbb"
        );
    }

    #[test]
    fn blanks_at_the_wrap_point_are_kept() {
        let buf = buffer_with("abc       def");
        assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine);

        assert_eq!(
            buf.extract_text(row(0), 0, row(1), WIDTH - 1),
            "abc       def"
        );
    }

    #[test]
    fn blanks_at_a_hard_line_end_are_still_trimmed() {
        let mut buf = Buffer::new(WIDTH, 3).with_scrollback_limit(200);
        buf.insert_text(&text("abc   "));
        hard_break(&mut buf);
        buf.insert_text(&text("x"));

        assert_eq!(buf.extract_text(row(0), 0, row(1), WIDTH - 1), "abc\nx");
    }

    #[test]
    fn blanks_at_the_end_of_the_range_are_still_trimmed() {
        let buf = buffer_with("abc       def   ");

        assert_eq!(
            buf.extract_text(row(0), 0, row(1), WIDTH - 1),
            "abc       def"
        );
        // The range ends on the first row of the wrapped line: its trailing
        // blanks are the end of the copy, not a wrap.
        assert_eq!(buf.extract_text(row(0), 0, row(0), WIDTH - 1), "abc");
    }

    #[test]
    fn a_wide_glyph_wrapped_for_lack_of_room_leaves_no_stray_space() {
        // Nine narrow cells leave one column, which a two-column glyph cannot
        // use, so it wraps whole onto the next row.
        let buf = buffer_with("abcdefghiあz");
        assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine);

        let copied = buf.extract_text(row(0), 0, row(1), WIDTH - 1);
        assert_eq!(copied, "abcdefghiあz");
        assert!(!copied.contains(' '), "no padding blank is copied");
    }

    /// `prefix` narrow cells, then one text sizing block of `scale` and
    /// `width` holding `x`, in a ten-column buffer tall enough for the block.
    fn buffer_with_block(prefix: &str, scale: u8, width: u8) -> Buffer {
        use crate::buffer::multicell::MulticellBlock;
        use freminal_common::buffer_states::{
            cell_width::WidthSource,
            modes::irm::Irm,
            text_sizing::{TextScale, TextSizing},
        };

        let mut buf = Buffer::new(WIDTH, 6).with_scrollback_limit(200);
        buf.insert_text(&text(prefix));
        buf.insert_multicells(
            TextSizing {
                scale: TextScale::new(scale).expect("a valid scale"),
                ..TextSizing::default()
            },
            &[MulticellBlock {
                text: TChar::Ascii(b'x'),
                width,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
        buf
    }

    /// Copy the first logical line of `buf` whole.
    fn first_line(buf: &Buffer) -> String {
        buf.extract_text(row(0), 0, row(1), WIDTH - 1)
    }

    #[test]
    fn a_block_wrapped_for_lack_of_room_leaves_no_stray_space() {
        // (prefix, scale, width): the block covers scale * width columns and
        // the prefix leaves fewer than that.
        for (prefix, scale, width) in [
            ("abcdefghi", 1, 2),
            ("abcdefgh", 1, 3),
            ("abcdefg", 2, 2),
            ("abcdefghi", 2, 2),
        ] {
            let buf = buffer_with_block(prefix, scale, width);
            assert_eq!(
                buf.rows[1].join,
                RowJoin::ContinueLogicalLine,
                "setup {prefix} {scale} {width}"
            );
            assert!(
                buf.rows[0].stored_cell_count() < WIDTH,
                "setup: the first row is short"
            );
            let copied = first_line(&buf);
            assert_eq!(copied, format!("{prefix}x"), "{prefix} {scale} {width}");
        }
    }

    #[test]
    fn a_tail_wider_than_the_block_that_follows_it_copies_as_spaces() {
        // A full row, then a block on the next row, then the first row's
        // tail erased: five blank columns, more than the block's two.
        let mut buf = buffer_with_block("abcdefghij", 1, 2);
        assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine, "setup");
        buf.set_cursor_pos(Some(5), Some(0));
        buf.erase_line_to_end();
        assert_eq!(first_line(&buf), "abcde     x");
    }

    #[test]
    fn a_tail_as_wide_as_the_block_that_follows_it_copies_as_spaces() {
        // The block would have fit in the two erased columns, so it did not
        // wrap for lack of room: the gap is an erased tail.
        let mut buf = buffer_with_block("abcdefghij", 1, 2);
        buf.set_cursor_pos(Some(8), Some(0));
        buf.erase_line_to_end();
        assert_eq!(first_line(&buf), "abcdefgh  x");
    }

    /// Put the cursor on the first column of the second row, where the head
    /// that wrapped starts.
    fn on_the_wrapped_head(buf: &mut Buffer) {
        buf.set_cursor_pos(Some(0), Some(1));
    }

    #[test]
    fn a_gap_of_one_before_a_narrow_head_copies_as_a_space() {
        let mut buf = buffer_with("abcdefghi\u{4e2d}");
        on_the_wrapped_head(&mut buf);
        buf.insert_text(&text("kl"));

        assert_eq!(first_line(&buf), "abcdefghi kl");
    }

    /// The wrapped line with the tail of its first row erased from column 6.
    fn buffer_with_erased_first_row_tail() -> Buffer {
        let mut buf = buffer_with(LONG);
        buf.set_cursor_pos(Some(6), Some(0));
        buf.erase_line_to_end();
        assert_eq!(buf.rows[0].stored_cell_count(), 6, "the tail is not stored");
        assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine);
        buf
    }

    #[test]
    fn an_erased_tail_on_a_wrapping_row_copies_as_spaces() {
        let buf = buffer_with_erased_first_row_tail();

        assert_eq!(
            buf.extract_text(row(0), 0, row(2), WIDTH - 1),
            "abcdef    klmnopqrstuvwxy"
        );
    }

    #[test]
    fn erased_blanks_are_padded_only_inside_the_selection() {
        let buf = buffer_with_erased_first_row_tail();

        // Selection begins inside the stored text: the whole erased tail.
        assert_eq!(
            buf.extract_text(row(0), 3, row(2), 2),
            "def    klmnopqrstuvw"
        );
        // Selection begins inside the erased tail: only its columns 8 and 9.
        assert_eq!(buf.extract_text(row(0), 8, row(2), 2), "  klmnopqrstuvw");
        // A range ending on the wrapping row itself has no wrap to join.
        assert_eq!(buf.extract_text(row(0), 0, row(0), WIDTH - 1), "abcdef");
    }

    #[test]
    fn a_double_width_row_pads_to_its_own_wrap_column() {
        // A double-width row holds half as many columns, so it wraps at 5.
        let mut buf = Buffer::new(WIDTH, 3).with_scrollback_limit(200);
        buf.set_cursor_line_width(crate::row::LineWidth::DoubleWidth);
        buf.insert_text(&text("abcdefgh"));
        assert_eq!(buf.rows[1].join, RowJoin::ContinueLogicalLine);
        buf.set_cursor_pos(Some(3), Some(0));
        buf.erase_line_to_end();

        assert_eq!(buf.extract_text(row(0), 0, row(1), WIDTH - 1), "abc  fgh");
    }

    #[test]
    fn a_block_over_a_wrapped_line_is_still_one_line_per_row() {
        let buf = buffer_with(LONG);

        assert_eq!(
            buf.extract_block_text(row(0), 0, row(2), WIDTH - 1),
            "abcdefghij\nklmnopqrst\nuvwxy"
        );
        assert_eq!(
            buf.extract_block_text(row(0), 2, row(2), 4),
            "cde\nmno\nwxy"
        );
    }

    /// A wrapped line that has scrolled into scrollback, followed by enough
    /// output to leave it there.
    fn buffer_with_wrapped_line_in_scrollback() -> Buffer {
        let mut buf = buffer_with(LONG);
        for _ in 0..6 {
            hard_break(&mut buf);
            buf.insert_text(&text("q"));
        }
        assert!(
            buf.visible_window_start(0) >= 3,
            "the wrapped line must be wholly in scrollback"
        );
        buf
    }

    #[test]
    fn a_wrapped_line_in_compacted_scrollback_joins_the_same_way() {
        let mut buf = buffer_with_wrapped_line_in_scrollback();
        let _ = buf.compact_idle_scrollback(usize::MAX);
        assert!(buf.rows[0].is_compact() && buf.rows[2].is_compact());

        assert_eq!(buf.extract_text(row(0), 0, row(2), WIDTH - 1), LONG);
        assert_eq!(
            buf.extract_text(row(0), 3, row(2), 2),
            "defghijklmnopqrstuvw"
        );
    }

    #[test]
    fn a_wrapped_line_in_compressed_scrollback_joins_the_same_way() {
        let mut buf = buffer_with_wrapped_line_in_scrollback();
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let visible_start = buf.visible_window_start(0);
        assert!(buf.compress_scrollback_block(0, visible_start));
        assert!(buf.rows[0].is_evicted() && buf.rows[2].is_evicted());

        assert_eq!(buf.extract_text(row(0), 0, row(2), WIDTH - 1), LONG);
        assert_eq!(
            buf.extract_text(row(0), 3, row(2), 2),
            "defghijklmnopqrstuvw"
        );
    }

    #[test]
    fn a_wrapped_line_split_across_a_compressed_block_and_compact_rows_joins() {
        let mut buf = buffer_with_wrapped_line_in_scrollback();
        let _ = buf.compact_idle_scrollback(usize::MAX);
        // Rows 0 and 1 go into a block; the line's last row stays compact.
        assert!(buf.compress_scrollback_block(0, 2));
        assert!(buf.rows[1].is_evicted());
        assert!(!buf.rows[2].is_evicted());

        assert_eq!(buf.extract_text(row(0), 0, row(2), WIDTH - 1), LONG);
    }
}

#[cfg(test)]
mod block_text_tests {
    use super::*;
    use crate::buffer::multicell::MulticellBlock;
    use freminal_common::buffer_states::{
        cell_width::WidthSource,
        modes::irm::Irm,
        text_sizing::{TextScale, TextSizing},
    };

    fn row(n: u64) -> RowNumber {
        RowNumber::new(n)
    }

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    fn tall() -> TextSizing {
        TextSizing {
            scale: TextScale::new(2).unwrap(),
            ..TextSizing::default()
        }
    }

    /// Write the block `X`, 2 columns by 2 rows, with its top-left cell at
    /// (`col`, `row`).
    fn put_block(buf: &mut Buffer, col: usize, row: usize) {
        buf.set_cursor_pos(Some(col), Some(row));
        buf.insert_multicells(
            tall(),
            &[MulticellBlock {
                text: TChar::Ascii(b'X'),
                width: 1,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
    }

    /// `ab` then the block at columns 2 and 3 of rows 0 and 1, then `cd` after
    /// it on row 0 and `ef`, `gh` on either side of its lower row.
    fn buffer_with_block() -> Buffer {
        let mut buf = Buffer::new(20, 6);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_text(&text("ab"));
        put_block(&mut buf, 2, 0);
        buf.insert_text(&text("cd"));
        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_text(&text("ef"));
        buf.set_cursor_pos(Some(4), Some(1));
        buf.insert_text(&text("gh"));
        buf
    }

    #[test]
    fn a_linear_selection_with_the_top_left_cell_copies_the_text_once() {
        let buf = buffer_with_block();
        assert_eq!(buf.extract_text(row(0), 0, row(1), 19), "abXcd\nefgh");
        assert_eq!(buf.extract_text(row(0), 2, row(0), 2), "X");
        assert_eq!(buf.extract_text(row(0), 2, row(0), 3), "X");
    }

    #[test]
    fn a_linear_selection_without_the_top_left_cell_copies_the_block_where_it_reaches_it() {
        let buf = buffer_with_block();
        assert_eq!(buf.extract_text(row(0), 3, row(1), 19), "Xcd\nefgh");
        assert_eq!(buf.extract_text(row(1), 0, row(1), 19), "efXgh");
        assert_eq!(buf.extract_text(row(1), 2, row(1), 3), "X");
        assert_eq!(buf.extract_text(row(0), 3, row(0), 3), "X");
        // A range that stops short of the block leaves it out.
        assert_eq!(buf.extract_text(row(1), 0, row(1), 1), "ef");
        assert_eq!(buf.extract_text(row(0), 4, row(0), 5), "cd");
    }

    #[test]
    fn a_rectangular_selection_with_the_top_left_cell_copies_the_text_once() {
        let buf = buffer_with_block();
        assert_eq!(buf.extract_block_text(row(0), 2, row(1), 3), "X\n");
        assert_eq!(
            buf.extract_block_text(row(0), 1, row(1), 4),
            "bXc
fg"
        );
    }

    #[test]
    fn a_rectangular_selection_without_the_top_left_cell_copies_the_block_where_it_reaches_it() {
        let buf = buffer_with_block();
        assert_eq!(buf.extract_block_text(row(0), 3, row(1), 3), "X\n");
        assert_eq!(buf.extract_block_text(row(1), 2, row(1), 3), "X");
        assert_eq!(buf.extract_block_text(row(0), 3, row(1), 4), "Xc\ng");
        // A rectangle clear of the block leaves it out.
        assert_eq!(buf.extract_block_text(row(0), 4, row(1), 5), "cd\ngh");
    }

    #[test]
    fn a_block_whose_top_row_was_evicted_copies_nothing() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(2);
        put_block(&mut buf, 2, 0);
        while buf.rows.base() == RowNumber::ZERO {
            buf.handle_lf();
        }
        assert_eq!(buf.rows.base(), row(1));
        let last = u64::try_from(buf.rows.len()).unwrap();
        assert!(
            buf.extract_text(row(1), 0, row(last), 19)
                .chars()
                .all(|c| c == '\n')
        );
        assert!(
            buf.extract_block_text(row(1), 0, row(last), 19)
                .chars()
                .all(|c| c == '\n')
        );
        let (chars, ..) = buf.visible_as_tchars_and_tags_full_merge(0);
        assert!(!chars.contains(&TChar::Ascii(b'X')));
    }

    #[test]
    fn a_block_in_compressed_scrollback_copies_once() {
        let mut buf = buffer_with_block();
        for _ in 0..40 {
            buf.handle_lf();
        }
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let visible_start = buf.visible_window_start(0);
        assert!(buf.compress_scrollback_block(0, visible_start.min(256)));
        assert_eq!(buf.extract_text(row(0), 0, row(1), 19), "abXcd\nefgh");
    }

    /// Write a block of `x`, `scale` rows tall and `scale * width` columns
    /// wide, with its top-left cell at (`col`, `row`).
    fn put_sized(buf: &mut Buffer, col: usize, row: usize, scale: u8, width: u8) {
        buf.set_cursor_pos(Some(col), Some(row));
        buf.insert_multicells(
            TextSizing {
                scale: TextScale::new(scale).unwrap(),
                ..TextSizing::default()
            },
            &[MulticellBlock {
                text: TChar::Ascii(b'x'),
                width,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
    }

    /// Copy `buf` as it is, then again with its first `rows` rows compacted
    /// and in a compressed block, and check `check` both times.
    fn live_and_compressed(mut buf: Buffer, rows: usize, check: impl Fn(&Buffer)) {
        check(&buf);
        buf.set_cursor_pos(Some(0), Some(buf.terminal_height() - 1));
        // One line feed per row puts those rows in the scrollback without
        // evicting any of them.
        for _ in 0..rows {
            buf.handle_lf();
        }
        let _ = buf.compact_idle_scrollback(usize::MAX);
        assert!(buf.compress_scrollback_block(0, rows));
        check(&buf);
    }

    /// Row 0 is `abcdefghij` and row 1 is `k` followed, on columns 8 and 9,
    /// by the lower half of a block whose top row was evicted. A second block,
    /// one row tall and as wide, is then written on row 0 above that half.
    fn another_block_above_a_lower_half() -> Buffer {
        let mut buf = Buffer::new(10, 3).with_scrollback_limit(2);
        put_sized(&mut buf, 8, 0, 2, 1);
        for _ in 0..5 {
            buf.handle_lf();
        }
        buf.unscroll_n(2);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_lines(1);
        buf.set_cursor_pos(Some(0), Some(0));
        buf.insert_text(&text("abcdefghijk"));
        put_sized(&mut buf, 8, 0, 1, 2);

        let below = buf.rows[1].resolve_cell(8).multicell();
        assert_eq!(below.map(MulticellGeometry::dy), Some(1), "setup");
        buf
    }

    #[test]
    fn a_lower_half_under_another_block_copies_none_of_its_text() {
        live_and_compressed(another_block_above_a_lower_half(), 2, |buf| {
            let (top, below) = (buf.row_number_at(0), buf.row_number_at(1));
            assert_eq!(buf.extract_text(below, 0, below, 9), "k");
            assert_eq!(buf.extract_block_text(below, 8, below, 9), "");
            // The block above still copies its own text, once.
            assert_eq!(buf.extract_text(top, 0, below, 9), "abcdefghxk");
        });
    }

    /// A scale 2, width 1 block at columns 2 and 3 of rows 0 and 1 whose top
    /// row is replaced by the top row of another block of scale 2.
    fn top_row_from_another_block(col: usize, width: u8) -> Buffer {
        let mut buf = Buffer::new(20, 3);
        put_sized(&mut buf, 2, 0, 2, 1);
        let mut other = Buffer::new(20, 3);
        put_sized(&mut other, col, 0, 2, width);
        buf.rows[0] = other.rows[0].clone();
        buf
    }

    #[test]
    fn a_lower_half_under_a_block_of_another_width_copies_nothing() {
        live_and_compressed(top_row_from_another_block(2, 2), 2, |buf| {
            assert_eq!(buf.extract_text(row(1), 0, row(1), 19), "");
            assert_eq!(buf.extract_block_text(row(1), 2, row(1), 3), "");
        });
    }

    #[test]
    fn a_lower_half_under_a_block_at_another_column_copies_nothing() {
        live_and_compressed(top_row_from_another_block(0, 2), 2, |buf| {
            assert_eq!(buf.extract_text(row(1), 0, row(1), 19), "");
            assert_eq!(buf.extract_block_text(row(1), 2, row(1), 3), "");
        });
    }

    /// A scale 3 block at columns 2 to 4 of rows 0 to 2, with the rows named
    /// in `replaced` blanked.
    fn three_row_block_without(replaced: &[usize]) -> Buffer {
        let mut buf = Buffer::new(20, 4);
        put_sized(&mut buf, 2, 0, 3, 1);
        for &index in replaced {
            buf.rows[index] = Buffer::new(20, 1).rows[0].clone();
        }
        buf
    }

    #[test]
    fn a_block_missing_its_middle_row_copies_nothing_from_its_last_row() {
        live_and_compressed(three_row_block_without(&[1]), 3, |buf| {
            assert_eq!(buf.extract_text(row(2), 0, row(2), 19), "");
            assert_eq!(buf.extract_block_text(row(2), 2, row(2), 4), "");
        });
    }

    #[test]
    fn a_whole_block_copied_from_its_lower_rows_gives_its_text_once() {
        live_and_compressed(three_row_block_without(&[]), 3, |buf| {
            assert_eq!(buf.extract_text(row(2), 0, row(2), 19), "  x");
            assert_eq!(buf.extract_text(row(1), 0, row(2), 19), "  x\n");
            assert_eq!(buf.extract_block_text(row(1), 3, row(2), 4), "x\n");
        });
    }

    #[test]
    fn a_block_missing_lower_rows_still_copies_from_the_rows_down_to_them() {
        live_and_compressed(three_row_block_without(&[2]), 3, |buf| {
            assert_eq!(buf.extract_text(row(0), 0, row(0), 19), "  x");
            assert_eq!(buf.extract_text(row(1), 0, row(1), 19), "  x");
        });
        live_and_compressed(three_row_block_without(&[1, 2]), 3, |buf| {
            assert_eq!(buf.extract_text(row(0), 0, row(0), 19), "  x");
        });
    }

    #[test]
    fn the_flattened_text_of_a_block_is_its_top_left_cell_only() {
        let mut buf = buffer_with_block();
        let (chars, _, offsets, ..) = buf.visible_as_tchars_and_tags_full_merge(0);
        let x = chars.iter().filter(|c| **c == TChar::Ascii(b'X')).count();
        assert_eq!(x, 1, "the text appears once in the corpus");
        // Row 0 is a, b, X, c, d: five entries before its end.
        assert_eq!(offsets[1] - offsets[0], 6);
        let (_, _, _, _, widths) = buf.visible_as_tchars_tags_widths_full_merge(0);
        assert_eq!(widths.len(), chars.len());
    }

    #[test]
    fn rows_without_blocks_flatten_and_copy_as_before() {
        let mut buf = Buffer::new(20, 3);
        buf.insert_text(&text("plain text"));
        assert_eq!(buf.extract_text(row(0), 0, row(0), 19), "plain text");
        assert_eq!(buf.extract_block_text(row(0), 2, row(0), 4), "ain");
        let (chars, ..) = buf.visible_as_tchars_and_tags_full_merge(0);
        assert_eq!(chars.iter().filter(|c| **c != TChar::NewLine).count(), 10);
    }
}

#[cfg(test)]
mod block_span_tests {
    use super::*;
    use crate::buffer::multicell::MulticellBlock;
    use freminal_common::buffer_states::{
        cell_width::WidthSource,
        modes::irm::Irm,
        text_sizing::{FractionalScale, TextScale, TextSizing},
    };

    fn row(n: u64) -> RowNumber {
        RowNumber::new(n)
    }

    fn text(s: &str) -> Vec<TChar> {
        s.chars().map(TChar::from).collect()
    }

    fn tall(fraction: Option<FractionalScale>) -> TextSizing {
        TextSizing {
            scale: TextScale::new(2).unwrap(),
            fractional: fraction,
            ..TextSizing::default()
        }
    }

    /// Write the block `X`, 2 columns by 2 rows, with its top-left cell at
    /// (`col`, `row`).
    fn put_block(buf: &mut Buffer, col: usize, row: usize, fraction: Option<FractionalScale>) {
        buf.set_cursor_pos(Some(col), Some(row));
        buf.insert_multicells(
            tall(fraction),
            &[MulticellBlock {
                text: TChar::Ascii(b'X'),
                width: 1,
                source: WidthSource::Explicit,
            }],
            Irm::Replace,
        );
    }

    /// Text on rows 0 to 4, so the epochs of a block written over rows 1 and 2
    /// have rows on both sides to stay unchanged.
    fn buffer_of_text() -> Buffer {
        let mut buf = Buffer::new(12, 5);
        for line in 0..5 {
            buf.set_cursor_pos(Some(0), Some(line));
            buf.insert_text(&text("abcdefgh"));
        }
        buf
    }

    /// Flatten the visible window the way a snapshot does and return its row
    /// epochs.
    fn epochs(buf: &mut Buffer) -> Arc<[u64]> {
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        buf.visible_row_epochs(0, 0)
    }

    /// The columns before entry `index` of window row `row`, from the widths.
    fn column_of(buf: &mut Buffer, row: usize, index: usize) -> usize {
        let (_, _, offsets, _, widths) = buf.visible_as_tchars_tags_widths_full_merge(0);
        let first = offsets[row];
        widths[first..first + index]
            .iter()
            .map(|w| usize::from(*w))
            .sum()
    }

    #[test]
    fn the_block_entry_spans_its_columns_on_every_row_and_text_after_it_lands_right() {
        let mut buf = Buffer::new(20, 4);
        buf.insert_text(&text("ab"));
        put_block(&mut buf, 2, 0, None);
        buf.insert_text(&text("cd"));
        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_text(&text("ef"));
        buf.set_cursor_pos(Some(4), Some(1));
        buf.insert_text(&text("gh"));

        let (chars, _, offsets, _, widths) = buf.visible_as_tchars_tags_widths_full_merge(0);
        // Top row: the text, two columns wide.
        assert_eq!(chars[offsets[0] + 2], TChar::Ascii(b'X'));
        assert_eq!(widths[offsets[0] + 2], 2);
        // Lower row: one space, two columns wide, never the text again.
        assert_eq!(chars[offsets[1] + 2], TChar::Space);
        assert_eq!(widths[offsets[1] + 2], 2);
        // The text after the block starts at column 4 on both rows.
        assert_eq!(chars[offsets[0] + 3], TChar::Ascii(b'c'));
        assert_eq!(column_of(&mut buf, 0, 3), 4);
        assert_eq!(chars[offsets[1] + 3], TChar::Ascii(b'g'));
        assert_eq!(column_of(&mut buf, 1, 3), 4);
    }

    #[test]
    fn a_block_has_one_span_per_row_it_covers() {
        let mut buf = Buffer::new(20, 4);
        buf.insert_text(&text("ab"));
        put_block(&mut buf, 2, 0, None);
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        let spans = buf.visible_multicell_spans(0, 0);
        assert_eq!(spans.len(), 2);
        for (dy, span) in spans.iter().enumerate() {
            assert_eq!(span.row, row(u64::try_from(dy).unwrap()));
            assert_eq!(usize::from(span.dy), dy);
            assert_eq!(span.col, 2);
            assert_eq!(span.columns, 2);
            assert_eq!(span.text, TChar::Ascii(b'X'));
            assert_eq!(span.sizing.scale, TextScale::new(2).unwrap());
        }
    }

    #[test]
    fn a_window_without_a_block_carries_the_shared_empty_list() {
        let mut buf = buffer_of_text();
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        assert!(Arc::ptr_eq(
            &buf.visible_multicell_spans(0, 0),
            &MulticellSpan::none()
        ));
    }

    #[test]
    fn writing_and_erasing_a_block_changes_the_epoch_of_each_of_its_rows_and_no_other() {
        let mut buf = buffer_of_text();
        let before = epochs(&mut buf);

        put_block(&mut buf, 3, 1, None);
        let written = epochs(&mut buf);
        for r in 0..5 {
            let changed = before[r] != written[r];
            assert_eq!(changed, r == 1 || r == 2, "row {r} after the write");
        }

        // Ordinary text over the block's top-left cell erases it on every row.
        buf.set_cursor_pos(Some(3), Some(1));
        buf.insert_text(&text("Z"));
        let erased = epochs(&mut buf);
        for r in 0..5 {
            let changed = written[r] != erased[r];
            assert_eq!(changed, r == 1 || r == 2, "row {r} after the erase");
        }
        assert!(buf.visible_multicell_spans(0, 0).is_empty());
    }

    #[test]
    fn rewriting_a_block_to_another_size_with_the_same_text_changes_each_row() {
        let mut buf = buffer_of_text();
        put_block(&mut buf, 3, 1, None);
        let first = epochs(&mut buf);
        let (chars_a, _, _, _, widths_a) = buf.visible_as_tchars_tags_widths_full_merge(0);

        // The same characters and widths, drawn at another fractional scale.
        // A block drawn over another moves past it, so the first is erased
        // (before any frame is flattened) and the second takes its place.
        buf.set_cursor_pos(Some(3), Some(1));
        buf.insert_text(&text("Z"));
        put_block(&mut buf, 3, 1, FractionalScale::new(1, 2));
        let second = epochs(&mut buf);
        let (chars_b, _, _, _, widths_b) = buf.visible_as_tchars_tags_widths_full_merge(0);

        assert_eq!(chars_a, chars_b);
        assert_eq!(widths_a, widths_b);
        for r in 0..5 {
            let changed = first[r] != second[r];
            assert_eq!(changed, r == 1 || r == 2, "row {r}");
        }
    }

    #[test]
    fn an_unchanged_window_hands_out_the_same_list() {
        let mut buf = buffer_of_text();
        put_block(&mut buf, 3, 1, None);
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        let first = buf.visible_multicell_spans(0, 0);
        assert_eq!(first.len(), 2);

        // Nothing changed.
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        assert!(Arc::ptr_eq(&first, &buf.visible_multicell_spans(0, 0)));

        // A row elsewhere changed, so the window was merged again, and the
        // block slices are the same ones.
        buf.set_cursor_pos(Some(0), Some(4));
        buf.insert_text(&text("zzz"));
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        assert!(Arc::ptr_eq(&first, &buf.visible_multicell_spans(0, 0)));

        // A change to the block itself is a new list.
        put_block(&mut buf, 5, 1, None);
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        assert!(!Arc::ptr_eq(&first, &buf.visible_multicell_spans(0, 0)));
    }

    #[test]
    fn a_format_tag_never_spans_a_block_and_its_neighbour() {
        let mut buf = Buffer::new(20, 4);
        buf.insert_text(&text("ab"));
        put_block(&mut buf, 2, 0, None);
        buf.insert_text(&text("cd"));
        buf.set_cursor_pos(Some(0), Some(1));
        buf.insert_text(&text("efghij"));

        let (_, tags, offsets, ..) = buf.visible_as_tchars_and_tags_full_merge(0);
        // Row 0 is a, b, X, c, d: the block is entry 2.
        assert!(
            tags.iter().any(|t| t.start == 2 && t.end == 3),
            "the block is a run of its own: {tags:?}"
        );
        // The row after a block row starts a run of its own.
        assert!(
            tags.iter().any(|t| t.start == offsets[1]),
            "row 1 starts a run: {tags:?}"
        );
        // Every format here is the default one: with no block, one tag would
        // cover the whole row.
        let mut plain = Buffer::new(20, 4);
        plain.insert_text(&text("abXcd"));
        let (_, plain_tags, ..) = plain.visible_as_tchars_and_tags_full_merge(0);
        assert_eq!(plain_tags.iter().filter(|t| t.start < 5).count(), 1);
    }

    #[test]
    fn a_scrolled_back_window_carries_the_spans_of_the_rows_it_shows() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(50);
        put_block(&mut buf, 2, 0, None);
        for _ in 0..8 {
            buf.handle_lf();
            buf.handle_cr();
            buf.insert_text(&text("line"));
        }
        let first = buf.rows.base();

        // Live: the block scrolled out of the window.
        let _ = buf.visible_as_tchars_and_tags_extended_arc(0, 0);
        assert!(buf.visible_multicell_spans(0, 0).is_empty());

        // Scrolled to the top: the block is on the first two rows shown.
        let offset = buf.max_scroll_offset();
        let _ = buf.visible_as_tchars_and_tags_extended_arc(offset, 0);
        let spans = buf.visible_multicell_spans(offset, 0);
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].row, first);
        assert_eq!(spans[1].row, first.saturating_add(1));
        assert_eq!((spans[0].dy, spans[1].dy), (0, 1));

        // Scrolled so that only the block's lower row is shown.
        let _ = buf.visible_as_tchars_and_tags_extended_arc(offset - 1, 0);
        let spans = buf.visible_multicell_spans(offset - 1, 0);
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].dy, 1);
        assert_eq!(spans[0].row, first.saturating_add(1));
    }

    #[test]
    fn spans_survive_compression_of_the_scrollback() {
        let mut buf = Buffer::new(20, 3).with_scrollback_limit(50);
        put_block(&mut buf, 2, 0, None);
        for _ in 0..8 {
            buf.handle_lf();
            buf.handle_cr();
            buf.insert_text(&text("line"));
        }
        let _ = buf.compact_idle_scrollback(usize::MAX);
        let offset = buf.max_scroll_offset();
        // The fallback path (no merge of this window yet) reads the cells.
        let spans = buf.visible_multicell_spans(offset, 0);
        assert_eq!(spans.len(), 2);
        let _ = buf.visible_as_tchars_and_tags_extended_arc(offset, 0);
        assert_eq!(buf.visible_multicell_spans(offset, 0), spans);
    }
}
