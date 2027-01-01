// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Inline image placement and management for the terminal buffer.
//!
//! This module contains methods for placing, deleting, moving and querying
//! image placements within the buffer, including support for the Kitty
//! graphics protocol, sixel and iTerm2 inline images. A placement is a record
//! in the placement store; no protocol stamps a cell.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use conv2::ValueFrom;
use freminal_common::buffer_states::{
    buffer_type::BufferType, cursor::CursorPos, row_number::RowNumber,
    unicode_placeholder::ResolvedPlaceholder,
};

use crate::{
    image_store::{
        FIRST_AUTO_IMAGE_ID, ImageProtocol, ImageStore, InlineImage, SourceCrop, SubCellOffset,
    },
    placement_store::{
        InsertOutcome, MAX_PLACEMENT_EXTENT, PlaceholderRun, Placement, PlacementAnchor,
        PlacementError, PlacementEvictions, PlacementInstance, PlacementKey as StorePlacementKey,
        PlacementSelector, PlacementSize, PlacementStore, PlacementsGeneration, RemovalCause,
        RemovedPlacement, RemovedPlacements, RemovedVirtuals, ResolvedPlacement, RowClip,
        StoredPlacement, VirtualPlacement, VirtualPolicy,
    },
    row::{RowJoin, RowOrigin},
};

use super::flatten::row_placeholders;
use super::{Buffer, ReflowRemap};

/// Where the image a placement shows comes from.
enum ImageSource {
    /// A new image: stored when the placement is made.
    New(InlineImage),
    /// An image the store already holds, by id: placed without being copied or
    /// stored again.
    Stored(u64),
}

impl ImageSource {
    const fn id(&self) -> u64 {
        match self {
            Self::New(image) => image.id,
            Self::Stored(id) => *id,
        }
    }
}

/// Where [`Buffer::place_image`] anchors the image it places.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImagePlacementMode {
    /// Anchor at the cursor, grow and scroll the buffer to make room for the
    /// image, and leave the cursor on the row below it (kitty, iTerm2, and
    /// sixel with scrolling on).
    Inline,
    /// Anchor at row 0, column 0 of the visible screen (sixel with scrolling
    /// off, DECSDM `?80 h`). The image is clipped to the visible rows and
    /// width, the buffer is never grown or scrolled, and the cursor does not
    /// move.
    FixedOrigin,
}

/// Where the cursor ends up after an inline image is placed.
///
/// Each graphics protocol has its own rule, so the caller passes it to
/// [`Buffer::place_image_with_cursor`]; [`ImagePlacementMode::FixedOrigin`]
/// never moves the cursor whatever this says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementCursor {
    /// Past the image's rectangle: right by its columns and down by its rows.
    /// When that column is past the last one the cursor wraps to column 0 of
    /// that row, and when the row is past the bottom of the scroll region the
    /// region scrolls up to make room and the cursor ends on its bottom row
    /// (the kitty graphics protocol with `C=0`).
    AfterRectangle,
    /// Column 0 of the row below the image, appending a blank row when none
    /// exists there (sixel and iTerm2 inline images).
    BelowImage,
    /// Exactly where it was, and nothing else moves either: no room is made,
    /// so no row is appended past the screen and nothing scrolls. An image
    /// that reaches past the bottom of the screen is clipped there, and is
    /// recorded at the cursor's row with its full size (the kitty graphics
    /// protocol with `C=1`).
    Unmoved,
    /// Makes room and scrolls exactly as [`Self::BelowImage`] does, then puts
    /// the cursor back on the row and column it started on, wherever the
    /// scroll took that row (the iTerm2 `doNotMoveCursor` argument).
    RestoreAfterPlacing,
}

/// How far an inline image's rows may push the screen up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowGrowth {
    /// The image's rows, and the cursor row below them, are appended to the
    /// buffer as needed, scrolling the screen the way line feeds do.
    ScrollScreen,
    /// No row is appended past the end of the screen (rows a young buffer has
    /// not created yet are, up to the screen's height), and an image taller
    /// than the room is clipped. Room was made inside the scroll region, or
    /// none is made at all.
    WithinScreen,
}

/// Where an inline image's rows start, once room has been made for it.
#[derive(Debug, Clone, Copy)]
struct InlineRoom {
    /// Retained index of the image's top row.
    origin_idx: usize,
    /// How the buffer may grow to hold the image.
    growth: RowGrowth,
    /// The bottom margin's row, when the cursor must not end below it.
    cursor_cap: Option<RowNumber>,
    /// The rows of the image's rectangle that fall outside the page area it was
    /// placed in, which the placement records as already cut. Empty unless the
    /// image is taller than the scroll region it was made room in.
    cut: RowClip,
}

/// Everything [`Buffer::place_image`] needs to know about an image besides the
/// image itself and the caller's scroll offset: how it is identified on the
/// wire, how it is drawn, and where it is anchored.
///
/// The fields other than `mode` and `size` are recorded on the placement;
/// `mode` only steers placement. `size` is the placement's own size: the cells
/// it covers, and the size it is recorded with. The image carries no size of
/// its own, so two placements of one image can differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceImageRequest {
    pub protocol: ImageProtocol,
    pub image_number: Option<u32>,
    pub placement_id: Option<u32>,
    pub z_index: i32,
    pub source_crop: Option<SourceCrop>,
    /// The per-display placement-instance id minted for this put.
    pub placement_instance: u64,
    pub subcell_offset: Option<SubCellOffset>,
    pub mode: ImagePlacementMode,
    /// The footprint in cells and how the image fills it.
    pub size: PlacementSize,
}

/// Result of [`Buffer::place_image`]: the scroll offset adjustment made by
/// scrollback trimming, plus the TRUE origin of the image.
///
/// `origin_row`/`origin_col` reflect where the image's top-left cell
/// actually landed. `origin_row` is a stable [`RowNumber`]: it names the row
/// itself, so it stays correct however many rows an
/// `enforce_scrollback_limit` drain during this call (or a later eviction)
/// removes above it. Convert it to a retained index with
/// [`Buffer::row_index_of`]; `None` means the row has since been evicted.
/// Callers that need to record a placement's origin (e.g. Kitty
/// relative-placement parents) must use these fields rather than
/// re-reading the cursor before calling `place_image`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceImageResult {
    /// The (possibly adjusted) scroll offset, mirroring the value
    /// previously returned directly by `place_image`.
    pub scroll_offset: usize,
    /// The logical row number at which the image's top-left cell was
    /// actually placed.
    pub origin_row: RowNumber,
    /// The column at which the image's top-left cell was actually placed.
    pub origin_col: usize,
    /// The placement instance id this call recorded the placement under —
    /// echoed back from the caller-supplied `placement_instance` argument (or
    /// the instance the store already holds under the request's named key), so
    /// the caller can refer to the placement without keeping a second copy
    /// around.
    pub placement_instance: u64,
    /// How many placements recording this one evicted to stay within the
    /// store's cap. Zero when the call recorded nothing or nothing was over
    /// the cap.
    pub evictions: PlacementEvictions,
}

/// The virtual placement a placeholder names, as a run needs it: its instance
/// and its size in columns and rows; `None` when it names none.
type NamedVirtual = Option<(PlacementInstance, (u32, u32))>;

/// `n` as a `u32`, saturating at `u32::MAX` for a value that does not fit.
///
/// Placement sizes and origin columns are stored as `u32`; a terminal is never
/// that wide, so saturation only ever applies to a corrupt request.
fn saturating_u32(n: usize) -> u32 {
    u32::value_from(n).unwrap_or(u32::MAX)
}

/// The size of a placement that covers `cols` x `rows` cells and draws its
/// image at its native pixel size: what a sixel image, or a kitty put with
/// neither `c` nor `r`, records. For tests that place an image of a known cell
/// footprint.
#[cfg(test)]
pub fn native_size(cols: usize, rows: usize) -> PlacementSize {
    PlacementSize {
        cols: saturating_u32(cols),
        rows: saturating_u32(rows),
        mode: crate::image_store::ImageSizeMode::NativePixels,
    }
}

/// The first row an absolutely anchored placement covers: its origin row
/// moved down by the rows a scroll clipped from its top. `None` for a relative
/// anchor, whose rows depend on its parent.
fn first_covered_row(placement: &Placement) -> Option<RowNumber> {
    let PlacementAnchor::Absolute { origin_row, .. } = placement.anchor else {
        return None;
    };
    let clipped = usize::value_from(placement.clip.top).unwrap_or(usize::MAX);
    Some(origin_row.saturating_add(clipped))
}

/// The last row an absolutely anchored placement covers (its origin row for a
/// placement no taller than one row), after the rows a scroll clipped from its
/// bottom, or `None` for a relative anchor, whose rows depend on its parent.
fn last_covered_row(placement: &Placement) -> Option<RowNumber> {
    let PlacementAnchor::Absolute { origin_row, .. } = placement.anchor else {
        return None;
    };
    let extra_rows = placement
        .size
        .rows
        .saturating_sub(1)
        .saturating_sub(placement.clip.bottom);
    let extra_rows = usize::value_from(extra_rows).unwrap_or(usize::MAX);
    Some(origin_row.saturating_add(extra_rows))
}

/// The last row a resolved placement covers (its origin row for a placement no
/// taller than one row), after the rows a scroll clipped from its bottom.
///
/// The resolved counterpart of [`last_covered_row`], so a relative placement
/// has one too. Unlike [`resolved_covered_rows`] it names a row even for a
/// placement the clip covers entirely, as [`last_covered_row`] does.
fn last_row_of_resolved(placement: &ResolvedPlacement) -> RowNumber {
    let extra_rows = placement
        .size
        .rows
        .saturating_sub(1)
        .saturating_sub(placement.clip.bottom);
    let extra_rows = usize::value_from(extra_rows).unwrap_or(usize::MAX);
    placement.origin_row.saturating_add(extra_rows)
}

/// The first and last rows a resolved placement still shows, after the rows a
/// scroll clipped from its top and bottom, or `None` when nothing of it is
/// left (a placement with no rows, or one the clip covers entirely).
///
/// Unlike [`first_covered_row`] / [`last_covered_row`] this works from a
/// [`ResolvedPlacement`], so it also covers a relative placement once its
/// origin is known.
fn resolved_covered_rows(placement: &ResolvedPlacement) -> Option<(RowNumber, RowNumber)> {
    if placement.clip.covers_all_of(placement.size.rows) {
        return None;
    }
    let first = usize::value_from(placement.clip.top).unwrap_or(usize::MAX);
    // `covers_all_of` is false, so `rows - 1 - bottom >= top >= 0`.
    let last = placement
        .size
        .rows
        .saturating_sub(1)
        .saturating_sub(placement.clip.bottom);
    let last = usize::value_from(last).unwrap_or(usize::MAX);
    Some((
        placement.origin_row.saturating_add(first),
        placement.origin_row.saturating_add(last),
    ))
}

/// Whether `row` is one of the rows a resolved placement still shows.
fn shows_row(placement: &ResolvedPlacement, row: RowNumber) -> bool {
    resolved_covered_rows(placement).is_some_and(|(first, last)| {
        first.is_alternate() == row.is_alternate() && first <= row && row <= last
    })
}

/// Whether column `col` lies in a resolved placement's footprint, which starts
/// at its origin column (possibly left of column 0) and is at least one cell
/// wide.
fn spans_column(placement: &ResolvedPlacement, col: usize) -> bool {
    let first = placement.origin_col;
    let last = first.saturating_add(i64::from(placement.size.cols.max(1)) - 1);
    let col = i64::value_from(col).unwrap_or(i64::MAX);
    first <= col && col <= last
}

/// The first and last rows a resolved placement can draw on: the rows it still
/// shows ([`resolved_covered_rows`]) plus, when its sub-cell `y` offset is
/// non-zero, the row below, because a placement shifted down by part of a cell
/// spills its last row into the next one.
///
/// The one definition of a placement's extent for everything that has to agree
/// about which rows it touches: the snapshot's placement list and the per-row
/// damage marks both use it, so a pixel the damage model reports as changed is
/// always one the list lets the consumer draw.
pub(in crate::buffer) fn resolved_touched_rows(
    placement: &ResolvedPlacement,
) -> Option<(RowNumber, RowNumber)> {
    let (first, last) = resolved_covered_rows(placement)?;
    let spills = placement.subcell_offset.is_some_and(|offset| offset.y > 0);
    Some((first, if spills { last.saturating_add(1) } else { last }))
}

/// Where a placement's origin goes through `remap`: the origin row and column
/// after the reflow, or `None` when the placement is lost.
///
/// Follows the cell at (`old_col`, the placement's first row that is still
/// retained and shown) and moves the result back up by the rows between that
/// row and the origin. See [`Buffer::remap_placements`].
fn remapped_origin(
    placement: &Placement,
    origin_row: RowNumber,
    old_col: usize,
    remap: &ReflowRemap,
) -> Option<(RowNumber, usize)> {
    let shown_first = first_covered_row(placement)?;
    let shown_last = last_covered_row(placement)?;
    let anchor = remap.first_retained(shown_first);
    if anchor > shown_last {
        return None;
    }
    let (new_anchor, new_col) = remap.map_cell(anchor, old_col)?;
    // `anchor` is at or after `origin_row`, in its namespace.
    let above = anchor.get().checked_sub(origin_row.get())?;
    let new_origin = new_anchor.checked_offset(-i64::value_from(above).ok()?)?;
    Some((new_origin, new_col))
}

/// The rows a narrowing of the screen takes columns from, by retained index.
#[derive(Debug, Clone)]
pub(in crate::buffer) enum NarrowedRows {
    /// Every row, as a resize narrows them.
    Every,
    /// Rows cut at the new edge. A placement with any row among them is judged.
    Cut(Range<usize>),
    /// The rows from this one on, whose lines have been wrapped. Only a
    /// placement that starts on them is judged: one that starts above keeps a
    /// row of the old width, for a later wrap to carry it from.
    WrappedFrom(usize),
}

/// The cells an overwrite takes, as retained row indices and columns: the
/// columns `first_row_cols` on the first row of `rows` and `other_row_cols` on
/// every later one.
///
/// ED 0 is the cursor row from the cursor column on plus every row below it
/// whole; a text write or ECH is one span of one row; a column-confined scroll
/// is the same band on every row it shifts.
#[derive(Debug, Clone)]
pub(in crate::buffer) struct TouchedCells {
    rows: Range<usize>,
    first_row_cols: Range<usize>,
    other_row_cols: Range<usize>,
}

impl TouchedCells {
    /// The columns `first_row_cols` of the first of `rows`, and the whole of
    /// every later row.
    pub(in crate::buffer) const fn in_rows(
        rows: Range<usize>,
        first_row_cols: Range<usize>,
    ) -> Self {
        Self {
            rows,
            first_row_cols,
            other_row_cols: 0..usize::MAX,
        }
    }

    /// Every one of `rows` whole.
    pub(in crate::buffer) const fn whole_rows(rows: Range<usize>) -> Self {
        Self::in_rows(rows, 0..usize::MAX)
    }

    /// The columns `cols` of every one of `rows`.
    pub(in crate::buffer) fn band(rows: Range<usize>, cols: Range<usize>) -> Self {
        Self {
            rows,
            first_row_cols: cols.clone(),
            other_row_cols: cols,
        }
    }
}

/// Whether the footprint of `placement` contains a cell of `cells`, given the
/// numbers `(first, last)` of the first and last row `cells` names. A
/// placement positioned from another one has no footprint of its own here.
fn footprint_touches(
    placement: &Placement,
    (first, last): (RowNumber, RowNumber),
    cells: &TouchedCells,
) -> bool {
    let (Some(p_first), Some(p_last), PlacementAnchor::Absolute { origin_col, .. }) = (
        first_covered_row(placement),
        last_covered_row(placement),
        placement.anchor,
    ) else {
        return false;
    };
    if p_first.is_alternate() != first.is_alternate() {
        return false;
    }
    let low = p_first.max(first);
    let high = p_last.min(last);
    if low > high {
        return false;
    }
    let col_start = u64::from(origin_col);
    let col_end = col_start.saturating_add(u64::from(placement.size.cols.max(1)));
    let meets = |cols: &Range<usize>| {
        let start = u64::value_from(cols.start).unwrap_or(u64::MAX);
        let end = u64::value_from(cols.end).unwrap_or(u64::MAX);
        col_start < end && start < col_end
    };
    (low == first && meets(&cells.first_row_cols)) || (high > first && meets(&cells.other_row_cols))
}

/// Which way an index command moves the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::buffer) enum IndexDirection {
    /// Text moves up (LF or IND at the bottom margin, SU).
    Up,
    /// Text moves down (RI at the top margin, SD).
    Down,
}

/// The part of the screen an index command scrolls, when margins confine it.
#[derive(Debug, Clone, Copy)]
struct PageArea {
    /// The row at the top margin.
    top: RowNumber,
    /// The row at the bottom margin.
    bottom: RowNumber,
    /// The DECLRMM left and right margin columns, inclusive, when set.
    columns: Option<(u64, u64)>,
}

/// What an index command does to one placement.
#[derive(Debug, Clone, Copy)]
enum PlacementMove {
    /// The placement left the page area entirely.
    Remove,
    /// The placement moves to this origin row and keeps this clip.
    Set(RowNumber, RowClip),
}

impl PageArea {
    /// Whether `placement` lies entirely inside the page area: all its covered
    /// rows between the margins and, with left/right margins, all its columns
    /// between them.
    fn contains(&self, placement: &Placement) -> bool {
        let (Some(first), Some(last)) = (first_covered_row(placement), last_covered_row(placement))
        else {
            return false;
        };
        if first.is_alternate() != self.top.is_alternate() || first < self.top || last > self.bottom
        {
            return false;
        }
        let PlacementAnchor::Absolute { origin_col, .. } = placement.anchor else {
            return false;
        };
        self.columns.is_none_or(|(left, right)| {
            let first_col = u64::from(origin_col);
            let last_col =
                first_col.saturating_add(u64::from(placement.size.cols.max(1)).saturating_sub(1));
            first_col >= left && last_col <= right
        })
    }

    /// Where a placement inside the page area goes when the text scrolls
    /// `delta` rows (negative is up). The rows that leave through a margin are
    /// clipped for good; a placement with none left is removed.
    fn move_inside(
        &self,
        placement: &Placement,
        direction: IndexDirection,
        delta: i64,
    ) -> PlacementMove {
        let (Some(first), Some(last)) = (first_covered_row(placement), last_covered_row(placement))
        else {
            return PlacementMove::Remove;
        };
        let PlacementAnchor::Absolute { origin_row, .. } = placement.anchor else {
            return PlacementMove::Remove;
        };
        let (Some(origin), Some(first), Some(last)) = (
            origin_row.checked_offset(delta),
            first.checked_offset(delta),
            last.checked_offset(delta),
        ) else {
            return PlacementMove::Remove;
        };
        let mut clip = placement.clip;
        match direction {
            IndexDirection::Up if first < self.top => {
                let cut = self.top.get() - first.get();
                clip.top = clip
                    .top
                    .saturating_add(u32::value_from(cut).unwrap_or(u32::MAX));
            }
            IndexDirection::Down if last > self.bottom => {
                let cut = last.get() - self.bottom.get();
                clip.bottom = clip
                    .bottom
                    .saturating_add(u32::value_from(cut).unwrap_or(u32::MAX));
            }
            IndexDirection::Up | IndexDirection::Down => {}
        }
        if clip.covers_all_of(placement.size.rows) {
            PlacementMove::Remove
        } else {
            PlacementMove::Set(origin, clip)
        }
    }
}

impl Buffer {
    /// Access the active screen's image placements (read-only).
    #[must_use]
    pub const fn placements(&self) -> &PlacementStore {
        &self.placements
    }

    /// Check the placement stores of the active screen and of every parked
    /// screen: no relative placement outlives its parent, and the stores'
    /// indexes agree with their contents (see
    /// [`PlacementStore::debug_assert_invariants`]). Called after the
    /// operations that remove or relate placements. A no-op in release builds.
    fn debug_assert_placements(&self) {
        self.placements.debug_assert_invariants();
        for parked in [self.parked_primary.as_ref(), self.parked_alternate.as_ref()]
            .into_iter()
            .flatten()
        {
            parked.placements.debug_assert_invariants();
        }
    }

    /// Every placement of the active screen with its anchors followed, in
    /// creation order.
    ///
    /// A placement relative to a virtual placement takes its origin from the
    /// placeholder runs of the whole buffer that name it (the minimum row and
    /// the minimum column among them), the same rule
    /// [`Self::placements_in_window`] applies to its window.
    /// A placement that cannot be resolved is left out (see
    /// [`PlacementStore::resolve_all`]).
    ///
    /// Builds a fresh list on every call. A caller that wants to reuse one
    /// keys it on [`PlacementStore::generation`], which changes whenever the
    /// answer can.
    #[must_use]
    pub fn resolved_placements(&self) -> Arc<[ResolvedPlacement]> {
        let runs = self.placeholder_runs_for(0..self.rows.len());
        self.resolve_placements(&runs).into()
    }

    /// Follow the anchors of every placement of the active screen to an
    /// absolute origin, in creation order, leaving out those that cannot be
    /// resolved.
    ///
    /// The one resolution the snapshot's placement list and the per-row damage
    /// basis both use, so they cannot disagree about where a placement is.
    /// `runs` are the placeholder runs of the span of retained rows the caller
    /// resolves for: a placement relative to a virtual placement is positioned
    /// from the runs that show that virtual placement (by instance), at the
    /// minimum row and the minimum column among them.
    ///
    /// When no run shows its parent (none of its placeholders lie in that
    /// span), the placement is left out.
    pub(in crate::buffer) fn resolve_placements(
        &self,
        runs: &[PlaceholderRun],
    ) -> Vec<ResolvedPlacement> {
        let parents: HashSet<PlacementInstance> = self
            .placements
            .iter()
            .filter_map(|placement| match placement.anchor {
                PlacementAnchor::RelativeToVirtual { parent, .. } => Some(parent),
                _ => None,
            })
            .collect();
        if parents.is_empty() {
            return self.placements.resolve_all(|_| None);
        }
        let origins = Self::virtual_parent_origins(&parents, runs);
        self.placements.resolve_all(|instance| {
            origins
                .get(&instance)
                .map(|&(row, col)| (row, i64::from(col)))
        })
    }

    /// The origin of each of the virtual placements `parents` that some run
    /// shows: the minimum row and the minimum column among the placeholder
    /// runs that show it. A parent no run shows has no entry.
    ///
    /// One pass over `runs`, so the cost is the number of runs plus the number
    /// of parents, however many of each there are. Both are bounded by the
    /// store's caps (one entry per parent, and a parent is a virtual
    /// placement).
    fn virtual_parent_origins(
        parents: &HashSet<PlacementInstance>,
        runs: &[PlaceholderRun],
    ) -> HashMap<PlacementInstance, (RowNumber, u32)> {
        let mut origins: HashMap<PlacementInstance, (RowNumber, u32)> = HashMap::new();
        for run in runs {
            if !parents.contains(&run.virtual_instance) {
                continue;
            }
            origins
                .entry(run.virtual_instance)
                .and_modify(|(row, col)| {
                    *row = (*row).min(run.origin_row);
                    *col = (*col).min(run.origin_col);
                })
                .or_insert((run.origin_row, run.origin_col));
        }
        origins
    }

    /// Follow the anchors of every placement of the active screen to an
    /// absolute origin, positioning a placement relative to a virtual
    /// placement from the placeholders on the live screen only: the rows a
    /// delete's cell coordinates name, the visible window at no scroll offset.
    ///
    /// What the geometric deletes and ED 2 judge a placement by. Drawing
    /// positions a virtual parent's child from the window being viewed, so
    /// the two agree whenever the view is not scrolled back, and a delete
    /// never depends on how much scrollback exists or how it is stored: it
    /// reads at most one screenful of rows and never materialises a compact
    /// one (see [`Self::placeholders_of_row`]). A child
    /// of a virtual placement with no placeholder on the live screen is left
    /// out, as an unresolvable placement is (see [`Self::resolve_placements`]).
    fn resolve_placements_on_live_screen(&self) -> Vec<ResolvedPlacement> {
        self.resolve_placements_on_live_screen_extended(0)
    }

    /// [`Self::resolve_placements_on_live_screen`] with the placeholder runs
    /// read from the live screen extended upward by `rows_above_window` rows
    /// (clamped at the first retained row), so a child of a virtual placement
    /// is also positioned by a placeholder in those rows.
    ///
    /// For a caller that must judge placements against rows about to come on
    /// screen, not only the ones already there. A delete never uses it, which
    /// is why it may read rows above the window: those rows can sit in a
    /// compressed block, which a read through `&self` cannot restore and
    /// [`Self::placeholders_of_row`] reports as holding no placeholder. The
    /// caller restores them first
    /// ([`Self::restore_rows_above_window_for_resolution`]).
    fn resolve_placements_on_live_screen_extended(
        &self,
        rows_above_window: usize,
    ) -> Vec<ResolvedPlacement> {
        // Without a child of a virtual placement no run is needed, so no row
        // is read.
        let needs_runs = self.has_child_of_virtual_placement();
        let runs = if needs_runs {
            let (start, end) = self.visible_window_bounds(0, rows_above_window);
            self.placeholder_runs_for(start..end)
        } else {
            Vec::new()
        };
        self.resolve_placements(&runs)
    }

    /// The resolved placeholder cells of the row at retained index `index`.
    ///
    /// Borrowed from the row's flatten cache entry when that is up to date (the
    /// row is clean and has an entry), and computed from the row's cells
    /// otherwise, so the answer is right whether or not a flatten has run since
    /// the row changed. A compact row is read in place, so the call leaves it
    /// compact.
    ///
    /// A row evicted to a compressed block reports none, because reading it
    /// needs `&mut self` to restore the block. The rows of the live window are
    /// never compressed, so a read of the window alone is complete; a read
    /// that reaches above it must restore those rows first, as the flatten
    /// path does for the window it reads
    /// ([`Self::restore_rows_above_window_for_resolution`]).
    fn placeholders_of_row(&self, index: usize) -> Cow<'_, [ResolvedPlaceholder]> {
        let row = &self.rows[index];
        if let Some(entry) = self.rows.cache().get(index).and_then(Option::as_ref)
            && !row.dirty
        {
            return Cow::Borrowed(entry.placeholders());
        }
        if row.is_evicted() {
            return Cow::Borrowed(&[]);
        }
        Cow::Owned(row_placeholders(row, &self.clusters).into_vec())
    }

    /// The Unicode placeholder runs of the retained rows `window`, row by row
    /// and left to right.
    ///
    /// The one place runs are built: the snapshot's runs, the per-row damage
    /// run marks and the virtual-parent origins all come from this, so they
    /// cannot disagree. A cell becomes part of a run only when
    /// the virtual placement it names exists (a placeholder of an image with
    /// no virtual placement draws nothing, and shows once one is registered).
    /// Empty, without reading a row, when the screen has no virtual placement.
    pub(in crate::buffer) fn placeholder_runs_for(
        &self,
        window: Range<usize>,
    ) -> Vec<PlaceholderRun> {
        let mut runs = Vec::new();
        if !self.has_virtual_placements() {
            return runs;
        }
        // Looked up once per distinct (image, placement) of the call: a
        // placement id of 0 searches the virtual placements, and the same
        // handful of ids repeats across the cells.
        let mut virtuals: HashMap<(u64, u32), NamedVirtual> = HashMap::new();
        for index in window.start..window.end.min(self.rows.len()) {
            let placeholders = self.placeholders_of_row(index);
            if placeholders.is_empty() {
                continue;
            }
            let row_number = self.rows.number_of(index);
            let mut open: Option<PlaceholderRun> = None;
            for cell in placeholders.iter() {
                let named = *virtuals
                    .entry((cell.image_id, cell.placement_id))
                    .or_insert_with(|| {
                        self.placements
                            .virtual_for(cell.image_id, cell.placement_id)
                            .map(|v| (v.instance, (v.size.cols, v.size.rows)))
                    });
                let Some((virtual_instance, virtual_size)) = named else {
                    runs.extend(open.take());
                    continue;
                };
                let col = saturating_u32(cell.col);
                if let Some(run) = open.as_mut()
                    && run.image_id == cell.image_id
                    && run.virtual_instance == virtual_instance
                    && run.tile_row == cell.tile_row
                    && run.origin_col.saturating_add(run.len) == col
                    && run.tile_col.saturating_add(run.len) == cell.tile_col
                {
                    run.len = run.len.saturating_add(1);
                    continue;
                }
                runs.extend(open.replace(PlaceholderRun {
                    image_id: cell.image_id,
                    virtual_instance,
                    origin_row: row_number,
                    origin_col: col,
                    len: 1,
                    tile_row: cell.tile_row,
                    tile_col: cell.tile_col,
                    virtual_size,
                }));
            }
            runs.extend(open);
        }
        runs
    }

    /// The Unicode placeholder runs of the flatten window for
    /// `(scroll_offset, extra_rows)`, in row order.
    ///
    /// Built from the same data as the window's per-row damage marks (see
    /// `Self::placeholder_runs_for`); empty when the screen has no virtual
    /// placement. A caller that wants to reuse the list keys it on
    /// [`PlacementStore::generation`] (the virtual placements the runs name)
    /// and on a change to the window's rows (the text they resolve from).
    #[must_use]
    pub fn placeholder_runs_in_window(
        &self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> Arc<[PlaceholderRun]> {
        let (start, end) = self.visible_window_bounds(scroll_offset, extra_rows);
        self.placeholder_runs_for(start..end).into()
    }

    /// The window the snapshot flattens for `(scroll_offset, extra_rows)`, as
    /// its first row's number and its length in rows.
    ///
    /// This is the window [`Self::placements_in_window`] intersects, so a cache
    /// of that list can be keyed on it together with the placement
    /// generation.
    #[must_use]
    pub fn placement_window(&self, scroll_offset: usize, extra_rows: usize) -> (RowNumber, usize) {
        let (start, end) = self.visible_window_bounds(scroll_offset, extra_rows);
        (self.rows.number_of(start), end.saturating_sub(start))
    }

    /// The resolved placements of the active screen whose covered rows
    /// intersect the flatten window for `(scroll_offset, extra_rows)`, in
    /// creation order.
    ///
    /// A placement counts by the rows it can draw on (`resolved_touched_rows`:
    /// the rows it still shows after any scroll clip, plus the row below when a
    /// sub-cell `y` offset spills it), so one that lies wholly in scrollback
    /// outside the window is left out, and a window extended upward by
    /// `extra_rows` takes in the placements in those rows. This is the same
    /// extent the per-row damage marks use. The origins are [`RowNumber`]s; the
    /// caller translates them.
    #[must_use]
    pub fn placements_in_window(
        &self,
        scroll_offset: usize,
        extra_rows: usize,
    ) -> Arc<[ResolvedPlacement]> {
        let (window_start, window_rows) = self.placement_window(scroll_offset, extra_rows);
        if window_rows == 0 || self.placements.is_empty() {
            return Arc::from([]);
        }
        let window_last = window_start.saturating_add(window_rows - 1);
        let (first_index, end_index) = self.visible_window_bounds(scroll_offset, extra_rows);
        let runs = self.placeholder_runs_for(first_index..end_index);
        self.resolve_placements(&runs)
            .into_iter()
            .filter(|placement| {
                resolved_touched_rows(placement).is_some_and(|(first, last)| {
                    first.is_alternate() == window_start.is_alternate()
                        && first <= window_last
                        && last >= window_start
                })
            })
            .collect()
    }

    /// Register a virtual (Unicode placeholder) placement of `key`'s image on
    /// the active screen, `size` cells large, and return the instance it is
    /// stored under.
    ///
    /// A named `key` that is already registered is replaced in place and keeps
    /// its instance, so placeholder cells stamped earlier stay matched with it;
    /// an unnamed key (placement id 0) always adds a new virtual placement.
    /// The store's cap on virtual placements applies (the oldest is evicted,
    /// with the placements relative to it), and the result says how many it
    /// evicted. The returned instance is the one placeholder cells of this
    /// placement must carry.
    pub fn register_virtual_placement(
        &mut self,
        key: StorePlacementKey,
        size: PlacementSize,
        z_index: i32,
    ) -> StoredPlacement {
        let outcome = self.keep_placed_current(key.image_id, |buf| {
            buf.placements.insert_virtual(VirtualPlacement {
                key,
                instance: PlacementInstance::new(),
                size,
                z_index,
            })
        });
        self.settle_evicted_placements(&[], &outcome.evicted, &outcome.cascaded);
        StoredPlacement {
            instance: outcome.instance,
            evictions: outcome.evictions(),
        }
    }

    /// The virtual placement a Unicode placeholder of `image_id` with
    /// `placement_id` names on the active screen.
    ///
    /// A non-zero `placement_id` matches only that exact key. A `placement_id`
    /// of 0 matches the image's most recently registered virtual placement,
    /// named or not.
    #[must_use]
    pub fn virtual_placement_for(
        &self,
        image_id: u64,
        placement_id: u32,
    ) -> Option<&VirtualPlacement> {
        self.placements.virtual_for(image_id, placement_id)
    }

    /// [`Self::virtual_placement_for`] on `screen`, which need not be the
    /// active one: a parked screen answers from the store it was parked with.
    /// `None` if `screen` is parked but has never been entered.
    #[must_use]
    pub fn virtual_placement_on_screen(
        &self,
        screen: BufferType,
        image_id: u64,
        placement_id: u32,
    ) -> Option<&VirtualPlacement> {
        if screen == self.kind {
            return self.placements.virtual_for(image_id, placement_id);
        }
        let parked = match screen {
            BufferType::Primary => self.parked_primary.as_ref(),
            BufferType::Alternate => self.parked_alternate.as_ref(),
        }?;
        parked.placements.virtual_for(image_id, placement_id)
    }

    /// Whether the active screen has any virtual placement.
    #[must_use]
    pub fn has_virtual_placements(&self) -> bool {
        self.placements.virtual_len() > 0
    }

    /// Remove every placement of `image_id` from the active screen's store,
    /// and the placements relative to them. The images of the relative
    /// placements that went with them are freed when nothing else shows them
    /// (see [`Self::free_images_left_without_placements`]); `image_id` itself
    /// is the caller's to settle.
    ///
    /// For tests that need a store with no placement of an image. Virtual
    /// placements are not removed here.
    #[cfg(test)]
    pub fn remove_placements_of_image(&mut self, image_id: u64) {
        if self.placements.is_empty() {
            return;
        }
        let removed = self.placements.remove_where(|p| p.key.image_id == image_id);
        let cascaded = Self::cascaded_image_ids(&removed);
        self.free_images_left_without_placements(&[], &cascaded);
    }

    /// The placement instance a put of `(image_id, placement_id)` is recorded
    /// under: the instance the active store already holds under that
    /// named key, so a re-put keeps its identity and the placements relative
    /// to it keep following it, else `minted`.
    ///
    /// An unnamed placement (id `None` or 0) is always a new placement.
    fn instance_for_put(&self, image_id: u64, placement_id: Option<u32>, minted: u64) -> u64 {
        self.placements
            .instance_for_key(StorePlacementKey {
                image_id,
                placement_id: placement_id.unwrap_or(0),
            })
            .map_or(minted, PlacementInstance::get)
    }

    /// `request` with its `placement_instance` replaced by
    /// [`Self::instance_for_put`]: a named placement that is already on screen
    /// keeps its instance (the store entry that is replaced carries it), so
    /// placements relative to it keep following it.
    fn with_stable_instance(&self, image_id: u64, request: PlaceImageRequest) -> PlaceImageRequest {
        PlaceImageRequest {
            placement_instance: self.instance_for_put(
                image_id,
                request.placement_id,
                request.placement_instance,
            ),
            ..request
        }
    }

    /// Record `placement` in the active store, replacing any placement that
    /// already holds the same named key.
    ///
    /// The store replaces a named placement in place and keeps its instance,
    /// so `placement.instance` must be the one [`Self::instance_for_put`]
    /// chose. An unnamed key never collides.
    ///
    /// Returns how many placements the cap evicted to make room.
    pub(in crate::buffer) fn record_placement(
        &mut self,
        mut placement: Placement,
    ) -> PlacementEvictions {
        // No stored placement is larger than the cap, whichever path made it.
        placement.size.cols = placement.size.cols.min(MAX_PLACEMENT_EXTENT);
        placement.size.rows = placement.size.rows.min(MAX_PLACEMENT_EXTENT);
        // A placement with no row left shows nothing and is never stored.
        if placement.clip.covers_all_of(placement.size.rows) {
            return PlacementEvictions::default();
        }
        // An absolute anchor is always accepted; only a relative one can be
        // refused.
        let inserted = self.keep_placed_current(placement.key.image_id, |buf| {
            buf.placements.insert(placement)
        });
        debug_assert!(inserted.is_ok(), "an absolute placement is always valid");
        inserted
            .ok()
            .map_or_else(PlacementEvictions::default, |outcome| {
                self.settle_insert_evictions(&outcome)
            })
    }

    /// Record the placement `request` made of image `image_id`, anchored at
    /// `origin` (the origin row's number and the origin column) and `size`
    /// cells large, under the instance the put chose. Returns how many
    /// placements the cap evicted to make room.
    fn record_put(
        &mut self,
        request: &PlaceImageRequest,
        image_id: u64,
        (origin_row, origin_col): (RowNumber, usize),
        size: PlacementSize,
        clip: RowClip,
    ) -> PlacementEvictions {
        self.record_placement(Placement {
            key: StorePlacementKey {
                image_id,
                placement_id: request.placement_id.unwrap_or(0),
            },
            instance: PlacementInstance::from_raw(request.placement_instance),
            protocol: request.protocol,
            image_number: request.image_number,
            anchor: PlacementAnchor::Absolute {
                origin_row,
                origin_col: saturating_u32(origin_col),
            },
            size,
            z_index: request.z_index,
            source_crop: request.source_crop,
            subcell_offset: request.subcell_offset,
            clip,
            revision: PlacementsGeneration::default(),
        })
    }

    /// Remove every placement whose last covered row is before `base`: its
    /// rows have all been evicted. The images left with no placement are
    /// settled as a delete settles them ([`Self::settle_removed_images`]).
    pub(in crate::buffer) fn drop_placements_below(&mut self, base: RowNumber) {
        if self.placements.is_empty() {
            return;
        }
        let removed = self.placements.remove_where(|p| {
            last_covered_row(p)
                .is_some_and(|last| last.is_alternate() == base.is_alternate() && last < base)
        });
        self.settle_removed_images(&removed);
    }

    /// Whether any placement of the active screen is a child of a virtual
    /// placement, so that positioning it reads placeholder cells.
    fn has_child_of_virtual_placement(&self) -> bool {
        self.placements
            .iter()
            .any(|p| matches!(p.anchor, PlacementAnchor::RelativeToVirtual { .. }))
    }

    /// Restore the compressed rows [`Self::last_row_touched_by_a_placement`]
    /// is about to read above the live window: the `max_rows_dropped` rows
    /// before it, where a placeholder can sit on scrollback the idle tick has
    /// compressed. A height-only shrink does not reflow, so nothing else has
    /// restored them.
    ///
    /// A no-op unless some placement is a child of a virtual placement, the
    /// only kind positioned from placeholder cells.
    pub(in crate::buffer) fn restore_rows_above_window_for_resolution(
        &mut self,
        max_rows_dropped: usize,
    ) {
        if !self.has_child_of_virtual_placement() {
            return;
        }
        let (start, end) = self.visible_window_bounds(0, max_rows_dropped);
        self.ensure_decompressed(start..end);
    }

    /// The lowest row of the active screen any placement still touches, or
    /// `None` when there is no placement.
    ///
    /// A placement touches its origin row and every row its extent covers
    /// ([`resolved_touched_rows`]); one the clip covers entirely still touches
    /// its origin row.
    ///
    /// `max_rows_dropped` is the most rows the caller is about to remove from
    /// the bottom. Dropping `n` rows moves the live window up by `n`, so the
    /// rows that can be on screen afterwards are the window's own plus
    /// `max_rows_dropped` above it. Positions come from the live-screen
    /// resolution ([`Self::resolve_placements_on_live_screen`]) over exactly
    /// those rows: a child of a virtual placement, and a placement chained
    /// under such a child, counts through the placeholder cells that show its
    /// parent. A child with a positive vertical offset can sit on rows below
    /// its parent that hold no cells, and those rows are protected. A child
    /// whose parent has no placeholder in those rows has no position, touches
    /// nothing, and protects no row.
    ///
    /// This is slightly conservative: when fewer rows than `max_rows_dropped`
    /// end up dropped, a placeholder in the extra rows above can protect a
    /// child although that placeholder stays just off the final screen, where
    /// a delete would not see it. The read is bounded by one window plus
    /// `max_rows_dropped` rows. With no placement this costs nothing, and no
    /// row is read unless a placement is a child of a virtual placement.
    ///
    /// The rows above the window may be compressed, and a compressed row
    /// reports no placeholder: call
    /// [`Self::restore_rows_above_window_for_resolution`] with the same
    /// `max_rows_dropped` first.
    pub(in crate::buffer) fn last_row_touched_by_a_placement(
        &self,
        max_rows_dropped: usize,
    ) -> Option<RowNumber> {
        if self.placements.is_empty() {
            return None;
        }
        self.resolve_placements_on_live_screen_extended(max_rows_dropped)
            .iter()
            .map(|placement| {
                resolved_touched_rows(placement).map_or(placement.origin_row, |(_, last)| {
                    last.max(placement.origin_row)
                })
            })
            .max()
    }

    /// The images of the placements in `removed` that went only because the
    /// placement they are relative to did.
    fn cascaded_image_ids(removed: &[RemovedPlacement]) -> Vec<u64> {
        removed
            .iter()
            .filter(|r| r.cause == RemovalCause::Cascaded)
            .map(|r| r.placement.key.image_id)
            .collect()
    }

    /// Free the images `removed` left with no placement, by the one rule every
    /// removal that does not ask for image data to be freed follows
    /// ([`Self::free_images_left_without_placements`]): an image the client
    /// cannot name (a sixel or iTerm2 image, or a kitty image with a
    /// terminal-minted id) goes with its last placement, a kitty image the
    /// client named stays addressable until an explicit delete, and an image
    /// whose placement went as a cascaded child is freed whatever its name.
    fn settle_removed_images(&mut self, removed: &[RemovedPlacement]) {
        let lost: Vec<u64> = removed
            .iter()
            .filter(|r| r.cause == RemovalCause::Selected)
            .map(|r| r.placement.key.image_id)
            .collect();
        let cascaded = Self::cascaded_image_ids(removed);
        self.free_images_left_without_placements(&lost, &cascaded);
    }

    /// Free the images among `lost` and `cascaded` that no placement of the
    /// active screen refers to any more, real or virtual.
    ///
    /// `lost` are the images of placements removed on their own account, and
    /// `cascaded` the images of placements that went only because the placement
    /// they are relative to did. This is the rule a kitty delete without the
    /// uppercase "free the data" form applies: an image the client cannot name
    /// (an id from the terminal's own counter) is freed with its last
    /// placement, an image the client named stays addressable, and an image
    /// that lost a placement as a cascaded child is freed whatever its name.
    pub fn free_images_left_without_placements(&mut self, lost: &[u64], cascaded: &[u64]) {
        let mut candidates: Vec<u64> = lost
            .iter()
            .copied()
            .filter(|&id| id >= FIRST_AUTO_IMAGE_ID)
            .chain(cascaded.iter().copied())
            .collect();
        candidates.sort_unstable();
        candidates.dedup();
        for id in self.images_without_placements(&candidates) {
            let _ = self.image_store.remove(id);
        }
    }

    /// Settle the images of the placements a cap eviction took out of the
    /// store: `evicted` and `evicted_virtuals` were removed to make room, and
    /// `cascaded` went with them as their relative children.
    ///
    /// Eviction asks for no image data to be freed, so the images follow the
    /// rule of a delete that does not ask either
    /// ([`Self::free_images_left_without_placements`]).
    fn settle_evicted_placements(
        &mut self,
        evicted: &[Placement],
        evicted_virtuals: &[VirtualPlacement],
        cascaded: &[Placement],
    ) {
        if evicted.is_empty() && evicted_virtuals.is_empty() && cascaded.is_empty() {
            return;
        }
        let lost: Vec<u64> = evicted
            .iter()
            .map(|p| p.key.image_id)
            .chain(evicted_virtuals.iter().map(|v| v.key.image_id))
            .collect();
        let cascaded: Vec<u64> = cascaded.iter().map(|p| p.key.image_id).collect();
        self.free_images_left_without_placements(&lost, &cascaded);
    }

    /// Settle the images of a real placement insert's evictions, and say how
    /// many placements it evicted.
    fn settle_insert_evictions(&mut self, outcome: &InsertOutcome) -> PlacementEvictions {
        self.settle_evicted_placements(&outcome.evicted, &[], &outcome.cascaded);
        outcome.evictions()
    }

    /// Free every image of the active screen's store that no placement refers
    /// to, real or virtual, scrollback included: the images a clear of the
    /// display leaves behind, whether the client named them or not and
    /// whether or not they were ever placed.
    pub(in crate::buffer) fn free_images_without_placements(&mut self) {
        if self.image_store.is_empty() {
            return;
        }
        let ids: Vec<u64> = self.image_store.iter().map(|(&id, _)| id).collect();
        for id in self.images_without_placements(&ids) {
            let _ = self.image_store.remove(id);
        }
    }

    /// Remove every real (non-virtual) placement of the active screen,
    /// scrollback included, whatever its protocol, together with the
    /// placements relative to them. Virtual placements stay.
    pub(in crate::buffer) fn drop_real_placements(&mut self) {
        if self.placements.is_empty() {
            return;
        }
        // Everything goes, so no placement is cascaded; the caller frees the
        // images that no placement is left for.
        let _ = self.placements.remove_where(|_| true);
    }

    /// Remove every placement that is not wholly before row `start`: the ones
    /// that touch the rows from `start` on, lie below them, or have no
    /// position, together with the placements relative to them.
    ///
    /// A placement is judged where it is drawn, relative ones included: by the
    /// last row it still shows after its clip, at its resolved position over
    /// the live screen (see [`Self::resolve_placements_on_live_screen`]). So a
    /// child on screen goes while its parent, wholly in the scrollback, stays,
    /// and a child of a virtual placement is positioned from the placeholders
    /// still on the screen, which the caller must not have erased yet. A
    /// placement with no resolved position (a child of a virtual placement
    /// with no placeholder on the live screen) is not wholly in the scrollback
    /// by any position, so it goes.
    pub(in crate::buffer) fn drop_placements_from(&mut self, start: RowNumber) {
        if self.placements.is_empty() {
            return;
        }
        let in_scrollback: HashSet<PlacementInstance> = self
            .resolve_placements_on_live_screen()
            .iter()
            .filter(|placement| {
                let last = last_row_of_resolved(placement);
                last.is_alternate() != start.is_alternate() || last < start
            })
            .map(|placement| placement.instance)
            .collect();
        // The caller frees every image no placement is left for, the images
        // of cascaded children included.
        let _ = self
            .placements
            .remove_where(|p| !in_scrollback.contains(&p.instance));
    }

    /// Move every absolutely anchored placement's origin through a reflow's
    /// `remap`, so the placement stays on the cell it was put on.
    ///
    /// The origin follows its own cell ([`ReflowRemap::map_cell`]): a row that
    /// re-wraps sends each of its cells to the piece that now holds it, so the
    /// origin takes the new row and the new column. The size and the clip are
    /// unchanged; a placement that now reaches past the right edge is clipped
    /// when drawn.
    ///
    /// The placement is followed through the first row it still shows, not
    /// through its origin row: the origin of a tall image can be an evicted
    /// row, and a margin-aligned image's origin names a row the image does not
    /// occupy. That row is the origin moved down by the rows a scroll clipped
    /// from its top, or the oldest retained row when that one was evicted. The
    /// new origin is the new position of that row moved back up by the same
    /// distance, so it can lie before the first retained row, as an evicted
    /// origin does. A placement none of whose shown rows is retained, or whose
    /// new origin cannot be numbered (it would be before row 0), is removed,
    /// with the placements relative to it, and the images left with no
    /// placement are freed as a delete frees them
    /// ([`Self::settle_removed_images`]).
    ///
    /// This is the placement step for a reflow, a cut, and a splice that both
    /// takes rows out and puts rows in. A splice that only takes rows out
    /// (unscroll) or only puts rows in (a scroll that saves its top lines into
    /// the scrollback) follows the screen instead and goes through
    /// [`Self::remap_placements_by_screen`]: following the first shown row
    /// would move a placement that straddles the region's edge off its screen
    /// rows.
    pub(in crate::buffer) fn remap_placements(&mut self, remap: &ReflowRemap) {
        if self.placements.is_empty() {
            return;
        }
        let mut moved: Vec<(PlacementInstance, RowNumber, u32)> = Vec::new();
        let mut lost: HashSet<PlacementInstance> = HashSet::new();
        for placement in self.placements.iter() {
            let PlacementAnchor::Absolute {
                origin_row,
                origin_col,
            } = placement.anchor
            else {
                continue;
            };
            let old_col = usize::value_from(origin_col).unwrap_or(usize::MAX);
            match remapped_origin(placement, origin_row, old_col, remap) {
                Some((new_origin, new_col)) => {
                    let new_col = saturating_u32(new_col);
                    if new_origin != origin_row || new_col != origin_col {
                        moved.push((placement.instance, new_origin, new_col));
                    }
                }
                None => {
                    lost.insert(placement.instance);
                }
            }
        }
        if !lost.is_empty() {
            let gone = self.placements.remove_where(|p| lost.contains(&p.instance));
            self.settle_removed_images(&gone);
        }
        for (instance, new_row, new_col) in moved {
            let _ = self.placements.update(instance, |p| {
                if let PlacementAnchor::Absolute {
                    origin_row,
                    origin_col,
                } = &mut p.anchor
                {
                    *origin_row = new_row;
                    *origin_col = new_col;
                }
            });
        }
    }

    /// Move the placements through a splice of the primary rows that only
    /// takes rows out (`removed` rows at row number `at`, the unscroll case) or
    /// only puts rows in (`inserted` rows at `at`, a scroll that saves its top
    /// line into the scrollback). The rows below the band move with the band's
    /// net height change under their screen rows. The window started at
    /// `old_window_start` before the splice and `old_end` was the store's next
    /// row number. In both cases the band is the bottom of a scroll region that
    /// starts on the first row, and the window slides over the rows above it.
    ///
    /// Placements follow the screen the way kitty's scroll with margins does,
    /// not the way a reflow follows a cell ([`Self::remap_placements`]). Call
    /// it with exactly one of `removed` and `inserted` non-zero:
    ///
    /// - **Nothing below the region** (the region is the whole screen, so no
    ///   margins are active): the text moves as plain SD or a full-screen
    ///   scroll does, so no placement is touched. A placement follows its text
    ///   into the scrollback, or, after a removal, keeps its row numbers when
    ///   its rows lie on the removed band and shows again if later output
    ///   numbers those rows (as [`Self::scroll_placements_down`] keeps one
    ///   pushed off the bottom); only the scrollback limit drops it.
    /// - **Above the window** (every shown row in the scrollback, the rows a
    ///   removal brings onto the screen included): untouched, so it follows its
    ///   text.
    /// - **Wholly inside the region** (from the window's first row to the row
    ///   before the band's end): it moves with its text and nothing moves its
    ///   origin. The rows of it that leave through a region edge are clipped
    ///   for good, as in kitty's scroll with margins, and a placement with no
    ///   rows left is removed. After a removal that edge is the region's
    ///   bottom (the rows on the band). After an insertion it is the top: the
    ///   region's first `inserted` rows become scrollback text, so the image is
    ///   cut away from the text it was over, which stays in the scrollback.
    /// - **Wholly below the region**: its origin moves with the rows, so it
    ///   keeps its screen rows.
    /// - **Straddling an edge of the region** (the window's first row or the
    ///   band's end): it is not wholly inside, so it stays where it is on the
    ///   screen: its origin moves with the rows below the region.
    ///
    /// A placement that keeps its screen rows (straddling, or wholly below the
    /// region) is removed, with the placements positioned relative to it, when
    /// its moved origin (the image's top row, clipped or not) would be before
    /// row 0 and so cannot be numbered. That needs an origin on one of the
    /// first rows the session numbered (fewer than a screen height, since an
    /// unscroll restores at most the region's height), which a tall image can
    /// still straddle much later. It is the rule a reflow applies to an origin
    /// that would be before row 0 ([`Self::remap_placements`]); kitty keeps
    /// such a placement, since its rows can be negative.
    ///
    /// Removed placements free their images as a delete does
    /// ([`Self::settle_removed_images`]), and so do those relative to them.
    /// Reads the placements without allocating until one has to change.
    pub(in crate::buffer) fn remap_placements_by_screen(
        &mut self,
        at: RowNumber,
        removed: usize,
        inserted: usize,
        old_end: RowNumber,
        old_window_start: RowNumber,
    ) {
        debug_assert!(
            removed == 0 || inserted == 0,
            "the splice takes rows out or puts them in, not both"
        );
        if (removed == 0 && inserted == 0) || self.placements.is_empty() {
            return;
        }
        let band_end = at.saturating_add(removed);
        if band_end >= old_end {
            return;
        }
        let shift = i64::value_from(inserted)
            .unwrap_or(i64::MAX)
            .saturating_sub(i64::value_from(removed).unwrap_or(i64::MAX));
        let mut moves: Vec<(PlacementInstance, PlacementMove)> = Vec::new();
        for placement in self.placements.iter() {
            let (Some(first), Some(last), PlacementAnchor::Absolute { origin_row, .. }) = (
                first_covered_row(placement),
                last_covered_row(placement),
                placement.anchor,
            ) else {
                continue;
            };
            if first > last || first.is_alternate() != at.is_alternate() || last < old_window_start
            {
                continue;
            }
            let stays_on_screen = || {
                origin_row
                    .checked_offset(shift)
                    .map_or(PlacementMove::Remove, |origin| {
                        PlacementMove::Set(origin, placement.clip)
                    })
            };
            let outcome = if first >= band_end {
                stays_on_screen()
            } else if first >= old_window_start && last < band_end {
                // Wholly inside the region. Its origin does not move; the rows
                // that leave through the region's edge are cut for good: the
                // bottom edge after a removal, the top edge after an insertion
                // (those rows are now scrollback text).
                let mut clip = placement.clip;
                if removed > 0 {
                    if last < at {
                        continue;
                    }
                    let cut = last.get() - at.get() + 1;
                    clip.bottom = clip
                        .bottom
                        .saturating_add(u32::value_from(cut).unwrap_or(u32::MAX));
                } else {
                    let top_edge = old_window_start.saturating_add(inserted);
                    if first >= top_edge {
                        continue;
                    }
                    let cut = top_edge.get() - first.get();
                    clip.top = clip
                        .top
                        .saturating_add(u32::value_from(cut).unwrap_or(u32::MAX));
                }
                if clip.covers_all_of(placement.size.rows) {
                    PlacementMove::Remove
                } else {
                    PlacementMove::Set(origin_row, clip)
                }
            } else {
                stays_on_screen()
            };
            moves.push((placement.instance, outcome));
        }
        self.apply_placement_moves(moves);
    }

    /// Apply the outcomes of a scroll or splice to the placements: remove the
    /// ones to remove (freeing the images no placement is left for) and set
    /// the origin row and clip of the rest.
    fn apply_placement_moves(&mut self, moves: Vec<(PlacementInstance, PlacementMove)>) {
        let removed: HashSet<PlacementInstance> = moves
            .iter()
            .filter(|(_, outcome)| matches!(outcome, PlacementMove::Remove))
            .map(|(instance, _)| *instance)
            .collect();
        if !removed.is_empty() {
            let gone = self
                .placements
                .remove_where(|p| removed.contains(&p.instance));
            self.settle_removed_images(&gone);
        }
        for (instance, outcome) in moves {
            let PlacementMove::Set(new_row, clip) = outcome else {
                continue;
            };
            let _ = self.placements.update(instance, |p| {
                if let PlacementAnchor::Absolute { origin_row, .. } = &mut p.anchor {
                    *origin_row = new_row;
                }
                p.clip = clip;
            });
        }
    }

    /// Whether a splice at row number `at` leaves every placement as it is,
    /// so that [`Self::remap_placements`] would change nothing.
    ///
    /// A placement is followed through the first row it still shows, so one
    /// whose first shown row lies above `at` (or in the other screen's
    /// numbers) does not move whatever lies below. A relative placement has no
    /// origin of its own. A placement whose clip covers all of its rows is
    /// lost by any remap, so it answers `false`. Reads the placements without
    /// allocating; the store holds at most a few thousand, and none on most
    /// screens.
    pub(in crate::buffer) fn splice_leaves_placements(&self, at: RowNumber) -> bool {
        self.placements.iter().all(|placement| {
            match (first_covered_row(placement), last_covered_row(placement)) {
                (Some(first), Some(last)) => {
                    first <= last && (first.is_alternate() != at.is_alternate() || first < at)
                }
                _ => true,
            }
        })
    }

    /// Move the placements for a scroll of the text up by `n` rows (LF or IND
    /// at the bottom margin, SU). Call once per scroll, after the cells moved.
    pub(in crate::buffer) fn scroll_placements_up(&mut self, n: usize) {
        self.scroll_placements(IndexDirection::Up, n);
    }

    /// Move the placements for a scroll of the text down by `n` rows (RI at the
    /// top margin, SD). Call once per scroll, after the cells moved.
    pub(in crate::buffer) fn scroll_placements_down(&mut self, n: usize) {
        self.scroll_placements(IndexDirection::Down, n);
    }

    /// Move the placements along with an index command that shifted the text
    /// of the scroll region `n` rows. IL and DL are not index commands and do
    /// not come through here.
    ///
    /// *Margins are active* when the region is not the whole screen or the
    /// DECLRMM margins are narrower than the screen. Then the page area is the
    /// region's rows, intersected with the DECLRMM columns when those margins
    /// are narrower than the screen, and only placements entirely inside it
    /// move, clipped or removed as they leave it.
    ///
    /// With no margins every placement touching the visible window moves by
    /// the scroll, because these scrolls shift the cells between fixed row
    /// slots. Going up, the line that leaves the top is discarded rather than
    /// added to the scrollback, so the visible window's first row is the top
    /// edge: the part of an image over that line goes with it (clipped, or the
    /// placement removed when none is left), and it never lands on unrelated
    /// scrollback text. Going down, nothing leaves through the top; a
    /// placement pushed off the bottom is kept and shows again when a later
    /// scroll brings its rows back.
    fn scroll_placements(&mut self, direction: IndexDirection, n: usize) {
        if n == 0 || self.placements.is_empty() {
            return;
        }
        let window_start = self.rows.number_of(self.visible_window_start(0));
        let step = i64::value_from(n).unwrap_or(i64::MAX);
        let delta = match direction {
            IndexDirection::Up => -step,
            IndexDirection::Down => step,
        };

        let margins_active = self.scroll_region_top > 0
            || self.scroll_region_bottom < self.height.saturating_sub(1)
            || self.declrmm_margins_are_partial();

        let mut moves: Vec<(PlacementInstance, PlacementMove)> = Vec::new();
        if margins_active {
            let page = PageArea {
                top: window_start.saturating_add(self.scroll_region_top),
                bottom: window_start.saturating_add(self.scroll_region_bottom),
                columns: self.declrmm_margins_are_partial().then(|| {
                    (
                        u64::value_from(self.scroll_region_left).unwrap_or(u64::MAX),
                        u64::value_from(self.scroll_region_right).unwrap_or(u64::MAX),
                    )
                }),
            };
            for placement in self.placements.iter().filter(|p| page.contains(p)) {
                moves.push((
                    placement.instance,
                    page.move_inside(placement, direction, delta),
                ));
            }
        } else {
            // Only the top edge matters going up; the bottom is the window's.
            let window = PageArea {
                top: window_start,
                bottom: window_start.saturating_add(self.height.saturating_sub(1)),
                columns: None,
            };
            for placement in self.placements.iter() {
                let (Some(last), PlacementAnchor::Absolute { origin_row, .. }) =
                    (last_covered_row(placement), placement.anchor)
                else {
                    continue;
                };
                if last.is_alternate() != window_start.is_alternate() || last < window_start {
                    continue;
                }
                let outcome = match direction {
                    IndexDirection::Up => window.move_inside(placement, direction, delta),
                    IndexDirection::Down => origin_row
                        .checked_offset(delta)
                        .map_or(PlacementMove::Remove, |origin| {
                            PlacementMove::Set(origin, placement.clip)
                        }),
                };
                moves.push((placement.instance, outcome));
            }
        }

        self.apply_placement_moves(moves);
    }

    /// Report the images the active screen's placements refer to (real and
    /// virtual) to the image store, unless it already has them for the
    /// placement store's current generation.
    ///
    /// Quota eviction ranks its victims by whether a placement refers to the
    /// image (unplaced first), and the image store cannot see the placement
    /// store, so this runs before the buffer's own inserts. A placement
    /// recorded through [`Self::keep_placed_current`] keeps the report current
    /// in O(1); a removal leaves it stale until the next refresh, which can
    /// only make an image look placed for longer than it is. O(placements)
    /// when it has to recompute, O(1) otherwise.
    pub(in crate::buffer) fn refresh_placed_images(&mut self) {
        let generation = self.placements.generation();
        if self.image_store.placed_for() == Some(generation) {
            return;
        }
        let placed: HashSet<u64> = self
            .placements
            .iter()
            .map(|p| p.key.image_id)
            .chain(self.placements.virtuals().map(|v| v.key.image_id))
            .collect();
        self.image_store.set_placed(placed, generation);
    }

    /// Run `add`, which adds a placement (real or virtual) of image
    /// `image_id` to the placement store, and keep the image store's placed
    /// report current: extended by `image_id` when it was current before the
    /// change, recomputed otherwise.
    fn keep_placed_current<T>(&mut self, image_id: u64, add: impl FnOnce(&mut Self) -> T) -> T {
        let was_current = self.image_store.placed_for() == Some(self.placements.generation());
        let result = add(self);
        if was_current {
            self.image_store
                .note_placed(image_id, self.placements.generation());
        } else {
            self.refresh_placed_images();
        }
        result
    }

    /// Access the image store (read-only).
    #[must_use]
    pub const fn image_store(&self) -> &ImageStore {
        &self.image_store
    }

    /// Access the image store (mutable).
    ///
    /// An image inserted through this reference is ranked for quota eviction
    /// by the images the placements referred to as of the last placement the
    /// buffer recorded; [`Self::insert_image`] brings that up to date first.
    pub const fn image_store_mut(&mut self) -> &mut ImageStore {
        &mut self.image_store
    }

    /// Remove the placements `selector` selects from the active screen's store,
    /// with the placements relative to them.
    ///
    /// The one removal the kitty delete family uses: it decides by the store,
    /// never by cells, so a placement is found whether or not text has since
    /// been written over it. Geometric selectors judge a
    /// placement where it is drawn (see [`PlacementSelector`]), in screen
    /// coordinates of the unscrolled window. `virtuals` says whether the
    /// identity selectors also remove the virtual placements they name; a
    /// geometric selector never removes one.
    ///
    /// The result reports every placement removed, each marked as selected or
    /// cascaded, and every virtual placement removed, so the caller can decide
    /// what becomes of the image data. A placement relative to a removed
    /// virtual placement goes with it and is reported as cascaded, like one
    /// relative to a removed real placement. Image data is never touched here.
    pub fn remove_placements_matching(
        &mut self,
        selector: PlacementSelector,
        virtuals: VirtualPolicy,
    ) -> RemovedPlacements {
        let selected = self.select_placements(selector);
        let removed = if selected.is_empty() {
            Vec::new()
        } else {
            self.placements
                .remove_where(|p| selected.contains(&p.instance))
        };
        let removed_virtuals = match virtuals {
            VirtualPolicy::Keep => RemovedVirtuals::default(),
            VirtualPolicy::AlsoRemove => self.remove_selected_virtuals(selector),
        };
        let removed =
            RemovedPlacements {
                real: removed
                    .into_iter()
                    .chain(removed_virtuals.cascaded.into_iter().map(|placement| {
                        RemovedPlacement {
                            placement,
                            cause: RemovalCause::Cascaded,
                        }
                    }))
                    .collect(),
                virtuals: removed_virtuals.virtuals,
            };
        self.debug_assert_placements();
        removed
    }

    /// The instances of the real placements `selector` selects, before any
    /// relative placement that goes with them.
    fn select_placements(&self, selector: PlacementSelector) -> HashSet<PlacementInstance> {
        match selector {
            PlacementSelector::Key(key) => {
                if key.is_named() {
                    self.placements.instance_for_key(key).into_iter().collect()
                } else {
                    HashSet::new()
                }
            }
            PlacementSelector::Image(image_id) => self
                .placements
                .iter()
                .filter(|p| p.key.image_id == image_id)
                .map(|p| p.instance)
                .collect(),
            PlacementSelector::ImagesInRange { first, last } => self
                .placements
                .iter()
                .filter(|p| (first..=last).contains(&p.key.image_id))
                .map(|p| p.instance)
                .collect(),
            PlacementSelector::VisibleOrBelow
            | PlacementSelector::AtCell { .. }
            | PlacementSelector::AtCellWithZ { .. }
            | PlacementSelector::InColumn(_)
            | PlacementSelector::InRow(_)
            | PlacementSelector::WithZ(_) => self.select_by_geometry(selector),
        }
    }

    /// The instances of the placements a geometric `selector` selects, judged
    /// at their resolved position over the live screen (see
    /// [`Self::resolve_placements_on_live_screen`]). A placement that cannot
    /// be resolved (its parent is gone, or a virtual parent has no placeholder
    /// on the live screen) has no position to judge and is not selected.
    fn select_by_geometry(&self, selector: PlacementSelector) -> HashSet<PlacementInstance> {
        let window_first = self.rows.number_of(self.visible_window_start(0));
        let screen_row = |row: usize| window_first.saturating_add(row);
        self.resolve_placements_on_live_screen()
            .into_iter()
            .filter(|placement| match selector {
                PlacementSelector::VisibleOrBelow => {
                    resolved_covered_rows(placement).is_some_and(|(_, last)| {
                        last.is_alternate() == window_first.is_alternate() && last >= window_first
                    })
                }
                PlacementSelector::AtCell { col, row } => {
                    shows_row(placement, screen_row(row)) && spans_column(placement, col)
                }
                PlacementSelector::AtCellWithZ { col, row, z } => {
                    placement.z_index == z
                        && shows_row(placement, screen_row(row))
                        && spans_column(placement, col)
                }
                PlacementSelector::InColumn(col) => spans_column(placement, col),
                PlacementSelector::InRow(row) => shows_row(placement, screen_row(row)),
                PlacementSelector::WithZ(z) => placement.z_index == z,
                PlacementSelector::Key(_)
                | PlacementSelector::Image(_)
                | PlacementSelector::ImagesInRange { .. } => false,
            })
            .map(|placement| placement.instance)
            .collect()
    }

    /// Remove the virtual placements an identity `selector` names, with the
    /// placements relative to them. A geometric selector names none.
    fn remove_selected_virtuals(&mut self, selector: PlacementSelector) -> RemovedVirtuals {
        match selector {
            PlacementSelector::Key(key) if key.is_named() => {
                self.placements.remove_virtual_where(|v| v.key == key)
            }
            PlacementSelector::Image(image_id) => self
                .placements
                .remove_virtual_where(|v| v.key.image_id == image_id),
            PlacementSelector::ImagesInRange { first, last } => self
                .placements
                .remove_virtual_where(|v| (first..=last).contains(&v.key.image_id)),
            PlacementSelector::Key(_)
            | PlacementSelector::VisibleOrBelow
            | PlacementSelector::AtCell { .. }
            | PlacementSelector::AtCellWithZ { .. }
            | PlacementSelector::InColumn(_)
            | PlacementSelector::InRow(_)
            | PlacementSelector::WithZ(_) => RemovedVirtuals::default(),
        }
    }

    /// Those of `candidates` (image ids) that no placement of the active
    /// screen refers to, real or virtual, scrollback included. Keeps the order
    /// of `candidates`.
    #[must_use]
    pub fn images_without_placements(&self, candidates: &[u64]) -> Vec<u64> {
        let held: HashSet<u64> = self
            .placements
            .iter()
            .map(|p| p.key.image_id)
            .chain(self.placements.virtuals().map(|v| v.key.image_id))
            .collect();
        candidates
            .iter()
            .copied()
            .filter(|id| !held.contains(id))
            .collect()
    }

    /// Delete every sixel and iTerm2 placement whose footprint touches a cell
    /// of `cells`, whole, and free the images that leaves with no placement.
    ///
    /// A placement's footprint is the rows it still shows after its scroll
    /// clip, times the columns from its origin column for its width in cells.
    /// Neither protocol has a delete command, so a text write or an erase over
    /// any cell of one removes the placement outright rather than tearing it.
    /// A kitty placement is never touched: it is drawn over or under the text
    /// by its layer and removed only by an explicit delete or a clear of the
    /// display.
    pub(in crate::buffer) fn delete_overwritten_placements(&mut self, cells: &TouchedCells) {
        // Kitty placements are never deleted here, so a screen with none of
        // the other kind needs no scan whatever else it holds.
        if self.placements.cell_owned_len() == 0 {
            return;
        }
        let end = cells.rows.end.min(self.rows.len());
        if cells.rows.start >= end {
            return;
        }
        let first = self.rows.number_of(cells.rows.start);
        let last = self.rows.number_of(end - 1);
        let victims: HashSet<PlacementInstance> = self
            .placements
            .iter()
            .filter(|p| p.protocol.is_deleted_by_overwrite())
            .filter(|p| footprint_touches(p, (first, last), cells))
            .map(|p| p.instance)
            .collect();
        self.delete_placements_whole(&victims);
    }

    /// Delete the sixel and iTerm2 placements of `rows` that start at or past
    /// column `width`, which a narrowing of those rows to `width` columns
    /// leaves nothing to show, and free the images that leaves with no
    /// placement. A placement on rows that keep their width is not judged.
    ///
    /// A placement that only partly lies beyond the new width stays and is
    /// clipped when drawn; a kitty placement is never removed by a resize.
    pub(in crate::buffer) fn delete_placements_clipped_away(
        &mut self,
        width: usize,
        rows: &NarrowedRows,
    ) {
        if self.placements.cell_owned_len() == 0 {
            return;
        }
        let victims: HashSet<PlacementInstance> = self
            .placements
            .iter()
            .filter(|p| p.protocol.is_deleted_by_overwrite())
            .filter(|p| {
                matches!(
                    p.anchor,
                    PlacementAnchor::Absolute { origin_col, .. }
                        if usize::value_from(origin_col).unwrap_or(usize::MAX) >= width
                )
            })
            .filter(|p| self.is_among_narrowed(p, rows))
            .map(|p| p.instance)
            .collect();
        self.delete_placements_whole(&victims);
    }

    /// Whether a narrowing of `rows` is one of `placement`'s own rows.
    fn is_among_narrowed(&self, placement: &Placement, rows: &NarrowedRows) -> bool {
        let (Some(first), Some(last)) = (first_covered_row(placement), last_covered_row(placement))
        else {
            return false;
        };
        match rows {
            NarrowedRows::Every => true,
            NarrowedRows::Cut(cut) => {
                let cut_first = self.rows.number_of(cut.start);
                let cut_last = self.rows.number_of(cut.end.saturating_sub(1));
                first.is_alternate() == cut_first.is_alternate()
                    && first <= cut_last
                    && last >= cut_first
            }
            NarrowedRows::WrappedFrom(start) => {
                let start = self.rows.number_of(*start);
                first.is_alternate() == start.is_alternate() && first >= start
            }
        }
    }

    /// Delete the placements of `instances` and free the images they leave
    /// with no placement and no name (see
    /// [`Self::settle_removed_images`]).
    fn delete_placements_whole(&mut self, instances: &HashSet<PlacementInstance>) {
        if instances.is_empty() {
            return;
        }
        let removed = self
            .placements
            .remove_where(|p| instances.contains(&p.instance));
        self.settle_removed_images(&removed);
    }

    /// Delete the sixel and iTerm2 placements a line insertion or deletion
    /// cannot carry along, and move the ones it can.
    ///
    /// The text of the retained rows `first..=last` shifts down (`Down`, IL)
    /// or up (`Up`, DL) by `n` rows, rows shifted past either end of the range
    /// being lost. A placement cannot be torn the way text can, so:
    ///
    /// - one wholly inside the range moves with the text, its origin row
    ///   moving by `n`, unless that pushes any of its rows out of the range,
    ///   which deletes it;
    /// - one partly inside the range (crossing its first or last row) is
    ///   deleted;
    /// - one outside the range is untouched.
    ///
    /// Kitty placements never move with IL or DL, and are not looked at.
    pub(in crate::buffer) fn shift_placements_with_lines(
        &mut self,
        (first, last): (usize, usize),
        direction: IndexDirection,
        n: usize,
    ) {
        if n == 0
            || self.placements.cell_owned_len() == 0
            || first > last
            || last >= self.rows.len()
        {
            return;
        }
        let top = self.rows.number_of(first);
        let bottom = self.rows.number_of(last);
        let step = i64::value_from(n).unwrap_or(i64::MAX);
        let delta = match direction {
            IndexDirection::Up => -step,
            IndexDirection::Down => step,
        };
        let mut deleted: HashSet<PlacementInstance> = HashSet::new();
        let mut moved: Vec<(PlacementInstance, RowNumber)> = Vec::new();
        for placement in self
            .placements
            .iter()
            .filter(|p| p.protocol.is_deleted_by_overwrite())
        {
            let (Some(p_first), Some(p_last), PlacementAnchor::Absolute { origin_row, .. }) = (
                first_covered_row(placement),
                last_covered_row(placement),
                placement.anchor,
            ) else {
                continue;
            };
            if p_first.is_alternate() != top.is_alternate() || p_last < top || p_first > bottom {
                continue;
            }
            if p_first < top || p_last > bottom {
                deleted.insert(placement.instance);
                continue;
            }
            match (
                origin_row.checked_offset(delta),
                p_first.checked_offset(delta),
                p_last.checked_offset(delta),
            ) {
                (Some(origin), Some(new_first), Some(new_last))
                    if new_first >= top && new_last <= bottom =>
                {
                    moved.push((placement.instance, origin));
                }
                _ => {
                    deleted.insert(placement.instance);
                }
            }
        }
        self.delete_placements_whole(&deleted);
        for (instance, origin) in moved {
            let _ = self.placements.update(instance, |p| {
                if let PlacementAnchor::Absolute { origin_row, .. } = &mut p.anchor {
                    *origin_row = origin;
                }
            });
        }
    }

    /// Delete the sixel and iTerm2 placements a text write at columns
    /// `[col, col + text_len)` of row `row_idx` overwrites. See
    /// [`Self::delete_overwritten_placements`].
    ///
    /// Only the cells of that span count: a placement elsewhere on the same
    /// row is not affected.
    pub(in crate::buffer) fn clear_images_overwritten_by_text(
        &mut self,
        row_idx: usize,
        col: usize,
        text_len: usize,
    ) {
        self.delete_overwritten_placements(&TouchedCells::in_rows(
            row_idx..row_idx + 1,
            col..col.saturating_add(text_len),
        ));
    }

    /// Place an inline image at the current cursor position.
    ///
    /// The image is stored in the central `ImageStore` and a placement of the
    /// rectangular region `[cursor_y .. cursor_y + size.rows) ×
    /// [cursor_x .. cursor_x + size.cols)` is recorded, `size` being
    /// `request.size`.
    ///
    /// `request` carries the per-cell placement fields, the placement's size
    /// and `request.mode`, which selects where the image is anchored.
    /// [`ImagePlacementMode::Inline`] is the behaviour described below. [`ImagePlacementMode::FixedOrigin`]
    /// instead anchors the image at row 0, column 0 of the visible screen,
    /// clips it to the visible rows and width, and neither scrolls the buffer
    /// nor moves the cursor; `scroll_offset` is returned unchanged.
    ///
    /// This is [`Self::place_image_with_cursor`] with
    /// [`PlacementCursor::BelowImage`]: the cursor is moved to the row
    /// immediately below the image, at column 0. If no row already exists
    /// below the image (the common case: the image was placed at the buffer's
    /// tail), a fresh blank row is appended so subsequent output never
    /// overwrites the image's own cells (the cursor parked on the image's own
    /// last row would let the very next character write destroy the image via
    /// `Self::clear_images_overwritten_by_text`). The only exception is a
    /// primary-buffer image tall enough that appending this row and
    /// re-enforcing the scrollback limit drains the image itself off the top
    /// — an edge case limited to images taller than the entire scrollback,
    /// where the cursor falls back to the last remaining row.
    ///
    /// If the image extends beyond the right edge of the terminal, it is
    /// clipped to the terminal width (cells beyond the edge are not placed).
    /// If the image extends below the visible area, new rows are created
    /// (scrolling if necessary in the primary buffer).
    ///
    /// On the alternate screen the store must stay exactly `height` rows, so
    /// after each growth (the image's rows, then the cursor row below it) the
    /// excess front rows are evicted the way `scroll_up` would: content
    /// scrolls up by the number of rows pushed. The cursor lands on the row
    /// below the image when it is on screen, else on the last row; an image
    /// taller than the screen keeps its bottom rows and clamps its origin to
    /// the top, as the primary fallback does.
    ///
    /// Nothing outside the image's own rectangle is cleared. Inside it, a
    /// sixel or iTerm2 image removes the sixel and iTerm2 placements whose
    /// cells it overwrites, whole; a kitty image removes nothing.
    ///
    /// A sixel or iTerm2 image blanks the cells it covers with the current
    /// format; a kitty image touches none. The image itself lives only in
    /// [`Self::placements`], recorded there when its first cell is on the
    /// buffer: a named key that is already present is replaced and an unnamed
    /// one adds a placement. A named placement that is already on screen keeps
    /// its instance (the request's `placement_instance` is used only for a new
    /// placement), and the result reports the one used.
    ///
    /// Returns a [`PlaceImageResult`] describing the (possibly adjusted)
    /// scroll offset and the TRUE origin row/column of the image —
    /// the origin reflects any `enforce_scrollback_limit` drain that
    /// occurred during placement, so callers must use it (not a
    /// pre-call cursor read) when recording where the image actually
    /// landed.
    pub fn place_image(
        &mut self,
        image: InlineImage,
        scroll_offset: usize,
        request: PlaceImageRequest,
    ) -> PlaceImageResult {
        self.place_image_with_cursor(image, scroll_offset, request, PlacementCursor::BelowImage)
    }

    /// [`Self::place_image`] with an explicit rule for where the cursor ends
    /// up (see [`PlacementCursor`]).
    ///
    /// With [`PlacementCursor::AfterRectangle`] the room the image needs is
    /// made before it is recorded, so the placement is recorded at
    /// its final row. Let `screen_y` be the cursor's screen row, `rows` the
    /// image's height and `bottom` the bottom margin's screen row:
    ///
    /// - The cursor started inside a scroll region that DECSTBM narrowed, and
    ///   `screen_y + rows` is past `bottom`: the region scrolls up by the
    ///   overshoot (`screen_y + rows - bottom`, the way SU does, so placements
    ///   move by the margin rule and DECLRMM confines the scroll). The text
    ///   moved up, so the image's top row is `bottom - rows`, no higher than
    ///   the region's top row, and the cursor ends on the bottom margin. An
    ///   image taller than the region is clipped to the screen.
    /// - Otherwise the image starts on the cursor's row and the screen scrolls
    ///   as line feeds at its bottom do (scrollback grows on the primary
    ///   screen, front rows are evicted on the alternate one) until the cursor
    ///   row below the image is on screen; the cursor ends on the last row
    ///   when that row is past the screen, and on `screen_y + rows` when it is
    ///   not.
    ///
    /// The cursor's column is then `x + cols`, or 0 when that is not a column.
    ///
    /// With [`PlacementCursor::Unmoved`] no room is made: nothing scrolls, the
    /// cursor stays put, and an image that reaches past the bottom of the
    /// screen is clipped there while its placement keeps its full size.
    pub fn place_image_with_cursor(
        &mut self,
        image: InlineImage,
        scroll_offset: usize,
        request: PlaceImageRequest,
        cursor: PlacementCursor,
    ) -> PlaceImageResult {
        self.place_image_from(ImageSource::New(image), scroll_offset, request, cursor)
    }

    /// [`Self::place_image_with_cursor`] for an image the store already holds
    /// under `image_id`: nothing is copied and the stored image keeps its data
    /// (the store's handle and its byte totals are untouched). The image counts
    /// as used again for quota eviction, as if it had just been stored.
    ///
    /// This is the display half of a kitty `a=p`, and of an `a=T` whose image
    /// was just transmitted. A sixel or iTerm2 image is always new, so it goes
    /// through [`Self::place_image_with_cursor`].
    ///
    /// Returns `None`, changing nothing, if no image with that id is stored.
    pub fn place_stored_image_with_cursor(
        &mut self,
        image_id: u64,
        scroll_offset: usize,
        request: PlaceImageRequest,
        cursor: PlacementCursor,
    ) -> Option<PlaceImageResult> {
        if !self.image_store.contains(image_id) {
            return None;
        }
        Some(self.place_image_from(
            ImageSource::Stored(image_id),
            scroll_offset,
            request,
            cursor,
        ))
    }

    /// Make the image of `source` available in the store: store a new one, or
    /// mark a stored one as used again.
    fn store_image_source(&mut self, source: ImageSource) {
        match source {
            ImageSource::New(image) => self.insert_image(image),
            ImageSource::Stored(id) => {
                self.refresh_placed_images();
                self.image_store.touch(id);
            }
        }
    }

    /// The placement logic shared by [`Self::place_image_with_cursor`] and
    /// [`Self::place_stored_image_with_cursor`].
    fn place_image_from(
        &mut self,
        source: ImageSource,
        scroll_offset: usize,
        request: PlaceImageRequest,
        cursor: PlacementCursor,
    ) -> PlaceImageResult {
        let image_id = source.id();
        let request = self.with_stable_instance(image_id, request);
        // No placement is larger than the cap, whatever the caller asked for:
        // the loops below that grow and scroll the buffer by the image's rows
        // are bounded by it.
        let request = PlaceImageRequest {
            size: PlacementSize {
                cols: request.size.cols.min(MAX_PLACEMENT_EXTENT),
                rows: request.size.rows.min(MAX_PLACEMENT_EXTENT),
                ..request.size
            },
            ..request
        };
        let PlaceImageRequest {
            protocol,
            placement_instance,
            mode,
            size,
            ..
        } = request;
        if mode == ImagePlacementMode::FixedOrigin {
            return self.place_image_fixed_origin(source, scroll_offset, request);
        }

        let display_cols = usize::value_from(size.cols).unwrap_or(usize::MAX);
        let display_rows = usize::value_from(size.rows).unwrap_or(usize::MAX);
        // Where the cursor was, wrap state included, for a placement that does
        // not move it.
        let cursor_before = (self.cursor.pos.x, self.wrap_state);
        // A cursor holding a pending wrap has no column left on its line.
        let start_col = self.next_write_column();

        // Clamp display_cols to not exceed terminal width.
        let effective_cols = display_cols.min(self.width.saturating_sub(start_col));

        // A sixel or iTerm2 image replaces the placements of the same kind
        // that cover any cell of its footprint, whole. Done before the new
        // image is stored, so a deleted image's data is never confused with
        // the new one's.
        if protocol.is_deleted_by_overwrite() {
            let first_row = self.cursor.pos.y;
            self.delete_overwritten_placements(&TouchedCells::band(
                first_row..first_row.saturating_add(display_rows),
                start_col..start_col + effective_cols,
            ));
        }

        self.store_image_source(source);

        let room = self.make_room_for_inline_image(cursor, display_rows);
        let mut current_offset = scroll_offset;

        // The rows of the rectangle that exist as cells: all of them, unless
        // the image is taller than the scroll region it was placed in, when
        // the rows outside the region's page area are already cut.
        let shown_rows = display_rows
            .saturating_sub(usize::value_from(room.cut.top).unwrap_or(usize::MAX))
            .saturating_sub(usize::value_from(room.cut.bottom).unwrap_or(usize::MAX));

        // The origin is recorded as a stable row number, so the scrollback
        // drains below need no compensation: the origin index is re-derived
        // from the number after each one. The top row of the rectangle can lie
        // above the first retained row (a tall image whose top rows are cut);
        // its number is the first shown row's, moved up by the cut.
        let first_shown = self.rows.number_of(room.origin_idx);
        let origin_row = i64::value_from(room.cut.top)
            .ok()
            .and_then(|cut| first_shown.checked_offset(-cut))
            .unwrap_or(first_shown);
        let fits = self.grow_inline(room, start_col, (effective_cols, shown_rows));
        if fits && protocol.is_deleted_by_overwrite() {
            self.blank_covered_cells(room.origin_idx, start_col, (effective_cols, shown_rows));
        }

        // An image none of whose first cell fits (e.g. the cursor sat past the
        // last column) is shown nowhere, and nothing could ever free it. A
        // sixel or iTerm2 image is unnameable: drop it now. A Kitty image's
        // data stays addressable by id regardless.
        if !fits && protocol != ImageProtocol::Kitty {
            let _ = self.image_store.remove(image_id);
        }

        // Record the placement before any eviction below, so a drain that
        // takes the image's rows takes the placement with them.
        let evictions = if fits {
            self.record_put(&request, image_id, (origin_row, start_col), size, room.cut)
        } else {
            PlacementEvictions::default()
        };

        // Nothing grew past the screen and the cursor never moved: there is
        // nothing to trim or park.
        if cursor == PlacementCursor::Unmoved {
            self.debug_assert_invariants();
            return PlaceImageResult {
                scroll_offset: current_offset,
                origin_row,
                origin_col: start_col,
                placement_instance,
                evictions,
            };
        }

        // Enforce scrollback limit — this may drain rows from the top.
        if self.kind == BufferType::Primary {
            current_offset = self.enforce_scrollback_limit(current_offset);
        } else {
            self.trim_alternate_to_height();
        }

        current_offset =
            self.park_cursor_below_image(origin_row, display_rows, room.cursor_cap, current_offset);
        match cursor {
            PlacementCursor::AfterRectangle => {
                let x_end = start_col.saturating_add(display_cols);
                self.cursor.pos.x = if x_end >= self.width { 0 } else { x_end };
                self.settle_wrap();
            }
            PlacementCursor::BelowImage | PlacementCursor::Unmoved => {}
            PlacementCursor::RestoreAfterPlacing => {
                // The row follows the placement's origin (placement may have
                // scrolled it); the column and the wrap state are exactly what
                // they were, so a pending wrap and an inner pending column
                // stay as they were.
                self.restore_cursor_to_cell(origin_row, start_col);
                (self.cursor.pos.x, self.wrap_state) = cursor_before;
            }
        }

        self.debug_assert_invariants();
        PlaceImageResult {
            scroll_offset: current_offset,
            origin_row,
            origin_col: start_col,
            placement_instance,
            evictions,
        }
    }

    /// Grow the buffer to hold an inline image's rows as `room` allows. Returns
    /// whether the image's first cell is on the buffer, which is what makes a
    /// placement worth recording.
    ///
    /// Rows are appended by pushing and trimmed from the top afterwards by
    /// `enforce_scrollback_limit`: `scroll_up()` keeps `rows.len()` constant
    /// and would never make room.
    fn grow_inline(
        &mut self,
        room: InlineRoom,
        start_col: usize,
        (cols, rows): (usize, usize),
    ) -> bool {
        let grow_to = match room.growth {
            RowGrowth::ScrollScreen => room.origin_idx.saturating_add(rows),
            RowGrowth::WithinScreen => room
                .origin_idx
                .saturating_add(rows)
                .min(self.visible_window_start(0) + self.height),
        };
        while self.rows.len() < grow_to {
            self.push_row(RowOrigin::HardBreak, RowJoin::NewLogicalLine);
        }
        self.first_cell_is_on_buffer(room.origin_idx, start_col, (cols, rows))
    }

    /// Replace every cell a sixel or iTerm2 image covers with a blank carrying
    /// the current format, as the image's own cells always were: the cells
    /// beneath an image take the active background, and a wide character
    /// the image lands on is cleaned up whole.
    ///
    /// The image itself is a placement, not a cell: no cell is left carrying
    /// an image. Covers the rows `origin_row..origin_row + rows` that exist and
    /// the columns `origin_col..origin_col + cols` that are on the screen.
    fn blank_covered_cells(
        &mut self,
        origin_row: usize,
        origin_col: usize,
        (cols, rows): (usize, usize),
    ) {
        for row_idx in origin_row..origin_row.saturating_add(rows).min(self.rows.len()) {
            let tag = self.current_tag.clone();
            let row = &mut self.rows[row_idx];
            for col in origin_col..origin_col.saturating_add(cols).min(self.width) {
                row.set_blank_cell(col, tag.clone());
            }
            self.rows.invalidate(row_idx);
        }
    }

    /// Whether a placement of `(cols, rows)` cells at retained row index
    /// `origin_row` and column `origin_col` has its first cell on the buffer:
    /// it is not empty, its row exists and its column is on the screen.
    const fn first_cell_is_on_buffer(
        &self,
        origin_row: usize,
        origin_col: usize,
        (cols, rows): (usize, usize),
    ) -> bool {
        cols > 0 && rows > 0 && origin_row < self.rows.len() && origin_col < self.width
    }

    /// Store `image`, ranking quota victims by which images a placement of the
    /// active screen currently shows: unplaced ones are evicted first.
    pub fn insert_image(&mut self, image: InlineImage) {
        self.refresh_placed_images();
        self.image_store.insert(image);
    }

    /// Make the room an inline image of `rows` rows needs, and say where it
    /// starts. Only [`PlacementCursor::AfterRectangle`] makes room ahead of
    /// time (see [`Self::place_image_with_cursor`]); [`PlacementCursor::Unmoved`]
    /// makes none and the other rules start the image on the cursor's row and
    /// let the buffer grow below it.
    ///
    /// In a narrowed scroll region the image ends on the row above the bottom
    /// margin. One taller than the room between the margins is aligned to that
    /// bottom row, so what shows is its bottom part, and the rows above the
    /// region's top row are cut (kitty scrolls the region by the whole excess
    /// and clips the image to the page area, which comes to the same). When the
    /// number of the rectangle's top row cannot be represented (it would lie
    /// before row 0, or before the alternate screen's first row), the image is
    /// instead placed at the region's top row with its rows below the bottom
    /// margin cut, so that its top part shows.
    fn make_room_for_inline_image(&mut self, cursor: PlacementCursor, rows: usize) -> InlineRoom {
        let from_cursor = InlineRoom {
            origin_idx: self.cursor.pos.y,
            growth: RowGrowth::ScrollScreen,
            cursor_cap: None,
            cut: RowClip::default(),
        };
        if cursor == PlacementCursor::Unmoved {
            return InlineRoom {
                growth: RowGrowth::WithinScreen,
                ..from_cursor
            };
        }
        if cursor != PlacementCursor::AfterRectangle {
            return from_cursor;
        }
        let (top, bottom) = (self.scroll_region_top, self.scroll_region_bottom);
        let narrowed = top > 0 || bottom + 1 < self.height;
        let screen_y = self.cursor_screen_y();
        let overshoot = screen_y.saturating_add(rows).saturating_sub(bottom);
        if !narrowed || screen_y < top || screen_y > bottom || overshoot == 0 {
            return from_cursor;
        }

        self.scroll_region_up_n(overshoot);
        // The text moved up and the cursor stayed: the image ends on the row
        // above the bottom margin.
        let window_start = self.visible_window_start(0);
        let cursor_cap = Some(self.rows.number_of(window_start + bottom));
        // The rows between the margins the image can occupy: one is always
        // shown, so a region of a single row still shows the image's last row.
        let room = bottom.saturating_sub(top).max(1);
        if rows <= room {
            return InlineRoom {
                origin_idx: window_start + bottom.saturating_sub(rows).max(top),
                growth: RowGrowth::WithinScreen,
                cursor_cap,
                cut: RowClip::default(),
            };
        }

        // `rows` is at most the cap, so the cut fits a `u32`.
        let above_region = u32::value_from(rows - room).unwrap_or(u32::MAX);
        let region_top = self.rows.number_of(window_start + top);
        let top_is_numbered = region_top
            .checked_offset(-i64::from(above_region))
            .is_some();
        let cut = if top_is_numbered {
            RowClip {
                top: above_region,
                bottom: 0,
            }
        } else {
            RowClip {
                top: 0,
                bottom: above_region,
            }
        };
        InlineRoom {
            origin_idx: window_start + top,
            growth: RowGrowth::WithinScreen,
            cursor_cap,
            cut,
        }
    }

    /// Move the cursor to the row below an inline image whose top row is
    /// `origin_row` and `display_rows` tall, appending a blank row first when
    /// none exists there. Returns the scroll offset after any scrollback trim
    /// the appended row caused. The column is the caller's to set.
    ///
    /// The row is found from the image's row *number*, not from an index read
    /// earlier: the image's top rows may have been evicted since (an image
    /// taller than the screen and its scrollback), which moves every retained
    /// index but no number.
    ///
    /// `cursor_cap` is a row the cursor must not pass: the bottom margin the
    /// scroll region made room against. With it the cursor never lands below
    /// that row, and no row is appended.
    fn park_cursor_below_image(
        &mut self,
        origin_row: RowNumber,
        display_rows: usize,
        cursor_cap: Option<RowNumber>,
        mut current_offset: usize,
    ) -> usize {
        let below_number = |cap: Option<RowNumber>| {
            let below = origin_row.saturating_add(display_rows);
            cap.map_or(below, |cap| below.min(cap))
        };
        let mut final_row = below_number(cursor_cap)
            .rows_after(self.rows.base())
            .unwrap_or(0);
        if final_row >= self.rows.len() {
            // No row exists below the image yet (the common case: the image
            // was placed at the buffer's tail). Append one so subsequent
            // output lands below the image instead of overwriting it.
            self.push_row(RowOrigin::HardBreak, RowJoin::NewLogicalLine);

            if self.kind == BufferType::Primary {
                current_offset = self.enforce_scrollback_limit(current_offset);
            } else {
                self.trim_alternate_to_height();
            }

            final_row = below_number(cursor_cap)
                .rows_after(self.rows.base())
                .unwrap_or(0);
        }
        if final_row < self.rows.len() {
            self.cursor.pos.y = final_row;
        } else {
            self.cursor.pos.y = self.rows.len().saturating_sub(1);
        }
        self.cursor.pos.x = 0;
        self.settle_wrap();
        current_offset
    }

    /// [`ImagePlacementMode::FixedOrigin`] half of [`Self::place_image`].
    ///
    /// Anchors the image at row 0, column 0 of the visible screen and covers
    /// only the cells that fit on it. No row is pushed, nothing scrolls, and
    /// the cursor is untouched, so only the image's own rows are dirtied. The
    /// returned `scroll_offset` is the caller's, unchanged.
    fn place_image_fixed_origin(
        &mut self,
        source: ImageSource,
        scroll_offset: usize,
        request: PlaceImageRequest,
    ) -> PlaceImageResult {
        let PlaceImageRequest {
            protocol,
            image_number,
            placement_id,
            z_index,
            source_crop,
            placement_instance,
            subcell_offset,
            mode: _,
            size,
        } = request;
        let image_id = source.id();
        let display_cols = usize::value_from(size.cols)
            .unwrap_or(usize::MAX)
            .min(self.width);
        let display_rows = usize::value_from(size.rows)
            .unwrap_or(usize::MAX)
            .min(self.height);
        // A young primary buffer holds fewer rows than the screen is tall. Its
        // missing rows are screen rows all the same, so materialise the ones
        // the image needs (never more than `height`, so no scrollback grows).
        while self.rows.len() < display_rows {
            self.push_row(RowOrigin::HardBreak, RowJoin::NewLogicalLine);
        }
        let first_row = self.visible_window_start(0);

        self.store_image_source(source);

        // Only the rows the image covers: an image lower on the screen is not
        // under it and must survive. A kitty placement takes nothing from
        // another placement, so only a sixel or iTerm2 image clears here.
        if protocol.is_deleted_by_overwrite() {
            self.delete_overwritten_placements(&TouchedCells::band(
                first_row..first_row + display_rows,
                0..display_cols,
            ));
        }

        let evictions = if display_cols > 0 && display_rows > 0 {
            let evictions = self.place_image_at(
                image_id,
                first_row,
                0,
                PlacementSize {
                    cols: saturating_u32(display_cols),
                    rows: saturating_u32(display_rows),
                    mode: size.mode,
                },
                protocol,
                image_number,
                placement_id,
                z_index,
                source_crop,
                placement_instance,
                subcell_offset,
            );
            // `place_image_at` recorded the clipped rectangle; the
            // placement's size is the requested one, clipped only when drawn.
            let _ = self
                .placements
                .update(PlacementInstance::from_raw(placement_instance), |p| {
                    p.size = size;
                });
            evictions
        } else {
            if protocol != ImageProtocol::Kitty {
                let _ = self.image_store.remove(image_id);
            }
            PlacementEvictions::default()
        };

        self.debug_assert_invariants();
        PlaceImageResult {
            scroll_offset,
            origin_row: self.rows.number_of(first_row),
            origin_col: 0,
            placement_instance,
            evictions,
        }
    }

    /// Restore the alternate screen's exactly-`height`-rows invariant after
    /// image placement grew the store.
    ///
    /// `place_image` makes room for the image and for the cursor row below it
    /// by pushing rows. The primary screen keeps those rows as scrollback
    /// (`enforce_scrollback_limit` trims only past the limit); the alternate
    /// screen has no scrollback, so the excess front rows are evicted through
    /// [`Buffer::evict_front_rows`], the same path `scroll_up` uses. The
    /// content therefore scrolls up by exactly the number of rows pushed, as a
    /// line feed at the bottom would, and placement and mark
    /// bookkeeping stay consistent.
    ///
    /// Callers that need an image's rows afterwards find them again from the
    /// stable row numbers, as the primary branch does: an origin that scrolled
    /// off the top (an image taller than the screen) is below the new base.
    fn trim_alternate_to_height(&mut self) {
        let excess = self.rows.len().saturating_sub(self.height);
        if excess > 0 {
            let _ = self.evict_front_rows(excess);
        }
    }

    /// Put the cursor back on the cell `(origin_row, origin_col)` the image
    /// was placed at ([`PlacementCursor::RestoreAfterPlacing`]).
    ///
    /// The row is located by its stable [`RowNumber`], never by an index read
    /// before the placement: placement can evict scrollback rows from the top,
    /// which shifts every retained index. An origin row that was itself
    /// evicted, or one that scrolled above the live window (an image taller
    /// than the space below the cursor), clamps to the top of the live
    /// window: the cursor is never parked in off-screen scrollback, where the
    /// next write would be invisible. DECOM is not consulted, and an origin
    /// still inside the window is restored exactly even when placement
    /// scrolled the screen.
    fn restore_cursor_to_cell(&mut self, origin_row: RowNumber, origin_col: usize) {
        let origin = origin_row.rows_after(self.rows.base()).unwrap_or(0);
        let y = origin.max(self.visible_window_start(0));
        self.set_cursor_pos_raw(CursorPos { x: origin_col, y });
    }

    /// Record a placement of an image at an explicit screen origin `(origin_row,
    /// origin_col)` WITHOUT moving the cursor or scrolling the buffer.
    ///
    /// The image must already be in the image store. A placement positioned
    /// from another one goes through [`Self::place_relative_image`] instead.
    ///
    /// `size` is the placement's footprint and is recorded as the placement's
    /// size; the part that lies off the buffer is clipped when drawn.
    ///
    /// When the placement's first cell is on the buffer it is recorded in
    /// [`Self::placements`], anchored at the origin row's number. A named
    /// placement that is already on screen keeps its instance
    /// (`placement_instance` is used only for a new placement).
    ///
    /// Returns how many placements the store's cap evicted to make room.
    #[allow(clippy::too_many_arguments)]
    // All parameters are required image placement inputs; grouping into a
    // struct would obscure the data flow without reducing coupling, matching
    // the established convention for `place_image`-adjacent methods.
    pub fn place_image_at(
        &mut self,
        image_id: u64,
        origin_row: usize,
        origin_col: usize,
        size: PlacementSize,
        protocol: ImageProtocol,
        image_number: Option<u32>,
        placement_id: Option<u32>,
        z_index: i32,
        source_crop: Option<SourceCrop>,
        placement_instance: u64,
        subcell_offset: Option<SubCellOffset>,
    ) -> PlacementEvictions {
        let placement_instance = self.instance_for_put(image_id, placement_id, placement_instance);
        let covered = (
            usize::value_from(size.cols).unwrap_or(usize::MAX),
            usize::value_from(size.rows).unwrap_or(usize::MAX),
        );
        let fits = self.first_cell_is_on_buffer(origin_row, origin_col, covered);
        if fits && protocol.is_deleted_by_overwrite() {
            self.blank_covered_cells(origin_row, origin_col, covered);
        }

        // An image that is not in the store has nothing to show, so it is not
        // recorded.
        if !self.image_store.contains(image_id) {
            return PlacementEvictions::default();
        }
        if fits {
            let origin_row = self.rows.number_of(origin_row);
            self.record_placement(Placement {
                key: StorePlacementKey {
                    image_id,
                    placement_id: placement_id.unwrap_or(0),
                },
                instance: PlacementInstance::from_raw(placement_instance),
                protocol,
                image_number,
                anchor: PlacementAnchor::Absolute {
                    origin_row,
                    origin_col: saturating_u32(origin_col),
                },
                size,
                z_index,
                source_crop,
                subcell_offset,
                clip: RowClip::default(),
                revision: PlacementsGeneration::default(),
            })
        } else {
            PlacementEvictions::default()
        }
    }

    /// Place an image positioned from another placement, without moving the
    /// cursor or scrolling the buffer, and return the instance it is stored
    /// under with how many placements the store's cap evicted to make room.
    ///
    /// `placement` carries the anchor (relative to a placement or to a virtual
    /// placement), the size and the rest of what is stored; its `instance` is
    /// used only when the placement is new, and its `revision` and `clip` are
    /// the store's to set. The image must already be in the image store.
    ///
    /// The placement is stored with its anchor, so it follows its parent:
    /// wherever the parent is resolved to (a re-put, a scroll, a reflow), the
    /// child is drawn at the parent's origin plus the offset, and it is
    /// removed with the parent. A named placement that already exists is
    /// replaced in place and keeps its instance, so the placements relative to
    /// it keep following it.
    ///
    /// Only the store records the placement: a relative placement is a kitty
    /// one, and kitty placements stamp no cell. A child of a virtual placement
    /// names it by instance: it is positioned from the placeholder cells that
    /// show that virtual placement when it is resolved, and it is removed when
    /// that virtual placement is, never taken over by a later one.
    ///
    /// # Errors
    ///
    /// The store's refusal of the anchor ([`PlacementError::MissingParent`]
    /// for a parent the store does not hold, [`PlacementError::WouldCycle`]
    /// for an anchor that would make the placement its own ancestor). The
    /// buffer is unchanged.
    pub fn place_relative_image(
        &mut self,
        placement: Placement,
    ) -> Result<StoredPlacement, PlacementError> {
        let outcome = self.keep_placed_current(placement.key.image_id, |buf| {
            buf.placements.insert(Placement {
                clip: RowClip::default(),
                ..placement
            })
        })?;
        let evictions = self.settle_insert_evictions(&outcome);
        self.debug_assert_invariants();
        self.debug_assert_placements();
        Ok(StoredPlacement {
            instance: outcome.instance,
            evictions,
        })
    }
}
