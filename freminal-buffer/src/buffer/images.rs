// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Inline image placement and management for the terminal buffer.
//!
//! This module contains methods for placing, clearing, and querying image
//! cells within the buffer, including support for the Kitty graphics protocol
//! and iTerm2 inline images.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use conv2::ValueFrom;
use freminal_common::buffer_states::{
    buffer_type::BufferType, cursor::CursorPos, format_tag::FormatTag, row_number::RowNumber,
    unicode_placeholder::ResolvedPlaceholder,
};

use crate::{
    image_store::{
        ImagePlacement, ImageProtocol, ImageStore, InlineImage, SourceCrop, SubCellOffset,
    },
    placement_store::{
        PlaceholderRun, Placement, PlacementAnchor, PlacementError, PlacementInstance,
        PlacementKey as StorePlacementKey, PlacementSize, PlacementStore, PlacementsGeneration,
        ResolvedPlacement, RowClip, VirtualPlacement,
    },
    row::{Row, RowJoin, RowOrigin},
};

use super::flatten::row_placeholders;
use super::{Buffer, ReflowRemap};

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
}

/// Everything [`Buffer::place_image`] needs to know about an image besides the
/// image itself and the caller's scroll offset: how it is identified on the
/// wire, how it is drawn, and where it is anchored.
///
/// The fields other than `mode` and `size` are stamped onto every cell the
/// placement covers (see [`ImagePlacement`]); `mode` only steers placement.
/// `size` is the placement's own size: the cells it stamps, and the size it is
/// recorded with. The image carries no size of its own, so two placements of
/// one image can differ.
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

/// The per-cell fields stamped on every cell of one placement; see
/// [`ImagePlacement`]. The cell position fields are filled in per cell.
#[derive(Debug, Clone, Copy)]
struct CellStamp {
    image_id: u64,
    protocol: ImageProtocol,
    image_number: Option<u32>,
    placement_id: Option<u32>,
    z_index: i32,
    source_crop: Option<SourceCrop>,
    placement_instance: u64,
    subcell_offset: Option<SubCellOffset>,
}

/// Result of [`Buffer::place_image`]: the scroll offset adjustment made by
/// scrollback trimming, plus the TRUE stamped origin of the image.
///
/// `origin_row`/`origin_col` reflect where the image's top-left cell
/// (`row_in_image == 0`, `col_in_image == 0`) actually landed. `origin_row` is
/// a stable [`RowNumber`]: it names the row itself, so it stays
/// correct however many rows an `enforce_scrollback_limit` drain during this
/// call (or a later eviction) removes above it. Convert it to a retained index
/// with [`Buffer::row_index_of`]; `None` means the row has since been evicted.
/// Callers that need to record a placement's origin (e.g. Kitty
/// relative-placement parents) must use these fields rather than
/// re-reading the cursor before calling `place_image`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceImageResult {
    /// The (possibly adjusted) scroll offset, mirroring the value
    /// previously returned directly by `place_image`.
    pub scroll_offset: usize,
    /// The logical row number at which the image's top-left cell was
    /// actually stamped.
    pub origin_row: RowNumber,
    /// The column at which the image's top-left cell was actually stamped.
    pub origin_col: usize,
    /// The placement instance id this call stamped every
    /// cell with — echoed back from the caller-supplied `placement_instance`
    /// argument (or the instance the store already holds under the request's
    /// named key), so the caller can refer to the placement without keeping a
    /// second copy around.
    pub placement_instance: u64,
}

/// Identity of one on-screen placement: the image it shows plus the
/// per-display placement-instance id minted when it was put. Two placements of
/// the same image differ in the second field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlacementKey {
    image_id: u64,
    instance: u64,
}

impl PlacementKey {
    const fn of(placement: &ImagePlacement) -> Self {
        Self {
            image_id: placement.image_id,
            instance: placement.placement_instance,
        }
    }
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

/// Which way an index command moves the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IndexDirection {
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
    /// from the runs that name that virtual placement, at the minimum row and
    /// the minimum column among them (for a parent with placement id 0, the
    /// runs of the image's most recently created virtual placement, the one a
    /// placeholder with no underline colour names).
    ///
    /// When no run names its parent (none of its placeholders lie in that
    /// span), the placement is left out.
    pub(in crate::buffer) fn resolve_placements(
        &self,
        runs: &[PlaceholderRun],
    ) -> Vec<ResolvedPlacement> {
        let mut parents: Vec<StorePlacementKey> = Vec::new();
        for placement in self.placements.iter() {
            if let PlacementAnchor::RelativeToVirtual { parent, .. } = placement.anchor
                && !parents.contains(&parent)
            {
                parents.push(parent);
            }
        }
        if parents.is_empty() {
            return self.placements.resolve_all(|_| None);
        }
        let origins = self.virtual_parent_origins(&parents, runs);
        self.placements.resolve_all(|key| {
            origins
                .iter()
                .find(|(parent, _)| *parent == key)
                .and_then(|(_, origin)| *origin)
        })
    }

    /// The origin of each of the virtual placements `parents`: the minimum
    /// row and minimum column of the placeholder runs that name it, or `None`
    /// when none does.
    fn virtual_parent_origins(
        &self,
        parents: &[StorePlacementKey],
        runs: &[PlaceholderRun],
    ) -> Vec<(StorePlacementKey, Option<(RowNumber, i64)>)> {
        parents
            .iter()
            .map(|parent| (*parent, self.origin_from_runs(*parent, runs)))
            .collect()
    }

    /// The origin of virtual placement `parent` as its placeholder runs give
    /// it: the minimum row, and the minimum column among all the runs. `None`
    /// when `parent` names no virtual placement or no run names it.
    fn origin_from_runs(
        &self,
        parent: StorePlacementKey,
        runs: &[PlaceholderRun],
    ) -> Option<(RowNumber, i64)> {
        let instance = self
            .placements
            .virtual_for(parent.image_id, parent.placement_id)?
            .instance;
        let mut named = runs.iter().filter(|run| run.virtual_instance == instance);
        let first = named.next()?;
        let (row, col) = named.fold((first.origin_row, first.origin_col), |(row, col), run| {
            (row.min(run.origin_row), col.min(run.origin_col))
        });
        Some((row, i64::from(col)))
    }

    /// The resolved placeholder cells of the row at retained index `index`.
    ///
    /// Borrowed from the row's flatten cache entry when that is up to date (the
    /// row is clean and has an entry), and computed from the row's cells
    /// otherwise, so the answer is right whether or not a flatten has run since
    /// the row changed. A row evicted to a compressed block has none: it lies
    /// outside every flatten window, which decompresses what it reads.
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
    /// The store's cap on virtual placements applies (the oldest is evicted).
    /// The returned instance is the one placeholder cells of this placement
    /// must carry.
    pub fn register_virtual_placement(
        &mut self,
        key: StorePlacementKey,
        size: PlacementSize,
        z_index: i32,
    ) -> PlacementInstance {
        self.placements
            .insert_virtual(VirtualPlacement {
                key,
                instance: PlacementInstance::new(),
                size,
                z_index,
            })
            .instance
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

    /// Remove every virtual placement of `image_id` from the active screen,
    /// named or not. Returns how many were removed.
    pub fn remove_virtual_placements_of_image(&mut self, image_id: u64) -> usize {
        self.placements
            .remove_virtual_where(|v| v.key.image_id == image_id)
            .len()
    }

    /// Remove every placement of `image_id` from the active screen's store,
    /// and the placements relative to them (their cells are cleared too).
    ///
    /// For an image whose data has just been freed: nothing is left to show.
    /// The cells of the removed placements themselves are not touched (the
    /// caller freed the image because none remain). Virtual placements are
    /// removed by [`Self::remove_virtual_placements_of_image`].
    pub fn remove_placements_of_image(&mut self, image_id: u64) {
        self.drop_placements_of_images(&[image_id]);
    }

    /// Remove every virtual placement of the active screen. Returns how many
    /// were removed.
    pub fn remove_all_virtual_placements(&mut self) -> usize {
        self.placements.remove_virtual_where(|_| true).len()
    }

    /// The placement instance a put of `(image_id, placement_id)` stamps on
    /// its cells: the instance the active store already holds under that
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
    /// keeps its instance (the cells stamped for the put carry it, and so does
    /// the store entry that is replaced), so placements relative to it keep
    /// following it.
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
    /// so `placement.instance` must be the one the cells were stamped with:
    /// [`Self::instance_for_put`] makes the two agree. An unnamed key never
    /// collides.
    pub(in crate::buffer) fn record_placement(&mut self, placement: Placement) {
        // A placement with no row left shows nothing and is never stored.
        if placement.clip.covers_all_of(placement.size.rows) {
            return;
        }
        // An absolute anchor is always accepted; only a relative one can be
        // refused.
        let inserted = self.placements.insert(placement);
        debug_assert!(inserted.is_ok(), "an absolute placement is always valid");
        if let Ok(outcome) = inserted {
            self.clear_cells_of_cascaded(&outcome.evicted);
        }
    }

    /// Record the placement `request` made of image `image_id`, anchored at
    /// `origin` (the origin row's number and the origin column) and `size`
    /// cells large, under the instance the put stamped on its cells.
    fn record_put(
        &mut self,
        request: &PlaceImageRequest,
        image_id: u64,
        (origin_row, origin_col): (RowNumber, usize),
        size: PlacementSize,
    ) {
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
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        });
    }

    /// Remove the placements whose instance is in `instances` (the instances
    /// stamped on cells a clear just took).
    fn drop_placements_of_instances(&mut self, mut instances: Vec<u64>) {
        if instances.is_empty() || self.placements.is_empty() {
            return;
        }
        instances.sort_unstable();
        instances.dedup();
        self.remove_placements_where(|p| instances.binary_search(&p.instance.get()).is_ok());
    }

    /// Remove every placement `pred` matches from the active store, together
    /// with the placements relative to them, and clear the cells of those
    /// relative placements.
    ///
    /// The one way the buffer removes placements by predicate, so that a
    /// removal never leaves a child's cells behind on screen after the store
    /// dropped the child. The cells of the matched placements themselves are
    /// the caller's to clear, by the same rule it matched them with.
    fn remove_placements_where(&mut self, pred: impl FnMut(&Placement) -> bool) {
        let removed = self.placements.remove_where(pred);
        self.clear_cells_of_cascaded(&removed);
    }

    /// Clear the cells of the placements in `removed` that went because the
    /// placement they are relative to went too.
    ///
    /// `removed` is what a store removal returned. A placement relative to
    /// another member of the set is a cascaded one; the others were removed in
    /// their own right and have their cells cleared by whoever removed them.
    fn clear_cells_of_cascaded(&mut self, removed: &[Placement]) {
        if removed.len() < 2 || self.image_cell_count == 0 {
            return;
        }
        let instances: HashSet<PlacementInstance> = removed.iter().map(|p| p.instance).collect();
        let cascaded: HashSet<u64> = removed
            .iter()
            .filter(|p| {
                matches!(
                    p.anchor,
                    PlacementAnchor::RelativeToPlacement { parent, .. } if instances.contains(&parent)
                )
            })
            .map(|p| p.instance.get())
            .collect();
        if !cascaded.is_empty() {
            self.clear_cells_matching(|stamped| cascaded.contains(&stamped.placement_instance));
        }
    }

    /// Clear every image cell of the buffer whose placement `matches`, and
    /// return how many cells that cleared. Leaves the placement store alone.
    fn clear_cells_matching(&mut self, matches: impl Fn(&ImagePlacement) -> bool) -> usize {
        let mut cleared = 0usize;
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            // Compact and evicted rows hold no image cells.
            if row.is_compact() || row.is_evicted() {
                continue;
            }
            let mut changed = false;
            for cell in row.cells_mut() {
                if cell.image_placement().is_some_and(&matches) {
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                *entry = None;
            }
        }
        self.image_cell_count -= cleared;
        cleared
    }

    /// Clear the cells of the named placement `(image_id, placement_id)`
    /// without removing the placement from the store.
    ///
    /// For a re-put of a named placement: the store replaces the placement in
    /// place and keeps its identity (so placements relative to it keep
    /// following it), while the old cells are cleared here ahead of the new
    /// ones. An unnamed placement (id 0) names no one placement, so nothing is
    /// cleared.
    pub fn clear_named_placement_cells(&mut self, image_id: u64, placement_id: u32) {
        if placement_id == 0 {
            return;
        }
        let _ = self.clear_cells_matching(|stamped| {
            stamped.image_id == image_id && stamped.placement_id == Some(placement_id)
        });
    }

    /// Remove every placement of one of `image_ids`.
    fn drop_placements_of_images(&mut self, image_ids: &[u64]) {
        if image_ids.is_empty() || self.placements.is_empty() {
            return;
        }
        self.remove_placements_where(|p| image_ids.contains(&p.key.image_id));
    }

    /// Remove every placement whose last covered row is before `base`: its
    /// rows have all been evicted.
    pub(in crate::buffer) fn drop_placements_below(&mut self, base: RowNumber) {
        if self.placements.is_empty() {
            return;
        }
        self.remove_placements_where(|p| {
            last_covered_row(p)
                .is_some_and(|last| last.is_alternate() == base.is_alternate() && last < base)
        });
    }

    /// Remove every placement whose last covered row is at or after `start`:
    /// the ones that touch the rows from `start` on, or lie below them.
    pub(in crate::buffer) fn drop_placements_from(&mut self, start: RowNumber) {
        if self.placements.is_empty() {
            return;
        }
        self.remove_placements_where(|p| {
            last_covered_row(p)
                .is_some_and(|last| last.is_alternate() == start.is_alternate() && last >= start)
        });
    }

    /// Move every absolutely anchored placement's origin through a reflow's
    /// `remap`, so the placement stays on the cell it was put on.
    ///
    /// The origin follows its own cell ([`ReflowRemap::map_cell`]): a row that
    /// re-wraps sends each of its cells to the piece that now holds it, so the
    /// origin takes the new row and the new column. The size is unchanged; a
    /// placement that now reaches past the right edge is clipped when drawn. A
    /// placement whose origin cell no longer maps (its row was evicted) is
    /// removed.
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
            match remap.map_cell(origin_row, old_col) {
                Some((new_row, new_col)) => {
                    let new_col = saturating_u32(new_col);
                    if new_row != origin_row || new_col != origin_col {
                        moved.push((placement.instance, new_row, new_col));
                    }
                }
                None => {
                    lost.insert(placement.instance);
                }
            }
        }
        if !lost.is_empty() {
            self.remove_placements_where(|p| lost.contains(&p.instance));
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

        let removed: HashSet<PlacementInstance> = moves
            .iter()
            .filter(|(_, outcome)| matches!(outcome, PlacementMove::Remove))
            .map(|(instance, _)| *instance)
            .collect();
        if !removed.is_empty() {
            self.remove_placements_where(|p| removed.contains(&p.instance));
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

    /// Set an image cell at a specific (row, col) position in the buffer.
    ///
    /// Also invalidates the corresponding row cache entry, and raises the
    /// image's stamp horizon to this row.
    pub fn set_image_cell_at(
        &mut self,
        row_idx: usize,
        col_idx: usize,
        placement: ImagePlacement,
        tag: FormatTag,
    ) {
        let image_id = placement.image_id;
        if self.set_image_cell_unstamped(row_idx, col_idx, placement, tag) {
            self.stamp_image_row(image_id, row_idx);
        }
    }

    /// [`Self::set_image_cell_at`] without raising the image's stamp horizon,
    /// for callers that stamp a whole row at once. Returns `true` if the cell
    /// was set (the row exists).
    fn set_image_cell_unstamped(
        &mut self,
        row_idx: usize,
        col_idx: usize,
        placement: ImagePlacement,
        tag: FormatTag,
    ) -> bool {
        if row_idx >= self.rows.len() {
            return false;
        }
        // Check if the old cell already had an image (avoid double-counting).
        let had_image = self.rows[row_idx]
            .cells()
            .get(col_idx)
            .is_some_and(crate::cell::Cell::has_image);
        self.rows[row_idx].set_image_cell(col_idx, placement, tag);
        if !had_image {
            self.image_cell_count += 1;
        }
        self.rows.invalidate(row_idx);
        true
    }

    /// Raise image `image_id`'s stamp horizon to the logical number of row
    /// `row_idx`. Every site that puts an image cell on a row
    /// must call this, so that front eviction can tell when the image's last
    /// row is gone without scanning cells.
    fn stamp_image_row(&mut self, image_id: u64, row_idx: usize) {
        let number = self.rows.number_of(row_idx);
        self.image_store.stamp_row(image_id, number);
    }

    /// Raise the stamp horizon of every image that has a cell on rows
    /// `[first, last]` to the row the cell now sits on.
    ///
    /// Called after an operation that moved image cells to a *higher* row
    /// within the window (`scroll_slice_down` and its column-confined form),
    /// where a cell can now lie above its image's recorded horizon. Scans
    /// bottom-up so the first sighting of an image is its greatest row. Does
    /// nothing unless an image cell exists, so the common case costs one
    /// comparison.
    pub(in crate::buffer) fn restamp_image_horizons(&mut self, first: usize, last: usize) {
        if self.image_cell_count == 0 || self.image_store.is_empty() {
            return;
        }
        let last = last.min(self.rows.len().saturating_sub(1));
        // Only an image whose horizon lies in [first - 1, last) can have a
        // cell moved above it: a cell now on row `first` came from row
        // `first - 1`, so its image's horizon is at least that, and a horizon
        // already at `last` cannot be exceeded. Usually no image qualifies and
        // the scan below is skipped.
        if !self.image_store.has_horizon_in(
            self.rows.number_of(first.saturating_sub(1)),
            self.rows.number_of(last),
        ) {
            return;
        }
        let mut seen: Vec<u64> = Vec::new();
        for row_idx in (first..=last).rev() {
            for cell in self.rows[row_idx].cells_for_image_scan() {
                if let Some(placement) = cell.image_placement()
                    && !seen.contains(&placement.image_id)
                {
                    seen.push(placement.image_id);
                    let number = self.rows.number_of(row_idx);
                    self.image_store.stamp_row(placement.image_id, number);
                }
            }
        }
    }

    /// Free the cell-owned (Sixel/iTerm2) images among `candidates` that no
    /// cell references any more.
    ///
    /// `candidates` are the images a partial clear (the pre-clear in
    /// [`Self::place_image`]) just took cells from. Unlike
    /// [`Self::clear_image_placements_by_id`] that clear is not buffer-wide, so
    /// an image may or may not still have cells elsewhere. When the buffer
    /// holds no image cell at all (the in-place animation case: one image is
    /// replaced by the next) the answer is immediate; otherwise the cells are
    /// scanned, stopping as soon as every candidate has been found alive.
    /// Kitty images are never candidates for removal: their data outlives
    /// their cells.
    pub(in crate::buffer) fn release_unreferenced_cell_owned_images(
        &mut self,
        mut candidates: Vec<u64>,
    ) {
        candidates.retain(|&id| {
            self.image_store.contains(id) && !self.image_store.is_protocol_retained(id)
        });
        if candidates.is_empty() {
            return;
        }
        if self.image_cell_count > 0 {
            for row in &self.rows {
                for cell in row.cells_for_image_scan() {
                    if let Some(placement) = cell.image_placement() {
                        candidates.retain(|&id| id != placement.image_id);
                        if candidates.is_empty() {
                            return;
                        }
                    }
                }
            }
        }
        // The image data is gone, so its placements have nothing to show.
        self.drop_placements_of_images(&candidates);
        for id in candidates {
            let _ = self.image_store.remove(id);
        }
    }

    /// Clear every image cell in columns `[start_col, end_col)` of the rows
    /// in `row_range` (clamped to the rows that exist), ahead of stamping the
    /// new image `new_image_id` there, and free the cell-owned images this
    /// left without any cell.
    fn clear_image_cells_under(
        &mut self,
        row_range: Range<usize>,
        start_col: usize,
        end_col: usize,
        new_image_id: u64,
    ) {
        // Ids of the images this pre-clear took cells from: some may now have
        // no cell left at all (see `release_unreferenced_cell_owned_images`).
        let mut touched: Vec<u64> = Vec::new();
        for row_idx in row_range.start..row_range.end.min(self.rows.len()) {
            let row = &mut self.rows[row_idx];
            let mut changed = false;
            for col in start_col..end_col.min(row.max_width()) {
                if let Some(cell) = row.cells_mut().get_mut(col)
                    && let Some(old_id) = cell.image_placement().map(|p| p.image_id)
                {
                    cell.clear_image();
                    self.image_cell_count -= 1;
                    changed = true;
                    if old_id != new_image_id && !touched.contains(&old_id) {
                        touched.push(old_id);
                    }
                }
            }
            if changed {
                row.dirty = true;
                self.rows.invalidate(row_idx);
            }
        }
        self.release_unreferenced_cell_owned_images(touched);
    }

    /// Recompute every image's stamp horizon from the cells themselves, and
    /// free the images nothing references any more.
    ///
    /// For after an operation that renumbers every row (reflow), where the old
    /// horizons name rows that no longer exist. O(rows) when image cells
    /// exist; only called from such whole-buffer rewrites, which are already
    /// O(cells).
    pub(in crate::buffer) fn rebuild_image_horizons(&mut self) {
        if self.image_store.is_empty() {
            return;
        }
        self.image_store
            .retain_referenced(self.rows.iter().map(Row::cells_for_image_scan));

        let mut stamps: Vec<(u64, RowNumber)> = Vec::new();
        if self.image_cell_count > 0 {
            for (row_idx, row) in self.rows.iter().enumerate() {
                let number = self.rows.number_of(row_idx);
                let mut previous: Option<u64> = None;
                for cell in row.cells_for_image_scan() {
                    if let Some(placement) = cell.image_placement()
                        && previous != Some(placement.image_id)
                    {
                        previous = Some(placement.image_id);
                        stamps.push((placement.image_id, number));
                    }
                }
            }
        }
        self.image_store.rebuild_horizons(stamps);
    }

    /// Access the image store (read-only).
    #[must_use]
    pub const fn image_store(&self) -> &ImageStore {
        &self.image_store
    }

    /// Access the image store (mutable).
    pub const fn image_store_mut(&mut self) -> &mut ImageStore {
        &mut self.image_store
    }

    /// Clear all image placements from every cell in the buffer.
    pub fn clear_all_image_placements(&mut self) {
        let mut cleared = 0usize;
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            // An evicted (or compact) row provably holds
            // no image cells, so skip it — reading its cells would trip
            // `cells_mut`'s eviction debug_assert (and needlessly decompact a
            // compact row) for no possible clearing work.
            if row.is_compact() || row.is_evicted() {
                continue;
            }
            let mut changed = false;
            for cell in row.cells_mut() {
                if cell.has_image() {
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                *entry = None;
            }
        }
        self.image_cell_count -= cleared;
        let _ = self.placements.remove_where(|_| true);
    }

    /// Clear all image placements for a specific image ID from every cell.
    pub fn clear_image_placements_by_id(&mut self, image_id: u64) {
        self.drop_placements_of_images(&[image_id]);
        let mut cleared = 0usize;
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            // Skip evicted/compact rows — they hold no images.
            if row.is_compact() || row.is_evicted() {
                continue;
            }
            let mut changed = false;
            for cell in row.cells_mut() {
                if cell
                    .image_placement()
                    .is_some_and(|p| p.image_id == image_id)
                {
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                *entry = None;
            }
        }
        self.image_cell_count -= cleared;
        // Every cell of this id was just cleared buffer-wide, so a cell-owned
        // (Sixel/iTerm2) image has nothing left that could keep it alive: free
        // it now rather than let it sit until its rows are evicted. A Kitty
        // image's data stays addressable without any cell and is kept.
        let _ = self.image_store.remove_cell_owned(image_id);
    }

    /// Clear image placements matching BOTH a specific image ID and a
    /// specific (non-zero) Kitty placement ID (`p=`) from every cell.
    ///
    /// Unlike [`Self::clear_image_placements_by_id`] (which clears every
    /// placement of an image regardless of `p=`), this narrows to the ONE
    /// named placement — used to implement the kitty spec's REPLACE
    /// semantics (a second `a=p` put with the same non-zero `p=` replaces
    /// only that placement, leaving any other coexisting placements of the
    /// same image untouched) and `d=i,p=<n>` deletion
    /// narrowing.
    pub fn clear_image_placements_by_placement(&mut self, image_id: u64, placement_id: u32) {
        let key = StorePlacementKey {
            image_id,
            placement_id,
        };
        // An unnamed key (id 0) names no one placement, so it removes none.
        if key.is_named() && !self.placements.is_empty() {
            self.remove_placements_where(|p| p.key == key);
        }
        let mut cleared = 0usize;
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            // Skip evicted/compact rows — they hold no images.
            if row.is_compact() || row.is_evicted() {
                continue;
            }
            let mut changed = false;
            for cell in row.cells_mut() {
                if cell
                    .image_placement()
                    .is_some_and(|p| p.image_id == image_id && p.placement_id == Some(placement_id))
                {
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                *entry = None;
            }
        }
        self.image_cell_count -= cleared;
    }

    /// Clear image placements at the current cursor row and all rows after.
    ///
    /// Used by Kitty `d=c` (at cursor) and `d=C` (at cursor and after) delete
    /// targets. Clears every image cell from the cursor row to the end of
    /// the buffer.
    pub fn clear_image_placements_at_cursor_and_after(&mut self) {
        let start_row = self.cursor.pos.y;
        let mut cleared = 0usize;
        let mut instances: Vec<u64> = Vec::new();
        for i in start_row..self.rows.len() {
            let row = &mut self.rows[i];
            let mut changed = false;
            for cell in row.cells_mut() {
                if let Some(placement) = cell.image_placement() {
                    instances.push(placement.placement_instance);
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                self.rows.invalidate(i);
            }
        }
        self.image_cell_count -= cleared;
        self.drop_placements_of_instances(instances);
    }

    /// Returns `true` if any cell in the buffer has an image placement.
    ///
    /// O(1) — backed by the `image_cell_count` counter.
    #[must_use]
    pub const fn has_any_image_cell(&self) -> bool {
        self.image_cell_count > 0
    }

    /// Clear all image placements whose Kitty image number matches `number`.
    pub fn clear_image_placements_by_number(&mut self, number: u32) {
        if !self.placements.is_empty() {
            self.remove_placements_where(|p| p.image_number == Some(number));
        }
        let mut cleared = 0usize;
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            // Skip evicted/compact rows — they hold no images.
            if row.is_compact() || row.is_evicted() {
                continue;
            }
            let mut changed = false;
            for cell in row.cells_mut() {
                if cell
                    .image_placement()
                    .is_some_and(|p| p.image_number == Some(number))
                {
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                *entry = None;
            }
        }
        self.image_cell_count -= cleared;
    }

    /// Clear the placement that has an image cell at `(row, col)`, if any
    /// (Kitty `d=p`/`d=P`, and `d=c`/`d=C` at the cursor cell).
    ///
    /// Only the placement under the cell goes: every cell of that placement,
    /// wherever it lies, but not another placement of the same image. A cell
    /// outside the stored rows or columns matches nothing.
    pub fn clear_image_placements_at_cell(&mut self, row: usize, col: usize) {
        let key = self
            .rows
            .get(row)
            .and_then(|r| r.cells_for_image_scan().get(col))
            .and_then(|c| c.image_placement())
            .map(PlacementKey::of);
        self.clear_placements(key.into_iter().collect());
    }

    /// Clear image placements at a specific cell and all cells after it.
    pub fn clear_image_placements_at_cell_and_after(&mut self, row: usize, col: usize) {
        let mut ids_to_clear: Vec<u64> = Vec::new();
        for r in row..self.rows.len() {
            let start = if r == row { col } else { 0 };
            let cells = self.rows[r].cells();
            for cell in cells.iter().skip(start) {
                if let Some(placement) = cell.image_placement() {
                    let id = placement.image_id;
                    if !ids_to_clear.contains(&id) {
                        ids_to_clear.push(id);
                    }
                }
            }
        }
        for id in ids_to_clear {
            self.clear_image_placements_by_id(id);
        }
    }

    /// Clear every placement that has an image cell in column `col`, on any
    /// row (Kitty `d=x`/`d=X`). Each such placement is cleared whole; other
    /// placements of the same image are not touched.
    pub fn clear_image_placements_in_column(&mut self, col: usize) {
        let mut keys: Vec<PlacementKey> = Vec::new();
        for row in &self.rows {
            if let Some(placement) = row
                .cells_for_image_scan()
                .get(col)
                .and_then(|c| c.image_placement())
            {
                let key = PlacementKey::of(placement);
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        self.clear_placements(keys);
    }

    /// Clear every placement that has an image cell on the buffer row `row`
    /// (Kitty `d=y`/`d=Y`). Each such placement is cleared whole; other
    /// placements of the same image are not touched.
    pub fn clear_image_placements_in_row(&mut self, row: usize) {
        let Some(row) = self.rows.get(row) else {
            return;
        };
        let mut keys: Vec<PlacementKey> = Vec::new();
        for placement in row
            .cells_for_image_scan()
            .iter()
            .filter_map(crate::cell::Cell::image_placement)
        {
            let key = PlacementKey::of(placement);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
        self.clear_placements(keys);
    }

    /// Clear every cell of the placements in `keys`, buffer-wide, and free the
    /// cell-owned images that are left without a cell.
    fn clear_placements(&mut self, keys: Vec<PlacementKey>) {
        if keys.is_empty() {
            return;
        }
        self.drop_placements_of_instances(keys.iter().map(|key| key.instance).collect());
        let mut cleared = 0usize;
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            // Skip evicted/compact rows — they hold no images.
            if row.is_compact() || row.is_evicted() {
                continue;
            }
            let mut changed = false;
            for cell in row.cells_mut() {
                if cell
                    .image_placement()
                    .is_some_and(|p| keys.contains(&PlacementKey::of(p)))
                {
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                *entry = None;
            }
        }
        self.image_cell_count -= cleared;
        let mut ids: Vec<u64> = Vec::new();
        for key in keys {
            if !ids.contains(&key.image_id) {
                ids.push(key.image_id);
            }
        }
        self.release_unreferenced_cell_owned_images(ids);
    }

    /// Clear image placements from every cell in the VISIBLE window only
    /// (Kitty `d=a`/`d=A` — "all placements visible on screen").
    ///
    /// Scrollback rows above the visible window are left untouched, unlike
    /// [`Self::clear_all_image_placements`] which clears the entire buffer.
    /// Returns the distinct image ids that had a cleared placement, so the
    /// caller can decide (per the `d=a`/`d=A` case) whether to also free
    /// the underlying store data for images no longer referenced anywhere.
    ///
    /// `scroll_offset` is always `0` from the PTY thread (see
    /// `Self::visible_window_start`).
    pub fn clear_image_placements_visible(&mut self, scroll_offset: usize) -> Vec<u64> {
        let start = self.visible_window_start(scroll_offset);
        let mut ids: Vec<u64> = Vec::new();
        let mut instances: Vec<u64> = Vec::new();
        let mut cleared = 0usize;
        for i in start..self.rows.len() {
            let row = &mut self.rows[i];
            let mut changed = false;
            for cell in row.cells_mut() {
                if let Some(placement) = cell.image_placement() {
                    let id = placement.image_id;
                    instances.push(placement.placement_instance);
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                self.rows.invalidate(i);
            }
        }
        self.image_cell_count -= cleared;
        self.drop_placements_of_instances(instances);
        // Sixel/iTerm2 images own no data beyond their cells: free those left
        // without one. Kitty data outlives its cells, so the caller decides.
        self.release_unreferenced_cell_owned_images(ids.clone());
        ids
    }

    /// Clear image placements at a specific cell position, but only when
    /// the cell's placement z-index matches `z` (Kitty `d=q`/`d=Q` — cell +
    /// z-index intersection).
    ///
    /// Clears only the specific on-screen placement instance the matched
    /// cell belongs to — not every placement sharing the same `image_id`.
    /// With coexisting placements of one image, `d=q`/`d=Q` must not delete
    /// unrelated placements at other cells or z-indexes. Cell-owned
    /// (Sixel/iTerm2) images left without a cell are freed, as for every
    /// other targeted clear. Returns the cleared image's id, if any cell
    /// matched, so the caller can free the underlying store data when
    /// requested (`d=Q`).
    pub fn clear_image_placements_at_cell_with_z(
        &mut self,
        row: usize,
        col: usize,
        z: i32,
    ) -> Option<u64> {
        let placement = self
            .rows
            .get(row)?
            .cells_for_image_scan()
            .get(col)?
            .image_placement()
            .filter(|p| p.z_index == z)?;
        let key = PlacementKey::of(placement);
        self.clear_placements(vec![key]);
        Some(key.image_id)
    }

    /// Clear all image placements with the given z-index.
    pub fn clear_image_placements_by_z_index(&mut self, z: i32) {
        if !self.placements.is_empty() {
            self.remove_placements_where(|p| p.z_index == z);
        }
        let mut cleared = 0usize;
        let (rows, cache, _) = self.rows.split_mut();
        for (row, entry) in rows.iter_mut().zip(cache.iter_mut()) {
            // Skip evicted/compact rows — they hold no images.
            if row.is_compact() || row.is_evicted() {
                continue;
            }
            let mut changed = false;
            for cell in row.cells_mut() {
                if cell.image_placement().is_some_and(|p| p.z_index == z) {
                    cell.clear_image();
                    cleared += 1;
                    changed = true;
                }
            }
            if changed {
                row.dirty = true;
                *entry = None;
            }
        }
        self.image_cell_count -= cleared;
    }

    /// Check whether a text insertion at `[col .. col + text_len)` on `row_idx`
    /// would overwrite any image cells.  If so, clear **all** cells of each
    /// affected image across the entire buffer.
    ///
    /// Only the cells in `[col .. col + text_len)` are inspected — images
    /// outside this range on the same row are not affected.
    ///
    /// Images are treated as atomic: overwriting even a single cell of an
    /// image invalidates the whole image.  This matches the behaviour of
    /// other terminal emulators (`iTerm2`, `WezTerm`, Kitty).
    pub(in crate::buffer) fn clear_images_overwritten_by_text(
        &mut self,
        row_idx: usize,
        col: usize,
        text_len: usize,
    ) {
        self.collect_and_clear_image_ids_in_rows(
            row_idx,
            row_idx + 1,
            Some(col),
            Some(col + text_len),
        );
    }

    /// Place an inline image at the current cursor position.
    ///
    /// The image is stored in the central `ImageStore` and cells in the
    /// rectangular region `[cursor_y .. cursor_y + size.rows) ×
    /// [cursor_x .. cursor_x + size.cols)` are filled with
    /// `ImagePlacement` references, `size` being `request.size`.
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
    /// cells it overwrites, whole; a kitty image removes nothing (the
    /// placements stay in the store, and the cells it overwrites are replaced).
    ///
    /// When at least one cell was stamped, the placement is also recorded in
    /// [`Self::placements`]: a named key that is already present is replaced,
    /// an unnamed one adds a placement, and the recorded instance is always
    /// the one stamped on the cells. A named placement that is already on
    /// screen keeps its instance (the request's `placement_instance` is used
    /// only for a new placement), and the result reports the one used.
    /// Replacing a named placement does not clear its old cells: a caller that
    /// re-puts one clears them first with
    /// [`Self::clear_named_placement_cells`].
    ///
    /// Returns a [`PlaceImageResult`] describing the (possibly adjusted)
    /// scroll offset and the TRUE stamped origin row/column of the image —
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
    /// made before it is stamped or recorded, so the placement is recorded at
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
        let request = self.with_stable_instance(image.id, request);
        let PlaceImageRequest {
            protocol,
            image_number,
            placement_id,
            z_index,
            source_crop,
            placement_instance,
            subcell_offset,
            mode,
            size,
        } = request;
        if mode == ImagePlacementMode::FixedOrigin {
            return self.place_image_fixed_origin(image, scroll_offset, request);
        }

        let image_id = image.id;
        let display_cols = usize::value_from(size.cols).unwrap_or(usize::MAX);
        let display_rows = usize::value_from(size.rows).unwrap_or(usize::MAX);
        let start_col = self.cursor.pos.x;

        // Clamp display_cols to not exceed terminal width.
        let effective_cols = display_cols.min(self.width.saturating_sub(start_col));

        // A sixel or iTerm2 image owns the cells it covers: overwriting one of
        // them deletes that whole image. Done before the new image is stored,
        // so a deleted image's data is never confused with the new one's.
        if protocol != ImageProtocol::Kitty {
            let first_row = self.cursor.pos.y;
            self.delete_cell_owned_images_under(
                first_row..first_row.saturating_add(display_rows),
                start_col..start_col + effective_cols,
            );
        }

        // Store the image centrally. Kitty image data must survive
        // scroll-out (addressable by id/number until explicit free or quota
        // eviction); Sixel/iTerm2 data is cell-owned and GC'd on scroll-out.
        if protocol == ImageProtocol::Kitty {
            self.image_store.insert_protocol_retained(image);
        } else {
            self.image_store.insert(image);
        }

        let room = self.make_room_for_inline_image(cursor, display_rows);
        let mut current_offset = scroll_offset;

        // The origin is recorded as a stable row number, so the scrollback
        // drains below need no compensation: the origin index is re-derived
        // from the number after each one.
        let origin_row = self.rows.number_of(room.origin_idx);
        let any_stamped = self.grow_and_stamp_inline(
            room,
            &CellStamp {
                image_id,
                protocol,
                image_number,
                placement_id,
                z_index,
                source_crop,
                placement_instance,
                subcell_offset,
            },
            start_col,
            (effective_cols, display_rows),
        );

        // An image none of whose cells fit (e.g. the cursor sat past the last
        // column) is referenced by nothing and has no horizon, so eviction
        // would never release it. Sixel/iTerm2 images are cell-owned: drop it
        // now. A Kitty image's data stays addressable by id regardless.
        if !any_stamped && protocol != ImageProtocol::Kitty {
            let _ = self.image_store.remove(image_id);
        }

        // Record the placement before any eviction below, so a drain that
        // takes the image's rows takes the placement with them.
        if any_stamped {
            self.record_put(&request, image_id, (origin_row, start_col), size);
        }

        // Nothing grew past the screen and the cursor never moved: there is
        // nothing to trim or park.
        if cursor == PlacementCursor::Unmoved {
            self.debug_assert_invariants();
            return PlaceImageResult {
                scroll_offset: current_offset,
                origin_row,
                origin_col: start_col,
                placement_instance,
            };
        }

        // Enforce scrollback limit — this may drain rows from the top.
        let base_row = if self.kind == BufferType::Primary {
            current_offset = self.enforce_scrollback_limit(current_offset);
            // An origin drained off the top clamps to the oldest row.
            origin_row.rows_after(self.rows.base()).unwrap_or(0)
        } else {
            self.trim_alternate_to_height(origin_row)
        };

        current_offset = self.park_cursor_below_image(
            origin_row,
            base_row,
            display_rows,
            room.cursor_cap,
            current_offset,
        );
        match cursor {
            PlacementCursor::AfterRectangle => {
                let x_end = start_col.saturating_add(display_cols);
                self.cursor.pos.x = if x_end >= self.width { 0 } else { x_end };
            }
            PlacementCursor::BelowImage | PlacementCursor::Unmoved => {}
            PlacementCursor::RestoreAfterPlacing => {
                self.restore_cursor_to_cell(origin_row, start_col);
            }
        }

        self.debug_assert_invariants();
        PlaceImageResult {
            scroll_offset: current_offset,
            origin_row,
            origin_col: start_col,
            placement_instance,
        }
    }

    /// Grow the buffer to hold an inline image's rows as `room` allows, then
    /// stamp its cells. Returns whether any cell was stamped.
    ///
    /// Rows are appended by pushing and trimmed from the top afterwards by
    /// `enforce_scrollback_limit`: `scroll_up()` keeps `rows.len()` constant
    /// and would never make room.
    fn grow_and_stamp_inline(
        &mut self,
        room: InlineRoom,
        stamp: &CellStamp,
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
        self.stamp_image_cells(stamp, room.origin_idx, start_col, (cols, rows))
    }

    /// Make the room an inline image of `rows` rows needs, and say where it
    /// starts. Only [`PlacementCursor::AfterRectangle`] makes room ahead of
    /// time (see [`Self::place_image_with_cursor`]); [`PlacementCursor::Unmoved`]
    /// makes none and the other rules start the image on the cursor's row and
    /// let the buffer grow below it.
    fn make_room_for_inline_image(&mut self, cursor: PlacementCursor, rows: usize) -> InlineRoom {
        let from_cursor = InlineRoom {
            origin_idx: self.cursor.pos.y,
            growth: RowGrowth::ScrollScreen,
            cursor_cap: None,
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
        // above the bottom margin, and no higher than the region's top row.
        let window_start = self.visible_window_start(0);
        InlineRoom {
            origin_idx: window_start + bottom.saturating_sub(rows).max(top),
            growth: RowGrowth::WithinScreen,
            cursor_cap: Some(self.rows.number_of(window_start + bottom)),
        }
    }

    /// Delete every sixel and iTerm2 placement that has a cell inside
    /// `cols` on the retained rows `rows`, whole: its store entry, all of its
    /// cells, and its image data once no cell references it.
    ///
    /// Kitty cells in the rectangle are left alone: a kitty placement is
    /// removed only by an explicit delete.
    fn delete_cell_owned_images_under(&mut self, rows: Range<usize>, cols: Range<usize>) {
        let mut keys: Vec<PlacementKey> = Vec::new();
        for row_idx in rows.start..rows.end.min(self.rows.len()) {
            let cells = self.rows[row_idx].cells_for_image_scan();
            for cell in cells.iter().take(cols.end).skip(cols.start) {
                if let Some(placement) = cell.image_placement()
                    && placement.protocol != ImageProtocol::Kitty
                {
                    let key = PlacementKey::of(placement);
                    if !keys.contains(&key) {
                        keys.push(key);
                    }
                }
            }
        }
        self.clear_placements(keys);
    }

    /// Move the cursor to the row below an inline image whose top row is
    /// `base_row` and `display_rows` tall, appending a blank row first when
    /// none exists there. Returns the scroll offset after any scrollback trim
    /// the appended row caused. The column is the caller's to set.
    ///
    /// `cursor_cap` is a row the cursor must not pass: the bottom margin the
    /// scroll region made room against. With it the cursor never lands below
    /// that row, and no row is appended.
    fn park_cursor_below_image(
        &mut self,
        origin_row: RowNumber,
        mut base_row: usize,
        display_rows: usize,
        cursor_cap: Option<RowNumber>,
        mut current_offset: usize,
    ) -> usize {
        let cap_idx = cursor_cap.map(|cap| cap.rows_after(self.rows.base()).unwrap_or(0));
        let below = |base_row: usize| {
            let row = base_row.saturating_add(display_rows);
            cap_idx.map_or(row, |cap| row.min(cap))
        };
        let mut final_row = below(base_row);
        if final_row >= self.rows.len() {
            // No row exists below the image yet (the common case: the image
            // was placed at the buffer's tail). Append one so subsequent
            // output lands below the image instead of overwriting it.
            self.push_row(RowOrigin::HardBreak, RowJoin::NewLogicalLine);

            if self.kind == BufferType::Primary {
                current_offset = self.enforce_scrollback_limit(current_offset);
                base_row = origin_row.rows_after(self.rows.base()).unwrap_or(0);
            } else {
                base_row = self.trim_alternate_to_height(origin_row);
            }

            final_row = below(base_row);
        }
        if final_row < self.rows.len() {
            self.cursor.pos.y = final_row;
        } else {
            self.cursor.pos.y = self.rows.len().saturating_sub(1);
        }
        self.cursor.pos.x = 0;
        current_offset
    }

    /// [`ImagePlacementMode::FixedOrigin`] half of [`Self::place_image`].
    ///
    /// Anchors the image at row 0, column 0 of the visible screen and stamps
    /// only the cells that fit on it. No row is pushed, nothing scrolls, and
    /// the cursor is untouched, so only the image's own rows are dirtied. The
    /// returned `scroll_offset` is the caller's, unchanged.
    fn place_image_fixed_origin(
        &mut self,
        image: InlineImage,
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
        let image_id = image.id;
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

        if protocol == ImageProtocol::Kitty {
            self.image_store.insert_protocol_retained(image);
        } else {
            self.image_store.insert(image);
        }

        // Only the rows the image covers: an image lower on the screen is not
        // under it and must survive.
        self.clear_image_cells_under(
            first_row..first_row + display_rows,
            0,
            display_cols,
            image_id,
        );

        if display_cols > 0 && display_rows > 0 {
            self.place_image_at(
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
            // `place_image_at` recorded the clipped rectangle it stamped; the
            // placement's size is the requested one, clipped only when drawn.
            let _ = self
                .placements
                .update(PlacementInstance::from_raw(placement_instance), |p| {
                    p.size = size;
                });
        } else if protocol != ImageProtocol::Kitty {
            let _ = self.image_store.remove(image_id);
        }

        self.debug_assert_invariants();
        PlaceImageResult {
            scroll_offset,
            origin_row: self.rows.number_of(first_row),
            origin_col: 0,
            placement_instance,
        }
    }

    /// Restore the alternate screen's exactly-`height`-rows invariant after
    /// image placement grew the store, and return the image origin's row index.
    ///
    /// `place_image` makes room for the image and for the cursor row below it
    /// by pushing rows. The primary screen keeps those rows as scrollback
    /// (`enforce_scrollback_limit` trims only past the limit); the alternate
    /// screen has no scrollback, so the excess front rows are evicted through
    /// [`Buffer::evict_front_rows`], the same path `scroll_up` uses. The
    /// content therefore scrolls up by exactly the number of rows pushed, as a
    /// line feed at the bottom would, and image-cell, horizon and mark
    /// bookkeeping stay consistent.
    ///
    /// The returned index is re-derived from the stable `origin_row` number,
    /// as the primary branch does. An origin that scrolled off the top (an
    /// image taller than the screen) clamps to row 0.
    fn trim_alternate_to_height(&mut self, origin_row: RowNumber) -> usize {
        let excess = self.rows.len().saturating_sub(self.height);
        if excess > 0 {
            let _ = self.evict_front_rows(excess);
        }
        origin_row.rows_after(self.rows.base()).unwrap_or(0)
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

    /// Stamp an image's cell grid at an explicit screen origin `(origin_row,
    /// origin_col)` WITHOUT moving the cursor or scrolling the buffer.
    ///
    /// Cells outside the current buffer bounds are silently skipped (the
    /// visible part is stamped). The image must already be in the image store
    /// — this method only writes the per-cell `ImagePlacement` references,
    /// mirroring the inner stamping loop of [`Self::place_image`] but
    /// positioned explicitly. A placement positioned from another one goes
    /// through [`Self::place_relative_image`] instead.
    ///
    /// `size` is the placement's footprint (`size.cols` x `size.rows` cells
    /// are stamped, those that fit) and is recorded as the placement's size.
    ///
    /// When at least one cell was stamped, the placement is also recorded in
    /// [`Self::placements`], anchored at the origin row's number. A named
    /// placement that is already on screen keeps its instance
    /// (`placement_instance` is used only for a new placement).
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
    ) {
        let placement_instance = self.instance_for_put(image_id, placement_id, placement_instance);
        let any_stamped = self.stamp_image_cells(
            &CellStamp {
                image_id,
                protocol,
                image_number,
                placement_id,
                z_index,
                source_crop,
                placement_instance,
                subcell_offset,
            },
            origin_row,
            origin_col,
            (
                usize::value_from(size.cols).unwrap_or(usize::MAX),
                usize::value_from(size.rows).unwrap_or(usize::MAX),
            ),
        );

        // Mirror the cells: no stamped cell, no placement. An image that is
        // not in the store has nothing to show, so it is not recorded.
        if !self.image_store.contains(image_id) {
            return;
        }
        if any_stamped {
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
            });
        }
    }

    /// Stamp the cells of one placement: `size` is its `(columns, rows)`, and
    /// `(origin_row, origin_col)` the retained row index and column of its
    /// top-left cell. Cells below the buffer or past the right edge are
    /// skipped. Returns whether any cell was stamped.
    fn stamp_image_cells(
        &mut self,
        stamp: &CellStamp,
        origin_row: usize,
        origin_col: usize,
        (display_cols, display_rows): (usize, usize),
    ) -> bool {
        let mut any_stamped = false;
        for img_row in 0..display_rows {
            let target_row = origin_row + img_row;
            if target_row >= self.rows.len() {
                break; // below the buffer — skip (visible part only)
            }
            let mut stamped = false;
            for img_col in 0..display_cols {
                let col = origin_col + img_col;
                if col >= self.width {
                    break;
                }
                let placement = ImagePlacement {
                    image_id: stamp.image_id,
                    col_in_image: img_col,
                    row_in_image: img_row,
                    protocol: stamp.protocol,
                    image_number: stamp.image_number,
                    placement_id: stamp.placement_id,
                    z_index: stamp.z_index,
                    source_crop: stamp.source_crop,
                    placement_instance: stamp.placement_instance,
                    subcell_offset: stamp.subcell_offset,
                };
                let tag = self.current_tag.clone();
                if self.set_image_cell_unstamped(target_row, col, placement, tag) {
                    stamped = true;
                }
            }
            if stamped {
                self.stamp_image_row(stamp.image_id, target_row);
                any_stamped = true;
            }
        }
        any_stamped
    }

    /// Place an image positioned from another placement, without moving the
    /// cursor or scrolling the buffer, and return the instance it is stored
    /// under.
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
    /// it keep following it; its old cells are cleared first, so no stale
    /// cells remain.
    ///
    /// The cell side stays in step with the store until the renderer reads
    /// placements instead of cells: a child of a real parent is stamped once,
    /// at the position it resolves to now, when that row is still retained
    /// (the visible part is stamped, as for [`Self::place_image_at`]). A child
    /// of a virtual placement stamps nothing: it is positioned from the
    /// placeholder cells of the snapshot window when it is resolved.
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
    ) -> Result<PlacementInstance, PlacementError> {
        let outcome = self.placements.insert(Placement {
            clip: RowClip::default(),
            ..placement
        })?;
        let instance = outcome.instance;
        self.clear_cells_of_cascaded(&outcome.evicted);
        // The cells of an earlier put of this named placement carry its
        // instance, which the store kept.
        let _ = self.clear_cells_matching(|stamped| stamped.placement_instance == instance.get());

        // A placement relative to a virtual placement has no origin without
        // the snapshot window's placeholder cells, so it resolves to nothing
        // here and stamps nothing.
        if let Some(resolved) = self.placements.resolve(instance, |_| None)
            && let Some(origin_row) = self.row_index_of(resolved.origin_row)
        {
            let origin_col = usize::value_from(resolved.origin_col.max(0)).unwrap_or(usize::MAX);
            self.stamp_image_cells(
                &CellStamp {
                    image_id: placement.key.image_id,
                    protocol: placement.protocol,
                    image_number: placement.image_number,
                    placement_id: placement
                        .key
                        .is_named()
                        .then_some(placement.key.placement_id),
                    z_index: placement.z_index,
                    source_crop: placement.source_crop,
                    placement_instance: instance.get(),
                    subcell_offset: placement.subcell_offset,
                },
                origin_row,
                origin_col,
                (
                    usize::value_from(placement.size.cols).unwrap_or(0),
                    usize::value_from(placement.size.rows).unwrap_or(0),
                ),
            );
        }
        self.debug_assert_invariants();
        Ok(instance)
    }
}
