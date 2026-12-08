// Copyright (C) 2024-2026 Fred Clausen
// Use of this source code is governed by an MIT-style
// license that can be found in the LICENSE file or at
// https://opensource.org/licenses/MIT.

//! Storage types for inline images in the terminal buffer.
//!
//! Images are stored centrally in the buffer's `ImageStore` (a `HashMap<u64,
//! InlineImage>`); where they are shown is the placement store's business (see
//! [`crate::placement_store`]). The store holds pixel data only: it never frees
//! an image because of what is on screen, the buffer does that when the last
//! placement of an image goes.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};

use conv2::ValueFrom;
use freminal_common::buffer_states::kitty_graphics::ImageUsageHint;

use crate::placement_store::PlacementsGeneration;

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
    pub pixels: Arc<[u8]>,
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
    pub pixels: Arc<[u8]>,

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
    pub fn frame_pixels(&self, frame_1based: u32) -> Option<&Arc<[u8]>> {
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
    pub fn push_frame(&mut self, pixels: Arc<[u8]>, gap_ms: u32) {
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
    pub fn set_frame_pixels(&mut self, frame_1based: u32, pixels: Arc<[u8]>) -> bool {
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
/// Used to decide whether text writes and erases delete the placement (Sixel
/// and iTerm2, which have no delete command) or leave it alone (Kitty:
/// removed only by `a=d` commands and a clear of the display).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageProtocol {
    /// Sixel — a placement is deleted whole when text or an erase touches a
    /// cell it covers.
    Sixel,
    /// Kitty graphics protocol — placements persist until explicitly deleted.
    Kitty,
    /// iTerm2 inline image — a placement is deleted whole when text or an
    /// erase touches a cell it covers.
    ITerm2,
}

impl ImageProtocol {
    /// Whether text and erases delete a placement of this protocol whole when
    /// they touch a cell it covers: true for sixel and iTerm2, which cannot
    /// be deleted any other way.
    #[must_use]
    pub const fn is_deleted_by_overwrite(self) -> bool {
        !matches!(self, Self::Kitty)
    }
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

/// Central storage for all inline images in a buffer.
///
/// Images are inserted here when received from the PTY, and removed by the
/// buffer when no placement of one is left and the client cannot name it, by an
/// explicit delete, or by quota eviction.
#[derive(Debug, Clone)]
pub struct ImageStore {
    /// Each image is shared: a snapshot and the GUI hold the same `Arc`, so
    /// handing an image out copies a pointer, never its frames. An edit builds
    /// a new image and replaces the entry, so a holder of the old `Arc` keeps
    /// the data it was given.
    images: HashMap<u64, Arc<InlineImage>>,

    /// Byte budget for animation frames 2..N across every stored image.
    /// Defaults to [`KITTY_IMAGE_ANIM_QUOTA_BYTES`].
    animation_pool_cap: usize,

    /// Running total of every stored image's root-frame pixel bytes, the figure
    /// the base quota is enforced against. Kept equal to a recount by every
    /// method that adds, replaces, removes or evicts an image: the store hands
    /// out only shared references to its images, so those methods are the only
    /// way a stored image's pixel sizes can change.
    base_bytes: usize,

    /// Running total of the animation frame bytes (frames 2..N) of every stored
    /// image, the figure the animation pool is checked against. Maintained
    /// exactly like `base_bytes`.
    animation_total: usize,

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

    /// Ids of the images some placement of the owning screen refers to, real or
    /// virtual, as the buffer last reported them (see [`Self::set_placed`]).
    /// Quota eviction takes images outside this set first. It is a snapshot:
    /// the buffer refreshes it, keyed on the placement store's generation,
    /// before the store is next changed, so it is never staler than the last
    /// placement change.
    placed: HashSet<u64>,

    /// The placement-store generation `placed` was computed from, if any.
    placed_for: Option<PlacementsGeneration>,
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
            base_bytes: 0,
            animation_total: 0,
            number_of: HashMap::new(),
            by_number: HashMap::new(),
            next_number_order: 0,
            next_seq: 0,
            seq: HashMap::new(),
            placed: HashSet::new(),
            placed_for: None,
        }
    }

    /// Insert an image.  If an image with the same ID already exists, it is
    /// replaced.
    ///
    /// The store does not decide how long the image lives: the buffer frees it
    /// when no placement of it is left and the client cannot name it, or when
    /// the client deletes it.
    ///
    /// After inserting, enforces the kitty graphics base storage quota
    /// (`KITTY_IMAGE_BASE_QUOTA_BYTES`), evicting the least-recently-inserted,
    /// placement-less image(s) as needed until the store is back under it (or
    /// only one image remains — a single over-quota image is never evicted to
    /// zero). Animation frames are not part of this: they have their own
    /// refuse-don't-evict pool.
    pub fn insert(&mut self, image: InlineImage) {
        let id = image.id;
        self.account_added(&image);
        if let Some(replaced) = self.images.insert(id, Arc::new(image)) {
            self.account_removed(&replaced);
        }
        // Stamp/refresh the insertion sequence (a replace refreshes age — the
        // image was just (re)transmitted, so it is "newest").
        self.stamp_age(id);
        // Protect the just-inserted image from immediate eviction: it is
        // still "unplaced" until the caller (`Buffer::place_image`) records
        // its placement, and the victim picker prefers unplaced images.
        // Without this, a store already full of placed images could evict `id`
        // before its placement exists, leaving it pointing at missing data.
        self.enforce_quota_protecting(Some(id));
    }

    /// Make `id` the newest image for LRU age ordering.
    fn stamp_age(&mut self, id: u64) {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        self.seq.insert(id, seq);
    }

    /// Record that the stored image `id` was used again (a kitty `a=p` of an
    /// image transmitted earlier): it becomes the newest image for LRU age
    /// ordering, and the base quota is enforced with it protected, exactly as
    /// after [`Self::insert`] but without replacing its data. Does nothing if
    /// no image with that id is stored.
    pub fn touch(&mut self, id: u64) {
        if !self.images.contains_key(&id) {
            return;
        }
        self.stamp_age(id);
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
    /// [`Self::set_placed`]) are preferred over placed ones, and among those the ones
    /// the client marked transient go first (see [`EvictionTier`]); within a
    /// tier, the oldest insertion (`seq`) is evicted first. The just-inserted
    /// image (`protected_id`) is never a candidate, even when it is transient
    /// and so would otherwise rank first; the "never evict to zero" floor
    /// below keeps the store from emptying.
    fn enforce_base_quota(&mut self, base_cap: usize, protected_id: Option<u64>) {
        while self.base_bytes > base_cap && self.images.len() > 1 {
            let Some(victim) = self.pick_eviction_victim(protected_id) else {
                break;
            };

            if let Some(removed) = self.images.remove(&victim) {
                self.account_removed(&removed);
            }
            self.seq.remove(&victim);
            self.placed.remove(&victim);
            self.forget_number(victim);
        }
        self.debug_assert_totals();
    }

    /// Add `image`'s bytes to the running totals. Call when it enters `images`.
    fn account_added(&mut self, image: &InlineImage) {
        self.base_bytes = self.base_bytes.saturating_add(image.pixels.len());
        self.animation_total = self.animation_total.saturating_add(image.animation_bytes());
    }

    /// Take `image`'s bytes out of the running totals. Call when it leaves
    /// `images`, by removal or by being replaced.
    fn account_removed(&mut self, image: &InlineImage) {
        self.base_bytes = self.base_bytes.saturating_sub(image.pixels.len());
        self.animation_total = self.animation_total.saturating_sub(image.animation_bytes());
    }

    /// Root-frame bytes of every stored image, summed from scratch. Only the
    /// invariant check and the tests use it: the quota reads the running total.
    #[cfg(any(test, debug_assertions))]
    fn recount_base_bytes(&self) -> usize {
        self.images.values().fold(0usize, |total, image| {
            total.saturating_add(image.pixels.len())
        })
    }

    /// Animation frame bytes of every stored image, summed from scratch. Only
    /// the invariant check and the tests use it.
    #[cfg(any(test, debug_assertions))]
    fn recount_animation_bytes(&self) -> usize {
        self.images.values().fold(0usize, |total, image| {
            total.saturating_add(image.animation_bytes())
        })
    }

    /// Debug-build check that both running totals equal a recount. Called at
    /// the end of every method that changes `images`.
    #[cfg(debug_assertions)]
    fn debug_assert_totals(&self) {
        debug_assert_eq!(
            self.base_bytes,
            self.recount_base_bytes(),
            "base byte total drifted from the stored images"
        );
        debug_assert_eq!(
            self.animation_total,
            self.recount_animation_bytes(),
            "animation byte total drifted from the stored images"
        );
    }

    /// In release builds the check is a no-op, so the callers still build.
    #[cfg(not(debug_assertions))]
    #[inline]
    const fn debug_assert_totals(&self) {
        let _ = self;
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
    pub const fn animation_bytes(&self) -> usize {
        self.animation_total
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
            .map_or(0, |stored| stored.animation_bytes());
        let projected = current
            .saturating_sub(stored)
            .saturating_add(image.animation_bytes());
        projected <= self.animation_pool_cap || projected <= current
    }

    /// Replace the stored image that has `image.id` with `image`, in place.
    ///
    /// Unlike [`Self::insert`] this neither refreshes the
    /// image's age nor runs any eviction: it is for edits (animation control,
    /// frame edits, frame deletion) whose caller has already checked
    /// [`Self::admits_animation_change`]. Returns `false`, storing nothing, if
    /// no image with that id is stored.
    pub fn replace_image(&mut self, image: InlineImage) -> bool {
        let Some(slot) = self.images.get_mut(&image.id) else {
            return false;
        };
        let (base, animation) = (image.pixels.len(), image.animation_bytes());
        let replaced = std::mem::replace(slot, Arc::new(image));
        self.account_removed(&replaced);
        self.base_bytes = self.base_bytes.saturating_add(base);
        self.animation_total = self.animation_total.saturating_add(animation);
        self.debug_assert_totals();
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
                let is_placed = self.placed.contains(id);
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
        self.images.get(&id).map(AsRef::as_ref)
    }

    /// Look up an image by ID as the shared handle the store keeps.
    ///
    /// Cloning the handle shares the image's data; the store never changes an
    /// image behind a handle (an edit replaces the entry), so a holder keeps
    /// the data it saw.
    #[must_use]
    pub fn get_shared(&self, id: u64) -> Option<&Arc<InlineImage>> {
        self.images.get(&id)
    }

    /// Remove an image by ID.  Returns the removed image, if any.
    ///
    /// The one way image data is freed apart from quota eviction: the buffer
    /// calls it when an image has no placement left and the client cannot name
    /// it, and the kitty delete family calls it for an uppercase delete.
    pub fn remove(&mut self, id: u64) -> Option<Arc<InlineImage>> {
        let removed = self.images.remove(&id);
        if let Some(image) = &removed {
            self.account_removed(image);
            self.forget_number(id);
            self.seq.remove(&id);
            self.placed.remove(&id);
        }
        self.debug_assert_totals();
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

    /// Report which images some placement refers to, as of placement-store
    /// generation `generation`: the ids quota eviction treats as placed.
    ///
    /// The buffer supplies this from its placement store (real and virtual
    /// placements both count); the store keeps it only so an insert can rank
    /// its victims, and drops an id when the image goes.
    pub fn set_placed(&mut self, ids: HashSet<u64>, generation: PlacementsGeneration) {
        self.placed = ids;
        self.placed_for = Some(generation);
    }

    /// Add `id` to the placed set, which is now current as of `generation`:
    /// the buffer calls this when it adds a placement of `id` to a placement
    /// store the set was current for.
    pub fn note_placed(&mut self, id: u64, generation: PlacementsGeneration) {
        self.placed.insert(id);
        self.placed_for = Some(generation);
    }

    /// The placement-store generation the placed set was last computed from,
    /// or `None` if it never was (or the store was cleared since).
    #[must_use]
    pub const fn placed_for(&self) -> Option<PlacementsGeneration> {
        self.placed_for
    }

    /// Iterate over all images.
    pub fn iter(&self) -> impl Iterator<Item = (&u64, &Arc<InlineImage>)> {
        self.images.iter()
    }

    /// Remove all stored images.
    pub fn clear(&mut self) {
        self.images.clear();
        self.base_bytes = 0;
        self.animation_total = 0;
        self.number_of.clear();
        self.by_number.clear();
        self.next_number_order = 0;
        self.seq.clear();
        self.placed.clear();
        self.placed_for = None;
        self.next_seq = 0;
        self.debug_assert_totals();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_test_image(id: u64, cols: usize, rows: usize) -> InlineImage {
        let pixels = vec![0u8; cols * rows * 4];
        InlineImage {
            id,
            pixels: Arc::from(pixels),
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
        img.pixels = Arc::from(vec![0u8; byte_len]);
        img
    }

    /// Build an animated image with a root frame of `base_bytes` and a
    /// single additional frame of `frame_bytes`, for precisely controlling
    /// the base-pool vs. anim-pool byte accounting exercised by
    /// quota/eviction tests.
    fn make_test_image_with_frame(id: u64, base_bytes: usize, frame_bytes: usize) -> InlineImage {
        let mut img = make_test_image_with_pixel_bytes(id, base_bytes);
        img.frames.push(ImageFrame {
            pixels: Arc::from(vec![0u8; frame_bytes]),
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
            store.insert(make_test_image(id, 1, 1));
        }
        assert_eq!(store.smallest_free_client_id(), Some(3));

        store.insert(make_test_image(3, 1, 1));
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
    fn test_inline_image_arc_sharing() {
        let img = make_test_image(1, 10, 5);
        let pixels_clone = Arc::clone(&img.pixels);

        // Both point to the same allocation
        assert!(Arc::ptr_eq(&img.pixels, &pixels_clone));
        assert_eq!(Arc::strong_count(&img.pixels), 2);
    }

    // -----------------------------------------------------------------------
    // Image lifetime: the store frees nothing on its own
    // -----------------------------------------------------------------------

    #[test]
    fn an_inserted_image_stays_until_explicitly_removed() {
        // The store does not free an image for lack of a placement: the buffer
        // decides that, from its placement store.
        let mut store = ImageStore::new();
        let id = next_image_id();
        store.insert(make_test_image(id, 2, 2));
        store.set_placed(HashSet::new(), PlacementsGeneration::default());

        assert!(store.contains(id), "an unplaced image is not freed");

        store.remove(id);
        assert!(!store.contains(id));
    }

    #[test]
    fn explicit_remove_frees_an_image_and_forgets_it() {
        let mut store = ImageStore::new();
        let kitty_id = next_image_id();
        store.insert(make_test_image(kitty_id, 2, 2));
        store.associate_number(3, kitty_id);
        assert!(store.contains(kitty_id));

        store.remove(kitty_id);

        assert!(!store.contains(kitty_id));
        assert_eq!(store.newest_id_for_number(3), None);
    }

    #[test]
    fn quota_eviction_reclaims_an_unplaced_image() {
        // Unplaced images are the first the memory-bounding quota path takes
        // (spec: "images without placements are evicted first").
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100));
        store.insert(make_test_image_with_pixel_bytes(2, 100));

        // 200 bytes over a 150-byte cap: one unplaced image is evicted.
        store.enforce_base_quota(150, None);

        assert_eq!(store.len(), 1, "quota must still bound the store");
    }

    #[test]
    fn set_placed_records_the_ids_and_their_generation() {
        let mut store = ImageStore::new();
        assert_eq!(store.placed_for(), None);

        let generation = PlacementsGeneration::default();
        store.set_placed(HashSet::from([4, 5]), generation);

        assert_eq!(store.placed_for(), Some(generation));
        assert!(store.placed.contains(&4) && store.placed.contains(&5));

        store.set_placed(HashSet::from([6]), generation);
        assert!(
            !store.placed.contains(&4),
            "a report replaces the earlier one"
        );
    }

    // -----------------------------------------------------------------------
    // InlineImage animation frame model
    // -----------------------------------------------------------------------

    #[test]
    fn inline_image_with_frames_reports_correct_frame_count_and_is_animated() {
        let mut img = make_test_image(1, 2, 2);
        img.frames.push(ImageFrame {
            pixels: Arc::from(vec![0u8; 16]),
            gap_ms: 100,
            usage_hint: ImageUsageHint::Persistent,
        });
        img.frames.push(ImageFrame {
            pixels: Arc::from(vec![0u8; 16]),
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
            pixels: Arc::from(vec![1u8; 16]),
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
            pixels: Arc::from(vec![1u8; 16]),
            gap_ms: 40,
            usage_hint: ImageUsageHint::Persistent,
        });
        img.frames.push(ImageFrame {
            pixels: Arc::from(vec![2u8; 16]),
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

        img.push_frame(Arc::from(vec![9u8; 16]), 40);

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
        img.push_frame(Arc::from(vec![0u8; 16]), 40);

        assert!(img.set_frame_pixels(1, Arc::from(vec![7u8; 16])));
        assert_eq!(img.pixels.as_ref(), &vec![7u8; 16]);

        assert!(img.set_frame_pixels(2, Arc::from(vec![8u8; 16])));
        assert_eq!(img.frames[0].pixels.as_ref(), &vec![8u8; 16]);

        assert!(
            !img.set_frame_pixels(99, Arc::from(vec![0u8; 16])),
            "editing a nonexistent frame should return false"
        );
    }

    #[test]
    fn set_frame_gap_updates_root_gap_ms_and_frame_gap_ms() {
        let mut img = make_test_image(1, 2, 2);
        img.push_frame(Arc::from(vec![0u8; 16]), 0);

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
    fn removing_an_image_drops_its_number_index_entry() {
        let mut store = ImageStore::new();
        let id1 = next_image_id();
        let id2 = next_image_id();
        store.insert(make_test_image(id1, 2, 2));
        store.insert(make_test_image(id2, 2, 2));
        store.associate_number(1, id1);
        store.associate_number(2, id2);

        store.remove(id2);

        assert_eq!(store.newest_id_for_number(1), Some(id1));
        assert_eq!(
            store.newest_id_for_number(2),
            None,
            "number index entry for a removed image should be dropped"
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
        let mut store = ImageStore::new();
        let id_placed = 1;
        let id_unplaced = 2;

        // id_placed is inserted first (older, seq 0)...
        store.insert(make_test_image_with_pixel_bytes(id_placed, 100));

        // ...and the buffer reports a placement of it.
        mark_placed(&mut store, id_placed);
        assert!(store.contains(id_placed));

        // id_unplaced is inserted afterward (newer, seq 1); no placement
        // refers to it.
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

    /// Record `id` as referenced by a placement, the way the buffer reports
    /// it before an insert.
    fn mark_placed(store: &mut ImageStore, id: u64) {
        store.set_placed(HashSet::from([id]), PlacementsGeneration::default());
    }

    #[test]
    fn enforce_quota_evicts_transient_unplaced_before_an_older_persistent_unplaced() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100)); // oldest
        store.insert(make_transient_image(2, 100));
        store.insert(make_test_image_with_pixel_bytes(3, 100)); // newest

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
        img.push_frame(Arc::from(vec![0u8; 4]), 40);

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
        // A tiny quota so any second image forces eviction.
        // We cannot pass caps into `insert`, so use images sized to exceed
        // the real base cap only in aggregate is impractical here; instead we
        // exercise the protection directly via `enforce_base_quota`.
        let mut store = ImageStore::new();

        // id_placed inserted first and reported as placed.
        let id_placed = 1;
        store.insert(make_test_image_with_pixel_bytes(id_placed, 100));
        mark_placed(&mut store, id_placed);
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
            pixels: Arc::from(vec![0u8; 400]),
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
            pixels: Arc::from(vec![0u8; 401]),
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
        grown.frames[0].pixels = Arc::from(vec![0u8; 401]);

        assert!(
            !store.admits_animation_change(&grown),
            "600 (image 1) + 401 (image 2) is one byte over 1000"
        );
        grown.frames[0].pixels = Arc::from(vec![0u8; 400]);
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
        smaller.frames[0].pixels = Arc::from(vec![0u8; 10]);
        assert!(store.admits_animation_change(&smaller));
    }

    #[test]
    fn replace_image_keeps_the_image_without_evicting_anything() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100));
        store.insert(make_test_image_with_pixel_bytes(2, 100));

        let mut edited = store.get(1).unwrap().clone();
        edited.root_gap_ms = 77;
        assert!(store.replace_image(edited));

        assert_eq!(store.get(1).unwrap().root_gap_ms, 77);
        assert_eq!(store.len(), 2);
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
    fn quota_eviction_prunes_seq_and_placed_for_the_evicted_image() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_pixel_bytes(1, 100));
        store.insert(make_test_image_with_pixel_bytes(2, 100));
        mark_placed(&mut store, 1);

        store.enforce_base_quota(150, None);

        assert!(store.placed.contains(&1) && store.seq.contains_key(&1));
        assert!(!store.contains(2));
        assert!(
            !store.seq.contains_key(&2),
            "seq entry for an evicted image should be pruned"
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

    // -------------------------------------------------------------------
    // Running byte totals
    // -------------------------------------------------------------------

    /// Assert both running totals equal a from-scratch recount and the
    /// expected figures.
    fn assert_totals(store: &ImageStore, base: usize, animation: usize) {
        assert_eq!(store.recount_base_bytes(), base, "recounted base bytes");
        assert_eq!(store.base_bytes, base, "running base bytes");
        assert_eq!(
            store.recount_animation_bytes(),
            animation,
            "recounted animation bytes"
        );
        assert_eq!(store.animation_total, animation, "running animation bytes");
        assert_eq!(store.animation_bytes(), animation);
    }

    #[test]
    fn totals_of_an_empty_store_are_zero() {
        assert_totals(&ImageStore::new(), 0, 0);
    }

    #[test]
    fn totals_follow_insert_and_replace_by_insert() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 100, 30));
        store.insert(make_test_image_with_frame(2, 200, 50));
        assert_totals(&store, 300, 80);

        // Inserting an id that already exists replaces it: the old bytes go.
        store.insert(make_test_image_with_frame(1, 40, 10));
        assert_eq!(store.len(), 2);
        assert_totals(&store, 240, 60);
    }

    #[test]
    fn totals_follow_remove() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 100, 30));
        store.insert(make_test_image_with_frame(2, 200, 50));

        assert!(store.remove(1).is_some());
        assert_totals(&store, 200, 50);

        // Removing an absent id changes nothing.
        assert!(store.remove(1).is_none());
        assert_totals(&store, 200, 50);

        assert!(store.remove(2).is_some());
        assert_totals(&store, 0, 0);
    }

    #[test]
    fn totals_follow_quota_eviction() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 100, 30));
        store.insert(make_test_image_with_frame(2, 100, 50));
        store.insert(make_test_image_with_frame(3, 100, 70));

        // 300 base bytes against a 150 cap evicts the two oldest unplaced.
        store.enforce_base_quota(150, None);
        assert_eq!(store.len(), 1);
        assert!(store.contains(3));
        assert_totals(&store, 100, 70);
    }

    #[test]
    fn totals_follow_replace_image() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 100, 30));
        store.insert(make_test_image_with_frame(2, 200, 50));

        // Growing the frames, shrinking the root frame.
        assert!(store.replace_image(make_test_image_with_frame(1, 60, 90)));
        assert_totals(&store, 260, 140);

        // Dropping every additional frame, as a frame deletion does.
        assert!(store.replace_image(make_test_image_with_pixel_bytes(2, 200)));
        assert_totals(&store, 260, 90);

        // Replacing an id that is not stored stores nothing and counts nothing.
        assert!(!store.replace_image(make_test_image_with_frame(9, 500, 500)));
        assert_totals(&store, 260, 90);
    }

    #[test]
    fn get_shared_hands_out_the_stored_arc() {
        let mut store = ImageStore::new();
        store.insert(make_test_image(1, 2, 2));

        let first = Arc::clone(store.get_shared(1).unwrap());
        let second = store.get_shared(1).unwrap();

        assert!(Arc::ptr_eq(&first, second), "no copy per lookup");
        assert!(std::ptr::eq(store.get(1).unwrap(), Arc::as_ptr(&first)));
        assert!(store.get_shared(9).is_none());
    }

    #[test]
    fn an_edit_leaves_an_earlier_handle_with_the_old_data() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 60, 30));
        let held = Arc::clone(store.get_shared(1).unwrap());

        // A frame edit builds a new image and replaces the entry.
        let mut edited = store.get(1).unwrap().clone();
        assert!(edited.set_frame_pixels(2, Arc::from(vec![7u8; 30])));
        assert!(store.replace_image(edited));

        assert_eq!(&held.frames[0].pixels[..], vec![0u8; 30].as_slice());
        assert_eq!(
            &store.get(1).unwrap().frames[0].pixels[..],
            vec![7u8; 30].as_slice()
        );
        assert!(!Arc::ptr_eq(&held, store.get_shared(1).unwrap()));
        assert_totals(&store, 60, 30);
    }

    #[test]
    fn touch_keeps_the_stored_arc_and_totals_and_refreshes_age() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 100, 30)); // oldest
        store.insert(make_test_image_with_frame(2, 100, 30));
        let before = Arc::clone(store.get_shared(1).unwrap());

        store.touch(1);

        assert!(
            Arc::ptr_eq(&before, store.get_shared(1).unwrap()),
            "touching does not replace the image"
        );
        assert_totals(&store, 200, 60);

        // Image 1 is now the newest, so the quota evicts image 2 first.
        store.enforce_base_quota(150, None);
        assert!(store.contains(1));
        assert!(!store.contains(2));
    }

    #[test]
    fn touch_of_an_unknown_id_does_nothing() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 100, 30));
        store.touch(9);
        assert_eq!(store.len(), 1);
        assert_totals(&store, 100, 30);
    }

    #[test]
    fn totals_follow_clear() {
        let mut store = ImageStore::new();
        store.insert(make_test_image_with_frame(1, 100, 30));
        store.insert(make_test_image_with_frame(2, 200, 50));
        store.clear();
        assert_totals(&store, 0, 0);

        store.insert(make_test_image_with_frame(3, 10, 5));
        assert_totals(&store, 10, 5);
    }

    #[test]
    fn admits_animation_change_reads_the_running_total() {
        let mut store = ImageStore::new();
        store.set_animation_pool_cap(100);
        store.insert(make_test_image_with_frame(1, 10, 60));
        store.insert(make_test_image_with_frame(2, 10, 30));

        // 90 of 100 held: growing image 2 by 10 fits, by 11 does not.
        assert!(store.admits_animation_change(&make_test_image_with_frame(2, 10, 40)));
        assert!(!store.admits_animation_change(&make_test_image_with_frame(2, 10, 41)));

        // After removing image 1 the room it held is available again.
        store.remove(1);
        assert!(store.admits_animation_change(&make_test_image_with_frame(2, 10, 100)));
        assert!(!store.admits_animation_change(&make_test_image_with_frame(2, 10, 101)));
    }
}
