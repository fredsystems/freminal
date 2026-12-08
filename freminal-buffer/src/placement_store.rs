// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! The placements of one screen: where each image is displayed, independent
//! of the text cells underneath it.
//!
//! A *placement* is one display of an image: a position (an absolute row and
//! column, or an offset from another placement), a size, a layer and an
//! optional source crop. A *virtual placement* only records the size an image
//! should have when Unicode placeholder cells name it; it is displayed through
//! those cells, not by itself.
//!
//! [`PlacementStore`] owns the placements of one screen and stamps a
//! [`PlacementsGeneration`] on every mutation, so a consumer that derives
//! something from the placements (a snapshot list, a per-row damage basis) can
//! keep what it built until the generation moves. That stamp is only
//! trustworthy if no mutation can bypass it, so the store hands out **no**
//! `DerefMut` and no `&mut` access to its maps: reads are the explicit
//! accessors and every mutation is one of the explicit methods, each of which
//! advances the generation. Adding a mutator that forgets to do so is the one
//! way to break the cache, which is why the surface is deliberately small.
//!
//! # Bounds
//!
//! A terminal program can create placements without limit (a put with no
//! placement id creates a new placement every time), so the store is bounded
//! by [`MAX_PLACEMENTS_PER_SCREEN`] and [`MAX_VIRTUAL_PLACEMENTS_PER_SCREEN`].
//! Over a cap the oldest placement is evicted rather than the new one being
//! refused: refusing would break a long-running viewer that keeps re-putting an
//! image without a placement id, and evicting the oldest is the same quota
//! model the image data store already uses.
//!
//! # Relative placements
//!
//! A relative placement is positioned by an offset from a parent placement and
//! lives only as long as it (kitty graphics protocol, "Relative placements").
//! The store therefore removes a placement's relative children, transitively,
//! whenever it removes the placement, and refuses an anchor that would make a
//! placement its own ancestor.
//!
//! The parent can be a virtual placement. Such a child names the virtual
//! placement by its instance and goes with it however it leaves the store:
//! a delete, a replacement of the image, or eviction over the cap. A virtual
//! placement created afterwards under the same key has a new instance, so it
//! never takes the children of the one it follows.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use freminal_common::buffer_states::row_number::RowNumber;

use crate::image_store::{
    ImageProtocol, ImageSizeMode, SourceCrop, SubCellOffset, next_placement_instance_id,
};

/// The most placements one screen's store holds. Inserting past it evicts the
/// oldest placement (and its relative children). See the module docs for why
/// the store evicts rather than refuses.
pub const MAX_PLACEMENTS_PER_SCREEN: usize = 4096;

/// The most virtual placements one screen's store holds. Inserting past it
/// evicts the oldest virtual placement. See the module docs.
pub const MAX_VIRTUAL_PLACEMENTS_PER_SCREEN: usize = 4096;

/// The most rows or columns one placement covers. A count asked for above it,
/// by a client or by an image's pixel size, is cut to it.
///
/// The cap is the largest image the protocols accept (10 000 pixels a side,
/// the kitty and sixel limits), so an image placed at its own size never
/// reaches it: a row is at least one pixel tall. It exists for a `c` or `r`
/// given by the sender and for counts derived from one, which would otherwise
/// be as large as a `u32` and make every put that has to scroll past the image
/// run for that many rows. See `Buffer::place_image_with_cursor` for what a put
/// does with the rows.
pub const MAX_PLACEMENT_EXTENT: u32 = 10_000;

/// The shortest chain of relative placements an implementation must support.
///
/// The spec (kitty graphics protocol, "Relative placements") sets this
/// minimum. The store uses it to bound every walk up an anchor chain: a walk
/// gives up after `MAX_RELATIVE_PLACEMENT_DEPTH + 1` parent hops.
pub const MAX_RELATIVE_PLACEMENT_DEPTH: usize = 8;

/// The `z` below which an image is drawn under cell backgrounds.
///
/// It is `INT32_MIN / 2` (kitty graphics protocol, "Controlling displayed
/// image layout"). Values strictly below it are
/// [`ImageLayer::BelowBackground`]; other negative values are only under text.
pub const BELOW_BACKGROUND_Z_THRESHOLD: i32 = i32::MIN / 2;

/// Source of [`PlacementsGeneration`] values.
///
/// Process-global, not per-store, so two different stores -- a fresh screen
/// replacing an old one, say -- can never produce the same generation for
/// different contents. A cache keyed on a per-store counter would be fooled by
/// a replacement store that happened to reach the same count.
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(0);

/// Identifies one state of a [`PlacementStore`]'s contents.
///
/// Equal generations from the same store (or a clone of it) mean identical
/// contents. Generations are otherwise opaque: they are not ordered and say
/// nothing about how much changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacementsGeneration(u64);

impl PlacementsGeneration {
    /// A generation no other call has returned.
    fn next() -> Self {
        Self(NEXT_GENERATION.fetch_add(1, Ordering::Relaxed))
    }
}

impl Default for PlacementsGeneration {
    /// A fresh generation. A caller building a [`Placement`] to insert uses
    /// this for the `revision` field; the store overwrites it on insertion.
    fn default() -> Self {
        Self::next()
    }
}

/// One distinct on-screen placement. Minted once per placement and never
/// reused within a process.
///
/// Instances are ordered by creation: a lower instance is older. Unnamed
/// placements (placement id 0) are told apart only by their instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlacementInstance(u64);

impl PlacementInstance {
    /// Mint a fresh instance, newer than every earlier one.
    #[must_use]
    pub fn new() -> Self {
        Self(next_placement_instance_id())
    }

    /// Adopt an instance id that was minted elsewhere in the crate.
    ///
    /// The cells of a placement are stamped with the raw id the caller minted
    /// for the put ([`next_placement_instance_id`]); the store must hold the
    /// same id so that a cell and its placement can be matched. `raw` must
    /// have come from that counter (or from [`PlacementInstance::get`]), or
    /// it may collide with a live instance.
    #[must_use]
    pub(crate) const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    /// The raw instance number, for logs and for renderer bucketing.
    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }
}

impl Default for PlacementInstance {
    /// A fresh instance, as [`PlacementInstance::new`].
    fn default() -> Self {
        Self::new()
    }
}

/// The name a client gives a placement: an image id and a placement id.
///
/// A `placement_id` of 0 means *unnamed*: such a placement can never be
/// addressed by key, and two of them for one image coexist.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlacementKey {
    /// The image this is a placement of.
    pub image_id: u64,
    /// The client's placement id; 0 means unnamed.
    pub placement_id: u32,
}

impl PlacementKey {
    /// Whether the client named this placement (a non-zero placement id).
    #[must_use]
    pub const fn is_named(self) -> bool {
        self.placement_id != 0
    }
}

/// Where a placement's top-left cell is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementAnchor {
    /// At a fixed cell. The row is a stable [`RowNumber`], so the placement
    /// scrolls with the text.
    Absolute {
        /// The row of the top-left cell.
        origin_row: RowNumber,
        /// The column of the top-left cell.
        origin_col: u32,
    },
    /// Offset from another placement's top-left cell, and removed with it.
    RelativeToPlacement {
        /// The placement this one is positioned from.
        parent: PlacementInstance,
        /// Columns right of the parent's origin (negative is left).
        h: i32,
        /// Rows below the parent's origin (negative is above).
        v: i32,
    },
    /// Offset from the first cell of the Unicode placeholders that show a
    /// virtual placement, and removed with it. The virtual placement is named by
    /// its instance, not by its key, so a virtual placement created later under
    /// the same key is a different parent; the origin is found when the
    /// placement is resolved, not when it is stored.
    RelativeToVirtual {
        /// The virtual placement the placeholders show.
        parent: PlacementInstance,
        /// Columns right of the placeholder cell (negative is left).
        h: i32,
        /// Rows below the placeholder cell (negative is above).
        v: i32,
    },
}

/// The size of a placement, in cells, and how the image fills it.
///
/// The size belongs to the placement, not to the image: two placements of one
/// image carry their own. `cols` x `rows` is the footprint the placement
/// covers (the cells it stamps, the cursor movement it causes, what deletes
/// and damage see); `mode` says how the image's pixels fill it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlacementSize {
    /// Width in cells.
    pub cols: u32,
    /// Height in cells.
    pub rows: u32,
    /// How the image fills the footprint: at its pixel size, stretched over
    /// it, or at its aspect ratio from one given axis.
    pub mode: ImageSizeMode,
}

/// Which pass an image is drawn in, relative to cell backgrounds and text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageLayer {
    /// Under cell backgrounds (`z` below [`BELOW_BACKGROUND_Z_THRESHOLD`]).
    BelowBackground,
    /// Over backgrounds, under text (other negative `z`).
    BelowText,
    /// Over text (`z` of 0 or more).
    AboveText,
}

impl ImageLayer {
    /// The layer an image with this `z` is drawn in (kitty graphics protocol,
    /// "Controlling displayed image layout").
    #[must_use]
    pub const fn from_z(z: i32) -> Self {
        if z < BELOW_BACKGROUND_Z_THRESHOLD {
            Self::BelowBackground
        } else if z < 0 {
            Self::BelowText
        } else {
            Self::AboveText
        }
    }
}

/// Rows of a placement's rectangle cut from its top and bottom.
///
/// A scroll that moves a placement partly out of the page area clips it
/// permanently: the rows that left stay cut even if later scrolls would bring
/// the rectangle back. The rows still shown are
/// `origin_row + top ..= origin_row + rows - 1 - bottom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RowClip {
    /// Rows cut from the top of the rectangle.
    pub top: u32,
    /// Rows cut from the bottom of the rectangle.
    pub bottom: u32,
}

impl RowClip {
    /// Whether the clip leaves none of a placement `rows` rows tall.
    #[must_use]
    pub const fn covers_all_of(self, rows: u32) -> bool {
        self.top.saturating_add(self.bottom) >= rows
    }
}

/// One displayed image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    /// The client's name for this placement; unnamed when its placement id is 0.
    pub key: PlacementKey,
    /// This placement's identity. The store keeps the existing instance when a
    /// named placement is replaced.
    pub instance: PlacementInstance,
    /// The protocol that placed the image.
    pub protocol: ImageProtocol,
    /// The image number the client placed it by, if it used one.
    pub image_number: Option<u32>,
    /// Where the top-left cell is.
    pub anchor: PlacementAnchor,
    /// How large the placement is.
    pub size: PlacementSize,
    /// The placement's `z`; see [`Placement::layer`].
    pub z_index: i32,
    /// The part of the image to display, or `None` for all of it.
    pub source_crop: Option<SourceCrop>,
    /// The pixel offset within the top-left cell, if any.
    pub subcell_offset: Option<SubCellOffset>,
    /// The rows of the rectangle a scroll has cut away; none when unclipped.
    pub clip: RowClip,
    /// The store generation at which this placement was last inserted or
    /// updated. The store sets it; a caller's value is overwritten.
    pub revision: PlacementsGeneration,
}

impl Placement {
    /// The layer this placement is drawn in, from its own `z`.
    #[must_use]
    pub const fn layer(&self) -> ImageLayer {
        ImageLayer::from_z(self.z_index)
    }
}

/// The size an image has when Unicode placeholder cells name it. It is
/// displayed through those cells, never by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VirtualPlacement {
    /// The client's name for this virtual placement.
    pub key: PlacementKey,
    /// This virtual placement's identity. The store keeps the existing
    /// instance when a named one is replaced.
    pub instance: PlacementInstance,
    /// The rectangle, in cells, the placeholders tile.
    pub size: PlacementSize,
    /// The `z` of the images the placeholders display.
    pub z_index: i32,
}

/// A placement with its anchors followed: an absolute origin, ready for the
/// snapshot and for per-row damage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedPlacement {
    /// The placement this was resolved from.
    pub instance: PlacementInstance,
    /// The image displayed.
    pub image_id: u64,
    /// The pass it is drawn in.
    pub layer: ImageLayer,
    /// The placement's `z`, the sort key within a layer.
    pub z_index: i32,
    /// The row of the top-left cell.
    pub origin_row: RowNumber,
    /// The column of the top-left cell. Signed: a relative placement can sit
    /// left of column 0, where it is clipped when drawn.
    pub origin_col: i64,
    /// How large the placement is.
    pub size: PlacementSize,
    /// The part of the image to display, or `None` for all of it.
    pub source_crop: Option<SourceCrop>,
    /// The pixel offset within the top-left cell, if any.
    pub subcell_offset: Option<SubCellOffset>,
    /// The rows of the rectangle a scroll has cut away.
    pub clip: RowClip,
    /// The store generation at which the placement was last changed.
    pub revision: PlacementsGeneration,
}

/// A maximal run of Unicode placeholder cells on one row that show one
/// virtual placement's image side by side.
///
/// The cells of a run are consecutive columns of one row whose resolved tiles
/// share the image, the virtual placement and the tile row, with consecutive
/// tile columns: cell `k` of the run (`0 <= k < len`) shows tile
/// `(tile_row, tile_col + k)`. The run carries tiles, not pixel rectangles,
/// because fitting the image into the virtual placement needs the pixel size
/// of a cell, which only the consumer that draws knows; `virtual_size` is the
/// virtual placement's rectangle in cells, so the consumer can do the fit.
/// Placeholder images are always drawn under the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaceholderRun {
    /// The image the cells show.
    pub image_id: u64,
    /// The virtual placement the cells name.
    pub virtual_instance: PlacementInstance,
    /// The row of the run's cells.
    pub origin_row: RowNumber,
    /// The column of the run's first cell.
    pub origin_col: u32,
    /// How many cells the run has.
    pub len: u32,
    /// The image tile row every cell of the run shows.
    pub tile_row: u32,
    /// The image tile column of the run's first cell.
    pub tile_col: u32,
    /// The virtual placement's columns and rows, in cells.
    pub virtual_size: (u32, u32),
}

/// Why the store refused a placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementError {
    /// A relative anchor names a parent placement or virtual placement the
    /// store does not hold.
    MissingParent,
    /// A relative anchor would make the placement its own ancestor.
    WouldCycle,
}

impl fmt::Display for PlacementError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingParent => f.write_str("relative placement names a missing parent"),
            Self::WouldCycle => f.write_str("relative placement would be its own ancestor"),
        }
    }
}

impl std::error::Error for PlacementError {}

/// A placement a relative placement can be positioned from: a placement on
/// screen, or a virtual placement whose Unicode placeholder cells are on
/// screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementRef {
    /// A placement the store holds.
    Real(PlacementInstance),
    /// A virtual placement the store holds.
    Virtual(PlacementInstance),
}

/// Which placements a removal selects, by geometry or by identity.
///
/// Geometric selectors judge a placement where it is drawn: the rows it still
/// shows after its [`RowClip`] and the columns of its footprint, with relative
/// placements judged at their resolved position. Cells and rows are screen
/// coordinates of the unscrolled window, 0-based (`col` 0, `row` 0 is the
/// top-left cell). They never select a virtual placement, which has no
/// position of its own. The identity selectors name placements by image and
/// placement id; they alone can select virtual placements (see
/// [`VirtualPolicy`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlacementSelector {
    /// Every placement that is not wholly in the scrollback: its last row is
    /// at or below the first row of the window.
    VisibleOrBelow,
    /// Every placement whose rectangle contains the cell.
    AtCell {
        /// The cell's column.
        col: usize,
        /// The cell's screen row.
        row: usize,
    },
    /// Every placement whose rectangle contains the cell and whose `z` is `z`.
    AtCellWithZ {
        /// The cell's column.
        col: usize,
        /// The cell's screen row.
        row: usize,
        /// The `z` the placement must have.
        z: i32,
    },
    /// Every placement whose footprint includes the column, on any row.
    InColumn(usize),
    /// Every placement that shows a row of the screen row, on any column.
    InRow(usize),
    /// Every placement with this `z`, wherever it is.
    WithZ(i32),
    /// The placement with this key. An unnamed key selects nothing.
    Key(PlacementKey),
    /// Every placement of this image.
    Image(u64),
    /// Every placement of every image whose id is in `first..=last`.
    ImagesInRange {
        /// The lowest image id selected.
        first: u64,
        /// The highest image id selected.
        last: u64,
    },
}

/// Whether a removal by identity also removes virtual placements.
///
/// Only the identity selectors ([`PlacementSelector::Key`],
/// [`PlacementSelector::Image`], [`PlacementSelector::ImagesInRange`]) can
/// reach a virtual placement; a geometric selector never does, whatever the
/// policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VirtualPolicy {
    /// Leave virtual placements alone.
    Keep,
    /// Remove the virtual placements the selector names too.
    AlsoRemove,
}

/// Why a placement left the store during a removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovalCause {
    /// The selector chose it.
    Selected,
    /// The placement it is relative to was removed, so it went with it.
    Cascaded,
}

/// A placement a removal took out of the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemovedPlacement {
    /// The placement as it was stored.
    pub placement: Placement,
    /// Why it was removed.
    pub cause: RemovalCause,
}

/// Everything a removal by [`PlacementSelector`] took out of the store: the
/// real placements (selected ones and the relatives that went with them) and
/// the virtual placements.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovedPlacements {
    /// The real placements removed, selected ones and cascaded ones.
    pub real: Vec<RemovedPlacement>,
    /// The virtual placements removed.
    pub virtuals: Vec<VirtualPlacement>,
}

impl RemovedPlacements {
    /// Whether nothing was removed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.real.is_empty() && self.virtuals.is_empty()
    }

    /// The distinct ids of the images that lost a placement, real or virtual,
    /// in the order they first appear.
    #[must_use]
    pub fn image_ids(&self) -> Vec<u64> {
        let mut seen: HashSet<u64> = HashSet::new();
        self.real
            .iter()
            .map(|removed| removed.placement.key.image_id)
            .chain(self.virtuals.iter().map(|v| v.key.image_id))
            .filter(|id| seen.insert(*id))
            .collect()
    }

    /// The ids of the images that lost a placement only because the placement
    /// it is relative to was removed.
    #[must_use]
    pub fn cascaded_image_ids(&self) -> HashSet<u64> {
        self.real
            .iter()
            .filter(|removed| removed.cause == RemovalCause::Cascaded)
            .map(|removed| removed.placement.key.image_id)
            .collect()
    }
}

/// What [`PlacementStore::insert`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertOutcome {
    /// The instance the placement is stored under: the incoming one, or the
    /// existing one when a named placement was replaced.
    pub instance: PlacementInstance,
    /// The placement that was replaced in place, if any.
    pub replaced: Option<Placement>,
    /// The placements removed in their own right to stay within
    /// [`MAX_PLACEMENTS_PER_SCREEN`]: the oldest ones. Never contains the
    /// inserted placement.
    pub evicted: Vec<Placement>,
    /// The placements removed only because the placement they were relative to
    /// was evicted, with their own relative children. A placement that was
    /// itself the oldest is in `evicted`, never here, whatever it is relative
    /// to. Never contains the inserted placement.
    pub cascaded: Vec<Placement>,
}

impl InsertOutcome {
    /// How many placements this insert evicted.
    #[must_use]
    pub const fn evictions(&self) -> PlacementEvictions {
        PlacementEvictions {
            evicted: self.evicted.len(),
            evicted_virtual: 0,
            cascaded: self.cascaded.len(),
        }
    }
}

/// What [`PlacementStore::insert_virtual`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VirtualInsertOutcome {
    /// The instance the virtual placement is stored under.
    pub instance: PlacementInstance,
    /// The virtual placement that was replaced in place, if any.
    pub replaced: Option<VirtualPlacement>,
    /// Virtual placements removed to stay within
    /// [`MAX_VIRTUAL_PLACEMENTS_PER_SCREEN`]. Never contains the inserted one.
    pub evicted: Vec<VirtualPlacement>,
    /// The placements removed because the virtual placement they were
    /// relative to was evicted, with their own relative children.
    pub cascaded: Vec<Placement>,
}

impl VirtualInsertOutcome {
    /// How many placements this insert evicted.
    #[must_use]
    pub const fn evictions(&self) -> PlacementEvictions {
        PlacementEvictions {
            evicted: 0,
            evicted_virtual: self.evicted.len(),
            cascaded: self.cascaded.len(),
        }
    }
}

/// How many placements a placement the store took in pushed out to stay within
/// its caps: a structured description of the eviction, counts only, for the
/// caller to report. It names no image and no id.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlacementEvictions {
    /// Real placements evicted in their own right (the oldest).
    pub evicted: usize,
    /// Virtual placements evicted (the oldest).
    pub evicted_virtual: usize,
    /// Placements removed only because the placement they were relative to
    /// was evicted.
    pub cascaded: usize,
}

impl PlacementEvictions {
    /// Whether nothing was evicted.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.evicted == 0 && self.evicted_virtual == 0 && self.cascaded == 0
    }
}

/// A placement the store took in: the instance it is stored under, and what it
/// pushed out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredPlacement {
    /// The instance the placement is stored under.
    pub instance: PlacementInstance,
    /// What storing it evicted.
    pub evictions: PlacementEvictions,
}

/// What [`PlacementStore::remove_virtual_where`] took out of the store.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemovedVirtuals {
    /// The virtual placements removed.
    pub virtuals: Vec<VirtualPlacement>,
    /// The placements removed because the virtual placement they were relative
    /// to went, with their own relative children.
    pub cascaded: Vec<Placement>,
}

/// The placements and virtual placements of one screen, with a generation
/// stamped on every mutation. See the module docs.
#[derive(Debug, Clone)]
pub struct PlacementStore {
    /// Every placement, in creation order.
    placements: BTreeMap<PlacementInstance, Placement>,
    /// Named placements only: the instance each key currently names.
    by_key: HashMap<PlacementKey, PlacementInstance>,
    /// Every virtual placement, in creation order.
    virtuals: BTreeMap<PlacementInstance, VirtualPlacement>,
    /// Named virtual placements only.
    virtual_by_key: HashMap<PlacementKey, PlacementInstance>,
    /// The instances of each image's virtual placements, oldest first. An image
    /// with none has no entry. Kept in step with `virtuals` by every path that
    /// adds, replaces or removes one, so a per-image lookup is a map access
    /// rather than a scan of every virtual placement.
    virtuals_by_image: HashMap<u64, BTreeSet<PlacementInstance>>,
    /// How many of `placements` have a protocol that owns the cells it covers
    /// (every protocol but kitty): see [`PlacementStore::cell_owned_len`].
    /// Kept in step by every path that adds, replaces, changes or removes a
    /// placement.
    cell_owned: usize,
    /// The generation of the current contents.
    generation: PlacementsGeneration,
}

impl Default for PlacementStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PlacementStore {
    /// An empty store with a fresh generation.
    #[must_use]
    pub fn new() -> Self {
        Self {
            placements: BTreeMap::new(),
            by_key: HashMap::new(),
            virtuals: BTreeMap::new(),
            virtual_by_key: HashMap::new(),
            virtuals_by_image: HashMap::new(),
            cell_owned: 0,
            generation: PlacementsGeneration::next(),
        }
    }

    /// The generation of the current contents.
    #[must_use]
    pub const fn generation(&self) -> PlacementsGeneration {
        self.generation
    }

    /// Advance the generation and return the new value.
    fn touch(&mut self) -> PlacementsGeneration {
        self.generation = PlacementsGeneration::next();
        self.generation
    }

    /// The number of placements.
    #[must_use]
    pub fn len(&self) -> usize {
        self.placements.len()
    }

    /// Whether there are no placements. Virtual placements are not counted.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.placements.is_empty()
    }

    /// The number of placements whose protocol owns the cells it covers (sixel
    /// and iTerm2; every protocol but kitty). O(1).
    ///
    /// Text writes, erases and line and character edits delete exactly these
    /// placements when they touch a cell one covers, so they check this
    /// first and skip the scan when it is 0, which is the case on a screen
    /// with no such image whatever the number of kitty placements.
    #[must_use]
    pub const fn cell_owned_len(&self) -> usize {
        self.cell_owned
    }

    /// The number of virtual placements.
    #[must_use]
    pub fn virtual_len(&self) -> usize {
        self.virtuals.len()
    }

    /// The placement with this instance.
    #[must_use]
    pub fn get(&self, instance: PlacementInstance) -> Option<&Placement> {
        self.placements.get(&instance)
    }

    /// The instance a named key currently names. Always `None` for an unnamed
    /// key: unnamed placements cannot be addressed by key.
    #[must_use]
    pub fn instance_for_key(&self, key: PlacementKey) -> Option<PlacementInstance> {
        if key.is_named() {
            self.by_key.get(&key).copied()
        } else {
            None
        }
    }

    /// Every placement, oldest first.
    pub fn iter(&self) -> impl Iterator<Item = &Placement> {
        self.placements.values()
    }

    /// Every virtual placement, oldest first.
    pub fn virtuals(&self) -> impl Iterator<Item = &VirtualPlacement> {
        self.virtuals.values()
    }

    /// The virtual placement stored under `instance`.
    #[must_use]
    pub fn virtual_by_instance(&self, instance: PlacementInstance) -> Option<&VirtualPlacement> {
        self.virtuals.get(&instance)
    }

    /// Check that `anchor` is a legal anchor for the placement stored (or about
    /// to be stored) as `target`.
    fn validate_anchor(
        &self,
        anchor: &PlacementAnchor,
        target: PlacementInstance,
    ) -> Result<(), PlacementError> {
        match anchor {
            PlacementAnchor::Absolute { .. } => Ok(()),
            PlacementAnchor::RelativeToVirtual { parent, .. } => {
                if self.virtuals.contains_key(parent) {
                    Ok(())
                } else {
                    Err(PlacementError::MissingParent)
                }
            }
            PlacementAnchor::RelativeToPlacement { parent, .. } => {
                if !self.placements.contains_key(parent) {
                    Err(PlacementError::MissingParent)
                } else if self.chain_reaches(*parent, target) {
                    Err(PlacementError::WouldCycle)
                } else {
                    Ok(())
                }
            }
        }
    }

    /// Whether following `RelativeToPlacement` parents from `from` reaches
    /// `target` (`from` itself counts). Bounded by
    /// [`MAX_RELATIVE_PLACEMENT_DEPTH`] `+ 1` hops; a longer chain is treated
    /// as not reaching it, as anchors the caller built within the depth limit
    /// are the only ones that can form a cycle.
    fn chain_reaches(&self, from: PlacementInstance, target: PlacementInstance) -> bool {
        let mut current = from;
        for _ in 0..=MAX_RELATIVE_PLACEMENT_DEPTH + 1 {
            if current == target {
                return true;
            }
            match self.placements.get(&current).map(|p| p.anchor) {
                Some(PlacementAnchor::RelativeToPlacement { parent, .. }) => current = parent,
                _ => return false,
            }
        }
        false
    }

    /// The placements `instance` is (transitively) relative to, nearest first.
    fn ancestors_of(&self, instance: PlacementInstance) -> Vec<PlacementInstance> {
        let mut ancestors = Vec::new();
        let mut current = instance;
        for _ in 0..=MAX_RELATIVE_PLACEMENT_DEPTH + 1 {
            match self.placements.get(&current).map(|p| p.anchor) {
                Some(PlacementAnchor::RelativeToPlacement { parent, .. }) => {
                    ancestors.push(parent);
                    current = parent;
                }
                _ => break,
            }
        }
        ancestors
    }

    /// Remove each root and, transitively, every placement relative to a
    /// removed one. Returns everything removed, roots first and then
    /// descendants breadth-first. Does not touch the generation: callers do,
    /// once per operation.
    ///
    /// With no roots there is nothing to remove, so it returns at once without
    /// looking at the placements. Otherwise one pass over every placement
    /// builds a parent-to-children index (it holds an entry only for each
    /// placement that is relative to another placement), and the removals
    /// then look their children up in it. The cost is therefore
    /// O(placements + removed) per call, not per removal.
    fn cascade_remove(&mut self, roots: Vec<PlacementInstance>) -> Vec<Placement> {
        if roots.is_empty() {
            return Vec::new();
        }
        let mut children: HashMap<PlacementInstance, Vec<PlacementInstance>> = HashMap::new();
        for placement in self.placements.values() {
            if let PlacementAnchor::RelativeToPlacement { parent, .. } = placement.anchor {
                children.entry(parent).or_default().push(placement.instance);
            }
        }

        let mut removed = Vec::new();
        let mut queue = roots;
        let mut next = 0;
        while let Some(&instance) = queue.get(next) {
            next += 1;
            let Some(placement) = self.placements.remove(&instance) else {
                continue;
            };
            if placement.protocol.is_deleted_by_overwrite() {
                self.cell_owned -= 1;
            }
            if placement.key.is_named() && self.by_key.get(&placement.key) == Some(&instance) {
                self.by_key.remove(&placement.key);
            }
            if let Some(kids) = children.remove(&instance) {
                queue.extend(kids);
            }
            removed.push(placement);
        }
        removed
    }

    /// Store a placement.
    ///
    /// A named key that is already present replaces that placement in place:
    /// the existing instance is kept (the incoming `instance` is overwritten)
    /// and the old placement is returned in `replaced`. An unnamed key always
    /// adds a placement. The placement's `revision` is set to the new
    /// generation.
    ///
    /// A relative anchor must name a placement or virtual placement the store
    /// holds and must not make the placement its own ancestor.
    ///
    /// If the store then holds more than [`MAX_PLACEMENTS_PER_SCREEN`]
    /// placements, the oldest are evicted, with their relative children, until
    /// it does not. The outcome reports the oldest as `evicted` and their
    /// children as `cascaded`. The inserted placement and its ancestors are never chosen
    /// (evicting an ancestor would remove the placement just inserted).
    ///
    /// # Errors
    ///
    /// [`PlacementError::MissingParent`] or [`PlacementError::WouldCycle`] for
    /// an invalid relative anchor. The store is unchanged, and its generation
    /// does not advance.
    pub fn insert(&mut self, mut placement: Placement) -> Result<InsertOutcome, PlacementError> {
        let target = self
            .instance_for_key(placement.key)
            .unwrap_or(placement.instance);
        self.validate_anchor(&placement.anchor, target)?;

        placement.instance = target;
        placement.revision = self.touch();
        let key = placement.key;
        let owns = placement.protocol.is_deleted_by_overwrite();
        let replaced = self.placements.insert(target, placement);
        if owns {
            self.cell_owned += 1;
        }
        if let Some(old) = &replaced
            && old.protocol.is_deleted_by_overwrite()
        {
            self.cell_owned -= 1;
        }
        if let Some(old) = &replaced
            && old.key.is_named()
            && self.by_key.get(&old.key) == Some(&target)
        {
            self.by_key.remove(&old.key);
        }
        if key.is_named() {
            self.by_key.insert(key, target);
        }

        let protected = self.ancestors_of(target);
        let mut evicted = Vec::new();
        let mut cascaded = Vec::new();
        while self.placements.len() > MAX_PLACEMENTS_PER_SCREEN {
            let Some(victim) = self
                .placements
                .keys()
                .copied()
                .find(|i| *i != target && !protected.contains(i))
            else {
                break;
            };
            // The victim comes out first, its relative descendants after it.
            let mut removed = self.cascade_remove(vec![victim]).into_iter();
            evicted.extend(removed.next());
            cascaded.extend(removed);
        }

        Ok(InsertOutcome {
            instance: target,
            replaced,
            evicted,
            cascaded,
        })
    }

    /// Remove a placement and, transitively, every placement relative to it
    /// (a relative placement's lifetime is tied to its parent's). Returns
    /// everything removed, the placement itself first; empty, with the
    /// generation unchanged, if there is no such placement.
    pub fn remove(&mut self, instance: PlacementInstance) -> Vec<Placement> {
        let removed = self.cascade_remove(vec![instance]);
        if !removed.is_empty() {
            self.touch();
        }
        removed
    }

    /// Remove every placement `pred` matches, and every placement relative to
    /// a removed one. Returns everything removed, each marked
    /// [`RemovalCause::Selected`] when `pred` matched it and
    /// [`RemovalCause::Cascaded`] when it went only because the placement it is
    /// relative to did; empty, with the generation unchanged, if nothing
    /// matched.
    pub fn remove_where(
        &mut self,
        mut pred: impl FnMut(&Placement) -> bool,
    ) -> Vec<RemovedPlacement> {
        let roots: Vec<PlacementInstance> = self
            .placements
            .values()
            .filter(|p| pred(p))
            .map(|p| p.instance)
            .collect();
        let selected: HashSet<PlacementInstance> = roots.iter().copied().collect();
        let removed: Vec<RemovedPlacement> = self
            .cascade_remove(roots)
            .into_iter()
            .map(|placement| RemovedPlacement {
                cause: if selected.contains(&placement.instance) {
                    RemovalCause::Selected
                } else {
                    RemovalCause::Cascaded
                },
                placement,
            })
            .collect();
        if !removed.is_empty() {
            self.touch();
        }
        removed
    }

    /// Change a placement in place and set its `revision`. Returns the new
    /// revision, or `None` if there is no such placement.
    ///
    /// The closure must not change `instance` or `key`: they are restored
    /// after it runs (and a debug build asserts they were unchanged). It may
    /// change the anchor, but not into an invalid one: the anchor is checked as
    /// [`PlacementStore::insert`] checks it, and if it fails the placement is
    /// left exactly as it was, the generation does not advance, and `None` is
    /// returned.
    pub fn update(
        &mut self,
        instance: PlacementInstance,
        f: impl FnOnce(&mut Placement),
    ) -> Option<PlacementsGeneration> {
        let before = *self.placements.get(&instance)?;
        let mut working = before;
        f(&mut working);
        debug_assert_eq!(
            working.instance, before.instance,
            "a placement update must not change its instance"
        );
        debug_assert_eq!(
            working.key, before.key,
            "a placement update must not change its key"
        );
        working.instance = before.instance;
        working.key = before.key;

        self.validate_anchor(&working.anchor, instance).ok()?;
        let revision = self.touch();
        working.revision = revision;
        if before.protocol.is_deleted_by_overwrite() {
            self.cell_owned -= 1;
        }
        if working.protocol.is_deleted_by_overwrite() {
            self.cell_owned += 1;
        }
        self.placements.insert(instance, working);
        Some(revision)
    }

    /// Store a virtual placement.
    ///
    /// A named key that is already present replaces that virtual placement in
    /// place, keeping its instance. Past
    /// [`MAX_VIRTUAL_PLACEMENTS_PER_SCREEN`] the oldest are evicted, never the
    /// one just inserted.
    pub fn insert_virtual(&mut self, mut v: VirtualPlacement) -> VirtualInsertOutcome {
        let target = if v.key.is_named() {
            self.virtual_by_key.get(&v.key).copied()
        } else {
            None
        }
        .unwrap_or(v.instance);

        v.instance = target;
        self.touch();
        let key = v.key;
        let replaced = self.virtuals.insert(target, v);
        if let Some(old) = &replaced {
            self.unindex_virtual(old.key.image_id, target);
            if old.key.is_named() && self.virtual_by_key.get(&old.key) == Some(&target) {
                self.virtual_by_key.remove(&old.key);
            }
        }
        self.virtuals_by_image
            .entry(key.image_id)
            .or_default()
            .insert(target);
        if key.is_named() {
            self.virtual_by_key.insert(key, target);
        }

        let mut evicted = Vec::new();
        while self.virtuals.len() > MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
            let Some(victim) = self.virtuals.keys().copied().find(|i| *i != target) else {
                break;
            };
            if let Some(old) = self.take_virtual(victim) {
                evicted.push(old);
            }
        }
        let cascaded = self.cascade_from_virtuals(&evicted);

        VirtualInsertOutcome {
            instance: target,
            replaced,
            evicted,
            cascaded,
        }
    }

    /// Take the virtual placement `instance` out of the store and every index
    /// that names it. Does not touch the generation or the placements relative
    /// to it: callers pass what they took to [`Self::cascade_from_virtuals`].
    fn take_virtual(&mut self, instance: PlacementInstance) -> Option<VirtualPlacement> {
        let v = self.virtuals.remove(&instance)?;
        self.unindex_virtual(v.key.image_id, instance);
        if v.key.is_named() && self.virtual_by_key.get(&v.key) == Some(&instance) {
            self.virtual_by_key.remove(&v.key);
        }
        Some(v)
    }

    /// Remove the placements relative to any of the virtual placements `gone`
    /// (already taken out of the store) and, transitively, every placement
    /// relative to one of those. Returns everything removed, in the order
    /// [`Self::cascade_remove`] gives. Does not touch the generation.
    fn cascade_from_virtuals(&mut self, gone: &[VirtualPlacement]) -> Vec<Placement> {
        if gone.is_empty() {
            return Vec::new();
        }
        let gone: HashSet<PlacementInstance> = gone.iter().map(|v| v.instance).collect();
        let roots: Vec<PlacementInstance> = self
            .placements
            .values()
            .filter(|p| {
                matches!(
                    p.anchor,
                    PlacementAnchor::RelativeToVirtual { parent, .. } if gone.contains(&parent)
                )
            })
            .map(|p| p.instance)
            .collect();
        self.cascade_remove(roots)
    }

    /// Drop `instance` from `image_id`'s entry of the per-image index, and the
    /// entry itself once it is empty.
    fn unindex_virtual(&mut self, image_id: u64, instance: PlacementInstance) {
        if let Some(instances) = self.virtuals_by_image.get_mut(&image_id) {
            instances.remove(&instance);
            if instances.is_empty() {
                self.virtuals_by_image.remove(&image_id);
            }
        }
    }

    /// Remove every virtual placement `pred` matches, and every placement
    /// relative to a removed one (a relative placement's lifetime is tied to
    /// its parent's). Returns everything removed; empty, with the generation
    /// unchanged, if nothing matched.
    pub fn remove_virtual_where(
        &mut self,
        mut pred: impl FnMut(&VirtualPlacement) -> bool,
    ) -> RemovedVirtuals {
        let doomed: Vec<PlacementInstance> = self
            .virtuals
            .values()
            .filter(|v| pred(v))
            .map(|v| v.instance)
            .collect();
        let virtuals: Vec<VirtualPlacement> = doomed
            .into_iter()
            .filter_map(|instance| self.take_virtual(instance))
            .collect();
        let cascaded = self.cascade_from_virtuals(&virtuals);
        if !virtuals.is_empty() {
            self.touch();
        }
        RemovedVirtuals { virtuals, cascaded }
    }

    /// The virtual placement a Unicode placeholder of `image_id` with
    /// `placement_id` names.
    ///
    /// A non-zero `placement_id` matches only the virtual placement with
    /// exactly that key. A `placement_id` of 0 matches the most recently
    /// created virtual placement of the image, whether or not it is named.
    #[must_use]
    pub fn virtual_for(&self, image_id: u64, placement_id: u32) -> Option<&VirtualPlacement> {
        if placement_id == 0 {
            self.virtuals_by_image
                .get(&image_id)
                .and_then(BTreeSet::last)
                .and_then(|instance| self.virtuals.get(instance))
        } else {
            let key = PlacementKey {
                image_id,
                placement_id,
            };
            self.virtual_by_key
                .get(&key)
                .and_then(|instance| self.virtuals.get(instance))
        }
    }

    /// The oldest placement of `image_id`, real or virtual: the one with the
    /// lowest instance among both kinds. `None` if the image has neither.
    ///
    /// This is the placement a relative placement is positioned from when it
    /// names its parent by image alone: the spec leaves the choice open, and
    /// the oldest is deterministic.
    #[must_use]
    pub fn oldest_of_image(&self, image_id: u64) -> Option<PlacementRef> {
        let real = self
            .placements
            .values()
            .find(|p| p.key.image_id == image_id)
            .map(|p| p.instance);
        let virtual_ = self
            .virtuals_by_image
            .get(&image_id)
            .and_then(BTreeSet::first)
            .and_then(|instance| self.virtuals.get(instance))
            .map(|v| v.instance);
        match (real, virtual_) {
            (Some(real), Some(virtual_)) => Some(if virtual_ < real {
                PlacementRef::Virtual(virtual_)
            } else {
                PlacementRef::Real(real)
            }),
            (Some(real), None) => Some(PlacementRef::Real(real)),
            (None, Some(virtual_)) => Some(PlacementRef::Virtual(virtual_)),
            (None, None) => None,
        }
    }

    /// Whether storing a placement named `key` relative to the placement
    /// `parent` would make it its own ancestor: `key` names a stored placement
    /// that is `parent` or one of `parent`'s ancestors. This is the refusal
    /// [`PlacementStore::insert`] makes
    /// ([`PlacementError::WouldCycle`]), answered without storing anything. An
    /// unnamed key never cycles: its placement is new and nothing is relative
    /// to it yet.
    #[must_use]
    pub fn would_cycle(&self, key: PlacementKey, parent: PlacementInstance) -> bool {
        self.instance_for_key(key)
            .is_some_and(|target| self.chain_reaches(parent, target))
    }

    /// How many relative links lie above `instance`: each relative anchor is
    /// one link, whether it names a placement or a virtual placement, and a
    /// virtual placement ends the chain. An absolutely anchored placement is
    /// at 0. `None` if there is no such placement.
    ///
    /// The count stops at [`MAX_RELATIVE_PLACEMENT_DEPTH`] `+ 1`: a caller
    /// bounding the chain only needs to know that it is past the limit.
    #[must_use]
    pub fn relative_depth(&self, instance: PlacementInstance) -> Option<usize> {
        let mut current = self.placements.get(&instance)?;
        let mut links = 0;
        while links <= MAX_RELATIVE_PLACEMENT_DEPTH {
            match current.anchor {
                PlacementAnchor::Absolute { .. } => break,
                PlacementAnchor::RelativeToVirtual { .. } => {
                    links += 1;
                    break;
                }
                PlacementAnchor::RelativeToPlacement { parent, .. } => {
                    links += 1;
                    let Some(next) = self.placements.get(&parent) else {
                        break;
                    };
                    current = next;
                }
            }
        }
        Some(links)
    }

    /// How many relative links lie below `instance`: the length of the longest
    /// chain of placements that are relative to it, directly or through one
    /// another. A placement nothing is relative to, or one the store does not
    /// hold, is at 0.
    ///
    /// The count stops at [`MAX_RELATIVE_PLACEMENT_DEPTH`] `+ 1`: a stored
    /// chain is never longer than the limit, so a caller bounding the tree
    /// only needs to know that it is past it. One pass over the placements
    /// indexes the children, so the cost is O(placements) however many levels
    /// there are.
    #[must_use]
    pub fn relative_subtree_height(&self, instance: PlacementInstance) -> usize {
        let mut children: HashMap<PlacementInstance, Vec<PlacementInstance>> = HashMap::new();
        for placement in self.placements.values() {
            if let PlacementAnchor::RelativeToPlacement { parent, .. } = placement.anchor {
                children.entry(parent).or_default().push(placement.instance);
            }
        }

        let mut level = vec![instance];
        let mut height = 0;
        while height <= MAX_RELATIVE_PLACEMENT_DEPTH {
            let next: Vec<PlacementInstance> = level
                .iter()
                .filter_map(|parent| children.get(parent))
                .flatten()
                .copied()
                .collect();
            if next.is_empty() {
                break;
            }
            height += 1;
            level = next;
        }
        height
    }

    /// Remove every placement and virtual placement. The generation advances
    /// even if the store was already empty: clearing is an explicit event a
    /// consumer may want to see.
    pub fn clear(&mut self) {
        self.placements.clear();
        self.cell_owned = 0;
        self.by_key.clear();
        self.virtuals.clear();
        self.virtual_by_key.clear();
        self.virtuals_by_image.clear();
        self.touch();
    }

    /// Check the store's internal consistency: every relative anchor names a
    /// parent the store holds (a placement for `RelativeToPlacement`, a
    /// virtual placement for `RelativeToVirtual`), the name maps point at
    /// placements that carry the name, the per-image virtual index and the
    /// cell-owned count agree with a recount.
    ///
    /// A relative anchor whose parent is gone would be positioned from, or
    /// re-adopted by, an unrelated placement, so every removal path has to take
    /// the children with it; this is the check that catches one that does not.
    #[cfg(debug_assertions)]
    pub(crate) fn debug_assert_invariants(&self) {
        for placement in self.placements.values() {
            match placement.anchor {
                PlacementAnchor::Absolute { .. } => {}
                PlacementAnchor::RelativeToPlacement { parent, .. } => debug_assert!(
                    self.placements.contains_key(&parent),
                    "placement {:?} is relative to a placement that is gone",
                    placement.instance
                ),
                PlacementAnchor::RelativeToVirtual { parent, .. } => debug_assert!(
                    self.virtuals.contains_key(&parent),
                    "placement {:?} is relative to a virtual placement that is gone",
                    placement.instance
                ),
            }
        }
        for (key, instance) in &self.by_key {
            debug_assert_eq!(
                self.placements.get(instance).map(|p| p.key),
                Some(*key),
                "by_key names a placement that does not carry the key"
            );
        }
        for (key, instance) in &self.virtual_by_key {
            debug_assert_eq!(
                self.virtuals.get(instance).map(|v| v.key),
                Some(*key),
                "virtual_by_key names a virtual placement that does not carry the key"
            );
        }
        let mut indexed = 0;
        for (image_id, instances) in &self.virtuals_by_image {
            debug_assert!(
                !instances.is_empty(),
                "virtuals_by_image holds an empty entry"
            );
            for instance in instances {
                debug_assert_eq!(
                    self.virtuals.get(instance).map(|v| v.key.image_id),
                    Some(*image_id),
                    "virtuals_by_image names a virtual placement of another image"
                );
            }
            indexed += instances.len();
        }
        debug_assert_eq!(
            indexed,
            self.virtuals.len(),
            "virtuals_by_image disagrees with the virtual placements"
        );
        debug_assert_eq!(
            self.cell_owned,
            self.placements
                .values()
                .filter(|p| p.protocol.is_deleted_by_overwrite())
                .count(),
            "cell_owned disagrees with the placements"
        );
    }

    /// In release builds the consistency check is a no-op, so tests that call
    /// it still build.
    #[cfg(not(debug_assertions))]
    #[inline]
    pub(crate) const fn debug_assert_invariants(&self) {
        let _ = self;
    }

    /// The absolute origin of `placement`, following relative anchors for at
    /// most `hops_left` parent hops.
    fn origin_of<F>(
        &self,
        placement: &Placement,
        virtual_origin: &F,
        hops_left: usize,
    ) -> Option<(RowNumber, i64)>
    where
        F: Fn(PlacementInstance) -> Option<(RowNumber, i64)>,
    {
        let (base, h, v) = match placement.anchor {
            PlacementAnchor::Absolute {
                origin_row,
                origin_col,
            } => return Some((origin_row, i64::from(origin_col))),
            PlacementAnchor::RelativeToPlacement { parent, h, v } => {
                let remaining = hops_left.checked_sub(1)?;
                let parent = self.placements.get(&parent)?;
                (self.origin_of(parent, virtual_origin, remaining)?, h, v)
            }
            PlacementAnchor::RelativeToVirtual { parent, h, v } => (virtual_origin(parent)?, h, v),
        };
        let row = base.0.checked_offset(i64::from(v))?;
        let col = base.1.checked_add(i64::from(h))?;
        Some((row, col))
    }

    /// Follow `instance`'s anchors to an absolute origin.
    ///
    /// A relative placement is its parent's resolved origin plus its offset.
    /// `virtual_origin` supplies the origin of the placeholder cells that show
    /// a virtual placement, for `RelativeToVirtual` anchors. Returns `None` if the
    /// placement is missing, a parent is missing or unresolvable, the chain is
    /// longer than [`MAX_RELATIVE_PLACEMENT_DEPTH`] `+ 1` hops, or an offset
    /// would take a row below the first row of its namespace.
    #[must_use]
    pub fn resolve(
        &self,
        instance: PlacementInstance,
        virtual_origin: impl Fn(PlacementInstance) -> Option<(RowNumber, i64)>,
    ) -> Option<ResolvedPlacement> {
        self.resolve_with(instance, &virtual_origin)
    }

    fn resolve_with<F>(
        &self,
        instance: PlacementInstance,
        virtual_origin: &F,
    ) -> Option<ResolvedPlacement>
    where
        F: Fn(PlacementInstance) -> Option<(RowNumber, i64)>,
    {
        let placement = self.placements.get(&instance)?;
        let (origin_row, origin_col) =
            self.origin_of(placement, virtual_origin, MAX_RELATIVE_PLACEMENT_DEPTH + 1)?;
        Some(ResolvedPlacement {
            instance,
            image_id: placement.key.image_id,
            layer: placement.layer(),
            z_index: placement.z_index,
            origin_row,
            origin_col,
            size: placement.size,
            source_crop: placement.source_crop,
            subcell_offset: placement.subcell_offset,
            clip: placement.clip,
            revision: placement.revision,
        })
    }

    /// Resolve every placement, oldest first, skipping those that cannot be
    /// resolved (see [`PlacementStore::resolve`]).
    #[must_use]
    pub fn resolve_all(
        &self,
        virtual_origin: impl Fn(PlacementInstance) -> Option<(RowNumber, i64)>,
    ) -> Vec<ResolvedPlacement> {
        self.placements
            .keys()
            .filter_map(|instance| self.resolve_with(*instance, &virtual_origin))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn size() -> PlacementSize {
        PlacementSize {
            cols: 2,
            rows: 2,
            mode: ImageSizeMode::ExplicitCells,
        }
    }

    const fn abs(row: u64, col: u32) -> PlacementAnchor {
        PlacementAnchor::Absolute {
            origin_row: RowNumber::new(row),
            origin_col: col,
        }
    }

    fn rel(parent: PlacementInstance, h: i32, v: i32) -> PlacementAnchor {
        PlacementAnchor::RelativeToPlacement { parent, h, v }
    }

    fn put(image_id: u64, placement_id: u32, anchor: PlacementAnchor) -> Placement {
        Placement {
            key: PlacementKey {
                image_id,
                placement_id,
            },
            instance: PlacementInstance::new(),
            protocol: ImageProtocol::Kitty,
            image_number: None,
            anchor,
            size: size(),
            z_index: 0,
            source_crop: None,
            subcell_offset: None,
            clip: RowClip::default(),
            revision: PlacementsGeneration::default(),
        }
    }

    fn virt(image_id: u64, placement_id: u32) -> VirtualPlacement {
        VirtualPlacement {
            key: PlacementKey {
                image_id,
                placement_id,
            },
            instance: PlacementInstance::new(),
            size: size(),
            z_index: 0,
        }
    }

    fn no_virtuals(_: PlacementInstance) -> Option<(RowNumber, i64)> {
        None
    }

    /// A placement relative to the virtual placement `parent`.
    fn rel_virtual(parent: PlacementInstance, h: i32, v: i32) -> PlacementAnchor {
        PlacementAnchor::RelativeToVirtual { parent, h, v }
    }

    fn insert_ok(store: &mut PlacementStore, p: Placement) -> InsertOutcome {
        let outcome = store.insert(p).expect("insert should succeed");
        assert_count_matches(store);
        outcome
    }

    /// `cell_owned_len` equals a recount of the placements that own cells.
    #[track_caller]
    fn assert_count_matches(store: &PlacementStore) {
        let recount = store
            .iter()
            .filter(|p| p.protocol.is_deleted_by_overwrite())
            .count();
        assert_eq!(store.cell_owned_len(), recount, "cell_owned_len vs recount");
    }

    /// The per-image virtual index against a recount of every virtual
    /// placement: same images, same instances, and no empty entries.
    fn assert_virtual_index_matches(store: &PlacementStore) {
        let mut recount: HashMap<u64, BTreeSet<PlacementInstance>> = HashMap::new();
        for v in store.virtuals() {
            recount
                .entry(v.key.image_id)
                .or_default()
                .insert(v.instance);
        }
        assert_eq!(
            store.virtuals_by_image, recount,
            "virtuals_by_image vs recount"
        );
    }

    fn put_as(
        protocol: ImageProtocol,
        image_id: u64,
        placement_id: u32,
        anchor: PlacementAnchor,
    ) -> Placement {
        Placement {
            protocol,
            ..put(image_id, placement_id, anchor)
        }
    }

    // ----- ImageLayer ------------------------------------------------

    #[test]
    fn layer_from_z_boundaries() {
        assert_eq!(BELOW_BACKGROUND_Z_THRESHOLD, -1_073_741_824);
        assert_eq!(
            ImageLayer::from_z(i32::MIN),
            ImageLayer::BelowBackground,
            "the smallest z is below backgrounds"
        );
        assert_eq!(
            ImageLayer::from_z(-1_073_741_825),
            ImageLayer::BelowBackground
        );
        assert_eq!(
            ImageLayer::from_z(-1_073_741_824),
            ImageLayer::BelowText,
            "INT32_MIN/2 itself is not below backgrounds"
        );
        assert_eq!(ImageLayer::from_z(-1), ImageLayer::BelowText);
        assert_eq!(ImageLayer::from_z(0), ImageLayer::AboveText);
        assert_eq!(ImageLayer::from_z(i32::MAX), ImageLayer::AboveText);
    }

    #[test]
    fn placement_layer_uses_its_own_z() {
        let mut p = put(1, 0, abs(0, 0));
        p.z_index = -5;
        assert_eq!(p.layer(), ImageLayer::BelowText);
        p.z_index = 3;
        assert_eq!(p.layer(), ImageLayer::AboveText);
    }

    // ----- identities ------------------------------------------------

    #[test]
    fn instances_are_ordered_by_creation() {
        let a = PlacementInstance::new();
        let b = PlacementInstance::new();
        assert!(a < b);
        assert_ne!(a.get(), b.get());
        assert!(PlacementInstance::default() > b);
    }

    #[test]
    fn key_naming() {
        let unnamed = PlacementKey {
            image_id: 1,
            placement_id: 0,
        };
        let named = PlacementKey {
            image_id: 1,
            placement_id: 2,
        };
        assert!(!unnamed.is_named());
        assert!(named.is_named());
    }

    #[test]
    fn error_display_is_distinct() {
        let missing = PlacementError::MissingParent.to_string();
        let cycle = PlacementError::WouldCycle.to_string();
        assert_ne!(missing, String::new());
        assert_ne!(missing, cycle);
    }

    // ----- reads -----------------------------------------------------

    #[test]
    fn new_store_is_empty() {
        let store = PlacementStore::new();
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
        assert_eq!(store.virtual_len(), 0);
        assert_eq!(store.iter().count(), 0);
        assert_eq!(store.virtuals().count(), 0);
        assert!(PlacementStore::default().is_empty());
    }

    #[test]
    fn two_stores_never_share_a_generation() {
        assert_ne!(
            PlacementStore::new().generation(),
            PlacementStore::new().generation()
        );
    }

    #[test]
    fn insert_then_read_back() {
        let mut store = PlacementStore::new();
        let p = put(7, 3, abs(4, 5));
        let out = insert_ok(&mut store, p);
        assert_eq!(out.instance, p.instance);
        assert!(out.replaced.is_none());
        assert_eq!(out.evicted, Vec::new());
        assert_eq!(store.len(), 1);
        assert!(!store.is_empty());
        let got = store.get(p.instance).expect("stored");
        assert_eq!(got.key, p.key);
        assert_eq!(got.anchor, p.anchor);
        assert_eq!(store.instance_for_key(p.key), Some(p.instance));
    }

    #[test]
    fn insert_sets_revision_to_the_new_generation() {
        let mut store = PlacementStore::new();
        let p = put(1, 0, abs(0, 0));
        insert_ok(&mut store, p);
        let got = store.get(p.instance).expect("stored");
        assert_eq!(got.revision, store.generation());
    }

    #[test]
    fn unnamed_key_has_no_instance_lookup() {
        let mut store = PlacementStore::new();
        let p = put(1, 0, abs(0, 0));
        insert_ok(&mut store, p);
        assert_eq!(store.instance_for_key(p.key), None);
    }

    #[test]
    fn iter_is_creation_order() {
        let mut store = PlacementStore::new();
        let a = put(1, 0, abs(0, 0));
        let b = put(2, 0, abs(0, 0));
        let c = put(3, 0, abs(0, 0));
        // Inserted out of creation order: iteration still follows creation.
        insert_ok(&mut store, c);
        insert_ok(&mut store, a);
        insert_ok(&mut store, b);
        let order: Vec<PlacementInstance> = store.iter().map(|p| p.instance).collect();
        assert_eq!(order, vec![a.instance, b.instance, c.instance]);
    }

    #[test]
    fn two_unnamed_placements_of_one_image_coexist() {
        let mut store = PlacementStore::new();
        let a = put(1, 0, abs(0, 0));
        let b = put(1, 0, abs(5, 0));
        insert_ok(&mut store, a);
        let out = insert_ok(&mut store, b);
        assert!(out.replaced.is_none());
        assert_eq!(store.len(), 2);
        assert!(store.get(a.instance).is_some());
        assert!(store.get(b.instance).is_some());
    }

    // ----- named replacement -------------------------------------------

    #[test]
    fn named_replace_keeps_instance_and_returns_the_old_placement() {
        let mut store = PlacementStore::new();
        let first = put(1, 9, abs(0, 0));
        insert_ok(&mut store, first);
        let second = put(1, 9, abs(8, 8));
        assert_ne!(first.instance, second.instance);

        let out = insert_ok(&mut store, second);
        assert_eq!(out.instance, first.instance);
        let old = out.replaced.expect("replaced");
        assert_eq!(old.anchor, first.anchor);
        assert_eq!(store.len(), 1);
        let now = store.get(first.instance).expect("kept");
        assert_eq!(now.instance, first.instance);
        assert_eq!(now.anchor, second.anchor);
        assert!(store.get(second.instance).is_none());
        assert_eq!(store.instance_for_key(second.key), Some(first.instance));
    }

    #[test]
    fn replace_by_instance_with_a_new_key_retargets_the_name() {
        let mut store = PlacementStore::new();
        let named = put(1, 4, abs(0, 0));
        insert_ok(&mut store, named);
        let mut renamed = put(1, 5, abs(0, 0));
        renamed.instance = named.instance;
        let out = insert_ok(&mut store, renamed);
        assert_eq!(out.instance, named.instance);
        assert_eq!(store.len(), 1);
        assert_eq!(store.instance_for_key(named.key), None);
        assert_eq!(store.instance_for_key(renamed.key), Some(named.instance));
    }

    // ----- relative validation -----------------------------------------

    #[test]
    fn missing_parent_is_refused() {
        let mut store = PlacementStore::new();
        let orphan = put(1, 0, rel(PlacementInstance::new(), 0, 0));
        let before = store.generation();
        assert_eq!(store.insert(orphan), Err(PlacementError::MissingParent));
        assert!(store.is_empty());
        assert_eq!(store.generation(), before, "a refusal changes nothing");
    }

    #[test]
    fn a_fresh_placement_cannot_be_its_own_parent() {
        let mut store = PlacementStore::new();
        let mut p = put(1, 0, abs(0, 0));
        p.anchor = rel(p.instance, 0, 0);
        assert_eq!(store.insert(p), Err(PlacementError::MissingParent));
    }

    #[test]
    fn named_replace_that_would_cycle_is_refused() {
        let mut store = PlacementStore::new();
        let a = put(1, 1, abs(0, 0));
        insert_ok(&mut store, a);
        let b = put(2, 0, rel(a.instance, 1, 1));
        insert_ok(&mut store, b);

        // Replacing A (named) so that it hangs off its own child.
        let looped = put(1, 1, rel(b.instance, 0, 0));
        let before = store.generation();
        assert_eq!(store.insert(looped), Err(PlacementError::WouldCycle));
        assert_eq!(store.generation(), before);
        assert_eq!(
            store.get(a.instance).expect("kept").anchor,
            a.anchor,
            "the refused replacement left the original alone"
        );
    }

    #[test]
    fn update_that_would_cycle_is_refused_and_restores() {
        let mut store = PlacementStore::new();
        let a = put(1, 0, abs(0, 0));
        insert_ok(&mut store, a);
        let b = put(2, 0, rel(a.instance, 1, 1));
        insert_ok(&mut store, b);

        let before = store.generation();
        let got = store.update(a.instance, |p| p.anchor = rel(b.instance, 0, 0));
        assert_eq!(got, None);
        assert_eq!(store.generation(), before);
        assert_eq!(store.get(a.instance).expect("kept").anchor, a.anchor);

        let got = store.update(a.instance, |p| p.anchor = rel(a.instance, 0, 0));
        assert_eq!(got, None, "self-parent is a cycle too");
    }

    #[test]
    fn update_to_a_missing_parent_is_refused() {
        let mut store = PlacementStore::new();
        let a = put(1, 0, abs(0, 0));
        insert_ok(&mut store, a);
        let got = store.update(a.instance, |p| {
            p.anchor = rel(PlacementInstance::new(), 0, 0);
        });
        assert_eq!(got, None);
        assert_eq!(store.get(a.instance).expect("kept").anchor, a.anchor);
    }

    #[test]
    fn relative_to_a_missing_virtual_parent_is_refused() {
        let mut store = PlacementStore::new();
        let before = store.generation();
        let orphan = put(1, 0, rel_virtual(PlacementInstance::new(), 0, 0));
        assert_eq!(store.insert(orphan), Err(PlacementError::MissingParent));
        assert!(store.is_empty());
        assert_eq!(store.generation(), before, "a refusal changes nothing");

        // A real placement's instance is not a virtual placement's.
        let real = put(2, 0, abs(0, 0));
        insert_ok(&mut store, real);
        let wrong_kind = put(1, 0, rel_virtual(real.instance, 0, 0));
        assert_eq!(store.insert(wrong_kind), Err(PlacementError::MissingParent));
    }

    #[test]
    fn relative_to_a_stored_virtual_parent_is_accepted() {
        let mut store = PlacementStore::new();
        let parent = virt(99, 1);
        store.insert_virtual(parent);
        let child = put(1, 0, rel_virtual(parent.instance, 0, 0));
        assert!(store.insert(child).is_ok());
        store.debug_assert_invariants();
    }

    #[test]
    fn update_to_a_missing_virtual_parent_is_refused() {
        let mut store = PlacementStore::new();
        let parent = virt(99, 1);
        store.insert_virtual(parent);
        let child = put(1, 0, rel_virtual(parent.instance, 0, 0));
        insert_ok(&mut store, child);
        let got = store.update(child.instance, |p| {
            p.anchor = rel_virtual(PlacementInstance::new(), 0, 0);
        });
        assert_eq!(got, None);
        assert_eq!(
            store.get(child.instance).expect("kept").anchor,
            child.anchor
        );
    }

    // ----- update -------------------------------------------------------

    #[test]
    fn update_changes_in_place_and_sets_revision() {
        let mut store = PlacementStore::new();
        let p = put(1, 2, abs(0, 0));
        insert_ok(&mut store, p);
        let before = store.generation();

        let revision = store
            .update(p.instance, |p| {
                p.z_index = -7;
                p.anchor = abs(3, 3);
            })
            .expect("updated");
        assert_ne!(revision, before);
        assert_eq!(store.generation(), revision);
        let got = store.get(p.instance).expect("kept");
        assert_eq!(got.z_index, -7);
        assert_eq!(got.anchor, abs(3, 3));
        assert_eq!(got.revision, revision);
        assert_eq!(store.instance_for_key(p.key), Some(p.instance));
    }

    #[test]
    fn update_of_a_missing_placement_is_none_and_silent() {
        let mut store = PlacementStore::new();
        let before = store.generation();
        assert_eq!(store.update(PlacementInstance::new(), |_| {}), None);
        assert_eq!(store.generation(), before);
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "must not change its key")]
    fn update_that_changes_the_key_is_a_bug() {
        let mut store = PlacementStore::new();
        let p = put(1, 2, abs(0, 0));
        insert_ok(&mut store, p);
        store.update(p.instance, |p| p.key.placement_id = 9);
    }

    // ----- removal --------------------------------------------------------

    #[test]
    fn remove_returns_the_placement_and_forgets_its_name() {
        let mut store = PlacementStore::new();
        let p = put(1, 2, abs(0, 0));
        insert_ok(&mut store, p);
        let removed = store.remove(p.instance);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].instance, p.instance);
        assert!(store.is_empty());
        assert_eq!(store.instance_for_key(p.key), None);
    }

    #[test]
    fn remove_cascades_through_a_three_deep_chain() {
        let mut store = PlacementStore::new();
        let root = put(1, 0, abs(0, 0));
        insert_ok(&mut store, root);
        let child = put(2, 0, rel(root.instance, 1, 0));
        insert_ok(&mut store, child);
        let grandchild = put(3, 0, rel(child.instance, 1, 0));
        insert_ok(&mut store, grandchild);
        let great = put(4, 0, rel(grandchild.instance, 1, 0));
        insert_ok(&mut store, great);
        let bystander = put(5, 0, abs(9, 9));
        insert_ok(&mut store, bystander);

        let removed = store.remove(root.instance);
        let mut gone: Vec<PlacementInstance> = removed.iter().map(|p| p.instance).collect();
        gone.sort();
        assert_eq!(
            gone,
            vec![
                root.instance,
                child.instance,
                grandchild.instance,
                great.instance
            ]
        );
        assert_eq!(store.len(), 1);
        assert!(store.get(bystander.instance).is_some());
    }

    #[test]
    fn removing_a_middle_placement_leaves_its_ancestors() {
        let mut store = PlacementStore::new();
        let root = put(1, 0, abs(0, 0));
        insert_ok(&mut store, root);
        let child = put(2, 0, rel(root.instance, 1, 0));
        insert_ok(&mut store, child);
        let grandchild = put(3, 0, rel(child.instance, 1, 0));
        insert_ok(&mut store, grandchild);

        let removed = store.remove(child.instance);
        assert_eq!(removed.len(), 2);
        assert!(store.get(root.instance).is_some());
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn remove_of_a_missing_placement_is_empty_and_silent() {
        let mut store = PlacementStore::new();
        insert_ok(&mut store, put(1, 0, abs(0, 0)));
        let before = store.generation();
        assert_eq!(store.remove(PlacementInstance::new()), Vec::new());
        assert_eq!(store.generation(), before);
    }

    #[test]
    fn remove_where_removes_matches_and_cascades() {
        let mut store = PlacementStore::new();
        let a = put(1, 0, abs(0, 0));
        insert_ok(&mut store, a);
        let a_child = put(2, 0, rel(a.instance, 0, 1));
        insert_ok(&mut store, a_child);
        let b = put(3, 0, abs(5, 5));
        insert_ok(&mut store, b);

        let removed = store.remove_where(|p| p.key.image_id == 1);
        assert_eq!(removed.len(), 2, "the match and its relative child");
        let causes: Vec<(PlacementInstance, RemovalCause)> = removed
            .iter()
            .map(|r| (r.placement.instance, r.cause))
            .collect();
        assert_eq!(
            causes,
            vec![
                (a.instance, RemovalCause::Selected),
                (a_child.instance, RemovalCause::Cascaded),
            ],
            "the match is selected, its child goes with it"
        );
        assert_eq!(store.len(), 1);
        assert!(store.get(b.instance).is_some());
    }

    #[test]
    fn remove_where_that_matches_parent_and_child_removes_each_once() {
        let mut store = PlacementStore::new();
        let a = put(1, 0, abs(0, 0));
        insert_ok(&mut store, a);
        let child = put(1, 0, rel(a.instance, 0, 1));
        insert_ok(&mut store, child);
        let removed = store.remove_where(|p| p.key.image_id == 1);
        assert_eq!(removed.len(), 2);
        assert!(
            removed.iter().all(|r| r.cause == RemovalCause::Selected),
            "a child the predicate matches is selected, not cascaded"
        );
        assert!(store.is_empty());
    }

    #[test]
    fn remove_where_clears_every_unrelated_placement_in_one_call() {
        let mut store = PlacementStore::new();
        for _ in 0..MAX_PLACEMENTS_PER_SCREEN {
            insert_ok(&mut store, put(1, 0, abs(0, 0)));
        }
        let removed = store.remove_where(|_| true);
        assert_eq!(removed.len(), MAX_PLACEMENTS_PER_SCREEN);
        assert!(store.is_empty());
    }

    #[test]
    fn remove_cascades_through_a_wide_two_level_tree_in_breadth_first_order() {
        let mut store = PlacementStore::new();
        let parent = put(1, 0, abs(0, 0));
        insert_ok(&mut store, parent);
        let mut kids = Vec::new();
        let mut grandkids = Vec::new();
        for _ in 0..100 {
            let kid = put(2, 0, rel(parent.instance, 1, 1));
            insert_ok(&mut store, kid);
            kids.push(kid.instance);
        }
        for kid in &kids {
            let grandkid = put(3, 0, rel(*kid, 1, 1));
            insert_ok(&mut store, grandkid);
            grandkids.push(grandkid.instance);
        }
        let bystander = put(4, 0, abs(9, 9));
        insert_ok(&mut store, bystander);

        let removed: Vec<PlacementInstance> = store
            .remove(parent.instance)
            .iter()
            .map(|p| p.instance)
            .collect();
        let mut expected = vec![parent.instance];
        expected.extend(&kids);
        expected.extend(&grandkids);
        assert_eq!(removed, expected, "root, then each level in turn");
        assert_eq!(store.len(), 1);
        assert!(store.get(bystander.instance).is_some());
    }

    #[test]
    fn remove_where_with_no_match_is_empty_and_silent() {
        let mut store = PlacementStore::new();
        insert_ok(&mut store, put(1, 0, abs(0, 0)));
        let before = store.generation();
        assert_eq!(store.remove_where(|_| false), Vec::new());
        assert_eq!(store.generation(), before);
    }

    // ----- the placement cap -------------------------------------------

    #[test]
    fn placements_fit_at_the_cap_and_one_more_evicts_exactly_the_oldest() {
        let mut store = PlacementStore::new();
        let mut first = None;
        for _ in 0..MAX_PLACEMENTS_PER_SCREEN {
            let p = put(1, 0, abs(0, 0));
            first.get_or_insert(p.instance);
            let out = insert_ok(&mut store, p);
            assert!(out.evicted.is_empty(), "nothing is evicted up to the cap");
        }
        assert_eq!(store.len(), MAX_PLACEMENTS_PER_SCREEN);
        let first = first.expect("at least one");

        let newest = put(1, 0, abs(0, 0));
        let out = insert_ok(&mut store, newest);
        assert_eq!(out.evicted.len(), 1);
        assert_eq!(out.evicted[0].instance, first);
        assert_eq!(store.len(), MAX_PLACEMENTS_PER_SCREEN);
        assert!(store.get(first).is_none());
        assert!(store.get(newest.instance).is_some());
    }

    #[test]
    fn eviction_cascades_to_relative_children() {
        let mut store = PlacementStore::new();
        let oldest = put(1, 0, abs(0, 0));
        insert_ok(&mut store, oldest);
        let child = put(2, 0, rel(oldest.instance, 1, 1));
        insert_ok(&mut store, child);
        for _ in 2..MAX_PLACEMENTS_PER_SCREEN {
            insert_ok(&mut store, put(3, 0, abs(0, 0)));
        }
        assert_eq!(store.len(), MAX_PLACEMENTS_PER_SCREEN);

        let out = insert_ok(&mut store, put(3, 0, abs(0, 0)));
        let evicted: Vec<PlacementInstance> = out.evicted.iter().map(|p| p.instance).collect();
        let cascaded: Vec<PlacementInstance> = out.cascaded.iter().map(|p| p.instance).collect();
        assert_eq!(
            evicted,
            vec![oldest.instance],
            "the oldest, in its own right"
        );
        assert_eq!(cascaded, vec![child.instance], "its child went with it");
        assert_eq!(
            out.evictions(),
            PlacementEvictions {
                evicted: 1,
                evicted_virtual: 0,
                cascaded: 1,
            }
        );
        assert_eq!(store.len(), MAX_PLACEMENTS_PER_SCREEN - 1);
    }

    #[test]
    fn a_child_that_is_the_oldest_placement_is_evicted_not_cascaded() {
        let mut store = PlacementStore::new();
        // `child` is stored first, then re-anchored on `parent`, which is
        // newer: the child is the oldest placement and hangs off a younger one.
        let child = put(1, 0, abs(0, 0));
        insert_ok(&mut store, child);
        let parent = put(2, 0, abs(0, 0));
        insert_ok(&mut store, parent);
        assert!(
            store
                .update(child.instance, |p| p.anchor = rel(parent.instance, 1, 0))
                .is_some()
        );
        for _ in 2..MAX_PLACEMENTS_PER_SCREEN {
            insert_ok(&mut store, put(3, 0, abs(0, 0)));
        }

        let out = insert_ok(&mut store, put(3, 0, abs(0, 0)));

        let evicted: Vec<PlacementInstance> = out.evicted.iter().map(|p| p.instance).collect();
        assert_eq!(evicted, vec![child.instance], "removed in its own right");
        assert!(out.cascaded.is_empty(), "its parent was not evicted");
        assert!(store.get(parent.instance).is_some());
    }

    #[test]
    fn an_insert_that_evicts_nothing_reports_no_evictions() {
        let mut store = PlacementStore::new();
        let out = insert_ok(&mut store, put(1, 0, abs(0, 0)));
        assert!(out.evictions().is_empty());
        assert_eq!(out.evictions(), PlacementEvictions::default());
    }

    #[test]
    fn eviction_never_removes_the_inserted_placements_ancestors() {
        let mut store = PlacementStore::new();
        let oldest = put(1, 0, abs(0, 0));
        insert_ok(&mut store, oldest);
        let second_oldest = put(2, 0, abs(0, 0));
        insert_ok(&mut store, second_oldest);
        for _ in 2..MAX_PLACEMENTS_PER_SCREEN {
            insert_ok(&mut store, put(3, 0, abs(0, 0)));
        }

        // The newcomer hangs off the oldest placement, so that one is spared
        // and the next oldest goes instead.
        let child = put(4, 0, rel(oldest.instance, 0, 1));
        let out = insert_ok(&mut store, child);
        let gone: Vec<PlacementInstance> = out.evicted.iter().map(|p| p.instance).collect();
        assert_eq!(gone, vec![second_oldest.instance]);
        assert!(store.get(oldest.instance).is_some());
        assert!(store.get(child.instance).is_some());
    }

    #[test]
    fn replacing_a_named_placement_at_the_cap_evicts_nothing() {
        let mut store = PlacementStore::new();
        insert_ok(&mut store, put(1, 1, abs(0, 0)));
        for _ in 1..MAX_PLACEMENTS_PER_SCREEN {
            insert_ok(&mut store, put(2, 0, abs(0, 0)));
        }
        let out = insert_ok(&mut store, put(1, 1, abs(1, 1)));
        assert!(out.replaced.is_some());
        assert_eq!(out.evicted, Vec::new());
        assert_eq!(store.len(), MAX_PLACEMENTS_PER_SCREEN);
    }

    // ----- virtual placements -------------------------------------------

    #[test]
    fn virtual_insert_and_read_back() {
        let mut store = PlacementStore::new();
        let v = virt(5, 6);
        let before = store.generation();
        let out = store.insert_virtual(v);
        assert_ne!(store.generation(), before);
        assert_eq!(out.instance, v.instance);
        assert!(out.replaced.is_none());
        assert_eq!(out.evicted, Vec::new());
        assert_eq!(store.virtual_len(), 1);
        assert_eq!(store.virtuals().count(), 1);
        assert_eq!(store.len(), 0, "virtuals are not placements");
        assert_eq!(
            store.virtual_for(5, 6).map(|v| v.instance),
            Some(v.instance)
        );
        assert_virtual_index_matches(&store);
        assert_eq!(
            store.virtuals_by_image.get(&5),
            Some(&BTreeSet::from([v.instance]))
        );
    }

    #[test]
    fn named_virtual_replace_keeps_instance() {
        let mut store = PlacementStore::new();
        let first = virt(5, 6);
        store.insert_virtual(first);
        let mut second = virt(5, 6);
        second.z_index = 11;
        let out = store.insert_virtual(second);
        assert_eq!(out.instance, first.instance);
        assert_eq!(out.replaced.expect("replaced").z_index, 0);
        assert_eq!(store.virtual_len(), 1);
        assert_eq!(store.virtual_for(5, 6).expect("kept").z_index, 11);
        assert_eq!(
            store.virtual_for(5, 6).expect("kept").instance,
            first.instance
        );
        assert_virtual_index_matches(&store);
        assert_eq!(
            store.virtuals_by_image.get(&5).map(BTreeSet::len),
            Some(1),
            "a named replace does not add a second index entry"
        );
    }

    #[test]
    fn named_replace_is_what_pid_zero_resolves_to_when_it_is_the_newest() {
        let mut store = PlacementStore::new();
        let named = virt(5, 6);
        let newer = virt(5, 0);
        store.insert_virtual(named);
        store.insert_virtual(newer);
        assert_eq!(
            store.virtual_for(5, 0).map(|v| v.instance),
            Some(newer.instance)
        );

        // Replacing the older, named one keeps its instance, so the unnamed
        // one stays the newest.
        let mut again = virt(5, 6);
        again.z_index = 3;
        store.insert_virtual(again);
        assert_virtual_index_matches(&store);
        assert_eq!(
            store.virtual_for(5, 0).map(|v| v.instance),
            Some(newer.instance)
        );
        assert_eq!(store.virtual_for(5, 6).expect("kept").z_index, 3);
    }

    #[test]
    fn unnamed_virtuals_of_one_image_coexist() {
        let mut store = PlacementStore::new();
        store.insert_virtual(virt(5, 0));
        store.insert_virtual(virt(5, 0));
        assert_eq!(store.virtual_len(), 2);
        assert_virtual_index_matches(&store);
    }

    #[test]
    fn virtual_for_pid_zero_picks_the_newest_of_the_image() {
        let mut store = PlacementStore::new();
        let older = virt(5, 1);
        let newer = virt(5, 2);
        let other_image = virt(6, 3);
        store.insert_virtual(older);
        store.insert_virtual(newer);
        store.insert_virtual(other_image);
        assert_eq!(
            store.virtual_for(5, 0).map(|v| v.instance),
            Some(newer.instance)
        );
        assert_eq!(
            store.virtual_for(6, 0).map(|v| v.instance),
            Some(other_image.instance)
        );
        assert!(store.virtual_for(7, 0).is_none());
        assert_virtual_index_matches(&store);
    }

    #[test]
    fn virtual_for_pid_zero_falls_back_to_the_next_newest_after_removals() {
        let mut store = PlacementStore::new();
        let first = virt(5, 1);
        let second = virt(5, 2);
        let third = virt(5, 0);
        store.insert_virtual(first);
        store.insert_virtual(second);
        store.insert_virtual(third);

        store.remove_virtual_where(|v| v.instance == third.instance);
        assert_virtual_index_matches(&store);
        assert_eq!(
            store.virtual_for(5, 0).map(|v| v.instance),
            Some(second.instance)
        );

        store.remove_virtual_where(|v| v.instance == second.instance);
        assert_virtual_index_matches(&store);
        assert_eq!(
            store.virtual_for(5, 0).map(|v| v.instance),
            Some(first.instance)
        );

        store.remove_virtual_where(|v| v.instance == first.instance);
        assert_virtual_index_matches(&store);
        assert!(store.virtual_for(5, 0).is_none());
        assert!(
            store.virtuals_by_image.is_empty(),
            "an image with no virtual placements has no entry"
        );
    }

    #[test]
    fn virtual_for_nonzero_pid_is_an_exact_match_only() {
        let mut store = PlacementStore::new();
        let one = virt(5, 1);
        let two = virt(5, 2);
        store.insert_virtual(one);
        store.insert_virtual(two);
        assert_eq!(
            store.virtual_for(5, 1).map(|v| v.instance),
            Some(one.instance)
        );
        assert_eq!(
            store.virtual_for(5, 2).map(|v| v.instance),
            Some(two.instance)
        );
        assert!(store.virtual_for(5, 3).is_none(), "unknown pid");
        assert!(store.virtual_for(6, 1).is_none(), "other image");
    }

    #[test]
    fn virtual_cap_evicts_exactly_the_oldest() {
        let mut store = PlacementStore::new();
        let mut first = None;
        for _ in 0..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
            let v = virt(1, 0);
            first.get_or_insert(v.instance);
            assert_eq!(store.insert_virtual(v).evicted, Vec::new());
        }
        assert_eq!(store.virtual_len(), MAX_VIRTUAL_PLACEMENTS_PER_SCREEN);
        let first = first.expect("at least one");

        let out = store.insert_virtual(virt(1, 0));
        assert_eq!(out.evicted.len(), 1);
        assert_eq!(out.evicted[0].instance, first);
        assert_eq!(store.virtual_len(), MAX_VIRTUAL_PLACEMENTS_PER_SCREEN);
        assert!(store.virtuals().all(|v| v.instance != first));
        assert_virtual_index_matches(&store);
        assert_eq!(
            store.virtuals_by_image.get(&1).map(BTreeSet::len),
            Some(MAX_VIRTUAL_PLACEMENTS_PER_SCREEN)
        );
    }

    #[test]
    fn eviction_at_the_cap_keeps_the_index_and_pid_zero_consistent() {
        let mut store = PlacementStore::new();
        // The oldest virtual placement belongs to image 9 alone, so evicting
        // it must remove image 9's entry entirely.
        store.insert_virtual(virt(9, 0));
        let mut last = None;
        for _ in 1..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
            let v = virt(1, 0);
            last = Some(v.instance);
            store.insert_virtual(v);
        }
        assert_virtual_index_matches(&store);
        assert!(store.virtual_for(9, 0).is_some());

        let newest = virt(1, 0);
        let out = store.insert_virtual(newest);
        assert_eq!(out.evicted.len(), 1);
        assert_virtual_index_matches(&store);
        assert!(store.virtual_for(9, 0).is_none());
        assert!(!store.virtuals_by_image.contains_key(&9));
        assert_eq!(
            store.virtual_for(1, 0).map(|v| v.instance),
            Some(newest.instance)
        );
        assert!(last.is_some_and(|l| l < newest.instance));
    }

    #[test]
    fn evicting_a_named_virtual_forgets_its_name() {
        let mut store = PlacementStore::new();
        store.insert_virtual(virt(9, 9));
        for _ in 1..=MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
            store.insert_virtual(virt(1, 0));
        }
        assert!(store.virtual_for(9, 9).is_none());
        assert_virtual_index_matches(&store);
    }

    #[test]
    fn remove_virtual_where_removes_matches_only() {
        let mut store = PlacementStore::new();
        store.insert_virtual(virt(1, 1));
        store.insert_virtual(virt(1, 2));
        store.insert_virtual(virt(2, 1));
        let removed = store.remove_virtual_where(|v| v.key.image_id == 1);
        assert_eq!(removed.virtuals.len(), 2);
        assert_eq!(removed.cascaded, Vec::new());
        assert_eq!(store.virtual_len(), 1);
        assert!(store.virtual_for(1, 1).is_none());
        assert!(store.virtual_for(2, 1).is_some());
        assert_virtual_index_matches(&store);
        assert!(!store.virtuals_by_image.contains_key(&1));
    }

    #[test]
    fn remove_virtual_where_with_no_match_is_silent() {
        let mut store = PlacementStore::new();
        store.insert_virtual(virt(1, 1));
        let before = store.generation();
        assert_eq!(
            store.remove_virtual_where(|_| false),
            RemovedVirtuals::default()
        );
        assert_eq!(store.generation(), before);
    }

    // ----- a virtual parent's children ------------------------------------

    /// A virtual placement of image `image_id` with one placement relative to
    /// it (and one relative to that), plus a bystander.
    fn virtual_family(
        store: &mut PlacementStore,
        image_id: u64,
        placement_id: u32,
    ) -> (VirtualPlacement, Placement, Placement) {
        let parent = virt(image_id, placement_id);
        store.insert_virtual(parent);
        let child = put(50, 0, rel_virtual(parent.instance, 1, 1));
        insert_ok(store, child);
        let grandchild = put(51, 0, rel(child.instance, 1, 1));
        insert_ok(store, grandchild);
        (parent, child, grandchild)
    }

    #[test]
    fn removing_a_virtual_placement_removes_its_relative_descendants() {
        let mut store = PlacementStore::new();
        let (parent, child, grandchild) = virtual_family(&mut store, 5, 7);
        let bystander = put(52, 0, abs(9, 9));
        insert_ok(&mut store, bystander);
        let other_parent = virt(6, 7);
        store.insert_virtual(other_parent);
        let other_child = put(53, 0, rel_virtual(other_parent.instance, 0, 0));
        insert_ok(&mut store, other_child);

        let removed = store.remove_virtual_where(|v| v.instance == parent.instance);

        assert_eq!(
            removed
                .virtuals
                .iter()
                .map(|v| v.instance)
                .collect::<Vec<_>>(),
            vec![parent.instance]
        );
        let gone: Vec<PlacementInstance> = removed.cascaded.iter().map(|p| p.instance).collect();
        assert_eq!(gone, vec![child.instance, grandchild.instance]);
        assert!(store.get(child.instance).is_none());
        assert!(store.get(grandchild.instance).is_none());
        assert!(store.get(bystander.instance).is_some());
        assert!(
            store.get(other_child.instance).is_some(),
            "a child of another virtual placement stays"
        );
        assert_count_matches(&store);
        store.debug_assert_invariants();
    }

    #[test]
    fn removing_a_virtual_placement_advances_the_generation_once_for_the_cascade() {
        let mut store = PlacementStore::new();
        let (parent, _, _) = virtual_family(&mut store, 5, 7);
        let before = store.generation();
        store.remove_virtual_where(|v| v.instance == parent.instance);
        assert_ne!(store.generation(), before);
    }

    #[test]
    fn a_recreated_virtual_placement_does_not_take_back_the_children() {
        let mut store = PlacementStore::new();
        let (parent, child, _) = virtual_family(&mut store, 5, 7);
        store.remove_virtual_where(|v| v.instance == parent.instance);

        let again = virt(5, 7);
        assert_ne!(again.instance, parent.instance);
        store.insert_virtual(again);

        assert!(store.get(child.instance).is_none());
        assert!(
            store.resolve_all(|_| Some((RowNumber::ZERO, 0))).is_empty(),
            "nothing is left to follow the new virtual placement"
        );
    }

    #[test]
    fn a_named_virtual_replacement_keeps_its_children() {
        let mut store = PlacementStore::new();
        let (parent, child, _) = virtual_family(&mut store, 5, 7);
        let mut bigger = virt(5, 7);
        bigger.z_index = 4;
        let out = store.insert_virtual(bigger);
        assert_eq!(out.instance, parent.instance, "the name keeps its instance");
        assert_eq!(out.cascaded, Vec::new());
        assert!(store.get(child.instance).is_some());
        store.debug_assert_invariants();
    }

    #[test]
    fn virtual_cap_eviction_removes_the_evicted_placements_children() {
        let mut store = PlacementStore::new();
        // The oldest virtual placement has a child (and a grandchild).
        let (oldest, child, grandchild) = virtual_family(&mut store, 5, 7);
        let mut newest_child_parent = None;
        for _ in 1..MAX_VIRTUAL_PLACEMENTS_PER_SCREEN {
            let v = virt(1, 0);
            newest_child_parent = Some(v);
            store.insert_virtual(v);
        }
        let survivor = newest_child_parent.expect("at least one more");
        let survivor_child = put(54, 0, rel_virtual(survivor.instance, 0, 0));
        insert_ok(&mut store, survivor_child);
        assert_eq!(store.virtual_len(), MAX_VIRTUAL_PLACEMENTS_PER_SCREEN);

        let out = store.insert_virtual(virt(1, 0));

        assert_eq!(
            out.evicted.iter().map(|v| v.instance).collect::<Vec<_>>(),
            vec![oldest.instance]
        );
        assert_eq!(
            out.cascaded.iter().map(|p| p.instance).collect::<Vec<_>>(),
            vec![child.instance, grandchild.instance]
        );
        assert_eq!(
            out.evictions(),
            PlacementEvictions {
                evicted: 0,
                evicted_virtual: 1,
                cascaded: 2,
            }
        );
        assert!(store.get(child.instance).is_none());
        assert!(store.get(grandchild.instance).is_none());
        assert!(
            store.get(survivor_child.instance).is_some(),
            "the child of a surviving virtual placement stays"
        );
        store.debug_assert_invariants();
    }

    #[test]
    fn clear_removes_virtual_children_too() {
        let mut store = PlacementStore::new();
        virtual_family(&mut store, 5, 7);
        store.clear();
        assert!(store.is_empty());
        store.debug_assert_invariants();
    }

    // ----- clear -----------------------------------------------------------

    #[test]
    fn clear_empties_both_collections_and_always_advances() {
        let mut store = PlacementStore::new();
        let p = put(1, 2, abs(0, 0));
        insert_ok(&mut store, p);
        store.insert_virtual(virt(1, 1));
        let before = store.generation();
        store.clear();
        assert!(store.is_empty());
        assert_eq!(store.virtual_len(), 0);
        assert_eq!(store.instance_for_key(p.key), None);
        assert!(store.virtual_for(1, 1).is_none());
        assert_virtual_index_matches(&store);
        assert!(store.virtuals_by_image.is_empty());
        assert_ne!(store.generation(), before);

        let empty = store.generation();
        store.clear();
        assert_ne!(store.generation(), empty, "even an empty clear advances");
    }

    // ----- generation ------------------------------------------------------

    #[test]
    fn every_mutator_advances_the_generation_and_reads_do_not() {
        let mut store = PlacementStore::new();
        let mut last = store.generation();
        let mut advanced = |store: &PlacementStore| {
            let now = store.generation();
            let moved = now != last;
            last = now;
            moved
        };

        let a = put(1, 1, abs(0, 0));
        insert_ok(&mut store, a);
        assert!(advanced(&store), "insert");

        store.update(a.instance, |p| p.z_index = 1);
        assert!(advanced(&store), "update");

        let v = virt(1, 1);
        store.insert_virtual(v);
        assert!(advanced(&store), "insert_virtual");

        // Reads.
        let _ = store.len();
        let _ = store.is_empty();
        let _ = store.virtual_len();
        let _ = store.get(a.instance);
        let _ = store.instance_for_key(a.key);
        let _ = store.iter().count();
        let _ = store.virtuals().count();
        let _ = store.virtual_for(1, 1);
        let _ = store.resolve(a.instance, no_virtuals);
        let _ = store.resolve_all(no_virtuals);
        assert!(!advanced(&store), "reads leave the generation alone");

        store.remove_virtual_where(|_| true);
        assert!(advanced(&store), "remove_virtual_where");

        store.remove(a.instance);
        assert!(advanced(&store), "remove");

        let b = put(2, 0, abs(0, 0));
        insert_ok(&mut store, b);
        let _ = advanced(&store);
        store.remove_where(|_| true);
        assert!(advanced(&store), "remove_where");

        store.clear();
        assert!(advanced(&store), "clear");
    }

    #[test]
    fn a_clone_shares_the_generation_until_it_diverges() {
        let mut store = PlacementStore::new();
        insert_ok(&mut store, put(1, 0, abs(0, 0)));
        let mut copy = store.clone();
        assert_eq!(copy.generation(), store.generation());
        insert_ok(&mut copy, put(2, 0, abs(0, 0)));
        assert_ne!(copy.generation(), store.generation());
    }

    // ----- resolve ---------------------------------------------------------

    #[test]
    fn resolve_absolute_placement() {
        let mut store = PlacementStore::new();
        let mut p = put(7, 0, abs(12, 3));
        p.z_index = -2_000_000_000;
        p.source_crop = Some(SourceCrop {
            x: 1,
            y: 2,
            width: 3,
            height: 4,
        });
        p.subcell_offset = Some(SubCellOffset { x: 5, y: 6 });
        insert_ok(&mut store, p);

        let r = store.resolve(p.instance, no_virtuals).expect("resolved");
        assert_eq!(r.instance, p.instance);
        assert_eq!(r.image_id, 7);
        assert_eq!(r.layer, ImageLayer::BelowBackground);
        assert_eq!(r.z_index, -2_000_000_000);
        assert_eq!(r.origin_row, RowNumber::new(12));
        assert_eq!(r.origin_col, 3);
        assert_eq!(r.size, size());
        assert_eq!(r.source_crop, p.source_crop);
        assert_eq!(r.subcell_offset, p.subcell_offset);
        assert_eq!(r.revision, store.get(p.instance).expect("stored").revision);
    }

    #[test]
    fn resolve_of_a_missing_placement_is_none() {
        let store = PlacementStore::new();
        assert!(
            store
                .resolve(PlacementInstance::new(), no_virtuals)
                .is_none()
        );
    }

    /// An absolute root plus `n` relative placements, each `(h, v)` from the
    /// last. Returns the instances, root first.
    fn chain(store: &mut PlacementStore, n: usize, h: i32, v: i32) -> Vec<PlacementInstance> {
        let root = put(1, 0, abs(10, 5));
        insert_ok(store, root);
        let mut instances = vec![root.instance];
        for _ in 0..n {
            let parent = *instances.last().expect("root present");
            let child = put(1, 0, rel(parent, h, v));
            insert_ok(store, child);
            instances.push(child.instance);
        }
        instances
    }

    #[test]
    fn resolve_follows_a_chain_of_eight_relative_placements() {
        let mut store = PlacementStore::new();
        let instances = chain(&mut store, MAX_RELATIVE_PLACEMENT_DEPTH, 1, 2);
        let last = *instances.last().expect("non-empty");
        let r = store.resolve(last, no_virtuals).expect("resolved");
        assert_eq!(r.origin_row, RowNumber::new(10 + 16));
        assert_eq!(r.origin_col, 5 + 8);
    }

    #[test]
    fn resolve_gives_up_on_a_chain_past_the_depth_bound() {
        let mut store = PlacementStore::new();
        let at_bound = chain(&mut store, MAX_RELATIVE_PLACEMENT_DEPTH + 1, 0, 1);
        assert!(
            store
                .resolve(*at_bound.last().expect("non-empty"), no_virtuals)
                .is_some(),
            "depth + 1 hops still resolve"
        );

        let mut store = PlacementStore::new();
        let past = chain(&mut store, MAX_RELATIVE_PLACEMENT_DEPTH + 2, 0, 1);
        assert!(
            store
                .resolve(*past.last().expect("non-empty"), no_virtuals)
                .is_none(),
            "one hop further does not"
        );
    }

    #[test]
    fn resolve_negative_offsets_move_up_and_left() {
        let mut store = PlacementStore::new();
        let root = put(1, 0, abs(10, 2));
        insert_ok(&mut store, root);
        let child = put(1, 0, rel(root.instance, -5, -3));
        insert_ok(&mut store, child);
        let r = store
            .resolve(child.instance, no_virtuals)
            .expect("resolved");
        assert_eq!(r.origin_row, RowNumber::new(7));
        assert_eq!(r.origin_col, -3, "a column left of zero is representable");
    }

    #[test]
    fn resolve_underflowing_a_row_is_none() {
        let mut store = PlacementStore::new();
        let root = put(1, 0, abs(1, 0));
        insert_ok(&mut store, root);
        let child = put(1, 0, rel(root.instance, 0, -2));
        insert_ok(&mut store, child);
        assert!(store.resolve(child.instance, no_virtuals).is_none());
        // The placement above row zero is fine at exactly zero.
        let edge = put(1, 0, rel(root.instance, 0, -1));
        insert_ok(&mut store, edge);
        assert_eq!(
            store
                .resolve(edge.instance, no_virtuals)
                .expect("resolved")
                .origin_row,
            RowNumber::ZERO
        );
    }

    #[test]
    fn resolve_relative_to_virtual_uses_the_callback() {
        let mut store = PlacementStore::new();
        let parent = virt(50, 2);
        store.insert_virtual(parent);
        let child = put(1, 0, rel_virtual(parent.instance, -3, 4));
        insert_ok(&mut store, child);

        let r = store
            .resolve(child.instance, |instance| {
                (instance == parent.instance).then_some((RowNumber::new(20), 7))
            })
            .expect("resolved");
        assert_eq!(r.origin_row, RowNumber::new(24));
        assert_eq!(r.origin_col, 4);

        assert!(
            store.resolve(child.instance, no_virtuals).is_none(),
            "a placeholder that cannot be found leaves the child unresolved"
        );
    }

    #[test]
    fn resolve_through_a_relative_parent_that_is_relative_to_virtual() {
        let mut store = PlacementStore::new();
        let parent = virt(50, 2);
        store.insert_virtual(parent);
        let mid = put(1, 0, rel_virtual(parent.instance, 1, 1));
        insert_ok(&mut store, mid);
        let leaf = put(1, 0, rel(mid.instance, 1, 1));
        insert_ok(&mut store, leaf);
        let r = store
            .resolve(leaf.instance, |_| Some((RowNumber::new(3), 3)))
            .expect("resolved");
        assert_eq!(r.origin_row, RowNumber::new(5));
        assert_eq!(r.origin_col, 5);
    }

    #[test]
    fn resolve_all_is_creation_order_and_skips_the_unresolvable() {
        let mut store = PlacementStore::new();
        let parent = virt(9, 9);
        store.insert_virtual(parent);
        let a = put(1, 0, abs(0, 0));
        let dangling = put(2, 0, rel_virtual(parent.instance, 0, 0));
        let b = put(3, 0, abs(1, 1));
        insert_ok(&mut store, a);
        insert_ok(&mut store, dangling);
        insert_ok(&mut store, b);

        let all = store.resolve_all(no_virtuals);
        let order: Vec<PlacementInstance> = all.iter().map(|r| r.instance).collect();
        assert_eq!(order, vec![a.instance, b.instance]);

        let with_virtual = store.resolve_all(|_| Some((RowNumber::ZERO, 0)));
        assert_eq!(with_virtual.len(), 3);
    }

    #[test]
    fn a_new_clip_cuts_nothing() {
        let clip = RowClip::default();
        assert_eq!((clip.top, clip.bottom), (0, 0));
        assert!(!clip.covers_all_of(1));
        assert!(
            clip.covers_all_of(0),
            "a zero-row rectangle has nothing left"
        );
    }

    #[test]
    fn a_clip_covers_all_rows_exactly_when_top_plus_bottom_reaches_them() {
        let clip = RowClip { top: 1, bottom: 1 };
        assert!(!clip.covers_all_of(3), "one row is left");
        assert!(clip.covers_all_of(2));
        assert!(clip.covers_all_of(1));
        let huge = RowClip {
            top: u32::MAX,
            bottom: u32::MAX,
        };
        assert!(huge.covers_all_of(u32::MAX), "the sum saturates, not wraps");
    }

    #[test]
    fn resolving_copies_the_clip_and_an_update_can_change_it() {
        let mut store = PlacementStore::new();
        let mut p = put(1, 0, abs(4, 0));
        p.clip = RowClip { top: 1, bottom: 0 };
        let instance = insert_ok(&mut store, p).instance;

        let resolved = store.resolve(instance, no_virtuals).unwrap();
        assert_eq!(resolved.clip, RowClip { top: 1, bottom: 0 });

        store.update(instance, |p| p.clip.bottom = 1).unwrap();
        let resolved = store.resolve(instance, no_virtuals).unwrap();
        assert_eq!(resolved.clip, RowClip { top: 1, bottom: 1 });
    }

    // ----- oldest_of_image and relative_depth ---------------------------

    #[test]
    fn oldest_of_image_is_none_without_a_placement() {
        let mut store = PlacementStore::new();
        assert_eq!(store.oldest_of_image(1), None);
        insert_ok(&mut store, put(2, 0, abs(0, 0)));
        store.insert_virtual(virt(3, 0));
        assert_eq!(store.oldest_of_image(1), None, "other images do not count");
    }

    #[test]
    fn oldest_of_image_picks_the_lowest_instance_among_real_placements() {
        let mut store = PlacementStore::new();
        let first = insert_ok(&mut store, put(1, 0, abs(0, 0))).instance;
        insert_ok(&mut store, put(1, 4, abs(1, 0)));
        insert_ok(&mut store, put(1, 0, abs(2, 0)));
        assert_eq!(
            store.oldest_of_image(1),
            Some(PlacementRef::Real(first)),
            "the oldest, not the newest and not the lowest placement id"
        );
    }

    #[test]
    fn oldest_of_image_compares_real_and_virtual_placements_together() {
        let mut store = PlacementStore::new();
        // A virtual placement made first is older than the real one after it.
        let virtual_first = virt(1, 6);
        store.insert_virtual(virtual_first);
        insert_ok(&mut store, put(1, 0, abs(0, 0)));
        assert_eq!(
            store.oldest_of_image(1),
            Some(PlacementRef::Virtual(virtual_first.instance))
        );

        // A real placement made first is older than the virtual one after it.
        let mut store = PlacementStore::new();
        let real_first = insert_ok(&mut store, put(1, 0, abs(0, 0))).instance;
        store.insert_virtual(virt(1, 6));
        assert_eq!(
            store.oldest_of_image(1),
            Some(PlacementRef::Real(real_first))
        );
    }

    #[test]
    fn oldest_of_image_follows_removal() {
        let mut store = PlacementStore::new();
        let first = insert_ok(&mut store, put(1, 0, abs(0, 0))).instance;
        let second = insert_ok(&mut store, put(1, 0, abs(1, 0))).instance;
        let _ = store.remove(first);
        assert_eq!(store.oldest_of_image(1), Some(PlacementRef::Real(second)));
    }

    #[test]
    fn relative_depth_counts_links_and_stops_at_a_virtual_parent() {
        let mut store = PlacementStore::new();
        let instances = chain(&mut store, 3, 0, 1);
        for (depth, instance) in instances.iter().enumerate() {
            assert_eq!(store.relative_depth(*instance), Some(depth));
        }

        let virtual_parent = virt(50, 2);
        store.insert_virtual(virtual_parent);
        let on_virtual = put(1, 0, rel_virtual(virtual_parent.instance, 0, 0));
        insert_ok(&mut store, on_virtual);
        assert_eq!(
            store.relative_depth(on_virtual.instance),
            Some(1),
            "the virtual parent is one link and ends the chain"
        );
        let below = put(1, 0, rel(on_virtual.instance, 0, 0));
        insert_ok(&mut store, below);
        assert_eq!(store.relative_depth(below.instance), Some(2));
    }

    #[test]
    fn relative_depth_is_bounded_and_none_for_a_missing_placement() {
        let mut store = PlacementStore::new();
        let instances = chain(&mut store, MAX_RELATIVE_PLACEMENT_DEPTH + 3, 0, 1);
        assert_eq!(
            store.relative_depth(*instances.last().expect("non-empty")),
            Some(MAX_RELATIVE_PLACEMENT_DEPTH + 1),
            "the walk gives up once the chain is past the limit"
        );
        assert_eq!(store.relative_depth(PlacementInstance::new()), None);
    }

    #[test]
    fn relative_subtree_height_counts_the_links_below_a_placement() {
        let mut store = PlacementStore::new();
        let instances = chain(&mut store, 3, 0, 1);
        for (depth, instance) in instances.iter().enumerate() {
            assert_eq!(
                store.relative_subtree_height(*instance),
                3 - depth,
                "the links below the placement at depth {depth}"
            );
        }
        assert_eq!(
            store.relative_subtree_height(PlacementInstance::new()),
            0,
            "a placement the store does not hold has nothing below it"
        );
    }

    #[test]
    fn relative_subtree_height_follows_the_deepest_branch() {
        let mut store = PlacementStore::new();
        let root = put(1, 0, abs(0, 0));
        insert_ok(&mut store, root);
        let shallow = put(2, 0, rel(root.instance, 0, 1));
        insert_ok(&mut store, shallow);
        let deep = put(3, 0, rel(root.instance, 0, 1));
        insert_ok(&mut store, deep);
        let deeper = put(4, 0, rel(deep.instance, 0, 1));
        insert_ok(&mut store, deeper);
        let on_virtual_parent = {
            let virtual_parent = virt(50, 2);
            store.insert_virtual(virtual_parent);
            put(5, 0, rel_virtual(virtual_parent.instance, 0, 0))
        };
        insert_ok(&mut store, on_virtual_parent);

        assert_eq!(store.relative_subtree_height(root.instance), 2);
        assert_eq!(store.relative_subtree_height(shallow.instance), 0);
        assert_eq!(store.relative_subtree_height(deep.instance), 1);
        assert_eq!(
            store.relative_subtree_height(on_virtual_parent.instance),
            0,
            "a placement relative to a virtual placement has no real children"
        );
    }

    #[test]
    fn relative_subtree_height_is_bounded() {
        let mut store = PlacementStore::new();
        let instances = chain(&mut store, MAX_RELATIVE_PLACEMENT_DEPTH + 3, 0, 1);
        assert_eq!(
            store.relative_subtree_height(instances[0]),
            MAX_RELATIVE_PLACEMENT_DEPTH + 1,
            "the walk gives up once the tree is past the limit"
        );
    }

    #[test]
    fn would_cycle_names_an_ancestor_or_the_parent_itself() {
        let mut store = PlacementStore::new();
        let root = put(1, 1, abs(0, 0));
        insert_ok(&mut store, root);
        let mid = put(2, 2, rel(root.instance, 0, 1));
        insert_ok(&mut store, mid);
        let leaf = put(3, 3, rel(mid.instance, 0, 1));
        insert_ok(&mut store, leaf);

        let key_of = |p: &Placement| p.key;
        assert!(
            store.would_cycle(key_of(&root), leaf.instance),
            "the root under its own grandchild"
        );
        assert!(store.would_cycle(key_of(&mid), leaf.instance));
        assert!(
            store.would_cycle(key_of(&leaf), leaf.instance),
            "a placement under itself"
        );
        assert!(
            !store.would_cycle(key_of(&leaf), root.instance),
            "a descendant moving up is fine"
        );
        assert!(
            !store.would_cycle(
                PlacementKey {
                    image_id: 9,
                    placement_id: 9
                },
                leaf.instance
            ),
            "a key that names nothing cannot cycle"
        );
        assert!(
            !store.would_cycle(
                PlacementKey {
                    image_id: 1,
                    placement_id: 0
                },
                leaf.instance
            ),
            "an unnamed key never cycles"
        );
    }

    #[test]
    fn would_cycle_agrees_with_what_insert_refuses() {
        let mut store = PlacementStore::new();
        let root = put(1, 1, abs(0, 0));
        insert_ok(&mut store, root);
        let child = put(2, 2, rel(root.instance, 0, 1));
        insert_ok(&mut store, child);
        assert!(store.would_cycle(root.key, child.instance));
        let reput_root = put(1, 1, rel(child.instance, 0, 0));
        assert_eq!(
            store.insert(reput_root).unwrap_err(),
            PlacementError::WouldCycle
        );
    }

    // ----- the cell-owned count -------------------------------------

    #[test]
    fn cell_owned_len_counts_only_placements_that_own_cells() {
        let mut store = PlacementStore::new();
        assert_eq!(store.cell_owned_len(), 0);

        insert_ok(&mut store, put(1, 0, abs(0, 0)));
        assert_eq!(store.cell_owned_len(), 0, "kitty does not own cells");

        insert_ok(&mut store, put_as(ImageProtocol::Sixel, 2, 0, abs(1, 0)));
        insert_ok(&mut store, put_as(ImageProtocol::ITerm2, 3, 0, abs(2, 0)));
        assert_eq!(store.cell_owned_len(), 2);
        assert_eq!(store.len(), 3);
    }

    #[test]
    fn a_named_replacement_that_changes_protocol_moves_the_count() {
        let mut store = PlacementStore::new();
        insert_ok(&mut store, put(1, 5, abs(0, 0)));
        assert_eq!(store.cell_owned_len(), 0);

        // The same name re-put by a protocol that owns cells.
        let out = insert_ok(&mut store, put_as(ImageProtocol::Sixel, 1, 5, abs(0, 0)));
        assert!(out.replaced.is_some());
        assert_eq!(store.len(), 1);
        assert_eq!(store.cell_owned_len(), 1);

        // And back.
        insert_ok(&mut store, put(1, 5, abs(0, 0)));
        assert_eq!(store.len(), 1);
        assert_eq!(store.cell_owned_len(), 0);

        // A replacement that keeps the protocol keeps the count.
        insert_ok(&mut store, put_as(ImageProtocol::ITerm2, 1, 5, abs(0, 0)));
        insert_ok(&mut store, put_as(ImageProtocol::ITerm2, 1, 5, abs(3, 0)));
        assert_eq!(store.cell_owned_len(), 1);
    }

    #[test]
    fn removal_and_cascade_lower_the_count() {
        let mut store = PlacementStore::new();
        let sixel = put_as(ImageProtocol::Sixel, 1, 0, abs(0, 0));
        let other = put_as(ImageProtocol::ITerm2, 2, 0, abs(5, 0));
        insert_ok(&mut store, sixel);
        insert_ok(&mut store, other);
        // A kitty child of the sixel placement goes with it; a sixel child
        // does too, and each is counted by its own protocol.
        let kitty_child = put(3, 0, rel(sixel.instance, 0, 1));
        let sixel_child = put_as(ImageProtocol::Sixel, 4, 0, rel(sixel.instance, 0, 2));
        insert_ok(&mut store, kitty_child);
        insert_ok(&mut store, sixel_child);
        assert_eq!(store.cell_owned_len(), 3);

        let removed = store.remove(sixel.instance);
        assert_eq!(removed.len(), 3, "the root and both children");
        assert_eq!(store.cell_owned_len(), 1);
        assert_count_matches(&store);

        let removed = store.remove_where(|p| p.protocol == ImageProtocol::ITerm2);
        assert_eq!(removed.len(), 1);
        assert_eq!(store.cell_owned_len(), 0);
        assert_count_matches(&store);
    }

    #[test]
    fn a_removal_that_matches_nothing_leaves_the_count() {
        let mut store = PlacementStore::new();
        insert_ok(&mut store, put_as(ImageProtocol::Sixel, 1, 0, abs(0, 0)));

        assert_eq!(store.remove_where(|_| false), Vec::new());
        assert_eq!(store.remove(PlacementInstance::new()), Vec::new());

        assert_eq!(store.cell_owned_len(), 1);
    }

    #[test]
    fn eviction_over_the_cap_lowers_the_count() {
        let mut store = PlacementStore::new();
        // The oldest is a sixel placement; the rest are kitty.
        insert_ok(&mut store, put_as(ImageProtocol::Sixel, 1, 0, abs(0, 0)));
        for i in 0..MAX_PLACEMENTS_PER_SCREEN {
            let id = u64::try_from(i).unwrap() + 2;
            store.insert(put(id, 0, abs(1, 0))).unwrap();
        }

        assert_eq!(store.len(), MAX_PLACEMENTS_PER_SCREEN);
        assert_eq!(
            store.cell_owned_len(),
            0,
            "the sixel placement was the oldest and was evicted"
        );
        assert_count_matches(&store);
    }

    #[test]
    fn updating_a_placement_keeps_the_count_even_if_the_protocol_changes() {
        let mut store = PlacementStore::new();
        let sixel = put_as(ImageProtocol::Sixel, 1, 0, abs(0, 0));
        insert_ok(&mut store, sixel);

        store.update(sixel.instance, |p| p.z_index = 4).unwrap();
        assert_eq!(store.cell_owned_len(), 1);

        store
            .update(sixel.instance, |p| p.protocol = ImageProtocol::Kitty)
            .unwrap();
        assert_eq!(store.cell_owned_len(), 0);
        assert_count_matches(&store);

        store
            .update(sixel.instance, |p| p.protocol = ImageProtocol::ITerm2)
            .unwrap();
        assert_eq!(store.cell_owned_len(), 1);
        assert_count_matches(&store);
    }

    #[test]
    fn a_refused_insert_leaves_the_count() {
        let mut store = PlacementStore::new();
        insert_ok(&mut store, put_as(ImageProtocol::Sixel, 1, 0, abs(0, 0)));

        let orphan = put_as(
            ImageProtocol::Sixel,
            2,
            0,
            rel(PlacementInstance::new(), 0, 0),
        );
        assert!(store.insert(orphan).is_err());

        assert_eq!(store.cell_owned_len(), 1);
        assert_count_matches(&store);
    }

    #[test]
    fn clear_zeroes_the_count() {
        let mut store = PlacementStore::new();
        insert_ok(&mut store, put_as(ImageProtocol::Sixel, 1, 0, abs(0, 0)));
        insert_ok(&mut store, put_as(ImageProtocol::ITerm2, 2, 0, abs(1, 0)));
        assert_eq!(store.cell_owned_len(), 2);

        store.clear();

        assert_eq!(store.cell_owned_len(), 0);
        assert_count_matches(&store);
    }

    #[test]
    fn cascade_remove_with_no_roots_removes_nothing_and_leaves_the_generation() {
        let mut store = PlacementStore::new();
        let parent = put(1, 1, abs(0, 0));
        let parent_instance = parent.instance;
        insert_ok(&mut store, parent);
        insert_ok(&mut store, put(2, 1, rel(parent_instance, 0, 0)));
        let before = store.generation();

        let removed = store.cascade_remove(Vec::new());

        assert_eq!(removed, Vec::new());
        assert_eq!(store.generation(), before);
        assert_eq!(store.iter().count(), 2, "nothing was removed");
    }
}
