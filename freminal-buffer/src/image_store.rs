// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Storage types for inline images in the terminal buffer.
//!
//! Images are stored centrally in the buffer's `ImageStore` (a `HashMap<u64,
//! InlineImage>`), while individual cells reference their portion of an image
//! via `ImagePlacement`.  This keeps the per-cell overhead minimal — most cells
//! carry no image data, so the `Option<Box<ImagePlacement>>` on `Cell` is a
//! single null pointer (8 bytes).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use conv2::ValueFrom;
use freminal_common::buffer_states::{kitty_graphics::ImageUsageHint, row_number::RowNumber};

/// The first id the global image counter hands out.
///
/// Kitty client image ids are `u32` values and are the `ImageStore` keys
/// unchanged, so they occupy `1..=u32::MAX`. Images the terminal numbers
/// itself (sixel, iTerm2, and kitty images sent without an id or number)
/// start above that range, so an id a client chooses can never collide with
/// one of them, and a kitty command can never address one of them.
pub const FIRST_AUTO_IMAGE_ID: u64 = 1 << 32;

/// Global monotonic counter for generating unique image IDs.
///
/// Starts at [`FIRST_AUTO_IMAGE_ID`], above every kitty client image id.
static NEXT_IMAGE_ID: AtomicU64 = AtomicU64::new(FIRST_AUTO_IMAGE_ID);

/// Global monotonic counter for generating unique placement INSTANCE ids.
///
/// Distinct from `NEXT_IMAGE_ID`: an image id identifies the pixel data
/// (`InlineImage`); a placement instance id identifies one on-screen
/// PLACEMENT of that image. Two `a=p` puts of the same image
/// id with `p=0`/unspecified are separate, coexisting placements — each
/// must get its own instance id so the renderer buckets their cells into
/// two independent quads instead of merging them into one oversized quad.
static NEXT_PLACEMENT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

/// Base-image storage budget per buffer, in bytes (kitty's reference value,
/// 320 MB). Still-image (root-frame) pixel data is charged against this pool.
pub const KITTY_IMAGE_BASE_QUOTA_BYTES: usize = 320 * 1024 * 1024;

/// Animation-frame storage budget per buffer, in bytes (kitty's reference
/// value, 5x the base pool).
///
/// Animation frame pixel data (frames 2..N) is charged against this separate
/// pool. Unlike the base pool it never evicts: a frame that would not fit is
/// refused (see [`ImageStore::admits_animation_change`]).
pub const KITTY_IMAGE_ANIM_QUOTA_BYTES: usize = 5 * KITTY_IMAGE_BASE_QUOTA_BYTES;

/// Generate a unique image ID outside the kitty client id range.
///
/// IDs are monotonically increasing, never reused within a process, and
/// always at or above [`FIRST_AUTO_IMAGE_ID`]. For an id the client chose or
/// that must be a `u32`, see [`ImageStore::smallest_free_client_id`].
pub fn next_image_id() -> u64 {
    NEXT_IMAGE_ID.fetch_add(1, Ordering::Relaxed)
}

/// Generate a unique placement INSTANCE ID.
///
/// IDs are monotonically increasing and never reused within a process.
/// Minted once per DISTINCT on-screen placement (not per image, and not per
/// cell) — every cell belonging to the same placement shares one instance
/// id, which the renderer uses to bucket cells into independent quads.
pub fn next_placement_instance_id() -> u64 {
    NEXT_PLACEMENT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed)
}

/// One additional animation frame (frame 2..N) for an animated image.
///
/// Frame 1 (the root frame) is the base image's `InlineImage.pixels`; these
/// are the frames added by kitty `a=f` animation-frame commands. Frame pixels
/// use the root image's pixel format and the same width/height, behind an
/// `Arc` so snapshots clone by refcount, not deep copy.
///
/// This type carries NO wall-clock timing — only the per-frame gap in
/// milliseconds. Frame *selection* by elapsed time is a GUI-side concern
/// (`freminal`'s `ViewState`), never the buffer's.
#[derive(Debug, Clone)]
pub struct ImageFrame {
    /// Decoded pixel data for this frame, in the owning image's pixel format.
    pub pixels: Arc<Vec<u8>>,
    /// Gap to the next frame, in milliseconds (kitty `z=`). `0` means
    /// gapless: playback skips the frame.
    pub gap_ms: u32,
    /// The usage hint this frame's data was transmitted with, or inherited
    /// from the frames it was composited from.
    pub usage_hint: ImageUsageHint,
}

/// How eagerly base-quota eviction picks an image, lowest first.
///
/// Derived `Ord` follows declaration order, so the order here is the order
/// images are evicted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum EvictionTier {
    /// No placement references the image and the client marked it transient.
    UnplacedTransient,
    /// No placement references the image.
    Unplaced,
    /// A placement references the image.
    Placed,
}

/// Animation run mode requested by `a=a s=` control commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnimationRunMode {
    /// `s=1` — animation stopped (hold current frame).
    #[default]
    Stopped,
    /// `s=2` — run, but in "loading" mode: when the last available frame is
    /// reached, wait for more frames instead of looping.
    RunLoading,
    /// `s=3` — run normally (loop per `loop_count`).
    Running,
}

/// A one-shot request to show a given frame (`a=a,c=N`).
///
/// The PTY side bumps `generation` each time a seek is accepted; the GUI's
/// playback clock remembers the last generation it applied and applies a new
/// one once, so the frame is not re-forced on every tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameSeek {
    /// Incremented on every accepted seek. Compared for inequality only.
    pub generation: u32,
    /// The 1-based frame to show. Meaningful only while `generation` is new.
    pub frame: u32,
}

/// A one-shot notice that a frame was deleted (`d=f` / `d=F`).
///
/// The displayed frame lives in the GUI's playback clock, so the clock has to
/// be told which frame disappeared to renumber itself the way the PTY side
/// renumbered the stored frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct FrameDeletion {
    /// Incremented on every frame deletion. Compared for inequality only.
    pub generation: u32,
    /// The 1-based number the deleted frame had.
    pub frame: u32,
    /// The [`FrameSeek::generation`] in force when the frame was deleted.
    /// A seek issued before the deletion is in the old numbering and one
    /// issued after it is in the new, so a clock that sees both at once uses
    /// this to apply them in the order they happened.
    pub seek_generation: u32,
}

impl FrameDeletion {
    /// The frame number `current` becomes once this deletion has happened,
    /// leaving `remaining` frames.
    ///
    /// A frame after the deleted one moves down by one; the deleted frame's
    /// own number now names the frame that followed it (a redisplay); an
    /// earlier frame is unchanged. The result is clamped to
    /// `1..=remaining` (and is `1` if no frame remains).
    #[must_use]
    pub fn renumber(self, current: u32, remaining: u32) -> u32 {
        let shifted = if current > self.frame {
            current - 1
        } else {
            current
        };
        shifted.clamp(1, remaining.max(1))
    }
}

/// How many frame deletions an [`AnimationControl`] remembers for a playback
/// clock that has not looked at it since they happened.
///
/// The GUI clock only looks once per tick, and a program can delete several
/// frames in between. Each deletion renumbers the frames after it, so the
/// clock has to replay all of them, in order, to land on the same logical
/// frame; a clock that is further behind than this gives up and starts over
/// from the root frame rather than guess. Eight is far more than a program
/// issues within one frame interval, and keeps the control a small `Copy`
/// value that travels in the snapshot.
pub const MAX_PENDING_FRAME_DELETIONS: usize = 8;

/// The frame deletions a playback clock has not applied yet, oldest first.
///
/// Produced by [`AnimationControl::pending_deletions`]; holds at most
/// [`MAX_PENDING_FRAME_DELETIONS`] entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingDeletions {
    entries: [FrameDeletion; MAX_PENDING_FRAME_DELETIONS],
    len: usize,
}

impl PendingDeletions {
    /// The pending deletions in the order they happened. Empty when the
    /// clock is up to date.
    #[must_use]
    pub fn as_slice(&self) -> &[FrameDeletion] {
        self.entries.get(..self.len).unwrap_or(&[])
    }
}

/// Declarative animation-playback state carried on an animated image.
///
/// Set by kitty `a=a` control commands on the PTY thread; shipped in the
/// snapshot; consumed by the GUI's wall-clock frame selector. Holds
/// only *declared* parameters — NOT the wall-clock playback cursor (that is
/// GUI-side, ephemeral, and never in the buffer or snapshot). The
/// generation-carrying fields are one-shot events, not sticky state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AnimationControl {
    /// Run/stop mode (`s=`).
    pub run_mode: AnimationRunMode,
    /// Loop count (`v=`): `0` ignored (keep prior), `1` = infinite (default),
    /// `N>=2` = play `N-1` loops then stop.
    pub loop_count: u32,
    /// App-requested current frame (`a=a c=`), applied once per generation.
    pub seek: FrameSeek,
    /// Incremented whenever a non-zero `s=` arrives: the GUI restarts its
    /// completed-loop count when it sees a new value.
    pub loop_reset_generation: u32,
    /// The most recent frame deletion.
    pub deletion: FrameDeletion,
    /// The deletions before [`Self::deletion`], newest first, so that a
    /// clock which missed several can replay them (see
    /// [`MAX_PENDING_FRAME_DELETIONS`]). Entry `n` has generation
    /// `deletion.generation - (n + 1)`.
    pub earlier_deletions: [FrameDeletion; MAX_PENDING_FRAME_DELETIONS - 1],
}

impl Default for AnimationControl {
    fn default() -> Self {
        Self {
            run_mode: AnimationRunMode::Stopped,
            loop_count: 1,
            seek: FrameSeek::default(),
            loop_reset_generation: 0,
            deletion: FrameDeletion::default(),
            earlier_deletions: [FrameDeletion::default(); MAX_PENDING_FRAME_DELETIONS - 1],
        }
    }
}

impl AnimationControl {
    /// Record that frame `frame` (1-based, in the numbering before the
    /// deletion) was deleted, remembering the deletions that came before it.
    pub const fn record_deletion(&mut self, frame: u32) {
        let previous = self.deletion;
        self.earlier_deletions.rotate_right(1);
        if let Some(newest) = self.earlier_deletions.first_mut() {
            *newest = previous;
        }
        self.deletion = FrameDeletion {
            generation: previous.generation.wrapping_add(1),
            frame,
            seek_generation: self.seek.generation,
        };
    }

    /// The deletions made since a clock last applied generation `seen`,
    /// oldest first.
    ///
    /// `None` means the clock cannot be brought up to date: it is more than
    /// [`MAX_PENDING_FRAME_DELETIONS`] deletions behind, or its `seen`
    /// generation does not belong to this control's history at all (the image
    /// was replaced). The caller then restarts from the root frame.
    #[must_use]
    pub fn pending_deletions(&self, seen: u32) -> Option<PendingDeletions> {
        let mut newest_first = [FrameDeletion::default(); MAX_PENDING_FRAME_DELETIONS];
        let mut len = 0;
        let mut expected = self.deletion.generation;
        let history = std::iter::once(&self.deletion).chain(self.earlier_deletions.iter());
        for entry in history {
            if expected == seen {
                break;
            }
            // An entry out of sequence means the history was not recorded
            // through `record_deletion`; refuse to replay it.
            if entry.generation != expected {
                return None;
            }
            *newest_first.get_mut(len)? = *entry;
            len += 1;
            expected = expected.wrapping_sub(1);
        }
        if expected != seen {
            return None;
        }
        newest_first.get_mut(..len)?.reverse();
        Some(PendingDeletions {
            entries: newest_first,
            len,
        })
    }
}

/// How a placement's on-screen size is determined, and so how the renderer
/// draws the image into the placement's cells.
///
/// The mode belongs to the placement, not to the image: two placements of one
/// image can use different modes. It is set when the placement is made, while
/// the protocol provenance (which of a width and a height were given) is still
/// known. The placement's cell footprint is stored beside it (see
/// `PlacementSize`); the mode says how the pixels fill it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageSizeMode {
    /// Neither a width nor a height was given (kitty without `c`/`r`, iTerm2
    /// `auto`, and always sixel): the source (the crop, or the whole image) is
    /// drawn at its own pixel size, anchored at the top-left of the origin
    /// cell.
    #[default]
    NativePixels,
    /// Both a width and a height were given (kitty `c` and `r`, iTerm2
    /// explicit width and height): the source is stretched over the whole
    /// `cols` x `rows` rectangle, whatever its aspect ratio.
    ExplicitCells,
    /// Only a height was given (kitty `r` without `c`): the source is drawn
    /// `rows` cells tall and as wide as its aspect ratio makes it, anchored at
    /// the top-left of the origin cell. The stored `cols` is the number of
    /// cells that width covers.
    ExplicitRows,
    /// Only a width was given (kitty `c` without `r`): the source is drawn
    /// `cols` cells wide and as tall as its aspect ratio makes it, anchored at
    /// the top-left of the origin cell. The stored `rows` is the number of
    /// cells that height covers.
    ExplicitColumns,
}

/// How the bytes of an image's pixel buffers are laid out.
///
/// Every frame of one image shares a format. `Rgba8` buffers are ready to
/// upload; the indexed formats hold palette indices that the renderer resolves
/// against the pane's current colours, so the stored image keeps following
/// theme and palette changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImagePixelFormat {
    /// Four bytes per pixel: straight (non-premultiplied) R, G, B, A.
    #[default]
    Rgba8,
    /// One byte per pixel: a palette index. Fully opaque.
    Indexed8,
    /// Two bytes per pixel: a palette index, then straight alpha.
    IndexedAlpha16,
}

impl ImagePixelFormat {
    /// Number of bytes one pixel occupies in a pixel buffer of this format.
    #[must_use]
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba8 => 4,
            Self::Indexed8 => 1,
            Self::IndexedAlpha16 => 2,
        }
    }

    /// `true` when the buffer holds palette indices rather than colours.
    #[must_use]
    pub const fn is_indexed(self) -> bool {
        matches!(self, Self::Indexed8 | Self::IndexedAlpha16)
    }
}

/// An inline image stored in the terminal buffer.
///
/// The pixel data is behind an `Arc` so that snapshots can reference it without
/// copying.  The image store owns the canonical `Arc`; snapshots hold clones.
#[derive(Debug, Clone)]
pub struct InlineImage {
    /// Unique image ID (auto-assigned or from Kitty protocol).
    pub id: u64,

    /// Decoded pixel data, laid out as `pixel_format` says (4 bytes per
    /// pixel for RGBA, 1 or 2 for the indexed formats).
    pub pixels: Arc<Vec<u8>>,

    /// Layout of `pixels` and of every frame's pixel buffer.
    pub pixel_format: ImagePixelFormat,

    /// Image width in pixels.
    pub width_px: u32,

    /// Image height in pixels.
    pub height_px: u32,

    /// Additional animation frames (frames 2..N). Empty for a still image.
    ///
    /// Frame 1 is the root frame in `pixels`; `frames[k]` is frame `k + 2`.
    /// A still (non-animated) image has an empty `frames` vec and behaves
    /// exactly as before this field existed.
    pub frames: Vec<ImageFrame>,

    /// Gap to the next frame for the ROOT frame (frame 1), in milliseconds
    /// (kitty root-frame gap, set via `a=a` control). `0`, the default, is
    /// gapless: playback skips the root until a gap is set.
    pub root_gap_ms: u32,

    /// Declarative animation-playback state (set by `a=a`). Default for a
    /// still image; only meaningful once `frames` is non-empty.
    pub animation: AnimationControl,

    /// The usage hint the ROOT frame's data was transmitted with. Each later
    /// frame carries its own on [`ImageFrame::usage_hint`]. Base-quota
    /// eviction reads this one.
    pub usage_hint: ImageUsageHint,
}

impl InlineImage {
    /// Total number of frames including the root frame (frame 1).
    /// A still image returns `1`.
    #[must_use]
    pub const fn frame_count(&self) -> usize {
        1 + self.frames.len()
    }

    /// Returns `true` if this image has more than one frame (is animated).
    #[must_use]
    pub const fn is_animated(&self) -> bool {
        !self.frames.is_empty()
    }

    /// Borrow a frame's pixel buffer by 1-based frame number (1 = root).
    ///
    /// Returns `None` if the frame does not exist.
    #[must_use]
    pub fn frame_pixels(&self, frame_1based: u32) -> Option<&Arc<Vec<u8>>> {
        match frame_1based {
            0 => None,
            1 => Some(&self.pixels),
            n => {
                let idx = usize::try_from(n - 2).ok()?;
                self.frames.get(idx).map(|f| &f.pixels)
            }
        }
    }

    /// Number of bytes one full frame occupies
    /// (`width_px * height_px * bytes_per_pixel`).
    #[must_use]
    pub fn frame_byte_len(&self) -> usize {
        let w = usize::try_from(self.width_px).unwrap_or(0);
        let h = usize::try_from(self.height_px).unwrap_or(0);
        w.saturating_mul(h)
            .saturating_mul(self.pixel_format.bytes_per_pixel())
    }

    /// Bytes of pixel data held by frames 2..N (the root frame is not
    /// counted: it belongs to the base pool).
    #[must_use]
    pub fn animation_bytes(&self) -> usize {
        self.frames.iter().fold(0usize, |total, frame| {
            total.saturating_add(frame.pixels.len())
        })
    }

    /// Append a new frame (its frame number becomes `frame_count() + 1`
    /// as observed before this call).
    ///
    /// The frame starts [`ImageUsageHint::Persistent`]; see
    /// [`Self::set_frame_usage_hint`].
    pub fn push_frame(&mut self, pixels: Arc<Vec<u8>>, gap_ms: u32) {
        self.frames.push(ImageFrame {
            pixels,
            gap_ms,
            usage_hint: ImageUsageHint::Persistent,
        });
    }

    /// The usage hint of a frame by 1-based frame number (1 = root).
    ///
    /// Returns `None` if the frame does not exist.
    #[must_use]
    pub fn frame_usage_hint(&self, frame_1based: u32) -> Option<ImageUsageHint> {
        match frame_1based {
            0 => None,
            1 => Some(self.usage_hint),
            n => {
                let idx = usize::try_from(n - 2).ok()?;
                self.frames.get(idx).map(|f| f.usage_hint)
            }
        }
    }

    /// Set the usage hint of an existing frame by 1-based frame number
    /// (1 = root). Returns `false` if the frame does not exist.
    pub fn set_frame_usage_hint(&mut self, frame_1based: u32, hint: ImageUsageHint) -> bool {
        match frame_1based {
            0 => false,
            1 => {
                self.usage_hint = hint;
                true
            }
            n => {
                let Ok(idx) = usize::try_from(n - 2) else {
                    return false;
                };
                if let Some(frame) = self.frames.get_mut(idx) {
                    frame.usage_hint = hint;
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Replace an existing frame's pixel data by 1-based frame number
    /// (1 = root). Returns `false` if the frame does not exist.
    pub fn set_frame_pixels(&mut self, frame_1based: u32, pixels: Arc<Vec<u8>>) -> bool {
        match frame_1based {
            0 => false,
            1 => {
                self.pixels = pixels;
                true
            }
            n => {
                let Ok(idx) = usize::try_from(n - 2) else {
                    return false;
                };
                if let Some(frame) = self.frames.get_mut(idx) {
                    frame.pixels = pixels;
                    true
                } else {
                    false
                }
            }
        }
    }

    /// Set the gap (ms) for an existing frame by 1-based frame number
    /// (1 = root, which stores its gap in `root_gap_ms`). Returns `false`
    /// if the frame does not exist.
    pub fn set_frame_gap(&mut self, frame_1based: u32, gap_ms: u32) -> bool {
        match frame_1based {
            0 => false,
            1 => {
                self.root_gap_ms = gap_ms;
                true
            }
            n => {
                let Ok(idx) = usize::try_from(n - 2) else {
                    return false;
                };
                if let Some(frame) = self.frames.get_mut(idx) {
                    frame.gap_ms = gap_ms;
                    true
                } else {
                    false
                }
            }
        }
    }
}

/// Which image protocol placed this image.
///
/// Used to decide whether text writes should clear the image (Sixel/iTerm2)
/// or leave it alone (Kitty — cleared only via explicit `a=d` commands).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageProtocol {
    /// Sixel — images are cleared when text overwrites their cells.
    Sixel,
    /// Kitty graphics protocol — images persist until explicitly deleted.
    Kitty,
    /// iTerm2 inline image — images are cleared when text overwrites their cells.
    ITerm2,
}

/// A pixel-space source-crop rectangle for a kitty `a=p` placement.
///
/// The sub-region of the transmitted image this placement displays (`x=`/
/// `y=` = top-left px, `w=`/`h=` = size px). `None` = display the full image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceCrop {
    /// Left edge of the crop rectangle, in pixels.
    pub x: u32,
    /// Top edge of the crop rectangle, in pixels.
    pub y: u32,
    /// Width of the crop rectangle, in pixels.
    pub width: u32,
    /// Height of the crop rectangle, in pixels.
    pub height: u32,
}

/// A pixel-space sub-cell offset for a kitty `a=p`/`a=T` placement's `X=`/
/// `Y=` control keys.
///
/// Shifts the drawing origin within the placement's top-left cell by this
/// many PIXELS (must be `< cell_pixel_width`/`< cell_pixel_height` — the
/// resolving handler clamps this). Kitty-only; iTerm2 and Sixel have no
/// equivalent control key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubCellOffset {
    /// Horizontal pixel offset within the top-left cell (`X=`).
    pub x: u32,
    /// Vertical pixel offset within the top-left cell (`Y=`).
    pub y: u32,
}

/// A reference to a portion of an image within a single cell.
///
/// Each cell in the image's rectangular footprint carries one of these,
/// identifying which image it belongs to and which cell-sized tile within
/// that image it represents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImagePlacement {
    /// The image ID this placement refers to (key into `ImageStore`).
    pub image_id: u64,

    /// Column index of this cell within the image grid (0-indexed from the
    /// image's left edge).
    pub col_in_image: usize,

    /// Row index of this cell within the image grid (0-indexed from the
    /// image's top edge).
    pub row_in_image: usize,

    /// Which protocol placed this image.
    pub protocol: ImageProtocol,

    /// Kitty image number (`i=`), if any.
    pub image_number: Option<u32>,

    /// Kitty placement ID (`p=`), if any.
    pub placement_id: Option<u32>,

    /// Z-index for layering (Kitty `z=`).  Default 0.
    pub z_index: i32,

    /// Source-crop rectangle (kitty `a=p` `x/y/w/h`); `None` = full image.
    pub source_crop: Option<SourceCrop>,

    /// Unique identity of the on-screen PLACEMENT this cell belongs to,
    /// minted via `next_placement_instance_id()`.
    ///
    /// Distinct from `image_id` (which identifies the pixel data, and may
    /// be shared by many coexisting placements) and from `placement_id`
    /// (the protocol-level `p=` value, which is often `0`/unspecified for
    /// multiple independent placements). The renderer buckets cells by
    /// this field, not `image_id`, so two placements of the same image
    /// never merge into one oversized quad.
    pub placement_instance: u64,

    /// Sub-cell pixel offset (kitty `a=p`/`a=T` `X=`/`Y=`);
    /// `None` = no offset (draw at the cell's exact top-left).
    pub subcell_offset: Option<SubCellOffset>,
}

/// Central storage for all inline images in a buffer.
///
/// Images are inserted here when received from the PTY, and removed when
/// no cell references them any longer. Front eviction of scrollback does not
/// scan cells to decide that: each image carries a stamp horizon (see
/// [`ImageStore::stamp_row`]) and [`ImageStore::evict_below`] releases the
/// images whose horizon has been evicted.
#[derive(Debug, Clone)]
pub struct ImageStore {
    images: HashMap<u64, InlineImage>,

    /// Byte budget for animation frames 2..N across every stored image.
    /// Defaults to [`KITTY_IMAGE_ANIM_QUOTA_BYTES`].
    animation_pool_cap: usize,

    /// Every stored image that has a kitty image *number* (`I=`), as that
    /// number and the order in which the number was assigned. The reverse of
    /// `by_number`.
    number_of: HashMap<u64, (u32, u64)>,

    /// For each kitty image number, the images that carry it, keyed by the
    /// order the number was assigned (oldest first). kitty resolves a
    /// by-number reference (`a=p,I=`, `a=f,I=`, `d=n`) to the newest image that
    /// still exists with that number, so the answer is the greatest key here.
    /// The order is a store-wide counter, not the image id: a client-numbered
    /// image takes the smallest id not in use, so ids are reused and do not
    /// follow creation order.
    by_number: HashMap<u32, BTreeMap<u64, u64>>,

    /// The next order handed out by [`Self::associate_number`].
    next_number_order: u64,

    /// Monotonic per-store insertion counter, stamped on each stored image for
    /// LRU age ordering. NOT the protocol image id (which a client may choose
    /// arbitrarily via `i=`), so this is the reliable age proxy.
    next_seq: u64,

    /// Insertion sequence per image id (age proxy for LRU eviction).
    seq: HashMap<u64, u64>,

    /// Ids known to be referenced by an on-screen placement, updated by
    /// `retain_referenced` (the picker also treats any image with a stamp
    /// horizon as placed). Eviction prefers images NOT in this set
    /// (placement-less first). May be slightly stale between refreshes —
    /// acceptable for a DoS-guard quota.
    placed: HashSet<u64>,

    /// Ids whose image DATA must survive scrollback trimming even with zero
    /// cell references. These are Kitty graphics protocol images: the spec
    /// keeps transmitted image data addressable by `id`/number (for a later
    /// `a=p` put, or after a lowercase placement-only delete) until an
    /// explicit uppercase free/delete or quota eviction. Sixel/iTerm2 images
    /// are NOT in this set — they have no id/number addressing or delete
    /// protocol, so they are correctly garbage-collected on scroll-out.
    ///
    /// Data lifetime is therefore controlled by explicit free/delete and the
    /// quota-LRU path (`enforce_quota_*`), NOT by scrollback trimming, for
    /// ids in this set.
    protocol_retained: HashSet<u64>,

    /// Per-image *stamp horizon*: the greatest logical
    /// [`RowNumber`] on which a cell of the image has been stamped (or has
    /// since been moved to). Every cell of the image lies on a row at or below
    /// its horizon, so once front eviction has removed every row up to and
    /// including the horizon, no cell of the image can remain. This is what
    /// lets eviction decide image reachability without scanning the cells.
    ///
    /// Maintained by [`Self::stamp_row`] (the buffer calls it wherever it
    /// stamps or moves image cells down) and consumed by
    /// [`Self::evict_below`]. Only images present in the store carry an entry.
    horizon: HashMap<u64, RowNumber>,

    /// The same horizons ordered by `(horizon, id)`, so [`Self::evict_below`]
    /// pops exactly the images whose horizon fell below the new base in
    /// O(popped) without scanning the rest. Always the exact mirror of
    /// `horizon`.
    by_horizon: BTreeSet<(RowNumber, u64)>,
}

impl Default for ImageStore {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageStore {
    /// Create an empty image store.
    #[must_use]
    pub fn new() -> Self {
        Self {
            images: HashMap::new(),
            animation_pool_cap: KITTY_IMAGE_ANIM_QUOTA_BYTES,
            number_of: HashMap::new(),
            by_number: HashMap::new(),
            next_number_order: 0,
            next_seq: 0,
            seq: HashMap::new(),
            placed: HashSet::new(),
            protocol_retained: HashSet::new(),
            horizon: HashMap::new(),
            by_horizon: BTreeSet::new(),
        }
    }

    /// Insert an image.  If an image with the same ID already exists, it is
    /// replaced.
    ///
    /// This is the non-protocol-retained path: the image's data is eligible
    /// for garbage collection on scroll-out once no cell references it (see
    /// [`Self::retain_referenced`]). Use it for Sixel/iTerm2 images, which
    /// have no id/number addressing or delete protocol. Kitty images must
    /// use [`Self::insert_protocol_retained`] so their data survives
    /// scroll-out per the graphics protocol.
    ///
    /// After inserting, enforces the kitty graphics base storage quota
    /// (`KITTY_IMAGE_BASE_QUOTA_BYTES`), evicting the least-recently-inserted,
    /// placement-less image(s) as needed until the store is back under it (or
    /// only one image remains — a single over-quota image is never evicted to
    /// zero). Animation frames are not part of this: they have their own
    /// refuse-don't-evict pool.
    pub fn insert(&mut self, image: InlineImage) {
        let id = image.id;
        self.insert_inner(image);
        // A non-retained (re)insert of an id clears any prior retention: the
        // latest transmit's provenance wins.
        self.protocol_retained.remove(&id);
    }

    /// Insert a Kitty graphics protocol image whose DATA must survive
    /// scrollback trimming even with zero cell references.
    ///
    /// The Kitty spec keeps transmitted image data addressable by `id`/number
    /// (for a later `a=p` put, or after a lowercase placement-only delete)
    /// until an explicit uppercase free/delete or quota eviction — it is NOT
    /// released merely because the placement scrolled off the end of
    /// scrollback. Data lifetime is instead controlled by explicit
    /// free/delete and the quota-LRU path. See [`Self::retain_referenced`].
    ///
    /// Enforces the storage quota after inserting, exactly like
    /// [`Self::insert`].
    pub fn insert_protocol_retained(&mut self, image: InlineImage) {
        let id = image.id;
        self.insert_inner(image);
        self.protocol_retained.insert(id);
    }

    /// Shared insert body: store the image, stamp its LRU sequence, and
    /// enforce the quota (protecting the just-inserted id).
    fn insert_inner(&mut self, image: InlineImage) {
        let id = image.id;
        self.images.insert(id, image);
        // Stamp/refresh the insertion sequence (a replace refreshes age — the
        // image was just (re)transmitted, so it is "newest").
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.seq.insert(id, seq);
        // Protect the just-inserted image from immediate eviction: it is
        // still "unplaced" until the caller (`Buffer::place_image`) stamps
        // its cells, and the victim picker prefers unplaced images. Without
        // this, a store already full of placed images could evict `id`
        // before its cells exist, leaving them pointing at missing data.
        self.enforce_quota_protecting(Some(id));
    }

    /// Enforce the real kitty graphics base storage quota, never evicting
    /// `protected_id` (the just-inserted image) while any other image is
    /// available as a victim.
    fn enforce_quota_protecting(&mut self, protected_id: Option<u64>) {
        self.enforce_base_quota(KITTY_IMAGE_BASE_QUOTA_BYTES, protected_id);
    }

    /// Evict images until the base (root-frame) byte total is at or under
    /// `base_cap`, or only one image remains in the store.
    ///
    /// Animation frames are deliberately not counted: evicting an unrelated
    /// image to make room for frame data would delete data the client never
    /// asked to lose. Frames are admitted or refused up front instead
    /// ([`Self::admits_animation_change`]).
    ///
    /// Eviction order: images NOT known to be currently placed (see
    /// `placed`) are preferred over placed ones, and among those the ones
    /// the client marked transient go first (see [`EvictionTier`]); within a
    /// tier, the oldest insertion (`seq`) is evicted first. The just-inserted
    /// image (`protected_id`) is never a candidate, even when it is transient
    /// and so would otherwise rank first; the "never evict to zero" floor
    /// below keeps the store from emptying.
    fn enforce_base_quota(&mut self, base_cap: usize, protected_id: Option<u64>) {
        let mut base_bytes: usize = 0;
        for image in self.images.values() {
            base_bytes = base_bytes.saturating_add(image.pixels.len());
        }

        while base_bytes > base_cap && self.images.len() > 1 {
            let Some(victim) = self.pick_eviction_victim(protected_id) else {
                break;
            };

            if let Some(removed) = self.images.remove(&victim) {
                base_bytes = base_bytes.saturating_sub(removed.pixels.len());
            }
            self.seq.remove(&victim);
            self.placed.remove(&victim);
            self.protocol_retained.remove(&victim);
            self.forget_horizon(victim);
            self.forget_number(victim);
        }
    }

    /// The animation-frame byte budget (frames 2..N, all images together).
    #[must_use]
    pub const fn animation_pool_cap(&self) -> usize {
        self.animation_pool_cap
    }

    /// Replace the animation-frame byte budget. Nothing is evicted or dropped
    /// if the new budget is already exceeded; only later growth is refused.
    pub const fn set_animation_pool_cap(&mut self, cap: usize) {
        self.animation_pool_cap = cap;
    }

    /// Bytes of animation frame data (frames 2..N) held by every stored image.
    #[must_use]
    pub fn animation_bytes(&self) -> usize {
        self.images.values().fold(0usize, |total, image| {
            total.saturating_add(image.animation_bytes())
        })
    }

    /// Whether storing `image` in place of the stored image with the same id
    /// keeps the animation pool within its budget.
    ///
    /// A change that does not grow the pool is always admitted, even when the
    /// pool is already over budget (a smaller budget set later must not make
    /// a harmless edit fail). A change that grows it is admitted only if the
    /// grown total fits. An id with no stored image is treated as having no
    /// frames yet.
    #[must_use]
    pub fn admits_animation_change(&self, image: &InlineImage) -> bool {
        let current = self.animation_bytes();
        let stored = self
            .images
            .get(&image.id)
            .map_or(0, InlineImage::animation_bytes);
        let projected = current
            .saturating_sub(stored)
            .saturating_add(image.animation_bytes());
        projected <= self.animation_pool_cap || projected <= current
    }

    /// Replace the stored image that has `image.id` with `image`, in place.
    ///
    /// Unlike [`Self::insert_protocol_retained`] this neither refreshes the
    /// image's age nor runs any eviction: it is for edits (animation control,
    /// frame edits, frame deletion) whose caller has already checked
    /// [`Self::admits_animation_change`]. Returns `false`, storing nothing, if
    /// no image with that id is stored.
    pub fn replace_image(&mut self, image: InlineImage) -> bool {
        let Some(slot) = self.images.get_mut(&image.id) else {
            return false;
        };
        *slot = image;
        true
    }

    /// Choose the eviction victim by [`EvictionTier`] (unplaced transient,
    /// then other unplaced, then placed), oldest (lowest `seq`) first within
    /// a tier. `protected_id` (the
    /// just-inserted image) is skipped while any other image is available.
    /// Returns `None` only if the store is empty or every remaining image is
    /// the protected one.
    fn pick_eviction_victim(&self, protected_id: Option<u64>) -> Option<u64> {
        self.images
            .iter()
            .filter(|(id, _)| protected_id != Some(**id))
            .min_by_key(|(id, image)| {
                // `horizon` is kept current by the buffer as cells are
                // stamped, so an image with a horizon is (or recently was)
                // on screen; `placed` is the whole-store refresh's view.
                let is_placed = self.placed.contains(id) || self.horizon.contains_key(id);
                let tier = match (is_placed, image.usage_hint) {
                    (false, ImageUsageHint::Transient) => EvictionTier::UnplacedTransient,
                    (false, ImageUsageHint::Persistent) => EvictionTier::Unplaced,
                    (true, _) => EvictionTier::Placed,
                };
                let age = self.seq.get(id).copied().unwrap_or(0);
                (tier, age)
            })
            .map(|(id, _)| *id)
    }

    /// Look up an image by ID.
    #[must_use]
    pub fn get(&self, id: u64) -> Option<&InlineImage> {
        self.images.get(&id)
    }

    /// Remove an image by ID.  Returns the removed image, if any.
    ///
    /// This is the explicit-free path (e.g. Kitty uppercase `d=I`/`d=N`
    /// delete): it releases the image data and clears its protocol-retention,
    /// which is the sanctioned way a retained Kitty image's data is freed.
    pub fn remove(&mut self, id: u64) -> Option<InlineImage> {
        let removed = self.images.remove(&id);
        if removed.is_some() {
            self.forget_number(id);
            self.seq.remove(&id);
            self.placed.remove(&id);
            self.protocol_retained.remove(&id);
            self.forget_horizon(id);
        }
        removed
    }

    /// Record that image `id` is now the newest image with number `number`.
    /// Call this when an image is transmitted with an `I=` key.
    ///
    /// Older images with the same number keep theirs: removing the newest one
    /// makes the next newest reachable again. An image has one number, so a
    /// second association of `id` replaces its first. The image need not be
    /// stored yet, but an id with no stored image is never resolved.
    pub fn associate_number(&mut self, number: u32, id: u64) {
        self.forget_number(id);
        let order = self.next_number_order;
        self.next_number_order = self.next_number_order.wrapping_add(1);
        self.number_of.insert(id, (number, order));
        self.by_number.entry(number).or_default().insert(order, id);
    }

    /// Resolve a kitty image number (`I=`) to the id of the newest image that
    /// still exists with that number: the one whose number was assigned last
    /// among the stored images that carry it.
    #[must_use]
    pub fn newest_id_for_number(&self, number: u32) -> Option<u64> {
        self.by_number
            .get(&number)?
            .values()
            .rev()
            .copied()
            .find(|id| self.images.contains_key(id))
    }

    /// Drop image `id`'s number, if it has one, from both number indexes.
    fn forget_number(&mut self, id: u64) {
        let Some((number, order)) = self.number_of.remove(&id) else {
            return;
        };
        if let Some(ids) = self.by_number.get_mut(&number) {
            ids.remove(&order);
            if ids.is_empty() {
                self.by_number.remove(&number);
            }
        }
    }

    /// The smallest positive `u32` that is not the key of a stored image.
    ///
    /// This is the id the terminal assigns to a kitty image the client
    /// numbered with `I=` but gave no `i=`: kitty hands out the smallest id not
    /// currently in use, so ids freed by a delete are reused and the echoed
    /// `i=` is always a valid client id. Keys at or above
    /// [`FIRST_AUTO_IMAGE_ID`] are not client ids and are ignored.
    ///
    /// Cost is bounded by the number of stored images (quota-limited), never by
    /// a client-supplied number. Returns `None` only if every `u32` id is in
    /// use, which the storage quota makes unreachable.
    #[must_use]
    pub fn smallest_free_client_id(&self) -> Option<u32> {
        let mut used: Vec<u32> = self
            .images
            .keys()
            .filter_map(|&key| u32::value_from(key).ok())
            .collect();
        used.sort_unstable();

        let mut candidate: u32 = 1;
        for key in used {
            match key.cmp(&candidate) {
                std::cmp::Ordering::Less => {}
                std::cmp::Ordering::Equal => candidate = candidate.checked_add(1)?,
                std::cmp::Ordering::Greater => break,
            }
        }
        Some(candidate)
    }

    /// Returns `true` if the store contains an image with the given ID.
    #[must_use]
    pub fn contains(&self, id: u64) -> bool {
        self.images.contains_key(&id)
    }

    /// Number of images currently stored.
    #[must_use]
    pub fn len(&self) -> usize {
        self.images.len()
    }

    /// Returns `true` if no images are stored.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    /// Update placement knowledge from a whole-store scan of the cells,
    /// garbage-collecting only images whose lifetime is tied to their cells.
    ///
    /// This is the O(all cells) reachability pass. Front eviction does **not**
    /// use it (that is [`Self::evict_below`], O(images released)); the buffer
    /// calls it after a reflow, which rewrites every row anyway. For each
    /// stored image:
    /// - **Protocol-retained (Kitty)** images are KEPT even with zero cell
    ///   references. The Kitty graphics protocol keeps transmitted image data
    ///   addressable by `id`/number (for a later `a=p` put, or after a
    ///   lowercase placement-only delete) until an explicit uppercase
    ///   free/delete ([`Self::remove`]) or quota eviction. Scrollback
    ///   trimming must not silently free it.
    /// - **Non-retained (Sixel/iTerm2)** images are GC'd once no cell
    ///   references them — they have no id/number addressing or delete
    ///   protocol, so a scrolled-off image is genuinely unreachable.
    ///
    /// The `placed` set is updated to reflect only truly-referenced images
    /// (independent of retention), so the quota-LRU picker still prefers
    /// evicting placement-less images first — matching the spec's "images
    /// without placements are evicted first" under quota pressure.
    pub fn retain_referenced<'a, I>(&mut self, rows: I)
    where
        I: Iterator<Item = &'a [crate::cell::Cell]>,
    {
        if self.images.is_empty() {
            return;
        }

        let mut referenced: HashSet<u64> = HashSet::with_capacity(self.images.len());

        for cells in rows {
            for cell in cells {
                if let Some(placement) = cell.image_placement() {
                    referenced.insert(placement.image_id);
                }
            }
        }

        // `placed` tracks genuine on-screen references only (drives quota
        // eviction preference), regardless of protocol retention.
        self.placed.clone_from(&referenced);

        // Keep an image if a cell references it OR its data is protocol-
        // retained (Kitty). Only cell-owned (Sixel/iTerm2) images without a
        // reference are dropped here.
        self.images
            .retain(|id, _| referenced.contains(id) || self.protocol_retained.contains(id));
        let numbered_gone: Vec<u64> = self
            .number_of
            .keys()
            .copied()
            .filter(|id| !self.images.contains_key(id))
            .collect();
        for id in numbered_gone {
            self.forget_number(id);
        }
        self.seq.retain(|id, _| self.images.contains_key(id));
        self.placed.retain(|id| self.images.contains_key(id));
        self.protocol_retained
            .retain(|id| self.images.contains_key(id));
        self.horizon.retain(|id, _| self.images.contains_key(id));
        self.by_horizon
            .retain(|(_, id)| self.images.contains_key(id));
    }

    /// Record that a cell of image `image_id` now sits on logical row `row`,
    /// raising the image's stamp horizon to `row` if it is higher.
    ///
    /// The buffer calls this wherever it stamps an image cell or moves image
    /// cells to a higher row. A horizon never decreases here (it is the
    /// greatest row ever occupied, a safe upper bound on where cells can be);
    /// [`Self::rebuild_horizons`] is the one place it is recomputed. An id with
    /// no image in the store is ignored: there is nothing to keep alive.
    ///
    /// O(1) when the horizon already covers `row`, O(log images) otherwise.
    pub fn stamp_row(&mut self, image_id: u64, row: RowNumber) {
        if !self.images.contains_key(&image_id) {
            return;
        }
        match self.horizon.get_mut(&image_id) {
            Some(current) if *current >= row => {}
            Some(current) => {
                self.by_horizon.remove(&(*current, image_id));
                *current = row;
                self.by_horizon.insert((row, image_id));
            }
            None => {
                self.horizon.insert(image_id, row);
                self.by_horizon.insert((row, image_id));
            }
        }
    }

    /// `true` if image `id`'s data is protocol-retained (a Kitty image): it
    /// outlives scrollback trimming and is freed only by an explicit delete or
    /// quota eviction. Cell-owned (Sixel/iTerm2) images return `false`.
    #[must_use]
    pub fn is_protocol_retained(&self, id: u64) -> bool {
        self.protocol_retained.contains(&id)
    }

    /// Remove image `id` if it is cell-owned (not protocol-retained), for the
    /// caller that has just cleared every cell referencing it. A Kitty image is
    /// left alone: its data stays addressable without any cell. Returns the
    /// removed image, if any.
    pub fn remove_cell_owned(&mut self, id: u64) -> Option<InlineImage> {
        if self.protocol_retained.contains(&id) {
            return None;
        }
        self.remove(id)
    }

    /// `true` if some image's stamp horizon lies in `[first, end)`.
    ///
    /// O(log images): answers "could a cell move above its image's horizon?"
    /// for a shift of the rows `[first, end]`, without looking at a cell. An
    /// image with a cell in the shifted rows has a horizon of at least `first`;
    /// one whose horizon already reaches `end` cannot be exceeded.
    #[must_use]
    pub fn has_horizon_in(&self, first: RowNumber, end: RowNumber) -> bool {
        first < end
            && self
                .by_horizon
                .range((first, u64::MIN)..(end, u64::MIN))
                .next()
                .is_some()
    }

    /// The stamp horizon of image `id`, if it has one. See [`Self::stamp_row`].
    #[must_use]
    pub fn horizon_of(&self, id: u64) -> Option<RowNumber> {
        self.horizon.get(&id).copied()
    }

    /// Replace every stamp horizon with the one implied by `stamps` (pairs of
    /// image id and the greatest row a cell of it occupies). For use after an
    /// operation that renumbers every row (reflow), where the old horizons no
    /// longer describe the new numbering.
    pub fn rebuild_horizons(&mut self, stamps: impl IntoIterator<Item = (u64, RowNumber)>) {
        self.horizon.clear();
        self.by_horizon.clear();
        for (id, row) in stamps {
            self.stamp_row(id, row);
        }
    }

    /// Front eviction has advanced the buffer's base row number to `base`:
    /// release every image whose stamp horizon is below it.
    ///
    /// Such an image has no cell on any retained row. Non-retained
    /// (Sixel/iTerm2) images are removed from the store; protocol-retained
    /// (Kitty) images keep their data (see `protocol_retained`) and merely stop
    /// counting as placed. Returns the number of images removed from the store.
    ///
    /// O(images released), independent of how many remain: the ordered
    /// horizon index yields exactly the released ones. Does nothing (O(1))
    /// when no image has a horizon.
    pub fn evict_below(&mut self, base: RowNumber) -> usize {
        let mut removed = 0usize;
        while let Some(&(horizon, id)) = self.by_horizon.first() {
            if horizon >= base {
                break;
            }
            self.by_horizon.pop_first();
            self.horizon.remove(&id);
            self.placed.remove(&id);
            if self.protocol_retained.contains(&id) {
                continue;
            }
            if self.images.remove(&id).is_some() {
                removed += 1;
                self.forget_number(id);
                self.seq.remove(&id);
            }
        }
        removed
    }

    /// Drop `id`'s horizon entry from both indexes.
    fn forget_horizon(&mut self, id: u64) {
        if let Some(horizon) = self.horizon.remove(&id) {
            self.by_horizon.remove(&(horizon, id));
        }
    }

    /// Iterate over all images.
    pub fn iter(&self) -> impl Iterator<Item = (&u64, &InlineImage)> {
        self.images.iter()
    }

    /// Remove all stored images.
    pub fn clear(&mut self) {
        self.images.clear();
        self.number_of.clear();
        self.by_number.clear();
        self.next_number_order = 0;
        self.seq.clear();
        self.placed.clear();
        self.protocol_retained.clear();
        self.horizon.clear();
        self.by_horizon.clear();
        self.next_seq = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_image(id: u64, cols: usize, rows: usize) -> InlineImage {
        let pixels = vec![0u8; cols * rows * 4];
        InlineImage {
            id,
            pixels: Arc::new(pixels),
            pixel_format: ImagePixelFormat::Rgba8,
            width_px: u32::try_from(cols * 8).unwrap(),
            height_px: u32::try_from(rows * 16).unwrap(),
            frames: Vec::new(),
            root_gap_ms: 0,
            animation: AnimationControl::default(),
            usage_hint: ImageUsageHint::Persistent,
        }
    }

    /// Build an image whose root-frame `pixels` buffer is exactly
    /// `byte_len` bytes, for precisely controlling the base-pool byte
    /// accounting exercised by quota/eviction tests.
    fn make_test_image_with_pixel_bytes(id: u64, byte_len: usize) -> InlineImage {
        let mut img = make_test_image(id, 1, 1);
        img.pixels = Arc::new(vec![0u8; byte_len]);
        img
    }

    /// Build an animated image with a root frame of `base_bytes` and a
    /// single additional frame of `frame_bytes`, for precisely controlling
    /// the base-pool vs. anim-pool byte accounting exercised by
    /// quota/eviction tests.
    fn make_test_image_with_frame(id: u64, base_bytes: usize, frame_bytes: usize) -> InlineImage {
        let mut img = make_test_image_with_pixel_bytes(id, base_bytes);
        img.frames.push(ImageFrame {
            pixels: Arc::new(vec![0u8; frame_bytes]),
            gap_ms: 0,
            usage_hint: ImageUsageHint::Persistent,
        });
        img
    }

    #[test]
    fn test_image_store_insert_and_get() {
        let mut store = ImageStore::new();
        assert!(store.is_empty());

        let img = make_test_image(1, 10, 5);
        store.insert(img);

        assert_eq!(store.len(), 1);
        assert!(!store.is_empty());
        assert!(store.contains(1));
        assert!(!store.contains(2));

        let retrieved = store.get(1).unwrap();
        assert_eq!(retrieved.id, 1);
        assert_eq!(retrieved.width_px, 80);
        assert_eq!(retrieved.height_px, 80);
    }

    #[test]
    fn test_image_store_remove() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 10, 5));
        store.insert(make_test_image(2, 20, 10));

        assert_eq!(store.len(), 2);

        let removed = store.remove(1).unwrap();
        assert_eq!(removed.id, 1);
        assert_eq!(store.len(), 1);
        assert!(!store.contains(1));
        assert!(store.contains(2));
    }

    #[test]
    fn test_image_store_replace() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 10, 5));

        // Insert again with same ID but different dimensions
        store.insert(make_test_image(1, 20, 10));
        assert_eq!(store.len(), 1);

        let img = store.get(1).unwrap();
        assert_eq!(img.width_px, 160);
        assert_eq!(img.height_px, 160);
    }

    #[test]
    fn test_image_store_clear() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 10, 5));
        store.insert(make_test_image(2, 20, 10));

        store.clear();
        assert!(store.is_empty());
        assert_eq!(store.len(), 0);
    }

    #[test]
    fn test_next_image_id_monotonic() {
        let id1 = next_image_id();
        let id2 = next_image_id();
        let id3 = next_image_id();

        assert!(id2 > id1);
        assert!(id3 > id2);
    }

    #[test]
    fn counter_ids_are_above_every_kitty_client_id() {
        assert!(next_image_id() >= FIRST_AUTO_IMAGE_ID);
        assert!(FIRST_AUTO_IMAGE_ID > u64::from(u32::MAX));
    }

    #[test]
    fn smallest_free_client_id_of_an_empty_store_is_one() {
        assert_eq!(ImageStore::new().smallest_free_client_id(), Some(1));
    }

    #[test]
    fn smallest_free_client_id_fills_gaps_and_reuses_freed_ids() {
        let mut store = ImageStore::new();
        for id in [4, 1, 2] {
            store.insert_protocol_retained(make_test_image(id, 1, 1));
        }
        assert_eq!(store.smallest_free_client_id(), Some(3));

        store.insert_protocol_retained(make_test_image(3, 1, 1));
        assert_eq!(store.smallest_free_client_id(), Some(5));

        store.remove(1);
        assert_eq!(store.smallest_free_client_id(), Some(1));
    }

    #[test]
    fn smallest_free_client_id_ignores_counter_ids() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(FIRST_AUTO_IMAGE_ID, 1, 1));
        store.insert(make_test_image(FIRST_AUTO_IMAGE_ID + 1, 1, 1));
        assert_eq!(store.smallest_free_client_id(), Some(1));
    }

    #[test]
    fn smallest_free_client_id_at_the_top_of_the_range() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(u64::from(u32::MAX), 1, 1));
        assert_eq!(store.smallest_free_client_id(), Some(1));

        store.insert(make_test_image(1, 1, 1));
        assert_eq!(store.smallest_free_client_id(), Some(2));
    }

    #[test]
    fn test_image_placement_equality() {
        let p1 = ImagePlacement {
            image_id: 1,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };
        let p2 = ImagePlacement {
            image_id: 1,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };
        let p3 = ImagePlacement {
            image_id: 1,
            col_in_image: 1,
            row_in_image: 0,
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };

        assert_eq!(p1, p2);
        assert_ne!(p1, p3);
    }

    #[test]
    fn image_placement_with_source_crop_round_trips_via_equality() {
        let cropped = SourceCrop {
            x: 25,
            y: 25,
            width: 50,
            height: 50,
        };
        let p1 = ImagePlacement {
            image_id: 1,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: Some(cropped),
            placement_instance: 1,
            subcell_offset: None,
        };
        let p2 = ImagePlacement {
            image_id: 1,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: Some(cropped),
            placement_instance: 1,
            subcell_offset: None,
        };
        let p3 = ImagePlacement {
            image_id: 1,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };

        assert_eq!(p1, p2, "identical source_crop values must compare equal");
        assert_eq!(p1.source_crop, Some(cropped));
        assert_ne!(
            p1, p3,
            "Some(crop) vs None source_crop must not compare equal"
        );
    }

    #[test]
    fn test_inline_image_arc_sharing() {
        let img = make_test_image(1, 10, 5);
        let pixels_clone = Arc::clone(&img.pixels);

        // Both point to the same allocation
        assert!(Arc::ptr_eq(&img.pixels, &pixels_clone));
        assert_eq!(Arc::strong_count(&img.pixels), 2);
    }

    // -----------------------------------------------------------------------
    // retain_referenced — garbage-collects images not referenced by any cell
    // -----------------------------------------------------------------------

    #[test]
    fn retain_referenced_keeps_referenced_and_removes_unreferenced() {
        use crate::cell::Cell;
        use freminal_common::buffer_states::format_tag::FormatTag;

        let mut store = ImageStore::new();
        let id1 = next_image_id();
        let id2 = next_image_id();
        store.insert(make_test_image(id1, 2, 2));
        store.insert(make_test_image(id2, 2, 2));
        assert_eq!(store.len(), 2);

        // Build a row of cells: one references id1, the rest are plain text
        let placement_id1 = ImagePlacement {
            image_id: id1,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Sixel,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };
        let image_cell = Cell::image_cell(placement_id1, FormatTag::default());
        let plain_cell = Cell::blank_with_tag(FormatTag::default());
        let row_data: Vec<Cell> = vec![image_cell, plain_cell];

        // retain_referenced with rows that only reference id1
        let rows: Vec<&[Cell]> = vec![row_data.as_slice()];
        store.retain_referenced(rows.into_iter());

        // id1 is referenced → still present; id2 is unreferenced → removed
        assert!(
            store.contains(id1),
            "id1 should be retained (it is referenced)"
        );
        assert!(
            !store.contains(id2),
            "id2 should be removed (not referenced)"
        );
        assert_eq!(store.len(), 1);
    }

    #[test]
    fn retain_referenced_keeps_protocol_retained_kitty_image_without_references() {
        // Kitty image data must survive scroll-out (retain_referenced with
        // no referencing cell) — it stays addressable by id/number for a
        // later a=p put or after a lowercase placement-only delete.
        let mut store = ImageStore::new();
        let kitty_id = next_image_id();
        store.insert_protocol_retained(make_test_image(kitty_id, 2, 2));

        // No rows reference it, but it is protocol-retained.
        store.retain_referenced(std::iter::empty());

        assert!(
            store.contains(kitty_id),
            "protocol-retained Kitty image must survive scroll-out"
        );
    }

    #[test]
    fn retain_referenced_still_gcs_non_retained_sixel_image_without_references() {
        // Sixel/iTerm2 images are cell-owned: with no referencing cell they
        // are genuinely unreachable and must be GC'd on scroll-out.
        let mut store = ImageStore::new();
        let sixel_id = next_image_id();
        store.insert(make_test_image(sixel_id, 2, 2));

        store.retain_referenced(std::iter::empty());

        assert!(
            !store.contains(sixel_id),
            "non-retained (Sixel/iTerm2) image must be GC'd on scroll-out"
        );
    }

    #[test]
    fn explicit_remove_frees_a_protocol_retained_image() {
        // The uppercase Kitty delete path (d=I/d=N) uses `remove`, which must
        // release the data and clear retention.
        let mut store = ImageStore::new();
        let kitty_id = next_image_id();
        store.insert_protocol_retained(make_test_image(kitty_id, 2, 2));
        assert!(store.contains(kitty_id));

        store.remove(kitty_id);

        assert!(!store.contains(kitty_id));
        // After free, a subsequent scroll-out pass keeps it gone (no dangling
        // retention entry resurrects it).
        store.retain_referenced(std::iter::empty());
        assert!(!store.contains(kitty_id));
    }

    #[test]
    fn quota_eviction_still_reclaims_unplaced_protocol_retained_image() {
        // Protocol retention protects against scroll-out GC, NOT against the
        // memory-bounding quota-LRU path: an unplaced Kitty image is still
        // evicted under quota pressure (spec: "images without placements are
        // evicted first").
        let mut store = ImageStore::new();
        store.insert_protocol_retained(make_test_image_with_pixel_bytes(1, 100));
        store.insert_protocol_retained(make_test_image_with_pixel_bytes(2, 100));

        // 200 bytes over a 150-byte cap: one unplaced retained image is
        // evicted, and its retention entry is cleared with it.
        store.enforce_base_quota(150, None);

        assert_eq!(store.len(), 1, "quota must still bound retained images");
    }

    #[test]
    fn non_retained_reinsert_of_retained_id_clears_retention() {
        // A later non-retained insert of the same id (provenance changed to a
        // cell-owned protocol) must make the id GC-eligible again.
        let mut store = ImageStore::new();
        let id = next_image_id();
        store.insert_protocol_retained(make_test_image(id, 2, 2));
        store.insert(make_test_image(id, 2, 2)); // now non-retained

        store.retain_referenced(std::iter::empty());

        assert!(
            !store.contains(id),
            "a non-retained reinsert must clear prior retention"
        );
    }

    #[test]
    fn retain_referenced_with_empty_store_is_noop() {
        use crate::cell::Cell;
        use freminal_common::buffer_states::format_tag::FormatTag;

        let mut store = ImageStore::new();
        let plain_cell = Cell::blank_with_tag(FormatTag::default());
        let row_data: Vec<Cell> = vec![plain_cell];
        let rows: Vec<&[Cell]> = vec![row_data.as_slice()];

        // Should not panic; store remains empty
        store.retain_referenced(rows.into_iter());
        assert!(store.is_empty());
    }

    #[test]
    fn retain_referenced_with_no_rows_removes_all() {
        let mut store = ImageStore::new();
        let id1 = next_image_id();
        store.insert(make_test_image(id1, 2, 2));
        assert_eq!(store.len(), 1);

        // No rows provided → no cells reference anything → all removed
        let rows: Vec<&[crate::cell::Cell]> = vec![];
        store.retain_referenced(rows.into_iter());

        assert!(
            store.is_empty(),
            "all images should be removed when no rows reference them"
        );
    }

    #[test]
    fn retain_referenced_all_images_referenced_keeps_all() {
        use crate::cell::Cell;
        use freminal_common::buffer_states::format_tag::FormatTag;

        let mut store = ImageStore::new();
        let id1 = next_image_id();
        let id2 = next_image_id();
        store.insert(make_test_image(id1, 2, 2));
        store.insert(make_test_image(id2, 2, 2));

        let cell1 = Cell::image_cell(
            ImagePlacement {
                image_id: id1,
                col_in_image: 0,
                row_in_image: 0,
                protocol: ImageProtocol::Sixel,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
            },
            FormatTag::default(),
        );
        let cell2 = Cell::image_cell(
            ImagePlacement {
                image_id: id2,
                col_in_image: 0,
                row_in_image: 0,
                protocol: ImageProtocol::Kitty,
                image_number: None,
                placement_id: None,
                z_index: 0,
                source_crop: None,
                placement_instance: 1,
                subcell_offset: None,
            },
            FormatTag::default(),
        );
        let row_data: Vec<Cell> = vec![cell1, cell2];
        let rows: Vec<&[Cell]> = vec![row_data.as_slice()];
        store.retain_referenced(rows.into_iter());

        assert_eq!(store.len(), 2, "both images should be retained");
        assert!(store.contains(id1));
        assert!(store.contains(id2));
    }

    // -----------------------------------------------------------------------
    // InlineImage animation frame model
    // -----------------------------------------------------------------------

    #[test]
    fn inline_image_with_frames_reports_correct_frame_count_and_is_animated() {
        let mut img = make_test_image(1, 2, 2);
        img.frames.push(ImageFrame {
            pixels: Arc::new(vec![0u8; 16]),
            gap_ms: 100,
            usage_hint: ImageUsageHint::Persistent,
        });
        img.frames.push(ImageFrame {
            pixels: Arc::new(vec![0u8; 16]),
            gap_ms: 100,
            usage_hint: ImageUsageHint::Persistent,
        });

        assert_eq!(img.frame_count(), 3, "root frame + 2 additional frames");
        assert!(img.is_animated());
    }

    #[test]
    fn inline_image_still_image_has_frame_count_one_and_is_not_animated() {
        let img = make_test_image(1, 2, 2);

        assert_eq!(img.frame_count(), 1, "still image is just the root frame");
        assert!(!img.is_animated());
    }

    #[test]
    fn inline_image_clone_shares_frame_pixel_arcs() {
        let mut img = make_test_image(1, 2, 2);
        img.frames.push(ImageFrame {
            pixels: Arc::new(vec![1u8; 16]),
            gap_ms: 50,
            usage_hint: ImageUsageHint::Persistent,
        });

        let cloned = img.clone();

        assert!(
            Arc::ptr_eq(&img.frames[0].pixels, &cloned.frames[0].pixels),
            "cloning InlineImage must share frame pixel Arcs by refcount, not deep copy"
        );
        assert_eq!(Arc::strong_count(&img.frames[0].pixels), 2);
    }

    // -----------------------------------------------------------------------
    // InlineImage animation frame helpers
    // -----------------------------------------------------------------------

    #[test]
    fn animation_control_default_is_stopped_with_infinite_loop() {
        let ctrl = AnimationControl::default();
        assert_eq!(ctrl.run_mode, AnimationRunMode::Stopped);
        assert_eq!(ctrl.loop_count, 1);
        assert_eq!(ctrl.seek, FrameSeek::default());
        assert_eq!(ctrl.deletion, FrameDeletion::default());
        assert_eq!(ctrl.loop_reset_generation, 0);
    }

    #[test]
    fn inline_image_default_animation_state_is_default() {
        let img = make_test_image(1, 2, 2);
        assert_eq!(img.animation, AnimationControl::default());
    }

    #[test]
    fn frame_pixels_root_and_additional_frames() {
        let mut img = make_test_image(1, 2, 2);
        img.frames.push(ImageFrame {
            pixels: Arc::new(vec![1u8; 16]),
            gap_ms: 40,
            usage_hint: ImageUsageHint::Persistent,
        });
        img.frames.push(ImageFrame {
            pixels: Arc::new(vec![2u8; 16]),
            gap_ms: 40,
            usage_hint: ImageUsageHint::Persistent,
        });

        assert!(
            Arc::ptr_eq(
                img.frame_pixels(1).expect("frame 1 (root) should exist"),
                &img.pixels
            ),
            "frame_pixels(1) should return the root pixels"
        );
        assert!(
            Arc::ptr_eq(
                img.frame_pixels(2).expect("frame 2 should exist"),
                &img.frames[0].pixels
            ),
            "frame_pixels(2) should return frames[0]"
        );
        assert!(
            Arc::ptr_eq(
                img.frame_pixels(3).expect("frame 3 should exist"),
                &img.frames[1].pixels
            ),
            "frame_pixels(3) should return frames[1]"
        );
        assert!(
            img.frame_pixels(99).is_none(),
            "frame_pixels(99) should be None for a nonexistent frame"
        );
        assert!(
            img.frame_pixels(0).is_none(),
            "frame_pixels(0) is not a valid 1-based frame number"
        );
    }

    #[test]
    fn frame_byte_len_computes_width_times_height_times_4() {
        let img = make_test_image(1, 4, 3); // width_px = 32, height_px = 48
        assert_eq!(img.frame_byte_len(), 32 * 48 * 4);
    }

    #[test]
    fn bytes_per_pixel_follows_the_pixel_format() {
        assert_eq!(ImagePixelFormat::Rgba8.bytes_per_pixel(), 4);
        assert_eq!(ImagePixelFormat::Indexed8.bytes_per_pixel(), 1);
        assert_eq!(ImagePixelFormat::IndexedAlpha16.bytes_per_pixel(), 2);
        assert_eq!(ImagePixelFormat::default(), ImagePixelFormat::Rgba8);
    }

    #[test]
    fn only_the_palette_index_formats_are_indexed() {
        assert!(!ImagePixelFormat::Rgba8.is_indexed());
        assert!(ImagePixelFormat::Indexed8.is_indexed());
        assert!(ImagePixelFormat::IndexedAlpha16.is_indexed());
    }

    #[test]
    fn frame_byte_len_uses_the_formats_bytes_per_pixel() {
        for (format, bytes_per_pixel) in [
            (ImagePixelFormat::Rgba8, 4),
            (ImagePixelFormat::Indexed8, 1),
            (ImagePixelFormat::IndexedAlpha16, 2),
        ] {
            let mut img = make_test_image(1, 4, 3); // 32 x 48 pixels
            img.pixel_format = format;
            assert_eq!(
                img.frame_byte_len(),
                32 * 48 * bytes_per_pixel,
                "{format:?}"
            );
        }
    }

    #[test]
    fn base_quota_counts_the_stored_bytes_of_indexed_images() {
        // Two indexed images of 100 stored bytes each: the quota sees 200
        // bytes, whatever the pixel format, and evicts the older one.
        let mut store = ImageStore::new();
        for (id, format) in [
            (1, ImagePixelFormat::Indexed8),
            (2, ImagePixelFormat::IndexedAlpha16),
        ] {
            let mut img = make_test_image_with_pixel_bytes(id, 100);
            img.pixel_format = format;
            store.insert(img);
        }

        store.enforce_base_quota(199, None);
        assert!(!store.contains(1), "200 stored bytes exceed a cap of 199");
        assert!(store.contains(2));

        let mut store = ImageStore::new();
        for id in [1, 2] {
            let mut img = make_test_image_with_pixel_bytes(id, 100);
            img.pixel_format = ImagePixelFormat::Indexed8;
            store.insert(img);
        }
        store.enforce_base_quota(200, None);
        assert_eq!(store.len(), 2, "200 stored bytes fit a cap of 200");
    }

    #[test]
    fn push_frame_appends_and_is_visible_via_frame_pixels() {
        let mut img = make_test_image(1, 2, 2);
        assert_eq!(img.frame_count(), 1);

        img.push_frame(Arc::new(vec![9u8; 16]), 40);

        assert_eq!(img.frame_count(), 2);
        assert!(img.is_animated());
        assert_eq!(
            img.frame_pixels(2).expect("frame 2 should exist").as_ref(),
            &vec![9u8; 16]
        );
        assert_eq!(img.frames[0].gap_ms, 40);
    }

    #[test]
    fn set_frame_pixels_edits_root_and_additional_frames() {
        let mut img = make_test_image(1, 2, 2);
        img.push_frame(Arc::new(vec![0u8; 16]), 40);

        assert!(img.set_frame_pixels(1, Arc::new(vec![7u8; 16])));
        assert_eq!(img.pixels.as_ref(), &vec![7u8; 16]);

        assert!(img.set_frame_pixels(2, Arc::new(vec![8u8; 16])));
        assert_eq!(img.frames[0].pixels.as_ref(), &vec![8u8; 16]);

        assert!(
            !img.set_frame_pixels(99, Arc::new(vec![0u8; 16])),
            "editing a nonexistent frame should return false"
        );
    }

    #[test]
    fn set_frame_gap_updates_root_gap_ms_and_frame_gap_ms() {
        let mut img = make_test_image(1, 2, 2);
        img.push_frame(Arc::new(vec![0u8; 16]), 0);

        assert!(img.set_frame_gap(1, 50));
        assert_eq!(img.root_gap_ms, 50);

        assert!(img.set_frame_gap(2, 75));
        assert_eq!(img.frames[0].gap_ms, 75);

        assert!(
            !img.set_frame_gap(99, 10),
            "setting gap on a nonexistent frame should return false"
        );
    }

    // -----------------------------------------------------------------------
    // Kitty image number (`I=`) index
    // -----------------------------------------------------------------------

    #[test]
    fn associate_number_then_resolve_returns_the_id() {
        let mut store = ImageStore::new();
        let id = next_image_id();
        store.insert(make_test_image(id, 2, 2));

        store.associate_number(13, id);

        assert_eq!(store.newest_id_for_number(13), Some(id));
    }

    #[test]
    fn newest_id_for_number_returns_none_for_unknown_number() {
        let store = ImageStore::new();
        assert_eq!(store.newest_id_for_number(999), None);
    }

    #[test]
    fn newest_id_for_number_returns_none_after_image_removed() {
        let mut store = ImageStore::new();
        let id = next_image_id();
        store.insert(make_test_image(id, 2, 2));
        store.associate_number(13, id);
        assert_eq!(store.newest_id_for_number(13), Some(id));

        store.remove(id);

        assert_eq!(
            store.newest_id_for_number(13),
            None,
            "resolving a number whose image was removed should return None"
        );
    }

    #[test]
    fn associate_number_with_newer_image_overrides_older_id() {
        let mut store = ImageStore::new();
        let id1 = next_image_id();
        let id2 = next_image_id();
        store.insert(make_test_image(id1, 2, 2));
        store.insert(make_test_image(id2, 2, 2));

        store.associate_number(5, id1);
        assert_eq!(store.newest_id_for_number(5), Some(id1));

        // A second transmit with the same number always creates a new image
        // and becomes the "newest" — the index must follow it.
        store.associate_number(5, id2);
        assert_eq!(store.newest_id_for_number(5), Some(id2));
    }

    #[test]
    fn removing_the_newest_image_with_a_number_makes_the_older_one_reachable_again() {
        let mut store = ImageStore::new();
        let (older, newer) = (next_image_id(), next_image_id());
        store.insert(make_test_image(older, 2, 2));
        store.associate_number(7, older);
        store.insert(make_test_image(newer, 2, 2));
        store.associate_number(7, newer);
        assert_eq!(store.newest_id_for_number(7), Some(newer));

        store.remove(newer);

        assert_eq!(
            store.newest_id_for_number(7),
            Some(older),
            "the older image with the number is the newest that still exists"
        );
        store.remove(older);
        assert_eq!(store.newest_id_for_number(7), None);
        assert!(store.number_of.is_empty() && store.by_number.is_empty());
    }

    #[test]
    fn newest_follows_the_order_numbers_were_assigned_not_the_image_id() {
        // A client-numbered image takes the smallest free id, so a later image
        // can have a smaller id than an earlier one.
        let mut store = ImageStore::new();
        store.insert(make_test_image(9, 1, 1));
        store.associate_number(5, 9);
        store.insert(make_test_image(2, 1, 1));
        store.associate_number(5, 2);

        assert_eq!(store.newest_id_for_number(5), Some(2));
        store.remove(2);
        assert_eq!(store.newest_id_for_number(5), Some(9));
    }

    #[test]
    fn associating_an_image_again_moves_it_to_its_new_number_only() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 1, 1));
        store.associate_number(5, 1);
        store.associate_number(6, 1);

        assert_eq!(store.newest_id_for_number(5), None);
        assert_eq!(store.newest_id_for_number(6), Some(1));
    }

    #[test]
    fn quota_eviction_leaves_an_older_numbered_image_reachable() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100));
        store.associate_number(3, 1);
        store.insert(make_test_image_with_pixel_bytes(2, 100));
        store.associate_number(3, 2);

        // Evicts the oldest placement-less image first: image 1, the older of
        // the two, which is not the one the number resolves to.
        store.enforce_base_quota(150, None);

        assert_eq!(store.len(), 1);
        assert_eq!(store.newest_id_for_number(3), Some(2));
        assert!(!store.number_of.contains_key(&1));
    }

    #[test]
    fn clear_drops_the_number_index() {
        let mut store = ImageStore::new();
        let id = next_image_id();
        store.insert(make_test_image(id, 2, 2));
        store.associate_number(7, id);
        assert_eq!(store.newest_id_for_number(7), Some(id));

        store.clear();

        assert_eq!(store.newest_id_for_number(7), None);
    }

    #[test]
    fn retain_referenced_drops_number_index_entries_for_removed_images() {
        use crate::cell::Cell;
        use freminal_common::buffer_states::format_tag::FormatTag;

        let mut store = ImageStore::new();
        let id1 = next_image_id();
        let id2 = next_image_id();
        store.insert(make_test_image(id1, 2, 2));
        store.insert(make_test_image(id2, 2, 2));
        store.associate_number(1, id1);
        store.associate_number(2, id2);

        // Only id1 is referenced by a cell; id2 gets garbage-collected.
        let placement = ImagePlacement {
            image_id: id1,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: Some(1),
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };
        let row_data: Vec<Cell> = vec![Cell::image_cell(placement, FormatTag::default())];
        let rows: Vec<&[Cell]> = vec![row_data.as_slice()];
        store.retain_referenced(rows.into_iter());

        assert_eq!(store.newest_id_for_number(1), Some(id1));
        assert_eq!(
            store.newest_id_for_number(2),
            None,
            "number index entry for a GC'd image should be dropped"
        );
    }

    // -----------------------------------------------------------------------
    // Storage quotas + LRU eviction
    // -----------------------------------------------------------------------

    #[test]
    fn enforce_quota_evicts_oldest_first_when_all_unplaced() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100)); // seq 0 (oldest)
        store.insert(make_test_image_with_pixel_bytes(2, 100)); // seq 1
        store.insert(make_test_image_with_pixel_bytes(3, 100)); // seq 2 (newest)
        assert_eq!(store.len(), 3);

        // Cap only allows one image's worth of base bytes; must evict the
        // two oldest first, in age order, and stop at the floor of 1 image.
        store.enforce_base_quota(150, None);

        assert_eq!(store.len(), 1, "should evict down to the floor of 1 image");
        assert!(
            store.contains(3),
            "the newest image (id 3) should survive; older images are evicted first"
        );
        assert!(!store.contains(1));
        assert!(!store.contains(2));
    }

    #[test]
    fn enforce_quota_prefers_evicting_unplaced_over_placed_even_if_older() {
        use crate::cell::Cell;
        use freminal_common::buffer_states::format_tag::FormatTag;

        let mut store = ImageStore::new();
        let id_placed = 1;
        let id_unplaced = 2;

        // id_placed is inserted first (older, seq 0)...
        store.insert(make_test_image_with_pixel_bytes(id_placed, 100));

        // ...and immediately confirmed on-screen via retain_referenced, which
        // marks it `placed`.
        let placement = ImagePlacement {
            image_id: id_placed,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };
        let row_data: Vec<Cell> = vec![Cell::image_cell(placement, FormatTag::default())];
        let rows: Vec<&[Cell]> = vec![row_data.as_slice()];
        store.retain_referenced(rows.into_iter());
        assert!(store.contains(id_placed));

        // id_unplaced is inserted afterward (newer, seq 1) but has not yet
        // been through a retain_referenced pass, so it is NOT in `placed`.
        store.insert(make_test_image_with_pixel_bytes(id_unplaced, 100));

        // Force eviction: total base bytes (200) exceeds the cap (150).
        store.enforce_base_quota(150, None);

        assert_eq!(store.len(), 1);
        assert!(
            store.contains(id_placed),
            "the placed image should be kept even though it is older"
        );
        assert!(
            !store.contains(id_unplaced),
            "the unplaced (newer) image should be evicted first"
        );
    }

    /// Build an image of `byte_len` root bytes that the client marked
    /// transient.
    fn make_transient_image(id: u64, byte_len: usize) -> InlineImage {
        InlineImage {
            usage_hint: ImageUsageHint::Transient,
            ..make_test_image_with_pixel_bytes(id, byte_len)
        }
    }

    /// Record `id` as referenced by an on-screen placement, the way the
    /// whole-store reachability pass does.
    fn mark_placed(store: &mut ImageStore, id: u64) {
        use crate::cell::Cell;
        use freminal_common::buffer_states::format_tag::FormatTag;

        let placement = ImagePlacement {
            image_id: id,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };
        let row_data: Vec<Cell> = vec![Cell::image_cell(placement, FormatTag::default())];
        let rows: Vec<&[Cell]> = vec![row_data.as_slice()];
        store.retain_referenced(rows.into_iter());
    }

    #[test]
    fn enforce_quota_evicts_transient_unplaced_before_an_older_persistent_unplaced() {
        let mut store = ImageStore::new();
        store.insert_protocol_retained(make_test_image_with_pixel_bytes(1, 100)); // oldest
        store.insert_protocol_retained(make_transient_image(2, 100));
        store.insert_protocol_retained(make_test_image_with_pixel_bytes(3, 100)); // newest

        // The cap leaves room for two images, so exactly one is evicted: the
        // transient one, although the persistent image 1 is older.
        store.enforce_base_quota(250, None);

        assert!(!store.contains(2), "the transient image goes first");
        assert!(store.contains(1), "the older persistent image is kept");
        assert!(store.contains(3));
    }

    #[test]
    fn enforce_quota_evicts_oldest_transient_first_among_transient_images() {
        let mut store = ImageStore::new();
        store.insert(make_transient_image(1, 100)); // oldest
        store.insert(make_transient_image(2, 100));
        store.insert(make_test_image_with_pixel_bytes(3, 100));

        store.enforce_base_quota(250, None);

        assert!(!store.contains(1), "the oldest transient image goes first");
        assert!(store.contains(2));
        assert!(store.contains(3));
    }

    #[test]
    fn enforce_quota_does_not_prefer_a_placed_transient_over_an_unplaced_persistent() {
        let mut store = ImageStore::new();
        store.insert(make_transient_image(1, 100));
        mark_placed(&mut store, 1);
        store.insert(make_test_image_with_pixel_bytes(2, 100)); // unplaced, persistent

        store.enforce_base_quota(150, None);

        assert!(
            store.contains(1),
            "a placed image is never evicted ahead of an unplaced one, transient or not"
        );
        assert!(!store.contains(2));
    }

    #[test]
    fn enforce_quota_evicts_a_placed_transient_by_age_among_placed_images() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100)); // older, persistent
        store.insert(make_transient_image(2, 100)); // newer, transient
        store.placed.insert(1);
        store.placed.insert(2);

        store.enforce_base_quota(150, None);

        assert!(
            !store.contains(1),
            "among placed images the hint does not reorder eviction: oldest first"
        );
        assert!(store.contains(2));
    }

    #[test]
    fn enforce_quota_never_evicts_the_protected_image_even_when_transient() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100));
        store.insert(make_transient_image(2, 100));

        store.enforce_base_quota(150, Some(2));

        assert!(
            store.contains(2),
            "the just-inserted transient image is protected"
        );
        assert!(!store.contains(1));
    }

    #[test]
    fn frame_usage_hint_reads_and_writes_the_root_and_later_frames() {
        let mut img = make_test_image(1, 1, 1);
        img.push_frame(Arc::new(vec![0u8; 4]), 40);

        assert_eq!(img.frame_usage_hint(0), None);
        assert_eq!(img.frame_usage_hint(1), Some(ImageUsageHint::Persistent));
        assert_eq!(img.frame_usage_hint(2), Some(ImageUsageHint::Persistent));
        assert_eq!(img.frame_usage_hint(3), None);

        assert!(img.set_frame_usage_hint(1, ImageUsageHint::Transient));
        assert!(img.set_frame_usage_hint(2, ImageUsageHint::Transient));
        assert!(!img.set_frame_usage_hint(0, ImageUsageHint::Transient));
        assert!(!img.set_frame_usage_hint(3, ImageUsageHint::Transient));

        assert_eq!(img.usage_hint, ImageUsageHint::Transient);
        assert_eq!(img.frames[0].usage_hint, ImageUsageHint::Transient);
        assert_eq!(img.frame_usage_hint(2), Some(ImageUsageHint::Transient));
    }

    #[test]
    fn enforce_quota_never_evicts_the_last_remaining_image() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100_000));

        // Wildly over the cap, but only one image exists — must be kept.
        store.enforce_base_quota(10, None);

        assert_eq!(
            store.len(),
            1,
            "a single over-quota image must never be evicted to zero"
        );
        assert!(store.contains(1));
    }

    #[test]
    fn insert_protects_just_inserted_image_from_immediate_eviction() {
        use crate::cell::Cell;
        use freminal_common::buffer_states::format_tag::FormatTag;

        // A tiny quota so any second image forces eviction.
        // We cannot pass caps into `insert`, so use images sized to exceed
        // the real base cap only in aggregate is impractical here; instead we
        // exercise the protection directly via `enforce_base_quota`.
        let mut store = ImageStore::new();

        // id_placed inserted first and marked placed.
        let id_placed = 1;
        store.insert(make_test_image_with_pixel_bytes(id_placed, 100));
        let placement = ImagePlacement {
            image_id: id_placed,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };
        let row_data: Vec<Cell> = vec![Cell::image_cell(placement, FormatTag::default())];
        let rows: Vec<&[Cell]> = vec![row_data.as_slice()];
        store.retain_referenced(rows.into_iter());
        assert!(store.contains(id_placed));

        // id_new inserted second (unplaced, newest). Both images total 200
        // bytes, over a 150-byte cap. Without protection the victim picker
        // prefers the unplaced newest image (id_new) and would evict it,
        // leaving cells with no data. With `protected_id = Some(id_new)` the
        // placed older image is evicted instead.
        let id_new = 2;
        store.insert(make_test_image_with_pixel_bytes(id_new, 100));
        store.enforce_base_quota(150, Some(id_new));

        assert_eq!(store.len(), 1);
        assert!(
            store.contains(id_new),
            "the just-inserted (protected) image must survive eviction"
        );
        assert!(
            !store.contains(id_placed),
            "the older placed image should be evicted to protect the new one"
        );
    }

    #[test]
    fn animation_frame_bytes_never_evict_other_images() {
        let mut store = ImageStore::new();
        store.set_animation_pool_cap(1500);
        // Tiny base pixels, large frames: the combined frame bytes (2000)
        // exceed the pool, but frame data is refused up front, never paid for
        // by evicting an unrelated image.
        store.insert(make_test_image_with_frame(1, 10, 1000));
        store.insert(make_test_image_with_frame(2, 10, 1000));
        store.enforce_base_quota(usize::MAX, None);

        assert_eq!(store.len(), 2, "frame bytes must not evict any image");
        assert!(store.contains(1) && store.contains(2));
    }

    #[test]
    fn deletion_renumber_shifts_down_keeps_equal_and_clamps() {
        let deleted_two = FrameDeletion {
            frame: 2,
            ..FrameDeletion::default()
        };
        // Frame 4 of 5, frame 2 deleted: the old frame 4 is now 3.
        assert_eq!(deleted_two.renumber(4, 4), 3);
        // The deleted number now names the frame that followed it.
        assert_eq!(deleted_two.renumber(2, 4), 2);
        // An earlier frame is unchanged.
        assert_eq!(deleted_two.renumber(1, 4), 1);

        // The last frame deleted: a clock on it clamps to the new last.
        let deleted_last = FrameDeletion {
            frame: 5,
            ..FrameDeletion::default()
        };
        assert_eq!(deleted_last.renumber(5, 4), 4);

        // Never zero, even for a degenerate input.
        let deleted_root = FrameDeletion {
            frame: 1,
            ..FrameDeletion::default()
        };
        assert_eq!(deleted_root.renumber(1, 1), 1);
        assert_eq!(deleted_root.renumber(2, 1), 1);
        assert_eq!(deleted_root.renumber(1, 0), 1);
    }

    /// The `(generation, frame)` pairs of a pending list, oldest first.
    fn pending_pairs(pending: PendingDeletions) -> Vec<(u32, u32)> {
        pending
            .as_slice()
            .iter()
            .map(|deletion| (deletion.generation, deletion.frame))
            .collect()
    }

    #[test]
    fn record_deletion_numbers_each_deletion_and_notes_the_seek_it_followed() {
        let mut control = AnimationControl::default();
        control.record_deletion(3);
        control.seek.generation = 7;
        control.record_deletion(2);

        assert_eq!(
            control.deletion,
            FrameDeletion {
                generation: 2,
                frame: 2,
                seek_generation: 7,
            }
        );
        assert_eq!(
            control.earlier_deletions.first().copied(),
            Some(FrameDeletion {
                generation: 1,
                frame: 3,
                seek_generation: 0,
            })
        );
    }

    #[test]
    fn pending_deletions_is_empty_for_a_clock_that_is_up_to_date() {
        let mut control = AnimationControl::default();
        assert_eq!(
            control.pending_deletions(0).map(pending_pairs),
            Some(vec![])
        );

        control.record_deletion(2);
        assert_eq!(
            control.pending_deletions(1).map(pending_pairs),
            Some(vec![])
        );
    }

    #[test]
    fn pending_deletions_lists_the_unseen_ones_oldest_first() {
        let mut control = AnimationControl::default();
        control.record_deletion(4);
        control.record_deletion(2);
        control.record_deletion(1);

        assert_eq!(
            control.pending_deletions(0).map(pending_pairs),
            Some(vec![(1, 4), (2, 2), (3, 1)])
        );
        assert_eq!(
            control.pending_deletions(1).map(pending_pairs),
            Some(vec![(2, 2), (3, 1)]),
            "a clock that applied the first one only needs the rest"
        );
    }

    #[test]
    fn pending_deletions_covers_exactly_the_window_and_no_more() {
        let mut control = AnimationControl::default();
        for frame in 1..=9 {
            control.record_deletion(frame);
        }

        let in_window = control
            .pending_deletions(1)
            .expect("eight behind is within the window");
        assert_eq!(in_window.as_slice().len(), MAX_PENDING_FRAME_DELETIONS);
        assert_eq!(
            in_window.as_slice().first().map(|d| d.generation),
            Some(2),
            "oldest first"
        );
        assert_eq!(
            control.pending_deletions(0),
            None,
            "nine behind cannot be replayed"
        );
    }

    #[test]
    fn pending_deletions_survives_generation_wraparound() {
        let mut control = AnimationControl::default();
        control.deletion.generation = u32::MAX - 1;
        control.record_deletion(5);
        control.record_deletion(3);

        assert_eq!(control.deletion.generation, 0, "the counter wrapped");
        assert_eq!(
            control.pending_deletions(u32::MAX - 1).map(pending_pairs),
            Some(vec![(u32::MAX, 5), (0, 3)])
        );
    }

    #[test]
    fn pending_deletions_refuses_a_generation_outside_its_history() {
        let mut control = AnimationControl::default();
        control.record_deletion(2);

        // A clock that saw a later generation than this control has (the
        // image was replaced by a fresh one).
        assert_eq!(control.pending_deletions(5), None);

        // A history that was not recorded in sequence is not replayed.
        let mut forged = AnimationControl::default();
        forged.deletion.generation = 3;
        assert_eq!(forged.pending_deletions(0), None);
    }

    #[test]
    fn animation_bytes_counts_only_frames_two_onward() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 777, 100));
        store.insert(make_test_image_with_frame(2, 555, 40));

        assert_eq!(store.animation_bytes(), 140, "root pixels are base bytes");
        assert_eq!(store.get(1).unwrap().animation_bytes(), 100);
    }

    #[test]
    fn animation_pool_admits_a_frame_that_exactly_fills_it() {
        let mut store = ImageStore::new();
        store.set_animation_pool_cap(1000);
        store.insert(make_test_image_with_frame(1, 10, 600));

        let mut grown = store.get(1).unwrap().clone();
        grown.frames.push(ImageFrame {
            pixels: Arc::new(vec![0u8; 400]),
            gap_ms: 0,
            usage_hint: ImageUsageHint::Persistent,
        });

        assert!(
            store.admits_animation_change(&grown),
            "a change that lands exactly on the cap fits"
        );
    }

    #[test]
    fn animation_pool_refuses_growth_one_byte_past_the_cap() {
        let mut store = ImageStore::new();
        store.set_animation_pool_cap(1000);
        store.insert(make_test_image_with_frame(1, 10, 600));

        let mut grown = store.get(1).unwrap().clone();
        grown.frames.push(ImageFrame {
            pixels: Arc::new(vec![0u8; 401]),
            gap_ms: 0,
            usage_hint: ImageUsageHint::Persistent,
        });

        assert!(!store.admits_animation_change(&grown));
    }

    #[test]
    fn animation_pool_counts_every_image_not_just_the_edited_one() {
        let mut store = ImageStore::new();
        store.set_animation_pool_cap(1000);
        store.insert(make_test_image_with_frame(1, 10, 600));
        store.insert(make_test_image_with_frame(2, 10, 300));

        let mut grown = store.get(2).unwrap().clone();
        grown.frames[0].pixels = Arc::new(vec![0u8; 401]);

        assert!(
            !store.admits_animation_change(&grown),
            "600 (image 1) + 401 (image 2) is one byte over 1000"
        );
        grown.frames[0].pixels = Arc::new(vec![0u8; 400]);
        assert!(store.admits_animation_change(&grown));
    }

    #[test]
    fn animation_pool_admits_a_non_growing_change_even_when_over_budget() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 10, 600));
        store.set_animation_pool_cap(100);

        let same_size = store.get(1).unwrap().clone();
        assert!(
            store.admits_animation_change(&same_size),
            "an edit that stores no more than before must not fail"
        );

        let mut smaller = same_size;
        smaller.frames[0].pixels = Arc::new(vec![0u8; 10]);
        assert!(store.admits_animation_change(&smaller));
    }

    #[test]
    fn replace_image_keeps_the_image_without_evicting_anything() {
        let mut store = ImageStore::new();
        store.insert_protocol_retained(make_test_image_with_pixel_bytes(1, 100));
        store.insert_protocol_retained(make_test_image_with_pixel_bytes(2, 100));

        let mut edited = store.get(1).unwrap().clone();
        edited.root_gap_ms = 77;
        assert!(store.replace_image(edited));

        assert_eq!(store.get(1).unwrap().root_gap_ms, 77);
        assert_eq!(store.len(), 2);
        assert!(store.is_protocol_retained(1), "retention is untouched");
    }

    #[test]
    fn replace_image_without_a_stored_image_stores_nothing() {
        let mut store = ImageStore::new();
        assert!(!store.replace_image(make_test_image(9, 1, 1)));
        assert!(store.is_empty());
    }

    #[test]
    fn default_store_has_the_real_animation_pool() {
        assert_eq!(
            ImageStore::default().animation_pool_cap(),
            KITTY_IMAGE_ANIM_QUOTA_BYTES
        );
    }

    #[test]
    fn retain_referenced_updates_placed_set_and_prunes_seq_and_placed_for_removed_images() {
        use crate::cell::Cell;
        use freminal_common::buffer_states::format_tag::FormatTag;

        let mut store = ImageStore::new();
        let id1 = next_image_id();
        let id2 = next_image_id();
        store.insert(make_test_image(id1, 2, 2));
        store.insert(make_test_image(id2, 2, 2));

        // Only id1 is referenced by a cell; id2 is unreferenced and GC'd.
        let placement = ImagePlacement {
            image_id: id1,
            col_in_image: 0,
            row_in_image: 0,
            protocol: ImageProtocol::Kitty,
            image_number: None,
            placement_id: None,
            z_index: 0,
            source_crop: None,
            placement_instance: 1,
            subcell_offset: None,
        };
        let row_data: Vec<Cell> = vec![Cell::image_cell(placement, FormatTag::default())];
        let rows: Vec<&[Cell]> = vec![row_data.as_slice()];
        store.retain_referenced(rows.into_iter());

        assert!(
            store.placed.contains(&id1),
            "id1 is referenced on-screen, so it should be marked placed"
        );
        assert!(
            !store.placed.contains(&id2),
            "id2 was GC'd, so it must not remain in the placed set"
        );
        assert!(
            store.seq.contains_key(&id1),
            "seq entry for a surviving image should remain"
        );
        assert!(
            !store.seq.contains_key(&id2),
            "seq entry for a GC'd image should be pruned"
        );
    }

    #[test]
    fn remove_and_clear_keep_seq_and_placed_and_next_seq_in_sync() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 2, 2));
        store.insert(make_test_image(2, 2, 2));
        assert!(store.seq.contains_key(&1));
        assert!(store.seq.contains_key(&2));

        store.remove(1);
        assert!(
            !store.seq.contains_key(&1),
            "remove() should drop the seq entry for the removed image"
        );
        assert!(
            !store.placed.contains(&1),
            "remove() should drop the placed entry for the removed image"
        );
        assert!(store.seq.contains_key(&2), "unrelated entries must survive");

        store.clear();
        assert!(store.seq.is_empty(), "clear() should empty the seq map");
        assert!(
            store.placed.is_empty(),
            "clear() should empty the placed set"
        );
        assert_eq!(
            store.next_seq, 0,
            "clear() should reset the insertion sequence counter"
        );
    }

    #[test]
    fn normal_insert_under_real_quota_does_not_evict_anything() {
        let mut store = ImageStore::new();
        for i in 0..10u64 {
            // 1 KB each, 10 KB total — far under the real 320 MB quota.
            store.insert(make_test_image_with_pixel_bytes(i, 1024));
        }

        assert_eq!(
            store.len(),
            10,
            "inserts well under the real quota must not trigger eviction"
        );
    }

    // ── Stamp horizons ────────────────────────────────────

    fn row(n: u64) -> RowNumber {
        RowNumber::new(n)
    }

    /// The two horizon indexes agree exactly.
    fn assert_horizon_indexes_agree(store: &ImageStore) {
        assert_eq!(store.horizon.len(), store.by_horizon.len());
        for (&id, &h) in &store.horizon {
            assert!(store.by_horizon.contains(&(h, id)), "id {id}");
        }
    }

    #[test]
    fn stamp_row_records_the_greatest_row() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 1, 1));
        assert_eq!(store.horizon_of(1), None);

        store.stamp_row(1, row(5));
        assert_eq!(store.horizon_of(1), Some(row(5)));
        store.stamp_row(1, row(9));
        assert_eq!(store.horizon_of(1), Some(row(9)));
        store.stamp_row(1, row(3));
        assert_eq!(store.horizon_of(1), Some(row(9)), "never decreases");
        assert_horizon_indexes_agree(&store);
    }

    #[test]
    fn stamp_row_ignores_images_that_are_not_stored() {
        let mut store = ImageStore::new();
        store.stamp_row(42, row(1));
        assert_eq!(store.horizon_of(42), None);
        assert_horizon_indexes_agree(&store);
    }

    #[test]
    fn evict_below_releases_only_images_whose_horizon_is_below_the_base() {
        let mut store = ImageStore::new();
        for id in 1..=3 {
            store.insert(make_test_image(id, 1, 1));
        }
        store.stamp_row(1, row(4));
        store.stamp_row(2, row(10));
        store.stamp_row(3, row(7));

        // Base 5: only image 1 (horizon 4) has no row left.
        assert_eq!(store.evict_below(row(5)), 1);
        assert!(!store.contains(1));
        assert!(store.contains(2) && store.contains(3));
        assert_eq!(store.horizon_of(1), None);

        // A horizon equal to the base is still retained (its row is the
        // oldest retained one).
        assert_eq!(store.evict_below(row(7)), 0);
        assert!(store.contains(3));
        assert_eq!(store.evict_below(row(8)), 1);
        assert!(!store.contains(3));
        assert!(store.contains(2));
        assert_horizon_indexes_agree(&store);
    }

    #[test]
    fn evict_below_keeps_protocol_retained_data_but_drops_the_horizon() {
        let mut store = ImageStore::new();
        store.insert_protocol_retained(make_test_image(1, 1, 1));
        store.stamp_row(1, row(2));
        store.placed.insert(1);

        assert_eq!(store.evict_below(row(10)), 0, "no image removed");
        assert!(store.contains(1), "Kitty data survives scroll-out");
        assert_eq!(store.horizon_of(1), None);
        assert!(!store.placed.contains(&1), "no longer placed");
        assert_horizon_indexes_agree(&store);
    }

    #[test]
    fn evict_below_cleans_every_per_image_index_for_a_removed_image() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 1, 1));
        store.associate_number(7, 1);
        store.stamp_row(1, row(1));

        assert_eq!(store.evict_below(row(2)), 1);
        assert!(store.number_of.is_empty() && store.by_number.is_empty());
        assert!(store.seq.is_empty());
        assert!(store.placed.is_empty());
        assert!(store.horizon.is_empty() && store.by_horizon.is_empty());
    }

    #[test]
    fn evict_below_with_no_horizons_is_a_no_op() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 1, 1));
        assert_eq!(store.evict_below(row(u64::MAX)), 0);
        assert!(store.contains(1), "an unstamped image is never released");
    }

    #[test]
    fn evict_below_pops_in_horizon_order_and_stops_at_the_first_retained() {
        let mut store = ImageStore::new();
        for id in 0..100u64 {
            store.insert(make_test_image(id, 1, 1));
            store.stamp_row(id, row(id));
        }
        assert_eq!(store.evict_below(row(40)), 40);
        assert_eq!(store.len(), 60);
        assert_eq!(store.by_horizon.first().map(|&(h, _)| h), Some(row(40)));
        assert_horizon_indexes_agree(&store);
    }

    #[test]
    fn remove_and_clear_drop_horizons() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 1, 1));
        store.insert(make_test_image(2, 1, 1));
        store.stamp_row(1, row(1));
        store.stamp_row(2, row(2));

        let _ = store.remove(1);
        assert_eq!(store.horizon_of(1), None);
        assert_eq!(store.horizon_of(2), Some(row(2)));
        assert_horizon_indexes_agree(&store);

        store.clear();
        assert!(store.horizon.is_empty() && store.by_horizon.is_empty());
    }

    #[test]
    fn quota_eviction_drops_the_victims_horizon() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100));
        store.insert(make_test_image_with_pixel_bytes(2, 100));
        store.stamp_row(1, row(1));
        store.stamp_row(2, row(2));
        // Cap of 150 bytes: one image must go. Image 2 is protected.
        store.enforce_base_quota(150, Some(2));
        assert!(!store.contains(1));
        assert_eq!(store.horizon_of(1), None);
        assert_eq!(store.horizon_of(2), Some(row(2)));
        assert_horizon_indexes_agree(&store);
    }

    #[test]
    fn an_image_with_a_horizon_counts_as_placed_for_quota_eviction() {
        let mut store = ImageStore::new();
        // Image 1 is older but placed (has a horizon); image 2 is newer and
        // unplaced, so the picker must take 2 first.
        store.insert(make_test_image_with_pixel_bytes(1, 100));
        store.insert(make_test_image_with_pixel_bytes(2, 100));
        store.insert(make_test_image_with_pixel_bytes(3, 100));
        store.stamp_row(1, row(1));
        assert_eq!(store.pick_eviction_victim(Some(3)), Some(2));
    }

    #[test]
    fn retain_referenced_drops_horizons_of_the_images_it_removes() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 1, 1));
        store.insert(make_test_image(2, 1, 1));
        store.stamp_row(1, row(1));
        store.stamp_row(2, row(2));
        store.retain_referenced(std::iter::empty());
        assert_eq!(store.len(), 0);
        assert!(store.horizon.is_empty() && store.by_horizon.is_empty());
    }

    #[test]
    fn rebuild_horizons_replaces_every_horizon() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 1, 1));
        store.insert(make_test_image(2, 1, 1));
        store.stamp_row(1, row(100));
        store.stamp_row(2, row(200));

        store.rebuild_horizons([(1, row(3)), (1, row(5)), (1, row(4)), (9, row(1))]);

        assert_eq!(store.horizon_of(1), Some(row(5)), "greatest stamp wins");
        assert_eq!(
            store.horizon_of(2),
            None,
            "unlisted image loses its horizon"
        );
        assert_eq!(store.horizon_of(9), None, "unknown image is ignored");
        assert_horizon_indexes_agree(&store);
    }
}
